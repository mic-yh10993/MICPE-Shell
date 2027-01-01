#pragma once

#include <string>
#include "..\vendor\json.h"

using namespace std;
using namespace json;

extern Object   g_JVARMap;
extern Object   g_JCfg;

extern int g_JCfg_taskbar_iconsize;
extern int g_JCfg_taskbar_startmenu_iconsize;

extern int g_JCfg_DPI_SX;
extern int g_JCfg_DPI_SY;

extern HBRUSH g_JCfg_taskbar_bkbrush;

extern Object Load_JCfg(string_t filename);
extern COLORREF JValueToColor(Value val);

extern Value JCfg_GetValue(Object *jcfg, string_t key1, Value defval);
extern Value JCfg_GetValue(Object *jcfg, string_t key1, string_t key2, Value defval);
extern Value JCfg_GetValue(Object *jcfg, string_t key1, string_t key2, string_t key3, Value defval);
extern Value JCfg_GetValue(Object *jcfg, string_t key1, string_t key2, string_t key3, string_t key4, Value defval);

extern int JCfg_GetDesktopBarHeight();

#define JVAR(key) (g_JVARMap[TEXT(key)])
#define JCFG1(key1) JCfg_GetValue(&g_JCfg, TEXT(key1), Value())
#define JCFG2(key1, key2) JCfg_GetValue(&g_JCfg, TEXT(key1), TEXT(key2), Value())
#define JCFG3(key1, key2, key3) JCfg_GetValue(&g_JCfg, TEXT(key1), TEXT(key2), TEXT(key3), Value())

#define JCFG2_DEF(key1, key2, defval) JCfg_GetValue(&g_JCfg, TEXT(key1), TEXT(key2), Value((defval)))
#define JCFG3_DEF(key1, key2, key3, defval) JCfg_GetValue(&g_JCfg, TEXT(key1), TEXT(key2), TEXT(key3), Value((defval)))

#define JCFG_CMD(key1, key2, key3, defval) JCfg_GetValue(&g_JCfg, TEXT(key1), key2, TEXT(key3), Value((defval)))

#define SET_JCFG1(key1) g_JCfg[TEXT(key1)]
#define SET_JCFG2(key1, key2) g_JCfg[TEXT(key1)][TEXT(key2)]
#define SET_JCFG3(key1, key2, key3) g_JCfg[TEXT(key1)][TEXT(key2)][TEXT(key3)]

#define JCFG_VMN(key) (JCfg_GetValue(&g_JCfg, TEXT("JS_VERBMENUNAME"), g_Globals._langID, TEXT(key), Value()))
#define JCFG_VMC(key1, key2) (JCfg_GetValue(&g_JCfg, TEXT("JS_VERBMENUCOMMAND"), TEXT(key1), TEXT(key2), Value()))
#define JCFG_SMC(key1, key2) (JCfg_GetValue(&g_JCfg, TEXT("JS_STARTMENU"), TEXT("commands"), TEXT(key1), TEXT(key2), Value()))
#define JCFG_SMC_DEF(key1, key2, defval) (JCfg_GetValue(&g_JCfg, TEXT("JS_STARTMENU"), TEXT("commands"), TEXT(key1), TEXT(key2), Value((defval))))

#define JCFG_TB(n, ...) (JCFG##n("JS_TASKBAR", __VA_ARGS__))
#define JCFG_QL(n, ...) (JCFG##n("JS_QUICKLAUNCH", __VA_ARGS__))

#define JCFG_TB_SET(n, ...) (SET_JCFG##n("JS_TASKBAR", __VA_ARGS__))
#define JCFG_QL_SET(n, ...) (SET_JCFG##n("JS_QUICKLAUNCH", __VA_ARGS__))

#define DESKTOP_BKCOLOR() (JValueToColor(JCFG2("JS_DESKTOP", "bkcolor")))

// Unified theme (JS_THEME in MICPEShellthemes.mic): the single source
// every surface reads. JS_TASKBAR theme/bkcolor2 stay as the synced
// fallback for older config files.
#define THEME_DARK() (JCFG2_DEF("JS_THEME", "mode", TEXT("")).ToString().compare(TEXT("dark")) == 0 || (JCFG2_DEF("JS_THEME", "mode", TEXT("")).ToString().compare(TEXT("")) == 0 && JCFG2("JS_TASKBAR", "theme").ToString().compare(TEXT("dark")) == 0))

// Taskbar/start colours derive from JS_THEME/mode. The JS_TASKBAR
// bkcolor/textcolor pair is only a synced copy written by the
// settings app; when mode flips without that copy being rewritten
// (builder/PE producer, hand edit) the copy goes stale and the core
// surfaces stayed light in dark mode. Keep the synced colour while
// its luminance agrees with the mode (custom tints survive); when it
// contradicts the mode it is stale, so fall back to the Win11 pair.
inline int MicpeColorLuminance(COLORREF c)
{
    return (299 * GetRValue(c) + 587 * GetGValue(c) + 114 * GetBValue(c)) / 1000;
}
inline COLORREF MicpeTaskbarBkColor()
{
    COLORREF synced = JValueToColor(JCFG2("JS_TASKBAR", "bkcolor"));
    bool dark = THEME_DARK() != FALSE;
    if (dark == (MicpeColorLuminance(synced) < 128))
        return synced;
    return dark ? RGB(32, 32, 32) : RGB(243, 243, 243);
}
inline COLORREF MicpeTaskbarTextColor()
{
    COLORREF synced = JValueToColor(JCFG2("JS_TASKBAR", "textcolor"));
    bool dark = THEME_DARK() != FALSE;
    if (dark == (MicpeColorLuminance(synced) >= 128))
        return synced;
    return dark ? RGB(255, 255, 255) : RGB(27, 27, 27);
}
#define TASKBAR_BKCOLOR() MicpeTaskbarBkColor()
#define TASKBAR_TEXTCOLOR() MicpeTaskbarTextColor()
#define THEME_ACCENT() (JValueToColor(JCFG2_DEF("JS_THEME", "accent", JCFG2("JS_TASKBAR", "bkcolor2"))))
#define THEME_RADIUS() (JCFG2_DEF("JS_THEME", "radius", 8).ToInt())
#define THEME_TRANSPARENCY() (JCFG2_DEF("JS_THEME", "transparency", true).ToBool() != FALSE)
#define TASKBAR_BRUSH() (g_JCfg_taskbar_bkbrush)
#define CLOCK_TEXT_COLOR() TASKBAR_TEXTCOLOR()

#define DESKTOPBARBAR_HEIGHT    DPI_SY(JCfg_GetDesktopBarHeight()) //(GetSystemMetrics(SM_CYSIZE) + 5 * GetSystemMetrics(SM_CYEDGE))
#define REBARBAND_HEIGHT        ((DESKTOPBARBAR_HEIGHT) - 2) //(GetSystemMetrics(SM_CYSIZE) + 3 * GetSystemMetrics(SM_CYEDGE))

#define DPI_SX(x) (MulDiv((x),g_JCfg_DPI_SX, 96))
#define DPI_SY(y) (MulDiv((y),g_JCfg_DPI_SY, 96))

#define STARTMENUROOT_ICON_SIZE     DPI_SX(g_JCfg_taskbar_startmenu_iconsize)
#define TASKBAR_ICON_SIZE           DPI_SX(g_JCfg_taskbar_iconsize)

