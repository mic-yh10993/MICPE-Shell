// SPDX-License-Identifier: GPL-3.0-or-later
//! The quick-settings backends that have a state of their own: Wi-Fi and Bluetooth radios
//! (the Win32 WLAN APIs and BluetoothAPIs.dll, both loaded at runtime; no WinRT) and
//! accessibility (sticky keys, filter keys, and whether Narrator / Magnifier run).
//! Adapted from plugins/topbar/src/quick.rs (MIT OR Apache-2.0); night-light, hotspot and
//! media-session parts are not carried over (the panel has no tiles for them).
//! Radio calls wait, so they run in a thread; the panel reads the cached answer when it repaints.
//! A missing radio or service reads as None: the tile is drawn disabled, never an error.
#![allow(unsafe_op_in_unsafe_fn)]
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI8, Ordering::Relaxed};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        NetworkManagement::WiFi::*,
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
        UI::{Accessibility::*, WindowsAndMessaging::*},
    },
    core::GUID,
};
use winrust_common::dynapi::wlan::{WlanCloseHandle, WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle, WlanQueryInterface, WlanSetInterface};

// -1: no such radio, 0 off, 1 on, -2 not read yet
static BT: AtomicI8 = AtomicI8::new(-2);
static WIFI: AtomicI8 = AtomicI8::new(-2);
static SSID: Mutex<Option<String>> = Mutex::new(None); // the connected network, when there is one
static BUSY: AtomicBool = AtomicBool::new(false);

// ---- Bluetooth through BluetoothAPIs.dll, loaded at runtime (absent in most PE images) ----

#[repr(C)]
struct FindRadioParams {
    dw_size: u32,
}

type BtFindFirstRadio = unsafe extern "system" fn(*const FindRadioParams, *mut HANDLE) -> HANDLE;
type BtFindNextRadio = unsafe extern "system" fn(HANDLE, *mut HANDLE) -> i32;
type BtFindRadioClose = unsafe extern "system" fn(HANDLE) -> i32;
type BtIsConnectable = unsafe extern "system" fn(HANDLE) -> i32;
type BtEnable = unsafe extern "system" fn(HANDLE, i32) -> i32;

struct BtFns {
    find_first_radio: BtFindFirstRadio,
    find_next_radio: BtFindNextRadio,
    find_radio_close: BtFindRadioClose,
    is_connectable: BtIsConnectable,
    enable_incoming: BtEnable,
    enable_discovery: BtEnable,
}

fn bt_fns() -> Option<&'static BtFns> {
    static FNS: std::sync::OnceLock<Option<BtFns>> = std::sync::OnceLock::new();
    FNS.get_or_init(|| unsafe {
        let name: Vec<u16> = "BluetoothAPIs.dll\0".encode_utf16().collect();
        let m = LoadLibraryW(name.as_ptr());
        if m.is_null() {
            return None;
        }
        macro_rules! sym {
            ($n:literal) => {{
                let p = GetProcAddress(m, $n.as_ptr())?;
                std::mem::transmute_copy(&p)
            }};
        }
        Some(BtFns {
            find_first_radio: sym!(b"BluetoothFindFirstRadio\0"),
            find_next_radio: sym!(b"BluetoothFindNextRadio\0"),
            find_radio_close: sym!(b"BluetoothFindRadioClose\0"),
            is_connectable: sym!(b"BluetoothIsConnectable\0"),
            enable_incoming: sym!(b"BluetoothEnableIncomingConnections\0"),
            enable_discovery: sym!(b"BluetoothEnableDiscovery\0"),
        })
    })
    .as_ref()
}

fn bt_radios(f: &BtFns) -> Vec<HANDLE> {
    let mut out = vec![];
    unsafe {
        let params = FindRadioParams { dw_size: size_of::<FindRadioParams>() as u32 };
        let mut radio: HANDLE = null_mut();
        let find = (f.find_first_radio)(&params, &mut radio);
        if find.is_null() {
            return out;
        }
        loop {
            out.push(radio);
            if (f.find_next_radio)(find, &mut radio) == 0 {
                break;
            }
        }
        (f.find_radio_close)(find);
    }
    out
}

fn bt_close(rs: &[HANDLE]) {
    for &r in rs {
        unsafe { CloseHandle(r) };
    }
}

/// Bluetooth on = a radio is connectable (Win32 has no radio power API); None without a radio or the DLL.
fn bt_state() -> Option<bool> {
    let f = bt_fns()?;
    let rs = bt_radios(f);
    let on = (!rs.is_empty()).then(|| rs.iter().any(|&r| unsafe { (f.is_connectable)(r) != 0 }));
    bt_close(&rs);
    on
}

fn bt_set(on: bool) {
    let Some(f) = bt_fns() else { return };
    let rs = bt_radios(f);
    for &r in &rs {
        unsafe {
            (f.enable_incoming)(r, on as i32);
            (f.enable_discovery)(r, on as i32);
        }
    }
    bt_close(&rs);
}

// ---- Wi-Fi radio through the WLAN API (wlanapi.dll, loaded at runtime by dynapi) ----

fn wifi_guids() -> Option<(HANDLE, Vec<GUID>)> {
    let (mut h, mut ver) = (null_mut(), 0u32);
    if unsafe { WlanOpenHandle(WLAN_API_VERSION_2_0, null(), &mut ver, &mut h) } != 0 {
        return None;
    }
    let mut list: *mut WLAN_INTERFACE_INFO_LIST = null_mut();
    if unsafe { WlanEnumInterfaces(h, null(), &mut list) } != 0 || list.is_null() {
        unsafe { WlanCloseHandle(h, null()) };
        return None;
    }
    let guids = unsafe { std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), (*list).dwNumberOfItems as usize).iter().map(|i| i.InterfaceGuid).collect::<Vec<_>>() };
    unsafe { WlanFreeMemory(list as _) };
    if guids.is_empty() {
        unsafe { WlanCloseHandle(h, null()) };
        return None;
    }
    Some((h, guids))
}

/// Wi-Fi software radio on; None without an adapter or the WLAN service.
fn wifi_state() -> Option<bool> {
    let (h, guids) = wifi_guids()?;
    let (mut on, mut any) = (false, false);
    for guid in &guids {
        let (mut n, mut p, mut ty) = (0u32, null_mut(), 0);
        if unsafe { WlanQueryInterface(h, guid, wlan_intf_opcode_radio_state, null(), &mut n, &mut p, &mut ty) } != 0 || p.is_null() {
            continue;
        }
        let st = unsafe { &*(p as *const WLAN_RADIO_STATE) };
        on |= st.PhyRadioState[..(st.dwNumberOfPhys as usize).min(64)].iter().any(|x| x.dot11SoftwareRadioState == dot11_radio_state_on);
        any = true;
        unsafe { WlanFreeMemory(p) };
    }
    unsafe { WlanCloseHandle(h, null()) };
    any.then_some(on)
}

/// The SSID of the connected network, when an adapter is connected.
fn wifi_ssid_now() -> Option<String> {
    let (h, guids) = wifi_guids()?;
    let mut ssid = None;
    for guid in &guids {
        let (mut n, mut p, mut ty) = (0u32, null_mut(), 0);
        if unsafe { WlanQueryInterface(h, guid, wlan_intf_opcode_current_connection, null(), &mut n, &mut p, &mut ty) } != 0 || p.is_null() {
            continue;
        }
        let attr = unsafe { &*(p as *const WLAN_CONNECTION_ATTRIBUTES) };
        if attr.isState == wlan_interface_state_connected {
            let s = &attr.wlanAssociationAttributes.dot11Ssid;
            ssid = Some(String::from_utf8_lossy(&s.ucSSID[..(s.uSSIDLength as usize).min(32)]).into_owned());
        }
        unsafe { WlanFreeMemory(p) };
        if ssid.is_some() {
            break;
        }
    }
    unsafe { WlanCloseHandle(h, null()) };
    ssid
}

fn wifi_set(on: bool) {
    let Some((h, guids)) = wifi_guids() else { return };
    let state = WLAN_PHY_RADIO_STATE { dwPhyIndex: 0, dot11SoftwareRadioState: if on { dot11_radio_state_on } else { dot11_radio_state_off }, dot11HardwareRadioState: dot11_radio_state_on };
    for guid in &guids {
        unsafe { WlanSetInterface(h, guid, wlan_intf_opcode_radio_state, size_of::<WLAN_PHY_RADIO_STATE>() as u32, &state as *const _ as *const _, null()) };
    }
    unsafe { WlanCloseHandle(h, null()) };
}

/// Reads the radios again (one thread at a time).
pub fn refresh() {
    if BUSY.swap(true, Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        BT.store(bt_state().map_or(-1, |on| on as i8), Relaxed);
        WIFI.store(wifi_state().map_or(-1, |on| on as i8), Relaxed);
        *SSID.lock().unwrap() = wifi_ssid_now();
        BUSY.store(false, Relaxed);
    });
}

pub fn bluetooth() -> Option<bool> {
    match BT.load(Relaxed) {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// The Wi-Fi software radio state; None without an adapter or the WLAN service.
pub fn wifi_on() -> Option<bool> {
    match WIFI.load(Relaxed) {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

pub fn wifi_ssid() -> Option<String> {
    SSID.lock().unwrap().clone()
}

/// Switches Bluetooth on or off; the tile follows the click at once, refresh() corrects it.
pub fn set_bluetooth(on: bool) {
    BT.store(on as i8, Relaxed);
    std::thread::spawn(move || {
        bt_set(on);
        BUSY.store(false, Relaxed);
        refresh();
    });
}

/// Switches the Wi-Fi software radio through the WLAN API.
pub fn set_wifi(on: bool) {
    WIFI.store(on as i8, Relaxed);
    std::thread::spawn(move || {
        wifi_set(on);
        BUSY.store(false, Relaxed);
        refresh();
    });
}

// ---- accessibility ----

const SKF_ON: u32 = 1; // STICKYKEYS / FILTERKEYS: the feature is on

pub fn sticky_keys() -> bool {
    let mut k = STICKYKEYS { cbSize: size_of::<STICKYKEYS>() as u32, dwFlags: 0 };
    unsafe { SystemParametersInfoW(SPI_GETSTICKYKEYS, k.cbSize, &mut k as *mut _ as _, 0) != 0 && k.dwFlags & SKF_ON != 0 }
}

pub fn filter_keys() -> bool {
    let mut k = FILTERKEYS { cbSize: size_of::<FILTERKEYS>() as u32, dwFlags: 0, iWaitMSec: 0, iDelayMSec: 0, iRepeatMSec: 0, iBounceMSec: 0 };
    unsafe { SystemParametersInfoW(SPI_GETFILTERKEYS, k.cbSize, &mut k as *mut _ as _, 0) != 0 && k.dwFlags & SKF_ON != 0 }
}

/// Switches sticky keys (`filter` false) or filter keys; the setting is kept for the user.
pub fn set_keys(filter: bool, on: bool) {
    unsafe {
        if filter {
            let mut k = FILTERKEYS { cbSize: size_of::<FILTERKEYS>() as u32, dwFlags: 0, iWaitMSec: 0, iDelayMSec: 0, iRepeatMSec: 0, iBounceMSec: 0 };
            SystemParametersInfoW(SPI_GETFILTERKEYS, k.cbSize, &mut k as *mut _ as _, 0);
            k.dwFlags = if on { k.dwFlags | SKF_ON } else { k.dwFlags & !SKF_ON };
            SystemParametersInfoW(SPI_SETFILTERKEYS, k.cbSize, &mut k as *mut _ as _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE);
        } else {
            let mut k = STICKYKEYS { cbSize: size_of::<STICKYKEYS>() as u32, dwFlags: 0 };
            SystemParametersInfoW(SPI_GETSTICKYKEYS, k.cbSize, &mut k as *mut _ as _, 0);
            k.dwFlags = if on { k.dwFlags | SKF_ON } else { k.dwFlags & !SKF_ON };
            SystemParametersInfoW(SPI_SETSTICKYKEYS, k.cbSize, &mut k as *mut _ as _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE);
        }
    }
}

/// Whether a program of that exe name is running (Narrator.exe, Magnify.exe).
pub fn running(exe: &str) -> bool {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Diagnostics::ToolHelp::*};
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok && !found {
            let n = &e.szExeFile[..e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len())];
            found = String::from_utf16_lossy(n).eq_ignore_ascii_case(exe);
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
        found
    }
}

/// Anything of the accessibility group is on (lights the tile).
pub fn accessibility_on() -> bool {
    sticky_keys() || filter_keys() || running("Narrator.exe") || running("Magnify.exe")
}

/// True when the exe exists in System32 (Narrator / Magnifier menu items are disabled without it).
pub fn sys32_has(exe: &str) -> bool {
    let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    root.join("System32").join(exe).is_file()
}
