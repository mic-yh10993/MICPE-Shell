//! Self-implemented file operations (503 field failure: right-click
//! rename/delete/etc. could not complete in the PE).
//!
//! Root cause class, same as the v0.7.8 open chain and the icon
//! chain: the shell32 IContextMenu verb route depends on machinery
//! that does not exist in the SYSTEM-session PE (user token,
//! recycle-bin service, confirmation/conflict/progress surfaces).
//! "rename" is worse: it is a *view* verb — InvokeCommand on it is
//! a no-op everywhere, the view must start the label edit itself
//! (the context menu never intercepted it, and the desktop core's
//! verb check compared against the un-offset menu id, so it never
//! matched either).
//!
//! So every file verb is implemented here, token-free, with only
//! kernel32/user32 primitives: clipboard CF_HDROP + Preferred
//! DropEffect for copy/cut, our own paste (conflict dialog,
//! progress surface), our own delete (confirmation, $I/$R recycle
//! pair written directly, permanent fallback when the recycle
//! folder is unavailable), our own undo stack, and our own
//! properties surface. Nothing here calls InvokeCommand, the
//! shell copy engine, or SHFileOperation. GPL-3.0-or-later.

use std::cell::RefCell;
use std::ffi::c_void;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::{GetStockObject, UpdateWindow, COLOR_WINDOW, DEFAULT_GUI_FONT};
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Ole::CF_HDROP;
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{commands, log, wide, State};

// ---------------------------------------------------------------------------
// undo stack (per window thread; one file window per process)
// ---------------------------------------------------------------------------
#[derive(Clone)]
enum UndoOp {
    /// cut+paste / rename: (from, to) pairs, move back to->from.
    Move(Vec<(String, String)>),
    /// copy+paste: created paths, delete them.
    Copy(Vec<String>),
    /// recycle delete: (original, $R path, $I path).
    Recycle(Vec<(String, String, String)>),
}

thread_local! {
    static UNDO: RefCell<Vec<UndoOp>> = const { RefCell::new(Vec::new()) };
    /// Internal clipboard fallback: used when the system clipboard
    /// cannot be opened/set (and as the paste source then).
    static INTERNAL_CLIP: RefCell<Option<(Vec<String>, bool)>> = const { RefCell::new(None) };
}

fn push_undo(op: UndoOp) {
    UNDO.with(|u| {
        let mut u = u.borrow_mut();
        u.push(op);
        if u.len() > 32 {
            u.remove(0);
        }
        log(&format!("fileops undo-stack depth={}", u.len()));
    });
}

pub fn undo_depth() -> usize {
    UNDO.with(|u| u.borrow().len())
}

/// Record a label-edit rename for undo (called from the view
/// notify intercept; existence is re-checked at undo time).
pub fn note_rename(old: &str, new: &str) {
    if old != new {
        log(&format!("fileops rename-note old='{old}' new='{new}'"));
        push_undo(UndoOp::Move(vec![(old.to_string(), new.to_string())]));
    }
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------
pub fn selection_paths(s: &State) -> Vec<String> {
    commands::selection_pidls(s)
        .iter()
        .map(|p| p.file_path())
        .filter(|p| !p.is_empty())
        .collect()
}

fn refresh(s: &mut State) {
    if let Some(v) = &s.view {
        unsafe {
            let _ = v.Refresh();
        }
    }
    commands::update_status(s);
    commands::update_command_states(s);
    s.invalidate();
}

fn notify_path(path: &str, event: i32) {
    unsafe {
        SHChangeNotify(event, SHCNF_PATH as u32, wide(path).as_ptr() as *const c_void, null_mut());
    }
}

fn msg_box(s: &State, text: &str, title: &str, flags: u32) -> i32 {
    unsafe { MessageBoxW(s.hwnd, wide(text).as_ptr(), wide(title).as_ptr(), flags) }
}

fn leaf(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

fn dir_size(p: &Path, budget: &mut u64) -> u64 {
    let mut total = 0u64;
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            let ep = e.path();
            if ep.is_dir() {
                total += dir_size(&ep, budget);
            } else if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

fn path_size(p: &Path) -> u64 {
    if p.is_dir() {
        let mut budget = 20000u64;
        dir_size(p, &mut budget)
    } else {
        std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
    }
}

fn remove_path(p: &Path) -> std::io::Result<()> {
    if p.is_dir() && !p.is_symlink() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

// ---------------------------------------------------------------------------
// clipboard copy/cut
// ---------------------------------------------------------------------------
fn set_clipboard(s: &State, paths: &[String], cut: bool) -> bool {
    unsafe {
        // DROPFILES + double-NUL UTF-16 path list
        let mut payload: Vec<u16> = Vec::new();
        for p in paths {
            payload.extend(p.encode_utf16());
            payload.push(0);
        }
        payload.push(0);
        let hdr = 20usize; // sizeof(DROPFILES)
        let bytes = hdr + payload.len() * 2;
        let hdrop = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if hdrop.is_null() {
            return false;
        }
        let mem = GlobalLock(hdrop) as *mut u8;
        if mem.is_null() {
            GlobalFree(hdrop);
            return false;
        }
        std::ptr::write_bytes(mem, 0, bytes);
        *(mem as *mut u32) = hdr as u32; // pFiles
        *(mem.add(16) as *mut i32) = 1; // fWide
        std::ptr::copy_nonoverlapping(payload.as_ptr(), mem.add(hdr) as *mut u16, payload.len());
        GlobalUnlock(hdrop);

        let heff = GlobalAlloc(GMEM_MOVEABLE, 4);
        if !heff.is_null() {
            let m = GlobalLock(heff) as *mut u32;
            if !m.is_null() {
                *m = if cut { 2 } else { 1 }; // DROPEFFECT_MOVE / COPY
                GlobalUnlock(heff);
            }
        }

        if OpenClipboard(s.hwnd) == 0 {
            GlobalFree(hdrop);
            if !heff.is_null() {
                GlobalFree(heff);
            }
            log("fileops clipboard open failed");
            return false;
        }
        EmptyClipboard();
        let ok = !SetClipboardData(CF_HDROP as u32, hdrop).is_null();
        if ok {
            let fmt = RegisterClipboardFormatW(wide("Preferred DropEffect").as_ptr());
            if fmt != 0 && !heff.is_null() {
                if SetClipboardData(fmt, heff).is_null() {
                    GlobalFree(heff);
                }
            } else if !heff.is_null() {
                GlobalFree(heff);
            }
        } else {
            GlobalFree(hdrop);
            if !heff.is_null() {
                GlobalFree(heff);
            }
        }
        CloseClipboard();
        ok
    }
}

fn read_clipboard(s: &State) -> Option<(Vec<String>, bool)> {
    unsafe {
        if OpenClipboard(s.hwnd) == 0 {
            return None;
        }
        let mut out: Option<(Vec<String>, bool)> = None;
        let h = GetClipboardData(CF_HDROP as u32);
        if !h.is_null() {
            let n = DragQueryFileW(h, 0xFFFF_FFFF, null_mut(), 0);
            let mut paths = Vec::new();
            for i in 0..n {
                let len = DragQueryFileW(h, i, null_mut(), 0);
                let mut buf = vec![0u16; len as usize + 1];
                DragQueryFileW(h, i, buf.as_mut_ptr(), buf.len() as u32);
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                paths.push(String::from_utf16_lossy(&buf[..end]));
            }
            let mut cut = false;
            let fmt = RegisterClipboardFormatW(wide("Preferred DropEffect").as_ptr());
            if fmt != 0 {
                let he = GetClipboardData(fmt);
                if !he.is_null() {
                    let m = GlobalLock(he) as *const u32;
                    if !m.is_null() {
                        cut = *m & 2 != 0;
                        GlobalUnlock(he);
                    }
                }
            }
            if !paths.is_empty() {
                out = Some((paths, cut));
            }
        }
        CloseClipboard();
        out
    }
}

pub fn do_copy_cut(s: &mut State, cut: bool) {
    let paths = selection_paths(s);
    if paths.is_empty() {
        log(&format!("fileops {} empty selection (namespace?)", if cut { "cut" } else { "copy" }));
        commands::invoke_verb(s, if cut { "cut" } else { "copy" });
        return;
    }
    let ok = set_clipboard(s, &paths, cut);
    INTERNAL_CLIP.with(|c| *c.borrow_mut() = Some((paths.clone(), cut)));
    log(&format!(
        "fileops {} paths={} clipboard={} first='{}'",
        if cut { "cut" } else { "copy" },
        paths.len(),
        ok as u8,
        paths.first().cloned().unwrap_or_default()
    ));
    commands::update_command_states(s);
}

// ---------------------------------------------------------------------------
// progress surface (own window; the shell copy-engine progress
// dialog is part of the chain that does not exist in the PE)
// ---------------------------------------------------------------------------
struct Progress {
    hwnd: HWND,
    label: HWND,
}

unsafe extern "system" fn progress_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

impl Progress {
    fn new(owner: HWND, title: &str) -> Option<Progress> {
        unsafe {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(progress_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null_mut()),
                    hIcon: null_mut(),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    hbrBackground: (COLOR_WINDOW + 1) as _,
                    lpszMenuName: null_mut(),
                    lpszClassName: wide("MicpeFileOpsProgress").as_ptr(),
                };
                RegisterClassW(&wc);
            });
            let mut rc: RECT = std::mem::zeroed();
            GetWindowRect(owner, &mut rc);
            let (w, h) = (440, 120);
            let x = rc.left + ((rc.right - rc.left) - w) / 2;
            let y = rc.top + ((rc.bottom - rc.top) - h) / 2;
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                wide("MicpeFileOpsProgress").as_ptr(),
                wide(title).as_ptr(),
                WS_POPUP | WS_CAPTION,
                x, y, w, h,
                owner, null_mut(),
                windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null_mut()),
                null_mut(),
            );
            if hwnd.is_null() {
                return None;
            }
            let label = CreateWindowExW(
                0, wide("STATIC").as_ptr(), wide("正在准备…").as_ptr(),
                WS_CHILD | WS_VISIBLE,
                16, 14, w - 32, 56,
                hwnd, null_mut(),
                windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null_mut()),
                null_mut(),
            );
            let font = GetStockObject(DEFAULT_GUI_FONT);
            SendMessageW(label, WM_SETFONT, font as WPARAM, 1);
            ShowWindow(hwnd, SW_SHOW);
            UpdateWindow(hwnd);
            log("fileops progress shown=1");
            Some(Progress { hwnd, label })
        }
    }
    fn update(&self, text: &str) {
        unsafe {
            SetWindowTextW(self.label, wide(text).as_ptr());
            UpdateWindow(self.hwnd);
            // pump so the surface paints during a long copy
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}
impl Drop for Progress {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.hwnd) };
    }
}

// ---------------------------------------------------------------------------
// paste (copy / move)
// ---------------------------------------------------------------------------
fn unique_dest(dir: &Path, name: &str) -> PathBuf {
    let p = Path::new(name);
    let stem = p.file_stem().map(|v| v.to_string_lossy().to_string()).unwrap_or_else(|| name.to_string());
    let ext = p.extension().map(|v| format!(".{}", v.to_string_lossy())).unwrap_or_default();
    let cand = dir.join(format!("{stem} - 副本{ext}"));
    if !cand.exists() {
        return cand;
    }
    for i in 2..1000 {
        let c = dir.join(format!("{stem} - 副本 ({i}){ext}"));
        if !c.exists() {
            return c;
        }
    }
    cand
}

fn copy_recursive(src: &Path, dst: &Path, prog: &Option<Progress>, done: &mut u64, total: u64) -> std::io::Result<()> {
    if src.is_dir() && !src.is_symlink() {
        std::fs::create_dir_all(dst)?;
        for e in std::fs::read_dir(src)?.flatten() {
            copy_recursive(&e.path(), &dst.join(e.file_name()), prog, done, total)?;
        }
        Ok(())
    } else {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // chunked copy so the progress surface stays live
        let mut inp = std::fs::File::open(src)?;
        let mut out = std::fs::File::create(dst)?;
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            let n = inp.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            *done += n as u64;
            if let Some(p) = prog {
                let pct = if total > 0 { *done * 100 / total } else { 100 };
                p.update(&format!("正在复制 {}… {pct}%", leaf(&src.to_string_lossy())));
            }
        }
        if let Ok(m) = std::fs::metadata(src) {
            let _ = std::fs::set_permissions(dst, m.permissions());
        }
        Ok(())
    }
}

fn move_path(src: &Path, dst: &Path, prog: &Option<Progress>, done: &mut u64, total: u64) -> std::io::Result<()> {
    if std::fs::rename(src, dst).is_ok() {
        *done += path_size(src).max(1);
        return Ok(());
    }
    // cross-volume: copy then remove
    copy_recursive(src, dst, prog, done, total)?;
    remove_path(src)
}

pub fn do_paste(s: &mut State) {
    let Some(dir) = s.pidl.as_ref().map(|p| p.file_path()).filter(|d| !d.is_empty()) else {
        log("fileops paste: no filesystem destination");
        return;
    };
    let clip = read_clipboard(s).or_else(|| INTERNAL_CLIP.with(|c| c.borrow().clone()));
    let Some((paths, cut)) = clip else {
        log("fileops paste: clipboard empty");
        return;
    };
    let dirp = PathBuf::from(&dir);
    let total: u64 = paths.iter().map(|p| path_size(Path::new(p))).sum();
    let prog = if total > 8 * 1024 * 1024 {
        Progress::new(s.hwnd, if cut { "正在移动" } else { "正在复制" })
    } else {
        None
    };
    log(&format!("fileops paste dest='{dir}' paths={} cut={} bytes={total}", paths.len(), cut as u8));
    let mut done = 0u64;
    let mut moved: Vec<(String, String)> = Vec::new();
    let mut created: Vec<String> = Vec::new();
    let mut ok_count = 0usize;
    for src_s in &paths {
        let src = Path::new(src_s);
        if !src.exists() {
            log(&format!("fileops paste source missing '{src_s}'"));
            continue;
        }
        let name = leaf(src_s);
        let mut dst = dirp.join(&name);
        let same_dir = src.parent().map(|p| p == dirp.as_path()).unwrap_or(false);
        if dst == src {
            if cut {
                log(&format!("fileops paste move onto itself skipped '{src_s}'"));
                continue;
            }
            dst = unique_dest(&dirp, &name);
        } else if dst.exists() {
            if same_dir && !cut {
                dst = unique_dest(&dirp, &name);
            } else {
                // own conflict dialog (shell Replace-or-Skip is
                // part of the missing PE chain)
                let r = msg_box(
                    s,
                    &format!("目标已存在同名项目：\n{}\n\n是 = 替换，否 = 跳过，取消 = 取消全部", dst.display()),
                    "替换或跳过文件",
                    MB_YESNOCANCEL | MB_ICONWARNING,
                );
                log(&format!("fileops conflict dst='{}' answer={r}", dst.display()));
                if r == IDCANCEL {
                    break;
                }
                if r != IDYES {
                    continue;
                }
                if let Err(e) = remove_path(&dst) {
                    log(&format!("fileops conflict replace remove failed: {e}"));
                    continue;
                }
            }
        }
        let r = if cut {
            move_path(src, &dst, &prog, &mut done, total)
        } else {
            copy_recursive(src, &dst, &prog, &mut done, total)
        };
        match r {
            Ok(()) => {
                ok_count += 1;
                log(&format!("fileops paste ok '{}' -> '{}'", src_s, dst.display()));
                if cut {
                    moved.push((src_s.clone(), dst.to_string_lossy().to_string()));
                } else {
                    created.push(dst.to_string_lossy().to_string());
                }
                notify_path(&dst.to_string_lossy(), if cut { SHCNE_RENAMEITEM as i32 } else { SHCNE_CREATE as i32 });
            }
            Err(e) => {
                log(&format!("fileops paste failed '{}' -> '{}': {e}", src_s, dst.display()));
                msg_box(s, &format!("无法{} {}：\n{e}", if cut { "移动" } else { "复制" }, name), "文件操作", MB_OK | MB_ICONERROR);
            }
        }
    }
    drop(prog);
    if cut && ok_count > 0 {
        // a completed move consumes the clipboard (shell behaviour)
        unsafe {
            if OpenClipboard(s.hwnd) != 0 {
                EmptyClipboard();
                CloseClipboard();
            }
        }
        INTERNAL_CLIP.with(|c| *c.borrow_mut() = None);
        if !moved.is_empty() {
            push_undo(UndoOp::Move(moved));
        }
    } else if !created.is_empty() {
        push_undo(UndoOp::Copy(created));
    }
    log(&format!("fileops paste done ok={ok_count}/{}", paths.len()));
    refresh(s);
}

// ---------------------------------------------------------------------------
// delete (own confirmation + direct $I/$R recycle pair)
// ---------------------------------------------------------------------------
fn current_sid_string() -> String {
    unsafe {
        use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
        use windows_sys::Win32::Security::*;
        let mut tok: HANDLE = null_mut();
        if windows_sys::Win32::System::Threading::OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
            return "S-1-5-18".to_string();
        }
        let mut need = 0u32;
        GetTokenInformation(tok, TokenUser, null_mut(), 0, &mut need);
        let mut buf = vec![0u8; need.max(64) as usize];
        let ok = GetTokenInformation(tok, TokenUser, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut need);
        CloseHandle(tok);
        if ok == 0 {
            return "S-1-5-18".to_string();
        }
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut psz: *mut u16 = null_mut();
        if ConvertSidToStringSidW(tu.User.Sid, &mut psz) == 0 || psz.is_null() {
            return "S-1-5-18".to_string();
        }
        let mut len = 0usize;
        while *psz.add(len) != 0 {
            len += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(psz, len));
        LocalFree(psz as *mut c_void);
        sid
    }
}

fn recycle_one(path: &str) -> Option<(String, String)> {
    // (original, $R, $I) on success
    let p = Path::new(path);
    let drive = path.get(..2)?;
    if !drive.ends_with(':') {
        return None;
    }
    let sid = current_sid_string();
    let bin = PathBuf::from(format!("{drive}\\$Recycle.Bin\\{sid}"));
    std::fs::create_dir_all(&bin).ok()?;
    let ext = p.extension().map(|v| format!(".{}", v.to_string_lossy())).unwrap_or_default();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for i in 0..100u32 {
        let tag = format!("{:X}{:X}", stamp & 0xFFFF_FFFF_FFFF, i);
        let r_path = bin.join(format!("$R{tag}{ext}"));
        let i_path = bin.join(format!("$I{tag}{ext}"));
        if r_path.exists() || i_path.exists() {
            continue;
        }
        // $I v2: version, size, deletion FILETIME, path chars, path
        let size = path_size(p) as i64;
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let filetime = (unix + 11_644_473_600) * 10_000_000;
        let wide_path: Vec<u16> = path.encode_utf16().collect();
        let mut rec: Vec<u8> = Vec::new();
        rec.extend_from_slice(&2i64.to_le_bytes());
        rec.extend_from_slice(&size.to_le_bytes());
        rec.extend_from_slice(&filetime.to_le_bytes());
        rec.extend_from_slice(&((wide_path.len() + 1) as i32).to_le_bytes());
        for c in &wide_path {
            rec.extend_from_slice(&c.to_le_bytes());
        }
        rec.extend_from_slice(&0u16.to_le_bytes());
        if std::fs::write(&i_path, &rec).is_err() {
            return None;
        }
        match std::fs::rename(p, &r_path) {
            Ok(()) => {
                log(&format!("fileops recycle ok '{path}' -> '{}'", r_path.display()));
                return Some((r_path.to_string_lossy().to_string(), i_path.to_string_lossy().to_string()));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&i_path);
                log(&format!("fileops recycle move failed '{path}': {e}"));
                return None;
            }
        }
    }
    None
}

pub fn do_delete(s: &mut State, permanent: bool) {
    let paths = selection_paths(s);
    if paths.is_empty() {
        log("fileops delete empty selection (namespace?)");
        commands::invoke_verb(s, "delete");
        return;
    }
    let names = paths.iter().map(|p| leaf(p)).collect::<Vec<_>>().join("\n");
    let (title, text) = if permanent {
        ("永久删除文件", format!("确定要永久删除以下项目吗？此操作无法撤销。\n\n{names}"))
    } else {
        ("删除文件", format!("确定要删除以下项目吗？\n\n{names}"))
    };
    let r = msg_box(s, &text, title, MB_YESNO | MB_ICONWARNING);
    log(&format!("fileops delete confirm permanent={} paths={} answer={r}", permanent as u8, paths.len()));
    if r != IDYES {
        return;
    }
    let mut recycled: Vec<(String, String, String)> = Vec::new();
    let mut ok_count = 0usize;
    for path in &paths {
        let p = Path::new(path);
        if !p.exists() {
            continue;
        }
        if !permanent {
            if let Some((r_path, i_path)) = recycle_one(path) {
                recycled.push((path.clone(), r_path, i_path));
                ok_count += 1;
                notify_path(path, SHCNE_DELETE as i32);
                continue;
            }
            // Recycle folder unavailable (RAM disk / removable /
            // no $Recycle.Bin): deleting must still complete in
            // the PE — fall through to permanent, loudly logged.
            log(&format!("fileops delete recycle unavailable, permanent fallback '{path}'"));
        }
        match remove_path(p) {
            Ok(()) => {
                ok_count += 1;
                log(&format!("fileops delete permanent ok '{path}'"));
                notify_path(path, SHCNE_DELETE as i32);
            }
            Err(e) => {
                log(&format!("fileops delete failed '{path}': {e}"));
                msg_box(s, &format!("无法删除 {}：\n{e}", leaf(path)), "删除文件", MB_OK | MB_ICONERROR);
            }
        }
    }
    if !recycled.is_empty() {
        push_undo(UndoOp::Recycle(recycled));
    }
    log(&format!("fileops delete done ok={ok_count}/{}", paths.len()));
    refresh(s);
}

// ---------------------------------------------------------------------------
// undo
// ---------------------------------------------------------------------------
pub fn do_undo(s: &mut State) {
    let op = UNDO.with(|u| u.borrow_mut().pop());
    let Some(op) = op else {
        log("fileops undo: stack empty");
        return;
    };
    let mut ok = 0usize;
    let mut total = 0usize;
    match &op {
        UndoOp::Move(pairs) => {
            for (from, to) in pairs {
                total += 1;
                let (fp, tp) = (Path::new(from), Path::new(to));
                if tp.exists() && !fp.exists() {
                    let mut done = 0u64;
                    if move_path(tp, fp, &None, &mut done, 0).is_ok() {
                        ok += 1;
                        log(&format!("fileops undo move '{to}' -> '{from}'"));
                    }
                } else {
                    log(&format!("fileops undo move skipped from='{from}' to='{to}'"));
                }
            }
        }
        UndoOp::Copy(created) => {
            for p in created {
                total += 1;
                if remove_path(Path::new(p)).is_ok() {
                    ok += 1;
                    log(&format!("fileops undo copy removed '{p}'"));
                }
            }
        }
        UndoOp::Recycle(items) => {
            for (orig, r_path, i_path) in items {
                total += 1;
                let (op2, rp) = (Path::new(orig), Path::new(r_path));
                if rp.exists() && !op2.exists() {
                    if let Some(parent) = op2.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if std::fs::rename(rp, op2).is_ok() {
                        let _ = std::fs::remove_file(i_path);
                        ok += 1;
                        log(&format!("fileops undo recycle '{r_path}' -> '{orig}'"));
                    }
                } else {
                    log(&format!("fileops undo recycle skipped orig='{orig}'"));
                }
            }
        }
    }
    log(&format!("fileops undo done ok={ok}/{total} depth={}", undo_depth()));
    refresh(s);
}

// ---------------------------------------------------------------------------
// properties (own surface; the system property sheet is part of
// the missing PE chain)
// ---------------------------------------------------------------------------
fn fmt_bytes(n: u64) -> String {
    const U: [&str; 5] = ["字节", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} 字节")
    } else {
        format!("{v:.1} {}（{n} 字节）", U[i])
    }
}

fn fmt_time(t: Option<std::time::SystemTime>) -> String {
    // UTC+8 wall clock without a date library: days-from-epoch math
    let Some(t) = t else { return "-".to_string() };
    let secs = match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64 + 8 * 3600,
        Err(_) => return "-".to_string(),
    };
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let (hh, mm, ss) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // civil-from-days (Howard Hinnant's algorithm)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}")
}

pub fn do_properties(s: &mut State) {
    let paths = selection_paths(s);
    let Some(path) = paths.first().cloned().or_else(|| s.pidl.as_ref().map(|p| p.file_path()).filter(|p| !p.is_empty())) else {
        log("fileops properties: no filesystem target, system route");
        commands::invoke_verb(s, "properties");
        return;
    };
    let p = Path::new(&path);
    let md = std::fs::metadata(p).ok();
    let is_dir = p.is_dir();
    let kind = if is_dir {
        "文件夹".to_string()
    } else {
        match p.extension().map(|e| e.to_string_lossy().to_uppercase()) {
            Some(e) if !e.is_empty() => format!("{e} 文件"),
            _ => "文件".to_string(),
        }
    };
    let size = path_size(p);
    let readonly = md.as_ref().map(|m| m.permissions().readonly()).unwrap_or(false);
    let text = format!(
        "名称：{}\n类型：{}\n位置：{}\n大小：{}\n创建时间：{}\n修改时间：{}\n只读：{}",
        leaf(&path),
        kind,
        p.parent().map(|v| v.display().to_string()).unwrap_or_default(),
        fmt_bytes(size),
        fmt_time(md.as_ref().and_then(|m| m.created().ok())),
        fmt_time(md.as_ref().and_then(|m| m.modified().ok())),
        if readonly { "是" } else { "否" },
    );
    log(&format!("fileops properties self-dialog path='{path}' size={size}"));
    msg_box(s, &text, &format!("{} 属性", leaf(&path)), MB_OK | MB_ICONINFORMATION);
}
