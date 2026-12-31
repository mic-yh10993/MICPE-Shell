// SPDX-License-Identifier: GPL-3.0-or-later
// MICPE-Shell stack watchdog for the desktop first-frame wait.
//
// Field/QEMU evidence (v0.7.16): the whole ~300 s desktop wait
// sits inside the single IShellView::CreateViewWindow call in
// desktop.cpp (desktop-view-window-begin -> -done ~= 300750 ms,
// one 300 s timeout + real work), while the same call takes
// 32-78 ms on the CI runner. The 15 s heartbeat marks prove the
// wait is inside the call but not where. This watchdog captures
// the blocked thread's call stack at 15 s / 60 s / 180 s into
// %TEMP%\micpe-open.log (module basename + offset per frame, no
// dbghelp dependency) so the waiting point can be identified
// from the field log alone, and censuses the desktop namespace
// extensions registered for the view before the call.
//
// Diagnostics only: on the normal fast path the watchdog thread
// never captures and adds no visible behaviour; every failure
// is logged and otherwise ignored.

#pragma once

#include <windows.h>

// Log the desktop namespace extensions registered under the
// HKLM/HKCU Explorer Desktop NameSpace key (one subkey per
// CLSID): hive, CLSID, the
// subkey's default value, the InprocServer32 path resolved from
// Software\Classes\CLSID (HKCU first, then HKLM; HKCR is not
// trusted in a slim PE) and the HideDesktopIcons state when
// present. Read-only; best-effort. Gives the slimming A/B work
// the exact list of namespace extensions the desktop view is
// about to instantiate.
void MicpeLogDesktopNamespaceCensus();

struct MicpeStackWatchdog;

// Arm a watchdog on the calling thread: duplicates the current
// thread handle and starts a watcher that captures this
// thread's stack if it is still inside the guarded call after
// 15 s, 60 s and 180 s. `label` names the guarded call in the
// log. Returns NULL (and logs why) when the watchdog cannot be
// armed; the caller proceeds unguarded either way.
MicpeStackWatchdog *MicpeStackWatchdogStart(LPCTSTR label);

// Disarm: signal the watcher, join it (bounded), release the
// duplicated thread handle. NULL is accepted. Call as soon as
// the guarded call returns.
void MicpeStackWatchdogStop(MicpeStackWatchdog *watchdog);
