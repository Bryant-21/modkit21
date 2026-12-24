//! The desktop's monitors, for placing the game window with `iLocation X/Y`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// GDI device name such as `\\.\DISPLAY2`; stable across launches, unlike positions.
    pub device: String,
    /// Left, top, width, height in virtual-desktop pixels (negative left/top is left of/above primary).
    pub rect: [i32; 4],
    pub primary: bool,
}

impl Monitor {
    /// `Display 2  2560 x 1440 (primary)`, numbered like Windows display settings' device names.
    pub fn label(&self) -> String {
        let [_, _, width, height] = self.rect;
        let number = self.device.trim_start_matches(|c: char| !c.is_ascii_digit());
        format!("Display {number}  {width} x {height}{}", if self.primary { " (primary)" } else { "" })
    }
}

#[cfg(windows)]
pub fn monitors() -> Vec<Monitor> {
    use std::ffi::c_void;
    #[repr(C)]
    struct Rect([i32; 4]);
    #[repr(C)]
    struct MonitorInfoEx {
        size: u32,
        monitor: Rect,
        work: Rect,
        flags: u32,
        device: [u16; 32],
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumDisplayMonitors(
            dc: *mut c_void,
            clip: *const Rect,
            callback: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Rect, isize) -> i32,
            data: isize,
        ) -> i32;
        fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfoEx) -> i32;
    }
    unsafe extern "system" fn collect(monitor: *mut c_void, _: *mut c_void, _: *mut Rect, data: isize) -> i32 {
        let mut info = MonitorInfoEx { size: size_of::<MonitorInfoEx>() as u32, monitor: Rect([0; 4]), work: Rect([0; 4]), flags: 0, device: [0; 32] };
        // SAFETY: `info` is a correctly sized MONITORINFOEXW; `data` is the Vec passed below.
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
            let [left, top, right, bottom] = info.monitor.0;
            let end = info.device.iter().position(|&c| c == 0).unwrap_or(32);
            let found = unsafe { &mut *(data as *mut Vec<Monitor>) };
            found.push(Monitor {
                device: String::from_utf16_lossy(&info.device[..end]),
                rect: [left, top, right - left, bottom - top],
                primary: info.flags & 1 != 0,
            });
        }
        1
    }
    let mut found: Vec<Monitor> = Vec::new();
    // SAFETY: the callback only runs during this call, while `found` is alive.
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), collect, &mut found as *mut _ as isize) };
    found.sort_by_key(|m| (m.rect[0], m.rect[1]));
    found
}

#[cfg(not(windows))]
pub fn monitors() -> Vec<Monitor> {
    Vec::new()
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn the_desktop_has_one_primary_monitor() {
        let found = super::monitors();
        assert_eq!(found.iter().filter(|m| m.primary).count(), 1, "{found:?}");
        assert!(found.iter().all(|m| m.device.starts_with(r"\\.\DISPLAY") && m.rect[2] > 0 && m.rect[3] > 0), "{found:?}");
    }
}
