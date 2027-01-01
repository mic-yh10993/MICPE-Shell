// WinXShell project file (slorelee), distributed with PExplorer under
// LGPL-2.1-or-later; see shell-core/README.md for provenance.
// Modified for MICPE-Shell, distributed under GPL-3.0-or-later.
#include <precomp.h>

#include "../resource.h" /* IDI_EXPLORER */
#include "fileexplorer.h"

// MICPE-Shell: dwmapi.dll is not guaranteed in System32 when DWM is off in
// the target PE, so DwmGetWindowAttribute is resolved dynamically instead of
// linking Dwmapi.lib. Missing DLL or export => treated as "DWM not enabled".
typedef HRESULT (WINAPI *PFN_DwmGetWindowAttribute)(HWND, DWORD, PVOID, DWORD);
#ifndef DWMWA_NCRENDERING_ENABLED
#define DWMWA_NCRENDERING_ENABLED 1
#endif
static BOOL MicpeDwmNcRenderingEnabled(HWND hwnd)
{
    static PFN_DwmGetWindowAttribute s_pfn = NULL;
    static BOOL s_tried = FALSE;
    if (!s_tried) {
        s_tried = TRUE;
        HMODULE hDwm = LoadLibrary(TEXT("dwmapi.dll"));
        if (hDwm)
            s_pfn = (PFN_DwmGetWindowAttribute)GetProcAddress(hDwm, "DwmGetWindowAttribute");
    }
    if (!s_pfn)
        return FALSE;
    BOOL enabled = FALSE;
    if (FAILED(s_pfn(hwnd, DWMWA_NCRENDERING_ENABLED, &enabled, sizeof(BOOL))))
        return FALSE;
    return enabled;
}

#define CLSID_MyComputerName     TEXT("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")
#define CLSID_RecycleBinName     TEXT("::{645FF040-5081-101B-9F08-00AA002F954E}")
#define CLSID_UsersFilesName     TEXT("::{59031A47-3F72-44A7-89C5-5595FE6B30EE}")
#define CLSID_MyDocumentsName    TEXT("::"STR_MYDOCS_CLSID)
//"{450D8FBA-AD25-11D0-98A8-0800361B1103}"

#define DEF_GUID(name, l, w1, w2, b1, b2, b3, b4, b5, b6, b7, b8) \
        EXTERN_C const GUID DECLSPEC_SELECTANY name \
                = { l, w1, w2, { b1, b2,  b3,  b4,  b5,  b6,  b7,  b8 } }

DEF_GUID(CLSID_UsersFiles, 0x59031a47, 0x3f72, 0x44a7, 0x89, 0xc5, 0x55, 0x95, 0xfe, 0x6b, 0x30, 0xee);//59031A47-3F72-44A7-89c5-5595fe6b30ee
DEF_GUID(CLSID_MyDocuments, 0x450d8fba, 0xad25, 0x11d0, 0x98, 0xa8, 0x08, 0x95, 0x00, 0x36, 0x1b, 0x03);//450d8fba-ad25-11d0-98a8-0800361b1103

//#include "../utility/window.h"

/*
#ifndef _WIN64
typedef BOOL(WINAPI *LPFN_ISWOW64PROCESS) (HANDLE, PBOOL);
LPFN_ISWOW64PROCESS fnIsWow64Process;
BOOL IsWow64()
{
    BOOL bIsWow64 = FALSE;

    //IsWow64Process is not available on all supported versions of Windows.
    //Use GetModuleHandle to get a handle to the DLL that contains the function
    //and GetProcAddress to get a pointer to the function if available.

    fnIsWow64Process = (LPFN_ISWOW64PROCESS)GetProcAddress(
        GetModuleHandle(TEXT("kernel32")), "IsWow64Process");

    if (NULL != fnIsWow64Process) {
        if (!fnIsWow64Process(GetCurrentProcess(), &bIsWow64)) {
            //handle error
        }
    }
    return bIsWow64;
}
#endif
*/

HHOOK FileExplorerWindow::HookHandle = NULL;
int FileExplorerWindow::s_windowCount = 0;

FileExplorerWindow::FileExplorerWindow(HWND hwnd)
    : super(hwnd),
      _pShellView(NULL),
      _pFolder(NULL),
      _pidl(NULL),
      _hView(NULL),
      _hBack(NULL),
      _hForward(NULL),
      _hUp(NULL),
      _hAddress(NULL)
{
    ++s_windowCount;
}

FileExplorerWindow::~FileExplorerWindow()
{
    DestroyView();
    if (_pidl) {
        ILFree(_pidl);
        _pidl = NULL;
    }
    for (size_t i = 0; i < _back.size(); ++i)
        ILFree(_back[i]);
    for (size_t i = 0; i < _forward.size(); ++i)
        ILFree(_forward[i]);
    _back.clear();
    _forward.clear();

    // don't exit desktop when closing file manager window; in a separate
    // file-window process, quit only when the last file window closes
    if (!g_Globals._desktop_mode && --s_windowCount <= 0) {
        ReleaseHook();
        PostQuitMessage(0);
    }
}

void FileExplorerWindow::ReleaseHook()
{
    if (HookHandle) {
        UnhookWindowsHookEx(HookHandle);
        HookHandle = NULL;
    }
}

#define WM_OPENDIALOG (WM_USER+1)
#define WM_CUSTOMDIALOG (WM_USER+2)


// ---------------------------------------------------------------------------
// MICPE-Shell v0.5.1: open-chain diagnostics + path/PIDL helpers (Plan B)
// ---------------------------------------------------------------------------

#define WM_OPENFOLDER (WM_USER + 3)
#define FE_TOOLBAR_HEIGHT 36
#define IDC_FE_BACK 1001
#define IDC_FE_FORWARD 1002
#define IDC_FE_UP 1003
#define IDC_FE_ADDRESS 1004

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

static String MicpePidlName(LPCITEMIDLIST pidl, SIGDN kind)
{
    if (!pidl)
        return String();
    PWSTR name = NULL;
    HRESULT hr = SHGetNameFromIDList(pidl, kind, &name);
    if (FAILED(hr) || !name)
        return String();
    String out(name);
    CoTaskMemFree(name);
    return out;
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

// One-shot R1 availability probe: records whether the system file dialog
// can even be created in this image, so PE evidence separates "R1 dead"
// from "Plan B dead" without another test round.
static void MicpeProbeR1Once()
{
    static BOOL probed = FALSE;
    if (probed)
        return;
    probed = TRUE;
    IFileOpenDialog *pDlg = NULL;
    HRESULT hr = CoCreateInstance(CLSID_FileOpenDialog, NULL, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&pDlg));
    MicpeOpenLog(TEXT("R1 probe CoCreateInstance(CLSID_FileOpenDialog) hr=0x%08X"), (unsigned)hr);
    if (pDlg)
        pDlg->Release();
}

HWND FileExplorerWindow::Create()
{
    static IconWindowClass wcFileExplorer(FILEEXPLORERWINDOWCLASSNAME, IDI_EXPLORER);
    RECT work = {0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)};
    SystemParametersInfo(SPI_GETWORKAREA, 0, &work, 0);
    int w = 1024;
    int h = 640;
    if (w > work.right - work.left)
        w = work.right - work.left;
    if (h > work.bottom - work.top)
        h = work.bottom - work.top;
    int x = work.left + ((work.right - work.left) - w) / 2;
    int y = work.top + ((work.bottom - work.top) - h) / 2;
    HWND hFrame = Window::Create(WINDOW_CREATOR(FileExplorerWindow), 0,
        wcFileExplorer, TEXT("\u6587\u4ef6\u8d44\u6e90\u7ba1\u7406\u5668"),
        WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN,
        x, y, w, h, 0);
    return hFrame;
}

#define FILEEXPLORER_MAGICID 0x5758534d //'W', 'X', 'S', 'M' shell mark
static int isFileExplorerWindow(HWND hwnd)
{
    LONG_PTR mark = GetWindowLongPtr(hwnd, GWLP_USERDATA);
    if (mark == FILEEXPLORER_MAGICID) return 1;
    return 0;
}

#define MINBUTTON_CLICKED MAKELONG(HTMINBUTTON, WM_LBUTTONDOWN)
#define MINBUTTON_MOUSEMOVED MAKELONG(HTMINBUTTON, WM_MOUSEMOVE)

LRESULT WINAPI MinButtonHooker(int code, WPARAM wParam, LPARAM lParam)
{
    static int seq = 0;
    if (code == HC_ACTION) {
        CWPSTRUCT *pData = (CWPSTRUCT*)lParam;
        if (pData->message == WM_SETCURSOR) {
            if (pData->lParam == MINBUTTON_CLICKED) {
                if (isFileExplorerWindow(pData->hwnd)) {
                    LOG(TEXT("MINBUTTON_DOWN"));
                    seq = 1;
                }
            } else if (seq == 2 && HIWORD(pData->lParam) == WM_MOUSEMOVE) {
                seq = 0;
                if (LOWORD(pData->lParam) == HTMINBUTTON) {
                    LOG(TEXT("MINBUTTON_UP"));
                    ShowWindow(pData->hwnd, SW_SHOWMINNOACTIVE);
                }
            }
        } else if (seq == 1 && pData->message == WM_CAPTURECHANGED) {
            seq = 2;
        }
    }
    return CallNextHookEx(NULL, code, wParam, lParam);
}

// MICPE-Shell v0.6.0 layering (user decision 2026-12-14: "winxshell
// base, winrust shell"): the Rust file window (MICPE-Explorer.exe) is
// the primary shell surface; the core IShellView host window
// below is the fallback when the Rust window cannot start. Protocol:
// --pidl-hex (exact PIDL) or --path, plus a named ready event the
// Rust window signals once its first view window exists.
//
// 503 field fix: the old handshake waited a flat 5 s for ready and
// killed the Rust process on timeout. Ready used to be signalled
// only after the whole first navigation finished (This PC drive
// enumeration inside DefView CreateViewWindow, notify/watcher/
// status tail included), so a slow-but-healthy first navigation in
// VMware PE intermittently blew the 5 s budget and the user got
// the classic host window (Win7 caption, back/forward/up buttons)
// even though the Rust window was fine. Now: ready fires as soon
// as the first view window is created, the core polls for up to
// 20 s, and a timeout with the Rust window already on screen keeps
// that window instead of killing it and falling back. Every actual
// fallback logs one reason-coded line:
//   explorer-fallback reason=<code> ... FALLBACK
// codes: disabled | exe-missing | event-create-failed |
// createprocess-failed | exited | wait-failed | timeout-no-window.
// MICPE_EXPLORER_DISABLE=1 skips the Rust window (debug/CI).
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

static BOOL MicpeLaunchRustExplorer(LPCTSTR path)
{
    TCHAR env[8] = {0};
    if (GetEnvironmentVariable(TEXT("MICPE_EXPLORER_DISABLE"), env, COUNTOF(env)) && env[0] == TEXT('1')) {
        MicpeOpenLog(TEXT("explorer-fallback reason=disabled target=%s; FALLBACK to host window"), path);
        return FALSE;
    }
    TCHAR exeDir[MAX_PATH] = {0};
    GetModuleFileName(NULL, exeDir, MAX_PATH);
    PathRemoveFileSpec(exeDir);
    String rustExe = String(exeDir) + TEXT("\\MICPE-Explorer.exe");
    if (!PathFileExists(rustExe.c_str())) {
        MicpeOpenLog(TEXT("explorer-fallback reason=exe-missing exe=%s target=%s; FALLBACK to host window"),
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
        MicpeOpenLog(TEXT("explorer-fallback reason=event-create-failed err=%lu target=%s; FALLBACK to host window"),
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
    BOOL ok = CreateProcess(NULL, cmdBuf.data(), NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi);
    if (!ok) {
        MicpeOpenLog(TEXT("explorer-fallback reason=createprocess-failed err=%lu target=%s; FALLBACK to host window"),
                     (unsigned long)GetLastError(), path);
        CloseHandle(hEvent);
        if (pidl) ILFree(pidl);
        return FALSE;
    }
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
            MicpeOpenLog(TEXT("explorer-fallback reason=exited pid=%lu exit=%lu elapsed_ms=%lu target=%s; FALLBACK to host window"),
                         (unsigned long)pi.dwProcessId, (unsigned long)exitCode,
                         (unsigned long)elapsed, path);
            break;
        }
        if (wr == WAIT_FAILED) {
            MicpeOpenLog(TEXT("explorer-fallback reason=wait-failed pid=%lu err=%lu elapsed_ms=%lu target=%s; FALLBACK to host window"),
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
                // Killing it here is exactly the 503 classic-window
                // symptom, and the host window would re-run the
                // same enumeration. Keep the Rust window.
                MicpeOpenLog(TEXT("rust-explorer ready-timeout window-present pid=%lu elapsed_ms=%lu target=%s; keeping Rust window, no fallback"),
                             (unsigned long)pi.dwProcessId, (unsigned long)elapsed, path);
                ready = TRUE;
            } else {
                MicpeOpenLog(TEXT("explorer-fallback reason=timeout-no-window pid=%lu elapsed_ms=%lu target=%s; FALLBACK to host window"),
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
    // v0.6.0: Rust shell window first, core host window as fallback.
    if (MicpeLaunchRustExplorer(path.c_str())) {
        HWND rustWnd = FindWindow(TEXT("MicpeExplorerWindowClass"), NULL);
        return rustWnd ? rustWnd : (HWND)(INT_PTR)1;
    }
    HWND hFrame = Create();
    BOOL dwmEnabled = FALSE;

    BOOL minbutton_hook = JCFG2_DEF("JS_FILEEXPLORER", "minbutton_hook", false).ToBool();

    dwmEnabled = MicpeDwmNcRenderingEnabled(hFrame);
    if (!minbutton_hook && dwmEnabled) {
        TCHAR sysPathBuff[MAX_PATH] = { 0 };
        GetWindowsDirectory(sysPathBuff, MAX_PATH);
        String dwmPath = sysPathBuff;
        LOG(TEXT("dwmEnabled:TRUE"));
#ifdef _WIN64
        dwmPath.append(_T("\\System32\\dwm.exe"));
#else
        dwmPath.append(_T("\\SysNative\\dwm.exe"));
#endif
        if (!PathFileExists(dwmPath)) {
            LOG(TEXT("!FileExists(dwm.exe) => dwmEnabled:FALSE"));
            dwmEnabled = FALSE;
        }
    }

    //fix issue that can't minimize window when clicking minimizebox if dwm is enabled.
    if (FileExplorerWindow::HookHandle == NULL && (minbutton_hook || dwmEnabled)) {
        LOG(TEXT("MinButtonHooker:ON"));
        HookHandle = SetWindowsHookEx(WH_CALLWNDPROC,
            (HOOKPROC)MinButtonHooker, (HINSTANCE)NULL, (DWORD)GetCurrentThreadId());
    }

    if (!hFrame) {
        MicpeOpenLog(TEXT("FileExplorerWindow::Create: frame creation failed, path=%s"), path.c_str());
        return NULL;
    }
    String *dirpath = new String(path);
    PostMessage(hFrame, WM_OPENFOLDER, (WPARAM)hFrame, (LPARAM)dirpath);
    return hFrame;
}

LRESULT FileExplorerWindow::Init(LPCREATESTRUCT pcs)
{
    if (super::Init(pcs))
        return 1;

    HFONT font = (HFONT)GetStockObject(DEFAULT_GUI_FONT);
    _hBack = CreateWindowEx(0, TEXT("BUTTON"), TEXT("\u540e\u9000"),
        WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON,
        0, 0, 0, 0, _hwnd, (HMENU)(INT_PTR)IDC_FE_BACK, g_Globals._hInstance, NULL);
    _hForward = CreateWindowEx(0, TEXT("BUTTON"), TEXT("\u524d\u8fdb"),
        WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON,
        0, 0, 0, 0, _hwnd, (HMENU)(INT_PTR)IDC_FE_FORWARD, g_Globals._hInstance, NULL);
    _hUp = CreateWindowEx(0, TEXT("BUTTON"), TEXT("\u4e0a\u4e00\u7ea7"),
        WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON,
        0, 0, 0, 0, _hwnd, (HMENU)(INT_PTR)IDC_FE_UP, g_Globals._hInstance, NULL);
    _hAddress = CreateWindowEx(WS_EX_CLIENTEDGE, TEXT("STATIC"), TEXT(""),
        WS_CHILD | WS_VISIBLE | SS_LEFT | SS_CENTERIMAGE | SS_PATHELLIPSIS,
        0, 0, 0, 0, _hwnd, (HMENU)(INT_PTR)IDC_FE_ADDRESS, g_Globals._hInstance, NULL);
    HWND ctrls[4] = {_hBack, _hForward, _hUp, _hAddress};
    for (int i = 0; i < 4; ++i)
        if (ctrls[i])
            SendMessage(ctrls[i], WM_SETFONT, (WPARAM)font, TRUE);
    LayoutView();
    UpdateChrome();
    return 0;
}

RECT FileExplorerWindow::ViewRect() const
{
    RECT rc;
    GetClientRect(_hwnd, &rc);
    rc.top += FE_TOOLBAR_HEIGHT;
    if (rc.bottom < rc.top)
        rc.bottom = rc.top;
    return rc;
}

void FileExplorerWindow::LayoutView()
{
    RECT rc;
    GetClientRect(_hwnd, &rc);
    int bw = 64;
    int bh = 28;
    int y = (FE_TOOLBAR_HEIGHT - bh) / 2;
    if (_hBack)
        MoveWindow(_hBack, 8, y, bw, bh, TRUE);
    if (_hForward)
        MoveWindow(_hForward, 8 + bw + 6, y, bw, bh, TRUE);
    if (_hUp)
        MoveWindow(_hUp, 8 + (bw + 6) * 2, y, bw, bh, TRUE);
    if (_hAddress) {
        int ax = 8 + (bw + 6) * 3 + 4;
        MoveWindow(_hAddress, ax, y, rc.right - ax - 8, bh, TRUE);
    }
    if (_hView) {
        RECT vr = ViewRect();
        MoveWindow(_hView, vr.left, vr.top, vr.right - vr.left, vr.bottom - vr.top, TRUE);
    }
}

void FileExplorerWindow::UpdateChrome()
{
    if (_hBack)
        EnableWindow(_hBack, !_back.empty());
    if (_hForward)
        EnableWindow(_hForward, !_forward.empty());
    if (_hUp)
        EnableWindow(_hUp, _pidl != NULL && _pidl->mkid.cb != 0);
    if (!_pidl)
        return;
    String title = MicpePidlName(_pidl, SIGDN_NORMALDISPLAY);
    if (!title.empty())
        SetWindowText(_hwnd, title.c_str());
    if (_hAddress) {
        String addr = MicpePidlName(_pidl, SIGDN_DESKTOPABSOLUTEPARSING);
        // namespace roots parse as ::{CLSID}; show the friendly name there
        if (addr.empty() || addr.compare(0, 3, TEXT("::{")) == 0)
            addr = title;
        SetWindowText(_hAddress, addr.c_str());
    }
}

void FileExplorerWindow::DestroyView()
{
    if (_pShellView) {
        _pShellView->DestroyViewWindow();
        _pShellView->Release();
        _pShellView = NULL;
    }
    _hView = NULL;
    if (_pFolder) {
        _pFolder->Release();
        _pFolder = NULL;
    }
}

static BOOL MicpeIsMyComputerPidl(LPCITEMIDLIST pidl)
{
    String parsing = MicpePidlName(pidl, SIGDN_DESKTOPABSOLUTEPARSING);
    return _tcsicmp(parsing.c_str(), CLSID_MyComputerName) == 0;
}

HRESULT FileExplorerWindow::NavigateToPidl(LPCITEMIDLIST pidl, BOOL pushHistory)
{
    if (!pidl)
        return E_INVALIDARG;
    MicpeOpenLog(TEXT("NavigateToPidl: %s"), MicpePidlName(pidl, SIGDN_DESKTOPABSOLUTEPARSING).c_str());

    IShellFolder *folder = NULL;
    HRESULT hr;
    if (pidl->mkid.cb == 0)
        hr = SHGetDesktopFolder(&folder);
    else
        hr = SHBindToObject(NULL, pidl, NULL, IID_IShellFolder, (void **)&folder);
    MicpeOpenLog(TEXT("SHBindToObject hr=0x%08X"), (unsigned)hr);
    if (FAILED(hr) || !folder)
        return FAILED(hr) ? hr : E_FAIL;

    IShellView *view = NULL;
    hr = folder->CreateViewObject(_hwnd, IID_IShellView, (void **)&view);
    MicpeOpenLog(TEXT("CreateViewObject hr=0x%08X"), (unsigned)hr);
    if (FAILED(hr) || !view) {
        folder->Release();
        return FAILED(hr) ? hr : E_FAIL;
    }

    FOLDERSETTINGS fs;
    fs.ViewMode = MicpeIsMyComputerPidl(pidl) ? FVM_ICON : FVM_DETAILS;
    fs.fFlags = FWF_SHOWSELALWAYS | FWF_AUTOARRANGE;
    RECT rc = ViewRect();
    HWND hView = NULL;
    hr = view->CreateViewWindow(_pShellView, &fs, this, &rc, &hView);
    MicpeOpenLog(TEXT("CreateViewWindow hr=0x%08X hwnd=%p"), (unsigned)hr, (void *)hView);
    if (FAILED(hr) || !hView) {
        view->Release();
        folder->Release();
        return FAILED(hr) ? hr : E_FAIL;
    }

    // swap in the new view, then destroy the previous one
    IShellView *oldView = _pShellView;
    IShellFolder *oldFolder = _pFolder;
    _pShellView = view;
    _pFolder = folder;
    _hView = hView;
    if (oldView) {
        oldView->DestroyViewWindow();
        oldView->Release();
    }
    if (oldFolder)
        oldFolder->Release();

    if (pushHistory && _pidl) {
        _back.push_back(ILClone(_pidl));
        for (size_t i = 0; i < _forward.size(); ++i)
            ILFree(_forward[i]);
        _forward.clear();
    }
    if (_pidl)
        ILFree(_pidl);
    _pidl = ILClone(pidl);

    view->UIActivate(SVUIA_ACTIVATE_FOCUS);
    LayoutView();
    UpdateChrome();
    MicpeOpenLog(TEXT("NAVIGATE OK"));
    return S_OK;
}

HRESULT FileExplorerWindow::NavigateToPath(LPCTSTR path)
{
    MicpeOpenLog(TEXT("NavigateToPath: %s"), path ? path : TEXT("(null)"));
    MicpeProbeR1Once();

    LPITEMIDLIST pidl = NULL;
    HRESULT hr = MicpePidlFromPath(path, &pidl);
    if (SUCCEEDED(hr) && pidl) {
        hr = NavigateToPidl(pidl, TRUE);
        ILFree(pidl);
        if (SUCCEEDED(hr))
            return S_OK;
    }
    MicpeOpenLog(TEXT("Plan B failed hr=0x%08X, falling back to R1 file dialog"), (unsigned)hr);

    HRESULT hrR1 = OpenDialog(_hwnd, String(path));
    if (SUCCEEDED(hrR1) || hrR1 == HRESULT_FROM_WIN32(ERROR_CANCELLED)) {
        PostMessage(_hwnd, WM_CLOSE, 0, 0);
        return S_OK;
    }
    MicpeOpenLog(TEXT("R1 fallback failed hr=0x%08X"), (unsigned)hrR1);
    FmtString msg(TEXT("\u65e0\u6cd5\u6253\u5f00\u6587\u4ef6\u5939\uff1a%s\n\u9519\u8bef\uff1a0x%08X\n\u8bca\u65ad\u65e5\u5fd7\uff1a%s"),
                  path ? path : TEXT(""), (unsigned)hr, MicpeOpenLogPath().c_str());
    MessageBox(_hwnd, msg.c_str(), TEXT("MICPE-Shell"), MB_OK | MB_ICONERROR);
    PostMessage(_hwnd, WM_CLOSE, 0, 0);
    return hr;
}

HRESULT FileExplorerWindow::GoBack()
{
    if (_back.empty())
        return E_FAIL;
    LPITEMIDLIST target = _back.back();
    _back.pop_back();
    if (_pidl)
        _forward.push_back(ILClone(_pidl));
    HRESULT hr = NavigateToPidl(target, FALSE);
    ILFree(target);
    return hr;
}

HRESULT FileExplorerWindow::GoForward()
{
    if (_forward.empty())
        return E_FAIL;
    LPITEMIDLIST target = _forward.back();
    _forward.pop_back();
    if (_pidl)
        _back.push_back(ILClone(_pidl));
    HRESULT hr = NavigateToPidl(target, FALSE);
    ILFree(target);
    return hr;
}

HRESULT FileExplorerWindow::GoUp()
{
    if (!_pidl)
        return E_FAIL;
    LPITEMIDLIST parent = ILClone(_pidl);
    if (!parent)
        return E_OUTOFMEMORY;
    if (!ILRemoveLastID(parent)) {
        ILFree(parent);
        return E_FAIL;
    }
    HRESULT hr = NavigateToPidl(parent, TRUE);
    ILFree(parent);
    return hr;
}

HRESULT FileExplorerWindow::BrowseObject(LPCITEMIDLIST pidl, UINT wFlags)
{
    MicpeOpenLog(TEXT("BrowseObject flags=0x%X pidl=%s"), wFlags,
                 pidl ? MicpePidlName(pidl, SIGDN_DESKTOPABSOLUTEPARSING).c_str() : TEXT("(null)"));
    if (wFlags & SBSP_NAVIGATEBACK)
        return GoBack();
    if (wFlags & SBSP_NAVIGATEFORWARD)
        return GoForward();
    if (wFlags & SBSP_PARENT)
        return GoUp();
    if (!pidl)
        return E_INVALIDARG;
    if (wFlags & SBSP_NEWBROWSER) {
        String parsing = MicpePidlName(pidl, SIGDN_DESKTOPABSOLUTEPARSING);
        if (!parsing.empty()) {
            FileExplorerWindow::Create(NULL, parsing);
            return S_OK;
        }
        return E_FAIL;
    }
    if ((wFlags & SBSP_RELATIVE) && _pidl) {
        LPITEMIDLIST abs = ILCombine(_pidl, pidl);
        if (!abs)
            return E_OUTOFMEMORY;
        HRESULT hr = NavigateToPidl(abs, TRUE);
        ILFree(abs);
        return hr;
    }
    return NavigateToPidl(pidl, TRUE);
}

HRESULT FileExplorerWindow::OnDefaultCommand(LPIDA pida)
{
    if (!pida)
        return E_INVALIDARG;
    LPCITEMIDLIST parentPidl = (LPCITEMIDLIST)((LPBYTE)pida + pida->aoffset[0]);
    ShellFolder parent(parentPidl);
    BOOL handled = FALSE;
    for (UINT i = 1; i <= pida->cidl; ++i) {
        LPCITEMIDLIST child = (LPCITEMIDLIST)((LPBYTE)pida + pida->aoffset[i]);
        SFGAOF attribs = SFGAO_FOLDER;
        HRESULT hr = parent->GetAttributesOf(1, &child, &attribs);
        LPITEMIDLIST abs = ILCombine(parentPidl, child);
        if (!abs)
            continue;
        if (SUCCEEDED(hr) && (attribs & SFGAO_FOLDER)) {
            hr = NavigateToPidl(abs, TRUE);
            MicpeOpenLog(TEXT("OnDefaultCommand folder hr=0x%08X"), (unsigned)hr);
            handled = TRUE;
            ILFree(abs);
            break; // one folder navigation per default command
        }
        SHELLEXECUTEINFO sei = {0};
        sei.cbSize = sizeof(sei);
        sei.fMask = SEE_MASK_IDLIST | SEE_MASK_INVOKEIDLIST;
        sei.hwnd = _hwnd;
        sei.lpIDList = abs;
        sei.nShow = SW_SHOWNORMAL;
        BOOL ok = ShellExecuteEx(&sei);
        MicpeOpenLog(TEXT("OnDefaultCommand file ShellExecuteEx ok=%d err=%lu"), ok ? 1 : 0, ok ? 0UL : GetLastError());
        handled = TRUE;
        ILFree(abs);
    }
    return handled ? S_OK : E_NOTIMPL;
}

int FileExplorerWindow::Command(int id, int code)
{
    switch (id) {
    case IDC_FE_BACK:
        GoBack();
        return 0;
    case IDC_FE_FORWARD:
        GoForward();
        return 0;
    case IDC_FE_UP:
        GoUp();
        return 0;
    }
    return super::Command(id, code);
}

LRESULT FileExplorerWindow::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    if (nmsg == WM_OPENFOLDER) {
        String *path = (String *)lparam;
        NavigateToPath(path->c_str());
        delete path;
        return S_OK;
    } else if (nmsg == WM_SIZE) {
        LayoutView();
        return 0;
    } else if (nmsg == WM_DESTROY) {
        DestroyView();
        return super::WndProc(nmsg, wparam, lparam);
    } else if (nmsg == WM_SETTINGCHANGE) {
        HandleEnvChangeBroadcast(lparam);
    } else if (nmsg == PM_TRANSLATE_MSG) {
        LPMSG lpmsg = (LPMSG)lparam;
        HWND hwnd = lpmsg->hwnd;
        while (hwnd) {
            if (hwnd == _hwnd)
                break;
            hwnd = GetParent(hwnd);
        }
        if (hwnd) {
            if ((lpmsg->message == WM_SYSKEYDOWN || lpmsg->message == WM_KEYDOWN) &&
                (GetKeyState(VK_MENU) & 0x8000)) {
                if (lpmsg->wParam == VK_LEFT) {
                    GoBack();
                    return true;
                }
                if (lpmsg->wParam == VK_RIGHT) {
                    GoForward();
                    return true;
                }
                if (lpmsg->wParam == VK_UP) {
                    GoUp();
                    return true;
                }
            }
            if (_pShellView)
                return _pShellView->TranslateAccelerator(lpmsg) == S_OK;
        }
        return false;
    }
    return super::WndProc(nmsg, wparam, lparam);
}


HRESULT FileExplorerWindow::OpenDialog(HWND hwnd, String path)
{
    HRESULT hr;
    IFileOpenDialog *pDlg = NULL;
    COMDLG_FILTERSPEC aFileTypes[] = {
        { L"All files", L"*.*" }
    };
    (void)aFileTypes;
    // Create the file-open dialog COM object.
    hr = CoCreateInstance(CLSID_FileOpenDialog,
        NULL,
        CLSCTX_INPROC_SERVER,
        IID_PPV_ARGS(&pDlg));
    MicpeOpenLog(TEXT("R1 CoCreateInstance(CLSID_FileOpenDialog) hr=0x%08X"), (unsigned)hr);

    if (FAILED(hr))
        return hr;

    // Set the dialog's caption text and the available file types.
    // NOTE: Error handling omitted here for clarity.
    //pDlg->SetFileTypes(_countof(aFileTypes), aFileTypes);
    pDlg->SetTitle(path.c_str());
    pDlg->SetOptions(FOS_NOVALIDATE | FOS_ALLNONSTORAGEITEMS | FOS_ALLOWMULTISELECT | FOS_NODEREFERENCELINKS);

    IShellItem *psi = NULL;
    //LPITEMIDLIST pidlControlPanel;
    //SHGetSpecialFolderLocation(NULL, CSIDL_CONTROLS, &pidlControlPanel);
    //hr = SHCreateItemFromIDList(pidlControlPanel, IID_PPV_ARGS(&psi));
    //hr = SHCreateItemInKnownFolder(CLSID_ControlPanel, 0, NULL, IID_PPV_ARGS(&psi));
    hr = SHCreateItemFromParsingName(path.c_str(), NULL, IID_PPV_ARGS(&psi));
    MicpeOpenLog(TEXT("R1 SHCreateItemFromParsingName hr=0x%08X"), (unsigned)hr);
    if (SUCCEEDED(hr)) {
        pDlg->SetFolder(psi);
        psi->Release();
    }

    // Create an event handling object, and hook it up to the dialog.
    IFileDialogEvents *pfde = NULL;
    hr = CFileDialogEventHandler_CreateInstance(IID_PPV_ARGS(&pfde));
    if (FAILED(hr)) goto end;
    DWORD dwCookie = -1;
    hr = pDlg->Advise(pfde, &dwCookie);
    MicpeOpenLog(TEXT("R1 Advise hr=0x%08X"), (unsigned)hr);
    if (FAILED(hr)) goto end;
    //PostMessage(hwnd, WM_CUSTOMDIALOG, (WPARAM)pDlg, (LPARAM)0);
    // Show the dialog.
    hr = pDlg->Show(hwnd);
    MicpeOpenLog(TEXT("R1 Show hr=0x%08X"), (unsigned)hr);

    // Unhook the event handler
    if (dwCookie != -1) pDlg->Unadvise(dwCookie);
end:
    if (pfde)
        pfde->Release();
    pDlg->Release();
    return hr;
}

static int CustomFileDialog(IFileOpenDialog *pfd)
{
    IOleWindow *pWindow = NULL;
    HRESULT hr = pfd->QueryInterface(IID_PPV_ARGS(&pWindow));

    if (FAILED(hr)) return -1;
    HWND hwndDialog;
    hr = pWindow->GetWindow(&hwndDialog);
    if (FAILED(hr)) return 0;
    pWindow->Release();

    // Disable non-client area rendering on the window.
    //DWMNCRENDERINGPOLICY ncrp = DWMNCRP_DISABLED;
    //DwmSetWindowAttribute(hwndDialog, DWMWA_NCRENDERING_POLICY, &ncrp, sizeof(ncrp));

    LONG lStyle = 0;
    lStyle = GetWindowLong(hwndDialog, GWL_EXSTYLE);
    SetWindowExStyle(hwndDialog, lStyle & ~WS_EX_DLGMODALFRAME & ~WS_EX_CONTROLPARENT |
        WS_EX_OVERLAPPEDWINDOW | WS_EX_APPWINDOW);
    lStyle = GetWindowStyle(hwndDialog);
    SetWindowStyle(hwndDialog, lStyle | WS_OVERLAPPEDWINDOW);
    // Set magic id for MinButtonHooker() function
    SetWindowLongPtr(hwndDialog, GWLP_USERDATA, FILEEXPLORER_MAGICID);

    //_log_(FmtString(TEXT("0x%x"), lStyle | ~WS_EX_DLGMODALFRAME | ~WS_EX_CONTROLPARENT));
    //SetWindowExStyle(hwndDialog, 0x110 | WS_EX_APPWINDOW);
    RECT rc;
    GetWindowRect(hwndDialog, &rc);
    SetWindowPos(hwndDialog, HWND_NOTOPMOST, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, SWP_DRAWFRAME);

    static int height = JCFG2_DEF("JS_FILEEXPLORER", "padding-bottom", 20).ToInt();
    if (height == 0) return 1;

    /* hide filename label */
    HWND item = GetDlgItem(hwndDialog, 0x442);
    ShowWindow(item, SW_HIDE);

    /* hide filename combox */
    item = GetDlgItem(hwndDialog, 0x47C);
    ShowWindow(item, SW_HIDE);

    /* hide filename filter combox */
    item = GetDlgItem(hwndDialog, 0x470);
    ShowWindow(item, SW_HIDE);

    /* hide OK button */
    item = GetDlgItem(hwndDialog, 1);
    ShowWindow(item, SW_HIDE);
    GetWindowRect(item, &rc);

    /* move OK button to adjust the listview height */
    MoveWindow(item, rc.left, ((rc.bottom - rc.top) * 15 - height), rc.right - rc.left, rc.bottom - rc.top, FALSE);

    /* hide Cancel button */
    item = GetDlgItem(hwndDialog, 2);
    ShowWindow(item, SW_HIDE);

    return 1;
}


extern std::wstring s2w(const std::string& str, UINT cp = CP_ACP);
extern std::string w2s(const std::wstring& wstr);
extern std::string w2s(const wchar_t *wstr);

#ifndef LOGA
extern void _logA_(LPCSTR txt);

#define LOGA(txt) _logA_(txt)
#endif

IFACEMETHODIMP CFileDialogEventHandler::OnFolderChanging(IFileDialog *pDlg, IShellItem *pItem)
{
    LPOLESTR pwsz = NULL;
    HRESULT hr = pItem->GetDisplayName(SIGDN_PARENTRELATIVEFORUI, &pwsz);
    if (SUCCEEDED(hr)) {
        LOGA(w2s(pwsz).c_str());
        CoTaskMemFree(pwsz);
        pwsz = NULL;
    }

    hr = pItem->GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING, &pwsz);
    if (SUCCEEDED(hr)) {
       string abspath = w2s(pwsz);
       const char *ptr = abspath.c_str();
        LOGA(ptr);
        if (strcmp(ptr, "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\::{21EC2020-3AEA-1069-A2DD-08002B30309D}") == 0 ||
            strcmp(ptr, "::{26EE0668-A00A-44D7-9371-BEB064C98683}") == 0) {
            launch_file(g_Globals._hwndDesktop, TEXT("control.exe"));
        }
        CoTaskMemFree(pwsz);
    }
    return S_OK; 
}

IFACEMETHODIMP CFileDialogEventHandler::OnFolderChange(IFileDialog *pDlg)
{
    if (!m_DialogInited) {
        CustomFileDialog((IFileOpenDialog *)pDlg);
        m_DialogInited = TRUE;
    }
    IShellItem *pItem = NULL;
    HRESULT hr = pDlg->GetFolder(&pItem);
    if (FAILED(hr)) return S_OK;
    LPOLESTR pwsz = NULL;
    hr = pItem->GetDisplayName(SIGDN_NORMALDISPLAY, &pwsz);
    pItem->Release();
    if (FAILED(hr)) return S_OK;
    pDlg->SetTitle(pwsz);
    CoTaskMemFree(pwsz);
    return S_OK;
}

IFACEMETHODIMP CFileDialogEventHandler::OnFileOk(IFileDialog *pDlg)
{
    TCHAR path[MAX_PATH] = {0};
    IShellItem *pItem = NULL;
    HRESULT hr = pDlg->GetCurrentSelection(&pItem);
    if (SUCCEEDED(hr)) {
        LPOLESTR pwsz = NULL;
        hr = pItem->GetDisplayName(SIGDN_FILESYSPATH, &pwsz);
        if (SUCCEEDED(hr)) {
            LOG(pwsz);
            //PathCchRemoveFileSpec
            _tcscpy(path, pwsz);
            PathRemoveFileSpec(path);
            SetCurrentDirectory(path);
            launch_file(g_Globals._hwndDesktop, pwsz);
            CoTaskMemFree(pwsz);
        }
        pItem->Release();
    }
    return S_FALSE;
}

//
//   FUNCTION: CFileDialogEventHandler_CreateInstance(REFIID, void**)
//
//   PURPOSE:  CFileDialogEventHandler instance creation helper function.
//
HRESULT CFileDialogEventHandler_CreateInstance(REFIID riid, void **ppv)
{
    *ppv = NULL;
    CFileDialogEventHandler* pFileDialogEventHandler =
        new CFileDialogEventHandler();
    HRESULT hr = pFileDialogEventHandler ? S_OK : E_OUTOFMEMORY;
    if (SUCCEEDED(hr)) {
        hr = pFileDialogEventHandler->QueryInterface(riid, ppv);
        pFileDialogEventHandler->Release();
    }
    return hr;
}

HWND WINAPI MyGetShellWindow()
{
    return 0;
}

/*
    Hook the GetShellWindow() function for forcing this return 0,
    so the SHChangeNotifyRegisterThread() will create a thread for
    dealing with shell change notifification that would autorefresh
    the OpenFileDialg's content when you add, rename, copy or delete
    files/folders.

    hackercode for x86 (5 bytes):
    --------------------------------
    JMP <user function addr> - <hook system function addr> - 5
    --------------------------------

    hackercode for x64 (12 bytes):
    --------------------------------
    mov rax, <user function addr>
    push rax
    ret
    --------------------------------

 */
static void HookGetShellWindow()
{
    static HMODULE hUser32Dll = NULL;
    static BOOL hookAPI = JCFG2_DEF("JS_FILEEXPLORER", "hook_GetShellWindow", true).ToBool();
#ifdef _WIN64
    int shellcode_len = 12;
#else
    int shellcode_len = 5;
#endif
    if (!hookAPI || hUser32Dll) return;
    hUser32Dll = GetModuleHandle(TEXT("USER32"));
    if (!hUser32Dll) return;
    void *pAddr = NULL;
    pAddr = GetProcAddress(hUser32Dll, "GetShellWindow");

    DWORD lpflOldProtect = 0;
    if (!pAddr) return;
    if (VirtualProtect(pAddr, 32, PAGE_EXECUTE_READWRITE, &lpflOldProtect)) {
        if (lpflOldProtect < shellcode_len) return;
#ifdef _WIN64
        BYTE HackCode[12] = { 0x48, 0xb8 };
        HackCode[10] = 0x50;
        HackCode[11] = 0xc3;
        long long dwJmpAddr = (long long)MyGetShellWindow;
        memcpy(&HackCode[2], &dwJmpAddr, 8);
#else
        BYTE HackCode[5] = { 0xe9 };
        DWORD dwJmpAddr = (DWORD)MyGetShellWindow - (DWORD)pAddr - 5;
        memcpy(&HackCode[1], &dwJmpAddr, 4);
#endif
        memcpy(((unsigned char *)pAddr), HackCode, shellcode_len);
    }
    return;
}

/*
_SCNGetWindow
00007FFF7E053608
...
00007FFF7E053643  e8 xx xx xx xx call        _GetDesktop (07FFF7DFBD95Ch)
00007FFF7E053648  48 85 c0       test        rax,rax
00007FFF7E05364B  74             je         _SCNGetWindow+6Ch (07FFF7E053674h)
                  74->EB ---> je->jmp
*/
/*
static void Shell32DllHacker()
{
    static HMODULE hShell32Dll = NULL;
    static BOOL shell32_hacker = JCFG2_DEF("JS_FILEEXPLORER", "shell32_hacker", false).ToBool();
#ifdef _WIN64
    static String strRVAddr = JCFG2_DEF("JS_FILEEXPLORER", "shell32x64_hacker_addr", TEXT("0x0")).ToString();
    static String strCode = JCFG2_DEF("JS_FILEEXPLORER", "shell32x64_hacker_code", TEXT("\u00EB")).ToString();
#else
    static String strRVAddr = JCFG2_DEF("JS_FILEEXPLORER", "shell32x86_hacker_addr", TEXT("0x0")).ToString();
    static String strCode = JCFG2_DEF("JS_FILEEXPLORER", "shell32x86_hacker_code", TEXT("\u00EB")).ToString();
#endif
    if (!shell32_hacker || hShell32Dll) return;
    hShell32Dll = GetModuleHandle(TEXT("SHELL32"));
    if (!hShell32Dll) return;
    void *pAddr = NULL;
    //pAddr = GetProcAddress(hShell32Dll, "SHChangeNotifyRegister");
    int iRVAddr = std::stoi(strRVAddr, 0, 16);
    pAddr = (unsigned char *)hShell32Dll + iRVAddr + 0xC00;
    DWORD lpflOldProtect = 0;
    if (!pAddr) return;
    if (VirtualProtect(pAddr, 16, PAGE_EXECUTE_READWRITE, &lpflOldProtect)) {
        size_t iCodeLen = strCode.length();
        LPCTSTR pCode = strCode.c_str();
        //a little trick for UNICODE
        for (int i = 0;i < iCodeLen;i++) {
            memcpy(((unsigned char *)pAddr) + i, pCode + i, 1);
        }
    }
    return;
}
*/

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

    if (g_Globals._hwndDesktopBar == (HWND)0) {
        HookGetShellWindow();
    }

    // create main window
    FileExplorerWindow::Create(NULL, cmd._path.c_str());
}
#endif

int explorer_open_frame(int cmdShow, LPTSTR lpCmdLine, int mode)
{
    String explorer_path = JCFG2_DEF("JS_FILEEXPLORER", "3rd_filename", TEXT("")).ToString();
    BOOL seperate_mode = JCFG2_DEF("JS_FILEEXPLORER", "seperate_mode", true).ToBool();
    String explorer_open;
    String explorer_parameters;
    if (lpCmdLine == NULL) lpCmdLine = TEXT("");
    explorer_parameters = lpCmdLine;
    if (explorer_path.empty()) {
        if (!g_Globals._desktop_mode || !seperate_mode) {
            explorer_show_frame(cmdShow, lpCmdLine);
            return 1;
        }

        explorer_path = JVAR("JVAR_MODULEPATH").ToString() + TEXT("\\") + JVAR("JVAR_MODULENAME").ToString();

        if (mode == EXPLORER_OPEN_NORMAL) {
            explorer_open = JCFG2_DEF("JS_FILEEXPLORER", "open_arguments", TEXT("%s")).ToString();
        }
        else if (mode == EXPLORER_OPEN_QUICKLAUNCH) {
            explorer_open = JCFG2_DEF("JS_QUICKLAUNCH", "open_arguments", TEXT("")).ToString();
        }
        explorer_parameters = FmtString(explorer_open, lpCmdLine);
        launch_file(g_Globals._hwndDesktop, explorer_path.c_str(), cmdShow, explorer_parameters.c_str());
        return 1;
    }

    if (mode == EXPLORER_OPEN_NORMAL) {
        explorer_open = JCFG2_DEF("JS_FILEEXPLORER", "3rd_open_arguments", TEXT("%s")).ToString();
    }
    else if (mode == EXPLORER_OPEN_QUICKLAUNCH) {
        explorer_open = JCFG2_DEF("JS_QUICKLAUNCH", "3rd_open_arguments", TEXT("")).ToString();
    }

    explorer_parameters = FmtString(explorer_open, lpCmdLine);
    launch_file(g_Globals._hwndDesktop, explorer_path.c_str(), cmdShow, explorer_parameters.c_str());
    return 0;
}

int OpenShellFolders(HWND hwnd, LPIDA pida)
{
    int cnt = 0;

    LPCITEMIDLIST parent_pidl = (LPCITEMIDLIST)((LPBYTE)pida + pida->aoffset[0]);
    ShellFolder parentfolder(parent_pidl);
    LOG(FmtString(TEXT("FileExplorer::OpenShellFolders(): parent_pidl=%s"), (LPCTSTR)FileSysShellPath(parent_pidl)));

    for (int i = pida->cidl; i > 0; --i) {
        LPCITEMIDLIST pidl = (LPCITEMIDLIST)((LPBYTE)pida + pida->aoffset[i]);

        SFGAOF attribs = SFGAO_FOLDER;
        HRESULT hr = parentfolder->GetAttributesOf(1, &pidl, &attribs);

        String explorer_path = JCFG2_DEF("JS_FILEEXPLORER", "3rd_filename", TEXT("%s")).ToString();
        int mutil_open_interval = JCFG2_DEF("JS_FILEEXPLORER", "open_interval", 500).ToInt();
        String explorer_open;
        if (!explorer_path.empty()) {
            explorer_open = JCFG2_DEF("JS_DESKTOP", "3rd_open_arguments", TEXT("%s")).ToString();
        } else {
            explorer_open = JCFG2_DEF("JS_DESKTOP", "open_arguments", TEXT("%s")).ToString();
        }

        if (SUCCEEDED(hr)) {
            if (attribs & SFGAO_FOLDER) {
                try {
                    ShellPath pidl_abs = ShellPath(pidl).create_absolute_pidl(parent_pidl);
                    LOG(FmtString(TEXT("FileExplorer::OpenShellFolders(): pidl_abs=%s"), (LPCTSTR)FileSysShellPath(pidl_abs)));

                    String explorer_parameters;
                    SHDESCRIPTIONID desc = { 0 };
                    SHGetDataFromIDList(parentfolder, pidl, SHGDFIL_DESCRIPTIONID, &desc, sizeof(desc));
                    if (desc.dwDescriptionId == SHDID_ROOT_REGITEM) {
                        /*LPOLESTR strclsid = NULL;
                        StringFromCLSID(desc.clsid, &strclsid);
                        CoTaskMemFree(strclsid);*/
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
                    BOOL seperate_mode = JCFG2_DEF("JS_FILEEXPLORER", "seperate_mode", true).ToBool();
                    if (explorer_path.empty() && seperate_mode) {
                        explorer_path = JVAR("JVAR_MODULEPATH").ToString() + TEXT("\\") + JVAR("JVAR_MODULENAME").ToString();
                    }
                    if (!explorer_path.empty()) {
                        launch_file(g_Globals._hwndDesktop, explorer_path.c_str(), SW_SHOWNORMAL, explorer_parameters.c_str());
                    } else {
                        FileExplorerWindow::Create(hwnd, explorer_parameters);
                        if (i > 1) Sleep(mutil_open_interval);
                    }
                    ++cnt;
                } catch (COMException &e) {
                    HandleException(e, g_Globals._hMainWnd);
                }
            }
        }
    }
    return cnt;
}

