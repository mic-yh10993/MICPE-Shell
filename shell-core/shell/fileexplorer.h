#ifndef _INCLUDE_FILEEXPLORER_H
#define _INCLUDE_FILEEXPLORER_H

#include <ShObjIdl.h>
#include <vector>
#include "../utility/shellbrowserimpl.h"

enum OPEN_WINDOW_MODE {
    OWM_EXPLORE = 1, /// window in explore mode
    OWM_ROOTED = 2, /// "rooted" window with special shell namespace root
    OWM_DETAILS = 4, /// view files in detail mode
    OWM_PIDL = 8,   /// path is given as PIDL, otherwise as LPCTSTR
    OWM_SEPARATE = 16 /// open separate subfolder windows
};

class CFileDialogEventHandler :
    public IFileDialogEvents
{
public:

    //
    // IUnknown methods
    //

    IFACEMETHODIMP QueryInterface(REFIID riid, void** ppv)
    {
        static const QITAB qit[] =
        {
            QITABENT(CFileDialogEventHandler, IFileDialogEvents),
            { 0 }
        };
        return QISearch(this, qit, riid, ppv);
    }

    IFACEMETHODIMP_(ULONG) AddRef()
    {
        return InterlockedIncrement(&m_cRef);
    }

    IFACEMETHODIMP_(ULONG) Release()
    {
        long cRef = InterlockedDecrement(&m_cRef);
        if (!cRef)
        {
            delete this;
        }
        return cRef;
    }

    //
    // IFileDialogEvents methods
    //
    IFACEMETHODIMP OnFolderChanging(IFileDialog*, IShellItem*);
    IFACEMETHODIMP OnFolderChange(IFileDialog *pDlg);
    IFACEMETHODIMP OnFileOk(IFileDialog*);
    IFACEMETHODIMP OnHelp(IFileDialog*) { return S_OK; }
    IFACEMETHODIMP OnSelectionChange(IFileDialog*) { return S_OK; }
    IFACEMETHODIMP OnTypeChange(IFileDialog*) { return S_OK; }
    IFACEMETHODIMP OnShareViolation(IFileDialog*, IShellItem*, FDE_SHAREVIOLATION_RESPONSE*) { return S_OK; }
    IFACEMETHODIMP OnOverwrite(IFileDialog*, IShellItem*, FDE_OVERWRITE_RESPONSE*) { return S_OK; }
    CFileDialogEventHandler() : m_cRef(1), m_DialogInited(FALSE) { }

protected:

    ~CFileDialogEventHandler() { }
    long m_cRef;
    BOOL m_DialogInited;
};

HRESULT CFileDialogEventHandler_CreateInstance(REFIID riid, void **ppv);

#define FILEEXPLORERWINDOWCLASSNAME TEXT("FileExplorerClass")

// MICPE-Shell v0.5.1: the file window is an IShellView host window (Plan B).
// The previous route hosted the system IFileOpenDialog as a pseudo file
// manager; in the real PE that route fails silently (CoCreateInstance /
// Show failing with no window and no error), so folder windows never
// opened. The shell view hosted here is the same mechanism the desktop
// uses (DesktopWindow), which is proven to work in the PE: the desktop
// shell view renders and its context menus work on real hardware.
// Every step of the open chain logs its HRESULT to %TEMP%\micpe-open.log
// so a PE failure names the exact step instead of staying silent.
struct FileExplorerWindow : public PreTranslateWindow, public IShellBrowserImpl {
    typedef PreTranslateWindow super;
    static HWND _hFrame;
    static HHOOK HookHandle;
    FileExplorerWindow(HWND hwnd);
    ~FileExplorerWindow();
    static void ReleaseHook();
    static HWND Create();
    static HWND Create(HWND hwnd, String path);
    static HRESULT OpenDialog(HWND hwnd, String path);

    // *** IOleWindow methods ***
    virtual HRESULT STDMETHODCALLTYPE GetWindow(HWND *lphwnd)
    {
        *lphwnd = _hwnd;
        return S_OK;
    }

    // *** IShellBrowser methods ***
    virtual HRESULT STDMETHODCALLTYPE QueryActiveShellView(IShellView **ppshv)
    {
        if (!_pShellView)
            return E_FAIL;
        _pShellView->AddRef();
        *ppshv = _pShellView;
        return S_OK;
    }
    virtual HRESULT STDMETHODCALLTYPE GetControlWindow(UINT id, HWND *lphwnd)
    {
        return E_NOTIMPL;
    }
    virtual HRESULT STDMETHODCALLTYPE SendControlMsg(UINT id, UINT uMsg, WPARAM wParam, LPARAM lParam, LRESULT *pret)
    {
        return E_NOTIMPL;
    }
    virtual HRESULT STDMETHODCALLTYPE BrowseObject(LPCITEMIDLIST pidl, UINT wFlags);
    virtual HRESULT STDMETHODCALLTYPE OnViewWindowActive(IShellView *ppshv)
    {
        return S_OK;
    }
    virtual HRESULT STDMETHODCALLTYPE SetStatusTextSB(LPCOLESTR lpszStatusText)
    {
        return S_OK;
    }

protected:
    virtual HRESULT OnDefaultCommand(LPIDA pida);

    LRESULT Init(LPCREATESTRUCT pcs);
    LRESULT WndProc(UINT nmsg, WPARAM wparam, LPARAM lparam);
    int Command(int id, int code);

    HRESULT NavigateToPidl(LPCITEMIDLIST pidl, BOOL pushHistory);
    HRESULT NavigateToPath(LPCTSTR path);
    HRESULT GoBack();
    HRESULT GoForward();
    HRESULT GoUp();
    void DestroyView();
    void LayoutView();
    void UpdateChrome();
    RECT ViewRect() const;

    IShellView *_pShellView;
    IShellFolder *_pFolder;
    LPITEMIDLIST _pidl;
    HWND _hView;
    HWND _hBack;
    HWND _hForward;
    HWND _hUp;
    HWND _hAddress;
    std::vector<LPITEMIDLIST> _back;
    std::vector<LPITEMIDLIST> _forward;
    static int s_windowCount;
};


#endif //_INCLUDE_FILEEXPLORER_H