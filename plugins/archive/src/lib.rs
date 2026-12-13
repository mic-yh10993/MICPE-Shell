// SPDX-License-Identifier: GPL-3.0-or-later
//! MICPE-Archive: the archive/ISO helper the WinXShell core launches by path from its
//! file-window context menus. CLI verbs:
//!   extract-here <file>        extract into the file's own folder
//!   extract-to <file>          pick a folder, then extract (same-name folder if the picker is unavailable)
//!   compress <path> [more...]  create <stem>.7z beside the first path
//!   mount-iso <file>           mount with ImDisk and open the drive
//!   open-iso <file>            open in the 7-Zip file manager
//!   selftest <dir>             CI round-trip through the same code paths
//! Exit codes: 0 ok, 2 usage, 3 required tool missing, 4 operation failed, 5 file missing.
//! A missing 7-Zip/ImDisk is always reported with a Chinese message box, never silent.
#![allow(unsafe_op_in_unsafe_fn)]
mod tools;

use std::path::{Path, PathBuf};
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MessageBoxW};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn say(text: &str, warn: bool) {
    unsafe {
        MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide("MICPE 压缩助手").as_ptr(), MB_OK | if warn { MB_ICONWARNING } else { MB_ICONINFORMATION });
    }
}

fn no_7z() -> i32 {
    say("未找到 7-Zip，无法处理压缩文件。\n\n已查找约定目录：System32\\MICPE\\7-Zip、System32、Program Files\\7-Zip 以及 PATH。\n请确认 PE 映像已集成 7-Zip 后重试。", true);
    3
}

fn no_imdisk() -> i32 {
    say("未找到 ImDisk，无法挂载 ISO 镜像。\n\n已查找约定目录：System32、System32\\MICPE\\ImDisk、Program Files\\ImDisk 以及 PATH。\n请确认 PE 映像已集成 ImDisk 后重试；也可以用“打开 ISO”以压缩包方式查看内容。", true);
    3
}

fn missing(path: &Path) -> i32 {
    say(&format!("文件不存在：\n{}", path.display()), true);
    5
}

fn usage() -> i32 {
    say("MICPE 压缩助手用法：\n\nMICPE-Archive.exe extract-here <压缩文件>\nMICPE-Archive.exe extract-to <压缩文件>\nMICPE-Archive.exe compress <文件或文件夹> [更多...]\nMICPE-Archive.exe mount-iso <ISO 文件>\nMICPE-Archive.exe open-iso <ISO 文件>", false);
    2
}

/// The folder picker for extract-to. Outer None = the dialog itself is unavailable in this
/// image (the caller falls back to a same-name folder); Some(None) = the user cancelled.
fn pick_folder(initial: &Path) -> Option<Option<PathBuf>> {
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
    use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH};
    use windows::core::{HSTRING, HRESULT, PCWSTR};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        dlg.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        dlg.SetTitle(PCWSTR(wide("选择解压目标文件夹").as_ptr())).ok()?;
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(initial.to_string_lossy().as_ref()), None) {
            let _ = dlg.SetFolder(&item);
        }
        match dlg.Show(None) {
            Ok(()) => {
                let item = dlg.GetResult().ok()?;
                let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as *const _));
                Some(Some(PathBuf::from(s)))
            }
            // ERROR_CANCELLED: the user said no; anything else means the dialog chain is broken here
            Err(e) if e.code() == HRESULT(0x8007_04C7_u32 as i32) => Some(None),
            Err(_) => None,
        }
    }
}

/// Opens a folder (a mounted ISO root) in the core's file window; ShellExecute as fallback.
fn open_folder(path: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    let core = winrust_common::sibling("MICPE-Shell.exe");
    if core.is_file() && std::process::Command::new(&core).arg(path).creation_flags(0x0800_0000).spawn().is_ok() {
        return true;
    }
    unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide(&path.to_string_lossy()).as_ptr(), std::ptr::null(), std::ptr::null(), windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL) as isize > 32
    }
}

fn parent_of(p: &Path) -> PathBuf {
    p.parent().map(Path::to_path_buf).filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| PathBuf::from("."))
}

fn extract_here(file: &Path) -> i32 {
    if !file.is_file() {
        return missing(file);
    }
    if tools::seven_zip().is_none() {
        return no_7z();
    }
    if tools::extract_wait(file, &parent_of(file)) {
        0
    } else {
        say(&format!("解压失败：\n{}\n\n文件可能已损坏，或目标位置不可写。", file.display()), true);
        4
    }
}

fn extract_to(file: &Path) -> i32 {
    if !file.is_file() {
        return missing(file);
    }
    if tools::seven_zip().is_none() {
        return no_7z();
    }
    let parent = parent_of(file);
    // The picker is the expected "extract to..." behaviour; when the dialog chain itself is
    // unavailable in this PE image, fall back to the WinRAR-style same-name folder instead of failing.
    let out = match pick_folder(&parent) {
        Some(Some(dir)) => dir,
        Some(None) => return 0, // cancelled: nothing to do, no message
        None => parent.join(file.file_stem().unwrap_or_default()),
    };
    if tools::extract_wait(file, &out) {
        0
    } else {
        say(&format!("解压失败：\n{}\n\n文件可能已损坏，或目标位置不可写。", file.display()), true);
        4
    }
}

fn compress(paths: &[PathBuf]) -> i32 {
    let Some(first) = paths.first() else { return usage() };
    for p in paths {
        if !p.exists() {
            return missing(p);
        }
    }
    if tools::seven_zip().is_none() {
        return no_7z();
    }
    let dest = tools::dest_for(first, |p| p.exists());
    if tools::compress_wait(paths, &dest) {
        0
    } else {
        say(&format!("压缩失败：\n{}\n\n目标位置可能不可写，或文件正被占用。", dest.display()), true);
        4
    }
}

fn mount_iso(file: &Path) -> i32 {
    if !file.is_file() {
        return missing(file);
    }
    if tools::imdisk().is_none() {
        return no_imdisk();
    }
    match tools::mount_iso(file) {
        Some(root) => {
            open_folder(&root);
            0
        }
        None => {
            say(&format!("挂载 ISO 失败：\n{}\n\nImDisk 未能完成挂载，镜像可能已损坏。", file.display()), true);
            4
        }
    }
}

fn open_iso(file: &Path) -> i32 {
    if !file.is_file() {
        return missing(file);
    }
    if tools::seven_zip().is_none() {
        return no_7z();
    }
    if tools::open_with_7z(file) {
        0
    } else {
        say(&format!("打开 ISO 失败：\n{}", file.display()), true);
        4
    }
}

pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((verb, rest)) = args.split_first() else { return usage() };
    match verb.as_str() {
        "extract-here" => rest.first().map_or_else(usage, |f| extract_here(Path::new(f))),
        "extract-to" => rest.first().map_or_else(usage, |f| extract_to(Path::new(f))),
        "compress" => compress(&rest.iter().map(PathBuf::from).collect::<Vec<_>>()),
        "mount-iso" => rest.first().map_or_else(usage, |f| mount_iso(Path::new(f))),
        "open-iso" => rest.first().map_or_else(usage, |f| open_iso(Path::new(f))),
        "selftest" => rest.first().map_or_else(usage, |d| tools::selftest(Path::new(d))),
        _ => usage(),
    }
}
