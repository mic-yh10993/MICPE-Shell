mod hotkeys;
mod saver;
mod watchdog;

pub fn run() -> i32 { run_with_args(winrust_common::host::args()) }

pub fn run_with_args(args: Vec<String>) -> i32 {
    winrust_common::host::set_args(args);
    let a: Vec<String> = winrust_common::host::argv().into_iter().skip(1).collect();
    let code = match a.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["saver", m @ ("on" | "off")] => saver::run(*m == "on"),
        ["hotkeys"] | [] => {
            // one hook per session: the copy in Program Files and the one in the user folder must not both run (keys would fire twice)
            unsafe {
                use windows_sys::Win32::{Foundation::{ERROR_ALREADY_EXISTS, GetLastError}, System::Threading::CreateMutexW};
                let name: Vec<u16> = "Local\\reshell-hotkeys\0".encode_utf16().collect();
                CreateMutexW(std::ptr::null(), 0, name.as_ptr());
                if GetLastError() == ERROR_ALREADY_EXISTS { return 0; } // hosted, this thread just ends; the shell process must not exit
            }
            unsafe { windows_sys::Win32::System::Console::FreeConsole() }; // console exe, but the hook needs no window
            std::thread::spawn(watchdog::run); // brings the taskbar back if topbar dies
            hotkeys::run() // no args: started by the launcher/Run key
        }
        _ => {
            eprintln!("usage: reshell saver on|off | hotkeys (default)");
            2
        }
    };
    code
}
