//! The look of the file manager window, in the same palette as topbar: the top part (tabs, back / forward / up / reload,
//! address pill) and the status line are painted by hand (double buffered, eased hover, click flash); the file list is the
//! native list themed dark with taller rows. Everything is scaled by the system DPI.
#![allow(unsafe_op_in_unsafe_fn)]
use super::*;
use std::{cell::Cell, collections::HashMap, path::Path};
use windows_sys::Win32::{Graphics::Gdi::*, System::{LibraryLoader::{GetProcAddress, LoadLibraryW}, SystemInformation::GetTickCount64}, UI::Input::KeyboardAndMouse::{GetFocus, TRACKMOUSEEVENT, TME_LEAVE, TrackMouseEvent}};

// The colours come from the WinRust style the topbar gear picks (normal, terminal, dock, tiling): the same palette as the bar.
pub use winrust_common::style::{pal, ui_face};
use winrust_common::{lang, Lang, t, tf};
// sunk surfaces: darker than the window on the dark styles, white on the light one
pub fn listbg() -> u32 { if winrust_common::style::style().light() { winrust_common::style::card() } else { mix(pal().bg, 0, 0.22) } }
pub fn pill() -> u32 { if winrust_common::style::style().light() { mix(pal().bg, pal().text, 0.06) } else { mix(pal().bg, 0, 0.35) } }
pub fn off() -> u32 { mix(pal().dim, pal().bg, 0.45) }

pub const CHROME_H: i32 = 96; // Win11: 48 address/search row + 48 command bar row (no tab strip)
pub const STATUS_H: i32 = 24;
pub const WM_UI: u32 = WM_APP + 4; // chrome -> window: wp = action (see Hit), lp = tab index
const WM_MOUSELEAVE: u32 = 0x02A3; // not exported under the enabled features

// what the pointer is over / what a click does
const NONE: i32 = -1;
const BACK: i32 = 1;
const FWD: i32 = 2;
const UP: i32 = 3;
const RELOAD: i32 = 4;
const SEARCH: i32 = 5;
const VIEW: i32 = 6;
const PLUS: i32 = 7;
const MORE: i32 = 8; // the folder menu
const CMD: i32 = 10; // + kind: 0 new, 1 cut, 2 copy, 3 paste, 4 rename, 5 delete, 6 sort, 7 view, 8 more
const CMD_W: [i32; 9] = [96, 40, 40, 40, 40, 40, 84, 84, 40]; // 20 icon + label + chevron, or icon-only 40, like Win11

fn cmd_label(kind: i32) -> String {
    match kind {
        0 => t!("Создать", "New", ja: "新規", pt: "Novo", zh: "新建").into(),
        1 => t!("Вырезать", "Cut", ja: "切り取り", pt: "Recortar", zh: "剪切").into(),
        2 => t!("Копировать", "Copy", ja: "コピー", pt: "Copiar", zh: "复制").into(),
        3 => t!("Вставить", "Paste", ja: "貼り付け", pt: "Colar", zh: "粘贴").into(),
        4 => t!("Переименовать", "Rename", ja: "名前の変更", pt: "Renomear", zh: "重命名").into(),
        5 => t!("Удалить", "Delete", ja: "削除", pt: "Excluir", zh: "删除").into(),
        6 => t!("Сортировка", "Sort", ja: "並べ替え", pt: "Classificar", zh: "排序").into(),
        7 => t!("Вид", "View", ja: "表示", pt: "Exibir", zh: "查看").into(),
        _ => String::new(),
    }
}
const TAB: i32 = 100; // + index
const CLOSE: i32 = 200; // + index
const CRUMB: i32 = 400; // + index: a part of the path in the address pill

thread_local! {
    static CRUMBS: RefCell<Vec<(RECT, PathBuf)>> = const { RefCell::new(Vec::new()) }; // where each path part was painted
    static SEARCHING: RefCell<Option<String>> = const { RefCell::new(None) }; // the list shows hits for this query
    static SEARCH_EDIT: Cell<bool> = const { Cell::new(false) }; // the one edit box sits in the search box, not the address pill
    static SEARCH_TEXT: RefCell<String> = const { RefCell::new(String::new()) }; // typed query, kept painted while the edit box is hidden
}

/// The list shows search hits for `q` (None: a folder again); the search box shows the query, the pill keeps the path.
pub fn set_search(q: Option<String>) {
    SEARCH_TEXT.set(q.clone().unwrap_or_default());
    SEARCHING.set(q);
}

/// The edit box currently edits the search box (lib.rs: Enter then searches instead of navigating).
pub fn edit_is_search() -> bool { SEARCH_EDIT.get() }

/// Puts the edit box into the search box with the current query, selected, ready to type over.
pub unsafe fn focus_search() {
    let edit = ST.with(|c| c.try_borrow().map_or(ptr::null_mut(), |s| s.edit));
    if edit.is_null() { return; }
    SEARCH_EDIT.set(true);
    let q = SEARCH_TEXT.with_borrow(|t| t.clone());
    SetWindowTextW(edit, w(&q).as_ptr());
    place_edit(GetParent(edit));
    SetFocus(edit);
    SendMessageW(edit, EM_SETSEL, 0, -1);
}

/// Puts the edit box back into the address pill showing `dir`, selected (clicking the pill / Ctrl+L).
pub unsafe fn focus_address(dir: &Path) {
    let edit = ST.with(|c| c.try_borrow().map_or(ptr::null_mut(), |s| s.edit));
    if edit.is_null() { return; }
    SEARCH_EDIT.set(false);
    SetWindowTextW(edit, w(&dir.to_string_lossy()).as_ptr());
    place_edit(GetParent(edit));
    SetFocus(edit);
    SendMessageW(edit, EM_SETSEL, 0, -1);
}

/// Folder of the path part `i` of the address pill.
pub fn crumb_path(i: usize) -> Option<PathBuf> { CRUMBS.with_borrow(|c| c.get(i).map(|x| x.1.clone())) }

fn crumb_at(x: i32, y: i32) -> Option<usize> { CRUMBS.with_borrow(|c| c.iter().position(|(r, _)| inside(r, x, y))) }

/// Path parts with the folder each one opens: C:\Users\me -> [("C:", C:\), ("Users", C:\Users), ("me", C:\Users\me)].
fn crumbs_of(dir: &Path) -> Vec<(String, PathBuf)> {
    // shell namespace folders show their name, never the raw CLSID address
    if crate::is_thispc(dir) { return vec![(crate::thispc_name().to_string(), dir.to_path_buf())]; }
    if crate::is_bin(dir) { return vec![(crate::bin_name().to_string(), dir.to_path_buf())]; }
    let mut acc = PathBuf::new();
    dir.components().filter_map(|c| {
        acc.push(c.as_os_str());
        match c {
            std::path::Component::RootDir => None, // folded into the drive part
            std::path::Component::Prefix(p) => { acc.push("\\"); Some((p.as_os_str().to_string_lossy().into_owned(), acc.clone())) }
            _ => Some((c.as_os_str().to_string_lossy().into_owned(), acc.clone())),
        }
    }).collect()
}

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
    static HV: RefCell<HashMap<i32, (f32, u64)>> = RefCell::new(HashMap::new()); // eased hover per element: (0..1, last update)
    static BUSY: Cell<bool> = const { Cell::new(false) }; // something is still easing: paint another frame
    static HOT: Cell<i32> = const { Cell::new(NONE) };
    static PRESS: Cell<(i32, u64)> = const { Cell::new((i32::MIN, 0)) };
    static BRUSH: Cell<isize> = const { Cell::new(0) }; // address box background
}

pub fn init_scale() {
    unsafe {
        let dc = GetDC(ptr::null_mut());
        SCALE.set(GetDeviceCaps(dc, LOGPIXELSX as i32) as f32 / 96.0);
        ReleaseDC(ptr::null_mut(), dc);
    }
}

pub fn sc(v: i32) -> i32 { (v as f32 * SCALE.get()).round() as i32 }

fn now() -> u64 { unsafe { GetTickCount64() } }

fn ease(t: f32) -> f32 { t * t * (3.0 - 2.0 * t) }

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        (x + (y - x) * t) as u32
    };
    ch(0) | ch(8) << 8 | ch(16) << 16
}

/// Eased 0..1 hover value of one element; keeps the painter running while it moves.
fn hv(key: i32, on: bool) -> f32 {
    let t = now();
    let target = if on { 1.0 } else { 0.0 };
    let v = HV.with_borrow_mut(|m| {
        let e = m.entry(key).or_insert((0.0, t));
        let dt = t.saturating_sub(e.1).min(50) as f32;
        e.1 = t;
        e.0 = if e.0 < target { (e.0 + dt / 120.0).min(target) } else { (e.0 - dt / 200.0).max(target) };
        e.0
    });
    if v != target { BUSY.set(true); }
    ease(v)
}

/// 1.0 right after a click, easing to 0 over 320 ms.
fn press_t(key: i32) -> f32 {
    let (k, t0) = PRESS.get();
    let t = now().saturating_sub(t0) as f32 / 320.0;
    if k != key || t >= 1.0 { return 0.0; }
    BUSY.set(true);
    (1.0 - t) * (1.0 - t)
}

pub fn font(px: i32, weight: i32, face: &str) -> isize {
    unsafe { CreateFontW(-sc(px), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, w(face).as_ptr()) as isize }
}

// ---------- window frame ----------

/// Dark title bar in the bar's colours, rounded corners.
pub fn dark_title(h: HWND) {
    unsafe {
        let set = |attr: u32, v: i32| { winrust_common::dynapi::dwm::set_window_attribute(h as isize, attr, &v as *const _ as _, 4); };
        set(20, !winrust_common::style::style().light() as i32); // immersive dark mode, except on the light style
        set(33, if winrust_common::style::style().square() { 1 } else { 2 }); // round corners, square in the terminal and tiling styles
        set(35, pal().bg as i32); // caption
        set(36, pal().text as i32); // caption text
        set(34, pal().line as i32); // border
        // without composition those attributes do nothing and the system caption stays classic:
        // paint the Win11 caption ourselves (no-op while DWM composition is present)
        winrust_common::style::caption::apply(h as isize);
    }
}

/// Context menus / scrollbars follow the shell style (uxtheme's unnamed exports 135 and 136). Missing = stays light.
pub fn dark_mode() {
    unsafe {
        let m = LoadLibraryW(w("uxtheme.dll").as_ptr());
        if m.is_null() { return; }
        let mode = if winrust_common::style::style().light() { 3 } else { 2 }; // ForceLight / ForceDark
        if let Some(f) = GetProcAddress(m, 135usize as *const u8) { std::mem::transmute::<_, extern "system" fn(i32) -> i32>(f)(mode); } // SetPreferredAppMode
        if let Some(f) = GetProcAddress(m, 136usize as *const u8) { std::mem::transmute::<_, extern "system" fn()>(f)(); } // FlushMenuThemes
    }
}

/// The WinRust style changed (the topbar's broadcast): the lists take the new colours and font, everything repaints.
pub unsafe fn restyle(h: HWND) {
    dark_mode();
    unsafe extern "system" fn each(c: HWND, _: LPARAM) -> i32 {
        let mut cls = [0u16; 32];
        let n = GetClassNameW(c, cls.as_mut_ptr(), 32).max(0) as usize;
        if String::from_utf16_lossy(&cls[..n]) == "SysListView32" {
            style_list(c);
        }
        1
    }
    EnumChildWindows(h, Some(each), 0);
    // the list rows' cached fonts and the title bar follow too
    let (a, b, c, d) = FONTS.replace((0, 0, 0, 0));
    for f in [a, b, c, d].into_iter().filter(|&f| f != 0) {
        DeleteObject(f as HGDIOBJ);
    }
    dark_title(h);
    // the window class was registered with the old background brush (shows while a pane resizes)
    let old = SetClassLongPtrW(h, GCLP_HBRBACKGROUND, CreateSolidBrush(pal().bg) as isize);
    DeleteObject(old as HGDIOBJ);
    RedrawWindow(h, ptr::null(), ptr::null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_FRAME);
}

/// Themed scrollbars and header for the current style, own colours and font, taller rows.
pub fn style_list(list: HWND) {
    unsafe {
        let light = winrust_common::style::style().light();
        SetWindowTheme(list, w(if light { "Explorer" } else { "DarkMode_Explorer" }).as_ptr(), ptr::null());
        let hdr = SendMessageW(list, LVM_GETHEADER, 0, 0) as HWND;
        if light {
            SetWindowTheme(hdr, ptr::null(), ptr::null());
        } else {
            SetWindowTheme(hdr, w("DarkMode_ItemsView").as_ptr(), ptr::null());
        }
        for (m, c) in [(LVM_SETBKCOLOR, listbg()), (LVM_SETTEXTBKCOLOR, listbg()), (LVM_SETTEXTCOLOR, pal().text)] { SendMessageW(list, m, 0, c as isize); }
        SendMessageW(list, WM_SETFONT, font(13, 400, ui_face()) as usize, 1);
        row_height(list, true);
        SetWindowSubclass(list, Some(list_sub), 1, 0); // paints the column header (the theme alone leaves it dim)
    }
}

pub const ROW_H: i32 = 32; // Win11 details row

/// Details rows get ROW_H tall through an empty 1 px wide state image list (a row is as tall as its tallest image).
/// Off for the thumbnail view, where a state image would take room next to every thumbnail.
pub fn row_height(list: HWND, on: bool) {
    unsafe {
        let il = if on { ImageList_Create(1, sc(ROW_H), ILC_COLOR32, 1, 1) as isize } else { 0 };
        let old = SendMessageW(list, LVM_SETIMAGELIST, LVSIL_STATE as usize, il);
        if old != 0 { ImageList_Destroy(old as _); }
    }
}

thread_local! {
    static ROWHOT: Cell<isize> = const { Cell::new(-1) }; // list row under the pointer
    static FONTS: Cell<(isize, isize, isize, isize)> = const { Cell::new((0, 0, 0, 0)) }; // (tile name, tile detail, row name, row detail)
}

/// "Today, 09:48" / "Yesterday, 21:50" for recent files, the plain date otherwise.
pub(crate) fn friendly_date(ft: u64) -> String {
    let s = date_text(ft);
    let mut now: windows_sys::Win32::Foundation::FILETIME = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime(&mut now) };
    let now = (now.dwHighDateTime as u64) << 32 | now.dwLowDateTime as u64;
    let (today, yest) = (date_text(now), date_text(now.saturating_sub(864_000_000_000))); // 24 h in 100 ns ticks
    match s.get(..10) {
        Some(d) if s.len() >= 16 && today.get(..10) == Some(d) => tf!("Сегодня, {}", "Today, {}", ja: "今日 {}", pt: "Hoje, {}", zh: "今天 {}", &s[11..]),
        Some(d) if s.len() >= 16 && yest.get(..10) == Some(d) => tf!("Вчера, {}", "Yesterday, {}", ja: "昨日 {}", pt: "Ontem, {}", zh: "昨天 {}", &s[11..]),
        _ => s,
    }
}

/// "3 items" with the right plural: the status line counts rows and the selection.
fn items_text(k: usize) -> String {
    match lang!() {
        Lang::Ru => match (k % 10, k % 100) {
            (1, x) if x != 11 => format!("{k} объект"),
            (2..=4, x) if !(12..=14).contains(&x) => format!("{k} объекта"),
            _ => format!("{k} объектов"),
        },
        Lang::Ja => format!("{k} 個の項目"),
        Lang::Pt => format!("{k} ite{}", if k == 1 { "m" } else { "ns" }),
        Lang::Zh => format!("{k} 个项目"),
        Lang::En => format!("{k} item{}", if k == 1 { "" } else { "s" }),
    }
}

/// Cached row fonts: tiles keep Body 14 / Caption 12, details rows are 13 / 12 like Win11 Explorer.
fn fonts() -> (isize, isize, isize, isize) {
    if FONTS.get().0 == 0 { FONTS.set((font(14, 400, ui_face()), font(12, 400, ui_face()), font(13, 400, ui_face()), font(12, 400, ui_face()))); }
    FONTS.get()
}

thread_local! {
    static TILE_ICONS: RefCell<HashMap<(String, i32), isize>> = RefCell::new(HashMap::new()); // shell icons at tile size, by path
}

/// The shell's own icon for `path` at exactly `px` (IShellItemImageFactory, the way Explorer renders
/// the known folders and drives from shell32/imageres at runtime); SHGetFileInfo's large icon is the
/// fallback, and 0 means the caller draws the small system icon scaled.
fn tile_icon(path: &str, px: i32) -> isize {
    if let Some(ic) = TILE_ICONS.with_borrow(|m| m.get(&(path.to_string(), px)).copied()) {
        return ic;
    }
    let ic = shell_tile_icon(path, px).unwrap_or_else(|| unsafe { winrust_common::shell_icon::file(path, px) });
    TILE_ICONS.with_borrow_mut(|m| m.insert((path.to_string(), px), ic));
    ic
}

fn shell_tile_icon(path: &str, px: i32) -> Option<isize> {
    use windows::{core::Interface, Win32::{Foundation::SIZE, UI::Shell::{IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY}}};
    let wp = crate::w(path);
    let item = unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(windows::core::PCWSTR(wp.as_ptr()), None) }.ok()?;
    let f = item.cast::<IShellItemImageFactory>().ok()?;
    let bmp = unsafe { f.GetImage(SIZE { cx: px, cy: px }, SIIGBF_ICONONLY) }.ok()?;
    let color = bmp.0 as HBITMAP;
    let mask = unsafe { CreateBitmap(px, px, 1, 1, std::ptr::null()) }; // ignored: the 32-bit colour bitmap carries the alpha
    let mut ii = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let ic = unsafe { CreateIconIndirect(&mut ii) };
    unsafe { DeleteObject(mask); DeleteObject(color); }
    let ic = unsafe { winrust_common::shell_icon::accept(ic as isize, px) };
    (ic != 0).then_some(ic)
}

/// One tile of the tiles view, painted by hand like the details rows: the shell icon at 48 px on the
/// left, the name beside it, then the type (or a drive's capacity text and bar) under the name.
unsafe fn tile_draw(dc: HDC, list: HWND, i: usize, r: &RECT, name: &str, path: &str, is_dir: bool, time: u64, size: u64, icon: i32, hdr: bool) -> LRESULT {
    let b = CreateSolidBrush(listbg());
    FillRect(dc, r, b);
    DeleteObject(b);
    let (f_name, f_det, ..) = fonts();
    SetBkMode(dc, TRANSPARENT as i32);
    if hdr {
        let of = SelectObject(dc, f_name as HFONT);
        text(dc, &name[1..], rc(r.left + sc(8), r.top, r.right, r.bottom), pal().accent, DT_LEFT);
        fill(dc, rc(r.left + sc(8), r.bottom - sc(10), r.right - sc(8), r.bottom - sc(10) + 1), pal().line, 0);
        SelectObject(dc, of);
        return CDRF_SKIPDEFAULT as isize;
    }
    let sel = SendMessageW(list, LVM_GETITEMSTATE, i, (LVIS_SELECTED | LVIS_DROPHILITED) as isize) as u32 & (LVIS_SELECTED | LVIS_DROPHILITED) != 0;
    let hot = ROWHOT.get() == i as isize;
    let focus = GetFocus() == list;
    let pill = rc(r.left + sc(3), r.top + sc(3), r.right - sc(3), r.bottom - sc(3));
    let bg = match (sel, focus) {
        (true, true) => mix(listbg(), pal().accent, if hot { 0.26 } else { 0.20 }),
        (true, false) => mix(listbg(), pal().text, 0.10),
        _ if hot => mix(listbg(), pal().text, 0.055),
        _ => listbg(),
    };
    if bg != listbg() { fill(dc, pill, bg, sc(8)); } // overlay radius 4
    let px = sc(48);
    let (ix, iy) = (r.left + sc(14), (r.top + r.bottom - px) / 2);
    let _ = icon; // the system image-list index is no longer trusted (blank in PE); the HICON chain above is
    let ic = tile_icon(path, px);
    let ic = if ic != 0 { ic } else { winrust_common::shell_icon::known(if crate::is_drive_root(name) { "drive" } else if is_dir { "folder" } else { "app" }, px) };
    if ic != 0 {
        DrawIconEx(dc, ix, iy, ic as HICON, px, px, 0, std::ptr::null_mut(), DI_NORMAL);
    } else {
        let f = font(40, 400, winrust_common::style::icon_face()) as HFONT;
        let of = SelectObject(dc, f);
        text(dc, if is_dir { "\u{E8B7}" } else { "\u{E71D}" }, rc(ix, iy, ix + px, iy + px), pal().accent, DT_CENTER);
        SelectObject(dc, of);
        DeleteObject(f);
    }
    let tx = r.left + sc(14) + px + sc(12);
    let of = SelectObject(dc, f_name as HFONT);
    let shown = crate::shown_name(name, crate::desk());
    text(dc, &shown, rc(tx, r.top + sc(12), r.right - sc(10), r.top + sc(34)), pal().text, DT_LEFT);
    SelectObject(dc, f_det as HFONT);
    let dim = if sel { mix(pal().dim, pal().text, 0.45) } else { pal().dim };
    let drive = crate::is_drive_root(name);
    if drive {
        let cap = crate::drive_capacity_text(size, time);
        let kind = crate::drive_kind_text(name);
        text(dc, if cap.is_empty() { &kind } else { &cap }, rc(tx, r.top + sc(34), r.right - sc(10), r.top + sc(54)), dim, DT_LEFT);
        if size > 0 {
            let (bl, br) = (tx, r.right - sc(14));
            let (bt, bb) = (r.top + sc(58), r.top + sc(64));
            fill(dc, rc(bl, bt, br, bb), mix(listbg(), pal().text, 0.14), sc(6));
            let used = ((br - bl) as u64 * size.saturating_sub(time) / size) as i32;
            if used > 0 { fill(dc, rc(bl, bt, bl + used, bb), pal().accent, sc(6)); }
        }
    } else {
        text(dc, &type_text(name, is_dir), rc(tx, r.top + sc(34), r.right - sc(10), r.top + sc(54)), dim, DT_LEFT);
        if !is_dir { text(dc, &size_text(size), rc(tx, r.top + sc(52), r.right - sc(10), r.top + sc(72)), dim, DT_LEFT); }
    }
    SelectObject(dc, of);
    CDRF_SKIPDEFAULT as isize
}

/// The details rows, painted by hand (NM_CUSTOMDRAW of the list): a rounded accent pill with a marker for the selection,
/// a soft one under the pointer, the name bright and the rest dimmed. The thumbnail view keeps the list's own drawing.
pub unsafe fn list_draw(lp: LPARAM) -> LRESULT {
    let cd = &*(lp as *const NMLVCUSTOMDRAW);
    let list = cd.nmcd.hdr.hwndFrom;
    if ST.with(|c| c.try_borrow().map_or(true, |s| s.thumbs)) { return CDRF_DODEFAULT as isize; }
    let dc = cd.nmcd.hdc;
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(list, &mut cr);
    match cd.nmcd.dwDrawStage {
        CDDS_PREPAINT => (CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT) as isize,
        CDDS_POSTPAINT => {
            if SendMessageW(list, LVM_GETITEMCOUNT, 0, 0) == 0 {
                // an empty folder says so instead of showing a blank list
                let (f_big, f_txt) = (font(40, 400, winrust_common::style::icon_face()) as HFONT, font(14, 400, ui_face()) as HFONT);
                SetBkMode(dc, TRANSPARENT as i32);
                let mid = cr.bottom / 3;
                let of = SelectObject(dc, f_big);
                text(dc, "\u{E8B7}", rc(0, mid - sc(40), cr.right, mid + sc(10)), mix(listbg(), pal().dim, 0.5), DT_CENTER);
                SelectObject(dc, f_txt);
                let in_bin = ST.with(|c| c.try_borrow().map_or(false, |s| crate::is_bin(&s.dir)));
                let msg = if SEARCHING.with_borrow(|s| s.is_some()) { t!("Ничего не найдено", "Nothing found", ja: "何も見つかりません", pt: "Nada encontrado", zh: "未找到任何内容") } else if in_bin { t!("Корзина пуста", "The Recycle Bin is empty", ja: "ごみ箱は空です", pt: "A Lixeira está vazia", zh: "回收站为空") } else { t!("Эта папка пуста", "This folder is empty", ja: "このフォルダーは空です", pt: "Esta pasta está vazia", zh: "此文件夹为空") };
                text(dc, msg, rc(0, mid + sc(14), cr.right, mid + sc(40)), pal().dim, DT_CENTER);
                SelectObject(dc, of);
                DeleteObject(f_big);
                DeleteObject(f_txt);
            }
            CDRF_DODEFAULT as isize
        }
        CDDS_ITEMPREPAINT => {
            let i = cd.nmcd.dwItemSpec;
            // This PC group headers arrive as item draws with the group id as the spec: paint the
            // Win11 section header (chevron + name on its own line) instead of a tile.
            {
                let is_group = ST.with(|c| c.try_borrow().map_or(false, |s| crate::is_thispc(&s.dir))) && (i == 1 || i == 2);
                if is_group {
                    let mut gr = RECT { left: 1, ..std::mem::zeroed() }; // LVGGR_HEADER
                    let ok = SendMessageW(list, 0x1098, i, &mut gr as *mut _ as isize) != 0; // LVM_GETGROUPRECT
                    if ok && gr.top == cd.nmcd.rc.top {
                        let b = CreateSolidBrush(listbg());
                        FillRect(dc, &cd.nmcd.rc, b);
                        DeleteObject(b);
                        let f_head = font(14, 600, ui_face()) as HFONT;
                        SetBkMode(dc, TRANSPARENT as i32);
                        let of = SelectObject(dc, f_head);
                        let title = if i == 1 { t!("Папки", "Folders", ja: "フォルダー", pt: "Pastas", zh: "文件夹") } else { t!("Устройства и диски", "Devices and drives", ja: "デバイスとドライブ", pt: "Dispositivos e unidades", zh: "设备和驱动器") };
                        // collapse chevron as vectors (no icon-font dependency), then the group name
                        let (cx, cy) = (cd.nmcd.rc.left + sc(16), (cd.nmcd.rc.top + cd.nmcd.rc.bottom) / 2);
                        iline(dc, cx - sc(4), cy - sc(2), cx, cy + sc(2), pal().text);
                        iline(dc, cx, cy + sc(2), cx + sc(4), cy - sc(2), pal().text);
                        text(dc, title, rc(cd.nmcd.rc.left + sc(28), cd.nmcd.rc.top, cd.nmcd.rc.right, cd.nmcd.rc.bottom), pal().text, DT_LEFT);
                        SelectObject(dc, of);
                        DeleteObject(f_head);
                        return CDRF_SKIPDEFAULT as isize;
                    }
                }
            }
            let row = ST.with(|c| {
                let mut st = c.try_borrow_mut().ok()?;
                let State { dir, rows, .. } = &mut *st;
                let r = rows.get_mut(i)?;
                let p = crate::bin_item_of(&r.name).map(|b| b.orig).unwrap_or_else(|| dir.join(&r.name));
                if r.icon < 0 && !r.hdr { r.icon = icon_of(&p, r.dir); }
                let path = p.to_string_lossy().into_owned();
                Some((r.name.clone(), r.dir, r.time, r.size, r.icon, r.hdr, path))
            });
            let Some((name, is_dir, time, size, icon, hdr, path)) = row else { return CDRF_DODEFAULT as isize };
            let mut r = RECT { left: LVIR_BOUNDS as i32, ..std::mem::zeroed() };
            SendMessageW(list, LVM_GETITEMRECT, i, &mut r as *mut _ as isize);
            if crate::VIEW_MODE.load(Relaxed) == 5 {
                return tile_draw(dc, list, i, &r, &name, &path, is_dir, time, size, icon, hdr);
            }
            let row_r = rc(0, r.top, cr.right, r.bottom);
            let b = CreateSolidBrush(listbg());
            FillRect(dc, &row_r, b);
            DeleteObject(b);
            if hdr {
                // a date heading: only its name, in the accent colour, never highlighted
                let x0 = r.left;
                SetBkMode(dc, TRANSPARENT as i32);
                let of = SelectObject(dc, fonts().2 as HFONT);
                text(dc, &name[1..], rc(x0 + sc(16), r.top, cr.right, r.bottom), pal().accent, DT_LEFT);
                fill(dc, rc(sc(16), r.bottom - 1, cr.right - sc(16), r.bottom), pal().line, 0);
                SelectObject(dc, of);
                return CDRF_SKIPDEFAULT as isize;
            }
            let sel = SendMessageW(list, LVM_GETITEMSTATE, i, (LVIS_SELECTED | LVIS_DROPHILITED) as isize) as u32 & (LVIS_SELECTED | LVIS_DROPHILITED) != 0; // or a drag is over it
            let hot = ROWHOT.get() == i as isize;
            let focus = GetFocus() == list;
            let pill = rc(sc(6), r.top + sc(2), cr.right - sc(6), r.bottom - sc(2));
            let bg = match (sel, focus) {
                (true, true) => mix(listbg(), pal().accent, if hot { 0.26 } else { 0.20 }),
                (true, false) => mix(listbg(), pal().text, 0.10),
                _ if hot => mix(listbg(), pal().text, 0.055),
                _ => listbg(),
            };
            if bg != listbg() { fill(dc, pill, bg, sc(8)); } // control radius 4
            if sel { fill(dc, rc(pill.left, pill.top + sc(6), pill.left + sc(3), pill.bottom - sc(6)), if focus { pal().accent } else { pal().dim }, sc(3)); }
            // columns from the header widths (left of the row = minus the horizontal scroll);
            // the Recycle Bin view carries a fifth column (Type) after Size
            let in_bin = ST.with(|c| c.try_borrow().map_or(false, |s| crate::is_bin(&s.dir)));
            let ncols = if in_bin { 5 } else { 4 };
            let cw: Vec<i32> = (0..ncols).map(|k| SendMessageW(list, LVM_GETCOLUMNWIDTH, k, 0) as i32).collect();
            let x: Vec<i32> = (0..ncols).map(|k| r.left + cw[..k].iter().sum::<i32>()).collect();
            let (iw, ih) = (sc(20), sc(20));
            let ic = winrust_common::shell_icon::file(&path, iw);
            let ic = if ic != 0 { ic } else { winrust_common::shell_icon::known(if crate::is_drive_root(&name) { "drive" } else if is_dir { "folder" } else { "app" }, iw) };
            if ic != 0 { DrawIconEx(dc, x[0] + sc(16), (r.top + r.bottom - ih) / 2, ic as HICON, iw, ih, 0, ptr::null_mut(), DI_NORMAL); }
            let (.., f_name, f_det) = fonts();
            SetBkMode(dc, TRANSPARENT as i32);
            let of = SelectObject(dc, f_name as HFONT);
            let p = Path::new(&name);
            // search hits are absolute paths: show the name, and where it lies in the type column.
            // This PC rows are absolute too (standard folders, drive roots) but are no search hits:
            // they take their shown name (folder label / "Windows (C:)") and a real type.
            let hit_of_search = SEARCHING.with_borrow(|s| s.is_some());
            let shown = if hit_of_search { p.file_name().map_or(name.clone(), |n| n.to_string_lossy().into_owned()) } else { crate::shown_name(&name, crate::desk()) };
            text(dc, &shown, rc(x[0] + sc(16) + iw + sc(12), r.top, x[1] - sc(8), r.bottom), pal().text, DT_LEFT);
            SelectObject(dc, f_det as HFONT);
            let dim = if sel { mix(pal().dim, pal().text, 0.45) } else { pal().dim };
            let drive = crate::is_drive_root(&name);
            let date_text = if drive { crate::drive_capacity_text(size, time) } else { friendly_date(time) };
            text(dc, &date_text, rc(x[1] + sc(10), r.top, x[2] - sc(8), r.bottom), dim, DT_LEFT);
            let kind = if in_bin {
                crate::bin_item_of(&name).and_then(|b| b.orig.parent().map(|d| d.to_string_lossy().into_owned())).unwrap_or_default()
            } else if hit_of_search {
                p.parent().map_or(String::new(), |d| d.to_string_lossy().into_owned())
            } else if crate::is_drive_root(&name) {
                crate::drive_kind_text(&name)
            } else {
                type_text(&name, is_dir)
            };
            text(dc, &kind, rc(x[2] + sc(10), r.top, x[3] - sc(8), r.bottom), dim, DT_LEFT | DT_PATH_ELLIPSIS);
            if drive && size > 0 {
                // the capacity bar: used share filled in the accent, like Explorer's This PC
                let (bl, br) = (x[3] + sc(6), x[3] + cw[3] - sc(14));
                let (bt, bb) = ((r.top + r.bottom) / 2 - sc(3), (r.top + r.bottom) / 2 + sc(3));
                fill(dc, rc(bl, bt, br, bb), mix(listbg(), pal().text, 0.14), sc(6));
                let used = ((br - bl) as u64 * size.saturating_sub(time) / size) as i32;
                if used > 0 { fill(dc, rc(bl, bt, bl + used, bb), pal().accent, sc(6)); }
            } else if !is_dir || in_bin { text(dc, &size_text(size), rc(x[3], r.top, x[3] + cw[3] - sc(14), r.bottom), dim, DT_RIGHT); }
            if in_bin {
                let ty = crate::bin_item_of(&name).map(|b| type_text(&b.orig.to_string_lossy(), is_dir)).unwrap_or_default();
                text(dc, &ty, rc(x[4] + sc(10), r.top, x[4] + cw[4] - sc(8), r.bottom), dim, DT_LEFT);
            }
            SelectObject(dc, of);
            CDRF_SKIPDEFAULT as isize
        }
        _ => CDRF_DODEFAULT as isize,
    }
}

/// Name column takes what the other columns leave (including the bin view's fifth), so the list never needs a horizontal scrollbar.
pub unsafe fn fit_columns(list: HWND) {
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(list, &mut cr);
    let rest: i32 = (1..5).map(|k| SendMessageW(list, LVM_GETCOLUMNWIDTH, k, 0) as i32).sum();
    SendMessageW(list, LVM_SETCOLUMNWIDTH, 0, (cr.right - rest).max(sc(200)) as isize);
}

/// The list row under the pointer (-1: none), kept by the list's subclass.
pub fn row_hot() -> isize { ROWHOT.get() }

/// Repaints one row (hover moved on or off it).
unsafe fn redraw_row(list: HWND, i: isize) {
    if i < 0 { return; }
    let mut r = RECT { left: LVIR_BOUNDS as i32, ..std::mem::zeroed() };
    if SendMessageW(list, LVM_GETITEMRECT, i as usize, &mut r as *mut _ as isize) != 0 {
        let mut cr: RECT = std::mem::zeroed();
        GetClientRect(list, &mut cr);
        InvalidateRect(list, &rc(0, r.top, cr.right, r.bottom), 0);
    }
}

/// Column header, drawn by hand: bar colour, white / dim title, a sort arrow on the sorted column. The header reports its
/// custom draw to its parent, the list, so the hook sits on the list.
unsafe extern "system" fn list_sub(h: HWND, m: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    if m == WM_MOUSEMOVE {
        // hover row for list_draw
        let mut ht: LVHITTESTINFO = std::mem::zeroed();
        ht.pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
        let i = SendMessageW(h, LVM_HITTEST, 0, &mut ht as *mut _ as isize);
        let old = ROWHOT.replace(i);
        if old != i {
            redraw_row(h, old);
            redraw_row(h, i);
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            TrackMouseEvent(&mut tme);
        }
    } else if m == WM_MOUSELEAVE {
        redraw_row(h, ROWHOT.replace(-1));
    } else if m == WM_SETFOCUS || m == WM_KILLFOCUS {
        InvalidateRect(h, ptr::null(), 0); // the selection is accent-coloured only while the list has the focus
    }
    if m == WM_NOTIFY {
        let nm = &*(lp as *const NMCUSTOMDRAW);
        let hdr = SendMessageW(h, LVM_GETHEADER, 0, 0) as HWND;
        if nm.hdr.hwndFrom == hdr && nm.hdr.code == NM_CUSTOMDRAW {
            return match nm.dwDrawStage {
                CDDS_PREPAINT => {
                    let b = CreateSolidBrush(pal().bg); // the bar behind the columns too
                    FillRect(nm.hdc, &nm.rc, b);
                    DeleteObject(b);
                    CDRF_NOTIFYITEMDRAW as isize
                }
                CDDS_ITEMPREPAINT => {
                    let (dc, r, i) = (nm.hdc, nm.rc, nm.dwItemSpec);
                    let b = CreateSolidBrush(pal().bg);
                    FillRect(dc, &r, b);
                    DeleteObject(b);
                    fill(dc, rc(r.right - 1, r.top + sc(6), r.right, r.bottom - sc(6)), pal().line, 0);
                    let mut buf = [0u16; 128];
                    let mut it: HDITEMW = std::mem::zeroed();
                    it.mask = HDI_TEXT;
                    it.pszText = buf.as_mut_ptr();
                    it.cchTextMax = 128;
                    SendMessageW(hdr, HDM_GETITEMW, i, &mut it as *mut _ as isize);
                    let sorted = SORT_COL.load(Relaxed) == i;
                    let arrow = if !sorted { "" } else if SORT_ASC.load(Relaxed) { "  \u{2191}" } else { "  \u{2193}" };
                    let f = font(12, if sorted { 600 } else { 400 }, ui_face()) as HFONT; // Caption
                    let of = SelectObject(dc, f);
                    SetBkMode(dc, TRANSPARENT as i32);
                    let align = if i == 3 { DT_RIGHT } else { DT_LEFT }; // the size column is right-aligned like its numbers
                    text(dc, &format!("{}{arrow}", wstr(buf.as_ptr())), rc(r.left + sc(10), r.top, r.right - sc(14), r.bottom), if sorted { pal().text } else { pal().dim }, align);
                    SelectObject(dc, of);
                    DeleteObject(f);
                    CDRF_SKIPDEFAULT as isize
                }
                _ => 0,
            };
        }
    }
    DefSubclassProc(h, m, wp, lp)
}

// ---------- layout and hit testing ----------

struct Layout { tabs: Vec<RECT>, close: Vec<RECT>, plus: RECT, back: RECT, fwd: RECT, up: RECT, reload: RECT, pill: RECT, search: RECT, view: RECT, more: RECT, cmds: Vec<RECT>, cmdk: Vec<i32> }

fn rc(l: i32, t: i32, r: i32, b: i32) -> RECT { RECT { left: l, top: t, right: r, bottom: b } }

/// Win11 search box width: 280 on a wide window, shrinking towards 200 (and below on a very
/// narrow one, so the address pill keeps at least 180).
fn search_w(cw: i32, pill_left: i32) -> i32 {
    let want = (cw / 3).clamp(sc(200), sc(280));
    let room = cw - sc(12) - pill_left - sc(8) - sc(180); // right margin + gap + address pill minimum
    want.min(room.max(sc(120)))
}

fn layout(cw: i32, _n: usize) -> Layout {
    // single-window navigation: no tabs; Win11 rows are 48 (nav + address + search) over 48 (command bar)
    let tabs: Vec<RECT> = vec![];
    let close: Vec<RECT> = vec![];
    let plus = rc(-100, -100, -90, -90);
    let (by0, by1, bs) = (sc(8), sc(40), sc(32)); // 32-tall controls centred in the 48 row
    let btn = |i: i32| rc(sc(12) + i * (bs + sc(4)), by0, sc(12) + i * (bs + sc(4)) + bs, by1);
    let view = rc(-100, -100, -90, -90); // View lives in the command bar now
    let more = rc(-100, -100, -90, -90);
    let reload = btn(3);
    let pill_left = reload.right + sc(8);
    let sw = search_w(cw, pill_left);
    let search = rc(cw - sc(12) - sw, by0, cw - sc(12), by1);
    let pill = rc(pill_left, by0, search.left - sc(8), by1);
    // the Win11 command bar row: 48 tall, 36-tall buttons centred in it; narrow windows fold Sort/View into More
    let mut cmdk: Vec<i32> = vec![0, 1, 2, 3, 4, 5];
    if cw >= sc(700) { cmdk.extend([6, 7]); }
    cmdk.push(8);
    let (cy0, cy1) = (sc(54), sc(90));
    let mut cmds = Vec::new();
    let mut x = sc(12);
    for &k in &cmdk {
        if k == 8 {
            cmds.push(rc(cw - sc(12) - sc(CMD_W[8]), cy0, cw - sc(12), cy1));
        } else {
            if k == 1 || k == 6 { x += sc(12); } // group separator gap (the line is drawn centred in it)
            cmds.push(rc(x, cy0, x + sc(CMD_W[k as usize]), cy1));
            x += sc(CMD_W[k as usize]) + sc(4);
        }
    }
    Layout { tabs, close, plus, back: btn(0), fwd: btn(1), up: btn(2), reload, pill, search, view, more, cmds, cmdk }
}

fn inside(r: &RECT, x: i32, y: i32) -> bool { x >= r.left && x < r.right && y >= r.top && y < r.bottom }

fn hit(l: &Layout, x: i32, y: i32) -> i32 {
    for (i, c) in l.close.iter().enumerate() { if inside(c, x, y) && l.tabs.len() > 1 { return CLOSE + i as i32; } }
    for (i, t) in l.tabs.iter().enumerate() { if inside(t, x, y) { return TAB + i as i32; } }
    for (k, r) in [(BACK, &l.back), (FWD, &l.fwd), (UP, &l.up), (RELOAD, &l.reload), (SEARCH, &l.search), (VIEW, &l.view), (MORE, &l.more), (PLUS, &l.plus)] {
        if inside(r, x, y) { return k; }
    }
    for (i, r) in l.cmds.iter().enumerate() { if inside(r, x, y) { return CMD + l.cmdk[i]; } }
    NONE
}

/// Puts the one edit box inside the address pill, or inside the search box while searching.
pub fn place_edit(chrome: HWND) {
    unsafe {
        let edit = ST.with(|c| c.try_borrow().map_or(ptr::null_mut(), |s| s.edit));
        if edit.is_null() { return; }
        let mut r: RECT = std::mem::zeroed();
        GetClientRect(chrome, &mut r);
        let l = layout(r.right, 1);
        let box_r = if SEARCH_EDIT.get() { l.search } else { l.pill };
        let eh = sc(20);
        MoveWindow(edit, box_r.left + sc(36), (box_r.top + box_r.bottom - eh) / 2, (box_r.right - box_r.left - sc(36) - sc(12)).max(0), eh, 1);
        if GetFocus() != edit { ShowWindow(edit, SW_HIDE); } // the painted crumbs / query show instead until the box is clicked
    }
}

// ---------- painting ----------

/// GDI+ for anti-aliased rounded shapes (started once in main); fill() falls back to plain GDI without it.
pub fn gdiplus_start() {
    use winrust_common::dynapi::gdip::{GdiplusStartup, GdiplusStartupInput};
    unsafe {
        let (mut tok, mut inp): (usize, GdiplusStartupInput) = (0, std::mem::zeroed());
        inp.GdiplusVersion = 1;
        GdiplusStartup(&mut tok, &inp, ptr::null_mut());
    }
}

/// Fills `r` (right / bottom exclusive) in `c`; `rad` > 0 rounds the corners (rad = corner diameter), anti-aliased.
pub(crate) unsafe fn fill(dc: HDC, r: RECT, c: u32, rad: i32) {
    let rad = if winrust_common::style::style().square() { 0 } else { rad };
    use winrust_common::dynapi::gdip::*;
    let (wd, ht) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
    if wd <= 0.0 || ht <= 0.0 { return; }
    let mut g: *mut GpGraphics = ptr::null_mut();
    if rad <= 0 || GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
        let b = CreateSolidBrush(c);
        if rad <= 0 {
            FillRect(dc, &r, b);
        } else {
            let (ob, op) = (SelectObject(dc, b), SelectObject(dc, GetStockObject(NULL_PEN)));
            RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, rad, rad);
            SelectObject(dc, ob);
            SelectObject(dc, op);
        }
        DeleteObject(b);
        return;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf); // pixel i spans [i, i+1): straight edges stay crisp
    let (x, y, d) = (r.left as f32, r.top as f32, (rad as f32).min(wd).min(ht));
    let mut path: *mut GpPath = ptr::null_mut();
    GdipCreatePath(FillModeAlternate, &mut path);
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + wd - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + wd - d, y + ht - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + ht - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    let mut br: *mut GpSolidFill = ptr::null_mut();
    GdipCreateSolidFill(0xFF00_0000 | (c & 255) << 16 | (c & 0xFF00) | (c >> 16 & 255), &mut br); // COLORREF -> ARGB
    GdipFillPath(g, br as *mut GpBrush, path);
    GdipDeleteBrush(br as *mut GpBrush);
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}

pub(crate) unsafe fn text(dc: HDC, s: &str, mut r: RECT, c: u32, flags: u32) {
    SetTextColor(dc, c);
    DrawTextW(dc, w(s).as_ptr(), -1, &mut r, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
}

/// A rounded highlight that eases in on hover and flashes in the accent colour on click; `base` is what it sits on.
unsafe fn glow(dc: HDC, key: i32, r: RECT, base: u32, to: u32, rad: i32, on: bool) {
    let (t, p) = (hv(key, on), press_t(key));
    if t > 0.01 || p > 0.0 { fill(dc, r, mix(mix(base, to, t), pal().accent, 0.45 * p), rad); }
}

// Command-bar icons are drawn as GDI vectors, never as icon-font glyphs: a stripped PE may lack
// Segoe Fluent Icons / MDL2, which left the bar as bare text. Vectors render identically everywhere.
unsafe fn iline(dc: HDC, x0: i32, y0: i32, x1: i32, y1: i32, c: u32) {
    let p = CreatePen(PS_SOLID, sc(2).max(1), c);
    let op = SelectObject(dc, p);
    MoveToEx(dc, x0, y0, ptr::null_mut());
    LineTo(dc, x1, y1);
    SelectObject(dc, op);
    DeleteObject(p);
}

unsafe fn irect(dc: HDC, r: RECT, c: u32, filled: bool) {
    let p = CreatePen(PS_SOLID, sc(2).max(1), c);
    let b = if filled { CreateSolidBrush(c) } else { GetStockObject(NULL_BRUSH) };
    let (op, ob) = (SelectObject(dc, p), SelectObject(dc, b));
    Rectangle(dc, r.left, r.top, r.right, r.bottom);
    SelectObject(dc, op);
    SelectObject(dc, ob);
    DeleteObject(p);
    if filled { DeleteObject(b); }
}

unsafe fn icircle(dc: HDC, r: RECT, c: u32, filled: bool) {
    let p = CreatePen(PS_SOLID, sc(2).max(1), c);
    let b = if filled { CreateSolidBrush(c) } else { GetStockObject(NULL_BRUSH) };
    let (op, ob) = (SelectObject(dc, p), SelectObject(dc, b));
    Ellipse(dc, r.left, r.top, r.right, r.bottom);
    SelectObject(dc, op);
    SelectObject(dc, ob);
    DeleteObject(p);
    if filled { DeleteObject(b); }
}

/// One 20px icon centred in `r`. Kinds: nav 100 back, 101 fwd, 102 up, 103 reload, 104 search;
/// commands 0 new, 1 cut, 2 copy, 3 paste, 4 rename, 5 delete, 6 sort, 7 view, 8 more.
unsafe fn draw_icon(dc: HDC, kind: i32, r: RECT, ink: u32, thumbs: bool) {
    let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let s = sc(10); // half of the 20px Win11 icon
    match kind {
        100 => { iline(dc, cx + s, cy - s, cx - s, cy, ink); iline(dc, cx - s, cy, cx + s, cy + s, ink); iline(dc, cx - s, cy, cx + s, cy, ink); }
        101 => { iline(dc, cx - s, cy - s, cx + s, cy, ink); iline(dc, cx + s, cy, cx - s, cy + s, ink); iline(dc, cx - s, cy, cx + s, cy, ink); }
        102 => { iline(dc, cx - s, cy + sc(2), cx, cy - s, ink); iline(dc, cx, cy - s, cx + s, cy + sc(2), ink); iline(dc, cx, cy - s, cx, cy + s, ink); }
        103 => {
            let p = CreatePen(PS_SOLID, sc(2).max(1), ink);
            let (op, ob) = (SelectObject(dc, p), SelectObject(dc, GetStockObject(NULL_BRUSH)));
            Arc(dc, cx - s, cy - s, cx + s, cy + s, cx + s, cy - s, cx - s, cy + sc(2));
            SelectObject(dc, op);
            SelectObject(dc, ob);
            DeleteObject(p);
            iline(dc, cx + s, cy - s, cx + s - sc(5), cy - s, ink);
            iline(dc, cx + s, cy - s, cx + s, cy - s + sc(5), ink);
        }
        104 => {
            icircle(dc, rc(cx - s, cy - s, cx + sc(3), cy + sc(3)), ink, false);
            iline(dc, cx + sc(2), cy + sc(2), cx + s, cy + s, ink);
        }
        0 => {
            icircle(dc, rc(cx - s, cy - s, cx + s, cy + s), ink, false);
            iline(dc, cx - sc(4), cy, cx + sc(4), cy, ink);
            iline(dc, cx, cy - sc(4), cx, cy + sc(4), ink);
        }
        1 => {
            icircle(dc, rc(cx - s, cy + sc(2), cx - sc(2), cy + s), ink, false);
            icircle(dc, rc(cx + sc(2), cy + sc(2), cx + s, cy + s), ink, false);
            iline(dc, cx - sc(3), cy + sc(3), cx + s, cy - s, ink);
            iline(dc, cx + sc(3), cy + sc(3), cx - s, cy - s, ink);
        }
        2 => {
            irect(dc, rc(cx - s, cy - sc(4), cx + sc(3), cy + s), ink, false);
            irect(dc, rc(cx - sc(3), cy - s, cx + s, cy + sc(4)), ink, false);
        }
        3 => {
            irect(dc, rc(cx - sc(6), cy - sc(5), cx + sc(6), cy + s), ink, false);
            irect(dc, rc(cx - sc(3), cy - s, cx + sc(3), cy - sc(3)), ink, true);
            iline(dc, cx - sc(3), cy + sc(1), cx + sc(3), cy + sc(1), ink);
            iline(dc, cx - sc(3), cy + sc(4), cx + sc(3), cy + sc(4), ink);
        }
        4 => {
            iline(dc, cx - sc(5), cy + sc(5), cx + sc(4), cy - sc(4), ink);
            iline(dc, cx + sc(2), cy - sc(6), cx + sc(6), cy - sc(2), ink);
            iline(dc, cx - s, cy + s, cx + sc(4), cy + s, ink);
        }
        5 => {
            iline(dc, cx - s, cy - sc(4), cx + s, cy - sc(4), ink);
            iline(dc, cx - sc(2), cy - s, cx + sc(2), cy - s, ink);
            iline(dc, cx - sc(5), cy - sc(4), cx - sc(4), cy + s, ink);
            iline(dc, cx + sc(5), cy - sc(4), cx + sc(4), cy + s, ink);
            iline(dc, cx - sc(4), cy + s, cx + sc(4), cy + s, ink);
            iline(dc, cx, cy - sc(1), cx, cy + sc(4), ink);
        }
        6 => {
            iline(dc, cx - sc(3), cy - s, cx - sc(3), cy + s, ink);
            iline(dc, cx - sc(6), cy - sc(4), cx - sc(3), cy - s, ink);
            iline(dc, cx - sc(3), cy - s, cx, cy - sc(4), ink);
            iline(dc, cx + sc(3), cy - s, cx + sc(3), cy + s, ink);
            iline(dc, cx, cy + sc(4), cx + sc(3), cy + s, ink);
            iline(dc, cx + sc(3), cy + s, cx + sc(6), cy + sc(4), ink);
        }
        7 if thumbs => {
            for (dx, dy) in [(-s, -s), (sc(1), -s), (-s, sc(1)), (sc(1), sc(1))] {
                irect(dc, rc(cx + dx, cy + dy, cx + dx + sc(6), cy + dy + sc(6)), ink, false);
            }
        }
        7 => {
            for dy in [-sc(5), 0, sc(5)] {
                icircle(dc, rc(cx - s, cy + dy - sc(1), cx - s + sc(2), cy + dy + sc(1)), ink, true);
                iline(dc, cx - sc(3), cy + dy, cx + s, cy + dy, ink);
            }
        }
        _ => {
            for dx in [-sc(5), 0, sc(5)] {
                icircle(dc, rc(cx + dx - sc(1), cy - sc(1), cx + dx + sc(1), cy + sc(1)), ink, true);
            }
        }
    }
}

unsafe fn paint_chrome(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(hwnd, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut cr);
    // everything painting needs from the window state, copied out so nothing is borrowed while drawing
    let snap = ST.with(|c| c.try_borrow().ok().map(|s| (s.tabs.iter().map(label).collect::<Vec<_>>(), s.active, s.hist.pos > 0, s.hist.pos + 1 < s.hist.v.len(), s.thumbs, s.edit, s.dir.clone(), SendMessageW(s.list, 0x1032, 0, 0))));
    let Some((labels, active, can_back, can_fwd, thumbs, edit, dir, seln)) = snap else { EndPaint(hwnd, &ps); return };
    let clip = windows_sys::Win32::System::DataExchange::IsClipboardFormatAvailable(15) != 0; // CF_HDROP
    BUSY.set(false);
    let (dc, bmp) = (CreateCompatibleDC(wdc), CreateCompatibleBitmap(wdc, cr.right, cr.bottom));
    let old = SelectObject(dc, bmp);
    let bg = CreateSolidBrush(pal().bg);
    FillRect(dc, &cr, bg);
    DeleteObject(bg);
    winrust_common::style::backdrop(dc, cr, sc(100) as f32 / 100.0);
    SetBkMode(dc, TRANSPARENT as i32);
    let l = layout(cr.right, labels.len());
    let hot = HOT.get();
    let (f_txt, f_glyph, f_small) = (font(14, 400, ui_face()) as HFONT, font(16, 400, winrust_common::style::icon_face()) as HFONT, font(12, 400, winrust_common::style::icon_face()) as HFONT); // Body 14
    let of = SelectObject(dc, f_txt);

    // tabs
    for (i, t) in l.tabs.iter().enumerate() {
        let on = i == active;
        let (th, ta) = (hv(TAB + i as i32, hot == TAB + i as i32 || hot == CLOSE + i as i32), hv(1000 + i as i32, on));
        let p = press_t(TAB + i as i32);
        fill(dc, *t, mix(mix(mix(pal().bg, pal().hover, th), pal().active, ta), pal().accent, 0.35 * p), sc(8));
        if ta > 0.01 { fill(dc, rc(t.left + (t.right - t.left) / 2 - sc(12), t.bottom - sc(3), t.left + (t.right - t.left) / 2 + sc(12), t.bottom), mix(pal().active, pal().accent, ta), sc(3)); }
        SelectObject(dc, f_txt);
        text(dc, &labels[i], rc(t.left + sc(14), t.top, t.right - sc(if labels.len() > 1 { 30 } else { 10 }), t.bottom), mix(pal().dim, pal().text, ta.max(th)), DT_LEFT);
        if labels.len() > 1 && (on || th > 0.05) {
            let c = l.close[i];
            glow(dc, CLOSE + i as i32, c, mix(pal().bg, pal().active, ta), pal().hover, sc(6), hot == CLOSE + i as i32);
            SelectObject(dc, f_small);
            text(dc, "\u{E711}", c, mix(pal().dim, pal().text, if hot == CLOSE + i as i32 { 1.0 } else { 0.4 }), DT_CENTER);
        }
    }
    glow(dc, PLUS, l.plus, pal().bg, pal().hover, sc(6), hot == PLUS);
    SelectObject(dc, f_small);
    text(dc, "\u{E710}", l.plus, pal().dim, DT_CENTER);

    // toolbar buttons (vector icons: PE may lack the icon font)
    for (k, r, icon, enabled) in [(BACK, l.back, 100, can_back), (FWD, l.fwd, 101, can_fwd), (UP, l.up, 102, true), (RELOAD, l.reload, 103, true)] {
        if enabled { glow(dc, k, r, pal().bg, pal().hover, sc(8), hot == k); }
        draw_icon(dc, icon, r, if enabled { pal().text } else { off() }, thumbs);
    }

    // the command bar row, Win11 shape: New/Sort/View carry icon + label + chevron; Cut/Copy/Paste/
    // Rename/Delete and More are icon-only. Disabled buttons keep their icon, greyed.
    for (i, r) in l.cmds.iter().enumerate() {
        let k = l.cmdk[i];
        let enabled = match k { 1 | 2 | 5 => seln > 0, 4 => seln == 1, 3 => clip, _ => true };
        if k == 1 || k == 6 { fill(dc, rc(r.left - sc(8), r.top + sc(6), r.left - sc(7), r.bottom - sc(6)), pal().line, 0); }
        if enabled { glow(dc, CMD + k, *r, pal().bg, pal().hover, sc(8), hot == CMD + k); }
        let ink = if enabled { pal().text } else { off() };
        if matches!(k, 0 | 6 | 7) {
            draw_icon(dc, k, rc(r.left + sc(6), r.top, r.left + sc(32), r.bottom), ink, thumbs);
            SelectObject(dc, f_txt);
            text(dc, &cmd_label(k), rc(r.left + sc(34), r.top, r.right - sc(20), r.bottom), ink, DT_LEFT);
            // dropdown chevron (vector, like the icons)
            let (cx, cy) = (r.right - sc(11), (r.top + r.bottom) / 2);
            iline(dc, cx - sc(4), cy - sc(2), cx, cy + sc(2), ink);
            iline(dc, cx, cy + sc(2), cx + sc(4), cy - sc(2), ink);
        } else {
            draw_icon(dc, k, *r, ink, thumbs);
        }
    }

    // address pill: Win11 control radius 4, accent outline while it is being edited
    let focused = !edit.is_null() && GetFocus() == edit && !SEARCH_EDIT.get();
    let f = hv(2000, focused);
    fill(dc, l.pill, mix(pal().line, pal().accent, f), sc(8));
    fill(dc, rc(l.pill.left + 1, l.pill.top + 1, l.pill.right - 1, l.pill.bottom - 1), pill(), sc(7));
    SelectObject(dc, f_glyph);
    if crate::is_thispc(&dir) {
        // This PC keeps its own computer icon in the address pill, never the generic folder glyph.
        let px = sc(20);
        if !winrust_common::shell_icon::draw_named(dc as isize, "thispc", l.pill.left + sc(10), (l.pill.top + l.pill.bottom - px) / 2, px) {
            text(dc, "\u{E977}", rc(l.pill.left + sc(6), l.pill.top, l.pill.left + sc(34), l.pill.bottom), mix(pal().dim, pal().accent, f), DT_CENTER);
        }
    } else if crate::is_bin(&dir) {
        let px = sc(20);
        if !winrust_common::shell_icon::draw_named(dc as isize, "recycle", l.pill.left + sc(10), (l.pill.top + l.pill.bottom - px) / 2, px) {
            text(dc, "\u{E74D}", rc(l.pill.left + sc(6), l.pill.top, l.pill.left + sc(34), l.pill.bottom), mix(pal().dim, pal().accent, f), DT_CENTER);
        }
    } else {
        text(dc, "\u{E838}", rc(l.pill.left + sc(6), l.pill.top, l.pill.left + sc(34), l.pill.bottom), mix(pal().dim, pal().accent, f), DT_CENTER);
    }
    // not being edited: the path as clickable parts, like Windows 11 Explorer ("C: > Users > me"); the edit box is hidden
    let mut crumbs = vec![];
    if !focused {
        let (x0, x1) = (l.pill.left + sc(36), l.pill.right - sc(12));
        let (t, b) = (l.pill.top + sc(4), l.pill.bottom - sc(4));
        {
            let parts = crumbs_of(&dir);
            let width = |s: &str| { let mut r = rc(0, 0, 0, 0); DrawTextW(dc, w(s).as_ptr(), -1, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX); r.right + sc(16) };
            let chev = sc(18);
            SelectObject(dc, f_txt);
            let ws: Vec<i32> = parts.iter().map(|p| width(&p.0)).collect();
            // too long: drop parts from the left; a "..." part then opens the last one dropped
            let mut first = 0;
            while first + 1 < parts.len() && ws[first..].iter().sum::<i32>() + chev * (parts.len() - first) as i32 + width("\u{2026}") > x1 - x0 { first += 1; }
            let mut shown: Vec<(String, PathBuf, i32)> = vec![];
            if first > 0 { shown.push(("\u{2026}".into(), parts[first - 1].1.clone(), width("\u{2026}"))); }
            shown.extend(parts[first..].iter().zip(&ws[first..]).map(|(p, &wd)| (p.0.clone(), p.1.clone(), wd)));
            let mut x = x0;
            let last = shown.len().saturating_sub(1);
            for (i, (label, path, wd)) in shown.into_iter().enumerate() {
                let r = rc(x, t, (x + wd).min(x1), b);
                glow(dc, CRUMB + i as i32, r, pill(), pal().hover, sc(8), hot == CRUMB + i as i32);
                SelectObject(dc, f_txt);
                text(dc, &label, r, if i == last { pal().text } else { mix(pal().dim, pal().text, if hot == CRUMB + i as i32 { 1.0 } else { 0.35 }) }, DT_CENTER);
                crumbs.push((r, path));
                x = r.right;
                if i < last {
                    SelectObject(dc, f_small);
                    text(dc, "\u{E76C}", rc(x, t, x + chev, b), mix(pal().dim, pill(), 0.3), DT_CENTER);
                    x += chev;
                }
            }
        }
    }
    CRUMBS.set(crumbs);

    // the independent Win11 search box: 32 tall, control radius 4, accent outline while editing;
    // placeholder names the current folder, like Explorer ("Search Documents")
    let s_focused = !edit.is_null() && GetFocus() == edit && SEARCH_EDIT.get();
    let sf = hv(2001, s_focused);
    fill(dc, l.search, mix(mix(pal().line, pal().dim, 0.5 * hv(2002, hot == SEARCH)), pal().accent, sf), sc(8));
    fill(dc, rc(l.search.left + 1, l.search.top + 1, l.search.right - 1, l.search.bottom - 1), pill(), sc(7));
    draw_icon(dc, 104, rc(l.search.left + sc(6), l.search.top, l.search.left + sc(30), l.search.bottom), mix(pal().dim, pal().accent, sf), thumbs);
    if !s_focused {
        let q = SEARCH_TEXT.with_borrow(|t| t.clone());
        SelectObject(dc, f_txt);
        if q.is_empty() {
            let here = crumbs_of(&dir).last().map(|c| c.0.clone()).unwrap_or_default();
            let ph = tf!("Поиск: {}", "Search {}", ja: "{} の検索", pt: "Pesquisar em {}", zh: "搜索 {}", here);
            text(dc, &ph, rc(l.search.left + sc(36), l.search.top, l.search.right - sc(12), l.search.bottom), pal().dim, DT_LEFT);
        } else {
            text(dc, &q, rc(l.search.left + sc(36), l.search.top, l.search.right - sc(12), l.search.bottom), pal().text, DT_LEFT);
        }
    }

    fill(dc, rc(0, cr.bottom - 1, cr.right, cr.bottom), pal().line, 0); // hairline under the chrome
    BitBlt(wdc, 0, 0, cr.right, cr.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, of);
    for f in [f_txt, f_glyph, f_small] { DeleteObject(f); }
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    if BUSY.get() { SetTimer(hwnd, 4, 16, None); } else { KillTimer(hwnd, 4); }
    EndPaint(hwnd, &ps);
}

/// Item / selection counts and the sort order, along the bottom edge.
pub unsafe fn paint_status(h: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let dc = BeginPaint(h, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    let strip = rc(0, cr.bottom - sc(STATUS_H), cr.right, cr.bottom);
    let bg = CreateSolidBrush(pal().bg);
    FillRect(dc, &strip, bg);
    DeleteObject(bg);
    winrust_common::style::backdrop(dc, strip, sc(100) as f32 / 100.0);
    fill(dc, rc(0, strip.top, cr.right, strip.top + 1), pal().line, 0); // hairline above the status line
    let snap = ST.with(|c| {
        c.try_borrow().ok().map(|s| {
            // selected count and the total size of the selected files
            let (mut n, mut bytes, mut i) = (0usize, 0u64, -1isize);
            loop {
                i = SendMessageW(s.list, LVM_GETNEXTITEM, i as usize, LVNI_SELECTED as isize);
                let Some(r) = usize::try_from(i).ok().and_then(|i| s.rows.get(i)) else { break };
                if r.hdr { continue; }
                n += 1;
                if !r.dir { bytes += r.size; }
            }
            (s.rows.iter().filter(|r| !r.hdr).count(), n, bytes)
        })
    });
    if let Some((n, sel, bytes)) = snap {
        let selected = |s: usize| tf!("выбрано: {}", "{} selected", ja: "{} 個選択", pt: "{} selecionado(s)", zh: "已选择 {} 项", s);
        let left = match (sel, bytes) {
            (0, _) => items_text(n),
            (s, 0) => format!("{}  \u{00B7}  {}", items_text(n), selected(s)),
            (s, b) => format!("{}  \u{00B7}  {}  \u{00B7}  {}", items_text(n), selected(s), size_text(b)),
        };
        let left = crate::jobs::status_text().unwrap_or(left); // a copy, packing or unpacking in progress
        let f = font(12, 400, ui_face()) as HFONT;
        let of = SelectObject(dc, f);
        SetBkMode(dc, TRANSPARENT as i32);
        text(dc, &left, rc(strip.left + sc(16), strip.top, strip.right - sc(16), strip.bottom), pal().dim, DT_LEFT);
        SelectObject(dc, of);
        DeleteObject(f);
    }
    EndPaint(h, &ps);
}

pub unsafe fn status_dirty(h: HWND) {
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    let strip = rc(0, cr.bottom - sc(STATUS_H), cr.right, cr.bottom);
    InvalidateRect(h, &strip, 0);
}

// ---------- chrome window ----------

pub unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
    let layout_now = || {
        let mut r: RECT = std::mem::zeroed();
        GetClientRect(h, &mut r);
        layout(r.right, ST.with(|c| c.try_borrow().map_or(1, |s| s.tabs.len())))
    };
    match m {
        WM_PAINT => paint_chrome(h),
        WM_ERASEBKGND => return 1,
        WM_SIZE => { place_edit(h); InvalidateRect(h, ptr::null(), 0); } // the pill and the tabs re-flow: repaint it all
        WM_TIMER if wp == 4 => { InvalidateRect(h, ptr::null(), 0); }
        WM_MOUSEMOVE => {
            let k = match hit(&layout_now(), x, y) { NONE => crumb_at(x, y).map_or(NONE, |i| CRUMB + i as i32), k => k };
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            TrackMouseEvent(&mut tme);
            if HOT.replace(k) != k { InvalidateRect(h, ptr::null(), 0); }
        }
        WM_MOUSELEAVE => {
            HOT.set(NONE);
            InvalidateRect(h, ptr::null(), 0);
        }
        WM_LBUTTONDOWN | WM_MBUTTONDOWN => {
            let l = layout_now();
            let k = hit(&l, x, y);
            if k == NONE {
                if let Some(i) = crumb_at(x, y) {
                    PRESS.set((CRUMB + i as i32, now()));
                    PostMessageW(GetParent(h), WM_UI, 21, i as isize); // a path part: go there
                } else if inside(&l.pill, x, y) {
                    // the rest of the pill: type a path (the edit box may be holding a search query)
                    let dir = ST.with(|c| c.try_borrow().map_or_else(|_| PathBuf::new(), |s| s.dir.clone()));
                    focus_address(&dir);
                }
                InvalidateRect(h, ptr::null(), 0);
                return 0;
            }
            PRESS.set((k, now()));
            InvalidateRect(h, ptr::null(), 0);
            let (act, idx) = match k {
                k if (CMD..CMD + 9).contains(&k) => (match k - CMD { 0 => 15, 1 => 10, 2 => 11, 3 => 12, 4 => 13, 5 => 14, 6 => 16, 7 => 17, _ => 23 }, 0), BACK => (4, 0), FWD => (5, 0), UP => (6, 0), RELOAD => (7, 0), SEARCH => (9, 0), VIEW => (8, 0), MORE => (23, 0), PLUS => (3, 0),
                k if k >= CLOSE => (2, (k - CLOSE) as isize),
                k => (if m == WM_MBUTTONDOWN { 2 } else { 1 }, (k - TAB) as isize), // middle click on a tab closes it
            };
            PostMessageW(GetParent(h), WM_UI, act, idx);
        }
        WM_COMMAND if (wp >> 16) == 0x0100 || (wp >> 16) == 0x0200 => {
            // edit got / lost focus: shown only while typing (the path parts otherwise), outline colour
            ShowWindow(lp as HWND, if (wp >> 16) == 0x0100 { SW_SHOW } else { SW_HIDE });
            InvalidateRect(h, ptr::null(), 0);
        }
        WM_COMMAND if (wp >> 16) == 0x0300 && SEARCH_EDIT.get() => {
            // EN_CHANGE in the search box: the painted query follows what is typed
            let edit = lp as HWND;
            let mut buf = vec![0u16; GetWindowTextLengthW(edit) as usize + 1];
            let n = GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32) as usize;
            SEARCH_TEXT.set(String::from_utf16_lossy(&buf[..n]));
        }
        WM_CTLCOLOREDIT => {
            // the address box: white text on the pill's colour
            let dc = wp as HDC;
            SetTextColor(dc, pal().text);
            SetBkColor(dc, pill());
            if BRUSH.get() == 0 { BRUSH.set(CreateSolidBrush(pill()) as isize); }
            return BRUSH.get();
        }
        WM_RBUTTONUP => {
            // right click on a pinned folder: unpin it
            if let Some(p) = nav_hit(y).and_then(nav_path).filter(|p| pins().contains(p)) {
                let menu = CreatePopupMenu();
                AppendMenuW(menu, MF_STRING, 1, w(t!("Открепить от быстрого доступа", "Unpin from Quick access", ja: "クイック アクセスからピン留めを解除", pt: "Desafixar do Acesso rápido", zh: "从快速访问取消固定")).as_ptr());
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, h, ptr::null());
                DestroyMenu(menu);
                if id == 1 { toggle_pin(&p); }
            }
        }
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    0
}


// ---------- navigation pane (left): quick access folders and the drives, like Explorer's ----------

pub const NAV_W: i32 = 240; // Win11 navigation pane
const NAV_ROW: i32 = 40;

struct NavItem { title: String, path: PathBuf, glyph: &'static str, icon: &'static str, sep: bool, indent: bool, expand: bool } // sep = divider; drives are plain rows here (capacity lives on This PC's tiles)

fn nav_h(it: &NavItem) -> i32 {
    sc(if it.sep { 13 } else { NAV_ROW })
}

fn nav_visible(it: &NavItem) -> bool { !it.indent || NAVEXPANDED.get() }

thread_local! {
    static NAV: RefCell<Vec<NavItem>> = const { RefCell::new(Vec::new()) };
    static NAVWND: Cell<isize> = const { Cell::new(0) };
    static NAVHOT: Cell<i32> = const { Cell::new(-1) };
    static NAVSCROLL: Cell<i32> = const { Cell::new(0) }; // px the pane is scrolled down (many drives, #326)
    static NAVEXPANDED: Cell<bool> = const { Cell::new(true) }; // This PC expanded to its drives
}

/// Folders the user pinned to Quick access: %APPDATA%\MICPE-Shell\rust-explorer-pins.txt, one path per line.
fn pins_file() -> PathBuf { winrust_common::data_dir().join("explorer").join("pins.txt") }

pub fn pins() -> Vec<PathBuf> {
    fs::read_to_string(pins_file()).map(|s| s.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from).collect()).unwrap_or_default()
}

/// Pins `p` (or unpins it when already pinned) and rebuilds the left pane.
pub fn toggle_pin(p: &Path) {
    let mut v = pins();
    if let Some(i) = v.iter().position(|x| x == p) { v.remove(i); } else { v.push(p.to_path_buf()); }
    {
        let f = pins_file();
        if let Some(d) = f.parent() { let _ = fs::create_dir_all(d); }
        let _ = fs::write(f, v.iter().map(|x| x.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n"));
    }
    let h = NAVWND.get() as HWND;
    if !h.is_null() { nav_init(h); nav_dirty(); }
}

/// Reads the drives again: one was plugged in or removed (#186).
pub fn nav_refresh() {
    let h = NAVWND.get() as HWND;
    if !h.is_null() { nav_init(h); nav_dirty(); }
}

pub fn nav_window() -> isize { NAVWND.get() }

/// The pane's item at height `y` and the folder it opens (for a drop onto it).
pub fn nav_at(y: i32) -> Option<(usize, PathBuf)> { nav_hit(y).and_then(|i| nav_path(i).map(|p| (i, p))) }

/// Lights the item a drag is over (-1: none).
pub fn nav_hot(i: i32) {
    if NAVHOT.replace(i) != i { nav_dirty(); }
}

/// The installed Linux distributions, from the registry: asking the \\wsl.localhost share would start them.
fn wsl_distros() -> Vec<String> {
    use windows_sys::Win32::System::Registry::*;
    const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    let (mut out, mut k) = (vec![], ptr::null_mut());
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, w(LXSS).as_ptr(), 0, KEY_READ, &mut k) != 0 { return out; }
        for i in 0.. {
            let (mut name, mut n) = ([0u16; 64], 64u32);
            if RegEnumKeyExW(k, i, name.as_mut_ptr(), &mut n, ptr::null(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) != 0 { break; }
            let key = format!(r"HKCU\{LXSS}\{}", String::from_utf16_lossy(&name[..n as usize]));
            out.extend(winrust_common::reg::get_text(&key, "DistributionName").filter(|d| !d.starts_with("docker-desktop")));
        }
        RegCloseKey(k);
    }
    out
}

pub fn nav_init(h: HWND) {
    NAVWND.set(h as isize);
    let home = PathBuf::from(env::var_os("USERPROFILE").unwrap_or_default());
    let item = |title: String, path: PathBuf, glyph: &'static str, icon: &'static str| NavItem { title, path, glyph, icon, sep: false, indent: false, expand: false };
    let sep = || NavItem { title: String::new(), path: PathBuf::new(), glyph: "", icon: "", sep: true, indent: false, expand: false };
    // Win11 order: Home, the standard folders and pins, then This PC (expandable) and the Recycle Bin
    let mut v = vec![item(t!("Главная", "Home", ja: "ホーム", pt: "Início", zh: "主页").into(), home, "\u{E80F}", "home"), sep()];
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos};
    let known = [
        (t!("Рабочий стол", "Desktop", ja: "デスクトップ", pt: "Área de Trabalho", zh: "桌面"), &FOLDERID_Desktop, "\u{E7F4}", "desktop"),
        (t!("Загрузки", "Downloads", ja: "ダウンロード", pt: "Downloads", zh: "下载"), &FOLDERID_Downloads, "\u{E896}", "downloads"),
        (t!("Документы", "Documents", ja: "ドキュメント", pt: "Documentos", zh: "文档"), &FOLDERID_Documents, "\u{E8A5}", "documents"),
        (t!("Изображения", "Pictures", ja: "ピクチャ", pt: "Imagens", zh: "图片"), &FOLDERID_Pictures, "\u{E91B}", "pictures"),
        (t!("Музыка", "Music", ja: "ミュージック", pt: "Música", zh: "音乐"), &FOLDERID_Music, "\u{E8D6}", "music"),
        (t!("Видео", "Videos", ja: "ビデオ", pt: "Vídeos", zh: "视频"), &FOLDERID_Videos, "\u{E714}", "videos"),
    ];
    for (lbl, id, g, icon) in known {
        let Some(p) = crate::sh::known_dir(id).filter(|p| p.is_dir()) else { continue };
        v.push(item(lbl.into(), p, g, icon));
    }
    if let Some(p) = env::var_os("OneDrive").map(PathBuf::from).filter(|p| p.is_dir()) {
        v.push(item("OneDrive".into(), p, "\u{E753}", "folder"));
    }
    for p in pins() {
        if p.is_dir() { v.push(item(p.file_name().map_or_else(|| p.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned()), p, "\u{E718}", "folder")); }
    }
    v.push(sep());
    let mut pc = item(t!("Этот компьютер", "This PC", ja: "PC", pt: "Este Computador", zh: "此电脑").into(), PathBuf::from(crate::THISPC), "\u{E977}", "thispc");
    pc.expand = true;
    v.push(pc);
    unsafe {
        use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
        let mask = GetLogicalDrives();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 { continue; }
            let letter = (b'A' + i as u8) as char;
            let root = format!("{letter}:\\");
            // fixed and removable disks only: asking a dead network share for its label would stall the window
            let ty = GetDriveTypeW(w(&root).as_ptr());
            if ty == 4 {
                // a mapped network drive: listed without label and size, they would stall the window while a share is down
                let mut it = item(tf!("Сетевой диск ({}:)", "Network Drive ({}:)", ja: "ネットワーク ドライブ ({}:)", pt: "Unidade de rede ({}:)", zh: "网络驱动器（{}:）", letter), PathBuf::from(root), "\u{E8CE}", "network");
                it.indent = true;
                v.push(it);
                continue;
            }
            if !matches!(ty, 2 | 3) { continue; }
            let mut label = [0u16; 64];
            let ok = GetVolumeInformationW(w(&root).as_ptr(), label.as_mut_ptr(), 64, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), 0);
            let name = if ok != 0 { wstr(label.as_ptr()) } else { String::new() };
            let base = if name.is_empty() { t!("Локальный диск", "Local Disk", ja: "ローカル ディスク", pt: "Disco local", zh: "本地磁盘") } else { &name };
            let mut it = item(format!("{base} ({letter}:)"), PathBuf::from(root), "\u{EDA2}", "drive");
            it.indent = true;
            v.push(it);
        }
    }
    v.push(item(t!("Корзина", "Recycle Bin", ja: "ごみ箱", pt: "Lixeira", zh: "回收站").into(), PathBuf::from(crate::BIN), "\u{E74D}", "recycle"));
    for d in wsl_distros() {
        v.push(item(d.clone(), PathBuf::from(format!(r"\\wsl.localhost\{d}\")), "\u{E756}", "network"));
    }
    if !crate::sh::portable_devices().is_empty() {
        v.push(item(crate::sh::PORTABLE.into(), PathBuf::from(crate::sh::PORTABLE), "\u{E8EA}", "folder")); // cell phone glyph
    }
    NAV.with_borrow_mut(|n| *n = v);
}

pub fn nav_wnd() -> HWND { NAVWND.get() as HWND }

pub fn nav_path(i: usize) -> Option<PathBuf> {
    NAV.with_borrow(|n| n.get(i).map(|x| x.path.clone()).filter(|p| !p.as_os_str().is_empty()))
}

pub fn nav_dirty() {
    let h = NAVWND.get() as HWND;
    if !h.is_null() { unsafe { InvalidateRect(h, ptr::null(), 0) }; }
}

/// Chrome on top, the pane on the left (hidden when the window is narrow), the list takes the rest.
pub unsafe fn layout_children(cw: i32, ch: i32) {
    let (chrome, list) = ST.with(|c| c.try_borrow().map_or((ptr::null_mut(), ptr::null_mut()), |s| (s.tab, s.list)));
    let nav = NAVWND.get() as HWND;
    let (top, status) = (sc(CHROME_H), sc(STATUS_H));
    let nw = if cw > sc(760) { sc(NAV_W) } else { 0 };
    let h = (ch - top - status).max(0);
    MoveWindow(chrome, 0, 0, cw, top, 1);
    MoveWindow(nav, 0, top, nw, h, 1);
    MoveWindow(list, nw, top, cw - nw, h, 1);
    fit_columns(list);
}

/// The pane's scroll offset after moving by `by` px: never past the first or the last item.
fn nav_clamp(cur: i32, by: i32, content: i32, view: i32) -> i32 {
    (cur + by).min(content - view).max(0)
}

unsafe fn nav_scroll(hwnd: HWND, by: i32) {
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut cr);
    let content = NAV.with_borrow(|n| n.iter().filter(|it| nav_visible(it)).map(nav_h).sum::<i32>()) + sc(16);
    let s = nav_clamp(NAVSCROLL.get(), by, content, cr.bottom);
    if NAVSCROLL.replace(s) != s { InvalidateRect(hwnd, ptr::null(), 0); }
}

/// Item under y (None over headings or empty space).
fn nav_hit(y: i32) -> Option<usize> {
    let mut top = sc(8) - NAVSCROLL.get();
    NAV.with_borrow(|n| {
        for (i, it) in n.iter().enumerate() {
            if !nav_visible(it) { continue; }
            let hgt = nav_h(it);
            if y >= top && y < top + hgt { return (!it.path.as_os_str().is_empty()).then_some(i); }
            top += hgt;
        }
        None
    })
}

unsafe fn paint_nav(hwnd: HWND) {
    nav_scroll(hwnd, 0); // the window grew or a drive left: back inside the list
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(hwnd, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut cr);
    BUSY.set(false);
    let (dc, bmp) = (CreateCompatibleDC(wdc), CreateCompatibleBitmap(wdc, cr.right.max(1), cr.bottom.max(1)));
    let old = SelectObject(dc, bmp);
    let bg = CreateSolidBrush(pal().bg);
    FillRect(dc, &cr, bg);
    DeleteObject(bg);
    winrust_common::style::backdrop(dc, cr, sc(100) as f32 / 100.0);
    SetBkMode(dc, TRANSPARENT as i32);
    let (f_txt, f_glyph) = (font(14, 400, ui_face()) as HFONT, font(16, 400, winrust_common::style::icon_face()) as HFONT); // Body 14
    let of = SelectObject(dc, f_txt);
    // where we are = the deepest item that contains the current folder
    let cur = ST.with(|c| c.try_borrow().ok().map(|s| s.dir.to_string_lossy().to_lowercase())).unwrap_or_default();
    let hot = NAVHOT.get();
    NAV.with_borrow(|n| {
        let here = n.iter().enumerate().filter(|(_, it)| !it.path.as_os_str().is_empty() && cur.starts_with(&it.path.to_string_lossy().to_lowercase())).max_by_key(|(_, it)| it.path.as_os_str().len()).map(|(i, _)| i);
        let mut y = sc(8) - NAVSCROLL.get();
        for (i, it) in n.iter().enumerate() {
            if !nav_visible(it) { continue; }
            if it.sep {
                fill(dc, rc(sc(18), y + sc(6), cr.right - sc(18), y + sc(7)), pal().line, 0);
                y += sc(13);
                continue;
            }
            let hgt = nav_h(it);
            let r = rc(sc(8), y + sc(2), cr.right - sc(8), y + hgt - sc(2)); // hover/selection backplate, control radius 4
            let (th, ta) = (hv(5000 + i as i32, hot == i as i32), hv(6000 + i as i32, here == Some(i)));
            let p = press_t(5000 + i as i32);
            if th.max(ta) > 0.01 || p > 0.0 { fill(dc, r, mix(mix(mix(pal().bg, pal().hover, th), pal().active, ta), pal().accent, 0.3 * p), sc(8)); }
            if ta > 0.01 { fill(dc, rc(r.left, y + sc(10), r.left + sc(3), y + hgt - sc(10)), mix(pal().active, pal().accent, ta), sc(3)); } // 3-wide selection indicator
            let line = rc(r.left, y, r.right, y + sc(NAV_ROW));
            let ix = r.left + sc(if it.indent { 30 } else { 14 });
            if it.expand {
                SelectObject(dc, f_glyph);
                text(dc, if NAVEXPANDED.get() { "\u{E70D}" } else { "\u{E76C}" }, rc(r.left + sc(2), line.top, r.left + sc(18), line.bottom), pal().dim, DT_CENTER);
            }
            let ic = (if it.indent { winrust_common::shell_icon::file(&it.path.to_string_lossy(), sc(20)) } else { winrust_common::shell_icon::known(it.icon, sc(20)) }) as HICON;
            if !ic.is_null() {
                DrawIconEx(dc, ix, (line.top + line.bottom - sc(20)) / 2, ic, sc(20), sc(20), 0, ptr::null_mut(), DI_NORMAL);
            } else {
                SelectObject(dc, f_glyph);
                text(dc, it.glyph, rc(ix - sc(4), line.top, ix + sc(26), line.bottom), mix(pal().dim, pal().accent, ta), DT_CENTER);
            }
            SelectObject(dc, f_txt);
            text(dc, &it.title, rc(ix + sc(28), line.top, r.right - sc(12), line.bottom), mix(pal().dim, pal().text, ta.max(th)), DT_LEFT);
            y += hgt;
        }
    });
    fill(dc, rc(cr.right - 1, 0, cr.right, cr.bottom), pal().line, 0); // hairline between the pane and the list
    BitBlt(wdc, 0, 0, cr.right, cr.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, of);
    for f in [f_txt, f_glyph] { DeleteObject(f); }
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    if BUSY.get() { SetTimer(hwnd, 4, 16, None); } else { KillTimer(hwnd, 4); }
    EndPaint(hwnd, &ps);
}

pub unsafe extern "system" fn nav_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
    match m {
        WM_PAINT => paint_nav(h),
        WM_ERASEBKGND => return 1,
        WM_TIMER if wp == 4 => { InvalidateRect(h, ptr::null(), 0); }
        WM_MOUSEMOVE => {
            let k = nav_hit(y).map_or(-1, |i| i as i32);
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            TrackMouseEvent(&mut tme);
            if NAVHOT.replace(k) != k { InvalidateRect(h, ptr::null(), 0); }
        }
        WM_MOUSELEAVE => { NAVHOT.set(-1); InvalidateRect(h, ptr::null(), 0); }
        // one wheel notch (120) = two rows
        WM_MOUSEWHEEL => nav_scroll(h, -i32::from((wp >> 16) as u16 as i16) * sc(NAV_ROW * 2) / 120),
        WM_RBUTTONUP => {
            if let Some(i) = nav_hit(y) { PostMessageW(GetParent(h), WM_UI, 22, i as isize); }
        }
        WM_LBUTTONDOWN => {
            if let Some(i) = nav_hit(y) {
                // the chevron of This PC folds its drives instead of navigating
                if x < sc(26) && NAV.with_borrow(|n| n.get(i).is_some_and(|it| it.expand)) {
                    NAVEXPANDED.set(!NAVEXPANDED.get());
                    InvalidateRect(h, ptr::null(), 0);
                    return 0;
                }
                PRESS.set((5000 + i as i32, now()));
                InvalidateRect(h, ptr::null(), 0);
                PostMessageW(GetParent(h), WM_UI, 20, i as isize);
            }
        }
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    0
}

#[cfg(test)]
mod layout_tests {
    #[test]
    fn search_box_is_responsive_and_rows_are_48() {
        use super::{layout, search_w};
        // scale is 1.0 in tests: wide window caps at 280, mid shrinks, narrow keeps the pill usable
        assert_eq!(search_w(1400, 164), 280);
        assert_eq!(search_w(900, 164), 280);
        assert_eq!(search_w(750, 164), 250);
        assert_eq!(search_w(600, 164), 200);
        assert!(search_w(500, 164) < 200);
        let l = layout(1200, 1);
        assert_eq!((l.pill.top, l.pill.bottom), (8, 40)); // 32-tall address/search in the 48 row
        assert_eq!((l.search.top, l.search.bottom, l.search.right - l.search.left), (8, 40, 280));
        assert_eq!(l.pill.right + 8, l.search.left);
        assert_eq!((l.cmds[0].top, l.cmds[0].bottom), (54, 90)); // 36-tall buttons in the 48 command row
        assert_eq!(super::CHROME_H, 96);
        assert_eq!(super::NAV_W, 240);
        assert_eq!(super::ROW_H, 32);
    }
}

#[cfg(test)]
mod nav_tests {
    #[test]
    fn pane_scroll_stays_inside_the_list() {
        use super::nav_clamp;
        assert_eq!(nav_clamp(0, -50, 900, 400), 0);
        assert_eq!(nav_clamp(0, 50, 900, 400), 50);
        assert_eq!(nav_clamp(480, 50, 900, 400), 500);
        assert_eq!(nav_clamp(500, 0, 300, 400), 0); // everything fits
    }
}
