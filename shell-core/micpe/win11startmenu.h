// SPDX-License-Identifier: GPL-3.0-or-later
// MICPE-Shell Win11 start menu window (v0.7.0).
//
// A single layered popup window (class MicpeStartMenu) that replaces the
// classic StartMenuRoot surface when JS_STARTMENU.style is "win11". It
// only consumes core services: the seeded shortcuts enumerated from the
// start-menu folders, the ShellExecuteEx open chain, the IContextMenu
// chain (rendered through the MICPE Win11 menu surface) and the unified
// theme (JS_THEME in MICPEShellthemes.mic). style "classic" keeps the
// original StartMenuRoot untouched as the fallback.

#pragma once

#include <windows.h>

// TRUE when JS_STARTMENU.style selects the Win11 start menu (the default
// when the key is absent).
BOOL MicpeWin11StartMenuEnabled();

// Toggle the Win11 start menu anchored to the taskbar window hwndBar.
// Returns TRUE when the toggle was handled here (shown or hidden);
// FALSE when the window could not be created, so the caller falls back
// to the classic StartMenuRoot. The failure is logged to
// %TEMP%\micpe-open.log.
BOOL MicpeToggleWin11StartMenu(HWND hwndBar);

// TRUE while the Win11 start menu window is visible.
BOOL MicpeWin11StartMenuVisible();

// Hide the Win11 start menu if it is visible (no-op otherwise).
void MicpeHideWin11StartMenu();

// v0.7.8: the single search surface. The taskbar search button and
// the classic menu's search entry both land here: the Win11 start
// menu opens (or, when already visible, stays open) with keyboard
// focus in its search box, so every search entry point shares one
// result set, one icon chain and one keyboard model (arrows move,
// Enter opens, Esc clears/closes). Returns TRUE when handled;
// FALSE when the window could not be created (logged), so the
// caller may fall back to the classic menu.
BOOL MicpeOpenWin11Search(HWND hwndBar);

// Implemented in taskbar/desktopbar.cpp next to the ShowOrHideStartMenu
// route point: mirror the menu's open state onto whichever start
// button is visible (Win11 glyph button or classic button). The Win11
// menu hides asynchronously (Esc / outside click), so it reports every
// show/hide through here.
void MicpeSyncStartButtonState(HWND bar, bool open);
