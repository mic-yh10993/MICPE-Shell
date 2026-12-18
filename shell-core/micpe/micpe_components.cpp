// SPDX-License-Identifier: GPL-3.0-or-later
// MICPE-Shell core component wiring. See micpe_components.h and
// shell-core/README.md ("组件接线约定") for the shared conventions.
//
// This file intentionally does not use the precompiled header: it only
// needs the Windows SDK surface listed below, which keeps it independent
// of the core precomp.h include graph.

#include "micpe_components.h"

#include <shlobj.h>
#include <shobjidl.h>
#include <shlguid.h>
#include <shellapi.h>
#include <tchar.h>
#include <strsafe.h>

static void MicpeLog(LPCTSTR text)
{
    OutputDebugString(TEXT("MICPE-Shell: "));
    OutputDebugString(text);
    OutputDebugString(TEXT("\n"));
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

// Create a .lnk file if it does not exist yet. Exactly one of targetPath /
// targetPidl describes the target. workDir and iconPath may be NULL;
// iconIndex is the icon resource index in iconPath (negative = resource
// id, e.g. -311 for a built-in ICO in the core exe). A NULL iconPath
// leaves the icon to the shell, which resolves it from the target.
static void MicpeCreateShortcut(LPCTSTR linkPath, LPCTSTR targetPath,
                                LPCITEMIDLIST targetPidl, LPCTSTR workDir,
                                LPCTSTR iconPath, int iconIndex)
{
    if (GetFileAttributes(linkPath) != INVALID_FILE_ATTRIBUTES)
        return; // already seeded; never overwrite the user's shortcut

    IShellLink *link = NULL;
    HRESULT hr = CoCreateInstance(CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER,
                                  IID_IShellLink, (void **)&link);
    if (FAILED(hr) || !link)
        return;

    if (targetPidl)
        link->SetIDList(targetPidl);
    else if (targetPath)
        link->SetPath(targetPath);
    if (workDir)
        link->SetWorkingDirectory(workDir);
    if (iconPath)
        link->SetIconLocation(iconPath, iconIndex);

    IPersistFile *persist = NULL;
    hr = link->QueryInterface(IID_IPersistFile, (void **)&persist);
    if (SUCCEEDED(hr) && persist) {
        persist->Save(linkPath, TRUE);
        persist->Release();
    }
    link->Release();
}

// TRUE when path names an existing file (not a directory).
static BOOL MicpeFileExists(LPCTSTR path)
{
    DWORD attrs = GetFileAttributes(path);
    return attrs != INVALID_FILE_ATTRIBUTES &&
           !(attrs & FILE_ATTRIBUTE_DIRECTORY);
}

// MICPE-Shell v0.5.1: prune a seeded shortcut whose filesystem target no
// longer exists in this image. MicpeCreateShortcut never overwrites an
// existing .lnk, so a stale dead link (left by an older image or a
// pre-seeded profile, e.g. a 注册表编辑器 link in an image without
// regedit.exe) would otherwise stay dead forever. PIDL targets (此电脑)
// carry no filesystem path and are kept.
static void MicpePruneDeadShortcut(LPCTSTR linkPath)
{
    if (GetFileAttributes(linkPath) == INVALID_FILE_ATTRIBUTES)
        return;
    IShellLink *link = NULL;
    HRESULT hr = CoCreateInstance(CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER,
                                  IID_IShellLink, (void **)&link);
    if (FAILED(hr) || !link)
        return;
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
                BOOL fsPath = (check[1] == TEXT(':')) ||
                              (check[0] == TEXT('\\') && check[1] == TEXT('\\'));
                if (fsPath && !MicpeFileExists(check)) {
                    MicpeLog(TEXT("pruning dead seeded shortcut"));
                    DeleteFile(linkPath);
                }
            }
        }
        persist->Release();
    }
    link->Release();
}

static void MicpePruneSeededShortcuts(LPCTSTR dir)
{
    static const LPCTSTR names[] = {
        TEXT("设置"), TEXT("任务管理器"), TEXT("此电脑"),
        TEXT("文件资源管理器"), TEXT("记事本"), TEXT("命令提示符"),
        TEXT("注册表编辑器"), TEXT("画图"), TEXT("Windows PowerShell"),
    };
    if (!dir || !*dir)
        return;
    for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); ++i) {
        TCHAR linkPath[MAX_PATH];
        if (SUCCEEDED(StringCchPrintf(linkPath, MAX_PATH, TEXT("%s\\%s.lnk"), dir, names[i])))
            MicpePruneDeadShortcut(linkPath);
    }
}

// Expand a %SystemRoot%-relative tool path and verify the tool exists.
// Returns FALSE when the tool is absent from this PE image, so the start
// menu never gains dead shortcuts.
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
    if (!GetIconInfo(icon, &ii))
        return FALSE;
    BOOL dimsOk = FALSE;
    HBITMAP bmps[2] = { ii.hbmColor, ii.hbmMask };
    for (int i = 0; i < 2; ++i) {
        if (bmps[i]) {
            BITMAP bm;
            if (GetObject(bmps[i], sizeof(bm), &bm) && bm.bmWidth > 0 && bm.bmHeight > 0)
                dimsOk = TRUE;
        }
    }
    if (ii.hbmMask)
        DeleteObject(ii.hbmMask);
    if (ii.hbmColor)
        DeleteObject(ii.hbmColor);
    if (!dimsOk)
        return FALSE;
    if (px < 8)
        px = 8;
    if (px > 64)
        px = 64;
    HDC dc = CreateCompatibleDC(NULL);
    if (!dc)
        return TRUE; // cannot test: keep the icon rather than rejecting all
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
        return TRUE;
    }
    HGDIOBJ old = SelectObject(dc, bmp);
    DWORD *pixels = (DWORD *)bits;
    for (int i = 0; i < px * px; ++i)
        pixels[i] = 0xFFFF00FF;
    DrawIconEx(dc, 0, 0, icon, px, px, 0, NULL, DI_NORMAL);
    int changed = 0;
    int ink = 0;
    for (int i = 0; i < px * px; ++i) {
        if (pixels[i] != 0xFFFF00FF) {
            ++changed;
            // v0.7.6: a near-white glyph on the light start-menu
            // surface is invisible even though it differs from
            // magenta; require some non-white ink as well.
            BYTE r = (BYTE)(pixels[i] >> 16), g = (BYTE)(pixels[i] >> 8), b = (BYTE)pixels[i];
            if (r < 242 || g < 242 || b < 242)
                ++ink;
        }
    }
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    int need = px * px / 200;
    if (need < 3)
        need = 3;
    return changed >= need && ink >= 3;
}

static void MicpeToWide(LPCTSTR s, LPWSTR out, int outChars)
{
#ifdef UNICODE
    lstrcpynW(out, s, outChars);
#else
    MultiByteToWideChar(CP_ACP, 0, s, -1, out, outChars);
#endif
}

// TRUE when the icon resource (path, index) extracts at 32px and
// draws real pixels. A negative index names a resource id
// (imageres.dll,-109); PrivateExtractIconsW handles both, and .ico
// files as well.
static BOOL MicpeProbeIconResource(LPCTSTR path, int index)
{
    if (!path || !*path || !MicpeFileExists(path))
        return FALSE;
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

// System image-list indexes of the generic document / generic app
// icons (same probes as the Rust side): an SHGetFileInfo result
// landing on one of these is a placeholder, not a system icon.
static void MicpeGenericIconIndexes(int *docIdx, int *appIdx)
{
    static int cachedDoc = -2, cachedApp = -2;
    if (cachedDoc == -2) {
        cachedDoc = -1;
        cachedApp = -1;
        static const LPCTSTR names[2] = { TEXT("micpe-probe.zzz9"), TEXT("micpe-probe.exe") };
        int *outs[2] = { &cachedDoc, &cachedApp };
        for (int i = 0; i < 2; ++i) {
            SHFILEINFO fi;
            ZeroMemory(&fi, sizeof(fi));
            DWORD_PTR rc = SHGetFileInfo(names[i], FILE_ATTRIBUTE_NORMAL, &fi, sizeof(fi),
                                         SHGFI_SYSICONINDEX | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES);
            if (rc != 0)
                *outs[i] = fi.iIcon;
        }
    }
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
    SHFILEINFO fi;
    ZeroMemory(&fi, sizeof(fi));
    if (SHGetFileInfo(name, 0, &fi, sizeof(fi), SHGFI_ICON | SHGFI_LARGEICON) == 0 || !fi.hIcon)
        return FALSE;
    BOOL ok = MicpeIconUsable(fi.hIcon, 32);
    DestroyIcon(fi.hIcon);
    return ok;
}

// Shell probe by file attributes (folder / drive / extension):
// TRUE when SHGetFileInfo returns a usable, non-generic icon.
static BOOL MicpeShellProbeAttrs(LPCTSTR name, DWORD attrs, BOOL checkGeneric)
{
    SHFILEINFO fi;
    ZeroMemory(&fi, sizeof(fi));
    if (SHGetFileInfo(name, attrs, &fi, sizeof(fi),
                      SHGFI_ICON | SHGFI_LARGEICON | SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES) == 0 || !fi.hIcon)
        return FALSE;
    BOOL ok = MicpeIconUsable(fi.hIcon, 32);
    DestroyIcon(fi.hIcon);
    if (!ok)
        return FALSE;
    if (checkGeneric) {
        int docIdx, appIdx;
        MicpeGenericIconIndexes(&docIdx, &appIdx);
        if ((docIdx >= 0 && fi.iIcon == docIdx) || (appIdx >= 0 && fi.iIcon == appIdx))
            return FALSE;
    }
    return TRUE;
}

// ---------------------------------------------------------------------------
// v0.7.4 system-known icons (explorer / settings), v0.7.5 corrected
// to the app icons: File Explorer takes the genuine explorer.exe
// app icon (not the plain Folder icon) and Settings takes the
// Settings app icon (immersive control panel CLSID /
// SystemSettings.exe / stock gear, not the classic Control Panel
// icon). The File Explorer seed target is the core exe itself and
// the Settings component exe carries only a generic app icon, so
// their surfaces must not show the target's own icon: the system
// app icon is resolved explicitly here and shared by the start
// menu, the taskbar pinned icons and the seeded shortcuts.
// ---------------------------------------------------------------------------

// Extract one icon resource at exactly `size` px and keep it only
// when it draws real pixels at that size.
static HICON MicpeExtractIconAtSize(LPCTSTR path, int index, int size)
{
    if (!path || !*path || !MicpeFileExists(path))
        return NULL;
    if (size < 8)
        size = 8;
    if (size > 256)
        size = 256;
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

// Registry DefaultIcon routes for one known name, in priority
// order. Each route is tried under HKCU then HKLM (the merged HKCR
// view); a value pointing at our own core exe is a seeded built-in
// override, never a system icon, and is skipped so the system
// registration underneath still gets its chance.
struct MicpeKnownRoute {
    LPCTSTR keyPath;    // ...\DefaultIcon key, default value
    LPCTSTR detailBase; // log detail without the root prefix
};

static int MicpeKnownRoutes(LPCTSTR name, const MicpeKnownRoute **routesOut)
{
    if (!name) {
        *routesOut = NULL;
        return 0;
    }
    // v0.7.5: explorer has no registry route (the Folder/Directory
    // DefaultIcon chain yields the plain folder icon, not the File
    // Explorer app icon); it resolves through the genuine
    // explorer.exe app file below. Settings resolves through the
    // immersive Settings CLSID, not the classic Control Panel CLSID.
    static const MicpeKnownRoute settingsRoutes[] = {
        { TEXT("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\CLSID\\{60632754-C523-4B62-B45C-4172DA012619}\\DefaultIcon"),
          TEXT("Explorer/CLSID/{60632754-C523-4B62-B45C-4172DA012619}/DefaultIcon") },
        { TEXT("Software\\Classes\\CLSID\\{60632754-C523-4B62-B45C-4172DA012619}\\DefaultIcon"),
          TEXT("Classes/CLSID/{60632754-C523-4B62-B45C-4172DA012619}/DefaultIcon") },
    };
    if (_tcsicmp(name, TEXT("settings")) == 0) {
        *routesOut = settingsRoutes;
        return (int)(sizeof(settingsRoutes) / sizeof(settingsRoutes[0]));
    }
    *routesOut = NULL;
    return 0;
}

// Walk the registry routes for `name`. With wantIcon set, the first
// route whose value extracts usable at `size` wins and its HICON is
// returned; otherwise the first route probing usable at 32px wins
// and its (path, index) location is returned for shortcut seeding.
// detailOut names the winning route (root + key) for the log.
static BOOL MicpeKnownFromRegistry(LPCTSTR name, LPCTSTR exePath, int size,
                                   BOOL wantIcon, HICON *iconOut,
                                   LPTSTR pathOut, DWORD pathChars, int *indexOut,
                                   LPTSTR detailOut, DWORD detailChars)
{
    const MicpeKnownRoute *routes = NULL;
    int routeCount = MicpeKnownRoutes(name, &routes);
    HKEY roots[2] = { HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE };
    for (int r = 0; r < routeCount; ++r) {
        for (int i = 0; i < 2; ++i) {
            TCHAR value[MAX_PATH + 64];
            if (!MicpeReadRegString(roots[i], routes[r].keyPath, NULL,
                                    value, MAX_PATH + 64))
                continue;
            TCHAR path[MAX_PATH];
            int index = 0;
            if (MicpeParseDefaultIconValue(value, path, MAX_PATH, &index) != 1)
                continue;
            if (MicpeIsOurIconPath(path, exePath))
                continue; // our seeded built-in, not a system icon
            if (!MicpeFileExists(path))
                continue;
            if (wantIcon) {
                HICON icon = MicpeExtractIconAtSize(path, index, size);
                if (!icon)
                    continue;
                *iconOut = icon;
            } else {
                if (!MicpeProbeIconResource(path, index))
                    continue;
                if (FAILED(StringCchCopy(pathOut, pathChars, path)))
                    continue;
                *indexOut = index;
            }
            StringCchPrintf(detailOut, detailChars, TEXT("%s:%s"),
                            i == 0 ? TEXT("HKCU") : TEXT("HKLM"),
                            routes[r].detailBase);
            return TRUE;
        }
    }
    return FALSE;
}

// Shell route: SHGetFileInfo on the namespace CLSID, rejected when
// blank or when the system image-list index is one of the generic
// placeholders. The icon is resized to `size` when the shell
// handed back a different size.
static HICON MicpeKnownFromShell(LPCTSTR clsid, int size,
                                 LPTSTR detailOut, DWORD detailChars)
{
    TCHAR name[MAX_PATH];
    StringCchPrintf(name, MAX_PATH, TEXT("::%s"), clsid);
    SHFILEINFO fi;
    ZeroMemory(&fi, sizeof(fi));
    UINT flags = SHGFI_ICON | SHGFI_SYSICONINDEX |
                 (size > 16 ? SHGFI_LARGEICON : SHGFI_SMALLICON);
    if (SHGetFileInfo(name, 0, &fi, sizeof(fi), flags) == 0 || !fi.hIcon)
        return NULL;
    int docIdx, appIdx;
    MicpeGenericIconIndexes(&docIdx, &appIdx);
    BOOL generic = (docIdx >= 0 && fi.iIcon == docIdx) ||
                   (appIdx >= 0 && fi.iIcon == appIdx);
    if (generic || !MicpeIconUsable(fi.hIcon, size)) {
        DestroyIcon(fi.hIcon);
        return NULL;
    }
    StringCchPrintf(detailOut, detailChars, TEXT("shell::%s"), clsid);
    ICONINFO ii;
    ZeroMemory(&ii, sizeof(ii));
    if (GetIconInfo(fi.hIcon, &ii)) {
        BITMAP bm;
        BOOL dimsKnown = ii.hbmColor &&
                         GetObject(ii.hbmColor, sizeof(bm), &bm) &&
                         bm.bmWidth > 0 && bm.bmHeight > 0;
        int w = dimsKnown ? (int)bm.bmWidth : size;
        int h = dimsKnown ? (int)bm.bmHeight : size;
        if (ii.hbmMask)
            DeleteObject(ii.hbmMask);
        if (ii.hbmColor)
            DeleteObject(ii.hbmColor);
        if (w != size || h != size) {
            HICON copy = (HICON)CopyImage(fi.hIcon, IMAGE_ICON, size, size, 0);
            if (copy) {
                DestroyIcon(fi.hIcon);
                return copy;
            }
        }
    }
    return fi.hIcon;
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
static HICON MicpeKnownFromStock(LPCTSTR name, int size,
                                 LPTSTR detailOut, DWORD detailChars)
{
    if (!name || _tcsicmp(name, TEXT("settings")) != 0)
        return NULL;
    SHSTOCKICONINFO sii;
    ZeroMemory(&sii, sizeof(sii));
    sii.cbSize = sizeof(sii);
    UINT flags = SHGSI_ICON | (size > 16 ? SHGSI_LARGEICON : SHGSI_SMALLICON);
    if (FAILED(SHGetStockIconInfo(SIID_SETTINGS, flags, &sii)) || !sii.hIcon)
        return NULL;
    if (!MicpeIconUsable(sii.hIcon, size)) {
        DestroyIcon(sii.hIcon);
        return NULL;
    }
    StringCchPrintf(detailOut, detailChars, TEXT("stock:SIID_SETTINGS"));
    return sii.hIcon;
}

HICON MicpeSystemKnownIcon(LPCTSTR name, int size)
{
    if (size < 8)
        size = 8;
    if (size > 256)
        size = 256;
    TCHAR exePath[MAX_PATH] = TEXT("");
    GetModuleFileName(NULL, exePath, MAX_PATH);
    HICON icon = NULL;
    LPCTSTR source = TEXT("none");
    TCHAR detail[256] = TEXT("no-usable-system-icon");
    if (name && (_tcsicmp(name, TEXT("explorer")) == 0 ||
                 _tcsicmp(name, TEXT("settings")) == 0)) {
        // v0.7.5 route order: explorer takes the genuine
        // explorer.exe app icon only (no Folder registry/shell
        // route); settings takes the Settings CLSID registry
        // route, then the shell namespace icon, then the genuine
        // SystemSettings.exe app icon, then the stock gear.
        if (_tcsicmp(name, TEXT("explorer")) == 0) {
            if (MicpeKnownFromSystemFile(name, size, TRUE, &icon,
                                         NULL, 0, NULL, detail, 256))
                source = TEXT("system");
        } else if (MicpeKnownFromRegistry(name, exePath, size, TRUE, &icon,
                                          NULL, 0, NULL, detail, 256)) {
            source = TEXT("registry");
        } else {
            icon = MicpeKnownFromShell(
                TEXT("{60632754-C523-4B62-B45C-4172DA012619}"),
                size, detail, 256);
            if (icon) {
                source = TEXT("system");
            } else if (MicpeKnownFromSystemFile(name, size, TRUE, &icon,
                                                NULL, 0, NULL, detail, 256)) {
                source = TEXT("system");
            } else {
                icon = MicpeKnownFromStock(name, size, detail, 256);
                if (icon)
                    source = TEXT("system");
            }
        }
    } else {
        StringCchCopy(detail, 256, TEXT("unknown-name"));
    }
    TCHAR msg[512];
    StringCchPrintf(msg, 512, TEXT("icon known:%s:%d source=%s detail=%s"),
                    name ? name : TEXT(""), size, source, detail);
    MicpeSeedLog(msg);
    return icon;
}

// File+index form of the same routes (settings: registry, then
// the app exe; explorer: the app exe; the shell and stock routes
// have no file location) for seeded shortcut icon locations. TRUE
// only when the location probes usable, so a shortcut never
// points at a blank icon.
static BOOL MicpeSystemKnownIconLocation(LPCTSTR name,
                                         LPTSTR pathOut, DWORD pathChars,
                                         int *indexOut,
                                         LPTSTR detailOut, DWORD detailChars)
{
    TCHAR exePath[MAX_PATH] = TEXT("");
    GetModuleFileName(NULL, exePath, MAX_PATH);
    if (MicpeKnownFromRegistry(name, exePath, 32, FALSE, NULL,
                               pathOut, pathChars, indexOut,
                               detailOut, detailChars))
        return TRUE;
    return MicpeKnownFromSystemFile(name, 32, FALSE, NULL,
                                    pathOut, pathChars, indexOut,
                                    detailOut, detailChars);
}

// Seed one "<linkName>.lnk" into one directory. v0.7.3: the icon
// location is system-first — the target's own icon when it probes
// usable (or no icon location at all for PIDL targets, letting the
// shell resolve the namespace icon), the built-in ICO `builtinResId`
// in the core exe only when the target probe fails. v0.7.4:
// Settings / File Explorer targets take the system-known location
// (MicpeSystemKnownIconLocation, verdict "system-known") ahead of
// the target's own icon. An existing
// seeded shortcut keeps its target; only a stale icon location
// (empty, the target itself, or our core exe) is refreshed, never
// a location the user set.
static void MicpeSeedShortcut(LPCTSTR dir, LPCTSTR linkName, LPCTSTR targetPath,
                              LPCITEMIDLIST targetPidl, LPCTSTR workDir,
                              int builtinResId)
{
    TCHAR linkPath[MAX_PATH];
    if (FAILED(StringCchPrintf(linkPath, MAX_PATH, TEXT("%s\\%s.lnk"), dir, linkName)))
        return;

    TCHAR corePath[MAX_PATH] = TEXT("");
    GetModuleFileName(NULL, corePath, MAX_PATH);
    LPCTSTR iconPath = NULL;
    int iconIndex = 0;
    LPCTSTR iconVerdict = TEXT("none(system-resolves)");
    // v0.7.4: the Settings component and the File Explorer seed
    // (target = the core exe itself) take the system-known icon
    // location first; their own exe icons are generic. The stale
    // refresh below already treats an icon location of the target
    // itself or of the core exe as stale, so shortcuts seeded by
    // older versions move onto the system-known location here.
    TCHAR knownPath[MAX_PATH] = TEXT("");
    int knownIndex = 0;
    TCHAR knownDetail[192] = TEXT("");
    LPCTSTR knownName = NULL;
    if (targetPath) {
        LPCTSTR targetName = _tcsrchr(targetPath, TEXT('\\'));
        targetName = targetName ? targetName + 1 : targetPath;
        LPCTSTR coreName = _tcsrchr(corePath, TEXT('\\'));
        coreName = coreName ? coreName + 1 : corePath;
        if (_tcsicmp(targetName, MICPE_EXE_SETTINGS) == 0)
            knownName = TEXT("settings");
        else if (_tcsicmp(targetName, TEXT("MICPE-Explorer.exe")) == 0 ||
                 (coreName[0] && _tcsicmp(targetName, coreName) == 0) ||
                 (corePath[0] && _tcsicmp(targetPath, corePath) == 0))
            knownName = TEXT("explorer");
    }
    if (knownName &&
        MicpeSystemKnownIconLocation(knownName, knownPath, MAX_PATH,
                                     &knownIndex, knownDetail, 192)) {
        iconPath = knownPath;
        iconIndex = knownIndex;
        iconVerdict = TEXT("system-known");
    } else if (targetPath) {
        if (MicpeProbeIconResource(targetPath, 0)) {
            iconPath = targetPath;
            iconIndex = 0;
            iconVerdict = TEXT("system-target");
        } else if (builtinResId > 0 && corePath[0]) {
            iconPath = corePath;
            iconIndex = -builtinResId;
            iconVerdict = TEXT("builtin");
        }
    }

    TCHAR msg[MAX_PATH + 128];
    StringCchPrintf(msg, MAX_PATH + 128, TEXT("seed-shortcut %s icon=%s"), linkPath, iconVerdict);
    MicpeSeedLog(msg);

    if (GetFileAttributes(linkPath) == INVALID_FILE_ATTRIBUTES) {
        MicpeCreateShortcut(linkPath, targetPath, targetPidl, workDir, iconPath, iconIndex);
        return;
    }
    // Refresh a stale icon location on the already-seeded shortcut.
    IShellLink *link = NULL;
    HRESULT hr = CoCreateInstance(CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER,
                                  IID_IShellLink, (void **)&link);
    if (FAILED(hr) || !link)
        return;
    IPersistFile *persist = NULL;
    hr = link->QueryInterface(IID_IPersistFile, (void **)&persist);
    if (SUCCEEDED(hr) && persist) {
        if (SUCCEEDED(persist->Load(linkPath, STGM_READWRITE))) {
            TCHAR curPath[MAX_PATH] = TEXT("");
            int curIndex = 0;
            link->GetIconLocation(curPath, MAX_PATH, &curIndex);
            BOOL stale = curPath[0] == TEXT('\0') ||
                         (targetPath && _tcsicmp(curPath, targetPath) == 0) ||
                         (corePath[0] && _tcsicmp(curPath, corePath) == 0);
            // v0.7.5: system-known seeds (Settings / File Explorer)
            // are ours to keep current: when the known route
            // resolves, refresh the icon location to it so shortcuts
            // seeded by older versions move off the Folder / Control
            // Panel locations onto the app icons.
            if (knownName && iconPath == knownPath)
                stale = TRUE;
            if (stale) {
                LPCTSTR wantPath = iconPath ? iconPath : TEXT("");
                if (_tcsicmp(curPath, wantPath) != 0 || curIndex != iconIndex) {
                    link->SetIconLocation(wantPath, iconIndex);
                    persist->Save(linkPath, TRUE);
                }
            }
        }
        persist->Release();
    }
    link->Release();
}

// Seed one shortcut into both start-menu layers. Either directory may be
// empty when its special folder could not be resolved; the other layer is
// still seeded.
static void MicpeSeedShortcutBoth(LPCTSTR startMenuDir, LPCTSTR programsDir,
                                  LPCTSTR linkName, LPCTSTR targetPath,
                                  LPCITEMIDLIST targetPidl, LPCTSTR workDir,
                                  int builtinResId)
{
    if (startMenuDir && *startMenuDir)
        MicpeSeedShortcut(startMenuDir, linkName, targetPath, targetPidl, workDir, builtinResId);
    if (programsDir && *programsDir)
        MicpeSeedShortcut(programsDir, linkName, targetPath, targetPidl, workDir, builtinResId);
}

static void MicpeSeedStartMenuShortcuts()
{
    // Which layer shows where (taskbar/startmenu.cpp, StartMenuRoot):
    // the root menu enumerates CSIDL_STARTMENU and shows its entries at
    // the top level (only the "Programs" folder entry itself is hidden
    // there), while CSIDL_PROGRAMS entries appear solely inside the
    // 程序 submenu. Seed both layers: the CSIDL_STARTMENU copies are
    // what the user sees on first open, the CSIDL_PROGRAMS copies keep
    // the canonical location populated. Seeding only Programs left the
    // entries one submenu deep, which read as "not in the start menu".
    TCHAR startMenuDir[MAX_PATH] = TEXT("");
    if (SHGetSpecialFolderPath(NULL, startMenuDir, CSIDL_STARTMENU, TRUE))
        SHCreateDirectoryEx(NULL, startMenuDir, NULL);
    else
        startMenuDir[0] = TEXT('\0');

    TCHAR programsDir[MAX_PATH] = TEXT("");
    if (SHGetSpecialFolderPath(NULL, programsDir, CSIDL_PROGRAMS, TRUE))
        SHCreateDirectoryEx(NULL, programsDir, NULL);
    else
        programsDir[0] = TEXT('\0');

    if (!*startMenuDir && !*programsDir)
        return;

    // MICPE-Shell v0.5.1: drop stale seeded links whose targets are not
    // in this image before re-seeding by existence.
    MicpePruneSeededShortcuts(startMenuDir);
    MicpePruneSeededShortcuts(programsDir);

    TCHAR moduleDir[MAX_PATH] = TEXT("");
    MicpeModuleDirPath(moduleDir, MAX_PATH);

    TCHAR targetPath[MAX_PATH];

    // 设置 / 任务管理器: sibling component exes, seeded only when the
    // component is actually present next to the core. The last
    // argument is the built-in ICO used only when the target's own
    // icon probes unusable (v0.7.3 system-first seeding).
    if (MicpeSiblingPath(MICPE_EXE_SETTINGS, targetPath, MAX_PATH) &&
        MicpeFileExists(targetPath))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("设置"),
                              targetPath, NULL, moduleDir, 311);
    if (MicpeSiblingPath(MICPE_EXE_TASKMGR, targetPath, MAX_PATH) &&
        MicpeFileExists(targetPath))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("任务管理器"),
                              targetPath, NULL, moduleDir, 311);

    // 此电脑: shell namespace item, linked by PIDL so it opens the
    // namespace folder rather than a file path. No icon location:
    // the shell resolves the namespace icon (system-first, with the
    // smart DefaultIcon seed as the built-in gap-filler).
    PIDLIST_ABSOLUTE pidl = NULL;
    if (SUCCEEDED(SHParseDisplayName(L"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
                                     NULL, &pidl, 0, NULL)) && pidl) {
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("此电脑"),
                              NULL, pidl, NULL, 0);
        CoTaskMemFree(pidl);
    }

    // 文件资源管理器: the core itself (a second instance opens a file
    // window through explorer_main when the desktop is already running).
    TCHAR selfPath[MAX_PATH];
    if (GetModuleFileName(NULL, selfPath, MAX_PATH) > 0)
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("文件资源管理器"),
                              selfPath, NULL, moduleDir, 300);

    // PE standard system tools. Each target is existence-checked first;
    // a tool missing from this PE image is skipped, never seeded as a
    // dead shortcut. notepad/regedit also exist directly under
    // %SystemRoot% on some images, so fall back to that location.
    if (MicpeSystemToolPath(TEXT("System32\\notepad.exe"), targetPath, MAX_PATH) ||
        MicpeSystemToolPath(TEXT("notepad.exe"), targetPath, MAX_PATH))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("记事本"),
                              targetPath, NULL, NULL, 304);

    TCHAR system32Dir[MAX_PATH] = TEXT("");
    ExpandEnvironmentStrings(TEXT("%SystemRoot%\\System32"), system32Dir, MAX_PATH);
    if (MicpeSystemToolPath(TEXT("System32\\cmd.exe"), targetPath, MAX_PATH))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("命令提示符"),
                              targetPath, NULL,
                              *system32Dir ? system32Dir : NULL, 311);

    if (MicpeSystemToolPath(TEXT("System32\\regedit.exe"), targetPath, MAX_PATH) ||
        MicpeSystemToolPath(TEXT("regedit.exe"), targetPath, MAX_PATH))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("注册表编辑器"),
                              targetPath, NULL, NULL, 311);

    if (MicpeSystemToolPath(TEXT("System32\\mspaint.exe"), targetPath, MAX_PATH))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("画图"),
                              targetPath, NULL, NULL, 305);

    if (MicpeSystemToolPath(TEXT("System32\\WindowsPowerShell\\v1.0\\powershell.exe"),
                            targetPath, MAX_PATH))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("Windows PowerShell"),
                              targetPath, NULL, NULL, 311);
}

static BOOL MicpeNameSpaceHasMyComputer(HKEY root)
{
    HKEY key = NULL;
    LONG rc = RegOpenKeyEx(root,
        TEXT("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Desktop\\NameSpace\\{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
        0, KEY_READ, &key);
    if (rc != ERROR_SUCCESS)
        return FALSE;
    RegCloseKey(key);
    return TRUE;
}

static void MicpeSeedDesktopFallback()
{
    // The desktop shell view shows 此电脑 only when the NameSpace
    // registration exists. When the PE registry lacks it, drop a plain
    // shortcut on the desktop so the entry is never missing. The
    // shortcut carries no icon location: the shell resolves the
    // namespace icon system-first (the smart DefaultIcon seed fills
    // the gap only when the system icon probes unusable).
    // v0.7.3: no Recycle Bin desktop shortcut is ever seeded here —
    // the Recycle Bin desktop icon is hidden by directive
    // (HideDesktopIcons, see MicpeSeedHideRecycleDesktop); the bin
    // stays reachable inside Explorer through its namespace
    // registration, which is left untouched.
    if (MicpeNameSpaceHasMyComputer(HKEY_LOCAL_MACHINE) ||
        MicpeNameSpaceHasMyComputer(HKEY_CURRENT_USER))
        return;

    TCHAR desktopDir[MAX_PATH];
    if (!SHGetSpecialFolderPath(NULL, desktopDir, CSIDL_DESKTOPDIRECTORY, TRUE))
        return;

    PIDLIST_ABSOLUTE pidl = NULL;
    if (SUCCEEDED(SHParseDisplayName(L"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
                                     NULL, &pidl, 0, NULL)) && pidl) {
        TCHAR linkPath[MAX_PATH];
        StringCchPrintf(linkPath, MAX_PATH, TEXT("%s\\此电脑.lnk"), desktopDir);
        MicpeCreateShortcut(linkPath, NULL, pidl, NULL, NULL, 0);
        MicpeSeedLog(TEXT("desktop-fallback: ThisPC shortcut seeded (icon system-resolves); recycle shortcut not seeded"));
        CoTaskMemFree(pidl);
    }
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
static void MicpeWriteDefaultIconValue(LPCTSTR classesKey, LPCTSTR valueName,
                                       LPCTSTR exePath, int resId)
{
    TCHAR keyPath[MAX_PATH];
    StringCchPrintf(keyPath, MAX_PATH, TEXT("Software\\Classes\\%s\\DefaultIcon"), classesKey);
    TCHAR value[MAX_PATH + 16];
    StringCchPrintf(value, MAX_PATH + 16, TEXT("%s,-%d"), exePath, resId);
    // HKCU is the primary seed target. HKLM is written best-effort as
    // well: namespace CLSID icons (Recycle Bin, This PC) are resolved
    // by shell32 in ways that do not always honor the HKCU side of
    // the merged HKCR view (observed on the CI runner: file-class
    // icons took the HKCU override, desktop namespace icons did
    // not). In PE the shell runs as SYSTEM and HKLM is writable; on
    // a full Windows the HKLM write simply fails and HKCU stands.
    HKEY roots[2] = { HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE };
    for (int i = 0; i < 2; ++i) {
        HKEY key = NULL;
        LONG rc = RegCreateKeyEx(roots[i], keyPath, 0, NULL, 0, KEY_WRITE,
                                 NULL, &key, NULL);
        if (rc != ERROR_SUCCESS && i == 1) {
            // HKLM CLSID keys may deny administrators via DACL; the
            // backup/restore open bypasses the DACL (PE runs as
            // SYSTEM and holds the privileges).
            MicpeEnableBackupRestorePrivileges();
            rc = RegCreateKeyEx(roots[i], keyPath, 0, NULL, REG_OPTION_BACKUP_RESTORE,
                                KEY_WRITE, NULL, &key, NULL);
        }
        TCHAR msg[384];
        StringCchPrintf(msg, 384, TEXT("seed DefaultIcon %s %s -> -%d rc=%ld"),
                        i == 0 ? TEXT("HKCU") : TEXT("HKLM"), classesKey, resId, rc);
        MicpeSeedLog(msg);
        if (rc != ERROR_SUCCESS)
            continue;
        RegSetValueEx(key, valueName, 0, REG_SZ, (const BYTE *)value,
                      (DWORD)((lstrlen(value) + 1) * sizeof(TCHAR)));
        RegCloseKey(key);
    }
}

// Desktop namespace icons (Recycle Bin, This PC) are resolved by
// shell32 from Explorer\CLSID\<clsid>\DefaultIcon, not from the
// Classes\CLSID key (CI run 167: Classes HKCU+HKLM both seeded,
// SHGetFileInfo still returned imageres.dll,-55). Seed that key
// too, HKCU primary + HKLM best-effort with the same DACL bypass.
static void MicpeWriteExplorerClsidIcon(LPCTSTR clsid, LPCTSTR valueName,
                                        LPCTSTR exePath, int resId)
{
    TCHAR keyPath[MAX_PATH];
    StringCchPrintf(keyPath, MAX_PATH,
                    TEXT("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\CLSID\\%s\\DefaultIcon"),
                    clsid);
    TCHAR value[MAX_PATH + 16];
    StringCchPrintf(value, MAX_PATH + 16, TEXT("%s,-%d"), exePath, resId);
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
        StringCchPrintf(msg, 384, TEXT("seed ExplorerCLSID %s %s -> -%d rc=%ld"),
                        i == 0 ? TEXT("HKCU") : TEXT("HKLM"), clsid, resId, rc);
        MicpeSeedLog(msg);
        if (rc != ERROR_SUCCESS)
            continue;
        RegSetValueEx(key, valueName, 0, REG_SZ, (const BYTE *)value,
                      (DWORD)((lstrlen(value) + 1) * sizeof(TCHAR)));
        RegCloseKey(key);
    }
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

// Smart DefaultIcon seed for one Classes key: keep a usable system
// icon, write the built-in override only into a gap. The verdict
// (system-kept / seeded-builtin + reason) goes to the seed log.
static void MicpeSeedDefaultIconSmart(LPCTSTR classesKey, LPCTSTR valueName,
                                      LPCTSTR exePath, int resId,
                                      int probeKind, LPCTSTR probeArg)
{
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

void MicpeSeedBuiltinIcons()
{
    TCHAR exePath[MAX_PATH];
    if (GetModuleFileName(NULL, exePath, MAX_PATH) == 0)
        return;
    // No shortcut arrow overlay FIRST: the probes below call
    // SHGetFileInfo, which initialises the shell image list and
    // caches the overlay icon named by Shell Icons 29 at that
    // moment. Seeding 29 after the probes (the v0.7.3 first cut)
    // left the system arrow baked into the image list for the
    // whole session (CI run 225: every desktop shortcut carried
    // an arrow despite the -319 seed landing). HideDesktopIcons
    // goes first for the same view-creation reason.
    MicpeSeedNoShortcutArrow(exePath);
    MicpeSeedHideRecycleDesktop();
    struct IconMap { LPCTSTR key; int resId; int probeKind; LPCTSTR probeArg; };
    static const IconMap maps[] = {
        { TEXT("Folder"), 300, MICPE_PROBE_DIR, NULL },
        { TEXT("Directory"), 300, MICPE_PROBE_DIR, NULL },
        { TEXT("Drive"), 301, MICPE_PROBE_DRIVE, NULL },
        { TEXT("CLSID\\{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), 302, MICPE_PROBE_CLSID, TEXT("{20D04FE0-3AEA-1069-A2D8-08002B30309D}") }, // This PC
        { TEXT("CLSID\\{645FF040-5081-101B-9F08-00AA002F954E}"), 303, MICPE_PROBE_CLSID, TEXT("{645FF040-5081-101B-9F08-00AA002F954E}") }, // Recycle Bin
        { TEXT("CLSID\\{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}"), 318, MICPE_PROBE_CLSID, TEXT("{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}") }, // Desktop (folder-desktop)
        { TEXT("CLSID\\{FDD39AD0-238F-46AF-9275-6C95439B08C1}"), 313, MICPE_PROBE_CLSID, TEXT("{FDD39AD0-238F-46AF-9275-6C95439B08C1}") }, // Documents (folder-documents)
        { TEXT("CLSID\\{374DE290-123F-4565-9164-39C4925E467B}"), 314, MICPE_PROBE_CLSID, TEXT("{374DE290-123F-4565-9164-39C4925E467B}") }, // Downloads (folder-downloads)
        { TEXT("CLSID\\{33E28130-4E1E-4676-835A-98395C3BC3BB}"), 315, MICPE_PROBE_CLSID, TEXT("{33E28130-4E1E-4676-835A-98395C3BC3BB}") }, // Pictures (folder-pictures)
        { TEXT("CLSID\\{4BD8D571-6D19-48D3-BE97-422220080E43}"), 316, MICPE_PROBE_CLSID, TEXT("{4BD8D571-6D19-48D3-BE97-422220080E43}") }, // Music (folder-music)
        { TEXT("CLSID\\{18989B1D-99B5-455B-841C-AB7C74E4DDFC}"), 317, MICPE_PROBE_CLSID, TEXT("{18989B1D-99B5-455B-841C-AB7C74E4DDFC}") }, // Videos (folder-videos)
        { TEXT("txtfile"), 304, MICPE_PROBE_EXT, TEXT(".txt") },
        { TEXT(".txt"), 304, MICPE_PROBE_EXT, TEXT(".txt") }, { TEXT(".log"), 304, MICPE_PROBE_EXT, TEXT(".log") }, { TEXT(".md"), 304, MICPE_PROBE_EXT, TEXT(".md") },
        { TEXT(".ini"), 304, MICPE_PROBE_EXT, TEXT(".ini") }, { TEXT(".cfg"), 304, MICPE_PROBE_EXT, TEXT(".cfg") },
        { TEXT(".png"), 305, MICPE_PROBE_EXT, TEXT(".png") }, { TEXT(".jpg"), 305, MICPE_PROBE_EXT, TEXT(".jpg") }, { TEXT(".jpeg"), 305, MICPE_PROBE_EXT, TEXT(".jpeg") },
        { TEXT(".bmp"), 305, MICPE_PROBE_EXT, TEXT(".bmp") }, { TEXT(".gif"), 305, MICPE_PROBE_EXT, TEXT(".gif") }, { TEXT(".webp"), 305, MICPE_PROBE_EXT, TEXT(".webp") },
        { TEXT(".zip"), 306, MICPE_PROBE_EXT, TEXT(".zip") }, { TEXT(".7z"), 306, MICPE_PROBE_EXT, TEXT(".7z") }, { TEXT(".rar"), 306, MICPE_PROBE_EXT, TEXT(".rar") },
        { TEXT(".gz"), 306, MICPE_PROBE_EXT, TEXT(".gz") }, { TEXT(".tar"), 306, MICPE_PROBE_EXT, TEXT(".tar") }, { TEXT(".cab"), 306, MICPE_PROBE_EXT, TEXT(".cab") },
        { TEXT(".mp3"), 308, MICPE_PROBE_EXT, TEXT(".mp3") }, { TEXT(".wav"), 308, MICPE_PROBE_EXT, TEXT(".wav") }, { TEXT(".flac"), 308, MICPE_PROBE_EXT, TEXT(".flac") }, { TEXT(".ogg"), 308, MICPE_PROBE_EXT, TEXT(".ogg") },
        { TEXT(".mp4"), 309, MICPE_PROBE_EXT, TEXT(".mp4") }, { TEXT(".mkv"), 309, MICPE_PROBE_EXT, TEXT(".mkv") }, { TEXT(".avi"), 309, MICPE_PROBE_EXT, TEXT(".avi") },
        { TEXT(".mov"), 309, MICPE_PROBE_EXT, TEXT(".mov") }, { TEXT(".webm"), 309, MICPE_PROBE_EXT, TEXT(".webm") },
        { TEXT(".bat"), 311, MICPE_PROBE_EXT, TEXT(".bat") }, { TEXT(".cmd"), 311, MICPE_PROBE_EXT, TEXT(".cmd") }, { TEXT(".msi"), 311, MICPE_PROBE_EXT, TEXT(".msi") },
        // Shortcut: lnkfile's system DefaultIcon is "%1" (the target's
        // own icon), which the probe counts as system-kept; the plain
        // Fluent document body (310, no arrow overlay, user directive
        // of 2026-12-16) is seeded only when that registration is
        // missing or broken.
        { TEXT("lnkfile"), 310, MICPE_PROBE_EXT, TEXT(".lnk") },
        { TEXT("Unknown"), 307, MICPE_PROBE_NONE, NULL },
    };
    for (size_t i = 0; i < sizeof(maps) / sizeof(maps[0]); ++i)
        MicpeSeedDefaultIconSmart(maps[i].key, NULL, exePath, maps[i].resId,
                                  maps[i].probeKind, maps[i].probeArg);
    // Recycle Bin dual state: the shell picks the "empty"/"full" named
    // values under DefaultIcon; the unnamed default stays 303 above.
    MicpeSeedDefaultIconSmart(TEXT("CLSID\\{645FF040-5081-101B-9F08-00AA002F954E}"),
                              TEXT("empty"), exePath, 303,
                              MICPE_PROBE_CLSID, TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"));
    MicpeSeedDefaultIconSmart(TEXT("CLSID\\{645FF040-5081-101B-9F08-00AA002F954E}"),
                              TEXT("full"), exePath, 312,
                              MICPE_PROBE_CLSID, TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"));
    // Desktop namespace icons resolve via Explorer\CLSID (see
    // MicpeWriteExplorerClsidIcon): Recycle Bin empty/full and
    // This PC are smart-seeded there as well.
    MicpeSeedExplorerClsidSmart(TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"),
                                NULL, exePath, 303);
    MicpeSeedExplorerClsidSmart(TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"),
                                TEXT("empty"), exePath, 303);
    MicpeSeedExplorerClsidSmart(TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"),
                                TEXT("full"), exePath, 312);
    MicpeSeedExplorerClsidSmart(TEXT("{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
                                NULL, exePath, 302);
    // (HideDesktopIcons + Shell Icons 29 were seeded first, above,
    // before any shell probe could cache the system arrow.)
    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, NULL, NULL);
    MicpeLog(TEXT("icon seeds done (system-first, built-in gap-fill)"));
}

void MicpeSeedFirstRun()
{
    // Each step is independent and best-effort; a failure anywhere must
    // not block shell startup.
    MicpeSeedStartMenuShortcuts();
    MicpeSeedDesktopFallback();
    MicpeSeedArchiveVerbs();
    MicpeSeedBuiltinIcons();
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
