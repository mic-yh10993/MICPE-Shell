// SPDX-License-Identifier: GPL-3.0-or-later
// MICPE-Shell Win11 start menu window; see win11startmenu.h.
//
// Behaviour basis (Win11 start menu, adapted to the PE/SYSTEM session):
// a 640px layered popup above the taskbar with a search box on top, a
// home page of user sections (each section is a title row plus a
// 6-column app grid; titles rename inline, sections are created and
// deleted from the UI, apps move by drag or by the "固定到分区"
// context submenu), a pinyin-grouped all-apps page, and a footer with
// the session identity and a power button whose secondary menu carries
// only the actions that exist in PE (shutdown / restart via wpeutil).
// Settings is reached through the pinned 设置 app, all-apps and search;
// the footer carries no settings button. There is no recent-apps
// block: RAMOS loses %TEMP% on reboot, so the home page is search +
// sections + the all-apps entry only (launches are still appended to
// %TEMP%\micpe-recent.txt for diagnostics, never rendered).
//
// v0.7.8: this window is also the shell's only search surface. The
// taskbar search button and the classic menu's search entry route
// here (MicpeOpenWin11Search); the former standalone search panel
// is retired. Search runs two lanes over one matcher (substring /
// pinyin-initial / fuzzy / wildcard, scored): the app index (the
// enumerated entries plus the settings pages) answers instantly,
// and a parallel file traversal (work-queue directory walk in the
// spirit of seeyebe's snub/rq/fq, MIT — algorithm reimplemented
// here, no code copied; see the file-search section below) streams
// file hits in underneath. Icons are direct-read (the target's own
// icon resource via MicpeDirectResourceIcon, .ico targets via
// the MicpeIcoFileIcon self-parse, cached; settings entries take
// the built-in Fluent gear), never the SHGetFileInfo chain that
// returned generic placeholders in PE.
//
// Layout constants below are 96-dpi logical pixels; every coordinate is
// scaled through DPI_SX/DPI_SY at use time. CI screenshot checks key off
// these formulas:
//   window        W=640, H=clamp(workAreaH*3/4, 560, 720), gap 12 above
//                 the taskbar top edge; x centred on the work area when
//                 JS_TASKBAR.alignment=center, else workArea.left+12
//   search box    (24, 24, 592, 32)
//   home header   y=72 h=28; "全部应用 >" button w=112 at the
//                 right edge (sections are created from the
//                 right-click menus on section titles and on the
//                 blank section area, not from a header button)
//   sections      scroll area top y=104 to footer-12; per section a
//                 title row h=28 (name left; rename via title click,
//                 F2 or the title right-click menu — no pencil
//                 button), then a 6-column grid, cell 98x88,
//                 icon 32 centred at cell top+8, name two lines under
//                 the icon; an empty section shows one hint row h=48;
//                 section blocks are separated by a 12px gap
//   footer        h=64 at the window bottom; avatar d=32 at x=24,
//                 power 40x40 at x=W-24-40 vertically centred; no
//                 settings button in the footer
//   all-apps      back row y=72 h=32, list top y=112, group header
//                 h=28, app row h=36, icon 24
//   search list   top y=72, row h=40, icon 24
//   scrollbar     w=6 at x=W-12
//
// Incremental repaint + hit-position search ranking: design
// reference everettjf/PocketNT shell/start.cpp (GPL-3.0,
// evaluated 2027-01-01) — scroll redraws only the newly
// exposed area and search hits sort by match position.
// Reimplemented here for this window; no PocketNT code copied.

#include <precomp.h>
#include "win11startmenu.h"
#include "win11menu.h"
#include "draw.h"
#include "micpe_components.h"
#include "power_mask.h"
#include "../resource.h"
#pragma comment(lib, "msimg32.lib") // AlphaBlend (power glyph mask)
#include <shlobj.h>
#include <process.h> // _beginthreadex (file-search workers)
#include <vector>
#include <string>
#include <deque>
#include <map>
#include <algorithm>
#include <time.h>
#include <math.h>

#define MICPE_STARTMENU_CLASS TEXT("MicpeStartMenu")
// Posted by the file-search workers when a generation finishes;
// wParam carries the generation so stale results are dropped.
#define WM_SM_FILESEARCH_DONE (WM_APP + 43)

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
#define SM_SECTION_TITLE_H 28
#define SM_SECTION_GAP  12
#define SM_EMPTY_HINT_H 48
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
#define SM_ID_UNPIN       0x7003
#define SM_ID_POWER_SHUTDOWN 0x7011
#define SM_ID_POWER_REBOOT   0x7012
// "固定到分区" submenu: one id per section index.
#define SM_ID_PINSEC_FIRST 0x7100
#define SM_ID_PINSEC_LAST  0x71FF
// Section-title menu.
#define SM_ID_SEC_RENAME  0x7201
#define SM_ID_SEC_DELETE  0x7202
#define SM_ID_SEC_ADD     0x7203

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
    t.bg = MicpeBlendColor(barBg, barText, t.dark ? 4 : 0);
    t.text = barText;
    t.footerBg = MicpeBlendColor(t.bg, barText, 6);
    t.border = MicpeBlendColor(t.bg, barText, 14);
    t.hover = MicpeBlendColor(t.bg, t.accent, 14);
    t.pressed = MicpeBlendColor(t.bg, t.accent, 24);
    t.textDim = MicpeBlendColor(barText, t.bg, 45);
    t.searchBg = MicpeBlendColor(t.bg, barText, t.dark ? 10 : 4);
    // Foreground for accent-filled surfaces (the avatar disc):
    // black or white, whichever contrasts the accent luminance.
    // v0.7.13: the old barText choice put near-white text on a
    // light accent in the dark theme (barText is near-white
    // there), so the pick is now purely accent-driven.
    int lum = (GetRValue(t.accent) * 299 + GetGValue(t.accent) * 587 +
               GetBValue(t.accent) * 114) / 1000;
    t.onAccent = lum > 150 ? RGB(0, 0, 0) : RGB(255, 255, 255);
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

// Pinyin initial of one character. GB2312 level-1 hanzi are
// ordered by pinyin inside the encoding, so the CP936 code of the
// character maps to its initial through the boundary table below.
// Level-2 hanzi (radical order), digits and symbols return '#'
// for grouping; the search matcher uses the same table per
// character to build a name's initial sequence.
TCHAR PinyinInitialOfChar(WCHAR wc)
{
    if ((wc >= TEXT('A') && wc <= TEXT('Z')) || (wc >= TEXT('a') && wc <= TEXT('z')))
        return (TCHAR)toupper(wc);
    char mb[4] = {0};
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

TCHAR PinyinInitial(LPCTSTR name)
{
    if (!name || !*name)
        return TEXT('#');
    return PinyinInitialOfChar((WCHAR)name[0]);
}

// Dead-link criterion: a shortcut whose filesystem target is
// absent from this image is dead; PIDL targets carry no
// filesystem path and are kept. The menu only hides dead
// entries; deleting files is not the shell's business (PECMD
// rebuilds the shortcut set at boot).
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

// Draw an entry icon onto the layered start-menu canvas.
// DrawIconEx DI_NORMAL mask-blits DDB icons, which destroys
// the alpha channel on the layered DC (the converted stock
// gear rendered as a black square, v0.7.10 CI). Rendering
// the icon into a zeroed DIBSection first and AlphaBlending
// composites every icon kind correctly.
void DrawEntryIcon(HDC dc, int x, int y, HICON icon, int size)
{
    if (!icon || size <= 0)
        return;
    HDC mem = CreateCompatibleDC(dc);
    if (!mem) {
        DrawIconEx(dc, x, y, icon, size, size, 0, NULL, DI_NORMAL);
        return;
    }
    BITMAPINFO bmi;
    ZeroMemory(&bmi, sizeof(bmi));
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = size;
    bmi.bmiHeader.biHeight = -size;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    void *bits = NULL;
    HBITMAP dib = CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!dib || !bits) {
        if (dib) DeleteObject(dib);
        DeleteDC(mem);
        DrawIconEx(dc, x, y, icon, size, size, 0, NULL, DI_NORMAL);
        return;
    }
    HGDIOBJ old = SelectObject(mem, dib);
    // Black/white alpha solve: DDB icons mask-blit (their
    // render carries no alpha), alpha icons blend; solving
    // from two opaque renders handles both. A single render
    // over transparent black leaves DDB icons at alpha 0
    // (invisible after AlphaBlend).
    DWORD *px = (DWORD *)bits;
    int count = size * size;
    for (int i = 0; i < count; ++i) px[i] = 0xFF000000;
    DrawIconEx(mem, 0, 0, icon, size, size, 0, NULL, DI_NORMAL);
    std::vector<DWORD> black(px, px + count);
    for (int i = 0; i < count; ++i) px[i] = 0xFFFFFFFF;
    DrawIconEx(mem, 0, 0, icon, size, size, 0, NULL, DI_NORMAL);
    for (int i = 0; i < count; ++i) {
        DWORD bpx = black[i], wpx = px[i];
        int bB = (int)(bpx & 0xFF), bG = (int)((bpx >> 8) & 0xFF), bR = (int)((bpx >> 16) & 0xFF);
        int wB = (int)(wpx & 0xFF), wG = (int)((wpx >> 8) & 0xFF), wR = (int)((wpx >> 16) & 0xFF);
        int a = 255 - ((wR - bR) + (wG - bG) + (wB - bB)) / 3;
        if (a < 0) a = 0;
        if (a > 255) a = 255;
        px[i] = ((DWORD)a << 24) | (bpx & 0x00FFFFFF);
    }
    BLENDFUNCTION blend;
    blend.BlendOp = AC_SRC_OVER;
    blend.BlendFlags = 0;
    blend.SourceConstantAlpha = 255;
    blend.AlphaFormat = AC_SRC_ALPHA;
    AlphaBlend(dc, x, y, size, size, mem, 0, 0, size, size, blend);
    SelectObject(mem, old);
    DeleteObject(dib);
    DeleteDC(mem);
}

// An icon counts as usable only when it carries visible pixels; the PE
// system icon chain can hand back fully transparent or blank-white
// icons, which must not reach the screen. v0.7.13: visibility is
// judged against the menu shade - on the dark menu near-black
// artwork is the invisible kind and near-white counts as ink, on
// the light menu the reverse (the old check was written for the
// light menu only, so black glyphs passed on the dark menu and
// white glyphs were rejected there).
bool IconHasVisiblePixels(HICON icon)
{
    bool darkMenu = THEME_DARK() != FALSE;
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
                bool anyContrast = false;
                int ink = 0;
                for (size_t i = 0; i < pixels.size(); ++i) {
                    DWORD px = pixels[i];
                    BYTE r = (BYTE)(px >> 16), g = (BYTE)(px >> 8), b = (BYTE)px;
                    if ((px >> 24) >= 16) {
                        anyAlpha = true;
                        // v0.7.6: count real ink; one stray alpha
                        // pixel in an otherwise blank PE icon must
                        // not pass. Ink is shade-relative: not
                        // near-white on the light menu, not
                        // near-black on the dark menu.
                        bool isInk = darkMenu
                            ? (r > 32 || g > 32 || b > 32)
                            : (r < 242 || g < 242 || b < 242);
                        if (isInk)
                            ++ink;
                    }
                    if (darkMenu ? ((px & 0x00FFFFFF) != 0x00000000)
                                 : ((px & 0x00FFFFFF) != 0x00FFFFFF))
                        anyContrast = true;
                }
                int inkNeed = (int)pixels.size() / 50;
                if (inkNeed < 6) inkNeed = 6;
                if (anyAlpha && ink < inkNeed)
                    anyAlpha = false;
                // 32bpp icons: need alpha pixels. Icons without an
                // alpha channel report alpha 0 everywhere; then the
                // colour content decides (blank white on the light
                // menu / blank black on the dark menu is rejected).
                visible = anyAlpha || anyContrast;
                if (!anyAlpha && anyContrast) {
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

// v0.7.8 icon chain (direct read + cache): an entry's icon comes
// from the target's own icon resource (MicpeDirectResourceIcon on
// the .lnk icon location, else on the resolved target; .ico
// targets through the MicpeIcoFileIcon self-parse), pixel-checked
// against the menu shade so a blank or shade-invisible extraction
// never reaches the screen; results are cached per
// (path, index, size, shade) for the process lifetime. The
// SHGetFileInfo chain is gone from this surface: in PE it handed
// back generic placeholders (the v0.7.7 field report: the old
// standalone search showed generic icons everywhere). Settings
// entries take the built-in Fluent gear; the File Explorer entry
// keeps the shared system-known icon (MicpeSystemKnownIcon, itself
// a direct read) ahead of the built-in folder.
// Anything unresolvable falls back to the built-in icon for the
// entry type. MICPE_ICON_FORCE_FALLBACK=1 still forces the
// built-in route everywhere (CI evidence switch).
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

// Direct-read icon cache: prototypes live for the process; callers
// receive owned copies (CopyImage) so entry teardown stays simple.
std::map<String, HICON> &DirectIconCache()
{
    static std::map<String, HICON> cache;
    return cache;
}

// Extract icon `index` from `path` at `size` px by reading the
// file's own icon resources. Returns an owned HICON or NULL when
// the file carries no usable icon (missing file, no icon
// resource, or a blank extraction). Failures are cached too (as
// NULL) so a broken target is probed once per size.
HICON DirectReadIcon(LPCTSTR path, int index, int size)
{
    if (!path || !*path || size <= 0)
        return NULL;
    TCHAR keyBuf[MAX_PATH + 32];
    // The visible-pixels verdict is shade-relative (v0.7.13), so
    // the cache key carries the menu shade: an icon rejected as
    // near-white on the light menu must be re-judged, not served
    // the cached rejection, after a switch to the dark menu.
    _sntprintf(keyBuf, COUNTOF(keyBuf), TEXT("%s|%d|%d|%d"), path, index, size,
               THEME_DARK() != FALSE ? 1 : 0);
    String key(keyBuf);
    std::map<String, HICON> &cache = DirectIconCache();
    std::map<String, HICON>::iterator it = cache.find(key);
    if (it != cache.end()) {
        if (!it->second)
            return NULL;
        return (HICON)CopyImage(it->second, IMAGE_ICON, size, size, 0);
    }
    // v0.7.13: direct resource read (its own cache + pixel check
    // inside MicpeDirectResourceIcon), .ico targets through the
    // self-parse; PrivateExtractIcons is retired. The shade
    // check below is this surface's own verdict on top.
    size_t pathLen = _tcslen(path);
    bool isIco = pathLen > 4 && _tcsicmp(path + pathLen - 4, TEXT(".ico")) == 0;
    HICON icon = isIco ? MicpeIcoFileIcon(path, size)
                       : MicpeDirectResourceIcon(path, index, size);
    if (!icon || !IconHasVisiblePixels(icon)) {
        if (icon)
            DestroyIcon(icon);
        // v0.7.16: no negative caching (see micpe_components):
        // a target missing at first scan must not stay unknown
        // for the whole session.
        return NULL;
    }
    cache[key] = icon;
    return (HICON)CopyImage(icon, IMAGE_ICON, size, size, 0);
}

// The .lnk's own icon location (path + index), when it carries
// one. Returns an empty string when the shortcut leaves its icon
// to the target.
String ResolveLinkIconLocation(LPCTSTR linkPath, int *indexOut)
{
    String out;
    if (indexOut)
        *indexOut = 0;
    IShellLink *link = NULL;
    if (FAILED(CoCreateInstance(CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER,
                                IID_IShellLink, (void **)&link)) || !link)
        return out;
    IPersistFile *persist = NULL;
    if (SUCCEEDED(link->QueryInterface(IID_IPersistFile, (void **)&persist)) && persist) {
        if (SUCCEEDED(persist->Load(linkPath, STGM_READ))) {
            TCHAR iconPath[MAX_PATH] = TEXT("");
            int iconIndex = 0;
            if (SUCCEEDED(link->GetIconLocation(iconPath, MAX_PATH, &iconIndex)) && iconPath[0]) {
                TCHAR expanded[MAX_PATH];
                DWORD len = ExpandEnvironmentStrings(iconPath, expanded, MAX_PATH);
                out = (len > 0 && len <= MAX_PATH) ? expanded : iconPath;
                if (indexOut)
                    *indexOut = iconIndex;
            }
        }
        persist->Release();
    }
    link->Release();
    return out;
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

// Built-in icon for a filesystem path (folder or by extension);
// the fallback when direct read yields nothing usable.
HICON BuiltinIconForPath(LPCTSTR path, int size)
{
    int resId = IDI_MICPE_FILE;
    DWORD attrs = path ? GetFileAttributes(path) : INVALID_FILE_ATTRIBUTES;
    if (attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY)) {
        resId = IDI_MICPE_FOLDER;
    } else if (path) {
        String low(path);
        for (size_t i = 0; i < low.size(); ++i)
            low[i] = (TCHAR)_totlower(low[i]);
        size_t dot = low.rfind(TEXT('.'));
        size_t slash = low.rfind(TEXT('\\'));
        String ext = (dot == String::npos || (slash != String::npos && dot < slash))
                         ? String() : low.substr(dot + 1);
        if (ext == TEXT("jpg") || ext == TEXT("jpeg") || ext == TEXT("png") || ext == TEXT("bmp") ||
            ext == TEXT("gif") || ext == TEXT("webp") || ext == TEXT("tif") || ext == TEXT("tiff"))
            resId = IDI_MICPE_IMAGE;
        else if (ext == TEXT("txt") || ext == TEXT("md") || ext == TEXT("log") || ext == TEXT("ini") || ext == TEXT("rtf") ||
                 ext == TEXT("doc") || ext == TEXT("docx") || ext == TEXT("xls") || ext == TEXT("xlsx") ||
                 ext == TEXT("ppt") || ext == TEXT("pptx") || ext == TEXT("pdf") || ext == TEXT("odt"))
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
    }
    HICON icon = (HICON)LoadImage(GetModuleHandle(NULL), MAKEINTRESOURCE(resId),
                                  IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
    return icon ? icon : BuiltinAppIcon(size);
}

HICON BuiltinIconForEntry(const SmEntry &entry, int size)
{
    if (entry.pidl) {
        HICON icon = (HICON)LoadImage(GetModuleHandle(NULL),
                                      MAKEINTRESOURCE(IDI_MICPE_COMPUTER),
                                      IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
        return icon ? icon : BuiltinAppIcon(size);
    }
    if (!entry.linkPath.empty()) {
        String target = ResolveLinkTargetPath(entry.linkPath.c_str());
        if (!target.empty()) {
            size_t slash = target.rfind(TEXT('\\'));
            String fileName = slash == String::npos ? target : target.substr(slash + 1);
            // The File Explorer entry falls back to the built-in
            // folder icon, the closest built-in to the File
            // Explorer app icon; Settings to the built-in gear.
            TCHAR selfPath[MAX_PATH] = TEXT("");
            GetModuleFileName(NULL, selfPath, MAX_PATH);
            if (_tcsicmp(fileName.c_str(), TEXT("MICPE-Explorer.exe")) == 0 ||
                (selfPath[0] && _tcsicmp(target.c_str(), selfPath) == 0)) {
                HICON icon = (HICON)LoadImage(GetModuleHandle(NULL),
                                              MAKEINTRESOURCE(IDI_MICPE_FOLDER),
                                              IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
                return icon ? icon : BuiltinAppIcon(size);
            }
            if (_tcsicmp(fileName.c_str(), MICPE_EXE_SETTINGS) == 0) {
                HICON icon = (HICON)LoadImage(GetModuleHandle(NULL),
                                              MAKEINTRESOURCE(IDI_MICPE_SETTINGS),
                                              IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
                return icon ? icon : BuiltinAppIcon(size);
            }
            return BuiltinIconForPath(target.c_str(), size);
        }
        return BuiltinIconForPath(entry.linkPath.c_str(), size);
    }
    return BuiltinAppIcon(size);
}

// v0.7.4: entries whose target is the Settings component or File
// Explorer (MICPE-Explorer.exe, or the core exe itself — the
// 文件资源管理器 seed target) take the shared system-known icon
// ahead of the generic chain; their own exe icons are generic.
// The target comes from IShellLink::GetPath for .lnk entries
// (ResolveLinkTargetPath) or from the PIDL path for namespace
// entries. Returns TEXT("settings") / TEXT("explorer") or NULL.
LPCTSTR KnownIconNameForEntry(const SmEntry &entry)
{
    // v0.7.10: the This PC entry is a PIDL (CSIDL_DRIVES) whose
    // SHGetPathFromIDList comes back empty, so identity comes
    // from the PIDL itself; a link literally named 此电脑 is
    // the same place. Both take the imageres -109 artwork
    // through MicpeSystemKnownIcon("thispc") instead of the
    // built-in computer icon.
    if (entry.pidl)
        return TEXT("thispc");
    if (_tcscmp(entry.name.c_str(), TEXT("此电脑")) == 0)
        return TEXT("thispc");
    String target;
    if (!entry.linkPath.empty()) {
        target = ResolveLinkTargetPath(entry.linkPath.c_str());
    }
    if (target.empty())
        return NULL;
    size_t slash = target.rfind(TEXT('\\'));
    size_t fslash = target.rfind(TEXT('/'));
    if (fslash != String::npos && (slash == String::npos || fslash > slash))
        slash = fslash;
    String fileName = slash == String::npos ? target : target.substr(slash + 1);
    if (_tcsicmp(fileName.c_str(), MICPE_EXE_SETTINGS) == 0)
        return TEXT("settings");
    TCHAR selfPath[MAX_PATH] = TEXT("");
    GetModuleFileName(NULL, selfPath, MAX_PATH);
    if (_tcsicmp(fileName.c_str(), TEXT("MICPE-Explorer.exe")) == 0 ||
        (selfPath[0] && _tcsicmp(target.c_str(), selfPath) == 0))
        return TEXT("explorer");
    LPCTSTR selfName = _tcsrchr(selfPath, TEXT('\\'));
    selfName = selfName ? selfName + 1 : selfPath;
    if (selfName[0] && _tcsicmp(fileName.c_str(), selfName) == 0)
        return TEXT("explorer");
    return NULL;
}

// Settings entries share one icon: the built-in Fluent gear
// (IDI_MICPE_SETTINGS, resource 320) — settings is our own
// surface, so its icon is built-in by rule (v0.7.8), with the old
// IDI_CONFIG gear and the generic built-in app icon as further
// resorts. The returned prototype is copied per entry by the
// caller.
HICON LoadSettingsPrototypeIcon(int size)
{
    SmLog(TEXT("icon startmenu:settings source=builtin"));
    // Retry once: LoadImage can fail transiently during the
    // bulk entry-icon load, and falling through to IDI_CONFIG
    // shows a document icon for Settings (v0.7.10 CI).
    HICON icon = NULL;
    for (int attempt = 0; attempt < 4; ++attempt) {
        icon = (HICON)LoadImage(GetModuleHandle(NULL), MAKEINTRESOURCE(IDI_MICPE_SETTINGS),
                                IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
        if (icon && IconHasVisiblePixels(icon))
            return icon;
        if (icon)
            DestroyIcon(icon);
        icon = NULL;
        if (attempt < 3)
            Sleep(10);
    }
    // IDI_CONFIG is a near-white gear: invisible on the light
    // menu, so it only counts when it passes the same visible
    // check (v0.7.10 CI: unchecked, it left the pinned
    // Settings cell blank-looking).
    icon = (HICON)LoadImage(GetModuleHandle(NULL), MAKEINTRESOURCE(IDI_CONFIG),
                            IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
    if (icon && IconHasVisiblePixels(icon))
        return icon;
    if (icon)
        DestroyIcon(icon);
    return BuiltinAppIcon(size);
}

HICON LoadEntryIcon(const SmEntry &entry, int size, bool /*large*/)
{
    LPCTSTR knownName = KnownIconNameForEntry(entry);
    // v0.7.13: Settings entries take the built-in Fluent gear
    // directly - the same gear as the taskbar pin and the
    // running window. The stock/system gear routes are retired,
    // so there is no system chain to consult first.
    if (knownName && _tcscmp(knownName, TEXT("settings")) == 0) {
        SmLog(TEXT("icon startmenu:%s source=builtin-settings"), entry.name.c_str());
        return LoadSettingsPrototypeIcon(size);
    }
    if (!IconForceFallback()) {
        // v0.7.10: This PC takes the imageres -109 artwork
        // (direct read inside MicpeSystemKnownIcon); the
        // built-in computer icon below is only the fallback
        // when the direct read fails.
        if (knownName && _tcscmp(knownName, TEXT("thispc")) == 0) {
            HICON known = MicpeSystemKnownIcon(knownName, size);
            if (known) {
                SmLog(TEXT("icon startmenu:%s source=system-known"), entry.name.c_str());
                return known;
            }
        }
        // File Explorer keeps the shared system-known icon (a
        // registry/imageres direct read inside
        // MicpeSystemKnownIcon); MICPE-Explorer.exe carries no
        // meaningful icon resource of its own.
        if (knownName && _tcscmp(knownName, TEXT("explorer")) == 0) {
            HICON known = MicpeSystemKnownIcon(knownName, size);
            if (known) {
                SmLog(TEXT("icon startmenu:%s source=system-known"), entry.name.c_str());
                return known;
            }
        }
        // Direct read: the shortcut's icon location first, then
        // the resolved target's own icon resource.
        if (!entry.linkPath.empty()) {
            int iconIndex = 0;
            String iconLoc = ResolveLinkIconLocation(entry.linkPath.c_str(), &iconIndex);
            if (!iconLoc.empty()) {
                HICON icon = DirectReadIcon(iconLoc.c_str(), iconIndex, size);
                if (icon) {
                    SmLog(TEXT("icon startmenu:%s source=direct"), entry.name.c_str());
                    return icon;
                }
            }
            String target = ResolveLinkTargetPath(entry.linkPath.c_str());
            if (!target.empty()) {
                HICON icon = DirectReadIcon(target.c_str(), 0, size);
                if (icon) {
                    SmLog(TEXT("icon startmenu:%s source=direct"), entry.name.c_str());
                    return icon;
                }
            }
        }
    }
    SmLog(TEXT("icon startmenu:%s source=builtin"), entry.name.c_str());
    return BuiltinIconForEntry(entry, size);
}


// ---------------------------------------------------------------------------
// enumeration: the start-menu folders (start-menu root + Programs,
// user and common), deduplicated by display name, user layer
// first. v0.7.8: PECMD creates these shortcuts at boot; the shell
// only reads them (it no longer seeds shortcuts itself).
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
// section persistence: JS_STARTMENU.sections is the source of truth:
//   "sections": [ { "name": "分区名", "apps": ["应用名", ...] }, ... ]
// JS_STARTMENU.pinned stays as a compatibility field holding the
// flattened section apps in order, rewritten on every save so older
// builds still see the same pinned set. Migration: when sections is
// absent, not an array, or holds no section object, the legacy pinned
// array becomes the single default section "固定" (kDefaultPinned when
// pinned is missing/empty, matching the pre-section behaviour); the
// migration is logged and persisted immediately by the caller.
// jcfg has no save API, so the write path re-reads the themes file,
// sets both keys on the parsed object and serialises it back as
// UTF-8; the in-memory g_JCfg is updated to match.
// ---------------------------------------------------------------------------

const LPCTSTR kDefaultPinned[] = {
    TEXT("记事本"), TEXT("命令提示符"), TEXT("任务管理器"),
    TEXT("文件资源管理器"), TEXT("此电脑"), TEXT("注册表编辑器"),
    TEXT("画图"), TEXT("Windows PowerShell"), TEXT("设置"),
};

const LPCTSTR kDefaultSectionName = TEXT("固定");

struct SmSectionData {
    String name;
    std::vector<String> apps; // app display names, in grid order
};

// Legacy pinned read, used only for migration.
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

bool NameInNames(const std::vector<String> &names, LPCTSTR name)
{
    for (size_t i = 0; i < names.size(); ++i) {
        if (_tcsicmp(names[i].c_str(), name) == 0)
            return true;
    }
    return false;
}

// Reads sections from the live config. Sets *migrated when the legacy
// pinned list had to be converted (caller persists + logs). App names
// are deduplicated across sections, first occurrence wins; section
// names fall back to "分区" when missing/empty so every title row has
// text. A present-but-empty sections array migrates like an absent
// one; a sections array with at least one section object is
// authoritative even when every apps list is empty (the user really
// unpinned everything; defaults must not resurrect).
std::vector<SmSectionData> ReadSections(bool *migrated)
{
    if (migrated)
        *migrated = false;
    std::vector<SmSectionData> sections;
    Value v = JCFG2("JS_STARTMENU", "sections");
    if (v.GetType() == ArrayVal) {
        Array arr = v.ToArray();
        std::vector<String> seen;
        for (size_t i = 0; i < arr.size(); ++i) {
            if (arr[i].GetType() != ObjectVal)
                continue;
            Object obj = arr[i].ToObject();
            SmSectionData sec;
            if (obj.HasKey(TEXT("name")) && obj[TEXT("name")].GetType() == StringVal)
                sec.name = String(obj[TEXT("name")].ToString().c_str());
            if (sec.name.empty())
                sec.name = TEXT("分区");
            if (obj.HasKey(TEXT("apps")) && obj[TEXT("apps")].GetType() == ArrayVal) {
                Array apps = obj[TEXT("apps")].ToArray();
                for (size_t j = 0; j < apps.size(); ++j) {
                    if (apps[j].GetType() != StringVal || apps[j].ToString().empty())
                        continue;
                    String app(apps[j].ToString().c_str());
                    if (NameInNames(seen, app.c_str()))
                        continue;
                    seen.push_back(app);
                    sec.apps.push_back(app);
                }
            }
            sections.push_back(sec);
        }
    }
    if (sections.empty()) {
        SmSectionData sec;
        sec.name = kDefaultSectionName;
        sec.apps = ReadPinnedNames();
        sections.push_back(sec);
        if (migrated)
            *migrated = true;
    }
    return sections;
}

std::vector<String> FlattenSections(const std::vector<SmSectionData> &sections)
{
    std::vector<String> names;
    for (size_t i = 0; i < sections.size(); ++i) {
        for (size_t j = 0; j < sections[i].apps.size(); ++j) {
            if (!NameInNames(names, sections[i].apps[j].c_str()))
                names.push_back(sections[i].apps[j]);
        }
    }
    return names;
}

bool SaveSections(const std::vector<SmSectionData> &sections)
{
    Array sectionsArr;
    for (size_t i = 0; i < sections.size(); ++i) {
        Array appsArr;
        for (size_t j = 0; j < sections[i].apps.size(); ++j)
            appsArr.push_back(Value(sections[i].apps[j].c_str()));
        Object secObj;
        secObj[TEXT("name")] = Value(sections[i].name.c_str());
        secObj[TEXT("apps")] = Value(appsArr);
        sectionsArr.push_back(Value(secObj));
    }
    std::vector<String> flat = FlattenSections(sections);
    Array pinnedArr;
    for (size_t i = 0; i < flat.size(); ++i)
        pinnedArr.push_back(Value(flat[i].c_str()));

    // Keep the live config in sync even if the file write fails.
    // Value::operator[] throws on a non-object, so make sure the
    // JS_STARTMENU node is an object before SET_JCFG2 walks into it.
    if (g_JCfg[TEXT("JS_STARTMENU")].GetType() != ObjectVal)
        g_JCfg[TEXT("JS_STARTMENU")] = Value(Object());
    SET_JCFG2("JS_STARTMENU", "sections") = Value(sectionsArr);
    SET_JCFG2("JS_STARTMENU", "pinned") = Value(pinnedArr);

    TCHAR filePath[MAX_PATH];
    if (!MicpeSiblingPath(TEXT("MICPEShellthemes.mic"), filePath, MAX_PATH)) {
        SmLog(TEXT("sections save: themes path unavailable"));
        return false;
    }
    HANDLE h = CreateFile(filePath, GENERIC_READ, FILE_SHARE_READ, NULL,
                          OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    if (h == INVALID_HANDLE_VALUE) {
        SmLog(TEXT("sections save: cannot read themes file err=%lu"), GetLastError());
        return false;
    }
    DWORD size = GetFileSize(h, NULL);
    if (size == INVALID_FILE_SIZE || size > 4 * 1024 * 1024) {
        CloseHandle(h);
        SmLog(TEXT("sections save: themes size invalid"));
        return false;
    }
    std::vector<char> raw(size + 1, 0);
    DWORD read = 0;
    BOOL ok = ReadFile(h, &raw[0], size, &read, NULL) && read == size;
    CloseHandle(h);
    if (!ok) {
        SmLog(TEXT("sections save: themes read failed"));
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
        SmLog(TEXT("sections save: themes parse failed"));
        return false;
    }
    Object obj = root.ToObject();
    // ToObject() throws on a non-object value; guard for partial files.
    Object startMenu;
    if (obj[TEXT("JS_STARTMENU")].GetType() == ObjectVal)
        startMenu = obj[TEXT("JS_STARTMENU")].ToObject();
    startMenu[TEXT("sections")] = Value(sectionsArr);
    startMenu[TEXT("pinned")] = Value(pinnedArr);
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
        SmLog(TEXT("sections save: cannot write themes file err=%lu"), GetLastError());
        return false;
    }
    DWORD written = 0;
    ok = WriteFile(h, &utf8[0], (DWORD)(ulen - 1), &written, NULL) &&
         written == (DWORD)(ulen - 1);
    CloseHandle(h);
    SmLog(TEXT("sections save count=%d pinned=%d file=%s"),
          (int)sections.size(), (int)flat.size(), ok ? TEXT("ok") : TEXT("FAILED"));
    return ok != FALSE;
}

// ---------------------------------------------------------------------------
// recent launches: %TEMP%\micpe-recent.txt, one "name<TAB>unix<TAB>path"
// line per launch (UTF-8). Launches are still recorded for
// diagnostics, but nothing reads the file back: the home page has no
// recent-apps block (RAMOS loses %TEMP% on reboot).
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

// One file-search hit (the traversal lane). icon24 is owned.
struct SmFileHit {
    String name;    // file name (display)
    String path;    // full path
    bool isDir;
    int score;      // matcher score, higher is better
    HICON icon24;
    SmFileHit() : isDir(false), score(0), icon24(NULL) {}
};

struct SmState {
    HWND hwnd;
    HWND hwndBar;
    HWND hwndEdit;
    WNDPROC editProc;
    HWND hwndSecEdit;   // inline section-rename EDIT (hidden unless editing)
    WNDPROC secEditProc;
    SmTheme theme;
    HFONT fontTitle;
    HFONT fontBody;
    HFONT fontSmall;
    HFONT fontGroup;
    std::vector<SmEntry> entries;      // apps only (sections/all/search base)
    std::vector<SmEntry> settings;     // settings pages (search + sections)
    std::vector<SmSectionData> sections; // config sections (names, grid order)
    // Resolved cells per section, parallel to sections. Cell codes use
    // the searchHits encoding: >=0 index into entries, <0 settings
    // entry (-1-idx), so the 设置 pages can live in a section too.
    std::vector<std::vector<int> > sectionEntries;
    std::vector<SmAllRow> allRows;
    std::vector<int> searchHits;       // indices: >=0 entries, <0 settings (-1-idx)
    std::vector<SmFileHit> fileHits;   // traversal lane, shown after searchHits
    String searchQuery;                // current query text ("" on the home page)
    LONG searchGen;                    // file-search generation; stale results dropped
    bool fileSearchPending;            // a traversal for searchGen is still running
    SmPage page;
    SmSection section;
    int selSec;       // selected section (SEC_PINNED focus)
    int selPos;       // selected cell index inside selSec
    int selAll;       // index into allRows (app rows only)
    int selSearch;    // index into searchHits
    int hoverSec;     // hovered cell section, -1 none
    int hoverPos;     // hovered cell index inside hoverSec
    int hoverTitleSec; // hovered section title row, -1 none
    int hoverAll;
    int hoverSearch;
    int hoverFooter;  // 1 power, 2 all-apps button, 3 back, 4 new-section
    int scrollPinned; // sections scroll offset, px
    int scrollAll;    // px
    int scrollSearch; // px
    // Section rename edit state.
    int editSec;      // section being renamed, -1 none
    // Drag state (home page cells). dragCandidate arms on button-down;
    // dragging starts once the pointer passes the drag threshold, so a
    // plain click still launches on button-up.
    bool dragCandidate;
    bool dragging;
    int dragSec;
    int dragPos;
    POINT dragStart;
    POINT dragPt;
    int dropSec;      // drop target section, -1 none
    int dropPos;      // insertion index inside dropSec (0..size)
    bool dropOnTitle; // drop target is the section title row (append)
    // v0.7.6 press tracking: right-click opens its menu on
    // button-UP (never on down, so the release cannot select a
    // menu item); All-Apps / search rows arm a left press that
    // launches on up, or drags to the desktop past the threshold.
    POINT rbtnPt;
    bool rbtnArmed;
    int pressPage;    // 0 none, 1 all-apps row, 2 search hit
    int pressRow;     // allRows index or searchHits index
    POINT pressPt;
    bool pressDragging;
    bool menuOpen;    // a Win11 menu surface is tracking above us
    DWORD menuCloseTick; // last menu-surface close (activation grace)
    DWORD hideTick;   // last activation-loss hide (start-button race)
    DWORD showTick;   // last show (foreground-shuffle grace)
    int winW, winH;   // device px
    HBITMAP backBmp;  // persistent back buffer (incremental repaint)
    int backW, backH; // back buffer size; recreated on mismatch

    SmState()
        : hwnd(NULL), hwndBar(NULL), hwndEdit(NULL), editProc(NULL),
          hwndSecEdit(NULL), secEditProc(NULL),
          fontTitle(NULL), fontBody(NULL), fontSmall(NULL), fontGroup(NULL),
          page(PAGE_HOME), section(SEC_SEARCH),
          searchGen(0), fileSearchPending(false),
          selSec(0), selPos(0), selAll(0), selSearch(0),
          hoverSec(-1), hoverPos(-1), hoverTitleSec(-1),
          hoverAll(-1), hoverSearch(-1),
          hoverFooter(-1), scrollPinned(0), scrollAll(0), scrollSearch(0),
          editSec(-1),
          dragCandidate(false), dragging(false), dragSec(-1), dragPos(-1),
          dropSec(-1), dropPos(0), dropOnTitle(false),
          rbtnArmed(false), pressPage(0), pressRow(-1), pressDragging(false),
          menuOpen(false), menuCloseTick(0), hideTick(0), showTick(0),
          winW(0), winH(0), backBmp(NULL), backW(0), backH(0)
    {
        dragStart.x = dragStart.y = 0;
        dragPt.x = dragPt.y = 0;
        rbtnPt.x = rbtnPt.y = 0;
        pressPt.x = pressPt.y = 0;
    }
};

SmState *g_sm = NULL;

int SX(int v) { return DPI_SX(v); }
int SY(int v) { return DPI_SY(v); }

// Resolves an app display name to a cell code (entries first, then
// settings pages). Returns false when the name matches nothing in
// this image (dead seed): the name stays in the config sections but
// renders no cell, exactly like the pre-section pinned list.
bool FindEntryCodeByName(SmState *s, LPCTSTR name, int *codeOut)
{
    for (size_t j = 0; j < s->entries.size(); ++j) {
        if (_tcsicmp(s->entries[j].name.c_str(), name) == 0) {
            if (codeOut) *codeOut = (int)j;
            return true;
        }
    }
    for (size_t j = 0; j < s->settings.size(); ++j) {
        if (_tcsicmp(s->settings[j].name.c_str(), name) == 0) {
            if (codeOut) *codeOut = -1 - (int)j;
            return true;
        }
    }
    return false;
}

const SmEntry &CellEntry(SmState *s, int code)
{
    return code >= 0 ? s->entries[code] : s->settings[-1 - code];
}

int SectionCellCount(const SmState *s, int sec)
{
    if (sec < 0 || sec >= (int)s->sectionEntries.size())
        return 0;
    return (int)s->sectionEntries[sec].size();
}

int TotalPinnedCount(const SmState *s)
{
    int total = 0;
    for (size_t i = 0; i < s->sectionEntries.size(); ++i)
        total += (int)s->sectionEntries[i].size();
    return total;
}

// Finds the config section holding an app name. Returns the section
// index or -1; *posOut receives the index inside that section's apps.
int FindNameSection(SmState *s, LPCTSTR name, int *posOut)
{
    for (size_t i = 0; i < s->sections.size(); ++i) {
        for (size_t j = 0; j < s->sections[i].apps.size(); ++j) {
            if (_tcsicmp(s->sections[i].apps[j].c_str(), name) == 0) {
                if (posOut) *posOut = (int)j;
                return (int)i;
            }
        }
    }
    return -1;
}

// First section with at least one resolved cell at or after `from`
// (dir=+1) / at or before it (dir=-1); -1 when there is none.
int StepNonEmptySection(SmState *s, int from, int dir)
{
    int i = from;
    while (i >= 0 && i < (int)s->sectionEntries.size()) {
        if (!s->sectionEntries[i].empty())
            return i;
        i += dir;
    }
    return -1;
}

void ClampSelection(SmState *s)
{
    int sec = StepNonEmptySection(s, s->selSec, 1);
    if (sec < 0)
        sec = StepNonEmptySection(s, s->selSec, -1);
    if (sec < 0) {
        s->selSec = 0;
        s->selPos = 0;
        return;
    }
    s->selSec = sec;
    int count = SectionCellCount(s, sec);
    if (s->selPos < 0) s->selPos = 0;
    if (s->selPos >= count) s->selPos = count - 1;
}

void RebuildDerived(SmState *s)
{
    // Sections: config order, only apps that resolve in this image.
    bool migrated = false;
    s->sections = ReadSections(&migrated);
    if (migrated) {
        int count = s->sections.empty() ? 0 : (int)s->sections[0].apps.size();
        SmLog(TEXT("section-migrate from=pinned count=%d"), count);
        SaveSections(s->sections);
    }
    s->sectionEntries.clear();
    for (size_t i = 0; i < s->sections.size(); ++i) {
        std::vector<int> cells;
        for (size_t j = 0; j < s->sections[i].apps.size(); ++j) {
            int code = 0;
            if (FindEntryCodeByName(s, s->sections[i].apps[j].c_str(), &code))
                cells.push_back(code);
        }
        s->sectionEntries.push_back(cells);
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
    ClampSelection(s);
    if (s->selAll >= (int)s->allRows.size()) s->selAll = 0;
}

// ---------------------------------------------------------------------------
// search engine (v0.7.8): one matcher, two lanes.
//
// Matcher spec (mirrored in plugins/explorer/src/browser.rs so the
// start menu and the file-window search box rank identically):
//   wildcard (* ?)        400
//   name prefix           300
//   name substring        200 - hit position (cap 19)
//   pinyin-initial prefix 180   (query is ASCII letters/digits)
//   pinyin-initial substr 150 - hit position (cap 19)
//   fuzzy subsequence     100 - gaps (floor 10)
// Within a tier, an earlier hit position ranks first (design
// reference: PocketNT start-menu search, GPL-3.0); the cap
// keeps tiers from overlapping. Equal scores fall back to the
// shorter name, then name order.
// Matching is case-insensitive. A name's pinyin-initial sequence
// maps each character to its lower-case initial (ASCII letters
// and digits map to themselves; level-2 hanzi without a table
// initial are skipped), so "sz" finds 设置 and "wjzy" finds
// 文件资源管理器.
//
// Lane 1 (app index) scores the enumerated entries + settings
// pages synchronously. Lane 2 (file traversal) walks every fixed
// / removable drive on worker threads with a shared directory
// queue — the parallel-traversal shape of seeyebe's snub (later
// rq, now fq; MIT License, verified 2026-12-20 against the
// repository's LICENSE/README). The algorithm is reimplemented
// here for the shell (FindFirstFileEx large-fetch batches,
// reparse points never followed, result/dir caps, generation
// cancellation); no snub code is copied. Results post back as
// WM_SM_FILESEARCH_DONE and merge under the app hits.
// ---------------------------------------------------------------------------

String LowerStr(LPCTSTR text)
{
    String out(text ? text : TEXT(""));
    for (size_t i = 0; i < out.size(); ++i)
        out[i] = (TCHAR)_totlower(out[i]);
    return out;
}

// Iterative glob match (* = any run, ? = one char) on already
// lower-cased strings.
bool WildcardMatch(const String &pattern, const String &text)
{
    size_t p = 0, t = 0;
    size_t starP = String::npos, starT = 0;
    while (t < text.size()) {
        if (p < pattern.size() && (pattern[p] == TEXT('?') || pattern[p] == text[t])) {
            ++p;
            ++t;
        } else if (p < pattern.size() && pattern[p] == TEXT('*')) {
            starP = p++;
            starT = t;
        } else if (starP != String::npos) {
            p = starP + 1;
            t = ++starT;
        } else {
            return false;
        }
    }
    while (p < pattern.size() && pattern[p] == TEXT('*'))
        ++p;
    return p == pattern.size();
}

String InitialsOf(LPCTSTR name)
{
    String out;
    if (!name)
        return out;
    for (size_t i = 0; name[i]; ++i) {
        WCHAR wc = (WCHAR)name[i];
        if ((wc >= TEXT('a') && wc <= TEXT('z')) || (wc >= TEXT('0') && wc <= TEXT('9'))) {
            out += (TCHAR)wc;
        } else if (wc >= TEXT('A') && wc <= TEXT('Z')) {
            out += (TCHAR)(wc - TEXT('A') + TEXT('a'));
        } else {
            TCHAR initial = PinyinInitialOfChar(wc);
            if (initial != TEXT('#'))
                out += (TCHAR)_totlower(initial);
        }
    }
    return out;
}

bool QueryIsAsciiAlnum(const String &q)
{
    if (q.empty())
        return false;
    for (size_t i = 0; i < q.size(); ++i) {
        TCHAR c = q[i];
        bool ok = (c >= TEXT('a') && c <= TEXT('z')) || (c >= TEXT('0') && c <= TEXT('9'));
        if (!ok)
            return false;
    }
    return true;
}

// Fuzzy subsequence: every query char appears in order. Score
// decays with the gaps inside the matched span.
int FuzzyScore(const String &nameLow, const String &q)
{
    size_t ni = 0;
    long first = -1, last = -1;
    for (size_t qi = 0; qi < q.size(); ++qi) {
        bool found = false;
        while (ni < nameLow.size()) {
            if (nameLow[ni] == q[qi]) {
                if (first < 0)
                    first = (long)ni;
                last = (long)ni;
                ++ni;
                found = true;
                break;
            }
            ++ni;
        }
        if (!found)
            return 0;
    }
    long gaps = (last - first + 1) - (long)q.size();
    int score = 100 - (int)gaps * 2;
    return score < 10 ? 10 : score;
}

int MatchScore(LPCTSTR name, const String &queryLow)
{
    if (!name || queryLow.empty())
        return 0;
    String nameLow = LowerStr(name);
    bool wildcard = queryLow.find(TEXT('*')) != String::npos ||
                    queryLow.find(TEXT('?')) != String::npos;
    if (wildcard)
        return WildcardMatch(queryLow, nameLow) ? 400 : 0;
    int best = 0;
    if (nameLow.compare(0, queryLow.size(), queryLow) == 0)
        best = 300;
    else {
        size_t pos = nameLow.find(queryLow);
        if (pos != String::npos)
            best = 200 - (int)min(pos, (size_t)19);
    }
    if (QueryIsAsciiAlnum(queryLow)) {
        String initials = InitialsOf(name);
        if (!initials.empty()) {
            if (initials.compare(0, queryLow.size(), queryLow) == 0)
                best = max(best, 180);
            else {
                size_t pos = initials.find(queryLow);
                if (pos != String::npos)
                    best = max(best, 150 - (int)min(pos, (size_t)19));
            }
        }
    }
    if (best == 0)
        best = FuzzyScore(nameLow, queryLow);
    return best;
}

// --- lane 2: parallel file traversal -------------------------------------

#define SM_FILESEARCH_CAP      200   // max file hits per query
#define SM_FILESEARCH_DIRCAP   12000 // max directories visited per query
#define SM_FILESEARCH_MAXDEPTH 14
#define SM_FILESEARCH_WORKERS  3
#define SM_FILESEARCH_BUDGET_MS 8000 // publish partial results after this

volatile LONG g_currentSearchGen = 0;

struct WalkState {
    CRITICAL_SECTION cs;
    std::deque<std::pair<String, int> > queue; // (dir, depth)
    int active;
    int workersLeft;
    LONG found;
    LONG dirsSeen;
    LONG gen;
    DWORD startTick;
    volatile LONG budgetHit;
    String queryLow;
    HWND hwnd;
    std::vector<SmFileHit> results;
    WalkState() : active(0), workersLeft(0), found(0), dirsSeen(0), gen(0),
                  startTick(0), budgetHit(0), hwnd(NULL)
    {
        InitializeCriticalSection(&cs);
    }
    ~WalkState() { DeleteCriticalSection(&cs); }
};

bool WalkCancelled(const WalkState *w)
{
    return InterlockedCompareExchange((volatile LONG *)&g_currentSearchGen, 0, 0) != w->gen;
}

// Time budget: once some hits exist and the budget elapsed, stop
// walking and publish what we have (a full Windows tree can hold
// the walk for minutes; search must answer, not churn). With no
// hits yet the walk runs to its directory cap.
bool WalkBudgetHit(WalkState *w)
{
    if (InterlockedCompareExchange(&w->budgetHit, 0, 0) != 0)
        return true;
    if (InterlockedCompareExchange(&w->found, 0, 0) > 0 &&
        GetTickCount() - w->startTick > SM_FILESEARCH_BUDGET_MS) {
        InterlockedExchange(&w->budgetHit, 1);
        return true;
    }
    return false;
}

bool SkipDirName(LPCTSTR name)
{
    return _tcsicmp(name, TEXT("$RECYCLE.BIN")) == 0 ||
           _tcsicmp(name, TEXT("System Volume Information")) == 0 ||
           _tcsicmp(name, TEXT("Recovery")) == 0;
}

void WalkProcessDir(WalkState *w, const String &dir, int depth)
{
    String pattern = dir;
    if (!pattern.empty() && pattern[pattern.size() - 1] != TEXT('\\'))
        pattern += TEXT("\\");
    pattern += TEXT("*");
    WIN32_FIND_DATA fd;
    HANDLE h = FindFirstFileEx(pattern.c_str(), FindExInfoBasic, &fd,
                               FindExSearchNameMatch, NULL, FIND_FIRST_EX_LARGE_FETCH);
    if (h == INVALID_HANDLE_VALUE)
        return;
    do {
        if (WalkCancelled(w) || WalkBudgetHit(w))
            break;
        if (_tcscmp(fd.cFileName, TEXT(".")) == 0 || _tcscmp(fd.cFileName, TEXT("..")) == 0)
            continue;
        bool isDir = (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
        String path = dir;
        if (!path.empty() && path[path.size() - 1] != TEXT('\\'))
            path += TEXT("\\");
        path += fd.cFileName;
        int score = MatchScore(fd.cFileName, w->queryLow);
        if (score > 0) {
            EnterCriticalSection(&w->cs);
            if ((int)w->results.size() < SM_FILESEARCH_CAP) {
                SmFileHit hit;
                hit.name = fd.cFileName;
                hit.path = path;
                hit.isDir = isDir;
                hit.score = score;
                w->results.push_back(hit);
                InterlockedIncrement(&w->found);
            }
            LeaveCriticalSection(&w->cs);
            if (InterlockedCompareExchange(&w->found, 0, 0) >= SM_FILESEARCH_CAP)
                break;
        }
        if (isDir && depth < SM_FILESEARCH_MAXDEPTH &&
            !(fd.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) &&
            !SkipDirName(fd.cFileName)) {
            if (InterlockedIncrement(&w->dirsSeen) <= SM_FILESEARCH_DIRCAP) {
                EnterCriticalSection(&w->cs);
                w->queue.push_back(std::make_pair(path, depth + 1));
                LeaveCriticalSection(&w->cs);
            }
        }
    } while (FindNextFile(h, &fd));
    FindClose(h);
}

unsigned __stdcall WalkWorker(void *param)
{
    WalkState *w = (WalkState *)param;
    for (;;) {
        if (WalkCancelled(w) || WalkBudgetHit(w))
            break;
        String dir;
        int depth = 0;
        bool have = false;
        EnterCriticalSection(&w->cs);
        if (!w->queue.empty()) {
            dir = w->queue.front().first;
            depth = w->queue.front().second;
            w->queue.pop_front();
            ++w->active;
            have = true;
        }
        int active = w->active;
        LeaveCriticalSection(&w->cs);
        if (!have) {
            if (active == 0)
                break; // queue drained and nobody is producing
            Sleep(2);
            continue;
        }
        WalkProcessDir(w, dir, depth);
        EnterCriticalSection(&w->cs);
        --w->active;
        LeaveCriticalSection(&w->cs);
    }
    EnterCriticalSection(&w->cs);
    bool last = --w->workersLeft == 0;
    LeaveCriticalSection(&w->cs);
    if (last) {
        // Publish even when cancelled: the UI drops stale
        // generations, and a cancelled job must still release
        // its state exactly once.
        if (!WalkCancelled(w)) {
            std::sort(w->results.begin(), w->results.end(),
                      [](const SmFileHit &a, const SmFileHit &b) {
                          if (a.score != b.score)
                              return a.score > b.score;
                          return _tcsicmp(a.name.c_str(), b.name.c_str()) < 0;
                      });
            if (!PostMessage(w->hwnd, WM_SM_FILESEARCH_DONE, (WPARAM)w->gen, (LPARAM)w))
                delete w; // window gone: nobody will take ownership
        } else {
            delete w;
        }
    }
    return 0;
}

void StartFileSearch(SmState *s, LONG gen)
{
    WalkState *w = new WalkState();
    w->gen = gen;
    w->startTick = GetTickCount();
    w->queryLow = LowerStr(s->searchQuery.c_str());
    w->hwnd = s->hwnd;
    TCHAR roots[1024] = TEXT("");
    DWORD n = GetLogicalDriveStrings(COUNTOF(roots) - 1, roots);
    if (n > 0 && n < COUNTOF(roots)) {
        for (LPCTSTR root = roots; *root; root += _tcslen(root) + 1) {
            UINT type = GetDriveType(root);
            if (type != DRIVE_FIXED && type != DRIVE_REMOVABLE)
                continue;
            if (GetFileAttributes(root) == INVALID_FILE_ATTRIBUTES)
                continue;
            w->queue.push_back(std::make_pair(String(root), 0));
        }
    }
    if (w->queue.empty()) {
        delete w;
        s->fileSearchPending = false;
        return;
    }
    w->workersLeft = SM_FILESEARCH_WORKERS;
    s->fileSearchPending = true;
    int spawned = 0;
    for (int i = 0; i < SM_FILESEARCH_WORKERS; ++i) {
        uintptr_t th = _beginthreadex(NULL, 0, WalkWorker, w, 0, NULL);
        if (th) {
            CloseHandle((HANDLE)th);
            ++spawned;
        } else {
            EnterCriticalSection(&w->cs);
            --w->workersLeft;
            LeaveCriticalSection(&w->cs);
        }
    }
    if (spawned == 0) {
        // No worker ever ran, so nobody else can own `w`.
        delete w;
        s->fileSearchPending = false;
    }
}

void FreeFileHits(SmState *s)
{
    for (size_t i = 0; i < s->fileHits.size(); ++i) {
        if (s->fileHits[i].icon24) {
            DestroyIcon(s->fileHits[i].icon24);
            s->fileHits[i].icon24 = NULL;
        }
    }
    s->fileHits.clear();
}

// Cancel any running traversal (new query, menu hidden): bumping
// the generation makes every worker exit at its next check.
void CancelFileSearch(SmState *s)
{
    LONG gen = InterlockedIncrement(&s->searchGen);
    InterlockedExchange(&g_currentSearchGen, gen);
    s->fileSearchPending = false;
}

// Combined search-row model: rows [0, searchHits) are app/settings
// hits, rows after that are file hits.
int SearchRowCount(const SmState *s)
{
    return (int)s->searchHits.size() + (int)s->fileHits.size();
}

bool SearchRowIsFile(const SmState *s, int row)
{
    return row >= (int)s->searchHits.size() && row < SearchRowCount(s);
}

void ApplySearch(SmState *s, LPCTSTR query)
{
    s->searchQuery = query ? query : TEXT("");
    LONG gen = InterlockedIncrement(&s->searchGen);
    InterlockedExchange(&g_currentSearchGen, gen);
    FreeFileHits(s);
    s->fileSearchPending = false;
    s->searchHits.clear();
    if (!s->searchQuery.empty()) {
        String q = LowerStr(s->searchQuery.c_str());
        struct Scored { int score; int code; String name; };
        std::vector<Scored> scored;
        for (size_t i = 0; i < s->entries.size(); ++i) {
            int score = MatchScore(s->entries[i].name.c_str(), q);
            if (score > 0) {
                Scored sc; sc.score = score; sc.code = (int)i; sc.name = s->entries[i].name;
                scored.push_back(sc);
            }
        }
        for (size_t i = 0; i < s->settings.size(); ++i) {
            int score = MatchScore(s->settings[i].name.c_str(), q);
            if (score > 0) {
                Scored sc; sc.score = score; sc.code = -1 - (int)i; sc.name = s->settings[i].name;
                scored.push_back(sc);
            }
        }
        std::sort(scored.begin(), scored.end(), [](const Scored &a, const Scored &b) {
            if (a.score != b.score)
                return a.score > b.score;
            if (a.name.size() != b.name.size())
                return a.name.size() < b.name.size();
            return _tcsicmp(a.name.c_str(), b.name.c_str()) < 0;
        });
        for (size_t i = 0; i < scored.size(); ++i)
            s->searchHits.push_back(scored[i].code);
        StartFileSearch(s, gen);
    }
    s->selSearch = 0;
    s->scrollSearch = 0;
    s->page = s->searchQuery.empty() ? PAGE_HOME : PAGE_SEARCH;
    SmLog(TEXT("search q=%s apps=%d filesearch=%s gen=%ld"),
          s->searchQuery.c_str(), (int)s->searchHits.size(),
          s->fileSearchPending ? TEXT("running") : TEXT("off"), gen);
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

RECT PowerButtonRect(const SmState *s)
{
    int cy = FooterTop(s) + SY(SM_FOOTER_H) / 2;
    RECT r = {s->winW - SX(SM_PAD) - SX(40), cy - SY(20),
              s->winW - SX(SM_PAD), cy + SY(20)};
    return r;
}

// Sections scroll area: everything between the home header row and
// the footer. scrollPinned offsets this content vertically.
RECT SectionsAreaRect(const SmState *s)
{
    RECT r = {SX(SM_PAD), SY(SM_GRID_Y), s->winW - SX(SM_PAD),
              FooterTop(s) - SY(12)};
    return r;
}

// Grid (or empty-hint) height of one section, excluding its title.
int SectionContentH(const SmState *s, int sec)
{
    int count = SectionCellCount(s, sec);
    if (count <= 0)
        return SY(SM_EMPTY_HINT_H);
    int rows = (count + SM_GRID_COLS - 1) / SM_GRID_COLS;
    return rows * SY(SM_CELL_H);
}

// Title + content + trailing gap. The gap belongs to the block so
// hit testing and drop targeting walk contiguous blocks.
int SectionBlockH(const SmState *s, int sec)
{
    return SY(SM_SECTION_TITLE_H) + SectionContentH(s, sec) + SY(SM_SECTION_GAP);
}

// Content-space top of a section block (0 = first title top).
int SectionBlockTop(const SmState *s, int sec)
{
    int top = 0;
    for (int i = 0; i < sec && i < (int)s->sections.size(); ++i)
        top += SectionBlockH(s, i);
    return top;
}

int SectionsContentH(const SmState *s)
{
    int h = 0;
    for (size_t i = 0; i < s->sections.size(); ++i)
        h += SectionBlockH(s, (int)i);
    return h;
}

// Client-space title row of a section (scroll applied).
RECT SectionTitleRect(const SmState *s, int sec)
{
    RECT area = SectionsAreaRect(s);
    int top = area.top + SectionBlockTop(s, sec) - s->scrollPinned;
    RECT r = {area.left, top, area.right, top + SY(SM_SECTION_TITLE_H)};
    return r;
}

// Client-space rect of one grid cell (scroll applied).
RECT SectionCellRect(const SmState *s, int sec, int pos)
{
    RECT area = SectionsAreaRect(s);
    int col = pos % SM_GRID_COLS;
    int row = pos / SM_GRID_COLS;
    int top = area.top + SectionBlockTop(s, sec) + SY(SM_SECTION_TITLE_H) -
              s->scrollPinned + row * SY(SM_CELL_H);
    RECT r = {area.left + col * SX(SM_CELL_W), top,
              area.left + (col + 1) * SX(SM_CELL_W), top + SY(SM_CELL_H)};
    return r;
}

// Client-space hint rect of an empty section (scroll applied).
RECT SectionHintRect(const SmState *s, int sec)
{
    RECT area = SectionsAreaRect(s);
    int top = area.top + SectionBlockTop(s, sec) + SY(SM_SECTION_TITLE_H) -
              s->scrollPinned;
    RECT r = {area.left, top, area.right, top + SY(SM_EMPTY_HINT_H)};
    return r;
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
    return SearchRowCount(s) * SY(SM_SEARCH_ROW_H);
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
    int pw = max(2, SX(2));
    // the ring's stroke is centred on the circle of diameter d
    int ro = d / 2 + pw / 2;
    RECT ring = {cx - ro, cy - ro, cx + ro, cy + ro};
    MicpeStrokeRoundRectAA(dc, ring, ro, color, pw);
    int x1 = cx + d / 3, y1 = cy + d / 3;
    MicpeDrawLineAA(dc, (float)x1, (float)y1, (float)(x1 + d / 3), (float)(y1 + d / 3), (float)pw, color);
}

// v0.7.4: the power glyph is the Fluent Power mask (power_mask.h,
// generated by the Rust line: MicpePowerMask tiers 20/24/32,
// row-major coverage alpha, selected via MicpePowerMaskForSize),
// tinted with the theme text colour as a premultiplied DIB and
// AlphaBlended. The tinted bitmap is cached per (colour, mask
// size); the tier follows the glyph size (24/32 at normal DPI).
// Any mask failure falls back to a GDI arc: a Polyline-approximated
// circle with a top gap plus the vertical stem, round end caps.
bool DrawPowerGlyphMask(HDC dc, RECT r, COLORREF color, int glyph)
{
    if (glyph <= 0)
        return false;
    const MicpePowerMask *maskPtr = MicpePowerMaskForSize(glyph);
    if (!maskPtr || maskPtr->size <= 0 || !maskPtr->alpha ||
        maskPtr->length < maskPtr->size * maskPtr->size)
        return false;
    const MicpePowerMask &mask = *maskPtr;
    static HBITMAP cachedBmp = NULL;
    static COLORREF cachedColor = CLR_INVALID;
    static int cachedSize = 0;
    static const unsigned char *cachedAlpha = NULL;
    if (!cachedBmp || cachedColor != color || cachedSize != mask.size ||
        cachedAlpha != mask.alpha) {
        BITMAPINFO bmi;
        ZeroMemory(&bmi, sizeof(bmi));
        bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        bmi.bmiHeader.biWidth = mask.size;
        bmi.bmiHeader.biHeight = -mask.size;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        void *bits = NULL;
        HBITMAP bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
        if (!bmp || !bits) {
            if (bmp)
                DeleteObject(bmp);
            return false;
        }
        DWORD *px = (DWORD *)bits;
        int cr = GetRValue(color), cg = GetGValue(color), cb = GetBValue(color);
        for (int i = 0; i < mask.size * mask.size; ++i) {
            int a = mask.alpha[i];
            px[i] = ((DWORD)a << 24) | ((DWORD)(cr * a / 255) << 16) |
                    ((DWORD)(cg * a / 255) << 8) | (DWORD)(cb * a / 255);
        }
        if (cachedBmp)
            DeleteObject(cachedBmp);
        cachedBmp = bmp;
        cachedColor = color;
        cachedSize = mask.size;
        cachedAlpha = mask.alpha;
    }
    HDC mem = CreateCompatibleDC(dc);
    if (!mem)
        return false;
    HGDIOBJ oldBmp = SelectObject(mem, cachedBmp);
    int x = r.left + ((r.right - r.left) - glyph) / 2;
    int y = r.top + ((r.bottom - r.top) - glyph) / 2;
    BLENDFUNCTION bf = { AC_SRC_OVER, 0, 255, AC_SRC_ALPHA };
    BOOL ok = AlphaBlend(dc, x, y, glyph, glyph, mem, 0, 0,
                         mask.size, mask.size, bf);
    SelectObject(mem, oldBmp);
    DeleteDC(mem);
    return ok != FALSE;
}

void DrawPowerGlyphArc(HDC dc, RECT r, COLORREF color)
{
    int d = (r.bottom - r.top) * 3 / 5;
    int cx = r.left + (r.right - r.left) / 2;
    int cy = r.top + (r.bottom - r.top) / 2 + d / 8;
    int rad = d / 2;
    if (rad < 2)
        rad = 2;
    LOGBRUSH lb;
    lb.lbStyle = BS_SOLID;
    lb.lbColor = color;
    lb.lbHatch = 0;
    HPEN pen = ExtCreatePen(PS_GEOMETRIC | PS_SOLID | PS_ENDCAP_ROUND | PS_JOIN_ROUND,
                            (DWORD)max(2, SX(2)), &lb, 0, NULL);
    if (!pen)
        pen = CreatePen(PS_SOLID, max(2, SX(2)), color);
    HGDIOBJ oldPen = SelectObject(dc, pen);
    HGDIOBJ oldBrush = SelectObject(dc, GetStockObject(NULL_BRUSH));
    // Arc from the upper right (-50 deg) clockwise through right,
    // bottom and left to the upper left (230 deg): the gap stays
    // centred on top, where the stem sits. Screen y grows
    // downward, so positive angles run clockwise.
    const int kSteps = 48;
    POINT pts[kSteps + 1];
    const double kPi = 3.14159265358979323846;
    for (int i = 0; i <= kSteps; ++i) {
        double deg = -50.0 + 280.0 * (double)i / (double)kSteps;
        double radA = deg * kPi / 180.0;
        pts[i].x = cx + (LONG)(rad * cos(radA) + (cos(radA) >= 0 ? 0.5 : -0.5));
        pts[i].y = cy + (LONG)(rad * sin(radA) + (sin(radA) >= 0 ? 0.5 : -0.5));
    }
    Polyline(dc, pts, kSteps + 1);
    MoveToEx(dc, cx, cy - rad - max(2, rad / 4), NULL);
    LineTo(dc, cx, cy - rad / 10);
    SelectObject(dc, oldBrush);
    SelectObject(dc, oldPen);
    DeleteObject(pen);
}

void DrawPowerGlyph(HDC dc, RECT r, COLORREF color)
{
    int glyph = (r.bottom - r.top) * 3 / 5;
    static bool loggedMask = false;
    static bool loggedArc = false;
    if (DrawPowerGlyphMask(dc, r, color, glyph)) {
        if (!loggedMask) {
            loggedMask = true;
            SmLog(TEXT("power glyph=fluent-mask"));
        }
        return;
    }
    DrawPowerGlyphArc(dc, r, color);
    if (!loggedArc) {
        loggedArc = true;
        SmLog(TEXT("power glyph=gdi-arc"));
    }
}

void DrawBackGlyph(HDC dc, RECT r, COLORREF color)
{
    int cx = r.left + (r.right - r.left) / 2;
    int cy = r.top + (r.bottom - r.top) / 2;
    int arm = (r.bottom - r.top) / 5;
    float pw = (float)max(2, SX(2));
    MicpeDrawLineAA(dc, (float)(cx + arm), (float)(cy - arm), (float)(cx - arm), (float)cy, pw, color);
    MicpeDrawLineAA(dc, (float)(cx - arm), (float)cy, (float)(cx + arm), (float)(cy + arm), pw, color);
}

void DrawAvatar(HDC dc, RECT r, const SmTheme &t)
{
    MicpeDrawAvatarAA(dc, r, t.accent, t.onAccent);
}

void FillRoundRect(HDC dc, RECT r, int radius, COLORREF color)
{
    MicpeFillRoundRectAA(dc, r, radius, color);
}

// 1-device-pixel (DPI scaled, at least 1) anti-aliased outline.
void StrokeRoundRect(HDC dc, RECT r, int radius, COLORREF color)
{
    MicpeStrokeRoundRectAA(dc, r, radius, color, max(1, SX(1)));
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
    FillRoundRect(dc, thumb, SX(SM_SCROLL_W) / 2, MicpeBlendColor(s->theme.bg, s->theme.text, 35));
}


// ---------------------------------------------------------------------------
// painting
// ---------------------------------------------------------------------------

// Intersects the DC clip with `area` (instead of replacing it),
// so a partial repaint only draws inside the invalidated rect.
// Returns the saved DC state for RestoreDC, or 0 when there was
// no prior clip to preserve beyond the intersection itself.
int ClipIntersect(HDC dc, const RECT &area)
{
    int saved = SaveDC(dc);
    IntersectClipRect(dc, area.left, area.top, area.right, area.bottom);
    return saved;
}

void DrawHome(HDC dc, SmState *s)
{
    const SmTheme &t = s->theme;
    SetBkMode(dc, TRANSPARENT);
    // header row: the all-apps button only. Sections are created
    // from the right-click menus (section title / blank section
    // area); section titles below carry the pinned-area labels, so
    // the header row itself has no left text.
    SelectObject(dc, s->fontBody);
    SetTextColor(dc, t.text);
    RECT allBtn = AllAppsButtonRect(s);
    if (s->hoverFooter == 2)
        FillRoundRect(dc, allBtn, SX(6), t.hover);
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

    // sections (scrollable)
    RECT area = SectionsAreaRect(s);
    int viewH = area.bottom - area.top;
    s->scrollPinned = ClampScroll(s->scrollPinned, SectionsContentH(s), viewH);
    int cellW = SX(SM_CELL_W), cellH = SY(SM_CELL_H);
    int clipSaved = ClipIntersect(dc, area);
    for (size_t sec = 0; sec < s->sections.size(); ++sec) {
        RECT title = SectionTitleRect(s, (int)sec);
        RECT block = {area.left, title.top, area.right,
                      title.top + SectionBlockH(s, (int)sec)};
        if (block.bottom < area.top || block.top > area.bottom)
            continue;
        bool editing = s->editSec == (int)sec;
        // title row
        if (s->dragging && s->dropSec == (int)sec && s->dropOnTitle) {
            FillRoundRect(dc, title, SX(6), t.pressed);
            StrokeRoundRect(dc, title, SX(6), t.accent);
        } else if (s->hoverTitleSec == (int)sec && !editing) {
            FillRoundRect(dc, title, SX(6), t.hover);
        }
        if (editing) {
            // Input surface behind the rename EDIT child.
            RECT input = {title.left, title.top + SY(2),
                          title.right - SX(4), title.bottom - SY(2)};
            FillRoundRect(dc, input, SX(6), t.searchBg);
            StrokeRoundRect(dc, input, SX(6), t.accent);
        } else {
            // v0.7.5: no rename pencil button on the title row;
            // rename runs from the title click, F2 or the title
            // right-click menu.
            RECT nameRect = {title.left + SX(4), title.top,
                             title.right - SX(4), title.bottom};
            SelectObject(dc, s->fontGroup);
            SetTextColor(dc, t.text);
            DrawText(dc, s->sections[sec].name.c_str(), -1, &nameRect,
                     DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        }
        int count = SectionCellCount(s, (int)sec);
        if (count <= 0) {
            RECT hint = SectionHintRect(s, (int)sec);
            bool dropHere = s->dragging && s->dropSec == (int)sec;
            FillRoundRect(dc, hint, SX(8), dropHere ? t.pressed : MicpeBlendColor(t.bg, t.text, 4));
            if (dropHere) {
                StrokeRoundRect(dc, hint, SX(8), t.accent);
            }
            SelectObject(dc, s->fontSmall);
            SetTextColor(dc, t.textDim);
            DrawText(dc, TEXT("暂无应用，右键应用可固定到此分区"), -1, &hint,
                     DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            continue;
        }
        for (int pos = 0; pos < count; ++pos) {
            RECT cell = SectionCellRect(s, (int)sec, pos);
            if (cell.bottom < area.top || cell.top > area.bottom)
                continue;
            bool selected = s->section == SEC_PINNED && s->selSec == (int)sec && s->selPos == pos;
            bool hovered = s->hoverSec == (int)sec && s->hoverPos == pos;
            bool dragSource = s->dragging && s->dragSec == (int)sec && s->dragPos == pos;
            if (selected || hovered || dragSource) {
                RECT pill = cell;
                InflateRect(&pill, -SX(2), -SY(2));
                FillRoundRect(dc, pill, SX(8), (selected || dragSource) ? t.pressed : t.hover);
            }
            const SmEntry &e = CellEntry(s, s->sectionEntries[sec][pos]);
            int iconSize = SX(SM_PIN_ICON);
            int ix = cell.left + (cellW - iconSize) / 2;
            int iy = cell.top + SY(8);
            if (e.icon32)
                DrawEntryIcon(dc, ix, iy, e.icon32, iconSize);
            RECT nameRect = {cell.left + SX(4), iy + iconSize + SY(4),
                             cell.right - SX(4), cell.bottom - SY(2)};
            SelectObject(dc, s->fontSmall);
            SetTextColor(dc, dragSource ? t.textDim : t.text);
            DrawText(dc, e.name.c_str(), -1, &nameRect,
                     DT_CENTER | DT_WORDBREAK | DT_END_ELLIPSIS | DT_NOPREFIX);
        }
        // insertion indicator for an in-section / cross-section drop
        if (s->dragging && s->dropSec == (int)sec && !s->dropOnTitle) {
            int pos = s->dropPos;
            if (pos < 0) pos = 0;
            if (pos > count) pos = count;
            int col = pos % SM_GRID_COLS;
            int row = pos / SM_GRID_COLS;
            if (pos == count && count > 0 && count % SM_GRID_COLS == 0) {
                row = count / SM_GRID_COLS - 1;
                col = SM_GRID_COLS;
            }
            int gridTop = title.bottom;
            int x = area.left + col * cellW - SX(2);
            int y = gridTop + row * cellH + SY(6);
            RECT bar = {x, y, x + SX(3), y + cellH - SY(12)};
            FillRoundRect(dc, bar, SX(2), t.accent);
        }
    }
    RestoreDC(dc, clipSaved);
    DrawScrollbar(dc, s, area, SectionsContentH(s), s->scrollPinned);

    // drag ghost following the pointer
    if (s->dragging && s->dragSec >= 0 &&
        s->dragSec < (int)s->sectionEntries.size() &&
        s->dragPos >= 0 && s->dragPos < SectionCellCount(s, s->dragSec)) {
        const SmEntry &e = CellEntry(s, s->sectionEntries[s->dragSec][s->dragPos]);
        RECT ghost = {s->dragPt.x - cellW / 2, s->dragPt.y - cellH / 2,
                      s->dragPt.x + cellW / 2, s->dragPt.y + cellH / 2};
        FillRoundRect(dc, ghost, SX(8), t.hover);
        StrokeRoundRect(dc, ghost, SX(8), t.accent);
        int iconSize = SX(SM_PIN_ICON);
        int ix = ghost.left + (cellW - iconSize) / 2;
        int iy = ghost.top + SY(8);
        if (e.icon32)
            DrawEntryIcon(dc, ix, iy, e.icon32, iconSize);
        RECT nameRect = {ghost.left + SX(4), iy + iconSize + SY(4),
                         ghost.right - SX(4), ghost.bottom - SY(2)};
        SelectObject(dc, s->fontSmall);
        SetTextColor(dc, t.text);
        DrawText(dc, e.name.c_str(), -1, &nameRect,
                 DT_CENTER | DT_WORDBREAK | DT_END_ELLIPSIS | DT_NOPREFIX);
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
    int clipSaved = ClipIntersect(dc, view);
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
                DrawEntryIcon(dc, r.left + SX(8), iy, e.icon24, iconSize);
            RECT nameRect = {r.left + SX(8) + iconSize + SX(12), r.top,
                             r.right - SX(8), r.bottom};
            SelectObject(dc, s->fontBody);
            SetTextColor(dc, t.text);
            DrawText(dc, e.name.c_str(), -1, &nameRect,
                     DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        }
    }
    RestoreDC(dc, clipSaved);
    DrawScrollbar(dc, s, view, AllContentH(s), s->scrollAll);
}

void DrawSearch(HDC dc, SmState *s)
{
    const SmTheme &t = s->theme;
    SetBkMode(dc, TRANSPARENT);
    RECT view = {SX(SM_PAD), SY(SM_HEADER_Y), s->winW - SX(SM_PAD), FooterTop(s) - SY(8)};
    int viewH = view.bottom - view.top;
    s->scrollSearch = ClampScroll(s->scrollSearch, SearchContentH(s), viewH);
    int rows = SearchRowCount(s);
    if (rows == 0) {
        SelectObject(dc, s->fontBody);
        SetTextColor(dc, t.textDim);
        DrawText(dc, s->fileSearchPending ? TEXT("正在搜索文件…") : TEXT("没有找到匹配的应用或文件"),
                 -1, &view, DT_LEFT | DT_TOP | DT_SINGLELINE);
        return;
    }
    int clipSaved = ClipIntersect(dc, view);
    int rowH = SY(SM_SEARCH_ROW_H);
    int iconSize = SX(SM_ALL_ICON);
    for (int i = 0; i < rows; ++i) {
        RECT r = {view.left, view.top + i * rowH - s->scrollSearch,
                  view.right, view.top + (i + 1) * rowH - s->scrollSearch};
        if (r.bottom < view.top || r.top > view.bottom)
            continue;
        bool selected = s->selSearch == i;
        if (selected || s->hoverSearch == i)
            FillRoundRect(dc, r, SX(6), selected ? t.pressed : t.hover);
        int iy = r.top + (rowH - iconSize) / 2;
        RECT tagRect = {r.right - SX(64), r.top, r.right - SX(8), r.bottom};
        if (!SearchRowIsFile(s, i)) {
            int hit = s->searchHits[i];
            const SmEntry &e = hit >= 0 ? s->entries[hit] : s->settings[-1 - hit];
            if (e.icon24)
                DrawEntryIcon(dc, r.left + SX(8), iy, e.icon24, iconSize);
            RECT nameRect = {r.left + SX(8) + iconSize + SX(12), r.top,
                             r.right - SX(64), r.bottom};
            SelectObject(dc, s->fontBody);
            SetTextColor(dc, t.text);
            DrawText(dc, e.name.c_str(), -1, &nameRect,
                     DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
            SelectObject(dc, s->fontSmall);
            SetTextColor(dc, t.textDim);
            DrawText(dc, hit >= 0 ? TEXT("应用") : TEXT("设置"), -1, &tagRect,
                     DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        } else {
            const SmFileHit &fh = s->fileHits[i - (int)s->searchHits.size()];
            if (fh.icon24)
                DrawEntryIcon(dc, r.left + SX(8), iy, fh.icon24, iconSize);
            // File rows carry the name over the parent path, so
            // same-named files stay distinguishable.
            RECT nameRect = {r.left + SX(8) + iconSize + SX(12), r.top + SY(2),
                             r.right - SX(64), r.top + SY(22)};
            SelectObject(dc, s->fontBody);
            SetTextColor(dc, t.text);
            DrawText(dc, fh.name.c_str(), -1, &nameRect,
                     DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
            RECT pathRect = {nameRect.left, r.top + SY(22), r.right - SX(64), r.bottom - SY(2)};
            SelectObject(dc, s->fontSmall);
            SetTextColor(dc, t.textDim);
            DrawText(dc, fh.path.c_str(), -1, &pathRect,
                     DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
            DrawText(dc, fh.isDir ? TEXT("文件夹") : TEXT("文件"), -1, &tagRect,
                     DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        }
    }
    RestoreDC(dc, clipSaved);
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

    // Footer carries only the identity and the power button; 设置 is
    // reached through the pinned 设置 app, all-apps and search.
    RECT powerBtn = PowerButtonRect(s);
    bool selPower = s->section == SEC_FOOTER;
    if (selPower || s->hoverFooter == 1)
        FillRoundRect(dc, powerBtn, SX(8), selPower ? t.pressed : t.hover);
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
    MicpeStrokeRoundRectAA(dc, full, SX(t.radius), t.border, 1);
    // search box surface (the EDIT child paints its own text inside)
    RECT search = SearchRect(s);
    FillRoundRect(dc, search, SX(6), t.searchBg);
    RECT glyph = {search.left + SX(4), search.top, search.left + SX(32), search.bottom};
    DrawSearchGlyph(dc, glyph, t.textDim);
    if (s->section == SEC_SEARCH) {
        StrokeRoundRect(dc, search, SX(6), t.accent);
    }

    if (s->page == PAGE_HOME)
        DrawHome(dc, s);
    else if (s->page == PAGE_ALL)
        DrawAllApps(dc, s);
    else
        DrawSearch(dc, s);
    // press-drag ghost (All-Apps / search rows dragged toward
    // the desktop): icon + name pill following the pointer.
    if (s->pressDragging && s->pressPage != 0) {
        HICON ghostIcon = NULL;
        String ghostName;
        if (s->pressPage == 1) {
            const SmEntry &e = CellEntry(s, s->allRows[s->pressRow].entry);
            ghostIcon = e.icon24;
            ghostName = e.name;
        } else if (SearchRowIsFile(s, s->pressRow)) {
            const SmFileHit &fh = s->fileHits[s->pressRow - (int)s->searchHits.size()];
            ghostIcon = fh.icon24;
            ghostName = fh.name;
        } else {
            const SmEntry &e = CellEntry(s, s->searchHits[s->pressRow]);
            ghostIcon = e.icon24;
            ghostName = e.name;
        }
        RECT ghost = {s->dragPt.x - SX(90), s->dragPt.y - SY(18),
                      s->dragPt.x + SX(90), s->dragPt.y + SY(18)};
        FillRoundRect(dc, ghost, SX(8), t.hover);
        StrokeRoundRect(dc, ghost, SX(8), t.accent);
        int iconSize = SX(SM_ALL_ICON);
        if (ghostIcon)
            DrawEntryIcon(dc, ghost.left + SX(8), ghost.top + (SY(36) - iconSize) / 2,
                          ghostIcon, iconSize);
        SelectObject(dc, s->fontBody);
        SetTextColor(dc, t.text);
        RECT nameRect = {ghost.left + SX(40), ghost.top, ghost.right - SX(6), ghost.bottom};
        DrawText(dc, ghostName.c_str(), -1, &nameRect,
                 DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
    }
    DrawFooter(dc, s);
}

// ---------------------------------------------------------------------------
// hit testing (returns -1 for none)
// ---------------------------------------------------------------------------

bool PtIn(const RECT &r, POINT pt)
{
    return pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom;
}

// Section cell under the pointer. On success *secOut/*posOut hold
// the cell coordinates.
bool HitSectionCell(SmState *s, POINT pt, int *secOut, int *posOut)
{
    RECT area = SectionsAreaRect(s);
    if (!PtIn(area, pt))
        return false;
    int contentY = pt.y - area.top + s->scrollPinned;
    for (size_t sec = 0; sec < s->sections.size(); ++sec) {
        int top = SectionBlockTop(s, (int)sec);
        int gridTop = top + SY(SM_SECTION_TITLE_H);
        int gridBottom = gridTop + SectionContentH(s, (int)sec);
        if (contentY < gridTop || contentY >= gridBottom)
            continue;
        int count = SectionCellCount(s, (int)sec);
        if (count <= 0)
            return false; // empty-section hint row, not a cell
        int col = (pt.x - area.left) / SX(SM_CELL_W);
        int row = (contentY - gridTop) / SY(SM_CELL_H);
        if (col < 0 || col >= SM_GRID_COLS || row < 0)
            return false;
        int pos = row * SM_GRID_COLS + col;
        if (pos >= count)
            return false;
        if (secOut) *secOut = (int)sec;
        if (posOut) *posOut = pos;
        return true;
    }
    return false;
}

// Section title row under the pointer.
int HitSectionTitle(SmState *s, POINT pt)
{
    RECT area = SectionsAreaRect(s);
    if (!PtIn(area, pt))
        return -1;
    int contentY = pt.y - area.top + s->scrollPinned;
    for (size_t sec = 0; sec < s->sections.size(); ++sec) {
        int top = SectionBlockTop(s, (int)sec);
        if (contentY >= top && contentY < top + SY(SM_SECTION_TITLE_H))
            return (int)sec;
    }
    return -1;
}

// Drag drop target for a pointer position. Insertion semantics:
// *posOut is the index the dragged app would occupy before removal
// (0..count); dropping on a title row appends to that section
// (*onTitleOut=true, pos=count); the gap under a grid also appends
// to that section. Positions above/below the scroll area clamp to
// the first/last section so a drag never loses its target.
bool HitDropTarget(SmState *s, POINT pt, int *secOut, int *posOut, bool *onTitleOut)
{
    if (s->sections.empty())
        return false;
    RECT area = SectionsAreaRect(s);
    int contentY = pt.y - area.top + s->scrollPinned;
    if (contentY < 0) {
        if (secOut) *secOut = 0;
        if (posOut) *posOut = 0;
        if (onTitleOut) *onTitleOut = false;
        return true;
    }
    for (size_t sec = 0; sec < s->sections.size(); ++sec) {
        int top = SectionBlockTop(s, (int)sec);
        int titleBottom = top + SY(SM_SECTION_TITLE_H);
        int contentBottom = titleBottom + SectionContentH(s, (int)sec);
        int blockBottom = top + SectionBlockH(s, (int)sec);
        int count = SectionCellCount(s, (int)sec);
        if (contentY < titleBottom) {
            if (secOut) *secOut = (int)sec;
            if (posOut) *posOut = count;
            if (onTitleOut) *onTitleOut = true;
            return true;
        }
        if (contentY < contentBottom) {
            if (secOut) *secOut = (int)sec;
            if (onTitleOut) *onTitleOut = false;
            if (count <= 0) {
                if (posOut) *posOut = 0;
                return true;
            }
            int cellW = SX(SM_CELL_W);
            int col = (pt.x - area.left) / cellW;
            if (col < 0) col = 0;
            if (col >= SM_GRID_COLS) col = SM_GRID_COLS - 1;
            int within = (pt.x - area.left) - col * cellW;
            int insertCol = col + (within > cellW / 2 ? 1 : 0);
            int row = (contentY - titleBottom) / SY(SM_CELL_H);
            int pos = row * SM_GRID_COLS + insertCol;
            if (pos < 0) pos = 0;
            if (pos > count) pos = count;
            if (posOut) *posOut = pos;
            return true;
        }
        if (contentY < blockBottom) {
            if (secOut) *secOut = (int)sec;
            if (posOut) *posOut = count;
            if (onTitleOut) *onTitleOut = false;
            return true;
        }
    }
    int last = (int)s->sections.size() - 1;
    if (secOut) *secOut = last;
    if (posOut) *posOut = SectionCellCount(s, last);
    if (onTitleOut) *onTitleOut = false;
    return true;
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
    return idx >= 0 && idx < SearchRowCount(s) ? idx : -1;
}

// 1 power, 2 all-apps button, 3 back button, -1 none
int HitFooter(SmState *s, POINT pt)
{
    if (PtIn(PowerButtonRect(s), pt)) return 1;
    if (s->page == PAGE_HOME && PtIn(AllAppsButtonRect(s), pt)) return 2;
    if (s->page == PAGE_ALL && PtIn(BackButtonRect(s), pt)) return 3;
    return -1;
}

// Section block under the pointer (title + content + trailing
// gap, the same contiguous blocks hit testing and drop targeting
// walk). -1 when the point is outside every block (including
// outside the sections scroll area).
int HitSectionBlock(SmState *s, POINT pt)
{
    RECT area = SectionsAreaRect(s);
    if (!PtIn(area, pt))
        return -1;
    int contentY = pt.y - area.top + s->scrollPinned;
    for (size_t sec = 0; sec < s->sections.size(); ++sec) {
        int top = SectionBlockTop(s, (int)sec);
        if (contentY >= top && contentY < top + SectionBlockH(s, (int)sec))
            return (int)sec;
    }
    return -1;
}


// ---------------------------------------------------------------------------
// actions
// ---------------------------------------------------------------------------

void BeginSectionEdit(SmState *s, int sec);
void CommitSectionEdit(SmState *s, bool save);
void LayoutSectionEdit(SmState *s);

void HideMenu(SmState *s, bool fromActivationLoss)
{
    if (!s || !s->hwnd || !IsWindowVisible(s->hwnd))
        return;
    // A hidden menu runs no traversal: cancel the file search so
    // workers stop touching the disk behind the user's back.
    CancelFileSearch(s);
    // Persist an in-progress rename instead of losing it on hide.
    if (s->editSec >= 0)
        CommitSectionEdit(s, true);
    s->dragCandidate = false;
    s->dragging = false;
    s->dropSec = -1;
    s->pressPage = 0;
    s->pressRow = -1;
    s->pressDragging = false;
    s->rbtnArmed = false;
    if (GetCapture() == s->hwnd)
        ReleaseCapture();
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

// File hits open through the same core open chain as a desktop
// double-click: by PIDL, so folders route into the core file
// window and files invoke their registered verb.
void LaunchFileHit(SmState *s, const SmFileHit &hit)
{
    SHELLEXECUTEINFO sei = {0};
    sei.cbSize = sizeof(sei);
    sei.fMask = SEE_MASK_NOCLOSEPROCESS;
    sei.hwnd = s->hwndBar ? s->hwndBar : s->hwnd;
    sei.nShow = SW_SHOWNORMAL;
    LPITEMIDLIST pidl = ILCreateFromPath(hit.path.c_str());
    if (pidl) {
        sei.fMask |= SEE_MASK_IDLIST;
        sei.lpIDList = pidl;
    } else {
        sei.lpFile = hit.path.c_str();
    }
    BOOL ok = ShellExecuteEx(&sei);
    DWORD err = ok ? ERROR_SUCCESS : GetLastError();
    if (sei.hProcess)
        CloseHandle(sei.hProcess);
    if (pidl)
        ILFree(pidl);
    SmLog(TEXT("filesearch launch name=%s path=%s ok=%d err=%lu"),
          hit.name.c_str(), hit.path.c_str(), ok ? 1 : 0, err);
    HideMenu(s, false);
    if (!ok) {
        TCHAR msg[512];
        _sntprintf(msg, COUNTOF(msg), TEXT("无法打开“%s”（错误 %lu）。详情见 %%TEMP%%\\micpe-open.log。"),
                   hit.name.c_str(), err);
        MessageBox(sei.hwnd, msg, TEXT("MICPE-Shell"), MB_OK | MB_ICONWARNING);
    }
}

void LaunchSearchRow(SmState *s, int row)
{
    if (row < 0 || row >= SearchRowCount(s))
        return;
    if (SearchRowIsFile(s, row))
        LaunchFileHit(s, s->fileHits[row - (int)s->searchHits.size()]);
    else
        LaunchHit(s, s->searchHits[row]);
}

// Right-click menu for a file hit: open, or open the containing
// folder with the item selected (SHOpenFolderAndSelectItems,
// the same route OpenFileLocation uses for app entries).
CtxMenuInterfaces *ResolveOwnIfs(HMENU, void *ctx);

void ShowFileMenu(SmState *s, const SmFileHit &hit, POINT screenPt)
{
    HMENU menu = CreatePopupMenu();
    if (!menu)
        return;
    AppendMenu(menu, MF_STRING, SM_ID_OPEN, TEXT("打开"));
    AppendMenu(menu, MF_STRING, SM_ID_OPENLOC, TEXT("打开所在位置"));
    s->menuOpen = true;
    UINT id = MicpeTrackWin11Menu(menu, screenPt.x, screenPt.y, s->hwnd, ResolveOwnIfs, NULL, 0);
    s->menuOpen = false;
    s->menuCloseTick = GetTickCount();
    DestroyMenu(menu);
    if (id == SM_ID_OPEN) {
        LaunchFileHit(s, hit);
    } else if (id == SM_ID_OPENLOC) {
        LPITEMIDLIST pidl = ILCreateFromPath(hit.path.c_str());
        if (pidl) {
            IShellFolder *parent = NULL;
            LPCITEMIDLIST child = NULL;
            HRESULT hr = SHBindToParent(pidl, IID_IShellFolder, (void **)&parent, &child);
            if (SUCCEEDED(hr) && parent) {
                LPITEMIDLIST parentPidl = ILClone(pidl);
                if (parentPidl) {
                    ILRemoveLastID(parentPidl);
                    hr = SHOpenFolderAndSelectItems(parentPidl, 1, &child, 0);
                    if (FAILED(hr))
                        SmLog(TEXT("filesearch openloc failed path=%s hr=0x%08lx"),
                              hit.path.c_str(), (long)hr);
                    ILFree(parentPidl);
                }
                parent->Release();
            }
            ILFree(pidl);
        }
        HideMenu(s, false);
    } else if (IsWindowVisible(s->hwnd)) {
        SetForegroundWindow(s->hwnd);
    }
}

void LaunchCell(SmState *s, int sec, int pos)
{
    if (sec < 0 || sec >= (int)s->sectionEntries.size())
        return;
    if (pos < 0 || pos >= SectionCellCount(s, sec))
        return;
    LaunchHit(s, s->sectionEntries[sec][pos]);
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

// ---------------------------------------------------------------------------
// section operations. Every mutation edits s->sections (config
// names), persists through SaveSections, then RebuildDerived
// re-resolves the cells. Unresolved config names (dead seeds) are
// preserved by name-based ops; MoveApp works in resolved-cell space
// and re-appends unresolved names so they survive reordering.
// ---------------------------------------------------------------------------

String TrimSectionName(LPCTSTR text)
{
    String out;
    if (!text)
        return out;
    size_t len = _tcslen(text);
    size_t begin = 0;
    while (begin < len && (text[begin] == TEXT(' ') || text[begin] == TEXT('\t') ||
                           text[begin] == TEXT('\r') || text[begin] == TEXT('\n')))
        ++begin;
    size_t end = len;
    while (end > begin && (text[end - 1] == TEXT(' ') || text[end - 1] == TEXT('\t') ||
                           text[end - 1] == TEXT('\r') || text[end - 1] == TEXT('\n')))
        --end;
    if (end > begin)
        out = String(text + begin, (int)(end - begin));
    return out;
}

void PinToSection(SmState *s, int code, int sec)
{
    if (sec < 0 || sec >= (int)s->sections.size())
        return;
    String name = CellEntry(s, code).name;
    String targetName = s->sections[sec].name;
    int fromPos = -1;
    int fromSec = FindNameSection(s, name.c_str(), &fromPos);
    String fromName = fromSec >= 0 ? s->sections[fromSec].name : String(TEXT("-"));
    if (fromSec == sec) {
        SmLog(TEXT("pin section=%s app=%s from=%s"), targetName.c_str(),
              name.c_str(), fromName.c_str());
        return;
    }
    if (fromSec >= 0)
        s->sections[fromSec].apps.erase(s->sections[fromSec].apps.begin() + fromPos);
    s->sections[sec].apps.push_back(name);
    SaveSections(s->sections);
    SmLog(TEXT("pin section=%s app=%s from=%s"), targetName.c_str(),
          name.c_str(), fromName.c_str());
    s->selSec = sec;
    s->selPos = SectionCellCount(s, sec);
    RebuildDerived(s);
    s->selSec = sec;
    s->selPos = SectionCellCount(s, sec) - 1;
    ClampSelection(s);
    InvalidateRect(s->hwnd, NULL, FALSE);
}

void UnpinApp(SmState *s, int code)
{
    String name = CellEntry(s, code).name;
    int pos = -1;
    int sec = FindNameSection(s, name.c_str(), &pos);
    if (sec < 0) {
        SmLog(TEXT("unpin noop app=%s"), name.c_str());
        return;
    }
    String secName = s->sections[sec].name;
    s->sections[sec].apps.erase(s->sections[sec].apps.begin() + pos);
    SaveSections(s->sections);
    SmLog(TEXT("unpin section=%s app=%s"), secName.c_str(), name.c_str());
    RebuildDerived(s);
    InvalidateRect(s->hwnd, NULL, FALSE);
}

// Rebuilds one section's config apps from its resolved cells,
// re-appending config names that resolve to nothing in this image.
void SyncSectionAppsFromCells(SmState *s, int sec, const std::vector<String> &oldApps)
{
    std::vector<String> apps;
    for (size_t i = 0; i < s->sectionEntries[sec].size(); ++i)
        apps.push_back(CellEntry(s, s->sectionEntries[sec][i]).name);
    for (size_t i = 0; i < oldApps.size(); ++i) {
        int code = 0;
        if (!FindEntryCodeByName(s, oldApps[i].c_str(), &code) &&
            !NameInNames(apps, oldApps[i].c_str()))
            apps.push_back(oldApps[i]);
    }
    s->sections[sec].apps = apps;
}

// Moves a cell. toPos uses pre-removal insertion semantics (the
// HitDropTarget contract); the same-section forward case adjusts by
// one after removal.
void MoveApp(SmState *s, int fromSec, int fromPos, int toSec, int toPos)
{
    if (fromSec < 0 || fromSec >= (int)s->sectionEntries.size() ||
        toSec < 0 || toSec >= (int)s->sectionEntries.size())
        return;
    if (fromPos < 0 || fromPos >= SectionCellCount(s, fromSec))
        return;
    int toCount = SectionCellCount(s, toSec);
    if (toPos < 0) toPos = 0;
    if (toPos > toCount) toPos = toCount;
    String name = CellEntry(s, s->sectionEntries[fromSec][fromPos]).name;
    String fromName = s->sections[fromSec].name;
    String toName = s->sections[toSec].name;
    if (fromSec == toSec && (toPos == fromPos || toPos == fromPos + 1)) {
        SmLog(TEXT("move noop app=%s section=%s pos=%d"), name.c_str(),
              fromName.c_str(), fromPos);
        return;
    }
    std::vector<String> oldFromApps = s->sections[fromSec].apps;
    std::vector<String> oldToApps = s->sections[toSec].apps;
    int code = s->sectionEntries[fromSec][fromPos];
    s->sectionEntries[fromSec].erase(s->sectionEntries[fromSec].begin() + fromPos);
    int insertPos = toPos;
    if (fromSec == toSec && fromPos < toPos)
        insertPos = toPos - 1;
    int newCount = SectionCellCount(s, toSec);
    if (insertPos < 0) insertPos = 0;
    if (insertPos > newCount) insertPos = newCount;
    s->sectionEntries[toSec].insert(s->sectionEntries[toSec].begin() + insertPos, code);
    SyncSectionAppsFromCells(s, fromSec, oldFromApps);
    if (toSec != fromSec)
        SyncSectionAppsFromCells(s, toSec, oldToApps);
    SaveSections(s->sections);
    SmLog(TEXT("move app=%s fromSection=%s toSection=%s pos=%d"), name.c_str(),
          fromName.c_str(), toName.c_str(), insertPos);
    s->selSec = toSec;
    s->selPos = insertPos;
    RebuildDerived(s);
    s->selSec = toSec;
    s->selPos = insertPos;
    ClampSelection(s);
    InvalidateRect(s->hwnd, NULL, FALSE);
}

String UniqueNewSectionName(SmState *s)
{
    String base = TEXT("新分区");
    for (int n = 1;; ++n) {
        String candidate = base;
        if (n > 1) {
            TCHAR buf[64];
            _sntprintf(buf, COUNTOF(buf), TEXT("新分区 %d"), n);
            candidate = buf;
        }
        bool taken = false;
        for (size_t i = 0; i < s->sections.size(); ++i) {
            if (_tcsicmp(s->sections[i].name.c_str(), candidate.c_str()) == 0) {
                taken = true;
                break;
            }
        }
        if (!taken)
            return candidate;
    }
}

// Creates an empty section; returns its index. Does not start the
// rename edit (callers decide).
int AddSectionInternal(SmState *s)
{
    SmSectionData sec;
    sec.name = UniqueNewSectionName(s);
    s->sections.push_back(sec);
    int idx = (int)s->sections.size() - 1;
    String name = sec.name;
    SaveSections(s->sections);
    SmLog(TEXT("section-add name=%s index=%d"), name.c_str(), idx);
    RebuildDerived(s);
    InvalidateRect(s->hwnd, NULL, FALSE);
    return idx;
}

void AddSection(SmState *s, bool beginEdit)
{
    int idx = AddSectionInternal(s);
    if (beginEdit)
        BeginSectionEdit(s, idx);
}

void RenameSection(SmState *s, int sec, LPCTSTR rawName)
{
    if (sec < 0 || sec >= (int)s->sections.size())
        return;
    String trimmed = TrimSectionName(rawName);
    String oldName = s->sections[sec].name;
    if (trimmed.empty()) {
        SmLog(TEXT("section-rename empty-kept index=%d name=%s"), sec, oldName.c_str());
        return;
    }
    if (_tcscmp(trimmed.c_str(), oldName.c_str()) == 0) {
        SmLog(TEXT("section-rename unchanged index=%d name=%s"), sec, oldName.c_str());
        return;
    }
    s->sections[sec].name = trimmed;
    SaveSections(s->sections);
    SmLog(TEXT("section-rename old=%s new=%s index=%d"), oldName.c_str(),
          trimmed.c_str(), sec);
    RebuildDerived(s);
    InvalidateRect(s->hwnd, NULL, FALSE);
}

// Deletes a section. Its apps move to the first remaining section
// (the default section) in order; the last remaining section cannot
// be deleted.
void DeleteSection(SmState *s, int sec)
{
    if (sec < 0 || sec >= (int)s->sections.size())
        return;
    String name = s->sections[sec].name;
    if (s->sections.size() <= 1) {
        SmLog(TEXT("section-delete denied last index=%d name=%s"), sec, name.c_str());
        return;
    }
    std::vector<String> moved = s->sections[sec].apps;
    s->sections.erase(s->sections.begin() + sec);
    String toName = s->sections[0].name;
    int movedCount = 0;
    for (size_t i = 0; i < moved.size(); ++i) {
        if (!NameInNames(s->sections[0].apps, moved[i].c_str())) {
            s->sections[0].apps.push_back(moved[i]);
            ++movedCount;
        }
    }
    SaveSections(s->sections);
    SmLog(TEXT("section-delete name=%s index=%d moved=%d to=%s"), name.c_str(),
          sec, movedCount, toName.c_str());
    s->selSec = 0;
    s->selPos = 0;
    RebuildDerived(s);
    InvalidateRect(s->hwnd, NULL, FALSE);
}

// ---------------------------------------------------------------------------
// inline section rename (EDIT child over the title row)
// ---------------------------------------------------------------------------

void EnsureSectionTitleVisible(SmState *s, int sec)
{
    RECT area = SectionsAreaRect(s);
    int viewH = area.bottom - area.top;
    int top = SectionBlockTop(s, sec);
    int bottom = top + SY(SM_SECTION_TITLE_H);
    if (top < s->scrollPinned)
        s->scrollPinned = top;
    else if (bottom > s->scrollPinned + viewH)
        s->scrollPinned = bottom - viewH;
    s->scrollPinned = ClampScroll(s->scrollPinned, SectionsContentH(s), viewH);
}

void LayoutSectionEdit(SmState *s)
{
    if (!s->hwndSecEdit || s->editSec < 0 ||
        s->editSec >= (int)s->sections.size())
        return;
    RECT title = SectionTitleRect(s, s->editSec);
    RECT input = {title.left + SX(6), title.top + SY(4),
                  title.right - SX(6), title.bottom - SY(4)};
    SetWindowPos(s->hwndSecEdit, NULL, input.left, input.top,
                 input.right - input.left, input.bottom - input.top,
                 SWP_NOZORDER | SWP_NOACTIVATE);
}

void BeginSectionEdit(SmState *s, int sec)
{
    if (!s->hwndSecEdit || sec < 0 || sec >= (int)s->sections.size())
        return;
    if (s->editSec == sec) {
        SetFocus(s->hwndSecEdit);
        return;
    }
    if (s->editSec >= 0)
        CommitSectionEdit(s, true);
    EnsureSectionTitleVisible(s, sec);
    s->editSec = sec;
    s->section = SEC_PINNED;
    LayoutSectionEdit(s);
    SetWindowText(s->hwndSecEdit, s->sections[sec].name.c_str());
    ShowWindow(s->hwndSecEdit, SW_SHOW);
    SetFocus(s->hwndSecEdit);
    SendMessage(s->hwndSecEdit, EM_SETSEL, 0, (LPARAM)-1);
    InvalidateRect(s->hwnd, NULL, FALSE);
}

void CommitSectionEdit(SmState *s, bool save)
{
    if (s->editSec < 0)
        return;
    int sec = s->editSec;
    // Clear first: hiding the EDIT fires WM_KILLFOCUS, which must not
    // re-enter the commit.
    s->editSec = -1;
    TCHAR buf[256] = TEXT("");
    if (s->hwndSecEdit) {
        GetWindowText(s->hwndSecEdit, buf, COUNTOF(buf));
        ShowWindow(s->hwndSecEdit, SW_HIDE);
    }
    if (save)
        RenameSection(s, sec, buf);
    else
        SmLog(TEXT("section-rename cancel index=%d"), sec);
    if (s->hwnd && IsWindowVisible(s->hwnd))
        SetFocus(s->hwnd);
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


// ---------------------------------------------------------------------------
// v0.7.6: left-drag to the desktop creates a shortcut. A drop is
// valid only over the desktop surface itself (Progman / DefView /
// its listview) -- never over the taskbar, another window, or the
// start menu -- and only a completed LEFT drag creates anything.
// ---------------------------------------------------------------------------

bool IsDesktopPoint(POINT screenPt)
{
    HWND w = WindowFromPoint(screenPt);
    for (int depth = 0; w && depth < 6; ++depth) {
        TCHAR cls[64] = TEXT("");
        GetClassName(w, cls, 64);
        if (!_tcscmp(cls, TEXT("Progman")) || !_tcscmp(cls, TEXT("SHELLDLL_DefView")))
            return true;
        if (!_tcscmp(cls, TEXT("Shell_TrayWnd")) || !_tcscmp(cls, MICPE_STARTMENU_CLASS) ||
            !_tcscmp(cls, TEXT("MicpeContextMenu")))
            return false;
        w = GetParent(w);
    }
    return false;
}

bool CreateDesktopShortcut(SmState *s, int code)
{
    const SmEntry &entry = CellEntry(s, code);
    String name = entry.name;
    String target;
    String iconPath;
    int iconIndex = 0;
    if (!entry.linkPath.empty()) {
        target = ResolveLinkTargetPath(entry.linkPath.c_str());
        if (target.empty())
            target = entry.linkPath;
        // keep the source shortcut's icon location when it has one
        IShellLink *link = NULL;
        if (SUCCEEDED(CoCreateInstance(CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER,
                                       IID_IShellLink, (void **)&link)) && link) {
            IPersistFile *persist = NULL;
            if (SUCCEEDED(link->QueryInterface(IID_IPersistFile, (void **)&persist)) && persist) {
                if (SUCCEEDED(persist->Load(entry.linkPath.c_str(), STGM_READ))) {
                    TCHAR ip[MAX_PATH] = TEXT("");
                    int idx = 0;
                    if (SUCCEEDED(link->GetIconLocation(ip, MAX_PATH, &idx)) && ip[0]) {
                        iconPath = ip;
                        iconIndex = idx;
                    }
                }
                persist->Release();
            }
            link->Release();
        }
    }
    if (target.empty()) {
        SmLog(TEXT("desktop-shortcut name=%s result=no-target"), name.c_str());
        return false;
    }
    TCHAR desktopDir[MAX_PATH] = TEXT("");
    if (!SHGetSpecialFolderPath(NULL, desktopDir, CSIDL_DESKTOPDIRECTORY, FALSE)) {
        SmLog(TEXT("desktop-shortcut name=%s result=no-desktop-dir"), name.c_str());
        return false;
    }
    String linkPath;
    for (int n = 1; n < 100; ++n) {
        TCHAR buf[MAX_PATH];
        if (n == 1)
            _sntprintf_s(buf, MAX_PATH, _TRUNCATE, TEXT("%s\\%s.lnk"), desktopDir, name.c_str());
        else
            _sntprintf_s(buf, MAX_PATH, _TRUNCATE, TEXT("%s\\%s (%d).lnk"), desktopDir, name.c_str(), n);
        if (GetFileAttributes(buf) == INVALID_FILE_ATTRIBUTES) {
            linkPath = buf;
            break;
        }
    }
    if (linkPath.empty())
        return false;
    IShellLink *link = NULL;
    bool ok = false;
    if (SUCCEEDED(CoCreateInstance(CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER,
                                   IID_IShellLink, (void **)&link)) && link) {
        link->SetPath(target.c_str());
        String workDir = target;
        size_t slash = workDir.rfind(TEXT('\\'));
        if (slash != String::npos)
            link->SetWorkingDirectory(workDir.substr(0, slash).c_str());
        if (!iconPath.empty())
            link->SetIconLocation(iconPath.c_str(), iconIndex);
        IPersistFile *persist = NULL;
        if (SUCCEEDED(link->QueryInterface(IID_IPersistFile, (void **)&persist)) && persist) {
            ok = SUCCEEDED(persist->Save(linkPath.c_str(), TRUE));
            persist->Release();
        }
        link->Release();
    }
    SmLog(TEXT("desktop-shortcut name=%s result=%s path=%s"), name.c_str(),
          ok ? TEXT("created") : TEXT("failed"), linkPath.c_str());
    if (ok)
        SHChangeNotify(SHCNE_CREATE, SHCNF_PATH, linkPath.c_str(), NULL);
    return ok;
}

// Drop completion for a left drag that ended outside the menu:
// create the desktop shortcut only over the desktop itself.
bool FinishDesktopDrop(SmState *s, int code, POINT screenPt)
{
    if (!IsDesktopPoint(screenPt)) {
        SmLog(TEXT("desktop-drop code=%d result=invalid-target"), code);
        return false;
    }
    return CreateDesktopShortcut(s, code);
}

// Same drop for a file-search hit: the shortcut targets the file
// itself (user-initiated creation; the shell no longer seeds
// desktop shortcuts on its own — PECMD owns those, v0.7.8).
bool FinishDesktopDropFile(SmState *s, const SmFileHit &hit, POINT screenPt)
{
    if (!IsDesktopPoint(screenPt)) {
        SmLog(TEXT("desktop-drop file=%s result=invalid-target"), hit.path.c_str());
        return false;
    }
    String name = hit.name;
    if (!hit.isDir) {
        size_t dot = name.rfind(TEXT('.'));
        if (dot != String::npos && dot > 0)
            name = name.substr(0, dot);
    }
    TCHAR desktopDir[MAX_PATH] = TEXT("");
    if (!SHGetSpecialFolderPath(NULL, desktopDir, CSIDL_DESKTOPDIRECTORY, FALSE))
        return false;
    String linkPath;
    for (int n = 1; n < 100; ++n) {
        TCHAR buf[MAX_PATH];
        if (n == 1)
            _sntprintf_s(buf, MAX_PATH, _TRUNCATE, TEXT("%s\\%s.lnk"), desktopDir, name.c_str());
        else
            _sntprintf_s(buf, MAX_PATH, _TRUNCATE, TEXT("%s\\%s (%d).lnk"), desktopDir, name.c_str(), n);
        if (GetFileAttributes(buf) == INVALID_FILE_ATTRIBUTES) {
            linkPath = buf;
            break;
        }
    }
    if (linkPath.empty())
        return false;
    IShellLink *link = NULL;
    bool ok = false;
    if (SUCCEEDED(CoCreateInstance(CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER,
                                   IID_IShellLink, (void **)&link)) && link) {
        link->SetPath(hit.path.c_str());
        String workDir = hit.path;
        size_t slash = workDir.rfind(TEXT('\\'));
        if (slash != String::npos)
            link->SetWorkingDirectory(workDir.substr(0, slash).c_str());
        IPersistFile *persist = NULL;
        if (SUCCEEDED(link->QueryInterface(IID_IPersistFile, (void **)&persist)) && persist) {
            ok = SUCCEEDED(persist->Save(linkPath.c_str(), TRUE));
            persist->Release();
        }
        link->Release();
    }
    SmLog(TEXT("desktop-shortcut file=%s result=%s path=%s"), hit.path.c_str(),
          ok ? TEXT("created") : TEXT("failed"), linkPath.c_str());
    if (ok)
        SHChangeNotify(SHCNE_CREATE, SHCNF_PATH, linkPath.c_str(), NULL);
    return ok;
}

// Right-click menu: our verbs on top (open / open file location /
// 固定到分区 submenu / 取消固定), then the shell's own items from
// IContextMenu, obtained through SHBindToParent so the parent folder
// and child PIDL are the real ones. IContextMenu2/3 messages are
// forwarded by the menu surface through the resolver. Settings-page
// entries (code < 0) and entries whose shell chain fails still get
// the pin verbs; only the shell items are missing then.
void ShowEntryMenu(SmState *s, int code, POINT screenPt)
{
    String entryName = CellEntry(s, code).name;
    SmLog(TEXT("entry menu: open name=%s code=%d"), entryName.c_str(), code);
    bool isSettingsEntry = code < 0;
    LPITEMIDLIST pidl = NULL;
    IContextMenu *pcm = NULL;
    CtxMenuInterfaces ifs;
    bool haveShell = false;
    HMENU menu = CreatePopupMenu();
    if (!menu)
        return;
    if (!isSettingsEntry) {
        const SmEntry &entry = s->entries[code];
        pidl = entry.pidl ? ILClone(entry.pidl) : ILCreateFromPath(entry.linkPath.c_str());
        if (!pidl) {
            SmLog(TEXT("context menu: no pidl for %s"), entryName.c_str());
        } else {
            IShellFolder *parent = NULL;
            LPCITEMIDLIST child = NULL;
            HRESULT hr = SHBindToParent(pidl, IID_IShellFolder, (void **)&parent, &child);
            if (SUCCEEDED(hr) && parent) {
                hr = parent->GetUIObjectOf(s->hwnd, 1, &child, IID_IContextMenu, NULL, (void **)&pcm);
                parent->Release();
            }
            if (FAILED(hr) || !pcm) {
                SmLog(TEXT("context menu: GetUIObjectOf failed name=%s hr=0x%08lx"),
                      entryName.c_str(), (long)hr);
                pcm = NULL;
            } else {
                pcm = ifs.query_interfaces(pcm);
                hr = pcm->QueryContextMenu(menu, 0, SM_ID_SHELL_FIRST, SM_ID_SHELL_LAST, CMF_NORMAL);
                if (FAILED(hr))
                    SmLog(TEXT("context menu: QueryContextMenu failed name=%s hr=0x%08lx"),
                          entryName.c_str(), (long)hr);
                haveShell = true;
            }
        }
    }
    int curSec = FindNameSection(s, entryName.c_str(), NULL);
    if (haveShell && GetMenuItemCount(menu) > 0)
        InsertMenu(menu, 0, MF_BYPOSITION | MF_SEPARATOR, 0, NULL);
    if (curSec >= 0)
        InsertMenu(menu, 0, MF_BYPOSITION | MF_STRING, SM_ID_UNPIN, TEXT("取消固定"));
    HMENU sub = CreatePopupMenu();
    if (sub) {
        for (size_t i = 0; i < s->sections.size() &&
                           SM_ID_PINSEC_FIRST + (int)i <= SM_ID_PINSEC_LAST; ++i) {
            UINT flags = MF_STRING | ((int)i == curSec ? MF_CHECKED : 0);
            AppendMenu(sub, flags, SM_ID_PINSEC_FIRST + (UINT)i,
                       s->sections[i].name.c_str());
        }
        AppendMenu(sub, MF_SEPARATOR, 0, NULL);
        AppendMenu(sub, MF_STRING, SM_ID_SEC_ADD, TEXT("新建分区"));
        InsertMenu(menu, 0, MF_BYPOSITION | MF_POPUP, (UINT_PTR)sub, TEXT("固定到分区"));
    }
    if (!isSettingsEntry && !s->entries[code].linkPath.empty())
        InsertMenu(menu, 0, MF_BYPOSITION | MF_STRING, SM_ID_OPENLOC, TEXT("打开文件位置"));
    InsertMenu(menu, 0, MF_BYPOSITION | MF_STRING, SM_ID_OPEN, TEXT("打开"));
    SetMenuDefaultItem(menu, SM_ID_OPEN, FALSE);

    s->menuOpen = true;
    SmLog(TEXT("entry menu: track name=%s shell=%d items=%d"),
          entryName.c_str(), haveShell ? 1 : 0, GetMenuItemCount(menu));
    UINT id = MicpeTrackWin11Menu(menu, screenPt.x, screenPt.y, s->hwnd,
                                  ResolveOwnIfs, haveShell ? &ifs : NULL,
                                  haveShell ? SM_ID_SHELL_FIRST : 0);
    s->menuOpen = false;
    s->menuCloseTick = GetTickCount();
    if (haveShell)
        ifs.reset();
    DestroyMenu(menu); // also destroys the pin submenu

    if (id == SM_ID_OPEN) {
        LaunchHit(s, code);
    } else if (id == SM_ID_OPENLOC) {
        OpenFileLocation(s, s->entries[code]);
    } else if (id == SM_ID_UNPIN) {
        UnpinApp(s, code);
        if (IsWindowVisible(s->hwnd))
            SetForegroundWindow(s->hwnd);
    } else if (id >= SM_ID_PINSEC_FIRST && id <= SM_ID_PINSEC_LAST) {
        PinToSection(s, code, (int)(id - SM_ID_PINSEC_FIRST));
        if (IsWindowVisible(s->hwnd))
            SetForegroundWindow(s->hwnd);
    } else if (id == SM_ID_SEC_ADD) {
        int idx = AddSectionInternal(s);
        PinToSection(s, code, idx);
        BeginSectionEdit(s, idx);
    } else if (haveShell && id >= SM_ID_SHELL_FIRST && id <= SM_ID_SHELL_LAST) {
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
        HRESULT hr = pcm->InvokeCommand((LPCMINVOKECOMMANDINFO)&cmi);
        if (FAILED(hr))
            SmLog(TEXT("context menu: InvokeCommand failed name=%s id=%u hr=0x%08lx"),
                  entryName.c_str(), id, (long)hr);
    } else if (IsWindowVisible(s->hwnd)) {
        SetForegroundWindow(s->hwnd);
    }
    if (pcm)
        pcm->Release();
    if (pidl)
        ILFree(pidl);
}

// Section-title menu: rename / new section / delete section.
// Also serves blank space inside a section block (non-cell,
// non-title), where the same three verbs apply to that section.
void ShowSectionMenu(SmState *s, int sec, POINT screenPt)
{
    if (sec < 0 || sec >= (int)s->sections.size())
        return;
    SmLog(TEXT("section-menu sec=%d"), sec);
    HMENU menu = CreatePopupMenu();
    if (!menu)
        return;
    AppendMenu(menu, MF_STRING, SM_ID_SEC_RENAME, TEXT("重命名分区"));
    AppendMenu(menu, MF_STRING, SM_ID_SEC_ADD, TEXT("新建分区"));
    AppendMenu(menu, MF_SEPARATOR, 0, NULL);
    UINT deleteFlags = MF_STRING | (s->sections.size() <= 1 ? MF_GRAYED : 0);
    AppendMenu(menu, deleteFlags, SM_ID_SEC_DELETE, TEXT("删除分区"));
    s->menuOpen = true;
    UINT id = MicpeTrackWin11Menu(menu, screenPt.x, screenPt.y, s->hwnd,
                                  ResolveOwnIfs, NULL, 0);
    s->menuOpen = false;
    s->menuCloseTick = GetTickCount();
    DestroyMenu(menu);
    if (id == SM_ID_SEC_RENAME) {
        BeginSectionEdit(s, sec);
    } else if (id == SM_ID_SEC_ADD) {
        AddSection(s, true);
    } else if (id == SM_ID_SEC_DELETE) {
        DeleteSection(s, sec);
        if (IsWindowVisible(s->hwnd))
            SetForegroundWindow(s->hwnd);
    } else if (IsWindowVisible(s->hwnd) && s->editSec < 0) {
        SetForegroundWindow(s->hwnd);
    }
}

// Blank section-area menu (outside every section block): the only
// verb that applies there is creating a section, which goes
// straight into the inline rename edit. `sec` is the block the
// caller hit, or -1 outside all blocks (the only current caller).
void ShowSectionAreaMenu(SmState *s, int sec, POINT screenPt)
{
    SmLog(TEXT("section-area-menu sec=%d"), sec);
    HMENU menu = CreatePopupMenu();
    if (!menu)
        return;
    AppendMenu(menu, MF_STRING, SM_ID_SEC_ADD, TEXT("新建分区"));
    s->menuOpen = true;
    UINT id = MicpeTrackWin11Menu(menu, screenPt.x, screenPt.y, s->hwnd,
                                  ResolveOwnIfs, NULL, 0);
    s->menuOpen = false;
    s->menuCloseTick = GetTickCount();
    DestroyMenu(menu);
    if (id == SM_ID_SEC_ADD) {
        AddSection(s, true);
    } else if (IsWindowVisible(s->hwnd) && s->editSec < 0) {
        SetForegroundWindow(s->hwnd);
    }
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
    LayoutSectionEdit(s);
    return true;
}

HFONT MakeFont(int pxHeight, int weight)
{
    LOGFONT lf = {0};
    lf.lfHeight = -pxHeight;
    lf.lfWeight = weight;
    lf.lfCharSet = DEFAULT_CHARSET;
    lf.lfQuality = CLEARTYPE_QUALITY; // smooth text even where the PE image has font smoothing off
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
    // v0.7.8: settings entries carry the built-in Fluent gear.
    // One prototype per size is loaded and copied per entry,
    // since every entry owns its icons (FreeEntryIcons destroys
    // them).
    {
        int sz32 = DPI_SX(SM_PIN_ICON);
        int sz24 = DPI_SX(SM_ALL_ICON);
        HICON proto32 = LoadSettingsPrototypeIcon(sz32);
        HICON proto24 = LoadSettingsPrototypeIcon(sz24);
        for (size_t i = 0; i < s->settings.size(); ++i) {
            HICON copy32 = proto32 ? (HICON)CopyImage(proto32, IMAGE_ICON, sz32, sz32, 0) : NULL;
            s->settings[i].icon32 = copy32 ? copy32 : BuiltinAppIcon(sz32);
            HICON copy24 = proto24 ? (HICON)CopyImage(proto24, IMAGE_ICON, sz24, sz24, 0) : NULL;
            s->settings[i].icon24 = copy24 ? copy24 : BuiltinAppIcon(sz24);
        }
        if (proto32)
            DestroyIcon(proto32);
        if (proto24)
            DestroyIcon(proto24);
    }
    RebuildDerived(s);
    s->scrollPinned = 0;
    s->scrollAll = 0;
    // Entry indices changed under any live search: re-run the
    // current query against the fresh index (also restarts the
    // file traversal for the new generation).
    if (s->page == PAGE_SEARCH && !s->searchQuery.empty())
        ApplySearch(s, s->searchQuery.c_str());
}

void ShowMenu(SmState *s)
{
    s->theme = LoadTheme();
    ReloadData(s);
    // Fresh open = fresh search state (the edit clear below also
    // routes through ApplySearch(""), which cancels any traversal
    // a previous open left behind).
    CancelFileSearch(s);
    FreeFileHits(s);
    s->searchHits.clear();
    s->searchQuery.clear();
    s->page = PAGE_HOME;
    s->section = SEC_SEARCH;
    s->selSec = 0;
    s->selPos = 0;
    ClampSelection(s);
    s->selSearch = 0;
    s->hoverSec = s->hoverPos = s->hoverTitleSec = -1;
    s->hoverAll = s->hoverSearch = s->hoverFooter = -1;
    s->editSec = -1;
    if (s->hwndSecEdit)
        ShowWindow(s->hwndSecEdit, SW_HIDE);
    s->dragCandidate = false;
    s->dragging = false;
    s->dropSec = -1;
    if (s->hwndEdit)
        SetWindowText(s->hwndEdit, TEXT(""));
    PlaceWindow(s);
    ShowWindow(s->hwnd, SW_SHOW);
    s->showTick = GetTickCount();
    SetForegroundWindow(s->hwnd);
    if (s->hwndEdit)
        SetFocus(s->hwndEdit);
    if (s->hwndBar)
        MicpeSyncStartButtonState(s->hwndBar, true);
    InvalidateRect(s->hwnd, NULL, FALSE);
    SmLog(TEXT("shown entries=%d sections=%d pinned=%d"),
          (int)s->entries.size(), (int)s->sections.size(), TotalPinnedCount(s));
}


// ---------------------------------------------------------------------------
// keyboard navigation (focus sections: search / pinned / all / results /
// footer, Tab cycles, arrows move inside a section)
// ---------------------------------------------------------------------------

void EnsureVisiblePinned(SmState *s)
{
    RECT area = SectionsAreaRect(s);
    int viewH = area.bottom - area.top;
    int row = s->selPos / SM_GRID_COLS;
    int top = SectionBlockTop(s, s->selSec) + SY(SM_SECTION_TITLE_H) +
              row * SY(SM_CELL_H);
    int bottom = top + SY(SM_CELL_H);
    if (top < s->scrollPinned)
        s->scrollPinned = top;
    else if (bottom > s->scrollPinned + viewH)
        s->scrollPinned = bottom - viewH;
    s->scrollPinned = ClampScroll(s->scrollPinned, SectionsContentH(s), viewH);
    LayoutSectionEdit(s);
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
        if (s->page == PAGE_SEARCH && SearchRowCount(s) > 0)
            LaunchSearchRow(s, s->selSearch);
        break;
    case SEC_PINNED:
        LaunchCell(s, s->selSec, s->selPos);
        break;
    case SEC_ALL:
        if (s->selAll >= 0 && s->selAll < (int)s->allRows.size() &&
            !s->allRows[s->selAll].isHeader)
            LaunchEntry(s, s->entries[s->allRows[s->selAll].entry]);
        break;
    case SEC_RESULTS:
        if (s->selSearch >= 0 && s->selSearch < SearchRowCount(s))
            LaunchSearchRow(s, s->selSearch);
        break;
    case SEC_FOOTER:
        ShowPowerMenu(s);
        break;
    }
}

void HandleEscape(SmState *s)
{
    if (s->editSec >= 0) {
        CommitSectionEdit(s, false);
        return;
    }
    if (s->dragging || s->dragCandidate) {
        s->dragging = false;
        s->dragCandidate = false;
        s->dropSec = -1;
        if (GetCapture() == s->hwnd)
            ReleaseCapture();
        InvalidateRect(s->hwnd, NULL, FALSE);
        return;
    }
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
    case VK_F2:
        if (s->section == SEC_PINNED && s->page == PAGE_HOME)
            BeginSectionEdit(s, s->selSec);
        return true;
    case VK_DELETE:
        if (s->section == SEC_PINNED && s->page == PAGE_HOME &&
            s->selPos < SectionCellCount(s, s->selSec)) {
            UnpinApp(s, s->sectionEntries[s->selSec][s->selPos]);
            EnsureVisiblePinned(s);
        }
        return true;
    case VK_DOWN:
        if (s->section == SEC_SEARCH) {
            if (s->page == PAGE_HOME) {
                if (TotalPinnedCount(s) > 0) { SetSection(s, SEC_PINNED); ClampSelection(s); EnsureVisiblePinned(s); }
                else SetSection(s, SEC_FOOTER);
            }
            else if (s->page == PAGE_ALL) { s->selAll = FirstAppRow(s); SetSection(s, SEC_ALL); EnsureVisibleAll(s); }
            else { SetSection(s, SEC_RESULTS); EnsureVisibleSearch(s); }
        } else if (s->section == SEC_PINNED) {
            int count = SectionCellCount(s, s->selSec);
            int next = s->selPos + SM_GRID_COLS;
            if (next < count) {
                s->selPos = next;
            } else {
                int sec = StepNonEmptySection(s, s->selSec + 1, 1);
                if (sec >= 0) {
                    int col = s->selPos % SM_GRID_COLS;
                    int ncount = SectionCellCount(s, sec);
                    s->selSec = sec;
                    s->selPos = col < ncount ? col : ncount - 1;
                }
            }
            EnsureVisiblePinned(s);
        } else if (s->section == SEC_ALL) {
            s->selAll = StepAppRow(s, s->selAll, 1);
            EnsureVisibleAll(s);
        } else if (s->section == SEC_RESULTS) {
            if (s->selSearch + 1 < SearchRowCount(s)) ++s->selSearch;
            EnsureVisibleSearch(s);
        }
        InvalidateRect(s->hwnd, NULL, FALSE);
        return true;
    case VK_UP:
        if (s->section == SEC_PINNED) {
            int next = s->selPos - SM_GRID_COLS;
            if (next >= 0) {
                s->selPos = next;
            } else {
                int sec = StepNonEmptySection(s, s->selSec - 1, -1);
                if (sec < 0) { SetSection(s, SEC_SEARCH); return true; }
                int col = s->selPos % SM_GRID_COLS;
                int ncount = SectionCellCount(s, sec);
                int lastRowStart = ((ncount - 1) / SM_GRID_COLS) * SM_GRID_COLS;
                int pos = lastRowStart + col;
                s->selSec = sec;
                s->selPos = pos < ncount ? pos : ncount - 1;
            }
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
            if (s->page == PAGE_HOME) {
                if (TotalPinnedCount(s) > 0) { SetSection(s, SEC_PINNED); ClampSelection(s); }
                else SetSection(s, SEC_SEARCH);
            }
            else if (s->page == PAGE_ALL) SetSection(s, SEC_ALL);
            else SetSection(s, SEC_RESULTS);
            return true;
        }
        InvalidateRect(s->hwnd, NULL, FALSE);
        return true;
    case VK_LEFT:
        if (s->section == SEC_PINNED) {
            if (s->selPos > 0) {
                --s->selPos;
            } else {
                int sec = StepNonEmptySection(s, s->selSec - 1, -1);
                if (sec >= 0) {
                    s->selSec = sec;
                    s->selPos = SectionCellCount(s, sec) - 1;
                }
            }
            EnsureVisiblePinned(s);
        }
        InvalidateRect(s->hwnd, NULL, FALSE);
        return true;
    case VK_RIGHT:
        if (s->section == SEC_PINNED) {
            if (s->selPos + 1 < SectionCellCount(s, s->selSec)) {
                ++s->selPos;
            } else {
                int sec = StepNonEmptySection(s, s->selSec + 1, 1);
                if (sec >= 0) {
                    s->selSec = sec;
                    s->selPos = 0;
                }
            }
            EnsureVisiblePinned(s);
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

LRESULT CALLBACK SecEditProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp)
{
    SmState *s = g_sm;
    if (s && s->editSec >= 0) {
        if (msg == WM_KEYDOWN) {
            // Enter commits on WM_CHAR below, not here: an IME
            // candidate-confirm Enter must not submit the rename
            // mid-composition (it produces composed WM_CHARs, never
            // a '\r'). Swallow the keydown so the single-line EDIT
            // does not beep.
            if (wp == VK_RETURN)
                return 0;
            if (wp == VK_TAB) {
                CommitSectionEdit(s, true);
                return 0;
            }
            if (wp == VK_ESCAPE) {
                CommitSectionEdit(s, false);
                return 0;
            }
        }
        if (msg == WM_CHAR && wp == VK_RETURN) {
            CommitSectionEdit(s, true);
            return 0;
        }
        if (msg == WM_CHAR && (wp == VK_ESCAPE || wp == VK_TAB))
            return 0;
        if (msg == WM_KILLFOCUS) {
            // Commit, then let the EDIT proc finish its own
            // focus-loss cleanup (caret teardown).
            CommitSectionEdit(s, true);
        }
    }
    return CallWindowProc(s && s->secEditProc ? s->secEditProc : DefWindowProc,
                          hwnd, msg, wp, lp);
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
            if (s->editSec >= 0)
                CommitSectionEdit(s, true);
            ReloadData(s);
            PlaceWindow(s);
            InvalidateRect(hwnd, NULL, FALSE);
        }
        return 0;
    }

    switch (msg) {
    case WM_CLOSE:
        // Alt+F4 closes the menu only; never destroy the window or
        // fall through to the desktop shutdown path.
        HideMenu(s, false);
        return 0;
    case WM_SYSCOMMAND:
        if ((wp & 0xFFF0) == SC_CLOSE) {
            HideMenu(s, false);
            return 0;
        }
        return DefWindowProc(hwnd, msg, wp, lp);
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
            // v0.7.1: Chinese search cue, same wording as Win11 zh-CN.
            // Log the set result for the CI gate: EM_GETCUEBANNER
            // readbacks (cross-process and in-process alike) proved
            // unreliable on the runner, so the gate uses this log line
            // plus screenshot pixels of the rendered cue.
            LRESULT cueRet = SendMessage(s->hwndEdit, EM_SETCUEBANNER, TRUE,
                                         (LPARAM)TEXT("搜索应用、设置和文档"));
            SmLog(TEXT("search cue=%s ret=%d"),
                  TEXT("搜索应用、设置和文档"), (int)cueRet);
        }
        s->hwndSecEdit = CreateWindowEx(0, TEXT("EDIT"), TEXT(""),
                                        WS_CHILD | ES_LEFT | ES_AUTOHSCROLL,
                                        0, 0, 10, 10, hwnd, NULL, GetModuleHandle(NULL), NULL);
        if (s->hwndSecEdit) {
            s->secEditProc = (WNDPROC)SetWindowLongPtr(s->hwndSecEdit, GWLP_WNDPROC, (LONG_PTR)SecEditProc);
            SendMessage(s->hwndSecEdit, WM_SETFONT, (WPARAM)s->fontGroup, TRUE);
            SendMessage(s->hwndSecEdit, EM_LIMITTEXT, 64, 0);
        }
        return 0;
    }
    case WM_DESTROY:
        s->hwnd = NULL;
        s->hwndEdit = NULL;
        s->hwndSecEdit = NULL;
        if (s->fontTitle) DeleteObject(s->fontTitle);
        if (s->fontBody) DeleteObject(s->fontBody);
        if (s->fontSmall) DeleteObject(s->fontSmall);
        if (s->fontGroup) DeleteObject(s->fontGroup);
        FreeEntryIcons(s->entries);
        FreeEntryIcons(s->settings);
        FreeFileHits(s);
        if (s->backBmp) {
            DeleteObject(s->backBmp);
            s->backBmp = NULL;
            s->backW = s->backH = 0;
        }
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
        // Persistent back buffer: no bitmap allocation per paint.
        // PaintWindow runs clipped to the invalidated rect, so a
        // scroll tick redraws only the exposed strip (rows are
        // already viewport-culled in the Draw* passes) and the
        // blit copies just that rect.
        if (!s->backBmp || s->backW != s->winW || s->backH != s->winH) {
            if (s->backBmp)
                DeleteObject(s->backBmp);
            s->backBmp = CreateCompatibleBitmap(dc, s->winW, s->winH);
            s->backW = s->winW;
            s->backH = s->winH;
        }
        HDC mem = CreateCompatibleDC(dc);
        HGDIOBJ oldBmp = SelectObject(mem, s->backBmp);
        RECT dirty = ps.rcPaint;
        int saved = SaveDC(mem);
        IntersectClipRect(mem, dirty.left, dirty.top, dirty.right, dirty.bottom);
        PaintWindow(mem, s);
        RestoreDC(mem, saved);
        BitBlt(dc, dirty.left, dirty.top, dirty.right - dirty.left,
               dirty.bottom - dirty.top, mem, dirty.left, dirty.top, SRCCOPY);
        SelectObject(mem, oldBmp);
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
    case WM_SM_FILESEARCH_DONE: {
        // wParam = generation, lParam = WalkState* (owned here now).
        WalkState *w = (WalkState *)lp;
        LONG gen = (LONG)wp;
        if (w && gen == s->searchGen && s->page == PAGE_SEARCH) {
            FreeFileHits(s);
            s->fileHits = w->results;
            // Icons load on the UI thread through the same
            // direct-read cache as app entries: the file's own
            // icon resource for executables/links, the built-in
            // by type otherwise.
            int iconSize = DPI_SX(SM_ALL_ICON);
            for (size_t i = 0; i < s->fileHits.size(); ++i) {
                SmFileHit &fh = s->fileHits[i];
                fh.icon24 = NULL;
                if (!IconForceFallback()) {
                    String low = LowerStr(fh.path.c_str());
                    bool direct = fh.isDir == false &&
                        (low.size() >= 4 &&
                         (low.compare(low.size() - 4, 4, TEXT(".exe")) == 0 ||
                          low.compare(low.size() - 4, 4, TEXT(".dll")) == 0 ||
                          low.compare(low.size() - 4, 4, TEXT(".lnk")) == 0 ||
                          low.compare(low.size() - 4, 4, TEXT(".ico")) == 0));
                    if (direct) {
                        String target = fh.path;
                        int iconIndex = 0;
                        if (low.compare(low.size() - 4, 4, TEXT(".lnk")) == 0) {
                            // v0.7.16: the shortcut's own icon
                            // location first (PECMD tool shortcuts
                            // point it at the tool exe), then the
                            // resolved target.
                            String iconLoc = ResolveLinkIconLocation(fh.path.c_str(), &iconIndex);
                            if (!iconLoc.empty())
                                target = iconLoc;
                            else {
                                String resolved = ResolveLinkTargetPath(fh.path.c_str());
                                if (!resolved.empty())
                                    target = resolved;
                            }
                        }
                        fh.icon24 = DirectReadIcon(target.c_str(), iconIndex, iconSize);
                    }
                }
                if (!fh.icon24)
                    fh.icon24 = BuiltinIconForPath(fh.path.c_str(), iconSize);
            }
            s->fileSearchPending = false;
            if (s->selSearch >= SearchRowCount(s))
                s->selSearch = SearchRowCount(s) > 0 ? SearchRowCount(s) - 1 : 0;
            SmLog(TEXT("filesearch done q=%s files=%d gen=%ld"),
                  s->searchQuery.c_str(), (int)s->fileHits.size(), gen);
            InvalidateRect(hwnd, NULL, FALSE);
        } else {
            SmLog(TEXT("filesearch stale gen=%ld current=%ld dropped"), gen, s->searchGen);
        }
        delete w;
        return 0;
    }
    case WM_ACTIVATE:
        // The grace windows cover the activation shuffle while a menu
        // surface above us tears down and foreground returns here, and
        // the foreground shuffle right after showing (a WA_INACTIVE
        // racing the show must not hide the menu before it is seen).
        if (LOWORD(wp) == WA_INACTIVE && !s->menuOpen &&
            GetTickCount() - s->menuCloseTick > 200 &&
            GetTickCount() - s->showTick > 800)
            HideMenu(s, true);
        return 0;
    case WM_KEYDOWN:
        if (HandleKey(s, wp))
            return 0;
        break;
    case WM_CHAR:
        // Typing anywhere in the menu feeds the search box (never
        // while a section rename edit is active).
        if (wp >= 32 && s->hwndEdit && s->editSec < 0) {
            SetSection(s, SEC_SEARCH);
            SendMessage(s->hwndEdit, WM_CHAR, wp, lp);
            return 0;
        }
        break;
    case WM_MOUSEMOVE: {
        TRACKMOUSEEVENT tme = {sizeof(tme), TME_LEAVE, hwnd, 0};
        TrackMouseEvent(&tme);
        POINT pt = {(short)LOWORD(lp), (short)HIWORD(lp)};
        if (s->pressPage != 0) {
            s->dragPt = pt;
            if (!s->pressDragging) {
                int dx = pt.x - s->pressPt.x;
                int dy = pt.y - s->pressPt.y;
                if (dx < 0) dx = -dx;
                if (dy < 0) dy = -dy;
                if (dx > SX(6) || dy > SY(6)) {
                    s->pressDragging = true;
                    SmLog(TEXT("press-drag start page=%d row=%d"), s->pressPage, s->pressRow);
                }
            }
            if (s->pressDragging) {
                InvalidateRect(hwnd, NULL, FALSE);
                return 0;
            }
        }
        if (s->dragCandidate && s->page == PAGE_HOME) {
            s->dragPt = pt;
            if (!s->dragging) {
                int dx = pt.x - s->dragStart.x;
                int dy = pt.y - s->dragStart.y;
                if (dx < 0) dx = -dx;
                if (dy < 0) dy = -dy;
                if (dx > SX(6) || dy > SY(6)) {
                    s->dragging = true;
                    SmLog(TEXT("move-drag start section=%s app=%s"),
                          s->sections[s->dragSec].name.c_str(),
                          CellEntry(s, s->sectionEntries[s->dragSec][s->dragPos]).name.c_str());
                }
            }
            if (s->dragging) {
                // Dragging outside the menu window: no section
                // target; the drop completes on the desktop.
                RECT client;
                GetClientRect(hwnd, &client);
                if (!PtIn(client, pt)) {
                    s->dropSec = -1;
                    InvalidateRect(hwnd, NULL, FALSE);
                    return 0;
                }
                // Edge auto-scroll while dragging.
                RECT area = SectionsAreaRect(s);
                int viewH = area.bottom - area.top;
                int before = s->scrollPinned;
                if (pt.y < area.top + SY(24))
                    s->scrollPinned = ClampScroll(s->scrollPinned - SY(12), SectionsContentH(s), viewH);
                else if (pt.y > area.bottom - SY(24))
                    s->scrollPinned = ClampScroll(s->scrollPinned + SY(12), SectionsContentH(s), viewH);
                if (s->scrollPinned != before)
                    LayoutSectionEdit(s);
                int dsec = -1, dpos = 0;
                bool onTitle = false;
                HitDropTarget(s, pt, &dsec, &dpos, &onTitle);
                s->dropSec = dsec;
                s->dropPos = dpos;
                s->dropOnTitle = onTitle;
                InvalidateRect(hwnd, NULL, FALSE);
                return 0;
            }
        }
        int hsec = -1, hpos = -1;
        if (s->page == PAGE_HOME)
            HitSectionCell(s, pt, &hsec, &hpos);
        int htitle = s->page == PAGE_HOME ? HitSectionTitle(s, pt) : -1;
        int ha = s->page == PAGE_ALL ? HitAll(s, pt) : -1;
        int hs = s->page == PAGE_SEARCH ? HitSearch(s, pt) : -1;
        int hf = HitFooter(s, pt);
        bool hand = hf == 1 || hf == 2 || hf == 3 || htitle >= 0;
        SetCursor(LoadCursor(NULL, hand ? IDC_HAND : IDC_ARROW));
        if (hsec != s->hoverSec || hpos != s->hoverPos ||
            htitle != s->hoverTitleSec ||
            ha != s->hoverAll || hs != s->hoverSearch || hf != s->hoverFooter) {
            s->hoverSec = hsec;
            s->hoverPos = hpos;
            s->hoverTitleSec = htitle;
            s->hoverAll = ha;
            s->hoverSearch = hs;
            s->hoverFooter = hf;
            InvalidateRect(hwnd, NULL, FALSE);
        }
        return 0;
    }
    case WM_MOUSELEAVE:
        if (!s->dragging) {
            s->hoverSec = s->hoverPos = s->hoverTitleSec = -1;
            s->hoverAll = s->hoverSearch = s->hoverFooter = -1;
            InvalidateRect(hwnd, NULL, FALSE);
        }
        return 0;
    case WM_MOUSEWHEEL: {
        int delta = GET_WHEEL_DELTA_WPARAM(wp);
        int step = SY(36) * (delta > 0 ? -1 : 1);
        // Incremental repaint: only the scroll viewport is
        // invalidated; header, search box and footer stay put.
        RECT dirty;
        if (s->page == PAGE_HOME) {
            RECT area = SectionsAreaRect(s);
            s->scrollPinned = ClampScroll(s->scrollPinned + step, SectionsContentH(s), area.bottom - area.top);
            LayoutSectionEdit(s);
            dirty = area;
        } else if (s->page == PAGE_ALL) {
            int viewH = FooterTop(s) - SY(8) - SY(SM_ALL_LIST_Y);
            s->scrollAll = ClampScroll(s->scrollAll + step, AllContentH(s), viewH);
            dirty.left = 0; dirty.top = SY(SM_ALL_LIST_Y);
            dirty.right = s->winW; dirty.bottom = FooterTop(s) - SY(8);
        } else {
            int viewH = FooterTop(s) - SY(8) - SY(SM_HEADER_Y);
            s->scrollSearch = ClampScroll(s->scrollSearch + step, SearchContentH(s), viewH);
            dirty.left = 0; dirty.top = SY(SM_HEADER_Y);
            dirty.right = s->winW; dirty.bottom = FooterTop(s) - SY(8);
        }
        // Scrollbar sits at x=W-12 inside the dirty band already.
        InvalidateRect(hwnd, &dirty, FALSE);
        return 0;
    }
    case WM_LBUTTONDOWN: {
        POINT pt = {(short)LOWORD(lp), (short)HIWORD(lp)};
        int hf = HitFooter(s, pt);
        if (hf == 1) {
            ShowPowerMenu(s);
            return 0;
        }
        if (hf == 2) {
            if (s->editSec >= 0)
                CommitSectionEdit(s, true);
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
            int hsec = -1, hpos = -1;
            if (HitSectionCell(s, pt, &hsec, &hpos)) {
                // Arm a possible drag; the launch happens on
                // button-up when the pointer stayed inside the
                // drag threshold.
                if (s->editSec >= 0)
                    CommitSectionEdit(s, true);
                s->dragCandidate = true;
                s->dragging = false;
                s->dragSec = hsec;
                s->dragPos = hpos;
                s->dragStart = pt;
                s->dragPt = pt;
                s->dropSec = -1;
                s->selSec = hsec;
                s->selPos = hpos;
                s->section = SEC_PINNED;
                SetCapture(hwnd);
                SetFocus(hwnd);
                InvalidateRect(hwnd, NULL, FALSE);
                return 0;
            }
            int htitle = HitSectionTitle(s, pt);
            if (htitle >= 0) {
                BeginSectionEdit(s, htitle);
                return 0;
            }
        } else if (s->page == PAGE_ALL) {
            int ha = HitAll(s, pt);
            if (ha >= 0) {
                // Arm a press: launch on button-up (a plain
                // click), or drag to the desktop past the
                // threshold. Launching on button-down made
                // every press a launch and left no room for a
                // drag (v0.7.6).
                if (s->editSec >= 0)
                    CommitSectionEdit(s, true);
                s->pressPage = 1;
                s->pressRow = ha;
                s->pressPt = pt;
                s->dragPt = pt;
                s->pressDragging = false;
                s->selAll = ha;
                s->section = SEC_ALL;
                SetCapture(hwnd);
                SetFocus(hwnd);
                InvalidateRect(hwnd, NULL, FALSE);
                return 0;
            }
        } else {
            int hs = HitSearch(s, pt);
            if (hs >= 0) {
                if (s->editSec >= 0)
                    CommitSectionEdit(s, true);
                s->pressPage = 2;
                s->pressRow = hs;
                s->pressPt = pt;
                s->dragPt = pt;
                s->pressDragging = false;
                s->selSearch = hs;
                s->section = SEC_RESULTS;
                SetCapture(hwnd);
                SetFocus(hwnd);
                InvalidateRect(hwnd, NULL, FALSE);
                return 0;
            }
        }
        // Click on empty menu space: hand focus back to the search box.
        if (s->editSec >= 0)
            CommitSectionEdit(s, true);
        SetSection(s, SEC_SEARCH);
        return 0;
    }
    case WM_LBUTTONUP: {
        POINT upPt = {(short)LOWORD(lp), (short)HIWORD(lp)};
        if (s->pressPage != 0) {
            int page = s->pressPage, row = s->pressRow;
            bool wasDragging = s->pressDragging;
            s->pressPage = 0;
            s->pressRow = -1;
            s->pressDragging = false;
            if (GetCapture() == hwnd)
                ReleaseCapture();
            POINT screenPt = upPt;
            ClientToScreen(hwnd, &screenPt);
            RECT client;
            GetClientRect(hwnd, &client);
            if (wasDragging && !PtIn(client, upPt)) {
                if (page == 1) {
                    FinishDesktopDrop(s, s->allRows[row].entry, screenPt);
                } else if (SearchRowIsFile(s, row)) {
                    FinishDesktopDropFile(s, s->fileHits[row - (int)s->searchHits.size()], screenPt);
                } else {
                    FinishDesktopDrop(s, s->searchHits[row], screenPt);
                }
                InvalidateRect(hwnd, NULL, FALSE);
            } else if (page == 1) {
                if (HitAll(s, upPt) == row) {
                    SmLog(TEXT("all-click launch row=%d"), row);
                    LaunchEntry(s, s->entries[s->allRows[row].entry]);
                } else {
                    InvalidateRect(hwnd, NULL, FALSE);
                }
            } else {
                if (HitSearch(s, upPt) == row) {
                    SmLog(TEXT("search-click launch row=%d"), row);
                    LaunchSearchRow(s, row);
                } else {
                    InvalidateRect(hwnd, NULL, FALSE);
                }
            }
            return 0;
        }
        if (s->dragCandidate) {
            bool wasDragging = s->dragging;
            int fromSec = s->dragSec, fromPos = s->dragPos;
            int toSec = s->dropSec, toPos = s->dropPos;
            s->dragCandidate = false;
            s->dragging = false;
            s->dropSec = -1;
            if (GetCapture() == hwnd)
                ReleaseCapture();
            if (wasDragging) {
                RECT client;
                GetClientRect(hwnd, &client);
                if (!PtIn(client, upPt)) {
                    POINT screenPt = upPt;
                    ClientToScreen(hwnd, &screenPt);
                    FinishDesktopDrop(s, s->sectionEntries[fromSec][fromPos], screenPt);
                    InvalidateRect(hwnd, NULL, FALSE);
                } else if (toSec >= 0) {
                    MoveApp(s, fromSec, fromPos, toSec, toPos);
                } else {
                    InvalidateRect(hwnd, NULL, FALSE);
                }
            } else {
                LaunchCell(s, fromSec, fromPos);
            }
            return 0;
        }
        return 0;
    }
    case WM_CAPTURECHANGED:
    case WM_CANCELMODE:
        if (s->dragCandidate || s->dragging || s->pressPage != 0) {
            s->dragCandidate = false;
            s->dragging = false;
            s->dropSec = -1;
            s->pressPage = 0;
            s->pressRow = -1;
            s->pressDragging = false;
            s->rbtnArmed = false;
            InvalidateRect(hwnd, NULL, FALSE);
        }
        return 0;
    case WM_RBUTTONDOWN: {
        // v0.7.6: a right press only arms the menu; it opens on
        // button-UP. Opening on down let the matching release
        // land on the menu surface and instantly invoke the
        // verb under the cursor (field report: All-Apps
        // right-click flashed the menu away and created a
        // shortcut). A right press never arms a drag either.
        POINT pt = {(short)LOWORD(lp), (short)HIWORD(lp)};
        if (s->dragCandidate || s->dragging || s->pressPage != 0) {
            s->dragCandidate = false;
            s->dragging = false;
            s->dropSec = -1;
            s->pressPage = 0;
            s->pressRow = -1;
            s->pressDragging = false;
            if (GetCapture() == hwnd)
                ReleaseCapture();
        }
        if (s->editSec >= 0)
            CommitSectionEdit(s, true);
        s->rbtnPt = pt;
        s->rbtnArmed = true;
        return 0;
    }
    case WM_RBUTTONUP: {
        if (!s->rbtnArmed)
            return 0;
        s->rbtnArmed = false;
        POINT pt = {(short)LOWORD(lp), (short)HIWORD(lp)};
        POINT screenPt = pt;
        ClientToScreen(hwnd, &screenPt);
        // A right-drag (moved past the threshold) is not a
        // menu click and creates nothing.
        int dx = pt.x - s->rbtnPt.x;
        int dy = pt.y - s->rbtnPt.y;
        if (dx < 0) dx = -dx;
        if (dy < 0) dy = -dy;
        if (dx > SX(6) || dy > SY(6)) {
            SmLog(TEXT("rclick cancelled: right-drag"));
            return 0;
        }
        if (s->page == PAGE_HOME) {
            int hsec = -1, hpos = -1;
            if (HitSectionCell(s, pt, &hsec, &hpos)) {
                s->selSec = hsec;
                s->selPos = hpos;
                s->section = SEC_PINNED;
                InvalidateRect(hwnd, NULL, FALSE);
                SmLog(TEXT("rclick menu home sec=%d pos=%d"), hsec, hpos);
                ShowEntryMenu(s, s->sectionEntries[hsec][hpos], screenPt);
                return 0;
            }
            int htitle = HitSectionTitle(s, pt);
            if (htitle >= 0) {
                ShowSectionMenu(s, htitle, screenPt);
                return 0;
            }
            int hblock = HitSectionBlock(s, pt);
            if (hblock >= 0) {
                ShowSectionMenu(s, hblock, screenPt);
                return 0;
            }
            if (PtIn(SectionsAreaRect(s), pt)) {
                ShowSectionAreaMenu(s, -1, screenPt);
                return 0;
            }
        } else if (s->page == PAGE_ALL) {
            int ha = HitAll(s, pt);
            if (ha >= 0) {
                s->selAll = ha;
                s->section = SEC_ALL;
                InvalidateRect(hwnd, NULL, FALSE);
                SmLog(TEXT("rclick menu all row=%d name=%s"), ha,
                      s->entries[s->allRows[ha].entry].name.c_str());
                ShowEntryMenu(s, s->allRows[ha].entry, screenPt);
                return 0;
            }
        } else {
            int hs = HitSearch(s, pt);
            if (hs >= 0) {
                SmLog(TEXT("rclick menu search row=%d"), hs);
                if (SearchRowIsFile(s, hs))
                    ShowFileMenu(s, s->fileHits[hs - (int)s->searchHits.size()], screenPt);
                else
                    ShowEntryMenu(s, s->searchHits[hs], screenPt);
                return 0;
            }
        }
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

BOOL MicpeOpenWin11Search(HWND hwndBar)
{
    if (!EnsureWindow(hwndBar))
        return FALSE;
    SmState *s = g_sm;
    if (IsWindowVisible(s->hwnd)) {
        // Already open: the search button just hands focus to
        // the search box (Esc / outside click closes, as with
        // the start button's own toggle semantics split).
        SetForegroundWindow(s->hwnd);
        SetSection(s, SEC_SEARCH);
        SmLog(TEXT("search entry: focused existing menu"));
        return TRUE;
    }
    if (s->hideTick && GetTickCount() - s->hideTick < 300) {
        // The click that just closed us through activation loss
        // is this same search-button click: stay closed.
        s->hideTick = 0;
        return TRUE;
    }
    ShowMenu(s); // lands on the home page with the search box focused
    SmLog(TEXT("search entry: opened unified search surface"));
    return TRUE;
}

void MicpeHideWin11StartMenu()
{
    if (g_sm)
        HideMenu(g_sm, false);
}
