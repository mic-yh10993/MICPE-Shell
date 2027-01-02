#ifndef _INCLUDE_FILEEXPLORER_H
#define _INCLUDE_FILEEXPLORER_H

enum OPEN_WINDOW_MODE {
    OWM_EXPLORE = 1, /// window in explore mode
    OWM_ROOTED = 2, /// "rooted" window with special shell namespace root
    OWM_DETAILS = 4, /// view files in detail mode
    OWM_PIDL = 8,   /// path is given as PIDL, otherwise as LPCTSTR
    OWM_SEPARATE = 16 /// open separate subfolder windows
};

// MICPE-Shell: the Rust file window (MICPE-Explorer.exe) is the only
// file window. User decision 2027-01-02: no native/classic host
// fallback -- the dual-window logic was complex and unstable (503:
// slow first navigation intermittently surfaced the classic Win7
// host). A Rust launch failure now only logs one reason-coded line
// to %TEMP%\micpe-open.log and opens nothing.
struct FileExplorerWindow {
    // Launch the Rust file window for path; returns its HWND, or
    // NULL when the launch failed (already logged).
    static HWND Create(HWND hwnd, String path);
};

#endif //_INCLUDE_FILEEXPLORER_H
