// SPDX-License-Identifier: GPL-3.0-or-later
//! Runtime Windows shell icons, taken from the running Windows at draw time (nothing is bundled).
//! v0.7.3 (user directive): the system icon chain is the default everywhere — navigation pane,
//! settings, task manager, explorer windows and file types alike. File-type icons resolve
//! generically through the registry (extension -> ProgID -> DefaultIcon, plus the direct
//! extension and SystemFileAssociations DefaultIcon keys); namespace and known-folder icons
//! resolve through their CLSID DefaultIcon registrations; software icons through the
//! imageres/shell32/stock resource chain. The built-in Fluent masks are the fallback only when
//! the system chain returns nothing usable, and the self-drawn glyph is the last resort.
//! Every candidate is checked for actual pixels: in a PE image the shell icon services can hand
//! back a non-null but blank HICON, which must not count as success, and a generic placeholder
//! (the system document/app artwork) counts as "system could not provide one". Returns an HICON
//! as isize (0 = none); cached icons live for the process, callers must not destroy them (use
//! `copy` when the caller owns the result). `known_with_source` / `file_with_source` report
//! where an icon came from (registry / system / built-in / glyph) for CI evidence; each
//! resolution is also logged once to %TEMP%\micpe-open.log. MICPE_ICON_FORCE_FALLBACK=1 forces
//! the built-in fallback everywhere (CI evidence switch).
//! v0.7.8 (PE field evidence, run 350): the shell icon services block the UI thread for
//! minutes in a slim PE, so resolution now reads icon resources directly out of
//! imageres/shell32 (and exe files) with LoadLibraryExW + RT_GROUP_ICON +
//! CreateIconFromResourceEx, caches process-wide (each key resolves and logs once), keeps
//! SHGetFileInfo only as a last resort behind a worker-thread 2s timeout guard, and offers
//! `request_file_icon` for non-blocking file-view fills plus identity-first `window_icon` /
//! `app_icon` for task buttons. Resolution order: direct resource table -> registry
//! DefaultIcon (extracted through the direct route) -> the file's own exe resource -> stock
//! icons -> SHGetFileInfo (guarded) -> built-in Fluent -> self-drawn glyph.
use crate::wide;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FreeLibrary, HANDLE, HMODULE},
    Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, CreateCompatibleDC, CreateDIBSection, CreatePen,
        CreateSolidBrush, DIB_RGB_COLORS, DeleteDC, DeleteObject, Ellipse, GetObjectW, HBRUSH,
        HPEN, LineTo, MoveToEx, PS_SOLID, Polygon, Rectangle, SelectObject,
    },
    Storage::FileSystem::GetDriveTypeW,
    System::LibraryLoader::{
        EnumResourceNamesW, FindResourceW, LOAD_LIBRARY_AS_DATAFILE,
        LOAD_LIBRARY_AS_IMAGE_RESOURCE, LoadLibraryExW, LoadResource, LockResource, SizeofResource,
    },
    System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    },
    UI::Shell::*,
    UI::WindowsAndMessaging::{
        CopyImage, CreateIconFromResourceEx, CreateIconIndirect, DI_NORMAL, DestroyIcon,
        DrawIconEx, GCLP_HICON, GCLP_HICONSM, GetClassLongPtrW, GetIconInfo,
        GetWindowThreadProcessId, ICON_BIG, ICON_SMALL, ICON_SMALL2, ICONINFO, IDI_APPLICATION,
        IMAGE_ICON, LR_DEFAULTCOLOR, LoadIconW, LookupIconIdFromDirectoryEx, PostMessageW,
        PrivateExtractIconsW, RT_GROUP_ICON, RT_ICON, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
        SendMessageW, WM_GETICON, WM_SETICON,
    },
};

// v0.7.8: process-wide icon caches. The v0.7.x thread_local caches
// re-resolved (and re-logged) the same icon on every thread that
// asked — the PE log showed the settings icon resolved 38 times.
// One process cache means each key resolves once and logs once,
// and the async request API can share results across threads.
// Cached icons live for the process; callers must not destroy them.
fn cache() -> &'static Mutex<HashMap<String, isize>> {
    static CACHE: OnceLock<Mutex<HashMap<String, isize>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sources() -> &'static Mutex<HashMap<String, IconSource>> {
    static SOURCES: OnceLock<Mutex<HashMap<String, IconSource>>> = OnceLock::new();
    SOURCES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn cache_get(key: &str) -> Option<isize> {
    lock(cache()).get(key).copied()
}

/// Where a resolved icon came from, so CI can assert the system route
/// and the built-in fallback route separately.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconSource {
    /// A registry DefaultIcon registration (extension/ProgID/CLSID).
    Registry,
    /// The system chain: SHGetFileInfo, stock icons, system exe/dll
    /// resources, or the file's own icon resource.
    System,
    /// A built-in Fluent mask (or a seeded built-in ICO reached
    /// through the registry).
    Builtin,
    /// The self-drawn GDI glyph (last resort).
    Glyph,
    /// No icon at all.
    None,
}

impl IconSource {
    pub fn name(self) -> &'static str {
        match self {
            IconSource::Registry => "registry",
            IconSource::System => "system",
            IconSource::Builtin => "builtin",
            IconSource::Glyph => "glyph",
            IconSource::None => "none",
        }
    }
}

/// One diagnostic line per icon resolution into %TEMP%\micpe-open.log
/// (the log the core's seed and open chains already write; CI greps
/// it). Best-effort only.
fn icon_log(line: &str) {
    use std::io::Write;
    let path = std::env::temp_dir().join("micpe-open.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

/// `cached` plus source bookkeeping: the first resolution of a key
/// (process-wide, v0.7.8) runs `make`, records where the icon came
/// from, and logs it once.
fn cached_with_source(
    key: String,
    make: impl FnOnce() -> (isize, IconSource, String),
) -> (isize, IconSource) {
    if let Some(v) = cache_get(&key) {
        let src = lock(sources())
            .get(&key)
            .copied()
            .unwrap_or(IconSource::None);
        return (v, src);
    }
    // No lock is held across `make`: building one icon may build
    // another (file -> known -> dll), and a worker thread may be
    // resolving while the UI thread asks for the same key.
    let (v, src, detail) = make();
    let existing = {
        let mut c = lock(cache());
        match c.get(&key) {
            Some(&e) => Some(e),
            None => {
                c.insert(key.clone(), v);
                None
            }
        }
    };
    if let Some(e) = existing {
        // Another thread resolved first and already logged; keep
        // its icon. Ours is leaked rather than destroyed: it may be
        // a shared built-in/fluent handle that must stay alive.
        let src = lock(sources()).get(&key).copied().unwrap_or(src);
        return (e, src);
    }
    lock(sources()).insert(key.clone(), src);
    icon_log(&format!(
        "icon {key} source={} detail={detail} pid={}",
        src.name(),
        std::process::id()
    ));
    (v, src)
}

fn cached(key: String, make: impl FnOnce() -> isize) -> isize {
    // never hold the lock across `make`: building one icon may build another (file -> known -> dll)
    if let Some(v) = cache_get(&key) {
        return v;
    }
    let v = make();
    let mut c = lock(cache());
    *c.entry(key).or_insert(v)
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

// ---------------------------------------------------------------------------
// v0.7.8: direct resource reads (no shell icon services)
// ---------------------------------------------------------------------------
// PE field evidence (run 350): SHGetFileInfo blocks the UI thread
// for minutes in a slim PE and file enumeration stalls while
// extracting icons. The direct route reads the icon group straight
// out of the PE resource directory: LoadLibraryExW as a data file /
// image resource (for imageres.dll / shell32.dll the loader
// redirects to the .mun resource file; when that does not apply,
// the .mun path is read directly), FindResourceW RT_GROUP_ICON,
// LookupIconIdFromDirectoryEx picks the best size,
// CreateIconFromResourceEx builds the HICON. No icon-cache service,
// no volume queries, no shell namespace round-trips. Every result
// still passes the pixel check (`accept`).

/// Resource-name pointer for an integer resource id
/// (MAKEINTRESOURCEW equivalent).
fn resource_name(id: u16) -> windows_sys::core::PCWSTR {
    id as usize as windows_sys::core::PCWSTR
}

/// One RT_GROUP_ICON name: an integer id, or a string name
/// (NUL-terminated UTF-16).
enum GroupName {
    Id(u16),
    Name(Vec<u16>),
}

unsafe extern "system" fn collect_group_name(
    _hmodule: HMODULE,
    _lptype: windows_sys::core::PCWSTR,
    lpname: windows_sys::core::PCWSTR,
    lparam: isize,
) -> windows_sys::core::BOOL {
    let names = unsafe { &mut *(lparam as *mut Vec<GroupName>) };
    let raw = lpname as usize;
    if raw >> 16 == 0 {
        names.push(GroupName::Id(raw as u16));
    } else {
        let mut v = Vec::new();
        let mut p = lpname;
        unsafe {
            while *p != 0 {
                v.push(*p);
                p = p.add(1);
            }
        }
        v.push(0);
        names.push(GroupName::Name(v));
    }
    1 // TRUE: keep enumerating
}

/// The icon group `index` out of an already-loaded data-file
/// module, pixel-checked. A negative index names a resource id
/// (imageres.dll,-109); a non-negative index is the ordinal in
/// resource-directory order, matching PrivateExtractIconsW.
fn direct_resource_from_module(hmodule: HMODULE, index: i32, px: i32) -> isize {
    unsafe {
        let group = if index < 0 {
            GroupName::Id((-(index as i64)) as u16)
        } else {
            let mut names: Vec<GroupName> = Vec::new();
            EnumResourceNamesW(
                hmodule,
                RT_GROUP_ICON,
                Some(collect_group_name),
                &mut names as *mut Vec<GroupName> as isize,
            );
            match names.into_iter().nth(index as usize) {
                Some(g) => g,
                None => return 0,
            }
        };
        let name_ptr = match &group {
            GroupName::Id(id) => resource_name(*id),
            GroupName::Name(v) => v.as_ptr(),
        };
        let hrsrc = FindResourceW(hmodule, name_ptr, RT_GROUP_ICON);
        if hrsrc.is_null() {
            return 0;
        }
        let hglob = LoadResource(hmodule, hrsrc);
        if hglob.is_null() {
            return 0;
        }
        let dir = LockResource(hglob) as *const u8;
        if dir.is_null() {
            return 0;
        }
        let icon_id = LookupIconIdFromDirectoryEx(dir, 1, px, px, LR_DEFAULTCOLOR);
        if icon_id <= 0 {
            return 0;
        }
        let hrsrc = FindResourceW(hmodule, resource_name(icon_id as u16), RT_ICON);
        if hrsrc.is_null() {
            return 0;
        }
        let size = SizeofResource(hmodule, hrsrc);
        let hglob = LoadResource(hmodule, hrsrc);
        if hglob.is_null() || size == 0 {
            return 0;
        }
        let bits = LockResource(hglob) as *const u8;
        if bits.is_null() {
            return 0;
        }
        let mut icon =
            CreateIconFromResourceEx(bits, size, 1, 0x0003_0000, px, px, LR_DEFAULTCOLOR);
        if icon.is_null() {
            icon = CreateIconFromResourceEx(bits, size, 1, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR);
        }
        if icon.is_null() {
            return 0;
        }
        accept(icon as isize, px)
    }
}

/// Candidate files for a direct read: the path itself first (the
/// loader redirects system dlls to their .mun), then the .mun
/// sibling and the Win11 SystemResources location for
/// imageres.dll / shell32.dll.
fn direct_candidates(path: &str) -> Vec<String> {
    let mut out = vec![path.to_string()];
    let lower = path.to_lowercase();
    if lower.ends_with("imageres.dll") || lower.ends_with("shell32.dll") {
        out.push(format!("{path}.mun"));
        if let Some(i) = lower.rfind("\\system32\\") {
            let file = &path[i + "\\system32\\".len()..];
            out.push(format!("{}\\SystemResources\\{file}.mun", &path[..i]));
        }
    }
    out
}

fn direct_resource_uncached(path: &str, index: i32, px: i32) -> isize {
    for cand in direct_candidates(path) {
        if !std::path::Path::new(&cand).is_file() {
            continue;
        }
        unsafe {
            let hmodule = LoadLibraryExW(
                wide(&cand).as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
            );
            if hmodule.is_null() {
                continue;
            }
            let ic = direct_resource_from_module(hmodule, index, px);
            FreeLibrary(hmodule);
            if ic != 0 {
                return ic;
            }
        }
    }
    0
}

/// An icon read directly out of `path`'s resources at `px`,
/// bypassing the shell icon services entirely (see the section
/// comment above). A negative `index` names a resource id
/// (imageres.dll,-109); a non-negative index is the icon-group
/// ordinal. The result is pixel-checked and process-cached; 0
/// when the file carries no usable icon group at that index.
pub unsafe fn direct_resource(path: &str, index: i32, px: i32) -> isize {
    cached(
        format!("direct:{}:{index}:{px}", path.to_lowercase()),
        || direct_resource_uncached(path, index, px),
    )
}

// ---------------------------------------------------------------------------
// v0.7.8: timeout guard for the remaining shell-service calls
// ---------------------------------------------------------------------------
// SHGetFileInfo / SHGetStockIconInfo stay only as last resorts.
// They run on a worker thread and the caller gives up after 2s:
// in a slim PE these calls can block for minutes (run 350), and a
// hung worker must never take the UI thread with it. An icon
// produced after the caller gave up is destroyed by the worker.

thread_local! {
    /// True on a guard worker thread: nested guarded calls run
    /// inline instead of spawning another thread.
    static IN_GUARD: std::cell::Cell<bool> = std::cell::Cell::new(false);
}

fn guarded_icon(make: impl FnOnce() -> isize + Send + 'static) -> isize {
    if IN_GUARD.with(|g| g.get()) {
        return make();
    }
    let (tx, rx) = std::sync::mpsc::channel::<isize>();
    std::thread::spawn(move || {
        IN_GUARD.with(|g| g.set(true));
        let v = make();
        if tx.send(v).is_err() && v != 0 {
            // The caller gave up; this call owns the icon.
            unsafe { DestroyIcon(v as _) };
        }
    });
    rx.recv_timeout(std::time::Duration::from_millis(2000))
        .unwrap_or(0)
}

fn guarded<T: Send + 'static>(make: impl FnOnce() -> T + Send + 'static, fallback: T) -> T {
    if IN_GUARD.with(|g| g.get()) {
        return make();
    }
    let (tx, rx) = std::sync::mpsc::channel::<T>();
    std::thread::spawn(move || {
        IN_GUARD.with(|g| g.set(true));
        let _ = tx.send(make());
    });
    rx.recv_timeout(std::time::Duration::from_millis(2000))
        .unwrap_or(fallback)
}

/// An icon resource out of an exe/dll at exactly `px`. v0.7.8: the
/// direct resource read runs first; PrivateExtractIconsW (a
/// negative index names a resource id, e.g. imageres.dll,-109) and
/// ExtractIconExW remain as fallbacks for files whose resources
/// the direct route cannot read (.ico files, odd group layouts).
fn resource_uncached(path: &str, index: i32, px: i32) -> isize {
    let ic = direct_resource_uncached(path, index, px);
    if ic != 0 {
        return ic;
    }
    unsafe {
        let mut icon = std::ptr::null_mut();
        let n = PrivateExtractIconsW(
            wide(path).as_ptr(),
            index,
            px,
            px,
            &mut icon,
            std::ptr::null_mut(),
            1,
            0,
        );
        if n > 0 && !icon.is_null() {
            return accept(icon as isize, px);
        }
        if index >= 0 {
            let (mut large, mut small) = (std::ptr::null_mut(), std::ptr::null_mut());
            if ExtractIconExW(wide(path).as_ptr(), index, &mut large, &mut small, 1) > 0 {
                let (keep, drop) = if px > 24 {
                    (large, small)
                } else {
                    (small, large)
                };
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
/// v0.7.8: stock icons sit behind the direct resource reads in every chain, and the
/// SHGetStockIconInfo call itself runs behind the 2s timeout guard.
pub unsafe fn stock(id: u32, px: i32) -> isize {
    cached(format!("stock:{id}:{}", px > 24), || {
        guarded_icon(move || unsafe {
            let mut si: SHSTOCKICONINFO = std::mem::zeroed();
            si.cbSize = std::mem::size_of::<SHSTOCKICONINFO>() as u32;
            let flags = SHGSI_ICON
                | if px > 24 {
                    SHGSI_LARGEICON
                } else {
                    SHGSI_SMALLICON
                };
            if SHGetStockIconInfo(id as SHSTOCKICONID, flags, &mut si) >= 0 && !si.hIcon.is_null() {
                accept(si.hIcon as isize, px)
            } else {
                0
            }
        })
    })
}

/// SHGetFileInfo behind the 2s worker-thread guard (v0.7.8): the
/// raw call is `shget_icon_raw`; this wrapper is what every chain
/// uses, so no caller can block on the shell icon services.
fn shget_icon(path: &str, px: i32, use_attrs: bool) -> isize {
    let owned = path.to_string();
    guarded_icon(move || shget_icon_raw(&owned, px, use_attrs))
}

fn shget_icon_raw(path: &str, px: i32, use_attrs: bool) -> isize {
    unsafe {
        let mut fi: SHFILEINFOW = std::mem::zeroed();
        let mut flags = SHGFI_ICON
            | if px > 24 {
                SHGFI_LARGEICON
            } else {
                SHGFI_SMALLICON
            };
        let attr = if use_attrs {
            flags |= SHGFI_USEFILEATTRIBUTES;
            if std::path::Path::new(path).is_dir() {
                0x10
            } else {
                0x80
            }
        } else {
            0
        };
        if SHGetFileInfoW(
            wide(path).as_ptr(),
            attr,
            &mut fi,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        ) == 0
        {
            return 0;
        }
        accept(fi.hIcon as isize, px)
    }
}

/// System image-list indexes of the generic document / generic app
/// icons (v0.7.1: a file icon resolving to one of these counts as
/// "system could not provide one" and falls back to built-in).
fn generic_indexes() -> (i32, i32) {
    static IDX: OnceLock<(i32, i32)> = OnceLock::new();
    // The probes run behind the timeout guard (v0.7.8): a hung
    // SHGetFileInfo must not wedge the OnceLock initialisation
    // (and every later caller) forever.
    *IDX.get_or_init(|| {
        guarded(
            || unsafe {
                let probe = |name: &str| -> i32 {
                    let mut fi: SHFILEINFOW = std::mem::zeroed();
                    let flags = SHGFI_SYSICONINDEX | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES;
                    if SHGetFileInfoW(
                        wide(name).as_ptr(),
                        0x80,
                        &mut fi,
                        std::mem::size_of::<SHFILEINFOW>() as u32,
                        flags,
                    ) == 0
                    {
                        return -1;
                    }
                    fi.iIcon
                };
                (probe("micpe-probe.zzz9"), probe("micpe-probe.exe"))
            },
            (-1, -1),
        )
    })
}

/// shget_icon for file icons: a generic placeholder counts as a miss
/// (destroyed, 0 returned) so the chain reaches the built-in icon.
/// The generic test is the system icon index (exact at any size);
/// blank icons are already rejected by accept(). Runs behind the
/// 2s worker-thread guard (v0.7.8).
fn file_shget_icon(path: &str, px: i32, use_attrs: bool) -> isize {
    let owned = path.to_string();
    guarded_icon(move || file_shget_icon_raw(&owned, px, use_attrs))
}

fn file_shget_icon_raw(path: &str, px: i32, use_attrs: bool) -> isize {
    unsafe {
        let mut fi: SHFILEINFOW = std::mem::zeroed();
        let mut flags = SHGFI_ICON
            | SHGFI_SYSICONINDEX
            | if px > 24 {
                SHGFI_LARGEICON
            } else {
                SHGFI_SMALLICON
            };
        let attr = if use_attrs {
            flags |= SHGFI_USEFILEATTRIBUTES;
            if std::path::Path::new(path).is_dir() {
                0x10
            } else {
                0x80
            }
        } else {
            0
        };
        if SHGetFileInfoW(
            wide(path).as_ptr(),
            attr,
            &mut fi,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        ) == 0
        {
            return 0;
        }
        let ic = accept(fi.hIcon as isize, px);
        if ic == 0 {
            return 0;
        }
        let (doc_idx, app_idx) = generic_indexes();
        if (doc_idx >= 0 && fi.iIcon == doc_idx) || (app_idx >= 0 && fi.iIcon == app_idx) {
            DestroyIcon(ic as _);
            return 0;
        }
        ic
    }
}

// ---------------------------------------------------------------------------
// v0.7.8: generic-placeholder signature, app/window identity icons
// ---------------------------------------------------------------------------
// A generic placeholder (the system document/app artwork) counts as
// "the system could not provide one" wherever identity matters: an
// exe with no icon resource of its own, a window reporting the
// default class icon. The test renders the candidate at 16px over
// magenta and compares against the shell32 generic artwork read
// directly (shell32 0 = generic document, shell32 2 = generic
// app), with the same tolerance the C++ taskbar uses.

/// 16x16 pixel signature over magenta; None when the icon draws
/// nothing (or cannot be rendered).
fn icon_signature16(icon: isize) -> Option<[u32; 256]> {
    if icon == 0 {
        return None;
    }
    unsafe {
        let px = 16;
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize =
            std::mem::size_of::<windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = px;
        bmi.bmiHeader.biHeight = -px;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            if !bmp.is_null() {
                DeleteObject(bmp as _);
            }
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bmp as _);
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (px * px) as usize);
        pixels.fill(0xFFFF_00FF);
        DrawIconEx(
            dc,
            0,
            0,
            icon as _,
            px,
            px,
            0,
            std::ptr::null_mut(),
            DI_NORMAL,
        );
        let mut sig = [0xFFFF_00FFu32; 256];
        sig.copy_from_slice(pixels);
        let changed = pixels.iter().filter(|&&p| p != 0xFFFF_00FF).count();
        SelectObject(dc, old);
        DeleteObject(bmp as _);
        DeleteDC(dc);
        if changed >= 3 { Some(sig) } else { None }
    }
}

fn signature_match(a: &[u32; 256], b: &[u32; 256]) -> bool {
    // over the pixels where either icon draws, >=85% must agree
    // within a per-channel tolerance (recognises the same artwork
    // across icon sizes, where exact hashes do not survive)
    let (mut union_px, mut agree) = (0usize, 0usize);
    for i in 0..256 {
        if a[i] == 0xFFFF_00FF && b[i] == 0xFFFF_00FF {
            continue;
        }
        union_px += 1;
        let dr = ((a[i] >> 16) & 0xFF) as i32 - ((b[i] >> 16) & 0xFF) as i32;
        let dg = ((a[i] >> 8) & 0xFF) as i32 - ((b[i] >> 8) & 0xFF) as i32;
        let db = (a[i] & 0xFF) as i32 - (b[i] & 0xFF) as i32;
        if dr.abs() <= 24 && dg.abs() <= 24 && db.abs() <= 24 {
            agree += 1;
        }
    }
    union_px > 20 && agree * 100 >= union_px * 85
}

fn generic_signatures() -> (Option<[u32; 256]>, Option<[u32; 256]>) {
    static SIGS: OnceLock<(Option<[u32; 256]>, Option<[u32; 256]>)> = OnceLock::new();
    *SIGS.get_or_init(|| {
        let doc = unsafe { direct_resource(&sys32("shell32.dll"), 0, 32) };
        let app = unsafe { direct_resource(&sys32("shell32.dll"), 2, 32) };
        (icon_signature16(doc), icon_signature16(app))
    })
}

/// True when `icon` draws nothing or is the system's generic
/// document/app placeholder artwork. When the generic artwork
/// itself cannot be read, any drawing icon counts as real.
fn is_generic_icon(icon: isize) -> bool {
    let Some(sig) = icon_signature16(icon) else {
        return true;
    };
    let (doc, app) = generic_signatures();
    doc.is_some_and(|d| signature_match(&sig, &d)) || app.is_some_and(|a| signature_match(&sig, &a))
}

/// An executable's own icon at `px`, read directly from its
/// resources (PrivateExtractIconsW / ExtractIconExW only when the
/// direct read fails). A generic placeholder result counts as "no
/// icon of its own" and returns 0, so callers reach their built-in
/// fallback instead of showing the placeholder. Process-cached
/// (key: path + px, negative results included); the returned icon
/// is process-owned, do not destroy it (use `copy` for an owned
/// copy).
pub unsafe fn app_icon(path: &str, px: i32) -> isize {
    cached_with_source(format!("app:{}:{px}", path.to_lowercase()), || {
        let ic = resource_uncached(path, 0, px);
        if ic != 0 && !is_generic_icon(ic) {
            return (ic, IconSource::System, "exe resource direct".into());
        }
        if ic != 0 {
            unsafe { DestroyIcon(ic as _) };
        }
        (0, IconSource::None, "no usable exe icon".into())
    })
    .0
}

/// The exe path of the process owning `hwnd`, when it can be read.
fn window_exe_path(hwnd: isize) -> Option<String> {
    unsafe {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd as _, &mut pid);
        if pid == 0 {
            return None;
        }
        let proc: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(proc);
        if ok == 0 || len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// An owned, pixel-checked copy of a window/class icon at `px`.
/// The shared default app icon (IDI_APPLICATION) and generic
/// placeholder artwork count as "no icon", so the chain can fall
/// through to the owning exe's resource. 0 when unusable.
fn checked_window_copy(src: isize, px: i32) -> isize {
    if src == 0 {
        return 0;
    }
    unsafe {
        if src == LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) as isize {
            return 0;
        }
        let c = copy(src, px);
        if c != 0 && is_generic_icon(c) {
            DestroyIcon(c as _);
            return 0;
        }
        c
    }
}

/// A window's identity icon at `px` for task buttons: WM_GETICON
/// (SendMessageTimeoutW, SMTO_ABORTIFHUNG, 200ms) -> class icons
/// (GetClassLongPtrW GCLP_HICON / GCLP_HICONSM) -> the owning
/// exe's resource (`app_icon`). Every stage is pixel-checked and
/// generic placeholders are rejected, so a good icon is never
/// replaced by the placeholder artwork. Successful results are
/// process-cached by hwnd + px (failures are not cached: a window
/// may set its icon after creation); the returned icon is
/// process-owned, do not destroy it. 0 when no stage yields a
/// usable icon (the caller applies its built-in fallback).
pub unsafe fn window_icon(hwnd: isize, px: i32) -> isize {
    if hwnd == 0 {
        return 0;
    }
    let key = format!("window:{hwnd}:{px}");
    if let Some(v) = cache_get(&key) {
        return v;
    }
    unsafe {
        let order: [usize; 3] = if px > 24 {
            [ICON_BIG as usize, ICON_SMALL2 as usize, ICON_SMALL as usize]
        } else {
            [ICON_SMALL as usize, ICON_SMALL2 as usize, ICON_BIG as usize]
        };
        for kind in order {
            let mut result: usize = 0;
            SendMessageTimeoutW(
                hwnd as _,
                WM_GETICON,
                kind,
                0,
                SMTO_ABORTIFHUNG,
                200,
                &mut result,
            );
            let ic = checked_window_copy(result as isize, px);
            if ic != 0 {
                lock(cache()).insert(key, ic);
                return ic;
            }
        }
        let class_order = if px > 24 {
            [GCLP_HICON, GCLP_HICONSM]
        } else {
            [GCLP_HICONSM, GCLP_HICON]
        };
        for idx in class_order {
            let ic = checked_window_copy(GetClassLongPtrW(hwnd as _, idx) as isize, px);
            if ic != 0 {
                lock(cache()).insert(key, ic);
                return ic;
            }
        }
        if let Some(exe) = window_exe_path(hwnd) {
            let ic = app_icon(&exe, px);
            if ic != 0 {
                lock(cache()).insert(key, ic);
                return ic;
            }
        }
        0
    }
}

/// CI evidence switch: force every icon to the built-in fallback
/// (MICPE_ICON_FORCE_FALLBACK=1). v0.7.1 applied it to file icons;
/// v0.7.3 extends it to `known()` so both routes can be evidenced on
/// every surface.
pub fn icon_force_fallback() -> bool {
    static FORCE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FORCE.get_or_init(|| std::env::var_os("MICPE_ICON_FORCE_FALLBACK").is_some_and(|v| v != "0"))
}

// ---------------------------------------------------------------------------
// v0.7.3: registry-driven generic icon resolution
// ---------------------------------------------------------------------------
// File types are never hardcoded per extension: the registry decides.
//   HKCU\...\Explorer\FileExts\<ext>\UserChoice ProgId
//   HKCR\<ext> (default) ProgID -> HKCR\<ProgID>\DefaultIcon
//   HKCR\<ext>\DefaultIcon
//   HKCR\SystemFileAssociations\<ext>\DefaultIcon
// Namespace / known-folder icons come from CLSID DefaultIcon keys
// (Explorer\CLSID first for desktop namespace items, then
// HKCR\CLSID). Every extracted icon is pixel-checked with `accept`.

/// A registry string value, trimmed; None when missing or empty.
/// `name` "" reads the key's default value.
fn reg_text(path: &str, name: &str) -> Option<String> {
    crate::reg::get_text(path, name).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Expand %VAR% references from the process environment; unknown
/// variables are left as-is (the file-existence check then rejects).
fn expand_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        match tail.find('%') {
            Some(j) => {
                let var = &tail[..j];
                match std::env::var(var) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(var);
                        out.push('%');
                    }
                }
                rest = &tail[j + 1..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Parse a DefaultIcon value into (file, index): "path,12",
/// "path,-109" (negative = resource id), "@path,-109" (indirect
/// string form), quoted paths, %VARS%, and "%1" (the file itself,
/// resolved against `self_path`). A bare file name is taken from
/// System32. None when the value cannot name an icon file.
fn parse_default_icon(value: &str, self_path: Option<&str>) -> Option<(String, i32)> {
    let mut v = value.trim().to_string();
    if v.is_empty() {
        return None;
    }
    if let Some(stripped) = v.strip_prefix('@') {
        v = stripped.trim().to_string();
    }
    if v.trim_matches('"') == "%1" {
        return self_path.map(|p| (p.to_string(), 0));
    }
    let (path_part, index) = if let Some(rest) = v.strip_prefix('"') {
        let end = rest.find('"')?;
        let tail = rest[end + 1..].trim().trim_start_matches(',').trim();
        let idx = if tail.is_empty() { 0 } else { tail.parse::<i32>().ok()? };
        (rest[..end].to_string(), idx)
    } else {
        match v.rsplit_once(',') {
            Some((p, tail)) if tail.trim().parse::<i32>().is_ok() => {
                (p.trim().trim_matches('"').to_string(), tail.trim().parse::<i32>().unwrap())
            }
            _ => (v.trim().trim_matches('"').to_string(), 0),
        }
    };
    let mut path = expand_env(&path_part);
    if path == "%1" {
        return self_path.map(|p| (p.to_string(), index));
    }
    if !path.contains('\\') && !path.contains('/') {
        path = sys32(&path);
    }
    if path.is_empty() {
        return None;
    }
    Some((path, index))
}

/// True when `path` is our own core exe: a DefaultIcon pointing at
/// MICPE-Shell.exe is a seeded built-in ICO, not a system icon, and
/// is labelled Builtin so CI can tell the routes apart.
fn is_our_core_icon(path: &str) -> bool {
    std::path::Path::new(path).file_name().is_some_and(|n| n.eq_ignore_ascii_case("MICPE-Shell.exe"))
}

/// Extract + pixel-check the icon a DefaultIcon value names.
fn icon_from_value(value: &str, px: i32, self_path: Option<&str>) -> (isize, IconSource) {
    let Some((path, index)) = parse_default_icon(value, self_path) else {
        return (0, IconSource::None);
    };
    if !std::path::Path::new(&path).is_file() {
        return (0, IconSource::None);
    }
    let ic = resource_uncached(&path, index, px);
    if ic == 0 {
        return (0, IconSource::None);
    }
    let src = if is_our_core_icon(&path) { IconSource::Builtin } else { IconSource::Registry };
    (ic, src)
}

/// The icon registered at `<key_path>` value `value_name` ("" = the
/// default value), e.g. HKCR\.txt\DefaultIcon.
fn registry_icon_at(key_path: &str, value_name: &str, px: i32, self_path: Option<&str>) -> (isize, IconSource) {
    match reg_text(key_path, value_name) {
        Some(v) => icon_from_value(&v, px, self_path),
        None => (0, IconSource::None),
    }
}

/// A CLSID's DefaultIcon. Desktop namespace items resolve through
/// Explorer\CLSID\<clsid>\DefaultIcon (HKCU, then HKLM); everything
/// else through HKCR\CLSID\<clsid>\DefaultIcon. `value_name` picks a
/// named value first (the Recycle Bin's "empty"/"full"), then the
/// default value.
fn clsid_icon(clsid: &str, value_name: Option<&str>, px: i32) -> (isize, IconSource) {
    let names: Vec<&str> = match value_name {
        Some(n) => vec![n, ""],
        None => vec![""],
    };
    for root in ["HKCU", "HKLM"] {
        for n in &names {
            let (ic, src) = registry_icon_at(&format!(r"{root}\Software\Microsoft\Windows\CurrentVersion\Explorer\CLSID\{clsid}\DefaultIcon"), n, px, None);
            if ic != 0 {
                return (ic, src);
            }
        }
    }
    for n in &names {
        let (ic, src) = registry_icon_at(&format!(r"HKCR\CLSID\{clsid}\DefaultIcon"), n, px, None);
        if ic != 0 {
            return (ic, src);
        }
    }
    (0, IconSource::None)
}

/// HKCR\<key>\DefaultIcon for the plain class keys (Folder,
/// Directory, Drive, Unknown, lnkfile, ...).
fn classes_icon(key: &str, px: i32) -> (isize, IconSource) {
    registry_icon_at(&format!(r"HKCR\{key}\DefaultIcon"), "", px, None)
}

/// A ProgID's DefaultIcon. The executable ProgIDs (exefile, dllfile,
/// ...) mean "%1": the file's own icon resource wins, exactly as
/// the shell resolves them; the registered generic icon is only
/// used when the file carries no usable icon of its own. A ProgID
/// without a DefaultIcon hops through its CLSID registration.
fn progid_icon(progid: &str, px: i32, self_path: Option<&str>) -> (isize, IconSource, String) {
    let low = progid.to_lowercase();
    if matches!(low.as_str(), "exefile" | "dllfile" | "comfile" | "scrfile" | "cplfile" | "ocxfile") {
        if let Some(p) = self_path {
            // v0.7.8: app_icon reads the exe resource directly and
            // rejects the generic placeholder, so an exe without an
            // icon of its own reaches the built-in fallback.
            let ic = unsafe { app_icon(p, px) };
            if ic != 0 {
                return (ic, IconSource::System, format!("progid {progid} %1 own-resource"));
            }
        }
    }
    let (ic, src) = registry_icon_at(&format!(r"HKCR\{progid}\DefaultIcon"), "", px, self_path);
    if ic != 0 {
        return (ic, src, format!(r"HKCR\{progid}\DefaultIcon"));
    }
    if let Some(clsid) = reg_text(&format!(r"HKCR\{progid}\CLSID"), "") {
        let (ic, src) = clsid_icon(&clsid, None, px);
        if ic != 0 {
            return (ic, src, format!(r"HKCR\{progid}\CLSID->{clsid}"));
        }
    }
    (0, IconSource::None, String::new())
}

/// The registry icon for a file extension (no dot, any case):
/// UserChoice ProgID, then HKCR\<ext> ProgID, then the direct
/// extension DefaultIcon, then SystemFileAssociations.
fn registry_icon_for_ext(ext: &str, px: i32, self_path: &str) -> (isize, IconSource, String) {
    let extd = format!(".{}", ext.to_lowercase());
    if let Some(progid) = reg_text(&format!(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{extd}\UserChoice"), "ProgId") {
        let r = progid_icon(&progid, px, Some(self_path));
        if r.0 != 0 {
            return (r.0, r.1, format!("UserChoice {}", r.2));
        }
    }
    if let Some(progid) = reg_text(&format!(r"HKCR\{extd}"), "") {
        let r = progid_icon(&progid, px, Some(self_path));
        if r.0 != 0 {
            return r;
        }
    }
    let (ic, src) = registry_icon_at(&format!(r"HKCR\{extd}\DefaultIcon"), "", px, Some(self_path));
    if ic != 0 {
        return (ic, src, format!(r"HKCR\{extd}\DefaultIcon"));
    }
    let (ic, src) = registry_icon_at(&format!(r"HKCR\SystemFileAssociations\{extd}\DefaultIcon"), "", px, Some(self_path));
    if ic != 0 {
        return (ic, src, format!(r"HKCR\SystemFileAssociations\{extd}\DefaultIcon"));
    }
    (0, IconSource::None, String::new())
}

/// The first {CLSID} in a parsing name ("::{20D04FE0-...}"), braces
/// included, upper-cased for registry use.
fn extract_clsid(path: &str) -> Option<String> {
    let start = path.find('{')?;
    let end = path[start..].find('}')? + start;
    Some(path[start..=end].to_uppercase())
}

fn is_drive_root(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 2 && b[1] == b':' && (b.len() == 2 || (b.len() == 3 && (b[2] == b'\\' || b[2] == b'/')))
}

fn drive_resource(path: &str, px: i32) -> isize {
    // v0.7.8 direct table (ICON-DIRECTREAD-MAP): GetDriveTypeW
    // only — no volume queries, so a drive without media still
    // gets its type icon immediately.
    match unsafe { GetDriveTypeW(wide(path).as_ptr()) } {
        2 => unsafe { dll(&sys32("shell32.dll"), 7, px) }, // removable
        4 => unsafe { dll(&sys32("shell32.dll"), 9, px) }, // network
        5 => first(unsafe { dll(&sys32("imageres.dll"), -56, px) }, unsafe {
            dll(&sys32("shell32.dll"), 11, px)
        }), // CD/DVD
        _ => unsafe { dll(&sys32("shell32.dll"), 8, px) }, // fixed
    }
}

/// The built-in fallback kind for a file extension (no dot).
fn kind_for_ext(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" | "png" | "bmp" | "gif" | "tif" | "tiff" | "webp" | "heic" | "avif" => {
            "image"
        }
        "txt" | "md" | "log" | "ini" | "rtf" => "text",
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "iso" => "archive",
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => "music",
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" => "videos",
        "lnk" => "shortcut",
        "exe" | "dll" | "com" | "scr" | "msi" => "app",
        _ => "file",
    }
}

/// Direct system artwork for a file kind (imageres file-type
/// icons), the last system step before the built-in fallback for
/// kinds that have distinct artwork. Kinds whose system artwork
/// is the generic placeholder return 0.
fn kind_direct(kind: &str, px: i32) -> isize {
    unsafe {
        match kind {
            "image" => dll(&sys32("imageres.dll"), -21, px),
            "music" => dll(&sys32("imageres.dll"), -22, px),
            "videos" => dll(&sys32("imageres.dll"), -23, px),
            _ => 0,
        }
    }
}

/// The `known` name for a shell parsing name / namespace CLSID,
/// when the direct table covers it.
fn known_name_for_parsing(path: &str, low: &str) -> Option<&'static str> {
    match low {
        "shell:mycomputerfolder" => return Some("thispc"),
        "shell:recyclebinfolder" => return Some("recycle"),
        "shell:desktop" => return Some("desktop"),
        "shell:downloads" => return Some("downloads"),
        "shell:personal" | "shell:mydocuments" => return Some("documents"),
        "shell:my pictures" => return Some("pictures"),
        "shell:my music" => return Some("music"),
        "shell:my video" => return Some("videos"),
        "shell:profile" => return Some("home"),
        "shell:networkplacesfolder" => return Some("network"),
        _ => {}
    }
    let clsid = extract_clsid(path)?;
    Some(match clsid.as_str() {
        "{20D04FE0-3AEA-1069-A2D8-08002B30309D}" => "thispc",
        "{645FF040-5081-101B-9F08-00AA002F954E}" => "recycle",
        "{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}" => "desktop",
        "{374DE290-123F-4565-9164-39C4925E467B}" => "downloads",
        "{FDD39AD0-238F-46AF-9275-6C95439B08C1}" => "documents",
        "{33E28130-4E1E-4676-835A-98395C3BC3BB}" => "pictures",
        "{4BD8D571-6D19-48D3-BE97-422220080E43}" => "music",
        "{18989B1D-99B5-455B-841C-AB7C74E4DDFC}" => "videos",
        "{59031A47-3F72-44A7-89C5-5595FE6B30EE}" => "home",
        "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}" => "network",
        "{60632754-C523-4B62-B45C-4172DA012619}" => "settings",
        _ => return None,
    })
}

/// Parse a .lnk (MS-SHLLINK) without COM: returns (icon location
/// + index, target path). COM-free on purpose - this runs on icon
/// worker threads in a slim PE where the shell COM machinery is
/// exactly what we avoid. Only the fields the icon chain needs:
/// the header IconIndex, LinkInfo LocalBasePath/CommonPathSuffix,
/// and the StringData ICON_LOCATION / RELATIVE_PATH entries.
fn lnk_parse(path: &str) -> Option<(Option<(String, i32)>, Option<String>)> {
    let data = std::fs::read(path).ok()?;
    if data.len() < 76 || u32::from_le_bytes(data[0..4].try_into().ok()?) != 0x4C {
        return None;
    }
    let flags = u32::from_le_bytes(data[20..24].try_into().ok()?);
    let icon_index = i32::from_le_bytes(data[56..60].try_into().ok()?);
    let unicode = flags & 0x80 != 0;
    let mut off = 76usize;
    if flags & 0x1 != 0 {
        let id_size = u16::from_le_bytes(data.get(off..off + 2)?.try_into().ok()?) as usize;
        off += 2 + id_size;
    }
    let mut target: Option<String> = None;
    if flags & 0x2 != 0 {
        let li = off;
        let li_size = u32::from_le_bytes(data.get(li..li + 4)?.try_into().ok()?) as usize;
        let li_hdr = u32::from_le_bytes(data.get(li + 4..li + 8)?.try_into().ok()?) as usize;
        let ansi_at = |rel: usize| -> Option<String> {
            if rel == 0 {
                return None;
            }
            let start = li + rel;
            let end = data[start..].iter().position(|&b| b == 0)? + start;
            Some(data[start..end].iter().map(|&b| b as char).collect())
        };
        let wide_at = |rel: usize| -> Option<String> {
            if rel == 0 {
                return None;
            }
            let start = li + rel;
            let mut units = Vec::new();
            let mut i = start;
            while i + 1 < data.len() {
                let u = u16::from_le_bytes(data[i..i + 2].try_into().ok()?);
                if u == 0 {
                    break;
                }
                units.push(u);
                i += 2;
            }
            Some(String::from_utf16_lossy(&units))
        };
        let (mut base, mut suffix) = (None, None);
        if li_hdr >= 0x24 {
            let bo = u32::from_le_bytes(data.get(li + 28..li + 32)?.try_into().ok()?) as usize;
            let so = u32::from_le_bytes(data.get(li + 32..li + 36)?.try_into().ok()?) as usize;
            base = wide_at(bo);
            suffix = wide_at(so);
        }
        if base.is_none() {
            let bo = u32::from_le_bytes(data.get(li + 16..li + 20)?.try_into().ok()?) as usize;
            let so = u32::from_le_bytes(data.get(li + 24..li + 28)?.try_into().ok()?) as usize;
            base = ansi_at(bo);
            suffix = ansi_at(so);
        }
        if let Some(b) = base {
            target = Some(match suffix {
                Some(s) if !s.is_empty() && !b.to_lowercase().ends_with(&s.to_lowercase()) => {
                    if b.ends_with('\\') { format!("{b}{s}") } else { format!("{b}\\{s}") }
                }
                _ => b,
            });
        }
        off += li_size;
    }
    let mut read_string = |off: &mut usize| -> Option<String> {
        let count = u16::from_le_bytes(data.get(*off..*off + 2)?.try_into().ok()?) as usize;
        *off += 2;
        if unicode {
            let bytes = data.get(*off..*off + count * 2)?;
            *off += count * 2;
            let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            Some(String::from_utf16_lossy(&units))
        } else {
            let bytes = data.get(*off..*off + count)?;
            *off += count;
            Some(bytes.iter().map(|&b| b as char).collect())
        }
    };
    let mut icon_loc: Option<(String, i32)> = None;
    for (bit, is_icon) in [(0x4u32, false), (0x8, false), (0x10, false), (0x20, false), (0x40, true)] {
        if flags & bit != 0 {
            let s = read_string(&mut off)?;
            if is_icon && !s.is_empty() {
                icon_loc = Some((expand_env(&s), icon_index));
            } else if bit == 0x8 && target.is_none() && !s.is_empty() {
                // RELATIVE_PATH: resolve against the shortcut's folder
                if let Some(dir) = std::path::Path::new(path).parent() {
                    target = Some(dir.join(&s).to_string_lossy().into_owned());
                }
            }
        }
    }
    Some((icon_loc, target))
}

/// A shortcut's icon: its IconLocation resource first, else the
/// target's icon (exe resource / target file icon). The registry
/// route alone cannot do this - lnkfile's DefaultIcon is "%1",
/// which the generic registry walk resolves to the placeholder.
fn lnk_icon(path: &str, px: i32) -> (isize, IconSource, String) {
    let Some((icon_loc, target)) = lnk_parse(path) else {
        return (0, IconSource::None, "lnk parse failed".into());
    };
    if let Some((loc, idx)) = icon_loc {
        let loc = if std::path::Path::new(&loc).is_absolute() {
            loc
        } else if let Some(dir) = std::path::Path::new(path).parent() {
            dir.join(&loc).to_string_lossy().into_owned()
        } else {
            loc
        };
        let ic = resource_uncached(&loc, idx, px);
        if ic != 0 && unsafe { usable(ic, px) } && !is_generic_icon(ic) {
            return (ic, IconSource::System, format!("lnk icon location {loc},{idx}"));
        }
        if ic != 0 {
            unsafe { DestroyIcon(ic as _) };
        }
    }
    if let Some(t) = target {
        let text = std::path::Path::new(&t).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if matches!(text.as_str(), "exe" | "dll" | "ico" | "cpl" | "scr" | "ocx") {
            let ic = unsafe { app_icon(&t, px) };
            if ic != 0 {
                return (ic, IconSource::System, format!("lnk target resource {t}"));
            }
        } else if text != "lnk" && std::path::Path::new(&t).exists() {
            let (ic, src, d) = file_uncached(&t, px);
            if ic != 0 {
                return (ic, src, format!("lnk target {d}"));
            }
        }
    }
    (0, IconSource::None, "lnk has no usable icon".into())
}

fn file_uncached(path: &str, px: i32) -> (isize, IconSource, String) {
    let low = path.to_lowercase();
    if low.contains("20d04fe0-3aea-1069-a2d8-08002b30309d") {
        let (ic, src) = unsafe { known_with_source("thispc", px) };
        return (ic, src, "namespace thispc".into());
    }
    if low.contains("645ff040-5081-101b-9f08-00aa002f954e") {
        let (ic, src) = unsafe { known_with_source("recycle", px) };
        return (ic, src, "namespace recycle".into());
    }
    if low.starts_with("shell:") || low.starts_with("::{") {
        // v0.7.8: the direct table / registry routes run first;
        // SHGetFileInfo is the guarded last resort.
        if let Some(name) = known_name_for_parsing(path, &low) {
            let (ic, src) = unsafe { known_with_source(name, px) };
            return (ic, src, format!("namespace {name}"));
        }
        if let Some(clsid) = extract_clsid(path) {
            let (ic, src) = clsid_icon(&clsid, None, px);
            if ic != 0 {
                return (ic, src, format!("CLSID {clsid} DefaultIcon"));
            }
        }
        let ic = shget_icon(path, px, false);
        if ic != 0 {
            return (ic, IconSource::System, "SHGetFileInfo parsing-name".into());
        }
        return builtin_known("file", px);
    }
    let ext = std::path::Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    // The kind table is only the built-in fallback classifier now;
    // the system route above it is registry-driven and generic.
    let kind = kind_for_ext(&ext);
    if icon_force_fallback() {
        let name = if is_drive_root(path) {
            "drive"
        } else if std::path::Path::new(path).is_dir() {
            "folder"
        } else {
            kind
        };
        let (ic, src, d) = builtin_known(name, px);
        return (ic, src, format!("forced-fallback {d}"));
    }
    if is_drive_root(path) {
        // v0.7.8 order: direct drive-type resource -> registry ->
        // stock -> SHGetFileInfo (guarded, last).
        let ic = drive_resource(path, px);
        if ic != 0 {
            return (ic, IconSource::System, "direct drive resource".into());
        }
        let (ic, src) = classes_icon("Drive", px);
        if ic != 0 {
            return (ic, src, r"HKCR\Drive\DefaultIcon".into());
        }
        let ic = unsafe { stock(SIID_DRIVEFIXED as u32, px) };
        if ic != 0 {
            return (ic, IconSource::System, "stock drive".into());
        }
        let ic = file_shget_icon(path, px, false);
        if ic != 0 {
            return (ic, IconSource::System, "SHGetFileInfo drive".into());
        }
        return builtin_known("drive", px);
    }
    if std::path::Path::new(path).is_dir() {
        // A folder carrying desktop.ini may have a custom icon
        // only the shell resolves; that one case still asks
        // SHGetFileInfo first (guarded). Plain folders take the
        // direct table: shell32 3 -> imageres -3 -> registry ->
        // stock -> SHGetFileInfo (guarded, last).
        if std::path::Path::new(path).join("desktop.ini").is_file() {
            let ic = file_shget_icon(path, px, false);
            if ic != 0 {
                return (ic, IconSource::System, "SHGetFileInfo custom folder".into());
            }
        }
        let ic = unsafe { dll(&sys32("shell32.dll"), 3, px) };
        if ic != 0 {
            return (ic, IconSource::System, "direct shell32 3".into());
        }
        let ic = unsafe { dll(&sys32("imageres.dll"), -3, px) };
        if ic != 0 {
            return (ic, IconSource::System, "direct imageres -3".into());
        }
        for key in ["Folder", "Directory"] {
            let (ic, src) = classes_icon(key, px);
            if ic != 0 {
                return (ic, src, format!(r"HKCR\{key}\DefaultIcon"));
            }
        }
        let ic = unsafe { stock(SIID_FOLDER as u32, px) };
        if ic != 0 {
            return (ic, IconSource::System, "stock folder".into());
        }
        let ic = file_shget_icon(path, px, false);
        if ic != 0 {
            return (ic, IconSource::System, "SHGetFileInfo folder".into());
        }
        let ic = file_shget_icon(path, px, true);
        if ic != 0 {
            return (ic, IconSource::System, "SHGetFileInfo folder attrs".into());
        }
        return builtin_known("folder", px);
    }
    // Regular files (v0.7.8 order): shortcuts resolve their own
    // IconLocation/target first -> registry DefaultIcon (generic,
    // per extension, extracted through the direct route) -> the
    // file's own exe resource -> SHGetFileInfo (guarded, generic
    // placeholders rejected) -> direct kind artwork -> built-in
    // fallback.
    if ext == "lnk" {
        let (ic, src, d) = lnk_icon(path, px);
        if ic != 0 {
            return (ic, src, d);
        }
    }
    if !ext.is_empty() {
        let (ic, src, d) = registry_icon_for_ext(&ext, px, path);
        if ic != 0 {
            return (ic, src, d);
        }
    }
    if matches!(ext.as_str(), "exe" | "dll" | "ico" | "cpl" | "scr" | "ocx") {
        let ic = unsafe { app_icon(path, px) };
        if ic != 0 {
            return (ic, IconSource::System, "own-resource".into());
        }
    }
    let ic = file_shget_icon(path, px, false);
    if ic != 0 {
        return (ic, IconSource::System, "SHGetFileInfo".into());
    }
    let ic = file_shget_icon(path, px, true);
    if ic != 0 {
        return (ic, IconSource::System, "SHGetFileInfo attrs".into());
    }
    let ic = kind_direct(kind, px);
    if ic != 0 {
        return (ic, IconSource::System, "direct kind resource".into());
    }
    builtin_known(kind, px)
}

/// The shell's icon for a real path (file, folder, drive root, exe, shell parsing name),
/// with where it came from.
pub unsafe fn file_with_source(path: &str, px: i32) -> (isize, IconSource) {
    cached_with_source(format!("file:{}:{px}", path.to_lowercase()), || file_uncached(path, px))
}

/// The shell's icon for a real path (file, folder, drive root, exe, shell parsing name).
pub unsafe fn file(path: &str, px: i32) -> isize {
    unsafe { file_with_source(path, px).0 }
}

/// Where `file(path, px)`'s icon came from (resolves it if needed).
pub fn file_source(path: &str, px: i32) -> IconSource {
    unsafe { file_with_source(path, px).1 }
}

/// The cached source of `file(path, px)` without resolving it:
/// None while the icon is still unresolved. UI threads use this
/// for fallback accounting without ever blocking on extraction.
pub fn file_source_cached(path: &str, px: i32) -> Option<IconSource> {
    let key = format!("file:{}:{px}", path.to_lowercase());
    lock(sources()).get(&key).copied()
}

/// The synchronous fast-path placeholder for `request_file_icon`:
/// direct resource reads and built-in icons only — no registry
/// walks, no shell services, nothing that can block a UI thread.
fn placeholder_icon(path: &str, px: i32) -> isize {
    let low = path.to_lowercase();
    unsafe {
        if low.contains("20d04fe0-3aea-1069-a2d8-08002b30309d") || low == "shell:mycomputerfolder" {
            let ic = dll(&sys32("imageres.dll"), -109, px);
            return if ic != 0 {
                ic
            } else {
                builtin_known("thispc", px).0
            };
        }
        if low.contains("645ff040-5081-101b-9f08-00aa002f954e") || low == "shell:recyclebinfolder" {
            let ic = dll(&sys32("imageres.dll"), -55, px);
            return if ic != 0 {
                ic
            } else {
                builtin_known("recycle", px).0
            };
        }
        if is_drive_root(path) {
            let ic = drive_resource(path, px);
            return if ic != 0 {
                ic
            } else {
                builtin_known("drive", px).0
            };
        }
        if path.ends_with('\\') || path.ends_with('/') || std::path::Path::new(path).is_dir() {
            let ic = dll(&sys32("shell32.dll"), 3, px);
            return if ic != 0 {
                ic
            } else {
                builtin_known("folder", px).0
            };
        }
        let ext = std::path::Path::new(path)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if matches!(ext.as_str(), "exe" | "dll" | "ico" | "cpl" | "scr" | "ocx") {
            let ic = direct_resource(path, 0, px);
            if ic != 0 {
                return ic;
            }
        }
        builtin_known(kind_for_ext(&ext), px).0
    }
}

/// Request `path`'s icon without blocking the caller (v0.7.8).
///
/// Protocol: returns a placeholder immediately — the
/// process-cached icon when this path already resolved, otherwise
/// a fast direct/built-in placeholder. The full resolution runs
/// on a worker thread; when it produces a different icon than the
/// placeholder, the worker posts `msg` to `hwnd` with wParam =
/// the resolved HICON (as isize; process-cached, do not destroy
/// it) and lParam = the request sequence number (monotonically
/// increasing from 1), so the caller can match the completion to
/// the item that asked. No message is posted when the placeholder
/// already is the resolved icon, when resolution yields nothing
/// better (the placeholder stands), or when `hwnd`/`msg` are 0
/// (the worker still warms the cache). The synchronous `file()`
/// remains available; its SHGetFileInfo stage runs behind the 2s
/// timeout guard.
pub fn request_file_icon(path: &str, px: i32, hwnd: isize, msg: u32) -> isize {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Some(v) = cache_get(&format!("file:{}:{px}", path.to_lowercase())) {
        return v;
    }
    let placeholder = placeholder_icon(path, px);
    let owned_path = path.to_string();
    std::thread::spawn(move || {
        let (icon, _src) = unsafe { file_with_source(&owned_path, px) };
        if icon != 0 && icon != placeholder && hwnd != 0 && msg != 0 {
            unsafe { PostMessageW(hwnd as _, msg, icon as usize, seq as isize) };
        }
    });
    placeholder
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

/// A genuine Windows app exe usable as an icon source, or None when
/// the file at `path` is one of our own components (in PE the
/// explorer.exe / SystemSettings names can resolve to our shims,
/// whose icons are generic). Same size guard as `taskmgr_native`,
/// checked against every MICPE exe name that could shadow it.
fn native_app_exe(path: String) -> Option<String> {
    let len = std::fs::metadata(&path).ok()?.len();
    if len == 0 {
        return None;
    }
    for ours_name in ["MICPE-Shell.exe", "MICPE-Explorer.exe", "MICPE-Settings.exe"] {
        let ours_len = std::fs::metadata(crate::sibling(ours_name)).map(|m| m.len()).unwrap_or(0);
        if ours_len != 0 && ours_len == len {
            return None;
        }
    }
    if crate::host::hosted() {
        let cur_len = std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0);
        if cur_len != 0 && cur_len == len {
            return None;
        }
    }
    Some(path)
}

/// Fluent mask + tint for a `known`/`glyph_icon` name, when the 64-icon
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

/// The system route for a `known` name (v0.7.8 order): the direct
/// imageres/shell32 resource table first, then registry CLSID/class
/// DefaultIcon registrations (extracted through the direct route),
/// then genuine app exe icons (explorer.exe / SystemSettings.exe /
/// Taskmgr.exe, behind the native-exe size guards so PE shims
/// under those names never yield generic icons), then stock icons,
/// then SHGetFileInfo parsing names behind the timeout guard.
/// Returns (0, None, "") when the system chain has nothing usable.
fn system_known(name: &str, px: i32) -> (isize, IconSource, String) {
    fn sys(ic: isize, detail: &str) -> (isize, IconSource, String) {
        if ic != 0 {
            (ic, IconSource::System, detail.to_string())
        } else {
            (0, IconSource::None, String::new())
        }
    }
    fn reg(r: (isize, IconSource), detail: &str) -> (isize, IconSource, String) {
        if r.0 != 0 {
            (r.0, r.1, detail.to_string())
        } else {
            (0, IconSource::None, String::new())
        }
    }
    fn or(
        a: (isize, IconSource, String),
        b: (isize, IconSource, String),
    ) -> (isize, IconSource, String) {
        if a.0 != 0 { a } else { b }
    }
    unsafe {
        let imageres = sys32("imageres.dll");
        let shell32 = sys32("shell32.dll");
        // v0.7.8 order on every surface: the direct resource table
        // (ICON-DIRECTREAD-MAP, install-hive evidence) -> registry
        // DefaultIcon (extracted through the direct route) -> the
        // app's own exe resource -> stock icons -> SHGetFileInfo
        // (guarded, last). dll() reads resources directly first,
        // so every dll() call below is a direct read.
        match name {
            "thispc" => or(
                sys(dll(&imageres, -109, px), "direct imageres -109"),
                or(
                    reg(
                        clsid_icon("{20D04FE0-3AEA-1069-A2D8-08002B30309D}", None, px),
                        "CLSID ThisPC DefaultIcon",
                    ),
                    or(
                        sys(dll(&shell32, 15, px), "direct shell32 15"),
                        or(
                            sys(stock(SIID_DESKTOPPC as u32, px), "stock thispc"),
                            sys(
                                shget_icon("shell:MyComputerFolder", px, false),
                                "SHGetFileInfo shell:MyComputerFolder",
                            ),
                        ),
                    ),
                ),
            ),
            "recycle" => or(
                sys(dll(&imageres, -55, px), "direct imageres -55"),
                or(
                    reg(
                        clsid_icon("{645FF040-5081-101B-9F08-00AA002F954E}", Some("empty"), px),
                        "CLSID RecycleBin DefaultIcon empty",
                    ),
                    sys(
                        first(dll(&shell32, 32, px), stock(SIID_RECYCLER as u32, px)),
                        "direct shell32 32 / stock recycle",
                    ),
                ),
            ),
            "recycle_full" => or(
                sys(dll(&imageres, -54, px), "direct imageres -54"),
                or(
                    reg(
                        clsid_icon("{645FF040-5081-101B-9F08-00AA002F954E}", Some("full"), px),
                        "CLSID RecycleBin DefaultIcon full",
                    ),
                    sys(
                        first(dll(&shell32, 33, px), stock(SIID_RECYCLERFULL as u32, px)),
                        "direct shell32 33 / stock recycle-full",
                    ),
                ),
            ),
            "desktop" => or(
                sys(dll(&imageres, -183, px), "direct imageres -183"),
                or(
                    reg(
                        clsid_icon("{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}", None, px),
                        "CLSID Desktop DefaultIcon",
                    ),
                    sys(shell_folder("Desktop", px), "Desktop folder"),
                ),
            ),
            "downloads" => or(
                sys(dll(&imageres, -184, px), "direct imageres -184"),
                or(
                    reg(
                        clsid_icon("{374DE290-123F-4565-9164-39C4925E467B}", None, px),
                        "CLSID Downloads DefaultIcon",
                    ),
                    sys(shell_folder("Downloads", px), "Downloads folder"),
                ),
            ),
            "documents" => or(
                sys(
                    first(dll(&shell32, -235, px), dll(&imageres, -112, px)),
                    "direct shell32 -235 / imageres -112",
                ),
                or(
                    reg(
                        clsid_icon("{FDD39AD0-238F-46AF-9275-6C95439B08C1}", None, px),
                        "CLSID Documents DefaultIcon",
                    ),
                    sys(shell_folder("Personal", px), "Documents folder"),
                ),
            ),
            "pictures" => or(
                sys(dll(&imageres, -113, px), "direct imageres -113"),
                or(
                    reg(
                        clsid_icon("{33E28130-4E1E-4676-835A-98395C3BC3BB}", None, px),
                        "CLSID Pictures DefaultIcon",
                    ),
                    sys(shell_folder("My Pictures", px), "Pictures folder"),
                ),
            ),
            "music" => or(
                sys(dll(&imageres, -108, px), "direct imageres -108"),
                or(
                    reg(
                        clsid_icon("{4BD8D571-6D19-48D3-BE97-422220080E43}", None, px),
                        "CLSID Music DefaultIcon",
                    ),
                    sys(shell_folder("My Music", px), "Music folder"),
                ),
            ),
            "videos" => or(
                sys(dll(&imageres, -189, px), "direct imageres -189"),
                or(
                    reg(
                        clsid_icon("{18989B1D-99B5-455B-841C-AB7C74E4DDFC}", None, px),
                        "CLSID Videos DefaultIcon",
                    ),
                    sys(shell_folder("My Video", px), "Videos folder"),
                ),
            ),
            "home" => or(
                sys(
                    first(dll(&shell32, -51380, px), dll(&imageres, -123, px)),
                    "direct shell32 -51380 / imageres -123",
                ),
                or(
                    reg(
                        clsid_icon("{59031A47-3F72-44A7-89C5-5595FE6B30EE}", None, px),
                        "CLSID UserFiles DefaultIcon",
                    ),
                    sys(
                        first(
                            shell_folder("Profile", px),
                            first(dll(&imageres, -3, px), stock(SIID_FOLDER as u32, px)),
                        ),
                        "Profile folder / imageres -3 / stock",
                    ),
                ),
            ),
            "folder" => or(
                sys(
                    first(dll(&shell32, 3, px), dll(&imageres, -3, px)),
                    "direct shell32 3 / imageres -3",
                ),
                or(
                    reg(classes_icon("Folder", px), r"HKCR\Folder\DefaultIcon"),
                    or(
                        reg(classes_icon("Directory", px), r"HKCR\Directory\DefaultIcon"),
                        sys(stock(SIID_FOLDER as u32, px), "stock folder"),
                    ),
                ),
            ),
            // File Explorer takes the genuine explorer.exe app icon
            // (read directly from its resources, behind the
            // native-exe size guard so PE shims never yield generic
            // icons); the imageres computer artwork is the direct
            // fallback when no genuine explorer.exe exists.
            "explorer" => or(
                match native_app_exe(win_dir("explorer.exe")) {
                    Some(app) => sys(app_icon(&app, px), "app:explorer.exe,0"),
                    None => (0, IconSource::None, String::new()),
                },
                sys(
                    first(dll(&imageres, -15, px), dll(&imageres, -109, px)),
                    "direct imageres -15/-109",
                ),
            ),
            "drive" => or(
                sys(dll(&shell32, 8, px), "direct shell32 8"),
                or(
                    reg(classes_icon("Drive", px), r"HKCR\Drive\DefaultIcon"),
                    sys(stock(SIID_DRIVEFIXED as u32, px), "stock drive"),
                ),
            ),
            // Settings identity first (v0.7.10): the stock
            // SIID_SETTINGS gear, which the shell maps to the
            // gear artwork on every Windows build. The imageres
            // direct table (-67..-69) is only the next resort:
            // imageres icon ids are not stable across builds
            // (on the Server 2022 CI runner -67 is a
            // page-with-gears document artwork, not the gear),
            // then the genuine SystemSettings.exe app icon. The
            // Settings CLSID {60632754} DefaultIcon route is
            // gone: on the runner it extracted a two-person
            // artwork, and a usable-but-wrong icon is worse
            // than the built-in gear.
            "settings" => or(
                sys(stock(SIID_SETTINGS as u32, px), "stock:SIID_SETTINGS"),
                or(
                    sys(
                        first(
                            dll(&imageres, -67, px),
                            first(dll(&imageres, -68, px), dll(&imageres, -69, px)),
                        ),
                        "direct imageres -67/-68/-69 gear",
                    ),
                    match native_app_exe(win_dir("ImmersiveControlPanel\\SystemSettings.exe")) {
                        Some(app) => sys(app_icon(&app, px), "app:SystemSettings.exe,0"),
                        None => (0, IconSource::None, String::new()),
                    },
                ),
            ),
            "taskmgr" => match taskmgr_native() {
                Some(native) => sys(
                    first(app_icon(&native, px), stock(SIID_APPLICATION as u32, px)),
                    "native Taskmgr.exe / stock application",
                ),
                None => (0, IconSource::None, String::new()), // no unpolluted native source: built-in fallback
            },
            "cmd" => sys(
                first(dll(&sys32("cmd.exe"), 0, px), file(&sys32("cmd.exe"), px)),
                "cmd.exe resource",
            ),
            "regedit" => sys(
                first(
                    dll(&win_dir("regedit.exe"), 0, px),
                    file(&win_dir("regedit.exe"), px),
                ),
                "regedit.exe resource",
            ),
            "photo" => sys(
                first(dll(&imageres, -113, px), dll(&imageres, -70, px)),
                "direct imageres -113/-70",
            ),
            "display" => sys(
                first(
                    dll(&imageres, -109, px),
                    first(dll(&shell32, 16, px), stock(SIID_DESKTOPPC as u32, px)),
                ),
                "direct imageres -109 / shell32 16 / stock",
            ),
            "sound" => sys(
                first(
                    dll(&sys32("mmres.dll"), -3010, px),
                    stock(SIID_AUDIOFILES as u32, px),
                ),
                "mmres -3010 / stock",
            ),
            "network" => or(
                sys(dll(&imageres, -25, px), "direct imageres -25"),
                or(
                    reg(
                        clsid_icon("{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}", None, px),
                        "CLSID Network DefaultIcon",
                    ),
                    sys(
                        first(
                            dll(&shell32, 18, px),
                            first(dll(&shell32, 15, px), stock(SIID_NETWORKCONNECT as u32, px)),
                        ),
                        "direct shell32 18/15 / stock",
                    ),
                ),
            ),
            "bluetooth" => sys(
                first(
                    dll(&sys32("fsquirt.exe"), 0, px),
                    first(dll(&shell32, 13, px), stock(SIID_INTERNET as u32, px)),
                ),
                "fsquirt.exe / shell32 13 / stock",
            ),
            "personalization" => sys(
                first(dll(&imageres, -113, px), dll(&imageres, -70, px)),
                "direct imageres -113/-70",
            ),
            "taskbar" => sys(
                first(
                    dll(&imageres, -183, px),
                    first(dll(&shell32, 3, px), stock(SIID_SETTINGS as u32, px)),
                ),
                "direct imageres -183 / shell32 3 / stock",
            ),
            "about" => sys(
                first(stock(SIID_INFO as u32, px), dll(&shell32, 24, px)),
                "stock info / shell32 24",
            ),
            "language" => sys(
                first(dll(&shell32, 14, px), stock(SIID_WORLD as u32, px)),
                "direct shell32 14 / stock world",
            ),
            // the personalization rows: distinct Windows resources, 0 (built-in fallback) rather than
            // one shared generic document icon when the resources are missing
            "theme" => sys(
                first(dll(&imageres, -183, px), dll(&shell32, 16, px)),
                "direct imageres -183 / shell32 16",
            ),
            "accent" => sys(
                first(dll(&imageres, -115, px), dll(&imageres, -1024, px)),
                "direct imageres -115/-1024",
            ),
            "accent_custom" => (0, IconSource::None, String::new()), // no distinct Windows resource: built-in edit glyph
            "wallpaper" => sys(
                first(dll(&imageres, -113, px), dll(&imageres, -70, px)),
                "direct imageres -113/-70",
            ),
            "app" => sys(
                first(dll(&shell32, 2, px), stock(SIID_APPLICATION as u32, px)),
                "direct shell32 2 / stock application",
            ),
            "file" => or(
                sys(dll(&shell32, 0, px), "direct shell32 0"),
                or(
                    reg(classes_icon("Unknown", px), r"HKCR\Unknown\DefaultIcon"),
                    sys(stock(SIID_DOCNOASSOC as u32, px), "stock docnoassoc"),
                ),
            ),
            // File-kind names reached through known(): the registry
            // route for a representative extension, generic as ever,
            // then the direct kind artwork where one exists.
            "text" => registry_icon_for_ext("txt", px, "micpe-probe.txt"),
            "image" => or(
                registry_icon_for_ext("png", px, "micpe-probe.png"),
                sys(dll(&imageres, -21, px), "direct imageres -21"),
            ),
            "archive" => registry_icon_for_ext("zip", px, "micpe-probe.zip"),
            // lnkfile's DefaultIcon is "%1" (the target's icon): no
            // standalone system shortcut icon exists, so this stays
            // on the built-in route (accent-blue document, no arrow).
            "shortcut" => reg(classes_icon("lnkfile", px), r"HKCR\lnkfile\DefaultIcon"),
            _ => (0, IconSource::None, String::new()),
        }
    }
}

/// The built-in route for a `known` name: the Fluent mask first
/// (pixel-checked inside `fluent::icon`), then the self-drawn GDI
/// glyph, so no surface ever ends up blank.
fn builtin_known(name: &str, px: i32) -> (isize, IconSource, String) {
    if let Some((id, color)) = fluent_known(name) {
        let ic = crate::fluent::icon(id, true, px, color);
        if ic != 0 {
            return (ic, IconSource::Builtin, "fluent-mask".into());
        }
    }
    let ic = unsafe { glyph_icon(name, px) };
    if ic != 0 {
        (ic, IconSource::Glyph, "gdi-glyph".into())
    } else {
        (0, IconSource::None, String::new())
    }
}

/// A named Windows icon for our own components and settings categories, aligned with the
/// originals, with where it came from. v0.7.3: the system chain is the default on every
/// surface (registry DefaultIcon registrations, then imageres/shell32/stock resources);
/// the built-in Fluent mask is the fallback when the system chain returns nothing usable,
/// and the self-drawn glyph is the last resort. MICPE_ICON_FORCE_FALLBACK=1 skips straight
/// to the built-in route for CI evidence.
pub unsafe fn known_with_source(name: &str, px: i32) -> (isize, IconSource) {
    cached_with_source(format!("known:{name}:{px}"), || {
        if icon_force_fallback() {
            let (ic, src, d) = builtin_known(name, px);
            return (ic, src, format!("forced-fallback {d}"));
        }
        let (ic, src, d) = system_known(name, px);
        if ic != 0 {
            return (ic, src, d);
        }
        builtin_known(name, px)
    })
}

/// A named Windows icon for our own components and settings categories (see `known_with_source`).
pub unsafe fn known(name: &str, px: i32) -> isize {
    unsafe { known_with_source(name, px).0 }
}

/// Where `known(name, px)`'s icon came from (resolves it if needed).
pub fn known_source(name: &str, px: i32) -> IconSource {
    unsafe { known_with_source(name, px).1 }
}

/// Sets a top-level window's big (32px) and small (16px) icons from
/// the named system icon chain (`known_with_source(name, 32/16)`, so
/// the resolution is logged once per size as
/// `icon known:<name>:<px> source=...` for CI). The taskbar and
/// Alt-Tab read the big icon, the self-drawn caption reads the small
/// one back through WM_GETICON, so both sizes are set.
///
/// Each cached icon is handed over as an owned `copy`: WM_SETICON
/// keeps using the HICON for as long as it is the window's icon, and
/// the copies are intentionally kept alive for the window's lifetime
/// (our components each own one top-level window per process; the
/// previous icon returned by WM_SETICON is a shared class icon or an
/// earlier copy of ours and is not destroyed). A size whose icon
/// cannot be resolved or copied is skipped, leaving the window's
/// existing icon for that size untouched; nothing here panics.
pub unsafe fn set_window_system_icon(hwnd: isize, name: &str) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let (big, _) = known_with_source(name, 32);
        let big_owned = copy(big, 32);
        if big_owned != 0 {
            SendMessageW(hwnd as _, WM_SETICON, ICON_BIG as usize, big_owned);
        }
        let (small, _) = known_with_source(name, 16);
        let small_owned = copy(small, 16);
        if small_owned != 0 {
            SendMessageW(hwnd as _, WM_SETICON, ICON_SMALL as usize, small_owned);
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
        "Profile" => GUID { data1: 0x5E6C858F, data2: 0x0E22, data3: 0x4760, data4: [0x9A, 0xFE, 0xEA, 0x33, 0x17, 0xB6, 0x71, 0x73] },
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
