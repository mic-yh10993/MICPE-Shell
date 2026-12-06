//! Bluetooth and airplane mode through the classic Win32 Bluetooth APIs (BluetoothAPIs.dll, loaded
//! at runtime): radio presence, paired/nearby devices, pairing and removal. No WinRT/UWP calls.
//! Win32 has no radio power switch, so the Bluetooth switch controls connectable + discoverable
//! (the radio stays powered); airplane mode also turns the Wi-Fi radio off through wlanapi.
//! A slim PE usually has no Bluetooth stack at all: the page then reports "no adapter".
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering::Relaxed},
};
use windows_sys::Win32::{
    Foundation::HANDLE,
    System::LibraryLoader::{GetProcAddress, LoadLibraryW},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Dev {
    pub id: String,
    pub name: String,
    pub connected: bool,
}

#[derive(Default, Clone)]
pub struct State {
    pub bt: Option<bool>,  // a Bluetooth radio: connectable/discoverable; None without one
    pub air: Option<bool>, // Wi-Fi radio off and Bluetooth not connectable
    pub paired: Vec<Dev>,
    pub nearby: Vec<Dev>,
    pub scanning: bool,
    pub note: String, // the outcome of the last pairing / removal
}

static STATE: Mutex<State> = Mutex::new(State { bt: None, air: None, paired: vec![], nearby: vec![], scanning: false, note: String::new() });
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn state() -> State {
    STATE.lock().map(|s| s.clone()).unwrap_or_default()
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.lock().ok().map(|mut s| f(&mut s))
}

// ---- BluetoothAPIs.dll, loaded at runtime (absent in most PE images) ----

#[repr(C)]
struct FindRadioParams {
    dw_size: u32,
}

#[repr(C)]
struct RadioInfo {
    dw_size: u32,
    address: u64,
    name: [u16; 248],
    class_of_device: u32,
    lmp_subversion: u16,
    manufacturer: u16,
}

#[repr(C)]
struct DeviceSearchParams {
    dw_size: u32,
    return_authenticated: i32,
    return_remembered: i32,
    return_unknown: i32,
    return_connected: i32,
    issue_inquiry: i32,
    timeout_multiplier: u8,
    radio: HANDLE,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[repr(C)]
struct DeviceInfo {
    dw_size: u32,
    address: u64,
    class_of_device: u32,
    connected: i32,
    remembered: i32,
    authenticated: i32,
    last_seen: SystemTime,
    last_used: SystemTime,
    name: [u16; 248],
}

impl DeviceInfo {
    fn blank() -> Self {
        let zero = SystemTime { year: 0, month: 0, day_of_week: 0, day: 0, hour: 0, minute: 0, second: 0, milliseconds: 0 };
        DeviceInfo {
            dw_size: std::mem::size_of::<DeviceInfo>() as u32,
            address: 0,
            class_of_device: 0,
            connected: 0,
            remembered: 0,
            authenticated: 0,
            last_seen: zero,
            last_used: zero,
            name: [0; 248],
        }
    }
}

type FindFirstRadio = unsafe extern "system" fn(*const FindRadioParams, *mut HANDLE) -> HANDLE;
type FindNextRadio = unsafe extern "system" fn(HANDLE, *mut HANDLE) -> i32;
type FindRadioClose = unsafe extern "system" fn(HANDLE) -> i32;
type GetRadioInfo = unsafe extern "system" fn(HANDLE, *mut RadioInfo) -> u32;
type IsConnectable = unsafe extern "system" fn(HANDLE) -> i32;
type EnableIncoming = unsafe extern "system" fn(HANDLE, i32) -> i32;
type EnableDiscovery = unsafe extern "system" fn(HANDLE, i32) -> i32;
type FindFirstDevice = unsafe extern "system" fn(*const DeviceSearchParams, *mut DeviceInfo) -> HANDLE;
type FindNextDevice = unsafe extern "system" fn(HANDLE, *mut DeviceInfo) -> i32;
type FindDeviceClose = unsafe extern "system" fn(HANDLE) -> i32;
type RemoveDevice = unsafe extern "system" fn(*const u64) -> u32;
type AuthenticateEx = unsafe extern "system" fn(HANDLE, HANDLE, *mut DeviceInfo, *const u16, u32) -> u32;

struct Fns {
    find_first_radio: FindFirstRadio,
    find_next_radio: FindNextRadio,
    find_radio_close: FindRadioClose,
    get_radio_info: GetRadioInfo,
    is_connectable: IsConnectable,
    enable_incoming: EnableIncoming,
    enable_discovery: EnableDiscovery,
    find_first_device: FindFirstDevice,
    find_next_device: FindNextDevice,
    find_device_close: FindDeviceClose,
    remove_device: RemoveDevice,
    authenticate_ex: AuthenticateEx,
}

fn fns() -> Option<&'static Fns> {
    static FNS: std::sync::OnceLock<Option<Fns>> = std::sync::OnceLock::new();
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
        Some(Fns {
            find_first_radio: sym!(b"BluetoothFindFirstRadio\0"),
            find_next_radio: sym!(b"BluetoothFindNextRadio\0"),
            find_radio_close: sym!(b"BluetoothFindRadioClose\0"),
            get_radio_info: sym!(b"BluetoothGetRadioInfo\0"),
            is_connectable: sym!(b"BluetoothIsConnectable\0"),
            enable_incoming: sym!(b"BluetoothEnableIncomingConnections\0"),
            enable_discovery: sym!(b"BluetoothEnableDiscovery\0"),
            find_first_device: sym!(b"BluetoothFindFirstDevice\0"),
            find_next_device: sym!(b"BluetoothFindNextDevice\0"),
            find_device_close: sym!(b"BluetoothFindDeviceClose\0"),
            remove_device: sym!(b"BluetoothRemoveDevice\0"),
            authenticate_ex: sym!(b"BluetoothAuthenticateDeviceEx\0"),
        })
    })
    .as_ref()
}

fn radios(f: &Fns) -> Vec<HANDLE> {
    let mut out = vec![];
    unsafe {
        let params = FindRadioParams { dw_size: std::mem::size_of::<FindRadioParams>() as u32 };
        let mut radio: HANDLE = std::ptr::null_mut();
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

fn close_radios(rs: &[HANDLE]) {
    for &r in rs {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(r) };
    }
}

fn bt_on(f: &Fns, rs: &[HANDLE]) -> Option<bool> {
    (!rs.is_empty()).then(|| rs.iter().any(|&r| unsafe { (f.is_connectable)(r) != 0 }))
}

fn device_name(info: &DeviceInfo) -> String {
    let end = info.name.iter().position(|&c| c == 0).unwrap_or(info.name.len());
    String::from_utf16_lossy(&info.name[..end]).trim().to_string()
}

fn list(f: &Fns, paired: bool) -> Vec<Dev> {
    let mut out = vec![];
    unsafe {
        let params = DeviceSearchParams {
            dw_size: std::mem::size_of::<DeviceSearchParams>() as u32,
            return_authenticated: paired as i32,
            return_remembered: paired as i32,
            return_unknown: (!paired) as i32,
            return_connected: 1,
            issue_inquiry: (!paired) as i32,
            timeout_multiplier: 8,
            radio: std::ptr::null_mut(),
        };
        let mut info = DeviceInfo::blank();
        let find = (f.find_first_device)(&params, &mut info);
        if find.is_null() {
            return out;
        }
        loop {
            let name = device_name(&info);
            if !name.is_empty() && (!paired || info.authenticated != 0 || info.remembered != 0) {
                out.push(Dev { id: format!("{:012x}", info.address), name, connected: info.connected != 0 });
            }
            info.name = [0; 248];
            if (f.find_next_device)(find, &mut info) == 0 {
                break;
            }
        }
        (f.find_device_close)(find);
    }
    out.sort_by(|a, b| b.connected.cmp(&a.connected).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

/// Radio and device lists, read again in a thread (one at a time); `done` runs afterwards (to repaint).
pub fn refresh(done: impl FnOnce() + Send + 'static) {
    if BUSY.swap(true, Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        let (bt, air, paired) = match fns() {
            Some(f) => {
                let rs = radios(f);
                let bt = bt_on(f, &rs);
                let wifi_off = crate::wifi::radio().is_none_or(|(soft, _)| !soft);
                let air = bt.map(|on| wifi_off && !on);
                let paired = if bt == Some(true) { list(f, true) } else { vec![] };
                close_radios(&rs);
                (bt, air, paired)
            }
            None => (None, None, vec![]),
        };
        with(|s| (s.bt, s.air, s.paired) = (bt, air, paired));
        BUSY.store(false, Relaxed);
        done();
    });
}

/// Bluetooth switch: connectable + discoverable on every radio (Win32 has no radio power API).
pub fn set_bluetooth(on: bool, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        if let Some(f) = fns() {
            let rs = radios(f);
            for &r in &rs {
                unsafe {
                    (f.enable_incoming)(r, on as i32);
                    (f.enable_discovery)(r, on as i32);
                }
            }
            close_radios(&rs);
        }
        BUSY.store(false, Relaxed);
        refresh(done);
    });
}

/// Airplane mode: Wi-Fi radio off and Bluetooth not connectable; back from it: both on.
pub fn set_airplane(on: bool, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        crate::wifi::set_radio(!on);
        if let Some(f) = fns() {
            let rs = radios(f);
            for &r in &rs {
                unsafe {
                    (f.enable_incoming)(r, (!on) as i32);
                    (f.enable_discovery)(r, (!on) as i32);
                }
            }
            close_radios(&rs);
        }
        BUSY.store(false, Relaxed);
        refresh(done);
    });
}

/// Looks for devices in range (the inquiry takes about ten seconds).
pub fn scan(done: impl FnOnce() + Send + 'static) {
    if with(|s| std::mem::replace(&mut s.scanning, true)) != Some(false) {
        return;
    }
    std::thread::spawn(move || {
        let found = fns().map(|f| list(f, false)).unwrap_or_default();
        with(|s| (s.nearby, s.scanning) = (found, false));
        done();
    });
}

fn parse_id(id: &str) -> Option<u64> {
    u64::from_str_radix(id.trim(), 16).ok()
}

/// Pairs a device from `nearby` through the Win32 pairing API (just-works / system confirmation).
pub fn pair(id: String, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let msg = match (fns(), parse_id(&id)) {
            (Some(f), Some(addr)) => {
                let mut info = DeviceInfo::blank();
                info.address = addr;
                // MITMProtectionNotRequired = 0: just-works pairing, no PIN entry here.
                let code = unsafe { (f.authenticate_ex)(std::ptr::null_mut(), std::ptr::null_mut(), &mut info, std::ptr::null(), 0) };
                if code == 0 {
                    t!("Устройство подключено", "Device paired", ja: "デバイスをペアリングしました", pt: "Dispositivo pareado", zh: "设备已配对").into()
                } else {
                    tf!("Не удалось сопрячь (код {})", "Could not pair (code {})", ja: "ペアリングできませんでした (コード {})", pt: "Não foi possível parear (código {})", zh: "无法配对（代码 {}）", code)
                }
            }
            _ => t!("Bluetooth недоступен", "Bluetooth is not available", ja: "Bluetooth は利用できません", pt: "Bluetooth não está disponível", zh: "蓝牙不可用").into(),
        };
        with(|s| s.note = msg);
        BUSY.store(false, Relaxed);
        refresh(|| {});
        done();
    });
}

/// Removes a paired device.
pub fn unpair(id: String, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let msg = match (fns(), parse_id(&id)) {
            (Some(f), Some(addr)) => {
                let code = unsafe { (f.remove_device)(&addr) };
                if code == 0 {
                    t!("Устройство удалено", "Device removed", ja: "デバイスを削除しました", pt: "Dispositivo removido", zh: "设备已移除").into()
                } else {
                    tf!("Не удалось удалить (код {})", "Could not remove (code {})", ja: "削除できませんでした (コード {})", pt: "Não foi possível remover (código {})", zh: "无法移除（代码 {}）", code)
                }
            }
            _ => t!("Bluetooth недоступен", "Bluetooth is not available", ja: "Bluetooth は利用できません", pt: "Bluetooth não está disponível", zh: "蓝牙不可用").into(),
        };
        with(|s| s.note = msg);
        BUSY.store(false, Relaxed);
        refresh(|| {});
        done();
    });
}

pub fn take_note() -> Option<String> {
    with(|s| std::mem::take(&mut s.note)).filter(|n| !n.is_empty())
}
