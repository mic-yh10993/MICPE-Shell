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
// mode: TEXT("--quick"). (v0.7.8: "--search" is retired - search
// lives in the Win11 start menu, MicpeOpenWin11Search.)
void MicpeLaunchPanels(HWND hwnd, LPCTSTR mode);

// Registered reload message id (RegisterWindowMessage). 0 if registration
// failed; callers compare window messages against this value.
UINT MicpeReloadConfigMessage();

// v0.7.9: shared startup stage mark. Appends one
// "startup: <stage> <ms>" line to %TEMP%\micpe-open.log, <ms>
// being the elapsed time since the process-start mark, so a
// slow boot can be attributed to a stage from the log alone.
// Best-effort; never blocks startup. Stage sequence:
// process-start -> theme-loaded -> desktop-first-frame ->
// taskbar-ready -> startmenu-ready -> seed-done.
void MicpeStartupMark(LPCTSTR stage);

// Milliseconds since the process-start mark (the same tick base
// MicpeStartupMark prints), or 0 when no mark has been made yet.
// Lets other diagnostics timestamp their lines on the startup
// timeline so they line up with the "startup:" marks.
ULONGLONG MicpeStartupElapsedMs();

// Append one formatted diagnostic line to %TEMP%\micpe-open.log
// (the same log MicpeStartupMark writes; UTF-8, newline added).
// For diagnostics that do not fit the fixed "startup: <stage>
// <ms>" shape. Best-effort; never blocks the caller on failure.
// Lines are truncated at 1023 characters.
void MicpeLogLine(LPCTSTR fmt, ...);

// Append a verbatim (possibly multi-line) diagnostic block to
// %TEMP%\micpe-open.log in a single write, so a block such as a
// stack dump or a registry census stays contiguous in the log
// even while other threads mark stages. A trailing newline is
// added when missing. Best-effort.
void MicpeLogText(LPCTSTR text);

// First-run seeding, run once during desktop startup (before the
// taskbar is created). Idempotent and best-effort: every step is
// independent, failures are ignored, and the shell keeps starting
// no matter what. v0.7.8: shortcuts are NOT seeded here any more
// - PECMD (builder side) owns start-menu and desktop shortcut
// creation and rebuilds them at boot; the start menu enumerates
// what PECMD created. What remains is registry seeding only:
// HKCU archive/ISO context-menu verbs for MICPE-Archive.exe.
// v0.7.9: the probe-driven icon seeds are no longer run from
// here (they ran the full probe twice before the first frame);
// MicpeSeedBuiltinIconsFast covers the first frame and
// MicpeSeedBuiltinIconsProbe runs on a worker thread after it.
void MicpeSeedFirstRun();
// v0.7.9 fast seed stage, run before the desktop view is
// created: no-arrow overlay + Recycle Bin desktop hiding +
// built-in DefaultIcon gap-fill ONLY where neither HKCU nor
// HKLM registers a value (pure registry reads/writes, zero icon
// extraction), so the first frame already shows real icons
// instead of blanks while the probe stage judges the rest.
void MicpeSeedBuiltinIconsFast();
// v0.7.9 probe seed stage: the full probe-driven icon seeds
// (usable system icons kept, stale built-in overrides removed,
// built-in DefaultIcons fill missing/broken registrations, and
// the Recycle Bin desktop icon hidden; v0.7.13 verdicts are
// pure registry + direct resource read, no shell probe). Runs
// on a worker thread
// after the first frame; the caller refreshes the views and
// marks seed-done when it returns.
void MicpeSeedBuiltinIconsProbe();

// Shared known icon for the MICPE surfaces whose own executables
// carry no meaningful system identity: name is TEXT("explorer"),
// TEXT("settings") or TEXT("thispc"). Explorer takes the genuine
// explorer.exe app icon (size-guarded against our own shims),
// then the direct imageres table (-109/-15); thispc takes the
// direct imageres -109 artwork (then -15); settings takes the
// built-in Fluent gear (IDI_MICPE_SETTINGS) directly - v0.7.13
// retired the stock SHGetStockIconInfo gear and the imageres
// -67..-69 table, so the gear is the same built-in artwork on
// the start menu, the taskbar and the running window. Every
// candidate must draw real pixels. Results are process-cached:
// each (name, size) resolves once and logs once
// ("icon known:<name>:<size> source=system|builtin|none
// detail=..." to %TEMP%\micpe-open.log); later calls return a
// copy of the cached icon. Returns an owned HICON at `size` px
// (caller DestroyIcon) or NULL when no usable icon exists, in
// which case the caller applies its own built-in fallback.
HICON MicpeSystemKnownIcon(LPCTSTR name, int size);

// v0.7.8: an icon read directly out of `path`'s PE resources at
// `size` px (LoadLibraryEx LOAD_LIBRARY_AS_DATAFILE |
// LOAD_LIBRARY_AS_IMAGE_RESOURCE + RT_GROUP_ICON +
// CreateIconFromResourceEx), bypassing the shell icon services
// that block for minutes in a slim PE. A negative `index` names a
// resource id (imageres.dll,-109); imageres.dll / shell32.dll
// fall back to their .mun resource files. Pixel-checked and
// process-cached (negative results included). Returns an owned
// HICON (caller DestroyIcon) or NULL.
HICON MicpeDirectResourceIcon(LPCTSTR path, int index, int size);

// v0.7.13: an icon parsed directly out of a .ico file at `size`
// px (ICONDIR/ICONDIRENTRY selection + CreateIconFromResourceEx
// on the chosen entry's bytes), replacing PrivateExtractIcons
// for .ico targets. Pixel-checked and process-cached (negative
// results included). Returns an owned HICON (caller
// DestroyIcon) or NULL.
HICON MicpeIcoFileIcon(LPCTSTR path, int size);

// v0.7.8: an executable's own icon at `size` px by direct
// resource read (.ico targets via MicpeIcoFileIcon),
// process-cached by path + size. Returns an owned HICON (caller
// DestroyIcon) or NULL when the exe carries no usable icon of
// its own.
HICON MicpeAppIcon(LPCTSTR exePath, int size);

// v0.7.8: a window's identity icon at `size` px for task buttons:
// WM_GETICON (SendMessageTimeout, SMTO_ABORTIFHUNG, 200ms) ->
// class icons -> the owning exe's identity (MICPE Settings /
// File Explorer resolve through MicpeSystemKnownIcon, everything
// else through MicpeAppIcon). Every stage is pixel-checked and
// the shared default app icon counts as "no icon", so a good
// icon is never replaced by the generic placeholder. The exe
// stage is process-cached; callers cache the result per window.
// Returns an owned HICON (caller DestroyIcon) or NULL.
HICON MicpeWindowIcon(HWND hwnd, int size);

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
