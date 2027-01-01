/*
 * Copyright 2003, 2004 Martin Fuchs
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
// desktopbar.cpp
//
// Martin Fuchs, 22.08.2003
//


#include <precomp.h>
#include <uxtheme.h>
#include <math.h> // cosf/sinf for the status-cluster glyph arcs
#pragma comment(lib, "uxtheme.lib")

#include "../resource.h"

#include "desktopbar.h"
#include "../micpe/micpe_components.h"
#include "../micpe/win11startmenu.h"
#include "taskbar.h"
#include "startmenu.h"
#include "traynotify.h"
#include "quicklaunch.h"

#include "../dialogs/settings.h"


// ---------------------------------------------------------------------------
// MICPE-Shell v0.7.0: Win11 taskbar visual layer shared helpers.
// The visual layer only re-skins DesktopBar/TaskBar/NotifyArea; the
// tray protocol (SHELLTRAYDATA), AppBar work-area reservation, window
// tracking and hotkeys stay with the core owners below. All colors
// derive from JS_THEME/JS_TASKBAR tokens (defect #12: no hard-coded
// dark RGB values); hotkeys stay core-registered (defect #14).
// ---------------------------------------------------------------------------

bool MicpeTaskbarWin11()
{
    return JCFG2_DEF("JS_TASKBAR", "style", TEXT("win11")).ToString().compare(TEXT("win11")) == 0;
}

bool MicpeTaskbarCenter()
{
    return JCFG2_DEF("JS_TASKBAR", "alignment", TEXT("center")).ToString().compare(TEXT("center")) == 0;
}

// v0.7.1: task buttons default to the Win11 merged form (icon only,
// no title text). JS_TASKBAR.show_labels=true restores titled
// buttons (still collapsing to icon-only when space runs out).
bool MicpeTaskbarShowLabels()
{
    return JCFG2_DEF("JS_TASKBAR", "show_labels", false).ToBool() != FALSE;
}

COLORREF MicpeTaskbarHoverColor()
{
    return MicpeBlendColor(TASKBAR_BKCOLOR(), TASKBAR_TEXTCOLOR(), 10);
}

COLORREF MicpeTaskbarPressedColor()
{
    return MicpeBlendColor(TASKBAR_BKCOLOR(), THEME_ACCENT(), 20);
}

int MicpeTaskbarBtnSize()
{
    return DPI_SX(40);
}

int MicpeTaskbarBtnGap()
{
    return DPI_SX(4);
}

void MicpeDrawRoundFill(HDC hdc, const RECT &rc, COLORREF color, int radius)
{
    MicpeFillRoundRectAA(hdc, rc, radius < 1 ? 1 : radius, color);
}

void MicpeDrawPopupSurface(HDC hdc, const RECT &rc, int radius)
{
    MicpeFillRoundRectAA(hdc, rc, 0, MicpeBlendColor(TASKBAR_BKCOLOR(), TASKBAR_TEXTCOLOR(), 4));
    MicpeStrokeRoundRectAA(hdc, rc, radius, MicpeBlendColor(TASKBAR_BKCOLOR(), TASKBAR_TEXTCOLOR(), 18), 1);
}

// Append one line to %TEMP%\micpe-open.log (same file the open chain
// uses; MicpeOpenLog itself is file-local to shell/fileexplorer.cpp,
// so the taskbar side mirrors it here) and to the core debug log.
void MicpeTaskbarLog(LPCTSTR fmt, ...)
{
    TCHAR buf[1024];
    va_list args;
    va_start(args, fmt);
    _vsntprintf(buf, COUNTOF(buf), fmt, args);
    va_end(args);
    buf[COUNTOF(buf) - 1] = TEXT('\0');
    LOG(buf);

    TCHAR dir[MAX_PATH] = {0};
    if (GetTempPath(MAX_PATH, dir) == 0)
        return;
    String path(dir);
    path += TEXT("micpe-open.log");
    HANDLE h = CreateFile(path.c_str(), FILE_APPEND_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE,
                          NULL, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (h == INVALID_HANDLE_VALUE)
        return;
    SYSTEMTIME st;
    GetLocalTime(&st);
    TCHAR line[1200];
    _sntprintf(line, COUNTOF(line), TEXT("%02d:%02d:%02d.%03d [pid=%lu] taskbar: %s\r\n"),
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

DesktopBar::DesktopBar(HWND hwnd)
    :  super(hwnd),
#ifdef __REACTOS__
       _trayIcon(hwnd, ID_TRAY_VOLUME)
#else
       WM_TASKBARCREATED(RegisterWindowMessage(WINMSG_TASKBARCREATED))
#endif
{
    _win11 = false;
    SetWindowIcon(hwnd, IDI_WINXSHELL);

    SystemParametersInfo(SPI_GETWORKAREA, 0, &_work_area_org, 0);
}

DesktopBar::~DesktopBar()
{
    if (_hbmQuickLaunchBack) DeleteObject(_hbmQuickLaunchBack);
    RegisterHotkeys(TRUE);
    // restore work area to the previous size
    SystemParametersInfo(SPI_SETWORKAREA, 0, &_work_area_org, 0);
    PostMessage(HWND_BROADCAST, WM_SETTINGCHANGE, SPI_SETWORKAREA, 0);

    // exit application after destroying desktop window
    PostQuitMessage(0);
}

#define DESKTOPBAR_TOP GetSystemMetrics(SM_CYSCREEN) - DESKTOPBARBAR_HEIGHT
HWND DesktopBar::Create()
{
    static BtnWindowClass wcDesktopBar(CLASSNAME_EXPLORERBAR);
    wcDesktopBar.hbrBackground = TASKBAR_BRUSH();

    RECT rect;

    rect.left = 0;
#ifdef TASKBAR_AT_TOP
    rect.top = 0;
#else
    rect.top = DESKTOPBAR_TOP;
#endif
    rect.right = GetSystemMetrics(SM_CXSCREEN);
    return Window::Create(WINDOW_CREATOR(DesktopBar), WS_EX_PALETTEWINDOW,
                          wcDesktopBar, TITLE_EXPLORERBAR,
                          WS_POPUP | WS_CLIPCHILDREN | WS_VISIBLE,
                          rect.left, rect.top, rect.right - rect.left, DESKTOPBARBAR_HEIGHT, 0);
}

static HBITMAP
CreateSolidBitmap(HDC hdc, int width, int height, COLORREF cref)
{
    // Create compatible memory DC and bitmap, and a solid brush
    MemCanvas canvas;
    HBITMAP hbmp = CreateCompatibleBitmap(hdc, width, height);
    HBRUSH hbrushFill = CreateSolidBrush(cref);
    BitmapSelection sel(canvas, hbmp);

    // Fill the whole area with solid color
    RECT rect = { 0, 0, width, height };
    FillRect(canvas, &rect, hbrushFill);

    // Delete brush
    DeleteObject(hbrushFill);

    // Set preferred dimensions
    SetBitmapDimensionEx(hbmp, width, height, NULL);

    return hbmp;
}

static BOOL CALLBACK RefreshThemeBrushProc(HWND hwnd, LPARAM lparam)
{
    HBRUSH *brushes = (HBRUSH *)lparam;
    if ((HBRUSH)GetClassLongPtr(hwnd, GCLP_HBRBACKGROUND) == brushes[0])
        SetClassLongPtr(hwnd, GCLP_HBRBACKGROUND, (LONG_PTR)brushes[1]);
    return TRUE;
}

void DesktopBar::RefreshTheme(HBRUSH oldBrush)
{
    HBRUSH brushes[2] = { oldBrush, TASKBAR_BRUSH() };
    RefreshThemeBrushProc(_hwnd, (LPARAM)brushes);
    EnumChildWindows(_hwnd, RefreshThemeBrushProc, (LPARAM)brushes);
    SetWindowTheme(_hwndTaskBar, THEME_DARK() ? TEXT("DarkMode_Explorer") : TEXT("Explorer"), NULL);
    if (_hwndrebar)
        SetWindowTheme(_hwndrebar, THEME_DARK() ? TEXT("DarkMode_Explorer") : TEXT("Explorer"), NULL);
    if (_hwndrebar) {
        HDC hdc = GetDC(_hwnd);
        HBITMAP hbmp = CreateSolidBitmap(hdc, 768, 16, TASKBAR_BKCOLOR());
        ReleaseDC(_hwnd, hdc);
        REBARBANDINFO rbBand;
        rbBand.cbSize = sizeof(rbBand);
        rbBand.fMask = RBBIM_BACKGROUND;
        rbBand.hbmBack = hbmp;
        SendMessage(_hwndrebar, RB_SETBANDINFO, 0, (LPARAM)&rbBand);
        if (_hbmQuickLaunchBack)
            DeleteObject(_hbmQuickLaunchBack);
        _hbmQuickLaunchBack = hbmp;
    }
    // v0.7.8: InvalidateRect on the bar alone never repainted the
    // children (WS_CLIPCHILDREN), so task buttons, the tray, the
    // clock and the Win11 buttons kept the old shade after a theme
    // switch. Redraw the whole subtree, erased, now.
    RedrawWindow(_hwnd, NULL, NULL, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW);
    // The start menu is a separate top-level window; it re-reads
    // the theme tokens at paint time, so an invalidate is enough
    // (it also handles the reload broadcast itself when visible).
    HWND startMenu = FindWindow(TEXT("MicpeStartMenu"), NULL);
    if (startMenu)
        InvalidateRect(startMenu, NULL, TRUE);
    // v0.7.0: style/alignment live in the same config file, so a theme
    // reload is also the style-switch point (no shell restart).
    ApplyTaskbarStyle();
}

bool DesktopBar::IsStartMenuOpen() const
{
    return _startMenuRoot && _startMenuRoot->IsStartMenuVisible();
}

void DesktopBar::SetStartButtonMenuOpen(bool open)
{
    Win11BarButton *btn = GET_WINDOW(Win11BarButton, _hwndStartWin11);
    if (btn)
        btn->SetMenuOpen(open);
}

void DesktopBar::ApplyTaskbarStyle()
{
    bool win11 = MicpeTaskbarWin11();
    _win11 = win11;

    // Classic children stay alive for the fallback; only visibility
    // flips. The Win11 layer never registers its own AppBar or tray
    // host: DesktopBar remains the single Shell_TrayWnd owner.
    ShowWindow(_hwndStartButton, win11 ? SW_HIDE : SW_SHOW);
    ShowWindow(_hwndStartWin11, win11 ? SW_SHOW : SW_HIDE);
    ShowWindow(_hwndSearchWin11, win11 ? SW_SHOW : SW_HIDE);
    ShowWindow(_hwndShowDesktop, win11 ? SW_SHOW : SW_HIDE);
    ShowWindow(_hwndStatus, win11 ? SW_SHOW : SW_HIDE);
    if (_hwndQuickLaunch)
        ShowWindow(_hwndQuickLaunch, win11 ? SW_HIDE : SW_SHOW);
    if (_hwndrebar)
        ShowWindow(_hwndrebar, win11 ? SW_HIDE : SW_SHOW);

    // Anchor the start menu at the visible start button.
    if (_startMenuRoot)
        _startMenuRoot->_hwndStartButton = win11 ? (HWND)_hwndStartWin11 : (HWND)_hwndStartButton;

    if (_hwndTaskBar)
        SendMessage(_hwndTaskBar, PM_REFRESH_CONFIG, 0, 0);
    if (_hwndNotify)
        SendMessage(_hwndNotify, PM_REFRESH_CONFIG, 0, 0);

    ClientRect size(_hwnd);
    Resize(size.right, size.bottom);
    InvalidateRect(_hwnd, NULL, TRUE);
    MicpeTaskbarLog(TEXT("style=%s alignment=%s height=%d labels=%s"),
                    win11 ? TEXT("win11") : TEXT("classic"),
                    MicpeTaskbarCenter() ? TEXT("center") : TEXT("left"),
                    (int)DESKTOPBARBAR_HEIGHT,
                    MicpeTaskbarShowLabels() ? TEXT("titled") : TEXT("merged"));
}

LRESULT DesktopBar::Init(LPCREATESTRUCT pcs)
{
    if (super::Init(pcs))
        return 1;

    // create start button
    string_t start_str(JCFG2("JS_STARTMENU", "text").ToString());
    WindowCanvas canvas(_hwnd);
    FontSelection font(canvas, GetStockFont(DEFAULT_GUI_FONT));
    RECT rect = {0, 0};
    DrawText(canvas, start_str.c_str(), -1, &rect, DT_SINGLELINE | DT_CALCRECT);

    _deskbar_pos_y = DESKTOPBAR_TOP;
    int start_btn_width = TASKBAR_ICON_SIZE + DPI_SX(rect.right) + (TASKBAR_ICON_SIZE / 4);

    int start_btn_padding = 0;
    BOOL isEmptyStartIcon = JCFG2_DEF("JS_STARTMENU", "start_icon", TEXT("")).ToString().compare(TEXT("empty")) == 0;
    if (isEmptyStartIcon) {
        start_btn_padding = JCFG2_DEF("JS_STARTMENU", "start_padding", 0).ToInt();
    }
    _taskbar_pos = start_btn_width + DPI_SX(start_btn_padding) + 1;
    // create "Start" button
    static WNDCLASS wc;
    GetClassInfo(NULL, TEXT("BUTTON"), &wc);
    wc.lpszClassName = TEXT("Start");
    wc.hInstance = NULL;
    RegisterClass(&wc);
    HWND hwndStart = SWButton(_hwnd, start_str.c_str(), 0, 0, start_btn_width, DESKTOPBARBAR_HEIGHT, IDC_START, WS_VISIBLE | WS_CHILD | BS_OWNERDRAW);
    SetWindowFont(hwndStart, GetStockFont(DEFAULT_GUI_FONT), FALSE);

    UINT idStartIcon = IDI_STARTMENU_B;
    if (isEmptyStartIcon) {
        idStartIcon = IDI_EMPTY;
    } else {
        if (THEME_DARK()) {
            idStartIcon = IDI_STARTMENU_W;
        }
    }
    new StartButton(hwndStart, idStartIcon, TASKBAR_TEXTCOLOR(), true);

    /* Save the handle to the window, needed for push-state handling */
    _hwndStartButton = hwndStart;

    // disable double clicks
    SetClassLongPtr(hwndStart, GCL_STYLE, GetClassLongPtr(hwndStart, GCL_STYLE) & ~CS_DBLCLKS);

    // v0.7.0 Win11 visual layer buttons (created hidden; ApplyTaskbarStyle
    // at the end of Init shows the set matching JS_TASKBAR.style).
    _hwndStartWin11 = Win11BarButton::Create(_hwnd, Win11BarButton::KIND_START);
    _hwndSearchWin11 = Win11BarButton::Create(_hwnd, Win11BarButton::KIND_SEARCH);
    _hwndShowDesktop = Win11BarButton::Create(_hwnd, Win11BarButton::KIND_SHOWDESKTOP);
    _hwndStatus = Win11StatusCluster::Create(_hwnd);
    MicpeStartupMark(TEXT("taskbar-win11-buttons-done"));

    // create task bar
    _hwndTaskBar = TaskBar::Create(_hwnd);
    MicpeStartupMark(TEXT("taskbar-child-done"));

    if (!g_Globals._SHRestricted || !SHRestricted(REST_NOTRAYITEMSDISPLAY))
        // create tray notification area
        _hwndNotify = NotifyArea::Create(_hwnd);


    MicpeStartupMark(TEXT("taskbar-notify-area-done"));
    // notify all top level windows about the successfully created desktop bar
    SendNotifyMessage(HWND_BROADCAST, WM_TASKBARCREATED, 0, 0);
    MicpeStartupMark(TEXT("taskbar-created-broadcast-done"));

    //LoadSSO(); /* load in main() by SSOThread */

    _hwndQuickLaunch = QuickLaunchBar::Create(_hwnd);
    MicpeStartupMark(TEXT("taskbar-quicklaunch-done"));

    SetTimer(_hwnd, 0, 1000, NULL);

    if (JCFG_TB(2, "userebar").ToBool() == TRUE) {
        JCFG_QL_SET(2, "maxiconsinrow") = 0;
        // create rebar window to manage task and quick launch bar
        _hwndrebar = CreateWindowEx(WS_EX_TOOLWINDOW, REBARCLASSNAME, NULL,
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN |
            RBS_VARHEIGHT | RBS_AUTOSIZE | RBS_DBLCLKTOGGLE | RBS_REGISTERDROP |
            CCS_NODIVIDER | CCS_NOPARENTALIGN | CCS_TOP | TBSTYLE_LIST | TBSTYLE_TOOLTIPS | TBSTYLE_WRAPABLE,
            start_btn_width + 1, 1, 0, 0, _hwnd, 0, g_Globals._hInstance, 0);

        REBARBANDINFO rbBand;
        rbBand.cbSize = sizeof(REBARBANDINFO);
        rbBand.fMask = RBBIM_TEXT | RBBS_FIXEDBMP | RBBIM_STYLE | RBBIM_CHILD | RBBIM_CHILDSIZE | RBBIM_SIZE | RBBIM_ID | RBBIM_IDEALSIZE;
        {
            rbBand.fMask |= RBBIM_COLORS | RBBIM_BACKGROUND;
            rbBand.clrBack = 0;
            HDC hdc = GetDC(_hwnd);
            _hbmQuickLaunchBack = CreateSolidBitmap(hdc, 768, 16, TASKBAR_BKCOLOR());
            ReleaseDC(_hwnd, hdc);
            rbBand.hbmBack = _hbmQuickLaunchBack;
            //rbBand.hbmBack = LoadBitmap(g_Globals._hInstance, MAKEINTRESOURCE(IDB_TB_SH_DEF_16));
        }
        rbBand.cyChild = REBARBAND_HEIGHT - 5;
        rbBand.cyMaxChild = (ULONG)-1;
        rbBand.cyMinChild = REBARBAND_HEIGHT;
        rbBand.cyIntegral = REBARBAND_HEIGHT + 3;   //@@ OK?
        rbBand.fStyle = RBBS_VARIABLEHEIGHT | RBBS_FIXEDBMP | RBBS_HIDETITLE;
        if (JCFG_TB(2, "rebarlock").ToBool() == TRUE) {
            rbBand.fStyle |= RBBS_NOGRIPPER;
        } else {
            rbBand.fStyle |= RBBS_GRIPPERALWAYS;
        }
        TCHAR QuickLaunchBand[] = TEXT("Quicklaunch");
        rbBand.lpText = QuickLaunchBand;
        rbBand.cch = sizeof(QuickLaunchBand);
        rbBand.hwndChild = _hwndQuickLaunch;
        rbBand.cx = 100;
        rbBand.cxMinChild = 100;
        //rbBand.hbmBack = LoadBitmap(g_Globals._hInstance, MAKEINTRESOURCE(IDB_TB_SH_DEF_16));
        rbBand.wID = IDW_QUICKLAUNCHBAR;
        SendMessage(_hwndrebar, RB_INSERTBAND, (WPARAM)-1, (LPARAM)&rbBand);

        TCHAR TaskbarBand[] = TEXT("Taskbar");
        rbBand.lpText = TaskbarBand;
        rbBand.cch = sizeof(TaskbarBand);
        rbBand.hwndChild = _hwndTaskBar;
        rbBand.cx = 200;    //pcs->cx-_taskbar_pos-quicklaunch_width-(notifyarea_width+1);
        rbBand.cxMinChild = 50;
        rbBand.wID = IDW_TASKTOOLBAR;
        SendMessage(_hwndrebar, RB_INSERTBAND, (WPARAM)-1, (LPARAM)&rbBand);
    }

    RegisterHotkeys();

    // prepare Startmenu, but hide it for now
    MicpeStartupMark(TEXT("taskbar-rebar-done"));
    _startMenuRoot = GET_WINDOW(StartMenuRoot, StartMenuRoot::Create(_hwndStartButton, STARTMENUROOT_ICON_SIZE));
    MicpeStartupMark(TEXT("taskbar-startmenu-root-done"));
    _startMenuRoot->_hwndStartButton = _hwndStartButton;

    // v0.7.0: apply JS_TASKBAR.style/alignment now that every child
    // exists (also re-anchors the start menu at the Win11 button).
    ApplyTaskbarStyle();

    return 0;
}


StartButton::StartButton(HWND hwnd, UINT nid, COLORREF textcolor, bool flat)
    :  PictureButton(hwnd, SizeIcon(nid, TASKBAR_ICON_SIZE), TASKBAR_BRUSH(), textcolor, flat)
{
}

extern int VK_WIN_HOOK();

LRESULT StartButton::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    switch (nmsg) {
    // one click activation: handle button-down message, don't wait for button-up
    case WM_LBUTTONDOWN:
        if (!Button_GetState(_hwnd)) {
            Button_SetState(_hwnd, TRUE);
            SetCapture(_hwnd);
            if (VK_WIN_HOOK() == 0) {
                SendMessage(GetParent(_hwnd), WM_COMMAND, MAKEWPARAM(GetDlgCtrlID(_hwnd), 0), 0);
            }
        }
        Button_SetState(_hwnd, FALSE);
        break;

    // re-target mouse move messages while moving the mouse cursor through the start menu
    case WM_MOUSEMOVE:
        if (GetCapture() == _hwnd) {
            POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};

            ClientToScreen(_hwnd, &pt);
            HWND hwnd = WindowFromPoint(pt);

            if (hwnd && hwnd != _hwnd) {
                ScreenToClient(hwnd, &pt);
                SendMessage(hwnd, WM_MOUSEMOVE, 0, MAKELPARAM(pt.x, pt.y));
            }
        }
        break;

    case WM_LBUTTONUP:
        if (GetCapture() == _hwnd) {
            ReleaseCapture();

            POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};

            ClientToScreen(_hwnd, &pt);
            HWND hwnd = WindowFromPoint(pt);

            if (hwnd && hwnd != _hwnd) {
                ScreenToClient(hwnd, &pt);
                PostMessage(hwnd, WM_LBUTTONDOWN, 0, MAKELPARAM(pt.x, pt.y));
                PostMessage(hwnd, WM_LBUTTONUP, 0, MAKELPARAM(pt.x, pt.y));
            }
        }
        break;

    case WM_CANCELMODE:
        ReleaseCapture();
        break;

    default:
        return super::WndProc(nmsg, wparam, lparam);
    }

    return 0;
}

// ---------------------------------------------------------------------------
// Win11BarButton: self-drawn start / search / show-desktop buttons.
// Glyphs are plain GDI shapes in theme colors (start = four panes,
// search = magnifier), so the buttons render identically with or
// without DWM and never depend on icon fonts or the system image list.
// ---------------------------------------------------------------------------

Win11BarButton::Win11BarButton(HWND hwnd, int kind)
    :  super(hwnd), _kind(kind), _hover(false), _pressed(false), _menuOpen(false), _tracking(false)
{
}

HWND Win11BarButton::Create(HWND hwndParent, int kind)
{
    static BtnWindowClass wcBarButton(TEXT("MicpeTaskbarButton"));
    wcBarButton.hbrBackground = TASKBAR_BRUSH();
    return Window::Create(WINDOW_CREATOR_INFO(Win11BarButton, int), &kind, 0,
                          wcBarButton, TEXT(""),
                          WS_CHILD | WS_CLIPSIBLINGS,
                          0, 0, MicpeTaskbarBtnSize(), MicpeTaskbarBtnSize(), hwndParent);
}

void Win11BarButton::SetMenuOpen(bool open)
{
    if (_menuOpen != open) {
        _menuOpen = open;
        InvalidateRect(_hwnd, NULL, FALSE);
    }
}

void Win11BarButton::TrackHover()
{
    if (_tracking)
        return;
    TRACKMOUSEEVENT tme;
    tme.cbSize = sizeof(tme);
    tme.dwFlags = TME_LEAVE;
    tme.hwndTrack = _hwnd;
    tme.dwHoverTime = 0;
    if (TrackMouseEvent(&tme))
        _tracking = true;
}

void Win11BarButton::FireClick()
{
    HWND parent = GetParent(_hwnd);
    if (!parent)
        return;
    int id = IDC_START;
    if (_kind == KIND_SEARCH)
        id = IDC_WIN11_SEARCH;
    else if (_kind == KIND_SHOWDESKTOP)
        id = IDC_WIN11_SHOWDESKTOP;
    SendMessage(parent, WM_COMMAND, MAKEWPARAM(id, 0), 0);
}

void Win11BarButton::Paint()
{
    BufferedPaintCanvas canvas(_hwnd);
    ClientRect rc(_hwnd);
    FillRect(canvas, &rc, TASKBAR_BRUSH());

    int radius = DPI_SX(THEME_RADIUS());
    if (radius < 2) radius = 2;
    if (radius > DPI_SX(12)) radius = DPI_SX(12);

    if (_kind == KIND_SHOWDESKTOP) {
        // 8px strip at the far right: quiet divider line, hover fill.
        if (_hover || _pressed) {
            HBRUSH hb = CreateSolidBrush(_pressed ? MicpeTaskbarPressedColor() : MicpeTaskbarHoverColor());
            FillRect(canvas, &rc, hb);
            DeleteObject(hb);
        }
        RECT line = rc;
        line.right = line.left + 1;
        HBRUSH lb = CreateSolidBrush(MicpeBlendColor(TASKBAR_BKCOLOR(), TASKBAR_TEXTCOLOR(), _hover ? 35 : 15));
        FillRect(canvas, &line, lb);
        DeleteObject(lb);
        return;
    }

    RECT face = rc;
    InflateRect(&face, -DPI_SX(2), -DPI_SY(2));
    if (_pressed && _hover)
        MicpeDrawRoundFill(canvas, face, MicpeTaskbarPressedColor(), radius);
    else if (_menuOpen)
        MicpeDrawRoundFill(canvas, face, MicpeTaskbarPressedColor(), radius);
    else if (_hover)
        MicpeDrawRoundFill(canvas, face, MicpeTaskbarHoverColor(), radius);

    int cx = (rc.left + rc.right) / 2;
    int cy = (rc.top + rc.bottom) / 2;

    if (_kind == KIND_START) {
        COLORREF color = (_menuOpen || _hover) ? THEME_ACCENT() : TASKBAR_TEXTCOLOR();
        int g = DPI_SX(20);
        int gap = DPI_SX(2);
        int sq = (g - gap) / 2;
        int x0 = cx - g / 2;
        int y0 = cy - g / 2;
        HBRUSH br = CreateSolidBrush(color);
        RECT s;
        SetRect(&s, x0, y0, x0 + sq, y0 + sq);
        FillRect(canvas, &s, br);
        SetRect(&s, x0 + sq + gap, y0, x0 + g, y0 + sq);
        FillRect(canvas, &s, br);
        SetRect(&s, x0, y0 + sq + gap, x0 + sq, y0 + g);
        FillRect(canvas, &s, br);
        SetRect(&s, x0 + sq + gap, y0 + sq + gap, x0 + g, y0 + g);
        FillRect(canvas, &s, br);
        DeleteObject(br);
        if (_menuOpen) {
            RECT under = face;
            under.top = under.bottom - DPI_SY(3);
            under.left += DPI_SX(8);
            under.right -= DPI_SX(8);
            MicpeFillRoundRectAA(canvas, under, (under.bottom - under.top) / 2, THEME_ACCENT());
        }
    } else { // KIND_SEARCH: magnifier glyph
        COLORREF color = _pressed ? THEME_ACCENT() : TASKBAR_TEXTCOLOR();
        int r = DPI_SX(6);
        int penW = DPI_SX(2);
        if (penW < 1) penW = 1;
        int ccx = cx - DPI_SX(2);
        int ccy = cy - DPI_SY(2);
        // The ring's pen is centred on the old ellipse box edge, so the
        // anti-aliased ring spans half a pen width further out.
        int ro = r + penW / 2;
        RECT ring = {ccx - ro, ccy - ro, ccx + ro, ccy + ro};
        MicpeStrokeRoundRectAA(canvas, ring, ro, color, penW);
        MicpeDrawLineAA(canvas, (float)(ccx + r - penW), (float)(ccy + r - penW),
                        (float)(ccx + r + DPI_SX(4)), (float)(ccy + r + DPI_SY(4)),
                        (float)penW, color);
    }
}

LRESULT Win11BarButton::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    switch (nmsg) {
    case WM_PAINT:
        Paint();
        return 0;

    case WM_ERASEBKGND:
        return 1;

    case WM_MOUSEMOVE: {
        POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
        ClientRect rc(_hwnd);
        bool inside = PtInRect(&rc, pt) != FALSE;
        if (inside != _hover) {
            _hover = inside;
            InvalidateRect(_hwnd, NULL, FALSE);
        }
        if (inside)
            TrackHover();
        return 0;
    }

    case WM_MOUSELEAVE:
        _tracking = false;
        if (_hover) {
            _hover = false;
            InvalidateRect(_hwnd, NULL, FALSE);
        }
        return 0;

    case WM_LBUTTONDOWN:
        _pressed = true;
        SetCapture(_hwnd);
        InvalidateRect(_hwnd, NULL, FALSE);
        return 0;

    case WM_LBUTTONUP: {
        bool fire = _pressed && _hover;
        _pressed = false;
        if (GetCapture() == _hwnd)
            ReleaseCapture();
        InvalidateRect(_hwnd, NULL, FALSE);
        if (fire)
            FireClick();
        return 0;
    }

    case WM_CAPTURECHANGED:
        _pressed = false;
        InvalidateRect(_hwnd, NULL, FALSE);
        return 0;

    default:
        return super::WndProc(nmsg, wparam, lparam);
    }
}

// ---------------------------------------------------------------------------
// Win11StatusCluster: network / volume / battery glyphs left of the
// tray icons; one click target opening the quick-settings panel.
// Self-drawn from the theme tokens (TASKBAR_TEXTCOLOR), so the
// glyphs always contrast with the bar and never depend on the PE
// icon services that hand back blank HICONs.
// ---------------------------------------------------------------------------

static bool MicpeStatusHasBattery()
{
    SYSTEM_POWER_STATUS ps;
    return GetSystemPowerStatus(&ps) != FALSE && (ps.BatteryFlag & 128) == 0 && ps.BatteryLifePercent <= 100;
}

Win11StatusCluster::Win11StatusCluster(HWND hwnd)
    :  super(hwnd), _hover(false), _pressed(false), _tracking(false),
       _hasBattery(false), _batteryPct(0), _charging(false), _muted(false)
{
    RefreshState();
    SetTimer(_hwnd, 1, 2000, NULL);
}

HWND Win11StatusCluster::Create(HWND hwndParent)
{
    static BtnWindowClass wcStatus(TEXT("MicpeTaskbarStatus"));
    wcStatus.hbrBackground = TASKBAR_BRUSH();
    return Window::Create(WINDOW_CREATOR(Win11StatusCluster), 0,
                          wcStatus, TEXT(""),
                          WS_CHILD | WS_CLIPSIBLINGS,
                          0, 0, Width(), MicpeTaskbarBtnSize(), hwndParent);
}

int Win11StatusCluster::Width()
{
    int w = DPI_SX(20) * 2 + DPI_SX(8); // network + volume + padding
    if (MicpeStatusHasBattery())
        w += DPI_SX(26);
    return w;
}

void Win11StatusCluster::RefreshState()
{
    bool hasBattery = false;
    int pct = 0;
    bool charging = false;
    SYSTEM_POWER_STATUS ps;
    if (GetSystemPowerStatus(&ps) != FALSE && (ps.BatteryFlag & 128) == 0 && ps.BatteryLifePercent <= 100) {
        hasBattery = true;
        pct = ps.BatteryLifePercent;
        charging = (ps.BatteryFlag & 8) != 0 || ps.ACLineStatus == 1;
    }
    // Master volume zero reads as muted. winmm is loaded
    // dynamically so no new link dependency appears; a missing
    // audio stack simply leaves the plain speaker glyph.
    bool muted = false;
    typedef UINT (WINAPI *WaveOutGetVolumeFn)(UINT_PTR, LPDWORD);
    static WaveOutGetVolumeFn waveOutGetVolume = NULL;
    static bool waveTried = false;
    if (!waveTried) {
        waveTried = true;
        HMODULE winmm = LoadLibrary(TEXT("winmm.dll"));
        if (winmm)
            waveOutGetVolume = (WaveOutGetVolumeFn)GetProcAddress(winmm, "waveOutGetVolume");
    }
    if (waveOutGetVolume) {
        DWORD vol = 0;
        if (waveOutGetVolume(0, &vol) == 0)
            muted = (vol & 0xFFFF) == 0 && (vol >> 16) == 0;
    }
    bool widthChanged = hasBattery != _hasBattery;
    bool changed = widthChanged || pct != _batteryPct || charging != _charging || muted != _muted;
    _hasBattery = hasBattery;
    _batteryPct = pct;
    _charging = charging;
    _muted = muted;
    if (widthChanged && GetParent(_hwnd))
        PostMessage(GetParent(_hwnd), PM_RESIZE_CHILDREN, 0, 0);
    if (changed)
        InvalidateRect(_hwnd, NULL, FALSE);
}

void Win11StatusCluster::TrackHover()
{
    if (_tracking)
        return;
    TRACKMOUSEEVENT tme;
    tme.cbSize = sizeof(tme);
    tme.dwFlags = TME_LEAVE;
    tme.hwndTrack = _hwnd;
    tme.dwHoverTime = 0;
    if (TrackMouseEvent(&tme))
        _tracking = true;
}

void Win11StatusCluster::Paint()
{
    BufferedPaintCanvas canvas(_hwnd);
    ClientRect rc(_hwnd);
    FillRect(canvas, &rc, TASKBAR_BRUSH());

    int radius = DPI_SX(THEME_RADIUS());
    if (radius < 2) radius = 2;
    if (radius > DPI_SX(12)) radius = DPI_SX(12);
    RECT face = rc;
    InflateRect(&face, -DPI_SX(2), -DPI_SY(2));
    if (_pressed && _hover)
        MicpeDrawRoundFill(canvas, face, MicpeTaskbarPressedColor(), radius);
    else if (_hover)
        MicpeDrawRoundFill(canvas, face, MicpeTaskbarHoverColor(), radius);

    COLORREF ink = TASKBAR_TEXTCOLOR();
    int cy = (rc.top + rc.bottom) / 2;
    int cell = DPI_SX(20);
    int x = rc.left + DPI_SX(4) + cell / 2;

    // Network: three arcs over a dot (all lit; the panel shows the
    // real connection state).
    {
        int s = DPI_SX(16);
        float bx = (float)x, by = cy + s * 0.36f;
        float wdt = (float)DPI_SX(2);
        if (wdt < 1.4f) wdt = 1.4f;
        for (int i = 0; i < 3; ++i) {
            float r = s * (0.30f + 0.25f * i);
            float px = 0, py = 0;
            for (int k = 0; k <= 24; ++k) {
                float a = 3.14159265f * (1.25f + 0.5f * k / 24.0f);
                float nx = bx + r * cosf(a), ny = by + r * sinf(a);
                if (k > 0)
                    MicpeDrawLineAA(canvas, px, py, nx, ny, wdt, ink);
                px = nx; py = ny;
            }
        }
        int dr = DPI_SX(2);
        if (dr < 1) dr = 1;
        RECT dot = {(int)bx - dr, (int)by - dr, (int)bx + dr, (int)by + dr};
        MicpeFillRoundRectAA(canvas, dot, dr, ink);
    }
    x += cell;

    // Volume: speaker body + cone; waves, or a cross when muted.
    {
        int s = DPI_SX(16);
        int x0 = x - s / 2, y0 = cy - s / 2;
        POINT cone[3] = {{x0 + s / 3, y0 + s / 4}, {x0 + s, y0}, {x0 + s, y0 + s}};
        HBRUSH br = CreateSolidBrush(ink);
        RECT body = {x0, y0 + s / 3, x0 + s / 3 + 1, y0 + 2 * s / 3};
        FillRect(canvas, &body, br);
        DeleteObject(br);
        // v0.7.10: the cone goes through the supersampled AA
        // fill (the axis-aligned body keeps its plain rect).
        MicpeFillPolygonAA(canvas, cone, 3, ink);
        float wdt = (float)DPI_SX(2);
        if (wdt < 1.4f) wdt = 1.4f;
        if (_muted) {
            float d = s * 0.22f;
            MicpeDrawLineAA(canvas, x0 + s + d, cy - d, x0 + s + 3 * d, cy + d, wdt, ink);
            MicpeDrawLineAA(canvas, x0 + s + 3 * d, cy - d, x0 + s + d, cy + d, wdt, ink);
        } else {
            for (int i = 0; i < 2; ++i) {
                float r = s * (0.35f + 0.3f * i);
                float px = 0, py = 0;
                for (int k = 0; k <= 24; ++k) {
                    float a = 3.14159265f * (-0.25f + 0.5f * k / 24.0f);
                    float nx = (x0 + s) + r * cosf(a), ny = cy + r * sinf(a);
                    if (k > 0)
                        MicpeDrawLineAA(canvas, px, py, nx, ny, wdt, ink);
                    px = nx; py = ny;
                }
            }
        }
    }
    x += cell;

    // Battery (only when the machine reports one): outline, charge
    // fill, nub; a bolt dot while charging.
    if (_hasBattery) {
        int bw = DPI_SX(22), bh = DPI_SY(11);
        RECT bat = {x - bw / 2, cy - bh / 2, x - bw / 2 + bw, cy - bh / 2 + bh};
        MicpeStrokeRoundRectAA(canvas, bat, DPI_SX(2), ink, 1);
        RECT nub = {bat.right, cy - DPI_SY(2), bat.right + DPI_SX(2), cy + DPI_SY(2)};
        MicpeFillRoundRectAA(canvas, nub, 1, ink);
        int inner = (bw - DPI_SX(4)) * _batteryPct / 100;
        if (inner > 0) {
            RECT fill = {bat.left + DPI_SX(2), bat.top + DPI_SY(2), bat.left + DPI_SX(2) + inner, bat.bottom - DPI_SY(2)};
            MicpeFillRoundRectAA(canvas, fill, 1, ink);
        }
        if (_charging) {
            int dr = DPI_SX(2);
            if (dr < 1) dr = 1;
            RECT dot = {x - dr, cy - dr, x + dr, cy + dr};
            MicpeFillRoundRectAA(canvas, dot, dr, THEME_ACCENT());
        }
    }
}

LRESULT Win11StatusCluster::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    switch (nmsg) {
    case WM_PAINT:
        Paint();
        return 0;

    case WM_ERASEBKGND:
        return 1;

    case WM_TIMER:
        RefreshState();
        return 0;

    case WM_MOUSEMOVE: {
        POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
        ClientRect rc(_hwnd);
        bool inside = PtInRect(&rc, pt) != FALSE;
        if (inside != _hover) {
            _hover = inside;
            InvalidateRect(_hwnd, NULL, FALSE);
        }
        if (inside)
            TrackHover();
        return 0;
    }

    case WM_MOUSELEAVE:
        _tracking = false;
        if (_hover) {
            _hover = false;
            InvalidateRect(_hwnd, NULL, FALSE);
        }
        return 0;

    case WM_LBUTTONDOWN:
        _pressed = true;
        SetCapture(_hwnd);
        InvalidateRect(_hwnd, NULL, FALSE);
        return 0;

    case WM_LBUTTONUP: {
        bool fire = _pressed && _hover;
        _pressed = false;
        if (GetCapture() == _hwnd)
            ReleaseCapture();
        InvalidateRect(_hwnd, NULL, FALSE);
        if (fire && GetParent(_hwnd))
            SendMessage(GetParent(_hwnd), WM_COMMAND, MAKEWPARAM(IDC_WIN11_STATUS, 0), 0);
        return 0;
    }

    case WM_CAPTURECHANGED:
        _pressed = false;
        InvalidateRect(_hwnd, NULL, FALSE);
        return 0;

    default:
        return super::WndProc(nmsg, wparam, lparam);
    }
}

#define AUTOREGISTERHOTKEY(unreg, hwnd, id,fsModifiers, vk)\
  if (!unreg) RegisterHotKey(hwnd, id,fsModifiers, vk);\
  else UnregisterHotKey(hwnd, id);

void DesktopBar::RegisterHotkeys(BOOL unreg)
{
    // register hotkey CONTROL+ESC opening STARTMENU
    AUTOREGISTERHOTKEY(unreg, _hwnd, IDHK_STARTMENU, MOD_CONTROL, VK_ESCAPE);
    AUTOREGISTERHOTKEY(unreg, _hwnd, IDHK_DESKTOP, MOD_WIN, 'D');
}

void DesktopBar::ProcessHotKey(int id_hotkey)
{
    switch (id_hotkey) {
    case IDHK_DESKTOP: {
        if (_startMenuRoot && _startMenuRoot->IsStartMenuVisible()) {
            ShowOrHideStartMenu();
        } else {
            g_Globals._desktop.ToggleMinimize();
        }
        break;
    }

    case IDHK_STARTMENU:
        ShowOrHideStartMenu();
        break;
    }
}

//is not PECMD TEXT window
#define DEF_IGNORE_WINDOWS TEXT(";[PECMD;#32770]")
//is not InstallShield...
#define DEF_IGNORE_WINDOW_CLASSES TEXT(";InstallShield_Win")

static BOOL IsIgnoredWindow(HWND hwnd)
{
    String ignore_window_titles = JCFG2_DEF("JS_TASKBAR", "IGNORE_WINDOW_TITLES", TEXT("")).ToString();
    String ignore_window_classes = JCFG2_DEF("JS_TASKBAR", "IGNORE_WINDOW_CLASSES", TEXT("")).ToString();
    String ignore_windows = JCFG2_DEF("JS_TASKBAR", "IGNORE_WINDOWS", TEXT("")).ToString();
    ignore_window_classes.append(DEF_IGNORE_WINDOW_CLASSES);
    ignore_windows.append(DEF_IGNORE_WINDOWS);
    TCHAR title_buffer[BUFFER_LEN] = { 0 };
    TCHAR class_buffer[BUFFER_LEN] = { 0 };
    String strWindow;
    if (!GetWindowText(hwnd, title_buffer, BUFFER_LEN))
        title_buffer[0] = '\0';
    if (!ignore_window_titles.empty() && ignore_window_titles.find(title_buffer) != String::npos) {
        return TRUE;
    }
    if (!GetClassName(hwnd, class_buffer, BUFFER_LEN))
        class_buffer[0] = '\0';
    if (!ignore_window_classes.empty() && ignore_window_classes.find(class_buffer) != String::npos) {
        return TRUE;
    }
    strWindow.printf(TEXT("[%s;%s]"), title_buffer, class_buffer);
    LOG(strWindow);
    if (!ignore_windows.empty() && ignore_windows.find(strWindow) != String::npos) {
        return TRUE;
    }
    return FALSE;
}

static void HideForFullScreenWindow(HWND hwnd)
{
    static bool hiddenState = false;
    bool hasFullScreenWindow = false;

    HMONITOR hwndMonitor, taskbarMonitor;
    MONITORINFO hwndMonitorInfo;
    hwndMonitorInfo.cbSize = sizeof(MONITORINFO);
    RECT wndRect;
    HWND hTopWindow = GetForegroundWindow();
    if (!hTopWindow) return;
    taskbarMonitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    hwndMonitor = MonitorFromWindow(hTopWindow, MONITOR_DEFAULTTONEAREST);
    GetMonitorInfo(hwndMonitor, &hwndMonitorInfo);

    GetWindowRect(hTopWindow, &wndRect);

    // A full screen window is on the same monitor as the taskbar...
    if ((hwndMonitor == taskbarMonitor) &&
        // and hwnd is not an taskbar...
        (hwnd != hTopWindow) &&
        // and hwnd is not the Explorer desktop...
        (g_Globals._hwndDesktop != hTopWindow) &&
        // and hwnd is visible...
        IsWindowVisible(hTopWindow) &&
        // and hwnd size is greater than the resolution of the monitor which the
        // applet is on, hwnd is full screen.
        (wndRect.left <= hwndMonitorInfo.rcMonitor.left) &&
        (wndRect.top <= hwndMonitorInfo.rcMonitor.top) &&
        (wndRect.right >= hwndMonitorInfo.rcMonitor.right) &&
        (wndRect.bottom >= hwndMonitorInfo.rcMonitor.bottom) &&
        // and is not ignore window.
        !IsIgnoredWindow(hTopWindow)) {
        hasFullScreenWindow = true;
    }

    if (hasFullScreenWindow) {
        if (!hiddenState) {
            LOG(FmtString(TEXT("EXSTYLE:0x%x"), GetWindowExStyle(hTopWindow)));
            SetWindowPos(hwnd, NULL, 0, 0, 0, 0, SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER |
                SWP_NOACTIVATE | SWP_HIDEWINDOW);
            hiddenState = true;
        }
    } else {
        if (hiddenState) {
            LOG(FmtString(TEXT("EXSTYLE:0x%x"), GetWindowExStyle(hTopWindow)));
            SetWindowPos(hwnd, NULL, 0, 0, 0, 0, SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER |
                SWP_NOACTIVATE | SWP_SHOWWINDOW);
            hiddenState = false;
        }
    }
}

LRESULT DesktopBar::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    // v0.7.8 theme sync: the settings program announces a theme
    // change on three channels — MICPE_ShellReloadConfig (handled
    // by the Progman window, which reloads and calls RefreshTheme),
    // the registered MicpeShellStyleChanged broadcast, and
    // WM_SETTINGCHANGE "ImmersiveColorSet". Listen on the latter
    // two as well so the bar follows even if a broadcast is missed
    // on one channel: re-read MICPEShellthemes.mic and refresh.
    {
        static UINT styleMsg = 0;
        if (!styleMsg)
            styleMsg = RegisterWindowMessage(TEXT("MicpeShellStyleChanged"));
        bool themeChanged = (styleMsg != 0 && nmsg == styleMsg);
        if (nmsg == WM_SETTINGCHANGE && lparam &&
            lstrcmpi((LPCTSTR)lparam, TEXT("ImmersiveColorSet")) == 0)
            themeChanged = true;
        if (themeChanged) {
            HBRUSH oldBrush = TASKBAR_BRUSH();
            g_Globals.load_config();
            RefreshTheme(oldBrush);
            return 0;
        }
    }
    //if (nmsg != WM_TIMER) LOG(FmtString(TEXT("NMSG - %d"), nmsg));
    switch (nmsg) {
    case WM_NCHITTEST: {
#ifndef TASKBAR_AT_TOP
        POINTS pts = MAKEPOINTS(lparam);
        RECT rc;
        GetWindowRect(_hwnd, &rc);
        if (pts.y <= rc.top + 8)
            return HTTOP;
#endif
        LRESULT res = super::WndProc(nmsg, wparam, lparam);

        if (res >= HTSIZEFIRST && res <= HTSIZELAST) {
#ifdef TASKBAR_AT_TOP
            if (res == HTBOTTOM)    // enable vertical resizing at the lower border
#else
            if (res == HTTOP)       // enable vertical resizing at the upper border
#endif
                return res;
            else
                return HTCLIENT;    // disable any other resizing
        }
        return res;
    }

    case WM_SYSCOMMAND:
        if ((wparam & 0xFFF0) == SC_SIZE) {
#ifdef TASKBAR_AT_TOP
            if (wparam == SC_SIZE + 6) // enable vertical resizing at the lower border
#else
            if (wparam == SC_SIZE + 3) // enable vertical resizing at the upper border
#endif
                goto def;
            else
                return 0;           // disable any other resizing
        } else if ((wparam & 0xFFF0) == SC_CLOSE) {
            ShowExitWindowsConfirmDialog(_hwnd);
            return 0;
        } else if (wparam == SC_TASKLIST)
            ShowOrHideStartMenu();
        goto def;

    case WM_SIZE:
        Resize(LOWORD(lparam), HIWORD(lparam));
        break;

    case WM_SIZING:
        ControlResize(wparam, lparam);
        break;

    case PM_RESIZE_CHILDREN: {
        ClientRect size(_hwnd);
        Resize(size.right, size.bottom);
        break;
    }

    case WM_CLOSE:
        ShowExitWindowsConfirmDialog(_hwnd);
        break;

    case WM_HOTKEY:
        ProcessHotKey((int)wparam);
        break;

    case WM_COPYDATA:
        return ProcessCopyData((COPYDATASTRUCT *)lparam);

    case WM_CONTEXTMENU: {
        POINTS p;
        p.x = LOWORD(lparam);
        p.y = HIWORD(lparam);
        PopupMenu menu(IDM_DESKTOPBAR);
        SetMenuDefaultItem(menu, 0, MF_BYPOSITION);
        if (GetKeyState(VK_SHIFT) < 0) {
            menu.Append(0, NULL, MF_SEPARATOR);
            menu.Append(ID_ABOUT_EXPLORER, ResString(IDS_ABOUT_EXPLORER));
            menu.Append(FCIDM_SHVIEWLAST - 1, ResString(IDS_TERMINATE));
        }
        menu.TrackPopupMenu(_hwnd, p);
        break;
    }

    case PM_GET_LAST_ACTIVE:
        if (_hwndTaskBar)
            return SendMessage(_hwndTaskBar, nmsg, wparam, lparam);
        break;

    case PM_REFRESH_CONFIG:   ///@todo read desktop bar settings
        SendMessage(_hwndNotify, PM_REFRESH_CONFIG, 0, 0);
        SendMessage(_hwndTaskBar, PM_REFRESH_CONFIG, 0, 0);
        break;

    case WM_TIMER:
        if (wparam == 0) {
            SendMessage(_hwndQuickLaunch, PM_RELOAD_BUTTONS, 0, 0);
            if (JCFG2_DEF("JS_TASKBAR", "hideforfullscreenwindow", true).ToBool() != FALSE) {
                HideForFullScreenWindow(_hwnd);
            }
        } else if (wparam == ID_TRAY_VOLUME) {
            KillTimer(_hwnd, wparam);
            launch_file(_hwnd, TEXT("sndvol32.exe"), SW_SHOWNORMAL, TEXT("-t"));    // launch volume control in small mode
        }
        break;

    case PM_GET_NOTIFYAREA:
        return (LRESULT)(HWND)_hwndNotify;

    case WM_SYSCOLORCHANGE:
        /* Forward WM_SYSCOLORCHANGE to common controls */
        SetWindowTheme(_hwndTaskBar, THEME_DARK() ? TEXT("DarkMode_Explorer") : TEXT("Explorer"), NULL);
    if (_hwndrebar)
        SetWindowTheme(_hwndrebar, THEME_DARK() ? TEXT("DarkMode_Explorer") : TEXT("Explorer"), NULL);
    if (_hwndrebar) {
            SendMessage(_hwndrebar, WM_SYSCOLORCHANGE, 0, 0);
        }
        SendMessage(_hwndQuickLaunch, WM_SYSCOLORCHANGE, 0, 0);
        SendMessage(_hwndTaskBar, WM_SYSCOLORCHANGE, 0, 0);
        break;

default: def:
        return super::WndProc(nmsg, wparam, lparam);
    }

    return 0;
}

int DesktopBar::Notify(int id, NMHDR *pnmh)
{
    if (pnmh->code == RBN_CHILDSIZE) {
        /* align the task bands to the top, so it's in row with the Start button */
        NMREBARCHILDSIZE *childSize = (NMREBARCHILDSIZE *)pnmh;

        if (childSize->wID == IDW_TASKTOOLBAR) {
            int cy = childSize->rcChild.top - childSize->rcBand.top;

            if (cy) {
                childSize->rcChild.bottom -= cy;
                childSize->rcChild.top -= cy;
            }
        }
    }

    return 0;
}

static int CommandHook(HWND hwnd, const TCHAR *act)
{
    String cmd = TEXT("");
    INT showflags = SW_SHOWNORMAL;
    String parameters = TEXT("");
    if (!hwnd) return 0;
    cmd = JCFG_CMD("JS_TASKBAR", act, "command", TEXT("")).ToString();
    if (cmd != TEXT("")) {
        showflags = JCFG_CMD("JS_TASKBAR", act, "showflags", showflags).ToInt();
        parameters = JCFG_CMD("JS_TASKBAR", act, "parameters", TEXT("")).ToString();
        launch_file(hwnd, cmd, showflags, parameters);
        return 1;
    }
    return 0;
}

// v0.7.0 Win11 layout (all sizes DPI-scaled from 96dpi constants;
// CI coordinate formulas are listed in the stage-B receipt):
//   button 40x40, gap 4, show-desktop strip 8 at the far right,
//   system zone (NotifyArea) right-aligned before the strip,
//   start+search+task group centered (alignment=center) or at the
//   left margin (alignment=left). Bar height comes from
//   JS_TASKBAR.height via DESKTOPBARBAR_HEIGHT.
void DesktopBar::LayoutWin11(int cx, int cy)
{
    int btn = MicpeTaskbarBtnSize();
    int gap = MicpeTaskbarBtnGap();
    int btnH = btn;
    if (btnH > cy - DPI_SY(4))
        btnH = cy - DPI_SY(4);
    if (btnH < 8)
        btnH = cy;
    int btnY = (cy - btnH) / 2;
    int showW = DPI_SX(8);
    int margin = DPI_SX(4);

    int notifyW = _hwndNotify ? (int)SendMessage(_hwndNotify, PM_GET_WIDTH, 0, 0) : 0;
    int statusW = _hwndStatus ? Win11StatusCluster::Width() : 0;
    int systemW = notifyW + statusW + showW;

    int availTasks = cx - systemW - margin * 2 - btn * 2 - gap * 2;
    if (availTasks < 0)
        availTasks = 0;
    int taskW = _hwndTaskBar ? (int)SendMessage(_hwndTaskBar, PM_GET_WIDTH, (WPARAM)availTasks, 0) : 0;

    int groupW = btn + gap + btn + gap + taskW;
    int groupX;
    if (MicpeTaskbarCenter()) {
        groupX = (cx - groupW) / 2;
        if (groupX < margin)
            groupX = margin;
        if (groupX + groupW > cx - systemW - margin)
            groupX = cx - systemW - margin - groupW;
        if (groupX < 0)
            groupX = 0;
    } else {
        groupX = margin;
    }

    HDWP hdwp = BeginDeferWindowPos(6);
    if (_hwndStartWin11)
        DeferWindowPos(hdwp, _hwndStartWin11, 0, groupX, btnY, btn, btnH, SWP_NOZORDER | SWP_NOACTIVATE);
    if (_hwndSearchWin11)
        DeferWindowPos(hdwp, _hwndSearchWin11, 0, groupX + btn + gap, btnY, btn, btnH, SWP_NOZORDER | SWP_NOACTIVATE);
    if (_hwndTaskBar)
        DeferWindowPos(hdwp, _hwndTaskBar, 0, groupX + btn * 2 + gap * 2, 0, taskW, cy, SWP_NOZORDER | SWP_NOACTIVATE);
    if (_hwndStatus)
        DeferWindowPos(hdwp, _hwndStatus, 0, cx - showW - notifyW - statusW, 0, statusW, cy, SWP_NOZORDER | SWP_NOACTIVATE);
    if (_hwndNotify)
        DeferWindowPos(hdwp, _hwndNotify, 0, cx - showW - notifyW, 0, notifyW, cy, SWP_NOZORDER | SWP_NOACTIVATE);
    if (_hwndShowDesktop)
        DeferWindowPos(hdwp, _hwndShowDesktop, 0, cx - showW, 0, showW, cy, SWP_NOZORDER | SWP_NOACTIVATE);
    EndDeferWindowPos(hdwp);

    WindowRect rect(_hwnd);
    RECT work_area = {0, 0, GetSystemMetrics(SM_CXSCREEN), rect.top};
    if (memcmp(&_work_area, &work_area, sizeof(RECT)) != 0) {
        SystemParametersInfo(SPI_SETWORKAREA, 0, &work_area, 0);
        PostMessage(HWND_BROADCAST, WM_SETTINGCHANGE, SPI_SETWORKAREA, 0);
        // v0.7.21: single channel (broadcast above); the direct
        // SendMessage made ArrangeIcons run an extra time per switch.
        _work_area = work_area;
        CommandHook(g_Globals._hwndDesktop, TEXT("onDisplayChanged"));
    }
}

void DesktopBar::Resize(int cx, int cy)
{
    if (_win11) {
        LayoutWin11(cx, cy);
        return;
    }
    ///@todo general children resizing algorithm
    int quicklaunch_width = (int)SendMessage(_hwndQuickLaunch, PM_GET_WIDTH, 0, 0);
    int notifyarea_width = (int)SendMessage(_hwndNotify, PM_GET_WIDTH, 0, 0);
    //_log_(FmtString("Resize - %d,%d\r\n", cx, cy));
    HDWP hdwp = BeginDeferWindowPos(3);

    if (_hwndrebar)
        DeferWindowPos(hdwp, _hwndrebar, 0, _taskbar_pos, 1, cx - _taskbar_pos - (notifyarea_width + 1), cy - 2, SWP_NOZORDER | SWP_NOACTIVATE);
    else {
        if (_hwndQuickLaunch)
            DeferWindowPos(hdwp, _hwndQuickLaunch, 0, _taskbar_pos, 1, quicklaunch_width, cy - 2, SWP_NOZORDER | SWP_NOACTIVATE);

        if (_hwndTaskBar)
            DeferWindowPos(hdwp, _hwndTaskBar, 0, _taskbar_pos + quicklaunch_width, 1, cx - _taskbar_pos - quicklaunch_width - (notifyarea_width + 1), cy - 2, SWP_NOZORDER | SWP_NOACTIVATE);
    }

    if (_hwndNotify)
        DeferWindowPos(hdwp, _hwndNotify, 0, cx - (notifyarea_width + 3), 1, notifyarea_width, cy - 2, SWP_NOZORDER | SWP_NOACTIVATE);

    EndDeferWindowPos(hdwp);

    WindowRect rect(_hwnd);
    RECT work_area = {0, 0, GetSystemMetrics(SM_CXSCREEN), rect.top};
    if (memcmp(&_work_area, &work_area, sizeof(RECT)) != 0) {
        SystemParametersInfo(SPI_SETWORKAREA, 0, &work_area, 0);    // don't use SPIF_SENDCHANGE because then we have to wait for any message being delivered
        PostMessage(HWND_BROADCAST, WM_SETTINGCHANGE, SPI_SETWORKAREA, 0);
        // v0.7.21: single channel (broadcast above); the direct
        // SendMessage made ArrangeIcons run an extra time per switch.
        _work_area = work_area;
        CommandHook(g_Globals._hwndDesktop, TEXT("onDisplayChanged"));
    }
}

int DesktopBar::Command(int id, int code)
{
    static int isStartButtonHooked = -1;
    switch (id) {
    case IDC_START: {
        if (isStartButtonHooked == -1) {
            String def_value = TEXT("");
            BOOL isEmptyStartIcon = JCFG2_DEF("JS_STARTMENU", "start_icon", TEXT("")).ToString().compare(TEXT("empty")) == 0;
            if (isEmptyStartIcon) {
                def_value = TEXT("none");
            }
            isStartButtonHooked = 0;
            if (JCFG2_DEF("JS_STARTMENU", "start_command", def_value).ToString().compare(TEXT("none")) == 0) {
                isStartButtonHooked = 1;
            }
        }
        if (!isStartButtonHooked) ShowOrHideStartMenu();
        break;
    }
    case IDC_WIN11_SEARCH:
        // v0.7.8: the taskbar search button opens the same unified
        // search surface as the start-menu search box (the Win11
        // start menu with its search box focused). The standalone
        // panels search is retired; classic style falls back to
        // toggling the classic menu, whose search entry routes to
        // the same surface.
        if (MicpeWin11StartMenuEnabled()) {
            if (!MicpeOpenWin11Search(_hwnd))
                ShowOrHideStartMenu();
        } else {
            ShowOrHideStartMenu();
        }
        break;

    case IDC_WIN11_SHOWDESKTOP:
        // Same semantics as the core Win+D hotkey (close the start
        // menu first, otherwise toggle minimize-all). The hotkey
        // itself stays core-registered; no new RegisterHotKey here.
        ProcessHotKey(IDHK_DESKTOP);
        break;

    case IDC_WIN11_STATUS:
        // v0.7.8: the status cluster (network/volume/battery)
        // opens the quick-settings panel, like Windows 11.
        MicpeLaunchPanels(_hwnd, TEXT("--quick"));
        break;

    case ID_ABOUT_EXPLORER:
        explorer_about(g_Globals._hwndDesktop);
        break;

    case ID_DESKTOPBAR_SETTINGS:
        // MICPE-Shell: the unified settings program replaces the upstream
        // property sheet as the settings entry point.
        MicpeLaunchSettings(_hwnd, TEXT("taskbar"));
        break;

    case ID_MINIMIZE_ALL:
        g_Globals._desktop.ToggleMinimize();
        break;

    case ID_EXPLORE: {
        explorer_open_frame(SW_SHOWNORMAL, NULL, EXPLORER_OPEN_QUICKLAUNCH);
        break;
    }
    case ID_TASKMGR:
        MicpeLaunchTaskMgr(_hwnd);
        break;
    case FCIDM_SHVIEWLAST - 1: {
        DestroyWindow(g_Globals._hwndDesktopBar);
        DestroyWindow(g_Globals._hwndDesktop);
        break;
    }

#ifdef __REACTOS__
    case ID_TRAY_VOLUME:
        launch_file(_hwnd, TEXT("sndvol32.exe"), SW_SHOWNORMAL);    // launch volume control application
        break;

    case ID_VOLUME_PROPERTIES:
        launch_cpanel(_hwnd, TEXT("mmsys.cpl"));
        break;
#endif

    default:
        if (_hwndQuickLaunch)
            return (int)SendMessage(_hwndQuickLaunch, WM_COMMAND, MAKEWPARAM(id, code), 0);
        else
            return 1;
    }

    return 0;
}


// MICPE-Shell v0.7.0: mirror the Win11 start menu's open state onto
// the visible start button. The Win11 menu hides asynchronously (Esc /
// outside click), unlike the modal classic menu, so it reports every
// show/hide through here (declared in micpe/win11startmenu.h).
void MicpeSyncStartButtonState(HWND bar, bool open)
{
    DesktopBar *self = GET_WINDOW(DesktopBar, bar);
    if (!self)
        return;
    if (self->IsWin11Style()) {
        self->SetStartButtonMenuOpen(open);
    } else {
        HWND btn = GetDlgItem(bar, IDC_START);
        if (btn)
            Button_SetState(btn, open ? TRUE : FALSE);
    }
}

void DesktopBar::ShowOrHideStartMenu()
{
    // MICPE-Shell v0.7.0: JS_STARTMENU.style=win11 routes to the Win11
    // start menu window; "classic" (or a window-creation failure inside
    // the toggle, logged there) keeps the StartMenuRoot path below.
    if (MicpeWin11StartMenuEnabled() && MicpeToggleWin11StartMenu(_hwnd)) {
        MicpeSyncStartButtonState(_hwnd, MicpeWin11StartMenuVisible());
        return;
    }

    if (_startMenuRoot) {
        if (_win11) {
            // Win11 start button shows the pressed/accent state while
            // the menu tracks (TrackStartmenu runs a nested loop, so
            // the button still repaints).
            SetStartButtonMenuOpen(true);
        } else {
            // set the Button, if not set
            if (!Button_GetState(_hwndStartButton))
                Button_SetState(_hwndStartButton, TRUE);
        }

        if (_startMenuRoot->IsStartMenuVisible())
            _startMenuRoot->CloseStartMenu();
        else
            _startMenuRoot->TrackStartmenu();

        // StartMenu was closed, release button state
        if (_win11)
            SetStartButtonMenuOpen(false);
        else
            Button_SetState(_hwndStartButton, FALSE);
    }
}


// copy data structure for tray notifications
struct TrayNotifyCDS {
    DWORD   cookie;
    DWORD   notify_code;
    NOTIFYICONDATA nicon_data;
};

static LRESULT IconIdentifierEvent(COPYDATASTRUCT *pcds)
{
    POINT cursorPos;
    GetCursorPos(&cursorPos);

    TrayNotifyCDS *ptr = (TrayNotifyCDS *)pcds->lpData;
    switch (ptr->notify_code)
    {
    case 2:
        return MAKELONG(16, 16);
    default:
        return MAKELONG(cursorPos.x, cursorPos.y);
    }

    return 0;
}

typedef struct _APPBARDATA_WIN10
{
    DWORD cbSize;
    DWORD hWnd;
    UINT uCallbackMessage;
    UINT uEdge;
    RECT rc;
    LPARAM lParam; // message specific
#ifndef _WIN64
    DWORD  dwPadding1;
#endif
}APPBARDATA_WIN10, *PAPPBARDATA_WIN10;

/* Win10 */
typedef struct
{
    APPBARDATA_WIN10 abd;
    DWORD  dwMessage;
    DWORD  dwPadding1;
    HANDLE hSharedMemory;
#ifndef _WIN64
    DWORD  dwPadding2;
#endif
    DWORD  dwSourceProcessId;
    DWORD  dwPadding3;
}APPBARMSGDATA_WIN10, *PAPPBARMSGDATA_WIN10;
typedef const APPBARMSGDATA_WIN10 *PCAPPBARMSGDATA_WIN10;

// Data sent with AppBar Message
typedef struct _SHELLAPPBARDATA
{
    _SHELLAPPBARDATA(APPBARDATA_WIN10& abdsrc) :abd(abdsrc) {}

    const APPBARDATA_WIN10& abd;
    /**/
    DWORD  dwMessage;
    HANDLE hSharedMemory;
    DWORD  dwSourceProcessId;
    /**/
} SHELLAPPBARDATA, *PSHELLAPPBARDATA;

static LRESULT HandleAppBarMessage(PSHELLAPPBARDATA psad)
{
    LRESULT lResult = 0;
    if (psad == NULL) return 0;
    switch (psad->dwMessage) {
    case ABM_GETSTATE:
        /* Returns the current TaskBar state(0:autohide, 1:alwaysontop) */
        break;
    case ABM_GETTASKBARPOS: {
        PAPPBARDATA_WIN10 pabd = NULL;
        if (psad->hSharedMemory) {
            pabd = (APPBARDATA_WIN10 *)SHLockShared(psad->hSharedMemory, psad->dwSourceProcessId);
        }
        if (pabd) {
            GetWindowRect(g_Globals._hwndDesktopBar, &(pabd->rc));
            pabd->uEdge = ABE_BOTTOM;
            SHUnlockShared(psad);
            lResult = 1;
        }
        break;
    }
    }

    return lResult;
}

static LRESULT ProcessAppBarMessage(COPYDATASTRUCT *pcds)
{
    LRESULT lResult = 0;

    switch (pcds->cbData) {
    case sizeof(APPBARMSGDATA_WIN10) : {
        PAPPBARMSGDATA_WIN10 pamd = (PAPPBARMSGDATA_WIN10)pcds->lpData;
        //TRACE("APPBARDATA_WIN10: %u", pamd->abd.cbSize);
        if (sizeof(APPBARDATA_WIN10) != pamd->abd.cbSize)
            break;
        //TRACE("dwMessage: %u", pamd->dwMessage);
        SHELLAPPBARDATA sbd((APPBARDATA_WIN10&)(pamd->abd));
        sbd.dwMessage = pamd->dwMessage;
        sbd.hSharedMemory = pamd->hSharedMemory;
        sbd.dwSourceProcessId = pamd->dwSourceProcessId;
        lResult = HandleAppBarMessage(&sbd);
        break;
    }
    default: {
        //TRACE("Unknown APPBARMSGDATA size: %u", pcds->cbData);
    }
    }
    return lResult;
}

#define SH_APPBAR_DATA 0
#define SH_TRAY_DATA 1
#define SH_TRAY_ICON_IDENT_DATA 3

LRESULT DesktopBar::ProcessCopyData(COPYDATASTRUCT *pcds)
{
    // Is this a tray notification message?
    if (pcds->dwData == SH_APPBAR_DATA) {
        return ProcessAppBarMessage(pcds);
    } else if (pcds->dwData == SH_TRAY_DATA) {
        TrayNotifyCDS *ptr = (TrayNotifyCDS *)pcds->lpData;
        NotifyArea *notify_area = GET_WINDOW(NotifyArea, _hwndNotify);
        if (notify_area)
            return notify_area->ProcessTrayNotification(ptr->notify_code, &ptr->nicon_data);
    } else if (pcds->dwData == SH_TRAY_ICON_IDENT_DATA) {
        // v0.7.0: GetRect answers come from the tray visual layer's
        // recorded icon rectangles (NotifyArea::HandleIconIdent);
        // the cursor-position approximation remains only as the
        // no-NotifyArea fallback.
        NotifyArea *notify_area = GET_WINDOW(NotifyArea, _hwndNotify);
        if (notify_area)
            return notify_area->HandleIconIdent(pcds);
        return IconIdentifierEvent(pcds);
    }

    return FALSE;
}


void DesktopBar::ControlResize(WPARAM wparam, LPARAM lparam)
{
    PRECT dragRect = (PRECT) lparam;
    //int screenWidth = GetSystemMetrics(SM_CXSCREEN);
    int screenHeight = GetSystemMetrics(SM_CYSCREEN);

    ///@todo write code for taskbar being at sides or top.

    switch (wparam) {
    case WMSZ_BOTTOM: ///@todo Taskbar is at the top of the screen
        break;

    case WMSZ_TOP:    // Taskbar is at the bottom of the screen
        dragRect->top = screenHeight - ((screenHeight - dragRect->top) / DESKTOPBARBAR_HEIGHT) * DESKTOPBARBAR_HEIGHT;
        if (dragRect->top < screenHeight / 2)
            dragRect->top = screenHeight - ((screenHeight / 2 / DESKTOPBARBAR_HEIGHT) * DESKTOPBARBAR_HEIGHT);
        else if (dragRect->top > screenHeight - DESKTOPBARBAR_HEIGHT)
            dragRect->top = screenHeight - DESKTOPBARBAR_HEIGHT;
        break;

    case WMSZ_RIGHT:  ///@todo Taskbar is at the left of the screen
        break;

    case WMSZ_LEFT:   ///@todo Taskbar is at the right of the screen
        break;
    }
}


#ifdef __REACTOS__

void DesktopBar::AddTrayIcons()
{
    _trayIcon.Add(SmallIcon(IDI_SPEAKER), ResString(IDS_VOLUME));
}

void DesktopBar::TrayClick(UINT id, int btn)
{
    switch (id) {
    case ID_TRAY_VOLUME:
        if (btn == TRAYBUTTON_LEFT)
            SetTimer(_hwnd, ID_TRAY_VOLUME, 500, NULL); // wait a bit to correctly handle double clicks
        else {
            PopupMenu menu(IDM_VOLUME);
            SetMenuDefaultItem(menu, 0, MF_BYPOSITION);
            menu.TrackPopupMenuAtPos(_hwnd, GetMessagePos());
        }
        break;
    }
}

void DesktopBar::TrayDblClick(UINT id, int btn)
{
    switch (id) {
    case ID_TRAY_VOLUME:
        KillTimer(_hwnd, ID_TRAY_VOLUME);   // finish one-click timer
        launch_file(_hwnd, TEXT("sndvol32.exe"), SW_SHOWNORMAL);    // launch volume control application
        break;
    }
}

#endif
