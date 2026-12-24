//! Texture Set Editor: the slots of the BSShaderTextureSet behind the selected texture set, shader or shape.

use dear_app::imgui::Ui;
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::access::ref_id;
use nif_core::schema::SCHEMA;
use ui_kit::widgets::{scaled, semantic_color};

use super::{EditorAction, PanelCtx};

pub const TEXTURE_SLOTS: [&str; 10] = [
    "Diffuse",
    "Normal",
    "Glow / Subsurface",
    "Height / Parallax",
    "Environment",
    "Environment Mask",
    "Multilayer",
    "Backlight / Specular",
    "Unused 8",
    "Unused 9",
];

fn texture_set_of_shader(nif: &NifFile, shader: usize) -> Option<usize> {
    let id = usize::try_from(ref_id(nif.get_block(shader)?.get_field("Texture Set")?)).ok()?;
    (nif.get_block(id)?.type_name == "BSShaderTextureSet").then_some(id)
}

/// `(texture set block, reached through a shape or shader)` for the selected block.
pub fn find_texture_set(nif: &NifFile, block_id: usize) -> Option<(usize, bool)> {
    let block = nif.get_block(block_id)?;
    if block.type_name == "BSShaderTextureSet" {
        return Some((block_id, false));
    }
    if SCHEMA.is_subtype_of(&block.type_name, "BSTriShape") {
        let shader = usize::try_from(ref_id(block.get_field("Shader Property")?)).ok()?;
        return texture_set_of_shader(nif, shader).map(|id| (id, true));
    }
    if matches!(block.type_name.as_str(), "BSLightingShaderProperty" | "BSEffectShaderProperty") {
        return texture_set_of_shader(nif, block_id).map(|id| (id, true));
    }
    None
}

pub fn texture_slots(nif: &NifFile, set: usize) -> Vec<String> {
    match nif.get_block(set).and_then(|b| b.get_field("Textures")) {
        Some(NifValue::Array(items)) => items
            .iter()
            .map(|v| match v {
                NifValue::String(s) | NifValue::Char(s) => s.clone(),
                _ => String::new(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Undoable edit of one slot; a no-op edit pushes nothing.
pub fn set_texture_slot(ctx: &mut PanelCtx, nif_id: &str, set: usize, slot: usize, path: &str) {
    let Some(NifValue::Array(old)) = ctx.nif(nif_id).and_then(|n| n.get_block(set)).and_then(|b| b.get_field("Textures")).cloned() else {
        return;
    };
    if slot >= old.len() {
        return;
    }
    let mut new = old.clone();
    new[slot] = match &old[slot] {
        NifValue::Char(_) => NifValue::Char(path.to_owned()),
        _ => NifValue::String(path.to_owned()),
    };
    ctx.set_field(nif_id, set, "Textures", NifValue::Array(old), NifValue::Array(new));
}

/// A picked file as a Data-relative path (everything after the last `/data/`).
pub fn game_relative_texture_path(picked: &str) -> String {
    let path = picked.replace('\\', "/");
    match path.to_lowercase().find("/data/") {
        Some(i) => path[i + 6..].to_owned(),
        None => path,
    }
}

/// Draws nothing when the selection has no texture set; the app hides the window then.
pub fn draw_texture_editor(ui: &Ui, ctx: &mut PanelCtx) {
    let (Some(nif_id), Some(Ok(block_id))) = (ctx.selection.nif_id.clone(), ctx.selection.block_id.map(usize::try_from)) else { return };
    let Some((set, via_shape)) = ctx.nif(&nif_id).and_then(|n| find_texture_set(n, block_id)) else { return };
    let slots = ctx.nif(&nif_id).map(|n| texture_slots(n, set)).unwrap_or_default();

    ui.text_colored(semantic_color(ui, "accent"), format!("[{set}] BSShaderTextureSet"));
    if via_shape {
        ui.same_line();
        ui.text_disabled("(via shape)");
    }
    ui.separator();
    let mut edit = None;
    for (i, tex) in slots.iter().enumerate() {
        let _id = ui.push_id(i as i32);
        let slot_name = TEXTURE_SLOTS.get(i).map_or_else(|| format!("Slot {i}"), |s| (*s).to_owned());
        ui.text_colored(semantic_color(ui, "accent"), format!("[{i}] {slot_name}:"));
        let mut text = tex.clone();
        {
            let _w = ui.push_item_width(-scaled(ui, 80.0));
            if ui.input_text("##tex", &mut text).build() {
                edit = Some((i, text));
            }
        }
        ui.same_line();
        if ui.small_button("...") {
            ctx.actions.push(EditorAction::BrowseTexture { nif_id: nif_id.clone(), set, slot: i });
        }
        ui.same_line();
        if ui.small_button("X") {
            edit = Some((i, String::new()));
        }
    }
    if let Some((slot, path)) = edit {
        set_texture_slot(ctx, &nif_id, set, slot, &path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::test_support::Harness;

    fn nif_with_set() -> (NifFile, usize, usize) {
        let mut nif = NifFile::new("fo4");
        let set = nif.add_block("BSShaderTextureSet", None);
        nif.blocks[set].set_field("Textures", NifValue::Array(vec![NifValue::String("a.dds".into()), NifValue::String("old.dds".into())]));
        let shader = nif.add_block("BSLightingShaderProperty", None);
        nif.blocks[shader].set_field("Texture Set", NifValue::Ref(set as i32));
        let shape = nif.add_block("BSTriShape", None);
        nif.blocks[shape].set_field("Shader Property", NifValue::Ref(shader as i32));
        (nif, set, shape)
    }

    #[test]
    fn finds_set_through_shape_and_shader() {
        let (nif, set, shape) = nif_with_set();
        assert_eq!(find_texture_set(&nif, set), Some((set, false)));
        assert_eq!(find_texture_set(&nif, shape), Some((set, true)));
        assert_eq!(find_texture_set(&nif, shape - 1), Some((set, true)));
        assert_eq!(find_texture_set(&nif, 0), None);
    }

    #[test]
    fn clearing_a_slot_twice_pushes_one_undo() {
        let (nif, set, _) = nif_with_set();
        let mut h = Harness::new(nif);
        set_texture_slot(&mut h.ctx(), "main", set, 1, "");
        assert_eq!(texture_slots(h.nif(), set), ["a.dds", ""]);
        assert!(h.registry.get_session("main").unwrap().dirty);
        set_texture_slot(&mut h.ctx(), "main", set, 1, "");
        assert_eq!(h.undo.undo_len(), 1);
        h.undo.undo(&mut h.registry);
        assert_eq!(texture_slots(h.nif(), set), ["a.dds", "old.dds"]);
    }

    #[test]
    fn picked_paths_become_data_relative() {
        assert_eq!(game_relative_texture_path(r"C:\Games\FO4\Data\Textures\x.dds"), "Textures/x.dds");
        assert_eq!(game_relative_texture_path("D:/loose/x.dds"), "D:/loose/x.dds");
    }
}
