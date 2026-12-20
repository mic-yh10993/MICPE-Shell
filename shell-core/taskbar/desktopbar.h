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
// Explorer and Desktop clone
//
// desktopbar.h
//
// Martin Fuchs, 22.08.2003
//


#include "../micpe/draw.h"   // MicpeBlendColor + anti-aliased round-rect helpers

#define CLASSNAME_EXPLORERBAR   TEXT("Shell_TrayWnd")
#define TITLE_EXPLORERBAR       TEXT("")    // use an empty window title, so windows taskmanager does not show the window in its application list

#define IDC_START               0x1000
#define IDC_LOGOFF              0x1001
#define IDC_SHUTDOWN            0x1002
#define IDC_LAUNCH              0x1003
#define IDC_START_HELP          0x1004
#define IDC_SEARCH_FILES        0x1005
#define IDC_SEARCH_COMPUTER     0x1006
#define IDC_SETTINGS            0x1007
#define IDC_ADMIN               0x1008
#define IDC_DOCUMENTS           0x1009
#define IDC_RECENT              0x100A
#define IDC_FAVORITES           0x100B
#define IDC_PROGRAMS            0x100C
#define IDC_EXPLORE             0x100D
#define IDC_NETWORK             0x100E
#define IDC_CONNECTIONS         0x100F
#define IDC_DRIVES              0x1010
#define IDC_CONTROL_PANEL       0x1011
#define IDC_SETTINGS_MENU       0x1012
#define IDC_PRINTERS            0x1013
#define IDC_PRINTERS_MENU       0x1014
#define IDC_BROWSE              0x1015
#define IDC_SEARCH_PROGRAM      0x1016
#define IDC_SEARCH              0x1017
#define IDC_TERMINATE           0x1018
#define IDC_RESTART             0x1019

#define IDC_WIN11_SEARCH        0x1020
#define IDC_WIN11_SHOWDESKTOP   0x1021
#define IDC_WIN11_STATUS        0x1022

#define IDC_FIRST_MENU          0x3000

// MICPE-Shell v0.7.0: Win11 taskbar visual layer shared helpers.
// Style/alignment come from JS_TASKBAR in MICPEShellthemes.mic; every
// surface color is derived from JS_THEME/JS_TASKBAR tokens (no
// hard-coded dark/light RGB values in the visual layer).
bool MicpeTaskbarWin11();          // JS_TASKBAR.style == "win11"
bool MicpeTaskbarCenter();         // JS_TASKBAR.alignment == "center"
bool MicpeTaskbarShowLabels();     // JS_TASKBAR.show_labels (default false: merged, icon only)
COLORREF MicpeTaskbarHoverColor();
COLORREF MicpeTaskbarPressedColor();
void MicpeTaskbarLog(LPCTSTR fmt, ...);   // OutputDebugString + %TEMP%\micpe-open.log
int MicpeTaskbarBtnSize();         // 40 at 96 dpi, DPI scaled
int MicpeTaskbarBtnGap();          // 4 at 96 dpi, DPI scaled
void MicpeDrawRoundFill(HDC hdc, const RECT &rc, COLORREF color, int radius);
// Shared surface of the small taskbar popups (task group list, tray
// overflow): flat fill one step off the taskbar colour plus an
// anti-aliased hairline border.
void MicpeDrawPopupSurface(HDC hdc, const RECT &rc, int radius);

// hotkeys
#define IDHK_EXPLORER 0
#define IDHK_RUN 1
#define IDHK_DESKTOP 2
#define IDHK_LOGOFF 3
#define IDHK_STARTMENU 4
#define IDHK_TASKMGR 5

/// desktop bar window, also known as "system tray"
struct DesktopBar : public
#ifdef __REACTOS__
    TrayIconControllerTemplate <
    OwnerDrawParent<Window> >
#else
    OwnerDrawParent<Window>
#endif
{
#ifdef __REACTOS__
    typedef TrayIconControllerTemplate <
    OwnerDrawParent<Window> > super;
#else
    typedef OwnerDrawParent<Window> super;
#endif

    DesktopBar(HWND hwnd);
    ~DesktopBar();

    static HWND Create();

    // After a config reload the taskbar brush object is recreated;
    // window classes still hold the deleted handle, so re-point every
    // class that used the old brush and refresh the rebar background.
    void RefreshTheme(HBRUSH oldBrush);

    // v0.7.0 Win11 visual layer: re-read style/alignment, toggle the
    // classic and Win11 child windows and relayout. Called from Init
    // and from RefreshTheme (MICPE_ShellReloadConfig path).
    void ApplyTaskbarStyle();
    bool IsWin11Style() const { return _win11; }
    bool IsStartMenuOpen() const;
    void SetStartButtonMenuOpen(bool open);

protected:
    RECT    _work_area_org;
    RECT    _work_area;
    int     _taskbar_pos;
    int     _deskbar_pos_y;
    LRESULT Init(LPCREATESTRUCT pcs);
    LRESULT WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam);
    int     Notify(int id, NMHDR *pnmh);
    int     Command(int id, int code);

    void    Resize(int cx, int cy);
    void    LayoutWin11(int cx, int cy);
    void    ControlResize(WPARAM wparam, LPARAM lparam);
    void    RegisterHotkeys(BOOL unreg = FALSE);
    void    ProcessHotKey(int id_hotkey);
    void    ShowOrHideStartMenu();
    LRESULT ProcessCopyData(COPYDATASTRUCT *pcd);

    WindowHandle _hwndTaskBar;
    WindowHandle _hwndNotify;
    WindowHandle _hwndQuickLaunch;
    WindowHandle _hwndrebar;
    /* Needed to make the StartButton pushed, if it's called by windowskey: SC_TASKLIST command */
    WindowHandle _hwndStartButton;

    // v0.7.0 Win11 visual layer children (visible only in win11 style;
    // the classic StartButton/QuickLaunch/Rebar stay for the fallback).
    bool    _win11;
    WindowHandle _hwndStartWin11;
    WindowHandle _hwndSearchWin11;
    WindowHandle _hwndShowDesktop;
    WindowHandle _hwndStatus;

    struct StartMenuRoot *_startMenuRoot;

    HBITMAP _hbmQuickLaunchBack;
#ifdef __REACTOS__
    TrayIcon    _trayIcon;

    void    AddTrayIcons();
    virtual void TrayClick(UINT id, int btn);
    virtual void TrayDblClick(UINT id, int btn);
#else
    const UINT WM_TASKBARCREATED;
#endif
};


/// v0.7.0 Win11 taskbar glyph button (start / search / show-desktop).
/// Self-drawn with GDI from the unified theme tokens; clicks are
/// reported to DesktopBar as WM_COMMAND (IDC_START / IDC_WIN11_SEARCH /
/// IDC_WIN11_SHOWDESKTOP) so hotkeys stay core-owned (no extra
/// RegisterHotKey surface).
struct Win11BarButton : public Window {
    typedef Window super;

    enum Kind { KIND_START = 0, KIND_SEARCH = 1, KIND_SHOWDESKTOP = 2 };

    Win11BarButton(HWND hwnd, int kind);
    static HWND Create(HWND hwndParent, int kind);

    void SetMenuOpen(bool open);

protected:
    int  _kind;
    bool _hover;
    bool _pressed;
    bool _menuOpen;
    bool _tracking;

    LRESULT WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam);
    void Paint();
    void TrackHover();
    void FireClick();
};

/// v0.7.8 Win11 system-status cluster (network / volume / battery),
/// the single click target left of the tray icons that opens the
/// quick-settings panel, like Windows 11. The glyphs are self-drawn
/// GDI shapes tinted with TASKBAR_TEXTCOLOR at paint time, so they
/// can never render blank and always contrast with the bar (the
/// system icon services in a PE hand back blank HICONs, which is
/// how a dead blank tray icon appeared). State (battery presence
/// and charge, master mute) is re-read on a 2 s timer. Clicks are
/// reported to DesktopBar as WM_COMMAND IDC_WIN11_STATUS.
struct Win11StatusCluster : public Window {
    typedef Window super;

    Win11StatusCluster(HWND hwnd);
    static HWND Create(HWND hwndParent);
    static int Width(); // current cluster width in device px

protected:
    bool _hover;
    bool _pressed;
    bool _tracking;
    bool _hasBattery;
    int  _batteryPct;
    bool _charging;
    bool _muted;

    LRESULT WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam);
    void Paint();
    void TrackHover();
    void RefreshState();
};

/// special "Start" button with one click activation
struct StartButton : public PictureButton {
    typedef PictureButton super;

    StartButton(HWND hwnd, UINT nid, COLORREF textcolor = -1, bool flat = false);

protected:
    LRESULT WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam);
};
