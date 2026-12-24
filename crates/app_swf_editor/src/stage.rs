//! Compiled timelines and surgical placement edits, independent of rendering.
//! Definitions, ABC and unknown tags never pass through the artwork writer; editing a nested timeline edits
//! its shared symbol definition, as Flash does.

use std::collections::HashMap;

use swf_native::types::{BitReader, BitWriter, Matrix, Rect};

use crate::movie::{Movie, MovieTag, split_tags};

pub type Bounds = (f64, f64, f64, f64);

/// Composed translations are floats; twips are rounded here.
pub fn compose(parent: &Matrix, child: &Matrix) -> Matrix {
    let (a, b, c, d) = (parent.scale_x, parent.rotate_skew_0, parent.rotate_skew_1, parent.scale_y);
    let (e, f, g, h) = (child.scale_x, child.rotate_skew_0, child.rotate_skew_1, child.scale_y);
    let (tx, ty) = (child.translate_x as f64, child.translate_y as f64);
    Matrix {
        scale_x: a * e + c * f,
        scale_y: b * g + d * h,
        rotate_skew_0: b * e + d * f,
        rotate_skew_1: a * g + c * h,
        translate_x: (a * tx + c * ty + parent.translate_x as f64).round() as i64,
        translate_y: (b * tx + d * ty + parent.translate_y as f64).round() as i64,
    }
}

pub fn transform_bounds(bounds: Option<Bounds>, m: &Matrix) -> Option<Bounds> {
    let (x0, y0, x1, y1) = bounds?;
    let pts = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| {
        (
            m.scale_x * x + m.rotate_skew_1 * y + m.translate_x as f64 / 20.0,
            m.rotate_skew_0 * x + m.scale_y * y + m.translate_y as f64 / 20.0,
        )
    });
    Some((
        pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min),
        pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min),
        pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max),
        pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max),
    ))
}

pub fn union_bounds(bounds: impl IntoIterator<Item = Option<Bounds>>) -> Option<Bounds> {
    bounds.into_iter().flatten().reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub depth: u16,
    pub character: Option<u16>,
    pub matrix: Option<Matrix>,
    pub matrix_span: (usize, usize),
    pub name: Option<String>,
    pub clip_depth: Option<u16>,
    pub moved: bool,
}

pub const PLACE_CODES: [u16; 4] = [4, 26, 70, 94];

/// Reads only the placement prefix; filters, actions and AMF stay opaque bytes.
pub fn read_placement(tag: &MovieTag) -> Result<Placement, String> {
    if !PLACE_CODES.contains(&tag.code) {
        return Err("Select a PlaceObject placement".into());
    }
    let mut r = BitReader::new(&tag.payload);
    if tag.code == 4 {
        let character = r.read_ui16()? as u16;
        let depth = r.read_ui16()? as u16;
        let start = r.tell();
        let matrix = Matrix::parse(&mut r)?;
        return Ok(Placement {
            depth,
            character: Some(character),
            matrix: Some(matrix),
            matrix_span: (start, r.tell()),
            name: None,
            clip_depth: None,
            moved: false,
        });
    }
    let flags = r.read_ui8()?;
    let flags2 = if tag.code == 70 || tag.code == 94 { r.read_ui8()? } else { 0 };
    let depth = r.read_ui16()? as u16;
    // PlaceObject3 ClassName precedes CharacterId and the matrix.
    if flags2 & 8 != 0 || (flags2 & 16 != 0 && flags & 2 != 0) {
        r.read_string()?;
    }
    let character = if flags & 2 != 0 { Some(r.read_ui16()? as u16) } else { None };
    let start = r.tell();
    let matrix = if flags & 4 != 0 { Some(Matrix::parse(&mut r)?) } else { None };
    let span = (start, r.tell());
    if flags & 8 != 0 {
        let add = r.read_ubits(1)?;
        let mult = r.read_ubits(1)?;
        let bits = r.read_ubits(4)? as u32;
        for _ in 0..4 * (add + mult) {
            r.read_sbits(bits)?;
        }
        r.align();
    }
    if flags & 16 != 0 {
        r.read_ui16()?;
    }
    let name = if flags & 32 != 0 { Some(r.read_string()?) } else { None };
    let clip_depth = if flags & 64 != 0 { Some(r.read_ui16()? as u16) } else { None };
    Ok(Placement { depth, character, matrix, matrix_span: span, name, clip_depth, moved: flags & 1 != 0 })
}

#[derive(Debug, Clone, PartialEq)]
pub struct StageNode {
    pub key: Vec<u16>,
    /// Tag index path: top-level index, then indices inside nested DefineSprite streams.
    pub address: Vec<usize>,
    pub owner: u16,
    pub depth: u16,
    pub character: u16,
    pub name: String,
    pub matrix: Matrix,
    pub parent_matrix: Matrix,
    pub world_matrix: Matrix,
    pub frame: usize,
    pub placed_frame: usize,
    pub clip_depth: Option<u16>,
    pub bounds: Option<Bounds>,
    pub children: Vec<StageNode>,
}

struct TimelineRef {
    tags: Vec<MovieTag>,
    address: Vec<usize>,
    frames: usize,
}

pub struct CompiledStage {
    pub movie: Movie,
    pub rect: Bounds,
    pub fps: f64,
    pub frames: usize,
    definitions: HashMap<u16, MovieTag>,
    timelines: HashMap<u16, TimelineRef>,
    pub symbols: HashMap<u16, String>,
    pub warnings: Vec<String>,
}

impl CompiledStage {
    pub fn new(data: &[u8]) -> Result<Self, String> {
        let movie = Movie::new(data)?;
        let mut r = BitReader::new(&movie.header);
        let rect = Rect::parse(&mut r)?;
        r.align();
        let fps = r.read_ui16()? as f64 / 256.0;
        let frames = r.read_ui16()? as usize;
        let mut stage = Self {
            rect: (rect.xmin as f64 / 20.0, rect.ymin as f64 / 20.0, rect.xmax as f64 / 20.0, rect.ymax as f64 / 20.0),
            fps,
            frames,
            definitions: HashMap::new(),
            timelines: HashMap::new(),
            symbols: HashMap::new(),
            warnings: Vec::new(),
            movie,
        };
        let tags = stage.movie.tags.clone();
        stage.timelines.insert(0, TimelineRef { tags: tags.clone(), address: Vec::new(), frames });
        stage.index(&tags, &[])?;
        Ok(stage)
    }

    fn index(&mut self, tags: &[MovieTag], path: &[usize]) -> Result<(), String> {
        for (i, tag) in tags.iter().enumerate() {
            let mut address = path.to_vec();
            address.push(i);
            if let Some(id) = tag.character_id() {
                self.definitions.insert(id, tag.clone());
            }
            if tag.code == 39 {
                if tag.payload.len() < 4 {
                    return Err("Truncated sprite definition".into());
                }
                let character = u16::from_le_bytes([tag.payload[0], tag.payload[1]]);
                let frames = u16::from_le_bytes([tag.payload[2], tag.payload[3]]) as usize;
                let nested = split_tags(&tag.payload[4..])?;
                self.timelines
                    .insert(character, TimelineRef { tags: nested.clone(), address: address.clone(), frames });
                self.index(&nested, &address)?;
            } else if tag.code == 56 || tag.code == 76 {
                let mut r = BitReader::new(&tag.payload);
                for _ in 0..r.read_ui16()? {
                    let character = r.read_ui16()? as u16;
                    self.symbols.insert(character, r.read_string()?);
                }
            }
        }
        Ok(())
    }

    pub fn is_timeline(&self, character: u16) -> bool {
        self.timelines.contains_key(&character)
    }

    /// The stage (0) first, then sprite timelines by character id.
    pub fn timeline_owners(&self) -> Vec<u16> {
        let mut owners: Vec<u16> = self.timelines.keys().copied().filter(|&o| o != 0).collect();
        owners.sort_unstable();
        owners.insert(0, 0);
        owners
    }

    pub fn timeline_frames(&self, owner: u16) -> Option<usize> {
        self.timelines.get(&owner).map(|t| t.frames)
    }

    pub fn display_list(&mut self, owner: u16, frame: usize) -> Result<Vec<StageNode>, String> {
        let tl = self.timelines.get(&owner).ok_or_else(|| format!("No timeline {owner}"))?;
        let max = tl.frames.max(1);
        if !(1..=max).contains(&frame) {
            return Err(format!("Frame must be between 1 and {max}"));
        }
        let mut current = 1;
        let mut live: Vec<(u16, StageNode)> = Vec::new();
        let mut warnings = Vec::new();
        for (index, tag) in tl.tags.iter().enumerate() {
            match tag.code {
                1 => {
                    if current == frame {
                        break;
                    }
                    current += 1;
                }
                4 | 26 | 70 | 94 => {
                    let p = read_placement(tag)?;
                    let old = if p.moved { live.iter().find(|(d, _)| *d == p.depth).map(|(_, n)| n.clone()) } else { None };
                    if p.character.is_none() && old.is_none() {
                        warnings.push(format!("Timeline {owner}: modification of absent depth {}", p.depth));
                        continue;
                    }
                    let character = p.character.or(old.as_ref().map(|o| o.character)).unwrap();
                    let matrix = p.matrix.or(old.as_ref().map(|o| o.matrix)).unwrap_or_default();
                    let mut address = tl.address.clone();
                    address.push(index);
                    let node = StageNode {
                        key: Vec::new(),
                        address,
                        owner,
                        depth: p.depth,
                        character,
                        name: p.name.clone().or(old.as_ref().map(|o| o.name.clone())).unwrap_or_default(),
                        matrix,
                        parent_matrix: Matrix::default(),
                        world_matrix: matrix,
                        frame,
                        placed_frame: old.as_ref().map_or(current, |o| o.placed_frame),
                        clip_depth: p.clip_depth.or(old.as_ref().and_then(|o| o.clip_depth)),
                        bounds: None,
                        children: Vec::new(),
                    };
                    // Replacing a depth keeps its insertion position.
                    match live.iter_mut().find(|(d, _)| *d == p.depth) {
                        Some(slot) => slot.1 = node,
                        None => live.push((p.depth, node)),
                    }
                }
                5 | 28 => {
                    let at = if tag.code == 5 { 2 } else { 0 };
                    if let Some(bytes) = tag.payload.get(at..at + 2) {
                        let depth = u16::from_le_bytes([bytes[0], bytes[1]]);
                        live.retain(|(d, _)| *d != depth);
                    }
                }
                _ => {}
            }
        }
        self.warnings.extend(warnings);
        Ok(live.into_iter().map(|(_, n)| n).collect())
    }

    fn character_bounds(&self, character: u16) -> Option<Bounds> {
        let tag = self.definitions.get(&character)?;
        match tag.code {
            2 | 22 | 32 | 83 | 11 | 33 | 37 | 46 | 84 => {
                let mut r = BitReader::new(tag.payload.get(2..)?);
                let rect = Rect::parse(&mut r).ok()?;
                let mut bounds =
                    (rect.xmin as f64 / 20.0, rect.ymin as f64 / 20.0, rect.xmax as f64 / 20.0, rect.ymax as f64 / 20.0);
                if tag.code == 46 || tag.code == 84 {
                    let end = Rect::parse(&mut r).ok()?;
                    let end = (end.xmin as f64 / 20.0, end.ymin as f64 / 20.0, end.xmax as f64 / 20.0, end.ymax as f64 / 20.0);
                    bounds = union_bounds([Some(bounds), Some(end)])?;
                }
                Some(bounds)
            }
            20 | 36 if tag.payload.len() >= 7 => {
                let w = u16::from_le_bytes([tag.payload[3], tag.payload[4]]) as f64;
                let h = u16::from_le_bytes([tag.payload[5], tag.payload[6]]) as f64;
                Some((0.0, 0.0, w, h))
            }
            _ => None,
        }
    }

    /// The placement hierarchy of `owner` at 1-based `frame`, nested sprites expanded.
    pub fn nodes(&mut self, owner: u16, frame: usize) -> Result<Vec<StageNode>, String> {
        self.warnings.clear();
        let mut budget: i64 = 4096;
        self.walk(owner, frame, Matrix::default(), &[], &[], &mut budget)
    }

    fn walk(
        &mut self,
        owner: u16,
        frame: usize,
        parent: Matrix,
        key: &[u16],
        ancestors: &[u16],
        budget: &mut i64,
    ) -> Result<Vec<StageNode>, String> {
        if ancestors.len() > 32 || ancestors.contains(&owner) {
            self.warnings.push("Recursive/deep sprite; hierarchy truncated".into());
            return Ok(Vec::new());
        }
        let mut result = Vec::new();
        for mut node in self.display_list(owner, frame)? {
            *budget -= 1;
            if *budget < 0 {
                self.warnings.push("Hierarchy exceeds 4096 placements; select a sprite timeline".into());
                break;
            }
            node.key = key.to_vec();
            node.key.push(node.depth);
            node.parent_matrix = parent;
            node.world_matrix = compose(&parent, &node.matrix);
            if let Some(count) = self.timeline_frames(node.character) {
                let count = count.max(1);
                let child_frame = (frame as i64 - node.placed_frame as i64).rem_euclid(count as i64) as usize + 1;
                let mut chain = ancestors.to_vec();
                chain.push(owner);
                node.children = self.walk(node.character, child_frame, node.world_matrix, &node.key, &chain, budget)?;
                node.bounds = union_bounds(node.children.iter().map(|c| c.bounds));
            } else {
                node.bounds = transform_bounds(self.character_bounds(node.character), &node.world_matrix);
            }
            result.push(node);
        }
        Ok(result)
    }

    /// Rewrites one placement's MATRIX; every other byte of the movie is kept.
    pub fn set_matrix(&self, address: &[usize], matrix: &Matrix) -> Result<Vec<u8>, String> {
        let scales = [matrix.scale_x, matrix.scale_y, matrix.rotate_skew_0, matrix.rotate_skew_1];
        if !scales.iter().all(|v| v.is_finite()) {
            return Err("Placement values must be finite".into());
        }
        if scales.iter().any(|v| v.abs() >= 16384.0)
            || [matrix.translate_x, matrix.translate_y].iter().any(|v| v.abs() >= 1 << 30)
        {
            return Err("Placement exceeds SWF MATRIX precision/range".into());
        }
        let mut w = BitWriter::new();
        matrix.write(&mut w);
        let encoded = w.into_bytes();
        fn patch(tags: &[MovieTag], path: &[usize], encoded: &[u8]) -> Result<Vec<MovieTag>, String> {
            let index = path[0];
            let tag = tags.get(index).ok_or("Invalid placement address")?;
            let payload = if path.len() > 1 {
                if tag.code != 39 {
                    return Err("Invalid nested placement address".into());
                }
                let mut payload = tag.payload[..4].to_vec();
                for item in patch(&split_tags(&tag.payload[4..])?, &path[1..], encoded)? {
                    payload.extend_from_slice(&item.encoded);
                }
                payload
            } else {
                let p = read_placement(tag)?;
                let (start, end) = p.matrix_span;
                let mut prefix = tag.payload[..start].to_vec();
                if tag.code != 4 {
                    prefix[0] |= 4;
                }
                prefix.extend_from_slice(encoded);
                prefix.extend_from_slice(&tag.payload[end..]);
                prefix
            };
            let mut out = tags.to_vec();
            out[index] = MovieTag::new(tag.code, &payload)?;
            Ok(out)
        }
        let result = self.movie.assemble(Some(&patch(&self.movie.tags, address, &encoded)?))?;
        CompiledStage::new(&result)?;
        Ok(result)
    }
}

pub fn flatten(nodes: &[StageNode]) -> Vec<&StageNode> {
    let mut out = Vec::new();
    for node in nodes {
        out.push(node);
        out.extend(flatten(&node.children));
    }
    out
}
