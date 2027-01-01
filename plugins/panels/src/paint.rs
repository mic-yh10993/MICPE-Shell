// SPDX-License-Identifier: GPL-3.0-or-later
//! Panel painting: the quick-settings tiles + sliders.
//! Layout follows the topbar flyout metrics (360-wide quick panel, 108x64 tiles, 44px slider
//! rows) adapted from plugins/topbar/src/fly.rs (MIT OR Apache-2.0).
#![allow(unsafe_op_in_unsafe_fn)]
use crate::draw::*;
use crate::{Act, State};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use winrust_common::style::{card, on_accent, pal, style, BAD};
use windows_sys::Win32::{Foundation::{HWND, RECT}, Graphics::Gdi::*, System::Power::GetSystemPowerStatus, UI::WindowsAndMessaging::*};

/// Posted by the icon worker when one asynchronous icon resolution
/// finished; lparam owns a boxed (key, icon) pair.
pub const WM_ICON_READY: u32 = 0x8000 + 0x710; // WM_APP + 0x710

struct IconReq {
    key: String,
    name: &'static str,
    px: i32,
}

struct IconStore {
    map: HashMap<String, isize>, // resolved icons; 0 = resolved, nothing usable
    pending: HashSet<String>,
    tx: Option<mpsc::Sender<IconReq>>,
}

thread_local! {
    static ICONS: std::cell::RefCell<IconStore> = std::cell::RefCell::new(IconStore { map: HashMap::new(), pending: HashSet::new(), tx: None });
}

/// Starts the icon worker for this panel window. Icon resolution
/// (registry walks, resource extraction, pixel checks) can take
/// tens of milliseconds per icon in a PE; it must not run inside
/// WM_PAINT, so the first frame draws the built-in Fluent fallback
/// and each resolved icon swaps in when its WM_ICON_READY lands.
pub fn icon_worker_start(hwnd: HWND) {
    let (tx, rx) = mpsc::channel::<IconReq>();
    ICONS.with_borrow_mut(|s| s.tx = Some(tx));
    let hwnd = hwnd as isize;
    std::thread::spawn(move || {
        for req in rx {
            let icon = unsafe {
                let ic = winrust_common::shell_icon::known(req.name, req.px);
                // Pixel check on the worker: a blank HICON from the PE
                // icon services counts as "nothing usable" and the
                // paint side keeps its Fluent fallback.
                if ic != 0 && winrust_common::shell_icon::usable(ic, req.px) { ic } else { 0 }
            };
            let boxed = Box::into_raw(Box::new((req.key, icon)));
            unsafe { PostMessageW(hwnd as HWND, WM_ICON_READY, 0, boxed as isize) };
        }
    });
}

/// Records one finished resolution (WM_ICON_READY on the UI thread).
pub fn icon_ready(key: String, icon: isize) {
    ICONS.with_borrow_mut(|s| {
        s.pending.remove(&key);
        s.map.insert(key, icon);
    });
}

/// The resolved icon for `key`, or None while it is still pending
/// (the request is queued on first sight). Some(0) means the
/// resolution finished with nothing usable.
fn resolved_icon(key: &str, name: &'static str, px: i32) -> Option<isize> {
    ICONS.with_borrow_mut(|s| {
        if let Some(v) = s.map.get(key) {
            return Some(*v);
        }
        if s.pending.insert(key.to_string()) {
            if let Some(tx) = &s.tx {
                let _ = tx.send(IconReq { key: key.to_string(), name, px });
            } else {
                s.pending.remove(key);
            }
        }
        None
    })
}

/// Draws one panel icon: the asynchronously resolved direct-read
/// icon when it has landed, otherwise the built-in Fluent fallback
/// tinted with `ink` (never the private-use glyph font, whose file
/// can exist in the image without being usable in the PE — that
/// path rendered as corrupted tile glyphs). Never blank.
unsafe fn draw_panel_icon(dc: HDC, key: &str, name: &'static str, cp: u32, r: RECT, px: i32, ink: u32) {
    let (x, y) = ((r.left + r.right - px) / 2, (r.top + r.bottom - px) / 2);
    if let Some(ic) = resolved_icon(key, name, px) {
        if ic != 0 {
            // Monochrome glyphs recoloured to the tile ink when they
            // would vanish against it (contrast_recolor_bgra).
            winrust_common::shell_icon::draw_contrast(dc as isize, ic, x, y, px, ink);
            return;
        }
    }
    winrust_common::shell_icon::draw_fluent_fallback(dc as isize, cp, x, y, px, ink);
}

/// Draws the built-in Fluent mask for `cp` tinted with `ink`
/// (self-drawn shape stand-in when the mask cannot draw), never
/// the system icon. For surfaces whose ink carries the state —
/// the Bluetooth tile (white on the accent fill, text colour
/// off it) and the muted/disabled sound row (red/grey ink) — a
/// system icon would ignore the ink and read as the wrong state
/// or vanish against the tile (v0.7.13).
unsafe fn draw_fluent_icon(dc: HDC, cp: u32, r: RECT, px: i32, ink: u32) {
    let (x, y) = ((r.left + r.right - px) / 2, (r.top + r.bottom - px) / 2);
    winrust_common::shell_icon::draw_fluent_fallback(dc as isize, cp, x, y, px, ink);
}

pub const QUICK_W: i32 = 360;
const Q_PAD: i32 = 12;
const Q_TILE_W: i32 = 108;
const Q_TILE_H: i32 = 64;
const SL_TOP: i32 = 132; // the volume slider's row, under the tiles and their labels

pub fn sliders() -> i32 {
    1 + i32::from(crate::bright::value() >= 0) // volume, plus brightness when the hardware reports it
}

pub fn panel_size() -> (i32, i32) {
    (QUICK_W, 252 + 44 * sliders())
}

fn r(sc: &dyn Fn(i32) -> i32, l: i32, t: i32, rr: i32, b: i32) -> RECT {
    RECT { left: sc(l), top: sc(t), right: sc(rr), bottom: sc(b) }
}

fn tile_at(i: usize) -> (i32, i32) {
    (Q_PAD + (Q_TILE_W + 6) * i as i32, 16)
}

/// The quick panel's hit rects, in the order paint and clicks share.
pub fn quick_rects(sc: &dyn Fn(i32) -> i32) -> Vec<(RECT, Act)> {
    let (w, h) = panel_size();
    let mut v = vec![];
    for i in 0..3usize {
        let (tl, tt) = tile_at(i);
        v.push((r(sc, tl, tt, tl + Q_TILE_W, tt + Q_TILE_H + 36), Act::Tile(i as u8)));
        if i == 0 {
            // Wi-Fi's split chevron: the network settings page (found first: act_at searches backwards)
            v.push((r(sc, tl + Q_TILE_W - 34, tt, tl + Q_TILE_W, tt + Q_TILE_H), Act::WifiMore));
        }
    }
    let y = SL_TOP;
    v.push((r(sc, Q_PAD, y, Q_PAD + 40, y + 44), Act::Mute));
    v.push((r(sc, 60, y, w - 60, y + 44), Act::VolSlide));
    v.push((r(sc, w - 52, y, w - Q_PAD, y + 44), Act::SoundMore));
    if crate::bright::value() >= 0 {
        v.push((r(sc, 60, y + 44, w - Q_PAD, y + 88), Act::BrightSlide));
    }
    v.push((r(sc, w - 52, h - 40, w - Q_PAD, h - 4), Act::Gear));
    v
}

unsafe fn paint_quick(dc: HDC, st: &State, f: &Fonts) {
    let sc = |v: i32| st.sc(v);
    let (w, h) = panel_size();
    let rs = quick_rects(&sc);
    let wifi = crate::quick::wifi_on();
    let ssid = crate::quick::wifi_ssid();
    let wsub = match (wifi, ssid) {
        (Some(true), Some(s)) => s,
        (Some(true), None) => t!("Не подключено", "Not connected", ja: "未接続", pt: "Não conectado", zh: "未连接").into(),
        (Some(false), _) => t!("Выкл.", "Off", ja: "オフ", pt: "Desligado", zh: "关").into(),
        (None, _) => t!("Недоступно", "Unavailable", ja: "利用不可", pt: "Indisponível", zh: "不可用").into(),
    };
    let (bt, acc) = (crate::quick::bluetooth(), crate::quick::accessibility_on());
    let onoff = |b: Option<bool>| match b {
        Some(true) => t!("Вкл.", "On", ja: "オン", pt: "Ligado", zh: "开").to_string(),
        Some(false) => t!("Выкл.", "Off", ja: "オフ", pt: "Desligado", zh: "关").to_string(),
        None => t!("Недоступно", "Unavailable", ja: "利用不可", pt: "Indisponível", zh: "不可用").to_string(),
    };
    // (on, enabled, glyph, label, sub)
    let tiles: [(bool, bool, &str, String, String); 3] = [
        (wifi == Some(true), wifi.is_some(), "\u{E701}", "Wi-Fi".to_string(), wsub),
        (bt == Some(true), bt.is_some(), "\u{E702}", t!("Bluetooth", "Bluetooth", ja: "Bluetooth", pt: "Bluetooth", zh: "蓝牙").to_string(), onoff(bt)),
        (acc, true, "\u{E776}", t!("Спец. возможности", "Accessibility", ja: "アクセシビリティ", pt: "Acessibilidade", zh: "辅助功能").to_string(), onoff(Some(acc))),
    ];
    for (i, (on, enabled, _glyph, label, sub)) in tiles.iter().enumerate() {
        let (tl, tt) = tile_at(i);
        let button = r(&sc, tl, tt, tl + Q_TILE_W, tt + Q_TILE_H);
        let base = if *on { pal().accent } else { card() };
        let base = if *enabled { base } else { mix(base, pal().bg, 0.45) };
        surface(dc, button, base, sc(8), &sc);
        if st.over == Some(Act::Tile(i as u8)) && *enabled {
            fill(dc, inset(button, 1), mix(base, if *on { on_accent() } else { pal().text }, 0.08), sc(8));
        }
        let ink = if *on { on_accent() } else { pal().text };
        let ink = if *enabled { ink } else { mix(ink, base, 0.45) };
        let chev = i == 0;
        let icon_r = if chev { r(&sc, tl, tt, tl + Q_TILE_W - 34, tt + Q_TILE_H) } else { button };
        if i == 0 {
            // the same arcs as the bar: lit by the connection, a cross when not connected
            let (lit, mark) = match wifi {
                Some(true) if crate::quick::wifi_ssid().is_some() => (3, 0),
                Some(true) => (1, 1),
                _ => (0, 1),
            };
            wifi_glyph(dc, (icon_r.left + icon_r.right) / 2, (icon_r.top + icon_r.bottom) / 2 - sc(1), sc(16), lit, ink, mix(ink, base, 0.55), mark, base);
        } else if i == 1 {
            // v0.7.13: always the built-in Fluent mask tinted by
            // the tile ink — the system Bluetooth artwork is a
            // fixed blue that vanishes on the accent tile fill
            // and ignores the on/off ink. The private-use glyph
            // font is not consulted either (its file can be
            // present yet unusable in the PE).
            draw_fluent_icon(dc, 0xE702, icon_r, sc(24), ink);
        } else {
            person_glyph(dc, icon_r, ink, &sc);
        }
        if chev {
            let mr = r(&sc, tl + Q_TILE_W - 34, tt, tl + Q_TILE_W, tt + Q_TILE_H);
            fill(dc, RECT { left: mr.left, top: mr.top + sc(8), right: mr.left + 1, bottom: mr.bottom - sc(8) }, mix(base, ink, 0.2), 0);
            if st.over == Some(Act::WifiMore) && *enabled {
                fill(dc, inset(mr, sc(2)), mix(base, ink, 0.12), sc(8));
            }
            SelectObject(dc, f.txt);
            text(dc, "\u{203A}", mr, if *on { ink } else { pal().dim }, DT_CENTER);
        }
        SelectObject(dc, f.label);
        text(dc, label, r(&sc, tl, tt + Q_TILE_H + 4, tl + Q_TILE_W, tt + Q_TILE_H + 22), if *enabled { pal().text } else { pal().dim }, DT_CENTER);
        SelectObject(dc, f.small);
        text(dc, sub, r(&sc, tl, tt + Q_TILE_H + 22, tl + Q_TILE_W, tt + Q_TILE_H + 38), pal().dim, DT_CENTER);
    }
    // slider rows: icon, thin track with a round knob, settings chevron
    let vol = crate::audio::current();
    let (vol_pct, muted) = vol.unwrap_or((0, false));
    let y = SL_TOP;
    if st.over == Some(Act::Mute) && vol.is_some() {
        fill(dc, r(&sc, Q_PAD, y + 4, Q_PAD + 40, y + 40), pal().hover, sc(8));
    }
    let vol_ink = if vol.is_none() { mix(pal().dim, pal().bg, 0.4) } else if muted { BAD } else { mix(pal().dim, pal().text, 0.5) };
    if muted || vol.is_none() {
        // v0.7.13: muted/disabled state lives in the ink (red /
        // grey) and the mute glyph; the system sound icon would
        // draw its normal artwork and hide the state, so force
        // the Fluent fallback here.
        draw_fluent_icon(dc, 0xE74F, r(&sc, Q_PAD, y, Q_PAD + 40, y + 44), sc(20), vol_ink);
    } else {
        draw_panel_icon(dc, "row:sound", "sound", if vol_pct == 0 { 0xE74F } else { 0xE767 }, r(&sc, Q_PAD, y, Q_PAD + 40, y + 44), sc(20), vol_ink);
    }
    if let Some(&(sr, _)) = rs.iter().find(|(_, a)| *a == Act::VolSlide) {
        track(dc, sr, if muted { 0.0 } else { vol_pct.max(0) as f32 / 100.0 }, vol.is_some(), &sc);
    }
    if let Some(&(sr, _)) = rs.iter().find(|(_, a)| *a == Act::SoundMore) {
        if st.over == Some(Act::SoundMore) {
            fill(dc, sr, pal().hover, sc(8));
        }
        SelectObject(dc, f.txt);
        text(dc, "\u{203A}", sr, pal().dim, DT_CENTER);
    }
    if let Some(&(br, _)) = rs.iter().find(|(_, a)| *a == Act::BrightSlide) {
        draw_panel_icon(dc, "row:display", "display", 0xE706, r(&sc, Q_PAD, y + 44, Q_PAD + 40, y + 88), sc(20), mix(pal().dim, pal().text, 0.5));
        track(dc, br, crate::bright::value().max(0) as f32 / 100.0, true, &sc);
    }
    // footer: a hairline, battery on the left when there is one, the settings gear on the right
    fill(dc, r(&sc, Q_PAD, h - 44, w - Q_PAD, h - 43), pal().line, 0);
    let mut ps: windows_sys::Win32::System::Power::SYSTEM_POWER_STATUS = std::mem::zeroed();
    if GetSystemPowerStatus(&mut ps) != 0 && ps.BatteryFlag & 128 == 0 && ps.BatteryLifePercent <= 100 {
        SelectObject(dc, f.small);
        text(dc, &format!("{}%", ps.BatteryLifePercent), r(&sc, Q_PAD + 4, h - 40, 120, h - 4), pal().dim, DT_LEFT);
    }
    if let Some(&(gr, _)) = rs.iter().find(|(_, a)| *a == Act::Gear) {
        if st.over == Some(Act::Gear) {
            fill(dc, gr, pal().hover, sc(8));
        }
        draw_panel_icon(dc, "row:settings", "settings", 0xE713, gr, sc(20), pal().dim);
    }
}

pub unsafe fn paint(hw: HWND, st: &State) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(hw, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(hw, &mut cr);
    let (dc, bmp) = (CreateCompatibleDC(wdc), CreateCompatibleBitmap(wdc, cr.right.max(1), cr.bottom.max(1)));
    let old = SelectObject(dc, bmp);
    let sc = |v: i32| st.sc(v);
    fill(dc, cr, if style().light() { mix(pal().bg, pal().dim, 0.3) } else { mix(pal().bg, pal().text, 0.12) }, sc(16)); // overlay radius 8
    fill(dc, inset(cr, 1), pal().bg, sc(16));
    winrust_common::style::backdrop(dc, inset(cr, 1), st.scale);
    SetBkMode(dc, TRANSPARENT as i32);
    // v0.7.8: cached font set (see draw::fonts) — handles are owned
    // by the cache and must not be deleted here; DeleteDC below
    // deselects them from this memory DC.
    let f = fonts(&sc, st.scale);
    SelectObject(dc, f.txt);
    paint_quick(dc, st, &f);
    BitBlt(wdc, 0, 0, cr.right, cr.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    EndPaint(hw, &ps);
}
