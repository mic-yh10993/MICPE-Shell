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
// Explorer and Desktop clone
//
// taskbar.h
//
// Martin Fuchs, 16.08.2003
//


//#include "shellhook.h"


#define CLASSNAME_TASKBAR       TEXT("MSTaskSwWClass")
#define TITLE_TASKBAR           TEXT("Running Applications")

#define IDC_FIRST_APP   0x2000

//#define TASKBAR_AT_TOP

#define TASKBUTTONWIDTH_MIN     DPI_SX(38)
#define TASKBUTTONWIDTH_MAX     DPI_SX(160)


#define IDW_TASKTOOLBAR 100


#define PM_GET_LAST_ACTIVE  (WM_APP+0x1D)
#define PM_GROUP_POPUP_CLOSED (WM_APP+0x27)


/// internal task bar button management entry
struct TaskBarEntry {
    TaskBarEntry();

    int     _id;    // ID for WM_COMMAND
    HBITMAP _hbmp;
    int     _bmp_idx;
    int     _used;
    int     _btn_idx;
    String  _title;
    BYTE    _fsState;

    // v0.7.0 Win11 visual layer: grouping identity + owned 24px icon
    // copy (classic toolbar bitmap path above stays untouched).
    String  _exePath;
    String  _className;
    DWORD   _pid;
    HICON   _hIcon;      // owned copy, or shared fallback when !_iconOwned
    bool    _iconOwned;
};

/// v0.7.0: one Win11 task button = one app group (same exe, else
/// same window class+process). Pinned apps without a running window
/// appear as groups with an empty window list.
struct Win11TaskGroup {
    String key;          // grouping key (lowercase exe path or class|pid)
    String exePath;      // resolved exe path ("" when unknown)
    String pinnedRaw;    // JS_TASKBAR.pinned entry backing this group
    String title;        // representative window title / app name
    vector<HWND> windows;
    bool pinned;
    bool active;
    HICON hIcon;
    bool iconOwned;
    RECT rect;           // client rect inside the TaskBar window

    Win11TaskGroup() : pinned(false), active(false), hIcon(0), iconOwned(false) {
        rect.left = rect.top = rect.right = rect.bottom = 0;
    }
};

/// map for managing the task bar buttons, mapped by application window handle
struct TaskBarMap : public map<HWND, TaskBarEntry> {
    ~TaskBarMap();

    iterator find_id(int id);
};


/// Taskbar window
struct TaskBar : public Window {
    typedef Window super;

    TaskBar(HWND hwnd);
    ~TaskBar();

    static HWND Create(HWND hwndParent);

protected:
    WindowHandle _htoolbar;
    TaskBarMap  _map;
    int         _next_id;
    WindowHandle _last_foreground_wnd;
    int         _last_btn_width;
    MINIMIZEDMETRICS _mmMetrics_org;

    const UINT WM_SHELLHOOK;

    LRESULT Init(LPCREATESTRUCT pcs);
    LRESULT WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam);
    int     Command(int id, int code);
    int     Notify(int id, NMHDR *pnmh);

    void    ActivateApp(TaskBarMap::iterator it, bool can_minimize = true, bool can_restore = true);
    void    ShowAppSystemMenu(TaskBarMap::iterator it);

    static BOOL CALLBACK EnumWndProc(HWND hwnd, LPARAM lparam);

    void    Refresh();
    void    ResizeButtons();

    // --- v0.7.0 Win11 visual layer (classic toolbar path above is
    // --- kept as the style=classic fallback) ---
    void    ApplyWin11Config();
    void    Win11Refresh();
    bool    IsWin11() const { return _win11; }

public:
    void    ActivateWindow(HWND hwnd);  // group popup activates through the owner

protected:
    static BOOL CALLBACK Win11EnumProc(HWND hwnd, LPARAM lparam);

    void    RebuildGroups();
    void    LoadPinned();
    void    SavePinned();
    String  ResolvePinnedExe(const String &raw) const;
    bool    IsPinnedExe(const String &exePath) const;
    void    TogglePin(int groupIdx);
    void    LaunchGroupApp(const Win11TaskGroup &group);
    int     LayoutWin11(int availWidth);
    void    PaintWin11();
    int     HitGroup(const POINT &pt) const;
    void    OnGroupClick(int groupIdx);
    void    OnGroupRightClick(int groupIdx, POINT screenPt);
    void    ShowGroupPopup(int groupIdx);
    void    CloseGroupPopup();
    void    SyncTooltips();

    bool    _win11;
    vector<Win11TaskGroup> _groups;
    vector<String> _pinnedRaw;   // JS_TASKBAR.pinned entries as stored
    vector<String> _pinnedExe;   // resolved exe paths (parallel)
    int     _hoverGroup;
    int     _pressGroup;
    bool    _tracking;
    int     _btnWidth;
    bool    _showTitles;
    HWND    _hwndGroupPopup;
    ToolTip _tooltip;
    String  _tipBuffer;
};

/// v0.7.0: window-picker popup for a multi-window task group.
/// DWM-off safe: lists window titles with icons (no thumbnail APIs).
struct Win11GroupPopup : public Window {
    typedef Window super;

    struct Item {
        HWND hwnd;
        String title;
        HICON hIcon;    // owned copy or shared fallback
        bool iconOwned;
        Item() : hwnd(0), hIcon(0), iconOwned(false) {}
    };

    Win11GroupPopup(HWND hwnd, TaskBar *owner, const vector<Item> &items);
    ~Win11GroupPopup();

    static HWND Create(TaskBar *owner, const vector<Item> &items, const RECT &anchorScreen);

protected:
    TaskBar *_owner;
    vector<Item> _items;
    int _hover;
    bool _tracking;

    LRESULT WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam);
    void Paint();
    int HitItem(const POINT &pt) const;
    RECT ItemRect(int idx) const;
};
