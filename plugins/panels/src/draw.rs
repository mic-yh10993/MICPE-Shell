// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing helpers for the panels, adapted from plugins/topbar (MIT OR Apache-2.0):
//! GDI+ anti-aliased rounded fills, single-line text, slider tracks and the Wi-Fi arcs.
#![allow(unsafe_op_in_unsafe_fn)]
use std::ptr::null_mut;
use winrust_common::dynapi::gdip::{
    FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen,
    GdipDrawArc, GdipDrawLine, GdipFillEllipse, GdipFillPath, GdipSetPixelOffsetMode, GdipSetSmoothingMode, GpBrush, GpGraphics, GpPath, GpPen, GpSolidFill, LineCapRound, PixelOffsetModeHalf,
    SmoothingModeAntiAlias, UnitPixel,
};
use winrust_common::style::{card, pal, rgb, style};
use windows_sys::Win32::{Foundation::{RECT, SIZE}, Graphics::Gdi::*};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        (x + (y - x) * t) as u32
    };
    ch(0) | ch(8) << 8 | ch(16) << 16
}

pub fn inset(rc: RECT, d: i32) -> RECT {
    RECT { left: rc.left + d, top: rc.top + d, right: rc.right - d, bottom: rc.bottom - d }
}

/// Fills `r` (right / bottom exclusive) in colour `c`; `rad` > 0 rounds the corners (rad = corner diameter), anti-aliased
/// through GDI+. Plain GDI for square boxes and when GDI+ is not available.
pub unsafe fn fill(dc: HDC, r: RECT, c: u32, rad: i32) {
    let rad = if style().square() { 0 } else { rad };
    let (w, h) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let mut g: *mut GpGraphics = null_mut();
    if rad <= 0 || GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
        let b = CreateSolidBrush(c);
        if rad <= 0 {
            FillRect(dc, &r, b);
        } else {
            let (ob, op) = (SelectObject(dc, b), SelectObject(dc, GetStockObject(NULL_PEN)));
            RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, rad, rad);
            SelectObject(dc, ob);
            SelectObject(dc, op);
        }
        DeleteObject(b);
        return;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf); // pixel i spans [i, i+1): straight edges stay crisp
    let (x, y, d) = (r.left as f32, r.top as f32, (rad as f32).min(w).min(h));
    let mut path: *mut GpPath = null_mut();
    GdipCreatePath(FillModeAlternate, &mut path);
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    let mut br: *mut GpSolidFill = null_mut();
    GdipCreateSolidFill(0xFF00_0000 | (c & 255) << 16 | (c & 0xFF00) | (c >> 16 & 255), &mut br); // COLORREF -> ARGB
    GdipFillPath(g, br as *mut GpBrush, path);
    GdipDeleteBrush(br as *mut GpBrush);
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}

pub unsafe fn text(dc: HDC, s: &str, mut r: RECT, c: u32, flags: u32) {
    SetTextColor(dc, c);
    let w = wide(s);
    DrawTextW(dc, w.as_ptr(), -1, &mut r, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
}

/// Width of `s` in the font currently selected into `dc`.
pub unsafe fn text_w(dc: HDC, s: &str) -> i32 {
    let w = wide(s);
    let mut sz: SIZE = std::mem::zeroed();
    GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32 - 1, &mut sz);
    sz.cx
}

/// A raised rounded surface: a hairline edge (a soft shadow on the light style) around `base`.
pub unsafe fn surface(dc: HDC, rc: RECT, base: u32, rad: i32, sc: &dyn Fn(i32) -> i32) {
    let light = style().light();
    if light {
        fill(dc, RECT { top: rc.top + sc(1), bottom: rc.bottom + sc(2), ..rc }, mix(pal().bg, pal().dim, 0.16), rad);
    }
    fill(dc, rc, if light { mix(pal().bg, pal().line, 0.9) } else { mix(base, pal().text, 0.07) }, rad);
    fill(dc, RECT { left: rc.left + 1, top: rc.top + 1, right: rc.right - 1, bottom: rc.bottom - 1 }, base, rad - 2);
}

/// A slider track with a round knob; `frac` 0..1, drawn dimmed when the control is unavailable.
pub unsafe fn track(dc: HDC, rc: RECT, frac: f32, enabled: bool, sc: &dyn Fn(i32) -> i32) {
    let (l, rr, m, th) = (rc.left + sc(10), rc.right - sc(10), (rc.top + rc.bottom) / 2, sc(2).max(1));
    fill(dc, RECT { left: l, top: m - th, right: rr, bottom: m + th }, mix(card(), pal().text, 0.12), 2 * th);
    let x = l + ((rr - l) as f32 * frac.clamp(0.0, 1.0)) as i32;
    let accent = if enabled { pal().accent } else { mix(pal().accent, pal().bg, 0.55) };
    fill(dc, RECT { left: l, top: m - th, right: x.max(l + 2 * th), bottom: m + th }, accent, 2 * th);
    let kr = sc(9);
    fill(dc, RECT { left: x - kr - 1, top: m - kr, right: x + kr + 1, bottom: m + kr + sc(2) }, mix(card(), 0, 0.22), 2 * kr + 2);
    fill(dc, RECT { left: x - kr, top: m - kr, right: x + kr, bottom: m + kr }, if style().light() { rgb(255, 255, 255) } else { mix(pal().text, card(), 0.04) }, 2 * kr);
}

/// The Wi-Fi symbol drawn with anti-aliased arcs: `lit` of the 3 arcs in `on`, the rest in `off`, centered on (cx, cy),
/// `s` px tall. `mark`: 0 none, 1 a cross (not connected).
pub unsafe fn wifi_glyph(dc: HDC, cx: i32, cy: i32, s: i32, lit: i32, on: u32, off: u32, mark: u8) {
    let mut g: *mut GpGraphics = null_mut();
    if GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
        return;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    let argb = |c: u32| 0xFF00_0000 | (c & 255) << 16 | (c & 0xFF00) | (c >> 16 & 255);
    let pen = |c: u32, w: f32| {
        let mut p: *mut GpPen = null_mut();
        GdipCreatePen1(argb(c), w, UnitPixel, &mut p);
        winrust_common::dynapi::gdip::GdipSetPenStartCap(p, LineCapRound);
        winrust_common::dynapi::gdip::GdipSetPenEndCap(p, LineCapRound);
        p
    };
    let (sf, w) = (s as f32, (s as f32 * 0.12).max(1.6));
    let (bx, by) = (cx as f32, cy as f32 + sf * 0.36); // the point the arcs radiate from
    for i in 0..3 {
        let r = sf * (0.30 + 0.25 * i as f32);
        let p = pen(if i < lit { on } else { off }, w);
        GdipDrawArc(g, p, bx - r, by - r, 2.0 * r, 2.0 * r, 225.0, 90.0);
        GdipDeletePen(p);
    }
    let mut br: *mut GpSolidFill = null_mut();
    GdipCreateSolidFill(argb(if lit > 0 { on } else { off }), &mut br);
    GdipFillEllipse(g, br as *mut GpBrush, bx - w * 0.9, by - w * 0.9, w * 1.8, w * 1.8);
    GdipDeleteBrush(br as *mut GpBrush);
    if mark == 1 {
        let (mx, my, mr) = (bx + sf * 0.42, by - sf * 0.08, sf * 0.26);
        let mut bg: *mut GpSolidFill = null_mut();
        GdipCreateSolidFill(argb(pal().bg), &mut bg);
        GdipFillEllipse(g, bg as *mut GpBrush, mx - mr, my - mr, 2.0 * mr, 2.0 * mr);
        GdipDeleteBrush(bg as *mut GpBrush);
        let p = pen(on, (w * 0.8).max(1.4));
        let d = mr * 0.5;
        GdipDrawLine(g, p, mx - d, my - d, mx + d, my + d);
        GdipDrawLine(g, p, mx + d, my - d, mx - d, my + d);
        GdipDeletePen(p);
    }
    GdipDeleteGraphics(g);
}

/// A simple accessibility figure (head + body) for PEs without the Segoe icon font: never a blank tile.
pub unsafe fn person_glyph(dc: HDC, rc: RECT, c: u32, sc: &dyn Fn(i32) -> i32) {
    let (cx, cy) = ((rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2);
    let pen = CreatePen(PS_SOLID, sc(2).max(1), c);
    let brush = CreateSolidBrush(c);
    let (op, ob) = (SelectObject(dc, pen), SelectObject(dc, brush));
    let hr = sc(4);
    Ellipse(dc, cx - hr, cy - sc(11), cx + hr, cy - sc(11) + 2 * hr); // head
    let line = |x1: i32, y1: i32, x2: i32, y2: i32| {
        MoveToEx(dc, x1, y1, null_mut());
        LineTo(dc, x2, y2);
    };
    line(cx, cy - sc(2), cx, cy + sc(5)); // spine
    line(cx - sc(8), cy - sc(1), cx + sc(8), cy - sc(1)); // arms
    line(cx, cy + sc(5), cx - sc(6), cy + sc(12)); // legs
    line(cx, cy + sc(5), cx + sc(6), cy + sc(12));
    SelectObject(dc, op);
    SelectObject(dc, ob);
    DeleteObject(pen);
    DeleteObject(brush);
}

/// The fonts one paint uses, created per paint like the topbar flyout did (cheap enough at panel lifetimes).
pub struct Fonts {
    pub txt: HFONT,
    pub small: HFONT,
    pub glyph: HFONT,
    pub glyph_small: HFONT,
    pub label: HFONT,
    pub title: HFONT,
}

impl Fonts {
    pub unsafe fn new(sc: &dyn Fn(i32) -> i32) -> Fonts {
        let (face, gface) = (wide(winrust_common::style::ui_face()), wide(winrust_common::style::icon_face()));
        let font = |f: &[u16], px: i32, wt: i32| CreateFontW(-sc(px), 0, 0, 0, wt, 0, 0, 0, 1, 0, 0, 5, 0, f.as_ptr());
        Fonts { txt: font(&face, 14, 400), small: font(&face, 12, 400), glyph: font(&gface, 16, 400), glyph_small: font(&gface, 11, 400), label: font(&face, 12, 600), title: font(&face, 15, 600) }
    }
    pub unsafe fn free(&self) {
        for f in [self.txt, self.small, self.glyph, self.glyph_small, self.label, self.title] {
            DeleteObject(f);
        }
    }
}

pub fn glyphs_ok() -> bool {
    winrust_common::style::icon_glyphs()
}
