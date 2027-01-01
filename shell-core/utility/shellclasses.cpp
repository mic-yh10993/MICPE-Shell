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
// Explorer clone
//
// shellclasses.cpp
//
// C++ wrapper classes for COM interfaces and shell objects
//
// Martin Fuchs, 20.07.2003
//


#include <precomp.h>
#include <ShObjIdl.h>
#include "../micpe/win11menu.h"


#ifdef _MS_VER
#pragma comment(lib, "shell32") // link to shell32.dll
#endif


// work around GCC's wide string constant bug
#ifdef __GNUC__
const LPCTSTR sCFSTR_SHELLIDLIST = TEXT("Shell IDList Array");
#endif


// helper functions for string copying

/*LPSTR strcpyn(LPSTR dest, LPCSTR source, size_t count)
{
    LPCSTR s;
    LPSTR d = dest;

    for(s=source; count&&(*d++=*s++); )
        count--;

    return dest;
}

LPWSTR wcscpyn(LPWSTR dest, LPCWSTR source, size_t count)
{
    LPCWSTR s;
    LPWSTR d = dest;

    for(s=source; count&&(*d++=*s++); )
        count--;

    return dest;
}*/


String COMException::toString() const
{
    TCHAR msg[4 * BUFFER_LEN];
#ifdef __STDC_WANT_SECURE_LIB__
    int l = 4 * BUFFER_LEN;
#endif
    LPTSTR p = msg;

    int n = _stprintf_s2(p, l, TEXT("%s\nContext: %s"), super::ErrorMessage(), (LPCTSTR)_context.toString());
    p += n;
#ifdef __STDC_WANT_SECURE_LIB__
    l -= n;
#endif

    if (_file)
        p += _stprintf_s2(p, l, TEXT("\nLocation: %hs:%d"), _file, _line);

    return msg;
}


/// Exception Handler for COM exceptions

void HandleException(COMException &e, HWND hwnd)
{
    String msg = e.toString();

    SetLastError(0);

    if (hwnd && !IsWindowVisible(hwnd))
        hwnd = 0;

    MessageBox(hwnd, msg, TEXT("ShellClasses Exception"), MB_ICONHAND | MB_OK);

    // If displaying the error message box _with_ parent was not successfull, display it now without a parent window.
    if (GetLastError() == ERROR_INVALID_WINDOW_HANDLE)
        MessageBox(0, msg, TEXT("ShellClasses Exception"), MB_ICONHAND | MB_OK);
}


// common IMalloc object

CommonShellMalloc ShellMalloc::s_cmn_shell_malloc;


// common desktop object

ShellFolder &GetDesktopFolder()
{
    static CommonDesktop s_desktop;

    // initialize s_desktop
    s_desktop.init();

    return s_desktop;
}


void CommonDesktop::init()
{
    CONTEXT("CommonDesktop::init()");

    if (!_desktop)
        _desktop = new ShellFolder;
}

CommonDesktop::~CommonDesktop()
{
    if (_desktop)
        delete _desktop;
}


HRESULT path_from_pidlA(IShellFolder *folder, LPCITEMIDLIST pidl, LPSTR buffer, int len)
{
    CONTEXT("path_from_pidlA()");

    StrRetA str;

    HRESULT hr = folder->GetDisplayNameOf(pidl, SHGDN_FORPARSING, &str);

    if (SUCCEEDED(hr))
        str.GetString(pidl->mkid, buffer, len);
    else
        buffer[0] = '\0';

    return hr;
}

HRESULT path_from_pidlW(IShellFolder *folder, LPCITEMIDLIST pidl, LPWSTR buffer, int len)
{
    CONTEXT("path_from_pidlW()");

    StrRetW str;

    HRESULT hr = folder->GetDisplayNameOf(pidl, SHGDN_FORPARSING, &str);

    if (SUCCEEDED(hr))
        str.GetString(pidl->mkid, buffer, len);
    else
        buffer[0] = '\0';

    return hr;
}

HRESULT name_from_pidl(IShellFolder *folder, LPCITEMIDLIST pidl, LPTSTR buffer, int len, SHGDNF flags)
{
    CONTEXT("name_from_pidl()");

    StrRet str;

    HRESULT hr = folder->GetDisplayNameOf(pidl, flags, &str);

    if (SUCCEEDED(hr))
        str.GetString(pidl->mkid, buffer, len);
    else
        buffer[0] = '\0';

    return hr;
}


#ifndef _NO_COMUTIL

ShellFolder::ShellFolder()
{
    CONTEXT("ShellFolder::ShellFolder()");

    IShellFolder *desktop;

    CHECKERROR(SHGetDesktopFolder(&desktop));

    super::Attach(desktop);
    desktop->AddRef();
}

ShellFolder::ShellFolder(IShellFolder *p)
    :  super(p)
{
    CONTEXT("ShellFolder::ShellFolder(IShellFolder*)");

    p->AddRef();
}

ShellFolder::ShellFolder(IShellFolder *parent, LPCITEMIDLIST pidl)
{
    CONTEXT("ShellFolder::ShellFolder(IShellFolder*, LPCITEMIDLIST)");

    IShellFolder *ptr;

    if (!pidl)
        CHECKERROR(E_INVALIDARG);

    if (pidl && pidl->mkid.cb)
        CHECKERROR(parent->BindToObject(pidl, 0, IID_IShellFolder, (LPVOID *)&ptr));
    else
        ptr = parent;

    super::Attach(ptr);
    ptr->AddRef();
}

ShellFolder::ShellFolder(LPCITEMIDLIST pidl)
{
    CONTEXT("ShellFolder::ShellFolder(LPCITEMIDLIST)");

    IShellFolder *ptr;
    IShellFolder *parent = GetDesktopFolder();

    if (pidl && pidl->mkid.cb)
        CHECKERROR(parent->BindToObject(pidl, 0, IID_IShellFolder, (LPVOID *)&ptr));
    else
        ptr = parent;

    super::Attach(ptr);
    ptr->AddRef();
}

void ShellFolder::attach(IShellFolder *parent, LPCITEMIDLIST pidl)
{
    CONTEXT("ShellFolder::attach(IShellFolder*, LPCITEMIDLIST)");

    IShellFolder *ptr;

    if (pidl && pidl->mkid.cb)
        CHECKERROR(parent->BindToObject(pidl, 0, IID_IShellFolder, (LPVOID *)&ptr));
    else
        ptr = parent;

    super::Attach(ptr);
    ptr->AddRef();
}

#else // _com_ptr not available -> use SIfacePtr

ShellFolder::ShellFolder()
{
    CONTEXT("ShellFolder::ShellFolder()");

    CHECKERROR(SHGetDesktopFolder(&_p));

    _p->AddRef();
}

ShellFolder::ShellFolder(IShellFolder *p)
    :  super(p)
{
    CONTEXT("ShellFolder::ShellFolder(IShellFolder*)");

    _p->AddRef();
}

ShellFolder::ShellFolder(IShellFolder *parent, LPCITEMIDLIST pidl)
{
    CONTEXT("ShellFolder::ShellFolder(IShellFolder*, LPCITEMIDLIST)");

    if (pidl && pidl->mkid.cb)
        CHECKERROR(parent->BindToObject(pidl, 0, IID_IShellFolder, (LPVOID *)&_p));
    else
        _p = GetDesktopFolder();

    _p->AddRef();
}

ShellFolder::ShellFolder(LPCITEMIDLIST pidl)
{
    CONTEXT("ShellFolder::ShellFolder(LPCITEMIDLIST)");

    if (pidl && pidl->mkid.cb)
        CHECKERROR(GetDesktopFolder()->BindToObject(pidl, 0, IID_IShellFolder, (LPVOID *)&_p));
    else
        _p = GetDesktopFolder();

    _p->AddRef();
}

void ShellFolder::attach(IShellFolder *parent, LPCITEMIDLIST pidl)
{
    CONTEXT("ShellFolder::ShellFolder(IShellFolder*, LPCITEMIDLIST)");

    IShellFolder *h = _p;

    CHECKERROR(parent->BindToObject(pidl, 0, IID_IShellFolder, (LPVOID *)&_p));

    _p->AddRef();
    h->Release();
}

#endif

String ShellFolder::get_name(LPCITEMIDLIST pidl, SHGDNF flags) const
{
    CONTEXT("ShellFolder::get_name()");

    TCHAR buffer[MAX_PATH];
    StrRet strret;

    HRESULT hr = ((IShellFolder *)*const_cast<ShellFolder *>(this))->GetDisplayNameOf(pidl, flags, &strret);

    if (hr == S_OK)
        strret.GetString(pidl->mkid, buffer, COUNTOF(buffer));
    else {
        CHECKERROR(hr);
        *buffer = TEXT('\0');
    }

    return buffer;
}


void ShellPath::split(ShellPath &parent, ShellPath &obj) const
{
    SHITEMID *piid, *piidLast;
    int size = 0;

    // find last item-id and calculate total size of pidl
    for (piid = piidLast = &_p->mkid; piid->cb;) {
        piidLast = piid;
        size += (piid->cb);
        piid = (SHITEMID *)((LPBYTE)piid + (piid->cb));
    }

    // copy parent folder portion
    size -= piidLast->cb;  // don't count "object" item-id

    if (size > 0)
        parent.assign(_p, size);

    // copy "object" portion
    obj.assign((ITEMIDLIST *)piidLast, piidLast->cb);
}

void ShellPath::GetUIObjectOf(REFIID riid, LPVOID *ppvOut, HWND hWnd, ShellFolder &sf)
{
    CONTEXT("ShellPath::GetUIObjectOf()");

    ShellPath parent, obj;

    split(parent, obj);

    LPCITEMIDLIST idl = obj;

    if (parent && parent->mkid.cb)
        // use the IShellFolder of the parent
        CHECKERROR(ShellFolder((IShellFolder *)sf, parent)->GetUIObjectOf(hWnd, 1, &idl, riid, 0, ppvOut));
    else // else use desktop folder
        CHECKERROR(sf->GetUIObjectOf(hWnd, 1, &idl, riid, 0, ppvOut));
}

#if 0   // ILCombine() was missing in previous versions of MinGW and is not exported from shell32.dll on Windows 2000.

// convert an item id list from relative to absolute (=relative to the desktop) format
ShellPath ShellPath::create_absolute_pidl(LPCITEMIDLIST parent_pidl) const
{
    CONTEXT("ShellPath::create_absolute_pidl()");

    return ILCombine(parent_pidl, _p);

    /* seems to work only for NT upwards
         // create a new item id list with _p append behind parent_pidl
        int l1 = ILGetSize(parent_pidl) - sizeof(USHORT/ SHITEMID::cb /);
        int l2 = ILGetSize(_p);

        LPITEMIDLIST p = (LPITEMIDLIST) _malloc->Alloc(l1+l2);

        memcpy(p, parent_pidl, l1);
        memcpy((LPBYTE)p+l1, _p, l2);

        return p;
    */
}

#else

ShellPath ShellPath::create_absolute_pidl(LPCITEMIDLIST parent_pidl) const
{
    CONTEXT("ShellPath::create_absolute_pidl()");

    static DynamicFct<LPITEMIDLIST(WINAPI *)(LPCITEMIDLIST, LPCITEMIDLIST)> ILCombine(TEXT("SHELL32"), 25);

    if (ILCombine)
        return (*ILCombine)(parent_pidl, _p);

    // create a new item id list with _p append behind parent_pidl
    int l1 = ILGetSize(parent_pidl) - sizeof(USHORT/*SHITEMID::cb*/);
    int l2 = ILGetSize(_p);

    LPITEMIDLIST p = (LPITEMIDLIST) _malloc->Alloc(l1 + l2);

    memcpy(p, parent_pidl, l1);
    memcpy((LPBYTE)p + l1, _p, l2);

    return p;
}

#endif

// local implementation of ILGetSize() to replace missing export on Windows 2000
UINT ILGetSize_local(LPCITEMIDLIST pidl)
{
    if (!pidl)
        return 0;

    int l = sizeof(USHORT/*SHITEMID::cb*/);

    while (pidl->mkid.cb) {
        l += pidl->mkid.cb;
        pidl = LPCITEMIDLIST((LPBYTE)pidl + pidl->mkid.cb);
    }

    return l;
}


#ifndef _SHFOLDER_H_
#define CSIDL_FLAG_CREATE   0x8000
#endif

/// file system path of special folder
SpecialFolderFSPath::SpecialFolderFSPath(int folder, HWND hwnd)
{
    _fullpath[0] = '\0';

#ifdef UNICODE
    static DynamicFct<BOOL (__stdcall *)(HWND hwnd, LPTSTR pszPath, int csidl, BOOL fCreate)> s_pSHGetSpecialFolderPath(TEXT("shell32"), "SHGetSpecialFolderPathW");
#else
    static DynamicFct<BOOL (__stdcall *)(HWND hwnd, LPTSTR pszPath, int csidl, BOOL fCreate)> s_pSHGetSpecialFolderPath(TEXT("shell32"), "SHGetSpecialFolderPathA");
#endif
    if (*s_pSHGetSpecialFolderPath)
        (*s_pSHGetSpecialFolderPath)(hwnd, _fullpath, folder, TRUE);
    else {
        // SHGetSpecialFolderPath() is not compatible to WIN95/NT4
#ifdef UNICODE
        static DynamicFct<HRESULT(__stdcall *)(HWND hwnd, int csidl, HANDLE hToken, DWORD dwFlags, LPTSTR pszPath)> s_pSHGetFolderPath_shell32(TEXT("shell32"), "SHGetFolderPathW");
#else
        static DynamicFct<HRESULT(__stdcall *)(HWND hwnd, int csidl, HANDLE hToken, DWORD dwFlags, LPTSTR pszPath)> s_pSHGetFolderPath_shell32(TEXT("shell32"), "SHGetFolderPathA");
#endif
        if (*s_pSHGetFolderPath_shell32)
            (*s_pSHGetFolderPath_shell32)(hwnd, folder | CSIDL_FLAG_CREATE, 0, 0, _fullpath);
        else {
            // SHGetFolderPath() is only present in shfolder.dll on some platforms.
#ifdef UNICODE
            static DynamicLoadLibFct<HRESULT(__stdcall *)(HWND hwnd, int csidl, HANDLE hToken, DWORD dwFlags, LPTSTR pszPath)> s_pSHGetFolderPath_shfolder(TEXT("shfolder"), "SHGetFolderPathW");
#else
            static DynamicLoadLibFct<HRESULT(__stdcall *)(HWND hwnd, int csidl, HANDLE hToken, DWORD dwFlags, LPTSTR pszPath)> s_pSHGetFolderPath_shfolder(TEXT("shfolder"), "SHGetFolderPathA");
#endif
            if (*s_pSHGetFolderPath_shfolder)
                (*s_pSHGetFolderPath_shfolder)(hwnd, folder | CSIDL_FLAG_CREATE, 0, 0, _fullpath);
        }
    }
}


void CtxMenuInterfaces::reset()
{
    _pctxmenu = NULL;
    _pctxmenu2 = NULL;
    _pctxmenu3 = NULL;
}

bool CtxMenuInterfaces::HandleMenuMsg(UINT nmsg, WPARAM wparam, LPARAM lparam)
{
    if (_pctxmenu3) {
        if (SUCCEEDED(_pctxmenu3->HandleMenuMsg(nmsg, wparam, lparam)))
            return true;
    }

    if (_pctxmenu2)
        if (SUCCEEDED(_pctxmenu2->HandleMenuMsg(nmsg, wparam, lparam)))
            return true;

    return false;
}

IContextMenu *CtxMenuInterfaces::query_interfaces(IContextMenu *pcm1)
{
    IContextMenu *pcm = NULL;

    reset();

    // Get the higher version context menu interfaces.
    if (pcm1->QueryInterface(IID_IContextMenu3, (void **)&pcm) == NOERROR)
        _pctxmenu3 = (LPCONTEXTMENU3)pcm;
    else
        if (pcm1->QueryInterface(IID_IContextMenu2, (void **)&pcm) == NOERROR)
            _pctxmenu2 = (LPCONTEXTMENU2)pcm;

    if (pcm) {
        pcm1->Release();
        _pctxmenu = pcm;
        return pcm;
    } else {
        _pctxmenu = pcm1;
        return pcm1;
    }
}


// ---------------------------------------------------------------------------
// MICPE-Shell self-implemented file operations (503 field failure:
// right-click rename/delete/etc. could not complete in the PE).
// Twin of plugins/explorer/src/fileops.rs; keep the log lines and
// semantics in step. GPL-3.0-or-later.
// ---------------------------------------------------------------------------
#include <sddl.h>

void MicpeFileOpsLog(const WCHAR *fmt, ...)
{
    WCHAR buf[1024];
    va_list ap;
    va_start(ap, fmt);
    _vsnwprintf_s(buf, _countof(buf), _TRUNCATE, fmt, ap);
    va_end(ap);
    WCHAR path[MAX_PATH];
    if (GetTempPathW(MAX_PATH, path)) {
        wcscat_s(path, L"micpe-open.log");
        FILE *f = NULL;
        if (_wfopen_s(&f, path, L"a") == 0 && f) {
            fwprintf(f, L"core-fileops: %s\n", buf);
            fclose(f);
        }
    }
}

namespace {

struct MicpeUndoOp {
    int kind; // 0 move pairs, 1 copy-created, 2 recycle triples
    std::vector<std::wstring> a, b, c;
};
std::vector<MicpeUndoOp> &MicpeUndoStack()
{
    static std::vector<MicpeUndoOp> stack;
    return stack;
}
void MicpePushUndo(const MicpeUndoOp &op)
{
    std::vector<MicpeUndoOp> &s = MicpeUndoStack();
    s.push_back(op);
    if (s.size() > 32)
        s.erase(s.begin());
    MicpeFileOpsLog(L"fileops undo-stack depth=%u", (unsigned)s.size());
}

std::wstring MicpeLeaf(const std::wstring &path)
{
    size_t pos = path.find_last_of(L"\\/");
    return pos == std::wstring::npos ? path : path.substr(pos + 1);
}
bool MicpeExists(const std::wstring &path)
{
    return GetFileAttributesW(path.c_str()) != INVALID_FILE_ATTRIBUTES;
}
bool MicpeIsDir(const std::wstring &path)
{
    DWORD a = GetFileAttributesW(path.c_str());
    return a != INVALID_FILE_ATTRIBUTES && (a & FILE_ATTRIBUTE_DIRECTORY) != 0;
}
unsigned long long MicpePathSize(const std::wstring &path, int depth = 0)
{
    WIN32_FILE_ATTRIBUTE_DATA fad;
    if (!GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &fad))
        return 0;
    if (!(fad.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY))
        return ((unsigned long long)fad.nFileSizeHigh << 32) | fad.nFileSizeLow;
    if (depth > 16)
        return 0;
    unsigned long long total = 0;
    WIN32_FIND_DATAW fd;
    HANDLE h = FindFirstFileW((path + L"\\*").c_str(), &fd);
    if (h == INVALID_HANDLE_VALUE)
        return 0;
    do {
        if (!wcscmp(fd.cFileName, L".") || !wcscmp(fd.cFileName, L".."))
            continue;
        total += MicpePathSize(path + L"\\" + fd.cFileName, depth + 1);
    } while (FindNextFileW(h, &fd));
    FindClose(h);
    return total;
}
bool MicpeRemovePath(const std::wstring &path)
{
    DWORD a = GetFileAttributesW(path.c_str());
    if (a == INVALID_FILE_ATTRIBUTES)
        return false;
    if (a & FILE_ATTRIBUTE_DIRECTORY) {
        WIN32_FIND_DATAW fd;
        HANDLE h = FindFirstFileW((path + L"\\*").c_str(), &fd);
        if (h != INVALID_HANDLE_VALUE) {
            do {
                if (!wcscmp(fd.cFileName, L".") || !wcscmp(fd.cFileName, L".."))
                    continue;
                MicpeRemovePath(path + L"\\" + fd.cFileName);
            } while (FindNextFileW(h, &fd));
            FindClose(h);
        }
        return RemoveDirectoryW(path.c_str()) != 0;
    }
    SetFileAttributesW(path.c_str(), FILE_ATTRIBUTE_NORMAL);
    return DeleteFileW(path.c_str()) != 0;
}
bool MicpeCopyPath(const std::wstring &src, const std::wstring &dst)
{
    if (MicpeIsDir(src)) {
        CreateDirectoryW(dst.c_str(), NULL);
        WIN32_FIND_DATAW fd;
        HANDLE h = FindFirstFileW((src + L"\\*").c_str(), &fd);
        if (h == INVALID_HANDLE_VALUE)
            return MicpeExists(dst);
        bool ok = true;
        do {
            if (!wcscmp(fd.cFileName, L".") || !wcscmp(fd.cFileName, L".."))
                continue;
            if (!MicpeCopyPath(src + L"\\" + fd.cFileName, dst + L"\\" + fd.cFileName))
                ok = false;
        } while (FindNextFileW(h, &fd));
        FindClose(h);
        return ok;
    }
    return CopyFileW(src.c_str(), dst.c_str(), FALSE) != 0;
}
bool MicpeMovePath(const std::wstring &src, const std::wstring &dst)
{
    if (MoveFileExW(src.c_str(), dst.c_str(), MOVEFILE_COPY_ALLOWED))
        return true;
    if (MicpeCopyPath(src, dst))
        return MicpeRemovePath(src);
    return false;
}
std::wstring MicpeUniqueDest(const std::wstring &dir, const std::wstring &name)
{
    size_t dot = name.find_last_of(L'.');
    std::wstring stem = dot == std::wstring::npos ? name : name.substr(0, dot);
    std::wstring ext = dot == std::wstring::npos ? L"" : name.substr(dot);
    std::wstring cand = dir + L"\\" + stem + L" - 副本" + ext;
    if (!MicpeExists(cand))
        return cand;
    for (int i = 2; i < 1000; ++i) {
        WCHAR buf[MAX_PATH];
        _snwprintf_s(buf, _countof(buf), _TRUNCATE, L"%s\\%s - 副本 (%d)%s",
                     dir.c_str(), stem.c_str(), i, ext.c_str());
        if (!MicpeExists(buf))
            return buf;
    }
    return cand;
}
std::wstring MicpeCurrentSid()
{
    HANDLE tok = NULL;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &tok))
        return L"S-1-5-18";
    DWORD need = 0;
    GetTokenInformation(tok, TokenUser, NULL, 0, &need);
    std::vector<BYTE> buf(need > 64 ? need : 64);
    std::wstring sid = L"S-1-5-18";
    if (GetTokenInformation(tok, TokenUser, buf.data(), (DWORD)buf.size(), &need)) {
        LPWSTR psz = NULL;
        if (ConvertSidToStringSidW(((TOKEN_USER *)buf.data())->User.Sid, &psz) && psz) {
            sid = psz;
            LocalFree(psz);
        }
    }
    CloseHandle(tok);
    return sid;
}
bool MicpeRecycleOne(const std::wstring &path, std::wstring &rOut, std::wstring &iOut)
{
    if (path.size() < 3 || path[1] != L':')
        return false;
    std::wstring bin = path.substr(0, 2) + L"\\$Recycle.Bin\\" + MicpeCurrentSid();
    // create $Recycle.Bin\<SID> level by level
    CreateDirectoryW((path.substr(0, 2) + L"\\$Recycle.Bin").c_str(), NULL);
    CreateDirectoryW(bin.c_str(), NULL);
    if (!MicpeIsDir(bin))
        return false;
    std::wstring leaf = MicpeLeaf(path);
    size_t dot = leaf.find_last_of(L'.');
    std::wstring ext = dot == std::wstring::npos ? L"" : leaf.substr(dot);
    FILETIME ft;
    GetSystemTimeAsFileTime(&ft);
    unsigned long long stamp = ((unsigned long long)ft.dwHighDateTime << 32) | ft.dwLowDateTime;
    for (int i = 0; i < 100; ++i) {
        WCHAR tag[64];
        _snwprintf_s(tag, _countof(tag), _TRUNCATE, L"%llX%X", stamp & 0xFFFFFFFFFFFFULL, i);
        std::wstring r = bin + L"\\$R" + tag + ext;
        std::wstring ip = bin + L"\\$I" + tag + ext;
        if (MicpeExists(r) || MicpeExists(ip))
            continue;
        // $I v2: version, size, deletion FILETIME, path chars, path
        HANDLE hf = CreateFileW(ip.c_str(), GENERIC_WRITE, 0, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
        if (hf == INVALID_HANDLE_VALUE)
            return false;
        long long version = 2;
        long long size = (long long)MicpePathSize(path);
        int chars = (int)path.size() + 1;
        DWORD wrote = 0;
        WriteFile(hf, &version, 8, &wrote, NULL);
        WriteFile(hf, &size, 8, &wrote, NULL);
        WriteFile(hf, &ft, 8, &wrote, NULL);
        WriteFile(hf, &chars, 4, &wrote, NULL);
        WriteFile(hf, path.c_str(), chars * 2, &wrote, NULL);
        CloseHandle(hf);
        if (MoveFileExW(path.c_str(), r.c_str(), 0)) {
            MicpeFileOpsLog(L"fileops recycle ok '%s' -> '%s'", path.c_str(), r.c_str());
            rOut = r;
            iOut = ip;
            return true;
        }
        DeleteFileW(ip.c_str());
        MicpeFileOpsLog(L"fileops recycle move failed '%s' err=%lu", path.c_str(), GetLastError());
        return false;
    }
    return false;
}

} // namespace

bool MicpeFileOpsCopyCut(HWND hwnd, const std::vector<std::wstring> &paths, bool cut)
{
    if (paths.empty())
        return false;
    size_t chars = 1;
    for (size_t i = 0; i < paths.size(); ++i)
        chars += paths[i].size() + 1;
    HGLOBAL hdrop = GlobalAlloc(GMEM_MOVEABLE, 20 + chars * 2);
    if (!hdrop)
        return false;
    BYTE *mem = (BYTE *)GlobalLock(hdrop);
    if (!mem) {
        GlobalFree(hdrop);
        return false;
    }
    memset(mem, 0, 20 + chars * 2);
    *(DWORD *)mem = 20;      // DROPFILES.pFiles
    *(int *)(mem + 16) = 1;  // fWide
    WCHAR *dst = (WCHAR *)(mem + 20);
    for (size_t i = 0; i < paths.size(); ++i) {
        wcscpy_s(dst, paths[i].size() + 1, paths[i].c_str());
        dst += paths[i].size() + 1;
    }
    GlobalUnlock(hdrop);
    HGLOBAL heff = GlobalAlloc(GMEM_MOVEABLE, 4);
    if (heff) {
        DWORD *m = (DWORD *)GlobalLock(heff);
        if (m) {
            *m = cut ? 2 : 1;
            GlobalUnlock(heff);
        }
    }
    bool ok = false;
    if (OpenClipboard(hwnd)) {
        EmptyClipboard();
        ok = SetClipboardData(CF_HDROP, hdrop) != NULL;
        if (ok && heff) {
            UINT fmt = RegisterClipboardFormatW(L"Preferred DropEffect");
            if (!fmt || !SetClipboardData(fmt, heff))
                GlobalFree(heff);
        } else if (heff) {
            GlobalFree(heff);
        }
        CloseClipboard();
    }
    if (!ok)
        GlobalFree(hdrop);
    MicpeFileOpsLog(L"fileops %s paths=%u clipboard=%d first='%s'",
                    cut ? L"cut" : L"copy", (unsigned)paths.size(), ok ? 1 : 0,
                    paths[0].c_str());
    return ok;
}

bool MicpeFileOpsPaste(HWND hwnd, const std::wstring &destDir)
{
    std::vector<std::wstring> paths;
    bool cut = false;
    if (OpenClipboard(hwnd)) {
        HANDLE h = GetClipboardData(CF_HDROP);
        if (h) {
            UINT n = DragQueryFileW((HDROP)h, 0xFFFFFFFF, NULL, 0);
            for (UINT i = 0; i < n; ++i) {
                WCHAR buf[MAX_PATH * 2];
                if (DragQueryFileW((HDROP)h, i, buf, _countof(buf)))
                    paths.push_back(buf);
            }
            UINT fmt = RegisterClipboardFormatW(L"Preferred DropEffect");
            HANDLE he = fmt ? GetClipboardData(fmt) : NULL;
            if (he) {
                DWORD *m = (DWORD *)GlobalLock(he);
                if (m) {
                    cut = (*m & 2) != 0;
                    GlobalUnlock(he);
                }
            }
        }
        CloseClipboard();
    }
    if (paths.empty()) {
        MicpeFileOpsLog(L"fileops paste: clipboard empty");
        return false;
    }
    MicpeFileOpsLog(L"fileops paste dest='%s' paths=%u cut=%d",
                    destDir.c_str(), (unsigned)paths.size(), cut ? 1 : 0);
    MicpeUndoOp undo;
    undo.kind = cut ? 0 : 1;
    int okCount = 0;
    for (size_t i = 0; i < paths.size(); ++i) {
        const std::wstring &src = paths[i];
        if (!MicpeExists(src))
            continue;
        std::wstring dst = destDir + L"\\" + MicpeLeaf(src);
        if (dst == src) {
            if (cut)
                continue;
            dst = MicpeUniqueDest(destDir, MicpeLeaf(src));
        } else if (MicpeExists(dst)) {
            std::wstring parent = src.substr(0, src.find_last_of(L"\\/"));
            if (parent == destDir && !cut) {
                dst = MicpeUniqueDest(destDir, MicpeLeaf(src));
            } else {
                std::wstring text = L"目标已存在同名项目：\n" + dst +
                                    L"\n\n是 = 替换，否 = 跳过，取消 = 取消全部";
                int r = MessageBoxW(hwnd, text.c_str(), L"替换或跳过文件",
                                    MB_YESNOCANCEL | MB_ICONWARNING);
                MicpeFileOpsLog(L"fileops conflict dst='%s' answer=%d", dst.c_str(), r);
                if (r == IDCANCEL)
                    break;
                if (r != IDYES)
                    continue;
                MicpeRemovePath(dst);
            }
        }
        bool ok = cut ? MicpeMovePath(src, dst) : MicpeCopyPath(src, dst);
        MicpeFileOpsLog(L"fileops paste %s '%s' -> '%s'", ok ? L"ok" : L"failed",
                        src.c_str(), dst.c_str());
        if (ok) {
            ++okCount;
            undo.a.push_back(src);
            undo.b.push_back(dst);
            SHChangeNotify(cut ? SHCNE_RENAMEITEM : SHCNE_CREATE, SHCNF_PATH,
                           dst.c_str(), NULL);
        } else {
            MessageBoxW(hwnd, (L"无法" + std::wstring(cut ? L"移动 " : L"复制 ") +
                               MicpeLeaf(src)).c_str(),
                        L"文件操作", MB_OK | MB_ICONERROR);
        }
    }
    if (cut && okCount > 0 && OpenClipboard(hwnd)) {
        EmptyClipboard();
        CloseClipboard();
    }
    if (!undo.b.empty())
        MicpePushUndo(undo);
    MicpeFileOpsLog(L"fileops paste done ok=%d/%u", okCount, (unsigned)paths.size());
    return okCount > 0;
}

bool MicpeFileOpsDelete(HWND hwnd, const std::vector<std::wstring> &paths, bool permanent)
{
    if (paths.empty())
        return false;
    std::wstring names;
    for (size_t i = 0; i < paths.size(); ++i) {
        if (i)
            names += L"\n";
        names += MicpeLeaf(paths[i]);
    }
    std::wstring text = permanent
        ? L"确定要永久删除以下项目吗？此操作无法撤销。\n\n" + names
        : L"确定要删除以下项目吗？\n\n" + names;
    int r = MessageBoxW(hwnd, text.c_str(),
                        permanent ? L"永久删除文件" : L"删除文件",
                        MB_YESNO | MB_ICONWARNING);
    MicpeFileOpsLog(L"fileops delete confirm permanent=%d paths=%u answer=%d",
                    permanent ? 1 : 0, (unsigned)paths.size(), r);
    if (r != IDYES)
        return false;
    MicpeUndoOp undo;
    undo.kind = 2;
    int okCount = 0;
    for (size_t i = 0; i < paths.size(); ++i) {
        const std::wstring &path = paths[i];
        if (!MicpeExists(path))
            continue;
        std::wstring rp, ip;
        if (!permanent && MicpeRecycleOne(path, rp, ip)) {
            undo.a.push_back(path);
            undo.b.push_back(rp);
            undo.c.push_back(ip);
            ++okCount;
            SHChangeNotify(SHCNE_DELETE, SHCNF_PATH, path.c_str(), NULL);
            continue;
        }
        if (!permanent)
            MicpeFileOpsLog(L"fileops delete recycle unavailable, permanent fallback '%s'", path.c_str());
        if (MicpeRemovePath(path)) {
            ++okCount;
            MicpeFileOpsLog(L"fileops delete permanent ok '%s'", path.c_str());
            SHChangeNotify(SHCNE_DELETE, SHCNF_PATH, path.c_str(), NULL);
        } else {
            MicpeFileOpsLog(L"fileops delete failed '%s' err=%lu", path.c_str(), GetLastError());
            MessageBoxW(hwnd, (L"无法删除 " + MicpeLeaf(path)).c_str(),
                        L"删除文件", MB_OK | MB_ICONERROR);
        }
    }
    if (!undo.a.empty())
        MicpePushUndo(undo);
    MicpeFileOpsLog(L"fileops delete done ok=%d/%u", okCount, (unsigned)paths.size());
    return okCount > 0;
}

bool MicpeFileOpsUndo(HWND hwnd)
{
    (void)hwnd;
    std::vector<MicpeUndoOp> &s = MicpeUndoStack();
    if (s.empty()) {
        MicpeFileOpsLog(L"fileops undo: stack empty");
        return false;
    }
    MicpeUndoOp op = s.back();
    s.pop_back();
    int ok = 0;
    if (op.kind == 0) {
        for (size_t i = 0; i < op.a.size(); ++i) {
            if (MicpeExists(op.b[i]) && !MicpeExists(op.a[i]) && MicpeMovePath(op.b[i], op.a[i])) {
                ++ok;
                MicpeFileOpsLog(L"fileops undo move '%s' -> '%s'", op.b[i].c_str(), op.a[i].c_str());
            }
        }
    } else if (op.kind == 1) {
        for (size_t i = 0; i < op.b.size(); ++i) {
            if (MicpeRemovePath(op.b[i])) {
                ++ok;
                MicpeFileOpsLog(L"fileops undo copy removed '%s'", op.b[i].c_str());
            }
        }
    } else {
        for (size_t i = 0; i < op.a.size(); ++i) {
            if (MicpeExists(op.b[i]) && !MicpeExists(op.a[i]) &&
                MoveFileExW(op.b[i].c_str(), op.a[i].c_str(), MOVEFILE_COPY_ALLOWED)) {
                DeleteFileW(op.c[i].c_str());
                ++ok;
                MicpeFileOpsLog(L"fileops undo recycle '%s' -> '%s'", op.b[i].c_str(), op.a[i].c_str());
            }
        }
    }
    MicpeFileOpsLog(L"fileops undo done ok=%d depth=%u", ok, (unsigned)s.size());
    return ok > 0;
}

void MicpeFileOpsProperties(HWND hwnd, const std::wstring &path)
{
    WIN32_FILE_ATTRIBUTE_DATA fad = {0};
    GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &fad);
    bool isDir = (fad.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
    std::wstring leaf = MicpeLeaf(path);
    size_t dot = leaf.find_last_of(L'.');
    std::wstring kind = isDir ? L"文件夹"
        : (dot == std::wstring::npos ? L"文件" : leaf.substr(dot + 1) + L" 文件");
    std::wstring parent = path.substr(0, path.find_last_of(L"\\/"));
    unsigned long long size = MicpePathSize(path);
    SYSTEMTIME st;
    WCHAR when[64] = L"-";
    FILETIME local;
    if (FileTimeToLocalFileTime(&fad.ftLastWriteTime, &local) &&
        FileTimeToSystemTime(&local, &st)) {
        _snwprintf_s(when, _countof(when), _TRUNCATE, L"%04d-%02d-%02d %02d:%02d:%02d",
                     st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond);
    }
    WCHAR text[2048];
    _snwprintf_s(text, _countof(text), _TRUNCATE,
                 L"名称：%s\n类型：%s\n位置：%s\n大小：%llu 字节\n修改时间：%s\n只读：%s",
                 leaf.c_str(), kind.c_str(), parent.c_str(), size, when,
                 (fad.dwFileAttributes & FILE_ATTRIBUTE_READONLY) ? L"是" : L"否");
    MicpeFileOpsLog(L"fileops properties self-dialog path='%s' size=%llu", path.c_str(), size);
    MessageBoxW(hwnd, text, (leaf + L" 属性").c_str(), MB_OK | MB_ICONINFORMATION);
}


HRESULT ShellFolderContextMenu(IShellFolder *shell_folder, HWND hwndParent, int cidl,
                               LPCITEMIDLIST *apidl, int x, int y, CtxMenuInterfaces &cm_ifs, IShellView *psv)
{
    IContextMenu *pcm;

    HRESULT hr = shell_folder->GetUIObjectOf(hwndParent, cidl, apidl, IID_IContextMenu, NULL, (LPVOID *)&pcm);
    //  HRESULT hr = CDefFolderMenu_Create2(dir?dir->_pidl:DesktopFolder(), hwndParent, 1, &pidl, shell_folder, NULL, 0, NULL, &pcm);

    if (SUCCEEDED(hr)) {
        pcm = cm_ifs.query_interfaces(pcm);

        HMENU hmenu = CreatePopupMenu();

        if (hmenu) {
            UINT flags = CMF_NORMAL | CMF_EXPLORE | CMF_EXTENDEDVERBS;
            if (!g_Globals._isNT5) flags |= CMF_CANRENAME;

            hr = pcm->QueryContextMenu(hmenu, 0, FCIDM_SHVIEWFIRST, FCIDM_SHVIEWLAST, flags);

            if (SUCCEEDED(hr)) {
                UINT idCmd = MicpeTrackWin11Menu(hmenu, x, y, hwndParent,
                    [](HMENU, void *ctx) -> CtxMenuInterfaces * { return (CtxMenuInterfaces *)ctx; },
                    &cm_ifs, FCIDM_SHVIEWFIRST);

                cm_ifs.reset();

                if (idCmd) {
                    WCHAR namebuffer[MAX_PATH + 1] = {0};
                    // 503 root cause (desktop rename): GetCommandString
                    // takes the verb *offset*, not the menu id. Passing
                    // idCmd (FCIDM_SHVIEWFIRST-based) always failed, so
                    // "rename" never matched and fell through to
                    // InvokeCommand, which no-ops the view verb.
                    pcm->GetCommandString(idCmd - FCIDM_SHVIEWFIRST, GCS_VERBW, NULL, (char *)namebuffer, MAX_PATH);
                    // filesystem paths of the selection, for the
                    // self-implemented file verbs below
                    std::vector<std::wstring> selPaths;
                    for (int i = 0; i < cidl; ++i) {
                        STRRET sr;
                        if (SUCCEEDED(shell_folder->GetDisplayNameOf(apidl[i],
                                SHGDN_FORPARSING, &sr))) {
                            WCHAR buf[MAX_PATH * 2] = {0};
                            if (SUCCEEDED(StrRetToBufW(&sr, apidl[i], buf, _countof(buf))) &&
                                buf[1] == L':')
                                selPaths.push_back(buf);
                        }
                    }
                    bool shiftDown = GetKeyState(VK_SHIFT) < 0;
                    if (_wcsicmp(namebuffer, L"rename") == 0) {
                        MicpeFileOpsLog(L"context menu fileops-intercept verb='rename' paths=%u", (unsigned)selPaths.size());
                        if (psv) {
                            IFolderView2 *pfv2 = NULL;
                            hr = psv->QueryInterface(IID_IFolderView2, (void**)&pfv2);
                            if (SUCCEEDED(hr)) {
                                hr = pfv2->DoRename();
                                MicpeFileOpsLog(L"fileops rename DoRename hr=0x%08lx", hr);
                                pfv2->Release();
                            }
                        }
                    } else if (!selPaths.empty() && _wcsicmp(namebuffer, L"delete") == 0) {
                        MicpeFileOpsLog(L"context menu fileops-intercept verb='delete'");
                        MicpeFileOpsDelete(hwndParent, selPaths, shiftDown);
                        if (psv) psv->Refresh();
                    } else if (!selPaths.empty() && _wcsicmp(namebuffer, L"cut") == 0) {
                        MicpeFileOpsLog(L"context menu fileops-intercept verb='cut'");
                        MicpeFileOpsCopyCut(hwndParent, selPaths, true);
                    } else if (!selPaths.empty() && _wcsicmp(namebuffer, L"copy") == 0) {
                        MicpeFileOpsLog(L"context menu fileops-intercept verb='copy'");
                        MicpeFileOpsCopyCut(hwndParent, selPaths, false);
                    } else if (!selPaths.empty() && _wcsicmp(namebuffer, L"properties") == 0) {
                        MicpeFileOpsLog(L"context menu fileops-intercept verb='properties'");
                        MicpeFileOpsProperties(hwndParent, selPaths[0]);
                    } else {
                        CMINVOKECOMMANDINFO cmi = { 0 };
                        cmi.cbSize = sizeof(CMINVOKECOMMANDINFO);
                        cmi.fMask = CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE;
                        if (GetKeyState(VK_CONTROL) < 0) cmi.fMask |= CMIC_MASK_CONTROL_DOWN;
                        if (GetKeyState(VK_SHIFT) < 0) cmi.fMask |= CMIC_MASK_SHIFT_DOWN;
                        cmi.hwnd = hwndParent;
                        cmi.lpVerb = (LPCSTR)(INT_PTR)(idCmd - FCIDM_SHVIEWFIRST);
                        cmi.nShow = SW_SHOWNORMAL;

                        hr = pcm->InvokeCommand(&cmi);
                        MicpeFileOpsLog(L"context menu invoke verb='%s' hr=0x%08lx", namebuffer, hr);
                        if (hr == COPYENGINE_E_USER_CANCELLED) hr = S_OK;
                    }
                } else {
                    cm_ifs.reset();
                }
                DestroyMenu(hmenu);
            }
        }

        pcm->Release();
    }

    return hr;
}
