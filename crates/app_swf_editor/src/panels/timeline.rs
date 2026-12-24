use std::time::Instant;

use ui_kit::dear_app::imgui::Ui;
use ui_kit::widgets::scaled;

use crate::app::SwfEditorApp;
use crate::document::Mode;

pub fn draw(ui: &Ui, app: &mut SwfEditorApp) {
    if app.core.document.mode == Mode::Binary {
        super::stage::draw_timeline(ui, app);
        return;
    }
    let _disabled = ui.begin_disabled_with_cond(!app.core.visual());
    let core = &mut app.core;
    let total = core.scene().total_frames().max(1);

    if ui.button("<<##swf_tl") {
        core.scene_mut().current_frame = 0;
    }
    ui.same_line();
    if ui.button(format!("{}##swf_play", if core.scene().playing { "||" } else { ">" })) {
        let scene = core.scene_mut();
        scene.playing = !scene.playing;
        app.panels.last_frame_time = Instant::now();
    }
    ui.same_line();
    if ui.button(">>##swf_tl") {
        core.scene_mut().current_frame = total - 1;
    }
    ui.same_line();
    ui.text(format!("Frame {} / {total}", core.scene().current_frame + 1));

    if core.scene().playing && app.panels.last_frame_time.elapsed().as_secs_f64() >= 1.0 / core.scene().fps.max(1.0) {
        let scene = core.scene_mut();
        scene.current_frame = (scene.current_frame + 1) % total;
        app.panels.last_frame_time = Instant::now();
    }

    let mut frame = core.scene().current_frame as i32;
    if ui.slider("##swf_scrub", 0, total as i32 - 1, &mut frame) {
        let scene = core.scene_mut();
        scene.current_frame = frame.max(0) as usize;
        scene.playing = false;
    }
    ui.separator();

    let mut insert = None;
    if ui.button("Append frame") {
        core.push_undo("Append keyframe");
        core.scene_mut().current_frame = total;
        insert = Some((total, false));
    }
    ui.same_line();
    if ui.button("Insert keyframe") {
        core.push_undo("Insert keyframe");
        insert = Some((core.scene().current_frame, false));
    }
    ui.same_line();
    if ui.button("Blank keyframe") {
        core.push_undo("Blank keyframe");
        insert = Some((core.scene().current_frame, true));
    }
    if let Some((at, blank)) = insert {
        if let Err(e) = core.scene_mut().insert_keyframe(at, blank) {
            core.report_error(e);
        }
    }

    let scene = core.scene();
    if let Some(kf) = scene.layers.get(scene.active_layer_index).and_then(|l| l.keyframe_at(scene.current_frame)) {
        let mut duration = kf.duration as i32;
        let mut label = kf.label.clone();
        if ui.slider("Hold frames##swf", 1, 600, &mut duration) {
            core.set_keyframe_duration(duration.max(1) as usize);
        }
        if ui.input_text("Frame label##swf", &mut label).build() {
            core.push_undo("Frame label");
            let scene = core.scene_mut();
            let (layer, frame) = (scene.active_layer_index, scene.current_frame);
            if let Some(kf) = scene.layers[layer].keyframe_at_mut(frame) {
                kf.label = label;
            }
        }
    }

    ui.checkbox("Onion Skin##swf", &mut app.canvas.onion_skin);
    if app.canvas.onion_skin {
        ui.same_line();
        let mut range = app.canvas.onion_range as i32;
        if ui.slider("Range##onion", 1, 5, &mut range) {
            app.canvas.onion_range = range.clamp(1, 5) as usize;
        }
    }
    ui.separator();
    draw_frame_grid(ui, app, total);
}

fn draw_frame_grid(ui: &Ui, app: &SwfEditorApp, total: usize) {
    let (cell_w, cell_h, gap) = (scaled(ui, 12.0), scaled(ui, 20.0), scaled(ui, 2.0));
    let scene = app.core.scene();
    let dl = ui.get_window_draw_list();
    let origin = ui.cursor_screen_pos();
    for (li, layer) in scene.layers.iter().enumerate() {
        let y = origin[1] + li as f32 * (cell_h + gap);
        for f in 0..total.min(80) {
            let x = origin[0] + f as f32 * cell_w;
            let kf = layer.keyframe_at(f);
            let color = if f == scene.current_frame {
                [0.3, 0.6, 1.0, 0.5]
            } else if kf.is_some() {
                [0.8, 0.8, 0.8, 1.0]
            } else {
                [0.3, 0.3, 0.3, 1.0]
            };
            dl.add_rect([x, y], [x + cell_w - 1.0, y + cell_h - 1.0], color).filled(true).build();
            if kf.is_some_and(|k| k.frame == f) {
                dl.add_circle([x + cell_w / 2.0, y + cell_h / 2.0], scaled(ui, 3.0), [1.0, 1.0, 1.0, 1.0]).filled(true).build();
            }
        }
    }
    ui.dummy([80.0 * cell_w, scene.layers.len() as f32 * (cell_h + gap)]);
}
