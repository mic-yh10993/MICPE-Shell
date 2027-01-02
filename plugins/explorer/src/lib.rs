//! MICPE-Explorer — the Win11-style file window (WinRust shell layer).
//!
//! Layering (user decision 2026-12-14): the C++ shell core is the base
//! (namespace, context-menu chain, ShellExecuteEx open chain, desktop,
//! tray, seeding); this Rust component is the shell surface — a Win11
//! file window that implements IShellBrowser and hosts the system
//! IShellView. The base launches this window through the open chain;
//! it is the only file window (2027-01-02: no native/classic host
//! fallback -- a launch failure only logs and opens nothing).
//! GPL-3.0-or-later; layout numbers follow the Win11 23H2
//! metrics table in the round notes (Microsoft Learn / measured).

#![allow(non_snake_case)]

pub mod browser;
pub mod chrome;
pub mod commands;
pub mod fileops;
pub mod menu;

pub use winrust_common::wide;
use winrust_common::style::mix;
use std::ptr::null_mut;

use windows::Win32::Foundation::HWND as WHWND;
use windows::Win32::UI::Shell::{IShellBrowser, IShellFolder, IShellView};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Com::CoTaskMemAlloc;
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemServices::{SS_CENTERIMAGE, SS_LEFT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F5, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::Shell::Common::*;
use windows_sys::Win32::UI::Controls::{LVM_GETVIEW, LVM_GETCOUNTPERPAGE};
use windows_sys::Win32::UI::Controls::{EM_GETMARGINS, EM_SETSEL, INITCOMMONCONTROLSEX, InitCommonControlsEx, ICC_LISTVIEW_CLASSES, ICC_STANDARD_CLASSES, LVHITTESTINFO, LVITEMW, LVIF_TEXT, LVIR_BOUNDS, LVIR_LABEL, LVIS_SELECTED, LVNI_SELECTED, LVM_GETEDITCONTROL, LVM_GETHEADER, LVM_GETITEMRECT, LVM_GETITEMSTATE, LVM_GETITEMTEXTW, LVM_GETNEXTITEM, LVM_HITTEST, TTM_POP, TTM_SETDELAYTIME, TTM_SETMAXTIPWIDTH, TTDT_INITIAL, WM_MOUSELEAVE};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

/// Crash evidence (v0.7.6): panics and guarded context-menu
/// failures land in %TEMP%\micpe-crash.log with the fault site, so
/// a field crash leaves a module/line trail instead of silence.
/// The open log gets a `crash` line too (CI asserts its absence).
pub fn crash_log(msg: &str) {
    use std::io::Write;
    let dir = std::env::var_os("TEMP").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = dir.join("micpe-crash.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "rust-explorer crash: {msg}");
    }
    log(&format!("crash {msg}"));
}

pub fn log(msg: &str) {
    use std::io::Write;
    let dir = std::env::var_os("TEMP").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = dir.join("micpe-open.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "rust-explorer: {msg}");
    }
}

/// Owned absolute PIDL (CoTaskMem). Frees on drop.
pub struct Pidl(pub *mut ITEMIDLIST);

impl Pidl {
    pub unsafe fn from_raw(p: *mut ITEMIDLIST) -> Option<Pidl> {
        if p.is_null() { None } else { Some(Pidl(p)) }
    }
    pub fn clone_pidl(&self) -> Option<Pidl> {
        unsafe { Pidl::from_raw(ILClone(self.0)) }
    }
    pub fn as_ptr(&self) -> *mut ITEMIDLIST { self.0 }
    pub fn size(&self) -> usize {
        unsafe { ILGetSize(self.0) as usize }
    }
    pub fn to_hex(&self) -> String {
        let bytes = unsafe { std::slice::from_raw_parts(self.0 as *const u8, self.size()) };
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
    pub fn from_hex(hex: &str) -> Option<Pidl> {
        if hex.len() % 2 != 0 || hex.is_empty() { return None; }
        let mut bytes = Vec::with_capacity(hex.len() / 2);
        let hb = hex.as_bytes();
        for i in (0..hb.len()).step_by(2) {
            let hi = (hb[i] as char).to_digit(16)?;
            let lo = (hb[i + 1] as char).to_digit(16)?;
            bytes.push(((hi << 4) | lo) as u8);
        }
        unsafe {
            let mem = CoTaskMemAlloc(bytes.len()) as *mut u8;
            if mem.is_null() { return None; }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), mem, bytes.len());
            Pidl::from_raw(mem as *mut ITEMIDLIST)
        }
    }
    pub fn name(&self, kind: SIGDN) -> String {
        unsafe {
            let mut psz: *mut u16 = null_mut();
            if SHGetNameFromIDList(self.0, kind, &mut psz) == 0 && !psz.is_null() {
                let mut len = 0usize;
                while *psz.add(len) != 0 { len += 1; }
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(psz, len));
                windows_sys::Win32::System::Com::CoTaskMemFree(psz as *const _);
                s
            } else {
                String::new()
            }
        }
    }
    /// v0.7.8: direct CLSID recognition from the PIDL bytes. The
    /// first SHITEMID of a desktop-level namespace PIDL carries the
    /// folder's CLSID in GUID binary layout; matching it against
    /// the known table needs no shell call at all — in particular
    /// no GetAttributesOf, whose drive-item queries can block on
    /// volume/network probing (the desktop This PC no-reaction
    /// field failure). Returns the stable known name ("thispc",
    /// "recycle", ...) when the PIDL is exactly that namespace
    /// root (a single item), None otherwise.
    pub fn known_clsid(&self) -> Option<&'static str> {
        let size = self.size();
        if size < 2 + 16 {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(self.0 as *const u8, size) };
        let cb = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
        if cb < 2 + 16 || cb > size {
            return None;
        }
        // exactly one item: the terminator follows immediately
        if cb + 2 != size {
            return None;
        }
        let item = &bytes[2..cb];
        for (name, clsid) in winrust_common::desktop::KNOWN_CLSIDS {
            if let Some(guid) = winrust_common::desktop::guid_bytes(clsid) {
                if item.windows(16).any(|w| w == guid) {
                    return Some(name);
                }
            }
        }
        None
    }
    pub fn is_my_computer(&self) -> bool {
        self.known_clsid() == Some("thispc")
    }
    /// v0.7.1: our own Chinese name for the well-known shell folders
    /// whose display name would otherwise follow the image language
    /// (This PC / Recycle Bin / Network). Breadcrumb segments and the
    /// window title use this so the own UI stays Chinese on any
    /// image; drive volume labels and folder names remain system data.
    /// v0.7.8: decided from the PIDL bytes (known_clsid), no
    /// SHParseDisplayName round-trips on the title/crumb path.
    pub fn own_name(&self) -> Option<&'static str> {
        match self.known_clsid() {
            Some("thispc") => Some("此电脑"),
            Some("recycle") => Some("回收站"),
            Some("network") => Some("网络"),
            _ => None,
        }
    }
    /// Folder or file, decided without shell attribute queries:
    /// a known namespace root is a folder; a filesystem path is a
    /// folder when it is a directory; a namespace parsing name
    /// ("::{CLSID}") is a folder; anything else with a path is a
    /// file. Unknown namespace PIDLs (no path, no known CLSID, no
    /// parsing CLSID) report folder=true so the caller routes them
    /// through navigation/new-window, whose BindToObject failure is
    /// logged — never a silent GetAttributesOf block.
    pub fn is_folder_like(&self) -> bool {
        if self.known_clsid().is_some() {
            return true;
        }
        let path = self.file_path();
        if !path.is_empty() {
            return std::path::Path::new(&path).is_dir();
        }
        let parsing = self.name(SIGDN_DESKTOPABSOLUTEPARSING);
        if parsing.starts_with("::{") || parsing.starts_with("shell:") {
            return true;
        }
        log(&format!("is_folder_like unknown pidl parsing='{parsing}' -> folder route"));
        true
    }
    pub fn file_path(&self) -> String {
        unsafe {
            let mut buf = [0u16; MAX_PATH as usize];
            if SHGetPathFromIDListW(self.0, buf.as_mut_ptr()) != 0 {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                String::from_utf16_lossy(&buf[..len])
            } else {
                String::new()
            }
        }
    }
}

impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { ILFree(self.0) }
    }
}

pub fn pidl_from_parsing(parsing: &str) -> Option<Pidl> {
    unsafe {
        let mut p: *mut ITEMIDLIST = null_mut();
        if SHParseDisplayName(wide(parsing).as_ptr(), null_mut(), &mut p, 0, null_mut()) == 0 {
            Pidl::from_raw(p)
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// theme (from the shared WinRust palette)
// ---------------------------------------------------------------------------
#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub bg: u32,
    pub view_bg: u32,
    pub field_bg: u32,
    pub text: u32,
    pub text2: u32,
    pub border: u32,
    pub hover: u32,
    pub pressed: u32,
    pub sel_bg: u32,
    pub accent: u32,
    /// Accent derived for glyphs on a themed surface (lightened
    /// on dark, see style::accent_glyph_color); fills and
    /// selection bars keep `accent` itself.
    pub accent_glyph: u32,
    pub glyph: u32,
}

pub fn load_theme() -> Theme {
    let p = winrust_common::style::pal();
    let light = winrust_common::style::style().light();
    Theme {
        dark: !light,
        bg: p.bg,
        // v0.7.12: three-layer surfaces like the reference UI
        // (chrome / content / input): dark content sits below the
        // chrome, fields above it; derived from the user palette
        // so custom styles keep their hue.
        view_bg: if light { winrust_common::style::rgb(255, 255, 255) } else { mix(p.bg, 0, 0.22) },
        field_bg: if light { winrust_common::style::rgb(255, 255, 255) } else { mix(p.bg, p.text, 0.10) },
        text: p.text,
        text2: p.dim,
        border: p.line,
        hover: p.hover,
        pressed: p.active,
        // v0.7.12: selection is an accent tint of the content
        // surface (reference selection), not a neutral active fill.
        sel_bg: if light { mix(winrust_common::style::rgb(255, 255, 255), p.accent, 0.18) } else { mix(mix(p.bg, 0, 0.22), p.accent, 0.38) },
        accent: p.accent,
        accent_glyph: winrust_common::style::accent_glyph_color(p.accent, !light),
        glyph: p.text,
    }
}

// ---------------------------------------------------------------------------
// window state
// ---------------------------------------------------------------------------
pub fn reload_msg() -> u32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static M: AtomicU32 = AtomicU32::new(0);
    match M.load(Ordering::Relaxed) {
        0 => {
            let m = unsafe { RegisterWindowMessageW(wide("MICPE_ShellReloadConfig").as_ptr()) };
            M.store(m, Ordering::Relaxed);
            m
        }
        m => m,
    }
}

pub const WM_FE_SELCHANGED: u32 = WM_APP + 41;
pub const WM_FE_SHELLNOTIFY: u32 = WM_APP + 42;
/// Async icon completion (shell_icon::request_file_icon posts this:
/// wParam = resolved HICON, lParam = request sequence).
pub const WM_FE_ICON_READY: u32 = WM_APP + 43;
/// Async navigation-drive enumeration finished (wParam = generation).
pub const WM_FE_NAVDRIVES: u32 = WM_APP + 44;
/// Deferred view-mode apply: posted by set_view_mode_choice so the
/// menu closes and a frame presents before DefView re-layouts /
/// re-extracts icons (field: view switch stalls the UI). Rapid
/// switches coalesce via State::view_apply_pending.
pub const WM_FE_APPLY_VIEW: u32 = WM_APP + 45;
const IDC_ADDR_EDIT: usize = 9001;
const IDC_SEARCH: usize = 9002;
const IDC_STATUS: usize = 9003;

pub struct NavItem {
    pub name: String,
    pub icon: i32,
    pub pidl: Option<Pidl>,
    pub expandable: bool,
    pub expanded: bool,
    pub is_drive: bool,
    pub enabled: bool,
    // v0.7.12 nav grouping (reference/Win11): group header rows
    // toggle their group, separator rows are hairlines, pinned
    // quick-access rows carry the pin glyph.
    pub header: bool,
    pub separator: bool,
    pub pinned: bool,
}

pub struct Crumb {
    pub name: String,
    pub pidl: Pidl,
}

pub struct CmdBtn {
    pub id: i32,
    pub glyph: i32,
    pub text: &'static str,
    pub dropdown: bool,
    pub enabled: bool,
    pub rc: RECT,
}

pub struct State {
    pub hwnd: HWND,
    pub browser: Option<IShellBrowser>,
    pub view: Option<IShellView>,
    pub view_hwnd: HWND,
    pub folder: Option<IShellFolder>,
    pub pidl: Option<Pidl>,
    pub back: Vec<Pidl>,
    pub forward: Vec<Pidl>,
    pub title: String,
    pub theme: Theme,
    pub font: HFONT,
    pub font_nav: HFONT,
    pub font_title: HFONT,
    pub font_semi: HFONT,
    pub scale: f32,
    // layout
    pub rc_caption: RECT,
    pub rc_caption_title: RECT,
    pub rc_btn_min: RECT,
    pub rc_btn_max: RECT,
    pub rc_btn_close: RECT,
    pub rc_back: RECT,
    pub rc_forward: RECT,
    pub rc_up: RECT,
    pub rc_refresh: RECT,
    pub rc_crumb_bar: RECT,
    pub rc_search: RECT,
    pub rc_cmd_bar: RECT,
    pub rc_nav: RECT,
    pub rc_status: RECT,
    pub cmd_btns: Vec<CmdBtn>,
    pub nav: Vec<NavItem>,
    pub nav_sel: i32,
    pub nav_visible: bool,
    pub nav_scroll: i32,
    pub qa_expanded: bool,
    pub crumbs: Vec<Crumb>,
    pub crumb_rects: Vec<RECT>,
    pub crumb_chevrons: Vec<RECT>,
    pub crumb_overflow: usize,
    pub rc_crumb_overflow: RECT,
    // interaction
    pub hover_zone: i32,
    pub hover_sub: i32,
    pub press_zone: i32,
    pub press_sub: i32,
    pub tracking_mouse: bool,
    pub active: bool,
    // manual caption drag / edge resize (v0.7.8): the hit-test
    // code that started the drag (HTCAPTION or an HT edge/corner),
    // the screen point where it started, and the window rect then.
    // Manual tracking replaces the DefWindowProc modal move loop,
    // which synthetic-input CI (and slim PE shells) cannot rely on.
    pub drag_ht: i32,
    pub drag_start: POINT,
    pub drag_rect: RECT,
    pub drag_dbl: bool,
    // view settings
    pub view_mode: i32,
    pub view_icon_size: i32,
    pub view_apply_pending: bool,
    pub selection_pending: bool,
    pub sort_field: i32,
    pub sort_asc: bool,
    pub sort_custom: bool,
    pub search_text: String,
    pub addr_editing: bool,
    // child controls
    pub h_addr_edit: HWND,
    pub h_search_edit: HWND,
    pub h_status: HWND,
    pub h_tip: HWND,
    pub h_listview: HWND,
    // shell notify
    pub notify_reg: u32,
    pub notify_reg_drives: u32,
    // ready handshake with the base
    pub ready_event: HANDLE,
    pub ready_signaled: bool,
    // DefView enumeration can complete asynchronously; a short timer
    // refreshes status/command states and retries rename-entry until
    // the fill lands.
    pub pending_rename: Option<String>,
    pub label_edit_active: bool,
    pub pending_new_rename: bool,
    pub status_tries: i32,
    pub probed800: bool,
    // Directory watcher stop flag (ReadDirectoryChangesW thread). Shell
    // change-notify registration returned 0 in CI, so item freshness
    // (rename labels etc.) is guaranteed by our own watcher instead.
    pub watch_stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    // v0.7.8: navigation-pane drive children are enumerated on a
    // worker thread (drive label queries must never block the UI
    // thread); the worker fills nav_drives_slot and posts
    // WM_FE_NAVDRIVES with the generation it served.
    pub nav_drives_slot: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>,
    pub nav_drive_entries: Vec<(String, String)>,
    pub nav_drives_gen: u64,
    pub nav_drives_pending: bool,
    pub nav_drives_done: bool,
    // 503 flicker/freeze fix: change notifications are coalesced
    // into one deferred Refresh (timer 78) instead of a synchronous
    // full re-enumeration per event. refresh_gen invalidates the
    // per-index item-path cache after a refresh reorders items;
    // pidl_hex caches the folder identity paint used to re-hex
    // per visible item per frame.
    pub refresh_pending_since: Option<std::time::Instant>,
    pub refresh_coalesced: u32,
    pub refresh_gen: u64,
    pub pidl_hex: String,
}

impl State {
    pub fn sc(&self, v: i32) -> i32 {
        (v as f32 * self.scale).round() as i32
    }
    pub fn invalidate(&self) {
        unsafe { InvalidateRect(self.hwnd, null_mut(), 0) };
    }
    pub fn signal_ready(&mut self) {
        if !self.ready_signaled && !self.ready_event.is_null() {
            // CI gate: artificially delay the ready signal past
            // the old flat 5 s core budget to prove a
            // slow-but-healthy first navigation keeps this window.
            if let Ok(v) = std::env::var("MICPE_EXPLORER_READY_DELAY_MS") {
                if let Ok(ms) = v.trim().parse::<u64>() {
                    if ms > 0 {
                        log(&format!("ready delay hook: sleeping {ms} ms before signal"));
                        std::thread::sleep(std::time::Duration::from_millis(ms));
                    }
                }
            }
            unsafe { SetEvent(self.ready_event) };
            self.ready_signaled = true;
            log("ready event signaled");
        }
    }
}

pub fn state_of(hwnd: HWND) -> *mut State {
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State }
}

fn dpi_scale(hwnd: HWND) -> f32 {
    unsafe {
        let dc = GetDC(hwnd);
        let s = GetDeviceCaps(dc, LOGPIXELSX as i32) as f32 / 96.0;
        ReleaseDC(hwnd, dc);
        if s > 0.0 { s } else { 1.0 }
    }
}

/// The primary work area (screen minus taskbar), falling back to
/// the full screen when SPI_GETWORKAREA is unavailable.
fn work_area() -> RECT {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rc as *mut _ as *mut _, 0) != 0 && rc.right > rc.left && rc.bottom > rc.top {
            return rc;
        }
        RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) }
    }
}

/// Default window geometry: 1100x720 logical px at the system DPI,
/// clamped to 85% of the work area, centred in it.
fn default_window_rect() -> (i32, i32, i32, i32) {
    let wa = work_area();
    let scale = dpi_scale(null_mut());
    let (ww, wh) = ((wa.right - wa.left).max(320), (wa.bottom - wa.top).max(240));
    let w = ((1100.0 * scale).round() as i32).min(ww * 85 / 100).max(320);
    let h = ((720.0 * scale).round() as i32).min(wh * 85 / 100).max(240);
    // v0.7.16 cascade: every window used to open at the exact
    // centred rect, so closing/minimising a child revealed an
    // identical-looking parent and read as "navigate back"
    // (field report). Offset by the number of explorer windows
    // already open so parent and child are visibly two windows.
    let mut count = 0i32;
    unsafe {
        let mut hwnd = FindWindowExW(null_mut(), null_mut(), wide("MicpeExplorerWindowClass").as_ptr(), null_mut());
        while !hwnd.is_null() {
            count += 1;
            hwnd = FindWindowExW(null_mut(), hwnd, wide("MicpeExplorerWindowClass").as_ptr(), null_mut());
        }
    }
    let step = (28.0 * scale).round() as i32;
    let off = step * (count % 8);
    let x = (wa.left + (ww - w) / 2 + off).min((wa.right - w).max(wa.left));
    let y = (wa.top + (wh - h) / 2 + off).min((wa.bottom - h).max(wa.top));
    log(&format!("window cascade count={count} off={off}"));
    (x, y, w, h)
}

/// Force the non-client frame plus client area to repaint now.
/// With WM_NCCALCSIZE returning 0 the client area covers the
/// caption row, so a synchronous client paint after any system
/// NC drawing (WM_SETTEXT/WM_SETICON/activation) leaves no system
/// button frame visible (v0.7.8 NC takeover).
fn force_frame_repaint(hwnd: HWND) {
    unsafe {
        RedrawWindow(hwnd, null_mut(), null_mut(), RDW_FRAME | RDW_INVALIDATE | RDW_UPDATENOW);
    }
}

fn make_font(px: i32) -> HFONT {
    make_font_weight(px, FW_NORMAL as i32)
}

fn make_font_weight(px: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -px, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32, wide(winrust_common::style::ui_face()).as_ptr(),
        )
    }
}

// ---------------------------------------------------------------------------
// entry
// ---------------------------------------------------------------------------
pub fn run() {
    std::panic::set_hook(Box::new(|info| {
        let loc = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_default();
        let payload = info.payload().downcast_ref::<&str>().map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".to_string());
        crash_log(&format!("panic at {loc}: {payload}"));
    }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if std::env::var("MICPE_EXPLORER_FORCE_FAIL").map(|v| v.trim() == "1").unwrap_or(false) {
        log("MICPE_EXPLORER_FORCE_FAIL=1: exiting 3 (no-fallback gate)");
        std::process::exit(3);
    }
    winrust_common::fluent::preload();
    let mut pidl_hex: Option<String> = None;
    let mut path: Option<String> = None;
    let mut ready_name: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--pidl-hex" if i + 1 < args.len() => { pidl_hex = Some(args[i + 1].clone()); i += 2; }
            "--path" if i + 1 < args.len() => { path = Some(args[i + 1].clone()); i += 2; }
            "--ready-event" if i + 1 < args.len() => { ready_name = Some(args[i + 1].clone()); i += 2; }
            other if !other.starts_with("--") => { path = Some(other.to_string()); i += 1; }
            _ => { i += 1; }
        }
    }
    let target: Option<Pidl> = pidl_hex.as_deref().and_then(Pidl::from_hex)
        .or_else(|| path.as_deref().and_then(pidl_from_parsing))
        .or_else(|| pidl_from_parsing("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"));
    let Some(target) = target else {
        log("no target pidl resolved; exiting 4");
        std::process::exit(4);
    };
    log(&format!("start target={} known={}", target.name(SIGDN_DESKTOPABSOLUTEPARSING), target.known_clsid().unwrap_or("-")));

    unsafe {
        // OleInitialize (not bare CoInitializeEx): DefView clipboard
        // operations (copy/cut/paste, drag-drop) call OleSetClipboard,
        // which requires OLE to be initialized on the thread.
        let ole_hr = windows_sys::Win32::System::Ole::OleInitialize(null_mut());
        log(&format!("OleInitialize hr=0x{:08X}", ole_hr as u32));
        // common controls (listview subclasses / tooltips)
        let icc = INITCOMMONCONTROLSEX { dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_LISTVIEW_CLASSES | ICC_STANDARD_CLASSES };
        InitCommonControlsEx(&icc);

        let inst = GetModuleHandleW(null_mut());
        let class = wide("MicpeExplorerWindowClass");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: inst,
            hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null_mut(),
            lpszClassName: class.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc);

        let ready_event: HANDLE = match &ready_name {
            Some(n) => CreateEventW(null_mut(), 1, 0, wide(n).as_ptr()),
            None => null_mut(),
        };

        let state = Box::new(State {
            hwnd: null_mut(),
            browser: None,
            view: None,
            view_hwnd: null_mut(),
            folder: None,
            pidl: None,
            back: Vec::new(),
            forward: Vec::new(),
            title: "文件资源管理器".to_string(),
            theme: load_theme(),
            font: null_mut(),
            font_nav: null_mut(),
            font_title: null_mut(),
            font_semi: null_mut(),
            scale: 1.0,
            rc_caption: RECT::default(),
            rc_caption_title: RECT::default(),
            rc_btn_min: RECT::default(),
            rc_btn_max: RECT::default(),
            rc_btn_close: RECT::default(),
            rc_back: RECT::default(),
            rc_forward: RECT::default(),
            rc_up: RECT::default(),
            rc_refresh: RECT::default(),
            rc_crumb_bar: RECT::default(),
            rc_search: RECT::default(),
            rc_cmd_bar: RECT::default(),
            rc_nav: RECT::default(),
            rc_status: RECT::default(),
            cmd_btns: Vec::new(),
            nav: Vec::new(),
            nav_sel: -1,
            nav_visible: true,
            nav_scroll: 0,
            qa_expanded: true,
            crumbs: Vec::new(),
            crumb_rects: Vec::new(),
            crumb_chevrons: Vec::new(),
            crumb_overflow: 0,
            rc_crumb_overflow: RECT::default(),
            hover_zone: chrome::ZONE_NONE,
            hover_sub: -1,
            press_zone: chrome::ZONE_NONE,
            press_sub: -1,
            tracking_mouse: false,
            active: true,
            drag_ht: 0,
            drag_start: POINT::default(),
            drag_rect: RECT::default(),
            drag_dbl: false,
            view_mode: 4, // FVM_DETAILS
            view_icon_size: 48,
            view_apply_pending: false,
            selection_pending: false,
            sort_field: 0,
            sort_asc: true,
            sort_custom: false,
            search_text: String::new(),
            addr_editing: false,
            h_addr_edit: null_mut(),
            h_search_edit: null_mut(),
            h_status: null_mut(),
            h_tip: null_mut(),
            h_listview: null_mut(),
            notify_reg: 0,
            notify_reg_drives: 0,
            ready_event,
            ready_signaled: false,
            pending_rename: None,
            label_edit_active: false,
            pending_new_rename: false,
            status_tries: 0,
            probed800: false,
            watch_stop: None,
            nav_drives_slot: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            nav_drive_entries: Vec::new(),
            nav_drives_gen: 0,
            nav_drives_pending: false,
            nav_drives_done: false,
            refresh_pending_since: None,
            refresh_coalesced: 0,
            refresh_gen: 0,
            pidl_hex: String::new(),
        });
        let state_ptr = Box::into_raw(state);

        // WS_CAPTION stays set even though WM_NCCALCSIZE returns 0 (no
        // system caption is drawn): without it, cross-process
        // GetWindowText returns an empty string by design, which would
        // hide the folder name from taskbar/Alt-Tab/test harnesses.
        let style = WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_CLIPCHILDREN;
        // v0.7.8: a regular centred window (1100x720 logical, at
        // most 85% of the work area), never a default-maximised
        // full-screen frame (field: the window opened occupying
        // the whole screen and could not be moved/resized).
        let (win_x, win_y, win_w, win_h) = default_window_rect();
        log(&format!("window rect x={win_x} y={win_y} w={win_w} h={win_h}"));
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW, class.as_ptr(), wide("文件资源管理器").as_ptr(), style,
            win_x, win_y, win_w, win_h, null_mut(), null_mut(), inst, state_ptr as *const _,
        );
        if hwnd.is_null() {
            log("CreateWindowEx failed; exiting 4");
            std::process::exit(4);
        }
        // The class icon is the generic IDI_APPLICATION; give the
        // window the system Explorer (folder) icon so the taskbar,
        // Alt-Tab and the self-drawn caption show it instead.
        winrust_common::shell_icon::set_window_system_icon(hwnd as isize, "explorer");
        (*state_ptr).hwnd = hwnd;
        (*state_ptr).scale = dpi_scale(hwnd);
        let s = &mut *state_ptr;
        // v0.7.12: command-bar/tab text 13 (reference body size),
        // nav 14, semibold for the current breadcrumb segment and
        // nav group headers.
        s.font = make_font(s.sc(13));
        s.font_nav = make_font(s.sc(14));
        s.font_title = make_font(s.sc(13));
        s.font_semi = make_font_weight(s.sc(14), 600);
        commands::restore_settings(s);
        commands::rebuild_nav(s);
        chrome::layout(s);
        chrome::apply_corner(s);

        // Show the frame BEFORE the first navigation: DefView defers
        // enumeration while its parent chain is hidden (the base host
        // window is created WS_VISIBLE for the same reason), so a
        // hidden frame would leave the view empty. On navigation
        // failure the process exits and the base falls back.
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        let hr = browser::navigate(s, target, true);
        if hr < 0 {
            log(&format!("first navigation failed hr=0x{:08X}; exiting 3", hr as u32));
            std::process::exit(3);
        }
        if let Some(fv) = commands::folder_view2(s) {
            let n = fv.ItemCount(windows::Win32::UI::Shell::SVGIO_ALLVIEW).unwrap_or(-1);
            log(&format!("after show itemcount={n}"));
            if n == 0 {
                if let Some(v) = &s.view {
                    let _ = v.Refresh();
                }
                let n2 = fv.ItemCount(windows::Win32::UI::Shell::SVGIO_ALLVIEW).unwrap_or(-1);
                log(&format!("after refresh itemcount={n2}"));
            }
        }
        commands::update_status(s);
        {
            let mut buf = [0u16; 128];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), 128);
            log(&format!("after show title='{}'", String::from_utf16_lossy(&buf[..n.max(0) as usize])));
        }
        s.signal_ready();

        let mut msg: MSG = std::mem::zeroed();
        let mut loop_n = 0;
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            loop_n += 1;
            if loop_n <= 60 {
                log(&format!("loop[{loop_n}] msg=0x{:04X} hwnd={:p}", msg.message, msg.hwnd));
            }
            if !pretranslate(s, &msg) {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// Frame keys first, then the shell view's own accelerators (Ctrl+C/X/V,
/// F2, Delete, Enter...), matching the base host window's order.
fn pretranslate(s: &mut State, msg: &MSG) -> bool {
    use windows::core::Interface as _;
    unsafe {
        // only for messages aimed at our window tree
        let mut h = msg.hwnd;
        let mut ours = false;
        while !h.is_null() {
            if h == s.hwnd { ours = true; break; }
            h = GetParent(h);
        }
        if !ours { return false; }
        if msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN {
            if handle_frame_key(s, msg) { return true; }
        }
        // v0.7.8: Enter opens the selection through our token-free
        // chain, before DefView's accelerator turns it into a
        // shell32 default-verb invoke (ERROR_NO_TOKEN in PE).
        // A label edit in progress keeps its Enter (rename commit).
        if msg.message == WM_KEYDOWN && msg.wParam as u16 == VK_RETURN {
            let focus = GetFocus();
            if focus != s.h_addr_edit && focus != s.h_search_edit {
                let editing = label_editing(s);
                if !editing {
                    let item = selected_item_index(s);
                    if item >= 0 {
                        let mode = dblclick_mode();
                        log(&format!("enter open item={item} ctrl={}", (mode == OpenMode::NewWindow) as u8));
                        open_item_index(s, item, mode);
                        return true;
                    }
                }
            }
        }
        // Only key messages go to the view's accelerator translation,
        // and only an exact S_OK consumes the message: S_FALSE (not
        // translated) is a success HRESULT, so a Result::is_ok check
        // would swallow every queued message (paint, timer, clicks).
        if msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN {
            if let Some(view) = &s.view {
                let mut wmsg = windows::Win32::UI::WindowsAndMessaging::MSG {
                    hwnd: WHWND(msg.hwnd as *mut _),
                    message: msg.message,
                    wParam: windows::Win32::Foundation::WPARAM(msg.wParam),
                    lParam: windows::Win32::Foundation::LPARAM(msg.lParam),
                    time: msg.time,
                    pt: windows::Win32::Foundation::POINT { x: msg.pt.x, y: msg.pt.y },
                };
                let hr = (view.vtable().TranslateAccelerator)(view.as_raw(), &mut wmsg);
                let vk = msg.wParam as u16;
                let ctrl = GetKeyState(VK_CONTROL as i32) & 0x8000u16 as i16 != 0;
                if ctrl && (vk == b'C' as u16 || vk == b'X' as u16 || vk == b'V' as u16) {
                    log(&format!("pretranslate ctrl+{} accel hr=0x{:08X} sel={}", vk as u8 as char, hr.0 as u32, commands::selection_count(s)));
                }
                if hr.0 == 0 {
                    return true;
                }
                // Clipboard keys the view did not claim: run them through
                // our own verb path so copy/cut/paste never silently die.
                if ctrl {
                    match vk {
                        v if v == b'C' as u16 => { fileops::do_copy_cut(s, false); return true; }
                        v if v == b'X' as u16 => { fileops::do_copy_cut(s, true); return true; }
                        v if v == b'V' as u16 => { fileops::do_paste(s); return true; }
                        _ => {}
                    }
                }
            }
        }
        false
    }
}

/// True only while a label edit is actually open, tracked from
/// LVN_BEGINLABELEDIT/ENDLABELEDIT in the view subclass. DefView
/// keeps the edit control created (visible-styled, focusable)
/// after the first rename, so LVM_GETEDITCONTROL/visibility/
/// focus all lie - and every file-operation key died after one
/// rename when they were trusted (503/CI evidence).
pub fn label_editing(s: &State) -> bool {
    s.label_edit_active
}

fn handle_frame_key(s: &mut State, msg: &MSG) -> bool {
    unsafe {
        let focus = GetFocus();
        if focus == s.h_addr_edit || focus == s.h_search_edit {
            return false;
        }
        let ctrl = GetKeyState(VK_CONTROL as i32) & 0x8000u16 as i16 != 0;
        let shift = GetKeyState(VK_SHIFT as i32) & 0x8000u16 as i16 != 0;
        let alt = GetKeyState(VK_MENU as i32) & 0x8000u16 as i16 != 0;
        let vk = msg.wParam as u16;
        // File-operation keys are ours, before DefView's
        // accelerator turns them into shell32 verbs (503: in the
        // PE those verbs cannot complete; rename is a view verb
        // InvokeCommand never executes). A label edit in progress
        // keeps its keys (text editing).
        let editing = label_editing(s);
        if vk == 0x71 || vk == 0x2E || (ctrl && matches!(vk, 0x43 | 0x58 | 0x56 | 0x5A)) {
            log(&format!("fileops key vk=0x{vk:02X} ctrl={} shift={} editing={} sel={}", ctrl as u8, shift as u8, editing as u8, commands::selection_count(s)));
        }
        if !editing {
            if ctrl && vk == b'C' as u16 { fileops::do_copy_cut(s, false); return true; }
            if ctrl && vk == b'X' as u16 { fileops::do_copy_cut(s, true); return true; }
            if ctrl && vk == b'V' as u16 { fileops::do_paste(s); return true; }
            if ctrl && vk == b'Z' as u16 { fileops::do_undo(s); return true; }
            if vk == 0x71 { commands::do_rename(s); return true; } // VK_F2
            if vk == 0x2E { fileops::do_delete(s, shift); return true; } // VK_DELETE, Shift=permanent
        }
        if alt && vk == b'D' as u16 { commands::begin_address_edit(s); return true; }
        // Alt+Enter = properties (file-operation seven-item
        // self-check 2027-01-01: the view accelerator did not
        // claim it, so the frame owns it like Alt+D)
        if alt && vk == VK_RETURN { commands::do_properties(s); return true; }
        if alt && vk == VK_LEFT { browser::go_back(s); return true; }
        if alt && vk == VK_RIGHT { browser::go_forward(s); return true; }
        if alt && vk == VK_UP { browser::go_up(s); return true; }
        if ctrl && shift && vk == b'N' as u16 { commands::new_folder(s); return true; }
        if ctrl && vk == b'N' as u16 {
            if let Some(p) = &s.pidl {
                browser::open_new_window(p);
            }
            return true;
        }
        // v0.7.16: Ctrl+T removed with multi-tab (Ctrl+N opens a
        // new window).
        if vk == VK_F5 {
            if let Some(v) = &s.view { unsafe { let _ = v.Refresh(); } }
            commands::update_status(s);
            return true;
        }
        if vk == VK_BACK {
            if label_editing(s) { return false; }
            browser::go_up(s);
            return true;
        }
        false
    }
}

fn on_timer77(s: &mut State, hwnd: HWND) {
    unsafe {
        s.status_tries += 1;
        let mut count = -1;
        if let Some(fv) = commands::folder_view2(s) {
            count = fv.ItemCount(windows::Win32::UI::Shell::SVGIO_ALLVIEW).unwrap_or(-1);
        }
        if s.status_tries == 1 || s.pending_rename.is_some() || s.pending_new_rename {
            log(&format!("timer77 tick tries={} count={count} pending={:?}", s.status_tries, s.pending_rename));
        }
        if !s.probed800 && (count > 0 || s.status_tries >= 6) {
            s.probed800 = true;
            log(&format!("timer800 itemcount={count} tries={}", s.status_tries));
            if !s.h_listview.is_null() {
                let n = SendMessageW(s.h_listview, 0x1004, 0, 0);
                let style = GetWindowLongPtrW(s.h_listview, GWL_STYLE);
                let hdr = SendMessageW(s.h_listview, 0x101F, 0, 0); // LVM_GETHEADER
                log(&format!("timer800 lvcount={n} lvstyle=0x{:X} header=0x{:X}", style as u32, hdr));
                if hdr != 0 {
                    let hc = SendMessageW(hdr as HWND, 0x1200, 0, 0); // HDM_GETITEMCOUNT
                    log(&format!("timer800 headercount={hc}"));
                }
                if n > 0 {
                    let mut buf = [0u16; 128];
                    let mut item: LVITEMW = std::mem::zeroed();
                    item.mask = LVIF_TEXT;
                    item.iItem = 0;
                    item.pszText = buf.as_mut_ptr();
                    item.cchTextMax = 128;
                    let got = SendMessageW(s.h_listview, LVM_GETITEMTEXTW, 0, &mut item as *mut _ as LPARAM);
                    let txt = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]);
                    let mut rc: RECT = std::mem::zeroed();
                    rc.left = LVIR_BOUNDS as i32;
                    let okr = SendMessageW(s.h_listview, LVM_GETITEMRECT, 0, &mut rc as *mut _ as LPARAM);
                    log(&format!("timer800 item0 got={got} text='{txt}' rectok={okr} rect={},{},{},{}", rc.left, rc.top, rc.right, rc.bottom));
                }
            }
        }
        if let Some(leaf) = s.pending_rename.clone() {
            if commands::select_and_edit(s, &leaf) {
                s.pending_rename = None;
            }
        }
        if s.pending_new_rename {
            if let Some(leaf) = commands::find_new_folder_leaf(s) {
                if commands::select_and_edit(s, &leaf) {
                    s.pending_new_rename = false;
                }
            }
        }
        chrome::apply_listview_colors(s);
        commands::update_status(s);
        commands::update_command_states(s);
        if (count > 0 && s.pending_rename.is_none() && !s.pending_new_rename) || s.status_tries >= 30 {
            KillTimer(hwnd, 77);
        }
    }
}

// ---------------------------------------------------------------------------
// Win11 context menu over the system IContextMenu chain
// ---------------------------------------------------------------------------
// DefView answers the listview's NM_CUSTOMDRAW itself and paints the
// details label column with the system window colour; post-process its
// answer so label text/background follow our theme.
#[link(name = "comctl32")]
unsafe extern "system" {
    fn ImageList_GetIconSize(himl: *mut std::ffi::c_void, cx: *mut i32, cy: *mut i32) -> i32;
}

// (v0.7.1-v0.7.3 drew replacement icons synchronously in paint
// after blank/generic verdicts on DefView's image list; v0.7.8
// replaces that with the async route below — the system-first
// resolution itself lives in shell_icon::request_file_icon.)

// ---------------------------------------------------------------------------
// v0.7.8: asynchronous file icons. The file view never waits on
// SHGetFileInfo (or any shell extraction) on the UI thread: each
// item draws the placeholder request_file_icon returns at once,
// and WM_FE_ICON_READY replaces it with the resolved icon and
// repaints only the affected icon rects. Item paths are cached
// per (folder, item count) so paint does no per-item COM calls.
// The navigation pane keeps the synchronous known() direct-read
// route (chrome::draw_glyph). GPL-3.0-or-later.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum IconSlot {
    Pending(isize),
    Ready(isize),
}

thread_local! {
    static ICON_SLOTS: std::cell::RefCell<std::collections::HashMap<(String, i32), IconSlot>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    // 503 fix: per-index item paths, filled incrementally for the
    // items paint actually asks about. The old cache rebuilt the
    // whole folder (one COM Item(i) + ILCombine + is_dir per item,
    // thousands in System32) synchronously inside paint whenever
    // the count changed, and stayed stale by position when a
    // refresh reordered items at the same count. Key is
    // (folder hex, item count, refresh generation).
    static ITEM_PATHS: std::cell::RefCell<((String, i32, u64), std::collections::HashMap<i32, (String, bool)>)> =
        std::cell::RefCell::new(((String::new(), -1, 0), std::collections::HashMap::new()));
    static ITEM_PATHS_META: std::cell::RefCell<(String, i32, Option<std::time::Instant>)> =
        std::cell::RefCell::new((String::new(), -1, None));
}

/// One list item's (path, is_folder), resolved lazily per index
/// and cached until the folder, count, or refresh generation
/// changes. Paint therefore never enumerates the whole folder:
/// a 4000-item System32 costs only the visible rows' lookups.
fn cached_item_path(s: &State, item: i32) -> (String, bool) {
    if item < 0 {
        return (String::new(), false);
    }
    let folder_hex = if !s.pidl_hex.is_empty() {
        s.pidl_hex.clone()
    } else {
        s.pidl.as_ref().map(|p| p.to_hex()).unwrap_or_default()
    };
    let count = ITEM_PATHS_META.with_borrow_mut(|(hex, count, tick)| {
        // Re-check the item count at most twice a second, and
        // immediately on a folder change; paint reads the cache.
        let stale = tick.map(|t| t.elapsed().as_millis() >= 500).unwrap_or(true);
        if *hex != folder_hex || stale {
            *hex = folder_hex.clone();
            *tick = Some(std::time::Instant::now());
            *count = commands::folder_view2(s)
                .and_then(|fv| unsafe { fv.ItemCount(windows::Win32::UI::Shell::SVGIO_ALLVIEW).ok() })
                .unwrap_or(0);
        }
        *count
    });
    let key = (folder_hex, count, s.refresh_gen);
    if let Some(hit) = ITEM_PATHS.with_borrow(|(k, v)| {
        if *k == key { v.get(&item).cloned() } else { None }
    }) {
        return hit;
    }
    // Cache miss for this index only: one Item(i) lookup.
    // Paths are indexed by listview position, so they must come
    // from IFolderView::Item(i); Items(SVGIO_ALLVIEW) order
    // differs (run 287).
    let mut path = String::new();
    if let Some(fv) = commands::folder_view2(s) {
        unsafe {
            use windows::core::Interface as _;
            if let Ok(fv1) = fv.cast::<windows::Win32::UI::Shell::IFolderView>() {
                if let Ok(rel) = fv1.Item(item) {
                    let rel = Pidl::from_raw(rel as *mut ITEMIDLIST);
                    if let (Some(folder), Some(rel)) = (s.pidl.as_ref(), rel) {
                        if let Some(abs) = Pidl::from_raw(ILCombine(folder.as_ptr(), rel.as_ptr())) {
                            path = abs.file_path();
                            if path.is_empty() {
                                path = abs.name(SIGDN_DESKTOPABSOLUTEPARSING);
                            }
                        }
                    }
                }
            }
        }
    }
    // Only a hint for the placeholder. Never stat paths (possibly offline
    // drives or UNC names) in paint. The worker resolves real directories.
    let is_folder = path.starts_with("::{") || path.starts_with("shell:") || path.ends_with(['\\', '/']);
    let out = (path, is_folder);
    ITEM_PATHS.with_borrow_mut(|(k, v)| {
        if *k != key {
            *k = key;
            v.clear();
            ICON_SLOTS.with_borrow_mut(|slots| slots.clear());
        }
        // Bound the cache: visible-window lookups only in
        // practice; a scroll through a huge folder must not
        // grow it without limit.
        if v.len() < 4096 {
            v.insert(item, out.clone());
        }
    });
    out
}

/// Built-in icon kind for one list item (folder / drive / by extension).
fn fallback_kind(s: &State, item: i32, text: &str) -> &'static str {
    let (path, is_folder) = cached_item_path(s, item);
    let low = path.to_lowercase();
    let b = path.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b.len() <= 3 {
        return "drive";
    }
    if low.contains("20d04fe0-3aea-1069-a2d8-08002b30309d") {
        return "thispc";
    }
    if low.contains("645ff040-5081-101b-9f08-00aa002f954e") {
        return "recycle";
    }
    if is_folder {
        return if low.ends_with("\\desktop") {
            "desktop"
        } else if low.ends_with("\\documents") {
            "documents"
        } else if low.ends_with("\\downloads") {
            "downloads"
        } else if low.ends_with("\\pictures") {
            "pictures"
        } else if low.ends_with("\\music") {
            "music"
        } else if low.ends_with("\\videos") {
            "videos"
        } else {
            "folder"
        };
    }
    let name = if path.is_empty() { text } else { &path };
    let ext = std::path::Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "bmp" | "gif" | "webp" | "tif" | "tiff" | "heic" | "avif" => "image",
        "txt" | "md" | "log" | "ini" | "rtf" => "text",
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "iso" => "archive",
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => "music",
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" => "videos",
        "lnk" => "shortcut",
        "exe" | "dll" | "msi" | "com" | "scr" => "app",
        _ => "file",
    }
}

/// The icon to draw for `path` right now: the resolved icon when
/// ready, else the placeholder from the one outstanding
/// request_file_icon call (deduped here so paint never spawns a
/// worker per frame).
/// Fallback accounting (CI evidence, restored for the async icon
/// path): items whose resolved icon came from the built-in set
/// are counted once per path+size, and the running total is
/// logged whenever it changes - the same `icon-fallback items=N
/// forced=...` line the synchronous painter emitted.
fn note_fallback_icon(path: &str, px: i32) {
    use winrust_common::shell_icon::IconSource;
    thread_local! {
        static FALLBACK_PATHS: std::cell::RefCell<std::collections::HashSet<(String, i32)>> =
            std::cell::RefCell::new(std::collections::HashSet::new());
    }
    let Some(src) = winrust_common::shell_icon::file_source_cached(path, px) else {
        return;
    };
    if !matches!(src, IconSource::Builtin | IconSource::Glyph) {
        return;
    }
    FALLBACK_PATHS.with_borrow_mut(|set| {
        if set.insert((path.to_lowercase(), px)) {
            log(&format!(
                "icon-fallback items={} forced={}",
                set.len(),
                winrust_common::shell_icon::icon_force_fallback()
            ));
        }
    });
}

fn async_icon(s: &State, path: &str, px: i32) -> isize {
    use winrust_common::shell_icon::{file_icon_cached, request_file_icon};
    let key = (path.to_lowercase(), px);
    let slot = ICON_SLOTS.with_borrow(|c| c.get(&key).copied());
    if let Some(IconSlot::Ready(i)) = slot { return i; }
    // Only visible rows consume completions. A saturated queue can be
    // retried here; in-flight requests are deduplicated across windows.
    let icon = request_file_icon(path, px, s.hwnd as isize, WM_FE_ICON_READY);
    let next = if let Some(resolved) = file_icon_cached(path, px) {
        note_fallback_icon(path, px);
        IconSlot::Ready(if resolved != 0 { resolved } else {
            match slot { Some(IconSlot::Pending(ph)) => ph, _ => icon }
        })
    } else {
        IconSlot::Pending(icon)
    };
    ICON_SLOTS.with_borrow_mut(|c| {
        if c.len() >= 4096 { c.clear(); }
        c.insert(key, next);
    });
    match next {
        IconSlot::Ready(i) | IconSlot::Pending(i) => i,
    }
}

/// Draw `item`'s icon centred in `rc`: the async resolved icon or
/// its placeholder. Never blocks on shell extraction.
unsafe fn draw_item_icon(hdc: HDC, s: &State, item: i32, text: &str, rc: &RECT) {
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);
    // v0.7.16: quantize to the standard icon sizes so a view
    // switch reuses cached extractions instead of re-extracting
    // at every rect size the layout happens to produce.
    let raw = w.min(h).clamp(12, 64);
    let px = [16, 24, 32, 48, 64].into_iter().find(|&q| q >= raw).unwrap_or(64);
    let (path, _) = cached_item_path(s, item);
    let icon = if !path.is_empty() {
        async_icon(s, &path, px)
    } else {
        winrust_common::shell_icon::known(fallback_kind(s, item, text), px)
    };
    if icon != 0 {
        DrawIconEx(hdc, rc.left + (w - px) / 2, rc.top + (h - px) / 2, icon as HICON, px, px, 0, null_mut(), DI_NORMAL);
    }
}

/// WM_FE_ICON_READY is a wake-up, not a request to resubmit every
/// unresolved path, including stale items from a previous directory.
fn on_icon_ready(s: &mut State, _wp: WPARAM, _lp: LPARAM) {
    // v0.7.16 lag fix: one coalesced invalidate of the listview
    // client area. The old code scanned every item's path for
    // every icon that resolved (O(items x icons) on the UI
    // thread during a view switch); the postpaint only redraws
    // visible items, so a single invalidate is cheaper and the
    // first frame (placeholders) is already on screen.
    unsafe {
        if !s.h_listview.is_null() && IsWindow(s.h_listview) != 0 {
            InvalidateRect(s.h_listview, null_mut(), 0);
        } else {
            s.invalidate();
        }
    }
}

/// How an item open was requested. Default is the double-click /
/// Enter policy: folders navigate in THIS window (503 field
/// ruling, superseding the v0.7.16 new-window default that
/// stacked a window per folder). SameWindow is the explicit
/// in-window navigation (nav pane, breadcrumbs, context "打开");
/// NewWindow is only the explicit new-window request (context
/// "在新窗口打开", middle click, Ctrl+double-click / Ctrl+Enter,
/// Ctrl+nav/crumb click, Ctrl+N). Entry points outside a window
/// (desktop / start-menu This PC) still launch a fresh window,
/// cascaded by default_window_rect.
#[derive(Clone, Copy, PartialEq)]
pub enum OpenMode {
    Default,
    SameWindow,
    NewWindow,
}

fn shell_execute_idlist(s: &State, p: &Pidl) -> bool {
    unsafe {
        let mut sei: SHELLEXECUTEINFOW = std::mem::zeroed();
        sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_IDLIST | SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI;
        sei.hwnd = s.hwnd;
        sei.lpIDList = p.as_ptr() as *mut std::ffi::c_void;
        sei.nShow = SW_SHOWNORMAL as i32;
        let ok = ShellExecuteExW(&mut sei) != 0;
        let err = if ok { 0 } else { GetLastError() };
        log(&format!("shell-execute-idlist ok={} lasterr={err}", ok as u8));
        ok
    }
}

/// Resolve a .lnk through IShellLinkW (the explorer owns the
/// windows-crate COM machinery; launch::open_file stays COM-free).
fn resolve_link(path: &str) -> Option<Pidl> {
    use windows::core::Interface;
    use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let pf: IPersistFile = link.cast().ok()?;
        pf.Load(windows::core::PCWSTR(wide(path).as_ptr()), windows::Win32::System::Com::STGM_READ).ok()?;
        // GetIDList only: IShellLinkW::GetPath is feature-gated
        // behind Win32_Storage_FileSystem in the windows crate,
        // which this component does not enable; the target PIDL
        // carries the path (Pidl::file_path) anyway.
        let pidl = link.GetIDList().ok()?;
        Pidl::from_raw(pidl as *mut ITEMIDLIST)
    }
}

/// Open one absolute PIDL through the token-free chain (v0.7.8):
/// folders navigate or open a new window per mode; files go
/// through launch::open_file (self-resolved association +
/// CreateProcess); shortcuts resolve first; namespace files with
/// no filesystem path fall back to ShellExecuteEx on the IDList,
/// logged. Nothing here calls GetAttributesOf or ShellExecuteEx
/// on the primary path.
/// Ctrl held = the explicit new-window modifier (Win11 parity).
pub fn ctrl_held() -> bool {
    unsafe { GetKeyState(VK_CONTROL as i32) & 0x8000u16 as i16 != 0 }
}

fn dblclick_mode() -> OpenMode {
    if ctrl_held() { OpenMode::NewWindow } else { OpenMode::Default }
}

pub fn open_pidl(s: &mut State, p: Pidl, mode: OpenMode) {
    open_pidl_depth(s, p, mode, 0);
}

fn open_pidl_depth(s: &mut State, p: Pidl, mode: OpenMode, depth: u32) {
    let known = p.known_clsid();
    let path = p.file_path();
    let is_folder = p.is_folder_like();
    log(&format!("open-pidl known={} path='{path}' folder={} mode={} depth={depth}", known.unwrap_or("-"), is_folder as u8, match mode { OpenMode::Default => "default", OpenMode::SameWindow => "same", OpenMode::NewWindow => "new" }));
    if is_folder {
        match mode {
            // 503: only an explicit NewWindow request stacks a
            // window; Default (double-click/Enter) and SameWindow
            // navigate in place, pushing the back stack.
            OpenMode::NewWindow => {
                browser::open_new_window(&p);
            }
            _ => {
                browser::navigate(s, p, true);
            }
        }
        return;
    }
    // file
    if path.is_empty() {
        // namespace file without a filesystem path: IDList route
        shell_execute_idlist(s, &p);
        return;
    }
    let ext = std::path::Path::new(&path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "lnk" && depth < 4 {
        match resolve_link(&path) {
            Some(target) => {
                log(&format!("open-link path='{path}' target='{}'", target.file_path()));
                open_pidl_depth(s, target, mode, depth + 1);
                return;
            }
            None => {
                log(&format!("open-link path='{path}' resolve-failed"));
            }
        }
    }
    if !winrust_common::launch::open_file(&path) {
        log(&format!("open-pidl file fallback idlist path='{path}'"));
        shell_execute_idlist(s, &p);
    }
}

/// Open listview item `item` (double-click / Enter / middle-click).
/// The PIDL comes from IFolderView::Item, which is indexed by the
/// listview position. IFolderView2::Items(SVGIO_ALLVIEW) is NOT
/// in listview order (run 287: listview index 8 was micpe-v078.txt
/// while Items[8] was the neighbouring file, so double-click
/// opened the wrong file).
pub fn open_item_index(s: &mut State, item: i32, mode: OpenMode) {
    use windows::core::Interface as _;
    if item < 0 {
        return;
    }
    let Some(view) = s.view.as_ref() else { return };
    unsafe {
        if let Ok(fv) = view.cast::<windows::Win32::UI::Shell::IFolderView>() {
            if let Ok(rel) = fv.Item(item)
                && let Some(rel) = Pidl::from_raw(rel as *mut ITEMIDLIST) {
                if let Some(folder) = s.pidl.as_ref() {
                    if let Some(abs) = Pidl::from_raw(ILCombine(folder.as_ptr(), rel.as_ptr())) {
                        open_pidl(s, abs, mode);
                        return;
                    }
                }
            }
        }
    }
    log(&format!("open-item failed item={item}"));
}

pub fn selected_item_index(s: &State) -> i32 {
    if s.h_listview.is_null() {
        return -1;
    }
    unsafe { SendMessageW(s.h_listview, LVM_GETNEXTITEM, -1isize as WPARAM, LVNI_SELECTED as LPARAM) as i32 }
}

fn lv_hit_item(lv: HWND, lp: LPARAM) -> i32 {
    unsafe {
        let mut ht: LVHITTESTINFO = std::mem::zeroed();
        ht.pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
        SendMessageW(lv, LVM_HITTEST, 0, &mut ht as *mut _ as LPARAM) as i32
    }
}

pub unsafe extern "system" fn view_subclass_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, refdata: usize) -> LRESULT {
    unsafe {
        // v0.7.8: intercept the listview double-click before
        // DefView sees it. DefView's own default command goes
        // through shell32's association machinery, which fails
        // with ERROR_NO_TOKEN in the SYSTEM session; our chain
        // (open_pidl) is token-free.
        if msg == WM_NOTIFY && lp != 0 {
            let code = *(lp as *const i32).add(4); // NMHDR.code
            let from_lv = *(lp as *const HWND) == (*(refdata as *const State)).h_listview;
            if (code == -175 || code == -105) && from_lv {
                // LVN_BEGINLABELEDITW (-175; -75 is only the offset
                // from LVN_FIRST=-100, using it left label_edit_active
                // never set and Enter opened the item mid-rename)
                (*(refdata as *mut State)).label_edit_active = true;
                log("fileops label-edit begin");
            }
            if (code == -176 || code == -106) && from_lv {
                (*(refdata as *mut State)).label_edit_active = false;
                log("fileops label-edit end");
                // LVN_ENDLABELEDITW: record the rename for our
                // undo stack (DefView still commits it). Layout:
                // NMHDR(24) + LVITEMW{iItem@28, pszText@48}.
                let s = &*(refdata as *const State);
                let item = *((lp as *const u8).add(28) as *const i32);
                let psz = *((lp as *const u8).add(48) as *const *const u16);
                if item >= 0 && !psz.is_null() {
                    let mut len = 0usize;
                    while *psz.add(len) != 0 && len < 260 { len += 1; }
                    let new_leaf = String::from_utf16_lossy(std::slice::from_raw_parts(psz, len));
                    let (old_path, _) = cached_item_path(s, item);
                    if !new_leaf.is_empty() && !old_path.is_empty() {
                        let parent = std::path::Path::new(&old_path).parent().map(|v| v.to_path_buf());
                        if let Some(parent) = parent {
                            // hidden-extension images edit the stem
                            // only; re-append the old extension
                            // when the typed name has none
                            let old_ext = std::path::Path::new(&old_path).extension().map(|e| e.to_string_lossy().to_string());
                            let typed_ext = std::path::Path::new(&new_leaf).extension().is_some();
                            let full_leaf = match (&old_ext, typed_ext) {
                                (Some(ext), false) => format!("{new_leaf}.{ext}"),
                                _ => new_leaf,
                            };
                            let new_path = parent.join(&full_leaf).to_string_lossy().to_string();
                            fileops::note_rename(&old_path, &new_path);
                        }
                    }
                }
            }
            if code == -3 && from_lv {
                // NM_DBLCLK
                let s = &mut *(refdata as *mut State);
                let item = selected_item_index(s);
                let mode = dblclick_mode();
                log(&format!("dblclick item={item} ctrl={}", (mode == OpenMode::NewWindow) as u8));
                if item >= 0 {
                    open_item_index(s, item, mode);
                }
                return 0;
            }
        }
        let r = DefSubclassProc(hwnd, msg, wp, lp);
        if msg == WM_NOTIFY && lp != 0 {
            let code = *(lp as *const i32).add(4); // NMHDR.code (after hwndFrom+idFrom on 64-bit: offset 16)
            // only the listview's custom draw carries clrText/clrTextBk;
            // the header's NM_CUSTOMDRAW struct ends at NMCUSTOMDRAW
            let from_lv = *(lp as *const HWND) == (*(refdata as *const State)).h_listview;
            if code == -12 && from_lv {
                // NMLVCUSTOMDRAW: clrText/clrTextBk follow NMCUSTOMDRAW (80 bytes on 64-bit)
                let stage = *(lp as *const u32).add(6); // dwDrawStage at offset 24
                if stage == 2 {
                    // CDDS_POSTPAINT: final word on label painting.
                    // DefView paints the name labels with the system
                    // window colour in its own postpaint; repaint the
                    // label column over it.
                    let s = &*(refdata as *const State);
                    let lv = *(lp as *const HWND);
                    let hdc = *((lp as *const u8).add(32) as *const HDC);
                    // v0.7.8: postpaint draws every item's icon
                    // through the async route (placeholder first,
                    // resolved icon after WM_FE_ICON_READY); dark
                    // also repaints labels. No SHGetFileInfo, no
                    // per-item COM on this path.
                    if !hdc.is_null() {
                        let count = SendMessageW(lv, 0x1004, 0, 0) as i32;
                        let font = SendMessageW(lv, WM_GETFONT, 0, 0);
                        let of = if font != 0 { SelectObject(hdc, font as _) } else { std::ptr::null_mut() };
                        SetBkMode(hdc, TRANSPARENT as i32);
                        SetTextColor(hdc, s.theme.text);
                        // v0.7.15: repaint visible items only. The
                        // all-items loop made large-icon view (and
                        // every icon-ready repaint) walk the whole
                        // folder on the UI thread.
                        let mut lvrc: RECT = std::mem::zeroed();
                        GetClientRect(lv, &mut lvrc);
                        let rows = 0..count;
                        let mut fetched = 0;
                        for item in rows.clone() {
                            let mut lrc: RECT = std::mem::zeroed();
                            lrc.left = 2; // LVIR_LABEL
                            if SendMessageW(lv, LVM_GETITEMRECT, item as WPARAM, &mut lrc as *mut _ as LPARAM) == 0 {
                                continue;
                            }
                            if lrc.bottom < lvrc.top || lrc.top > lvrc.bottom {
                                continue;
                            }
                            let mut irc: RECT = std::mem::zeroed();
                            irc.left = 1; // LVIR_ICON
                            SendMessageW(lv, LVM_GETITEMRECT, item as WPARAM, &mut irc as *mut _ as LPARAM);
                            fetched += 1;
                            let st = SendMessageW(lv, LVM_GETITEMSTATE, item as WPARAM, LVIS_SELECTED as LPARAM);
                            let face = if st & LVIS_SELECTED as isize != 0 { s.theme.sel_bg } else { s.theme.view_bg };
                            let mut text = [0u16; 260];
                            let mut lvi: LVITEMW = std::mem::zeroed();
                            lvi.mask = LVIF_TEXT | 0x0002;
                            lvi.iItem = item;
                            lvi.pszText = text.as_mut_ptr();
                            lvi.cchTextMax = 260;
                            SendMessageW(lv, 0x104B, 0, &mut lvi as *mut _ as LPARAM);
                            let name = String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())]);
                            if s.theme.dark {
                                let brush = CreateSolidBrush(face);
                                FillRect(hdc, &lrc, brush);
                                // v0.7.13: fill the icon rect too,
                                // like the light branch — DefView
                                // already painted its own icon
                                // there, and drawing ours over it
                                // without clearing left a double
                                // image (ghost) in dark mode.
                                FillRect(hdc, &irc, brush);
                                DeleteObject(brush as _);
                                draw_item_icon(hdc, s, item, &name, &irc);
                                let mut tr = lrc;
                                tr.left += 2;
                                DrawTextW(hdc, text.as_ptr(), -1, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
                            } else {
                                // light theme: cover DefView's icon
                                // and label face (v0.7.15: the label
                                // rect was left unfilled, so a view
                                // -mode switch left ghost labels/icons
                                // from the previous layout) with the
                                // async icon on the item face.
                                let brush = CreateSolidBrush(face);
                                FillRect(hdc, &lrc, brush);
                                FillRect(hdc, &irc, brush);
                                DeleteObject(brush as _);
                                draw_item_icon(hdc, s, item, &name, &irc);
                                let mut tr = lrc;
                                tr.left += 2;
                                DrawTextW(hdc, text.as_ptr(), -1, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
                            }
                        }
                        if count >= 1000 && fetched > 0 {
                            static PROBE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                            if *PROBE.get_or_init(|| std::env::var_os("MICPE_TEST_PAINT").is_some()) {
                                thread_local! { static LAST: std::cell::Cell<isize> = const { std::cell::Cell::new(-1) }; }
                                let view = SendMessageW(lv, LVM_GETVIEW, 0, 0);
                                if LAST.with(|last| last.replace(view) != view) {
                                    let page = SendMessageW(lv, LVM_GETCOUNTPERPAGE, 0, 0);
                                    log(&format!("paint-sample pid={} view={view} count={count} page={page} scanned={} fetched={fetched}", std::process::id(), rows.len()));
                                }
                            }
                        }
                        if !of.is_null() {
                            SelectObject(hdc, of);
                        }
                    }
                    return r;
                }
                if stage == 1 {
                    // CDDS_PREPAINT: DefView fills the name column with
                    // the system window colour; repaint it with our
                    // view background before items draw over it.
                    let s = &*(refdata as *const State);
                    let lv = *(lp as *const HWND);
                    let hdc = *((lp as *const u8).add(32) as *const HDC);
                    let rc = *((lp as *const u8).add(40) as *const RECT);
                    let colw = SendMessageW(lv, 0x101D, 0, 0) as i32; // LVM_GETCOLUMNWIDTH
                    if colw > 0 && !hdc.is_null() {
                        let brush = CreateSolidBrush(s.theme.view_bg);
                        let fr = RECT { left: rc.left, top: rc.top, right: rc.left + colw, bottom: rc.bottom };
                        FillRect(hdc, &fr, brush);
                        DeleteObject(brush as _);
                    }
                    return r | 0x10; // CDRF_NOTIFYPOSTPAINT: need the postpaint stage
                }
                if stage & 0x00010000 != 0 || stage & 0x00020000 != 0 {
                    let s = &*(refdata as *const State);
                    let p = lp as *mut u8;
                    *(p.add(80) as *mut u32) = s.theme.text;
                    *(p.add(84) as *mut u32) = s.theme.view_bg;
                    // DefView paints the name-column label background
                    // with the system window colour itself; draw that
                    // subitem ourselves so labels follow the theme.
                    let i_sub = *((lp as *const u8).add(88) as *const i32);
                    if (stage == 0x00030001 || stage == 0x00030002) && i_sub == 0 {
                        let lv = *(lp as *const HWND);
                        let hdc = *((lp as *const u8).add(32) as *const HDC);
                        let rc = *((lp as *const u8).add(40) as *const RECT);
                        let item = *((lp as *const u8).add(56) as *const usize) as i32;
                        let istate = *((lp as *const u8).add(64) as *const u32);
                        let face = if istate & 0x0001 != 0 { s.theme.sel_bg } else { s.theme.view_bg };
                        let brush = CreateSolidBrush(face);
                        FillRect(hdc, &rc, brush);
                        DeleteObject(brush as _);
                        let mut text = [0u16; 260];
                        let mut lvi: LVITEMW = std::mem::zeroed();
                        lvi.mask = LVIF_TEXT | 0x0002; // LVIF_IMAGE
                        lvi.iItem = item;
                        lvi.pszText = text.as_mut_ptr();
                        lvi.cchTextMax = 260;
                        SendMessageW(lv, 0x104B, 0, &mut lvi as *mut _ as LPARAM);
                        let himl = SendMessageW(lv, 0x1002, 1, 0);
                        let mut icon_w = 0;
                        if himl != 0 && lvi.iImage >= 0 {
                            let mut cx = 16;
                            let mut cy = 16;
                            ImageList_GetIconSize(himl as *mut std::ffi::c_void, &mut cx, &mut cy);
                            // v0.7.8: the async icon (placeholder
                            // until WM_FE_ICON_READY), never a
                            // synchronous shell extraction here
                            let irc = RECT { left: rc.left + 2, top: rc.top + (rc.bottom - rc.top - cy) / 2, right: rc.left + 2 + cx, bottom: rc.top + (rc.bottom - rc.top - cy) / 2 + cy };
                            let name = String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())]);
                            draw_item_icon(hdc, s, item, &name, &irc);
                            icon_w = cx + 4;
                        }
                        SetBkMode(hdc, TRANSPARENT as i32);
                        SetTextColor(hdc, s.theme.text);
                        let font = SendMessageW(lv, WM_GETFONT, 0, 0);
                        let of = if font != 0 { SelectObject(hdc, font as _) } else { std::ptr::null_mut() };
                        let mut tr = rc;
                        tr.left += 2 + icon_w;
                        DrawTextW(hdc, text.as_ptr(), -1, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
                        if !of.is_null() {
                            SelectObject(hdc, of);
                        }
                        return 0x00000004; // CDRF_SKIPDEFAULT for this subitem
                    }
                    // ask for subitem + item-postpaint stages so the
                    // label column can be self-drawn even when DefView
                    // does not request them
                    return r | 2 | 0x20 | 0x10000; // NEWFONT | NOTIFYSUBITEMDRAW | NOTIFYITEMPOSTPAINT
                }
            }
        }
        r
    }
}

pub unsafe extern "system" fn lv_subclass_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, refdata: usize) -> LRESULT {
    unsafe {
        // DefView resets list colors from the system (light) theme on
        // refresh; rewrite its color sets to our theme colors.
        if msg == 0x1001 || msg == 0x1026 || msg == 0x1024 {
            let s = &*(refdata as *const State);
            let lp2 = if msg == 0x1024 { s.theme.text as LPARAM } else { s.theme.view_bg as LPARAM };
            return DefSubclassProc(hwnd, msg, wp, lp2);
        }
        if msg == WM_CONTEXTMENU {
            let s = &mut *(refdata as *mut State);
            if handle_context_menu(s, hwnd, lp) {
                return 0;
            }
            log("context menu: falling back to DefView menu");
        }
        // v0.7.8: double-click and middle-click open through our
        // token-free chain, never DefView's shell32 default
        // command (ERROR_NO_TOKEN in the SYSTEM session).
        if msg == WM_LBUTTONDBLCLK {
            let item = lv_hit_item(hwnd, lp);
            if item >= 0 {
                let s = &mut *(refdata as *mut State);
                let mode = dblclick_mode();
                log(&format!("lv dblclick item={item} ctrl={}", (mode == OpenMode::NewWindow) as u8));
                open_item_index(s, item, mode);
                return 0;
            }
        }
        if msg == WM_MBUTTONDOWN {
            let item = lv_hit_item(hwnd, lp);
            if item >= 0 {
                let s = &mut *(refdata as *mut State);
                // open_pidl applies NewWindow to folders only. Do not
                // probe the path twice or rely on paint's folder hint.
                log(&format!("lv middleclick item={item} (new-window request)"));
                open_item_index(s, item, OpenMode::NewWindow);
                return 0;
            }
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

fn handle_context_menu(s: &mut State, lv: HWND, lp: LPARAM) -> bool {
    use windows::core::Interface as _;
    unsafe {
        let mut pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
        if pt.x == -1 && pt.y == -1 {
            // keyboard invocation: anchor at the selected item or view center
            let mut r: RECT = std::mem::zeroed();
            r.left = LVIR_LABEL as i32;
            let sel = SendMessageW(lv, LVM_GETNEXTITEM, -1isize as WPARAM, LVNI_SELECTED as LPARAM);
            if sel >= 0 && SendMessageW(lv, LVM_GETITEMRECT, sel as WPARAM, &mut r as *mut _ as LPARAM) != 0 {
                pt = POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
                ClientToScreen(lv, &mut pt);
            } else {
                GetWindowRect(lv, &mut r);
                pt = POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
            }
        }
        // column header keeps DefView's own menu
        let hdr = SendMessageW(lv, LVM_GETHEADER, 0, 0);
        if hdr != 0 {
            let mut hr2: RECT = std::mem::zeroed();
            GetWindowRect(hdr as HWND, &mut hr2);
            if pt.x >= hr2.left && pt.x < hr2.right && pt.y >= hr2.top && pt.y < hr2.bottom {
                return false;
            }
        }
        // v0.7.6 readiness gate: a right-click that lands while
        // the window is still navigating (folder/view/listview
        // not all live yet) must degrade to the DefView menu,
        // never walk a half-built context-menu chain. The field
        // crash was right-click immediately after open.
        if s.view.is_none() || s.view_hwnd.is_null() || s.h_listview.is_null() || IsWindow(s.h_listview) == 0 || IsWindow(s.view_hwnd) == 0 {
            log("context menu: view not ready, falling back to DefView menu");
            return false;
        }
        let Some(folder) = s.folder.clone() else {
            log("context menu: folder not ready, falling back to DefView menu");
            return false;
        };
        // hit test
        let mut cpt = pt;
        ScreenToClient(lv, &mut cpt);
        let mut ht: LVHITTESTINFO = std::mem::zeroed();
        ht.pt = cpt;
        let hit = SendMessageW(lv, LVM_HITTEST, 0, &mut ht as *mut _ as LPARAM) as i32;
        // v0.7.8: the selected item's PIDL, kept for the open-chain
        // intercept below (open/new-window verbs never reach
        // InvokeCommand's shell32 association machinery).
        let mut sel_open: Option<Pidl> = None;
        let pcm: windows::Win32::UI::Shell::IContextMenu = if hit >= 0 {
            // right-click on an unselected item selects it alone (DefView behavior)
            let st = SendMessageW(lv, LVM_GETITEMSTATE, hit as WPARAM, LVIS_SELECTED as LPARAM);
            if st & LVIS_SELECTED as isize == 0 {
                if let Some(fv) = commands::folder_view2(s) {
                    let _ = fv.SelectItem(hit, (windows::Win32::UI::Shell::SVSI_SELECT.0 | windows::Win32::UI::Shell::SVSI_FOCUSED.0 | windows::Win32::UI::Shell::SVSI_ENSUREVISIBLE.0 | 0x00000004) as u32);
                }
            }
            let sel = commands::selection_pidls(s);
            // Drop empty/degenerate PIDLs (size <= 2 is just the
            // terminator): ILFindLastID on one yields the
            // terminator itself, and handing that to
            // GetUIObjectOf as a child is undefined.
            let sel: Vec<Pidl> = sel.into_iter().filter(|p| p.size() > 2).collect();
            if sel.is_empty() {
                log("context menu: empty selection pidls, falling back");
                return false;
            }
            sel_open = sel.first().and_then(|p| p.clone_pidl());
            let rel: Vec<*const windows::Win32::UI::Shell::Common::ITEMIDLIST> = sel.iter().map(|p| ILFindLastID(p.as_ptr()) as *const _).collect();
            if rel.iter().any(|r| r.is_null()) {
                log("context menu: null child pidl, falling back");
                return false;
            }
            match folder.GetUIObjectOf(WHWND(s.hwnd as *mut _), &rel, None) {
                Ok(cm) => cm,
                Err(e) => {
                    log(&format!("context menu GetUIObjectOf failed hr=0x{:08X}", e.code().0 as u32));
                    return false;
                }
            }
        } else {
            let Some(view) = s.view.clone() else { return false };
            match view.GetItemObject::<windows::Win32::UI::Shell::IContextMenu>(windows::Win32::UI::Shell::SVGIO_BACKGROUND) {
                Ok(cm) => cm,
                Err(e) => {
                    log(&format!("context menu background GetItemObject failed hr=0x{:08X}", e.code().0 as u32));
                    return false;
                }
            }
        };
        let hmenu = CreatePopupMenu();
        if hmenu.is_null() {
            return false;
        }
        let shift = GetKeyState(VK_SHIFT as i32) & 0x8000u16 as i16 != 0;
        let flags = windows::Win32::UI::Shell::CMF_NORMAL | windows::Win32::UI::Shell::CMF_EXPLORE | windows::Win32::UI::Shell::CMF_CANRENAME | if shift { windows::Win32::UI::Shell::CMF_EXTENDEDVERBS } else { 0 };
        let qr = pcm.QueryContextMenu(windows::Win32::UI::WindowsAndMessaging::HMENU(hmenu as *mut _), 0, 1, 0x7FFF, flags);
        if qr.is_err() {
            log(&format!("context menu QueryContextMenu failed hr=0x{:08X}", qr.0 as u32));
            DestroyMenu(hmenu);
            return false;
        }
        // v0.7.8/v0.7.16: explicit new-window entry for folder
        // items (the PE shell32 menu may not offer it; the
        // new-tab entry was removed with multi-tab). ID sits
        // above the QueryContextMenu range; the invoke intercept
        // below handles it.
        const ID_OPEN_NEW_WINDOW: u32 = 0x8001;
        if let Some(sel) = &sel_open {
            if sel.is_folder_like() {
                AppendMenuW(hmenu, MF_SEPARATOR, 0, null_mut());
                AppendMenuW(hmenu, MF_STRING, ID_OPEN_NEW_WINDOW as usize, wide("在新窗口打开").as_ptr());
                log("context menu: appended new-window entry");
            }
        }
        // Guard the whole menu chain: a panic or a faulting shell
        // extension callback must degrade to the DefView menu
        // with a crash-log trail, not take the window down.
        let id = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| menu::track(s, hmenu, &pcm, pt))) {
            Ok(id) => id,
            Err(_) => {
                crash_log("context menu track panicked; falling back to DefView menu");
                DestroyMenu(hmenu);
                return false;
            }
        };
        if id >= 1 {
            // v0.7.8 open-chain intercept: open/new-window/new-tab
            // verbs (and our appended entries) run through
            // open_pidl — self-resolved association + CreateProcess
            // — never InvokeCommand's shell32 route, which fails
            // with ERROR_NO_TOKEN in the SYSTEM session.
            let verb_of = |mid: u32| -> String {
                let mut vbuf = [0u16; 64];
                if mid == 0 || mid == u32::MAX {
                    return String::new();
                }
                let vr = pcm.GetCommandString((mid - 1) as usize, windows::Win32::UI::Shell::GCS_VERBW, None, windows::core::PSTR(vbuf.as_mut_ptr() as *mut u8), 64);
                if vr.is_ok() {
                    String::from_utf16_lossy(&vbuf[..vbuf.iter().position(|&c| c == 0).unwrap_or(0)])
                } else {
                    String::new()
                }
            };
            if id == ID_OPEN_NEW_WINDOW {
                if let Some(sel) = sel_open.take() {
                    open_pidl(s, sel, OpenMode::NewWindow);
                }
                DestroyMenu(hmenu);
                return true;
            }
            let verb_pre = verb_of(id);
            if sel_open.is_some() && (verb_pre.eq_ignore_ascii_case("open") || verb_pre.eq_ignore_ascii_case("explore") || verb_pre.eq_ignore_ascii_case("opennewtab") || verb_pre.eq_ignore_ascii_case("opennewprocess") || verb_pre.eq_ignore_ascii_case("opennewwindow")) {
                let mode = if verb_pre.eq_ignore_ascii_case("open") || verb_pre.eq_ignore_ascii_case("explore") {
                    OpenMode::SameWindow
                } else {
                    if verb_pre.eq_ignore_ascii_case("opennewtab") {
                        log("opennewtab verb -> new-window");
                    }
                    OpenMode::NewWindow
                };
                log(&format!("context menu open-intercept verb='{verb_pre}'"));
                if let Some(sel) = sel_open.take() {
                    open_pidl(s, sel, mode);
                }
                DestroyMenu(hmenu);
                return true;
            }
            // File-operation verb intercept (503): rename/delete/
            // cut/copy/paste/undo/properties run through our own
            // token-free implementation, never InvokeCommand's
            // shell32 route (rename is a view verb it no-ops;
            // delete/paste need token + recycle + dialog chains
            // the PE does not have).
            {
                let v = verb_pre.to_lowercase();
                let handled = match v.as_str() {
                    "rename" => { commands::do_rename(s); true }
                    "delete" => { fileops::do_delete(s, GetKeyState(VK_SHIFT as i32) & 0x8000u16 as i16 != 0); true }
                    "cut" => { fileops::do_copy_cut(s, true); true }
                    "copy" => { fileops::do_copy_cut(s, false); true }
                    "paste" => { fileops::do_paste(s); true }
                    "undo" => { fileops::do_undo(s); true }
                    "properties" => { fileops::do_properties(s); true }
                    _ => false,
                };
                if handled {
                    log(&format!("context menu fileops-intercept verb='{verb_pre}'"));
                    DestroyMenu(hmenu);
                    return true;
                }
            }
            let mut ici: windows::Win32::UI::Shell::CMINVOKECOMMANDINFOEX = std::mem::zeroed();
            ici.cbSize = std::mem::size_of::<windows::Win32::UI::Shell::CMINVOKECOMMANDINFOEX>() as u32;
            ici.fMask = 0x0000_4000 | 0x2000_0000; // CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE
            ici.hwnd = WHWND(s.hwnd as *mut _);
            ici.lpVerb = windows::core::PCSTR((id - 1) as usize as *const u8);
            ici.lpVerbW = windows::core::PCWSTR((id - 1) as usize as *const u16);
            ici.nShow = SW_SHOWNORMAL as i32;
            ici.ptInvoke = windows::Win32::Foundation::POINT { x: pt.x, y: pt.y };
            let r = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pcm.InvokeCommand(&ici as *const _ as *const _))) {
                Ok(r) => r,
                Err(_) => {
                    crash_log(&format!("context menu InvokeCommand panicked id={id}"));
                    DestroyMenu(hmenu);
                    return true;
                }
            };
            log(&format!("context menu invoke id={id} hr={:?}", r.map(|_| 0).unwrap_or_else(|e| e.code().0)));
            // DefView's New>Folder starts its rename edit off shell
            // notifications, which do not flow in this process (register
            // returns 0); drive the rename ourselves like new_folder does.
            let verb = verb_of(id);
            // submenu ids (New > Folder) often have no verb of their own;
            // detect membership in the New submenu instead
            let mut in_new_submenu = false;
            let root_count = GetMenuItemCount(hmenu);
            for i in 0..root_count {
                let sub = GetSubMenu(hmenu, i);
                if sub.is_null() {
                    continue;
                }
                // GetMenuItemID returns -1 for submenu items; the real
                // id lives in MENUITEMINFO.wID
                let mut mii: MENUITEMINFOW = std::mem::zeroed();
                mii.cbSize = std::mem::size_of::<MENUITEMINFOW>() as u32;
                mii.fMask = MIIM_ID;
                GetMenuItemInfoW(hmenu, i as u32, 1, &mut mii);
                let rid = mii.wID;
                if !verb_of(rid).eq_ignore_ascii_case("new") {
                    continue;
                }
                for j in 0..GetMenuItemCount(sub) {
                    if GetMenuItemID(sub, j) == id {
                        in_new_submenu = true;
                    }
                }
            }
            log(&format!("context menu verb='{verb}' in_new_submenu={in_new_submenu}"));
            if verb.eq_ignore_ascii_case("new") || in_new_submenu {
                s.pending_new_rename = true;
                s.status_tries = 0;
                SetTimer(s.hwnd, 77, 200, None);
            }
        }
        DestroyMenu(hmenu);
        true
    }
}

/// Begin a manual caption drag / edge resize from a
/// WM_NCLBUTTONDOWN (or WM_NCLBUTTONDBLCLK) hit-test code.
/// Returns true when the drag was taken over (the caller then
/// skips DefWindowProc, whose modal move loop synthetic input
/// and slim PE shells cannot rely on - run 278/279 evidence:
/// NCLBUTTONDOWN returned without moving). A double-click
/// down starts a drag too (run 281: activate-click + drag
/// landed inside the double-click interval, so the drag down
/// arrived as DBLCLK and fell through); if it ends without
/// movement, drag_end turns it into the maximise toggle.
/// Maximised windows keep the system path (drag-to-restore
/// is DefWindowProc's job).
fn drag_begin(s: &mut State, ht: i32, lp: LPARAM, dbl: bool) -> bool {
    const HTCAPTION: i32 = 2;
    if ht != HTCAPTION && !(10..=17).contains(&ht) {
        return false;
    }
    unsafe {
        if IsZoomed(s.hwnd) != 0 {
            return false;
        }
        let mut rc: RECT = std::mem::zeroed();
        if GetWindowRect(s.hwnd, &mut rc) == 0 {
            return false;
        }
        s.drag_ht = ht;
        s.drag_dbl = dbl;
        s.drag_start = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
        s.drag_rect = rc;
        SetCapture(s.hwnd);
        log(&format!("drag begin ht={ht} dbl={dbl} at {},{} rect={},{},{},{}", s.drag_start.x, s.drag_start.y, rc.left, rc.top, rc.right, rc.bottom));
        true
    }
}

/// End a manual drag. A caption double-click that never moved
/// the window is a maximise toggle, matching the system
/// caption behaviour the manual drag replaced.
fn drag_end(s: &mut State) {
    unsafe {
        let ht = s.drag_ht;
        let dbl = s.drag_dbl;
        s.drag_ht = 0;
        s.drag_dbl = false;
        ReleaseCapture();
        if dbl && ht == 2 {
            let mut rc: RECT = std::mem::zeroed();
            GetWindowRect(s.hwnd, &mut rc);
            let moved = (rc.left - s.drag_rect.left).abs() + (rc.top - s.drag_rect.top).abs();
            if moved < 4 {
                if IsZoomed(s.hwnd) != 0 {
                    ShowWindow(s.hwnd, SW_RESTORE);
                } else {
                    ShowWindow(s.hwnd, SW_MAXIMIZE);
                }
                log("drag dblclick: maximise toggle");
            }
        }
        s.invalidate();
    }
}

/// Track a manual drag: WM_MOUSEMOVE under capture carries
/// client coordinates; convert to screen and apply the delta
/// to the rect captured at drag start.
fn drag_track(s: &mut State, lp: LPARAM) {
    unsafe {
        let mut pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
        ClientToScreen(s.hwnd, &mut pt);
        let dx = pt.x - s.drag_start.x;
        let dy = pt.y - s.drag_start.y;
        let r0 = s.drag_rect;
        let (mut l, mut t, mut r, mut b) = (r0.left, r0.top, r0.right, r0.bottom);
        match s.drag_ht {
            2 => {
                l += dx;
                t += dy;
                r += dx;
                b += dy;
            }
            10 => l += dx,       // HTLEFT
            11 => r += dx,       // HTRIGHT
            12 => t += dy,       // HTTOP
            13 => { l += dx; t += dy; } // HTTOPLEFT
            14 => { r += dx; t += dy; } // HTTOPRIGHT
            15 => b += dy,       // HTBOTTOM
            16 => { l += dx; b += dy; } // HTBOTTOMLEFT
            17 => { r += dx; b += dy; } // HTBOTTOMRIGHT
            _ => return,
        }
        let min_w = s.sc(560);
        let min_h = s.sc(380);
        if r - l < min_w {
            if matches!(s.drag_ht, 10 | 13 | 16) { l = r - min_w; } else { r = l + min_w; }
        }
        if b - t < min_h {
            if matches!(s.drag_ht, 12 | 13 | 14) { t = b - min_h; } else { b = t + min_h; }
        }
        SetWindowPos(s.hwnd, null_mut(), l, t, r - l, b - t, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

// ---------------------------------------------------------------------------
// window procedure
// ---------------------------------------------------------------------------
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_CREATE {
            let cs = &*(lp as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            let s = &mut *(cs.lpCreateParams as *mut State);
            s.hwnd = hwnd;
            create_controls(s);
            return 0;
        }
        if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP {
            log(&format!("wndproc entry msg=0x{msg:04X} wp={wp} hwnd={hwnd:p} userdata={:p}", state_of(hwnd)));
        }
        if msg == WM_SYSCOMMAND {
            // Handle before the state check: taskbar minimize/restore
            // must work even if frame state lookup ever fails.
            log(&format!("WM_SYSCOMMAND wp=0x{wp:X} userdata={:p}", state_of(hwnd)));
            match (wp & 0xFFF0) as u32 {
                SC_MINIMIZE => { let r = ShowWindow(hwnd, SW_MINIMIZE); log(&format!("SC_MINIMIZE ShowWindow={r} iconic={}", IsIconic(hwnd))); return 0; }
                SC_RESTORE => { let r = ShowWindow(hwnd, SW_RESTORE); log(&format!("SC_RESTORE ShowWindow={r}")); return 0; }
                _ => {}
            }
        }
        let sp = state_of(hwnd);
        if sp.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let s = &mut *sp;
        if msg == WM_SETTEXT || msg == WM_GETTEXT || msg == WM_GETTEXTLENGTH {
            let r = DefWindowProcW(hwnd, msg, wp, lp);
            log(&format!("wndproc text msg=0x{msg:04X} wp={wp} -> {r}"));
            if msg == WM_SETTEXT {
                // v0.7.8: DefWindowProc redraws the system caption
                // (Win7 buttons) on a text change; our caption is
                // client-drawn, so repaint the frame synchronously
                // over it — no system-button frame shows through.
                force_frame_repaint(hwnd);
            }
            return r;
        }
        if msg == WM_SETICON {
            let r = DefWindowProcW(hwnd, msg, wp, lp);
            force_frame_repaint(hwnd);
            return r;
        }
        if msg == WM_ACTIVATE {
            let r = DefWindowProcW(hwnd, msg, wp, lp);
            s.active = (wp & 0xFFFF) != 0; // WA_INACTIVE = 0
            force_frame_repaint(hwnd);
            return r;
        }
        if msg == WM_FE_ICON_READY {
            on_icon_ready(s, wp, lp);
            return 0;
        }
        if msg == WM_FE_NAVDRIVES {
            commands::on_nav_drives(s, wp as u64);
            return 0;
        }
        if msg == WM_FE_APPLY_VIEW {
            commands::on_apply_view(s);
            return 0;
        }
        if msg == WM_MBUTTONDOWN {
            // Middle-click on a nav entry or breadcrumb segment:
            // explicit new-window open.
            let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            let (zone, sub) = chrome::hit_test(s, pt);
            match zone {
                chrome::ZONE_NAV if sub >= 0 && (sub as usize) < s.nav.len() => {
                    if let Some(p) = s.nav[sub as usize].pidl.as_ref().and_then(|p| p.clone_pidl()) {
                        log(&format!("middleclick nav idx={sub} (new-window request)"));
                        browser::open_new_window(&p);
                    }
                    return 0;
                }
                chrome::ZONE_CRUMB if sub >= 0 && (sub as usize) < s.crumbs.len() => {
                    if let Some(p) = s.crumbs[sub as usize].pidl.clone_pidl() {
                        log(&format!("middleclick crumb idx={sub} (new-window request)"));
                        browser::open_new_window(&p);
                    }
                    return 0;
                }
                _ => {}
            }
        }
        if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP {
            log(&format!("pre-match msg=0x{msg:04X} stylemsg=0x{:04X}", winrust_common::style::msg()));
        }
        if msg == winrust_common::style::msg() {
            s.theme = load_theme();
            chrome::apply_listview_colors(s);
            s.invalidate();
            return 0;
        }
        if msg == WM_CLOSE {
            log("WM_CLOSE received (pre-match)");
            let r = DestroyWindow(hwnd);
            log(&format!("DestroyWindow ret={r}"));
            return 0;
        }
        if msg == WM_DESTROY {
            log("WM_DESTROY received (pre-match)");
            browser::destroy_view(s);
            PostQuitMessage(0);
            return 0;
        }
        if msg == WM_TIMER {
            // Pre-match like LBUTTON/CLOSE: the match WM_TIMER arm was
            // observed never to execute in CI (108 timer entries, no arm
            // logs, timer never killed), so the status/pending-rename
            // retry runs here where execution is proven.
            if wp == 77 {
                on_timer77(s, hwnd);
            } else if wp == 78 {
                browser::on_refresh_timer(s);
            }
            return 0;
        }
        if msg == WM_FE_SHELLNOTIFY {
            browser::on_shell_notify(s, wp, lp);
            return 0;
        }
        if msg == WM_FE_SELCHANGED {
            s.selection_pending = false;
            commands::update_command_states(s);
            commands::update_status(s);
            s.invalidate();
            return 0;
        }
        if msg == reload_msg() {
            // Settings rewrote MICPEShellthemes.mic: re-read the unified
            // theme and repaint without restarting the window.
            winrust_common::style::reload();
            s.theme = load_theme();
            chrome::apply_listview_colors(s);
            s.invalidate();
            return 0;
        }
        if msg == WM_CTLCOLORSTATIC {
            let hdc = wp as HDC;
            SetBkColor(hdc, s.theme.bg);
            SetTextColor(hdc, s.theme.text2);
            return brush_for(s.theme.bg) as LRESULT;
        }
        if msg == WM_CTLCOLOREDIT {
            let hdc = wp as HDC;
            SetBkColor(hdc, s.theme.field_bg);
            SetTextColor(hdc, s.theme.text);
            return brush_for(s.theme.field_bg) as LRESULT;
        }
        if msg == WM_COMMAND {
            let id = (wp & 0xFFFF) as usize;
            let code = ((wp >> 16) & 0xFFFF) as u32;
            if id == IDC_SEARCH && code == EN_CHANGE {
                let mut buf = [0u16; 256];
                GetWindowTextW(s.h_search_edit, buf.as_mut_ptr(), 256);
                let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
                s.search_text = String::from_utf16_lossy(&buf[..len]);
                log(&format!("search EN_CHANGE text='{}'", s.search_text));
                commands::apply_search_filter(s);
            }
            return 0;
        }
        if msg == WM_LBUTTONDOWN {
            log("LBUTTONDOWN pre-match handler");
            let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            let (zone, sub) = chrome::hit_test(s, pt);
            log(&format!("LBUTTONDOWN pt={} ,{} zone={zone} sub={sub}", pt.x, pt.y));
            s.press_zone = zone;
            s.press_sub = sub;
            if zone != chrome::ZONE_NONE { SetCapture(hwnd); }
            s.invalidate();
            return 0;
        }
        if msg == WM_LBUTTONUP {
            log("LBUTTONUP pre-match handler");
            if s.drag_ht != 0 {
                log(&format!("drag end ht={} (client up)", s.drag_ht));
                drag_end(s);
                return 0;
            }
            let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            let (zone, sub) = chrome::hit_test(s, pt);
            let (pz, ps) = (s.press_zone, s.press_sub);
            s.press_zone = chrome::ZONE_NONE;
            s.press_sub = -1;
            ReleaseCapture();
            s.invalidate();
            log(&format!("LBUTTONUP pt={} ,{} zone={zone} sub={sub} press={pz}/{ps}", pt.x, pt.y));
            if zone == pz && zone != chrome::ZONE_NONE {
                chrome::on_click(s, zone, sub, ps);
            }
            return 0;
        }
        match msg {
            // The client area is the whole window (our caption is
            // client-drawn); WM_NCCALCSIZE returning 0 keeps it so
            // for both wParam forms.
            WM_NCCALCSIZE => 0,
            WM_NCHITTEST => chrome::nc_hit_test(s, lp),
            // Fully ours: no system NC painting at all (returning 0
            // without DefWindowProc). The caption row is repainted
            // by WM_PAINT; activation/text/icon changes force that
            // repaint synchronously (see the pre-match handlers).
            WM_NCPAINT => 0,
            WM_NCACTIVATE => {
                s.active = wp != 0;
                force_frame_repaint(hwnd);
                1
            }
            WM_WINDOWPOSCHANGED => {
                let r = DefWindowProcW(hwnd, msg, wp, lp);
                let pos = &*(lp as *const WINDOWPOS);
                if pos.flags & SWP_FRAMECHANGED != 0 {
                    force_frame_repaint(hwnd);
                }
                r
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let mem = CreateCompatibleDC(hdc);
                let bmp = CreateCompatibleBitmap(hdc, rc.right - rc.left, rc.bottom - rc.top);
                let ob = SelectObject(mem, bmp);
                chrome::paint(s, mem);
                BitBlt(hdc, 0, 0, rc.right - rc.left, rc.bottom - rc.top, mem, 0, 0, SRCCOPY);
                SelectObject(mem, ob);
                DeleteObject(bmp);
                DeleteDC(mem);
                EndPaint(hwnd, &ps);
                0
            }
            WM_SIZE => {
                chrome::layout(s);
                chrome::apply_corner(s);
                // Frame repaint with the client paint: a resize
                // must never leave a system-drawn frame strip.
                RedrawWindow(hwnd, null_mut(), null_mut(), RDW_FRAME | RDW_INVALIDATE);
                0
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lp as *mut MINMAXINFO);
                mmi.ptMinTrackSize.x = s.sc(560);
                mmi.ptMinTrackSize.y = s.sc(380);
                // Maximise fills the work area, not the raw screen
                // (taskbar stays visible; v0.7.8 default geometry).
                let wa = work_area();
                mmi.ptMaxPosition.x = wa.left;
                mmi.ptMaxPosition.y = wa.top;
                mmi.ptMaxSize.x = wa.right - wa.left;
                mmi.ptMaxSize.y = wa.bottom - wa.top;
                mmi.ptMaxTrackSize.x = wa.right - wa.left;
                mmi.ptMaxTrackSize.y = wa.bottom - wa.top;
                0
            }
            WM_MOUSEMOVE => {
                if s.drag_ht != 0 {
                    drag_track(s, lp);
                    return 0;
                }
                let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                if !s.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    TrackMouseEvent(&mut tme);
                    s.tracking_mouse = true;
                }
                let (zone, sub) = chrome::hit_test(s, pt);
                if zone != s.hover_zone || sub != s.hover_sub {
                    s.hover_zone = zone;
                    s.hover_sub = sub;
                    s.invalidate();
                    chrome::update_tooltip(s, pt);
                }
                0
            }
            WM_MOUSELEAVE => {
                s.tracking_mouse = false;
                s.hover_zone = chrome::ZONE_NONE;
                s.hover_sub = -1;
                s.press_zone = chrome::ZONE_NONE;
                if !s.h_tip.is_null() { SendMessageW(s.h_tip, TTM_POP, 0, 0); }
                s.invalidate();
                0
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK | WM_MOUSEACTIVATE => {
                log(&format!("nc/mouseactivate msg=0x{msg:04X} wp={wp} lp=0x{:X}", lp as u32));
                if msg != WM_MOUSEACTIVATE && drag_begin(s, wp as i32, lp, msg == WM_NCLBUTTONDBLCLK) {
                    return 0;
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_NCLBUTTONUP | WM_CAPTURECHANGED => {
                if s.drag_ht != 0 {
                    log(&format!("drag end ht={} msg=0x{msg:04X}", s.drag_ht));
                    if msg == WM_CAPTURECHANGED {
                        s.drag_ht = 0;
                        s.drag_dbl = false;
                    } else {
                        drag_end(s);
                    }
                    return 0;
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_LBUTTONDOWN => {
                log("LBUTTONDOWN arm entered");
                let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                let (zone, sub) = chrome::hit_test(s, pt);
                log(&format!("LBUTTONDOWN pt={} ,{} zone={zone} sub={sub}", pt.x, pt.y));
                s.press_zone = zone;
                s.press_sub = sub;
                if zone != chrome::ZONE_NONE { SetCapture(hwnd); }
                s.invalidate();
                0
            }
            WM_LBUTTONUP => {
                let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                let (zone, sub) = chrome::hit_test(s, pt);
                let (pz, ps) = (s.press_zone, s.press_sub);
                s.press_zone = chrome::ZONE_NONE;
                s.press_sub = -1;
                ReleaseCapture();
                s.invalidate();
                log(&format!("LBUTTONUP pt={} ,{} zone={zone} sub={sub} press={pz}/{ps}", pt.x, pt.y));
                if zone == pz && zone != chrome::ZONE_NONE {
                    chrome::on_click(s, zone, sub, ps);
                }
                0
            }
            WM_MOUSEWHEEL => {
                let mut pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                ScreenToClient(hwnd, &mut pt);
                if s.nav_visible && chrome::pt_in(&s.rc_nav, pt) {
                    let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
                    let max_scroll = (chrome::nav_total_h(s) + s.sc(8) - (s.rc_nav.bottom - s.rc_nav.top)).max(0);
                    s.nav_scroll = (s.nav_scroll - delta / 120 * s.sc(chrome::NAV_ROW)).clamp(0, max_scroll);
                    s.invalidate();
                    return 0;
                }
                // v0.7.15: WM_MOUSEWHEEL goes to the focus window;
                // when focus sits on the frame/search box the wheel
                // over the file view was dropped by DefWindowProc
                // (field: explorer wheel dead). Forward it to the
                // listview, which scrolls natively. lp already
                // carries screen coordinates, as the listview
                // expects for WM_MOUSEWHEEL.
                if !s.h_listview.is_null() && IsWindow(s.h_listview) != 0 {
                    let vr = chrome::view_rect(s);
                    if chrome::pt_in(&vr, pt) {
                        return SendMessageW(s.h_listview, WM_MOUSEWHEEL, wp, lp);
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_COMMAND => {
                let id = (wp & 0xFFFF) as usize;
                let code = ((wp >> 16) & 0xFFFF) as u32;
                if id == IDC_SEARCH && code == EN_CHANGE {
                    let mut buf = [0u16; 256];
                    GetWindowTextW(s.h_search_edit, buf.as_mut_ptr(), 256);
                    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
                    s.search_text = String::from_utf16_lossy(&buf[..len]);
                    commands::apply_search_filter(s);
                }
                0
            }
            WM_CTLCOLORSTATIC => {
                let hdc = wp as HDC;
                SetBkColor(hdc, s.theme.bg);
                SetTextColor(hdc, s.theme.text2);
                brush_for(s.theme.bg) as LRESULT
            }
            WM_CTLCOLOREDIT => {
                let hdc = wp as HDC;
                SetBkColor(hdc, s.theme.field_bg);
                SetTextColor(hdc, s.theme.text);
                brush_for(s.theme.field_bg) as LRESULT
            }
            WM_SETFOCUS => {
                if !s.view_hwnd.is_null() { SetFocus(s.view_hwnd); }
                0
            }
            WM_SYSCOMMAND => DefWindowProcW(hwnd, msg, wp, lp),
            WM_CLOSE => {
                log("WM_CLOSE received");
                let r = DestroyWindow(hwnd);
                log(&format!("DestroyWindow ret={r}"));
                0
            }
            WM_DESTROY => {
                log("WM_DESTROY received");
                browser::destroy_view(s);
                PostQuitMessage(0);
                0
            }
            _ => {
                if msg == 0x0201 || msg == 0x0202 || msg == 0x0113 {
                    log(&format!("default arm hit msg=0x{msg:04X} WM_LBUTTONDOWN const=0x{:04X}", WM_LBUTTONDOWN));
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
    }
}

fn brush_for(color: u32) -> HBRUSH {
    use std::sync::Mutex;
    static CACHE: Mutex<Vec<(u32, usize)>> = Mutex::new(Vec::new());
    let mut v = CACHE.lock().unwrap();
    if let Some(e) = v.iter().find(|e| e.0 == color) {
        return e.1 as HBRUSH;
    }
    let b = unsafe { CreateSolidBrush(color) };
    v.push((color, b as usize));
    b
}

fn create_controls(s: &mut State) {
    unsafe {
        let inst = GetModuleHandleW(null_mut());
        s.h_addr_edit = CreateWindowExW(0, wide("EDIT").as_ptr(), wide("").as_ptr(),
            WS_CHILD | (ES_AUTOHSCROLL as u32), 0, 0, 0, 0, s.hwnd, IDC_ADDR_EDIT as HMENU, inst, null_mut());
        s.h_search_edit = CreateWindowExW(0, wide("EDIT").as_ptr(), wide("").as_ptr(),
            WS_CHILD | WS_VISIBLE | (ES_AUTOHSCROLL as u32), 0, 0, 0, 0, s.hwnd, IDC_SEARCH as HMENU, inst, null_mut());
        // v0.7.1: the search cue (搜索 {folder}) is self-drawn in
        // edit_proc from the first frame on (no v6 manifest here)
        s.h_status = CreateWindowExW(0, wide("STATIC").as_ptr(), wide("").as_ptr(),
            WS_CHILD | WS_VISIBLE | SS_LEFT | SS_CENTERIMAGE, 0, 0, 0, 0, s.hwnd, IDC_STATUS as HMENU, inst, null_mut());
        s.h_tip = CreateWindowExW(WS_EX_TOPMOST, wide("tooltips_class32").as_ptr(), null_mut(),
            WS_POPUP | 0x0001 /*TTS_NOPREFIX*/ | 0x0002 /*TTS_ALWAYSTIP*/,
            CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, s.hwnd, null_mut(), inst, null_mut());
        if !s.h_tip.is_null() {
            SendMessageW(s.h_tip, TTM_SETMAXTIPWIDTH, 0, 320);
            SendMessageW(s.h_tip, TTM_SETDELAYTIME, TTDT_INITIAL as WPARAM, 500);
        }
        // edit subclass for Enter/Esc (address + search)
        if !s.h_addr_edit.is_null() {
            SetWindowLongPtrW(s.h_addr_edit, GWLP_USERDATA, s as *mut State as isize);
            let old = SetWindowLongPtrW(s.h_addr_edit, GWLP_WNDPROC, edit_proc as isize);
            EDIT_OLD_PROC.store(old, std::sync::atomic::Ordering::Relaxed);
        }
        if !s.h_search_edit.is_null() {
            SetWindowLongPtrW(s.h_search_edit, GWLP_USERDATA, s as *mut State as isize);
            SetWindowLongPtrW(s.h_search_edit, GWLP_WNDPROC, edit_proc as isize);
        }
    }
}

static EDIT_OLD_PROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let sp = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        if !sp.is_null() {
            let s = &mut *sp;
            if msg == WM_KEYDOWN {
                if wp == VK_RETURN as WPARAM && hwnd == s.h_addr_edit {
                    commands::end_address_edit(s, true);
                    return 0;
                }
                if wp == VK_ESCAPE as WPARAM {
                    if hwnd == s.h_addr_edit {
                        commands::end_address_edit(s, false);
                    } else if hwnd == s.h_search_edit {
                        commands::clear_search(s);
                    }
                    return 0;
                }
            }
            if msg == WM_KILLFOCUS && hwnd == s.h_addr_edit && s.addr_editing {
                commands::end_address_edit(s, false);
            }
            if msg == WM_PAINT && hwnd == s.h_search_edit {
                // v0.7.1: draw the search cue ourselves — this exe has
                // no Common Controls v6 manifest, so EM_SETCUEBANNER
                // would never render. Paint normally first, then the
                // cue over the empty field.
                let old = EDIT_OLD_PROC.load(std::sync::atomic::Ordering::Relaxed);
                let r = if old != 0 {
                    CallWindowProcW(std::mem::transmute(old), hwnd, msg, wp, lp)
                } else {
                    DefWindowProcW(hwnd, msg, wp, lp)
                };
                if GetWindowTextLengthW(hwnd) == 0 {
                    let dc = GetDC(hwnd);
                    if !dc.is_null() {
                        let mut rc: RECT = std::mem::zeroed();
                        GetClientRect(hwnd, &mut rc);
                        let margins = SendMessageW(hwnd, EM_GETMARGINS, 0, 0);
                        rc.left += (margins & 0xFFFF) as i32 + 1;
                        let of = SelectObject(dc, s.font as _);
                        SetBkMode(dc, TRANSPARENT as i32);
                        SetTextColor(dc, s.theme.text2);
                        let cue = wide(&format!("搜索 {}", s.title));
                        DrawTextW(dc, cue.as_ptr(), -1, &mut rc, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
                        if !of.is_null() {
                            SelectObject(dc, of);
                        }
                        ReleaseDC(hwnd, dc);
                    }
                }
                return r;
            }
        }
        let old = EDIT_OLD_PROC.load(std::sync::atomic::Ordering::Relaxed);
        if old != 0 {
            CallWindowProcW(std::mem::transmute(old), hwnd, msg, wp, lp)
        } else {
            DefWindowProcW(hwnd, msg, wp, lp)
        }
    }
}
