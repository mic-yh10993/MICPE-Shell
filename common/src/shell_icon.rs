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
    static CACHE: std::cell::RefCell<HashMap<String, isize>> = const { std::cell::RefCell::new(HashMap::new()) };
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
            "settings" => stock(SIID_SETTINGS as u32, px),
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
            "taskbar" => stock(SIID_SETTINGS as u32, px),
            "about" => stock(SIID_INFO as u32, px),
            "language" => stock(SIID_WORLD as u32, px),
            "theme" => stock(SIID_IMAGEFILES as u32, px),
            "accent" => stock(SIID_SETTINGS as u32, px),
            "wallpaper" => stock(SIID_IMAGEFILES as u32, px),
            "app" => stock(SIID_APPLICATION as u32, px),
            _ => 0,
        }
    }
}

/// A known folder's own shell icon (Desktop, Downloads, ...), by its shell parsing name.
unsafe fn shell_folder(name: &str, px: i32) -> isize {
    let ic = unsafe { file(&format!("shell:{name}"), px) };
    if ic != 0 { ic } else { unsafe { stock(SIID_FOLDER as u32, px) } }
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
