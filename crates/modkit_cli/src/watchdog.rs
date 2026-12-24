//! Exits when the launching shell dies: Windows would otherwise leave modkit running with its native
//! workers holding memory. Watches the parent handle, not stdin, because some commands read piped stdin.

use std::thread;

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

    pub fn parent_pid() -> Option<u32> {
        let me = std::process::id();
        // SAFETY: snapshot handle is closed on every path; entry is a zeroed POD with dwSize set.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut found = None;
            let mut more = Process32FirstW(snapshot, &mut entry) != 0;
            while more {
                if entry.th32ProcessID == me {
                    found = Some(entry.th32ParentProcessID);
                    break;
                }
                more = Process32NextW(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
            found
        }
    }

    /// Blocks until `pid` exits; false if it could not be watched (already gone or no access).
    pub fn wait_for_exit(pid: u32) -> bool {
        // SAFETY: the handle is checked and closed.
        unsafe {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if handle.is_null() {
                return false;
            }
            WaitForSingleObject(handle, INFINITE);
            CloseHandle(handle);
            true
        }
    }
}

#[cfg(not(windows))]
mod imp {
    // shortcut: modkit ships for Windows only; other platforms run without a watchdog.
    pub fn parent_pid() -> Option<u32> {
        None
    }
    pub fn wait_for_exit(_pid: u32) -> bool {
        false
    }
}

/// Starts a detached thread that calls `on_exit` only when the parent's exit is observed.
pub fn install_parent_death_watchdog(on_exit: fn() -> !) {
    let Some(parent) = imp::parent_pid().filter(|pid| *pid != 0) else { return };
    let _ = thread::Builder::new().name("parent-death-watchdog".into()).spawn(move || {
        if imp::wait_for_exit(parent) {
            on_exit();
        }
    });
}
