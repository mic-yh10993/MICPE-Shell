//! Runtime Windows shell icons: stock icons and file icons from the system shell (shell32/imageres
//! behind SHGetStockIconInfo / SHGetFileInfo, plus ExtractIconEx for exe/dll resources). Nothing is
//! bundled; every icon is taken from the running Windows at draw time and cached by the caller key.
//! Returns an HICON as isize (0 = none); cached icons live for the process, callers must not destroy them.
use std::collections::HashMap;
use windows_sys::Win32::{
    UI::Shell::*,
    UI::WindowsAndMessaging::DestroyIcon,
};

thread_local! {
    static CACHE: std::cell::RefCell<HashMap<String, isize>> = std::cell::RefCell::new(HashMap::new());
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn cached(key: String, make: impl FnOnce() -> isize) -> isize {
    CACHE.with_borrow_mut(|c| *c.entry(key).or_insert_with(make))
}

/// A stock shell icon (SIID_*), large when `px` is over 24.
pub unsafe fn stock(id: u32, px: i32) -> isize {
    cached(format!("stock:{id}:{}", px > 24), || unsafe {
        let mut si: SHSTOCKICONINFO = std::mem::zeroed();
        si.cbSize = std::mem::size_of::<SHSTOCKICONINFO>() as u32;
        let flags = SHGSI_ICON | if px > 24 { SHGSI_LARGEICON } else { SHGSI_SMALLICON };
        if SHGetStockIconInfo(id as SHSTOCKICONID, flags, &mut si) >= 0 && !si.hIcon.is_null() {
            si.hIcon as isize
        } else {
            0
        }
    })
}

/// The shell's icon for a real path (file, folder, drive root, exe, shell parsing name).
pub unsafe fn file(path: &str, px: i32) -> isize {
    cached(format!("file:{}:{}", path.to_lowercase(), px > 24), || unsafe {
        let mut fi: SHFILEINFOW = std::mem::zeroed();
        let flags = SHGFI_ICON | if px > 24 { SHGFI_LARGEICON } else { SHGFI_SMALLICON };
        SHGetFileInfoW(wide(path).as_ptr(), 0, &mut fi, std::mem::size_of::<SHFILEINFOW>() as u32, flags);
        if !fi.hIcon.is_null() {
            return fi.hIcon as isize;
        }
        // not a real path (a bare extension, a missing target): by attributes, so something always shows
        let mut fi: SHFILEINFOW = std::mem::zeroed();
        SHGetFileInfoW(wide(path).as_ptr(), 0x80, &mut fi, std::mem::size_of::<SHFILEINFOW>() as u32, flags | SHGFI_USEFILEATTRIBUTES);
        fi.hIcon as isize
    })
}

/// An icon resource out of a system exe/dll (shell32.dll, imageres.dll, Taskmgr.exe, ...).
pub unsafe fn dll(path: &str, index: i32, px: i32) -> isize {
    cached(format!("dll:{}:{index}:{}", path.to_lowercase(), px > 24), || unsafe {
        let (mut large, mut small) = (std::ptr::null_mut(), std::ptr::null_mut());
        if ExtractIconExW(wide(path).as_ptr(), index, &mut large, &mut small, 1) == 0 {
            return 0;
        }
        let (keep, drop) = if px > 24 { (large, small) } else { (small, large) };
        if !drop.is_null() {
            DestroyIcon(drop);
        }
        keep as isize
    })
}

fn sys32(name: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32\{name}")
}

/// A named Windows icon for our own components and settings categories, aligned with the originals.
pub unsafe fn known(name: &str, px: i32) -> isize {
    unsafe {
        match name {
            "explorer" => {
                let exe = format!(r"{}\explorer.exe", std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()));
                let ic = file(&exe, px);
                if ic != 0 { ic } else { stock(SIID_FOLDER as u32, px) }
            }
            "thispc" => stock(SIID_DESKTOPPC as u32, px),
            "settings" => {
                let ic = file(&sys32("control.exe"), px);
                if ic != 0 { ic } else { stock(SIID_SETTINGS as u32, px) }
            }
            "taskmgr" => {
                let ic = file(&sys32("Taskmgr.exe"), px);
                if ic != 0 { ic } else { stock(SIID_APPLICATION as u32, px) }
            }
            "cmd" => file(&sys32("cmd.exe"), px),
            "regedit" => file(&format!(r"{}\regedit.exe", std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())), px),
            "photo" => stock(SIID_IMAGEFILES as u32, px),
            "recycle" => stock(SIID_RECYCLER as u32, px),
            "recycle_full" => stock(SIID_RECYCLERFULL as u32, px),
            "folder" => stock(SIID_FOLDER as u32, px),
            "home" => stock(SIID_FOLDER as u32, px),
            "desktop" => shell_folder("Desktop", px),
            "downloads" => shell_folder("Downloads", px),
            "documents" => shell_folder("Personal", px),
            "pictures" => shell_folder("My Pictures", px),
            "music" => shell_folder("My Music", px),
            "videos" => shell_folder("My Video", px),
            "drive" => stock(SIID_DRIVEFIXED as u32, px),
            "display" => stock(SIID_DESKTOPPC as u32, px),
            "sound" => stock(SIID_AUDIOFILES as u32, px),
            "network" => stock(SIID_NETWORKCONNECT as u32, px),
            "bluetooth" => stock(SIID_INTERNET as u32, px),
            "personalization" => stock(SIID_IMAGEFILES as u32, px),
            "taskbar" => {
                let exe = format!(r"{}\explorer.exe", std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()));
                let ic = file(&exe, px);
                if ic != 0 { ic } else { stock(SIID_SETTINGS as u32, px) }
            }
            "about" => stock(SIID_INFO as u32, px),
            "language" => stock(SIID_WORLD as u32, px),
            "theme" => stock(SIID_IMAGEFILES as u32, px),
            "accent" => stock(SIID_IMAGEFILES as u32, px),
            "wallpaper" => stock(SIID_IMAGEFILES as u32, px),
            "app" => stock(SIID_APPLICATION as u32, px),
            _ => 0,
        }
    }
}

/// A known folder's own shell icon (Desktop, Downloads, ...), by its real path.
unsafe fn shell_folder(name: &str, px: i32) -> isize {
    use windows_sys::core::GUID;
    let guid = match name {
        "Desktop" => GUID { data1: 0xB4BFCC3A, data2: 0xDB2C, data3: 0x424C, data4: [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41] },
        "Downloads" => GUID { data1: 0x374DE290, data2: 0x123F, data3: 0x4565, data4: [0x91, 0x64, 0x39, 0xC4, 0x92, 0x5E, 0x46, 0x7B] },
        "Personal" => GUID { data1: 0xFDD39AD0, data2: 0x238F, data3: 0x46AF, data4: [0xAD, 0xB4, 0x6C, 0x85, 0x48, 0x03, 0x69, 0xC7] },
        "My Pictures" => GUID { data1: 0x33E28130, data2: 0x4E1E, data3: 0x4676, data4: [0x83, 0x5A, 0x98, 0x39, 0x5C, 0x3B, 0xC3, 0xBB] },
        "My Music" => GUID { data1: 0x4BD8D571, data2: 0x6D19, data3: 0x48D3, data4: [0xBE, 0x97, 0x42, 0x22, 0x20, 0x08, 0x0E, 0x43] },
        _ => GUID { data1: 0x18989B1D, data2: 0x99B5, data3: 0x455B, data4: [0x84, 0x1C, 0xAB, 0x7C, 0x74, 0xE4, 0xDD, 0xFC] },
    };
    unsafe {
        let mut ptr: *mut u16 = std::ptr::null_mut();
        if SHGetKnownFolderPath(&guid, 0, std::ptr::null_mut(), &mut ptr) >= 0 && !ptr.is_null() {
            let mut n = 0;
            while *ptr.add(n) != 0 { n += 1; }
            let path = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, n));
            windows_sys::Win32::System::Com::CoTaskMemFree(ptr as *const std::ffi::c_void);
            let ic = file(&path, px);
            if ic != 0 { return ic; }
        }
        stock(SIID_FOLDER as u32, px)
    }
}

/// Draws the named Windows icon (see `known`) into the square at (x, y) of side `px`. False when there is none.
pub unsafe fn draw_named(dc: isize, name: &str, x: i32, y: i32, px: i32) -> bool {
    unsafe { draw(dc, known(name, px), x, y, px) }
}

/// Draws `icon` (from stock/file/dll/known) into the square at (x, y) of side `px`. False when there is none.
pub unsafe fn draw(dc: isize, icon: isize, x: i32, y: i32, px: i32) -> bool {
    if icon == 0 {
        return false;
    }
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DrawIconEx(dc as _, x, y, icon as _, px, px, 0, std::ptr::null_mut(), windows_sys::Win32::UI::WindowsAndMessaging::DI_NORMAL) != 0 }
}
