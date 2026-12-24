//! Build DLL: `xmake build -y` then `xmake install -y` in the plugin folder; a failure stops the chain.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::app::ModBuilderApp;
use crate::mod_info::xse_name_for;

/// Runs `args` in `cwd`; returns the exit code and combined stdout + stderr.
pub type RunCommand<'a> = &'a dyn Fn(&[&str], &Path) -> Result<(i32, String), String>;

/// The per-mod "xmake Env" field: `KEY=VALUE` entries separated by `;`; entries without `=` are ignored.
pub fn parse_build_env(text: &str) -> Vec<(String, String)> {
    let pairs = text.split(';').filter_map(|entry| entry.split_once('='));
    pairs.map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).filter(|(k, _)| !k.is_empty()).collect()
}

pub fn command_runner(env: Vec<(String, String)>) -> impl Fn(&[&str], &Path) -> Result<(i32, String), String> {
    move |args, cwd| {
        let mut command = Command::new(args[0]);
        command.args(&args[1..]).current_dir(cwd).envs(env.iter().map(|(k, v)| (k, v)));
        let out = command.output().map_err(|e| format!("{}: {e}", args[0]))?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        Ok((out.status.code().unwrap_or(-1), text))
    }
}

pub fn run_xse_build(src_dir: &Path, run: RunCommand, emit: &mut dyn FnMut(&str)) -> Result<(), String> {
    for action in ["build", "install"] {
        emit(&format!("Running: xmake {action} -y  (cwd={})", src_dir.display()));
        let (code, output) = run(&["xmake", action, "-y"], src_dir)?;
        for line in output.lines() {
            emit(line);
        }
        if code != 0 {
            return Err(format!("xmake {action} failed — see output above."));
        }
    }
    emit("DLL built and staged.");
    Ok(())
}

pub fn build_for_deploy(src_dir: &Path, run: RunCommand, emit: &mut dyn FnMut(&str)) -> Result<(), String> {
    run_xse_build(src_dir, run, emit)?;
    sync_built_plugins(src_dir, run, emit)?;
    Ok(())
}

/// `xmake install` can leave `<xse>/Plugins/` empty or holding an old DLL (no install rules, or only some targets).
/// Copies any built DLL/PDB that staging lacks or has older, for this project's targets only (the build dir
/// keeps DLLs of removed targets).
pub fn sync_built_plugins(src_dir: &Path, run: RunCommand, emit: &mut dyn FnMut(&str)) -> Result<(), String> {
    let (_, listing) = run(&["xmake", "show", "-l", "targets"], src_dir)?;
    // The listing is colourised even when piped: split on anything that cannot be part of a target name.
    let targets: Vec<&str> = listing.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-' || c == '.')).collect();
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let dlls_in = |dir: &Path| -> Vec<PathBuf> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "dll")).collect()
    };
    let newest_dll = |dir: &Path| dlls_in(dir).iter().filter_map(|p| modified(p)).max();
    let modes = std::fs::read_dir(src_dir.join("build/windows/x64")).into_iter().flatten().flatten();
    let Some(build_dir) = modes.map(|e| e.path()).filter(|p| p.is_dir()).max_by_key(|p| newest_dll(p)) else {
        return Ok(());
    };
    let plugins = src_dir.join(xse_name_for(src_dir)).join("Plugins");
    std::fs::create_dir_all(&plugins).map_err(|e| format!("{}: {e}", plugins.display()))?;
    for dll in dlls_in(&build_dir) {
        for source in [dll.clone(), dll.with_extension("pdb")] {
            let destination = plugins.join(source.file_name().unwrap());
            let stem = source.file_stem().unwrap().to_string_lossy();
            if !targets.contains(&&*stem) {
                continue;
            }
            let stale = match (modified(&source), modified(&destination)) {
                (Some(built), Some(staged)) => staged < built,
                (Some(_), None) => true,
                _ => false,
            };
            if stale {
                std::fs::copy(&source, &destination).map_err(|e| format!("{}: {e}", destination.display()))?;
                emit(&format!("Staged from build output: {}", destination.display()));
            }
        }
    }
    Ok(())
}

impl ModBuilderApp {
    pub fn on_xse_build(&mut self) {
        let mod_name = self.selected_mod().to_string();
        let Some(src_dir): Option<PathBuf> = self.selected_xse_src_dir() else { return };
        let description = format!("Building {} plugin {mod_name}", xse_name_for(&src_dir));
        let env = parse_build_env(&self.ms.build_env);
        self.run_fn(Box::new(move |emit| run_xse_build(&src_dir, &command_runner(env), emit)), None, &description);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn sync_stages_missing_and_stale_plugins_only() {
        let tmp = tempfile::tempdir().unwrap();
        let build = tmp.path().join("build/windows/x64/releasedbg");
        let plugins = tmp.path().join("F4SE/Plugins");
        std::fs::create_dir_all(&build).unwrap();
        std::fs::create_dir_all(&plugins).unwrap();
        std::fs::write(plugins.join("Old.dll"), "old").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        for name in ["Old.dll", "New.dll", "New.pdb"] {
            std::fs::write(build.join(name), "built").unwrap();
        }
        std::fs::write(build.join("Fresh.dll"), "built").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(plugins.join("Fresh.dll"), "keep").unwrap();
        let targets = |_: &[&str], _: &Path| Ok((0, "Old\x1b[0m  New\x1b[0m\r\nFresh".to_string()));
        std::fs::write(build.join("Removed.dll"), "built").unwrap();
        sync_built_plugins(tmp.path(), &targets, &mut |_| {}).unwrap();
        assert!(!plugins.join("Removed.dll").exists());
        let read = |n: &str| std::fs::read_to_string(plugins.join(n)).unwrap();
        assert_eq!((read("Old.dll").as_str(), read("New.dll").as_str(), read("New.pdb").as_str()), ("built", "built", "built"));
        assert_eq!(read("Fresh.dll"), "keep");
    }

    #[test]
    fn build_env_parses_pairs_and_reaches_the_command() {
        let env = parse_build_env(" FUSIONFRAMEWORK_DIR = D:/a b/fw ; junk;; =x; EMPTY=");
        let expected = [("FUSIONFRAMEWORK_DIR", "D:/a b/fw"), ("EMPTY", "")].map(|(k, v)| (k.to_string(), v.to_string()));
        assert_eq!(env, expected);
        let run = command_runner(vec![("MK_BUILD_ENV_TEST".into(), "seen".into())]);
        let (code, out) = run(&["cmd", "/c", "echo %MK_BUILD_ENV_TEST%"], Path::new(".")).unwrap();
        assert_eq!((code, out.trim()), (0, "seen"));
    }

    #[test]
    fn builds_before_staging_and_stops_on_failure() {
        for build_fails in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let calls = RefCell::new(Vec::new());
            let run = |args: &[&str], cwd: &Path| {
                assert_eq!(cwd, tmp.path());
                calls.borrow_mut().push(args.join(" "));
                Ok((if build_fails { 1 } else { 0 }, "compiler output\n".to_string()))
            };
            let mut messages = Vec::new();
            let result = run_xse_build(tmp.path(), &run, &mut |l| messages.push(l.to_string()));
            let mut expected = vec!["xmake build -y".to_string()];
            if build_fails {
                assert_eq!(result.unwrap_err(), "xmake build failed — see output above.");
            } else {
                result.unwrap();
                expected.push("xmake install -y".into());
            }
            assert_eq!(*calls.borrow(), expected);
            assert!(messages.contains(&"compiler output".to_string()));
            assert_eq!(messages.contains(&"DLL built and staged.".to_string()), !build_fails);
        }
    }
}
