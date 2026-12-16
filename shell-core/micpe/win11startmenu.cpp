// SPDX-License-Identifier: GPL-3.0-or-later
// MICPE-Shell Win11 start menu window; see win11startmenu.h.
//
// Behaviour basis (Win11 start menu, adapted to the PE/SYSTEM session):
// a 640px layered popup above the taskbar with a search box on top, a
// pinned grid plus a recent ("推荐") section on the home page, a
// pinyin-grouped all-apps page, and a footer with the session identity,
// a settings entry and a power button whose secondary menu carries only
// the actions that exist in PE (shutdown / restart via wpeutil).
//
// Layout constants below are 96-dpi logical pixels; every coordinate is
// scaled through DPI_SX/DPI_SY at use time. CI screenshot checks key off
// these formulas:
//   window        W=640, H=clamp(workAreaH*3/4, 560, 720), gap 12 above
//                 the taskbar top edge; x centred on the work area when
//                 JS_TASKBAR.alignment=center, else workArea.left+12
//   search box    (24, 24, 592, 32)
//   home header   y=72 h=28; "全部应用 >" button w=112 at right edge
//   pinned grid   top y=104, 6 columns, cell 98x88, icon 32 centred at
//                 cell top+8, name two lines under the icon
//   recent        header h=28, 2 columns x up to 3 rows, row h=48
//   footer        h=64 at the window bottom; avatar d=32 at x=24,
//                 settings button 40x40 at x=W-24-40-48, power 40x40
//                 at x=W-24-40, both vertically centred in the footer
//   all-apps      back row y=72 h=32, list top y=112, group header
//                 h=28, app row h=36, icon 24
//   search list   top y=72, row h=40, icon 24
//   scrollbar     w=6 at x=W-12

#include <precomp.h>
#include "win11startmenu.h"
#include "win11menu.h"
#include "micpe_components.h"
#include "../resource.h"
#include <shlobj.h>
#include <vector>
#include <string>
#include <algorithm>
#include <time.h>

#define MICPE_STARTMENU_CLASS TEXT("MicpeStartMenu")

// 96-dpi layout constants (see header comment).
#define SM_WIN_W        640
#define SM_WIN_H_MIN    560
#define SM_WIN_H_MAX    720
#define SM_GAP          12
#define SM_PAD          24
#define SM_SEARCH_Y     24
#define SM_SEARCH_H     32
#define SM_HEADER_Y     72
#define SM_HEADER_H     28
#define SM_GRID_Y       104
#define SM_GRID_COLS    6
#define SM_CELL_W       98
#define SM_CELL_H       88
#define SM_PIN_ICON     32
#define SM_RECENT_ROW_H 48
#define SM_FOOTER_H     64
#define SM_ALL_LIST_Y   112
#define SM_GROUP_H      28
#define SM_ALL_ROW_H    36
#define SM_ALL_ICON     24
#define SM_SEARCH_ROW_H 40
#define SM_SCROLL_W     6

#define SM_ID_SHELL_FIRST 1
#define SM_ID_SHELL_LAST  0x6FFF
#define SM_ID_OPEN        0x7001
#define SM_ID_OPENLOC     0x7002
#define SM_ID_PIN         0x7003
#define SM_ID_POWER_SHUTDOWN 0x7011
#define SM_ID_POWER_REBOOT   0x7012

namespace {

// ---------------------------------------------------------------------------
// diagnostics: same %TEMP%\micpe-open.log the open chain writes
// ---------------------------------------------------------------------------

void SmLog(LPCTSTR fmt, ...)
{
    TCHAR buf[1024];
    va_list args;
    va_start(args, fmt);
    _vsntprintf(buf, COUNTOF(buf), fmt, args);
    va_end(args);
    buf[COUNTOF(buf) - 1] = TEXT('\0');

    TCHAR dir[MAX_PATH] = {0};
    if (GetTempPath(MAX_PATH, dir) == 0)
        return;
    String path(dir);
    path += TEXT("micpe-open.log");
    HANDLE h = CreateFile(path.c_str(), FILE_APPEND_DATA,
                          FILE_SHARE_READ | FILE_SHARE_WRITE, NULL,
                          OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (h == INVALID_HANDLE_VALUE)
        return;
    SYSTEMTIME st;
    GetLocalTime(&st);
    TCHAR line[1200];
    _sntprintf(line, COUNTOF(line), TEXT("%02d:%02d:%02d.%03d [pid=%lu] startmenu: %s\r\n"),
               st.wHour, st.wMinute, st.wSecond, st.wMilliseconds,
               (unsigned long)GetCurrentProcessId(), buf);
    char utf8[2400];
    int len = WideCharToMultiByte(CP_UTF8, 0, line, -1, utf8, (int)sizeof(utf8), NULL, NULL);
    if (len > 1) {
        DWORD written = 0;
        WriteFile(h, utf8, (DWORD)(len - 1), &written, NULL);
    }
    CloseHandle(h);
}

// ---------------------------------------------------------------------------
// theme: every colour derives from JS_THEME + the synced JS_TASKBAR
// colours by blending, so no surface value is hardcoded per mode.
// ---------------------------------------------------------------------------

struct SmTheme {
    bool dark;
    COLORREF bg;        // window background
    COLORREF footerBg;  // footer band
    COLORREF border;
    COLORREF hover;
    COLORREF pressed;
    COLORREF text;
    COLORREF textDim;
    COLORREF accent;
    COLORREF onAccent;
    COLORREF searchBg;
    int radius;         // logical px
    bool transparency;
};

COLORREF Blend(COLORREF a, COLORREF b, int pctB)
{
    int r = GetRValue(a) + (GetRValue(b) - GetRValue(a)) * pctB / 100;
    int g = GetGValue(a) + (GetGValue(b) - GetGValue(a)) * pctB / 100;
    int bl = GetBValue(a) + (GetBValue(b) - GetBValue(a)) * pctB / 100;
    return RGB(r, g, bl);
}

SmTheme LoadTheme()
{
    SmTheme t;
    t.dark = THEME_DARK() != FALSE;
    t.accent = THEME_ACCENT();
    t.radius = THEME_RADIUS();
    if (t.radius < 0) t.radius = 0;
    if (t.radius > 16) t.radius = 16;
    t.transparency = THEME_TRANSPARENCY() != FALSE;
    COLORREF barBg = TASKBAR_BKCOLOR();
    COLORREF barText = TASKBAR_TEXTCOLOR();
    // The menu surface sits one step away from the taskbar colour so the
    // two read as separate layers in both modes.
    t.bg = Blend(barBg, barText, t.dark ? 4 : 0);
    t.text = barText;
    t.footerBg = Blend(t.bg, barText, 6);
    t.border = Blend(t.bg, barText, 14);
    t.hover = Blend(t.bg, t.accent, 14);
    t.pressed = Blend(t.bg, t.accent, 24);
    t.textDim = Blend(barText, t.bg, 45);
    t.searchBg = Blend(t.bg, barText, t.dark ? 10 : 4);
    // Foreground for accent-filled surfaces: whichever of the theme
    // text/background pair contrasts the accent luminance.
    int lum = (GetRValue(t.accent) * 299 + GetGValue(t.accent) * 587 +
               GetBValue(t.accent) * 114) / 1000;
    t.onAccent = lum > 150 ? barText : RGB(255, 255, 255);
    return t;
}

// ---------------------------------------------------------------------------
// entries
// ---------------------------------------------------------------------------

struct SmEntry {
    String name;         // display name
    String linkPath;     // .lnk path (empty for PIDL / settings entries)
    LPITEMIDLIST pidl;   // owned absolute PIDL (此电脑), else NULL
    String settingsPage; // non-empty: MICPE-Settings page id
    HICON icon32;
    HICON icon24;
    TCHAR group;         // pinyin initial 'A'-'Z' or '#'

    SmEntry() : pidl(NULL), icon32(NULL), icon24(NULL), group(TEXT('#')) {}
};

void FreeEntryIcons(std::vector<SmEntry> &entries)
{
    for (size_t i = 0; i < entries.size(); ++i) {
        if (entries[i].icon32) { DestroyIcon(entries[i].icon32); entries[i].icon32 = NULL; }
        if (entries[i].icon24) { DestroyIcon(entries[i].icon24); entries[i].icon24 = NULL; }
        if (entries[i].pidl) { ILFree(entries[i].pidl); entries[i].pidl = NULL; }
    }
}

// Pinyin initial of the first character. GB2312 level-1 hanzi are
// ordered by pinyin inside the encoding, so the CP936 code of the
// character maps to its initial through the boundary table below.
// Level-2 hanzi (radical order), digits and symbols land in '#'.
TCHAR PinyinInitial(LPCTSTR name)
{
    if (!name || !*name)
        return TEXT('#');
    TCHAR c = name[0];
    if ((c >= TEXT('A') && c <= TEXT('Z')) || (c >= TEXT('a') && c <= TEXT('z')))
        return (TCHAR)toupper(c);
    char mb[4] = {0};
    WCHAR wc = (WCHAR)c;
    int n = WideCharToMultiByte(936, 0, &wc, 1, mb, (int)sizeof(mb), NULL, NULL);
    if (n != 2)
        return TEXT('#');
    unsigned code = ((unsigned)(BYTE)mb[0] << 8) | (BYTE)mb[1];
    static const struct { unsigned bound; TCHAR letter; } kBounds[] = {
        {0xB0A1, TEXT('A')}, {0xB0C5, TEXT('B')}, {0xB2C1, TEXT('C')},
        {0xB4EE, TEXT('D')}, {0xB6EA, TEXT('E')}, {0xB7A2, TEXT('F')},
        {0xB8C1, TEXT('G')}, {0xB9FE, TEXT('H')}, {0xBBF7, TEXT('J')},
        {0xBFA6, TEXT('K')}, {0xC0AC, TEXT('L')}, {0xC2E8, TEXT('M')},
        {0xC4C3, TEXT('N')}, {0xC5B6, TEXT('O')}, {0xC5BE, TEXT('P')},
        {0xC6DA, TEXT('Q')}, {0xC8BB, TEXT('R')}, {0xC8F6, TEXT('S')},
        {0xCBFA, TEXT('T')}, {0xCDDA, TEXT('W')}, {0xCEF4, TEXT('X')},
        {0xD1B9, TEXT('Y')}, {0xD4D1, TEXT('Z')},
    };
    if (code < 0xB0A1 || code >= 0xD7FA)
        return TEXT('#');
    TCHAR letter = TEXT('#');
    for (size_t i = 0; i < COUNTOF(kBounds); ++i) {
        if (code >= kBounds[i].bound)
            letter = kBounds[i].letter;
    }
    return letter;
}

// Same dead-link criterion the first-run seed prune applies: a shortcut
// whose filesystem target is absent from this image is dead; PIDL
// targets carry no filesystem path and are kept. The menu only hides
// dead entries; deleting files stays with the seed prune.
bool LinkTargetAlive(LPCTSTR linkPath)
{
    IShellLink *link = NULL;
    HRESULT hr = CoCreateInstance(CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER,
                                  IID_IShellLink, (void **)&link);
    if (FAILED(hr) || !link)
        return true; // cannot judge: keep the entry
    bool alive = true;
    IPersistFile *persist = NULL;
    hr = link->QueryInterface(IID_IPersistFile, (void **)&persist);
    if (SUCCEEDED(hr) && persist) {
        if (SUCCEEDED(persist->Load(linkPath, STGM_READ))) {
            TCHAR target[MAX_PATH] = TEXT("");
            WIN32_FIND_DATA fd;
            hr = link->GetPath(target, MAX_PATH, &fd, SLGP_RAWPATH);
            if (SUCCEEDED(hr) && target[0]) {
                TCHAR expanded[MAX_PATH];
                DWORD len = ExpandEnvironmentStrings(target, expanded, MAX_PATH);
                LPCTSTR check = (len > 0 && len <= MAX_PATH) ? expanded : target;
                bool fsPath = (check[1] == TEXT(':')) ||
                              (check[0] == TEXT('\\') && check[1] == TEXT('\\'));
                if (fsPath) {
                    DWORD attrs = GetFileAttributes(check);
                    alive = attrs != INVALID_FILE_ATTRIBUTES &&
                            !(attrs & FILE_ATTRIBUTE_DIRECTORY);
                }
            }
        }
        persist->Release();
    }
    link->Release();
    return alive;
}

// An icon counts as usable only when it carries visible pixels; the PE
// system icon chain can hand back fully transparent or blank-white
// icons, which must not reach the screen.
bool IconHasVisiblePixels(HICON icon)
{
    if (!icon)
        return false;
    ICONINFO ii = {0};
    if (!GetIconInfo(icon, &ii))
        return false;
    bool visible = false;
    BITMAP bm = {0};
    if (ii.hbmColor && GetObject(ii.hbmColor, sizeof(bm), &bm) && bm.bmWidth > 0 && bm.bmHeight > 0) {
        BITMAPINFO bi = {0};
        bi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        bi.bmiHeader.biWidth = bm.bmWidth;
        bi.bmiHeader.biHeight = -bm.bmHeight;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        HDC dc = GetDC(NULL);
        if (dc) {
            std::vector<DWORD> pixels((size_t)bm.bmWidth * bm.bmHeight);
            if (GetDIBits(dc, ii.hbmColor, 0, bm.bmHeight, &pixels[0], &bi, DIB_RGB_COLORS)) {
                bool anyAlpha = false;
                bool anyNonWhite = false;
                for (size_t i = 0; i < pixels.size(); ++i) {
                    DWORD px = pixels[i];
                    if ((px >> 24) >= 16)
                        anyAlpha = true;
                    if ((px & 0x00FFFFFF) != 0x00FFFFFF)
                        anyNonWhite = true;
                    if (anyAlpha && anyNonWhite)
                        break;
                }
                // 32bpp icons: need alpha pixels. Icons without an
                // alpha channel report alpha 0 everywhere; then the
                // colour content decides (blank white is rejected).
                visible = anyAlpha || anyNonWhite;
                if (!anyAlpha && anyNonWhite) {
                    // No alpha channel: require mask coverage too.
                    visible = false;
                    BITMAP mbm = {0};
                    if (ii.hbmMask && GetObject(ii.hbmMask, sizeof(mbm), &mbm) && mbm.bmWidth > 0) {
                        int rowBytes = ((mbm.bmWidth + 15) / 16) * 2;
                        std::vector<BYTE> mask((size_t)rowBytes * mbm.bmHeight);
                        if (GetBitmapBits(ii.hbmMask, (LONG)mask.size(), &mask[0]) > 0) {
                            for (size_t i = 0; i < mask.size(); ++i) {
                                if (mask[i] != 0xFF) { visible = true; break; }
                            }
                        }
                    }
                }
            }
            ReleaseDC(NULL, dc);
        }
    }
    if (ii.hbmColor) DeleteObject(ii.hbmColor);
    if (ii.hbmMask) DeleteObject(ii.hbmMask);
    return visible;
}

HICON BuiltinAppIcon(int size)
{
    HICON icon = (HICON)LoadImage(GetModuleHandle(NULL),
                                  MAKEINTRESOURCE(IDI_MICPE_APP), IMAGE_ICON,
                                  size, size, LR_DEFAULTCOLOR);
    if (icon)
        return icon;
    return (HICON)LoadImage(NULL, IDI_APPLICATION, IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
}

// v0.7.1: file/app icons come from the system chain first; a blank
// icon or the generic placeholder (pixel-identical to the system's
// generic document/app icon) counts as "system could not provide
// one" and the built-in icon for the entry type is used instead.
bool IconForceFallback()
{
    static int force = -1;
    if (force < 0) {
        TCHAR buf[8] = {0};
        DWORD n = GetEnvironmentVariable(TEXT("MICPE_ICON_FORCE_FALLBACK"), buf, COUNTOF(buf));
        force = (n > 0 && _tcscmp(buf, TEXT("0")) != 0) ? 1 : 0;
    }
    return force != 0;
}

// 16x16 pixel signature (magenta background); returns false when the
// icon draws nothing. Comparing at 16px with a per-channel tolerance
// recognises the same artwork across icon sizes (exact hashes do not
// survive rescaling between 16/24/32px sources).
bool IconPixelSignature16(HICON icon, DWORD sig[256])
{
    if (!icon)
        return false;
    for (int i = 0; i < 256; ++i)
        sig[i] = 0xFFFF00FF;
    const int px = 16;
    HDC dc = CreateCompatibleDC(NULL);
    if (!dc)
        return true; // cannot test: treat as a real icon
    BITMAPINFO bi = {0};
    bi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bi.bmiHeader.biWidth = px;
    bi.bmiHeader.biHeight = -px;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    void *bits = NULL;
    HBITMAP bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!bmp || !bits) {
        if (bmp) DeleteObject(bmp);
        DeleteDC(dc);
        return true;
    }
    HGDIOBJ ob = SelectObject(dc, bmp);
    DWORD *pixels = (DWORD *)bits;
    for (int i = 0; i < px * px; ++i)
        pixels[i] = 0xFFFF00FF;
    DrawIconEx(dc, 0, 0, icon, px, px, 0, NULL, DI_NORMAL);
    int changed = 0;
    for (int i = 0; i < px * px; ++i) {
        sig[i] = pixels[i];
        if (pixels[i] != 0xFFFF00FF)
            ++changed;
    }
    SelectObject(dc, ob);
    DeleteObject(bmp);
    DeleteDC(dc);
    return changed >= 3;
}

bool IconSigMatch(const DWORD a[256], const DWORD b[256])
{
    // over the pixels where either icon draws, >=85% must agree
    int unionPx = 0, agree = 0;
    for (int i = 0; i < 256; ++i) {
        if (a[i] == 0xFFFF00FF && b[i] == 0xFFFF00FF)
            continue;
        ++unionPx;
        int dr = (int)((a[i] >> 16) & 0xFF) - (int)((b[i] >> 16) & 0xFF);
        int dg = (int)((a[i] >> 8) & 0xFF) - (int)((b[i] >> 8) & 0xFF);
        int db = (int)(a[i] & 0xFF) - (int)(b[i] & 0xFF);
        if (dr < 0) dr = -dr;
        if (dg < 0) dg = -dg;
        if (db < 0) db = -db;
        if (dr <= 24 && dg <= 24 && db <= 24)
            ++agree;
    }
    return unionPx > 20 && agree * 100 >= unionPx * 85;
}

bool IconIsGenericPlaceholder(HICON icon)
{
    static DWORD genericDoc[256], genericApp[256];
    static bool docReady = false, appReady = false, genericReady = false;
    if (!genericReady) {
        genericReady = true;
        SHFILEINFO sfi;
        memset(&sfi, 0, sizeof(sfi));
        if (SHGetFileInfo(TEXT("micpe-probe.zzz9"), FILE_ATTRIBUTE_NORMAL, &sfi,
                          sizeof(sfi), SHGFI_ICON | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES) && sfi.hIcon) {
            docReady = IconPixelSignature16(sfi.hIcon, genericDoc);
            DestroyIcon(sfi.hIcon);
        }
        memset(&sfi, 0, sizeof(sfi));
        if (SHGetFileInfo(TEXT("micpe-probe.exe"), FILE_ATTRIBUTE_NORMAL, &sfi,
                          sizeof(sfi), SHGFI_ICON | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES) && sfi.hIcon) {
            appReady = IconPixelSignature16(sfi.hIcon, genericApp);
            DestroyIcon(sfi.hIcon);
        }
    }
    DWORD sig[256];
    if (!IconPixelSignature16(icon, sig))
        return true;
    return (docReady && IconSigMatch(sig, genericDoc)) || (appReady && IconSigMatch(sig, genericApp));
}

String ResolveLinkTargetPath(LPCTSTR linkPath)
{
    String out;
    IShellLink *link = NULL;
    if (FAILED(CoCreateInstance(CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER,
                                IID_IShellLink, (void **)&link)) || !link)
        return out;
    IPersistFile *persist = NULL;
    if (SUCCEEDED(link->QueryInterface(IID_IPersistFile, (void **)&persist)) && persist) {
        if (SUCCEEDED(persist->Load(linkPath, STGM_READ))) {
            TCHAR target[MAX_PATH] = TEXT("");
            WIN32_FIND_DATA fd;
            if (SUCCEEDED(link->GetPath(target, MAX_PATH, &fd, SLGP_RAWPATH)) && target[0]) {
                TCHAR expanded[MAX_PATH];
                DWORD len = ExpandEnvironmentStrings(target, expanded, MAX_PATH);
                out = (len > 0 && len <= MAX_PATH) ? expanded : target;
            }
        }
        persist->Release();
    }
    link->Release();
    return out;
}

HICON BuiltinIconForEntry(const SmEntry &entry, int size)
{
    int resId = IDI_MICPE_APP;
    if (entry.pidl) {
        resId = IDI_MICPE_COMPUTER;
    } else if (!entry.linkPath.empty()) {
        String target = ResolveLinkTargetPath(entry.linkPath.c_str());
        if (!target.empty()) {
            DWORD attrs = GetFileAttributes(target.c_str());
            if (attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY)) {
                resId = IDI_MICPE_FOLDER;
            } else {
                String low = target;
                for (size_t i = 0; i < low.size(); ++i)
                    low[i] = (TCHAR)_totlower(low[i]);
                size_t dot = low.rfind(TEXT('.'));
                String ext = dot == String::npos ? String() : low.substr(dot + 1);
                if (ext == TEXT("jpg") || ext == TEXT("jpeg") || ext == TEXT("png") || ext == TEXT("bmp") ||
                    ext == TEXT("gif") || ext == TEXT("webp") || ext == TEXT("tif") || ext == TEXT("tiff"))
                    resId = IDI_MICPE_IMAGE;
                else if (ext == TEXT("txt") || ext == TEXT("md") || ext == TEXT("log") || ext == TEXT("ini") || ext == TEXT("rtf"))
                    resId = IDI_MICPE_TEXT;
                else if (ext == TEXT("zip") || ext == TEXT("7z") || ext == TEXT("rar") || ext == TEXT("tar") ||
                         ext == TEXT("gz") || ext == TEXT("iso"))
                    resId = IDI_MICPE_ARCHIVE;
                else if (ext == TEXT("mp3") || ext == TEXT("wav") || ext == TEXT("flac") || ext == TEXT("ogg") || ext == TEXT("m4a"))
                    resId = IDI_MICPE_MUSIC;
                else if (ext == TEXT("mp4") || ext == TEXT("mkv") || ext == TEXT("avi") || ext == TEXT("mov") || ext == TEXT("webm"))
                    resId = IDI_MICPE_VIDEO;
                else if (ext == TEXT("lnk"))
                    resId = IDI_MICPE_SHORTCUT;
                else if (ext == TEXT("exe") || ext == TEXT("dll") || ext == TEXT("msi") || ext == TEXT("com") || ext == TEXT("scr"))
                    resId = IDI_MICPE_APP;
                else
                    resId = IDI_MICPE_FILE;
            }
        }
    }
    HICON icon = (HICON)LoadImage(GetModuleHandle(NULL), MAKEINTRESOURCE(resId),
                                  IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
    return icon ? icon : BuiltinAppIcon(size);
}

HICON LoadEntryIcon(const SmEntry &entry, int size, bool large)
{
    SHFILEINFO sfi = {0};
    UINT flags = SHGFI_ICON | (large ? SHGFI_LARGEICON : SHGFI_SMALLICON);
    DWORD_PTR ok = 0;
    if (!IconForceFallback()) {
        if (entry.pidl) {
            ok = SHGetFileInfo((LPCTSTR)entry.pidl, 0, &sfi, sizeof(sfi),
                               flags | SHGFI_PIDL);
        } else if (!entry.linkPath.empty()) {
            ok = SHGetFileInfo(entry.linkPath.c_str(), 0, &sfi, sizeof(sfi), flags);
        }
    }
    // v0.7.1: system icon first; blank or generic placeholder falls
    // back to the built-in icon for the entry type.
    if (ok && sfi.hIcon && IconHasVisiblePixels(sfi.hIcon) && !IconIsGenericPlaceholder(sfi.hIcon))
        return sfi.hIcon;
    if (sfi.hIcon)
        DestroyIcon(sfi.hIcon);
    return BuiltinIconForEntry(entry, size);
}


// ---------------------------------------------------------------------------
// enumeration: core seed folders (start-menu root + Programs, user and
// common), deduplicated by display name, user layer first
// ---------------------------------------------------------------------------

bool NameInList(const std::vector<SmEntry> &entries, LPCTSTR name)
{
    for (size_t i = 0; i < entries.size(); ++i) {
        if (_tcsicmp(entries[i].name.c_str(), name) == 0)
            return true;
    }
    return false;
}

void ScanFolder(const String &dir, bool recursive, std::vector<SmEntry> &entries)
{
    String pattern = dir + TEXT("\\*");
    WIN32_FIND_DATA fd;
    HANDLE h = FindFirstFile(pattern.c_str(), &fd);
    if (h == INVALID_HANDLE_VALUE)
        return;
    do {
        if (_tcscmp(fd.cFileName, TEXT(".")) == 0 || _tcscmp(fd.cFileName, TEXT("..")) == 0)
            continue;
        String path = dir + TEXT("\\") + fd.cFileName;
        if (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) {
            if (recursive)
                ScanFolder(path, true, entries);
            continue;
        }
        size_t len = _tcslen(fd.cFileName);
        if (len < 4 || _tcsicmp(fd.cFileName + len - 4, TEXT(".lnk")) != 0)
            continue;
        String name(fd.cFileName, (int)(len - 4));
        if (name.empty() || NameInList(entries, name.c_str()))
            continue;
        if (!LinkTargetAlive(path.c_str()))
            continue;
        SmEntry e;
        e.name = name;
        e.linkPath = path;
        e.group = PinyinInitial(name.c_str());
        entries.push_back(e);
    } while (FindNextFile(h, &fd));
    FindClose(h);
}

String SpecialFolder(int csidl)
{
    TCHAR path[MAX_PATH] = TEXT("");
    if (SHGetFolderPath(NULL, csidl, NULL, SHGFP_TYPE_CURRENT, path) == S_OK)
        return String(path);
    return String();
}

// Settings pages reachable from search; ids match the MICPE-Settings
// --page convention (MicpeLaunchSettings). No ms-settings URIs.
void AddSettingsEntries(std::vector<SmEntry> &entries)
{
    static const struct { LPCTSTR name; LPCTSTR page; } kPages[] = {
        {TEXT("设置"), TEXT("")},
        {TEXT("显示"), TEXT("display")},
        {TEXT("声音"), TEXT("sound")},
        {TEXT("网络"), TEXT("network")},
        {TEXT("蓝牙"), TEXT("bluetooth")},
        {TEXT("个性化"), TEXT("personalization")},
        {TEXT("任务栏"), TEXT("taskbar")},
        {TEXT("桌面"), TEXT("desktop")},
        {TEXT("关于"), TEXT("about")},
    };
    for (size_t i = 0; i < COUNTOF(kPages); ++i) {
        SmEntry e;
        e.name = kPages[i].name;
        e.settingsPage = kPages[i].page;
        e.group = PinyinInitial(e.name.c_str());
        entries.push_back(e);
    }
}

std::vector<SmEntry> EnumerateEntries()
{
    std::vector<SmEntry> entries;
    String startMenu = SpecialFolder(CSIDL_STARTMENU);
    String programs = SpecialFolder(CSIDL_PROGRAMS);
    String commonStart = SpecialFolder(CSIDL_COMMON_STARTMENU);
    String commonPrograms = SpecialFolder(CSIDL_COMMON_PROGRAMS);
    if (!startMenu.empty())
        ScanFolder(startMenu, false, entries);
    if (!programs.empty())
        ScanFolder(programs, true, entries);
    if (!commonStart.empty())
        ScanFolder(commonStart, false, entries);
    if (!commonPrograms.empty())
        ScanFolder(commonPrograms, true, entries);

    // 此电脑 as a PIDL entry when no seeded link carried it.
    if (!NameInList(entries, TEXT("此电脑"))) {
        LPITEMIDLIST pidl = NULL;
        if (SUCCEEDED(SHGetSpecialFolderLocation(NULL, CSIDL_DRIVES, &pidl)) && pidl) {
            SmEntry e;
            e.name = TEXT("此电脑");
            e.pidl = pidl;
            e.group = PinyinInitial(e.name.c_str());
            entries.push_back(e);
        }
    }

    for (size_t i = 0; i < entries.size(); ++i) {
        entries[i].icon32 = LoadEntryIcon(entries[i], DPI_SX(SM_PIN_ICON), true);
        entries[i].icon24 = LoadEntryIcon(entries[i], DPI_SX(SM_ALL_ICON), false);
    }
    return entries;
}

// ---------------------------------------------------------------------------
// pinned persistence: JS_STARTMENU.pinned (array of names). jcfg has no
// save API, so the write path re-reads the themes file, sets the key on
// the parsed object and serialises it back as UTF-8; the in-memory
// g_JCfg is updated to match.
// ---------------------------------------------------------------------------

const LPCTSTR kDefaultPinned[] = {
    TEXT("记事本"), TEXT("命令提示符"), TEXT("任务管理器"),
    TEXT("文件资源管理器"), TEXT("此电脑"), TEXT("注册表编辑器"),
    TEXT("画图"), TEXT("Windows PowerShell"), TEXT("设置"),
};

std::vector<String> ReadPinnedNames()
{
    std::vector<String> names;
    Value v = JCFG2("JS_STARTMENU", "pinned");
    if (v.GetType() == ArrayVal) {
        Array arr = v.ToArray();
        for (size_t i = 0; i < arr.size(); ++i) {
            if (arr[i].GetType() == StringVal && !arr[i].ToString().empty())
                names.push_back(String(arr[i].ToString().c_str()));
        }
    }
    if (names.empty()) {
        for (size_t i = 0; i < COUNTOF(kDefaultPinned); ++i)
            names.push_back(String(kDefaultPinned[i]));
    }
    return names;
}

bool SavePinnedNames(const std::vector<String> &names)
{
    Array arr;
    for (size_t i = 0; i < names.size(); ++i)
        arr.push_back(Value(names[i].c_str()));

    // Keep the live config in sync even if the file write fails.
    SET_JCFG2("JS_STARTMENU", "pinned") = Value(arr);

    TCHAR filePath[MAX_PATH];
    if (!MicpeSiblingPath(TEXT("MICPEShellthemes.mic"), filePath, MAX_PATH)) {
        SmLog(TEXT("pinned save: themes path unavailable"));
        return false;
    }
    HANDLE h = CreateFile(filePath, GENERIC_READ, FILE_SHARE_READ, NULL,
                          OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    if (h == INVALID_HANDLE_VALUE) {
        SmLog(TEXT("pinned save: cannot read themes file err=%lu"), GetLastError());
        return false;
    }
    DWORD size = GetFileSize(h, NULL);
    if (size == INVALID_FILE_SIZE || size > 4 * 1024 * 1024) {
        CloseHandle(h);
        SmLog(TEXT("pinned save: themes size invalid"));
        return false;
    }
    std::vector<char> raw(size + 1, 0);
    DWORD read = 0;
    BOOL ok = ReadFile(h, &raw[0], size, &read, NULL) && read == size;
    CloseHandle(h);
    if (!ok) {
        SmLog(TEXT("pinned save: themes read failed"));
        return false;
    }
    const char *text = &raw[0];
    if (size >= 3 && (BYTE)text[0] == 0xEF && (BYTE)text[1] == 0xBB && (BYTE)text[2] == 0xBF)
        text += 3;
    int wlen = MultiByteToWideChar(CP_UTF8, 0, text, -1, NULL, 0);
    if (wlen <= 0)
        return false;
    std::vector<WCHAR> wide(wlen);
    MultiByteToWideChar(CP_UTF8, 0, text, -1, &wide[0], wlen);
    Value root = Deserialize(string_t(&wide[0]));
    if (root.GetType() != ObjectVal) {
        SmLog(TEXT("pinned save: themes parse failed"));
        return false;
    }
    Object obj = root.ToObject();
    // ToObject() throws on a non-object value; guard for partial files.
    Object startMenu;
    if (obj[TEXT("JS_STARTMENU")].GetType() == ObjectVal)
        startMenu = obj[TEXT("JS_STARTMENU")].ToObject();
    startMenu[TEXT("pinned")] = Value(arr);
    obj[TEXT("JS_STARTMENU")] = Value(startMenu);
    string_t out = Serialize(Value(obj));
    int ulen = WideCharToMultiByte(CP_UTF8, 0, out.c_str(), -1, NULL, 0, NULL, NULL);
    if (ulen <= 1)
        return false;
    std::vector<char> utf8(ulen);
    WideCharToMultiByte(CP_UTF8, 0, out.c_str(), -1, &utf8[0], ulen, NULL, NULL);

    h = CreateFile(filePath, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS,
                   FILE_ATTRIBUTE_NORMAL, NULL);
    if (h == INVALID_HANDLE_VALUE) {
        SmLog(TEXT("pinned save: cannot write themes file err=%lu"), GetLastError());
        return false;
    }
    DWORD written = 0;
    ok = WriteFile(h, &utf8[0], (DWORD)(ulen - 1), &written, NULL) &&
         written == (DWORD)(ulen - 1);
    CloseHandle(h);
    if (!ok)
        SmLog(TEXT("pinned save: themes write failed err=%lu"), GetLastError());
    return ok != FALSE;
}

// ---------------------------------------------------------------------------
// recent launches: %TEMP%\micpe-recent.txt, one "name<TAB>unix<TAB>path"
// line per launch (UTF-8). The recommended section shows the newest
// distinct names and hides itself when the file has nothing usable.
// ---------------------------------------------------------------------------

String RecentFilePath()
{
    TCHAR dir[MAX_PATH] = {0};
    if (GetTempPath(MAX_PATH, dir) == 0)
        return String(TEXT("micpe-recent.txt"));
    return String(dir) + TEXT("micpe-recent.txt");
}

void RecordRecent(const SmEntry &entry)
{
    String path = RecentFilePath();
    HANDLE h = CreateFile(path.c_str(), FILE_APPEND_DATA,
                          FILE_SHARE_READ | FILE_SHARE_WRITE, NULL,
                          OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (h == INVALID_HANDLE_VALUE)
        return;
    TCHAR line[1200];
    _sntprintf(line, COUNTOF(line), TEXT("%s\t%I64d\t%s\r\n"),
               entry.name.c_str(), (__int64)_time64(NULL),
               entry.linkPath.c_str());
    char utf8[2400];
    int len = WideCharToMultiByte(CP_UTF8, 0, line, -1, utf8, (int)sizeof(utf8), NULL, NULL);
    if (len > 1) {
        DWORD written = 0;
        WriteFile(h, utf8, (DWORD)(len - 1), &written, NULL);
    }
    CloseHandle(h);
}

struct SmRecent {
    String name;
    __int64 when;
};

std::vector<SmRecent> ReadRecents()
{
    std::vector<SmRecent> out;
    String path = RecentFilePath();
    HANDLE h = CreateFile(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE,
                          NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    if (h == INVALID_HANDLE_VALUE)
        return out;
    DWORD size = GetFileSize(h, NULL);
    if (size == INVALID_FILE_SIZE || size == 0 || size > 1024 * 1024) {
        CloseHandle(h);
        return out;
    }
    std::vector<char> raw(size + 1, 0);
    DWORD read = 0;
    BOOL ok = ReadFile(h, &raw[0], size, &read, NULL) && read == size;
    CloseHandle(h);
    if (!ok)
        return out;
    int wlen = MultiByteToWideChar(CP_UTF8, 0, &raw[0], (int)size, NULL, 0);
    if (wlen <= 0)
        return out;
    std::vector<WCHAR> wide(wlen + 1, 0);
    MultiByteToWideChar(CP_UTF8, 0, &raw[0], (int)size, &wide[0], wlen);
    String text(&wide[0]);
    size_t pos = 0;
    while (pos < text.size()) {
        size_t eol = text.find(TEXT('\n'), pos);
        if (eol == String::npos)
            eol = text.size();
        String line = text.substr(pos, eol - pos);
        pos = eol + 1;
        size_t tab1 = line.find(TEXT('\t'));
        if (tab1 == String::npos || tab1 == 0)
            continue;
        size_t tab2 = line.find(TEXT('\t'), tab1 + 1);
        String whenStr = line.substr(tab1 + 1, tab2 == String::npos ? String::npos : tab2 - tab1 - 1);
        SmRecent r;
        r.name = line.substr(0, tab1);
        r.when = _ttoi64(whenStr.c_str());
        if (r.when <= 0)
            continue;
        bool dup = false;
        for (size_t i = 0; i < out.size(); ++i) {
            if (_tcsicmp(out[i].name.c_str(), r.name.c_str()) == 0) {
                if (r.when > out[i].when)
                    out[i].when = r.when;
                dup = true;
                break;
            }
        }
        if (!dup)
            out.push_back(r);
    }
    std::sort(out.begin(), out.end(), [](const SmRecent &a, const SmRecent &b) {
        return a.when > b.when;
    });
    if (out.size() > 6)
        out.resize(6);
    return out;
}

String RelativeTimeText(__int64 when)
{
    __int64 diff = _time64(NULL) - when;
    TCHAR buf[64];
    if (diff < 60)
        return String(TEXT("刚刚"));
    if (diff < 3600) {
        _sntprintf(buf, COUNTOF(buf), TEXT("%I64d分钟前"), diff / 60);
    } else if (diff < 86400) {
        _sntprintf(buf, COUNTOF(buf), TEXT("%I64d小时前"), diff / 3600);
    } else {
        _sntprintf(buf, COUNTOF(buf), TEXT("%I64d天前"), diff / 86400);
    }
    return String(buf);
}


// ---------------------------------------------------------------------------
// window state
// ---------------------------------------------------------------------------

enum SmPage { PAGE_HOME, PAGE_ALL, PAGE_SEARCH };
enum SmSection { SEC_SEARCH, SEC_PINNED, SEC_ALL, SEC_RESULTS, SEC_FOOTER };

struct SmAllRow {
    bool isHeader;
    TCHAR letter;   // header rows
    int entry;      // index into entries (app rows)
    SmAllRow() : isHeader(false), letter(0), entry(-1) {}
};

struct SmState {
    HWND hwnd;
    HWND hwndBar;
    HWND hwndEdit;
    WNDPROC editProc;
    SmTheme theme;
    HFONT fontTitle;
    HFONT fontBody;
    HFONT fontSmall;
    HFONT fontGroup;
    std::vector<SmEntry> entries;      // apps only (pinned/all/search base)
    std::vector<SmEntry> settings;     // settings pages for search
    std::vector<int> pinned;           // indices into entries, pinned order
    std::vector<SmRecent> recents;     // newest first, max 6
    std::vector<int> recentEntries;    // parallel to recents, -1 = missing
    std::vector<SmAllRow> allRows;
    std::vector<int> searchHits;       // indices: >=0 entries, <0 settings (-1-idx)
    SmPage page;
    SmSection section;
    int selPinned;    // index into pinned
    int selAll;       // index into allRows (app rows only)
    int selSearch;    // index into searchHits
    int selFooter;    // 0 settings, 1 power
    int hoverPinned;
    int hoverAll;
    int hoverSearch;
    int hoverRecent;
    int hoverFooter;  // 0 settings, 1 power, 2 all-apps button, 3 back
    int scrollPinned; // px
    int scrollAll;    // px
    int scrollSearch; // px
    bool menuOpen;    // a Win11 menu surface is tracking above us
    DWORD menuCloseTick; // last menu-surface close (activation grace)
    DWORD hideTick;   // last activation-loss hide (start-button race)
    int winW, winH;   // device px

    SmState()
        : hwnd(NULL), hwndBar(NULL), hwndEdit(NULL), editProc(NULL),
          fontTitle(NULL), fontBody(NULL), fontSmall(NULL), fontGroup(NULL),
          page(PAGE_HOME), section(SEC_SEARCH),
          selPinned(0), selAll(0), selSearch(0), selFooter(1),
          hoverPinned(-1), hoverAll(-1), hoverSearch(-1), hoverRecent(-1),
          hoverFooter(-1), scrollPinned(0), scrollAll(0), scrollSearch(0),
          menuOpen(false), menuCloseTick(0), hideTick(0), winW(0), winH(0) {}
};

SmState *g_sm = NULL;

int SX(int v) { return DPI_SX(v); }
int SY(int v) { return DPI_SY(v); }

void RebuildDerived(SmState *s)
{
    // pinned: config order, only entries that exist
    s->pinned.clear();
    std::vector<String> names = ReadPinnedNames();
    for (size_t i = 0; i < names.size(); ++i) {
        for (size_t j = 0; j < s->entries.size(); ++j) {
            if (_tcsicmp(s->entries[j].name.c_str(), names[i].c_str()) == 0) {
                s->pinned.push_back((int)j);
                break;
            }
        }
    }
    // recents mapped onto entries
    s->recents = ReadRecents();
    s->recentEntries.clear();
    for (size_t i = 0; i < s->recents.size(); ++i) {
        int idx = -1;
        for (size_t j = 0; j < s->entries.size(); ++j) {
            if (_tcsicmp(s->entries[j].name.c_str(), s->recents[i].name.c_str()) == 0) {
                idx = (int)j;
                break;
            }
        }
        s->recentEntries.push_back(idx);
    }
    // all-apps rows grouped by pinyin initial, '#' first
    std::vector<int> order;
    for (size_t i = 0; i < s->entries.size(); ++i)
        order.push_back((int)i);
    std::sort(order.begin(), order.end(), [s](int a, int b) {
        TCHAR ga = s->entries[a].group, gb = s->entries[b].group;
        int ra = ga == TEXT('#') ? 0 : 1 + (ga - TEXT('A'));
        int rb = gb == TEXT('#') ? 0 : 1 + (gb - TEXT('A'));
        if (ra != rb) return ra < rb;
        return _tcsicmp(s->entries[a].name.c_str(), s->entries[b].name.c_str()) < 0;
    });
    s->allRows.clear();
    TCHAR lastGroup = 0;
    for (size_t i = 0; i < order.size(); ++i) {
        TCHAR g = s->entries[order[i]].group;
        if (g != lastGroup) {
            SmAllRow header;
            header.isHeader = true;
            header.letter = g;
            s->allRows.push_back(header);
            lastGroup = g;
        }
        SmAllRow row;
        row.entry = order[i];
        s->allRows.push_back(row);
    }
    if (s->selPinned >= (int)s->pinned.size()) s->selPinned = 0;
    if (s->selAll >= (int)s->allRows.size()) s->selAll = 0;
}

bool ContainsCi(LPCTSTR haystack, LPCTSTR needle)
{
    if (!*needle)
        return true;
    size_t hlen = _tcslen(haystack), nlen = _tcslen(needle);
    if (nlen > hlen)
        return false;
    for (size_t i = 0; i + nlen <= hlen; ++i) {
        if (_tcsnicmp(haystack + i, needle, nlen) == 0)
            return true;
    }
    return false;
}

void ApplySearch(SmState *s, LPCTSTR query)
{
    s->searchHits.clear();
    for (size_t i = 0; i < s->entries.size(); ++i) {
        if (ContainsCi(s->entries[i].name.c_str(), query))
            s->searchHits.push_back((int)i);
    }
    for (size_t i = 0; i < s->settings.size(); ++i) {
        if (ContainsCi(s->settings[i].name.c_str(), query))
            s->searchHits.push_back(-1 - (int)i);
    }
    s->selSearch = 0;
    s->scrollSearch = 0;
    s->page = *query ? PAGE_SEARCH : PAGE_HOME;
}

// ---------------------------------------------------------------------------
// geometry (device px, from the 96-dpi constants)
// ---------------------------------------------------------------------------

RECT SearchRect(const SmState *s)
{
    RECT r = {SX(SM_PAD), SY(SM_SEARCH_Y), s->winW - SX(SM_PAD), SY(SM_SEARCH_Y + SM_SEARCH_H)};
    return r;
}

RECT FooterRect(const SmState *s)
{
    RECT r = {0, s->winH - SY(SM_FOOTER_H), s->winW, s->winH};
    return r;
}

int FooterTop(const SmState *s) { return s->winH - SY(SM_FOOTER_H); }

RECT AllAppsButtonRect(const SmState *s)
{
    RECT r = {s->winW - SX(SM_PAD) - SX(112), SY(SM_HEADER_Y),
              s->winW - SX(SM_PAD), SY(SM_HEADER_Y + SM_HEADER_H)};
    return r;
}

RECT BackButtonRect(const SmState *s)
{
    RECT r = {SX(SM_PAD), SY(SM_HEADER_Y), SX(SM_PAD + 36), SY(SM_HEADER_Y + 32)};
    return r;
}

RECT SettingsButtonRect(const SmState *s)
{
    int cy = FooterTop(s) + SY(SM_FOOTER_H) / 2;
    RECT r = {s->winW - SX(SM_PAD) - SX(40) - SX(48), cy - SY(20),
              s->winW - SX(SM_PAD) - SX(48), cy + SY(20)};
    return r;
}

RECT PowerButtonRect(const SmState *s)
{
    int cy = FooterTop(s) + SY(SM_FOOTER_H) / 2;
    RECT r = {s->winW - SX(SM_PAD) - SX(40), cy - SY(20),
              s->winW - SX(SM_PAD), cy + SY(20)};
    return r;
}

bool HasRecents(const SmState *s)
{
    for (size_t i = 0; i < s->recentEntries.size(); ++i) {
        if (s->recentEntries[i] >= 0)
            return true;
    }
    return false;
}

int RecentBlockH(const SmState *s)
{
    if (!HasRecents(s))
        return 0;
    int count = 0;
    for (size_t i = 0; i < s->recentEntries.size(); ++i)
        if (s->recentEntries[i] >= 0) ++count;
    int rows = (count + 1) / 2;
    return SY(SM_HEADER_H) + rows * SY(SM_RECENT_ROW_H);
}

RECT PinnedAreaRect(const SmState *s)
{
    RECT r = {SX(SM_PAD), SY(SM_GRID_Y), s->winW - SX(SM_PAD),
              FooterTop(s) - RecentBlockH(s) - SY(12)};
    return r;
}

RECT RecentAreaRect(const SmState *s)
{
    int top = FooterTop(s) - RecentBlockH(s) - SY(4);
    RECT r = {SX(SM_PAD), top, s->winW - SX(SM_PAD), FooterTop(s) - SY(4)};
    return r;
}

int PinnedContentH(const SmState *s)
{
    int rows = ((int)s->pinned.size() + SM_GRID_COLS - 1) / SM_GRID_COLS;
    return rows * SY(SM_CELL_H);
}

int AllContentH(const SmState *s)
{
    int h = 0;
    for (size_t i = 0; i < s->allRows.size(); ++i)
        h += s->allRows[i].isHeader ? SY(SM_GROUP_H) : SY(SM_ALL_ROW_H);
    return h;
}

int SearchContentH(const SmState *s)
{
    return (int)s->searchHits.size() * SY(SM_SEARCH_ROW_H);
}

int ClampScroll(int scroll, int contentH, int viewH)
{
    int maxScroll = contentH - viewH;
    if (maxScroll < 0) maxScroll = 0;
    if (scroll < 0) scroll = 0;
    if (scroll > maxScroll) scroll = maxScroll;
    return scroll;
}

// ---------------------------------------------------------------------------
// glyph drawing (GDI shapes in theme colours, same style as the menu
// surface; no icon fonts, no system image lists)
// ---------------------------------------------------------------------------

void DrawSearchGlyph(HDC dc, RECT r, COLORREF color)
{
    int d = (r.bottom - r.top) * 3 / 5;
    int cx = r.left + (r.right - r.left) / 2 - d / 6;
    int cy = r.top + (r.bottom - r.top) / 2 - d / 6;
    HPEN pen = CreatePen(PS_SOLID, max(2, SX(2)), color);
    HGDIOBJ oldPen = SelectObject(dc, pen);
    HGDIOBJ oldBrush = SelectObject(dc, GetStockObject(NULL_BRUSH));
    Ellipse(dc, cx - d / 2, cy - d / 2, cx + d / 2, cy + d / 2);
    int x1 = cx + d / 3, y1 = cy + d / 3;
    MoveToEx(dc, x1, y1, NULL);
    LineTo(dc, x1 + d / 3, y1 + d / 3);
    SelectObject(dc, oldBrush);
    SelectObject(dc, oldPen);
    DeleteObject(pen);
}

void DrawPowerGlyph(HDC dc, RECT r, COLORREF color)
{
    int d = (r.bottom - r.top) * 3 / 5;
    int cx = r.left + (r.right - r.left) / 2;
    int cy = r.top + (r.bottom - r.top) / 2 + d / 8;
    HPEN pen = CreatePen(PS_SOLID, max(2, SX(2)), color);
    HGDIOBJ oldPen = SelectObject(dc, pen);
    HGDIOBJ oldBrush = SelectObject(dc, GetStockObject(NULL_BRUSH));
    Arc(dc, cx - d / 2, cy - d / 2, cx + d / 2, cy + d / 2,
        cx - d / 3, cy - d / 3, cx + d / 3, cy - d / 3);
    MoveToEx(dc, cx, cy - d / 2 - d / 6, NULL);
    LineTo(dc, cx, cy);
    SelectObject(dc, oldBrush);
    SelectObject(dc, oldPen);
    DeleteObject(pen);
}

void DrawGearGlyph(HDC dc, RECT r, COLORREF color)
{
    int cx = r.left + (r.right - r.left) / 2;
    int cy = r.top + (r.bottom - r.top) / 2;
    int rad = (r.bottom - r.top) * 3 / 10;
    HPEN pen = CreatePen(PS_SOLID, max(2, SX(2)), color);
    HGDIOBJ oldPen = SelectObject(dc, pen);
    HGDIOBJ oldBrush = SelectObject(dc, GetStockObject(NULL_BRUSH));
    for (int i = 0; i < 8; ++i) {
        double a = i * 3.14159265 / 4.0;
        int x1 = cx + (int)(rad * 0.72 * cos(a));
        int y1 = cy + (int)(rad * 0.72 * sin(a));
        int x2 = cx + (int)(rad * 1.18 * cos(a));
        int y2 = cy + (int)(rad * 1.18 * sin(a));
        MoveToEx(dc, x1, y1, NULL);
        LineTo(dc, x2, y2);
    }
    Ellipse(dc, cx - rad * 3 / 4, cy - rad * 3 / 4, cx + rad * 3 / 4, cy + rad * 3 / 4);
    Ellipse(dc, cx - rad / 4, cy - rad / 4, cx + rad / 4, cy + rad / 4);
    SelectObject(dc, oldBrush);
    SelectObject(dc, oldPen);
    DeleteObject(pen);
}

void DrawBackGlyph(HDC dc, RECT r, COLORREF color)
{
    int cx = r.left + (r.right - r.left) / 2;
    int cy = r.top + (r.bottom - r.top) / 2;
    int arm = (r.bottom - r.top) / 5;
    HPEN pen = CreatePen(PS_SOLID, max(2, SX(2)), color);
    HGDIOBJ oldPen = SelectObject(dc, pen);
    MoveToEx(dc, cx + arm, cy - arm, NULL);
    LineTo(dc, cx - arm, cy);
    LineTo(dc, cx + arm, cy + arm);
    SelectObject(dc, oldPen);
    DeleteObject(pen);
}

void DrawAvatar(HDC dc, RECT r, const SmTheme &t)
{
    HBRUSH brush = CreateSolidBrush(t.accent);
    HPEN pen = CreatePen(PS_SOLID, 1, t.accent);
    HGDIOBJ oldBrush = SelectObject(dc, brush);
    HGDIOBJ oldPen = SelectObject(dc, pen);
    Ellipse(dc, r.left, r.top, r.right, r.bottom);
    int cx = r.left + (r.right - r.left) / 2;
    int cy = r.top + (r.bottom - r.top) / 2;
    int headR = (r.right - r.left) / 6;
    HBRUSH white = CreateSolidBrush(t.onAccent);
    SelectObject(dc, white);
    Ellipse(dc, cx - headR, cy - headR * 2, cx + headR, cy);
    Pie(dc, cx - headR * 2, cy, cx + headR * 2, cy + headR * 4,
        cx + headR * 2, cy + headR * 2, cx - headR * 2, cy + headR * 2);
    SelectObject(dc, oldBrush);
    SelectObject(dc, oldPen);
    DeleteObject(white);
    DeleteObject(brush);
    DeleteObject(pen);
}

void FillRoundRect(HDC dc, RECT r, int radius, COLORREF color)
{
    HBRUSH brush = CreateSolidBrush(color);
    HPEN pen = CreatePen(PS_SOLID, 1, color);
    HGDIOBJ oldBrush = SelectObject(dc, brush);
    HGDIOBJ oldPen = SelectObject(dc, pen);
    RoundRect(dc, r.left, r.top, r.right, r.bottom, radius * 2, radius * 2);
    SelectObject(dc, oldBrush);
    SelectObject(dc, oldPen);
    DeleteObject(brush);
    DeleteObject(pen);
}

void DrawScrollbar(HDC dc, const SmState *s, RECT view, int contentH, int scroll)
{
    if (contentH <= view.bottom - view.top)
        return;
    int trackX = s->winW - SX(SM_SCROLL_W) - SX(6);
    int viewH = view.bottom - view.top;
    int thumbH = max(SY(24), viewH * viewH / contentH);
    int maxScroll = contentH - viewH;
    int thumbY = view.top + (viewH - thumbH) * scroll / max(1, maxScroll);
    RECT thumb = {trackX, thumbY, trackX + SX(SM_SCROLL_W), thumbY + thumbH};
    FillRoundRect(dc, thumb, SX(SM_SCROLL_W) / 2, Blend(s->theme.bg, s->theme.text, 35));
}


// ---------------------------------------------------------------------------
// painting
// ---------------------------------------------------------------------------

void DrawHome(HDC dc, SmState *s)
{
    const SmTheme &t = s->theme;
    SetBkMode(dc, TRANSPARENT);
    // section header
    RECT header = {SX(SM_PAD), SY(SM_HEADER_Y), s->winW - SX(SM_PAD), SY(SM_HEADER_Y + SM_HEADER_H)};
    SelectObject(dc, s->fontTitle);
    SetTextColor(dc, t.text);
    DrawText(dc, TEXT("固定"), -1, &header, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    RECT allBtn = AllAppsButtonRect(s);
    if (s->hoverFooter == 2)
        FillRoundRect(dc, allBtn, SX(6), t.hover);
    SelectObject(dc, s->fontBody);
    SetTextColor(dc, t.text);
    RECT allText = allBtn;
    allText.right -= SX(18);
    DrawText(dc, TEXT("全部应用"), -1, &allText, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    RECT chev = {allBtn.right - SX(18), allBtn.top, allBtn.right - SX(4), allBtn.bottom};
    int cx = chev.left + (chev.right - chev.left) / 2;
    int cy = chev.top + (chev.bottom - chev.top) / 2;
    int arm = SY(5);
    HPEN pen = CreatePen(PS_SOLID, max(2, SX(2)), t.textDim);
    HGDIOBJ oldPen = SelectObject(dc, pen);
    MoveToEx(dc, cx - arm, cy - arm, NULL);
    LineTo(dc, cx + arm, cy);
    LineTo(dc, cx - arm, cy + arm);
    SelectObject(dc, oldPen);
    DeleteObject(pen);

    // pinned grid
    RECT area = PinnedAreaRect(s);
    int viewH = area.bottom - area.top;
    s->scrollPinned = ClampScroll(s->scrollPinned, PinnedContentH(s), viewH);
    int cellW = SX(SM_CELL_W), cellH = SY(SM_CELL_H);
    HRGN clip = CreateRectRgn(area.left, area.top, area.right, area.bottom);
    SelectClipRgn(dc, clip);
    for (size_t i = 0; i < s->pinned.size(); ++i) {
        int col = (int)i % SM_GRID_COLS;
        int row = (int)i / SM_GRID_COLS;
        RECT cell = {area.left + col * cellW, area.top + row * cellH - s->scrollPinned,
                     area.left + (col + 1) * cellW, area.top + (row + 1) * cellH - s->scrollPinned};
        if (cell.bottom < area.top || cell.top > area.bottom)
            continue;
        bool selected = s->section == SEC_PINNED && s->selPinned == (int)i;
        if (selected || s->hoverPinned == (int)i) {
            RECT pill = cell;
            InflateRect(&pill, -SX(2), -SY(2));
            FillRoundRect(dc, pill, SX(8), selected ? t.pressed : t.hover);
        }
        const SmEntry &e = s->entries[s->pinned[i]];
        int iconSize = SX(SM_PIN_ICON);
        int ix = cell.left + (cellW - iconSize) / 2;
        int iy = cell.top + SY(8);
        if (e.icon32)
            DrawIconEx(dc, ix, iy, e.icon32, iconSize, iconSize, 0, NULL, DI_NORMAL);
        RECT nameRect = {cell.left + SX(4), iy + iconSize + SY(4),
                         cell.right - SX(4), cell.bottom - SY(2)};
        SelectObject(dc, s->fontSmall);
        SetTextColor(dc, t.text);
        DrawText(dc, e.name.c_str(), -1, &nameRect,
                 DT_CENTER | DT_WORDBREAK | DT_END_ELLIPSIS | DT_NOPREFIX);
    }
    SelectClipRgn(dc, NULL);
    DeleteObject(clip);
    DrawScrollbar(dc, s, area, PinnedContentH(s), s->scrollPinned);

    // recent section (hidden entirely when there is nothing to show)
    if (HasRecents(s)) {
        RECT ra = RecentAreaRect(s);
        RECT rhead = {ra.left, ra.top, ra.right, ra.top + SY(SM_HEADER_H)};
        SelectObject(dc, s->fontTitle);
        SetTextColor(dc, t.text);
        DrawText(dc, TEXT("推荐"), -1, &rhead, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        int colW = (ra.right - ra.left) / 2;
        int shown = 0;
        for (size_t i = 0; i < s->recents.size() && shown < 6; ++i) {
            int idx = s->recentEntries[i];
            if (idx < 0)
                continue;
            int col = shown % 2;
            int row = shown / 2;
            RECT cell = {ra.left + col * colW, ra.top + SY(SM_HEADER_H) + row * SY(SM_RECENT_ROW_H),
                         ra.left + (col + 1) * colW, ra.top + SY(SM_HEADER_H) + (row + 1) * SY(SM_RECENT_ROW_H)};
            if (s->hoverRecent == (int)i)
                FillRoundRect(dc, cell, SX(8), t.hover);
            const SmEntry &e = s->entries[idx];
            int iconSize = SX(SM_ALL_ICON);
            int iy = cell.top + (SY(SM_RECENT_ROW_H) - iconSize) / 2;
            if (e.icon24)
                DrawIconEx(dc, cell.left + SX(8), iy, e.icon24, iconSize, iconSize, 0, NULL, DI_NORMAL);
            RECT nameRect = {cell.left + SX(8) + iconSize + SX(10), cell.top + SY(6),
                             cell.right - SX(6), cell.top + SY(26)};
            SelectObject(dc, s->fontBody);
            SetTextColor(dc, t.text);
            DrawText(dc, e.name.c_str(), -1, &nameRect,
                     DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
            RECT timeRect = {nameRect.left, cell.top + SY(26), nameRect.right, cell.bottom - SY(4)};
            SelectObject(dc, s->fontSmall);
            SetTextColor(dc, t.textDim);
            String rel = RelativeTimeText(s->recents[i].when);
            DrawText(dc, rel.c_str(), -1, &timeRect,
                     DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
            ++shown;
        }
    }
}

void DrawAllApps(HDC dc, SmState *s)
{
    const SmTheme &t = s->theme;
    SetBkMode(dc, TRANSPARENT);
    RECT back = BackButtonRect(s);
    if (s->hoverFooter == 3)
        FillRoundRect(dc, back, SX(6), t.hover);
    DrawBackGlyph(dc, back, t.text);
    RECT title = {back.right + SX(8), back.top, s->winW - SX(SM_PAD), back.bottom};
    SelectObject(dc, s->fontTitle);
    SetTextColor(dc, t.text);
    DrawText(dc, TEXT("全部应用"), -1, &title, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    RECT view = {SX(SM_PAD), SY(SM_ALL_LIST_Y), s->winW - SX(SM_PAD), FooterTop(s) - SY(8)};
    int viewH = view.bottom - view.top;
    s->scrollAll = ClampScroll(s->scrollAll, AllContentH(s), viewH);
    HRGN clip = CreateRectRgn(view.left, view.top, view.right, view.bottom);
    SelectClipRgn(dc, clip);
    int y = view.top - s->scrollAll;
    for (size_t i = 0; i < s->allRows.size(); ++i) {
        const SmAllRow &row = s->allRows[i];
        int h = row.isHeader ? SY(SM_GROUP_H) : SY(SM_ALL_ROW_H);
        RECT r = {view.left, y, view.right, y + h};
        y += h;
        if (r.bottom < view.top || r.top > view.bottom)
            continue;
        if (row.isHeader) {
            TCHAR letter[2] = {row.letter, 0};
            SelectObject(dc, s->fontGroup);
            SetTextColor(dc, t.accent);
            DrawText(dc, letter, -1, &r, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        } else {
            bool selected = s->section == SEC_ALL && s->selAll == (int)i;
            if (selected || s->hoverAll == (int)i)
                FillRoundRect(dc, r, SX(6), selected ? t.pressed : t.hover);
            const SmEntry &e = s->entries[row.entry];
            int iconSize = SX(SM_ALL_ICON);
            int iy = r.top + (h - iconSize) / 2;
            if (e.icon24)
                DrawIconEx(dc, r.left + SX(8), iy, e.icon24, iconSize, iconSize, 0, NULL, DI_NORMAL);
            RECT nameRect = {r.left + SX(8) + iconSize + SX(12), r.top,
                             r.right - SX(8), r.bottom};
            SelectObject(dc, s->fontBody);
            SetTextColor(dc, t.text);
            DrawText(dc, e.name.c_str(), -1, &nameRect,
                     DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        }
    }
    SelectClipRgn(dc, NULL);
    DeleteObject(clip);
    DrawScrollbar(dc, s, view, AllContentH(s), s->scrollAll);
}

void DrawSearch(HDC dc, SmState *s)
{
    const SmTheme &t = s->theme;
    SetBkMode(dc, TRANSPARENT);
    RECT view = {SX(SM_PAD), SY(SM_HEADER_Y), s->winW - SX(SM_PAD), FooterTop(s) - SY(8)};
    int viewH = view.bottom - view.top;
    s->scrollSearch = ClampScroll(s->scrollSearch, SearchContentH(s), viewH);
    if (s->searchHits.empty()) {
        SelectObject(dc, s->fontBody);
        SetTextColor(dc, t.textDim);
        DrawText(dc, TEXT("没有找到匹配的应用"), -1, &view,
                 DT_LEFT | DT_TOP | DT_SINGLELINE);
        return;
    }
    HRGN clip = CreateRectRgn(view.left, view.top, view.right, view.bottom);
    SelectClipRgn(dc, clip);
    int rowH = SY(SM_SEARCH_ROW_H);
    for (size_t i = 0; i < s->searchHits.size(); ++i) {
        RECT r = {view.left, view.top + (int)i * rowH - s->scrollSearch,
                  view.right, view.top + ((int)i + 1) * rowH - s->scrollSearch};
        if (r.bottom < view.top || r.top > view.bottom)
            continue;
        bool selected = s->selSearch == (int)i;
        if (selected || s->hoverSearch == (int)i)
            FillRoundRect(dc, r, SX(6), selected ? t.pressed : t.hover);
        int hit = s->searchHits[i];
        const SmEntry &e = hit >= 0 ? s->entries[hit] : s->settings[-1 - hit];
        int iconSize = SX(SM_ALL_ICON);
        int iy = r.top + (rowH - iconSize) / 2;
        if (e.icon24)
            DrawIconEx(dc, r.left + SX(8), iy, e.icon24, iconSize, iconSize, 0, NULL, DI_NORMAL);
        RECT nameRect = {r.left + SX(8) + iconSize + SX(12), r.top,
                         r.right - SX(64), r.bottom};
        SelectObject(dc, s->fontBody);
        SetTextColor(dc, t.text);
        DrawText(dc, e.name.c_str(), -1, &nameRect,
                 DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        RECT tagRect = {r.right - SX(64), r.top, r.right - SX(8), r.bottom};
        SelectObject(dc, s->fontSmall);
        SetTextColor(dc, t.textDim);
        DrawText(dc, hit >= 0 ? TEXT("应用") : TEXT("设置"), -1, &tagRect,
                 DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    }
    SelectClipRgn(dc, NULL);
    DeleteObject(clip);
    DrawScrollbar(dc, s, view, SearchContentH(s), s->scrollSearch);
}

void DrawFooter(HDC dc, SmState *s)
{
    const SmTheme &t = s->theme;
    RECT footer = FooterRect(s);
    HBRUSH brush = CreateSolidBrush(t.footerBg);
    FillRect(dc, &footer, brush);
    DeleteObject(brush);
    HPEN pen = CreatePen(PS_SOLID, 1, t.border);
    HGDIOBJ oldPen = SelectObject(dc, pen);
    MoveToEx(dc, footer.left, footer.top, NULL);
    LineTo(dc, footer.right, footer.top);
    SelectObject(dc, oldPen);
    DeleteObject(pen);

    int cy = footer.top + SY(SM_FOOTER_H) / 2;
    RECT avatar = {SX(SM_PAD), cy - SY(16), SX(SM_PAD + 32), cy + SY(16)};
    DrawAvatar(dc, avatar, t);
    RECT nameRect = {avatar.right + SX(12), footer.top, avatar.right + SX(180), footer.bottom};
    SetBkMode(dc, TRANSPARENT);
    SelectObject(dc, s->fontBody);
    SetTextColor(dc, t.text);
    // PE runs in the SYSTEM session; the identity line shows the real
    // account name, with the well-known SYSTEM account localized.
    TCHAR userName[128] = TEXT("");
    DWORD userNameLen = COUNTOF(userName);
    LPCTSTR identity = TEXT("系统");
    if (GetUserName(userName, &userNameLen) && userName[0] &&
        _tcsicmp(userName, TEXT("SYSTEM")) != 0)
        identity = userName;
    DrawText(dc, identity, -1, &nameRect, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    RECT settingsBtn = SettingsButtonRect(s);
    RECT powerBtn = PowerButtonRect(s);
    bool selSettings = s->section == SEC_FOOTER && s->selFooter == 0;
    bool selPower = s->section == SEC_FOOTER && s->selFooter == 1;
    if (selSettings || s->hoverFooter == 0)
        FillRoundRect(dc, settingsBtn, SX(8), selSettings ? t.pressed : t.hover);
    if (selPower || s->hoverFooter == 1)
        FillRoundRect(dc, powerBtn, SX(8), selPower ? t.pressed : t.hover);
    DrawGearGlyph(dc, settingsBtn, t.text);
    DrawPowerGlyph(dc, powerBtn, t.text);
}

void PaintWindow(HDC dc, SmState *s)
{
    const SmTheme &t = s->theme;
    RECT full = {0, 0, s->winW, s->winH};
    HBRUSH brush = CreateSolidBrush(t.bg);
    FillRect(dc, &full, brush);
    DeleteObject(brush);
    // border ring
    HPEN pen = CreatePen(PS_SOLID, 1, t.border);
    HGDIOBJ oldPen = SelectObject(dc, pen);
    HGDIOBJ oldBrush = SelectObject(dc, GetStockObject(NULL_BRUSH));
    RoundRect(dc, 0, 0, s->winW, s->winH, SX(t.radius) * 2, SY(t.radius) * 2);
    SelectObject(dc, oldBrush);
    SelectObject(dc, oldPen);
    DeleteObject(pen);
    // search box surface (the EDIT child paints its own text inside)
    RECT search = SearchRect(s);
    FillRoundRect(dc, search, SX(6), t.searchBg);
    RECT glyph = {search.left + SX(4), search.top, search.left + SX(32), search.bottom};
    DrawSearchGlyph(dc, glyph, t.textDim);
    if (s->section == SEC_SEARCH) {
        HPEN focusPen = CreatePen(PS_SOLID, max(1, SX(1)), t.accent);
        HGDIOBJ op = SelectObject(dc, focusPen);
        HGDIOBJ ob = SelectObject(dc, GetStockObject(NULL_BRUSH));
        RoundRect(dc, search.left, search.top, search.right, search.bottom, SX(12), SY(12));
        SelectObject(dc, ob);
        SelectObject(dc, op);
        DeleteObject(focusPen);
    }

    if (s->page == PAGE_HOME)
        DrawHome(dc, s);
    else if (s->page == PAGE_ALL)
        DrawAllApps(dc, s);
    else
        DrawSearch(dc, s);
    DrawFooter(dc, s);
}

// ---------------------------------------------------------------------------
// hit testing (returns -1 for none)
// ---------------------------------------------------------------------------

bool PtIn(const RECT &r, POINT pt)
{
    return pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom;
}

int HitPinned(SmState *s, POINT pt)
{
    RECT area = PinnedAreaRect(s);
    if (!PtIn(area, pt))
        return -1;
    int col = (pt.x - area.left) / SX(SM_CELL_W);
    int row = (pt.y - area.top + s->scrollPinned) / SY(SM_CELL_H);
    if (col < 0 || col >= SM_GRID_COLS || row < 0)
        return -1;
    int idx = row * SM_GRID_COLS + col;
    return idx < (int)s->pinned.size() ? idx : -1;
}

int HitRecent(SmState *s, POINT pt)
{
    if (!HasRecents(s))
        return -1;
    RECT ra = RecentAreaRect(s);
    int top = ra.top + SY(SM_HEADER_H);
    if (pt.x < ra.left || pt.x >= ra.right || pt.y < top || pt.y >= ra.bottom)
        return -1;
    int colW = (ra.right - ra.left) / 2;
    int col = (pt.x - ra.left) / colW;
    int row = (pt.y - top) / SY(SM_RECENT_ROW_H);
    int shown = row * 2 + col;
    int seen = -1;
    for (size_t i = 0; i < s->recents.size(); ++i) {
        if (s->recentEntries[i] < 0)
            continue;
        if (++seen == shown)
            return (int)i;
    }
    return -1;
}

int HitAll(SmState *s, POINT pt)
{
    RECT view = {SX(SM_PAD), SY(SM_ALL_LIST_Y), s->winW - SX(SM_PAD), FooterTop(s) - SY(8)};
    if (!PtIn(view, pt))
        return -1;
    int y = view.top - s->scrollAll;
    for (size_t i = 0; i < s->allRows.size(); ++i) {
        int h = s->allRows[i].isHeader ? SY(SM_GROUP_H) : SY(SM_ALL_ROW_H);
        if (pt.y >= y && pt.y < y + h)
            return s->allRows[i].isHeader ? -1 : (int)i;
        y += h;
    }
    return -1;
}

int HitSearch(SmState *s, POINT pt)
{
    RECT view = {SX(SM_PAD), SY(SM_HEADER_Y), s->winW - SX(SM_PAD), FooterTop(s) - SY(8)};
    if (!PtIn(view, pt))
        return -1;
    int idx = (pt.y - view.top + s->scrollSearch) / SY(SM_SEARCH_ROW_H);
    return idx >= 0 && idx < (int)s->searchHits.size() ? idx : -1;
}

// 0 settings, 1 power, 2 all-apps button, 3 back button, -1 none
int HitFooter(SmState *s, POINT pt)
{
    if (PtIn(SettingsButtonRect(s), pt)) return 0;
    if (PtIn(PowerButtonRect(s), pt)) return 1;
    if (s->page == PAGE_HOME && PtIn(AllAppsButtonRect(s), pt)) return 2;
    if (s->page == PAGE_ALL && PtIn(BackButtonRect(s), pt)) return 3;
    return -1;
}


// ---------------------------------------------------------------------------
// actions
// ---------------------------------------------------------------------------

void HideMenu(SmState *s, bool fromActivationLoss)
{
    if (!s || !s->hwnd || !IsWindowVisible(s->hwnd))
        return;
    ShowWindow(s->hwnd, SW_HIDE);
    if (fromActivationLoss)
        s->hideTick = GetTickCount();
    if (s->hwndBar)
        MicpeSyncStartButtonState(s->hwndBar, false);
}

// Launch through the core open chain: ShellExecuteEx on the .lnk itself
// (arguments, working directory and icon stay the shortcut's own), or
// by PIDL for namespace entries, so folder targets route into the
// core's file window exactly like a desktop double-click.
void LaunchEntry(SmState *s, const SmEntry &entry)
{
    // Settings entries (search hits on MICPE-Settings pages) carry a
    // page id; the plain 设置 hit has an empty page id and no file.
    bool isSettings = !entry.settingsPage.empty() ||
                      (entry.linkPath.empty() && !entry.pidl);
    if (isSettings) {
        MicpeLaunchSettings(s->hwnd, entry.settingsPage.empty() ? NULL : entry.settingsPage.c_str());
        RecordRecent(entry);
        HideMenu(s, false);
        return;
    }
    SHELLEXECUTEINFO sei = {0};
    sei.cbSize = sizeof(sei);
    sei.fMask = SEE_MASK_NOCLOSEPROCESS;
    sei.hwnd = s->hwndBar ? s->hwndBar : s->hwnd;
    sei.nShow = SW_SHOWNORMAL;
    if (entry.pidl) {
        sei.fMask |= SEE_MASK_IDLIST;
        sei.lpIDList = entry.pidl;
    } else {
        sei.lpFile = entry.linkPath.c_str();
    }
    BOOL ok = ShellExecuteEx(&sei);
    DWORD err = ok ? ERROR_SUCCESS : GetLastError();
    if (sei.hProcess)
        CloseHandle(sei.hProcess);
    if (ok) {
        RecordRecent(entry);
        HideMenu(s, false);
    } else {
        SmLog(TEXT("launch failed name=%s file=%s err=%lu"),
              entry.name.c_str(), entry.linkPath.c_str(), err);
        HideMenu(s, false);
        TCHAR msg[512];
        _sntprintf(msg, COUNTOF(msg), TEXT("无法打开“%s”（错误 %lu）。详情见 %%TEMP%%\\micpe-open.log。"),
                   entry.name.c_str(), err);
        MessageBox(sei.hwnd, msg, TEXT("MICPE-Shell"), MB_OK | MB_ICONWARNING);
    }
}

void LaunchHit(SmState *s, int hit)
{
    if (hit >= 0) {
        if (hit < (int)s->entries.size())
            LaunchEntry(s, s->entries[hit]);
    } else {
        int idx = -1 - hit;
        if (idx >= 0 && idx < (int)s->settings.size())
            LaunchEntry(s, s->settings[idx]);
    }
}

void RunPowerCommand(SmState *s, LPCTSTR which)
{
    // JCFG_SMC_DEF wraps its key in TEXT(), so a runtime key name goes
    // through JCfg_GetValue directly.
    String command = JCfg_GetValue(&g_JCfg, TEXT("JS_STARTMENU"), TEXT("commands"),
                                   which, TEXT("command"), Value(TEXT(""))).ToString().c_str();
    String params = JCfg_GetValue(&g_JCfg, TEXT("JS_STARTMENU"), TEXT("commands"),
                                  which, TEXT("parameters"), Value(TEXT(""))).ToString().c_str();
    if (command.empty()) {
        SmLog(TEXT("power %s: no command configured"), which);
        return;
    }
    SHELLEXECUTEINFO sei = {0};
    sei.cbSize = sizeof(sei);
    sei.fMask = SEE_MASK_NOCLOSEPROCESS;
    sei.hwnd = s->hwndBar ? s->hwndBar : s->hwnd;
    sei.lpFile = command.c_str();
    sei.lpParameters = params.empty() ? NULL : params.c_str();
    sei.nShow = SW_HIDE;
    BOOL ok = ShellExecuteEx(&sei);
    DWORD err = ok ? ERROR_SUCCESS : GetLastError();
    if (sei.hProcess)
        CloseHandle(sei.hProcess);
    SmLog(TEXT("power %s cmd=%s %s ok=%d err=%lu"), which,
          command.c_str(), params.c_str(), ok ? 1 : 0, err);
    HideMenu(s, false);
    if (!ok) {
        TCHAR msg[512];
        _sntprintf(msg, COUNTOF(msg), TEXT("电源命令执行失败（错误 %lu）。详情见 %%TEMP%%\\micpe-open.log。"), err);
        MessageBox(sei.hwnd, msg, TEXT("MICPE-Shell"), MB_OK | MB_ICONWARNING);
    }
}

CtxMenuInterfaces *ResolveOwnIfs(HMENU, void *ctx)
{
    return (CtxMenuInterfaces *)ctx;
}

void ShowPowerMenu(SmState *s)
{
    HMENU menu = CreatePopupMenu();
    if (!menu)
        return;
    // Only the actions that exist in a PE SYSTEM session; sleep, lock,
    // logoff and switch-user are not offered.
    AppendMenu(menu, MF_STRING, SM_ID_POWER_SHUTDOWN, TEXT("关机"));
    AppendMenu(menu, MF_STRING, SM_ID_POWER_REBOOT, TEXT("重启"));
    RECT btn = PowerButtonRect(s);
    POINT pt = {btn.right, btn.top};
    ClientToScreen(s->hwnd, &pt);
    s->menuOpen = true;
    UINT id = MicpeTrackWin11Menu(menu, pt.x, pt.y, s->hwnd, ResolveOwnIfs, NULL, 0);
    s->menuOpen = false;
    s->menuCloseTick = GetTickCount();
    DestroyMenu(menu);
    if (id == SM_ID_POWER_SHUTDOWN)
        RunPowerCommand(s, TEXT("shutdown"));
    else if (id == SM_ID_POWER_REBOOT)
        RunPowerCommand(s, TEXT("reboot"));
    else if (IsWindowVisible(s->hwnd))
        SetForegroundWindow(s->hwnd);
}

bool IsPinned(SmState *s, int entryIdx)
{
    for (size_t i = 0; i < s->pinned.size(); ++i)
        if (s->pinned[i] == entryIdx)
            return true;
    return false;
}

void TogglePin(SmState *s, int entryIdx)
{
    std::vector<String> names = ReadPinnedNames();
    const String &name = s->entries[entryIdx].name;
    bool found = false;
    for (size_t i = 0; i < names.size(); ++i) {
        if (_tcsicmp(names[i].c_str(), name.c_str()) == 0) {
            names.erase(names.begin() + i);
            found = true;
            break;
        }
    }
    if (!found)
        names.push_back(name);
    SavePinnedNames(names);
    RebuildDerived(s);
    InvalidateRect(s->hwnd, NULL, FALSE);
}

void OpenFileLocation(SmState *s, const SmEntry &entry)
{
    LPITEMIDLIST pidl = entry.pidl ? ILClone(entry.pidl) : ILCreateFromPath(entry.linkPath.c_str());
    if (!pidl) {
        SmLog(TEXT("open location: no pidl for %s"), entry.name.c_str());
        return;
    }
    IShellFolder *parent = NULL;
    LPCITEMIDLIST child = NULL;
    HRESULT hr = SHBindToParent(pidl, IID_IShellFolder, (void **)&parent, &child);
    if (SUCCEEDED(hr) && parent) {
        LPITEMIDLIST parentPidl = ILClone(pidl);
        if (parentPidl) {
            ILRemoveLastID(parentPidl);
            hr = SHOpenFolderAndSelectItems(parentPidl, 1, &child, 0);
            if (FAILED(hr))
                SmLog(TEXT("open location failed name=%s hr=0x%08lx"), entry.name.c_str(), (long)hr);
            ILFree(parentPidl);
        }
        parent->Release();
    } else {
        SmLog(TEXT("open location: SHBindToParent failed name=%s hr=0x%08lx"),
              entry.name.c_str(), (long)hr);
    }
    ILFree(pidl);
    HideMenu(s, false);
}

// Right-click menu: our verbs on top (open / open file location / pin),
// then the shell's own items from IContextMenu, obtained through
// SHBindToParent so the parent folder and child PIDL are the real ones.
// IContextMenu2/3 messages are forwarded by the menu surface through
// the resolver.
void ShowEntryMenu(SmState *s, int entryIdx, POINT screenPt)
{
    const SmEntry &entry = s->entries[entryIdx];
    LPITEMIDLIST pidl = entry.pidl ? ILClone(entry.pidl) : ILCreateFromPath(entry.linkPath.c_str());
    if (!pidl) {
        SmLog(TEXT("context menu: no pidl for %s"), entry.name.c_str());
        return;
    }
    IShellFolder *parent = NULL;
    LPCITEMIDLIST child = NULL;
    HRESULT hr = SHBindToParent(pidl, IID_IShellFolder, (void **)&parent, &child);
    IContextMenu *pcm = NULL;
    if (SUCCEEDED(hr) && parent) {
        hr = parent->GetUIObjectOf(s->hwnd, 1, &child, IID_IContextMenu, NULL, (void **)&pcm);
        parent->Release();
    }
    if (FAILED(hr) || !pcm) {
        SmLog(TEXT("context menu: GetUIObjectOf failed name=%s hr=0x%08lx"),
              entry.name.c_str(), (long)hr);
        ILFree(pidl);
        return;
    }
    CtxMenuInterfaces ifs;
    pcm = ifs.query_interfaces(pcm);
    HMENU menu = CreatePopupMenu();
    if (!menu) {
        pcm->Release();
        ILFree(pidl);
        return;
    }
    hr = pcm->QueryContextMenu(menu, 0, SM_ID_SHELL_FIRST, SM_ID_SHELL_LAST, CMF_NORMAL);
    if (FAILED(hr))
        SmLog(TEXT("context menu: QueryContextMenu failed name=%s hr=0x%08lx"),
              entry.name.c_str(), (long)hr);
    InsertMenu(menu, 0, MF_BYPOSITION | MF_SEPARATOR, 0, NULL);
    InsertMenu(menu, 0, MF_BYPOSITION | MF_STRING, SM_ID_PIN,
               IsPinned(s, entryIdx) ? TEXT("从“开始”取消固定") : TEXT("固定到“开始”"));
    if (!entry.linkPath.empty())
        InsertMenu(menu, 0, MF_BYPOSITION | MF_STRING, SM_ID_OPENLOC, TEXT("打开文件位置"));
    InsertMenu(menu, 0, MF_BYPOSITION | MF_STRING, SM_ID_OPEN, TEXT("打开"));
    SetMenuDefaultItem(menu, SM_ID_OPEN, FALSE);

    s->menuOpen = true;
    UINT id = MicpeTrackWin11Menu(menu, screenPt.x, screenPt.y, s->hwnd,
                                  ResolveOwnIfs, &ifs, SM_ID_SHELL_FIRST);
    s->menuOpen = false;
    s->menuCloseTick = GetTickCount();
    ifs.reset();
    DestroyMenu(menu);

    if (id == SM_ID_OPEN) {
        LaunchEntry(s, entry);
    } else if (id == SM_ID_OPENLOC) {
        OpenFileLocation(s, entry);
    } else if (id == SM_ID_PIN) {
        TogglePin(s, entryIdx);
        if (IsWindowVisible(s->hwnd))
            SetForegroundWindow(s->hwnd);
    } else if (id >= SM_ID_SHELL_FIRST && id <= SM_ID_SHELL_LAST) {
        CMINVOKECOMMANDINFOEX cmi = {0};
        cmi.cbSize = sizeof(CMINVOKECOMMANDINFOEX);
        cmi.fMask = CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE;
        if (GetKeyState(VK_CONTROL) < 0) cmi.fMask |= CMIC_MASK_CONTROL_DOWN;
        if (GetKeyState(VK_SHIFT) < 0) cmi.fMask |= CMIC_MASK_SHIFT_DOWN;
        cmi.hwnd = s->hwndBar ? s->hwndBar : s->hwnd;
        cmi.lpVerb = (LPCSTR)(INT_PTR)(id - SM_ID_SHELL_FIRST);
        cmi.ptInvoke = screenPt;
        cmi.nShow = SW_SHOWNORMAL;
        HideMenu(s, false);
        hr = pcm->InvokeCommand((LPCMINVOKECOMMANDINFO)&cmi);
        if (FAILED(hr))
            SmLog(TEXT("context menu: InvokeCommand failed name=%s id=%u hr=0x%08lx"),
                  entry.name.c_str(), id, (long)hr);
    } else if (IsWindowVisible(s->hwnd)) {
        SetForegroundWindow(s->hwnd);
    }
    pcm->Release();
    ILFree(pidl);
}

// ---------------------------------------------------------------------------
// window creation / placement
// ---------------------------------------------------------------------------

void ApplyCorners(SmState *s)
{
    // DWM rounded corners when available (dynamic load: PE images may
    // not carry dwmapi), region clipping otherwise.
    typedef HRESULT (WINAPI *PFN_DwmSetWindowAttribute)(HWND, DWORD, LPCVOID, DWORD);
    bool done = false;
    HMODULE dwm = LoadLibrary(TEXT("dwmapi.dll"));
    if (dwm) {
        PFN_DwmSetWindowAttribute setAttr =
            (PFN_DwmSetWindowAttribute)GetProcAddress(dwm, "DwmSetWindowAttribute");
        if (setAttr) {
            DWORD pref = 2; // DWMWCP_ROUND
            done = SUCCEEDED(setAttr(s->hwnd, 33 /*DWMWA_WINDOW_CORNER_PREFERENCE*/,
                                     &pref, sizeof(pref)));
        }
        FreeLibrary(dwm);
    }
    if (!done) {
        HRGN rgn = CreateRoundRectRgn(0, 0, s->winW + 1, s->winH + 1,
                                      SX(s->theme.radius) * 2, SY(s->theme.radius) * 2);
        SetWindowRgn(s->hwnd, rgn, TRUE);
    } else {
        SetWindowRgn(s->hwnd, NULL, TRUE);
    }
}

void ApplyTransparency(SmState *s)
{
    LONG_PTR ex = GetWindowLongPtr(s->hwnd, GWL_EXSTYLE);
    if (s->theme.transparency && !(ex & WS_EX_LAYERED)) {
        SetWindowLongPtr(s->hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED);
        SetWindowPos(s->hwnd, NULL, 0, 0, 0, 0,
                     SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    }
    if (GetWindowLongPtr(s->hwnd, GWL_EXSTYLE) & WS_EX_LAYERED)
        SetLayeredWindowAttributes(s->hwnd, 0, s->theme.transparency ? 242 : 255, LWA_ALPHA);
}

bool PlaceWindow(SmState *s)
{
    RECT work = {0};
    SystemParametersInfo(SPI_GETWORKAREA, 0, &work, 0);
    RECT bar = {0};
    if (s->hwndBar && GetWindowRect(s->hwndBar, &bar) && bar.bottom > bar.top) {
        // anchor to the taskbar's top edge
    } else {
        bar = work;
        bar.top = work.bottom;
    }
    int workH = work.bottom - work.top;
    int h = workH * 3 / 4;
    if (h < SY(SM_WIN_H_MIN)) h = SY(SM_WIN_H_MIN);
    if (h > SY(SM_WIN_H_MAX)) h = SY(SM_WIN_H_MAX);
    if (h > workH - SY(SM_GAP)) h = workH - SY(SM_GAP);
    s->winW = SX(SM_WIN_W);
    s->winH = h;
    bool centered = JCFG2_DEF("JS_TASKBAR", "alignment", TEXT("center")).ToString().compare(TEXT("left")) != 0;
    int x = centered ? work.left + ((work.right - work.left) - s->winW) / 2
                     : work.left + SX(SM_GAP);
    if (x < work.left) x = work.left;
    if (x + s->winW > work.right) x = work.right - s->winW;
    int y = bar.top - SY(SM_GAP) - s->winH;
    if (y < work.top) y = work.top;
    SetWindowPos(s->hwnd, HWND_TOPMOST, x, y, s->winW, s->winH, SWP_NOACTIVATE);
    ApplyCorners(s);
    ApplyTransparency(s);
    if (s->hwndEdit) {
        RECT sr = SearchRect(s);
        SetWindowPos(s->hwndEdit, NULL, sr.left + SX(32), sr.top + SY(4),
                     (sr.right - sr.left) - SX(40), (sr.bottom - sr.top) - SY(8),
                     SWP_NOZORDER | SWP_NOACTIVATE);
    }
    return true;
}

HFONT MakeFont(int pxHeight, int weight)
{
    LOGFONT lf = {0};
    lf.lfHeight = -pxHeight;
    lf.lfWeight = weight;
    lf.lfCharSet = DEFAULT_CHARSET;
    _tcscpy(lf.lfFaceName, TEXT("Segoe UI Variable Text"));
    HFONT font = CreateFontIndirect(&lf);
    if (!font) {
        _tcscpy(lf.lfFaceName, TEXT("Segoe UI"));
        font = CreateFontIndirect(&lf);
    }
    return font;
}

void ReloadData(SmState *s)
{
    FreeEntryIcons(s->entries);
    FreeEntryIcons(s->settings);
    s->entries = EnumerateEntries();
    s->settings.clear();
    AddSettingsEntries(s->settings);
    for (size_t i = 0; i < s->settings.size(); ++i) {
        s->settings[i].icon32 = BuiltinAppIcon(DPI_SX(SM_PIN_ICON));
        s->settings[i].icon24 = BuiltinAppIcon(DPI_SX(SM_ALL_ICON));
    }
    RebuildDerived(s);
    s->scrollPinned = 0;
    s->scrollAll = 0;
}

void ShowMenu(SmState *s)
{
    s->theme = LoadTheme();
    ReloadData(s);
    s->page = PAGE_HOME;
    s->section = SEC_SEARCH;
    s->selPinned = 0;
    s->selSearch = 0;
    s->hoverPinned = s->hoverAll = s->hoverSearch = s->hoverRecent = s->hoverFooter = -1;
    if (s->hwndEdit)
        SetWindowText(s->hwndEdit, TEXT(""));
    PlaceWindow(s);
    ShowWindow(s->hwnd, SW_SHOW);
    SetForegroundWindow(s->hwnd);
    if (s->hwndEdit)
        SetFocus(s->hwndEdit);
    if (s->hwndBar)
        MicpeSyncStartButtonState(s->hwndBar, true);
    InvalidateRect(s->hwnd, NULL, FALSE);
    SmLog(TEXT("shown entries=%d pinned=%d recents=%d"),
          (int)s->entries.size(), (int)s->pinned.size(), (int)s->recents.size());
}


// ---------------------------------------------------------------------------
// keyboard navigation (focus sections: search / pinned / all / results /
// footer, Tab cycles, arrows move inside a section)
// ---------------------------------------------------------------------------

void EnsureVisiblePinned(SmState *s)
{
    RECT area = PinnedAreaRect(s);
    int row = s->selPinned / SM_GRID_COLS;
    int top = row * SY(SM_CELL_H);
    int bottom = top + SY(SM_CELL_H);
    int viewH = area.bottom - area.top;
    if (top < s->scrollPinned)
        s->scrollPinned = top;
    else if (bottom > s->scrollPinned + viewH)
        s->scrollPinned = bottom - viewH;
    s->scrollPinned = ClampScroll(s->scrollPinned, PinnedContentH(s), viewH);
}

int AllRowY(SmState *s, int rowIdx)
{
    int y = 0;
    for (int i = 0; i < rowIdx && i < (int)s->allRows.size(); ++i)
        y += s->allRows[i].isHeader ? SY(SM_GROUP_H) : SY(SM_ALL_ROW_H);
    return y;
}

void EnsureVisibleAll(SmState *s)
{
    int viewH = FooterTop(s) - SY(8) - SY(SM_ALL_LIST_Y);
    int top = AllRowY(s, s->selAll);
    int bottom = top + SY(SM_ALL_ROW_H);
    if (top < s->scrollAll)
        s->scrollAll = top;
    else if (bottom > s->scrollAll + viewH)
        s->scrollAll = bottom - viewH;
    s->scrollAll = ClampScroll(s->scrollAll, AllContentH(s), viewH);
}

void EnsureVisibleSearch(SmState *s)
{
    int viewH = FooterTop(s) - SY(8) - SY(SM_HEADER_Y);
    int top = s->selSearch * SY(SM_SEARCH_ROW_H);
    int bottom = top + SY(SM_SEARCH_ROW_H);
    if (top < s->scrollSearch)
        s->scrollSearch = top;
    else if (bottom > s->scrollSearch + viewH)
        s->scrollSearch = bottom - viewH;
    s->scrollSearch = ClampScroll(s->scrollSearch, SearchContentH(s), viewH);
}

int FirstAppRow(SmState *s)
{
    for (size_t i = 0; i < s->allRows.size(); ++i)
        if (!s->allRows[i].isHeader)
            return (int)i;
    return 0;
}

int StepAppRow(SmState *s, int from, int dir)
{
    int i = from + dir;
    while (i >= 0 && i < (int)s->allRows.size()) {
        if (!s->allRows[i].isHeader)
            return i;
        i += dir;
    }
    return from;
}

void SetSection(SmState *s, SmSection section)
{
    s->section = section;
    if (section == SEC_SEARCH) {
        if (s->hwndEdit)
            SetFocus(s->hwndEdit);
    } else {
        SetFocus(s->hwnd);
    }
    InvalidateRect(s->hwnd, NULL, FALSE);
}

void ActivateSelection(SmState *s)
{
    switch (s->section) {
    case SEC_SEARCH:
        if (s->page == PAGE_SEARCH && !s->searchHits.empty())
            LaunchHit(s, s->searchHits[s->selSearch]);
        break;
    case SEC_PINNED:
        if (s->selPinned >= 0 && s->selPinned < (int)s->pinned.size())
            LaunchEntry(s, s->entries[s->pinned[s->selPinned]]);
        break;
    case SEC_ALL:
        if (s->selAll >= 0 && s->selAll < (int)s->allRows.size() &&
            !s->allRows[s->selAll].isHeader)
            LaunchEntry(s, s->entries[s->allRows[s->selAll].entry]);
        break;
    case SEC_RESULTS:
        if (s->selSearch >= 0 && s->selSearch < (int)s->searchHits.size())
            LaunchHit(s, s->searchHits[s->selSearch]);
        break;
    case SEC_FOOTER:
        if (s->selFooter == 0) {
            MicpeLaunchSettings(s->hwnd, NULL);
            HideMenu(s, false);
        } else {
            ShowPowerMenu(s);
        }
        break;
    }
}

void HandleEscape(SmState *s)
{
    TCHAR text[256] = TEXT("");
    if (s->hwndEdit)
        GetWindowText(s->hwndEdit, text, COUNTOF(text));
    if (text[0]) {
        SetWindowText(s->hwndEdit, TEXT(""));
        ApplySearch(s, TEXT(""));
        SetSection(s, SEC_SEARCH);
        InvalidateRect(s->hwnd, NULL, FALSE);
    } else if (s->page == PAGE_ALL) {
        s->page = PAGE_HOME;
        SetSection(s, SEC_SEARCH);
        InvalidateRect(s->hwnd, NULL, FALSE);
    } else {
        HideMenu(s, false);
    }
}

bool HandleKey(SmState *s, WPARAM key)
{
    switch (key) {
    case VK_ESCAPE:
        HandleEscape(s);
        return true;
    case VK_TAB: {
        bool back = GetKeyState(VK_SHIFT) < 0;
        SmSection order[4];
        int count = 0;
        order[count++] = SEC_SEARCH;
        if (s->page == PAGE_HOME) order[count++] = SEC_PINNED;
        else if (s->page == PAGE_ALL) order[count++] = SEC_ALL;
        else order[count++] = SEC_RESULTS;
        order[count++] = SEC_FOOTER;
        int cur = 0;
        for (int i = 0; i < count; ++i)
            if (order[i] == s->section) cur = i;
        int next = back ? (cur + count - 1) % count : (cur + 1) % count;
        SetSection(s, order[next]);
        return true;
    }
    case VK_RETURN:
        ActivateSelection(s);
        return true;
    case VK_DOWN:
        if (s->section == SEC_SEARCH) {
            if (s->page == PAGE_HOME) {
                if (!s->pinned.empty()) { SetSection(s, SEC_PINNED); EnsureVisiblePinned(s); }
                else SetSection(s, SEC_FOOTER);
            }
            else if (s->page == PAGE_ALL) { s->selAll = FirstAppRow(s); SetSection(s, SEC_ALL); EnsureVisibleAll(s); }
            else { SetSection(s, SEC_RESULTS); EnsureVisibleSearch(s); }
        } else if (s->section == SEC_PINNED) {
            int next = s->selPinned + SM_GRID_COLS;
            if (next < (int)s->pinned.size()) s->selPinned = next;
            EnsureVisiblePinned(s);
        } else if (s->section == SEC_ALL) {
            s->selAll = StepAppRow(s, s->selAll, 1);
            EnsureVisibleAll(s);
        } else if (s->section == SEC_RESULTS) {
            if (s->selSearch + 1 < (int)s->searchHits.size()) ++s->selSearch;
            EnsureVisibleSearch(s);
        }
        InvalidateRect(s->hwnd, NULL, FALSE);
        return true;
    case VK_UP:
        if (s->section == SEC_PINNED) {
            int next = s->selPinned - SM_GRID_COLS;
            if (next >= 0) s->selPinned = next;
            else { SetSection(s, SEC_SEARCH); return true; }
            EnsureVisiblePinned(s);
        } else if (s->section == SEC_ALL) {
            int prev = StepAppRow(s, s->selAll, -1);
            if (prev == s->selAll) { SetSection(s, SEC_SEARCH); return true; }
            s->selAll = prev;
            EnsureVisibleAll(s);
        } else if (s->section == SEC_RESULTS) {
            if (s->selSearch > 0) --s->selSearch;
            else { SetSection(s, SEC_SEARCH); return true; }
            EnsureVisibleSearch(s);
        } else if (s->section == SEC_FOOTER) {
            if (s->page == PAGE_HOME) SetSection(s, SEC_PINNED);
            else if (s->page == PAGE_ALL) SetSection(s, SEC_ALL);
            else SetSection(s, SEC_RESULTS);
            return true;
        }
        InvalidateRect(s->hwnd, NULL, FALSE);
        return true;
    case VK_LEFT:
        if (s->section == SEC_PINNED) {
            if (s->selPinned > 0) --s->selPinned;
            EnsureVisiblePinned(s);
        } else if (s->section == SEC_FOOTER) {
            s->selFooter = 0;
        }
        InvalidateRect(s->hwnd, NULL, FALSE);
        return true;
    case VK_RIGHT:
        if (s->section == SEC_PINNED) {
            if (s->selPinned + 1 < (int)s->pinned.size()) ++s->selPinned;
            EnsureVisiblePinned(s);
        } else if (s->section == SEC_FOOTER) {
            s->selFooter = 1;
        }
        InvalidateRect(s->hwnd, NULL, FALSE);
        return true;
    }
    return false;
}

// ---------------------------------------------------------------------------
// window procedure
// ---------------------------------------------------------------------------

LRESULT CALLBACK EditProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp)
{
    SmState *s = g_sm;
    if (s && msg == WM_KEYDOWN) {
        if (wp == VK_RETURN || wp == VK_ESCAPE || wp == VK_DOWN || wp == VK_TAB) {
            HandleKey(s, wp);
            return 0;
        }
    }
    if (s && msg == WM_CHAR && (wp == VK_RETURN || wp == VK_ESCAPE || wp == VK_TAB))
        return 0; // keep the edit from beeping / inserting control chars
    return CallWindowProc(s ? s->editProc : DefWindowProc, hwnd, msg, wp, lp);
}

LRESULT CALLBACK StartMenuProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp)
{
    SmState *s = g_sm;
    if (!s)
        return DefWindowProc(hwnd, msg, wp, lp);

    UINT reloadMsg = MicpeReloadConfigMessage();
    if (reloadMsg && msg == reloadMsg) {
        s->theme = LoadTheme();
        if (!MicpeWin11StartMenuEnabled()) {
            HideMenu(s, false);
            return 0;
        }
        if (IsWindowVisible(hwnd)) {
            ReloadData(s);
            PlaceWindow(s);
            InvalidateRect(hwnd, NULL, FALSE);
        }
        return 0;
    }

    switch (msg) {
    case WM_CREATE: {
        s->hwnd = hwnd;
        RECT rc = {0};
        GetClientRect(hwnd, &rc);
        s->winW = rc.right;
        s->winH = rc.bottom;
        s->theme = LoadTheme();
        s->fontTitle = MakeFont(SY(20), FW_SEMIBOLD);
        s->fontBody = MakeFont(SY(16), FW_NORMAL);
        s->fontSmall = MakeFont(SY(13), FW_NORMAL);
        s->fontGroup = MakeFont(SY(16), FW_SEMIBOLD);
        s->hwndEdit = CreateWindowEx(0, TEXT("EDIT"), TEXT(""),
                                     WS_CHILD | WS_VISIBLE | ES_LEFT | ES_AUTOHSCROLL,
                                     0, 0, 10, 10, hwnd, NULL, GetModuleHandle(NULL), NULL);
        if (s->hwndEdit) {
            s->editProc = (WNDPROC)SetWindowLongPtr(s->hwndEdit, GWLP_WNDPROC, (LONG_PTR)EditProc);
            SendMessage(s->hwndEdit, WM_SETFONT, (WPARAM)s->fontBody, TRUE);
            // v0.7.1: Chinese search cue, same wording as Win11 zh-CN
            SendMessage(s->hwndEdit, EM_SETCUEBANNER, TRUE, (LPARAM)TEXT("搜索应用、设置和文档"));
        }
        return 0;
    }
    case WM_DESTROY:
        s->hwnd = NULL;
        s->hwndEdit = NULL;
        if (s->fontTitle) DeleteObject(s->fontTitle);
        if (s->fontBody) DeleteObject(s->fontBody);
        if (s->fontSmall) DeleteObject(s->fontSmall);
        if (s->fontGroup) DeleteObject(s->fontGroup);
        FreeEntryIcons(s->entries);
        FreeEntryIcons(s->settings);
        return 0;
    case WM_SIZE:
        s->winW = LOWORD(lp);
        s->winH = HIWORD(lp);
        return 0;
    case WM_ERASEBKGND:
        return 1;
    case WM_PAINT: {
        PAINTSTRUCT ps;
        HDC dc = BeginPaint(hwnd, &ps);
        if (s->winW <= 0 || s->winH <= 0) {
            EndPaint(hwnd, &ps);
            return 0;
        }
        HDC mem = CreateCompatibleDC(dc);
        HBITMAP bmp = CreateCompatibleBitmap(dc, s->winW, s->winH);
        HGDIOBJ oldBmp = SelectObject(mem, bmp);
        PaintWindow(mem, s);
        BitBlt(dc, 0, 0, s->winW, s->winH, mem, 0, 0, SRCCOPY);
        SelectObject(mem, oldBmp);
        DeleteObject(bmp);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
        return 0;
    }
    case WM_CTLCOLOREDIT: {
        HDC dc = (HDC)wp;
        SetTextColor(dc, s->theme.text);
        SetBkColor(dc, s->theme.searchBg);
        static HBRUSH editBrush = NULL;
        static COLORREF editBrushColor = 0;
        if (!editBrush || editBrushColor != s->theme.searchBg) {
            if (editBrush) DeleteObject(editBrush);
            editBrush = CreateSolidBrush(s->theme.searchBg);
            editBrushColor = s->theme.searchBg;
        }
        return (LRESULT)editBrush;
    }
    case WM_COMMAND:
        if (HIWORD(wp) == EN_CHANGE && (HWND)lp == s->hwndEdit) {
            TCHAR text[256] = TEXT("");
            GetWindowText(s->hwndEdit, text, COUNTOF(text));
            ApplySearch(s, text);
            if (s->section != SEC_SEARCH && s->section != SEC_RESULTS)
                s->section = SEC_SEARCH;
            InvalidateRect(hwnd, NULL, FALSE);
        }
        return 0;
    case WM_ACTIVATE:
        // The grace window covers the activation shuffle while a menu
        // surface above us tears down and foreground returns here.
        if (LOWORD(wp) == WA_INACTIVE && !s->menuOpen &&
            GetTickCount() - s->menuCloseTick > 200)
            HideMenu(s, true);
        return 0;
    case WM_KEYDOWN:
        if (HandleKey(s, wp))
            return 0;
        break;
    case WM_CHAR:
        // Typing anywhere in the menu feeds the search box.
        if (wp >= 32 && s->hwndEdit) {
            SetSection(s, SEC_SEARCH);
            SendMessage(s->hwndEdit, WM_CHAR, wp, lp);
            return 0;
        }
        break;
    case WM_MOUSEMOVE: {
        TRACKMOUSEEVENT tme = {sizeof(tme), TME_LEAVE, hwnd, 0};
        TrackMouseEvent(&tme);
        POINT pt = {(short)LOWORD(lp), (short)HIWORD(lp)};
        int hp = s->page == PAGE_HOME ? HitPinned(s, pt) : -1;
        int hr = s->page == PAGE_HOME ? HitRecent(s, pt) : -1;
        int ha = s->page == PAGE_ALL ? HitAll(s, pt) : -1;
        int hs = s->page == PAGE_SEARCH ? HitSearch(s, pt) : -1;
        int hf = HitFooter(s, pt);
        if (hp != s->hoverPinned || hr != s->hoverRecent || ha != s->hoverAll ||
            hs != s->hoverSearch || hf != s->hoverFooter) {
            s->hoverPinned = hp;
            s->hoverRecent = hr;
            s->hoverAll = ha;
            s->hoverSearch = hs;
            s->hoverFooter = hf;
            InvalidateRect(hwnd, NULL, FALSE);
        }
        return 0;
    }
    case WM_MOUSELEAVE:
        s->hoverPinned = s->hoverAll = s->hoverSearch = s->hoverRecent = s->hoverFooter = -1;
        InvalidateRect(hwnd, NULL, FALSE);
        return 0;
    case WM_MOUSEWHEEL: {
        int delta = GET_WHEEL_DELTA_WPARAM(wp);
        int step = SY(36) * (delta > 0 ? -1 : 1);
        if (s->page == PAGE_HOME) {
            RECT area = PinnedAreaRect(s);
            s->scrollPinned = ClampScroll(s->scrollPinned + step, PinnedContentH(s), area.bottom - area.top);
        } else if (s->page == PAGE_ALL) {
            int viewH = FooterTop(s) - SY(8) - SY(SM_ALL_LIST_Y);
            s->scrollAll = ClampScroll(s->scrollAll + step, AllContentH(s), viewH);
        } else {
            int viewH = FooterTop(s) - SY(8) - SY(SM_HEADER_Y);
            s->scrollSearch = ClampScroll(s->scrollSearch + step, SearchContentH(s), viewH);
        }
        InvalidateRect(hwnd, NULL, FALSE);
        return 0;
    }
    case WM_LBUTTONDOWN: {
        POINT pt = {(short)LOWORD(lp), (short)HIWORD(lp)};
        int hf = HitFooter(s, pt);
        if (hf == 0) {
            MicpeLaunchSettings(hwnd, NULL);
            HideMenu(s, false);
            return 0;
        }
        if (hf == 1) {
            ShowPowerMenu(s);
            return 0;
        }
        if (hf == 2) {
            s->page = PAGE_ALL;
            s->selAll = FirstAppRow(s);
            s->scrollAll = 0;
            InvalidateRect(hwnd, NULL, FALSE);
            return 0;
        }
        if (hf == 3) {
            s->page = PAGE_HOME;
            InvalidateRect(hwnd, NULL, FALSE);
            return 0;
        }
        if (s->page == PAGE_HOME) {
            int hp = HitPinned(s, pt);
            if (hp >= 0) {
                LaunchEntry(s, s->entries[s->pinned[hp]]);
                return 0;
            }
            int hr = HitRecent(s, pt);
            if (hr >= 0 && s->recentEntries[hr] >= 0) {
                LaunchEntry(s, s->entries[s->recentEntries[hr]]);
                return 0;
            }
        } else if (s->page == PAGE_ALL) {
            int ha = HitAll(s, pt);
            if (ha >= 0) {
                LaunchEntry(s, s->entries[s->allRows[ha].entry]);
                return 0;
            }
        } else {
            int hs = HitSearch(s, pt);
            if (hs >= 0) {
                LaunchHit(s, s->searchHits[hs]);
                return 0;
            }
        }
        // Click on empty menu space: hand focus back to the search box.
        SetSection(s, SEC_SEARCH);
        return 0;
    }
    case WM_RBUTTONDOWN: {
        POINT pt = {(short)LOWORD(lp), (short)HIWORD(lp)};
        POINT screenPt = pt;
        ClientToScreen(hwnd, &screenPt);
        int entryIdx = -1;
        if (s->page == PAGE_HOME) {
            int hp = HitPinned(s, pt);
            if (hp >= 0) entryIdx = s->pinned[hp];
            else {
                int hr = HitRecent(s, pt);
                if (hr >= 0) entryIdx = s->recentEntries[hr];
            }
        } else if (s->page == PAGE_ALL) {
            int ha = HitAll(s, pt);
            if (ha >= 0) entryIdx = s->allRows[ha].entry;
        } else {
            int hs = HitSearch(s, pt);
            if (hs >= 0 && s->searchHits[hs] >= 0) entryIdx = s->searchHits[hs];
        }
        if (entryIdx >= 0)
            ShowEntryMenu(s, entryIdx, screenPt);
        return 0;
    }
    }
    return DefWindowProc(hwnd, msg, wp, lp);
}

bool EnsureWindow(HWND hwndBar)
{
    if (!g_sm) {
        g_sm = new SmState();
    }
    g_sm->hwndBar = hwndBar;
    if (g_sm->hwnd && IsWindow(g_sm->hwnd))
        return true;
    WNDCLASS wc = {0};
    wc.lpfnWndProc = StartMenuProc;
    wc.hInstance = GetModuleHandle(NULL);
    wc.hCursor = LoadCursor(NULL, IDC_ARROW);
    wc.lpszClassName = MICPE_STARTMENU_CLASS;
    RegisterClass(&wc); // harmless when already registered
    HWND hwnd = CreateWindowEx(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, MICPE_STARTMENU_CLASS,
                               TEXT(""), WS_POPUP, 0, 0, SX(SM_WIN_W), SY(SM_WIN_H_MIN),
                               hwndBar, NULL, GetModuleHandle(NULL), NULL);
    if (!hwnd) {
        SmLog(TEXT("window creation failed err=%lu; falling back to classic"), GetLastError());
        return false;
    }
    g_sm->hwnd = hwnd;
    return true;
}

} // namespace

BOOL MicpeWin11StartMenuEnabled()
{
    return JCFG2_DEF("JS_STARTMENU", "style", TEXT("win11")).ToString().compare(TEXT("classic")) != 0;
}

BOOL MicpeToggleWin11StartMenu(HWND hwndBar)
{
    if (!EnsureWindow(hwndBar))
        return FALSE;
    SmState *s = g_sm;
    if (IsWindowVisible(s->hwnd)) {
        HideMenu(s, false);
        return TRUE;
    }
    // The click that just closed us through activation loss is the same
    // start-button click now toggling: stay closed.
    if (s->hideTick && GetTickCount() - s->hideTick < 300) {
        s->hideTick = 0;
        return TRUE;
    }
    ShowMenu(s);
    return TRUE;
}

BOOL MicpeWin11StartMenuVisible()
{
    return g_sm && g_sm->hwnd && IsWindowVisible(g_sm->hwnd);
}

void MicpeHideWin11StartMenu()
{
    if (g_sm)
        HideMenu(g_sm, false);
}
