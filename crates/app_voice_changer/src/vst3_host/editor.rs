//! Plugin editors run in the `voice_vst3_editor` helper process so a crashing editor cannot take the toolkit down.
//! Protocol, one JSON object per line: the app writes `{"plugin_path", "params"}` to the helper's stdin;
//! the helper writes `{"params": {...}}` every 200 ms while the window is open and on close, or `{"error": "..."}`.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use mk_core::paths::AppPaths;
use serde_json::{Map, Value, json};

pub const HELPER_EXE: &str = "voice_vst3_editor.exe";

/// The helper next to the running exe (release packaging copies it there).
pub fn helper_path() -> PathBuf {
    AppPaths::exe_dir().join(HELPER_EXE)
}

pub enum EditorMessage {
    Params(Map<String, Value>),
    Error(String),
}

pub struct EditorSession {
    pub plugin_path: String,
    child: Child,
    rx: Receiver<EditorMessage>,
    finished: bool,
}

impl EditorSession {
    pub fn spawn(program: &Path, args: &[&str], plugin_path: &str, params: &Map<String, Value>) -> Result<Self, String> {
        if !program.is_file() {
            return Err(format!(
                "plugin editor helper not found at {} (build `-p app_voice_changer --bin voice_vst3_editor` and copy it next to ModBox21.exe)",
                program.display()
            ));
        }
        let mut command = Command::new(program);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
        let mut child = command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{}: {e}", program.display()))?;
        if let Some(mut stdin) = child.stdin.take() {
            // A helper that already exited closes the pipe; its output still says why.
            let _ = writeln!(stdin, "{}", json!({"plugin_path": plugin_path, "params": params}));
        }
        let stdout = child.stdout.take().ok_or("no helper stdout")?;
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let msg = match serde_json::from_str::<Value>(line.trim()) {
                    Ok(Value::Object(mut m)) => match (m.remove("params"), m.remove("error")) {
                        (Some(Value::Object(p)), _) => EditorMessage::Params(p),
                        (_, Some(e)) => EditorMessage::Error(e.as_str().unwrap_or_default().to_owned()),
                        _ => continue,
                    },
                    _ => continue,
                };
                if tx.send(msg).is_err() {
                    break;
                }
            }
        });
        Ok(Self { plugin_path: plugin_path.to_owned(), child, rx, finished: false })
    }

    /// Everything the helper sent since the last call; `finished()` turns true once its output ends.
    pub fn drain(&mut self) -> Vec<EditorMessage> {
        let mut out = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(m) => out.push(m),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.finished = true;
                    let _ = self.child.wait();
                    break;
                }
            }
        }
        out
    }

    pub fn finished(&self) -> bool {
        self.finished
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.finished = true;
    }
}

/// Copies changed values into a card's params; only keys the card already has.
pub fn merge_params(target: &mut Map<String, Value>, update: &Map<String, Value>) -> usize {
    let mut changed = 0;
    for (k, v) in update {
        if let Some(slot) = target.get_mut(k)
            && slot != v
        {
            *slot = v.clone();
            changed += 1;
        }
    }
    changed
}

#[cfg(windows)]
pub fn run_helper(request: &str, out: &mut dyn Write) -> Result<(), String> {
    use super::module::Module;
    use super::{chain_value, describe, resolve_params};
    use vst3::Steinberg::{IPlugViewTrait, ViewRect, kPlatformTypeHWND, kResultOk};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_DESTROY {
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    let req: Value = serde_json::from_str(request).map_err(|e| format!("bad request: {e}"))?;
    let path = req["plugin_path"].as_str().ok_or("missing plugin_path")?.to_owned();
    let params = req["params"].as_object().cloned().unwrap_or_default();
    let module = Module::load(Path::new(&path))?;
    let instance = module.instantiate()?;
    let described = describe(&instance);
    for (id, v) in resolve_params(&instance, &described, &params) {
        instance.set_normalized(id, v);
    }
    let names: Vec<String> = params.keys().cloned().collect();
    let snapshot = |instance: &super::module::Instance| -> Value {
        let map: Map<String, Value> = described
            .iter()
            .filter(|(n, _)| names.contains(n))
            .map(|(n, m)| (n.clone(), chain_value(instance, m, instance.get_normalized(m.id))))
            .collect();
        json!({ "params": map })
    };
    let view = instance.create_view().ok_or("Plugin has no editor")?;
    let mut rect = ViewRect { left: 0, top: 0, right: 640, bottom: 480 };
    unsafe { view.getSize(&mut rect) };
    let title: Vec<u16> = Path::new(&path).file_stem().unwrap_or_default().to_string_lossy().encode_utf16().chain([0]).collect();
    let class: Vec<u16> = "ModBox21Vst3Editor\0".encode_utf16().collect();
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut r = RECT { left: 0, top: 0, right: rect.right - rect.left, bottom: rect.bottom - rect.top };
        AdjustWindowRect(&mut r, style, 0);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), style, ((sw - w) / 2).max(0), ((sh - h) / 2).max(0), w, h, std::ptr::null_mut(), std::ptr::null_mut(), hinstance, std::ptr::null());
        if hwnd.is_null() {
            return Err("CreateWindowExW failed".into());
        }
        if view.attached(hwnd, kPlatformTypeHWND) != kResultOk {
            DestroyWindow(hwnd);
            return Err("the plugin editor refused the window".into());
        }
        ShowWindow(hwnd, SW_SHOW);
        SetTimer(hwnd, 1, 200, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.message == WM_TIMER && msg.hwnd == hwnd {
                let _ = writeln!(out, "{}", snapshot(&instance));
                let _ = out.flush();
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        view.removed();
    }
    drop(view);
    let _ = writeln!(out, "{}", snapshot(&instance));
    let _ = out.flush();
    drop(instance);
    drop(module);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_only_touches_existing_keys() {
        let mut target: Map<String, Value> = serde_json::from_value(json!({"gain": 0.5, "mode": "A"})).unwrap();
        let update: Map<String, Value> = serde_json::from_value(json!({"gain": 0.75, "mode": "A", "other": 1})).unwrap();
        assert_eq!(merge_params(&mut target, &update), 1);
        assert_eq!(target, serde_json::from_value::<Map<String, Value>>(json!({"gain": 0.75, "mode": "A"})).unwrap());
    }

    /// A stand-in helper (a .cmd script) proves the client reads snapshot lines and notices the exit.
    #[cfg(windows)]
    #[test]
    fn session_reads_helper_lines() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake_helper.cmd");
        std::fs::write(&script, "@echo {\"params\": {\"gain\": 0.25}}
@echo {\"error\": \"x\"}
").unwrap();
        let mut s = EditorSession::spawn(&script, &[], "p.vst3", &Map::new()).unwrap();
        let mut msgs = Vec::new();
        for _ in 0..200 {
            msgs.extend(s.drain());
            if s.finished() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(s.finished());
        assert!(matches!(&msgs[0], EditorMessage::Params(p) if p["gain"] == 0.25));
        assert!(matches!(&msgs[1], EditorMessage::Error(e) if e == "x"));
    }
}
