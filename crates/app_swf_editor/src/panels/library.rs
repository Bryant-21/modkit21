use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use indexmap::IndexSet;
use swf_native::library_assets::encoded_geometry;
use ui_kit::dear_app::imgui::{ListClipper, MouseButton, NumericFormat, Ui};

use ui_kit::widgets::{scaled, semantic_color};

use crate::app::SwfEditorApp;
use crate::library::catalog::{Asset, Entry, Filters, source_stamp};
use crate::library::controller::LibraryController;
use crate::textures::{Pixels, TextureSlots};

pub const GAMES: [(&str, &str); 6] = [
    ("fo4", "Fallout 4"),
    ("skyrimse", "Skyrim SE"),
    ("starfield", "Starfield"),
    ("fo76", "Fallout 76"),
    ("fo3", "Fallout 3"),
    ("fnv", "Fallout: NV"),
];
const THUMB_SIZES: [u32; 3] = [64, 96, 128];
const MAX_TEXTURES: usize = 128;
const SEARCH_DELAY: Duration = Duration::from_millis(150);

/// Document generation, active layer, frame and asset key a placement waits on.
type PendingPlace = (u64, usize, usize, String);

pub struct LibraryPanel {
    db_paths: HashMap<String, PathBuf>,
    pub game_idx: usize,
    pub source_filter: usize,
    pub category_idx: usize,
    pub source_idx: usize,
    pub thumb_size_idx: usize,
    pub search_query: String,
    pub trace_threshold: i32,
    categories: Vec<String>,
    sources: Vec<String>,
    search_at: Option<Instant>,
    scroll_reset: bool,
    pending_place: Option<PendingPlace>,
    /// Uploaded or queued preview textures, least recently drawn first.
    textures: IndexSet<String>,
    uploads: usize,
    pub controller: LibraryController,
}

fn texture_key(asset_key: &str, size: u32) -> String {
    format!("library:{asset_key}:{size}")
}

impl LibraryPanel {
    /// `<db_dir>/<game>_swf_shapes.db` per game, `swf_user_shapes.db` and `swf_library_cache` beside them.
    pub fn new(db_dir: &Path) -> Self {
        let paths = GAMES.iter().map(|(g, _)| ((*g).to_string(), db_dir.join(format!("{g}_swf_shapes.db")))).collect();
        Self::with_paths(paths, &db_dir.join("swf_user_shapes.db"), &db_dir.join("swf_library_cache"))
    }

    pub fn with_paths(db_paths: HashMap<String, PathBuf>, user_db: &Path, cache_dir: &Path) -> Self {
        let controller = LibraryController::new(db_paths.get("fo4").map(PathBuf::as_path), user_db, cache_dir, "fo4");
        Self {
            db_paths,
            game_idx: 0,
            source_filter: 0,
            category_idx: 0,
            source_idx: 0,
            thumb_size_idx: 1,
            search_query: String::new(),
            trace_threshold: 128,
            categories: vec!["All categories".into()],
            sources: vec!["All source movies".into()],
            search_at: None,
            scroll_reset: false,
            pending_place: None,
            textures: IndexSet::new(),
            uploads: 0,
            controller,
        }
    }

    pub fn search_now(&mut self) {
        self.search_at = None;
        self.pending_place = None;
        self.scroll_reset = true;
        let pick = |list: &[String], i: usize| if i > 0 { list.get(i).cloned().unwrap_or_default() } else { String::new() };
        let filters = Filters {
            query: self.search_query.clone(),
            category: pick(&self.categories, self.category_idx),
            origin: ["all", "base", "user"][self.source_filter.min(2)].into(),
            source: pick(&self.sources, self.source_idx),
        };
        self.controller.search(Some(filters), false);
    }

    pub fn set_game(&mut self, index: usize) {
        self.game_idx = index;
        (self.category_idx, self.source_idx, self.source_filter) = (0, 0, 0);
        self.search_query.clear();
        self.categories = vec!["All categories".into()];
        self.sources = vec!["All source movies".into()];
        self.pending_place = None;
        self.scroll_reset = true;
        let game = GAMES[index].0;
        self.controller.set_source(self.db_paths.get(game).map(PathBuf::as_path), game);
    }

    pub fn pause(&mut self) {
        self.pending_place = None;
        self.controller.pause();
    }

    pub fn close(&mut self, textures: &mut TextureSlots) {
        self.controller.close();
        for key in self.textures.drain(..) {
            textures.clear(&key);
        }
    }

    /// The asset to place: selected now, placed by `poll` once its geometry has loaded.
    pub fn request_place(&mut self, app: &mut SwfEditorApp, asset: Option<Asset>) {
        if !app.core.visual() {
            app.core.report_error("Library placement is available in vector artwork projects");
            return;
        }
        let Some(asset) = asset.or_else(|| self.controller.selection.clone()) else { return };
        let scene = app.core.scene();
        self.pending_place = Some((app.generation(), scene.active_layer_index, scene.current_frame, asset.key.clone()));
        self.controller.select(Some(asset));
        self.poll(app);
    }

    pub fn has_pending_place(&self) -> bool {
        self.pending_place.is_some()
    }

    pub fn poll(&mut self, app: &mut SwfEditorApp) {
        self.controller.poll();
        if self.search_at.is_some_and(|t| Instant::now() >= t) {
            self.search_now();
        }
        self.categories = std::iter::once("All categories".to_string()).chain(self.controller.categories.iter().cloned()).collect();
        self.sources = std::iter::once("All source movies".to_string()).chain(self.controller.sources_list.iter().cloned()).collect();
        self.category_idx = self.category_idx.min(self.categories.len() - 1);
        self.source_idx = self.source_idx.min(self.sources.len() - 1);
        let Some((generation, layer, frame, key)) = self.pending_place.clone() else { return };
        let scene = app.core.scene();
        let selected = self.controller.selection.clone();
        if generation != app.generation()
            || scene.active_layer_index != layer
            || scene.current_frame != frame
            || selected.as_ref().is_none_or(|s| s.key != key)
            || app.pending().is_some()
        {
            self.pending_place = None;
        } else if !self.controller.selection_error.is_empty() {
            app.core.report_error(self.controller.selection_error.clone());
            self.pending_place = None;
        } else if let Some(shape) = self.controller.shape.clone() {
            let selected = selected.unwrap();
            if source_stamp(&selected.source_path) != selected.source_stamp {
                self.controller.search(None, true);
                app.core.report_error("Library source changed; select the refreshed asset before placing");
            } else {
                app.core.place_library_asset(&shape, &selected.name);
            }
            self.pending_place = None;
        }
    }

    pub fn save_selection(&mut self, app: &SwfEditorApp) {
        let result = (|| -> Result<Vec<Entry>, String> {
            let scene = app.core.scene();
            let source = app.core.document.path.as_deref().and_then(Path::file_name).map_or("Canvas artwork".into(), |n| n.to_string_lossy().into_owned());
            scene
                .selection
                .iter()
                .map(|&(li, ei)| {
                    let layer = &scene.layers[li];
                    let entry = layer.keyframe_at(scene.current_frame).and_then(|k| k.display_list.get(ei)).ok_or("Selection is out of date")?;
                    let shape = scene.library_symbols.get(&entry.shape_id).ok_or("Selected shape is missing")?;
                    let geometry = encoded_geometry(shape)?.to_json().into_bytes();
                    Ok((format!("{} #{}", layer.name, shape.shape_id), geometry, source.clone(), "Saved".to_string()))
                })
                .collect()
        })();
        match result {
            Ok(entries) => {
                self.controller.save_assets(entries);
            }
            Err(e) => self.controller.import_status = format!("Cannot save selection: {e}"),
        }
    }

    /// The preview texture, queued for upload (at most two per frame) when its pixels are ready.
    fn texture(&mut self, textures: &mut TextureSlots, asset_key: &str, size: u32) -> Option<ui_kit::dear_app::imgui::ManagedTextureId> {
        let key = texture_key(asset_key, size);
        if let Some(i) = self.textures.get_index_of(&key) {
            self.textures.move_index(i, self.textures.len() - 1);
            return textures.get(&key).map(|(id, _)| id);
        }
        let pixel_key = (asset_key.to_string(), size);
        let pixels = self.controller.pixels.get(&pixel_key)?;
        if self.controller.errors.contains_key(&pixel_key) || self.uploads >= 2 {
            return None;
        }
        self.uploads += 1;
        textures.set(&key, Pixels { width: size, height: size, rgba: pixels.clone() });
        self.textures.insert(key);
        while self.textures.len() > MAX_TEXTURES {
            if let Some(old) = self.textures.shift_remove_index(0) {
                textures.clear(&old);
            }
        }
        None
    }

    /// Queues one ready preview outside the per-frame upload budget; true when it is cached.
    pub fn queue_preview_texture(&mut self, textures: &mut TextureSlots, asset_key: &str, size: u32) -> bool {
        self.uploads = 0;
        self.texture(textures, asset_key, size);
        self.textures.contains(&texture_key(asset_key, size))
    }

    pub fn texture_count(&self) -> usize {
        self.textures.len()
    }
}

fn fit_label(ui: &Ui, text: &str, width: f32) -> String {
    if ui.calc_text_size(text)[0] <= width {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() && ui.calc_text_size(format!("{}…", chars.iter().collect::<String>()))[0] > width {
        chars.pop();
    }
    format!("{}…", chars.into_iter().collect::<String>())
}

pub fn draw(ui: &Ui, app: &mut SwfEditorApp) {
    let Some(mut panel) = app.library.take() else {
        ui.text_wrapped("The vector library is unavailable.");
        return;
    };
    panel.poll(app);
    toolbar(ui, &mut panel);
    ui.separator();
    let c = &mut panel.controller;
    ui.text_disabled(&c.status);
    if !c.error.is_empty() {
        ui.text_wrapped(&c.error);
        if ui.button("Retry library") {
            c.retry();
        }
    } else if c.total == 0 && !c.loading() {
        ui.text_wrapped("No matching assets. Import your artwork below or build game libraries in Settings > Indexes.");
    }
    gallery(ui, &mut panel, app);
    ui.separator();
    ui.child_window("##swf_lib_details").size([0.0, 0.0]).build(ui, || details(ui, &mut panel, app));
    app.library = Some(panel);
}

fn toolbar(ui: &Ui, panel: &mut LibraryPanel) {
    ui.set_next_item_width((ui.content_region_avail()[0] - scaled(ui, 100.0)).max(scaled(ui, 110.0)));
    let labels: Vec<&str> = GAMES.iter().map(|(_, l)| *l).collect();
    let mut game = panel.game_idx;
    if ui.combo_simple_string("##swf_lib_game", &mut game, &labels) {
        panel.set_game(game);
    }
    ui.same_line();
    ui.set_next_item_width(scaled(ui, 85.0));
    let sizes: Vec<String> = THUMB_SIZES.iter().map(|s| format!("{s} px")).collect();
    if ui.combo_simple_string("##swf_lib_size", &mut panel.thumb_size_idx, &sizes) {
        panel.controller.pause();
    }
    ui.set_next_item_width(-1.0);
    if ui.input_text("##swf_lib_search", &mut panel.search_query).hint("Search names, tags, source movies").build() {
        panel.search_at = Some(Instant::now() + SEARCH_DELAY);
    }
    ui.set_next_item_width((ui.content_region_avail()[0] - scaled(ui, 93.0)).max(scaled(ui, 100.0)));
    let category_changed = ui.combo_simple_string("##swf_lib_cat", &mut panel.category_idx, &panel.categories);
    ui.same_line();
    ui.set_next_item_width(scaled(ui, 85.0));
    let origin_changed = ui.combo_simple_string("##swf_lib_origin", &mut panel.source_filter, &["All", "Base", "User"]);
    ui.set_next_item_width(-1.0);
    let source_changed = ui.combo_simple_string("##swf_lib_source", &mut panel.source_idx, &panel.sources);
    if category_changed || origin_changed || source_changed {
        panel.search_now();
    }
}

fn gallery(ui: &Ui, panel: &mut LibraryPanel, app: &mut SwfEditorApp) {
    let size = THUMB_SIZES[panel.thumb_size_idx.min(2)];
    panel.uploads = 0;
    let has_selection = panel.controller.selection.is_some();
    let height = (ui.content_region_avail()[1] - scaled(ui, if has_selection { 250.0 } else { 210.0 })).max(scaled(ui, 100.0));
    let mut wanted = Vec::new();
    let mut place = None;
    ui.child_window("##swf_lib_grid").size([0.0, height]).build(ui, || {
        if std::mem::take(&mut panel.scroll_reset) {
            ui.set_scroll_y(0.0);
        }
        let spacing = ui.clone_style().item_spacing();
        let width = ui.content_region_avail()[0];
        let columns = (((width + spacing[0]) / (size as f32 + spacing[0])) as usize).max(1);
        let line = ui.text_line_height();
        let row_height = size as f32 + line * 2.0 + spacing[1];
        let total = panel.controller.total;
        let mut clipper = ListClipper::new(total.div_ceil(columns)).items_height(row_height).begin(ui);
        while clipper.step() {
            for row in clipper.display_range() {
                for column in 0..columns {
                    let index = row * columns + column;
                    if index >= total {
                        break;
                    }
                    let asset = panel.controller.asset_at(index);
                    let cursor = ui.cursor_screen_pos();
                    ui.invisible_button(format!("asset##{index}"), [size as f32, row_height - spacing[1]]);
                    let end = [cursor[0] + size as f32, cursor[1] + size as f32];
                    let texture = asset.as_ref().and_then(|a| panel.texture(&mut app.textures, &a.key, size));
                    let dl = ui.get_window_draw_list();
                    dl.add_rect(cursor, end, [0.196, 0.173, 0.161, 1.0]).filled(true).rounding(5.0).build();
                    let error_key = asset.as_ref().map(|a| (a.key.clone(), size));
                    match texture {
                        Some(id) => dl.add_image(id, cursor, end, [0.0, 0.0], [1.0, 1.0], [1.0, 1.0, 1.0, 1.0]),
                        None => {
                            let unavailable = error_key.as_ref().is_some_and(|k| panel.controller.errors.contains_key(k));
                            let label = if unavailable { "Unavailable" } else { "Loading…" };
                            dl.add_text([cursor[0] + scaled(ui, 5.0), cursor[1] + size as f32 / 2.0 - scaled(ui, 7.0)], semantic_color(ui, "muted"), label);
                        }
                    }
                    if let Some(asset) = asset {
                        let c = &panel.controller;
                        if c.selection.as_ref().is_some_and(|s| s.key == asset.key) {
                            dl.add_rect(cursor, end, semantic_color(ui, "accent")).rounding(5.0).thickness(2.0).build();
                        }
                        let clicked = ui.is_item_clicked();
                        if ui.is_item_hovered() {
                            let mut tip = format!("{}\n{} • character {}\n{}\nDouble-click to place", asset.name, asset.source_swf, asset.source_tag, asset.tags);
                            if let Some(e) = error_key.as_ref().and_then(|k| c.errors.get(k)) {
                                tip += &format!("\n{e}");
                            }
                            if let Some(w) = c.warnings.get(&asset.key) {
                                tip += &format!("\n{w}");
                            }
                            ui.set_tooltip(tip);
                            if ui.is_mouse_double_clicked(MouseButton::Left) {
                                place = Some(asset.clone());
                            }
                        }
                        let source = Path::new(&asset.source_swf).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                        dl.add_text([cursor[0], end[1] + 1.0], semantic_color(ui, "text"), fit_label(ui, &asset.name, size as f32));
                        dl.add_text([cursor[0], end[1] + 1.0 + line], semantic_color(ui, "muted"), fit_label(ui, &source, size as f32));
                        if clicked {
                            panel.controller.select(Some(asset.clone()));
                        }
                        wanted.push(asset);
                    }
                    if column + 1 < columns && index + 1 < total {
                        ui.same_line();
                    }
                }
            }
        }
    });
    panel.controller.want_previews(&wanted, size);
    if let Some(asset) = place {
        panel.request_place(app, Some(asset));
    }
}

fn details(ui: &Ui, panel: &mut LibraryPanel, app: &mut SwfEditorApp) {
    let c = &mut panel.controller;
    if c.importing() && ui.button("Cancel library import") {
        c.cancel_import();
    }
    let asset = c.selection.clone();
    match &asset {
        Some(a) => {
            ui.text_wrapped(&a.name);
            ui.text_disabled(format!("{} • #{} • {} KB", a.source_swf, a.source_tag, crate::commands::group_digits(a.geometry_bytes / 1024)));
            if !c.selection_error.is_empty() {
                ui.text_wrapped(&c.selection_error);
            } else if let Some(w) = c.warnings.get(&a.key) {
                ui.text_wrapped(w);
            }
        }
        None => ui.text_wrapped("Select an asset to inspect. Double-click to place."),
    }
    {
        let _d = ui.begin_disabled_with_cond(asset.is_none() || !app.core.visual());
        if ui.button("Place selected") {
            panel.request_place(app, None);
        }
    }
    ui.same_line();
    {
        let _d = ui.begin_disabled_with_cond(panel.controller.importing());
        if ui.button("Import artwork…") {
            let filters = [("Artwork", "*.svg;*.png;*.jpg;*.jpeg;*.bmp;*.dds;*.swf")];
            if let Some(path) = ui_kit::dialogs::pick_file("Copy vector artwork into User library", &filters, "") {
                panel.controller.request_import(&path, panel.trace_threshold.clamp(0, 255) as u8);
            }
        }
    }
    {
        let disabled = panel.controller.importing() || !app.core.visual() || app.core.scene().selection.is_empty();
        let _d = ui.begin_disabled_with_cond(disabled);
        if ui.button("Save selected shapes to User library") {
            panel.save_selection(app);
        }
        if ui.is_item_hovered() {
            ui.set_tooltip("Copy each selected shape’s original geometry and paint. Use Save project to preserve its canvas position, rotation, scale and instance opacity.");
        }
    }
    ui.set_next_item_width(-1.0);
    ui.slider_config("##swf_trace_threshold", 0, 255).display_format(NumericFormat::new("Raster threshold: %d").expect("static format")).build(&mut panel.trace_threshold);
    if ui.is_item_hovered() {
        ui.set_tooltip("Raster import traces bright artwork on a dark background. SVG and SWF keep their vector geometry.");
    }
    let c = &mut panel.controller;
    if !c.import_status.is_empty() {
        ui.text_wrapped(&c.import_status);
    }
    if panel.pending_place.is_some() && c.geometry.is_none() {
        ui.text_disabled("Loading selected geometry…");
    }
    if !c.selection_error.is_empty() && ui.button("Retry selected asset") {
        c.retry();
    }
}
