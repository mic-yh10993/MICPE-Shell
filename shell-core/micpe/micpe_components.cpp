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
// targetPidl describes the target. workDir and iconPath may be NULL.
static void MicpeCreateShortcut(LPCTSTR linkPath, LPCTSTR targetPath,
                                LPCITEMIDLIST targetPidl, LPCTSTR workDir,
                                LPCTSTR iconPath)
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
        link->SetIconLocation(iconPath, 0);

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

// Seed one "<linkName>.lnk" into one directory (idempotent via
// MicpeCreateShortcut: an existing shortcut is never overwritten).
static void MicpeSeedShortcut(LPCTSTR dir, LPCTSTR linkName, LPCTSTR targetPath,
                              LPCITEMIDLIST targetPidl, LPCTSTR workDir,
                              LPCTSTR iconPath)
{
    TCHAR linkPath[MAX_PATH];
    if (FAILED(StringCchPrintf(linkPath, MAX_PATH, TEXT("%s\\%s.lnk"), dir, linkName)))
        return;
    MicpeCreateShortcut(linkPath, targetPath, targetPidl, workDir, iconPath);
}

// Seed one shortcut into both start-menu layers. Either directory may be
// empty when its special folder could not be resolved; the other layer is
// still seeded.
static void MicpeSeedShortcutBoth(LPCTSTR startMenuDir, LPCTSTR programsDir,
                                  LPCTSTR linkName, LPCTSTR targetPath,
                                  LPCITEMIDLIST targetPidl, LPCTSTR workDir,
                                  LPCTSTR iconPath)
{
    if (startMenuDir && *startMenuDir)
        MicpeSeedShortcut(startMenuDir, linkName, targetPath, targetPidl, workDir, iconPath);
    if (programsDir && *programsDir)
        MicpeSeedShortcut(programsDir, linkName, targetPath, targetPidl, workDir, iconPath);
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
    // component is actually present next to the core.
    if (MicpeSiblingPath(MICPE_EXE_SETTINGS, targetPath, MAX_PATH) &&
        MicpeFileExists(targetPath))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("设置"),
                              targetPath, NULL, moduleDir, targetPath);
    if (MicpeSiblingPath(MICPE_EXE_TASKMGR, targetPath, MAX_PATH) &&
        MicpeFileExists(targetPath))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("任务管理器"),
                              targetPath, NULL, moduleDir, targetPath);

    // 此电脑: shell namespace item, linked by PIDL so it opens the
    // namespace folder rather than a file path.
    PIDLIST_ABSOLUTE pidl = NULL;
    if (SUCCEEDED(SHParseDisplayName(L"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
                                     NULL, &pidl, 0, NULL)) && pidl) {
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("此电脑"),
                              NULL, pidl, NULL, NULL);
        CoTaskMemFree(pidl);
    }

    // 文件资源管理器: the core itself (a second instance opens a file
    // window through explorer_main when the desktop is already running).
    TCHAR selfPath[MAX_PATH];
    if (GetModuleFileName(NULL, selfPath, MAX_PATH) > 0)
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("文件资源管理器"),
                              selfPath, NULL, moduleDir, selfPath);

    // PE standard system tools. Each target is existence-checked first;
    // a tool missing from this PE image is skipped, never seeded as a
    // dead shortcut. notepad/regedit also exist directly under
    // %SystemRoot% on some images, so fall back to that location.
    if (MicpeSystemToolPath(TEXT("System32\\notepad.exe"), targetPath, MAX_PATH) ||
        MicpeSystemToolPath(TEXT("notepad.exe"), targetPath, MAX_PATH))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("记事本"),
                              targetPath, NULL, NULL, targetPath);

    TCHAR system32Dir[MAX_PATH] = TEXT("");
    ExpandEnvironmentStrings(TEXT("%SystemRoot%\\System32"), system32Dir, MAX_PATH);
    if (MicpeSystemToolPath(TEXT("System32\\cmd.exe"), targetPath, MAX_PATH))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("命令提示符"),
                              targetPath, NULL,
                              *system32Dir ? system32Dir : NULL, targetPath);

    if (MicpeSystemToolPath(TEXT("System32\\regedit.exe"), targetPath, MAX_PATH) ||
        MicpeSystemToolPath(TEXT("regedit.exe"), targetPath, MAX_PATH))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("注册表编辑器"),
                              targetPath, NULL, NULL, targetPath);

    if (MicpeSystemToolPath(TEXT("System32\\mspaint.exe"), targetPath, MAX_PATH))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("画图"),
                              targetPath, NULL, NULL, targetPath);

    if (MicpeSystemToolPath(TEXT("System32\\WindowsPowerShell\\v1.0\\powershell.exe"),
                            targetPath, MAX_PATH))
        MicpeSeedShortcutBoth(startMenuDir, programsDir, TEXT("Windows PowerShell"),
                              targetPath, NULL, NULL, targetPath);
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
    // shortcut on the desktop so the entry is never missing.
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
        MicpeCreateShortcut(linkPath, NULL, pidl, NULL, NULL);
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

// Built-in icon set (icon rule: the shell's own icons are embedded,
// never solely from the system icon chain, which is unreliable in a
// minimal PE). The icons live as ICON resources in MICPE-Shell.exe;
// HKCU DefaultIcon overrides point the shell namespace at them so
// DefView (desktop, file windows, This PC) renders our icons for
// folders, drives, known folders and common file types even when
// the system icon chain returns blanks. Per-file icons from real
// applications (exe resources) are untouched.
// Built-in icon resources (300-318) are generated from the Fluent UI
// System Icons set (MIT; see third_party/fluentui-system-icons/
// PROVENANCE.json). They are seeded as HKCU DefaultIcon overrides so
// file icons keep working in PE without a system icon chain.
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

static void MicpeWriteDefaultIcon(LPCTSTR classesKey, LPCTSTR exePath, int resId)
{
    MicpeWriteDefaultIconValue(classesKey, NULL, exePath, resId);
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

void MicpeSeedBuiltinIcons()
{
    TCHAR exePath[MAX_PATH];
    if (GetModuleFileName(NULL, exePath, MAX_PATH) == 0)
        return;
    struct IconMap { LPCTSTR key; int resId; };
    static const IconMap maps[] = {
        { TEXT("Folder"), 300 },
        { TEXT("Directory"), 300 },
        { TEXT("Drive"), 301 },
        { TEXT("CLSID\\{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), 302 }, // This PC
        { TEXT("CLSID\\{645FF040-5081-101B-9F08-00AA002F954E}"), 303 }, // Recycle Bin
        { TEXT("CLSID\\{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}"), 318 }, // Desktop (folder-desktop)
        { TEXT("CLSID\\{FDD39AD0-238F-46AF-9275-6C95439B08C1}"), 313 }, // Documents (folder-documents)
        { TEXT("CLSID\\{374DE290-123F-4565-9164-39C4925E467B}"), 314 }, // Downloads (folder-downloads)
        { TEXT("CLSID\\{33E28130-4E1E-4676-835A-98395C3BC3BB}"), 315 }, // Pictures (folder-pictures)
        { TEXT("CLSID\\{4BD8D571-6D19-48D3-BE97-422220080E43}"), 316 }, // Music (folder-music)
        { TEXT("CLSID\\{18989B1D-99B5-455B-841C-AB7C74E4DDFC}"), 317 }, // Videos (folder-videos)
        { TEXT("txtfile"), 304 },
        { TEXT(".txt"), 304 }, { TEXT(".log"), 304 }, { TEXT(".md"), 304 },
        { TEXT(".ini"), 304 }, { TEXT(".cfg"), 304 },
        { TEXT(".png"), 305 }, { TEXT(".jpg"), 305 }, { TEXT(".jpeg"), 305 },
        { TEXT(".bmp"), 305 }, { TEXT(".gif"), 305 }, { TEXT(".webp"), 305 },
        { TEXT(".zip"), 306 }, { TEXT(".7z"), 306 }, { TEXT(".rar"), 306 },
        { TEXT(".gz"), 306 }, { TEXT(".tar"), 306 }, { TEXT(".cab"), 306 },
        { TEXT(".mp3"), 308 }, { TEXT(".wav"), 308 }, { TEXT(".flac"), 308 }, { TEXT(".ogg"), 308 },
        { TEXT(".mp4"), 309 }, { TEXT(".mkv"), 309 }, { TEXT(".avi"), 309 },
        { TEXT(".mov"), 309 }, { TEXT(".webm"), 309 },
        { TEXT(".bat"), 311 }, { TEXT(".cmd"), 311 }, { TEXT(".msi"), 311 },
        // Shortcut uses the plain Fluent document body (310) with no
        // arrow overlay, per the user directive of 2026-12-16.
        { TEXT("lnkfile"), 310 },
        { TEXT("Unknown"), 307 },
    };
    for (size_t i = 0; i < sizeof(maps) / sizeof(maps[0]); ++i)
        MicpeWriteDefaultIcon(maps[i].key, exePath, maps[i].resId);
    // Recycle Bin dual state: the shell picks the "empty"/"full" named
    // values under DefaultIcon; the unnamed default stays 303 above.
    MicpeWriteDefaultIconValue(TEXT("CLSID\\{645FF040-5081-101B-9F08-00AA002F954E}"),
                               TEXT("empty"), exePath, 303);
    MicpeWriteDefaultIconValue(TEXT("CLSID\\{645FF040-5081-101B-9F08-00AA002F954E}"),
                               TEXT("full"), exePath, 312);
    // Desktop namespace icons resolve via Explorer\CLSID (see
    // MicpeWriteExplorerClsidIcon): Recycle Bin empty/full and
    // This PC must be seeded there as well.
    MicpeWriteExplorerClsidIcon(TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"),
                                NULL, exePath, 303);
    MicpeWriteExplorerClsidIcon(TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"),
                                TEXT("empty"), exePath, 303);
    MicpeWriteExplorerClsidIcon(TEXT("{645FF040-5081-101B-9F08-00AA002F954E}"),
                                TEXT("full"), exePath, 312);
    MicpeWriteExplorerClsidIcon(TEXT("{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
                                NULL, exePath, 302);
    // No shortcut arrow overlay (Shell Icons 29 -> transparent -319).
    MicpeSeedNoShortcutArrow(exePath);
    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, NULL, NULL);
    MicpeLog(TEXT("built-in icon overrides written"));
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
