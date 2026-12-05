//! The Recycle Bin's data core: reads the bin itself ($Recycle.Bin\<user SID>\$I* on every local drive) and
//! restores / deletes by moving or removing the $R files, so it works without Explorer. The bin is shown as a
//! folder view inside the file manager window (main.rs), not as a window of its own.
use super::w;
use std::{fs, io, path::{Path, PathBuf}, ptr};
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};

#[derive(Clone)]
pub struct Item { pub info: PathBuf, pub data: PathBuf, pub orig: PathBuf, pub size: u64, pub deleted: u64, pub dir: bool, icon: i32 }

/// A `$I` file: u64 version (1 up to Windows 8, 2 since Windows 10), u64 size, u64 FILETIME of the deletion, then the
/// original path: version 1 a fixed 260 chars, version 2 a u32 length (chars with the nul) and the chars.
pub fn parse_info(b: &[u8]) -> Option<(u64, u64, String)> {
    let u = |o: usize| b.get(o..o + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap()));
    let (ver, size, time) = (u(0)?, u(8)?, u(16)?);
    let (start, n): (usize, usize) = match ver {
        1 => (24, 260),
        2 => (28, u32::from_le_bytes(b.get(24..28)?.try_into().ok()?) as usize),
        _ => return None,
    };
    let raw = b.get(start..start.checked_add(n.checked_mul(2)?)?)?;
    let chars: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    (!chars.is_empty()).then(|| (size, time, String::from_utf16_lossy(&chars)))
}

/// The SID of the user this runs as: each user's bin is a folder named after it (an elevated window must not show others').
fn user_sid() -> Option<String> {
    use windows_sys::Win32::{Security::{Authorization::ConvertSidToStringSidW, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER}, System::Threading::{GetCurrentProcess, OpenProcessToken}};
    unsafe {
        let mut tok = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 { return None; }
        let mut buf = [0u64; 64];
        let mut need = 0;
        let ok = GetTokenInformation(tok, TokenUser, buf.as_mut_ptr() as _, size_of_val(&buf) as u32, &mut need) != 0;
        CloseHandle(tok);
        if !ok { return None; }
        let mut s = ptr::null_mut();
        if ConvertSidToStringSidW((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid, &mut s) == 0 { return None; }
        let out = super::wstr(s);
        LocalFree(s as _);
        Some(out)
    }
}

/// Fixed and removable drives: those have a bin (network and optical drives have none).
fn drives() -> Vec<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| format!("{}:\\", (b'A' + i) as char)).filter(|d| matches!(unsafe { GetDriveTypeW(w(d).as_ptr()) }, 2 | 3)).collect()
}

/// Everything in the user's bin.
pub fn list() -> Vec<Item> {
    let Some(sid) = user_sid() else { return vec![] };
    let mut v = vec![];
    for root in drives() {
        let dir = PathBuf::from(format!(r"{root}$Recycle.Bin\{sid}"));
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(rest) = name.strip_prefix("$I") else { continue };
            let data = dir.join(format!("$R{rest}"));
            let Ok(m) = fs::symlink_metadata(&data) else { continue }; // a $I left without its file
            let Some((size, deleted, orig)) = fs::read(e.path()).ok().as_deref().and_then(parse_info) else { continue };
            v.push(Item { info: e.path(), data, orig: orig.into(), size, deleted, dir: m.is_dir(), icon: -1 });
        }
    }
    v
}

/// Where a restored item goes: its old place, or "name (2).ext", "name (3).ext"... when something is there now.
pub fn free_name(p: &Path, taken: impl Fn(&Path) -> bool) -> PathBuf {
    if !taken(p) { return p.to_path_buf(); }
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..).map(|n| p.with_file_name(format!("{stem} ({n}){ext}"))).find(|c| !taken(c)).unwrap()
}

/// Puts an item back where it was deleted from (the $R file is on the same drive: a rename).
pub fn restore(it: &Item) -> io::Result<PathBuf> {
    let to = free_name(&it.orig, |p| fs::symlink_metadata(p).is_ok());
    if let Some(d) = to.parent() { fs::create_dir_all(d)?; }
    fs::rename(&it.data, &to)?;
    let _ = fs::remove_file(&it.info);
    Ok(to)
}

/// A `$R...` file dragged out of the bin: its `$I` neighbour and the name it had.
pub fn bin_item(data: &Path) -> Option<(PathBuf, std::ffi::OsString)> {
    let rest = data.file_name()?.to_str()?.strip_prefix("$R")?;
    let info = data.with_file_name(format!("$I{rest}"));
    let (.., orig) = parse_info(&fs::read(&info).ok()?)?;
    Some((info, Path::new(&orig).file_name()?.to_os_string()))
}

/// Restores a dropped item into `dir` under its old name (#282).
// shortcut: a rename, so the same drive only; copy then delete if people need other drives
pub fn restore_into(data: &Path, dir: &Path) -> io::Result<()> {
    let Some((info, name)) = bin_item(data) else { return Err(io::ErrorKind::InvalidInput.into()) };
    fs::rename(data, free_name(&dir.join(name), |p| fs::symlink_metadata(p).is_ok()))?;
    let _ = fs::remove_file(info);
    Ok(())
}

/// Deletes an item for good.
pub fn purge(it: &Item) -> io::Result<()> {
    remove_all(&it.data)?;
    let _ = fs::remove_file(&it.info);
    Ok(())
}

/// Removes a file or a folder tree, read-only files too. Links and junctions are removed, never followed.
fn remove_all(p: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(p)?;
    if m.permissions().readonly() {
        let mut pm = m.permissions();
        pm.set_readonly(false);
        let _ = fs::set_permissions(p, pm);
    }
    if m.is_dir() && !m.file_type().is_symlink() {
        for e in fs::read_dir(p)? { remove_all(&e?.path())?; }
        fs::remove_dir(p)
    } else if m.is_dir() {
        fs::remove_dir(p)
    } else {
        fs::remove_file(p)
    }
}


/// Empties the whole bin. Returns how many items could not be deleted.
pub fn empty_all() -> usize {
    list().iter().filter(|it| purge(it).is_err()).count()
}

#[cfg(test)]
mod tests {
    fn v2(path: &str) -> Vec<u8> {
        let p: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut b = [2u64, 1234, 99].iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        b.extend((p.len() as u32).to_le_bytes());
        b.extend(p.iter().flat_map(|c| c.to_le_bytes()));
        b
    }

    #[test]
    fn reads_info_files() {
        assert_eq!(super::parse_info(&v2(r"C:\Users\a\Отчёт.txt")), Some((1234, 99, r"C:\Users\a\Отчёт.txt".into())));
        let mut v1 = [1u64, 5, 7].iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        v1.extend(r"D:\x".encode_utf16().chain(std::iter::repeat(0)).take(260).flat_map(|c| c.to_le_bytes()));
        assert_eq!(super::parse_info(&v1), Some((5, 7, r"D:\x".into())));
        assert!(super::parse_info(&v2("")).is_none()); // no path
        assert!(super::parse_info(&v2(r"C:\a")[..30]).is_none()); // cut short
        assert!(super::parse_info(&[3u8; 40]).is_none()); // unknown version
    }

    #[test]
    fn drop_from_bin_gets_the_old_name_back() {
        use std::fs;
        let d = std::env::temp_dir().join(format!("rx-bin-drop-{}", std::process::id()));
        fs::create_dir_all(d.join("to")).unwrap();
        fs::write(d.join("$RAB.txt"), "x").unwrap();
        fs::write(d.join("$IAB.txt"), v2("C:/old/note.txt")).unwrap();
        super::restore_into(&d.join("$RAB.txt"), &d.join("to")).unwrap();
        assert!(d.join("to").join("note.txt").is_file() && !d.join("$IAB.txt").exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn restore_picks_a_free_name() {
        use std::path::Path;
        let taken = |p: &Path| [r"C:\a\b.txt", r"C:\a\b (2).txt"].contains(&p.to_str().unwrap());
        assert_eq!(super::free_name(Path::new(r"C:\a\c.txt"), taken), Path::new(r"C:\a\c.txt"));
        assert_eq!(super::free_name(Path::new(r"C:\a\b.txt"), taken), Path::new(r"C:\a\b (3).txt"));
    }

    #[test]
    fn search_matches_every_word_of_the_path() {
        let it = super::Item { info: Default::default(), data: Default::default(), orig: r"C:\Users\a\Desktop\YoloTask\frame_0057.jpg".into(), size: 0, deleted: 0, dir: false, icon: -1 };
        assert!(super::matches(&it, ""));
        assert!(super::matches(&it, "FRAME yolo"));
        assert!(super::matches(&it, "  desktop  "));
        assert!(!super::matches(&it, "frame png"));
    }

    #[test]
    fn sorts_by_column() {
        use std::path::PathBuf;
        let it = |p: &str, t: u64, s: u64| super::Item { info: PathBuf::new(), data: PathBuf::new(), orig: p.into(), size: s, deleted: t, dir: false, icon: -1 };
        let mut v = vec![it(r"C:\b\x.txt", 1, 30), it(r"C:\a\Y.txt", 3, 10), it(r"D:\c\a.txt", 2, 20)];
        let names = |v: &[super::Item]| v.iter().map(|i| i.orig.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        super::sort(&mut v, 2, false);
        assert_eq!(names(&v), ["Y.txt", "a.txt", "x.txt"]); // newest deletion first
        super::sort(&mut v, 0, true);
        assert_eq!(names(&v), ["a.txt", "x.txt", "Y.txt"]); // names ignore case
        super::sort(&mut v, 3, false);
        assert_eq!(names(&v), ["x.txt", "a.txt", "Y.txt"]);
    }
}
