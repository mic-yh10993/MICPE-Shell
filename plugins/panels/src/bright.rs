// SPDX-License-Identifier: GPL-3.0-or-later
//! Display brightness: the built-in panel through the video driver (`\\.\\LCD`, what Windows' own slider talks to),
//! with a WMI fallback for panels that only show up there. Adapted from plugins/topbar/src/fly.rs and wmi.rs
//! (MIT OR Apache-2.0). No controllable display (a desktop PC, most PE images) reads as -1 and the slider hides.
#![allow(unsafe_op_in_unsafe_fn)]
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};
use windows::Win32::System::{
    Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE},
    Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
    Variant::{VARIANT, VT_I4, VT_UI1, VariantClear, VariantToInt32, VariantToStringAlloc},
    Wmi::{IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE, WbemLocator},
};
use windows::core::{BSTR, HSTRING};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};

static BRIGHT: AtomicI32 = AtomicI32::new(-1); // -1 = no controllable display

pub fn value() -> i32 {
    BRIGHT.load(Relaxed)
}

/// IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS 0x230498 answers (policy, AC %, DC %); IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS
/// 0x23049C takes the same three bytes (policy 3: both). No panel = the open fails.
fn lcd_io(code: u32, input: Option<[u8; 3]>) -> Option<[u8; 3]> {
    use windows_sys::Win32::{
        Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
        System::IO::DeviceIoControl,
    };
    unsafe {
        let path: Vec<u16> = r"\\.\LCD".encode_utf16().chain([0]).collect();
        let h = CreateFileW(path.as_ptr(), 0xC000_0000, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut());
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

pub fn refresh() {
    std::thread::spawn(|| {
        let ac = unsafe {
            let mut s: windows_sys::Win32::System::Power::SYSTEM_POWER_STATUS = std::mem::zeroed();
            windows_sys::Win32::System::Power::GetSystemPowerStatus(&mut s) != 0 && s.ACLineStatus == 1
        };
        let v = lcd_io(0x23_0498, None).map(|b| if ac { b[1] } else { b[2] } as i32).filter(|v| *v <= 100).or_else(|| {
            // no answer from the driver: WMI (some panels only show up there)
            wmi_int(r"root\WMI", "SELECT CurrentBrightness FROM WmiMonitorBrightness", "CurrentBrightness")
        });
        BRIGHT.store(v.unwrap_or(-1), Relaxed);
    });
}

pub fn set(v: i32) {
    BRIGHT.store(v.clamp(0, 100), Relaxed);
    std::thread::spawn(move || {
        let b = v.clamp(0, 100) as u8;
        if lcd_io(0x23_049C, Some([3, b, b])).is_none() {
            wmi_set_brightness(b);
        }
    });
}

// ---- WMI over COM (the two calls brightness needs) ----

fn connect(ns: &str) -> Option<IWbemServices> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED); // already initialised (any model) is fine
        let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let svc = loc.ConnectServer(&BSTR::from(ns), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None).ok()?;
        CoSetProxyBlanket(&svc, RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE, None, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE).ok()?;
        Some(svc)
    }
}

fn first(svc: &IWbemServices, wql: &str) -> Option<IWbemClassObject> {
    unsafe {
        let e: IEnumWbemClassObject = svc.ExecQuery(&BSTR::from("WQL"), &BSTR::from(wql), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None).ok()?;
        let mut objs = [None];
        let mut n = 0;
        let _ = e.Next(WBEM_INFINITE, &mut objs, &mut n);
        objs[0].take()
    }
}

fn get(o: &IWbemClassObject, prop: &str) -> Option<VARIANT> {
    let mut v = VARIANT::default();
    unsafe { o.Get(&HSTRING::from(prop), 0, &mut v, None, None).ok().map(|_| v) }
}

fn wmi_int(ns: &str, wql: &str, prop: &str) -> Option<i32> {
    let mut v = get(&first(&connect(ns)?, wql)?, prop)?;
    let r = unsafe { VariantToInt32(&v).ok() };
    unsafe { let _ = VariantClear(&mut v); };
    r
}

fn put(o: &IWbemClassObject, name: &str, vt: windows::Win32::System::Variant::VARENUM, val: i32) -> Option<()> {
    let mut v = VARIANT::default();
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = vt;
        if vt == VT_UI1 { inner.Anonymous.bVal = val as u8 } else { inner.Anonymous.lVal = val }
        o.Put(&HSTRING::from(name), 0, &v, 0).ok()
    }
}

/// WmiMonitorBrightnessMethods.WmiSetBrightness on the first panel. false = no such panel.
fn wmi_set_brightness(level: u8) -> bool {
    (|| unsafe {
        let svc = connect(r"root\WMI")?;
        let inst = first(&svc, "SELECT * FROM WmiMonitorBrightnessMethods")?;
        let mut path = get(&inst, "__PATH")?;
        let p = VariantToStringAlloc(&path).ok()?;
        let path_s = p.to_string().unwrap_or_default();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
        let _ = VariantClear(&mut path);
        let mut class = None;
        svc.GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), Default::default(), None, Some(&mut class), None).ok()?;
        let mut sig = None;
        class?.GetMethod(&HSTRING::from("WmiSetBrightness"), 0, &mut sig, std::ptr::null_mut()).ok()?;
        let args = sig?.SpawnInstance(0).ok()?;
        put(&args, "Timeout", VT_I4, 1)?;
        put(&args, "Brightness", VT_UI1, level as i32)?;
        svc.ExecMethod(&BSTR::from(path_s), &BSTR::from("WmiSetBrightness"), Default::default(), None, &args, None, None).ok()
    })()
    .is_some()
}
