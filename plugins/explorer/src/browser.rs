//! IShellBrowser host + navigation. Semantics mirror the base's
//! IShellBrowserImpl (mirrors the core host): BrowseObject navigates, the default
//! command navigates folders and ShellExecuteEx-opens files, everything
//! else is E_NOTIMPL so the system view keeps its own behaviour.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows::core::{implement, Error, Interface, Result, GUID, HRESULT, Ref};
use windows::core::BOOL;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_POINTER, HWND as WHWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{IServiceProvider, IServiceProvider_Impl};
use windows::Win32::System::Ole::{IOleCommandTarget, IOleCommandTarget_Impl, IOleWindow, IOleWindow_Impl, OLECMD, OLECMDTEXT, OLEMENUGROUPWIDTHS};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST as WITEMIDLIST;
use windows::Win32::UI::Shell::{
    ICommDlgBrowser, ICommDlgBrowser_Impl, IFolderView2, IShellBrowser, IShellBrowser_Impl, IShellFolder,
    IShellView, FOLDERSETTINGS, SHBindToObject, SHGetDesktopFolder, SVUIA_ACTIVATE_FOCUS,
};
use windows::Win32::UI::WindowsAndMessaging::{HMENU, MSG};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::Shell::Common::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{chrome, commands, log, wide, Pidl, State, WM_FE_SELCHANGED};

#[implement(IShellBrowser, ICommDlgBrowser, IServiceProvider, IOleCommandTarget)]
pub struct Browser {
    pub state: *mut State,
}

impl Browser {
    fn st(&self) -> &mut State {
        unsafe { &mut *self.state }
    }
}

fn notimpl() -> Error {
    Error::from_hresult(E_NOTIMPL)
}

impl IOleWindow_Impl for Browser_Impl {
    fn GetWindow(&self) -> Result<WHWND> {
        Ok(WHWND(self.st().hwnd as *mut c_void))
    }
    fn ContextSensitiveHelp(&self, _fentermode: BOOL) -> Result<()> {
        Err(notimpl())
    }
}

impl IShellBrowser_Impl for Browser_Impl {
    fn InsertMenusSB(&self, _hmenushared: HMENU, _lpmenuwidths: *mut OLEMENUGROUPWIDTHS) -> Result<()> {
        Err(notimpl())
    }
    fn SetMenuSB(&self, _hmenushared: HMENU, _holemenures: isize, _hwndactiveobject: WHWND) -> Result<()> {
        Err(notimpl())
    }
    fn RemoveMenusSB(&self, _hmenushared: HMENU) -> Result<()> {
        Err(notimpl())
    }
    fn SetStatusTextSB(&self, _pszstatustext: &windows::core::PCWSTR) -> Result<()> {
        Ok(())
    }
    fn EnableModelessSB(&self, _fenable: BOOL) -> Result<()> {
        Ok(())
    }
    fn TranslateAcceleratorSB(&self, _pmsg: *const MSG, _wid: u16) -> Result<()> {
        Ok(())
    }
    fn BrowseObject(&self, pidl: *const WITEMIDLIST, wflags: u32) -> Result<()> {
        let s = self.st();
        log(&format!("BrowseObject flags=0x{:X}", wflags));
        if wflags & SBSP_NAVIGATEBACK != 0 {
            go_back(s);
            return Ok(());
        }
        if wflags & SBSP_NAVIGATEFORWARD != 0 {
            go_forward(s);
            return Ok(());
        }
        if wflags & SBSP_PARENT != 0 {
            go_up(s);
            return Ok(());
        }
        if pidl.is_null() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if wflags & SBSP_NEWBROWSER != 0 {
            if let Some(p) = unsafe { Pidl::from_raw(ILClone(pidl as *mut ITEMIDLIST)) } {
                open_new_window(&p);
            }
            return Ok(());
        }
        let target = if wflags & SBSP_RELATIVE != 0 {
            match &s.pidl {
                Some(cur) => unsafe { Pidl::from_raw(ILCombine(cur.as_ptr(), pidl as *mut ITEMIDLIST)) },
                None => unsafe { Pidl::from_raw(ILClone(pidl as *mut ITEMIDLIST)) },
            }
        } else {
            unsafe { Pidl::from_raw(ILClone(pidl as *mut ITEMIDLIST)) }
        };
        match target {
            Some(t) => {
                let hr = navigate(s, t, true);
                if hr < 0 { Err(Error::from_hresult(HRESULT(hr))) } else { Ok(()) }
            }
            None => Err(Error::from_hresult(E_FAIL)),
        }
    }
    fn GetViewStateStream(&self, _grfmode: u32) -> Result<windows::Win32::System::Com::IStream> {
        Err(notimpl())
    }
    fn GetControlWindow(&self, _id: u32) -> Result<WHWND> {
        Err(notimpl())
    }
    fn SendControlMsg(&self, _id: u32, _umsg: u32, _wparam: WPARAM, _lparam: LPARAM, _pret: *mut LRESULT) -> Result<()> {
        Err(notimpl())
    }
    fn QueryActiveShellView(&self) -> Result<IShellView> {
        match &self.st().view {
            Some(v) => Ok(v.clone()),
            None => Err(Error::from_hresult(E_FAIL)),
        }
    }
    fn OnViewWindowActive(&self, _pshv: Ref<IShellView>) -> Result<()> {
        Ok(())
    }
    fn SetToolbarItems(&self, _lpbuttons: *const windows::Win32::UI::Controls::TBBUTTON, _nbuttons: u32, _uflags: u32) -> Result<()> {
        Err(notimpl())
    }
}

impl ICommDlgBrowser_Impl for Browser_Impl {
    fn OnDefaultCommand(&self, ppshv: Ref<IShellView>) -> Result<()> {
        let s = self.st();
        let Some(view) = ppshv.as_ref() else { return Err(notimpl()) };
        let Ok(fv) = view.cast::<IFolderView2>() else { return Err(notimpl()) };
        let mut handled = false;
        unsafe {
            if let Ok(items) = fv.Items::<windows::Win32::UI::Shell::IShellItemArray>(windows::Win32::UI::Shell::SVGIO_SELECTION) {
                if let Ok(count) = items.GetCount() {
                    for i in 0..count {
                        let Ok(item) = items.GetItemAt(i) else { continue };
                        let mut abs: *mut ITEMIDLIST = null_mut();
                        if SHGetIDListFromObject(item.as_raw(), &mut abs) != 0 || abs.is_null() {
                            continue;
                        }
                        let Some(p) = Pidl::from_raw(abs) else { continue };
                        let attrs = item.GetAttributes(windows::Win32::System::SystemServices::SFGAO_FOLDER).unwrap_or_default();
                        if attrs.0 & windows::Win32::System::SystemServices::SFGAO_FOLDER.0 != 0 {
                            let hr = navigate(s, p, true);
                            log(&format!("OnDefaultCommand folder hr=0x{:08X}", hr as u32));
                            handled = true;
                            break;
                        }
                        let mut sei: SHELLEXECUTEINFOW = std::mem::zeroed();
                        sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
                        sei.fMask = SEE_MASK_IDLIST | SEE_MASK_INVOKEIDLIST;
                        sei.hwnd = s.hwnd;
                        sei.lpIDList = p.as_ptr() as *mut c_void;
                        sei.nShow = SW_SHOWNORMAL as i32;
                        let ok = ShellExecuteExW(&mut sei);
                        log(&format!("OnDefaultCommand file ShellExecuteEx ok={}", ok));
                        handled = true;
                    }
                }
            }
        }
        if handled { Ok(()) } else { Err(notimpl()) }
    }
    fn OnStateChange(&self, _ppshv: Ref<IShellView>, uchange: u32) -> Result<()> {
        // CDBOSC_SELCHANGE = 1, CDBOSC_RENAME = 3
        if uchange == 1 || uchange == 3 {
            unsafe { PostMessageW(self.st().hwnd, WM_FE_SELCHANGED, 0, 0) };
        }
        Ok(())
    }
    fn IncludeObject(&self, _ppshv: Ref<IShellView>, pidl: *const WITEMIDLIST) -> Result<()> {
        log("IncludeObject called");
        // Search filtering runs through IncludeObject (the documented
        // ICommDlgBrowser hook DefView honours during enumeration);
        // IFolderFilterSite is not guaranteed on a bare DefView.
        let s = self.st();
        if s.search_text.is_empty() || pidl.is_null() {
            return Ok(());
        }
        let Some(folder) = &s.folder else { return Ok(()) };
        let name = commands::display_name(folder, pidl);
        if name.to_lowercase().contains(&s.search_text.to_lowercase()) {
            Ok(())
        } else {
            Err(Error::from_hresult(windows::Win32::Foundation::S_FALSE))
        }
    }
}

impl IServiceProvider_Impl for Browser_Impl {
    fn QueryService(&self, _guidservice: *const GUID, riid: *const GUID, ppvobject: *mut *mut c_void) -> Result<()> {
        // Mirror the base IShellBrowserImpl::QueryService: answer by
        // riid for the interfaces this browser implements (DefView
        // asks for the top-level browser through here).
        unsafe {
            if ppvobject.is_null() {
                return Err(Error::from_hresult(E_POINTER));
            }
            *ppvobject = null_mut();
            let Some(browser) = self.st().browser.clone() else {
                return Err(Error::from_hresult(E_NOINTERFACE));
            };
            let riid = *riid;
            if riid == windows::core::IUnknown::IID {
                *ppvobject = browser.cast::<windows::core::IUnknown>()?.into_raw();
            } else if riid == IOleWindow::IID {
                *ppvobject = browser.cast::<IOleWindow>()?.into_raw();
            } else if riid == IShellBrowser::IID {
                *ppvobject = browser.into_raw();
            } else if riid == ICommDlgBrowser::IID {
                *ppvobject = browser.cast::<ICommDlgBrowser>()?.into_raw();
            } else if riid == IServiceProvider::IID {
                *ppvobject = browser.cast::<IServiceProvider>()?.into_raw();
            } else if riid == IOleCommandTarget::IID {
                *ppvobject = browser.cast::<IOleCommandTarget>()?.into_raw();
            } else {
                return Err(Error::from_hresult(E_NOINTERFACE));
            }
            Ok(())
        }
    }
}

impl IOleCommandTarget_Impl for Browser_Impl {
    fn QueryStatus(&self, _pguidcmdgroup: *const GUID, _ccmds: u32, _prgcmds: *mut OLECMD, _pcmdtext: *mut OLECMDTEXT) -> Result<()> {
        Err(Error::from_hresult(E_FAIL))
    }
    fn Exec(&self, _pguidcmdgroup: *const GUID, _ncmdid: u32, _ncmdexecopt: u32, _pvain: *const VARIANT, _pvaout: *mut VARIANT) -> Result<()> {
        Err(Error::from_hresult(E_FAIL))
    }
}

// ---------------------------------------------------------------------------
// navigation
// ---------------------------------------------------------------------------
pub fn open_new_window(pidl: &Pidl) {
    let exe = std::env::current_exe().unwrap_or_default();
    let hex = pidl.to_hex();
    match std::process::Command::new(exe).arg("--pidl-hex").arg(hex).spawn() {
        Ok(_) => log("open_new_window spawned"),
        Err(e) => log(&format!("open_new_window failed: {e}")),
    }
}

pub fn go_back(s: &mut State) -> i32 {
    let Some(target) = s.back.pop() else { return 1 };
    if let Some(cur) = s.pidl.take() {
        s.forward.push(cur);
    }
    navigate_inner(s, target, false)
}

pub fn go_forward(s: &mut State) -> i32 {
    let Some(target) = s.forward.pop() else { return 1 };
    if let Some(cur) = s.pidl.take() {
        s.back.push(cur);
    }
    navigate_inner(s, target, false)
}

pub fn go_up(s: &mut State) -> i32 {
    let Some(cur) = &s.pidl else { return -1 };
    unsafe {
        let parent = ILClone(cur.as_ptr());
        if parent.is_null() || ILRemoveLastID(parent) == 0 {
            if !parent.is_null() { ILFree(parent); }
            return -1;
        }
        match Pidl::from_raw(parent) {
            Some(p) => navigate(s, p, true),
            None => -1,
        }
    }
}

pub fn navigate(s: &mut State, target: Pidl, push_history: bool) -> i32 {
    if push_history {
        if let Some(cur) = s.pidl.take() {
            s.back.push(cur);
        }
        s.forward.clear();
    }
    navigate_inner(s, target, push_history)
}

fn navigate_inner(s: &mut State, target: Pidl, _push_history: bool) -> i32 {
    unsafe {
        // bind the folder
        let folder: IShellFolder = if target.size() <= 2 {
            match SHGetDesktopFolder() {
                Ok(f) => f,
                Err(e) => return e.code().0,
            }
        } else {
            let desktop = match SHGetDesktopFolder() {
                Ok(f) => f,
                Err(e) => return e.code().0,
            };
            match desktop.BindToObject::<_, IShellFolder>(target.as_ptr() as *const WITEMIDLIST, None) {
                Ok(f) => f,
                Err(e) => {
                    log(&format!("BindToObject failed hr=0x{:08X}", e.code().0 as u32));
                    return e.code().0;
                }
            }
        };
        if s.browser.is_none() {
            let b: IShellBrowser = Browser { state: s as *mut State }.into();
            s.browser = Some(b);
        }
        let browser = s.browser.clone().unwrap();
        let view: IShellView = match folder.CreateViewObject(WHWND(s.hwnd as *mut c_void)) {
            Ok(v) => v,
            Err(e) => {
                log(&format!("CreateViewObject failed hr=0x{:08X}", e.code().0 as u32));
                return e.code().0;
            }
        };
        {
            // diagnostic: enumerate the bound folder directly
            let mut en: Option<windows::Win32::UI::Shell::IEnumIDList> = None;
            let hr = folder.EnumObjects(WHWND(s.hwnd as *mut c_void), 0xE0, &mut en);
            if hr.is_ok() {
                let mut n = 0;
                if let Some(en) = en {
                    loop {
                        let mut items: [*mut WITEMIDLIST; 1] = [null_mut()];
                        let hr = en.Next(&mut items, None);
                        if hr.is_err() || items[0].is_null() { break; }
                        n += 1;
                        windows::Win32::System::Com::CoTaskMemFree(Some(items[0] as *const c_void));
                        if n > 1000 { break; }
                    }
                }
                log(&format!("direct EnumObjects count={n}"));
            } else {
                log(&format!("direct EnumObjects failed hr=0x{:08X}", hr.0 as u32));
            }
        }
        let is_pc = target.is_my_computer();
        let fs = FOLDERSETTINGS {
            ViewMode: if is_pc { 6 } else { s.view_mode as u32 }, // FVM_TILE / stored mode
            fFlags: 0x0020_2001, // FWF_FULLROWSELECT | FWF_SHOWSELALWAYS | FWF_AUTOARRANGE (base flags + full-row)
        };
        let vr = chrome::view_rect(s);
        let wrect = windows::Win32::Foundation::RECT { left: vr.left, top: vr.top, right: vr.right, bottom: vr.bottom };
        let prev = s.view.clone();
        let view_hwnd = match view.CreateViewWindow(prev.as_ref(), &fs, &browser, &wrect) {
            Ok(h) => h,
            Err(e) => {
                log(&format!("CreateViewWindow hr=0x{:08X}", e.code().0 as u32));
                return e.code().0;
            }
        };
        log("CreateViewWindow hr=0x00000000");
        let _ = view.UIActivate(SVUIA_ACTIVATE_FOCUS.0 as u32);
        if let Ok(fv) = view.cast::<IFolderView2>() {
            let n = fv.ItemCount(windows::Win32::UI::Shell::SVGIO_ALLVIEW).unwrap_or(-1);
            log(&format!("after UIActivate itemcount={n}"));
        }
        // retire the previous view
        if let Some(old) = s.view.take() {
            let _ = old.DestroyViewWindow();
        }
        unregister_notify(s);
        s.view = Some(view);
        s.view_hwnd = view_hwnd.0 as HWND;
        s.folder = Some(folder);
        s.pidl = Some(target);
        s.search_text.clear();
        if !s.h_search_edit.is_null() {
            SetWindowTextW(s.h_search_edit, wide("").as_ptr());
        }
        ShowWindow(s.view_hwnd, SW_SHOW);
        log(&format!("view visible={} lv visible={}", IsWindowVisible(s.view_hwnd), IsWindowVisible(s.h_listview)));
        chrome::attach_listview(s);
        log(&format!("after attach lv visible={}", IsWindowVisible(s.h_listview)));
        if !s.h_listview.is_null() {
            let n = SendMessageW(s.h_listview, 0x1004, 0, 0); // LVM_GETITEMCOUNT
            log(&format!("listview itemcount={n}"));
        } else {
            log("listview not found");
        }
        commands::apply_view_mode(s);
        if s.sort_custom {
            commands::set_sort(s, s.sort_field, s.sort_asc, false);
        }
        register_notify(s);
        start_watcher(s);
        commands::update_title(s);
        commands::rebuild_crumbs(s);
        commands::sync_nav_selection(s);
        commands::update_command_states(s);
        commands::update_status(s);
        chrome::layout(s);
        s.invalidate();
        s.status_tries = 0;
        let tr = SetTimer(s.hwnd, 77, 200, None);
        log(&format!("SetTimer77 ret={tr}"));
        log(&format!("NAVIGATE OK {}", s.title));
        0
    }
}

pub fn destroy_view(s: &mut State) {
    unregister_notify(s);
    if let Some(v) = s.view.take() {
        unsafe {
            let _ = v.UIActivate(0); // SVUIA_DEACTIVATE
            let _ = v.DestroyViewWindow();
        }
    }
    s.view_hwnd = null_mut();
    s.h_listview = null_mut();
    s.folder = None;
    s.browser = None;
}

// ---------------------------------------------------------------------------
// shell change notifications
// ---------------------------------------------------------------------------
pub fn register_notify(s: &mut State) {
    unregister_notify(s);
    unsafe {
        if let Some(p) = &s.pidl {
            let entry = SHChangeNotifyEntry { pidl: p.as_ptr(), fRecursive: 1 };
            s.notify_reg = SHChangeNotifyRegister(
                s.hwnd,
                SHCNRF_ShellLevel | SHCNRF_NewDelivery | SHCNRF_InterruptLevel,
                SHCNE_ALLEVENTS as i32,
                crate::WM_FE_SHELLNOTIFY,
                1,
                &entry,
            );
            let err = windows_sys::Win32::Foundation::GetLastError();
            log(&format!("notify register folder reg={} err={err} iswindow={}", s.notify_reg, IsWindow(s.hwnd)));
            if s.notify_reg == 0 {
                // Fall back to old-style delivery (no NewDelivery): the
                // event code arrives in lParam, pidls in wParam.
                s.notify_reg = SHChangeNotifyRegister(
                    s.hwnd,
                    SHCNRF_ShellLevel | SHCNRF_InterruptLevel,
                    SHCNE_ALLEVENTS as i32,
                    crate::WM_FE_SHELLNOTIFY,
                    1,
                    &entry,
                );
                let err2 = windows_sys::Win32::Foundation::GetLastError();
                log(&format!("notify register folder fallback reg={} err={err2}", s.notify_reg));
            }
        }
        let mut desk: *mut ITEMIDLIST = null_mut();
        if SHGetSpecialFolderLocation(null_mut(), CSIDL_DESKTOP as i32, &mut desk) == 0 && !desk.is_null() {
            let entry = SHChangeNotifyEntry { pidl: desk, fRecursive: 1 };
            s.notify_reg_drives = SHChangeNotifyRegister(
                s.hwnd,
                SHCNRF_ShellLevel | SHCNRF_NewDelivery | SHCNRF_InterruptLevel,
                (SHCNE_DRIVEADD as i32 | SHCNE_DRIVEREMOVED as i32 | SHCNE_MEDIAINSERTED as i32 | SHCNE_MEDIAREMOVED as i32),
                crate::WM_FE_SHELLNOTIFY,
                1,
                &entry,
            );
            ILFree(desk);
        }
    }
}

pub fn unregister_notify(s: &mut State) {
    unsafe {
        if s.notify_reg != 0 {
            SHChangeNotifyDeregister(s.notify_reg);
            s.notify_reg = 0;
        }
        if s.notify_reg_drives != 0 {
            SHChangeNotifyDeregister(s.notify_reg_drives);
            s.notify_reg_drives = 0;
        }
    }
    stop_watcher(s);
}

// ---------------------------------------------------------------------------
// directory watcher (ReadDirectoryChangesW)
//
// SHChangeNotifyRegister returned 0 in CI (both NewDelivery and
// old-style), and DefView's rename label stayed stale without shell
// notifications. Our own watcher guarantees item freshness: any change
// in the current folder posts WM_FE_SHELLNOTIFY (event in lParam,
// old-style) and on_shell_notify refreshes the view. kernel32 only,
// so it also works in the minimal PE.
// ---------------------------------------------------------------------------
pub fn stop_watcher(s: &mut State) {
    if let Some(stop) = s.watch_stop.take() {
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

pub fn start_watcher(s: &mut State) {
    stop_watcher(s);
    let Some(p) = &s.pidl else { return };
    let dir = p.file_path();
    if dir.is_empty() || !std::path::Path::new(&dir).is_dir() {
        return;
    }
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    s.watch_stop = Some(stop.clone());
    let hwnd_bits = s.hwnd as usize;
    std::thread::spawn(move || unsafe {
        use windows_sys::Win32::Storage::FileSystem::*;
        use windows_sys::Win32::System::IO::{CancelIoEx, OVERLAPPED};
        use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
        let wide_dir: Vec<u16> = dir.encode_utf16().chain(std::iter::once(0)).collect();
        let hdir = CreateFileW(
            wide_dir.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            null_mut(),
        );
        if hdir == INVALID_HANDLE_VALUE || hdir.is_null() {
            log(&format!("watcher CreateFile failed dir={dir}"));
            return;
        }
        let ev = CreateEventW(null_mut(), 1, 0, null_mut());
        if ev.is_null() {
            CloseHandle(hdir);
            return;
        }
        log(&format!("watcher started dir={dir}"));
        let mut buf = vec![0u8; 8192];
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_CREATION;
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let mut ov: OVERLAPPED = std::mem::zeroed();
            ov.hEvent = ev;
            let mut bytes: u32 = 0;
            let ok = ReadDirectoryChangesW(hdir, buf.as_mut_ptr() as *mut _, buf.len() as u32, 0, filter, &mut bytes, &mut ov, None);
            if ok == 0 {
                break;
            }
            // Wait in slices so the stop flag is honored promptly.
            let mut signaled = false;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let w = WaitForSingleObject(ev, 400);
                if w == 0 {
                    signaled = true;
                    break;
                }
            }
            if signaled {
                PostMessageW(hwnd_bits as HWND, crate::WM_FE_SHELLNOTIFY, 0, SHCNE_UPDATEDIR as isize);
            }
        }
        CancelIoEx(hdir, null_mut());
        CloseHandle(ev);
        CloseHandle(hdir);
        log("watcher stopped");
    });
}

pub fn on_shell_notify(s: &mut State, wp: windows_sys::Win32::Foundation::WPARAM, lp: windows_sys::Win32::Foundation::LPARAM) {
    unsafe {
        let mut event: i32 = 0;
        let ppidl = SHChangeNotification_Lock(wp as HANDLE, lp as u32, null_mut(), &mut event);
        if !ppidl.is_null() {
            SHChangeNotification_Unlock(wp as HANDLE);
        } else {
            // Old-style delivery: lParam carries the event code.
            event = lp as i32;
        }
        let drive_events = (SHCNE_DRIVEADD as i32 | SHCNE_DRIVEREMOVED as i32 | SHCNE_MEDIAINSERTED as i32 | SHCNE_MEDIAREMOVED as i32);
        log(&format!("shell notify event=0x{:08X}", event as u32));
        if event & drive_events != 0 {
            commands::rebuild_nav(s);
            chrome::layout(s);
        }
        // Item-level changes (rename/create/delete/update): refresh the
        // view so labels never go stale even if DefView's own notify
        // handling lags. Skip while a label edit is open (Refresh would
        // cancel it); the rename event fires after commit, so this is
        // just belt-and-braces.
        let item_events = (SHCNE_RENAMEFOLDER as i32 | SHCNE_RENAMEITEM as i32 | SHCNE_MKDIR as i32 | SHCNE_RMDIR as i32 | SHCNE_CREATE as i32 | SHCNE_DELETE as i32 | SHCNE_UPDATEITEM as i32 | SHCNE_UPDATEDIR as i32);
        if event & item_events != 0 {
            let editing = !s.h_listview.is_null() && SendMessageW(s.h_listview, 0x1018, 0, 0) != 0; // LVM_GETEDITCONTROL
            if !editing {
                if let Some(v) = &s.view { let _ = v.Refresh(); }
                chrome::apply_listview_colors(s);
            }
        }
        commands::update_status(s);
        commands::update_command_states(s);
        s.invalidate();
    }
}
