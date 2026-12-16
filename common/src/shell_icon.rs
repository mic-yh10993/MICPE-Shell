//! Runtime Windows shell icons, taken from the running Windows at draw time (nothing is bundled).
//! The chain is PE-reliable: icon resources extracted by size from imageres.dll / shell32.dll / the
//! native exe (PrivateExtractIconsW, then ExtractIconExW), then SHGetFileInfoW, then stock icons.
//! Every candidate is checked for actual pixels: in a PE image the shell icon services can hand
//! back a non-null but blank HICON, which must not count as success. Returns an HICON as isize
//! (0 = none); cached icons live for the process, callers must not destroy them (use `copy` when
//! the caller owns the result).
use std::collections::HashMap;
use std::ffi::c_void;
use windows_sys::Win32::{
    Graphics::Gdi::{CreateCompatibleDC, CreateDIBSection, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, Ellipse, GetObjectW, LineTo, MoveToEx, Polygon, Rectangle, SelectObject, BITMAP, BITMAPINFO, BI_RGB, DIB_RGB_COLORS, HBRUSH, HPEN, PS_SOLID},
    Storage::FileSystem::GetDriveTypeW,
    UI::Shell::*,
    UI::WindowsAndMessaging::{CopyImage, CreateIconIndirect, DestroyIcon, DrawIconEx, GetIconInfo, PrivateExtractIconsW, DI_NORMAL, ICONINFO, IMAGE_ICON},
};

thread_local! {
    static CACHE: std::cell::RefCell<HashMap<String, isize>> = std::cell::RefCell::new(HashMap::new());
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn cached(key: String, make: impl FnOnce() -> isize) -> isize {
    // never hold the borrow across `make`: building one icon may build another (file -> known -> dll)
    if let Some(v) = CACHE.with_borrow(|c| c.get(&key).copied()) {
        return v;
    }
    let v = make();
    CACHE.with_borrow_mut(|c| *c.entry(key).or_insert(v))
}

/// True when `icon` really draws something at `px`: the icon is rendered over a magenta DIB and
/// the changed pixels are counted. A blank HICON (the PE failure mode) changes nothing.
pub unsafe fn usable(icon: isize, px: i32) -> bool {
    if icon == 0 {
        return false;
    }
    let mut ii: ICONINFO = std::mem::zeroed();
    if GetIconInfo(icon as _, &mut ii) == 0 {
        return false;
    }
    let mut dims_ok = false;
    for bmp in [ii.hbmColor, ii.hbmMask] {
        if !bmp.is_null() {
            let mut bm: BITMAP = std::mem::zeroed();
            if GetObjectW(bmp as _, std::mem::size_of::<BITMAP>() as i32, &mut bm as *mut _ as *mut c_void) != 0 && bm.bmWidth > 0 && bm.bmHeight > 0 {
                dims_ok = true;
            }
        }
    }
    let cleanup = |ii: &ICONINFO| {
        if !ii.hbmMask.is_null() {
            DeleteObject(ii.hbmMask as _);
        }
        if !ii.hbmColor.is_null() {
            DeleteObject(ii.hbmColor as _);
        }
    };
    if !dims_ok {
        cleanup(&ii);
        return false;
    }
    let px = px.clamp(8, 64);
    let dc = CreateCompatibleDC(std::ptr::null_mut());
    if dc.is_null() {
        cleanup(&ii);
        return true; // cannot test: keep the old behaviour rather than rejecting every icon
    }
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = px;
    bmi.bmiHeader.biHeight = -px;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut c_void = std::ptr::null_mut();
    let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        DeleteDC(dc);
        cleanup(&ii);
        return true;
    }
    let old = SelectObject(dc, bmp as _);
    let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (px * px) as usize);
    pixels.fill(0xFFFF_00FF);
    DrawIconEx(dc, 0, 0, icon as _, px, px, 0, std::ptr::null_mut(), DI_NORMAL);
    let changed = pixels.iter().filter(|&&p| p != 0xFFFF_00FF).count();
    SelectObject(dc, old);
    DeleteObject(bmp as _);
    DeleteDC(dc);
    cleanup(&ii);
    changed >= ((px * px / 200).max(3) as usize)
}

/// Keeps `icon` when it draws something, destroys it and returns 0 when it is blank. For owned
/// icons only (never a shared LoadIcon result).
pub unsafe fn accept(icon: isize, px: i32) -> isize {
    if icon != 0 && usable(icon, px) {
        icon
    } else {
        if icon != 0 {
            DestroyIcon(icon as _);
        }
        0
    }
}

/// An owned copy of a cached icon at `px` (0 when the source is blank), for callers that destroy
/// what they hold.
pub unsafe fn copy(icon: isize, px: i32) -> isize {
    if icon == 0 {
        return 0;
    }
    let c = CopyImage(icon as _, IMAGE_ICON, px, px, 0) as isize;
    accept(c, px)
}

fn first(a: isize, b: isize) -> isize {
    if a != 0 { a } else { b }
}

fn sys32(name: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32\{name}")
}

fn win_dir(name: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\{name}")
}

/// An icon resource out of an exe/dll at exactly `px`: PrivateExtractIconsW first (a negative
/// index names a resource id, e.g. imageres.dll,-109), ExtractIconExW as the fallback.
fn resource_uncached(path: &str, index: i32, px: i32) -> isize {
    unsafe {
        let mut icon = std::ptr::null_mut();
        let n = PrivateExtractIconsW(wide(path).as_ptr(), index, px, px, &mut icon, std::ptr::null_mut(), 1, 0);
        if n > 0 && !icon.is_null() {
            return accept(icon as isize, px);
        }
        if index >= 0 {
            let (mut large, mut small) = (std::ptr::null_mut(), std::ptr::null_mut());
            if ExtractIconExW(wide(path).as_ptr(), index, &mut large, &mut small, 1) > 0 {
                let (keep, drop) = if px > 24 { (large, small) } else { (small, large) };
                if !drop.is_null() {
                    DestroyIcon(drop);
                }
                return accept(keep as isize, px);
            }
        }
        0
    }
}

/// An icon resource out of a system exe/dll (shell32.dll, imageres.dll, Taskmgr.exe, ...).
pub unsafe fn dll(path: &str, index: i32, px: i32) -> isize {
    cached(format!("dll:{}:{index}:{px}", path.to_lowercase()), || resource_uncached(path, index, px))
}

/// A stock shell icon (SIID_*), large when `px` is over 24. Blank stock icons count as missing.
pub unsafe fn stock(id: u32, px: i32) -> isize {
    cached(format!("stock:{id}:{}", px > 24), || unsafe {
        let mut si: SHSTOCKICONINFO = std::mem::zeroed();
        si.cbSize = std::mem::size_of::<SHSTOCKICONINFO>() as u32;
        let flags = SHGSI_ICON | if px > 24 { SHGSI_LARGEICON } else { SHGSI_SMALLICON };
        if SHGetStockIconInfo(id as SHSTOCKICONID, flags, &mut si) >= 0 && !si.hIcon.is_null() {
            accept(si.hIcon as isize, px)
        } else {
            0
        }
    })
}

fn shget_icon(path: &str, px: i32, use_attrs: bool) -> isize {
    unsafe {
        let mut fi: SHFILEINFOW = std::mem::zeroed();
        let mut flags = SHGFI_ICON | if px > 24 { SHGFI_LARGEICON } else { SHGFI_SMALLICON };
        let attr = if use_attrs {
            flags |= SHGFI_USEFILEATTRIBUTES;
            if std::path::Path::new(path).is_dir() { 0x10 } else { 0x80 }
        } else {
            0
        };
        if SHGetFileInfoW(wide(path).as_ptr(), attr, &mut fi, std::mem::size_of::<SHFILEINFOW>() as u32, flags) == 0 {
            return 0;
        }
        accept(fi.hIcon as isize, px)
    }
}

/// 16x16 pixel signature of an icon (magenta background); None when
/// blank. Comparing at 16px with a per-channel tolerance recognises
/// the same artwork across icon sizes (exact hashes do not survive
/// rescaling between 16/24/32px sources).
unsafe fn pixel_signature(icon: isize) -> Option<[u32; 256]> {
    if icon == 0 {
        return None;
    }
    let px = 16;
    let dc = CreateCompatibleDC(std::ptr::null_mut());
    if dc.is_null() {
        return Some([0xFFFF_00FF; 256]);
    }
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = px;
    bmi.bmiHeader.biHeight = -px;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut c_void = std::ptr::null_mut();
    let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        DeleteDC(dc);
        return Some([0xFFFF_00FF; 256]);
    }
    let old = SelectObject(dc, bmp as _);
    let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (px * px) as usize);
    pixels.fill(0xFFFF_00FF);
    DrawIconEx(dc, 0, 0, icon as _, px, px, 0, std::ptr::null_mut(), DI_NORMAL);
    let mut sig = [0u32; 256];
    sig.copy_from_slice(pixels);
    let changed = pixels.iter().filter(|&&p| p != 0xFFFF_00FF).count();
    SelectObject(dc, old);
    DeleteObject(bmp as _);
    DeleteDC(dc);
    if changed < 3 { None } else { Some(sig) }
}

fn sig_match(a: &[u32; 256], b: &[u32; 256]) -> bool {
    // over the pixels where either icon draws, >=85% must agree
    let mut union = 0;
    let mut agree = 0;
    for i in 0..256 {
        let (x, y) = (a[i], b[i]);
        if x == 0xFFFF_00FF && y == 0xFFFF_00FF {
            continue;
        }
        union += 1;
        let d = |s: u32| ((x >> s) & 0xFF).abs_diff((y >> s) & 0xFF);
        if d(16) <= 24 && d(8) <= 24 && d(0) <= 24 {
            agree += 1;
        }
    }
    union > 20 && agree * 100 >= union * 85
}

/// Signatures of the system's generic document / generic app icons
/// (v0.7.1: a file icon matching one of these counts as "system
/// could not provide one" and falls back to built-in).
fn generic_signatures() -> (Option<[u32; 256]>, Option<[u32; 256]>) {
    static SIGS: std::sync::OnceLock<(Option<[u32; 256]>, Option<[u32; 256]>)> = std::sync::OnceLock::new();
    *SIGS.get_or_init(|| unsafe {
        let probe = |name: &str| -> Option<[u32; 256]> {
            let mut fi: SHFILEINFOW = std::mem::zeroed();
            let flags = SHGFI_ICON | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES;
            if SHGetFileInfoW(wide(name).as_ptr(), 0x80, &mut fi, std::mem::size_of::<SHFILEINFOW>() as u32, flags) == 0 || fi.hIcon.is_null() {
                return None;
            }
            let s = pixel_signature(fi.hIcon as isize);
            DestroyIcon(fi.hIcon);
            s
        };
        (probe("micpe-probe.zzz9"), probe("micpe-probe.exe"))
    })
}

unsafe fn is_generic(icon: isize) -> bool {
    match pixel_signature(icon) {
        None => true,
        Some(sig) => {
            let (doc, app) = generic_signatures();
            doc.is_some_and(|d| sig_match(&sig, &d)) || app.is_some_and(|a| sig_match(&sig, &a))
        }
    }
}

/// shget_icon for file icons: a generic placeholder counts as a miss
/// (destroyed, 0 returned) so the chain reaches the built-in icon.
fn file_shget_icon(path: &str, px: i32, use_attrs: bool) -> isize {
    let ic = shget_icon(path, px, use_attrs);
    if ic != 0 && unsafe { is_generic(ic) } {
        unsafe { DestroyIcon(ic as _) };
        return 0;
    }
    ic
}

/// v0.7.1 CI evidence switch: force every file icon to the built-in
/// fallback (MICPE_ICON_FORCE_FALLBACK=1).
fn icon_force_fallback() -> bool {
    static FORCE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FORCE.get_or_init(|| std::env::var_os("MICPE_ICON_FORCE_FALLBACK").is_some_and(|v| v != "0"))
}

fn is_drive_root(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 2 && b[1] == b':' && (b.len() == 2 || (b.len() == 3 && (b[2] == b'\\' || b[2] == b'/')))
}

fn drive_resource(path: &str, px: i32) -> isize {
    let index = match unsafe { GetDriveTypeW(wide(path).as_ptr()) } {
        2 => 7,  // removable
        4 => 9,  // network
        5 => 11, // CD-ROM
        _ => 8,  // fixed
    };
    unsafe { dll(&sys32("shell32.dll"), index, px) }
}

fn file_uncached(path: &str, px: i32) -> isize {
    let low = path.to_lowercase();
    if low.contains("20d04fe0-3aea-1069-a2d8-08002b30309d") {
        return unsafe { known("thispc", px) };
    }
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let kind = match ext.as_str() {
        "jpg" | "jpeg" | "png" | "bmp" | "gif" | "tif" | "tiff" | "webp" | "heic" | "avif" => "image",
        "txt" | "md" | "log" | "ini" | "rtf" => "text",
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "iso" => "archive",
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => "music",
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" => "videos",
        "lnk" => "shortcut",
        "exe" | "dll" | "com" | "scr" | "msi" => "app",
        _ => "file",
    };
    // v0.7.1: system chain first; blank or generic-placeholder
    // results fall through to the built-in icon for the type.
    if icon_force_fallback() {
        if is_drive_root(path) {
            return unsafe { glyph_icon("drive", px) };
        }
        if std::path::Path::new(path).is_dir() {
            return unsafe { glyph_icon("folder", px) };
        }
        return unsafe { glyph_icon(kind, px) };
    }
    if is_drive_root(path) {
        let ic = drive_resource(path, px);
        if ic != 0 {
            return ic;
        }
        let ic = file_shget_icon(path, px, false);
        if ic != 0 {
            return ic;
        }
        let ic = unsafe { stock(SIID_DRIVEFIXED as u32, px) };
        if ic != 0 {
            return ic;
        }
        return unsafe { glyph_icon("drive", px) };
    }
    if matches!(ext.as_str(), "exe" | "dll" | "ico" | "cpl" | "scr" | "ocx") {
        let ic = resource_uncached(path, 0, px);
        if ic != 0 {
            return ic;
        }
    }
    let ic = file_shget_icon(path, px, false);
    if ic != 0 {
        return ic;
    }
    if std::path::Path::new(path).is_dir() {
        let ic = unsafe { dll(&sys32("imageres.dll"), -3, px) };
        if ic != 0 {
            return ic;
        }
    }
    let ic = file_shget_icon(path, px, true);
    if ic != 0 {
        return ic;
    }
    if std::path::Path::new(path).is_dir() {
        let ic = unsafe { dll(&sys32("shell32.dll"), 3, px) };
        if ic != 0 {
            return ic;
        }
        return unsafe { glyph_icon("folder", px) };
    }
    unsafe { glyph_icon(kind, px) }
}

/// The shell's icon for a real path (file, folder, drive root, exe, shell parsing name).
pub unsafe fn file(path: &str, px: i32) -> isize {
    cached(format!("file:{}:{px}", path.to_lowercase()), || file_uncached(path, px))
}

/// System32\Taskmgr.exe is our own MICPE-TaskMgr behind PECMD's hard link (same size as the
/// sibling component), or missing: its icon would be our generic exe icon, not Task Manager's.
/// Hosted, the link points at the single host exe, so compare against the current exe instead.
fn taskmgr_native() -> Option<String> {
    let native = sys32("Taskmgr.exe");
    let native_len = std::fs::metadata(&native).ok()?.len();
    let ours = if crate::host::hosted() { std::env::current_exe().unwrap_or_default() } else { crate::sibling("MICPE-TaskMgr.exe") };
    let ours_len = std::fs::metadata(ours).map(|m| m.len()).unwrap_or(0);
    (native_len != ours_len).then_some(native)
}

/// Fluent mask + tint for a `known`/`glyph_icon` name, when the 58-icon
/// mask set has an equivalent (MIT artwork, provenance in
/// `third_party/fluentui-system-icons/PROVENANCE.json`). `known` returns
/// a bare HICON with no theme context, so tints are neutral: folder
/// shapes in folder yellow, shortcuts in accent blue (the mask shares
/// the file shape; colour is the distinction, no arrow overlay), the
/// rest in a mid grey readable on light and dark surfaces alike. Names
/// with no mask equivalent (`network`, `language`, `regedit`) return
/// None and keep the system-resource / self-drawn chain below.
fn fluent_known(name: &str) -> Option<(u16, u32)> {
    use crate::fluent_index::*;
    let grey = crate::style::rgb(0x5A, 0x5A, 0x5A);
    let folder_yellow = crate::style::rgb(0xE8, 0xA3, 0x3D);
    let accent_blue = crate::style::rgb(0, 0x67, 0xC0);
    Some(match name {
        "folder" | "explorer" => (ICON_FOLDER, folder_yellow),
        "home" => (ICON_HOME, grey),
        "desktop" => (ICON_DESKTOP, grey),
        "downloads" => (ICON_DOWNLOADS, grey),
        "documents" => (ICON_DOCUMENTS, grey),
        "pictures" => (ICON_PICTURES, grey),
        "music" => (ICON_MUSIC, grey),
        "videos" => (ICON_VIDEOS, grey),
        "taskbar" => (ICON_VIEW, grey), // no taskbar glyph in set: content view is closest
        "thispc" => (ICON_THISPC, grey),
        "display" => (ICON_DISPLAY, grey),
        "recycle" => (ICON_RECYCLE, grey),
        "recycle_full" => (ICON_RECYCLE_FULL, grey),
        "settings" => (ICON_SETTINGS, grey),
        "taskmgr" => (ICON_TASKMGR, grey),
        "drive" => (ICON_DRIVE, grey),
        "cmd" => (ICON_OPEN_CMD, grey),
        "photo" | "personalization" | "theme" => (ICON_PHOTO, grey),
        "wallpaper" => (ICON_PICTURES, grey),
        "sound" => (ICON_SOUND, grey),
        "bluetooth" => (ICON_BLUETOOTH, grey),
        "about" => (ICON_INFO, grey),
        "accent" => (ICON_STAR, accent_blue), // no palette glyph in set: star in accent blue
        "accent_custom" => (ICON_RENAME, grey), // pencil = pick a custom colour
        "app" => (ICON_APP, grey),
        "file" => (ICON_FILE, grey),
        "shortcut" => (ICON_SHORTCUT, accent_blue),
        "text" => (ICON_TEXT, grey),
        "image" => (ICON_IMAGE, grey),
        "archive" => (ICON_ARCHIVE, grey),
        _ => return None,
    })
}

/// A named Windows icon for our own components and settings categories, aligned with the originals.
/// Own-component icons come from imageres/shell32 resources, never from explorer.exe/taskmgr.exe:
/// in PE those names are PECMD links to our own exes and would yield generic icons.
/// Built-in Fluent masks come first (pixel-checked at build time inside
/// `fluent::icon`); a name without a mask, or a mask that fails the
/// pixel check, falls through to the system chain and finally to the
/// self-drawn glyph, so no surface ever ends up blank.
pub unsafe fn known(name: &str, px: i32) -> isize {
    if let Some((id, color)) = fluent_known(name) {
        let ic = crate::fluent::icon(id, true, px, color);
        if ic != 0 {
            return ic;
        }
    }
    unsafe {
        let imageres = sys32("imageres.dll");
        let shell32 = sys32("shell32.dll");
        let ic = match name {
            "explorer" => first(dll(&imageres, -3, px), first(dll(&shell32, 3, px), stock(SIID_FOLDER as u32, px))),
            "thispc" => first(shget_icon("shell:MyComputerFolder", px, false), first(dll(&imageres, -109, px), first(dll(&shell32, 15, px), stock(SIID_DESKTOPPC as u32, px)))),
            "settings" => first(dll(&imageres, -27, px), first(dll(&sys32("control.exe"), 0, px), stock(SIID_SETTINGS as u32, px))),
            "taskmgr" => match taskmgr_native() {
                Some(native) => first(dll(&native, 0, px), stock(SIID_APPLICATION as u32, px)),
                None => 0, // no unpolluted native source: the caller draws its glyph fallback
            },
            "cmd" => first(dll(&sys32("cmd.exe"), 0, px), file(&sys32("cmd.exe"), px)),
            "regedit" => first(dll(&win_dir("regedit.exe"), 0, px), file(&win_dir("regedit.exe"), px)),
            "photo" => first(dll(&imageres, -70, px), dll(&imageres, -113, px)),
            "recycle" => first(dll(&imageres, -55, px), first(dll(&shell32, 31, px), stock(SIID_RECYCLER as u32, px))),
            "recycle_full" => first(dll(&imageres, -54, px), first(dll(&shell32, 32, px), stock(SIID_RECYCLERFULL as u32, px))),
            "folder" | "home" => first(dll(&imageres, -3, px), first(dll(&shell32, 3, px), stock(SIID_FOLDER as u32, px))),
            "desktop" => first(dll(&imageres, -183, px), shell_folder("Desktop", px)),
            "downloads" => first(dll(&imageres, -184, px), shell_folder("Downloads", px)),
            "documents" => first(dll(&imageres, -112, px), shell_folder("Personal", px)),
            "pictures" => first(dll(&imageres, -113, px), shell_folder("My Pictures", px)),
            "music" => first(dll(&imageres, -108, px), shell_folder("My Music", px)),
            "videos" => first(dll(&imageres, -189, px), shell_folder("My Video", px)),
            "drive" => first(dll(&shell32, 8, px), stock(SIID_DRIVEFIXED as u32, px)),
            "display" => first(dll(&shell32, 15, px), first(dll(&imageres, -109, px), stock(SIID_DESKTOPPC as u32, px))),
            "sound" => first(dll(&sys32("mmres.dll"), -3010, px), first(dll(&shell32, 40, px), stock(SIID_AUDIOFILES as u32, px))),
            "network" => first(dll(&imageres, -25, px), first(dll(&shell32, 17, px), stock(SIID_NETWORKCONNECT as u32, px))),
            "bluetooth" => first(dll(&sys32("fsquirt.exe"), 0, px), first(dll(&shell32, 13, px), stock(SIID_INTERNET as u32, px))),
            "personalization" => first(dll(&imageres, -113, px), dll(&imageres, -70, px)),
            "taskbar" => first(dll(&imageres, -183, px), first(dll(&shell32, 3, px), stock(SIID_SETTINGS as u32, px))),
            "about" => first(stock(SIID_INFO as u32, px), dll(&shell32, 23, px)),
            "language" => first(dll(&shell32, 13, px), stock(SIID_WORLD as u32, px)),
            // the personalization rows: distinct Windows resources, 0 (glyph fallback) rather than
            // one shared generic document icon when the resources are missing
            "theme" => first(dll(&imageres, -183, px), dll(&shell32, 15, px)),
            "accent" => dll(&imageres, -115, px),
            "accent_custom" => 0, // no distinct Windows resource: the row's edit glyph is the visible fallback
            "wallpaper" => first(dll(&imageres, -113, px), dll(&imageres, -70, px)),
            "app" => first(dll(&shell32, 2, px), stock(SIID_APPLICATION as u32, px)),
            _ => 0,
        };
        // Extreme-slim PE: imageres/shell32 resources and stock icons may all be missing or blank.
        // Core icons must still be visible, so the last resort is our own drawn glyph icon.
        if ic != 0 { ic } else { glyph_icon(name, px) }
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

/// A self-drawn icon for `name`, built with plain GDI shapes: the last resort when a slim PE has
/// no usable imageres/shell32 resources and no stock icons. Nothing is bundled; the shapes are
/// simple enough to stay recognisable at 16-48 px.
pub unsafe fn glyph_icon(name: &str, px: i32) -> isize {
    // Fluent mask first (already pixel-checked); the GDI shapes below
    // stay as the last resort for names without a mask equivalent.
    if let Some((id, color)) = fluent_known(name) {
        let ic = crate::fluent::icon(id, true, px, color);
        if ic != 0 {
            return ic;
        }
    }
    cached(format!("glyph:{name}:{px}"), || glyph_uncached(name, px))
}

fn glyph_uncached(name: &str, px: i32) -> isize {
    let px = px.clamp(12, 64);
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return 0;
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = px;
        bmi.bmiHeader.biHeight = -px;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(dc);
            return 0;
        }
        let old = SelectObject(dc, bmp as _);
        draw_glyph(dc, name, px);
        // GDI writes RGB with a zero alpha byte: make drawn pixels opaque, keep the rest clear.
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (px * px) as usize);
        for p in pixels.iter_mut() {
            if *p & 0x00FF_FFFF != 0 {
                *p |= 0xFF00_0000;
            }
        }
        SelectObject(dc, old);
        // 1bpp mask, all zero (opaque): the colour bitmap's alpha carries the shape.
        let mask_bits = vec![0u8; (((px + 15) / 16 * 2) * px) as usize];
        let mask = windows_sys::Win32::Graphics::Gdi::CreateBitmap(px, px, 1, 1, mask_bits.as_ptr() as *const c_void);
        let mut ii = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: bmp };
        let icon = CreateIconIndirect(&mut ii);
        DeleteObject(bmp as _);
        if !mask.is_null() {
            DeleteObject(mask as _);
        }
        DeleteDC(dc);
        accept(icon as isize, px)
    }
}

fn draw_glyph(dc: windows_sys::Win32::Graphics::Gdi::HDC, name: &str, px: i32) {
    use windows_sys::Win32::Foundation::POINT;
    let u = |v: i32| v * px / 32;
    let rgb = |r: u32, g: u32, b: u32| r | g << 8 | b << 16;
    let brush = |c: u32| unsafe { CreateSolidBrush(c) };
    let pen = |c: u32| unsafe { CreatePen(PS_SOLID, (px / 16).max(1), c) };
    let rect = |l: i32, t: i32, r: i32, b: i32, fill: u32, line: u32| unsafe {
        let (br, pn) = (brush(fill), pen(line));
        let (ob, op) = (SelectObject(dc, br as _), SelectObject(dc, pn as _));
        Rectangle(dc, u(l), u(t), u(r), u(b));
        SelectObject(dc, ob);
        SelectObject(dc, op);
        DeleteObject(br as _);
        DeleteObject(pn as _);
    };
    let ellipse = |l: i32, t: i32, r: i32, b: i32, fill: u32, line: u32| unsafe {
        let (br, pn) = (brush(fill), pen(line));
        let (ob, op) = (SelectObject(dc, br as _), SelectObject(dc, pn as _));
        Ellipse(dc, u(l), u(t), u(r), u(b));
        SelectObject(dc, ob);
        SelectObject(dc, op);
        DeleteObject(br as _);
        DeleteObject(pn as _);
    };
    let poly = |pts: &[(i32, i32)], fill: u32, line: u32| unsafe {
        let (br, pn) = (brush(fill), pen(line));
        let (ob, op) = (SelectObject(dc, br as _), SelectObject(dc, pn as _));
        let pts: Vec<POINT> = pts.iter().map(|&(x, y)| POINT { x: u(x), y: u(y) }).collect();
        Polygon(dc, pts.as_ptr(), pts.len() as i32);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        DeleteObject(br as _);
        DeleteObject(pn as _);
    };
    let lines = |pts: &[(i32, i32)], color: u32| unsafe {
        let pn = pen(color);
        let op = SelectObject(dc, pn as _);
        if let Some(&(x, y)) = pts.first() {
            MoveToEx(dc, u(x), u(y), std::ptr::null_mut());
            for &(x, y) in &pts[1..] {
                LineTo(dc, u(x), u(y));
            }
        }
        SelectObject(dc, op);
        DeleteObject(pn as _);
    };
    let (yellow, amber) = (rgb(255, 202, 40), rgb(214, 154, 0));
    let (blue, deep) = (rgb(0, 120, 215), rgb(0, 84, 160));
    let (grey, dark) = (rgb(160, 166, 175), rgb(90, 96, 106));
    let white = rgb(245, 245, 245);
    match name {
        "folder" | "explorer" | "home" | "desktop" | "downloads" | "documents" | "music" | "videos" | "taskbar" => {
            rect(4, 8, 15, 13, yellow, amber);
            rect(3, 12, 29, 27, yellow, amber);
        }
        "thispc" | "display" => {
            rect(5, 6, 27, 22, blue, deep);
            rect(8, 9, 24, 19, rgb(120, 190, 240), deep);
            rect(14, 22, 18, 26, dark, dark);
            rect(9, 26, 23, 28, dark, dark);
        }
        "recycle" | "recycle_full" => {
            rect(6, 8, 26, 11, dark, dark);
            poly(&[(8, 12), (24, 12), (22, 27), (10, 27)], grey, dark);
            if name == "recycle_full" {
                ellipse(12, 3, 17, 8, rgb(120, 190, 240), deep);
                ellipse(18, 4, 23, 9, yellow, amber);
            }
        }
        "settings" => {
            rect(14, 4, 18, 28, grey, dark);
            rect(4, 14, 28, 18, grey, dark);
            ellipse(8, 8, 24, 24, grey, dark);
            ellipse(13, 13, 19, 19, white, dark);
        }
        "taskmgr" => {
            rect(4, 6, 28, 26, white, deep);
            lines(&[(7, 18), (12, 18), (15, 11), (19, 22), (22, 18), (26, 18)], blue);
        }
        "drive" => {
            rect(5, 11, 27, 23, grey, dark);
            ellipse(22, 16, 25, 19, rgb(48, 209, 88), dark);
        }
        "cmd" => {
            rect(4, 6, 28, 26, rgb(32, 32, 32), dark);
            lines(&[(8, 12), (14, 16), (8, 20)], white);
            lines(&[(16, 21), (23, 21)], white);
        }
        "photo" | "pictures" | "personalization" | "wallpaper" | "theme" => {
            rect(4, 6, 28, 26, rgb(170, 215, 250), deep);
            ellipse(19, 9, 25, 15, yellow, amber);
            poly(&[(5, 25), (14, 15), (20, 21), (24, 17), (27, 25)], rgb(70, 170, 90), rgb(40, 120, 60));
        }
        "sound" => {
            poly(&[(6, 13), (12, 13), (19, 8), (19, 24), (12, 19), (6, 19)], blue, deep);
            lines(&[(22, 12), (25, 16), (22, 20)], blue);
        }
        "network" | "language" | "about" => {
            ellipse(5, 5, 27, 27, rgb(170, 215, 250), deep);
            lines(&[(5, 16), (27, 16)], deep);
            lines(&[(16, 5), (16, 27)], deep);
        }
        "bluetooth" => {
            lines(&[(16, 5), (16, 27), (23, 20), (9, 12), (23, 12), (16, 19)], blue);
        }
        "accent" | "accent_custom" => {
            ellipse(7, 7, 25, 25, blue, deep);
            ellipse(13, 13, 19, 19, white, deep);
        }
        _ => {
            rect(8, 4, 24, 28, white, grey);
            lines(&[(17, 4), (24, 11)], grey);
            lines(&[(11, 15), (21, 15)], grey);
            lines(&[(11, 20), (21, 20)], grey);
        }
    }
}

/// Draws the named Windows icon (see `known`) into the square at (x, y) of side `px`. False when there is none.
pub unsafe fn draw_named(dc: isize, name: &str, x: i32, y: i32, px: i32) -> bool {
    unsafe { draw(dc, known(name, px), x, y, px) }
}

/// Stand-in for a Fluent/MDL2 private-use glyph, for images without the icon font
/// (a slim PE has no SegoeIcons.ttf / segmdl2.ttf, so every \u{E...} glyph would render as
/// nothing). Draws the built-in Fluent mask for the code point when the
/// mask set has one (`fluent::cp_icon`), else a recognisable self-drawn
/// GDI shape, in `color` (COLORREF), inside the square at (x, y) of
/// side `px`. Unknown code points get a visible framed dot rather than
/// blank space.
pub unsafe fn draw_fluent_fallback(dc: isize, cp: u32, x: i32, y: i32, px: i32, color: u32) {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{Arc, GetStockObject, NULL_BRUSH};
    if dc == 0 || px <= 0 {
        return;
    }
    // Real Fluent mask first (regular variant, caller's colour); the
    // self-drawn shapes below remain for codepoints with no mask
    // equivalent and for any mask draw failure.
    if let Some(id) = crate::fluent::cp_icon(cp) {
        if crate::fluent::draw(dc, id, false, x, y, px, color) {
            return;
        }
    }
    let dc = dc as windows_sys::Win32::Graphics::Gdi::HDC;
    let u = |v: i32| x + v * px / 32;
    let v = |w: i32| y + w * px / 32;
    let wdt = (px / 9).clamp(1, 3);
    unsafe {
        let pen = CreatePen(PS_SOLID, wdt, color);
        let brush = CreateSolidBrush(color);
        let op = SelectObject(dc, pen as _);
        let ob = SelectObject(dc, GetStockObject(NULL_BRUSH));
        let lines = |pts: &[(i32, i32)]| {
            if let Some(&(a, b)) = pts.first() {
                MoveToEx(dc, u(a), v(b), std::ptr::null_mut());
                for &(a, b) in &pts[1..] {
                    LineTo(dc, u(a), v(b));
                }
            }
        };
        let poly = |pts: &[(i32, i32)], filled: bool| {
            if filled {
                SelectObject(dc, brush as _);
            }
            let pts: Vec<POINT> = pts.iter().map(|&(a, b)| POINT { x: u(a), y: v(b) }).collect();
            Polygon(dc, pts.as_ptr(), pts.len() as i32);
            if filled {
                SelectObject(dc, GetStockObject(NULL_BRUSH));
            }
        };
        let rect = |l: i32, t: i32, r: i32, b: i32, filled: bool| {
            if filled {
                SelectObject(dc, brush as _);
            }
            Rectangle(dc, u(l), v(t), u(r), v(b));
            if filled {
                SelectObject(dc, GetStockObject(NULL_BRUSH));
            }
        };
        let ellipse = |l: i32, t: i32, r: i32, b: i32, filled: bool| {
            if filled {
                SelectObject(dc, brush as _);
            }
            Ellipse(dc, u(l), v(t), u(r), v(b));
            if filled {
                SelectObject(dc, GetStockObject(NULL_BRUSH));
            }
        };
        let arc = |l: i32, t: i32, r: i32, b: i32, sx: i32, sy: i32, ex: i32, ey: i32| {
            Arc(dc, u(l), v(t), u(r), v(b), u(sx), v(sy), u(ex), v(ey));
        };
        let speaker = |waves: bool| {
            poly(&[(6, 13), (11, 13), (19, 8), (19, 24), (11, 19), (6, 19)], true);
            if waves {
                arc(16, 9, 27, 23, 25, 11, 25, 21);
                arc(19, 12, 25, 20, 24, 13, 24, 19);
            } else {
                lines(&[(22, 12), (27, 20)]);
                lines(&[(27, 12), (22, 20)]);
            }
        };
        let magnifier = |plus: bool, minus: bool| {
            ellipse(6, 6, 23, 23, false);
            lines(&[(20, 20), (27, 27)]);
            if plus || minus {
                lines(&[(10, 14), (19, 14)]);
            }
            if plus {
                lines(&[(14, 10), (14, 19)]);
            }
        };
        match cp {
            0xE700 => {
                lines(&[(6, 10), (26, 10)]);
                lines(&[(6, 16), (26, 16)]);
                lines(&[(6, 22), (26, 22)]);
            }
            0xE701 => {
                arc(3, 10, 29, 34, 29, 22, 3, 22);
                arc(7, 14, 25, 30, 25, 22, 7, 22);
                arc(11, 18, 21, 26, 21, 22, 11, 22);
                ellipse(14, 22, 18, 26, true);
            }
            0xE702 => lines(&[(16, 5), (16, 27), (24, 20), (9, 12), (24, 12), (16, 19)]),
            0xE706 => {
                ellipse(11, 11, 21, 21, false);
                for (a, b, c, d) in [(16, 4, 16, 8), (16, 24, 16, 28), (4, 16, 8, 16), (24, 16, 28, 16), (7, 7, 10, 10), (22, 22, 25, 25), (25, 7, 22, 10), (10, 22, 7, 25)] {
                    lines(&[(a, b), (c, d)]);
                }
            }
            0xE70D => lines(&[(8, 12), (16, 21), (24, 12)]),
            0xE70E => lines(&[(8, 20), (16, 11), (24, 20)]),
            0xE70F => {
                poly(&[(21, 5), (26, 10), (13, 23), (8, 24), (9, 19)], false);
                lines(&[(9, 24), (13, 20)]);
            }
            0xE710 => {
                lines(&[(16, 7), (16, 25)]);
                lines(&[(7, 16), (25, 16)]);
            }
            0xE711 => {
                lines(&[(9, 9), (23, 23)]);
                lines(&[(23, 9), (9, 23)]);
            }
            0xE712 => {
                ellipse(6, 14, 10, 18, true);
                ellipse(14, 14, 18, 18, true);
                ellipse(22, 14, 26, 18, true);
            }
            0xE713 => {
                ellipse(9, 9, 23, 23, false);
                ellipse(13, 13, 19, 19, false);
                for (a, b, c, d) in [(16, 4, 16, 9), (16, 23, 16, 28), (4, 16, 9, 16), (23, 16, 28, 16), (8, 8, 11, 11), (21, 21, 24, 24), (24, 8, 21, 11), (11, 21, 8, 24)] {
                    lines(&[(a, b), (c, d)]);
                }
            }
            0xE71A => {
                rect(5, 9, 21, 25, false);
                rect(11, 5, 27, 21, false);
            }
            0xE71F => magnifier(false, true),
            0xE721 => magnifier(false, false),
            0xE72E => {
                arc(10, 5, 22, 19, 22, 14, 10, 14);
                rect(8, 14, 24, 27, false);
                ellipse(14, 18, 18, 22, true);
            }
            0xE73E => lines(&[(6, 17), (13, 24), (26, 8)]),
            0xE740 => {
                lines(&[(12, 6), (6, 6), (6, 12)]);
                lines(&[(20, 6), (26, 6), (26, 12)]);
                lines(&[(6, 20), (6, 26), (12, 26)]);
                lines(&[(26, 20), (26, 26), (20, 26)]);
            }
            0xE74D => {
                lines(&[(7, 10), (25, 10)]);
                lines(&[(13, 10), (13, 6), (19, 6), (19, 10)]);
                poly(&[(9, 12), (23, 12), (22, 27), (10, 27)], false);
                lines(&[(14, 15), (14, 24)]);
                lines(&[(18, 15), (18, 24)]);
            }
            0xE74F => speaker(false),
            0xE767 => speaker(true),
            0xE768 => poly(&[(11, 8), (24, 16), (11, 24)], true),
            0xE771 => {
                ellipse(6, 6, 26, 26, false);
                ellipse(12, 12, 20, 20, true);
            }
            0xE774 => {
                ellipse(5, 5, 27, 27, false);
                lines(&[(5, 16), (27, 16)]);
                ellipse(12, 5, 20, 27, false);
            }
            0xE776 => {
                ellipse(4, 4, 28, 28, false);
                ellipse(14, 8, 18, 12, true);
                lines(&[(10, 15), (22, 15)]);
                lines(&[(16, 15), (16, 21)]);
                lines(&[(16, 21), (12, 26)]);
                lines(&[(16, 21), (20, 26)]);
            }
            0xE77B => {
                ellipse(12, 5, 20, 13, true);
                arc(6, 15, 26, 31, 26, 23, 6, 23);
            }
            0xE790 => {
                ellipse(5, 6, 27, 26, false);
                ellipse(10, 10, 13, 13, true);
                ellipse(19, 10, 22, 13, true);
                ellipse(14, 18, 17, 21, true);
            }
            0xE7AD => {
                arc(7, 7, 25, 25, 25, 16, 16, 7);
                lines(&[(22, 5), (25, 11), (19, 11)]);
            }
            0xE7F4 => {
                rect(5, 7, 27, 22, false);
                lines(&[(16, 22), (16, 26)]);
                lines(&[(10, 26), (22, 26)]);
            }
            0xE76B => lines(&[(20, 8), (11, 16), (20, 24)]),
            0xE76C => lines(&[(12, 8), (21, 16), (12, 24)]),
            0xE81C => {
                ellipse(6, 6, 26, 26, false);
                lines(&[(16, 10), (16, 16), (21, 19)]);
            }
            0xE839 => {
                rect(7, 8, 25, 20, false);
                lines(&[(16, 20), (16, 25)]);
                rect(12, 25, 20, 28, true);
            }
            0xE8A3 => magnifier(true, false),
            0xE8B7 => {
                lines(&[(5, 10), (13, 10), (16, 13), (27, 13), (27, 25), (5, 25), (5, 10)]);
            }
            0xE8B9 => {
                rect(5, 7, 27, 25, false);
                ellipse(19, 10, 23, 14, true);
                lines(&[(6, 24), (13, 15), (19, 20), (23, 16), (26, 24)]);
            }
            0xE945 | 0xE946 => {
                ellipse(6, 6, 26, 26, false);
                ellipse(14, 10, 18, 14, true);
                lines(&[(16, 17), (16, 23)]);
            }
            0xE9A6 => {
                rect(6, 6, 26, 26, false);
                lines(&[(10, 10), (15, 15)]);
                lines(&[(22, 10), (17, 15)]);
                lines(&[(10, 22), (15, 17)]);
                lines(&[(22, 22), (17, 17)]);
            }
            0xE9D2 => {
                lines(&[(7, 6), (7, 25), (26, 25)]);
                lines(&[(9, 21), (14, 14), (18, 18), (24, 9)]);
            }
            0xE9D9 => {
                arc(6, 8, 26, 28, 26, 18, 6, 18);
                lines(&[(16, 18), (21, 11)]);
                ellipse(14, 16, 18, 20, true);
            }
            0xE9F5 => {
                for yy in [9, 16, 23] {
                    ellipse(6, yy - 2, 10, yy + 2, true);
                    lines(&[(13, yy), (26, yy)]);
                }
            }
            0xEA37 => {
                rect(6, 6, 15, 15, false);
                rect(17, 6, 26, 15, false);
                rect(6, 17, 15, 26, false);
                rect(17, 17, 26, 26, false);
            }
            0xEC4A => poly(&[(16, 4), (25, 7), (25, 16), (16, 27), (7, 16), (7, 7)], false),
            _ => {
                rect(7, 7, 25, 25, false);
                ellipse(13, 13, 19, 19, true);
            }
        }
        SelectObject(dc, op);
        SelectObject(dc, ob);
        DeleteObject(pen as _);
        DeleteObject(brush as _);
    }
}

/// Draws `icon` (from stock/file/dll/known) into the square at (x, y) of side `px`. False when there is none.
pub unsafe fn draw(dc: isize, icon: isize, x: i32, y: i32, px: i32) -> bool {
    if icon == 0 {
        return false;
    }
    unsafe { DrawIconEx(dc as _, x, y, icon as _, px, px, 0, std::ptr::null_mut(), DI_NORMAL) != 0 }
}
