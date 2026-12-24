//! Opaque SWF container editing: untouched tag headers and payloads stay exact.

use swf_native::container::{self, Signature};
use swf_native::shapes::ShapeDef;
use swf_native::tags::{DefineShapeTag, SwfTag, write_tag};
use swf_native::types::{BitReader, Rect};

const CHARACTER_TAGS: [u16; 25] =
    [2, 6, 7, 10, 11, 14, 20, 21, 22, 32, 33, 34, 35, 36, 37, 39, 46, 48, 60, 75, 83, 84, 87, 90, 91];
pub const SHAPE_CODES: [u16; 4] = [2, 22, 32, 83];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieTag {
    pub code: u16,
    pub payload: Vec<u8>,
    /// Header + payload exactly as in the source stream.
    pub encoded: Vec<u8>,
}

impl MovieTag {
    pub fn new(code: u16, payload: &[u8]) -> Result<Self, String> {
        Ok(Self { code, payload: payload.to_vec(), encoded: encode_tag(code, payload)? })
    }

    pub fn character_id(&self) -> Option<u16> {
        (CHARACTER_TAGS.contains(&self.code) && self.payload.len() >= 2)
            .then(|| u16::from_le_bytes([self.payload[0], self.payload[1]]))
    }
}

pub fn encode_tag(code: u16, payload: &[u8]) -> Result<Vec<u8>, String> {
    if code > 1023 {
        return Err("Tag code must be between 0 and 1023".into());
    }
    let mut out = container::write_tag_header(code, payload.len(), false);
    out.extend_from_slice(payload);
    Ok(out)
}

/// Decode an alpha-only CXFORMWITHALPHA to 0..=255; tint or additive transforms are rejected.
pub fn simple_alpha(payload: Option<&[u8]>) -> Result<f64, String> {
    let Some(payload) = payload else { return Ok(255.0) };
    let mut r = BitReader::new(payload);
    let add = r.read_ubits(1)?;
    let multiply = r.read_ubits(1)?;
    let bits = r.read_ubits(4)? as u32;
    let mut mult = [256i64; 4];
    if multiply != 0 {
        for m in &mut mult {
            *m = r.read_sbits(bits)?;
        }
    }
    let mut adds = [0i64; 4];
    if add != 0 {
        for a in &mut adds {
            *a = r.read_sbits(bits)?;
        }
    }
    if mult[..3] != [256; 3] || adds.iter().any(|&a| a != 0) || !(0..=256).contains(&mult[3]) {
        return Err("RGB tint/additive color transforms require binary editing".into());
    }
    Ok(mult[3] as f64 * 255.0 / 256.0)
}

/// Metadata the authoring codec drops (non-zero stage origin, fractional rate, shape4 flags) keeps a movie binary.
pub fn artwork_metadata_supported(movie: &Movie) -> Result<bool, String> {
    let mut r = BitReader::new(&movie.header);
    let rect = Rect::parse(&mut r)?;
    r.align();
    if rect.xmin != 0 || rect.ymin != 0 || r.read_ui16()? % 256 != 0 {
        return Ok(false);
    }
    for tag in movie.tags.iter().filter(|t| t.code == 83) {
        let mut r = BitReader::new(&tag.payload);
        r.read_ui16()?;
        Rect::parse(&mut r)?;
        r.align();
        Rect::parse(&mut r)?;
        r.align();
        if r.read_ui8()? != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Strict splitter: the stream must end exactly at a zero-length End tag.
pub fn split_tags(stream: &[u8]) -> Result<Vec<MovieTag>, String> {
    let mut tags = Vec::new();
    let mut offset = 0;
    while offset < stream.len() {
        let start = offset;
        if offset + 2 > stream.len() {
            return Err("Truncated SWF tag header".into());
        }
        let header = u16::from_le_bytes([stream[offset], stream[offset + 1]]);
        offset += 2;
        let (code, mut length) = (header >> 6, (header & 63) as usize);
        if length == 63 {
            if offset + 4 > stream.len() {
                return Err("Truncated long SWF tag header".into());
            }
            length = u32::from_le_bytes(stream[offset..offset + 4].try_into().unwrap()) as usize;
            offset += 4;
        }
        if offset + length > stream.len() {
            return Err(format!("Truncated SWF tag {code}"));
        }
        let payload = stream[offset..offset + length].to_vec();
        offset += length;
        tags.push(MovieTag { code, payload, encoded: stream[start..offset].to_vec() });
        if code == 0 {
            if length != 0 || offset != stream.len() {
                return Err("Data after End tag or nonempty End tag".into());
            }
            return Ok(tags);
        }
    }
    Err("SWF tag stream has no End tag".into())
}

/// A strict zlib decompress rejects a stream cut before its checksum; flate2's reader does not.
fn zlib_complete(stream: &[u8]) -> Result<(), String> {
    let mut z = flate2::Decompress::new(true);
    let mut sink = Vec::with_capacity(1 << 16);
    loop {
        sink.clear();
        let before = z.total_in();
        let status = z
            .decompress_vec(&stream[z.total_in() as usize..], &mut sink, flate2::FlushDecompress::None)
            .map_err(|e| format!("Invalid compressed SWF: {e}"))?;
        if status == flate2::Status::StreamEnd {
            return Ok(());
        }
        if z.total_in() == before && sink.is_empty() {
            return Err("Invalid compressed SWF: incomplete or truncated stream".into());
        }
    }
}

#[derive(Debug, Clone)]
pub struct Movie {
    pub original: Vec<u8>,
    pub signature: Signature,
    pub version: u8,
    /// FrameSize RECT + frame rate + frame count.
    pub header: Vec<u8>,
    pub tags: Vec<MovieTag>,
}

impl Movie {
    pub fn new(data: &[u8]) -> Result<Self, String> {
        if data.len() < 9 || !(data.starts_with(b"FWS") || data.starts_with(b"CWS")) {
            return Err("Only FWS and CWS SWFs are supported (ZWS/GFX require conversion)".into());
        }
        let decoded = container::decompress(data).map_err(|e| format!("Invalid compressed SWF: {e}"))?;
        if decoded.signature == Signature::Zlib {
            zlib_complete(&data[8..])?;
        }
        let body = decoded.body;
        if body.len() + 8 != u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize {
            return Err("SWF file length does not match its decompressed contents".into());
        }
        let first = *body.first().ok_or("Truncated SWF movie header")?;
        let rect_size = (5 + 4 * (first >> 3) as usize).div_ceil(8);
        let offset = rect_size + 4;
        if offset > body.len() {
            return Err("Truncated SWF movie header".into());
        }
        Ok(Self {
            original: data.to_vec(),
            signature: decoded.signature,
            version: decoded.version,
            header: body[..offset].to_vec(),
            tags: split_tags(&body[offset..])?,
        })
    }

    pub fn assemble(&self, tags: Option<&[MovieTag]>) -> Result<Vec<u8>, String> {
        let tags = match tags {
            None => return Ok(self.original.clone()),
            Some(t) if t == self.tags.as_slice() => return Ok(self.original.clone()),
            Some(t) => t,
        };
        let mut body = self.header.clone();
        for tag in tags {
            body.extend_from_slice(&tag.encoded);
        }
        split_tags(&body[self.header.len()..])?;
        container::assemble(self.signature, self.version, &body)
    }

    pub fn replace_tag(&self, index: usize, payload: &[u8]) -> Result<Vec<u8>, String> {
        let tag = &self.tags[index];
        if tag.code <= 1 {
            return Err("End and ShowFrame control tags cannot be replaced".into());
        }
        if tag.character_id().is_some() && payload.get(..2) != tag.payload.get(..2) {
            return Err("Replacement must preserve the character ID".into());
        }
        if tag.code == 39 {
            if payload.len() < 4 {
                return Err("Truncated DefineSprite".into());
            }
            split_tags(&payload[4..])?;
        }
        let mut tags = self.tags.clone();
        tags[index] = MovieTag::new(tag.code, payload)?;
        self.assemble(Some(&tags))
    }

    pub fn replace_shape(&self, character_id: u16, shape: &ShapeDef) -> Result<Vec<u8>, String> {
        for (index, tag) in self.tags.iter().enumerate() {
            if SHAPE_CODES.contains(&tag.code) && tag.character_id() == Some(character_id) {
                let mut shape = shape.clone();
                shape.shape_id = character_id;
                shape.shape_version = SHAPE_CODES.iter().position(|&c| c == tag.code).unwrap() as u8 + 1;
                let (_, payload) = write_tag(&SwfTag::DefineShape(DefineShapeTag { shape, tag_id: tag.code }))?;
                return self.replace_tag(index, &payload);
            }
        }
        Err(format!("No editable vector shape with character ID {character_id}"))
    }
}
