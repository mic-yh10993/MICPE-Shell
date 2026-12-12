// Own flyouts instead of the stock Windows ones: Start (search + all apps + power), Wi-Fi, volume, battery
// (+ brightness), calendar. One popup window; what it shows depends on `Kind`.
use super::*;
use winrust_common::dynapi::wlan::{WlanCloseHandle, WlanConnect, WlanDeleteProfile, WlanDisconnect, WlanEnumInterfaces, WlanFreeMemory, WlanGetAvailableNetworkList, WlanOpenHandle, WlanQueryInterface, WlanScan, WlanSetInterface, WlanSetProfile};
use std::sync::Mutex;
use std::{
    collections::HashMap,
    sync::atomic::{AtomicI32, Ordering::Relaxed},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Quick,
    Wifi,
    Cal,
    Start,
    Menu, // right-click menu of the bar
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    VolSlide,
    BrightSlide,
    Mute,
    WifiSwitch,
    Tile(u8),
    WifiMore,
    Net(usize),
    NetOff, // the connected network's Disconnect button (shown on hover)
    Ctx(u8), // an item of the Wi-Fi panel's right-click menu
    Settings(&'static str),
    Menu(u8),
    CalPrev,
    CalNext,
    CalToday,
    Note(u32), // dismiss this notification
    NoteClear,
    App(usize), // index into the filtered list
    Child(usize), // an app inside an expanded all-apps folder (filtered index, indented)
    Folder(usize), // an all-apps folder row: click expands / collapses it
    Tab(usize), // Start view switch: 0 grouped pinned home, 1 all apps
    TabNew, // the + button: create a custom label
    GroupHeader(Option<usize>), // a pinned label header (None = the default pinned group)
    GroupApp(usize, Option<usize>), // a pinned-grid tile (APPS index, label index; None = the default pinned group)
    RecApp(usize), // a recommended-section app (APPS index)
    Power(u8),  // 0 lock, 1 sleep, 2 restart, 3 shut down
    Media(u8),  // quick settings' player: 0 previous, 1 play / pause, 2 next
    Keyboard,   // the on-screen keyboard button in the Start search field
}


/// The touch keyboard (TabTip), else the classic on-screen keyboard. Windows opens it by itself only for the Explorer shell.
pub fn touch_keyboard() {
    let tip = std::env::var_os("CommonProgramFiles").map(|p| std::path::PathBuf::from(p).join(r"microsoft shared\ink\TabTip.exe"));
    let exe = tip.filter(|p| p.is_file()).unwrap_or_else(|| "osk.exe".into());
    let _ = std::process::Command::new(exe).spawn();
}

struct Net {
    ssid: String,
    q: i32,
    secure: bool,
    profile: Option<String>,
    connected: bool,
    auth: i32,
    g: windows_sys::core::GUID, // the adapter that sees it
}

struct Conn {
    ssid: String,
    auth: i32,
    q: i32,
    rx: u32, // Mbps
    tx: u32,
    phy: &'static str,
}

fn auth_name(a: i32) -> &'static str {
    match a {
        1 => t!("Открытая", "Open", ja: "オープン", pt: "Aberta", zh: "开放"),
        2 => "WEP",
        3 => "WPA",
        4 => "WPA‑Personal",
        6 => "WPA2",
        7 => "WPA2‑Personal",
        8 => "WPA3",
        9 => "WPA3‑Personal",
        _ => t!("Защищено", "Secured", ja: "保護あり", pt: "Protegida", zh: "已加密"),
    }
}

fn phy_name(t: i32) -> &'static str {
    match t {
        7 => "Wi‑Fi 4",
        8 => "Wi‑Fi 5",
        10 => "Wi‑Fi 6",
        11 => "Wi‑Fi 7",
        4..=6 => "802.11a/b/g",
        _ => "Wi‑Fi",
    }
}

static APPS: Mutex<Vec<(String, Vec<u16>)>> = Mutex::new(Vec::new()); // Start menu shortcuts: (name, .lnk path)
static FOLDERS: Mutex<Vec<(String, Vec<usize>)>> = Mutex::new(Vec::new()); // Start Menu Programs folders: (name, app indices), ProgramData + APPDATA merged
pub static PREVIEW_EXPAND_FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false); // `--preview start-folder`: first folder open, for screenshots
pub static PREVIEW_TAB: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX); // `--preview start-tab`: this tab active
static TABS: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new()); // custom Start tabs: (name, item paths)
pub static PREVIEW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false); // `--preview`: stays open without focus
static BRIGHT: AtomicI32 = AtomicI32::new(-1); // -1 = no controllable display (desktop PC)
// Win11 Start metrics (logical px): a 640x660 panel, 32 px side margins, a 32-high search field,
// a 6-column pinned grid, and a 64-high footer. WinUI radii: overlay 8, control 4 (fill() takes diameters).
const ROWS: usize = 13; // search results that fit between the search field and the footer
const CONTENT_X: i32 = 32; // Start content margin
const SEARCH_Y: i32 = 24;
const SEARCH_H: i32 = 32;
const VIEW_TOP: i32 = 64; // home content viewport: under the search field, above the footer
const FOOTER_H: i32 = 64;
const LIST_Y: i32 = 112; // the all-apps list, under its back / title row
const RESULT_Y: i32 = 72; // search results, right under the search field
const GRID_COLS: i32 = 6;
const TILE_W: i32 = 96; // (640 - 2*32) / 6
const TILE_H: i32 = 84;
const REC_H: i32 = 56; // one recommended row (two columns)

thread_local! {
    static FLY: Cell<Option<Kind>> = const { Cell::new(None) };
    static FH: Cell<HWND> = const { Cell::new(null_mut()) };
    static DEACT: Cell<(Option<Kind>, u64)> = const { Cell::new((None, 0)) }; // panel closed by losing focus, and when
    static CAL: Cell<(i32, i32)> = const { Cell::new((2026, 1)) };
    static NETS: RefCell<Vec<Net>> = const { RefCell::new(Vec::new()) };
    static CONN: RefCell<Option<Conn>> = const { RefCell::new(None) };
    static PASS: RefCell<Option<(usize, String)>> = const { RefCell::new(None) };
    static NOTE: RefCell<String> = const { RefCell::new(String::new()) };
    static CONNECTING: RefCell<Option<(String, u64)>> = const { RefCell::new(None) }; // the network being joined and since when: its row animates
    static CTX: RefCell<Option<(String, i32, i32, u64)>> = const { RefCell::new(None) }; // Wi-Fi right-click menu: network (by name: the list reorders), x, y (px), opened at
    static QUERY: RefCell<String> = const { RefCell::new(String::new()) };
    static SCROLL: Cell<usize> = const { Cell::new(0) }; // Start home: px offset; all-apps / search: row index
    static SELALL: Cell<bool> = const { Cell::new(false) }; // Ctrl+A in the search: the next key replaces the query
    static ICONS: RefCell<HashMap<Vec<u16>, HICON>> = RefCell::new(HashMap::new()); // by path: the app list is reloaded and reordered
    static PIN_ICONS: RefCell<HashMap<Vec<u16>, HICON>> = RefCell::new(HashMap::new()); // the pinned grid's own 32 px icons
    static EXPANDED: RefCell<std::collections::HashSet<usize>> = RefCell::new(std::collections::HashSet::new()); // all-apps folders currently open
    static SEL_FOLDER: Cell<Option<usize>> = const { Cell::new(None) }; // keyboard selection on a folder row
    static SELPOS: Cell<usize> = const { Cell::new(0) }; // keyboard position over grid cells + all-apps rows
    static ACTIVE_TAB: Cell<usize> = const { Cell::new(0) }; // 0 Win11 home (pinned + recommended), 1 all apps
    static RENAME: RefCell<Option<(usize, String)>> = RefCell::new(None); // inline tab rename: (custom index, buffer)
    static SEL_TABAPP: Cell<Option<usize>> = const { Cell::new(None) }; // keyboard-selected app inside a custom tab
    static SEL: Cell<usize> = const { Cell::new(0) }; // Start: the row Enter opens (arrow keys move it)
    static OVER: Cell<Option<Act>> = const { Cell::new(None) };
    static DRAG: Cell<u8> = const { Cell::new(0) }; // 0 none, 1 volume slider, 2 brightness slider
    static MENU_X: Cell<i32> = const { Cell::new(0) };
    static CONFIRM: Cell<i32> = const { Cell::new(-1) };
    static FIN: Cell<(i32, i32)> = const { Cell::new((0, 0)) }; // where the open flyout rests
    static T0: Cell<u64> = const { Cell::new(0) }; // when it started opening
    static JUST: RefCell<(String, u64)> = const { RefCell::new((String::new(), 0)) }; // the app pinned last and when: its row pulses
    static GHOST: Cell<(HWND, u64, (i32, i32))> = const { Cell::new((null_mut(), 0, (0, 0))) }; // the closing flyout: window, start, position
}

/// January..December in the UI language; Japanese and Chinese name the month by its number (see `month_title`).
fn month_name(m: i32) -> &'static str {
    [
        t!("Январь", "January", ja: "1月", pt: "Janeiro", zh: "1月"),
        t!("Февраль", "February", ja: "2月", pt: "Fevereiro", zh: "2月"),
        t!("Март", "March", ja: "3月", pt: "Março", zh: "3月"),
        t!("Апрель", "April", ja: "4月", pt: "Abril", zh: "4月"),
        t!("Май", "May", ja: "5月", pt: "Maio", zh: "5月"),
        t!("Июнь", "June", ja: "6月", pt: "Junho", zh: "6月"),
        t!("Июль", "July", ja: "7月", pt: "Julho", zh: "7月"),
        t!("Август", "August", ja: "8月", pt: "Agosto", zh: "8月"),
        t!("Сентябрь", "September", ja: "9月", pt: "Setembro", zh: "9月"),
        t!("Октябрь", "October", ja: "10月", pt: "Outubro", zh: "10月"),
        t!("Ноябрь", "November", ja: "11月", pt: "Novembro", zh: "11月"),
        t!("Декабрь", "December", ja: "12月", pt: "Dezembro", zh: "12月"),
    ][(m.clamp(1, 12) - 1) as usize]
}

/// The calendar header: "Сентябрь 2026", "2026年9月".
fn month_title(y: i32, m: i32) -> String {
    match winrust_common::lang!() {
        winrust_common::Lang::Ja | winrust_common::Lang::Zh => format!("{y}年{m}月"),
        _ => format!("{} {y}", month_name(m)),
    }
}

/// Weekday initials of the calendar's first row, Monday first.
fn weekday_initials() -> [&'static str; 7] {
    [
        t!("Пн", "Mo", ja: "月", pt: "seg", zh: "一"),
        t!("Вт", "Tu", ja: "火", pt: "ter", zh: "二"),
        t!("Ср", "We", ja: "水", pt: "qua", zh: "三"),
        t!("Чт", "Th", ja: "木", pt: "qui", zh: "四"),
        t!("Пт", "Fr", ja: "金", pt: "sex", zh: "五"),
        t!("Сб", "Sa", ja: "土", pt: "sáb", zh: "六"),
        t!("Вс", "Su", ja: "日", pt: "dom", zh: "日"),
    ]
}

// ---------- data ----------

/// Background: collects the Start menu shortcuts once.
pub fn load_apps() {
    // the folder a shortcut sits in is kept (first level under Programs, like the official menu's
    // expandable folders); deeper shortcuts belong to that same top folder
    fn walk(dir: &std::path::Path, folder: Option<String>, depth: u8, out: &mut Vec<(String, Vec<u16>, Option<String>)>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() && depth < 4 {
                let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
                walk(&p, Some(folder.clone().unwrap_or(name)), depth + 1, out);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                let name = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
                if !name.to_lowercase().contains("uninstall") {
                    out.push((name, wide(&p.to_string_lossy()), folder.clone()));
                }
            }
        }
    }
    let mut v: Vec<(String, Vec<u16>, Option<String>)> = Vec::new();
    for (var, sub) in [("ProgramData", r"Microsoft\Windows\Start Menu\Programs"), ("APPDATA", r"Microsoft\Windows\Start Menu\Programs")] {
        if let Some(b) = std::env::var_os(var) {
            walk(&PathBuf::from(b).join(sub), None, 0, &mut v);
        }
    }
    // Store apps (Settings, Calculator, Terminal, Photos...) have no .lnk: the shell's Apps folder lists them
    let have: std::collections::HashSet<String> = v.iter().map(|a| a.0.to_lowercase()).collect();
    for (name, id) in apps_folder() {
        let ok = id.contains('!') || id.to_lowercase().ends_with(".exe") || id.starts_with("Microsoft.Windows."); // apps, not docs / web links
        if ok && !have.contains(&name.to_lowercase()) && !name.to_lowercase().contains("uninstall") {
            v.push((name, wide(&format!(r"shell:AppsFolder\{id}")), None));
        }
    }
    // the classic panels Windows' own search finds and neither list above has (#307)
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    for (name, file) in [
        (t!("Программы и компоненты", "Programs and Features", ja: "プログラムと機能", pt: "Programas e Recursos", zh: "程序和功能"), "appwiz.cpl"),
        (t!("Диспетчер устройств", "Device Manager", ja: "デバイス マネージャー", pt: "Gerenciador de Dispositivos", zh: "设备管理器"), "devmgmt.msc"),
        (t!("Управление дисками", "Disk Management", ja: "ディスクの管理", pt: "Gerenciamento de Disco", zh: "磁盘管理"), "diskmgmt.msc"),
        (t!("Сетевые подключения", "Network Connections", ja: "ネットワーク接続", pt: "Conexões de Rede", zh: "网络连接"), "ncpa.cpl"),
        (t!("Свойства системы", "System Properties", ja: "システムのプロパティ", pt: "Propriedades do Sistema", zh: "系统属性"), "sysdm.cpl"),
    ] {
        v.push((name.to_string(), wide(&format!(r"{sys}\System32\{file}")), None));
    }
    // our own components, with proper names (the PE has no Start-menu shortcuts for them)
    let own = winrust_common::exe_dir();
    let sys32 = PathBuf::from(&sys).join("System32");
    let ours: [(&str, PathBuf); 6] = [
        (t!("Проводник", "File Explorer", ja: "エクスプローラー", pt: "Explorador de Arquivos", zh: "文件资源管理器"), own.join("MICPE-Explorer.exe")),
        (t!("Этот компьютер", "This PC", ja: "PC", pt: "Este Computador", zh: "此电脑"), PathBuf::from("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")),
        (t!("Параметры", "Settings", ja: "設定", pt: "Configurações", zh: "设置"), own.join("MICPE-Settings.exe")),
        (t!("Диспетчер задач", "Task Manager", ja: "タスク マネージャー", pt: "Gerenciador de Tarefas", zh: "任务管理器"), own.join("MICPE-TaskMgr.exe")),
        (t!("Командная строка", "Command Prompt", ja: "コマンド プロンプト", pt: "Prompt de Comando", zh: "命令提示符"), sys32.join("cmd.exe")),
        (t!("Редактор реестра", "Registry Editor", ja: "レジストリ エディター", pt: "Editor do Registro", zh: "注册表编辑器"), sys32.join("regedit.exe")),
    ];
    for (name, path) in ours {
        // hosted, our components live in this process: they exist even with no sibling exe on disk
        let s = path.to_string_lossy();
        let ok = if winrust_common::host::hosted() && (s.starts_with("::{") || s.ends_with("MICPE-Explorer.exe") || s.ends_with("MICPE-Settings.exe") || s.ends_with("MICPE-TaskMgr.exe")) { true } else if s.starts_with("::{") { own.join("MICPE-Explorer.exe").is_file() } else { path.is_file() };
        if ok { v.push((name.to_string(), wide(&path.to_string_lossy()), None)); }
    }
    // settings pages and common files, so Start search covers apps, settings and files alike
    for (name, page) in [
        (t!("Параметры дисплея", "Display settings", ja: "ディスプレイ設定", pt: "Configurações de tela", zh: "显示设置"), "display"),
        (t!("Параметры звука", "Sound settings", ja: "サウンド設定", pt: "Configurações de som", zh: "声音设置"), "sound"),
        (t!("Параметры сети", "Network settings", ja: "ネットワーク設定", pt: "Configurações de rede", zh: "网络设置"), "network"),
        (t!("Параметры Bluetooth", "Bluetooth settings", ja: "Bluetooth 設定", pt: "Configurações de Bluetooth", zh: "蓝牙设置"), "bluetooth"),
        (t!("Персонализация", "Personalization", ja: "個人用設定", pt: "Personalização", zh: "个性化"), "personalization"),
        (t!("Параметры панели задач", "Taskbar settings", ja: "タスク バーの設定", pt: "Configurações da barra de tarefas", zh: "任务栏设置"), "taskbar"),
    ] {
        v.push((name.to_string(), wide(&format!("micpe-settings:{page}")), None));
    }
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        let mut files = 0;
        for sub in ["Desktop", "Documents", "Downloads"] {
            for e in std::fs::read_dir(home.join(sub)).into_iter().flatten().flatten() {
                if files >= 200 { break; }
                let p = e.path();
                if p.is_file() {
                    files += 1;
                    v.push((p.file_name().unwrap_or_default().to_string_lossy().into_owned(), wide(&p.to_string_lossy()), None));
                }
            }
        }
    }
    v.sort_by_key(|a| a.0.to_lowercase());
    v.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
    // folders by name (the two Programs trees merge into one folder of that name), children in name order
    let mut folders: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, e) in v.iter().enumerate() {
        if let Some(f) = &e.2 {
            match folders.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(f)) {
                Some((_, kids)) => kids.push(i),
                None => folders.push((f.clone(), vec![i])),
            }
        }
    }
    folders.sort_by_key(|f| f.0.to_lowercase());
    *APPS.lock().unwrap() = v.into_iter().map(|(n, p, _)| (n, p)).collect();
    *FOLDERS.lock().unwrap() = folders;
}

/// (display name, app id) of everything in the shell's Apps folder (what the Windows Start menu lists).
pub fn apps_folder() -> Vec<(String, String)> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING},
    };
    let mut out = vec![];
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); // this runs on its own thread
        let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else { return out };
        let Ok(en) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return out };
        loop {
            let mut items = [None];
            let mut got = 0u32;
            if en.Next(&mut items, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let Some(it) = items[0].take() else { break };
            let name = |k: SIGDN| {
                it.GetDisplayName(k).ok().map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
            };
            if let (Some(n), Some(id)) = (name(SIGDN_NORMALDISPLAY), name(SIGDN_PARENTRELATIVEPARSING)) {
                out.push((n, id));
            }
        }
    }
    out
}

const EN_KEYS: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`";
const RU_KEYS: &str = "йцукенгшщзхъфывапролджэячсмитьбюё";

/// The same keys typed in the other layout: "сркщьу" -> "chrome", "ntktuhfv" -> "телеграм".
fn flip_layout(q: &str) -> String {
    let (en, ru): (Vec<char>, Vec<char>) = (EN_KEYS.chars().collect(), RU_KEYS.chars().collect());
    q.chars().map(|c| en.iter().position(|&x| x == c).map(|i| ru[i]).or_else(|| ru.iter().position(|&x| x == c).map(|i| en[i])).unwrap_or(c)).collect()
}

/// How well an app name matches the query (both lower-case): 0 the name starts with it, 1 a word does, 2 the word
/// initials do ("vsc" = Visual Studio Code), 3 it is somewhere inside; None = no match.
fn score(name: &str, q: &str) -> Option<u8> {
    if q.is_empty() {
        return None;
    }
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let initials: String = words.iter().filter_map(|w| w.chars().next()).collect();
    if name.starts_with(q) {
        Some(0)
    } else if words.iter().any(|w| w.starts_with(q)) {
        Some(1)
    } else if q.chars().count() >= 2 && initials.starts_with(q) {
        Some(2)
    } else if name.contains(q) {
        Some(3)
    } else {
        None
    }
}

// ---------- apps pinned to the Start panel (empty at first; added from right-click menus) ----------

static PINNED: Mutex<Vec<String>> = Mutex::new(Vec::new()); // paths of .lnk / .exe files, in the order they were added

fn pin_file() -> PathBuf {
    appdata_file("topbar-start.txt")
}

fn pinned_load() {
    let mut p = std::fs::read_to_string(pin_file()).map(|s| s.lines().filter(|l| !l.is_empty()).map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
    if p.is_empty() {
        // first start (a fresh PE): the Win11-style pinned grid defaults to our own components
        let own = winrust_common::exe_dir();
        let sys32 = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join("System32");
        for cand in [own.join("MICPE-Explorer.exe"), PathBuf::from("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), own.join("MICPE-Settings.exe"), own.join("MICPE-TaskMgr.exe"), sys32.join("cmd.exe"), sys32.join("regedit.exe")] {
            // hosted, our components live in this process: they exist even with no sibling exe on disk
            let s = cand.to_string_lossy();
            let ok = if winrust_common::host::hosted() && (s.starts_with("::{") || s.ends_with("MICPE-Explorer.exe") || s.ends_with("MICPE-Settings.exe") || s.ends_with("MICPE-TaskMgr.exe")) { true } else if s.starts_with("::{") { own.join("MICPE-Explorer.exe").is_file() } else { cand.is_file() };
            if ok { p.push(cand.to_string_lossy().into_owned()); }
        }
        let _ = std::fs::write(pin_file(), p.join("\n"));
    }
    *PINNED.lock().unwrap() = p;
}

fn wstr(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())])
}

pub fn start_pinned(path: &str) -> bool {
    PINNED.lock().unwrap().iter().any(|p| p.eq_ignore_ascii_case(path))
}

/// Files dropped on the open Start panel are added to it; the panel stays open and the new row pulses.
unsafe fn on_files(hw: HWND, hd: HDROP) {
    let n = DragQueryFileW(hd, u32::MAX, null_mut(), 0);
    let mut added = vec![];
    for i in 0..n {
        let len = DragQueryFileW(hd, i, null_mut(), 0) as usize;
        let mut b = vec![0u16; len + 1];
        DragQueryFileW(hd, i, b.as_mut_ptr(), b.len() as u32);
        let path = String::from_utf16_lossy(&b[..len]);
        if start_pin(&path) {
            added.push(std::path::Path::new(&path).file_stem().unwrap_or_default().to_string_lossy().to_string());
        }
    }
    DragFinish(hd);
    note(&match added.len() {
        0 => t!("Уже в Пуске", "Already in Start", ja: "すでにスタートにあります", pt: "Já está no Iniciar", zh: "已在开始菜单中").to_string(),
        1 => format!("Added to Start: {}", added[0]),
        n => format!("Added {n} items to Start"),
    });
    KillTimer(hw, 6);
    InvalidateRect(hw, null(), 0);
    force_fg(hw); // active again, so a later click elsewhere closes it as usual
}

/// Adds the app to the Start panel unless it is already there (a drop on the Start button). true = it was added.
pub fn start_pin(path: &str) -> bool {
    if start_pinned(path) {
        return false;
    }
    start_toggle(path);
    JUST.set((path.to_string(), unsafe { now_ms() }));
    true
}

pub fn is_open(k: Kind) -> bool {
    FLY.get() == Some(k)
}

pub fn any_open() -> bool {
    FLY.get().is_some()
}

/// Short status line shown at the bottom of the open panel (Start: "Added to Start: ...").
pub fn note(s: &str) {
    NOTE.set(s.to_string());
}

/// Adds the app to the Start panel, or removes it when it is already there.
pub fn start_toggle(path: &str) {
    let mut p = PINNED.lock().unwrap();
    match p.iter().position(|x| x.eq_ignore_ascii_case(path)) {
        Some(i) => {
            drop(p.remove(i));
            // Unpinning also removes the item from every label group.
            let mut tabs = TABS.lock().unwrap();
            for (_, items) in tabs.iter_mut() {
                items.retain(|x| !x.eq_ignore_ascii_case(path));
            }
            drop(tabs);
            tabs_save();
        }
        None => p.push(path.to_string()),
    }
    let _ = std::fs::write(pin_file(), p.join("\n"));
}

// ---------- custom Start tabs ----------

fn tabs_file() -> PathBuf {
    appdata_file("topbar-tabs.txt")
}

/// Tabs file format: a [name] line per tab, then one item path per line. Pure, so it is unit-tested.
fn parse_tabs(text: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let name = line[1..line.len() - 1].trim();
            if !name.is_empty() {
                out.push((name.to_string(), Vec::new()));
            }
        } else if let Some((_, items)) = out.last_mut() {
            items.push(line.to_string());
        }
    }
    out
}

fn serialize_tabs(tabs: &[(String, Vec<String>)]) -> String {
    tabs.iter().map(|(n, items)| format!("[{n}]\n{}", items.join("\n"))).collect::<Vec<_>>().join("\n")
}

fn tabs_create(tabs: &mut Vec<(String, Vec<String>)>, base: &str) -> usize {
    let mut name = base.to_string();
    let mut k = 2;
    while tabs.iter().any(|(n, _)| n.eq_ignore_ascii_case(&name)) {
        name = format!("{base}{k}");
        k += 1;
    }
    tabs.push((name, Vec::new()));
    tabs.len() - 1
}

fn tabs_add(tabs: &mut Vec<(String, Vec<String>)>, ci: usize, path: &str) -> bool {
    if ci >= tabs.len() {
        return false;
    }
    if tabs[ci].1.iter().any(|p| p.eq_ignore_ascii_case(path)) {
        return false;
    }
    // Moving a pinned item to a label: it leaves every other label first.
    for (_, items) in tabs.iter_mut() {
        items.retain(|p| !p.eq_ignore_ascii_case(path));
    }
    let Some((_, items)) = tabs.get_mut(ci) else { return false };
    items.push(path.to_string());
    true
}

fn tabs_remove(tabs: &mut Vec<(String, Vec<String>)>, ci: usize, path: &str) -> bool {
    let Some((_, items)) = tabs.get_mut(ci) else { return false };
    let before = items.len();
    items.retain(|p| !p.eq_ignore_ascii_case(path));
    items.len() != before
}

fn tabs_rename(tabs: &mut Vec<(String, Vec<String>)>, ci: usize, name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    let Some((n, _)) = tabs.get_mut(ci) else { return false };
    *n = name.to_string();
    true
}

fn tabs_delete(tabs: &mut Vec<(String, Vec<String>)>, ci: usize) -> bool {
    if ci >= tabs.len() {
        return false;
    }
    tabs.remove(ci);
    true
}

fn tabs_load() {
    *TABS.lock().unwrap() = std::fs::read_to_string(tabs_file()).map(|t| parse_tabs(&t)).unwrap_or_default();
}

fn tabs_save() {
    let text = serialize_tabs(&TABS.lock().unwrap());
    let _ = std::fs::write(tabs_file(), text);
}

fn active_tab() -> usize {
    let p = PREVIEW_TAB.load(Relaxed);
    if p != usize::MAX { p } else { ACTIVE_TAB.get() }
}

/// APPS indices of a custom tab's items; a target that no longer exists is skipped, never a crash.
fn tab_apps(ci: usize) -> Vec<usize> {
    let paths: Vec<String> = TABS.lock().unwrap().get(ci).map(|(_, items)| items.clone()).unwrap_or_default();
    let mut apps = APPS.lock().unwrap();
    paths
        .iter()
        .filter_map(|p| {
            let w = wide(p);
            if let Some(ai) = apps.iter().position(|a| a.1 == w) {
                return Some(ai);
            }
            let ok = p.starts_with("shell:") || p.starts_with("::{") || std::path::Path::new(p).is_file();
            if !ok {
                return None;
            }
            let stem = std::path::Path::new(p).file_stem().unwrap_or_default().to_string_lossy().to_string();
            let name: String = stem.chars().take(1).flat_map(char::to_uppercase).chain(stem.chars().skip(1)).collect();
            apps.push((name, w));
            Some(apps.len() - 1)
        })
        .collect()
}

/// APPS index for a pinned/label path, adding the app on demand like the pinned list does.
fn ensure_app(path: &str) -> Option<usize> {
    let w = wide(path);
    let mut apps = APPS.lock().unwrap();
    if let Some(ai) = apps.iter().position(|a| a.1 == w) {
        return Some(ai);
    }
    let low = path.to_lowercase();
    let own = low.ends_with("micpe-explorer.exe") || low.ends_with("micpe-settings.exe") || low.ends_with("micpe-taskmgr.exe");
    let ok = path.starts_with("shell:") || path.starts_with("::{") || path.starts_with("micpe-settings:") || (own && winrust_common::host::hosted()) || std::path::Path::new(path).is_file();
    if !ok {
        return None;
    }
    let name = if low.contains("20d04fe0-3aea-1069-a2d8-08002b30309d") {
        t!("Этот компьютер", "This PC", ja: "PC", pt: "Este PC", zh: "此电脑").to_string()
    } else if low.ends_with("micpe-explorer.exe") {
        t!("Проводник", "File Explorer", ja: "エクスプローラー", pt: "Explorador de Arquivos", zh: "文件资源管理器").to_string()
    } else if low.ends_with("micpe-settings.exe") {
        t!("Параметры", "Settings", ja: "設定", pt: "Configurações", zh: "设置").to_string()
    } else if low.ends_with("micpe-taskmgr.exe") {
        t!("Диспетчер задач", "Task Manager", ja: "タスク マネージャー", pt: "Gerenciador de Tarefas", zh: "任务管理器").to_string()
    } else {
        let stem = std::path::Path::new(path).file_stem().unwrap_or_default().to_string_lossy().to_string();
        stem.chars().take(1).flat_map(char::to_uppercase).chain(stem.chars().skip(1)).collect()
    };
    apps.push((name, w));
    Some(apps.len() - 1)
}

/// Pinned label groups for the Start home: the default "Pinned" group first (pinned items with no
/// label), then every custom label in file order. The visual form mirrors the all-apps letter
/// groups, with the label name as the group header instead of a letter.
fn pinned_groups() -> Vec<(String, Option<usize>, Vec<usize>)> {
    let tabs = TABS.lock().unwrap().clone();
    let labelled: std::collections::HashSet<String> = tabs.iter().flat_map(|(_, items)| items.iter().map(|p| p.to_lowercase())).collect();
    let mut out: Vec<(String, Option<usize>, Vec<usize>)> = Vec::new();
    let default_items: Vec<usize> = PINNED.lock().unwrap().iter().filter(|p| !labelled.contains(&p.to_lowercase())).filter_map(|p| ensure_app(p)).collect();
    out.push((t!("Закреплено", "Pinned", ja: "ピン留め", pt: "Fixados", zh: "固定").to_string(), None, default_items));
    for (ci, (name, _)) in tabs.iter().enumerate() {
        out.push((name.clone(), Some(ci), tab_apps(ci)));
    }
    out
}

/// Recommended apps for the Start home: the most launched unpinned apps (the usage counter search
/// ranking already keeps), else simply the first unpinned apps A-Z. Real apps only, never invented.
/// The bool marks "actually launched before", so the row can say so.
fn recommended() -> Vec<(usize, bool)> {
    let pinned: std::collections::HashSet<String> = PINNED.lock().unwrap().iter().map(|p| p.to_lowercase()).collect();
    let apps: Vec<(usize, String, String)> = APPS
        .lock()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(ai, a)| (ai, a.0.clone(), wstr(&a.1)))
        .filter(|(_, _, path)| {
            let low = path.to_lowercase();
            !pinned.contains(&low)
                && !low.starts_with("micpe-settings:") // settings pages are search fodder, not recommendations
                && (low.starts_with("shell:") || low.starts_with("::{") || [".lnk", ".exe", ".msc", ".cpl"].iter().any(|e| low.ends_with(e)))
        })
        .collect();
    let mut used: Vec<(u32, usize)> = apps.iter().map(|(ai, name, _)| (uses(&name.to_lowercase()), *ai)).filter(|(n, _)| *n > 0).collect();
    if used.is_empty() {
        return apps.into_iter().take(6).map(|(ai, _, _)| (ai, false)).collect();
    }
    used.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    used.into_iter().take(6).map(|(_, ai)| (ai, true)).collect()
}

/// One cell of the Win11 Start home, in unscrolled logical px (l, t, r, b). Paint, hit rects and
/// keyboard navigation all read this one layout, so they cannot drift apart.
#[derive(Clone, PartialEq)]
enum HomeCell {
    PinnedHeader,
    AllAppsBtn,
    Tile(usize, Option<usize>), // pinned-grid tile (APPS index, label index)
    Empty(Option<usize>),       // an empty pinned / label group hint
    RecHeader,
    Rec(usize, bool), // recommended app (APPS index, launched before)
    LabelHeader(usize),
    NewLabel,
}

fn home_layout() -> Vec<(HomeCell, (i32, i32, i32, i32))> {
    let (w, _) = size(Kind::Start);
    let right = w - CONTENT_X;
    let groups = pinned_groups();
    let mut out: Vec<(HomeCell, (i32, i32, i32, i32))> = Vec::new();
    let mut y = VIEW_TOP + 12;
    // 已固定 header with the 所有应用 > button on the right, like Win11.
    out.push((HomeCell::PinnedHeader, (CONTENT_X, y, right - 120, y + 28)));
    out.push((HomeCell::AllAppsBtn, (right - 112, y, right, y + 28)));
    y += 32;
    let grid = |out: &mut Vec<(HomeCell, (i32, i32, i32, i32))>, y: &mut i32, apps: &[usize], ci: Option<usize>| {
        if apps.is_empty() {
            out.push((HomeCell::Empty(ci), (CONTENT_X, *y, right, *y + 36)));
            *y += 36;
            return;
        }
        for (i, &ai) in apps.iter().enumerate() {
            let (col, row) = (i as i32 % GRID_COLS, i as i32 / GRID_COLS);
            let (l, t) = (CONTENT_X + col * TILE_W, *y + row * TILE_H);
            out.push((HomeCell::Tile(ai, ci), (l, t, l + TILE_W, t + TILE_H)));
        }
        *y += (apps.len() as i32 + GRID_COLS - 1) / GRID_COLS * TILE_H;
    };
    if let Some((_, _, apps)) = groups.first() {
        grid(&mut out, &mut y, apps, None);
    }
    // 推荐区: two columns of icon + name rows.
    let rec = recommended();
    if !rec.is_empty() {
        y += 16;
        out.push((HomeCell::RecHeader, (CONTENT_X, y, right, y + 28)));
        y += 32;
        let col_w = (right - CONTENT_X) / 2;
        for (i, &(ai, used)) in rec.iter().enumerate() {
            let (l, t) = (CONTENT_X + i as i32 % 2 * col_w, y + i as i32 / 2 * REC_H);
            out.push((HomeCell::Rec(ai, used), (l, t, l + col_w, t + REC_H)));
        }
        y += (rec.len() as i32 + 1) / 2 * REC_H;
    }
    // Custom label groups keep their data and menus, below the Win11 sections: a header (right-click
    // renames / deletes) over the same 6-column grid.
    for (name, ci, apps) in groups.iter().skip(1) {
        let _ = name;
        y += 16;
        out.push((HomeCell::LabelHeader(ci.unwrap_or(0)), (CONTENT_X, y, right, y + 28)));
        y += 32;
        grid(&mut out, &mut y, apps, *ci);
    }
    y += 12;
    out.push((HomeCell::NewLabel, (CONTENT_X, y, CONTENT_X + 160, y + 32)));
    out
}

fn home_max_scroll_of(layout: &[(HomeCell, (i32, i32, i32, i32))]) -> usize {
    let h = size(Kind::Start).1;
    let bottom = layout.iter().map(|(_, rc)| rc.3).max().unwrap_or(VIEW_TOP);
    (bottom + 16 - (h - FOOTER_H)).max(0) as usize
}

/// How far the home may scroll, in logical px.
fn home_max_scroll() -> usize {
    home_max_scroll_of(&home_layout())
}

/// The home cells intersecting the viewport, as scaled hit rects clipped to it.
fn home_visible() -> Vec<(HomeCell, RECT)> {
    let (w, h) = size(Kind::Start);
    let layout = home_layout();
    let s = SCROLL.get().min(home_max_scroll_of(&layout)) as i32;
    layout
        .into_iter()
        .filter_map(|(cell, (l, t, rr, b))| {
            let (t, b) = (t - s, b - s);
            (b > VIEW_TOP && t < h - FOOTER_H).then(|| (cell, r(l.max(0), t.max(VIEW_TOP), rr.min(w), b.min(h - FOOTER_H))))
        })
        .collect()
}

/// Keyboard-navigable home apps in layout order: (APPS index, unscrolled rect).
fn home_apps() -> Vec<(usize, (i32, i32, i32, i32))> {
    home_layout()
        .into_iter()
        .filter_map(|(cell, rc)| match cell {
            HomeCell::Tile(ai, _) | HomeCell::Rec(ai, _) => Some((ai, rc)),
            _ => None,
        })
        .collect()
}

/// Letter header for the all-apps list. ASCII letters group by themselves; common Chinese app-name
/// characters group by their pinyin initial (文件资源管理器 -> W, 设置 -> S); anything else is "#".
fn letter_key(name: &str) -> String {
    let Some(c) = name.chars().next() else { return "#".to_string() };
    if c.is_ascii_alphabetic() {
        return c.to_ascii_uppercase().to_string();
    }
    // Minimal pinyin-initial map for the characters common app names start with.
    let initial = match c {
        '安' | '爱' => 'A',
        '备' | '笔' | '编' | '表' | '播' | '办' | '帮' | '便' => 'B',
        '此' | '磁' | '程' | '词' | '彩' | '测' | '查' => 'C',
        '电' | '代' | '打' | '地' | '调' | '读' | '登' => 'D',
        '耳' => 'E',
        '放' | '辅' | '翻' | '服' | '分' | '防' | '附' => 'F',
        '工' | '个' | '更' | '购' | '管' | '高' => 'G',
        '回' | '画' | '会' | '幻' | '恢' | '护' | '航' => 'H',
        '计' | '记' | '讲' | '截' | '健' | '教' | '机' | '酒' => 'J',
        '控' | '开' => 'K',
        '蓝' | '浏' | '录' | '旅' | '联' | '聊' => 'L',
        '命' | '媒' | '门' => 'M',
        '粘' | '闹' | '内' => 'N',
        '屏' | '票' | '拼' => 'P',
        '钱' | '清' | '驱' | '启' => 'Q',
        '任' | '日' | '软' | '热' => 'R',
        '设' | '视' | '声' | '筛' | '扫' | '商' | '时' | '输' | '数' | '社' | '手' => 'S',
        '图' | '天' | '同' | '通' | '提' => 'T',
        '文' | '网' | '微' | '外' | '无' => 'W',
        '系' | '显' | '相' | '下' | '新' | '学' | '虚' | '写' | '修' => 'X',
        '音' | '游' | '邮' | '阅' | '远' | '演' | '压' | '银' | '运' | '影' => 'Y',
        '照' | '注' | '桌' | '主' | '字' | '支' | '智' | '中' | '重' | '终' => 'Z',
        _ => return "#".to_string(),
    };
    initial.to_string()
}

#[derive(Clone, PartialEq)]
enum AllRow {
    Letter(String),
    Row(StartRow),
}

fn all_rows_grouped() -> Vec<AllRow> {
    let rows = start_rows_all();
    let f = filtered();
    let apps = APPS.lock().unwrap();
    let folders = FOLDERS.lock().unwrap();
    let mut out = Vec::new();
    let mut last = String::new();
    for row in rows {
        let name = match row {
            StartRow::App(i) | StartRow::Child(i) => f.get(i).and_then(|&ai| apps.get(ai)).map(|a| a.0.clone()).unwrap_or_default(),
            StartRow::Folder(fi) => folders.get(fi).map(|x| x.0.clone()).unwrap_or_default(),
        };
        let key = letter_key(&name);
        if key != last {
            out.push(AllRow::Letter(key.clone()));
            last = key;
        }
        out.push(AllRow::Row(row));
    }
    out
}

fn all_row_h(row: &AllRow) -> i32 {
    match row { AllRow::Letter(_) => 30, AllRow::Row(_) => 40 }
}

fn all_visible() -> Vec<(AllRow, RECT)> {
    let (w, h) = size(Kind::Start);
    let rows = all_rows_grouped();
    let s = SCROLL.get().min(all_max_scroll());
    let mut y = LIST_Y;
    let mut out = Vec::new();
    for row in rows.into_iter().skip(s) {
        let rh = all_row_h(&row);
        if y + rh > h - FOOTER_H {
            break;
        }
        out.push((row, r(CONTENT_X, y, w - CONTENT_X, y + rh)));
        y += rh;
    }
    out
}

fn all_max_scroll() -> usize {
    let h = size(Kind::Start).1;
    let rows = all_rows_grouped();
    let total: i32 = rows.iter().map(all_row_h).sum();
    let view = h - FOOTER_H - LIST_Y;
    if total <= view {
        return 0;
    }
    let mut acc = 0;
    for (i, row) in rows.iter().enumerate() {
        if total - acc <= view {
            return i;
        }
        acc += all_row_h(row);
    }
    rows.len().saturating_sub(1)
}

fn filtered() -> Vec<usize> {
    let q = QUERY.with_borrow(|q| q.to_lowercase());
    let mut apps = APPS.lock().unwrap();
    if q.is_empty() {
        let pinned = PINNED.lock().unwrap();
        // nothing pinned yet: every app, A to Z, like Windows' "All apps" (an empty Start read as "no apps found", #72)
        if pinned.is_empty() {
            return (0..apps.len()).collect();
        }
        // nothing typed: what the user pinned (an app that is not a Start menu shortcut joins the list on demand), then the
        // rest, so one pinned app does not hide all the others (#273)
        let mut v: Vec<usize> = pinned
            .iter()
            .map(|p| {
                let w = wide(p);
                apps.iter().position(|a| a.1 == w).unwrap_or_else(|| {
                    let stem = std::path::Path::new(p).file_stem().unwrap_or_default().to_string_lossy().to_string();
                    let name: String = stem.chars().take(1).flat_map(char::to_uppercase).chain(stem.chars().skip(1)).collect();
                    apps.push((name, w));
                    apps.len() - 1
                })
            })
            .collect();
        v.extend((0..apps.len()).filter(|i| !v.contains(i)).collect::<Vec<_>>());
        return v;
    }
    // typed in the wrong layout: those matches come after the direct ones
    let fq = flip_layout(&q);
    let mut v: Vec<(u8, u32, usize)> = apps
        .iter()
        .enumerate()
        .filter_map(|(i, a)| {
            let n = a.0.to_lowercase();
            let s = score(&n, &q).or_else(|| score(&n, &fq).map(|s| s + 4))?;
            Some((s, u32::MAX - uses(&n), i))
        })
        .collect();
    v.sort_unstable(); // best match, then most launched, then alphabetical (the list is sorted by name)
    v.into_iter().map(|x| x.2).collect()
}

/// One row of the all-apps list: an app, a folder, or an app inside an open folder.
/// App/Child carry a filtered-list index, Folder a FOLDERS index.
#[derive(Clone, Copy, PartialEq, Debug)]
enum StartRow {
    App(usize),
    Folder(usize),
    Child(usize),
}

/// Merges top-level apps and folders into one A-Z list; an expanded folder's apps follow it, indented.
/// Pure, so the expansion logic is unit-tested without the shell.
fn merge_rows(apps: &[(String, usize)], folders: &[(String, Vec<usize>)], expanded: &[bool]) -> Vec<StartRow> {
    let mut items: Vec<(String, StartRow)> = Vec::new();
    for (n, i) in apps {
        items.push((n.to_lowercase(), StartRow::App(*i)));
    }
    for (fi, (n, _)) in folders.iter().enumerate() {
        items.push((n.to_lowercase(), StartRow::Folder(fi)));
    }
    items.sort_by(|a, b| (letter_key(&a.0), &a.0).cmp(&(letter_key(&b.0), &b.0)));
    let mut out = Vec::new();
    for (_, row) in items {
        out.push(row);
        if let StartRow::Folder(f) = row {
            if expanded.get(f).copied().unwrap_or(false) {
                out.extend(folders[f].1.iter().map(|&c| StartRow::Child(c)));
            }
        }
    }
    out
}

/// The all-apps rows as they stand: top-level apps (not in a folder) and folders, A-Z.
/// The pinned home hides pinned apps from the list (they are in the grid); the all-apps tab shows all.
fn start_rows() -> Vec<StartRow> {
    start_rows_impl(false)
}

fn start_rows_all() -> Vec<StartRow> {
    start_rows_impl(true)
}

fn start_rows_impl(include_pinned: bool) -> Vec<StartRow> {
    let f = filtered();
    let pc = if include_pinned { 0 } else { pinned_count().min(f.len()) };
    let apps = APPS.lock().unwrap();
    let folders = FOLDERS.lock().unwrap();
    let inv: HashMap<usize, usize> = f.iter().enumerate().map(|(fi, &ai)| (ai, fi)).collect();
    let in_folder: std::collections::HashSet<usize> = folders.iter().flat_map(|(_, k)| k.iter().copied()).collect();
    let top: Vec<(String, usize)> = f.iter().enumerate().skip(pc).filter(|(_, ai)| !in_folder.contains(ai)).filter_map(|(fi, &ai)| apps.get(ai).map(|a| (a.0.clone(), fi))).filter(|(n, _)| !folders.iter().any(|(fn_, _)| fn_.eq_ignore_ascii_case(n))).collect(); // an app named like its folder (Administrative Tools) would double the folder row
    let frows: Vec<(String, Vec<usize>)> = folders.iter().map(|(n, kids)| (n.clone(), kids.iter().filter_map(|ai| inv.get(ai).copied()).collect())).collect();
    let expanded: Vec<bool> = (0..folders.len()).map(|i| EXPANDED.with_borrow(|s| s.contains(&i)) || (PREVIEW_EXPAND_FIRST.load(Relaxed) && i == 0)).collect();
    merge_rows(&top, &frows, &expanded)
}

/// The built-in panel through the video driver (`\\.\LCD`, what Windows' own slider talks to): needs no admin rights and no
/// PowerShell. IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS 0x230498 answers (policy, AC %, DC %); IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS
/// 0x23049C takes the same three bytes (policy 3: both). No panel (a desktop PC) = the open fails.
fn lcd_io(code: u32, input: Option<[u8; 3]>) -> Option<[u8; 3]> {
    use windows_sys::Win32::{
        Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
        System::IO::DeviceIoControl,
    };
    unsafe {
        let h = CreateFileW(wide(r"\\.\LCD").as_ptr(), 0xC000_0000, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut());
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let (mut out, mut n) = ([0u8; 3], 0u32);
        let ok = match input {
            Some(i) => DeviceIoControl(h, code, i.as_ptr().cast(), 3, null_mut(), 0, &mut n, null_mut()),
            None => DeviceIoControl(h, code, null(), 0, out.as_mut_ptr().cast(), 3, &mut n, null_mut()),
        } != 0;
        CloseHandle(h);
        ok.then_some(out)
    }
}

fn read_brightness() {
    std::thread::spawn(|| {
        let ac = unsafe {
            let mut s: windows_sys::Win32::System::Power::SYSTEM_POWER_STATUS = zeroed();
            windows_sys::Win32::System::Power::GetSystemPowerStatus(&mut s) != 0 && s.ACLineStatus == 1
        };
        let v = lcd_io(0x23_0498, None).map(|b| if ac { b[1] } else { b[2] } as i32).filter(|v| *v <= 100).or_else(|| {
            // no answer from the driver: WMI (some panels only show up there)
            crate::wmi::int(r"root\WMI", "SELECT CurrentBrightness FROM WmiMonitorBrightness", "CurrentBrightness")
        });
        BRIGHT.store(v.unwrap_or(-1), Relaxed);
    });
}

fn set_brightness(v: i32) {
    std::thread::spawn(move || {
        let b = v.clamp(0, 100) as u8;
        if lcd_io(0x23_049C, Some([3, b, b])).is_none() {
            crate::wmi::set_brightness(b);
        }
    });
}

/// Runs `f` for every Wi-Fi adapter with one open WLAN handle.
unsafe fn for_each_wlan(mut f: impl FnMut(HANDLE, &windows_sys::core::GUID)) {
    let (mut h, mut ver) = (null_mut(), 0u32);
    if WlanOpenHandle(2, null(), &mut ver, &mut h) != 0 {
        return;
    }
    let mut list: *mut WLAN_INTERFACE_INFO_LIST = null_mut();
    if WlanEnumInterfaces(h, null(), &mut list) == 0 {
        let l = &*list;
        for i in 0..l.dwNumberOfItems as usize {
            f(h, &(*l.InterfaceInfo.as_ptr().add(i)).InterfaceGuid);
        }
        WlanFreeMemory(list as *const _);
    }
    WlanCloseHandle(h, null());
}

/// Runs `f` with an open WLAN handle for the adapter `g`.
unsafe fn with_iface<T>(g: &windows_sys::core::GUID, f: impl FnOnce(HANDLE, &windows_sys::core::GUID) -> T) -> Option<T> {
    let (mut h, mut ver) = (null_mut(), 0u32);
    if WlanOpenHandle(2, null(), &mut ver, &mut h) != 0 {
        return None;
    }
    let r = f(h, g);
    WlanCloseHandle(h, null());
    Some(r)
}

/// The visible networks and the current connection of one adapter.
/// Windows 11 24H2 hides the networks around while location access is off for desktop apps (#279).
static NO_ACCESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

unsafe fn read_one(h: HANDLE, g: &windows_sys::core::GUID) -> (Vec<Net>, Option<Conn>) {
    {
        let mut out: Vec<Net> = Vec::new();
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = null_mut();
        let err = WlanGetAvailableNetworkList(h, g, 0, null(), &mut list);
        NO_ACCESS.store(err == ERROR_ACCESS_DENIED, Relaxed);
        if err == 0 {
            let l = &*list;
            for i in 0..l.dwNumberOfItems as usize {
                let n = &*l.Network.as_ptr().add(i);
                let ssid = String::from_utf8_lossy(&n.dot11Ssid.ucSSID[..n.dot11Ssid.uSSIDLength as usize]).to_string();
                if ssid.is_empty() {
                    continue;
                }
                let pn = String::from_utf16_lossy(&n.strProfileName[..n.strProfileName.iter().position(|&c| c == 0).unwrap_or(0)]);
                let net = Net { ssid, q: n.wlanSignalQuality as i32, secure: n.bSecurityEnabled != 0, profile: (n.dwFlags & 2 != 0 && !pn.is_empty()).then_some(pn), connected: n.dwFlags & 1 != 0, auth: n.dot11DefaultAuthAlgorithm as i32, g: *g };
                match out.iter_mut().find(|o| o.ssid == net.ssid) {
                    Some(o) if o.q < net.q => *o = net,
                    Some(_) => {}
                    None => out.push(net),
                }
            }
            WlanFreeMemory(list as *const _);
        }
        out.sort_by_key(|n| (!n.connected, -n.q));
        let (mut size, mut data) = (0u32, null_mut());
        let conn = (WlanQueryInterface(h, g, wlan_intf_opcode_current_connection, null(), &mut size, &mut data, null_mut()) == 0).then(|| {
            let at = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
            let a = &at.wlanAssociationAttributes;
            let ssid = String::from_utf8_lossy(&a.dot11Ssid.ucSSID[..a.dot11Ssid.uSSIDLength as usize]).to_string();
            let c = Conn { ssid, auth: at.wlanSecurityAttributes.dot11AuthAlgorithm as i32, q: a.wlanSignalQuality as i32, rx: a.ulRxRate / 1000, tx: a.ulTxRate / 1000, phy: phy_name(a.dot11PhyType as i32) };
            WlanFreeMemory(data);
            c
        });
        // the network we are on can be missing from the scan list (hidden / not rescanned yet): show it anyway
        if let Some(c) = &conn {
            match out.iter().position(|n| n.ssid == c.ssid) {
                Some(i) => {
                    out[i].connected = true;
                    out.swap(0, i);
                }
                None => out.insert(0, Net { ssid: c.ssid.clone(), q: c.q, secure: c.auth != 1, profile: Some(c.ssid.clone()), connected: true, auth: c.auth, g: *g }),
            }
        }
        (out, conn)
    }
}

unsafe fn read_nets() {
    let mut nets: Vec<Net> = vec![];
    let mut conn: Option<Conn> = None;
    for_each_wlan(|h, g| {
        let (o, c) = read_one(h, g);
        for n in o {
            // one entry per network: the adapter that is connected to it, else the one with the better signal
            match nets.iter_mut().find(|x| x.ssid == n.ssid) {
                Some(x) if (n.connected && !x.connected) || (!x.connected && x.q < n.q) => *x = n,
                Some(_) => {}
                None => nets.push(n),
            }
        }
        if conn.is_none() {
            conn = c;
        }
    });
    nets.sort_by_key(|n| (!n.connected, -n.q));
    nets.truncate(7);
    NETS.set(nets);
    CONN.set(conn);
    // the joining animation ends when the network shows up as connected, or gives up after 25 s
    let on = NETS.with_borrow(|n| n.iter().find(|n| n.connected).map(|n| n.ssid.clone()));
    if let Some((ssid, t0)) = CONNECTING.with_borrow(|c| c.clone()) {
        if on.as_deref() == Some(ssid.as_str()) {
            CONNECTING.set(None);
            NOTE.set(String::new());
        } else if now_ms().saturating_sub(t0) > 25_000 {
            CONNECTING.set(None);
            NOTE.set(tf!("Не удалось подключиться к «{ssid}»", "Could not connect to “{ssid}”", ja: "「{ssid}」に接続できませんでした", pt: "Não foi possível conectar a “{ssid}”", zh: "无法连接到“{ssid}”"));
        }
    }
}

unsafe fn start_connecting(ssid: &str) {
    CONNECTING.set(Some((ssid.to_string(), now_ms())));
    NOTE.set(String::new());
}

/// Deletes the saved profile of `ssid` (Windows drops the connection if it is the current one).
unsafe fn forget(ssid: &str) {
    let Some(p) = NETS.with_borrow(|n| n.iter().find(|n| n.ssid == ssid).and_then(|n| n.profile.clone())) else { return };
    let w = wide(&p);
    let mut ok = false;
    for_each_wlan(|h, g| ok |= WlanDeleteProfile(h, g, w.as_ptr(), null()) == 0);
    NOTE.set(if ok { tf!("Сеть «{ssid}» забыта", "Forgot “{ssid}”", ja: "「{ssid}」を削除しました", pt: "“{ssid}” esquecida", zh: "已忘记“{ssid}”") } else { tf!("Не удалось забыть «{ssid}»", "Could not forget “{ssid}”", ja: "「{ssid}」を削除できませんでした", pt: "Não foi possível esquecer “{ssid}”", zh: "无法忘记“{ssid}”") });
    read_nets();
}

unsafe fn wifi_connect(profile: &str, g: &windows_sys::core::GUID) {
    let p = wide(profile);
    with_iface(g, |h, g| {
        let params = WLAN_CONNECTION_PARAMETERS { wlanConnectionMode: wlan_connection_mode_profile, strProfile: p.as_ptr(), pDot11Ssid: null_mut(), pDesiredBssidList: null_mut(), dot11BssType: dot11_BSS_type_any, dwFlags: 0 };
        WlanConnect(h, g, &params, null());
    });
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Saves a profile for a new network and connects. shortcut: only open and WPA/WPA2/WPA3 personal (password) networks; enterprise ones go to Windows settings.
unsafe fn wifi_join(n: &Net, pass: &str) {
    let (auth, key) = match n.auth {
        1 => ("open", String::new()),
        4 => ("WPAPSK", pass.into()),
        7 => ("WPA2PSK", pass.into()),
        _ => ("WPA3SAE", pass.into()),
    };
    let sec = if auth == "open" {
        "<authEncryption><authentication>open</authentication><encryption>none</encryption><useOneX>false</useOneX></authEncryption>".to_string()
    } else {
        format!("<authEncryption><authentication>{auth}</authentication><encryption>AES</encryption><useOneX>false</useOneX></authEncryption><sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>", esc(&key))
    };
    let name = esc(&n.ssid);
    let xml = format!("<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\"><name>{name}</name><SSIDConfig><SSID><name>{name}</name></SSID></SSIDConfig><connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security>{sec}</security></MSM></WLANProfile>");
    let x = wide(&xml);
    let mut reason = 0u32;
    let ok = with_iface(&n.g, |h, g| WlanSetProfile(h, g, 0, x.as_ptr(), null(), 1, null_mut(), &mut reason) == 0).unwrap_or(false);
    if ok {
        wifi_connect(&n.ssid, &n.g);
        start_connecting(&n.ssid);
    } else {
        NOTE.set(t!("Не удалось сохранить сеть (неверный формат пароля?)", "Could not save the network (wrong password format?)", ja: "ネットワークを保存できませんでした (パスワードの形式が違いませんか?)", pt: "Não foi possível salvar a rede (formato de senha errado?)", zh: "无法保存网络（密码格式有误？）").into());
    }
}

// ---------- geometry ----------

const CAL_H: i32 = 340; // the month
const NOTES_H: i32 = 40 + 56 * crate::notif::ROWS as i32 + 8; // the notifications below it (#126)

/// The dismiss button of notification row `i`.
fn note_x(w: i32, i: i32) -> RECT {
    r(w - 48, CAL_H + 48 + 56 * i, w - 20, CAL_H + 76 + 56 * i)
}

fn size(k: Kind) -> (i32, i32) {
    match k {
        Kind::Quick => (360, 252 + 44 * sliders()),
        Kind::Cal => (330, CAL_H + NOTES_H),
        Kind::Wifi => (360, wifi_rows().2),
        Kind::Start => (640, 660),
        Kind::Menu => (MW, menu_rows().1),
    }
}

/// Wi-Fi panel rows in logical px: (top, bottom) per network (the connected one is a taller card),
/// y of the "Other networks" label, and the panel height.
fn wifi_rows() -> (Vec<(i32, i32)>, Option<i32>, i32) {
    NETS.with_borrow(|n| {
        let (mut y, mut rows, mut label) = (64, vec![], None);
        for net in n.iter() {
            if net.connected {
                rows.push((y, y + 60));
                y += 74;
            } else {
                if label.is_none() {
                    label = Some(y);
                    y += 26;
                }
                rows.push((y, y + 46));
                y += 46;
            }
        }
        (rows, label, y + if n.is_empty() { 70 } else { 10 } + 44)
    })
}

/// Quick settings metrics (360-wide panel): 12 px margins, three 108x64 tiles with 6 px gaps,
/// labels under them, then the volume slider. Only Wi-Fi / Bluetooth / Accessibility + volume.
const TILES: u8 = 3; // Wi-Fi, Bluetooth, Accessibility (volume is the slider below)
const Q_PAD: i32 = 12;
const Q_TILE_W: i32 = 108;
const Q_TILE_H: i32 = 64;

// the tiles can be dragged into another order (#166)
thread_local! {
    static ORDER: Cell<Option<[u8; TILES as usize]>> = const { Cell::new(None) }; // tile ids by place, read on first use
    // the tile the button went down on, where it went down and where the pointer is now (client px)
    static TILE_GRAB: Cell<Option<(u8, (i32, i32), (i32, i32))>> = const { Cell::new(None) };
    static TILE_POS: Cell<[(f32, f32); TILES as usize]> = const { Cell::new([(0.0, 0.0); TILES as usize]) }; // where each is drawn, unscaled
    static TILE_T: Cell<u64> = const { Cell::new(0) }; // when they were last drawn
}

fn order_file() -> std::path::PathBuf {
    winrust_common::data_dir().join("tiles.txt")
}

/// The saved order; unknown and repeated ids are skipped and tiles it does not name follow in their usual order.
fn parse_order(s: &str) -> [u8; TILES as usize] {
    let mut v: Vec<u8> = vec![];
    for id in s.split_whitespace().filter_map(|w| w.parse().ok()).chain(0..TILES) {
        if id < TILES && !v.contains(&id) {
            v.push(id);
        }
    }
    std::array::from_fn(|i| v[i])
}

/// The dragged tile takes the target's place; the ones in between move up.
fn moved(mut o: [u8; TILES as usize], tile: u8, onto: u8) -> [u8; TILES as usize] {
    let at = |id: u8| o.iter().position(|&x| x == id);
    if let (Some(a), Some(b)) = (at(tile), at(onto)) {
        if a < b { o[a..=b].rotate_left(1) } else { o[b..=a].rotate_right(1) }
    }
    o
}

fn order() -> [u8; TILES as usize] {
    ORDER.get().unwrap_or_else(|| {
        let o = parse_order(&std::fs::read_to_string(order_file()).unwrap_or_default());
        ORDER.set(Some(o));
        o
    })
}

fn set_order(o: [u8; TILES as usize]) {
    ORDER.set(Some(o));
    let f = order_file();
    let _ = f.parent().map(std::fs::create_dir_all);
    let _ = std::fs::write(f, o.map(|i| i.to_string()).join(" "));
}

/// Top left of grid place `p`, in unscaled pixels.
fn slot(p: usize) -> (i32, i32) {
    (Q_PAD + (Q_TILE_W + 6) * (p % 3) as i32, 16 + 104 * (p / 3) as i32)
}

/// Top left of a tile, in unscaled pixels.
fn tile_at(id: u8) -> (i32, i32) {
    slot(order().iter().position(|&x| x == id).unwrap_or(0))
}

/// The tile whose place is under client point `x, y`.
fn tile_under(x: i32, y: i32) -> Option<u8> {
    (0..TILES).find(|&i| {
        let (l, t) = tile_at(i);
        let rc = r(l, t, l + Q_TILE_W, t + Q_TILE_H + 12);
        x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
    })
}

/// The pointer went far enough from where the button went down for a drag, not a click.
fn dragging(g: (u8, (i32, i32), (i32, i32))) -> bool {
    let (_, (dx, dy), (x, y)) = g;
    (x - dx).abs().max((y - dy).abs()) > sc(4)
}

/// One step of a glide toward `to`: frame-rate independent, about 90% of the way in 160 ms.
fn glide(from: f32, to: f32, dt: f32) -> f32 {
    if dt > 100.0 { to } else { to + (from - to) * (-dt / 70.0).exp() }
}

/// Where each tile is drawn this frame, unscaled: the dragged one under the pointer, the others gliding to the places
/// they would take if it were dropped now; after the drop it glides into its new place.
unsafe fn tiles_drawn() -> [(i32, i32); TILES as usize] {
    let now = now_ms();
    let dt = now.saturating_sub(TILE_T.replace(now)) as f32; // a long gap (the panel just opened) snaps them in place
    let grab = TILE_GRAB.get().filter(|&g| dragging(g));
    let o = match grab {
        Some((t, _, (x, y))) => tile_under(x, y).map_or(order(), |u| moved(order(), t, u)),
        None => order(),
    };
    let mut pos = TILE_POS.get();
    for (id, p) in pos.iter_mut().enumerate() {
        let to = match grab {
            Some((t, (dx, dy), (x, y))) if t as usize == id => {
                let (l, tp) = tile_at(t);
                let s = sc(100) as f32 / 100.0;
                (l as f32 + (x - dx) as f32 / s, tp as f32 + (y - dy) as f32 / s)
            }
            _ => {
                let (l, tp) = slot(o.iter().position(|&x| x as usize == id).unwrap_or(0));
                (l as f32, tp as f32)
            }
        };
        if grab.is_some_and(|g| g.0 as usize == id) {
            *p = to;
        } else {
            *p = (glide(p.0, to.0, dt), glide(p.1, to.1, dt));
            if (p.0 - to.0).abs() > 0.3 || (p.1 - to.1).abs() > 0.3 {
                BUSY.set(true);
            } else {
                *p = to;
            }
        }
    }
    TILE_POS.set(pos);
    pos.map(|(x, y)| (x.round() as i32, y.round() as i32))
}
const SL_TOP: i32 = 132; // the volume slider's row, under the tiles and their labels
const MEDIA_H: i32 = 68; // the player card (and its gap) under the sliders

/// The player card: under the sliders, above the footer.
fn media_card(w: i32) -> RECT {
    let t = SL_TOP + 44 * sliders() + 12;
    r(Q_PAD, t, w - Q_PAD, t + MEDIA_H - 8)
}

fn sliders() -> i32 {
    1 + i32::from(BRIGHT.load(Relaxed) >= 0) // volume, plus brightness when the hardware reports it
}

const CTX_W: i32 = 196; // right-click menu width, logical px
const CTX_ROW: i32 = 34;

/// The right-click menu's items for a network: (label, what it does: 0 connect, 1 disconnect, 2 forget, 3 known networks).
fn ctx_items(ssid: &str) -> Vec<(&'static str, u8)> {
    NETS.with_borrow(|n| {
        let Some(n) = n.iter().find(|n| n.ssid == ssid) else { return vec![] };
        let mut v = vec![if n.connected { (t!("Отключиться", "Disconnect", ja: "切断", pt: "Desconectar", zh: "断开连接"), 1) } else { (t!("Подключиться", "Connect", ja: "接続", pt: "Conectar", zh: "连接"), 0) }];
        if n.profile.is_some() {
            v.push((t!("Забыть сеть", "Forget network", ja: "ネットワークを削除", pt: "Esquecer rede", zh: "忘记网络"), 2));
        }
        v.push((t!("Известные сети…", "Known networks…", ja: "既知のネットワーク…", pt: "Redes conhecidas…", zh: "已知网络…"), 3));
        v
    })
}

fn ctx_rects() -> Vec<(RECT, Act)> {
    CTX.with_borrow(|c| match c {
        Some((ssid, x, y, _)) => (0..ctx_items(ssid).len() as i32).map(|j| (RECT { left: x + sc(6), top: y + sc(6 + CTX_ROW * j), right: x + sc(CTX_W - 6), bottom: y + sc(6 + CTX_ROW * (j + 1)) }, Act::Ctx(j as u8))).collect(),
        None => vec![],
    })
}

fn r(l: i32, t: i32, rr: i32, b: i32) -> RECT {
    RECT { left: sc(l), top: sc(t), right: sc(rr), bottom: sc(b) }
}

/// The tile's corner button: Wi-Fi's network list, the settings pages of Bluetooth and the hotspot.
fn more(tile: u8) -> Option<Act> {
    match tile {
        0 => Some(Act::WifiMore), // only Wi-Fi carries the split chevron, like Win11
        _ => None,
    }
}

fn pinned_count() -> usize {
    PINNED.lock().unwrap().len()
}

/// How far the Start list may scroll in its current mode.
fn start_max_scroll() -> usize {
    if QUERY.with_borrow(|q| !q.is_empty()) {
        return filtered().len().saturating_sub(ROWS);
    }
    match active_tab() {
        0 => home_max_scroll(),
        _ => all_max_scroll(),
    }
}

fn rects(k: Kind) -> Vec<(RECT, Act)> {
    let (w, h) = size(k);
    match k {
        Kind::Quick => {
            // a 3x3 grid of tiles; Wi-Fi, Bluetooth and the hotspot have a round "more" button in the corner (found first: act_at searches backwards)
            let mut v = vec![];
            for i in 0..TILES {
                let (tl, tt) = tile_at(i);
                v.push((r(tl, tt, tl + Q_TILE_W, tt + Q_TILE_H + 36), Act::Tile(i)));
                if let Some(a) = more(i) {
                    v.push((r(tl + Q_TILE_W - 34, tt, tl + Q_TILE_W, tt + Q_TILE_H), a));
                }
            }
            let y = SL_TOP;
            v.push((r(Q_PAD, y, Q_PAD + 40, y + 44), Act::Mute));
            v.push((r(60, y, w - 60, y + 44), Act::VolSlide));
            v.push((r(w - 52, y, w - Q_PAD, y + 44), Act::Settings("ms-settings:sound")));
            if BRIGHT.load(Relaxed) >= 0 {
                v.push((r(60, y + 44, w - Q_PAD, y + 88), Act::BrightSlide));
            }
            v.push((r(w - 52, h - 40, w - Q_PAD, h - 4), Act::Settings("ms-settings:personalization")));
            v
        }
        Kind::Cal => {
            let mut v = vec![(r(w - 84, 10, w - 52, 42), Act::CalPrev), (r(w - 48, 10, w - 16, 42), Act::CalNext), (r(16, 10, w - 100, 42), Act::CalToday)];
            if let Some(list) = crate::notif::LIST.lock().unwrap().as_ref().filter(|l| !l.is_empty()) {
                v.push((r(w - 110, CAL_H + 6, w - 16, CAL_H + 34), Act::NoteClear));
                v.extend(list.iter().take(crate::notif::ROWS).enumerate().map(|(i, n)| (note_x(w, i as i32), Act::Note(n.id))));
            }
            v
        }
        Kind::Wifi => {
            let rows = wifi_rows().0;
            let mut v: Vec<_> = rows.iter().enumerate().map(|(i, &(t, b))| (r(12, t, w - 12, b), Act::Net(i))).collect();
            if let Some(i) = NETS.with_borrow(|n| n.iter().position(|n| n.connected)) {
                let (t, b) = rows[i];
                v.push((r(w - 12 - 108, t + 14, w - 24, b - 14), Act::NetOff));
            }
            v.push((r(w - 58, 18, w - 16, 42), Act::WifiSwitch));
            v.push((r(12, h - 44, w - 12, h - 8), Act::Settings("ms-settings:network-wifi")));
            v.extend(ctx_rects()); // last: on top of the rows
            v
        }
        Kind::Menu => {
            let heads: Vec<bool> = MITEMS.with_borrow(|m| m.iter().map(|it| it.head).collect());
            menu_rows().0.into_iter().enumerate().filter(|(i, _)| !heads[*i]).map(|(i, (t, b))| (r(6, t, w - 6, b), Act::Menu(i as u8))).collect()
        }
        Kind::Start => {
            let f = filtered();
            let mut v: Vec<_> = vec![];
            if QUERY.with_borrow(|q| q.is_empty()) {
                match active_tab() {
                    0 => {
                        // Win11 home: pinned grid + recommended + label groups, one scrolling layout.
                        for (cell, rc) in home_visible() {
                            let act = match cell {
                                HomeCell::AllAppsBtn => Act::Tab(1),
                                HomeCell::Tile(ai, ci) => Act::GroupApp(ai, ci),
                                HomeCell::Rec(ai, _) => Act::RecApp(ai),
                                HomeCell::LabelHeader(ci) => Act::GroupHeader(Some(ci)),
                                HomeCell::Empty(ci) => Act::GroupHeader(ci),
                                HomeCell::NewLabel => Act::TabNew,
                                HomeCell::PinnedHeader | HomeCell::RecHeader => continue,
                            };
                            v.push((rc, act));
                        }
                    }
                    _ => {
                        // All apps: back to home, title, new-label entry, letter-grouped list.
                        v.push((r(CONTENT_X, 72, CONTENT_X + 88, 104), Act::Tab(0)));
                        v.push((r(w - CONTENT_X - 160, 72, w - CONTENT_X, 104), Act::TabNew));
                        for (row, rc) in all_visible() {
                            if let AllRow::Row(sr) = row {
                                let act = match sr {
                                    StartRow::App(i) => Act::App(i),
                                    StartRow::Child(i) => Act::Child(i),
                                    StartRow::Folder(fi) => Act::Folder(fi),
                                };
                                v.push((rc, act));
                            }
                        }
                    }
                }
            } else {
                let s = SCROLL.get();
                v.extend((0..ROWS).filter(|i| s + i < f.len()).map(|i| (r(CONTENT_X, RESULT_Y + 40 * i as i32, w - CONTENT_X, RESULT_Y + 40 * (i as i32 + 1)), Act::App(s + i))));
            }
            // footer: user on the left (paint only), one power button opening the power submenu
            v.push((r(w - 76, h - 56, w - 32, h - 8), Act::Power(9)));
            v.push((r(w - 68, SEARCH_Y + 2, w - 36, SEARCH_Y + SEARCH_H - 2), Act::Keyboard)); // inside the search field, at its right end
            v
        }
    }
}

fn act_at(k: Kind, x: i32, y: i32) -> Option<(RECT, Act)> {
    rects(k).into_iter().rev().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
}

// ---------- open / close ----------

pub fn init(hi: HINSTANCE) {
    pinned_load();
    tabs_load();
    if TABS.lock().unwrap().is_empty() {
        // A fresh PE gets a second label group out of the box, so the grouped home is visible at once.
        let sys32 = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join("System32");
        let ci = tabs_create(&mut TABS.lock().unwrap(), t!("Инструменты", "Tools", ja: "ツール", pt: "Ferramentas", zh: "工具"));
        for p in [sys32.join("cmd.exe"), sys32.join("regedit.exe")] {
            if start_pinned(&p.to_string_lossy()) {
                tabs_add(&mut TABS.lock().unwrap(), ci, &p.to_string_lossy());
            }
        }
        tabs_save();
    }
    unsafe {
        let class = wide("topbar_fly");
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: hi, hCursor: LoadCursorW(null_mut(), IDC_ARROW), lpszClassName: class.as_ptr(), ..zeroed() };
        RegisterClassW(&wc);
    }
}

/// One row of a menu flyout: a label (with a window's icon when it stands for a window), a dim keyboard hint on the right,
/// a dot when it is the current choice, red when it destroys something, a separator line above it when `sep`.
pub struct MItem {
    pub icon: HICON,
    pub label: String,
    pub hint: std::borrow::Cow<'static, str>,
    pub on: bool,
    pub danger: bool,
    pub sep: bool,
    pub head: bool,  // a section caption: small dim text, not clickable
    pub beta: bool,  // a red BETA at the right end
    pub swatch: u32, // a colour dot before the label (COLORREF), u32::MAX = none
}

impl MItem {
    pub fn head(label: impl Into<String>) -> Self {
        MItem { head: true, ..MItem::new(label) }
    }
    pub fn beta(mut self, on: bool) -> Self {
        self.beta = on;
        self
    }
    pub fn swatch(mut self, c: u32) -> Self {
        self.swatch = c;
        self
    }
    pub fn new(label: impl Into<String>) -> Self {
        MItem { icon: null_mut(), label: label.into(), hint: "".into(), on: false, danger: false, sep: false, head: false, beta: false, swatch: u32::MAX }
    }
    pub fn hint(mut self, h: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.hint = h.into();
        self
    }
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn sep(mut self) -> Self {
        self.sep = true;
        self
    }
}

type Pick = Box<dyn FnOnce(usize)>;
thread_local! {
    static MITEMS: RefCell<Vec<MItem>> = const { RefCell::new(Vec::new()) };
    static MHEAD: RefCell<Option<(HICON, &'static str, String, String)>> = const { RefCell::new(None) }; // icon (or a glyph when null), title, subtitle
    static MPICK: RefCell<Option<Pick>> = const { RefCell::new(None) };
    static MKEYS: RefCell<(String, &'static [&'static str])> = const { RefCell::new((String::new(), &[])) };
}
const MW: i32 = 272; // menu width
const MROW: i32 = 38;
const MHEAD_H: i32 = 58;

/// Menu flyout above the bar, centered on screen x `cx`. `pick` gets the index of the chosen item (not called on cancel).
/// A right click while a menu is open replaces it.
pub fn menu(cx: i32, head: Option<(HICON, &'static str, String, String)>, items: Vec<MItem>, pick: impl FnOnce(usize) + 'static) {
    if is_open(Kind::Menu) {
        close_now();
    }
    MITEMS.set(items);
    MHEAD.set(head);
    MPICK.set(Some(Box::new(pick)));
    MKEYS.set((String::new(), &[]));
    MENU_X.set(if vert() { cx } else { cx - sc(MW) / 2 }); // along a side bar it holds the anchor y
    toggle(Kind::Menu);
}

/// Letters that pick an item of the menu just opened, by its index ("" = none, two letters = typed one after the other).
pub fn menu_keys(keys: &'static [&'static str]) {
    MKEYS.set((String::new(), keys));
}

/// (top, bottom) of each menu item in logical px, and the panel height.
fn menu_rows() -> (Vec<(i32, i32)>, i32) {
    let mut y = if MHEAD.with_borrow(|h| h.is_some()) { MHEAD_H + 9 } else { 6 };
    // a long menu on a small or scaled screen gets lower rows instead of running off it
    let row = MITEMS.with_borrow(|m| {
        let (heads, seps) = (m.iter().filter(|i| i.head).count() as i32, m.iter().filter(|i| i.sep).count() as i32);
        let room = (unsafe { GetSystemMetrics(SM_CYSCREEN) } - bar_h() - sc(24)) * 100 / sc(100).max(1);
        ((room - y - 6 - 28 * heads - 9 * seps) / (m.len() as i32 - heads).max(1)).clamp(22, MROW)
    });
    let rows = MITEMS.with_borrow(|m| {
        m.iter()
            .map(|it| {
                if it.sep {
                    y += 9;
                }
                let h = if it.head { 28 } else { row };
                y += h;
                (y - h, y)
            })
            .collect()
    });
    (rows, y + 6)
}

/// Right-click menu of an empty spot of the bar.
pub fn context_menu(x: i32) {
    // like Windows' own taskbar menu: Task Manager and Taskbar settings, nothing else
    let items = vec![
        MItem::new(t!("Диспетчер задач", "Task Manager", ja: "タスク マネージャー", pt: "Gerenciador de Tarefas", zh: "任务管理器")).hint("Ctrl+Shift+Esc"),
        MItem::new(t!("Параметры панели задач", "Taskbar settings", ja: "タスク バーの設定", pt: "Configurações da barra de tarefas", zh: "任务栏设置")),
    ];
    menu(x, None, items, move |i| unsafe {
        match i {
            0 => {
                if winrust_common::host::hosted() {
                    winrust_common::host::open(winrust_common::host::Comp::TaskMgr, &[]);
                } else {
                    let tm = Some(winrust_common::sibling("MICPE-TaskMgr.exe")).filter(|p| p.is_file());
                    open(&wide(&tm.map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| format!(r"{}\System32\taskmgr.exe", std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())))));
                }
            }
            _ => winrust_common::settings::open("ms-settings:taskbar"),
        }
    });
}

/// Starts the fade-out of the open flyout (it stays as a ghost window until the fade ends).
pub fn close() {
    let h = FH.replace(null_mut());
    FLY.set(None);
    if h.is_null() {
        return;
    }
    unsafe {
        kill_ghost();
        GHOST.set((h, now_ms(), FIN.get()));
        KillTimer(h, 1);
        KillTimer(h, 2);
        SetTimer(h, 3, 15, None);
    }
}

/// Closes without the fade (another flyout replaces it, or a fullscreen app needs the screen).
pub fn close_now() {
    close();
    unsafe { kill_ghost() };
}

unsafe fn kill_ghost() {
    let (g, _, _) = GHOST.replace((null_mut(), 0, (0, 0)));
    if !g.is_null() {
        DestroyWindow(g);
    }
}

/// One frame of a flyout fade: opening rises up from the bar while fading in, closing fades out while sinking back down.
unsafe fn anim_step(hw: HWND) {
    let now = now_ms();
    let (g, gt0, gpos) = GHOST.get();
    if hw == g {
        let t = (now.saturating_sub(gt0) as f32 / 150.0).min(1.0);
        let q = t * t;
        SetLayeredWindowAttributes(hw, 0, ((1.0 - q) * winrust_common::style::PANEL_ALPHA as f32) as u8, LWA_ALPHA);
        SetWindowPos(hw, null_mut(), gpos.0, gpos.1 + (q * sc(10) as f32) as i32, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        if t >= 1.0 {
            kill_ghost();
        }
    } else if hw == FH.get() {
        let t = (now.saturating_sub(T0.get()) as f32 / 220.0).min(1.0);
        let p = 1.0 - (1.0 - t).powi(3);
        SetLayeredWindowAttributes(hw, 0, (p * winrust_common::style::PANEL_ALPHA as f32) as u8, LWA_ALPHA);
        let (x, y) = FIN.get();
        SetWindowPos(hw, null_mut(), x, y + ((1.0 - p) * sc(14) as f32) as i32, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        if t >= 1.0 {
            KillTimer(hw, 3);
        }
    } else {
        KillTimer(hw, 3);
    }
}

/// toggle() for a click on the panel's own bar button. The click can deactivate the panel first (closing it), and a
/// plain toggle then opened it again with its animation (#140): a panel of this kind closed that way just now stays closed.
pub fn toggle_click(k: Kind) {
    let (dk, t) = DEACT.replace((None, 0));
    if dk == Some(k) && unsafe { now_ms() }.saturating_sub(t) < 400 {
        return;
    }
    toggle(k);
}

/// Moves the just opened panel next to another monitor's bar (`bar`, screen coordinates).
pub(crate) fn move_to_bar(k: Kind, bar: RECT, top: bool) {
    if !is_open(k) {
        return;
    }
    let (w, h) = (sc(size(k).0), sc(size(k).1));
    let x = if k == Kind::Start { (bar.left + bar.right - w) / 2 } else { bar.right - w - sc(8) };
    let y = if top { bar.bottom + sc(8) } else { bar.top - sc(8) - h };
    FIN.set((x, y));
    unsafe { SetWindowPos(FH.get(), null_mut(), x, y + sc(14), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
}

pub fn toggle(k: Kind) {
    // The panel counts as open only while its window is alive: Alt+F4 (or anything else destroying the window behind our
    // back) leaves the state saying "open", and then every Win press would only "close" a dead window and never open a new
    // one — the button looks dead until the bar restarts.
    if FLY.get() == Some(k) && unsafe { IsWindow(FH.get()) } != 0 {
        return close();
    }
    // No debounce here: a Win press right after the panel closed (or while it is still fading out) must open it. The bar is
    // WS_EX_NOACTIVATE, so the click that closes the panel never comes back as a second toggle of its own.
    close();
    unsafe {
        HV.with_borrow_mut(|m| m.retain(|k, _| *k < 1_000_000)); // flyout keys are >= 1_000_000: no stale glow from the last panel
        CTX.set(None);
        QUERY.set(String::new());
        SELALL.set(false);
        SCROLL.set(0);
        SEL.set(0); SELPOS.set(0); SEL_FOLDER.set(None); SEL_TABAPP.set(None);
        ACTIVE_TAB.set(0); // Start always opens on the home, like Win11
        PASS.set(None);
        NOTE.set(String::new());
        CONFIRM.set(-1);
        OVER.set(None);
        let mut t: SYSTEMTIME = zeroed();
        GetLocalTime(&mut t);
        CAL.set((t.wYear as i32, t.wMonth as i32));
        match k {
            Kind::Wifi => {
                for_each_wlan(|h, g| _ = WlanScan(h, g, null(), null(), null()));
                read_nets();
            }
            Kind::Quick => {
                read_brightness();
                read_nets();
                crate::quick::refresh();
            }
            Kind::Cal => crate::notif::refresh(),
            Kind::Start => {
                pinned_load(); // the search card (rs-launcher) can add to this list from another process
                std::thread::spawn(load_apps); // apps installed since the last open show up (the panel repaints every second)
            }
            _ => {}
        }
        let (w, h) = (sc(size(k).0), sc(size(k).1));
        let sw = GetSystemMetrics(SM_CXSCREEN);
        let x = if vert() { side_x(w) } else { match k {
            Kind::Start => if i18n::style::start_left() || i18n::style::align_left() { sc(8) } else { (sw - w) / 2 },
            Kind::Menu => MENU_X.get().min(sw - w - sc(8)).max(sc(8)),
            _ => sw - w - sc(8),
        } };
        let class = wide("topbar_fly");
        // min/max, not clamp: a page taller than the screen (the bar page at 150 %) made clamp panic and the menu never
        // showed on a side bar (#271)
        let fy = if vert() && k == Kind::Menu { (MENU_X.get() - h / 2).min(GetSystemMetrics(SM_CYSCREEN) - h - sc(8)).max(sc(8)) } else { pop_y(h) }; // above the bar (below it at the top of the screen)
        let hw = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED, class.as_ptr(), null(), WS_POPUP, x, fy + sc(14), w, h, null_mut(), null_mut(), GetModuleHandleW(null()), null());
        SetLayeredWindowAttributes(hw, 0, 0, LWA_ALPHA); // starts invisible, anim_step fades it in
        winrust_common::style::panel_chrome(hw as isize, w, h, rr(16));
        SetLayeredWindowAttributes(hw, 0, 0, LWA_ALPHA); // panel_chrome set the final alpha; the fade-in starts from invisible
        if k == Kind::Start {
            // accept file drops (an app dragged onto the panel is added to Start); the bar may be elevated, so lift UIPI for them
            DragAcceptFiles(hw, 1);
            for m in [WM_DROPFILES, 0x49 /* WM_COPYGLOBALDATA */, WM_COPYDATA] {
                ChangeWindowMessageFilterEx(hw, m, MSGFLT_ALLOW, null_mut());
            }
        }
        FIN.set((x, fy));
        T0.set(now_ms());
        SetWindowRgn(hw, CreateRoundRectRgn(0, 0, w + 1, h + 1, rr(16), rr(16)), 1);
        FH.set(hw);
        FLY.set(Some(k));
        ShowWindow(hw, SW_SHOW);
        force_fg(hw);
        SetTimer(hw, 1, 1000, None);
        SetTimer(hw, 3, 15, None);
    }
}

// ---------- actions ----------

unsafe fn slide(a: Act, x: i32, rect: RECT) {
    let f = ((x - rect.left - sc(8)) as f32 / (rect.right - rect.left - sc(16)) as f32).clamp(0.0, 1.0);
    if a == Act::VolSlide {
        set_volume((f * 100.0).round() as i32);
    } else {
        BRIGHT.store(((f * 100.0) as i32).max(1), Relaxed);
    }
}

/// Wi-Fi radio on/off (the Wi-Fi tile), software radio of every adapter (first PHY of each).
unsafe fn wifi_radio(on: bool) {
    crate::quick::set_wifi(on, move || unsafe { wifi_radio_wlan(on) });
}

/// The adapter's own software radio switch (the fallback): it cannot undo what Windows' radio manager switched off.
unsafe fn wifi_radio_wlan(on: bool) {
    for_each_wlan(|h, g| {
        let s = WLAN_PHY_RADIO_STATE { dwPhyIndex: 0, dot11SoftwareRadioState: if on { dot11_radio_state_on } else { dot11_radio_state_off }, dot11HardwareRadioState: dot11_radio_state_on };
        WlanSetInterface(h, g, wlan_intf_opcode_radio_state, size_of::<WLAN_PHY_RADIO_STATE>() as u32, &s as *const _ as *const _, null());
    });
}

/// Starts the i-th app of the filtered Start list and counts the launch (search ranks by it). false = no such row.
unsafe fn launch(i: usize) -> bool {
    let Some(ai) = filtered().get(i).copied() else { return false };
    launch_app(ai)
}

/// Starts APPS[ai] (a custom tab's tile names its app directly). false = no such app.
unsafe fn launch_app(ai: usize) -> bool {
    let Some(app) = APPS.lock().unwrap().get(ai).cloned() else { return false };
    let path = wstr(&app.1);
    if let Some(page) = path.strip_prefix("micpe-settings:") {
        winrust_common::settings::open(&format!("ms-settings:{page}"));
        return true;
    }
    if path.starts_with("::{") {
        // a namespace address (This PC): our file manager shows it, explorer.exe is not there to ask
        if winrust_common::host::hosted() {
            winrust_common::host::open(winrust_common::host::Comp::Explorer, &[&path]);
        } else {
            let fm = winrust_common::sibling("MICPE-Explorer.exe");
            let _ = std::process::Command::new(fm).arg(&path).spawn();
        }
        return true;
    }
    // hosted, our own components are threads of this process, not sibling exes to start
    if winrust_common::host::hosted() {
        let low = path.to_lowercase();
        let comp = if low.ends_with("micpe-explorer.exe") { Some(winrust_common::host::Comp::Explorer) } else if low.ends_with("micpe-settings.exe") { Some(winrust_common::host::Comp::Settings) } else if low.ends_with("micpe-taskmgr.exe") { Some(winrust_common::host::Comp::TaskMgr) } else { None };
        if let Some(comp) = comp {
            winrust_common::host::open(comp, &[]);
            return true;
        }
    }
    if path.starts_with("shell:") {
        bump_name(&app.0); // open() counts only .lnk files
    }
    open(&app.1);
    true
}

/// Right-click menu of a Start app: open, open as administrator, show the shortcut's folder.
unsafe fn app_menu(hw: HWND, i: usize, x: i32, y: i32) {
    let Some(ai) = filtered().get(i).copied() else { return };
    app_menu_app(hw, ai, x, y, None)
}

/// The same menu for APPS[ai]; `in_tab` adds "remove from this tab" for a custom tab's own tiles.
unsafe fn app_menu_app(hw: HWND, ai: usize, x: i32, y: i32, in_tab: Option<usize>) {
    let Some(lnk) = APPS.lock().unwrap().get(ai).map(|a| a.1.clone()) else { return };
    let m = CreatePopupMenu();
    let path = wstr(&lnk);
    let file = !path.starts_with("shell:") && !path.starts_with("::{"); // Store apps and namespace addresses have no file to run elevated or to show in a folder
    let pin_label = if start_pinned(&path) { t!("Убрать из Пуска", "Remove from Start", ja: "スタートから削除", pt: "Remover do Iniciar", zh: "从开始菜单移除") } else { t!("Добавить в Пуск", "Add to Start", ja: "スタートに追加", pt: "Adicionar ao Iniciar", zh: "添加到开始菜单") };
    let menu = [
        (1, t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "打开")),
        (2, t!("Запуск от имени администратора", "Run as administrator", ja: "管理者として実行", pt: "Executar como administrador", zh: "以管理员身份运行")),
        (3, t!("Расположение файла", "Open file location", ja: "ファイルの場所を開く", pt: "Abrir local do arquivo", zh: "打开文件所在位置")),
        (4, pin_label),
    ];
    for (id, label) in menu {
        if file || id == 1 || id == 4 {
            AppendMenuW(m, MF_STRING, id, wide(label).as_ptr());
        }
    }
    // "Add to tab": every custom tab, plus creating one on the spot
    let sub = CreatePopupMenu();
    for (ci, (name, _)) in TABS.lock().unwrap().iter().enumerate() {
        AppendMenuW(sub, MF_STRING, 100 + ci, wide(name).as_ptr());
    }
    AppendMenuW(sub, MF_STRING, 99, wide(t!("Новая вкладка", "New tab", ja: "新しいタブ", pt: "Nova guia", zh: "新建标签")).as_ptr());
    AppendMenuW(m, MF_POPUP, sub as usize, wide(t!("Добавить на вкладку", "Add to tab", ja: "タブに追加", pt: "Adicionar à guia", zh: "添加到标签")).as_ptr());
    if in_tab.is_some() {
        AppendMenuW(m, MF_STRING, 5, wide(t!("Убрать с этой вкладки", "Remove from this tab", ja: "このタブから削除", pt: "Remover desta guia", zh: "从此标签移除")).as_ptr());
    }
    let mut pt = POINT { x, y };
    ClientToScreen(hw, &mut pt);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hw, null());
    DestroyMenu(m);
    match cmd {
        1 => _ = launch_app(ai),
        2 => {
            ShellExecuteW(null_mut(), wide("runas").as_ptr(), lnk.as_ptr(), null(), null(), SW_SHOWNORMAL);
        }
        3 => {
            let p = String::from_utf16_lossy(&lnk[..lnk.len().saturating_sub(1)]);
            winrust_common::reveal(&p);
        }
        4 => {
            start_toggle(&path);
            return; // stay open, the list just changed
        }
        5 => {
            if let Some(ci) = in_tab {
                tabs_remove(&mut TABS.lock().unwrap(), ci, &path);
                tabs_save();
                // Removing from a label returns the item to the default pinned group.
                if !start_pinned(&path) {
                    PINNED.lock().unwrap().push(path.clone());
                    let _ = std::fs::write(pin_file(), PINNED.lock().unwrap().join("\n"));
                }
            }
            return;
        }
        99 => {
            let ci = tabs_create(&mut TABS.lock().unwrap(), t!("Новая вкладка", "New tab", ja: "新しいタブ", pt: "Nova guia", zh: "新标签"));
            tabs_add(&mut TABS.lock().unwrap(), ci, &path);
            tabs_save();
            if !start_pinned(&path) {
                PINNED.lock().unwrap().push(path.clone());
                let _ = std::fs::write(pin_file(), PINNED.lock().unwrap().join("\n"));
            }
            ACTIVE_TAB.set(0);
            SCROLL.set(0);
            return;
        }
        c if c >= 100 => {
            tabs_add(&mut TABS.lock().unwrap(), c as usize - 100, &path);
            tabs_save();
            if !start_pinned(&path) {
                PINNED.lock().unwrap().push(path.clone());
                let _ = std::fs::write(pin_file(), PINNED.lock().unwrap().join("\n"));
            }
            return;
        }
        _ => return,
    }
    close();
}

/// Right-click menu of a custom tab: rename (inline, in the search field) or delete.
unsafe fn tab_menu(hw: HWND, ci: usize, x: i32, y: i32) {
    let Some(name) = TABS.lock().unwrap().get(ci).map(|(n, _)| n.clone()) else { return };
    let m = CreatePopupMenu();
    AppendMenuW(m, MF_STRING, 1, wide(t!("Переименовать", "Rename", ja: "名前の変更", pt: "Renomear", zh: "重命名")).as_ptr());
    AppendMenuW(m, MF_STRING, 2, wide(t!("Удалить вкладку", "Delete tab", ja: "タブを削除", pt: "Excluir guia", zh: "删除标签")).as_ptr());
    let mut pt = POINT { x, y };
    ClientToScreen(hw, &mut pt);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hw, null());
    DestroyMenu(m);
    match cmd {
        1 => RENAME.set(Some((ci, name))),
        2 => {
            // Deleting a label returns its items to the default pinned group.
            let items = TABS.lock().unwrap().get(ci).map(|(_, items)| items.clone()).unwrap_or_default();
            tabs_delete(&mut TABS.lock().unwrap(), ci);
            tabs_save();
            for p in items {
                if !start_pinned(&p) {
                    PINNED.lock().unwrap().push(p);
                }
            }
            let _ = std::fs::write(pin_file(), PINNED.lock().unwrap().join("\n"));
            ACTIVE_TAB.set(0);
            SCROLL.set(0);
        }
        _ => {}
    }
}

unsafe fn run_act(a: Act, rect: RECT, x: i32) {
    match a {
        Act::VolSlide | Act::BrightSlide => {
            DRAG.set(if a == Act::VolSlide { 1 } else { 2 });
            SetCapture(FH.get());
            slide(a, x, rect);
        }
        Act::WifiMore => toggle(Kind::Wifi),
        Act::WifiSwitch => wifi_radio(WIFI.get() < 0 && NETS.with_borrow(|n| n.is_empty())),
        Act::Tile(i) => match i {
            0 => wifi_radio(WIFI.get() < 0),
            1 => match crate::quick::bluetooth() {
                Some(on) => crate::quick::set(false, !on),
                None => {
                    // no answer from the radio list (still reading, or Windows hides it from us): do not sit silent, show Windows' page
                    crate::quick::refresh();
                    NOTE.set(t!("Нет данных о Bluetooth, открываю параметры", "No Bluetooth state, opening Settings", ja: "Bluetooth の状態を取得できません。設定を開きます", pt: "Sem estado do Bluetooth, abrindo as Configurações", zh: "无法获取蓝牙状态，正在打开设置").into());
                    open(&wide("ms-settings:bluetooth"));
                    close();
                }
            },
            2 => {
                let mut pt: POINT = zeroed();
                GetCursorPos(&mut pt);
                let (nar, mag) = (crate::quick::running("Narrator.exe"), crate::quick::running("Magnify.exe"));
                let (sticky, filter) = (crate::quick::sticky_keys(), crate::quick::filter_keys());
                let items = vec![
                    MItem::new(t!("Экранный диктор", "Narrator", ja: "ナレーター", pt: "Narrador", zh: "讲述人")).hint("Win+Ctrl+Enter").on(nar),
                    MItem::new(t!("Экранная лупа", "Magnifier", ja: "拡大鏡", pt: "Lupa", zh: "放大镜")).hint("Win +/Esc").on(mag),
                    MItem::new(t!("Залипание клавиш", "Sticky keys", ja: "固定キー機能", pt: "Teclas de Aderência", zh: "粘滞键")).on(sticky).sep(),
                    MItem::new(t!("Фильтрация ввода", "Filter keys", ja: "フィルター キー機能", pt: "Teclas de Filtro", zh: "筛选键")).on(filter),
                ];
                menu(pt.x, None, items, move |i| match i {
                    0 => keys(&[VK_LWIN, VK_CONTROL, VK_RETURN]),
                    1 => keys(if mag { &[VK_LWIN, VK_ESCAPE] } else { &[VK_LWIN, VK_OEM_PLUS] }),
                    2 => crate::quick::set_keys(false, !sticky),
                    _ => crate::quick::set_keys(true, !filter),
                });
            }
            _ => {}
        },
        Act::Media(j) => {
            if crate::quick::MEDIA.lock().unwrap().is_some() {
                crate::quick::media(j);
            }
        }
        Act::Mute => toggle_mute(),
        Act::Menu(i) => {
            close();
            if let Some(pick) = MPICK.take() {
                pick(i as usize);
            }
        }
        Act::Settings(u) => {
            open(&wide(u));
            close();
        }
        Act::Keyboard => touch_keyboard(), // the panel stays open: the keys go to its search field
        Act::CalPrev | Act::CalNext => {
            let (mut y, mut m) = CAL.get();
            m += if a == Act::CalNext { 1 } else { -1 };
            (y, m) = if m < 1 { (y - 1, 12) } else if m > 12 { (y + 1, 1) } else { (y, m) };
            CAL.set((y, m));
        }
        Act::Note(id) => crate::notif::dismiss(id),
        Act::NoteClear => crate::notif::clear(),
        Act::CalToday => {
            let mut t: SYSTEMTIME = zeroed();
            GetLocalTime(&mut t);
            CAL.set((t.wYear as i32, t.wMonth as i32));
        }
        Act::Net(i) => {
            let n = NETS.with_borrow(|n| n.get(i).map(|n| (n.connected, n.profile.clone(), n.auth, n.secure, n.ssid.clone(), n.g)));
            let Some((connected, profile, auth, secure, ssid, iface)) = n else { return };
            if connected {
                // the card is information; its Disconnect button is the action
            } else if let Some(p) = profile {
                wifi_connect(&p, &iface);
                start_connecting(&ssid);
            } else if !secure {
                NETS.with_borrow(|l| wifi_join(&l[i], ""));
            } else if matches!(auth, 4 | 7 | 8 | 9) {
                PASS.set(Some((i, String::new())));
            } else {
                open(&wide("ms-settings:network-wifi"));
                close();
            }
        }
        Act::NetOff => {
            for_each_wlan(|h, g| _ = WlanDisconnect(h, g, null()));
            NOTE.set(t!("Отключено", "Disconnected", ja: "切断", pt: "Desconectado", zh: "已断开").into());
        }
        Act::Ctx(j) => {
            let Some((ssid, ..)) = CTX.take() else { return };
            match ctx_items(&ssid).get(j as usize).map(|i| i.1) {
                Some(0) => {
                    if let Some(i) = NETS.with_borrow(|n| n.iter().position(|n| n.ssid == ssid)) {
                        run_act(Act::Net(i), rect, x);
                    }
                }
                Some(1) => run_act(Act::NetOff, rect, x),
                Some(2) => forget(&ssid),
                Some(3) => {
                    open(&wide("ms-settings:network-wifisettings"));
                    close();
                }
                _ => {}
            }
        }
        Act::App(i) | Act::Child(i) => {
            if launch(i) {
                close();
            }
        }
        Act::Tab(t) => {
            ACTIVE_TAB.set(t);
            SCROLL.set(0); SELPOS.set(0); SEL_FOLDER.set(None); SEL_TABAPP.set(None);
            RENAME.set(None);
        }
        Act::TabNew => {
            let ci = tabs_create(&mut TABS.lock().unwrap(), t!("Новая вкладка", "New tab", ja: "新しいタブ", pt: "Nova guia", zh: "新标签"));
            tabs_save();
            ACTIVE_TAB.set(0);
            SCROLL.set(home_max_scroll());
            RENAME.set(Some((ci, TABS.lock().unwrap()[ci].0.clone()))); // name it right away
        }
        Act::GroupHeader(_) => {}
        Act::GroupApp(ai, _) => {
            if launch_app(ai) {
                close();
            }
        }
        Act::RecApp(ai) => {
            if launch_app(ai) {
                close();
            }
        }
        Act::Folder(fi) => {
            // a folder row never launches: it opens / closes in place, like the official menu
            EXPANDED.with_borrow_mut(|s| {
                if !s.remove(&fi) {
                    s.insert(fi);
                }
            });
            SEL_FOLDER.set(Some(fi));
            SCROLL.set(SCROLL.get().min(start_max_scroll()));
        }
        Act::Power(9) => {
            // the power submenu: Restart / Shut down (plus Lock / Sleep outside WinPE)
            let mut wr: RECT = zeroed();
            GetWindowRect(FH.get(), &mut wr);
            let pe = winrust_common::is_pe();
            let items = if pe {
                vec![
                    MItem::new(t!("Перезагрузка", "Restart", ja: "再起動", pt: "Reiniciar", zh: "重启")),
                    MItem::new(t!("Завершение работы", "Shut down", ja: "シャットダウン", pt: "Desligar", zh: "关机")),
                ]
            } else {
                vec![
                    MItem::new(t!("Блокировка", "Lock", ja: "ロック", pt: "Bloquear", zh: "锁定")),
                    MItem::new(t!("Сон", "Sleep", ja: "スリープ", pt: "Suspender", zh: "睡眠")),
                    MItem::new(t!("Перезагрузка", "Restart", ja: "再起動", pt: "Reiniciar", zh: "重启")),
                    MItem::new(t!("Завершение работы", "Shut down", ja: "シャットダウン", pt: "Desligar", zh: "关机")),
                ]
            };
            menu(wr.right - sc(38), None, items, move |i| match (pe, i) {
                (true, 0) | (false, 2) => { let _ = winrust_common::power::Action::Restart.run(); }
                (true, _) | (false, 3) => { let _ = winrust_common::power::Action::ShutDown.run(); }
                (false, 0) => {
                    let _ = Command::new("rundll32.exe").args(["user32.dll,LockWorkStation"]).creation_flags(NO_WINDOW).spawn();
                }
                _ => {
                    std::thread::spawn(|| sleep_now());
                }
            });
        }
        Act::Power(p) => {
            if p >= 2 && CONFIRM.get() != p as i32 {
                CONFIRM.set(p as i32); // first click only arms it
                return;
            }
            close();
            match p {
                0 => {
                    let _ = Command::new("rundll32.exe").args(["user32.dll,LockWorkStation"]).creation_flags(NO_WINDOW).spawn();
                }
                1 => {
                    // on its own thread: the call returns only after wake-up
                    std::thread::spawn(|| sleep_now());
                }
                2 => {
                    let _ = winrust_common::power::Action::Restart.run();
                }
                _ => {
                    let _ = winrust_common::power::Action::ShutDown.run();
                }
            }
        }
    }
}

pub use winrust_common::power::sleep_now;

// ---------- painting ----------

/// A slider: a thick rounded track filled in the accent up to `frac`, and a white knob with a soft shadow.
unsafe fn track(dc: HDC, rc: RECT, frac: f32) {
    let (l, rr, m, th) = (rc.left + sc(10), rc.right - sc(10), (rc.top + rc.bottom) / 2, sc(2));
    fill(dc, RECT { left: l, top: m - th, right: rr, bottom: m + th }, mix(card(), pal().text, 0.12), 2 * th);
    let x = l + ((rr - l) as f32 * frac.clamp(0.0, 1.0)) as i32;
    fill(dc, RECT { left: l, top: m - th, right: x.max(l + 2 * th), bottom: m + th }, pal().accent, 2 * th);
    let kr = sc(9);
    fill(dc, RECT { left: x - kr - 1, top: m - kr, right: x + kr + 1, bottom: m + kr + sc(2) }, mix(card(), 0, 0.22), 2 * kr + 2);
    fill(dc, RECT { left: x - kr, top: m - kr, right: x + kr, bottom: m + kr }, if style().light() { rgb(255, 255, 255) } else { mix(pal().text, card(), 0.04) }, 2 * kr);
}

/// A raised rounded surface: a hairline edge (a soft shadow on the light style) around `base`.
unsafe fn surface(dc: HDC, rc: RECT, base: u32, rad: i32) {
    let light = style().light();
    if light {
        fill(dc, RECT { top: rc.top + sc(1), bottom: rc.bottom + sc(2), ..rc }, mix(pal().bg, pal().dim, 0.16), rad);
    }
    fill(dc, rc, if light { mix(pal().bg, pal().line, 0.9) } else { mix(base, pal().text, 0.07) }, rad);
    fill(dc, RECT { left: rc.left + 1, top: rc.top + 1, right: rc.right - 1, bottom: rc.bottom - 1 }, base, rad - 2);
}

fn inset(rc: RECT, d: i32) -> RECT {
    RECT { left: rc.left + d, top: rc.top + d, right: rc.right - d, bottom: rc.bottom - d }
}

/// The visible fallback glyph for an app whose icon could not be loaded (never a blank tile).
fn app_glyph(app: &(String, Vec<u16>)) -> &'static str {
    let path = wstr(&app.1).to_lowercase();
    let name = app.0.to_lowercase();
    if path.contains("micpe-explorer.exe") || name.contains("explorer") || name.contains("资源管理器") {
        "\u{E8B7}" // folder
    } else if path.contains("20d04fe0-3aea-1069-a2d8-08002b30309d") || name.contains("this pc") || name.contains("此电脑") {
        "\u{E977}" // this pc
    } else if path.contains("micpe-settings.exe") || path.starts_with("micpe-settings:") || name.contains("settings") || name.contains("设置") {
        "\u{E713}" // settings gear
    } else if path.contains("micpe-taskmgr.exe") || name.contains("task manager") || name.contains("任务管理器") {
        "\u{E9D9}" // task manager
    } else if path.contains("cmd.exe") || name.contains("command") || name.contains("命令提示符") {
        "\u{E756}" // command prompt
    } else if path.contains("regedit.exe") || name.contains("registry") || name.contains("注册表") {
        "\u{E70F}" // edit
    } else if path.contains("micpe-photoview.exe") || name.contains("photo") || name.contains("照片") {
        "\u{E8B9}" // picture
    } else {
        "\u{E71D}" // app
    }
}

/// One app tile (pinned grid and custom tabs share it): 32 px icon over a centered name, wrapping to two lines.
unsafe fn paint_tile(dc: HDC, rc: RECT, app: &(String, Vec<u16>), sel: bool, hot: bool, f_small: HFONT, f_txt: HFONT, f_glyph: HFONT) {
    if sel {
        fill(dc, rc, mix(pal().bg, pal().accent, 0.14), sc(8));
    }
    glow(dc, rc.top * 4096 + rc.left + 1_000_000, hot, rc, if sel { mix(pal().bg, pal().accent, 0.14) } else { pal().bg }, if sel { mix(pal().hover, pal().accent, 0.18) } else { pal().hover }, sc(8));
    // the tiles load their own 32 px icons (Win11's tile size), not the taskbar's small ones
    let px = sc(32);
    let ic = PIN_ICONS.with_borrow_mut(|m| {
        *m.entry(app.1.clone()).or_insert_with(|| {
            let t = lnk_target(&app.1);
            lnk_icon_px(&app.1, &t, px)
        })
    });
    if !ic.is_null() {
        DrawIconEx(dc, (rc.left + rc.right - px) / 2, rc.top + sc(8), ic, px, px, 0, null_mut(), DI_NORMAL);
    } else {
        SelectObject(dc, f_glyph);
        text(dc, app_glyph(app), RECT { left: rc.left, top: rc.top + sc(8), right: rc.right, bottom: rc.top + sc(8) + px }, pal().accent, DT_CENTER);
    }
    SelectObject(dc, f_small);
    // a long name wraps to two lines (DrawText will not break CJK by itself)
    let avail = rc.right - rc.left - sc(4);
    let measure = |s: &str| {
        let mut tr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        DrawTextW(dc, wide(s).as_ptr(), -1, &mut tr, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        tr.right - tr.left
    };
    if measure(&app.0) <= avail {
        text(dc, &app.0, RECT { left: rc.left + sc(2), top: rc.top + sc(44), right: rc.right - sc(2), bottom: rc.top + sc(62) }, pal().text, DT_CENTER | DT_END_ELLIPSIS);
    } else {
        let chars: Vec<char> = app.0.chars().collect();
        // balanced break: the split whose wider line is narrowest (文件资源 / 管理器, not 文件资源管理 / 器)
        let mut split = (chars.len() / 2).max(1);
        let mut best = i32::MAX;
        for n in 1..chars.len() {
            let w = measure(&chars[..n].iter().collect::<String>()).max(measure(&chars[n..].iter().collect::<String>()));
            if w < best { best = w; split = n; }
        }
        let (l1, l2): (String, String) = (chars[..split].iter().collect(), chars[split..].iter().collect());
        text(dc, &l1, RECT { left: rc.left + sc(2), top: rc.top + sc(44), right: rc.right - sc(2), bottom: rc.top + sc(60) }, pal().text, DT_CENTER | DT_END_ELLIPSIS);
        text(dc, &l2, RECT { left: rc.left + sc(2), top: rc.top + sc(60), right: rc.right - sc(2), bottom: rc.top + sc(76) }, pal().text, DT_CENTER | DT_END_ELLIPSIS);
    }
    SelectObject(dc, f_txt);
}

unsafe fn paint(hw: HWND, k: Kind) {
    let mut ps: PAINTSTRUCT = zeroed();
    let wdc = BeginPaint(hw, &mut ps);
    let mut cr: RECT = zeroed();
    GetClientRect(hw, &mut cr);
    BUSY.set(false);
    let (dc, bmp) = (CreateCompatibleDC(wdc), CreateCompatibleBitmap(wdc, cr.right, cr.bottom));
    let old = SelectObject(dc, bmp);
    fill(dc, cr, if style().light() { mix(pal().bg, pal().dim, 0.3) } else { mix(pal().bg, pal().text, 0.12) }, sc(16)); // overlay radius 8
    fill(dc, inset(cr, 1), pal().bg, sc(16));
    winrust_common::style::backdrop(dc, inset(cr, 1), sc(100) as f32 / 100.0);
    SetBkMode(dc, TRANSPARENT as i32);
    let (face, gface) = (wide(ui_face()), wide(winrust_common::style::icon_face()));
    let font = |f: &[u16], px: i32, wt: i32| CreateFontW(-sc(px), 0, 0, 0, wt, 0, 0, 0, 1, 0, 0, 5, 0, f.as_ptr());
    let (f_txt, f_small, f_glyph, f_title, f_big) = (font(&face, 13, 400), font(&face, 12, 400), font(&gface, 16, 400), font(&face, 15, 600), font(&face, 34, 600));
    let (f_semi, f_head, f_gs, f_label) = (font(&face, 13, 600), font(&face, 18, 700), font(&gface, 11, 400), font(&face, 12, 600));
    let (f_body, f_body_semi) = (font(&face, 14, 400), font(&face, 14, 600)); // WinUI Body 14 (Caption is f_small, 12)
    let card = card();
    let of = SelectObject(dc, f_txt);
    let (w, h) = size(k);
    let over = OVER.get();
    let hot = |a: Act| over == Some(a);
    // hover highlight that fades; the key is the element's position (flyout keys start at 1_000_000)
    let g = |a: Act, rc: RECT, from: u32, to: u32, rad: i32| glow(dc, rc.top * 4096 + rc.left + 1_000_000, hot(a), rc, from, to, rad);
    let (vol, muted) = VOL.get();

    match k {
        Kind::Quick => {
            let rs = rects(k);
            let q = WIFI.get();
            let ssid = NETS.with_borrow(|n| n.iter().find(|n| n.connected).map(|n| n.ssid.clone()));
            let wsub = match (q >= 0, ssid) {
                (true, Some(s)) => s,
                (true, None) => t!("Подключено", "Connected", ja: "接続済み", pt: "Conectado", zh: "已连接").into(),
                _ if NETS.with_borrow(|n| n.is_empty()) => t!("Выключен", "Off", ja: "オフ", pt: "Desligado", zh: "关").into(),
                _ => t!("Не подключено", "Not connected", ja: "未接続", pt: "Não conectado", zh: "未连接").into(),
            };
            let (bt, acc) = (crate::quick::bluetooth(), crate::quick::accessibility_on());
            let onoff = |b: Option<bool>| match b {
                Some(true) => t!("Вкл.", "On", ja: "オン", pt: "Ligado", zh: "开").to_string(),
                Some(false) => t!("Выкл.", "Off", ja: "オフ", pt: "Desligado", zh: "关").to_string(),
                None => t!("Недоступно", "Unavailable", ja: "利用不可", pt: "Indisponível", zh: "不可用").to_string(),
            };
            let states = [q >= 0, bt == Some(true), acc];
            let tiles = [
                ("\u{E701}", "Wi‑Fi".to_string(), wsub),
                ("\u{E702}", t!("Bluetooth", "Bluetooth", ja: "Bluetooth", pt: "Bluetooth", zh: "蓝牙").to_string(), onoff(bt)),
                ("\u{E776}", t!("Спец. возможности", "Accessibility", ja: "アクセシビリティ", pt: "Acessibilidade", zh: "辅助功能").to_string(), onoff(Some(acc))),
            ];
            let drawn = tiles_drawn();
            let lifted = TILE_GRAB.get().filter(|&g| dragging(g)).map(|g| g.0 as usize);
            // the dragged tile last, so it passes over the others
            let mut ids: Vec<usize> = (0..tiles.len()).filter(|&i| Some(i) != lifted).collect();
            ids.extend(lifted);
            for i in ids {
                let (glyph, label, sub) = &tiles[i];
                let (tl, tt) = drawn[i];
                let full = r(tl, tt, tl + Q_TILE_W, tt + Q_TILE_H + 36);
                if lifted == Some(i) {
                    // lifted off the grid: a soft shadow under it
                    fill(dc, RECT { left: full.left - sc(2), top: full.top + sc(4), right: full.right + sc(2), bottom: full.bottom + sc(8) }, mix(pal().bg, 0, if style().light() { 0.12 } else { 0.5 }), sc(16));
                }
                let on = states[i];
                // Win11 tile: a wide button with the glyph centred on it (no badge or plate behind the
                // icon), accent-filled while on; the name and state sit under the button.
                let button = r(tl, tt, tl + Q_TILE_W, tt + Q_TILE_H);
                let base = if on { pal().accent } else { card };
                surface(dc, button, base, sc(8)); // control radius 4
                g(Act::Tile(i as u8), inset(button, 1), base, mix(base, if on { on_accent() } else { pal().text }, 0.08), sc(8));
                let ink = if on { on_accent() } else { pal().text };
                let chev = more(i as u8).is_some();
                let icon_r = if chev { r(tl, tt, tl + Q_TILE_W - 34, tt + Q_TILE_H) } else { button };
                if i == 0 {
                    // the same arcs as the bar: lit by the signal, a cross when not connected
                    wifi_glyph(dc, (icon_r.left + icon_r.right) / 2, (icon_r.top + icon_r.bottom) / 2 - sc(1), sc(16), if q >= 0 { arcs_lit(q) } else { 0 }, ink, mix(ink, base, 0.55), if q < 0 { 1 } else { 0 });
                } else {
                    SelectObject(dc, f_glyph);
                    text(dc, glyph, icon_r, ink, DT_CENTER);
                }
                if chev {
                    let mr = r(tl + Q_TILE_W - 34, tt, tl + Q_TILE_W, tt + Q_TILE_H);
                    fill(dc, RECT { left: mr.left, top: mr.top + sc(8), right: mr.left + 1, bottom: mr.bottom - sc(8) }, mix(base, ink, 0.2), 0);
                    if let Some(m) = more(i as u8) {
                        g(m, inset(mr, sc(2)), base, mix(base, ink, 0.12), sc(8));
                    }
                    SelectObject(dc, f_gs);
                    text(dc, "\u{E76C}", mr, if on { ink } else { pal().dim }, DT_CENTER);
                }
                SelectObject(dc, f_label);
                text(dc, label.as_str(), r(tl, tt + Q_TILE_H + 4, tl + Q_TILE_W, tt + Q_TILE_H + 22), pal().text, DT_CENTER);
                if !sub.is_empty() {
                    SelectObject(dc, f_small);
                    text(dc, sub, r(tl, tt + Q_TILE_H + 22, tl + Q_TILE_W, tt + Q_TILE_H + 38), pal().dim, DT_CENTER);
                }
            }
            // slider rows without a card: icon, thin track with a round knob, sound-settings chevron
            let y = SL_TOP;
            g(Act::Mute, r(Q_PAD, y + 4, Q_PAD + 40, y + 40), pal().bg, pal().hover, sc(8));
            SelectObject(dc, f_glyph);
            text(dc, if muted || vol == 0 { "\u{E74F}" } else { "\u{E767}" }, r(Q_PAD, y, Q_PAD + 40, y + 44), if muted { BAD } else { mix(pal().dim, pal().text, 0.5) }, DT_CENTER);
            track(dc, rs.iter().find(|(_, a)| *a == Act::VolSlide).unwrap().0, if muted { 0.0 } else { vol.max(0) as f32 / 100.0 });
            if let Some(&(sr, sa)) = rs.iter().find(|(_, a)| *a == Act::Settings("ms-settings:sound")) {
                g(sa, sr, pal().bg, pal().hover, sc(8));
                SelectObject(dc, f_gs);
                text(dc, "\u{E76C}", sr, pal().dim, DT_CENTER);
            }
            if let Some(&(br, _)) = rs.iter().find(|(_, a)| *a == Act::BrightSlide) {
                SelectObject(dc, f_glyph);
                text(dc, "\u{E706}", r(Q_PAD, y + 44, Q_PAD + 40, y + 88), mix(pal().dim, pal().text, 0.5), DT_CENTER);
                track(dc, br, BRIGHT.load(Relaxed).max(0) as f32 / 100.0);
            }
            // footer: a hairline, battery on the left when there is one, the settings gear on the right
            fill(dc, r(Q_PAD, h - 44, w - Q_PAD, h - 43), pal().line, 0);
            let mut ps: windows_sys::Win32::System::Power::SYSTEM_POWER_STATUS = zeroed();
            if windows_sys::Win32::System::Power::GetSystemPowerStatus(&mut ps) != 0 && ps.BatteryFlag & 128 == 0 && ps.BatteryLifePercent <= 100 {
                SelectObject(dc, f_small);
                text(dc, &format!("{}%", ps.BatteryLifePercent), r(Q_PAD + 4, h - 40, 120, h - 4), pal().dim, DT_LEFT);
            }
            if let Some(&(gr, ga)) = rs.iter().find(|(_, a)| *a == Act::Settings("ms-settings:personalization")) {
                g(ga, gr, pal().bg, pal().hover, sc(8));
                SelectObject(dc, f_glyph);
                text(dc, "\u{E713}", gr, pal().dim, DT_CENTER);
            }
        }
        Kind::Cal => {
            let (y, m) = CAL.get();
            SelectObject(dc, f_title);
            text(dc, &month_title(y, m), r(16, 10, w - 100, 42), pal().text, DT_LEFT);
            SelectObject(dc, f_glyph);
            text(dc, "\u{E70E}", r(w - 84, 10, w - 52, 42), pal().text, DT_CENTER);
            text(dc, "\u{E70D}", r(w - 48, 10, w - 16, 42), pal().text, DT_CENTER);
            SelectObject(dc, f_small);
            for (i, d) in weekday_initials().iter().enumerate() {
                text(dc, d, r(18 + 42 * i as i32, 54, 60 + 42 * i as i32, 78), pal().dim, DT_CENTER);
            }
            let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
            let yy = if m < 3 { y - 1 } else { y };
            let first = ((yy + yy / 4 - yy / 100 + yy / 400 + t[m as usize - 1] + 1) % 7 + 6) % 7; // Monday = 0
            let dim = match m {
                2 => if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 { 29 } else { 28 },
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            let mut now: SYSTEMTIME = zeroed();
            GetLocalTime(&mut now);
            SelectObject(dc, f_txt);
            for d in 1..=dim {
                let (col, row) = ((first + d - 1) % 7, (first + d - 1) / 7);
                let cell = r(18 + 42 * col, 84 + 40 * row, 60 + 42 * col, 120 + 40 * row);
                let today = now.wYear as i32 == y && now.wMonth as i32 == m && now.wDay as i32 == d;
                if today {
                    fill(dc, cell, pal().accent, sc(18));
                }
                text(dc, &d.to_string(), cell, if today { pal().bg } else { pal().text }, DT_CENTER);
            }
            // notifications
            fill(dc, r(16, CAL_H - 2, w - 16, CAL_H - 1), pal().line, 0);
            SelectObject(dc, f_semi);
            text(dc, t!("Уведомления", "Notifications", ja: "通知", pt: "Notificações", zh: "通知"), r(20, CAL_H + 6, w - 120, CAL_H + 34), pal().text, DT_LEFT);
            let list = crate::notif::LIST.lock().unwrap().clone();
            match list.as_deref() {
                Some([_, ..]) => {
                    let clear = r(w - 110, CAL_H + 6, w - 16, CAL_H + 34);
                    g(Act::NoteClear, clear, pal().bg, pal().hover, sc(8));
                    SelectObject(dc, f_small);
                    text(dc, t!("Очистить", "Clear all", ja: "すべて消去", pt: "Limpar tudo", zh: "全部清除"), clear, pal().dim, DT_CENTER);
                    for (i, n) in list.iter().flatten().take(crate::notif::ROWS).enumerate() {
                        let top = CAL_H + 40 + 56 * i as i32;
                        surface(dc, r(14, top, w - 14, top + 50), card, sc(10));
                        SelectObject(dc, f_label);
                        text(dc, &n.app, r(24, top + 6, w - 56, top + 24), pal().text, DT_LEFT);
                        SelectObject(dc, f_small);
                        text(dc, &n.text, r(24, top + 26, w - 56, top + 44), pal().dim, DT_LEFT);
                        let x = note_x(w, i as i32);
                        g(Act::Note(n.id), x, card, mix(card, pal().text, 0.12), sc(14));
                        SelectObject(dc, f_gs);
                        text(dc, "\u{E711}", x, pal().dim, DT_CENTER);
                    }
                }
                other => {
                    SelectObject(dc, f_small);
                    let msg = if other.is_some() { t!("Новых уведомлений нет", "No new notifications", ja: "新しい通知はありません", pt: "Nenhuma notificação nova", zh: "没有新通知") } else { t!("Windows не отдаёт уведомления", "Windows does not share notifications", ja: "Windows が通知を共有していません", pt: "O Windows não compartilha as notificações", zh: "Windows 未提供通知") };
                    text(dc, msg, r(16, CAL_H + 72, w - 16, CAL_H + 100), pal().dim, DT_CENTER);
                }
            }
        }
        Kind::Wifi => {
            let on = NETS.with_borrow(|n| !n.is_empty()) || WIFI.get() >= 0;
            let state = net();
            // header: the title, and a status line only when it says something the list does not
            let note = NOTE.with_borrow(|n| n.clone());
            let sub = if !note.is_empty() {
                Some((note, pal().dim))
            } else if NO_ACCESS.load(Relaxed) {
                Some((t!("Список сетей: включите геолокацию в Windows", "Turn on Windows location to see networks", ja: "一覧には Windows の位置情報が必要です", pt: "Ative a localização para ver as redes", zh: "请开启 Windows 定位以查看网络").into(), pal().dim))
            } else {
                match state {
                    Link::Wifi(_) => None,
                    Link::NoInternet(_) => Some((t!("Подключено, но интернета нет", "Connected, no internet", ja: "接続済み、インターネットなし", pt: "Conectado, sem internet", zh: "已连接，无 Internet").to_string(), WARN)),
                    Link::Cable => Some((t!("Интернет по кабелю", "Online over a cable", ja: "有線でオンライン", pt: "Online por cabo", zh: "有线联网").into(), pal().dim)),
                    Link::Offline if on => Some((t!("Не подключено", "Not connected", ja: "未接続", pt: "Não conectado", zh: "未连接").into(), pal().dim)),
                    Link::Offline => Some((t!("Выключен", "Turned off", ja: "オフ", pt: "Desligado", zh: "已关闭").into(), pal().dim)),
                }
            };
            SelectObject(dc, f_title);
            match &sub {
                Some((s, c)) => {
                    text(dc, "Wi‑Fi", r(18, 13, w - 76, 33), pal().text, DT_LEFT);
                    SelectObject(dc, f_small);
                    text(dc, s, r(18, 33, w - 76, 51), *c, DT_LEFT);
                }
                None => text(dc, "Wi‑Fi", r(18, 18, w - 76, 42), pal().text, DT_LEFT),
            }
            // switch: the track fades to the accent, a white knob glides across
            let sw = r(w - 58, 18, w - 16, 42);
            let ts = ease(hv(1_500_000, on));
            let swh = sw.bottom - sw.top;
            fill(dc, sw, mix(mix(card, pal().text, 0.18), pal().accent, ts), swh);
            let kr = swh / 2 - sc(2);
            let kx = sw.left + swh / 2 + ((sw.right - sw.left - swh) as f32 * ts) as i32;
            let ky = (sw.top + sw.bottom) / 2;
            fill(dc, RECT { left: kx - kr, top: ky - kr, right: kx + kr, bottom: ky + kr }, rgb(255, 255, 255), 2 * kr);
            let rs = rects(k);
            let pass = PASS.with_borrow(|p| p.clone());
            if let Some((i, p)) = pass {
                let name = NETS.with_borrow(|n| n.get(i).map(|n| n.ssid.clone()).unwrap_or_default());
                SelectObject(dc, f_txt);
                text(dc, &tf!("Пароль для «{name}»", "Password for “{name}”", ja: "「{name}」のパスワード", pt: "Senha de “{name}”", zh: "“{name}”的密码"), r(18, 62, w - 18, 84), pal().text, DT_LEFT);
                fill(dc, r(16, 90, w - 16, 128), pal().accent, sc(10));
                fill(dc, r(18, 92, w - 18, 126), card, sc(8));
                let dots = "•".repeat(p.chars().count());
                text(dc, &dots, r(30, 90, w - 30, 128), pal().text, DT_LEFT);
                // a blinking caret after the dots
                if now_ms() / 530 % 2 == 0 {
                    let mut tr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                    let wd = wide(&dots);
                    DrawTextW(dc, wd.as_ptr(), -1, &mut tr, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
                    let cx = sc(30) + tr.right - tr.left + sc(2);
                    fill(dc, RECT { left: cx, top: sc(100), right: cx + sc(2), bottom: sc(118) }, pal().accent, 0);
                }
                BUSY.set(true);
                SelectObject(dc, f_small);
                text(dc, t!("Enter — подключиться · Esc — отмена", "Enter — connect · Esc — cancel", ja: "Enter — 接続 · Esc — キャンセル", pt: "Enter — conectar · Esc — cancelar", zh: "Enter — 连接 · Esc — 取消"), r(18, 136, w - 18, 156), pal().dim, DT_LEFT);
            } else {
                let (rows, label, _) = wifi_rows();
                let conn = CONN.with_borrow(|c| c.as_ref().map(|c| (c.q, c.phy, c.rx, c.tx)));
                let joining = CONNECTING.with_borrow(|c| c.as_ref().map(|c| c.0.clone()));
                let age = now_ms().saturating_sub(T0.get()) as f32;
                let now = now_ms();
                NETS.with_borrow(|nets| {
                    if nets.is_empty() {
                        SelectObject(dc, f_txt);
                        text(dc, if on { t!("Рядом нет сетей", "No networks nearby", ja: "近くにネットワークがありません", pt: "Nenhuma rede por perto", zh: "附近没有网络") } else { t!("Включите Wi‑Fi, чтобы увидеть сети", "Turn Wi‑Fi on to see networks", ja: "ネットワークを表示するには Wi‑Fi をオンにしてください", pt: "Ative o Wi‑Fi para ver as redes", zh: "开启 Wi‑Fi 以查看网络") }, r(18, 70, w - 18, 110), pal().dim, DT_LEFT);
                    }
                    if let Some(ly) = label {
                        SelectObject(dc, f_small);
                        text(dc, t!("Другие сети", "Other networks", ja: "その他のネットワーク", pt: "Outras redes", zh: "其他网络"), r(20, ly + 2, w - 16, ly + 22), pal().dim, DT_LEFT);
                    }
                    // the connected network on its own card, the others together on one, split by hairlines
                    let others: Vec<usize> = (0..nets.len()).filter(|&i| !nets[i].connected).collect();
                    if let (Some(&a), Some(&b)) = (others.first(), others.last()) {
                        surface(dc, r(12, rows[a].0, w - 12, rows[b].1), card, sc(14));
                    }
                    for (i, n) in nets.iter().enumerate() {
                        let rc = rs[i].0;
                        // rows fade in one after another when the panel opens
                        let t = ease(((age - 40.0 * i as f32) / 220.0).clamp(0.0, 1.0));
                        if t < 1.0 {
                            BUSY.set(true);
                        }
                        let ink = |c: u32| mix(card, c, t);
                        let busy = joining.as_deref() == Some(n.ssid.as_str());
                        if n.connected {
                            surface(dc, rc, card, sc(14));
                        } else if others.last() != Some(&i) {
                            fill(dc, RECT { left: rc.left + sc(48), top: rc.bottom - 1, right: rc.right - sc(14), bottom: rc.bottom }, mix(card, pal().text, 0.08), 0);
                        }
                        let open = hot(Act::Net(i)) || (n.connected && hot(Act::NetOff));
                        g(Act::Net(i), RECT { left: rc.left + sc(4), top: rc.top + sc(4), right: rc.right - sc(4), bottom: rc.bottom - sc(4) }, card, mix(card, pal().text, 0.045), sc(10));
                        // signal arcs; while joining they sweep up one after another
                        let lit = if busy { BUSY.set(true); (now / 230 % 4) as i32 } else { arcs_lit(n.q) };
                        let online = !matches!(state, Link::NoInternet(_));
                        let cy = (rc.top + rc.bottom) / 2;
                        let arc = if n.connected || busy { pal().accent } else { pal().text };
                        wifi_glyph(dc, rc.left + sc(26), cy - sc(1), sc(16), lit, ink(arc), ink(mix(pal().dim, card, 0.55)), if n.connected && !online { 2 } else { 0 });
                        let saved = n.profile.is_some();
                        let (sub, sub_c) = if busy {
                            (format!("{}{}", t!("Подключение", "Connecting", ja: "接続中", pt: "Conectando", zh: "正在连接"), &"...."[..(now / 400 % 4) as usize]), pal().accent)
                        } else if n.connected {
                            let q = conn.map(|c| c.0).unwrap_or(n.q);
                            match conn {
                                _ if !online => (t!("Подключено, без интернета", "Connected, no internet", ja: "接続済み、インターネットなし", pt: "Conectado, sem internet", zh: "已连接，无 Internet").into(), WARN),
                                // under the pointer the line shows the link details instead
                                Some((_, _, rx, tx)) if open => (format!("↓{rx} ↑{tx} {} · {}", t!("Мбит/с", "Mbps", ja: "Mbps", pt: "Mbps", zh: "Mbps"), auth_name(n.auth)), pal().dim),
                                Some((_, phy, ..)) => (format!("{} · {phy} · {q}%", t!("Подключено", "Connected", ja: "接続済み", pt: "Conectado", zh: "已连接")), pal().dim),
                                None => (format!("{} · {q}%", t!("Подключено", "Connected", ja: "接続済み", pt: "Conectado", zh: "已连接")), pal().dim),
                            }
                        } else if !n.secure {
                            (t!("Открытая сеть", "Open network", ja: "オープン ネットワーク", pt: "Rede aberta", zh: "开放网络").into(), WARN)
                        } else if saved {
                            (t!("Сохранена", "Saved", ja: "保存済み", pt: "Salva", zh: "已保存").into(), pal().dim)
                        } else {
                            (String::new(), pal().dim)
                        };
                        let right = rc.right - sc(118);
                        SelectObject(dc, if n.connected { f_semi } else { f_txt });
                        if sub.is_empty() {
                            text(dc, &n.ssid, RECT { left: rc.left + sc(48), right, ..rc }, ink(pal().text), DT_LEFT);
                        } else {
                            text(dc, &n.ssid, RECT { left: rc.left + sc(48), top: cy - sc(19), right, bottom: cy + sc(1) }, ink(pal().text), DT_LEFT);
                            SelectObject(dc, f_small);
                            text(dc, &sub, RECT { left: rc.left + sc(48), top: cy, right, bottom: cy + sc(18) }, ink(sub_c), DT_LEFT);
                        }
                        if busy {
                            // an indeterminate bar sliding along the row's bottom edge
                            let (l, rr) = (rc.left + sc(48), rc.right - sc(16));
                            let span = rr - l;
                            let p = (now % 1300) as f32 / 1300.0;
                            let a = l + ((span as f32) * (ease(p) * 1.3 - 0.3)) as i32;
                            let b = a + span * 3 / 10;
                            fill(dc, RECT { left: l, top: rc.bottom - sc(5), right: rr, bottom: rc.bottom - sc(3) }, mix(card, pal().accent, 0.18), sc(2));
                            fill(dc, RECT { left: a.max(l), top: rc.bottom - sc(5), right: b.min(rr), bottom: rc.bottom - sc(3) }, pal().accent, sc(2));
                        }
                        if n.connected {
                            if open {
                                if let Some(&(ob, _)) = rs.iter().find(|(_, a)| *a == Act::NetOff) {
                                    g(Act::NetOff, ob, card, mix(card, BAD, 0.14), ob.bottom - ob.top);
                                    SelectObject(dc, f_semi);
                                    text(dc, t!("Отключиться", "Disconnect", ja: "切断", pt: "Desconectar", zh: "断开连接"), ob, if hot(Act::NetOff) { BAD } else { pal().dim }, DT_CENTER);
                                }
                            } else {
                                SelectObject(dc, f_glyph);
                                text(dc, "\u{E73E}", RECT { left: rc.right - sc(44), right: rc.right - sc(14), ..rc }, ink(pal().accent), DT_CENTER); // check mark
                            }
                        } else if open && !busy {
                            SelectObject(dc, f_semi);
                            let action = if saved || !n.secure { t!("Подключить", "Connect", ja: "接続", pt: "Conectar", zh: "连接") } else { t!("Ввести пароль", "Enter password", ja: "パスワードを入力", pt: "Digite a senha", zh: "输入密码") };
                            text(dc, action, RECT { left: rc.right - sc(130), right: rc.right - sc(16), ..rc }, pal().accent, DT_RIGHT);
                        } else if n.secure && !busy {
                            SelectObject(dc, f_gs);
                            text(dc, "\u{E72E}", RECT { left: rc.right - sc(42), right: rc.right - sc(14), ..rc }, ink(mix(pal().dim, card, 0.35)), DT_CENTER); // lock
                        }
                    }
                });
            }
            if let Some(&(lr, la)) = rs.iter().find(|(_, a)| matches!(a, Act::Settings(_))) {
                g(la, lr, pal().bg, mix(pal().bg, pal().text, 0.05), sc(10));
                SelectObject(dc, f_txt);
                text(dc, t!("Параметры сети", "Network settings", ja: "ネットワーク設定", pt: "Configurações de rede", zh: "网络设置"), RECT { left: lr.left + sc(8), ..lr }, pal().accent, DT_LEFT);
                SelectObject(dc, f_gs);
                text(dc, "\u{E76C}", RECT { left: lr.right - sc(34), ..lr }, pal().dim, DT_CENTER); // chevron right
            }
            // the right-click menu unfolds downward from where it was opened
            if let Some((ssid, mx, my, t0)) = CTX.with_borrow(|c| c.clone()) {
                let items = ctx_items(&ssid);
                let t = ease((now_ms().saturating_sub(t0) as f32 / 150.0).min(1.0));
                if t < 1.0 {
                    BUSY.set(true);
                }
                let full = sc(12 + CTX_ROW * items.len() as i32);
                let mr = RECT { left: mx, top: my, right: mx + sc(CTX_W), bottom: my + (full as f32 * (0.4 + 0.6 * t)) as i32 };
                fill(dc, RECT { left: mr.left - 1, top: mr.top + sc(2), right: mr.right + 1, bottom: mr.bottom + sc(4) }, mix(pal().bg, 0, if style().light() { 0.12 } else { 0.5 }), sc(14));
                surface(dc, mr, card, sc(12));
                for ((ir, a), (label, what)) in ctx_rects().iter().zip(&items) {
                    if ir.bottom > mr.bottom - sc(4) {
                        break; // still unfolding
                    }
                    g(*a, *ir, card, if *what == 2 { mix(card, BAD, 0.12) } else { mix(card, pal().text, 0.06) }, sc(8));
                    SelectObject(dc, f_txt);
                    text(dc, label, RECT { left: ir.left + sc(12), ..*ir }, if *what == 2 { BAD } else { pal().text }, DT_LEFT);
                }
            }
        }
        Kind::Menu => {
            // header: the app's icon on an accent-tinted tile, its name, and what is open
            MHEAD.with_borrow(|hd| {
                if let Some((ic, glyph, title, sub)) = hd {
                    let tile = r(14, 12, 48, 46);
                    // the app's own icon only: no plate or border behind it
                    if !ic.is_null() {
                        DrawIconEx(dc, tile.left + sc(5), tile.top + sc(5), *ic, sc(24), sc(24), 0, null_mut(), DI_NORMAL);
                    } else {
                        SelectObject(dc, f_glyph); // no app icon (Style, Language): the menu's own symbol
                        text(dc, glyph, tile, pal().accent, DT_CENTER);
                    }
                    SelectObject(dc, f_title);
                    text(dc, title, r(60, 10, w - 14, 32), pal().text, DT_LEFT);
                    SelectObject(dc, f_small);
                    text(dc, sub, r(60, 30, w - 14, 48), pal().dim, DT_LEFT);
                    fill(dc, r(12, MHEAD_H + 4, w - 12, MHEAD_H + 5), pal().line, 0);
                }
            });
            let rs = rects(k);
            MITEMS.with_borrow(|items| {
                // section captions have no rect of their own (not clickable): drawn straight from the row layout
                SelectObject(dc, f_small);
                for (it, (t, b)) in items.iter().zip(menu_rows().0) {
                    if it.head {
                        if it.sep {
                            fill(dc, r(12, t - 5, w - 12, t - 4), pal().line, 0);
                        }
                        text(dc, &it.label, r(20, t + 8, w - 14, b), pal().dim, DT_LEFT);
                    }
                }
                for (rc, a) in rs.iter() {
                    let Act::Menu(i) = *a else { continue };
                    let it = &items[i as usize];
                    if it.sep {
                        fill(dc, RECT { left: rc.left + sc(6), top: rc.top - sc(5), right: rc.right - sc(6), bottom: rc.top - sc(5) + 1 }, pal().line, 0);
                    }
                    let col = if it.danger { BAD } else { pal().text };
                    g(*a, *rc, pal().bg, if it.danger { mix(pal().bg, BAD, 0.22) } else { pal().hover }, sc(8));
                    // plain text rows: a window's own icon is the only picture; the current choice gets an accent dot
                    let mut lx = rc.left + sc(14);
                    if !it.icon.is_null() {
                        DrawIconEx(dc, lx, (rc.top + rc.bottom) / 2 - sc(8), it.icon, sc(16), sc(16), 0, null_mut(), DI_NORMAL);
                        lx += sc(26);
                    }
                    if it.swatch != u32::MAX {
                        let (cy, d) = ((rc.top + rc.bottom) / 2, sc(9));
                        fill(dc, RECT { left: lx, top: cy - d, right: lx + 2 * d, bottom: cy + d }, pal().line, 2 * d); // ring: the dot shows on any background
                        fill(dc, RECT { left: lx + 1, top: cy - d + 1, right: lx + 2 * d - 1, bottom: cy + d - 1 }, it.swatch, 2 * d);
                        lx += sc(28);
                    }
                    let mut rx = rc.right - sc(14);
                    if it.on {
                        let (cy, d) = ((rc.top + rc.bottom) / 2, sc(4));
                        fill(dc, RECT { left: rx - 2 * d, top: cy - d, right: rx, bottom: cy + d }, pal().accent, 2 * d);
                        rx -= sc(18);
                    }
                    SelectObject(dc, f_small);
                    if it.beta {
                        text(dc, "BETA", RECT { left: lx, right: rx, ..*rc }, rgb(255, 59, 48), DT_RIGHT);
                    }
                    if !it.hint.is_empty() {
                        text(dc, &it.hint, RECT { left: lx, right: rx, ..*rc }, mix(pal().dim, pal().bg, 0.25), DT_RIGHT);
                    }
                    SelectObject(dc, f_txt);
                    text(dc, &it.label, RECT { left: lx, right: rx - match it.hint.chars().count() { 0 => 0, 1..=2 => sc(20), _ => sc(96) }, ..*rc }, if it.on { pal().accent } else { col }, DT_LEFT);
                }
            });
        }
        Kind::Start => {
            // Win11 search field: 32 high, control radius 4, inside the 32 px margins.
            surface(dc, r(CONTENT_X, SEARCH_Y, w - CONTENT_X, SEARCH_Y + SEARCH_H), card, sc(8));
            SelectObject(dc, f_glyph);
            text(dc, "\u{E721}", r(CONTENT_X + 8, SEARCH_Y, CONTENT_X + 36, SEARCH_Y + SEARCH_H), pal().dim, DT_CENTER);
            SelectObject(dc, f_body);
            let renaming = RENAME.with_borrow(|r| r.as_ref().map(|(_, b)| b.clone()));
            let query_empty = QUERY.with_borrow(|q| q.is_empty());
            let q = renaming.clone().unwrap_or_else(|| QUERY.with_borrow(|q| q.clone()));
            if q.is_empty() {
                let hint = if renaming.is_some() { t!("Имя вкладки, Enter — готово", "Tab name, Enter to confirm", ja: "タブ名、Enterで確定", pt: "Nome da guia, Enter confirma", zh: "标签名称，Enter 确认") } else { t!("Введите для поиска", "Type to search apps", ja: "アプリを検索", pt: "Digite para pesquisar apps", zh: "输入以搜索应用") };
                text(dc, hint, r(CONTENT_X + 40, SEARCH_Y, w - 72, SEARCH_Y + SEARCH_H), pal().dim, DT_LEFT);
            } else {
                text(dc, &q, r(CONTENT_X + 40, SEARCH_Y, w - 72, SEARCH_Y + SEARCH_H), if SELALL.get() { pal().accent } else { pal().text }, DT_LEFT);
            }
            // a still caret: shows where the typing goes (#235)
            let mut tr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if !q.is_empty() {
                DrawTextW(dc, wide(&q).as_ptr(), -1, &mut tr, DT_SINGLELINE | DT_NOPREFIX | DT_CALCRECT);
            }
            let cx = (sc(CONTENT_X + 40) + tr.right).min(sc(w - 72)) + sc(1);
            fill(dc, RECT { left: cx, top: sc(SEARCH_Y + 6), right: cx + sc(1).max(1), bottom: sc(SEARCH_Y + SEARCH_H - 6) }, pal().accent, 0);
            let rs = rects(k);
            if let Some((kr, ka)) = rs.iter().find(|(_, a)| *a == Act::Keyboard) {
                g(*ka, *kr, card, mix(card, pal().text, 0.1), sc(8));
                SelectObject(dc, f_glyph);
                text(dc, "\u{E765}", *kr, if hot(*ka) { pal().text } else { pal().dim }, DT_CENTER); // keyboard
            }
            let f = filtered();
            if f.is_empty() && !query_empty {
                SelectObject(dc, f_body);
                text(dc, t!("Приложения не найдены", "No apps found", ja: "アプリが見つかりません", pt: "Nenhum app encontrado", zh: "未找到应用"), r(CONTENT_X, RESULT_Y, w - CONTENT_X, RESULT_Y + 40), pal().dim, DT_LEFT);
            }
            // a small Win11-style button (所有应用 > / ‹ 返回 / + 新标签)
            let btn = |rc: RECT, a: Act, label: &str| {
                surface(dc, rc, card, sc(8));
                g(a, inset(rc, 1), card, mix(card, pal().text, 0.08), sc(8));
                SelectObject(dc, f_small);
                text(dc, label, rc, pal().text, DT_CENTER);
            };
            let home = query_empty && active_tab() == 0;
            let layout = if home { home_layout() } else { Vec::new() };
            let home_scroll = SCROLL.get().min(home_max_scroll_of(&layout)) as i32;
            let letters: Vec<(String, RECT)> = if query_empty && !home { all_visible().into_iter().filter_map(|(row, rc)| match row { AllRow::Letter(l) => Some((l, rc)), _ => None }).collect() } else { Vec::new() };
            let group_names: std::collections::HashMap<usize, String> = TABS.lock().unwrap().iter().enumerate().map(|(i, (n, _))| (i, n.clone())).collect();
            let apps = APPS.lock().unwrap();
            if home {
                // the whole home scrolls under the search field and above the footer
                IntersectClipRect(dc, 0, sc(VIEW_TOP), sc(w), sc(h - FOOTER_H));
                let s = home_scroll;
                for (cell, (l, t, rr, b)) in &layout {
                    let rc = r(*l, t - s, *rr, b - s);
                    if rc.bottom <= sc(VIEW_TOP) || rc.top >= sc(h - FOOTER_H) {
                        continue;
                    }
                    match cell {
                        HomeCell::PinnedHeader => {
                            SelectObject(dc, f_body_semi);
                            text(dc, t!("Закреплено", "Pinned", ja: "ピン留め済み", pt: "Fixados", zh: "已固定"), rc, pal().text, DT_LEFT);
                        }
                        HomeCell::RecHeader => {
                            SelectObject(dc, f_body_semi);
                            text(dc, t!("Рекомендации", "Recommended", ja: "おすすめ", pt: "Recomendado", zh: "推荐"), rc, pal().text, DT_LEFT);
                        }
                        HomeCell::LabelHeader(ci) => {
                            SelectObject(dc, f_body_semi);
                            text(dc, group_names.get(ci).map_or("", |n| n.as_str()), rc, pal().text, DT_LEFT);
                        }
                        HomeCell::AllAppsBtn => btn(rc, Act::Tab(1), t!("Все приложения ›", "All apps ›", ja: "すべてのアプリ ›", pt: "Todos os apps ›", zh: "所有应用 ›")),
                        HomeCell::NewLabel => btn(rc, Act::TabNew, t!("+ Новая вкладка", "+ New label", ja: "+ 新しいラベル", pt: "+ Novo rótulo", zh: "+ 新标签")),
                        HomeCell::Empty(ci) => {
                            SelectObject(dc, f_small);
                            let hint = if ci.is_some() {
                                t!("Здесь пока пусто: правый клик по приложению — «Добавить на вкладку»", "Nothing here yet: right-click an app → Add to label", ja: "まだ空です：アプリを右クリック→「ラベルに追加」", pt: "Vazio: clique com o botão direito num app → Adicionar ao rótulo", zh: "此标签还是空的：右键应用 → 添加到标签")
                            } else {
                                t!("Перетащите приложение на кнопку «Пуск» или добавьте из меню по правой кнопке", "Drag an app onto the Start button, or add it from its right-click menu", ja: "アプリをスタート ボタンにドラッグするか、右クリック メニューから追加します", pt: "Arraste um app para o botão Iniciar ou adicione pelo menu do botão direito", zh: "把应用拖到“开始”按钮，或右键应用添加到开始菜单")
                            };
                            text(dc, hint, RECT { left: rc.left + sc(8), ..rc }, pal().dim, DT_LEFT);
                        }
                        HomeCell::Tile(ai, ci) => {
                            if let Some(app) = apps.get(*ai) {
                                paint_tile(dc, rc, app, SEL_TABAPP.get() == Some(*ai), hot(Act::GroupApp(*ai, *ci)), f_small, f_body, f_glyph);
                            }
                        }
                        HomeCell::Rec(ai, used) => {
                            let Some(app) = apps.get(*ai) else { continue };
                            let sel = SEL_TABAPP.get() == Some(*ai);
                            if sel {
                                fill(dc, rc, mix(pal().bg, pal().accent, 0.14), sc(8));
                            }
                            g(Act::RecApp(*ai), rc, if sel { mix(pal().bg, pal().accent, 0.14) } else { pal().bg }, if sel { mix(pal().hover, pal().accent, 0.18) } else { pal().hover }, sc(8));
                            let px = sc(32);
                            let ic = PIN_ICONS.with_borrow_mut(|m| *m.entry(app.1.clone()).or_insert_with(|| lnk_icon_px(&app.1, &lnk_target(&app.1), px)));
                            if !ic.is_null() {
                                DrawIconEx(dc, rc.left + sc(8), (rc.top + rc.bottom - px) / 2, ic, px, px, 0, null_mut(), DI_NORMAL);
                            } else {
                                SelectObject(dc, f_glyph);
                                text(dc, app_glyph(app), RECT { left: rc.left + sc(8), top: rc.top, right: rc.left + sc(8) + px, bottom: rc.bottom }, pal().accent, DT_CENTER);
                            }
                            SelectObject(dc, f_body);
                            text(dc, &app.0, RECT { left: rc.left + sc(52), top: rc.top + sc(6), right: rc.right - sc(8), bottom: rc.top + sc(28) }, pal().text, DT_LEFT);
                            SelectObject(dc, f_small);
                            let sub = if *used { t!("Часто используется", "Frequently used", ja: "よく使うアプリ", pt: "Usado com frequência", zh: "常用") } else { t!("Приложение", "App", ja: "アプリ", pt: "App", zh: "应用") };
                            text(dc, sub, RECT { left: rc.left + sc(52), top: rc.top + sc(28), right: rc.right - sc(8), bottom: rc.bottom - sc(6) }, pal().dim, DT_LEFT);
                        }
                    }
                }
                SelectClipRgn(dc, null_mut());
            } else if query_empty {
                // all apps: back button, title, new-label entry, letter headers
                for (rc, a) in &rs {
                    match *a {
                        Act::Tab(0) => btn(*rc, *a, t!("‹ Назад", "‹ Back", ja: "‹ 戻る", pt: "‹ Voltar", zh: "‹ 返回")),
                        Act::TabNew => btn(*rc, *a, t!("+ Новая вкладка", "+ New label", ja: "+ 新しいラベル", pt: "+ Novo rótulo", zh: "+ 新标签")),
                        _ => {}
                    }
                }
                SelectObject(dc, f_body_semi);
                text(dc, t!("Все приложения", "All apps", ja: "すべてのアプリ", pt: "Todos os apps", zh: "所有应用"), r(CONTENT_X + 104, 72, w - CONTENT_X - 176, 104), pal().text, DT_LEFT);
                for (letter, rc) in &letters {
                    text(dc, letter, RECT { left: rc.left + sc(8), top: rc.top, right: rc.right, bottom: rc.bottom }, pal().dim, DT_LEFT);
                }
            }
            for (rc, a) in &rs {
                match *a {
                    Act::App(i) | Act::Child(i) => {
                        let ind = if matches!(*a, Act::Child(_)) { sc(24) } else { 0 }; // folder children sit indented
                        // the list is reloaded on a background thread: an index from a moment ago may be gone
                        let Some(app) = f.get(i).and_then(|&ai| apps.get(ai)) else { continue };
                        // the row that was just pinned pulses in the accent colour for a moment
                        let pulse = JUST.with_borrow(|j| {
                            let age = now_ms().saturating_sub(j.1) as f32 / 1200.0;
                            if age < 1.0 && !j.0.is_empty() && app.1 == wide(&j.0) { (1.0 - age) * (1.0 - age) } else { 0.0 }
                        });
                        let sel = i == SEL.get(); // what Enter opens
                        if pulse > 0.0 || sel {
                            BUSY.set(BUSY.get() || pulse > 0.0);
                            fill(dc, *rc, mix(if sel { mix(pal().bg, pal().accent, 0.14) } else { pal().bg }, pal().accent, 0.45 * pulse), sc(8));
                        }
                        g(*a, *rc, if sel { mix(pal().bg, pal().accent, 0.14) } else { pal().bg }, if sel { mix(pal().hover, pal().accent, 0.18) } else { pal().hover }, sc(8));
                        if sel {
                            fill(dc, RECT { left: rc.left, top: rc.top + sc(10), right: rc.left + sc(3), bottom: rc.bottom - sc(10) }, pal().accent, sc(3));
                        }
                        let ic = ICONS.with_borrow_mut(|m| {
                            *m.entry(app.1.clone()).or_insert_with(|| {
                                let t = lnk_target(&app.1);
                                lnk_icon(&app.1, &t)
                            })
                        });
                        if !ic.is_null() {
                            DrawIconEx(dc, rc.left + sc(13) + ind, (rc.top + rc.bottom - icon_px()) / 2, ic, icon_px(), icon_px(), 0, null_mut(), DI_NORMAL); // at its loaded size: no stretching
                        } else {
                            SelectObject(dc, f_glyph);
                            text(dc, app_glyph(app), RECT { left: rc.left + sc(13) + ind, top: rc.top, right: rc.left + sc(13) + ind + icon_px(), bottom: rc.bottom }, pal().accent, DT_CENTER);
                        }
                        let apath = wstr(&app.1);
                        SelectObject(dc, f_body);
                        // the kind label only earns its place in search results; the all-apps list is all apps
                        text(dc, &app.0, RECT { left: rc.left + sc(52) + ind, top: rc.top, right: rc.right - sc(if query_empty { 14 } else { 110 }), bottom: rc.bottom }, pal().text, DT_LEFT);
                        SelectObject(dc, f_small);
                        let kind = if query_empty { "" } else if sel { "Enter ↵" } else if apath.starts_with("micpe-settings:") { t!("Параметры", "Settings", ja: "設定", pt: "Configurações", zh: "设置") } else if apath.starts_with("shell:") { t!("Приложение", "App", ja: "アプリ", pt: "App", zh: "应用") } else if std::path::Path::new(&apath).is_file() { t!("Файл", "File", ja: "ファイル", pt: "Arquivo", zh: "文件") } else { "" };
                        text(dc, kind, RECT { left: rc.right - sc(110), top: rc.top, right: rc.right - sc(14), bottom: rc.bottom }, pal().dim, DT_RIGHT);
                    }
                    Act::Folder(fi) => {
                        let folders = FOLDERS.lock().unwrap();
                        let Some((name, _)) = folders.get(fi) else { continue };
                        let open = EXPANDED.with_borrow(|s| s.contains(&fi)) || (PREVIEW_EXPAND_FIRST.load(Relaxed) && fi == 0);
                        let sel = SEL_FOLDER.get() == Some(fi);
                        if sel {
                            fill(dc, *rc, mix(pal().bg, pal().accent, 0.14), sc(8));
                        }
                        g(*a, *rc, if sel { mix(pal().bg, pal().accent, 0.14) } else { pal().bg }, if sel { mix(pal().hover, pal().accent, 0.18) } else { pal().hover }, sc(8));
                        if sel {
                            fill(dc, RECT { left: rc.left, top: rc.top + sc(10), right: rc.left + sc(3), bottom: rc.bottom - sc(10) }, pal().accent, sc(3));
                        }
                        let fic = winrust_common::shell_icon::known("folder", icon_px()) as HICON;
                        if !fic.is_null() {
                            DrawIconEx(dc, rc.left + sc(13), (rc.top + rc.bottom - icon_px()) / 2, fic, icon_px(), icon_px(), 0, null_mut(), DI_NORMAL);
                        } else {
                            SelectObject(dc, f_glyph);
                            text(dc, "\u{E8B7}", RECT { left: rc.left + sc(13), top: rc.top, right: rc.left + sc(45), bottom: rc.bottom }, pal().accent, DT_CENTER); // folder
                        }
                        SelectObject(dc, f_body);
                        text(dc, name, RECT { left: rc.left + sc(52), top: rc.top, right: rc.right - sc(40), bottom: rc.bottom }, pal().text, DT_LEFT);
                        SelectObject(dc, f_glyph);
                        text(dc, if open { "\u{E70D}" } else { "\u{E76C}" }, RECT { left: rc.right - sc(40), top: rc.top, right: rc.right - sc(8), bottom: rc.bottom }, pal().dim, DT_CENTER); // chevron down / right
                    }
                    Act::Power(_) => {
                        glow(dc, rc.top * 4096 + rc.left + 1_000_000, hot(*a), *rc, pal().bg, pal().hover, sc(8));
                        SelectObject(dc, f_glyph);
                        text(dc, "\u{E7E8}", *rc, pal().text, DT_CENTER);
                    }
                    _ => {}
                }
            }
            drop(apps);
            // footer: a hairline, the user (avatar + name) on the left, power on the right
            fill(dc, r(CONTENT_X, h - FOOTER_H, w - CONTENT_X, h - FOOTER_H + 1), pal().line, 0);
            fill(dc, r(CONTENT_X, h - 48, CONTENT_X + 32, h - 16), mix(pal().bg, pal().accent, 0.35), sc(32));
            SelectObject(dc, f_glyph);
            text(dc, "\u{E77B}", r(CONTENT_X, h - 48, CONTENT_X + 32, h - 16), pal().accent, DT_CENTER);
            SelectObject(dc, f_body);
            let note = NOTE.with_borrow(|n| n.clone());
            let hint = if !note.is_empty() { note } else { std::env::var("USERNAME").unwrap_or_else(|_| "MICPE".into()) };
            text(dc, &hint, r(CONTENT_X + 44, h - 56, w - 160, h - 8), pal().text, DT_LEFT);
        }
    }

    BitBlt(wdc, 0, 0, cr.right, cr.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, of);
    for f in [f_txt, f_small, f_glyph, f_title, f_big, f_semi, f_head, f_gs, f_label, f_body, f_body_semi] {
        DeleteObject(f);
    }
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    if BUSY.get() {
        SetTimer(hw, 2, 16, None); // next animation frame
    } else {
        KillTimer(hw, 2);
    }
    EndPaint(hw, &ps);
}

// ---------- window proc ----------

unsafe extern "system" fn proc(hw: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_TIMER && wp == 3 {
        anim_step(hw); // also for the fading-out ghost window
        return 0;
    }
    if hw != FH.get() {
        return DefWindowProcW(hw, msg, wp, lp); // ghost or a window still being created
    }
    let Some(k) = FLY.get() else { return DefWindowProcW(hw, msg, wp, lp) };
    let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16 & 0xffff) as i16 as i32);
    match msg {
        WM_PAINT => paint(hw, k),
        WM_ERASEBKGND => return 1,
        WM_ACTIVATE if wp & 0xffff == 0 && !PREVIEW.load(Relaxed) => {
            // A file drag that began elsewhere (desktop icon, folder window) deactivates this panel with the button still
            // down: keep Start open so the drop can land on it, and close once the button is up (timer 6).
            if k == Kind::Start && GetAsyncKeyState(VK_LBUTTON as i32) < 0 {
                SetTimer(hw, 6, 150, None);
            } else {
                DEACT.set((Some(k), now_ms()));
                close();
            }
        }
        WM_TIMER if wp == 6 => {
            if GetAsyncKeyState(VK_LBUTTON as i32) >= 0 {
                KillTimer(hw, 6);
                if GetForegroundWindow() != hw {
                    close();
                }
            }
        }
        WM_DROPFILES => on_files(hw, wp as HDROP),
        WM_TIMER if wp == 2 => {
            InvalidateRect(hw, null(), 0);
        }
        WM_TIMER => {
            if k == Kind::Cal {
                crate::notif::refresh();
            }
            if k == Kind::Wifi && PASS.with_borrow(|p| p.is_none()) {
                read_nets();
                let (w, h) = (sc(size(k).0), sc(size(k).1));
                // the panel hangs above the bar: keep its bottom edge where it is and grow / shrink upward
                let (x, _) = FIN.get();
                let y = pop_y(h);
                FIN.set((x, y));
                SetWindowPos(hw, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                SetWindowRgn(hw, CreateRoundRectRgn(0, 0, w + 1, h + 1, rr(16), rr(16)), 1);
            }
            InvalidateRect(hw, null(), 0);
        }
        WM_MOUSEMOVE => {
            if let Some((t, down, _)) = TILE_GRAB.get() {
                TILE_GRAB.set(Some((t, down, (x, y))));
                InvalidateRect(hw, null(), 0);
            }
            if DRAG.get() != 0 {
                let want = if DRAG.get() == 1 { Act::VolSlide } else { Act::BrightSlide };
                if let Some((rc, a)) = rects(k).into_iter().find(|(_, a)| *a == want) {
                    slide(a, x, rc);
                }
            }
            let o = act_at(k, x, y).map(|a| a.1);
            if OVER.replace(o) != o || DRAG.get() != 0 {
                InvalidateRect(hw, null(), 0);
            }
        }
        WM_LBUTTONDOWN => {
            let hit = act_at(k, x, y);
            if CTX.with_borrow(|c| c.is_some()) && !matches!(hit, Some((_, Act::Ctx(_)))) {
                CTX.set(None); // a click beside the open menu only closes it
            } else if let Some((rc, a)) = hit {
                // a tile acts when the button comes up: until then it may be a drag
                if let Act::Tile(i) = a {
                    TILE_GRAB.set(Some((i, (x, y), (x, y))));
                    SetCapture(hw);
                } else {
                    run_act(a, rc, x);
                }
            }
            if FLY.get().is_some() {
                InvalidateRect(hw, null(), 0);
            }
        }
        WM_RBUTTONUP => {
            match (k, act_at(k, x, y)) {
                (Kind::Start, Some((_, Act::App(i) | Act::Child(i)))) => app_menu(hw, i, x, y),
                (Kind::Start, Some((_, Act::GroupApp(ai, ci)))) => app_menu_app(hw, ai, x, y, ci),
                (Kind::Start, Some((_, Act::GroupHeader(Some(ci))))) => tab_menu(hw, ci, x, y),
                (Kind::Start, Some((_, Act::RecApp(ai)))) => app_menu_app(hw, ai, x, y, None),
                (Kind::Wifi, Some((_, Act::Net(_) | Act::NetOff))) if PASS.with_borrow(|p| p.is_none()) => {
                    let i = if let Some((_, Act::Net(i))) = act_at(k, x, y) { i } else { NETS.with_borrow(|n| n.iter().position(|n| n.connected)).unwrap_or(0) };
                    if let Some(ssid) = NETS.with_borrow(|n| n.get(i).map(|n| n.ssid.clone())) {
                        // keep the menu inside the panel
                        let (pw, ph) = (sc(size(k).0), sc(size(k).1));
                        let mh = sc(12 + CTX_ROW * ctx_items(&ssid).len() as i32);
                        CTX.set(Some((ssid, x.min(pw - sc(CTX_W) - sc(8)).max(sc(8)), y.min(ph - mh - sc(8)).max(sc(8)), now_ms())));
                    }
                }
                _ => {}
            }
            InvalidateRect(hw, null(), 0);
        }
        WM_LBUTTONUP => {
            if let Some(g) = TILE_GRAB.take() {
                ReleaseCapture();
                match tile_under(x, y) {
                    // not moved: a click (a drag that came back to its own place does nothing)
                    Some(i) if i == g.0 && !dragging((g.0, g.1, (x, y))) => {
                        let (l, t) = tile_at(i);
                        run_act(Act::Tile(i), r(l, t, l + Q_TILE_W, t + Q_TILE_H), x);
                    }
                    Some(i) if i != g.0 => set_order(moved(order(), g.0, i)),
                    _ => {}
                }
                if FLY.get().is_some() {
                    InvalidateRect(hw, null(), 0);
                }
            }
            let d = DRAG.replace(0);
            if d != 0 {
                ReleaseCapture();
                if d == 2 {
                    set_brightness(BRIGHT.load(Relaxed));
                }
            }
        }
        WM_MOUSEWHEEL => {
            let up = (wp >> 16) as i16 > 0;
            match k {
                Kind::Quick => add_volume(if up { 2 } else { -2 }),
                Kind::Start => {
                    // the home scrolls by px, the lists by rows
                    let step = if QUERY.with_borrow(|q| q.is_empty()) && active_tab() == 0 { 56 } else { 2 };
                    SCROLL.set(if up { SCROLL.get().saturating_sub(step) } else { (SCROLL.get() + step).min(start_max_scroll()) });
                }
                _ => {}
            }
            InvalidateRect(hw, null(), 0);
        }
        WM_KEYDOWN if k == Kind::Start && [VK_DOWN, VK_UP, VK_LEFT, VK_RIGHT].contains(&(wp as u16)) => {
            // arrows move what Enter opens: geometrically over the home grid / recommended rows,
            // by row over the all-apps list (folders included) and the search results
            let down = wp == VK_DOWN as usize;
            if QUERY.with_borrow(|q| q.is_empty()) && active_tab() == 0 {
                let items = home_apps();
                if !items.is_empty() {
                    let cur = SEL_TABAPP.get().and_then(|ai| items.iter().position(|(a, _)| *a == ai));
                    let next = match cur {
                        None => 0,
                        Some(ci) => {
                            let (cl, ct, cr, cb) = items[ci].1;
                            let (cx, cy) = ((cl + cr) / 2, (ct + cb) / 2);
                            items
                                .iter()
                                .enumerate()
                                .filter(|(i, _)| *i != ci)
                                .filter_map(|(i, (_, (l, t, rr, b)))| {
                                    let (x, y) = ((l + rr) / 2, (t + b) / 2);
                                    let (dx, dy) = (x - cx, y - cy);
                                    // primary distance along the arrow, secondary across it
                                    let score = if wp == VK_DOWN as usize && dy > 0 {
                                        Some(dy * 4 + dx.abs())
                                    } else if wp == VK_UP as usize && dy < 0 {
                                        Some(-dy * 4 + dx.abs())
                                    } else if wp == VK_RIGHT as usize && dx > 0 {
                                        Some(dx * 4 + dy.abs())
                                    } else if wp == VK_LEFT as usize && dx < 0 {
                                        Some(-dx * 4 + dy.abs())
                                    } else {
                                        None
                                    };
                                    score.map(|v| (v, i))
                                })
                                .min()
                                .map_or(ci, |(_, i)| i)
                        }
                    };
                    SELPOS.set(next);
                    SEL_TABAPP.set(Some(items[next].0));
                    // keep the selected cell inside the home viewport
                    let (_, t, _, b) = items[next].1;
                    let view_b = size(Kind::Start).1 - FOOTER_H;
                    let mut sc_px = SCROLL.get() as i32;
                    if t - sc_px < VIEW_TOP {
                        sc_px = t - VIEW_TOP;
                    } else if b - sc_px > view_b {
                        sc_px = b - view_b;
                    }
                    SCROLL.set(sc_px.clamp(0, home_max_scroll() as i32) as usize);
                    InvalidateRect(hw, null(), 0);
                }
            } else if QUERY.with_borrow(|q| q.is_empty()) {
                let rows = start_rows_all();
                if !rows.is_empty() && (down || wp == VK_UP as usize) {
                    let pos = if down { (SELPOS.get() + 1).min(rows.len() - 1) } else { SELPOS.get().saturating_sub(1) };
                    SELPOS.set(pos);
                    match rows[pos] {
                        StartRow::App(i) | StartRow::Child(i) => {
                            SEL.set(i);
                            SEL_FOLDER.set(None);
                        }
                        StartRow::Folder(fi) => SEL_FOLDER.set(Some(fi)),
                    }
                    // SCROLL counts grouped rows (letter headers included): find this row among them
                    let grouped = all_rows_grouped();
                    let gp = grouped.iter().position(|r| *r == AllRow::Row(rows[pos])).unwrap_or(pos);
                    SCROLL.set(SCROLL.get().min(gp).max(gp.saturating_sub(10)).min(all_max_scroll()));
                    InvalidateRect(hw, null(), 0);
                }
            } else if down || wp == VK_UP as usize {
                let n = filtered().len();
                if n > 0 {
                    let s = if down { (SEL.get() + 1).min(n - 1) } else { SEL.get().saturating_sub(1) };
                    SEL.set(s);
                    SCROLL.set(SCROLL.get().min(s).max((s + 1).saturating_sub(ROWS)));
                    InvalidateRect(hw, null(), 0);
                }
            }
        }
        WM_CHAR => {
            let c = wp as u32;
            if k == Kind::Start && RENAME.with_borrow(|r| r.is_some()) {
                // inline tab rename in the search field: Enter confirms, Esc cancels
                let rn = RENAME.with_borrow_mut(|r| r.take());
                if let Some((ci, mut buf)) = rn {
                    match c {
                        13 => {
                            if tabs_rename(&mut TABS.lock().unwrap(), ci, &buf) {
                                tabs_save();
                            }
                        }
                        27 => {}
                        8 => {
                            buf.pop();
                            RENAME.set(Some((ci, buf)));
                        }
                        _ => {
                            if let Some(ch) = char::from_u32(c).filter(|_| c >= 32) {
                                buf.push(ch);
                            }
                            RENAME.set(Some((ci, buf)));
                        }
                    }
                }
                InvalidateRect(hw, null(), 0);
                return 0;
            }
            if c == 27 {
                if CTX.with_borrow(|c| c.is_some()) {
                    CTX.set(None);
                } else if PASS.with_borrow(|p| p.is_some()) {
                    PASS.set(None);
                } else if k == Kind::Start && QUERY.with_borrow(|q| !q.is_empty()) {
                    QUERY.set(String::new()); // Esc clears the search first, the next one closes
                    SCROLL.set(0);
                    SEL.set(0); SELPOS.set(0); SEL_FOLDER.set(None);
                } else if k == Kind::Start && active_tab() != 0 {
                    ACTIVE_TAB.set(0); // Esc from all apps goes back home first
                    SCROLL.set(0);
                    SELPOS.set(0); SEL_FOLDER.set(None);
                } else {
                    close();
                    return 0;
                }
            } else if k == Kind::Wifi && PASS.with_borrow(|p| p.is_some()) {
                if c == 13 {
                    if let Some((i, p)) = PASS.take() {
                        NETS.with_borrow(|n| wifi_join(&n[i], &p));
                    }
                } else if let Some(p) = PASS.with_borrow_mut(|p| p.as_mut().map(|p| &mut p.1 as *mut String)) {
                    let p = &mut *p;
                    if c == 8 {
                        p.pop();
                    } else if let Some(ch) = char::from_u32(c).filter(|_| c >= 32) {
                        p.push(ch);
                    }
                }
            } else if k == Kind::Menu {
                let ch: String = char::from_u32(c).into_iter().flat_map(char::to_lowercase).collect();
                let hit = MKEYS.with_borrow_mut(|(typed, keys)| {
                    typed.push_str(&if ch.is_ascii() { ch } else { flip_layout(&ch) });
                    let hit = keys.iter().position(|k| *k == typed.as_str());
                    if !keys.iter().any(|k| k.starts_with(typed.as_str())) {
                        typed.clear();
                    }
                    hit
                });
                if let Some(i) = hit {
                    close();
                    if let Some(pick) = MPICK.take() {
                        pick(i);
                    }
                    return 0;
                }
            } else if k == Kind::Start {
                if c == 13 {
                    if active_tab() == 0 && QUERY.with_borrow(|q| q.is_empty()) {
                        if let Some(ai) = SEL_TABAPP.get() {
                            if launch_app(ai) {
                                close();
                                return 0;
                            }
                        }
                    } else if let Some(fi) = SEL_FOLDER.get() {
                        EXPANDED.with_borrow_mut(|s| {
                            if !s.remove(&fi) {
                                s.insert(fi);
                            }
                        });
                        SCROLL.set(SCROLL.get().min(start_max_scroll()));
                    } else if launch(SEL.get()) {
                        close();
                        return 0;
                    }
                } else {
                    QUERY.with_borrow_mut(|q| {
                        let all = SELALL.replace(false);
                        if c == 1 {
                            SELALL.set(!q.is_empty()); // Ctrl+A
                        } else if c == 127 {
                            // Ctrl+Backspace: the last word
                            if all { q.clear() } else { let t = q.trim_end().len(); q.truncate(q[..t].rfind(' ').map_or(0, |i| i + 1)); }
                        } else if c == 8 {
                            if all { q.clear() } else { q.pop(); }
                        } else if let Some(ch) = char::from_u32(c).filter(|_| c >= 32) {
                            if all { q.clear() }
                            q.push(ch);
                        }
                    });
                    SCROLL.set(0);
                    SEL.set(0); SELPOS.set(0); SEL_FOLDER.set(None);
                }
            }
            InvalidateRect(hw, null(), 0);
        }
        _ => return DefWindowProcW(hw, msg, wp, lp),
    }
    0
}

#[cfg(test)]
mod tile_glide_tests {
    #[test]
    fn glides_reach_their_place() {
        let mut x = 0.0;
        for _ in 0..10 {
            x = super::glide(x, 100.0, 16.0);
        }
        assert!(x > 85.0 && x < 100.0, "{x}");
        assert_eq!(super::glide(0.0, 100.0, 500.0), 100.0); // the panel just opened: no glide
    }
}

#[cfg(test)]
mod tests {
    use super::{flip_layout, score, init, is_open, toggle, close_now, Kind, FLY, FH, GetModuleHandleW, SetProcessDPIAware, null, null_mut, DestroyWindow, IsWindow};

    #[test]
    fn tabs_parse_serialize_and_edit() {
        use super::{parse_tabs, serialize_tabs, tabs_add, tabs_create, tabs_delete, tabs_remove, tabs_rename};
        let mut tabs = parse_tabs("[工具]\nC:\\a.lnk\nC:\\b.lnk\n[游戏]\nC:\\c.lnk\n");
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].1.len(), 2);
        assert_eq!(parse_tabs(&serialize_tabs(&tabs)), tabs);
        assert!(!tabs_add(&mut tabs, 0, "c:\\A.LNK")); // already there, case-insensitive
        assert!(tabs_add(&mut tabs, 0, "C:\\d.lnk"));
        assert!(tabs_remove(&mut tabs, 0, "C:\\b.lnk"));
        assert!(!tabs_remove(&mut tabs, 9, "C:\\b.lnk"));
        let ci = tabs_create(&mut tabs, "工具");
        assert_eq!(tabs[ci].0, "工具2"); // unique-ified
        assert!(!tabs_rename(&mut tabs, ci, "  "));
        assert!(tabs_rename(&mut tabs, ci, "工作"));
        assert_eq!(tabs[ci].0, "工作");
        assert!(tabs_delete(&mut tabs, ci));
        assert!(!tabs_delete(&mut tabs, ci));
        assert!(parse_tabs("").is_empty());
        assert!(parse_tabs("orphan.lnk").is_empty()); // items before any [tab] are ignored
    }

    #[test]
    fn all_apps_folders_expand_in_place() {
        use super::{merge_rows, StartRow};
        let apps = vec![("Alpha".to_string(), 0usize), ("Zeta".to_string(), 3usize)];
        let folders = vec![("Middle".to_string(), vec![1usize, 2usize])];
        assert_eq!(merge_rows(&apps, &folders, &[false]), vec![StartRow::App(0), StartRow::Folder(0), StartRow::App(3)]);
        assert_eq!(
            merge_rows(&apps, &folders, &[true]),
            vec![StartRow::App(0), StartRow::Folder(0), StartRow::Child(1), StartRow::Child(2), StartRow::App(3)]
        );
        assert_eq!(merge_rows(&apps, &[], &[]), vec![StartRow::App(0), StartRow::App(3)]);
    }

    #[test]
    fn letter_key_pinyin_initials() {
        use super::letter_key;
        for (name, key) in [
            ("文件资源管理器", "W"),
            ("设置", "S"),
            ("任务管理器", "R"),
            ("照片", "Z"),
            ("音乐", "Y"),
            ("视频", "S"),
            ("浏览器", "L"),
            ("终端", "Z"),
            ("命令提示符", "M"),
            ("回收站", "H"),
            ("此电脑", "C"),
            ("计算器", "J"),
            ("记事本", "J"),
            ("控制面板", "K"),
            ("设备管理器", "S"),
            ("磁盘管理", "C"),
            ("网络连接", "W"),
            ("系统属性", "X"),
            ("程序和功能", "C"),
            ("显示设置", "X"),
            ("声音设置", "S"),
            ("蓝牙设置", "L"),
            ("个性化", "G"),
            ("任务栏设置", "R"),
            ("注册表编辑器", "Z"),
            ("工具", "G"),
            ("Chrome", "C"),
            ("edge", "E"),
            ("7-Zip", "#"),
            ("龘", "#"), // unmapped hanzi stays in the # group
            ("", "#"),
        ] {
            assert_eq!(letter_key(name), key, "{name}");
        }
    }

    #[test]
    fn all_apps_chinese_names_sort_under_pinyin() {
        use super::{merge_rows, StartRow};
        let apps = vec![("照片".to_string(), 0usize), ("设置".to_string(), 1), ("文件资源管理器".to_string(), 2), ("Chrome".to_string(), 3), ("此电脑".to_string(), 4)];
        // C: Chrome, 此电脑; S: 设置; W: 文件资源管理器; Z: 照片
        assert_eq!(merge_rows(&apps, &[], &[]), vec![StartRow::App(3), StartRow::App(4), StartRow::App(1), StartRow::App(2), StartRow::App(0)]);
    }

    #[test]
    fn layout_flip_both_ways() {
        assert_eq!(flip_layout("сркщьу"), "chrome");
        assert_eq!(flip_layout("ntktuhfv"), "телеграм");
        assert_eq!(flip_layout("vs code"), "мы сщву");
    }

    /// The Win button always opens Start: a press right after a close is not dropped, and a state left saying "open" with no
    /// window behind it (CreateWindowExW failed) does not turn the button into a close-only no-op.
    #[test]
    fn win_button_always_opens_start() {
        unsafe {
            SetProcessDPIAware();
            init(GetModuleHandleW(null()));
            toggle(Kind::Start);
            assert!(is_open(Kind::Start), "the first press opens Start");
            toggle(Kind::Start);
            assert!(!is_open(Kind::Start), "the second press closes it");
            toggle(Kind::Start);
            assert!(is_open(Kind::Start), "a press right after the close opens it again");
            let live = FH.get();
            assert!(!live.is_null() && IsWindow(live) != 0);
            DestroyWindow(live);
            close_now();
            // the window is gone but the state still says "open" (what a failed creation or a kill behind our back leaves)
            FLY.set(Some(Kind::Start));
            FH.set(null_mut());
            toggle(Kind::Start);
            assert!(is_open(Kind::Start) && IsWindow(FH.get()) != 0, "the press opens a real panel");
            close_now();
        }
    }

    #[test]
    fn ranking() {
        assert_eq!(score("visual studio code", "vis"), Some(0));
        assert_eq!(score("visual studio code", "cod"), Some(1));
        assert_eq!(score("visual studio code", "vsc"), Some(2));
        assert_eq!(score("calculator", "cul"), Some(3));
        assert_eq!(score("calculator", "xyz"), None);
        assert_eq!(score("calculator", ""), None);
        assert_eq!(score("v", "v"), Some(0)); // one-letter initials do not count, the prefix does
    }
}

#[cfg(test)]
mod tile_tests {
    use super::*;

    #[test]
    fn saved_order_survives_junk_and_moves() {
        assert_eq!(parse_order(""), [0, 1, 2]);
        assert_eq!(parse_order("2 2 99 x 0"), [2, 0, 1]);
        let o = parse_order("");
        assert_eq!(moved(o, 0, 2), [1, 2, 0]);
        assert_eq!(moved(o, 2, 0), [2, 0, 1]);
        assert_eq!(moved(o, 1, 1), o);
    }

    #[test]
    fn quick_tiles_fit_the_360_panel() {
        // 12 margin + 3 tiles of 108 + 2 gaps of 6 + 12 margin = 360
        assert_eq!(slot(0), (Q_PAD, 16));
        assert_eq!(slot(2).0 + Q_TILE_W, 360 - Q_PAD);
    }
}
