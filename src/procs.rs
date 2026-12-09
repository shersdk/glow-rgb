//! Tiny process lookup, used to warn when SignalRGB is running and will fight
//! us for the LED controller.

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

fn exe_name(entry: &PROCESSENTRY32W) -> String {
    let mut s = String::new();
    for w in entry.szExeFile {
        if w == 0 {
            break;
        }
        s.push(char::from_u32(w as u32).unwrap_or('?'));
    }
    s
}

/// True if any process with this executable name is running.
pub fn is_running(exe: &str) -> bool {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

        let mut found = false;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                if exe_name(&entry).eq_ignore_ascii_case(exe) {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

/// The SignalRGB processes that actually drive the LEDs. The separate Windows
/// service (`SignalRgbService.exe`) is left alone: it needs admin to stop and
/// does not render.
pub const SIGNALRGB: &[&str] = &["SignalRgb.exe", "SignalRgbLauncher.exe"];

pub fn signalrgb_running() -> bool {
    SIGNALRGB.iter().any(|n| is_running(n))
}
