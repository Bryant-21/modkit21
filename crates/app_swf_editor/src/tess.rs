//! CPU tessellation of a shape into coloured triangles in shape-local pixels (lyon: nonzero fill, round joins/caps on strokes).

use lyon_tessellation::geom::point;
use lyon_tessellation::path::Path;
use lyon_tessellation::{
    BuffersBuilder, FillOptions, FillTessellator, FillVertex, LineCap, LineJoin, StrokeOptions, StrokeTessellator,
    StrokeVertex, VertexBuffers,
};
use swf_native::shapes::ShapeDef;
use swf_native::svg_io::{Segment, bucket_edges, fill_color, stitch};
use swf_native::types::{AnyLineStyle, Rgba};

const TOLERANCE: f32 = 0.05;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    pub positions: Vec<[f32; 2]>,
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
}

impl Mesh {
    fn append(&mut self, buffers: VertexBuffers<[f32; 2], u32>, color: Rgba) {
        let base = self.positions.len() as u32;
        self.colors.extend(std::iter::repeat_n([color.r, color.g, color.b, color.a], buffers.vertices.len()));
        self.positions.extend(buffers.vertices);
        self.indices.extend(buffers.indices.into_iter().map(|i| i + base));
    }

    /// Sum of triangle areas (pixels²).
    pub fn area(&self) -> f64 {
        self.indices
            .chunks_exact(3)
            .map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| self.positions[i as usize]);
                (((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])) as f64 / 2.0).abs()
            })
            .sum()
    }
}

fn contour_path(contours: &[Vec<Segment>], close_when_joined: bool) -> Path {
    let px = |x: i64, y: i64| point(x as f32 / 20.0, y as f32 / 20.0);
    let mut b = Path::builder();
    for contour in contours {
        let first = contour[0];
        b.begin(px(first.sx, first.sy));
        for s in contour {
            match s.control {
                None => b.line_to(px(s.ex, s.ey)),
                Some((cx, cy)) => b.quadratic_bezier_to(px(cx, cy), px(s.ex, s.ey)),
            };
        }
        let last = contour[contour.len() - 1];
        b.end(close_when_joined && (last.ex, last.ey) == (first.sx, first.sy));
    }
    b.build()
}

pub fn line_color(style: &AnyLineStyle) -> Option<Rgba> {
    match style {
        AnyLineStyle::Basic(s) => Some(s.color),
        AnyLineStyle::Extended(s) => s.color,
    }
}

pub fn line_width(style: &AnyLineStyle) -> i64 {
    match style {
        AnyLineStyle::Basic(s) => s.width,
        AnyLineStyle::Extended(s) => s.width,
    }
}

pub fn tessellate(shape: &ShapeDef) -> Mesh {
    let (fills, lines) = bucket_edges(shape);
    let mut mesh = Mesh::default();
    let mut fill = FillTessellator::new();
    for (style, segments) in &fills {
        let Some(color) = fill_color(style) else { continue };
        let path = contour_path(&stitch(segments), true);
        let mut buffers = VertexBuffers::new();
        let options = FillOptions::non_zero().with_tolerance(TOLERANCE);
        let ok = fill.tessellate_path(&path, &options, &mut BuffersBuilder::new(&mut buffers, |v: FillVertex| v.position().to_array()));
        if ok.is_ok() {
            mesh.append(buffers, color);
        }
    }
    let mut stroke = StrokeTessellator::new();
    for (style, segments) in &lines {
        let Some(color) = line_color(style) else { continue };
        let path = contour_path(&stitch(segments), true);
        let width = (line_width(style) as f32 / 20.0).max(1.0);
        let options = StrokeOptions::tolerance(TOLERANCE)
            .with_line_width(width)
            .with_line_join(LineJoin::Round)
            .with_line_cap(LineCap::Round);
        let mut buffers = VertexBuffers::new();
        let ok = stroke.tessellate_path(&path, &options, &mut BuffersBuilder::new(&mut buffers, |v: StrokeVertex| v.position().to_array()));
        if ok.is_ok() {
            mesh.append(buffers, color);
        }
    }
    mesh
}
