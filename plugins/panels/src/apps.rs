// SPDX-License-Identifier: GPL-3.0-or-later
//! The search index: applications (Start-menu shortcuts, the shell Apps folder, the classic
//! panels and MICPE's own components) plus files by name under the usual user folders.
//! Scoring (prefix / word / initials / substring, with an EN<->RU layout flip) and the
//! AppsFolder enumeration are adapted from plugins/topbar/src/fly.rs (MIT OR Apache-2.0).
#![allow(unsafe_op_in_unsafe_fn)]
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    App,
    File,
}

#[derive(Clone)]
pub struct Entry {
    pub name: String,
    pub target: String, // path, ::{CLSID}, shell:AppsFolder\<id> or micpe-settings:<page>
    pub args: Option<String>,
    pub kind: Kind,
}

static INDEX: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static VERSION: AtomicU64 = AtomicU64::new(0); // bumped when the background index lands
static USAGE: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);

pub fn version() -> u64 {
    VERSION.load(Relaxed)
}

/// Builds the index on a background thread; the panel repaints when `version()` changes.
pub fn load() {
    std::thread::spawn(|| {
        let mut v = load_apps();
        v.extend(load_files());
        *INDEX.lock().unwrap() = v;
        VERSION.fetch_add(1, Relaxed);
    });
}

fn walk_apps(dir: &Path, depth: u8, out: &mut Vec<Entry>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() && depth < 4 {
            walk_apps(&p, depth + 1, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
            let name = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
            if !name.to_lowercase().contains("uninstall") {
                out.push(Entry { name, target: p.to_string_lossy().into_owned(), args: None, kind: Kind::App });
            }
        }
    }
}

fn load_apps() -> Vec<Entry> {
    let mut v: Vec<Entry> = Vec::new();
    for (var, sub) in [("ProgramData", r"Microsoft\Windows\Start Menu\Programs"), ("APPDATA", r"Microsoft\Windows\Start Menu\Programs")] {
        if let Some(b) = std::env::var_os(var) {
            walk_apps(&PathBuf::from(b).join(sub), 0, &mut v);
        }
    }
    // Store apps (Settings, Calculator, Terminal, Photos...) have no .lnk: the shell's Apps folder lists them
    let have: std::collections::HashSet<String> = v.iter().map(|a| a.name.to_lowercase()).collect();
    for (name, id) in apps_folder() {
        let ok = id.contains('!') || id.to_lowercase().ends_with(".exe") || id.starts_with("Microsoft.Windows."); // apps, not docs / web links
        if ok && !have.contains(&name.to_lowercase()) && !name.to_lowercase().contains("uninstall") {
            v.push(Entry { name, target: format!(r"shell:AppsFolder\{id}"), args: None, kind: Kind::App });
        }
    }
    // the classic panels Windows' own search finds and neither list above has
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    for (name, file) in [
        (t!("Программы и компоненты", "Programs and Features", ja: "プログラムと機能", pt: "Programas e Recursos", zh: "程序和功能"), "appwiz.cpl"),
        (t!("Диспетчер устройств", "Device Manager", ja: "デバイス マネージャー", pt: "Gerenciador de Dispositivos", zh: "设备管理器"), "devmgmt.msc"),
        (t!("Управление дисками", "Disk Management", ja: "ディスクの管理", pt: "Gerenciamento de Disco", zh: "磁盘管理"), "diskmgmt.msc"),
        (t!("Сетевые подключения", "Network Connections", ja: "ネットワーク接続", pt: "Conexões de Rede", zh: "网络连接"), "ncpa.cpl"),
        (t!("Свойства системы", "System Properties", ja: "システムのプロパティ", pt: "Propriedades do Sistema", zh: "系统属性"), "sysdm.cpl"),
    ] {
        v.push(Entry { name: name.to_string(), target: format!(r"{sys}\System32\{file}"), args: None, kind: Kind::App });
    }
    // MICPE's own components, with proper names (the PE has no Start-menu shortcuts for them).
    // They are sibling exes next to the core; only listed when the exe is actually there.
    let own = winrust_common::exe_dir();
    let sys32 = PathBuf::from(&sys).join("System32");
    let ours: [(&str, PathBuf, Option<&str>); 8] = [
        (t!("Этот компьютер", "This PC", ja: "PC", pt: "Este Computador", zh: "此电脑"), PathBuf::from("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), None),
        (t!("Параметры", "Settings", ja: "設定", pt: "Configurações", zh: "设置"), own.join("MICPE-Settings.exe"), None),
        (t!("Диспетчер задач", "Task Manager", ja: "タスク マネージャー", pt: "Gerenciador de Tarefas", zh: "任务管理器"), own.join("MICPE-TaskMgr.exe"), None),
        (t!("Фото", "Photos", ja: "フォト", pt: "Fotos", zh: "照片"), own.join("MICPE-PhotoView.exe"), None),
        (t!("Быстрые настройки", "Quick settings", ja: "クイック設定", pt: "Configurações rápidas", zh: "快速设置"), own.join("MICPE-Panels.exe"), Some("--quick")),
        (t!("Командная строка", "Command Prompt", ja: "コマンド プロンプト", pt: "Prompt de Comando", zh: "命令提示符"), sys32.join("cmd.exe"), None),
        (t!("Редактор реестра", "Registry Editor", ja: "レジストリ エディター", pt: "Editor do Registro", zh: "注册表编辑器"), PathBuf::from(&sys).join("regedit.exe"), None),
        (t!("Блокнот", "Notepad", ja: "メモ帳", pt: "Bloco de Notas", zh: "记事本"), sys32.join("notepad.exe"), None),
    ];
    for (name, path, args) in ours {
        let s = path.to_string_lossy();
        let ok = if s.starts_with("::{") { own.join("MICPE-Shell.exe").is_file() } else { path.is_file() };
        if ok {
            v.push(Entry { name: name.to_string(), target: s.into_owned(), args: args.map(str::to_string), kind: Kind::App });
        }
    }
    // settings pages, so search covers apps, settings and files alike
    for (name, page) in [
        (t!("Параметры дисплея", "Display settings", ja: "ディスプレイ設定", pt: "Configurações de tela", zh: "显示设置"), "display"),
        (t!("Параметры звука", "Sound settings", ja: "サウンド設定", pt: "Configurações de som", zh: "声音设置"), "sound"),
        (t!("Параметры сети", "Network settings", ja: "ネットワーク設定", pt: "Configurações de rede", zh: "网络设置"), "network"),
        (t!("Параметры Bluetooth", "Bluetooth settings", ja: "Bluetooth 設定", pt: "Configurações de Bluetooth", zh: "蓝牙设置"), "bluetooth"),
        (t!("Персонализация", "Personalization", ja: "個人用設定", pt: "Personalização", zh: "个性化"), "personalization"),
        (t!("Параметры панели задач", "Taskbar settings", ja: "タスク バーの設定", pt: "Configurações da barra de tarefas", zh: "任务栏设置"), "taskbar"),
        (t!("Параметры рабочего стола", "Desktop settings", ja: "デスクトップ設定", pt: "Configurações da área de trabalho", zh: "桌面设置"), "desktop"),
    ] {
        v.push(Entry { name: name.to_string(), target: format!("micpe-settings:{page}"), args: None, kind: Kind::App });
    }
    v.sort_by_key(|a| a.name.to_lowercase());
    v.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name) && a.target.eq_ignore_ascii_case(&b.target));
    v
}

/// Files by name under the usual user folders (bounded: depth 3, 3000 entries).
fn load_files() -> Vec<Entry> {
    fn walk(dir: &Path, depth: u8, out: &mut Vec<Entry>) {
        if out.len() >= 3000 {
            return;
        }
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth < 3 {
                    walk(&p, depth + 1, out);
                }
            } else if p.is_file() && !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                out.push(Entry { name: p.file_name().unwrap_or_default().to_string_lossy().into_owned(), target: p.to_string_lossy().into_owned(), args: None, kind: Kind::File });
                if out.len() >= 3000 {
                    return;
                }
            }
        }
    }
    let mut v = Vec::new();
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        for sub in ["Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos"] {
            walk(&home.join(sub), 0, &mut v);
        }
    }
    if let Some(pubdir) = std::env::var_os("PUBLIC").map(PathBuf::from) {
        walk(&pubdir.join("Desktop"), 0, &mut v);
    }
    v
}

/// (display name, app id) of everything in the shell's Apps folder (what the Windows Start menu lists).
pub fn apps_folder() -> Vec<(String, String)> {
    use windows::Win32::{
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree},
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

/// How well a name matches the query (both lower-case): 0 the name starts with it, 1 a word does, 2 the word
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

fn usage_file() -> PathBuf {
    winrust_common::data_dir().join("panels-usage.txt")
}

fn uses(name: &str) -> u32 {
    USAGE
        .lock()
        .unwrap()
        .get_or_insert_with(|| std::fs::read_to_string(usage_file()).unwrap_or_default().lines().filter_map(|l| l.rsplit_once('\t')).filter_map(|(k, n)| Some((k.to_string(), n.parse().ok()?))).collect())
        .get(name)
        .copied()
        .unwrap_or(0)
}

fn bump_name(name: &str) {
    let name = name.to_lowercase();
    uses(&name); // loads the file first
    let mut g = USAGE.lock().unwrap();
    let m = g.as_mut().unwrap();
    *m.entry(name).or_insert(0) += 1;
    let _ = std::fs::write(usage_file(), m.iter().map(|(k, n)| format!("{k}\t{n}\n")).collect::<String>());
}

/// The rows for `query`: matching apps first (best score, most launched), then matching files.
/// An empty query lists the apps A-Z.
pub fn search(query: &str) -> Vec<Entry> {
    let index = INDEX.lock().unwrap();
    let q = query.to_lowercase();
    if q.is_empty() {
        return index.iter().filter(|e| e.kind == Kind::App).take(60).cloned().collect();
    }
    let fq = flip_layout(&q);
    let rank = |e: &Entry| -> Option<(u8, std::cmp::Reverse<u32>, String)> {
        let name = e.name.to_lowercase();
        // typed in the wrong layout: those matches come after the direct ones
        let s = score(&name, &q).map(|s| s).or_else(|| score(&name, &fq).map(|s| s + 4))?;
        Some((s, std::cmp::Reverse(uses(&name)), name))
    };
    let mut apps: Vec<Entry> = index.iter().filter(|e| e.kind == Kind::App).filter(|e| rank(e).is_some()).cloned().collect();
    apps.sort_by_key(|e| rank(e));
    let mut files: Vec<Entry> = index.iter().filter(|e| e.kind == Kind::File).filter(|e| rank(e).is_some()).cloned().collect();
    files.sort_by_key(|e| rank(e));
    apps.extend(files);
    apps.truncate(60);
    apps
}

/// Starts the entry. Settings pages go to the sibling settings exe; namespace addresses and
/// folders go to the core (MICPE-Shell.exe takes the path as its argument); Store apps are
/// activated by app id; programs go through the common launcher; everything else ShellExecute.
pub fn launch(e: &Entry) -> bool {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    bump_name(&e.name);
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX) }; // ASFW_ANY
    if let Some(page) = e.target.strip_prefix("micpe-settings:") {
        let exe = winrust_common::sibling("MICPE-Settings.exe");
        if exe.is_file() && std::process::Command::new(&exe).args(["--page", page]).creation_flags(NO_WINDOW).spawn().is_ok() {
            return true;
        }
        winrust_common::settings::open(&format!("ms-settings:{page}"));
        return true;
    }
    if e.target.starts_with("::{") || Path::new(&e.target).is_dir() {
        let core = winrust_common::sibling("MICPE-Shell.exe");
        if core.is_file() && std::process::Command::new(&core).arg(&e.target).creation_flags(NO_WINDOW).spawn().is_ok() {
            return true;
        }
        return shell_execute(&e.target);
    }
    if let Some(id) = e.target.strip_prefix(r"shell:AppsFolder\") {
        if activate_app(id) {
            return true;
        }
        return shell_execute(&e.target);
    }
    if let Some(args) = &e.args {
        return std::process::Command::new(&e.target).args(args.split_whitespace()).creation_flags(NO_WINDOW).spawn().is_ok();
    }
    if winrust_common::launch::is_program(&e.target) {
        return winrust_common::launch::program(&e.target);
    }
    shell_execute(&e.target)
}

fn shell_execute(target: &str) -> bool {
    unsafe {
        let (verb, path) = (crate::draw::wide("open"), crate::draw::wide(target));
        windows_sys::Win32::UI::Shell::ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), path.as_ptr(), std::ptr::null(), std::ptr::null(), windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL) as isize > 32
    }
}

/// Starts a Store app by its app id. false = it did not start (the caller falls back to ShellExecute).
fn activate_app(aumid: &str) -> bool {
    use windows::Win32::{
        System::Com::{CLSCTX_ALL, CoCreateInstance},
        UI::Shell::{ACTIVATEOPTIONS, ApplicationActivationManager, IApplicationActivationManager},
    };
    use windows::core::PCWSTR;
    unsafe {
        CoCreateInstance::<_, IApplicationActivationManager>(&ApplicationActivationManager, None, CLSCTX_ALL)
            .and_then(|m| m.ActivateApplication(PCWSTR(crate::draw::wide(aumid).as_ptr()), PCWSTR::null(), ACTIVATEOPTIONS(0)))
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_ranks_prefix_word_initials_substring() {
        assert_eq!(score("visual studio code", "vis"), Some(0));
        assert_eq!(score("visual studio code", "stu"), Some(1));
        assert_eq!(score("visual studio code", "vsc"), Some(2));
        assert_eq!(score("visual studio code", "ode"), Some(3));
        assert_eq!(score("visual studio code", "xyz"), None);
        assert_eq!(score("visual studio code", ""), None);
    }

    #[test]
    fn flip_layout_swaps_en_ru() {
        assert_eq!(flip_layout("сркщьу"), "chrome");
        assert_eq!(flip_layout("chrome"), "сркщьу");
    }
}
