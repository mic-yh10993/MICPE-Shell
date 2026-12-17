// SPDX-License-Identifier: GPL-3.0-or-later
// MICPE-Shell core component wiring: launching the Rust plugin executables
// that live next to MICPE-Shell.exe, first-run seeding, the configuration
// reload message and the best-effort Ctrl+Alt+Del capture.
//
// The component file names and argument conventions are shared with the
// Rust side and documented in shell-core/README.md ("组件接线约定").

#pragma once

#include <windows.h>

// Component executable names (same directory as MICPE-Shell.exe).
#define MICPE_EXE_TASKMGR   TEXT("MICPE-TaskMgr.exe")
#define MICPE_EXE_SETTINGS  TEXT("MICPE-Settings.exe")
#define MICPE_EXE_PANELS    TEXT("MICPE-Panels.exe")
#define MICPE_EXE_ARCHIVE   TEXT("MICPE-Archive.exe")

// Window message name registered by the core; the settings program sends it
// after rewriting MICPEShellthemes.mic so the core re-reads and applies it.
#define MICPE_RELOAD_MSG_NAME TEXT("MICPE_ShellReloadConfig")

// Full path of a file next to the running MICPE-Shell.exe.
// Returns FALSE when the module path cannot be determined.
BOOL MicpeModuleDirPath(LPTSTR buffer, DWORD bufferChars);
BOOL MicpeSiblingPath(LPCTSTR fileName, LPTSTR buffer, DWORD bufferChars);

// Launch a sibling component exe. parameters may be NULL.
// Failures are logged (OutputDebugString) but never block the shell with a
// modal dialog: a missing component must not take the desktop down.
BOOL MicpeLaunchComponent(HWND hwnd, LPCTSTR exeName, LPCTSTR parameters);

void MicpeLaunchTaskMgr(HWND hwnd);
// page: NULL for the settings home page, otherwise a page id such as
// TEXT("personalization") or TEXT("taskbar") (passed as --page <id>).
void MicpeLaunchSettings(HWND hwnd, LPCTSTR page);
// mode: TEXT("--quick") or TEXT("--search").
void MicpeLaunchPanels(HWND hwnd, LPCTSTR mode);

// Registered reload message id (RegisterWindowMessage). 0 if registration
// failed; callers compare window messages against this value.
UINT MicpeReloadConfigMessage();

// First-run seeding, run once during desktop startup (before the
// taskbar is created, so the start menu's first scan sees the seeds).
// Idempotent and
// best-effort: every step is independent, failures are ignored, and the
// shell keeps starting no matter what. Creates Start-menu shortcuts
// (CSIDL_STARTMENU root layer plus CSIDL_PROGRAMS, existence-checked),
// a desktop "此电脑" fallback shortcut when the namespace registration is
// missing, and HKCU archive/ISO context-menu verbs for MICPE-Archive.exe.
void MicpeSeedFirstRun();
// v0.7.3: probe-driven icon seeds, callable before the desktop
// view is created: usable system icons are kept, built-in
// DefaultIcons fill only the gaps, and the Recycle Bin desktop
// icon is hidden (the view caches namespace icons at creation).
void MicpeSeedBuiltinIcons();

// v0.7.4: shared system-known icon for the two MICPE surfaces whose
// own executables carry no meaningful system identity: name is
// TEXT("explorer") (File Explorer: Folder/Directory DefaultIcon,
// then the This PC shell icon, then imageres.dll,-3) or
// TEXT("settings") (Settings: Control Panel CLSID DefaultIcon,
// then its shell icon, then imageres.dll,-27 / control.exe,0).
// Registry values pointing at the core exe itself (our seeded
// built-in overrides) are skipped, and every candidate must draw
// real pixels (generic placeholders rejected). Returns an owned
// HICON at `size` px (caller DestroyIcon) or NULL when no usable
// system icon exists, in which case the caller applies its own
// built-in fallback. Each call logs one
// "icon known:<name>:<size> source=registry|system|none detail=..."
// line to %TEMP%\micpe-open.log.
HICON MicpeSystemKnownIcon(LPCTSTR name, int size);

// Best-effort Ctrl+Alt+Del capture via a WH_KEYBOARD_LL hook that opens the
// task manager. This is NOT a real SAS (Secure Attention Sequence):
// Winlogon handles the SAS below this layer, so the hook only fires when
// the system does not swallow the combination first. Same strength as the
// previous Rust shell. Must be installed on a thread with a message loop.
void MicpeInstallSasHook();
void MicpeRemoveSasHook();

// TRUE when the given directory exists and a probe file can be created in
// it. Used to guard the -winpe USERPROFILE rewrite: when the profile the
// builder prepared is already usable, the core leaves the environment
// alone instead of fighting the builder's user-environment fix.
BOOL MicpeDirUsable(LPCTSTR dirPath);
