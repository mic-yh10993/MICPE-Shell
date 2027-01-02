//! Win11-style context menu surface over the system IContextMenu chain.
//!
//! The menu *content* always comes from IContextMenu::QueryContextMenu
//! (shell extensions keep working, IContextMenu2/3 messages are
//! forwarded for lazy submenus and owner-draw items); only the
//! *surface* is ours: rounded corners, built-in glyph icons, hover
//! pills, separators and chevrons in the unified theme. Any failure
//! falls back to the system menu (the caller logs it), never to a
//! dead right-click.
//!
//! v0.7.8 UAF fix (field: submenu hover garble/flicker/crash): the
//! submenu's MenuState Box was a local of open_submenu; it dropped
//! when open_submenu returned while the child window's
//! GWLP_USERDATA still pointed at it, so every submenu paint/hover
//! read freed Item text. MenuState ownership now transfers into
//! the window (Box::into_raw at creation, reclaimed exactly once
//! in WM_DESTROY), for the root menu and submenus alike. Item text
//! is an owned String in the MenuState, so its lifetime covers the
//! whole menu lifetime; paint only ever reads through the live
//! window state. GPL-3.0-or-later.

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
    position: i32, // original HMENU position, before filtering and separator cleanup
    text: String,
    access: Option<char>,
    submenu: HMENU,
    disabled: bool,
    separator: bool,
    checked: bool,
    is_default: bool,
    bitmap: HBITMAP,
    bitmap_state: BitmapState,
    verb: String,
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
    hmenu: HMENU,
    // bit 1: ignore next left-button-up, bit 2: ignore next
    // right-button-up. Set when the menu opens while that button is
    // still down, so the release that opened the menu can never
    // select the item under the cursor (TrackPopupMenu semantics;
    // v0.7.6: the start menu opened on right-button-down and the
    // matching release instantly invoked a verb).
    ignore_up: u32,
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
        "open" | "explore" => chrome::G_OPEN,
        "openwith" | "openas" => chrome::G_VIEW,
        "cut" => chrome::G_CUT,
        "copy" => chrome::G_COPY,
        "paste" | "pastelink" => chrome::G_PASTE,
        "delete" => chrome::G_DELETE,
        "rename" | "edit" => chrome::G_RENAME,
        "properties" | "runas" => chrome::G_PROPS,
        "new" => chrome::G_NEW,
        "refresh" => chrome::G_REFRESH,
        "view" | "viewmode" => chrome::G_VIEW,
        "sort" | "arrange" => chrome::G_SORT,
        "groupby" | "group" => chrome::G_GROUP,
        "undo" => chrome::G_BACK,
        "link" | "createshortcut" | "shortcut" => chrome::G_LINK,
        "copypath" | "copyaspath" => chrome::G_LINK,
        "print" => chrome::G_DOC,
        "sendto" | "share" | "grantaccess" | "sharing" => chrome::G_SHARE,
        "pintohome" | "pintostart" | "pin" | "unpinfromhome" | "unpin" => chrome::G_PIN,
        "includeinlibrary" | "library" => chrome::G_FOLDER_ADD,
        "personalize" => chrome::G_PERSONALIZE,
        "display" => chrome::G_DISPLAY,
        // v0.7.15: view-mode verbs (context 查看 submenu) and the
        // modern share verb fell through to the generic document
        // glyph in the field; map the whole verb families.
        v if v.starts_with("viewlogical") || v.starts_with("view") => chrome::G_VIEW,
        v if v.contains("modernshare") || v.contains("share") => chrome::G_SHARE,
        v if v.contains("sort") => chrome::G_SORT,
        v if v.contains("group") => chrome::G_GROUP,
        v if v.contains("open") => chrome::G_OPEN,
        v if v.contains("new") => chrome::G_NEW,
        v if v.contains("folder") => chrome::G_FOLDER,
        _ => chrome::G_FILE,
    }
}

/// Verb-class glyph from the visible text, for items whose verb is
/// missing or unknown (our own desktop entries, extension items
/// without a command string). Class keywords only -- the same
/// classes `verb_glyph` maps -- never per-item special cases.
fn text_glyph(text: &str) -> i32 {
    let t = text;
    let has = |k: &str| t.contains(k);
    if has("任务管理器") { return chrome::G_TASKMGR; }
    if has("关闭") { return chrome::G_CLOSE; }
    if has("固定") { return chrome::G_PIN; }
    if has("共享") || has("授予") || has("发送到") { return chrome::G_SHARE; }
    if has("包含到库") { return chrome::G_FOLDER_ADD; }
    if has("复制文件地址") || has("复制路径") || has("快捷方式") { return chrome::G_LINK; }
    if has("个性化") { return chrome::G_PERSONALIZE; }
    if has("显示设置") || has("显示") { return chrome::G_DISPLAY; }
    if has("剪切") { return chrome::G_CUT; }
    if has("粘贴") { return chrome::G_PASTE; }
    if has("复制") { return chrome::G_COPY; }
    if has("删除") { return chrome::G_DELETE; }
    if has("重命名") { return chrome::G_RENAME; }
    if has("属性") { return chrome::G_PROPS; }
    if has("新建") { return chrome::G_NEW; }
    if has("刷新") { return chrome::G_REFRESH; }
    if has("排序") { return chrome::G_SORT; }
    if has("分组") { return chrome::G_GROUP; }
    if has("查看") { return chrome::G_VIEW; }
    // v0.7.15: 查看 submenu entries carry no verb; their text is
    // the only class signal (field: all generic document icons).
    if has("图标") || has("列表") || has("详细信息") || has("平铺") || has("内容") { return chrome::G_VIEW; }
    if has("自动排列") || has("对齐到网格") { return chrome::G_GROUP; }
    if has("打开") { return chrome::G_OPEN; }
    if has("设置") { return chrome::G_SETTINGS; }
    // v0.7.16: submenu entries carry no verb and fell through to
    // the generic document glyph (field: right-click submenus all
    // unknown icons). Class keywords for the standard submenus:
    // 新建 (folder/shortcut/document/image/archive), 排序方式 /
    // 分组依据 (name/date/size/type, ascending/descending),
    // 发送到 (desktop/documents/mail), 查看 (already above).
    if has("文件夹") { return chrome::G_FOLDER; }
    if has("文本文档") || has("文档") || has("公文包") { return chrome::G_DOC; }
    if has("图像") || has("图片") || has("位图") { return chrome::G_PICTURE; }
    if has("压缩") { return chrome::G_FOLDER; }
    if has("名称") || has("修改日期") || has("创建日期") || has("大小") ||
       has("项目类型") || has("类型") || has("递增") || has("递减") ||
       has("升序") || has("降序") { return chrome::G_SORT; }
    if has("桌面") { return chrome::G_DESKTOP; }
    if has("邮件") || has("传真") { return chrome::G_SHARE; }
    if has("音乐") || has("音频") { return chrome::G_MUSIC; }
    if has("视频") { return chrome::G_VIDEO; }
    if has("下载") { return chrome::G_DOWNLOAD; }
    if has("回收站") { return chrome::G_RECYCLE; }
    if has("此电脑") || has("计算机") { return chrome::G_THISPC; }
    if has("驱动器") || has("磁盘") { return chrome::G_DRIVE; }
    if has("选择") || has("浏览") { return chrome::G_VIEW; }
    if has("全部") || has("更多") { return chrome::G_MORE; }
    if t.contains("(:)") || (t.contains("(") && t.contains(":)")) { return chrome::G_THISPC; }
    chrome::G_FILE
}

// ---------------------------------------------------------------------------
// v0.7.6: menu bitmap pixel validation. In a PE image the shell icon
// chain hands menu items blank, white-square or generic-placeholder
// bitmaps; drawing them verbatim is what produced the broken verb
// icons in the 2026-12-18 field photos. A system bitmap is used
// only when it carries real, non-generic artwork; everything else
// falls back to the built-in Fluent verb glyph. The system route
// stays the default whenever it is usable.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum BitmapState {
    /// No usable system bitmap: draw the Fluent verb glyph.
    Fallback,
    /// 32bpp bitmap with a real alpha channel: AlphaBlend it.
    SystemAlpha,
    /// Opaque bitmap: TransparentBlt with this key colour.
    SystemOpaque(u32),
}

fn menu_force_fallback() -> bool {
    static FORCE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FORCE.get_or_init(|| std::env::var_os("MICPE_ICON_FORCE_FALLBACK").is_some_and(|v| v != "0"))
}

/// 32bpp top-down pixels of a bitmap; None when it cannot be read.
fn bitmap_pixels(bmp: HBITMAP) -> Option<(i32, i32, Vec<u32>)> {
    unsafe {
        let mut bi: BITMAP = std::mem::zeroed();
        if GetObjectW(bmp, std::mem::size_of::<BITMAP>() as i32, &mut bi as *mut _ as *mut _) == 0 {
            return None;
        }
        let (w, h) = (bi.bmWidth, bi.bmHeight);
        if w <= 0 || h <= 0 || w > 128 || h > 128 {
            return None;
        }
        let dc = GetDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut px = vec![0u32; (w * h) as usize];
        let got = GetDIBits(dc, bmp, 0, h as u32, px.as_mut_ptr() as *mut _, &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(null_mut(), dc);
        if got == 0 {
            return None;
        }
        Some((w, h, px))
    }
}

fn channel_diff(a: u32, b: u32) -> i32 {
    let d = |x: u32, y: u32| ((x as i32) - (y as i32)).abs();
    d((a >> 16) & 0xFF, (b >> 16) & 0xFF).max(d((a >> 8) & 0xFF, (b >> 8) & 0xFF)).max(d(a & 0xFF, b & 0xFF))
}

/// 8x8 average-luminance hash over the visible artwork (transparent
/// pixels read as the menu background, matching what is on screen).
fn artwork_hash(w: i32, h: i32, px: &[u32], bg: u32) -> u64 {
    let lum = |c: u32| -> i32 {
        let a = (c >> 24) & 0xFF;
        let (r, g, b) = if a >= 16 { ((c >> 16) & 0xFF, (c >> 8) & 0xFF, c & 0xFF) } else { ((bg >> 16) & 0xFF, (bg >> 8) & 0xFF, bg & 0xFF) };
        (r as i32 * 3 + g as i32 * 6 + b as i32) / 10
    };
    let mut cells = [0i32; 64];
    for cy in 0..8 {
        for cx in 0..8 {
            let (x0, x1) = (cx * w / 8, ((cx + 1) * w / 8).max(cx * w / 8 + 1));
            let (y0, y1) = (cy * h / 8, ((cy + 1) * h / 8).max(cy * h / 8 + 1));
            let mut sum = 0i32;
            let mut n = 0i32;
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    sum += lum(px[(y * w + x) as usize]);
                    n += 1;
                }
            }
            cells[(cy * 8 + cx) as usize] = if n > 0 { sum / n } else { 0 };
        }
    }
    let avg: i32 = cells.iter().sum::<i32>() / 64;
    let mut hash = 0u64;
    for (i, c) in cells.iter().enumerate() {
        if *c > avg {
            hash |= 1 << i;
        }
    }
    hash
}

/// COLORREF (0x00BBGGRR) as a 32bpp DIB pixel value
/// (A<<24 | R<<16 | G<<8 | B), the format `bitmap_pixels` and
/// `artwork_hash` work in. Comparing a DIB pixel against a raw
/// COLORREF swaps its red and blue channels.
fn colorref_to_dib(c: u32) -> u32 {
    0xFF00_0000 | ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

/// Luminance (0..=255) of a DIB-format pixel.
fn dib_lum(c: u32) -> i32 {
    let (r, g, b) = (((c >> 16) & 0xFF) as i32, ((c >> 8) & 0xFF) as i32, (c & 0xFF) as i32);
    (r * 299 + g * 587 + b * 114) / 1000
}

/// True when the menu background (COLORREF) is a dark surface.
/// Same 150 threshold the tray contrast check uses for its bar.
fn bg_is_dark(bg: u32) -> bool {
    dib_lum(colorref_to_dib(bg)) <= 150
}

/// v0.7.13 shade-direction check: artwork whose body is achromatic
/// near-black vanishes on a dark menu, and near-white artwork
/// vanishes on a light one — the contrast count alone passes both
/// (black on dark still "differs" from the background value), so
/// they drew as invisible system icons instead of reaching the
/// Fluent glyph. Same achromatic-share idea as the tray contrast
/// recolor (low-saturation pixels, near-black / near-white
/// shares), tightened for a verdict that discards the whole
/// bitmap: the achromatic pixels must also dominate the visible
/// artwork, so a colourful icon with a dark outline keeps its
/// system artwork. The near share is 60% rather than the tray's
/// 80% because 16px menu bitmaps carry a larger anti-aliased
/// fringe in the achromatic count.
fn wrong_shade(px: &[u32], alpha_any: bool, key: u32, dark_bg: bool) -> bool {
    let (mut visible, mut achromatic, mut near_black, mut near_white) = (0usize, 0usize, 0usize, 0usize);
    for c in px {
        // Body pixels only: solid alpha, or (opaque bitmaps)
        // clearly not the key colour. Anti-aliased fringe pixels
        // must not decide the verdict either way.
        let body = if alpha_any { (c >> 24) >= 200 } else { channel_diff(*c, key) > 28 };
        if !body {
            continue;
        }
        visible += 1;
        let (r, g, b) = (((c >> 16) & 0xFF) as i32, ((c >> 8) & 0xFF) as i32, (c & 0xFF) as i32);
        let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
        if mx - mn <= 24 {
            achromatic += 1;
            if mx <= 24 {
                near_black += 1;
            }
            if mn >= 232 {
                near_white += 1;
            }
        }
    }
    if visible == 0 {
        return true; // nothing solid to show: Fluent glyph instead
    }
    let near = if dark_bg { near_black } else { near_white };
    achromatic * 100 >= visible * 60 && near * 100 >= achromatic * 60
}

/// Hashes of the system's generic document / generic app icons; a
/// menu bitmap matching either is the placeholder the shell
/// substitutes when it has no real icon (PE: missing icon
/// resources), not artwork worth showing. v0.7.13: read directly
/// from shell32's resources (index 0 = generic document, 2 =
/// generic app, the same direct read `shell_icon` uses for its
/// generic signatures) instead of probing SHGetFileInfo, which
/// can block on the shell icon services in a slim PE. The hash
/// depends on the background the artwork is composited over, so
/// light and dark menus cache separate hashes over canonical
/// shade backgrounds — a theme switch must not reuse the other
/// shade's verdicts.
fn generic_hashes(dark_bg: bool) -> (Option<u64>, Option<u64>) {
    static HASHES: std::sync::OnceLock<[(Option<u64>, Option<u64>); 2]> = std::sync::OnceLock::new();
    let all = HASHES.get_or_init(|| {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        let shell32 = format!(r"{root}\System32\shell32.dll");
        let probe = |index: i32, bg: u32| -> Option<u64> {
            // Process-cached by shell_icon: never destroy it.
            let icon = unsafe { winrust_common::shell_icon::direct_resource(&shell32, index, 32) };
            if icon == 0 {
                return None;
            }
            unsafe {
                let dc = CreateCompatibleDC(null_mut());
                if dc.is_null() {
                    return None;
                }
                let mut bmi: BITMAPINFO = std::mem::zeroed();
                bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                bmi.bmiHeader.biWidth = 32;
                bmi.bmiHeader.biHeight = -32;
                bmi.bmiHeader.biPlanes = 1;
                bmi.bmiHeader.biBitCount = 32;
                bmi.bmiHeader.biCompression = BI_RGB;
                let mut bits: *mut std::ffi::c_void = null_mut();
                let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                if bmp.is_null() || bits.is_null() {
                    if !bmp.is_null() {
                        DeleteObject(bmp);
                    }
                    DeleteDC(dc);
                    return None;
                }
                let ob = SelectObject(dc, bmp);
                let px = std::slice::from_raw_parts_mut(bits as *mut u32, 32 * 32);
                px.fill(bg);
                DrawIconEx(dc, 0, 0, icon as HICON, 32, 32, 0, null_mut(), DI_NORMAL);
                let hash = artwork_hash(32, 32, px, bg);
                SelectObject(dc, ob);
                DeleteObject(bmp);
                DeleteDC(dc);
                Some(hash)
            }
        };
        // [light, dark] over the canonical menu shades the
        // candidate hash in validate_bitmap also uses.
        [(probe(0, 0xFFF9_F9F9), probe(2, 0xFFF9_F9F9)), (probe(0, 0xFF20_2020), probe(2, 0xFF20_2020))]
    });
    all[dark_bg as usize]
}

fn validate_bitmap(bmp: HBITMAP, bg: u32) -> BitmapState {
    if menu_force_fallback() {
        return BitmapState::Fallback;
    }
    // NULL, HBMMENU_CALLBACK (-1) and the small-integer HBMMENU_*
    // system bitmaps are not artwork we can validate.
    if bmp.is_null() || (bmp as usize) < 0x10000 {
        return BitmapState::Fallback;
    }
    let Some((w, h, px)) = bitmap_pixels(bmp) else {
        return BitmapState::Fallback;
    };
    let total = (w * h) as usize;
    let alpha_any = px.iter().any(|c| (c >> 24) >= 16);
    let need = (total / 25).max(8);
    let dark_bg = bg_is_dark(bg);
    // Canonical shade background, matching generic_hashes, so the
    // candidate and generic hashes composite over the same value
    // whichever exact theme colour the menu uses.
    let shade_bg = if dark_bg { 0xFF20_2020 } else { 0xFFF9_F9F9 };
    let count_contrast = |reference: u32, need_alpha: bool| -> (usize, usize) {
        let mut contrast = 0usize;
        let mut seen: Vec<u32> = Vec::new();
        for c in &px {
            if need_alpha && (c >> 24) < 16 {
                continue;
            }
            if channel_diff(*c, reference) > 28 {
                contrast += 1;
                let key = c & 0x00F8F8F8;
                if seen.len() < 8 && !seen.contains(&key) {
                    seen.push(key);
                }
            }
        }
        (contrast, seen.len())
    };
    let (state, hash) = if alpha_any {
        let (contrast, distinct) = count_contrast(colorref_to_dib(bg), true);
        if contrast < need || distinct < 3 {
            return BitmapState::Fallback;
        }
        // Near-black body on a dark menu (or near-white on light)
        // is invisible artwork: Fluent glyph instead (v0.7.13).
        if wrong_shade(&px, true, 0, dark_bg) {
            return BitmapState::Fallback;
        }
        (BitmapState::SystemAlpha, artwork_hash(w, h, &px, shade_bg))
    } else {
        // No alpha channel: the corner pixel is the background the
        // artwork was drawn on; require real content against it.
        let key = px[0] & 0x00FF_FFFF;
        let (contrast, distinct) = count_contrast(key, false);
        if contrast < need || distinct < 3 {
            return BitmapState::Fallback;
        }
        // The key colour must share the menu's shade: artwork
        // drawn on white keyed over a dark menu leaves a light
        // anti-aliased halo (and vice versa), so it falls back
        // to the Fluent glyph (v0.7.13).
        if (dib_lum(key) > 150) == dark_bg {
            return BitmapState::Fallback;
        }
        if wrong_shade(&px, false, key, dark_bg) {
            return BitmapState::Fallback;
        }
        (BitmapState::SystemOpaque(key), artwork_hash(w, h, &px, key))
    };
    let (doc, app) = generic_hashes(dark_bg);
    for g in [doc, app].into_iter().flatten() {
        if (hash ^ g).count_ones() <= 5 {
            return BitmapState::Fallback;
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dib(r: u32, g: u32, b: u32, a: u32) -> u32 {
        (a << 24) | (r << 16) | (g << 8) | b
    }

    #[test]
    fn hover_replaces_pending_open_even_without_an_existing_child() {
        assert_eq!(submenu_timer(2, true, false), (2, 280));
        // Moving to a leaf, disabled submenu or separator cancels that open.
        assert_eq!(submenu_timer(3, false, false), (-1, 0));
        assert_eq!(submenu_timer(-1, false, false), (-1, 0));
        assert_eq!(submenu_timer(3, false, true), (-2, 350));
    }

    #[test]
    fn first_up_starts_at_last_selectable_row() {
        let selectable = |i| i == 1 || i == 3;
        assert_eq!(next_hover(4, -1, -1, selectable), 3);
        assert_eq!(next_hover(4, -1, 1, selectable), 1);
        assert_eq!(next_hover(4, 3, 1, selectable), 1);
        assert_eq!(next_hover(4, 1, -1, selectable), 3);
        assert_eq!(next_hover(0, -1, -1, selectable), -1);
        assert_eq!(next_hover(4, -1, -1, |_| false), -1);
    }

    #[test]
    fn powershell_item_filtered() {
        // 503: PE has no PowerShell; verb or text match drops it.
        assert!(is_powershell_item("Powershell", "在此处打开 Powershell 窗口(&S)"));
        assert!(is_powershell_item("", "Open PowerShell window here"));
        assert!(is_powershell_item("powershell", ""));
        assert!(!is_powershell_item("open", "打开(&O)"));
        assert!(!is_powershell_item("", "在此处打开命令窗口"));
    }

    #[test]
    fn shade_direction_verdicts() {
        // Solid black glyph on transparency: invisible on dark,
        // fine on light; solid white is the mirror image.
        let black = vec![dib(0, 0, 0, 255); 64];
        assert!(wrong_shade(&black, true, 0, true));
        assert!(!wrong_shade(&black, true, 0, false));
        let white = vec![dib(255, 255, 255, 255); 64];
        assert!(wrong_shade(&white, true, 0, false));
        assert!(!wrong_shade(&white, true, 0, true));
        // Colourful artwork with a dark outline keeps its system
        // bitmap on a dark menu (achromatic pixels do not
        // dominate the visible artwork).
        let mut folder = vec![dib(255, 200, 40, 255); 48];
        folder.extend(vec![dib(10, 10, 10, 255); 16]);
        assert!(!wrong_shade(&folder, true, 0, true));
        // Mid-grey reads on both shades.
        let grey = vec![dib(128, 128, 128, 255); 64];
        assert!(!wrong_shade(&grey, true, 0, true));
        assert!(!wrong_shade(&grey, true, 0, false));
        // Opaque artwork: key-coloured pixels are not body.
        let mut opaque = vec![dib(255, 255, 255, 0); 32];
        opaque.extend(vec![dib(0, 0, 0, 0); 32]);
        assert!(wrong_shade(&opaque, false, 0x00FF_FFFF, true));
        assert!(!wrong_shade(&opaque, false, 0x00FF_FFFF, false));
    }

    #[test]
    fn premultiply_for_alphablend() {
        assert_eq!(premultiply(dib(200, 100, 50, 255)), dib(200, 100, 50, 255));
        assert_eq!(premultiply(dib(200, 100, 50, 0)), 0);
        let half = premultiply(dib(200, 100, 50, 128));
        assert_eq!((half >> 24) & 0xFF, 128);
        assert!(((half >> 16) & 0xFF) <= 101 && ((half >> 16) & 0xFF) >= 99);
    }

    #[test]
    fn bg_shade_and_colorref_conversion() {
        assert!(bg_is_dark(winrust_common::style::rgb(32, 32, 32)));
        assert!(!bg_is_dark(winrust_common::style::rgb(249, 249, 249)));
        // COLORREF red becomes the DIB pixel with red in <<16.
        assert_eq!(colorref_to_dib(0x0000_00FF), 0xFFFF_0000);
        assert_eq!(colorref_to_dib(0x00FF_0000), 0xFF00_00FF);
    }
}

/// Premultiply one straight-alpha DIB pixel for AlphaBlend
/// (AC_SRC_ALPHA expects premultiplied). Pure, unit-tested.
fn premultiply(c: u32) -> u32 {
    let a = (c >> 24) & 0xFF;
    if a == 0xFF {
        return c;
    }
    let m = |v: u32| v * a / 255;
    (a << 24) | (m((c >> 16) & 0xFF) << 16) | (m((c >> 8) & 0xFF) << 8) | m(c & 0xFF)
}

/// Copy a validated system menu bitmap into our own 32bpp DIB
/// section (premultiplied for SystemAlpha). Field root cause
/// (2027-01-01, right-click icons basically all blank in PE):
/// paint AlphaBlended the borrowed hbmpItem directly; when that
/// handle is a DDB or straight-alpha bitmap, GetDIBits in
/// validate_bitmap still reads real pixels (verdict: system)
/// but AlphaBlend renders it transparent. Owning the pixels we
/// validated makes paint show exactly what validation saw.
/// Design reference only (async/owned icon surfaces); code is
/// ours. Returns null on failure: caller falls back to glyph.
fn owned_dib_copy(bmp: HBITMAP, state: BitmapState) -> HBITMAP {
    let Some((w, h, px)) = bitmap_pixels(bmp) else {
        return null_mut();
    };
    unsafe {
        let dc = GetDC(null_mut());
        if dc.is_null() {
            return null_mut();
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut std::ffi::c_void = null_mut();
        let dib = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        ReleaseDC(null_mut(), dc);
        if dib.is_null() || bits.is_null() {
            if !dib.is_null() {
                DeleteObject(dib);
            }
            return null_mut();
        }
        let dst = std::slice::from_raw_parts_mut(bits as *mut u32, px.len());
        for (d, s) in dst.iter_mut().zip(px.iter()) {
            *d = match state {
                BitmapState::SystemAlpha => premultiply(*s),
                _ => *s | 0xFF00_0000,
            };
        }
        dib
    }
}

/// Delete owned DIB copies held by a state's items (exactly the
/// handles owned_dib_copy returned; borrowed handles never enter
/// Item.bitmap anymore).
fn free_item_bitmaps(s: &mut MenuState) {
    for it in s.items.iter_mut() {
        if !it.bitmap.is_null() {
            unsafe { DeleteObject(it.bitmap) };
            it.bitmap = null_mut();
        }
    }
}

fn icon_source_name(it: &Item) -> &'static str {
    if it.owner_draw {
        "owner"
    } else {
        match it.bitmap_state {
            BitmapState::SystemAlpha | BitmapState::SystemOpaque(_) => "system",
            BitmapState::Fallback => "fluent",
        }
    }
}

fn log_menu_icons(items: &[Item], surface: &str) {
    let (mut system, mut fluent, mut owner) = (0, 0, 0);
    for it in items {
        if it.separator {
            continue;
        }
        match icon_source_name(it) {
            "system" => system += 1,
            "owner" => owner += 1,
            _ => fluent += 1,
        }
    }
    log(&format!("menu-icons surface={surface} items={} system={system} fluent={fluent} owner={owner} forced={}", items.len(), menu_force_fallback()));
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

/// 503 field report: PE has no PowerShell, so the system
/// "在此处打开 Powershell 窗口" verb must not appear on any
/// context-menu surface. Matched by canonical verb or display
/// text containing "powershell" (case-insensitive), mirroring
/// the core desktop-menu removal in desktop.cpp.
fn is_powershell_item(verb: &str, text: &str) -> bool {
    verb.to_ascii_lowercase().contains("powershell") || text.to_ascii_lowercase().contains("powershell")
}

fn enumerate(hmenu: HMENU, pcm: &IContextMenu, bg: u32) -> Vec<Item> {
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
            // Owner-draw items (and lazily populated submenu items)
            // can report an empty MIIM_STRING text; GetMenuStringW
            // is the second source. The text is copied into an
            // owned String either way — paint never reads the
            // HMENU's buffer (v0.7.8 UAF audit).
            let raw = if raw.is_empty() && mii.fType & MFT_SEPARATOR == 0 {
                let mut sbuf = [0u16; 256];
                let n = GetMenuStringW(hmenu, i as u32, sbuf.as_mut_ptr(), sbuf.len() as i32, MF_BYPOSITION);
                if n > 0 {
                    String::from_utf16_lossy(&sbuf[..n as usize])
                } else {
                    raw
                }
            } else {
                raw
            };
            let (text, access) = strip_access(&raw);
            let separator = mii.fType & MFT_SEPARATOR != 0;
            let owner_draw = mii.fType & MFT_OWNERDRAW != 0;
            let id = mii.wID;
            let mut glyph = chrome::G_FILE;
            let mut verb = String::new();
            if !separator && id >= ID_FIRST && id <= ID_LAST {
                let mut vbuf = [0u8; 64];
                let hr = pcm.GetCommandString((id - ID_FIRST) as usize, windows::Win32::UI::Shell::GCS_VERBA, None, windows::core::PSTR(vbuf.as_mut_ptr()), 64);
                if hr.is_ok() {
                    let vlen = vbuf.iter().position(|&c| c == 0).unwrap_or(0);
                    verb = String::from_utf8_lossy(&vbuf[..vlen]).into_owned();
                    glyph = verb_glyph(&verb);
                }
            }
            if glyph == chrome::G_FILE {
                glyph = text_glyph(&text);
            }
            let mut bitmap_state = if separator || owner_draw { BitmapState::Fallback } else { validate_bitmap(mii.hbmpItem, bg) };
            // Own the validated pixels (see owned_dib_copy); the
            // borrowed hbmpItem is never painted or deleted.
            let bitmap = if bitmap_state == BitmapState::Fallback {
                null_mut()
            } else {
                let dib = owned_dib_copy(mii.hbmpItem, bitmap_state);
                if dib.is_null() {
                    bitmap_state = BitmapState::Fallback;
                }
                dib
            };
            items.push(Item {
                id,
                position: i,
                text,
                access,
                submenu: mii.hSubMenu,
                disabled: mii.fState & (MFS_DISABLED | MFS_GRAYED) != 0,
                separator,
                checked: mii.fState & MFS_CHECKED != 0,
                is_default: mii.fState & MFS_DEFAULT != 0,
                bitmap,
                bitmap_state,
                verb,
                owner_draw,
                item_data: mii.dwItemData,
                glyph,
                height: if separator { 9 } else { 32 },
            });
        }
    }
    // Clean invalid residue (field: legacy empty entries): drop
    // empty-text non-separator items (owner-draw kept: extensions
    // paint their own text) and collapse leading/trailing/double
    // separators. Fallback paths untouched.
    let mut cleaned: Vec<Item> = Vec::with_capacity(items.len());
    for it in items {
        if !it.separator && is_powershell_item(&it.verb, &it.text) {
            log(&format!("menu dropped powershell item id={} text='{}' verb={}", it.id, it.text, it.verb));
            if !it.bitmap.is_null() {
                unsafe { DeleteObject(it.bitmap) };
            }
            continue;
        }
        if !it.separator && !it.owner_draw && it.text.trim().is_empty() {
            if !it.bitmap.is_null() {
                unsafe { DeleteObject(it.bitmap) };
            }
            continue;
        }
        if it.separator && (cleaned.is_empty() || cleaned.last().is_some_and(|p: &Item| p.separator)) {
            continue;
        }
        cleaned.push(it);
    }
    while cleaned.last().is_some_and(|p| p.separator) {
        cleaned.pop();
    }
    cleaned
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

fn menu_bg(s: &MenuState) -> u32 {
    if winrust_common::style::style().light() { winrust_common::style::rgb(249, 249, 249) } else { s.theme.bg }
}

/// Buttons currently held down: their release belongs to whatever
/// opened this menu and must not select an item.
fn opening_ignore_up() -> u32 {
    unsafe {
        let mut bits = 0u32;
        if GetAsyncKeyState(VK_LBUTTON as i32) < 0 {
            bits |= 1;
        }
        if GetAsyncKeyState(VK_RBUTTON as i32) < 0 {
            bits |= 2;
        }
        bits
    }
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
                // DRAWITEMSTRUCT for a menu carries the HMENU in
                // hwndItem (not the window); extensions read it as
                // a menu handle. Clip to the item rect and pre-set
                // font/colours so a misbehaving extension cannot
                // paint fragments outside its item (v0.7.6: the
                // field photos showed owner-draw text fragments
                // floating beside the menu).
                let saved = SaveDC(mem);
                IntersectClipRect(mem, r.left, r.top, r.right, r.bottom);
                let of0 = SelectObject(mem, s.font);
                SetTextColor(mem, fg);
                SetBkColor(mem, bg);
                let mut dis: DRAWITEMSTRUCT = std::mem::zeroed();
                dis.CtlType = ODT_MENU;
                dis.itemID = it.id;
                dis.itemAction = ODA_DRAWENTIRE;
                dis.itemState = if i as i32 == s.hover { ODS_SELECTED } else { 0 };
                dis.hwndItem = s.hmenu as HWND;
                dis.hDC = mem;
                dis.rcItem = r;
                dis.itemData = it.item_data;
                let drawn = handle_menu_msg(s, WM_DRAWITEM, 0, &mut dis as *mut _ as LPARAM);
                RestoreDC(mem, saved);
                if !drawn {
                    // fallback: Fluent verb glyph + text
                    chrome::draw_glyph(mem, it.glyph, icon_rc, fg);
                    let of = SelectObject(mem, s.font);
                    SetTextColor(mem, fg);
                    let mut tr = r;
                    tr.left = sc(s.scale, 38);
                    let txt = wide(&it.text);
                    DrawTextW(mem, txt.as_ptr(), -1, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX);
                    SelectObject(mem, of);
                }
                continue;
            }
            if matches!(it.bitmap_state, BitmapState::SystemAlpha | BitmapState::SystemOpaque(_)) && !it.bitmap.is_null() && (it.bitmap as usize) >= 0x10000 {
                // Handle-validity guard (v0.7.8): the bitmap is
                // borrowed from the HMENU; a callback/system bitmap
                // value must never reach the blit calls.
                let mdc = CreateCompatibleDC(mem);
                let obm = SelectObject(mdc, it.bitmap);
                let mut bi: BITMAP = std::mem::zeroed();
                GetObjectW(it.bitmap, std::mem::size_of::<BITMAP>() as i32, &mut bi as *mut _ as *mut _);
                let (bw, bh) = (bi.bmWidth.max(1), bi.bmHeight.max(1));
                match it.bitmap_state {
                    BitmapState::SystemOpaque(key) => {
                        TransparentBlt(mem, icon_rc.left, icon_rc.top, icon_rc.right - icon_rc.left, icon_rc.bottom - icon_rc.top, mdc, 0, 0, bw, bh, key);
                    }
                    _ => {
                        let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                        AlphaBlend(mem, icon_rc.left, icon_rc.top, icon_rc.right - icon_rc.left, icon_rc.bottom - icon_rc.top, mdc, 0, 0, bw, bh, bf);
                    }
                }
                SelectObject(mdc, obm);
                DeleteDC(mdc);
            } else if it.checked {
                chrome::draw_glyph(mem, chrome::G_CHECK, icon_rc, t.accent_glyph);
            } else {
                chrome::draw_glyph(mem, it.glyph, icon_rc, fg);
            }
            let of = SelectObject(mem, if it.is_default { s.font_bold } else { s.font });
            SetTextColor(mem, fg);
            let mut tr = r;
            tr.left = sc(s.scale, 38);
            tr.right -= sc(s.scale, 28);
            let txt = wide(&it.text);
            DrawTextW(mem, txt.as_ptr(), -1, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX);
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

/// Destroys the open submenu (if any) and repaints the parent
/// area it covered, so no submenu residue survives on the parent
/// or the desktop in the no-DWM PE compositor.
fn close_child(hwnd: HWND, s: &mut MenuState) {
    unsafe {
        if s.child.is_null() {
            return;
        }
        let child = s.child;
        s.child = null_mut();
        let mut cr: RECT = std::mem::zeroed();
        GetWindowRect(child, &mut cr);
        destroy_menu(child);
        // repaint the parent strip the submenu overlapped
        let mut pr: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut pr);
        let mut overlap = RECT {
            left: (cr.left - pr.left).max(0),
            top: (cr.top - pr.top).max(0),
            right: (cr.right - pr.left).min(pr.right - pr.left),
            bottom: (cr.bottom - pr.top).min(pr.bottom - pr.top),
        };
        if overlap.right > overlap.left && overlap.bottom > overlap.top {
            InvalidateRect(hwnd, &mut overlap, 0);
        } else {
            InvalidateRect(hwnd, null_mut(), 0);
        }
        UpdateWindow(hwnd);
    }
}

fn open_submenu(hwnd: HWND, s: &mut MenuState, idx: i32) {
    unsafe {
        if idx < 0 || idx as usize >= s.items.len() {
            log(&format!("submenu open refused idx={idx} items={}", s.items.len()));
            return;
        }
        let it = s.items[idx as usize].clone();
        if it.submenu.is_null() || it.disabled {
            return;
        }
        // Clicking or pressing Right before the hover delay must not
        // initialise the same extension twice or replace a focused child.
        cancel_submenu_timer(hwnd, s);
        if !s.child.is_null() {
            let child = state_of(s.child);
            if !child.is_null() && (*child).hmenu == it.submenu {
                return;
            }
        }
        close_child(hwnd, s);
        // WM_INITMENUPOPUP's low word is the position in the native parent,
        // not our display index after filtering empty/PowerShell entries.
        let _ = handle_menu_msg(s, WM_INITMENUPOPUP, it.submenu as WPARAM, it.position as LPARAM);
        let pcm = s.pcm.clone();
        let Some(pcm) = pcm else { return };
        let mut child_state = Box::new(MenuState {
            items: enumerate(it.submenu, &pcm, menu_bg(s)),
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
            hmenu: it.submenu,
            ignore_up: opening_ignore_up(),
        });
        // CI evidence: every submenu item's owned text, so a hover
        // screenshot can be checked against readable text (v0.7.8).
        log(&format!("submenu open parent-item={idx} items={}", child_state.items.len()));
        for (i, cit) in child_state.items.iter().enumerate() {
            log(&format!("submenu item idx={i} id={} text='{}' submenu={} disabled={} verb={} icon={}", cit.id, cit.text, !cit.submenu.is_null(), cit.disabled, cit.verb, icon_source_name(cit)));
        }
        log_menu_icons(&child_state.items, "rust-sub");
        if child_state.items.is_empty() {
            return;
        }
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
        // Ownership of child_state transfers into the window here
        // (v0.7.8 UAF fix): the Box must outlive this function.
        let child = create_menu_window(child_state, x, y);
        if !child.is_null() {
            s.child = child;
            ShowWindow(child, SW_SHOWNOACTIVATE);
            InvalidateRect(child, null_mut(), 1);
            // paint the first frame synchronously: a submenu must
            // never sit blank-white waiting for the next paint
            // cycle (v0.7.6 field photos: blank submenu area).
            UpdateWindow(child);
        }
    }
}

/// Destroy a menu window and its open submenu chain. The
/// MenuState Box is reclaimed in WM_DESTROY (exactly once: the
/// USERDATA slot is cleared there first).
fn destroy_menu(hwnd: HWND) {
    unsafe {
        if hwnd.is_null() || IsWindow(hwnd) == 0 {
            return;
        }
        let sp = state_of(hwnd);
        if !sp.is_null() {
            let child = (*sp).child;
            if !child.is_null() {
                (*sp).child = null_mut();
                destroy_menu(child);
            }
        }
        DestroyWindow(hwnd);
    }
}

/// Create a menu window owning `state`: the Box is leaked into
/// GWLP_USERDATA and reclaimed in WM_DESTROY. On creation failure
/// the Box is dropped here and null is returned.
fn create_menu_window(state: Box<MenuState>, x: i32, y: i32) -> HWND {
    unsafe {
        let inst = GetModuleHandleW(null_mut());
        let class = wide(MENU_CLASS);
        let (w, h, scale, owner) = (state.width, state.height, state.scale, state.owner);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            wide("").as_ptr(),
            WS_POPUP,
            x, y, w, h,
            owner, null_mut(), inst, null_mut(),
        );
        if hwnd.is_null() {
            let mut state = state;
            free_item_bitmaps(&mut state);
            drop(state);
            return null_mut();
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        let radius = winrust_common::style::mic_theme().radius.max(4);
        let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, sc(scale, radius * 2), sc(scale, radius * 2));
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

fn next_hover(n: i32, hover: i32, delta: i32, selectable: impl Fn(i32) -> bool) -> i32 {
    // No selection yet: Up starts at the very last row, not the penultimate.
    let mut i = if hover < 0 && delta < 0 { n } else { hover };
    for _ in 0..n {
        i = (i + delta).rem_euclid(n);
        if selectable(i) {
            return i;
        }
    }
    -1
}

fn move_hover(s: &mut MenuState, delta: i32) {
    s.hover = next_hover(s.items.len() as i32, s.hover, delta, |i| {
        let it = &s.items[i as usize];
        !it.separator && !it.disabled
    });
}

fn cancel_submenu_timer(hwnd: HWND, s: &mut MenuState) {
    if s.submenu_timer_item != -1 {
        unsafe { KillTimer(hwnd, 1) };
        s.submenu_timer_item = -1;
    }
}

// (action, delay_ms): nonnegative = open row, -2 = close, -1 = idle.
fn submenu_timer(idx: i32, can_open: bool, has_child: bool) -> (i32, u32) {
    if can_open { (idx, 280) } else if has_child { (-2, 350) } else { (-1, 0) }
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
                // A panic in paint (or in an extension's draw
                // callback) must degrade to closing the menu with a
                // crash-log trail, never unwind through the window
                // procedure (v0.7.8 guard).
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| paint(hwnd, s)));
                if r.is_err() {
                    crate::crash_log("context menu paint panicked; closing menu");
                    close_chain(s, 0);
                }
                0
            }
            WM_ERASEBKGND => 1,
            WM_MOUSEMOVE => {
                let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                let idx = hit_item(s, pt);
                if idx != s.hover {
                    // Bounds guard (v0.7.8): hover repaint reads
                    // items[idx]; hit_item already bounds it, but
                    // the hover path never trusts an index blindly.
                    if idx >= s.items.len() as i32 {
                        crate::crash_log(&format!("menu hover index out of range idx={idx} items={}", s.items.len()));
                        s.hover = -1;
                        InvalidateRect(hwnd, null_mut(), 0);
                        return 0;
                    }
                    s.hover = idx;
                    // CI hook: the hovered item's owned text, so a
                    // hover screenshot can be matched to readable
                    // text item by item.
                    if idx >= 0 {
                        let it = &s.items[idx as usize];
                        log(&format!("menu-hover surface={} idx={idx} text='{}' submenu={}", if hwnd == s.root { "root" } else { "sub" }, it.text, !it.submenu.is_null()));
                    }
                    InvalidateRect(hwnd, null_mut(), 0);
                    cancel_submenu_timer(hwnd, s);
                    let can_open = idx >= 0 && !s.items[idx as usize].disabled && !s.items[idx as usize].submenu.is_null();
                    let (action, delay) = submenu_timer(idx, can_open, !s.child.is_null());
                    if delay != 0 && SetTimer(hwnd, 1, delay, None) != 0 {
                        s.submenu_timer_item = action;
                    }
                }
                0
            }
            WM_TIMER if wp == 1 => {
                let idx = s.submenu_timer_item;
                cancel_submenu_timer(hwnd, s);
                // The pointer may have crossed a neighbouring row on its
                // way to the child. Never replace/close it under the pointer.
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt) != 0 && WindowFromPoint(pt) != hwnd {
                    if s.child.is_null() && idx >= 0 && idx == s.hover {
                        // Re-entering this same row must arm a fresh timer.
                        s.hover = -1;
                        InvalidateRect(hwnd, null_mut(), 0);
                    }
                    return 0;
                }
                if idx >= 0 && idx == s.hover {
                    open_submenu(hwnd, s, idx);
                } else if idx == -2 {
                    close_child(hwnd, s);
                }
                0
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                let bit = if msg == WM_LBUTTONUP { 1 } else { 2 };
                if s.ignore_up & bit != 0 {
                    s.ignore_up &= !bit;
                    return 0;
                }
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
                cancel_submenu_timer(hwnd, s);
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
                                    InvalidateRect(parent, null_mut(), 0);
                                    UpdateWindow(parent);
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
                        if idx >= 0 && (idx as usize) < s.items.len() && !s.items[idx as usize].disabled && !s.items[idx as usize].submenu.is_null() {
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
                                    InvalidateRect(parent, null_mut(), 0);
                                    UpdateWindow(parent);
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
                // Do not truncate a Chinese character to a spurious ASCII
                // access key (e.g. U+6253 would otherwise invoke 'S').
                let ch = char::from_u32(wp as u32).unwrap_or(char::REPLACEMENT_CHARACTER).to_ascii_lowercase();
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
            WM_DESTROY => {
                // Reclaim the MenuState Box exactly once (v0.7.8
                // ownership): clear the slot first so no re-entrant
                // message can see the freed state, destroy any
                // child chain, then drop. `s` is not touched after
                // the drop.
                let child = s.child;
                s.child = null_mut();
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                HOOK_ROOT.with(|r| {
                    let mut root = r.borrow_mut();
                    if *root == sp {
                        *root = null_mut();
                    }
                });
                if !child.is_null() {
                    destroy_menu(child);
                }
                free_item_bitmaps(s);
                drop(Box::from_raw(sp));
                0
            }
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
                // No CS_DROPSHADOW: without DWM the system-drawn
                // shadow can leave residue when submenus come and
                // go; the painted border carries the separation.
                style: 0,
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
            items: enumerate(hmenu, pcm, if winrust_common::style::style().light() { winrust_common::style::rgb(249, 249, 249) } else { s.theme.bg }),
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
            hmenu,
            ignore_up: opening_ignore_up(),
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
        let item_count = root_state.items.len();
        // Ownership transfers into the window (v0.7.8): from here
        // the root state is reached through state_of(hwnd), and
        // WM_DESTROY reclaims it.
        let hwnd = create_menu_window(root_state, x, y);
        if hwnd.is_null() {
            log("context menu: window creation failed");
            return 0;
        }
        let root_ptr = state_of(hwnd);
        if root_ptr.is_null() {
            log("context menu: root state missing after creation");
            DestroyWindow(hwnd);
            return 0;
        }
        (*root_ptr).root = hwnd;
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        if state_of(hwnd) != root_ptr {
            return 0;
        }
        log_menu_icons(&(*root_ptr).items, "rust");
        HOOK_ROOT.with(|r| *r.borrow_mut() = root_ptr);
        let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(menu_mouse_hook), GetModuleHandleW(null_mut()), 0);
        InvalidateRect(hwnd, null_mut(), 1);
        UpdateWindow(hwnd);
        log(&format!("context menu shown items={item_count} at {x},{y}"));
        if state_of(hwnd) == root_ptr {
            for it in (*root_ptr).items.iter() {
                log(&format!("menu item id={} text='{}' access={:?} submenu={} disabled={} verb={} icon={}", it.id, it.text, it.access, !it.submenu.is_null(), it.disabled, it.verb, icon_source_name(it)));
            }
        }
        // Dispatching a close for the owner also destroys its popups and
        // frees their state. Revalidate before dereferencing the root.
        let mut msg: MSG = std::mem::zeroed();
        while state_of(hwnd) == root_ptr && !(*root_ptr).done {
            let r = GetMessageW(&mut msg, null_mut(), 0, 0);
            if r <= 0 {
                if r == 0 {
                    PostQuitMessage(msg.wParam as i32);
                }
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let result = if state_of(hwnd) == root_ptr { (*root_ptr).result } else { 0 };
        if !hook.is_null() {
            UnhookWindowsHookEx(hook);
        }
        HOOK_ROOT.with(|r| *r.borrow_mut() = null_mut());
        if state_of(hwnd) == root_ptr {
            destroy_menu(hwnd);
        }
        log(&format!("context menu result={result}"));
        result
    }
}
