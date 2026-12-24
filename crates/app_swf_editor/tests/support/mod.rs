#![allow(dead_code)]

use std::path::Path;

use app_swf_editor::movie::{Movie, MovieTag};
use app_swf_editor::scene::{AffineTransform, EditorDisplayEntry, SwfScene};
use serde_json::json;
use swf_native::project::build_document;
use swf_native::svg_io::svg_to_shapes;
use swf_native::writer::write_swf;

pub const SOURCE: &str = "package { import flash.display.MovieClip;
public class B21_Fixture extends MovieClip {
public function B21_Fixture() {} public function value():int { return 7; }
} }";
pub const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg"><rect width="40" height="30" fill="#ffffff"/></svg>"##;

pub fn replacement() -> String {
    SOURCE.replace("return 7", "return 42")
}

pub fn artwork_scene() -> SwfScene {
    let mut scene = SwfScene::default();
    let shape = svg_to_shapes(SVG).unwrap().remove(0);
    let id = shape.shape_id;
    scene.library_symbols.insert(id, shape);
    let t = AffineTransform { x: 75.0, y: 55.0, scale_x: 2.0, rotation: 30.0, ..AffineTransform::default() };
    scene.layers[0].keyframes[0].display_list.push(EditorDisplayEntry::new(id, t));
    scene
}

pub fn build_scene(scene: &SwfScene) -> Vec<u8> {
    let project = scene.to_authoring_project(17).unwrap();
    write_swf(&build_document(&project, Path::new(".")).unwrap(), None).unwrap()
}

/// An AS3 movie plus one opaque unknown tag before End.
pub fn compiled() -> Vec<u8> {
    let project = json!({"canvas": [128, 64], "scripts": ["Fixture.as"],
        "script_sources": {"Fixture.as": SOURCE},
        "exports": [{"character": 0, "class": "B21_Fixture"}]});
    let data = write_swf(&build_document(&project, Path::new(".")).unwrap(), None).unwrap();
    let movie = Movie::new(&data).unwrap();
    let mut tags = movie.tags[..movie.tags.len() - 1].to_vec();
    tags.push(MovieTag::new(222, b"keep opaque\x00\xff").unwrap());
    tags.push(movie.tags.last().unwrap().clone());
    movie.assemble(Some(&tags)).unwrap()
}
