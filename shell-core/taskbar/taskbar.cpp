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
 */


//
// Explorer clone
//
// taskbar.cpp
//
// Martin Fuchs, 16.08.2003
//


#include <precomp.h>
#include <WinUser.h>
#include <vector>
#include "../resource.h"
#include "taskbar.h"
#include "desktopbar.h"
#include "traynotify.h" // for NOTIFYAREA_WIDTH_DEF
#include "../micpe/micpe_components.h"
#include "../micpe/win11menu.h"


DynamicFct<BOOL (WINAPI *)(HWND hwnd)> g_SetTaskmanWindow(TEXT("user32"), "SetTaskmanWindow");
DynamicFct<BOOL (WINAPI *)(HWND hwnd)> g_RegisterShellHookWindow(TEXT("user32"), "RegisterShellHookWindow");
DynamicFct<BOOL (WINAPI *)(HWND hwnd)> g_DeregisterShellHookWindow(TEXT("user32"), "DeregisterShellHookWindow");


DynamicFct<BOOL (WINAPI*)(HWND hWnd, DWORD dwType)> g_RegisterShellHook(TEXT("shell32"), (LPCSTR)0xb5);

// constants for RegisterShellHook()
#define RSH_UNREGISTER          0
#define RSH_REGISTER            1
#define RSH_PROGMAN             2
#define RSH_TASKMGR             3


#ifdef _WIN64
#define GCL_HICON GCLP_HICON
#define GCL_HICONSM GCLP_HICONSM
#endif

TaskBarEntry::TaskBarEntry()
{
    _id = 0;
    _hbmp = 0;
    _bmp_idx = 0;
    _used = 0;
    _btn_idx = 0;
    _fsState = 0;
    _pid = 0;
    _hIcon = 0;
    _iconOwned = false;
}

TaskBarMap::~TaskBarMap()
{
    while (!empty()) {
        iterator it = begin();
        DeleteBitmap(it->second._hbmp);
        erase(it);
    }
}


TaskBar::TaskBar(HWND hwnd)
    :  super(hwnd),
       WM_SHELLHOOK(RegisterWindowMessage(WINMSG_SHELLHOOK)),
       _tooltip(hwnd)
{
    _last_btn_width = 0;
    _win11 = false;
    _hoverGroup = -1;
    _pressGroup = -1;
    _tracking = false;
    _btnWidth = 0;
    _showTitles = false;
    _hwndGroupPopup = 0;

    _mmMetrics_org.cbSize = sizeof(MINIMIZEDMETRICS);

    SystemParametersInfo(SPI_GETMINIMIZEDMETRICS, sizeof(_mmMetrics_org), &_mmMetrics_org, 0);

    // configure the window manager to hide windows when they are minimized
    // This is neccessary to enable shell hook messages.
    if (!(_mmMetrics_org.iArrange & ARW_HIDE)) {
        MINIMIZEDMETRICS _mmMetrics_new = _mmMetrics_org;

        _mmMetrics_new.iArrange |= ARW_HIDE;

        SystemParametersInfo(SPI_SETMINIMIZEDMETRICS, sizeof(_mmMetrics_new), &_mmMetrics_new, 0);
    }
}

TaskBar::~TaskBar()
{
    CloseGroupPopup();
    for (size_t i = 0; i < _groups.size(); ++i)
        if (_groups[i].iconOwned && _groups[i].hIcon)
            DestroyIcon(_groups[i].hIcon);
    for (TaskBarMap::iterator it = _map.begin(); it != _map.end(); ++it)
        if (it->second._iconOwned && it->second._hIcon)
            DestroyIcon(it->second._hIcon);

    if (g_RegisterShellHook)
        (*g_RegisterShellHook)(_hwnd, RSH_UNREGISTER);

    if (g_DeregisterShellHookWindow)
        (*g_DeregisterShellHookWindow)(_hwnd);
    else
        KillTimer(_hwnd, 0);

    if (g_SetTaskmanWindow)
        (*g_SetTaskmanWindow)(0);

    SystemParametersInfo(SPI_GETMINIMIZEDMETRICS, sizeof(_mmMetrics_org), &_mmMetrics_org, 0);
}

HWND TaskBar::Create(HWND hwndParent)
{
    ClientRect clnt(hwndParent);

    int taskbar_pos = 80;   // This start position will be adjusted in DesktopBar::Resize().
    static BtnWindowClass wcTaskBar(CLASSNAME_TASKBAR);
    wcTaskBar.hbrBackground = TASKBAR_BRUSH();
    return Window::Create(WINDOW_CREATOR(TaskBar), 0,
                          wcTaskBar, TITLE_TASKBAR,
                          WS_CHILD | WS_VISIBLE | CCS_TOP | CCS_NODIVIDER | CCS_NORESIZE,
                          taskbar_pos, clnt.top + 1, clnt.right - taskbar_pos - (NOTIFYAREA_WIDTH_DEF + 1), clnt.bottom - 2, hwndParent);
}

LRESULT TaskBar::Init(LPCREATESTRUCT pcs)
{
    if (super::Init(pcs))
        return 1;

    /* FIXME: There's an internal padding for non-flat toolbar. Get rid of it somehow. */
    DWORD ws = WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN | CCS_TOP |
               CCS_NODIVIDER | TBSTYLE_LIST | TBSTYLE_TOOLTIPS | TBSTYLE_WRAPABLE | TBSTYLE_FLAT;

    _htoolbar = CreateToolbarEx(_hwnd, ws /* |TBSTYLE_AUTOSIZE */, IDW_TASKTOOLBAR, 0, 0, 0, NULL,
                                0, 0, 0, TASKBAR_ICON_SIZE, TASKBAR_ICON_SIZE, sizeof(TBBUTTON));

    SendMessage(_htoolbar, TB_SETBUTTONWIDTH, 0, MAKELONG(TASKBUTTONWIDTH_MAX, TASKBUTTONWIDTH_MAX));
    //RECT rc;
    //GetWindowRect(_htoolbar, &rc);
    //MoveWindow(_htoolbar, rc.left, rc.top, rc.right - rc.left, 48, TRUE);
    //SendMessage(_htoolbar, TB_SETEXTENDEDSTYLE, 0, TBSTYLE_EX_MIXEDBUTTONS);
    //SendMessage(_htoolbar, TB_SETDRAWTEXTFLAGS, DT_CENTER|DT_VCENTER, DT_CENTER|DT_VCENTER);
    //SetWindowFont(_htoolbar, GetStockFont(DEFAULT_GUI_FONT), FALSE);
    //SendMessage(_htoolbar, TB_SETPADDING, 0, MAKELPARAM(8,8));

    // set metrics for the Taskbar toolbar to enable button spacing
    TBMETRICS metrics;

    metrics.cbSize = sizeof(TBMETRICS);
    metrics.dwMask = TBMF_BARPAD | TBMF_BUTTONSPACING;
    metrics.cxBarPad = 0;
    metrics.cyBarPad = JCFG_TB(2, "padding-top").ToInt();
    metrics.cxButtonSpacing = 3;
    metrics.cyButtonSpacing = 0;

    SendMessage(_htoolbar, TB_SETMETRICS, 0, (LPARAM)&metrics);

    _next_id = IDC_FIRST_APP;

    // register the taskbar window as task manager window to make the following call to RegisterShellHookWindow working
    if (g_SetTaskmanWindow)
        (*g_SetTaskmanWindow)(_hwnd);

    if (g_RegisterShellHookWindow) {
        LOG(TEXT("Using shell hooks for notification of shell events."));

        (*g_RegisterShellHookWindow)(_hwnd);
    } else {
        LOG(TEXT("Shell hooks not available."));

        SetTimer(_hwnd, 0, 200, NULL);
    }

    if (g_RegisterShellHook)
    {
        OSVERSIONINFO osInfo;
        osInfo.dwOSVersionInfoSize = sizeof(OSVERSIONINFO);
        GetVersionEx(&osInfo);

        (*g_RegisterShellHook)(NULL, RSH_REGISTER);

        if (osInfo.dwPlatformId == VER_PLATFORM_WIN32_WINDOWS)
            (*g_RegisterShellHook)(_hwnd, RSH_PROGMAN);
        else
            (*g_RegisterShellHook)(_hwnd, RSH_TASKMGR);
    }
    // v0.7.0: pick classic toolbar vs Win11 self-drawn buttons from
    // JS_TASKBAR.style (ApplyWin11Config refreshes accordingly).
    ApplyWin11Config();

    return 0;
}

LRESULT TaskBar::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    switch (nmsg) {
    case WM_PAINT:
        if (_win11) {
            PaintWin11();
            return 0;
        }
        goto def;

    case WM_ERASEBKGND:
        if (_win11)
            return 1;
        goto def;

    case WM_SIZE:
        if (_win11) {
            CloseGroupPopup();
            InvalidateRect(_hwnd, NULL, FALSE);
            break;
        }
        SendMessage(_htoolbar, WM_SIZE, 0, 0);
        ResizeButtons();
        break;

    case WM_TIMER:
        Refresh();
        return 0;

    case PM_GET_WIDTH:
        if (_win11)
            return LayoutWin11((int)wparam);
        goto def;

    case PM_REFRESH_CONFIG:
        ApplyWin11Config();
        return 0;

    case PM_GROUP_POPUP_CLOSED:
        _hwndGroupPopup = 0;
        return 0;

    case WM_MOUSEMOVE:
        if (_win11) {
            POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
            int g = HitGroup(pt);
            if (g != _hoverGroup) {
                _hoverGroup = g;
                InvalidateRect(_hwnd, NULL, FALSE);
            }
            if (g >= 0 && !_tracking) {
                TRACKMOUSEEVENT tme;
                tme.cbSize = sizeof(tme);
                tme.dwFlags = TME_LEAVE;
                tme.hwndTrack = _hwnd;
                tme.dwHoverTime = 0;
                if (TrackMouseEvent(&tme))
                    _tracking = true;
            }
            return 0;
        }
        goto def;

    case WM_MOUSELEAVE:
        if (_win11) {
            _tracking = false;
            if (_hoverGroup >= 0) {
                _hoverGroup = -1;
                InvalidateRect(_hwnd, NULL, FALSE);
            }
            return 0;
        }
        goto def;

    case WM_LBUTTONDOWN:
        if (_win11) {
            POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
            _pressGroup = HitGroup(pt);
            if (_pressGroup >= 0)
                SetCapture(_hwnd);
            InvalidateRect(_hwnd, NULL, FALSE);
            return 0;
        }
        goto def;

    case WM_LBUTTONUP:
        if (_win11) {
            POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
            int g = HitGroup(pt);
            int pressed = _pressGroup;
            _pressGroup = -1;
            if (GetCapture() == _hwnd)
                ReleaseCapture();
            InvalidateRect(_hwnd, NULL, FALSE);
            if (g >= 0 && g == pressed)
                OnGroupClick(g);
            return 0;
        }
        goto def;

    case WM_RBUTTONUP:
        if (_win11) {
            POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
            int g = HitGroup(pt);
            if (g >= 0) {
                POINT screenPt = pt;
                ClientToScreen(_hwnd, &screenPt);
                OnGroupRightClick(g, screenPt);
            }
            return 0;
        }
        goto def;

    case WM_CAPTURECHANGED:
        if (_win11) {
            _pressGroup = -1;
            InvalidateRect(_hwnd, NULL, FALSE);
            return 0;
        }
        goto def;

    case WM_CONTEXTMENU: {
        if (_win11) {
            POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
            ScreenToClient(_hwnd, &pt);
            if (HitGroup(pt) >= 0)
                break;  // group menu already shown on WM_RBUTTONUP
            goto def;
        }
        Point pt(lparam);
        ScreenToClient(_htoolbar, &pt);

        if ((HWND)wparam == _htoolbar && SendMessage(_htoolbar, TB_HITTEST, 0, (LPARAM)&pt) >= 0)
            break;  // avoid displaying context menu for application button _and_ desktop bar at the same time

        goto def;
    }

    case PM_GET_LAST_ACTIVE:
        return (LRESULT)(HWND)_last_foreground_wnd;

    case WM_SYSCOLORCHANGE:
        SendMessage(_htoolbar, WM_SYSCOLORCHANGE, 0, 0);
        if (_win11)
            InvalidateRect(_hwnd, NULL, FALSE);
        break;

    default: def:
        if (nmsg == WM_SHELLHOOK) {
            switch (wparam) {
            case HSHELL_WINDOWCREATED:
            case HSHELL_WINDOWDESTROYED:
            case HSHELL_WINDOWACTIVATED:
            case HSHELL_REDRAW:
#ifdef HSHELL_FLASH
            case HSHELL_FLASH:
#endif
/*
already be handled by HSHELL_WINDOWCREATED
#ifdef HSHELL_RUDEAPPACTIVATED
            case HSHELL_RUDEAPPACTIVATED:
#endif
*/
                Refresh();
                break;
            }
        } else {
            return super::WndProc(nmsg, wparam, lparam);
        }
    }

    return 0;
}

int TaskBar::Command(int id, int code)
{
    TaskBarMap::iterator found = _map.find_id(id);

    if (found != _map.end()) {
        ActivateApp(found);
        return 0;
    }

    return super::Command(id, code);
}

int TaskBar::Notify(int id, NMHDR *pnmh)
{
    if (_win11 && pnmh->code == TTN_GETDISPINFO) {
        LPNMTTDISPINFO pdi = (LPNMTTDISPINFO)pnmh;
        int idx = (int)pnmh->idFrom;
        if (idx >= 0 && idx < (int)_groups.size()) {
            const Win11TaskGroup &g = _groups[idx];
            if (g.windows.size() > 1)
                _tipBuffer.printf(TEXT("%s (%d)"), g.title.c_str(), (int)g.windows.size());
            else
                _tipBuffer = g.title;
            pdi->lpszText = _tipBuffer.str();
        }
        return 0;
    }

    if (pnmh->hwndFrom == _htoolbar) {
        switch (pnmh->code) {
        case NM_RCLICK: {
            TBBUTTONINFO btninfo;
            TaskBarMap::iterator it;
            Point pt(GetMessagePos());
            ScreenToClient(_htoolbar, &pt);

            btninfo.cbSize = sizeof(TBBUTTONINFO);
            btninfo.dwMask = TBIF_BYINDEX | TBIF_COMMAND;

            int idx = (int)SendMessage(_htoolbar, TB_HITTEST, 0, (LPARAM)&pt);

            if (idx >= 0 &&
                SendMessage(_htoolbar, TB_GETBUTTONINFO, idx, (LPARAM)&btninfo) != -1 &&
                (it = _map.find_id(btninfo.idCommand)) != _map.end()) {
                //TaskBarEntry& entry = it->second;

                //ActivateApp(it, false, false);  // don't restore minimized windows on right button click

                static DynamicFct<DWORD(STDAPICALLTYPE *)(RESTRICTIONS)> pSHRestricted(TEXT("SHELL32"), "SHRestricted");
                if (pSHRestricted && !(*pSHRestricted)(REST_NOTRAYCONTEXTMENU))
                    ShowAppSystemMenu(it);
            }
            break;
        }
        case NM_CUSTOMDRAW: {
            LPNMTBCUSTOMDRAW lptbcd = (LPNMTBCUSTOMDRAW)pnmh;
            switch (lptbcd->nmcd.dwDrawStage) {
            case CDDS_PREPAINT:
                return CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT;
            case CDDS_ITEMPREPAINT: {
                // Draw the button face ourselves from the unified
                // theme: the toolbar visual style is light-only and
                // would paint a pale-blue checked button in dark mode.
                HDC hdc = lptbcd->nmcd.hdc;
                RECT rc = lptbcd->nmcd.rc;
                COLORREF face = TASKBAR_BKCOLOR();
                if (lptbcd->nmcd.uItemState & CDIS_CHECKED)
                    face = MicpeBlendColor(face, THEME_ACCENT(), 22);
                else if (lptbcd->nmcd.uItemState & CDIS_HOT)
                    face = MicpeBlendColor(face, TASKBAR_TEXTCOLOR(), 10);
                RECT faceRc = {rc.left + 2, rc.top + 2, rc.right - 2, rc.bottom - 2};
                MicpeFillRoundRectAA(hdc, faceRc, 4, face);
                TBBUTTONINFO bi;
                memset(&bi, 0, sizeof(bi));
                bi.cbSize = sizeof(bi);
                bi.dwMask = TBIF_TEXT | TBIF_IMAGE;
                TCHAR text[128] = { 0 };
                bi.pszText = text;
                bi.cchText = 128;
                int iconW = 0;
                if (SendMessage(_htoolbar, TB_GETBUTTONINFO, lptbcd->nmcd.dwItemSpec, (LPARAM)&bi) != -1) {
                    HIMAGELIST himl = (HIMAGELIST)SendMessage(_htoolbar, TB_GETIMAGELIST, 0, 0);
                    int cx = 16, cy = 16;
                    if (himl)
                        ImageList_GetIconSize(himl, &cx, &cy);
                    if (himl && bi.iImage >= 0) {
                        ImageList_Draw(himl, bi.iImage, hdc, rc.left + 8,
                                       rc.top + (rc.bottom - rc.top - cy) / 2, ILD_TRANSPARENT);
                        iconW = cx + 8;
                    }
                    SetBkMode(hdc, TRANSPARENT);
                    SetTextColor(hdc, TASKBAR_TEXTCOLOR());
                    HFONT font = (HFONT)SendMessage(_htoolbar, WM_GETFONT, 0, 0);
                    HGDIOBJ of = font ? SelectObject(hdc, font) : NULL;
                    RECT tr = rc;
                    tr.left += 8 + iconW;
                    tr.right -= 4;
                    DrawText(hdc, text, -1, &tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
                    if (of)
                        SelectObject(hdc, of);
                }
                return CDRF_SKIPDEFAULT | CDRF_NOTIFYPOSTPAINT;
            }
            case CDDS_ITEMPOSTPAINT: {
                // Unified theme accent: the active app's button carries
                // a Win11-style accent underline (JS_THEME/accent,
                // synced to JS_TASKBAR/bkcolor2 by Settings).
                if (lptbcd->nmcd.uItemState & CDIS_CHECKED) {
                    RECT rc = lptbcd->nmcd.rc;
                    rc.top = rc.bottom - 3;
                    rc.left += 8;
                    rc.right -= 8;
                    if (rc.right > rc.left) {
                        MicpeFillRoundRectAA(lptbcd->nmcd.hdc, rc, (rc.bottom - rc.top) / 2, THEME_ACCENT());
                    }
                }
                return CDRF_DODEFAULT;
            }
            default:
                return CDRF_DODEFAULT;
            }
        }
        default:
            return super::Notify(id, pnmh);
        }
    }
    return 0;
}


void TaskBar::ActivateApp(TaskBarMap::iterator it, bool can_minimize, bool can_restore)
{
    HWND hwnd = it->first;

    bool minimize_it = can_minimize && !IsIconic(hwnd) &&
                       (hwnd == GetForegroundWindow() || hwnd == _last_foreground_wnd);
    MicpeTaskbarLog(TEXT("ActivateApp hwnd=%p fg=%p last=%p minimize=%d"),
                    hwnd, GetForegroundWindow(), _last_foreground_wnd, (int)minimize_it);

    // switch to selected application window
    if (can_restore && !minimize_it)
        if (IsIconic(hwnd))
            PostMessage(hwnd, WM_SYSCOMMAND, SC_RESTORE, 0);

    // In case minimize_it is true, we _have_ to switch to the app before
    // posting SW_MINIMIZE to be compatible with some applications (e.g. "Sleipnir")
    SetForegroundWindow(hwnd);

    if (minimize_it) {
        PostMessage(hwnd, WM_SYSCOMMAND, SC_MINIMIZE, 0);
        _last_foreground_wnd = 0;
    } else
        _last_foreground_wnd = hwnd;

    Refresh();
}

#define ENABLESYSMENUITEM(m, item, cond) EnableMenuItem((m), (item), \
MF_BYCOMMAND | ((cond)?MF_ENABLED:MF_GRAYED))

void TaskBar::ShowAppSystemMenu(TaskBarMap::iterator it)
{
    HWND hTaskWindow = it->first;
    HMENU hmenu = GetSystemMenu(it->first, FALSE);

    if (hmenu) {
        POINT pt;
        GetCursorPos(&pt);

        WINDOWPLACEMENT wndpl;
        wndpl.length = sizeof(WINDOWPLACEMENT);
        GetWindowPlacement(hTaskWindow, &wndpl);
        UINT showCmd = wndpl.showCmd;
        DWORD taskbarThreadID = GetWindowThreadProcessId(_hwnd, NULL);
        DWORD taskWindowThreadID = GetWindowThreadProcessId(hTaskWindow, NULL);

        AttachThreadInput(taskbarThreadID, taskWindowThreadID, TRUE);
        SetWindowPos(hTaskWindow, HWND_TOP, 0, 0, 0, 0, SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE);
        AttachThreadInput(taskbarThreadID, taskWindowThreadID, FALSE);

        if (GetClassLongPtr(hTaskWindow, GCL_STYLE) & CS_NOCLOSE)
            DeleteMenu(hmenu, SC_CLOSE, MF_BYCOMMAND);

        ENABLESYSMENUITEM(hmenu, SC_RESTORE, showCmd != SW_SHOWNORMAL);
        ENABLESYSMENUITEM(hmenu, SC_MOVE, showCmd == SW_SHOWNORMAL);
        ENABLESYSMENUITEM(hmenu, SC_SIZE, showCmd == SW_SHOWNORMAL);
        ENABLESYSMENUITEM(hmenu, SC_MINIMIZE, showCmd != SW_SHOWMINIMIZED);
        ENABLESYSMENUITEM(hmenu, SC_MAXIMIZE, showCmd != SW_SHOWMAXIMIZED);

        SendMessage(hTaskWindow, WM_INITMENUPOPUP, (WPARAM)hmenu, MAKELPARAM(0, TRUE));
        SendMessage(hTaskWindow, WM_INITMENU, (WPARAM)hmenu, 0);

        int cmd = TrackPopupMenu(hmenu, TPM_RETURNCMD | TPM_RECURSE, pt.x, pt.y, 0, _hwnd, NULL);

        if (cmd) {
            //ActivateApp(it, false, false);  // reactivate window after the context menu has closed
            PostMessage(hTaskWindow, WM_SYSCOMMAND, cmd, 0);
        }
    }
}


// v0.7.8: the WM_GETICON probes use a 200ms abort-if-hung guard
// (was 1000ms): a hung window must not stall taskbar refreshes.
// The Win11 layer resolves task icons through
// MicpeResolveTaskIconForWindow below (identity-first, validated,
// cached); these helpers remain for the classic button path.
HICON get_window_icon_small(HWND hwnd)
{
    HICON hIcon = 0;

    SendMessageTimeout(hwnd, WM_GETICON, ICON_SMALL2, 0, SMTO_ABORTIFHUNG, 200, (PDWORD_PTR)&hIcon);

    if (!hIcon)
        SendMessageTimeout(hwnd, WM_GETICON, ICON_SMALL, 0, SMTO_ABORTIFHUNG, 200, (PDWORD_PTR)&hIcon);

    if (!hIcon)
        SendMessageTimeout(hwnd, WM_GETICON, ICON_BIG, 0, SMTO_ABORTIFHUNG, 200, (PDWORD_PTR)&hIcon);

    if (!hIcon)
        hIcon = (HICON)GetClassLongPtr(hwnd, GCL_HICONSM);

    if (!hIcon)
        hIcon = (HICON)GetClassLongPtr(hwnd, GCL_HICON);

    if (!hIcon)
        SendMessageTimeout(hwnd, WM_QUERYDRAGICON, 0, 0, 0, 200, (PDWORD_PTR)&hIcon);

    return hIcon;
}

HICON get_window_icon_big(HWND hwnd, bool allow_from_class)
{
    HICON hIcon = 0;

    SendMessageTimeout(hwnd, WM_GETICON, ICON_BIG, 0, SMTO_ABORTIFHUNG, 200, (PDWORD_PTR)&hIcon);

    if (!hIcon)
        SendMessageTimeout(hwnd, WM_GETICON, ICON_SMALL2, 0, SMTO_ABORTIFHUNG, 200, (PDWORD_PTR)&hIcon);

    if (!hIcon)
        SendMessageTimeout(hwnd, WM_GETICON, ICON_SMALL, 0, SMTO_ABORTIFHUNG, 200, (PDWORD_PTR)&hIcon);

    if (allow_from_class) {
        if (!hIcon)
            hIcon = (HICON)GetClassLongPtr(hwnd, GCL_HICON);

        if (!hIcon)
            hIcon = (HICON)GetClassLongPtr(hwnd, GCL_HICONSM);
    }

    if (!hIcon)
        SendMessageTimeout(hwnd, WM_QUERYDRAGICON, 0, 0, 0, 200, (PDWORD_PTR)&hIcon);

    return hIcon;
}

// v0.7.8 identity-first task icon resolution (defined with the
// Win11 layer below): keeps a validated good icon, otherwise
// resolves through MicpeWindowIcon (WM_GETICON -> class icons ->
// exe resource, process-cached) and validates the result, so the
// generic placeholder can never overwrite a good icon.
static HICON MicpeResolveTaskIconForWindow(HWND hwnd, HICON existing, bool existingOwned, bool &ownedOut);
static bool MicpeTaskIconIsGood(HICON icon);


static int isTopWindow(HWND hwnd)
{
    if (GetParent(hwnd)) return 0;
    if (GetWindow(hwnd, GW_OWNER)) return 0;
    return 1;
}

// fill task bar with buttons for enumerated top level windows
BOOL CALLBACK TaskBar::EnumWndProc(HWND hwnd, LPARAM lparam)
{
    TaskBar *pThis = (TaskBar *)lparam;

    DWORD style = GetWindowStyle(hwnd);
    DWORD ex_style = GetWindowExStyle(hwnd);

    if ((style & WS_VISIBLE) && !(ex_style & WS_EX_TOOLWINDOW) &&
        ((ex_style & WS_EX_APPWINDOW) | isTopWindow(hwnd))) {
        TCHAR title[BUFFER_LEN] = {0};
        TCHAR strbuffer[BUFFER_LEN] = {0};

        if (!GetWindowText(hwnd, title, BUFFER_LEN))
            title[0] = '\0';

        //do not show 'Windows Shell Experience Host' Window
        //TODO:check not only titlename but processname
        String str_title = title;
        if (str_title.find(TEXT("Windows Shell Experience ")) != String::npos) {
            return TRUE;
        }

        //do not show 'Windows 10's Metro Window
        if (!GetClassName(hwnd, strbuffer, BUFFER_LEN))
            strbuffer[0] = '\0';
        str_title = strbuffer;
        if (str_title.find(TEXT("ApplicationFrameWindow")) != String::npos ||
            str_title.find(TEXT("Windows.UI.Core.CoreWindow")) != String::npos) {
            return TRUE;
        }

        TaskBarMap::iterator found = pThis->_map.find(hwnd);
        int last_id = 0;

        if (found != pThis->_map.end()) {
            last_id = found->second._id;

            if (!last_id)
                found->second._id = pThis->_next_id++;
        } else {
            HBITMAP hbmp;
            // v0.7.8: identity-first, validated icon (WM_GETICON
            // -> class icons -> exe resource). The generic
            // IDI_APPLICATION placeholder is never baked into the
            // button bitmap; the built-in app icon stands in when
            // the window has no usable icon of its own.
            bool iconOwned = false;
            HICON hIcon = MicpeResolveTaskIconForWindow(hwnd, NULL, false, iconOwned);

            if (hIcon) {
                hbmp = create_bitmap_from_icon(hIcon, TASKBAR_BRUSH(), WindowCanvas(pThis->_htoolbar), TASKBAR_ICON_SIZE);
                if (iconOwned)
                    DestroyIcon(hIcon);
            } else
                hbmp = 0;

            TBADDBITMAP ab = {0, (UINT_PTR)hbmp};
            int bmp_idx = (int)SendMessage(pThis->_htoolbar, TB_ADDBITMAP, 1, (LPARAM)&ab);

            TaskBarEntry entry;

            entry._id = pThis->_next_id++;
            entry._hbmp = hbmp;
            entry._bmp_idx = bmp_idx;
            entry._title = title;

            pThis->_map[hwnd] = entry;
            found = pThis->_map.find(hwnd);
        }

        TBBUTTON btn = { -2/*I_IMAGENONE*/, 0, TBSTATE_ENABLED/*|TBSTATE_ELLIPSES*/, BTNS_BUTTON, {0, 0}, 0, 0};
        TaskBarEntry &entry = found->second;

        ++entry._used;
        btn.idCommand = entry._id;

        HWND foreground = GetForegroundWindow();
        HWND foreground_owner = GetWindow(foreground, GW_OWNER);

        if (hwnd == foreground || hwnd == foreground_owner) {
            btn.fsState |= TBSTATE_PRESSED | TBSTATE_CHECKED;
            pThis->_last_foreground_wnd = hwnd;
        }

        if (!last_id) {
            // create new toolbar buttons for new windows
            // v0.7.1: merged mode (JS_TASKBAR.show_labels=false, the
            // default) keeps classic buttons icon-only too.
            if (title[0] && MicpeTaskbarShowLabels())
                btn.iString = (INT_PTR)title;
            else
                btn.iString = (INT_PTR)TEXT("");

            btn.iBitmap = entry._bmp_idx;
            entry._btn_idx = (int)SendMessage(pThis->_htoolbar, TB_BUTTONCOUNT, 0, 0);

            SendMessage(pThis->_htoolbar, TB_INSERTBUTTON, entry._btn_idx, (LPARAM)&btn);

            pThis->ResizeButtons();
        } else {
            // refresh attributes of existing buttons
            if (btn.fsState != entry._fsState)
                SendMessage(pThis->_htoolbar, TB_SETSTATE, entry._id, MAKELONG(btn.fsState, 0));

            if (entry._title != title) {
                TBBUTTONINFO info;

                info.cbSize = sizeof(TBBUTTONINFO);
                info.dwMask = TBIF_TEXT;
                // v0.7.1: merged mode shows no title text on the button
                info.pszText = MicpeTaskbarShowLabels() ? title : const_cast<LPTSTR>(TEXT(""));

                SendMessage(pThis->_htoolbar, TB_SETBUTTONINFO, entry._id, (LPARAM)&info);

                entry._title.~String();
                entry._title = title;
            }
        }

        entry._fsState = btn.fsState;

#ifdef __REACTOS__  // now handled by activating the ARW_HIDE flag with SystemParametersInfo(SPI_SETMINIMIZEDMETRICS)
        // move minimized windows out of sight
        if (IsIconic(hwnd)) {
            RECT rect;

            GetWindowRect(hwnd, &rect);

            if (rect.bottom > 0)
                SetWindowPos(hwnd, 0, -32000, -32000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
#endif
    }

    return TRUE;
}

void TaskBar::Refresh()
{
    if (_win11) {
        Win11Refresh();
        return;
    }

    for (TaskBarMap::iterator it = _map.begin(); it != _map.end(); ++it)
        it->second._used = 0;

    EnumWindows(EnumWndProc, (LPARAM)this);
    //EnumDesktopWindows(GetThreadDesktop(GetCurrentThreadId()), EnumWndProc, (LPARAM)_htoolbar);

    set<int> btn_idx_to_delete;
    set<HBITMAP> hbmp_to_delete;

    for (TaskBarMap::iterator it = _map.begin(); it != _map.end(); ++it) {
        TaskBarEntry &entry = it->second;

        if (!entry._used && entry._id) {
            // store button indexes to remove
            btn_idx_to_delete.insert(entry._btn_idx);
            hbmp_to_delete.insert(entry._hbmp);
            entry._id = 0;
        }
    }

    if (!btn_idx_to_delete.empty()) {
        // remove buttons from right to left
        for (set<int>::reverse_iterator it = btn_idx_to_delete.rbegin(); it != btn_idx_to_delete.rend(); ++it) {
            int idx = *it;

            if (!SendMessage(_htoolbar, TB_DELETEBUTTON, idx, 0))
                MessageBoxW(NULL, L"删除任务按钮失败。", NULL, MB_OK);


            for (TaskBarMap::iterator it2 = _map.begin(); it2 != _map.end(); ++it2) {
                TaskBarEntry &entry = it2->second;

                // adjust button indexes
                if (entry._btn_idx > idx) {
                    --entry._btn_idx;
#if 0
                    --entry._bmp_idx;

                    TBBUTTONINFO info;

                    info.cbSize = sizeof(TBBUTTONINFO);
                    info.dwMask = TBIF_IMAGE;
                    info.iImage = entry._bmp_idx;

                    if (!SendMessage(_htoolbar, TB_SETBUTTONINFO, entry._id, (LPARAM)&info))
                        MessageBoxW(NULL, L"设置任务按钮信息失败。", NULL, MB_OK);
#endif
                }
            }

        }

        for (set<HBITMAP>::iterator it = hbmp_to_delete.begin(); it != hbmp_to_delete.end(); ++it) {
            HBITMAP hbmp = *it;
#if 0
            TBREPLACEBITMAP tbrepl = {0, (UINT_PTR)hbmp, 0, 0};
            SendMessage(_htoolbar, TB_REPLACEBITMAP, 0, (LPARAM)&tbrepl);
#endif
            DeleteObject(hbmp);

            for (TaskBarMap::iterator it = _map.begin(); it != _map.end(); ++it)
                if (it->second._hbmp == hbmp) {
                    _map.erase(it);
                    break;
                }
        }

        ResizeButtons();
    }
}

TaskBarMap::iterator TaskBarMap::find_id(int id)
{
    for (iterator it = begin(); it != end(); ++it)
        if (it->second._id == id)
            return it;

    return end();
}

void TaskBar::ResizeButtons()
{
    int btns = (int)_map.size();

    if (btns > 0) {
        int bar_width = ClientRect(_hwnd).right;
        // v0.7.1: merged mode pins classic buttons to icon width
        int btn_width = MicpeTaskbarShowLabels() ? (bar_width / btns) - 3
                                                 : MicpeTaskbarBtnSize();

        if (MicpeTaskbarShowLabels()) {
            if (btn_width < TASKBUTTONWIDTH_MIN)
                btn_width = TASKBUTTONWIDTH_MIN;
            else if (btn_width > TASKBUTTONWIDTH_MAX)
                btn_width = TASKBUTTONWIDTH_MAX;
        }

        if (btn_width != _last_btn_width) {
            _last_btn_width = btn_width;

            SendMessage(_htoolbar, TB_SETBUTTONWIDTH, 0, MAKELONG(btn_width, btn_width));
            SendMessage(_htoolbar, TB_AUTOSIZE, 0, 0);
        }
    }
}

// ===========================================================================
// MICPE-Shell v0.7.0: Win11 task-button visual layer.
//
// Window tracking stays with the core (ShellHook + EnumWindows into
// _map, same filter as the classic path); this layer only groups,
// paints and routes clicks. Same-app windows truly merge into one
// button (group key = exe path, fallback window class + pid); the
// group picker lists titles, so DWM-off needs no thumbnail APIs.
// Icons are pixel-validated and fall back to the built-in app icon
// (resource 311); icon copies check their result before replacing
// anything (defect #5). Pinned apps persist in JS_TASKBAR.pinned;
// defaults resolve through sibling paths, never hard-coded drive
// letters (defect #13).
// ===========================================================================

static String MicpeLowerPath(const String &path)
{
    String s = path;
    for (size_t i = 0; i < s.size(); ++i)
        s[i] = (TCHAR)_totlower(s[i]);
    return s;
}

static String MicpeSelfExePath()
{
    TCHAR buf[MAX_PATH] = {0};
    if (GetModuleFileName(NULL, buf, MAX_PATH) > 0)
        return String(buf);
    return String();
}

static String MicpeWindowExePath(HWND hwnd)
{
#ifndef PROCESS_QUERY_LIMITED_INFORMATION
#define PROCESS_QUERY_LIMITED_INFORMATION 0x1000
#endif
    DWORD pid = 0;
    GetWindowThreadProcessId(hwnd, &pid);
    if (!pid)
        return String();
    HANDLE hp = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!hp)
        return String();
    static DynamicFct<BOOL (WINAPI *)(HANDLE, DWORD, LPWSTR, PDWORD)>
        pQuery(TEXT("kernel32"), "QueryFullProcessImageNameW");
    String out;
    TCHAR buf[MAX_PATH] = {0};
    DWORD n = MAX_PATH;
    if (pQuery && (*pQuery)(hp, 0, buf, &n))
        out = buf;
    CloseHandle(hp);
    return out;
}

// Pixel validation: an icon that draws nothing (broken system icon
// chain in a minimal PE) must not reach the taskbar as a blank.
static bool MicpeIconHasPixels(HICON hIcon, int size)
{
    if (!hIcon || size <= 0)
        return false;
    HDC dc = CreateCompatibleDC(NULL);
    if (!dc)
        return false;
    BITMAPINFO bi;
    memset(&bi, 0, sizeof(bi));
    bi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bi.bmiHeader.biWidth = size;
    bi.bmiHeader.biHeight = -size;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    void *bits = NULL;
    HBITMAP bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!bmp || !bits) {
        if (bmp)
            DeleteObject(bmp);
        DeleteDC(dc);
        return false;
    }
    HGDIOBJ ob = SelectObject(dc, bmp);
    memset(bits, 0, (size_t)size * size * 4);
    DrawIconEx(dc, 0, 0, hIcon, size, size, 0, NULL, DI_NORMAL);
    DWORD *px = (DWORD *)bits;
    int count = 0;
    for (int i = 0; i < size * size && count <= 8; ++i) {
        DWORD v = px[i];
        BYTE a = (BYTE)(v >> 24);
        BYTE r = (BYTE)(v >> 16), g = (BYTE)(v >> 8), b = (BYTE)v;
        if (a > 8 || (r | g | b))
            ++count;
    }
    SelectObject(dc, ob);
    DeleteObject(bmp);
    DeleteDC(dc);
    return count > 8;
}

// Win11 task icon size: JS_TASKBAR.icon_size (24 at 96 dpi by
// default), clamped so a stray config value cannot break layout.
static int MicpeTaskIconSize()
{
    int v = JCFG2_DEF("JS_TASKBAR", "icon_size", 24).ToInt();
    if (v < 16) v = 16;
    if (v > 32) v = 32;
    return DPI_SX(v);
}

static HICON MicpeFallbackAppIcon()
{
    // Built-in app icon (resource 311), shared: never DestroyIcon it.
    int sz = MicpeTaskIconSize();
    return (HICON)LoadImage(g_Globals._hInstance, MAKEINTRESOURCE(IDI_MICPE_APP),
                            IMAGE_ICON, sz, sz, LR_SHARED);
}

// v0.7.6: built-in Fluent Settings gear (resource 320), shared.
static HICON MicpeFallbackSettingsIcon()
{
    int sz = MicpeTaskIconSize();
    HICON icon = (HICON)LoadImage(g_Globals._hInstance, MAKEINTRESOURCE(IDI_MICPE_SETTINGS),
                                  IMAGE_ICON, sz, sz, LR_SHARED);
    return icon ? icon : MicpeFallbackAppIcon();
}

// v0.7.1: a task icon that is the system's generic placeholder
// (pixel-identical to the generic app/document icon at 32px) counts
// as "system could not provide one" and falls back to the built-in
// app icon, same rule as the start menu and the file window.
static // 16x16 pixel signature (magenta background); returns false when the
// icon draws nothing. Comparing at 16px with a per-channel tolerance
// recognises the same artwork across icon sizes (exact hashes do not
// survive rescaling between 16/24/32px sources).
bool MicpeIconPixelSignature16(HICON icon, DWORD sig[256])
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

bool MicpeIconSigMatch(const DWORD a[256], const DWORD b[256])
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

bool MicpeIconIsGeneric(HICON icon)
{
    static DWORD genericDoc[256], genericApp[256];
    static bool docReady = false, appReady = false, genericReady = false;
    if (!genericReady) {
        genericReady = true;
        // v0.7.8: read the generic artwork directly from shell32
        // resources (0 = generic document, 2 = generic app); the
        // SHGetFileInfo probes remain only for whichever signature
        // the direct read could not provide.
        TCHAR shell32Path[MAX_PATH] = {0};
        ExpandEnvironmentStrings(TEXT("%SystemRoot%\\System32\\shell32.dll"), shell32Path, MAX_PATH);
        HICON docIcon = MicpeDirectResourceIcon(shell32Path, 0, 32);
        if (docIcon) {
            docReady = MicpeIconPixelSignature16(docIcon, genericDoc);
            DestroyIcon(docIcon);
        }
        HICON appIcon = MicpeDirectResourceIcon(shell32Path, 2, 32);
        if (appIcon) {
            appReady = MicpeIconPixelSignature16(appIcon, genericApp);
            DestroyIcon(appIcon);
        }
        SHFILEINFO sfi;
        if (!docReady) {
            memset(&sfi, 0, sizeof(sfi));
            if (SHGetFileInfo(TEXT("micpe-probe.zzz9"), FILE_ATTRIBUTE_NORMAL, &sfi,
                              sizeof(sfi), SHGFI_ICON | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES) && sfi.hIcon) {
                docReady = MicpeIconPixelSignature16(sfi.hIcon, genericDoc);
                DestroyIcon(sfi.hIcon);
            }
        }
        if (!appReady) {
            memset(&sfi, 0, sizeof(sfi));
            if (SHGetFileInfo(TEXT("micpe-probe.exe"), FILE_ATTRIBUTE_NORMAL, &sfi,
                              sizeof(sfi), SHGFI_ICON | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES) && sfi.hIcon) {
                appReady = MicpeIconPixelSignature16(sfi.hIcon, genericApp);
                DestroyIcon(sfi.hIcon);
            }
        }
    }
    DWORD sig[256];
    if (!MicpeIconPixelSignature16(icon, sig))
        return true;
    return (docReady && MicpeIconSigMatch(sig, genericDoc)) || (appReady && MicpeIconSigMatch(sig, genericApp));
}

static bool MicpeIconForceFallback()
{
    static int force = -1;
    if (force < 0) {
        TCHAR buf[8] = {0};
        DWORD n = GetEnvironmentVariable(TEXT("MICPE_ICON_FORCE_FALLBACK"), buf, COUNTOF(buf));
        force = (n > 0 && _tcscmp(buf, TEXT("0")) != 0) ? 1 : 0;
    }
    return force != 0;
}

// Copy + validate a window icon at taskbar size. The copy result is
// checked before use; any failure falls back to the built-in icon
// instead of painting a blank (defect #5).
static HICON MicpeMakeTaskIcon(HICON src, bool &owned)
{
    owned = false;
    int sz = MicpeTaskIconSize();
    // a window without its own icon reports the shared default app
    // icon: that is the generic placeholder, use the built-in one
    if (src && src == (HICON)LoadIcon(NULL, IDI_APPLICATION))
        src = NULL;
    if (src && !MicpeIconForceFallback()) {
        HICON copy = (HICON)CopyImage(src, IMAGE_ICON, sz, sz, 0);
        if (copy) {
            if (MicpeIconHasPixels(copy, sz) && !MicpeIconIsGeneric(copy)) {
                owned = true;
                return copy;
            }
            DestroyIcon(copy);
        }
    }
    return MicpeFallbackAppIcon();
}

// v0.7.8: a task icon counts as good when it draws real pixels
// and is not the system's generic placeholder artwork.
static bool MicpeTaskIconIsGood(HICON icon)
{
    return icon && MicpeIconHasPixels(icon, MicpeTaskIconSize()) && !MicpeIconIsGeneric(icon);
}

// v0.7.8 identity-first task icon resolution for a window.
//
// A validated good `existing` icon is kept as-is: no
// re-extraction, so a transient failure during a later refresh
// (e.g. the shell-hook refresh after a click) can never overwrite
// it with the generic placeholder — the run-350 "icon turned
// unknown after click" failure. Otherwise the icon resolves
// through MicpeWindowIcon (WM_GETICON -> class icons -> owning
// exe resource, with the exe stage process-cached) and must pass
// validation before it replaces anything. The built-in fallback
// (Settings gear for the Settings component, app icon otherwise)
// is the last resort. ownedOut reports whether the returned icon
// is an owned copy the caller must DestroyIcon when replacing it.
static HICON MicpeResolveTaskIconForWindow(HWND hwnd, HICON existing, bool existingOwned, bool &ownedOut)
{
    ownedOut = false;
    if (existing && existingOwned && MicpeTaskIconIsGood(existing)) {
        ownedOut = true;
        return existing;
    }
    if (!MicpeIconForceFallback()) {
        HICON cand = MicpeWindowIcon(hwnd, MicpeTaskIconSize());
        if (cand) {
            if (MicpeTaskIconIsGood(cand)) {
                ownedOut = true;
                return cand;
            }
            DestroyIcon(cand);
        }
    }
    if (existing && MicpeTaskIconIsGood(existing)) {
        ownedOut = existingOwned;
        return existing;
    }
    String exePath = MicpeWindowExePath(hwnd);
    if (!exePath.empty()) {
        size_t slash = exePath.rfind(TEXT('\\'));
        String fileName = slash == String::npos ? exePath : exePath.substr(slash + 1);
        if (_tcsicmp(fileName.c_str(), MICPE_EXE_SETTINGS) == 0)
            return MicpeFallbackSettingsIcon();
    }
    return MicpeFallbackAppIcon();
}

static HICON MicpeLoadExeIcon24(const String &exePath, bool &owned)
{
    owned = false;
    // v0.7.4: pinned Settings / File Explorer icons come from the
    // shared system-known icon (their own exe icons are generic),
    // validated through MicpeMakeTaskIcon like every other task
    // icon. Only a validated copy (owned) is used; otherwise the
    // ExtractIconEx chain below still runs. Running task buttons
    // keep their WM_GETICON path and are not affected.
    if (!exePath.empty() && !MicpeIconForceFallback()) {
        size_t slash = exePath.rfind(TEXT('\\'));
        size_t fslash = exePath.rfind(TEXT('/'));
        if (fslash != String::npos && (slash == String::npos || fslash > slash))
            slash = fslash;
        String fileName = slash == String::npos ? exePath : exePath.substr(slash + 1);
        LPCTSTR knownName = NULL;
        if (_tcsicmp(fileName.c_str(), MICPE_EXE_SETTINGS) == 0) {
            knownName = TEXT("settings");
        } else if (_tcsicmp(fileName.c_str(), TEXT("MICPE-Explorer.exe")) == 0 ||
                   MicpeLowerPath(exePath) == MicpeLowerPath(MicpeSelfExePath())) {
            knownName = TEXT("explorer");
        } else {
            String selfPath = MicpeSelfExePath();
            size_t selfSlash = selfPath.rfind(TEXT('\\'));
            String selfName = selfSlash == String::npos ? selfPath
                                                        : selfPath.substr(selfSlash + 1);
            if (!selfName.empty() && _tcsicmp(fileName.c_str(), selfName.c_str()) == 0)
                knownName = TEXT("explorer");
        }
        if (knownName) {
            HICON known = MicpeSystemKnownIcon(knownName, MicpeTaskIconSize());
            if (known) {
                HICON out = MicpeMakeTaskIcon(known, owned);
                DestroyIcon(known);
                if (owned)
                    return out;
                // Validation fell back to the shared built-in icon:
                // keep going so the exe's own icon chain gets its
                // chance before the built-in is used.
            }
            // v0.7.6: Settings with an empty system chain (PE
            // without SystemSettings.exe) takes the built-in
            // Fluent gear, never the generic exe icon chain.
            if (_tcscmp(knownName, TEXT("settings")) == 0) {
                owned = false;
                return MicpeFallbackSettingsIcon();
            }
        }
    }
    if (MicpeIconForceFallback() && !exePath.empty()) {
        size_t slash = exePath.rfind(TEXT('\\'));
        String fileName = slash == String::npos ? exePath : exePath.substr(slash + 1);
        if (_tcsicmp(fileName.c_str(), MICPE_EXE_SETTINGS) == 0) {
            owned = false;
            return MicpeFallbackSettingsIcon();
        }
    }
    if (!exePath.empty()) {
        // v0.7.8: the exe's own icon through the process-cached
        // direct resource read (MicpeAppIcon: direct read first,
        // PrivateExtractIcons fallback, each exe resolved once).
        // SHGetFileInfo no longer runs on this path: for an exe it
        // can only repeat the exe resource or hand back the
        // generic placeholder, and it blocked the UI thread in PE
        // (run 350). MicpeMakeTaskIcon still validates pixels and
        // rejects the generic artwork.
        HICON appIcon = MicpeAppIcon(exePath.c_str(), MicpeTaskIconSize());
        if (appIcon) {
            HICON out = MicpeMakeTaskIcon(appIcon, owned);
            DestroyIcon(appIcon);
            return out;
        }
    }
    return MicpeFallbackAppIcon();
}

static String MicpeAppDisplayName(const String &exePath, const String &pinnedRaw)
{
    if (pinnedRaw.compare(TEXT("@explorer")) == 0)
        return String(TEXT("文件资源管理器"));
    size_t slash = exePath.rfind(TEXT('\\'));
    String file = slash == String::npos ? exePath : exePath.substr(slash + 1);
    if (file.compare(TEXT("MICPE-Settings.exe")) == 0)
        return String(TEXT("设置"));
    if (file.compare(TEXT("MICPE-TaskMgr.exe")) == 0)
        return String(TEXT("任务管理器"));
    if (!exePath.empty() && MicpeLowerPath(exePath) == MicpeLowerPath(MicpeSelfExePath()))
        return String(TEXT("文件资源管理器"));

    SHFILEINFO sfi;
    memset(&sfi, 0, sizeof(sfi));
    if (!exePath.empty() &&
        SHGetFileInfo(exePath.c_str(), 0, &sfi, sizeof(sfi), SHGFI_DISPLAYNAME) &&
        sfi.szDisplayName[0])
        return String(sfi.szDisplayName);

    if (file.size() > 4 && MicpeLowerPath(file.substr(file.size() - 4)) == TEXT(".exe"))
        file = file.substr(0, file.size() - 4);
    return file;
}

// Write JS_TASKBAR.pinned back to MICPEShellthemes.mic. jcfg has no
// save function, so the taskbar side round-trips the file through
// the same json library (UTF-8 on disk, wide in memory).
static bool MicpeWritePinnedConfig(const vector<String> &rawList)
{
    TCHAR cfgPath[MAX_PATH];
    if (!MicpeSiblingPath(TEXT("MICPEShellthemes.mic"), cfgPath, MAX_PATH))
        return false;

    Value root;
    bool haveRoot = false;
    HANDLE hf = CreateFile(cfgPath, GENERIC_READ, FILE_SHARE_READ, NULL,
                           OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    if (hf != INVALID_HANDLE_VALUE) {
        DWORD sz = GetFileSize(hf, NULL);
        if (sz > 0 && sz < 4 * 1024 * 1024) {
            vector<char> buf(sz);
            DWORD rd = 0;
            if (ReadFile(hf, &buf[0], sz, &rd, NULL) && rd == sz) {
                int wl = MultiByteToWideChar(CP_UTF8, 0, &buf[0], (int)sz, NULL, 0);
                if (wl > 0) {
                    wstring w((size_t)wl, 0);
                    MultiByteToWideChar(CP_UTF8, 0, &buf[0], (int)sz, &w[0], wl);
                    if (!w.empty() && w[0] == (WCHAR)0xFEFF)
                        w.erase(0, 1);
                    root = Deserialize(w);
                    haveRoot = root.GetType() == ObjectVal;
                }
            }
        }
        CloseHandle(hf);
    }
    if (!haveRoot)
        root = Value(g_JCfg);
    if (root.GetType() != ObjectVal)
        return false;

    Value tb = root[TEXT("JS_TASKBAR")];
    if (tb.GetType() != ObjectVal)
        root[TEXT("JS_TASKBAR")] = Value(Object());

    Array arr;
    for (size_t i = 0; i < rawList.size(); ++i)
        arr.push_back(Value(string_t(rawList[i].c_str())));
    root[TEXT("JS_TASKBAR")][TEXT("pinned")] = Value(arr);

    string_t out = Serialize(root);
    if (out.empty())
        return false;
    int bl = WideCharToMultiByte(CP_UTF8, 0, out.c_str(), -1, NULL, 0, NULL, NULL);
    if (bl <= 1)
        return false;
    vector<char> bytes((size_t)bl);
    WideCharToMultiByte(CP_UTF8, 0, out.c_str(), -1, &bytes[0], bl, NULL, NULL);

    HANDLE hw = CreateFile(cfgPath, GENERIC_WRITE, 0, NULL,
                           CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (hw == INVALID_HANDLE_VALUE)
        return false;
    DWORD wr = 0;
    BOOL ok = WriteFile(hw, &bytes[0], (DWORD)(bl - 1), &wr, NULL);
    CloseHandle(hw);
    return ok && wr == (DWORD)(bl - 1);
}

void TaskBar::ActivateWindow(HWND hwnd)
{
    TaskBarMap::iterator it = _map.find(hwnd);
    if (it != _map.end()) {
        ActivateApp(it);
        return;
    }
    if (IsWindow(hwnd)) {
        if (IsIconic(hwnd))
            PostMessage(hwnd, WM_SYSCOMMAND, SC_RESTORE, 0);
        SetForegroundWindow(hwnd);
    }
}

void TaskBar::ApplyWin11Config()
{
    _win11 = MicpeTaskbarWin11();
    if (_htoolbar)
        ShowWindow(_htoolbar, _win11 ? SW_HIDE : SW_SHOW);

    if (!_win11 && _htoolbar) {
        // Returning to classic: Win11 enumeration never created
        // toolbar buttons, so rebuild the classic button set from
        // scratch instead of patching stale indexes.
        while (SendMessage(_htoolbar, TB_BUTTONCOUNT, 0, 0) > 0)
            SendMessage(_htoolbar, TB_DELETEBUTTON, 0, 0);
        for (TaskBarMap::iterator it = _map.begin(); it != _map.end(); ++it) {
            if (it->second._iconOwned && it->second._hIcon)
                DestroyIcon(it->second._hIcon);
            if (it->second._hbmp)
                DeleteObject(it->second._hbmp);
        }
        _map.clear();
        _next_id = IDC_FIRST_APP;
    }

    LoadPinned();
    Refresh();
    InvalidateRect(_hwnd, NULL, TRUE);
}

String TaskBar::ResolvePinnedExe(const String &raw) const
{
    if (raw.compare(TEXT("@explorer")) == 0)
        return MicpeSelfExePath();
    String s = raw;
    TCHAR expanded[MAX_PATH] = {0};
    if (ExpandEnvironmentStrings(s.c_str(), expanded, MAX_PATH) > 0)
        s = expanded;
    if (s.find(TEXT('\\')) == String::npos && s.find(TEXT(':')) == String::npos) {
        TCHAR buf[MAX_PATH];
        if (MicpeSiblingPath(s.c_str(), buf, MAX_PATH))
            return String(buf);
        return String();
    }
    return s;
}

void TaskBar::LoadPinned()
{
    _pinnedRaw.clear();
    _pinnedExe.clear();

    Value v = JCFG2("JS_TASKBAR", "pinned");
    if (v.GetType() == ArrayVal) {
        Array arr = v.ToArray();
        for (Array::ValueVector::iterator it = arr.begin(); it != arr.end(); ++it) {
            if (it->GetType() != StringVal)
                continue;
            String raw = it->ToString();
            String exe = ResolvePinnedExe(raw);
            if (!exe.empty()) {
                _pinnedRaw.push_back(raw);
                _pinnedExe.push_back(exe);
            }
        }
        return;
    }

    // No pinned key yet: defaults reconciled with the start-menu
    // seed list, existence-checked like the seeds (defect #13).
    _pinnedRaw.push_back(TEXT("@explorer"));
    _pinnedExe.push_back(ResolvePinnedExe(TEXT("@explorer")));
    TCHAR buf[MAX_PATH];
    if (MicpeSiblingPath(MICPE_EXE_SETTINGS, buf, MAX_PATH) &&
        GetFileAttributes(buf) != INVALID_FILE_ATTRIBUTES) {
        _pinnedRaw.push_back(MICPE_EXE_SETTINGS);
        _pinnedExe.push_back(String(buf));
    }
    if (MicpeSiblingPath(MICPE_EXE_TASKMGR, buf, MAX_PATH) &&
        GetFileAttributes(buf) != INVALID_FILE_ATTRIBUTES) {
        _pinnedRaw.push_back(MICPE_EXE_TASKMGR);
        _pinnedExe.push_back(String(buf));
    }
}

void TaskBar::SavePinned()
{
    Array arr;
    for (size_t i = 0; i < _pinnedRaw.size(); ++i)
        arr.push_back(Value(string_t(_pinnedRaw[i].c_str())));
    SET_JCFG2("JS_TASKBAR", "pinned") = Value(arr);

    bool ok = MicpeWritePinnedConfig(_pinnedRaw);
    MicpeTaskbarLog(TEXT("pinned saved count=%d file=%s"),
                    (int)_pinnedRaw.size(), ok ? TEXT("ok") : TEXT("FAILED"));
}

bool TaskBar::IsPinnedExe(const String &exePath) const
{
    if (exePath.empty())
        return false;
    String key = MicpeLowerPath(exePath);
    for (size_t i = 0; i < _pinnedExe.size(); ++i)
        if (MicpeLowerPath(_pinnedExe[i]) == key)
            return true;
    return false;
}

void TaskBar::TogglePin(int groupIdx)
{
    if (groupIdx < 0 || groupIdx >= (int)_groups.size())
        return;
    Win11TaskGroup &g = _groups[groupIdx];
    if (g.exePath.empty()) {
        MicpeTaskbarLog(TEXT("pin ignored: unknown exe for group '%s'"), g.title.c_str());
        return;
    }

    if (g.pinned) {
        String key = MicpeLowerPath(g.exePath);
        vector<String> nr, ne;
        for (size_t i = 0; i < _pinnedRaw.size(); ++i) {
            if (MicpeLowerPath(_pinnedExe[i]) != key) {
                nr.push_back(_pinnedRaw[i]);
                ne.push_back(_pinnedExe[i]);
            }
        }
        _pinnedRaw = nr;
        _pinnedExe = ne;
    } else {
        String raw = MicpeLowerPath(g.exePath) == MicpeLowerPath(MicpeSelfExePath())
                         ? String(TEXT("@explorer")) : g.exePath;
        _pinnedRaw.push_back(raw);
        _pinnedExe.push_back(g.exePath);
    }

    SavePinned();
    RebuildGroups();
    SendMessage(GetParent(_hwnd), PM_RESIZE_CHILDREN, 0, 0);
    InvalidateRect(_hwnd, NULL, FALSE);
}

void TaskBar::LaunchGroupApp(const Win11TaskGroup &group)
{
    if (group.pinnedRaw.compare(TEXT("@explorer")) == 0 ||
        (!group.exePath.empty() &&
         MicpeLowerPath(group.exePath) == MicpeLowerPath(MicpeSelfExePath()))) {
        // File Explorer pinned entry opens This PC through the core
        // open chain (same path the start-menu seed uses).
        explorer_open_frame(SW_SHOWNORMAL, NULL, EXPLORER_OPEN_NORMAL);
        return;
    }
    if (!group.exePath.empty())
        launch_file(_hwnd, group.exePath.c_str(), SW_SHOWNORMAL);
}

BOOL CALLBACK TaskBar::Win11EnumProc(HWND hwnd, LPARAM lparam)
{
    TaskBar *pThis = (TaskBar *)lparam;

    DWORD style = GetWindowStyle(hwnd);
    DWORD ex_style = GetWindowExStyle(hwnd);

    if ((style & WS_VISIBLE) && !(ex_style & WS_EX_TOOLWINDOW) &&
        ((ex_style & WS_EX_APPWINDOW) | isTopWindow(hwnd))) {
        TCHAR title[BUFFER_LEN] = {0};
        TCHAR cls[BUFFER_LEN] = {0};
        if (!GetWindowText(hwnd, title, BUFFER_LEN))
            title[0] = '\0';
        if (!GetClassName(hwnd, cls, BUFFER_LEN))
            cls[0] = '\0';

        String str_title = title;
        if (str_title.find(TEXT("Windows Shell Experience ")) != String::npos)
            return TRUE;
        String str_cls = cls;
        if (str_cls.find(TEXT("ApplicationFrameWindow")) != String::npos ||
            str_cls.find(TEXT("Windows.UI.Core.CoreWindow")) != String::npos)
            return TRUE;

        TaskBarMap::iterator found = pThis->_map.find(hwnd);
        if (found == pThis->_map.end()) {
            TaskBarEntry entry;
            entry._id = pThis->_next_id++;
            entry._title = title;
            entry._className = cls;
            GetWindowThreadProcessId(hwnd, &entry._pid);
            entry._exePath = MicpeWindowExePath(hwnd);
            bool owned = false;
            entry._hIcon = MicpeResolveTaskIconForWindow(hwnd, NULL, false, owned);
            entry._iconOwned = owned;
            pThis->_map[hwnd] = entry;
            found = pThis->_map.find(hwnd);
        } else {
            TaskBarEntry &entry = found->second;
            entry._title = title;
            if (entry._className.empty())
                entry._className = cls;
            if (!entry._pid)
                GetWindowThreadProcessId(hwnd, &entry._pid);
            if (entry._exePath.empty())
                entry._exePath = MicpeWindowExePath(hwnd);
            if (!entry._hIcon || !entry._iconOwned) {
                // v0.7.8: only a missing or fallback (shared,
                // unowned) icon is re-resolved — an app may set
                // its window icon after creation, and the resolver
                // upgrades the fallback then. A validated good
                // icon (owned) is never re-extracted, so a
                // transient failure cannot overwrite it with the
                // generic placeholder.
                bool owned = false;
                HICON ni = MicpeResolveTaskIconForWindow(hwnd, entry._hIcon, entry._iconOwned, owned);
                if (ni != entry._hIcon) {
                    if (entry._iconOwned && entry._hIcon)
                        DestroyIcon(entry._hIcon);
                    entry._hIcon = ni;
                    entry._iconOwned = owned;
                }
            }
        }

        ++found->second._used;

        HWND foreground = GetForegroundWindow();
        if (hwnd == foreground || hwnd == GetWindow(foreground, GW_OWNER))
            pThis->_last_foreground_wnd = hwnd;
    }

    return TRUE;
}

void TaskBar::Win11Refresh()
{
    for (TaskBarMap::iterator it = _map.begin(); it != _map.end(); ++it)
        it->second._used = 0;

    EnumWindows(Win11EnumProc, (LPARAM)this);

    for (TaskBarMap::iterator it = _map.begin(); it != _map.end();) {
        if (!it->second._used) {
            if (it->second._iconOwned && it->second._hIcon)
                DestroyIcon(it->second._hIcon);
            if (it->second._hbmp)
                DeleteObject(it->second._hbmp);
            TaskBarMap::iterator dead = it++;
            _map.erase(dead);
        } else {
            ++it;
        }
    }

    RebuildGroups();
    SendMessage(GetParent(_hwnd), PM_RESIZE_CHILDREN, 0, 0);
    InvalidateRect(_hwnd, NULL, FALSE);
}

void TaskBar::RebuildGroups()
{
    // v0.7.8: validated pinned icons survive a rebuild. A rebuild
    // (e.g. the shell-hook refresh after a click) re-resolves
    // pinned icons through the process cache, and if that ever
    // comes back with the fallback, the previous good icon is
    // kept instead of being overwritten by the generic
    // placeholder.
    map<String, HICON> prevPinnedIcons;
    for (size_t i = 0; i < _groups.size(); ++i) {
        if (_groups[i].iconOwned && _groups[i].hIcon) {
            if (_groups[i].pinned &&
                prevPinnedIcons.find(_groups[i].key) == prevPinnedIcons.end())
                prevPinnedIcons[_groups[i].key] = _groups[i].hIcon;
            else
                DestroyIcon(_groups[i].hIcon);
        }
    }
    _groups.clear();

    HWND fg = GetForegroundWindow();
    HWND fgOwner = fg ? GetWindow(fg, GW_OWNER) : NULL;

    map<String, int> indexByKey;
    for (TaskBarMap::iterator it = _map.begin(); it != _map.end(); ++it) {
        TaskBarEntry &e = it->second;
        String key;
        if (!e._exePath.empty()) {
            key = MicpeLowerPath(e._exePath);
        } else {
            key.printf(TEXT("%s|%lu"), e._className.c_str(), (unsigned long)e._pid);
            key = MicpeLowerPath(key);
        }

        int gi;
        map<String, int>::iterator f = indexByKey.find(key);
        if (f == indexByKey.end()) {
            Win11TaskGroup g;
            g.key = key;
            g.exePath = e._exePath;
            g.title = e._title;
            g.hIcon = e._hIcon;   // borrowed from the entry
            g.iconOwned = false;
            _groups.push_back(g);
            gi = (int)_groups.size() - 1;
            indexByKey[key] = gi;
        } else {
            gi = f->second;
        }

        _groups[gi].windows.push_back(it->first);
        if (it->first == fg || it->first == fgOwner) {
            _groups[gi].active = true;
            _groups[gi].title = e._title;
        }
        if (_groups[gi].title.empty())
            _groups[gi].title = e._title;
    }

    // Pinned groups first (pinned order), then remaining running
    // groups. A pinned exe with no running window still gets a
    // button, unless the file is missing from this image.
    vector<Win11TaskGroup> ordered;
    vector<char> used(_groups.size(), 0);
    for (size_t i = 0; i < _pinnedExe.size(); ++i) {
        String key = MicpeLowerPath(_pinnedExe[i]);
        int found = -1;
        for (size_t j = 0; j < _groups.size(); ++j) {
            if (!used[j] && _groups[j].key == key) {
                found = (int)j;
                break;
            }
        }
        if (found < 0 && _pinnedRaw[i].compare(TEXT("@explorer")) == 0) {
            // The @explorer pin launches through the core, but its
            // windows belong to MICPE-Explorer.exe: merge by basename
            // so the pinned button tracks those windows (Win11 does).
            for (size_t j = 0; j < _groups.size(); ++j) {
                if (used[j])
                    continue;
                size_t slash = _groups[j].exePath.rfind(TEXT('\\'));
                String base = slash == String::npos ? _groups[j].exePath
                                                    : _groups[j].exePath.substr(slash + 1);
                if (MicpeLowerPath(base) == TEXT("micpe-explorer.exe")) {
                    found = (int)j;
                    break;
                }
            }
        }
        if (found >= 0) {
            _groups[found].pinned = true;
            _groups[found].pinnedRaw = _pinnedRaw[i];
            // The built-in fallback icons draw real pixels, so
            // "good" alone cannot tell them from a real icon:
            // adopt the previous pinned icon whenever the group's
            // borrowed icon is a fallback or not good.
            bool groupIconIsFallback = _groups[found].hIcon == MicpeFallbackAppIcon() ||
                                       _groups[found].hIcon == MicpeFallbackSettingsIcon();
            if (!_groups[found].iconOwned &&
                (groupIconIsFallback || !MicpeTaskIconIsGood(_groups[found].hIcon))) {
                map<String, HICON>::iterator prev = prevPinnedIcons.find(key);
                if (prev != prevPinnedIcons.end() && MicpeTaskIconIsGood(prev->second)) {
                    _groups[found].hIcon = prev->second;
                    _groups[found].iconOwned = true;
                    prevPinnedIcons.erase(prev);
                }
            }
            ordered.push_back(_groups[found]);
            used[found] = 1;
        } else if (GetFileAttributes(_pinnedExe[i].c_str()) != INVALID_FILE_ATTRIBUTES) {
            Win11TaskGroup g;
            g.key = key;
            g.exePath = _pinnedExe[i];
            g.pinned = true;
            g.pinnedRaw = _pinnedRaw[i];
            g.title = MicpeAppDisplayName(_pinnedExe[i], _pinnedRaw[i]);
            bool owned = false;
            g.hIcon = MicpeLoadExeIcon24(_pinnedExe[i], owned);
            g.iconOwned = owned;
            if (!owned) {
                map<String, HICON>::iterator prev = prevPinnedIcons.find(key);
                if (prev != prevPinnedIcons.end() && MicpeTaskIconIsGood(prev->second)) {
                    g.hIcon = prev->second;
                    g.iconOwned = true;
                    prevPinnedIcons.erase(prev);
                }
            }
            ordered.push_back(g);
        }
    }
    for (size_t j = 0; j < _groups.size(); ++j)
        if (!used[j])
            ordered.push_back(_groups[j]);
    for (map<String, HICON>::iterator it = prevPinnedIcons.begin(); it != prevPinnedIcons.end(); ++it)
        DestroyIcon(it->second);

    _groups = ordered;
    if (_hoverGroup >= (int)_groups.size())
        _hoverGroup = -1;
    if (_pressGroup >= (int)_groups.size())
        _pressGroup = -1;
}

int TaskBar::LayoutWin11(int availWidth)
{
    int n = (int)_groups.size();
    int gap = MicpeTaskbarBtnGap();
    int iconBtn = MicpeTaskbarBtnSize();
    int titledBtn = DPI_SX(148);

    if (n <= 0) {
        _btnWidth = iconBtn;
        _showTitles = false;
        SyncTooltips();
        return 0;
    }

    // v0.7.1: merged (icon-only) is the default Win11 form; titled
    // buttons only when JS_TASKBAR.show_labels is on. v0.7.8:
    // titled buttons compress to fit (Win11 behaviour) instead of
    // an all-or-nothing fallback - full 148px when they fit,
    // narrower down to a 96px floor, merged only below that.
    int needTitled = n * titledBtn + (n - 1) * gap;
    if (MicpeTaskbarShowLabels() && needTitled <= availWidth) {
        _showTitles = true;
        _btnWidth = titledBtn;
    } else if (MicpeTaskbarShowLabels() && n > 0) {
        int fit = (availWidth - (n - 1) * gap) / n;
        if (fit >= DPI_SX(96)) {
            _showTitles = true;
            _btnWidth = fit;
        } else {
            _showTitles = false;
            _btnWidth = iconBtn;
        }
    } else {
        _showTitles = false;
        _btnWidth = iconBtn;
    }

    ClientRect rc(_hwnd);
    int btnH = MicpeTaskbarBtnSize();
    if (btnH > rc.bottom - DPI_SY(4))
        btnH = rc.bottom - DPI_SY(4);
    if (btnH < 8)
        btnH = rc.bottom;
    int y = (rc.bottom - btnH) / 2;

    for (int i = 0; i < n; ++i) {
        int x = i * (_btnWidth + gap);
        SetRect(&_groups[i].rect, x, y, x + _btnWidth, y + btnH);
    }

    SyncTooltips();
    return n * _btnWidth + (n - 1) * gap;
}

void TaskBar::SyncTooltips()
{
    for (UINT id = 0; id < 64; ++id)
        _tooltip.remove(_hwnd, id);
    for (size_t i = 0; i < _groups.size() && i < 64; ++i)
        _tooltip.add(_hwnd, (UINT)i, _groups[i].rect);
}

int TaskBar::HitGroup(const POINT &pt) const
{
    for (size_t i = 0; i < _groups.size(); ++i)
        if (PtInRect(&_groups[i].rect, pt))
            return (int)i;
    return -1;
}

void TaskBar::PaintWin11()
{
    BufferedPaintCanvas canvas(_hwnd);
    ClientRect rc(_hwnd);
    FillRect(canvas, &rc, TASKBAR_BRUSH());

    if (!_groups.empty() && _groups[0].rect.right == 0)
        LayoutWin11(rc.right);

    int radius = DPI_SX(THEME_RADIUS());
    if (radius < 2) radius = 2;
    if (radius > DPI_SX(12)) radius = DPI_SX(12);
    int iconSz = MicpeTaskIconSize();

    FontSelection font(canvas, GetStockFont(DEFAULT_GUI_FONT));
    BkMode bkmode(canvas, TRANSPARENT);
    SetTextColor(canvas, TASKBAR_TEXTCOLOR());

    for (size_t i = 0; i < _groups.size(); ++i) {
        const Win11TaskGroup &g = _groups[i];
        RECT r = g.rect;
        if (r.right <= r.left)
            continue;

        bool pressed = ((int)i == _pressGroup && (int)i == _hoverGroup);
        if (pressed || g.active)
            MicpeDrawRoundFill(canvas, r, MicpeTaskbarPressedColor(), radius);
        else if ((int)i == _hoverGroup)
            MicpeDrawRoundFill(canvas, r, MicpeTaskbarHoverColor(), radius);

        int ix = _showTitles ? r.left + DPI_SX(10)
                             : r.left + (r.right - r.left - iconSz) / 2;
        int iy = r.top + (r.bottom - r.top - iconSz) / 2;
        if (g.hIcon)
            DrawIconEx(canvas, ix, iy, g.hIcon, iconSz, iconSz, 0, NULL, DI_NORMAL);

        if (_showTitles) {
            RECT tr = r;
            tr.left = ix + iconSz + DPI_SX(6);
            tr.right -= DPI_SX(6);
            DrawText(canvas, g.title.c_str(), -1, &tr,
                     DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX);
        }

        if (g.active) {
            int uw = _showTitles ? (r.right - r.left - DPI_SX(20)) : DPI_SX(16);
            if (uw < DPI_SX(8))
                uw = DPI_SX(8);
            RECT under;
            under.left = r.left + (r.right - r.left - uw) / 2;
            under.right = under.left + uw;
            under.bottom = r.bottom;
            under.top = under.bottom - DPI_SY(3);
            MicpeFillRoundRectAA(canvas, under, (under.bottom - under.top) / 2, THEME_ACCENT());
        } else if (!g.windows.empty()) {
            int uw = DPI_SX(8);
            RECT mark;
            mark.left = r.left + (r.right - r.left - uw) / 2;
            mark.right = mark.left + uw;
            mark.bottom = r.bottom;
            mark.top = mark.bottom - DPI_SY(3);
            MicpeFillRoundRectAA(canvas, mark, (mark.bottom - mark.top) / 2,
                                 MicpeBlendColor(TASKBAR_BKCOLOR(), TASKBAR_TEXTCOLOR(), 45));
        }
    }
}

void TaskBar::OnGroupClick(int groupIdx)
{
    if (groupIdx < 0 || groupIdx >= (int)_groups.size())
        return;
    // v0.7.8: a click never re-extracts icons. Group/entry icons
    // are resolved once and kept (validated good icons are never
    // re-resolved; the exe stage is process-cached), so the
    // shell-hook refresh that follows a click reuses them instead
    // of overwriting a good icon with the generic placeholder.
    Win11TaskGroup &g = _groups[groupIdx];
    if (g.windows.empty()) {
        LaunchGroupApp(g);
        return;
    }
    MicpeTaskbarLog(TEXT("OnGroupClick idx=%d windows=%d pinned=%d"),
                    groupIdx, (int)g.windows.size(), (int)g.pinned);
    if (g.windows.size() == 1) {
        ActivateWindow(g.windows[0]);
        return;
    }
    ShowGroupPopup(groupIdx);
}

void TaskBar::OnGroupRightClick(int groupIdx, POINT screenPt)
{
    if (groupIdx < 0 || groupIdx >= (int)_groups.size())
        return;
    // Snapshot group data first: the menu runs a modal loop during
    // which a shell-hook refresh may rebuild _groups.
    String groupKey = _groups[groupIdx].key;
    vector<HWND> groupWindows = _groups[groupIdx].windows;
    bool groupPinned = _groups[groupIdx].pinned;

    HMENU menu = CreatePopupMenu();
    if (!menu)
        return;
    AppendMenu(menu, MF_STRING, groupPinned ? ID_TB_UNPIN : ID_TB_PIN,
               groupPinned ? TEXT("从任务栏取消固定") : TEXT("固定到任务栏"));
    if (!groupWindows.empty()) {
        AppendMenu(menu, MF_SEPARATOR, 0, NULL);
        AppendMenu(menu, MF_STRING, ID_TB_CLOSE, TEXT("关闭窗口"));
        if (groupWindows.size() > 1)
            AppendMenu(menu, MF_STRING, ID_TB_CLOSEALL, TEXT("关闭全部窗口"));
    }
    AppendMenu(menu, MF_SEPARATOR, 0, NULL);
    AppendMenu(menu, MF_STRING, ID_TB_TASKMGR, TEXT("任务管理器"));

    // Reuse the Win11 menu surface (plain HMENU, no IContextMenu
    // resolver: the surface falls back to TrackPopupMenu internally
    // if it cannot build its window).
    UINT cmd = MicpeTrackWin11Menu(menu, screenPt.x, screenPt.y, _hwnd, NULL, NULL, ID_TB_PIN);
    DestroyMenu(menu);

    switch (cmd) {
    case ID_TB_PIN:
    case ID_TB_UNPIN:
        for (size_t i = 0; i < _groups.size(); ++i) {
            if (_groups[i].key == groupKey) {
                TogglePin((int)i);
                break;
            }
        }
        break;

    case ID_TB_CLOSE: {
        HWND target = 0;
        HWND fg = GetForegroundWindow();
        for (size_t i = 0; i < groupWindows.size(); ++i)
            if (groupWindows[i] == fg)
                target = fg;
        if (!target && !groupWindows.empty())
            target = groupWindows.back();
        if (target && IsWindow(target))
            PostMessage(target, WM_SYSCOMMAND, SC_CLOSE, 0);
        break;
    }

    case ID_TB_CLOSEALL:
        for (size_t i = 0; i < groupWindows.size(); ++i)
            if (IsWindow(groupWindows[i]))
                PostMessage(groupWindows[i], WM_SYSCOMMAND, SC_CLOSE, 0);
        break;

    case ID_TB_TASKMGR:
        MicpeLaunchTaskMgr(_hwnd);
        break;
    }
}

void TaskBar::CloseGroupPopup()
{
    if (_hwndGroupPopup && IsWindow(_hwndGroupPopup))
        DestroyWindow(_hwndGroupPopup);
    _hwndGroupPopup = 0;
}

void TaskBar::ShowGroupPopup(int groupIdx)
{
    CloseGroupPopup();
    if (groupIdx < 0 || groupIdx >= (int)_groups.size())
        return;
    Win11TaskGroup &g = _groups[groupIdx];

    vector<Win11GroupPopup::Item> items;
    for (size_t i = 0; i < g.windows.size(); ++i) {
        HWND h = g.windows[i];
        if (!IsWindow(h))
            continue;
        Win11GroupPopup::Item item;
        item.hwnd = h;
        TCHAR title[BUFFER_LEN] = {0};
        GetWindowText(h, title, BUFFER_LEN);
        item.title = title[0] ? title : TEXT("(无标题)");
        TaskBarMap::iterator eit = _map.find(h);
        if (eit != _map.end()) {
            item.hIcon = eit->second._hIcon;
            item.iconOwned = false;
        } else {
            bool owned = false;
            item.hIcon = MicpeResolveTaskIconForWindow(h, NULL, false, owned);
            item.iconOwned = owned;
        }
        items.push_back(item);
    }
    if (items.empty())
        return;

    POINT p1 = {g.rect.left, g.rect.top};
    POINT p2 = {g.rect.right, g.rect.bottom};
    ClientToScreen(_hwnd, &p1);
    ClientToScreen(_hwnd, &p2);
    RECT anchor;
    SetRect(&anchor, p1.x, p1.y, p2.x, p2.y);
    _hwndGroupPopup = Win11GroupPopup::Create(this, items, anchor);
}

// ---------------------------------------------------------------------------
// Win11GroupPopup: title-list picker for multi-window groups.
// ---------------------------------------------------------------------------

Win11GroupPopup::Win11GroupPopup(HWND hwnd, TaskBar *owner, const vector<Item> &items)
    :  super(hwnd), _owner(owner), _items(items), _hover(-1), _tracking(false)
{
}

Win11GroupPopup::~Win11GroupPopup()
{
    for (size_t i = 0; i < _items.size(); ++i)
        if (_items[i].iconOwned && _items[i].hIcon)
            DestroyIcon(_items[i].hIcon);
    if (_owner)
        PostMessage(*_owner, PM_GROUP_POPUP_CLOSED, 0, 0);
}

HWND Win11GroupPopup::Create(TaskBar *owner, const vector<Item> &items, const RECT &anchorScreen)
{
    static WindowClass wcPopup(TEXT("MicpeTaskGroupPopup"));
    wcPopup.hbrBackground = TASKBAR_BRUSH();

    int rows = (int)items.size();
    if (rows > 10)
        rows = 10;
    int pad = DPI_SX(6);
    int rowH = DPI_SY(40);
    int w = DPI_SX(280);
    int h = pad * 2 + rows * rowH;

    int sw = GetSystemMetrics(SM_CXSCREEN);
    int x = (anchorScreen.left + anchorScreen.right) / 2 - w / 2;
    if (x < 4) x = 4;
    if (x + w > sw - 4) x = sw - 4 - w;
    int y = anchorScreen.top - h - DPI_SY(6);
    if (y < 0)
        y = anchorScreen.bottom + DPI_SY(6);

    DWORD exStyle = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
    if (THEME_TRANSPARENCY())
        exStyle |= WS_EX_LAYERED;

    struct CreateInfo {
        TaskBar *owner;
        const vector<Item> *items;
    };
    CreateInfo info;
    info.owner = owner;
    info.items = &items;

    // WindowCreatorInfo passes one info object; pack owner+items via
    // a small adapter creator below instead of the generic macro.
    struct Adapter {
        static Window *create(HWND hwnd, const void *p)
        {
            const CreateInfo *ci = (const CreateInfo *)p;
            return new Win11GroupPopup(hwnd, ci->owner, *ci->items);
        }
    };

    HWND hwnd = Window::Create((Window::CREATORFUNC_INFO)Adapter::create, &info,
                               exStyle, wcPopup, TEXT(""),
                               WS_POPUP | WS_CLIPCHILDREN,
                               x, y, w, h, 0);
    if (!hwnd)
        return 0;

    int radius = DPI_SX(THEME_RADIUS());
    if (radius < 2) radius = 2;
    HRGN rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, radius * 2, radius * 2);
    if (rgn)
        SetWindowRgn(hwnd, rgn, TRUE);
    if (THEME_TRANSPARENCY())
        SetLayeredWindowAttributes(hwnd, 0, 242, LWA_ALPHA);

    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    SetFocus(hwnd);
    InvalidateRect(hwnd, NULL, TRUE);
    return hwnd;
}

RECT Win11GroupPopup::ItemRect(int idx) const
{
    ClientRect rc(_hwnd);
    int pad = DPI_SX(6);
    int rowH = DPI_SY(40);
    RECT r;
    SetRect(&r, pad, pad + idx * rowH, rc.right - pad, pad + (idx + 1) * rowH);
    return r;
}

int Win11GroupPopup::HitItem(const POINT &pt) const
{
    int rows = (int)_items.size();
    if (rows > 10)
        rows = 10;
    for (int i = 0; i < rows; ++i) {
        RECT r = ItemRect(i);
        if (PtInRect(&r, pt))
            return i;
    }
    return -1;
}

void Win11GroupPopup::Paint()
{
    BufferedPaintCanvas canvas(_hwnd);
    ClientRect rc(_hwnd);

    int radius = DPI_SX(THEME_RADIUS());
    if (radius < 2) radius = 2;
    MicpeDrawPopupSurface(canvas, rc, radius);

    FontSelection font(canvas, GetStockFont(DEFAULT_GUI_FONT));
    BkMode bkmode(canvas, TRANSPARENT);
    SetTextColor(canvas, TASKBAR_TEXTCOLOR());

    HWND fg = GetForegroundWindow();
    int iconSz = DPI_SX(20);
    int rows = (int)_items.size();
    if (rows > 10)
        rows = 10;

    for (int i = 0; i < rows; ++i) {
        RECT r = ItemRect(i);
        if (i == _hover)
            MicpeDrawRoundFill(canvas, r, MicpeTaskbarHoverColor(), radius);
        if (_items[i].hwnd == fg) {
            RECT bar;
            SetRect(&bar, r.left, r.top + DPI_SY(8), r.left + DPI_SX(3), r.bottom - DPI_SY(8));
            MicpeFillRoundRectAA(canvas, bar, (bar.right - bar.left) / 2, THEME_ACCENT());
        }
        int ix = r.left + DPI_SX(10);
        int iy = r.top + (r.bottom - r.top - iconSz) / 2;
        if (_items[i].hIcon)
            DrawIconEx(canvas, ix, iy, _items[i].hIcon, iconSz, iconSz, 0, NULL, DI_NORMAL);
        RECT tr = r;
        tr.left = ix + iconSz + DPI_SX(8);
        tr.right -= DPI_SX(8);
        DrawText(canvas, _items[i].title.c_str(), -1, &tr,
                 DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX);
    }
}

LRESULT Win11GroupPopup::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    switch (nmsg) {
    case WM_PAINT:
        Paint();
        return 0;

    case WM_ERASEBKGND:
        return 1;

    case WM_MOUSEMOVE: {
        POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
        int hit = HitItem(pt);
        if (hit != _hover) {
            _hover = hit;
            InvalidateRect(_hwnd, NULL, FALSE);
        }
        if (!_tracking) {
            TRACKMOUSEEVENT tme;
            tme.cbSize = sizeof(tme);
            tme.dwFlags = TME_LEAVE;
            tme.hwndTrack = _hwnd;
            tme.dwHoverTime = 0;
            if (TrackMouseEvent(&tme))
                _tracking = true;
        }
        return 0;
    }

    case WM_MOUSELEAVE:
        _tracking = false;
        _hover = -1;
        InvalidateRect(_hwnd, NULL, FALSE);
        return 0;

    case WM_LBUTTONUP: {
        POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
        int hit = HitItem(pt);
        HWND target = hit >= 0 ? _items[hit].hwnd : 0;
        TaskBar *owner = _owner;
        DestroyWindow(_hwnd);
        if (owner && target)
            owner->ActivateWindow(target);
        return 0;
    }

    case WM_KEYDOWN:
        if (wparam == VK_ESCAPE)
            DestroyWindow(_hwnd);
        return 0;

    case WM_ACTIVATE:
        if (LOWORD(wparam) == WA_INACTIVE)
            DestroyWindow(_hwnd);
        return 0;

    default:
        return super::WndProc(nmsg, wparam, lparam);
    }
}
