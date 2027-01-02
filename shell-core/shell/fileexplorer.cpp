// WinXShell project file (slorelee), distributed with PExplorer under
// LGPL-2.1-or-later; see shell-core/README.md for provenance.
// Modified for MICPE-Shell, distributed under GPL-3.0-or-later.
#include <precomp.h>

#include "fileexplorer.h"
#include "../micpe/micpe_components.h"
#include <memory>

#define CLSID_MyComputerName     TEXT("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")
#define CLSID_RecycleBinName     TEXT("::{645FF040-5081-101B-9F08-00AA002F954E}")
#define CLSID_UsersFilesName     TEXT("::{59031A47-3F72-44A7-89C5-5595FE6B30EE}")
#define CLSID_MyDocumentsName    TEXT("::"STR_MYDOCS_CLSID)

#define DEF_GUID(name, l, w1, w2, b1, b2, b3, b4, b5, b6, b7, b8) \
        EXTERN_C const GUID DECLSPEC_SELECTANY name \
                = { l, w1, w2, { b1, b2,  b3,  b4,  b5,  b6,  b7,  b8 } }

DEF_GUID(CLSID_UsersFiles, 0x59031a47, 0x3f72, 0x44a7, 0x89, 0xc5, 0x55, 0x95, 0xfe, 0x6b, 0x30, 0xee);
DEF_GUID(CLSID_MyDocuments, 0x450d8fba, 0xad25, 0x11d0, 0x98, 0xa8, 0x08, 0x95, 0x00, 0x36, 0x1b, 0x03);

// ---------------------------------------------------------------------------
// Open-chain diagnostics + path/PIDL helpers. Every launch step logs
// to %TEMP%\micpe-open.log so a PE failure names the exact step.
// ---------------------------------------------------------------------------

static String MicpeOpenLogPath()
{
    TCHAR dir[MAX_PATH] = {0};
    DWORD n = GetTempPath(MAX_PATH, dir);
    if (n == 0 || n > MAX_PATH)
        return String(TEXT("micpe-open.log"));
    String path(dir);
    path += TEXT("micpe-open.log");
    return path;
}

// Append one line to %TEMP%\micpe-open.log (UTF-8) and mirror it to the
// debug output / core log. The PE acceptance reads this file to name the
// exact open-chain step that failed.
static void MicpeOpenLog(LPCTSTR fmt, ...)
{
    TCHAR buf[1024];
    va_list args;
    va_start(args, fmt);
    _vsntprintf(buf, COUNTOF(buf), fmt, args);
    va_end(args);
    buf[COUNTOF(buf) - 1] = TEXT('\0');
    LOG(buf);

    String path = MicpeOpenLogPath();
    HANDLE h = CreateFile(path.c_str(), FILE_APPEND_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE,
                          NULL, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (h == INVALID_HANDLE_VALUE)
        return;
    SYSTEMTIME st;
    GetLocalTime(&st);
    TCHAR line[1200];
    _sntprintf(line, COUNTOF(line), TEXT("%02d:%02d:%02d.%03d [pid=%lu] %s\r\n"),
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

// Resolve a command-line target (filesystem path, ::{CLSID} parsing name,
// or shell: name) to an absolute PIDL. Every step logs its HRESULT.
static HRESULT MicpePidlFromPath(LPCTSTR path, LPITEMIDLIST *ppidl)
{
    *ppidl = NULL;
    if (!path || !*path)
        return E_INVALIDARG;
    String p(path);
    if (_tcsnicmp(p.c_str(), TEXT("shell:"), 6) == 0) {
        LPCTSTR name = p.c_str() + 6;
        if (_tcsicmp(name, TEXT("MyComputerFolder")) == 0)
            p = CLSID_MyComputerName;
        else if (_tcsicmp(name, TEXT("RecycleBinFolder")) == 0)
            p = CLSID_RecycleBinName;
        else if (_tcsicmp(name, TEXT("UsersFilesFolder")) == 0)
            p = CLSID_UsersFilesName;
        else if (_tcsicmp(name, TEXT("Personal")) == 0)
            p = CLSID_MyDocumentsName;
        // other shell: names fall through to SHParseDisplayName as-is
    }
    HRESULT hr = SHParseDisplayName(p.c_str(), NULL, ppidl, 0, NULL);
    MicpeOpenLog(TEXT("SHParseDisplayName(%s) hr=0x%08X"), p.c_str(), (unsigned)hr);
    if (SUCCEEDED(hr) && *ppidl)
        return S_OK;
    IShellItem *item = NULL;
    hr = SHCreateItemFromParsingName(p.c_str(), NULL, IID_PPV_ARGS(&item));
    MicpeOpenLog(TEXT("SHCreateItemFromParsingName(%s) hr=0x%08X"), p.c_str(), (unsigned)hr);
    if (FAILED(hr) || !item)
        return FAILED(hr) ? hr : E_FAIL;
    hr = SHGetIDListFromObject(item, ppidl);
    MicpeOpenLog(TEXT("SHGetIDListFromObject hr=0x%08X"), (unsigned)hr);
    item->Release();
    return hr;
}


// ---------------------------------------------------------------------------
// The Rust file window (MICPE-Explorer.exe) is the only file window
// (user decision 2027-01-02: no native/classic host fallback; the
// dual-window logic was complex and unstable). Protocol: --pidl-hex
// (exact PIDL) or --path, plus a named ready event the Rust window
// signals once its first view window exists. The core polls for up
// to 20 s; a timeout with the Rust window already on screen keeps
// that window (slow first navigation, 503). Every launch failure
// logs one reason-coded line and opens nothing:
//   explorer-failed reason=<code> ...; no classic fallback
// codes: exe-missing | event-create-failed | createprocess-failed |
// exited | wait-failed | timeout-no-window.
// ---------------------------------------------------------------------------
static HWND MicpeFindRustExplorerWindow(DWORD pid)
{
    HWND hwnd = NULL;
    while ((hwnd = FindWindowEx(NULL, hwnd, TEXT("MicpeExplorerWindowClass"), NULL)) != NULL) {
        DWORD wpid = 0;
        GetWindowThreadProcessId(hwnd, &wpid);
        if (wpid == pid)
            return hwnd;
    }
    return NULL;
}

static BOOL MicpeLaunchRustExplorer(LPCTSTR path, DWORD& launchedPid)
{
    TCHAR exeDir[MAX_PATH] = {0};
    if (!MicpeModuleDirPath(exeDir, COUNTOF(exeDir))) {
        MicpeOpenLog(TEXT("explorer-failed reason=exe-missing invalid module path; no classic fallback"));
        return FALSE;
    }
    String rustExe = String(exeDir) + TEXT("\\MICPE-Explorer.exe");
    if (!PathFileExists(rustExe.c_str())) {
        MicpeOpenLog(TEXT("explorer-failed reason=exe-missing exe=%s target=%s; no classic fallback, no window opened"),
                     rustExe.c_str(), path);
        return FALSE;
    }
    LPITEMIDLIST pidl = NULL;
    MicpePidlFromPath(path, &pidl);
    // Unique per launch (pid + tick + counter): two opens in the
    // same tick must not share one manual-reset event, or the
    // second launch could read the first one's signalled state.
    static volatile LONG s_eventCounter = 0;
    String eventName;
    HANDLE hEvent = NULL;
    DWORD eventErr = 0;
    for (int attempt = 0; attempt < 3 && !hEvent; ++attempt) {
        eventName = FmtString(TEXT("MICPE-Explorer-Ready-%lu-%lu-%ld"),
                              (unsigned long)GetCurrentProcessId(),
                              (unsigned long)GetTickCount(),
                              (long)InterlockedIncrement(&s_eventCounter));
        hEvent = CreateEvent(NULL, TRUE, FALSE, eventName.c_str());
        eventErr = GetLastError();
        if (hEvent && eventErr == ERROR_ALREADY_EXISTS) {
            CloseHandle(hEvent);
            hEvent = NULL;
        }
    }
    if (!hEvent) {
        MicpeOpenLog(TEXT("explorer-failed reason=event-create-failed err=%lu target=%s; no classic fallback, no window opened"),
                     (unsigned long)eventErr, path);
        if (pidl) ILFree(pidl);
        return FALSE;
    }
    String cmd;
    if (pidl) {
        UINT size = ILGetSize(pidl);
        const BYTE *bytes = (const BYTE *)pidl;
        String hex;
        for (UINT i = 0; i < size; ++i) {
            TCHAR b[4];
            wsprintf(b, TEXT("%02x"), bytes[i]);
            hex += b;
        }
        cmd = FmtString(TEXT("\"%s\" --pidl-hex %s --ready-event %s"),
                        rustExe.c_str(), hex.c_str(), eventName.c_str());
    } else {
        cmd = FmtString(TEXT("\"%s\" --path \"%s\" --ready-event %s"),
                        rustExe.c_str(), path, eventName.c_str());
    }
    STARTUPINFO si = {sizeof(si)};
    PROCESS_INFORMATION pi = {0};
    std::vector<TCHAR> cmdBuf(cmd.begin(), cmd.end());
    cmdBuf.push_back(0);
    BOOL ok = CreateProcess(rustExe.c_str(), cmdBuf.data(), NULL, NULL, FALSE, 0, NULL, exeDir, &si, &pi);
    if (!ok) {
        MicpeOpenLog(TEXT("explorer-failed reason=createprocess-failed err=%lu target=%s; no classic fallback, no window opened"),
                     (unsigned long)GetLastError(), path);
        CloseHandle(hEvent);
        if (pidl) ILFree(pidl);
        return FALSE;
    }
    launchedPid = pi.dwProcessId;
    const DWORD budgetMs = 20000;
    MicpeOpenLog(TEXT("rust-explorer launched pid=%lu target=%s budget_ms=%lu"),
                 (unsigned long)pi.dwProcessId, path, (unsigned long)budgetMs);
    HANDLE waits[2] = {hEvent, pi.hProcess};
    DWORD startTick = GetTickCount();
    BOOL ready = FALSE;
    for (;;) {
        DWORD wr = WaitForMultipleObjects(2, waits, FALSE, 250);
        DWORD elapsed = GetTickCount() - startTick;
        if (wr == WAIT_OBJECT_0) {
            MicpeOpenLog(TEXT("rust-explorer READY pid=%lu elapsed_ms=%lu"),
                         (unsigned long)pi.dwProcessId, (unsigned long)elapsed);
            ready = TRUE;
            break;
        }
        if (wr == WAIT_OBJECT_0 + 1) {
            DWORD exitCode = 0;
            GetExitCodeProcess(pi.hProcess, &exitCode);
            MicpeOpenLog(TEXT("explorer-failed reason=exited pid=%lu exit=%lu elapsed_ms=%lu target=%s; no classic fallback, no window opened"),
                         (unsigned long)pi.dwProcessId, (unsigned long)exitCode,
                         (unsigned long)elapsed, path);
            break;
        }
        if (wr == WAIT_FAILED) {
            MicpeOpenLog(TEXT("explorer-failed reason=wait-failed pid=%lu err=%lu elapsed_ms=%lu target=%s; no classic fallback, no window opened"),
                         (unsigned long)pi.dwProcessId, (unsigned long)GetLastError(),
                         (unsigned long)elapsed, path);
            TerminateProcess(pi.hProcess, 3);
            break;
        }
        if (elapsed >= budgetMs) {
            HWND rustWnd = MicpeFindRustExplorerWindow(pi.dwProcessId);
            if (rustWnd) {
                // The window is already on screen; only the first
                // navigation (drive enumeration) is still running.
                // Keep the Rust window.
                MicpeOpenLog(TEXT("rust-explorer ready-timeout window-present pid=%lu elapsed_ms=%lu target=%s; keeping Rust window"),
                             (unsigned long)pi.dwProcessId, (unsigned long)elapsed, path);
                ready = TRUE;
            } else {
                MicpeOpenLog(TEXT("explorer-failed reason=timeout-no-window pid=%lu elapsed_ms=%lu target=%s; no classic fallback, no window opened"),
                             (unsigned long)pi.dwProcessId, (unsigned long)elapsed, path);
                TerminateProcess(pi.hProcess, 3);
            }
            break;
        }
    }
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    CloseHandle(hEvent);
    if (pidl) ILFree(pidl);
    return ready;
}

HWND FileExplorerWindow::Create(HWND hwnd, String path)
{
    (void)hwnd;
    DWORD launchedPid = 0;
    if (!MicpeLaunchRustExplorer(path.c_str(), launchedPid))
        return NULL;
    HWND rustWnd = MicpeFindRustExplorerWindow(launchedPid);
    return rustWnd ? rustWnd : (HWND)(INT_PTR)1;
}

#ifndef ROSSHELL
void explorer_show_frame(int cmdShow, LPTSTR lpCmdLine)
{
    ExplorerCmd cmd;

    if (g_Globals._hMainWnd) {
        if (IsIconic(g_Globals._hMainWnd))
            ShowWindow(g_Globals._hMainWnd, SW_RESTORE);
        else
            SetForegroundWindow(g_Globals._hMainWnd);

        return;
    }

    g_Globals._prescan_nodes = false;

    cmd._mdi = true;
    cmd._cmdShow = cmdShow;

    if (lpCmdLine)
        cmd.ParseCmdLine(lpCmdLine);

    FileExplorerWindow::Create(NULL, cmd._path.c_str());
}
#endif

// Keep COM and the borrowed CIDA on the desktop STA. The pool only owns
// copied command lines, never a view pointer, PIDL, HWND or config object.
struct DesktopLaunchBatch {
    std::vector<String> arguments;
    DWORD interval;
    int show;
};

static DWORD WINAPI LaunchDesktopBatch(void *context)
{
    std::unique_ptr<DesktopLaunchBatch> batch(static_cast<DesktopLaunchBatch *>(context));
    TCHAR exe[MAX_PATH];
    DWORD n = GetModuleFileName(NULL, exe, COUNTOF(exe));
    if (!n || n >= COUNTOF(exe)) {
        MicpeOpenLog(TEXT("desktop-launch failed: module path unavailable"));
        return 0;
    }
    for (size_t i = 0; i < batch->arguments.size(); ++i) {
        if (i && batch->interval) Sleep(batch->interval);
        String cmd = String(TEXT("\"")) + exe + TEXT("\" ") + batch->arguments[i];
        std::vector<TCHAR> buf(cmd.begin(), cmd.end());
        buf.push_back(0);
        STARTUPINFO si = {sizeof(si)};
        si.dwFlags = STARTF_USESHOWWINDOW;
        si.wShowWindow = (WORD)batch->show;
        PROCESS_INFORMATION pi = {0};
        if (!CreateProcess(exe, buf.data(), NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi)) {
            MicpeOpenLog(TEXT("desktop-launch createprocess-failed err=%lu"), GetLastError());
            continue;
        }
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
    return 0;
}

static void QueueDesktopLaunch(std::vector<String>& args, int show, int interval)
{
    if (args.empty()) return;
    DesktopLaunchBatch *batch = new(std::nothrow) DesktopLaunchBatch;
    if (batch) {
        batch->arguments.swap(args);
        batch->show = show;
        batch->interval = interval > 0 ? (DWORD)interval : 0;
        if (QueueUserWorkItem(LaunchDesktopBatch, batch, WT_EXECUTEDEFAULT)) return;
        delete batch;
    }
    MicpeOpenLog(TEXT("desktop-launch failed: could not queue batch"));
}

// Returns 1 when the caller should run the message loop (desktop
// process), 0 when this process was only a file-window launcher and
// should exit once the Rust window is up (or has failed, logged).
// The desktop process never launches the Rust window in-process:
// the ready handshake can wait up to 20 s and must not block the
// desktop UI thread, so it spawns a short-lived launcher copy of
// itself instead.
int explorer_open_frame(int cmdShow, LPTSTR lpCmdLine, int mode)
{
    if (lpCmdLine == NULL) lpCmdLine = TEXT("");
    if (!g_Globals._desktop_mode) {
        explorer_show_frame(cmdShow, lpCmdLine);
        return 0;
    }

    String explorer_open;
    if (mode == EXPLORER_OPEN_NORMAL) {
        explorer_open = JCFG2_DEF("JS_FILEEXPLORER", "open_arguments", TEXT("%s")).ToString();
    }
    else if (mode == EXPLORER_OPEN_QUICKLAUNCH) {
        explorer_open = JCFG2_DEF("JS_QUICKLAUNCH", "open_arguments", TEXT("")).ToString();
    }
    std::vector<String> args(1, FmtString(explorer_open, lpCmdLine));
    QueueDesktopLaunch(args, cmdShow, 0);
    return 1;
}

int OpenShellFolders(HWND hwnd, LPIDA pida)
{
    (void)hwnd;
    std::vector<String> args;
    const int interval = JCFG2_DEF("JS_FILEEXPLORER", "open_interval", 500).ToInt();
    String explorer_open = JCFG2_DEF("JS_DESKTOP", "open_arguments", TEXT("\"%s\"")).ToString();

    LPCITEMIDLIST parent_pidl = (LPCITEMIDLIST)((LPBYTE)pida + pida->aoffset[0]);
    ShellFolder parentfolder(parent_pidl);
    LOG(FmtString(TEXT("FileExplorer::OpenShellFolders(): parent_pidl=%s"), (LPCTSTR)FileSysShellPath(parent_pidl)));

    for (int i = pida->cidl; i > 0; --i) {
        LPCITEMIDLIST pidl = (LPCITEMIDLIST)((LPBYTE)pida + pida->aoffset[i]);

        SFGAOF attribs = SFGAO_FOLDER;
        HRESULT hr = parentfolder->GetAttributesOf(1, &pidl, &attribs);

        if (SUCCEEDED(hr)) {
            if (attribs & SFGAO_FOLDER) {
                try {
                    ShellPath pidl_abs = ShellPath(pidl).create_absolute_pidl(parent_pidl);
                    LOG(FmtString(TEXT("FileExplorer::OpenShellFolders(): pidl_abs=%s"), (LPCTSTR)FileSysShellPath(pidl_abs)));

                    String explorer_parameters;
                    SHDESCRIPTIONID desc = { 0 };
                    SHGetDataFromIDList(parentfolder, pidl, SHGDFIL_DESCRIPTIONID, &desc, sizeof(desc));
                    if (desc.dwDescriptionId == SHDID_ROOT_REGITEM) {
                        if (IsEqualCLSID(desc.clsid, CLSID_MyComputer)) {
                            explorer_parameters = FmtString(explorer_open, CLSID_MyComputerName);
                        }
                        else if (IsEqualCLSID(desc.clsid, CLSID_RecycleBin)) {
                            explorer_parameters = FmtString(explorer_open, CLSID_RecycleBinName);
                        }
                        else if (IsEqualCLSID(desc.clsid, CLSID_MyDocuments)) {
                            explorer_parameters = FmtString(explorer_open, CLSID_MyDocumentsName);
                        }
                        else if (IsEqualCLSID(desc.clsid, CLSID_UsersFiles)) {
                            explorer_parameters = FmtString(explorer_open, CLSID_UsersFilesName);
                        }
                    } else {
                        explorer_parameters = FmtString(explorer_open, (LPCTSTR)FileSysShellPath(pidl_abs));
                    }
                    args.push_back(explorer_parameters);
                } catch (COMException &e) {
                    HandleException(e, g_Globals._hMainWnd);
                }
            }
        }
    }
    const int count = (int)args.size();
    QueueDesktopLaunch(args, SW_SHOWNORMAL, interval);
    return count;
}
