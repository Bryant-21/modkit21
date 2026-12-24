//! Path booleans and Outline Stroke use i_overlay (nonzero fill, round joins/caps); both return a new scene
//! so the caller pushes undo first.

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::stroke::offset::StrokeOffset;
use i_overlay::mesh::style::{LineCap, LineJoin, StrokeStyle};
use swf_native::project::merge_shapes;
use swf_native::shapes::{ShapeDef, ShapeRecord, StyleChange};
use swf_native::svg_io::{Segment, bucket_edges, compute_bounds, stitch};
use swf_native::types::{FillStyle, Rgba};

use crate::scene::{AffineTransform, EditorDisplayEntry, SwfScene, py_round};
use crate::tess::{line_color, line_width};

pub type Polygon = Vec<[f64; 2]>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoolOp {
    Union,
    Subtract,
    Intersect,
    Exclude,
}

impl BoolOp {
    pub const ALL: [(&'static str, BoolOp); 4] =
        [("Union", Self::Union), ("Subtract", Self::Subtract), ("Intersect", Self::Intersect), ("Exclude", Self::Exclude)];

    pub fn undo_label(self) -> String {
        let name = Self::ALL.iter().find(|(_, op)| *op == self).map_or("", |(n, _)| n);
        format!("Path {name}")
    }
}

/// Adaptive flattening with a half-pixel tolerance.
pub fn subdivide_quadratic(p0: (f64, f64), c: (f64, f64), p1: (f64, f64), depth: u32) -> Vec<(f64, f64)> {
    if depth >= 5 {
        return vec![p0, p1];
    }
    let (mx, my) = ((p0.0 + 2.0 * c.0 + p1.0) / 4.0, (p0.1 + 2.0 * c.1 + p1.1) / 4.0);
    let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
    if dx == 0.0 && dy == 0.0 {
        return vec![p0, p1];
    }
    let d = ((mx - p0.0) * dy - (my - p0.1) * dx).abs() / (dx * dx + dy * dy).sqrt();
    if d < 0.5 {
        return vec![p0, p1];
    }
    let c0 = ((p0.0 + c.0) / 2.0, (p0.1 + c.1) / 2.0);
    let c1 = ((c.0 + p1.0) / 2.0, (c.1 + p1.1) / 2.0);
    let m = ((c0.0 + c1.0) / 2.0, (c0.1 + c1.1) / 2.0);
    let mut left = subdivide_quadratic(p0, c0, m, depth + 1);
    left.extend(subdivide_quadratic(m, c1, p1, depth + 1).into_iter().skip(1));
    left
}

pub fn contour_points(contour: &[Segment]) -> Vec<(f64, f64)> {
    let px = |x: i64, y: i64| (x as f64 / 20.0, y as f64 / 20.0);
    let mut points = vec![px(contour[0].sx, contour[0].sy)];
    for s in contour {
        match s.control {
            None => points.push(px(s.ex, s.ey)),
            Some((cx, cy)) => points.extend(subdivide_quadratic(px(s.sx, s.sy), px(cx, cy), px(s.ex, s.ey), 0).into_iter().skip(1)),
        }
    }
    points
}

pub fn shape_to_polygons(shape: &ShapeDef, transform: &AffineTransform) -> Vec<Polygon> {
    let (fills, _) = bucket_edges(shape);
    let mut polygons = Vec::new();
    for (_, segments) in &fills {
        for contour in stitch(segments) {
            let points = contour_points(&contour);
            if points.len() >= 3 {
                polygons.push(points.iter().map(|&(x, y)| { let (a, b) = transform.apply(x, y); [a, b] }).collect());
            }
        }
    }
    polygons
}

fn flatten_shapes(shapes: Vec<Vec<Vec<[f64; 2]>>>) -> Vec<Polygon> {
    shapes.into_iter().flatten().filter(|c| c.len() >= 3).collect()
}

pub fn boolean_polygons(groups: &[Vec<Polygon>], op: BoolOp) -> Vec<Polygon> {
    let (subject, clip): (Vec<Polygon>, Vec<Polygon>) = match op {
        BoolOp::Union => (groups.concat(), Vec::new()),
        _ => (groups[0].clone(), groups[1..].concat()),
    };
    let rule = match op {
        BoolOp::Union => OverlayRule::Subject,
        BoolOp::Subtract => OverlayRule::Difference,
        BoolOp::Intersect => OverlayRule::Intersect,
        BoolOp::Exclude => OverlayRule::Xor,
    };
    flatten_shapes(subject.overlay(&clip, rule, FillRule::NonZero))
}

/// Pixel polygons → fill1 records; deltas truncate toward zero.
fn polygon_records(polys: &[Polygon]) -> Vec<ShapeRecord> {
    let mut records = Vec::new();
    for poly in polys.iter().filter(|p| p.len() >= 3) {
        records.push(ShapeRecord::Style(StyleChange {
            move_x: Some((poly[0][0] * 20.0) as i64),
            move_y: Some((poly[0][1] * 20.0) as i64),
            fill1: Some(1),
            ..StyleChange::default()
        }));
        for j in 1..poly.len() {
            records.push(ShapeRecord::Straight {
                dx: ((poly[j][0] - poly[j - 1][0]) * 20.0) as i64,
                dy: ((poly[j][1] - poly[j - 1][1]) * 20.0) as i64,
            });
        }
        let last = poly[poly.len() - 1];
        records.push(ShapeRecord::Straight { dx: ((poly[0][0] - last[0]) * 20.0) as i64, dy: ((poly[0][1] - last[1]) * 20.0) as i64 });
    }
    records.push(ShapeRecord::End);
    records
}

fn next_id(scene: &SwfScene) -> u16 {
    scene.library_symbols.keys().max().map_or(1, |m| m + 1)
}

/// `None` when nothing applies (fewer than two usable shapes selected).
pub fn boolean_op(scene: &SwfScene, op: BoolOp) -> Option<SwfScene> {
    if scene.selection.len() < 2 {
        return None;
    }
    let mut groups = Vec::new();
    let mut selected = Vec::new();
    for &(li, ei) in &scene.selection {
        let Some(kf) = scene.layers.get(li).and_then(|l| l.keyframe_at(scene.current_frame)) else { continue };
        let Some(entry) = kf.display_list.get(ei) else { continue };
        let Some(shape) = scene.library_symbols.get(&entry.shape_id) else { continue };
        selected.push((li, ei));
        groups.push(shape_to_polygons(shape, &entry.transform));
    }
    if groups.len() < 2 {
        return None;
    }
    let result = boolean_polygons(&groups, op);
    let mut out = scene.clone();
    let mut removals = selected.clone();
    removals.sort_unstable_by(|a, b| b.cmp(a));
    let remove_all = |out: &mut SwfScene| {
        for &(li, ei) in &removals {
            let frame = out.current_frame;
            if let Some(kf) = out.layers[li].keyframe_at_mut(frame) {
                if ei < kf.display_list.len() {
                    kf.display_list.remove(ei);
                }
            }
        }
    };
    if result.is_empty() {
        remove_all(&mut out);
        out.selection.clear();
        out.dirty = true;
        return Some(out);
    }
    let pts = result.iter().flatten();
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in pts {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    let shape_id = next_id(scene);
    let shape = ShapeDef {
        shape_id,
        bounds: [min_x, min_y, max_x, max_y].map(|v| py_round(v * 20.0) as i64),
        fill_styles: vec![FillStyle::solid(Rgba::new(255, 255, 255, 255))],
        line_styles: Vec::new(),
        records: polygon_records(&result),
        shape_version: 1,
        edge_bounds: None,
        shape_flags: 0,
    };
    out.library_symbols.insert(shape_id, shape);
    remove_all(&mut out);
    let first_layer = selected[0].0;
    let frame = out.current_frame;
    out.selection = match out.layers[first_layer].keyframe_at_mut(frame) {
        Some(kf) => {
            kf.display_list.push(EditorDisplayEntry::new(shape_id, AffineTransform::default()));
            vec![(first_layer, kf.display_list.len() - 1)]
        }
        None => Vec::new(),
    };
    out.dirty = true;
    Some(out)
}

/// Stroke outline polygons for a stroked contour soup (`width` in twips).
pub fn stroke_polygons(contours: &[Vec<Segment>], width: i64) -> Vec<Polygon> {
    let (mut closed, mut open): (Vec<Polygon>, Vec<Polygon>) = (Vec::new(), Vec::new());
    for contour in contours {
        let mut path: Polygon = contour_points(contour).into_iter().map(|(x, y)| [x, y]).collect();
        if path.len() < 2 {
            continue;
        }
        if path[0] == path[path.len() - 1] {
            path.pop();
            closed.push(path);
        } else {
            open.push(path);
        }
    }
    let w = (width as f64 / 20.0).max(1.0);
    let style = StrokeStyle::new(w).line_join(LineJoin::Round(0.25)).start_cap(LineCap::Round(0.25)).end_cap(LineCap::Round(0.25));
    let mut out = Vec::new();
    if !closed.is_empty() {
        out.extend(flatten_shapes(closed.stroke(style.clone(), true)));
    }
    if !open.is_empty() {
        out.extend(flatten_shapes(open.stroke(style, false)));
    }
    out
}

pub fn outline_stroke(scene: &SwfScene) -> Result<SwfScene, String> {
    let mut replacements = Vec::new();
    for &(li, ei) in &scene.selection {
        let layer = &scene.layers[li];
        if layer.locked {
            return Err("A selected layer is locked".into());
        }
        let kf = layer.keyframe_at(scene.current_frame).ok_or("No keyframe at the current frame")?;
        let entry = kf.display_list.get(ei).ok_or("Selection is out of date")?;
        let shape = scene.library_symbols.get(&entry.shape_id).ok_or("Missing shape")?;
        if shape.line_styles.is_empty() {
            continue;
        }
        let mut fill_shape = shape.clone();
        fill_shape.line_styles.clear();
        for record in &mut fill_shape.records {
            if let ShapeRecord::Style(sc) = record {
                sc.line = Some(0);
                if sc.new_line_styles.as_ref().is_some_and(|s| !s.is_empty()) {
                    return Err("Outline Stroke does not support mid-shape line-style tables".into());
                }
            }
        }
        let mut parts = vec![fill_shape];
        let (_, strokes) = bucket_edges(shape);
        for (style, segments) in &strokes {
            let color = line_color(style).ok_or("Outline Stroke supports solid stroke colors")?;
            let mut records = Vec::new();
            for path in stroke_polygons(&stitch(segments), line_width(style)) {
                let points: Vec<(i64, i64)> =
                    path.iter().map(|p| (py_round(p[0] * 20.0) as i64, py_round(p[1] * 20.0) as i64)).collect();
                if points.len() < 3 {
                    continue;
                }
                records.push(ShapeRecord::Style(StyleChange {
                    move_x: Some(points[0].0),
                    move_y: Some(points[0].1),
                    fill1: Some(1),
                    ..StyleChange::default()
                }));
                for (i, a) in points.iter().enumerate() {
                    let b = points[(i + 1) % points.len()];
                    records.push(ShapeRecord::Straight { dx: b.0 - a.0, dy: b.1 - a.1 });
                }
            }
            if !records.is_empty() {
                records.push(ShapeRecord::End);
                parts.push(ShapeDef {
                    shape_id: 1,
                    bounds: compute_bounds(&records),
                    records,
                    fill_styles: vec![FillStyle::solid(color)],
                    line_styles: Vec::new(),
                    shape_version: 1,
                    edge_bounds: None,
                    shape_flags: 0,
                });
            }
        }
        replacements.push(((li, ei), merge_shapes(&parts, 1)));
    }
    if replacements.is_empty() {
        return Err("Select a shape with a stroke to outline".into());
    }
    let mut out = scene.clone();
    for ((li, ei), mut shape) in replacements {
        shape.shape_id = next_id(&out);
        let id = shape.shape_id;
        out.library_symbols.insert(id, shape);
        let frame = out.current_frame;
        if let Some(kf) = out.layers[li].keyframe_at_mut(frame) {
            kf.display_list[ei].shape_id = id;
        }
    }
    Ok(out)
}
