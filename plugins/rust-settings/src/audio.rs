//! Sound (Core Audio): volume and mute of the default playback device or microphone, the list of devices with choosing the
//! default one, and the volume of every app that plays sound. Every call asks for the default device again, so a device change
//! in Windows is followed. All calls come from the UI thread, which initializes COM in `init`.
#![allow(non_snake_case)] // the method names of the COM interface below
use std::{ffi::c_void, ptr::null};
use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::{
            AudioSessionStateExpired, DEVICE_STATE_ACTIVE, EDataFlow, Endpoints::IAudioEndpointVolume, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
            IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eCapture, eCommunications, eConsole, eMultimedia, eRender,
        },
        System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, STGM_READ},
    },
    core::{GUID, HRESULT, Interface, PCWSTR},
};

pub fn init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

/// COM for the async-refresh worker thread (no message pump there).
pub fn init_worker() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

/// What a volume slider controls.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Src {
    Out,
    Mic,
    /// One app's sessions on the default playback device (pid 0: system sounds).
    App(u32),
}

fn enumerator() -> Option<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() }
}

fn default_device(mic: bool) -> Option<IMMDevice> {
    unsafe { enumerator()?.GetDefaultAudioEndpoint(if mic { eCapture } else { eRender }, eConsole).ok() }
}

fn endpoint(mic: bool) -> Option<IAudioEndpointVolume> {
    unsafe { default_device(mic)?.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok() }
}

// ---- devices ----

pub struct Dev {
    pub id: String,
    pub name: String,
    pub default: bool,
}

fn dev_id(d: &IMMDevice) -> Option<String> {
    unsafe { d.GetId().ok().and_then(|p| p.to_string().ok()) }
}

fn dev_name(d: &IMMDevice) -> String {
    unsafe {
        let name = d.OpenPropertyStore(STGM_READ).ok().and_then(|s| s.GetValue(&PKEY_Device_FriendlyName).ok()).map(|v| v.to_string()).filter(|s| !s.is_empty());
        name.unwrap_or_else(|| dev_id(d).unwrap_or_default())
    }
}

/// The active playback (or recording) devices; the one Windows uses by default is flagged.
pub fn devices(mic: bool) -> Vec<Dev> {
    let Some(e) = enumerator() else { return vec![] };
    let flow: EDataFlow = if mic { eCapture } else { eRender };
    let cur = unsafe { e.GetDefaultAudioEndpoint(flow, eConsole).ok() }.and_then(|d| dev_id(&d));
    let Ok(col) = (unsafe { e.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }) else { return vec![] };
    (0..unsafe { col.GetCount() }.unwrap_or(0)).filter_map(|i| unsafe { col.Item(i).ok() }).filter_map(|d| dev_id(&d).map(|id| Dev { default: Some(&id) == cur.as_ref(), name: dev_name(&d), id })).collect()
}

// The system's own switch of the default device. It has no documented API: this is the COM class Windows' sound panel and every
// third-party switcher use (PolicyConfigClient); only the one method SetDefaultEndpoint is called, the rest are placeholders
// that keep the vtable in place.
#[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: windows::core::IUnknown {
    fn GetMixFormat(&self, dev: PCWSTR, fmt: *mut *mut c_void) -> HRESULT;
    fn GetDeviceFormat(&self, dev: PCWSTR, default: i32, fmt: *mut *mut c_void) -> HRESULT;
    fn ResetDeviceFormat(&self, dev: PCWSTR) -> HRESULT;
    fn SetDeviceFormat(&self, dev: PCWSTR, a: *mut c_void, b: *mut c_void) -> HRESULT;
    fn GetProcessingPeriod(&self, dev: PCWSTR, default: i32, a: *mut i64, b: *mut i64) -> HRESULT;
    fn SetProcessingPeriod(&self, dev: PCWSTR, a: *mut i64) -> HRESULT;
    fn GetShareMode(&self, dev: PCWSTR, m: *mut c_void) -> HRESULT;
    fn SetShareMode(&self, dev: PCWSTR, m: *mut c_void) -> HRESULT;
    fn GetPropertyValue(&self, dev: PCWSTR, fx: i32, key: *const c_void, v: *mut c_void) -> HRESULT;
    fn SetPropertyValue(&self, dev: PCWSTR, fx: i32, key: *const c_void, v: *mut c_void) -> HRESULT;
    fn SetDefaultEndpoint(&self, dev: PCWSTR, role: i32) -> HRESULT;
    fn SetEndpointVisibility(&self, dev: PCWSTR, visible: i32) -> HRESULT;
}

const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Makes `id` (from `devices`) the default for every role (apps, media, calls).
pub fn set_default(id: &str) -> bool {
    invalidate_snapshot();
    unsafe {
        let Ok(pc) = CoCreateInstance::<_, IPolicyConfig>(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) else { return false };
        let w: Vec<u16> = id.encode_utf16().chain([0]).collect();
        [eConsole, eMultimedia, eCommunications].iter().all(|r| pc.SetDefaultEndpoint(PCWSTR(w.as_ptr()), r.0).is_ok())
    }
}

// ---- apps ----

fn sessions() -> Vec<IAudioSessionControl2> {
    unsafe {
        let Some(m) = default_device(false).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None).ok()) else { return vec![] };
        let Ok(list) = m.GetSessionEnumerator() else { return vec![] };
        // Expired sessions (app already gone) linger in the enumerator;
        // listing them showed dead apps with sliders that did nothing.
        (0..list.GetCount().unwrap_or(0))
            .filter_map(|i| list.GetSession(i).ok())
            .filter_map(|s| s.cast::<IAudioSessionControl2>().ok())
            .filter(|s| s.GetState().map_or(true, |st| st != AudioSessionStateExpired))
            .collect()
    }
}

/// "chrome.exe" -> "chrome": the name of a process from its image path.
fn proc_name(pid: u32) -> Option<String> {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) != 0;
        CloseHandle(h);
        let path = String::from_utf16_lossy(&buf[..n as usize]);
        ok.then(|| path.rsplit('\\').next().unwrap_or(&path).trim_end_matches(".exe").to_string())
    }
}

/// The apps with an audio session on the default playback device: (pid, name), one entry per process, by name.
pub fn apps() -> Vec<(u32, String)> {
    snapshot().apps.into_iter().map(|a| (a.pid, a.name)).collect()
}

fn app_volumes(pid: u32) -> Vec<ISimpleAudioVolume> {
    sessions()
        .into_iter()
        .filter(|s| {
            let sys = unsafe { s.IsSystemSoundsSession() }.0 == 0;
            if pid == 0 { sys } else { !sys && unsafe { s.GetProcessId() }.ok() == Some(pid) }
        })
        .filter_map(|s| s.cast::<ISimpleAudioVolume>().ok())
        .collect()
}

// ---- volume and mute ----

/// One Core Audio read for every sound row, cached for a second.
/// Paint used to re-activate the endpoint per slider/mute row and
/// re-enumerate every session per app row (slider + the v0.7.19
/// per-app mute row = two full enumerations per app per frame);
/// hover repaints multiplied that, and in a PE image with the
/// audio service absent each activation can stall. Setters write
/// through to the cache so a dragged knob does not snap back.
#[derive(Clone)]
struct AppSnap {
    pid: u32,
    name: String,
    volume: Option<f32>,
    muted: Option<bool>,
}

#[derive(Clone)]
struct Snap {
    at: std::time::Instant,
    out_name: String,
    in_name: String,
    out_volume: Option<f32>,
    mic_volume: Option<f32>,
    out_muted: Option<bool>,
    mic_muted: Option<bool>,
    apps: Vec<AppSnap>,
}

thread_local! { static SNAP: std::cell::RefCell<Option<Snap>> = const { std::cell::RefCell::new(None) }; }

fn invalidate_snapshot() {
    SNAP.with_borrow_mut(|s| *s = None);
}

fn build_snapshot() -> Snap {
    let ep = |mic: bool| endpoint(mic);
    let mut apps: Vec<AppSnap> = vec![];
    for s in sessions() {
        let pid = unsafe { s.GetProcessId() }.unwrap_or(0);
        let system = unsafe { s.IsSystemSoundsSession() }.0 == 0; // S_OK: it is the system sounds session
        let pid = if system { 0 } else { pid };
        if apps.iter().any(|a| a.pid == pid) {
            continue;
        }
        let name = if pid == 0 { t!("Системные звуки", "System sounds", ja: "システム サウンド", pt: "Sons do sistema", zh: "系统声音").to_string() } else { proc_name(pid).unwrap_or_else(|| format!("PID {pid}")) };
        let vol = s.cast::<ISimpleAudioVolume>().ok();
        apps.push(AppSnap {
            pid,
            name,
            volume: vol.as_ref().and_then(|v| unsafe { v.GetMasterVolume() }.ok()),
            muted: vol.as_ref().and_then(|v| unsafe { v.GetMute() }.ok()).map(|m| m.as_bool()),
        });
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    Snap {
        at: std::time::Instant::now(),
        out_name: default_device(false).map_or("—".into(), |d| dev_name(&d)),
        in_name: default_device(true).map_or("—".into(), |d| dev_name(&d)),
        out_volume: ep(false).and_then(|e| unsafe { e.GetMasterVolumeLevelScalar() }.ok()),
        mic_volume: ep(true).and_then(|e| unsafe { e.GetMasterVolumeLevelScalar() }.ok()),
        out_muted: ep(false).and_then(|e| unsafe { e.GetMute() }.ok()).map(|m| m.as_bool()),
        mic_muted: ep(true).and_then(|e| unsafe { e.GetMute() }.ok()).map(|m| m.as_bool()),
        apps,
    }
}

fn snapshot() -> Snap {
    if let Some(s) = SNAP.with_borrow(|s| s.clone().filter(|s| s.at.elapsed() < std::time::Duration::from_secs(1))) {
        return s;
    }
    let s = build_snapshot();
    SNAP.with_borrow_mut(|c| *c = Some(s.clone()));
    s
}

/// The default device's name ("—" without one), from the snapshot.
pub fn default_name(mic: bool) -> String {
    let s = snapshot();
    if mic { s.in_name } else { s.out_name }
}

/// 0.0..=1.0; None when there is no such device (or app).
pub fn volume(src: Src) -> Option<f32> {
    let s = snapshot();
    match src {
        Src::Out => s.out_volume,
        Src::Mic => s.mic_volume,
        Src::App(pid) => s.apps.iter().find(|a| a.pid == pid).and_then(|a| a.volume),
    }
}

pub fn set_volume(src: Src, v: f32) {
    let v = v.clamp(0.0, 1.0);
    unsafe {
        match src {
            Src::Out | Src::Mic => {
                if let Some(e) = endpoint(src == Src::Mic) {
                    let _ = e.SetMasterVolumeLevelScalar(v, null());
                }
            }
            Src::App(pid) => app_volumes(pid).iter().for_each(|a| drop(a.SetMasterVolume(v, null()))),
        }
    }
    SNAP.with_borrow_mut(|c| {
        if let Some(s) = c.as_mut() {
            match src {
                Src::Out => s.out_volume = Some(v),
                Src::Mic => s.mic_volume = Some(v),
                Src::App(pid) => {
                    if let Some(a) = s.apps.iter_mut().find(|a| a.pid == pid) {
                        a.volume = Some(v);
                    }
                }
            }
        }
    });
}

pub fn muted(mic: bool) -> Option<bool> {
    let s = snapshot();
    if mic { s.mic_muted } else { s.out_muted }
}

pub fn set_mute(mic: bool, m: bool) {
    if let Some(e) = endpoint(mic) {
        let _ = unsafe { e.SetMute(m, null()) };
    }
    SNAP.with_borrow_mut(|c| {
        if let Some(s) = c.as_mut() {
            if mic { s.mic_muted = Some(m) } else { s.out_muted = Some(m) }
        }
    });
}

/// Per-app mute (design ref: WinRust settings audio, MIT/Apache):
/// ISimpleAudioVolume mute across every session of the process.
/// None when the app has no live session.
pub fn app_muted(pid: u32) -> Option<bool> {
    snapshot().apps.iter().find(|a| a.pid == pid).and_then(|a| a.muted)
}

pub fn set_app_mute(pid: u32, m: bool) {
    for a in app_volumes(pid) {
        let _ = unsafe { a.SetMute(m, null()) };
    }
    SNAP.with_borrow_mut(|c| {
        if let Some(s) = c.as_mut() {
            if let Some(a) = s.apps.iter_mut().find(|a| a.pid == pid) {
                a.muted = Some(m);
            }
        }
    });
}
