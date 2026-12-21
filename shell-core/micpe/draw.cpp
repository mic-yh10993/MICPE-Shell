// SPDX-License-Identifier: GPL-3.0-or-later
// MICPE-Shell shared GDI drawing helpers; see draw.h.

#include <precomp.h>
#include "draw.h"
#include <math.h>
#pragma comment(lib, "msimg32.lib") // AlphaBlend

namespace {

// ---------------------------------------------------------------------------
// small utilities
// ---------------------------------------------------------------------------

int ClampInt(int v, int lo, int hi)
{
    return v < lo ? lo : (v > hi ? hi : v);
}

int MinInt(int a, int b)
{
    return a < b ? a : b;
}

// Solid rectangle without creating a brush: ETO_OPAQUE paints the
// rectangle in the DC background colour.
void FillSolid(HDC dc, int l, int t, int r, int b, COLORREF color)
{
    if (r <= l || b <= t)
        return;
    RECT rc = {l, t, r, b};
    COLORREF old = SetBkColor(dc, color);
    ExtTextOut(dc, 0, 0, ETO_OPAQUE, &rc, NULL, 0, NULL);
    SetBkColor(dc, old);
}

// Aliased fallback, only used when AlphaBlend is unavailable on the
// target DC. Never leaves the figure undrawn.
void GdiRoundRect(HDC dc, const RECT &rc, int radius, COLORREF color, bool ring)
{
    HBRUSH brush = ring ? (HBRUSH)GetStockObject(NULL_BRUSH) : CreateSolidBrush(color);
    HPEN pen = ring ? CreatePen(PS_SOLID, 1, color) : (HPEN)GetStockObject(NULL_PEN);
    HGDIOBJ oldBrush = SelectObject(dc, brush);
    HGDIOBJ oldPen = SelectObject(dc, pen);
    RoundRect(dc, rc.left, rc.top, rc.right, rc.bottom, radius * 2, radius * 2);
    SelectObject(dc, oldBrush);
    SelectObject(dc, oldPen);
    if (!ring)
        DeleteObject(brush);
    else
        DeleteObject(pen);
}

// ---------------------------------------------------------------------------
// corner bitmap cache
//
// A corner bitmap is a (2r x 2r) premultiplied-alpha DIB holding all four
// corners of a rounded rectangle of corner radius r (the top-left
// quadrant is computed, the others are its mirror images), so one source
// bitmap serves the four AlphaBlend calls of a figure.
// ---------------------------------------------------------------------------

struct DrawLock {
    CRITICAL_SECTION cs;
    DrawLock() { InitializeCriticalSection(&cs); }
};

DrawLock &CacheLockObject()
{
    static DrawLock lock;
    return lock;
}

struct LockGuard {
    LockGuard() { EnterCriticalSection(&CacheLockObject().cs); }
    ~LockGuard() { LeaveCriticalSection(&CacheLockObject().cs); }
};

struct Corner {
    int kind;       // 0 = filled corner, 1 = ring corner
    int r;          // outer corner radius, px
    int w;          // ring width, px (ring only)
    COLORREF color;
    HBITMAP bmp;
    unsigned stamp; // last use, for eviction
};

const int kCacheMax = 64;
Corner g_cache[kCacheMax];
int g_cacheCount = 0;
unsigned g_stamp = 0;
HDC g_mem = NULL;

// Coverage (0..255) of pixel (px, py) of the top-left quadrant by the
// ring between radii ri and ro around (ro, ro); 4x4 supersampling.
int Coverage255(int px, int py, float ro, float ri)
{
    int hit = 0;
    for (int sy = 0; sy < 4; ++sy) {
        for (int sx = 0; sx < 4; ++sx) {
            float x = px + (sx + 0.5f) / 4.0f - ro;
            float y = py + (sy + 0.5f) / 4.0f - ro;
            float d2 = x * x + y * y;
            if (d2 <= ro * ro && d2 >= ri * ri)
                ++hit;
        }
    }
    return hit * 255 / 16;
}

HBITMAP CreateArgbDib(int w, int h, DWORD **bitsOut)
{
    BITMAPINFO bmi;
    ZeroMemory(&bmi, sizeof(bmi));
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h; // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    void *bits = NULL;
    HBITMAP bmp = CreateDIBSection(NULL, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!bmp || !bits) {
        if (bmp)
            DeleteObject(bmp);
        return NULL;
    }
    *bitsOut = (DWORD *)bits;
    return bmp;
}

DWORD Premultiplied(COLORREF color, int alpha)
{
    DWORD r = (DWORD)(GetRValue(color) * alpha / 255);
    DWORD g = (DWORD)(GetGValue(color) * alpha / 255);
    DWORD b = (DWORD)(GetBValue(color) * alpha / 255);
    return ((DWORD)alpha << 24) | (r << 16) | (g << 8) | b;
}

HBITMAP BuildCorner(int kind, int r, int w, COLORREF color)
{
    int n = r * 2;
    DWORD *px = NULL;
    HBITMAP bmp = CreateArgbDib(n, n, &px);
    if (!bmp)
        return NULL;
    float ro = (float)r;
    float ri = kind == 1 ? (float)(r - w) : 0.0f;
    if (ri < 0.0f)
        ri = 0.0f;
    for (int y = 0; y < r; ++y) {
        for (int x = 0; x < r; ++x) {
            DWORD v = Premultiplied(color, Coverage255(x, y, ro, ri));
            px[y * n + x] = v;
            px[y * n + (n - 1 - x)] = v;
            px[(n - 1 - y) * n + x] = v;
            px[(n - 1 - y) * n + (n - 1 - x)] = v;
        }
    }
    return bmp;
}

// Caller holds the lock.
HBITMAP GetCorner(int kind, int r, int w, COLORREF color)
{
    for (int i = 0; i < g_cacheCount; ++i) {
        Corner &c = g_cache[i];
        if (c.kind == kind && c.r == r && c.w == w && c.color == color) {
            c.stamp = ++g_stamp;
            return c.bmp;
        }
    }
    HBITMAP bmp = BuildCorner(kind, r, w, color);
    if (!bmp)
        return NULL;
    int slot;
    if (g_cacheCount < kCacheMax) {
        slot = g_cacheCount++;
    } else {
        slot = 0;
        for (int i = 1; i < kCacheMax; ++i)
            if (g_cache[i].stamp < g_cache[slot].stamp)
                slot = i;
        DeleteObject(g_cache[slot].bmp);
    }
    Corner &c = g_cache[slot];
    c.kind = kind;
    c.r = r;
    c.w = w;
    c.color = color;
    c.bmp = bmp;
    c.stamp = ++g_stamp;
    return bmp;
}

BLENDFUNCTION PerPixelAlpha()
{
    BLENDFUNCTION bf;
    bf.BlendOp = AC_SRC_OVER;
    bf.BlendFlags = 0;
    bf.SourceConstantAlpha = 255;
    bf.AlphaFormat = AC_SRC_ALPHA;
    return bf;
}

// Caller holds the lock. Returns false when the DC cannot AlphaBlend.
bool BlitCorners(HDC dc, int l, int t, int r, int b, int rad, HBITMAP bmp)
{
    if (!g_mem)
        g_mem = CreateCompatibleDC(NULL);
    if (!g_mem)
        return false;
    HGDIOBJ old = SelectObject(g_mem, bmp);
    BLENDFUNCTION bf = PerPixelAlpha();
    bool ok = AlphaBlend(dc, l, t, rad, rad, g_mem, 0, 0, rad, rad, bf) != FALSE;
    if (ok) {
        AlphaBlend(dc, r - rad, t, rad, rad, g_mem, rad, 0, rad, rad, bf);
        AlphaBlend(dc, l, b - rad, rad, rad, g_mem, 0, rad, rad, rad, bf);
        AlphaBlend(dc, r - rad, b - rad, rad, rad, g_mem, rad, rad, rad, rad, bf);
    }
    SelectObject(g_mem, old);
    return ok;
}

float SegmentDist2(float px, float py, float x1, float y1, float x2, float y2)
{
    float dx = x2 - x1, dy = y2 - y1;
    float len2 = dx * dx + dy * dy;
    float t = len2 > 0.0f ? ((px - x1) * dx + (py - y1) * dy) / len2 : 0.0f;
    if (t < 0.0f)
        t = 0.0f;
    else if (t > 1.0f)
        t = 1.0f;
    float cx = x1 + dx * t - px;
    float cy = y1 + dy * t - py;
    return cx * cx + cy * cy;
}

} // namespace

// ---------------------------------------------------------------------------
// public API
// ---------------------------------------------------------------------------

COLORREF MicpeBlendColor(COLORREF a, COLORREF b, int pctB)
{
    pctB = ClampInt(pctB, 0, 100);
    int r = GetRValue(a) + (GetRValue(b) - GetRValue(a)) * pctB / 100;
    int g = GetGValue(a) + (GetGValue(b) - GetGValue(a)) * pctB / 100;
    int bl = GetBValue(a) + (GetBValue(b) - GetBValue(a)) * pctB / 100;
    return RGB(r, g, bl);
}

void MicpeFillRoundRectAA(HDC dc, const RECT &rc, int radius, COLORREF color)
{
    int l = rc.left, t = rc.top, r = rc.right, b = rc.bottom;
    if (r <= l || b <= t)
        return;
    int rad = ClampInt(radius, 0, MinInt(r - l, b - t) / 2);
    if (rad < 1) {
        FillSolid(dc, l, t, r, b, color);
        return;
    }
    FillSolid(dc, l + rad, t, r - rad, b, color);
    FillSolid(dc, l, t + rad, l + rad, b - rad, color);
    FillSolid(dc, r - rad, t + rad, r, b - rad, color);

    LockGuard guard;
    HBITMAP bmp = GetCorner(0, rad, 0, color);
    if (!bmp || !BlitCorners(dc, l, t, r, b, rad, bmp))
        GdiRoundRect(dc, rc, rad, color, false);
}

void MicpeStrokeRoundRectAA(HDC dc, const RECT &rc, int radius, COLORREF color, int width)
{
    int l = rc.left, t = rc.top, r = rc.right, b = rc.bottom;
    if (r <= l || b <= t)
        return;
    int half = MinInt(r - l, b - t) / 2;
    width = ClampInt(width, 1, half > 0 ? half : 1);
    int rad = ClampInt(radius, 0, half);
    if (rad < 1) {
        FillSolid(dc, l, t, r, t + width, color);
        FillSolid(dc, l, b - width, r, b, color);
        FillSolid(dc, l, t + width, l + width, b - width, color);
        FillSolid(dc, r - width, t + width, r, b - width, color);
        return;
    }
    if (width > rad)
        width = rad;
    FillSolid(dc, l + rad, t, r - rad, t + width, color);
    FillSolid(dc, l + rad, b - width, r - rad, b, color);
    FillSolid(dc, l, t + rad, l + width, b - rad, color);
    FillSolid(dc, r - width, t + rad, r, b - rad, color);

    LockGuard guard;
    HBITMAP bmp = GetCorner(1, rad, width, color);
    if (!bmp || !BlitCorners(dc, l, t, r, b, rad, bmp))
        GdiRoundRect(dc, rc, rad, color, true);
}

void MicpeDrawLineAA(HDC dc, float x1, float y1, float x2, float y2, float width, COLORREF color)
{
    if (width <= 0.0f)
        return;
    float half = width * 0.5f;
    int left = (int)floorf((x1 < x2 ? x1 : x2) - half) - 1;
    int top = (int)floorf((y1 < y2 ? y1 : y2) - half) - 1;
    int right = (int)ceilf((x1 > x2 ? x1 : x2) + half) + 1;
    int bottom = (int)ceilf((y1 > y2 ? y1 : y2) + half) + 1;
    int w = right - left;
    int h = bottom - top;
    if (w <= 0 || h <= 0 || w > 512 || h > 512)
        return;

    DWORD *px = NULL;
    HBITMAP bmp = CreateArgbDib(w, h, &px);
    if (!bmp)
        return;
    float half2 = half * half;
    for (int y = 0; y < h; ++y) {
        for (int x = 0; x < w; ++x) {
            int hit = 0;
            for (int sy = 0; sy < 4; ++sy) {
                for (int sx = 0; sx < 4; ++sx) {
                    float fx = left + x + (sx + 0.5f) / 4.0f;
                    float fy = top + y + (sy + 0.5f) / 4.0f;
                    if (SegmentDist2(fx, fy, x1, y1, x2, y2) <= half2)
                        ++hit;
                }
            }
            px[y * w + x] = Premultiplied(color, hit * 255 / 16);
        }
    }
    HDC mem = CreateCompatibleDC(dc);
    if (mem) {
        HGDIOBJ old = SelectObject(mem, bmp);
        BLENDFUNCTION bf = PerPixelAlpha();
        AlphaBlend(dc, left, top, w, h, mem, 0, 0, w, h, bf);
        SelectObject(mem, old);
        DeleteDC(mem);
    }
    DeleteObject(bmp);
}

void MicpeFillPolygonAA(HDC dc, const POINT *points, int count, COLORREF color)
{
    if (!dc || !points || count < 3)
        return;
    int l = points[0].x, t = points[0].y, r = l, b = t;
    for (int i = 1; i < count; ++i) {
        if (points[i].x < l) l = points[i].x;
        if (points[i].x > r) r = points[i].x;
        if (points[i].y < t) t = points[i].y;
        if (points[i].y > b) b = points[i].y;
    }
    int w = r - l;
    int h = b - t;
    // GDI fallback, used whenever the supersampled path cannot
    // run (oversize bounds, allocation failure).
    HBRUSH brush = CreateSolidBrush(color);
    if (w <= 0 || h <= 0 || w > 512 || h > 512 || count > 64) {
        if (brush) {
            HGDIOBJ ob = SelectObject(dc, brush);
            HGDIOBJ op = SelectObject(dc, GetStockObject(NULL_PEN));
            Polygon(dc, points, count);
            SelectObject(dc, op);
            SelectObject(dc, ob);
            DeleteObject(brush);
        }
        return;
    }
    const int SS = 4;
    DWORD *ssPx = NULL;
    HBITMAP ssBmp = CreateArgbDib(w * SS, h * SS, &ssPx);
    DWORD *outPx = NULL;
    HBITMAP outBmp = ssBmp ? CreateArgbDib(w, h, &outPx) : NULL;
    HDC mem = (ssBmp && outBmp) ? CreateCompatibleDC(dc) : NULL;
    if (!mem) {
        if (ssBmp)
            DeleteObject(ssBmp);
        if (outBmp)
            DeleteObject(outBmp);
        if (brush) {
            HGDIOBJ ob = SelectObject(dc, brush);
            HGDIOBJ op = SelectObject(dc, GetStockObject(NULL_PEN));
            Polygon(dc, points, count);
            SelectObject(dc, op);
            SelectObject(dc, ob);
            DeleteObject(brush);
        }
        return;
    }
    if (brush)
        DeleteObject(brush);
    for (int i = 0; i < w * SS * h * SS; ++i)
        ssPx[i] = 0;
    POINT scaled[64];
    for (int i = 0; i < count; ++i) {
        scaled[i].x = (points[i].x - l) * SS;
        scaled[i].y = (points[i].y - t) * SS;
    }
    HGDIOBJ old = SelectObject(mem, ssBmp);
    HBRUSH white = CreateSolidBrush(RGB(255, 255, 255));
    HGDIOBJ ob = SelectObject(mem, white);
    HGDIOBJ op = SelectObject(mem, GetStockObject(NULL_PEN));
    Polygon(mem, scaled, count);
    SelectObject(mem, op);
    SelectObject(mem, ob);
    if (white)
        DeleteObject(white);
    // Downsample: coverage = share of filled subpixels (white
    // fill leaves 0x00FFFFFF; untouched subpixels stay 0).
    for (int y = 0; y < h; ++y) {
        for (int x = 0; x < w; ++x) {
            int hit = 0;
            for (int sy = 0; sy < SS; ++sy)
                for (int sx = 0; sx < SS; ++sx)
                    if (ssPx[(y * SS + sy) * (w * SS) + x * SS + sx] != 0)
                        ++hit;
            outPx[y * w + x] = Premultiplied(color, hit * 255 / (SS * SS));
        }
    }
    SelectObject(mem, outBmp);
    BLENDFUNCTION bf = PerPixelAlpha();
    AlphaBlend(dc, l, t, w, h, mem, 0, 0, w, h, bf);
    SelectObject(mem, old);
    DeleteDC(mem);
    DeleteObject(ssBmp);
    DeleteObject(outBmp);
}

void MicpeDrawAvatarAA(HDC dc, const RECT &rc, COLORREF disc, COLORREF glyph)
{
    int w = rc.right - rc.left;
    int h = rc.bottom - rc.top;
    if (w < 4 || h < 4 || w > 256 || h > 256)
        return;
    DWORD *px = NULL;
    HBITMAP bmp = CreateArgbDib(w, h, &px);
    if (!bmp)
        return;
    // Geometry in pixels: disc fills the box; head is a circle of radius
    // d/6 sitting on the centre line; shoulders are the upper half of a
    // circle of radius d/3 whose centre is d/3 below the box centre.
    float d = (float)(w < h ? w : h);
    float cx = w * 0.5f, cy = h * 0.5f;
    float discR = d * 0.5f;
    float headR = d / 6.0f;
    float headCy = cy - headR;
    float bodyR = d / 3.0f;
    float bodyCy = cy + bodyR;
    int dr = GetRValue(disc), dg = GetGValue(disc), db = GetBValue(disc);
    int gr = GetRValue(glyph), gg = GetGValue(glyph), gb = GetBValue(glyph);
    for (int y = 0; y < h; ++y) {
        for (int x = 0; x < w; ++x) {
            int inDisc = 0, inGlyph = 0;
            for (int sy = 0; sy < 4; ++sy) {
                for (int sx = 0; sx < 4; ++sx) {
                    float fx = x + (sx + 0.5f) / 4.0f - cx;
                    float fy = y + (sy + 0.5f) / 4.0f - cy;
                    if (fx * fx + fy * fy > discR * discR)
                        continue;
                    ++inDisc;
                    float hy = fy + cy - headCy;
                    float by = fy + cy - bodyCy;
                    bool head = fx * fx + hy * hy <= headR * headR;
                    bool body = by <= 0.0f && fx * fx + by * by <= bodyR * bodyR;
                    if (head || body)
                        ++inGlyph;
                }
            }
            if (!inDisc) {
                px[y * w + x] = 0;
                continue;
            }
            int onlyDisc = inDisc - inGlyph;
            DWORD a = (DWORD)(inDisc * 255 / 16);
            DWORD r = (DWORD)((onlyDisc * dr + inGlyph * gr) / 16);
            DWORD g = (DWORD)((onlyDisc * dg + inGlyph * gg) / 16);
            DWORD b = (DWORD)((onlyDisc * db + inGlyph * gb) / 16);
            px[y * w + x] = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
    HDC mem = CreateCompatibleDC(dc);
    if (mem) {
        HGDIOBJ old = SelectObject(mem, bmp);
        BLENDFUNCTION bf = PerPixelAlpha();
        AlphaBlend(dc, rc.left, rc.top, w, h, mem, 0, 0, w, h, bf);
        SelectObject(mem, old);
        DeleteDC(mem);
    }
    DeleteObject(bmp);
}
