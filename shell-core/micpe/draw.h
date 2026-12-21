// SPDX-License-Identifier: GPL-3.0-or-later
// MICPE-Shell shared GDI drawing helpers.
//
// Plain GDI RoundRect / Ellipse / LineTo have no anti-aliasing, which is
// what made every pill, ring and glyph of the Win11 surfaces look jagged.
// These helpers keep the same "draw into any HDC" contract but produce
// smooth edges without GDI+ (the PE image may not carry gdiplus.dll):
// straight parts are filled solid, only the rounded corners go through
// AlphaBlend from small cached per-pixel-alpha bitmaps.
//
// All coordinates are device pixels; rectangles are right/bottom
// exclusive like the rest of GDI. Safe to call from any thread.

#pragma once

#include <windows.h>

// a moved toward b by pctB percent (clamped to 0..100), per channel.
COLORREF MicpeBlendColor(COLORREF a, COLORREF b, int pctB);

// Filled rounded rectangle. radius is the corner radius (not the
// diameter); it is clamped to half of the shorter side, so a square
// with radius = side/2 is a circle and a bar with radius = height/2 a
// pill. radius <= 0 degrades to a plain rectangle.
void MicpeFillRoundRectAA(HDC dc, const RECT &rc, int radius, COLORREF color);

// Border ring drawn inside rc (the outer edge is rc itself).
void MicpeStrokeRoundRectAA(HDC dc, const RECT &rc, int radius, COLORREF color, int width);

// Anti-aliased line segment with round caps, width in pixels. Meant for
// small glyph strokes (magnifier handle, chevrons); each call builds a
// temporary bitmap of the segment's bounding box.
void MicpeDrawLineAA(HDC dc, float x1, float y1, float x2, float y2, float width, COLORREF color);

// Anti-aliased filled polygon (v0.7.10): the polygon is filled
// white into a 4x supersampled off-screen DIB, downsampled to
// per-pixel coverage, and premultiplied-blended into dc in
// `color`. Points are device pixels in dc coordinates. Falls
// back to a plain GDI Polygon when the off-screen path cannot
// run, so the figure is never left undrawn.
void MicpeFillPolygonAA(HDC dc, const POINT *points, int count, COLORREF color);

// Round "person" avatar glyph (head and shoulders in glyph colour on a
// disc) scaled to the square rc, rendered with per-pixel coverage so the
// disc edge and the head/shoulder silhouette are smooth.
void MicpeDrawAvatarAA(HDC dc, const RECT &rc, COLORREF disc, COLORREF glyph);
