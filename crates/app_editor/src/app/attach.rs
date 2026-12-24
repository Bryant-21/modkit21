use std::collections::HashSet;
use std::path::Path;

use glam::{Mat4, Vec4};
use mesh_workspace::AttachmentNode;
use mk_core::game_profiles::GameProfile;
use nif_core::convert_file::{ConvertFileOptions, ConvertFileReport, convert_nif_file};
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::access::{array, field};
use renderer::nif::prepare::PreparedAttachData;
use renderer::overlay::connect_point::compute_cp_world_transform;
use renderer::prepare_attach_data;
use renderer::scene::SceneNode;
use tool_window::job::BackgroundJob;

use super::{EditorApp, MAIN_ID, detect_game_profile, file_name, update_session_transforms};

pub(super) struct PendingAttach {
    pub(super) job: BackgroundJob<PreparedAttachData>,
    pub(super) filename: String,
    parent_id: String,
    parent_cps: HashSet<String>,
}

fn text(v: &NifValue) -> Option<String> {
    match v {
        NifValue::String(s) | NifValue::Char(s) => Some(s.trim_end_matches('\0').to_owned()),
        NifValue::Array(chars) => Some(chars.iter().filter_map(text).collect()),
        _ => None,
    }
}

pub fn parent_connect_point_names(nif: &NifFile) -> HashSet<String> {
    nif.blocks
        .iter()
        .filter(|b| b.type_name == "BSConnectPoint::Parents")
        .flat_map(|b| array(b.get_field("Connect Points")).iter())
        .filter_map(|cp| field(cp, "Name").and_then(text))
        .collect()
}

/// The child-side name of a parent connect point (`P-Barrel` → `C-Barrel`).
pub fn child_cp_name(parent_cp: &str) -> String {
    parent_cp.replace("P-", "C-").replace("p-", "c-")
}

/// Whether the child declares the connect point; children carry names only, so the offset is identity.
pub fn find_child_connect_point(nif: &NifFile, cp_name: &str) -> bool {
    let target = cp_name.replace("C-", "").replace("c-", "");
    nif.blocks.iter().filter(|b| b.type_name == "BSConnectPoint::Children").any(|b| {
        let names: Vec<String> = match b.get_field("Point Name") {
            Some(NifValue::Array(items)) => items.iter().filter_map(text).collect(),
            Some(other) => text(other).into_iter().collect(),
            None => Vec::new(),
        };
        names.iter().any(|n| *n == cp_name || *n == target || *n == format!("C-{target}") || *n == format!("c-{target}"))
    })
}

/// Identity when the connect point is missing.
pub fn cp_world_transform(nif: &NifFile, cp_name: &str) -> Mat4 {
    let Some((pos, rot)) = compute_cp_world_transform(nif, cp_name) else {
        log::warn!("Connect point '{cp_name}' not found, using identity");
        return Mat4::IDENTITY;
    };
    let col = |c: usize| Vec4::new(rot[0][c] as f32, rot[1][c] as f32, rot[2][c] as f32, 0.0);
    Mat4::from_cols(col(0), col(1), col(2), Vec4::new(pos[0] as f32, pos[1] as f32, pos[2] as f32, 1.0))
}

pub fn convert_child_to_parent_game(path: &Path, child: &GameProfile, parent: &GameProfile) -> Option<(NifFile, ConvertFileReport)> {
    if child.id == parent.id {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("modkit_nif_convert_{}_{}", std::process::id(), file_name(&path.to_string_lossy())));
    std::fs::create_dir_all(&dir).ok()?;
    let out = dir.join(path.file_name()?);
    let result = convert_nif_file(path, &out, child.id, parent.id, None, &ConvertFileOptions::default());
    let converted = match result {
        Ok(report) if report.supported => NifFile::load(&out).ok().map(|nif| (nif, report)),
        Ok(report) => {
            log::error!("Cross-game conversion failed: {:?}", report.errors);
            None
        }
        Err(e) => {
            log::error!("Cross-game conversion error: {e}");
            None
        }
    };
    let _ = std::fs::remove_dir_all(&dir);
    converted
}

impl EditorApp {
    /// Grafts `nif` under `(parent, cp)`, a parent session's connect point, as session `nif_id`.
    fn graft_child(&mut self, nif_id: &str, mut nif: NifFile, path: &str, root: SceneNode, mut profile: Option<&'static GameProfile>, (parent, cp): (&str, &str)) {
        let parent_profile = self.registry.get_session(parent).and_then(|s| s.game_profile);
        if let (Some(child), Some(parent_game)) = (profile, parent_profile)
            && let Some((converted, report)) = convert_child_to_parent_game(Path::new(path), child, parent_game)
        {
            log::info!("Cross-game attachment: converted {} -> {} ({} changes, {} warnings)", child.display_name, parent_game.display_name, report.changes.len(), report.warnings.len());
            (nif, profile) = (converted, Some(parent_game));
        }
        let has_child_cp = find_child_connect_point(&nif, &child_cp_name(cp));
        if !has_child_cp {
            log::warn!("No matching child CP '{}' in {path} (attaching at parent CP origin)", child_cp_name(cp));
        }
        let mut node = SceneNode::new(format!("attach_{cp}"), None, parent);
        node.transform = self.registry.get_session(parent).map_or(Mat4::IDENTITY, |s| cp_world_transform(&s.nif, cp));
        let mut session = Self::make_session(nif_id, nif, path, root, profile);
        session.parent_nif_id = Some(parent.to_owned());
        session.attachment_point = Some(cp.to_owned());
        session.attachment_node = Some(AttachmentNode { node, parent_nif_id: parent.to_owned(), child_nif_id: nif_id.to_owned(), connect_point_name: cp.to_owned() });
        self.registry.add_session(session);
        self.refresh_asset_watchers();
        self.load_particle_textures(nif_id);
        update_session_transforms(&mut self.registry);
        self.overlays_dirty = true;
    }

    fn load_child_scene(&mut self, path: &Path, nif_id: &str) -> Result<(SceneNode, NifFile, &'static GameProfile), String> {
        let profile = detect_game_profile(path);
        let assets = self.assets_for(profile.id, Some(path));
        let prepared = renderer::prepare_nif_data(path, &assets, nif_id).map_err(|e| e.to_string())?;
        let (root, nif) = self.upload_prepared(prepared);
        Ok((root, nif, profile))
    }

    /// Synchronous; returns the new nif id.
    pub fn attach_nif(&mut self, path: &Path, parent: &str, cp: &str) -> Option<String> {
        self.registry.get_session(parent)?;
        let nif_id = self.registry.next_child_id();
        let (root, nif, profile) = match self.load_child_scene(path, &nif_id) {
            Ok(loaded) => loaded,
            Err(e) => {
                log::error!("attach_nif: failed to load {}: {e}", path.display());
                self.status_text = format!("Attach error: {e}");
                return None;
            }
        };
        self.graft_child(&nif_id, nif, &path.to_string_lossy(), root, Some(profile), (parent, cp));
        self.status_text = format!("Attached: {}", file_name(&path.to_string_lossy()));
        Some(nif_id)
    }

    /// Attaches at the first parent connect point it fits, on a background thread; an occupied one is replaced.
    pub fn attach_nif_auto(&mut self, path: &Path) -> Result<(), String> {
        if self.registry.get_session(MAIN_ID).is_none() {
            return Err("No main NIF loaded — open a NIF before attaching".into());
        }
        let parent = self.registry.active_session().expect("main exists").nif_id.clone();
        let parent_cps = parent_connect_point_names(&self.registry.get_session(&parent).expect("active").nif);
        let profile = detect_game_profile(path);
        let assets = self.assets_for(profile.id, Some(path));
        let nif_id = self.registry.next_child_id();
        let owned = path.to_path_buf();
        let job = BackgroundJob::spawn("NIF attach", move |_| prepare_attach_data(&owned, &assets, &nif_id).map_err(|e| e.to_string()));
        let filename = file_name(&path.to_string_lossy());
        self.status_text = format!("Attaching {filename}…");
        self.attaching = Some(PendingAttach { job, filename, parent_id: parent, parent_cps });
        Ok(())
    }

    pub fn poll_attaching(&mut self) {
        let Some(pending) = self.attaching.as_mut() else { return };
        let Some(result) = pending.job.take_result() else { return };
        let PendingAttach { filename, parent_id, parent_cps, .. } = self.attaching.take().expect("checked");
        let data = match result.and_then(|d| d.match_parent(&parent_cps, &HashSet::new()).map(|cp| (d, cp)).map_err(|e| e.to_string())) {
            Ok(ok) => ok,
            Err(e) => {
                self.status_text = format!("Attach error: {e}");
                return;
            }
        };
        let (data, cp) = data;
        if self.registry.get_session(&parent_id).is_none() {
            self.status_text = "Attach error: parent NIF was closed".into();
            return;
        }
        let occupied = self.registry.all_sessions().iter().find(|s| s.attachment_point.as_deref() == Some(cp.as_str()) && s.parent_nif_id.as_deref() == Some(parent_id.as_str())).map(|s| s.nif_id.clone());
        if let Some(old) = occupied {
            self.detach_nif(&old, false, true);
        }
        let path = data.prepared.filepath.to_string_lossy().into_owned();
        let profile = detect_game_profile(&data.prepared.filepath);
        let nif_id = data.nif_id.clone();
        let (root, nif) = self.upload_prepared(data.prepared);
        self.graft_child(&nif_id, nif, &path, root, Some(profile), (&parent_id, &cp));
        self.status_text = format!("Attached {filename} at {cp}");
    }

    /// Backs the NIF browser ADDN preview.
    pub fn open_read_only(&mut self, path: &Path) {
        let nif_id = self.registry.next_child_id();
        match self.load_child_scene(path, &nif_id) {
            Ok((root, nif, profile)) => {
                let mut session = Self::make_session(&nif_id, nif, &path.to_string_lossy(), root, Some(profile));
                session.read_only = true;
                self.registry.add_session(session);
                self.load_particle_textures(&nif_id);
                self.registry.active_id = nif_id;
                update_session_transforms(&mut self.registry);
                self.status_text = format!("Opened (read-only): {}", file_name(&path.to_string_lossy()));
            }
            Err(e) => {
                log::error!("Failed to open read-only NIF {}: {e}", path.display());
                self.status_text = format!("Error opening NIF: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use indexmap::IndexMap;
    use nif_core::model::NifValue;

    use super::*;
    use crate::app::force_root_ninode;
    use crate::app::tests::{test_app, write_nif};

    fn st(entries: &[(&str, NifValue)]) -> NifValue {
        NifValue::Struct(entries.iter().cloned().map(|(k, v)| (k.to_owned(), v)).collect::<IndexMap<_, _>>())
    }

    /// Weapon with `P-Barrel` 10 units up, or a barrel declaring `C-Barrel`.
    fn write_cp_nif(dir: &Path, name: &str, parent: bool) -> std::path::PathBuf {
        let mut nif = NifFile::new("fo4");
        force_root_ninode(&mut nif);
        let block = if parent {
            let b = nif.add_block("BSConnectPoint::Parents", None);
            let cp = st(&[
                ("Parent", NifValue::String(String::new())),
                ("Name", NifValue::String("P-Barrel".into())),
                ("Translation", st(&[("x", NifValue::Float(0.0)), ("y", NifValue::Float(0.0)), ("z", NifValue::Float(10.0))])),
            ]);
            nif.blocks[b].set_field("Connect Points", NifValue::Array(vec![cp]));
            b
        } else {
            let b = nif.add_block("BSConnectPoint::Children", None);
            nif.blocks[b].set_field("Point Name", NifValue::Array(vec![NifValue::String("C-Barrel".into())]));
            b
        };
        nif.blocks[0].set_field("Extra Data List", NifValue::Array(vec![NifValue::Ref(block as i32)]));
        let path = dir.join(name);
        nif.save(Some(path.clone())).expect("save");
        path
    }

    #[test]
    fn cp_helpers_match_names() {
        assert_eq!(child_cp_name("P-Barrel"), "C-Barrel");
        let dir = tempfile::tempdir().unwrap();
        let child = NifFile::load(write_cp_nif(dir.path(), "barrel.nif", false)).unwrap();
        assert!(find_child_connect_point(&child, "C-Barrel"));
        assert!(!find_child_connect_point(&child, "C-Scope"));
        let parent = NifFile::load(write_cp_nif(dir.path(), "gun.nif", true)).unwrap();
        assert_eq!(parent_connect_point_names(&parent), HashSet::from(["P-Barrel".to_owned()]));
        assert_eq!(cp_world_transform(&parent, "Nope"), Mat4::IDENTITY);
    }

    #[test]
    fn auto_attach_needs_main_then_grafts_and_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let barrel = write_cp_nif(dir.path(), "barrel.nif", false);
        assert!(app.attach_nif_auto(&barrel).unwrap_err().contains("No main NIF"));

        app.load_nif(&write_cp_nif(dir.path(), "gun.nif", true));
        app.wait_for_background();
        app.attach_nif_auto(&barrel).unwrap();
        assert!(app.busy_label().unwrap().starts_with("Attaching barrel.nif"));
        app.wait_for_background();
        assert_eq!(app.status_text, "Attached barrel.nif at P-Barrel");
        let child = app.registry.get_session("child_0").unwrap();
        assert_eq!(child.parent_nif_id.as_deref(), Some(MAIN_ID));
        let node = &child.attachment_node.as_ref().unwrap().node;
        assert!((node.transform.w_axis.z - 10.0).abs() < 1e-5, "{:?}", node.transform);
        assert!((child.scene_root.world.w_axis.z - 10.0).abs() < 1e-5);

        app.attach_nif_auto(&barrel).unwrap();
        app.wait_for_background();
        assert_eq!(app.registry.len(), 2, "replaced the occupied point");

        let plain = write_nif(dir.path(), "plain.nif");
        app.attach_nif_auto(&plain).unwrap();
        app.wait_for_background();
        assert!(app.status_text.starts_with("Attach error:"), "{}", app.status_text);
    }

    #[test]
    fn detach_prompts_when_dirty_and_read_only_opens() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.load_nif(&write_cp_nif(dir.path(), "gun.nif", true));
        app.wait_for_background();
        let barrel = write_cp_nif(dir.path(), "barrel.nif", false);
        let id = app.attach_nif(&barrel, MAIN_ID, "P-Barrel").unwrap();
        app.registry.get_session_mut(&id).unwrap().dirty = true;
        app.detach_nif(&id, false, false);
        assert_eq!(app.dialogs.pending_detach.as_deref(), Some(id.as_str()));
        assert!(app.registry.get_session(&id).is_some());
        app.detach_nif(&id, false, true);
        assert!(app.registry.get_session(&id).is_none());

        app.open_read_only(&barrel);
        let ro = app.registry.active_session().unwrap();
        assert!(ro.read_only && ro.parent_nif_id.is_none());
        app.save();
        assert_eq!(app.status_text, "Cannot save: read-only session");
    }
}
