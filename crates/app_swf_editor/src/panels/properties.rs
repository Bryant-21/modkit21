use swf_native::types::Rgba;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::widgets::scaled;

use crate::app::SwfEditorApp;
use crate::core::Core;
use crate::document::Mode;

const PALETTE: [(&str, [f32; 4]); 6] = [
    ("White 100%", [1.0, 1.0, 1.0, 1.0]),
    ("White 60%", [1.0, 1.0, 1.0, 0.6]),
    ("White 40%", [1.0, 1.0, 1.0, 0.4]),
    ("White 25%", [1.0, 1.0, 1.0, 0.25]),
    ("Black", [0.0, 0.0, 0.0, 1.0]),
    ("BG Gray", [0.2, 0.2, 0.2, 1.0]),
];

pub fn draw(ui: &Ui, app: &mut SwfEditorApp) {
    if app.core.document.mode == Mode::Binary {
        super::stage::draw_properties(ui, app);
        return;
    }
    let core = &mut app.core;
    let _disabled = ui.begin_disabled_with_cond(!core.visual());
    let _width = ui.push_item_width(-scaled(ui, 125.0));
    match core.scene().selection.len() {
        0 => canvas_properties(ui, core),
        1 => shape_properties(ui, core),
        n => {
            ui.text(format!("{n} shapes selected"));
            ui.separator();
            ui.text("Shared properties shown as '---'");
        }
    }
}

fn canvas_properties(ui: &Ui, core: &mut Core) {
    ui.text("Canvas");
    ui.separator();
    let scene = core.scene();
    ui.text(format!("Size: {} x {}", scene.canvas_width, scene.canvas_height));
    if core.visual() {
        let mut fps = scene.fps as i32;
        if ui.slider("FPS##swf_fps", 1, 60, &mut fps) {
            core.push_undo("Change FPS");
            core.scene_mut().fps = f64::from(fps);
        }
    } else {
        ui.text(format!("FPS: {}", scene.fps));
    }
    let scene = core.scene();
    ui.text(format!("Frames: {}", scene.total_frames()));
    ui.text(format!("Layers: {}", scene.layers.len()));
    ui.text(format!("Shapes: {}", scene.library_symbols.len()));
    ui.separator();
    ui.text("BG Color");
    let b = scene.background;
    let mut bg = [b.r, b.g, b.b].map(|v| f32::from(v) / 255.0);
    if ui.color_edit3("##bg_color", &mut bg) {
        core.push_undo("Canvas color");
        let c = bg.map(|v| (v * 255.0) as u8);
        core.scene_mut().background = Rgba::new(c[0], c[1], c[2], 255);
    }
}

fn shape_properties(ui: &Ui, core: &mut Core) {
    let (li, ei) = core.scene().selection[0];
    let frame = core.scene().current_frame;
    let Some(layer) = core.scene().layers.get(li) else { return };
    let locked = layer.locked;
    let Some(entry) = layer.keyframe_at(frame).and_then(|k| k.display_list.get(ei)).cloned() else { return };
    let (w, h) = (core.scene().canvas_width as f32, core.scene().canvas_height as f32);

    ui.text("Transform");
    ui.separator();
    let _locked = ui.begin_disabled_with_cond(locked);
    let t = entry.transform;
    let fields = [
        ("X", t.x, -w, w * 2.0),
        ("Y", t.y, -h, h * 2.0),
        ("Scale X", t.scale_x, -10.0, 10.0),
        ("Scale Y", t.scale_y, -10.0, 10.0),
        ("Rotation", t.rotation, -360.0, 360.0),
    ];
    let mut edited = None;
    for (i, (label, value, lo, hi)) in fields.into_iter().enumerate() {
        let mut v = value as f32;
        if ui.slider(format!("{label}##swf"), lo, hi, &mut v) {
            edited = Some((i, f64::from(v)));
        }
    }
    let mut alpha = entry.color_alpha as i32;
    let alpha_changed = ui.slider("Instance alpha##swf", 0, 255, &mut alpha);
    let mut name = entry.instance_name.clone();
    let name_changed = ui.input_text("Instance name##swf", &mut name).build();

    let entry_mut = |core: &mut Core, label: &str, apply: &dyn Fn(&mut crate::scene::EditorDisplayEntry)| {
        core.push_undo(label);
        if let Some(e) = core.scene_mut().layers[li].keyframe_at_mut(frame).and_then(|k| k.display_list.get_mut(ei)) {
            apply(e);
        }
    };
    if let Some((i, v)) = edited {
        entry_mut(core, "Transform", &|e| {
            let t = &mut e.transform;
            *[&mut t.x, &mut t.y, &mut t.scale_x, &mut t.scale_y, &mut t.rotation].into_iter().nth(i).unwrap() = v;
        });
    }
    if alpha_changed {
        entry_mut(core, "Instance alpha", &|e| e.color_alpha = f64::from(alpha));
    }
    if name_changed {
        entry_mut(core, "Instance name", &|e| e.instance_name = name.clone());
    }

    ui.separator();
    ui.text("Fill Color");
    let color = core.scene().library_symbols.get(&entry.shape_id).and_then(|s| s.fill_styles.first()).and_then(|f| f.color);
    if let Some(c) = color {
        let mut rgba = [c.r, c.g, c.b, c.a].map(|v| f32::from(v) / 255.0);
        if ui.color_edit4("##fill_color", &mut rgba) {
            core.set_fill(entry.shape_id, rgba);
        }
    }
    ui.separator();
    ui.text("Palette");
    for (name, rgba) in PALETTE {
        if ui.color_button_config(format!("##{name}"), rgba).size([scaled(ui, 20.0), scaled(ui, 20.0)]).build() {
            core.set_fill(entry.shape_id, rgba);
        }
        ui.same_line();
        ui.text(name);
    }
}
