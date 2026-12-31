// SPDX-License-Identifier: GPL-3.0-or-later
// MICPE-Shell stack watchdog + desktop namespace census.
// See stack_watchdog.h for why this exists.
//
// This file intentionally does not use the precompiled header
// (same convention as micpe_components.cpp).
//
// Capture safety rules (the target thread is the shell UI
// thread, suspended mid-CreateViewWindow):
//  - While the target is suspended the watcher only calls
//    GetThreadContext, RtlLookupFunctionEntry, RtlVirtualUnwind
//    and VirtualQuery, writing raw frame addresses into a
//    preallocated array. No heap allocation, no CRT formatting,
//    no file I/O, no loader-lock APIs (GetModuleHandleEx /
//    GetModuleFileName) in that window: the suspended thread
//    may hold the heap or loader lock, and blocking on either
//    would freeze the shell for good.
//  - The module table used to name frames is snapshotted
//    (Toolhelp) BEFORE suspending, refreshed at every mark so
//    extensions loaded during the guarded call are included.
//  - Formatting, module-name resolution for frames the snapshot
//    missed, and log writes all happen AFTER ResumeThread.

#include "stack_watchdog.h"
#include "micpe_components.h"

#include <tlhelp32.h>
#include <tchar.h>
#include <strsafe.h>
#include <cstdarg>
#include <new>
#include <string>

typedef std::basic_string<TCHAR> MicpeString;

static void MicpeAppendFormat(MicpeString &out, LPCTSTR fmt, ...)
{
    TCHAR buf[1024];
    va_list args;
    va_start(args, fmt);
    HRESULT hr = StringCchVPrintf(buf, 1024, fmt, args);
    va_end(args);
    if (SUCCEEDED(hr) || hr == STRSAFE_E_INSUFFICIENT_BUFFER)
        out += buf;
}

// Registry strings land in a line-oriented log; flatten control
// characters so one entry can never forge extra log lines.
static void MicpeSanitizeForLog(LPTSTR text)
{
    for (LPTSTR p = text; *p; ++p) {
        if (*p < TEXT(' '))
            *p = TEXT(' ');
    }
}

// ---------------------------------------------------------------------------
// Desktop namespace census
// ---------------------------------------------------------------------------

// Read a REG_SZ/REG_EXPAND_SZ value (valueName NULL = default).
// Returns FALSE when absent, of another type, or too long.
static BOOL MicpeReadRegSz(HKEY key, LPCTSTR valueName, LPTSTR buffer, DWORD bufferChars)
{
    DWORD type = 0;
    DWORD bytes = bufferChars * sizeof(TCHAR);
    LONG rc = RegQueryValueEx(key, valueName, NULL, &type, (LPBYTE)buffer, &bytes);
    if (rc != ERROR_SUCCESS)
        return FALSE;
    if (type != REG_SZ && type != REG_EXPAND_SZ)
        return FALSE;
    buffer[bufferChars - 1] = TEXT('\0');
    return TRUE;
}

// Resolve a CLSID's server path from Software\Classes\CLSID
// (HKCU first, then HKLM; HKCR is incomplete in a slim PE, the
// same reason the icon code merges the classes hives manually).
// kindOut receives TEXT("inproc") or TEXT("local").
static BOOL MicpeResolveClsidServer(LPCTSTR clsid, LPTSTR pathOut, DWORD pathChars,
                                    LPCTSTR *kindOut)
{
    static const LPCTSTR serverKeys[2] = { TEXT("InprocServer32"), TEXT("LocalServer32") };
    static const LPCTSTR kinds[2] = { TEXT("inproc"), TEXT("local") };
    HKEY roots[2] = { HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE };
    for (int s = 0; s < 2; ++s) {
        for (int r = 0; r < 2; ++r) {
            TCHAR keyPath[512];
            if (FAILED(StringCchPrintf(keyPath, 512,
                                       TEXT("Software\\Classes\\CLSID\\%s\\%s"),
                                       clsid, serverKeys[s])))
                continue;
            HKEY key = NULL;
            if (RegOpenKeyEx(roots[r], keyPath, 0, KEY_READ, &key) != ERROR_SUCCESS)
                continue;
            BOOL ok = MicpeReadRegSz(key, NULL, pathOut, pathChars);
            RegCloseKey(key);
            if (ok && pathOut[0]) {
                *kindOut = kinds[s];
                return TRUE;
            }
        }
    }
    return FALSE;
}

void MicpeLogDesktopNamespaceCensus()
{
    ULONGLONG begin = GetTickCount64();
    MicpeString body;
    int total = 0;

    struct Hive {
        HKEY root;
        LPCTSTR name;
    };
    const Hive hives[2] = {
        { HKEY_LOCAL_MACHINE, TEXT("HKLM") },
        { HKEY_CURRENT_USER, TEXT("HKCU") },
    };
    const LPCTSTR nameSpacePath =
        TEXT("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Desktop\\NameSpace");
    const LPCTSTR hidePath =
        TEXT("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\NewStartPanel");

    for (int h = 0; h < 2; ++h) {
        // HideDesktopIcons state for this hive, queried per CLSID.
        HKEY hideKey = NULL;
        if (RegOpenKeyEx(hives[h].root, hidePath, 0, KEY_READ, &hideKey) != ERROR_SUCCESS)
            hideKey = NULL;

        HKEY key = NULL;
        LONG rc = RegOpenKeyEx(hives[h].root, nameSpacePath, 0,
                               KEY_READ | KEY_ENUMERATE_SUB_KEYS, &key);
        if (rc != ERROR_SUCCESS) {
            MicpeAppendFormat(body,
                              TEXT("namespace-census: hive=%s open-failed rc=%ld\n"),
                              hives[h].name, rc);
            if (hideKey)
                RegCloseKey(hideKey);
            continue;
        }
        int hiveCount = 0;
        for (DWORD i = 0; i < 256; ++i) {
            TCHAR clsid[256];
            DWORD clsidChars = 256;
            rc = RegEnumKeyEx(key, i, clsid, &clsidChars, NULL, NULL, NULL, NULL);
            if (rc == ERROR_NO_MORE_ITEMS)
                break;
            if (rc != ERROR_SUCCESS) {
                MicpeAppendFormat(body,
                                  TEXT("namespace-census: hive=%s enum-failed index=%lu rc=%ld\n"),
                                  hives[h].name, (unsigned long)i, rc);
                break;
            }
            ++hiveCount;
            ++total;
            MicpeSanitizeForLog(clsid);

            TCHAR displayName[512] = TEXT("");
            HKEY subKey = NULL;
            if (RegOpenKeyEx(key, clsid, 0, KEY_READ, &subKey) == ERROR_SUCCESS) {
                MicpeReadRegSz(subKey, NULL, displayName, 512);
                RegCloseKey(subKey);
            }
            MicpeSanitizeForLog(displayName);

            TCHAR serverPath[MAX_PATH] = TEXT("");
            LPCTSTR serverKind = TEXT("unresolved");
            BOOL resolved = MicpeResolveClsidServer(clsid, serverPath, MAX_PATH, &serverKind);
            MicpeSanitizeForLog(serverPath);

            TCHAR hideState[16] = TEXT("-");
            if (hideKey) {
                DWORD type = 0;
                DWORD value = 0;
                DWORD bytes = sizeof(value);
                if (RegQueryValueEx(hideKey, clsid, NULL, &type,
                                    (LPBYTE)&value, &bytes) == ERROR_SUCCESS &&
                    type == REG_DWORD)
                    StringCchPrintf(hideState, 16, TEXT("%lu"), (unsigned long)value);
            }

            MicpeAppendFormat(body,
                              TEXT("namespace-census: hive=%s clsid=%s name=\"%s\" %s=%s hide=%s\n"),
                              hives[h].name, clsid, displayName,
                              serverKind, resolved ? serverPath : TEXT("-"), hideState);
        }
        MicpeAppendFormat(body, TEXT("namespace-census: hive=%s count=%d\n"),
                          hives[h].name, hiveCount);
        RegCloseKey(key);
        if (hideKey)
            RegCloseKey(hideKey);
    }

    MicpeString block;
    MicpeAppendFormat(block,
                      TEXT("namespace-census: begin total=%d duration-ms=%I64u startup-ms=%I64u\n"),
                      total, (unsigned __int64)(GetTickCount64() - begin),
                      (unsigned __int64)MicpeStartupElapsedMs());
    block += body;
    MicpeLogText(block.c_str());
}

// ---------------------------------------------------------------------------
// Stack watchdog
// ---------------------------------------------------------------------------

#define MICPE_WATCHDOG_MAX_MODULES 512
#define MICPE_WATCHDOG_MAX_FRAMES 64

struct MicpeWatchdogModule {
    DWORD64 base;
    DWORD size;
    TCHAR path[MAX_PATH];
};

struct MicpeStackWatchdog {
    HANDLE targetThread;   // duplicated handle to the guarded thread
    DWORD targetTid;
    HANDLE stopEvent;      // manual-reset, set by MicpeStackWatchdogStop
    HANDLE watcherThread;
    TCHAR label[64];
    ULONGLONG startTick;
    volatile LONG captures;
    // Watcher-thread scratch (preallocated so the suspended
    // window needs no allocation).
    MicpeWatchdogModule modules[MICPE_WATCHDOG_MAX_MODULES];
    int moduleCount;
    DWORD64 frames[MICPE_WATCHDOG_MAX_FRAMES];
    DWORD64 frameImageBases[MICPE_WATCHDOG_MAX_FRAMES];
};

// Snapshot the process module table. Runs while the target is
// still running. Returns the module count, or -1 with *errOut.
static int MicpeSnapshotModules(MicpeStackWatchdog *wd, DWORD *errOut)
{
    wd->moduleCount = 0;
    HANDLE snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, GetCurrentProcessId());
    if (snap == INVALID_HANDLE_VALUE) {
        *errOut = GetLastError();
        return -1;
    }
    MODULEENTRY32 entry;
    ZeroMemory(&entry, sizeof(entry));
    entry.dwSize = sizeof(entry);
    if (!Module32First(snap, &entry)) {
        *errOut = GetLastError();
        CloseHandle(snap);
        return -1;
    }
    do {
        if (wd->moduleCount >= MICPE_WATCHDOG_MAX_MODULES)
            break;
        MicpeWatchdogModule *mod = &wd->modules[wd->moduleCount];
        mod->base = (DWORD64)(ULONG_PTR)entry.modBaseAddr;
        mod->size = entry.modBaseSize;
        StringCchCopy(mod->path, MAX_PATH, entry.szExePath);
        ++wd->moduleCount;
        entry.dwSize = sizeof(entry);
    } while (Module32Next(snap, &entry));
    CloseHandle(snap);
    *errOut = ERROR_SUCCESS;
    return wd->moduleCount;
}

static const MicpeWatchdogModule *MicpeFindModule(const MicpeStackWatchdog *wd, DWORD64 addr)
{
    for (int i = 0; i < wd->moduleCount; ++i) {
        const MicpeWatchdogModule *mod = &wd->modules[i];
        if (addr >= mod->base && addr < mod->base + mod->size)
            return mod;
    }
    return NULL;
}

static LPCTSTR MicpePathBasename(LPCTSTR path)
{
    LPCTSTR slash = _tcsrchr(path, TEXT('\\'));
    return slash ? slash + 1 : path;
}

// Target thread CPU time (kernel/user ms) so the log shows
// whether the guarded thread is waiting (flat) or spinning
// (growing) between marks. -1 when unavailable.
static void MicpeTargetCpuMs(HANDLE thread, __int64 *kernelMs, __int64 *userMs)
{
    *kernelMs = -1;
    *userMs = -1;
    FILETIME created, exited, kernel, user;
    if (!GetThreadTimes(thread, &created, &exited, &kernel, &user))
        return;
    ULONGLONG k = ((ULONGLONG)kernel.dwHighDateTime << 32) | kernel.dwLowDateTime;
    ULONGLONG u = ((ULONGLONG)user.dwHighDateTime << 32) | user.dwLowDateTime;
    *kernelMs = (__int64)(k / 10000);
    *userMs = (__int64)(u / 10000);
}

#if defined(_M_X64)
// TRUE when [addr, addr+8) is committed readable memory. Used
// before dereferencing the target stack for a leaf frame while
// the target is suspended; VirtualQuery takes no user-mode lock.
static BOOL MicpeStackQwordReadable(DWORD64 addr)
{
    if (addr == 0)
        return FALSE;
    MEMORY_BASIC_INFORMATION mbi;
    ZeroMemory(&mbi, sizeof(mbi));
    if (VirtualQuery((LPCVOID)(ULONG_PTR)addr, &mbi, sizeof(mbi)) == 0)
        return FALSE;
    if (mbi.State != MEM_COMMIT)
        return FALSE;
    if (mbi.Protect & (PAGE_NOACCESS | PAGE_GUARD))
        return FALSE;
    DWORD64 regionEnd = (DWORD64)(ULONG_PTR)mbi.BaseAddress + mbi.RegionSize;
    return addr + sizeof(DWORD64) <= regionEnd;
}
#endif // _M_X64

// Capture the target thread's stack at one mark and log it.
// Every failure path logs a capture-failed line; nothing here
// may block or crash the shell.
static void MicpeWatchdogCapture(MicpeStackWatchdog *wd, int markSeconds)
{
#if !defined(_M_X64)
    MicpeLogLine(TEXT("stack-watchdog: capture-unsupported label=%s mark=%ds arch=non-x64 startup-ms=%I64u"),
                 wd->label, markSeconds,
                 (unsigned __int64)MicpeStartupElapsedMs());
    return;
#else
    __int64 kernelMs, userMs;
    MicpeTargetCpuMs(wd->targetThread, &kernelMs, &userMs);

    DWORD snapshotErr = ERROR_SUCCESS;
    int moduleCount = MicpeSnapshotModules(wd, &snapshotErr);

    // The guarded call may have returned while the snapshot ran;
    // do not suspend a thread that is no longer guarded.
    if (WaitForSingleObject(wd->stopEvent, 0) == WAIT_OBJECT_0)
        return;

    DWORD suspendPrev = SuspendThread(wd->targetThread);
    if (suspendPrev == (DWORD)-1) {
        MicpeLogLine(TEXT("stack-watchdog: capture-failed label=%s mark=%ds stage=suspend err=%lu startup-ms=%I64u"),
                     wd->label, markSeconds, (unsigned long)GetLastError(),
                     (unsigned __int64)MicpeStartupElapsedMs());
        return;
    }

    // ---- target suspended: no allocation / formatting / I/O /
    // loader-lock APIs below until ResumeThread. ----
    CONTEXT ctx;
    ZeroMemory(&ctx, sizeof(ctx));
    ctx.ContextFlags = CONTEXT_FULL;
    BOOL ctxOk = GetThreadContext(wd->targetThread, &ctx);
    DWORD ctxErr = ctxOk ? ERROR_SUCCESS : GetLastError();
    DWORD64 firstRip = ctxOk ? ctx.Rip : 0;
    DWORD64 firstRsp = ctxOk ? ctx.Rsp : 0;
    DWORD64 firstRbp = ctxOk ? ctx.Rbp : 0;
    int frameCount = 0;
    LPCTSTR endReason = TEXT("rip-zero");
    if (ctxOk) {
        CONTEXT walk = ctx;
        for (int i = 0; i < MICPE_WATCHDOG_MAX_FRAMES; ++i) {
            if (walk.Rip == 0) {
                endReason = TEXT("rip-zero");
                break;
            }
            DWORD64 imageBase = 0;
            PRUNTIME_FUNCTION fn = RtlLookupFunctionEntry(walk.Rip, &imageBase, NULL);
            wd->frames[frameCount] = walk.Rip;
            wd->frameImageBases[frameCount] = imageBase;
            ++frameCount;
            if (frameCount >= MICPE_WATCHDOG_MAX_FRAMES) {
                endReason = TEXT("max-frames");
                break;
            }
            DWORD64 prevRip = walk.Rip;
            DWORD64 prevRsp = walk.Rsp;
            if (!fn) {
                // Leaf function (no unwind data): the return
                // address is on top of the stack.
                if (!MicpeStackQwordReadable(walk.Rsp)) {
                    endReason = TEXT("leaf-rsp-unreadable");
                    break;
                }
                walk.Rip = *(const DWORD64 *)(ULONG_PTR)walk.Rsp;
                walk.Rsp += sizeof(DWORD64);
            } else {
                PVOID handlerData = NULL;
                DWORD64 establisher = 0;
                RtlVirtualUnwind(UNW_FLAG_NHANDLER, imageBase, prevRip, fn,
                                 &walk, &handlerData, &establisher, NULL);
            }
            if (walk.Rip == prevRip && walk.Rsp == prevRsp) {
                endReason = TEXT("no-progress");
                break;
            }
        }
    }

    DWORD resumePrev = (DWORD)-1;
    DWORD resumeErr = ERROR_SUCCESS;
    for (int attempt = 0; attempt < 3; ++attempt) {
        resumePrev = ResumeThread(wd->targetThread);
        if (resumePrev != (DWORD)-1)
            break;
        resumeErr = GetLastError();
        Sleep(10);
    }
    // ---- target running again: formatting and I/O are safe. ----

    BOOL stopSignaled = WaitForSingleObject(wd->stopEvent, 0) == WAIT_OBJECT_0;

    if (!ctxOk) {
        MicpeLogLine(TEXT("stack-watchdog: capture-failed label=%s mark=%ds stage=get-context err=%lu resume=%s resume-err=%lu startup-ms=%I64u"),
                     wd->label, markSeconds, (unsigned long)ctxErr,
                     resumePrev == (DWORD)-1 ? TEXT("failed") : TEXT("ok"),
                     (unsigned long)resumeErr,
                     (unsigned __int64)MicpeStartupElapsedMs());
        return;
    }

    MicpeString block;
    MicpeAppendFormat(block,
                      TEXT("stack-watchdog: capture label=%s mark=%ds elapsed-ms=%I64u startup-ms=%I64u tid=%lu suspend-prev=%lu resume=%s resume-err=%lu stop-signaled=%d thread-cpu-ms kernel=%I64d user=%I64d modules=%d snapshot-err=%lu frames=%d end=%s rip=0x%016I64X rsp=0x%016I64X rbp=0x%016I64X\n"),
                      wd->label, markSeconds,
                      (unsigned __int64)(GetTickCount64() - wd->startTick),
                      (unsigned __int64)MicpeStartupElapsedMs(),
                      (unsigned long)wd->targetTid,
                      (unsigned long)suspendPrev,
                      resumePrev == (DWORD)-1 ? TEXT("failed") : TEXT("ok"),
                      (unsigned long)resumeErr,
                      stopSignaled ? 1 : 0,
                      kernelMs, userMs,
                      moduleCount, (unsigned long)snapshotErr,
                      frameCount, endReason,
                      (unsigned __int64)firstRip,
                      (unsigned __int64)firstRsp,
                      (unsigned __int64)firstRbp);
    for (int i = 0; i < frameCount; ++i) {
        DWORD64 addr = wd->frames[i];
        TCHAR modulePath[MAX_PATH] = TEXT("");
        DWORD64 moduleBase = 0;
        const MicpeWatchdogModule *mod = MicpeFindModule(wd, addr);
        if (mod) {
            moduleBase = mod->base;
            StringCchCopy(modulePath, MAX_PATH, mod->path);
        } else if (wd->frameImageBases[i] != 0 &&
                   GetModuleFileName((HMODULE)(ULONG_PTR)wd->frameImageBases[i],
                                     modulePath, MAX_PATH) > 0) {
            moduleBase = wd->frameImageBases[i];
        } else {
            HMODULE handle = NULL;
            if (GetModuleHandleEx(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                                      GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                                  (LPCTSTR)(ULONG_PTR)addr, &handle) &&
                handle &&
                GetModuleFileName(handle, modulePath, MAX_PATH) > 0) {
                moduleBase = (DWORD64)(ULONG_PTR)handle;
            }
        }
        if (modulePath[0]) {
            MicpeAppendFormat(block,
                              TEXT("stack-watchdog:   #%02d %s+0x%I64X (0x%016I64X) %s\n"),
                              i, MicpePathBasename(modulePath),
                              (unsigned __int64)(addr - moduleBase),
                              (unsigned __int64)addr, modulePath);
        } else {
            MicpeAppendFormat(block,
                              TEXT("stack-watchdog:   #%02d unknown (0x%016I64X)\n"),
                              i, (unsigned __int64)addr);
        }
    }
    MicpeLogText(block.c_str());
    InterlockedIncrement(&wd->captures);
    if (resumePrev == (DWORD)-1) {
        // The shell thread may still be suspended: say so in a
        // line of its own, not only inside the dump header.
        MicpeLogLine(TEXT("stack-watchdog: RESUME-FAILED label=%s mark=%ds err=%lu - guarded thread may still be suspended"),
                     wd->label, markSeconds, (unsigned long)resumeErr);
    }
#endif // _M_X64
}

static DWORD WINAPI MicpeWatchdogThread(LPVOID param)
{
    MicpeStackWatchdog *wd = (MicpeStackWatchdog *)param;
    static const int marks[3] = { 15, 60, 180 };
    for (int i = 0; i < 3; ++i) {
        ULONGLONG deadline = wd->startTick + (ULONGLONG)marks[i] * 1000;
        ULONGLONG now = GetTickCount64();
        DWORD waitMs = deadline > now ? (DWORD)(deadline - now) : 0;
        if (WaitForSingleObject(wd->stopEvent, waitMs) == WAIT_OBJECT_0)
            return 0;
        MicpeWatchdogCapture(wd, marks[i]);
    }
    return 0;
}

MicpeStackWatchdog *MicpeStackWatchdogStart(LPCTSTR label)
{
    MicpeStackWatchdog *wd = new (std::nothrow) MicpeStackWatchdog();
    if (!wd) {
        MicpeLogLine(TEXT("stack-watchdog: start-failed label=%s stage=alloc"),
                     label ? label : TEXT(""));
        return NULL;
    }
    ZeroMemory(wd, sizeof(*wd));
    StringCchCopy(wd->label, 64, label ? label : TEXT(""));
    wd->targetTid = GetCurrentThreadId();
    wd->startTick = GetTickCount64();

    if (!DuplicateHandle(GetCurrentProcess(), GetCurrentThread(),
                         GetCurrentProcess(), &wd->targetThread,
                         THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT |
                             THREAD_QUERY_INFORMATION,
                         FALSE, 0)) {
        MicpeLogLine(TEXT("stack-watchdog: start-failed label=%s stage=duplicate-handle err=%lu"),
                     wd->label, (unsigned long)GetLastError());
        delete wd;
        return NULL;
    }
    wd->stopEvent = CreateEvent(NULL, TRUE, FALSE, NULL);
    if (!wd->stopEvent) {
        MicpeLogLine(TEXT("stack-watchdog: start-failed label=%s stage=create-event err=%lu"),
                     wd->label, (unsigned long)GetLastError());
        CloseHandle(wd->targetThread);
        delete wd;
        return NULL;
    }
    wd->watcherThread = CreateThread(NULL, 0, MicpeWatchdogThread, wd, 0, NULL);
    if (!wd->watcherThread) {
        MicpeLogLine(TEXT("stack-watchdog: start-failed label=%s stage=create-thread err=%lu"),
                     wd->label, (unsigned long)GetLastError());
        CloseHandle(wd->stopEvent);
        CloseHandle(wd->targetThread);
        delete wd;
        return NULL;
    }
    // Timely capture even if the guarded thread is spinning on a
    // single-vCPU guest; the watcher otherwise only waits.
    SetThreadPriority(wd->watcherThread, THREAD_PRIORITY_ABOVE_NORMAL);
    MicpeLogLine(TEXT("stack-watchdog: armed label=%s tid=%lu marks=15,60,180 startup-ms=%I64u"),
                 wd->label, (unsigned long)wd->targetTid,
                 (unsigned __int64)MicpeStartupElapsedMs());
    return wd;
}

void MicpeStackWatchdogStop(MicpeStackWatchdog *wd)
{
    if (!wd)
        return;
    ULONGLONG elapsed = GetTickCount64() - wd->startTick;
    SetEvent(wd->stopEvent);
    // Bounded join: on the fast path the watcher is parked in
    // its wait and exits at once; a capture in flight (the
    // guarded call returned just past a mark) finishes first so
    // its dump is not torn. Never hang the first frame on it.
    DWORD wait = WaitForSingleObject(wd->watcherThread, 5000);
    if (wait != WAIT_OBJECT_0) {
        // Leak the watchdog rather than free memory the watcher
        // may still touch; the shell continues unguarded.
        MicpeLogLine(TEXT("stack-watchdog: stop-timeout label=%s elapsed-ms=%I64u captures=%ld wait=%lu err=%lu (watcher leaked)"),
                     wd->label, (unsigned __int64)elapsed,
                     (long)wd->captures, (unsigned long)wait,
                     (unsigned long)GetLastError());
        return;
    }
    MicpeLogLine(TEXT("stack-watchdog: disarmed label=%s elapsed-ms=%I64u captures=%ld startup-ms=%I64u"),
                 wd->label, (unsigned __int64)elapsed,
                 (long)wd->captures,
                 (unsigned __int64)MicpeStartupElapsedMs());
    CloseHandle(wd->watcherThread);
    CloseHandle(wd->stopEvent);
    CloseHandle(wd->targetThread);
    delete wd;
}
