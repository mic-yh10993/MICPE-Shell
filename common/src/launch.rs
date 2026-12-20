//! Starting things the way the shell does, without relying on Explorer being the shell.
//!
//! `explorer.exe <target>` is how WinRust hands most targets over: it starts paths, shortcuts, shell addresses and protocol
//! URIs (`ms-settings:`) with the desktop user's normal, unelevated token. A program is the exception — Explorer treats it
//! as a path to show, and when Explorer is not the shell (WinRust replaces it: see `rust-explorer`) the command only opens
//! a folder window and Windows never starts the program. That is why "Terminal" in the Win+X menu opened the file manager,
//! and why the installer's own "start it now" steps started nothing at all.
//!
//! [`program`] starts those the way Explorer would. From an elevated caller (the bar runs as admin, so does the installer)
//! the program gets the session's own token, borrowed from sihost.exe (or Explorer), so it can still ask UAC for more.
//! `runas /trustlevel:0x20000` made a "basic user" token out of the caller's admin one instead, and UAC cannot raise that:
//! an app opened from the bar that asked for admin rights got a copy without them, quietly (WinRust Disk relaunched
//! itself that way forever). Other callers keep `runas /trustlevel`; ShellExecuteW is the last resort.
//!
//! v0.7.8 (field fix): in WinPE the shell runs in the SYSTEM session, where the token-borrowing routes and
//! ShellExecuteEx's association machinery fail with ERROR_NO_TOKEN (1008) — double-clicking a .txt file did
//! nothing. [`open_file`] therefore resolves the file association itself (registry ProgID -> shell\open\command,
//! %1 substituted) and starts the program with a plain CreateProcess, which needs no user token at all.
//! ShellExecuteEx stays only as a logged last resort. In PE, [`program`] takes the same direct route.
//! GPL-3.0-or-later.

use std::process::Command;

/// CreateProcessW flag: no console window for the helper.
const NO_WINDOW: u32 = 0x0800_0000;

/// The extensions Explorer, not being the shell, opens as a folder instead of starting the program.
const PROGRAM_EXTS: [&str; 7] = ["exe", "com", "scr", "bat", "cmd", "msc", "cpl"];

/// One line per launch decision into %TEMP%\micpe-open.log (the log
/// the core's open chain and the Rust explorer already write; CI
/// greps it for `open-file ... ok=1`). Best-effort only.
pub fn open_log(msg: &str) {
    use std::io::Write;
    let dir = std::env::var_os("TEMP")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = dir.join("micpe-open.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "launch: {msg}");
    }
}

fn ext_of(target: &str) -> String {
    match target.trim().trim_matches('"').rsplit_once('.') {
        Some((_, ext)) => ext.trim().to_ascii_lowercase(),
        None => String::new(),
    }
}

/// True for the targets [`program`] has to start itself: `wt.exe`, `taskmgr.exe`, `devmgmt.msc`, `powercfg.cpl`, a `.bat`.
pub fn is_program(target: &str) -> bool {
    let t = target.trim().trim_matches('"');
    if t.is_empty() || is_uri(t) {
        return false;
    }
    PROGRAM_EXTS.contains(&ext_of(t).as_str())
}

/// A protocol URI or a shell address: the shell's, even when its host name ends in `.com` like an exe would.
fn is_uri(t: &str) -> bool {
    if t.contains("://") || t.starts_with("::") {
        return true;
    }
    match t.find(':') {
        Some(i)
            if (1..8).contains(&i)
                && !(i == 1 && (t[i + 1..].starts_with('\\') || t[i + 1..].starts_with('/'))) =>
        {
            t[..i]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
        }
        _ => false,
    }
}

/// Starts a program with the desktop user's normal token, without a UAC prompt: true when something was started.
/// `runas` starts executables only (it cannot pass them arguments), so the console and control-panel files go through the
/// shell's own association, which is also where their elevation comes from.
///
/// v0.7.8: in WinPE there is no desktop user token to borrow (the
/// session is SYSTEM); the token routes fail with ERROR_NO_TOKEN, so
/// PE starts the program directly with CreateProcess.
pub fn program(target: &str) -> bool {
    use std::os::windows::process::CommandExt;
    let target = target.trim().trim_matches('"');
    if target.is_empty() {
        return false;
    }
    if matches!(ext_of(target).as_str(), "exe" | "com" | "scr") {
        if crate::is_pe() {
            return spawn_direct(target, &[]);
        }
        if elevated() && as_session_user(&format!("\"{target}\"")) {
            return true;
        }
        if Command::new("runas")
            .args(["/trustlevel:0x20000", target])
            .creation_flags(NO_WINDOW)
            .spawn()
            .is_ok()
        {
            return true;
        }
    }
    shell_execute(target)
}

/// Plain CreateProcess through std::process: inherits the caller's
/// token (SYSTEM in PE), which is exactly what a PE shell wants.
fn spawn_direct(program: &str, args: &[String]) -> bool {
    match Command::new(program).args(args).spawn() {
        Ok(child) => {
            open_log(&format!(
                "spawn-direct prog='{program}' args={args:?} pid={} ok=1",
                child.id()
            ));
            true
        }
        Err(e) => {
            open_log(&format!(
                "spawn-direct prog='{program}' args={args:?} ok=0 err={e} os={:?}",
                e.raw_os_error()
            ));
            false
        }
    }
}

/// This process really has admin rights: the Administrators group is on. The "basic user" token says it is elevated too
/// (High integrity), but there the group is deny-only.
fn elevated() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

/// Starts `cmdline` with the token of the session's own shell host (sihost.exe, always there and never elevated; Explorer
/// when it is missing): the token a program started from the desktop gets. Needs an elevated caller (CreateProcessWithTokenW
/// wants SeImpersonatePrivilege). False when nothing was started.
fn as_session_user(cmdline: &str) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{
            DuplicateTokenEx, SecurityImpersonation, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
            TOKEN_QUERY, TokenPrimary,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            RemoteDesktop::ProcessIdToSessionId,
            Threading::{
                CREATE_UNICODE_ENVIRONMENT, CreateProcessWithTokenW, OpenProcess, OpenProcessToken,
                PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW,
            },
        },
    };
    const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    unsafe {
        let mut mine = 0u32;
        ProcessIdToSessionId(std::process::id(), &mut mine);
        // the donors in this session, sihost first
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return false;
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut donors: Vec<(u8, u32)> = vec![];
        let mut more = Process32FirstW(snap, &mut pe) != 0;
        while more {
            let name = String::from_utf16_lossy(
                &pe.szExeFile[..pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(0)],
            )
            .to_lowercase();
            let rank = match name.as_str() {
                "sihost.exe" => Some(0),
                "explorer.exe" => Some(1),
                _ => None,
            };
            let mut s = u32::MAX;
            if let Some(r) = rank
                && ProcessIdToSessionId(pe.th32ProcessID, &mut s) != 0
                && s == mine
            {
                donors.push((r, pe.th32ProcessID));
            }
            more = Process32NextW(snap, &mut pe) != 0;
        }
        CloseHandle(snap);
        donors.sort();
        let dir = std::env::var("USERPROFILE")
            .map(|d| wide(&d))
            .unwrap_or_else(|_| vec![0]);
        for (_, pid) in donors {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if p.is_null() {
                continue;
            }
            let (mut tok, mut prim): (HANDLE, HANDLE) =
                (std::ptr::null_mut(), std::ptr::null_mut());
            let got = OpenProcessToken(
                p,
                TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY,
                &mut tok,
            ) != 0;
            CloseHandle(p);
            if !got {
                continue;
            }
            let dup = DuplicateTokenEx(
                tok,
                MAXIMUM_ALLOWED,
                std::ptr::null(),
                SecurityImpersonation,
                TokenPrimary,
                &mut prim,
            ) != 0;
            CloseHandle(tok);
            if !dup {
                continue;
            }
            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = size_of::<STARTUPINFOW>() as u32;
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let mut cmd = wide(cmdline);
            let ok = CreateProcessWithTokenW(
                prim,
                0,
                std::ptr::null(),
                cmd.as_mut_ptr(),
                CREATE_UNICODE_ENVIRONMENT,
                std::ptr::null(),
                dir.as_ptr(),
                &si,
                &mut pi,
            ) != 0;
            CloseHandle(prim);
            if ok {
                CloseHandle(pi.hProcess);
                CloseHandle(pi.hThread);
                return true;
            }
        }
        false
    }
}

/// The shell's own "open" association: the last resort, and the normal way for `.msc` / `.cpl` / `.bat`.
/// v0.7.8: failures are logged with the ShellExecute error code and
/// GetLastError instead of dying silently (ERROR_NO_TOKEN in the
/// SYSTEM session was invisible before).
fn shell_execute(target: &str) -> bool {
    use windows_sys::Win32::{
        Foundation::GetLastError,
        UI::Shell::{SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW, ShellExecuteExW},
        UI::WindowsAndMessaging::SW_SHOWNORMAL,
    };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("open"), wide(target));
    unsafe {
        let mut sei: SHELLEXECUTEINFOW = std::mem::zeroed();
        sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_FLAG_NO_UI;
        sei.lpVerb = verb.as_ptr();
        sei.lpFile = file.as_ptr();
        sei.nShow = SW_SHOWNORMAL as i32;
        let ok = ShellExecuteExW(&mut sei) != 0;
        if !ok {
            let err = GetLastError();
            open_log(&format!(
                "shell-execute target='{target}' ok=0 lasterr={err} hinst={}",
                sei.hInstApp as isize
            ));
        } else {
            open_log(&format!("shell-execute target='{target}' ok=1"));
        }
        ok
    }
}

// ---------------------------------------------------------------------------
// v0.7.8: token-free file association open (the PE double-click path)
// ---------------------------------------------------------------------------

/// Expand %VAR% references from the process environment; unknown
/// variables are left as-is (the spawn then fails loudly in the log).
fn expand_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        match tail.find('%') {
            Some(j) => {
                let var = &tail[..j];
                match std::env::var(var) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(var);
                        out.push('%');
                    }
                }
                rest = &tail[j + 1..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Split a command template into tokens, honouring double quotes
/// (the quotes themselves are dropped; std::process re-quotes).
fn split_command(template: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut has = false;
    for c in template.chars() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                has = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has {
                    tokens.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        tokens.push(cur);
    }
    tokens
}

/// Substitute the shell placeholders of an open-command template:
/// %1 / %L / %l the file, %* the remaining files (empty once %1
/// already consumed the one file we open, so the batfile
/// `"%1" %*` shape does not pass the batch to itself), %V the
/// file's folder, %% a literal %. Returns true when a placeholder
/// consumed the file.
fn substitute(token: &str, file: &str, already_consumed: bool) -> (String, bool) {
    let parent = std::path::Path::new(file)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| file.to_string());
    let mut out = String::with_capacity(token.len());
    let mut consumed = false;
    let mut chars = token.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('1') | Some('L') | Some('l') => {
                out.push_str(file);
                consumed = true;
            }
            Some('*') => {
                if !already_consumed && !consumed {
                    out.push_str(file);
                }
                consumed = true;
            }
            Some('V') => {
                out.push_str(&parent);
                consumed = true;
            }
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    (out, consumed)
}

/// Parse a shell\open\command template for `file` into
/// (program, args). Environment variables expand per token (after
/// splitting, so a quoted "%ProgramFiles%\..." stays one token).
/// When no placeholder consumes the file, it is appended as the
/// last argument (the shell's behaviour for bare commands).
pub fn parse_open_command(template: &str, file: &str) -> Option<(String, Vec<String>)> {
    let tokens = split_command(template);
    let (first, rest) = tokens.split_first()?;
    let (program, mut consumed) = substitute(&expand_env(first), file, false);
    if program.trim().is_empty() {
        return None;
    }
    let mut args = Vec::new();
    for t in rest {
        let expanded = expand_env(t);
        let (a, c) = substitute(&expanded, file, consumed);
        consumed |= c;
        // a bare %* that expanded to nothing leaves no argument
        if a.is_empty() && expanded.trim() == "%*" {
            continue;
        }
        args.push(a);
    }
    if !consumed {
        args.push(file.to_string());
    }
    Some((program, args))
}

fn reg_text(path: &str, name: &str) -> Option<String> {
    crate::reg::get_text(path, name)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The open-command template registered for a ProgID: the default
/// verb's command (HKCR\<ProgID>\shell default value), else
/// shell\open\command.
fn progid_open_command(progid: &str) -> Option<(String, String)> {
    let verb = reg_text(&format!(r"HKCR\{progid}\shell"), "").unwrap_or_else(|| "open".to_string());
    if let Some(cmd) = reg_text(&format!(r"HKCR\{progid}\shell\{verb}\command"), "") {
        return Some((cmd, format!(r"HKCR\{progid}\shell\{verb}\command")));
    }
    if verb != "open" {
        if let Some(cmd) = reg_text(&format!(r"HKCR\{progid}\shell\open\command"), "") {
            return Some((cmd, format!(r"HKCR\{progid}\shell\open\command")));
        }
    }
    None
}

/// The registered open command for an extension (no dot), resolved
/// the way the shell resolves it, minus the token machinery:
/// UserChoice ProgID, HKCR\<ext> ProgID, the extension's own
/// shell\open\command, SystemFileAssociations (extension, then
/// perceived type). Returns (template, source) for the log.
fn association_command(ext: &str) -> Option<(String, String)> {
    let extd = format!(".{}", ext.to_lowercase());
    if let Some(progid) = reg_text(
        &format!(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{extd}\UserChoice"
        ),
        "ProgId",
    ) {
        if let Some(r) = progid_open_command(&progid) {
            return Some((r.0, format!("UserChoice {}", r.1)));
        }
    }
    if let Some(progid) = reg_text(&format!(r"HKCR\{extd}"), "") {
        if let Some(r) = progid_open_command(&progid) {
            return Some(r);
        }
    }
    if let Some(cmd) = reg_text(&format!(r"HKCR\{extd}\shell\open\command"), "") {
        return Some((cmd, format!(r"HKCR\{extd}\shell\open\command")));
    }
    if let Some(cmd) = reg_text(
        &format!(r"HKCR\SystemFileAssociations\{extd}\shell\open\command"),
        "",
    ) {
        return Some((
            cmd,
            format!(r"HKCR\SystemFileAssociations\{extd}\shell\open\command"),
        ));
    }
    if let Some(perceived) = reg_text(&format!(r"HKCR\{extd}"), "PerceivedType") {
        if let Some(cmd) = reg_text(
            &format!(r"HKCR\SystemFileAssociations\{perceived}\shell\open\command"),
            "",
        ) {
            return Some((
                cmd,
                format!(r"HKCR\SystemFileAssociations\{perceived}\shell\open\command"),
            ));
        }
    }
    None
}

fn quote_arg(a: &str) -> String {
    if a.is_empty() || a.contains([' ', '\t', '"']) {
        format!("\"{}\"", a.replace('"', "\\\""))
    } else {
        a.to_string()
    }
}

/// Start (program, args) with CreateProcess. A .bat/.cmd program
/// (the batfile "%1" template) is wrapped in cmd.exe /C, an .msi
/// in msiexec /i — CreateProcess cannot start those directly.
fn spawn_resolved(program: &str, args: &[String], cwd: Option<&str>) -> bool {
    use std::os::windows::process::CommandExt;
    let ext = ext_of(program);
    let mut cmd = match ext.as_str() {
        "bat" | "cmd" => {
            let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
            let mut c = Command::new(format!(r"{sys}\System32\cmd.exe"));
            let inner = std::iter::once(quote_arg(program))
                .chain(args.iter().map(|a| quote_arg(a)))
                .collect::<Vec<_>>()
                .join(" ");
            c.arg("/C").raw_arg(inner);
            c
        }
        "msi" => {
            let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
            let mut c = Command::new(format!(r"{sys}\System32\msiexec.exe"));
            c.arg("/i").arg(program).args(args);
            c
        }
        _ => {
            let mut c = Command::new(program);
            c.args(args);
            c
        }
    };
    if let Some(d) = cwd {
        if !d.is_empty() {
            cmd.current_dir(d);
        }
    }
    match cmd.spawn() {
        Ok(child) => {
            open_log(&format!(
                "spawn prog='{program}' args={args:?} pid={} ok=1",
                child.id()
            ));
            true
        }
        Err(e) => {
            open_log(&format!(
                "spawn prog='{program}' args={args:?} ok=0 err={e} os={:?}",
                e.raw_os_error()
            ));
            false
        }
    }
}

/// Open a file with its registered association, without any token
/// dependency: the association is resolved from the registry and
/// the program started with CreateProcess (the SYSTEM-session-safe
/// route). Executables start directly; a .txt with no association
/// falls back to Notepad; ShellExecuteEx is the logged last resort.
/// Shortcuts (.lnk) are resolved by the explorer before calling
/// this (it owns the IShellLinkW machinery); a bare .lnk here goes
/// to the ShellExecuteEx fallback.
pub fn open_file(path: &str) -> bool {
    let path = path.trim().trim_matches('"');
    if path.is_empty() {
        open_log("open-file empty path ok=0");
        return false;
    }
    let cwd = std::path::Path::new(path)
        .parent()
        .map(|p| p.to_string_lossy().into_owned());
    let ext = ext_of(path);
    // programs start themselves
    if matches!(ext.as_str(), "exe" | "com" | "scr") {
        let ok = if crate::is_pe() {
            spawn_resolved(path, &[], cwd.as_deref())
        } else {
            program(path)
        };
        open_log(&format!(
            "open-file path='{path}' route=program ok={}",
            ok as u8
        ));
        return ok;
    }
    if ext != "lnk" {
        if let Some((template, source)) = association_command(&ext) {
            if let Some((prog, args)) = parse_open_command(&template, path) {
                let ok = spawn_resolved(&prog, &args, cwd.as_deref());
                open_log(&format!(
                    "open-file path='{path}' route=assoc source={source} prog='{prog}' ok={}",
                    ok as u8
                ));
                if ok {
                    return true;
                }
                // association program missing/broken: fall through to
                // the text fallback / ShellExecuteEx, logged above
            } else {
                open_log(&format!(
                    "open-file path='{path}' route=assoc source={source} parse-failed template='{template}'"
                ));
            }
        } else {
            open_log(&format!(
                "open-file path='{path}' route=assoc none ext={ext}"
            ));
        }
    }
    // text fallback: a PE image whose txtfile association is missing
    // still opens .txt in Notepad (the field failure was exactly a
    // dead double-click on .txt)
    if matches!(ext.as_str(), "txt" | "log" | "ini" | "md" | "text") {
        let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        for cand in [
            format!(r"{sys}\System32\notepad.exe"),
            format!(r"{sys}\notepad.exe"),
            "notepad.exe".to_string(),
        ] {
            if cand == "notepad.exe" || std::path::Path::new(&cand).is_file() {
                if spawn_resolved(&cand, &[path.to_string()], cwd.as_deref()) {
                    open_log(&format!(
                        "open-file path='{path}' route=notepad prog='{cand}' ok=1"
                    ));
                    return true;
                }
            }
        }
        open_log(&format!("open-file path='{path}' route=notepad ok=0"));
    }
    let ok = shell_execute(path);
    open_log(&format!(
        "open-file path='{path}' route=shellexecute ok={}",
        ok as u8
    ));
    ok
}

#[cfg(test)]
mod tests {
    use super::{is_program, parse_open_command};

    #[test]
    fn programs_are_told_from_shell_targets() {
        for p in [
            "wt.exe",
            "taskmgr.exe",
            r"C:\Windows\System32\taskmgr.exe",
            "devmgmt.msc",
            "powercfg.cpl",
        ] {
            assert!(is_program(p), "{p} is a program");
        }
        // these go through explorer.exe like before: it hands them to the shell without needing to be the shell
        for p in [
            "shell:MyComputerFolder",
            "ms-settings:",
            "https://example.com",
            r"C:\Users",
            "app.lnk",
            "regedit",
        ] {
            assert!(!is_program(p), "{p} is not a program");
        }
    }

    #[test]
    fn open_command_templates_parse() {
        // the txtfile association shape: bare %1
        let (prog, args) =
            parse_open_command(r"%SystemRoot%\system32\NOTEPAD.EXE %1", r"C:\a b\notes.txt")
                .unwrap();
        assert!(
            prog.to_lowercase().ends_with(r"system32\notepad.exe"),
            "{prog}"
        );
        assert_eq!(args, vec![r"C:\a b\notes.txt".to_string()]);
        // quoted program with spaces + quoted "%1"
        let (prog, args) =
            parse_open_command(r#""C:\Program Files\App\app.exe" /open "%1""#, r"D:\x.dat")
                .unwrap();
        assert_eq!(prog, r"C:\Program Files\App\app.exe");
        assert_eq!(args, vec!["/open".to_string(), r"D:\x.dat".to_string()]);
        // %* consumes the file
        let (_, args) = parse_open_command(r"app.exe %*", r"D:\x.dat").unwrap();
        assert_eq!(args, vec![r"D:\x.dat".to_string()]);
        // no placeholder: the file is appended
        let (_, args) = parse_open_command(r"app.exe /flag", r"D:\x.dat").unwrap();
        assert_eq!(args, vec!["/flag".to_string(), r"D:\x.dat".to_string()]);
        // batfile shape: the file itself is the program, %* adds nothing
        let (prog, args) = parse_open_command(r#""%1" %*"#, r"C:\run me.bat").unwrap();
        assert_eq!(prog, r"C:\run me.bat");
        assert!(args.is_empty(), "{args:?}");
        // rundll32 comma token stays intact
        let (prog, args) =
            parse_open_command(r"rundll32.exe shell32,Control_RunDLL %1", r"C:\x.cpl").unwrap();
        assert_eq!(prog, "rundll32.exe");
        assert_eq!(
            args,
            vec![
                "shell32,Control_RunDLL".to_string(),
                r"C:\x.cpl".to_string()
            ]
        );
        // embedded placeholder inside a token
        let (_, args) = parse_open_command(r"app.exe --file=%1", r"D:\x.dat").unwrap();
        assert_eq!(args, vec![r"--file=D:\x.dat".to_string()]);
        assert!(parse_open_command("", r"D:\x.dat").is_none());
        assert!(parse_open_command("   ", r"D:\x.dat").is_none());
    }
}
