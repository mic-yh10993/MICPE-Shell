//! Win+D without Explorer: minimize every app window, press again to bring the same windows back.
//! Used by reshell (keyboard hook) and rs-shell (when it is the shell).
//!
//! v0.7.8 (open chain): the well-known shell namespace folders are
//! recognised by CLSID directly — from the PIDL bytes or the parsing
//! name — so opening This PC / Recycle Bin never goes through a
//! synchronous shell32 attribute query (GetAttributesOf on a drive
//! item can block on volume/network probing; the field symptom was
//! a desktop This PC click with no reaction). A recognised target
//! launches the file window with a plain CreateProcess carrying the
//! target (--pidl-hex / --path), no token machinery involved.
//! GPL-3.0-or-later.
use std::sync::Mutex;
use windows_sys::{
    core::BOOL,
    Win32::{Foundation::{HWND, LPARAM}, UI::WindowsAndMessaging::*},
};

static HIDDEN: Mutex<Vec<isize>> = Mutex::new(Vec::new());

/// Anything open on screen means "minimize": after a window was brought back by hand the old list must not turn the next
/// press into a silent "restore".
pub fn toggle() {
    let mut hid = HIDDEN.lock().unwrap();
    unsafe {
        let mut v: Vec<isize> = vec![];
        EnumWindows(Some(collect), &mut v as *mut _ as LPARAM);
        if !v.is_empty() {
            v.iter().for_each(|&h| { ShowWindow(h as HWND, SW_MINIMIZE); });
            *hid = v;
        } else {
            hid.iter().for_each(|&h| { if IsWindow(h as HWND) != 0 { ShowWindow(h as HWND, SW_RESTORE); } });
            hid.clear();
        }
    }
}

unsafe extern "system" fn collect(h: HWND, lp: LPARAM) -> BOOL {
    unsafe {
        let mut cloaked = 0u32; // DWMWA_CLOAKED: UWP ghosts that are "visible" but not on screen
        crate::dynapi::dwm::get_window_attribute(h as isize, 14, &mut cloaked as *mut _ as _, 4);
        let tool = GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0; // topbar, desktop, tray hosts
        if IsWindowVisible(h) != 0 && IsIconic(h) == 0 && !tool && cloaked == 0 && GetWindow(h, GW_OWNER).is_null() && GetWindowTextLengthW(h) > 0 && !is_desktop(h) {
            (*(lp as *mut Vec<isize>)).push(h as isize);
        }
        1
    }
}

/// The desktop itself (Explorer's, or the rust-explorer one, which also registers as "Progman") must never be minimized.
fn is_desktop(h: HWND) -> bool {
    let mut cls = [0u16; 32];
    let n = unsafe { GetClassNameW(h, cls.as_mut_ptr(), cls.len() as i32) } as usize;
    is_desktop_class(&String::from_utf16_lossy(&cls[..n]))
}

fn is_desktop_class(c: &str) -> bool {
    matches!(c, "Progman" | "WorkerW")
}

// ---------------------------------------------------------------------------
// v0.7.8: known namespace CLSIDs + token-free explorer launch
// ---------------------------------------------------------------------------

/// The shell namespace folders the open chain recognises directly:
/// (stable name for logs, CLSID with braces). Recognition is by
/// CLSID bytes inside the PIDL or by the parsing name, never by a
/// shell attribute query.
pub const KNOWN_CLSIDS: &[(&str, &str)] = &[
    ("thispc", "{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
    ("recycle", "{645FF040-5081-101B-9F08-00AA002F954E}"),
    ("network", "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}"),
    ("desktop", "{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}"),
    ("controlpanel", "{26EE0668-A00A-44D7-9371-BEB064C98683}"),
    ("userfiles", "{59031A47-3F72-44A7-89C5-5595FE6B30EE}"),
    ("documents", "{FDD39AD0-238F-46AF-9275-6C95439B08C1}"),
    ("downloads", "{374DE290-123F-4565-9164-39C4925E467B}"),
    ("pictures", "{33E28130-4E1E-4676-835A-98395C3BC3BB}"),
    ("music", "{4BD8D571-6D19-48D3-BE97-422220080E43}"),
    ("videos", "{18989B1D-99B5-455B-841C-AB7C74E4DDFC}"),
    ("quickaccess", "{679F85CB-0220-4080-B29B-5540CC05AAB6}"),
];

/// A braced CLSID string ("{20D04FE0-...}") as the 16 bytes a PIDL
/// carries (GUID binary layout: Data1/Data2/Data3 little-endian,
/// Data4 as written). None for a malformed string.
pub fn guid_bytes(clsid: &str) -> Option<[u8; 16]> {
    let s = clsid.trim().trim_start_matches('{').trim_end_matches('}');
    let mut parts = s.split('-');
    let d1 = u32::from_str_radix(parts.next()?, 16).ok()?;
    let d2 = u16::from_str_radix(parts.next()?, 16).ok()?;
    let d3 = u16::from_str_radix(parts.next()?, 16).ok()?;
    let d4a = parts.next()?;
    let d4b = parts.next()?;
    if parts.next().is_some() || d4a.len() != 4 || d4b.len() != 12 {
        return None;
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&d1.to_le_bytes());
    out[4..6].copy_from_slice(&d2.to_le_bytes());
    out[6..8].copy_from_slice(&d3.to_le_bytes());
    let tail = format!("{d4a}{d4b}");
    for i in 0..8 {
        out[8 + i] = u8::from_str_radix(&tail[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// The stable name of a known CLSID inside a parsing name
/// ("::{20D04FE0-...}", "shell:MyComputerFolder" is NOT resolved
/// here — parsing names with a braced CLSID only), for logs and
/// direct-recognition decisions.
pub fn known_clsid_in_parsing(parsing: &str) -> Option<&'static str> {
    let low = parsing.to_lowercase();
    KNOWN_CLSIDS.iter().find(|(_, c)| low.contains(&c.to_lowercase())).map(|(n, _)| *n)
}

/// The CLSID string (braced) for a stable known name.
pub fn clsid_of(name: &str) -> Option<&'static str> {
    KNOWN_CLSIDS.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

fn explorer_exe() -> Option<std::path::PathBuf> {
    let sib = crate::sibling("MICPE-Explorer.exe");
    if sib.is_file() {
        return Some(sib);
    }
    let cur = std::env::current_exe().ok()?;
    let name = cur.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name == "micpe-explorer.exe" {
        Some(cur)
    } else {
        None
    }
}

/// Launch the file window on an exact PIDL (hex form, the core's
/// --pidl-hex protocol) with a plain CreateProcess: no shell
/// association, no token borrowing — the SYSTEM-session-safe route
/// for This PC / namespace opens. True when the process started.
pub fn launch_explorer_pidl_hex(hex: &str) -> bool {
    launch_explorer_args(&["--pidl-hex", hex], &format!("pidl-hex len={}", hex.len()))
}

/// Launch the file window on a parsing name or filesystem path
/// (--path). Same token-free CreateProcess route.
pub fn launch_explorer_parsing(parsing: &str) -> bool {
    let known = known_clsid_in_parsing(parsing).unwrap_or("-");
    launch_explorer_args(&["--path", parsing], &format!("path='{parsing}' known={known}"))
}

fn launch_explorer_args(args: &[&str], what: &str) -> bool {
    let Some(exe) = explorer_exe() else {
        crate::launch::open_log(&format!("launch-explorer {what} ok=0 exe-missing"));
        return false;
    };
    match std::process::Command::new(&exe).args(args).spawn() {
        Ok(child) => {
            crate::launch::open_log(&format!("launch-explorer {what} pid={} ok=1", child.id()));
            true
        }
        Err(e) => {
            crate::launch::open_log(&format!("launch-explorer {what} ok=0 err={e} os={:?}", e.raw_os_error()));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn desktop_classes() {
        assert!(super::is_desktop_class("Progman"));
        assert!(!super::is_desktop_class("Notepad"));
    }

    #[test]
    fn guid_bytes_match_com_layout() {
        // This PC {20D04FE0-3AEA-1069-A2D8-08002B30309D}
        let b = super::guid_bytes("{20D04FE0-3AEA-1069-A2D8-08002B30309D}").unwrap();
        assert_eq!(&b[0..4], &[0xE0, 0x4F, 0xD0, 0x20]);
        assert_eq!(&b[4..6], &[0xEA, 0x3A]);
        assert_eq!(&b[6..8], &[0x69, 0x10]);
        assert_eq!(&b[8..16], &[0xA2, 0xD8, 0x08, 0x00, 0x2B, 0x30, 0x30, 0x9D]);
        assert!(super::guid_bytes("junk").is_none());
        assert_eq!(super::known_clsid_in_parsing("::{20d04fe0-3aea-1069-a2d8-08002b30309d}"), Some("thispc"));
        assert_eq!(super::clsid_of("recycle"), Some("{645FF040-5081-101B-9F08-00AA002F954E}"));
    }
}
