// MICPE-Shell.exe   the single-exe PE shell (v0.3.0): one process hosts every component on its own thread
//                   (desktop, taskbar, start, file windows, settings, task manager, photo viewer, hotkeys)
//                   plus MICPE-ShellHook.dll next to it for the cross-process window hook. PECMD starts it
//                   in the SYSTEM session (SHEL in PECMD.ini); it never registers itself as a Winlogon
//                   shell and needs no registry state to start.
// MICPE-Shell.exe                      host mode: hidden "MICPE_ShellHost" window + component threads + supervision
// MICPE-Shell.exe --overlay            host mode next to explorer.exe (it stays the shell): no autostart, Explorer
//                                      is ended only under the replace switch once our surfaces are up (may_end_explorer)
// MICPE-Shell.exe --dry-run            print the built-in components and the autostart list, change nothing
// MICPE-Shell.exe --component <name> [args...]   run one component (taskbar/explorer/desktop/settings/taskmgr/
//                                      photoview/hotkeys); when a host is already running, explorer/settings/
//                                      taskmgr/photoview requests are forwarded to it and this process exits
// explorer.exe / taskmgr.exe (hard links to this exe) behave as --component explorer / --component taskmgr.
// Put it in %WinDir%\System32\MICPE\MICPE-Shell with MICPE-ShellHook.dll beside it. Recovery from a black screen:
// Ctrl+Alt+Del or Ctrl+Shift+Esc -> Task Manager.
// shortcuts: Win+D only minimizes ordinary top-level windows (no per-monitor / virtual-desktop logic),
// Run/Startup entries are started through `cmd /c start` (no RunOnce, no startup-delay rules, no disabled-list in
// StartupApproved); upgrade when those matter.
use std::{os::windows::process::CommandExt, path::PathBuf, process::Command, ptr, sync::{Mutex, OnceLock, atomic::{AtomicU32, AtomicUsize, Ordering}}, thread, time::{Duration, Instant}};
use windows_sys::{core::BOOL, Win32::{Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM}, System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW}, UI::{Input::KeyboardAndMouse::{GetAsyncKeyState, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey}, WindowsAndMessaging::*}}};
use winrust_common::host::{self, Comp};
use winrust_common::reg;

const NO_WINDOW: u32 = 0x0800_0000;

/// A Command with null std handles. After FreeConsole() the shell has no valid ones, and spawn() inheriting
/// them fails with "The handle is invalid" (this broke every start the first time).
fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    c
}

type Values = [(String, u32, Vec<u8>)];

/// (value name, command) pairs of a Run key's values (`reg::values`); empty commands are left out.
fn parse_run_named(vals: &Values) -> Vec<(String, String)> {
    vals.iter().filter_map(|(n, ty, b)| Some((n.clone(), reg::text(*ty, b)?.trim().to_string())).filter(|(_, v)| !v.is_empty())).collect()
}

/// Names (lowercase) the user turned off in Task Manager's Startup tab: under StartupApproved each entry is a
/// REG_BINARY whose first byte is even when enabled (02, 06) and odd when disabled (03, 07). Explorer skips those.
fn parse_disabled(vals: &Values) -> std::collections::HashSet<String> {
    vals.iter().filter(|(_, ty, b)| *ty == 3 && b.first().is_some_and(|f| f & 1 == 1)).map(|(n, _, _)| n.to_lowercase()).collect()
}

const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

/// The exe a Run command line points at, %VARS% expanded; None when it is not an .exe we can tell apart (scripts, URIs).
fn exe_path(cmd: &str) -> Option<String> {
    let mut c = cmd.trim().to_string();
    while let Some(a) = c.find('%') {
        let b = c[a + 1..].find('%')?;
        let val = std::env::var(&c[a + 1..a + 1 + b]).ok()?;
        c = format!("{}{}{}", &c[..a], val, &c[a + b + 2..]);
    }
    let path = match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?.to_string(),
        None => c[..c.to_lowercase().find(".exe")? + 4].to_string(),
    };
    path.to_lowercase().ends_with(".exe").then_some(path)
}

/// Everything the shell should start at logon (commands for `cmd /c start ""`).
fn autostart() -> Vec<String> {
    let mut v = vec![];
    let off = |key: String| parse_disabled(&reg::values(&key));
    // each Run key with the StartupApproved list Task Manager keeps for it; 32-bit programs register under WOW6432Node
    let runs = [
        (r"HKLM\Software\Microsoft\Windows\CurrentVersion\Run", format!(r"HKLM\{APPROVED}\Run")),
        (r"HKLM\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run", format!(r"HKLM\{APPROVED}\Run32")),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", format!(r"HKCU\{APPROVED}\Run")),
    ];
    for (key, approved) in runs {
        let disabled = off(approved);
        v.extend(parse_run_named(&reg::values(key)).into_iter().filter(|(n, _)| !disabled.contains(&n.to_lowercase())).map(|(_, c)| c));
    }
    let dirs = [
        (std::env::var("APPDATA").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\Startup")), format!(r"HKCU\{APPROVED}\StartupFolder")),
        (std::env::var("ProgramData").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\StartUp")), format!(r"HKLM\{APPROVED}\StartupFolder")),
    ];
    for (d, approved) in dirs {
        let Ok(d) = d else { continue };
        let disabled = off(approved); // Startup folder items are listed by file name
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_lowercase();
            if name == "desktop.ini" || disabled.contains(&name) { continue; }
            v.push(format!("\"{}\"", e.path().display()));
        }
    }
    // the same program in the 64- and 32-bit keys starts once
    let mut seen = std::collections::HashSet::new();
    v.retain(|c| seen.insert(c.to_lowercase()));
    v.retain(|c| !c.to_lowercase().contains("rs-shell")); // never start ourselves twice
    // topbar's own helper (reshell) is started from our folder below, not from the Run entry that points into Program Files
    v.retain(|c| !c.to_lowercase().contains(r"\topbar\"));
    // a Run entry whose exe is gone is skipped silently by explorer; `cmd /c start` would pop an error dialog (Rave did)
    v.retain(|c| exe_path(c).is_none_or(|p| std::path::Path::new(&p).exists()));
    v
}

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

fn dir() -> PathBuf { winrust_common::exe_dir() }

fn bar_up() -> bool { unsafe { !FindWindowW(wide("topbar").as_ptr(), std::ptr::null()).is_null() } }

/// The rust-explorer desktop: class "Progman" (so Wallpaper Engine finds it), title "rs-desktop" (explorer's is "Program Manager").
fn desktop_up() -> bool { unsafe { !FindWindowW(wide("Progman").as_ptr(), wide("rs-desktop").as_ptr()).is_null() } }

/// Explorer is not the shell, so the dialogs it normally places (Windows' "How do you want to open this file?" chooser,
/// Properties, ...) can be created at (0,0) or off the monitor and get clipped (#191). Pull a shown top-level window back
/// inside its monitor when it sticks out. Small windows only, so a maximized or full-screen one is never touched.
unsafe fn keep_inside(h: HWND) {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL};
    unsafe {
        if h.is_null() || IsWindowVisible(h) == 0 || IsIconic(h) != 0 || IsZoomed(h) != 0 { return; }
        if GetAncestor(h, GA_ROOT) != h { return; } // top-level only: a child's rectangle is relative to its parent
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(h, &mut r) == 0 || r.right <= r.left || r.bottom <= r.top { return; }
        // not on any monitor at all = parked there on purpose; a tool or no-activate window (bars, popups sliding in) is no dialog
        if MonitorFromWindow(h, MONITOR_DEFAULTTONULL).is_null() { return; }
        if GetWindowLongW(h, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 { return; }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 { return; }
        let a = mi.rcWork;
        if r.right - r.left > a.right - a.left || r.bottom - r.top > a.bottom - a.top { return; } // bigger than the screen: not a stray dialog
        let x = r.left.min(a.right - (r.right - r.left)).max(a.left);
        let y = r.top.min(a.bottom - (r.bottom - r.top)).max(a.top);
        if (x, y) != (r.left, r.top) {
            SetWindowPos(h, ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

/// Keeps stray dialogs on screen for sessions without Explorer. A WinEvent hook, not a poll: nothing runs until a window
/// shows, and only that window is looked at. Installed on its own thread, which pumps the messages the hook needs.
fn watch_stray_windows() {
    use windows_sys::Win32::UI::Accessibility::SetWinEventHook;
    unsafe extern "system" fn on_show(_hook: *mut std::ffi::c_void, _event: u32, h: HWND, id_object: i32, id_child: i32, _thread: u32, _time: u32) {
        if id_object == OBJID_WINDOW && id_child == CHILDID_SELF as i32 { unsafe { keep_inside(h) }; }
    }
    thread::spawn(|| unsafe {
        SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, ptr::null_mut(), Some(on_show), 0, 0, WINEVENT_OUTOFCONTEXT);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 { TranslateMessage(&m); DispatchMessageW(&m); }
    });
}

/// A minimized window left on screen (or minimized before the hide setting was applied) shows as a caption stub on
/// the desktop: park it where Windows itself parks hidden minimized windows.
unsafe extern "system" fn park(h: HWND, _: LPARAM) -> BOOL {
    unsafe {
        if IsWindowVisible(h) != 0 && IsIconic(h) != 0 {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut r);
            if r.left > -30000 { SetWindowPos(h, ptr::null_mut(), -32000, -32000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE); }
        }
        1
    }
}

/// HKCU\Control Panel\Desktop\WallPaper through the registry API: `reg query` prints in the OEM code page, which garbled
/// non-ASCII paths (a Cyrillic user name), and REG_EXPAND_SZ came back unexpanded.
/// Shell mode only: without explorer's transcoder the system desktop paints only BMP. Next to Explorer (`--overlay`) the
/// system wallpaper is never touched: Explorer shows the original itself.
fn set_wallpaper() {
    let Some(path) = winrust_common::wallpaper::bmp(false) else { return };
    unsafe { SystemParametersInfoW(0x14, 0, wide(&path.to_string_lossy()).as_ptr() as _, 0) }; // SPI_SETDESKWALLPAPER
}

/// Appends a line to %LOCALAPPDATA%\rs-shell\log.txt: a shell has no console, so this is the only way to see what it did.
fn log(msg: &str) {
    use std::io::Write;
    let dir = match std::env::var("LOCALAPPDATA") { Ok(base) => PathBuf::from(base).join("rs-shell"), Err(_) => dir() }; // PE: no user profile, log next to the exe
    let _ = std::fs::create_dir_all(&dir);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("log.txt")) { let _ = writeln!(f, "[{t}] {msg}"); }
}

// ---------------------------------------------------------------- components

fn comp_name(comp: Comp) -> &'static str {
    match comp {
        Comp::Taskbar => "taskbar",
        Comp::Explorer => "explorer",
        Comp::Desktop => "desktop",
        Comp::Settings => "settings",
        Comp::TaskMgr => "taskmgr",
        Comp::PhotoView => "photoview",
        Comp::Hotkeys => "hotkeys",
    }
}

fn parse_comp(name: &str) -> Option<Comp> {
    match name.to_ascii_lowercase().as_str() {
        "taskbar" => Some(Comp::Taskbar),
        "explorer" => Some(Comp::Explorer),
        "desktop" => Some(Comp::Desktop),
        "settings" => Some(Comp::Settings),
        "taskmgr" => Some(Comp::TaskMgr),
        "photoview" => Some(Comp::PhotoView),
        "hotkeys" => Some(Comp::Hotkeys),
        _ => None,
    }
}

/// WM_HOST_OPEN carries the component id in wparam: the `Comp` discriminant.
fn comp_from_id(id: usize) -> Option<Comp> {
    match id {
        x if x == Comp::Taskbar as usize => Some(Comp::Taskbar),
        x if x == Comp::Explorer as usize => Some(Comp::Explorer),
        x if x == Comp::Desktop as usize => Some(Comp::Desktop),
        x if x == Comp::Settings as usize => Some(Comp::Settings),
        x if x == Comp::TaskMgr as usize => Some(Comp::TaskMgr),
        x if x == Comp::PhotoView as usize => Some(Comp::PhotoView),
        x if x == Comp::Hotkeys as usize => Some(Comp::Hotkeys),
        _ => None,
    }
}

/// The desktop is the explorer component in its `--desktop` mode.
fn desktop_args(args: Vec<String>) -> Vec<String> {
    if args.iter().any(|a| a == "--desktop") { args } else { let mut v = vec!["--desktop".to_string()]; v.extend(args); v }
}

/// Runs one component on the current thread. Explorer's (and hotkeys') return code is the result.
fn run_component(comp: Comp, args: Vec<String>) -> i32 {
    host::set_args(args.clone());
    match comp {
        Comp::Taskbar => { micpe_taskbar::run_with_args(args); 0 }
        Comp::Explorer => micpe_explorer::run_with_args(args),
        Comp::Desktop => micpe_explorer::run_with_args(desktop_args(args)),
        Comp::Settings => { micpe_settings::run_with_args(args); 0 }
        Comp::TaskMgr => { micpe_taskmgr::run_with_args(args); 0 }
        Comp::PhotoView => { micpe_photoview::run_with_args(args); 0 }
        Comp::Hotkeys => micpe_hotkeys::run_with_args(args),
    }
}

/// Starts one component on its own thread (the host's way of "launching" a component).
fn spawn_component(comp: Comp, args: Vec<String>) -> std::io::Result<thread::JoinHandle<()>> {
    thread::Builder::new().name(format!("micpe-{}", comp_name(comp))).spawn(move || { run_component(comp, args); })
}

const HOST_CLASS: &str = "MICPE_ShellHost";

fn host_window_exists() -> bool { unsafe { !FindWindowW(wide(HOST_CLASS).as_ptr(), ptr::null()).is_null() } }

/// Component mode (`--component`, or an explorer.exe/taskmgr.exe link): forward to a running host when there is
/// one, else run the component right here (not hosted, so its own single-instance logic applies).
fn component_mode(comp: Comp, args: Vec<String>) -> i32 {
    if matches!(comp, Comp::Explorer | Comp::Settings | Comp::TaskMgr | Comp::PhotoView) && host_window_exists() {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        // host::open returns false in a fresh (non-hosted) process — hosted() is a per-process
        // flag, so an external explorer.exe launch (e.g. Win+E) must fall through to
        // run_component instead of dropping the request with return 0.
        if host::open(comp, &refs) {
            return 0;
        }
    }
    run_component(comp, args)
}

// ---------------------------------------------------------------- host

const WM_TASKMGR: u32 = WM_APP + 7;
/// Window created/destroyed notice from MICPE-ShellHook.dll (wparam = window, lparam = WM_CREATE/WM_DESTROY).
/// Placeholder for now: the taskbar polls windows itself, so the host does nothing with it yet.
const WM_HOOK_NOTIFY: u32 = WM_APP + 0x5A1;
static HOST_HWND: AtomicUsize = AtomicUsize::new(0);
static MAIN_TID: AtomicU32 = AtomicU32::new(0);

fn host_hwnd() -> HWND { HOST_HWND.load(Ordering::Relaxed) as HWND }

struct HostState {
    taskbar: Option<thread::JoinHandle<()>>,
    desktop: Option<thread::JoinHandle<()>>,
    hotkeys: Option<thread::JoinHandle<()>>,
    starts: u32,     // taskbar restarts inside the current 120 s window
    since: Instant,  // when that window began
    overlay: bool,
    replace: bool,
    tick: u64,
    stable: u32,     // overlay replace: consecutive looks with both our surfaces up
    killed: bool,    // overlay replace: the shell Explorer has been ended
    runtime: bool,   // overlay replace: ShellAppRuntime started after Explorer went
    began: Instant,
    expected: Vec<String>,
    untracked: usize,
    kids: Vec<u32>,
    last: Instant,
}

static STATE: OnceLock<Mutex<HostState>> = OnceLock::new();

fn state() -> &'static Mutex<HostState> {
    STATE.get_or_init(|| Mutex::new(HostState {
        taskbar: None,
        desktop: None,
        hotkeys: None,
        starts: 0,
        since: Instant::now(),
        overlay: false,
        replace: false,
        tick: 0,
        stable: 0,
        killed: false,
        runtime: false,
        began: Instant::now(),
        expected: vec![],
        untracked: 0,
        kids: vec![],
        last: Instant::now(),
    }))
}

fn finished(h: &Option<thread::JoinHandle<()>>) -> bool { h.as_ref().is_none_or(|h| h.is_finished()) }

/// (Re)starts a supervised component thread and keeps its handle. False: the thread could not be spawned.
fn start_supervised(st: &mut HostState, comp: Comp, args: Vec<String>) -> bool {
    match spawn_component(comp, args) {
        Ok(h) => {
            match comp {
                Comp::Taskbar => st.taskbar = Some(h),
                Comp::Desktop => st.desktop = Some(h),
                Comp::Hotkeys => st.hotkeys = Some(h),
                _ => {}
            }
            true
        }
        Err(e) => { log(&format!("{} thread spawn failed: {e}", comp_name(comp))); false }
    }
}

fn start_supervised_now(comp: Comp, args: Vec<String>) {
    let mut st = state().lock().unwrap();
    start_supervised(&mut st, comp, args);
}

/// Opens a component inside the host: window components get a fresh thread per request (their own
/// single-instance logic forwards to an already-open window); the supervised three are left alone while running.
fn open_component(comp: Comp, args: Vec<String>) {
    match comp {
        Comp::Taskbar | Comp::Desktop | Comp::Hotkeys => {
            let mut st = state().lock().unwrap();
            let running = match comp {
                Comp::Taskbar => !finished(&st.taskbar),
                Comp::Desktop => !finished(&st.desktop),
                _ => !finished(&st.hotkeys),
            };
            if !running { start_supervised(&mut st, comp, args); }
        }
        _ => { let _ = spawn_component(comp, args); }
    }
}

/// One supervision pass (the host window's 1 s timer, or the fallback thread): park minimized stubs,
/// restart supervised threads that ended, and (overlay replace) end Explorer once it is safe.
fn supervise_tick() {
    unsafe { EnumWindows(Some(park), 0) };
    let mut st = state().lock().unwrap();
    st.tick += 1;
    if finished(&st.taskbar) {
        if st.since.elapsed() > Duration::from_secs(120) { (st.starts, st.since) = (0, Instant::now()); }
        st.starts += 1;
        let mut give_up = st.starts > 3;
        if !give_up && !start_supervised(&mut st, Comp::Taskbar, vec![]) { give_up = true; }
        if give_up {
            // the bar will not stay up: give the system's taskbar back (topbar's `--restore`, as a lib call)
            log("taskbar keeps dying: restoring the system taskbar");
            micpe_taskbar::restore();
            if st.overlay {
                if st.replace { start_shell_explorer(); }
                log("overlay: topbar keeps dying, system shell restored");
                std::process::exit(0);
            }
            // hand the session to explorer so the user is never left with nothing; in WinPE there is no
            // explorer.exe: then keep supervising instead of leaving a shell-less session
            if !winrust_common::is_pe() && quiet("explorer.exe").spawn().is_ok() { std::process::exit(0); }
            log("no explorer.exe to fall back to: keep restarting topbar");
            st.starts = 0;
            start_supervised(&mut st, Comp::Taskbar, vec![]);
        }
    }
    if finished(&st.desktop) {
        // after we ended Explorer, a shell Explorer is back only because Settings needs it (common/src/settings.rs
        // ends our desktop for that and brings it back when Settings closes): a desktop raised under it leaves
        // Store apps cloaked, so wait until the loan is over
        let lent = st.overlay && (winrust_common::settings::explorer_lent() || (st.replace && st.killed && !winrust_common::proc::shell_explorers().is_empty()));
        if !lent {
            log("desktop thread ended: restarting");
            start_supervised(&mut st, Comp::Desktop, vec!["--desktop".to_string()]);
        }
    }
    if finished(&st.hotkeys) {
        log("hotkeys thread ended: restarting");
        start_supervised(&mut st, Comp::Hotkeys, vec![]);
    }
    if st.overlay && st.replace && st.tick % 3 == 0 {
        if !st.killed {
            // both our surfaces must be on screen before the system's one goes away
            st.stable = if bar_up() && desktop_up() { st.stable + 1 } else { 0 };
            let missing: Vec<String> = missing_autostart(&st.expected, &winrust_common::proc::list()).into_iter().map(str::to_string).collect();
            let prev_last = st.last;
            st.last = last_start(&mut st.kids, winrust_common::proc::children(&winrust_common::proc::shell_explorers()), prev_last, Instant::now());
            if st.stable >= 3 && may_end_explorer(startup_run(), st.began.elapsed(), missing.is_empty(), st.untracked, st.last.elapsed()) {
                log(&format!("autostart done (markers: {}, after {} s, last start {} s ago, not running: {:?})", startup_run(), st.began.elapsed().as_secs(), st.last.elapsed().as_secs(), missing));
                kill_shell_explorer();
                st.killed = true;
            }
        }
        // once Explorer's shell window is really gone (TerminateProcess is asynchronous), also when an earlier rs-shell ended it
        if !st.runtime && unsafe { GetShellWindow().is_null() } {
            start_app_runtime();
            st.runtime = true;
        }
    }
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == host::WM_HOST_OPEN {
            // lparam is a Box<Vec<String>> the sender leaked for us (see common::host::open)
            let args: Vec<String> = if lp != 0 { *Box::from_raw(lp as *mut Vec<String>) } else { vec![] };
            match comp_from_id(wp) {
                Some(comp) => open_component(comp, args),
                None => log(&format!("host open: unknown component id {wp}")),
            }
            return 0;
        }
        match msg {
            WM_TIMER => { supervise_tick(); 0 }
            WM_HOTKEY => {
                match wp {
                    1 => winrust_common::desktop::toggle(),
                    2 => open_component(Comp::Explorer, vec![]),
                    3 => open_component(Comp::TaskMgr, vec![]),
                    _ => {}
                }
                0
            }
            WM_TASKMGR => { open_component(Comp::TaskMgr, vec![]); 0 }
            WM_HOOK_NOTIFY => 0, // window created/destroyed: nothing to do (the taskbar polls)
            WM_DESTROY => { PostQuitMessage(0); 0 }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn create_host_window() -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(ptr::null());
        let class = wide(HOST_CLASS);
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(host_proc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassExW(&wc);
        let title = wide("MICPE Shell Host");
        CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, ptr::null_mut(), ptr::null_mut(), hinst, ptr::null())
    }
}

/// Loads MICPE-ShellHook.dll from beside the exe and installs its window hook. Any failure is silent:
/// the shell runs without cross-process window notices (the taskbar still polls).
fn load_hook_dll() {
    type Install = unsafe extern "system" fn() -> i32;
    unsafe {
        for name in ["MICPE-ShellHook.dll", "MICPE_ShellHook.dll"] {
            let m = LoadLibraryW(wide(&dir().join(name).to_string_lossy()).as_ptr());
            if m.is_null() { continue; }
            if let Some(p) = GetProcAddress(m, b"MicpeInstallWindowHook\0".as_ptr()) {
                let install: Install = std::mem::transmute(p);
                log(&format!("window hook dll {name}: install -> {}", install()));
                return; // the module stays loaded: the hook proc lives in it
            }
        }
    }
    log("window hook dll not loaded: continuing without it");
}

/// Win+D (show desktop), Win+E (file manager) and Ctrl+Shift+Esc (task manager) for sessions where Explorer
/// is not the shell, registered on the host window.
fn register_hotkeys(hwnd: HWND) {
    unsafe {
        RegisterHotKey(hwnd, 1, MOD_WIN | MOD_NOREPEAT, 'D' as u32);
        RegisterHotKey(hwnd, 2, MOD_WIN | MOD_NOREPEAT, 'E' as u32);
        RegisterHotKey(hwnd, 3, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, 0x1B); // Ctrl+Shift+Esc
    }
}

/// True when a key-down is Delete with Ctrl+Alt held (the Ctrl+Alt+Del combination).
fn cad_pressed(vk: u32, ctrl: bool, alt: bool) -> bool {
    vk == 0x2E && ctrl && alt
}

/// Best-effort Ctrl+Alt+Del capture: a low-level keyboard hook watches for Delete while Ctrl+Alt are held and
/// opens Task Manager directly. Winlogon owns the real secure attention sequence and may swallow it before
/// any hook on some builds; Ctrl+Shift+Esc always works.
fn taskmgr_hook_thread() {
    unsafe extern "system" fn hook(code: i32, wp: usize, lp: isize) -> isize {
        unsafe {
            if code >= 0 && (wp == WM_KEYDOWN as usize || wp == WM_SYSKEYDOWN as usize) {
                let kb = &*(lp as *const KBDLLHOOKSTRUCT);
                let down = |vk: i32| GetAsyncKeyState(vk) & 0x8000u16 as i16 != 0;
                if cad_pressed(kb.vkCode, down(0x11), down(0x12)) {
                    let h = host_hwnd();
                    if h.is_null() {
                        PostThreadMessageW(MAIN_TID.load(Ordering::Relaxed), WM_TASKMGR, 0, 0);
                    } else {
                        PostMessageW(h, WM_TASKMGR, 0, 0);
                    }
                }
            }
            CallNextHookEx(ptr::null_mut(), code, wp, lp)
        }
    }
    thread::spawn(|| unsafe {
        SetWindowsHookExW(13, Some(hook), GetModuleHandleW(ptr::null()), 0); // WH_KEYBOARD_LL
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 { TranslateMessage(&m); DispatchMessageW(&m); }
    });
}

/// The host's message loop: supervision rides the window's 1 s timer.
fn host_loop(hwnd: HWND) {
    unsafe {
        SetTimer(hwnd, 1, 1000, None);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 { TranslateMessage(&m); DispatchMessageW(&m); }
    }
}

/// No host window could be created: supervise from a thread and take the hotkeys on this one, like the
/// pre-host shell did, so the session still has a working shell.
fn fallback_loop(take_hotkeys: bool) {
    thread::spawn(|| loop { supervise_tick(); thread::sleep(Duration::from_secs(1)); });
    if take_hotkeys { register_hotkeys(ptr::null_mut()); }
    unsafe {
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 {
            if m.message == WM_TASKMGR { open_component(Comp::TaskMgr, vec![]); continue; }
            match (m.message == WM_HOTKEY).then_some(m.wParam) {
                Some(1) => winrust_common::desktop::toggle(),
                Some(2) => open_component(Comp::Explorer, vec![]),
                Some(3) => open_component(Comp::TaskMgr, vec![]),
                _ => { TranslateMessage(&m); DispatchMessageW(&m); }
            }
        }
    }
}

/// Host mode. Shell (`overlay_mode` false): the full shell — autostart, wallpaper, hotkeys, supervision.
/// Overlay: next to explorer.exe, which stays the real shell (Win+D / Win+E / wallpaper / Run keys are its
/// job) — no autostart, and Explorer is ended only under the replace switch once our surfaces are up.
fn run_host(overlay_mode: bool) {
    host::set_hosted();
    unsafe { windows_sys::Win32::System::Console::FreeConsole() };
    MAIN_TID.store(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }, Ordering::Relaxed);
    let replace = overlay_mode && replace_on();
    {
        let mut st = state().lock().unwrap();
        st.overlay = overlay_mode;
        st.replace = replace;
        st.began = Instant::now();
        st.last = st.began;
        if replace {
            // newer builds write no markers: watch for the autostart programs themselves instead of always waiting the full grace
            let (expected, untracked) = expected_autostart(&autostart());
            log(&format!("autostart to wait for: {} exe(s) {:?}, {} other entr(ies)", expected.len(), expected, untracked));
            st.expected = expected;
            st.untracked = untracked;
        }
    }
    if overlay_mode {
        log(&format!("overlay start (replace explorer: {replace})"));
        if replace { watch_stray_windows(); } // Explorer is ended below: keep its dialogs on screen (#191)
    } else {
        log("start");
        start_app_runtime();
        watch_stray_windows(); // Explorer is gone here: keep its dialogs (the "open this file" chooser) on screen (#191)
        // without explorer a minimized window is drawn as a little caption stub on the desktop (apps started with
        // --minimized left grey rectangles over the icons): hide them, the bar lists the windows anyway
        let mut mm = MINIMIZEDMETRICS { cbSize: size_of::<MINIMIZEDMETRICS>() as u32, iWidth: 0, iHorzGap: 0, iVertGap: 0, iArrange: ARW_HIDE as i32 };
        unsafe { SystemParametersInfoW(SPI_SETMINIMIZEDMETRICS, mm.cbSize, &mut mm as *mut _ as _, 0) };
    }
    let hwnd = create_host_window();
    HOST_HWND.store(hwnd as usize, Ordering::Relaxed);
    if hwnd.is_null() { log("host window creation failed: falling back to thread supervision"); }
    let take_hotkeys = !overlay_mode || replace;
    if take_hotkeys {
        taskmgr_hook_thread();
        if !hwnd.is_null() { register_hotkeys(hwnd); }
    }
    load_hook_dll();
    if overlay_mode {
        let wp = thread::spawn(|| winrust_common::wallpaper::bmp(false)); // the BMP the desktop window paints; the system wallpaper stays Explorer's
        start_supervised_now(Comp::Taskbar, vec![]);
        // Win+I / Win+E / Win+D live in reshell: its Run entry may be missing (another account's HKCU), and without it Explorer's own Win+I
        // fails once the shell is gone. A second copy exits at once (one hook per session).
        start_supervised_now(Comp::Hotkeys, vec![]);
        let _ = wp.join(); // the BMP conversion (only on a fresh install or a new wallpaper) finishes before the desktop paints it
        start_supervised_now(Comp::Desktop, vec!["--desktop".to_string()]);
    } else {
        // the desktop is blank without explorer: repaint the user's wallpaper (again below, once the session has settled)
        thread::spawn(set_wallpaper); // the first conversion takes a second or two; do not hold up autostart
        let list = autostart();
        log(&format!("autostart: {} entries", list.len()));
        for c in list {
            let r = quiet("cmd").raw_arg(format!("/c start \"\" {c}")).creation_flags(NO_WINDOW).spawn();
            log(&format!("start {c} -> {:?}", r.map(|_| ())));
        }
        set_wallpaper();
        start_supervised_now(Comp::Taskbar, vec![]);
        start_supervised_now(Comp::Hotkeys, vec![]);
        start_supervised_now(Comp::Desktop, vec!["--desktop".to_string()]);
    }
    if hwnd.is_null() { fallback_loop(take_hotkeys); } else { host_loop(hwnd); }
}

fn run_shell() { run_host(false) }

fn overlay() { run_host(true) }

/// The rust-explorer plugin's "replace Explorer" switch (HKCU\Software\rs-shell\ReplaceExplorer = 1).
fn replace_on() -> bool {
    winrust_common::reg::get_dword(r"HKCU\Software\rs-shell", "ReplaceExplorer") == Some(1)
}

/// Ends the Explorer that runs as the shell (started without arguments). Folder windows (started with a path) and the COM
/// host (`/factory ... -Embedding`) are other explorer.exe processes and keep running.
fn kill_shell_explorer() {
    winrust_common::proc::kill_shell_explorers();
    log("explorer shell stopped");
}

/// How long after the overlay starts Explorer may be ended even without the markers below: newer Windows builds (26300)
/// no longer write them, and the overlay then waited forever. Explorer gets through the autostart well within this.
const AUTOSTART_GRACE: Duration = Duration::from_secs(90);

/// How long Explorer must have started no new program before it may go. It starts the autostart one program at a time,
/// about a second apart (up to 4 s between the Run keys and the Startup folder on a Windows 10 PC).
const AUTOSTART_QUIET: Duration = Duration::from_secs(8);

/// True once Explorer has begun this session's Run keys and Startup folder. The overlay starts at logon (a scheduled task),
/// before Explorer gets to them: ending Explorer earlier would lose the user's autostart apps. Explorer writes each marker
/// just before its pass, not after it (StartupHasBeenRun 30 ms before the first Startup folder app), so a marker alone
/// does not mean the programs are running: `may_end_explorer` also waits until Explorer stops starting new ones.
fn startup_run() -> bool {
    let mut sid = 0;
    unsafe { windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(std::process::id(), &mut sid) };
    let k = format!(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\SessionInfo\{sid}");
    // read in place: this runs every 3 s during logon (it started two reg.exe processes each time)
    ["RunStuffHasBeenRun", "StartupHasBeenRun"].iter().all(|n| winrust_common::reg::exists(&format!(r"{k}\{n}"), None))
}

/// What Explorer's autostart should leave running: the exe names (lowercase) of the entries we can recognise, and how many
/// we cannot (Startup folder shortcuts, scripts, URIs).
fn expected_autostart(list: &[String]) -> (Vec<String>, usize) {
    let exes: Vec<String> = list
        .iter()
        .filter_map(|c| {
            // Squirrel apps (Discord, Slack...) autostart as `Update.exe --processStart "App.exe"`: Update.exe quits at once,
            // the app is what keeps running
            let lc = c.to_lowercase();
            if let Some(i) = lc.find("--processstart") {
                let app = c[i + "--processstart".len()..].trim_start().trim_start_matches('"');
                return app.split(['"', ' ']).next().filter(|a| a.to_lowercase().ends_with(".exe")).map(str::to_lowercase);
            }
            exe_path(c).and_then(|p| std::path::Path::new(&p).file_name().map(|n| n.to_string_lossy().to_lowercase()))
        })
        .collect();
    let untracked = list.len() - exes.len();
    (exes, untracked)
}

/// The expected exes that are not running yet.
fn missing_autostart<'a>(expected: &'a [String], running: &[(u32, String)]) -> Vec<&'a str> {
    expected.iter().filter(|e| !running.iter().any(|(_, n)| n.eq_ignore_ascii_case(e))).map(String::as_str).collect()
}

/// Explorer may go once it has started the autostart: its markers say so (older builds), or every program we expect is
/// running and Explorer had its startup delay (~10 s; 30 s when there are entries we cannot watch, such as Startup
/// folder shortcuts, which it runs in the same pass), or the grace time ran out (an app that starts and quits at once).
/// In every case Explorer must have started nothing new for `quiet`: ending it in the middle of a pass loses the rest (#159).
fn may_end_explorer(markers: bool, since_start: Duration, all_running: bool, untracked: usize, quiet: Duration) -> bool {
    let settle = Duration::from_secs(if untracked > 0 { 30 } else { 15 });
    quiet >= AUTOSTART_QUIET && (markers || since_start >= AUTOSTART_GRACE || (all_running && since_start >= settle))
}

/// When Explorer last started a program: `kids` are its children now, `seen` the ones of the last look. Returns the
/// new `last` (now if a child is new) and keeps `kids` as the next `seen`.
fn last_start(seen: &mut Vec<u32>, kids: Vec<u32>, last: Instant, now: Instant) -> Instant {
    let new = kids.iter().any(|k| !seen.contains(k));
    *seen = kids;
    if new { now } else { last }
}

/// Store apps (Calculator) need the immersive shell services Explorer hosted: without them activation fails with "Class not
/// registered" or a hidden window (#242). ShellAppRuntime provides them without an Explorer shell. Once, after Explorer is gone.
fn start_app_runtime() {
    if unsafe { !GetShellWindow().is_null() } { return; }
    let Some(root) = std::env::var_os("SystemRoot") else { return };
    let runtime = PathBuf::from(root).join(r"System32\ShellAppRuntime.exe");
    if !runtime.exists() || winrust_common::proc::list().iter().any(|(_, n)| n.eq_ignore_ascii_case("ShellAppRuntime.exe")) { return; }
    log(&format!("ShellAppRuntime spawn -> {:?}", quiet(runtime).spawn().map(|p| p.id())));
}

/// Gives the user Explorer back (with a normal, not elevated, token: the shell must never run elevated).
fn start_shell_explorer() {
    let r = winrust_common::proc::start_shell_explorer();
    log(&format!("explorer shell started -> {:?}", r.map(|_| ())));
}

fn dry_run() {
    println!("wallpaper: {:?}", reg::get_text(r"HKCU\Control Panel\Desktop", "WallPaper"));
    for (name, lib) in [("taskbar", "micpe_taskbar"), ("explorer", "micpe_explorer"), ("desktop", "micpe_explorer --desktop"), ("settings", "micpe_settings"), ("taskmgr", "micpe_taskmgr"), ("photoview", "micpe_photoview"), ("hotkeys", "micpe_hotkeys")] {
        println!("component: {name} ({lib})");
    }
    let dll = dir().join("MICPE-ShellHook.dll");
    println!("hook dll: {} ({})", dll.display(), if dll.exists() { "found" } else { "MISSING" });
    autostart().iter().for_each(|c| println!("autostart: {c}"));
    println!("explorer ran this session's autostart: {}", startup_run());
}

fn main() {
    let raw: Vec<String> = std::env::args().collect();
    let argv0 = raw.first().cloned().unwrap_or_default();
    let file = std::path::Path::new(&argv0).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let args: Vec<String> = raw.into_iter().skip(1).collect();
    // hard-call links: started under a system name, this exe is that component
    let code = if file == "explorer.exe" {
        component_mode(Comp::Explorer, args)
    } else if file == "taskmgr.exe" {
        component_mode(Comp::TaskMgr, args)
    } else {
        match args.split_first() {
            None => { run_shell(); 0 }
            Some((f, rest)) if f == "--overlay" && rest.is_empty() => { overlay(); 0 }
            Some((f, rest)) if f == "--dry-run" && rest.is_empty() => { dry_run(); 0 }
            Some((f, rest)) if f == "--component" => match rest.split_first() {
                Some((name, cargs)) => match parse_comp(name) {
                    Some(comp) => component_mode(comp, cargs.to_vec()),
                    None => { eprintln!("usage: MICPE-Shell [--overlay | --dry-run | --component <taskbar|explorer|desktop|settings|taskmgr|photoview|hotkeys> [args...]]"); 2 }
                },
                None => { eprintln!("usage: MICPE-Shell [--overlay | --dry-run | --component <taskbar|explorer|desktop|settings|taskmgr|photoview|hotkeys> [args...]]"); 2 }
            },
            Some((f, _)) if f.starts_with("::{") => { component_mode(Comp::Explorer, args.clone()) }
            _ => { eprintln!("usage: MICPE-Shell [--overlay | --dry-run | --component <taskbar|explorer|desktop|settings|taskmgr|photoview|hotkeys> [args...]]"); 2 }
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::{cad_pressed, exe_path, may_end_explorer};
    use std::time::Duration;
    #[test]
    fn ctrl_alt_del_opens_task_manager() {
        assert!(cad_pressed(0x2E, true, true));
        assert!(!cad_pressed(0x2E, true, false));
        assert!(!cad_pressed(0x2E, false, true));
        assert!(!cad_pressed(0x1B, true, true));
    }
    #[test]
    fn ends_explorer_on_markers_or_after_grace() {
        let (s, q) = (Duration::from_secs, Duration::from_secs(8)); // q: Explorer has started nothing new for 8 s
        assert!(may_end_explorer(true, s(9), false, 0, q));
        assert!(!may_end_explorer(false, s(30), false, 0, q)); // something still missing
        assert!(may_end_explorer(false, s(90), false, 3, q)); // grace over, whatever is missing
        // everything we watch is running: after Explorer's startup delay, longer with shortcuts we cannot watch
        assert!(!may_end_explorer(false, s(9), true, 0, q));
        assert!(may_end_explorer(false, s(15), true, 0, q));
        assert!(!may_end_explorer(false, s(20), true, 1, q));
        assert!(may_end_explorer(false, s(30), true, 1, q));
    }
    #[test]
    fn waits_while_explorer_still_starts_programs() {
        // #159: the markers are written before Explorer starts the programs; ending it then lost the rest of the pass
        let recent = Duration::from_secs(2);
        assert!(!may_end_explorer(true, Duration::from_secs(20), true, 0, recent));
        assert!(!may_end_explorer(false, Duration::from_secs(90), false, 0, recent));
        assert!(!may_end_explorer(false, Duration::from_secs(30), true, 1, recent));
    }
    #[test]
    fn notices_each_program_explorer_starts() {
        let t0 = std::time::Instant::now();
        let (t1, t2, t3) = (t0 + Duration::from_secs(3), t0 + Duration::from_secs(6), t0 + Duration::from_secs(9));
        let mut seen = vec![];
        assert_eq!(super::last_start(&mut seen, vec![10, 11], t0, t1), t1); // the first look: everything is new
        assert_eq!(super::last_start(&mut seen, vec![10, 11], t1, t2), t1); // nothing new
        assert_eq!(super::last_start(&mut seen, vec![11], t1, t2), t1); // one quit: still nothing new
        assert_eq!(super::last_start(&mut seen, vec![11, 12], t1, t3), t3); // a new one
    }
    #[test]
    fn watches_the_autostart_exes() {
        let list = [r#""C:\a b\Steam.exe" -silent"#.to_string(), r"C:\d\y.exe /background".to_string(), r#""C:\Users\u\Startup\x.lnk""#.to_string()];
        let (exes, untracked) = super::expected_autostart(&list);
        assert_eq!((exes.clone(), untracked), (vec!["steam.exe".to_string(), "y.exe".to_string()], 1));
        let running = [(1, "STEAM.EXE".to_string()), (2, "explorer.exe".to_string())];
        assert_eq!(super::missing_autostart(&exes, &running), ["y.exe"]);
        assert!(super::missing_autostart(&exes, &[(1, "steam.exe".into()), (3, "y.exe".into())]).is_empty());
        // Squirrel: the app it starts, not Update.exe
        let sq = [r#"C:\Users\u\AppData\Local\Discord\Update.exe --processStart Discord.exe"#.to_string(), r#""C:\S\Update.exe" --processStart "slack.exe" --process-start-args "--startup""#.to_string()];
        assert_eq!(super::expected_autostart(&sq).0, ["discord.exe", "slack.exe"]);
    }
    #[test]
    fn finds_the_exe_in_run_commands() {
        assert_eq!(exe_path(r#""C:\a b\x.exe" --hidden"#).as_deref(), Some(r"C:\a b\x.exe"));
        assert_eq!(exe_path(r"C:\d\y.exe /background").as_deref(), Some(r"C:\d\y.exe"));
        assert_eq!(exe_path("script.bat"), None);
        assert!(exe_path(r"%windir%\system32\z.exe").unwrap().to_lowercase().ends_with(r"system32\z.exe"));
    }
    #[test]
    fn reads_run_values() {
        let sz = |n: &str, ty: u32, s: &str| (n.to_string(), ty, s.encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>());
        let vals = [sz("Foo", 1, "foo.exe --x"), sz("Bar", 2, "%APPDATA%\\bar.exe"), sz("Empty", 1, " "), ("Bin".into(), 3, vec![1, 2])];
        let named = super::parse_run_named(&vals);
        assert_eq!(named.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["foo.exe --x", "%APPDATA%\\bar.exe"]);
        assert_eq!(super::parse_run_named(&[sz("Steam Client", 1, "\"C:\\s\\steam.exe\" -silent")]), [("Steam Client".to_string(), "\"C:\\s\\steam.exe\" -silent".to_string())]);
    }
    #[test]
    fn reads_task_managers_disabled_entries() {
        let b = |n: &str, d: &[u8]| (n.to_string(), 3u32, d.to_vec());
        let out = [b("Discord", &[3, 0, 0, 0, 0x6A]), b("OneDrive", &[2, 0, 0, 0]), b("Spotify Web", &[7, 0, 0, 0, 0xFF]), b("Odd", &[6]), b("Junk", &[]), ("Sz".into(), 1, vec![3, 0])];
        let off = super::parse_disabled(&out);
        assert!(off.contains("discord") && off.contains("spotify web"));
        assert!(!off.contains("onedrive") && !off.contains("odd") && !off.contains("junk"));
    }
    #[test]
    fn component_names_round_trip() {
        for name in ["taskbar", "explorer", "desktop", "settings", "taskmgr", "photoview", "hotkeys"] {
            let comp = super::parse_comp(name).unwrap();
            assert_eq!(super::comp_name(comp), name);
            assert_eq!(super::comp_from_id(comp as usize).map(super::comp_name), Some(name));
        }
        assert!(super::parse_comp("nope").is_none());
        assert!(super::comp_from_id(999).is_none());
        assert_eq!(super::desktop_args(vec![]), ["--desktop"]);
        assert_eq!(super::desktop_args(vec!["--desktop".into()]), ["--desktop"]);
    }
}
