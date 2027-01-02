// SPDX-License-Identifier: GPL-3.0-or-later
// CI guest only: x64 /MT /EHsc /utf-8 /DUNICODE /D_UNICODE /link /SUBSYSTEM:WINDOWS
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <commctrl.h>
#include <tlhelp32.h>
#include <cstdarg>
#include <cstdio>
#include <cwchar>
#include <string>
#pragma comment(lib, "user32.lib")

namespace {
using std::string;
using std::wstring;
constexpr wchar_t sysdir[] = L"X:\\Windows\\System32";
constexpr wchar_t core[] = L"X:\\Windows\\System32\\MICPE\\MICPE-Shell\\MICPE-Shell.exe";
constexpr wchar_t rust[] = L"X:\\Windows\\System32\\MICPE\\MICPE-Shell\\MICPE-Explorer.exe";
constexpr wchar_t alias[] = L"X:\\Windows\\System32\\explorer.exe";
constexpr int fileCount = 8;

struct Handle {
    HANDLE h;
    explicit Handle(HANDLE value) : h(value) {}
    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
    explicit operator bool() const { return h && h != INVALID_HANDLE_VALUE; }
    ~Handle() { if (*this) CloseHandle(h); }
};

bool eq(const wchar_t* a, const wchar_t* b) { return _wcsicmp(a, b) == 0; }
bool exists(const wchar_t* path) {
    DWORD a = GetFileAttributesW(path);
    return a != INVALID_FILE_ATTRIBUTES && !(a & FILE_ATTRIBUTE_DIRECTORY);
}

string ascii(const wchar_t* w) {
    string s;
    for (; *w; ++w) s += *w >= 32 && *w <= 126 ? char(*w) : '?';
    return s;
}

string fmt(const char* format, ...) {
    char buf[1024];
    va_list ap;
    va_start(ap, format);
    _vsnprintf_s(buf, sizeof(buf), _TRUNCATE, format, ap);
    va_end(ap);
    return buf;
}

// Rediscover missing channels on every record. PE may lack serial.sys and
// the test volume can arrive after prep.cmd. Do not write to unmarked media.
HANDLE port = INVALID_HANDLE_VALUE;
DWORD serialError = 0, diskError = 0;
wchar_t logDrive = 0;

bool writeBytes(HANDLE h, const string& bytes) {
    DWORD n = 0;
    return WriteFile(h, bytes.data(), DWORD(bytes.size()), &n, nullptr) && n == bytes.size();
}

bool serial(const string& line) {
    if (port == INVALID_HANDLE_VALUE) {
        port = CreateFileW(L"\\\\.\\COM1", GENERIC_READ | GENERIC_WRITE, 0, nullptr, OPEN_EXISTING, 0, nullptr);
        if (port == INVALID_HANDLE_VALUE) { serialError = GetLastError(); return false; }
        DCB cfg{};
        cfg.DCBlength = sizeof(cfg);
        cfg.BaudRate = CBR_115200;
        cfg.ByteSize = 8;
        cfg.Parity = NOPARITY;
        cfg.StopBits = ONESTOPBIT;
        cfg.fBinary = TRUE;
        cfg.fDtrControl = DTR_CONTROL_ENABLE;
        cfg.fRtsControl = RTS_CONTROL_ENABLE;
        cfg.XonChar = 0x11;
        cfg.XoffChar = 0x13;
        COMMTIMEOUTS timeouts{0, 0, 0, 2, 500};
        if (!SetCommState(port, &cfg) || !SetCommTimeouts(port, &timeouts)) {
            serialError = GetLastError();
            CloseHandle(port);
            port = INVALID_HANDLE_VALUE;
            return false;
        }
    }
    if (writeBytes(port, line)) { serialError = 0; return true; }
    serialError = GetLastError();
    CloseHandle(port);
    port = INVALID_HANDLE_VALUE;
    return false;
}

bool disk(const string& line) {
    DWORD mask = GetLogicalDrives();
    diskError = ERROR_NOT_READY;
    for (wchar_t letter = L'A'; letter <= L'Z'; ++letter) {
        if (!(mask & (1u << (letter - L'A'))) || letter == L'X') continue;
        wchar_t root[] = L"?:\\";
        root[0] = letter;
        UINT type = GetDriveTypeW(root);
        if (type != DRIVE_FIXED && type != DRIVE_REMOVABLE) continue;
        if (!exists((wstring(root) + L"MICPE.CI").c_str())) continue;
        wchar_t fs[32]{};
        if (!GetVolumeInformationW(root, nullptr, 0, nullptr, nullptr, nullptr, fs, _countof(fs)) ||
            !(eq(fs, L"FAT") || eq(fs, L"FAT32"))) continue;
        Handle file(CreateFileW((wstring(root) + L"PROBE.LOG").c_str(), GENERIC_WRITE, FILE_SHARE_READ,
                                nullptr, OPEN_ALWAYS, FILE_FLAG_WRITE_THROUGH, nullptr));
        if (file && SetFilePointer(file.h, 0, nullptr, FILE_END) != INVALID_SET_FILE_POINTER &&
            writeBytes(file.h, line) && FlushFileBuffers(file.h)) {
            logDrive = letter;
            diskError = 0;
            return true; // Handle closes before the next record.
        }
        diskError = GetLastError();
    }
    logDrive = 0;
    return false;
}

struct NoChannel {};
void emit(string text, DWORD grace = 3000) {
    for (char& ch : text) if (ch < 32 || ch > 126) ch = '?';
    const string line = "MICPE_TEST " + text + "\r\n";
    ULONGLONG end = GetTickCount64() + grace;
    do {
        bool com = serial(line);
        bool fat = disk(line);
        if (com || fat) return;
        Sleep(500);
    } while (GetTickCount64() < end);
    throw NoChannel{};
}

bool linkedCore(const wchar_t* path) {
    auto id = [](const wchar_t* name, BY_HANDLE_FILE_INFORMATION& info) {
        Handle f(CreateFileW(name, FILE_READ_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                             nullptr, OPEN_EXISTING, 0, nullptr));
        return f && GetFileInformationByHandle(f.h, &info) && (info.nFileIndexHigh || info.nFileIndexLow);
    };
    BY_HANDLE_FILE_INFORMATION a{}, b{};
    return id(core, a) && id(path, b) && a.dwVolumeSerialNumber == b.dwVolumeSerialNumber &&
           a.nFileIndexHigh == b.nFileIndexHigh && a.nFileIndexLow == b.nFileIndexLow;
}

wstring image(DWORD pid) {
    Handle p(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid));
    wchar_t path[MAX_PATH];
    DWORD size = _countof(path);
    if (!p || !QueryFullProcessImageNameW(p.h, 0, path, &size))
        throw fmt("process-image pid=%lu error=%lu", pid, GetLastError());
    return wstring(path, size);
}

void processes(bool verbose) {
    Handle snap(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0));
    PROCESSENTRY32W entry{};
    entry.dwSize = sizeof(entry);
    if (!snap || !Process32FirstW(snap.h, &entry)) throw fmt("process-snapshot error=%lu", GetLastError());
    string names;
    do {
        auto name = entry.szExeFile;
        if (verbose) {
            names += fmt(" %lu:%s", entry.th32ProcessID, ascii(name).c_str());
            if (names.size() >= 500) { emit("PROCS" + names); names.clear(); }
        }
        if (eq(name, L"explorer.exe")) {
            auto path = image(entry.th32ProcessID);
            if (!linkedCore(path.c_str()))
                throw fmt("native-explorer pid=%lu path=%s", entry.th32ProcessID, ascii(path.c_str()).c_str());
        }
        for (auto host : {L"LogonUI.exe", L"ApplicationFrameHost.exe", L"RuntimeBroker.exe",
                          L"StartMenuExperienceHost.exe", L"ShellExperienceHost.exe", L"backgroundTaskHost.exe",
                          L"SearchHost.exe", L"SearchUI.exe", L"TextInputHost.exe", L"dotnet.exe"})
            if (eq(name, host)) throw fmt("unexpected-host pid=%lu exe=%s", entry.th32ProcessID, ascii(name).c_str());
    } while (Process32NextW(snap.h, &entry));
    if (GetLastError() != ERROR_NO_MORE_FILES) throw fmt("process-enumeration error=%lu", GetLastError());
    if (!names.empty()) emit("PROCS" + names);
}

const char* runtime(const wchar_t* name) {
    for (auto clr : {L"clr.dll", L"coreclr.dll", L"mscorwks.dll", L"mscorsvr.dll", L"hostfxr.dll", L"hostpolicy.dll"})
        if (eq(name, clr)) return "dotnet";
    for (auto p : {L"microsoft.ui.", L"microsoft.windowsappruntime", L"microsoft.windowsappsdk",
                   L"windowsappruntime", L"windows.ui.xaml.", L"wincorlib.", L"coremessagingxp.", L"mrt100"})
        if (!_wcsnicmp(name, p, wcslen(p))) return "winui-uwp";
    // System msvcrt, msvcp_win, msvcp110_win and ucrtbase are not the VC redistributable.
    if (!eq(name, L"msvcp110_win.dll")) {
        for (auto p : {L"vcruntime", L"msvcp", L"msvcr", L"concrt", L"vccorlib", L"vcomp", L"vcamp", L"mfc"}) {
            const size_t n = wcslen(p);
            if (!_wcsnicmp(name, p, n) && name[n] >= L'0' && name[n] <= L'9') return "vc-redist";
        }
    }
    return nullptr;
}

// Toolhelp metadata only. Never request VM access or pass a pointer to a remote list view.
void modules(DWORD pid, const char* stage) {
    for (int attempt = 0; attempt < 10; ++attempt) {
        Handle snap(CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid));
        if (!snap && GetLastError() == ERROR_BAD_LENGTH) { Sleep(150); continue; }
        MODULEENTRY32W m{};
        m.dwSize = sizeof(m);
        if (!snap || !Module32FirstW(snap.h, &m)) throw fmt("module-snapshot pid=%lu error=%lu", pid, GetLastError());
        int count = 0;
        bool user32 = false;
        string system;
        do {
            ++count;
            user32 |= eq(m.szModule, L"user32.dll");
            if (auto blocked = runtime(m.szModule))
                throw fmt("loaded-%s stage=%s pid=%lu module=%s", blocked, stage, pid, ascii(m.szExePath).c_str());
            for (auto dll : {L"msvcrt.dll", L"msvcp_win.dll", L"msvcp110_win.dll", L"ucrtbase.dll", L"mscoree.dll",
                             L"shell32.dll", L"comctl32.dll", L"dwmapi.dll", L"windows.ui.dll", L"twinapi.appcore.dll"})
                if (eq(m.szModule, dll)) system += " " + ascii(dll);
        } while (Module32NextW(snap.h, &m));
        if (GetLastError() != ERROR_NO_MORE_FILES || !user32)
            throw fmt("module-enumeration pid=%lu count=%d error=%lu", pid, count, GetLastError());
        emit(fmt("MODULES stage=%s pid=%lu count=%d system:%s", stage, pid, count, system.c_str()));
        return;
    }
    throw fmt("module-snapshot pid=%lu unstable", pid);
}

void recent() {
    wchar_t temp[MAX_PATH];
    DWORD n = GetTempPathW(_countof(temp), temp);
    if (!n || n >= _countof(temp) || _wcsnicmp(temp, L"X:\\", 3)) return;
    Handle file(CreateFileW((wstring(temp) + L"micpe-open.log").c_str(), GENERIC_READ,
                           FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_EXISTING, 0, nullptr));
    if (!file) return;
    char bytes[16384];
    if (GetFileSize(file.h, nullptr) > sizeof(bytes)) SetFilePointer(file.h, -LONG(sizeof(bytes)), nullptr, FILE_END);
    if (!ReadFile(file.h, bytes, sizeof(bytes), &n, nullptr)) return;
    string log(bytes, n);
    for (auto key : {"startup: ", "explorer-failed reason=", "rust-explorer ", "first navigation failed", "context menu:"}) {
        auto pos = log.rfind(key);
        if (pos != string::npos) emit("TRACE " + log.substr(pos, log.find_first_of("\r\n", pos) - pos).substr(0, 180));
    }
}

template<class Test> bool waitFor(DWORD ms, Test test) {
    ULONGLONG end = GetTickCount64() + ms;
    do {
        if (test()) return true;
        Sleep(200);
    } while (GetTickCount64() < end);
    return false;
}

DWORD owner(HWND h) {
    DWORD pid = 0;
    if (h) GetWindowThreadProcessId(h, &pid);
    return pid;
}

bool visible(HWND h, DWORD pid) {
    RECT r;
    return h && owner(h) == pid && IsWindowVisible(h) && !IsIconic(h) && GetWindowRect(h, &r) && !IsRectEmpty(&r);
}

HWND top(const wchar_t* cls, DWORD pid) {
    HWND h = nullptr;
    while ((h = FindWindowExW(nullptr, h, cls, nullptr)) != nullptr)
        if (visible(h, pid)) return h;
    return nullptr;
}

// Win11 Start, Search and Show Desktop share one class. Start is leftmost.
HWND child(HWND parent, const wchar_t* cls) {
    if (!parent) return nullptr;
    struct Search { const wchar_t* cls; DWORD pid; HWND best; LONG x; } search{cls, owner(parent), nullptr, 0};
    EnumChildWindows(parent, [](HWND h, LPARAM arg) -> BOOL {
        auto& s = *reinterpret_cast<Search*>(arg);
        wchar_t found[80];
        RECT r;
        if (GetClassNameW(h, found, _countof(found)) && eq(found, s.cls) && visible(h, s.pid) &&
            GetWindowRect(h, &r) && (!s.best || r.left < s.x)) {
            s.best = h;
            s.x = r.left;
        }
        return TRUE;
    }, reinterpret_cast<LPARAM>(&search));
    return search.best;
}

int scalar(HWND h, UINT msg, WPARAM wp = 0, LPARAM lp = 0) {
    DWORD_PTR value = 0;
    if (!h || !SendMessageTimeoutW(h, msg, wp, lp, SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT, 1000, &value))
        return -1;
    return int(value);
}

POINT center(HWND h) {
    RECT r{};
    GetWindowRect(h, &r);
    return {(r.left + r.right) / 2, (r.top + r.bottom) / 2};
}

void shot(const char* name, HWND h, DWORD pid) {
    auto ready = [&] {
        HWND hit = WindowFromPoint(center(h));
        return visible(h, pid) && (hit == h || IsChild(h, hit)) && scalar(h, WM_NULL) == 0;
    };
    Sleep(900);
    if (!waitFor(15000, ready)) throw fmt("%s hidden-obscured-or-hung pid=%lu", name, pid);
    RECT r{};
    GetWindowRect(h, &r);
    emit(fmt("FRAME %s pid=%lu rect=%ld,%ld,%ld,%ld", name, pid, r.left, r.top, r.right, r.bottom));
    emit(string("SHOT ") + name);
    Sleep(2700);
    if (!ready()) throw fmt("%s lost-during-shot pid=%lu", name, pid);
}

void click(HWND h, DWORD pid, POINT pt, bool right = false) {
    auto targeted = [&] { return visible(h, pid) && WindowFromPoint(pt) == h; };
    if (!waitFor(5000, targeted) || !SetCursorPos(pt.x, pt.y)) throw fmt("click-target pid=%lu at=%ld,%ld", pid, pt.x, pt.y);
    Sleep(150); // Win11BarButton requires a real hover before button-up.
    POINT now;
    if (!GetCursorPos(&now) || now.x != pt.x || now.y != pt.y || !targeted())
        throw fmt("click-target-changed pid=%lu", pid);
    INPUT pair[2]{};
    pair[0].type = pair[1].type = INPUT_MOUSE;
    pair[0].mi.dwFlags = right ? MOUSEEVENTF_RIGHTDOWN : MOUSEEVENTF_LEFTDOWN;
    pair[1].mi.dwFlags = right ? MOUSEEVENTF_RIGHTUP : MOUSEEVENTF_LEFTUP;
    if (SendInput(2, pair, sizeof(INPUT)) != 2) throw fmt("click-input pid=%lu error=%lu", pid, GetLastError());
}

void dismiss(HWND popup, DWORD pid, const wchar_t* cls) {
    if (!visible(popup, pid) || !PostMessageW(popup, WM_KEYDOWN, VK_ESCAPE, 1) ||
        !waitFor(12000, [&] { return !top(cls, pid); }))
        throw fmt("dismiss-%s pid=%lu", ascii(cls).c_str(), pid);
}

POINT selectItem(HWND list, DWORD pid) {
    // Measure the Details header, then verify selection using scalar messages
    // only, without sending remote LVITEM or RECT pointers.
    RECT view{}, header{};
    GetClientRect(list, &view);
    POINT origin{};
    ClientToScreen(list, &origin);
    HWND hdr = child(list, L"SysHeader32");
    if (hdr) GetWindowRect(hdr, &header);
    LONG y = header.bottom > origin.y ? header.bottom : origin.y;
    int before = scalar(list, LVM_GETNEXTITEM, WPARAM(-1), LVNI_SELECTED);
    for (POINT offset : {POINT{40, 10}, POINT{38, 34}, POINT{17, 13}, POINT{47, 55}, POINT{40, 80}}) {
        POINT pt{origin.x + offset.x, y + offset.y};
        if (pt.x >= origin.x + view.right || pt.y >= origin.y + view.bottom) continue;
        click(list, pid, pt);
        int selected = -1;
        if (waitFor(1600, [&] {
            selected = scalar(list, LVM_GETNEXTITEM, WPARAM(-1), LVNI_SELECTED);
            return selected >= 0 && selected < fileCount && selected != before && scalar(list, LVM_GETSELECTEDCOUNT) == 1;
        })) {
            emit(fmt("SELECT index=%d at=%ld,%ld", selected, pt.x, pt.y));
            return pt;
        }
    }
    throw fmt("list-click-no-selection pid=%lu header-bottom=%ld", pid, header.bottom);
}

void testExplorer() {
    wchar_t name[64];
    swprintf_s(name, L"MICPE Test %lu", GetCurrentProcessId());
    wstring dir = wstring(L"X:\\") + name;
    if (!CreateDirectoryW(dir.c_str(), nullptr)) throw fmt("fixture-directory error=%lu", GetLastError());
    for (int i = 1; i <= fileCount; ++i) {
        wstring path = dir + L"\\Sample document " + std::to_wstring(i) + L".txt";
        Handle f(CreateFileW(path.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr));
        if (!f || !writeBytes(f.h, "MICPE WinPE fixture\r\n")) throw fmt("fixture-file index=%d error=%lu", i, GetLastError());
    }
    if (!linkedCore(alias)) throw string("explorer-alias-missing-or-not-linked-to-core");
    const wchar_t* exe = alias;
    emit(fmt("OPEN exe=%s target=%s expected=%d", ascii(exe).c_str(), ascii(dir.c_str()).c_str(), fileCount));
    wstring cmd = wstring(L"\"") + exe + L"\" \"" + dir + L"\"";
    STARTUPINFOW si{};
    si.cb = sizeof(si);
    PROCESS_INFORMATION pi{};
    if (!CreateProcessW(exe, &cmd[0], nullptr, nullptr, FALSE, 0, nullptr, sysdir, &si, &pi))
        throw fmt("open-createprocess error=%lu", GetLastError());
    CloseHandle(pi.hThread);
    Handle launcher(pi.hProcess);
    HWND frame = nullptr, list = nullptr;
    int count = -1;
    DWORD pid = 0;
    if (!waitFor(60000, [&] {
        frame = FindWindowW(L"MicpeExplorerWindowClass", name);
        if (!frame || !(pid = owner(frame)) || !visible(frame, pid)) return false;
        auto path = image(pid);
        if (!eq(path.c_str(), rust)) throw fmt("explorer-image pid=%lu path=%s", pid, ascii(path.c_str()).c_str());
        list = child(frame, L"SysListView32");
        count = scalar(list, LVM_GETITEMCOUNT);
        return list && count == fileCount;
    })) {
        DWORD status = 0;
        GetExitCodeProcess(launcher.h, &status);
        throw fmt("explorer-timeout launcher=%lu exit=0x%08lx title=%s pid=%lu list=%d items=%d expected=%d",
                  pi.dwProcessId, status, ascii(name).c_str(), pid, !!list, count, fileCount);
    }
    emit(fmt("EXPLORER pid=%lu path=%s list=SysListView32 count=%d", pid, ascii(rust).c_str(), count));
    processes(false);
    modules(pid, "explorer");
    SetForegroundWindow(frame);
    shot("explorer", frame, pid);
    if (!visible(list, pid) || scalar(list, LVM_GETITEMCOUNT) != fileCount) throw string("list-unstable");
    POINT pt = selectItem(list, pid);
    if (top(L"MicpeContextMenu", pid)) throw string("menu-already-visible");
    click(list, pid, pt, true);
    HWND menu = nullptr;
    if (!waitFor(25000, [&] {
        menu = top(L"MicpeContextMenu", pid);
        return menu && GetWindow(menu, GW_OWNER) == frame;
    })) throw fmt("menu-timeout pid=%lu class=MicpeContextMenu native-menu=%d", pid, !!top(L"#32768", pid));
    modules(pid, "menu");
    shot("menu", menu, pid);
    dismiss(menu, pid, L"MicpeContextMenu");
    if (!waitFor(8000, [&] {
        return visible(frame, pid) && visible(list, pid) && scalar(list, LVM_GETITEMCOUNT) == fileCount &&
               scalar(list, LVM_GETSELECTEDCOUNT) == 1;
    })) throw string("explorer-after-menu lost-list-or-selection");
}

void probe() {
    const ULONGLONG begin = GetTickCount64();
    emit(fmt("BEGIN pid=%lu", GetCurrentProcessId()), 60000);
    emit(fmt("ENV com1-error=%lu fat=%c disk-error=%lu screen=%dx%d", serialError, logDrive ? int(logDrive) : '-',
             diskError, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)));
    for (auto path : {L"X:\\Windows\\explorer.exe", L"X:\\Windows\\System32\\LogonUI.exe",
                      L"X:\\Windows\\System32\\vcruntime140.dll", L"X:\\Windows\\System32\\msvcp140.dll",
                      L"X:\\Windows\\Microsoft.NET\\Framework64\\v4.0.30319\\clr.dll", L"X:\\Windows\\System32\\Windows.UI.Xaml.dll"}) {
        if (exists(path)) throw string("unexpected-component ") + ascii(path);
        emit(fmt("ONDISK %s present=0", ascii(path).c_str()));
    }

    HWND desktop = nullptr, tray = nullptr, button = nullptr, view = nullptr;
    DWORD pid = 0;
    ULONGLONG report = begin;
    for (;;) {
        auto now = GetTickCount64();
        tray = FindWindowW(L"Shell_TrayWnd", nullptr);
        pid = owner(tray);
        desktop = pid ? top(L"Progman", pid) : nullptr;
        view = child(desktop, L"SHELLDLL_DefView");
        button = child(tray, L"MicpeTaskbarButton");
        if (now >= report) {
            emit(fmt("WAIT ms=%llu progman-pid=%lu tray-pid=%lu view=%d start-button=%d", now - begin,
                     owner(FindWindowW(L"Progman", nullptr)), pid, !!view, !!button));
            recent();
            report = now + 15000;
        }
        if (now - begin >= 180000) {
            processes(true);
            throw fmt("desktop-timeout progman=%d tray-pid=%lu view=%d start-button=%d", !!desktop, pid, !!view, !!button);
        }
        if (pid && visible(tray, pid) && desktop && view && button && scalar(tray, WM_NULL) == 0) break;
        Sleep(350);
    }
    auto path = image(pid);
    if (!eq(path.c_str(), core) && !(eq(path.c_str(), alias) && linkedCore(alias)))
        throw fmt("desktop-image pid=%lu path=%s", pid, ascii(path.c_str()).c_str());
    emit(fmt("DESKTOP pid=%lu path=%s shell-pid=%lu alias-present=%d same-file=%d", pid, ascii(path.c_str()).c_str(),
             owner(GetShellWindow()), exists(alias), linkedCore(alias)));
    processes(true);
    modules(pid, "desktop");
    shot("desktop", desktop, pid);
    if (top(L"MicpeStartMenu", pid)) throw string("start-already-visible");
    HWND start = nullptr;
    for (int attempt = 1; attempt <= 2 && !start; ++attempt) {
        SetForegroundWindow(tray);
        Sleep(300);
        button = child(tray, L"MicpeTaskbarButton");
        if (!button) throw string("start-button-lost");
        click(button, pid, center(button));
        waitFor(18000, [&] { start = top(L"MicpeStartMenu", pid); return start != nullptr; });
    }
    if (!start || !waitFor(10000, [&] { return child(start, L"Edit") != nullptr; }))
        throw fmt("start-timeout pid=%lu menu=%d search-edit=0", pid, !!start);
    processes(false);
    modules(pid, "start");
    shot("start", start, pid);
    dismiss(start, pid, L"MicpeStartMenu");
    testExplorer();
    processes(false);
    modules(pid, "finish");
    if (!visible(desktop, pid) || !visible(tray, pid) || scalar(tray, WM_NULL) != 0 || image(pid) != path)
        throw string("desktop-after-explorer lost-or-hung");
    emit("PASS");
}
} // namespace

int WINAPI wWinMain(HINSTANCE, HINSTANCE, PWSTR, int) {
    wchar_t self[MAX_PATH]{}, sys[MAX_PATH]{};
    if (!GetModuleFileNameW(nullptr, self, _countof(self)) || !eq(self, L"X:\\Windows\\System32\\pe-probe.exe") ||
        !GetSystemDirectoryW(sys, _countof(sys)) || !eq(sys, sysdir) || !exists(L"X:\\Windows\\System32\\micpe-ci.txt"))
        return 2;
    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX);
    SetProcessDPIAware();
    int status = 1;
    try {
        try {
            probe();
            status = 0;
        } catch (const string& reason) {
            recent();
            emit("FAIL " + reason);
        }
    } catch (const NoChannel&) {
        auto msg = fmt("MICPE_TEST FAIL no-log-channel COM1 error=%lu; FAT MICPE.CI / PROBE.LOG error=%lu", serialError, diskError);
        MessageBoxA(nullptr, msg.c_str(), "MICPE_TEST", MB_ICONERROR | MB_TOPMOST | MB_SETFOREGROUND);
    }
    if (port != INVALID_HANDLE_VALUE) CloseHandle(port);
    return status;
}
