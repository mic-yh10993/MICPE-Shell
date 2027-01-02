// SPDX-License-Identifier: GPL-3.0-or-later
//! Runtime Windows shell icons with PE-safe bundled fallbacks.
//! icon-identity-503 (user directive, superseding the v0.7.13
//! self-implemented-only rule): the official system chain
//! (SHGetFileInfo with the system image list or a direct HICON) is
//! preferred, but ONLY on worker threads
//! with a hard timeout and a circuit breaker, cached process-wide;
//! the UI thread always gets the direct-read/built-in placeholder
//! first and is never blocked (run 350: synchronous system-chain
//! extraction froze the shell first frame for minutes). Timeout or
//! failure falls back to the routes below. There is still no
//! SHGetStockIconInfo / PrivateExtractIconsW / ExtractIconExW: every icon comes from (a) a registry DefaultIcon location
//! (extension -> UserChoice/HKCR ProgID, CurVer hops, direct extension and
//! SystemFileAssociations DefaultIcon incl. PerceivedType, CLSID / Folder / Directory /
//! Drive / DriveIcons / Unknown class keys), (b) a per-file/per-folder location we parse
//! ourselves (.lnk IconLocation, desktop.ini IconResource/IconFile, autorun.inf icon,
//! .url IconFile/IconIndex), or (c) the direct resource table (imageres/shell32 resource
//! ids read straight out of the PE resource directory), and the named bytes are extracted
//! by our own loaders: LoadLibraryExW + RT_GROUP_ICON + CreateIconFromResourceEx for
//! exe/dll resources, and a self-written .ico parser (ICONDIR/ICONDIRENTRY selection by
//! size and bit depth, entry bytes into CreateIconFromResourceEx) for .ico files.
//! Registry locations outrank the direct table for folders, drives and known folders (a
//! customised registration wins; a blank or generic-placeholder result is pixel-checked
//! and falls through to the direct table). The built-in Fluent masks are the fallback
//! when no location yields a usable icon (the settings gear is built-in first: the
//! imageres gear id is not stable across builds), and the self-drawn glyph is the last
//! resort. Every candidate is checked for actual pixels: a non-null but blank HICON must
//! not count as success, and a generic placeholder (the shell32 0/2 document/app
//! artwork, recognised by direct-read pixel signature) counts as "no identity icon".
//! Returns an HICON as isize (0 = none); cached icons live for the process, callers must
//! not destroy them (use `copy` when the caller owns the result).
//! `known_with_source` / `file_with_source` report where an icon came from (registry /
//! system = direct-read system-file resource / built-in / glyph) for CI evidence; each
//! resolution is also logged once to %TEMP%\micpe-open.log as
//! `icon <key> source=<name> detail=<detail> pid=<pid>`. MICPE_ICON_FORCE_FALLBACK=1
//! forces the built-in fallback everywhere (CI evidence switch). Resolution runs on
//! worker threads through `request_file_icon`; the synchronous path does only registry
//! reads, file reads and direct resource extraction (no shell icon services, nothing
//! that can block for minutes in a slim PE - run 350 evidence).
use crate::wide;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FreeLibrary, HANDLE, HMODULE},
    Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAP, BITMAPINFO, BLENDFUNCTION,
        CreateCompatibleDC, CreateDIBSection, CreatePen,
        CreateSolidBrush, DIB_RGB_COLORS, DeleteDC, DeleteObject, Ellipse, GdiFlush, GetObjectW, HBRUSH,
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
        RT_GROUP_ICON, RT_ICON, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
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

/// Resolution detail per cache key (v0.7.14): callers that must
/// tell a seeded built-in identity ICO (detail names the CLSID
/// registration) from the Fluent-mask fallback (detail
/// "fluent-mask") read it back through `known_with_source_detail`.
fn details() -> &'static Mutex<HashMap<String, String>> {
    static DETAILS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    DETAILS.get_or_init(|| Mutex::new(HashMap::new()))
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
    /// A direct-read system-file resource: an imageres/shell32 (or
    /// other system exe/dll) icon group read out of the file's own
    /// PE resources, or the file's own icon resource. Never a shell
    /// icon service (v0.7.13: no SHGetFileInfo / stock icons).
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
/// Process-instance discriminator for icon log lines: PIDs are
/// reused by later component processes in CI, so key+pid alone
/// false-positives the once-per-process cache gate.
fn proc_tag() -> u128 {
    static TAG: OnceLock<u128> = OnceLock::new();
    *TAG.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    })
}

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
    lock(details()).insert(key.clone(), detail.clone());
    icon_log(&format!(
        "icon {key} source={} detail={detail} pid={} proc={}",
        src.name(),
        std::process::id(),
        proc_tag()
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

// DrawIconEx may rewrite the reserved byte even for transparent pixels.
// Judge the composited RGB instead: a legacy AND/XOR icon needs no alpha.
fn painted(pixel: u32) -> bool {
    pixel & 0x00FF_FFFF != 0x00FF_00FF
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
    let drawn = DrawIconEx(dc, 0, 0, icon as _, px, px, 0, std::ptr::null_mut(), DI_NORMAL);
    GdiFlush();
    let changed = pixels.iter().filter(|&&p| painted(p)).count();
    SelectObject(dc, old);
    DeleteObject(bmp as _);
    DeleteDC(dc);
    cleanup(&ii);
    drawn != 0 && changed >= ((px * px / 200).max(3) as usize)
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
// PE field evidence (run 350): the shell icon services block the
// UI thread for minutes in a slim PE and file enumeration stalls
// while extracting icons. The direct route reads the icon group straight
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
/// resource-directory order (the order DefaultIcon ordinals mean).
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
        let accepted = accept(icon as isize, px);
        if accepted != 0 {
            return accepted;
        }
        // v0.7.21 (503 field): PNG icon entries created at an exact
        // px can come back non-null but blank (our own task manager
        // icon is all-PNG and rendered as the generic placeholder);
        // accept() destroyed it. Retry at the entry's native size.
        let icon = CreateIconFromResourceEx(bits, size, 1, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR);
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
    // v0.7.21: Win11 splits icon resources into .mun files for many
    // system exes/dlls, not only imageres/shell32; task-manager rows
    // for those exes all fell back to the generic placeholder.
    out.push(format!("{path}.mun"));
    if let Some(i) = lower.rfind("\\system32\\") {
        let file = &path[i + "\\system32\\".len()..];
        out.push(format!("{}\\SystemResources\\{file}.mun", &path[..i]));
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
// v0.7.13: .ico files parsed by ourselves; pure direct resource reads
// ---------------------------------------------------------------------------
// A DefaultIcon (or .lnk/desktop.ini/.url location) may name a .ico
// file, and a .ico file's own icon is itself. The shell extractors
// for that (PrivateExtractIconsW / ExtractIconExW) are gone: the
// ICONDIR is parsed here, the entry best matching the target size
// and bit depth is selected, and its bytes (PNG or BMP/DIB, both
// accepted) go to CreateIconFromResourceEx, which builds the HICON.
// resource_uncached is therefore a pure direct read: PE resource
// directory for exe/dll, ICONDIR parse for .ico, nothing else.

/// One ICONDIRENTRY of a .ico file (width/height already widened:
/// a stored 0 means 256).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IcoEntry {
    width: u32,
    height: u32,
    bit_count: u16,
    bytes: u32,
    offset: u32,
}

/// Parse an ICONDIR header + entries. None when the bytes are not a
/// .ico (reserved != 0, type != 1 icon, truncated directory) or no
/// entry points inside the file. Pure: unit-tested below.
fn ico_entries(data: &[u8]) -> Option<Vec<IcoEntry>> {
    let u16le = |at: usize| -> Option<u16> {
        data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let u32le = |at: usize| -> Option<u32> {
        data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    if u16le(0)? != 0 || u16le(2)? != 1 {
        return None; // not an icon directory (2 would be a cursor)
    }
    let count = u16le(4)? as usize;
    if count == 0 || data.len() < 6 + count * 16 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for n in 0..count {
        let at = 6 + n * 16;
        let dim = |b: u8| if b == 0 { 256 } else { b as u32 };
        let entry = IcoEntry {
            width: dim(data[at]),
            height: dim(data[at + 1]),
            bit_count: u16le(at + 6)?,
            bytes: u32le(at + 8)?,
            offset: u32le(at + 12)?,
        };
        // Never hand directory fields to the native bitmap/PNG decoder.
        if entry.bytes > 0
            && entry.offset as usize >= 6 + count * 16
            && (entry.offset as usize).checked_add(entry.bytes as usize).is_some_and(|end| end <= data.len())
        {
            out.push(entry);
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Index of the entry to render at `px`: nearest size wins, with
/// upscaling penalised quadruple and the downscale penalty capped
/// at the target (so a 256 PNG entry still beats upscaling a much
/// smaller entry), then the deepest bit depth (a stored 0 counts
/// as 32, the PNG-entry convention), then directory order. Pure:
/// unit-tested below.
fn ico_pick(entries: &[IcoEntry], px: i32) -> Option<usize> {
    let target = px.max(1) as u32;
    entries
        .iter()
        .enumerate()
        .min_by_key(|(i, e)| {
            let size = e.width.max(e.height);
            let size_penalty = if size >= target {
                (size - target).min(target)
            } else {
                (target - size) * 4
            };
            let bits = if e.bit_count == 0 { 32 } else { e.bit_count.min(32) };
            (size_penalty, 32 - bits as u32, *i)
        })
        .map(|(i, _)| i)
}

/// The icon inside a .ico file at `px`, parsed and built by
/// ourselves (see the section comment), pixel-checked. The index a
/// location names for a .ico is meaningless (one directory per
/// file) and ignored. 0 when the file is not a usable .ico.
fn ico_icon_uncached(path: &str, px: i32) -> isize {
    use std::io::Read;
    const LIMIT: u64 = 16 * 1024 * 1024;
    let Ok(file) = std::fs::File::open(path) else { return 0 };
    let mut data = Vec::new();
    if file.take(LIMIT + 1).read_to_end(&mut data).is_err() || data.len() as u64 > LIMIT { return 0; }
    decode_ico(&data, px)
}

fn decode_ico(data: &[u8], px: i32) -> isize {
    let Some(mut entries) = ico_entries(data) else { return 0 };
    // Some PE decoders cannot read the preferred PNG frame. Try other
    // sizes in rank order, bounding work even for a malformed directory.
    for _ in 0..8 {
        let Some(pick) = ico_pick(&entries, px) else { break };
        let entry = entries.remove(pick);
        if entry.bytes < 12 { continue; }
        let bits = &data[entry.offset as usize..][..entry.bytes as usize];
        for size in [px, 0] {
            let icon = unsafe { CreateIconFromResourceEx(bits.as_ptr(), entry.bytes, 1, 0x0003_0000, size, size, LR_DEFAULTCOLOR) };
            let accepted = unsafe { accept(icon as isize, px) };
            if accepted != 0 { return accepted; }
        }
    }
    0
}

/// True when the file starts with an ICONDIR header, whatever its
/// name (a DefaultIcon may point at an extensionless .ico payload).
fn looks_like_ico(path: &str) -> bool {
    use std::io::Read;
    let mut head = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok_and(|()| head == [0, 0, 1, 0])
}

/// An icon resource out of the file a location names, at exactly
/// `px`, extracted by ourselves only (v0.7.13): a .ico file is
/// parsed by `ico_icon_uncached`, anything else is read straight
/// out of its PE resource directory. A negative `index` names a
/// resource id (imageres.dll,-109); a non-negative index is the
/// icon-group ordinal. Pixel-checked; 0 when nothing usable.
fn resource_uncached(path: &str, index: i32, px: i32) -> isize {
    if path.to_lowercase().ends_with(".ico") {
        return ico_icon_uncached(path, px);
    }
    let ic = direct_resource_uncached(path, index, px);
    if ic != 0 {
        return ic;
    }
    if looks_like_ico(path) {
        return ico_icon_uncached(path, px);
    }
    0
}

/// An icon resource out of a system exe/dll (shell32.dll, imageres.dll, Taskmgr.exe, ...),
/// read directly from its resources (v0.7.13: no shell icon services).
pub unsafe fn dll(path: &str, index: i32, px: i32) -> isize {
    cached(format!("dll:{}:{index}:{px}", path.to_lowercase()), || resource_uncached(path, index, px))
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
        GdiFlush();
        let mut sig = [0xFFFF_00FFu32; 256];
        sig.copy_from_slice(pixels);
        let changed = pixels.iter().filter(|&&p| painted(p)).count();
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
        if !painted(a[i]) && !painted(b[i]) {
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
/// resources by our own loaders (PE resource directory, or the
/// .ico parser for a .ico file). A generic placeholder result counts as "no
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
// Registry-driven generic icon resolution (v0.7.3, completed v0.7.13)
// ---------------------------------------------------------------------------
// File types are never hardcoded per extension: the registry decides
// where the icon lives, and we load/render it ourselves.
//   HKCU\...\Explorer\FileExts\<ext>\UserChoice ProgId
//   HKCR\<ext> (default) ProgID -> HKCR\<ProgID>\DefaultIcon
//     (HKCR\<ProgID>\CurVer hops to the versioned ProgID first)
//   HKCR\<ext>\DefaultIcon
//   HKCR\SystemFileAssociations\<ext>\DefaultIcon
//   PerceivedType -> HKCR\SystemFileAssociations\<perceived>\DefaultIcon
//   HKCR\Unknown\DefaultIcon (no extension / no association)
// Namespace / known-folder icons come from CLSID DefaultIcon keys
// (Explorer\CLSID first for desktop namespace items, then
// HKCR\CLSID); folder/drive icons from HKCR\Folder|Directory|Drive
// and Explorer\DriveIcons\<letter>, outranking the direct table.
// Per-file locations we parse ourselves: desktop.ini
// IconResource/IconFile+IconIndex, autorun.inf icon, .url
// IconFile/IconIndex (relative paths resolve against the folder /
// drive root / shortcut folder). Every extracted icon is
// pixel-checked with `accept`.

/// A registry string value, trimmed; None when missing or empty.
/// `name` "" reads the key's default value.
///
/// v0.7.16: HKCR is not assumed complete in PE. An HKCR path is
/// resolved by manually merging the classes hives, per-user
/// first (the order HKCR itself uses), then the 32-bit classes
/// view (PE tool registrations often live only there), and only
/// then HKCR as the system presents it. Design reference only
/// (no code copied): Wine shell32 classes.c HCR_GetDefaultIconW
/// (LGPL-2.1-or-later), GLib gcontenttype-win32.c two-hop lookup
/// (LGPL-2.1-or-later), ReactOS shell32 (GPL, design only).
fn reg_text(path: &str, name: &str) -> Option<String> {
    let clean = |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if let Some(sub) = path.strip_prefix(r"HKCR\") {
        for merged in [
            format!(r"HKCU\Software\Classes\{sub}"),
            format!(r"HKLM\Software\Classes\{sub}"),
            format!(r"HKLM\Software\Wow6432Node\Classes\{sub}"),
        ] {
            if let Some(v) = clean(crate::reg::get_text(&merged, name)) {
                return Some(v);
            }
        }
    }
    clean(crate::reg::get_text(path, name))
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

/// True for a fully qualified Windows path (drive or UNC).
fn is_absolute_win(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with("\\\\")
        || (b.len() >= 3 && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
}

/// Resolve a registry DefaultIcon path that is not absolute
/// (v0.7.13): a bare file name and a relative subpath are taken
/// from System32 (`shell32.dll`, `drivers\\x.dll`), a `System32\\`
/// subpath from the Windows folder, and a root-relative path from
/// the Windows folder (`\\System32\\shell32.dll`; a leading
/// `\\Windows\\` is not doubled). Pure apart from the SystemRoot
/// lookup: unit-tested below.
fn resolve_registry_path(path: &str) -> String {
    if is_absolute_win(path) {
        return path.to_string();
    }
    let lower = path.to_lowercase().replace('/', "\\");
    if let Some(rest) = lower.strip_prefix("\\windows\\") {
        return win_dir(&path[path.len() - rest.len()..]);
    }
    if lower.starts_with('\\') {
        return win_dir(path.trim_start_matches('\\'));
    }
    if lower.starts_with("system32\\") {
        return win_dir(path);
    }
    sys32(path)
}

/// Resolve a location path from desktop.ini / autorun.inf / .url:
/// absolute paths stand, relative paths resolve against `base_dir`
/// (the folder, drive root or shortcut folder carrying the file).
fn resolve_relative_to(path: &str, base_dir: &str) -> String {
    if is_absolute_win(path) {
        path.to_string()
    } else if base_dir.ends_with('\\') || base_dir.ends_with('/') {
        format!("{base_dir}{}", path.trim_start_matches(['\\', '/']))
    } else {
        format!("{base_dir}\\{path}")
    }
}

/// Split an icon-location value into its raw (file, index) without
/// resolving a relative file: "path,12", "path,-109" (negative =
/// resource id), "@path,-109" (indirect string form), quoted paths,
/// %VARS%, and "%1" (the file itself, resolved against
/// `self_path`). None when the value cannot name an icon file.
/// Pure apart from %VAR% expansion: unit-tested below.
fn parse_icon_location(value: &str, self_path: Option<&str>) -> Option<(String, i32)> {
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
    let path = expand_env(&path_part);
    if path == "%1" {
        return self_path.map(|p| (p.to_string(), index));
    }
    if path.is_empty() {
        return None;
    }
    Some((path, index))
}

/// Parse a registry DefaultIcon value into (file, index): the raw
/// location with a relative file resolved against System32 (see
/// `resolve_registry_path`). None when the value cannot name an
/// icon file.
fn parse_default_icon(value: &str, self_path: Option<&str>) -> Option<(String, i32)> {
    let (path, index) = parse_icon_location(value, self_path)?;
    Some((resolve_registry_path(&path), index))
}

/// True when `path` is our own core exe: a DefaultIcon pointing at
/// MICPE-Shell.exe is a seeded built-in ICO, not a system icon, and
/// is labelled Builtin so CI can tell the routes apart.
fn is_our_core_icon(path: &str) -> bool {
    std::path::Path::new(path).file_name().is_some_and(|n| n.eq_ignore_ascii_case("MICPE-Shell.exe"))
}

/// Extract + pixel-check the icon at a resolved (file, index)
/// location. A location naming our own core exe is a seeded
/// built-in ICO and labelled Builtin; anything else reached
/// through a registry/file location is labelled Registry.
fn icon_from_location(path: &str, index: i32, px: i32) -> (isize, IconSource) {
    if !std::path::Path::new(path).is_file() {
        return (0, IconSource::None);
    }
    let ic = resource_uncached(path, index, px);
    if ic == 0 {
        return (0, IconSource::None);
    }
    let src = if is_our_core_icon(path) { IconSource::Builtin } else { IconSource::Registry };
    reject_generic((ic, src))
}

/// Extract + pixel-check the icon a registry DefaultIcon value names.
fn icon_from_value(value: &str, px: i32, self_path: Option<&str>) -> (isize, IconSource) {
    match parse_default_icon(value, self_path) {
        Some((path, index)) => icon_from_location(&path, index, px),
        None => (0, IconSource::None),
    }
}

/// Extract + pixel-check the icon a desktop.ini / autorun.inf /
/// .url location value names, resolving a relative file against
/// `base_dir` instead of System32.
fn icon_from_value_at_base(value: &str, base_dir: &str, px: i32) -> (isize, IconSource) {
    match parse_icon_location(value, None) {
        Some((path, index)) => icon_from_location(&resolve_relative_to(&path, base_dir), index, px),
        None => (0, IconSource::None),
    }
}

/// Destroy `ic` and return 0 when it is the generic document/app
/// placeholder: a folder/drive/known-folder registration resolving
/// to the placeholder has no identity and must fall through to the
/// direct table (v0.7.13 order correction). The tuple form keeps
/// the (icon, source) shape of the registry helpers.
fn reject_generic(r: (isize, IconSource)) -> (isize, IconSource) {
    if r.0 != 0 && is_generic_icon(r.0) {
        unsafe { DestroyIcon(r.0 as _) };
        (0, IconSource::None)
    } else {
        r
    }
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

/// Decode an .ini-style location file (desktop.ini is often
/// UTF-16LE with BOM; autorun.inf / .url are usually ANSI/UTF-8).
/// Pure: unit-tested below.
fn decode_ini_bytes(data: &[u8]) -> String {
    if let Some(rest) = data.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = data.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
    // ANSI bytes map 1:1 through Latin-1 so a path survives even
    // when it is not valid UTF-8; valid UTF-8 is kept as UTF-8.
    match std::str::from_utf8(data) {
        Ok(t) => t.to_string(),
        Err(_) => data.iter().map(|&b| b as char).collect(),
    }
}

/// One `key=value` from an INI section (section and key matched
/// case-insensitively, `;` comments skipped). Pure: unit-tested.
fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_section = name.trim().eq_ignore_ascii_case(section);
            continue;
        }
        if in_section {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    let v = v.trim().trim_matches('"').trim().to_string();
                    if !v.is_empty() {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

/// Read a small location file (desktop.ini / autorun.inf / .url)
/// as text; None when missing or absurdly large.
fn read_ini_file(path: &std::path::Path) -> Option<String> {
    if std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > 1024 * 1024 {
        return None;
    }
    std::fs::read(path).ok().map(|d| decode_ini_bytes(&d))
}

/// A folder's custom icon from its desktop.ini (v0.7.13, parsed by
/// ourselves instead of asking the shell): [.ShellClassInfo]
/// IconResource=path,index, or the older IconFile= + IconIndex=.
/// Relative paths resolve against the folder.
fn desktop_ini_icon(folder: &str, px: i32) -> (isize, IconSource, String) {
    let ini = std::path::Path::new(folder).join("desktop.ini");
    let Some(text) = read_ini_file(&ini) else {
        return (0, IconSource::None, String::new());
    };
    if let Some(v) = ini_value(&text, ".ShellClassInfo", "IconResource") {
        let (ic, src) = icon_from_value_at_base(&v, folder, px);
        if ic != 0 {
            return (ic, src, format!("desktop.ini IconResource {v}"));
        }
    }
    if let Some(file) = ini_value(&text, ".ShellClassInfo", "IconFile") {
        let (file, inline_index) = match parse_icon_location(&file, None) {
            Some((f, i)) => (f, i),
            None => (file, 0),
        };
        let index = ini_value(&text, ".ShellClassInfo", "IconIndex")
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(inline_index);
        let path = resolve_relative_to(&file, folder);
        let (ic, src) = icon_from_location(&path, index, px);
        if ic != 0 {
            return (ic, src, format!("desktop.ini IconFile {file},{index}"));
        }
    }
    (0, IconSource::None, String::new())
}

/// A drive's custom icon from autorun.inf at its root (v0.7.13):
/// [autorun] icon=path[,index], relative to the drive root.
fn autorun_icon(drive_root: &str, px: i32) -> (isize, IconSource, String) {
    let ini = std::path::Path::new(drive_root).join("autorun.inf");
    let Some(text) = read_ini_file(&ini) else {
        return (0, IconSource::None, String::new());
    };
    match ini_value(&text, "autorun", "icon") {
        Some(v) => {
            let (ic, src) = icon_from_value_at_base(&v, drive_root, px);
            if ic != 0 {
                return (ic, src, format!("autorun.inf icon {v}"));
            }
            (0, IconSource::None, String::new())
        }
        None => (0, IconSource::None, String::new()),
    }
}

/// An Internet shortcut's custom icon (v0.7.13): [InternetShortcut]
/// IconFile= + IconIndex=, relative to the shortcut's folder.
fn url_icon(path: &str, px: i32) -> (isize, IconSource, String) {
    let Some(text) = read_ini_file(std::path::Path::new(path)) else {
        return (0, IconSource::None, String::new());
    };
    let Some(file) = ini_value(&text, "InternetShortcut", "IconFile") else {
        return (0, IconSource::None, String::new());
    };
    let (file, inline_index) = match parse_icon_location(&file, None) {
        Some((f, i)) => (f, i),
        None => (file, 0),
    };
    let index = ini_value(&text, "InternetShortcut", "IconIndex")
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(inline_index);
    let base = std::path::Path::new(path)
        .parent()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let resolved = resolve_relative_to(&file, &base);
    let (ic, src) = icon_from_location(&resolved, index, px);
    if ic != 0 {
        (ic, src, format!(".url IconFile {file},{index}"))
    } else {
        (0, IconSource::None, String::new())
    }
}

/// A ProgID's DefaultIcon, hopping through CurVer to the versioned
/// ProgID first (v0.7.13). The executable ProgIDs (exefile, dllfile,
/// ...) mean "%1": the file's own icon resource wins, exactly as
/// the shell resolves them; the registered generic icon is only
/// used when the file carries no usable icon of its own. A ProgID
/// without a DefaultIcon hops through its CLSID registration.
fn progid_icon(progid: &str, px: i32, self_path: Option<&str>) -> (isize, IconSource, String) {
    progid_icon_depth(progid, px, self_path, 0)
}

fn progid_icon_depth(progid: &str, px: i32, self_path: Option<&str>, depth: u32) -> (isize, IconSource, String) {
    // Versioned ProgIDs (Word.Document -> Word.Document.12): the
    // CurVer target's registration is authoritative (v0.7.13).
    if depth < 4 {
        if let Some(cur) = reg_text(&format!(r"HKCR\{progid}\CurVer"), "") {
            if !cur.eq_ignore_ascii_case(progid) {
                let r = progid_icon_depth(&cur, px, self_path, depth + 1);
                if r.0 != 0 {
                    return (r.0, r.1, format!(r"HKCR\{progid}\CurVer->{cur} {}", r.2));
                }
            }
        }
    }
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
/// UserChoice ProgID, then HKCR\<ext> ProgID (CurVer hops inside
/// `progid_icon`), then the direct extension DefaultIcon, then
/// SystemFileAssociations by extension, then by PerceivedType.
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
    // PerceivedType (v0.7.13): HKCR\<ext> (or the SystemFileAssociations
    // extension key) names a perceived type (image/audio/video/text/
    // compressed/system...) whose SystemFileAssociations DefaultIcon
    // is the type artwork.
    let perceived = reg_text(&format!(r"HKCR\{extd}"), "PerceivedType")
        .or_else(|| reg_text(&format!(r"HKCR\SystemFileAssociations\{extd}"), "PerceivedType"));
    if let Some(perceived) = perceived {
        let (ic, src) = registry_icon_at(
            &format!(r"HKCR\SystemFileAssociations\{perceived}\DefaultIcon"),
            "",
            px,
            Some(self_path),
        );
        if ic != 0 {
            return (ic, src, format!(r"PerceivedType {perceived} HKCR\SystemFileAssociations\{perceived}\DefaultIcon"));
        }
    }
    (0, IconSource::None, String::new())
}

/// The ProgID an extension resolves to (UserChoice first, then
/// HKCR\<ext>), lower-cased, "" when unassociated. Cached per
/// extension for the worker's type key. Never queried by paint.
fn progid_for_ext(ext: &str) -> String {
    static PROGIDS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let ext = ext.to_lowercase();
    if let Some(v) = lock(PROGIDS.get_or_init(|| Mutex::new(HashMap::new()))).get(&ext) {
        return v.clone();
    }
    let extd = format!(".{ext}");
    let progid = reg_text(
        &format!(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{extd}\UserChoice"),
        "ProgId",
    )
    .or_else(|| reg_text(&format!(r"HKCR\{extd}"), ""))
    .unwrap_or_default()
    .to_lowercase();
    lock(PROGIDS.get_or_init(|| Mutex::new(HashMap::new()))).insert(ext, progid.clone());
    progid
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
        "{031E4825-7B94-4DC3-B131-E946B44C8DD5}" => "gallery",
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
    use std::io::Read;
    const MAX_LINK: u64 = 4 * 1024 * 1024;
    let mut data = Vec::new();
    std::fs::File::open(path).ok()?.take(MAX_LINK + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > MAX_LINK { return None; }
    lnk_parse_bytes(path, &data)
}

fn lnk_parse_bytes(path: &str, data: &[u8]) -> Option<(Option<(String, i32)>, Option<String>)> {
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
        if !(0x1c..=li_size).contains(&li_hdr) { return None; }
        let info = data.get(li..li.checked_add(li_size)?)?;
        let ansi_at = |rel: usize| -> Option<String> {
            if rel < li_hdr { return None; }
            let bytes = info.get(rel..)?;
            let end = bytes.iter().position(|&b| b == 0)?;
            Some(decode_ini_bytes(&bytes[..end]))
        };
        let wide_at = |rel: usize| -> Option<String> {
            if rel < li_hdr { return None; }
            let mut units = Vec::new();
            for pair in info.get(rel..)?.chunks_exact(2) {
                let u = u16::from_le_bytes([pair[0], pair[1]]);
                if u == 0 {
                    return Some(String::from_utf16_lossy(&units));
                }
                units.push(u);
            }
            None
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
        // v0.7.13: known-name table / CLSID DefaultIcon only; an
        // unknown namespace item falls to the built-in file icon
        // (no shell icon service to ask).
        if let Some(name) = known_name_for_parsing(path, &low) {
            let (ic, src) = unsafe { known_with_source(name, px) };
            return (ic, src, format!("namespace {name}"));
        }
        if let Some(clsid) = extract_clsid(path) {
            let (ic, src) = reject_generic(clsid_icon(&clsid, None, px));
            if ic != 0 {
                return (ic, src, format!("CLSID {clsid} DefaultIcon"));
            }
        }
        return builtin_known("file", px);
    }
    let ext = std::path::Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    // The kind table is only the built-in fallback classifier now;
    // the route above it is registry-driven and generic.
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
        // v0.7.13 order: the drive's own custom locations first
        // (autorun.inf icon, Explorer\DriveIcons\<letter>), then
        // the direct drive-type resource, then HKCR\Drive, then
        // built-in. The class DefaultIcon sits after the type
        // table on purpose: it is the generic fixed-drive artwork
        // and must not cover the removable/network/CD identity.
        let (ic, src, d) = autorun_icon(path, px);
        if ic != 0 {
            return (ic, src, d);
        }
        if let Some(letter) = path.chars().next() {
            for root in ["HKCU", "HKLM"] {
                let (ic, src) = reject_generic(registry_icon_at(
                    &format!(r"{root}\Software\Microsoft\Windows\CurrentVersion\Explorer\DriveIcons\{letter}\DefaultIcon"),
                    "",
                    px,
                    None,
                ));
                if ic != 0 {
                    return (ic, src, format!(r"{root}\Explorer\DriveIcons\{letter}\DefaultIcon"));
                }
            }
        }
        let ic = drive_resource(path, px);
        if ic != 0 {
            return (ic, IconSource::System, "direct drive resource".into());
        }
        let (ic, src) = reject_generic(classes_icon("Drive", px));
        if ic != 0 {
            return (ic, src, r"HKCR\Drive\DefaultIcon".into());
        }
        return builtin_known("drive", px);
    }
    if std::path::Path::new(path).is_dir() {
        // v0.7.13 order: desktop.ini custom icon (parsed by
        // ourselves) -> Folder/Directory registry DefaultIcon ->
        // direct table (shell32 3 -> imageres -3) -> built-in.
        // The registry outranks the direct table so a customised
        // registration wins; blank/generic results fall through.
        let (ic, src, d) = desktop_ini_icon(path, px);
        if ic != 0 {
            return (ic, src, d);
        }
        for key in ["Folder", "Directory"] {
            let (ic, src) = reject_generic(classes_icon(key, px));
            if ic != 0 {
                return (ic, src, format!(r"HKCR\{key}\DefaultIcon"));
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
        return builtin_known("folder", px);
    }
    // Regular files (v0.7.13 order): shortcuts resolve their own
    // IconLocation/target first, .url its IconFile, then the
    // registry DefaultIcon chain (generic, per extension, extracted
    // by our own loaders), then the file's own exe/.ico resource,
    // then direct kind artwork, then HKCR\Unknown (no extension /
    // no association), then the built-in fallback.
    if ext == "lnk" {
        let (ic, src, d) = lnk_icon(path, px);
        if ic != 0 {
            return (ic, src, d);
        }
    }
    if ext == "url" {
        let (ic, src, d) = url_icon(path, px);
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
    let ic = kind_direct(kind, px);
    if ic != 0 {
        return (ic, IconSource::System, "direct kind resource".into());
    }
    let (ic, src) = classes_icon("Unknown", px);
    if ic != 0 {
        return (ic, src, r"HKCR\Unknown\DefaultIcon".into());
    }
    builtin_known(kind, px)
}

/// True when the current theme is dark: the unified
/// MICPEShellthemes.mic mode when set, else the style's light/dark
/// half. Drives the theme-aware built-in grey (v0.7.13) and the
/// theme dimension of the icon cache keys.
fn icon_dark() -> bool {
    match crate::style::mic_theme().mode {
        Some(dark) => dark,
        None => !crate::style::style().light(),
    }
}

fn theme_tag() -> &'static str {
    if icon_dark() { "dark" } else { "light" }
}

/// Cache key for `file(path, px)` (v0.7.13): ordinary files share
/// one resolution per extension + ProgID + size + theme (the icon
/// is a property of the type, not the file); per-file locations
/// stay per-path: namespace names, drive roots, folders
/// (desktop.ini), shortcuts, .url IconFile, and the %1 types whose
/// icon is the file's own resource (exe/dll/ico/cpl/scr/ocx/com/
/// msi and any extension resolving to an executable ProgID).
fn file_cache_key(path: &str, px: i32) -> String {
    let low = path.to_lowercase();
    let theme = theme_tag();
    if low.starts_with("shell:")
        || low.starts_with("::{")
        || is_drive_root(path)
        || std::path::Path::new(path).is_dir()
    {
        return format!("file:{low}:{px}:{theme}");
    }
    let ext = std::path::Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let progid = if ext.is_empty() { String::new() } else { progid_for_ext(&ext) };
    let per_path = matches!(
        ext.as_str(),
        "lnk" | "url" | "exe" | "dll" | "ico" | "cpl" | "scr" | "ocx" | "com" | "msi"
    ) || matches!(
        progid.as_str(),
        "exefile" | "dllfile" | "comfile" | "scrfile" | "cplfile" | "ocxfile"
    );
    if per_path {
        format!("file:{low}:{px}:{theme}")
    } else {
        format!("file-ext:.{ext}:{progid}:{px}:{theme}")
    }
}

/// The shell's icon for a real path (file, folder, drive root, exe, shell parsing name),
/// with where it came from.
pub unsafe fn file_with_source(path: &str, px: i32) -> (isize, IconSource) {
    let key = file_cache_key(path, px);
    let ext_keyed = key.starts_with("file-ext:");
    cached_with_source(key, || {
        let (ic, src, detail) = file_uncached(path, px);
        // The extension-dimension key does not name the file that
        // triggered the resolution; keep it in the log detail.
        if ext_keyed {
            (ic, src, format!("{detail} path={path}"))
        } else {
            (ic, src, detail)
        }
    })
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
    let key = request_key(path, px);
    lock(sources()).get(&key).copied()
}

/// A completed async result, including a negative lookup. No target I/O.
pub fn file_icon_cached(path: &str, px: i32) -> Option<isize> {
    cache_get(&request_key(path, px))
}

fn request_key(path: &str, px: i32) -> String {
    format!("file:{}:{px}:{}", path.to_lowercase(), theme_tag())
}

/// No target metadata, volume probing, registry lookups or resource mapping in paint.
fn placeholder_icon(path: &str, px: i32) -> isize {
    let low = path.to_lowercase();
    let kind = if is_drive_root(path) {
        "drive"
    } else if let Some(name) = known_name_for_parsing(path, &low) {
        name
    } else if path.ends_with(['\\', '/']) {
        "folder"
    } else {
        kind_for_ext(std::path::Path::new(&low).extension().and_then(|e| e.to_str()).unwrap_or(""))
    };
    builtin_known(kind, px).0
}

// ---------------------------------------------------------------------------
// icon-identity-503: official system chain, async + timeout + cache
// ---------------------------------------------------------------------------
// The common open dialog renders official icons in PE through
// SHGetFileInfo + SHGetImageList; our direct-read routes kept
// landing on fallbacks. That chain is now preferred, but it is the
// same chain that blocked the shell for minutes in run 350 when run
// synchronously, so it only ever runs on a worker thread, under a
// 1.5s timeout, with a 60s circuit breaker after a timeout. A hung
// call holds the single Shell slot until it returns, even after the
// breaker expires. Success is cached process-wide under the caller's key;
// failure/timeout leaves the direct-read/built-in result standing.

fn system_chain_breaker() -> &'static Mutex<Option<std::time::Instant>> {
    static B: OnceLock<Mutex<Option<std::time::Instant>>> = OnceLock::new();
    B.get_or_init(|| Mutex::new(None))
}

type GetImageList = unsafe extern "system" fn(i32, *const windows_sys::core::GUID, *mut *mut c_void) -> i32;

fn image_list_api() -> Option<GetImageList> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    static API: OnceLock<Option<GetImageList>> = OnceLock::new();
    *API.get_or_init(|| unsafe {
        // shell32 is already a required import. A slim build may not export
        // the image-list API even though SHGetFileInfo can return an HICON.
        let module = GetModuleHandleW(wide("shell32.dll").as_ptr());
        if module.is_null() { return None; }
        let function = GetProcAddress(module, c"SHGetImageList".as_ptr().cast())?;
        Some(std::mem::transmute::<_, GetImageList>(function))
    })
}

/// One SHGetFileInfo + SHGetImageList resolution. Worker threads
/// only: this can block inside the shell icon services in a slim
/// PE, which is exactly what `system_chain_timed` guards against.
/// `target` is a filesystem path or a shell parsing name
/// (`shell:...` / `::{CLSID}`, resolved through SHParseDisplayName
/// + SHGFI_PIDL, the namespace form the open dialog uses).
fn system_chain_icon(target: &str, px: i32, get_list: Option<GetImageList>) -> isize {
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, CoTaskMemFree, COINIT_APARTMENTTHREADED};
    unsafe {
        if CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) < 0 { return 0; }
        let low = target.to_lowercase();
        let w = wide(target);
        let mut sfi: SHFILEINFOW = std::mem::zeroed();
        let cb = std::mem::size_of::<SHFILEINFOW>() as u32;
        let mut pidl: *mut windows_sys::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
        let (item, flags) = if low.starts_with("shell:") || low.starts_with("::{") {
            if SHParseDisplayName(w.as_ptr(), std::ptr::null_mut(), &mut pidl, 0, std::ptr::null_mut()) != 0
                || pidl.is_null()
            {
                CoUninitialize();
                return 0;
            }
            (pidl as *const u16, SHGFI_PIDL)
        } else {
            (w.as_ptr(), 0)
        };
        let mut icon = 0;
        if let Some(api) = get_list
            && SHGetFileInfoW(item, 0, &mut sfi, cb, flags | SHGFI_SYSICONINDEX) != 0 && sfi.iIcon >= 0 {
            icon = list_icon(api, sfi.iIcon, px);
        }
        if icon == 0 {
            // Same timeout budget, no Shell calls on the paint thread.
            let size = if px <= 16 { SHGFI_SMALLICON } else { SHGFI_LARGEICON };
            sfi = std::mem::zeroed();
            if SHGetFileInfoW(item, 0, &mut sfi, cb, flags | SHGFI_ICON | size) != 0 {
                icon = sized_identity(sfi.hIcon as isize, px);
            }
        }
        if !pidl.is_null() { CoTaskMemFree(pidl as *const c_void); }
        CoUninitialize();
        icon
    }
}

fn list_icon(api: GetImageList, index: i32, px: i32) -> isize {
    unsafe {
        // SHIL_SMALL=16, SHIL_LARGE=32, SHIL_EXTRALARGE=48, SHIL_JUMBO=256.
        let shil: i32 = if px <= 16 {
            SHIL_SMALL as i32
        } else if px <= 32 {
            SHIL_LARGE as i32
        } else if px <= 48 {
            SHIL_EXTRALARGE as i32
        } else {
            SHIL_JUMBO as i32
        };
        // IID_IImageList {46EB5926-582E-4017-9FDF-E8998DAA0950};
        // windows-sys has no IImageList type, so call GetIcon
        // (vtable slot 10) and Release (slot 2) directly.
        let iid = windows_sys::core::GUID {
            data1: 0x46EB_5926,
            data2: 0x582E,
            data3: 0x4017,
            data4: [0x9F, 0xDF, 0xE8, 0x99, 0x8D, 0xAA, 0x09, 0x50],
        };
        let mut list: *mut c_void = std::ptr::null_mut();
        if api(shil, &iid, &mut list) != 0 || list.is_null() {
            return 0;
        }
        let vtbl = *(list as *const *const usize);
        let get_icon: unsafe extern "system" fn(*mut c_void, i32, u32, *mut isize) -> i32 =
            std::mem::transmute(*vtbl.add(10));
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            std::mem::transmute(*vtbl.add(2));
        let mut hicon: isize = 0;
        // ILD_TRANSPARENT = 1 (no overlay: shortcut arrows stay off).
        let hr = get_icon(list, index, 1, &mut hicon);
        release(list);
        if hr != 0 {
            if hicon != 0 { DestroyIcon(hicon as _); }
            return 0;
        }
        sized_identity(hicon, px)
    }
}

// Both Shell routes transfer ownership. A PNG-backed icon can paint
// correctly even when CopyImage produces a blank bitmap (see the CI gear
// fixture). DrawIconEx can scale the native handle in that case.
unsafe fn sized_identity(hicon: isize, px: i32) -> isize {
    if hicon == 0 { return 0; }
    unsafe {
        let sized = copy(hicon, px);
        let candidate = if sized != 0 {
            DestroyIcon(hicon as _);
            sized
        } else {
            accept(hicon, px)
        };
        if candidate != 0 && is_generic_icon(candidate) {
            DestroyIcon(candidate as _);
            return 0;
        }
        candidate
    }
}

fn deliver_chain_icon(tx: std::sync::mpsc::SyncSender<isize>, icon: isize) {
    if tx.send(icon).is_err() && icon != 0 {
        unsafe { DestroyIcon(icon as _); }
    }
}

/// `system_chain_icon` under the timeout + circuit breaker. None on
/// timeout/failure/breaker-open; the caller keeps its fallback.
/// Every outcome is logged (`icon system-chain ...`) so CI can
/// assert the chain ran without blocking the UI path.
fn system_chain_timed(target: &str, px: i32) -> Option<isize> {
    if icon_force_fallback() {
        return None;
    }
    {
        let b = lock(system_chain_breaker());
        if let Some(t) = *b {
            if t.elapsed() < std::time::Duration::from_secs(60) {
                return None;
            }
        }
    }
    // Rendezvous: a result arriving after timeout remains owned by the
    // worker. A permanently stuck Shell must not accumulate more workers.
    use std::sync::atomic::{AtomicBool, Ordering};
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    if ACTIVE.swap(true, Ordering::AcqRel) { return None; }
    let (tx, rx) = std::sync::mpsc::sync_channel::<isize>(0);
    let owned = target.to_string();
    if std::thread::Builder::new().spawn(move || {
        let ic = system_chain_icon(&owned, px, image_list_api());
        ACTIVE.store(false, Ordering::Release);
        deliver_chain_icon(tx, ic);
    }).is_err() {
        ACTIVE.store(false, Ordering::Release);
        return None;
    }
    let t0 = std::time::Instant::now();
    match rx.recv_timeout(std::time::Duration::from_millis(1500)) {
        Ok(ic) if ic != 0 => {
            icon_log(&format!(
                "icon system-chain ok target={target} px={px} ms={} pid={}",
                t0.elapsed().as_millis(),
                std::process::id()
            ));
            Some(ic)
        }
        Ok(_) => {
            icon_log(&format!(
                "icon system-chain miss target={target} px={px} ms={} pid={}",
                t0.elapsed().as_millis(),
                std::process::id()
            ));
            None
        }
        Err(_) => {
            *lock(system_chain_breaker()) = Some(std::time::Instant::now());
            icon_log(&format!(
                "icon system-chain timeout target={target} px={px} ms={} breaker=60s fallback=direct/builtin pid={}",
                t0.elapsed().as_millis(),
                std::process::id()
            ));
            None
        }
    }
}

/// Store a system-chain result under `key`, replacing any fallback
/// already cached there (the async upgrade path). Logs the same
/// `icon <key> source=...` line shape as `cached_with_source`.
fn cache_system_chain(key: &str, ic: isize, detail: String) {
    lock(cache()).insert(key.to_string(), ic);
    lock(sources()).insert(key.to_string(), IconSource::System);
    lock(details()).insert(key.to_string(), detail.clone());
    icon_log(&format!(
        "icon {key} source=system detail={detail} pid={} proc={}",
        std::process::id(),
        proc_tag()
    ));
}

/// Shell parsing name for a `known` place, for the async
/// system-chain upgrade. None: no official namespace identity to
/// ask for (settings/taskmgr keep their built-in identity).
fn known_parsing(name: &str) -> Option<&'static str> {
    Some(match name {
        "home" => "shell:Home",
        "gallery" => "shell:Gallery",
        "desktop" => "shell:Desktop",
        "downloads" => "shell:Downloads",
        "documents" => "shell:Personal",
        "pictures" => "shell:My Pictures",
        "music" => "shell:My Music",
        "videos" => "shell:My Video",
        "thispc" => "shell:MyComputerFolder",
        "recycle" | "recycle_full" => "shell:RecycleBinFolder",
        _ => return None,
    })
}

// Serialize resolution so a hung Shell opens the breaker before another
// request starts. try_send keeps even a full queue off the caller's wait path.
type IconJob = Box<dyn FnOnce() + Send>;

fn queue_icon(job: impl FnOnce() + Send + 'static) -> bool {
    use std::sync::mpsc::{SyncSender, sync_channel};
    static JOBS: OnceLock<Option<SyncSender<IconJob>>> = OnceLock::new();
    JOBS.get_or_init(|| {
        let (tx, rx) = sync_channel::<IconJob>(128);
        std::thread::Builder::new().name("icon-resolver".into()).spawn(move || {
            for job in rx { job(); }
        }).ok()?;
        Some(tx)
    }).as_ref().is_some_and(|tx| tx.try_send(Box::new(job)).is_ok())
}

type IconWaiter = (isize, u32, isize);

#[derive(Default)]
struct PendingIcons(HashMap<String, Vec<IconWaiter>>);

impl PendingIcons {
    fn watch(&mut self, key: &str, hwnd: isize, msg: u32, seq: isize) -> bool {
        let first = !self.0.contains_key(key);
        let waiters = self.0.entry(key.to_owned()).or_default();
        if hwnd != 0 && msg != 0 && !waiters.iter().any(|&(h, m, _)| (h, m) == (hwnd, msg)) {
            waiters.push((hwnd, msg, seq));
        }
        first
    }

    fn finish(&mut self, key: &str) -> Vec<IconWaiter> {
        self.0.remove(key).unwrap_or_default()
    }
}

/// Warm one `known` place through the system chain in the
/// background (once per cache key): the caller already returned the
/// direct/built-in icon, and a successful official result replaces
/// it in the cache for the next paint. Never blocks the caller.
fn warm_known_system_chain(name: &str, px: i32) {
    let Some(parsing) = known_parsing(name) else { return };
    if icon_force_fallback() {
        return;
    }
    let key = format!("known:{name}:{px}:{}", theme_tag());
    static WARMED: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    let warmed = WARMED.get_or_init(|| Mutex::new(std::collections::HashSet::new()));
    if !lock(warmed).insert(key.clone()) {
        return;
    }
    let retry_key = key.clone();
    if !queue_icon(move || {
        if let Some(ic) = system_chain_timed(parsing, px) {
            cache_system_chain(
                &key,
                ic,
                format!("shgetfileinfo {parsing} (async upgrade)"),
            );
        }
    }) {
        lock(warmed).remove(&retry_key);
    }
}

/// Borrow a process-owned icon immediately. Completion is signalled even
/// when the final fallback handle equals the placeholder. Repeated paints
/// subscribe just once per window; saturation leaves the next paint free to retry.
pub fn request_file_icon(path: &str, px: i32, hwnd: isize, msg: u32) -> isize {
    static PENDING: OnceLock<Mutex<PendingIcons>> = OnceLock::new();
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let pending = PENDING.get_or_init(|| Mutex::new(PendingIcons::default()));
    let key = request_key(path, px);
    if let Some(v) = cache_get(&key) {
        return v;
    }
    let placeholder = placeholder_icon(path, px);
    let mut requests = lock(pending);
    if let Some(v) = cache_get(&key) { return v; }
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) as isize;
    if !requests.watch(&key, hwnd, msg, seq) { return placeholder; }
    let owned_path = path.to_string();
    let alias = key.clone();
    if !queue_icon(move || {
        // Only the worker may stat the target or resolve a ProgID. Multiple
        // paths of one ordinary type share its resolved handle and extraction.
        let canonical = file_cache_key(&owned_path, px);
        let low = owned_path.to_lowercase();
        let icon = cache_get(&canonical).unwrap_or_else(|| {
            if !low.ends_with(".lnk") && !low.ends_with(".url") {
                if let Some(ic) = system_chain_timed(&owned_path, px) {
                    cache_system_chain(&canonical, ic, format!("shgetfileinfo path={owned_path}"));
                    return ic;
                }
            }
            unsafe { file_with_source(&owned_path, px) }.0
        });
        if alias != canonical {
            let mut src = lock(sources());
            let source = src.get(&canonical).copied().unwrap_or(IconSource::None);
            src.insert(alias.clone(), source);
            drop(src);
            lock(cache()).insert(alias.clone(), icon);
        }
        let waiters = lock(pending).finish(&alias);
        for (window, message, id) in waiters {
            unsafe { PostMessageW(window as _, message, icon as usize, id) };
        }
    }) {
        requests.finish(&key);
    }
    placeholder
}

/// System32\Taskmgr.exe is our own MICPE-TaskMgr behind PECMD's hard link (same size as the
/// sibling component), or missing: its icon would be our generic exe icon, not Task Manager's.
/// Hosted, the link points at the single host exe, so compare against the current exe instead.
fn taskmgr_native() -> Option<String> {
    let native = sys32("Taskmgr.exe");
    let native_len = std::fs::metadata(&native).ok()?.len();
    let ours = crate::sibling("MICPE-TaskMgr.exe");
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
    Some(path)
}

/// Fluent mask + tint for a `known`/`glyph_icon` name, when the 64-icon
/// mask set has an equivalent (MIT artwork, provenance in
/// `third_party/fluentui-system-icons/PROVENANCE.json`). Tints are
/// neutral: folder shapes in folder yellow, shortcuts in accent blue
/// (the mask shares the file shape; colour is the distinction, no
/// arrow overlay), the rest in a theme-aware grey (v0.7.13: #5A5A5A
/// on light surfaces, ~#B4B4B4 on dark - the light grey was only
/// 2.36:1 on the dark background). The known/glyph cache keys carry
/// the theme so a switch re-resolves. Names
/// with no mask equivalent (`network`, `language`, `regedit`) return
/// None and keep the system-resource / self-drawn chain below.
fn fluent_known(name: &str) -> Option<(u16, u32)> {
    use crate::fluent_index::*;
    let grey = if icon_dark() {
        crate::style::rgb(0xB4, 0xB4, 0xB4)
    } else {
        crate::style::rgb(0x5A, 0x5A, 0x5A)
    };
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
        "photo" | "personalization" | "theme" | "gallery" => (ICON_PHOTO, grey),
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

/// The system route for a `known` name (v0.7.13 order): registry
/// DefaultIcon registrations first for known folders, folder and
/// drive (a customised registration wins; blank/generic results
/// are rejected and fall through), then the direct imageres/
/// shell32 resource table, then genuine app exe icons
/// (explorer.exe / SystemSettings.exe / Taskmgr.exe, behind the
/// native-exe size guards so PE shims under those names never
/// yield generic icons). No stock icons, no SHGetFileInfo: every
/// stage is a registry location or a direct resource read, both
/// extracted by our own loaders. Returns (0, None, "") when the
/// system route has nothing usable; `known_with_source` then
/// takes the built-in Fluent mask / glyph, so no name ends blank.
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
        match name {
            // The registered value is imageres,-109 (the builder
            // seeds it), so registry-first keeps the -109 identity
            // while honouring a customised registration.
            "thispc" => or(
                reg(
                    reject_generic(clsid_icon("{20D04FE0-3AEA-1069-A2D8-08002B30309D}", None, px)),
                    "CLSID ThisPC DefaultIcon",
                ),
                sys(
                    first(dll(&imageres, -109, px), dll(&shell32, 15, px)),
                    "direct imageres -109 / shell32 15",
                ),
            ),
            "recycle" => or(
                reg(
                    reject_generic(clsid_icon("{645FF040-5081-101B-9F08-00AA002F954E}", Some("empty"), px)),
                    "CLSID RecycleBin DefaultIcon empty",
                ),
                sys(
                    first(dll(&imageres, -55, px), dll(&shell32, 32, px)),
                    "direct imageres -55 / shell32 32",
                ),
            ),
            "recycle_full" => or(
                reg(
                    reject_generic(clsid_icon("{645FF040-5081-101B-9F08-00AA002F954E}", Some("full"), px)),
                    "CLSID RecycleBin DefaultIcon full",
                ),
                sys(
                    first(dll(&imageres, -54, px), dll(&shell32, 33, px)),
                    "direct imageres -54 / shell32 33",
                ),
            ),
            "desktop" => or(
                reg(
                    reject_generic(clsid_icon("{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}", None, px)),
                    "CLSID Desktop DefaultIcon",
                ),
                or(
                    sys(dll(&imageres, -183, px), "direct imageres -183"),
                    sys(shell_folder("Desktop", px), "Desktop folder"),
                ),
            ),
            "downloads" => or(
                reg(
                    reject_generic(clsid_icon("{374DE290-123F-4565-9164-39C4925E467B}", None, px)),
                    "CLSID Downloads DefaultIcon",
                ),
                or(
                    sys(dll(&imageres, -184, px), "direct imageres -184"),
                    sys(shell_folder("Downloads", px), "Downloads folder"),
                ),
            ),
            "documents" => or(
                reg(
                    reject_generic(clsid_icon("{FDD39AD0-238F-46AF-9275-6C95439B08C1}", None, px)),
                    "CLSID Documents DefaultIcon",
                ),
                or(
                    sys(
                        first(dll(&shell32, -235, px), dll(&imageres, -112, px)),
                        "direct shell32 -235 / imageres -112",
                    ),
                    sys(shell_folder("Personal", px), "Documents folder"),
                ),
            ),
            "pictures" => or(
                reg(
                    reject_generic(clsid_icon("{33E28130-4E1E-4676-835A-98395C3BC3BB}", None, px)),
                    "CLSID Pictures DefaultIcon",
                ),
                or(
                    sys(dll(&imageres, -113, px), "direct imageres -113"),
                    sys(shell_folder("My Pictures", px), "Pictures folder"),
                ),
            ),
            "music" => or(
                reg(
                    reject_generic(clsid_icon("{4BD8D571-6D19-48D3-BE97-422220080E43}", None, px)),
                    "CLSID Music DefaultIcon",
                ),
                or(
                    sys(dll(&imageres, -108, px), "direct imageres -108"),
                    sys(shell_folder("My Music", px), "Music folder"),
                ),
            ),
            "videos" => or(
                reg(
                    reject_generic(clsid_icon("{18989B1D-99B5-455B-841C-AB7C74E4DDFC}", None, px)),
                    "CLSID Videos DefaultIcon",
                ),
                or(
                    sys(dll(&imageres, -189, px), "direct imageres -189"),
                    sys(shell_folder("My Video", px), "Videos folder"),
                ),
            ),
            // Home identity is the house (shell32.mun group 51380,
            // reached through direct_resource's SystemResources
            // candidate), never the UserFiles folder artwork the
            // CLSID registration / imageres -123 resolve to (503
            // field: nav Home was a plain yellow folder). No house
            // resource -> built-in Fluent home mask, still a house.
            "home" => sys(
                dll(&shell32, -51380, px),
                "direct shell32 -51380 (home house)",
            ),
            // Gallery (Win11 nav entry): neither the Libraries
            // CLSID registration nor imageres -1002 (the Documents
            // library folder) is the Gallery photo identity (503
            // field: nav Gallery was a library folder). No direct
            // system resource is known for it, so the built-in
            // Fluent photo mask carries the identity.
            "gallery" => (0, IconSource::None, String::new()),
            "folder" => or(
                reg(reject_generic(classes_icon("Folder", px)), r"HKCR\Folder\DefaultIcon"),
                or(
                    reg(reject_generic(classes_icon("Directory", px)), r"HKCR\Directory\DefaultIcon"),
                    sys(
                        first(dll(&shell32, 3, px), dll(&imageres, -3, px)),
                        "direct shell32 3 / imageres -3",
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
                reg(reject_generic(classes_icon("Drive", px)), r"HKCR\Drive\DefaultIcon"),
                sys(dll(&shell32, 8, px), "direct shell32 8"),
            ),
            // Settings identity (v0.7.13): the built-in Fluent gear
            // is first (in `known_with_source`), correct on every
            // build. This system route is only the next resort:
            // the imageres direct table (-67..-69; ids are not
            // stable across builds - on the Server 2022 CI runner
            // -67 is a page-with-gears document, not the gear),
            // then the genuine SystemSettings.exe app icon. The
            // Settings CLSID {60632754} DefaultIcon route stays
            // gone: on the runner it extracted a two-person
            // artwork, and a usable-but-wrong icon is worse than
            // the built-in gear.
            "settings" => or(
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
            "taskmgr" => match taskmgr_native() {
                Some(native) => sys(app_icon(&native, px), "native Taskmgr.exe"),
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
                first(dll(&imageres, -109, px), dll(&shell32, 16, px)),
                "direct imageres -109 / shell32 16",
            ),
            "sound" => sys(dll(&sys32("mmres.dll"), -3010, px), "direct mmres -3010"),
            "network" => or(
                reg(
                    reject_generic(clsid_icon("{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}", None, px)),
                    "CLSID Network DefaultIcon",
                ),
                sys(
                    first(
                        dll(&imageres, -25, px),
                        first(dll(&shell32, 18, px), dll(&shell32, 15, px)),
                    ),
                    "direct imageres -25 / shell32 18/15",
                ),
            ),
            "bluetooth" => sys(
                first(dll(&sys32("fsquirt.exe"), 0, px), dll(&shell32, 13, px)),
                "fsquirt.exe / shell32 13",
            ),
            "personalization" => sys(
                first(dll(&imageres, -113, px), dll(&imageres, -70, px)),
                "direct imageres -113/-70",
            ),
            "taskbar" => sys(
                first(dll(&imageres, -183, px), dll(&shell32, 3, px)),
                "direct imageres -183 / shell32 3",
            ),
            // About / language (v0.7.13): direct table first, then
            // the built-in route (Fluent info / globe glyph).
            "about" => sys(dll(&shell32, 24, px), "direct shell32 24"),
            "language" => sys(dll(&shell32, 14, px), "direct shell32 14"),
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
            "app" => sys(dll(&shell32, 2, px), "direct shell32 2"),
            "file" => or(
                sys(dll(&shell32, 0, px), "direct shell32 0"),
                reg(classes_icon("Unknown", px), r"HKCR\Unknown\DefaultIcon"),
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
/// originals, with where it came from. v0.7.13: registry DefaultIcon registrations and
/// direct imageres/shell32 resource reads (both extracted by our own loaders, no shell
/// icon services) are the default on every surface; the built-in Fluent mask is the
/// fallback when the system route returns nothing usable, and the self-drawn glyph is
/// the last resort. One exception: "settings" takes the built-in Fluent gear first -
/// the imageres gear id is not stable across builds, the built-in gear is correct on
/// all of them. MICPE_ICON_FORCE_FALLBACK=1 skips straight to the built-in route for
/// CI evidence. The cache key carries the theme (built-in greys are theme-aware).
pub unsafe fn known_with_source(name: &str, px: i32) -> (isize, IconSource) {
    // icon-identity-503: return the direct/built-in icon now, warm
    // the official system-chain icon in the background; a success
    // replaces the cache entry for the next paint.
    warm_known_system_chain(name, px);
    cached_with_source(format!("known:{name}:{px}:{}", theme_tag()), || {
        if icon_force_fallback() {
            let (ic, src, d) = builtin_known(name, px);
            return (ic, src, format!("forced-fallback {d}"));
        }
        if name == "settings" {
            let (ic, src, d) = builtin_known(name, px);
            if ic != 0 {
                return (ic, src, format!("builtin gear first {d}"));
            }
        }
        let (ic, src, d) = system_known(name, px);
        if ic != 0 {
            return (ic, src, d);
        }
        builtin_known(name, px)
    })
}

/// `known_with_source` plus the resolution detail string (the
/// same text the `icon known:... detail=...` log line carries).
/// v0.7.14: the explorer nav pane needs it to tell a seeded
/// built-in identity ICO (source=builtin, detail names the CLSID
/// registration - a real identity icon that must draw) from the
/// Fluent-mask fallback (source=builtin, detail="fluent-mask" -
/// the tinted-mask route draws that one better).
pub unsafe fn known_with_source_detail(name: &str, px: i32) -> (isize, IconSource, String) {
    let (ic, src) = unsafe { known_with_source(name, px) };
    let key = format!("known:{name}:{px}:{}", theme_tag());
    let detail = lock(details()).get(&key).cloned().unwrap_or_default();
    (ic, src, detail)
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
/// the named icon chain (`known_with_source(name, 32/16)`, so the
/// resolution is logged once per size and theme as
/// `icon known:<name>:<px>:<light|dark> source=...` for CI). The taskbar and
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
        // No stock-icon fallback (v0.7.13): the caller's built-in
        // Fluent folder covers a missing known-folder path.
        0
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
    cached(format!("glyph:{name}:{px}:{}", theme_tag()), || glyph_uncached(name, px))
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
            // Light outline (v0.7.13): the near-black body vanished
            // into dark surfaces with only a dark-grey edge.
            rect(4, 6, 28, 26, rgb(32, 32, 32), rgb(200, 200, 200));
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

/// Draws `icon` (from file/dll/known) into the square at (x, y) of side `px`. False when there is none.
pub unsafe fn draw(dc: isize, icon: isize, x: i32, y: i32, px: i32) -> bool {
    if icon == 0 {
        return false;
    }
    unsafe { DrawIconEx(dc as _, x, y, icon as _, px, px, 0, std::ptr::null_mut(), DI_NORMAL) != 0 }
}

/// Contrast recolour for monochrome glyph icons (design ref: WinRust
/// icon-contrast handling, MIT/Apache; implementation ours).
/// `pixels` is premultiplied BGRA. A mostly-monochrome icon whose mean
/// luminance would vanish against the background implied by `fg`
/// (a COLORREF: dark fg = light background and vice versa) is recoloured
/// to `fg`, alpha preserved. Colourful artwork is left alone, and a
/// small strongly-red badge (<=30% of visible pixels) keeps its colour.
/// Returns true when pixels changed.
pub fn contrast_recolor_bgra(pixels: &mut [u8], fg: u32) -> bool {
    let (fr, fg_g, fb) = ((fg & 0xFF) as u32, ((fg >> 8) & 0xFF) as u32, ((fg >> 16) & 0xFF) as u32);
    let fg_luma = (fr * 299 + fg_g * 587 + fb * 114) / 1000;
    let (mut visible, mut colourful, mut red, mut luma_sum) = (0u64, 0u64, 0u64, 0u64);
    for p in pixels.chunks_exact(4) {
        let a = p[3] as u32;
        if a <= 16 {
            continue;
        }
        visible += 1;
        let (b, g, r) = (p[0] as u32 * 255 / a, p[1] as u32 * 255 / a, p[2] as u32 * 255 / a);
        if r.max(g).max(b) - r.min(g).min(b) > 56 {
            colourful += 1;
        }
        if r > 140 && r > g + 60 && r > b + 60 {
            red += 1;
        }
        luma_sum += ((r * 299 + g * 587 + b * 114) / 1000) as u64;
    }
    if visible == 0 || colourful * 100 > visible * 35 {
        return false; // blank, or a colour logo: never recolour
    }
    let mean = luma_sum / visible;
    // Already contrasts with the background fg implies: leave it.
    if (fg_luma < 128 && mean < 115) || (fg_luma >= 128 && mean > 140) {
        return false;
    }
    let keep_red = red * 100 <= visible * 30;
    for p in pixels.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a <= 16 {
            continue;
        }
        let (b, g, r) = (p[0] as u32 * 255 / a, p[1] as u32 * 255 / a, p[2] as u32 * 255 / a);
        if keep_red && r > 140 && r > g + 60 && r > b + 60 {
            continue;
        }
        p[0] = (fb * a / 255) as u8;
        p[1] = (fg_g * a / 255) as u8;
        p[2] = (fr * a / 255) as u8;
    }
    true
}

/// Like `draw`, but monochrome glyphs that would vanish against the
/// theme are recoloured to `fg` (COLORREF) first. Falls back to plain
/// `draw` when the off-screen render is unavailable.
pub unsafe fn draw_contrast(dc: isize, icon: isize, x: i32, y: i32, px: i32, fg: u32) -> bool {
    if icon == 0 || px <= 0 {
        return false;
    }
    unsafe {
        let mem = CreateCompatibleDC(dc as _);
        if mem.is_null() {
            return draw(dc, icon, x, y, px);
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = px;
        bmi.bmiHeader.biHeight = -px;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(mem);
            return draw(dc, icon, x, y, px);
        }
        let old = SelectObject(mem, bmp as _);
        std::ptr::write_bytes(bits as *mut u8, 0, (px * px * 4) as usize);
        let drawn = DrawIconEx(mem, 0, 0, icon as _, px, px, 0, std::ptr::null_mut(), DI_NORMAL) != 0;
        let mut ok = false;
        if drawn {
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (px * px * 4) as usize);
            contrast_recolor_bgra(pixels, fg);
            let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            ok = AlphaBlend(dc as _, x, y, px, px, mem, 0, 0, px, px, bf) != 0;
        }
        SelectObject(mem, old);
        DeleteObject(bmp as _);
        DeleteDC(mem);
        ok || draw(dc, icon, x, y, px)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ico_bytes(entries: &[(u8, u8, u16, u32)]) -> Vec<u8> {
        // (width byte, height byte, bit count, payload bytes) per entry
        let mut data = vec![0u8, 0, 1, 0, entries.len() as u8, 0];
        let mut offset = 6 + entries.len() * 16;
        for &(w, h, bits, bytes) in entries {
            data.extend_from_slice(&[w, h, 0, 0]);
            data.extend_from_slice(&1u16.to_le_bytes()); // planes
            data.extend_from_slice(&bits.to_le_bytes());
            data.extend_from_slice(&bytes.to_le_bytes());
            data.extend_from_slice(&(offset as u32).to_le_bytes());
            offset += bytes as usize;
        }
        data.resize(offset, 0xAB);
        data
    }

    #[test]
    fn ico_directory_parses_and_widens_256() {
        let data = ico_bytes(&[(16, 16, 32, 100), (0, 0, 32, 200), (48, 48, 8, 50)]);
        let entries = ico_entries(&data).expect("valid ico");
        assert_eq!(entries.len(), 3);
        assert_eq!((entries[1].width, entries[1].height), (256, 256));
        assert_eq!(entries[2].bit_count, 8);
        assert_eq!(entries[0].offset, 6 + 3 * 16);
    }

    #[test]
    fn ico_rejects_non_icons_and_truncation() {
        assert!(ico_entries(&[]).is_none());
        assert!(ico_entries(&[0, 0, 2, 0, 1, 0]).is_none()); // cursor type
        assert!(ico_entries(&[1, 0, 1, 0, 1, 0]).is_none()); // reserved != 0
        let mut data = ico_bytes(&[(32, 32, 32, 100)]);
        data.truncate(10); // directory itself truncated
        assert!(ico_entries(&data).is_none());
        let mut data = ico_bytes(&[(32, 32, 32, 100)]);
        data.truncate(6 + 16 + 10); // payload beyond EOF: entry dropped
        assert!(ico_entries(&data).is_none());
    }

    #[test]
    fn ico_never_decodes_directory_bytes_as_a_frame() {
        let mut data = ico_bytes(&[(32, 32, 32, 40), (48, 48, 32, 40)]);
        data[18..22].copy_from_slice(&6u32.to_le_bytes());
        let frames = ico_entries(&data).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].width, 48);
    }

    #[test]
    fn ico_uses_another_size_when_the_preferred_frame_is_truncated() {
        let mut data = include_bytes!("../../shell-core/res/micpe-icons/settings.ico").to_vec();
        let entries = ico_entries(&data).unwrap();
        let pick = ico_pick(&entries, 32).unwrap();
        let size = 6 + pick * 16 + 8;
        data[size..size + 4].copy_from_slice(&4u32.to_le_bytes());
        let icon = decode_ico(&data, 32);
        assert_ne!(icon, 0);
        unsafe { DestroyIcon(icon as _); }
    }

    #[test]
    fn shell_returns_a_real_icon_without_the_image_list_export() {
        let exe = format!(r"{}\explorer.exe", std::env::var("SystemRoot").unwrap());
        let icon = system_chain_icon(&exe, 32, None);
        assert_ne!(icon, 0, "SHGFI_ICON must work on the Windows runner without SHGetImageList");
        unsafe { DestroyIcon(icon as _); }
    }

    #[test]
    fn late_shell_result_is_released_after_the_receiver_timed_out() {
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        assert_eq!(rx.recv_timeout(std::time::Duration::ZERO), Err(std::sync::mpsc::RecvTimeoutError::Timeout));
        drop(rx);
        let icon = decode_ico(include_bytes!("../../shell-core/res/micpe-icons/settings.ico"), 32);
        assert_ne!(icon, 0);
        deliver_chain_icon(tx, icon);
        assert!(!unsafe { usable(icon, 32) }, "worker leaked the late HICON");
    }

    #[test]
    fn ico_pick_prefers_smallest_sufficient_then_depth() {
        let data = ico_bytes(&[(16, 16, 32, 10), (32, 32, 8, 10), (32, 32, 32, 10), (0, 0, 32, 10)]);
        let entries = ico_entries(&data).unwrap();
        assert_eq!(ico_pick(&entries, 16), Some(0)); // exact
        assert_eq!(ico_pick(&entries, 32), Some(2)); // exact size, deeper bits
        assert_eq!(ico_pick(&entries, 20), Some(2)); // downscale 32 beats upscale 16
        assert_eq!(ico_pick(&entries, 48), Some(3)); // only 256 is not below target
        assert_eq!(ico_pick(&entries, 256), Some(3));
    }

    #[test]
    fn malformed_linkinfo_offsets_do_not_hide_a_valid_icon_location() {
        let mut data = vec![0; 76 + 28];
        data[0] = 76;
        data[20] = 0x42; // LinkInfo + ANSI IconLocation
        data[76] = 28;
        data[80] = 28;
        data[92..96].copy_from_slice(&u32::MAX.to_le_bytes());
        data.extend_from_slice(b"\x05\x00a.ico");
        let (location, target) = lnk_parse_bytes("tool.lnk", &data).unwrap();
        assert_eq!(location, Some(("a.ico".into(), 0)));
        assert_eq!(target, None);
        data[76] = 255;
        assert!(lnk_parse_bytes("tool.lnk", &data).is_none());
    }

    #[test]
    fn default_icon_locations_parse() {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        assert_eq!(
            parse_default_icon(r"C:\Windows\System32\imageres.dll,-109", None),
            Some((r"C:\Windows\System32\imageres.dll".into(), -109))
        );
        assert_eq!(
            parse_default_icon(r"@C:\Windows\System32\shell32.dll,3", None),
            Some((r"C:\Windows\System32\shell32.dll".into(), 3))
        );
        assert_eq!(
            parse_default_icon(r#""C:\Program Files\App\app.exe",2"#, None),
            Some((r"C:\Program Files\App\app.exe".into(), 2))
        );
        // Bare name and relative subpath resolve against System32.
        assert_eq!(
            parse_default_icon("shell32.dll,3", None),
            Some((format!(r"{root}\System32\shell32.dll"), 3))
        );
        assert_eq!(
            parse_default_icon(r"drivers\custom.dll,1", None),
            Some((format!(r"{root}\System32\drivers\custom.dll"), 1))
        );
        // A System32\ subpath and root-relative forms resolve
        // against the Windows folder, without doubling.
        assert_eq!(
            parse_default_icon(r"System32\shell32.dll,3", None),
            Some((format!(r"{root}\System32\shell32.dll"), 3))
        );
        assert_eq!(
            parse_default_icon(r"\System32\shell32.dll,3", None),
            Some((format!(r"{root}\System32\shell32.dll"), 3))
        );
        assert_eq!(
            parse_default_icon(r"\Windows\System32\shell32.dll,3", None),
            Some((format!(r"{root}\System32\shell32.dll"), 3))
        );
        // %1 is the file itself; without a self path it names nothing.
        assert_eq!(parse_default_icon("%1", Some(r"D:\a\b.exe")), Some((r"D:\a\b.exe".into(), 0)));
        assert_eq!(parse_default_icon("%1", None), None);
        assert_eq!(parse_default_icon("", None), None);
        // A .ico location keeps its path (the parser ignores index).
        assert_eq!(
            parse_default_icon(r"D:\icons\app.ico,0", None),
            Some((r"D:\icons\app.ico".into(), 0))
        );
    }

    #[test]
    fn ini_locations_parse() {
        let desktop = "[.ShellClassInfo]\nIconResource=icons\\folder.ico,0\n";
        assert_eq!(ini_value(desktop, ".ShellClassInfo", "IconResource").as_deref(), Some(r"icons\folder.ico,0"));
        let autorun = "[autorun]\n; comment\nicon=setup.ico\n";
        assert_eq!(ini_value(autorun, "autorun", "icon").as_deref(), Some("setup.ico"));
        let url = "[InternetShortcut]\nURL=https://example.invalid/\nIconFile=C:\\icons\\site.ico\nIconIndex=2\n";
        assert_eq!(ini_value(url, "InternetShortcut", "IconIndex").as_deref(), Some("2"));
        assert_eq!(ini_value(url, "InternetShortcut", "Missing"), None);
        assert_eq!(ini_value(url, "Other", "IconFile"), None);
        // UTF-16LE desktop.ini decodes.
        let text = "[.ShellClassInfo]\r\nIconFile=a.ico\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(text.encode_utf16().flat_map(|u| u.to_le_bytes()));
        assert_eq!(ini_value(&decode_ini_bytes(&bytes), ".ShellClassInfo", "IconFile").as_deref(), Some("a.ico"));
        // Relative locations resolve against their base folder.
        assert_eq!(resolve_relative_to(r"icons\a.ico", r"D:\folder"), r"D:\folder\icons\a.ico");
        assert_eq!(resolve_relative_to(r"C:\x\a.ico", r"D:\folder"), r"C:\x\a.ico");
        assert_eq!(resolve_relative_to("a.ico", r"E:\"), r"E:\a.ico");
    }

    #[test]
    fn duplicate_paints_share_one_job_and_notify_each_window_once() {
        let mut pending = PendingIcons::default();
        assert!(pending.watch("first", 1, 9, 1));
        assert!(!pending.watch("first", 1, 9, 2));
        assert!(!pending.watch("first", 2, 9, 3));
        assert_eq!(pending.finish("first"), [(1, 9, 1), (2, 9, 3)]);
        assert!(pending.watch("first", 0, 0, 4));
        assert!(pending.finish("first").is_empty());
    }

    #[test]
    fn signature_ignores_alpha_only_writes_outside_the_mask() {
        let mut mask = [0x00FF_00FF; 256];
        assert!(!signature_match(&mask, &mask), "untouched RGB has no identity");
        mask[..48].fill(0x0000_0000);
        assert!(signature_match(&mask, &mask), "legacy AND/XOR mask still draws");
        let mut other = mask;
        other[..48].fill(0x00FF_FFFF);
        assert!(!signature_match(&mask, &other));
    }

    #[test]
    fn contrast_recolor_cases() {
        let dark_fg = 27u32 | 27 << 8 | 27 << 16;
        let light_fg = 255u32 | 255 << 8 | 255 << 16;
        // White glyph on a light theme vanishes: recoloured dark.
        let mut px = vec![255, 255, 255, 255].repeat(16);
        assert!(contrast_recolor_bgra(&mut px, dark_fg));
        assert_eq!(&px[..4], &[27, 27, 27, 255]);
        // White glyph on a dark theme already contrasts: untouched.
        let mut px = vec![255, 255, 255, 255].repeat(16);
        assert!(!contrast_recolor_bgra(&mut px, light_fg));
        // Colourful logo: never recoloured.
        let mut px = vec![200, 30, 30, 255, 30, 200, 30, 255, 30, 30, 200, 255, 200, 200, 30, 255].repeat(4);
        assert!(!contrast_recolor_bgra(&mut px, dark_fg));
        // White glyph + small red badge: glyph recolours, badge stays.
        let mut px = vec![255, 255, 255, 255].repeat(15);
        px.extend_from_slice(&[30, 30, 220, 255]);
        assert!(contrast_recolor_bgra(&mut px, dark_fg));
        assert_eq!(&px[60..64], &[30, 30, 220, 255]);
        // Blank: no-op.
        let mut px = vec![0u8; 64];
        assert!(!contrast_recolor_bgra(&mut px, dark_fg));
    }
}
