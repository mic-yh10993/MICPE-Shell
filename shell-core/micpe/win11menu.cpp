// SPDX-License-Identifier: GPL-3.0-or-later
// Win11-style context menu surface; see win11menu.h.

#include <precomp.h>
#include "win11menu.h"
#include "fluent_masks.h"
#include "draw.h"
#include "micpe_components.h" // MicpeDirectResourceIcon
#include "../jconfig/jcfg.h"
#pragma comment(lib, "msimg32.lib")
#include <vector>
#include <string>

#define MICPE_MENU_CLASS TEXT("MicpeContextMenu")

namespace {

struct MenuItem {
    UINT id = 0;
    String text;
    TCHAR access = 0;
    HMENU submenu = NULL;
    bool disabled = false;
    bool separator = false;
    bool checked = false;
    bool isDefault = false;
    HBITMAP bitmap = NULL;
    int bitmapState = 0; // 0 fallback(Fluent), 1 system alpha, 2 system opaque
    COLORREF bitmapKey = 0;
    String verb;
    bool ownerDraw = false;
    ULONG_PTR itemData = 0;
    int glyph = 0;
    int height = 32; // logical px at 96 dpi
};

struct MenuState {
    std::vector<MenuItem> items;
    int hover = -1;
    int width = 0;
    int height = 0;
    HWND parent = NULL;
    HWND child = NULL;
    HWND root = NULL;
    HWND owner = NULL;
    HMENU hmenu = NULL;
    MicpeMenuIfsResolver resolver = NULL;
    void *ctx = NULL;
    UINT idFirst = 0;
    bool done = false;
    UINT result = 0;
    int submenuTimerItem = -1;
    int ignoreUp = 0; // bit1 left, bit2 right: opening release must not select
    HFONT font = NULL;
    HFONT fontBold = NULL;
    bool dark = false;
    COLORREF bg = 0, border = 0, hoverBg = 0, text = 0, textDim = 0, accent = 0;
};

int Sc(int v) {
    HDC dc = GetDC(NULL);
    int dpi = GetDeviceCaps(dc, LOGPIXELSX);
    ReleaseDC(NULL, dc);
    return (v * dpi + 48) / 96;
}

CtxMenuInterfaces *ResolveIfs(MenuState *s, HMENU hmenu) {
    if (s->resolver)
        return s->resolver(hmenu, s->ctx);
    return NULL;
}

bool ForwardMsg(MenuState *s, HMENU hmenu, UINT msg, WPARAM wp, LPARAM lp) {
    CtxMenuInterfaces *ifs = ResolveIfs(s, hmenu);
    if (!ifs)
        return false;
    return ifs->HandleMenuMsg(msg, wp, lp);
}

enum Glyph {
    GL_FILE, GL_FOLDER, GL_CUT, GL_COPY, GL_PASTE, GL_DELETE, GL_RENAME,
    GL_PROPS, GL_NEW, GL_REFRESH, GL_VIEW, GL_SORT, GL_BACK, GL_LINK,
    GL_DOC, GL_FWD, GL_CHECK, GL_CHEVRON,
    GL_OPEN, GL_SHARE, GL_PIN, GL_PERSONALIZE, GL_GROUP, GL_SETTINGS,
    GL_DISPLAY, GL_FOLDER_ADD, GL_PICTURE, GL_DESKTOP, GL_MUSIC,
    GL_VIDEO, GL_DOWNLOAD, GL_RECYCLE, GL_THISPC, GL_DRIVE, GL_MORE,
    GL_CLOSE, GL_TASKMGR
};

int VerbGlyph(LPCWSTR verb) {
    if (!verb || !*verb)
        return GL_FILE;
    if (!_wcsicmp(verb, L"open") || !_wcsicmp(verb, L"explore")) return GL_OPEN;
    if (!_wcsicmp(verb, L"openwith") || !_wcsicmp(verb, L"openas")) return GL_VIEW;
    if (!_wcsicmp(verb, L"cut")) return GL_CUT;
    if (!_wcsicmp(verb, L"copy")) return GL_COPY;
    if (!_wcsicmp(verb, L"paste") || !_wcsicmp(verb, L"pastelink")) return GL_PASTE;
    if (!_wcsicmp(verb, L"delete")) return GL_DELETE;
    if (!_wcsicmp(verb, L"rename") || !_wcsicmp(verb, L"edit")) return GL_RENAME;
    if (!_wcsicmp(verb, L"properties") || !_wcsicmp(verb, L"runas")) return GL_PROPS;
    if (!_wcsicmp(verb, L"new")) return GL_NEW;
    if (!_wcsicmp(verb, L"refresh")) return GL_REFRESH;
    if (!_wcsicmp(verb, L"view") || !_wcsicmp(verb, L"viewmode")) return GL_VIEW;
    if (!_wcsicmp(verb, L"sort") || !_wcsicmp(verb, L"arrange")) return GL_SORT;
    if (!_wcsicmp(verb, L"groupby") || !_wcsicmp(verb, L"group")) return GL_GROUP;
    if (!_wcsicmp(verb, L"undo")) return GL_BACK;
    if (!_wcsicmp(verb, L"link") || !_wcsicmp(verb, L"createshortcut") ||
        !_wcsicmp(verb, L"copypath") || !_wcsicmp(verb, L"copyaspath")) return GL_LINK;
    if (!_wcsicmp(verb, L"print")) return GL_DOC;
    if (!_wcsicmp(verb, L"sendto") || !_wcsicmp(verb, L"share") ||
        !_wcsicmp(verb, L"grantaccess") || !_wcsicmp(verb, L"sharing")) return GL_SHARE;
    if (!_wcsicmp(verb, L"pintohome") || !_wcsicmp(verb, L"pintostart") ||
        !_wcsicmp(verb, L"pin") || !_wcsicmp(verb, L"unpinfromhome") ||
        !_wcsicmp(verb, L"unpin")) return GL_PIN;
    if (!_wcsicmp(verb, L"includeinlibrary") || !_wcsicmp(verb, L"library")) return GL_FOLDER_ADD;
    if (!_wcsicmp(verb, L"personalize")) return GL_PERSONALIZE;
    if (!_wcsicmp(verb, L"display")) return GL_DISPLAY;
    // v0.7.15: verb families (view-mode submenu verbs, modern
    // share) fell through to the generic document glyph.
    if (!_wcsnicmp(verb, L"view", 4)) return GL_VIEW;
    if (wcsstr(verb, L"ModernShare") || wcsstr(verb, L"share")) return GL_SHARE;
    if (wcsstr(verb, L"sort")) return GL_SORT;
    if (wcsstr(verb, L"group")) return GL_GROUP;
    if (wcsstr(verb, L"open")) return GL_OPEN;
    if (wcsstr(verb, L"new")) return GL_NEW;
    if (wcsstr(verb, L"folder")) return GL_FOLDER;
    return GL_FILE;
}

// Verb-class glyph from the visible text (our own desktop entries
// and extension items without a command string). Class keywords
// only, mirroring VerbGlyph's classes.
int TextGlyph(const String &text) {
    auto has = [&](LPCTSTR k) { return text.find(k) != String::npos; };
    if (has(TEXT("任务管理器"))) return GL_TASKMGR;
    if (has(TEXT("关闭"))) return GL_CLOSE;
    if (has(TEXT("固定"))) return GL_PIN;
    if (has(TEXT("共享")) || has(TEXT("授予")) || has(TEXT("发送到"))) return GL_SHARE;
    if (has(TEXT("包含到库"))) return GL_FOLDER_ADD;
    if (has(TEXT("复制文件地址")) || has(TEXT("复制路径")) || has(TEXT("快捷方式"))) return GL_LINK;
    if (has(TEXT("个性化"))) return GL_PERSONALIZE;
    if (has(TEXT("显示"))) return GL_DISPLAY;
    if (has(TEXT("剪切"))) return GL_CUT;
    if (has(TEXT("粘贴"))) return GL_PASTE;
    if (has(TEXT("复制"))) return GL_COPY;
    if (has(TEXT("删除"))) return GL_DELETE;
    if (has(TEXT("重命名"))) return GL_RENAME;
    if (has(TEXT("属性"))) return GL_PROPS;
    if (has(TEXT("新建"))) return GL_NEW;
    if (has(TEXT("刷新"))) return GL_REFRESH;
    if (has(TEXT("排序"))) return GL_SORT;
    if (has(TEXT("分组"))) return GL_GROUP;
    if (has(TEXT("查看"))) return GL_VIEW;
    if (has(TEXT("图标")) || has(TEXT("列表")) || has(TEXT("详细信息")) ||
        has(TEXT("平铺")) || has(TEXT("内容"))) return GL_VIEW;
    if (has(TEXT("自动排列")) || has(TEXT("对齐到网格"))) return GL_GROUP;
    if (has(TEXT("打开"))) return GL_OPEN;
    if (has(TEXT("设置"))) return GL_SETTINGS;
    // v0.7.16: standard submenu entries (新建/排序方式/分组依据/
    // 发送到) carry no verb; class keywords keep them off the
    // generic document glyph (field: submenus all unknown icons).
    if (has(TEXT("文件夹"))) return GL_FOLDER;
    if (has(TEXT("文本文档")) || has(TEXT("文档")) || has(TEXT("公文包"))) return GL_DOC;
    if (has(TEXT("图像")) || has(TEXT("图片")) || has(TEXT("位图"))) return GL_PICTURE;
    if (has(TEXT("压缩"))) return GL_FOLDER;
    if (has(TEXT("名称")) || has(TEXT("修改日期")) || has(TEXT("创建日期")) ||
        has(TEXT("大小")) || has(TEXT("项目类型")) || has(TEXT("类型")) ||
        has(TEXT("递增")) || has(TEXT("递减")) || has(TEXT("升序")) ||
        has(TEXT("降序"))) return GL_SORT;
    if (has(TEXT("桌面"))) return GL_DESKTOP;
    if (has(TEXT("邮件")) || has(TEXT("传真"))) return GL_SHARE;
    if (has(TEXT("音乐")) || has(TEXT("音频"))) return GL_MUSIC;
    if (has(TEXT("视频"))) return GL_VIDEO;
    if (has(TEXT("下载"))) return GL_DOWNLOAD;
    if (has(TEXT("回收站"))) return GL_RECYCLE;
    if (has(TEXT("此电脑")) || has(TEXT("计算机"))) return GL_THISPC;
    if (has(TEXT("驱动器")) || has(TEXT("磁盘"))) return GL_DRIVE;
    if (has(TEXT("选择")) || has(TEXT("浏览"))) return GL_VIEW;
    if (has(TEXT("全部")) || has(TEXT("更多"))) return GL_MORE;
    return GL_FILE;
}

int GlyphFluent(int glyph) {
    switch (glyph) {
    case GL_FILE: return MICPE_FLUENT_FILE;
    case GL_FOLDER: return MICPE_FLUENT_FOLDER;
    case GL_CUT: return MICPE_FLUENT_CUT;
    case GL_COPY: return MICPE_FLUENT_COPY;
    case GL_PASTE: return MICPE_FLUENT_PASTE;
    case GL_DELETE: return MICPE_FLUENT_DELETE;
    case GL_RENAME: return MICPE_FLUENT_RENAME;
    case GL_PROPS: return MICPE_FLUENT_PROPS;
    case GL_NEW: return MICPE_FLUENT_ADD;
    case GL_REFRESH: return MICPE_FLUENT_REFRESH;
    case GL_VIEW: return MICPE_FLUENT_VIEW;
    case GL_SORT: return MICPE_FLUENT_SORT;
    case GL_BACK: return MICPE_FLUENT_BACK;
    case GL_LINK: return MICPE_FLUENT_LINK;
    case GL_DOC: return MICPE_FLUENT_FILE;
    case GL_FWD: return MICPE_FLUENT_FORWARD;
    case GL_CHECK: return MICPE_FLUENT_CHECKMARK;
    case GL_CHEVRON: return MICPE_FLUENT_CHEVRON_RIGHT;
    case GL_OPEN: return MICPE_FLUENT_OPEN;
    case GL_SHARE: return MICPE_FLUENT_SHARE;
    case GL_PIN: return MICPE_FLUENT_PIN;
    case GL_PERSONALIZE: return MICPE_FLUENT_PERSONALIZE;
    case GL_GROUP: return MICPE_FLUENT_GROUP;
    case GL_SETTINGS: return MICPE_FLUENT_SETTINGS;
    case GL_DISPLAY: return MICPE_FLUENT_DISPLAY;
    case GL_FOLDER_ADD: return MICPE_FLUENT_FOLDER_ADD;
    case GL_PICTURE: return MICPE_FLUENT_VIEW;
    case GL_DESKTOP: return MICPE_FLUENT_FOLDER;
    case GL_MUSIC: return MICPE_FLUENT_FILE;
    case GL_VIDEO: return MICPE_FLUENT_VIEW;
    case GL_DOWNLOAD: return MICPE_FLUENT_FOLDER;
    case GL_RECYCLE: return MICPE_FLUENT_DELETE;
    case GL_THISPC: return MICPE_FLUENT_FOLDER;
    case GL_DRIVE: return MICPE_FLUENT_FOLDER;
    case GL_MORE: return MICPE_FLUENT_CHEVRON_RIGHT;
    case GL_CLOSE: return MICPE_FLUENT_CLOSE;
    case GL_TASKMGR: return MICPE_FLUENT_TASKMGR;
    default: return MICPE_FLUENT_FILE;
    }
}

// Draw one Fluent alpha mask tinted `color` into rc. False when no
// mask fits (caller falls back to the GDI glyph shapes below).
bool DrawFluentGlyph(HDC dc, int glyph, const RECT &rc, COLORREF color) {
    int want = rc.right - rc.left;
    if (want <= 0)
        return false;
    const MicpeFluentMask *best = NULL;
    int fid = GlyphFluent(glyph);
    for (int i = 0; i < kMicpeFluentMaskCount; ++i) {
        const MicpeFluentMask &m = kMicpeFluentMasks[i];
        if (m.icon != fid)
            continue;
        if (!best || (m.size >= want && (best->size < want || m.size < best->size)) ||
            (m.size < want && m.size > best->size))
            best = &m;
    }
    if (!best)
        return false;
    int sz = best->size;
    BITMAPINFO bmi = { 0 };
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = sz;
    bmi.bmiHeader.biHeight = -sz;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    void *bits = NULL;
    HBITMAP bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!bmp || !bits) {
        if (bmp) DeleteObject(bmp);
        return false;
    }
    DWORD *px = (DWORD *)bits;
    int r = GetRValue(color), g = GetGValue(color), b = GetBValue(color);
    for (int i = 0; i < sz * sz; ++i) {
        int a = best->alpha[i];
        px[i] = ((DWORD)a << 24) | ((DWORD)(r * a / 255) << 16) |
                ((DWORD)(g * a / 255) << 8) | (DWORD)(b * a / 255);
    }
    HDC mdc = CreateCompatibleDC(dc);
    HGDIOBJ ob = SelectObject(mdc, bmp);
    BLENDFUNCTION bf = { AC_SRC_OVER, 0, 255, AC_SRC_ALPHA };
    BOOL ok = AlphaBlend(dc, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top,
                         mdc, 0, 0, sz, sz, bf);
    SelectObject(mdc, ob);
    DeleteDC(mdc);
    DeleteObject(bmp);
    return ok != FALSE;
}

// ---------------------------------------------------------------------------
// v0.7.6 menu bitmap pixel validation (mirror of the Rust surface):
// a system bitmap is drawn only when it carries real, non-generic
// artwork; blank / white-square / generic-placeholder bitmaps fall
// back to the Fluent verb glyph.
// ---------------------------------------------------------------------------

bool MenuForceFallback() {
    static int force = -1;
    if (force < 0) {
        TCHAR buf[8] = { 0 };
        DWORD n = GetEnvironmentVariable(TEXT("MICPE_ICON_FORCE_FALLBACK"), buf, 8);
        force = (n > 0 && _tcscmp(buf, TEXT("0")) != 0) ? 1 : 0;
    }
    return force != 0;
}

int ChannelDiff(DWORD a, DWORD b) {
    int dr = (int)((a >> 16) & 0xFF) - (int)((b >> 16) & 0xFF);
    int dg = (int)((a >> 8) & 0xFF) - (int)((b >> 8) & 0xFF);
    int db = (int)(a & 0xFF) - (int)(b & 0xFF);
    if (dr < 0) dr = -dr;
    if (dg < 0) dg = -dg;
    if (db < 0) db = -db;
    int m = dr > dg ? dr : dg;
    return m > db ? m : db;
}

DWORD BgDword(COLORREF c) {
    return 0xFF000000 | ((DWORD)GetRValue(c) << 16) | ((DWORD)GetGValue(c) << 8) | (DWORD)GetBValue(c);
}

// 8x8 average-luminance hash over the visible artwork.
unsigned long long ArtworkHash(int w, int h, const DWORD *px, DWORD bg) {
    int cells[64] = { 0 };
    for (int cy = 0; cy < 8; ++cy) {
        for (int cx = 0; cx < 8; ++cx) {
            int x0 = cx * w / 8, x1 = (cx + 1) * w / 8;
            int y0 = cy * h / 8, y1 = (cy + 1) * h / 8;
            if (x1 <= x0) x1 = x0 + 1;
            if (y1 <= y0) y1 = y0 + 1;
            int sum = 0, n = 0;
            for (int y = y0; y < y1 && y < h; ++y) {
                for (int x = x0; x < x1 && x < w; ++x) {
                    DWORD c = px[y * w + x];
                    DWORD use = ((c >> 24) >= 16) ? c : bg;
                    sum += ((int)((use >> 16) & 0xFF) * 3 + (int)((use >> 8) & 0xFF) * 6 +
                            (int)(use & 0xFF)) / 10;
                    ++n;
                }
            }
            cells[cy * 8 + cx] = n ? sum / n : 0;
        }
    }
    int avg = 0;
    for (int i = 0; i < 64; ++i) avg += cells[i];
    avg /= 64;
    unsigned long long hash = 0;
    for (int i = 0; i < 64; ++i)
        if (cells[i] > avg)
            hash |= 1ULL << i;
    return hash;
}

// v0.7.13: the generic artwork signatures come from a direct
// shell32 resource read (0 = generic document, 2 = generic
// app), never SHGetFileInfo - the shell icon chain is what
// blocks / hands back placeholders in a slim PE.
bool GenericHashProbe(int shell32Index, DWORD bg, unsigned long long *hashOut) {
    TCHAR shell32Path[MAX_PATH] = { 0 };
    if (!ExpandEnvironmentStrings(TEXT("%SystemRoot%\\System32\\shell32.dll"),
                                  shell32Path, MAX_PATH))
        return false;
    HICON icon = MicpeDirectResourceIcon(shell32Path, shell32Index, 32);
    if (!icon)
        return false;
    const int px = 32;
    HDC dc = CreateCompatibleDC(NULL);
    BITMAPINFO bmi = { 0 };
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = px;
    bmi.bmiHeader.biHeight = -px;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    void *bits = NULL;
    HBITMAP bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
    bool ok = false;
    if (bmp && bits) {
        HGDIOBJ ob = SelectObject(dc, bmp);
        DWORD *pixels = (DWORD *)bits;
        for (int i = 0; i < px * px; ++i)
            pixels[i] = bg;
        DrawIconEx(dc, 0, 0, icon, px, px, 0, NULL, DI_NORMAL);
        *hashOut = ArtworkHash(px, px, pixels, bg);
        SelectObject(dc, ob);
        DeleteObject(bmp);
        ok = true;
    }
    DeleteDC(dc);
    DestroyIcon(icon);
    return ok;
}

int BgLuminance(DWORD bg) {
    return ((int)((bg >> 16) & 0xFF) * 299 + (int)((bg >> 8) & 0xFF) * 587 +
            (int)(bg & 0xFF) * 114) / 1000;
}

bool IsGenericArtwork(unsigned long long hash, DWORD bg) {
    // v0.7.13: the cached signatures are per background shade.
    // The artwork hash composites over `bg`, so a signature
    // taken on the light menu does not match the same artwork
    // on the dark menu (and vice versa); one shared cache made
    // the generic check silently shade-dependent on whichever
    // menu opened first.
    struct Slot {
        bool ready = false, docOk = false, appOk = false;
        unsigned long long docHash = 0, appHash = 0;
    };
    static Slot slots[2]; // 0 = light bg, 1 = dark bg
    Slot &slot = slots[BgLuminance(bg) < 128 ? 1 : 0];
    if (!slot.ready) {
        slot.ready = true;
        slot.docOk = GenericHashProbe(0, bg, &slot.docHash);
        slot.appOk = GenericHashProbe(2, bg, &slot.appHash);
    }
    auto dist = [](unsigned long long a, unsigned long long b) {
        unsigned long long x = a ^ b;
        int n = 0;
        while (x) { n += (int)(x & 1); x >>= 1; }
        return n;
    };
    return (slot.docOk && dist(hash, slot.docHash) <= 5) ||
           (slot.appOk && dist(hash, slot.appHash) <= 5);
}

// 0 fallback, 1 system alpha, 2 system opaque (keyOut set).
int ValidateMenuBitmap(HBITMAP bmp, COLORREF bgColor, COLORREF *keyOut) {
    *keyOut = 0;
    if (MenuForceFallback())
        return 0;
    if (!bmp || bmp == HBMMENU_CALLBACK || (UINT_PTR)bmp < 0x10000)
        return 0;
    BITMAP bi = { 0 };
    if (!GetObject(bmp, sizeof(bi), &bi) || bi.bmWidth <= 0 || bi.bmHeight <= 0 ||
        bi.bmWidth > 128 || bi.bmHeight > 128)
        return 0;
    int w = (int)bi.bmWidth, h = (int)bi.bmHeight;
    HDC dc = GetDC(NULL);
    if (!dc)
        return 0;
    BITMAPINFO bmi = { 0 };
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    std::vector<DWORD> px((size_t)w * h);
    int got = GetDIBits(dc, bmp, 0, h, px.data(), &bmi, DIB_RGB_COLORS);
    ReleaseDC(NULL, dc);
    if (!got)
        return 0;
    DWORD bg = BgDword(bgColor);
    bool alphaAny = false;
    for (DWORD c : px)
        if ((c >> 24) >= 16) { alphaAny = true; break; }
    int need = (w * h) / 25;
    if (need < 8) need = 8;
    auto contrastOf = [&](DWORD ref, bool needAlpha, int *distinctOut) {
        int contrast = 0;
        DWORD seen[8] = { 0 };
        int seenN = 0;
        for (DWORD c : px) {
            if (needAlpha && (c >> 24) < 16)
                continue;
            if (ChannelDiff(c, ref) > 28) {
                ++contrast;
                DWORD key = c & 0x00F8F8F8;
                bool dup = false;
                for (int i = 0; i < seenN; ++i)
                    if (seen[i] == key) dup = true;
                if (!dup && seenN < 8)
                    seen[seenN++] = key;
            }
        }
        *distinctOut = seenN;
        return contrast;
    };
    // v0.7.13 light/dark direction criteria: artwork whose body
    // is mostly near-black vanishes on the dark menu, mostly
    // near-white vanishes on the light menu - both fall back to
    // the Fluent glyph, which is tinted for the shade. `body`
    // counts the artwork pixels (near-opaque alpha pixels, or
    // non-key pixels of an opaque bitmap).
    bool darkBg = BgLuminance(bg) < 128;
    auto bodyVanishes = [&](int body, int nearBlack, int nearWhite) {
        if (body <= 0)
            return false; // no near-opaque body to judge; contrast decides
        return darkBg ? (nearBlack * 2 > body) : (nearWhite * 2 > body);
    };
    int state;
    unsigned long long hash;
    if (alphaAny) {
        int distinct = 0;
        if (contrastOf(bg, true, &distinct) < need || distinct < 3)
            return 0;
        int body = 0, nearBlack = 0, nearWhite = 0;
        for (DWORD c : px) {
            if ((c >> 24) < 200)
                continue;
            ++body;
            int r = (int)((c >> 16) & 0xFF), g = (int)((c >> 8) & 0xFF), b = (int)(c & 0xFF);
            int mx = r > g ? (r > b ? r : b) : (g > b ? g : b);
            int mn = r < g ? (r < b ? r : b) : (g < b ? g : b);
            if (mx <= 32) ++nearBlack;
            if (mn >= 232) ++nearWhite;
        }
        if (bodyVanishes(body, nearBlack, nearWhite))
            return 0;
        state = 1;
        hash = ArtworkHash(w, h, px.data(), bg);
    } else {
        DWORD key = px[0] & 0x00FFFFFF;
        // The key (background) colour of an opaque bitmap must
        // sit on the same side of the light/dark line as the
        // menu background; a white-keyed bitmap on the dark
        // menu (or black-keyed on the light menu) would paint
        // as a solid block of the wrong shade.
        if ((BgLuminance(key | 0xFF000000) < 128) != darkBg)
            return 0;
        int distinct = 0;
        if (contrastOf(key, false, &distinct) < need || distinct < 3)
            return 0;
        int body = 0, nearBlack = 0, nearWhite = 0;
        for (DWORD c : px) {
            if ((c & 0x00FFFFFF) == key)
                continue;
            ++body;
            int r = (int)((c >> 16) & 0xFF), g = (int)((c >> 8) & 0xFF), b = (int)(c & 0xFF);
            int mx = r > g ? (r > b ? r : b) : (g > b ? g : b);
            int mn = r < g ? (r < b ? r : b) : (g < b ? g : b);
            if (mx <= 32) ++nearBlack;
            if (mn >= 232) ++nearWhite;
        }
        if (bodyVanishes(body, nearBlack, nearWhite))
            return 0;
        state = 2;
        *keyOut = RGB((key >> 16) & 0xFF, (key >> 8) & 0xFF, key & 0xFF);
        hash = ArtworkHash(w, h, px.data(), key | 0xFF000000);
    }
    if (IsGenericArtwork(hash, bg))
        return 0;
    return state;
}

// Copy a validated system menu bitmap into our own premultiplied
// 32bpp DIB (mirror of the Rust surface). Field root cause
// (2027-01-01, right-click icons basically all blank in PE):
// paint AlphaBlended the borrowed hbmpItem; a DDB / straight-
// alpha handle reads fine via GetDIBits (validation passes) but
// AlphaBlend renders it transparent. Paint only owned pixels.
// Design reference only; code is ours. NULL -> Fluent glyph.
HBITMAP OwnedDibCopy(HBITMAP bmp, int state) {
    BITMAP bi = { 0 };
    if (!bmp || !GetObject(bmp, sizeof(bi), &bi) || bi.bmWidth <= 0 ||
        bi.bmHeight <= 0 || bi.bmWidth > 128 || bi.bmHeight > 128)
        return NULL;
    int w = (int)bi.bmWidth, h = (int)bi.bmHeight;
    HDC dc = GetDC(NULL);
    if (!dc)
        return NULL;
    BITMAPINFO bmi = { 0 };
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    std::vector<DWORD> px((size_t)w * h);
    int got = GetDIBits(dc, bmp, 0, h, px.data(), &bmi, DIB_RGB_COLORS);
    void *bits = NULL;
    HBITMAP dib = got ? CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0) : NULL;
    ReleaseDC(NULL, dc);
    if (!dib || !bits) {
        if (dib) DeleteObject(dib);
        return NULL;
    }
    DWORD *dst = (DWORD *)bits;
    for (size_t i = 0; i < px.size(); ++i) {
        DWORD c = px[i];
        if (state == 1) {
            DWORD a = (c >> 24) & 0xFF;
            dst[i] = (a << 24) | ((((c >> 16) & 0xFF) * a / 255) << 16) |
                     ((((c >> 8) & 0xFF) * a / 255) << 8) | ((c & 0xFF) * a / 255);
        } else {
            dst[i] = c | 0xFF000000;
        }
    }
    return dib;
}

void FreeItemBitmaps(MenuState *s) {
    for (MenuItem &it : s->items) {
        if (it.bitmap) {
            DeleteObject(it.bitmap);
            it.bitmap = NULL;
        }
    }
}

const char *IconSourceName(const MenuItem &it) {
    if (it.ownerDraw) return "owner";
    return it.bitmapState ? "system" : "fluent";
}

void LogMenuIcons(const std::vector<MenuItem> &items, const char *surface) {
    int system = 0, fluent = 0, owner = 0;
    for (const MenuItem &it : items) {
        if (it.separator) continue;
        const char *n = IconSourceName(it);
        if (!strcmp(n, "system")) ++system;
        else if (!strcmp(n, "owner")) ++owner;
        else ++fluent;
    }
    TCHAR path[MAX_PATH];
    if (!GetTempPath(MAX_PATH, path))
        return;
    String logPath = String(path) + TEXT("micpe-open.log");
    FILE *f = NULL;
    if (_tfopen_s(&f, logPath.c_str(), TEXT("a")) == 0 && f) {
        fprintf(f, "menu-icons surface=%s items=%d system=%d fluent=%d owner=%d forced=%d\n",
                surface, (int)items.size(), system, fluent, owner, MenuForceFallback() ? 1 : 0);
        fclose(f);
    }
}

int OpeningIgnoreUp() {
    int bits = 0;
    if (GetAsyncKeyState(VK_LBUTTON) < 0) bits |= 1;
    if (GetAsyncKeyState(VK_RBUTTON) < 0) bits |= 2;
    return bits;
}

void DrawGlyph(HDC dc, int glyph, const RECT &rc, COLORREF color) {
    if (DrawFluentGlyph(dc, glyph, rc, color))
        return;
    float u = (rc.right - rc.left) / 20.0f;
    float ox = (float)rc.left, oy = (float)rc.top;
    auto X = [&](float v) { return (int)(ox + v * u); };
    auto Y = [&](float v) { return (int)(oy + v * u); };
    HPEN pen = CreatePen(PS_SOLID, u > 0.9f ? 2 : 1, color);
    HBRUSH brush = CreateSolidBrush(color);
    HGDIOBJ op = SelectObject(dc, pen);
    HGDIOBJ ob = SelectObject(dc, brush);
    auto line = [&](float a, float b, float c, float d) {
        MoveToEx(dc, X(a), Y(b), NULL);
        LineTo(dc, X(c), Y(d));
    };
    auto rectO = [&](float a, float b, float c, float d) {
        HGDIOBJ nb = SelectObject(dc, GetStockObject(NULL_BRUSH));
        Rectangle(dc, X(a), Y(b), X(c), Y(d));
        SelectObject(dc, nb);
    };
    auto rectF = [&](float a, float b, float c, float d) {
        RECT r = { X(a), Y(b), X(c), Y(d) };
        FillRect(dc, &r, brush);
    };
    auto poly = [&](std::initializer_list<std::pair<float, float>> pts) {
        std::vector<POINT> p;
        for (auto &pr : pts)
            p.push_back({ X(pr.first), Y(pr.second) });
        Polygon(dc, p.data(), (int)p.size());
    };
    switch (glyph) {
    case GL_FOLDER:
        rectO(2, 6, 18, 16); line(2, 9, 18, 9); line(2, 6, 8, 6); line(8, 6, 10, 9);
        break;
    case GL_CUT:
        line(4, 4, 16, 16); line(16, 4, 4, 16);
        Ellipse(dc, X(2), Y(2), X(6), Y(6)); Ellipse(dc, X(2), Y(14), X(6), Y(18));
        break;
    case GL_COPY:
        rectO(6, 6, 17, 17); rectO(3, 3, 14, 14);
        break;
    case GL_PASTE:
        rectO(5, 4, 15, 17); rectF(8, 2, 12, 5);
        break;
    case GL_DELETE:
        rectO(5, 5, 15, 17); line(3, 5, 17, 5); line(8, 5, 8, 3); line(12, 5, 12, 3);
        line(8, 8, 8, 14); line(12, 8, 12, 14);
        break;
    case GL_RENAME:
        poly({ {13, 3}, {17, 7}, {8, 16}, {4, 17}, {5, 13} });
        break;
    case GL_PROPS:
        rectO(4, 4, 16, 16); line(4, 9, 16, 9); line(4, 13, 16, 13);
        break;
    case GL_NEW:
        line(10, 4, 10, 16); line(4, 10, 16, 10);
        break;
    case GL_REFRESH:
        Arc(dc, X(4), Y(4), X(16), Y(16), X(16), Y(8), X(8), Y(16));
        poly({ {16, 3}, {16, 8}, {11, 8} });
        break;
    case GL_VIEW:
        rectO(3, 3, 9, 9); rectO(11, 3, 17, 9); rectO(3, 11, 9, 17); rectO(11, 11, 17, 17);
        break;
    case GL_SORT:
        line(6, 4, 6, 16); poly({ {3, 13}, {9, 13}, {6, 17} });
        line(14, 16, 14, 4); poly({ {11, 7}, {17, 7}, {14, 3} });
        break;
    case GL_BACK:
        line(13, 4, 6, 10); line(6, 10, 13, 16); line(6, 10, 16, 10);
        break;
    case GL_LINK:
        rectO(3, 6, 12, 15); rectO(8, 3, 17, 12);
        break;
    case GL_DOC:
        rectO(5, 3, 15, 17); line(7, 8, 13, 8); line(7, 11, 13, 11); line(7, 14, 11, 14);
        break;
    case GL_FWD:
        line(7, 4, 14, 10); line(14, 10, 7, 16); line(4, 10, 14, 10);
        break;
    case GL_CHECK:
        line(4, 11, 8, 15); line(8, 15, 16, 5);
        break;
    case GL_CHEVRON:
        line(7, 4, 13, 10); line(13, 10, 7, 16);
        break;
    case GL_OPEN:
        rectO(2, 6, 18, 16); line(11, 4, 17, 4); line(17, 4, 17, 10); line(17, 4, 12, 9);
        break;
    case GL_SHARE:
        Ellipse(dc, X(3), Y(8), X(7), Y(12)); Ellipse(dc, X(13), Y(2), X(17), Y(6)); Ellipse(dc, X(13), Y(14), X(17), Y(18));
        line(6, 9, 13, 5); line(6, 11, 13, 15);
        break;
    case GL_PIN:
        poly({ {10, 3}, {13, 7}, {13, 12}, {7, 12}, {7, 7} }); line(10, 12, 10, 17);
        break;
    case GL_PERSONALIZE:
        poly({ {13, 3}, {17, 7}, {8, 16}, {4, 17}, {5, 13} }); line(4, 18, 16, 18);
        break;
    case GL_GROUP:
        rectO(3, 5, 17, 9); rectO(3, 11, 17, 15);
        break;
    case GL_SETTINGS:
        Ellipse(dc, X(6), Y(6), X(14), Y(14));
        line(10, 3, 10, 6); line(10, 14, 10, 17); line(3, 10, 6, 10); line(14, 10, 17, 10);
        break;
    case GL_DISPLAY:
        rectO(3, 4, 17, 14); line(7, 17, 13, 17); line(10, 14, 10, 17);
        break;
    case GL_FOLDER_ADD:
        rectO(2, 6, 18, 16); line(2, 9, 18, 9); line(14, 11, 14, 15); line(12, 13, 16, 13);
        break;
    case GL_CLOSE:
        line(5, 5, 15, 15); line(15, 5, 5, 15);
        break;
    case GL_TASKMGR:
        rectO(3, 4, 17, 16); line(5, 12, 8, 12); line(10, 7, 12, 13); line(13, 10, 15, 10);
        break;
    default:
        rectO(5, 3, 15, 17);
        break;
    }
    SelectObject(dc, ob);
    SelectObject(dc, op);
    DeleteObject(brush);
    DeleteObject(pen);
}

String StripAccess(const String &raw, TCHAR *accessOut) {
    String out;
    *accessOut = 0;
    for (size_t i = 0; i < raw.size(); ++i) {
        if (raw[i] == TEXT('&') && i + 1 < raw.size()) {
            if (raw[i + 1] == TEXT('&')) {
                out += TEXT('&');
                ++i;
            } else {
                if (!*accessOut)
                    *accessOut = (TCHAR)towlower(raw[i + 1]);
                out += raw[i + 1];
                ++i;
            }
        } else {
            out += raw[i];
        }
    }
    return out;
}

std::vector<MenuItem> Enumerate(HMENU hmenu, MenuState *proto) {
    std::vector<MenuItem> items;
    CtxMenuInterfaces *ifs = ResolveIfs(proto, hmenu);
    int count = GetMenuItemCount(hmenu);
    for (int i = 0; i < count; ++i) {
        MENUITEMINFO mii = { 0 };
        mii.cbSize = sizeof(mii);
        mii.fMask = MIIM_ID | MIIM_SUBMENU | MIIM_STATE | MIIM_FTYPE | MIIM_STRING | MIIM_BITMAP | MIIM_DATA;
        GetMenuItemInfo(hmenu, i, TRUE, &mii);
        std::vector<TCHAR> buf(mii.cch + 2, 0);
        mii.dwTypeData = buf.data();
        mii.cch = (UINT)buf.size();
        GetMenuItemInfo(hmenu, i, TRUE, &mii);
        MenuItem it;
        it.id = mii.wID;
        it.text = StripAccess(String(buf.data()), &it.access);
        it.submenu = mii.hSubMenu;
        it.disabled = (mii.fState & (MFS_DISABLED | MFS_GRAYED)) != 0;
        it.separator = (mii.fType & MFT_SEPARATOR) != 0;
        it.checked = (mii.fState & MFS_CHECKED) != 0;
        it.isDefault = (mii.fState & MFS_DEFAULT) != 0;
        it.bitmap = mii.hbmpItem;
        it.ownerDraw = (mii.fType & MFT_OWNERDRAW) != 0;
        it.itemData = mii.dwItemData;
        it.height = it.separator ? 9 : 32;
        if (!it.separator && ifs && ifs->_pctxmenu && it.id >= proto->idFirst &&
            it.id < proto->idFirst + 0x7000) {
            // only the shell's own id range: our verb ids (0x7001+)
            // must never reach GetCommandString (run 231: the entry
            // menu stalled before its window appeared)
            WCHAR verb[MAX_PATH] = { 0 };
            if (SUCCEEDED(ifs->_pctxmenu->GetCommandString(it.id - proto->idFirst, GCS_VERBW, NULL, (char *)verb, MAX_PATH)) && verb[0]) {
                it.verb = verb;
                it.glyph = VerbGlyph(verb);
            } else if (SUCCEEDED(ifs->_pctxmenu->GetCommandString(it.id, GCS_VERBW, NULL, (char *)verb, MAX_PATH)) && verb[0]) {
                it.verb = verb;
                it.glyph = VerbGlyph(verb);
            }
        }
        if (!it.separator && it.glyph == GL_FILE)
            it.glyph = TextGlyph(it.text);
        if (!it.separator && !it.ownerDraw)
            it.bitmapState = ValidateMenuBitmap(it.bitmap, proto->bg, &it.bitmapKey);
        // Own the validated pixels; borrowed hbmpItem never painted.
        it.bitmap = it.bitmapState ? OwnedDibCopy(it.bitmap, it.bitmapState) : NULL;
        if (!it.bitmap)
            it.bitmapState = 0;
        items.push_back(it);
    }
    // Clean invalid residue (mirror of Rust surface): drop
    // empty-text non-separator items (owner-draw kept), collapse
    // leading/trailing/double separators. Fallback untouched.
    std::vector<MenuItem> cleaned;
    for (MenuItem &it : items) {
        bool blank = it.text.find_first_not_of(TEXT(" \t")) == String::npos;
        if (!it.separator && !it.ownerDraw && blank) {
            if (it.bitmap) DeleteObject(it.bitmap);
            continue;
        }
        if (it.separator && (cleaned.empty() || cleaned.back().separator))
            continue;
        cleaned.push_back(it);
    }
    while (!cleaned.empty() && cleaned.back().separator)
        cleaned.pop_back();
    return cleaned;
}

void Measure(MenuState *s) {
    HDC dc = GetDC(NULL);
    HGDIOBJ of = SelectObject(dc, s->font);
    int w = Sc(220);
    for (size_t i = 0; i < s->items.size(); ++i) {
        MenuItem &it = s->items[i];
        if (it.separator)
            continue;
        if (it.ownerDraw) {
            MEASUREITEMSTRUCT mis = { 0 };
            mis.CtlType = ODT_MENU;
            mis.itemID = it.id;
            mis.itemData = it.itemData;
            mis.itemHeight = Sc(32);
            mis.itemWidth = Sc(180);
            if (ForwardMsg(s, s->hmenu, WM_MEASUREITEM, 0, (LPARAM)&mis)) {
                int h = (int)mis.itemHeight;
                it.height = (h < Sc(28) ? Sc(28) : (h > Sc(72) ? Sc(72) : h)) * 96 / (GetDeviceCaps(dc, LOGPIXELSX) ? GetDeviceCaps(dc, LOGPIXELSX) : 96);
                if (it.height < 28) it.height = 28;
                if (it.height > 72) it.height = 72;
                w = max(w, (int)mis.itemWidth + Sc(56));
                continue;
            }
        }
        SIZE sz = { 0 };
        GetTextExtentPoint32(dc, it.text.c_str(), (int)it.text.size(), &sz);
        w = max(w, (int)sz.cx + Sc(72));
    }
    SelectObject(dc, of);
    ReleaseDC(NULL, dc);
    s->width = min(w, Sc(460));
    int h = Sc(8);
    for (auto &it : s->items)
        h += Sc(it.height);
    s->height = h;
}

RECT ItemRect(MenuState *s, int idx) {
    int y = Sc(4);
    for (int i = 0; i < (int)s->items.size(); ++i) {
        int h = Sc(s->items[i].height);
        if (i == idx)
            return { 0, y, s->width, y + h };
        y += h;
    }
    return { 0, y, s->width, y };
}

int HitItem(MenuState *s, POINT pt) {
    int y = Sc(4);
    for (int i = 0; i < (int)s->items.size(); ++i) {
        int h = Sc(s->items[i].height);
        if (pt.y >= y && pt.y < y + h)
            return s->items[i].separator ? -1 : i;
        y += h;
    }
    return -1;
}

MenuState *StateOf(HWND hwnd) {
    return (MenuState *)GetWindowLongPtr(hwnd, GWLP_USERDATA);
}

void Paint(HWND hwnd, MenuState *s) {
    PAINTSTRUCT ps;
    HDC hdc = BeginPaint(hwnd, &ps);
    RECT rc;
    GetClientRect(hwnd, &rc);
    HDC mem = CreateCompatibleDC(hdc);
    HBITMAP bmp = CreateCompatibleBitmap(hdc, rc.right, rc.bottom);
    HGDIOBJ ob = SelectObject(mem, bmp);
    HBRUSH bg = CreateSolidBrush(s->bg);
    FillRect(mem, &rc, bg);
    DeleteObject(bg);
    int radius = THEME_RADIUS();
    if (radius < 4) radius = 4;
    MicpeStrokeRoundRectAA(mem, rc, Sc(radius), s->border, 1);
    SetBkMode(mem, TRANSPARENT);
    for (int i = 0; i < (int)s->items.size(); ++i) {
        MenuItem &it = s->items[i];
        RECT r = ItemRect(s, i);
        if (it.separator) {
            int y = (r.top + r.bottom) / 2;
            HPEN p2 = CreatePen(PS_SOLID, 1, s->border);
            HGDIOBJ op2 = SelectObject(mem, p2);
            MoveToEx(mem, Sc(38), y, NULL);
            LineTo(mem, rc.right - Sc(12), y);
            SelectObject(mem, op2);
            DeleteObject(p2);
            continue;
        }
        if (i == s->hover && !it.disabled) {
            RECT hr = { Sc(4), r.top + 1, rc.right - Sc(4), r.bottom - 1 };
            MicpeFillRoundRectAA(mem, hr, Sc(4), s->hoverBg);
        }
        COLORREF fg = it.disabled ? s->textDim : s->text;
        RECT ir = { Sc(11), r.top + (r.bottom - r.top - Sc(16)) / 2, Sc(11) + Sc(16), r.top + (r.bottom - r.top - Sc(16)) / 2 + Sc(16) };
        if (it.ownerDraw) {
            // hwndItem carries the HMENU for menus; clip to the
            // item rect and pre-set font/colours so an extension
            // cannot paint fragments outside its item.
            int saved = SaveDC(mem);
            IntersectClipRect(mem, r.left, r.top, r.right, r.bottom);
            SelectObject(mem, s->font);
            SetTextColor(mem, fg);
            SetBkColor(mem, s->bg);
            DRAWITEMSTRUCT dis = { 0 };
            dis.CtlType = ODT_MENU;
            dis.itemID = it.id;
            dis.itemAction = ODA_DRAWENTIRE;
            dis.itemState = (i == s->hover) ? ODS_SELECTED : 0;
            dis.hwndItem = (HWND)s->hmenu;
            dis.hDC = mem;
            dis.rcItem = r;
            dis.itemData = it.itemData;
            bool drawn = ForwardMsg(s, s->hmenu, WM_DRAWITEM, 0, (LPARAM)&dis);
            RestoreDC(mem, saved);
            if (!drawn) {
                DrawGlyph(mem, it.glyph, ir, fg);
                HGDIOBJ of = SelectObject(mem, s->font);
                SetTextColor(mem, fg);
                RECT tr = r;
                tr.left = Sc(38);
                DrawText(mem, it.text.c_str(), -1, &tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
                SelectObject(mem, of);
            }
            continue;
        }
        BITMAP bi = { 0 };
        if (it.bitmapState && it.bitmap && GetObject(it.bitmap, sizeof(bi), &bi) && bi.bmWidth > 0 && bi.bmHeight > 0) {
            HDC mdc = CreateCompatibleDC(mem);
            HGDIOBJ obm = SelectObject(mdc, it.bitmap);
            if (it.bitmapState == 2) {
                TransparentBlt(mem, ir.left, ir.top, ir.right - ir.left, ir.bottom - ir.top,
                               mdc, 0, 0, (int)bi.bmWidth, (int)bi.bmHeight, it.bitmapKey);
            } else {
                BLENDFUNCTION bf = { AC_SRC_OVER, 0, 255, AC_SRC_ALPHA };
                AlphaBlend(mem, ir.left, ir.top, ir.right - ir.left, ir.bottom - ir.top,
                           mdc, 0, 0, (int)bi.bmWidth, (int)bi.bmHeight, bf);
            }
            SelectObject(mdc, obm);
            DeleteDC(mdc);
        } else if (it.checked) {
            DrawGlyph(mem, GL_CHECK, ir, s->accent);
        } else {
            DrawGlyph(mem, it.glyph, ir, fg);
        }
        HGDIOBJ of = SelectObject(mem, it.isDefault ? s->fontBold : s->font);
        SetTextColor(mem, fg);
        RECT tr = r;
        tr.left = Sc(38);
        tr.right -= Sc(28);
        DrawText(mem, it.text.c_str(), -1, &tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
        SelectObject(mem, of);
        if (it.submenu) {
            RECT cr = { rc.right - Sc(24), r.top + (r.bottom - r.top - Sc(14)) / 2, rc.right - Sc(10), r.top + (r.bottom - r.top - Sc(14)) / 2 + Sc(14) };
            DrawGlyph(mem, GL_CHEVRON, cr, fg);
        }
    }
    BitBlt(hdc, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
    SelectObject(mem, ob);
    DeleteObject(bmp);
    DeleteDC(mem);
    EndPaint(hwnd, &ps);
}

void CloseChain(MenuState *s, UINT result) {
    MenuState *root = StateOf(s->root);
    if (root) {
        root->done = true;
        root->result = result;
    }
}

HWND CreateMenuWindow(MenuState *s, int x, int y);

void DestroyMenuWin(HWND hwnd) {
    MenuState *s = StateOf(hwnd);
    if (s && s->child)
        DestroyMenuWin(s->child);
    DestroyWindow(hwnd);
}

void CloseChild(HWND hwnd, MenuState *s) {
    if (!s->child)
        return;
    HWND child = s->child;
    s->child = NULL;
    RECT cr, pr;
    GetWindowRect(child, &cr);
    DestroyMenuWin(child);
    GetWindowRect(hwnd, &pr);
    RECT overlap = { max(0L, cr.left - pr.left), max(0L, cr.top - pr.top),
                     min(pr.right - pr.left, cr.right - pr.left),
                     min(pr.bottom - pr.top, cr.bottom - pr.top) };
    if (overlap.right > overlap.left && overlap.bottom > overlap.top)
        InvalidateRect(hwnd, &overlap, FALSE);
    else
        InvalidateRect(hwnd, NULL, FALSE);
    UpdateWindow(hwnd);
}

void OpenSubmenu(HWND hwnd, MenuState *s, int idx) {
    if (idx < 0 || idx >= (int)s->items.size())
        return;
    MenuItem it = s->items[idx];
    if (!it.submenu || it.disabled)
        return;
    CloseChild(hwnd, s);
    ForwardMsg(s, s->hmenu, WM_INITMENUPOPUP, (WPARAM)it.submenu, (LPARAM)idx);
    MenuState *child = new MenuState(*s);
    child->items = Enumerate(it.submenu, child);
    child->hover = -1;
    child->parent = hwnd;
    child->child = NULL;
    child->hmenu = it.submenu;
    child->done = false;
    child->result = 0;
    child->submenuTimerItem = -1;
    child->ignoreUp = OpeningIgnoreUp();
    LogMenuIcons(child->items, "cpp-sub");
    Measure(child);
    RECT wr;
    GetWindowRect(hwnd, &wr);
    RECT ir = ItemRect(s, idx);
    int x = wr.right - Sc(4);
    int y = wr.top + ir.top - Sc(4);
    int sw = GetSystemMetrics(SM_CXSCREEN);
    int sh = GetSystemMetrics(SM_CYSCREEN);
    if (x + child->width > sw)
        x = wr.left - child->width + Sc(4);
    if (y + child->height > sh)
        y = max(0, sh - child->height);
    HWND chwnd = CreateMenuWindow(child, x, y);
    if (chwnd) {
        s->child = chwnd;
        ShowWindow(chwnd, SW_SHOWNOACTIVATE);
        InvalidateRect(chwnd, NULL, TRUE);
        UpdateWindow(chwnd); // first frame synchronously, never blank
    } else {
        delete child;
    }
}

void SelectItem(HWND hwnd, MenuState *s, int idx) {
    if (idx < 0 || idx >= (int)s->items.size())
        return;
    MenuItem it = s->items[idx];
    if (it.disabled || it.separator)
        return;
    if (it.submenu) {
        OpenSubmenu(hwnd, s, idx);
        return;
    }
    CloseChain(s, it.id);
}

void MoveHover(MenuState *s, int delta) {
    int n = (int)s->items.size();
    if (!n)
        return;
    int i = s->hover;
    for (int k = 0; k < n; ++k) {
        i = (i + delta) % n;
        if (i < 0) i += n;
        if (!s->items[i].separator && !s->items[i].disabled) {
            s->hover = i;
            return;
        }
    }
}

bool MicpeMenuPointInChain(HWND root, POINT pt) {
    HWND cur = root;
    while (cur) {
        RECT r;
        GetWindowRect(cur, &r);
        if (pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom)
            return true;
        MenuState *s = StateOf(cur);
        if (!s)
            break;
        cur = s->child;
    }
    return false;
}

MenuState *g_hookRoot = NULL;

LRESULT CALLBACK MenuMouseHook(int code, WPARAM wp, LPARAM lp) {
    if (code == HC_ACTION && g_hookRoot &&
        (wp == WM_LBUTTONDOWN || wp == WM_RBUTTONDOWN || wp == WM_MBUTTONDOWN)) {
        const MSLLHOOKSTRUCT *ms = (const MSLLHOOKSTRUCT *)lp;
        if (!MicpeMenuPointInChain(g_hookRoot->root, ms->pt)) {
            CloseChain(g_hookRoot, 0);
            return 1; // swallow the cancelling click, like TrackPopupMenu
        }
    }
    return CallNextHookEx(NULL, code, wp, lp);
}

LRESULT CALLBACK MenuProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    MenuState *s = StateOf(hwnd);
    if (!s)
        return DefWindowProc(hwnd, msg, wp, lp);
    switch (msg) {
    case WM_PAINT:
        Paint(hwnd, s);
        return 0;
    case WM_ERASEBKGND:
        return 1;
    case WM_MOUSEMOVE: {
        POINT pt = { (short)LOWORD(lp), (short)HIWORD(lp) };
        int idx = HitItem(s, pt);
        if (idx != s->hover) {
            s->hover = idx;
            InvalidateRect(hwnd, NULL, FALSE);
            if (idx >= 0 && s->items[idx].submenu) {
                s->submenuTimerItem = idx;
                SetTimer(hwnd, 1, 280, NULL);
            } else if (s->child) {
                s->submenuTimerItem = -2;
                SetTimer(hwnd, 1, 350, NULL);
            }
        }
        return 0;
    }
    case WM_TIMER:
        KillTimer(hwnd, 1);
        if (s->submenuTimerItem >= 0) {
            int idx = s->submenuTimerItem;
            s->submenuTimerItem = -1;
            OpenSubmenu(hwnd, s, idx);
        } else if (s->submenuTimerItem == -2) {
            s->submenuTimerItem = -1;
            CloseChild(hwnd, s);
        }
        return 0;
    case WM_LBUTTONUP:
    case WM_RBUTTONUP: {
        int bit = (msg == WM_LBUTTONUP) ? 1 : 2;
        if (s->ignoreUp & bit) {
            s->ignoreUp &= ~bit;
            return 0;
        }
        POINT pt = { (short)LOWORD(lp), (short)HIWORD(lp) };
        int idx = HitItem(s, pt);
        if (idx >= 0)
            SelectItem(hwnd, s, idx);
        return 0;
    }
    case WM_LBUTTONDOWN:
    case WM_RBUTTONDOWN:
    case WM_MBUTTONDOWN:
        if (hwnd == s->root) {
            POINT pt = { (short)LOWORD(lp), (short)HIWORD(lp) };
            ClientToScreen(hwnd, &pt);
            if (!MicpeMenuPointInChain(s->root, pt))
                CloseChain(s, 0);
        }
        return 0;
    case WM_KEYDOWN:
        switch (wp) {
        case VK_ESCAPE:
            if (hwnd == s->root) {
                CloseChain(s, 0);
            } else {
                HWND parent = s->parent;
                DestroyMenuWin(hwnd);
                if (parent) {
                    MenuState *ps = StateOf(parent);
                    if (ps) ps->child = NULL;
                    InvalidateRect(parent, NULL, FALSE);
                    UpdateWindow(parent);
                    SetFocus(parent);
                }
            }
            break;
        case VK_DOWN:
            MoveHover(s, 1);
            InvalidateRect(hwnd, NULL, FALSE);
            break;
        case VK_UP:
            MoveHover(s, -1);
            InvalidateRect(hwnd, NULL, FALSE);
            break;
        case VK_HOME:
            s->hover = -1;
            MoveHover(s, 1);
            InvalidateRect(hwnd, NULL, FALSE);
            break;
        case VK_END:
            s->hover = (int)s->items.size();
            MoveHover(s, -1);
            InvalidateRect(hwnd, NULL, FALSE);
            break;
        case VK_RETURN:
            SelectItem(hwnd, s, s->hover);
            break;
        case VK_RIGHT:
            if (s->hover >= 0 && s->items[s->hover].submenu) {
                OpenSubmenu(hwnd, s, s->hover);
                if (s->child) {
                    SetFocus(s->child);
                    MenuState *cs = StateOf(s->child);
                    if (cs) {
                        MoveHover(cs, 1);
                        InvalidateRect(s->child, NULL, FALSE);
                    }
                }
            }
            break;
        case VK_LEFT:
            if (hwnd != s->root) {
                HWND parent = s->parent;
                DestroyMenuWin(hwnd);
                if (parent) {
                    MenuState *ps = StateOf(parent);
                    if (ps) ps->child = NULL;
                    InvalidateRect(parent, NULL, FALSE);
                    UpdateWindow(parent);
                    SetFocus(parent);
                }
            }
            break;
        }
        return 0;
    case WM_CHAR: {
        TCHAR ch = (TCHAR)towlower((TCHAR)wp);
        int matches = 0, found = -1, next = -1;
        for (int i = 0; i < (int)s->items.size(); ++i) {
            if (!s->items[i].disabled && !s->items[i].separator && ch && s->items[i].access == ch) {
                ++matches;
                if (found < 0)
                    found = i;
                if (next < 0 && i > s->hover)
                    next = i;
            }
        }
        if (matches == 1) {
            s->hover = found;
            InvalidateRect(hwnd, NULL, FALSE);
            SelectItem(hwnd, s, found);
        } else if (matches > 1) {
            // duplicate mnemonics cycle the highlight, like TrackPopupMenu
            s->hover = next >= 0 ? next : found;
            InvalidateRect(hwnd, NULL, FALSE);
        } else {
            ForwardMsg(s, s->hmenu, WM_MENUCHAR, wp, lp);
        }
        return 0;
    }
    case WM_ACTIVATEAPP:
        if (!wp)
            CloseChain(s, 0);
        return 0;
    case WM_CANCELMODE:
        CloseChain(s, 0);
        return 0;
    case WM_CLOSE:
        // Alt+F4: close the menu chain through the modal loop exit,
        // never DestroyWindow behind its back.
        CloseChain(s, 0);
        return 0;
    case WM_SYSCOMMAND:
        if ((wp & 0xFFF0) == SC_CLOSE) {
            CloseChain(s, 0);
            return 0;
        }
        return DefWindowProc(hwnd, msg, wp, lp);
    case WM_DESTROY: {
        FreeItemBitmaps(s);
        SetWindowLongPtr(hwnd, GWLP_USERDATA, 0);
        // root state is owned by the modal loop frame; child states are heap
        if (hwnd != s->root)
            delete s;
        return 0;
    }
    default:
        return DefWindowProc(hwnd, msg, wp, lp);
    }
}

HWND CreateMenuWindow(MenuState *s, int x, int y) {
    HWND hwnd = CreateWindowEx(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, MICPE_MENU_CLASS, TEXT(""),
                               WS_POPUP, x, y, s->width, s->height, s->owner, NULL,
                               GetModuleHandle(NULL), NULL);
    if (!hwnd)
        return NULL;
    SetWindowLongPtr(hwnd, GWLP_USERDATA, (LONG_PTR)s);
    int radius = THEME_RADIUS();
    if (radius < 4) radius = 4;
    HRGN rgn = CreateRoundRectRgn(0, 0, s->width + 1, s->height + 1, Sc(radius * 2), Sc(radius * 2));
    SetWindowRgn(hwnd, rgn, TRUE);
    return hwnd;
}

void RegisterMenuClass() {
    static bool done = false;
    if (done)
        return;
    done = true;
    WNDCLASS wc = { 0 };
    wc.style = 0; // no CS_DROPSHADOW: shadow residue without DWM
    wc.lpfnWndProc = MenuProc;
    wc.hInstance = GetModuleHandle(NULL);
    wc.hCursor = LoadCursor(NULL, IDC_ARROW);
    wc.lpszClassName = MICPE_MENU_CLASS;
    RegisterClass(&wc);
}

} // namespace

UINT MicpeTrackWin11Menu(HMENU hmenu, int x, int y, HWND owner,
                         MicpeMenuIfsResolver resolver, void *ctx, UINT idFirst) {
    RegisterMenuClass();
    MenuState root;
    root.hmenu = hmenu;
    root.owner = owner;
    root.resolver = resolver;
    root.ctx = ctx;
    root.idFirst = idFirst;
    root.dark = THEME_DARK() != FALSE;
    root.accent = THEME_ACCENT();
    if (root.dark) {
        root.bg = RGB(32, 32, 32);
        root.border = RGB(56, 56, 56);
        root.hoverBg = RGB(45, 45, 45);
        root.text = RGB(255, 255, 255);
        root.textDim = RGB(160, 160, 160);
    } else {
        root.bg = RGB(249, 249, 249);
        root.border = RGB(229, 229, 229);
        root.hoverBg = RGB(240, 240, 240);
        root.text = RGB(27, 27, 27);
        root.textDim = RGB(120, 120, 120);
    }
    NONCLIENTMETRICS ncm = { 0 };
    ncm.cbSize = sizeof(ncm);
    SystemParametersInfo(SPI_GETNONCLIENTMETRICS, sizeof(ncm), &ncm, 0);
    ncm.lfMenuFont.lfQuality = CLEARTYPE_QUALITY; // smooth text even with font smoothing off (PE)
    root.font = CreateFontIndirect(&ncm.lfMenuFont);
    LOGFONT lf = ncm.lfMenuFont;
    lf.lfWeight = FW_SEMIBOLD;
    root.fontBold = CreateFontIndirect(&lf);
    root.items = Enumerate(hmenu, &root);
    {
        TCHAR path[MAX_PATH];
        if (GetTempPath(MAX_PATH, path)) {
            String logPath = String(path) + TEXT("micpe-open.log");
            FILE *f = NULL;
            if (_tfopen_s(&f, logPath.c_str(), TEXT("a")) == 0 && f) {
                fprintf(f, "win11menu shown items=%d\n", (int)root.items.size());
                for (auto &it : root.items)
                    fprintf(f, "win11menu item id=%u access=%c submenu=%d disabled=%d icon=%s glyph=%d\n", it.id, it.access ? (char)it.access : '-', it.submenu ? 1 : 0, it.disabled ? 1 : 0, IconSourceName(it), it.glyph);
                fclose(f);
            }
        }
    }
    if (root.items.empty()) {
        DeleteObject(root.font);
        DeleteObject(root.fontBold);
        return TrackPopupMenu(hmenu, TPM_LEFTALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, owner, NULL);
    }
    Measure(&root);
    {
        TCHAR path[MAX_PATH];
        if (GetTempPath(MAX_PATH, path)) {
            String logPath = String(path) + TEXT("micpe-open.log");
            FILE *f = NULL;
            if (_tfopen_s(&f, logPath.c_str(), TEXT("a")) == 0 && f) {
                fprintf(f, "win11menu measured w=%d h=%d\n", root.width, root.height);
                fclose(f);
            }
        }
    }
    int sw = GetSystemMetrics(SM_CXSCREEN);
    int sh = GetSystemMetrics(SM_CYSCREEN);
    if (x + root.width > sw)
        x = max(0, sw - root.width);
    if (y + root.height > sh)
        y = max(0, y - root.height);
    HWND hwnd = CreateMenuWindow(&root, x, y);
    if (!hwnd) {
        DeleteObject(root.font);
        DeleteObject(root.fontBold);
        return TrackPopupMenu(hmenu, TPM_LEFTALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, owner, NULL);
    }
    root.root = hwnd;
    root.ignoreUp = OpeningIgnoreUp();
    LogMenuIcons(root.items, "cpp");
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    SetFocus(hwnd);
    g_hookRoot = &root;
    HHOOK hook = SetWindowsHookEx(WH_MOUSE_LL, MenuMouseHook, GetModuleHandle(NULL), 0);
    InvalidateRect(hwnd, NULL, TRUE);
    UpdateWindow(hwnd);
    MSG msg;
    while (!root.done && GetMessage(&msg, NULL, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessage(&msg);
    }
    UINT result = root.result;
    if (hook)
        UnhookWindowsHookEx(hook);
    g_hookRoot = NULL;
    DestroyMenuWin(hwnd);
    DeleteObject(root.font);
    DeleteObject(root.fontBold);
    return result;
}
