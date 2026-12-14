//! Win11-style context menu surface over the system IContextMenu chain.
//!
//! The menu *content* always comes from IContextMenu::QueryContextMenu
//! (shell extensions keep working, IContextMenu2/3 messages are
//! forwarded for lazy submenus and owner-draw items); only the
//! *surface* is ours: rounded corners, built-in glyph icons, hover
//! pills, separators and chevrons in the unified theme. Any failure
//! falls back to the system menu (the caller logs it), never to a
//! dead right-click.

use crate::chrome;
use crate::{log, wide, State, Theme};
use std::cell::RefCell;
use std::ptr::null_mut;
use windows::core::Interface as _;
use windows::Win32::UI::Shell::{IContextMenu, IContextMenu2, IContextMenu3};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const MENU_CLASS: &str = "MicpeContextMenu";

const ID_FIRST: u32 = 1;
const ID_LAST: u32 = 0x7FFF;

#[derive(Clone)]
struct Item {
    id: u32,
    text: String,
    access: Option<char>,
    submenu: HMENU,
    disabled: bool,
    separator: bool,
    checked: bool,
    is_default: bool,
    bitmap: HBITMAP,
    owner_draw: bool,
    item_data: usize,
    glyph: i32,
    height: i32, // logical px at 96dpi
}

struct MenuState {
    items: Vec<Item>,
    hover: i32,
    width: i32,
    height: i32,
    parent: HWND,
    child: HWND,
    root: HWND,
    owner: HWND,
    theme: Theme,
    scale: f32,
    font: HFONT,
    font_bold: HFONT,
    pcm: Option<IContextMenu>,
    pcm2: Option<IContextMenu2>,
    pcm3: Option<IContextMenu3>,
    done: bool,
    result: u32,
    submenu_timer_item: i32,
}

thread_local! {
    static HOOK_ROOT: RefCell<*mut MenuState> = RefCell::new(null_mut());
}

unsafe extern "system" fn menu_mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 && (wp == WM_LBUTTONDOWN as usize || wp == WM_RBUTTONDOWN as usize || wp == WM_MBUTTONDOWN as usize) {
            let root = HOOK_ROOT.with(|r| *r.borrow());
            if !root.is_null() {
                let ms = &*(lp as *const MSLLHOOKSTRUCT);
                if !point_in_chain((*root).root, ms.pt) {
                    close_chain(&mut *root, 0);
                    return 1; // swallow the cancelling click, like TrackPopupMenu
                }
            }
        }
        CallNextHookEx(null_mut(), code, wp, lp)
    }
}

fn sc(scale: f32, v: i32) -> i32 {
    (v as f32 * scale).round() as i32
}

fn state_of(hwnd: HWND) -> *mut MenuState {
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut MenuState }
}

fn verb_glyph(verb: &str) -> i32 {
    match verb.to_ascii_lowercase().as_str() {
        "open" | "explore" => chrome::G_FOLDER,
        "openwith" | "openas" => chrome::G_VIEW,
        "cut" => chrome::G_CUT,
        "copy" => chrome::G_COPY,
        "paste" => chrome::G_PASTE,
        "delete" => chrome::G_DELETE,
        "rename" => chrome::G_RENAME,
        "properties" => chrome::G_PROPS,
        "new" => chrome::G_NEW,
        "refresh" => chrome::G_REFRESH,
        "view" | "viewmode" => chrome::G_VIEW,
        "sort" | "arrange" | "groupby" => chrome::G_SORT,
        "undo" => chrome::G_BACK,
        "link" | "createshortcut" | "shortcut" => chrome::G_SHORTCUT,
        "print" => chrome::G_DOC,
        "edit" => chrome::G_RENAME,
        "runas" => chrome::G_PROPS,
        "sendto" => chrome::G_FORWARD,
        "share" => chrome::G_FORWARD,
        _ => chrome::G_FILE,
    }
}

fn strip_access(text: &str) -> (String, Option<char>) {
    let mut out = String::new();
    let mut access = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            match chars.next() {
                Some('&') => out.push('&'),
                Some(a) => {
                    if access.is_none() {
                        access = Some(a.to_ascii_lowercase());
                    }
                    out.push(a);
                }
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    (out, access)
}

fn enumerate(hmenu: HMENU, pcm: &IContextMenu) -> Vec<Item> {
    let mut items = Vec::new();
    unsafe {
        let count = GetMenuItemCount(hmenu);
        for i in 0..count {
            let mut mii: MENUITEMINFOW = std::mem::zeroed();
            mii.cbSize = std::mem::size_of::<MENUITEMINFOW>() as u32;
            mii.fMask = MIIM_ID | MIIM_SUBMENU | MIIM_STATE | MIIM_FTYPE | MIIM_STRING | MIIM_BITMAP | MIIM_DATA;
            // first pass: text length
            GetMenuItemInfoW(hmenu, i as u32, 1, &mut mii);
            let mut buf = vec![0u16; (mii.cch as usize) + 2];
            mii.dwTypeData = buf.as_mut_ptr();
            mii.cch = buf.len() as u32;
            GetMenuItemInfoW(hmenu, i as u32, 1, &mut mii);
            let raw = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]);
            let (text, access) = strip_access(&raw);
            let separator = mii.fType & MFT_SEPARATOR != 0;
            let owner_draw = mii.fType & MFT_OWNERDRAW != 0;
            let id = mii.wID;
            let mut glyph = chrome::G_FILE;
            if !separator && id >= ID_FIRST && id <= ID_LAST {
                let mut vbuf = [0u8; 64];
                let hr = pcm.GetCommandString((id - ID_FIRST) as usize, windows::Win32::UI::Shell::GCS_VERBA, None, windows::core::PSTR(vbuf.as_mut_ptr()), 64);
                if hr.is_ok() {
                    let vlen = vbuf.iter().position(|&c| c == 0).unwrap_or(0);
                    glyph = verb_glyph(&String::from_utf8_lossy(&vbuf[..vlen]));
                }
            }
            items.push(Item {
                id,
                text,
                access,
                submenu: mii.hSubMenu,
                disabled: mii.fState & (MFS_DISABLED | MFS_GRAYED) != 0,
                separator,
                checked: mii.fState & MFS_CHECKED != 0,
                is_default: mii.fState & MFS_DEFAULT != 0,
                bitmap: mii.hbmpItem,
                owner_draw,
                item_data: mii.dwItemData,
                glyph,
                height: if separator { 9 } else { 32 },
            });
        }
    }
    items
}

fn measure(s: &mut MenuState) {
    unsafe {
        let dc = GetDC(null_mut());
        let of = SelectObject(dc, s.font);
        let mut w = sc(s.scale, 220);
        let scale = s.scale;
        // owner-draw measurements first (needs &MenuState for the
        // IContextMenu2/3 forwarding, so collect then apply)
        let mut owner_sizes: Vec<(usize, i32, i32)> = Vec::new();
        for (i, it) in s.items.iter().enumerate() {
            if it.separator || !it.owner_draw {
                continue;
            }
            let mut mis: MEASUREITEMSTRUCT = std::mem::zeroed();
            mis.CtlType = ODT_MENU;
            mis.itemID = it.id;
            mis.itemData = it.item_data;
            mis.itemHeight = sc(scale, 32) as u32;
            mis.itemWidth = sc(scale, 180) as u32;
            if handle_menu_msg(s, WM_MEASUREITEM, 0, &mut mis as *mut _ as LPARAM) {
                owner_sizes.push((i, ((mis.itemHeight as i32).max(sc(scale, 28))).min(sc(scale, 72)), (mis.itemWidth as i32) + sc(scale, 56)));
            }
        }
        for (i, h, ow) in owner_sizes {
            s.items[i].height = h;
            w = w.max(ow);
        }
        for it in s.items.iter() {
            if it.separator || it.owner_draw {
                continue;
            }
            let mut sz: SIZE = std::mem::zeroed();
            let t = wide(&it.text);
            GetTextExtentPoint32W(dc, t.as_ptr(), (t.len() - 1) as i32, &mut sz);
            w = w.max(sz.cx + sc(scale, 72));
        }
        SelectObject(dc, of);
        ReleaseDC(null_mut(), dc);
        s.width = w.min(sc(s.scale, 460));
        s.height = s.items.iter().map(|i| sc(s.scale, i.height)).sum::<i32>() + sc(s.scale, 8);
    }
}

fn handle_menu_msg(s: &MenuState, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    unsafe {
        if let Some(p3) = &s.pcm3 {
            return p3.HandleMenuMsg2(msg, windows::Win32::Foundation::WPARAM(wp), windows::Win32::Foundation::LPARAM(lp), None).is_ok();
        }
        if let Some(p2) = &s.pcm2 {
            return p2.HandleMenuMsg(msg, windows::Win32::Foundation::WPARAM(wp), windows::Win32::Foundation::LPARAM(lp)).is_ok();
        }
        false
    }
}

fn item_rect(s: &MenuState, idx: i32) -> RECT {
    let mut y = sc(s.scale, 4);
    for (i, it) in s.items.iter().enumerate() {
        let h = sc(s.scale, it.height);
        if i as i32 == idx {
            return RECT { left: 0, top: y, right: s.width, bottom: y + h };
        }
        y += h;
    }
    RECT { left: 0, top: y, right: s.width, bottom: y }
}

fn hit_item(s: &MenuState, pt: POINT) -> i32 {
    let mut y = sc(s.scale, 4);
    for (i, it) in s.items.iter().enumerate() {
        let h = sc(s.scale, it.height);
        if pt.y >= y && pt.y < y + h {
            return if it.separator { -1 } else { i as i32 };
        }
        y += h;
    }
    -1
}

fn paint(hwnd: HWND, s: &MenuState) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let mem = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, rc.right, rc.bottom);
        let ob = SelectObject(mem, bmp);
        let t = &s.theme;
        let bg = if winrust_common::style::style().light() { winrust_common::style::rgb(249, 249, 249) } else { t.bg };
        let brush = CreateSolidBrush(bg);
        FillRect(mem, &rc, brush);
        DeleteObject(brush);
        // border
        let radius = winrust_common::style::mic_theme().radius.max(4);
        let pen = CreatePen(PS_SOLID, 1, t.border);
        let op = SelectObject(mem, pen);
        let nb = SelectObject(mem, GetStockObject(NULL_BRUSH));
        RoundRect(mem, rc.left, rc.top, rc.right - 1, rc.bottom - 1, sc(s.scale, radius * 2), sc(s.scale, radius * 2));
        SelectObject(mem, nb);
        SelectObject(mem, op);
        DeleteObject(pen);
        SetBkMode(mem, TRANSPARENT as i32);
        for (i, it) in s.items.iter().enumerate() {
            let r = item_rect(s, i as i32);
            if it.separator {
                let y = (r.top + r.bottom) / 2;
                let pen = CreatePen(PS_SOLID, 1, t.border);
                let op = SelectObject(mem, pen);
                MoveToEx(mem, sc(s.scale, 38), y, null_mut());
                LineTo(mem, rc.right - sc(s.scale, 12), y);
                SelectObject(mem, op);
                DeleteObject(pen);
                continue;
            }
            if i as i32 == s.hover && !it.disabled {
                let hr2 = RECT { left: sc(s.scale, 4), top: r.top + 1, right: rc.right - sc(s.scale, 4), bottom: r.bottom - 1 };
                let b = CreateSolidBrush(t.hover);
                let op2 = SelectObject(mem, GetStockObject(NULL_PEN));
                let ob2 = SelectObject(mem, b);
                RoundRect(mem, hr2.left, hr2.top, hr2.right, hr2.bottom, sc(s.scale, 8), sc(s.scale, 8));
                SelectObject(mem, ob2);
                SelectObject(mem, op2);
                DeleteObject(b);
            }
            let icon_rc = RECT {
                left: sc(s.scale, 11),
                top: r.top + (r.bottom - r.top - sc(s.scale, 16)) / 2,
                right: sc(s.scale, 11) + sc(s.scale, 16),
                bottom: r.top + (r.bottom - r.top - sc(s.scale, 16)) / 2 + sc(s.scale, 16),
            };
            let fg = if it.disabled { t.text2 } else { t.text };
            if it.owner_draw {
                let mut dis: DRAWITEMSTRUCT = std::mem::zeroed();
                dis.CtlType = ODT_MENU;
                dis.itemID = it.id;
                dis.itemAction = ODA_DRAWENTIRE;
                dis.itemState = if i as i32 == s.hover { ODS_SELECTED } else { 0 };
                dis.hwndItem = hwnd;
                dis.hDC = mem;
                dis.rcItem = r;
                dis.itemData = it.item_data;
                if !handle_menu_msg(s, WM_DRAWITEM, 0, &mut dis as *mut _ as LPARAM) {
                    // fallback: verb text
                    let of = SelectObject(mem, s.font);
                    SetTextColor(mem, fg);
                    let mut tr = r;
                    tr.left = sc(s.scale, 38);
                    let txt = wide(&it.text);
                    DrawTextW(mem, txt.as_ptr(), -1, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
                    SelectObject(mem, of);
                }
                continue;
            }
            if !it.bitmap.is_null() && it.bitmap as isize != -1 {
                let mdc = CreateCompatibleDC(mem);
                let obm = SelectObject(mdc, it.bitmap);
                let mut bi: BITMAP = std::mem::zeroed();
                GetObjectW(it.bitmap, std::mem::size_of::<BITMAP>() as i32, &mut bi as *mut _ as *mut _);
                let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                AlphaBlend(mem, icon_rc.left, icon_rc.top, icon_rc.right - icon_rc.left, icon_rc.bottom - icon_rc.top, mdc, 0, 0, bi.bmWidth.max(1), bi.bmHeight.max(1), bf);
                SelectObject(mdc, obm);
                DeleteDC(mdc);
            } else if it.checked {
                chrome::draw_glyph(mem, chrome::G_CHECK, icon_rc, t.accent);
            } else {
                chrome::draw_glyph(mem, it.glyph, icon_rc, fg);
            }
            let of = SelectObject(mem, if it.is_default { s.font_bold } else { s.font });
            SetTextColor(mem, fg);
            let mut tr = r;
            tr.left = sc(s.scale, 38);
            tr.right -= sc(s.scale, 28);
            let txt = wide(&it.text);
            DrawTextW(mem, txt.as_ptr(), -1, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
            SelectObject(mem, of);
            if !it.submenu.is_null() {
                let cr = RECT {
                    left: rc.right - sc(s.scale, 24),
                    top: r.top + (r.bottom - r.top - sc(s.scale, 14)) / 2,
                    right: rc.right - sc(s.scale, 10),
                    bottom: r.top + (r.bottom - r.top - sc(s.scale, 14)) / 2 + sc(s.scale, 14),
                };
                chrome::draw_glyph(mem, chrome::G_CHEVRON_R, cr, fg);
            }
        }
        BitBlt(hdc, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
        SelectObject(mem, ob);
        DeleteObject(bmp);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
    }
}

fn close_chain(s: &mut MenuState, result: u32) {
    unsafe {
        // mark root done with result; modal loop unwinds
        let root = state_of(s.root);
        if !root.is_null() {
            (*root).done = true;
            (*root).result = result;
        }
    }
}

fn open_submenu(hwnd: HWND, s: &mut MenuState, idx: i32) {
    unsafe {
        if idx < 0 || idx as usize >= s.items.len() {
            return;
        }
        let it = s.items[idx as usize].clone();
        if it.submenu.is_null() || it.disabled {
            return;
        }
        if !s.child.is_null() {
            destroy_menu(s.child);
            s.child = null_mut();
        }
        // lazy submenu population
        let _ = handle_menu_msg(s, WM_INITMENUPOPUP, it.submenu as WPARAM, idx as LPARAM);
        let pcm = s.pcm.clone();
        let Some(pcm) = pcm else { return };
        let mut child_state = Box::new(MenuState {
            items: enumerate(it.submenu, &pcm),
            hover: -1,
            width: 0,
            height: 0,
            parent: hwnd,
            child: null_mut(),
            root: s.root,
            owner: s.owner,
            theme: s.theme,
            scale: s.scale,
            font: s.font,
            font_bold: s.font_bold,
            pcm: s.pcm.clone(),
            pcm2: s.pcm2.clone(),
            pcm3: s.pcm3.clone(),
            done: false,
            result: 0,
            submenu_timer_item: -1,
        });
        measure(&mut child_state);
        let mut wr: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut wr);
        let ir = item_rect(s, idx);
        let mut x = wr.right - sc(s.scale, 4);
        let mut y = wr.top + ir.top - sc(s.scale, 4);
        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        if x + child_state.width > sw {
            x = wr.left - child_state.width + sc(s.scale, 4);
        }
        if y + child_state.height > sh {
            y = (sh - child_state.height).max(0);
        }
        let child = create_menu_window(&mut child_state, x, y);
        if !child.is_null() {
            s.child = child;
            ShowWindow(child, SW_SHOWNOACTIVATE);
            InvalidateRect(child, null_mut(), 1);
        }
    }
}

fn destroy_menu(hwnd: HWND) {
    unsafe {
        let sp = state_of(hwnd);
        if !sp.is_null() {
            let child = (*sp).child;
            if !child.is_null() {
                destroy_menu(child);
            }
        }
        DestroyWindow(hwnd);
    }
}

fn create_menu_window(s: &mut MenuState, x: i32, y: i32) -> HWND {
    unsafe {
        let inst = GetModuleHandleW(null_mut());
        let class = wide(MENU_CLASS);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            wide("").as_ptr(),
            WS_POPUP,
            x, y, s.width, s.height,
            s.owner, null_mut(), inst, null_mut(),
        );
        if hwnd.is_null() {
            return null_mut();
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, s as *mut MenuState as isize);
        let radius = winrust_common::style::mic_theme().radius.max(4);
        let rgn = CreateRoundRectRgn(0, 0, s.width + 1, s.height + 1, sc(s.scale, radius * 2), sc(s.scale, radius * 2));
        SetWindowRgn(hwnd, rgn, 1);
        hwnd
    }
}

fn select_item(hwnd: HWND, s: &mut MenuState, idx: i32) {
    if idx < 0 || idx as usize >= s.items.len() {
        return;
    }
    let it = s.items[idx as usize].clone();
    if it.disabled || it.separator {
        return;
    }
    if !it.submenu.is_null() {
        open_submenu(hwnd, s, idx);
        return;
    }
    close_chain(s, it.id);
}

fn move_hover(s: &mut MenuState, delta: i32) {
    let n = s.items.len() as i32;
    if n == 0 {
        return;
    }
    let mut i = s.hover;
    for _ in 0..n {
        i = (i + delta).rem_euclid(n);
        let it = &s.items[i as usize];
        if !it.separator && !it.disabled {
            s.hover = i;
            return;
        }
    }
}

unsafe extern "system" fn menu_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let sp = state_of(hwnd);
        if sp.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let s = &mut *sp;
        match msg {
            WM_PAINT => {
                paint(hwnd, s);
                0
            }
            WM_ERASEBKGND => 1,
            WM_MOUSEMOVE => {
                let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                let idx = hit_item(s, pt);
                if idx != s.hover {
                    s.hover = idx;
                    InvalidateRect(hwnd, null_mut(), 0);
                    if idx >= 0 && !s.items[idx as usize].submenu.is_null() {
                        s.submenu_timer_item = idx;
                        SetTimer(hwnd, 1, 280, None);
                    } else if !s.child.is_null() {
                        // hovering a leaf: close submenu after a grace tick
                        s.submenu_timer_item = -2;
                        SetTimer(hwnd, 1, 350, None);
                    }
                }
                0
            }
            WM_TIMER => {
                KillTimer(hwnd, 1);
                if s.submenu_timer_item >= 0 {
                    let idx = s.submenu_timer_item;
                    s.submenu_timer_item = -1;
                    open_submenu(hwnd, s, idx);
                } else if s.submenu_timer_item == -2 {
                    s.submenu_timer_item = -1;
                    if !s.child.is_null() {
                        destroy_menu(s.child);
                        s.child = null_mut();
                    }
                }
                0
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                let idx = hit_item(s, pt);
                if idx >= 0 {
                    select_item(hwnd, s, idx);
                }
                0
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                // root holds capture: clicks outside every menu cancel
                if hwnd == s.root {
                    let mut pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                    ClientToScreen(hwnd, &mut pt);
                    if !point_in_chain(s.root, pt) {
                        close_chain(s, 0);
                    }
                }
                0
            }
            WM_KEYDOWN => {
                match wp as u16 {
                    v if v == VK_ESCAPE => {
                        if hwnd == s.root {
                            close_chain(s, 0);
                        } else {
                            let parent = s.parent;
                            destroy_menu(hwnd);
                            if !parent.is_null() {
                                let ps = state_of(parent);
                                if !ps.is_null() {
                                    (*ps).child = null_mut();
                                    SetFocus(parent);
                                }
                            }
                        }
                    }
                    v if v == VK_DOWN => {
                        move_hover(s, 1);
                        InvalidateRect(hwnd, null_mut(), 0);
                    }
                    v if v == VK_UP => {
                        move_hover(s, -1);
                        InvalidateRect(hwnd, null_mut(), 0);
                    }
                    v if v == VK_HOME => {
                        s.hover = -1;
                        move_hover(s, 1);
                        InvalidateRect(hwnd, null_mut(), 0);
                    }
                    v if v == VK_END => {
                        s.hover = s.items.len() as i32;
                        move_hover(s, -1);
                        InvalidateRect(hwnd, null_mut(), 0);
                    }
                    v if v == VK_RETURN => {
                        let idx = s.hover;
                        select_item(hwnd, s, idx);
                    }
                    v if v == VK_RIGHT => {
                        let idx = s.hover;
                        if idx >= 0 && !s.items[idx as usize].submenu.is_null() {
                            open_submenu(hwnd, s, idx);
                            if !s.child.is_null() {
                                SetFocus(s.child);
                                let cs = state_of(s.child);
                                if !cs.is_null() {
                                    move_hover(&mut *cs, 1);
                                    InvalidateRect(s.child, null_mut(), 0);
                                }
                            }
                        }
                    }
                    v if v == VK_LEFT => {
                        if hwnd != s.root {
                            let parent = s.parent;
                            destroy_menu(hwnd);
                            if !parent.is_null() {
                                let ps = state_of(parent);
                                if !ps.is_null() {
                                    (*ps).child = null_mut();
                                    SetFocus(parent);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                0
            }
            WM_CHAR => {
                let ch = (wp as u16 as u8 as char).to_ascii_lowercase();
                // access keys first, then the extension's WM_MENUCHAR
                let mut matches = 0;
                let mut found = -1;
                let mut next = -1;
                for (i, it) in s.items.iter().enumerate() {
                    if !it.disabled && !it.separator && it.access == Some(ch) {
                        matches += 1;
                        if found < 0 {
                            found = i as i32;
                        }
                        if next < 0 && (i as i32) > s.hover {
                            next = i as i32;
                        }
                    }
                }
                if matches == 1 {
                    s.hover = found;
                    InvalidateRect(hwnd, null_mut(), 0);
                    select_item(hwnd, s, found);
                } else if matches > 1 {
                    // duplicate mnemonics cycle the highlight, like TrackPopupMenu
                    s.hover = if next >= 0 { next } else { found };
                    InvalidateRect(hwnd, null_mut(), 0);
                } else {
                    let mut res = windows::Win32::Foundation::LRESULT(0);
                    if let Some(p3) = &s.pcm3 {
                        let _ = p3.HandleMenuMsg2(WM_MENUCHAR, windows::Win32::Foundation::WPARAM(wp), windows::Win32::Foundation::LPARAM(lp), Some(&mut res));
                    }
                }
                0
            }
            WM_ACTIVATEAPP => {
                if wp == 0 {
                    close_chain(s, 0);
                }
                0
            }
            WM_CANCELMODE => {
                close_chain(s, 0);
                0
            }
            WM_DESTROY => 0,
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn point_in_chain(root: HWND, pt: POINT) -> bool {
    unsafe {
        let mut cur = root;
        while !cur.is_null() {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(cur, &mut r);
            if pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom {
                return true;
            }
            let sp = state_of(cur);
            if sp.is_null() {
                break;
            }
            cur = (*sp).child;
        }
        false
    }
}

fn register_class() {
    unsafe {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let inst = GetModuleHandleW(null_mut());
            let class = wide(MENU_CLASS);
            let wc = WNDCLASSW {
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(menu_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: inst,
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: null_mut(),
                lpszMenuName: null_mut(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc);
        });
    }
}

/// Shows the Win11 menu for an already-queried HMENU. Returns the
/// selected menu id (0 = cancelled). `pcm` supplies verb glyphs and
/// IContextMenu2/3 forwarding.
pub fn track(s: &State, hmenu: HMENU, pcm: &IContextMenu, pt: POINT) -> u32 {
    unsafe {
        register_class();
        let pcm2 = pcm.cast::<IContextMenu2>().ok();
        let pcm3 = pcm.cast::<IContextMenu3>().ok();
        let mut root_state = Box::new(MenuState {
            items: enumerate(hmenu, pcm),
            hover: -1,
            width: 0,
            height: 0,
            parent: null_mut(),
            child: null_mut(),
            root: null_mut(),
            owner: s.hwnd,
            theme: s.theme,
            scale: s.scale,
            font: s.font,
            font_bold: s.font_title,
            pcm: Some(pcm.clone()),
            pcm2,
            pcm3,
            done: false,
            result: 0,
            submenu_timer_item: -1,
        });
        if root_state.items.is_empty() {
            log("context menu: no items");
            return 0;
        }
        measure(&mut root_state);
        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let mut x = pt.x;
        let mut y = pt.y;
        if x + root_state.width > sw {
            x = (sw - root_state.width).max(0);
        }
        if y + root_state.height > sh {
            y = (pt.y - root_state.height).max(0);
        }
        let hwnd = create_menu_window(&mut root_state, x, y);
        if hwnd.is_null() {
            log("context menu: window creation failed");
            return 0;
        }
        root_state.root = hwnd;
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        HOOK_ROOT.with(|r| *r.borrow_mut() = root_state.as_mut() as *mut MenuState);
        let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(menu_mouse_hook), GetModuleHandleW(null_mut()), 0);
        InvalidateRect(hwnd, null_mut(), 1);
        log(&format!("context menu shown items={} at {x},{y}", root_state.items.len()));
        for it in root_state.items.iter() {
            log(&format!("menu item id={} text='{}' access={:?} submenu={} disabled={}", it.id, it.text, it.access, !it.submenu.is_null(), it.disabled));
        }
        // modal loop (TrackPopupMenu semantics)
        let mut msg: MSG = std::mem::zeroed();
        while !root_state.done {
            let r = GetMessageW(&mut msg, null_mut(), 0, 0);
            if r <= 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let result = root_state.result;
        if !hook.is_null() {
            UnhookWindowsHookEx(hook);
        }
        HOOK_ROOT.with(|r| *r.borrow_mut() = null_mut());
        destroy_menu(hwnd);
        log(&format!("context menu result={result}"));
        result
    }
}
