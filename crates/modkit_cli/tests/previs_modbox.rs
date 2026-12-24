//! `previs check --modbox-profile` over a temp mod-manager library: one profile, a provider mod holding two plugins.

use mod_manager::instances;
use mod_manager::library::Library;
use mod_manager::op::Op;
use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn plugin_bytes(flags: u32, masters: &[&str]) -> Vec<u8> {
    let sub = |signature: &[u8; 4], data: &[u8]| {
        let mut out = signature.to_vec();
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    };
    let mut fields = sub(b"HEDR", &[0; 12]);
    for master in masters {
        fields.extend(sub(b"MAST", format!("{master}\0").as_bytes()));
        fields.extend(sub(b"DATA", &[0; 8]));
    }
    let mut out = b"TES4".to_vec();
    out.extend_from_slice(&(fields.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[131, 0, 0, 0]);
    out.extend(fields);
    out
}

fn execute(library: &Library, sql: &str) {
    library
        .db(|db| {
            db.conn().execute_batch(sql)?;
            Ok(())
        })
        .unwrap();
}

fn library_with_two_plugins(dir: &Path) -> std::path::PathBuf {
    let game = dir.join("game");
    std::fs::create_dir_all(game.join("Data")).unwrap();
    std::fs::write(game.join("Fallout4.exe"), b"MZ generated").unwrap();
    let root = dir.join("library");
    let library = Library::open(&root, true).unwrap().0;
    let profile = library
        .db(|db| {
            let id = instances::create(db.conn(), library.root(), "fo4", &game, "Default", &Op::none())?;
            db.conn().execute_batch("COMMIT")?;
            Ok(id)
        })
        .unwrap();
    let folder = dir.join("provider");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("Base.esm"), plugin_bytes(1, &[])).unwrap();
    std::fs::write(folder.join("Extra.esp"), plugin_bytes(0, &["Base.esm"])).unwrap();
    let folder = folder.to_string_lossy();
    execute(&library, &format!("INSERT INTO mods(id,name,source,kind) VALUES ('provider','provider','{folder}','external')"));
    execute(&library, &format!("INSERT INTO entries VALUES ('{profile}','provider',1,1,'')"));
    let mut files = library.profiles().unwrap().remove(0).files;
    files["plugins.txt"] = Value::String("*Base.esm
*Extra.esp
".into());
    execute(&library, &format!("UPDATE profiles SET files='{files}' WHERE id='{profile}'"));
    root
}

fn modkit(work: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_modkit"))
        .args(args)
        .current_dir(work)
        .env("MOD_ROOT", work)
        .env("HOME", work.join(".home"))
        .env("USERPROFILE", work.join(".home"))
        .env_remove("FO4_DIR")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run modkit");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn check_reads_a_modbox_profile_by_name_and_by_default() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join(".home")).unwrap();
    let library = library_with_two_plugins(temp.path());
    let library = library.to_str().unwrap();
    for wanted in ["Default", ""] {
        let (code, stdout, stderr) =
            modkit(temp.path(), &["--format", "json", "previs", "check", "--modbox-profile", wanted, "--library", library]);
        assert_eq!(code, 0, "{stderr}");
        let report: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(report["summary"]["load_order"], "ModBox21 / Default");
        assert_eq!(report["summary"]["plugins"], 2);
    }
    let (code, _, stderr) =
        modkit(temp.path(), &["previs", "check", "--modbox-profile", "Nope", "--library", library]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("no profile 'Nope' (have: Default)"), "{stderr}");
}
