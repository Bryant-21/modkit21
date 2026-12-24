use ui_kit::widgets::icon_button;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use app_catalog_editor::tool::CatalogEditorTool;
use app_texture_tools::{bulk_copier::BulkCopier, texture_upgrader::TextureUpgraderTool, v22_upgrader::V22Upgrader};
use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use tool_window::ToolWindow;
use toolkit_shell::dock::DockWindow;
use toolkit_shell::exit_prompt::{draw_exit_modal, exit_vote};
use toolkit_shell::registry::WorkspaceSpec;
use toolkit_shell::tool_workspace::ToolWorkspace;
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::{ExitVote, InitCx, Workspace};
use ui_kit::dear_app::imgui::{FontId, Ui};

use crate::assets::{ArchlistCreatorTool, BsaExtractorTool, FolderRenamerTool, MassBsaTool, ModlistMergerTool};
use crate::audio::{AudioExtractorTool, GUN_FIRE_GUIDE, GunFireTool, LaserBeamTool};
use crate::dds::{DdsInspectorTool, DdsPngExporterTool, DdsResizerTool};
use crate::havok::{AnnotationExtractorTool, HavokConverterTool, HkxPackerTool, HkxViewerTool};
use crate::image_tools::{ColorReportTool, ImageQuantizerTool, ImageUpscalerTool, ImageUtilsTool};
use crate::nif_tools::{CollisionGeneratorTool, NifToFbxTool};
use crate::nif_validator::tool::NifValidatorTool;
use crate::playstation::PlayStationConverterTool;
use crate::subgraph::SubGraphMakerTool;
use crate::verified_creations::VerifiedCreationsTool;
use crate::worldspace_export::WorldspaceExportTool;

const ICON_FOLDER_OPEN: &str = "\u{f07c}";
const ICON_FLOPPY_DISK: &str = "\u{f0c7}";

/// `(workspace id, name, icon)` in registration order.
pub const WORKSPACES: [(&str, &str, &str); 30] = [
    ("dds_inspector", "DDS Inspector", "DDS"),
    ("dds_png", "DDS to PNG", "PNG"),
    ("dds_resizer", "DDS Resizer", "RSZ"),
    ("color_report", "Color Report", "CLR"),
    ("image_utils", "Image Utils", "IMG"),
    ("img_upscaler", "Image Upscaler", "UPS"),
    ("mat_copier", "Material Copier", "MCP"),
    ("mat_v22_upgrader", "BGSM v22+ Upgrader", "PBR"),
    ("texture_upgrader", "Texture Upgrader", "TUP"),
    ("img_quantizer", "Image Quantizer", "QNT"),
    ("audio_extractor", "Audio Extractor", "AXT"),
    ("gun_fire", "Gun Fire Generator", "GUN"),
    ("laser_beam", "Laser Beam Generator", "LSR"),
    ("annotation_extract", "Annotation Extractor", "ANN"),
    ("hkx_packer", "HKX Packer", "HKX"),
    ("hkx_viewer", "HKX Viewer", "HKV"),
    ("hkx_converter", "PS4 / HKX Converter", "HKC"),
    ("nif_validation_report", "NIF Validator", "VAL"),
    ("nif_collision", "NIF Collision Generator", "COL"),
    ("nif_fbx", "NIF to FBX", "FBX"),
    ("subgraph_maker", "SubGraph Maker", "SGM"),
    ("bsa_extractor", "BSA Extractor", "BSA"),
    ("mass_bsa", "Mass BSA", "BSA+"),
    ("archlist_creator", "Archlist Creator", "ARC"),
    ("folder_renamer", "Folder Renamer", "FLD"),
    ("modlist_merger", "Modlist Merger", "MLG"),
    ("catalog_editor", "Tales Catalogs", "CAT"),
    ("verified_creations", "Verified Creations", "VC"),
    ("worldspace_export", "Worldspace Export", "WRLD"),
    ("playstation_converter", "PlayStation Converter", "PS"),
];

/// A `ToolWorkspace` plus extras for a few workspaces: toolbar, File menu, `open_file`, a hand-written guide,
/// a per-frame settings read.
pub struct ToolWorkspaceExt<T: ToolWindow> {
    inner: ToolWorkspace<T>,
    guide_body: Option<&'static str>,
    toolbar: Option<fn(&mut T, &Ui) -> bool>,
    menu: Option<fn(&mut T, &Ui)>,
    open_file: Option<fn(&mut T, &Path)>,
    on_sync: Option<SettingsHook>,
    exit: Option<ExitHooks<T>>,
    exit_popup: bool,
    exit_error: Option<String>,
}

/// How a tool reports unsaved work to the quit guard; without `save` the guard only offers Discard / Cancel.
pub struct ExitHooks<T> {
    unsaved: fn(&T) -> Vec<String>,
    save: Option<fn(&mut T) -> Result<(), String>>,
}

type SettingsHook = Box<dyn FnMut(&ToolkitSettings)>;

impl<T: ToolWindow> ToolWorkspaceExt<T> {
    fn new(id: &str, tool: T) -> Self {
        Self { inner: workspace(id, tool), guide_body: None, toolbar: None, menu: None, open_file: None, on_sync: None, exit: None, exit_popup: false, exit_error: None }
    }

    pub fn tool(&self) -> &T {
        self.inner.tool()
    }
}

impl<T: ToolWindow + 'static> Workspace for ToolWorkspaceExt<T> {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn icon(&self) -> &str {
        self.inner.icon()
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        self.inner.dock_windows()
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        self.inner.draw_window(ui, label)
    }
    fn initialize(&mut self, cx: &mut InitCx<'_, '_>) -> anyhow::Result<()> {
        self.inner.initialize(cx)
    }
    fn draw_menu(&mut self, ui: &Ui) {
        if let Some(menu) = self.menu {
            menu(self.inner.tool_mut(), ui);
        }
    }
    fn cleanup(&mut self) {
        self.inner.cleanup();
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        self.inner.settings_defaults()
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.inner.apply_settings(settings);
    }
    fn collect_settings(&self) -> Map<String, Value> {
        self.inner.collect_settings()
    }
    fn toolbar(&mut self, ui: &Ui, _icon_font: FontId) -> bool {
        self.toolbar.is_some_and(|toolbar| toolbar(self.inner.tool_mut(), ui))
    }
    fn user_guide(&self) -> Option<UserGuide> {
        match self.guide_body {
            Some(body) => UserGuide::from_body(self.name(), self.id(), body),
            None => self.inner.user_guide(),
        }
    }
    fn open_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        let Some(open) = self.open_file else { return Ok(false) };
        open(self.inner.tool_mut(), path);
        Ok(true)
    }
    fn exit_state(&self) -> Option<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let hooks = self.exit.as_ref()?;
        let mut hasher = DefaultHasher::new();
        (hooks.unsaved)(self.inner.tool()).hash(&mut hasher);
        Some(hasher.finish())
    }
    fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        let Some(hooks) = self.exit.as_ref() else { return ExitVote::Ready };
        let (unsaved, save) = (hooks.unsaved, hooks.save);
        let items = unsaved(self.inner.tool());
        let id = format!("Unsaved changes##{}_quit", self.inner.id());
        if !self.exit_popup {
            let (vote, _) = exit_vote(!items.is_empty(), None, || Ok(()));
            if vote != ExitVote::Waiting {
                return vote;
            }
            self.exit_popup = true;
            ui.open_popup(&id);
        }
        let mut error = self.exit_error.take();
        let tool = self.inner.tool_mut();
        let heading = "Save your changes before quitting?";
        let vote = draw_exit_modal(ui, &id, heading, &items, &mut error, save.is_some(), |choice| {
            exit_vote(!items.is_empty(), choice, || save.map_or(Ok(()), |save| save(tool)))
        });
        self.exit_error = error;
        if vote != ExitVote::Waiting {
            self.exit_popup = false;
        }
        vote
    }
    fn reset_exit_confirmation(&mut self) {
        self.exit_popup = false;
    }
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        if let Some(on_sync) = self.on_sync.as_mut() {
            on_sync(settings);
        }
        self.inner.sync_settings(settings)
    }
}

pub fn workspace<T: ToolWindow>(id: &str, tool: T) -> ToolWorkspace<T> {
    let (_, name, icon) = WORKSPACES.iter().find(|w| w.0 == id).unwrap_or_else(|| panic!("unknown tool workspace {id}"));
    ToolWorkspace::new(id, name, icon, tool)
}

fn boxed<T: ToolWindow + 'static>(id: &str, tool: T) -> Box<dyn Workspace> {
    Box::new(workspace(id, tool))
}

fn hkx_open(tool: &mut HkxViewerTool) {
    if let Some(path) = tool.open_file_dialog() {
        tool.open_file(&path);
    }
}

fn hkx_save(tool: &mut HkxViewerTool) {
    if let Some(path) = tool.save_file_dialog() {
        tool.save_file(&path);
    }
}

fn hkx_toolbar(tool: &mut HkxViewerTool, ui: &Ui) -> bool {
    if icon_button(ui, None, ICON_FOLDER_OPEN, "Open HKX/XML", true) {
        hkx_open(tool);
    }
    ui.same_line();
    if icon_button(ui, None, ICON_FLOPPY_DISK, "Save As HKX/XML", tool.has_document()) {
        hkx_save(tool);
    }
    true
}

fn hkx_menu(tool: &mut HkxViewerTool, ui: &Ui) {
    if let Some(_menu) = ui.begin_menu("File") {
        if ui.menu_item_enabled_selected("Open...", Some("Ctrl+O"), false, true) {
            hkx_open(tool);
        }
        let can_save = tool.has_document();
        if ui.menu_item_enabled_selected("Save As...", Some("Ctrl+S"), false, can_save) && can_save {
            hkx_save(tool);
        }
    }
}

fn mass_bsa_toolbar(tool: &mut MassBsaTool, ui: &Ui) -> bool {
    if icon_button(ui, None, ICON_FOLDER_OPEN, "Open MO2 mods folder", true) {
        tool.open_folder_dialog();
    }
    true
}

pub fn dds_inspector(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("dds_inspector", DdsInspectorTool::default())
}
pub fn dds_png(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("dds_png", DdsPngExporterTool::default())
}
pub fn dds_resizer(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("dds_resizer", DdsResizerTool::default())
}
pub fn color_report(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("color_report", ColorReportTool::default())
}
pub fn image_utils(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("image_utils", ImageUtilsTool::default())
}
pub fn img_upscaler(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("img_upscaler", ImageUpscalerTool::default())
}
pub fn mat_copier(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("mat_copier", BulkCopier::new(&json!({})))
}
pub fn mat_v22_upgrader(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("mat_v22_upgrader", V22Upgrader::new(&json!({})))
}
pub fn texture_upgrader(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("texture_upgrader", TextureUpgraderTool::new(Some(settings)))
}
pub fn img_quantizer(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("img_quantizer", ImageQuantizerTool::default())
}
pub fn audio_extractor(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("audio_extractor", AudioExtractorTool::default())
}
pub fn gun_fire(_: &ToolkitSettings) -> Box<dyn Workspace> {
    Box::new(ToolWorkspaceExt { guide_body: Some(GUN_FIRE_GUIDE), ..ToolWorkspaceExt::new("gun_fire", GunFireTool::default()) })
}
pub fn laser_beam(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("laser_beam", LaserBeamTool::default())
}
pub fn annotation_extract(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("annotation_extract", AnnotationExtractorTool::default())
}
pub fn hkx_packer(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("hkx_packer", HkxPackerTool::default())
}
pub fn hkx_viewer(_: &ToolkitSettings) -> Box<dyn Workspace> {
    Box::new(ToolWorkspaceExt {
        toolbar: Some(hkx_toolbar),
        menu: Some(hkx_menu),
        open_file: Some(|tool: &mut HkxViewerTool, path: &Path| tool.open_file(path)),
        exit: Some(ExitHooks {
            unsaved: |tool: &HkxViewerTool| if tool.is_dirty() { vec![tool.input_path().to_owned()] } else { Vec::new() },
            save: None,
        }),
        ..ToolWorkspaceExt::new("hkx_viewer", HkxViewerTool::default())
    })
}
pub fn hkx_converter(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("hkx_converter", HavokConverterTool::default())
}
pub fn nif_validation_report(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("nif_validation_report", NifValidatorTool::default())
}
pub fn nif_collision(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("nif_collision", CollisionGeneratorTool::default())
}
pub fn nif_fbx(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("nif_fbx", NifToFbxTool::default())
}
pub fn subgraph_maker(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("subgraph_maker", SubGraphMakerTool::default())
}
pub fn bsa_extractor(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("bsa_extractor", BsaExtractorTool::default())
}
pub fn mass_bsa(_: &ToolkitSettings) -> Box<dyn Workspace> {
    Box::new(ToolWorkspaceExt { toolbar: Some(mass_bsa_toolbar), ..ToolWorkspaceExt::new("mass_bsa", MassBsaTool::default()) })
}
pub fn archlist_creator(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("archlist_creator", ArchlistCreatorTool::default())
}
pub fn folder_renamer(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("folder_renamer", FolderRenamerTool::default())
}
pub fn modlist_merger(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("modlist_merger", ModlistMergerTool::default())
}
pub fn catalog_editor(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    Box::new(catalog_editor_workspace(settings))
}

fn catalog_editor_workspace(settings: &ToolkitSettings) -> ToolWorkspaceExt<CatalogEditorTool> {
    let fo4_data = |s: &ToolkitSettings| Some(app_texture_tools::texture_upgrader::game_data_dir(Some(s))).filter(|d| !d.is_empty()).map(PathBuf::from);
    let data_dir = Rc::new(RefCell::new(fo4_data(settings)));
    let mut tool = CatalogEditorTool::new(mk_core::paths::AppPaths::discover().resource_dir().join("catalog_schemas"));
    tool.set_forms_loader(app_catalog_editor::forms_esp::esp_forms_loader());
    let read = Rc::clone(&data_dir);
    tool.data_dir_provider = Some(Box::new(move || read.borrow().clone()));
    // Masters are found through the FO4 game paths, which can change in Settings while the tool is open.
    let on_sync: SettingsHook = Box::new(move |s| *data_dir.borrow_mut() = fo4_data(s));
    let exit = ExitHooks { unsaved: |tool: &CatalogEditorTool| tool.unsaved_features(), save: Some(|tool: &mut CatalogEditorTool| tool.save_everything()) };
    ToolWorkspaceExt { on_sync: Some(on_sync), exit: Some(exit), ..ToolWorkspaceExt::new("catalog_editor", tool) }
}
pub fn verified_creations(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("verified_creations", VerifiedCreationsTool::default())
}
pub fn worldspace_export(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("worldspace_export", WorldspaceExportTool::default())
}
pub fn playstation_converter(_: &ToolkitSettings) -> Box<dyn Workspace> {
    boxed("playstation_converter", PlayStationConverterTool::default())
}

pub const FACTORIES: [WorkspaceSpec; 30] = [
    WorkspaceSpec { id: "dds_inspector", factory: dds_inspector },
    WorkspaceSpec { id: "dds_png", factory: dds_png },
    WorkspaceSpec { id: "dds_resizer", factory: dds_resizer },
    WorkspaceSpec { id: "color_report", factory: color_report },
    WorkspaceSpec { id: "image_utils", factory: image_utils },
    WorkspaceSpec { id: "img_upscaler", factory: img_upscaler },
    WorkspaceSpec { id: "mat_copier", factory: mat_copier },
    WorkspaceSpec { id: "mat_v22_upgrader", factory: mat_v22_upgrader },
    WorkspaceSpec { id: "texture_upgrader", factory: texture_upgrader },
    WorkspaceSpec { id: "img_quantizer", factory: img_quantizer },
    WorkspaceSpec { id: "audio_extractor", factory: audio_extractor },
    WorkspaceSpec { id: "gun_fire", factory: gun_fire },
    WorkspaceSpec { id: "laser_beam", factory: laser_beam },
    WorkspaceSpec { id: "annotation_extract", factory: annotation_extract },
    WorkspaceSpec { id: "hkx_packer", factory: hkx_packer },
    WorkspaceSpec { id: "hkx_viewer", factory: hkx_viewer },
    WorkspaceSpec { id: "hkx_converter", factory: hkx_converter },
    WorkspaceSpec { id: "nif_validation_report", factory: nif_validation_report },
    WorkspaceSpec { id: "nif_collision", factory: nif_collision },
    WorkspaceSpec { id: "nif_fbx", factory: nif_fbx },
    WorkspaceSpec { id: "subgraph_maker", factory: subgraph_maker },
    WorkspaceSpec { id: "bsa_extractor", factory: bsa_extractor },
    WorkspaceSpec { id: "mass_bsa", factory: mass_bsa },
    WorkspaceSpec { id: "archlist_creator", factory: archlist_creator },
    WorkspaceSpec { id: "folder_renamer", factory: folder_renamer },
    WorkspaceSpec { id: "modlist_merger", factory: modlist_merger },
    WorkspaceSpec { id: "catalog_editor", factory: catalog_editor },
    WorkspaceSpec { id: "verified_creations", factory: verified_creations },
    WorkspaceSpec { id: "worldspace_export", factory: worldspace_export },
    WorkspaceSpec { id: "playstation_converter", factory: playstation_converter },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> (tempfile::TempDir, ToolkitSettings) {
        let dir = tempfile::tempdir().unwrap();
        let settings = ToolkitSettings::from_path(dir.path().join("s.json"), dir.path().join("e.json"));
        (dir, settings)
    }

    #[test]
    fn settings_round_trip_per_workspace() {
        let (_dir, s) = settings();
        for WorkspaceSpec { id, factory } in FACTORIES {
            let mut ws = factory(&s);
            let collected = ws.collect_settings();
            ws.apply_settings(&collected);
            assert_eq!(ws.collect_settings(), collected, "{id}");
            let defaults = ws.settings_defaults();
            assert_eq!(defaults.keys().collect::<Vec<_>>(), collected.keys().collect::<Vec<_>>(), "{id}");
        }
    }

    #[test]
    fn catalog_editor_follows_fo4_root_changes() {
        let (dir, mut s) = settings();
        let mut ws = catalog_editor_workspace(&s);
        let data_dir = |ws: &ToolWorkspaceExt<CatalogEditorTool>| ws.tool().data_dir_provider.as_ref().unwrap()();
        assert_eq!(data_dir(&ws), None);
        s.set_game_root_dir("fo4", &dir.path().display().to_string()).unwrap();
        assert!(!ws.sync_settings(&mut s));
        assert_eq!(data_dir(&ws), Some(dir.path().join("Data")));
    }
}
