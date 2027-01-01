#[macro_use]
extern crate winrust_common;
mod app;
mod data;
mod draw;
mod gpu;
mod hw;
mod model;
mod net;
mod perf;
mod res;
mod startup;
mod store;
mod suspect;
mod sys;
mod ui;

use app::*;
use data::*;
use model::*;
use native_windows_gui as nwg;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};
use ui::*;
use winapi::um::winuser::*;

/// Самопроверка ETW: сессия + трафик через localhost + чтение счётчиков своего процесса. Результат — в файл.
fn net_selftest(out: &str) {
    use std::io::{Read, Write};
    let report = (|| -> Result<String, String> {
        let ses = net::start().ok_or(t!("не удалось запустить ETW-сессию (нужны права администратора)", "could not start the ETW session (administrator rights needed)", ja: "ETW セッションを開始できませんでした (管理者権限が必要です)", pt: "não foi possível iniciar a sessão ETW (são necessários direitos de administrador)", zh: "无法启动 ETW 会话（需要管理员权限）"))?;
        std::thread::sleep(Duration::from_millis(500));
        let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let addr = l.local_addr().map_err(|e| e.to_string())?;
        let srv = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut buf = vec![0u8; 100_000];
            let mut got = 0;
            while got < 200_000 {
                match c.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => got += n,
                }
            }
        });
        let mut c = std::net::TcpStream::connect(addr).map_err(|e| e.to_string())?;
        c.write_all(&vec![7u8; 200_000]).map_err(|e| e.to_string())?;
        drop(c);
        let _ = srv.join();
        std::thread::sleep(Duration::from_secs(2));
        let me = std::process::id();
        let all = net::drain();
        net::stop(ses);
        let (rx, tx) = all.get(&me).copied().unwrap_or((0, 0));
        Ok(tf!("pid={me} принято={rx} отправлено={tx} процессов_в_данных={}", "pid={me} received={rx} sent={tx} processes_in_data={}", ja: "pid={me} 受信={rx} 送信={tx} データ内のプロセス={}", pt: "pid={me} recebido={rx} enviado={tx} processos_nos_dados={}", zh: "pid={me} received={rx} sent={tx} processes_in_data={}", all.len()))
    })();
    let _ = std::fs::write(out, report.unwrap_or_else(|e| tf!("ОШИБКА: {e}", "ERROR: {e}", ja: "エラー: {e}", pt: "ERRO: {e}", zh: "错误：{e}")));
}

fn xy(l: isize) -> (i32, i32) {
    ((l & 0xFFFF) as i16 as i32, ((l >> 16) & 0xFFFF) as i16 as i32)
}

/// The core's config-reload broadcast (Settings rewrites
/// MICPEShellthemes.mic and posts this to every top-level window).
fn reload_msg() -> u32 {
    static M: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    match M.load(std::sync::atomic::Ordering::Relaxed) {
        0 => {
            let n: Vec<u16> = "MICPE_ShellReloadConfig\0".encode_utf16().collect();
            let m = unsafe { winapi::um::winuser::RegisterWindowMessageW(n.as_ptr()) };
            M.store(m, std::sync::atomic::Ordering::Relaxed);
            m
        }
        m => m,
    }
}

/// Если диспетчер уже запущен (именованный мьютекс жив), показывает его окно (даже спрятанное в трей) и возвращает true.
/// Мьютекс держится до конца процесса: его хэндл намеренно не закрываем.
fn bring_running_forward(hidden: bool) -> bool {
    use winapi::um::{errhandlingapi::GetLastError, synchapi::CreateMutexW};
    let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    unsafe {
        CreateMutexW(std::ptr::null_mut(), 0, w("Local\\RTaskMgrWindow").as_ptr());
        if GetLastError() != winapi::shared::winerror::ERROR_ALREADY_EXISTS {
            return false;
        }
        if hidden {
            return true; // автозагрузка, а диспетчер уже открыт: второй значок в трее не нужен
        }
        let title = w(t!("Диспетчер задач", "Task Manager", ja: "タスク マネージャー", pt: "Gerenciador de Tarefas", zh: "任务管理器"));
        let h = FindWindowW(w("NativeWindowsGuiWindow").as_ptr(), title.as_ptr());
        if h.is_null() {
            return false; // окна не нашли (у первой копии другой язык): лучше второе окно, чем никакого
        }
        ShowWindow(h, if IsIconic(h) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(h);
        true
    }
}

pub fn run() { run_with_args(winrust_common::host::args()) }

pub fn run_with_args(args: Vec<String>) {
    winrust_common::host::set_args(args);
    if let Some(i) = winrust_common::host::argv().into_iter().position(|a| a == "--net-selftest")
        && let Some(out) = winrust_common::host::argv().into_iter().nth(i + 1) {
            return net_selftest(&out);
        }
    let args: Vec<String> = winrust_common::host::argv().into_iter().skip(1).collect();
    // повторный вызов с правами администратора из start_real_taskmgr: только открыть системный диспетчер
    if args.first().is_some_and(|a| a == "--real-taskmgr") {
        sys::start_real_taskmgr(&args[1..].join(" "), false);
        return;
    }
    // Без прав администратора диспетчер не закроет защищённые процессы (Malwarebytes и т.п.): перезапускаемся через
    // задачу планировщика — с правами и без UAC. "--tray" передаём файлом: у задачи нет аргументов.
    let tray_flag = store::dir().join("tray.flag");
    if !sys::is_admin() {
        if args.iter().any(|a| a == "--tray") {
            let _ = std::fs::create_dir_all(store::dir());
            let _ = std::fs::write(&tray_flag, "");
        }
        if sys::run_elevated_task() {
            return;
        }
        let _ = std::fs::remove_file(&tray_flag);
    }
    let ifeo = sys::taskmgr_args(&args); // Some = нас запустили вместо taskmgr.exe
    // Мы подменяем системный диспетчер: если упадём, Ctrl+Shift+Esc не должен остаться без ответа.
    // (panic = "abort" всё равно сначала вызывает этот хук.)
    let fallback_args = ifeo.clone().unwrap_or_default();
    // hosted, a process-wide panic hook would pollute the whole shell process: only the standalone exe installs it
    if !winrust_common::host::hosted() {
        std::panic::set_hook(Box::new(move |info| {
            let dir = store::dir();
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("crash.log"), format!("{info}\n{}", std::backtrace::Backtrace::force_capture()));
            sys::start_real_taskmgr(&fallback_args, true);
        }));
    }
    let hidden = args.iter().any(|a| a == "--tray") || (sys::is_admin() && std::fs::remove_file(&tray_flag).is_ok()); // запуск из автозагрузки: сразу в трей
    if bring_running_forward(hidden) {
        return; // одно окно, как у системного диспетчера: каждый Ctrl+Shift+Esc не плодит копии (#172)
    }
    nwg::enable_visual_styles();
    nwg::init().expect("не удалось инициализировать Win32");
    let scale = nwg::scale_factor();
    let mut font = nwg::Font::default();
    nwg::Font::builder().family("Segoe UI").size(17).build(&mut font).unwrap();
    nwg::Font::set_global_default(Some(font));

    let mut cfg = store::load();
    // the saved/default rectangle must fit the work area (a 1000x740 default at 150,60 overflows small screens)
    unsafe {
        let mut wa: winapi::shared::windef::RECT = std::mem::zeroed();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut _, 0) != 0 {
            let (aw, ah) = ((wa.right - wa.left).max(320), (wa.bottom - wa.top).max(240));
            cfg.size = (cfg.size.0.min(aw as u32), cfg.size.1.min(ah as u32));
            cfg.pos = (
                cfg.pos.0.clamp(wa.left, (wa.right - cfg.size.0 as i32).max(wa.left)),
                cfg.pos.1.clamp(wa.top, (wa.bottom - cfg.size.1 as i32).max(wa.top)),
            );
        }
    }
    // MICPE-Shell v0.7.8: no Startup page any more, so a `/startup`
    // invocation (Settings' old route) lands on the saved page.
    let page = NAV.get(cfg.view).map_or(Page::Processes, |n| n.0);

    // v0.7.9: window/tray icons load straight from this exe's
    // own icon resource (app.rc id 1, embedded by build.rs).
    // NWG's EmbedResource route is gone with the embed-resource
    // feature, so the exe carries exactly one icon resource
    // set - ours - and the shell's extraction sees the same
    // pixels this window shows. The HICONs are process-lifetime
    // (window + tray), so they are deliberately not destroyed.
    let load_icon = |out: &mut nwg::Icon, size: (u32, u32)| {
        let hicon = unsafe {
            LoadImageW(
                winapi::um::libloaderapi::GetModuleHandleW(std::ptr::null()),
                1 as *const u16, // MAKEINTRESOURCE(1): app.rc icon id
                IMAGE_ICON,
                size.0 as i32,
                size.1 as i32,
                LR_DEFAULTCOLOR,
            )
        };
        if !hicon.is_null() {
            out.handle = hicon;
        } else {
            nwg::Icon::builder().source_system(Some(nwg::OemIcon::Information)).build(out).unwrap();
        }
    };
    let (mut icon_big, mut tray_icon) = (nwg::Icon::default(), nwg::Icon::default());
    load_icon(&mut icon_big, (32, 32));
    load_icon(&mut tray_icon, (16, 16));

    let mut win = nwg::Window::default();
    nwg::Window::builder()
        .flags(if hidden { nwg::WindowFlags::MAIN_WINDOW } else { nwg::WindowFlags::MAIN_WINDOW | nwg::WindowFlags::VISIBLE })
        .icon(Some(&icon_big))
        .size((cfg.size.0 as i32, cfg.size.1 as i32))
        .position(cfg.pos)
        .title(t!("Диспетчер задач", "Task Manager", ja: "タスク マネージャー", pt: "Gerenciador de Tarefas", zh: "任务管理器"))
        .build(&mut win)
        .unwrap();
    let mut search = nwg::TextInput::default();
    nwg::TextInput::builder()
        .parent(&win)
        .placeholder_text(Some(t!("Введите имя, издателя или PID для поиска", "Type a name, publisher or PID to search", ja: "名前、発行元、または PID を入力して検索", pt: "Digite um nome, editor ou PID para pesquisar", zh: "输入名称、发布者或 PID 进行搜索")))
        .flags(nwg::TextInputFlags::VISIBLE | nwg::TextInputFlags::TAB_STOP)
        .position((0, 0))
        .size((300, 20))
        .build(&mut search)
        .unwrap();
    #[allow(deprecated)] // the plain WM_TIMER is all a 1-second refresh needs; AnimationTimer runs its own thread
    let mut timer = nwg::Timer::default();
    #[allow(deprecated)]
    nwg::Timer::builder().parent(&win).interval(1000).stopped(false).build(&mut timer).unwrap();
    let mut tray = nwg::TrayNotification::default();
    nwg::TrayNotification::builder().parent(&win).icon(Some(&tray_icon)).tip(Some(t!("Диспетчер задач (Rust)", "Task Manager (Rust)", ja: "タスク マネージャー (Rust)", pt: "Gerenciador de Tarefas (Rust)", zh: "任务管理器（Rust）"))).build(&mut tray).unwrap();

    let ui = Ui {
        page,
        nav_open: false,
        th: theme(true),
        rows: vec![],
        sel: None,
        expanded: HashSet::new(),
        sorts: HashMap::from([(Page::Processes, (cfg.sort.min(7), cfg.desc))]),
        search: String::new(),
        hit: Hit::None,
        mouse: (0, 0),
        scroll: 0.0,
        drag: None,
        perf_sel: draw::PerfKind::Cpu,
        toast: None,
        tip: None,
        lay: None,
        last_click: None,
    };
    let app = Rc::new(App {
        win,
        search,
        timer,
        tray,
        tray_icon,
        icon_big,
        data: RefCell::new(Data::new(cfg.clone())),
        ui: RefCell::new(ui),
        fonts: Fonts::new(scale),
        scale,
        edit_brush: Cell::new(0),
        search_rect: Cell::new(R::new(0, 0, 0, 0)),
        last_tick: Cell::new(Instant::now()),
    });
    app.apply_theme();
    app.tick();

    // горячая клавиша Ctrl+Alt+T
    let hwnd = app.win.handle.hwnd().unwrap();
    unsafe { RegisterHotKey(hwnd, 1, (MOD_CONTROL | MOD_ALT) as u32, b'T' as u32) };

    let a = app.clone();
    let _raw = nwg::bind_raw_event_handler(&app.win.handle, 0x10000, move |hwnd, msg, w, l| -> Option<isize> {
        // v0.7.8 theme sync: the unified-theme broadcasts (style
        // changed, config reload, WM_SETTINGCHANGE) re-read the
        // theme tokens and repaint this window in the new shade at
        // once; tick() re-checks once a second as a backstop.
        if msg == winrust_common::style::msg() || msg == reload_msg() || (msg == WM_SETTINGCHANGE && unsafe { winrust_common::style::is_theme_setting_change(l) }) {
            winrust_common::style::reload();
            a.apply_theme();
            return Some(0);
        }
        // Win11 caption: DWM's when composition exists, self-painted without DWM (no classic buttons)
        match msg {
            WM_NCPAINT => {
                unsafe { DefWindowProcW(hwnd, msg, w, l) };
                unsafe { winrust_common::style::caption::paint(hwnd as isize) };
                return Some(0);
            }
            WM_NCHITTEST => {
                if let Some(r) = unsafe { winrust_common::style::caption::hit(hwnd as isize, l) } { return Some(r); }
            }
            WM_NCMOUSEMOVE | WM_NCMOUSELEAVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONUP | WM_NCACTIVATE | WM_SETTEXT | WM_SETICON => {
                if let Some(r) = unsafe { winrust_common::style::caption::mouse(hwnd as isize, msg, w, l) } { return Some(r); }
            }
            _ => {}
        }
        match msg {
            WM_PAINT => {
                a.paint(hwnd);
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_GETMINMAXINFO => unsafe {
                let mmi = &mut *(l as *mut MINMAXINFO);
                mmi.ptMinTrackSize = winapi::shared::windef::POINT { x: (860.0 * a.scale) as i32, y: (560.0 * a.scale) as i32 };
                Some(0)
            },
            WM_SIZE => {
                a.invalidate();
                None
            }
            WM_MOUSEMOVE => {
                let (x, y) = xy(l);
                a.on_mouse_move(hwnd, x, y);
                None
            }
            WM_MOUSELEAVE => {
                a.on_mouse_leave();
                None
            }
            WM_LBUTTONDOWN => {
                let (x, y) = xy(l);
                a.on_lbutton_down(hwnd, x, y);
                Some(0)
            }
            WM_LBUTTONUP => {
                a.on_lbutton_up();
                None
            }
            WM_RBUTTONUP => {
                let (x, y) = xy(l);
                a.on_rbutton_up(hwnd, x, y);
                Some(0)
            }
            WM_MOUSEWHEEL => {
                a.on_wheel(((w >> 16) & 0xFFFF) as i16);
                Some(0)
            }
            WM_KEYDOWN => {
                a.on_key(hwnd, w as u32);
                None
            }
            WM_TIMER if w == 77 => {
                a.on_tip_timer(hwnd);
                Some(0)
            }
            WM_CTLCOLOREDIT => unsafe {
                // поле поиска: цвета как у плашки в шапке
                let th = a.ui.borrow().th;
                winapi::um::wingdi::SetTextColor(w as _, th.text.c());
                winapi::um::wingdi::SetBkColor(w as _, th.panel.c());
                Some(a.edit_brush.get())
            },
            WM_HOTKEY if w == 1 => {
                a.show_window();
                Some(0)
            }
            _ => None,
        }
    })
    .unwrap();

    let a = app.clone();
    let _h = nwg::full_bind_event_handler(&app.win.handle, move |evt, data, handle| {
        use nwg::Event as E;
        match evt {
            E::OnWindowClose => {
                if let nwg::EventData::OnWindowClose(_d) = data {
                    // closing the window quits the program (no "keep running in the tray" prompt)
                    a.quit();
                }
            }
            E::OnTimerTick => a.on_timer(),
            E::OnTextInput if handle == a.search.handle => a.on_search_changed(),
            E::OnMousePress(nwg::MousePressEvent::MousePressLeftUp) if handle == a.tray.handle => a.show_window(),
            E::OnContextMenu if handle == a.tray.handle => {
                let (x, y) = nwg::GlobalCursor::position();
                let items = a.tray_menu();
                if let Some(h) = a.win.handle.hwnd()
                    && let Some(act) = a.show_menu(h, &items, x, y)
                {
                    a.do_act(act);
                }
            }
            _ => {}
        }
    });
    nwg::dispatch_thread_events();
}
