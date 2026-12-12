// rust-explorer [path]  — file manager window (Explorer replacement).
// Virtual list (LVS_OWNERDATA, only visible rows are asked for text/icon), system icons, tabs,
// IFileOperation (recycle bin / undo / elevation prompts), real shell context menu with submenus, OLE drag and drop.
// Keys: Enter open, Backspace up, F2 rename, Del recycle, Ctrl+C/X/V copy/cut/paste, Ctrl+N new folder,
// Ctrl+T/W/Tab tabs, Ctrl+M thumbnails, Ctrl+L/F4 address bar, Ctrl+F or "? terms" in the bar = instant search through the rs service, right click / Menu key = shell context menu.
// Look: topbar's palette, painted tabs / toolbar / address pill and status line (src/ui.rs), dark title bar and list.
// Clipboard is the system one (Ctrl+C/X/V interoperate with Explorer). Also: Alt+Left/Right back/forward, Alt+Up up,
// Alt+Enter properties, F5 refresh, Ctrl+H hidden files, click a column header to sort, right click on empty space = folder menu,
// middle click on a folder = open it in a new tab.
// shortcuts: std::fs listing (not FindFirstFileEx large fetch), icons are extension-based (exe/lnk/ico/url/scr
// per file) and synchronous (thumbnails: one background thread, 96px, no disk cache), internal copy/cut clipboard, silent rename errors,
// search blocks the UI while it waits for the service (no async), the service pipe is admin-only so run as admin,
// drops always land in the current folder (not on a folder row), tabs remember only the folder (no selection/scroll).
// upgrade: each of those one at a time; then register as the folder-open handler.
// rust-explorer --desktop  - the desktop for rs-shell: borderless bottom-most color-keyed window with the Desktop folders
//   (user + public) as big icons over the wallpaper it paints itself (without explorer nothing else does): reads the BMP
//   that rs-shell converts into %LOCALAPPDATA%\rs-shell\wallpaper.bmp, "fill" style, scaled once at start.
//   shortcuts: wallpaper is loaded once (changing it needs a restart), icon labels are always white, no background menu /
//   drag-to-position / auto-arrange, items from the public desktop can't be renamed.
use std::{cell::RefCell, env, fs, os::windows::fs::MetadataExt, path::{Path, PathBuf}, ptr, sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed}};
use winrust_common::{t, tf};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::{GetStockObject, InvalidateRect, ScreenToClient}, System::{LibraryLoader::GetModuleHandleW, Registry::HKEY}, UI::{Controls::*, Input::KeyboardAndMouse::{GetCapture, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL}, Shell::*, WindowsAndMessaging::*}};

mod archive; // archives/ISO via external 7-Zip and ImDisk (no home-grown engine)
mod dialogs; // self-drawn Properties / Open-with / Format dialogs
mod jobs; // our own copier (background, progress in the status line)
mod shellwin; // registers the window as a shell window: "Show in folder" from other apps selects the file
mod menu; // the folder's own menu, painted in our colours
mod preview; // the picture next to the pointer over pictures and videos
mod power; // the desktop's Alt+F4: shut down, restart, sleep
mod ui; // the look: palette, painted tabs / toolbar / address pill / status line, dark theme
mod recycle; // rust-explorer --bin: the Recycle Bin window (restore, delete, empty) without Explorer

// per-thread, not a process global: hosted, the desktop thread and file-window threads share one process
thread_local! { static DESKTOP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
thread_local! { static OPEN_ISO: RefCell<Option<PathBuf>> = const { RefCell::new(None) }; }
fn desk() -> bool { DESKTOP.with(|d| d.get()) }
const CLR_NONE: isize = 0xFFFF_FFFF; // list background / text background: let the parent's wallpaper show through
thread_local! { static WALL: std::cell::Cell<(isize, i32, i32)> = const { std::cell::Cell::new((0, 0, 0)) }; } // (HBITMAP, w, h)
/// The virtual screen (every monitor): x, y, width, height. The desktop window covers it so each monitor gets its wallpaper.
fn virt() -> (i32, i32, i32, i32) {
    unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)) }
}
/// The desktop's icon list covers every monitor (#125); the icons then keep to the monitors' areas (desk::Grid).
fn place_desk_list(list: HWND) {
    let (.., vw, vh) = virt();
    unsafe { MoveWindow(list, 0, 0, vw, vh, 1) };
    desk::relayout(list); // the bar's strips or a monitor changed
}
/// Renders the wallpaper for the current monitor layout (at start and when monitors change), freeing the old one.
fn reload_wall() {
    let (vx, vy, cw, ch) = virt();
    let old = WALL.replace((wall::load(vx, vy, cw, ch), cw, ch)).0;
    if old != 0 { unsafe { windows_sys::Win32::Graphics::Gdi::DeleteObject(old as _) }; }
}
thread_local! {
    static WALL_STAMP: std::cell::RefCell<Option<(Option<PathBuf>, Option<std::time::SystemTime>)>> = const { std::cell::RefCell::new(None) };
}
/// Repaints the desktop when the wallpaper was changed (#188). Without explorer a change is not always announced, so the
/// desktop's 2 s timer asks too. The first call only remembers what is there.
fn follow_wallpaper(h: HWND) {
    let now = winrust_common::wallpaper::stamp();
    if WALL_STAMP.replace(Some(now.clone())).is_some_and(|old| old != now) {
        winrust_common::wallpaper::bmp(true);
        reload_wall();
        unsafe { InvalidateRect(h, ptr::null(), 1) };
        let list = ST.with_borrow(|st| st.list);
        unsafe { InvalidateRect(list, ptr::null(), 1) };
    }
}
/// Where the file manager window was when it last closed: %APPDATA%\rust-explorer\window.txt, `max|normal left top right bottom`
/// (the restored rectangle, so un-maximizing goes back to the size it had).
fn place_file() -> PathBuf {
    winrust_common::data_dir().join("explorer").join("window.txt")
}
fn parse_place(s: &str) -> Option<(bool, RECT)> {
    let mut it = s.split_whitespace();
    let max = match it.next()? { "max" => true, "normal" => false, _ => return None };
    let n: Vec<i32> = it.map(str::parse).collect::<Result<_, _>>().ok()?;
    let [left, top, right, bottom] = n[..] else { return None };
    (right - left >= 200 && bottom - top >= 150).then_some((max, RECT { left, top, right, bottom })) // junk or a collapsed window: default size
}
fn save_place(h: HWND) {
    let mut wp: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
    wp.length = size_of::<WINDOWPLACEMENT>() as u32;
    if unsafe { GetWindowPlacement(h, &mut wp) } == 0 { return; }
    let r = wp.rcNormalPosition;
    let f = place_file();
    let _ = fs::create_dir_all(f.parent().unwrap_or(&f));
    let _ = fs::write(f, format!("{} {} {} {} {}", if wp.showCmd == SW_SHOWMAXIMIZED as u32 { "max" } else { "normal" }, r.left, r.top, r.right, r.bottom));
    let _ = fs::write(sort_file(), format!("{} {}", SORT_COL.load(Relaxed), SORT_ASC.load(Relaxed) as u8));
}
/// The file manager's sort order: %APPDATA%\rust-explorer\sort.txt, `column ascending` (columns of sort_rows, 1 = ascending).
fn sort_file() -> PathBuf { winrust_common::data_dir().join("explorer").join("sort.txt") }
fn parse_sort(s: &str) -> Option<(usize, bool)> {
    let (c, a) = s.trim().split_once(' ')?;
    let c: usize = c.parse().ok()?;
    (c <= 3).then_some((c, a == "1"))
}
/// The saved place, if it is still on a monitor (one may have been unplugged since).
fn saved_place() -> Option<(bool, RECT)> {
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
    let (max, r) = parse_place(&fs::read_to_string(place_file()).ok()?)?;
    (!unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONULL) }.is_null()).then_some((max, r))
}
/// The bar's actual edge wins over a stale work area left by its previous position.
fn bar_strips(side: winrust_common::style::Side, theme: winrust_common::style::Style, autohide: bool, b: RECT, sh: i32) -> (i32, i32) {
    use winrust_common::style::{Side, Style};
    if autohide || (theme == Style::Dock && side == Side::Bottom) { return (0, 0); }
    if side == Side::Top || (side == Side::Bottom && theme == Style::Tiling) {
        (b.bottom.max(0), 0)
    } else if side == Side::Bottom {
        (0, (sh - b.top).max(0))
    } else {
        (0, 0)
    }
}

/// What the bar reserves at the top and bottom of the screen.
fn work_strips() -> (i32, i32) {
    let mut r: RECT = unsafe { std::mem::zeroed() };
    if unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut _ as *mut _, 0) } == 0 { return (0, 0); }
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let fallback = (r.top.max(0), (sh - r.bottom).max(0));
    let bar = unsafe { FindWindowW(w("topbar").as_ptr(), ptr::null()) };
    if bar.is_null() { return fallback; }
    use winrust_common::style;
    let mut b: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetWindowRect(bar, &mut b) } == 0 { return fallback; }
    bar_strips(style::side(), style::style(), style::autohide(), b, sh)
}
/// What a side bar covers on the left and right (#295).
fn desk_sides() -> (i32, i32) {
    use winrust_common::style::{self, Side};
    let bar = unsafe { FindWindowW(w("topbar").as_ptr(), ptr::null()) };
    let mut b: RECT = unsafe { std::mem::zeroed() };
    if bar.is_null() || style::autohide() || unsafe { GetWindowRect(bar, &mut b) } == 0 { return (0, 0); }
    match style::side() {
        Side::Left => (b.right.max(0), 0),
        Side::Right => (0, (unsafe { GetSystemMetrics(SM_CXSCREEN) } - b.left).max(0)),
        _ => (0, 0),
    }
}
/// Margins of the desktop's icon list, from the bar's real size: its reserved strip (any height, top or bottom).
/// The dock style reserves nothing but floats over the bottom edge, so it gets a fixed gap while topbar runs.
fn desk_top() -> i32 { work_strips().0 + ui::sc(8) }
fn desk_bottom() -> i32 {
    let (top, reserved) = work_strips();
    if reserved > 0 { return reserved + ui::sc(4); }
    if top > 0 { return 0; } // a top bar leaves the bottom edge available for desktop icons
    let bar_up = unsafe { !FindWindowW(w("topbar").as_ptr(), ptr::null()).is_null() };
    if bar_up && winrust_common::style::style() == winrust_common::style::Style::Dock { ui::sc(52) } else { ui::sc(8) }
}
const THUMB: i32 = 96;
const WM_THUMB: u32 = WM_APP + 2; // worker -> UI: wp = Box<(era, row, HBITMAP)>
static GEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0); // bumped on every new listing; stale thumbnails are dropped
static TX: std::sync::OnceLock<std::sync::mpsc::Sender<(u32, usize, PathBuf)>> = std::sync::OnceLock::new();
const WM_GO: u32 = WM_APP + 1; // address bar: Enter (wp 13) / Esc (wp 27)
static EDIT_OLD: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static LABEL_OLD: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0); // the rename box (only one exists at a time)

/// The Recycle Bin's shell address: the name of its row on the desktop.
const BIN: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";
fn is_bin(p: &std::path::Path) -> bool { p.file_name().is_some_and(|n| n == BIN) }
fn bin_name() -> &'static str { t!("Корзина", "Recycle Bin", ja: "ごみ箱", pt: "Lixeira", zh: "回收站") }
/// The bin's items as last listed: rows carry the $R data path as their name, the item behind it lives here.
static BIN_CACHE: std::sync::Mutex<Vec<recycle::Item>> = std::sync::Mutex::new(vec![]);
fn bin_item_of(name: &str) -> Option<recycle::Item> {
    BIN_CACHE.lock().unwrap().iter().find(|it| it.data.to_string_lossy() == name).cloned()
}
/// Rows of the Recycle Bin view: every drive's deleted items, sorted like the other views.
fn bin_rows() -> Vec<Row> {
    let mut items = recycle::list();
    let (col, asc) = (SORT_COL.load(Relaxed), SORT_ASC.load(Relaxed));
    items.sort_by(|a, b| {
        let o = match col {
            1 => a.deleted.cmp(&b.deleted),
            2 => a.orig.parent().cmp(&b.orig.parent()),
            3 => a.size.cmp(&b.size),
            4 => a.orig.extension().cmp(&b.orig.extension()),
            _ => a.orig.file_name().map(|n| n.to_string_lossy().to_lowercase()).cmp(&b.orig.file_name().map(|n| n.to_string_lossy().to_lowercase())),
        };
        if asc { o } else { o.reverse() }
    });
    let rows = items.iter().map(|it| Row { name: it.data.to_string_lossy().into_owned(), dir: it.dir, size: it.size, time: it.deleted, icon: -1, thumb: -2, hdr: false }).collect();
    *BIN_CACHE.lock().unwrap() = items;
    rows
}
fn bin_confirm(h: HWND, text: &str) -> bool {
    unsafe { MessageBoxW(h, w(text).as_ptr(), w(bin_name()).as_ptr(), MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND) == IDYES }
}
/// Permanently deletes the bin items at `paths` (their $R data paths), after asking like Windows does.
fn bin_purge(h: HWND, paths: &[PathBuf]) {
    if paths.is_empty() { return; }
    if !bin_confirm(h, t!("Удалить окончательно? Восстановить будет нельзя.", "Delete permanently? This cannot be undone.", ja: "完全に削除しますか? 元に戻せません。", pt: "Excluir permanentemente? Não poderá ser desfeito.", zh: "确定要永久删除吗？此操作无法撤销。")) { return; }
    for p in paths {
        if let Some(it) = bin_item_of(&p.to_string_lossy()) {
            let _ = recycle::purge(&it);
        }
    }
    reload(h);
}
fn bin_props(h: HWND, data: &PathBuf) {
    let Some(it) = bin_item_of(&data.to_string_lossy()) else { return };
    let name = it.orig.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let text = format!("{}\n{}: {}\n{}: {}\n{}: {}", name,
        t!("Исходное расположение", "Original location", ja: "元の場所", pt: "Local original", zh: "原始位置"), it.orig.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        t!("Дата удаления", "Date deleted", ja: "削除日時", pt: "Data da exclusão", zh: "删除日期"), date_text(it.deleted),
        t!("Размер", "Size", ja: "サイズ", pt: "Tamanho", zh: "大小"), size_text(it.size));
    unsafe { MessageBoxW(h, w(&text).as_ptr(), w(&name).as_ptr(), MB_OK | MB_SETFOREGROUND) };
}
/// The bin view's menu for its items: restore, delete for good, properties — the same window and menu style as folders.
unsafe fn bin_item_menu(h: HWND, paths: &[PathBuf]) {
    let m = CreatePopupMenu();
    menu::item(m, 1, "\u{E7A7}", t!("Восстановить", "Restore", ja: "元に戻す", pt: "Restaurar", zh: "还原"), false);
    menu::item(m, 2, "\u{E74D}", t!("Удалить", "Delete", ja: "削除", pt: "Excluir", zh: "删除"), false);
    menu::sep(m);
    menu::item(m, 3, "\u{E946}", t!("Свойства", "Properties", ja: "プロパティ", pt: "Propriedades", zh: "属性"), false);
    match menu::track(h, m) {
        1 => {
            for p in paths {
                if let Some(it) = bin_item_of(&p.to_string_lossy()) {
                    let _ = recycle::restore(&it);
                }
            }
            reload(h);
        }
        2 => bin_purge(h, paths),
        3 => if let Some(p) = paths.first() { bin_props(h, p) },
        _ => {}
    }
}
/// The bin view's background menu: empty the bin, view, refresh.
unsafe fn bin_bg_menu(h: HWND) {
    let m = CreatePopupMenu();
    menu::item(m, 1, "\u{E74D}", t!("Очистить корзину", "Empty Recycle Bin", ja: "ごみ箱を空にする", pt: "Esvaziar a Lixeira", zh: "清空回收站"), false);
    menu::sep(m);
    let viewm = CreatePopupMenu();
    for (id, mode, lbl, hint) in [(50usize, 1usize, t!("Крупные значки", "Large icons", ja: "大きいアイコン", pt: "Ícones grandes", zh: "大图标"), "Ctrl+Shift+2"), (51, 2, t!("Средние значки", "Medium icons", ja: "中アイコン", pt: "Ícones médios", zh: "中图标"), "Ctrl+Shift+3"), (52, 3, t!("Мелкие значки", "Small icons", ja: "小さいアイコン", pt: "Ícones pequenos", zh: "小图标"), "Ctrl+Shift+4"), (53, 4, t!("Список", "List", ja: "一覧", pt: "Lista", zh: "列表"), "Ctrl+Shift+5"), (54, 0, t!("Таблица", "Details", ja: "詳細", pt: "Detalhes", zh: "详细信息"), "Ctrl+Shift+6"), (55, 5, t!("Плитка", "Tiles", ja: "並べて表示", pt: "Blocos", zh: "平铺"), "Ctrl+Shift+7")] {
        menu::item_hint(viewm, id, "\u{E8A9}", lbl, hint, VIEW_MODE.load(Relaxed) == mode);
    }
    menu::submenu(m, "\u{E8FD}", t!("Вид", "View", ja: "表示", pt: "Exibir", zh: "查看"), viewm);
    menu::item(m, 4, "\u{E72C}", t!("Обновить", "Refresh", ja: "最新の情報に更新", pt: "Atualizar", zh: "刷新"), false);
    let id = menu::track(h, m);
    match id {
        1 => {
            if bin_confirm(h, t!("Очистить корзину? Все элементы будут удалены окончательно.", "Empty the Recycle Bin? Everything in it is deleted for good.", ja: "ごみ箱を空にしますか? すべて完全に削除されます。", pt: "Esvaziar a Lixeira? Tudo será excluído permanentemente.", zh: "确定要清空回收站吗？所有项目都将被永久删除。")) {
                recycle::empty_all();
                reload(h);
            }
        }
        50..=55 => set_view_mode([1, 2, 3, 4, 0, 5][id as usize - 50]),
        4 => reload(h),
        _ => {}
    }
}
/// This PC's shell address: the name of its row on the desktop and the dir of its own view.
const THISPC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
fn is_thispc(p: &std::path::Path) -> bool { p.as_os_str().to_string_lossy().eq_ignore_ascii_case(THISPC) }
fn thispc_name() -> &'static str { t!("Этот компьютер", "This PC", ja: "PC", pt: "Este Computador", zh: "此电脑") }
fn is_drive_root(name: &str) -> bool { let b = name.as_bytes(); b.len() == 3 && b[1] == b':' && b[2] == b'\\' }
/// The Type-column text of a drive root in This PC, like Explorer's ("Local Disk", "CD Drive", ...).
fn drive_kind_text(root: &str) -> String {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    match unsafe { GetDriveTypeW(w(root).as_ptr()) } {
        2 => t!("Съёмный диск", "Removable Disk", ja: "リムーバブル ディスク", pt: "Disco Removível", zh: "可移动磁盘").into(),
        4 => t!("Сетевой диск", "Network Drive", ja: "ネットワーク ドライブ", pt: "Unidade de Rede", zh: "网络驱动器").into(),
        5 => t!("CD-дисковод", "CD Drive", ja: "CD ドライブ", pt: "Unidade de CD", zh: "CD 驱动器").into(),
        _ => t!("Локальный диск", "Local Disk", ja: "ローカル ディスク", pt: "Disco Local", zh: "本地磁盘").into(),
    }
}
/// "Local Disk (X:)" with the volume label when the drive has one. Pure: never borrows ST.
fn drive_name(root: &str) -> String {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    let letter = root.chars().next().unwrap_or('?');
    let mut label = [0u16; 64];
    let ok = unsafe { GetVolumeInformationW(w(root).as_ptr(), label.as_mut_ptr(), 64, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), 0) };
    let vol = if ok != 0 { wstr(label.as_ptr()) } else { String::new() };
    if vol.is_empty() { format!("{} ({letter}:)", t!("Локальный диск", "Local Disk", ja: "ローカル ディスク", pt: "Disco Local", zh: "本地磁盘")) } else { format!("{vol} ({letter}:)") }
}
/// The standard folders of This PC (only those that exist), absolute path -> shown name. Cached: GETDISPINFO asks per row.
fn std_folders() -> &'static Vec<(String, &'static str)> {
    static V: std::sync::OnceLock<Vec<(String, &'static str)>> = std::sync::OnceLock::new();
    V.get_or_init(|| {
        use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos};
        let known: [(&windows::core::GUID, &'static str); 6] = [
            (&FOLDERID_Desktop, t!("Рабочий стол", "Desktop", ja: "デスクトップ", pt: "Área de Trabalho", zh: "桌面")),
            (&FOLDERID_Downloads, t!("Загрузки", "Downloads", ja: "ダウンロード", pt: "Downloads", zh: "下载")),
            (&FOLDERID_Documents, t!("Документы", "Documents", ja: "ドキュメント", pt: "Documentos", zh: "文档")),
            (&FOLDERID_Pictures, t!("Изображения", "Pictures", ja: "ピクチャ", pt: "Imagens", zh: "图片")),
            (&FOLDERID_Music, t!("Музыка", "Music", ja: "ミュージック", pt: "Música", zh: "音乐")),
            (&FOLDERID_Videos, t!("Видео", "Videos", ja: "ビデオ", pt: "Vídeos", zh: "视频")),
        ];
        known.iter().filter_map(|(id, lbl)| sh::known_dir(id).filter(|p| p.is_dir()).map(|p| (p.to_string_lossy().into_owned(), *lbl))).collect()
    })
}
/// Rows of This PC: the standard folders, then every drive (volume label and total size; network drives are
/// listed without asking their size, which can hang on a dead share).
fn thispc_rows() -> Vec<Row> {
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
    // Explorer's grouping: a "Folders" heading, the standard folders, then "Devices and drives".
    // A drive row keeps its total in `size` and its free bytes in `time` (drives have no date to show).
    let folders: Vec<Row> = std_folders().iter().map(|(p, _)| Row { name: p.clone(), dir: true, size: 0, time: 0, icon: -1, thumb: -2, hdr: false }).collect();
    let mut drives: Vec<Row> = vec![];
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u32 {
        if mask & (1 << i) == 0 { continue; }
        let root = format!("{}:\\", (b'A' + i as u8) as char);
        let kind = unsafe { GetDriveTypeW(w(&root).as_ptr()) };
        let (size, free) = if kind == 4 { (0, 0) } else { let (mut free, mut total) = (0u64, 0u64); if unsafe { GetDiskFreeSpaceExW(w(&root).as_ptr(), &mut free, &mut total, ptr::null_mut()) } != 0 { (total, free) } else { (0, 0) } };
        drives.push(Row { name: root, dir: true, size, time: free, icon: -1, thumb: -2, hdr: false });
    }
    // No heading rows: This PC uses the list's native groups (see set_thispc_groups), so the
    // "Folders" section and the "Devices and drives" section stack vertically instead of the
    // heading items flowing through the tile grid and mixing folders with drives.
    let mut rows: Vec<Row> = vec![];
    rows.extend(folders);
    rows.extend(drives);
    rows
}

/// Native list groups for This PC: group 1 = standard folders, group 2 = drives. Group headers span
/// the full width and each section's tiles flow under its own header (Win11's This PC layout).
fn set_thispc_groups(list: HWND, dir: &Path, rows: &[Row]) {
    const LVM_ENABLEGROUPVIEW: u32 = 0x109D;
    const LVM_INSERTGROUP: u32 = 0x1091;
    const LVM_REMOVEALLGROUPS: u32 = 0x10A0;
    #[repr(C)]
    struct LvGroup {
        cb_size: u32,
        mask: u32,
        psz_header: *mut u16,
        cch_header: i32,
        psz_footer: *mut u16,
        cch_footer: i32,
        i_group_id: i32,
        state_mask: u32,
        state: u32,
        u_align: u32,
        psz_subtitle: *mut u16,
        cch_subtitle: i32,
        psz_task: *mut u16,
        cch_task: i32,
        psz_description_top: *mut u16,
        cch_description_top: i32,
        psz_description_bottom: *mut u16,
        cch_description_bottom: i32,
        i_title_image: i32,
        i_extended_image: i32,
        i_first_item: i32,
        c_items: u32,
        psz_subset_title: *mut u16,
        cch_subset_title: i32,
    }
    unsafe {
        put(list, LVM_REMOVEALLGROUPS, 0, 0);
        if !is_thispc(dir) {
            put(list, LVM_ENABLEGROUPVIEW, 0, 0);
            return;
        }
        put(list, LVM_ENABLEGROUPVIEW, 1, 0);
        let has_folders = rows.iter().any(|r| !is_drive_root(&r.name));
        let has_drives = rows.iter().any(|r| is_drive_root(&r.name));
        let mut idx = 0usize;
        for (id, present, title) in [
            (1i32, has_folders, t!("Папки", "Folders", ja: "フォルダー", pt: "Pastas", zh: "文件夹")),
            (2i32, has_drives, t!("Устройства и диски", "Devices and drives", ja: "デバイスとドライブ", pt: "Dispositivos e unidades", zh: "设备和驱动器")),
        ] {
            if !present { continue; }
            let mut hdr = w(title);
            let mut g: LvGroup = std::mem::zeroed();
            g.cb_size = size_of::<LvGroup>() as u32;
            g.mask = 0x1 | 0x10; // LVGF_HEADER | LVGF_GROUPID
            g.psz_header = hdr.as_mut_ptr();
            g.i_group_id = id;
            put(list, LVM_INSERTGROUP, idx, &g as *const _ as isize);
            idx += 1;
        }
    }
}

/// "35.6 GB free of 69.1 GB" for a drive row (total, free); empty when the size is unknown.
fn drive_capacity_text(total: u64, free: u64) -> String {
    if total == 0 { return String::new(); }
    tf!("{} свободно из {}", "{} free of {}", ja: "{} 空き / {}", pt: "{} livres de {}", zh: "{} 可用，共 {}", size_text(free), size_text(total))
}
/// Whether the bin holds anything: 0 not known yet, 1 empty, 2 full. Asked off the UI thread (a big bin is slow to count).
static BIN_FULL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static BIN_ASKING: AtomicBool = AtomicBool::new(false);
thread_local! { static BIN_SHOWN: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }
/// The desktop's 2 s timer: the bin icon turns empty / full when its contents change, whoever emptied or filled it.
fn follow_bin(list: HWND) {
    if !BIN_ASKING.swap(true, Relaxed) {
        std::thread::spawn(|| {
            use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
            let mut q = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, i64Size: 0, i64NumItems: 0 };
            if unsafe { SHQueryRecycleBinW(ptr::null(), &mut q) } >= 0 { BIN_FULL.store(if q.i64NumItems > 0 { 2 } else { 1 }, Relaxed); }
            BIN_ASKING.store(false, Relaxed);
        });
    }
    let now = BIN_FULL.load(Relaxed);
    if now == 0 || BIN_SHOWN.replace(now) == now { return; }
    let i = ST.with_borrow_mut(|st| st.rows.iter_mut().position(|r| r.name == BIN).inspect(|&i| st.rows[i].icon = -1));
    if let Some(i) = i { put(list, LVM_REDRAWITEMS, i, i as isize); }
}
struct Row { name: String, dir: bool, size: u64, time: u64, icon: i32, thumb: i32, hdr: bool } // time: FILETIME ticks; thumb: -2 not asked, -1 asked, >=0 image-list index

/// Back / forward trail of visited folders (one for the whole window, not per tab).
#[derive(Default)]
struct Hist { v: Vec<PathBuf>, pos: usize }
impl Hist {
    fn visit(&mut self, p: PathBuf) {
        if self.v.get(self.pos) == Some(&p) { return; }
        self.v.truncate(self.pos + usize::from(!self.v.is_empty())); // a new visit drops the forward trail
        self.v.push(p);
        self.pos = self.v.len() - 1;
    }
    fn back(&mut self) -> Option<PathBuf> { if self.pos > 0 { self.pos -= 1; Some(self.v[self.pos].clone()) } else { None } }
    fn forward(&mut self) -> Option<PathBuf> { if self.pos + 1 < self.v.len() { self.pos += 1; Some(self.v[self.pos].clone()) } else { None } }
}

struct State { list: HWND, tab: HWND, edit: HWND, dir: PathBuf, rows: Vec<Row>, thumbs: bool, himl: isize, tabs: Vec<PathBuf>, active: usize, hist: Hist }
thread_local! {
    static ST: RefCell<State> = RefCell::new(State { list: 0 as _, tab: 0 as _, edit: 0 as _, dir: PathBuf::new(), rows: vec![], thumbs: false, himl: 0, tabs: vec![], active: 0, hist: Hist { v: vec![], pos: 0 } });
}
static SORT_COL: AtomicUsize = AtomicUsize::new(0); // 0 name, 1 size, 2 modified
static SORT_ASC: AtomicBool = AtomicBool::new(true);
static SHOW_HIDDEN: AtomicBool = AtomicBool::new(false); // Ctrl+H
static NAV: AtomicBool = AtomicBool::new(false); // loading from the back / forward trail: do not record it again
const WM_NAV: u32 = WM_APP + 3; // wp: 1 back, 2 forward, 3 properties, 4 up (sent from the message loop for Alt+key)
const WM_DESKCHANGED: u32 = WM_APP + 9; // something appeared or vanished on the desktop
/// The desktop follows its folders without F5 (#286).
fn watch_desktop(hw: isize) {
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    for dir in sh::desktop_dirs() {
        std::thread::spawn(move || unsafe {
            let c = FindFirstChangeNotificationW(w(&dir.to_string_lossy()).as_ptr(), 0, FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME);
            if c == INVALID_HANDLE_VALUE { return; }
            while WaitForSingleObject(c, INFINITE) == 0 {
                PostMessageW(hw as HWND, WM_DESKCHANGED, 0, 0);
                if FindNextChangeNotification(c) == 0 { break; }
            }
        });
    }
}
const WM_DIRSIZE: u32 = WM_APP + 7; // folder-size worker -> UI: wp = Box<(era, folder name, bytes)> (#147)
const WM_SELECT: u32 = WM_APP + 8; // wp = Box<String>: the row to select once the window is up (started with /select)
const WM_TAB: u32 = WM_APP + 10; // wp = Box<String>: "folder\0file to select" from another rust-explorer that gave way to this window
const TAB_MAGIC: usize = 0x5258_5441; // WM_COPYDATA's dwData for it
const WM_JOB: u32 = WM_APP + 5; // jobs.rs worker finished: wp = Box<Option<String>> (the error, if any)

fn row(name: String, m: Option<&fs::Metadata>) -> Row {
    Row { name, dir: m.is_some_and(|m| m.is_dir()), size: m.map_or(0, |m| m.len()), time: m.map_or(0, |m| m.last_write_time()), icon: -1, thumb: -2, hdr: false }
}

/// Folders first (unless "Folders first" is off in the folder's menu, #162); inside each group by the column (0 name, 1 size, 2 modified), ties by name.
fn sort_rows(rows: &mut [Row], col: usize, asc: bool) {
    let key = |r: &Row| r.name.rsplit('\\').next().unwrap_or("").to_lowercase();
    let mixed = !desk() && mixed_marker().exists();
    rows.sort_by(|a, b| {
        let o = match col { 1 => a.time.cmp(&b.time), 2 => type_text(&a.name, a.dir).cmp(&type_text(&b.name, b.dir)), 3 => a.size.cmp(&b.size), _ => key(a).cmp(&key(b)) };
        let dirs = if mixed { std::cmp::Ordering::Equal } else { (!a.dir).cmp(&!b.dir) };
        dirs.then(if asc { o } else { o.reverse() }).then_with(|| key(a).cmp(&key(b)))
    });
    // grouped by date: the groups are contiguous (the stable sort keeps the order above inside each one)
    if group_on() { bucket_refresh(); rows.sort_by_cached_key(|r| bucket(r.time)); }
}

// ---------- grouping by date ("Group by date" in the folder's menu): Today, Yesterday, Earlier this week, ... ----------

const DAY: i64 = 864_000_000_000; // FILETIME ticks per day
/// The date headings of "Group by date", in bucket order: shown above the rows of each group.
fn bucket_name(i: usize) -> &'static str {
    [
        t!("Сегодня", "Today", ja: "今日", pt: "Hoje", zh: "今天"),
        t!("Вчера", "Yesterday", ja: "昨日", pt: "Ontem", zh: "昨天"),
        t!("Ранее на этой неделе", "Earlier this week", ja: "今週", pt: "No início desta semana", zh: "本周早些时候"),
        t!("На прошлой неделе", "Last week", ja: "先週", pt: "Semana passada", zh: "上周"),
        t!("Ранее в этом месяце", "Earlier this month", ja: "今月", pt: "No início deste mês", zh: "本月早些时候"),
        t!("В прошлом месяце", "Last month", ja: "先月", pt: "Mês passado", zh: "上个月"),
        t!("Ранее в этом году", "Earlier this year", ja: "今年", pt: "No início deste ano", zh: "今年早些时候"),
        t!("Давно", "A long time ago", ja: "ずっと前", pt: "Há muito tempo", zh: "很久以前"),
    ][i]
}

thread_local! {
    static BCTX: std::cell::Cell<(i64, i64)> = const { std::cell::Cell::new((0, 0)) }; // (today's local day number, local - UTC in ticks)
}

/// The file is there = the option is on.
fn flip_marker(k: &Path) {
    if k.exists() { let _ = fs::remove_file(k); } else { if let Some(d) = k.parent() { let _ = fs::create_dir_all(d); } let _ = fs::write(k, "1"); }
}
/// One window, every folder a tab of it (#313).
fn single_marker() -> PathBuf { mixed_marker().with_file_name("single-window") }
fn mixed_marker() -> PathBuf { winrust_common::data_dir().join("explorer").join("folders-mixed") }
fn group_marker() -> PathBuf { winrust_common::data_dir().join("explorer").join("group-by-date") }
static THUMBS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false); // thumbnail view: no headings
fn group_on() -> bool { !desk() && !THUMBS.load(Relaxed) && group_marker().exists() }

/// Takes "now" and the time zone offset once, so bucket() is plain arithmetic while a folder is sorted and painted.
fn bucket_refresh() {
    use windows_sys::Win32::{Foundation::FILETIME, Storage::FileSystem::FileTimeToLocalFileTime};
    let now = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() / 100) as i64) + 116_444_736_000_000_000;
    let (utc, mut local) = (FILETIME { dwLowDateTime: now as u32, dwHighDateTime: (now >> 32) as u32 }, FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 });
    let off = if unsafe { FileTimeToLocalFileTime(&utc, &mut local) } != 0 { ((local.dwHighDateTime as i64) << 32 | local.dwLowDateTime as i64) - now } else { 0 };
    BCTX.set(((now + off) / DAY, off));
}

/// Index into BUCKETS of a FILETIME (UTC ticks).
fn bucket(time: u64) -> i32 {
    let (today, off) = BCTX.get();
    match today - (time as i64 + off) / DAY {
        i64::MIN..=0 => 0,
        1 => 1,
        2..=6 => 2,
        7..=13 => 3,
        14..=29 => 4,
        30..=59 => 5,
        60..=364 => 6,
        _ => 7,
    }
}

/// A heading row ("Today", ...) before the first row of each date group. Its name starts with '?', which no file can have.
fn add_headers(rows: &mut Vec<Row>) {
    if !group_on() { return; }
    bucket_refresh();
    let mut out = Vec::with_capacity(rows.len() + 8);
    let mut last = -1;
    for r in rows.drain(..) {
        let b = bucket(r.time);
        if b != last {
            last = b;
            out.push(Row { name: format!("?{}", bucket_name(b as usize)), dir: false, size: 0, time: 0, icon: -1, thumb: -1, hdr: true });
        }
        out.push(r);
    }
    *rows = out;
}

/// Explorer's "Type" column in short form: "File folder", "TXT file", "File".
fn type_text(name: &str, dir: bool) -> String {
    if dir { return t!("Папка с файлами", "File folder", ja: "ファイル フォルダー", pt: "Pasta de arquivos", zh: "文件夹").into(); }
    let file = name.rsplit('\\').next().unwrap_or(name);
    match file.rsplit_once('.') { Some((stem, e)) if !stem.is_empty() && !e.is_empty() => tf!("Файл {}", "{} file", ja: "{} ファイル", pt: "Arquivo {}", zh: "{} 文件", e.to_uppercase()), _ => t!("Файл", "File", ja: "ファイル", pt: "Arquivo", zh: "文件").into() }
}

/// Explorer shows file sizes in KB; the bigger ones read better in MB / GB.
fn size_text(b: u64) -> String {
    const MB: u64 = 1 << 20;
    if b < MB { format!("{} KB", b.div_ceil(1024)) } else if b < 1 << 30 { format!("{:.1} MB", b as f64 / MB as f64) } else { format!("{:.2} GB", b as f64 / (1u64 << 30) as f64) }
}

fn date_text(ft: u64) -> String {
    use windows_sys::Win32::{Foundation::{FILETIME, SYSTEMTIME}, System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime}};
    if ft == 0 { return String::new(); }
    unsafe {
        let f = FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 };
        let (mut u, mut l): (SYSTEMTIME, SYSTEMTIME) = (std::mem::zeroed(), std::mem::zeroed());
        if FileTimeToSystemTime(&f, &mut u) == 0 || SystemTimeToTzSpecificLocalTime(ptr::null(), &u, &mut l) == 0 { return String::new(); }
        format!("{:04}-{:02}-{:02} {:02}:{:02}", l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute)
    }
}


/// Windows' "single-click to open an item" folder option (#139): a click opens, a click on empty space goes up.
fn single_click() -> bool {
    let mut f: SHELLFLAGSTATE = unsafe { std::mem::zeroed() };
    unsafe { SHGetSettings(&mut f, SSF_DOUBLECLICKINWEBVIEW) };
    f._bitfield & 0x20 == 0 // fDoubleClickInWebView, the 6th flag
}


fn properties(h: HWND, path: &PathBuf) { dialogs::properties(h, path); }

/// New folder / new empty file with a free name ("New folder", "New folder (2)", ...); returns the name it got.
fn new_entry(dir: &PathBuf, base: &str, folder: bool) -> Option<String> {
    let (stem, ext) = match base.rsplit_once('.') { Some((s, e)) if !folder => (s.to_string(), format!(".{e}")), _ => (base.to_string(), String::new()) };
    let path = (1..).map(|n| dir.join(if n == 1 { base.to_string() } else { format!("{stem} ({n}){ext}") })).find(|p| !p.exists());
    let p = path?;
    if folder { fs::create_dir(&p) } else { fs::File::create(&p).map(drop) }.ok()?;
    p.file_name().map(|n| n.to_string_lossy().into_owned())
}

/// After the reload that shows it: selects the new entry `name` and opens the name box on it, as Explorer does.
fn rename_new(name: Option<String>) {
    let Some(name) = name else { return };
    select_row(&name);
    let (list, i) = ST.with_borrow(|st| (st.list, st.rows.iter().position(|r| r.name.eq_ignore_ascii_case(&name))));
    if let Some(i) = i { unsafe { SetFocus(list); } put(list, LVM_EDITLABELW, i, 0); }
}

/// One "New" entry from the registry (HKCR\.ext\ShellNew), the way Explorer builds its New
/// submenu — WinXShell's WinXNew cascade reads the same keys. `template` is a ShellNew\FileName
/// template file to copy; `data` is ShellNew\Data bytes; neither means an empty file. Entries
/// whose ShellNew\Command runs an arbitrary command are skipped: the shell runs those, we do not.
enum NewAction { Folder, File { label: String, ext: String, template: Option<PathBuf>, data: Option<Vec<u8>> }, Shortcut }
struct NewEntry { label: String, action: NewAction }

fn reg_open(parent: HKEY, sub: &str) -> Option<HKEY> {
    use windows_sys::Win32::System::Registry::*;
    let mut h: HKEY = ptr::null_mut();
    let s = w(sub);
    if unsafe { RegOpenKeyExW(parent, s.as_ptr(), 0, KEY_READ, &mut h) } == 0 && !h.is_null() { Some(h) } else { None }
}

fn reg_value(h: HKEY, name: Option<&str>) -> Option<(u32, Vec<u8>)> {
    use windows_sys::Win32::System::Registry::*;
    let n = name.map(w);
    let mut ty = 0u32;
    let mut len = 0u32;
    if unsafe { RegQueryValueExW(h, n.as_ref().map_or(ptr::null(), |v| v.as_ptr()), ptr::null_mut(), &mut ty, ptr::null_mut(), &mut len) } != 0 { return None; }
    let mut buf = vec![0u8; len.max(1) as usize];
    if unsafe { RegQueryValueExW(h, n.as_ref().map_or(ptr::null(), |v| v.as_ptr()), ptr::null_mut(), &mut ty, buf.as_mut_ptr(), &mut len) } != 0 { return None; }
    buf.truncate(len as usize);
    Some((ty, buf))
}

fn reg_has(h: HKEY, name: &str) -> bool { reg_value(h, Some(name)).is_some() }

fn reg_sz(h: HKEY, name: Option<&str>) -> Option<String> {
    let (ty, buf) = reg_value(h, name)?;
    if ty != 1 && ty != 2 { return None; } // REG_SZ / REG_EXPAND_SZ
    let u: Vec<u16> = buf.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some(String::from_utf16_lossy(&u).trim_end_matches('\0').to_string())
}

/// "%SystemRoot%\..." / "%windir%\..." in a template path, expanded with the real variables.
fn expand_sysroot(s: &str) -> String {
    let root = env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut out = s.to_string();
    for v in ["%SystemRoot%", "%systemroot%", "%windir%", "%WINDIR%"] { out = out.replace(v, &root); }
    out
}

/// The registered "New" file types, sorted by label. Empty on a bare PE (no ShellNew keys):
/// the New submenu then still has New folder / New text file / New shortcut.
fn shellnew_entries() -> Vec<NewEntry> {
    use windows_sys::Win32::System::Registry::*;
    let mut out: Vec<NewEntry> = vec![];
    let mut i = 0u32;
    loop {
        let mut name = [0u16; 260];
        let mut len = name.len() as u32;
        let r = unsafe { RegEnumKeyExW(HKEY_CLASSES_ROOT, i, name.as_mut_ptr(), &mut len, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
        i += 1;
        if r != 0 { break; }
        let ext = String::from_utf16_lossy(&name[..len as usize]);
        if !ext.starts_with('.') || ext.len() < 2 || ext.contains('\\') { continue; }
        let Some(sn) = reg_open(HKEY_CLASSES_ROOT, &format!("{ext}\\ShellNew")) else { continue };
        if reg_has(sn, "Command") { unsafe { RegCloseKey(sn) }; continue; }
        let friendly = reg_open(HKEY_CLASSES_ROOT, &ext)
            .and_then(|k| { let v = reg_sz(k, None); unsafe { RegCloseKey(k) }; v })
            .and_then(|progid| reg_open(HKEY_CLASSES_ROOT, &progid)
                .and_then(|k| { let v = reg_sz(k, None); unsafe { RegCloseKey(k) }; v }))
            .filter(|s| !s.trim().is_empty());
        let label = friendly.unwrap_or_else(|| ext.trim_start_matches('.').to_uppercase());
        let template = reg_sz(sn, Some("FileName")).and_then(|f| {
            let p = if f.contains('\\') || f.contains(':') { PathBuf::from(expand_sysroot(&f)) } else {
                PathBuf::from(env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join("ShellNew").join(&f)
            };
            if p.is_file() { Some(p) } else { None }
        });
        let data = reg_value(sn, Some("Data")).filter(|(ty, _)| *ty == 3).map(|(_, b)| b);
        unsafe { RegCloseKey(sn) };
        if out.iter().any(|e: &NewEntry| e.label == label) { continue; }
        out.push(NewEntry { label: label.clone(), action: NewAction::File { label, ext, template, data } });
    }
    out.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    out
}

const MENU_NEW_BASE: u32 = 0x2000;

/// The "New" submenu for the background menu: New folder, the registered ShellNew types,
/// New shortcut — the set WinXShell's New cascade shows, not just folder + text file.
unsafe fn new_submenu() -> (HMENU, Vec<(u32, NewAction)>) {
    let m = CreatePopupMenu();
    let mut actions: Vec<(u32, NewAction)> = vec![];
    let mut id = MENU_NEW_BASE;
    menu::item(m, id as usize, "\u{E8F4}", t!("Новая папка", "New folder", ja: "新しいフォルダー", pt: "Nova pasta", zh: "新建文件夹"), false);
    actions.push((id, NewAction::Folder));
    id += 1;
    for e in shellnew_entries() {
        let label = e.label.clone();
        menu::item(m, id as usize, "\u{E8A5}", &label, false);
        actions.push((id, e.action));
        id += 1;
    }
    menu::item(m, id as usize, "\u{E8A5}", t!("Ярлык", "Shortcut", ja: "ショートカット", pt: "Atalho", zh: "快捷方式"), false);
    actions.push((id, NewAction::Shortcut));
    (m, actions)
}

/// The base name for a new ShellNew file: "新建" + friendly name + extension
/// ("新建文本文档.txt"); a friendly name that already ends in the extension is not doubled.
fn new_file_base(prefix: &str, label: &str, ext: &str) -> String {
    if label.to_lowercase().ends_with(&ext.to_lowercase()) { format!("{prefix}{label}") }
    else { format!("{prefix}{label}{ext}") }
}

/// Carries out one New-submenu pick in `dir`.
fn do_new(h: HWND, dir: &PathBuf, action: &NewAction) {
    match action {
        NewAction::Folder => {
            let made = new_entry(dir, t!("Новая папка", "New folder", ja: "新しいフォルダー", pt: "Nova pasta", zh: "新建文件夹"), true);
            reload(h);
            rename_new(made);
        }
        NewAction::File { label, ext, template, data } => {
            let base = new_file_base(t!("Новый ", "New ", ja: "新規 ", pt: "Novo ", zh: "新建"), label, ext);
            let Some(name) = new_entry(dir, &base, false) else { return };
            let p = dir.join(&name);
            if let Some(t) = template { let _ = fs::copy(t, &p); }
            else if let Some(d) = data { let _ = fs::write(&p, d); }
            reload(h);
            rename_new(Some(name));
        }
        NewAction::Shortcut => {
            let Some(target) = sh::pick_file(windows::Win32::Foundation::HWND(h)) else { return };
            let stem = t!("Новый ярлык", "New shortcut", ja: "新しいショートカット", pt: "Novo atalho", zh: "新建快捷方式");
            let name = (1..).map(|n| if n == 1 { format!("{stem}.lnk") } else { format!("{stem} ({n}).lnk") }).find(|n| !dir.join(n).exists());
            let Some(name) = name else { return };
            if sh::create_shortcut(&target, &dir.join(&name)) {
                reload(h);
                rename_new(Some(name));
            }
        }
    }
}

/// Pastes what is on the system clipboard (files copied or cut here or in any other file manager).
/// Copies and moves to another drive run in our own copier (jobs.rs: parallel on SSDs, unbuffered for big files); moves on the
/// same drive (a rename), shell items, and folders that need elevation go through the shell.
fn paste(h: HWND, dir: &PathBuf) {
    // shortcut: "cut" on a phone pastes as a copy, the originals stay
    let Some((paths, cut)) = sh::clip_get() else { let _ = sh::paste_items(h, dir); return };
    let fast = jobs::can_fast_copy(&paths, dir) && !(cut && paths.iter().all(|p| jobs::same_volume(p, dir))) && jobs::writable(dir);
    if fast && !jobs::busy() {
        jobs::copy(h as isize, paths, dir.clone(), cut);
    } else {
        let _ = sh::fileop(h, if cut { sh::Op::Move } else { sh::Op::Copy }, &paths, dir);
    }
    if cut { sh::clip_clear(); }
}

const MENU_ZIP: u32 = 0x9001;
const MENU_EXTRACT: u32 = 0x9002;
const MENU_PIN: u32 = 0x9003;
const MENU_RENAME: u32 = 0x9004;
const MENU_7Z_OPEN: u32 = 0x9005;
const MENU_EXTRACT_FOLDER: u32 = 0x9006;
const MENU_ZIP7: u32 = 0x9007;
const MENU_OPENWITH: u32 = 0x9008;
const MENU_MOUNT: u32 = 0x9009;
const MENU_EJECT: u32 = 0x900A;
const MENU_FORMAT: u32 = 0x900B;
const MENU_OPEN: u32 = 0x900C;
const MENU_CUT: u32 = 0x900D;
const MENU_COPY: u32 = 0x900E;
const MENU_DELETE: u32 = 0x900F;
const MENU_SHORTCUT: u32 = 0x9010;
const MENU_EMPTY_BIN: u32 = 0x9011;
const MENU_PROPS: u32 = 0x9012;
const MENU_SENDTO_BASE: u32 = 0x9100;

/// Desktop rows for This PC / Recycle Bin are stored under their CLSID names: the shell menu
/// needs the CLSID address itself, not Desktop\<CLSID>.
fn normalize_virtual(p: &Path) -> PathBuf {
    match p.file_name().and_then(|n| n.to_str()) {
        Some(n) if n == THISPC => PathBuf::from(THISPC),
        Some(n) if n == BIN => PathBuf::from(BIN),
        _ => p.to_path_buf(),
    }
}

/// Runs one Send To target for `paths`: a folder gets copies, a program gets the files as
/// arguments, anything else is ShellExecuted with the file as its parameter. A .DeskLink entry
/// creates shortcuts on the desktop instead.
fn sendto_act(h: HWND, target: &Path, paths: &[PathBuf]) {
    if target.extension().is_some_and(|x| x.eq_ignore_ascii_case("desklink")) {
        let Some(desk) = sh::desktop_dirs().into_iter().next() else { return };
        for p in paths {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let stem = format!("{name} - {}", t!("Ярлык", "Shortcut", ja: "ショートカット", pt: "Atalho", zh: "快捷方式"));
            let link = (1..).map(|n| if n == 1 { desk.join(format!("{stem}.lnk")) } else { desk.join(format!("{stem} ({n}).lnk")) }).find(|l| !l.exists());
            if let Some(link) = link { sh::create_shortcut(p, &link); }
        }
        return;
    }
    let resolved = if target.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
        sh::resolve_shortcut(target).unwrap_or_else(|| target.to_path_buf())
    } else {
        target.to_path_buf()
    };
    if resolved.is_dir() {
        jobs::copy(h as isize, paths.to_vec(), resolved, false);
    } else if resolved.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) {
        for p in paths { let _ = std::process::Command::new(&resolved).arg(p).spawn(); }
    } else {
        for p in paths {
            let params = format!("\"{}\"", p.to_string_lossy());
            unsafe { ShellExecuteW(h, ptr::null(), w(&resolved.to_string_lossy()).as_ptr(), w(&params).as_ptr(), ptr::null(), SW_SHOWNORMAL); }
        }
    }
}

/// Archives are never browsed inside this window (7-Zip opens them), so no view is "inside an archive".
fn in_zip() -> bool { false }

/// `X:\` -> 'X' for a drive-root path.
fn drive_letter(p: &Path) -> Option<char> {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    (b.len() == 3 && b[1] == b':' && b[2] == b'\\').then(|| (b[0] as char).to_ascii_uppercase())
}

/// Runs a 7-Zip job in the background and reloads the window when it lands.
fn archive_job(h: HWND, job: impl FnOnce() + Send + 'static) {
    let hw = h as isize;
    std::thread::spawn(move || {
        job();
        unsafe { PostMessageW(hw as HWND, WM_NAV, 5, 0); }
    });
}

/// ISO double-click: ImDisk mount when present, else 7-Zip open, else the unknown-file (open-with) flow.
fn open_iso(h: HWND, p: &Path) {
    if let Some(root) = archive::mount_iso(p) {
        if desk() { let _ = std::process::Command::new(env::current_exe().unwrap_or_default()).arg(root).spawn(); } else { load(h, root); }
    } else if !archive::open_with_7z(p) {
        dialogs::open_with(h, p);
    }
}

fn warn(h: HWND, text: &str) {
    unsafe { MessageBoxW(h, w(text).as_ptr(), w("WinRust Explorer").as_ptr(), MB_ICONWARNING) };
}

/// `paths` as files on disk (archives are never browsed here, so they are already real files).
fn real_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> { Ok(paths.to_vec()) }

/// Enter / double click on a row.
unsafe fn activate(h: HWND, p: PathBuf, is_dir: bool) {
    if is_thispc(&p) { if desk() { let _ = std::process::Command::new(env::current_exe().unwrap_or_default()).arg(THISPC).spawn(); } else { load(h, p) } }
    else if is_bin(&p) { if desk() { let _ = std::process::Command::new(env::current_exe().unwrap_or_default()).arg(BIN).spawn(); } else { load(h, PathBuf::from(BIN)) } }
    else if is_bin(&cur_dir()) { bin_props(h, &p); }
    else if is_dir && desk() { let _ = std::process::Command::new(env::current_exe().unwrap_or_default()).arg(p).spawn(); }
    else if is_dir { load(h, p) }
    else if sh::is_portable(&p) { let _ = sh::open_portable(h, &p); } // a file on a phone: the shell copies it out and opens it
    else if archive::is_iso(&p) && p.is_file() { open_iso(h, &p); }
    else if archive::is_archive(&p) && p.is_file() { if !archive::open_with_7z(&p) { dialogs::open_with(h, &p); } }
    else { dialogs::open_file(h, &p); }
}

/// The shell menu for the selection, with our archive/drive items on top. Archive items call the
/// external 7-Zip and appear only when it is present; ISO items follow ImDisk/7-Zip presence.
/// The item menu when the shell cannot provide one (minimal PE): our own verbs only, so a
/// right-click never shows nothing. The shell's verbs (Open, Open with, Send to, Properties)
/// are the same rows Explorer shows; cut/copy/delete go through the shell when it answers and
/// warn when it really is gone. Returns the picked id for the shared handler in `item_menu`.
unsafe fn item_fallback_menu(h: HWND, paths: &[PathBuf], extra: &[(u32, &str)]) -> Option<u32> {
    let m = CreatePopupMenu();
    let single = paths.len() == 1;
    let virt = single && (is_thispc(&paths[0]) || is_bin(&paths[0]));
    if virt {
        menu::item(m, MENU_OPEN as usize, "\u{E8E5}", t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "打开"), false);
        if is_bin(&paths[0]) {
            menu::item(m, MENU_EMPTY_BIN as usize, "\u{E74D}", t!("Очистить корзину", "Empty Recycle Bin", ja: "ごみ箱を空にする", pt: "Esvaziar a Lixeira", zh: "清空回收站"), false);
        }
        return match menu::track(h, m) { 0 => None, id => Some(id as u32) };
    }
    if single {
        menu::item(m, MENU_OPEN as usize, "\u{E8E5}", t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "打开"), false);
    }
    if single && paths[0].is_file() {
        menu::item(m, MENU_OPENWITH as usize, "\u{E8A5}", t!("Открыть с помощью", "Open with", ja: "プログラムから開く", pt: "Abrir com", zh: "打开方式"), false);
    }
    menu::sep(m);
    menu::item(m, MENU_CUT as usize, "\u{E8C6}", t!("Вырезать", "Cut", ja: "切り取り", pt: "Recortar", zh: "剪切"), false);
    menu::item(m, MENU_COPY as usize, "\u{E8C8}", t!("Копировать", "Copy", ja: "コピー", pt: "Copiar", zh: "复制"), false);
    menu::sep(m);
    for (id, text) in extra {
        if *id == MENU_OPENWITH { continue; } // already above
        menu::item(m, *id as usize, "\u{E8A5}", text, false);
    }
    menu::sep(m);
    let sendto = sh::sendto_entries();
    if !sendto.is_empty() {
        let sub = CreatePopupMenu();
        for (i, (label, _)) in sendto.iter().enumerate() {
            menu::item(sub, (MENU_SENDTO_BASE + i as u32) as usize, "\u{E8A5}", label, false);
        }
        menu::submenu(m, "\u{E8A5}", t!("Отправить", "Send to", ja: "送る", pt: "Enviar para", zh: "发送到"), sub);
    }
    if single {
        menu::item(m, MENU_SHORTCUT as usize, "\u{E8A5}", t!("Создать ярлык", "Create shortcut", ja: "ショートカットを作成", pt: "Criar atalho", zh: "创建快捷方式"), false);
    }
    menu::sep(m);
    menu::item(m, MENU_DELETE as usize, "\u{E74D}", t!("Удалить", "Delete", ja: "削除", pt: "Excluir", zh: "删除"), false);
    menu::item(m, MENU_PROPS as usize, "\u{E946}", t!("Свойства", "Properties", ja: "プロパティ", pt: "Propriedades", zh: "属性"), false);
    match menu::track(h, m) { 0 => None, id => Some(id as u32) }
}

fn item_menu(h: HWND, dir: &Path, paths: &[PathBuf]) {
    if is_bin(dir) { return unsafe { bin_item_menu(h, paths) }; }
    // Desktop rows for This PC / Recycle Bin carry CLSID names: the shell wants the CLSID address.
    let paths: Vec<PathBuf> = paths.iter().map(|p| normalize_virtual(p)).collect();
    let paths = &paths[..];
    let virtual_item = paths.len() == 1 && (is_thispc(&paths[0]) || is_bin(&paths[0]));
    let has7z = archive::seven_zip().is_some();
    let single_file = paths.len() == 1 && paths[0].is_file();
    let drive = if let [p] = paths { drive_letter(p) } else { None };
    let mut extra: Vec<(u32, &str)> = vec![];
    if !virtual_item {
    if single_file && archive::is_iso(&paths[0]) {
        if archive::imdisk().is_some() { extra.push((MENU_MOUNT, t!("Монтировать", "Mount", ja: "マウント", pt: "Montar", zh: "装载"))); }
        if has7z { extra.push((MENU_7Z_OPEN, t!("Открыть в 7-Zip", "Open with 7-Zip", ja: "7-Zip で開く", pt: "Abrir com 7-Zip", zh: "用 7-Zip 打开"))); }
    } else if has7z && paths.iter().all(|p| p.is_file() && archive::is_archive(p)) {
        extra.push((MENU_7Z_OPEN, t!("Открыть в 7-Zip", "Open with 7-Zip", ja: "7-Zip で開く", pt: "Abrir com 7-Zip", zh: "用 7-Zip 打开")));
        extra.push((MENU_EXTRACT, t!("Извлечь сюда", "Extract here", ja: "ここに展開", pt: "Extrair aqui", zh: "解压到此处")));
        extra.push((MENU_EXTRACT_FOLDER, t!("Извлечь в папку", "Extract to folder", ja: "フォルダーに展開", pt: "Extrair para pasta", zh: "解压到文件夹")));
    } else if has7z {
        extra.push((MENU_ZIP7, t!("Сжать в 7z", "Compress to 7z", ja: "7z に圧縮", pt: "Compactar em 7z", zh: "压缩为 7z")));
        extra.push((MENU_ZIP, t!("Сжать в ZIP", "Compress to ZIP", ja: "ZIP に圧縮", pt: "Compactar em ZIP", zh: "压缩为 ZIP")));
    }
    if single_file { extra.push((MENU_OPENWITH, t!("Открыть с помощью", "Open with", ja: "プログラムから開く", pt: "Abrir com", zh: "打开方式"))); }
    if let Some(letter) = drive {
        extra.push((MENU_EJECT, t!("Извлечь", "Eject", ja: "取り出す", pt: "Ejetar", zh: "弹出")));
        let sys_letter = std::env::var("SystemDrive").ok().and_then(|v| v.chars().next()).unwrap_or('X').to_ascii_uppercase();
        if letter != sys_letter { extra.push((MENU_FORMAT, t!("Форматировать…", "Format…", ja: "フォーマット…", pt: "Formatar…", zh: "格式化…"))); }
    }
    // the shell menu has no Rename here (it needs the shell's own folder view to answer it): the same edit box as F2
    if paths.len() == 1 { extra.push((MENU_RENAME, t!("Переименовать", "Rename", ja: "名前の変更", pt: "Renomear", zh: "重命名"))); }
    if let [p] = paths { if p.is_dir() { extra.push((MENU_PIN, if ui::pins().contains(p) { t!("Открепить от быстрого доступа", "Unpin from Quick access", ja: "クイック アクセスからピン留めを解除", pt: "Desafixar do Acesso rápido", zh: "从快速访问取消固定") } else { t!("Закрепить в быстром доступе", "Pin to Quick access", ja: "クイック アクセスにピン留め", pt: "Fixar no Acesso rápido", zh: "固定到快速访问") })); } }
    } // virtual items (This PC / Recycle Bin): the shell menu alone is the right one
    let picked = match sh::show(h, paths, if jobs::busy() || paths.iter().any(sh::is_portable) { &[] } else { &extra }) {
        Ok(p) => p,
        Err(_) => unsafe { item_fallback_menu(h, paths, &extra) },
    };
    match picked {
        Some(MENU_PIN) => ui::toggle_pin(&paths[0]),
        Some(MENU_RENAME) => unsafe {
            let (list, ..) = selected();
            let i = put(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
            if i >= 0 {
                SetFocus(list);
                put(list, LVM_EDITLABELW, i as usize, 0);
            }
        },
        Some(MENU_ZIP7) | Some(MENU_ZIP) => {
            let ext = if picked == Some(MENU_ZIP7) { "7z" } else { "zip" };
            let base = if paths.len() == 1 { paths[0].file_stem().unwrap_or_default().to_string_lossy().into_owned() } else { dir.file_name().map_or("Archive".into(), |n| n.to_string_lossy().into_owned()) };
            let dest = jobs::free_name(dir, &format!("{base}.{ext}"), false);
            let from = paths.to_vec();
            archive_job(h, move || { archive::compress_wait(&from, &dest); });
        }
        Some(MENU_EXTRACT) => {
            let (from, out) = (paths.to_vec(), dir.to_path_buf());
            archive_job(h, move || { for a in &from { archive::extract_wait(a, &out); } });
        }
        Some(MENU_EXTRACT_FOLDER) => {
            let (from, base) = (paths.to_vec(), dir.to_path_buf());
            archive_job(h, move || {
                for a in &from {
                    let out = jobs::free_name(&base, &a.file_stem().unwrap_or_default().to_string_lossy(), true);
                    archive::extract_wait(a, &out);
                }
            });
        }
        Some(MENU_7Z_OPEN) => { archive::open_with_7z(&paths[0]); }
        Some(MENU_MOUNT) => open_iso(h, &paths[0]),
        Some(MENU_OPENWITH) => dialogs::open_with(h, &paths[0]),
        Some(MENU_EJECT) => { if let Some(letter) = drive { if !dialogs::eject(letter) { warn(h, t!("Не удалось извлечь диск.", "Could not eject the drive.", ja: "ドライブを取り出せませんでした。", pt: "Não foi possível ejetar a unidade.", zh: "无法弹出此驱动器。")); } } reload(h); }
        Some(MENU_FORMAT) => { if let Some(letter) = drive { dialogs::format_drive(h, letter); } }
        // fallback-menu-only picks (the shell path never returns these)
        Some(MENU_OPEN) => unsafe { activate(h, paths[0].clone(), paths[0].is_dir()); },
        Some(MENU_CUT) | Some(MENU_COPY) => {
            let cut = picked == Some(MENU_CUT);
            if sh::clip_set(h, paths, cut).is_err() {
                warn(h, t!("Не удалось скопировать в буфер обмена: оболочка недоступна.", "Could not copy to the clipboard: the shell is unavailable.", ja: "クリップボードにコピーできませんでした: シェルが利用できません。", pt: "Não foi possível copiar para a área de transferência: o shell está indisponível.", zh: "无法复制到剪贴板：外壳不可用。"));
            }
            reload(h);
        }
        Some(MENU_DELETE) => {
            if sh::fileop(h, sh::Op::Delete, paths, &dir.to_path_buf()).is_err() {
                warn(h, t!("Не удалось удалить: оболочка недоступна.", "Could not delete: the shell is unavailable.", ja: "削除できませんでした: シェルが利用できません。", pt: "Não foi possível excluir: o shell está indisponível.", zh: "无法删除：外壳不可用。"));
            }
            reload(h);
        }
        Some(MENU_SHORTCUT) => {
            if let Some(p) = paths.first() {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let stem = format!("{name} - {}", t!("Ярлык", "Shortcut", ja: "ショートカット", pt: "Atalho", zh: "快捷方式"));
                let link = (1..).map(|n| if n == 1 { dir.join(format!("{stem}.lnk")) } else { dir.join(format!("{stem} ({n}).lnk")) }).find(|l| !l.exists());
                if let Some(link) = link { sh::create_shortcut(p, &link); }
            }
            reload(h);
        }
        Some(MENU_EMPTY_BIN) => {
            if bin_confirm(h, t!("Очистить корзину? Все элементы будут удалены окончательно.", "Empty the Recycle Bin? Everything in it is deleted for good.", ja: "ごみ箱を空にしますか? すべて完全に削除されます。", pt: "Esvaziar a Lixeira? Tudo será excluído permanentemente.", zh: "确定要清空回收站吗？所有项目都将被永久删除。")) {
                recycle::empty_all();
            }
            reload(h);
        }
        Some(MENU_PROPS) => { if let Some(p) = paths.first() { properties(h, p); } }
        Some(v) if (MENU_SENDTO_BASE..MENU_SENDTO_BASE + 0x100).contains(&v) => {
            let entries = sh::sendto_entries();
            if let Some((_, target)) = entries.get((v - MENU_SENDTO_BASE) as usize) {
                sendto_act(h, target, paths);
            }
            reload(h);
        }
        _ => reload(h),
    }
}

/// "Hide desktop icons" is a marker file, so it survives restarts.
fn icons_marker() -> PathBuf { winrust_common::data_dir().join("desktop-icons-hidden.txt") }
fn small_marker() -> PathBuf { icons_marker().with_file_name("small-icons") }
fn desktop_scale_file() -> PathBuf { icons_marker().with_file_name("desktop-scale.txt") }
fn desktop_scale() -> u32 {
    fs::read_to_string(desktop_scale_file()).ok().and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|v| [75, 85, 100, 125].contains(v))
        .unwrap_or(if small_marker().exists() { 75 } else { 100 })
}
/// Fit one more usable row when the remaining desktop height is nearly a full icon cell.
fn desktop_row_spacing(height: i32, desired: i32) -> i32 {
    if height <= 0 || desired <= 0 { return desired; }
    let rows = (height + desired - 1) / desired;
    let fitted = height / rows;
    if fitted * 5 >= desired * 4 { fitted } else { desired }
}
fn set_desktop_spacing(list: HWND) -> bool {
    let scale = desktop_scale() as i32;
    let (cx, desired_cy) = ((88 * scale + 50) / 100, (96 * scale + 50) / 100);
    // the list spans every monitor (#125): rows are fitted to the primary monitor's free height, where desk::Grid starts
    let height = (unsafe { GetSystemMetrics(SM_CYSCREEN) }) - desk_top() - desk_bottom();
    let cy = desktop_row_spacing(height, ui::sc(desired_cy));
    let want = ((cy as isize) << 16) | ui::sc(cx) as isize;
    if put(list, LVM_GETITEMSPACING, 0, 0) == want { return false; }
    put(list, LVM_SETICONSPACING, 0, want);
    true
}
thread_local! {
    static DESK_IL: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    static DESK_FONT: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    static DESK_ICON_MAP: std::cell::RefCell<std::collections::HashMap<String, i32>> = std::cell::RefCell::new(std::collections::HashMap::new());
}
/// The desktop image-list index for a row: the icon comes from the PE-reliable HICON chain
/// (imageres/shell32 resources, validated non-blank), never from the system image list alone —
/// in PE that list can be blank, which left desktop icons as bare text. The system list is only
/// a validated fallback, and a shared application icon is the last resort.
#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn desktop_icon_for(name: &str, path: &Path, system_index: i32) -> i32 {
    let px = ui::sc((32 * desktop_scale() as i32 + 50) / 100).max(1);
    let key = if name == THISPC {
        "thispc".to_string()
    } else if name == BIN || is_bin(path) {
        if BIN_FULL.load(Relaxed) == 2 { "recycle_full".to_string() } else { "recycle".to_string() }
    } else {
        path.to_string_lossy().to_lowercase()
    };
    if let Some(index) = DESK_ICON_MAP.with_borrow(|map| map.get(&key).copied()) { return index; }
    let source = if name == THISPC {
        winrust_common::shell_icon::known("thispc", px)
    } else if name == BIN || is_bin(path) {
        winrust_common::shell_icon::known(if BIN_FULL.load(Relaxed) == 2 { "recycle_full" } else { "recycle" }, px)
    } else {
        let ic = winrust_common::shell_icon::file(&path.to_string_lossy(), px);
        if ic != 0 { ic } else if path.is_dir() { winrust_common::shell_icon::known("folder", px) } else { winrust_common::shell_icon::known("app", px) }
    };
    let mut index = -1;
    if source != 0 {
        index = ImageList_ReplaceIcon(DESK_IL.get() as _, -1, source as HICON);
    }
    if index < 0 && system_index >= 0 {
        let mut fi: SHFILEINFOW = std::mem::zeroed();
        let list = SHGetFileInfoW(w("C:\\").as_ptr(), 0, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX | SHGFI_LARGEICON);
        let icon = ImageList_GetIcon(list as _, system_index, ILD_NORMAL as u32);
        if !icon.is_null() {
            if winrust_common::shell_icon::usable(icon as isize, px) {
                let resized = CopyImage(icon as _, IMAGE_ICON, px, px, 0) as HICON;
                index = ImageList_ReplaceIcon(DESK_IL.get() as _, -1, if resized.is_null() { icon } else { resized });
                if !resized.is_null() { DestroyIcon(resized); }
            }
            DestroyIcon(icon);
        }
    }
    if index < 0 {
        let fallback = winrust_common::shell_icon::known("app", px);
        if fallback != 0 {
            index = ImageList_ReplaceIcon(DESK_IL.get() as _, -1, fallback as HICON);
        }
    }
    if index < 0 {
        let app = LoadIconW(ptr::null_mut(), IDI_APPLICATION);
        if !app.is_null() {
            index = ImageList_ReplaceIcon(DESK_IL.get() as _, -1, app);
        }
    }
    if index >= 0 {
        DESK_ICON_MAP.with_borrow_mut(|map| { map.insert(key, index); });
        index
    } else {
        I_IMAGENONE
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn desktop_icon(system_index: i32) -> i32 {
    desktop_icon_for("", Path::new(""), system_index)
}
/// Change desktop icons, labels, and grid spacing together. The regular file manager keeps its own scale.
#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn apply_icon_size(list: HWND) {
    let scale = desktop_scale() as i32;
    let px = ui::sc((32 * scale + 50) / 100).max(1);
    let il = ImageList_Create(px, px, ILC_COLOR32 | ILC_MASK, 64, 64);
    if il == 0 { return; }
    let old = DESK_IL.replace(il as isize);
    DESK_ICON_MAP.with_borrow_mut(|map| map.clear());
    put(list, LVM_SETIMAGELIST, LVSIL_NORMAL as usize, il as isize);
    if old != 0 { ImageList_Destroy(old as _); }
    set_desktop_spacing(list);
    let font = windows_sys::Win32::Graphics::Gdi::CreateFontW(-ui::sc((13 * scale + 50) / 100), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0, w(ui::ui_face()).as_ptr());
    put(list, WM_SETFONT, font as usize, 1);
    let old_font = DESK_FONT.replace(font as isize);
    if old_font != 0 { windows_sys::Win32::Graphics::Gdi::DeleteObject(old_font as _); }
}
fn icons_hidden() -> bool { icons_marker().exists() }
fn set_icons_hidden(hide: bool) {
    let m = icons_marker();
    if hide { if let Some(d) = m.parent() { let _ = fs::create_dir_all(d); } let _ = fs::write(&m, "1"); } else { let _ = fs::remove_file(&m); }
    let list = ST.with_borrow(|st| st.list);
    unsafe { ShowWindow(list, if hide { SW_HIDE } else { SW_SHOW }) };
}

/// A label the shell menu shows that we already show ourselves (same row, either language):
/// the shell's copy is skipped so the merged menu has no duplicates.
fn shell_label_dup(label: &str, ours: &[String]) -> bool {
    let n = label.replace('&', "").trim().to_lowercase();
    ours.iter().any(|o| o.replace('&', "").trim().to_lowercase() == n)
}

/// A glyph for a shell-provided row, by its label; "" leaves the glyph column blank.
fn shell_glyph(label: &str) -> &'static str {
    let l = label.to_lowercase();
    if l.contains("粘贴快捷方式") || l.contains("paste shortcut") { "\u{E8A5}" }
    else if l.contains("显示设置") || l.contains("display settings") { "\u{E7F8}" }
    else if l.contains("分组依据") || l.contains("group by") { "\u{E8CB}" }
    else if l.contains("powershell") || l.contains("terminal") || l.contains("终端") { "\u{E756}" }
    else { "" }
}

/// Right click on empty space: the folder's own menu. The shell's background menu (WinXShell's
/// GetShellViewContextMenu: View / Sort by / Refresh / Paste / New / Display settings /
/// Personalize plus every registered Directory\Background extension) is merged into our own
/// menu when the shell can provide it; our rows stay, the shell's duplicates are skipped, and
/// the shell's own rows (Paste shortcut, Display settings, Group by, 7-Zip/Git/...) are kept
/// with their shell command ids. Without a shell (minimal PE) the menu is ours alone.
#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn bg_menu(h: HWND) {
    if is_bin(&cur_dir()) { return bin_bg_menu(h); }
    let dir = cur_dir();
    let m = CreatePopupMenu();
    let (newm, new_actions) = new_submenu();
    menu::submenu(m, "\u{E8F4}", t!("Создать", "New", ja: "新規作成", pt: "Novo", zh: "新建"), newm);
    menu::item(m, 3, "\u{E77F}", t!("Вставить", "Paste", ja: "貼り付け", pt: "Colar", zh: "粘贴"), false);
    menu::sep(m);
    if !desk() {
        let viewm = CreatePopupMenu();
        for (id, mode, lbl, hint) in [(50usize, 1usize, t!("Крупные значки", "Large icons", ja: "大きいアイコン", pt: "Ícones grandes", zh: "大图标"), "Ctrl+Shift+2"), (51, 2, t!("Средние значки", "Medium icons", ja: "中アイコン", pt: "Ícones médios", zh: "中图标"), "Ctrl+Shift+3"), (52, 3, t!("Мелкие значки", "Small icons", ja: "小さいアイコン", pt: "Ícones pequenos", zh: "小图标"), "Ctrl+Shift+4"), (53, 4, t!("Список", "List", ja: "一覧", pt: "Lista", zh: "列表"), "Ctrl+Shift+5"), (54, 0, t!("Таблица", "Details", ja: "詳細", pt: "Detalhes", zh: "详细信息"), "Ctrl+Shift+6"), (55, 5, t!("Плитка", "Tiles", ja: "並べて表示", pt: "Blocos", zh: "平铺"), "Ctrl+Shift+7")] {
            menu::item_hint(viewm, id, "\u{E8A9}", lbl, hint, VIEW_MODE.load(Relaxed) == mode);
        }
        menu::submenu(m, "\u{E8FD}", t!("Вид", "View", ja: "表示", pt: "Exibir", zh: "查看"), viewm);
        let sort = CreatePopupMenu();
        let (col, asc) = (SORT_COL.load(Relaxed), SORT_ASC.load(Relaxed));
        // columns of sort_rows: 0 name, 1 modified, 2 type, 3 size
        let cols = [
            (0usize, "\u{E8D2}", t!("По имени", "Name", ja: "名前", pt: "Nome", zh: "名称")),
            (1, "\u{E787}", t!("По дате изменения", "Date modified", ja: "更新日時", pt: "Data de modificação", zh: "修改日期")),
            (2, "\u{E7C3}", t!("По типу", "Type", ja: "種類", pt: "Tipo", zh: "类型")),
            (3, "\u{E9D9}", t!("По размеру", "Size", ja: "サイズ", pt: "Tamanho", zh: "大小")),
        ];
        for (c, glyph, lbl) in cols { menu::item(sort, 20 + c, glyph, lbl, col == c); }
        menu::sep(sort);
        menu::item(sort, 30, "\u{E74A}", t!("По возрастанию", "Ascending", ja: "昇順", pt: "Crescente", zh: "升序"), asc);
        menu::item(sort, 31, "\u{E74B}", t!("По убыванию", "Descending", ja: "降順", pt: "Decrescente", zh: "降序"), !asc);
        menu::sep(sort);
        menu::item(sort, 14, "\u{E8B7}", t!("Папки сверху", "Folders first", ja: "フォルダーを先頭に表示", pt: "Pastas primeiro", zh: "文件夹优先"), !mixed_marker().exists());
        menu::submenu(m, "\u{E8CB}", t!("Сортировка", "Sort by", ja: "並べ替え", pt: "Classificar por", zh: "排序方式"), sort);
        // the same switch as Ctrl+H, here because nobody finds the shortcut (#264)
        menu::item(m, 16, "\u{E7B3}", t!("Скрытые элементы", "Hidden items", ja: "隠しファイル", pt: "Itens ocultos", zh: "隐藏的项目"), SHOW_HIDDEN.load(Relaxed));
    } else {
        menu::item(m, 8, "\u{E8D2}", t!("Упорядочить значки по имени", "Sort icons by name", ja: "名前順にアイコンを並べ替え", pt: "Classificar ícones por nome", zh: "按名称排列图标"), false);
        menu::item(m, 9, "\u{E787}", t!("Упорядочить значки по дате", "Sort icons by date", ja: "日付順にアイコンを並べ替え", pt: "Classificar ícones por data", zh: "按日期排列图标"), false);
        menu::item(m, 10, "\u{E9D9}", t!("Упорядочить значки по размеру", "Sort icons by size", ja: "サイズ順にアイコンを並べ替え", pt: "Classificar ícones por tamanho", zh: "按大小排列图标"), false);
        menu::item(m, 11, "\u{E80A}", t!("Выровнять значки", "Arrange icons", ja: "アイコンの整列", pt: "Alinhar ícones", zh: "排列图标"), false);
        let sizes = CreatePopupMenu();
        for (id, size) in [(40usize, 75), (41, 85), (42, 100), (43, 125)] {
            menu::item(sizes, id, "\u{E8A9}", &format!("{size}%"), desktop_scale() == size);
        }
        menu::submenu(m, "\u{E8A9}", t!("Размер рабочего стола (значки и текст)", "Desktop size (icons and text)", ja: "デスクトップのサイズ (アイコンと文字)", pt: "Tamanho da área de trabalho (ícones e texto)", zh: "桌面大小（图标和文字）"), sizes);
        let lbl = if desktop_scale() < 100 { t!("Крупные значки", "Large icons", ja: "大きいアイコン", pt: "Ícones grandes", zh: "大图标") } else { t!("Мелкие значки", "Small icons", ja: "小さいアイコン", pt: "Ícones pequenos", zh: "小图标") };
        menu::item(m, 12, "\u{E8A9}", lbl, false);
        let lbl = if icons_hidden() { t!("Показать значки рабочего стола", "Show desktop icons", ja: "デスクトップ アイコンを表示", pt: "Mostrar ícones da área de trabalho", zh: "显示桌面图标") } else { t!("Скрыть значки рабочего стола", "Hide desktop icons", ja: "デスクトップ アイコンを非表示", pt: "Ocultar ícones da área de trabalho", zh: "隐藏桌面图标") };
        menu::item(m, 7, "\u{E7B3}", lbl, false);
        menu::item(m, 60, "\u{E771}", t!("Персонализация", "Personalization", ja: "個人用設定", pt: "Personalização", zh: "个性化"), false);
    }
    // Shell background rows we do not build ourselves, merged in (see the doc comment above).
    let bg = if sh::is_portable(&dir) { None } else { sh::background(windows::Win32::Foundation::HWND(h), &dir) };
    if let Some(bg) = &bg {
        // The shell speaks its own UI language (English on the CI runner, Chinese in the
        // user's PE), which need not match ours, so dedup against every language variant
        // of each row we build ourselves — otherwise the shell's "New"/"Properties" sit
        // next to our identical 新建/属性, as the first v0.3.3 screenshots showed.
        let ours: Vec<String> = [
            "Создать", "New", "新規作成", "Novo", "新建",
            "Вставить", "Paste", "貼り付け", "Colar", "粘贴",
            "Вид", "View", "表示", "Exibir", "查看",
            "Сортировка", "Sort by", "並べ替え", "Classificar por", "排序方式",
            "Скрытые элементы", "Hidden items", "隠しファイル", "Itens ocultos", "隐藏的项目",
            "Обновить", "Refresh", "最新の情報に更新", "Atualizar", "刷新",
            "Свойства", "Properties", "プロパティ", "Propriedades", "属性",
            "Персонализация", "Personalization", "個人用設定", "Personalização", "个性化",
        ].iter().map(|s| s.to_string()).collect();
        let mut added = false;
        let mut started = false;
        for it in &bg.items {
            if it.sep { if added { menu::sep(m); added = false; } continue; }
            if it.label.is_empty() || shell_label_dup(&it.label, &ours) { continue; }
            if !started { menu::sep(m); started = true; }
            if it.sub != 0 {
                menu::submenu_shell(m, shell_glyph(&it.label), &it.label, it.sub as HMENU);
            } else if it.disabled {
                menu::item_disabled(m, it.id as usize, shell_glyph(&it.label), &it.label);
            } else {
                menu::item(m, it.id as usize, shell_glyph(&it.label), &it.label, false);
            }
            added = true;
        }
    }
    menu::sep(m);
    menu::item(m, 4, "\u{E72C}", t!("Обновить", "Refresh", ja: "最新の情報に更新", pt: "Atualizar", zh: "刷新"), false);
    menu::item(m, 5, "\u{E946}", t!("Свойства", "Properties", ja: "プロパティ", pt: "Propriedades", zh: "属性"), false);
    if let Some(bg) = &bg { sh::set_bg_cm(bg); }
    let id = menu::track(h, m);
    sh::set_cm(None);
    if let Some(bg) = &bg {
        if id >= sh::BG_FIRST as i32 && id <= 0x7FFF {
            bg.invoke(windows::Win32::Foundation::HWND(h), id);
            reload(h);
            return;
        }
    }
    if (MENU_NEW_BASE as i32..MENU_NEW_BASE as i32 + new_actions.len() as i32).contains(&id) {
        if let Some((_, action)) = new_actions.iter().find(|(a, _)| *a as i32 == id) {
            do_new(h, &dir, action);
            return;
        }
    }
    match id {
        7 => return set_icons_hidden(!icons_hidden()), // the list is still filled: no reload (#267)
        60 => winrust_common::settings::open("ms-settings:personalization"),
        16 => { let on = !SHOW_HIDDEN.load(Relaxed); SHOW_HIDDEN.store(on, Relaxed); let f = winrust_common::config_dir().join("hidden.txt"); if let Some(d) = f.parent() { let _ = fs::create_dir_all(d); } let _ = fs::write(f, if on { "1" } else { "0" }); } // the reload below lists them
        20..=23 => SORT_COL.store(id as usize - 20, Relaxed), // the reload below sorts again
        30 | 31 => SORT_ASC.store(id == 30, Relaxed),
        14 => flip_marker(&mixed_marker()),
        40..=43 => { // keep saved icon positions, mapped to the new grid
            let size = [75, 85, 100, 125][id as usize - 40];
            let k = desktop_scale_file();
            if let Some(parent) = k.parent() { let _ = fs::create_dir_all(parent); }
            let _ = fs::write(k, size.to_string());
            apply_icon_size(ST.with_borrow(|st| st.list));
        }
        12 => { // the grid changes with the size: icons are laid out again
            let size = if desktop_scale() < 100 { 100 } else { 75 };
            let k = desktop_scale_file();
            if let Some(parent) = k.parent() { let _ = fs::create_dir_all(parent); }
            let _ = fs::write(k, size.to_string());
            apply_icon_size(ST.with_borrow(|st| st.list));
        }
        8..=11 => { // the saved cells are dropped: reload lays every icon out again, down the columns in sort order
            if id != 11 { SORT_COL.store([0, 1, 3][id as usize - 8], Relaxed); SORT_ASC.store(true, Relaxed); }
            let _ = fs::remove_file(desk::pos_file());
        }
        50..=55 => set_view_mode([1, 2, 3, 4, 0, 5][id as usize - 50]),
        3 => paste(h, &dir),
        5 => properties(h, &dir),
        _ => {}
    }
    if id != 0 { reload(h); }
}

/// The command bar's New dropdown: the same two entries as the folder menu.
unsafe fn cmd_new_menu(h: HWND) {
    if is_bin(&cur_dir()) { return; }
    let m = CreatePopupMenu();
    menu::item(m, 1, "\u{E8F4}", t!("Новая папка", "New folder", ja: "新しいフォルダー", pt: "Nova pasta", zh: "新建文件夹"), false);
    menu::item(m, 2, "\u{E8A5}", t!("Новый текстовый файл", "New text file", ja: "新しいテキスト ドキュメント", pt: "Novo arquivo de texto", zh: "新建文本文件"), false);
    let id = menu::track(h, m);
    let dir = cur_dir();
    let made = match id {
        1 => new_entry(&dir, t!("Новая папка", "New folder", ja: "新しいフォルダー", pt: "Nova pasta", zh: "新建文件夹"), true),
        2 => new_entry(&dir, t!("Новый текстовый документ.txt", "New text document.txt", ja: "新しいテキスト ドキュメント.txt", pt: "Novo documento de texto.txt", zh: "新建文本文档.txt"), false),
        _ => return,
    };
    reload(h);
    rename_new(made);
}

/// The command bar's Sort dropdown.
unsafe fn cmd_sort_menu(h: HWND) {
    let m = CreatePopupMenu();
    let (col, asc) = (SORT_COL.load(Relaxed), SORT_ASC.load(Relaxed));
    for (c, glyph, lbl) in [(0usize, "\u{E8D2}", t!("По имени", "Name", ja: "名前", pt: "Nome", zh: "名称")), (1, "\u{E787}", t!("По дате изменения", "Date modified", ja: "更新日時", pt: "Data de modificação", zh: "修改日期")), (2, "\u{E7C3}", t!("По типу", "Type", ja: "種類", pt: "Tipo", zh: "类型")), (3, "\u{E9D9}", t!("По размеру", "Size", ja: "サイズ", pt: "Tamanho", zh: "大小"))] {
        menu::item(m, 20 + c, glyph, lbl, col == c);
    }
    menu::sep(m);
    menu::item(m, 30, "\u{E74A}", t!("По возрастанию", "Ascending", ja: "昇順", pt: "Crescente", zh: "升序"), asc);
    menu::item(m, 31, "\u{E74B}", t!("По убыванию", "Descending", ja: "降順", pt: "Decrescente", zh: "降序"), !asc);
    menu::sep(m);
    menu::item(m, 14, "\u{E8B7}", t!("Папки сверху", "Folders first", ja: "フォルダーを先頭に表示", pt: "Pastas primeiro", zh: "文件夹优先"), !mixed_marker().exists());
    match menu::track(h, m) {
        id @ 20..=23 => SORT_COL.store(id as usize - 20, Relaxed),
        id @ (30 | 31) => SORT_ASC.store(id == 30, Relaxed),
        14 => flip_marker(&mixed_marker()),
        _ => return,
    }
    reload(h);
}

/// The command bar's View dropdown.
unsafe fn cmd_view_menu(h: HWND) {
    let m = CreatePopupMenu();
    for (id, mode, lbl, hint) in [(50usize, 1usize, t!("Крупные значки", "Large icons", ja: "大きいアイコン", pt: "Ícones grandes", zh: "大图标"), "Ctrl+Shift+2"), (51, 2, t!("Средние значки", "Medium icons", ja: "中アイコン", pt: "Ícones médios", zh: "中图标"), "Ctrl+Shift+3"), (52, 3, t!("Мелкие значки", "Small icons", ja: "小さいアイコン", pt: "Ícones pequenos", zh: "小图标"), "Ctrl+Shift+4"), (53, 4, t!("Список", "List", ja: "一覧", pt: "Lista", zh: "列表"), "Ctrl+Shift+5"), (54, 0, t!("Таблица", "Details", ja: "詳細", pt: "Detalhes", zh: "详细信息"), "Ctrl+Shift+6"), (55, 5, t!("Плитка", "Tiles", ja: "並べて表示", pt: "Blocos", zh: "平铺"), "Ctrl+Shift+7")] {
        menu::item_hint(m, id, "\u{E8A9}", lbl, hint, VIEW_MODE.load(Relaxed) == mode);
    }
    if let id @ 50..=55 = menu::track(h, m) {
        set_view_mode([1, 2, 3, 4, 0, 5][id as usize - 50]);
        reload(h);
    }
}

/// Command line -> (folder to open, file to select there). Accepts the shapes other programs pass to
/// explorer.exe (we are linked as System32\explorer.exe in PE): a plain folder or file path,
/// `/select,<path>` ("show in folder"), `/root,<path>` and `/e,<path>` (open there), switches combined
/// (`/e,/root,<path>`) or separate (`/select <path>`); unknown switches are skipped.
fn parse_start_target(args: &[String]) -> (PathBuf, Option<String>) {
    if args.iter().any(|a| a == "--bin") { return (PathBuf::from(BIN), None); }
    let mut select = false;
    let mut target = String::new();
    for a in args {
        let t = a.trim_matches('"');
        let l = t.to_lowercase();
        if l == "--desktop" { continue; }
        // peel combined explorer switches: /e,/root,<path> / /e,/select,<path> / /root,<path> / /select,<path>
        let mut rest = t;
        loop {
            let rl = rest.to_lowercase();
            if let Some(r) = rl.strip_prefix("/select,") { select = true; rest = &rest[rest.len() - r.len()..]; break; }
            if let Some(r) = rl.strip_prefix("/root,") { rest = &rest[rest.len() - r.len()..]; break; }
            if let Some(r) = rl.strip_prefix("/e,") { rest = &rest[rest.len() - r.len()..]; continue; }
            break;
        }
        let rl = rest.to_lowercase();
        if rl == "/select" || rl == "--select" { select = true; continue; }
        if rl == "/root" || rl == "/e" || rl == "/n" || rl == "/separate" { continue; }
        if rl.starts_with('/') && !rl.contains('\\') && !rl.contains(':') { continue; } // an unknown switch
        target = rest.trim_matches('"').to_string();
        break;
    }
    if target.is_empty() { return (PathBuf::from(THISPC), None); }
    let p = PathBuf::from(&target);
    match (select || p.is_file(), p.parent()) {
        (true, Some(d)) => (d.to_path_buf(), p.file_name().map(|n| n.to_string_lossy().into_owned())),
        _ => (p, None),
    }
}

fn start_target() -> (PathBuf, Option<String>) {
    parse_start_target(&winrust_common::host::argv().into_iter().skip(1).collect::<Vec<_>>())
}

fn parse_tab(s: &str) -> Option<(PathBuf, Option<String>)> {
    let (dir, name) = s.split_once('\0')?;
    (!dir.is_empty()).then(|| (dir.into(), (!name.is_empty()).then(|| name.to_string())))
}

/// Hands this start's folder to the open window as a new tab; false = there is none, or it does not answer.
fn give_to_open_window() -> bool {
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
    let (dir, name) = start_target();
    let dir = if sh::is_portable(&dir) { dir } else { std::path::absolute(&dir).unwrap_or(dir) };
    let text = w(&format!("{}\0{}", dir.display(), name.unwrap_or_default()));
    unsafe {
        let open = FindWindowW(w("RustExplorer").as_ptr(), ptr::null());
        if open.is_null() { return false; }
        let mut pid = 0;
        GetWindowThreadProcessId(open, &mut pid);
        AllowSetForegroundWindow(pid);
        let c = COPYDATASTRUCT { dwData: TAB_MAGIC, cbData: (text.len() * 2) as u32, lpData: text.as_ptr() as *mut _ };
        let mut r = 0usize;
        SendMessageTimeoutW(open, WM_COPYDATA, 0, &c as *const _ as isize, SMTO_ABORTIFHUNG, 3000, &mut r) != 0 && r == 1
    }
}

/// Another app asked the shell to show `p` in a folder window (SHOpenFolderAndSelectItems): open its folder here, select it, come to front.
fn shell_select(h: isize, p: PathBuf) {
    let h = h as HWND;
    let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { return };
    if !cur_dir().as_os_str().eq_ignore_ascii_case(dir.as_os_str()) { load(h, dir.to_path_buf()); }
    select_row(&name.to_string_lossy());
    unsafe {
        if IsIconic(h) != 0 { ShowWindow(h, SW_RESTORE); }
        SetForegroundWindow(h);
    }
}

/// Selects and scrolls to the row called `name` in the current folder.
fn select_row(name: &str) {
    let (list, i) = ST.with_borrow(|st| (st.list, st.rows.iter().position(|r| r.name.eq_ignore_ascii_case(name))));
    let Some(i) = i else { return };
    unsafe {
        let mut it: LVITEMW = std::mem::zeroed();
        it.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
        put(list, LVM_SETITEMSTATE, usize::MAX, &it as *const _ as isize); // the shell selects it alone
        it.state = LVIS_SELECTED | LVIS_FOCUSED;
        put(list, LVM_SETITEMSTATE, i, &it as *const _ as isize);
        put(list, LVM_ENSUREVISIBLE, i, 0);
    }
}

/// Back / forward along the visited-folder trail.
fn nav(h: HWND, back: bool) {
    let to = ST.with_borrow_mut(|st| if back { st.hist.back() } else { st.hist.forward() });
    if let Some(p) = to {
        NAV.store(true, Relaxed);
        load(h, p);
        NAV.store(false, Relaxed);
    }
}

fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

fn put(h: HWND, msg: u32, wp: usize, lp: isize) -> isize { unsafe { SendMessageW(h, msg, wp, lp) } }

fn wstr(p: *const u16) -> String {
    let mut n = 0;
    while unsafe { *p.add(n) } != 0 { n += 1; }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

pub fn cur_dir() -> PathBuf { ST.with_borrow(|st| st.dir.clone()) }

/// System image-list index. Extension-based (no disk access) except for files that carry their own icon.
fn icon_of(p: &PathBuf, dir: bool) -> i32 {
    if is_bin(p) {
        use windows_sys::Win32::UI::Shell::{SHGSI_SYSICONINDEX, SHSTOCKICONINFO, SIID_RECYCLER, SIID_RECYCLERFULL, SHGetStockIconInfo};
        let mut si: SHSTOCKICONINFO = unsafe { std::mem::zeroed() };
        si.cbSize = size_of::<SHSTOCKICONINFO>() as u32;
        // the stock empty / full bin by what follow_bin last saw; not known yet: empty
        let id = if BIN_FULL.load(Relaxed) == 2 { SIID_RECYCLERFULL } else { SIID_RECYCLER };
        unsafe { SHGetStockIconInfo(id, SHGSI_SYSICONINDEX, &mut si) };
        return si.iSysImageIndex;
    }
    if is_drive_root(&p.to_string_lossy()) {
        // a drive root takes the shell's stock drive icon (SHGetFileInfo by attributes gives a folder-ish glyph)
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        use windows_sys::Win32::UI::Shell::{SHGSI_SYSICONINDEX, SHSTOCKICONINFO, SIID_DRIVECD, SIID_DRIVEFIXED, SIID_DRIVENET, SIID_DRIVEREMOVE, SHGetStockIconInfo};
        let id = match unsafe { GetDriveTypeW(w(&p.to_string_lossy()).as_ptr()) } { 2 => SIID_DRIVEREMOVE, 4 => SIID_DRIVENET, 5 => SIID_DRIVECD, _ => SIID_DRIVEFIXED };
        let mut si: SHSTOCKICONINFO = unsafe { std::mem::zeroed() };
        si.cbSize = size_of::<SHSTOCKICONINFO>() as u32;
        unsafe { SHGetStockIconInfo(id, SHGSI_SYSICONINDEX, &mut si) };
        return si.iSysImageIndex;
    }
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let own = !dir && matches!(ext.as_str(), "exe" | "lnk" | "ico" | "url" | "scr");
    let mut fi: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let attr = if dir { 0x10 } else { 0x80 }; // DIRECTORY / NORMAL
    // a real directory asks the shell itself (no USEFILEATTRIBUTES): the known folders (Desktop, Downloads,
    // Documents...) then carry their own Windows icons instead of the generic yellow folder
    let real_dir = dir && p.is_dir();
    let flags = SHGFI_SYSICONINDEX | SHGFI_SMALLICON | if own || real_dir { 0 } else { SHGFI_USEFILEATTRIBUTES };
    let got = unsafe { SHGetFileInfoW(w(&p.to_string_lossy()).as_ptr(), attr, &mut fi, size_of::<SHFILEINFOW>() as u32, flags) };
    if got == 0 && real_dir {
        // the shell had nothing for it: the generic folder by attributes
        unsafe { SHGetFileInfoW(w(&p.to_string_lossy()).as_ptr(), attr, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES) };
    }
    fi.iIcon
}

/// The tabs are painted by the chrome window from State.tabs: "setting a tab's text" is just a repaint.
fn tab_text(tab: HWND, _i: usize, _text: &str, _insert: bool) {
    if !tab.is_null() { unsafe { InvalidateRect(tab, ptr::null(), 0) }; }
}

/// The text of a desktop row. Rows from the public desktop carry absolute paths: only the file name is shown, and shortcuts
/// lose their ".lnk" / ".url" like in Explorer. Other windows show the row as it is.
fn shown_name(name: &str, desktop: bool) -> String {
    if name == BIN { return bin_name().to_string(); }
    if let Some(it) = bin_item_of(name) { return it.orig.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| name.to_string()); }
    if name == THISPC { return thispc_name().to_string(); }
    if !desktop {
        if let Some((_, lbl)) = std_folders().iter().find(|(p, _)| p.eq_ignore_ascii_case(name)) { return lbl.to_string(); }
        let b = name.as_bytes();
        if b.len() == 3 && b[1] == b':' && b[2] == b'\\' { return drive_name(name); }
        return name.to_string();
    }
    if name == BIN { return t!("Корзина", "Recycle Bin", ja: "ごみ箱", pt: "Lixeira", zh: "回收站").to_string(); }
    let file = std::path::Path::new(name).file_name().map_or_else(|| name.to_string(), |n| n.to_string_lossy().into_owned());
    let lower = file.to_lowercase();
    if lower.ends_with(".lnk") || lower.ends_with(".url") { file[..file.len() - 4].to_string() } else { file }
}

/// Type-ahead of the virtual list (LVN_ODFINDITEM): the first row at or after `start` whose name begins with `typed`, wrapping
/// round to the top. Case is ignored; `name_at(i)` is None for the date-group heading rows, which are never a match. A list
/// with LVS_OWNERDATA asks us because it has no items of its own to search: unanswered, it always lands on the first row.
fn find_row(len: usize, start: usize, typed: &str, name_at: impl Fn(usize) -> Option<String>) -> Option<usize> {
    let typed = typed.to_lowercase();
    if typed.is_empty() || len == 0 { return None; }
    (0..len).map(|k| (start.min(len) + k) % len).find(|&i| name_at(i).is_some_and(|n| n.to_lowercase().starts_with(&typed)))
}

fn label(dir: &PathBuf) -> String {
    if is_bin(dir) { return bin_name().to_string(); }
    if is_thispc(dir) { return thispc_name().to_string(); }
    dir.file_name().map_or_else(|| dir.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
}

/// Rows of `dir`, folders first. Desktop mode merges the public desktop (absolute names) and hides hidden files.
/// None = `dir` itself is unreadable.
fn rows_of(dir: &PathBuf) -> Option<Vec<Row>> {
    if sh::is_portable(dir) {
        let mut rows: Vec<Row> = sh::portable_rows(dir)?.into_iter().map(|(name, folder)| Row { name, dir: folder, size: 0, time: 0, icon: -1, thumb: -2, hdr: false }).collect();
        sort_rows(&mut rows, SORT_COL.load(Relaxed), SORT_ASC.load(Relaxed));
        return Some(rows);
    }
    if is_bin(dir) { return Some(bin_rows()); }
    if is_thispc(dir) { return Some(thispc_rows()); }
    let mut dirs = vec![dir.clone()];
    if desk() { dirs.extend(sh::desktop_dirs().into_iter().skip(1)); }
    // the desktop shows the Recycle Bin like Explorer's (#219): a row named by its shell address, opened by Explorer
    let mut rows = if desk() { vec![Row { name: THISPC.into(), dir: false, size: 0, time: 0, icon: -1, thumb: -2, hdr: false }, Row { name: BIN.into(), dir: false, size: 0, time: 0, icon: -1, thumb: -2, hdr: false }] } else { vec![] };
    for (n, d) in dirs.iter().enumerate() {
        let Ok(rd) = fs::read_dir(d) else { if n == 0 { return None } else { continue } };
        for e in rd.flatten() {
            let m = e.metadata().ok();
            if (desk() || !SHOW_HIDDEN.load(Relaxed)) && m.as_ref().is_some_and(|m| m.file_attributes() & 2 != 0) { continue; } // FILE_ATTRIBUTE_HIDDEN
            let name = if n == 0 { e.file_name().to_string_lossy().into_owned() } else { e.path().to_string_lossy().into_owned() };
            rows.push(row(name, m.as_ref()));
        }
    }
    sort_rows(&mut rows, SORT_COL.load(Relaxed), SORT_ASC.load(Relaxed));
    add_headers(&mut rows);
    Some(rows)
}

/// Loads `dir` into the virtual list and the active tab. Unreadable dir (access denied, gone) leaves the view unchanged.
/// Never call with ST borrowed: the list sends GETDISPINFO back into the window proc.
fn load(h: HWND, dir: PathBuf) {
    SHOW_HIDDEN.store(std::fs::read_to_string(winrust_common::config_dir().join("hidden.txt")).is_ok_and(|t| t.trim() == "1"), Relaxed);
    let Some(rows) = rows_of(&dir) else { return };
    if !desk() {
        unsafe {
            SetWindowTextW(h, w(&if is_thispc(&dir) || is_bin(&dir) { label(&dir) } else { dir.to_string_lossy().into_owned() }).as_ptr());
            // The title/taskbar icon follows the folder: This PC and the Recycle Bin keep their own
            // shell icons instead of the generic exe window icon.
            let name = if is_thispc(&dir) { "thispc" } else if is_bin(&dir) { "recycle" } else { "folder" };
            let ic = winrust_common::shell_icon::known(name, 32);
            if ic != 0 {
                SendMessageW(h, WM_SETICON, ICON_BIG as usize, ic);
                SendMessageW(h, WM_SETICON, ICON_SMALL as usize, ic);
            }
        }
    }
    let same = ST.with_borrow(|st| st.dir == dir); // a reload keeps the scroll (#281)
    let (list, tab, edit, active, n) = ST.with_borrow_mut(|st| {
        if let Some(t) = st.tabs.get_mut(st.active) { *t = dir.clone(); }
        st.dir = dir.clone(); st.rows = rows;
        if !NAV.load(Relaxed) { st.hist.visit(dir.clone()); }
        (st.list, st.tab, st.edit, st.active, st.rows.len())
    });
    unsafe { SetWindowTextW(edit, w(&if is_thispc(&dir) || is_bin(&dir) { label(&dir) } else { dir.to_string_lossy().into_owned() }).as_ptr()) };
    if !desk() {
        set_bin_columns(list, is_bin(&dir));
        // This PC defaults to tiles and remembers its own view; other folders keep the shared one
        let (vf, dflt) = if is_thispc(&dir) { (thispc_view_file(), 5usize) } else { (view_file(), 0usize) };
        let m = fs::read_to_string(&vf).ok().and_then(|t| t.trim().parse::<usize>().ok()).filter(|m| *m <= 5).unwrap_or(dflt);
        if m != VIEW_MODE.load(Relaxed) {
            VIEW_MODE.store(m, Relaxed);
            apply_view(list);
        }
    }
    shellwin::navigated(&dir);
    ui::set_search(None); // a folder again: the pill shows its path
    tab_text(tab, active, &label(&dir), false);
    ui::nav_dirty(); // the pane highlights where we are
    reset_thumbs();
    if !desk() {
        let rows_snapshot = ST.with_borrow(|st| st.rows.iter().map(|r| Row { name: r.name.clone(), dir: r.dir, size: r.size, time: r.time, icon: r.icon, thumb: r.thumb, hdr: r.hdr }).collect::<Vec<_>>());
        set_thispc_groups(list, &dir, &rows_snapshot);
    }
    if same && !desk() {
        let mut none: LVITEMW = unsafe { std::mem::zeroed() };
        none.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
        put(list, LVM_SETITEMSTATE, usize::MAX, &none as *const _ as isize); // rows moved: selection would hit others
        put(list, LVM_SETITEMCOUNT, n, 2); // LVSICF_NOSCROLL
    } else {
        put(list, LVM_DELETEALLITEMS, 0, 0);
        if desk() { desk::fill(list, n); } else { put(list, LVM_SETITEMCOUNT, n, 0); }
    }
    if !is_thispc(&dir) && !is_bin(&dir) { folder_sizes(h, dir, ST.with_borrow(|st| st.rows.iter().filter(|r| r.dir && !r.hdr).map(|r| r.name.clone()).collect())); } // This PC / the bin: never walk whole drives
}


/// Fills the list with search hits from the current folder and below. Rows hold absolute paths, so joining them
/// onto the current dir still yields the right file. Never call with ST borrowed.
fn search(h: HWND, q: &str) {
    let mut rows;
    let mut more = String::new();
    {
        let (local, cut, flipped) = local_search(&cur_dir(), q);
        if flipped { more = tf!(" для «{}»", " for \u{201C}{}\u{201D}", ja: "「{}」として", pt: " para \u{201C}{}\u{201D}", zh: "（按「{}」）", flip_layout(q)); } // typed in the wrong layout: shown what was meant
        rows = local;
        if cut { more += t!(", остановлено: уточните запрос", ", stopped early: narrow the search", ja: "、中断: 検索範囲を狭めてください", pt: ", interrompido: refine a pesquisa", zh: "，已提前停止：请缩小搜索范围"); }
    }
    let n = rows.len();
    let where_ = t!(" в этой папке", " in this folder", ja: "（このフォルダー内）", pt: " nesta pasta", zh: "（仅此文件夹）");
    let title = if n == 0 {
        tf!("поиск: {} - ничего не найдено{}{}", "search: {} - nothing{}{}", ja: "検索: {} - 見つかりません{}{}", pt: "pesquisa: {} - nada encontrado{}{}", zh: "搜索：{} - 无结果{}{}", q, where_, "")
    } else {
        tf!("поиск: {} - совпадений: {}{}{}", "search: {} - {} hits{}{}", ja: "検索: {} - {} 件{}{}", pt: "pesquisa: {} - {} resultados{}{}", zh: "搜索：{} - {} 个结果{}{}", q, n, where_, more)
    };
    ui::set_search(Some(q.to_string()));
    unsafe { SetWindowTextW(h, w(&title).as_ptr()) };
    let list = ST.with_borrow_mut(|st| { st.rows = rows; st.list });
    reset_thumbs();
    put(list, LVM_DELETEALLITEMS, 0, 0);
    put(list, LVM_SETITEMCOUNT, n, 0);
}

/// The same keys typed in the other layout (QWERTY <-> ЙЦУКЕН): "сфкпщ" -> "cargo", "ljrevtyns" -> "документы".
fn flip_layout(q: &str) -> String {
    let en: Vec<char> = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>~".chars().collect();
    let ru: Vec<char> = "йцукенгшщзхъфывапролджэячсмитьбюёЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮЁ".chars().collect();
    q.chars().map(|c| en.iter().position(|&x| x == c).map(|i| ru[i]).or_else(|| ru.iter().position(|&x| x == c).map(|i| en[i])).unwrap_or(c)).collect()
}

/// Files and folders under `dir` whose name contains `q` (any case), as rows with absolute names. Walks breadth-first and
/// stops after LOCAL_MAX hits or LOCAL_MS so a search from C:\ cannot hang the window. The same walk also matches `q` typed
/// in the other keyboard layout; those hits are used only when `q` itself found nothing.
/// Returns (rows, stopped early, rows are for the other layout).
/// shortcut: blocks the UI while it walks (up to LOCAL_MS); move to a thread if deeper searches are wanted.
fn local_search(dir: &Path, q: &str) -> (Vec<Row>, bool, bool) {
    const LOCAL_MAX: usize = 500;
    const LOCAL_MS: u128 = 1500;
    let (q, t0) = (q.to_lowercase(), std::time::Instant::now());
    let alt = flip_layout(&q);
    let (mut out, mut other, mut queue) = (vec![], vec![], std::collections::VecDeque::from([dir.to_path_buf()]));
    let mut cut = false;
    'walk: while let Some(d) = queue.pop_front() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            if out.len() >= LOCAL_MAX || t0.elapsed().as_millis() > LOCAL_MS { cut = true; break 'walk; }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() && !ft.is_symlink() { queue.push_back(e.path()); } // no junction loops
            let name = e.file_name().to_string_lossy().to_lowercase();
            let hit = |v: &mut Vec<Row>| v.push(row(e.path().to_string_lossy().into_owned(), e.metadata().ok().as_ref()));
            if name.contains(&q) { hit(&mut out); } else if alt != q && other.len() < LOCAL_MAX && name.contains(&alt) { hit(&mut other); }
        }
    }
    if out.is_empty() && !other.is_empty() { (other, cut, true) } else { (out, cut, false) }
}

/// Drops all thumbnails and invalidates in-flight ones; call whenever the rows are replaced.
fn reset_thumbs() {
    GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let himl = ST.with_borrow(|st| st.himl);
    unsafe { ImageList_Remove(himl as _, -1) };
}

/// Bytes under `p`, not following junctions or symlinks (they point elsewhere, often back up the tree); stops when `stale`.
fn tree_size(p: &std::path::Path, stale: &dyn Fn() -> bool) -> u64 {
    const REPARSE: u32 = 0x400; // FILE_ATTRIBUTE_REPARSE_POINT
    let Ok(rd) = fs::read_dir(p) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        if stale() { return n; }
        let Ok(m) = e.metadata() else { continue };
        if m.file_attributes() & REPARSE != 0 { continue; }
        n += if m.is_dir() { tree_size(&e.path(), stale) } else { m.len() };
    }
    n
}

/// Fills the Size column of the folders in `dir` in the background, one folder at a time; a new listing stops it.
/// shortcut: walks with read_dir (no MFT, no cache); a drive root is skipped because that walk is the whole disk.
fn folder_sizes(h: HWND, dir: PathBuf, names: Vec<String>) {
    if desk() || dir.parent().is_none() || names.is_empty() { return; }
    let (era, hw) = (GEN.load(Relaxed), h as usize);
    std::thread::spawn(move || {
        let stale = || GEN.load(Relaxed) != era;
        for name in names {
            let n = tree_size(&dir.join(&name), &stale);
            if stale() { return; }
            unsafe { PostMessageW(hw as HWND, WM_DIRSIZE, Box::into_raw(Box::new((era, name, n))) as usize, 0) };
        }
    });
}

fn reload(h: HWND) { load(h, cur_dir()); }

/// (list, current dir, full paths of the selected rows)
fn selected() -> (HWND, PathBuf, Vec<PathBuf>) {
    ST.with_borrow(|st| {
        let (mut sel, mut i) = (vec![], -1isize);
        loop {
            i = put(st.list, LVM_GETNEXTITEM, i as usize, LVNI_SELECTED as isize);
            let Some(r) = usize::try_from(i).ok().and_then(|i| st.rows.get(i)) else { break };
            if !r.hdr && r.name != BIN { sel.push(st.dir.join(&r.name)); } // the bin is no file: not deleted, copied or dragged
        }
        (st.list, st.dir.clone(), sel)
    })
}

fn col(list: HWND, i: i32, text: &str, width: i32, right: bool) {
    let mut t = w(text);
    let mut c: LVCOLUMNW = unsafe { std::mem::zeroed() };
    c.mask = LVCF_TEXT | LVCF_WIDTH | LVCF_FMT; c.pszText = t.as_mut_ptr(); c.cx = width;
    c.fmt = if right { LVCFMT_RIGHT } else { LVCFMT_LEFT };
    put(list, LVM_INSERTCOLUMNW, i as usize, &c as *const _ as isize);
}

static BIN_COLS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn col_text(list: HWND, i: i32, text: &str) {
    let mut t = w(text);
    let mut c: LVCOLUMNW = unsafe { std::mem::zeroed() };
    c.mask = LVCF_TEXT;
    c.pszText = t.as_mut_ptr();
    put(list, 0x1060, i as usize, &c as *const _ as isize); // LVM_SETCOLUMNW
}

/// The bin view's columns (name, date deleted, original location, size, type) in place of the folder ones.
fn set_bin_columns(list: HWND, bin: bool) {
    if BIN_COLS.swap(bin, Relaxed) == bin {
        return;
    }
    if bin {
        col_text(list, 1, t!("Дата удаления", "Date deleted", ja: "削除日時", pt: "Data da exclusão", zh: "删除日期"));
        col_text(list, 2, t!("Исходное расположение", "Original location", ja: "元の場所", pt: "Local original", zh: "原始位置"));
        col(list, 4, t!("Тип", "Type", ja: "種類", pt: "Tipo", zh: "类型"), ui::sc(140), false);
    } else {
        put(list, 0x101C, 4, 0); // LVM_DELETECOLUMN
        col_text(list, 1, t!("Дата изменения", "Date modified", ja: "更新日時", pt: "Data de modificação", zh: "修改日期"));
        col_text(list, 2, t!("Тип", "Type", ja: "種類", pt: "Tipo", zh: "类型"));
    }
    unsafe { ui::fit_columns(list) };
}

/// Opens a new tab on the current folder.
fn tab_new() {} // single-window navigation (no tabs)

/// Opens `dir` in a new tab, staying on the current one (middle click on a folder row).
fn tab_open(dir: PathBuf) {
    // no tabs: another start's folder opens in this window
    let list = ST.with_borrow(|st| st.list);
    let h = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetParent(list) };
    if !h.is_null() { load(h, dir); }
}

fn tab_select(h: HWND, i: usize) {
    let dir = ST.with_borrow_mut(|st| { st.active = i; st.tabs[i].clone() });
    load(h, dir);
}

fn tab_close(h: HWND) { let a = ST.with_borrow(|st| st.active); tab_close_at(h, a); }

/// Closes tab `i` (the last one stays). The listing changes only when the active tab was the one closed.
fn tab_close_at(_h: HWND, _i: usize) {} // single window: nothing to close

/// View modes of the list: 0 details, 1 large icons, 2 medium icons, 3 small icons, 4 list, 5 tiles.
/// Persisted in view.txt; This PC keeps its own in view-thispc.txt and defaults to tiles, like Explorer.
static VIEW_MODE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn view_file() -> PathBuf { winrust_common::config_dir().join("view.txt") }
fn thispc_view_file() -> PathBuf { winrust_common::config_dir().join("view-thispc.txt") }
fn apply_view(list: HWND) {
    let mode = VIEW_MODE.load(Relaxed);
    let view = match mode { 1 | 2 => 0usize, 3 => 2, 4 => 3, 5 => 4, _ => 1 }; // LV_VIEW_ICON / SMALLICON / LIST / TILE / DETAILS
    put(list, LVM_SETVIEW, view, 0);
    if mode == 5 {
        // wide tiles like Explorer's This PC: icon left, name and capacity beside it (painted in ui::list_draw)
        #[repr(C)]
        struct TileViewInfo { cb_size: u32, dw_mask: u32, dw_flags: u32, size_tile: [i32; 2], c_lines: i32, rc_label_margin: [i32; 4] }
        let tvi = TileViewInfo { cb_size: size_of::<TileViewInfo>() as u32, dw_mask: 0x1 | 0x2, dw_flags: 0x3, size_tile: [ui::sc(320), ui::sc(88)], c_lines: 2, rc_label_margin: [0; 4] }; // LVTVIM_TILESIZE|COLUMNS, LVTVIF_FIXEDSIZE
        put(list, 0x10A2, 0, &tvi as *const _ as isize); // LVM_SETTILEVIEWINFO
    }
    let spacing = match mode { 1 => (ui::sc(128) as isize) | ((ui::sc(120) as isize) << 16), 2 => (ui::sc(104) as isize) | ((ui::sc(96) as isize) << 16), _ => 0 };
    if spacing != 0 { put(list, 0x1035, 0, spacing); } // LVM_SETICONSPACING
    ui::row_height(list, mode == 0);
    THUMBS.store(mode == 1 || mode == 2, Relaxed);
    ST.with_borrow_mut(|st| st.thumbs = mode == 1 || mode == 2 || mode == 3 || mode == 4); // tiles paint by hand like details
}
fn set_view_mode(mode: usize) {
    VIEW_MODE.store(mode, Relaxed);
    let f = if is_thispc(&cur_dir()) { thispc_view_file() } else { view_file() };
    if let Some(d) = f.parent() { let _ = fs::create_dir_all(d); }
    let _ = fs::write(&f, mode.to_string());
    let list = ST.with_borrow(|st| st.list);
    if !list.is_null() { apply_view(list); }
}
fn init_view(list: HWND) {
    if let Ok(t) = fs::read_to_string(view_file()) { if let Ok(m) = t.trim().parse::<usize>() { if m <= 5 { VIEW_MODE.store(m, Relaxed); } } }
    apply_view(list);
}
fn toggle_view(h: HWND) {
    set_view_mode((VIEW_MODE.load(Relaxed) + 1) % 6);
    reload(h);
}

/// The independent search box takes the edit box (ui.rs); "? terms" typed in the address pill still works.
fn search_focus() {
    unsafe { ui::focus_search() };
}

/// Wallpaper for the desktop window.
mod wall {
    use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*, UI::WindowsAndMessaging::{IMAGE_BITMAP, LR_LOADFROMFILE, LoadImageW}};

    /// The part of a bw x bh picture that "fill" shows on a cw x ch screen: centered, cropped to the screen's aspect.
    /// (x, y, w, h) in the picture.
    pub fn fill_src(bw: i32, bh: i32, cw: i32, ch: i32) -> (i32, i32, i32, i32) {
        let (sw, sh) = if bw as i64 * ch as i64 > bh as i64 * cw as i64 { (bh * cw / ch.max(1), bh) } else { (bw, bw * ch / cw.max(1)) };
        ((bw - sw) / 2, (bh - sh) / 2, sw, sh)
    }

    /// Every monitor's rectangle, relative to the virtual screen's top-left (vx, vy).
    pub fn monitors(vx: i32, vy: i32) -> Vec<RECT> {
        unsafe extern "system" fn each(_: HMONITOR, _: HDC, r: *mut RECT, lp: isize) -> i32 {
            unsafe { (*(lp as *mut Vec<RECT>)).push(*r) };
            1
        }
        let mut v: Vec<RECT> = Vec::new();
        unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each), &mut v as *mut _ as isize) };
        v.iter().map(|r| RECT { left: r.left - vx, top: r.top - vy, right: r.right - vx, bottom: r.bottom - vy }).collect()
    }

    /// The BMP for the whole virtual screen (vx, vy, cw x ch): scaled with "fill" onto each monitor on its own, so a second
    /// monitor of another size or aspect gets a whole picture too. 0 = no wallpaper file.
    pub fn load(vx: i32, vy: i32, cw: i32, ch: i32) -> isize {
        let Ok(base) = std::env::var("LOCALAPPDATA") else { return 0 };
        let path: Vec<u16> = format!(r"{base}\rs-shell\wallpaper.bmp").encode_utf16().chain([0]).collect();
        unsafe {
            let src = LoadImageW(std::ptr::null_mut(), path.as_ptr(), IMAGE_BITMAP, 0, 0, LR_LOADFROMFILE);
            if src.is_null() { return 0; }
            let mut bm: BITMAP = std::mem::zeroed();
            GetObjectW(src, size_of::<BITMAP>() as i32, &mut bm as *mut _ as _);
            let screen = GetDC(std::ptr::null_mut());
            let dst = CreateCompatibleBitmap(screen, cw, ch);
            let (sdc, ddc) = (CreateCompatibleDC(screen), CreateCompatibleDC(screen));
            let (o1, o2) = (SelectObject(sdc, src), SelectObject(ddc, dst));
            PatBlt(ddc, 0, 0, cw, ch, BLACKNESS); // the gaps between monitors of different heights
            SetStretchBltMode(ddc, HALFTONE);
            let mut mons = monitors(vx, vy);
            if mons.is_empty() { mons.push(RECT { left: 0, top: 0, right: cw, bottom: ch }); }
            for m in mons {
                let (mw, mh) = (m.right - m.left, m.bottom - m.top);
                let (sx, sy, sw, sh) = fill_src(bm.bmWidth, bm.bmHeight, mw, mh);
                StretchBlt(ddc, m.left, m.top, mw, mh, sdc, sx, sy, sw, sh, SRCCOPY);
            }
            SelectObject(sdc, o1); SelectObject(ddc, o2);
            DeleteDC(sdc); DeleteDC(ddc); ReleaseDC(std::ptr::null_mut(), screen); DeleteObject(src);
            dst as isize
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn fill_crops_to_the_screen_aspect() {
            assert_eq!(super::fill_src(1920, 1080, 1920, 1080), (0, 0, 1920, 1080));
            assert_eq!(super::fill_src(1920, 1080, 1080, 1080), (420, 0, 1080, 1080)); // square screen: the sides go
            assert_eq!(super::fill_src(1920, 1080, 2560, 1080), (0, 135, 1920, 810)); // ultrawide: top and bottom go
            assert_eq!(super::fill_src(100, 100, 0, 0).2, 100); // no division by zero
        }
    }

    pub fn paint(dc: HDC, bmp: isize, cw: i32, ch: i32) {
        unsafe {
            let m = CreateCompatibleDC(dc);
            let old = SelectObject(m, bmp as _);
            BitBlt(dc, 0, 0, cw, ch, m, 0, 0, SRCCOPY);
            SelectObject(m, old);
            DeleteDC(m);
        }
    }
}

/// Shell integration through COM (windows crate): file operations, context menu, drag and drop.
mod sh {
    use std::{cell::RefCell, ffi::c_void, os::windows::ffi::OsStrExt, path::{Path, PathBuf}};
    use windows::{core::*, Win32::{Foundation::*, System::{Com::*, DataExchange::RegisterClipboardFormatW, Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock}, Ole::*, SystemServices::MODIFIERKEYS_FLAGS}, UI::{Shell::{Common::ITEMIDLIST, *}, WindowsAndMessaging::*}}};

    #[derive(Clone, Copy)]
    pub enum Op { Copy, Move, Delete }

    /// [user Desktop, public Desktop] (the user one may be redirected, e.g. to OneDrive).
    pub fn desktop_dirs() -> Vec<PathBuf> {
        [&FOLDERID_Desktop, &FOLDERID_PublicDesktop].iter().filter_map(|id| unsafe {
            let p = SHGetKnownFolderPath(*id, KF_FLAG_DEFAULT, None).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const c_void));
            s.map(PathBuf::from)
        }).collect()
    }

    /// A known folder where Windows says it is (it may be moved to another drive).
    pub fn known_dir(id: &GUID) -> Option<PathBuf> {
        unsafe {
            let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const c_void));
            s.map(PathBuf::from)
        }
    }

    pub fn init() { unsafe { let _ = OleInitialize(None); } }

    // ---------- phones, cameras and other portable (MTP) devices ----------
    // They are not drives: Windows shows them under This PC through the shell. Their folders get readable paths here
    // ("Portable devices\Nothing Phone\Internal storage\DCIM"), mapped to the shell's own items. Their parsing names do not survive
    // SHCreateItemFromParsingName on some phones: the storage folder then never opened (#319).

    pub const PORTABLE: &str = "Portable devices";

    thread_local! {
        static ITEMS: RefCell<std::collections::HashMap<PathBuf, IShellItem>> = RefCell::new(std::collections::HashMap::new());
    }

    pub fn is_portable(p: &PathBuf) -> bool { p.starts_with(PORTABLE) }

    unsafe fn name_of(it: &IShellItem, sigdn: SIGDN) -> Option<String> {
        unsafe {
            let p = it.GetDisplayName(sigdn).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const c_void));
            s
        }
    }

    /// None when the folder cannot be opened (the device is gone).
    unsafe fn children(parent: &IShellItem) -> Option<Vec<IShellItem>> { unsafe {
        let mut out = vec![];
        let en: IEnumShellItems = parent.BindToHandler(None, &BHID_EnumItems).ok()?;
        loop {
            let mut got = [None];
            let mut n = 0;
            if en.Next(&mut got, Some(&mut n)).is_err() || n == 0 { break; }
            if let Some(it) = got[0].take() { out.push(it); }
        }
        Some(out)
    } }

    /// The devices under This PC that are not drives (no file-system path): phones, cameras, media players.
    pub fn portable_devices() -> Vec<String> {
        unsafe {
            let Ok(pc) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, None) else { return vec![] };
            children(&pc).unwrap_or_default().iter().filter_map(|it| {
                use windows::Win32::System::SystemServices::{SFGAO_FILESYSANCESTOR, SFGAO_FILESYSTEM, SFGAO_FOLDER};
                let a = it.GetAttributes(SFGAO_FOLDER | SFGAO_FILESYSTEM | SFGAO_FILESYSANCESTOR).ok()?.0;
                // drives and known folders carry a file-system path or contain one; a device has neither
                if a & SFGAO_FOLDER.0 == 0 || a & (SFGAO_FILESYSTEM.0 | SFGAO_FILESYSANCESTOR.0) != 0 { return None; }
                let parse = name_of(it, SIGDN_DESKTOPABSOLUTEPARSING)?;
                if !parse.contains(r"\\?\") { return None; } // device paths (\\?\usb#..., \\?\swd#wpdbusenum#...), not shell folders like Network
                let shown = name_of(it, SIGDN_NORMALDISPLAY)?;
                ITEMS.with_borrow_mut(|m| m.insert(PathBuf::from(PORTABLE).join(&shown), it.clone()));
                Some(shown)
            }).collect()
        }
    }

    /// The rows of a portable-device folder: (name, is folder). None when the device is gone.
    pub fn portable_rows(dir: &PathBuf) -> Option<Vec<(String, bool)>> {
        if dir.as_os_str() == PORTABLE {
            return Some(portable_devices().into_iter().map(|n| (n, true)).collect());
        }
        let it = ITEMS.with_borrow(|m| m.get(dir).cloned()).or_else(|| { portable_devices(); ITEMS.with_borrow(|m| m.get(dir).cloned()) })?;
        unsafe {
            Some(children(&it)?.iter().filter_map(|c| {
                let shown = name_of(c, SIGDN_NORMALDISPLAY)?;
                use windows::Win32::System::SystemServices::SFGAO_FOLDER;
                let folder = c.GetAttributes(SFGAO_FOLDER).is_ok_and(|a| a.0 & SFGAO_FOLDER.0 != 0);
                ITEMS.with_borrow_mut(|m| m.insert(dir.join(&shown), c.clone()));
                Some((shown, folder))
            }).collect())
        }
    }

    /// Opens a file on a device with its default app (the shell copies it out first, as Explorer does).
    pub fn open_portable(h: *mut c_void, p: &PathBuf) -> Result<()> {
        let it = ITEMS.with_borrow(|m| m.get(p).cloned()).ok_or(Error::empty())?;
        unsafe {
            let pidl = SHGetIDListFromObject(&it)?;
            let mut ei = SHELLEXECUTEINFOW { cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_IDLIST, hwnd: HWND(h), lpIDList: pidl as *mut c_void, nShow: SW_SHOWNORMAL.0, ..Default::default() };
            let r = ShellExecuteExW(&mut ei);
            CoTaskMemFree(Some(pidl as *const c_void));
            r
        }
    }

    fn wide(p: &PathBuf) -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() }

    /// The shell item of a path: a file, or something on a phone (listed before).
    fn item(p: &PathBuf) -> Result<IShellItem> {
        match ITEMS.with_borrow(|m| m.get(p).cloned()) {
            Some(it) => Ok(it),
            None => unsafe { SHCreateItemFromParsingName(PCWSTR(wide(p).as_ptr()), None) },
        }
    }

    /// Pastes what is on the clipboard but has no path: files copied from a phone (#160).
    pub fn paste_items(h: *mut c_void, to: &PathBuf) -> Result<()> {
        unsafe {
            let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            fo.SetOwnerWindow(HWND(h))?;
            fo.SetOperationFlags(FOF_RENAMEONCOLLISION)?;
            fo.CopyItems(&OleGetClipboard()?, &item(to)?)?;
            fo.PerformOperations()
        }
    }

    /// Copy / move into `to`, or recycle. Must not be called while ST is borrowed (the shell pumps messages).
    pub fn fileop(h: *mut c_void, op: Op, from: &[PathBuf], to: &PathBuf) -> Result<()> {
        unsafe {
            let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            fo.SetOwnerWindow(HWND(h))?;
            fo.SetOperationFlags(if matches!(op, Op::Delete) { FOF_ALLOWUNDO } else { FOF_RENAMEONCOLLISION })?;
            let dest = if matches!(op, Op::Delete) { None } else { Some(item(to)?) };
            for p in from {
                let it = item(p)?;
                match (op, &dest) {
                    (Op::Copy, Some(d)) => fo.CopyItem(&it, d, PCWSTR::null(), None)?,
                    (Op::Move, Some(d)) => fo.MoveItem(&it, d, PCWSTR::null(), None)?,
                    _ => fo.DeleteItem(&it, None)?,
                }
            }
            fo.PerformOperations()
        }
    }

    /// Background thumbnail loader: GetImage for each (era, row, path) asked for, result posted to the main window.
    pub fn start_thumbs(main: isize) -> std::sync::mpsc::Sender<(u32, usize, PathBuf)> {
        let (tx, rx) = std::sync::mpsc::channel::<(u32, usize, PathBuf)>();
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            for (era, row, path) in rx {
                if era != super::GEN.load(std::sync::atomic::Ordering::Relaxed) { continue; }
                let Ok(f) = SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(PCWSTR(wide(&path).as_ptr()), None) else { continue };
                let Ok(bmp) = f.GetImage(SIZE { cx: super::THUMB, cy: super::THUMB }, SIIGBF_BIGGERSIZEOK) else { continue };
                let padded = pad(bmp.0);
                windows_sys::Win32::Graphics::Gdi::DeleteObject(bmp.0 as _);
                if padded.is_null() { continue; }
                let b = Box::new((era, row, padded as isize));
                let _ = PostMessageW(Some(HWND(main as *mut c_void)), super::WM_THUMB, WPARAM(Box::into_raw(b) as usize), LPARAM(0));
            }
        });
        tx
    }

    /// The item's picture, at most `size` on a side, as an HBITMAP the caller deletes. Blocks: for worker threads.
    pub fn image(path: &PathBuf, size: i32) -> Option<isize> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let bmp = SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(PCWSTR(wide(path).as_ptr()), None)
                .and_then(|f| f.GetImage(SIZE { cx: size, cy: size }, SIIGBF_RESIZETOFIT));
            CoUninitialize();
            bmp.ok().map(|b| b.0 as isize)
        }
    }

    /// Centers `src` (any size up to THUMB, 32-bit with alpha) on a transparent THUMB x THUMB bitmap: ImageList_Add needs exact sizes.
    unsafe fn pad(src: *mut c_void) -> *mut c_void {
        use windows_sys::Win32::Graphics::Gdi::*;
        unsafe {
            let t = super::THUMB;
            let mut bm: BITMAP = std::mem::zeroed();
            GetObjectW(src as _, size_of::<BITMAP>() as i32, &mut bm as *mut _ as _);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: t, biHeight: -t, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..std::mem::zeroed() };
            let mut bits = std::ptr::null_mut();
            let dst = CreateDIBSection(std::ptr::null_mut(), &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if dst.is_null() { return std::ptr::null_mut(); }
            let (dc, sdc) = (CreateCompatibleDC(std::ptr::null_mut()), CreateCompatibleDC(std::ptr::null_mut()));
            let (o1, o2) = (SelectObject(dc, dst), SelectObject(sdc, src as _));
            BitBlt(dc, (t - bm.bmWidth) / 2, (t - bm.bmHeight) / 2, bm.bmWidth, bm.bmHeight, sdc, 0, 0, SRCCOPY);
            SelectObject(dc, o1); SelectObject(sdc, o2);
            DeleteDC(dc); DeleteDC(sdc);
            dst
        }
    }

    /// Puts `paths` on the system clipboard like Explorer: the shell's own data object plus the "Preferred DropEffect"
    /// marker (copy or cut), so Ctrl+V works in a real Explorer window and in other file managers.
    pub fn clip_set(h: *mut c_void, paths: &[PathBuf], cut: bool) -> Result<()> {
        unsafe {
            let data: IDataObject = ui(HWND(h), paths)?;
            let fmt = FORMATETC { cfFormat: RegisterClipboardFormatW(w!("Preferred DropEffect")) as u16, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0 as u32, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
            let hg = GlobalAlloc(GMEM_MOVEABLE, 4)?;
            *(GlobalLock(hg) as *mut u32) = if cut { DROPEFFECT_MOVE.0 } else { DROPEFFECT_COPY.0 };
            let _ = GlobalUnlock(hg);
            let med = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: hg }, pUnkForRelease: std::mem::ManuallyDrop::new(None) };
            data.SetData(&fmt, &med, true)?; // the data object owns the memory from here
            OleSetClipboard(&data)
        }
    }

    /// What is on the system clipboard as files: (paths, cut?). None = no files there.
    pub fn clip_get() -> Option<(Vec<PathBuf>, bool)> {
        unsafe {
            let o = OleGetClipboard().ok()?;
            let paths = hdrop_paths(&o).ok().filter(|p| !p.is_empty())?;
            let fmt = FORMATETC { cfFormat: RegisterClipboardFormatW(w!("Preferred DropEffect")) as u16, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0 as u32, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
            let cut = o.GetData(&fmt).ok().is_some_and(|mut m| {
                let p = GlobalLock(m.u.hGlobal) as *const u32;
                let v = if p.is_null() { 0 } else { *p };
                let _ = GlobalUnlock(m.u.hGlobal);
                ReleaseStgMedium(&mut m);
                v & DROPEFFECT_MOVE.0 != 0
            });
            Some((paths, cut))
        }
    }

    pub fn clip_clear() { unsafe { let _ = OleSetClipboard(None); } }

    struct Pidls(Vec<*mut ITEMIDLIST>);
    impl Drop for Pidls { fn drop(&mut self) { for p in &self.0 { unsafe { CoTaskMemFree(Some(*p as *const c_void)) }; } } }

    /// A shell UI object (IContextMenu, IDataObject...) for items that all live in one folder.
    fn ui<T: Interface>(h: HWND, paths: &[PathBuf]) -> Result<T> {
        unsafe {
            let mut abs = Pidls(vec![]);
            for p in paths {
                abs.0.push(SHGetIDListFromObject(&item(p)?)?);
            }
            let parent: IShellFolder = SHBindToParent(abs.0[0], None)?;
            let kids: Vec<*const ITEMIDLIST> = abs.0.iter().map(|&p| ILFindLastID(p) as *const _).collect();
            parent.GetUIObjectOf(h, &kids, None)
        }
    }

    thread_local! { static CM2: RefCell<Option<IContextMenu2>> = const { RefCell::new(None) }; }

    /// Forwards owner-draw / init-popup menu messages so submenus like "Send to" get filled in.
    pub fn menu_msg(m: u32, wp: usize, lp: isize) -> bool {
        CM2.with_borrow(|c| c.as_ref().is_some_and(|c| unsafe { c.HandleMenuMsg(m, WPARAM(wp), LPARAM(lp)).is_ok() }))
    }

    /// Holds the shell's background context menu while our own menu tracks it, so its lazy
    /// submenus (New, Send to, 7-Zip...) are filled on WM_INITMENUPOPUP like the item menu's.
    pub fn set_cm(cm: Option<IContextMenu2>) { CM2.set(cm); }

    /// Holds a background menu's IContextMenu2 (if it has one) for the same forwarding.
    pub fn set_bg_cm(bg: &BgShell) { CM2.set(bg.cm.cast::<IContextMenu2>().ok()); }

    /// One top-level entry of the shell's background menu. `sub` is the shell's submenu handle
    /// (0 = none); command ids live in the 0x1000 range and are invoked through the IContextMenu.
    pub struct BgItem { pub id: i32, pub label: String, pub sep: bool, pub sub: isize, pub disabled: bool }
    pub struct BgShell { pub cm: IContextMenu, pub items: Vec<BgItem> }
    pub const BG_FIRST: u32 = 0x1000;

    /// The real shell background menu for `folder` (WinXShell's GetShellViewContextMenu equivalent:
    /// the folder's own IContextMenu, i.e. its background menu). CreateViewObject is the
    /// documented way to ask for it (GetUIObjectOf with no items does not answer on this
    /// Windows build); it stays as a fallback. None when the shell cannot provide one
    /// (minimal PE): the caller falls back to its own menu. Submenu handles are detached from
    /// the temporary menu, so they survive it and can be attached to our own menu.
    pub fn background(h: HWND, folder: &Path) -> Option<BgShell> {
        use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemCount, GetMenuItemID, GetMenuState, GetMenuStringW, GetSubMenu, RemoveMenu, MF_BYPOSITION, MF_DISABLED, MF_SEPARATOR};
        unsafe {
            let it = item(&folder.to_path_buf()).ok()?;
            let sf: IShellFolder = it.BindToHandler(None, &BHID_SFObject).ok()?;
            let cm: IContextMenu = sf.CreateViewObject(h).or_else(|_| sf.GetUIObjectOf(h, &[], None)).ok()?;
            let menu = CreatePopupMenu().ok()?;
            let shift = windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) < 0; // VK_SHIFT
            if cm.QueryContextMenu(menu, 0, BG_FIRST, 0x7FFF, if shift { CMF_NORMAL | CMF_EXTENDEDVERBS } else { CMF_NORMAL }).is_err() {
                let _ = DestroyMenu(menu);
                return None;
            }
            let n = GetMenuItemCount(Some(menu)).max(0) as u32;
            let mut items = vec![];
            let mut detach: Vec<(u32, isize)> = vec![];
            for i in 0..n {
                let state = GetMenuState(menu, i, MF_BYPOSITION);
                let sub = GetSubMenu(menu, i as i32);
                let mut b = [0u16; 256];
                let ln = GetMenuStringW(menu, i, Some(&mut b), MF_BYPOSITION);
                let label = String::from_utf16_lossy(&b[..ln.max(0) as usize]).replace('&', "");
                if state & MF_SEPARATOR.0 != 0 {
                    items.push(BgItem { id: 0, label: String::new(), sep: true, sub: 0, disabled: false });
                } else if !sub.is_invalid() {
                    detach.push((i, sub.0 as isize));
                    items.push(BgItem { id: -1, label, sep: false, sub: sub.0 as isize, disabled: state & MF_DISABLED.0 != 0 });
                } else {
                    let id = GetMenuItemID(menu, i as i32);
                    if id == 0 { continue; }
                    items.push(BgItem { id: id as i32, label, sep: false, sub: 0, disabled: state & MF_DISABLED.0 != 0 });
                }
            }
            for (pos, _) in detach.iter().rev() { let _ = RemoveMenu(menu, *pos, MF_BYPOSITION); }
            let _ = DestroyMenu(menu);
            Some(BgShell { cm, items })
        }
    }

    impl BgShell {
        /// Runs the picked shell command (top-level or inside one of its submenus).
        pub fn invoke(&self, h: HWND, id: i32) {
            unsafe {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let ci = CMINVOKECOMMANDINFOEX {
                    cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    fMask: CMIC_MASK_PTINVOKE,
                    hwnd: h,
                    lpVerb: PCSTR((id as u32 - BG_FIRST) as usize as *const u8),
                    nShow: SW_SHOWNORMAL.0,
                    ptInvoke: pt,
                    ..Default::default()
                };
                let before = top_windows();
                let _ = self.cm.InvokeCommand(&ci as *const _ as *const CMINVOKECOMMANDINFO);
                keep_on_screen(before);
            }
        }
    }

    /// Which stage of the background-menu lookup fails, for the selftest log: the item, the
    /// folder binding, the context-menu object (both ways), or the QueryContextMenu call.
    pub fn background_diag(h: HWND, folder: &Path) -> &'static str {
        unsafe {
            let Ok(it) = item(&folder.to_path_buf()) else { return "item"; };
            let Ok(sf): Result<IShellFolder> = it.BindToHandler(None, &BHID_SFObject) else { return "bind"; };
            let cm: IContextMenu = match sf.CreateViewObject(h).or_else(|_| sf.GetUIObjectOf(h, &[], None)) {
                Ok(cm) => cm,
                Err(_) => return "contextmenu",
            };
            let Ok(menu) = CreatePopupMenu() else { return "menu"; };
            let shift = windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) < 0;
            let r = cm.QueryContextMenu(menu, 0, BG_FIRST, 0x7FFF, if shift { CMF_NORMAL | CMF_EXTENDEDVERBS } else { CMF_NORMAL });
            let _ = DestroyMenu(menu);
            if r.is_err() { "query" } else { "ok" }
        }
    }

    /// Creates a .lnk at `link` pointing at `target` (IShellLinkW + IPersistFile).
    pub fn create_shortcut(target: &Path, link: &Path) -> bool {
        unsafe {
            let Ok(sl): Result<IShellLinkW> = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) else { return false };
            if sl.SetPath(PCWSTR(wide(&target.to_path_buf()).as_ptr())).is_err() { return false; }
            let Ok(pf) = sl.cast::<IPersistFile>() else { return false };
            pf.Save(PCWSTR(wide(&link.to_path_buf()).as_ptr()), true).is_ok()
        }
    }

    /// The target a .lnk points at, if it can be read.
    pub fn resolve_shortcut(link: &Path) -> Option<PathBuf> {
        unsafe {
            let Ok(sl): Result<IShellLinkW> = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) else { return None };
            let pf = sl.cast::<IPersistFile>().ok()?;
            pf.Load(PCWSTR(wide(&link.to_path_buf()).as_ptr()), STGM_READ).ok()?;
            let mut buf = [0u16; 260];
            let mut fd: windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW = std::mem::zeroed();
            sl.GetPath(&mut buf, &mut fd, 0).ok()?;
            let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let s = String::from_utf16_lossy(&buf[..n]);
            if s.is_empty() { None } else { Some(PathBuf::from(s)) }
        }
    }

    /// The standard file picker, for "New shortcut": the target the user picked, if any.
    pub fn pick_file(h: HWND) -> Option<PathBuf> {
        unsafe {
            let Ok(dlg): Result<IFileOpenDialog> = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL) else { return None };
            if dlg.Show(Some(h)).is_err() { return None; }
            let it = dlg.GetResult().ok()?;
            let p = it.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const c_void));
            s.map(PathBuf::from)
        }
    }

    /// The user's Send To folder as (label, target path) pairs, sorted. Shortcuts stay as .lnk
    /// paths for the caller to resolve; a .DeskLink entry means "create a shortcut on the desktop".
    pub fn sendto_entries() -> Vec<(String, PathBuf)> {
        let Some(appdata) = std::env::var_os("APPDATA") else { return vec![] };
        let dir = PathBuf::from(appdata).join(r"Microsoft\Windows\SendTo");
        let Ok(rd) = std::fs::read_dir(&dir) else { return vec![] };
        let mut out: Vec<(String, PathBuf)> = rd.flatten()
            .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
            .filter_map(|e| {
                let p = e.path();
                if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ini")) { return None; }
                let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned())?;
                Some((stem, p))
            }).collect();
        out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        out
    }

    /// The real shell context menu for `paths`, so 7-Zip/Git/etc. entries show up. `extra` = our own items on top
    /// (ids above the shell's range); returns the one picked, None when the shell handled the pick or nothing was picked.
    /// The name Windows shows for its own "Send to > Compressed (zipped) folder": the stem of the .ZFSendToTarget file in SendTo.
    pub(crate) fn system_zip_name() -> Option<String> {
        let dir = PathBuf::from(std::env::var_os("APPDATA")?).join(r"Microsoft\Windows\SendTo");
        let f = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ZFSendToTarget")))?;
        f.file_stem().map(|s| s.to_string_lossy().into_owned())
    }

    /// Takes Windows' own zip entry out of the menu: our "Compress to ZIP" is the one. (Menus of other zip tools, 7-Zip etc., stay.)
    unsafe fn hide_system_zip(cm: &IContextMenu, menu: HMENU) {
        use windows::Win32::UI::WindowsAndMessaging::{DeleteMenu, GetMenuItemCount, GetMenuStringW, GetSubMenu, MF_BYPOSITION};
        let Some(name) = system_zip_name() else { return };
        // WM_INITMENUPOPUP: the Send to submenu fills itself only when it is opened
        if let Ok(c2) = cm.cast::<IContextMenu2>() { let _ = unsafe { c2.HandleMenuMsg(0x0117, WPARAM(menu.0 as usize), LPARAM(0)) }; }
        unsafe fn strip(m: HMENU, name: &str) { unsafe {
            for i in (0..GetMenuItemCount(Some(m)).max(0)).rev() {
                let mut b = [0u16; 256];
                let n = GetMenuStringW(m, i as u32, Some(&mut b), MF_BYPOSITION);
                if String::from_utf16_lossy(&b[..n.max(0) as usize]).replace('&', "").eq_ignore_ascii_case(name) {
                    let _ = DeleteMenu(m, i as u32, MF_BYPOSITION);
                    continue;
                }
                let sub = GetSubMenu(m, i);
                if !sub.is_invalid() { strip(sub, name); }
            }
        } }
        unsafe { strip(menu, &name) };
    }

    unsafe extern "system" fn collect(h: HWND, lp: LPARAM) -> BOOL {
        unsafe { (*(lp.0 as *mut Vec<isize>)).push(h.0 as isize); }
        TRUE
    }

    pub(crate) fn top_windows() -> Vec<isize> {
        let mut v: Vec<isize> = vec![];
        unsafe { let _ = EnumWindows(Some(collect), LPARAM(&mut v as *mut _ as isize)); }
        v
    }

    /// Dialogs the shell opens for a command ("Open with" > choose another app, Properties) can land partly off screen on some
    /// setups. For a few seconds after the command, any new window that sticks out of its monitor is moved back inside.
    pub(crate) fn keep_on_screen(before: Vec<isize>) {
        std::thread::spawn(move || unsafe {
            for _ in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(150));
                for h in top_windows().into_iter().filter(|h| !before.contains(h)) {
                    let h = HWND(h as *mut c_void);
                    let mut r = RECT::default();
                    if !IsWindowVisible(h).as_bool() || IsZoomed(h).as_bool() || GetWindowRect(h, &mut r).is_err() || r.right <= r.left { continue; }
                    let mut mi = windows::Win32::Graphics::Gdi::MONITORINFO { cbSize: size_of::<windows::Win32::Graphics::Gdi::MONITORINFO>() as u32, ..Default::default() };
                    let mon = windows::Win32::Graphics::Gdi::MonitorFromWindow(h, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST);
                    if !windows::Win32::Graphics::Gdi::GetMonitorInfoW(mon, &mut mi).as_bool() { continue; }
                    let a = mi.rcWork;
                    if r.right - r.left > a.right - a.left || r.bottom - r.top > a.bottom - a.top { continue; } // maximized-like: not a stray dialog
                    let x = r.left.min(a.right - (r.right - r.left)).max(a.left);
                    let y = r.top.min(a.bottom - (r.bottom - r.top)).max(a.top);
                    if (x, y) != (r.left, r.top) {
                        let _ = SetWindowPos(h, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                }
            }
        });
    }

    pub fn show(h: *mut c_void, paths: &[PathBuf], extra: &[(u32, &str)]) -> Result<Option<u32>> {
        unsafe {
            let hwnd = HWND(h);
            let cm: IContextMenu = ui(hwnd, paths)?;
            let menu = CreatePopupMenu()?;
            // Shift: the extended verbs like in Explorer, "Copy as path" among them (#239)
            let shift = windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) < 0; // VK_SHIFT
            cm.QueryContextMenu(menu, 0, 1, 0x7FFF, if shift { CMF_NORMAL | CMF_EXTENDEDVERBS } else { CMF_NORMAL }).ok()?;
            hide_system_zip(&cm, menu);
            if !extra.is_empty() {
                let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null());
                for (id, text) in extra.iter().rev() {
                    let t: Vec<u16> = text.encode_utf16().chain([0]).collect();
                    let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_STRING, *id as usize, PCWSTR(t.as_ptr()));
                }
            }
            CM2.set(cm.cast::<IContextMenu2>().ok());
            let mut pt = POINT::default();
            GetCursorPos(&mut pt)?;
            let id = TrackPopupMenuEx(menu, TPM_RETURNCMD.0 | TPM_RIGHTBUTTON.0, pt.x, pt.y, hwnd, None).0;
            CM2.set(None);
            if extra.iter().any(|e| e.0 as i32 == id) {
                DestroyMenu(menu)?;
                return Ok(Some(id as u32));
            }
            if id > 0 {
                // ptInvoke: without it dialogs the shell opens ("Open with" > choose another app) land off screen
                let ci = CMINVOKECOMMANDINFOEX {
                    cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    fMask: CMIC_MASK_PTINVOKE,
                    hwnd,
                    lpVerb: PCSTR((id - 1) as usize as *const u8),
                    nShow: SW_SHOWNORMAL.0,
                    ptInvoke: pt,
                    ..Default::default()
                };
                let before = top_windows();
                cm.InvokeCommand(&ci as *const _ as *const CMINVOKECOMMANDINFO)?;
                keep_on_screen(before);
            }
            DestroyMenu(menu)?;
            Ok(None)
        }
    }

    /// The shell menu's labels (with submenus), for the menu selftest log.
    pub fn menu_dump(paths: &[PathBuf]) -> Vec<String> {
        use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemCount, GetMenuItemID, GetMenuStringW, GetSubMenu, MF_BYPOSITION};
        fn walk(m: HMENU, depth: usize, out: &mut Vec<String>) {
            unsafe {
                for i in 0..GetMenuItemCount(Some(m)).max(0) as u32 {
                    let mut b = [0u16; 256];
                    let n = GetMenuStringW(m, i, Some(&mut b), MF_BYPOSITION);
                    out.push(format!("{}{} (id {})", "  ".repeat(depth), String::from_utf16_lossy(&b[..n.max(0) as usize]), GetMenuItemID(m, i as i32)));
                    let sub = GetSubMenu(m, i as i32);
                    if !sub.is_invalid() { walk(sub, depth + 1, out); }
                }
            }
        }
        let mut out = vec![];
        unsafe {
            let cm: IContextMenu = ui(HWND::default(), paths).unwrap();
            let menu = CreatePopupMenu().unwrap();
            cm.QueryContextMenu(menu, 0, 1, 0x7FFF, CMF_NORMAL).ok().unwrap();
            hide_system_zip(&cm, menu);
            walk(menu, 0, &mut out);
        }
        out
    }

    /// Starts an OLE drag of `paths` (blocks until dropped).
    pub fn drag(h: *mut c_void, paths: &[PathBuf]) -> Result<()> {
        unsafe {
            let hwnd = HWND(h);
            let data: IDataObject = ui(hwnd, paths)?;
            SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK)?;
            Ok(())
        }
    }

    fn hdrop_paths(o: &IDataObject) -> Result<Vec<PathBuf>> {
        unsafe {
            let fmt = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0 as u32, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
            let mut med = o.GetData(&fmt)?;
            let hd = HDROP(med.u.hGlobal.0);
            let mut out = vec![];
            for i in 0..DragQueryFileW(hd, u32::MAX, None) {
                let mut buf = vec![0u16; DragQueryFileW(hd, i, None) as usize + 1];
                let n = DragQueryFileW(hd, i, Some(&mut buf)) as usize;
                out.push(PathBuf::from(String::from_utf16_lossy(&buf[..n])));
            }
            ReleaseStgMedium(&mut med);
            Ok(out)
        }
    }

    #[implement(IDropTarget)]
    struct DropT { main: isize, own: isize, dragged: std::cell::RefCell<Vec<PathBuf>>, lit: std::cell::Cell<isize> }


    /// Same drive moves, another drive copies, Ctrl forces a copy, like Explorer.
    fn copies(k: MODIFIERKEYS_FLAGS, from: Option<&PathBuf>, to: &std::path::Path) -> bool {
        k.0 & 8 != 0 || from.and_then(|p| p.components().next()) != to.components().next() // 8 = MK_CONTROL
    }

    /// What a drop onto `to` really has to do: nothing for a folder onto itself, or a move into the folder it is in.
    pub(super) fn to_do(paths: Vec<PathBuf>, to: &std::path::Path, copy: bool) -> Vec<PathBuf> {
        paths.into_iter().filter(|p| p != to && (copy || p.parent() != Some(to))).collect()
    }

    impl DropT {
        /// The folder a drop at screen point `pt` goes into, lighting what the pointer is over (#187): a folder of the
        /// left pane, a folder row (or desktop icon), else the folder shown.
        fn target(&self, pt: &POINTL) -> Option<PathBuf> {
            use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::ScreenToClient};
            let mut p = POINT { x: pt.x, y: pt.y };
            let nav = super::ui::nav_window();
            if self.own == nav {
                unsafe { ScreenToClient(nav as _, &mut p) };
                let hit = super::ui::nav_at(p.y);
                super::ui::nav_hot(hit.as_ref().map_or(-1, |h| h.0 as i32));
                return hit.map(|h| h.1);
            }
            let list = super::ST.with_borrow(|st| st.list);
            unsafe { ScreenToClient(list, &mut p) };
            let mut ht: super::LVHITTESTINFO = unsafe { std::mem::zeroed() };
            ht.pt = p;
            let i = super::put(list, super::LVM_HITTEST, 0, &mut ht as *mut _ as isize);
            let row = super::ST.with_borrow(|st| usize::try_from(i).ok().and_then(|i| st.rows.get(i)).filter(|r| (r.dir || r.name == super::BIN) && !r.hdr).map(|r| st.dir.join(&r.name)));
            // a folder that is being dragged is no target for itself
            let row = row.filter(|t| !self.dragged.borrow().contains(t));
            self.light(if row.is_some() { i } else { -1 });
            if super::in_zip() { return None; } // nothing can be dropped into an archive
            Some(row.unwrap_or_else(super::cur_dir))
        }

        fn light(&self, i: isize) {
            let old = self.lit.replace(i);
            if old == i { return; }
            let list = super::ST.with_borrow(|st| st.list);
            for (row, state) in [(old, 0), (i, super::LVIS_DROPHILITED)] {
                if row < 0 { continue; }
                let mut it: super::LVITEMW = unsafe { std::mem::zeroed() };
                it.stateMask = super::LVIS_DROPHILITED;
                it.state = state;
                super::put(list, super::LVM_SETITEMSTATE, row as usize, &it as *const _ as isize);
                super::put(list, super::LVM_REDRAWITEMS, row as usize, row);
            }
        }

        fn unlight(&self) {
            if self.own == super::ui::nav_window() { super::ui::nav_hot(-1); } else { self.light(-1); }
        }

        unsafe fn offer(&self, k: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) {
            let to = self.target(pt);
            unsafe {
                *e = match to {
                    None => DROPEFFECT_NONE,
                    Some(to) if super::is_bin(&to) => DROPEFFECT_MOVE,
                    Some(to) if copies(k, self.dragged.borrow().first(), &to) => DROPEFFECT_COPY,
                    Some(_) => DROPEFFECT_MOVE,
                }
            };
        }
    }

    impl IDropTarget_Impl for DropT_Impl {
        fn DragEnter(&self, o: Ref<'_, IDataObject>, k: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
            *self.dragged.borrow_mut() = o.ok().and_then(hdrop_paths).unwrap_or_default();
            unsafe { self.offer(k, pt, e) };
            Ok(())
        }
        fn DragOver(&self, k: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
            unsafe { self.offer(k, pt, e) };
            Ok(())
        }
        fn DragLeave(&self) -> Result<()> {
            self.unlight();
            Ok(())
        }
        fn Drop(&self, o: Ref<'_, IDataObject>, k: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
            let to = self.target(pt);
            self.unlight();
            if super::desk::dragging() {
                // desktop icons dropped back on the desktop: a move of the icons, not of the files (the dragger finishes it)
                super::desk::dropped_here((pt.x, pt.y));
                unsafe { *e = DROPEFFECT_NONE };
                return Ok(());
            }
            let Some(to) = to else {
                unsafe { *e = DROPEFFECT_NONE };
                return Ok(());
            };
            let paths = hdrop_paths(o.ok()?)?;
            if super::is_bin(&to) {
                // onto the Recycle Bin icon: into the bin, undoable, like Explorer
                unsafe { *e = DROPEFFECT_MOVE };
                let _ = fileop(self.main as *mut c_void, Op::Delete, &paths, &to);
                unsafe { let _ = PostMessageW(Some(HWND(self.main as *mut c_void)), super::WM_APP, WPARAM(0), LPARAM(0)); }
                return Ok(());
            }
            if paths.iter().all(|p| super::recycle::bin_item(p).is_some()) {
                unsafe { *e = DROPEFFECT_NONE }; // done here: the source must not delete anything
                let failed = paths.iter().filter(|p| super::recycle::restore_into(p, &to).is_err()).count();
                unsafe { let _ = PostMessageW(Some(HWND(self.main as *mut c_void)), super::WM_APP, WPARAM(0), LPARAM(0)); }
                return if failed == 0 { Ok(()) } else { Err(E_FAIL.into()) };
            }
            let copy = copies(k, paths.first(), &to);
            let paths = to_do(paths, &to, copy);
            if paths.is_empty() {
                unsafe { *e = DROPEFFECT_NONE };
                return Ok(());
            }
            unsafe { *e = if copy { DROPEFFECT_COPY } else { DROPEFFECT_MOVE } };
            let _ = fileop(self.main as *mut c_void, if copy { Op::Copy } else { Op::Move }, &paths, &to);
            unsafe { let _ = PostMessageW(Some(HWND(self.main as *mut c_void)), super::WM_APP, WPARAM(0), LPARAM(0)); }
            Ok(())
        }
    }

    pub fn register_drop(list: *mut c_void, main: isize) -> Result<()> {
        let t: IDropTarget = DropT { main, own: list as isize, dragged: Default::default(), lit: std::cell::Cell::new(-1) }.into();
        unsafe { RegisterDragDrop(HWND(list), &t) }
    }

    #[cfg(test)]
    mod drop_tests {
        use std::path::PathBuf;

        #[test]
        fn a_drop_that_changes_nothing_is_skipped() {
            let p = |s: &str| PathBuf::from(s);
            let to = p(r"C:\a");
            let list = || vec![p(r"C:\a"), p(r"C:\a\x.txt"), p(r"C:\b\y.txt")];
            assert_eq!(super::to_do(list(), &to, false), [p(r"C:\b\y.txt")]);
            assert_eq!(super::to_do(list(), &to, true), [p(r"C:\a\x.txt"), p(r"C:\b\y.txt")]); // Ctrl: a copy next to it
        }
    }
}


/// The desktop's own logic: icons stay where the user puts them (positions saved per name), dropping one onto a folder
/// icon moves it into the folder, and a host window for Wallpaper Engine (it draws behind the icons).
mod desk {
    #![allow(unsafe_op_in_unsafe_fn)]
    use super::*;
    use std::{cell::Cell, collections::{HashMap, HashSet}};
    use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, HDC, ScreenToClient};

    pub const SPAWN_WORKERW: u32 = 0x052C; // what wallpaper apps send to "Progman" to get a window behind the icons
    const KEY: u32 = 0x0001_0001; // rgb(1, 0, 1): the list's background colour, made see-through while a live wallpaper runs

    thread_local! {
        static DRAG_FROM: Cell<Option<(i32, i32)>> = const { Cell::new(None) }; // our own icon drag: where it started (list coords)
        static DROP_AT: Cell<Option<(i32, i32)>> = const { Cell::new(None) }; // ...and where it was dropped (screen coords)
        static WORKERW: Cell<isize> = const { Cell::new(0) };
        static LIVE: Cell<bool> = const { Cell::new(false) }; // a live wallpaper is running in WORKERW
    }

    /// The live-wallpaper window follows the desktop's size (monitors added, removed or resized).
    pub unsafe fn size_workerw(cw: i32, ch: i32) {
        let ww = WORKERW.get() as HWND;
        if !ww.is_null() && IsWindow(ww) != 0 {
            MoveWindow(ww, 0, 0, cw, ch, 1);
        }
    }

    pub fn pos_file() -> PathBuf {
        winrust_common::data_dir().join("explorer").join("desktop-icons.txt")
    }

    /// Saved icon positions: name -> (x, y), from the top left of the primary monitor's icon area.
    fn saved() -> HashMap<String, (i32, i32)> {
        fs::read_to_string(pos_file()).unwrap_or_default().lines().filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.to_string()))
        }).map(|(x, y, n): (i32, i32, String)| (n, (x, y))).collect()
    }

    fn names() -> Vec<String> { ST.with_borrow(|st| st.rows.iter().map(|r| r.name.clone()).collect()) }

    /// Where the primary monitor's icon area starts in list pixels. Positions are relative to it, so a monitor plugged in on
    /// the left or a bar on top does not shift the saved icons.
    fn origin() -> (i32, i32) {
        let (vx, vy, ..) = virt();
        (-vx + desk_sides().0, -vy + desk_top())
    }

    fn pos(list: HWND, i: usize) -> (i32, i32) {
        let mut p = POINT { x: 0, y: 0 };
        put(list, LVM_GETITEMPOSITION, i, &mut p as *mut _ as isize);
        let o = origin();
        (p.x - o.0, p.y - o.1)
    }

    fn set_pos(list: HWND, i: usize, (x, y): (i32, i32)) {
        let o = origin();
        let p = POINT { x: x + o.0, y: y + o.1 };
        put(list, LVM_SETITEMPOSITION32, i, &p as *const _ as isize);
    }

    /// Writes every icon's position (after a move or a fresh layout).
    pub fn save(list: HWND) {
        let lines: String = names().iter().enumerate().map(|(i, n)| { let (x, y) = pos(list, i); format!("{x}\t{y}\t{n}\n") }).collect();
        let f = pos_file();
        let _ = fs::create_dir_all(f.parent().unwrap_or(&f));
        let _ = fs::write(f, lines);
    }

    /// The work area of the monitor at `m`; both in desktop window coordinates, (vx, vy) = the virtual screen's corner.
    fn work_area(m: RECT, (vx, vy): (i32, i32)) -> RECT {
        use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect};
        let screen = RECT { left: m.left + vx, top: m.top + vy, right: m.right + vx, bottom: m.bottom + vy };
        let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if unsafe { GetMonitorInfoW(MonitorFromRect(&screen, MONITOR_DEFAULTTONEAREST), &mut mi) } == 0 { return m; }
        let r = mi.rcWork;
        RECT { left: r.left - vx, top: r.top - vy, right: r.right - vx, bottom: r.bottom - vy }
    }

    /// The icon grid: cell size, and the cells that lie wholly on a monitor, in the order new icons take them.
    struct Grid { cx: i32, cy: i32, cells: Vec<(i32, i32)> }

    impl Grid {
        fn of(list: HWND) -> Grid {
            let s = put(list, LVM_GETITEMSPACING, 0, 0) as u32;
            let (cx, cy) = (((s & 0xFFFF) as i32).max(1), ((s >> 16) as i32).max(1));
            let (vx, vy, ..) = virt();
            let o = origin();
            let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
            // the primary monitor first, without the bar's strips; of the others their work area (topbar has a bar there too)
            let (l, r) = desk_sides();
            let mut areas = vec![(0, 0, sw - l - r, sh - desk_top() - desk_bottom())];
            areas.extend(super::wall::monitors(vx, vy).iter().filter(|m| (m.left, m.top) != (-vx, -vy)).map(|m| {
                let w = work_area(*m, (vx, vy));
                (w.left - o.0, w.top - o.1, w.right - o.0, w.bottom - o.1)
            }));
            Grid::new(cx, cy, &areas)
        }
        /// `areas`: (left, top, right, bottom), the primary one first.
        fn new(cx: i32, cy: i32, areas: &[(i32, i32, i32, i32)]) -> Grid {
            let mut cells = vec![];
            for &(l, t, r, b) in areas {
                for c in (l + cx - 1).div_euclid(cx)..r.div_euclid(cx) {
                    cells.extend(((t + cy - 1).div_euclid(cy)..b.div_euclid(cy)).map(|row| (c, row)));
                }
            }
            Grid { cx, cy, cells }
        }
        fn nearest(&self, (x, y): (i32, i32)) -> (i32, i32) { ((x + self.cx / 2).div_euclid(self.cx), (y + self.cy / 2).div_euclid(self.cy)) }
        /// Nearest cell to a position; None if it is on no monitor (one was unplugged or got smaller).
        fn cell(&self, p: (i32, i32)) -> Option<(i32, i32)> {
            Some(self.nearest(p)).filter(|c| self.cells.contains(c))
        }
        fn at(&self, (c, r): (i32, i32)) -> (i32, i32) { (c * self.cx, r * self.cy) }
        /// Free cell nearest to `want`; with no wish the first free one going down the columns, like Windows.
        fn free(&self, taken: &HashSet<(i32, i32)>, want: Option<(i32, i32)>) -> (i32, i32) {
            let mut all = self.cells.iter().copied().filter(|c| !taken.contains(c));
            match want {
                Some((wc, wr)) => all.min_by_key(|&(c, r)| (c - wc).pow(2) + (r - wr).pow(2)),
                None => all.next(),
            }
            .unwrap_or((0, 0))
        }
    }

    /// Fills the (non-virtual) desktop list with `n` rows and puts every icon on its saved cell, new ones on free cells.
    pub fn fill(list: HWND, n: usize) {
        for i in 0..n {
            let mut it: LVITEMW = unsafe { std::mem::zeroed() };
            it.mask = LVIF_TEXT | LVIF_IMAGE;
            it.iItem = i as i32;
            it.pszText = usize::MAX as *mut u16; // LPSTR_TEXTCALLBACKW: text and icon come from LVN_GETDISPINFO
            it.iImage = -1; // I_IMAGECALLBACK
            put(list, LVM_INSERTITEMW, 0, &it as *const _ as isize);
        }
        relayout(list);
    }

    pub fn relayout(list: HWND) {
        let names = names();
        // not filled yet: saving now would wipe the saved positions
        if names.is_empty() || put(list, LVM_GETITEMCOUNT, 0, 0) as usize != names.len() { return; }
        let (g, old) = (Grid::of(list), saved());
        let mut taken = HashSet::new();
        let mut later = vec![];
        for (i, name) in names.iter().enumerate() {
            match old.get(name).and_then(|&p| g.cell(p)).filter(|c| !taken.contains(c)) {
                Some(c) => { taken.insert(c); set_pos(list, i, g.at(c)); }
                None => later.push(i),
            }
        }
        // a screen not settled yet (boot) must not overwrite the saved layout (#288)
        let only_new = !later.is_empty() && later.iter().all(|&i| !old.contains_key(&names[i]));
        for i in later {
            let c = g.free(&taken, None);
            taken.insert(c);
            set_pos(list, i, g.at(c));
        }
        if only_new { save(list); }
    }

    // ---------- moving icons ----------

    /// Our own drag of desktop icons starts (`from` in list coordinates).
    pub fn drag_start(from: (i32, i32)) { DRAG_FROM.set(Some(from)); DROP_AT.set(None); }
    /// Moves icons that OLE cannot drag: waits for the button, then places them.
    pub fn drag_icon(h: HWND, list: HWND) {
        unsafe {
            SetCapture(h as _);
            let mut m: MSG = std::mem::zeroed();
            while GetCapture() == h as _ && GetMessageW(&mut m, 0 as _, 0, 0) > 0 {
                if m.message == WM_LBUTTONUP { break; }
                DispatchMessageW(&m);
            }
            ReleaseCapture();
        }
        drag_end(h, list);
    }
    pub fn dragging() -> bool { DRAG_FROM.get().is_some() }
    /// Called by the drop target: the drag ended on the desktop itself at screen point `at`.
    pub fn dropped_here(at: (i32, i32)) { DROP_AT.set(Some(at)); }

    /// After the drag: on a folder icon (not one of the dragged) the selection moves into that folder; anywhere else the
    /// icons move by the drag distance, snapped to the grid, each to the nearest free cell. true = handled here.
    pub fn drag_end(h: HWND, list: HWND) -> bool {
        let Some(from) = DRAG_FROM.take() else { return false };
        // normally our drop target recorded where it ended; over a live wallpaper OLE never reaches it (the wallpaper window of
        // another process is under the pointer), so then: the pointer is over our desktop window = the drop was on the desktop
        let at = DROP_AT.take().or_else(|| unsafe {
            let mut c = POINT { x: 0, y: 0 };
            GetCursorPos(&mut c);
            (GetAncestor(WindowFromPoint(c), GA_ROOT) == h).then_some((c.x, c.y))
        });
        let Some(at) = at else { return false };
        let mut pt = POINT { x: at.0, y: at.1 };
        unsafe { ScreenToClient(list, &mut pt) };
        let (_, dir, paths) = selected();
        let mut sel = vec![];
        let mut i = -1isize;
        loop {
            i = put(list, LVM_GETNEXTITEM, i as usize, LVNI_SELECTED as isize);
            if i < 0 { break; }
            sel.push(i as usize);
        }
        // onto a folder icon
        let mut ht: LVHITTESTINFO = unsafe { std::mem::zeroed() };
        ht.pt = pt;
        let tgt = put(list, LVM_HITTEST, 0, &mut ht as *mut _ as isize);
        if tgt >= 0 && !sel.contains(&(tgt as usize)) {
            let target = ST.with_borrow(|st| st.rows.get(tgt as usize).filter(|r| r.dir || r.name == BIN).map(|r| st.dir.join(&r.name)));
            if let Some(t) = target.filter(|_| !paths.is_empty()) {
                let op = if is_bin(&t) { sh::Op::Delete } else { sh::Op::Move }; // onto the Recycle Bin icon: into the bin
                let _ = sh::fileop(h as _, op, &paths, &t);
                let _ = dir;
                unsafe { PostMessageW(h, WM_APP, 0, 0) }; // reload: the moved icons are gone from here
                return true;
            }
        }
        let g = Grid::of(list);
        let n = put(list, LVM_GETITEMCOUNT, 0, 0).max(0) as usize;
        let mut taken: HashSet<(i32, i32)> = (0..n).filter(|i| !sel.contains(i)).filter_map(|i| g.cell(pos(list, i))).collect();
        let (dx, dy) = (pt.x - from.0, pt.y - from.1);
        for &i in &sel {
            let (x, y) = pos(list, i);
            // taken, or off every monitor: the nearest free cell
            let c = g.cell((x + dx, y + dy)).filter(|c| !taken.contains(c)).unwrap_or_else(|| g.free(&taken, Some(g.nearest((x + dx, y + dy)))));
            taken.insert(c);
            set_pos(list, i, g.at(c));
        }
        save(list);
        true
    }

    // ---------- Wallpaper Engine (and other live wallpapers) ----------
    //
    // They look for the "Progman" window (that is our desktop's class), send it 0x052C and put their window into the
    // "WorkerW" that appears: Windows 11 24H2 has it as a child of Progman, under the icons. Ours is the same, and while it
    // holds a wallpaper the icon list turns see-through (colour key) so the wallpaper shows between the icons.

    pub unsafe fn spawn_workerw(h: HWND) {
        if WORKERW.get() != 0 && IsWindow(WORKERW.get() as HWND) != 0 { return; }
        let mut r: RECT = std::mem::zeroed();
        GetClientRect(h, &mut r);
        let ww = CreateWindowExW(0, w("WorkerW").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE, 0, 0, r.right, r.bottom, h, 0 as _, GetModuleHandleW(ptr::null()), ptr::null());
        SetWindowPos(ww, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); // under the icon list
        WORKERW.set(ww as isize);
    }

    /// Every couple of seconds: a wallpaper window inside WorkerW = live mode on, none = back to the picture.
    pub unsafe fn check_live(list: HWND) {
        let ww = WORKERW.get() as HWND;
        let live = !ww.is_null() && IsWindow(ww) != 0 && !GetWindow(ww, GW_CHILD).is_null();
        if live == LIVE.replace(live) { return; }
        // the list stays "transparent" (its background is what the desktop paints: the key colour while live, see erase()),
        // so it keeps drawing the label shadows; the colour key then cuts the background out
        let ex = GetWindowLongPtrW(list, GWL_EXSTYLE);
        if live {
            SetWindowLongPtrW(list, GWL_EXSTYLE, ex | WS_EX_LAYERED as isize);
            SetLayeredWindowAttributes(list, KEY, 0, LWA_COLORKEY);
        } else {
            SetWindowLongPtrW(list, GWL_EXSTYLE, ex & !(WS_EX_LAYERED as isize));
        }
        InvalidateRect(list, ptr::null(), 1);
    }

    /// The desktop's background: the key colour while a live wallpaper shows through, else the picture. false = none to paint.
    pub unsafe fn erase(dc: HDC, h: HWND) -> bool {
        let (bmp, cw, ch) = WALL.get();
        if LIVE.get() {
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(h, &mut r);
            let b = CreateSolidBrush(KEY);
            FillRect(dc, &r, b);
            DeleteObject(b);
        } else if bmp != 0 {
            wall::paint(dc, bmp, cw, ch);
        } else {
            return false;
        }
        true
    }

    /// WorkerW without a wallpaper in it shows the picture wallpaper, like the desktop behind it.
    pub unsafe extern "system" fn workerw_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if m == WM_ERASEBKGND {
            let (bmp, cw, ch) = WALL.get();
            if bmp != 0 { wall::paint(wp as _, bmp, cw, ch); } else { let mut r: RECT = std::mem::zeroed(); GetClientRect(h, &mut r); FillRect(wp as _, &r, windows_sys::Win32::Graphics::Gdi::GetSysColorBrush(1) as _); }
            return 1;
        }
        DefWindowProcW(h, m, wp, lp)
    }

    #[cfg(test)]
    mod tests {
        use super::Grid;
        use std::collections::HashSet;

        #[test]
        fn grid_cells() {
            let g = Grid::new(100, 90, &[(0, 0, 500, 360)]);
            assert_eq!(g.cell((0, 0)), Some((0, 0)));
            assert_eq!(g.cell((149, 44)), Some((1, 0))); // rounds to the nearest cell
            assert_eq!(g.cell((900, 0)), None); // off the grid
            let mut taken: HashSet<_> = [(0, 0), (0, 1)].into();
            assert_eq!(g.free(&taken, None), (0, 2)); // down the first column first
            taken.insert((2, 2));
            assert_eq!(g.free(&taken, Some((2, 2))), (1, 2)); // nearest free to the wish (ties: lowest)
        }

        #[test]
        fn grid_spans_monitors() {
            // primary 200x180, one monitor left of it that does not start on a cell edge
            let g = Grid::new(100, 90, &[(0, 0, 200, 180), (-250, 0, -10, 90)]);
            assert_eq!(g.cell((-200, 0)), Some((-2, 0)));
            assert_eq!(g.cell((-300, 0)), None); // that cell would stick out of the left monitor
            assert_eq!(g.cell((200, 0)), None); // right of the primary there is nothing
            let mut taken = HashSet::new();
            for want in [(0, 0), (0, 1), (1, 0), (1, 1), (-2, 0)] {
                assert_eq!(g.free(&taken, None), want); // the primary fills first
                taken.insert(want);
            }
        }
    }
}

/// Trace of the icon drags (%TEMP%\rx-drag.log), to find out where one stops working. Cheap: a few lines per drag.
fn drag_log(s: &str) {
    use std::io::Write;
    let p = std::env::temp_dir().join("rx-drag.log");
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(p) { let _ = writeln!(f, "{s}"); }
}

/// Ctrl+Backspace in an edit box (it arrives as WM_CHAR 0x7F): deletes back to the start of the previous word.
unsafe fn delete_word(h: HWND) {
    unsafe {
        let (mut a, mut b) = (0u32, 0u32);
        SendMessageW(h, EM_GETSEL, &mut a as *mut u32 as usize, &mut b as *mut u32 as isize);
        if a == b {
            let n = GetWindowTextLengthW(h) as usize;
            let mut buf = vec![0u16; n + 1];
            GetWindowTextW(h, buf.as_mut_ptr(), n as i32 + 1);
            let mut i = a as usize;
            while i > 0 && buf[i - 1] == b' ' as u16 { i -= 1; }
            while i > 0 && buf[i - 1] != b' ' as u16 { i -= 1; }
            SendMessageW(h, EM_SETSEL, i, a as isize);
        }
        SendMessageW(h, EM_REPLACESEL, 1, w("").as_ptr() as isize);
    }
}

/// Rename box subclass: only Ctrl+Backspace is ours.
unsafe extern "system" fn label_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if m == WM_CHAR && wp == 0x7F { delete_word(h); return 0; }
        CallWindowProcW(std::mem::transmute::<isize, WNDPROC>(LABEL_OLD.load(std::sync::atomic::Ordering::Relaxed)), h, m, wp, lp)
    }
}

/// Address bar subclass: Enter / Esc go to the main window, everything else is the normal edit control.
unsafe extern "system" fn edit_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if matches!(wp, 13 | 27) && matches!(m, WM_KEYDOWN | WM_CHAR) {
            if m == WM_KEYDOWN { PostMessageW(GetAncestor(h, GA_ROOT), WM_GO, wp, 0); }
            return 0; // WM_CHAR swallowed so there is no beep
        }
        if m == WM_CHAR && wp == 0x7F { delete_word(h); return 0; }
        CallWindowProcW(std::mem::transmute::<isize, WNDPROC>(EDIT_OLD.load(std::sync::atomic::Ordering::Relaxed)), h, m, wp, lp)
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if m == winrust_common::style::msg() {
            // the topbar switched the WinRust style: take it now (the desktop's list keeps its see-through colours)
            winrust_common::style::reload();
            if desk() { InvalidateRect(h, ptr::null(), 1); } else { ui::restyle(h); }
            return 0;
        }
        if !desk() {
            // Win11 caption: DWM draws it when composition exists (DWM integrated); without DWM we paint
            // it ourselves instead of keeping the classic buttons (style::caption).
            if m == WM_NCPAINT {
                let r = DefWindowProcW(h, m, wp, lp);
                winrust_common::style::caption::paint(h as isize);
                return r;
            }
            if m == WM_NCHITTEST {
                if let Some(r) = winrust_common::style::caption::hit(h as isize, lp) { return r; }
            }
            if matches!(m, WM_NCMOUSEMOVE | WM_NCMOUSELEAVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONUP | WM_NCACTIVATE | WM_SETTEXT | WM_SETICON) {
                if let Some(r) = winrust_common::style::caption::mouse(h as isize, m, wp, lp) { return r; }
            }
        }
        match m {
            WM_CREATE => {
                let inst = GetModuleHandleW(ptr::null());
                // desktop mode has no tab bar / address bar: the null handles are harmless to every SendMessage below
                let (mut tab, mut edit) = (0 as HWND, 0 as HWND);
                if !desk() {
                    ui::dark_title(h);
                    // the chrome (tabs, toolbar, address pill) is one painted window; the address box is a real edit inside its pill
                    tab = CreateWindowExW(0, w("RxChrome").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN, 0, 0, 0, 0, h, 0 as _, inst, ptr::null());
                    ui::nav_init(CreateWindowExW(0, w("RxNav").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE, 0, 0, 0, 0, h, 0 as _, inst, ptr::null()));
                    edit = CreateWindowExW(0, w("EDIT").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32, 0, 0, 0, 0, tab, 0 as _, inst, ptr::null());
                    put(edit, WM_SETFONT, ui::font(14, 400, ui::ui_face()) as usize, 1);
                    EDIT_OLD.store(SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize), std::sync::atomic::Ordering::Relaxed);
                }
                let view = if desk() { LVS_ICON } else { LVS_REPORT };
                let list = CreateWindowExW(0, w("SysListView32").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE | view | if desk() { 0 } else { LVS_OWNERDATA } | LVS_EDITLABELS | LVS_SHOWSELALWAYS | LVS_SHAREIMAGELISTS, 0, 0, 0, 0, h, 0 as _, inst, ptr::null());
                put(list, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize);
                let mut fi: SHFILEINFOW = std::mem::zeroed();
                let il = SHGetFileInfoW(w("C:\\").as_ptr(), 0, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX | SHGFI_SMALLICON);
                put(list, LVM_SETIMAGELIST, LVSIL_SMALL as usize, il as isize);
                if desk() {
                    apply_icon_size(list);
                    // transparent background (the desktop paints it) and shadowed labels, readable on light wallpapers too
                    let ex = LVS_EX_TRANSPARENTBKGND | 0x0080_0000; // LVS_EX_TRANSPARENTSHADOWTEXT
                    put(list, LVM_SETEXTENDEDLISTVIEWSTYLE, ex as usize, ex as isize);
                    for msg in [LVM_SETBKCOLOR, LVM_SETTEXTBKCOLOR] { put(list, msg, 0, CLR_NONE); }
                    put(list, LVM_SETTEXTCOLOR, 0, 0x00FF_FFFF);
                    reload_wall();
                    // grey (not ClearType) smoothing: on a live wallpaper the labels sit on a colour key, where ClearType leaves coloured fringes
                    // like explorer's desktop: wallpaper apps look for a SHELLDLL_DefView under Progman
                    CreateWindowExW(0, w("SHELLDLL_DefView").as_ptr(), ptr::null(), WS_CHILD, 0, 0, 0, 0, h, 0 as _, inst, ptr::null());
                    watch_desktop(h as isize);
                    SetTimer(h, 7, 2000, None); // live wallpaper on / off (desk::check_live)
                } else {
                    let himl = ImageList_Create(THUMB, THUMB, ILC_COLOR32, 64, 64);
                    put(list, LVM_SETIMAGELIST, LVSIL_NORMAL as usize, himl as isize);
                    put(list, LVM_SETICONSPACING, 0, ((THUMB as isize + 34) << 16) | (THUMB as isize + 24));
                    let _ = TX.set(sh::start_thumbs(h as isize));
                    ST.with_borrow_mut(|st| st.himl = himl as isize);
                    // the same columns, in the same order, as Explorer's details view
                    col(list, 0, t!("Имя", "Name", ja: "名前", pt: "Nome", zh: "名称"), ui::sc(360), false);
                    col(list, 1, t!("Дата изменения", "Date modified", ja: "更新日時", pt: "Data de modificação", zh: "修改日期"), ui::sc(160), false);
                    col(list, 2, t!("Тип", "Type", ja: "種類", pt: "Tipo", zh: "类型"), ui::sc(140), false);
                    col(list, 3, t!("Размер", "Size", ja: "サイズ", pt: "Tamanho", zh: "大小"), ui::sc(96), true);
                    ui::style_list(list);
                    if single_click() { put(list, LVM_SETEXTENDEDLISTVIEWSTYLE, LVS_EX_ONECLICKACTIVATE as usize, LVS_EX_ONECLICKACTIVATE as isize); }
                    preview::attach(list);
                }
                ST.with_borrow_mut(|st| { st.list = list; st.tab = tab; st.edit = edit; st.tabs = vec![PathBuf::new()]; });
                if !desk() { init_view(list); }
                if !desk() { ui::place_edit(tab); }
                let _ = sh::register_drop(list as _, h as isize);
                if !desk() { let _ = sh::register_drop(ui::nav_window() as _, h as isize); } // drops onto the left pane's folders
                if desk() && icons_hidden() { ShowWindow(list, SW_HIDE); }
                // live wallpaper: the list is see-through (colour key), so over empty desktop OLE finds the wallpaper window under it,
                // and walks up from there to the desktop window: it must accept the drop too
                if desk() { let _ = sh::register_drop(h as _, h as isize); }
                let (start, pick) = if desk() { (sh::desktop_dirs().into_iter().next().unwrap_or_default(), None) } else { start_target() };
                load(h, start);
                // the list is still 0x0 here, so scrolling to the row now is lost: select it once the window is shown and sized
                if let Some(name) = pick { PostMessageW(h, WM_SELECT, Box::into_raw(Box::new(name)) as usize, 0); }
                if desk() {
                    use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos};
                    let mut dirs: Vec<PathBuf> = [&FOLDERID_Desktop, &FOLDERID_Downloads, &FOLDERID_Documents, &FOLDERID_Pictures, &FOLDERID_Music, &FOLDERID_Videos].iter().filter_map(|id| sh::known_dir(id)).collect();
                    dirs.extend(ui::pins());
                    shellwin::register_resident(&dirs);
                } else {
                    shellwin::navigated(&cur_dir());
                    shellwin::register(h as isize);
                }
                0
            }
            // the bar came, went or changed size (it sets the work area), or the screen changed: the icon list follows
            WM_SETTINGCHANGE | WM_DISPLAYCHANGE if desk() => {
                if m == WM_DISPLAYCHANGE {
                    reload_wall(); // monitors came, went or changed resolution: each one gets its picture again
                    let (vx, vy, vw, vh) = virt();
                    SetWindowPos(h, HWND_BOTTOM, vx, vy, vw, vh, SWP_NOACTIVATE); // WM_SIZE lays out
                    InvalidateRect(h, ptr::null(), 1);
                } else if wp == SPI_SETDESKWALLPAPER as usize {
                    follow_wallpaper(h);
                } else if wp == SPI_SETWORKAREA as usize {
                    place_desk_list(ST.with_borrow(|st| st.list));
                }
                0
            }
            // mouse buttons 4 / 5 (and keyboard media keys) arrive as APPCOMMAND_BROWSER_BACKWARD / _FORWARD
            0x0319 if !desk() && matches!((lp >> 16) & 0x7FF, 1 | 2) => { nav(h, (lp >> 16) & 0x7FF == 1); 1 }
            // the list reports its button downs here: middle click on a folder row opens it in a new tab
            WM_PARENTNOTIFY if !desk() && (wp & 0xFFFF) as u32 == WM_MBUTTONDOWN => {
                let list = ST.with_borrow(|st| st.list);
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                if WindowFromPoint(pt) == list {
                    ScreenToClient(list, &mut pt);
                    let mut ht: LVHITTESTINFO = std::mem::zeroed();
                    ht.pt = pt;
                    let i = put(list, LVM_SUBITEMHITTEST, 0, &mut ht as *mut _ as isize);
                    let dir = ST.with_borrow(|st| usize::try_from(i).ok().and_then(|i| st.rows.get(i)).filter(|r| r.dir && !r.hdr).map(|r| st.dir.join(&r.name)));
                    if let Some(d) = dir { tab_open(d); }
                }
                0
            }
            WM_SIZE => {
                let list = ST.with_borrow(|st| st.list);
                let (cw, ch) = ((lp & 0xFFFF) as i32, ((lp >> 16) & 0xFFFF) as i32);
                if desk() {
                    place_desk_list(list);
                    desk::size_workerw(cw, ch);
                } else {
                    ui::layout_children(cw, ch);
                    InvalidateRect(h, ptr::null(), 0);
                }
                0
            }
            WM_PAINT if !desk() => { ui::paint_status(h); 0 }
            WM_COPYDATA if !desk() => {
                let c = &*(lp as *const windows_sys::Win32::System::DataExchange::COPYDATASTRUCT);
                if c.dwData != TAB_MAGIC || c.lpData.is_null() { return 0; }
                let s: Vec<u16> = std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize).chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
                // later: a slow folder must not hold up the sender
                PostMessageW(h, WM_TAB, Box::into_raw(Box::new(String::from_utf16_lossy(&s))) as usize, 0);
                1
            }
            WM_TAB => {
                let s = Box::from_raw(wp as *mut String);
                if let Some((dir, name)) = parse_tab(s.strip_suffix('\0').unwrap_or(&s)) {
                    tab_new();
                    load(h, dir);
                    if let Some(n) = name { select_row(&n); }
                    if IsIconic(h) != 0 { ShowWindow(h, SW_RESTORE); }
                    SetForegroundWindow(h);
                }
                0
            }
            ui::WM_UI => {
                match wp {
                    1 => { let n = ST.with_borrow(|st| st.tabs.len()); if (lp as usize) < n { tab_select(h, lp as usize); } }
                    2 => tab_close_at(h, lp as usize),
                    3 => tab_new(),
                    4 => nav(h, true),
                    5 => nav(h, false),
                    6 => { if let Some(p) = cur_dir().parent() { load(h, p.to_path_buf()) } }
                    7 => { ui::nav_refresh(); reload(h) }
                    8 => toggle_view(h),
                    9 => search_focus(),
                    10..=14 => {
                        let (list, dir, paths) = selected();
                        match wp {
                            10 | 11 if !paths.is_empty() => match real_paths(&paths) { Ok(p) => { let _ = sh::clip_set(h, &p, wp == 10 && !in_zip()); } Err(e) => warn(h, &e) },
                            12 => { paste(h, &dir); reload(h); }
                            13 if !in_zip() => {
                                let i = put(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                                if i >= 0 { SetFocus(list); put(list, LVM_EDITLABELW, i as usize, 0); }
                            }
                            14 if !paths.is_empty() && !in_zip() => { let _ = sh::fileop(h, sh::Op::Delete, &paths, &dir); reload(h); }
                            _ => {}
                        }
                    }
                    15 => cmd_new_menu(h),
                    16 => cmd_sort_menu(h),
                    17 => cmd_view_menu(h),
                    20 => { if let Some(p) = ui::nav_path(lp as usize) { if is_bin(&p) { activate(h, p, true); } else { load(h, p); } } } // a folder in the left pane
                    23 => bg_menu(h), // the folder menu: a long list leaves no empty spot to right-click (#320)
                    21 => { if let Some(p) = ui::crumb_path(lp as usize) { load(h, p); } } // a part of the path in the address pill
                    22 => { if let Some(p) = ui::nav_path(lp as usize).filter(|p| !sh::is_portable(p)) { let _ = sh::show(h, &[p], &[]); ui::nav_init(ui::nav_wnd()); ui::nav_dirty(); } } // right-click in the left pane: Eject etc.
                    _ => {}
                }
                0
            }
            // WM_DEVICECHANGE: a drive came or went (device tree changed, arrival, removal): the pane lists them (#186)
            0x0219 if !desk() && matches!(wp, 0x0007 | 0x8000 | 0x8004) => { ui::nav_refresh(); 1 }
            WM_ERASEBKGND if desk() && desk::erase(wp as _, h) => 1,
            WM_WINDOWPOSCHANGING if desk() => { // the desktop never rises above other windows
                let wp = &mut *(lp as *mut WINDOWPOS);
                wp.hwndInsertAfter = HWND_BOTTOM;
                wp.flags |= SWP_NOACTIVATE;
                0
            }
            WM_DRAWITEM | WM_MEASUREITEM if menu::message(h, m, lp) => 1,
            WM_INITMENUPOPUP if sh::menu_msg(m, wp, lp) => 0,
            WM_DRAWITEM | WM_MEASUREITEM if sh::menu_msg(m, wp, lp) => 1,
            WM_NOTIFY => {
                let nm = &*(lp as *const NMHDR);
                let list = ST.with_borrow(|st| st.list);
                match nm.code {
                    NM_CUSTOMDRAW if nm.hwndFrom == list && !desk() => return ui::list_draw(lp), // the rows are painted by hand
                    LVN_ITEMCHANGED | LVN_ODSTATECHANGED => ui::status_dirty(h), // selection count in the status line
                    // typing a letter jumps to the next row that starts with it (#81): a virtual list asks us to search
                    LVN_ODFINDITEMW if nm.hwndFrom == list => {
                        let f = &*(lp as *const NMLVFINDITEMW);
                        if f.lvfi.flags & (LVFI_STRING | LVFI_PARTIAL) == 0 || f.lvfi.psz.is_null() { return -1; }
                        let mut n = 0;
                        while *f.lvfi.psz.add(n) != 0 { n += 1; }
                        let q = String::from_utf16_lossy(std::slice::from_raw_parts(f.lvfi.psz, n)).to_lowercase();
                        return ST.with_borrow(|st| {
                            let len = st.rows.len();
                            let start = usize::try_from(f.iStart).unwrap_or(0);
                            (0..len).map(|k| (start + k) % len).find(|&i| !st.rows[i].hdr && st.rows[i].name.to_lowercase().starts_with(&q)).map_or(-1, |i| i as isize)
                        });
                    }
                    LVN_GETDISPINFOW => {
                        let it = &mut (*(lp as *mut NMLVDISPINFOW)).item;
                        // a request that arrives while ST is borrowed is skipped; the list repaints later
                        ST.with(|c| {
                            let Ok(mut st) = c.try_borrow_mut() else { return };
                            let State { dir, rows, thumbs, .. } = &mut *st;
                            let Some(i) = usize::try_from(it.iItem).ok() else { return };
                            let Some(r) = rows.get_mut(i) else { return };
                            if it.mask & 0x0100 != 0 {
                                // LVIF_GROUPID: This PC sections (1 folders, 2 drives); elsewhere no group
                                it.iGroupId = if is_thispc(dir) { if is_drive_root(&r.name) { 2 } else { 1 } } else { -1 };
                            }
                            if it.mask & LVIF_TEXT != 0 && it.cchTextMax > 0 {
                                let s = if r.hdr { if it.iSubItem == 0 { r.name[1..].to_string() } else { String::new() } } else if is_bin(dir) { match it.iSubItem { 0 => shown_name(&r.name, desk()), 1 => date_text(r.time), 2 => bin_item_of(&r.name).and_then(|b| b.orig.parent().map(|p| p.to_string_lossy().into_owned())).unwrap_or_default(), 3 => size_text(r.size), _ => bin_item_of(&r.name).map(|b| type_text(&b.orig.to_string_lossy(), r.dir)).unwrap_or_default() } } else { match it.iSubItem { 0 => shown_name(&r.name, desk()), 1 if is_drive_root(&r.name) => drive_capacity_text(r.size, r.time), 1 => date_text(r.time), 2 => type_text(&r.name, r.dir), _ if r.dir && r.size == 0 => String::new(), _ => size_text(r.size) } };
                                let u: Vec<u16> = s.encode_utf16().take(it.cchTextMax as usize - 1).collect();
                                ptr::copy_nonoverlapping(u.as_ptr(), it.pszText, u.len());
                                *it.pszText.add(u.len()) = 0;
                            }
                            if r.hdr { if it.mask & LVIF_IMAGE != 0 { it.iImage = I_IMAGENONE; } return; }
                            if it.mask & LVIF_IMAGE != 0 && *thumbs {
                                if r.thumb == -2 {
                                    r.thumb = -1;
                                    if let Some(tx) = TX.get() { let _ = tx.send((GEN.load(std::sync::atomic::Ordering::Relaxed), i, dir.join(&r.name))); }
                                }
                                it.iImage = if r.thumb >= 0 { r.thumb } else { I_IMAGENONE };
                            } else if it.mask & LVIF_IMAGE != 0 {
                                let p = bin_item_of(&r.name).map(|b| b.orig).unwrap_or_else(|| dir.join(&r.name));
                                if r.icon < 0 { r.icon = icon_of(&p, r.dir); }
                                it.iImage = if desk() { desktop_icon_for(&r.name, &p, r.icon) } else { r.icon };
                            }
                        });
                    }
                    LVN_ODFINDITEMW if nm.hwndFrom == list => {
                        // typing a name in the list selects the matching row (#130); -1 = no match, the selection stays
                        let f = &*(lp as *const NMLVFINDITEMW);
                        if f.lvfi.flags & LVFI_STRING == 0 || f.lvfi.psz.is_null() { return -1; }
                        let mut n = 0;
                        while *f.lvfi.psz.add(n) != 0 { n += 1; }
                        let typed = String::from_utf16_lossy(std::slice::from_raw_parts(f.lvfi.psz, n));
                        let start = usize::try_from(f.iStart).unwrap_or(0);
                        let hit = ST.with(|c| c.try_borrow().ok().and_then(|st| {
                            find_row(st.rows.len(), start, &typed, |i| st.rows.get(i).filter(|r| !r.hdr).map(|r| shown_name(&r.name, desk())))
                        }));
                        return hit.map_or(-1, |i| i as LRESULT);
                    }
                    LVN_ITEMACTIVATE => {
                        let a = &*(lp as *const NMITEMACTIVATE);
                        // single-click mode: Ctrl / Shift clicks (2 | 4) only extend the selection
                        if !desk() && a.uKeyFlags & 6 != 0 && single_click() { return 0; }
                        let i = a.iItem;
                        let hit = ST.with_borrow(|st| usize::try_from(i).ok().and_then(|i| st.rows.get(i)).filter(|r| !r.hdr).map(|r| (st.dir.join(&r.name), r.dir)));
                        // Desktop rows for This PC / Recycle Bin carry CLSID names: normalize to
                        // the CLSID address itself before activate, or is_thispc/is_bin miss and
                        // the path falls through to open_file -> open_with.
                        if let Some((p, is_dir)) = hit { activate(h, normalize_virtual(&p), is_dir); }
                    }
                    // a double click on empty space (a single one in single-click mode) goes up one folder, like QTTabBar
                    // (#139); not on the desktop
                    NM_CLICK | NM_DBLCLK if nm.hwndFrom == list && !desk() && (*(lp as *const NMITEMACTIVATE)).iItem < 0 && (nm.code == NM_CLICK) == single_click() => {
                        PostMessageW(h, WM_NAV, 4, 0);
                    }
                    NM_RCLICK if nm.hwndFrom == list => {
                        let (_, dir, mut paths) = selected();
                        if paths.is_empty() {
                            // the Recycle Bin row is not a file, so selected() skips it: fall back
                            // to the row actually clicked, so its icon gets a menu instead of the
                            // background one
                            let i = (*(lp as *const NMITEMACTIVATE)).iItem;
                            if i >= 0 {
                                if let Some(p) = ST.with_borrow(|st| usize::try_from(i).ok().and_then(|i| st.rows.get(i)).filter(|r| !r.hdr).map(|r| st.dir.join(&r.name))) {
                                    paths.push(p);
                                }
                            }
                        }
                        if !paths.is_empty() { item_menu(h, &dir, &paths); } else { bg_menu(h); }
                        return 1; // else WM_CONTEXTMENU opens a second menu (#262)
                    }
                    LVN_COLUMNCLICK => {
                        let c = (*(lp as *const NMLISTVIEW)).iSubItem as usize;
                        let asc = if SORT_COL.load(Relaxed) == c { !SORT_ASC.load(Relaxed) } else { true };
                        SORT_COL.store(c, Relaxed);
                        SORT_ASC.store(asc, Relaxed);
                        let n = ST.with_borrow_mut(|st| {
                            st.rows.retain(|r| !r.hdr);
                            sort_rows(&mut st.rows, c, asc);
                            add_headers(&mut st.rows);
                            st.rows.iter_mut().for_each(|r| r.thumb = -2); // rows moved: thumbnails are asked for again
                            st.rows.len()
                        });
                        reset_thumbs();
                        put(list, LVM_REDRAWITEMS, 0, n as isize - 1);
                    }
                    LVN_BEGINDRAG => {
                        let (_, _, paths) = selected();
                        let paths = match real_paths(&paths) { Ok(p) => p, Err(e) => { warn(h, &e); return 0; } }; // out of a zip: real files first
                        drag_log(&format!("BEGINDRAG desk={} selected={}", desk(), paths.len()));
                        if desk() && paths.is_empty() { // only the Recycle Bin: no file for OLE (#261)
                            let p = (*(lp as *const NMLISTVIEW)).ptAction;
                            desk::drag_start((p.x, p.y));
                            desk::drag_icon(h, list);
                        }
                        if !paths.is_empty() {
                            if desk() { let p = (*(lp as *const NMLISTVIEW)).ptAction; desk::drag_start((p.x, p.y)); }
                            let r = sh::drag(h, &paths);
                            drag_log(&format!("drag finished: {r:?}"));
                            // dropped on the desktop itself: the icons were moved (or went into a folder icon), no reload needed
                            let handled = desk() && desk::drag_end(h, list);
                            drag_log(&format!("moved on the desktop: {handled}"));
                            if !handled { reload(h); }
                        }
                    }
                    LVN_KEYDOWN => {
                        let vk = (*(lp as *const NMLVKEYDOWN)).wVKey as u32;
                        let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                        let shift = GetKeyState(0x10) < 0; // VK_SHIFT
                        if desk() && matches!(vk, 0x08 | 0x46 | 0x4D | 0x54 | 0x57 | 0x09 | 0x4C | 0x73) { return 0; } // browsing keys make no sense on the desktop
                        let (list, dir, paths) = selected();
                        match vk {
                            0x08 => if let Some(p) = dir.parent() { load(h, p.to_path_buf()) },
                            0x1B if jobs::busy() => { jobs::cancel(); return 0; } // Esc stops packing / unpacking
                            0x2E if !paths.is_empty() && !in_zip() => { if is_bin(&dir) { bin_purge(h, &paths); } else { let _ = sh::fileop(h, sh::Op::Delete, &paths, &dir); } }
                            // Space: a quick look. Pictures open in photoview, videos / text / anything else in its default app
                            0x20 if !desk() => if let Some(p) = paths.first().filter(|p| p.is_file()) { activate(h, p.clone(), false); },
                            0x71 if !in_zip() => {
                                let i = put(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                                if i >= 0 { put(list, LVM_EDITLABELW, i as usize, 0); }
                                return 0; // a reload would close the box
                            }
                            0x46 if ctrl => { search_focus(); return 0; } // Ctrl+F: the search box
                            0x73 | 0x4C if vk == 0x73 || ctrl => { // F4 / Ctrl+L: address bar (takes the edit box back from search)
                                unsafe { ui::focus_address(&cur_dir()) };
                                return 0;
                            }
                            0x5D if !paths.is_empty() => item_menu(h, &dir, &paths),
                            0x43 | 0x58 if ctrl && !paths.is_empty() => { // from a zip: real files in the temp folder, and only a copy (nothing can be cut out of an archive)
                                match real_paths(&paths) { Ok(p) => { let _ = sh::clip_set(h, &p, vk == 0x58 && !in_zip()); } Err(e) => warn(h, &e) }
                                return 0;
                            }
                            0x41 if ctrl => { // Ctrl+A: select all (state mask LVIS_SELECTED, item -1 = every row)
                                let mut it: LVITEMW = std::mem::zeroed();
                                it.stateMask = LVIS_SELECTED;
                                it.state = LVIS_SELECTED;
                                put(list, LVM_SETITEMSTATE, usize::MAX, &it as *const _ as isize);
                                return 0;
                            }
                            0x56 if ctrl => paste(h, &dir),
                            0x4E if ctrl => {
                                let made = new_entry(&dir, t!("Новая папка", "New folder", ja: "新しいフォルダー", pt: "Nova pasta", zh: "新建文件夹"), true);
                                reload(h);
                                rename_new(made);
                                return 0;
                            }
                            0x48 if ctrl => { let on = !SHOW_HIDDEN.load(Relaxed); SHOW_HIDDEN.store(on, Relaxed); let f = winrust_common::config_dir().join("hidden.txt"); if let Some(d) = f.parent() { let _ = fs::create_dir_all(d); } let _ = fs::write(f, if on { "1" } else { "0" }); } // Ctrl+H: hidden files
                            0x74 => {} // F5: just the reload below
                            0x4D if ctrl => { toggle_view(h); return 0; } // Ctrl+M: details <-> thumbnails
                            0x31..=0x37 if ctrl && shift => { set_view_mode([1, 1, 2, 3, 4, 0, 5][vk as usize - 0x31]); return 0; } // Ctrl+Shift+1..7: Explorer's view shortcuts (1 = extra large, our large; 7 = tiles)
                            0x54 if ctrl => return 0, // no tabs
                            0x57 if ctrl => return 0, // no tabs
                            0x09 if ctrl => return 0, // no tabs
                            _ => return 0,
                        }
                        reload(h);
                    }
                    LVN_BEGINLABELEDITW => {
                        let hdr = ST.with_borrow(|st| usize::try_from((*(lp as *const NMLVDISPINFOW)).item.iItem).ok().and_then(|i| st.rows.get(i)).is_some_and(|r| r.hdr));
                        if hdr || ST.with_borrow(|st| is_bin(&st.dir) || usize::try_from((*(lp as *const NMLVDISPINFOW)).item.iItem).ok().and_then(|i| st.rows.get(i)).is_some_and(|r| r.name == BIN)) { return 1; } // a heading or a bin item cannot be renamed
                        let e = SendMessageW(ST.with_borrow(|st| st.list), LVM_GETEDITCONTROL, 0, 0) as HWND;
                        if e != 0 as HWND { LABEL_OLD.store(SetWindowLongPtrW(e, GWLP_WNDPROC, label_proc as *const () as isize), std::sync::atomic::Ordering::Relaxed); }
                    }
                    LVN_ENDLABELEDITW => {
                        let it = &(*(lp as *const NMLVDISPINFOW)).item;
                        if !it.pszText.is_null() {
                            let new = wstr(it.pszText);
                            // reject separators so a rename can never move the item
                            if !new.is_empty() && !new.contains(['\\', '/', ':']) {
                                ST.with_borrow(|st| if let Some(r) = usize::try_from(it.iItem).ok().and_then(|i| st.rows.get(i)) { let _ = fs::rename(st.dir.join(&r.name), st.dir.join(&new)); });
                                PostMessageW(h, WM_APP, 0, 0); // reload after the edit control is gone
                            }
                        }
                    }
                    _ => {}
                }
                0
            }
            WM_SETFOCUS => { SetFocus(ST.with_borrow(|st| st.list)); 0 }
            WM_APP => { reload(h); 0 }
            WM_SELECT => { select_row(&Box::from_raw(wp as *mut String)); 0 }
            shellwin::WM_SHELL_SELECT => { shell_select(h as isize, *Box::from_raw(lp as *mut PathBuf)); 0 }
            WM_JOB => {
                let err = *Box::from_raw(wp as *mut Option<String>);
                reload(h);
                ui::status_dirty(h);
                if let Some(e) = err { MessageBoxW(h, w(&e).as_ptr(), w("WinRust Explorer").as_ptr(), MB_ICONWARNING); }
                0
            }
            WM_NAV => {
                match wp {
                    1 => nav(h, true),
                    2 => nav(h, false),
                    3 => { let (_, dir, sel) = selected(); properties(h, &sel.first().cloned().unwrap_or(dir)); }
                    5 => reload(h),
                    _ => if let Some(p) = cur_dir().parent() { load(h, p.to_path_buf()) },
                }
                0
            }
            WM_DIRSIZE => {
                let (era, name, n) = *Box::from_raw(wp as *mut (u32, String, u64));
                if era == GEN.load(Relaxed) {
                    let (list, row) = ST.with_borrow_mut(|st| (st.list, st.rows.iter_mut().position(|r| r.dir && r.name == name).inspect(|&i| st.rows[i].size = n)));
                    if let Some(i) = row { put(list, LVM_REDRAWITEMS, i, i as isize); }
                }
                0
            }
            WM_THUMB => {
                let (era, row, bmp) = *Box::from_raw(wp as *mut (u32, usize, isize));
                let (list, himl) = ST.with_borrow(|st| (st.list, st.himl));
                if era == GEN.load(std::sync::atomic::Ordering::Relaxed) {
                    let idx = ImageList_Add(himl as _, bmp as _, ptr::null_mut());
                    let ok = idx >= 0 && ST.with_borrow_mut(|st| st.rows.get_mut(row).map(|r| r.thumb = idx).is_some());
                    if ok { put(list, LVM_REDRAWITEMS, row, row as isize); }
                }
                windows_sys::Win32::Graphics::Gdi::DeleteObject(bmp as _);
                0
            }
            WM_GO => {
                let (edit, list) = ST.with_borrow(|st| (st.edit, st.list));
                if wp == 13 {
                    let mut buf = vec![0u16; GetWindowTextLengthW(edit) as usize + 1];
                    let n = GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32) as usize;
                    let p = PathBuf::from(String::from_utf16_lossy(&buf[..n]).trim().trim_matches('"'));
                    let text = String::from_utf16_lossy(&buf[..n]);
                    if ui::edit_is_search() {
                        let q = text.trim().strip_prefix('?').unwrap_or(text.trim()).trim();
                        if !q.is_empty() { search(h, q); SetFocus(list); return 0; } // keep the query in the search box
                    } else if let Some(q) = text.trim().strip_prefix('?') {
                        if !q.trim().is_empty() { search(h, q.trim()); SetFocus(list); return 0; } // keep the query in the search box
                    } else if p.is_dir() { load(h, p); }
                }
                if !ui::edit_is_search() {
                    SetWindowTextW(edit, w(&cur_dir().to_string_lossy()).as_ptr()); // also undoes a bad path / Esc
                }
                SetFocus(list);
                0
            }
            // a click on the desktop itself, not on the icon list (which has its own NM_RCLICK menu): icons hidden, or
            // a secondary monitor, where the list does not reach (#125)
            WM_CONTEXTMENU if desk() && (icons_hidden() || wp as HWND == h) => { bg_menu(h); 0 }
            WM_DESKCHANGED => { SetTimer(h, 8, 300, None); 0 } // debounce
            // waits out a drag or an open name box
            WM_TIMER if desk() && wp == 8 => {
                if !desk::dragging() && put(ST.with_borrow(|st| st.list), LVM_GETEDITCONTROL, 0, 0) == 0 {
                    KillTimer(h, 8);
                    reload(h);
                }
                0
            }
            desk::SPAWN_WORKERW if desk() => { desk::spawn_workerw(h); 0 }
            WM_TIMER if desk() && wp == 7 => {
                follow_wallpaper(h);
                let list = ST.with_borrow(|st| st.list);
                if set_desktop_spacing(list) { reload(h); }
                desk::check_live(list);
                follow_bin(list);
                0
            }
            // Alt+F4 on the desktop or its icon list (Windows passes it up to us) ends up here. Like Explorer's desktop it
            // offers to shut down; DefWindowProcW would destroy the desktop, wallpaper and icons included (#189)
            WM_CLOSE if desk() => { power::ask(); 0 }
            WM_DESTROY => { if !desk() { save_place(h); } shellwin::revoke(); PostQuitMessage(0); 0 }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

/// Control Panel, Recycle Bin, "This PC" arrive as shell addresses (`::{GUID}`, `shell:...`), not folders: not ours to show (#85, #80, #70).
fn namespace_target() -> Option<String> {
    winrust_common::host::argv().into_iter().skip(1).find_map(|a| {
        let t = a.trim_matches('"').rsplit(',').next().unwrap_or("").to_string(); // `/e,::{...}`
        let l = t.to_lowercase();
        (l.starts_with("::{") || l.starts_with("shell:")).then_some(t)
    })
}

/// `--bin`, or the Recycle Bin's own address (`::{645FF040-...}`, `shell:RecycleBinFolder`) from Start, search or a shortcut.
fn bin_wanted() -> bool {
    winrust_common::host::argv().into_iter().any(|a| a == "--bin") || namespace_target().is_some_and(|t| { let l = t.to_lowercase(); l.contains("645ff040-5081-101b-9f08-00aa002f954e") || l.ends_with("recyclebinfolder") })
}

/// `--menu-selftest <dir>`: dumps what the context menus would offer (shell background menu,
/// item menu, ShellNew types, Send To) so CI can check the WinXShell parity without a mouse.
/// Exit 0 when the dump ran; the log lines carry the verdict (shell present, or fallback).
fn menu_selftest(dir: &Path) -> i32 {
    sh::init();
    let _ = fs::create_dir_all(dir);
    let sample = dir.join("micpe-menu-sample.txt");
    let _ = fs::write(&sample, "MICPE menu selftest");
    println!("shellnew:");
    let news = shellnew_entries();
    if news.is_empty() { println!("  (none registered)"); }
    for n in &news { println!("  {}", n.label); }
    println!("sendto:");
    let st = sh::sendto_entries();
    if st.is_empty() { println!("  (none)"); }
    for (label, _) in &st { println!("  {label}"); }
    println!("bg-shell:");
    println!("bg-diag: {}", sh::background_diag(windows::Win32::Foundation::HWND(ptr::null_mut()), dir));
    match sh::background(windows::Win32::Foundation::HWND(ptr::null_mut()), dir) {
        Some(bg) => {
            let mut any = false;
            for it in &bg.items {
                if it.sep { println!("  ---"); } else {
                    println!("  {} (id {:#x}{})", it.label, it.id, if it.sub != 0 { ", submenu" } else { "" });
                    any = true;
                }
            }
            if !any { println!("  (empty)"); }
        }
        None => println!("  (unavailable: fallback menu)"),
    }
    println!("item-shell:");
    for line in sh::menu_dump(std::slice::from_ref(&sample)) { println!("  {line}"); }
    println!("PASS menu selftest");
    0
}

pub fn run() -> i32 { run_with_args(winrust_common::host::args()) }

pub fn run_with_args(args: Vec<String>) -> i32 {
    winrust_common::host::set_args(args);
    if winrust_common::host::argv().into_iter().nth(1).as_deref() == Some("--open-iso") {
        // QA/screenshot entry: open the ISO the way a double-click would (ImDisk mount, else 7-Zip)
        if let Some(iso) = winrust_common::host::argv().into_iter().nth(2) {
            OPEN_ISO.with(|o| *o.borrow_mut() = Some(PathBuf::from(iso)));
        }
    }
    if winrust_common::host::argv().into_iter().nth(1).as_deref() == Some("--archive-selftest") {
        let dir = winrust_common::host::argv().into_iter().nth(2).map(PathBuf::from).unwrap_or_else(env::temp_dir);
        return archive::selftest(&dir);
    }
    if winrust_common::host::argv().into_iter().nth(1).as_deref() == Some("--menu-selftest") {
        let dir = winrust_common::host::argv().into_iter().nth(2).map(PathBuf::from).unwrap_or_else(env::temp_dir);
        return menu_selftest(&dir);
    }
    let bin = bin_wanted();
    if let Some(t) = namespace_target().filter(|t| !bin && !t.to_lowercase().contains("20d04fe0-3aea-1069-a2d8-08002b30309d")) { // This PC is ours to show
        if winrust_common::is_pe() {
            // no native explorer in PE to hand shell addresses to: Control Panel goes to our settings,
            // anything else is unavailable here (never a dead end through explorer.exe)
            if t.to_lowercase().contains("21ec2020-3aea-1069-a2d8-08002b30309d") {
                winrust_common::settings::open("ms-settings:");
            } else {
                unsafe { MessageBoxW(ptr::null_mut(), w(t!("Это расположение недоступно в PE.", "This location is not available in PE.", ja: "この場所は PE では利用できません。", pt: "Este local não está disponível no PE.", zh: "此位置在 PE 中不可用。")).as_ptr(), w("MICPE-Shell").as_ptr(), MB_ICONINFORMATION) };
            }
            return 0;
        }
        // control.exe opens its own window; explorer.exe given a namespace address opens it directly (no folder verb involved)
        // Only the "open" verb of folders is ours: control.exe and explorer.exe <address> both come back here through it
        // (an endless control.exe <-> rust-explorer loop, flickering cursor). The "explore" verb still has Explorer's own
        // handler, so it shows the panel / Recycle Bin in a real Explorer window. The hop mark stops any loop that remains.
        if env::var_os("RX_NS_HOP").is_none() {
            let addr = if t.starts_with("::") { format!("shell:{t}") } else { t };
            unsafe { env::set_var("RX_NS_HOP", "1") }; // inherited by whatever the shell starts from here
            let (f, v) = (w(&addr), w("explore"));
            let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
            sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
            sei.fMask = 0x0000_0100 | 0x0000_0400; // SEE_MASK_NOASYNC (we exit right after) | SEE_MASK_FLAG_NO_UI
            sei.lpVerb = v.as_ptr();
            sei.lpFile = f.as_ptr();
            sei.nShow = SW_SHOWNORMAL;
            unsafe { ShellExecuteExW(&mut sei) };
        }
        return 0;
    }
    if !bin && winrust_common::host::argv().into_iter().nth(1).as_deref() != Some("--desktop") && single_marker().exists() && give_to_open_window() { return 0; }
    sh::init();
    unsafe {
        SetProcessDPIAware(); // sharp text at any scaling; every size below goes through ui::sc
        ui::init_scale();
        ui::gdiplus_start();
        ui::dark_mode();
        InitCommonControlsEx(&INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_LISTVIEW_CLASSES });
        let inst = GetModuleHandleW(ptr::null());
        let cls = w("RustExplorer");
        let desktop = winrust_common::host::argv().into_iter().nth(1).as_deref() == Some("--desktop");
        // desktop without a wallpaper file shows black, not window white
        // desktop: COLOR_BACKGROUND, the user's solid colour when there is no picture, never black (#108, #111)
        let bg = if desktop { windows_sys::Win32::Graphics::Gdi::GetSysColorBrush(1) as _ } else { windows_sys::Win32::Graphics::Gdi::CreateSolidBrush(ui::pal().bg) };
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(ui::proc), hInstance: inst, lpszClassName: w("RxChrome").as_ptr(), hCursor: LoadCursorW(0 as _, IDC_ARROW), ..std::mem::zeroed() });
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(ui::nav_proc), hInstance: inst, lpszClassName: w("RxNav").as_ptr(), hCursor: LoadCursorW(0 as _, IDC_ARROW), ..std::mem::zeroed() });
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: cls.as_ptr(), hCursor: LoadCursorW(0 as _, IDC_ARROW), hIcon: LoadIconW(inst, 1 as _), hbrBackground: bg, ..std::mem::zeroed() });
        if desktop {
            DESKTOP.with(|d| d.set(true));
            // the whole screen: it paints the wallpaper too; the icon list sits above the bar (desk_top / desk_bottom)
            // class "Progman" like explorer's desktop, so Wallpaper Engine & co. find it; title "rs-desktop" tells it apart
            // from explorer's ("Program Manager") for rs-shell
            let pm = w("Progman");
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: pm.as_ptr(), hCursor: LoadCursorW(0 as _, IDC_ARROW), hIcon: LoadIconW(inst, 1 as _), hbrBackground: bg, ..std::mem::zeroed() });
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(desk::workerw_proc), hInstance: inst, lpszClassName: w("WorkerW").as_ptr(), ..std::mem::zeroed() });
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: inst, lpszClassName: w("SHELLDLL_DefView").as_ptr(), ..std::mem::zeroed() });
            let (vx, vy, vw, vh) = virt(); // every monitor: the wallpaper reaches the secondary ones too (#67)
            let d = CreateWindowExW(WS_EX_TOOLWINDOW, pm.as_ptr(), w("rs-desktop").as_ptr(), WS_POPUP, vx, vy, vw, vh, 0 as _, 0 as _, inst, ptr::null());
            SetWindowPos(d, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        } else {
            if let Some((c, a)) = fs::read_to_string(sort_file()).ok().as_deref().and_then(parse_sort) {
                SORT_COL.store(c, Relaxed); // the order the last window had (#218)
                SORT_ASC.store(a, Relaxed);
            }
            // where it was last closed, maximized again if it was (#71); a first start gets the default size
            let win = CreateWindowExW(0, cls.as_ptr(), ptr::null(), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, CW_USEDEFAULT, CW_USEDEFAULT, ui::sc(1000), ui::sc(660), 0 as _, 0 as _, inst, ptr::null());
            winrust_common::style::win11_chrome(win as isize);
            match saved_place() {
                // the same API that saved it: rcNormalPosition is in work-area coordinates, which CreateWindow does not use
                Some((max, r)) => {
                    let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
                    wp.length = size_of::<WINDOWPLACEMENT>() as u32;
                    wp.showCmd = if max { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL } as u32;
                    wp.rcNormalPosition = r;
                    SetWindowPlacement(win, &wp);
                }
                None => { ShowWindow(win, SW_SHOWNORMAL); }
            }
            if let Some(iso) = OPEN_ISO.with(|o| o.borrow_mut().take()) { open_iso(win, &iso); }
        }
        let mut msg = std::mem::zeroed();
        while GetMessageW(&mut msg, 0 as _, 0, 0) > 0 {
            // Alt+Left / Right / Up / Enter arrive as WM_SYSKEYDOWN at the list, which never reports them: handle them here
            if msg.message == WM_SYSKEYDOWN && !desk() {
                let act = match msg.wParam { 0x25 => 1, 0x27 => 2, 0x0D => 3, 0x26 => 4, _ => 0 };
                if act != 0 { PostMessageW(GetAncestor(msg.hwnd, GA_ROOT), WM_NAV, act, 0); continue; }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    0
}


#[cfg(test)]
mod tests {
    #[test]
    fn explorer_style_arguments_open_the_right_place() {
        let t = |v: &[&str]| super::parse_start_target(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(t(&[r"C:\a\b"]), (std::path::PathBuf::from(r"C:\a\b"), None));
        assert_eq!(t(&[r"/select,C:\a\b.txt"]), (std::path::PathBuf::from(r"C:\a"), Some("b.txt".into())));
        assert_eq!(t(&[r"/root,C:\a\b"]), (std::path::PathBuf::from(r"C:\a\b"), None));
        assert_eq!(t(&[r"/e,C:\a\b"]), (std::path::PathBuf::from(r"C:\a\b"), None));
        assert_eq!(t(&[r"/e,/root,C:\a\b"]), (std::path::PathBuf::from(r"C:\a\b"), None));
        assert_eq!(t(&["/select", r"C:\a\b.txt"]), (std::path::PathBuf::from(r"C:\a"), Some("b.txt".into())));
        assert_eq!(t(&["--bin"]), (std::path::PathBuf::from(super::BIN), None));
        assert_eq!(t(&[]), (std::path::PathBuf::from(super::THISPC), None));
    }

    #[test]
    fn a_tab_request_names_the_folder_and_the_file() {
        assert_eq!(super::parse_tab("C:\\a\0b.txt"), Some(("C:\\a".into(), Some("b.txt".into()))));
        assert_eq!(super::parse_tab("C:\\a\0"), Some(("C:\\a".into(), None)));
        assert_eq!(super::parse_tab("\0b"), None);
        assert_eq!(super::parse_tab("junk"), None);
    }

    #[test]
    fn virtual_desktop_rows_map_to_their_clsid_address() {
        assert_eq!(super::normalize_virtual(std::path::Path::new(r"C:\Users\x\Desktop\::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")), std::path::PathBuf::from(super::THISPC));
        assert_eq!(super::normalize_virtual(std::path::Path::new(r"C:\Users\x\Desktop\::{645FF040-5081-101B-9F08-00AA002F954E}")), std::path::PathBuf::from(super::BIN));
        assert_eq!(super::normalize_virtual(std::path::Path::new(r"C:\a\b.txt")), std::path::PathBuf::from(r"C:\a\b.txt"));
    }

    #[test]
    fn new_shellnew_file_names_do_not_double_the_extension() {
        assert_eq!(super::new_file_base("新建", "文本文档", ".txt"), "新建文本文档.txt");
        assert_eq!(super::new_file_base("新建", "foo.txt", ".txt"), "新建foo.txt");
        assert_eq!(super::new_file_base("New ", "Bitmap image", ".bmp"), "New Bitmap image.bmp");
    }

    #[test]
    fn desktop_grid_reaches_the_bottom_row() {
        let cy = super::desktop_row_spacing(1038, 82);
        assert_eq!(cy, 79);
        assert_eq!(1038 / cy, 13);
        assert_eq!(super::desktop_row_spacing(120, 96), 96); // do not squeeze short views excessively
    }

    #[test]
    fn desktop_icons_render_in_a_custom_size_list() {
        unsafe {
            let _ = super::InitCommonControlsEx(&super::INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<super::INITCOMMONCONTROLSEX>() as u32,
                dwICC: super::ICC_LISTVIEW_CLASSES,
            });
            let list = super::ImageList_Create(27, 27, super::ILC_COLOR32 | super::ILC_MASK, 1, 1);
            assert_ne!(list, 0);
            super::DESK_IL.set(list as isize);
            // This PC must render without the system image list (blank in PE): no system index given
            let index = super::desktop_icon_for(super::THISPC, std::path::Path::new(super::THISPC), -1);
            assert!(index >= 0);
            let icon = super::ImageList_GetIcon(list, index, super::ILD_NORMAL as u32);
            assert!(!icon.is_null());
            assert!(winrust_common::shell_icon::usable(icon as isize, 27));
            super::DestroyIcon(icon);
            super::ImageList_Destroy(list);
            super::DESK_IL.set(0);
        }
    }

    #[test]
    fn desktop_follows_the_bars_current_edge() {
        use winrust_common::style::{Side, Style};
        let top = super::RECT { left: 0, top: 0, right: 1920, bottom: 34 };
        let bottom = super::RECT { left: 0, top: 1046, right: 1920, bottom: 1080 };
        assert_eq!(super::bar_strips(Side::Top, Style::Normal, false, top, 1080), (34, 0));
        assert_eq!(super::bar_strips(Side::Bottom, Style::Normal, false, bottom, 1080), (0, 34));
        assert_eq!(super::bar_strips(Side::Bottom, Style::Tiling, false, top, 1080), (34, 0));
        assert_eq!(super::bar_strips(Side::Top, Style::Normal, true, top, 1080), (0, 0));
    }

    #[test]
    fn typing_a_name_finds_the_row_not_the_first_one() {
        let rows = [None, Some("Apps"), Some("Documentos"), Some("docs.txt"), None, Some("Música"), Some("zip")];
        let at = |i: usize| rows[i].map(str::to_string);
        let find = |start, typed| super::find_row(rows.len(), start, typed, at);
        assert_eq!(find(0, "z"), Some(6)); // used to land on row 0
        assert_eq!(find(0, "DOC"), Some(2)); // case is ignored
        assert_eq!(find(3, "doc"), Some(3)); // the search starts at the given row ...
        assert_eq!(find(4, "doc"), Some(2)); // ... and wraps round to the top
        assert_eq!(find(0, "mú"), Some(5)); // accents are plain characters
        assert_eq!(find(0, "x"), None); // no match: the selection stays
        assert_eq!(find(0, ""), None);
        assert_eq!(find(99, "a"), Some(1)); // a stale start row is clamped
        assert_eq!(super::find_row(0, 0, "a", |_| None), None);
    }

    #[test]
    fn window_place_parses_and_rejects_junk() {
        let (max, r) = super::parse_place("max 10 20 1010 680").unwrap();
        assert!(max);
        assert_eq!((r.left, r.top, r.right, r.bottom), (10, 20, 1010, 680));
        assert!(!super::parse_place("normal -1900 5 -900 700").unwrap().0); // a monitor left of the primary
        assert!(super::parse_place("max 0 0 50 50").is_none()); // collapsed
        assert!(super::parse_place("max 0 0 800").is_none());
        assert!(super::parse_place("big 0 0 800 600").is_none());
        assert!(super::parse_place("").is_none());
        assert_eq!(super::parse_sort("1 0\n"), Some((1, false)));
        assert_eq!(super::parse_sort("3 1"), Some((3, true)));
        assert!(super::parse_sort("9 1").is_none() && super::parse_sort("").is_none());
    }

    /// By hand (needs the real shell): `cargo test -p rust-explorer system_zip -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn system_zip_is_not_in_the_menu() {
        sh::init();
        let f = std::env::temp_dir().join("rx-menu-dump.txt");
        std::fs::write(&f, "x").unwrap();
        let menu = sh::menu_dump(&[f.clone()]);
        let _ = std::fs::remove_file(f);
        println!("{}", menu.join("
"));
        assert!(menu.iter().any(|l| l.contains("Se&nd to") || l.contains("Send to") || l.contains("&Delete") || l.contains("Delete")), "the menu is there");
        if let Some(n) = sh::system_zip_name() { assert!(!menu.iter().any(|l| l.trim().starts_with(&n)), "{n} should be gone"); }
    }

    use super::*;

    fn r(name: &str, dir: bool, size: u64, time: u64) -> Row { Row { name: name.into(), dir, size, time, icon: -1, thumb: -2 , hdr: false } }
    fn names(v: &[Row]) -> Vec<&str> { v.iter().map(|r| r.name.as_str()).collect() }

    #[test]
    fn desktop_rows_show_file_names_without_shortcut_extensions() {
        assert_eq!(shown_name(r"C:\Users\Public\Desktop\Steam.lnk", true), "Steam");
        assert_eq!(shown_name("Notes.txt", true), "Notes.txt");
        assert_eq!(shown_name(super::BIN, true), "Корзина");
        assert_eq!(shown_name(r"C:\x\Game.URL", true), "Game");
        assert_eq!(shown_name(r"C:\x\Steam.lnk", false), r"C:\x\Steam.lnk");
    }

    #[test]
    fn folders_first_then_by_the_chosen_column() {
        let mut v = vec![r("b.txt", false, 5, 1), r("A", true, 0, 2), r("a.txt", false, 9, 3)];
        sort_rows(&mut v, 0, true);
        assert_eq!(names(&v), ["A", "a.txt", "b.txt"]);
        sort_rows(&mut v, 3, false); // biggest first, the folder still on top
        assert_eq!(names(&v), ["A", "a.txt", "b.txt"]);
        sort_rows(&mut v, 1, true); // oldest first
        assert_eq!(names(&v), ["A", "b.txt", "a.txt"]);
    }

    #[test]
    fn search_hit_paths_sort_by_file_name() {
        let mut v = vec![r("C:\\z\\b.txt", false, 1, 1), r("D:\\a\\a.txt", false, 1, 1)];
        sort_rows(&mut v, 0, true);
        assert_eq!(names(&v), ["D:\\a\\a.txt", "C:\\z\\b.txt"]);
    }

    #[test]
    fn history_goes_back_and_forward_and_a_new_visit_drops_the_forward_trail() {
        let mut h = Hist::default();
        for p in ["a", "b", "c"] { h.visit(p.into()); }
        assert_eq!(h.back(), Some("b".into()));
        assert_eq!(h.back(), Some("a".into()));
        assert_eq!(h.back(), None);
        assert_eq!(h.forward(), Some("b".into()));
        h.visit("x".into()); // from b: c is no longer ahead
        assert_eq!(h.forward(), None);
        assert_eq!(h.back(), Some("b".into()));
        h.visit("x".into()); h.visit("x".into()); // same folder twice is one step
        assert_eq!(h.v.len(), 3);
    }

    #[test]
    fn type_and_size_read_like_explorers() {
        // the tests run in Russian (lang!() in a test build), like Explorer's own Type column
        assert_eq!(type_text("x", true), "Папка с файлами");
        assert_eq!(type_text("a.txt", false), "Файл TXT");
        assert_eq!(type_text("C:\\d\\b.tar.gz", false), "Файл GZ");
        assert_eq!(type_text(".gitignore", false), "Файл"); // a dot file has no extension
        assert_eq!(type_text("Makefile", false), "Файл");
        assert_eq!(size_text(1), "1 KB");
        assert_eq!(size_text(2048), "2 KB");
        assert_eq!(size_text(5 << 20), "5.0 MB");
        assert_eq!(size_text(3 << 30), "3.00 GB");
    }

    #[test]
    fn dates_are_formatted_and_zero_is_blank() {
        assert_eq!(date_text(0), "");
        let t = date_text(132_000_000_000_000_000); // some day in 2019, local time zone
        assert!(t.len() == 16 && t.starts_with("20"), "{t}");
    }
}

#[cfg(test)]
mod search_tests {
    #[test]
    fn local_search_finds_names_below_the_folder() {
        let d = std::env::temp_dir().join(format!("rx-search-test-{}", std::process::id()));
        std::fs::create_dir_all(d.join(r"sub\deep")).unwrap();
        for f in [r"Report.txt", r"sub\notes.md", r"sub\deep\REPORT-2.pdf"] { std::fs::write(d.join(f), "x").unwrap(); }
        let (rows, cut, flipped) = super::local_search(&d, "report");
        let (wrong, _, was_flipped) = super::local_search(&d, "кузщке"); // "report" typed in the Russian layout
        let mut names: Vec<String> = rows.iter().map(|r| std::path::Path::new(&r.name).file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(names, ["REPORT-2.pdf", "Report.txt"]); // any case, any depth, absolute paths
        assert!(!cut && !flipped);
        assert!(was_flipped && wrong.len() == 2);
    }

    #[test]
    fn layout_flip_both_ways() {
        assert_eq!(super::flip_layout("сфкпщ"), "cargo");
        assert_eq!(super::flip_layout("ljrevtyns"), "документы");
        assert_eq!(super::flip_layout("Ыфму"), "Save");
    }
}
