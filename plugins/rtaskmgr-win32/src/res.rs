//! Иконки, описание и издатель исполняемых файлов. Всё читается в фоновом потоке и кэшируется.
use winrust_common::wide;
use std::{
    collections::HashMap,
    ptr::{null, null_mut},
    sync::{mpsc, Arc, Mutex},
};
use winapi::um::winver::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};

#[derive(Clone, Default)]
pub struct Res {
    pub icon: isize, // HICON (0 — нет)
    pub desc: String,
    pub company: String,
}

pub struct ResCache {
    map: Arc<Mutex<HashMap<String, Option<Res>>>>, // None — запрошено, ещё не готово
    tx: mpsc::Sender<String>,
    /// Поднимается, когда в кэше появились новые данные — интерфейсу пора перерисоваться.
    /// Стандартный значок приложения (для процессов без своего значка).
    pub generic_icon: isize,
}

unsafe fn version_string(buf: &[u8], lang: &str, key: &str) -> Option<String> {
    let q = wide(&format!(r"\StringFileInfo\{lang}\{key}"));
    let (mut p, mut len) = (null_mut(), 0u32);
    let ok = unsafe { VerQueryValueW(buf.as_ptr() as *const _, q.as_ptr(), &mut p, &mut len) };
    if ok == 0 || p.is_null() || len == 0 {
        return None;
    }
    let s = unsafe { std::slice::from_raw_parts(p as *const u16, len as usize) };
    let s = String::from_utf16_lossy(s).trim_end_matches('\0').trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Identity icon name for system processes with no icon group of
/// their own (503 field: every such row was the generic placeholder).
fn process_icon_name(base: &str) -> &'static str {
    match base {
        "svchost.exe" | "services.exe" | "sppsvc.exe" | "spoolss.exe" => "settings",
        "winlogon.exe" | "wininit.exe" | "lsass.exe" | "csrss.exe" | "smss.exe" => "about",
        "fontdrvhost.exe" => "text",
        "ctfmon.exe" => "language",
        "sihost.exe" | "taskhostw.exe" | "runtimebroker.exe" => "explorer",
        "dwm.exe" => "display",
        "audiodg.exe" => "sound",
        "searchindexer.exe" | "searchhost.exe" => "explorer",
        "conhost.exe" | "cmd.exe" => "cmd",
        "regedit.exe" => "regedit",
        "taskmgr.exe" => "taskmgr",
        _ => "",
    }
}

fn load(path: &str) -> Res {
    let mut r = Res::default();
    let w = wide(path);
    unsafe {
        // MICPE-Shell v0.7.8: process icons read the executable's own
        // icon resource directly (app_icon: PrivateExtractIcons by
        // size, no shell icon-service chain — in the PE that chain
        // handed back blank/generic artwork, which read as "all
        // process icons are placeholders"). The result is pixel-
        // checked here on the worker thread: a blank HICON counts as
        // no icon, and the row falls back to the built-in Fluent
        // generic. This runs once per exe path (ResCache key), so a
        // process-list refresh never re-extracts. A missing file
        // keeps icon == 0.
        if std::path::Path::new(path).exists() {
            let lower = path.to_lowercase();
            // v0.7.15: size ladder. A single 20px request left
            // processes whose icon group has no usable 20px entry
            // (our own MICPE-TaskMgr.exe included, field
            // source=none) on the generic placeholder; 24/16/32
            // are the sizes icon groups actually carry, and the
            // row draw scales to 20.
            let mut found = 0;
            for px in [20, 24, 16, 32] {
                let ic = if lower.ends_with(".exe") || lower.ends_with(".dll") || lower.ends_with(".cpl") || lower.ends_with(".scr") || lower.ends_with(".ocx") {
                    winrust_common::shell_icon::app_icon(path, px)
                } else {
                    winrust_common::shell_icon::file(path, px)
                };
                if ic != 0 && winrust_common::shell_icon::usable(ic, px) {
                    found = ic;
                    break;
                }
            }
            if found == 0 {
                // v0.7.21 (503 field): most system processes carry no
                // icon group of their own (svchost, lsass, csrss,
                // winlogon, ...); the official task manager gives
                // them identity icons by name. Map by exe basename to
                // a known direct-read icon instead of the generic
                // placeholder for every row.
                let base = lower.rsplit('\\').next().unwrap_or("");
                let name = process_icon_name(base);
                if !name.is_empty() {
                    let ic = winrust_common::shell_icon::known(name, 20);
                    if ic != 0 && winrust_common::shell_icon::usable(ic, 20) {
                        found = ic;
                    }
                }
            }
            r.icon = found;
        }
        let mut h = 0u32;
        let size = GetFileVersionInfoSizeW(w.as_ptr(), &mut h);
        if size > 0 {
            let mut buf = vec![0u8; size as usize];
            if GetFileVersionInfoW(w.as_ptr(), 0, size, buf.as_mut_ptr() as *mut _) != 0 {
                // языки ресурса: пары (язык, кодовая страница); берём первый, затем английский как запасной
                let (mut p, mut len) = (null_mut(), 0u32);
                let q = wide(r"\VarFileInfo\Translation");
                let mut langs: Vec<String> = vec![];
                if VerQueryValueW(buf.as_ptr() as *const _, q.as_ptr(), &mut p, &mut len) != 0 && len >= 4 {
                    let pairs = std::slice::from_raw_parts(p as *const u16, (len / 2) as usize);
                    for c in pairs.as_chunks::<2>().0 {
                        langs.push(format!("{:04x}{:04x}", c[0], c[1]));
                    }
                }
                langs.push("040904b0".into());
                langs.push("040904e4".into());
                for l in &langs {
                    if r.desc.is_empty() {
                        r.desc = version_string(&buf, l, "FileDescription").unwrap_or_default();
                    }
                    if r.company.is_empty() {
                        r.company = version_string(&buf, l, "CompanyName").unwrap_or_default();
                    }
                }
            }
        }
    }
    let _ = null::<u8>();
    // «битые» строки (управляющие символы, U+FFFD) не показываем — берём имя файла
    let bad = |s: &str| s.chars().any(|c| c.is_control() || c == '\u{FFFD}');
    if bad(&r.desc) {
        r.desc.clear();
    }
    if bad(&r.company) {
        r.company.clear();
    }
    r
}

impl ResCache {
    pub fn new() -> Self {
        let map: Arc<Mutex<HashMap<String, Option<Res>>>> = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = mpsc::channel::<String>();
        let m = map.clone();
        std::thread::spawn(move || {
            for path in rx {
                let r = load(&path);
                if let Ok(mut g) = m.lock() {
                    g.insert(path.to_lowercase(), Some(r)); // ключ в том же регистре, в котором его ищет get()
                }
            }
        });
        // MICPE-Shell v0.7.8: the generic application icon is the
        // direct-read known icon when it really draws pixels, else
        // the built-in Fluent app mask — never a blank or the
        // system's generic placeholder artwork.
        let generic_icon = unsafe {
            let ic = winrust_common::shell_icon::known("app", 20);
            if ic != 0 && winrust_common::shell_icon::usable(ic, 20) {
                ic
            } else {
                // Theme dim, not a fixed mid-grey: 0x5A on the
                // dark background read as a near-blank placeholder
                // (v0.7.13). Built once at startup like the rest
                // of ResCache, so it follows the starting theme.
                winrust_common::fluent::icon(winrust_common::fluent_index::ICON_APP, true, 20, winrust_common::style::pal().dim)
            }
        };
        Self { map, tx, generic_icon }
    }

    /// Готовые данные или None (и запрос в очередь, если ещё не запрашивали).
    pub fn get(&self, path: &str) -> Option<Res> {
        let key = path.to_lowercase();
        let Ok(mut g) = self.map.lock() else { return None };
        match g.get(&key) {
            Some(v) => v.clone(),
            None => {
                g.insert(key, None);
                let _ = self.tx.send(path.to_string());
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_description_and_icon_of_a_system_file() {
        let r = load(r"C:\Windows\System32\notepad.exe");
        assert!(!r.desc.is_empty(), "описание файла должно читаться");
        assert!(r.company.to_lowercase().contains("microsoft"));
        assert_ne!(r.icon, 0, "иконка должна извлекаться");
    }

    #[test]
    fn system_processes_have_identity_icon_names() {
        for base in ["svchost.exe", "lsass.exe", "winlogon.exe", "ctfmon.exe", "fontdrvhost.exe"] {
            assert!(!process_icon_name(base).is_empty(), "{base}");
        }
        assert_eq!(process_icon_name("notepad.exe"), "");
    }

    #[test]
    fn missing_file_gives_empty_resources() {
        let r = load(r"C:\no\such\file.exe");
        assert!(r.desc.is_empty() && r.icon == 0);
    }
}
