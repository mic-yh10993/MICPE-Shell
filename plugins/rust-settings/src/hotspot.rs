//! Mobile hotspot state. The WinRT tethering API is not used (no UWP/WinRT in this shell), and
//! Win32 has no supported hotspot switch, so the hotspot rows report unavailable instead of
//! pretending: `on` stays None and the settings page hides the switch.
use std::sync::Mutex;

#[derive(Default, Clone)]
pub struct State {
    pub on: Option<bool>, // None: hotspot control is unavailable without the WinRT tethering API
    pub ssid: String,
    pub pass: String,
    pub note: String, // why the last change failed
}

static STATE: Mutex<State> = Mutex::new(State { on: None, ssid: String::new(), pass: String::new(), note: String::new() });

pub fn state() -> State {
    STATE.lock().map(|s| s.clone()).unwrap_or_default()
}

fn unavailable() -> String {
    t!("Точка доступа недоступна без WinRT", "Hotspot control is unavailable without WinRT", ja: "WinRT なしではホットスポットを操作できません", pt: "O controle do hotspot não está disponível sem WinRT", zh: "无 WinRT 时无法控制移动热点").into()
}

/// Reads the state again in a thread, then calls `done`.
pub fn refresh(done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        if let Ok(mut s) = STATE.lock() {
            s.on = None;
        }
        done();
    });
}

pub fn set(_on: bool, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        if let Ok(mut s) = STATE.lock() {
            s.on = None;
            s.note = unavailable();
        }
        done();
    });
}

/// Network name: 1 to 32 bytes.
pub fn valid_ssid(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 32
}

/// WPA2 passphrase: 8 to 63 printable ASCII characters.
pub fn valid_pass(s: &str) -> bool {
    (8..=63).contains(&s.len()) && s.bytes().all(|b| (0x20..0x7F).contains(&b))
}

pub fn configure(_ssid: Option<String>, _pass: Option<String>, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        if let Ok(mut s) = STATE.lock() {
            s.note = unavailable();
        }
        done();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits() {
        assert!(valid_ssid("Мой ПК") && !valid_ssid("  ") && !valid_ssid(&"x".repeat(33)));
        assert!(valid_pass("12345678") && !valid_pass("1234567") && !valid_pass(&"x".repeat(64)) && !valid_pass("пароль12"));
    }
}
