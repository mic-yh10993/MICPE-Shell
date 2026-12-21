// SPDX-License-Identifier: GPL-3.0-or-later
// MICPE-Shell core component wiring. See micpe_components.h and
// shell-core/README.md ("组件接线约定") for the shared conventions.
//
// This file intentionally does not use the precompiled header: it only
// needs the Windows SDK surface listed below, which keeps it independent
// of the core precomp.h include graph.

#include "micpe_components.h"

#include <shlobj.h>
#include <commctrl.h>
#include <shobjidl.h>
#include <shlguid.h>
#include <shellapi.h>
#include <tchar.h>
#include <strsafe.h>
#include <map>
#include <mutex>
#include <string>
#include <vector>

static void MicpeLog(LPCTSTR text)
{
    OutputDebugString(TEXT("MICPE-Shell: "));
    OutputDebugString(text);
    OutputDebugString(TEXT("\n"));
}

// v0.7.9: startup stage marks, shared by the entry point, the
// desktop window and the seed worker (moved here from
// explorer.cpp so the post-first-frame seed-done mark can use
// the same tick base and log line shape).
static ULONGLONG g_startupTick0 = 0;

void MicpeStartupMark(LPCTSTR stage)
{
    ULONGLONG now = GetTickCount64();
    if (g_startupTick0 == 0)
        g_startupTick0 = now;
    TCHAR path[MAX_PATH];
    if (GetTempPath(MAX_PATH, path) == 0)
        return;
    if (FAILED(StringCchCat(path, MAX_PATH, TEXT("micpe-open.log"))))
        return;
    HANDLE file = CreateFile(path, FILE_APPEND_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE,
                             NULL, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (file == INVALID_HANDLE_VALUE)
        return;
    TCHAR line[256];
    StringCchPrintf(line, 256, TEXT("startup: %s %I64u"),
                    stage, (unsigned __int64)(now - g_startupTick0));
    char utf8[512];
    int n = WideCharToMultiByte(CP_UTF8, 0, line, -1, utf8, sizeof(utf8) - 2, NULL, NULL);
    if (n > 1) {
        utf8[n - 1] = '\n';
        DWORD written = 0;
        WriteFile(file, utf8, (DWORD)n, &written, NULL);
    }
    CloseHandle(file);
}

// Append one diagnostic line to %TEMP%\micpe-open.log (the same log
// the open chain uses; CI reads it, and it survives in PE for
// post-mortem). Best-effort only.
static void MicpeSeedLog(LPCTSTR text)
{
    MicpeLog(text);
    TCHAR path[MAX_PATH];
    if (GetTempPath(MAX_PATH, path) == 0)
        return;
    if (FAILED(StringCchCat(path, MAX_PATH, TEXT("micpe-open.log"))))
        return;
    HANDLE file = CreateFile(path, FILE_APPEND_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE,
                             NULL, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (file == INVALID_HANDLE_VALUE)
        return;
    char line[512];
    int n = WideCharToMultiByte(CP_UTF8, 0, text, -1, line, sizeof(line) - 2, NULL, NULL);
    if (n > 1) {
        line[n - 1] = '\n';
        DWORD written = 0;
        WriteFile(file, line, (DWORD)n, &written, NULL);
    }
    CloseHandle(file);
}

// Enable SeBackup/SeRestore so REG_OPTION_BACKUP_RESTORE can bypass
// restrictive key DACLs (some HKLM CLSID DefaultIcon keys deny even
// administrators; PE runs as SYSTEM, which holds these privileges).
static void MicpeEnableBackupRestorePrivileges()
{
    HANDLE token = NULL;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &token))
        return;
    const LPCTSTR names[2] = { SE_BACKUP_NAME, SE_RESTORE_NAME };
    for (int i = 0; i < 2; ++i) {
        TOKEN_PRIVILEGES tp;
        tp.PrivilegeCount = 1;
        tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        if (LookupPrivilegeValue(NULL, names[i], &tp.Privileges[0].Luid))
            AdjustTokenPrivileges(token, FALSE, &tp, sizeof(tp), NULL, NULL);
    }
    CloseHandle(token);
}

BOOL MicpeModuleDirPath(LPTSTR buffer, DWORD bufferChars)
{
    if (!buffer || bufferChars == 0)
        return FALSE;
    DWORD len = GetModuleFileName(NULL, buffer, bufferChars);
    if (len == 0 || len >= bufferChars)
        return FALSE;
    LPTSTR slash = _tcsrchr(buffer, TEXT('\\'));
    if (!slash)
        return FALSE;
    *slash = TEXT('\0');
    return TRUE;
}

BOOL MicpeSiblingPath(LPCTSTR fileName, LPTSTR buffer, DWORD bufferChars)
{
    if (!MicpeModuleDirPath(buffer, bufferChars))
        return FALSE;
    if (FAILED(StringCchCat(buffer, bufferChars, TEXT("\\"))))
        return FALSE;
    if (FAILED(StringCchCat(buffer, bufferChars, fileName)))
        return FALSE;
    return TRUE;
}

BOOL MicpeLaunchComponent(HWND hwnd, LPCTSTR exeName, LPCTSTR parameters)
{
    TCHAR path[MAX_PATH];
    if (!MicpeSiblingPath(exeName, path, MAX_PATH)) {
        MicpeLog(TEXT("cannot resolve component path"));
        return FALSE;
    }
    TCHAR dir[MAX_PATH];
    MicpeModuleDirPath(dir, MAX_PATH);
    HINSTANCE inst = ShellExecute(hwnd, TEXT("open"), path, parameters, dir, SW_SHOWNORMAL);
    if ((INT_PTR)inst <= 32) {
        TCHAR msg[MAX_PATH + 64];
        StringCchPrintf(msg, MAX_PATH + 64, TEXT("launch failed (%d): %s"),
                        (int)(INT_PTR)inst, path);
        MicpeLog(msg);
        return FALSE;
    }
    return TRUE;
}

void MicpeLaunchTaskMgr(HWND hwnd)
{
    MicpeLaunchComponent(hwnd, MICPE_EXE_TASKMGR, NULL);
}

void MicpeLaunchSettings(HWND hwnd, LPCTSTR page)
{
    if (!page || !*page) {
        MicpeLaunchComponent(hwnd, MICPE_EXE_SETTINGS, NULL);
        return;
    }
    TCHAR params[128];
    StringCchPrintf(params, 128, TEXT("--page %s"), page);
    MicpeLaunchComponent(hwnd, MICPE_EXE_SETTINGS, params);
}

void MicpeLaunchPanels(HWND hwnd, LPCTSTR mode)
{
    MicpeLaunchComponent(hwnd, MICPE_EXE_PANELS, mode);
}

UINT MicpeReloadConfigMessage()
{
    static UINT msg = 0;
    if (msg == 0)
        msg = RegisterWindowMessage(MICPE_RELOAD_MSG_NAME);
    return msg;
}

BOOL MicpeDirUsable(LPCTSTR dirPath)
{
    if (!dirPath || !*dirPath)
        return FALSE;
    DWORD attrs = GetFileAttributes(dirPath);
    if (attrs == INVALID_FILE_ATTRIBUTES || !(attrs & FILE_ATTRIBUTE_DIRECTORY))
        return FALSE;
    TCHAR probe[MAX_PATH];
    if (FAILED(StringCchCopy(probe, MAX_PATH, dirPath)))
        return FALSE;
    if (FAILED(StringCchCat(probe, MAX_PATH, TEXT("\\.micpe-write-probe"))))
        return FALSE;
    HANDLE h = CreateFile(probe, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS,
                          FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE, NULL);
    if (h == INVALID_HANDLE_VALUE)
        return FALSE;
    CloseHandle(h);
    return TRUE;
}

// ---------------------------------------------------------------------------
// First-run seeding
// ---------------------------------------------------------------------------

// TRUE when path names an existing file (not a directory).
static BOOL MicpeFileExists(LPCTSTR path)
{
    DWORD attrs = GetFileAttributes(path);
    return attrs != INVALID_FILE_ATTRIBUTES &&
           !(attrs & FILE_ATTRIBUTE_DIRECTORY);
}

// Expand a %SystemRoot%-relative tool path and verify the tool exists.
// Returns FALSE when the tool is absent from this PE image (used by
// the system-known icon routes to locate system app executables).
static BOOL MicpeSystemToolPath(LPCTSTR relativePath, LPTSTR buffer, DWORD bufferChars)
{
    TCHAR pattern[MAX_PATH];
    if (FAILED(StringCchPrintf(pattern, MAX_PATH, TEXT("%%SystemRoot%%\\%s"), relativePath)))
        return FALSE;
    DWORD len = ExpandEnvironmentStrings(pattern, buffer, bufferChars);
    if (len == 0 || len > bufferChars)
        return FALSE;
    return MicpeFileExists(buffer);
}

// ---------------------------------------------------------------------------
// v0.7.3 system-first icon probing (user directive: default to the
// system icon everywhere; built-in icons only fill gaps). A system
// icon counts as usable only when it extracts AND draws real pixels:
// in a PE image the shell icon services can hand back a non-null but
// blank HICON. The pixel test mirrors the Rust side
// (common/src/shell_icon.rs `usable`): render over a magenta DIB and
// count changed pixels.
// ---------------------------------------------------------------------------

static BOOL MicpeIconUsable(HICON icon, int px)
{
    if (!icon)
        return FALSE;
    ICONINFO ii;
    ZeroMemory(&ii, sizeof(ii));
    if (!GetIconInfo(icon, &ii) || !ii.hbmColor) {
        if (ii.hbmColor) DeleteObject(ii.hbmColor);
        if (ii.hbmMask) DeleteObject(ii.hbmMask);
        return FALSE;
    }
    BITMAP cbm;
    if (!GetObject(ii.hbmColor, sizeof(cbm), &cbm) || cbm.bmWidth <= 0 || cbm.bmHeight <= 0) {
        DeleteObject(ii.hbmColor);
        if (ii.hbmMask) DeleteObject(ii.hbmMask);
        return FALSE;
    }
    int w = cbm.bmWidth, h = cbm.bmHeight;
    DeleteObject(ii.hbmColor);
    if (ii.hbmMask) DeleteObject(ii.hbmMask);
    // Judge by rendering into a DDB-backed DC over magenta.
    // Image-list (stock) icons render neither into DIBSection
    // DCs (only the alpha byte changes) nor through
    // GetIconInfo+GetDIBits (the copies lose alpha and the
    // mask reads all-ones), but they draw correctly into
    // compatible-bitmap DCs — the taskbar's own draw path
    // (v0.7.10 CI diagnostics).
    HDC screenDc = GetDC(NULL);
    HDC dc = CreateCompatibleDC(screenDc);
    HBITMAP ddb = dc ? CreateCompatibleBitmap(screenDc, w, h) : NULL;
    if (!dc || !ddb) {
        if (ddb) DeleteObject(ddb);
        if (dc) DeleteDC(dc);
        ReleaseDC(NULL, screenDc);
        return TRUE; // cannot test: keep the icon rather than rejecting all
    }
    HGDIOBJ old = SelectObject(dc, ddb);
    HBRUSH magenta = CreateSolidBrush(RGB(255, 0, 255));
    RECT full = { 0, 0, w, h };
    FillRect(dc, &full, magenta);
    DeleteObject(magenta);
    DrawIconEx(dc, 0, 0, icon, w, h, 0, NULL, DI_NORMAL);
    BITMAPINFO bmi;
    ZeroMemory(&bmi, sizeof(bmi));
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    std::vector<DWORD> pixels((size_t)w * h, 0);
    GetDIBits(dc, ddb, 0, h, &pixels[0], &bmi, DIB_RGB_COLORS);
    SelectObject(dc, old);
    DeleteObject(ddb);
    DeleteDC(dc);
    ReleaseDC(NULL, screenDc);
    int total = w * h;
    int changed = 0;
    int ink = 0;
    DWORD firstChanged = 0;
    bool varied = false;
    for (int i = 0; i < total; ++i) {
        if ((pixels[i] & 0x00FFFFFF) != 0x00FF00FF) {
            if (changed == 0)
                firstChanged = pixels[i] & 0x00FFFFFF;
            else if ((pixels[i] & 0x00FFFFFF) != firstChanged)
                varied = true;
            ++changed;
            // v0.7.6: a near-white glyph on the light start-menu
            // surface is invisible; require some non-white ink.
            BYTE r = (BYTE)(pixels[i] >> 16), g = (BYTE)(pixels[i] >> 8), b = (BYTE)pixels[i];
            if (r < 242 || g < 242 || b < 242)
                ++ink;
        }
    }
    // A uniform opaque square (blank conversion artefact)
    // is not a usable icon (v0.7.10 CI).
    if (!varied)
        return FALSE;
    int need = total / 200;
    if (need < 3)
        need = 3;
    (void)px;
    {
        TCHAR umsg[160];
        StringCchPrintf(umsg, 160, TEXT("icon usable w=%d h=%d changed=%d ink=%d verdict=%d"),
                        w, h, changed, ink,
                        (changed >= need && ink >= 3) ? 1 : 0);
        MicpeSeedLog(umsg);
    }
    return changed >= need && ink >= 3;
}

// Render `icon` into a 32x32 top-down BGRA buffer over magenta
// (the same rendering MicpeIconUsable judges). FALSE when the
// render cannot be produced. Used by the v0.7.10 This PC seed
// identity check: two extractions of the same resource render
// pixel-identical buffers, a different artwork does not.
static BOOL MicpeIconPixels32(HICON icon, DWORD *out)
{
    if (!icon || !out)
        return FALSE;
    const int px = 32;
    HDC dc = CreateCompatibleDC(NULL);
    if (!dc)
        return FALSE;
    BITMAPINFO bmi;
    ZeroMemory(&bmi, sizeof(bmi));
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = px;
    bmi.bmiHeader.biHeight = -px;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    void *bits = NULL;
    HBITMAP bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!bmp || !bits) {
        if (bmp)
            DeleteObject(bmp);
        DeleteDC(dc);
        return FALSE;
    }
    HGDIOBJ old = SelectObject(dc, bmp);
    DWORD *pixels = (DWORD *)bits;
    for (int i = 0; i < px * px; ++i)
        pixels[i] = 0xFFFF00FF;
    DrawIconEx(dc, 0, 0, icon, px, px, 0, NULL, DI_NORMAL);
    memcpy(out, pixels, (size_t)px * px * sizeof(DWORD));
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    return TRUE;
}

// TRUE when both icons render pixel-identical at 32px (zero
// tolerance: same resource, same rendering path).
static BOOL MicpeIconsIdentical32(HICON a, HICON b)
{
    DWORD pa[32 * 32], pb[32 * 32];
    if (!MicpeIconPixels32(a, pa) || !MicpeIconPixels32(b, pb))
        return FALSE;
    return memcmp(pa, pb, sizeof(pa)) == 0;
}

static void MicpeToWide(LPCTSTR s, LPWSTR out, int outChars)
{
#ifdef UNICODE
    lstrcpynW(out, s, outChars);
#else
    MultiByteToWideChar(CP_ACP, 0, s, -1, out, outChars);
#endif
}

// ---------------------------------------------------------------------------
// v0.7.8: process-wide icon cache + direct resource reads.
//
// PE field evidence (run 350): SHGetFileInfo blocks the UI thread
// for minutes, icon extraction stalls enumeration, and the same
// icon was re-resolved (and re-logged) dozens of times. Icons now
// resolve once per process: the cache holds shared HICONs (never
// destroyed, negative results included) and callers receive owned
// copies. The direct route reads icon groups straight out of PE
// resources (LoadLibraryEx data-file/image-resource +
// RT_GROUP_ICON + CreateIconFromResourceEx), bypassing the shell
// icon services; imageres.dll / shell32.dll fall back to their
// .mun resource files. Every result is pixel-checked.
// ---------------------------------------------------------------------------

static std::mutex &MicpeIconCacheMutex()
{
    static std::mutex m;
    return m;
}

static std::map<std::wstring, HICON> &MicpeIconCacheMap()
{
    static std::map<std::wstring, HICON> c;
    return c;
}

// TRUE when `key` was already resolved (sharedOut may be NULL: a
// cached negative result).
static bool MicpeIconCacheLookup(const std::wstring &key, HICON &sharedOut)
{
    std::lock_guard<std::mutex> lock(MicpeIconCacheMutex());
    std::map<std::wstring, HICON>::const_iterator it = MicpeIconCacheMap().find(key);
    if (it == MicpeIconCacheMap().end())
        return false;
    sharedOut = it->second;
    return true;
}

// Store `shared` (may be NULL) under `key`; on a lost race the
// first icon wins and the duplicate is destroyed. Callers must
// re-lookup to get the canonical icon.
static void MicpeIconCacheStore(const std::wstring &key, HICON shared)
{
    std::lock_guard<std::mutex> lock(MicpeIconCacheMutex());
    if (MicpeIconCacheMap().find(key) == MicpeIconCacheMap().end())
        MicpeIconCacheMap()[key] = shared;
    else if (shared)
        DestroyIcon(shared);
}

// Cache key "kind:lower(name):size".
static std::wstring MicpeIconKey(LPCTSTR kind, LPCTSTR name, int size)
{
    WCHAR wkind[32];
    WCHAR wname[MAX_PATH + 64];
    MicpeToWide(kind, wkind, 32);
    MicpeToWide(name ? name : TEXT(""), wname, MAX_PATH + 64);
    std::wstring key = wkind;
    key += L":";
    for (WCHAR *p = wname; *p; ++p) {
        WCHAR c = *p;
        if (c >= L'A' && c <= L'Z')
            c = (WCHAR)(c - L'A' + L'a');
        key += c;
    }
    WCHAR tail[32];
    StringCchPrintfW(tail, 32, L":%d", size);
    key += tail;
    return key;
}

// An owned, pixel-checked copy of a shared cached icon.
static HICON MicpeIconCopyChecked(HICON shared, int size)
{
    if (!shared)
        return NULL;
    // CopyImage can fail transiently while a bulk icon load
    // (start-menu entry scan) churns GDI/USER allocations; a
    // one-shot failure here used to demote a good cached icon
    // to the built-in fallback for the whole menu session
    // (v0.7.10 CI: Settings fell back to the document-gear
    // prototype on the second menu open). Retry briefly.
    for (int attempt = 0; attempt < 4; ++attempt) {
        HICON copy = (HICON)CopyImage(shared, IMAGE_ICON, size, size, 0);
        if (copy && MicpeIconUsable(copy, size))
            return copy;
        if (copy)
            DestroyIcon(copy);
        if (attempt < 3)
            Sleep(10);
    }
    TCHAR msg[128];
    StringCchPrintf(msg, 128, TEXT("icon copy failed size=%d err=%lu"),
                    size, (unsigned long)GetLastError());
    MicpeSeedLog(msg);
    return NULL;
}

struct MicpeGroupName {
    bool isId;
    WORD id;
    WCHAR name[64];
};

static BOOL CALLBACK MicpeCollectGroupName(HMODULE, LPCWSTR, LPWSTR lpName, LONG_PTR lParam)
{
    std::vector<MicpeGroupName> *names = (std::vector<MicpeGroupName> *)lParam;
    MicpeGroupName g;
    g.isId = false;
    g.id = 0;
    g.name[0] = 0;
    if (((ULONG_PTR)lpName >> 16) == 0) {
        g.isId = true;
        g.id = (WORD)(ULONG_PTR)lpName;
    } else {
        lstrcpynW(g.name, lpName, 64);
    }
    names->push_back(g);
    return TRUE;
}

// The icon group `index` out of an already-loaded data-file
// module, pixel-checked. A negative index names a resource id;
// a non-negative index is the ordinal in resource-directory
// order, matching PrivateExtractIconsW.
static HICON MicpeDirectResourceFromModule(HMODULE mod, int index, int size)
{
    LPCWSTR groupName = NULL;
    WCHAR nameBuf[64] = {0};
    if (index < 0) {
        groupName = MAKEINTRESOURCEW((WORD)(-index));
    } else {
        std::vector<MicpeGroupName> names;
        EnumResourceNamesW(mod, RT_GROUP_ICON, MicpeCollectGroupName, (LONG_PTR)&names);
        if ((size_t)index >= names.size())
            return NULL;
        if (names[index].isId)
            groupName = MAKEINTRESOURCEW(names[index].id);
        else {
            lstrcpynW(nameBuf, names[index].name, 64);
            groupName = nameBuf;
        }
    }
    HRSRC hrsrc = FindResourceW(mod, groupName, RT_GROUP_ICON);
    if (!hrsrc)
        return NULL;
    HGLOBAL hglob = LoadResource(mod, hrsrc);
    if (!hglob)
        return NULL;
    const BYTE *dir = (const BYTE *)LockResource(hglob);
    if (!dir)
        return NULL;
    int iconId = LookupIconIdFromDirectoryEx((PBYTE)dir, TRUE, size, size, LR_DEFAULTCOLOR);
    if (iconId <= 0)
        return NULL;
    hrsrc = FindResourceW(mod, MAKEINTRESOURCEW(iconId), RT_ICON);
    if (!hrsrc)
        return NULL;
    DWORD resSize = SizeofResource(mod, hrsrc);
    hglob = LoadResource(mod, hrsrc);
    if (!hglob || resSize == 0)
        return NULL;
    const BYTE *bits = (const BYTE *)LockResource(hglob);
    if (!bits)
        return NULL;
    HICON icon = CreateIconFromResourceEx((PBYTE)bits, resSize, TRUE, 0x00030000, size, size, LR_DEFAULTCOLOR);
    if (!icon)
        icon = CreateIconFromResourceEx((PBYTE)bits, resSize, TRUE, 0x00030000, 0, 0, LR_DEFAULTCOLOR);
    if (!icon)
        return NULL;
    if (!MicpeIconUsable(icon, size)) {
        DestroyIcon(icon);
        return NULL;
    }
    return icon;
}

// The shared (cached) direct-read icon for (path, index, size),
// or NULL. The path itself is tried first (the loader redirects
// system dlls to their .mun); imageres.dll / shell32.dll then try
// the .mun sibling and the Win11 SystemResources location.
static HICON MicpeDirectResourceShared(LPCTSTR path, int index, int size)
{
    TCHAR keyName[MAX_PATH + 32];
    StringCchPrintf(keyName, MAX_PATH + 32, TEXT("%s,%d"), path, index);
    std::wstring key = MicpeIconKey(TEXT("direct"), keyName, size);
    HICON shared = NULL;
    if (MicpeIconCacheLookup(key, shared))
        return shared;

    TCHAR candidates[3][MAX_PATH];
    int candCount = 0;
    StringCchCopy(candidates[candCount++], MAX_PATH, path);
    LPCTSTR base = _tcsrchr(path, TEXT('\\'));
    base = base ? base + 1 : path;
    if (_tcsicmp(base, TEXT("imageres.dll")) == 0 || _tcsicmp(base, TEXT("shell32.dll")) == 0) {
        if (SUCCEEDED(StringCchPrintf(candidates[candCount], MAX_PATH, TEXT("%s.mun"), path)))
            ++candCount;
        TCHAR sysRes[MAX_PATH];
        DWORD elen = ExpandEnvironmentStrings(TEXT("%SystemRoot%\\SystemResources\\"), sysRes, MAX_PATH);
        if (elen > 0 && elen <= MAX_PATH &&
            SUCCEEDED(StringCchPrintf(candidates[candCount], MAX_PATH, TEXT("%s%s.mun"), sysRes, base)))
            ++candCount;
    }

    HICON result = NULL;
    for (int i = 0; i < candCount && !result; ++i) {
        if (!MicpeFileExists(candidates[i]))
            continue;
        WCHAR wpath[MAX_PATH];
        MicpeToWide(candidates[i], wpath, MAX_PATH);
        HMODULE mod = LoadLibraryExW(wpath, NULL, LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE);
        if (!mod)
            continue;
        result = MicpeDirectResourceFromModule(mod, index, size);
        FreeLibrary(mod);
    }
    // Negative verdicts are not cached (transient load
    // failures during bulk icon scans must not poison the
    // session; v0.7.10 CI).
    if (!result)
        return NULL;
    MicpeIconCacheStore(key, result);
    HICON canonical = NULL;
    MicpeIconCacheLookup(key, canonical);
    return canonical;
}

HICON MicpeDirectResourceIcon(LPCTSTR path, int index, int size)
{
    if (!path || !*path)
        return NULL;
    if (size < 8)
        size = 8;
    if (size > 256)
        size = 256;
    return MicpeIconCopyChecked(MicpeDirectResourceShared(path, index, size), size);
}

// TRUE when the icon resource (path, index) extracts at 32px and
// draws real pixels. A negative index names a resource id
// (imageres.dll,-109). v0.7.8: the direct resource read runs
// first (pixel-checked inside, process-cached, so repeat probes
// are free); PrivateExtractIconsW remains the fallback and also
// covers .ico files.
static BOOL MicpeProbeIconResource(LPCTSTR path, int index)
{
    if (!path || !*path || !MicpeFileExists(path))
        return FALSE;
    if (MicpeDirectResourceShared(path, index, 32))
        return TRUE;
    WCHAR wpath[MAX_PATH];
    MicpeToWide(path, wpath, MAX_PATH);
    HICON icon = NULL;
    UINT n = PrivateExtractIconsW(wpath, index, 32, 32, &icon, NULL, 1, 0);
    if (n == 0 || !icon)
        return FALSE;
    BOOL ok = MicpeIconUsable(icon, 32);
    DestroyIcon(icon);
    return ok;
}

// Parse a DefaultIcon value into (path, index): "path,12",
// "path,-109", "@path,-109", quoted paths, %VARS% (expanded), bare
// file names (taken from System32). Returns 1 on success, 0 when
// unparseable, -1 for the self reference "%1" (the shell resolves
// the icon from each file itself, e.g. lnkfile/exefile).
static int MicpeParseDefaultIconValue(LPCTSTR value, LPTSTR pathOut, DWORD pathChars, int *indexOut)
{
    if (!value || !*value || !pathOut || pathChars == 0 || !indexOut)
        return 0;
    TCHAR v[MAX_PATH + 64];
    if (FAILED(StringCchCopy(v, MAX_PATH + 64, value)))
        return 0;
    LPTSTR p = v;
    while (*p == TEXT(' ') || *p == TEXT('\t'))
        ++p;
    if (*p == TEXT('@'))
        ++p;
    while (*p == TEXT(' ') || *p == TEXT('\t'))
        ++p;
    TCHAR pathPart[MAX_PATH];
    int index = 0;
    if (*p == TEXT('"')) {
        LPTSTR end = _tcschr(p + 1, TEXT('"'));
        if (!end)
            return 0;
        if (FAILED(StringCchCopyN(pathPart, MAX_PATH, p + 1, (size_t)(end - (p + 1)))))
            return 0;
        LPTSTR tail = end + 1;
        while (*tail == TEXT(' ') || *tail == TEXT('\t') || *tail == TEXT(','))
            ++tail;
        if (*tail) {
            LPTSTR e = NULL;
            long n = _tcstol(tail, &e, 10);
            if (e == tail)
                return 0;
            index = (int)n;
        }
    } else {
        LPTSTR comma = _tcsrchr(p, TEXT(','));
        if (comma && comma > p) {
            LPTSTR e = NULL;
            long n = _tcstol(comma + 1, &e, 10);
            if (e != comma + 1 && (*e == TEXT('\0') || *e == TEXT(' '))) {
                index = (int)n;
                *comma = TEXT('\0');
            }
        }
        if (FAILED(StringCchCopy(pathPart, MAX_PATH, p)))
            return 0;
    }
    // Trim surrounding quotes/spaces left on the path part.
    LPTSTR pp = pathPart;
    while (*pp == TEXT(' ') || *pp == TEXT('\t'))
        ++pp;
    if (*pp == TEXT('"'))
        ++pp;
    size_t len = _tcslen(pp);
    while (len > 0 && (pp[len - 1] == TEXT('"') || pp[len - 1] == TEXT(' ') || pp[len - 1] == TEXT('\t')))
        pp[--len] = TEXT('\0');
    if (_tcsicmp(pp, TEXT("%1")) == 0)
        return -1;
    TCHAR expanded[MAX_PATH];
    DWORD elen = ExpandEnvironmentStrings(pp, expanded, MAX_PATH);
    LPCTSTR use = (elen > 0 && elen <= MAX_PATH) ? expanded : pp;
    if (_tcsicmp(use, TEXT("%1")) == 0)
        return -1;
    if (!_tcschr(use, TEXT('\\')) && !_tcschr(use, TEXT('/'))) {
        TCHAR pattern[MAX_PATH];
        if (FAILED(StringCchPrintf(pattern, MAX_PATH, TEXT("%%SystemRoot%%\\System32\\%s"), use)))
            return 0;
        elen = ExpandEnvironmentStrings(pattern, pathOut, pathChars);
        if (elen == 0 || elen > pathChars)
            return 0;
    } else {
        if (FAILED(StringCchCopy(pathOut, pathChars, use)))
            return 0;
    }
    *indexOut = index;
    return 1;
}

// TRUE when an icon file path is our own core exe (a seeded built-in
// ICO from an earlier version/boot, not a system icon).
static BOOL MicpeIsOurIconPath(LPCTSTR path, LPCTSTR exePath)
{
    if (!path || !exePath)
        return FALSE;
    LPCTSTR fileName = _tcsrchr(path, TEXT('\\'));
    fileName = fileName ? fileName + 1 : path;
    LPCTSTR exeName = _tcsrchr(exePath, TEXT('\\'));
    exeName = exeName ? exeName + 1 : exePath;
    return _tcsicmp(fileName, exeName) == 0;
}

// Read a REG_SZ/REG_EXPAND_SZ value; valueName NULL = default value.
static BOOL MicpeReadRegString(HKEY root, LPCTSTR keyPath, LPCTSTR valueName,
                               LPTSTR buffer, DWORD bufferChars)
{
    if (!buffer || bufferChars == 0)
        return FALSE;
    HKEY key = NULL;
    if (RegOpenKeyEx(root, keyPath, 0, KEY_READ, &key) != ERROR_SUCCESS)
        return FALSE;
    DWORD type = 0;
    DWORD bytes = bufferChars * sizeof(TCHAR);
    LONG rc = RegQueryValueEx(key, valueName, NULL, &type, (LPBYTE)buffer, &bytes);
    RegCloseKey(key);
    if (rc != ERROR_SUCCESS)
        return FALSE;
    if (type != REG_SZ && type != REG_EXPAND_SZ)
        return FALSE;
    buffer[bufferChars - 1] = TEXT('\0');
    return buffer[0] != TEXT('\0');
}

// Probe one DefaultIcon value. Returns 2 = usable system icon,
// 1 = our own seeded built-in, -1 = self reference "%1" (system
// resolves per file), 0 = unusable (reason says why).
static int MicpeProbeIconValue(LPCTSTR value, LPCTSTR exePath, LPTSTR reason, DWORD reasonChars)
{
    TCHAR path[MAX_PATH];
    int index = 0;
    int pr = MicpeParseDefaultIconValue(value, path, MAX_PATH, &index);
    if (pr == 0) {
        StringCchCopy(reason, reasonChars, TEXT("parse-fail"));
        return 0;
    }
    if (pr < 0) {
        StringCchCopy(reason, reasonChars, TEXT("self-ref-%1"));
        return -1;
    }
    if (MicpeIsOurIconPath(path, exePath)) {
        StringCchCopy(reason, reasonChars, TEXT("ours-seeded"));
        return 1;
    }
    if (!MicpeFileExists(path)) {
        StringCchCopy(reason, reasonChars, TEXT("file-missing"));
        return 0;
    }
    if (!MicpeProbeIconResource(path, index)) {
        StringCchCopy(reason, reasonChars, TEXT("extract-or-blank"));
        return 0;
    }
    StringCchCopy(reason, reasonChars, TEXT("usable"));
    return 2;
}

// Delete a DefaultIcon value when it is our own seeded built-in, so
// the system registration underneath (or the shell default) shows
// again. HKLM goes through the backup/restore open like the writes.
static void MicpeRemoveOurIconValue(HKEY root, LPCTSTR keyPath, LPCTSTR valueName, LPCTSTR exePath)
{
    TCHAR value[MAX_PATH + 64];
    if (!MicpeReadRegString(root, keyPath, valueName, value, MAX_PATH + 64))
        return;
    TCHAR path[MAX_PATH];
    int index = 0;
    if (MicpeParseDefaultIconValue(value, path, MAX_PATH, &index) != 1)
        return;
    if (!MicpeIsOurIconPath(path, exePath))
        return;
    HKEY key = NULL;
    LONG rc = RegOpenKeyEx(root, keyPath, 0, KEY_WRITE, &key);
    if (rc != ERROR_SUCCESS && root == HKEY_LOCAL_MACHINE) {
        MicpeEnableBackupRestorePrivileges();
        rc = RegCreateKeyEx(root, keyPath, 0, NULL, REG_OPTION_BACKUP_RESTORE,
                            KEY_WRITE, NULL, &key, NULL);
    }
    if (rc != ERROR_SUCCESS)
        return;
    rc = RegDeleteValue(key, valueName);
    RegCloseKey(key);
    TCHAR msg[384];
    StringCchPrintf(msg, 384, TEXT("icon-seed removed stale builtin override %s %s rc=%ld"),
                    root == HKEY_CURRENT_USER ? TEXT("HKCU") : TEXT("HKLM"), keyPath, rc);
    MicpeSeedLog(msg);
}

// Probe the DefaultIcon registered for one Classes key (merged HKCR
// view: HKCU wins, then HKLM), ours-aware: our own seeded value is
// removed so the system registration beneath it is what gets
// probed. Returns 2 = usable system icon, 1 = self reference,
// 0 = registered but unusable (reason set), -1 = no system value
// (any stale built-in override has been removed; the caller may
// still shell-probe).
static int MicpeProbeClassesRegistry(LPCTSTR classesKey, LPCTSTR valueName,
                                     LPCTSTR exePath, LPTSTR reason, DWORD reasonChars)
{
    TCHAR keyPath[MAX_PATH];
    StringCchPrintf(keyPath, MAX_PATH, TEXT("Software\\Classes\\%s\\DefaultIcon"), classesKey);
    HKEY roots[2] = { HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE };
    BOOL oursFound[2] = { FALSE, FALSE };
    for (int i = 0; i < 2; ++i) {
        TCHAR value[MAX_PATH + 64];
        if (!MicpeReadRegString(roots[i], keyPath, valueName, value, MAX_PATH + 64))
            continue;
        TCHAR probeReason[64];
        int r = MicpeProbeIconValue(value, exePath, probeReason, 64);
        if (r == 2) {
            if (oursFound[0])
                MicpeRemoveOurIconValue(HKEY_CURRENT_USER, keyPath, valueName, exePath);
            StringCchPrintf(reason, reasonChars, TEXT("%s usable"),
                            i == 0 ? TEXT("HKCU") : TEXT("HKLM"));
            return 2;
        }
        if (r == -1) {
            if (oursFound[0])
                MicpeRemoveOurIconValue(HKEY_CURRENT_USER, keyPath, valueName, exePath);
            StringCchPrintf(reason, reasonChars, TEXT("%s self-ref-%%1"),
                            i == 0 ? TEXT("HKCU") : TEXT("HKLM"));
            return 1;
        }
        if (r == 1) {
            oursFound[i] = TRUE;
            continue;
        }
        StringCchPrintf(reason, reasonChars, TEXT("%s %s"),
                        i == 0 ? TEXT("HKCU") : TEXT("HKLM"), probeReason);
        return 0;
    }
    if (oursFound[0])
        MicpeRemoveOurIconValue(HKEY_CURRENT_USER, keyPath, valueName, exePath);
    if (oursFound[1])
        MicpeRemoveOurIconValue(HKEY_LOCAL_MACHINE, keyPath, valueName, exePath);
    StringCchCopy(reason, reasonChars, TEXT("no-system-value"));
    return -1;
}

// Probe an extension's icon registration generically: UserChoice
// ProgID, then HKCR\<ext> ProgID, then the direct extension
// DefaultIcon, then SystemFileAssociations — the same route the
// Rust side resolves (registry_icon_for_ext).
static int MicpeProbeExtRegistry(LPCTSTR ext, LPCTSTR exePath, LPTSTR reason, DWORD reasonChars)
{
    TCHAR progid[MAX_PATH];
    BOOL haveProgid = FALSE;
    TCHAR keyPath[MAX_PATH];
    StringCchPrintf(keyPath, MAX_PATH,
                    TEXT("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\%s\\UserChoice"), ext);
    if (MicpeReadRegString(HKEY_CURRENT_USER, keyPath, TEXT("ProgId"), progid, MAX_PATH))
        haveProgid = TRUE;
    if (!haveProgid) {
        StringCchPrintf(keyPath, MAX_PATH, TEXT("Software\\Classes\\%s"), ext);
        if (MicpeReadRegString(HKEY_CURRENT_USER, keyPath, NULL, progid, MAX_PATH) ||
            MicpeReadRegString(HKEY_LOCAL_MACHINE, keyPath, NULL, progid, MAX_PATH))
            haveProgid = TRUE;
    }
    if (haveProgid) {
        int r = MicpeProbeClassesRegistry(progid, NULL, exePath, reason, reasonChars);
        if (r != -1)
            return r;
    }
    int r = MicpeProbeClassesRegistry(ext, NULL, exePath, reason, reasonChars);
    if (r != -1)
        return r;
    TCHAR sfaKey[MAX_PATH];
    StringCchPrintf(sfaKey, MAX_PATH, TEXT("SystemFileAssociations\\%s"), ext);
    return MicpeProbeClassesRegistry(sfaKey, NULL, exePath, reason, reasonChars);
}

// v0.7.8: SHGetFileInfo behind a worker thread + 2s timeout.
// The shell icon services can block for minutes in a slim PE
// (run 350); the caller (UI thread or the seeding path) gives up
// after 2s and the worker destroys any late icon. The job is
// reference-counted so neither side can free it under the other.
struct MicpeShellIconJob {
    TCHAR name[MAX_PATH];
    DWORD attrs;
    UINT flags;
    HICON icon;
    int iconIndex;
    BOOL got;
    HANDLE done;
    volatile LONG abandoned;
    volatile LONG refs;
};

static void MicpeShellIconJobRelease(MicpeShellIconJob *job)
{
    if (InterlockedDecrement(&job->refs) == 0) {
        if (job->icon)
            DestroyIcon(job->icon);
        if (job->done)
            CloseHandle(job->done);
        delete job;
    }
}

static DWORD WINAPI MicpeShellIconWorker(LPVOID param)
{
    MicpeShellIconJob *job = (MicpeShellIconJob *)param;
    HRESULT hr = CoInitializeEx(NULL, COINIT_APARTMENTTHREADED);
    SHFILEINFO fi;
    ZeroMemory(&fi, sizeof(fi));
    DWORD_PTR rc = SHGetFileInfo(job->name, job->attrs, &fi, sizeof(fi), job->flags);
    HICON icon = (rc != 0 && fi.hIcon) ? fi.hIcon : NULL;
    if (InterlockedCompareExchange(&job->abandoned, 0, 0) != 0) {
        if (icon)
            DestroyIcon(icon);
    } else {
        job->icon = icon;
        job->iconIndex = fi.iIcon;
        job->got = rc != 0;
    }
    SetEvent(job->done);
    if (SUCCEEDED(hr))
        CoUninitialize();
    MicpeShellIconJobRelease(job);
    return 0;
}

// Guarded SHGetFileInfo: TRUE when the call completed within 2s
// and returned a result. iconOut (when non-NULL) receives the
// owned HICON; indexOut (when non-NULL) the system icon index.
static BOOL MicpeShellFileInfoGuarded(LPCTSTR name, DWORD attrs, UINT flags,
                                      HICON *iconOut, int *indexOut)
{
    if (iconOut)
        *iconOut = NULL;
    if (indexOut)
        *indexOut = -1;
    MicpeShellIconJob *job = new MicpeShellIconJob();
    ZeroMemory(job, sizeof(*job));
    StringCchCopy(job->name, MAX_PATH, name);
    job->attrs = attrs;
    job->flags = flags;
    job->iconIndex = -1;
    job->refs = 2;
    job->done = CreateEvent(NULL, TRUE, FALSE, NULL);
    if (!job->done) {
        delete job;
        return FALSE;
    }
    HANDLE th = CreateThread(NULL, 0, MicpeShellIconWorker, job, 0, NULL);
    if (!th) {
        CloseHandle(job->done);
        delete job;
        return FALSE;
    }
    CloseHandle(th);
    BOOL ok = FALSE;
    if (WaitForSingleObject(job->done, 2000) == WAIT_OBJECT_0) {
        ok = job->got;
        if (job->icon && iconOut) {
            *iconOut = job->icon;
            job->icon = NULL;
        }
        if (indexOut)
            *indexOut = job->iconIndex;
    } else {
        InterlockedExchange(&job->abandoned, 1);
    }
    MicpeShellIconJobRelease(job);
    return ok;
}

// System image-list indexes of the generic document / generic app
// icons (same probes as the Rust side): an SHGetFileInfo result
// landing on one of these is a placeholder, not a system icon.
// v0.7.8: probed once behind the timeout guard (std::call_once,
// so worker threads cannot race the initialisation).
static void MicpeGenericIconIndexes(int *docIdx, int *appIdx)
{
    static int cachedDoc = -1, cachedApp = -1;
    static std::once_flag once;
    std::call_once(once, []() {
        int idx = -1;
        if (MicpeShellFileInfoGuarded(TEXT("micpe-probe.zzz9"), FILE_ATTRIBUTE_NORMAL,
                                      SHGFI_SYSICONINDEX | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES,
                                      NULL, &idx))
            cachedDoc = idx;
        idx = -1;
        if (MicpeShellFileInfoGuarded(TEXT("micpe-probe.exe"), FILE_ATTRIBUTE_NORMAL,
                                      SHGFI_SYSICONINDEX | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES,
                                      NULL, &idx))
            cachedApp = idx;
    });
    *docIdx = cachedDoc;
    *appIdx = cachedApp;
}

// Shell probe for a namespace CLSID ("::{...}"): TRUE when the
// shell itself returns a usable icon (covers shell-internal
// defaults with no DefaultIcon registration).
static BOOL MicpeShellProbeClsid(LPCTSTR clsid)
{
    TCHAR name[MAX_PATH];
    StringCchPrintf(name, MAX_PATH, TEXT("::%s"), clsid);
    HICON icon = NULL;
    if (!MicpeShellFileInfoGuarded(name, 0, SHGFI_ICON | SHGFI_LARGEICON, &icon, NULL) || !icon)
        return FALSE;
    BOOL ok = MicpeIconUsable(icon, 32);
    DestroyIcon(icon);
    return ok;
}

// Shell probe by file attributes (folder / drive / extension):
// TRUE when SHGetFileInfo returns a usable, non-generic icon.
static BOOL MicpeShellProbeAttrs(LPCTSTR name, DWORD attrs, BOOL checkGeneric)
{
    HICON icon = NULL;
    int iIcon = -1;
    if (!MicpeShellFileInfoGuarded(name, attrs,
                                   SHGFI_ICON | SHGFI_LARGEICON | SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
                                   &icon, &iIcon) || !icon)
        return FALSE;
    BOOL ok = MicpeIconUsable(icon, 32);
    DestroyIcon(icon);
    if (!ok)
        return FALSE;
    if (checkGeneric) {
        int docIdx, appIdx;
        MicpeGenericIconIndexes(&docIdx, &appIdx);
        if ((docIdx >= 0 && iIcon == docIdx) || (appIdx >= 0 && iIcon == appIdx))
            return FALSE;
    }
    return TRUE;
}

// ---------------------------------------------------------------------------
// v0.7.4 system-known icons (explorer / settings), v0.7.5 corrected
// to the app icons: File Explorer takes the genuine explorer.exe
// app icon (not the plain Folder icon) and Settings takes the
// Settings gear identity (v0.7.10: imageres gear direct read /
// SystemSettings.exe / stock gear; the immersive Settings CLSID
// route is gone — it yielded a two-person artwork). This PC
// (v0.7.10) takes the imageres -109 artwork. The File Explorer
// seed target is the core exe itself and the Settings component
// exe carries only a generic app icon, so their surfaces must
// not show the target's own icon: the system icon is resolved
// explicitly here and shared by the start menu, the taskbar
// pinned icons and the seeded shortcuts.
// ---------------------------------------------------------------------------

// Extract one icon resource at exactly `size` px and keep it only
// when it draws real pixels at that size. v0.7.8: the direct
// resource read runs first; PrivateExtractIconsW is the fallback
// for resources the direct route cannot read.
static HICON MicpeExtractIconAtSize(LPCTSTR path, int index, int size)
{
    if (!path || !*path || !MicpeFileExists(path))
        return NULL;
    if (size < 8)
        size = 8;
    if (size > 256)
        size = 256;
    HICON direct = MicpeDirectResourceIcon(path, index, size);
    if (direct)
        return direct;
    WCHAR wpath[MAX_PATH];
    MicpeToWide(path, wpath, MAX_PATH);
    HICON icon = NULL;
    UINT n = PrivateExtractIconsW(wpath, index, size, size, &icon, NULL, 1, 0);
    if (n == 0 || !icon)
        return NULL;
    if (!MicpeIconUsable(icon, size)) {
        DestroyIcon(icon);
        return NULL;
    }
    return icon;
}

// Genuine Windows app exe usable as an icon source for `name`, or
// FALSE when the file is absent or is one of our own components
// (in PE the explorer.exe / SystemSettings.exe names can resolve
// to our shims, whose icons are generic). The guard compares file
// sizes against the core exe and the sibling component exes, the
// same technique the Rust side uses for Taskmgr.exe.
static BOOL MicpeKnownAppPath(LPCTSTR name, LPTSTR pathOut, DWORD pathChars)
{
    LPCTSTR rel = NULL;
    if (!name)
        return FALSE;
    if (_tcsicmp(name, TEXT("explorer")) == 0)
        rel = TEXT("explorer.exe");
    else if (_tcsicmp(name, TEXT("settings")) == 0)
        rel = TEXT("ImmersiveControlPanel\\SystemSettings.exe");
    else
        return FALSE;
    if (!MicpeSystemToolPath(rel, pathOut, pathChars))
        return FALSE;
    WIN32_FILE_ATTRIBUTE_DATA appData;
    if (!GetFileAttributesEx(pathOut, GetFileExInfoStandard, &appData))
        return FALSE;
    TCHAR selfPath[MAX_PATH] = TEXT("");
    GetModuleFileName(NULL, selfPath, MAX_PATH);
    LPCTSTR ours[3] = { selfPath, NULL, NULL };
    TCHAR siblingExplorer[MAX_PATH] = TEXT("");
    TCHAR siblingSettings[MAX_PATH] = TEXT("");
    if (MicpeSiblingPath(TEXT("MICPE-Explorer.exe"), siblingExplorer, MAX_PATH))
        ours[1] = siblingExplorer;
    if (MicpeSiblingPath(MICPE_EXE_SETTINGS, siblingSettings, MAX_PATH))
        ours[2] = siblingSettings;
    for (int i = 0; i < 3; ++i) {
        if (!ours[i] || !ours[i][0])
            continue;
        WIN32_FILE_ATTRIBUTE_DATA ourData;
        if (GetFileAttributesEx(ours[i], GetFileExInfoStandard, &ourData) &&
            ourData.nFileSizeHigh == appData.nFileSizeHigh &&
            ourData.nFileSizeLow == appData.nFileSizeLow &&
            (appData.nFileSizeHigh != 0 || appData.nFileSizeLow != 0))
            return FALSE; // our own exe under the app name: generic icon
    }
    return TRUE;
}

// App-exe icon route: explorer -> genuine explorer.exe,0;
// settings -> genuine SystemSettings.exe,0. With wantIcon set the
// HICON at `size` is returned; otherwise the probing
// (path, index) location for shortcut seeding.
static BOOL MicpeKnownFromSystemFile(LPCTSTR name, int size, BOOL wantIcon,
                                     HICON *iconOut,
                                     LPTSTR pathOut, DWORD pathChars, int *indexOut,
                                     LPTSTR detailOut, DWORD detailChars)
{
    TCHAR path[MAX_PATH];
    if (!MicpeKnownAppPath(name, path, MAX_PATH))
        return FALSE;
    if (wantIcon) {
        HICON icon = MicpeExtractIconAtSize(path, 0, size);
        if (!icon)
            return FALSE;
        *iconOut = icon;
    } else {
        if (!MicpeProbeIconResource(path, 0))
            return FALSE;
        if (FAILED(StringCchCopy(pathOut, pathChars, path)))
            return FALSE;
        *indexOut = 0;
    }
    StringCchPrintf(detailOut, detailChars, TEXT("app:%s,0"),
                    _tcsicmp(name, TEXT("explorer")) == 0
                        ? TEXT("explorer.exe")
                        : TEXT("SystemSettings.exe"));
    return TRUE;
}

// Stock-icon route (icon only, no file location): the Settings
// gear from SHGetStockIconInfo, the last system resort before the
// built-in fallback.
// Build an alpha-DIB icon from premultiplied BGRA pixels
// (size x size) via CreateIconIndirect.
static HICON MicpeIconFromPremulPixels(const DWORD *srcPx, int size)
{
    HDC dc = CreateCompatibleDC(NULL);
    if (!dc)
        return NULL;
    BITMAPINFO bmi;
    ZeroMemory(&bmi, sizeof(bmi));
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = size;
    bmi.bmiHeader.biHeight = -size;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    void *bits = NULL;
    HBITMAP dib = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
    DeleteDC(dc);
    if (!dib || !bits) {
        if (dib) DeleteObject(dib);
        return NULL;
    }
    memcpy(bits, srcPx, (size_t)size * size * 4);
    std::vector<BYTE> zeroMask(((size + 15) / 16) * 2 * size, 0);
    HBITMAP mask = CreateBitmap(size, size, 1, 1, &zeroMask[0]);
    ICONINFO ii;
    ZeroMemory(&ii, sizeof(ii));
    ii.fIcon = TRUE;
    ii.hbmColor = dib;
    ii.hbmMask = mask;
    HICON out = CreateIconIndirect(&ii);
    DeleteObject(dib);
    if (mask) DeleteObject(mask);
    return out;
}

// Stock Settings gear pixels straight from the system image
// list's strip bitmaps (ImageList_GetImageInfo + GetDIBits).
// Every icon-render path for the stock handle comes back
// blank or black in this process (memory DCs, window DCs,
// CopyImage, GetIconInfo — v0.7.10 CI), but the image list
// strip is a plain DIBSection whose bits read directly.
static HICON MicpeStockGearFromStrip(int size)
{
    SHSTOCKICONINFO sii;
    ZeroMemory(&sii, sizeof(sii));
    sii.cbSize = sizeof(sii);
    if (FAILED(SHGetStockIconInfo(SIID_SETTINGS, SHGSI_SYSICONINDEX, &sii)))
        return NULL;
    SHFILEINFO sfi;
    ZeroMemory(&sfi, sizeof(sfi));
    UINT shgfi = SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES |
                 (size > 16 ? SHGFI_LARGEICON : SHGFI_SMALLICON);
    HIMAGELIST himl = (HIMAGELIST)SHGetFileInfo(TEXT("C:\\Windows"),
                                                FILE_ATTRIBUTE_DIRECTORY,
                                                &sfi, sizeof(sfi), shgfi);
    if (!himl)
        return NULL;
    // Materialise the entry (lazy list tail).
    HICON warm = ImageList_GetIcon(himl, sii.iSysImageIndex, ILD_TRANSPARENT);
    if (warm)
        DestroyIcon(warm);
    IMAGEINFO info;
    ZeroMemory(&info, sizeof(info));
    if (!ImageList_GetImageInfo(himl, sii.iSysImageIndex, &info) || !info.hbmImage)
        return NULL;
    BITMAP bm;
    if (!GetObject(info.hbmImage, sizeof(bm), &bm) || bm.bmWidth <= 0 || bm.bmHeight <= 0)
        return NULL;
    int sw = bm.bmWidth, sh = bm.bmHeight;
    int cellW = info.rcImage.right - info.rcImage.left;
    int cellH = info.rcImage.bottom - info.rcImage.top;
    if (cellW <= 0 || cellH <= 0)
        return NULL;
    // BitBlt the cell out of the strip: GetDIBits readback
    // of the strip yields zeros in this process (v0.7.10
    // CI), while GDI blits (the paint path) transfer the
    // pixels correctly.
    HDC screenDc = GetDC(NULL);
    HDC srcDc = CreateCompatibleDC(screenDc);
    HDC dstDc = CreateCompatibleDC(screenDc);
    BITMAPINFO bmi;
    ZeroMemory(&bmi, sizeof(bmi));
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = cellW;
    bmi.bmiHeader.biHeight = -cellH;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    void *cellBits = NULL;
    HBITMAP cellDib = dstDc ? CreateDIBSection(dstDc, &bmi, DIB_RGB_COLORS, &cellBits, NULL, 0) : NULL;
    if (!srcDc || !dstDc || !cellDib || !cellBits) {
        if (cellDib) DeleteObject(cellDib);
        if (srcDc) DeleteDC(srcDc);
        if (dstDc) DeleteDC(dstDc);
        ReleaseDC(NULL, screenDc);
        return NULL;
    }
    HGDIOBJ oldSrc = SelectObject(srcDc, info.hbmImage);
    HGDIOBJ oldDst = SelectObject(dstDc, cellDib);
    BOOL bltOk = BitBlt(dstDc, 0, 0, cellW, cellH, srcDc, info.rcImage.left, info.rcImage.top, SRCCOPY);
    {
        // Diagnostic: blit cell 0 too and compare ink, to tell
        // a blank gear cell from a broken strip readback.
        BitBlt(dstDc, 0, 0, cellW, cellH, srcDc, 0, 0, SRCCOPY);
        DWORD *cp = (DWORD *)cellBits;
        int cell0Ink = 0;
        for (int i = 0; i < cellW * cellH; ++i) if ((cp[i] & 0x00FFFFFF) != 0) ++cell0Ink;
        TCHAR bmsg[192];
        StringCchPrintf(bmsg, 192, TEXT("icon stock-strip blit ok=%d err=%lu strip=%dx%d rc=%ld,%ld cell0Ink=%d count=%d"),
                        bltOk ? 1 : 0, (unsigned long)GetLastError(), sw, sh,
                        (long)info.rcImage.left, (long)info.rcImage.top, cell0Ink,
                        ImageList_GetImageCount(himl));
        MicpeSeedLog(bmsg);
        BitBlt(dstDc, 0, 0, cellW, cellH, srcDc, info.rcImage.left, info.rcImage.top, SRCCOPY);
    }
    SelectObject(srcDc, oldSrc);
    SelectObject(dstDc, oldDst);
    DeleteDC(srcDc);
    DeleteDC(dstDc);
    ReleaseDC(NULL, screenDc);
    std::vector<DWORD> cell((size_t)cellW * cellH, 0);
    memcpy(&cell[0], cellBits, (size_t)cellW * cellH * 4);
    DeleteObject(cellDib);
    bool anyAlpha = false;
    for (size_t i = 0; i < cell.size(); ++i) {
        if ((BYTE)(cell[i] >> 24) > 0) { anyAlpha = true; break; }
    }
    if (!anyAlpha && info.hbmMask) {
        BITMAP mbm;
        if (GetObject(info.hbmMask, sizeof(mbm), &mbm) && mbm.bmWidth > 0 && mbm.bmHeight > 0) {
            int maskRow = ((mbm.bmWidth + 15) / 16) * 2;
            std::vector<BYTE> maskBits((size_t)maskRow * mbm.bmHeight, 0);
            if (GetBitmapBits(info.hbmMask, (LONG)maskBits.size(), &maskBits[0])) {
                for (int y = 0; y < cellH; ++y) {
                    for (int x = 0; x < cellW; ++x) {
                        int mx = info.rcImage.left + x, my = info.rcImage.top + y;
                        if (mx < mbm.bmWidth && my < mbm.bmHeight) {
                            BYTE mb = maskBits[my * maskRow + mx / 8];
                            if (!(mb & (0x80 >> (mx % 8))))
                                cell[y * cellW + x] |= 0xFF000000;
                        }
                    }
                }
            }
        }
    }
    int ink = 0, opaque = 0;
    for (size_t i = 0; i < cell.size(); ++i) {
        BYTE a = (BYTE)(cell[i] >> 24);
        BYTE r = (BYTE)(cell[i] >> 16), g = (BYTE)(cell[i] >> 8), b = (BYTE)cell[i];
        if (a >= 200) ++opaque;
        if ((cell[i] & 0x00FFFFFF) != 0) ++ink;
        cell[i] = ((DWORD)a << 24) | ((DWORD)(r * a / 255) << 16) |
                  ((DWORD)(g * a / 255) << 8) | (DWORD)(b * a / 255);
    }
    {
        TCHAR amsg[160];
        StringCchPrintf(amsg, 160, TEXT("icon stock-strip size=%d sysidx=%d cell=%dx%d ink=%d opaque=%d anyAlpha=%d"),
                        size, sii.iSysImageIndex, cellW, cellH, ink, opaque, anyAlpha ? 1 : 0);
        MicpeSeedLog(amsg);
    }
    if (ink < 3)
        return NULL;
    if (cellW == size && cellH == size)
        return MicpeIconFromPremulPixels(&cell[0], size);
    // Scale the cell to the requested size via an icon copy.
    HICON native = MicpeIconFromPremulPixels(&cell[0], cellW);
    if (!native)
        return NULL;
    HICON scaled = (HICON)CopyImage(native, IMAGE_ICON, size, size, 0);
    DestroyIcon(native);
    return scaled;
}

// Convert an icon to an alpha-DIB icon by rendering its
// CopyImage copy into a zeroed DIBSection (the taskbar's
// MicpeMakeTaskIcon validation render). Used for non-stock
// icons; the stock gear takes MicpeStockGearFromStrip
// because stock handles render blank through every GDI
// path in this process (v0.7.10 CI).
static HICON MicpeIconToAlphaDib(HICON icon, int size)
{
    if (!icon || size <= 0)
        return NULL;
    HICON copy = (HICON)CopyImage(icon, IMAGE_ICON, size, size, 0);
    if (!copy)
        return NULL;
    HDC dc = CreateCompatibleDC(NULL);
    if (!dc) {
        DestroyIcon(copy);
        return NULL;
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
    HBITMAP dib = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!dib || !bits) {
        if (dib) DeleteObject(dib);
        DeleteDC(dc);
        DestroyIcon(copy);
        return NULL;
    }
    HGDIOBJ old = SelectObject(dc, dib);
    memset(bits, 0, (size_t)size * size * 4);
    DrawIconEx(dc, 0, 0, copy, size, size, 0, NULL, DI_NORMAL);
    SelectObject(dc, old);
    DeleteDC(dc);
    DestroyIcon(copy);
    std::vector<BYTE> zeroMask(((size + 15) / 16) * 2 * size, 0);
    HBITMAP mask = CreateBitmap(size, size, 1, 1, &zeroMask[0]);
    ICONINFO ii;
    ZeroMemory(&ii, sizeof(ii));
    ii.fIcon = TRUE;
    ii.hbmColor = dib;
    ii.hbmMask = mask;
    HICON out = CreateIconIndirect(&ii);
    DeleteObject(dib);
    if (mask) DeleteObject(mask);
    return out;
}

static HICON MicpeKnownFromStock(LPCTSTR name, int size,
                                 LPTSTR detailOut, DWORD detailChars)
{
    if (!name || _tcsicmp(name, TEXT("settings")) != 0)
        return NULL;
    // Strip-bitmap extraction first (the only path that
    // yields stock pixels in this process); the SHGSI_ICON
    // handle conversion is the fallback.
    for (int attempt = 0; attempt < 3; ++attempt) {
        HICON gear = MicpeStockGearFromStrip(size);
        if (gear && MicpeIconUsable(gear, size)) {
            StringCchPrintf(detailOut, detailChars, TEXT("stock:SIID_SETTINGS"));
            return gear;
        }
        if (gear)
            DestroyIcon(gear);
        if (attempt < 2)
            Sleep(10);
    }
    UINT flags = SHGSI_ICON | (size > 16 ? SHGSI_LARGEICON : SHGSI_SMALLICON);
    SHSTOCKICONINFO sii;
    ZeroMemory(&sii, sizeof(sii));
    sii.cbSize = sizeof(sii);
    if (SUCCEEDED(SHGetStockIconInfo(SIID_SETTINGS, flags, &sii)) && sii.hIcon) {
        StringCchPrintf(detailOut, detailChars, TEXT("stock:SIID_SETTINGS"));
        HICON dib = MicpeIconToAlphaDib(sii.hIcon, size);
        if (dib && MicpeIconUsable(dib, size)) {
            DestroyIcon(sii.hIcon);
            return dib;
        }
        if (dib)
            DestroyIcon(dib);
        if (MicpeIconUsable(sii.hIcon, size))
            return sii.hIcon;
        DestroyIcon(sii.hIcon);
    }
    return NULL;
}

// v0.7.8 direct table for the known names (ICON-DIRECTREAD-MAP):
// settings takes the imageres gear (-67..-69), explorer the
// imageres computer artwork (-109/-15), thispc the This PC
// artwork (-109, then -15), read straight out of the resource
// directory before any registry or shell-service route. With
// wantIcon set the HICON at `size` is returned; otherwise the
// probing (path, index) location form is returned.
static BOOL MicpeKnownFromDirect(LPCTSTR name, int size, BOOL wantIcon,
                                 HICON *iconOut,
                                 LPTSTR pathOut, DWORD pathChars, int *indexOut,
                                 LPTSTR detailOut, DWORD detailChars)
{
    static const int settingsIdx[3] = { -67, -68, -69 };
    static const int explorerIdx[2] = { -109, -15 };
    static const int thispcIdx[2] = { -109, -15 };
    const int *indexes = NULL;
    int count = 0;
    if (!name)
        return FALSE;
    if (_tcsicmp(name, TEXT("settings")) == 0) {
        indexes = settingsIdx;
        count = 3;
    } else if (_tcsicmp(name, TEXT("explorer")) == 0) {
        indexes = explorerIdx;
        count = 2;
    } else if (_tcsicmp(name, TEXT("thispc")) == 0) {
        indexes = thispcIdx;
        count = 2;
    } else {
        return FALSE;
    }
    TCHAR imageres[MAX_PATH];
    if (!MicpeSystemToolPath(TEXT("System32\\imageres.dll"), imageres, MAX_PATH))
        return FALSE;
    for (int i = 0; i < count; ++i) {
        if (wantIcon) {
            HICON icon = MicpeDirectResourceIcon(imageres, indexes[i], size);
            if (!icon)
                continue;
            *iconOut = icon;
        } else {
            if (!MicpeDirectResourceShared(imageres, indexes[i], 32))
                continue;
            if (FAILED(StringCchCopy(pathOut, pathChars, imageres)))
                continue;
            *indexOut = indexes[i];
        }
        StringCchPrintf(detailOut, detailChars, TEXT("direct:imageres.dll,%d"), indexes[i]);
        return TRUE;
    }
    return FALSE;
}

HICON MicpeSystemKnownIcon(LPCTSTR name, int size)
{
    if (size < 8)
        size = 8;
    if (size > 256)
        size = 256;
    // v0.7.8: process-wide cache — each (name, size) resolves once
    // and logs once (the PE log showed settings resolved 38
    // times). Callers still receive an owned copy.
    std::wstring key = MicpeIconKey(TEXT("known"), name ? name : TEXT(""), size);
    HICON shared = NULL;
    if (MicpeIconCacheLookup(key, shared)) {
        HICON copy = MicpeIconCopyChecked(shared, size);
        if (copy)
            return copy;
        // A cached icon whose copy transiently fails the
        // usable check must not demote the surface to the
        // built-in fallback for the whole session (v0.7.10
        // CI: pinned Settings went blank on the second menu
        // open). Fall through and re-resolve.
    }

    HICON icon = NULL;
    LPCTSTR source = TEXT("none");
    TCHAR detail[256] = TEXT("no-usable-system-icon");
    if (name && (_tcsicmp(name, TEXT("explorer")) == 0 ||
                 _tcsicmp(name, TEXT("settings")) == 0 ||
                 _tcsicmp(name, TEXT("thispc")) == 0)) {
        // Route order: explorer takes the genuine explorer.exe
        // app icon first (the imageres -109 artwork is This PC,
        // not File Explorer), then the direct table. Settings
        // identity first (v0.7.10): the stock SIID_SETTINGS
        // gear, which the shell maps to the gear artwork on
        // every Windows build; the imageres direct table
        // (-67..-69) is only the next resort because imageres
        // icon ids are not stable across builds (on the Server
        // 2022 CI runner -67 is a page-with-gears document
        // artwork, not the gear), then the genuine
        // SystemSettings.exe app icon. The Settings CLSID
        // {60632754} registry route is gone (it extracted a
        // two-person artwork on the runner — usable but
        // wrong). This PC takes the direct imageres -109
        // artwork (then -15); when the direct read fails the
        // caller falls back to the built-in computer icon
        // (resource 302).
        if (_tcsicmp(name, TEXT("explorer")) == 0) {
            if (MicpeKnownFromSystemFile(name, size, TRUE, &icon,
                                         NULL, 0, NULL, detail, 256)) {
                source = TEXT("system");
            } else if (MicpeKnownFromDirect(name, size, TRUE, &icon,
                                            NULL, 0, NULL, detail, 256)) {
                source = TEXT("system");
            }
        } else if (_tcsicmp(name, TEXT("thispc")) == 0) {
            if (MicpeKnownFromDirect(name, size, TRUE, &icon,
                                     NULL, 0, NULL, detail, 256)) {
                source = TEXT("system");
            }
        } else {
            // Settings: stock gear only. The imageres direct
            // table (-67..-69) is not a gear on every build
            // (Server 2022: page-with-gears document), and the
            // stock resource itself can be a blank placeholder
            // (imageres -121 single blank frame there); when
            // the stock route yields no usable gear the caller
            // falls back to the built-in Fluent gear, which is
            // the correct gear artwork on every build.
            icon = MicpeKnownFromStock(name, size, detail, 256);
            if (icon)
                source = TEXT("system");
        }
    } else {
        StringCchCopy(detail, 256, TEXT("unknown-name"));
    }
    // The resolved icon becomes the shared cached icon. A
    // NULL verdict is NOT cached: transient GDI failures
    // during bulk icon loads would otherwise poison the
    // whole session (v0.7.10 CI). Only this resolving call
    // logs.
    if (icon)
        MicpeIconCacheStore(key, icon);
    HICON canonical = NULL;
    MicpeIconCacheLookup(key, canonical);
    TCHAR msg[512];
    StringCchPrintf(msg, 512, TEXT("icon known:%s:%d source=%s detail=%s pid=%lu"),
                    name ? name : TEXT(""), size, source, detail,
                    (unsigned long)GetCurrentProcessId());
    MicpeSeedLog(msg);
    return MicpeIconCopyChecked(canonical, size);
}

// v0.7.8: an executable's own icon, direct resource read first
// (inside MicpeExtractIconAtSize), process-cached by path + size
// so task buttons and pinned icons resolve each exe once.
HICON MicpeAppIcon(LPCTSTR exePath, int size)
{
    if (!exePath || !*exePath || !MicpeFileExists(exePath))
        return NULL;
    if (size < 8)
        size = 8;
    if (size > 256)
        size = 256;
    std::wstring key = MicpeIconKey(TEXT("app"), exePath, size);
    HICON shared = NULL;
    if (MicpeIconCacheLookup(key, shared)) {
        HICON copy = MicpeIconCopyChecked(shared, size);
        if (copy)
            return copy;
        // Transient copy failure: re-resolve below instead of
        // demoting the surface to a fallback (v0.7.10 CI).
    }
    HICON icon = MicpeExtractIconAtSize(exePath, 0, size);
    if (icon)
        MicpeIconCacheStore(key, icon);
    HICON canonical = NULL;
    MicpeIconCacheLookup(key, canonical);
    TCHAR msg[512];
    StringCchPrintf(msg, 512, TEXT("icon app:%s:%d source=%s detail=%s"),
                    exePath, size,
                    canonical ? TEXT("system") : TEXT("none"),
                    canonical ? TEXT("exe-resource-direct") : TEXT("no-usable-exe-icon"));
    MicpeSeedLog(msg);
    return MicpeIconCopyChecked(canonical, size);
}

// An owned, pixel-checked copy of a window/class icon. The shared
// default app icon (IDI_APPLICATION) counts as "no icon" so the
// chain can fall through to the owning exe's resource.
static HICON MicpeWindowCopyChecked(HICON src, int size)
{
    if (!src)
        return NULL;
    if (src == LoadIcon(NULL, IDI_APPLICATION))
        return NULL;
    HICON copy = (HICON)CopyImage(src, IMAGE_ICON, size, size, 0);
    if (copy && MicpeIconUsable(copy, size))
        return copy;
    if (copy)
        DestroyIcon(copy);
    return NULL;
}

#ifndef PROCESS_QUERY_LIMITED_INFORMATION
#define PROCESS_QUERY_LIMITED_INFORMATION 0x1000
#endif

static BOOL MicpeWindowExePathInternal(HWND hwnd, LPTSTR pathOut, DWORD pathChars)
{
    DWORD pid = 0;
    GetWindowThreadProcessId(hwnd, &pid);
    if (!pid)
        return FALSE;
    HANDLE proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!proc)
        return FALSE;
    WCHAR wpath[MAX_PATH];
    DWORD n = MAX_PATH;
    BOOL ok = QueryFullProcessImageNameW(proc, 0, wpath, &n);
    CloseHandle(proc);
    if (!ok)
        return FALSE;
#ifdef UNICODE
    return SUCCEEDED(StringCchCopyW(pathOut, pathChars, wpath));
#else
    return WideCharToMultiByte(CP_ACP, 0, wpath, -1, pathOut, (int)pathChars, NULL, NULL) > 0;
#endif
}

#ifdef _WIN64
#define MICPE_GCLP_HICON GCLP_HICON
#define MICPE_GCLP_HICONSM GCLP_HICONSM
#else
#define MICPE_GCLP_HICON GCL_HICON
#define MICPE_GCLP_HICONSM GCL_HICONSM
#endif

// v0.7.8: identity-first window icon for task buttons. The
// window's own icon wins (WM_GETICON with a 200ms abort-if-hung
// guard, then the class icons); the owning exe's identity is the
// last stage (MICPE Settings / File Explorer through the
// system-known icons, everything else through its exe resource).
// Every stage is pixel-checked, so the generic placeholder never
// replaces a good icon.
HICON MicpeWindowIcon(HWND hwnd, int size)
{
    if (!hwnd || !IsWindow(hwnd))
        return NULL;
    if (size < 8)
        size = 8;
    if (size > 256)
        size = 256;
    UINT order[3] = {
        size > 24 ? (UINT)ICON_BIG : (UINT)ICON_SMALL,
        (UINT)ICON_SMALL2,
        size > 24 ? (UINT)ICON_SMALL : (UINT)ICON_BIG,
    };
    for (int i = 0; i < 3; ++i) {
        DWORD_PTR result = 0;
        SendMessageTimeout(hwnd, WM_GETICON, order[i], 0, SMTO_ABORTIFHUNG, 200, &result);
        HICON icon = MicpeWindowCopyChecked((HICON)result, size);
        if (icon)
            return icon;
    }
    int classOrder[2] = {
        size > 24 ? MICPE_GCLP_HICON : MICPE_GCLP_HICONSM,
        size > 24 ? MICPE_GCLP_HICONSM : MICPE_GCLP_HICON,
    };
    for (int i = 0; i < 2; ++i) {
        HICON icon = MicpeWindowCopyChecked((HICON)GetClassLongPtr(hwnd, classOrder[i]), size);
        if (icon)
            return icon;
    }
    TCHAR exePath[MAX_PATH];
    if (MicpeWindowExePathInternal(hwnd, exePath, MAX_PATH)) {
        LPCTSTR fileName = _tcsrchr(exePath, TEXT('\\'));
        fileName = fileName ? fileName + 1 : exePath;
        if (_tcsicmp(fileName, MICPE_EXE_SETTINGS) == 0)
            return MicpeSystemKnownIcon(TEXT("settings"), size);
        TCHAR selfPath[MAX_PATH] = TEXT("");
        GetModuleFileName(NULL, selfPath, MAX_PATH);
        LPCTSTR selfName = _tcsrchr(selfPath, TEXT('\\'));
        selfName = selfName ? selfName + 1 : selfPath;
        if (_tcsicmp(fileName, TEXT("MICPE-Explorer.exe")) == 0 ||
            (selfName[0] && _tcsicmp(fileName, selfName) == 0))
            return MicpeSystemKnownIcon(TEXT("explorer"), size);
        return MicpeAppIcon(exePath, size);
    }
    return NULL;
}

// Write one HKCU shell verb: <classesKey>\shell\<verbKey> with the display
// name as default value and <verbKey>\command pointing at the archive exe.
// commandTemplate uses %1 (item) or %V (background folder) placeholders.
static void MicpeWriteVerb(LPCTSTR classesKey, LPCTSTR verbKey,
                           LPCTSTR displayName, LPCTSTR archivePath,
                           LPCTSTR verbArg, LPCTSTR placeholder)
{
    TCHAR keyPath[MAX_PATH];
    StringCchPrintf(keyPath, MAX_PATH, TEXT("%s\\shell\\%s"), classesKey, verbKey);

    HKEY key = NULL;
    if (RegCreateKeyEx(HKEY_CURRENT_USER, keyPath, 0, NULL, 0, KEY_WRITE,
                       NULL, &key, NULL) != ERROR_SUCCESS)
        return;
    RegSetValueEx(key, NULL, 0, REG_SZ, (const BYTE *)displayName,
                  (DWORD)((_tcslen(displayName) + 1) * sizeof(TCHAR)));
    RegCloseKey(key);

    StringCchPrintf(keyPath, MAX_PATH, TEXT("%s\\shell\\%s\\command"),
                    classesKey, verbKey);
    if (RegCreateKeyEx(HKEY_CURRENT_USER, keyPath, 0, NULL, 0, KEY_WRITE,
                       NULL, &key, NULL) != ERROR_SUCCESS)
        return;
    TCHAR command[MAX_PATH + 64];
    StringCchPrintf(command, MAX_PATH + 64, TEXT("\"%s\" %s \"%s\""),
                    archivePath, verbArg, placeholder);
    RegSetValueEx(key, NULL, 0, REG_SZ, (const BYTE *)command,
                  (DWORD)((_tcslen(command) + 1) * sizeof(TCHAR)));
    RegCloseKey(key);
}

static void MicpeSeedArchiveVerbs()
{
    TCHAR archivePath[MAX_PATH];
    if (!MicpeSiblingPath(MICPE_EXE_ARCHIVE, archivePath, MAX_PATH))
        return;

    // Archive extensions. SystemFileAssociations verbs apply to every file
    // with the extension regardless of its ProgID association; the plain
    // extension key is written as well for associations that resolve
    // through it. HKCU only, never HKLM.
    static const LPCTSTR archiveExts[] = {
        TEXT(".7z"), TEXT(".zip"), TEXT(".rar"), TEXT(".tar"),
        TEXT(".gz"), TEXT(".bz2"), TEXT(".xz"), TEXT(".cab"),
    };
    for (size_t i = 0; i < sizeof(archiveExts) / sizeof(archiveExts[0]); ++i) {
        TCHAR classesKey[MAX_PATH];
        StringCchPrintf(classesKey, MAX_PATH,
                        TEXT("Software\\Classes\\SystemFileAssociations\\%s"),
                        archiveExts[i]);
        MicpeWriteVerb(classesKey, TEXT("MICPEExtractHere"), TEXT("解压到此处"),
                       archivePath, TEXT("extract-here"), TEXT("%1"));
        MicpeWriteVerb(classesKey, TEXT("MICPEExtractTo"), TEXT("解压到文件夹"),
                       archivePath, TEXT("extract-to"), TEXT("%1"));

        StringCchPrintf(classesKey, MAX_PATH, TEXT("Software\\Classes\\%s"),
                        archiveExts[i]);
        MicpeWriteVerb(classesKey, TEXT("MICPEExtractHere"), TEXT("解压到此处"),
                       archivePath, TEXT("extract-here"), TEXT("%1"));
        MicpeWriteVerb(classesKey, TEXT("MICPEExtractTo"), TEXT("解压到文件夹"),
                       archivePath, TEXT("extract-to"), TEXT("%1"));
    }

    // Folders: compress. Directory\Background uses %V (the folder whose
    // background was right-clicked); Directory uses %1.
    MicpeWriteVerb(TEXT("Software\\Classes\\Directory"), TEXT("MICPECompress"),
                   TEXT("压缩为 7z"), archivePath, TEXT("compress"), TEXT("%1"));
    MicpeWriteVerb(TEXT("Software\\Classes\\Directory\\Background"),
                   TEXT("MICPECompress"), TEXT("压缩为 7z"),
                   archivePath, TEXT("compress"), TEXT("%V"));

    // ISO images: mount / open.
    MicpeWriteVerb(TEXT("Software\\Classes\\SystemFileAssociations\\.iso"),
                   TEXT("MICPEMountIso"), TEXT("挂载"),
                   archivePath, TEXT("mount-iso"), TEXT("%1"));
    MicpeWriteVerb(TEXT("Software\\Classes\\SystemFileAssociations\\.iso"),
                   TEXT("MICPEOpenIso"), TEXT("打开"),
                   archivePath, TEXT("open-iso"), TEXT("%1"));
    MicpeWriteVerb(TEXT("Software\\Classes\\.iso"), TEXT("MICPEMountIso"),
                   TEXT("挂载"), archivePath, TEXT("mount-iso"), TEXT("%1"));
    MicpeWriteVerb(TEXT("Software\\Classes\\.iso"), TEXT("MICPEOpenIso"),
                   TEXT("打开"), archivePath, TEXT("open-iso"), TEXT("%1"));
}

// Built-in icon set (v0.7.3 icon rule, user directive: default to
// the system icon on every surface; built-in icons only fill gaps).
// The icons live as ICON resources in MICPE-Shell.exe (300-318,
// generated from the Fluent UI System Icons set, MIT; see
// third_party/fluentui-system-icons/PROVENANCE.json). Seeding is
// probe-driven: before writing a DefaultIcon override, the current
// system registration is probed (registry value -> icon file ->
// PrivateExtractIcons + pixel check, plus an SHGetFileInfo shell
// probe for shell-internal defaults). A usable system icon is kept
// untouched (and any stale built-in override from an earlier
// version is removed); only a missing, dangling or blank system
// icon gets the built-in override, so DefView (desktop, file
// windows, This PC) still renders real icons in a minimal PE whose
// system icon chain returns blanks. Every verdict is logged
// (system-kept / seeded-builtin + reason) for CI assertions.
// Per-file icons from real applications (exe resources) are
// untouched.
// Write a literal DefaultIcon value string (v0.7.10: the This PC
// direct position "%SystemRoot%\System32\imageres.dll,-109")
// under Software\Classes\<classesKey>\DefaultIcon, HKCU primary
// + HKLM best-effort, same discipline as the built-in writer
// below (which delegates here).
static void MicpeWriteDefaultIconRawValue(LPCTSTR classesKey, LPCTSTR valueName,
                                          LPCTSTR value)
{
    TCHAR keyPath[MAX_PATH];
    StringCchPrintf(keyPath, MAX_PATH, TEXT("Software\\Classes\\%s\\DefaultIcon"), classesKey);
    HKEY roots[2] = { HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE };
    for (int i = 0; i < 2; ++i) {
        HKEY key = NULL;
        LONG rc = RegCreateKeyEx(roots[i], keyPath, 0, NULL, 0, KEY_WRITE,
                                 NULL, &key, NULL);
        if (rc != ERROR_SUCCESS && i == 1) {
            MicpeEnableBackupRestorePrivileges();
            rc = RegCreateKeyEx(roots[i], keyPath, 0, NULL, REG_OPTION_BACKUP_RESTORE,
                                KEY_WRITE, NULL, &key, NULL);
        }
        TCHAR msg[512];
        StringCchPrintf(msg, 512, TEXT("seed DefaultIcon %s %s -> %s rc=%ld"),
                        i == 0 ? TEXT("HKCU") : TEXT("HKLM"), classesKey, value, rc);
        MicpeSeedLog(msg);
        if (rc != ERROR_SUCCESS)
            continue;
        RegSetValueEx(key, valueName, 0, REG_SZ, (const BYTE *)value,
                      (DWORD)((lstrlen(value) + 1) * sizeof(TCHAR)));
        RegCloseKey(key);
    }
}

static void MicpeWriteDefaultIconValue(LPCTSTR classesKey, LPCTSTR valueName,
                                       LPCTSTR exePath, int resId)
{
    TCHAR value[MAX_PATH + 16];
    StringCchPrintf(value, MAX_PATH + 16, TEXT("%s,-%d"), exePath, resId);
    MicpeWriteDefaultIconRawValue(classesKey, valueName, value);
}

// Desktop namespace icons (Recycle Bin, This PC) are resolved by
// shell32 from Explorer\CLSID\<clsid>\DefaultIcon, not from the
// Classes\CLSID key (CI run 167: Classes HKCU+HKLM both seeded,
// SHGetFileInfo still returned imageres.dll,-55). Seed that key
// too, HKCU primary + HKLM best-effort with the same DACL bypass.
static void MicpeWriteExplorerClsidRawValue(LPCTSTR clsid, LPCTSTR valueName,
                                            LPCTSTR value)
{
    TCHAR keyPath[MAX_PATH];
    StringCchPrintf(keyPath, MAX_PATH,
                    TEXT("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\CLSID\\%s\\DefaultIcon"),
                    clsid);
    HKEY roots[2] = { HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE };
    for (int i = 0; i < 2; ++i) {
        HKEY key = NULL;
        LONG rc = RegCreateKeyEx(roots[i], keyPath, 0, NULL, 0, KEY_WRITE,
                                 NULL, &key, NULL);
        if (rc != ERROR_SUCCESS && i == 1) {
            MicpeEnableBackupRestorePrivileges();
            rc = RegCreateKeyEx(roots[i], keyPath, 0, NULL, REG_OPTION_BACKUP_RESTORE,
                                KEY_WRITE, NULL, &key, NULL);
        }
        TCHAR msg[512];
        StringCchPrintf(msg, 512, TEXT("seed ExplorerCLSID %s %s -> %s rc=%ld"),
                        i == 0 ? TEXT("HKCU") : TEXT("HKLM"), clsid, value, rc);
        MicpeSeedLog(msg);
        if (rc != ERROR_SUCCESS)
            continue;
        RegSetValueEx(key, valueName, 0, REG_SZ, (const BYTE *)value,
                      (DWORD)((lstrlen(value) + 1) * sizeof(TCHAR)));
        RegCloseKey(key);
    }
}

static void MicpeWriteExplorerClsidIcon(LPCTSTR clsid, LPCTSTR valueName,
                                        LPCTSTR exePath, int resId)
{
    TCHAR value[MAX_PATH + 16];
    StringCchPrintf(value, MAX_PATH + 16, TEXT("%s,-%d"), exePath, resId);
    MicpeWriteExplorerClsidRawValue(clsid, valueName, value);
}

// Shortcut arrow overlay: DefView and every IShellView draw the
// overlay icon named by Shell Icons value "29" on items with
// SFGAO_LINK (all .lnk shortcuts, including the seeded This PC
// fallback). The user directive (2026-12-16) is no arrows anywhere,
// so seed "29" to the built-in fully transparent icon (-319). Route
// notes: removing lnkfile's IsShortcut was rejected because it also
// changes SFGAO_LINK semantics that verbs and the open chain rely
// on; pointing "29" at a system blank icon (shell32.dll,50) was
// rejected because icon indices are not stable across PE images and
// the icon rules require built-in assets. The overlay icon is the
// single source both the desktop view and file views read, and this
// runs before the desktop view builds its image list.
static void MicpeSeedNoShortcutArrow(LPCTSTR exePath)
{
    LPCTSTR keyPath = TEXT("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Shell Icons");
    TCHAR value[MAX_PATH + 16];
    StringCchPrintf(value, MAX_PATH + 16, TEXT("%s,-319"), exePath);
    HKEY roots[2] = { HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE };
    for (int i = 0; i < 2; ++i) {
        HKEY key = NULL;
        LONG rc = RegCreateKeyEx(roots[i], keyPath, 0, NULL, 0, KEY_WRITE,
                                 NULL, &key, NULL);
        if (rc != ERROR_SUCCESS && i == 1) {
            MicpeEnableBackupRestorePrivileges();
            rc = RegCreateKeyEx(roots[i], keyPath, 0, NULL, REG_OPTION_BACKUP_RESTORE,
                                KEY_WRITE, NULL, &key, NULL);
        }
        TCHAR msg[384];
        StringCchPrintf(msg, 384, TEXT("seed ShellIcons29 %s -> -319 rc=%ld"),
                        i == 0 ? TEXT("HKCU") : TEXT("HKLM"), rc);
        MicpeSeedLog(msg);
        if (rc != ERROR_SUCCESS)
            continue;
        RegSetValueEx(key, TEXT("29"), 0, REG_SZ, (const BYTE *)value,
                      (DWORD)((lstrlen(value) + 1) * sizeof(TCHAR)));
        RegCloseKey(key);
    }
}

// v0.7.3: hide the Recycle Bin desktop icon (user directive). The
// standard mechanism is HideDesktopIcons\<panel> {CLSID}=1, read by
// the desktop folder when it enumerates namespace items; both the
// NewStartPanel and ClassicStartMenu panels are written so the bin
// stays hidden under either desktop style. HKCU is primary, HKLM
// best-effort. The namespace registration itself is untouched, so
// the Recycle Bin remains fully usable inside Explorer windows.
static void MicpeSeedHideRecycleDesktop()
{
    static const LPCTSTR panels[] = { TEXT("NewStartPanel"), TEXT("ClassicStartMenu") };
    HKEY roots[2] = { HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE };
    for (size_t p = 0; p < sizeof(panels) / sizeof(panels[0]); ++p) {
        TCHAR keyPath[MAX_PATH];
        StringCchPrintf(keyPath, MAX_PATH,
                        TEXT("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\%s"),
                        panels[p]);
        for (int i = 0; i < 2; ++i) {
            HKEY key = NULL;
            LONG rc = RegCreateKeyEx(roots[i], keyPath, 0, NULL, 0, KEY_WRITE,
                                     NULL, &key, NULL);
            if (rc != ERROR_SUCCESS && i == 1) {
                MicpeEnableBackupRestorePrivileges();
                rc = RegCreateKeyEx(roots[i], keyPath, 0, NULL, REG_OPTION_BACKUP_RESTORE,
                                    KEY_WRITE, NULL, &key, NULL);
            }
            if (rc == ERROR_SUCCESS) {
                DWORD one = 1;
                rc = RegSetValueEx(key, TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"),
                                   0, REG_DWORD, (const BYTE *)&one, sizeof(one));
                RegCloseKey(key);
            }
            TCHAR msg[384];
            StringCchPrintf(msg, 384, TEXT("seed HideDesktopIcons %s %s recycle=1 rc=%ld"),
                            i == 0 ? TEXT("HKCU") : TEXT("HKLM"), panels[p], rc);
            MicpeSeedLog(msg);
        }
    }
}

// Shell-probe kinds for the smart seed: when no registry value
// exists, the shell may still have an internal default icon.
enum MicpeIconProbeKind {
    MICPE_PROBE_NONE = 0,
    MICPE_PROBE_CLSID, // probeArg = "{CLSID}"
    MICPE_PROBE_DIR,   // folder attributes probe
    MICPE_PROBE_DRIVE, // drive-root attributes probe
    MICPE_PROBE_EXT,   // probeArg = ".ext", generic-checked
};

// TRUE when the system already provides a usable icon for this
// Classes key (registry route first, shell probe second), so the
// built-in override must not be written. `reason` always describes
// the verdict for the seed log.
static BOOL MicpeSystemIconUsable(LPCTSTR classesKey, LPCTSTR valueName,
                                  LPCTSTR exePath, int probeKind, LPCTSTR probeArg,
                                  LPTSTR reason, DWORD reasonChars)
{
    int reg;
    if (classesKey[0] == TEXT('.'))
        reg = MicpeProbeExtRegistry(classesKey, exePath, reason, reasonChars);
    else
        reg = MicpeProbeClassesRegistry(classesKey, valueName, exePath, reason, reasonChars);
    if (reg == 2 || reg == 1)
        return TRUE; // usable system icon, or "%1" self reference
    if (reg == 0)
        return FALSE; // registered but broken: the built-in fills in
    // No system value: ask the shell itself.
    BOOL shellOk = FALSE;
    switch (probeKind) {
    case MICPE_PROBE_CLSID:
        shellOk = MicpeShellProbeClsid(probeArg);
        break;
    case MICPE_PROBE_DIR:
        shellOk = MicpeShellProbeAttrs(TEXT("micpe-probe-dir"), FILE_ATTRIBUTE_DIRECTORY, FALSE);
        break;
    case MICPE_PROBE_DRIVE:
        shellOk = MicpeShellProbeAttrs(TEXT("C:\\"), FILE_ATTRIBUTE_DIRECTORY, FALSE);
        break;
    case MICPE_PROBE_EXT: {
        TCHAR probeName[MAX_PATH];
        StringCchPrintf(probeName, MAX_PATH, TEXT("micpe-probe%s"), probeArg);
        shellOk = MicpeShellProbeAttrs(probeName, FILE_ATTRIBUTE_NORMAL, TRUE);
        break;
    }
    default:
        break;
    }
    if (shellOk) {
        StringCchCopy(reason, reasonChars, TEXT("shell-default"));
        return TRUE;
    }
    StringCchCopy(reason, reasonChars, TEXT("no-system-icon"));
    return FALSE;
}

// The (path, index) of the system DefaultIcon registered at
// keyPath (HKCU first, then HKLM, skipping our own seeded
// built-in values so the system registration beneath is judged).
// FALSE when no system value is registered.
static BOOL MicpeSystemIconLocation(LPCTSTR keyPath, LPCTSTR valueName,
                                    LPCTSTR exePath, LPTSTR pathOut,
                                    DWORD pathChars, int *indexOut)
{
    HKEY roots[2] = { HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE };
    for (int i = 0; i < 2; ++i) {
        TCHAR value[MAX_PATH + 64];
        if (!MicpeReadRegString(roots[i], keyPath, valueName, value, MAX_PATH + 64))
            continue;
        TCHAR path[MAX_PATH];
        int index = 0;
        if (MicpeParseDefaultIconValue(value, path, MAX_PATH, &index) != 1)
            continue;
        if (MicpeIsOurIconPath(path, exePath))
            continue; // our seeded built-in: judge the system value beneath
        if (FAILED(StringCchCopy(pathOut, pathChars, path)))
            continue;
        *indexOut = index;
        return TRUE;
    }
    return FALSE;
}

// v0.7.10 This PC identity seed: usability is not identity. The
// registered system icon is extracted and pixel-compared with
// the imageres -109 artwork at 32px (zero tolerance — same
// resource, same rendering). A match keeps the system value
// (stale built-in overrides of ours are removed); a mismatch —
// or no system value at all — rewrites the key to the direct
// position "%SystemRoot%\System32\imageres.dll,-109"; only when
// the -109 direct read itself fails does the built-in computer
// icon (302) fill in. The verdict carries identity=match /
// rewritten-direct / builtin for CI.
static void MicpeSeedThisPcIdentity(LPCTSTR keyPath, LPCTSTR valueName,
                                    LPCTSTR exePath, BOOL explorerClsid,
                                    LPCTSTR label)
{
    TCHAR imageres[MAX_PATH];
    BOOL haveImageres = MicpeSystemToolPath(TEXT("System32\\imageres.dll"), imageres, MAX_PATH);
    HICON refIcon = haveImageres ? MicpeDirectResourceIcon(imageres, -109, 32) : NULL;
    TCHAR reason[128] = TEXT("no-system-value");
    BOOL identityMatch = FALSE;
    if (refIcon) {
        TCHAR sysPath[MAX_PATH];
        int sysIndex = 0;
        if (MicpeSystemIconLocation(keyPath, valueName, exePath, sysPath, MAX_PATH, &sysIndex)) {
            HICON sysIcon = MicpeExtractIconAtSize(sysPath, sysIndex, 32);
            if (sysIcon) {
                identityMatch = MicpeIconsIdentical32(sysIcon, refIcon);
                StringCchCopy(reason, 128,
                              identityMatch ? TEXT("pixel-identical") : TEXT("pixel-differs"));
                DestroyIcon(sysIcon);
            } else {
                StringCchCopy(reason, 128, TEXT("system-extract-failed"));
            }
        }
    }
    TCHAR msg[512];
    if (identityMatch) {
        MicpeRemoveOurIconValue(HKEY_CURRENT_USER, keyPath, valueName, exePath);
        MicpeRemoveOurIconValue(HKEY_LOCAL_MACHINE, keyPath, valueName, exePath);
        StringCchPrintf(msg, 512, TEXT("icon-seed %s%s system-kept identity=match reason=%s"),
                        label, valueName ? TEXT(" (named)") : TEXT(""), reason);
        MicpeSeedLog(msg);
    } else if (refIcon) {
        StringCchPrintf(msg, 512, TEXT("icon-seed %s%s rewritten-direct identity=rewritten-direct reason=%s"),
                        label, valueName ? TEXT(" (named)") : TEXT(""), reason);
        MicpeSeedLog(msg);
        if (explorerClsid)
            MicpeWriteExplorerClsidRawValue(TEXT("{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), valueName,
                                            TEXT("%SystemRoot%\\System32\\imageres.dll,-109"));
        else
            MicpeWriteDefaultIconRawValue(TEXT("CLSID\\{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), valueName,
                                          TEXT("%SystemRoot%\\System32\\imageres.dll,-109"));
    } else {
        StringCchPrintf(msg, 512, TEXT("icon-seed %s%s seeded-builtin res=-302 identity=builtin reason=direct-109-unavailable"),
                        label, valueName ? TEXT(" (named)") : TEXT(""));
        MicpeSeedLog(msg);
        if (explorerClsid)
            MicpeWriteExplorerClsidIcon(TEXT("{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), valueName, exePath, 302);
        else
            MicpeWriteDefaultIconValue(TEXT("CLSID\\{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), valueName, exePath, 302);
    }
    if (refIcon)
        DestroyIcon(refIcon);
}

// Smart DefaultIcon seed for one Classes key: keep a usable system
// icon, write the built-in override only into a gap. The verdict
// (system-kept / seeded-builtin + reason) goes to the seed log.
static void MicpeSeedDefaultIconSmart(LPCTSTR classesKey, LPCTSTR valueName,
                                      LPCTSTR exePath, int resId,
                                      int probeKind, LPCTSTR probeArg)
{
    // v0.7.10: This PC is identity-seeded, not usability-seeded.
    if (_tcsicmp(classesKey, TEXT("CLSID\\{20D04FE0-3AEA-1069-A2D8-08002B30309D}")) == 0) {
        TCHAR keyPath[MAX_PATH];
        StringCchPrintf(keyPath, MAX_PATH, TEXT("Software\\Classes\\%s\\DefaultIcon"), classesKey);
        MicpeSeedThisPcIdentity(keyPath, valueName, exePath, FALSE, classesKey);
        return;
    }
    TCHAR reason[128];
    BOOL systemUsable = MicpeSystemIconUsable(classesKey, valueName, exePath,
                                              probeKind, probeArg, reason, 128);
    TCHAR msg[512];
    if (systemUsable) {
        StringCchPrintf(msg, 512, TEXT("icon-seed %s%s system-kept reason=%s"),
                        classesKey, valueName ? TEXT(" (named)") : TEXT(""), reason);
        MicpeSeedLog(msg);
        return;
    }
    StringCchPrintf(msg, 512, TEXT("icon-seed %s%s seeded-builtin res=-%d reason=%s"),
                    classesKey, valueName ? TEXT(" (named)") : TEXT(""), resId, reason);
    MicpeSeedLog(msg);
    MicpeWriteDefaultIconValue(classesKey, valueName, exePath, resId);
}

// Smart seed for one Explorer\CLSID desktop-namespace icon: same
// probe discipline against the Explorer\CLSID registration (the
// key shell32 actually reads for desktop namespace icons), with
// the CLSID shell probe as the no-value fallback.
static void MicpeSeedExplorerClsidSmart(LPCTSTR clsid, LPCTSTR valueName,
                                        LPCTSTR exePath, int resId)
{
    TCHAR keyPath[MAX_PATH];
    StringCchPrintf(keyPath, MAX_PATH,
                    TEXT("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\CLSID\\%s\\DefaultIcon"),
                    clsid);
    // v0.7.10: This PC is identity-seeded, not usability-seeded.
    if (_tcsicmp(clsid, TEXT("{20D04FE0-3AEA-1069-A2D8-08002B30309D}")) == 0) {
        TCHAR label[MAX_PATH];
        StringCchPrintf(label, MAX_PATH, TEXT("ExplorerCLSID %s"), clsid);
        MicpeSeedThisPcIdentity(keyPath, valueName, exePath, TRUE, label);
        return;
    }
    HKEY roots[2] = { HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE };
    BOOL oursFound[2] = { FALSE, FALSE };
    BOOL systemUsable = FALSE;
    BOOL broken = FALSE;
    TCHAR reason[128] = TEXT("no-system-icon");
    for (int i = 0; i < 2 && !systemUsable; ++i) {
        TCHAR value[MAX_PATH + 64];
        if (!MicpeReadRegString(roots[i], keyPath, valueName, value, MAX_PATH + 64))
            continue;
        TCHAR probeReason[64];
        int r = MicpeProbeIconValue(value, exePath, probeReason, 64);
        if (r == 2 || r == -1) {
            if (oursFound[0])
                MicpeRemoveOurIconValue(HKEY_CURRENT_USER, keyPath, valueName, exePath);
            StringCchPrintf(reason, 128, TEXT("%s %s"),
                            i == 0 ? TEXT("HKCU") : TEXT("HKLM"), probeReason);
            systemUsable = TRUE;
        } else if (r == 1) {
            oursFound[i] = TRUE;
        } else {
            StringCchPrintf(reason, 128, TEXT("%s %s"),
                            i == 0 ? TEXT("HKCU") : TEXT("HKLM"), probeReason);
            broken = TRUE; // registered but broken: seed the built-in
            break;
        }
    }
    if (!systemUsable && !broken) {
        // No usable system value: remove any stale built-in override
        // of ours first, then let the shell probe judge the true
        // system default.
        if (oursFound[0])
            MicpeRemoveOurIconValue(HKEY_CURRENT_USER, keyPath, valueName, exePath);
        if (oursFound[1])
            MicpeRemoveOurIconValue(HKEY_LOCAL_MACHINE, keyPath, valueName, exePath);
        if (MicpeShellProbeClsid(clsid)) {
            StringCchCopy(reason, 128, TEXT("shell-default"));
            systemUsable = TRUE;
        }
    }
    TCHAR msg[512];
    if (systemUsable) {
        StringCchPrintf(msg, 512, TEXT("icon-seed ExplorerCLSID %s%s system-kept reason=%s"),
                        clsid, valueName ? TEXT(" (named)") : TEXT(""), reason);
        MicpeSeedLog(msg);
        return;
    }
    StringCchPrintf(msg, 512, TEXT("icon-seed ExplorerCLSID %s%s seeded-builtin res=-%d reason=%s"),
                    clsid, valueName ? TEXT(" (named)") : TEXT(""), resId, reason);
    MicpeSeedLog(msg);
    MicpeWriteExplorerClsidIcon(clsid, valueName, exePath, resId);
}

// v0.7.9: the icon seed table, shared by the fast stage (before
// the first frame) and the probe stage (worker thread, after
// it). key/valueName address Software\Classes\<key>\DefaultIcon;
// explorerClsid entries address the Explorer\CLSID route the
// desktop namespace icons resolve through (Recycle Bin
// empty/full, This PC). The Recycle Bin dual state rides the
// named "empty"/"full" values; the unnamed default stays 303.
struct MicpeIconSeedEntry { LPCTSTR key; LPCTSTR valueName; int resId; int probeKind; LPCTSTR probeArg; LPCTSTR explorerClsid; };
static const MicpeIconSeedEntry kMicpeIconSeeds[] = {
    { TEXT("Folder"), NULL, 300, MICPE_PROBE_DIR, NULL, NULL },
    { TEXT("Directory"), NULL, 300, MICPE_PROBE_DIR, NULL, NULL },
    { TEXT("Drive"), NULL, 301, MICPE_PROBE_DRIVE, NULL, NULL },
    { TEXT("CLSID\\{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), NULL, 302, MICPE_PROBE_CLSID, TEXT("{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), NULL }, // This PC
    { TEXT("CLSID\\{645FF040-5081-101B-9F08-00AA002F954E}"), NULL, 303, MICPE_PROBE_CLSID, TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"), NULL }, // Recycle Bin
    { TEXT("CLSID\\{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}"), NULL, 318, MICPE_PROBE_CLSID, TEXT("{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}"), NULL }, // Desktop (folder-desktop)
    { TEXT("CLSID\\{FDD39AD0-238F-46AF-9275-6C95439B08C1}"), NULL, 313, MICPE_PROBE_CLSID, TEXT("{FDD39AD0-238F-46AF-9275-6C95439B08C1}"), NULL }, // Documents (folder-documents)
    { TEXT("CLSID\\{374DE290-123F-4565-9164-39C4925E467B}"), NULL, 314, MICPE_PROBE_CLSID, TEXT("{374DE290-123F-4565-9164-39C4925E467B}"), NULL }, // Downloads (folder-downloads)
    { TEXT("CLSID\\{33E28130-4E1E-4676-835A-98395C3BC3BB}"), NULL, 315, MICPE_PROBE_CLSID, TEXT("{33E28130-4E1E-4676-835A-98395C3BC3BB}"), NULL }, // Pictures (folder-pictures)
    { TEXT("CLSID\\{4BD8D571-6D19-48D3-BE97-422220080E43}"), NULL, 316, MICPE_PROBE_CLSID, TEXT("{4BD8D571-6D19-48D3-BE97-422220080E43}"), NULL }, // Music (folder-music)
    { TEXT("CLSID\\{18989B1D-99B5-455B-841C-AB7C74E4DDFC}"), NULL, 317, MICPE_PROBE_CLSID, TEXT("{18989B1D-99B5-455B-841C-AB7C74E4DDFC}"), NULL }, // Videos (folder-videos)
    { TEXT("txtfile"), NULL, 304, MICPE_PROBE_EXT, TEXT(".txt"), NULL },
    { TEXT(".txt"), NULL, 304, MICPE_PROBE_EXT, TEXT(".txt"), NULL },
    { TEXT(".log"), NULL, 304, MICPE_PROBE_EXT, TEXT(".log"), NULL },
    { TEXT(".md"), NULL, 304, MICPE_PROBE_EXT, TEXT(".md"), NULL },
    { TEXT(".ini"), NULL, 304, MICPE_PROBE_EXT, TEXT(".ini"), NULL },
    { TEXT(".cfg"), NULL, 304, MICPE_PROBE_EXT, TEXT(".cfg"), NULL },
    { TEXT(".png"), NULL, 305, MICPE_PROBE_EXT, TEXT(".png"), NULL },
    { TEXT(".jpg"), NULL, 305, MICPE_PROBE_EXT, TEXT(".jpg"), NULL },
    { TEXT(".jpeg"), NULL, 305, MICPE_PROBE_EXT, TEXT(".jpeg"), NULL },
    { TEXT(".bmp"), NULL, 305, MICPE_PROBE_EXT, TEXT(".bmp"), NULL },
    { TEXT(".gif"), NULL, 305, MICPE_PROBE_EXT, TEXT(".gif"), NULL },
    { TEXT(".webp"), NULL, 305, MICPE_PROBE_EXT, TEXT(".webp"), NULL },
    { TEXT(".zip"), NULL, 306, MICPE_PROBE_EXT, TEXT(".zip"), NULL },
    { TEXT(".7z"), NULL, 306, MICPE_PROBE_EXT, TEXT(".7z"), NULL },
    { TEXT(".rar"), NULL, 306, MICPE_PROBE_EXT, TEXT(".rar"), NULL },
    { TEXT(".gz"), NULL, 306, MICPE_PROBE_EXT, TEXT(".gz"), NULL },
    { TEXT(".tar"), NULL, 306, MICPE_PROBE_EXT, TEXT(".tar"), NULL },
    { TEXT(".cab"), NULL, 306, MICPE_PROBE_EXT, TEXT(".cab"), NULL },
    { TEXT(".mp3"), NULL, 308, MICPE_PROBE_EXT, TEXT(".mp3"), NULL },
    { TEXT(".wav"), NULL, 308, MICPE_PROBE_EXT, TEXT(".wav"), NULL },
    { TEXT(".flac"), NULL, 308, MICPE_PROBE_EXT, TEXT(".flac"), NULL },
    { TEXT(".ogg"), NULL, 308, MICPE_PROBE_EXT, TEXT(".ogg"), NULL },
    { TEXT(".mp4"), NULL, 309, MICPE_PROBE_EXT, TEXT(".mp4"), NULL },
    { TEXT(".mkv"), NULL, 309, MICPE_PROBE_EXT, TEXT(".mkv"), NULL },
    { TEXT(".avi"), NULL, 309, MICPE_PROBE_EXT, TEXT(".avi"), NULL },
    { TEXT(".mov"), NULL, 309, MICPE_PROBE_EXT, TEXT(".mov"), NULL },
    { TEXT(".webm"), NULL, 309, MICPE_PROBE_EXT, TEXT(".webm"), NULL },
    { TEXT(".bat"), NULL, 311, MICPE_PROBE_EXT, TEXT(".bat"), NULL },
    { TEXT(".cmd"), NULL, 311, MICPE_PROBE_EXT, TEXT(".cmd"), NULL },
    { TEXT(".msi"), NULL, 311, MICPE_PROBE_EXT, TEXT(".msi"), NULL },
    { TEXT("lnkfile"), NULL, 310, MICPE_PROBE_EXT, TEXT(".lnk"), NULL },
    { TEXT("Unknown"), NULL, 307, MICPE_PROBE_NONE, NULL, NULL },
    { TEXT("CLSID\\{645FF040-5081-101B-9F08-00AA002F954E}"), TEXT("empty"), 303, MICPE_PROBE_CLSID, TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"), NULL },
    { TEXT("CLSID\\{645FF040-5081-101B-9F08-00AA002F954E}"), TEXT("full"), 312, MICPE_PROBE_CLSID, TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"), NULL },
    { NULL, NULL, 303, MICPE_PROBE_CLSID, NULL, TEXT("{645FF040-5081-101B-9F08-00AA002F954E}") },
    { NULL, TEXT("empty"), 303, MICPE_PROBE_CLSID, NULL, TEXT("{645FF040-5081-101B-9F08-00AA002F954E}") },
    { NULL, TEXT("full"), 312, MICPE_PROBE_CLSID, NULL, TEXT("{645FF040-5081-101B-9F08-00AA002F954E}") },
    { NULL, NULL, 302, MICPE_PROBE_CLSID, NULL, TEXT("{20D04FE0-3AEA-1069-A2D8-08002B30309D}") },
};

// TRUE when a DefaultIcon value is registered (non-empty) under
// either hive root. Pure registry read: no icon extraction, so
// the fast stage can use it before the first frame.
static BOOL MicpeDefaultIconRegistered(LPCTSTR keyPath, LPCTSTR valueName)
{
    TCHAR value[MAX_PATH + 64];
    return MicpeReadRegString(HKEY_CURRENT_USER, keyPath, valueName, value, MAX_PATH + 64) ||
           MicpeReadRegString(HKEY_LOCAL_MACHINE, keyPath, valueName, value, MAX_PATH + 64);
}

// v0.7.9 fast seed stage. Runs before the desktop view is
// created and must stay extraction-free: the probe stage's
// per-entry shell probes cost ~306 s under QEMU TCG (builder
// run 367/368: desktop-first-frame at 306375 ms), which is the
// whole boot delay this stage exists to remove. Entries with
// no registered DefaultIcon value at all get the built-in
// override immediately (first frame shows a real icon);
// entries with any registered value are left for the probe
// stage to judge (usable system icons stay untouched).
void MicpeSeedBuiltinIconsFast()
{
    TCHAR exePath[MAX_PATH];
    if (GetModuleFileName(NULL, exePath, MAX_PATH) == 0)
        return;
    // No-arrow overlay and the Recycle Bin desktop hiding go
    // first, before the view builds its image list (same reason
    // as the probe stage: SHGetFileInfo caches the overlay icon
    // named by Shell Icons 29 at first use).
    MicpeSeedNoShortcutArrow(exePath);
    MicpeSeedHideRecycleDesktop();
    // v0.7.10: This PC gap-fill writes the imageres -109 direct
    // position (file-existence check only, still extraction-free)
    // so the first frame already carries the right artwork; the
    // probe stage verifies identity and falls back to the
    // built-in 302 when the -109 direct read itself fails.
    TCHAR imageresPath[MAX_PATH];
    BOOL haveImageres = MicpeSystemToolPath(TEXT("System32\\imageres.dll"), imageresPath, MAX_PATH);
    for (size_t i = 0; i < sizeof(kMicpeIconSeeds) / sizeof(kMicpeIconSeeds[0]); ++i) {
        const MicpeIconSeedEntry &e = kMicpeIconSeeds[i];
        BOOL isThisPc = e.explorerClsid
            ? _tcsicmp(e.explorerClsid, TEXT("{20D04FE0-3AEA-1069-A2D8-08002B30309D}")) == 0
            : _tcsicmp(e.key, TEXT("CLSID\\{20D04FE0-3AEA-1069-A2D8-08002B30309D}")) == 0;
        TCHAR keyPath[MAX_PATH];
        if (e.explorerClsid) {
            StringCchPrintf(keyPath, MAX_PATH,
                            TEXT("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\CLSID\\%s\\DefaultIcon"),
                            e.explorerClsid);
            if (!MicpeDefaultIconRegistered(keyPath, e.valueName)) {
                TCHAR msg[384];
                if (isThisPc && haveImageres) {
                    MicpeWriteExplorerClsidRawValue(e.explorerClsid, e.valueName,
                                                    TEXT("%SystemRoot%\\System32\\imageres.dll,-109"));
                    StringCchPrintf(msg, 384, TEXT("icon-seed-fast ExplorerCLSID %s%s rewritten-direct identity=rewritten-direct (no registered value)"),
                                    e.explorerClsid, e.valueName ? TEXT(" (named)") : TEXT(""));
                } else {
                    MicpeWriteExplorerClsidIcon(e.explorerClsid, e.valueName, exePath, e.resId);
                    StringCchPrintf(msg, 384, TEXT("icon-seed-fast ExplorerCLSID %s%s seeded-builtin res=-%d (no registered value)"),
                                    e.explorerClsid, e.valueName ? TEXT(" (named)") : TEXT(""), e.resId);
                }
                MicpeSeedLog(msg);
            }
        } else {
            StringCchPrintf(keyPath, MAX_PATH, TEXT("Software\\Classes\\%s\\DefaultIcon"), e.key);
            if (!MicpeDefaultIconRegistered(keyPath, e.valueName)) {
                TCHAR msg[384];
                if (isThisPc && haveImageres) {
                    MicpeWriteDefaultIconRawValue(e.key, e.valueName,
                                                  TEXT("%SystemRoot%\\System32\\imageres.dll,-109"));
                    StringCchPrintf(msg, 384, TEXT("icon-seed-fast %s%s rewritten-direct identity=rewritten-direct (no registered value)"),
                                    e.key, e.valueName ? TEXT(" (named)") : TEXT(""));
                } else {
                    MicpeWriteDefaultIconValue(e.key, e.valueName, exePath, e.resId);
                    StringCchPrintf(msg, 384, TEXT("icon-seed-fast %s%s seeded-builtin res=-%d (no registered value)"),
                                    e.key, e.valueName ? TEXT(" (named)") : TEXT(""), e.resId);
                }
                MicpeSeedLog(msg);
            }
        }
    }
    MicpeLog(TEXT("icon seeds fast stage done (registry-only gap-fill)"));
}

// v0.7.9 probe seed stage: the full probe-driven logic that
// used to run (twice) before the first frame. Now runs on a
// worker thread after the first frame; every verdict is logged
// (system-kept / seeded-builtin + reason) exactly as before.
// The caller posts the completion back to the desktop window,
// which broadcasts the association change, refreshes the view
// and marks seed-done.
void MicpeSeedBuiltinIconsProbe()
{
    TCHAR exePath[MAX_PATH];
    if (GetModuleFileName(NULL, exePath, MAX_PATH) == 0)
        return;
    // No shortcut arrow overlay FIRST: the probes below call
    // SHGetFileInfo, which initialises the shell image list and
    // caches the overlay icon named by Shell Icons 29 at that
    // moment. (The fast stage already seeded it before the view
    // was created; re-seeding here is idempotent and keeps this
    // stage correct if it ever runs standalone.)
    MicpeSeedNoShortcutArrow(exePath);
    MicpeSeedHideRecycleDesktop();
    for (size_t i = 0; i < sizeof(kMicpeIconSeeds) / sizeof(kMicpeIconSeeds[0]); ++i) {
        const MicpeIconSeedEntry &e = kMicpeIconSeeds[i];
        if (e.explorerClsid)
            MicpeSeedExplorerClsidSmart(e.explorerClsid, e.valueName, exePath, e.resId);
        else
            MicpeSeedDefaultIconSmart(e.key, e.valueName, exePath, e.resId,
                                      e.probeKind, e.probeArg);
    }
    MicpeLog(TEXT("icon seeds done (system-first, built-in gap-fill)"));
}

void MicpeSeedFirstRun()
{
    // Each step is independent and best-effort; a failure anywhere must
    // not block shell startup.
    // v0.7.8: the shell no longer seeds shortcuts. PECMD (builder
    // side) owns start-menu and desktop shortcut creation and
    // rebuilds them at boot, so MicpeSeedStartMenuShortcuts /
    // MicpeSeedDesktopFallback are retired; the start menu simply
    // enumerates whatever PECMD created. Only the non-shortcut
    // registry seeds remain here: archive/ISO verbs and the
    // probe-driven icon seeds (target existence checks live on in
    // those probes).
    MicpeSeedLog(TEXT("seed shortcuts skipped: PECMD owns start-menu/desktop shortcuts"));
    MicpeSeedArchiveVerbs();
    // v0.7.9: the icon seeds are NOT run here any more. This
    // function used to call the full probe stage a second time
    // (the desktop init had already run it before the view), so
    // every shell probe ran twice before the first frame. The
    // fast stage ran before the view; the probe stage runs on
    // the seed worker thread the desktop starts after the
    // taskbar exists.
}

// ---------------------------------------------------------------------------
// Best-effort Ctrl+Alt+Del capture (not a real SAS; see header note)
// ---------------------------------------------------------------------------

static HHOOK g_sasHook = NULL;

static LRESULT CALLBACK MicpeSasHookProc(int code, WPARAM wparam, LPARAM lparam)
{
    if (code == HC_ACTION &&
        (wparam == WM_KEYDOWN || wparam == WM_SYSKEYDOWN)) {
        const KBDLLHOOKSTRUCT *kb = (const KBDLLHOOKSTRUCT *)lparam;
        if (kb && kb->vkCode == VK_DELETE &&
            (GetAsyncKeyState(VK_CONTROL) & 0x8000) &&
            (GetAsyncKeyState(VK_MENU) & 0x8000)) {
            MicpeLaunchTaskMgr(NULL);
            return 1; // swallow the combination we handled
        }
    }
    return CallNextHookEx(g_sasHook, code, wparam, lparam);
}

void MicpeInstallSasHook()
{
    if (g_sasHook)
        return;
    g_sasHook = SetWindowsHookEx(WH_KEYBOARD_LL, MicpeSasHookProc,
                                 GetModuleHandle(NULL), 0);
    if (!g_sasHook)
        MicpeLog(TEXT("WH_KEYBOARD_LL install failed; Ctrl+Alt+Del capture off"));
}

void MicpeRemoveSasHook()
{
    if (g_sasHook) {
        UnhookWindowsHookEx(g_sasHook);
        g_sasHook = NULL;
    }
}
