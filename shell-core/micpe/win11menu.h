// SPDX-License-Identifier: GPL-3.0-or-later
// Win11-style context menu surface over the system IContextMenu chain.
//
// Menu content always comes from IContextMenu::QueryContextMenu (shell
// extensions keep working; IContextMenu2/3 messages are forwarded for
// lazy submenus and owner-draw items). Only the surface is ours:
// rounded corners, built-in glyph icons, hover pills and separators
// in the unified theme (JS_THEME in MICPEShellthemes.mic). Any failure
// falls back to TrackPopupMenu so a right-click never dies.

#pragma once

#include <windows.h>

// Defined in utility/shellclasses.h (pulled in by precomp.h at every
// call site); forward-declared here because that header has no include
// guard and must not be included twice.
struct CtxMenuInterfaces;

// Resolves the IContextMenu interfaces that own a given (sub)menu.
// The desktop merges two context menus (shell view + New cascade);
// other callers pass a resolver that always returns their one set.
typedef CtxMenuInterfaces *(*MicpeMenuIfsResolver)(HMENU hmenu, void *ctx);

// Shows the Win11 menu for an already-queried HMENU at screen (x, y).
// Returns the selected menu command id, or 0 when cancelled.
// idFirst is the idCmdFirst handed to QueryContextMenu (verb lookup).
UINT MicpeTrackWin11Menu(HMENU hmenu, int x, int y, HWND owner,
                         MicpeMenuIfsResolver resolver, void *ctx, UINT idFirst);
