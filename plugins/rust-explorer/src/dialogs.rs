//! Self-drawn Win11-style dialogs that replace the native shell dialogs PE cannot provide:
//! Properties, Open with, and Format. Eject lives here too (device IOCTL / ImDisk detach).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use winrust_common::t;
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::{CreateFileW, GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
    System::IO::DeviceIoControl,
    System::LibraryLoader::GetModuleHandleW,
    Graphics::Gdi::{CreateFontW, GetSysColorBrush, HFONT},
    System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    UI::Shell::ShellExecuteW,
    UI::WindowsAndMessaging::*,
};

fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

const WM_NAV: u32 = WM_APP + 3; // explorer's nav message; wp 5 = reload (see main.rs)
const WM_SIZE_TEXT: u32 = WM_APP + 30;

static PROP_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
static OW_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
static OW_CANDS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static FMT_LETTER: Mutex<char> = Mutex::new('C');
static FMT_PARENT: Mutex<isize> = Mutex::new(0);

fn font() -> HFONT {
    unsafe { CreateFontW(-16, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0, w("Segoe UI Variable Text").as_ptr()) }
}

fn child(parent: HWND, class: &str, text: &str, style: u32, x: i32, y: i32, cw: i32, ch: i32, id: i32) -> HWND {
    unsafe {
        let h = CreateWindowExW(0, w(class).as_ptr(), w(text).as_ptr(), WS_CHILD | WS_VISIBLE | style, x, y, cw, ch, parent, id as HMENU, GetModuleHandleW(std::ptr::null()), std::ptr::null());
        SendMessageW(h, WM_SETFONT, font() as usize, 1);
        h
    }
}

fn dialog(parent: HWND, class: &str, title: &str, cw: i32, ch: i32, proc: WNDPROC) -> HWND {
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        RegisterClassW(&WNDCLASSW { lpfnWndProc: proc, hInstance: inst, lpszClassName: w(class).as_ptr(), hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW), hbrBackground: GetSysColorBrush(5), ..std::mem::zeroed() });
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let win = CreateWindowExW(WS_EX_DLGMODALFRAME, w(class).as_ptr(), w(title).as_ptr(), WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE, (sw - cw) / 2, (sh - ch) / 2, cw, ch, parent, std::ptr::null_mut(), inst, std::ptr::null());
        winrust_common::style::panel_chrome(win as isize, cw, ch, 16);
        SetForegroundWindow(win);
        win
    }
}

fn fmt_time(st: Option<std::time::SystemTime>) -> String {
    let Some(st) = st else { return "—".into() };
    let Ok(d) = st.duration_since(std::time::UNIX_EPOCH) else { return "—".into() };
    let ft = d.as_secs() * 10_000_000 + d.subsec_nanos() as u64 / 100 + 116_444_736_000_000_000;
    unsafe {
        let (mut utc, mut sys): (SYSTEMTIME, SYSTEMTIME) = (std::mem::zeroed(), std::mem::zeroed());
        let f = FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 };
        if FileTimeToSystemTime(&f, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut sys) == 0 { return "—".into(); }
        format!("{:04}-{:02}-{:02} {:02}:{:02}", sys.wYear, sys.wMonth, sys.wDay, sys.wHour, sys.wMinute)
    }
}

fn size_text(n: u64) -> String {
    if n < 1024 { format!("{n} B") } else if n < 1 << 20 { format!("{:.1} KB", n as f64 / 1024.0) } else if n < 1 << 30 { format!("{:.1} MB", n as f64 / (1 << 20) as f64) } else { format!("{:.2} GB", n as f64 / (1u64 << 30) as f64) }
}

// ---------- Properties ----------

pub fn properties(parent: HWND, path: &Path) {
    *PROP_PATH.lock().unwrap() = Some(path.to_path_buf());
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned());
    let win = dialog(parent, "MicpeProps", &format!("{} — {}", name, t!("Свойства", "Properties", ja: "プロパティ", pt: "Propriedades", zh: "属性")), 460, 470, Some(prop_proc));
    let md = std::fs::metadata(path).ok();
    let is_dir = md.as_ref().is_some_and(|m| m.is_dir());
    let kind = if is_dir { t!("Папка", "Folder", ja: "フォルダー", pt: "Pasta", zh: "文件夹").to_string() } else { path.extension().map(|e| format!(".{} {}", e.to_string_lossy(), t!("файл", "file", ja: "ファイル", pt: "arquivo", zh: "文件"))).unwrap_or_else(|| t!("Файл", "File", ja: "ファイル", pt: "Arquivo", zh: "文件").into()) };
    let loc = path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let rows: [(&str, String, i32); 6] = [
        (t!("Имя:", "Name:", ja: "名前:", pt: "Nome:", zh: "名称:"), name, 0),
        (t!("Тип:", "Type:", ja: "種類:", pt: "Tipo:", zh: "类型:"), kind, 0),
        (t!("Расположение:", "Location:", ja: "場所:", pt: "Local:", zh: "位置:"), loc, 0),
        (t!("Размер:", "Size:", ja: "サイズ:", pt: "Tamanho:", zh: "大小:"), t!("вычисление…", "computing…", ja: "計算中…", pt: "calculando…", zh: "计算中…").into(), 1009),
        (t!("Создан:", "Created:", ja: "作成日時:", pt: "Criado:", zh: "创建时间:"), fmt_time(md.as_ref().and_then(|m| m.created().ok())), 0),
        (t!("Изменён:", "Modified:", ja: "更新日時:", pt: "Modificado:", zh: "修改时间:"), fmt_time(md.as_ref().and_then(|m| m.modified().ok())), 0),
    ];
    for (i, (label, value, id)) in rows.iter().enumerate() {
        let y = 24 + i as i32 * 34;
        child(win, "STATIC", label, 0, 24, y, 110, 22, 0);
        child(win, "STATIC", value, 0, 140, y, 296, 22, *id);
    }
    let attrs = unsafe { GetFileAttributesW(w(&path.to_string_lossy()).as_ptr()) };
    let ro = child(win, "BUTTON", t!("Только чтение", "Read-only", ja: "読み取り専用", pt: "Somente leitura", zh: "只读"), 0x3 /* BS_AUTOCHECKBOX */ | WS_TABSTOP, 24, 238, 200, 24, 1001);
    let hid = child(win, "BUTTON", t!("Скрытый", "Hidden", ja: "隠しファイル", pt: "Oculto", zh: "隐藏"), 0x3 | WS_TABSTOP, 24, 268, 200, 24, 1002);
    unsafe {
        if attrs & FILE_ATTRIBUTE_READONLY != 0 { SendMessageW(ro, BM_SETCHECK, 1, 0); }
        if attrs & FILE_ATTRIBUTE_HIDDEN != 0 { SendMessageW(hid, BM_SETCHECK, 1, 0); }
    }
    child(win, "BUTTON", t!("ОК", "OK", ja: "OK", pt: "OK", zh: "确定"), WS_TABSTOP, 244, 404, 88, 30, 1);
    child(win, "BUTTON", t!("Отмена", "Cancel", ja: "キャンセル", pt: "Cancelar", zh: "取消"), WS_TABSTOP, 340, 404, 88, 30, 2);
    // folder size in the background, posted back as text
    let (p, hw) = (path.to_path_buf(), win as isize);
    std::thread::spawn(move || {
        let text = if p.is_file() {
            size_text(std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0))
        } else {
            let (mut total, mut count, mut stack) = (0u64, 0u64, vec![p.clone()]);
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    count += 1;
                    if count > 200_000 { break; }
                    match e.metadata() {
                        Ok(m) if m.is_dir() => stack.push(e.path()),
                        Ok(m) => total += m.len(),
                        _ => {}
                    }
                }
                if count > 200_000 { break; }
            }
            format!("{} ({} {})", size_text(total), count, t!("элементов", "items", ja: "項目", pt: "itens", zh: "项"))
        };
        unsafe { PostMessageW(hw as HWND, WM_SIZE_TEXT, Box::into_raw(Box::new(text)) as usize, 0); }
    });
}

unsafe extern "system" fn prop_proc(h: HWND, m: u32, wp: usize, lp: isize) -> isize {
    unsafe {
        match m {
            WM_SIZE_TEXT => {
                let text = *Box::from_raw(wp as *mut String);
                SetDlgItemTextW(h, 1009, w(&text).as_ptr());
                0
            }
            WM_COMMAND if wp & 0xFFFF == 1 => {
                if let Some(p) = PROP_PATH.lock().unwrap().clone() {
                    let mut attrs = GetFileAttributesW(w(&p.to_string_lossy()).as_ptr());
                    if attrs != u32::MAX {
                        let ro = SendMessageW(GetDlgItem(h, 1001), BM_GETCHECK, 0, 0) == 1;
                        let hid = SendMessageW(GetDlgItem(h, 1002), BM_GETCHECK, 0, 0) == 1;
                        attrs = if ro { attrs | FILE_ATTRIBUTE_READONLY } else { attrs & !FILE_ATTRIBUTE_READONLY };
                        attrs = if hid { attrs | FILE_ATTRIBUTE_HIDDEN } else { attrs & !FILE_ATTRIBUTE_HIDDEN };
                        SetFileAttributesW(w(&p.to_string_lossy()).as_ptr(), attrs);
                    }
                }
                DestroyWindow(h);
                0
            }
            WM_COMMAND if wp & 0xFFFF == 2 => { DestroyWindow(h); 0 }
            WM_CLOSE => { DestroyWindow(h); 0 }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

// ---------- Open with / associations ----------

fn assoc_file() -> PathBuf { winrust_common::config_dir().join("associations.txt") }

fn association(ext: &str) -> Option<PathBuf> {
    let text = std::fs::read_to_string(assoc_file()).ok()?;
    text.lines().filter_map(|l| l.split_once('=')).find(|(e, _)| e.eq_ignore_ascii_case(ext)).map(|(_, p)| PathBuf::from(p.trim())).filter(|p| p.is_file())
}

fn save_association(ext: &str, exe: &Path) {
    let mut lines: Vec<String> = std::fs::read_to_string(assoc_file()).map(|s| s.lines().filter(|l| !l.to_lowercase().starts_with(&format!("{}=", ext.to_lowercase()))).map(str::to_string).collect()).unwrap_or_default();
    lines.push(format!("{ext}={}", exe.to_string_lossy()));
    let _ = std::fs::write(assoc_file(), lines.join("\n"));
}

fn launch(exe: &Path, path: &Path) -> bool {
    std::process::Command::new(exe).arg(path).spawn().is_ok()
}

/// Opens a file: our saved association first, then the shell association; when nothing claims it,
/// our own Open-with dialog (the native chooser needs Explorer). True = handled.
pub fn open_file(parent: HWND, path: &Path) -> bool {
    if let Some(ext) = path.extension().map(|e| e.to_string_lossy().to_lowercase()) {
        if let Some(exe) = association(&ext) {
            if launch(&exe, path) { return true; }
        }
        // pictures open in our Photos-style viewer by default (when the component is present)
        if ["jpg", "jpeg", "jfif", "png", "bmp", "gif", "tif", "tiff", "webp", "heic", "avif"].contains(&ext.as_str()) {
            if winrust_common::host::hosted() {
                let p = path.to_string_lossy().into_owned();
                if winrust_common::host::open(winrust_common::host::Comp::PhotoView, &[&p]) { return true; }
            } else {
                let viewer = winrust_common::sibling("MICPE-PhotoView.exe");
                if viewer.is_file() && launch(&viewer, path) { return true; }
            }
        }
    }
    let dir = path.parent().map(|d| w(&d.to_string_lossy()));
    let r = unsafe { ShellExecuteW(parent, std::ptr::null(), w(&path.to_string_lossy()).as_ptr(), std::ptr::null(), dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()), SW_SHOWNORMAL) } as isize;
    if r > 32 { return true; }
    open_with(parent, path);
    true
}

fn candidates() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = vec![];
    let sys = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("System32");
    for d in [winrust_common::exe_dir(), sys] {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) && !v.contains(&p) { v.push(p); }
        }
    }
    v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default());
    v.truncate(160);
    v
}

pub fn open_with(parent: HWND, path: &Path) {
    *OW_PATH.lock().unwrap() = Some(path.to_path_buf());
    let cands = candidates();
    let win = dialog(parent, "MicpeOpenWith", t!("Открыть с помощью", "Open with", ja: "プログラムから開く", pt: "Abrir com", zh: "打开方式"), 460, 500, Some(ow_proc));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    child(win, "STATIC", &format!("{}: {name}", t!("Файл", "File", ja: "ファイル", pt: "Arquivo", zh: "文件")), 0, 24, 20, 412, 22, 0);
    let list = child(win, "LISTBOX", "", 0x1 /* LBS_NOTIFY */ | WS_BORDER | WS_VSCROLL | WS_TABSTOP, 24, 52, 412, 300, 1101);
    for c in &cands {
        unsafe { SendMessageW(list, LB_ADDSTRING, 0, w(&c.file_name().unwrap_or_default().to_string_lossy()).as_ptr() as isize); }
    }
    unsafe { SendMessageW(list, LB_SETCURSEL, 0, 0); }
    child(win, "BUTTON", t!("Всегда использовать это приложение", "Always use this app", ja: "常にこのアプリを使う", pt: "Usar sempre este aplicativo", zh: "始终使用此应用打开"), 0x3 | WS_TABSTOP, 24, 366, 320, 24, 1102);
    child(win, "BUTTON", t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "打开"), WS_TABSTOP, 244, 436, 88, 30, 1);
    child(win, "BUTTON", t!("Отмена", "Cancel", ja: "キャンセル", pt: "Cancelar", zh: "取消"), WS_TABSTOP, 340, 436, 88, 30, 2);
    *OW_CANDS.lock().unwrap() = cands;
}

fn ow_open(h: HWND) {
    let sel = unsafe { SendMessageW(GetDlgItem(h, 1101), LB_GETCURSEL, 0, 0) };
    let (Some(path), Some(exe)) = (OW_PATH.lock().unwrap().clone(), OW_CANDS.lock().unwrap().get(sel.max(0) as usize).cloned()) else { return };
    if unsafe { SendMessageW(GetDlgItem(h, 1102), BM_GETCHECK, 0, 0) } == 1 {
        if let Some(ext) = path.extension() { save_association(&ext.to_string_lossy().to_lowercase(), &exe); }
    }
    launch(&exe, &path);
    unsafe { DestroyWindow(h); }
}

unsafe extern "system" fn ow_proc(h: HWND, m: u32, wp: usize, lp: isize) -> isize {
    unsafe {
        match m {
            WM_COMMAND if wp & 0xFFFF == 1101 && (wp >> 16) == 2 => { ow_open(h); 0 } // LBN_DBLCLK
            WM_COMMAND if wp & 0xFFFF == 1 => { ow_open(h); 0 }
            WM_COMMAND if wp & 0xFFFF == 2 => { DestroyWindow(h); 0 }
            WM_CLOSE => { DestroyWindow(h); 0 }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

// ---------- Eject / Format ----------

/// Ejects a drive: ImDisk detach first (our mounted ISOs), then the storage eject IOCTL (CD/removable).
pub fn eject(letter: char) -> bool {
    if crate::archive::detach_imdisk(letter) { return true; }
    unsafe {
        let dev = CreateFileW(w(&format!(r"\\.\{letter}:")).as_ptr(), 0x8000_0000 /* GENERIC_READ */, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if dev.is_null() || dev == INVALID_HANDLE_VALUE { return false; }
        let mut ret = 0u32;
        let ok = DeviceIoControl(dev, 0x002D_4808 /* IOCTL_STORAGE_EJECT_MEDIA */, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut ret, std::ptr::null_mut()) != 0;
        CloseHandle(dev);
        ok
    }
}

pub fn format_drive(parent: HWND, letter: char) {
    *FMT_LETTER.lock().unwrap() = letter;
    *FMT_PARENT.lock().unwrap() = parent as isize;
    let sys_letter = std::env::var("SystemDrive").ok().and_then(|s| s.chars().next()).unwrap_or('X').to_ascii_uppercase();
    let is_sys = letter.to_ascii_uppercase() == sys_letter;
    let win = dialog(parent, "MicpeFormat", &format!("{} {letter}:", t!("Форматировать", "Format", ja: "フォーマット", pt: "Formatar", zh: "格式化")), 460, 430, Some(fmt_proc));
    child(win, "STATIC", &format!("{} {letter}:", t!("Диск", "Drive", ja: "ドライブ", pt: "Unidade", zh: "驱动器")), 0, 24, 24, 412, 22, 0);
    if is_sys {
        child(win, "STATIC", t!("Системный диск PE форматировать нельзя.", "The PE system drive cannot be formatted.", ja: "PE のシステム ドライブはフォーマットできません。", pt: "A unidade do sistema PE não pode ser formatada.", zh: "PE 系统盘不能格式化。"), 0, 24, 60, 412, 44, 0);
        child(win, "BUTTON", t!("Закрыть", "Close", ja: "閉じる", pt: "Fechar", zh: "关闭"), WS_TABSTOP, 340, 366, 88, 30, 2);
        return;
    }
    child(win, "STATIC", t!("Файловая система:", "File system:", ja: "ファイル システム:", pt: "Sistema de arquivos:", zh: "文件系统:"), 0, 24, 64, 140, 22, 0);
    let combo = child(win, "COMBOBOX", "", 0x3 /* CBS_DROPDOWNLIST */ | WS_TABSTOP, 170, 60, 160, 120, 1201);
    for fs in ["NTFS", "FAT32", "exFAT"] { unsafe { SendMessageW(combo, CB_ADDSTRING, 0, w(fs).as_ptr() as isize); } }
    unsafe { SendMessageW(combo, CB_SETCURSEL, 0, 0); }
    child(win, "STATIC", t!("Метка тома:", "Volume label:", ja: "ボリューム ラベル:", pt: "Rótulo do volume:", zh: "卷标:"), 0, 24, 104, 140, 22, 0);
    child(win, "EDIT", "", 0x80 /* ES_AUTOHSCROLL */ | WS_BORDER | WS_TABSTOP, 170, 100, 220, 26, 1202);
    let quick = child(win, "BUTTON", t!("Быстрое форматирование", "Quick format", ja: "クイック フォーマット", pt: "Formatação rápida", zh: "快速格式化"), 0x3 | WS_TABSTOP, 24, 142, 260, 24, 1203);
    unsafe { SendMessageW(quick, BM_SETCHECK, 1, 0); }
    child(win, "BUTTON", t!("Я понимаю: все данные на диске будут удалены", "I understand: all data on this drive will be erased", ja: "このドライブの全データが消去されることを理解しました", pt: "Entendo: todos os dados serão apagados", zh: "我确认：此盘全部数据将被删除"), 0x3 | WS_TABSTOP, 24, 176, 412, 24, 1204);
    child(win, "BUTTON", t!("Форматировать", "Format", ja: "フォーマット", pt: "Formatar", zh: "格式化"), WS_TABSTOP, 244, 366, 88, 30, 1);
    child(win, "BUTTON", t!("Отмена", "Cancel", ja: "キャンセル", pt: "Cancelar", zh: "取消"), WS_TABSTOP, 340, 366, 88, 30, 2);
}

unsafe extern "system" fn fmt_proc(h: HWND, m: u32, wp: usize, lp: isize) -> isize {
    unsafe {
        match m {
            WM_COMMAND if wp & 0xFFFF == 1 => {
                if SendMessageW(GetDlgItem(h, 1204), BM_GETCHECK, 0, 0) != 1 {
                    MessageBoxW(h, w(t!("Сначала подтвердите удаление данных.", "Confirm the data erase first.", ja: "先にデータ消去を確認してください。", pt: "Confirme a exclusão dos dados primeiro.", zh: "请先勾选确认删除数据。")).as_ptr(), w("MICPE-Shell").as_ptr(), MB_ICONWARNING);
                    return 0;
                }
                let letter = *FMT_LETTER.lock().unwrap();
                let parent = *FMT_PARENT.lock().unwrap();
                let fs = ["NTFS", "FAT32", "exFAT"][SendMessageW(GetDlgItem(h, 1201), CB_GETCURSEL, 0, 0).clamp(0, 2) as usize];
                let mut buf = [0u16; 64];
                let n = GetDlgItemTextW(h, 1202, buf.as_mut_ptr(), 64);
                let label = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
                let quick = SendMessageW(GetDlgItem(h, 1203), BM_GETCHECK, 0, 0) == 1;
                DestroyWindow(h);
                std::thread::spawn(move || {
                    let mut args = vec![format!("{letter}:"), format!("/FS:{fs}"), "/Y".to_string()];
                    if quick { args.push("/Q".into()); }
                    if !label.trim().is_empty() { args.push(format!("/V:{}", label.trim())); }
                    let ok = std::process::Command::new("format.com").args(&args).status().is_ok_and(|s| s.success());
                    let text = if ok { t!("Форматирование завершено.", "Format complete.", ja: "フォーマットが完了しました。", pt: "Formatação concluída.", zh: "格式化完成。") } else { t!("Форматирование не удалось.", "Format failed.", ja: "フォーマットに失敗しました。", pt: "A formatação falhou.", zh: "格式化失败。") };
                    MessageBoxW(parent as HWND, w(text).as_ptr(), w("MICPE-Shell").as_ptr(), if ok { MB_ICONINFORMATION } else { MB_ICONWARNING });
                    PostMessageW(parent as HWND, WM_NAV, 5, 0); // reload
                });
                0
            }
            WM_COMMAND if wp & 0xFFFF == 2 => { DestroyWindow(h); 0 }
            WM_CLOSE => { DestroyWindow(h); 0 }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}
