//! Win11 chrome: caption, address row, command bar,
//! navigation pane, status bar, dropdown menus. All glyphs are
//! drawn with GDI strokes (no system image list, no icon font
//! dependency), following the Win11 23H2 metrics: caption row
//! 44, caption buttons 46 wide, address row 40 with 32px fields,
//! command bar 48, nav pane 240 with 38px rows. v0.7.12 absorbed
//! the tab strip, nav grouping and surface layering from the
//! Mingcodeingmiao/rust-explorer UI design (design reference only,
//! no code copied; see the round NOTES).

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::*;
use winrust_common::dynapi::dwm;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP};
use windows_sys::Win32::UI::Shell::SetWindowSubclass;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{browser, commands, ctrl_held, log, wide, CmdBtn, State};

// layout (logical px at 96 dpi)
pub const CAPTION_H: i32 = 44;
pub const CAPBTN_W: i32 = 46;
pub const ADDR_H: i32 = 40;
pub const NAVBTN: i32 = 32;
pub const FIELD_H: i32 = 32;
pub const CMDBAR_H: i32 = 48;
pub const CMDBTN_H: i32 = 36;
pub const NAV_W: i32 = 240;
pub const NAV_ROW: i32 = 38;
pub const NAV_SEP_H: i32 = 9;
pub const NAV_HDR_H: i32 = 36;
pub const STATUS_H: i32 = 24;
pub const BORDER: i32 = 8;
pub const CORNER: i32 = 8;

// hit zones
pub const ZONE_NONE: i32 = 0;
pub const ZONE_BTN_MIN: i32 = 1;
pub const ZONE_BTN_MAX: i32 = 2;
pub const ZONE_BTN_CLOSE: i32 = 3;
pub const ZONE_BACK: i32 = 4;
pub const ZONE_FORWARD: i32 = 5;
pub const ZONE_UP: i32 = 6;
pub const ZONE_CMD: i32 = 7;
pub const ZONE_CRUMB: i32 = 8;
pub const ZONE_CRUMB_CHEVRON: i32 = 9;
pub const ZONE_CRUMB_BAR: i32 = 10;
pub const ZONE_CRUMB_OVERFLOW: i32 = 11;
pub const ZONE_SEARCH: i32 = 12;
pub const ZONE_NAV: i32 = 13;
pub const ZONE_NAV_CHEVRON: i32 = 14;
pub const ZONE_NAV_HEADER: i32 = 18;

// command ids
pub const FEC_NEW: i32 = 100;
pub const FEC_CUT: i32 = 101;
pub const FEC_COPY: i32 = 102;
pub const FEC_PASTE: i32 = 103;
pub const FEC_RENAME: i32 = 104;
pub const FEC_DELETE: i32 = 105;
pub const FEC_SORT: i32 = 106;
pub const FEC_VIEW: i32 = 107;
pub const FEC_MORE: i32 = 108;
pub const FEC_REFRESH: i32 = 109;

// glyph ids
pub const G_BACK: i32 = 1;
pub const G_FORWARD: i32 = 2;
pub const G_UP: i32 = 3;
pub const G_REFRESH: i32 = 4;
pub const G_SEARCH: i32 = 5;
pub const G_NEW: i32 = 6;
pub const G_CUT: i32 = 7;
pub const G_COPY: i32 = 8;
pub const G_PASTE: i32 = 9;
pub const G_RENAME: i32 = 10;
pub const G_DELETE: i32 = 11;
pub const G_SORT: i32 = 12;
pub const G_VIEW: i32 = 13;
pub const G_MORE: i32 = 14;
pub const G_PROPS: i32 = 15;
pub const G_FOLDER: i32 = 16;
pub const G_DRIVE: i32 = 17;
pub const G_RECYCLE: i32 = 18;
pub const G_HOME: i32 = 19;
pub const G_DESKTOP: i32 = 20;
pub const G_DOC: i32 = 21;
pub const G_DOWNLOAD: i32 = 22;
pub const G_PICTURE: i32 = 23;
pub const G_MUSIC: i32 = 24;
pub const G_VIDEO: i32 = 25;
pub const G_CHEVRON_R: i32 = 26;
pub const G_CHEVRON_D: i32 = 27;
pub const G_CHEVRON_L: i32 = 28;
pub const G_CHECK: i32 = 29;
pub const G_FILE: i32 = 30;
pub const G_SHORTCUT: i32 = 31;
pub const G_MIN: i32 = 32;
pub const G_MAX: i32 = 33;
pub const G_RESTORE: i32 = 34;
pub const G_CLOSE: i32 = 35;
pub const G_OPEN: i32 = 36;
pub const G_LINK: i32 = 37;
pub const G_SHARE: i32 = 38;
pub const G_PIN: i32 = 39;
pub const G_PERSONALIZE: i32 = 40;
pub const G_GROUP: i32 = 41;
pub const G_SETTINGS: i32 = 42;
pub const G_DISPLAY: i32 = 43;
pub const G_FOLDER_ADD: i32 = 44;
pub const G_THISPC: i32 = 45;
pub const G_GALLERY: i32 = 46;
pub const G_NETWORK: i32 = 47;
pub const G_PLUS: i32 = 48;
pub const G_TASKMGR: i32 = 49;

pub fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

pub fn pt_in(rc: &RECT, pt: POINT) -> bool {
    pt.x >= rc.left && pt.x < rc.right && pt.y >= rc.top && pt.y < rc.bottom
}

fn text_width(hdc: HDC, text: &str) -> i32 {
    unsafe {
        let w = wide(text);
        let mut sz: SIZE = std::mem::zeroed();
        GetTextExtentPoint32W(hdc, w.as_ptr(), (w.len() - 1) as i32, &mut sz);
        sz.cx
    }
}

fn frame_inset(s: &State) -> i32 {
    unsafe {
        if IsZoomed(s.hwnd) != 0 {
            GetSystemMetrics(SM_CXFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER)
        } else {
            0
        }
    }
}

pub fn view_rect(s: &State) -> RECT {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(s.hwnd, &mut rc);
        let inset = frame_inset(s);
        rc.left += inset + if s.nav_visible { s.sc(NAV_W) } else { 0 };
        rc.top += inset + s.sc(CAPTION_H + ADDR_H + CMDBAR_H);
        rc.right -= inset;
        rc.bottom -= inset + s.sc(STATUS_H);
        if rc.right < rc.left { rc.right = rc.left; }
        if rc.bottom < rc.top { rc.bottom = rc.top; }
        rc
    }
}

// Shared between the window and the geometry regression checks. Input
// rectangles carry measured natural widths (including label padding).
fn position_commands(buttons: &mut [CmdBtn], bar: RECT, scale: f32) {
    let sc = |v: i32| (v as f32 * scale).round() as i32;
    let separated = |id| matches!(id, FEC_CUT | FEC_SORT | FEC_MORE);
    let space = bar.right - bar.left - 2 * sc(12)
        - buttons.len().saturating_sub(1) as i32 * sc(4)
        - buttons.iter().filter(|b| separated(b.id)).count() as i32 * sc(13);
    let natural = |b: &CmdBtn| b.rc.right - b.rc.left;
    let compact = |b: &CmdBtn| if b.dropdown { natural(b) - sc(14) } else { sc(34) };
    let tight = buttons.iter().map(natural).sum::<i32>() > space;
    // Very wide fallback fonts: keep both the glyph and dropdown indicator.
    let icons_only = tight && buttons.iter().map(compact).sum::<i32>() > space;
    let mut cx = bar.left + sc(12);
    for b in buttons {
        if separated(b.id) { cx += sc(13); }
        let width = if icons_only && b.dropdown {
            b.text = "";
            sc(48)
        } else if tight { compact(b) } else { natural(b) };
        b.rc.left = cx;
        b.rc.right = cx + width;
        cx += width + sc(4);
    }
}

fn fit_crumbs(widths: &mut [i32], available: i32, arrow: i32, overflow: i32) -> usize {
    if widths.is_empty() { return 0; }
    let mut total = widths.iter().sum::<i32>() + (widths.len() as i32 - 1) * arrow;
    let mut first = 0;
    while total > available && first + 1 < widths.len() {
        if first == 0 { total += overflow; }
        total -= widths[first] + arrow;
        first += 1;
    }
    if total > available {
        widths[first] = (widths[first] - (total - available)).max(0);
    }
    first
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn all_commands_reachable_at_minimum_width() {
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let sc = |n: i32| (n as f32 * scale).round() as i32;
            let mut buttons: Vec<_> = (FEC_NEW..=FEC_MORE).map(|id| {
                let dropdown = matches!(id, FEC_NEW | FEC_SORT | FEC_VIEW);
                CmdBtn { id, glyph: 0, text: if dropdown { "查看" } else { "" }, dropdown,
                    enabled: true, rc: rect(0, 0, sc(if dropdown { 96 } else { 40 }), sc(CMDBTN_H)) }
            }).collect();
            let bar = rect(0, 0, sc(560), sc(CMDBAR_H));
            position_commands(&mut buttons, bar, scale);
            assert!(buttons.windows(2).all(|b| b[0].rc.right <= b[1].rc.left));
            assert!(buttons.iter().all(|b| b.rc.right - b.rc.left >= sc(32)));
            let right = buttons.last().unwrap().rc.right;
            assert!(right <= bar.right - sc(4), "More ends at {right} in {}px", bar.right);
        }
    }

    #[test]
    fn long_leaf_stays_inside_address_field() {
        for mut widths in [vec![420], vec![80, 90, 420], vec![80, 80, 56]] {
            let first = fit_crumbs(&mut widths, 156, 14, 22);
            assert!(first < widths.len());
            let visible = &widths[first..];
            let occupied = visible.iter().sum::<i32>() + (visible.len() as i32 - 1) * 14
                + if first > 0 { 22 } else { 0 };
            assert!(occupied <= 156, "breadcrumb needs {occupied}px in 156px");
        }
        assert_eq!(fit_crumbs(&mut [], 156, 14, 22), 0);
        assert_eq!(fit_crumbs(&mut [80, 62], 156, 14, 22), 0);
        assert_eq!(fit_crumbs(&mut [90, 72, 50], 156, 14, 22), 2);
    }
}

pub fn layout(s: &mut State) {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(s.hwnd, &mut rc);
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let inset = frame_inset(s);
        let (x0, y0) = (inset, inset);
        let (x1, y1) = (w - inset, h - inset);
        let scale = s.scale;
        let sc = |v: i32| (v as f32 * scale).round() as i32;

        s.rc_caption = rect(x0, y0, x1 - x0, sc(CAPTION_H));
        s.rc_btn_close = rect(x1 - sc(CAPBTN_W), y0, sc(CAPBTN_W), sc(CAPTION_H));
        s.rc_btn_max = rect(x1 - sc(CAPBTN_W) * 2, y0, sc(CAPBTN_W), sc(CAPTION_H));
        s.rc_btn_min = rect(x1 - sc(CAPBTN_W) * 3, y0, sc(CAPBTN_W), sc(CAPTION_H));
        // v0.7.16: multi-tab removed (user ruling 2026-12-27).
        // The caption row carries the place icon + title only;
        // the former tab rects stay zeroed so no hit zone or
        // paint path can resurrect the strip.
        s.rc_caption_title = rect(x0 + sc(8), y0, (s.rc_btn_min.left - x0 - sc(16)).max(sc(80)), sc(CAPTION_H));

        let addr_y = y0 + sc(CAPTION_H);
        let btn_y = addr_y + (sc(ADDR_H) - sc(NAVBTN)) / 2;
        let mut bx = x0 + sc(8);
        s.rc_back = rect(bx, btn_y, sc(NAVBTN), sc(NAVBTN)); bx += sc(NAVBTN) + sc(4);
        s.rc_forward = rect(bx, btn_y, sc(NAVBTN), sc(NAVBTN)); bx += sc(NAVBTN) + sc(4);
        s.rc_up = rect(bx, btn_y, sc(NAVBTN), sc(NAVBTN)); bx += sc(NAVBTN) + sc(4);
        s.rc_refresh = rect(bx, btn_y, sc(NAVBTN), sc(NAVBTN)); bx += sc(NAVBTN) + sc(4);
        let crumb_x = bx + sc(4);
        let mut search_w = w / 4;
        search_w = search_w.clamp(sc(180), sc(360));
        let search_x = x1 - sc(8) - search_w;
        s.rc_search = rect(search_x, addr_y + (sc(ADDR_H) - sc(FIELD_H)) / 2, search_w, sc(FIELD_H));
        s.rc_crumb_bar = rect(crumb_x, addr_y + (sc(ADDR_H) - sc(FIELD_H)) / 2, search_x - sc(8) - crumb_x, sc(FIELD_H));
        if s.rc_crumb_bar.right < s.rc_crumb_bar.left + sc(60) {
            s.rc_crumb_bar.right = s.rc_crumb_bar.left + sc(60);
        }

        let cmd_y = addr_y + sc(ADDR_H);
        s.rc_cmd_bar = rect(x0, cmd_y, x1 - x0, sc(CMDBAR_H));
        let body_y = cmd_y + sc(CMDBAR_H);
        let status_y = y1 - sc(STATUS_H);
        s.rc_status = rect(x0, status_y, x1 - x0, sc(STATUS_H));
        s.rc_nav = rect(x0, body_y, if s.nav_visible { sc(NAV_W) } else { 0 }, status_y - body_y);

        // command buttons
        s.cmd_btns.clear();
        let hdc = GetDC(s.hwnd);
        let of = SelectObject(hdc, s.font);
        let specs: [(i32, i32, &'static str, bool); 9] = [
            (FEC_NEW, G_NEW, "新建", true),
            (FEC_CUT, G_CUT, "", false),
            (FEC_COPY, G_COPY, "", false),
            (FEC_PASTE, G_PASTE, "", false),
            (FEC_RENAME, G_RENAME, "", false),
            (FEC_DELETE, G_DELETE, "", false),
            (FEC_SORT, G_SORT, "排序", true),
            (FEC_VIEW, G_VIEW, "查看", true),
            (FEC_MORE, G_MORE, "", false),
        ];
        let cy = cmd_y + (sc(CMDBAR_H) - sc(CMDBTN_H)) / 2;
        for (id, glyph, text, dropdown) in specs {
            let bw = if !text.is_empty() {
                sc(34) + text_width(hdc, text) + sc(20) + sc(14)
            } else {
                sc(40)
            };
            s.cmd_btns.push(CmdBtn { id, glyph, text, dropdown, enabled: true, rc: rect(0, cy, bw, sc(CMDBTN_H)) });
        }
        position_commands(&mut s.cmd_btns, s.rc_cmd_bar, scale);
        SelectObject(hdc, of);
        ReleaseDC(s.hwnd, hdc);
        commands::update_command_states(s);

        // breadcrumb segments with left overflow collapse
        s.crumb_rects.clear();
        s.crumb_chevrons.clear();
        s.crumb_overflow = 0;
        {
            let hdc = GetDC(s.hwnd);
            let of = SelectObject(hdc, s.font_nav);
            let avail = (s.rc_crumb_bar.right - s.rc_crumb_bar.left) - sc(28) - sc(4);
            let mut widths: Vec<_> = s.crumbs.iter().enumerate().map(|(i, c)| {
                if i + 1 == s.crumbs.len() { SelectObject(hdc, s.font_semi); }
                text_width(hdc, &c.name) + sc(16)
            }).collect();
            let first = fit_crumbs(&mut widths, avail, sc(14), sc(22));
            s.crumb_overflow = first;
            let mut sx = s.rc_crumb_bar.left + sc(28);
            if first > 0 {
                s.rc_crumb_overflow = rect(sx, s.rc_crumb_bar.top + sc(4), sc(20), sc(FIELD_H) - sc(8));
                sx += sc(22);
            } else {
                s.rc_crumb_overflow = rect(0, 0, 0, 0);
            }
            for (i, &tw) in widths.iter().enumerate().skip(first) {
                s.crumb_rects.push(rect(sx, s.rc_crumb_bar.top + sc(4), tw, sc(FIELD_H) - sc(8)));
                sx += tw;
                if i + 1 < widths.len() {
                    s.crumb_chevrons.push(rect(sx, s.rc_crumb_bar.top + sc(4), sc(14), sc(FIELD_H) - sc(8)));
                    sx += sc(14);
                }
            }
            SelectObject(hdc, of);
            ReleaseDC(s.hwnd, hdc);
        }

        // child controls
        if !s.h_search_edit.is_null() {
            MoveWindow(s.h_search_edit, s.rc_search.left + sc(30), s.rc_search.top + sc(7),
                       (s.rc_search.right - s.rc_search.left) - sc(38), sc(18), 1);
        }
        if !s.h_addr_edit.is_null() && s.addr_editing {
            MoveWindow(s.h_addr_edit, s.rc_crumb_bar.left + sc(6), s.rc_crumb_bar.top + sc(7),
                       (s.rc_crumb_bar.right - s.rc_crumb_bar.left) - sc(12), sc(18), 1);
        }
        if !s.h_status.is_null() {
            MoveWindow(s.h_status, s.rc_status.left + sc(12), s.rc_status.top + sc(4),
                       ((s.rc_status.right - s.rc_status.left) * 3 / 5).max(sc(120)), sc(STATUS_H) - sc(6), 1);
        }
        if !s.view_hwnd.is_null() {
            let vr = view_rect(s);
            MoveWindow(s.view_hwnd, vr.left, vr.top, vr.right - vr.left, vr.bottom - vr.top, 1);
        }
    }
}

pub(crate) unsafe fn rounded_region(hwnd: HWND, w: i32, h: i32, diameter: i32) {
    unsafe {
        let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, diameter, diameter);
        if !rgn.is_null() && SetWindowRgn(hwnd, rgn, 1) == 0 {
            DeleteObject(rgn); // ownership transfers only on success
        }
    }
}

pub fn apply_corner(s: &State) {
    unsafe {
        let pref: u32 = 2; // DWMWCP_ROUND
        if IsZoomed(s.hwnd) != 0 || (!winrust_common::style::caption::custom()
            && dwm::set_window_attribute(s.hwnd as isize, 33, &pref as *const u32 as *const _, 4) == 0) {
            SetWindowRgn(s.hwnd, null_mut(), 1);
            return;
        }
        let mut rc: RECT = std::mem::zeroed();
        if GetWindowRect(s.hwnd, &mut rc) == 0 { return; }
        rounded_region(s.hwnd, rc.right - rc.left, rc.bottom - rc.top, s.sc(CORNER) * 2);
    }
}

/// WM_NCHITTEST for the frameless Win11 window (v0.7.8): resize
/// borders and corners (corners grab wider than the edge strip,
/// and reach inward past the rounded window region), HTCAPTION
/// over the caption drag area, HTCLIENT over the caption buttons
/// (they are client-drawn and take client mouse messages) and
/// everywhere else. DefWindowProc turns HTCAPTION/HT* sizing
/// codes into the system drag/resize loops.
pub fn nc_hit_test(s: &State, lp: LPARAM) -> LRESULT {
    unsafe {
        let pt_screen = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
        let mut rc: RECT = std::mem::zeroed();
        GetWindowRect(s.hwnd, &mut rc);
        let pt = POINT { x: pt_screen.x - rc.left, y: pt_screen.y - rc.top };
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        if IsZoomed(s.hwnd) == 0 {
            let b = s.sc(BORDER);
            let c = s.sc(BORDER * 2 + 4); // corner grab, wider than the edge strip
            let (l, r, t, bo) = (pt.x < b, pt.x >= w - b, pt.y < b, pt.y >= h - b);
            if t && pt.x < c { return HTTOPLEFT as LRESULT; }
            if t && pt.x >= w - c { return HTTOPRIGHT as LRESULT; }
            if bo && pt.x < c { return HTBOTTOMLEFT as LRESULT; }
            if bo && pt.x >= w - c { return HTBOTTOMRIGHT as LRESULT; }
            if l && pt.y < c { return HTTOPLEFT as LRESULT; }
            if r && pt.y < c { return HTTOPRIGHT as LRESULT; }
            if l && pt.y >= h - c { return HTBOTTOMLEFT as LRESULT; }
            if r && pt.y >= h - c { return HTBOTTOMRIGHT as LRESULT; }
            if l { return HTLEFT as LRESULT; }
            if r { return HTRIGHT as LRESULT; }
            if t { return HTTOP as LRESULT; }
            if bo { return HTBOTTOM as LRESULT; }
        }
        let cap_h = s.sc(CAPTION_H) + frame_inset(s);
        if pt.y < cap_h {
            let (zone, _) = hit_test(s, pt);
            if zone == ZONE_BTN_MIN || zone == ZONE_BTN_MAX || zone == ZONE_BTN_CLOSE {
                return HTCLIENT as LRESULT;
            }
            return HTCAPTION as LRESULT;
        }
        HTCLIENT as LRESULT
    }
}

/// Row height of one nav entry (v0.7.12 grouping: separators and
/// group headers are shorter than place rows).
pub fn nav_row_h(s: &State, it: &crate::NavItem) -> i32 {
    if it.separator { s.sc(NAV_SEP_H) } else if it.header { s.sc(NAV_HDR_H) } else { s.sc(NAV_ROW) }
}

pub fn nav_total_h(s: &State) -> i32 {
    s.nav.iter().map(|it| nav_row_h(s, it)).sum()
}

pub fn hit_test(s: &State, pt: POINT) -> (i32, i32) {
    if pt_in(&s.rc_btn_close, pt) { return (ZONE_BTN_CLOSE, -1); }
    if pt_in(&s.rc_btn_max, pt) { return (ZONE_BTN_MAX, -1); }
    if pt_in(&s.rc_btn_min, pt) { return (ZONE_BTN_MIN, -1); }
    if pt_in(&s.rc_back, pt) { return (ZONE_BACK, -1); }
    if pt_in(&s.rc_forward, pt) { return (ZONE_FORWARD, -1); }
    if pt_in(&s.rc_up, pt) { return (ZONE_UP, -1); }
    if pt_in(&s.rc_refresh, pt) { return (ZONE_CMD, FEC_REFRESH); }
    if pt_in(&s.rc_search, pt) { return (ZONE_SEARCH, -1); }
    if !s.addr_editing && pt_in(&s.rc_crumb_bar, pt) {
        if s.crumb_overflow > 0 && pt_in(&s.rc_crumb_overflow, pt) {
            return (ZONE_CRUMB_OVERFLOW, -1);
        }
        for i in 0..s.crumb_rects.len() {
            let ci = s.crumb_overflow as i32 + i as i32;
            if s.crumb_chevrons.get(i).is_some_and(|r| pt_in(r, pt)) { return (ZONE_CRUMB_CHEVRON, ci); }
            if pt_in(&s.crumb_rects[i], pt) { return (ZONE_CRUMB, ci); }
        }
        return (ZONE_CRUMB_BAR, -1);
    }
    for b in &s.cmd_btns {
        if pt_in(&b.rc, pt) { return (ZONE_CMD, b.id); }
    }
    if s.nav_visible && pt_in(&s.rc_nav, pt) {
        let mut y = s.rc_nav.top + s.sc(4) - s.nav_scroll;
        for (idx, it) in s.nav.iter().enumerate() {
            let h = nav_row_h(s, it);
            if pt.y >= y && pt.y < y + h {
                if it.separator { return (ZONE_NONE, -1); }
                if it.header { return (ZONE_NAV_HEADER, idx as i32); }
                if it.expandable && pt.x < s.rc_nav.left + s.sc(22) {
                    return (ZONE_NAV_CHEVRON, idx as i32);
                }
                return (ZONE_NAV, idx as i32);
            }
            y += h;
        }
        return (ZONE_NONE, -1);
    }
    (ZONE_NONE, -1)
}

pub fn on_click(s: &mut State, zone: i32, sub: i32, _ps: i32) {
    unsafe {
        match zone {
            ZONE_BTN_MIN => { ShowWindow(s.hwnd, SW_MINIMIZE); }
            ZONE_BTN_MAX => { ShowWindow(s.hwnd, if IsZoomed(s.hwnd) != 0 { SW_RESTORE } else { SW_MAXIMIZE }); }
            ZONE_BTN_CLOSE => { PostMessageW(s.hwnd, WM_CLOSE, 0, 0); }
            ZONE_NAV_HEADER => {
                s.qa_expanded = !s.qa_expanded;
                commands::rebuild_nav(s);
                layout(s);
                s.invalidate();
            }
            ZONE_BACK => { browser::go_back(s); }
            ZONE_FORWARD => { browser::go_forward(s); }
            ZONE_UP => { browser::go_up(s); }
            ZONE_CMD => match sub {
                FEC_REFRESH => {
                    if let Some(v) = &s.view { unsafe { let _ = v.Refresh(); } }
                    commands::update_status(s);
                }
                FEC_NEW => { commands::show_new_menu(s); }
                FEC_CUT => { crate::fileops::do_copy_cut(s, true); }
                FEC_COPY => { crate::fileops::do_copy_cut(s, false); }
                FEC_PASTE => { crate::fileops::do_paste(s); }
                FEC_RENAME => { commands::do_rename(s); }
                FEC_DELETE => { crate::fileops::do_delete(s, false); }
                FEC_SORT => { commands::show_sort_menu(s); }
                FEC_VIEW => { commands::show_view_menu(s); }
                FEC_MORE => { commands::show_more_menu(s); }
                _ => {}
            }
            ZONE_CRUMB => {
                if sub >= 0 && (sub as usize) < s.crumbs.len() {
                    if let Some(p) = s.crumbs[sub as usize].pidl.clone_pidl() {
                        if ctrl_held() {
                            log(&format!("ctrl+click crumb idx={sub} (new-window request)"));
                            browser::open_new_window(&p);
                        } else {
                            browser::navigate(s, p, true);
                        }
                    }
                }
            }
            ZONE_CRUMB_CHEVRON => { commands::show_crumb_menu(s, sub); }
            ZONE_CRUMB_OVERFLOW => { commands::show_crumb_overflow_menu(s); }
            ZONE_CRUMB_BAR => { commands::begin_address_edit(s); }
            ZONE_SEARCH => {
                if !s.h_search_edit.is_null() { SetFocus(s.h_search_edit); }
            }
            ZONE_NAV => {
                if sub >= 0 && (sub as usize) < s.nav.len() {
                    let it = &s.nav[sub as usize];
                    if it.enabled {
                        if let Some(p) = it.pidl.as_ref().and_then(|p| p.clone_pidl()) {
                            if ctrl_held() {
                                log(&format!("ctrl+click nav idx={sub} (new-window request)"));
                                browser::open_new_window(&p);
                            } else {
                                browser::navigate(s, p, true);
                            }
                        }
                    }
                }
            }
            ZONE_NAV_CHEVRON => {
                if sub >= 0 && (sub as usize) < s.nav.len() {
                    s.nav[sub as usize].expanded = !s.nav[sub as usize].expanded;
                    commands::rebuild_nav(s);
                    layout(s);
                    s.invalidate();
                }
            }
            _ => {}
        }
    }
}

pub fn update_tooltip(s: &State, pt: POINT) {
    unsafe {
        if s.h_tip.is_null() { return; }
        SendMessageW(s.h_tip, TTM_POP, 0, 0);
        // v0.7.1: every chrome button carries a Chinese tooltip
        // (navigation keys and the icon-only command buttons).
        let tip: Option<&str> = match s.hover_zone {
            ZONE_BACK => Some("后退 (Alt+←)"),
            ZONE_FORWARD => Some("前进 (Alt+→)"),
            ZONE_UP => Some("上移 (Alt+↑)"),
            ZONE_CRUMB_OVERFLOW => Some("显示上级路径"),
            ZONE_CRUMB => s.crumbs.get(s.hover_sub as usize).map(|c| c.name.as_str()),
            ZONE_CMD => match s.hover_sub {
                FEC_NEW => Some("新建"),
                FEC_CUT => Some("剪切 (Ctrl+X)"),
                FEC_COPY => Some("复制 (Ctrl+C)"),
                FEC_PASTE => Some("粘贴 (Ctrl+V)"),
                FEC_RENAME => Some("重命名 (F2)"),
                FEC_DELETE => Some("删除 (Delete)"),
                FEC_SORT => Some("排序"),
                FEC_VIEW => Some("查看"),
                FEC_MORE => Some("查看更多"),
                FEC_REFRESH => Some("刷新 (F5)"),
                _ => None,
            },
            _ => None,
        };
        let Some(tip) = tip else { return };
        let mut ti: TTTOOLINFOW = std::mem::zeroed();
        ti.cbSize = std::mem::size_of::<TTTOOLINFOW>() as u32;
        ti.uFlags = TTF_TRACK | TTF_ABSOLUTE;
        ti.hwnd = s.hwnd;
        let mut w = wide(tip);
        ti.lpszText = w.as_mut_ptr();
        SendMessageW(s.h_tip, TTM_TRACKACTIVATE, 1, &ti as *const _ as LPARAM);
        let mut wr: RECT = std::mem::zeroed();
        GetWindowRect(s.hwnd, &mut wr);
        SendMessageW(s.h_tip, TTM_TRACKPOSITION, 0, ((wr.top + pt.y + s.sc(20)) << 16 | (wr.left + pt.x + s.sc(12)) & 0xFFFF) as LPARAM);
    }
}

// ---------------------------------------------------------------------------
// listview attach + colors
// ---------------------------------------------------------------------------
unsafe extern "system" fn find_lv_proc(child: HWND, lp: LPARAM) -> i32 {
    unsafe {
        let slot = lp as *mut HWND;
        let mut cls = [0u16; 64];
        GetClassNameW(child, cls.as_mut_ptr(), 64);
        let len = cls.iter().position(|&c| c == 0).unwrap_or(0);
        if String::from_utf16_lossy(&cls[..len]) == "SysListView32" {
            *slot = child;
            return 0;
        }
        1
    }
}

pub fn attach_listview(s: &mut State) {
    unsafe {
        s.h_listview = null_mut();
        if !s.view_hwnd.is_null() {
            let mut found: HWND = null_mut();
            EnumChildWindows(s.view_hwnd, Some(find_lv_proc), &mut found as *mut HWND as LPARAM);
            s.h_listview = found;
        }
        apply_listview_colors(s);
        if !s.view_hwnd.is_null() {
            SetWindowSubclass(s.view_hwnd, Some(crate::view_subclass_proc), 2, s as *mut State as usize);
        }
        if !s.h_listview.is_null() {
            // Preserve DefView's other styles. Older comctl32 ignores this
            // bit; supported builds present a single composed list frame.
            SendMessageW(s.h_listview, LVM_SETEXTENDEDLISTVIEWSTYLE,
                         LVS_EX_DOUBLEBUFFER as WPARAM, LVS_EX_DOUBLEBUFFER as LPARAM);
            // Win11 context menu: subclass the listview so right-clicks
            // render our menu surface over the system IContextMenu
            // chain (falls back to DefView's menu on any failure).
            SetWindowSubclass(s.h_listview, Some(crate::lv_subclass_proc), 1, s as *mut State as usize);
        }
    }
}

#[link(name = "uxtheme")]
unsafe extern "system" {
    fn SetWindowTheme(hwnd: HWND, sub_app_name: *const u16, sub_id_list: *const u16) -> i32;
}

pub fn apply_listview_colors(s: &State) {
    unsafe {
        if !s.h_listview.is_null() {
            // DefView resets list colors on Refresh; callers re-apply
            // after refresh/navigation. The theme name gives dark
            // scrollbars and header in dark mode.
            let app: Vec<u16> = if s.theme.dark { "DarkMode_Explorer\0".encode_utf16().collect() } else { "Explorer\0".encode_utf16().collect() };
            SetWindowTheme(s.h_listview, app.as_ptr(), std::ptr::null());
            SendMessageW(s.h_listview, LVM_SETBKCOLOR, 0, s.theme.view_bg as LPARAM);
            SendMessageW(s.h_listview, LVM_SETTEXTBKCOLOR, 0, s.theme.view_bg as LPARAM);
            SendMessageW(s.h_listview, LVM_SETTEXTCOLOR, 0, s.theme.text as LPARAM);
            let hdr = SendMessageW(s.h_listview, 0x101F, 0, 0);
            if hdr != 0 {
                let happ: Vec<u16> = if s.theme.dark { "DarkMode_ItemsView\0".encode_utf16().collect() } else { "ItemsView\0".encode_utf16().collect() };
                SetWindowTheme(hdr as HWND, happ.as_ptr(), std::ptr::null());
            }
            InvalidateRect(s.h_listview, std::ptr::null(), 1);
        }
    }
}

// ---------------------------------------------------------------------------
// painting
// ---------------------------------------------------------------------------
fn fill_rect(hdc: HDC, rc: &RECT, color: u32) {
    unsafe {
        let b = CreateSolidBrush(color);
        FillRect(hdc, rc, b);
        DeleteObject(b);
    }
}

fn fill_round(hdc: HDC, rc: &RECT, radius: i32, fill: u32, border: u32) {
    unsafe {
        let b = CreateSolidBrush(fill);
        let p = CreatePen(PS_SOLID, 1, border);
        let ob = SelectObject(hdc, b);
        let op = SelectObject(hdc, p);
        RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius * 2, radius * 2);
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        DeleteObject(b);
        DeleteObject(p);
    }
}

fn draw_text(hdc: HDC, text: &str, rc: &RECT, flags: u32) {
    unsafe {
        let w = wide(text);
        let mut r = *rc;
        DrawTextW(hdc, w.as_ptr(), (w.len() - 1) as i32, &mut r, flags);
    }
}

/// Fluent mask id for a `G_*` glyph (MIT artwork, provenance in
/// `third_party/fluentui-system-icons/PROVENANCE.json`). Every G_* id
/// 1-35 has an equivalent in the mask set.
fn glyph_fluent(glyph: i32) -> Option<u16> {
    use winrust_common::fluent_index::*;
    Some(match glyph {
        G_BACK => ICON_BACK,
        G_FORWARD => ICON_FORWARD,
        G_UP => ICON_UP,
        G_REFRESH => ICON_REFRESH,
        G_SEARCH => ICON_SEARCH,
        G_NEW => ICON_ADD,
        G_CUT => ICON_CUT,
        G_COPY => ICON_COPY,
        G_PASTE => ICON_PASTE,
        G_RENAME => ICON_RENAME,
        G_DELETE => ICON_DELETE,
        G_SORT => ICON_SORT,
        G_VIEW => ICON_VIEW,
        G_MORE => ICON_MORE,
        G_PROPS => ICON_PROPS,
        G_FOLDER => ICON_FOLDER,
        G_DRIVE => ICON_DRIVE,
        G_RECYCLE => ICON_RECYCLE,
        G_HOME => ICON_HOME,
        G_DESKTOP => ICON_DESKTOP,
        G_DOC => ICON_DOCUMENTS,
        G_DOWNLOAD => ICON_DOWNLOADS,
        G_PICTURE => ICON_PICTURES,
        G_MUSIC => ICON_MUSIC,
        G_VIDEO => ICON_VIDEOS,
        G_CHEVRON_R => ICON_CHEVRON_RIGHT,
        G_CHEVRON_D => ICON_CHEVRON_DOWN,
        G_CHEVRON_L => ICON_CHEVRON_LEFT,
        G_CHECK => ICON_CHECKMARK,
        G_FILE => ICON_FILE,
        G_SHORTCUT => ICON_SHORTCUT,
        G_MIN => ICON_MINIMIZE,
        G_MAX => ICON_MAXIMIZE,
        G_RESTORE => ICON_RESTORE,
        G_CLOSE => ICON_CLOSE,
        G_OPEN => ICON_OPEN,
        G_LINK => ICON_LINK,
        G_SHARE => ICON_SHARE,
        G_PIN => ICON_PIN,
        G_PERSONALIZE => ICON_PERSONALIZE,
        G_GROUP => ICON_GROUP,
        G_SETTINGS => ICON_SETTINGS,
        G_DISPLAY => ICON_DISPLAY,
        G_FOLDER_ADD => ICON_FOLDER_ADD,
        G_THISPC => ICON_THISPC,
        G_GALLERY => ICON_PHOTO,
        G_PLUS => ICON_ADD,
        G_TASKMGR => ICON_TASKMGR,
        _ => return None,
    })
}

/// The shell_icon::known name for a place glyph (navigation pane
/// entries, breadcrumb folders): these are shell places, not UI
/// chrome, so v0.7.3 takes their system icons by default. Action
/// glyphs (back/cut/copy/chevrons/...) stay tinted Fluent masks,
/// matching Win11's monochrome command glyphs.
fn place_known(glyph: i32) -> Option<&'static str> {
    Some(match glyph {
        G_FOLDER => "folder",
        G_DRIVE => "drive",
        // v0.7.10: This PC takes its own system icon (imageres
        // -109 via known("thispc")), not the fixed-drive glyph
        // the nav row borrowed before.
        G_THISPC => "thispc",
        G_RECYCLE => "recycle",
        G_HOME => "home",
        G_DESKTOP => "desktop",
        G_DOC => "documents",
        G_DOWNLOAD => "downloads",
        G_PICTURE => "pictures",
        G_MUSIC => "music",
        G_VIDEO => "videos",
        G_GALLERY => "gallery",
        _ => return None,
    })
}

/// Glyph in `rc`. Place glyphs (see `place_known`) draw the system
/// icon first — registry CLSID/DefaultIcon and system resources via
/// shell_icon, pixel-checked — and only fall through to the tinted
/// mask when the system chain has nothing usable (the tinted route
/// keeps the caller's colour, e.g. accent on the selected nav row).
/// All other glyphs: the built-in Fluent mask first (regular
/// variant, the caller's colour), the GDI-stroke shapes below as
/// the fallback when a mask cannot be drawn. `G_SHORTCUT` shares
/// the file mask shape, so it is always tinted accent blue to stay
/// distinct from `G_FILE` (no arrow overlay).
pub fn draw_glyph(hdc: HDC, glyph: i32, rc: RECT, color: u32) {
    // The shortcut tint stays accent blue, lightened on dark
    // surfaces like every other accent glyph (mask and the GDI
    // fallback shapes alike).
    let color = if glyph == G_SHORTCUT {
        winrust_common::style::accent_glyph_color(winrust_common::style::rgb(0, 103, 192), !winrust_common::style::style().light())
    } else {
        color
    };
    if let Some(name) = place_known(glyph) {
        let px = (rc.right - rc.left).min(rc.bottom - rc.top);
        if px > 0 {
            let (ic, src, detail) = unsafe { winrust_common::shell_icon::known_with_source_detail(name, px) };
            // v0.7.14: a seeded built-in identity ICO (the seed
            // wrote HKCU DefaultIcon -> MICPE-Shell.exe,-31x when
            // the system icon was unusable) is a real identity
            // icon and must draw; rejecting source=builtin here
            // dropped Documents/Pictures/Music to the outline
            // Fluent mask (the user's "auto fallback"). Only the
            // fluent-mask fallback keeps the tinted-mask route.
            let seeded_builtin = src == winrust_common::shell_icon::IconSource::Builtin
                && !detail.contains("fluent-mask");
            let place_route = matches!(src, winrust_common::shell_icon::IconSource::Registry | winrust_common::shell_icon::IconSource::System)
                || seeded_builtin;
            if place_route && ic != 0 {
                let x = rc.left + ((rc.right - rc.left) - px) / 2;
                let y = rc.top + ((rc.bottom - rc.top) - px) / 2;
                if unsafe { winrust_common::shell_icon::draw(hdc as isize, ic, x, y, px) } {
                    return;
                }
            }
        }
    }
    if let Some(id) = glyph_fluent(glyph) {
        let px = (rc.right - rc.left).min(rc.bottom - rc.top);
        if px > 0 {
            let x = rc.left + ((rc.right - rc.left) - px) / 2;
            let y = rc.top + ((rc.bottom - rc.top) - px) / 2;
            if winrust_common::fluent::draw(hdc as isize, id, false, x, y, px, color) {
                return;
            }
        }
    }
    unsafe {
        let u = (rc.right - rc.left) as f32 / 20.0;
        let (ox, oy) = (rc.left as f32, rc.top as f32);
        let x = |v: f32| (ox + v * u) as i32;
        let y = |v: f32| (oy + v * u) as i32;
        let pen_w = if u > 0.9 { 2 } else { 1 };
        let pen = CreatePen(PS_SOLID, pen_w, color);
        let brush = CreateSolidBrush(color);
        let op = SelectObject(hdc, pen);
        let ob = SelectObject(hdc, brush);
        let line = |x1: f32, y1: f32, x2: f32, y2: f32| {
            MoveToEx(hdc, x(x1), y(y1), null_mut());
            LineTo(hdc, x(x2), y(y2));
        };
        let poly = |pts: &[(f32, f32)]| {
            let p: Vec<POINT> = pts.iter().map(|&(a, b)| POINT { x: x(a), y: y(b) }).collect();
            Polygon(hdc, p.as_ptr(), p.len() as i32);
        };
        let rect_o = |a: f32, b: f32, c: f32, d: f32| {
            let nb = SelectObject(hdc, GetStockObject(NULL_BRUSH));
            Rectangle(hdc, x(a), y(b), x(c), y(d));
            SelectObject(hdc, nb);
        };
        let rect_f = |a: f32, b: f32, c: f32, d: f32| {
            let r = RECT { left: x(a), top: y(b), right: x(c), bottom: y(d) };
            FillRect(hdc, &r, brush);
        };
        let ell_o = |a: f32, b: f32, c: f32, d: f32| {
            let nb = SelectObject(hdc, GetStockObject(NULL_BRUSH));
            Ellipse(hdc, x(a), y(b), x(c), y(d));
            SelectObject(hdc, nb);
        };
        let ell_f = |a: f32, b: f32, c: f32, d: f32| {
            Ellipse(hdc, x(a), y(b), x(c), y(d));
        };
        let arc = |a: f32, b: f32, c: f32, d: f32, sx: f32, sy: f32, ex: f32, ey: f32| {
            Arc(hdc, x(a), y(b), x(c), y(d), x(sx), y(sy), x(ex), y(ey));
        };
        match glyph {
            G_BACK => { line(14.0, 4.0, 7.0, 10.0); line(7.0, 10.0, 14.0, 16.0); line(7.0, 10.0, 17.0, 10.0); }
            G_OPEN => { poly(&[(3.0, 6.0), (8.0, 6.0), (10.0, 8.5), (17.0, 8.5), (17.0, 16.0), (3.0, 16.0)]); line(11.0, 4.0, 17.0, 4.0); line(17.0, 4.0, 17.0, 10.0); line(17.0, 4.0, 12.0, 9.0); }
            G_LINK => { rect_o(3.0, 7.0, 11.0, 15.0); rect_o(9.0, 5.0, 17.0, 13.0); }
            G_SHARE => { ell_f(4.0, 8.5, 7.0, 11.5); ell_f(13.0, 3.0, 16.0, 6.0); ell_f(13.0, 14.0, 16.0, 17.0); line(6.5, 9.5, 13.5, 5.0); line(6.5, 10.5, 13.5, 15.0); }
            G_PIN => { poly(&[(10.0, 3.0), (13.0, 7.0), (13.0, 12.0), (7.0, 12.0), (7.0, 7.0)]); line(10.0, 12.0, 10.0, 17.0); }
            G_PERSONALIZE => { poly(&[(13.5, 3.5), (16.5, 6.5), (9.0, 14.0), (5.0, 15.0), (6.0, 11.0)]); line(4.0, 17.5, 16.0, 17.5); }
            G_GROUP => { rect_o(3.0, 5.0, 17.0, 9.0); rect_o(3.0, 11.0, 17.0, 15.0); }
            G_SETTINGS => { ell_o(6.5, 6.5, 13.5, 13.5); line(10.0, 3.0, 10.0, 5.5); line(10.0, 14.5, 10.0, 17.0); line(3.0, 10.0, 5.5, 10.0); line(14.5, 10.0, 17.0, 10.0); }
            G_DISPLAY => { rect_o(3.0, 4.0, 17.0, 14.0); line(7.0, 17.0, 13.0, 17.0); line(10.0, 14.0, 10.0, 17.0); }
            G_FOLDER_ADD => { poly(&[(2.5, 6.0), (7.5, 6.0), (9.5, 8.5), (17.5, 8.5), (17.5, 16.0), (2.5, 16.0)]); line(14.5, 11.0, 14.5, 15.0); line(12.5, 13.0, 16.5, 13.0); }
            G_FORWARD => { line(6.0, 4.0, 13.0, 10.0); line(13.0, 10.0, 6.0, 16.0); line(3.0, 10.0, 13.0, 10.0); }
            G_UP => { line(10.0, 16.0, 10.0, 5.0); line(4.5, 10.0, 10.0, 4.0); line(15.5, 10.0, 10.0, 4.0); }
            G_REFRESH => { arc(4.0, 4.0, 16.0, 16.0, 16.0, 7.0, 10.0, 4.0); poly(&[(16.0, 3.0), (16.5, 8.5), (11.5, 7.0)]); }
            G_SEARCH => { ell_o(3.0, 3.0, 13.0, 13.0); line(11.5, 11.5, 17.0, 17.0); }
            G_NEW => { ell_o(3.0, 3.0, 17.0, 17.0); line(10.0, 6.5, 10.0, 13.5); line(6.5, 10.0, 13.5, 10.0); }
            G_CUT => { ell_o(2.5, 3.0, 7.5, 8.0); ell_o(2.5, 12.0, 7.5, 17.0); line(6.5, 7.0, 17.0, 16.0); line(6.5, 13.0, 17.0, 4.0); }
            G_COPY => { rect_o(6.0, 6.0, 16.0, 17.0); line(6.0, 6.0, 6.0, 3.5); line(6.0, 3.5, 13.0, 3.5); line(13.0, 3.5, 13.0, 6.0); }
            G_PASTE => { rect_o(4.5, 4.5, 15.5, 17.0); rect_f(7.5, 2.5, 12.5, 6.0); }
            G_RENAME => { poly(&[(13.5, 3.5), (16.5, 6.5), (8.0, 15.0), (4.0, 16.0), (5.0, 12.0)]); line(4.0, 18.0, 16.0, 18.0); }
            G_DELETE => { line(4.0, 5.5, 16.0, 5.5); line(8.0, 5.5, 8.5, 3.5); line(12.0, 5.5, 11.5, 3.5); line(8.5, 3.5, 11.5, 3.5); line(5.5, 5.5, 6.5, 16.5); line(14.5, 5.5, 13.5, 16.5); line(6.5, 16.5, 13.5, 16.5); line(9.0, 8.0, 9.3, 14.0); line(11.0, 8.0, 10.7, 14.0); }
            G_SORT => { line(6.0, 3.0, 6.0, 15.0); poly(&[(3.5, 12.0), (8.5, 12.0), (6.0, 17.0)]); line(14.0, 17.0, 14.0, 5.0); poly(&[(11.5, 8.0), (16.5, 8.0), (14.0, 3.0)]); }
            G_VIEW => { rect_o(3.0, 4.0, 8.0, 9.0); rect_o(12.0, 4.0, 17.0, 9.0); rect_o(3.0, 11.0, 8.0, 16.0); rect_o(12.0, 11.0, 17.0, 16.0); }
            G_MORE => { ell_f(2.5, 8.5, 5.5, 11.5); ell_f(8.5, 8.5, 11.5, 11.5); ell_f(14.5, 8.5, 17.5, 11.5); }
            G_PROPS => { rect_o(3.5, 3.5, 16.5, 16.5); line(3.5, 8.0, 16.5, 8.0); rect_f(6.0, 11.0, 9.0, 14.0); }
            G_FOLDER => { poly(&[(2.5, 6.0), (7.5, 6.0), (9.5, 8.5), (17.5, 8.5), (17.5, 16.0), (2.5, 16.0)]); }
            G_DRIVE => { rect_o(2.5, 7.0, 17.5, 15.0); line(2.5, 12.0, 17.5, 12.0); ell_f(14.5, 13.2, 16.3, 14.8); }
            G_THISPC => { rect_o(2.5, 4.0, 17.5, 14.0); line(7.0, 17.0, 13.0, 17.0); line(10.0, 14.0, 10.0, 17.0); }
            G_RECYCLE => { line(4.0, 5.5, 16.0, 5.5); line(5.5, 5.5, 6.5, 16.5); line(14.5, 5.5, 13.5, 16.5); line(6.5, 16.5, 13.5, 16.5); poly(&[(10.0, 8.5), (12.0, 11.0), (8.0, 11.0)]); }
            G_HOME => { poly(&[(3.0, 10.0), (10.0, 3.5), (17.0, 10.0)]); rect_o(5.5, 9.0, 14.5, 16.5); }
            G_DESKTOP => { rect_o(2.5, 4.0, 17.5, 14.0); line(7.0, 17.0, 13.0, 17.0); line(10.0, 14.0, 10.0, 17.0); }
            G_DOC => { poly(&[(5.0, 2.5), (12.0, 2.5), (15.0, 5.5), (15.0, 17.5), (5.0, 17.5)]); line(12.0, 2.5, 12.0, 5.5); line(12.0, 5.5, 15.0, 5.5); line(7.5, 9.0, 12.5, 9.0); line(7.5, 12.0, 12.5, 12.0); }
            G_DOWNLOAD => { line(10.0, 3.0, 10.0, 12.0); poly(&[(5.5, 8.5), (14.5, 8.5), (10.0, 13.5)]); line(4.0, 16.5, 16.0, 16.5); }
            G_PICTURE => { rect_o(3.0, 4.0, 17.0, 16.0); ell_f(6.5, 6.5, 9.0, 9.0); poly(&[(4.0, 15.0), (9.0, 9.5), (12.0, 12.5), (14.0, 10.5), (16.0, 15.0)]); }
            G_MUSIC => { line(8.0, 15.0, 8.0, 5.0); line(15.0, 13.0, 15.0, 3.5); line(8.0, 5.0, 15.0, 3.5); ell_f(5.0, 13.5, 8.2, 16.5); ell_f(12.0, 11.5, 15.2, 14.5); }
            G_VIDEO => { rect_o(2.5, 5.5, 12.5, 14.5); poly(&[(12.5, 9.0), (17.5, 6.0), (17.5, 14.0), (12.5, 11.0)]); }
            G_CHEVRON_R => { line(7.0, 4.0, 13.0, 10.0); line(13.0, 10.0, 7.0, 16.0); }
            G_CHEVRON_D => { line(4.0, 7.0, 10.0, 13.0); line(10.0, 13.0, 16.0, 7.0); }
            G_CHEVRON_L => { line(13.0, 4.0, 7.0, 10.0); line(7.0, 10.0, 13.0, 16.0); }
            G_CHECK => { line(4.0, 10.5, 8.5, 15.0); line(8.5, 15.0, 16.5, 5.0); }
            G_FILE => { poly(&[(5.0, 2.5), (12.0, 2.5), (15.0, 5.5), (15.0, 17.5), (5.0, 17.5)]); line(12.0, 2.5, 12.0, 5.5); line(12.0, 5.5, 15.0, 5.5); }
            G_SHORTCUT => { rect_o(3.0, 5.0, 14.0, 16.0); poly(&[(12.0, 3.0), (17.0, 3.0), (17.0, 8.0)]); line(17.0, 3.0, 11.5, 8.5); }
            G_MIN => { line(5.0, 10.0, 15.0, 10.0); }
            G_MAX => { rect_o(5.0, 5.0, 15.0, 15.0); }
            G_RESTORE => { rect_o(4.0, 7.0, 13.0, 16.0); line(7.0, 7.0, 7.0, 4.0); line(7.0, 4.0, 16.0, 4.0); line(16.0, 4.0, 16.0, 13.0); line(16.0, 13.0, 13.0, 13.0); }
            G_CLOSE => { line(5.0, 5.0, 15.0, 15.0); line(15.0, 5.0, 5.0, 15.0); }
            G_PLUS => { line(10.0, 4.0, 10.0, 16.0); line(4.0, 10.0, 16.0, 10.0); }
            G_GALLERY => { rect_o(3.0, 4.0, 17.0, 16.0); ell_f(6.5, 6.5, 9.0, 9.0); poly(&[(4.0, 15.0), (9.0, 9.5), (12.0, 12.5), (14.0, 10.5), (16.0, 15.0)]); }
            G_NETWORK => { ell_o(3.0, 3.0, 17.0, 17.0); line(3.0, 10.0, 17.0, 10.0); line(10.0, 3.0, 10.0, 17.0); }
            G_TASKMGR => { rect_o(2.5, 4.0, 17.5, 16.0); line(5.0, 12.0, 8.0, 12.0); line(10.0, 7.0, 12.0, 13.0); line(13.0, 10.0, 15.0, 10.0); }
            _ => {}
        }
        SelectObject(hdc, op);
        SelectObject(hdc, ob);
        DeleteObject(pen);
        DeleteObject(brush);
    }
}

fn btn_back(hdc: HDC, rc: &RECT, radius: i32, color: u32) {
    fill_round(hdc, rc, radius, color, color);
}

pub fn paint(s: &State, hdc: HDC) {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(s.hwnd, &mut rc);
        fill_rect(hdc, &rc, s.theme.bg);
        SetBkMode(hdc, TRANSPARENT as i32);
        let scale = s.scale;
        let sc = |v: i32| (v as f32 * scale).round() as i32;

        // caption (v0.7.16, tabs removed): place icon + title on
        // the plain caption row, Win11 single-window presentation.
        {
            let cap_text = if s.active { s.theme.text } else { s.theme.text2 };
            {
                let icon_rc = rect(s.rc_caption_title.left + sc(4), s.rc_caption_title.top + sc(10), sc(20), sc(20));
                let cap_glyph = if s.nav_sel >= 0 && (s.nav_sel as usize) < s.nav.len() {
                    s.nav[s.nav_sel as usize].icon
                } else { G_FOLDER };
                draw_glyph(hdc, cap_glyph, icon_rc, s.theme.accent_glyph);
                let of = SelectObject(hdc, s.font_title);
                SetTextColor(hdc, cap_text);
                let tr = rect(s.rc_caption_title.left + sc(32), s.rc_caption_title.top, (s.rc_caption_title.right - s.rc_caption_title.left) - sc(36), sc(CAPTION_H));
                draw_text(hdc, &s.title, &tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                SelectObject(hdc, of);
            }
            let zoomed = IsZoomed(s.hwnd) != 0;
            let btns = [
                (s.rc_btn_min, G_MIN, ZONE_BTN_MIN),
                (s.rc_btn_max, if zoomed { G_RESTORE } else { G_MAX }, ZONE_BTN_MAX),
                (s.rc_btn_close, G_CLOSE, ZONE_BTN_CLOSE),
            ];
            for (brc, glyph, zone) in btns {
                let hover = s.hover_zone == zone;
                let press = s.press_zone == zone;
                let mut gc = cap_text;
                if hover || press {
                    if zone == ZONE_BTN_CLOSE {
                        fill_rect(hdc, &brc, if press { winrust_common::style::rgb(180, 39, 28) } else { winrust_common::style::rgb(196, 43, 28) });
                        gc = winrust_common::style::rgb(255, 255, 255);
                    } else {
                        fill_rect(hdc, &brc, if press { s.theme.pressed } else { s.theme.hover });
                    }
                }
                let gr = rect(brc.left + (sc(CAPBTN_W) - sc(16)) / 2, brc.top + (sc(CAPTION_H) - sc(16)) / 2, sc(16), sc(16));
                draw_glyph(hdc, glyph, gr, gc);
            }
        }

        // address row
        {
            let can_up = s.pidl.as_ref().map(|p| p.size() > 2).unwrap_or(false);
            let navs = [
                (s.rc_back, G_BACK, ZONE_BACK, -1, !s.back.is_empty()),
                (s.rc_forward, G_FORWARD, ZONE_FORWARD, -1, !s.forward.is_empty()),
                (s.rc_up, G_UP, ZONE_UP, -1, can_up),
                (s.rc_refresh, G_REFRESH, ZONE_CMD, FEC_REFRESH, true),
            ];
            for (nrc, glyph, zone, sub, enabled) in navs {
                let hov = s.hover_zone == zone && (sub < 0 || s.hover_sub == sub);
                let prs = s.press_zone == zone && (sub < 0 || s.press_sub == sub);
                if enabled && hov {
                    btn_back(hdc, &nrc, sc(4), if prs { s.theme.pressed } else { s.theme.hover });
                }
                let gr = rect(nrc.left + sc(6), nrc.top + sc(6), sc(20), sc(20));
                draw_glyph(hdc, glyph, gr, if enabled { s.theme.glyph } else { s.theme.text2 });
            }
            // breadcrumb field
            fill_round(hdc, &s.rc_crumb_bar, sc(6), s.theme.field_bg, if s.addr_editing { s.theme.accent } else { s.theme.border });
            if !s.addr_editing {
                let ir = rect(s.rc_crumb_bar.left + sc(6), s.rc_crumb_bar.top + sc(6), sc(20), sc(20));
                draw_glyph(hdc, G_FOLDER, ir, s.theme.accent_glyph);
                let of = SelectObject(hdc, s.font_nav);
                if s.crumb_overflow > 0 {
                    if s.hover_zone == ZONE_CRUMB_OVERFLOW {
                        btn_back(hdc, &s.rc_crumb_overflow, sc(4), s.theme.hover);
                    }
                    let gr = rect(s.rc_crumb_overflow.left + sc(2), s.rc_crumb_overflow.top + sc(2), sc(16), sc(16));
                    draw_glyph(hdc, G_CHEVRON_L, gr, s.theme.glyph);
                }
                for i in 0..s.crumb_rects.len() {
                    let ci = s.crumb_overflow + i;
                    let last = ci + 1 == s.crumbs.len();
                    if s.hover_zone == ZONE_CRUMB && s.hover_sub == ci as i32 {
                        btn_back(hdc, &s.crumb_rects[i], sc(4), s.theme.hover);
                    }
                    SetTextColor(hdc, s.theme.text);
                    let mut tr = s.crumb_rects[i];
                    tr.left += sc(8);
                    tr.right -= sc(4);
                    let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
                    if last {
                        let bf = SelectObject(hdc, s.font_semi);
                        draw_text(hdc, &s.crumbs[ci].name, &tr, flags);
                        SelectObject(hdc, bf);
                    } else {
                        draw_text(hdc, &s.crumbs[ci].name, &tr, flags);
                        let cr = s.crumb_chevrons[i];
                        if s.hover_zone == ZONE_CRUMB_CHEVRON && s.hover_sub == ci as i32 {
                            btn_back(hdc, &cr, sc(4), s.theme.hover);
                        }
                        let gr = rect(cr.left + sc(1), cr.top + sc(4), sc(12), sc(12));
                        draw_glyph(hdc, G_CHEVRON_R, gr, s.theme.text2);
                    }
                }
                SelectObject(hdc, of);
            }
            // search field
            let search_focus = GetFocus() == s.h_search_edit;
            fill_round(hdc, &s.rc_search, sc(6), s.theme.field_bg, if search_focus { s.theme.accent } else { s.theme.border });
            let sr = rect(s.rc_search.left + sc(8), s.rc_search.top + sc(8), sc(16), sc(16));
            draw_glyph(hdc, G_SEARCH, sr, s.theme.text2);
        }

        // command bar
        {
            let of = SelectObject(hdc, s.font);
            for b in &s.cmd_btns {
                if b.id == FEC_CUT || b.id == FEC_SORT || b.id == FEC_MORE {
                    let sep = rect(b.rc.left - sc(9), b.rc.top + sc(8), 1, sc(CMDBTN_H) - sc(16));
                    fill_rect(hdc, &sep, s.theme.border);
                }
                if b.enabled && s.hover_zone == ZONE_CMD && s.hover_sub == b.id {
                    btn_back(hdc, &b.rc, sc(4), if s.press_zone == ZONE_CMD { s.theme.pressed } else { s.theme.hover });
                }
                let gc = if b.enabled { s.theme.glyph } else { s.theme.text2 };
                let gx = if b.dropdown { b.rc.left + sc(8) } else { (b.rc.left + b.rc.right - sc(20)) / 2 };
                draw_glyph(hdc, b.glyph, rect(gx, b.rc.top + sc(8), sc(20), sc(20)), gc);
                if b.dropdown {
                    SetTextColor(hdc, if b.enabled { s.theme.text } else { s.theme.text2 });
                    if !b.text.is_empty() {
                        let tr = rect(b.rc.left + sc(34), b.rc.top, (b.rc.right - b.rc.left) - sc(34) - sc(20), sc(CMDBTN_H));
                        draw_text(hdc, b.text, &tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    }
                    let cr = rect(b.rc.right - sc(16), b.rc.top + sc(12), sc(12), sc(12));
                    draw_glyph(hdc, G_CHEVRON_D, cr, gc);
                }
            }
            SelectObject(hdc, of);
            let div = rect(s.rc_cmd_bar.left, s.rc_cmd_bar.bottom - 1, s.rc_cmd_bar.right - s.rc_cmd_bar.left, 1);
            fill_rect(hdc, &div, s.theme.border);
        }

        // navigation pane (v0.7.12 grouping: home group,
        // collapsible quick-access group with pin glyphs, This PC
        // with drive children, network; separator hairlines)
        if s.nav_visible {
            let saved = SaveDC(hdc);
            IntersectClipRect(hdc, s.rc_nav.left, s.rc_nav.top, s.rc_nav.right, s.rc_nav.bottom);
            let of = SelectObject(hdc, s.font_nav);
            let mut y = s.rc_nav.top + sc(4) - s.nav_scroll;
            for i in 0..s.nav.len() {
                let it = &s.nav[i];
                let rh = nav_row_h(s, it);
                let row = rect(s.rc_nav.left + sc(4), y, sc(NAV_W) - sc(8), rh);
                y += rh;
                if row.bottom < s.rc_nav.top || row.top > s.rc_nav.bottom { continue; }
                if it.separator {
                    let sep = rect(s.rc_nav.left + sc(12), row.top + rh / 2, sc(NAV_W) - sc(24), 1);
                    fill_rect(hdc, &sep, s.theme.border);
                    continue;
                }
                let sel = i as i32 == s.nav_sel;
                if sel && !it.header {
                    btn_back(hdc, &row, sc(4), s.theme.sel_bg);
                    let bar = rect(row.left + 1, row.top + (rh - sc(18)) / 2, sc(3), sc(18));
                    fill_round(hdc, &bar, sc(2), s.theme.accent, s.theme.accent);
                } else if (s.hover_zone == ZONE_NAV || s.hover_zone == ZONE_NAV_HEADER) && s.hover_sub == i as i32 {
                    btn_back(hdc, &row, sc(4), s.theme.hover);
                }
                let indent = if it.is_drive { sc(20) } else { 0 };
                if it.expandable {
                    let cr = rect(row.left + sc(2), row.top + (rh - sc(16)) / 2, sc(16), sc(16));
                    draw_glyph(hdc, if it.expanded { G_CHEVRON_D } else { G_CHEVRON_R }, cr, s.theme.text2);
                }
                let ir = rect(row.left + sc(16) + indent, row.top + (rh - sc(20)) / 2, sc(20), sc(20));
                draw_glyph(hdc, it.icon, ir, if it.enabled { s.theme.accent_glyph } else { s.theme.text2 });
                SetTextColor(hdc, if it.enabled { s.theme.text } else { s.theme.text2 });
                let pin_w = if it.pinned { sc(24) } else { 0 };
                let tr = rect(row.left + sc(44) + indent, row.top, (row.right - row.left) - sc(48) - indent - pin_w, rh);
                if it.header {
                    let bf = SelectObject(hdc, s.font_semi);
                    draw_text(hdc, &it.name, &tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                    SelectObject(hdc, bf);
                } else {
                    draw_text(hdc, &it.name, &tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                }
                if it.pinned {
                    let pr = rect(row.right - sc(24), row.top + (rh - sc(14)) / 2, sc(14), sc(14));
                    draw_glyph(hdc, G_PIN, pr, s.theme.text2);
                }
            }
            SelectObject(hdc, of);
            RestoreDC(hdc, saved);
            let div = rect(s.rc_nav.right - 1, s.rc_nav.top, 1, s.rc_nav.bottom - s.rc_nav.top);
            fill_rect(hdc, &div, s.theme.border);
        }

        // status divider (count text lives in the STATIC child;
        // v0.7.12 paints the current view mode at the right, the
        // reference status bar's right-side information slot)
        let div = rect(s.rc_status.left, s.rc_status.top, s.rc_status.right - s.rc_status.left, 1);
        fill_rect(hdc, &div, s.theme.border);
        {
            let eff_mode = if s.pidl.as_ref().map(|p| p.is_my_computer()).unwrap_or(false) { 6 } else { s.view_mode };
            let label = match eff_mode {
                1 => "大图标",
                2 => "小图标",
                3 => "列表",
                6 => "平铺",
                8 => "内容",
                _ => "详细信息",
            };
            let of = SelectObject(hdc, s.font);
            SetTextColor(hdc, s.theme.text2);
            let tr = rect(s.rc_status.right - sc(112), s.rc_status.top, sc(100), sc(STATUS_H));
            draw_text(hdc, label, &tr, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            SelectObject(hdc, of);
        }
    }
}

// ---------------------------------------------------------------------------
// dropdown menu (rounded, hover, checks, icons, keyboard)
// ---------------------------------------------------------------------------
pub struct MenuItem {
    pub id: i32,
    pub text: String,
    pub glyph: i32,
    pub checked: bool,
    pub enabled: bool,
    pub separator: bool,
    pub pidl: Option<crate::Pidl>,
}

impl MenuItem {
    pub fn new(id: i32, text: &str, glyph: i32) -> MenuItem {
        MenuItem { id, text: text.to_string(), glyph, checked: false, enabled: true, separator: false, pidl: None }
    }
    pub fn sep() -> MenuItem {
        MenuItem { id: -1, text: String::new(), glyph: 0, checked: false, enabled: false, separator: true, pidl: None }
    }
}

struct MenuState {
    items: Vec<MenuItem>,
    theme: crate::Theme,
    font: HFONT,
    scale: f32,
    hover: i32,
    scroll: i32,
    result: i32,
    done: bool,
}

impl MenuState {
    fn row(&self) -> i32 { (32.0 * self.scale).round() as i32 }
    fn visible(&self) -> i32 { (self.items.len() as i32).min(14) }
    fn item_at(&self, pt: POINT) -> i32 {
        let y = pt.y - (6.0 * self.scale).round() as i32;
        if y < 0 || y >= self.visible() * self.row() { return -1; }
        let idx = self.scroll + y / self.row();
        if idx < 0 || idx as usize >= self.items.len() { -1 } else { idx }
    }
    fn paint(&self, hwnd: HWND, hdc: HDC) {
        unsafe {
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            fill_round(hdc, &rc, (8.0 * self.scale).round() as i32, self.theme.field_bg, self.theme.border);
            SetBkMode(hdc, TRANSPARENT as i32);
            let of = SelectObject(hdc, self.font);
            let sc = |v: i32| (v as f32 * self.scale).round() as i32;
            for v in 0..self.visible() {
                let i = (self.scroll + v) as usize;
                let it = &self.items[i];
                let row = rect(sc(4), sc(6) + v * self.row(), (rc.right - rc.left) - sc(8), self.row());
                if it.separator {
                    let sep = rect(row.left + sc(8), row.top + self.row() / 2, (row.right - row.left) - sc(16), 1);
                    fill_rect(hdc, &sep, self.theme.border);
                    continue;
                }
                if i as i32 == self.hover && it.enabled {
                    btn_back(hdc, &row, sc(4), self.theme.hover);
                }
                if it.checked {
                    let cr = rect(row.left + sc(6), row.top + sc(8), sc(16), sc(16));
                    draw_glyph(hdc, G_CHECK, cr, self.theme.text);
                }
                if it.glyph != 0 {
                    let gr = rect(row.left + sc(28), row.top + sc(6), sc(20), sc(20));
                    draw_glyph(hdc, it.glyph, gr, if it.enabled { self.theme.glyph } else { self.theme.text2 });
                }
                SetTextColor(hdc, if it.enabled { self.theme.text } else { self.theme.text2 });
                let tr = rect(row.left + sc(54), row.top, (row.right - row.left) - sc(60), self.row());
                draw_text(hdc, &it.text, &tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            }
            SelectObject(hdc, of);
        }
    }
}

unsafe extern "system" fn menu_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ms = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut MenuState;
        if ms.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let m = &mut *ms;
        match msg {
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let mem = CreateCompatibleDC(hdc);
                let bmp = CreateCompatibleBitmap(hdc, rc.right - rc.left, rc.bottom - rc.top);
                let ob = SelectObject(mem, bmp);
                m.paint(hwnd, mem);
                BitBlt(hdc, 0, 0, rc.right - rc.left, rc.bottom - rc.top, mem, 0, 0, SRCCOPY);
                SelectObject(mem, ob);
                DeleteObject(bmp);
                DeleteDC(mem);
                EndPaint(hwnd, &ps);
                0
            }
            WM_ERASEBKGND => 1,
            WM_MOUSEMOVE => {
                let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let idx = if pt_in(&rc, pt) { m.item_at(pt) } else { -1 };
                if idx != m.hover {
                    m.hover = idx;
                    InvalidateRect(hwnd, null_mut(), 0);
                }
                0
            }
            WM_LBUTTONDOWN => {
                let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                crate::log(&format!("menu LBUTTONDOWN pt={} ,{} item={}", pt.x, pt.y, m.item_at(pt)));
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                if !pt_in(&rc, pt) {
                    m.done = true;
                    return 0;
                }
                let idx = m.item_at(pt);
                if idx >= 0 {
                    let it = &m.items[idx as usize];
                    if !it.separator && it.enabled {
                        m.result = it.id;
                        m.done = true;
                    }
                }
                0
            }
            WM_RBUTTONDOWN => {
                m.done = true;
                0
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
                let max_scroll = (m.items.len() as i32 - m.visible()).max(0);
                m.scroll = (m.scroll - delta / 120).clamp(0, max_scroll);
                let mut cursor = POINT { x: 0, y: 0 };
                if GetCursorPos(&mut cursor) != 0 && ScreenToClient(hwnd, &mut cursor) != 0 {
                    let mut rc: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut rc);
                    m.hover = if pt_in(&rc, cursor) { m.item_at(cursor) } else { -1 };
                }
                InvalidateRect(hwnd, null_mut(), 0);
                0
            }
            WM_KEYDOWN => {
                match wp as u16 {
                    x if x == VK_ESCAPE => m.done = true,
                    x if x == VK_RETURN => {
                        if m.hover >= 0 {
                            let it = &m.items[m.hover as usize];
                            if !it.separator && it.enabled {
                                m.result = it.id;
                                m.done = true;
                            }
                        }
                    }
                    x if x == VK_DOWN || x == VK_UP => {
                        let dir = if x == VK_DOWN { 1 } else { -1 };
                        let idx = crate::menu::next_hover(m.items.len() as i32, m.hover, dir, |i| {
                            let it = &m.items[i as usize];
                            !it.separator && it.enabled
                        });
                        m.hover = idx;
                        if idx >= 0 && idx < m.scroll { m.scroll = idx; }
                        if idx >= m.scroll + m.visible() { m.scroll = idx - m.visible() + 1; }
                        InvalidateRect(hwnd, null_mut(), 0);
                    }
                    _ => {}
                }
                0
            }
            WM_KILLFOCUS => {
                m.done = true;
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub fn show_menu(s: &State, items: Vec<MenuItem>, anchor: RECT) -> (i32, Vec<MenuItem>) {
    unsafe {
        static REGISTERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let inst = GetModuleHandleW(null_mut());
        if !REGISTERED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let class_name = wide("MicpeFeMenuClass");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(menu_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: inst,
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: null_mut(),
                lpszMenuName: null_mut(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: null_mut(),
            };
            RegisterClassExW(&wc);
        }
        let mut m = Box::new(MenuState {
            items,
            theme: s.theme,
            font: s.font,
            scale: s.scale,
            hover: -1,
            scroll: 0,
            result: -1,
            done: false,
        });
        // measure
        let hdc = GetDC(s.hwnd);
        let of = SelectObject(hdc, s.font);
        let mut w = s.sc(200);
        for it in &m.items {
            if it.separator { continue; }
            w = w.max(text_width(hdc, &it.text) + s.sc(70));
        }
        SelectObject(hdc, of);
        ReleaseDC(s.hwnd, hdc);
        w = w.min(s.sc(360));
        let h = m.visible() * m.row() + s.sc(12);
        let mut pt = POINT { x: anchor.left, y: anchor.bottom };
        ClientToScreen(s.hwnd, &mut pt);
        let (mut x, mut y) = (pt.x, pt.y);
        let mut work: RECT = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as *mut _, 0);
        if x + w > work.right { x = work.right - w; }
        if x < work.left { x = work.left; }
        if y + h > work.bottom { y = pt.y - (anchor.bottom - anchor.top) - h; }
        if y < work.top { y = work.top; }
        let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, wide("MicpeFeMenuClass").as_ptr(), null_mut(),
            WS_POPUP, x, y, w, h, s.hwnd, null_mut(), inst, null_mut());
        if hwnd.is_null() {
            return (-1, m.items);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *m as *mut MenuState as isize);
        rounded_region(hwnd, w, h, s.sc(16));
        crate::log(&format!("show_menu at {x},{y} {w}x{h} items={}", m.items.len()));
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetCapture(hwnd);
        let mut msg: MSG = std::mem::zeroed();
        while !m.done && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == WM_LBUTTONDOWN || msg.message == WM_RBUTTONDOWN {
                let mut cp: POINT = std::mem::zeroed();
                GetCursorPos(&mut cp);
                let mut mr: RECT = std::mem::zeroed();
                GetWindowRect(hwnd, &mut mr);
                if !pt_in(&mr, cp) {
                    m.done = true;
                    break;
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        ReleaseCapture();
        DestroyWindow(hwnd);
        let result = m.result;
        crate::log(&format!("show_menu result={result}"));
        (result, m.items)
    }
}

pub fn btn_rect(s: &State, id: i32) -> RECT {
    for b in &s.cmd_btns {
        if b.id == id { return b.rc; }
    }
    rect(0, 0, 0, 0)
}
