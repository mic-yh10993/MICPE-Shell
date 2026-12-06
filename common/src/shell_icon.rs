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
    if is_drive_root(path) {
        let ic = drive_resource(path, px);
        if ic != 0 {
            return ic;
        }
        let ic = shget_icon(path, px, false);
        if ic != 0 {
            return ic;
        }
        let ic = unsafe { stock(SIID_DRIVEFIXED as u32, px) };
        if ic != 0 {
            return ic;
        }
        return unsafe { glyph_icon("drive", px) };
    }
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if matches!(ext.as_str(), "exe" | "dll" | "ico" | "cpl" | "scr" | "ocx") {
        let ic = resource_uncached(path, 0, px);
        if ic != 0 {
            return ic;
        }
    }
    let ic = shget_icon(path, px, false);
    if ic != 0 {
        return ic;
    }
    if std::path::Path::new(path).is_dir() {
        let ic = unsafe { dll(&sys32("imageres.dll"), -3, px) };
        if ic != 0 {
            return ic;
        }
    }
    let ic = shget_icon(path, px, true);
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
    let kind = match ext.as_str() {
        "jpg" | "jpeg" | "png" | "bmp" | "gif" | "tif" | "tiff" | "webp" | "heic" | "avif" => "photo",
        "exe" | "dll" | "com" | "scr" | "msi" => "app",
        _ => "file",
    };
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

/// A named Windows icon for our own components and settings categories, aligned with the originals.
/// Own-component icons come from imageres/shell32 resources, never from explorer.exe/taskmgr.exe:
/// in PE those names are PECMD links to our own exes and would yield generic icons.
pub unsafe fn known(name: &str, px: i32) -> isize {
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

/// Draws `icon` (from stock/file/dll/known) into the square at (x, y) of side `px`. False when there is none.
pub unsafe fn draw(dc: isize, icon: isize, x: i32, y: i32, px: i32) -> bool {
    if icon == 0 {
        return false;
    }
    unsafe { DrawIconEx(dc as _, x, y, icon as _, px, px, 0, std::ptr::null_mut(), DI_NORMAL) != 0 }
}
