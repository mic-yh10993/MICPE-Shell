//! MICPE-Explorer — the Win11-style file window (WinRust shell layer).
//!
//! Layering (user decision 2026-12-14): the C++ shell core is the base
//! (namespace, context-menu chain, ShellExecuteEx open chain, desktop,
//! tray, seeding); this Rust component is the shell surface — a Win11
//! file window that implements IShellBrowser and hosts the system
//! IShellView. The base launches this window through the open chain and
//! falls back to its own IShellView host window when this one cannot
//! start. GPL-3.0-or-later; layout numbers follow the Win11 23H2
//! metrics table in the round notes (Microsoft Learn / measured).

#![allow(non_snake_case)]

pub mod browser;
pub mod chrome;
pub mod commands;
pub mod menu;

use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;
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
use windows_sys::Win32::UI::Controls::{EM_GETMARGINS, EM_SETSEL, INITCOMMONCONTROLSEX, InitCommonControlsEx, ICC_LISTVIEW_CLASSES, ICC_STANDARD_CLASSES, LVHITTESTINFO, LVITEMW, LVIF_TEXT, LVIR_BOUNDS, LVIR_LABEL, LVIS_SELECTED, LVNI_SELECTED, LVM_GETEDITCONTROL, LVM_GETHEADER, LVM_GETITEMRECT, LVM_GETITEMSTATE, LVM_GETITEMTEXTW, LVM_GETNEXTITEM, LVM_HITTEST, TTM_POP, TTM_SETDELAYTIME, TTM_SETMAXTIPWIDTH, TTDT_INITIAL};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------
pub fn wide(s: &str) -> Vec<u16> {
    OsString::from(s).encode_wide().chain(std::iter::once(0)).collect()
}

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
    pub fn is_my_computer(&self) -> bool {
        unsafe {
            let mut pc: *mut ITEMIDLIST = null_mut();
            if SHParseDisplayName(wide("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}").as_ptr(), null_mut(), &mut pc, 0, null_mut()) == 0 && !pc.is_null() {
                let eq = ILIsEqual(self.0, pc) != 0;
                ILFree(pc);
                eq
            } else {
                false
            }
        }
    }
    /// v0.7.1: our own Chinese name for the well-known shell folders
    /// whose display name would otherwise follow the image language
    /// (This PC / Recycle Bin / Network). Breadcrumb segments and the
    /// window title use this so the own UI stays Chinese on any
    /// image; drive volume labels and folder names remain system data.
    pub fn own_name(&self) -> Option<&'static str> {
        const KNOWN: [(&str, &str); 3] = [
            ("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}", "此电脑"),
            ("::{645FF040-5081-101B-9F08-00AA002F954E}", "回收站"),
            ("::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}", "网络"),
        ];
        for (clsid, name) in KNOWN {
            unsafe {
                let mut pc: *mut ITEMIDLIST = null_mut();
                if SHParseDisplayName(wide(clsid).as_ptr(), null_mut(), &mut pc, 0, null_mut()) == 0 && !pc.is_null() {
                    let eq = ILIsEqual(self.0, pc) != 0;
                    ILFree(pc);
                    if eq {
                        return Some(name);
                    }
                }
            }
        }
        None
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
    pub glyph: u32,
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        (x + (y - x) * t) as u32
    };
    ch(0) | ch(8) << 8 | ch(16) << 16
}

pub fn load_theme() -> Theme {
    let p = winrust_common::style::pal();
    let light = winrust_common::style::style().light();
    Theme {
        dark: !light,
        bg: p.bg,
        view_bg: if light { winrust_common::style::rgb(255, 255, 255) } else { mix(p.bg, p.text, 0.04) },
        field_bg: if light { winrust_common::style::rgb(255, 255, 255) } else { mix(p.bg, p.text, 0.06) },
        text: p.text,
        text2: p.dim,
        border: p.line,
        hover: p.hover,
        pressed: p.active,
        sel_bg: p.active,
        accent: p.accent,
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
    pub scale: f32,
    // layout
    pub rc_caption: RECT,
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
    // view settings
    pub view_mode: i32,
    pub view_icon_size: i32,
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
    pub pending_new_rename: bool,
    pub status_tries: i32,
    pub probed800: bool,
    // Directory watcher stop flag (ReadDirectoryChangesW thread). Shell
    // change-notify registration returned 0 in CI, so item freshness
    // (rename labels etc.) is guaranteed by our own watcher instead.
    pub watch_stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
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

fn make_font(px: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -px, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, DEFAULT_CHARSET as u32,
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
        log("MICPE_EXPLORER_FORCE_FAIL=1: exiting 3 (fallback gate)");
        std::process::exit(3);
    }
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
    log(&format!("start target={}", target.name(SIGDN_DESKTOPABSOLUTEPARSING)));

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
            scale: 1.0,
            rc_caption: RECT::default(),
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
            view_mode: 4, // FVM_DETAILS
            view_icon_size: 48,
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
            pending_new_rename: false,
            status_tries: 0,
            probed800: false,
            watch_stop: None,
        });
        let state_ptr = Box::into_raw(state);

        // WS_CAPTION stays set even though WM_NCCALCSIZE returns 0 (no
        // system caption is drawn): without it, cross-process
        // GetWindowText returns an empty string by design, which would
        // hide the folder name from taskbar/Alt-Tab/test harnesses.
        let style = WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_CLIPCHILDREN;
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW, class.as_ptr(), wide("文件资源管理器").as_ptr(), style,
            CW_USEDEFAULT, CW_USEDEFAULT, 1100, 700, null_mut(), null_mut(), inst, state_ptr as *const _,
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
        s.font = make_font(s.sc(12));
        s.font_nav = make_font(s.sc(14));
        s.font_title = make_font(s.sc(12));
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
                        v if v == b'C' as u16 => { commands::invoke_verb(s, "copy"); return true; }
                        v if v == b'X' as u16 => { commands::invoke_verb(s, "cut"); return true; }
                        v if v == b'V' as u16 => { commands::do_paste(s); return true; }
                        _ => {}
                    }
                }
            }
        }
        false
    }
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
        if alt && vk == b'D' as u16 { commands::begin_address_edit(s); return true; }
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
        if vk == VK_F5 {
            if let Some(v) = &s.view { unsafe { let _ = v.Refresh(); } }
            commands::update_status(s);
            return true;
        }
        if vk == VK_BACK {
            if !s.h_listview.is_null() {
                let edit = SendMessageW(s.h_listview, LVM_GETEDITCONTROL, 0, 0);
                if edit != 0 { return false; }
            }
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
        log(&format!("timer77 tick tries={} count={count} pending={:?}", s.status_tries, s.pending_rename));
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
    fn ImageList_Draw(himl: *mut std::ffi::c_void, i: i32, hdc: HDC, x: i32, y: i32, style: u32) -> i32;
    fn ImageList_DrawEx(himl: *mut std::ffi::c_void, i: i32, hdc: HDC, x: i32, y: i32, cx: i32, cy: i32, bk: u32, fg: u32, style: u32) -> i32;
}

// ---------------------------------------------------------------------------
// v0.7.1: file-icon fallback. File icons come from the system chain
// first (DefView's image list); an icon that draws nothing (blank) or
// is the generic placeholder (pixel-identical to the system's generic
// document/app icon) counts as "system could not provide one" and a
// replacement icon is drawn instead. Verdicts are cached per (image
// list, index). MICPE_ICON_FORCE_FALLBACK=1 forces the fallback path
// for CI evidence.
// v0.7.3: the replacement is itself system-first — shell_icon::file
// resolves the item's registry DefaultIcon (extension -> ProgID ->
// DefaultIcon) and system resources with pixel checks before any
// built-in Fluent icon, so a PE image list failure no longer drops
// straight to built-in artwork when the registry route works.
// ---------------------------------------------------------------------------

fn icon_force_fallback() -> bool {
    static FORCE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FORCE.get_or_init(|| std::env::var_os("MICPE_ICON_FORCE_FALLBACK").is_some_and(|v| v != "0"))
}

/// 16x16 pixel signature of image-list entry `i`, drawn with
/// ImageList_Draw (the same path the listview itself uses, so the
/// list's own alpha convention is honoured); None when blank.
/// Comparing signatures rendered any other way (DrawIconEx on a
/// GetIcon copy) is unreliable: the local DefView list and the
/// system list store alpha differently and the renders diverge.
unsafe fn list_icon_signature(himl: isize, i: i32) -> Option<[u32; 1024]> {
    let px = 32;
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() {
        return Some([0xFFFF_00FF; 1024]);
    }
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = px;
    bmi.bmiHeader.biHeight = -px;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut std::ffi::c_void = null_mut();
    let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        DeleteDC(dc);
        return Some([0xFFFF_00FF; 1024]);
    }
    let old = SelectObject(dc, bmp as _);
    let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (px * px) as usize);
    pixels.fill(0xFFFF_00FF);
    // DrawEx scales to 32x32 whatever the list's native icon size is
    // (the local DefView list and the system list differ), so both
    // signatures cover the whole artwork at the same scale.
    ImageList_DrawEx(himl as *mut std::ffi::c_void, i, dc, 0, 0, px, px, 0xFFFF_FFFF, 0xFFFF_FFFF, 0x0001);
    let mut sig = [0u32; 1024];
    sig.copy_from_slice(pixels);
    let changed = pixels.iter().filter(|&&p| p != 0xFFFF_00FF).count();
    SelectObject(dc, old);
    DeleteObject(bmp as _);
    DeleteDC(dc);
    if changed < 12 { None } else { Some(sig) }
}

/// True when the shell resolves this item's icon to the generic
/// document/application artwork. Decided on the shell side: the
/// system icon index SHGetFileInfo returns for the item's path is
/// compared with the generic indexes from the same call on probe
/// names (apples to apples). Pixel comparison against DefView's
/// local list proved unreliable (the local and system lists render
/// alpha differently), and the listview's iImage values are local
/// indexes that cannot be compared with system indexes.
fn item_is_generic(s: &State, item: i32) -> bool {
    let (doc_idx, app_idx) = generic_indexes();
    if doc_idx < 0 && app_idx < 0 {
        return false;
    }
    let mut path = String::new();
    if let Some(fv) = commands::folder_view2(s) {
        unsafe {
            if let Ok(items) = fv.Items::<windows::Win32::UI::Shell::IShellItemArray>(windows::Win32::UI::Shell::SVGIO_ALLVIEW) {
                if let Ok(it) = items.GetItemAt(item as u32) {
                    if let Ok(p) = it.GetDisplayName(windows::Win32::UI::Shell::SIGDN_FILESYSPATH) {
                        path = p.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
                    }
                }
            }
        }
    }
    if path.is_empty() {
        return false;
    }
    unsafe {
        let mut fi: SHFILEINFOW = std::mem::zeroed();
        let flags = SHGFI_SYSICONINDEX | SHGFI_SMALLICON;
        if SHGetFileInfoW(wide(&path).as_ptr(), 0, &mut fi, std::mem::size_of::<SHFILEINFOW>() as u32, flags) == 0 {
            return false;
        }
        let generic = fi.iIcon == doc_idx || fi.iIcon == app_idx;
        log(&format!("icon-verdict item={item} sys_index={} doc={doc_idx} app={app_idx} generic={generic}", fi.iIcon));
        generic
    }
}

/// System image-list indexes of the generic document / generic app
/// icons, from SHGetFileInfo on probe names (same call item_is_generic
/// makes on real paths, so the indexes are directly comparable).
fn generic_indexes() -> (i32, i32) {
    static IDX: std::sync::OnceLock<(i32, i32)> = std::sync::OnceLock::new();
    *IDX.get_or_init(|| unsafe {
        let probe = |name: &str| -> i32 {
            let mut fi: SHFILEINFOW = std::mem::zeroed();
            let flags = SHGFI_SYSICONINDEX | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES;
            if SHGetFileInfoW(wide(name).as_ptr(), 0x80, &mut fi, std::mem::size_of::<SHFILEINFOW>() as u32, flags) == 0 {
                return -1;
            }
            fi.iIcon
        };
        (probe("micpe-probe.zzz9"), probe("micpe-probe.exe"))
    })
}

/// True when this item's list icon is blank or the shell resolves
/// the item to generic artwork; verdicts cached per (image list,
/// index) since items sharing an index share a type.
unsafe fn list_icon_bad(s: &State, himl: isize, i: i32, item: i32) -> bool {
    if icon_force_fallback() {
        return true;
    }
    thread_local! {
        static VERDICTS: std::cell::RefCell<std::collections::HashMap<(isize, i32), bool>> =
            std::cell::RefCell::new(std::collections::HashMap::new());
    }
    if let Some(v) = VERDICTS.with_borrow(|c| c.get(&(himl, i)).copied()) {
        return v;
    }
    let bad = item_is_generic(s, item) || list_icon_signature(himl, i).is_none();
    VERDICTS.with_borrow_mut(|c| {
        c.insert((himl, i), bad);
    });
    bad
}

/// One list item's path for icon resolution: the filesystem path
/// when it has one, else its desktop parsing name ("::{CLSID}" for
/// namespace items like This PC / Recycle Bin), which
/// shell_icon::file resolves through the registry CLSID route.
fn item_path(s: &State, item: i32) -> (String, bool) {
    let mut is_folder = false;
    let mut path = String::new();
    if let Some(fv) = commands::folder_view2(s) {
        unsafe {
            if let Ok(items) = fv.Items::<windows::Win32::UI::Shell::IShellItemArray>(windows::Win32::UI::Shell::SVGIO_ALLVIEW) {
                if let Ok(it) = items.GetItemAt(item as u32) {
                    if let Ok(attrs) = it.GetAttributes(windows::Win32::System::SystemServices::SFGAO_FOLDER) {
                        is_folder = attrs.0 & windows::Win32::System::SystemServices::SFGAO_FOLDER.0 != 0;
                    }
                    for sigdn in [windows::Win32::UI::Shell::SIGDN_FILESYSPATH, windows::Win32::UI::Shell::SIGDN_DESKTOPABSOLUTEPARSING] {
                        if let Ok(p) = it.GetDisplayName(sigdn) {
                            path = p.to_string().unwrap_or_default();
                            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
                            if !path.is_empty() {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    (path, is_folder)
}

/// Built-in icon kind for one list item (folder / drive / by extension).
fn fallback_kind(s: &State, item: i32, text: &str) -> &'static str {
    let (path, is_folder) = item_path(s, item);
    let low = path.to_lowercase();
    let b = path.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b.len() <= 3 {
        return "drive";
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

/// Draw the replacement icon for `item` centred in `rc`, used when
/// DefView's image-list icon is blank or generic. v0.7.3: the
/// replacement itself is system-first — shell_icon::file resolves
/// the item's registry DefaultIcon / system chain with pixel checks
/// (DefView's list can be broken in PE while direct extraction
/// works), and only its built-in fallback draws the Fluent icon.
/// MICPE_ICON_FORCE_FALLBACK=1 forces the built-in route inside
/// shell_icon, matching list_icon_bad's forced verdict.
unsafe fn draw_fallback_icon(hdc: HDC, s: &State, item: i32, text: &str, rc: &RECT) {
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);
    let px = w.min(h).clamp(12, 64);
    let (path, _) = item_path(s, item);
    let icon = if !path.is_empty() {
        winrust_common::shell_icon::file(&path, px)
    } else {
        winrust_common::shell_icon::known(fallback_kind(s, item, text), px)
    };
    if icon != 0 {
        DrawIconEx(hdc, rc.left + (w - px) / 2, rc.top + (h - px) / 2, icon as HICON, px, px, 0, null_mut(), DI_NORMAL);
    }
}

pub unsafe extern "system" fn view_subclass_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, refdata: usize) -> LRESULT {
    unsafe {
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
                    // v0.7.1: postpaint runs in both themes now — dark
                    // repaints labels as before; both themes replace
                    // blank/generic system icons with built-in ones.
                    if !hdc.is_null() {
                        let count = SendMessageW(lv, 0x1004, 0, 0) as i32;
                        let himl = SendMessageW(lv, 0x1002, 1, 0);
                        let font = SendMessageW(lv, WM_GETFONT, 0, 0);
                        let of = if font != 0 { SelectObject(hdc, font as _) } else { std::ptr::null_mut() };
                        SetBkMode(hdc, TRANSPARENT as i32);
                        SetTextColor(hdc, s.theme.text);
                        let mut fallback_items = 0;
                        for item in 0..count {
                            let mut lrc: RECT = std::mem::zeroed();
                            lrc.left = 2; // LVIR_LABEL
                            if SendMessageW(lv, LVM_GETITEMRECT, item as WPARAM, &mut lrc as *mut _ as LPARAM) == 0 {
                                continue;
                            }
                            let mut irc: RECT = std::mem::zeroed();
                            irc.left = 1; // LVIR_ICON
                            SendMessageW(lv, LVM_GETITEMRECT, item as WPARAM, &mut irc as *mut _ as LPARAM);
                            let st = SendMessageW(lv, LVM_GETITEMSTATE, item as WPARAM, LVIS_SELECTED as LPARAM);
                            let face = if st & LVIS_SELECTED as isize != 0 { s.theme.sel_bg } else { s.theme.view_bg };
                            let mut text = [0u16; 260];
                            let mut lvi: LVITEMW = std::mem::zeroed();
                            lvi.mask = LVIF_TEXT | 0x0002;
                            lvi.iItem = item;
                            lvi.pszText = text.as_mut_ptr();
                            lvi.cchTextMax = 260;
                            SendMessageW(lv, 0x104B, 0, &mut lvi as *mut _ as LPARAM);
                            let bad = himl != 0 && lvi.iImage >= 0 && list_icon_bad(s, himl, lvi.iImage, item);
                            if bad {
                                fallback_items += 1;
                            }
                            if s.theme.dark {
                                let brush = CreateSolidBrush(face);
                                FillRect(hdc, &lrc, brush);
                                DeleteObject(brush as _);
                                if himl != 0 && lvi.iImage >= 0 {
                                    if bad {
                                        let name = String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())]);
                                        draw_fallback_icon(hdc, s, item, &name, &irc);
                                    } else {
                                        ImageList_Draw(himl as *mut std::ffi::c_void, lvi.iImage, hdc, irc.left, irc.top, 0x0001);
                                    }
                                }
                                let mut tr = lrc;
                                tr.left += 2;
                                DrawTextW(hdc, text.as_ptr(), -1, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
                            } else if bad {
                                // light theme: DefView already drew the
                                // (blank/generic) icon; cover it with
                                // the built-in one on the item face
                                let brush = CreateSolidBrush(face);
                                FillRect(hdc, &irc, brush);
                                DeleteObject(brush as _);
                                let name = String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())]);
                                draw_fallback_icon(hdc, s, item, &name, &irc);
                            }
                        }
                        if fallback_items > 0 {
                            static LAST_FALLBACK: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
                            if LAST_FALLBACK.swap(fallback_items, std::sync::atomic::Ordering::Relaxed) != fallback_items {
                                log(&format!("icon-fallback items={fallback_items} forced={}", icon_force_fallback()));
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
                            // v0.7.1: blank/generic system icons fall
                            // back to the built-in icon for the type
                            if list_icon_bad(s, himl, lvi.iImage, item) {
                                static SUBITEM_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                                if !SUBITEM_LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                                    log(&format!("icon-fallback items=1 subitem forced={}", icon_force_fallback()));
                                }
                                let irc = RECT { left: rc.left + 2, top: rc.top + (rc.bottom - rc.top - cy) / 2, right: rc.left + 2 + cx, bottom: rc.top + (rc.bottom - rc.top - cy) / 2 + cy };
                                let name = String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())]);
                                draw_fallback_icon(hdc, s, item, &name, &irc);
                            } else {
                                ImageList_Draw(himl as *mut std::ffi::c_void, lvi.iImage, hdc, rc.left + 2, rc.top + (rc.bottom - rc.top - cy) / 2, 0x0001);
                            }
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
        if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP || msg == WM_TIMER {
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
            return r;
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
            log(&format!("TIMER pre-match wp={wp} tries={} pending={:?}", s.status_tries, s.pending_rename));
            if wp == 77 {
                on_timer77(s, hwnd);
            }
            return 0;
        }
        if msg == WM_FE_SHELLNOTIFY {
            browser::on_shell_notify(s, wp, lp);
            return 0;
        }
        if msg == WM_FE_SELCHANGED {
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
            WM_NCCALCSIZE => 0,
            WM_NCHITTEST => chrome::nc_hit_test(s, lp),
            WM_NCPAINT => 0,
            WM_NCACTIVATE => {
                s.active = wp != 0;
                s.invalidate();
                1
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
                s.invalidate();
                0
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lp as *mut MINMAXINFO);
                mmi.ptMinTrackSize.x = s.sc(560);
                mmi.ptMinTrackSize.y = s.sc(380);
                0
            }
            WM_MOUSEMOVE => {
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
            WM_NCLBUTTONDOWN | WM_MOUSEACTIVATE => {
                log(&format!("nc/mouseactivate msg=0x{msg:04X} wp={wp} lp=0x{:X}", lp as u32));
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
                    let max_scroll = (s.nav.len() as i32 * s.sc(chrome::NAV_ROW) + s.sc(8) - (s.rc_nav.bottom - s.rc_nav.top)).max(0);
                    s.nav_scroll = (s.nav_scroll - delta / 120 * s.sc(chrome::NAV_ROW)).clamp(0, max_scroll);
                    s.invalidate();
                    return 0;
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
            WM_FE_SELCHANGED => {
                commands::update_command_states(s);
                commands::update_status(s);
                s.invalidate();
                0
            }
            WM_FE_SHELLNOTIFY => {
                browser::on_shell_notify(s, wp, lp);
                0
            }
            WM_TIMER => {
                if wp == 77 { on_timer77(s, hwnd); }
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
