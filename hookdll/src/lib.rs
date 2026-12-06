//! MICPE-ShellHook.dll: the only dll of the single-exe shell. It carries one global window hook
//! (WH_CALLWNDPROCRET) so the host learns about window creation/destruction in other processes,
//! and one helper that names the process behind a window. Everything else lives in MICPE-Shell.exe.
//! Loaded dynamically by the host (LoadLibraryW + GetProcAddress); a missing dll is not fatal.
use std::ptr;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use windows_sys::Win32::Foundation::{CloseHandle, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows_sys::Win32::UI::WindowsAndMessaging::{CWPRETSTRUCT, CallNextHookEx, FindWindowW, GetWindowThreadProcessId, HHOOK, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WM_APP, WM_CREATE, WM_DESTROY};

/// The host window class in MICPE-Shell.exe; the hook posts its notifications there.
const HOST_CLASS: &str = "MICPE_ShellHost";
/// Window created/destroyed notice to the host: wparam = the window, lparam = WM_CREATE / WM_DESTROY.
const WM_HOOK_NOTIFY: u32 = WM_APP + 0x5A1;

static MODULE: AtomicIsize = AtomicIsize::new(0);
static HOOK: AtomicIsize = AtomicIsize::new(0);

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(hinst: HINSTANCE, reason: u32, _reserved: *mut std::ffi::c_void) -> i32 {
    if reason == 1 {
        // DLL_PROCESS_ATTACH: remember the module handle for SetWindowsHookExW, nothing else
        MODULE.store(hinst as isize, Relaxed);
    }
    1
}

#[unsafe(no_mangle)]
pub extern "system" fn MicpeHookVersion() -> u32 {
    1
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let s = &*(lp as *const CWPRETSTRUCT);
            if s.message == WM_CREATE || s.message == WM_DESTROY {
                let class: Vec<u16> = HOST_CLASS.encode_utf16().chain([0]).collect();
                let host = FindWindowW(class.as_ptr(), ptr::null());
                if !host.is_null() {
                    PostMessageW(host, WM_HOOK_NOTIFY, s.hwnd as WPARAM, s.message as LPARAM);
                }
            }
        }
        CallNextHookEx(ptr::null_mut(), code, wp, lp)
    }
}

/// Installs the global WH_CALLWNDPROCRET hook. 1 = installed (or already), 0 = failed.
#[unsafe(no_mangle)]
pub extern "system" fn MicpeInstallWindowHook() -> i32 {
    if HOOK.load(Relaxed) != 0 {
        return 1;
    }
    let h = unsafe { SetWindowsHookExW(12, Some(hook_proc), MODULE.load(Relaxed) as HINSTANCE, 0) }; // WH_CALLWNDPROCRET, all threads
    if h.is_null() {
        0
    } else {
        HOOK.store(h as isize, Relaxed);
        1
    }
}

/// Removes the hook installed by `MicpeInstallWindowHook`. 1 = removed, 0 = none installed or failed.
#[unsafe(no_mangle)]
pub extern "system" fn MicpeRemoveWindowHook() -> i32 {
    let h = HOOK.swap(0, Relaxed);
    if h != 0 && unsafe { UnhookWindowsHookEx(h as HHOOK) } != 0 { 1 } else { 0 }
}

/// Writes the full exe path of the process owning `hwnd` into `buf` (`len` u16 slots, no NUL counted).
/// Returns the number of characters written, 0 on any failure.
#[unsafe(no_mangle)]
pub extern "system" fn MicpeWindowModulePath(hwnd: isize, buf: *mut u16, len: i32) -> i32 {
    if buf.is_null() || len <= 0 {
        return 0;
    }
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd as HWND, &mut pid);
        if pid == 0 {
            return 0;
        }
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return 0;
        }
        let mut size = len as u32;
        let ok = QueryFullProcessImageNameW(proc, 0, buf, &mut size); // 0 = PROCESS_NAME_WIN32
        CloseHandle(proc);
        if ok == 0 { 0 } else { size as i32 }
    }
}
