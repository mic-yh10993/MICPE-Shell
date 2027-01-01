/*
 * Copyright 2003, 2004, 2005 Martin Fuchs
 *
 * This library is free software; you can redistribute it and/or
 * modify it under the terms of the GNU Lesser General Public
 * License as published by the Free Software Foundation; either
 * version 2.1 of the License, or (at your option) any later version.
 *
 * This library is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
 * Lesser General Public License for more details.
 *
 * You should have received a copy of the GNU Lesser General Public
 * License along with this library; if not, write to the Free Software
 * Foundation, Inc., 51 Franklin Street, Fifth Floor, Boston, MA  02110-1301  USA
 * Modified for MICPE-Shell, distributed under GPL-3.0-or-later.
 */


//
// Explorer clone
//
// desktop.cpp
//
// Martin Fuchs, 09.08.2003
//


#include <precomp.h>
#include <olectl.h>
#include <strsafe.h>
#include <ole2.h>
#include "../resource.h"

#include "../taskbar/desktopbar.h"
#include "../micpe/micpe_components.h"
#include "../micpe/win11menu.h"
#include "../taskbar/taskbar.h" // for PM_GET_LAST_ACTIVE

enum WallPaperStyle {
    STYLE_WP_STRETCH = 0,
    STYLE_WP_TILE,
    STYLE_WP_CENTER
};


static BOOL (WINAPI *SetShellWindow)(HWND);
static BOOL (WINAPI *SetShellWindowEx)(HWND, HWND);



static BOOL CALLBACK SwitchDesktopEnumFct(HWND hwnd, LPARAM lparam)
{
    WindowSet &windows = *(WindowSet *)lparam;

    if (hwnd != g_Globals._hwndDesktopBar && hwnd != g_Globals._hwndDesktop)
        if (IsWindowVisible(hwnd))
            windows.insert(hwnd);

    return TRUE;
}

//default ingore contextmenu,tooltips and Windows 10's Metro Window
#define DEF_IGNORE_WINDOW_TITLES TEXT("")
#define DEF_IGNORE_WINDOW_CLASSES TEXT(";#32768;tooltips_class32;ApplicationFrameWindow;Windows.UI.Core.CoreWindow")

static BOOL IsIgnoredWindow(HWND hwnd)
{
    String ignore_window_titles = JCFG2_DEF("JS_HOTKEY", "IGNORE_WINDOW_TITLES", TEXT("")).ToString();
    String ignore_window_classes = JCFG2_DEF("JS_HOTKEY", "IGNORE_WINDOW_CLASSES", TEXT("")).ToString();
    ignore_window_classes.append(DEF_IGNORE_WINDOW_CLASSES);
    TCHAR strbuffer[BUFFER_LEN] = { 0 };
    if (!GetWindowText(hwnd, strbuffer, BUFFER_LEN))
        strbuffer[0] = '\0';
    if (!ignore_window_titles.empty() && ignore_window_titles.find(strbuffer) != string_t::npos) {
        return TRUE;
    }
    LOG(strbuffer);
    if (!GetClassName(hwnd, strbuffer, BUFFER_LEN))
        strbuffer[0] = '\0';
    if (!ignore_window_classes.empty() && ignore_window_classes.find(strbuffer) != string_t::npos) {
        return TRUE;
    }
    LOG(strbuffer);
    return FALSE;
}

static BOOL CALLBACK MinimizeWindowEnumFct(HWND hwnd, LPARAM lparam)
{
    BOOL rc = FALSE;
    list<MinimizeStruct> &minimized = *(list<MinimizeStruct> *)lparam;

    if (hwnd == g_Globals._hwndDesktopBar || hwnd == g_Globals._hwndDesktop) return TRUE;
    DWORD style = GetWindowStyle(hwnd);
    DWORD ex_style = GetWindowExStyle(hwnd);
    if (IsWindowVisible(hwnd) && !IsIconic(hwnd) && (style & WS_MINIMIZEBOX) && !(ex_style & WS_EX_TOPMOST)) {
        if (IsIgnoredWindow(hwnd)) return TRUE;
        RECT rect;
        if (GetWindowRect(hwnd, &rect)) {
            if (rect.right > 0 && rect.bottom > 0 &&
                rect.right > rect.left && rect.bottom > rect.top) {
                minimized.push_back(MinimizeStruct(hwnd, style));
            }
        }
    }
    return TRUE;
}

// flag = SW_SHOWMINIMIZED or SW_SHOWNORMAL
static void ToggleWindows(list<MinimizeStruct> *windows, int flag)
{
    BOOL rc = FALSE;
    if (windows->empty()) return;
    for (list<MinimizeStruct>::const_reverse_iterator it = windows->rbegin();
    it != windows->rend(); ++it) {
        if (flag == SW_SHOWMINIMIZED) {
            rc = ShowWindow(it->first, SW_SHOWMINNOACTIVE);
            if (rc == FALSE) {  //Some apps like TaskManager can't be minimized by ShowWindowAsync()
                PostMessage(it->first, WM_SYSCOMMAND, SC_MINIMIZE, 0);
            }
        } else {
            rc = ShowWindow(it->first, it->second & WS_MAXIMIZE ? SW_MAXIMIZE : SW_RESTORE);
            if (rc == FALSE) {
                PostMessage(it->first, WM_SYSCOMMAND, it->second & WS_MAXIMIZE ? SC_MAXIMIZE : SC_RESTORE, 0);
            }
        }
        Sleep(20);
    }
}

// minimize/restore all windows on the desktop
void Desktop::ToggleMinimize()
{
    LONG iAnimate;
    ANIMATIONINFO ami;
    ami.cbSize = sizeof(ANIMATIONINFO);
    SystemParametersInfo(SPI_GETANIMATION, sizeof(ami), &ami, FALSE);
    iAnimate = ami.iMinAnimate;
    ami.iMinAnimate = FALSE;
    SystemParametersInfo(SPI_SETANIMATION, sizeof(ami), &ami, FALSE);

    list<MinimizeStruct> &minimized = _minimized;
    list<MinimizeStruct> new_minimized;
    EnumWindows(MinimizeWindowEnumFct, (LPARAM)&new_minimized);
    if (new_minimized.empty()) {
        //restore minimized windows
        ToggleWindows(&minimized, SW_SHOWNORMAL);
        minimized.clear();
    } else {
        ToggleWindows(&new_minimized, SW_SHOWMINIMIZED);
        minimized = new_minimized;
    }

    ami.iMinAnimate = iAnimate;
    SystemParametersInfo(SPI_SETANIMATION, sizeof(ami), &ami, FALSE);
}


BOOL IsAnyDesktopRunning()
{
    HINSTANCE hUser32 = GetModuleHandle(TEXT("user32"));

    SetShellWindow = (BOOL(WINAPI *)(HWND)) GetProcAddress(hUser32, "SetShellWindow");
    SetShellWindowEx = (BOOL(WINAPI *)(HWND, HWND)) GetProcAddress(hUser32, "SetShellWindowEx");

    return GetShellWindow() != 0;
}

/*
BackgroundWindow::BackgroundWindow(HWND hwnd)
 :  super(hwnd)
{
     // set background brush for the short moment of displaying the
     // background color while moving foreground windows
#ifdef _WIN64
    SetClassLongPtr(hwnd, GCLP_HBRBACKGROUND, COLOR_BACKGROUND+1);
#else
    SetClassLongPtr(hwnd, GCL_HBRBACKGROUND, COLOR_BACKGROUND+1);
#endif

    _display_version = RegGetDWORDValue(HKEY_CURRENT_USER, TEXT("Control Panel\\Desktop"), TEXT("PaintDesktopVersion"), 1);
}


LRESULT BackgroundWindow::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    switch(nmsg) {
      case WM_ERASEBKGND:
        DrawDesktopBkgnd((HDC)wparam);
        return TRUE;

      case WM_MBUTTONDBLCLK:
        // Imagelist icons are missing if MainFrame::Create() is called directly from here!
        // explorer_show_frame(SW_SHOWNORMAL);
        PostMessage(g_Globals._hwndDesktop, nmsg, wparam, lparam);
        break;

      case PM_DISPLAY_VERSION:
        if (lparam || wparam) {
            DWORD or_mask = wparam;
            DWORD reset_mask = LOWORD(lparam);
            DWORD xor_mask = HIWORD(lparam);
            _display_version = ((_display_version&~reset_mask) | or_mask) ^ xor_mask;
            RegSetDWORDValue(HKEY_CURRENT_USER, TEXT("Control Panel\\Desktop"), TEXT("PaintDesktopVersion"), _display_version);
            ///@todo Changing the PaintDesktopVersion-Flag needs a restart of the shell -> display a message box
            InvalidateRect(_hwnd, NULL, TRUE);
        }
        return _display_version;

      default:
        return super::WndProc(nmsg, wparam, lparam);
    }

    return 0;
}

void BackgroundWindow::DrawDesktopBkgnd(HDC hdc)
{
    PaintDesktop(hdc);
    return;

    //special solid background
    HBRUSH bkgndBrush = CreateSolidBrush(RGB(0,32,160));    // dark blue
    FillRect(hdc, &rect, bkgndBrush);
    DeleteBrush(bkgndBrush);

}
*/

static void NotifySetWorkArea() {
    int height = JCfg_GetDesktopBarHeight();
    RECT work_area = { 0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN) - height };
    SystemParametersInfo(SPI_SETWORKAREA, 0, &work_area, 0);
    PostMessage(HWND_BROADCAST, WM_SETTINGCHANGE, SPI_SETWORKAREA, 0);
    // v0.7.21: single channel; Progman forwards the broadcast to the
    // shell view, the direct SendMessage only repeated ArrangeIcons.
}

AM_DesktopShellWindow::AM_DesktopShellWindow(HWND hwnd)
    : super(hwnd)
{
}

HWND AM_DesktopShellWindow::Create()
{
    static WindowClass wcDesktopShellWindow(TEXT("ApplicationManager_DesktopShellWindow"));
    HWND hwndAM = Window::Create(WINDOW_CREATOR(AM_DesktopShellWindow),
        WS_EX_NOACTIVATE, wcDesktopShellWindow, TEXT(""), WS_POPUP,
        0, 0, 0, 0, 0);
    return hwndAM;
}

DesktopWindow::DesktopWindow(HWND hwnd)
    :  super(hwnd)
{
    _pShellView = NULL;
    _pFolderView = NULL;
    _hAccel = LoadAccelerators(g_Globals._hInstance, MAKEINTRESOURCE(IDA_DESKTOP));
}

DesktopWindow::~DesktopWindow()
{
    RegisterHotkeys(TRUE);

    if (_hSHNotify != 0)
        SHChangeNotifyDeregister(_hSHNotify);
    if (_pShellView)
        _pShellView->Release();

    if (_pFolderView)
        _pFolderView->Release();
}


HWND DesktopWindow::Create()
{
    static IconWindowClass wcDesktop(TEXT("Progman"), IDI_WINXSHELL, CS_DBLCLKS);
    /* (disabled because of small ugly temporary artefacts when hiding start menu)
    wcDesktop.hbrBackground = (HBRUSH)(COLOR_BACKGROUND+1); */
    wcDesktop.hbrBackground = CreateSolidBrush(DESKTOP_BKCOLOR());

    int width = GetSystemMetrics(SM_CXSCREEN);
    int height = GetSystemMetrics(SM_CYSCREEN);

    HWND hwndDesktop = Window::Create(WINDOW_CREATOR(DesktopWindow),
                                      WS_EX_TOOLWINDOW, wcDesktop, TEXT("Program Manager"), WS_POPUP | WS_VISIBLE, //|WS_CLIPCHILDREN for SDI frames
                                      0, 0, width, height, 0);

    // work around to display desktop bar in Wine
    ShowWindow(GET_WINDOW(DesktopWindow, hwndDesktop)->_desktopBar, SW_SHOW);

    // work around for Windows NT, Win 98, ...
    // Without this the desktop has mysteriously only a size of 800x600 pixels.
    MoveWindow(hwndDesktop, 0, 0, width, height, TRUE);

    return hwndDesktop;
}

#define WM_SHNOTIFY  (WM_USER+0x1)
// v0.7.9: seed probe completion, posted by the worker thread.
#define WM_MICPE_SEED_DONE  (WM_USER+0x2)
#define ID_TIMER_MICPE_SEED_PROBE 816
#define ID_TIMER_MICPE_DISPLAYCHANGE 817
static int g_micpeDispW = 0, g_micpeDispH = 0;

// v0.7.9: probe-stage seed worker. Runs the full probe-driven
// icon seeds off the UI thread (they cost ~306 s under QEMU
// TCG when run synchronously before the first frame), then
// posts the completion back to the desktop window.
static DWORD WINAPI MicpeSeedProbeWorker(LPVOID param)
{
    HWND hwnd = (HWND)param;
    MicpeSeedBuiltinIconsProbe();
    if (hwnd)
        PostMessage(hwnd, WM_MICPE_SEED_DONE, 0, 0);
    return 0;
}

LRESULT DesktopWindow::Init(LPCREATESTRUCT pcs)
{
    if (super::Init(pcs))
        return 1;

    // MICPE-Shell v0.7.9: fast seed stage before the desktop
    // view builds its image list: no-arrow overlay, Recycle Bin
    // desktop hiding, and built-in DefaultIcon gap-fill only
    // where no DefaultIcon value is registered at all (pure
    // registry work, zero icon extraction). The probe-driven
    // stage that judges registered values runs on a worker
    // thread after the first frame (see the seed timer below);
    // running it here cost ~306 s under QEMU TCG and it ran
    // twice (builder run 367/368).
    MicpeSeedBuiltinIconsFast();
    MicpeStartupMark(TEXT("seed-fast-done"));

    HRESULT hr = GetDesktopFolder()->CreateViewObject(_hwnd, IID_IShellView, (void **)&_pShellView);
    /* also possible:
        SFV_CREATE sfv_create;

        sfv_create.cbSize = sizeof(SFV_CREATE);
        sfv_create.pshf = GetDesktopFolder();
        sfv_create.psvOuter = NULL;
        sfv_create.psfvcb = NULL;

        HRESULT hr = SHCreateShellFolderView(&sfv_create, &_pShellView);
    */
    MicpeStartupMark(TEXT("desktop-view-object-done"));
    HWND hWndView = 0;

    if (SUCCEEDED(hr)) {
        FOLDERSETTINGS fs;
        int defaultFlags = 0;
        fs.ViewMode = JCFG2_DEF("JS_DESKTOP", "viewmode", FVM_ICON).ToInt();
        // MICPE-Shell v0.5.1: FWF_AUTOARRANGE joins the defaults. Without
        // it (and with no saved view state in the PE) desktop icons keep
        // whatever positions the view happened to assign and look scattered.
        defaultFlags = FWF_DESKTOP | FWF_ALIGNLEFT | FWF_NOCLIENTEDGE | FWF_NOSCROLL | FWF_BESTFITWINDOW | FWF_SNAPTOGRID | FWF_AUTOARRANGE;
        fs.fFlags = JCFG2_DEF("JS_DESKTOP", "viewflags", defaultFlags).ToInt();
        /* PositionIcons() need remove FWF_SNAPTOGRID flag, but set the flag after the
           view be created need use IFolderView2 interface in windows vista or later. */
        ClientRect rect(_hwnd);
        // MICPE-Shell v0.5.1: size the view to the work area (screen
        // minus taskbar), not the full client area. The taskbar is
        // created after this view, so ask the system for the work area
        // and fall back to the client area minus the taskbar height.
        {
            RECT work = rect;
            if (SystemParametersInfo(SPI_GETWORKAREA, 0, &work, 0)) {
                rect.left = work.left < 0 ? 0 : work.left;
                rect.top = work.top < 0 ? 0 : work.top;
                rect.right = work.right;
                rect.bottom = work.bottom;
            } else if (JCFG_TB(2, "notaskbar").ToBool() == FALSE) {
                rect.bottom -= DESKTOPBARBAR_HEIGHT;
            }
            LOG(FmtString(TEXT("desktop view rect %d,%d-%d,%d"), rect.left, rect.top, rect.right, rect.bottom));
        }

        // v0.7.16 fine marks inside the 300 s segment: the whole
        // wait sits in the single CreateViewWindow call below
        // (field/QEMU: begin->done ~= 300750 ms = one 300 s
        // timeout + real work). A heartbeat thread marks every
        // 15 s while the call runs, so the next field log shows
        // the wait is inside this call (not before/after it) and
        // how it ends; a desktop-folder enumeration census runs
        // first so enumeration cost is separated from view
        // creation. No behaviour change: the call itself is the
        // system DefView's and cannot be split from outside.
        {
            IEnumIDList *en = NULL;
            MicpeStartupMark(TEXT("desktop-enum-begin"));
            int enumCount = -1;
            if (SUCCEEDED(GetDesktopFolder()->EnumObjects(_hwnd,
                    SHCONTF_FOLDERS | SHCONTF_NONFOLDERS | SHCONTF_INCLUDEHIDDEN, &en)) && en) {
                enumCount = 0;
                LPITEMIDLIST pidl = NULL;
                while (en->Next(1, &pidl, NULL) == S_OK) {
                    ++enumCount;
                    CoTaskMemFree(pidl);
                    pidl = NULL;
                }
                en->Release();
            }
            TCHAR stage[64];
            StringCchPrintf(stage, 64, TEXT("desktop-enum-done-n%d"), enumCount);
            MicpeStartupMark(stage);
        }
        MicpeStartupMark(TEXT("desktop-view-window-begin"));
        {
            struct Heartbeat { volatile LONG stop; };
            Heartbeat hb = { 0 };
            HANDLE th = CreateThread(NULL, 0,
                [](LPVOID param) -> DWORD {
                    Heartbeat *h = (Heartbeat *)param;
                    for (int i = 1; i <= 40; ++i) {
                        for (int w = 0; w < 150; ++w) {
                            if (InterlockedCompareExchange(&h->stop, 0, 0))
                                return 0;
                            Sleep(100);
                        }
                        TCHAR stage[64];
                        StringCchPrintf(stage, 64, TEXT("desktop-view-window-wait-%ds"), i * 15);
                        MicpeStartupMark(stage);
                    }
                    return 0;
                }, &hb, 0, NULL);
            hr = _pShellView->CreateViewWindow(NULL, &fs, this, &rect, &hWndView);
            InterlockedExchange(&hb.stop, 1);
            if (th) {
                WaitForSingleObject(th, 2000);
                CloseHandle(th);
            }
        }
        MicpeStartupMark(TEXT("desktop-view-window-done"));

        ///@todo use IShellBrowser::GetViewStateStream() to restore previous view state -> see SHOpenRegStream()

        if (SUCCEEDED(hr)) {
            g_Globals._hwndShellView = hWndView;

            int iconSize = JCFG2_DEF("JS_DESKTOP", "iconsize", 0).ToInt();
            if (iconSize > 0) {
                IFolderView2 *pFolderView = NULL;
                hr = _pShellView->QueryInterface(IID_IFolderView2, (void**)&pFolderView);
                if (SUCCEEDED(hr)) {
                    pFolderView->SetViewModeAndIconSize(FVM_ICON, iconSize);
                    pFolderView->Release();
                }
            }
            // subclass shellview window
            _pDesktopShellView = new DesktopShellView(hWndView, _pShellView);

            _pShellView->UIActivate(SVUIA_ACTIVATE_FOCUS);
            MicpeStartupMark(TEXT("desktop-ui-activate-done"));

            // MICPE-Shell v0.5.1: view hosted and icon size set; pin the
            // grid spacing and arrange so icons land on the grid even
            // when the image has no saved desktop view state.
            _pDesktopShellView->ArrangeIcons();
            MicpeStartupMark(TEXT("desktop-arrange-done"));

            /*
                IShellView2* pShellView2;

                hr = _pShellView->QueryInterface(IID_IShellView2, (void**)&pShellView2);

                SV2CVW2_PARAMS params;
                params.cbSize = sizeof(SV2CVW2_PARAMS);
                params.psvPrev = _pShellView;
                params.pfs = &fs;
                params.psbOwner = this;
                params.prcView = &rect;
                params.pvid = params.pvid;//@@

                hr = pShellView2->CreateViewWindow2(&params);
                params.pvid;
            */
        }
    }

    if (JCFG2_DEF("JS_DESKTOP", "shellwindow", true).ToBool() != FALSE) {
        if (hWndView && SetShellWindowEx)
            SetShellWindowEx(_hwnd, hWndView);
        else if (SetShellWindow)
            SetShellWindow(_hwnd);
    }

    MicpeStartupMark(TEXT("desktop-shell-window-done"));
    SHChangeNotifyEntry ps;
    LPITEMIDLIST pidlDesktop;
    SHGetSpecialFolderLocation(NULL, CSIDL_DESKTOP, &pidlDesktop);
    ps.pidl = pidlDesktop;
    ps.fRecursive = FALSE;
    int fSources = SHCNRF_ShellLevel;
    if (JCFG3_DEF("JS_DESKTOP", "cascademenu", "MicpeNew", TEXT("")).ToString() != TEXT("") || JCFG3_DEF("JS_DESKTOP", "cascademenu", "WinXNew", TEXT("")).ToString() != TEXT("")) {
        fSources |= SHCNRF_InterruptLevel;
    }
    _hSHNotify = SHChangeNotifyRegister(_hwnd, fSources,
                                        SHCNE_CREATE | SHCNE_MKDIR, WM_SHNOTIFY, 1, &ps);

    MicpeStartupMark(TEXT("desktop-notify-register-done"));
    // create the explorer bar
    if (JCFG_TB(2, "notaskbar").ToBool() == FALSE) {
        MicpeStartupMark(TEXT("taskbar-create-begin"));
        _desktopBar = DesktopBar::Create();
        MicpeStartupMark(TEXT("taskbar-create-done"));
        g_Globals._hwndDesktopBar = _desktopBar;
    } else {
        NotifySetWorkArea();
    }

    RegisterHotkeys();
    MicpeStartupMark(TEXT("desktop-hotkeys-done"));

    // MICPE-Shell: best-effort Ctrl+Alt+Del capture hook.
    // Neither may block startup.
    MicpeInstallSasHook();

    // MICPE-Shell v0.7.9: deferred seeding. The archive verbs
    // and the probe-driven icon seeds used to run synchronously
    // before the taskbar was created (the icon probes twice:
    // once here via MicpeSeedFirstRun, once before the view),
    // which put ~306 s of shell probing in front of the first
    // frame under QEMU TCG. Shortcuts are PECMD's now, so
    // nothing seeded here is needed for the first frame or the
    // start menu's first scan: run the fast first-run seeds
    // (archive verbs) and the probe stage from a one-shot
    // timer after the desktop and taskbar exist.
    SetTimer(_hwnd, ID_TIMER_MICPE_SEED_PROBE, 30, NULL);
    return 0;
}


#define AUTOREGISTERHOTKEY(unreg, hwnd, id,fsModifiers, vk)\
  if (!unreg) RegisterHotKey(hwnd, id,fsModifiers, vk);\
  else UnregisterHotKey(hwnd, id);

void DesktopWindow::RegisterHotkeys(BOOL unreg)
{
    // register hotkey WIN+E opening explorer
    AUTOREGISTERHOTKEY(unreg, _hwnd, IDHK_EXPLORER, MOD_WIN, 'E');
    AUTOREGISTERHOTKEY(unreg, _hwnd, IDHK_RUN, MOD_WIN, 'R');
    AUTOREGISTERHOTKEY(unreg, _hwnd, IDHK_LOGOFF, MOD_WIN, 'L');
    AUTOREGISTERHOTKEY(unreg, _hwnd, IDHK_TASKMGR, MOD_CONTROL | MOD_SHIFT, VK_ESCAPE);
    if (g_Globals._hwndDesktopBar == (HWND)0) {
        AUTOREGISTERHOTKEY(unreg, _hwnd, IDHK_DESKTOP, MOD_WIN, 'D');
    }
    ///@todo register all common hotkeys
}

void DesktopWindow::ProcessHotKey(int id_hotkey)
{
    switch (id_hotkey) {
    case IDHK_EXPLORER:
        explorer_open_frame(SW_SHOWNORMAL);
        break;

    case IDHK_RUN:
        ShowLaunchDialog(_hwnd);
        break;

    case IDHK_LOGOFF:
         ShowLogoffDialog(_hwnd);
        break;

    case IDHK_DESKTOP:
         g_Globals._desktop.ToggleMinimize();
        break;

    case IDHK_TASKMGR:
        MicpeLaunchTaskMgr(_hwnd);
        break;
    //@todo implement all common hotkeys
    }
}

int VK_WIN_HOOK()
{
    String winhotkey = JCFG2_DEF("JS_HOTKEY", "WIN", TEXT("")).ToString();
    if (winhotkey.empty()) return 0;

    winhotkey.toUpper();
    String key1, key2;
    size_t pos = winhotkey.find(TEXT("+"));
    if (pos == string_t::npos) return -1;
    key1 = winhotkey.substr(0, pos);
    key2 = winhotkey.substr(pos + 1, winhotkey.length() - pos - 1);

    BYTE bVkey1 = 0;
    if (key1 == TEXT("WIN")) {
        bVkey1 = VK_LWIN;
    } else if (key1 == TEXT("SHIFT")) {
        bVkey1 = VK_SHIFT;
    } else if (key1 == TEXT("CTRL")) {
        bVkey1 = VK_CONTROL;
    } else if (key1 == TEXT("ALT")) {
        bVkey1 = VK_MENU;
    }
    BYTE bVkey2 = 0;
    if (key2.length() >= 2 && key2.at(0) == TEXT('F')) {
        bVkey2 = VK_F1 + _wtoi(key2.substr(1).c_str());
        if (bVkey2 < VK_F1 || bVkey2 > VK_F12) bVkey2 = 0;
    } else {
        bVkey2 = (BYTE)(key2.at(0));
        if (bVkey2 < TEXT('A') || bVkey2 > TEXT('Z')) bVkey2 = 0;
    }
    if (bVkey1 == 0 || bVkey2 == 0) return -1;

    keybd_event(bVkey1, 0, 0, 0);
    keybd_event(bVkey2, 0, 0, 0);
    keybd_event(bVkey2, 0, KEYEVENTF_KEYUP, 0);
    keybd_event(bVkey1, 0, KEYEVENTF_KEYUP, 0);
    return 1;
}

static TCHAR *SHNotify_GetEventStr(UINT dwEventID)
{
    TCHAR *sEvent = NULL;

    switch (dwEventID) {
    case SHCNE_RENAMEITEM: sEvent = TEXT("SHCNE_RENAMEITEM");break;       //&H1
    case SHCNE_CREATE: sEvent = TEXT("SHCNE_CREATE");break;           //&H2
    case SHCNE_DELETE: sEvent = TEXT("SHCNE_DELETE");break;           //&H4
    case SHCNE_MKDIR: sEvent = TEXT("SHCNE_MKDIR");break;            //&H8
    case SHCNE_RMDIR: sEvent = TEXT("SHCNE_RMDIR");break;            //&H10
    case SHCNE_MEDIAINSERTED: sEvent = TEXT("SHCNE_MEDIAINSERTED");break;    //&H20
    case SHCNE_MEDIAREMOVED: sEvent = TEXT("SHCNE_MEDIAREMOVED");break;     //&H40
    case SHCNE_DRIVEREMOVED: sEvent = TEXT("SHCNE_DRIVEREMOVED");break;     //&H80
    case SHCNE_DRIVEADD: sEvent = TEXT("SHCNE_DRIVEADD");break;         //&H100
    case SHCNE_NETSHARE: sEvent = TEXT("SHCNE_NETSHARE");break;         //&H200
    case SHCNE_NETUNSHARE: sEvent = TEXT("SHCNE_NETUNSHARE");break;       //&H400
    case SHCNE_ATTRIBUTES: sEvent = TEXT("SHCNE_ATTRIBUTES");break;       //&H800
    case SHCNE_UPDATEDIR: sEvent = TEXT("SHCNE_UPDATEDIR");break;        //&H1000
    case SHCNE_UPDATEITEM: sEvent = TEXT("SHCNE_UPDATEITEM");break;       //&H2000
    case SHCNE_SERVERDISCONNECT: sEvent = TEXT("SHCNE_SERVERDISCONNECT");break; //&H4000
    case SHCNE_UPDATEIMAGE: sEvent = TEXT("SHCNE_UPDATEIMAGE");break;      //&H8000&
    case SHCNE_DRIVEADDGUI: sEvent = TEXT("SHCNE_DRIVEADDGUI");break;      //&H10000
    case SHCNE_RENAMEFOLDER: sEvent = TEXT("SHCNE_RENAMEFOLDER");break;     //&H20000
    case SHCNE_FREESPACE: sEvent = TEXT("SHCNE_FREESPACE");break;        //&H40000
    case SHCNE_EXTENDED_EVENT: sEvent = TEXT("SHCNE_EXTENDED_EVENT");break;   //&H4000000
    case SHCNE_ASSOCCHANGED: sEvent = TEXT("SHCNE_ASSOCCHANGED");break;     //&H8000000
    case SHCNE_DISKEVENTS: sEvent = TEXT("SHCNE_DISKEVENTS");break;       //&H2381F
    case SHCNE_GLOBALEVENTS: sEvent = TEXT("SHCNE_GLOBALEVENTS");break;     //&HC0581E0
    case SHCNE_ALLEVENTS: sEvent = TEXT("SHCNE_ALLEVENTS");break;        //&H7FFFFFFF
    case SHCNE_INTERRUPT: sEvent = TEXT("SHCNE_INTERRUPT");break;        //&H80000000
    }

    return sEvent;
}

typedef struct {
    LPITEMIDLIST dwItem1;    // dwItem1 contains the previous PIDL or name of the folder. 
    LPITEMIDLIST dwItem2;    // dwItem2 contains the new PIDL or name of the folder. 
} SHNOTIFYSTRUCT;

static void GetDisplayNameFromPIDL(LPITEMIDLIST pidl)
{
    SHFILEINFO psfi;
    TCHAR buffer[MAX_PATH];
    SHGetPathFromIDList(pidl, buffer);
    _log_(buffer);
    SHGetFileInfo(buffer, 0, &psfi, sizeof(psfi), SHGFI_DISPLAYNAME);
    _log_(psfi.szDisplayName);
}


//handler create folder/file on Desktop,
//make it be renaming in the position where contextmenu showed.
void DesktopWindow::NotificationReceipt(WPARAM wparam, LPARAM lparam)
{
    POINT pt = _pDesktopShellView->GetMenuCursorPos();
    if (pt.x == -1) return;

    HRESULT hr = S_OK;
    TCHAR *eventname = SHNotify_GetEventStr(lparam);
    _log_(eventname);
    SHNOTIFYSTRUCT shns;
    CopyMemory(&shns, (void *)wparam, sizeof(shns));
    if (shns.dwItem1) {
        GetDisplayNameFromPIDL(shns.dwItem1);
        if (_pFolderView == NULL) {
            IFolderView2 *pfv = NULL;
            hr = _pShellView->QueryInterface(IID_IFolderView2, (void**)&pfv);
            if (SUCCEEDED(hr)) {
                _pFolderView = pfv;
            }
        }
        int item = 0;

        if (_pFolderView) {
            hr = _pFolderView->GetSelectedItem(0, &item);
            if (hr != S_OK) {   // no desktop item selected
                // MICPE-Shell v0.5.1: snap the drop point to the icon
                // grid first. Positioning at the raw cursor point put
                // the new icon (and its rename edit box) off-grid,
                // overlapping neighbours in the PE.
                pt = _pDesktopShellView->SnapToGrid(pt);
                _pFolderView->SelectAndPositionItems(1, (LPCITEMIDLIST *)&shns.dwItem1, &pt, SVSI_EDIT | SVSI_DESELECTOTHERS);
            }
        }
        _pDesktopShellView->SetMenuCursorPos(-1, -1);
    }
    if (shns.dwItem2)
        GetDisplayNameFromPIDL(shns.dwItem2);
}

LRESULT DesktopWindow::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    // MICPE-Shell: configuration reload. The settings program rewrites
    // MICPEShellthemes.mic and broadcasts MICPE_ShellReloadConfig; re-read the
    // file and re-apply what can be applied live: taskbar geometry and
    // work area, taskbar/desktop repaint (colors come from the refreshed
    // jcfg brush and values). Start-menu structure is rebuilt on next
    // open from the same in-memory config.
    UINT reloadMsg = MicpeReloadConfigMessage();
    if (reloadMsg != 0 && nmsg == reloadMsg) {
        HBRUSH oldBrush = TASKBAR_BRUSH();
        g_Globals.load_config();
        if (_desktopBar)
            GET_WINDOW(DesktopBar, _desktopBar)->RefreshTheme(oldBrush);
        g_Globals.get_systeminfo();
        if (_desktopBar) {
            int sw = GetSystemMetrics(SM_CXSCREEN);
            int sh = GetSystemMetrics(SM_CYSCREEN);
            MoveWindow(_desktopBar, 0, sh - DESKTOPBARBAR_HEIGHT, sw,
                       DESKTOPBARBAR_HEIGHT, TRUE);
        }
        NotifySetWorkArea();
        // v0.7.8 theme sync: the Progman class brush was created
        // once at startup from the then-current desktop colour and
        // never followed a theme switch; re-point it (the old
        // brush is ours to delete). Then redraw every surface
        // with its children — plain InvalidateRect left the
        // desktop list view, the bar's children and the start
        // menu in the old shade.
        {
            HBRUSH newBk = CreateSolidBrush(DESKTOP_BKCOLOR());
            HBRUSH oldBk = (HBRUSH)SetClassLongPtr(_hwnd, GCLP_HBRBACKGROUND, (LONG_PTR)newBk);
            if (oldBk)
                DeleteObject(oldBk);
        }
        RedrawWindow(_hwnd, NULL, NULL, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW);
        if (g_Globals._hwndShellView) {
            // let the shell view re-read its colours on the same
            // channel the rest of the shell listens to
            SendMessage(g_Globals._hwndShellView, WM_SETTINGCHANGE, 0,
                        (LPARAM)TEXT("ImmersiveColorSet"));
            RedrawWindow(g_Globals._hwndShellView, NULL, NULL,
                         RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW);
        }
        if (_desktopBar)
            RedrawWindow(_desktopBar, NULL, NULL, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW);
        HWND startMenu = FindWindow(TEXT("MicpeStartMenu"), NULL);
        if (startMenu)
            InvalidateRect(startMenu, NULL, TRUE);
        return 0;
    }

    //_log_(FmtString(TEXT("%d 0x%x 0x%x"), nmsg, wparam, lparam));
    switch (nmsg) {
    case WM_LBUTTONDBLCLK:
    case WM_RBUTTONDBLCLK:
    case WM_MBUTTONDBLCLK:
        explorer_show_frame(SW_SHOWNORMAL);
        break;

    case WM_HOTKEY:
        ProcessHotKey((int)wparam);
        break;

    case WM_DISPLAYCHANGE: {
        // v0.7.21 (503 field): a resolution switch froze the whole
        // shell ~10s. The cascade was synchronous and repeated:
        // three MoveWindow(TRUE) full repaints, work-area double
        // notification, ArrangeIcons three times, HALFTONE wallpaper
        // stretch, all on the single shell UI thread, per broadcast
        // (VMware sends several while resizing). Debounce: remember
        // the size, (re)arm a 250ms timer, apply once when quiet.
        g_micpeDispW = LOWORD(lparam);
        g_micpeDispH = HIWORD(lparam);
        SetTimer(_hwnd, ID_TIMER_MICPE_DISPLAYCHANGE, 250, NULL);
        break;
    }

    case WM_GETISHELLBROWSER:
        return (LRESULT)static_cast<IShellBrowser *>(this);

    case WM_DESTROY:

        ///@todo use IShellBrowser::GetViewStateStream() and _pShellView->SaveViewState() to store view state

        if (SetShellWindow)
            SetShellWindow(0);
        break;

    case WM_CLOSE:
        // Alt+F4 / close on the desktop: confirm, never direct shutdown.
        ShowExitWindowsConfirmDialog(_hwnd);
        break;

    case WM_SYSCOMMAND:
        if ((wparam & 0xFFF0) == SC_CLOSE) {
            ShowExitWindowsConfirmDialog(_hwnd);
            return 0;
        }
        if (wparam == SC_TASKLIST) {
            if (VK_WIN_HOOK() == 0 && _desktopBar) {
                SendMessage(_desktopBar, nmsg, wparam, lparam);
            }
        }
        goto def;

    case WM_SYSCOLORCHANGE:
        // redraw background window - it's done by system
        //InvalidateRect(g_Globals._hwndShellView, NULL, TRUE);

        // forward message to common controls
        SendMessage(g_Globals._hwndShellView, WM_SYSCOLORCHANGE, 0, 0);
        SendMessage(_desktopBar, WM_SYSCOLORCHANGE, 0, 0);
        break;

    case WM_SETTINGCHANGE:
        // v0.7.8: a theme change announced as ImmersiveColorSet
        // takes the same reload path as MICPE_ShellReloadConfig,
        // so every surface follows whichever channel fired.
        if (lparam && lstrcmpi((LPCTSTR)lparam, TEXT("ImmersiveColorSet")) == 0) {
            UINT msg = MicpeReloadConfigMessage();
            if (msg != 0)
                PostMessage(_hwnd, msg, 0, 0);
        }
        SendMessage(g_Globals._hwndShellView, nmsg, wparam, lparam);
        break;

    case PM_TRANSLATE_MSG: {
        /* TranslateAccelerator is called for all explorer windows that are open
           so we have to decide if this is the correct recipient */
        LPMSG lpmsg = (LPMSG)lparam;
        HWND hwnd = lpmsg->hwnd;

        while (hwnd) {
            if (hwnd == _hwnd)
                break;

            hwnd = GetParent(hwnd);
        }

        if (hwnd) {
            // 503: file-operation keys are ours, before DefView's
            // accelerator turns them into shell32 verbs that cannot
            // complete in the PE. Label edit keeps its keys.
            if (lpmsg->message == WM_KEYDOWN && _pDesktopShellView) {
                HWND lv = FindWindowEx(_hwnd, NULL, TEXT("SysListView32"), NULL);
                HWND editCtl = lv ? (HWND)SendMessage(lv, LVM_GETEDITCONTROL, 0, 0) : NULL;
                RECT editRc = {0};
                if (editCtl) GetWindowRect(editCtl, &editRc);
                bool editing = editCtl && GetFocus() == editCtl &&
                               editRc.right > editRc.left && editRc.bottom > editRc.top;
                bool ctrl = GetKeyState(VK_CONTROL) < 0;
                bool shift = GetKeyState(VK_SHIFT) < 0;
                WPARAM vk = lpmsg->wParam;
                if (!editing && (vk == VK_F2 || vk == VK_DELETE ||
                                 (ctrl && (vk == 'C' || vk == 'X' || vk == 'V' || vk == 'Z')))) {
                    // selection paths via the view's data object
                    std::vector<std::wstring> selPaths;
                    IDataObject *selection = NULL;
                    if (_pShellView && SUCCEEDED(_pShellView->GetItemObject(SVGIO_SELECTION, IID_IDataObject, (void **)&selection))) {
                        PIDList pidList;
                        if (SUCCEEDED(pidList.GetData(selection))) {
                            LPIDA pida = pidList;
                            LPCITEMIDLIST parent = (LPCITEMIDLIST)((LPBYTE)pida + pida->aoffset[0]);
                            for (int i = 1; i <= (int)pida->cidl; ++i) {
                                LPCITEMIDLIST child = (LPCITEMIDLIST)((LPBYTE)pida + pida->aoffset[i]);
                                LPITEMIDLIST abs = ILCombine(parent, child);
                                WCHAR buf[MAX_PATH * 2] = {0};
                                if (abs && SHGetPathFromIDListW(abs, buf) && buf[1] == L':')
                                    selPaths.push_back(buf);
                                if (abs) ILFree(abs);
                            }
                        }
                        selection->Release();
                    }
                    MicpeFileOpsLog(L"desktop key vk=0x%02x ctrl=%d paths=%u", (unsigned)vk, ctrl ? 1 : 0, (unsigned)selPaths.size());
                    if (vk == VK_F2 && _pShellView) {
                        IFolderView2 *pfv2 = NULL;
                        if (SUCCEEDED(_pShellView->QueryInterface(IID_IFolderView2, (void **)&pfv2))) {
                            HRESULT hr = pfv2->DoRename();
                            MicpeFileOpsLog(L"fileops rename DoRename hr=0x%08lx", hr);
                            pfv2->Release();
                        }
                        return true;
                    }
                    if (vk == VK_DELETE && !selPaths.empty()) {
                        MicpeFileOpsDelete(_hwnd, selPaths, shift);
                        if (_pShellView) _pShellView->Refresh();
                        return true;
                    }
                    if (ctrl && vk == 'C' && !selPaths.empty()) { MicpeFileOpsCopyCut(_hwnd, selPaths, false); return true; }
                    if (ctrl && vk == 'X' && !selPaths.empty()) { MicpeFileOpsCopyCut(_hwnd, selPaths, true); return true; }
                    if (ctrl && vk == 'V') {
                        WCHAR desk[MAX_PATH] = {0};
                        SHGetSpecialFolderPathW(_hwnd, desk, CSIDL_DESKTOPDIRECTORY, FALSE);
                        MicpeFileOpsPaste(_hwnd, desk);
                        if (_pShellView) _pShellView->Refresh();
                        return true;
                    }
                    if (ctrl && vk == 'Z') {
                        MicpeFileOpsUndo(_hwnd);
                        if (_pShellView) _pShellView->Refresh();
                        return true;
                    }
                }
            }
            int rc = TranslateAccelerator(g_Globals._hwndShellView, _hAccel, lpmsg);
            if (rc != 0) return true;
            return _pShellView->TranslateAccelerator(lpmsg) == S_OK;
        }
        return false;
    }
    case WM_SHNOTIFY: {
        NotificationReceipt(wparam, lparam);
        goto def;
    }

    case WM_TIMER:
        // v0.7.9 deferred seeding (see DesktopWindow::Init):
        // fast first-run seeds on this thread, probe stage on a
        // worker thread; completion arrives as WM_MICPE_SEED_DONE.
        if (wparam == ID_TIMER_MICPE_DISPLAYCHANGE) {
            KillTimer(_hwnd, ID_TIMER_MICPE_DISPLAYCHANGE);
            int w = g_micpeDispW ? g_micpeDispW : GetSystemMetrics(SM_CXSCREEN);
            int h = g_micpeDispH ? g_micpeDispH : GetSystemMetrics(SM_CYSCREEN);
            // Geometry first with no immediate repaint, wallpaper and
            // icon arrange once inside the shell view handler, then a
            // single invalidate of each surface.
            MoveWindow(_hwnd, 0, 0, w, h, FALSE);
            if (g_Globals._hwndShellView)
                MoveWindow(g_Globals._hwndShellView, 0, 0, w, h, FALSE);
            if (_desktopBar)
                MoveWindow(_desktopBar, 0, h - DESKTOPBARBAR_HEIGHT, w, DESKTOPBARBAR_HEIGHT, FALSE);
            if (g_Globals._hwndShellView)
                SendMessage(g_Globals._hwndShellView, WM_DISPLAYCHANGE, w, MAKELPARAM(w, h));
            InvalidateRect(_hwnd, NULL, TRUE);
            if (g_Globals._hwndShellView)
                InvalidateRect(g_Globals._hwndShellView, NULL, TRUE);
            if (_desktopBar)
                InvalidateRect(_desktopBar, NULL, TRUE);
            return 0;
        }
        if (wparam == ID_TIMER_MICPE_SEED_PROBE) {
            KillTimer(_hwnd, ID_TIMER_MICPE_SEED_PROBE);
            MicpeSeedFirstRun();
            HANDLE th = CreateThread(NULL, 0, MicpeSeedProbeWorker, _hwnd, 0, NULL);
            if (th) {
                CloseHandle(th);
            } else {
                // No worker: probe inline rather than skip the
                // verdicts entirely, then take the same
                // completion path.
                MicpeSeedBuiltinIconsProbe();
                PostMessage(_hwnd, WM_MICPE_SEED_DONE, 0, 0);
            }
            return 0;
        }
        goto def;

    case WM_MICPE_SEED_DONE:
        // Probe stage finished: broadcast the association
        // change so every view re-resolves icons under the
        // final verdicts, refresh the desktop view, and mark
        // the stage. desktop-first-frame precedes this mark by
        // construction (the timer is armed after the taskbar
        // exists and the probe runs off-thread).
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, NULL, NULL);
        if (_pShellView)
            _pShellView->Refresh();
        if (_pDesktopShellView)
            _pDesktopShellView->ArrangeIcons();
        MicpeStartupMark(TEXT("seed-done"));
        return 0;
default: def:
        return super::WndProc(nmsg, wparam, lparam);
    }

    return 0;
}

CRITICAL_SECTION wpcs;

extern int OpenShellFolders(HWND hwnd, LPIDA pida);
HRESULT DesktopWindow::OnDefaultCommand(LPIDA pida)
{
#ifndef ROSSHELL    // in shell-only-mode fall through and let shell32 handle the command
    if (OpenShellFolders(NULL, pida))
        return S_OK;
#endif
    return E_NOTIMPL;
}

#define ICON_ALGORITHM_DEF 0
#define ID_TIMER_ADJUST_ICONPOSITION 815

DesktopShellView::DesktopShellView(HWND hwnd, IShellView *pShellView)
    :  super(hwnd),
       _pShellView(pShellView)
{
    _hwndListView = GetNextWindow(hwnd, GW_CHILD);
    ShowWindow(_hwndListView, SW_HIDE);
    // work around for Windows NT, Win 98, ...
    // Without this the desktop has mysteriously only a size of 800x600 pixels.
    ClientRect rect(hwnd);
    MoveWindow(_hwndListView, 0, 0, rect.right, rect.bottom, TRUE);

    // subclass background window
    //new BackgroundWindow(_hwndListView);

    _menu_pt = {-1, -1};
    //refresh();
    InitDragDrop();

    _work_area = { 0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN) };
    SystemParametersInfo(SPI_GETWORKAREA, 0, &_work_area, 0);

    _hbmWallp = NULL;
    _hbrWallp = NULL;
    SetRect(&_rcWp, 0, 0, 0, 0);
    SetRect(&_rcBitmapWp, 0, 0, 0, 0);
    InitializeCriticalSection(&wpcs);
    LoadWallpaper(TRUE);
    _icon_algo = ICON_ALGORITHM_DEF;    // default icon arrangement (top/left)
    //SetTimer(_hwnd, ID_TIMER_ADJUST_ICONPOSITION, 1000, NULL);

}


DesktopShellView::~DesktopShellView()
{
    if (_hbmWallp) {
        DeleteObject(_hbmWallp);
        _hbmWallp = NULL;
    }

    if (_hbrWallp) {
        DeleteObject(_hbrWallp);
        _hbrWallp = NULL;
    }
}


bool DesktopShellView::InitDragDrop()
{
    CONTEXT("DesktopShellView::InitDragDrop()");
    IDropTarget *dt;
    HRESULT hr = _pShellView->QueryInterface(IID_IDropTarget, (void **)&dt);
    if (SUCCEEDED(hr)) {
        RevokeDragDrop(_hwndListView); // just in case
        RegisterDragDrop(_hwndListView, dt);
        return true;
    }
    return false;
}


void DesktopShellView::Refresh()
{
    _pShellView->Refresh();
}

// Function LoadAnImage: accepts a file name(JPG/GIF/BMP) and returns a HBITMAP.
// On error, it returns 0.

static HBITMAP LoadAnImage(LPCTSTR szFileName)
{
    // Use IPicture stuff to use JPG / GIF files
    IPicture *pIPic = NULL;
    IStream *pIStream = NULL;
    HGLOBAL hGB;
    HANDLE hFile;
    DWORD dwFileSize, dwRead;

    // Read file in memory
    hFile = CreateFile(szFileName, GENERIC_READ, FILE_SHARE_READ,
                       NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    if (hFile == INVALID_HANDLE_VALUE) {
        return NULL;
    }
    dwFileSize = GetFileSize(hFile, NULL);
    hGB = GlobalAlloc(GPTR, dwFileSize);
    if (!hGB) {
        CloseHandle(hFile);
        return NULL;
    }
    ReadFile(hFile, (LPVOID)hGB, dwFileSize, &dwRead, NULL);
    CloseHandle(hFile);

    CreateStreamOnHGlobal(hGB, false, &pIStream);
    if (!pIStream) {
        GlobalFree(hGB);
        return NULL;
    }

    OleLoadPicture(pIStream, 0, false, IID_IPicture, (void**)&pIPic);

    if (!pIPic) {
        pIStream->Release();
        GlobalFree(hGB);
        return NULL;
    }
    pIStream->Release();
    GlobalFree(hGB);

    HBITMAP hbmp = 0;
    pIPic->get_Handle((unsigned int*)&hbmp);

    // Copy the image. Necessary, because upon pIPic's release,
    // the handle is destroyed.
    HBITMAP hretbmp = (HBITMAP)CopyImage(hbmp, IMAGE_BITMAP, 0, 0, LR_COPYRETURNORG);
    pIPic->Release();
    return hretbmp;
}

HBITMAP
DesktopShellView::SHLoadDIBitmap(LPCTSTR szFileName, int *pnWidth, int *pnHeight)
{
    HBITMAP hbmp = LoadAnImage(szFileName);

    if (hbmp){
        BITMAP bmp = {0};
        GetObject(hbmp, sizeof(BITMAP), (LPBYTE)&bmp);
        *pnWidth = bmp.bmWidth;
        *pnHeight = bmp.bmHeight;
    }
    return hbmp;
}


static
HBITMAP GetSrcBit(HDC hDC, DWORD dstBitWidth, DWORD dstBitHeight, DWORD srcBitWidth, DWORD srcBitHeight)
{
    HBITMAP hbmp = CreateCompatibleBitmap(hDC, dstBitWidth, dstBitHeight);
    MemCanvas dstCanvas(hDC);
    BitmapSelection bmpSel(dstCanvas, hbmp);
    SetStretchBltMode(dstCanvas, HALFTONE);
    SetBrushOrgEx(dstCanvas, 0, 0, NULL);
    BOOL ret = StretchBlt(dstCanvas, 0, 0, dstBitWidth, dstBitHeight, hDC, 0, 0, srcBitWidth, srcBitHeight, SRCCOPY);
    return hbmp;
}

HBITMAP
DesktopShellView::StretchWallpaper()
{
    if (!_hbmWallp) return _hbmWallp;

    int width = GetSystemMetrics(SM_CXSCREEN);
    int height = GetSystemMetrics(SM_CYSCREEN);

    if (_fStyleWallp == STYLE_WP_CENTER) {
        _rcWp.left = max(0, (width - _rcBitmapWp.right) / 2);
        _rcWp.top = max(0, (height - _rcBitmapWp.bottom) / 2);
        _rcWp.right = _rcWp.left + _rcBitmapWp.right;
        _rcWp.bottom = _rcWp.top + _rcBitmapWp.bottom;
        return _hbmWallp;
    }

    if (_fStyleWallp != STYLE_WP_STRETCH) {
        return _hbmWallp;
    }

    MemCanvas srcCanvas;
    BitmapSelection srcBmp(srcCanvas, _hbmWallp);

    HBITMAP hbmp = GetSrcBit((HDC)srcCanvas, width, height, _rcBitmapWp.right, _rcBitmapWp.bottom);
    if (hbmp) {
        return hbmp;
    }
    return _hbmWallp;
}

LRESULT DesktopShellView::LoadWallpaper(BOOL fInitial)
{
    EnterCriticalSection(&wpcs);
    if (fInitial) {
        if (_hbmWallp) {
            DeleteObject(_hbmWallp);
            _hbmWallp = NULL;
        }
        if (_hbrWallp) {
            DeleteObject(_hbrWallp);
            _hbrWallp = NULL;
        }
        SetRect(&_rcWp, 0, 0, 0, 0);
        SetRect(&_rcBitmapWp, 0, 0, 0, 0);

        String wallpaper_path = JCFG2("JS_DESKTOP", "wallpaper").ToString();
        _fStyleWallp = JCFG2("JS_DESKTOP", "wallpaperstyle").ToInt();
        ExpandEnvironmentStrings(wallpaper_path, _szBMPName, MAX_PATH);
        int x, y;
        _hbmWallp = SHLoadDIBitmap(_szBMPName, &x, &y);
        if (_hbmWallp) {
            _rcBitmapWp.right = x;
            _rcBitmapWp.bottom = y;
        }
    }

    if (_hbmWallp) {
        // v0.7.21: skip the full-screen stretch when the screen size
        // has not changed since the last one (display-change storms
        // and work-area notifications re-enter here repeatedly).
        static int s_wpW = 0, s_wpH = 0;
        int cw = GetSystemMetrics(SM_CXSCREEN);
        int ch = GetSystemMetrics(SM_CYSCREEN);
        if (!fInitial && _hbrWallp && cw == s_wpW && ch == s_wpH) {
            LeaveCriticalSection(&wpcs);
            return TRUE;
        }
        s_wpW = cw;
        s_wpH = ch;
        HBITMAP hbmp = StretchWallpaper();
        if (_hbrWallp) DeleteObject(_hbrWallp);
        _hbrWallp = CreatePatternBrush(hbmp);
        if (hbmp != _hbmWallp) DeleteObject(hbmp);
    }
    LeaveCriticalSection(&wpcs);

    // need to repaint whole thing, so invalidate entire desktop window
    //InvalidateRect(_hwnd, NULL, TRUE);
    return TRUE;
}

static void DrawDesktopWallpaper(HDC hdc, HBRUSH hbrWallp, RECT rc, RECT work_area, RECT rcWp = { 0,0,0,0 })
{
    RECT rc1 = { 0,0,0,0 }, rc2 = { 0,0,0,0 };
    if (rc.top >= work_area.bottom && rc.bottom >= work_area.bottom) {
        rc2 = rc;
    }
    else if (rc.bottom > work_area.bottom) {
        rc1 = rc;rc2 = rc;
        rc1.bottom = work_area.bottom;
        rc2.top = work_area.bottom + 1;
    } else {
        rc1 = rc;
    }

    if (rc1.top != 0 || rc1.bottom != 0) {
        SetBrushOrgEx(hdc, rcWp.left - rc.left, rcWp.top - rc.top, NULL);
        FillRect(hdc, &rc1, hbrWallp);
    }

    if (rc2.top != 0 || rc2.bottom != 0) {
        SetBrushOrgEx(hdc, rcWp.left, rcWp.top, NULL);
        FillRect(hdc, &rc2, hbrWallp);
    }
}

void DesktopShellView::DrawDesktopBkgnd(HDC hdc)
{
    RECT rc;
    GetClipBox(hdc, &rc);
    EnterCriticalSection(&wpcs);
    if (!_hbrWallp || _fStyleWallp == STYLE_WP_CENTER) {
        HBRUSH hBkBrush = CreateSolidBrush(DESKTOP_BKCOLOR());
        FillRect(hdc, &rc, hBkBrush);
        DeleteObject(hBkBrush);
    }

    if (_hbrWallp) {
        if (_fStyleWallp == STYLE_WP_CENTER) {
            if ((rc.right >= _rcWp.left && rc.bottom >= _rcWp.top) &&
                (rc.left <= _rcWp.right && rc.top <= _rcWp.bottom)) {
                DrawDesktopWallpaper(hdc, _hbrWallp, rc, _work_area, _rcWp);
            }
        } else {
            DrawDesktopWallpaper(hdc, _hbrWallp, rc, _work_area);
        }
    }
    LeaveCriticalSection(&wpcs);
}

static BOOL UpdateWallpaper()
{
    static TCHAR lastWPPath[MAX_PATH] = { 0 };
    TCHAR wpPath[MAX_PATH] = { 0 };
    if (!SystemParametersInfo(SPI_GETDESKWALLPAPER, MAX_PATH, wpPath, 0)) return FALSE;
    if (lstrcmpi(lastWPPath, wpPath) == 0) return FALSE;
    lstrcpy(lastWPPath, wpPath);
    LOG(lastWPPath);
    String strWallpaper(wpPath);
    SET_JCFG2("JS_DESKTOP", "wallpaper") = strWallpaper;
    return TRUE;
}

LRESULT DesktopShellView::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    switch (nmsg) {
    case WM_TIMER: {
        UINT tid = (UINT)wparam;
        if (tid == ID_TIMER_ADJUST_ICONPOSITION) {
            KillTimer(_hwnd, tid);
            if (_hwndListView) {
                PositionIcons();
                return 0;
            }
        }
        return super::WndProc(nmsg, wparam, lparam);
    }
    case WM_SETTINGCHANGE: {
        if (!HandleEnvChangeBroadcast(lparam)) {
            switch (wparam) {
            case SPI_SETWORKAREA: {
                RECT work_area;
                SystemParametersInfo(SPI_GETWORKAREA, 0, &work_area, 0);
                // v0.7.21: work-area arrives via two channels per
                // display change; unchanged means no re-arrange.
                if (memcmp(&_work_area, &work_area, sizeof(RECT)) == 0)
                    break;
                _work_area = work_area;
                ListView_SetWorkAreas(_hwndListView, 1, &work_area);
                ArrangeIcons();
                break;
            }
            case SPI_SETDESKWALLPAPER:
                //I don't know why get this message twice
                if (!UpdateWallpaper()) return 0;
                LoadWallpaper(TRUE);
                break;
            }
        }
        //make cause WM_ERASEBKGND after wallpaper changed
        return super::WndProc(nmsg, wparam, lparam);
    }
    case WM_DISPLAYCHANGE: {
        LoadWallpaper(FALSE);
        if (JCFG_TB(2, "notaskbar").ToBool() == TRUE) {
            NotifySetWorkArea();
        }
        ArrangeIcons();
        return super::WndProc(nmsg, wparam, lparam);
    }
    case WM_ERASEBKGND:
        DrawDesktopBkgnd((HDC)wparam);
        break;
    case WM_CONTEXTMENU:
        if (!DoContextMenu(GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)))
            DoDesktopContextMenu(GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam));
        break;

    case PM_SET_ICON_ALGORITHM:
        _icon_algo = (int)wparam;
        PositionIcons();
        break;

    case PM_GET_ICON_ALGORITHM:
        return _icon_algo;

    case WM_MBUTTONDBLCLK:
        /* Imagelist icons are missing if MainFrame::Create() is called directly from here!
        explorer_show_frame(SW_SHOWNORMAL); */
        PostMessage(g_Globals._hwndDesktop, nmsg, wparam, lparam);
        break;
    default:
        return super::WndProc(nmsg, wparam, lparam);
    }

    return 0;
}

int DesktopShellView::Command(int id, int code)
{
    switch (id) {
    case ID_REFRESH:
        Refresh();
        break;
    default:
        return super::Command(id, code);
    }

    return 0;
}

int DesktopShellView::Notify(int id, NMHDR *pnmh)
{
    return super::Notify(id, pnmh);
}

bool DesktopShellView::DoContextMenu(int x, int y)
{
    IDataObject *selection;

    HRESULT hr = _pShellView->GetItemObject(SVGIO_SELECTION, IID_IDataObject, (void **)&selection);
    if (FAILED(hr))
        return false;

    PIDList pidList;

    hr = pidList.GetData(selection);
    if (FAILED(hr)) {
        selection->Release();
#ifdef _DEBUG
        CHECKERROR(hr);
#endif
        return false;
    }

    LPIDA pida = pidList;
    if (!pida->cidl) {
        selection->Release();
        return false;
    }

    LPCITEMIDLIST parent_pidl = (LPCITEMIDLIST)((LPBYTE)pida + pida->aoffset[0]);

    LPCITEMIDLIST *apidl = (LPCITEMIDLIST *) alloca(pida->cidl * sizeof(LPCITEMIDLIST));

    for (int i = pida->cidl; i > 0; --i)
        apidl[i - 1] = (LPCITEMIDLIST)((LPBYTE)pida + pida->aoffset[i]);

    hr = ShellFolderContextMenu(ShellFolder(parent_pidl), _hwnd, pida->cidl, apidl, x, y, _cm_ifs, _pShellView);

    selection->Release();

    if (SUCCEEDED(hr)) {
        //refresh();
    } else {
#ifdef _DEBUG
        CHECKERROR(hr);
#endif
    }

    return true;
}

static HRESULT DoInvokeCommand(HWND hwnd, IContextMenu *pcm, UINT idCmd)
{
    static char sDesktopPath[MAX_PATH + 1] = {0};
    if (sDesktopPath[0] == '\0') {
        SHGetSpecialFolderPathA(0, sDesktopPath, CSIDL_DESKTOPDIRECTORY, FALSE);
    }
    CMINVOKECOMMANDINFO cmi = { 0 };
    cmi.cbSize = sizeof(CMINVOKECOMMANDINFO);
    cmi.fMask = CMIC_MASK_PTINVOKE;
    if (GetKeyState(VK_CONTROL) < 0) cmi.fMask |= CMIC_MASK_CONTROL_DOWN;
    if (GetKeyState(VK_SHIFT) < 0) cmi.fMask |= CMIC_MASK_SHIFT_DOWN;
    cmi.hwnd = hwnd;
    cmi.lpVerb = (LPCSTR)(INT_PTR)(idCmd - FCIDM_SHVIEWFIRST);
    cmi.lpDirectory = sDesktopPath;
    cmi.nShow = SW_SHOWNORMAL;

    HRESULT hr = pcm->InvokeCommand(&cmi);
    MicpeFileOpsLog(L"desktop background invoke id=%u hr=0x%08lx", idCmd, hr);
    return hr;
}

POINT DesktopShellView::GetMenuCursorPos()
{
    return _menu_pt;
}

void DesktopShellView::SetMenuCursorPos(LONG x, LONG y)
{
    _menu_pt = { x, y };
}

void AddClassKeyToArray(const TCHAR *szClass, HKEY *array, UINT *cKeys)
{
    if (*cKeys >= 16)
        return;

    HKEY hkey;
    LSTATUS result = RegOpenKeyEx(HKEY_CLASSES_ROOT, szClass, 0, KEY_READ | KEY_QUERY_VALUE, &hkey);
    if (result != ERROR_SUCCESS)
        return;

    array[*cKeys] = hkey;
    *cKeys += 1;
}

HRESULT CreateDefaultContextMenu(HWND hwnd, IContextMenu **ppcm, HKEY *aKeys, UINT cKeys)
{
    DEFCONTEXTMENU dcm;
    dcm.hwnd = hwnd;
    dcm.pcmcb = NULL;
    dcm.pidlFolder = NULL;
    dcm.psf = DesktopFolder().get();
    dcm.cidl = 0;
    dcm.apidl = NULL;
    dcm.cKeys = cKeys;
    dcm.aKeys = aKeys;
    dcm.punkAssociationInfo = NULL;
    return SHCreateDefaultContextMenu(&dcm, IID_IContextMenu, (void **)ppcm);
}

HMENU DesktopShellView::GetShellViewContextMenu()
{
    CtxMenuInterfaces *pcm_ifs = _pcmMap[TEXT("SV")];
    IContextMenu *pcm = NULL;
    HMENU hmenu = CreatePopupMenu();
    if (!hmenu) {
        return NULL;
    }

    HRESULT hr = -1;
    String cm = JCFG2_DEF("JS_DESKTOP", "ContextMenu", TEXT("")).ToString();
    if (cm.empty()) {
        hr = _pShellView->GetItemObject(SVGIO_BACKGROUND, IID_IContextMenu, (LPVOID *)&pcm);
    } else if (cm == TEXT("view")) {
        hr = _pShellView->GetItemObject(SVGIO_FLAG_VIEWORDER, IID_IContextMenu, (LPVOID *)&pcm);
    } else if (cm == TEXT("basic")) {
        hr = DesktopFolder()->CreateViewObject(_hwnd, IID_IContextMenu, (LPVOID *)&pcm);
    } else if (cm == TEXT("origin")) {
        hr = DesktopFolder()->GetUIObjectOf(_hwnd, 0, NULL, IID_IContextMenu, NULL, (LPVOID*)&pcm);
    }
    if (cm == TEXT("none") || FAILED(hr)) {
        DestroyMenu(hmenu);
        return NULL;
    }
    pcm = pcm_ifs->query_interfaces(pcm);
    hr = pcm->QueryContextMenu(hmenu, 0, FCIDM_SHVIEWFIRST, FCIDM_SHVIEWLAST - 1, CMF_NORMAL | CMF_EXTENDEDVERBS);
    if (FAILED(hr)) {
        pcm_ifs->reset();
        pcm->Release();
        DestroyMenu(hmenu);
        return NULL;
    }
    return hmenu;
}

HMENU DesktopShellView::GetNewCascadeContextMenu()
{
    HKEY hKeys[16];
    UINT cKeys = 0;
    CtxMenuInterfaces *pcm_ifs = _pcmMap[TEXT("New")];
    IContextMenu *pcm = NULL;

    String menukey = JCFG3_DEF("JS_DESKTOP", "cascademenu", "MicpeNew", TEXT("")).ToString();
    if (menukey == TEXT("")) {
        // Legacy config key (pre-rename): still honored so older
        // MICPEShellthemes.mic files keep their New cascade.
        menukey = JCFG3_DEF("JS_DESKTOP", "cascademenu", "WinXNew", TEXT("")).ToString();
    }
    if (menukey == TEXT("")) {
        return NULL;
    }

    HMENU hmenu = CreatePopupMenu();
    if (!hmenu) {
        return NULL;
    }

    AddClassKeyToArray(menukey.c_str(), hKeys, &cKeys);
    HRESULT hr = CreateDefaultContextMenu(_hwnd, &pcm, hKeys, cKeys);
    if (FAILED(hr)) {
        DestroyMenu(hmenu);
        return NULL;
    }
    pcm = pcm_ifs->query_interfaces(pcm);
    hr = pcm->QueryContextMenu(hmenu, 0, FCIDM_SHVIEWFIRST, FCIDM_SHVIEWLAST - 1, CMF_NORMAL | CMF_ITEMMENU | CMF_ASYNCVERBSTATE | CMF_SYNCCASCADEMENU);
    if (FAILED(hr)) {
        pcm_ifs->reset();
        pcm->Release();
        DestroyMenu(hmenu);
        return NULL;
    }
    return hmenu;
}

void PrintMenuInfo(HMENU hmenu, IContextMenu *pcm, const TCHAR *space)
{
    MENUITEMINFO mmi = {0};
    mmi.cbSize = sizeof(MENUITEMINFO);
    mmi.fMask = MIIM_ID | MIIM_SUBMENU;
    int count = GetMenuItemCount(hmenu);
    TCHAR verbbuffer[MAX_PATH + 1] = { 0 };
    TCHAR namebuffer[MAX_PATH + 1] = { 0 };
    for (int i = 0; i < count; i++)
    {
        if (GetMenuItemInfo(hmenu, i, TRUE, &mmi)) {
            pcm->GetCommandString(mmi.wID - FCIDM_SHVIEWFIRST, GCS_VERBW, NULL, (char *)verbbuffer, MAX_PATH);
            GetMenuString(hmenu, mmi.wID, namebuffer, MAX_PATH, MF_BYCOMMAND);
            _log_(FmtString(TEXT("%s%d |%s|%s| %x"), space, mmi.wID, verbbuffer, namebuffer, mmi.hSubMenu));
            if (mmi.hSubMenu) {
                PrintMenuInfo(mmi.hSubMenu, pcm, L" ");
            }
        }
    }
}

#define FCIDM_WINXNEW 2001

void SetNewSubMenu(HMENU hmenu, HMENU hnewmenu, IContextMenu *pcm)
{
    MENUITEMINFO mmi = { 0 };
    mmi.cbSize = sizeof(MENUITEMINFO);
    mmi.fMask = MIIM_ID | MIIM_SUBMENU;
    int count = GetMenuItemCount(hmenu);
    TCHAR verbbuffer[MAX_PATH + 1] = { 0 };
    TCHAR namebuffer[MAX_PATH + 1] = { 0 };
    for (int i = 0; i < count; i++)
    {
        GetMenuItemInfo(hmenu, i, TRUE, &mmi);
        if (mmi.hSubMenu) {
            pcm->GetCommandString(mmi.wID - FCIDM_SHVIEWFIRST, GCS_VERBW, NULL, (char *)verbbuffer, MAX_PATH);
            if (wcscmp(verbbuffer, TEXT("MicpeNew")) == 0 || wcscmp(verbbuffer, TEXT("WinXNew")) == 0) {
                Shell_MergeMenus(mmi.hSubMenu, hnewmenu, 1, FCIDM_WINXNEW, 0xffff, 0);
                RemoveMenu(mmi.hSubMenu, 0, MF_BYPOSITION);
                break;
                /*
                DestroyMenu(mmi.hSubMenu);
                mmi.hSubMenu = hnewmenu;
                SetMenuItemInfo(hmenu, i, TRUE, &mmi);
                */
            }
        }
    }
}

void SetSubMenuMap(HMENU hmenu, CtxMenuInterfaces *pcm_ifs, map<HMENU, CtxMenuInterfaces *> *pcmMenuMap, int index)
{
    MENUITEMINFO mmi = { 0 };
    mmi.cbSize = sizeof(MENUITEMINFO);
    mmi.fMask = MIIM_ID | MIIM_SUBMENU;
    int count = GetMenuItemCount(hmenu);
    for (int i = index; i < count; i++)
    {
        GetMenuItemInfo(hmenu, i, TRUE, &mmi);
        if (mmi.hSubMenu) {
            (*pcmMenuMap)[mmi.hSubMenu] = pcm_ifs;
        }
    }
}

CtxMenuInterfaces *DesktopShellView::MenuIfsResolver(HMENU hmenu, void *ctx)
{
    DesktopShellView *view = (DesktopShellView *)ctx;
    map<HMENU, CtxMenuInterfaces *>::iterator it = view->_pcmMenuMap.find(hmenu);
    if (it != view->_pcmMenuMap.end())
        return it->second;
    return &view->_cm_ifs;
}


// v0.7.6: the shell view's desktop-background menu carries the
// system "Display settings" / "Personalize" verbs. In the PE
// image their shell32 MUI strings fall back to English
// (Display/Personalize) and their ms-settings: targets do not
// exist, so they sat beside our own Chinese 个性化 entry as
// broken duplicates. Remove the system items (matched by
// canonical verb, with the English/Chinese display texts as a
// belt-and-braces fallback) and let our own 显示设置/个性化
// entries below own those actions. Removals are logged to
// micpe-open.log for the builder-side MUI reconciliation.
// 503 field report: the menu also carries the system
// "在此处打开 Powershell 窗口" verb; PE has no PowerShell, so
// that item is removed here too (canonical verb or display
// text containing "powershell", case-insensitive). Removal is
// at HMENU level, so the classic fallback menu is clean too.
static void MicpeRemoveSystemDisplayVerbs(HMENU hmenu, IContextMenu *pcm)
{
    if (!hmenu || !pcm)
        return;
    int removed = 0;
    int removedPowershell = 0;
    for (int i = GetMenuItemCount(hmenu) - 1; i >= 0; --i) {
        MENUITEMINFO mii = { 0 };
        mii.cbSize = sizeof(mii);
        mii.fMask = MIIM_ID | MIIM_FTYPE | MIIM_STRING;
        if (!GetMenuItemInfo(hmenu, i, TRUE, &mii))
            continue;
        if (mii.fType & MFT_SEPARATOR)
            continue;
        bool drop = false;
        bool dropPowershell = false;
        if (mii.wID >= FCIDM_SHVIEWFIRST && mii.wID < FCIDM_SHVIEWLAST) {
            WCHAR verb[MAX_PATH] = { 0 };
            if (SUCCEEDED(pcm->GetCommandString(mii.wID - FCIDM_SHVIEWFIRST, GCS_VERBW,
                                                NULL, (char *)verb, MAX_PATH)) && verb[0]) {
                if (!_wcsicmp(verb, L"personalize") || !_wcsicmp(verb, L"display"))
                    drop = true;
                if (StrStrIW(verb, L"powershell"))
                    dropPowershell = true;
            }
        }
        if ((!drop || !dropPowershell) && mii.cch > 0) {
            std::vector<TCHAR> buf(mii.cch + 2, 0);
            mii.dwTypeData = buf.data();
            mii.cch = (UINT)buf.size();
            if (GetMenuItemInfo(hmenu, i, TRUE, &mii)) {
                String text = buf.data();
                // strip the access-key marker for comparison
                String clean;
                for (size_t k = 0; k < text.size(); ++k) {
                    if (text[k] == TEXT('&') && k + 1 < text.size() && text[k + 1] != TEXT('&'))
                        continue;
                    clean += text[k];
                }
                if (!_tcsicmp(clean.c_str(), TEXT("Personalize")) ||
                    !_tcsicmp(clean.c_str(), TEXT("Display")) ||
                    !_tcsicmp(clean.c_str(), TEXT("Display settings")) ||
                    clean == TEXT("个性化") || clean == TEXT("显示设置"))
                    drop = true;
                if (StrStrI(clean.c_str(), TEXT("powershell")))
                    dropPowershell = true;
            }
        }
        if ((drop || dropPowershell) && DeleteMenu(hmenu, i, MF_BYPOSITION)) {
            if (dropPowershell && !drop)
                ++removedPowershell;
            else
                ++removed;
        }
    }
    {
        TCHAR path[MAX_PATH];
        if (GetTempPath(MAX_PATH, path)) {
            String logPath = String(path) + TEXT("micpe-open.log");
            FILE *f = NULL;
            if (_tfopen_s(&f, logPath.c_str(), TEXT("a")) == 0 && f) {
                fprintf(f, "desktop-menu removed system display/personalize items=%d\n", removed);
                fprintf(f, "desktop-menu removed powershell items=%d\n", removedPowershell);
                fclose(f);
            }
        }
    }
}

HRESULT DesktopShellView::DoDesktopContextMenu(int x, int y)
{
    CtxMenuInterfaces cmSV_ifs;
    CtxMenuInterfaces cmNew_ifs;

    _pcmMap[TEXT("SV")] = &cmSV_ifs;
    _pcmMap[TEXT("New")] = &cmNew_ifs;
    HMENU hmenu = NULL, hmenuSV = NULL, hmenuNew = NULL;
    
    hmenuSV = GetShellViewContextMenu();
    if (!hmenuSV) {
        return S_FALSE;
    }
    _cm_ifs = cmSV_ifs;

#if _DEBUG
    _log_(TEXT("SV"));
    PrintMenuInfo(hmenuSV, cmSV_ifs._pctxmenu, L"");
#endif

    if (JCFG3_DEF("JS_DESKTOP", "cascademenu", "MicpeNew", TEXT("")).ToString() != TEXT("") || JCFG3_DEF("JS_DESKTOP", "cascademenu", "WinXNew", TEXT("")).ToString() != TEXT("")) {
        hmenuNew = GetNewCascadeContextMenu();
        if (!hmenuNew) {
            // MICPE-Shell: a missing New registry cascade (common in
            // a minimal PE) must not take the whole desktop context menu
            // down with it; continue without the cascade.
        } else {
        _pcmMenuMap[hmenuNew] = &cmNew_ifs;

#if _DEBUG
        _log_(FmtString(TEXT("NewMenu 0x%x"), hmenuNew));
        _log_(TEXT("New"));
        PrintMenuInfo(hmenuNew, cmNew_ifs._pctxmenu, L"");
#endif

        SetNewSubMenu(hmenuSV, hmenuNew, cmSV_ifs._pctxmenu);
        }
    }

    hmenu = hmenuSV;

    SetMenuCursorPos(x, y);
    SetMenuDefaultItem(hmenu, -1, FALSE);
    // MICPE-Shell: desktop-background 显示设置/个性化 entries.
    // FCIDM_SHVIEWLAST is outside the id range handed to
    // QueryContextMenu (which ends at FCIDM_SHVIEWLAST - 1), so
    // it cannot collide with shell verbs; 显示设置 takes the
    // next id and is matched before the FCIDM_WINXNEW branch.
    MicpeRemoveSystemDisplayVerbs(hmenu, cmSV_ifs._pctxmenu);
    AppendMenu(hmenu, MF_SEPARATOR, 0, NULL);
    AppendMenu(hmenu, 0, FCIDM_SHVIEWLAST + 1, TEXT("显示设置"));
    AppendMenu(hmenu, 0, FCIDM_SHVIEWLAST, TEXT("个性化"));
    if (GetKeyState(VK_SHIFT) < 0) {
        AppendMenu(hmenu, 0, FCIDM_SHVIEWLAST - 1, ResString(IDS_ABOUT_EXPLORER));
    }
    UINT idCmd = MicpeTrackWin11Menu(hmenu, x, y, _hwnd, MenuIfsResolver, this, FCIDM_SHVIEWFIRST);

    if (idCmd == FCIDM_SHVIEWLAST + 1) {
        SetMenuCursorPos(-1, -1);
        MicpeLaunchSettings(_hwnd, TEXT("display"));
    } else if (idCmd == FCIDM_SHVIEWLAST) {
        SetMenuCursorPos(-1, -1);
        MicpeLaunchSettings(_hwnd, TEXT("personalization"));
    } else if (idCmd == FCIDM_SHVIEWLAST - 1) {
        SetMenuCursorPos(-1, -1);
        explorer_about(_hwnd);
    } else if (idCmd && idCmd < FCIDM_WINXNEW && _cm_ifs._pctxmenu &&
               ([](IContextMenu *pcm, UINT id) {
                    WCHAR verb[MAX_PATH] = {0};
                    if (FAILED(pcm->GetCommandString(id - FCIDM_SHVIEWFIRST, GCS_VERBW, NULL, (char *)verb, MAX_PATH)))
                        return false;
                    return _wcsicmp(verb, L"paste") == 0 || _wcsicmp(verb, L"undo") == 0;
                })(_cm_ifs._pctxmenu, idCmd)) {
        // 503: background paste/undo are ours (shell copy engine /
        // undo stack do not exist in the PE)
        WCHAR verb[MAX_PATH] = {0};
        _cm_ifs._pctxmenu->GetCommandString(idCmd - FCIDM_SHVIEWFIRST, GCS_VERBW, NULL, (char *)verb, MAX_PATH);
        MicpeFileOpsLog(L"desktop background fileops-intercept verb='%s'", verb);
        if (_wcsicmp(verb, L"paste") == 0) {
            WCHAR desk[MAX_PATH] = {0};
            SHGetSpecialFolderPathW(_hwnd, desk, CSIDL_DESKTOPDIRECTORY, FALSE);
            MicpeFileOpsPaste(_hwnd, desk);
        } else {
            MicpeFileOpsUndo(_hwnd);
        }
        if (_pShellView) _pShellView->Refresh();
        SetMenuCursorPos(-1, -1);
    } else if (idCmd) {
        IContextMenu *pcm = _cm_ifs._pctxmenu;
        String menuname;
        WCHAR namebuffer[MAX_PATH + 1] = { 0 };
        if (idCmd >= FCIDM_WINXNEW) {
            pcm = cmNew_ifs._pctxmenu;
            idCmd -= FCIDM_WINXNEW;
        }
        DoInvokeCommand(_hwnd, pcm, idCmd);
        if (pcm != cmNew_ifs._pctxmenu) {
            SetMenuCursorPos(-1, -1);
        }
    }

    _pcmMap.clear();
    _pcmMenuMap.clear();
    _cm_ifs._pctxmenu->Release();
    if (cmNew_ifs._pctxmenu) cmNew_ifs._pctxmenu->Release();

    DestroyMenu(hmenu);
    if (hmenuNew) DestroyMenu(hmenuNew);

    return S_OK;
}


#define ARRANGE_BORDER_DOWN  8
#define ARRANGE_BORDER_HV    9
#define ARRANGE_ROUNDABOUT  10

static const POINTS s_align_start[] = {
    {0, 0}, // left/top
    {0, 0},
    {1, 0}, // right/top
    {1, 0},
    {0, 1}, // left/bottom
    {0, 1},
    {1, 1}, // right/bottom
    {1, 1},

    {0, 0}, // left/top
    {0, 0},
    {0, 0}
};

static const POINTS s_align_dir1[] = {
    { 0, +1},   // down
    { +1,  0},  // right
    { -1,  0},  // left
    { 0, +1},   // down
    { 0, -1},   // up
    { +1,  0},  // right
    { -1,  0},  // left
    { 0, -1},   // up

    { 0, +1},   // down
    { +1,  0},  // right
    { +1,  0}   // right
};

static const POINTS s_align_dir2[] = {
    { +1,  0},  // right
    { 0, +1},   // down
    { 0, +1},   // down
    { -1,  0},  // left
    { +1,  0},  // right
    { 0, -1},   // up
    { 0, -1},   // up
    { -1,  0},  // left

    { +1,  0},  // right
    { 0, +1},   // down
    { 0, +1}    // down
};

typedef pair<int, int> IconPos;
typedef map<IconPos, int> IconMap;

// v0.7.5: vertical room a two-line desktop label needs under its
// icon, measured from the ListView font. The old fixed 75x75 cell
// left only 27px under a 48px icon, so two-line titles overflowed
// onto the icon below and titles covered icons.
static int MicpeDesktopLabelReserve(HWND hwndListView)
{
    int lineH = 15;
    HFONT font = (HFONT)SendMessage(hwndListView, WM_GETFONT, 0, 0);
    HDC dc = GetDC(hwndListView);
    if (dc) {
        HGDIOBJ oldFont = font ? SelectObject(dc, font) : NULL;
        TEXTMETRIC tm;
        if (GetTextMetrics(dc, &tm) && tm.tmHeight > 0)
            lineH = tm.tmHeight + tm.tmExternalLeading;
        if (oldFont)
            SelectObject(dc, oldFont);
        ReleaseDC(hwndListView, dc);
    }
    if (lineH < 10)
        lineH = 10;
    return 2 * lineH + DPI_SY(6);
}

void DesktopShellView::ArrangeIcons()
{
    if (!_hwndListView)
        return;
    int iconSize = JCFG2_DEF("JS_DESKTOP", "iconsize", 48).ToInt();
    if (iconSize <= 0)
        iconSize = 48;
    // Win11 desktop grid cell: icon + ~27px side padding wide
    // (48 -> 75), and icon + two label lines tall so titles sit
    // under their icon without covering the next row.
    int cx = iconSize + DPI_SX(27);
    int cy = iconSize + MicpeDesktopLabelReserve(_hwndListView);
    ListView_SetIconSpacing(_hwndListView, cx, cy);
    ListView_SetExtendedListViewStyleEx(_hwndListView, LVS_EX_SNAPTOGRID, LVS_EX_SNAPTOGRID);
    ListView_Arrange(_hwndListView, LVA_ALIGNLEFT);
    ListView_Arrange(_hwndListView, LVA_SNAPTOGRID);
    LOG(FmtString(TEXT("desktop icons arranged: icon=%d spacing=%dx%d"), iconSize, cx, cy));
}

POINT DesktopShellView::SnapToGrid(POINT pt)
{
    if (!_hwndListView)
        return pt;
    DWORD spacing = ListView_GetItemSpacing(_hwndListView, FALSE);
    int cx = LOWORD(spacing);
    int cy = HIWORD(spacing);
    if (cx <= 0 || cy <= 0)
        return pt;
    int iconW = GetSystemMetrics(SM_CXICON);
    int iconH = GetSystemMetrics(SM_CYICON);
    HIMAGELIST himl = ListView_GetImageList(_hwndListView, LVSIL_NORMAL);
    if (himl)
        ImageList_GetIconSize(himl, &iconW, &iconH);
    int xoffset = (cx - iconW) / 2;
    // v0.7.5: centre icon+label in the cell, not the icon alone,
    // so the two-line title stays inside its own cell.
    int yoffset = (cy - iconH - MicpeDesktopLabelReserve(_hwndListView)) / 2;
    if (yoffset < 0)
        yoffset = 0;
    int col = (pt.x - xoffset + cx / 2) / cx;
    int row = (pt.y - yoffset + cy / 2) / cy;
    if (col < 0)
        col = 0;
    if (row < 0)
        row = 0;
    pt.x = col * cx + xoffset;
    pt.y = row * cy + yoffset;
    return pt;
}

void DesktopShellView::PositionIcons(int dir)
{
    DWORD spacing = ListView_GetItemSpacing(_hwndListView, FALSE);

    RECT work_area;
    SystemParametersInfo(SPI_GETWORKAREA, 0, &work_area, 0);

    const POINTS &dir1 = s_align_dir1[_icon_algo];
    const POINTS &dir2 = s_align_dir2[_icon_algo];
    const POINTS &start_pos = s_align_start[_icon_algo];

    int dir_x1 = dir1.x;
    int dir_y1 = dir1.y;
    int dir_x2 = dir2.x;
    int dir_y2 = dir2.y;

    int cx = LOWORD(spacing);
    int cy = HIWORD(spacing);

    int dx1 = dir_x1 * cx;
    int dy1 = dir_y1 * cy;
    int dx2 = dir_x2 * cx;
    int dy2 = dir_y2 * cy;

    // MICPE-Shell v0.5.1: center on the actual image-list icon size
    // (the configured 48px), not SM_CXICON (32px). The old offset
    // misplaced icons and their label edit rectangles in the PE.
    int iconW = GetSystemMetrics(SM_CXICON);
    int iconH = GetSystemMetrics(SM_CYICON);
    HIMAGELIST himl = ListView_GetImageList(_hwndListView, LVSIL_NORMAL);
    if (himl)
        ImageList_GetIconSize(himl, &iconW, &iconH);
    int xoffset = (cx - iconW) / 2;
    // v0.7.5: centre icon+label in the cell (see SnapToGrid).
    int yoffset = (cy - iconH - MicpeDesktopLabelReserve(_hwndListView)) / 2;
    if (yoffset < 0)
        yoffset = 0;

    int start_x = start_pos.x * (work_area.right - cx) + xoffset;
    int start_y = start_pos.y * (work_area.bottom - cy) + yoffset;

    int x = start_x;
    int y = start_y;

    int all = ListView_GetItemCount(_hwndListView);
    if (all == 0) return; //no icon


    /* disable default allignment */
    // SetWindowStyle(_hwndListView, GetWindowStyle(_hwndListView)&~LVS_ALIGNMASK);//|LVS_ALIGNTOP|LVS_AUTOARRANGE);
    /* remove LVS_EX_SNAPTOGRID externded style before call SetItemPosition32 */
    DWORD ext_style = ListView_GetExtendedListViewStyle(_hwndListView);

    BOOL n = ext_style & LVS_EX_SNAPTOGRID;
    if ((ext_style & LVS_EX_SNAPTOGRID) == LVS_EX_SNAPTOGRID) {
        ListView_SetExtendedListViewStyle(_hwndListView, ext_style & ~LVS_EX_SNAPTOGRID);
    }

    int i1, i2;

    if (dir > 0) {
        i1 = 0;
        i2 = all;
    } else {
        i1 = all - 1;
        i2 = -1;
    }

    IconMap pos_idx;
    int cnt = 0;
    int xhv = start_x;
    int yhv = start_y;

    for (int idx = i1; idx != i2; idx += dir) {
        pos_idx[IconPos(y, x)] = idx;

        if (_icon_algo == ARRANGE_BORDER_DOWN) {
            if (++cnt & 1)
                x = work_area.right - x - cx + 2 * xoffset;
            else {
                y += dy1;

                if (y + cy - 2 * yoffset > work_area.bottom) {
                    y = start_y;
                    start_x += dx2;
                    x = start_x;
                }
            }

            continue;
        } else if (_icon_algo == ARRANGE_BORDER_HV) {
            if (++cnt & 1)
                x = work_area.right - x - cx + 2 * xoffset;
            else if (cnt & 2) {
                yhv += cy;
                y = yhv;
                x = start_x;

                if (y + cy - 2 * yoffset > work_area.bottom) {
                    start_x += cx;
                    xhv = start_x;
                    x = xhv;
                    start_y += cy;
                    yhv = start_y;
                    y = yhv;
                }
            } else {
                xhv += cx;
                x = xhv;
                y = start_y;

                if (x + cx - 2 * xoffset > work_area.right) {
                    start_x += cx;
                    xhv = start_x;
                    x = xhv;
                    start_y += cy;
                    yhv = start_y;
                    y = yhv;
                }
            }

            continue;
        } else if (_icon_algo == ARRANGE_ROUNDABOUT) {

            ///@todo

        }

        x += dx1;
        y += dy1;

        if (x < 0 || x + cx - 2 * xoffset > work_area.right) {
            x = start_x;
            y += dy2;
        } else if (y < 0 || y + cy - 2 * yoffset > work_area.bottom) {
            y = start_y;
            x += dx2;
        }
    }

    for (IconMap::const_iterator it = pos_idx.begin(); it != pos_idx.end(); ++it) {
        const IconPos &pos = it->first;

        ListView_SetItemPosition32(_hwndListView, it->second, pos.second, pos.first);
    }

    if ((ext_style & LVS_EX_SNAPTOGRID) == LVS_EX_SNAPTOGRID) {
        ListView_SetExtendedListViewStyle(_hwndListView, ext_style);
    }
    //ListView_RedrawItems(_hwndListView, 0,all - 1);
    //UpdateWindow(_hwndListView);
}
