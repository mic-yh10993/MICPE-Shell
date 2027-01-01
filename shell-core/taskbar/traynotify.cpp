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
// traynotify.cpp
//
// Martin Fuchs, 22.08.2003
//


#include <precomp.h>
#include <time.h>
#include <ShellAPI.h>

#include "../resource.h"

#include "traynotify.h"
#include "desktopbar.h"
#include "../micpe/micpe_components.h"

#ifdef USE_NOTIFYHOOK
#include "../notifyhook/notifyhook.h"

NotifyHook::NotifyHook()
    :  WM_GETMODULEPATH(InstallNotifyHook())
{
}

NotifyHook::~NotifyHook()
{
    DeinstallNotifyHook();
}

void NotifyHook::GetModulePath(HWND hwnd, HWND hwndCallback)
{
    PostMessage(hwnd, WM_GETMODULEPATH, (WPARAM)hwndCallback, 0);
}

bool NotifyHook::ModulePathCopyData(LPARAM lparam, HWND *phwnd, String &path)
{
    char buffer[MAX_PATH];

    int l = GetWindowModulePathCopyData(lparam, phwnd, buffer, COUNTOF(buffer));

    if (l) {
        path.assign(buffer, l);
        return true;
    } else
        return false;
}
#endif //USE_NOTIFYHOOK

const int PF_NOTIFYICONDATAA_V1_SIZE = FIELD_OFFSET(X86_NOTIFYICONDATAA, szTip[64]);
const int PF_NOTIFYICONDATAW_V1_SIZE = FIELD_OFFSET(X86_NOTIFYICONDATAW, szTip[64]);

const int PF_NOTIFYICONDATAA_V2_SIZE = FIELD_OFFSET(X86_NOTIFYICONDATAA, guidItem);
const int PF_NOTIFYICONDATAW_V2_SIZE = FIELD_OFFSET(X86_NOTIFYICONDATAW, guidItem);

const int PF_NOTIFYICONDATAA_V3_SIZE = FIELD_OFFSET(X86_NOTIFYICONDATAA, hBalloonIcon);
const int PF_NOTIFYICONDATAW_V3_SIZE = FIELD_OFFSET(X86_NOTIFYICONDATAW, hBalloonIcon);

const int PF_NOTIFYICONDATAA_V4_SIZE = sizeof(X86_NOTIFYICONDATAA);
const int PF_NOTIFYICONDATAW_V4_SIZE = sizeof(X86_NOTIFYICONDATAW);

// x86 UNICODE versions von NOTIFYICONDATA
#define IS_NID_UNICODE_SIZE_X86(data) (((data) == (PF_NOTIFYICONDATAW_V1_SIZE)) ||\
                                   ((data) == (PF_NOTIFYICONDATAW_V2_SIZE)) ||\
                                   ((data) == (PF_NOTIFYICONDATAW_V3_SIZE)) ||\
                                   ((data) == (PF_NOTIFYICONDATAW_V4_SIZE)))

// x86 ANSI versions von NOTIFYICONDATA
#define IS_NID_ANSI_SIZE_X86(data) (((data) == (PF_NOTIFYICONDATAA_V1_SIZE)) ||\
                                ((data) == (PF_NOTIFYICONDATAA_V2_SIZE)) ||\
                                ((data) == (PF_NOTIFYICONDATAA_V3_SIZE)) ||\
                                ((data) == (PF_NOTIFYICONDATAA_V4_SIZE)))


// x64 UNICODE versions von NOTIFYICONDATA
#define IS_NID_UNICODE_SIZE_X64(data) (((data) == ((PF_NOTIFYICONDATAW_V1_SIZE) + 16)) ||\
                                   ((data) == ((PF_NOTIFYICONDATAW_V2_SIZE) + 16)) ||\
                                   ((data) == ((PF_NOTIFYICONDATAW_V3_SIZE) + 16)) ||\
                                   ((data) == ((PF_NOTIFYICONDATAW_V4_SIZE) + 20)))

// x64 ANSI versions von NOTIFYICONDATA
#define IS_NID_ANSI_SIZE_X64(data) (((data) == ((PF_NOTIFYICONDATAA_V1_SIZE) + 16)) ||\
                                ((data) == ((PF_NOTIFYICONDATAA_V2_SIZE) + 16)) ||\
                                ((data) == ((PF_NOTIFYICONDATAA_V3_SIZE) + 16)) ||\
                                ((data) == ((PF_NOTIFYICONDATAA_V4_SIZE) + 20)))

#define IS_NID_UNICODE_SIZE(data) ((IS_NID_UNICODE_SIZE_X86(data)) || (IS_NID_UNICODE_SIZE_X64(data)))
#define IS_NID_ANSI_SIZE(data) ((IS_NID_ANSI_SIZE_X86(data)) || (IS_NID_ANSI_SIZE_X64(data)))


static UINT GET_NID_uID(NOTIFYICONDATA *pnid)
{
    UINT32 uid = 0;
    DWORD size = ((NOTIFYICONDATA *)pnid)->cbSize;
    if (IS_NID_ANSI_SIZE_X86(size)) {
        uid = ((X86_NOTIFYICONDATAA *)pnid)->uID;
    } else if (IS_NID_UNICODE_SIZE_X86(size)) {
        uid = ((X86_NOTIFYICONDATAW *)pnid)->uID;
    } else if (IS_NID_ANSI_SIZE_X64(size)) {
        uid = ((X64_NOTIFYICONDATAA *)pnid)->uID;
    } else if (IS_NID_UNICODE_SIZE_X64(size)) {
        uid = ((X64_NOTIFYICONDATAW *)pnid)->uID;
    }
    return (UINT)uid;
}

static UINT GET_NID_uVersion(NOTIFYICONDATA *pnid)
{
    UINT32 uversion = 0;
    DWORD size = ((NOTIFYICONDATA *)pnid)->cbSize;
    if (IS_NID_ANSI_SIZE_X86(size)) {
        uversion = ((X86_NOTIFYICONDATAA *)pnid)->UNION_MEMBER(uVersion);
    } else if (IS_NID_UNICODE_SIZE_X86(size)) {
        uversion = ((X86_NOTIFYICONDATAW *)pnid)->UNION_MEMBER(uVersion);
    } else if (IS_NID_ANSI_SIZE_X64(size)) {
        uversion = ((X64_NOTIFYICONDATAA *)pnid)->UNION_MEMBER(uVersion);
    } else if (IS_NID_UNICODE_SIZE_X64(size)) {
        uversion = ((X64_NOTIFYICONDATAW *)pnid)->UNION_MEMBER(uVersion);
    }
    return (UINT)uversion;
}

NotifyIconIndex::NotifyIconIndex(NOTIFYICONDATA *pnid)
{
    ULONG32 size = ((NOTIFYICONDATA *)pnid)->cbSize;
    if (IS_NID_ANSI_SIZE_X86(size)) {
        _hWnd = (HWND)((X86_NOTIFYICONDATAA *)pnid)->hWnd;
        _uID = ((X86_NOTIFYICONDATAA *)pnid)->uID;
    } else if (IS_NID_UNICODE_SIZE_X86(size)) {
        _hWnd = (HWND)((X86_NOTIFYICONDATAW *)pnid)->hWnd;
        _uID = ((X86_NOTIFYICONDATAW *)pnid)->uID;
    } else if (IS_NID_ANSI_SIZE_X64(size)) {
        _hWnd = (HWND)((X64_NOTIFYICONDATAA *)pnid)->hWnd;
        _uID = ((X64_NOTIFYICONDATAA *)pnid)->uID;
    } else if (IS_NID_UNICODE_SIZE_X64(size)) {
        _hWnd = (HWND)((X64_NOTIFYICONDATAW *)pnid)->hWnd;
        _uID = ((X64_NOTIFYICONDATAW *)pnid)->uID;
    }

    // special handling for windows task manager
    //if ((INT32)_uID < 0) {
    //    _uID = 0;
    //}
}

NotifyIconIndex::NotifyIconIndex()
{
    _hWnd = 0;
    _uID = 0;
}

NotifyInfo::NotifyInfo()
{
    _idx = -1;
    _hIcon = 0;
    _dwState = 0;
    _uCallbackMessage = 0;
    _version = 0;
    memset(&_guid, 0, sizeof(_guid));
    _hasGuid = false;
    _suppressed = false;
    _fallbackIcon = 0;
    _verdictFor = 0;
    _iconVerdict = 0;
    _loggedReg = false;
    _rectScreen.left = _rectScreen.top = _rectScreen.right = _rectScreen.bottom = 0;
    _hasRect = false;
    _inOverflow = false;

    _mode = NIM_SHOW;
    _lastChange = GetTickCount();
}

bool NotifyInfo::modify(void *pnid)
{
    bool changes = false;
    ULONG32 size = ((NOTIFYICONDATA *)pnid)->cbSize;
    if (IS_NID_ANSI_SIZE_X86(size)) {
        changes = _modify((X86_NOTIFYICONDATAA *)pnid);
    } else if (IS_NID_UNICODE_SIZE_X86(size)) {
        changes = _modify((X86_NOTIFYICONDATAW *)pnid);
    } else if (IS_NID_ANSI_SIZE_X64(size)) {
        changes = _modify((X64_NOTIFYICONDATAA *)pnid);
    } else if (IS_NID_UNICODE_SIZE_X64(size)) {
        changes = _modify((X64_NOTIFYICONDATAW *)pnid);
    }

    return set_title() || changes;

}

template<typename NID_T>
bool NotifyInfo::_modify(NID_T *pnid)
{
    bool changes = false;

    if (_hWnd != (HWND)pnid->hWnd || _uID != pnid->uID) {
        _hWnd = (HWND)pnid->hWnd;
        _uID = pnid->uID;

        changes = true;
    }

    if (pnid->uFlags & NIF_MESSAGE) {
        if (_uCallbackMessage != pnid->uCallbackMessage) {
            _uCallbackMessage = pnid->uCallbackMessage;
            changes = true;
        }
    }

    if (pnid->uFlags & NIF_ICON) {
        // Some applications destroy the icon immediatelly after completing the
        // NIM_ADD/MODIFY message, so we have to make a copy of it.
        // Defect #5: check the copy result first; a failed copy keeps
        // the previous icon instead of blanking the tray entry.
        // Blink frame (design ref: WinRust tray handling, MIT/Apache):
        // apps flash by NIM_MODIFY with hIcon=0 for the "off" frame;
        // that is not a request to clear the icon, so keep the last
        // artwork instead of blanking the entry between frames.
        HICON copy = pnid->hIcon
            ? (HICON) CopyImage((HICON)pnid->hIcon, IMAGE_ICON, NOTIFYICON_SIZE, NOTIFYICON_SIZE, 0)
            : 0;
        if (copy) {
            if (_hIcon)
                DestroyIcon(_hIcon);
            _hIcon = copy;
            // v0.7.11: new artwork invalidates the blank verdict
            // and any fallback resolved for the old icon.
            _verdictFor = 0;
            _iconVerdict = 0;
            if (_fallbackIcon) {
                DestroyIcon(_fallbackIcon);
                _fallbackIcon = 0;
            }
            changes = true; ///@todo compare icon
        }
    }

    // GUID identity is present in V2+ NOTIFYICONDATA layouts only.
    {
        DWORD sz = pnid->cbSize;
        bool v1 = sz == (DWORD)PF_NOTIFYICONDATAA_V1_SIZE ||
                  sz == (DWORD)PF_NOTIFYICONDATAW_V1_SIZE ||
                  sz == (DWORD)(PF_NOTIFYICONDATAA_V1_SIZE + 16) ||
                  sz == (DWORD)(PF_NOTIFYICONDATAW_V1_SIZE + 16);
        if (!v1 && (pnid->uFlags & 0x20)) { // NIF_GUID
            // v0.7.11: only a GUID the app actually supplied
            // counts; zero/garbage guidItem on GUID-less
            // registrations made GetRect match the wrong entry.
            _guid = pnid->guidItem;
            _hasGuid = true;
        }
    }

#ifdef NIF_STATE    // as of 21.08.2003 missing in MinGW headers
    if (pnid->uFlags & NIF_STATE) {
        DWORD new_state = (_dwState & ~pnid->dwStateMask) | (pnid->dwState & pnid->dwStateMask);

        if (_dwState != new_state) {
            _dwState = new_state;
            changes = true;
        }
    }
#endif

    // store tool tip text
    if (pnid->uFlags & NIF_TIP) {
        int max_len = 128;
        String new_text(pnid->szTip, max_len);

        //new_text.assign(txt, l);

        if (new_text != _tipText) {
            _tipText = new_text;
            changes = true;
        }
    }

    return changes;
}

bool NotifyInfo::set_title()
{
    bool changes = false;
    TCHAR title[MAX_PATH];

    DWORD pid;
    GetWindowThreadProcessId(_hWnd, &pid);

    // avoid to send WM_GETTEXT messages to the own process
    if (pid != GetCurrentProcessId()) {
        if (GetWindowText(_hWnd, title, COUNTOF(title))) {
            if (_windowTitle != title) {
                _windowTitle = title;
                changes = true;
            }
        }

        if (changes) {
            create_name();
            _lastChange = GetTickCount();
        }
    }

    return changes;
}

NotifyArea::NotifyArea(HWND hwnd)
    :  super(hwnd),
       _tooltip(hwnd)
{
    _next_idx = 0;
    _clock_width = 0;
    _last_icon_count = 0;
    _show_hidden = false;
    _hide_inactive = true;
    _show_button = true;
    _win11 = false;
    _maxVisible = 8;
    _chevronRect.left = _chevronRect.top = _chevronRect.right = _chevronRect.bottom = 0;
    _hasChevron = false;
    _hoverCell = -1;
    _tracking = false;
    _hwndOverflow = 0;
    _clockWidthWin11 = 0;
}

NotifyArea::~NotifyArea()
{
    KillTimer(_hwnd, 0);

    write_config();
}

static bool get_hide_clock_from_registry()
{
    HKEY hkeyStuckRects = 0;
    DWORD buffer[10];
    DWORD len = sizeof(buffer);

    bool hide_clock = false;

    // check if the clock should be hidden
    if (!RegOpenKey(HKEY_CURRENT_USER, TEXT("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StuckRects2"), &hkeyStuckRects) &&
        !RegQueryValueEx(hkeyStuckRects, TEXT("Settings"), 0, NULL, (LPBYTE)buffer, &len) &&
        len == sizeof(buffer) && buffer[0] == sizeof(buffer))
        hide_clock = buffer[2] & 0x08 ? true : false;

    if (hkeyStuckRects)
        RegCloseKey(hkeyStuckRects);

    return hide_clock;
}

void NotifyArea::read_config()
{
    bool clock_visible = true;
    show_clock(clock_visible);
}

void NotifyArea::write_config()
{
}

void NotifyArea::show_clock(bool flag)
{
    bool vis = _hwndClock != 0;

    if (vis != flag) {
        if (flag) {
            // create clock window
            _hwndClock = ClockWindow::Create(_hwnd);

            if (_hwndClock) {
                ClientRect clock_size(_hwndClock);
                _clock_width = clock_size.right;
            }
        } else {
            DestroyWindow(_hwndClock);
            _hwndClock = 0;
            _clock_width = 0;
        }

        SendMessage(GetParent(_hwnd), PM_RESIZE_CHILDREN, 0, 0);
    }
}

LRESULT NotifyArea::Init(LPCREATESTRUCT pcs)
{
    if (super::Init(pcs))
        return 1;

    read_config();

    SetTimer(_hwnd, 0, 1000, NULL);

    ApplyWin11Config();

    return 0;
}

#ifdef _DEBUG
static TCHAR *getmsgstr(UINT msgid)
{
    TCHAR *msg = TEXT("");
    switch (msgid) {
    case NIN_SELECT:msg = TEXT("NIN_SELECT"); break;
    case NIN_KEYSELECT:msg = TEXT("NIN_KEYSELECT"); break;
    case WM_CONTEXTMENU: msg = TEXT("WM_CONTEXTMENU"); break;
    case WM_MOUSEMOVE: msg = TEXT("WM_MOUSEMOVE"); break;
    case WM_LBUTTONDOWN: msg = TEXT("WM_LBUTTONDOWN"); break;
    case WM_LBUTTONUP: msg = TEXT("WM_LBUTTONUP"); break;
    case WM_LBUTTONDBLCLK: msg = TEXT("WM_LBUTTONDBLCLK"); break;
    case WM_RBUTTONDOWN: msg = TEXT("WM_RBUTTONDOWN"); break;
    case WM_RBUTTONUP: msg = TEXT("WM_RBUTTONUP"); break;
    case WM_RBUTTONDBLCLK: msg = TEXT("WM_RBUTTONDBLCLK"); break;
    case WM_MBUTTONDOWN: msg = TEXT("WM_MBUTTONDOWN"); break;
    case WM_MBUTTONUP: msg = TEXT("WM_MBUTTONUP"); break;
    case WM_MBUTTONDBLCLK: msg = TEXT("WM_MBUTTONDBLCLK"); break;
    default: _log_(FmtString(TEXT("TRAYICON MSG = %d"), msgid));
    }
    return msg;
}
#endif

static BOOL TrayNotifyMessage(HWND hwnd, const NotifyInfo &entry, LPARAM lparam, POINT pt)
{
#ifdef _DEBUG
    _log_(FmtString(TEXT("TRAYICON MSG = %s"), getmsgstr(lparam)));
#endif
    if (entry._version == NOTIFYICON_VERSION_4)
    {
        POINT messagePt = pt;
        ClientToScreen(hwnd, &messagePt);
        //if (lparam == NIN_SELECT) lparam = NIN_KEYSELECT;
        WPARAM wparam = MAKEWPARAM(messagePt.x, messagePt.y);
        return PostMessage(entry._hWnd, entry._uCallbackMessage, wparam, MAKELPARAM(lparam, entry._uID)) == S_OK;
    }

    return PostMessage(entry._hWnd, entry._uCallbackMessage, entry._uID, lparam) == S_OK;
}

HWND NotifyArea::Create(HWND hwndParent)
{
    static BtnWindowClass wcTrayNotify(CLASSNAME_TRAYNOTIFY, CS_DBLCLKS);
    wcTrayNotify.hbrBackground = TASKBAR_BRUSH();
    ClientRect clnt(hwndParent);

    return Window::Create(WINDOW_CREATOR(NotifyArea), 0,
                          wcTrayNotify, TITLE_TRAYNOTIFY, WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
                          clnt.right - (NOTIFYAREA_WIDTH_DEF + 1), 1, NOTIFYAREA_WIDTH_DEF, clnt.bottom - 2, hwndParent);
}

LRESULT NotifyArea::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    switch (nmsg) {
    case WM_PAINT:
        Paint();
        break;

    case WM_TIMER: {
        Refresh();
        // Defect #3: the clock runs its own timer on its own window
        // (ClockWindow ctor); NotifyArea no longer ticks it.
        break;
    }

    case PM_REFRESH:
        Refresh(true);
        break;

    case WM_SIZE: {
        int cx = LOWORD(lparam);
        SetWindowPos(_hwndClock, 0, cx - _clock_width, 0, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        if (_win11)
            Win11Layout();
        break;
    }

    case PM_GET_WIDTH: {
        if (_win11)
            return Win11Width();
        size_t w = _sorted_icons.size() * NOTIFYICON_DIST + NOTIFYAREA_SPACE + _clock_width;
        if (_show_button)
            w += NOTIFYICON_DIST;
        return w;
    }

    case PM_REFRESH_CONFIG:
        read_config();
        ApplyWin11Config();
        break;

    case WM_MOUSELEAVE:
        if (_win11) {
            _tracking = false;
            if (_hoverCell != -1) {
                _hoverCell = -1;
                InvalidateRect(_hwnd, NULL, FALSE);
            }
        }
        break;

    case WM_CONTEXTMENU: {
        Point pt(lparam);
        POINTS p;
        p.x = (SHORT) pt.x;
        p.y = (SHORT) pt.y;
        ScreenToClient(_hwnd, &pt);

        bool noIcon;
        if (_win11) {
            bool chev = false;
            noIcon = Win11HitTest(pt, &chev) < 0 && !chev;
        } else {
            noIcon = IconHitTest(pt) == _sorted_icons.end();
        }
        if (noIcon) { // display menu only when no icon clicked
            PopupMenu menu(IDM_NOTIFYAREA);
            SetMenuDefaultItem(menu, 0, MF_BYPOSITION);
            if (GetKeyState(VK_SHIFT) < 0) {
                menu.Append(0, NULL, MF_SEPARATOR);
                menu.Append(ID_ABOUT_EXPLORER, ResString(IDS_ABOUT_EXPLORER));
            }
            CheckMenuItem(menu, ID_SHOW_HIDDEN_ICONS, MF_BYCOMMAND | (_show_hidden ? MF_CHECKED : MF_UNCHECKED));
            CheckMenuItem(menu, ID_SHOW_ICON_BUTTON, MF_BYCOMMAND | (_show_button ? MF_CHECKED : MF_UNCHECKED));
            menu.TrackPopupMenu(_hwnd, p);
        }
        break;
    }

#ifdef USE_NOTIFYHOOK
    case WM_COPYDATA: {   // receive NotifyHook answers
        String path;
        HWND hwnd;

        if (_hook.ModulePathCopyData(lparam, &hwnd, path))
            _window_modules[hwnd] = path;
        break;
    }
#endif

    default:
        if (nmsg >= WM_MOUSEFIRST && nmsg <= WM_MOUSELAST) {
            // close startup menu and other popup menus
            // This functionality is missing in MS Windows.
            if (nmsg == WM_LBUTTONDOWN || nmsg == WM_MBUTTONDOWN || nmsg == WM_RBUTTONDOWN
#ifdef WM_XBUTTONDOWN
                || nmsg == WM_XBUTTONDOWN
#endif
               )

                CancelModes();

            if (_win11) {
                Point pt(lparam);
                POINT p = {pt.x, pt.y};

                if (nmsg == WM_MOUSEMOVE) {
                    bool chev = false;
                    int hit = Win11HitTest(p, &chev);
                    int cell = chev ? -2 : hit;
                    if (cell != _hoverCell) {
                        _hoverCell = cell;
                        InvalidateRect(_hwnd, NULL, FALSE);
                    }
                    if (cell != -1 && !_tracking) {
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

                bool chev = false;
                int hit = Win11HitTest(p, &chev);
                if (chev) {
                    if (nmsg == WM_LBUTTONUP)
                        ToggleOverflow();
                    return 0;
                }
                if (hit >= 0 && hit < (int)_visibleKeys.size()) {
                    NotifyInfo *entry = FindInfo(_visibleKeys[hit]);
                    if (entry &&
                        (nmsg == WM_LBUTTONDOWN || nmsg == WM_LBUTTONUP || nmsg == WM_LBUTTONDBLCLK ||
                         nmsg == WM_MBUTTONDOWN || nmsg == WM_MBUTTONUP || nmsg == WM_MBUTTONDBLCLK ||
#ifdef WM_XBUTTONDOWN
                         nmsg == WM_XBUTTONDOWN || nmsg == WM_XBUTTONUP || nmsg == WM_XBUTTONDBLCLK ||
#endif
                         nmsg == WM_RBUTTONDOWN || nmsg == WM_RBUTTONUP || nmsg == WM_RBUTTONDBLCLK)) {
                        ForwardTrayMouse(*entry, nmsg, p);
                    }
                    return 0;
                }
                return super::WndProc(nmsg, wparam, lparam);
            }

            Point pt(lparam);
            NotifyIconSet::const_iterator found = IconHitTest(pt);

            if (found != _sorted_icons.end()) {
                const NotifyInfo &entry = const_cast<NotifyInfo &>(*found); // Why does GCC 3.3 need this additional const_cast ?!
                // allow SetForegroundWindow() in client process
                DWORD pid;

                if (GetWindowThreadProcessId(entry._hWnd, &pid)) {
                    // bind dynamically to AllowSetForegroundWindow() to be compatible to WIN98
                    static DynamicFct<BOOL(WINAPI *)(DWORD)> AllowSetForegroundWindow(TEXT("USER32"), "AllowSetForegroundWindow");

                    if (AllowSetForegroundWindow)
                        (*AllowSetForegroundWindow)(pid);
                }

                // set activation time stamp
                if (nmsg == WM_LBUTTONDOWN ||
                    nmsg == WM_MBUTTONDOWN ||
#ifdef WM_XBUTTONDOWN
                    nmsg == WM_XBUTTONDOWN ||
#endif
                    nmsg == WM_RBUTTONDOWN) {
                    _icon_map[entry]._lastChange = GetTickCount();
                }

                // Notify the message if the owner is still alive
                if (IsWindow(entry._hWnd)) {
                    if (//nmsg == WM_MOUSEMOVE ||
                        nmsg == WM_LBUTTONDOWN || nmsg == WM_LBUTTONUP || nmsg == WM_LBUTTONDBLCLK ||
                        nmsg == WM_MBUTTONDOWN || nmsg == WM_MBUTTONUP || nmsg == WM_MBUTTONDBLCLK ||
#ifdef WM_XBUTTONDOWN
                        nmsg == WM_XBUTTONDOWN || nmsg == WM_XBUTTONUP || nmsg == WM_XBUTTONDBLCLK ||
#endif
                        nmsg == WM_RBUTTONDOWN || nmsg == WM_RBUTTONUP || nmsg == WM_RBUTTONDBLCLK) {
                        if (nmsg == WM_LBUTTONUP) {
                            TrayNotifyMessage(_hwnd, entry, NIN_SELECT, pt);
                            return TrayNotifyMessage(_hwnd, entry, WM_LBUTTONUP, pt);
                        } else if (nmsg == WM_RBUTTONUP) {
                            TrayNotifyMessage(_hwnd, entry, WM_RBUTTONUP, pt);
                            return TrayNotifyMessage(_hwnd, entry, WM_CONTEXTMENU, pt);
                        } else {
                            return TrayNotifyMessage(_hwnd, entry, nmsg, pt);
                        }
                    }
                } else if (_icon_map.erase(entry))  // delete icons without valid owner window
                    UpdateIcons();
            } else
                // handle clicks on notification area button "show hidden icons"
                if (_show_button)
                    if (nmsg == WM_LBUTTONDOWN)
                        if (pt.x >= NOTIFYICON_X && pt.x < NOTIFYICON_X + NOTIFYICON_SIZE &&
                            pt.y >= NOTIFYICON_Y && pt.y < NOTIFYICON_Y + NOTIFY_HINT_Y)
                            PostMessage(_hwnd, WM_COMMAND, MAKEWPARAM(ID_SHOW_HIDDEN_ICONS, 0), 0);
        }

        return super::WndProc(nmsg, wparam, lparam);
    }

    return 0;
}

int NotifyArea::Command(int id, int code)
{
    switch (id) {
    case ID_SHOW_HIDDEN_ICONS:
        _show_hidden = !_show_hidden;
        UpdateIcons();
        break;

    case ID_SHOW_ICON_BUTTON:
        _show_button = !_show_button;
        UpdateIcons();
        break;

    case ID_CONFIG_NOTIFYAREA:
        Dialog::DoModal(IDD_NOTIFYAREA, WINDOW_CREATOR(TrayNotifyDlg), GetParent(_hwnd));
        break;

    case ID_CONFIG_TIME:
        launch_cpanel(_hwnd, TEXT("timedate.cpl"));
        break;

    default:
        SendParent(WM_COMMAND, MAKELONG(id, code), 0);
    }

    return 0;
}

int NotifyArea::Notify(int id, NMHDR *pnmh)
{
    if (_win11 && pnmh->code == TTN_GETDISPINFO) {
        LPNMTTDISPINFO pdi = (LPNMTTDISPINFO)pnmh;
        Point pt(GetMessagePos());
        ScreenToClient(_hwnd, &pt);
        POINT p = {pt.x, pt.y};
        bool chev = false;
        int hit = Win11HitTest(p, &chev);
        if (chev) {
            static ResString sShowIcons(IDS_SHOW_HIDDEN_ICONS);
            static ResString sHideIcons(IDS_HIDE_ICONS);
            pdi->lpszText = (_hwndOverflow ? sHideIcons : sShowIcons).str();
        } else if (hit >= 0 && hit < (int)_visibleKeys.size()) {
            NotifyInfo *entry = FindInfo(_visibleKeys[hit]);
            if (entry) {
                SendMessage(pnmh->hwndFrom, TTM_SETMAXTIPWIDTH, 0, 400);
                pdi->lpszText = entry->_tipText.str();
            }
        }
        return 0;
    }

    if (pnmh->code == TTN_GETDISPINFO) {
        LPNMTTDISPINFO pdi = (LPNMTTDISPINFO)pnmh;

        Point pt(GetMessagePos());
        ScreenToClient(_hwnd, &pt);

        if (_show_button &&
            pt.x >= NOTIFYICON_X && pt.x < NOTIFYICON_X + NOTIFYICON_DIST &&
            pt.y >= NOTIFYICON_Y && pt.y < NOTIFYICON_Y + NOTIFY_HINT_Y) {
            static ResString sShowIcons(IDS_SHOW_HIDDEN_ICONS);
            static ResString sHideIcons(IDS_HIDE_ICONS);

            pdi->lpszText = (_show_hidden ? sHideIcons : sShowIcons).str();
        } else {
            NotifyIconSet::iterator found = IconHitTest(pt);

            if (found != _sorted_icons.end()) {
                NotifyInfo &entry = const_cast<NotifyInfo &>(*found);   // Why does GCC 3.3 need this additional const_cast ?!

                // enable multiline tooltips (break at CR/LF and for very long one-line strings)
                SendMessage(pnmh->hwndFrom, TTM_SETMAXTIPWIDTH, 0, 400);

                pdi->lpszText = entry._tipText.str();
            }
        }
    }

    return 0;
}

void NotifyArea::CancelModes()
{
    PostMessage(HWND_BROADCAST, WM_CANCELMODE, 0, 0);

    for (NotifyIconSet::const_iterator it = _sorted_icons.begin(); it != _sorted_icons.end(); ++it)
        PostMessage(it->_hWnd, WM_CANCELMODE, 0, 0);
}


// ---------------------------------------------------------------------------
// v0.7.11: tray duplicate + blank-icon guards (user PE report:
// two sound icons and one blank icon at the taskbar's right end).
//
// The Win11 status cluster (network/volume/battery, self-drawn in
// desktopbar.cpp) is the single sound entry, like Windows 11. A
// system volume icon registered through NIM_ADD (sndvol / the
// audio chain) duplicates it, so such entries are suppressed from
// every tray surface. Identification is by owner executable or by
// the volume tooltip shapes Windows itself uses; every
// registration is logged (exe/tip/suppressed) so PE evidence can
// name the registrants.
//
// A registered icon whose artwork is blank (fully transparent or
// a placeholder the PE icon chain handed back) must not paint an
// empty cell: the paint paths resolve window identity icon ->
// built-in app icon (resource 311). The old last resort,
// MicpeSystemKnownIcon("app"), always returned NULL (that helper
// only knows explorer/settings/thispc), which is how the blank
// cell shipped.
// ---------------------------------------------------------------------------

static bool MicpeTrayTipHas(const String &tip, LPCTSTR needle)
{
    // ASCII needles match case-insensitively; CJK needles match
    // verbatim (lowercasing leaves them untouched).
    String hay = tip, ndl = needle;
    for (size_t i = 0; i < hay.size(); ++i)
        if (hay[i] >= TEXT('A') && hay[i] <= TEXT('Z'))
            hay[i] = (TCHAR)(hay[i] - TEXT('A') + TEXT('a'));
    for (size_t i = 0; i < ndl.size(); ++i)
        if (ndl[i] >= TEXT('A') && ndl[i] <= TEXT('Z'))
            ndl[i] = (TCHAR)(ndl[i] - TEXT('A') + TEXT('a'));
    return hay.find(ndl) != String::npos;
}

static void MicpeTrayOwnerExe(HWND hwnd, TCHAR *buf, DWORD chars)
{
    buf[0] = 0;
    DWORD pid = 0;
    GetWindowThreadProcessId(hwnd, &pid);
    if (!pid)
        return;
    HANDLE proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!proc)
        return;
    WCHAR wpath[MAX_PATH];
    DWORD n = MAX_PATH;
    if (QueryFullProcessImageNameW(proc, 0, wpath, &n)) {
        const WCHAR *base = wcsrchr(wpath, L'\\');
        base = base ? base + 1 : wpath;
#ifdef UNICODE
        lstrcpynW(buf, base, (int)chars);
#else
        WideCharToMultiByte(CP_ACP, 0, base, -1, buf, (int)chars, NULL, NULL);
#endif
    }
    CloseHandle(proc);
}

// Non-NULL reason when the entry duplicates the status cluster's
// volume glyph.
static LPCTSTR MicpeTrayDuplicateReason(NotifyInfo &entry, const TCHAR *exeName)
{
    if (exeName && _tcsicmp(exeName, TEXT("sndvol.exe")) == 0)
        return TEXT("volume-exe");
    // A wide tooltip parsed through an ANSI layout arrives with
    // embedded NULs ("S\0p\0e\0..."); match on the de-NULled
    // text so such registrations still classify.
    String tip;
    for (size_t i = 0; i < entry._tipText.size(); ++i)
        if (entry._tipText[i] != TEXT('\0'))
            tip += entry._tipText[i];
    if (tip.empty())
        return NULL;
    static const LPCTSTR strong[] = {
        TEXT("音量"), TEXT("扬声器"), TEXT("耳机"), TEXT("已静音"),
        TEXT("音频服务"), TEXT("Volume"), TEXT("Speaker"),
        TEXT("Headphone"), TEXT("Muted"), TEXT("Audio Service"),
        TEXT("Audio Output"), TEXT("音频输出"),
    };
    for (size_t i = 0; i < COUNTOF(strong); ++i)
        if (MicpeTrayTipHas(tip, strong[i]))
            return TEXT("volume-tip");
    // Device-name tooltips ("Realtek ... Audio: 50%") only count
    // with the percentage Windows appends to volume tooltips.
    if (MicpeTrayTipHas(tip, TEXT("%")) &&
        (MicpeTrayTipHas(tip, TEXT("Audio")) || MicpeTrayTipHas(tip, TEXT("音频"))))
        return TEXT("volume-tip");
    return NULL;
}

// TRUE when the icon draws any pixels at all (rendered over
// magenta). A white glyph counts as artwork here: the contrast
// recolor in MicpeDrawTrayIcon makes it visible on the light
// bar. Fully transparent / placeholder artwork draws nothing.
static bool MicpeTrayIconHasArtwork(HICON icon, int size)
{
    if (!icon)
        return false;
    HDC screenDc = GetDC(NULL);
    HDC dc = CreateCompatibleDC(screenDc);
    HBITMAP ddb = dc ? CreateCompatibleBitmap(screenDc, size, size) : NULL;
    if (!dc || !ddb) {
        if (ddb)
            DeleteObject(ddb);
        if (dc)
            DeleteDC(dc);
        ReleaseDC(NULL, screenDc);
        return true; // cannot test: keep the icon
    }
    HGDIOBJ old = SelectObject(dc, ddb);
    HBRUSH magenta = CreateSolidBrush(RGB(255, 0, 255));
    RECT full = {0, 0, size, size};
    FillRect(dc, &full, magenta);
    DeleteObject(magenta);
    DrawIconEx(dc, 0, 0, icon, size, size, 0, NULL, DI_NORMAL);
    BITMAPINFO bmi;
    ZeroMemory(&bmi, sizeof(bmi));
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = size;
    bmi.bmiHeader.biHeight = -size;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    DWORD *pixels = (DWORD *)malloc((size_t)size * size * sizeof(DWORD));
    int changed = 0;
    if (pixels && GetDIBits(dc, ddb, 0, size, pixels, &bmi, DIB_RGB_COLORS)) {
        for (int i = 0; i < size * size; ++i)
            if ((pixels[i] & 0x00FFFFFF) != 0x00FF00FF)
                ++changed;
    } else {
        changed = size * size; // cannot test: keep the icon
    }
    free(pixels);
    SelectObject(dc, old);
    DeleteObject(ddb);
    DeleteDC(dc);
    ReleaseDC(NULL, screenDc);
    return changed >= 3;
}

// The icon a tray cell actually paints: the registered artwork
// when it draws pixels, else the window identity icon, else the
// built-in app icon. Never NULL while the built-in resource
// exists, so no tray cell paints blank.
static HICON MicpeTrayResolveIcon(NotifyInfo *e, int size)
{
    if (e && e->_hIcon) {
        if (e->_verdictFor != e->_hIcon) {
            e->_verdictFor = e->_hIcon;
            e->_iconVerdict = MicpeTrayIconHasArtwork(e->_hIcon, size) ? 1 : -1;
            if (e->_iconVerdict < 0)
                MicpeTaskbarLog(TEXT("tray blank icon fallback tip=%s"),
                                e->_tipText.c_str());
        }
        if (e->_iconVerdict > 0)
            return e->_hIcon;
    }
    if (e && !e->_fallbackIcon && IsWindow(e->_hWnd))
        e->_fallbackIcon = MicpeWindowIcon(e->_hWnd, size);
    if (e && e->_fallbackIcon)
        return e->_fallbackIcon;
    if (e && !e->_hIcon)
        MicpeTaskbarLog(TEXT("tray blank icon fallback tip=%s (no icon)"),
                        e->_tipText.c_str());
    // Built-in app icon (resource 311), shared: never DestroyIcon.
    return (HICON)LoadImage(g_Globals._hInstance, MAKEINTRESOURCE(IDI_MICPE_APP),
                            IMAGE_ICON, size, size, LR_SHARED);
}

LRESULT NotifyArea::ProcessTrayNotification(int notify_code, NOTIFYICONDATA *pnid)
{
    bool changes = false;

    switch (notify_code) {
    case NIM_ADD:
    case NIM_MODIFY: {
        // special handling for windows Task Manager
        UINT uid = GET_NID_uID(pnid);
        if ((INT32)uid < 0) { // handle Task Manager's uIDs - 0xffffffff~0xfffffff4
            //OutputDebugString(FmtString("Task - %d %d 0x%x\r\n", (INT16)uid,(INT32)uid, uid));
            return TRUE;
        }

        NotifyInfo &entry = _icon_map[pnid];

        // a new entry?
        if (entry._idx == -1)
            entry._idx = ++_next_idx;

        bool changes = entry.modify((void *)pnid);

        // v0.7.11: suppress the system volume duplicate of the
        // status cluster; log each registration once (and again
        // when suppression flips) for PE evidence.
        {
            TCHAR exeName[MAX_PATH];
            MicpeTrayOwnerExe(entry._hWnd, exeName, MAX_PATH);
            LPCTSTR reason = MicpeTrayDuplicateReason(entry, exeName);
            bool suppressed = reason != NULL;
            bool flipped = suppressed != entry._suppressed;
            if (flipped) {
                entry._suppressed = suppressed;
                changes = true;
            }
            if (!entry._loggedReg || flipped) {
                MicpeTaskbarLog(TEXT("tray register exe=%s tip=%s suppressed=%d reason=%s"),
                                exeName, entry._tipText.c_str(),
                                (int)suppressed, reason ? reason : TEXT("-"));
                if (suppressed)
                    MicpeTaskbarLog(TEXT("tray suppress duplicate-volume exe=%s tip=%s"),
                                    exeName, entry._tipText.c_str());
                entry._loggedReg = true;
            }
        }

#if NOTIFYICON_VERSION>=3   // as of 21.08.2003 missing in MinGW headers
        if (DetermineHideState(entry) && entry._mode == NIM_HIDE) {
            entry._dwState |= NIS_HIDDEN;
            changes = true;
        }
#endif

        if (changes)
            UpdateIcons();  ///@todo call only if really changes occurred

        return TRUE;
    }
    break;
    case NIM_DELETE: {
        NotifyIconMap::iterator found = _icon_map.find(pnid);
        if (found != _icon_map.end()) {
            if (found->second._hIcon)
                DestroyIcon(found->second._hIcon);
            if (found->second._fallbackIcon)
                DestroyIcon(found->second._fallbackIcon);
            _icon_map.erase(found);
            UpdateIcons();
            return TRUE;
        }
        break;
    }

#if NOTIFYICON_VERSION>=3   // as of 21.08.2003 missing in MinGW headers
    case NIM_SETFOCUS:
        SetForegroundWindow(_hwnd);
        return TRUE;

    case NIM_SETVERSION:
        NotifyIconMap::iterator found = _icon_map.find(pnid);

        if (found != _icon_map.end()) {
            found->second._version = GET_NID_uVersion(pnid);
            return TRUE;
        } else
            return FALSE;
#endif
    }

    return FALSE;
}

void NotifyArea::UpdateIcons()
{
    _sorted_icons.clear();

    // sort icon infos by display index
    for (NotifyIconMap::const_iterator it = _icon_map.begin(); it != _icon_map.end(); ++it) {
        const NotifyInfo &entry = it->second;

        if (entry._suppressed)
            continue;
#ifdef NIF_STATE    // as of 21.08.2003 missing in MinGW headers
        if (_show_hidden || !(entry._dwState & NIS_HIDDEN))
#endif
            _sorted_icons.insert(entry);
    }

    // sync tooltip areas to current icon number
    size_t current_icon_count = _sorted_icons.size();
    if (_show_button) current_icon_count++;

    if (!_win11 && current_icon_count != _last_icon_count) {
        RECT rect = {NOTIFYICON_X, NOTIFYICON_Y, NOTIFYICON_X + NOTIFYICON_DIST - 1, NOTIFYICON_Y + NOTIFY_HINT_Y - 1};

        UINT tt_idx = 0;

        if (_show_button) {
            _tooltip.add(_hwnd, tt_idx++, rect);

            rect.left += NOTIFYICON_DIST;
            rect.right += NOTIFYICON_DIST;
        }

        while (tt_idx < current_icon_count) {
            _tooltip.add(_hwnd, tt_idx++, rect);

            rect.left += NOTIFYICON_DIST;
            rect.right += NOTIFYICON_DIST;
        }

        while (tt_idx < _last_icon_count)
            _tooltip.remove(_hwnd, tt_idx++);

        _last_icon_count = current_icon_count;
    }

    if (_win11)
        Win11Layout();

    SendMessage(GetParent(_hwnd), PM_RESIZE_CHILDREN, 0, 0);

    InvalidateRect(_hwnd, NULL, FALSE); // refresh icon display
    UpdateWindow(_hwnd);
}

#ifndef _NO_ALPHABLEND
#ifdef _MSC_VER
#pragma comment(lib, "msimg32") // for AlphaBlend()
#endif
#endif

// v0.7.5: tray status-icon contrast. Monochrome tray icons drawn
// for the opposite taskbar shade (white glyphs on the light bar,
// black glyphs on the dark bar) are invisible; recolor their
// near-white / near-black pixels to the taskbar text colour,
// preserving alpha. Colourful icons keep their artwork untouched.
// v0.7.10: the verdict judges the achromatic share — recoloring
// applies when at least 80% of the achromatic (low-saturation)
// opaque pixels are near-white (light bar) or near-black (dark
// bar), and only those achromatic pixels are repainted, so a
// coloured badge on a white glyph no longer vetoes the recolor
// and keeps its own colour. v0.7.13: the achromatic pixels must
// also be at least 85% of all opaque pixels — a colour logo on
// a white plate is mostly achromatic by the first measure and
// its plate repainted into a solid block; the floor keeps such
// logos untouched while a small badge (<=15% of the opaque
// area) still does not veto. The repaint covers every pixel
// with alpha > 0 (edge pixels included, classified by their
// un-premultiplied colour) and writes premultiplied text
// colour, so no near-white/near-black halo survives at the
// glyph edge and semi-opaque pixels are not over-bright.
// Returns a new HICON the caller destroys, or NULL when no
// recolor is needed (draw the original).
static HICON MicpeTrayContrastIcon(HICON src, int size)
{
    if (!src || size <= 0)
        return NULL;
    COLORREF bk = TASKBAR_BKCOLOR();
    COLORREF fg = TASKBAR_TEXTCOLOR();
    int bkLum = (GetRValue(bk) * 299 + GetGValue(bk) * 587 + GetBValue(bk) * 114) / 1000;
    bool lightBar = bkLum > 150;

    // Read the icon's own colour bitmap (DrawIconEx into a DIB does
    // not preserve the alpha channel, so classify from the source
    // pixels instead).
    ICONINFO srcInfo;
    ZeroMemory(&srcInfo, sizeof(srcInfo));
    if (!GetIconInfo(src, &srcInfo) || !srcInfo.hbmColor) {
        if (srcInfo.hbmColor)
            DeleteObject(srcInfo.hbmColor);
        if (srcInfo.hbmMask)
            DeleteObject(srcInfo.hbmMask);
        return NULL;
    }
    BITMAP cbm;
    if (!GetObject(srcInfo.hbmColor, sizeof(cbm), &cbm) || cbm.bmWidth <= 0 || cbm.bmHeight <= 0) {
        DeleteObject(srcInfo.hbmColor);
        if (srcInfo.hbmMask)
            DeleteObject(srcInfo.hbmMask);
        return NULL;
    }
    int w = cbm.bmWidth, h = cbm.bmHeight;
    int total = w * h;

    BITMAPINFO bmi;
    ZeroMemory(&bmi, sizeof(bmi));
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    HDC screenDc = GetDC(NULL);
    void *bits = NULL;
    HBITMAP bmp = CreateDIBSection(screenDc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!bmp || !bits) {
        if (bmp)
            DeleteObject(bmp);
        ReleaseDC(NULL, screenDc);
        DeleteObject(srcInfo.hbmColor);
        if (srcInfo.hbmMask)
            DeleteObject(srcInfo.hbmMask);
        return NULL;
    }
    GetDIBits(screenDc, srcInfo.hbmColor, 0, h, bits, &bmi, DIB_RGB_COLORS);
    ReleaseDC(NULL, screenDc);

    DWORD *px = (DWORD *)bits;
    int opaque = 0, achromatic = 0, nearWhite = 0, nearBlack = 0;
    bool anyAlpha = false;
    for (int i = 0; i < total; ++i) {
        if ((BYTE)(px[i] >> 24) > 0)
            anyAlpha = true;
    }
    // Mask-based icons carry no alpha: opacity comes from the 1bpp
    // mask (0 = opaque). Stamp alpha so the created icon keeps
    // the shape.
    BYTE *maskBits = NULL;
    int maskRow = 0;
    if (!anyAlpha && srcInfo.hbmMask) {
        BITMAP mbm;
        if (GetObject(srcInfo.hbmMask, sizeof(mbm), &mbm) && mbm.bmWidth > 0) {
            maskRow = ((mbm.bmWidth + 15) / 16) * 2;
            maskBits = (BYTE *)malloc((size_t)maskRow * mbm.bmHeight);
            if (maskBits && !GetBitmapBits(srcInfo.hbmMask, (LONG)maskRow * mbm.bmHeight, maskBits)) {
                free(maskBits);
                maskBits = NULL;
            }
        }
    }
    for (int y = 0; y < h; ++y) {
        for (int x = 0; x < w; ++x) {
            int i = y * w + x;
            bool op;
            if (anyAlpha) {
                op = (BYTE)(px[i] >> 24) >= 200;
            } else if (maskBits) {
                BYTE mb = maskBits[y * maskRow + x / 8];
                op = !(mb & (0x80 >> (x % 8)));
                if (op)
                    px[i] |= 0xFF000000;
            } else {
                op = true;
                px[i] |= 0xFF000000;
            }
            if (!op)
                continue;
            ++opaque;
            BYTE r = (BYTE)(px[i] >> 16), g = (BYTE)(px[i] >> 8), b = (BYTE)px[i];
            // v0.7.10: judge by the achromatic share, not by all
            // opaque pixels — a white speaker with a red mute
            // badge is still a white glyph on the light bar, and
            // the badge must not veto the recolor.
            int mx = r > g ? (r > b ? r : b) : (g > b ? g : b);
            int mn = r < g ? (r < b ? r : b) : (g < b ? g : b);
            if (mx - mn <= 24) {
                ++achromatic;
                if (mn >= 232)
                    ++nearWhite;
                if (mx <= 24)
                    ++nearBlack;
            }
        }
    }
    free(maskBits);

    bool recolor = achromatic > 0 && opaque > 0 &&
                   achromatic * 100 >= opaque * 85 &&
                   ((lightBar && nearWhite * 100 >= achromatic * 80) ||
                    (!lightBar && nearBlack * 100 >= achromatic * 80));
    {
        static HICON loggedFor = NULL;
        static int loggedLight = -1;
        if (loggedFor != src || loggedLight != (int)lightBar) {
            loggedFor = src;
            loggedLight = (int)lightBar;
            MicpeTaskbarLog(TEXT("tray contrast check lightBar=%d opaque=%d achromatic=%d nearWhite=%d nearBlack=%d recolor=%d"),
                            (int)lightBar, opaque, achromatic, nearWhite, nearBlack, (int)recolor);
        }
    }
    if (!recolor) {
        DeleteObject(bmp);
        DeleteObject(srcInfo.hbmColor);
        if (srcInfo.hbmMask)
            DeleteObject(srcInfo.hbmMask);
        return NULL;
    }
    BYTE fr = GetRValue(fg), fgc = GetGValue(fg), fb = GetBValue(fg);
    for (int i = 0; i < total; ++i) {
        BYTE a = (BYTE)(px[i] >> 24);
        if (a == 0)
            continue;
        BYTE r = (BYTE)(px[i] >> 16), g = (BYTE)(px[i] >> 8), b = (BYTE)px[i];
        // Classify by the un-premultiplied colour: an edge pixel
        // of a white glyph at alpha 96 stores rgb ~= 96, which
        // the old near-white test (mn >= 232, alpha >= 200 only)
        // missed, leaving a white halo on the light bar (and a
        // black one on the dark bar). Saturated badge pixels
        // keep their colour at every alpha.
        int ur = r * 255 / a; if (ur > 255) ur = 255;
        int ug = g * 255 / a; if (ug > 255) ug = 255;
        int ub = b * 255 / a; if (ub > 255) ub = 255;
        int mx = ur > ug ? (ur > ub ? ur : ub) : (ug > ub ? ug : ub);
        int mn = ur < ug ? (ur < ub ? ur : ub) : (ug < ub ? ug : ub);
        bool hit = (mx - mn <= 24) && (lightBar ? mn >= 232 : mx <= 24);
        if (hit) {
            // Premultiplied write: the icon bitmap is drawn with
            // alpha blending, so the stored colour must already
            // carry the alpha factor (the old straight write
            // made semi-opaque pixels over-bright).
            px[i] = ((DWORD)a << 24) |
                    ((DWORD)(fr * a / 255) << 16) |
                    ((DWORD)(fgc * a / 255) << 8) |
                    (DWORD)(fb * a / 255);
        }
    }
    HBITMAP mask = CreateBitmap(w, h, 1, 1, NULL);
    ICONINFO ii;
    ZeroMemory(&ii, sizeof(ii));
    ii.fIcon = TRUE;
    ii.hbmColor = bmp;
    ii.hbmMask = mask;
    HICON out = CreateIconIndirect(&ii);
    if (mask)
        DeleteObject(mask);
    DeleteObject(bmp);
    DeleteObject(srcInfo.hbmColor);
    if (srcInfo.hbmMask)
        DeleteObject(srcInfo.hbmMask);
    if (out) {
        static HICON loggedFor = NULL;
        if (loggedFor != src) {
            loggedFor = src;
            MicpeTaskbarLog(TEXT("tray contrast recolor lightBar=%d opaque=%d achromatic=%d nearWhite=%d nearBlack=%d"),
                            (int)lightBar, opaque, achromatic, nearWhite, nearBlack);
        }
    }
    return out;
}

// Draw one tray icon, contrast-recolored when its monochrome
// artwork would vanish against the taskbar background.
static void MicpeDrawTrayIcon(HDC dc, int x, int y, HICON icon, int size)
{
    if (!icon)
        return;
    HICON recolored = MicpeTrayContrastIcon(icon, size);
    DrawIconEx(dc, x, y, recolored ? recolored : icon, size, size, 0, NULL, DI_NORMAL);
    if (recolored)
        DestroyIcon(recolored);
}

void NotifyArea::Paint()
{
    if (_win11) {
        PaintWin11();
        return;
    }

    BufferedPaintCanvas canvas(_hwnd);

    // first fill with the background color
    FillRect(canvas, &canvas.rcPaint, TASKBAR_BRUSH());

    // draw icons
    int x = NOTIFYICON_X;
    int y = NOTIFYICON_Y;

    if (_show_button) {
        // v0.7.5: pick the arrow shade per paint (the old static
        // one-time init kept the startup theme's arrows after a
        // theme switch, white-on-white included).
        static SizeIcon leftArrowIconB(IDI_NOTIFY_L_B, NOTIFYICON_SIZE);
        static SizeIcon rightArrowIconB(IDI_NOTIFY_R_B, NOTIFYICON_SIZE);
        static SizeIcon leftArrowIconW(IDI_NOTIFY_L_W, NOTIFYICON_SIZE);
        static SizeIcon rightArrowIconW(IDI_NOTIFY_R_W, NOTIFYICON_SIZE);
        bool dark = THEME_DARK();
        DrawIconEx(canvas, x + (NOTIFYICON_DIST - NOTIFYICON_SIZE) / 2, y + ((DESKTOPBARBAR_HEIGHT - NOTIFYICON_Y * 2) - NOTIFYICON_SIZE) / 2, _show_hidden ? (dark ? rightArrowIconW : rightArrowIconB) : (dark ? leftArrowIconW : leftArrowIconB), NOTIFYICON_SIZE, NOTIFYICON_SIZE, 0, 0, DI_NORMAL);
        // Record the show-hidden button rectangle for GetRect
        // answers about hidden icons (classic style included).
        POINT origin = {0, 0};
        ClientToScreen(_hwnd, &origin);
        SetRect(&_chevronRect, origin.x + x, origin.y + y,
                origin.x + x + NOTIFYICON_DIST, origin.y + y + NOTIFY_HINT_Y);
        _hasChevron = true;
        x += NOTIFYICON_DIST;
    }

#ifndef _NO_ALPHABLEND
    MemCanvas mem_dc;
    SelectedBitmap bmp(mem_dc, CreateCompatibleBitmap(canvas, NOTIFYICON_SIZE, NOTIFYICON_SIZE));
    RECT rect = {0, 0, NOTIFYICON_SIZE, NOTIFYICON_SIZE};
    BLENDFUNCTION blend = {AC_SRC_OVER, 0, 128, 0}; // 50 % visible
#endif

    for (NotifyIconSet::const_iterator it = _sorted_icons.begin(); it != _sorted_icons.end(); ++it) {
        // v0.7.11: never paint a blank cell — blank/missing
        // artwork resolves to identity/built-in icon (the old
        // MicpeSystemKnownIcon("app") last resort was always
        // NULL). Resolve on the map entry so verdict/fallback
        // cache across paints.
        NotifyInfo *live = FindInfo(*it);
        HICON drawIcon = MicpeTrayResolveIcon(live ? live : (NotifyInfo *)&*it,
                                              NOTIFYICON_SIZE);
#ifndef _NO_ALPHABLEND
        if (it->_dwState & NIS_HIDDEN) {
            FillRect(mem_dc, &rect, TASKBAR_BRUSH());
            MicpeDrawTrayIcon(mem_dc, 0, 0, drawIcon, NOTIFYICON_SIZE);
            AlphaBlend(canvas, x, y, NOTIFYICON_SIZE, NOTIFYICON_SIZE, mem_dc, 0, 0, NOTIFYICON_SIZE, NOTIFYICON_SIZE, blend);
        }
        else
#endif
        {
            int left = x + (NOTIFYICON_DIST - NOTIFYICON_SIZE) / 2;
            int top = y + ((DESKTOPBARBAR_HEIGHT - NOTIFYICON_Y * 2) - NOTIFYICON_SIZE) / 2;
            MicpeDrawTrayIcon(canvas, left, top, drawIcon, NOTIFYICON_SIZE);
        }
        // Record the real screen rectangle for GetRect (v0.7.0;
        // classic style answers from the same records).
        {
            POINT origin = {0, 0};
            ClientToScreen(_hwnd, &origin);
            RECT r;
            SetRect(&r, origin.x + x, origin.y + y,
                    origin.x + x + NOTIFYICON_DIST, origin.y + y + NOTIFY_HINT_Y);
            for (NotifyIconMap::iterator mit = _icon_map.begin(); mit != _icon_map.end(); ++mit) {
                if (mit->first._hWnd == it->_hWnd && mit->first._uID == it->_uID) {
                    _iconRects[mit->first] = r;
                    mit->second._rectScreen = r;
                    mit->second._hasRect = true;
                    break;
                }
            }
        }
        x += NOTIFYICON_DIST;
    }
}

void NotifyArea::Refresh(bool update)
{
    // Look for task icons without valid owner window.
    // This is an extended feature missing in MS Windows.
    for (NotifyIconSet::const_iterator it = _sorted_icons.begin(); it != _sorted_icons.end(); ++it) {
        const NotifyInfo &entry = *it;

        if (!IsWindow(entry._hWnd))
            if (_icon_map.erase(entry)) // delete icons without valid owner window
                ++update;
    }

    DWORD now = GetTickCount();

    // handle icon hiding
    for (NotifyIconMap::iterator it = _icon_map.begin(); it != _icon_map.end(); ++it) {
        NotifyInfo &entry = it->second;

        DetermineHideState(entry);

        switch (entry._mode) {
        case NIM_HIDE:
            if (!(entry._dwState & NIS_HIDDEN)) {
                entry._dwState |= NIS_HIDDEN;
                ++update;
            }
            break;

        case NIM_SHOW:
            if (entry._dwState & NIS_HIDDEN) {
                entry._dwState &= ~NIS_HIDDEN;
                ++update;
            }
            break;

        case NIM_AUTO:
            // automatically hide icons after long periods of inactivity
            if (_hide_inactive)
                if (!(entry._dwState & NIS_HIDDEN))
                    if (now - entry._lastChange > ICON_AUTOHIDE_SECONDS * 1000) {
                        entry._dwState |= NIS_HIDDEN;
                        ++update;
                    }
            break;
        }
    }

    if (update)
        UpdateIcons();
}

/// search for a icon at a given client coordinate position
NotifyIconSet::iterator NotifyArea::IconHitTest(const POINT &pos)
{
    if (pos.y < NOTIFYICON_Y || pos.y >= NOTIFYICON_Y + NOTIFY_HINT_Y)
        return _sorted_icons.end();

    NotifyIconSet::iterator it = _sorted_icons.begin();

    int x = NOTIFYICON_X;

    if (_show_button)
        x += NOTIFYICON_DIST;

    for (; it != _sorted_icons.end(); ++it) {
        //NotifyInfo& entry = const_cast<NotifyInfo&>(*it); // Why does GCC 3.3 need this additional const_cast ?!

        if (pos.x >= x && pos.x < x + NOTIFYICON_DIST)
            break;

        x += NOTIFYICON_DIST;
    }

    return it;
}


void NotifyIconConfig::create_name()
{
    _name = FmtString(TEXT("'%s' - '%s' - '%s'"), _tipText.c_str(), _windowTitle.c_str(), _modulePath.c_str());
}


#if NOTIFYICON_VERSION>=3   // as of 21.08.2003 missing in MinGW headers

bool NotifyIconConfig::match(const NotifyIconConfig &props) const
{
    if (!_tipText.empty() && !props._tipText.empty())
        if (props._tipText == _tipText)
            return true;

    if (!_windowTitle.empty() && !props._windowTitle.empty())
        if (_tcsstr(props._windowTitle, _windowTitle))
            return true;

    if (!_modulePath.empty() && !props._modulePath.empty())
        if (!_tcsicmp(props._modulePath, _modulePath))
            return true;

    return false;
}

bool NotifyArea::DetermineHideState(NotifyInfo &entry)
{
    if (entry._modulePath.empty()) {
        const String &modulePath = _window_modules[entry._hWnd];

        // request module path for new windows (We will get an asynchronous answer by a WM_COPYDATA message.)
        if (!modulePath.empty())
            entry._modulePath = modulePath;
#ifdef USE_NOTIFYHOOK
        else
            _hook.GetModulePath(entry._hWnd, _hwnd);
#endif
    }

    for (NotifyIconCfgList::const_iterator it = _cfg.begin(); it != _cfg.end(); ++it) {
        const NotifyIconConfig &cfg = *it;

        if (cfg.match(entry)) {
            entry._mode = cfg._mode;
            return true;
        }
    }

    return false;
}

#endif


String string_from_mode(NOTIFYICONMODE mode)
{
    switch (mode) {
    case NIM_SHOW:
        return ResString(IDS_NOTIFY_SHOW);

    case NIM_HIDE:
        return ResString(IDS_NOTIFY_HIDE);

    default:  //case NIM_AUTO
        return ResString(IDS_NOTIFY_AUTOHIDE);
    }
}


TrayNotifyDlg::TrayNotifyDlg(HWND hwnd)
    :  super(hwnd),
       _tree_ctrl(GetDlgItem(hwnd, IDC_NOTIFY_ICONS)),
       _himl(ImageList_Create(GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), ILC_COLOR24, 3, 0)),
       _pNotifyArea(static_cast<NotifyArea *>(Window::get_window((HWND)SendMessage(g_Globals._hwndDesktopBar, PM_GET_NOTIFYAREA, 0, 0))))
{
    _selectedItem = 0;

    if (_pNotifyArea) {
        // save original icon states and configuration data
        for (NotifyIconMap::const_iterator it = _pNotifyArea->_icon_map.begin(); it != _pNotifyArea->_icon_map.end(); ++it)
            _icon_states_org[it->first] = IconStatePair(it->second._mode, it->second._dwState);

        _cfg_org = _pNotifyArea->_cfg;
        _show_hidden_org = _pNotifyArea->_show_hidden;
    }

    SetWindowIcon(hwnd, IDI_WINXSHELL);

    _haccel = LoadAccelerators(g_Globals._hInstance, MAKEINTRESOURCE(IDA_TRAYNOTIFY));

    {
        WindowCanvas canvas(_hwnd);
        HBRUSH hbkgnd = GetStockBrush(WHITE_BRUSH);

        ImageList_AddAlphaIcon(_himl, SmallIcon(IDI_DOT), hbkgnd, canvas);
        ImageList_AddAlphaIcon(_himl, SmallIcon(IDI_DOT_TRANS), hbkgnd, canvas);
        ImageList_AddAlphaIcon(_himl, SmallIcon(IDI_DOT_RED), hbkgnd, canvas);
    }

    (void)TreeView_SetImageList(_tree_ctrl, _himl, TVSIL_NORMAL);

    _resize_mgr.Add(IDC_NOTIFY_ICONS,   RESIZE);
    _resize_mgr.Add(IDC_LABEL1,         MOVE_Y);
    _resize_mgr.Add(IDC_NOTIFY_TOOLTIP, RESIZE_X | MOVE_Y);
    _resize_mgr.Add(IDC_LABEL2,         MOVE_Y);
    _resize_mgr.Add(IDC_NOTIFY_TITLE,   RESIZE_X | MOVE_Y);
    _resize_mgr.Add(IDC_LABEL3,         MOVE_Y);
    _resize_mgr.Add(IDC_NOTIFY_MODULE,  RESIZE_X | MOVE_Y);

    _resize_mgr.Add(IDC_LABEL4,         MOVE_Y);
    _resize_mgr.Add(IDC_NOTIFY_SHOW,    MOVE_Y);
    _resize_mgr.Add(IDC_NOTIFY_HIDE,    MOVE_Y);
    _resize_mgr.Add(IDC_NOTIFY_AUTOHIDE, MOVE_Y);

    _resize_mgr.Add(IDC_PICTURE,        MOVE);
    _resize_mgr.Add(ID_SHOW_HIDDEN_ICONS, MOVE_Y);

    _resize_mgr.Add(IDC_LABEL6,         MOVE_Y);
    _resize_mgr.Add(IDC_LAST_CHANGE,    MOVE_Y);

    _resize_mgr.Add(IDOK,               MOVE);
    _resize_mgr.Add(IDCANCEL,           MOVE);

    _resize_mgr.Resize(+150, +200);

    Refresh();

    SetTimer(_hwnd, 0, 3000, NULL);
    register_pretranslate(hwnd);
}

TrayNotifyDlg::~TrayNotifyDlg()
{
    KillTimer(_hwnd, 0);
    unregister_pretranslate(_hwnd);
    ImageList_Destroy(_himl);
}

void TrayNotifyDlg::Refresh()
{
    ///@todo refresh incrementally

    HiddenWindow hide(_tree_ctrl);

    TreeView_DeleteAllItems(_tree_ctrl);

    TV_INSERTSTRUCT tvi;

    tvi.hParent = 0;
    tvi.hInsertAfter = TVI_LAST;

    TV_ITEM &tv = tvi.item;
    tv.mask = TVIF_TEXT | TVIF_IMAGE | TVIF_SELECTEDIMAGE;

    ResString str_cur(IDS_ITEMS_CUR);
    tv.pszText = str_cur.str();
    tv.iSelectedImage = tv.iImage = 0;  // IDI_DOT
    _hitemCurrent = TreeView_InsertItem(_tree_ctrl, &tvi);

    ResString str_conf(IDS_ITEMS_CONFIGURED);
    tv.pszText = str_conf.str();
    tv.iSelectedImage = tv.iImage = 2;  // IDI_DOT_RED
    _hitemConfig = TreeView_InsertItem(_tree_ctrl, &tvi);

    tvi.hParent = _hitemCurrent;

    ResString str_visible(IDS_ITEMS_VISIBLE);
    tv.pszText = str_visible.str();
    tv.iSelectedImage = tv.iImage = 0;  // IDI_DOT
    _hitemCurrent_visible = TreeView_InsertItem(_tree_ctrl, &tvi);

    ResString str_hidden(IDS_ITEMS_HIDDEN);
    tv.pszText = str_hidden.str();
    tv.iSelectedImage = tv.iImage = 1;  // IDI_DOT_TRANS
    _hitemCurrent_hidden = TreeView_InsertItem(_tree_ctrl, &tvi);

    if (_pNotifyArea) {
        _info.clear();

        tv.mask |= TVIF_PARAM;

        WindowCanvas canvas(_hwnd);

        // insert current (visible and hidden) items
        for (NotifyIconMap::const_iterator it = _pNotifyArea->_icon_map.begin(); it != _pNotifyArea->_icon_map.end(); ++it) {
            const NotifyInfo &entry = it->second;

            InsertItem(entry._dwState & NIS_HIDDEN ? _hitemCurrent_hidden : _hitemCurrent_visible, TVI_LAST, entry, canvas);
        }

        // insert configured items in tree view
        const NotifyIconCfgList &cfg = _pNotifyArea->_cfg;
        for (NotifyIconCfgList::const_iterator it = cfg.begin(); it != cfg.end(); ++it) {
            const NotifyIconConfig &cfg_entry = *it;

            // v0.7.13: the module's own icon by direct resource
            // read (MicpeAppIcon, cached + pixel-checked), never
            // ExtractIconEx / SHGetFileInfo.
            HICON hicon = cfg_entry._modulePath.empty()
                              ? NULL
                              : MicpeAppIcon(cfg_entry._modulePath, 16);

            InsertItem(_hitemConfig, TVI_SORT, cfg_entry, canvas, hicon, cfg_entry._mode);

            if (hicon)
                DestroyIcon(hicon);
        }

        CheckDlgButton(_hwnd, ID_SHOW_HIDDEN_ICONS, _pNotifyArea->_show_hidden ? BST_CHECKED : BST_UNCHECKED);
    }

    TreeView_Expand(_tree_ctrl, _hitemCurrent_visible, TVE_EXPAND);
    TreeView_Expand(_tree_ctrl, _hitemCurrent_hidden, TVE_EXPAND);
    TreeView_Expand(_tree_ctrl, _hitemCurrent, TVE_EXPAND);
    TreeView_Expand(_tree_ctrl, _hitemConfig, TVE_EXPAND);

    TreeView_EnsureVisible(_tree_ctrl, _hitemCurrent_visible);
}

void TrayNotifyDlg::InsertItem(HTREEITEM hparent, HTREEITEM after, const NotifyInfo &entry, HDC hdc)
{
    InsertItem(hparent, after, entry, hdc, entry._hIcon, entry._mode);
}

void TrayNotifyDlg::InsertItem(HTREEITEM hparent, HTREEITEM after, const NotifyIconDlgInfo &entry,
                               HDC hdc, HICON hicon, NOTIFYICONMODE mode)
{
    UINT32 idx = (UINT32)_info.size() + 1;
    _info[idx] = entry;

    String mode_str = string_from_mode(mode);

    switch (mode) {
    case NIM_SHOW:    mode_str = ResString(IDS_NOTIFY_SHOW);      break;
    case NIM_HIDE:    mode_str = ResString(IDS_NOTIFY_HIDE);      break;
    case NIM_AUTO:    mode_str = ResString(IDS_NOTIFY_AUTOHIDE);
    }

    FmtString txt(TEXT("%s  -  %s  [%s]"), entry._tipText.c_str(), entry._windowTitle.c_str(), mode_str.c_str());

    TV_INSERTSTRUCT tvi;

    tvi.hParent = hparent;
    tvi.hInsertAfter = after;

    TV_ITEM &tv = tvi.item;
    tv.mask = TVIF_TEXT | TVIF_IMAGE | TVIF_SELECTEDIMAGE | TVIF_PARAM;

    tv.lParam = (LPARAM)idx;
    tv.pszText = txt.str();
    tv.iSelectedImage = tv.iImage = ImageList_AddAlphaIcon(_himl, hicon, GetStockBrush(WHITE_BRUSH), hdc);
    (void)TreeView_InsertItem(_tree_ctrl, &tvi);
}

LRESULT TrayNotifyDlg::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    switch (nmsg) {
    case PM_TRANSLATE_MSG: {
        MSG *pmsg = (MSG *) lparam;

        if (TranslateAccelerator(_hwnd, _haccel, pmsg))
            return TRUE;

        return FALSE;
    }

    case WM_TIMER:
        Refresh();
        break;

    default:
        return super::WndProc(nmsg, wparam, lparam);
    }

    return 0;
}

int TrayNotifyDlg::Command(int id, int code)
{
    if (code == BN_CLICKED) {
        switch (id) {
        case ID_REFRESH:
            Refresh();
            break;

        case IDC_NOTIFY_SHOW:
            SetIconMode(NIM_SHOW);
            break;

        case IDC_NOTIFY_HIDE:
            SetIconMode(NIM_HIDE);
            break;

        case IDC_NOTIFY_AUTOHIDE:
            SetIconMode(NIM_AUTO);
            break;

        case ID_SHOW_HIDDEN_ICONS:
            if (_pNotifyArea)
                SendMessage(*_pNotifyArea, WM_COMMAND, MAKEWPARAM(id, code), 0);
            break;

        case IDOK:
            EndDialog(_hwnd, id);
            break;

        case IDCANCEL:
            // rollback changes
            if (_pNotifyArea) {
                // restore original icon states and configuration data
                _pNotifyArea->_cfg = _cfg_org;
                _pNotifyArea->_show_hidden = _show_hidden_org;

                for (IconStateMap::const_iterator it = _icon_states_org.begin(); it != _icon_states_org.end(); ++it) {
                    NotifyInfo &info = _pNotifyArea->_icon_map[it->first];

                    info._mode = it->second.first;
                    info._dwState = it->second.second;
                }

                SendMessage(*_pNotifyArea, PM_REFRESH, 0, 0);
            }

            EndDialog(_hwnd, id);
            break;
        }

        return 0;
    }

    return 1;
}

int TrayNotifyDlg::Notify(int id, NMHDR *pnmh)
{
    switch (pnmh->code) {
    case TVN_SELCHANGED: {
        NMTREEVIEW *pnmtv = (NMTREEVIEW *)pnmh;
        INT32 idx = (INT32)pnmtv->itemNew.lParam;

        if (idx) {
            RefreshProperties(_info[idx]);
            _selectedItem = pnmtv->itemNew.hItem;
        } else {
            /*
            SetDlgItemText(_hwnd, IDC_NOTIFY_TOOLTIP, NULL);
            SetDlgItemText(_hwnd, IDC_NOTIFY_TITLE, NULL);
            SetDlgItemText(_hwnd, IDC_NOTIFY_MODULE, NULL);
            */
            CheckRadioButton(_hwnd, IDC_NOTIFY_SHOW, IDC_NOTIFY_AUTOHIDE, 0);
        }
        break;
    }
    }

    return 0;
}

void TrayNotifyDlg::RefreshProperties(const NotifyIconDlgInfo &entry)
{
    SetDlgItemText(_hwnd, IDC_NOTIFY_TOOLTIP, entry._tipText);
    SetDlgItemText(_hwnd, IDC_NOTIFY_TITLE, entry._windowTitle);
    SetDlgItemText(_hwnd, IDC_NOTIFY_MODULE, entry._modulePath);

    CheckRadioButton(_hwnd, IDC_NOTIFY_SHOW, IDC_NOTIFY_AUTOHIDE, IDC_NOTIFY_SHOW + entry._mode);

    String change_str;
    if (entry._lastChange)
        change_str.printf(TEXT("before %d s"), (GetTickCount() - entry._lastChange + 500) / 1000);
    SetDlgItemText(_hwnd, IDC_LAST_CHANGE, change_str);

    HICON hicon = 0; //get_window_icon_big(entry._hWnd, false);

    // If we could not find an icon associated with the owner
    // window, load the owning module's own icon by direct
    // resource read (v0.7.13: MicpeAppIcon replaces ExtractIcon
    // / SHGetFileInfo here).
    if (!hicon && !entry._modulePath.empty())
        hicon = MicpeAppIcon(entry._modulePath, 32);

    if (hicon) {
        SendMessage(GetDlgItem(_hwnd, IDC_PICTURE), STM_SETICON, (LPARAM)hicon, 0);
        DestroyIcon(hicon);
    } else
        SendMessage(GetDlgItem(_hwnd, IDC_PICTURE), STM_SETICON, 0, 0);
}

void TrayNotifyDlg::SetIconMode(NOTIFYICONMODE mode)
{
    UINT32 idx = (UINT32)TreeView_GetItemData(_tree_ctrl, _selectedItem);

    if (!idx)
        return;

    NotifyIconConfig &entry = _info[idx];

    if (entry._mode != mode) {
        entry._mode = mode;

        // trigger refresh in notify area and this dialog
        if (_pNotifyArea)
            SendMessage(*_pNotifyArea, PM_REFRESH, 0, 0);
    }

    if (_pNotifyArea) {
        bool found = false;

        NotifyIconCfgList &cfg = _pNotifyArea->_cfg;
        for (NotifyIconCfgList::iterator it = cfg.begin(); it != cfg.end(); ++it) {
            NotifyIconConfig &cfg_entry = *it;

            if (cfg_entry.match(entry)) {
                cfg_entry._mode = mode;
                ++found;
                break;
            }
        }

        if (!found) {
            // insert new configuration entry
            NotifyIconConfig cfg_entry = entry;

            cfg_entry._mode = mode;

            _pNotifyArea->_cfg.push_back(cfg_entry);
        }
    }

    Refresh();
    ///@todo select treeview item at new position in tree view -> refresh HTREEITEM in _selectedItem
}


ClockWindow::ClockWindow(HWND hwnd)
    :  super(hwnd),
       _tooltip(hwnd)
{
    *_time = TEXT('\0');
    _hover = false;
    _tracking = false;
    FormatTime();

    _tooltip.add(_hwnd, _hwnd);

    // Defect #3: the clock timer lives on the clock window itself,
    // not on the parent NotifyArea.
    SetTimer(_hwnd, 1, 1000, NULL);
}

ClockWindow::~ClockWindow()
{
    KillTimer(_hwnd, 1);
}

HWND ClockWindow::Create(HWND hwndParent)
{
    static BtnWindowClass wcClock(CLASSNAME_CLOCKWINDOW, CS_DBLCLKS);
    wcClock.hbrBackground = TASKBAR_BRUSH();
    ClientRect clnt(hwndParent);

    WindowCanvas canvas(hwndParent);
    FontSelection font(canvas, GetStockFont(DEFAULT_GUI_FONT));

    RECT rect = {0, 0, 0, 0};
    TCHAR buffer[32];
    // Arbitrary high time so that the created clock window is big enough
    SYSTEMTIME st = { 1601, 1, 0, 1, 23, 59, 59, 999 };

    if (!GetTimeFormat(LOCALE_USER_DEFAULT, TIME_NOSECONDS, &st, NULL, buffer, sizeof(buffer) / sizeof(TCHAR)))
        _tcscpy(buffer, TEXT("00:00\r\n2015/08/15"));
    else {
        _tcscat(buffer, TEXT("\r\n2015/08/15"));
    }

    // Calculate the rectangle needed to draw the time (without actually drawing it)
    DrawText(canvas, buffer, -1, &rect, DT_NOPREFIX | DT_CALCRECT);
    int clockwindowWidth = rect.right - rect.left + 20;

    return Window::Create(WINDOW_CREATOR(ClockWindow), 0,
                          wcClock, NULL, WS_CHILD | WS_VISIBLE,
                          clnt.right - clockwindowWidth, clnt.top + 1, clockwindowWidth, clnt.bottom - 2, hwndParent);
}

LRESULT ClockWindow::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    switch (nmsg) {
    case WM_PAINT:
        Paint();
        break;

    case WM_TIMER:
        TimerTick();
        break;

    case WM_MOUSEMOVE:
        if (!_hover) {
            _hover = true;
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
        break;

    case WM_MOUSELEAVE:
        _tracking = false;
        _hover = false;
        InvalidateRect(_hwnd, NULL, FALSE);
        break;

    case WM_LBUTTONUP:
        // MICPE-Shell: clicking the tray clock opens the quick-settings
        // panel (the upstream timedate.cpl double-click is gone; PE has
        // no control-panel applet to show).
        MicpeLaunchPanels(_hwnd, TEXT("--quick"));
        break;

    default:
        return super::WndProc(nmsg, wparam, lparam);
    }

    return 0;
}

int ClockWindow::Notify(int id, NMHDR *pnmh)
{
    if (pnmh->code == TTN_GETDISPINFO) {
        LPNMTTDISPINFO pdi = (LPNMTTDISPINFO)pnmh;

        SYSTEMTIME systime;
        TCHAR buffer[64];

        GetLocalTime(&systime);

        if (GetDateFormat(LOCALE_USER_DEFAULT, DATE_LONGDATE, &systime, NULL, buffer, 64))
            _tcscpy(pdi->szText, buffer);
        else
            pdi->szText[0] = '\0';
    }

    return 0;
}

void ClockWindow::TimerTick()
{
    if (FormatTime())
        InvalidateRect(_hwnd, NULL, TRUE);  // refresh displayed time
}

bool ClockWindow::FormatTime()
{
    TCHAR buffer[64] = TEXT("");
    TCHAR time_buff[16];
    TCHAR date_buffer[64];

    if (!(GetTimeFormat(LOCALE_USER_DEFAULT, TIME_NOSECONDS, NULL, NULL,
                        time_buff, sizeof(time_buff) / sizeof(TCHAR)))) return false;

    _tcscat(buffer, time_buff);

    if (!(GetDateFormat(LOCALE_USER_DEFAULT, DATE_SHORTDATE, NULL, NULL,
                        date_buffer, sizeof(date_buffer) / sizeof(TCHAR)))) return false;

    _tcscat(buffer, TEXT("\r\n"));
    _tcscat(buffer, date_buffer);

    if (_tcscmp(buffer, _time)) {
        _tcscpy(_time, buffer);
        return true;    // The text to display has changed.
    }
    return false; //no change
}

void ClockWindow::Paint()
{
    static bool inited = false;
    static RECT rc;

    PaintCanvas canvas(_hwnd);

    FillRect(canvas, &canvas.rcPaint, TASKBAR_BRUSH());

    if (_hover && MicpeTaskbarWin11()) {
        ClientRect crc(_hwnd);
        RECT face = crc;
        InflateRect(&face, -DPI_SX(2), -DPI_SY(4));
        int radius = DPI_SX(THEME_RADIUS());
        if (radius < 2) radius = 2;
        MicpeDrawRoundFill(canvas, face, MicpeTaskbarHoverColor(), radius);
    }

    BkMode bkmode(canvas, TRANSPARENT);
    FontSelection font(canvas, GetStockFont(DEFAULT_GUI_FONT));
    SetTextColor(canvas, CLOCK_TEXT_COLOR());
    if (!inited) {
        inited = true;
        rc = ClientRect(_hwnd);
        RECT rc_text = { 0, 0 };
        DrawText(canvas, _time, -1, &rc_text, DT_CENTER | DT_NOPREFIX | DT_CALCRECT);
        rc_text.right = DPI_SX(rc_text.right);
        rc_text.bottom = DPI_SY(rc_text.bottom);
        rc.top += (rc.bottom - rc_text.bottom) / 2;
    }

    DrawText(canvas, _time, -1, &rc, DT_CENTER | DT_NOPREFIX);
}

// ===========================================================================
// MICPE-Shell v0.7.0: Win11 tray visual layer.
//
// The tray protocol stays in NotifyArea::ProcessTrayNotification
// (core SHELLTRAYDATA handling, defect #1); this layer only splits
// icons into visible/overflow, paints them, forwards clicks through
// the same TrayNotifyMessage path and records each icon's real
// screen rectangle for GetRect. Tray width is computed from real
// icon counts (defect #2).
// ===========================================================================

#define MICPE_TRAY_CELL DPI_SX(32)
#define MICPE_TRAY_ICON DPI_SX(20)
#define MICPE_TRAY_PAD  DPI_SX(4)

NotifyInfo *NotifyArea::FindInfo(const NotifyIconIndex &key)
{
    NotifyIconMap::iterator it = _icon_map.find(key);
    if (it == _icon_map.end())
        return NULL;
    return &it->second;
}

void NotifyArea::ApplyWin11Config()
{
    _win11 = MicpeTaskbarWin11();
    int maxVisible = JCFG2_DEF("JS_TASKBAR", "tray_max_visible", 8).ToInt();
    if (maxVisible < 1)
        maxVisible = 1;
    if (maxVisible > 32)
        maxVisible = 32;
    _maxVisible = maxVisible;
    _clockWidthWin11 = _clock_width;

    if (!_win11) {
        CloseOverflow();
        // Classic paint re-records rectangles below; drop stale
        // Win11 rectangles so GetRect never answers with old geometry.
        _iconRects.clear();
        _hasChevron = false;
        for (NotifyIconMap::iterator it = _icon_map.begin(); it != _icon_map.end(); ++it) {
            it->second._hasRect = false;
            it->second._inOverflow = false;
        }
    }

    UpdateIcons();
    InvalidateRect(_hwnd, NULL, TRUE);
}

void NotifyArea::Win11Layout()
{
    _visibleKeys.clear();
    _overflowKeys.clear();
    _iconRects.clear();
    _hasChevron = false;
    _chevronRect.left = _chevronRect.top = _chevronRect.right = _chevronRect.bottom = 0;

    // Display order follows the core insertion index (_idx).
    vector<pair<NotifyIconIndex, NotifyInfo *> > all;
    for (NotifyIconMap::iterator it = _icon_map.begin(); it != _icon_map.end(); ++it)
        all.push_back(make_pair(it->first, &it->second));
    for (size_t i = 1; i < all.size(); ++i) {
        pair<NotifyIconIndex, NotifyInfo *> tmp = all[i];
        size_t j = i;
        while (j > 0 && all[j - 1].second->_idx > tmp.second->_idx) {
            all[j] = all[j - 1];
            --j;
        }
        all[j] = tmp;
    }

    int vis = 0;
    for (size_t i = 0; i < all.size(); ++i) {
        NotifyInfo *e = all[i].second;
        if (e->_suppressed) {
            e->_inOverflow = false;
            e->_hasRect = false;
            continue;
        }
        bool hidden = (e->_dwState & NIS_HIDDEN) != 0;
        if (!hidden && vis < _maxVisible) {
            _visibleKeys.push_back(all[i].first);
            e->_inOverflow = false;
            ++vis;
        } else {
            _overflowKeys.push_back(all[i].first);
            e->_inOverflow = true;
        }
    }
    _hasChevron = !_overflowKeys.empty();

    ClientRect rc(_hwnd);
    POINT origin = {0, 0};
    ClientToScreen(_hwnd, &origin);

    int cell = MICPE_TRAY_CELL;
    int cellH = rc.bottom - DPI_SY(8);
    if (cellH < 8)
        cellH = rc.bottom;
    int y = (rc.bottom - cellH) / 2;
    int x = MICPE_TRAY_PAD;

    if (_hasChevron) {
        SetRect(&_chevronRect, origin.x + x, origin.y + y,
                origin.x + x + cell, origin.y + y + cellH);
        x += cell;
    }
    for (size_t i = 0; i < _visibleKeys.size(); ++i) {
        RECT r;
        SetRect(&r, origin.x + x, origin.y + y,
                origin.x + x + cell, origin.y + y + cellH);
        _iconRects[_visibleKeys[i]] = r;
        NotifyInfo *e = FindInfo(_visibleKeys[i]);
        if (e) {
            e->_rectScreen = r;
            e->_hasRect = true;
        }
        x += cell;
    }

    // Tooltip areas follow the Win11 cells (id 0 = chevron).
    for (UINT id = 0; id < 64; ++id)
        _tooltip.remove(_hwnd, id);
    UINT tipId = 0;
    if (_hasChevron) {
        RECT cr = _chevronRect;
        OffsetRect(&cr, -origin.x, -origin.y);
        _tooltip.add(_hwnd, tipId++, cr);
    }
    for (size_t i = 0; i < _visibleKeys.size() && tipId < 64; ++i) {
        RECT cr = _iconRects[_visibleKeys[i]];
        OffsetRect(&cr, -origin.x, -origin.y);
        _tooltip.add(_hwnd, tipId++, cr);
    }

    if (_hoverCell >= (int)_visibleKeys.size())
        _hoverCell = -1;
}

int NotifyArea::Win11Width()
{
    int vis = 0;
    int over = 0;
    vector<pair<int, bool> > ordered;
    for (NotifyIconMap::iterator it = _icon_map.begin(); it != _icon_map.end(); ++it) {
        if (it->second._suppressed)
            continue;
        ordered.push_back(make_pair(it->second._idx, (it->second._dwState & NIS_HIDDEN) != 0));
    }
    for (size_t i = 1; i < ordered.size(); ++i) {
        pair<int, bool> tmp = ordered[i];
        size_t j = i;
        while (j > 0 && ordered[j - 1].first > tmp.first) {
            ordered[j] = ordered[j - 1];
            --j;
        }
        ordered[j] = tmp;
    }
    for (size_t i = 0; i < ordered.size(); ++i) {
        if (!ordered[i].second && vis < _maxVisible)
            ++vis;
        else
            ++over;
    }

    int w = MICPE_TRAY_PAD + vis * MICPE_TRAY_CELL + DPI_SX(4) + _clock_width;
    if (over > 0)
        w += MICPE_TRAY_CELL;
    return w;
}

int NotifyArea::Win11HitTest(const POINT &pt, bool *isChevron)
{
    if (isChevron)
        *isChevron = false;
    POINT origin = {0, 0};
    ClientToScreen(_hwnd, &origin);

    if (_hasChevron) {
        RECT cr = _chevronRect;
        OffsetRect(&cr, -origin.x, -origin.y);
        if (PtInRect(&cr, pt)) {
            if (isChevron)
                *isChevron = true;
            return -2;
        }
    }
    for (size_t i = 0; i < _visibleKeys.size(); ++i) {
        map<NotifyIconIndex, RECT>::iterator it = _iconRects.find(_visibleKeys[i]);
        if (it == _iconRects.end())
            continue;
        RECT cr = it->second;
        OffsetRect(&cr, -origin.x, -origin.y);
        if (PtInRect(&cr, pt))
            return (int)i;
    }
    return -1;
}

void NotifyArea::PaintWin11()
{
    BufferedPaintCanvas canvas(_hwnd);
    ClientRect rc(_hwnd);
    FillRect(canvas, &rc, TASKBAR_BRUSH());

    POINT origin = {0, 0};
    ClientToScreen(_hwnd, &origin);

    int radius = DPI_SX(THEME_RADIUS());
    if (radius < 2) radius = 2;
    if (radius > DPI_SX(12)) radius = DPI_SX(12);
    int iconSz = MICPE_TRAY_ICON;

    if (_hasChevron) {
        RECT cr = _chevronRect;
        OffsetRect(&cr, -origin.x, -origin.y);
        if (_hwndOverflow)
            MicpeDrawRoundFill(canvas, cr, MicpeTaskbarPressedColor(), radius);
        else if (_hoverCell == -2)
            MicpeDrawRoundFill(canvas, cr, MicpeTaskbarHoverColor(), radius);

        int cx = (cr.left + cr.right) / 2;
        int cy = (cr.top + cr.bottom) / 2;
        int hw = DPI_SX(5);
        int hh = DPI_SY(3);
        int penW = DPI_SX(2);
        if (penW < 1) penW = 1;
        HPEN pen = CreatePen(PS_SOLID, penW, TASKBAR_TEXTCOLOR());
        HGDIOBJ op = SelectObject(canvas, pen);
        if (_hwndOverflow) {
            MoveToEx(canvas, cx - hw, cy - hh, NULL);
            LineTo(canvas, cx, cy + hh);
            LineTo(canvas, cx + hw, cy - hh);
        } else {
            MoveToEx(canvas, cx - hw, cy + hh, NULL);
            LineTo(canvas, cx, cy - hh);
            LineTo(canvas, cx + hw, cy + hh);
        }
        SelectObject(canvas, op);
        DeleteObject(pen);
    }

    for (size_t i = 0; i < _visibleKeys.size(); ++i) {
        NotifyInfo *e = FindInfo(_visibleKeys[i]);
        map<NotifyIconIndex, RECT>::iterator rit = _iconRects.find(_visibleKeys[i]);
        if (!e || rit == _iconRects.end())
            continue;
        RECT cr = rit->second;
        OffsetRect(&cr, -origin.x, -origin.y);
        if (_hoverCell == (int)i)
            MicpeDrawRoundFill(canvas, cr, MicpeTaskbarHoverColor(), radius);
        int ix = cr.left + (cr.right - cr.left - iconSz) / 2;
        int iy = cr.top + (cr.bottom - cr.top - iconSz) / 2;
        // v0.7.11: blank/missing artwork resolves to the window
        // identity icon, then the built-in app icon — never a
        // blank cell (see MicpeTrayResolveIcon).
        HICON drawIcon = MicpeTrayResolveIcon(e, iconSz);
        if (drawIcon)
            MicpeDrawTrayIcon(canvas, ix, iy, drawIcon, iconSz);
    }
}

void NotifyArea::ForwardTrayMouse(const NotifyInfo &entry, UINT nmsg, POINT clientPt)
{
    if (!IsWindow(entry._hWnd)) {
        if (_icon_map.erase(entry))
            UpdateIcons();
        return;
    }

    DWORD pid;
    if (GetWindowThreadProcessId(entry._hWnd, &pid)) {
        static DynamicFct<BOOL (WINAPI *)(DWORD)> AllowSetForegroundWindow(TEXT("USER32"), "AllowSetForegroundWindow");
        if (AllowSetForegroundWindow)
            (*AllowSetForegroundWindow)(pid);
    }

    if (nmsg == WM_LBUTTONDOWN || nmsg == WM_MBUTTONDOWN ||
#ifdef WM_XBUTTONDOWN
        nmsg == WM_XBUTTONDOWN ||
#endif
        nmsg == WM_RBUTTONDOWN) {
        _icon_map[entry]._lastChange = GetTickCount();
    }

    if (nmsg == WM_LBUTTONUP) {
        TrayNotifyMessage(_hwnd, entry, NIN_SELECT, clientPt);
        TrayNotifyMessage(_hwnd, entry, WM_LBUTTONUP, clientPt);
    } else if (nmsg == WM_RBUTTONUP) {
        TrayNotifyMessage(_hwnd, entry, WM_RBUTTONUP, clientPt);
        TrayNotifyMessage(_hwnd, entry, WM_CONTEXTMENU, clientPt);
    } else {
        TrayNotifyMessage(_hwnd, entry, nmsg, clientPt);
    }
}

void NotifyArea::ToggleOverflow()
{
    if (_hwndOverflow) {
        CloseOverflow();
        return;
    }
    if (_overflowKeys.empty())
        return;
    _hwndOverflow = TrayOverflowWindow::Create(this, _overflowKeys, _chevronRect);
    InvalidateRect(_hwnd, NULL, FALSE);
}

void NotifyArea::CloseOverflow()
{
    if (_hwndOverflow && IsWindow(_hwndOverflow))
        DestroyWindow(_hwndOverflow);
    _hwndOverflow = 0;
    _overflowRects.clear();
    InvalidateRect(_hwnd, NULL, FALSE);
}

void NotifyArea::OnOverflowClosed()
{
    _hwndOverflow = 0;
    _overflowRects.clear();
    InvalidateRect(_hwnd, NULL, FALSE);
}

void NotifyArea::SetOverflowIconRect(const NotifyIconIndex &key, const RECT &screenRect)
{
    _overflowRects[key] = screenRect;
    NotifyInfo *e = FindInfo(key);
    if (e) {
        e->_rectScreen = screenRect;
        e->_hasRect = true;
    }
}

bool NotifyArea::GetTrayIconRect(HWND hWnd, UINT uID, const GUID *guid, bool hasGuid, RECT *outRect)
{
    if (!outRect)
        return false;

    NotifyInfo *found = NULL;
    static const GUID nullGuid = {0, 0, 0, {0, 0, 0, 0, 0, 0, 0, 0}};
    if (hasGuid && guid && !IsEqualGUID(*guid, nullGuid)) {
        for (NotifyIconMap::iterator it = _icon_map.begin(); it != _icon_map.end(); ++it) {
            if (it->second._hasGuid && IsEqualGUID(it->second._guid, *guid)) {
                found = &it->second;
                break;
            }
        }
    }
    if (!found) {
        for (NotifyIconMap::iterator it = _icon_map.begin(); it != _icon_map.end(); ++it) {
            if (it->first._hWnd == hWnd && it->first._uID == uID) {
                found = &it->second;
                break;
            }
        }
    }
    MicpeTaskbarLog(TEXT("GetRect hWnd=%p uID=%u guid=%d found=%d hasRect=%d overflow=%d"),
                    hWnd, uID, (int)hasGuid, (int)(found != NULL),
                    found ? (int)found->_hasRect : 0,
                    found ? (int)found->_inOverflow : 0);
    if (!found)
        return false;
    if (found->_suppressed)
        return false; // v0.7.11: duplicate of the status cluster

    if (found->_inOverflow) {
        // Overflow icons report their flyout rectangle while the
        // flyout is open, otherwise the chevron that reveals them.
        if (_hwndOverflow && found->_hasRect) {
            *outRect = found->_rectScreen;
            return true;
        }
        if (_hasChevron) {
            *outRect = _chevronRect;
            return true;
        }
        return false;
    }

    if (found->_hasRect) {
        *outRect = found->_rectScreen;
        return true;
    }
    if (_hasChevron) {
        // Hidden icon with no painted rectangle (classic style):
        // answer with the button that reveals it.
        *outRect = _chevronRect;
        return true;
    }
    return false;
}

struct MicpeTrayIdentCDS {
    DWORD cookie;
    DWORD notify_code;
    NOTIFYICONDATA nicon_data;
};

static bool MicpeNidGuid(NOTIFYICONDATA *pnid, GUID *guid)
{
    DWORD size = pnid->cbSize;
    if (IS_NID_ANSI_SIZE_X86(size)) {
        if (size == (DWORD)PF_NOTIFYICONDATAA_V1_SIZE)
            return false;
        *guid = ((X86_NOTIFYICONDATAA *)pnid)->guidItem;
    } else if (IS_NID_UNICODE_SIZE_X86(size)) {
        if (size == (DWORD)PF_NOTIFYICONDATAW_V1_SIZE)
            return false;
        *guid = ((X86_NOTIFYICONDATAW *)pnid)->guidItem;
    } else if (IS_NID_ANSI_SIZE_X64(size)) {
        if (size == (DWORD)(PF_NOTIFYICONDATAA_V1_SIZE + 16))
            return false;
        *guid = ((X64_NOTIFYICONDATAA *)pnid)->guidItem;
    } else if (IS_NID_UNICODE_SIZE_X64(size)) {
        if (size == (DWORD)(PF_NOTIFYICONDATAW_V1_SIZE + 16))
            return false;
        *guid = ((X64_NOTIFYICONDATAW *)pnid)->guidItem;
    } else {
        return false;
    }
    return true;
}

LRESULT NotifyArea::HandleIconIdent(COPYDATASTRUCT *pcds)
{
    // SH_TRAY_ICON_IDENT_DATA protocol (Shell_NotifyIconGetRect):
    // notify_code 2 asks for the icon size, other codes ask for the
    // icon origin. Both answers now come from the recorded real
    // rectangle; the old cursor+16x16 approximation is only the
    // not-found fallback.
    if (!pcds || !pcds->lpData || pcds->cbData < sizeof(DWORD) * 3)
        return 0;

    MicpeTrayIdentCDS *ptr = (MicpeTrayIdentCDS *)pcds->lpData;
    NOTIFYICONDATA *pnid = &ptr->nicon_data;
    MicpeTaskbarLog(TEXT("HandleIconIdent cbData=%lu code=%lu nidCbSize=%lu unicode=%d ansi=%d"),
                    (unsigned long)pcds->cbData, (unsigned long)ptr->notify_code,
                    (unsigned long)pnid->cbSize,
                    (int)IS_NID_UNICODE_SIZE(pnid->cbSize),
                    (int)IS_NID_ANSI_SIZE(pnid->cbSize));

    RECT rect;
    bool haveRect = false;
    if (IS_NID_UNICODE_SIZE(pnid->cbSize) || IS_NID_ANSI_SIZE(pnid->cbSize)) {
        NotifyIconIndex idx(pnid);
        GUID guid;
        bool hasGuid = MicpeNidGuid(pnid, &guid);
        haveRect = GetTrayIconRect(idx._hWnd, idx._uID, hasGuid ? &guid : NULL, hasGuid, &rect);
    } else {
        // Real shell32 sends a NOTIFYICONIDENTIFIER, not a full
        // NOTIFYICONDATA (CI run 187: cbData=40, ident cbSize=32).
        // Layouts: cbSize=32 -> hWnd+4, uID+12, guid+16 (packed);
        // cbSize=40 -> hWnd+8, uID+16, guid+24 (x64 aligned);
        // cbSize=28 -> hWnd+4, uID+8, guid+12 (x86).
        const BYTE *ident = (const BYTE *)pnid;
        DWORD identSize = pnid->cbSize;
        HWND idWnd = NULL;
        UINT idUid = 0;
        GUID guid;
        bool hasGuid = false;
        if (identSize == 32 && pcds->cbData >= 8 + 32) {
            // layout: cbSize, pad, hWnd(DWORD) @+8, uID @+12,
            // guid @+16 (CI run 190: 8-byte read at +8 gave
            // 0000002A000C0396 = uID 42 above the HWND)
            DWORD w32 = 0;
            memcpy(&w32, ident + 8, sizeof(DWORD));
            idWnd = (HWND)(UINT_PTR)w32;
            memcpy(&idUid, ident + 12, sizeof(UINT));
            memcpy(&guid, ident + 16, sizeof(GUID));
            hasGuid = true;
        } else if (identSize == 40 && pcds->cbData >= 8 + 40) {
            memcpy(&idWnd, ident + 8, sizeof(HWND));
            memcpy(&idUid, ident + 16, sizeof(UINT));
            memcpy(&guid, ident + 24, sizeof(GUID));
            hasGuid = true;
        } else if (identSize == 28 && pcds->cbData >= 8 + 28) {
            DWORD w32 = 0;
            memcpy(&w32, ident + 4, sizeof(DWORD));
            idWnd = (HWND)(UINT_PTR)w32;
            memcpy(&idUid, ident + 8, sizeof(UINT));
            memcpy(&guid, ident + 12, sizeof(GUID));
            hasGuid = true;
        }
        if (hasGuid) {
            GUID zeroGuid;
            memset(&zeroGuid, 0, sizeof(zeroGuid));
            if (IsEqualGUID(guid, zeroGuid))
                hasGuid = false;
            haveRect = GetTrayIconRect(idWnd, idUid, hasGuid ? &guid : NULL, hasGuid, &rect);
        }
    }

    if (ptr->notify_code == 2) {
        if (haveRect)
            return MAKELONG(rect.right - rect.left, rect.bottom - rect.top);
        return MAKELONG(16, 16);
    }

    if (haveRect)
        return MAKELONG(rect.left, rect.top);

    POINT cursorPos;
    GetCursorPos(&cursorPos);
    return MAKELONG(cursorPos.x, cursorPos.y);
}

// ---------------------------------------------------------------------------
// TrayOverflowWindow: grid flyout for overflow/hidden tray icons.
// ---------------------------------------------------------------------------

TrayOverflowWindow::TrayOverflowWindow(HWND hwnd, NotifyArea *owner, const vector<NotifyIconIndex> &keys)
    :  super(hwnd), _owner(owner), _keys(keys), _hover(-1), _tracking(false)
{
}

TrayOverflowWindow::~TrayOverflowWindow()
{
    KillTimer(_hwnd, 1);
    if (_owner)
        _owner->OnOverflowClosed();
}

int TrayOverflowWindow::Cols() const
{
    int n = (int)_keys.size();
    return n < 4 ? (n > 0 ? n : 1) : 4;
}

RECT TrayOverflowWindow::CellRect(int idx) const
{
    int pad = DPI_SX(8);
    int cell = DPI_SX(40);
    int cols = Cols();
    int col = idx % cols;
    int row = idx / cols;
    RECT r;
    SetRect(&r, pad + col * cell, pad + row * cell,
            pad + (col + 1) * cell, pad + (row + 1) * cell);
    return r;
}

int TrayOverflowWindow::HitKey(const POINT &pt) const
{
    for (size_t i = 0; i < _keys.size(); ++i) {
        RECT r = CellRect((int)i);
        if (PtInRect(&r, pt))
            return (int)i;
    }
    return -1;
}

void TrayOverflowWindow::LayoutRects()
{
    if (!_owner)
        return;
    POINT origin = {0, 0};
    ClientToScreen(_hwnd, &origin);
    for (size_t i = 0; i < _keys.size(); ++i) {
        RECT r = CellRect((int)i);
        OffsetRect(&r, origin.x, origin.y);
        _owner->SetOverflowIconRect(_keys[i], r);
    }
}

HWND TrayOverflowWindow::Create(NotifyArea *owner, const vector<NotifyIconIndex> &keys, const RECT &anchorScreen)
{
    static WindowClass wcOverflow(TEXT("MicpeTrayOverflow"));
    wcOverflow.hbrBackground = TASKBAR_BRUSH();

    int cols = (int)keys.size() < 4 ? (int)keys.size() : 4;
    if (cols < 1)
        cols = 1;
    int rows = ((int)keys.size() + cols - 1) / cols;
    int pad = DPI_SX(8);
    int cell = DPI_SX(40);
    int w = pad * 2 + cols * cell;
    int h = pad * 2 + rows * cell;

    int sw = GetSystemMetrics(SM_CXSCREEN);
    int x = anchorScreen.right - w;
    if (x < 4) x = 4;
    if (x + w > sw - 4) x = sw - 4 - w;
    int y = anchorScreen.top - h - DPI_SY(6);
    if (y < 0)
        y = anchorScreen.bottom + DPI_SY(6);

    DWORD exStyle = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
    if (THEME_TRANSPARENCY())
        exStyle |= WS_EX_LAYERED;

    struct CreateInfo {
        NotifyArea *owner;
        const vector<NotifyIconIndex> *keys;
    };
    CreateInfo info;
    info.owner = owner;
    info.keys = &keys;

    struct Adapter {
        static Window *create(HWND hwnd, const void *p)
        {
            const CreateInfo *ci = (const CreateInfo *)p;
            return new TrayOverflowWindow(hwnd, ci->owner, *ci->keys);
        }
    };

    HWND hwnd = Window::Create((Window::CREATORFUNC_INFO)Adapter::create, &info,
                               exStyle, wcOverflow, TEXT(""),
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

    SetTimer(hwnd, 1, 5000, NULL);
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    SetFocus(hwnd);
    InvalidateRect(hwnd, NULL, TRUE);
    UpdateWindow(hwnd);   // first paint records overflow rectangles
    return hwnd;
}

void TrayOverflowWindow::Paint()
{
    BufferedPaintCanvas canvas(_hwnd);
    ClientRect rc(_hwnd);

    int radius = DPI_SX(THEME_RADIUS());
    if (radius < 2) radius = 2;
    MicpeDrawPopupSurface(canvas, rc, radius);

    int iconSz = MICPE_TRAY_ICON;
    for (size_t i = 0; i < _keys.size(); ++i) {
        RECT r = CellRect((int)i);
        if (_hover == (int)i)
            MicpeDrawRoundFill(canvas, r, MicpeTaskbarHoverColor(), radius);
        NotifyInfo *e = _owner ? _owner->FindInfo(_keys[i]) : NULL;
        // v0.7.11: same blank-cell guard as PaintWin11.
        HICON drawIcon = MicpeTrayResolveIcon(e, iconSz);
        if (drawIcon) {
            int ix = r.left + (r.right - r.left - iconSz) / 2;
            int iy = r.top + (r.bottom - r.top - iconSz) / 2;
            MicpeDrawTrayIcon(canvas, ix, iy, drawIcon, iconSz);
        }
    }

    LayoutRects();
}

LRESULT TrayOverflowWindow::WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    switch (nmsg) {
    case WM_PAINT:
        Paint();
        return 0;

    case WM_ERASEBKGND:
        return 1;

    case WM_TIMER:
        DestroyWindow(_hwnd);
        return 0;

    case WM_MOUSEMOVE: {
        POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
        int hit = HitKey(pt);
        if (hit != _hover) {
            _hover = hit;
            InvalidateRect(_hwnd, NULL, FALSE);
        }
        SetTimer(_hwnd, 1, 5000, NULL);   // 5s idle auto-hide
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

    case WM_LBUTTONUP:
    case WM_RBUTTONUP: {
        POINT pt = {GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
        int hit = HitKey(pt);
        NotifyArea *owner = _owner;
        NotifyInfo *entry = (owner && hit >= 0) ? owner->FindInfo(_keys[hit]) : NULL;
        POINT clientPt = pt;
        if (owner) {
            ClientToScreen(_hwnd, &clientPt);
            ScreenToClient((HWND)*owner, &clientPt);
        }
        if (nmsg == WM_RBUTTONUP) {
            // Close first so the app's context menu is not covered.
            DestroyWindow(_hwnd);
            if (owner && entry)
                owner->ForwardTrayMouse(*entry, nmsg, clientPt);
        } else {
            if (owner && entry)
                owner->ForwardTrayMouse(*entry, nmsg, clientPt);
            DestroyWindow(_hwnd);
        }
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
