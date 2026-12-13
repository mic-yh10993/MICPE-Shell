// SPDX-License-Identifier: GPL-3.0-or-later
//! MICPE-Panels: the standalone quick-settings and search panels the WinXShell core launches
//! by path (MICPE-Panels.exe --quick | --search; no argument means --quick). Each panel is its
//! own window process: it sits above the taskbar (Shell_TrayWnd), closes on focus loss or Esc,
//! and exits. Backends (WLAN, BluetoothAPIs, Core Audio, LCD/WMI brightness) are probed
//! dynamically, so a PE without those services shows disabled controls instead of errors.
#![allow(unsafe_op_in_unsafe_fn)]
#[macro_use]
extern crate winrust_common;
mod apps;
mod audio;
mod bright;
mod draw;
mod paint;
mod quick;

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::{GetMonitorInfoW, InvalidateRect, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST},
    System::{
        LibraryLoader::GetModuleHandleW,
        SystemInformation::GetTickCount64,
        Threading::CreateMutexW,
    },
    UI::{HiDpi::GetDpiForSystem, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Quick,
    Search,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Tile(u8),
    WifiMore,
    Mute,
    VolSlide,
    BrightSlide,
    SoundMore,
    Gear,
    Row(usize),
}

pub struct State {
    pub mode: Mode,
    pub scale: f32,
    pub query: String,
    pub results: Vec<apps::Entry>,
    pub sel: usize,
    pub scroll: usize,
    pub over: Option<Act>,
    pub drag: u8, // 0 none, 1 volume slider, 2 brightness slider
    pub menu_open: bool,
    pub caret_on: bool,
    pub seen_active: bool,
    pub created_ms: u64,
    pub index_ver: u64,
    pub ticks: u32,
    pub sliders_seen: i32,
}

impl State {
    pub fn sc(&self, v: i32) -> i32 {
        (v as f32 * self.scale) as i32
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        mode: Mode::Quick,
        scale: 1.0,
        query: String::new(),
        results: Vec::new(),
        sel: 0,
        scroll: 0,
        over: None,
        drag: 0,
        menu_open: false,
        caret_on: true,
        seen_active: false,
        created_ms: 0,
        index_ver: 0,
        ticks: 0,
        sliders_seen: 1,
    });
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

pub fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = if args.iter().any(|a| a == "--search" || a == "search") { Mode::Search } else { Mode::Quick };
    run_mode(mode);
}

fn title_of(mode: Mode) -> &'static str {
    match mode {
        Mode::Quick => t!("快速设置", "Quick settings", ja: "クイック設定", pt: "Configurações rápidas", zh: "快速设置"),
        Mode::Search => t!("搜索", "Search", ja: "検索", pt: "Pesquisar", zh: "搜索"),
    }
}

/// One panel of each kind at a time: a second launch brings the open one forward and exits.
fn single_instance(mode: Mode) -> bool {
    unsafe {
        let name = draw::wide(match mode {
            Mode::Quick => r"Local\MICPE-Panels-Quick",
            Mode::Search => r"Local\MICPE-Panels-Search",
        });
        CreateMutexW(null_mut(), 0, name.as_ptr());
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        let (class, title) = (draw::wide("MICPE_Panels"), draw::wide(title_of(mode)));
        let h = FindWindowW(class.as_ptr(), title.as_ptr());
        if !h.is_null() {
            winrust_common::fg::force(h);
        }
        false
    }
}

/// Above the taskbar when Shell_TrayWnd is there (right-aligned for quick settings, centred for
/// search; below a top taskbar, beside a side one), else the work area's bottom-right corner.
unsafe fn place(mode: Mode, w: i32, h: i32) -> (i32, i32) {
    let mut wa: RECT = std::mem::zeroed();
    if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut _, 0) == 0 {
        wa = RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) };
    }
    let tray = FindWindowW(draw::wide("Shell_TrayWnd").as_ptr(), null());
    let (mut x, mut y) = (wa.right - w - 8, wa.bottom - h - 8); // bottom-right fallback
    if !tray.is_null() {
        let mut tr: RECT = std::mem::zeroed();
        if GetWindowRect(tray, &mut tr) != 0 {
            // the work area of the taskbar's own monitor
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(MonitorFromWindow(tray, MONITOR_DEFAULTTONEAREST), &mut mi) != 0 {
                wa = mi.rcWork;
            }
            let horizontal = (tr.right - tr.left) >= (tr.bottom - tr.top);
            if horizontal {
                let mid_y = (wa.top + wa.bottom) / 2;
                y = if tr.top >= mid_y { tr.top - h - 8 } else { tr.bottom + 8 };
                x = match mode {
                    Mode::Quick => tr.right - w - 8,
                    Mode::Search => (tr.left + tr.right - w) / 2,
                };
            } else {
                let mid_x = (wa.left + wa.right) / 2;
                x = if tr.left >= mid_x { tr.left - w - 8 } else { tr.right + 8 };
                y = wa.bottom - h - 8;
            }
        }
    }
    (x.clamp(wa.left, (wa.right - w).max(wa.left)), y.clamp(wa.top, (wa.bottom - h).max(wa.top)))
}

fn run_mode(mode: Mode) {
    if !single_instance(mode) {
        return;
    }
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        let (mut token, mut input): (usize, winrust_common::dynapi::gdip::GdiplusStartupInput) = (0, std::mem::zeroed());
        input.GdiplusVersion = 1;
        winrust_common::dynapi::gdip::GdiplusStartup(&mut token, &input, null_mut()); // for the smooth rounded shapes
        SetProcessDPIAware();
        let scale = GetDpiForSystem() as f32 / 96.0;
        with(|st| {
            st.mode = mode;
            st.scale = scale;
            st.created_ms = GetTickCount64();
        });
        match mode {
            Mode::Quick => {
                quick::refresh();
                bright::refresh();
                audio::read();
            }
            Mode::Search => apps::load(),
        }
        let (inst, class) = (GetModuleHandleW(null()), draw::wide("MICPE_Panels"));
        let wc = WNDCLASSW { style: 0, lpfnWndProc: Some(proc), cbClsExtra: 0, cbWndExtra: 0, hInstance: inst, hIcon: LoadIconW(inst, 1 as _), hCursor: LoadCursorW(null_mut(), IDC_ARROW), hbrBackground: null_mut(), lpszMenuName: null(), lpszClassName: class.as_ptr() };
        RegisterClassW(&wc);
        let (lw, lh) = paint::panel_size(mode);
        let (w, h) = ((lw as f32 * scale) as i32, (lh as f32 * scale) as i32);
        let (x, y) = place(mode, w, h);
        let hw = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED, class.as_ptr(), draw::wide(title_of(mode)).as_ptr(), WS_POPUP, x, y, w, h, null_mut(), null_mut(), inst, null());
        if hw.is_null() {
            return;
        }
        winrust_common::style::panel_chrome(hw as isize, w, h, (16.0 * scale) as i32);
        ShowWindow(hw, SW_SHOW);
        winrust_common::fg::force(hw);
        SetTimer(hw, 1, 400, None);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

/// Resizes the quick panel to its current slider count, keeping the bottom edge anchored.
unsafe fn resize_quick(hw: HWND, st: &State) {
    let (lw, lh) = paint::panel_size(Mode::Quick);
    let (w, h) = (st.sc(lw), st.sc(lh));
    let mut rc: RECT = std::mem::zeroed();
    if GetWindowRect(hw, &mut rc) == 0 {
        return;
    }
    let bottom = rc.bottom;
    SetWindowPos(hw, null_mut(), rc.left, bottom - h, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    winrust_common::style::panel_chrome(hw as isize, w, h, st.sc(16));
}

fn close(hw: HWND) {
    unsafe { DestroyWindow(hw) };
}

fn act_at(st: &State, x: i32, y: i32) -> Option<Act> {
    match st.mode {
        Mode::Quick => paint::quick_rects(&|v| st.sc(v)).into_iter().rev().find(|(rc, _)| x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom).map(|(_, a)| a),
        Mode::Search => paint::search_row_at(st, y).map(Act::Row),
    }
}

fn open_settings(page: &str) {
    use std::os::windows::process::CommandExt;
    let exe = winrust_common::sibling("MICPE-Settings.exe");
    if exe.is_file() && std::process::Command::new(&exe).args(["--page", page]).creation_flags(0x0800_0000).spawn().is_ok() {
        return;
    }
    winrust_common::settings::open(&format!("ms-settings:{page}"));
}

fn slide(st: &State, a: Act, x: i32) {
    let rs = paint::quick_rects(&|v| st.sc(v));
    let Some(&(rc, _)) = rs.iter().find(|(_, act)| *act == a) else { return };
    let f = ((x - rc.left - st.sc(8)) as f32 / (rc.right - rc.left - st.sc(16)) as f32).clamp(0.0, 1.0);
    if a == Act::VolSlide {
        if audio::current().is_some() {
            audio::set((f * 100.0).round() as i32);
        }
    } else {
        bright::set(((f * 100.0) as i32).max(1));
    }
}

/// Sends a key chord (Narrator Win+Ctrl+Enter, Magnifier Win+Plus / Win+Esc).
fn keys(vks: &[u16]) {
    unsafe {
        for &vk in vks {
            let mut i: INPUT = std::mem::zeroed();
            i.r#type = INPUT_KEYBOARD;
            i.Anonymous.ki.wVk = vk;
            SendInput(1, &i, size_of::<INPUT>() as i32);
        }
        for &vk in vks.iter().rev() {
            let mut i: INPUT = std::mem::zeroed();
            i.r#type = INPUT_KEYBOARD;
            i.Anonymous.ki.wVk = vk;
            i.Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
            SendInput(1, &i, size_of::<INPUT>() as i32);
        }
    }
}

/// The accessibility tile's menu: Narrator, Magnifier, sticky keys, filter keys (checked = on;
/// Narrator/Magnifier greyed when the exe is not in this image).
unsafe fn accessibility_menu(hw: HWND) {
    let (nar, mag) = (quick::running("Narrator.exe"), quick::running("Magnify.exe"));
    let (sticky, filter) = (quick::sticky_keys(), quick::filter_keys());
    let m = CreatePopupMenu();
    let item = |id: usize, label: &str, on: bool, enabled: bool| {
        let mut flags = MF_STRING | if on { MF_CHECKED } else { 0 };
        if !enabled {
            flags |= MF_GRAYED;
        }
        AppendMenuW(m, flags, id, draw::wide(label).as_ptr());
    };
    item(1, t!("Экранный диктор", "Narrator", ja: "ナレーター", pt: "Narrador", zh: "讲述人"), nar, quick::sys32_has("Narrator.exe"));
    item(2, t!("Экранная лупа", "Magnifier", ja: "拡大鏡", pt: "Lupa", zh: "放大镜"), mag, quick::sys32_has("Magnify.exe"));
    AppendMenuW(m, MF_SEPARATOR, 0, null());
    item(3, t!("Залипание клавиш", "Sticky keys", ja: "固定キー機能", pt: "Teclas de Aderência", zh: "粘滞键"), sticky, true);
    item(4, t!("Фильтрация ввода", "Filter keys", ja: "フィルター キー機能", pt: "Teclas de Filtro", zh: "筛选键"), filter, true);
    let mut pt: POINT = std::mem::zeroed();
    GetCursorPos(&mut pt);
    with(|st| st.menu_open = true);
    SetForegroundWindow(hw);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hw, null());
    with(|st| st.menu_open = false);
    DestroyMenu(m);
    match cmd {
        1 => keys(&[VK_LWIN, VK_CONTROL, VK_RETURN]),
        2 => keys(if mag { &[VK_LWIN, VK_ESCAPE] } else { &[VK_LWIN, VK_OEM_PLUS] }),
        3 => quick::set_keys(false, !sticky),
        4 => quick::set_keys(true, !filter),
        _ => {}
    }
}

unsafe fn run_act(hw: HWND, a: Act, x: i32) {
    match a {
        Act::VolSlide | Act::BrightSlide => {
            with(|st| {
                st.drag = if a == Act::VolSlide { 1 } else { 2 };
                slide(st, a, x);
            });
            SetCapture(hw);
        }
        Act::Mute => audio::toggle_mute(),
        Act::Tile(i) => match i {
            0 => {
                if let Some(on) = quick::wifi_on() {
                    quick::set_wifi(!on);
                }
            }
            1 => {
                if let Some(on) = quick::bluetooth() {
                    quick::set_bluetooth(!on);
                }
            }
            2 => accessibility_menu(hw),
            _ => {}
        },
        Act::WifiMore => {
            open_settings("network");
            close(hw);
        }
        Act::SoundMore => {
            open_settings("sound");
            close(hw);
        }
        Act::Gear => {
            open_settings("personalization");
            close(hw);
        }
        Act::Row(i) => {
            let e = with(|st| st.results.get(i).cloned());
            if let Some(e) = e {
                if apps::launch(&e) {
                    close(hw);
                }
            }
        }
    }
}

fn recompute(st: &mut State) {
    st.results = apps::search(&st.query);
    st.sel = st.sel.min(st.results.len().saturating_sub(1));
    let rows = paint::visible_rows(st);
    if st.sel < st.scroll {
        st.scroll = st.sel;
    } else if st.sel >= st.scroll + rows {
        st.scroll = st.sel + 1 - rows;
    }
}

fn move_sel(st: &mut State, delta: i32) {
    if st.results.is_empty() {
        return;
    }
    let n = st.results.len() as i32;
    st.sel = (st.sel as i32 + delta).clamp(0, n - 1) as usize;
    let rows = paint::visible_rows(st);
    if st.sel < st.scroll {
        st.scroll = st.sel;
    } else if st.sel >= st.scroll + rows {
        st.scroll = st.sel + 1 - rows;
    }
}

unsafe extern "system" fn proc(hw: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == winrust_common::style::msg() {
            winrust_common::style::reload();
            InvalidateRect(hw, null(), 0);
            return 0;
        }
        match msg {
            WM_PAINT => {
                STATE.with_borrow(|st| paint::paint(hw, st));
                0
            }
            WM_ERASEBKGND => 1,
            WM_ACTIVATE => {
                let active = (wp & 0xFFFF) != WA_INACTIVE as usize;
                let close_it = with(|st| {
                    if active {
                        st.seen_active = true;
                        false
                    } else {
                        // focus loss closes the panel (but not during the open grace, a menu, or a slider drag)
                        st.seen_active && !st.menu_open && st.drag == 0 && GetTickCount64().saturating_sub(st.created_ms) > 400
                    }
                });
                if close_it {
                    close(hw);
                }
                0
            }
            WM_TIMER => {
                let mut repaint = false;
                with(|st| {
                    st.ticks += 1;
                    match st.mode {
                        Mode::Quick => {
                            audio::read();
                            if st.ticks % 3 == 0 {
                                quick::refresh();
                            }
                            // the brightness probe is async: when it lands, grow the window (bottom edge stays put)
                            let s = paint::sliders();
                            if s != st.sliders_seen {
                                st.sliders_seen = s;
                                resize_quick(hw, st);
                            }
                            repaint = true;
                        }
                        Mode::Search => {
                            st.caret_on = !st.caret_on;
                            let v = apps::version();
                            if v != st.index_ver {
                                st.index_ver = v;
                                recompute(st);
                            }
                            repaint = true;
                        }
                    }
                });
                if repaint {
                    InvalidateRect(hw, null(), 0);
                }
                0
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
                with(|st| {
                    if st.drag != 0 {
                        slide(st, if st.drag == 1 { Act::VolSlide } else { Act::BrightSlide }, x);
                    } else {
                        st.over = act_at(st, x, y);
                    }
                });
                InvalidateRect(hw, null(), 0);
                0
            }
            WM_LBUTTONDOWN => {
                let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
                let a = with(|st| act_at(st, x, y));
                if let Some(a) = a {
                    run_act(hw, a, x);
                }
                InvalidateRect(hw, null(), 0);
                0
            }
            WM_LBUTTONUP => {
                let was_drag = with(|st| std::mem::replace(&mut st.drag, 0));
                if was_drag == 2 {
                    bright::set(bright::value());
                }
                ReleaseCapture();
                0
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
                with(|st| {
                    if st.mode == Mode::Search {
                        move_sel(st, if delta > 0 { -1 } else { 1 });
                    } else if audio::current().is_some() {
                        let (v, _) = audio::current().unwrap();
                        audio::set(v + if delta > 0 { 2 } else { -2 });
                    }
                });
                InvalidateRect(hw, null(), 0);
                0
            }
            WM_KEYDOWN => {
                let vk = wp as u16;
                let mut handled = true;
                let mut launch_sel: Option<apps::Entry> = None;
                if vk == VK_ESCAPE {
                    close(hw);
                } else {
                    with(|st| match (st.mode, vk) {
                        (Mode::Search, v) if v == VK_DOWN => move_sel(st, 1),
                        (Mode::Search, v) if v == VK_UP => move_sel(st, -1),
                        (Mode::Search, v) if v == VK_NEXT => move_sel(st, paint::visible_rows(st) as i32),
                        (Mode::Search, v) if v == VK_PRIOR => move_sel(st, -(paint::visible_rows(st) as i32)),
                        (Mode::Search, v) if v == VK_RETURN => {
                            launch_sel = st.results.get(st.sel).cloned();
                        }
                        (Mode::Search, v) if v == VK_BACK => {
                            st.query.pop();
                            st.sel = 0;
                            st.scroll = 0;
                            recompute(st);
                        }
                        _ => handled = false,
                    });
                }
                if let Some(e) = launch_sel {
                    if apps::launch(&e) {
                        close(hw);
                        return 0;
                    }
                }
                if handled {
                    InvalidateRect(hw, null(), 0);
                }
                0
            }
            WM_CHAR => {
                let c = wp as u32;
                with(|st| {
                    if st.mode == Mode::Search && c >= 0x20 && c != 0x7F {
                        if let Some(ch) = char::from_u32(c) {
                            st.query.push(ch);
                            st.sel = 0;
                            st.scroll = 0;
                            recompute(st);
                        }
                    }
                });
                InvalidateRect(hw, null(), 0);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hw, msg, wp, lp),
        }
    }
}
