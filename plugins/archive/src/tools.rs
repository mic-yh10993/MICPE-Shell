// SPDX-License-Identifier: GPL-3.0-or-later
//! Archives and ISO images through third-party tools, never a home-grown engine.
//! Adapted from plugins/rust-explorer/src/archive.rs (MIT OR Apache-2.0): 7-Zip (external,
//! provided by the PE image) does all compress/extract/open work; ImDisk (external, driver
//! belongs to the image layer) mounts ISO files to a drive letter. Detection follows the
//! same conventional folders; `MICPE_NO_7Z=1` / `MICPE_NO_IMDISK=1` force "absent" (CI).

use std::path::{Path, PathBuf};
use std::process::Command;

/// Archive extensions 7-Zip opens for us. Kept for parity with the explorer helper this was
/// adapted from; the verbs accept any file 7-Zip/ImDisk can open, so these only feed tests.
#[allow(dead_code)]
pub const ARCHIVE_EXTS: [&str; 12] = ["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "cab", "wim", "zst", "lz4"];

#[allow(dead_code)]
pub fn is_archive(p: &Path) -> bool {
    p.extension().is_some_and(|e| ARCHIVE_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

#[allow(dead_code)]
pub fn is_iso(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("iso") || e.eq_ignore_ascii_case("img"))
}

fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

fn win_dir() -> PathBuf {
    std::env::var_os("WinDir").or_else(|| std::env::var_os("SystemRoot")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn first_existing(cands: Vec<PathBuf>) -> Option<PathBuf> {
    cands.into_iter().find(|p| p.is_file())
}

/// 7-Zip GUI (7zFM.exe) or CLI (7z.exe): PATH, the PE-conventional MICPE folders, then Program Files.
pub fn seven_zip() -> Option<(PathBuf, PathBuf)> {
    if std::env::var_os("MICPE_NO_7Z").is_some() { return None; }
    let sys = win_dir();
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    let pfx = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    let dirs = [
        sys.join(r"System32\MICPE\7-Zip"),
        winrust_common::install_dir(),
        sys.join("System32"),
        pf.join("7-Zip"),
        pfx.join("7-Zip"),
    ];
    let fm = first_existing(dirs.iter().map(|d| d.join("7zFM.exe")).collect()).or_else(|| on_path("7zFM.exe"));
    let cli = first_existing(dirs.iter().map(|d| d.join("7z.exe")).collect()).or_else(|| on_path("7z.exe"));
    match (fm, cli) {
        (Some(f), Some(c)) => Some((f, c)),
        (Some(f), None) => { let c = f.with_file_name("7z.exe"); c.is_file().then_some((f, c)) }
        (None, Some(c)) => Some((c.clone(), c)),
        _ => None,
    }
}

/// ImDisk CLI (imdisk.exe): PATH, System32, the MICPE ImDisk folder, then Program Files.
pub fn imdisk() -> Option<PathBuf> {
    if std::env::var_os("MICPE_NO_IMDISK").is_some() { return None; }
    let sys = win_dir();
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    first_existing(vec![
        sys.join(r"System32\imdisk.exe"),
        sys.join(r"System32\MICPE\ImDisk\imdisk.exe"),
        pf.join(r"ImDisk\imdisk.exe"),
    ])
    .or_else(|| on_path("imdisk.exe"))
}

/// Opens an archive (or ISO) in the 7-Zip file manager.
pub fn open_with_7z(path: &Path) -> bool {
    let Some((fm, _)) = seven_zip() else { return false };
    Command::new(&fm).arg(path).spawn().is_ok()
}

/// Extracts `archive` into `out` (created by 7-Zip), overwriting existing files; waits for 7-Zip
/// so the caller can report failure. The 7-Zip console stays visible as the progress display.
pub fn extract_wait(archive: &Path, out: &Path) -> bool {
    let Some((_, cli)) = seven_zip() else { return false };
    Command::new(&cli).args(["x", &archive.to_string_lossy(), &format!("-o{}", out.to_string_lossy()), "-y"]).status().is_ok_and(|s| s.success())
}

/// Compresses `paths` into `dest` (format from the extension: .7z or .zip); waits for 7-Zip.
pub fn compress_wait(paths: &[PathBuf], dest: &Path) -> bool {
    let Some((_, cli)) = seven_zip() else { return false };
    let mut args = vec!["a".to_string(), dest.to_string_lossy().into_owned()];
    args.extend(paths.iter().map(|p| p.to_string_lossy().into_owned()));
    Command::new(&cli).args(&args).status().is_ok_and(|s| s.success())
}

/// The archive file `compress` writes for `first`: `<stem>.7z` beside it, uniquified with
/// " (2)", " (3)", ... so an existing archive is never silently merged into.
pub fn dest_for(first: &Path, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let parent = first.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = first.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let stem = if stem.is_empty() { "archive".to_string() } else { stem };
    let mut dest = parent.join(format!("{stem}.7z"));
    let mut n = 2;
    while exists(&dest) {
        dest = parent.join(format!("{stem} ({n}).7z"));
        n += 1;
    }
    dest
}

/// Mounts an ISO with ImDisk on an auto drive letter; returns the letter root (`E:\`) on success.
pub fn mount_iso(iso: &Path) -> Option<PathBuf> {
    let exe = imdisk()?;
    let before: Vec<char> = drive_letters();
    let ok = Command::new(&exe)
        .args(["-a", "-f", &iso.to_string_lossy(), "-m", "#:"])
        .status()
        .is_ok_and(|s| s.success());
    if !ok { return None; }
    // ImDisk picks the first free letter; give the volume a moment to appear, then find the new one.
    for _ in 0..20 {
        if let Some(l) = drive_letters().into_iter().find(|l| !before.contains(l)) {
            return Some(PathBuf::from(format!("{l}:\\")));
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    None
}

fn drive_letters() -> Vec<char> {
    let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    (0..26).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i as u8) as char).collect()
}

/// CI self-test (`MICPE-Archive.exe selftest <dir>`): reports tool detection and runs a real
/// 7-Zip compress/extract round-trip through the same code the verbs call. Exit code 0 = pass.
pub fn selftest(dir: &Path) -> i32 {
    let log = |s: String| println!("{s}");
    log(format!("7z: {:?}", seven_zip()));
    log(format!("imdisk: {:?}", imdisk()));
    let Some((_, cli)) = seven_zip() else {
        log("SKIP round-trip: no 7-Zip on this machine".into());
        return 0;
    };
    let src = dir.join("micpe-selftest-src");
    let _ = std::fs::remove_dir_all(&src);
    if std::fs::create_dir_all(src.join("sub")).is_err() { return 1; }
    if std::fs::write(src.join("sub/hello.txt"), "micpe archive selftest").is_err() { return 1; }
    let arc = dir.join("micpe-selftest.7z");
    let out = dir.join("micpe-selftest-out");
    let _ = std::fs::remove_file(&arc);
    let _ = std::fs::remove_dir_all(&out);
    let packed = Command::new(&cli).args(["a", &arc.to_string_lossy(), &src.to_string_lossy()]).status().is_ok_and(|s| s.success());
    if !packed || !arc.is_file() { log("FAIL compress".into()); return 1; }
    if !extract_wait(&arc, &out) { log("FAIL extract".into()); return 1; }
    if out.join("micpe-selftest-src/sub/hello.txt").is_file() { log("PASS 7-Zip compress/extract round-trip".into()); return 0; }
    log("FAIL extract produced no file".into());
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_and_iso_extensions() {
        assert!(is_archive(Path::new("a.ZIP")) && is_archive(Path::new("b.7z")) && is_archive(Path::new("c.rar")));
        assert!(!is_archive(Path::new("d.txt")) && !is_archive(Path::new("e.iso")));
        assert!(is_iso(Path::new("x.iso")) && is_iso(Path::new("y.IMG")) && !is_iso(Path::new("z.zip")));
    }

    #[test]
    fn dest_names_stem_and_uniquifies() {
        let never = |_: &Path| false;
        assert_eq!(dest_for(Path::new(r"D:\docs\report.txt"), never), PathBuf::from(r"D:\docs\report.7z"));
        assert_eq!(dest_for(Path::new(r"D:\docs\folder"), never), PathBuf::from(r"D:\docs\folder.7z"));
        let taken = |p: &Path| p.to_string_lossy().ends_with("report.7z") || p.to_string_lossy().ends_with("report (2).7z");
        assert_eq!(dest_for(Path::new(r"D:\docs\report.txt"), taken), PathBuf::from(r"D:\docs\report (3).7z"));
    }
}
