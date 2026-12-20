//! Автозагрузка самой программы: ключ Run текущего пользователя.
//!
//! MICPE-Shell v0.7.8: the Startup page is removed (user directive —
//! a PE/RAMOS session keeps nothing across restarts, so listing and
//! toggling other programs' autostart entries was meaningless here).
//! The page's enumeration (Run keys, Startup folders, scheduled
//! tasks, auto-start services), its enable/disable writes through
//! StartupApproved and the boot-log impact reader are removed with
//! it. What stays is this program's own "start with Windows" switch,
//! which the Settings page and the overflow menu still offer.
use winrust_common::wide as w;
use std::ptr::null_mut;
use winapi::shared::minwindef::HKEY;
use winapi::um::{
    winnt::{KEY_READ, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ},
    winreg::*,
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn open(r: HKEY, path: &str, access: u32) -> Option<HKEY> {
    let mut k: HKEY = null_mut();
    (unsafe { RegOpenKeyExW(r, w(path).as_ptr(), 0, access, &mut k) } == 0).then_some(k)
}

fn from_utf16_bytes(b: &[u8]) -> String {
    let u: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&u).trim_end_matches('\0').to_string()
}

/// Строковые значения ключа: (имя, данные).
fn string_values(r: HKEY, path: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let Some(k) = open(r, path, KEY_READ) else { return out };
    for i in 0.. {
        let mut name = vec![0u16; 16384];
        let mut nlen = name.len() as u32;
        let mut data = vec![0u8; 32768];
        let mut dlen = data.len() as u32;
        let mut ty = 0u32;
        let rc = unsafe { RegEnumValueW(k, i, name.as_mut_ptr(), &mut nlen, null_mut(), &mut ty, data.as_mut_ptr(), &mut dlen) };
        if rc != 0 {
            break; // ERROR_NO_MORE_ITEMS или ошибка — дальше читать нечего
        }
        if ty == REG_SZ || ty == REG_EXPAND_SZ {
            out.push((String::from_utf16_lossy(&name[..nlen as usize]), from_utf16_bytes(&data[..dlen as usize])));
        }
    }
    unsafe { RegCloseKey(k) };
    out
}

const SELF_NAME: &str = "RTaskMgr";

pub fn self_autostart() -> bool {
    string_values(HKEY_CURRENT_USER, RUN).iter().any(|(n, _)| n == SELF_NAME)
}

/// Добавляет/убирает саму программу в автозагрузке текущего пользователя (запуск сразу в трей).
pub fn set_self_autostart(on: bool, exe: &str) -> bool {
    let Some(k) = open(HKEY_CURRENT_USER, RUN, KEY_SET_VALUE) else { return false };
    let rc = if on {
        let v: Vec<u16> = format!("\"{exe}\" --tray").encode_utf16().chain(Some(0)).collect();
        unsafe { RegSetValueExW(k, w(SELF_NAME).as_ptr(), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32) }
    } else {
        unsafe { RegDeleteValueW(k, w(SELF_NAME).as_ptr()) }
    };
    unsafe { RegCloseKey(k) };
    rc == 0 || !on // удалить отсутствующее значение — тоже успех
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_bytes_decode() {
        assert_eq!(from_utf16_bytes(&[0x41, 0, 0x42, 0, 0, 0]), "AB");
    }
}
