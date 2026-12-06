//! Single-process host dispatch for v0.3.0: components run as threads in the main exe, so
//! cross-component launches post to the host window instead of spawning sibling exes.
use std::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_APP},
};

/// A component the host can start or forward a request to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Comp {
    Taskbar,
    Explorer,
    Desktop,
    Settings,
    TaskMgr,
    PhotoView,
    Hotkeys,
}

impl Comp {
    pub fn id(self) -> usize {
        self as usize
    }

    pub fn from_id(id: usize) -> Option<Self> {
        match id {
            0 => Some(Self::Taskbar),
            1 => Some(Self::Explorer),
            2 => Some(Self::Desktop),
            3 => Some(Self::Settings),
            4 => Some(Self::TaskMgr),
            5 => Some(Self::PhotoView),
            6 => Some(Self::Hotkeys),
            _ => None,
        }
    }
}

/// Posted to the host window: wparam is the component id, lparam is a `Box<Vec<String>>`
/// raw pointer whose ownership passes to the receiver.
pub const WM_HOST_OPEN: u32 = WM_APP + 0x5A0;

static HOSTED: AtomicBool = AtomicBool::new(false);

/// Marks this process as the single-process host; called once by the main exe.
pub fn set_hosted() {
    HOSTED.store(true, Relaxed);
}

pub fn hosted() -> bool {
    HOSTED.load(Relaxed)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// The host window, or null when this process is not hosting (or it is not up yet).
pub fn host_window() -> HWND {
    unsafe { FindWindowW(wide("MICPE_ShellHost").as_ptr(), std::ptr::null()) }
}

/// Asks the host to open `comp` with `args` (without argv0). False when not hosted, when the
/// host window is missing, or when the post fails; the caller then keeps its old spawn path.
pub fn open(comp: Comp, args: &[&str]) -> bool {
    if !hosted() {
        return false;
    }
    let hwnd = host_window();
    if hwnd.is_null() {
        return false;
    }
    let payload = Box::into_raw(Box::new(args.iter().map(|s| s.to_string()).collect::<Vec<String>>()));
    let posted = unsafe { PostMessageW(hwnd, WM_HOST_OPEN, comp.id(), payload as LPARAM) } != 0;
    if !posted {
        // the receiver never took ownership, so reclaim the payload instead of leaking it
        unsafe { drop(Box::from_raw(payload)) };
    }
    posted
}

thread_local! {
    static ARGS: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

/// Sets this component thread's arguments (without argv0) before its entry point runs.
pub fn set_args(args: Vec<String>) {
    ARGS.with_borrow_mut(|slot| *slot = Some(args));
}

/// This thread's arguments without argv0; unset threads fall back to the process arguments.
pub fn args() -> Vec<String> {
    ARGS.with_borrow(|slot| slot.clone()).unwrap_or_else(|| std::env::args().skip(1).collect())
}

/// A full argv with a fake argv0, so component code written against `env::args()` keeps the
/// same `nth(1)` / `skip(1)` / `any` semantics when it runs on a host thread.
pub fn argv() -> Vec<String> {
    let mut argv = vec!["MICPE-Shell.exe".to_string()];
    argv.extend(args());
    argv
}
