//! Commands: shell verbs through IContextMenu, ShellNew creation,
//! view/sort through IFolderView2, name filtering through
//! IFolderFilter, status counts, navigation-pane and breadcrumb data.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows::core::{implement, Error, Result, Ref, HRESULT};
use windows::Win32::Foundation::{HWND as WHWND, S_FALSE};
use windows::Win32::UI::Shell::Common::ITEMIDLIST as WITEMIDLIST;
use windows::Win32::Storage::EnhancedStorage::{PKEY_DateModified, PKEY_ItemNameDisplay, PKEY_ItemTypeText, PKEY_Size};
use windows::Win32::UI::Shell::{
    IFolderView2, IShellFolder, IShellItem2, SORTCOLUMN,
    SORT_ASCENDING, SORT_DESCENDING, SVGIO_ALLVIEW, SVGIO_SELECTION, SVSI_EDIT, SVSI_ENSUREVISIBLE, SVSI_FOCUSED,
    SVSI_SELECT,
};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Com::CoTaskMemAlloc;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::System::DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW};
use windows_sys::Win32::System::Ole::CF_HDROP;
use windows_sys::Win32::Graphics::Gdi::{InvalidateRect, RedrawWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE};
use windows_sys::Win32::UI::Controls::{EM_SETSEL, LVM_GETITEMSTATE, LVM_GETNEXTITEM, LVIS_SELECTED, LVNI_SELECTED};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::Shell::Common::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::chrome::{self, MenuItem};
use crate::{browser, log, wide, Crumb, NavItem, Pidl, State};

// menu ids
const FEC_NEW_FOLDER: i32 = 200;
const FEC_NEW_SHORTCUT: i32 = 201;
const FEC_NEW_SHELLNEW_BASE: i32 = 300;
const FEC_SORT_NAME: i32 = 400;
const FEC_SORT_DATE: i32 = 401;
const FEC_SORT_TYPE: i32 = 402;
const FEC_SORT_SIZE: i32 = 403;
const FEC_SORT_ASC: i32 = 404;
const FEC_SORT_DESC: i32 = 405;
const FEC_VIEW_BASE: i32 = 500;
const FEC_VIEW_NAVPANE: i32 = 510;
const FEC_MORE_PROPS: i32 = 600;
const FEC_MORE_SELECTALL: i32 = 601;
const FEC_MORE_INVERT: i32 = 602;

// ---------------------------------------------------------------------------
// settings persistence (HKCU\Software\MICPE-Shell\Explorer)
// ---------------------------------------------------------------------------
pub fn restore_settings(s: &mut State) {
    unsafe {
        let mut hk: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, wide("Software\\MICPE-Shell\\Explorer").as_ptr(), 0, KEY_READ, &mut hk) == 0 {
            let get = |name: &str| -> Option<u32> {
                let mut v: u32 = 0;
                let mut size = 4u32;
                let mut ty = 0u32;
                if RegQueryValueExW(hk, wide(name).as_ptr(), null_mut(), &mut ty, &mut v as *mut u32 as *mut u8, &mut size) == 0 {
                    Some(v)
                } else {
                    None
                }
            };
            if let Some(v) = get("ViewMode") {
                if (1..=8).contains(&(v as i32)) { s.view_mode = v as i32; }
            }
            if let Some(v) = get("ViewIconSize") {
                if v > 0 { s.view_icon_size = v as i32; }
            }
            if let Some(v) = get("NavPane") {
                s.nav_visible = v != 0;
            }
            RegCloseKey(hk);
        }
    }
}

fn persist_settings(s: &State) {
    unsafe {
        let mut hk: HKEY = null_mut();
        if RegCreateKeyExW(HKEY_CURRENT_USER, wide("Software\\MICPE-Shell\\Explorer").as_ptr(), 0, null_mut(), 0, KEY_WRITE, null_mut(), &mut hk, null_mut()) == 0 {
            let set = |name: &str, v: u32| {
                RegSetValueExW(hk, wide(name).as_ptr(), 0, REG_DWORD, &v as *const u32 as *const u8, 4);
            };
            set("ViewMode", s.view_mode as u32);
            set("ViewIconSize", s.view_icon_size as u32);
            set("NavPane", if s.nav_visible { 1 } else { 0 });
            RegCloseKey(hk);
        }
    }
}

// ---------------------------------------------------------------------------
// folder view helpers
// ---------------------------------------------------------------------------
/// One pending message per window and update kind. A failed post must
/// leave the next request free to retry, not latch the pending flag.
pub(crate) fn post_once(pending: &mut bool, post: impl FnOnce() -> bool) -> bool {
    if !*pending {
        *pending = post();
    }
    *pending
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_updates_coalesce_and_recover_after_a_failed_post() {
        let mut pending = false;
        assert!(!post_once(&mut pending, || false));
        assert!(!pending, "a full message queue must not wedge future updates");
        assert!(post_once(&mut pending, || true));
        assert!(post_once(&mut pending, || panic!("duplicate message")));
        assert!(std::mem::take(&mut pending));
        assert!(!post_once(&mut pending, || false));
    }
}

pub fn folder_view2(s: &State) -> Option<IFolderView2> {
    s.view.as_ref().and_then(|v| v.cast::<IFolderView2>().ok())
}

pub fn apply_view_mode(s: &State) {
    if let Some(fv) = folder_view2(s) {
        let is_pc = s.pidl.as_ref().map(|p| p.is_my_computer()).unwrap_or(false);
        let mode = if is_pc { 6 } else { s.view_mode }; // FVM_TILE for This PC
        // Win11 metrics: details/list/small-icon rows use 16px icons;
        // the persisted size applies to icon view (and tiles/content
        // keep a mid size so capacity bars stay readable).
        let icon_size = match mode {
            1 => s.view_icon_size,
            6 | 8 => 48,
            _ => 16,
        };
        unsafe {
            // View-switch lag (field): re-applying the mode the
            // view already has still forces DefView to re-layout
            // and re-extract every icon at that size. Skip the
            // no-op switch; time the real one so PE logs show
            // where the stall lives (design reference: deferred /
            // off-UI-thread icon work; code is ours).
            let t0 = std::time::Instant::now();
            let mut cur0 = windows::Win32::UI::Shell::FOLDERVIEWMODE(0);
            let mut sz0 = 0;
            if fv.GetViewModeAndIconSize(&mut cur0, &mut sz0).is_ok() && cur0.0 == mode && sz0 == icon_size {
                crate::log(&format!("view-switch noop mode={mode} size={icon_size}"));
                return;
            }
            let r = fv.SetViewModeAndIconSize(windows::Win32::UI::Shell::FOLDERVIEWMODE(mode), icon_size);
            let hr = r.map(|_| 0).unwrap_or_else(|e| e.code().0);
            crate::log(&format!("view-switch mode={mode} size={icon_size} set_ms={} hr={hr}", t0.elapsed().as_millis()));
            // v0.7.15: erase the whole view after a mode switch;
            // without it the previous layout's icons/labels ghost
            // through in the no-DWM PE (field large-icons ghost).
            if !s.view_hwnd.is_null() {
                RedrawWindow(s.view_hwnd, null_mut(), null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN);
            }
            s.invalidate();
        }
    }
}

fn set_view_mode_choice(s: &mut State, mode: i32, icon_size: i32) {
    s.view_mode = mode;
    s.view_icon_size = icon_size;
    // Chrome paints the mode label from State. Recomputing selection
    // sizes here would synchronously query every selected item's PKEY_Size.
    unsafe { InvalidateRect(s.hwnd, &s.rc_status, 0) };
    // Async apply (field: view switch especially laggy): post to
    // ourselves so the menu closes and the current frame presents
    // first; coalesce rapid switches into one DefView re-layout.
    // SetViewModeAndIconSize itself must stay on the UI thread
    // (STA view), so this is deferred, not off-thread.
    let hwnd = s.hwnd;
    if !post_once(&mut s.view_apply_pending, || unsafe { PostMessageW(hwnd, crate::WM_FE_APPLY_VIEW, 0, 0) != 0 }) {
        // Queue exhausted: honour the choice on this same STA.
        persist_settings(s);
        apply_view_mode(s);
    }
}

/// Also called at teardown if WM_CLOSE beat the deferred apply.
pub fn flush_view_settings(s: &mut State) {
    if std::mem::take(&mut s.view_apply_pending) {
        persist_settings(s);
    }
}

/// WM_FE_APPLY_VIEW: apply the latest stored mode once.
pub fn on_apply_view(s: &mut State) {
    if s.view_apply_pending {
        flush_view_settings(s);
        apply_view_mode(s);
    }
}

pub fn set_sort(s: &mut State, field: i32, ascending: bool, mark_custom: bool) {
    s.sort_field = field;
    s.sort_asc = ascending;
    if mark_custom {
        s.sort_custom = true;
        s.refresh_gen = s.refresh_gen.wrapping_add(1);
    }
    if let Some(fv) = folder_view2(s) {
        let propkey = match field {
            1 => PKEY_DateModified,
            2 => PKEY_ItemTypeText,
            3 => PKEY_Size,
            _ => PKEY_ItemNameDisplay,
        };
        let col = SORTCOLUMN { propkey, direction: if ascending { SORT_ASCENDING } else { SORT_DESCENDING } };
        unsafe { let _ = fv.SetSortColumns(&[col]); }
    }
}

pub fn selection_count(s: &State) -> i32 {
    let n = folder_view2(s)
        .and_then(|fv| unsafe { fv.ItemCount(SVGIO_SELECTION).ok() })
        .unwrap_or(0);
    if n == 0 && !s.h_listview.is_null() {
        // same empty-selection race as selection_pidls
        let lv = unsafe { SendMessageW(s.h_listview, 0x1032, 0, 0) } as i32; // LVM_GETSELECTEDCOUNT
        if lv > 0 {
            return lv;
        }
    }
    n
}

/// Absolute PIDLs of the selection (caller owns them).
pub fn selection_pidls(s: &State) -> Vec<Pidl> {
    let mut out = Vec::new();
    if let Some(fv) = folder_view2(s) {
        unsafe {
            if let Ok(items) = fv.Items::<windows::Win32::UI::Shell::IShellItemArray>(SVGIO_SELECTION) {
                if let Ok(count) = items.GetCount() {
                    for i in 0..count {
                        if let Ok(item) = items.GetItemAt(i) {
                            let mut abs: *mut ITEMIDLIST = null_mut();
                            if SHGetIDListFromObject(item.as_raw(), &mut abs) == 0 {
                                if let Some(p) = Pidl::from_raw(abs) {
                                    out.push(p);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if out.is_empty() && !s.h_listview.is_null() {
        // Fallback (CI/503): IFolderView2 can report an empty
        // selection (status bar "0 items") while the listview
        // visibly has a selection - after navigation/refresh
        // races. The listview indices + IFolderView::Item are
        // the ground truth the user sees (same route as
        // open_item_index).
        if let Some(view) = &s.view {
            unsafe {
                use windows::core::Interface as _;
                if let Ok(fv1) = view.cast::<windows::Win32::UI::Shell::IFolderView>() {
                    let mut idx = SendMessageW(s.h_listview, LVM_GETNEXTITEM, -1isize as WPARAM, LVNI_SELECTED as LPARAM) as i32;
                    while idx >= 0 {
                        if let Ok(rel) = fv1.Item(idx) {
                            if let Some(folder) = &s.pidl {
                                if let Some(abs) = Pidl::from_raw(ILCombine(folder.as_ptr(), rel as *const ITEMIDLIST)) {
                                    out.push(abs);
                                }
                            }
                            windows_sys::Win32::System::Com::CoTaskMemFree(rel as *const c_void);
                        }
                        idx = SendMessageW(s.h_listview, LVM_GETNEXTITEM, idx as WPARAM, LVNI_SELECTED as LPARAM) as i32;
                    }
                    log(&format!("selection fallback lv={:p} count={} selcount={} n={}",
                        s.h_listview,
                        SendMessageW(s.h_listview, 0x1004, 0, 0),
                        SendMessageW(s.h_listview, 0x1032, 0, 0),
                        out.len()));
                }
            }
        }
    }
    out
}

pub fn display_name(folder: &IShellFolder, child: *const WITEMIDLIST) -> String {
    unsafe {
        let mut sr: windows::Win32::UI::Shell::Common::STRRET = std::mem::zeroed();
        if folder.GetDisplayNameOf(child, windows::Win32::UI::Shell::SHGDN_INFOLDER, &mut sr).is_err() {
            return String::new();
        }
        let mut buf = [0u16; 260];
        if windows::Win32::UI::Shell::StrRetToBufW(&mut sr, Some(child), &mut buf).is_err() {
            return String::new();
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&buf[..len])
    }
}

/// The parsing name of a child (the real file name with its
/// extension, regardless of the hide-extensions display setting).
/// Search matching uses it alongside the display name so wildcard
/// queries like "*.txt" work when extensions are hidden.
pub fn parsing_name(folder: &IShellFolder, child: *const WITEMIDLIST) -> String {
    unsafe {
        let mut sr: windows::Win32::UI::Shell::Common::STRRET = std::mem::zeroed();
        let flags = windows::Win32::UI::Shell::SHGDNF(windows::Win32::UI::Shell::SHGDN_FORPARSING.0 | windows::Win32::UI::Shell::SHGDN_INFOLDER.0);
        if folder.GetDisplayNameOf(child, flags, &mut sr).is_err() {
            return String::new();
        }
        let mut buf = [0u16; 260];
        if windows::Win32::UI::Shell::StrRetToBufW(&mut sr, Some(child), &mut buf).is_err() {
            return String::new();
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&buf[..len])
    }
}

pub fn invoke_verb(s: &mut State, verb: &str) {
    let Some(folder) = &s.folder else { return };
    let sel = selection_pidls(s);
    if sel.is_empty() { return; }
    unsafe {
        // relative child PIDLs for GetUIObjectOf
        let rel: Vec<*const WITEMIDLIST> = sel.iter().map(|p| ILFindLastID(p.as_ptr()) as *const WITEMIDLIST).collect();
        let cm: windows::Win32::UI::Shell::IContextMenu = match folder.GetUIObjectOf(WHWND(s.hwnd as *mut c_void), &rel, None) {
            Ok(cm) => cm,
            Err(_) => return,
        };
        let mut ici: windows::Win32::UI::Shell::CMINVOKECOMMANDINFOEX = std::mem::zeroed();
        ici.cbSize = std::mem::size_of::<windows::Win32::UI::Shell::CMINVOKECOMMANDINFOEX>() as u32;
        ici.fMask = 0x0000_4000; // CMIC_MASK_UNICODE
        ici.hwnd = WHWND(s.hwnd as *mut c_void);
        let mut averb: Vec<u8> = verb.bytes().collect();
        averb.push(0);
        ici.lpVerb = windows::core::PCSTR(averb.as_ptr());
        let wverb = wide(verb);
        ici.lpVerbW = windows::core::PCWSTR(wverb.as_ptr());
        ici.nShow = SW_SHOWNORMAL as i32;
        let r = cm.InvokeCommand(&ici as *const _ as *const _);
        log(&format!("invoke_verb verb='{verb}' hr={:?}", r.map(|_| 0).unwrap_or_else(|e| e.code().0)));
    }
    update_status(s);
    update_command_states(s);
}

pub fn do_paste(s: &mut State) {
    crate::fileops::do_paste(s);
}

pub fn do_rename(s: &mut State) {
    // Rename is a view verb: IFolderView2::DoRename starts the
    // label edit; InvokeCommand("rename") is a no-op (503 root
    // cause for right-click rename). Log the result and fall
    // back to SVSI_EDIT on the focused item.
    let Some(fv) = folder_view2(s) else {
        log("fileops rename: no folder view");
        return;
    };
    unsafe {
        let r = fv.DoRename();
        let failed = r.is_err();
        log(&format!("fileops rename DoRename hr={:?} sel={}", r.map(|_| 0).unwrap_or_else(|e| e.code().0), selection_count(s)));
        if failed {
            let item = crate::selected_item_index(s);
            if item >= 0 {
                let r2 = fv.SelectItem(item, (SVSI_SELECT.0 | SVSI_FOCUSED.0 | SVSI_ENSUREVISIBLE.0 | SVSI_EDIT.0) as u32);
                log(&format!("fileops rename SVSI_EDIT item={item} hr={:?}", r2.map(|_| 0).unwrap_or_else(|e| e.code().0)));
            }
        }
    }
}

pub fn do_properties(s: &mut State) {
    crate::fileops::do_properties(s);
}

// ---------------------------------------------------------------------------
// creation (new folder / shortcut / ShellNew)
// ---------------------------------------------------------------------------
fn unique_path(dir: &str, base: &str, ext: &str) -> String {
    let cand = format!("{dir}\\{base}{ext}");
    if !std::path::Path::new(&cand).exists() {
        return cand;
    }
    for i in 2..1000 {
        let c = format!("{dir}\\{base} ({i}){ext}");
        if !std::path::Path::new(&c).exists() {
            return c;
        }
    }
    cand
}

pub fn select_and_edit(s: &mut State, leaf: &str) -> bool {
    let Some(fv) = folder_view2(s) else { return false };
    let Some(folder) = &s.folder else { return false };
    unsafe {
        let total = fv.ItemCount(SVGIO_ALLVIEW).unwrap_or(0);
        crate::log(&format!("select_and_edit leaf={leaf} total={total}"));
        for i in 0..total {
            let Ok(child) = fv.Item(i) else { continue };
            let name = display_name(folder, child as *const WITEMIDLIST);
            windows_sys::Win32::System::Com::CoTaskMemFree(child as *const c_void);
            if name.eq_ignore_ascii_case(leaf) {
                let r1 = fv.SelectItem(i, (SVSI_SELECT.0 | SVSI_FOCUSED.0 | SVSI_ENSUREVISIBLE.0) as u32);
                let r2 = fv.DoRename();
                crate::log(&format!("select_and_edit found i={i} select={:?} rename={:?}", r1.map(|_| 0).unwrap_or_else(|e| e.code().0), r2.map(|_| 0).unwrap_or_else(|e| e.code().0)));
                return true;
            }
        }
    }
    false
}

pub fn find_new_folder_leaf(s: &State) -> Option<String> {
    let p = s.pidl.as_ref()?;
    let dir = p.file_path();
    if dir.is_empty() {
        return None;
    }
    let mut best: Option<(std::time::SystemTime, String)> = None;
    for e in std::fs::read_dir(&dir).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !(name.starts_with("新建文件夹") || name.starts_with("New folder")) {
            continue;
        }
        if !e.path().is_dir() {
            continue;
        }
        let mt = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if best.as_ref().map(|(t, _)| mt > *t).unwrap_or(true) {
            best = Some((mt, name));
        }
    }
    best.map(|(_, n)| n)
}

pub fn new_folder(s: &mut State) {
    let Some(p) = &s.pidl else { return };
    let dir = p.file_path();
    if dir.is_empty() { return; }
    let path = unique_path(&dir, "新建文件夹", "");
    crate::log(&format!("new_folder create {path}"));
    if let Err(e) = std::fs::create_dir(&path) {
        crate::log(&format!("new_folder create_dir failed: {e}"));
        return;
    }
    unsafe {
        SHChangeNotify(SHCNE_MKDIR as i32, SHCNF_PATH as u32, wide(&path).as_ptr() as *const c_void, null_mut());
    }
    if let Some(v) = &s.view { unsafe { let _ = v.Refresh(); } }
    let leaf = path.rsplit('\\').next().unwrap_or("").to_string();
    if !select_and_edit(s, &leaf) {
        // DefView may insert the new item asynchronously; retry on the
        // status timer until it appears.
        s.pending_rename = Some(leaf);
        s.status_tries = 0;
        unsafe { SetTimer(s.hwnd, 77, 200, None) };
    }
    update_status(s);
}

pub fn new_shortcut(s: &mut State) {
    let Some(p) = &s.pidl else { return };
    let dir = p.file_path();
    if dir.is_empty() { return; }
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let appwiz = format!("{sys}\\System32\\appwiz.cpl");
    if std::path::Path::new(&appwiz).exists() {
        let _ = std::process::Command::new("rundll32.exe")
            .arg(format!("appwiz.cpl,NewLinkHere {dir}"))
            .spawn();
        return;
    }
    // fallback: empty .lnk through IShellLink
    unsafe {
        use windows::core::Interface;
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER, IPersistFile};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        if let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) {
            let _ = link.SetPath(windows::core::PCWSTR(wide(&dir).as_ptr()));
            if let Ok(pf) = link.cast::<IPersistFile>() {
                let path = unique_path(&dir, "新建快捷方式", ".lnk");
                if pf.Save(windows::core::PCWSTR(wide(&path).as_ptr()), true).is_ok() {
                    SHChangeNotify(SHCNE_CREATE as i32, SHCNF_PATH as u32, wide(&path).as_ptr() as *const c_void, null_mut());
                    if let Some(v) = &s.view { unsafe { let _ = v.Refresh(); } }
                }
            }
        }
    }
    update_status(s);
}

pub struct ShellNewEntry {
    ext: String,
    display: String,
    has_null: bool,
    data: Vec<u8>,
    file_name: String,
    command: String,
}

fn reg_string(hk: HKEY, name: &str) -> Option<String> {
    unsafe {
        let mut buf = [0u16; 512];
        let mut size = (buf.len() * 2) as u32;
        let mut ty = 0u32;
        if RegQueryValueExW(hk, wide(name).as_ptr(), null_mut(), &mut ty, buf.as_mut_ptr() as *mut u8, &mut size) == 0 {
            let len = (size as usize / 2).saturating_sub(1);
            Some(String::from_utf16_lossy(&buf[..len.min(buf.len())]))
        } else {
            None
        }
    }
}

pub fn enumerate_shellnew() -> Vec<ShellNewEntry> {
    let mut out = Vec::new();
    unsafe {
        let mut hkcr: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CLASSES_ROOT, null_mut(), 0, KEY_READ, &mut hkcr) != 0 {
            return out;
        }
        let mut idx = 0u32;
        loop {
            let mut name = [0u16; 256];
            let mut name_len = 256u32;
            if RegEnumKeyExW(hkcr, idx, name.as_mut_ptr(), &mut name_len, null_mut(), null_mut(), null_mut(), null_mut()) != 0 {
                break;
            }
            idx += 1;
            let ext = String::from_utf16_lossy(&name[..name_len as usize]);
            if !ext.starts_with('.') { continue; }
            let mut hsn: HKEY = null_mut();
            if RegOpenKeyExW(hkcr, wide(&format!("{ext}\\ShellNew")).as_ptr(), 0, KEY_READ, &mut hsn) != 0 {
                continue;
            }
            let mut e = ShellNewEntry { ext: ext.clone(), display: String::new(), has_null: false, data: Vec::new(), file_name: String::new(), command: String::new() };
            let mut ty = 0u32;
            let mut size = 0u32;
            if RegQueryValueExW(hsn, wide("NullFile").as_ptr(), null_mut(), &mut ty, null_mut(), &mut size) == 0 {
                e.has_null = true;
            }
            if let Some(v) = reg_string(hsn, "FileName") { e.file_name = v; }
            if let Some(v) = reg_string(hsn, "Command") { e.command = v; }
            let mut dsize = 0u32;
            if RegQueryValueExW(hsn, wide("Data").as_ptr(), null_mut(), &mut ty, null_mut(), &mut dsize) == 0 && dsize > 0 {
                e.data = vec![0u8; dsize as usize];
                let _ = RegQueryValueExW(hsn, wide("Data").as_ptr(), null_mut(), &mut ty, e.data.as_mut_ptr(), &mut dsize);
            }
            RegCloseKey(hsn);
            if !e.has_null && e.file_name.is_empty() && e.command.is_empty() && e.data.is_empty() {
                continue;
            }
            if let Some(progid) = reg_string(hkcr, &ext) {
                if let Some(disp) = reg_string(hkcr, &progid) {
                    if !disp.is_empty() { e.display = disp; }
                }
            }
            if e.display.is_empty() {
                e.display = format!("{} 文件", &ext[1..]);
            }
            out.push(e);
            if out.len() >= 24 { break; }
        }
        RegCloseKey(hkcr);
    }
    out
}

pub fn do_shellnew(s: &mut State, index: usize) {
    let entries = enumerate_shellnew();
    let Some(e) = entries.get(index) else { return };
    let Some(p) = &s.pidl else { return };
    let dir = p.file_path();
    if dir.is_empty() { return; }
    let path = unique_path(&dir, &format!("新建 {}", e.display), &e.ext);
    let mut ok = false;
    if !e.command.is_empty() {
        let cmd = e.command.replace("%1", &path);
        ok = std::process::Command::new("cmd.exe").args(["/C", &cmd]).current_dir(&dir).spawn().is_ok();
    } else if !e.file_name.is_empty() {
        let win = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        let tmpl = if std::path::Path::new(&e.file_name).exists() {
            e.file_name.clone()
        } else {
            format!("{win}\\ShellNew\\{}", e.file_name)
        };
        ok = std::fs::copy(&tmpl, &path).is_ok();
    } else {
        ok = std::fs::write(&path, &e.data).is_ok();
    }
    if ok {
        unsafe {
            SHChangeNotify(SHCNE_CREATE as i32, SHCNF_PATH as u32, wide(&path).as_ptr() as *const c_void, null_mut());
        }
        if let Some(v) = &s.view { unsafe { let _ = v.Refresh(); } }
    }
    update_status(s);
}

// ---------------------------------------------------------------------------
// search filter
// ---------------------------------------------------------------------------
pub const TIMER_SEARCH: usize = 79;

pub fn apply_search_filter(s: &mut State) {
    // Keep the committed filter stable while the user types. Empty changes
    // (including Esc) cancel any pending input and take effect immediately.
    let mut buf = [0u16; 256];
    let len = unsafe {
        KillTimer(s.hwnd, TIMER_SEARCH);
        GetWindowTextW(s.h_search_edit, buf.as_mut_ptr(), buf.len() as i32)
    };
    let query = String::from_utf16_lossy(&buf[..len as usize]);
    if query == s.search_text { return; }
    s.search_text = query;
    s.refresh_gen = s.refresh_gen.wrapping_add(1);
    // Filtering itself happens in ICommDlgBrowser::IncludeObject
    // (browser.rs) against s.search_text; a refresh re-enumerates.
    if let Some(v) = &s.view {
        unsafe { let _ = v.Refresh(); }
        if std::env::var_os("MICPE_TEST_PAINT").is_some() {
            crate::log(&format!("search-refresh pid={} empty={}", std::process::id(), s.search_text.is_empty()));
        }
    }
    update_status(s);
}

pub fn clear_search(s: &mut State) {
    // A single-line edit sends EN_CHANGE synchronously for WM_SETTEXT.
    unsafe {
        if !s.h_search_edit.is_null() {
            SetWindowTextW(s.h_search_edit, wide("").as_ptr());
        }
    }
}

// ---------------------------------------------------------------------------
// address edit
// ---------------------------------------------------------------------------
pub fn begin_address_edit(s: &mut State) {
    if s.addr_editing || s.h_addr_edit.is_null() { return; }
    s.addr_editing = true;
    let mut path = s.pidl.as_ref().map(|p| p.name(SIGDN_DESKTOPABSOLUTEPARSING)).unwrap_or_default();
    if path.is_empty() || path.starts_with("::{") {
        path = s.pidl.as_ref().map(|p| p.file_path()).unwrap_or_default();
    }
    if path.is_empty() {
        path = s.title.clone();
    }
    unsafe {
        SetWindowTextW(s.h_addr_edit, wide(&path).as_ptr());
        chrome::layout(s);
        ShowWindow(s.h_addr_edit, SW_SHOW);
        SetFocus(s.h_addr_edit);
        SendMessageW(s.h_addr_edit, EM_SETSEL, 0, -1);
    }
    s.invalidate();
}

pub fn end_address_edit(s: &mut State, commit: bool) {
    if !s.addr_editing { return; }
    s.addr_editing = false;
    let mut buf = [0u16; 520];
    unsafe {
        GetWindowTextW(s.h_addr_edit, buf.as_mut_ptr(), 520);
        ShowWindow(s.h_addr_edit, SW_HIDE);
    }
    s.invalidate();
    if commit {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        let text = String::from_utf16_lossy(&buf[..len]);
        if !text.is_empty() {
            match crate::pidl_from_parsing(&text) {
                Some(p) => browser::navigate(s, p, true),
                None => unsafe {
                    MessageBoxW(s.hwnd, wide("无法找到该路径。").as_ptr(), wide("文件资源管理器").as_ptr(), MB_OK | MB_ICONWARNING);
                    0
                },
            };
        }
    }
    unsafe {
        if !s.view_hwnd.is_null() { SetFocus(s.view_hwnd); }
    }
}

// ---------------------------------------------------------------------------
// title / status / command states
// ---------------------------------------------------------------------------
pub fn update_title(s: &mut State) {
    if let Some(p) = &s.pidl {
        // v0.7.1: This PC / Recycle Bin / Network keep the Chinese
        // title on any image language (own UI surface).
        let t = p.own_name().map(str::to_string).unwrap_or_else(|| p.name(SIGDN_NORMALDISPLAY));
        if !t.is_empty() {
            s.title = t;
            unsafe {
                let ok = SetWindowTextW(s.hwnd, wide(&s.title).as_ptr());
                let mut buf = [0u16; 128];
                let n = GetWindowTextW(s.hwnd, buf.as_mut_ptr(), 128);
                let back = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
                crate::log(&format!("update_title set ok={ok} readback='{back}' hwnd={:p}", s.hwnd));
            }
        }
    }
    unsafe {
        // v0.7.1: the search cue is self-drawn in edit_proc (no v6
        // manifest here); repaint it for the new folder name
        if !s.h_search_edit.is_null() {
            InvalidateRect(s.h_search_edit, null_mut(), 1);
        }
    }
}

fn fmt_size(size: u64) -> String {
    const UNITS: [&str; 5] = ["字节", "KB", "MB", "GB", "TB"];
    let mut v = size as f64;
    let mut u = 0;
    while v >= 1024.0 && u < 4 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{size} 字节")
    } else if v >= 100.0 {
        format!("{v:.0} {}", UNITS[u])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

pub fn update_status(s: &mut State) {
    if s.h_status.is_null() { return; }
    let Some(fv) = folder_view2(s) else {
        unsafe { SetWindowTextW(s.h_status, wide("").as_ptr()) };
        return;
    };
    let (total, sel) = unsafe {
        (fv.ItemCount(SVGIO_ALLVIEW).unwrap_or(0), fv.ItemCount(SVGIO_SELECTION).unwrap_or(0))
    };
    let mut text = format!("{total} 个项目");
    if sel > 32 {
        // Ctrl+A must not synchronously open a property store for every file.
        text = format!("{total} 个项目    已选择 {sel} 个项目");
    } else if sel > 0 {
        let mut size: u64 = 0;
        for p in selection_pidls(s) {
            unsafe {
                if let Ok(item2) = windows::Win32::UI::Shell::SHCreateItemFromIDList::<IShellItem2>(p.as_ptr() as *const WITEMIDLIST) {
                    if let Ok(sz) = item2.GetUInt64(&PKEY_Size) {
                        size += sz;
                    }
                }
            }
        }
        text = format!("{total} 个项目    已选择 {sel} 个项目 {}", fmt_size(size));
    }
    unsafe { SetWindowTextW(s.h_status, wide(&text).as_ptr()) };
}

pub fn update_command_states(s: &mut State) {
    let sel = selection_count(s);
    let can_paste = unsafe {
        IsClipboardFormatAvailable(RegisterClipboardFormatW(wide("Shell IDList Array").as_ptr())) != 0
            || IsClipboardFormatAvailable(CF_HDROP as u32) != 0
    };
    let can_new = s.pidl.as_ref().map(|p| !p.file_path().is_empty()).unwrap_or(false);
    for b in &mut s.cmd_btns {
        b.enabled = match b.id {
            chrome::FEC_NEW => can_new,
            chrome::FEC_CUT | chrome::FEC_COPY | chrome::FEC_DELETE => sel > 0,
            chrome::FEC_RENAME => sel == 1,
            chrome::FEC_PASTE => can_paste && can_new,
            _ => true,
        };
    }
}

// ---------------------------------------------------------------------------
// navigation pane + breadcrumbs
// ---------------------------------------------------------------------------
fn known_folder(rfid: &windows::core::GUID, csidl: i32) -> Option<Pidl> {
    unsafe {
        let mut p: *mut ITEMIDLIST = null_mut();
        if SHGetKnownFolderIDList(std::ptr::from_ref(rfid) as *const _, 0, null_mut(), &mut p) == 0 && !p.is_null() {
            return Pidl::from_raw(p);
        }
        if csidl >= 0 && SHGetSpecialFolderLocation(null_mut(), csidl, &mut p) == 0 {
            return Pidl::from_raw(p);
        }
        None
    }
}

fn bind_folder(p: &Pidl) -> Option<IShellFolder> {
    unsafe {
        let desktop = windows::Win32::UI::Shell::SHGetDesktopFolder().ok()?;
        if p.size() <= 2 {
            return Some(desktop);
        }
        desktop.BindToObject::<_, IShellFolder>(p.as_ptr() as *const WITEMIDLIST, None).ok()
    }
}

/// Drive children for the This PC nav entry, enumerated off the
/// UI thread (v0.7.8): GetLogicalDrives is instant, but volume
/// label lookups can block on dead network drives — the worker
/// absorbs that, the UI never waits. Results land in
/// nav_drives_slot; WM_FE_NAVDRIVES (generation in wParam)
/// triggers on_nav_drives.
fn spawn_nav_drives(s: &mut State) {
    s.nav_drives_gen += 1;
    s.nav_drives_pending = true;
    let generation = s.nav_drives_gen;
    let slot = s.nav_drives_slot.clone();
    let hwnd_bits = s.hwnd as usize;
    crate::log(&format!("nav-drives enumerate start gen={generation}"));
    std::thread::spawn(move || unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        let mut out: Vec<(String, String)> = Vec::new();
        let drives = windows_sys::Win32::Storage::FileSystem::GetLogicalDrives();
        for i in 0..26u32 {
            if drives & (1u32 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            let root = format!("{letter}:\\");
            if let Some(p) = crate::pidl_from_parsing(&root) {
                let name = p.name(SIGDN_NORMALDISPLAY);
                let name = if name.is_empty() { format!("本地磁盘 ({letter}:)") } else { name };
                out.push((name, p.to_hex()));
            }
        }
        crate::log(&format!("nav-drives enumerate done gen={generation} drives={}", out.len()));
        if let Ok(mut g) = slot.lock() {
            *g = out;
        }
        PostMessageW(hwnd_bits as HWND, crate::WM_FE_NAVDRIVES, generation as WPARAM, 0);
        windows::Win32::System::Com::CoUninitialize();
    });
}

pub fn on_nav_drives(s: &mut State, generation: u64) {
    if generation != s.nav_drives_gen {
        crate::log(&format!("nav-drives stale gen={generation} current={}", s.nav_drives_gen));
        return;
    }
    s.nav_drives_pending = false;
    s.nav_drives_done = true;
    if let Ok(mut g) = s.nav_drives_slot.lock() {
        s.nav_drive_entries = std::mem::take(&mut *g);
    }
    crate::log(&format!("nav-drives applied gen={generation} drives={}", s.nav_drive_entries.len()));
    rebuild_nav(s);
    chrome::layout(s);
    s.invalidate();
}

/// Drive add/remove: forget the cached drive children so the
/// next rebuild re-enumerates (asynchronously).
pub fn invalidate_nav_drives(s: &mut State) {
    s.nav_drives_done = false;
    s.nav_drive_entries.clear();
}

pub fn rebuild_nav(s: &mut State) {
    let pc_expanded = s.nav.iter().any(|it| it.icon == chrome::G_THISPC && !it.is_drive && it.expanded);
    s.nav.clear();
    let mut add = |s: &mut State, name: &str, icon: i32, pidl: Option<Pidl>, expandable: bool, is_drive: bool| {
        // v0.7.8: enabled = a PIDL exists. Binding every nav
        // folder synchronously (the old pidl_binds) put shell
        // folder-object creation on the startup path; a click on
        // an unbindable entry now logs its navigation failure.
        let enabled = pidl.is_some();
        s.nav.push(NavItem { name: name.to_string(), icon, pidl, expandable, expanded: false, is_drive, enabled, header: false, separator: false, pinned: false });
    };
    // v0.7.12 nav grouping (reference/Win11 design): home group,
    // collapsible quick-access group with pinned rows, then
    // This PC. Grouping is presentation only; every
    // row still navigates through the same PIDL chain.
    // Home (falls back to the profile folder when the Quick
    // Access folder object does not bind at all)
    let mut qa = crate::pidl_from_parsing("shell:Quick Access");
    let qa_binds = qa.as_ref().map(|p| bind_folder(p).is_some()).unwrap_or(false);
    if !qa_binds {
        qa = known_folder(&windows::Win32::UI::Shell::FOLDERID_Profile, CSIDL_PROFILE as i32);
    }
    add(s, "主文件夹", chrome::G_HOME, qa, false, false);
    add(s, "图库", chrome::G_GALLERY, crate::pidl_from_parsing("shell:Libraries"), false, false);
    add(s, "回收站", chrome::G_RECYCLE, crate::pidl_from_parsing("::{645FF040-5081-101B-9F08-00AA002F954E}"), false, false);
    s.nav.push(NavItem { name: String::new(), icon: 0, pidl: None, expandable: false, expanded: false, is_drive: false, enabled: false, header: false, separator: true, pinned: false });
    s.nav.push(NavItem { name: "快速访问".to_string(), icon: chrome::G_PIN, pidl: None, expandable: true, expanded: s.qa_expanded, is_drive: false, enabled: true, header: true, separator: false, pinned: false });
    if s.qa_expanded {
        let pinned: [(&str, i32, Option<Pidl>); 6] = [
            ("桌面", chrome::G_DESKTOP, known_folder(&windows::Win32::UI::Shell::FOLDERID_Desktop, CSIDL_DESKTOPDIRECTORY as i32)),
            ("下载", chrome::G_DOWNLOAD, known_folder(&windows::Win32::UI::Shell::FOLDERID_Downloads, -1)),
            ("文档", chrome::G_DOC, known_folder(&windows::Win32::UI::Shell::FOLDERID_Documents, CSIDL_PERSONAL as i32)),
            ("图片", chrome::G_PICTURE, known_folder(&windows::Win32::UI::Shell::FOLDERID_Pictures, CSIDL_MYPICTURES as i32)),
            ("音乐", chrome::G_MUSIC, known_folder(&windows::Win32::UI::Shell::FOLDERID_Music, CSIDL_MYMUSIC as i32)),
            ("视频", chrome::G_VIDEO, known_folder(&windows::Win32::UI::Shell::FOLDERID_Videos, CSIDL_MYVIDEO as i32)),
        ];
        for (name, icon, pidl) in pinned {
            let enabled = pidl.is_some();
            s.nav.push(NavItem { name: name.to_string(), icon, pidl, expandable: false, expanded: false, is_drive: false, enabled, header: false, separator: false, pinned: true });
        }
    }
    s.nav.push(NavItem { name: String::new(), icon: 0, pidl: None, expandable: false, expanded: false, is_drive: false, enabled: false, header: false, separator: true, pinned: false });
    let pc = crate::pidl_from_parsing("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}");
    add(s, "此电脑", chrome::G_THISPC, pc.as_ref().and_then(|p| p.clone_pidl()), true, false);
    if let Some(last) = s.nav.last_mut() {
        last.expanded = pc_expanded;
    }
    if pc_expanded {
        // v0.7.8: drive children come from the async enumeration
        // (spawn_nav_drives) — never a synchronous EnumObjects +
        // GetAttributesOf walk on the UI thread (drive attribute
        // queries are the This PC stall suspect).
        for (name, hex) in s.nav_drive_entries.clone() {
            if let Some(p) = Pidl::from_hex(&hex) {
                add(s, &name, chrome::G_DRIVE, Some(p), false, true);
            }
        }
        if !s.nav_drives_done && !s.nav_drives_pending {
            spawn_nav_drives(s);
        }
    }
    // v0.7.14: no Network nav entry - PE has no network-sharing
    // surface (user instruction 2026-12-25).
    sync_nav_selection(s);
    // Nav row inventory for CI identity assertions (v0.7.14):
    // logged once per distinct row set, not per rebuild.
    {
        static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
        let names = s.nav.iter().filter(|it| !it.name.is_empty())
            .map(|it| it.name.as_str()).collect::<Vec<_>>().join("/");
        if let Ok(mut last) = LAST.lock() {
            if *last != names {
                crate::log(&format!("nav rows={names}"));
                *last = names;
            }
        }
    }
}

pub fn sync_nav_selection(s: &mut State) {
    s.nav_sel = -1;
    let Some(cur) = &s.pidl else { return };
    let mut best_len = -1i32;
    for (i, it) in s.nav.iter().enumerate() {
        let Some(p) = &it.pidl else { continue };
        unsafe {
            if ILIsEqual(p.as_ptr(), cur.as_ptr()) != 0 {
                s.nav_sel = i as i32;
                return;
            }
            if it.is_drive {
                let nav_size = p.size();
                if cur.size() >= nav_size && nav_size >= 2 {
                    let a = std::slice::from_raw_parts(p.as_ptr() as *const u8, nav_size - 2);
                    let b = std::slice::from_raw_parts(cur.as_ptr() as *const u8, nav_size - 2);
                    if a == b && nav_size as i32 > best_len {
                        best_len = nav_size as i32;
                        s.nav_sel = i as i32;
                    }
                }
            }
        }
    }
}

pub fn rebuild_crumbs(s: &mut State) {
    s.crumbs.clear();
    let Some(pidl) = &s.pidl else { return };
    unsafe {
        let mut offsets = Vec::new();
        let mut p = pidl.as_ptr();
        while !p.is_null() && (*p).mkid.cb != 0 {
            offsets.push((*p).mkid.cb as usize);
            p = ILGetNext(p);
        }
        if offsets.is_empty() {
            if let Some(c) = pidl.clone_pidl() {
                s.crumbs.push(Crumb { name: "桌面".to_string(), pidl: c });
            }
            return;
        }
        let mut total = 0usize;
        for off in offsets {
            total += off;
            let mem = CoTaskMemAlloc(total + 2) as *mut u8;
            if mem.is_null() { break; }
            std::ptr::copy_nonoverlapping(pidl.as_ptr() as *const u8, mem, total);
            *(mem.add(total) as *mut u16) = 0;
            if let Some(prefix) = Pidl::from_raw(mem as *mut ITEMIDLIST) {
                // v0.7.1: well-known folders keep our Chinese segment
                // name on any image language; the rest is system data
                // (folder names, drive volume labels).
                let mut name = prefix.own_name().map(str::to_string).unwrap_or_else(|| prefix.name(SIGDN_PARENTRELATIVEFORUI));
                if name.is_empty() {
                    name = prefix.name(SIGDN_NORMALDISPLAY);
                }
                s.crumbs.push(Crumb { name, pidl: prefix });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// menus
// ---------------------------------------------------------------------------
pub fn show_new_menu(s: &mut State) {
    let entries = enumerate_shellnew();
    let mut items = vec![
        MenuItem::new(FEC_NEW_FOLDER, "文件夹", chrome::G_FOLDER),
        MenuItem::new(FEC_NEW_SHORTCUT, "快捷方式", chrome::G_SHORTCUT),
    ];
    if !entries.is_empty() {
        items.push(MenuItem::sep());
        for (i, e) in entries.iter().enumerate() {
            items.push(MenuItem::new(FEC_NEW_SHELLNEW_BASE + i as i32, &e.display, chrome::G_FILE));
        }
    }
    let (sel, _) = chrome::show_menu(s, items, chrome::btn_rect(s, chrome::FEC_NEW));
    if sel == FEC_NEW_FOLDER {
        new_folder(s);
    } else if sel == FEC_NEW_SHORTCUT {
        new_shortcut(s);
    } else if sel >= FEC_NEW_SHELLNEW_BASE {
        do_shellnew(s, (sel - FEC_NEW_SHELLNEW_BASE) as usize);
    }
}

pub fn show_sort_menu(s: &mut State) {
    let fields = [(FEC_SORT_NAME, "名称"), (FEC_SORT_DATE, "修改日期"), (FEC_SORT_TYPE, "类型"), (FEC_SORT_SIZE, "大小")];
    let mut items = Vec::new();
    for (i, (id, name)) in fields.iter().enumerate() {
        let mut it = MenuItem::new(*id, name, 0);
        it.checked = s.sort_custom && s.sort_field == i as i32;
        items.push(it);
    }
    items.push(MenuItem::sep());
    let mut asc = MenuItem::new(FEC_SORT_ASC, "递增", 0);
    asc.checked = s.sort_asc;
    let mut desc = MenuItem::new(FEC_SORT_DESC, "递减", 0);
    desc.checked = !s.sort_asc;
    items.push(asc);
    items.push(desc);
    let (sel, _) = chrome::show_menu(s, items, chrome::btn_rect(s, chrome::FEC_SORT));
    if (FEC_SORT_NAME..=FEC_SORT_SIZE).contains(&sel) {
        set_sort(s, sel - FEC_SORT_NAME, s.sort_asc, true);
    } else if sel == FEC_SORT_ASC {
        set_sort(s, s.sort_field, true, true);
    } else if sel == FEC_SORT_DESC {
        set_sort(s, s.sort_field, false, true);
    }
}

pub fn show_view_menu(s: &mut State) {
    // FVM_ICON=1, FVM_SMALLICON=2, FVM_LIST=3, FVM_DETAILS=4, FVM_TILE=6, FVM_CONTENT=8
    let views: [(&str, i32, i32); 8] = [
        ("超大图标", 1, 256),
        ("大图标", 1, 96),
        ("中图标", 1, 48),
        ("小图标", 2, 16),
        ("列表", 3, 16),
        ("详细信息", 4, 16),
        ("平铺", 6, 48),
        ("内容", 8, 48),
    ];
    let mut items = Vec::new();
    for (i, (name, mode, size)) in views.iter().enumerate() {
        let mut it = MenuItem::new(FEC_VIEW_BASE + i as i32, name, 0);
        it.checked = s.view_mode == *mode && (*mode != 1 || s.view_icon_size == *size);
        items.push(it);
    }
    items.push(MenuItem::sep());
    let mut nav = MenuItem::new(FEC_VIEW_NAVPANE, "导航窗格", 0);
    nav.checked = s.nav_visible;
    items.push(nav);
    let (sel, _) = chrome::show_menu(s, items, chrome::btn_rect(s, chrome::FEC_VIEW));
    if (FEC_VIEW_BASE..FEC_VIEW_BASE + 8).contains(&sel) {
        let (_, mode, size) = views[(sel - FEC_VIEW_BASE) as usize];
        set_view_mode_choice(s, mode, size);
    } else if sel == FEC_VIEW_NAVPANE {
        s.nav_visible = !s.nav_visible;
        persist_settings(s);
        chrome::layout(s);
        s.invalidate();
    }
}

pub fn show_more_menu(s: &mut State) {
    let items = vec![
        MenuItem::new(FEC_MORE_PROPS, "属性", chrome::G_PROPS),
        MenuItem::new(FEC_MORE_SELECTALL, "全选", 0),
        MenuItem::new(FEC_MORE_INVERT, "反选", 0),
    ];
    let (sel, _) = chrome::show_menu(s, items, chrome::btn_rect(s, chrome::FEC_MORE));
    match sel {
        FEC_MORE_PROPS => do_properties(s),
        FEC_MORE_SELECTALL => {
            if let Some(fv) = folder_view2(s) {
                unsafe {
                    let total = fv.ItemCount(SVGIO_ALLVIEW).unwrap_or(0);
                    for i in 0..total {
                        let _ = fv.SelectItem(i, SVSI_SELECT.0 as u32);
                    }
                }
            }
            update_command_states(s);
            update_status(s);
            s.invalidate();
        }
        FEC_MORE_INVERT => {
            if let Some(fv) = folder_view2(s) {
                unsafe {
                    let total = fv.ItemCount(SVGIO_ALLVIEW).unwrap_or(0);
                    for i in 0..total {
                        let state = if s.h_listview.is_null() { 0 } else { SendMessageW(s.h_listview, LVM_GETITEMSTATE, i as WPARAM, LVIS_SELECTED as LPARAM) };
                        let _ = fv.SelectItem(i, if state & LVIS_SELECTED as isize != 0 { windows::Win32::UI::Shell::SVSI_DESELECT.0 as u32 } else { SVSI_SELECT.0 as u32 });
                    }
                }
            }
            update_command_states(s);
            update_status(s);
            s.invalidate();
        }
        _ => {}
    }
}

pub fn show_crumb_menu(s: &mut State, crumb_index: i32) {
    if crumb_index < 0 || crumb_index as usize >= s.crumbs.len() { return; }
    let base = match s.crumbs[crumb_index as usize].pidl.clone_pidl() {
        Some(p) => p,
        None => return,
    };
    let mut items = Vec::new();
    unsafe {
        if let Some(folder) = bind_folder(&base) {
            let mut en: Option<windows::Win32::UI::Shell::IEnumIDList> = None;
            if folder.EnumObjects(WHWND(s.hwnd as *mut c_void), 0x20, &mut en).is_ok() {
                let en = en.unwrap();
                let mut id = 2000;
                loop {
                    let mut arr: [*mut WITEMIDLIST; 1] = [null_mut()];
                    let hr = en.Next(&mut arr, None);
                    let child = arr[0];
                    if hr.is_err() || child.is_null() {
                        break;
                    }
                    let abs = ILCombine(base.as_ptr(), child as *mut ITEMIDLIST);
                    let name = display_name(&folder, child);
                    if let Some(p) = Pidl::from_raw(abs) {
                        if !name.is_empty() {
                            let mut it = MenuItem::new(id, &name, chrome::G_FOLDER);
                            it.pidl = Some(p);
                            items.push(it);
                            id += 1;
                        }
                    }
                    windows_sys::Win32::System::Com::CoTaskMemFree(child as *const c_void);
                    if items.len() >= 60 { break; }
                }
            }
        }
    }
    if items.is_empty() { return; }
    let rect_idx = crumb_index as usize - s.crumb_overflow;
    let anchor = if rect_idx < s.crumb_chevrons.len() { s.crumb_chevrons[rect_idx] } else { s.rc_crumb_bar };
    let (sel, items) = chrome::show_menu(s, items, anchor);
    for it in items {
        if it.id == sel {
            if let Some(p) = it.pidl {
                browser::navigate(s, p, true);
                return;
            }
        }
    }
}

pub fn show_crumb_overflow_menu(s: &mut State) {
    let mut items = Vec::new();
    for i in 0..s.crumb_overflow.min(s.crumbs.len()) {
        items.push(MenuItem::new(3000 + i as i32, &s.crumbs[i].name.clone(), chrome::G_FOLDER));
    }
    let (sel, _) = chrome::show_menu(s, items, s.rc_crumb_overflow);
    if sel >= 3000 && ((sel - 3000) as usize) < s.crumbs.len() {
        if let Some(p) = s.crumbs[(sel - 3000) as usize].pidl.clone_pidl() {
            browser::navigate(s, p, true);
        }
    }
}

use windows::core::Interface as _;
