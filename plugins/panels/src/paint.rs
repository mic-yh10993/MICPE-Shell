// SPDX-License-Identifier: GPL-3.0-or-later
//! Panel painting: the quick-settings tiles + sliders and the search field + results.
//! Layout follows the topbar flyout metrics (360-wide quick panel, 108x64 tiles, 44px slider
//! rows) adapted from plugins/topbar/src/fly.rs (MIT OR Apache-2.0).
#![allow(unsafe_op_in_unsafe_fn)]
use crate::draw::*;
use crate::{Act, Mode, State};
use std::ptr::null_mut;
use winrust_common::style::{card, on_accent, pal, style, BAD};
use windows_sys::Win32::{Foundation::{HWND, RECT}, Graphics::Gdi::*, System::Power::GetSystemPowerStatus, UI::WindowsAndMessaging::*};

pub const QUICK_W: i32 = 360;
pub const SEARCH_W: i32 = 640;
pub const SEARCH_H: i32 = 560;
const Q_PAD: i32 = 12;
const Q_TILE_W: i32 = 108;
const Q_TILE_H: i32 = 64;
const SL_TOP: i32 = 132; // the volume slider's row, under the tiles and their labels
pub const ROW_H: i32 = 52; // one search result row
pub const SEARCH_FIELD_H: i32 = 48;
pub const RESULTS_TOP: i32 = 72;

pub fn sliders() -> i32 {
    1 + i32::from(crate::bright::value() >= 0) // volume, plus brightness when the hardware reports it
}

pub fn panel_size(mode: Mode) -> (i32, i32) {
    match mode {
        Mode::Quick => (QUICK_W, 252 + 44 * sliders()),
        Mode::Search => (SEARCH_W, SEARCH_H),
    }
}

fn r(sc: &dyn Fn(i32) -> i32, l: i32, t: i32, rr: i32, b: i32) -> RECT {
    RECT { left: sc(l), top: sc(t), right: sc(rr), bottom: sc(b) }
}

fn tile_at(i: usize) -> (i32, i32) {
    (Q_PAD + (Q_TILE_W + 6) * i as i32, 16)
}

/// The quick panel's hit rects, in the order paint and clicks share.
pub fn quick_rects(sc: &dyn Fn(i32) -> i32) -> Vec<(RECT, Act)> {
    let (w, h) = panel_size(Mode::Quick);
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

/// The search row under client point (x, y), by result index.
pub fn search_row_at(st: &State, y: i32) -> Option<usize> {
    let sc = |v: i32| st.sc(v);
    if y < sc(RESULTS_TOP) {
        return None;
    }
    let i = st.scroll + ((y - sc(RESULTS_TOP)) / sc(ROW_H)) as usize;
    (i < st.results.len()).then_some(i)
}

pub fn visible_rows(_st: &State) -> usize {
    let avail = SEARCH_H - RESULTS_TOP - 36; // above the footer hint
    (avail / ROW_H).max(1) as usize
}

unsafe fn paint_quick(dc: HDC, st: &State, f: &Fonts) {
    let sc = |v: i32| st.sc(v);
    let (w, h) = panel_size(Mode::Quick);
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
    for (i, (on, enabled, glyph, label, sub)) in tiles.iter().enumerate() {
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
            wifi_glyph(dc, (icon_r.left + icon_r.right) / 2, (icon_r.top + icon_r.bottom) / 2 - sc(1), sc(16), lit, ink, mix(ink, base, 0.55), mark);
        } else if glyphs_ok() {
            SelectObject(dc, f.glyph);
            text(dc, glyph, icon_r, ink, DT_CENTER);
        } else if i == 1 {
            // no Segoe icon font in this PE: the shell's own Bluetooth icon, drawn by shell_icon
            let px = sc(24);
            let ic = winrust_common::shell_icon::known("bluetooth", px) as HICON;
            if !ic.is_null() {
                DrawIconEx(dc, (icon_r.left + icon_r.right - px) / 2, (icon_r.top + icon_r.bottom - px) / 2, ic, px, px, 0, null_mut(), DI_NORMAL);
            } else {
                SelectObject(dc, f.label);
                text(dc, "BT", icon_r, ink, DT_CENTER);
            }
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
    if glyphs_ok() {
        SelectObject(dc, f.glyph);
        text(dc, if muted || vol_pct == 0 { "\u{E74F}" } else { "\u{E767}" }, r(&sc, Q_PAD, y, Q_PAD + 40, y + 44), vol_ink, DT_CENTER);
    } else {
        let px = sc(20);
        let ic = winrust_common::shell_icon::known("sound", px) as HICON;
        if !ic.is_null() {
            DrawIconEx(dc, sc(Q_PAD + 10), sc(y + 12), ic, px, px, 0, null_mut(), DI_NORMAL);
        }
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
        if glyphs_ok() {
            SelectObject(dc, f.glyph);
            text(dc, "\u{E706}", r(&sc, Q_PAD, y + 44, Q_PAD + 40, y + 88), mix(pal().dim, pal().text, 0.5), DT_CENTER);
        } else {
            let px = sc(20);
            let ic = winrust_common::shell_icon::known("display", px) as HICON;
            if !ic.is_null() {
                DrawIconEx(dc, sc(Q_PAD + 10), sc(y + 56), ic, px, px, 0, null_mut(), DI_NORMAL);
            }
        }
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
        if glyphs_ok() {
            SelectObject(dc, f.glyph);
            text(dc, "\u{E713}", gr, pal().dim, DT_CENTER);
        } else {
            let px = sc(20);
            let ic = winrust_common::shell_icon::known("settings", px) as HICON;
            if !ic.is_null() {
                DrawIconEx(dc, (gr.left + gr.right - px) / 2, (gr.top + gr.bottom - px) / 2, ic, px, px, 0, null_mut(), DI_NORMAL);
            }
        }
    }
}

unsafe fn paint_search(dc: HDC, st: &State, f: &Fonts) {
    let sc = |v: i32| st.sc(v);
    let (w, h) = panel_size(Mode::Search);
    // search field
    let field = r(&sc, 16, 12, w - 16, 12 + SEARCH_FIELD_H);
    surface(dc, field, card(), sc(12), &sc);
    if glyphs_ok() {
        SelectObject(dc, f.glyph);
        text(dc, "\u{E721}", r(&sc, 24, 12, 56, 12 + SEARCH_FIELD_H), pal().dim, DT_CENTER);
    } else {
        // a drawn magnifier: circle + handle
        let (cx, cy) = (sc(38), sc(12 + SEARCH_FIELD_H / 2));
        let pen = CreatePen(PS_SOLID, sc(2).max(1), pal().dim);
        let ob = SelectObject(dc, GetStockObject(NULL_BRUSH));
        let op = SelectObject(dc, pen);
        let rad = sc(7);
        Ellipse(dc, cx - rad, cy - rad, cx + rad, cy + rad);
        MoveToEx(dc, cx + rad - sc(2), cy + rad - sc(2), null_mut());
        LineTo(dc, cx + rad + sc(5), cy + rad + sc(5));
        SelectObject(dc, op);
        SelectObject(dc, ob);
        DeleteObject(pen);
    }
    SelectObject(dc, f.txt);
    let tx = 64;
    if st.query.is_empty() {
        text(dc, t!("搜索应用和文件", "Search apps and files", ja: "アプリとファイルを検索", pt: "Pesquisar apps e arquivos", zh: "搜索应用和文件"), r(&sc, tx, 12, w - 24, 12 + SEARCH_FIELD_H), pal().dim, DT_LEFT);
    } else {
        text(dc, &st.query, r(&sc, tx, 12, w - 24, 12 + SEARCH_FIELD_H), pal().text, DT_LEFT);
    }
    if st.caret_on {
        let qw = if st.query.is_empty() { 0 } else { text_w(dc, &st.query) };
        let cx = sc(tx) + qw + sc(2);
        fill(dc, RECT { left: cx, top: sc(24), right: cx + sc(2).max(1), bottom: sc(48) }, pal().text, 0);
    }
    // results
    let rows = visible_rows(st);
    if st.results.is_empty() {
        SelectObject(dc, f.txt);
        let msg = if crate::apps::version() == 0 {
            t!("正在建立索引…", "Building the index…", ja: "インデックスを作成中…", pt: "Criando o índice…", zh: "正在建立索引…")
        } else {
            t!("没有找到匹配项", "No matches", ja: "一致する項目がありません", pt: "Sem resultados", zh: "没有找到匹配项")
        };
        text(dc, msg, r(&sc, 16, RESULTS_TOP, w - 16, RESULTS_TOP + ROW_H), pal().dim, DT_CENTER);
    }
    for vi in 0..rows {
        let i = st.scroll + vi;
        let Some(e) = st.results.get(i) else { break };
        let top = RESULTS_TOP + vi as i32 * ROW_H;
        let row = r(&sc, 12, top, w - 12, top + ROW_H);
        let sel = i == st.sel;
        if sel {
            fill(dc, row, mix(pal().bg, pal().accent, 0.16), sc(8));
        } else if st.over == Some(Act::Row(i)) {
            fill(dc, row, pal().hover, sc(8));
        }
        // icon: the shell's own (blank-checked), else a letter disc (never a blank row)
        let px = sc(28);
        let ic = entry_icon(e, px);
        let (ix, iy) = (sc(24), sc(top + (ROW_H - 28) / 2));
        if !ic.is_null() {
            DrawIconEx(dc, ix, iy, ic, px, px, 0, null_mut(), DI_NORMAL);
        } else {
            let disc = RECT { left: ix, top: iy, right: ix + px, bottom: iy + px };
            fill(dc, disc, mix(pal().bg, pal().accent, 0.25), px);
            SelectObject(dc, f.label);
            let letter: String = e.name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            text(dc, &letter, disc, pal().accent, DT_CENTER);
        }
        SelectObject(dc, f.txt);
        text(dc, &e.name, r(&sc, 64, top + 4, w - 24, top + 28), pal().text, DT_LEFT);
        SelectObject(dc, f.small);
        let sub = entry_sub(e);
        text(dc, &sub, r(&sc, 64, top + 28, w - 24, top + ROW_H - 4), pal().dim, DT_LEFT);
    }
    // footer hint
    fill(dc, r(&sc, 16, h - 32, w - 16, h - 31), pal().line, 0);
    SelectObject(dc, f.small);
    text(dc, t!("回车打开 · ↑↓ 选择 · Esc 关闭", "Enter opens · ↑↓ selects · Esc closes", ja: "Enter で開く · ↑↓ 選択 · Esc で閉じる", pt: "Enter abre · ↑↓ seleciona · Esc fecha", zh: "回车打开 · ↑↓ 选择 · Esc 关闭"), r(&sc, 16, h - 30, w - 16, h - 4), pal().dim, DT_CENTER);
}

fn entry_icon(e: &crate::apps::Entry, px: i32) -> HICON {
    unsafe {
        let t = e.target.to_lowercase();
        let ic = if t.starts_with("micpe-settings:") {
            winrust_common::shell_icon::known("settings", px)
        } else if t.contains("20d04fe0-3aea-1069-a2d8-08002b30309d") {
            winrust_common::shell_icon::known("thispc", px)
        } else if t.ends_with("micpe-settings.exe") {
            winrust_common::shell_icon::known("settings", px)
        } else if t.ends_with("micpe-taskmgr.exe") {
            winrust_common::shell_icon::known("taskmgr", px)
        } else if t.ends_with("micpe-photoview.exe") {
            winrust_common::shell_icon::known("photo", px)
        } else if t.starts_with("shell:") || t.starts_with("::{") {
            winrust_common::shell_icon::known("app", px)
        } else {
            winrust_common::shell_icon::file(&e.target, px)
        };
        ic as HICON
    }
}

fn entry_sub(e: &crate::apps::Entry) -> String {
    if let Some(page) = e.target.strip_prefix("micpe-settings:") {
        // v0.7.1: subtitle shows the localized page name, not the slug
        let page_name = match page {
            "display" => t!("Экран", "Display", ja: "ディスプレイ", pt: "Tela", zh: "显示器"),
            "sound" => t!("Звук", "Sound", ja: "サウンド", pt: "Som", zh: "声音"),
            "network" => t!("Сеть", "Network", ja: "ネットワーク", pt: "Rede", zh: "网络"),
            "bluetooth" => t!("Bluetooth", "Bluetooth", ja: "Bluetooth", pt: "Bluetooth", zh: "蓝牙"),
            "personalization" => t!("Персонализация", "Personalization", ja: "個人用設定", pt: "Personalização", zh: "个性化"),
            "taskbar" => t!("Панель задач и Пуск", "Taskbar & Start", ja: "タスク バーとスタート", pt: "Barra de tarefas e Iniciar", zh: "任务栏和开始菜单"),
            "desktop" => t!("Рабочий стол", "Desktop", ja: "デスクトップ", pt: "Área de trabalho", zh: "桌面"),
            "about" => t!("О системе", "About", ja: "バージョン情報", pt: "Sobre", zh: "关于"),
            other => other,
        };
        return format!("{} · {page_name}", t!("Параметры", "Settings", ja: "設定", pt: "Configurações", zh: "设置"));
    }
    match e.kind {
        crate::apps::Kind::App => t!("应用", "App", ja: "アプリ", pt: "App", zh: "应用").to_string(),
        crate::apps::Kind::File => std::path::Path::new(&e.target).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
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
    let f = Fonts::new(&sc);
    SelectObject(dc, f.txt);
    match st.mode {
        Mode::Quick => paint_quick(dc, st, &f),
        Mode::Search => paint_search(dc, st, &f),
    }
    f.free();
    BitBlt(wdc, 0, 0, cr.right, cr.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    EndPaint(hw, &ps);
}
