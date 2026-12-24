//! Where the BGS export tools write a scene or one of its nodes, and with which preset
//! (`BethesdaBatchExportFunc.ms`, `BethesdaFacegenExport.mcr`). Settings are user props, so they
//! live in the .max: node props override the scene's (`Key=Value;` pairs in File Properties >
//! Summary > Comments).
//! - Multi-NIF: a top-level node with `ExportSel=Yes` exports on its own; `ExportScript` (preset),
//!   `ExportLoc` (folder) and `ExportFileName` (name, default the node's) override the scene's.
//! - FaceGen: a node with `FG_Exp_Path` (the .nif path) and `ExportScript` (default FaceGen Skinned).
//! - Scene: the whole scene, from the scene's own settings (default name: the .max file's).

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Scene,
    Root,
    FaceGen,
}

#[derive(PartialEq, Debug)]
pub struct Job {
    pub path: PathBuf,
    pub preset: String,
}

fn get<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
}

fn pairs<'a>(entries: impl Iterator<Item = &'a str>) -> Vec<(String, String)> {
    entries.filter_map(|e| e.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect()
}

/// BGS stores the export script name (" PE Weapon"); the presets drop the "PE ".
fn preset_name(script: &str) -> String {
    let script = script.trim();
    script.get(..3).filter(|p| p.eq_ignore_ascii_case("PE ")).map_or(script, |_| &script[3..]).trim().to_string()
}

fn with_nif(name: &str) -> String {
    if name.to_lowercase().ends_with(".nif") { name.to_string() } else { format!("{name}.nif") }
}

/// `name` is the node's name (Root, FaceGen) or the .max file's stem (Scene). None: not tagged.
pub fn job(kind: Kind, name: &str, node_props: &str, comments: &str, out_dir: &Path) -> Option<Job> {
    let node = pairs(node_props.lines());
    let scene = pairs(comments.split(';'));
    let pick = |key: &str| if kind == Kind::Scene { get(&scene, key) } else { get(&node, key).or_else(|| get(&scene, key)) };
    match kind {
        Kind::FaceGen => {
            let path = get(&node, "FG_Exp_Path")?;
            Some(Job { path: out_dir.join(path), preset: preset_name(get(&node, "ExportScript").unwrap_or("FaceGen Skinned")) })
        }
        Kind::Root if !get(&node, "ExportSel").is_some_and(|v| v.eq_ignore_ascii_case("yes")) => None,
        _ => {
            let dir = out_dir.join(pick("ExportLoc").unwrap_or(""));
            Some(Job { path: dir.join(with_nif(pick("ExportFileName").unwrap_or(name))), preset: preset_name(pick("ExportScript").unwrap_or("")) })
        }
    }
}

/// The job as "path\npreset" (free with `mc_string_free`); null when the node is not tagged.
/// `kind`: 0 scene, 1 multi-NIF root, 2 FaceGen.
///
/// # Safety
/// Strings NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_job(kind: i32, name: *const c_char, node_props: *const c_char, comments: *const c_char, out_dir: *const c_char) -> *mut c_char {
    let text = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let kind = match kind {
        1 => Kind::Root,
        2 => Kind::FaceGen,
        _ => Kind::Scene,
    };
    match job(kind, &text(name), &text(node_props), &text(comments), Path::new(&text(out_dir))) {
        Some(job) => CString::new(format!("{}\n{}", job.path.display(), job.preset)).map_or(std::ptr::null_mut(), CString::into_raw),
        None => std::ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_props_override_the_scene_and_bgs_script_names_map_to_presets() {
        let out = Path::new("C:\\Out");
        let comments = "ExportScript= PE Weapon;ExportLoc=D:\\Data\\Meshes\\Weapons;MultiObject=Yes";
        assert_eq!(job(Kind::Root, "Gun", "ExportSel = No", comments, out), None, "untagged");
        assert_eq!(job(Kind::Root, "Gun", "", comments, out), None);
        let gun = job(Kind::Root, "Gun", "ExportSel = Yes\r\nnif_type = NiNode", comments, out).unwrap();
        assert_eq!(gun, Job { path: "D:\\Data\\Meshes\\Weapons\\Gun.nif".into(), preset: "Weapon".into() });
        let scope = job(Kind::Root, "Scope", "ExportSel=yes\nExportScript=PE Static Art\nExportLoc=Mods\nExportFileName=Scope01.NIF", "", out).unwrap();
        assert_eq!(scope, Job { path: "C:\\Out\\Mods\\Scope01.NIF".into(), preset: "Static Art".into() }, "a relative folder is under out_dir");
        assert!(crate::presets::find(&scope.preset).is_some() && crate::presets::find(&gun.preset).is_some());
        let scene = job(Kind::Scene, "Rifle", "ExportSel=Yes\nExportScript=Anim", "ExportFileName=Rifle01", out).unwrap();
        assert_eq!(scene, Job { path: "C:\\Out\\Rifle01.nif".into(), preset: String::new() }, "scene jobs read only the scene");
        assert_eq!(job(Kind::FaceGen, "Head", "ExportSel=Yes", "", out), None);
        let head = job(Kind::FaceGen, "Head", "FG_Exp_Path = D:\\FaceGen\\Head.nif", "ExportScript=Weapon", out).unwrap();
        assert_eq!(head, Job { path: "D:\\FaceGen\\Head.nif".into(), preset: "FaceGen Skinned".into() });
        let dismem = job(Kind::FaceGen, "Head", "FG_Exp_Path=D:\\a.nif\nExportScript=PE FaceGen Head (Dismem)", "", out).unwrap();
        assert_eq!(dismem.preset, "FaceGen Head (Dismem)");
    }

    #[test]
    fn ffi_returns_path_and_preset_or_null() {
        let c = |s: &str| CString::new(s).unwrap();
        let (name, props, comments, out) = (c("Gun"), c("ExportSel=Yes\nExportScript=Weapon"), c(""), c("C:\\Out"));
        let text = unsafe { mc_export_job(1, name.as_ptr(), props.as_ptr(), comments.as_ptr(), out.as_ptr()) };
        assert_eq!(unsafe { CStr::from_ptr(text) }.to_str().unwrap(), "C:\\Out\\Gun.nif\nWeapon");
        unsafe { crate::mc_string_free(text) };
        let none = c("");
        assert!(unsafe { mc_export_job(1, name.as_ptr(), none.as_ptr(), comments.as_ptr(), out.as_ptr()) }.is_null());
    }
}
