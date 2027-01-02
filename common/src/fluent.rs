//! Built-in Fluent icon masks: alpha-only artwork tinted at draw time.
//!
//! Source artwork: Microsoft Fluent UI System Icons (MIT License), pinned
//! commit and per-file provenance in
//! `third_party/fluentui-system-icons/PROVENANCE.json`; the packed masks
//! live in `fluent_data.bin` (format: `fluent_data.README.md`, index:
//! `fluent_index.rs`). The artwork is a single mono fill, so only the
//! alpha (coverage) channel is stored; every draw tints the mask with a
//! caller-supplied COLORREF and premultiplies for AlphaBlend.
//!
//! Fallback order at every call site: Fluent mask first (this module),
//! then the previous chain (system icon resources, then the self-drawn
//! GDI glyphs). A `false`/`0` result here always means "fall back", never
//! "draw nothing": a slim PE without the icon font or usable system icon
//! resources must still show a recognisable glyph.

use crate::fluent_index::{ENCODING_RAW, ENCODING_RLE, FLUENT_MASKS, FluentMask};
use std::io::Read;
use std::sync::OnceLock;

// Only the length and build fingerprint are linked, not the 110 KiB blob.
// This detects accidental version skew/corruption, not authenticity.
const SIZE: usize = include_bytes!("fluent_data.bin").len();
const EXPECTED: u64 = fingerprint(include_bytes!("fluent_data.bin"));
const fn fingerprint(data: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    let mut i = 0;
    while i < data.len() {
        h = (h ^ data[i] as u64).wrapping_mul(0x100000001b3);
        i += 1;
    }
    h
}

fn read_masks(reader: impl Read) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(SIZE + 1);
    reader.take(SIZE as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() == SIZE && fingerprint(&bytes) == EXPECTED).then_some(bytes)
}

static MASK_DATA: OnceLock<Vec<u8>> = OnceLock::new();

/// Start before window creation. Paint must never wait for removable media,
/// nor probe the build tree or an environment-supplied path on the UI thread.
pub fn preload() {
    use windows_sys::Win32::{Foundation::HWND, Graphics::Gdi::InvalidateRect,
        System::Threading::GetCurrentThreadId, UI::WindowsAndMessaging::EnumThreadWindows};
    unsafe extern "system" fn repaint(hwnd: HWND, _: isize) -> i32 {
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0); }
        1
    }
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        let ui = unsafe { GetCurrentThreadId() };
        let _ = std::thread::Builder::new().spawn(move || {
            let data = std::fs::File::open(crate::exe_dir().join("fluent_data.bin"))
                .ok().and_then(read_masks).unwrap_or_default();
            let loaded = !data.is_empty();
            if MASK_DATA.set(data).is_ok() && loaded {
                unsafe { EnumThreadWindows(ui, Some(repaint), 0); }
            }
        });
    });
}

fn fluent_data() -> &'static [u8] {
    #[cfg(test)]
    { include_bytes!("fluent_data.bin") }
    #[cfg(not(test))]
    { MASK_DATA.get().map_or(&[], Vec::as_slice) }
}

/// Parsed `MICPFLT1` header (32 bytes, little-endian; see the README).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Header {
    pub version: u32,
    pub icon_count: u32,
    pub entry_count: u32,
    pub index_offset: u32,
    pub data_offset: u32,
}

fn u32le(data: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(off..off + 4)?.try_into().ok()?))
}

/// Parses and sanity-checks the bin header. None: wrong magic or a
/// truncated file (callers then fall back to the glyph chain).
pub fn parse_header(data: &[u8]) -> Option<Header> {
    if data.get(..8)? != b"MICPFLT1" {
        return None;
    }
    let h = Header {
        version: u32le(data, 8)?,
        icon_count: u32le(data, 12)?,
        entry_count: u32le(data, 16)?,
        index_offset: u32le(data, 20)?,
        data_offset: u32le(data, 24)?,
    };
    if h.version != 1 || h.index_offset != 32 {
        return None;
    }
    // The index and the mask data must both fit inside the file.
    let index_end = h.index_offset as usize + 24 * h.entry_count as usize;
    if index_end > data.len() || (h.data_offset as usize) < index_end || (h.data_offset as usize) > data.len() {
        return None;
    }
    Some(h)
}

/// One 24-byte index entry read straight from the bin (the generated
/// `FLUENT_MASKS` table must agree with these; the tests cross-check).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct IndexEntry {
    pub icon: u16,
    pub width: u16,
    pub height: u16,
    pub variant: u8,
    pub encoding: u8,
    pub offset: u32,
    pub stored_len: u32,
    pub raw_len: u32,
}

pub fn parse_index_entry(data: &[u8], header: &Header, i: usize) -> Option<IndexEntry> {
    let base = header.index_offset as usize + 24 * i;
    let b = data.get(base..base + 24)?;
    let u16le = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
    let u32le = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    Some(IndexEntry {
        icon: u16le(0),
        width: u16le(2),
        height: u16le(4),
        variant: b[6],
        encoding: b[7],
        offset: u32le(8),
        stored_len: u32le(12),
        raw_len: u32le(16),
    })
}

/// PackBits decode: control 0..=127 copies the next control+1 literals,
/// 129..=255 repeats the next byte 257-control times, 128 is a no-op.
/// Decodes until `raw_len` bytes are produced; None on truncated input.
fn decode_packbits(src: &[u8], raw_len: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(raw_len);
    let mut i = 0;
    while out.len() < raw_len {
        let control = *src.get(i)?;
        i += 1;
        match control {
            0..=127 => {
                let n = control as usize + 1;
                out.extend_from_slice(src.get(i..i + n)?);
                i += n;
            }
            128 => {}
            _ => {
                let byte = *src.get(i)?;
                i += 1;
                out.resize(out.len() + (257 - control as usize), byte);
            }
        }
    }
    out.truncate(raw_len);
    Some(out)
}

/// Decodes one mask entry to `raw_len` alpha bytes (row-major, top row
/// first). None when the entry points outside the bin or the RLE stream
/// is truncated.
pub fn decode_mask(entry: &FluentMask) -> Option<Vec<u8>> {
    let start = entry.offset as usize;
    let stored = fluent_data().get(start..start + entry.len as usize)?;
    let raw_len = entry.raw_len as usize;
    if raw_len != entry.size as usize * entry.size as usize {
        return None;
    }
    match entry.encoding {
        ENCODING_RAW => (stored.len() == raw_len).then(|| stored.to_vec()),
        ENCODING_RLE => decode_packbits(stored, raw_len),
        _ => None,
    }
}

/// The stored size to draw at `px`: the smallest of 16/20/24/32 that is
/// >= px, else the largest (32); the draw scales it to the exact px.
pub fn pick_size(px: i32) -> u16 {
    for size in crate::fluent_index::FLUENT_MASK_SIZES {
        if px <= size as i32 {
            return size;
        }
    }
    32
}

/// The index entry for (`icon_id`, `filled`, size picked for `px`).
pub fn find_mask(icon_id: u16, filled: bool, px: i32) -> Option<&'static FluentMask> {
    let size = pick_size(px);
    let variant = if filled { crate::fluent_index::VARIANT_FILLED } else { crate::fluent_index::VARIANT_REGULAR };
    FLUENT_MASKS.iter().find(|m| m.icon == icon_id && m.variant == variant && m.size == size)
}

/// Segoe Fluent Icons / MDL2 private-use codepoint -> Fluent mask id, for
/// the codepoints our components actually pass to
/// `shell_icon::draw_fluent_fallback` (settings, task manager, photo
/// viewer; every arm cross-checked against the call sites). Codepoints
/// with no equivalent in the 64-icon mask set (Wi-Fi, globe, lock,
/// palette, shield, person, play, stop, Ethernet) are deliberately
/// absent: the caller keeps its self-drawn shape for those, which reads
/// better than a wrong Fluent glyph.
pub fn cp_icon(cp: u32) -> Option<u16> {
    use crate::fluent_index::*;
    Some(match cp {
        0xE700 => ICON_VIEW_LIST,   // GlobalNavButton (hamburger) -> bullet list
        0xE702 => ICON_BLUETOOTH,   // Bluetooth
        0xE706 => ICON_DISPLAY,     // Brightness -> display (closest in set)
        0xE70D => ICON_CHEVRON_DOWN, // ChevronDown
        0xE70E => ICON_UP,          // ChevronUp -> arrow up (no up-chevron in set)
        0xE70F => ICON_RENAME,      // Edit (pencil) -> rename
        0xE710 => ICON_ADD,         // Add
        0xE711 => ICON_CLOSE,       // Cancel -> dismiss
        0xE712 => ICON_MORE,        // More (ellipsis)
        0xE713 => ICON_SETTINGS,    // Settings (gear)
        0xE71F => ICON_SEARCH,      // ZoomOut (magnifier) -> search
        0xE721 => ICON_SEARCH,      // Search
        0xE73E => ICON_CHECKMARK,   // CheckMark
        0xE740 => ICON_MAXIMIZE,    // FullScreen -> maximize (closest in set)
        0xE74D => ICON_DELETE,      // Delete
        0xE74F => ICON_SOUND,       // Mute -> speaker (slash not in set)
        0xE767 => ICON_SOUND,       // Volume
        0xE7AD => ICON_REFRESH,     // Rotate -> arrow clockwise
        0xE7E8 => ICON_POWER,       // PowerButton
        0xE7F4 => ICON_DISPLAY,     // TVMonitor / display page
        0xE76B => ICON_CHEVRON_LEFT, // ChevronLeft
        0xE76C => ICON_CHEVRON_RIGHT, // ChevronRight
        0xE81C => ICON_HISTORY,     // History
        0xE8A3 => ICON_SEARCH,      // ZoomIn (magnifier) -> search
        0xE8B7 => ICON_FOLDER,      // Folder
        0xE8B9 => ICON_PICTURES,    // Picture
        0xE945 => ICON_INFO,        // Info (efficiency-mode button)
        0xE946 => ICON_INFO,        // Info (about page)
        0xE9A6 => ICON_MAXIMIZE,    // Fit / expand -> maximize (closest in set)
        0xE9D2 => ICON_TASKMGR,     // Performance chart -> desktop pulse
        0xE9D9 => ICON_TASKMGR,     // Processes gauge -> desktop pulse
        0xE9F5 => ICON_VIEW_LIST,   // Services list -> bullet list
        0xEA37 => ICON_VIEW_GRID,   // Details (four squares) -> grid
        _ => return None,
    })
}

/// One premultiplied 32bpp DIB pixel for `color` (COLORREF
/// 0x00BBGGRR) at coverage `a`. A BI_RGB 32bpp DIB stores BGRA in
/// memory, i.e. the little-endian u32 is A<<24 | R<<16 | G<<8 | B —
/// the red channel sits in the third byte, not the first (v0.7.13:
/// R and B were swapped here, so every tinted mask drew with its
/// red/blue channels exchanged). Pure, so the byte order is
/// unit-tested on any host.
pub fn premultiplied_pixel(color: u32, a: u32) -> u32 {
    let a = a.min(255);
    let (r, g, b) = (color & 0xFF, (color >> 8) & 0xFF, (color >> 16) & 0xFF);
    (a << 24) | ((r * a / 255) << 16) | ((g * a / 255) << 8) | (b * a / 255)
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::rc::Rc;
    use windows_sys::Win32::Graphics::Gdi::{
        AlphaBlend, CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};

    // Process-lifetime caches, thread-local like shell_icon's: decoded
    // masks by (icon, variant, size), tinted bitmaps and icons by
    // (icon, filled, px, color). Cached bitmaps/icons are never deleted
    // (callers must not destroy them; shell_icon::copy for owned copies).
    thread_local! {
        static MASKS: std::cell::RefCell<HashMap<(u16, u8, u16), Rc<Vec<u8>>>> = std::cell::RefCell::new(HashMap::new());
        static BITMAPS: std::cell::RefCell<HashMap<(u16, bool, i32, u32), isize>> = std::cell::RefCell::new(HashMap::new());
        static ICONS: std::cell::RefCell<HashMap<(u16, bool, i32, u32), isize>> = std::cell::RefCell::new(HashMap::new());
    }

    fn mask_rc(icon_id: u16, filled: bool, px: i32) -> Option<(Rc<Vec<u8>>, u16)> {
        let entry = find_mask(icon_id, filled, px)?;
        let key = (entry.icon, entry.variant, entry.size);
        if let Some(m) = MASKS.with_borrow(|c| c.get(&key).cloned()) {
            return Some((m, entry.size));
        }
        let decoded = Rc::new(decode_mask(entry)?);
        MASKS.with_borrow_mut(|c| {
            c.entry(key).or_insert_with(|| decoded.clone());
        });
        Some((decoded, entry.size))
    }

    /// Bilinear alpha sample of a square mask at fractional (sx, sy).
    fn sample(mask: &[u8], size: i32, sx: f32, sy: f32) -> f32 {
        let x0 = sx.floor() as i32;
        let y0 = sy.floor() as i32;
        let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
        let at = |x: i32, y: i32| mask[(y.clamp(0, size - 1) * size + x.clamp(0, size - 1)) as usize] as f32;
        let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1, y0) * fx;
        let bot = at(x0, y0 + 1) * (1.0 - fx) + at(x0 + 1, y0 + 1) * fx;
        top * (1.0 - fy) + bot * fy
    }

    /// A fresh premultiplied BGRA DIB at exactly `px`, the mask tinted
    /// with `color` (COLORREF). 0 on any failure. The caller owns it.
    fn make_bitmap(icon_id: u16, filled: bool, px: i32, color: u32) -> isize {
        let px = px.clamp(1, 256);
        let Some((mask, size)) = mask_rc(icon_id, filled, px) else { return 0 };
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return 0;
            }
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = px;
            bmi.bmiHeader.biHeight = -px;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            DeleteDC(dc);
            if bmp.is_null() || bits.is_null() {
                return 0;
            }
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (px * px) as usize);
            let scale = size as f32 / px as f32;
            for dy in 0..px {
                for dx in 0..px {
                    let a = sample(&mask, size as i32, (dx as f32 + 0.5) * scale - 0.5, (dy as f32 + 0.5) * scale - 0.5).round().clamp(0.0, 255.0) as u32;
                    // premultiplied BGRA: AlphaBlend with AC_SRC_ALPHA
                    // expects colour channels already scaled by alpha
                    pixels[(dy * px + dx) as usize] = premultiplied_pixel(color, a);
                }
            }
            bmp as isize
        }
    }

    fn bitmap(icon_id: u16, filled: bool, px: i32, color: u32) -> isize {
        let key = (icon_id, filled, px.clamp(1, 256), color);
        if let Some(v) = BITMAPS.with_borrow(|c| c.get(&key).copied()) {
            return v;
        }
        let v = make_bitmap(icon_id, filled, key.2, color);
        if v == 0 { return 0; } // loading is not a permanent negative cache entry
        BITMAPS.with_borrow_mut(|c| *c.entry(key).or_insert(v))
    }

    pub fn draw(dc: isize, icon_id: u16, filled: bool, x: i32, y: i32, px: i32, color: u32) -> bool {
        if dc == 0 || px <= 0 {
            return false;
        }
        let px = px.clamp(1, 256);
        let bmp = bitmap(icon_id, filled, px, color);
        if bmp == 0 {
            return false;
        }
        unsafe {
            let mem = CreateCompatibleDC(dc as _);
            if mem.is_null() {
                return false;
            }
            let old = SelectObject(mem, bmp as _);
            let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let ok = AlphaBlend(dc as _, x, y, px, px, mem, 0, 0, px, px, bf) != 0;
            SelectObject(mem, old);
            DeleteDC(mem);
            if ok {
                return true;
            }
        }
        // AlphaBlend unavailable (very old GDI): the HICON path draws the
        // same premultiplied bitmap through DrawIconEx.
        let ic = icon(icon_id, filled, px, color);
        ic != 0 && unsafe { crate::shell_icon::draw(dc, ic, x, y, px) }
    }

    pub fn icon(icon_id: u16, filled: bool, px: i32, color: u32) -> isize {
        let px = px.clamp(8, 64);
        let key = (icon_id, filled, px, color);
        if let Some(v) = ICONS.with_borrow(|c| c.get(&key).copied()) {
            return v;
        }
        let v = build_icon(icon_id, filled, px, color);
        if v == 0 { return 0; }
        ICONS.with_borrow_mut(|c| *c.entry(key).or_insert(v))
    }

    fn build_icon(icon_id: u16, filled: bool, px: i32, color: u32) -> isize {
        let bmp = make_bitmap(icon_id, filled, px, color);
        if bmp == 0 {
            return 0;
        }
        unsafe {
            // 1bpp mask, all zero (opaque): the colour bitmap's alpha
            // carries the shape, exactly like shell_icon's glyph icons.
            let mask_bits = vec![0u8; (((px + 15) / 16 * 2) * px) as usize];
            let mask = CreateBitmap(px, px, 1, 1, mask_bits.as_ptr() as *const c_void);
            let mut ii = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: bmp as _ };
            let ic = CreateIconIndirect(&mut ii) as isize;
            DeleteObject(bmp as _);
            if !mask.is_null() {
                DeleteObject(mask as _);
            }
            // A blank icon is destroyed; callers try the next chain link.
            crate::shell_icon::accept(ic, px)
        }
    }
}

/// Draws the Fluent mask `icon_id` tinted with `color` (COLORREF) into
/// the square at (x, y) of side `px`. False when the mask cannot be
/// decoded or drawn: the caller then runs its previous glyph chain.
#[cfg(windows)]
pub fn draw(dc: isize, icon_id: u16, filled: bool, x: i32, y: i32, px: i32, color: u32) -> bool {
    win::draw(dc, icon_id, filled, x, y, px, color)
}

/// A cached HICON of the Fluent mask tinted with `color`, pixel-checked
/// at build time (0 = unusable: fall back). Cached icons live for the
/// process; callers must not destroy them.
#[cfg(windows)]
pub fn icon(icon_id: u16, filled: bool, px: i32, color: u32) -> isize {
    win::icon(icon_id, filled, px, color)
}

#[cfg(not(windows))]
pub fn draw(_dc: isize, _icon_id: u16, _filled: bool, _x: i32, _y: i32, _px: i32, _color: u32) -> bool {
    false
}

#[cfg(not(windows))]
pub fn icon(_icon_id: u16, _filled: bool, _px: i32, _color: u32) -> isize {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fluent_index::{FLUENT_MASK_SIZES, VARIANT_FILLED, VARIANT_REGULAR};

    #[test]
    fn masks_reject_missing_truncated_mismatched_and_oversized_data() {
        let good = fluent_data();
        assert_eq!(read_masks(good).as_deref(), Some(good));
        assert!(read_masks(&[][..]).is_none());
        assert!(read_masks(&good[..SIZE - 1]).is_none());
        for i in [8, 32, SIZE - 1] {
            let mut bad = good.to_vec();
            bad[i] ^= 1;
            assert!(read_masks(bad.as_slice()).is_none());
        }
        let mut extra = good.chain(std::io::repeat(0).take(8192));
        assert!(read_masks(&mut extra).is_none());
        assert_eq!(extra.bytes().count(), 8191);
    }

    #[test]
    fn header_parses() {
        let h = parse_header(fluent_data()).expect("header");
        assert_eq!(h.version, 1);
        assert_eq!(h.icon_count, 64);
        assert_eq!(h.entry_count, 512);
        assert_eq!(h.index_offset, 32);
        assert_eq!(h.data_offset, 32 + 24 * 512);
    }

    #[test]
    fn index_matches_generated_table() {
        let h = parse_header(fluent_data()).expect("header");
        assert_eq!(FLUENT_MASKS.len(), h.entry_count as usize);
        for (i, m) in FLUENT_MASKS.iter().enumerate() {
            let e = parse_index_entry(fluent_data(), &h, i).expect("entry");
            assert_eq!(e.icon, m.icon, "entry {i}");
            assert_eq!(e.width, m.size, "entry {i}");
            assert_eq!(e.height, m.size, "entry {i}");
            assert_eq!(e.variant, m.variant, "entry {i}");
            assert_eq!(e.encoding, m.encoding, "entry {i}");
            assert_eq!(e.offset, m.offset, "entry {i}");
            assert_eq!(e.stored_len, m.len, "entry {i}");
            assert_eq!(e.raw_len, m.raw_len, "entry {i}");
        }
    }

    #[test]
    fn every_mask_decodes_with_pixels() {
        assert_eq!(FLUENT_MASKS.len(), 512);
        for m in FLUENT_MASKS {
            let mask = decode_mask(m).unwrap_or_else(|| panic!("decode icon {} size {} variant {}", m.icon, m.size, m.variant));
            assert_eq!(mask.len(), m.raw_len as usize);
            let nonzero = mask.iter().filter(|&&a| a != 0).count();
            // > 0.5% of pixels carry coverage: an empty mask is a
            // generation bug, not a drawable icon.
            assert!(nonzero * 200 > mask.len(), "icon {} size {} variant {}: {nonzero}/{} nonzero", m.icon, m.size, m.variant, mask.len());
        }
    }

    #[test]
    fn every_icon_has_all_sizes_and_variants() {
        for id in 1..=64u16 {
            for variant in [VARIANT_REGULAR, VARIANT_FILLED] {
                for size in FLUENT_MASK_SIZES {
                    assert!(
                        FLUENT_MASKS.iter().any(|m| m.icon == id && m.variant == variant && m.size == size),
                        "icon {id} variant {variant} size {size} missing"
                    );
                }
            }
        }
    }

    #[test]
    fn pick_size_rounds_up() {
        assert_eq!(pick_size(1), 16);
        assert_eq!(pick_size(16), 16);
        assert_eq!(pick_size(17), 20);
        assert_eq!(pick_size(20), 20);
        assert_eq!(pick_size(21), 24);
        assert_eq!(pick_size(32), 32);
        assert_eq!(pick_size(48), 32);
    }

    #[test]
    fn power_codepoint_maps_to_power_mask() {
        assert_eq!(cp_icon(0xE7E8), Some(crate::fluent_index::ICON_POWER));
        assert_eq!(crate::fluent_index::ICON_POWER, 59);
    }

    #[test]
    fn premultiplied_pixel_is_bgra_in_memory() {
        // COLORREF pure red / pure blue at full coverage: the DIB
        // u32 is A<<24|R<<16|G<<8|B, so in memory (little-endian)
        // the bytes read B, G, R, A. The v0.7.12 packing swapped
        // R and B, turning red glyphs blue and blue glyphs red.
        let red = premultiplied_pixel(0x0000_00FF, 255);
        assert_eq!(red, 0xFFFF_0000);
        assert_eq!(red.to_le_bytes(), [0, 0, 255, 255]);
        let blue = premultiplied_pixel(0x00FF_0000, 255);
        assert_eq!(blue, 0xFF00_00FF);
        assert_eq!(blue.to_le_bytes(), [255, 0, 0, 255]);
        // Half coverage premultiplies every channel by alpha.
        let half_red = premultiplied_pixel(0x0000_00FF, 128);
        assert_eq!(half_red.to_le_bytes(), [0, 0, 128, 128]);
        // Zero coverage is a fully transparent pixel.
        assert_eq!(premultiplied_pixel(0x00FF_FFFF, 0), 0);
    }

    #[test]
    fn packbits_roundtrip_cases() {
        // literal run, repeat run, 128 no-op
        assert_eq!(decode_packbits(&[2, 10, 20, 30], 3), Some(vec![10, 20, 30]));
        assert_eq!(decode_packbits(&[254, 7], 3), Some(vec![7, 7, 7]));
        assert_eq!(decode_packbits(&[128, 0, 9], 1), Some(vec![9]));
        assert_eq!(decode_packbits(&[2, 10], 3), None);
    }
}
