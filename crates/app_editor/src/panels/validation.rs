use dear_app::imgui::{StyleColor, Ui};
use mk_core::game_profiles::GameProfile;
use nif_core::model::{NifBlock, NifFile, NifValue};
use nif_core::operations::access::{array, ref_id, string_field};
use nif_core::schema::SCHEMA;
use nif_core::validation::{audit_nif_with_options, nif_game_label};
use nif_core::validation_fixes::{fix_validation_issues, validate_external_geometry};
use ui_kit::widgets::{scaled, semantic_color};

use super::{EditorAction, PanelCtx};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warning => "WARNING",
            Self::Info => "INFO",
        }
    }

    fn color(self, ui: &Ui) -> [f32; 4] {
        let role = match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "accent",
        };
        semantic_color(ui, role)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    pub block_id: Option<usize>,
    pub message: String,
}

impl Issue {
    fn new(severity: Severity, block_id: Option<usize>, message: String) -> Self {
        Self { severity, block_id, message }
    }

    pub fn label(&self) -> String {
        match self.block_id {
            Some(id) => format!("[{}] Block {id}: {}", self.severity.label(), self.message),
            None => format!("[{}] {}", self.severity.label(), self.message),
        }
    }
}

/// `(game label, issues)` of the native audit (the audit
/// reads the same blocks in memory, so the session file is never touched).
pub fn native_issues(nif: &NifFile, include_optional: bool) -> (String, Vec<Issue>) {
    let issues = audit_nif_with_options(nif, include_optional)
        .into_iter()
        .map(|f| {
            let severity = match f.severity.to_lowercase().as_str() {
                "error" => Severity::Error,
                "info" => Severity::Info,
                _ => Severity::Warning,
            };
            let rule = f.rule.trim();
            let message = if rule.is_empty() { f.message } else { format!("{rule}: {}", f.message) };
            Issue::new(severity, f.block_id, message)
        })
        .collect();
    (nif_game_label(nif).to_owned(), issues)
}

pub fn check_bs_version(nif: &NifFile, profile: &GameProfile) -> Vec<Issue> {
    let bs = i64::from(nif.header.bs_version);
    let (lo, hi) = profile.bs_version_range;
    if (lo..=hi).contains(&bs) {
        return Vec::new();
    }
    vec![Issue::new(
        Severity::Warning,
        None,
        format!("BS version {bs} does not match {} (expected {lo}-{hi}). Game may be misdetected.", profile.display_name),
    )]
}

fn shapes_with_shader(nif: &NifFile) -> impl Iterator<Item = (&NifBlock, &NifBlock)> {
    nif.blocks.iter().filter(|b| SCHEMA.is_subtype_of(&b.type_name, "BSTriShape")).filter_map(|shape| {
        let shader = usize::try_from(ref_id(shape.get_field("Shader Property")?)).ok()?;
        Some((shape, nif.get_block(shader)?))
    })
}

pub fn check_material_format(nif: &NifFile, profile: &GameProfile) -> Vec<Issue> {
    let mut issues = Vec::new();
    for (shape, shader) in shapes_with_shader(nif) {
        let name = string_field(shader, "Name").to_lowercase();
        let name = name.trim_end_matches('\0');
        let display = profile.display_name;
        if profile.material_format == "mat" && (name.ends_with(".bgsm") || name.ends_with(".bgem")) {
            issues.push(Issue::new(Severity::Warning, Some(shape.block_id), format!("BGSM/BGEM material on {display} NIF (expected .mat): {name}")));
        } else if profile.material_format == "bgsm" && name.ends_with(".mat") {
            issues.push(Issue::new(Severity::Warning, Some(shape.block_id), format!("Starfield .mat material on {display} NIF (expected .bgsm/.bgem): {name}")));
        }
    }
    issues
}

/// FO4-style specular textures (`*_s.dds` in slot 7) on a metallic-roughness game.
pub fn check_texture_naming(nif: &NifFile, profile: &GameProfile) -> Vec<Issue> {
    if profile.material_model != "metallic-roughness" {
        return Vec::new();
    }
    let mut issues = Vec::new();
    for (shape, shader) in shapes_with_shader(nif) {
        let Some(set) = shader.get_field("Texture Set").and_then(|r| usize::try_from(ref_id(r)).ok()).and_then(|id| nif.get_block(id)) else { continue };
        let Some(NifValue::String(spec) | NifValue::Char(spec)) = array(set.get_field("Textures")).get(7) else { continue };
        if spec.to_lowercase().ends_with("_s.dds") {
            issues.push(Issue::new(
                Severity::Warning,
                Some(shape.block_id),
                format!("FO4-style specular texture (*_s.dds) on {} NIF: {spec}", profile.display_name),
            ));
        }
    }
    issues
}

pub fn check_external_geometry(nif: &NifFile) -> Vec<Issue> {
    validate_external_geometry(nif).into_iter().map(|i| Issue::new(Severity::Warning, Some(i.block_id), i.message)).collect()
}

#[derive(Default)]
pub struct ValidationPanel {
    pub issues: Vec<Issue>,
    pub include_optional: bool,
    pub validated_game: String,
}

impl ValidationPanel {
    pub fn validate(&mut self, nif: &NifFile) {
        (self.validated_game, self.issues) = native_issues(nif, self.include_optional);
    }

    /// Applies the safe automatic fixes as one undo step, then re-validates.
    pub fn fix_issues(&mut self, ctx: &mut PanelCtx, nif_id: &str) {
        let Some(fixed) = ctx.run_snapshot(nif_id, "Fix validation issues", fix_validation_issues, |n| *n > 0) else { return };
        let status = if fixed > 0 { format!("Fixed {fixed} validation issue(s)") } else { "No automatically fixable validation issues".to_owned() };
        ctx.actions.push(EditorAction::Status(status));
        if let Some(nif) = ctx.nif(nif_id) {
            self.validate(nif);
        }
    }

    pub fn draw(&mut self, ui: &Ui, ctx: &mut PanelCtx) {
        let nif_id = ctx.registry.active_id.clone();
        if ui.button_with_size("Run Validation", [scaled(ui, 150.0), 0.0])
            && let Some(nif) = ctx.nif(&nif_id)
        {
            self.validate(nif);
        }
        ui.same_line();
        ui.checkbox("Optional checks", &mut self.include_optional);
        ui.same_line();
        if ui.button_with_size("Fix Issues", [scaled(ui, 110.0), 0.0]) {
            self.fix_issues(ctx, &nif_id);
        }
        if ui.is_item_hovered() {
            ui.set_tooltip("Fixes invalid refs, duplicate names, degenerate triangles, and nonzero unnormalized normals.");
        }
        ui.same_line();
        let count = |s| self.issues.iter().filter(|i| i.severity == s).count();
        ui.text(format!("E:{}  W:{}  I:{}", count(Severity::Error), count(Severity::Warning), count(Severity::Info)));
        if !self.validated_game.is_empty() {
            ui.same_line();
            ui.text_disabled(format!("Game: {}", self.validated_game));
        }
        ui.separator();
        if self.issues.is_empty() {
            ui.text_disabled("No issues found (run validation first)");
            return;
        }
        let mut picked = None;
        ui.child_window("validation_scroll").size([0.0, 0.0]).border(true).build(ui, || {
            for (i, issue) in self.issues.iter().enumerate() {
                let _c = ui.push_style_color(StyleColor::Text, issue.severity.color(ui));
                if ui.selectable_config(format!("{}##issue{i}", issue.label())).build() {
                    picked = issue.block_id;
                }
            }
        });
        if let Some(id) = picked {
            ctx.actions.push(EditorAction::Select { nif_id, block_id: id as i64 });
        }
    }
}

#[cfg(test)]
mod tests {
    use mk_core::game_profiles::get_profile;
    use nif_core::operations::access::structure;

    use super::*;
    use crate::panels::test_support::Harness;

    fn nif_with_textures(spec: &str, material: &str) -> NifFile {
        let mut nif = NifFile::new("fo4");
        let shape = nif.add_block("BSTriShape", None);
        let shader = nif.add_block("BSLightingShaderProperty", None);
        let set = nif.add_block("BSShaderTextureSet", None);
        nif.blocks[shape].set_field("Shader Property", NifValue::Ref(shader as i32));
        nif.blocks[shader].set_field("Texture Set", NifValue::Ref(set as i32));
        nif.blocks[shader].set_field("Name", NifValue::String(material.into()));
        let mut slots = vec![NifValue::String(String::new()); 8];
        slots[0] = NifValue::String("armor_d.dds".into());
        slots[7] = NifValue::String(spec.into());
        nif.blocks[set].set_field("Textures", NifValue::Array(slots));
        nif
    }

    #[test]
    fn game_specific_checks() {
        let (fo4, fo76, sf) = (get_profile("fo4").unwrap(), get_profile("fo76").unwrap(), get_profile("starfield").unwrap());
        let nif = nif_with_textures("armor_s.dds", "materials\\test.bgsm");
        let spec = check_texture_naming(&nif, fo76);
        assert_eq!(spec.len(), 1);
        assert!(spec[0].message.contains("_s.dds") && spec[0].severity == Severity::Warning);
        assert!(check_texture_naming(&nif, fo4).is_empty());
        assert!(check_material_format(&nif, sf)[0].message.contains("BGSM"));
        assert!(check_material_format(&nif, fo4).is_empty());

        let mut nif = NifFile::new("fo4");
        nif.header.bs_version = fo4.bs_version_range.0 as _;
        assert!(check_bs_version(&nif, fo4).is_empty());
        nif.header.bs_version = 100;
        assert!(check_bs_version(&nif, fo4)[0].message.contains("BS version"));
    }

    #[test]
    fn external_geometry_warns_only_for_mesh_paths() {
        let mut nif = NifFile::new("starfield");
        let geom = nif.add_block("BSGeometry", None);
        let mesh = |path: &str| structure([("Has Mesh", NifValue::UInt(1)), ("Mesh", structure([("Mesh Path", NifValue::String(path.into()))]))]);
        nif.blocks[geom].set_field("Meshes", NifValue::Array(vec![mesh("geometries/gun.mesh"), mesh("")]));
        let issues = check_external_geometry(&nif);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].block_id, Some(geom));
        assert!(issues[0].message.to_lowercase().contains("external geometry") && issues[0].message.contains("geometries/gun.mesh"));
        let shape = nif.add_block("BSTriShape", None);
        assert!(check_external_geometry(&nif).iter().all(|i| i.block_id != Some(shape)));
    }

    #[test]
    fn validate_reads_in_memory_and_fix_is_one_undo() {
        let mut nif = NifFile::new("fo4");
        let shape = nif.add_block("BSTriShape", None);
        nif.blocks[shape].set_field("Shader Property", NifValue::Ref(99));
        let mut h = Harness::new(nif);
        let mut panel = ValidationPanel::default();
        panel.validate(h.nif());
        assert_eq!(panel.validated_game, nif_game_label(h.nif()));
        panel.fix_issues(&mut h.ctx(), "main");
        assert_eq!(h.nif().blocks[shape].get_field("Shader Property").map(ref_id), Some(-1));
        assert_eq!(h.undo.undo_len(), 1);
        assert!(matches!(h.actions.last(), Some(EditorAction::Status(s)) if s.starts_with("Fixed")));
        panel.fix_issues(&mut h.ctx(), "main");
        assert_eq!(h.undo.undo_len(), 1);
    }
}
