// SPDX-License-Identifier: GPL-3.0-or-later
//! The shell core's configuration file, MICPEShellthemes.mic next to the exe: read-modify-write
//! of its JSON, touching only the keys MICPE-Settings owns. Unknown sections and keys (the
//! JS_JMACRO Chinese aliases included) are preserved: a section or key is found by its
//! canonical name or by its JS_JMACRO alias ("::桌面" for JS_DESKTOP, "::桌面壁纸显示样式"
//! for wallpaperstyle) and written back under whichever name the file already uses; new
//! sections/keys are created under the canonical name. Key order is kept (serde_json
//! preserve_order). After a successful write the core is told to reload through the
//! registered window message "MICPE_ShellReloadConfig", broadcast to all top-level windows
//! (the core's Progman window receives it; the receiver is implemented core-side).

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;

pub fn path() -> PathBuf {
    winrust_common::exe_dir().join("MICPEShellthemes.mic")
}

/// The smallest useful jcfg, written only when the file is missing entirely (the core then
/// uses its built-in defaults for everything else). Values mirror the core's defaults.
fn minimal() -> Value {
    serde_json::json!({
        "JS_DESKTOP": { "bkcolor": [0, 0, 0], "wallpaperstyle": 0, "wallpaper": "##{JVAR_MODULEPATH}\\wallpaper.bmp", "viewmode": 1, "iconsize": 0 },
        "JS_TASKBAR": { "theme": "dark", "bkcolor": [0, 0, 0], "bkcolor2": [0, 122, 204], "textcolor": "0xffffff", "height": 40, "smallicon": false },
        "JS_STARTMENU": { "text": "" }
    })
}

fn load() -> Result<Value, String> {
    let p = path();
    match std::fs::read_to_string(&p) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{} 解析失败：{e}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(minimal()),
        Err(e) => Err(format!("无法读取 {}：{e}", p.display())),
    }
}

/// internal name -> "::alias" from JS_JMACRO.JKEYNAME rows ([internal, alias, description]).
fn alias_map(root: &Value) -> HashMap<String, String> {
    let mut m = HashMap::new();
    if let Some(rows) = root.get("JS_JMACRO").and_then(|j| j.get("JKEYNAME")).and_then(Value::as_array) {
        for row in rows {
            if let Some(cells) = row.as_array() {
                if let (Some(internal), Some(alias)) = (cells.first().and_then(Value::as_str), cells.get(1).and_then(Value::as_str)) {
                    if !alias.is_empty() {
                        m.insert(internal.to_string(), alias.to_string());
                    }
                }
            }
        }
    }
    m
}

/// The key a section/value is stored under in this file: canonical, its alias, or canonical when new.
fn stored_key(obj: &Map<String, Value>, canonical: &str, aliases: &HashMap<String, String>) -> String {
    if obj.contains_key(canonical) {
        return canonical.to_string();
    }
    if let Some(alias) = aliases.get(canonical) {
        if obj.contains_key(alias) {
            return alias.clone();
        }
    }
    canonical.to_string()
}

fn section<'a>(root: &'a Value, name: &str, aliases: &HashMap<String, String>) -> Option<&'a Map<String, Value>> {
    let obj = root.as_object()?;
    obj.get(&stored_key(obj, name, aliases)).and_then(Value::as_object)
}

fn section_mut<'a>(root: &'a mut Value, name: &str, aliases: &HashMap<String, String>) -> &'a mut Map<String, Value> {
    if !root.is_object() {
        *root = Value::Object(Map::new());
    }
    let obj = root.as_object_mut().unwrap();
    let key = stored_key(obj, name, aliases);
    obj.entry(key).or_insert_with(|| Value::Object(Map::new())).as_object_mut().expect("section is an object")
}

pub fn get_value<'a>(root: &'a Value, section_name: &str, key: &str, aliases: &HashMap<String, String>) -> Option<&'a Value> {
    let sec = section(root, section_name, aliases)?;
    sec.get(&stored_key(sec, key, aliases))
}

pub fn set_value(root: &mut Value, section_name: &str, key: &str, value: Value, aliases: &HashMap<String, String>) {
    let sec = section_mut(root, section_name, aliases);
    let k = stored_key(sec, key, aliases);
    sec.insert(k, value);
}

/// A loaded jcfg with its alias map, for reads (the settings rows) and writes (update()).
pub struct Jcfg {
    root: Value,
    aliases: HashMap<String, String>,
}

impl Jcfg {
    pub fn get(&self, section: &str, key: &str) -> Option<&Value> {
        get_value(&self.root, section, key, &self.aliases)
    }
    pub fn set(&mut self, section: &str, key: &str, value: Value) {
        set_value(&mut self.root, section, key, value, &self.aliases);
    }
    pub fn get_i64(&self, section: &str, key: &str) -> Option<i64> {
        self.get(section, key).and_then(Value::as_i64)
    }
    pub fn get_bool(&self, section: &str, key: &str) -> Option<bool> {
        self.get(section, key).and_then(Value::as_bool)
    }
    pub fn get_str(&self, section: &str, key: &str) -> Option<&str> {
        self.get(section, key).and_then(Value::as_str)
    }
    /// A colour as COLORREF (0x00BBGGRR): [r,g,b] arrays and "0xRRGGBB" strings both parse
    /// (the core's JValueToColor accepts the same two forms).
    pub fn get_color(&self, section: &str, key: &str) -> Option<u32> {
        match self.get(section, key)? {
            Value::Array(a) if a.len() >= 3 => {
                let (r, g, b) = (a[0].as_i64()?, a[1].as_i64()?, a[2].as_i64()?);
                Some(((r & 255) | (g & 255) << 8 | (b & 255) << 16) as u32)
            }
            Value::String(s) => u32::from_str_radix(s.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).ok().map(|v| ((v >> 16) & 255) | (v & 0xFF00) | ((v & 255) << 16)),
            Value::Number(n) => n.as_i64().map(|v| v as u32),
            _ => None,
        }
    }
    pub fn set_i64(&mut self, section: &str, key: &str, v: i64) {
        self.set(section, key, Value::from(v));
    }
    pub fn set_bool(&mut self, section: &str, key: &str, v: bool) {
        self.set(section, key, Value::from(v));
    }
    pub fn set_str(&mut self, section: &str, key: &str, v: &str) {
        self.set(section, key, Value::from(v));
    }
    pub fn set_color(&mut self, section: &str, key: &str, colorref: u32) {
        let (r, g, b) = ((colorref & 255) as i64, ((colorref >> 8) & 255) as i64, ((colorref >> 16) & 255) as i64);
        self.set(section, key, serde_json::json!([r, g, b]));
    }
}

thread_local! {
    static READ_CACHE: std::cell::RefCell<Option<(std::time::Instant, std::rc::Rc<Jcfg>)>> = const { std::cell::RefCell::new(None) };
}

/// Drops the read cache (our own update, or a reload broadcast).
pub fn invalidate_cache() {
    READ_CACHE.with_borrow_mut(|c| *c = None);
}

/// The current jcfg for display purposes; a missing or unreadable
/// file reads as the minimal one. Cached for 500 ms: paint asks
/// several theme/taskbar/desktop rows per frame, and each ask used
/// to re-read and re-parse MICPEShellthemes.mic from disk.
pub fn read() -> std::rc::Rc<Jcfg> {
    if let Some(j) = READ_CACHE.with_borrow(|c| c.as_ref().filter(|(at, _)| at.elapsed() < std::time::Duration::from_millis(500)).map(|(_, j)| j.clone())) {
        return j;
    }
    let root = load().unwrap_or_else(|_| minimal());
    let aliases = alias_map(&root);
    let j = std::rc::Rc::new(Jcfg { root, aliases });
    READ_CACHE.with_borrow_mut(|c| *c = Some((std::time::Instant::now(), j.clone())));
    j
}

/// Applies `f` to the jcfg, writes it back atomically, and tells the core to reload.
/// A file that exists but does not parse is left untouched and reported.
pub fn update(f: impl FnOnce(&mut Jcfg)) -> Result<(), String> {
    let root = load()?;
    let aliases = alias_map(&root);
    let mut j = Jcfg { root, aliases };
    f(&mut j);
    let text = serde_json::to_string_pretty(&j.root).map_err(|e| format!("生成配置失败：{e}"))? + "\n";
    let p = path();
    let tmp = p.with_extension("jcfg.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("无法写入 {}：{e}", tmp.display()))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("无法保存 {}：{e}", p.display()))?;
    invalidate_cache();
    broadcast_reload();
    Ok(())
}

/// The registered MICPE_ShellReloadConfig message id (registered
/// once; receivers compare against this).
pub fn reload_msg() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW;
    static M: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    match M.load(std::sync::atomic::Ordering::Relaxed) {
        0 => {
            let name: Vec<u16> = "MICPE_ShellReloadConfig\0".encode_utf16().collect();
            let m = unsafe { RegisterWindowMessageW(name.as_ptr()) };
            M.store(m, std::sync::atomic::Ordering::Relaxed);
            m
        }
        m => m,
    }
}

/// Tells the core to re-read MICPEShellthemes.mic: the registered message MICPE_ShellReloadConfig,
/// broadcast so the core's Progman window (and any other listener) receives it.
pub fn broadcast_reload() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, PostMessageW};
    let msg = reload_msg();
    if msg != 0 {
        unsafe { PostMessageW(HWND_BROADCAST, msg, 0, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "JS_JMACRO": { "JKEYNAME": [ ["JS_DESKTOP", "::桌面", "段名"], ["wallpaperstyle", "::桌面壁纸显示样式", "属性名"], ["JS_TASKBAR", "::任务栏", "段名"] ] },
      "::桌面": { "::桌面壁纸显示样式": 0, "custom_key": [1, 2] },
      "JS_TASKBAR": { "theme": "dark", "height": 40, "unknown": { "keep": true } }
    }"#;

    #[test]
    fn set_lands_under_alias_names_and_keeps_unknown_keys() {
        let mut root: Value = serde_json::from_str(SAMPLE).unwrap();
        let aliases = alias_map(&root);
        set_value(&mut root, "JS_DESKTOP", "wallpaperstyle", Value::from(2), &aliases);
        set_value(&mut root, "JS_TASKBAR", "height", Value::from(48), &aliases);
        set_value(&mut root, "JS_TASKBAR", "bkcolor", serde_json::json!([1, 2, 3]), &aliases);
        // written under the names the file already uses
        assert_eq!(root["::桌面"]["::桌面壁纸显示样式"], Value::from(2));
        assert!(root.get("JS_DESKTOP").is_none(), "no duplicate canonical section");
        // unknown keys survive untouched
        assert_eq!(root["::桌面"]["custom_key"], serde_json::json!([1, 2]));
        assert_eq!(root["JS_TASKBAR"]["unknown"]["keep"], Value::from(true));
        assert_eq!(root["JS_TASKBAR"]["height"], Value::from(48));
        assert_eq!(root["JS_TASKBAR"]["bkcolor"], serde_json::json!([1, 2, 3]));
        // and read back through the canonical names
        assert_eq!(get_value(&root, "JS_DESKTOP", "wallpaperstyle", &aliases), Some(&Value::from(2)));
    }

    #[test]
    fn missing_section_and_key_are_created_canonically() {
        let mut root = minimal();
        let aliases = alias_map(&root);
        set_value(&mut root, "JS_DESKTOP", "iconsize", Value::from(64), &aliases);
        assert_eq!(root["JS_DESKTOP"]["iconsize"], Value::from(64));
        assert_eq!(root["JS_TASKBAR"]["theme"], Value::from("dark"));
    }

    #[test]
    fn read_cache_holds_until_invalidated() {
        invalidate_cache();
        let a = read();
        let b = read();
        assert!(std::rc::Rc::ptr_eq(&a, &b), "second read inside the TTL is the cached parse");
        invalidate_cache();
        let c = read();
        assert!(!std::rc::Rc::ptr_eq(&a, &c), "invalidate forces a re-read");
        invalidate_cache();
    }

    #[test]
    fn colors_parse_both_forms() {
        let root: Value = serde_json::from_str(r#"{ "JS_TASKBAR": { "bkcolor": [0, 122, 204], "textcolor": "0xffffff" } }"#).unwrap();
        let j = Jcfg { aliases: alias_map(&root), root };
        assert_eq!(j.get_color("JS_TASKBAR", "bkcolor"), Some(0x00CC_7A00)); // COLORREF 0x00BBGGRR
        assert_eq!(j.get_color("JS_TASKBAR", "textcolor"), Some(0x00FF_FFFF));
        assert_eq!(j.get_color("JS_TASKBAR", "nope"), None);
    }
}
