// SPDX-License-Identifier: GPL-3.0-or-later
// Win11-style context menu surface; see win11menu.h.

#include <precomp.h>
#include "win11menu.h"
#include "../jconfig/jcfg.h"
#pragma comment(lib, "msimg32.lib")
#include <vector>
#include <string>

#define MICPE_MENU_CLASS TEXT("MicpeContextMenu")

namespace {

struct MenuItem {
    UINT id = 0;
    String text;
    TCHAR access = 0;
    HMENU submenu = NULL;
    bool disabled = false;
    bool separator = false;
    bool checked = false;
    bool isDefault = false;
    HBITMAP bitmap = NULL;
    bool ownerDraw = false;
    ULONG_PTR itemData = 0;
    int glyph = 0;
    int height = 32; // logical px at 96 dpi
};

struct MenuState {
    std::vector<MenuItem> items;
    int hover = -1;
    int width = 0;
    int height = 0;
    HWND parent = NULL;
    HWND child = NULL;
    HWND root = NULL;
    HWND owner = NULL;
    HMENU hmenu = NULL;
    MicpeMenuIfsResolver resolver = NULL;
    void *ctx = NULL;
    UINT idFirst = 0;
    bool done = false;
    UINT result = 0;
    int submenuTimerItem = -1;
    HFONT font = NULL;
    HFONT fontBold = NULL;
    bool dark = false;
    COLORREF bg = 0, border = 0, hoverBg = 0, text = 0, textDim = 0, accent = 0;
};

int Sc(int v) {
    HDC dc = GetDC(NULL);
    int dpi = GetDeviceCaps(dc, LOGPIXELSX);
    ReleaseDC(NULL, dc);
    return (v * dpi + 48) / 96;
}

CtxMenuInterfaces *ResolveIfs(MenuState *s, HMENU hmenu) {
    if (s->resolver)
        return s->resolver(hmenu, s->ctx);
    return NULL;
}

bool ForwardMsg(MenuState *s, HMENU hmenu, UINT msg, WPARAM wp, LPARAM lp) {
    CtxMenuInterfaces *ifs = ResolveIfs(s, hmenu);
    if (!ifs)
        return false;
    return ifs->HandleMenuMsg(msg, wp, lp);
}

enum Glyph {
    GL_FILE, GL_FOLDER, GL_CUT, GL_COPY, GL_PASTE, GL_DELETE, GL_RENAME,
    GL_PROPS, GL_NEW, GL_REFRESH, GL_VIEW, GL_SORT, GL_BACK, GL_LINK,
    GL_DOC, GL_FWD, GL_CHECK, GL_CHEVRON
};

int VerbGlyph(LPCWSTR verb) {
    if (!verb || !*verb)
        return GL_FILE;
    if (!_wcsicmp(verb, L"open") || !_wcsicmp(verb, L"explore")) return GL_FOLDER;
    if (!_wcsicmp(verb, L"openwith") || !_wcsicmp(verb, L"openas")) return GL_VIEW;
    if (!_wcsicmp(verb, L"cut")) return GL_CUT;
    if (!_wcsicmp(verb, L"copy")) return GL_COPY;
    if (!_wcsicmp(verb, L"paste")) return GL_PASTE;
    if (!_wcsicmp(verb, L"delete")) return GL_DELETE;
    if (!_wcsicmp(verb, L"rename") || !_wcsicmp(verb, L"edit")) return GL_RENAME;
    if (!_wcsicmp(verb, L"properties") || !_wcsicmp(verb, L"runas")) return GL_PROPS;
    if (!_wcsicmp(verb, L"new")) return GL_NEW;
    if (!_wcsicmp(verb, L"refresh")) return GL_REFRESH;
    if (!_wcsicmp(verb, L"view") || !_wcsicmp(verb, L"viewmode")) return GL_VIEW;
    if (!_wcsicmp(verb, L"sort") || !_wcsicmp(verb, L"arrange") || !_wcsicmp(verb, L"groupby")) return GL_SORT;
    if (!_wcsicmp(verb, L"undo")) return GL_BACK;
    if (!_wcsicmp(verb, L"link") || !_wcsicmp(verb, L"createshortcut")) return GL_LINK;
    if (!_wcsicmp(verb, L"print")) return GL_DOC;
    if (!_wcsicmp(verb, L"sendto") || !_wcsicmp(verb, L"share")) return GL_FWD;
    return GL_FILE;
}

void DrawGlyph(HDC dc, int glyph, const RECT &rc, COLORREF color) {
    float u = (rc.right - rc.left) / 20.0f;
    float ox = (float)rc.left, oy = (float)rc.top;
    auto X = [&](float v) { return (int)(ox + v * u); };
    auto Y = [&](float v) { return (int)(oy + v * u); };
    HPEN pen = CreatePen(PS_SOLID, u > 0.9f ? 2 : 1, color);
    HBRUSH brush = CreateSolidBrush(color);
    HGDIOBJ op = SelectObject(dc, pen);
    HGDIOBJ ob = SelectObject(dc, brush);
    auto line = [&](float a, float b, float c, float d) {
        MoveToEx(dc, X(a), Y(b), NULL);
        LineTo(dc, X(c), Y(d));
    };
    auto rectO = [&](float a, float b, float c, float d) {
        HGDIOBJ nb = SelectObject(dc, GetStockObject(NULL_BRUSH));
        Rectangle(dc, X(a), Y(b), X(c), Y(d));
        SelectObject(dc, nb);
    };
    auto rectF = [&](float a, float b, float c, float d) {
        RECT r = { X(a), Y(b), X(c), Y(d) };
        FillRect(dc, &r, brush);
    };
    auto poly = [&](std::initializer_list<std::pair<float, float>> pts) {
        std::vector<POINT> p;
        for (auto &pr : pts)
            p.push_back({ X(pr.first), Y(pr.second) });
        Polygon(dc, p.data(), (int)p.size());
    };
    switch (glyph) {
    case GL_FOLDER:
        rectO(2, 6, 18, 16); line(2, 9, 18, 9); line(2, 6, 8, 6); line(8, 6, 10, 9);
        break;
    case GL_CUT:
        line(4, 4, 16, 16); line(16, 4, 4, 16);
        Ellipse(dc, X(2), Y(2), X(6), Y(6)); Ellipse(dc, X(2), Y(14), X(6), Y(18));
        break;
    case GL_COPY:
        rectO(6, 6, 17, 17); rectO(3, 3, 14, 14);
        break;
    case GL_PASTE:
        rectO(5, 4, 15, 17); rectF(8, 2, 12, 5);
        break;
    case GL_DELETE:
        rectO(5, 5, 15, 17); line(3, 5, 17, 5); line(8, 5, 8, 3); line(12, 5, 12, 3);
        line(8, 8, 8, 14); line(12, 8, 12, 14);
        break;
    case GL_RENAME:
        poly({ {13, 3}, {17, 7}, {8, 16}, {4, 17}, {5, 13} });
        break;
    case GL_PROPS:
        rectO(4, 4, 16, 16); line(4, 9, 16, 9); line(4, 13, 16, 13);
        break;
    case GL_NEW:
        line(10, 4, 10, 16); line(4, 10, 16, 10);
        break;
    case GL_REFRESH:
        Arc(dc, X(4), Y(4), X(16), Y(16), X(16), Y(8), X(8), Y(16));
        poly({ {16, 3}, {16, 8}, {11, 8} });
        break;
    case GL_VIEW:
        rectO(3, 3, 9, 9); rectO(11, 3, 17, 9); rectO(3, 11, 9, 17); rectO(11, 11, 17, 17);
        break;
    case GL_SORT:
        line(6, 4, 6, 16); poly({ {3, 13}, {9, 13}, {6, 17} });
        line(14, 16, 14, 4); poly({ {11, 7}, {17, 7}, {14, 3} });
        break;
    case GL_BACK:
        line(13, 4, 6, 10); line(6, 10, 13, 16); line(6, 10, 16, 10);
        break;
    case GL_LINK:
        rectO(3, 6, 12, 15); rectO(8, 3, 17, 12);
        break;
    case GL_DOC:
        rectO(5, 3, 15, 17); line(7, 8, 13, 8); line(7, 11, 13, 11); line(7, 14, 11, 14);
        break;
    case GL_FWD:
        line(7, 4, 14, 10); line(14, 10, 7, 16); line(4, 10, 14, 10);
        break;
    case GL_CHECK:
        line(4, 11, 8, 15); line(8, 15, 16, 5);
        break;
    case GL_CHEVRON:
        line(7, 4, 13, 10); line(13, 10, 7, 16);
        break;
    default:
        rectO(5, 3, 15, 17);
        break;
    }
    SelectObject(dc, ob);
    SelectObject(dc, op);
    DeleteObject(brush);
    DeleteObject(pen);
}

String StripAccess(const String &raw, TCHAR *accessOut) {
    String out;
    *accessOut = 0;
    for (size_t i = 0; i < raw.size(); ++i) {
        if (raw[i] == TEXT('&') && i + 1 < raw.size()) {
            if (raw[i + 1] == TEXT('&')) {
                out += TEXT('&');
                ++i;
            } else {
                if (!*accessOut)
                    *accessOut = (TCHAR)towlower(raw[i + 1]);
                out += raw[i + 1];
                ++i;
            }
        } else {
            out += raw[i];
        }
    }
    return out;
}

std::vector<MenuItem> Enumerate(HMENU hmenu, MenuState *proto) {
    std::vector<MenuItem> items;
    CtxMenuInterfaces *ifs = ResolveIfs(proto, hmenu);
    int count = GetMenuItemCount(hmenu);
    for (int i = 0; i < count; ++i) {
        MENUITEMINFO mii = { 0 };
        mii.cbSize = sizeof(mii);
        mii.fMask = MIIM_ID | MIIM_SUBMENU | MIIM_STATE | MIIM_FTYPE | MIIM_STRING | MIIM_BITMAP | MIIM_DATA;
        GetMenuItemInfo(hmenu, i, TRUE, &mii);
        std::vector<TCHAR> buf(mii.cch + 2, 0);
        mii.dwTypeData = buf.data();
        mii.cch = (UINT)buf.size();
        GetMenuItemInfo(hmenu, i, TRUE, &mii);
        MenuItem it;
        it.id = mii.wID;
        it.text = StripAccess(String(buf.data()), &it.access);
        it.submenu = mii.hSubMenu;
        it.disabled = (mii.fState & (MFS_DISABLED | MFS_GRAYED)) != 0;
        it.separator = (mii.fType & MFT_SEPARATOR) != 0;
        it.checked = (mii.fState & MFS_CHECKED) != 0;
        it.isDefault = (mii.fState & MFS_DEFAULT) != 0;
        it.bitmap = mii.hbmpItem;
        it.ownerDraw = (mii.fType & MFT_OWNERDRAW) != 0;
        it.itemData = mii.dwItemData;
        it.height = it.separator ? 9 : 32;
        if (!it.separator && ifs && ifs->_pctxmenu && it.id >= proto->idFirst &&
            it.id < proto->idFirst + 0x7000) {
            // only the shell's own id range: our verb ids (0x7001+)
            // must never reach GetCommandString (run 231: the entry
            // menu stalled before its window appeared)
            WCHAR verb[MAX_PATH] = { 0 };
            if (SUCCEEDED(ifs->_pctxmenu->GetCommandString(it.id - proto->idFirst, GCS_VERBW, NULL, (char *)verb, MAX_PATH)) && verb[0])
                it.glyph = VerbGlyph(verb);
            else if (SUCCEEDED(ifs->_pctxmenu->GetCommandString(it.id, GCS_VERBW, NULL, (char *)verb, MAX_PATH)) && verb[0])
                it.glyph = VerbGlyph(verb);
        }
        items.push_back(it);
    }
    return items;
}

void Measure(MenuState *s) {
    HDC dc = GetDC(NULL);
    HGDIOBJ of = SelectObject(dc, s->font);
    int w = Sc(220);
    for (size_t i = 0; i < s->items.size(); ++i) {
        MenuItem &it = s->items[i];
        if (it.separator)
            continue;
        if (it.ownerDraw) {
            MEASUREITEMSTRUCT mis = { 0 };
            mis.CtlType = ODT_MENU;
            mis.itemID = it.id;
            mis.itemData = it.itemData;
            mis.itemHeight = Sc(32);
            mis.itemWidth = Sc(180);
            if (ForwardMsg(s, s->hmenu, WM_MEASUREITEM, 0, (LPARAM)&mis)) {
                int h = (int)mis.itemHeight;
                it.height = (h < Sc(28) ? Sc(28) : (h > Sc(72) ? Sc(72) : h)) * 96 / (GetDeviceCaps(dc, LOGPIXELSX) ? GetDeviceCaps(dc, LOGPIXELSX) : 96);
                if (it.height < 28) it.height = 28;
                if (it.height > 72) it.height = 72;
                w = max(w, (int)mis.itemWidth + Sc(56));
                continue;
            }
        }
        SIZE sz = { 0 };
        GetTextExtentPoint32(dc, it.text.c_str(), (int)it.text.size(), &sz);
        w = max(w, (int)sz.cx + Sc(72));
    }
    SelectObject(dc, of);
    ReleaseDC(NULL, dc);
    s->width = min(w, Sc(460));
    int h = Sc(8);
    for (auto &it : s->items)
        h += Sc(it.height);
    s->height = h;
}

RECT ItemRect(MenuState *s, int idx) {
    int y = Sc(4);
    for (int i = 0; i < (int)s->items.size(); ++i) {
        int h = Sc(s->items[i].height);
        if (i == idx)
            return { 0, y, s->width, y + h };
        y += h;
    }
    return { 0, y, s->width, y };
}

int HitItem(MenuState *s, POINT pt) {
    int y = Sc(4);
    for (int i = 0; i < (int)s->items.size(); ++i) {
        int h = Sc(s->items[i].height);
        if (pt.y >= y && pt.y < y + h)
            return s->items[i].separator ? -1 : i;
        y += h;
    }
    return -1;
}

MenuState *StateOf(HWND hwnd) {
    return (MenuState *)GetWindowLongPtr(hwnd, GWLP_USERDATA);
}

void Paint(HWND hwnd, MenuState *s) {
    PAINTSTRUCT ps;
    HDC hdc = BeginPaint(hwnd, &ps);
    RECT rc;
    GetClientRect(hwnd, &rc);
    HDC mem = CreateCompatibleDC(hdc);
    HBITMAP bmp = CreateCompatibleBitmap(hdc, rc.right, rc.bottom);
    HGDIOBJ ob = SelectObject(mem, bmp);
    HBRUSH bg = CreateSolidBrush(s->bg);
    FillRect(mem, &rc, bg);
    DeleteObject(bg);
    int radius = THEME_RADIUS();
    if (radius < 4) radius = 4;
    HPEN pen = CreatePen(PS_SOLID, 1, s->border);
    HGDIOBJ op = SelectObject(mem, pen);
    HGDIOBJ nb = SelectObject(mem, GetStockObject(NULL_BRUSH));
    RoundRect(mem, rc.left, rc.top, rc.right - 1, rc.bottom - 1, Sc(radius * 2), Sc(radius * 2));
    SelectObject(mem, nb);
    SelectObject(mem, op);
    DeleteObject(pen);
    SetBkMode(mem, TRANSPARENT);
    for (int i = 0; i < (int)s->items.size(); ++i) {
        MenuItem &it = s->items[i];
        RECT r = ItemRect(s, i);
        if (it.separator) {
            int y = (r.top + r.bottom) / 2;
            HPEN p2 = CreatePen(PS_SOLID, 1, s->border);
            HGDIOBJ op2 = SelectObject(mem, p2);
            MoveToEx(mem, Sc(38), y, NULL);
            LineTo(mem, rc.right - Sc(12), y);
            SelectObject(mem, op2);
            DeleteObject(p2);
            continue;
        }
        if (i == s->hover && !it.disabled) {
            RECT hr = { Sc(4), r.top + 1, rc.right - Sc(4), r.bottom - 1 };
            HBRUSH hb = CreateSolidBrush(s->hoverBg);
            HGDIOBJ np = SelectObject(mem, GetStockObject(NULL_PEN));
            HGDIOBJ obb = SelectObject(mem, hb);
            RoundRect(mem, hr.left, hr.top, hr.right, hr.bottom, Sc(8), Sc(8));
            SelectObject(mem, obb);
            SelectObject(mem, np);
            DeleteObject(hb);
        }
        COLORREF fg = it.disabled ? s->textDim : s->text;
        if (it.ownerDraw) {
            DRAWITEMSTRUCT dis = { 0 };
            dis.CtlType = ODT_MENU;
            dis.itemID = it.id;
            dis.itemAction = ODA_DRAWENTIRE;
            dis.itemState = (i == s->hover) ? ODS_SELECTED : 0;
            dis.hwndItem = hwnd;
            dis.hDC = mem;
            dis.rcItem = r;
            dis.itemData = it.itemData;
            if (!ForwardMsg(s, s->hmenu, WM_DRAWITEM, 0, (LPARAM)&dis)) {
                HGDIOBJ of = SelectObject(mem, s->font);
                SetTextColor(mem, fg);
                RECT tr = r;
                tr.left = Sc(38);
                DrawText(mem, it.text.c_str(), -1, &tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
                SelectObject(mem, of);
            }
            continue;
        }
        RECT ir = { Sc(11), r.top + (r.bottom - r.top - Sc(16)) / 2, Sc(11) + Sc(16), r.top + (r.bottom - r.top - Sc(16)) / 2 + Sc(16) };
        BITMAP bi = { 0 };
        if (it.bitmap && it.bitmap != HBMMENU_CALLBACK && GetObject(it.bitmap, sizeof(bi), &bi) && bi.bmWidth > 0 && bi.bmHeight > 0) {
            HDC mdc = CreateCompatibleDC(mem);
            HGDIOBJ obm = SelectObject(mdc, it.bitmap);
            BLENDFUNCTION bf = { AC_SRC_OVER, 0, 255, AC_SRC_ALPHA };
            AlphaBlend(mem, ir.left, ir.top, ir.right - ir.left, ir.bottom - ir.top,
                       mdc, 0, 0, (int)bi.bmWidth, (int)bi.bmHeight, bf);
            SelectObject(mdc, obm);
            DeleteDC(mdc);
        } else if (it.checked) {
            DrawGlyph(mem, GL_CHECK, ir, s->accent);
        } else {
            DrawGlyph(mem, it.glyph, ir, fg);
        }
        HGDIOBJ of = SelectObject(mem, it.isDefault ? s->fontBold : s->font);
        SetTextColor(mem, fg);
        RECT tr = r;
        tr.left = Sc(38);
        tr.right -= Sc(28);
        DrawText(mem, it.text.c_str(), -1, &tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
        SelectObject(mem, of);
        if (it.submenu) {
            RECT cr = { rc.right - Sc(24), r.top + (r.bottom - r.top - Sc(14)) / 2, rc.right - Sc(10), r.top + (r.bottom - r.top - Sc(14)) / 2 + Sc(14) };
            DrawGlyph(mem, GL_CHEVRON, cr, fg);
        }
    }
    BitBlt(hdc, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
    SelectObject(mem, ob);
    DeleteObject(bmp);
    DeleteDC(mem);
    EndPaint(hwnd, &ps);
}

void CloseChain(MenuState *s, UINT result) {
    MenuState *root = StateOf(s->root);
    if (root) {
        root->done = true;
        root->result = result;
    }
}

HWND CreateMenuWindow(MenuState *s, int x, int y);

void DestroyMenuWin(HWND hwnd) {
    MenuState *s = StateOf(hwnd);
    if (s && s->child)
        DestroyMenuWin(s->child);
    DestroyWindow(hwnd);
}

void OpenSubmenu(HWND hwnd, MenuState *s, int idx) {
    if (idx < 0 || idx >= (int)s->items.size())
        return;
    MenuItem it = s->items[idx];
    if (!it.submenu || it.disabled)
        return;
    if (s->child) {
        DestroyMenuWin(s->child);
        s->child = NULL;
    }
    ForwardMsg(s, s->hmenu, WM_INITMENUPOPUP, (WPARAM)it.submenu, (LPARAM)idx);
    MenuState *child = new MenuState(*s);
    child->items = Enumerate(it.submenu, child);
    child->hover = -1;
    child->parent = hwnd;
    child->child = NULL;
    child->hmenu = it.submenu;
    child->done = false;
    child->result = 0;
    child->submenuTimerItem = -1;
    Measure(child);
    RECT wr;
    GetWindowRect(hwnd, &wr);
    RECT ir = ItemRect(s, idx);
    int x = wr.right - Sc(4);
    int y = wr.top + ir.top - Sc(4);
    int sw = GetSystemMetrics(SM_CXSCREEN);
    int sh = GetSystemMetrics(SM_CYSCREEN);
    if (x + child->width > sw)
        x = wr.left - child->width + Sc(4);
    if (y + child->height > sh)
        y = max(0, sh - child->height);
    HWND chwnd = CreateMenuWindow(child, x, y);
    if (chwnd) {
        s->child = chwnd;
        ShowWindow(chwnd, SW_SHOWNOACTIVATE);
        InvalidateRect(chwnd, NULL, TRUE);
    } else {
        delete child;
    }
}

void SelectItem(HWND hwnd, MenuState *s, int idx) {
    if (idx < 0 || idx >= (int)s->items.size())
        return;
    MenuItem it = s->items[idx];
    if (it.disabled || it.separator)
        return;
    if (it.submenu) {
        OpenSubmenu(hwnd, s, idx);
        return;
    }
    CloseChain(s, it.id);
}

void MoveHover(MenuState *s, int delta) {
    int n = (int)s->items.size();
    if (!n)
        return;
    int i = s->hover;
    for (int k = 0; k < n; ++k) {
        i = (i + delta) % n;
        if (i < 0) i += n;
        if (!s->items[i].separator && !s->items[i].disabled) {
            s->hover = i;
            return;
        }
    }
}

bool MicpeMenuPointInChain(HWND root, POINT pt) {
    HWND cur = root;
    while (cur) {
        RECT r;
        GetWindowRect(cur, &r);
        if (pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom)
            return true;
        MenuState *s = StateOf(cur);
        if (!s)
            break;
        cur = s->child;
    }
    return false;
}

MenuState *g_hookRoot = NULL;

LRESULT CALLBACK MenuMouseHook(int code, WPARAM wp, LPARAM lp) {
    if (code == HC_ACTION && g_hookRoot &&
        (wp == WM_LBUTTONDOWN || wp == WM_RBUTTONDOWN || wp == WM_MBUTTONDOWN)) {
        const MSLLHOOKSTRUCT *ms = (const MSLLHOOKSTRUCT *)lp;
        if (!MicpeMenuPointInChain(g_hookRoot->root, ms->pt)) {
            CloseChain(g_hookRoot, 0);
            return 1; // swallow the cancelling click, like TrackPopupMenu
        }
    }
    return CallNextHookEx(NULL, code, wp, lp);
}

LRESULT CALLBACK MenuProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    MenuState *s = StateOf(hwnd);
    if (!s)
        return DefWindowProc(hwnd, msg, wp, lp);
    switch (msg) {
    case WM_PAINT:
        Paint(hwnd, s);
        return 0;
    case WM_ERASEBKGND:
        return 1;
    case WM_MOUSEMOVE: {
        POINT pt = { (short)LOWORD(lp), (short)HIWORD(lp) };
        int idx = HitItem(s, pt);
        if (idx != s->hover) {
            s->hover = idx;
            InvalidateRect(hwnd, NULL, FALSE);
            if (idx >= 0 && s->items[idx].submenu) {
                s->submenuTimerItem = idx;
                SetTimer(hwnd, 1, 280, NULL);
            } else if (s->child) {
                s->submenuTimerItem = -2;
                SetTimer(hwnd, 1, 350, NULL);
            }
        }
        return 0;
    }
    case WM_TIMER:
        KillTimer(hwnd, 1);
        if (s->submenuTimerItem >= 0) {
            int idx = s->submenuTimerItem;
            s->submenuTimerItem = -1;
            OpenSubmenu(hwnd, s, idx);
        } else if (s->submenuTimerItem == -2) {
            s->submenuTimerItem = -1;
            if (s->child) {
                DestroyMenuWin(s->child);
                s->child = NULL;
            }
        }
        return 0;
    case WM_LBUTTONUP:
    case WM_RBUTTONUP: {
        POINT pt = { (short)LOWORD(lp), (short)HIWORD(lp) };
        int idx = HitItem(s, pt);
        if (idx >= 0)
            SelectItem(hwnd, s, idx);
        return 0;
    }
    case WM_LBUTTONDOWN:
    case WM_RBUTTONDOWN:
    case WM_MBUTTONDOWN:
        if (hwnd == s->root) {
            POINT pt = { (short)LOWORD(lp), (short)HIWORD(lp) };
            ClientToScreen(hwnd, &pt);
            if (!MicpeMenuPointInChain(s->root, pt))
                CloseChain(s, 0);
        }
        return 0;
    case WM_KEYDOWN:
        switch (wp) {
        case VK_ESCAPE:
            if (hwnd == s->root) {
                CloseChain(s, 0);
            } else {
                HWND parent = s->parent;
                DestroyMenuWin(hwnd);
                if (parent) {
                    MenuState *ps = StateOf(parent);
                    if (ps) ps->child = NULL;
                    SetFocus(parent);
                }
            }
            break;
        case VK_DOWN:
            MoveHover(s, 1);
            InvalidateRect(hwnd, NULL, FALSE);
            break;
        case VK_UP:
            MoveHover(s, -1);
            InvalidateRect(hwnd, NULL, FALSE);
            break;
        case VK_HOME:
            s->hover = -1;
            MoveHover(s, 1);
            InvalidateRect(hwnd, NULL, FALSE);
            break;
        case VK_END:
            s->hover = (int)s->items.size();
            MoveHover(s, -1);
            InvalidateRect(hwnd, NULL, FALSE);
            break;
        case VK_RETURN:
            SelectItem(hwnd, s, s->hover);
            break;
        case VK_RIGHT:
            if (s->hover >= 0 && s->items[s->hover].submenu) {
                OpenSubmenu(hwnd, s, s->hover);
                if (s->child) {
                    SetFocus(s->child);
                    MenuState *cs = StateOf(s->child);
                    if (cs) {
                        MoveHover(cs, 1);
                        InvalidateRect(s->child, NULL, FALSE);
                    }
                }
            }
            break;
        case VK_LEFT:
            if (hwnd != s->root) {
                HWND parent = s->parent;
                DestroyMenuWin(hwnd);
                if (parent) {
                    MenuState *ps = StateOf(parent);
                    if (ps) ps->child = NULL;
                    SetFocus(parent);
                }
            }
            break;
        }
        return 0;
    case WM_CHAR: {
        TCHAR ch = (TCHAR)towlower((TCHAR)wp);
        int matches = 0, found = -1, next = -1;
        for (int i = 0; i < (int)s->items.size(); ++i) {
            if (!s->items[i].disabled && !s->items[i].separator && ch && s->items[i].access == ch) {
                ++matches;
                if (found < 0)
                    found = i;
                if (next < 0 && i > s->hover)
                    next = i;
            }
        }
        if (matches == 1) {
            s->hover = found;
            InvalidateRect(hwnd, NULL, FALSE);
            SelectItem(hwnd, s, found);
        } else if (matches > 1) {
            // duplicate mnemonics cycle the highlight, like TrackPopupMenu
            s->hover = next >= 0 ? next : found;
            InvalidateRect(hwnd, NULL, FALSE);
        } else {
            ForwardMsg(s, s->hmenu, WM_MENUCHAR, wp, lp);
        }
        return 0;
    }
    case WM_ACTIVATEAPP:
        if (!wp)
            CloseChain(s, 0);
        return 0;
    case WM_CANCELMODE:
        CloseChain(s, 0);
        return 0;
    case WM_DESTROY: {
        SetWindowLongPtr(hwnd, GWLP_USERDATA, 0);
        // root state is owned by the modal loop frame; child states are heap
        if (hwnd != s->root)
            delete s;
        return 0;
    }
    default:
        return DefWindowProc(hwnd, msg, wp, lp);
    }
}

HWND CreateMenuWindow(MenuState *s, int x, int y) {
    HWND hwnd = CreateWindowEx(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, MICPE_MENU_CLASS, TEXT(""),
                               WS_POPUP, x, y, s->width, s->height, s->owner, NULL,
                               GetModuleHandle(NULL), NULL);
    if (!hwnd)
        return NULL;
    SetWindowLongPtr(hwnd, GWLP_USERDATA, (LONG_PTR)s);
    int radius = THEME_RADIUS();
    if (radius < 4) radius = 4;
    HRGN rgn = CreateRoundRectRgn(0, 0, s->width + 1, s->height + 1, Sc(radius * 2), Sc(radius * 2));
    SetWindowRgn(hwnd, rgn, TRUE);
    return hwnd;
}

void RegisterMenuClass() {
    static bool done = false;
    if (done)
        return;
    done = true;
    WNDCLASS wc = { 0 };
    wc.style = CS_DROPSHADOW;
    wc.lpfnWndProc = MenuProc;
    wc.hInstance = GetModuleHandle(NULL);
    wc.hCursor = LoadCursor(NULL, IDC_ARROW);
    wc.lpszClassName = MICPE_MENU_CLASS;
    RegisterClass(&wc);
}

} // namespace

UINT MicpeTrackWin11Menu(HMENU hmenu, int x, int y, HWND owner,
                         MicpeMenuIfsResolver resolver, void *ctx, UINT idFirst) {
    RegisterMenuClass();
    MenuState root;
    root.hmenu = hmenu;
    root.owner = owner;
    root.resolver = resolver;
    root.ctx = ctx;
    root.idFirst = idFirst;
    root.dark = THEME_DARK() != FALSE;
    root.accent = THEME_ACCENT();
    if (root.dark) {
        root.bg = RGB(32, 32, 32);
        root.border = RGB(56, 56, 56);
        root.hoverBg = RGB(45, 45, 45);
        root.text = RGB(255, 255, 255);
        root.textDim = RGB(160, 160, 160);
    } else {
        root.bg = RGB(249, 249, 249);
        root.border = RGB(229, 229, 229);
        root.hoverBg = RGB(240, 240, 240);
        root.text = RGB(27, 27, 27);
        root.textDim = RGB(120, 120, 120);
    }
    NONCLIENTMETRICS ncm = { 0 };
    ncm.cbSize = sizeof(ncm);
    SystemParametersInfo(SPI_GETNONCLIENTMETRICS, sizeof(ncm), &ncm, 0);
    root.font = CreateFontIndirect(&ncm.lfMenuFont);
    LOGFONT lf = ncm.lfMenuFont;
    lf.lfWeight = FW_SEMIBOLD;
    root.fontBold = CreateFontIndirect(&lf);
    root.items = Enumerate(hmenu, &root);
    {
        TCHAR path[MAX_PATH];
        if (GetTempPath(MAX_PATH, path)) {
            String logPath = String(path) + TEXT("micpe-open.log");
            FILE *f = NULL;
            if (_tfopen_s(&f, logPath.c_str(), TEXT("a")) == 0 && f) {
                fprintf(f, "win11menu shown items=%d\n", (int)root.items.size());
                for (auto &it : root.items)
                    fprintf(f, "win11menu item id=%u access=%c submenu=%d disabled=%d\n", it.id, it.access ? (char)it.access : '-', it.submenu ? 1 : 0, it.disabled ? 1 : 0);
                fclose(f);
            }
        }
    }
    if (root.items.empty()) {
        DeleteObject(root.font);
        DeleteObject(root.fontBold);
        return TrackPopupMenu(hmenu, TPM_LEFTALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, owner, NULL);
    }
    Measure(&root);
    {
        TCHAR path[MAX_PATH];
        if (GetTempPath(MAX_PATH, path)) {
            String logPath = String(path) + TEXT("micpe-open.log");
            FILE *f = NULL;
            if (_tfopen_s(&f, logPath.c_str(), TEXT("a")) == 0 && f) {
                fprintf(f, "win11menu measured w=%d h=%d\n", root.width, root.height);
                fclose(f);
            }
        }
    }
    int sw = GetSystemMetrics(SM_CXSCREEN);
    int sh = GetSystemMetrics(SM_CYSCREEN);
    if (x + root.width > sw)
        x = max(0, sw - root.width);
    if (y + root.height > sh)
        y = max(0, y - root.height);
    HWND hwnd = CreateMenuWindow(&root, x, y);
    if (!hwnd) {
        DeleteObject(root.font);
        DeleteObject(root.fontBold);
        return TrackPopupMenu(hmenu, TPM_LEFTALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, owner, NULL);
    }
    root.root = hwnd;
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    SetFocus(hwnd);
    g_hookRoot = &root;
    HHOOK hook = SetWindowsHookEx(WH_MOUSE_LL, MenuMouseHook, GetModuleHandle(NULL), 0);
    InvalidateRect(hwnd, NULL, TRUE);
    MSG msg;
    while (!root.done && GetMessage(&msg, NULL, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessage(&msg);
    }
    UINT result = root.result;
    if (hook)
        UnhookWindowsHookEx(hook);
    g_hookRoot = NULL;
    DestroyMenuWin(hwnd);
    DeleteObject(root.font);
    DeleteObject(root.fontBold);
    return result;
}
