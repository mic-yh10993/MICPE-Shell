//! The UI style shared by the WinRust programs: %ProgramData%\MICPE-Shell\style.txt holds its name (the topbar gear menu writes it).
//! Programs re-read it at most once a second and repaint at once on the broadcast `set_style` sends (`msg()`).
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, PostMessageW, RegisterWindowMessageW,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Normal,
    Terminal, // monospace, green on black, square corners
    Dock,     // the bar is a floating pill in the middle
    Tiling,   // a thin status strip at the top, windows side by side
    Road,     // "White road": light ivory, faint triangles in the background
    Ruby,     // deep ruby, a smooth glossy gradient
    Win98,    // BETA: classic grey, navy accent, square corners, Tahoma
    Win7,     // BETA: Aero-like glass blue
}

pub const ALL: [Style; 8] = [
    Style::Normal,
    Style::Terminal,
    Style::Dock,
    Style::Tiling,
    Style::Road,
    Style::Ruby,
    Style::Win98,
    Style::Win7,
];

impl Style {
    pub fn name(self) -> &'static str {
        match self {
            Style::Normal => "normal",
            Style::Terminal => "terminal",
            Style::Dock => "dock",
            Style::Tiling => "tiling",
            Style::Road => "road",
            Style::Ruby => "ruby",
            Style::Win98 => "win98",
            Style::Win7 => "win7",
        }
    }
    /// Unknown or empty text (no file yet, a hand edit) is the light Windows 11 style (the MICPE default).
    pub fn parse(s: &str) -> Style {
        ALL.into_iter()
            .find(|v| v.name().eq_ignore_ascii_case(s.trim()))
            .unwrap_or(Style::Road)
    }
    /// Square corners everywhere.
    // only the terminal keeps the monospace, square look; tiling uses the same sans and rounded shapes as the rest
    pub fn square(self) -> bool {
        matches!(self, Style::Terminal | Style::Win98)
    }
    /// Still unfinished: the menu marks it with a red BETA.
    pub fn beta(self) -> bool {
        matches!(self, Style::Win98 | Style::Win7)
    }
    pub fn mono(self) -> bool {
        self == Style::Terminal
    }
    /// Dark text on a light background.
    pub fn light(self) -> bool {
        matches!(self, Style::Road | Style::Win98)
    }
}

static CUR: AtomicU8 = AtomicU8::new(u8::MAX); // index into ALL; MAX = not read yet
static READ_AT: AtomicU64 = AtomicU64::new(0); // when the file was last read, ms since the epoch

fn file() -> Option<PathBuf> {
    Some(crate::config_dir().join("style.txt"))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn store(s: Style) {
    CUR.store(ALL.iter().position(|&v| v == s).unwrap_or(0) as u8, Relaxed);
    READ_AT.store(now_ms(), Relaxed);
}

/// Reads the file again now (on the "style changed" broadcast).
/// True when a WM_SETTINGCHANGE lparam announces a theme change
/// ("ImmersiveColorSet"). Work-area and other setting broadcasts
/// must not trigger a theme reload + full repaint in every
/// component (503 field: resolution switch froze the shell).
///
/// # Safety
/// `lparam` must be the WM_SETTINGCHANGE lparam (null or a valid
/// NUL-terminated wide string).
pub unsafe fn is_theme_setting_change(lparam: isize) -> bool {
    if lparam == 0 {
        return false;
    }
    let mut buf = [0u16; 32];
    for (i, slot) in buf.iter_mut().enumerate() {
        let c = unsafe { *(lparam as *const u16).add(i) };
        *slot = c;
        if c == 0 {
            break;
        }
    }
    String::from_utf16_lossy(&buf)
        .trim_end_matches('\0')
        .eq_ignore_ascii_case("ImmersiveColorSet")
}

pub fn reload() {
    crate::reload_lang(); // the same broadcast also announces a language switch
    // v0.7.13: the broadcast means the unified theme file may have
    // just changed (mode/accent/radius); drop the 1 s mic_theme
    // cache so the mic_theme() read below — and every pal() after
    // it — sees the new values at once instead of repainting once
    // in the old theme and catching up a second later.
    MIC_AT.store(0, Relaxed);
    // WINRUST_STYLE overrides the file for this process only (to look at a style without switching every window)
    let name = std::env::var("WINRUST_STYLE")
        .ok()
        .or_else(|| file().and_then(|f| std::fs::read_to_string(f).ok()));
    let mut st = Style::parse(&name.unwrap_or_default());
    // Unified theme: JS_THEME/mode in MICPEShellthemes.mic is the
    // single light/dark source; it maps the Win11 light/dark pair
    // (Road/Normal) so a config-only switch reaches every window.
    match mic_theme().mode {
        Some(true) if st == Style::Road => st = Style::Normal,
        Some(false) if st == Style::Normal => st = Style::Road,
        _ => {}
    }
    store(st);
}

/// The unified theme tokens from MICPEShellthemes.mic (JS_THEME),
/// next to the exe: mode (dark?), accent (COLORREF), corner radius,
/// transparency. Read at most once a second like the style file.
#[derive(Clone, Copy)]
pub struct MicTheme {
    pub mode: Option<bool>, // Some(true) = dark, Some(false) = light
    pub accent: Option<u32>,
    pub radius: i32,
    pub transparency: bool,
}

static MIC_AT: AtomicU64 = AtomicU64::new(0);
static MIC_MODE: AtomicU8 = AtomicU8::new(2); // 0 light, 1 dark, 2 unset
static MIC_ACCENT: AtomicU32 = AtomicU32::new(u32::MAX);
static MIC_RADIUS: AtomicU32 = AtomicU32::new(8);
static MIC_TRANS: AtomicU8 = AtomicU8::new(1);

pub fn mic_theme() -> MicTheme {
    if now_ms().saturating_sub(MIC_AT.load(Relaxed)) > 1000 {
        MIC_AT.store(now_ms(), Relaxed);
        let text = crate::exe_dir()
            .join("MICPEShellthemes.mic")
            .exists()
            .then(|| std::fs::read_to_string(crate::exe_dir().join("MICPEShellthemes.mic")).ok())
            .flatten()
            .unwrap_or_default();
        let (mode, accent, radius, trans) = parse_mic_theme(&text);
        MIC_MODE.store(
            match mode {
                Some(true) => 1,
                Some(false) => 0,
                None => 2,
            },
            Relaxed,
        );
        MIC_ACCENT.store(accent.unwrap_or(u32::MAX), Relaxed);
        MIC_RADIUS.store(radius as u32, Relaxed);
        MIC_TRANS.store(trans as u8, Relaxed);
    }
    MicTheme {
        mode: match MIC_MODE.load(Relaxed) {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        },
        accent: match MIC_ACCENT.load(Relaxed) {
            u32::MAX => None,
            v => Some(v),
        },
        radius: MIC_RADIUS.load(Relaxed) as i32,
        transparency: MIC_TRANS.load(Relaxed) != 0,
    }
}

fn parse_mic_theme(text: &str) -> (Option<bool>, Option<u32>, i32, bool) {
    let mut mode = None;
    let mut accent = None;
    let mut radius = 8;
    let mut trans = true;
    let Some(start) = text.find("\"JS_THEME\"") else {
        return (mode, accent, radius, trans);
    };
    let rest = &text[start..];
    let Some(open) = rest.find('{') else {
        return (mode, accent, radius, trans);
    };
    // brace-count to the matching close so nested values stay inside
    let mut depth = 0i32;
    let mut end = rest.len();
    for (i, c) in rest[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = open + i;
                    break;
                }
            }
            _ => {}
        }
    }
    let sec = &rest[open..=end.min(rest.len().saturating_sub(1))];
    if let Some(i) = sec.find("\"mode\"") {
        let tail = &sec[i..];
        if tail.contains("\"dark\"") && tail.find("\"dark\"").unwrap() < 24 {
            mode = Some(true);
        } else if tail.contains("\"light\"") && tail.find("\"light\"").unwrap() < 24 {
            mode = Some(false);
        }
    }
    if let Some(i) = sec.find("\"accent\"") {
        let tail = &sec[i..];
        if let Some(b) = tail.find('[') {
            let inner: String = tail[b..].chars().take_while(|c| *c != ']').collect();
            let nums: Vec<i64> = inner
                .split(|c: char| !c.is_ascii_digit() && c != '-')
                .filter(|t| !t.is_empty())
                .filter_map(|t| t.parse().ok())
                .collect();
            if nums.len() >= 3 {
                accent = Some(rgb(
                    nums[0].clamp(0, 255) as u8,
                    nums[1].clamp(0, 255) as u8,
                    nums[2].clamp(0, 255) as u8,
                ));
            }
        }
    }
    if let Some(i) = sec.find("\"radius\"") {
        let tail = &sec[i + 8..];
        let num: String = tail
            .chars()
            .skip_while(|c| !c.is_ascii_digit() && *c != '-')
            .take_while(|c| c.is_ascii_digit() || *c == '-')
            .collect();
        if let Ok(v) = num.parse::<i32>() {
            radius = v.clamp(0, 24);
        }
    }
    if let Some(i) = sec.find("\"transparency\"") {
        let tail = &sec[i + 14..];
        if tail
            .trim_start_matches([':', ' ', '\t'])
            .starts_with("false")
        {
            trans = false;
        }
    }
    (mode, accent, radius, trans)
}

/// The current style. The file is read again at most once a second, so a program that missed the broadcast still follows.
pub fn style() -> Style {
    if CUR.load(Relaxed) == u8::MAX || now_ms().saturating_sub(READ_AT.load(Relaxed)) > 1000 {
        reload();
    }
    ALL[CUR.load(Relaxed) as usize % ALL.len()]
}

/// Switches this process, writes the choice and tells the other WinRust windows to repaint in it.
pub fn set_style(s: Style) {
    store(s);
    if let Some(f) = file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, s.name());
    }
    unsafe { PostMessageW(HWND_BROADCAST, msg(), 0, 0) };
}

fn autohide_file() -> Option<PathBuf> {
    Some(crate::config_dir().join("autohide.txt"))
}

/// The bar hides when the pointer is away and comes back at the screen edge (off unless the file says 1). Re-read once a second.
pub fn autohide() -> bool {
    if now_ms().saturating_sub(HIDE_AT.load(Relaxed)) > 1000 {
        HIDE.store(
            autohide_file()
                .and_then(|f| std::fs::read_to_string(f).ok())
                .is_some_and(|s| s.trim() == "1") as u8,
            Relaxed,
        );
        HIDE_AT.store(now_ms(), Relaxed);
    }
    HIDE.load(Relaxed) == 1
}

static HIDE: AtomicU8 = AtomicU8::new(0);
static HIDE_AT: AtomicU64 = AtomicU64::new(0);

pub fn set_autohide(on: bool) {
    HIDE.store(on as u8, Relaxed);
    HIDE_AT.store(now_ms(), Relaxed);
    if let Some(f) = autohide_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, if on { "1" } else { "0" });
    }
}

fn left_file() -> Option<PathBuf> {
    Some(crate::config_dir().join("align-left.txt"))
}

static LEFT: AtomicU8 = AtomicU8::new(0);
static LEFT_AT: AtomicU64 = AtomicU64::new(0);

/// Start and the pinned apps sit at the bar's left end, like Windows 10 (off unless the file says 1). Re-read once a second.
pub fn align_left() -> bool {
    if now_ms().saturating_sub(LEFT_AT.load(Relaxed)) > 1000 {
        LEFT.store(
            left_file()
                .and_then(|f| std::fs::read_to_string(f).ok())
                .is_some_and(|s| s.trim() == "1") as u8,
            Relaxed,
        );
        LEFT_AT.store(now_ms(), Relaxed);
    }
    LEFT.load(Relaxed) == 1
}

pub fn set_align_left(on: bool) {
    LEFT.store(on as u8, Relaxed);
    LEFT_AT.store(now_ms(), Relaxed);
    if let Some(f) = left_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, if on { "1" } else { "0" });
    }
}

fn start_left_file() -> Option<PathBuf> {
    Some(crate::config_dir().join("start-left.txt"))
}

static START_LEFT: AtomicU8 = AtomicU8::new(0);
static START_LEFT_AT: AtomicU64 = AtomicU64::new(0);

/// Start (Windows) button sits at the bar's far left end next to the gear, even when app buttons stay centered. Re-read once a second.
pub fn start_left() -> bool {
    if now_ms().saturating_sub(START_LEFT_AT.load(Relaxed)) > 1000 {
        START_LEFT.store(
            start_left_file()
                .and_then(|f| std::fs::read_to_string(f).ok())
                .is_some_and(|s| s.trim() == "1") as u8,
            Relaxed,
        );
        START_LEFT_AT.store(now_ms(), Relaxed);
    }
    START_LEFT.load(Relaxed) == 1
}

pub fn set_start_left(on: bool) {
    START_LEFT.store(on as u8, Relaxed);
    START_LEFT_AT.store(now_ms(), Relaxed);
    if let Some(f) = start_left_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, if on { "1" } else { "0" });
    }
}

/// Which screen edge the topbar sits on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Bottom,
    Top,
    Left,
    Right,
}

impl Side {
    pub fn parse(s: &str) -> Side {
        match s.trim().to_ascii_lowercase().as_str() {
            "top" => Side::Top,
            "left" => Side::Left,
            "right" => Side::Right,
            _ => Side::Bottom,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Side::Bottom => "bottom",
            Side::Top => "top",
            Side::Left => "left",
            Side::Right => "right",
        }
    }
}

fn side_file() -> Option<PathBuf> {
    Some(crate::config_dir().join("side.txt"))
}

static SIDE: AtomicU8 = AtomicU8::new(0);
static SIDE_AT: AtomicU64 = AtomicU64::new(0);

fn side_code(s: Side) -> u8 {
    match s {
        Side::Bottom => 0,
        Side::Left => 1,
        Side::Right => 2,
        Side::Top => 3,
    }
}

/// The bar's edge (bottom unless %ProgramData%\MICPE-Shell\side.txt names another edge). Re-read once a second.
pub fn side() -> Side {
    if now_ms().saturating_sub(SIDE_AT.load(Relaxed)) > 1000 {
        let s = side_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map_or(Side::Bottom, |s| Side::parse(&s));
        SIDE.store(side_code(s), Relaxed);
        SIDE_AT.store(now_ms(), Relaxed);
    }
    match SIDE.load(Relaxed) {
        1 => Side::Left,
        2 => Side::Right,
        3 => Side::Top,
        _ => Side::Bottom,
    }
}

pub fn set_side(s: Side) {
    SIDE.store(side_code(s), Relaxed);
    SIDE_AT.store(now_ms(), Relaxed);
    if let Some(f) = side_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, s.name());
    }
}

/// The broadcast message a window gets when the style changed: call `reload()` and repaint.
pub fn msg() -> u32 {
    static M: AtomicU32 = AtomicU32::new(0);
    match M.load(Relaxed) {
        0 => {
            let n: Vec<u16> = "MicpeShellStyleChanged\0".encode_utf16().collect();
            let m = unsafe { RegisterWindowMessageW(n.as_ptr()) };
            M.store(m, Relaxed);
            m
        }
        m => m,
    }
}

/// Colours of one style, as COLORREF (0x00BBGGRR) like GDI wants them.
#[derive(Clone, Copy)]
pub struct Pal {
    pub bg: u32,
    pub line: u32,
    pub hover: u32,
    pub active: u32,
    pub accent: u32,
    pub text: u32,
    pub dim: u32,
}

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

/// In the order of `ALL`. Neutral, low-contrast surfaces and one restrained accent (the look of macOS / modern fintech apps).
pub const PALS: [Pal; 8] = [
    // normal: Windows 11 dark (the dark half of the MICPE default pair)
    Pal {
        bg: token::BG_DARK,
        line: rgb(56, 56, 56),
        hover: rgb(45, 45, 45),
        active: rgb(56, 56, 56),
        accent: rgb(76, 194, 255),
        text: rgb(255, 255, 255),
        dim: rgb(180, 180, 180),
    },
    // terminal: green on black
    Pal {
        bg: rgb(8, 11, 9),
        line: rgb(30, 48, 35),
        hover: rgb(16, 28, 20),
        active: rgb(22, 38, 27),
        accent: rgb(74, 222, 128),
        text: rgb(204, 232, 212),
        dim: rgb(98, 132, 108),
    },
    // dock: midnight ink with indigo
    Pal {
        bg: rgb(17, 18, 25),
        line: rgb(40, 42, 56),
        hover: rgb(29, 31, 42),
        active: rgb(37, 40, 54),
        accent: rgb(124, 134, 255),
        text: rgb(240, 241, 246),
        dim: rgb(138, 142, 160),
    },
    // tiling: dark with amber
    Pal {
        bg: rgb(16, 17, 20),
        line: rgb(38, 40, 46),
        hover: rgb(27, 29, 34),
        active: rgb(35, 37, 43),
        accent: rgb(245, 182, 82),
        text: rgb(224, 226, 231),
        dim: rgb(120, 125, 138),
    },
    // white road: Windows 11 light — the MICPE default look (white surfaces, Win11 blue accent)
    Pal {
        bg: token::BG_LIGHT,
        line: rgb(229, 229, 229),
        hover: rgb(234, 234, 234),
        active: rgb(224, 224, 224),
        accent: rgb(0, 103, 192),
        text: rgb(27, 27, 27),
        dim: rgb(95, 95, 95),
    },
    // ruby: deep garnet surfaces, a bright ruby accent, warm rose-white text
    Pal {
        bg: rgb(26, 7, 13),
        line: rgb(72, 22, 36),
        hover: rgb(46, 13, 24),
        active: rgb(60, 17, 31),
        accent: rgb(232, 52, 84),
        text: rgb(252, 238, 241),
        dim: rgb(178, 126, 139),
    },
    // win98: button-face grey, navy title colour
    Pal {
        bg: rgb(192, 192, 192),
        line: rgb(128, 128, 128),
        hover: rgb(212, 208, 200),
        active: rgb(160, 160, 160),
        accent: rgb(0, 0, 128),
        text: rgb(0, 0, 0),
        dim: rgb(64, 64, 64),
    },
    // win7: Aero glass blue
    Pal {
        bg: rgb(31, 58, 96),
        line: rgb(72, 108, 154),
        hover: rgb(58, 92, 138),
        active: rgb(74, 112, 160),
        accent: rgb(120, 190, 255),
        text: rgb(255, 255, 255),
        dim: rgb(176, 198, 226),
    },
];

/// Fluent-style design tokens shared by every surface, in logical px at 96 dpi (callers scale by
/// their own DPI factor). Spacing follows the 4 px ramp; corner radii are tiered so controls stay
/// near-square (4-6 px) while windows and panels get the larger Win11 radius. The square styles
/// (terminal, Win98) collapse every radius to 0 through the `radius_*` helpers.
pub mod token {
    pub const SPACE_XS: i32 = 4;
    pub const SPACE_S: i32 = 8;
    pub const SPACE_M: i32 = 12;
    pub const SPACE_L: i32 = 16;
    pub const SPACE_XL: i32 = 24;
    pub const SPACE_XXL: i32 = 32;
    /// Window and large-card corner radius.
    pub const RADIUS_WINDOW: i32 = 8;
    /// Flyout panel / overlay corner radius.
    pub const RADIUS_PANEL: i32 = 8;
    /// Card / tile corner radius.
    pub const RADIUS_CARD: i32 = 8;
    /// Button, input and list-item corner radius.
    pub const RADIUS_CONTROL: i32 = 4;
    /// The `fill` helpers (topbar, explorer) take a corner *diameter*, while every `RADIUS_*`
    /// token above is a radius: convert through here, never pass a radius token to `fill`
    /// directly (that halves the corner) and never double one by hand at the call site.
    pub const fn fill_diameter(radius: i32) -> i32 {
        radius * 2
    }
    /// WinUI type ramp (logical px): caption / body / subtitle / title.
    pub const FONT_CAPTION: i32 = 12;
    pub const FONT_BODY: i32 = 14;
    pub const FONT_SUBTITLE: i32 = 20;
    pub const FONT_TITLE: i32 = 28;
    /// Win11 surface backgrounds (COLORREF): light #F3F3F3, dark #202020.
    pub const BG_LIGHT: u32 = super::rgb(243, 243, 243);
    pub const BG_DARK: u32 = super::rgb(32, 32, 32);
    /// Navigation row height.
    pub const ROW_NAV: i32 = 40;
    /// Settings / list row height.
    pub const ROW_LIST: i32 = 40;
    /// Command-bar height.
    pub const BAR_COMMAND: i32 = 48;
    /// Standard content padding.
    pub const PAD_CONTENT: i32 = 16;
    /// Compact content padding.
    pub const PAD_COMPACT: i32 = 8;
    // --- taskbar (Win11: 48 high, 40x40 buttons with 4 px above/below, 24 px app icons) ---
    pub const TASKBAR_H: i32 = 48;
    /// Button width and height (TASKBAR_H - 2 * TASKBAR_PAD_Y).
    pub const TASKBAR_BTN: i32 = 40;
    pub const TASKBAR_BTN_GAP: i32 = 4;
    /// Air above and below a taskbar button.
    pub const TASKBAR_PAD_Y: i32 = 4;
    /// App / Start / Search / Task View icon size at icon_size 100 %.
    pub const TASKBAR_ICON: i32 = 24;
    /// Glyph-font size for the lead buttons (Search, Task View, touch keyboard).
    pub const TASKBAR_LEAD_GLYPH: i32 = 20;
    /// Glyph-font size for the system group (wifi / volume / battery).
    pub const TASKBAR_GLYPH: i32 = 16;
    /// One tray slot (chevron or a kept tray icon) and the icon drawn in it.
    pub const TASKBAR_TRAY_SLOT: i32 = 24;
    pub const TASKBAR_TRAY_ICON: i32 = 16;
    /// Running-app indicator pill: resting / active width and height.
    pub const TASKBAR_INDICATOR_W: i32 = 6;
    pub const TASKBAR_INDICATOR_W_ACTIVE: i32 = 18;
    pub const TASKBAR_INDICATOR_H: i32 = 3;
    /// One tile of the four-tile Start logo (the whole logo is 2 tiles + a 2 px cross gap).
    pub const TASKBAR_START_TILE: i32 = 9;
    /// Inset of the first lead button / the show-desktop strip at the bar's ends.
    pub const TASKBAR_EDGE_INSET: i32 = 6;
    /// Width of a vertical (side) bar: wider than TASKBAR_H so the clock and language fit.
    pub const TASKBAR_VERT_W: i32 = 60;
    /// One power / touch-keyboard slot next to the clock.
    pub const TASKBAR_POWER_SLOT: i32 = 32;
    /// Air on each side of the clock block, and its minimum width.
    pub const TASKBAR_CLOCK_PAD: i32 = 10;
    pub const TASKBAR_CLOCK_MIN_W: i32 = 72;
    // --- Start menu ---
    pub const START_W: i32 = 640;
    pub const START_H: i32 = 660;
    /// Side padding inside Start.
    pub const START_PAD: i32 = 32;
    /// One pinned-app tile (six across inside START_W) and its icon.
    pub const START_APP_TILE: i32 = 96;
    pub const START_APP_ICON: i32 = 32;
    /// Search box height at the top of Start.
    pub const START_SEARCH_H: i32 = 32;
    // --- File Explorer ---
    pub const EXPLORER_NAV_W: i32 = 240;
    pub const EXPLORER_TAB_H: i32 = 40;
    pub const EXPLORER_COMMAND_H: i32 = BAR_COMMAND;
    pub const EXPLORER_ADDRESS_H: i32 = 32;
    /// One details-view row.
    pub const EXPLORER_ROW_H: i32 = 32;
    // --- menus (context menu / flyout list) ---
    pub const MENU_MIN_W: i32 = 200;
    pub const MENU_ITEM_H: i32 = 36;
    /// Padding between the menu edge and its items.
    pub const MENU_PAD: i32 = 4;
    pub const MENU_ICON: i32 = 16;
}

/// Tiered corner radius for the current style (0 in the square styles).
pub fn radius_window() -> i32 {
    if style().square() {
        0
    } else {
        token::RADIUS_WINDOW
    }
}
pub fn radius_panel() -> i32 {
    if style().square() {
        0
    } else {
        token::RADIUS_PANEL
    }
}
pub fn radius_card() -> i32 {
    if style().square() {
        0
    } else {
        token::RADIUS_CARD
    }
}
pub fn radius_control() -> i32 {
    if style().square() {
        0
    } else {
        token::RADIUS_CONTROL
    }
}

/// Pressed-state surface (WinUI's subtle pressed fill sits one step past hover).
pub fn pressed() -> u32 {
    pal().active
}

/// Card stroke colour (the palette line colour).
pub fn stroke() -> u32 {
    pal().line
}

/// Status colours shared by every style (Apple's dark-mode system green, yellow, red).
pub const GOOD: u32 = rgb(48, 209, 88);
pub const WARN: u32 = rgb(255, 214, 10);
pub const BAD: u32 = rgb(255, 69, 58);

pub fn pal() -> &'static Pal {
    let base = &PALS[ALL.iter().position(|&s| s == style()).unwrap_or(0)];
    // Unified theme: JS_THEME/accent in MICPEShellthemes.mic overrides
    // the palette accent (single source; Settings writes it there).
    let mut o = custom_colors().unwrap_or([u32::MAX; 7]);
    if let Some(a) = mic_theme().accent {
        o[4] = a;
    }
    if o.iter().all(|v| *v == u32::MAX) {
        return base;
    }
    let o = o;
    // one leaked copy per (style, overrides): a handful at most, and pal() has to hand out a reference
    static CACHE: std::sync::Mutex<Vec<(usize, [u32; 7], &'static Pal)>> =
        std::sync::Mutex::new(Vec::new());
    let key = base as *const Pal as usize;
    let mut v = CACHE.lock().unwrap();
    if let Some(e) = v.iter().find(|e| e.0 == key && e.1 == o) {
        return e.2;
    }
    let p: &'static Pal = Box::leak(Box::new(custom_pal(base, o)));
    v.push((key, o, p));
    p
}

/// The style's palette with the user's colours on top. Lines, hover and pressed colours that were not set follow the
/// background and text colours, so changing just the background still gives a consistent bar.
fn custom_pal(base: &Pal, o: [u32; 7]) -> Pal {
    let get = |i: usize, d: u32| if o[i] == u32::MAX { d } else { o[i] };
    let bg = get(0, base.bg);
    let text = get(5, base.text);
    let derive = o[0] != u32::MAX || o[5] != u32::MAX;
    Pal {
        bg,
        line: get(
            1,
            if derive {
                mix(bg, text, 0.12)
            } else {
                base.line
            },
        ),
        hover: get(
            2,
            if derive {
                mix(bg, text, 0.07)
            } else {
                base.hover
            },
        ),
        active: get(
            3,
            if derive {
                mix(bg, text, 0.12)
            } else {
                base.active
            },
        ),
        accent: get(4, base.accent),
        text,
        dim: get(
            6,
            if derive {
                mix(bg, text, 0.55)
            } else {
                base.dim
            },
        ),
    }
}

/// Names of the colours the user can set, in the order of `Pal`'s fields (bg, line, hover, active, accent, text, dim).
pub const COLOR_NAMES: [&str; 7] = ["bg", "line", "hover", "active", "accent", "text", "dim"];

fn colors_file() -> Option<PathBuf> {
    Some(crate::config_dir().join("colors.txt"))
}

static COLORS: std::sync::Mutex<[u32; 7]> = std::sync::Mutex::new([u32::MAX; 7]); // COLORREF, u32::MAX = the style's own
static COLORS_AT: AtomicU64 = AtomicU64::new(0);

fn read_colors() -> [u32; 7] {
    parse_colors(
        &colors_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default(),
    )
}

/// `bg=RRGGBB` pairs, one per line or separated by `;` (colors.txt and the templates); unknown names and junk are skipped.
fn parse_colors(text: &str) -> [u32; 7] {
    let mut o = [u32::MAX; 7];
    for l in text.split(['\n', ';']) {
        if let Some((k, v)) = l.split_once('=') {
            if let (Some(i), Ok(v)) = (
                COLOR_NAMES.iter().position(|n| *n == k.trim()),
                u32::from_str_radix(v.trim(), 16),
            ) {
                if v <= 0xFFFFFF {
                    o[i] = rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
                }
            }
        }
    }
    o
}

fn colors_text(c: &[u32; 7], sep: &str) -> String {
    c.iter()
        .enumerate()
        .filter(|(_, v)| **v != u32::MAX)
        .map(|(i, v)| {
            format!(
                "{}={:02X}{:02X}{:02X}{sep}",
                COLOR_NAMES[i],
                v & 255,
                (v >> 8) & 255,
                (v >> 16) & 255
            )
        })
        .collect()
}

/// The user's colours (one per `COLOR_NAMES`, u32::MAX = not set), None when none is set. Re-read once a second.
pub fn custom_colors() -> Option<[u32; 7]> {
    let mut c = COLORS.lock().unwrap();
    if now_ms().saturating_sub(COLORS_AT.load(Relaxed)) > 1000 {
        *c = read_colors();
        COLORS_AT.store(now_ms(), Relaxed);
    }
    c.iter().any(|v| *v != u32::MAX).then_some(*c)
}

/// Sets colour `i` (COLORREF; None = back to the style's own) and tells the other WinRust windows to repaint.
pub fn set_custom_color(i: usize, c: Option<u32>) {
    let mut cur = read_colors();
    cur[i] = c.unwrap_or(u32::MAX);
    save_colors(cur);
}

/// Back to the style's own colours and opacity.
pub fn reset_custom() {
    save_colors([u32::MAX; 7]);
    set_bar_opacity(100);
}

fn save_colors(c: [u32; 7]) {
    let text = colors_text(&c, "\n");
    if let Some(f) = colors_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = if text.is_empty() {
            std::fs::remove_file(f)
        } else {
            std::fs::write(f, text)
        };
    }
    *COLORS.lock().unwrap() = c;
    COLORS_AT.store(now_ms(), Relaxed);
    unsafe { PostMessageW(HWND_BROADCAST, msg(), 0, 0) };
}

fn opacity_file() -> Option<PathBuf> {
    Some(crate::config_dir().join("bar-opacity.txt"))
}

static OPACITY: AtomicU8 = AtomicU8::new(100);
static OPACITY_AT: AtomicU64 = AtomicU64::new(0);

/// How opaque the topbar is, percent (30..=100). Re-read once a second.
pub fn bar_opacity() -> u8 {
    if now_ms().saturating_sub(OPACITY_AT.load(Relaxed)) > 1000 {
        let v = opacity_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|s| s.trim().parse::<u8>().ok())
            .map_or(100, |v| v.clamp(30, 100));
        OPACITY.store(v, Relaxed);
        OPACITY_AT.store(now_ms(), Relaxed);
    }
    OPACITY.load(Relaxed)
}

pub fn set_bar_opacity(v: u8) {
    let v = v.clamp(30, 100);
    OPACITY.store(v, Relaxed);
    OPACITY_AT.store(now_ms(), Relaxed);
    if let Some(f) = opacity_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, v.to_string());
    }
}

/// A saved look (a "template"): the style, the user's colours and the bar's opacity. One per line of
/// %ProgramData%\MICPE-Shell\themes.txt: `name<TAB>style<TAB>opacity<TAB>bg=RRGGBB;text=RRGGBB;`.
#[derive(Clone, PartialEq, Debug)]
pub struct Theme {
    pub name: String,
    pub style: Style,
    pub colors: [u32; 7],
    pub opacity: u8,
}

impl Theme {
    fn line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}",
            self.name.replace(['\t', '\r', '\n'], " "),
            self.style.name(),
            self.opacity,
            colors_text(&self.colors, ";")
        )
    }
    fn parse(l: &str) -> Option<Theme> {
        let mut f = l.trim_end_matches('\r').splitn(4, '\t');
        let name = f.next().filter(|n| !n.trim().is_empty())?.to_string();
        let style = Style::parse(f.next()?);
        let opacity = f.next()?.trim().parse::<u8>().ok()?.clamp(30, 100);
        Some(Theme {
            name,
            style,
            colors: parse_colors(f.next().unwrap_or("")),
            opacity,
        })
    }
    /// What is on screen now.
    pub fn current(name: &str) -> Theme {
        Theme {
            name: name.into(),
            style: style(),
            colors: read_colors(),
            opacity: bar_opacity(),
        }
    }
    /// Switches every WinRust window to this look.
    pub fn apply(&self) {
        set_bar_opacity(self.opacity);
        save_colors(self.colors);
        set_style(self.style);
    }
}

fn themes_file() -> Option<PathBuf> {
    Some(crate::config_dir().join("themes.txt"))
}

/// The saved templates, oldest first.
pub fn themes() -> Vec<Theme> {
    themes_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .unwrap_or_default()
        .lines()
        .filter_map(Theme::parse)
        .collect()
}

pub fn save_themes(t: &[Theme]) {
    if let Some(f) = themes_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, t.iter().map(|t| t.line() + "\n").collect::<String>());
    }
}

/// Everything the gear menu sets, back to how a fresh install looks (the saved templates stay).
pub fn reset_all() {
    set_side(Side::Bottom);
    set_bar_size(1);
    set_icon_size(DEFAULT_ICON_SIZE);
    set_autohide(false);
    set_align_left(false);
    set_start_left(false);
    set_alttab_per_monitor(false);
    Theme {
        name: String::new(),
        style: Style::Road,
        colors: [u32::MAX; 7],
        opacity: 100,
    }
    .apply();
}

/// A raised surface (a card, a tile): pure white on the light style, a step up from the background on the dark ones.
pub fn card() -> u32 {
    if style().light() {
        rgb(255, 255, 255)
    } else {
        mix(pal().bg, pal().text, 0.06)
    }
}

/// Text and glyphs drawn on an accent fill.
pub fn on_accent() -> u32 {
    if style().light() || style() == Style::Ruby {
        rgb(255, 255, 255)
    } else {
        pal().bg
    }
}

/// The accent colour for a glyph/foreground drawn *on* a surface
/// (nav icons, menu check marks, settings glyphs), derived from
/// `accent` (COLORREF). On a dark surface the user's accent is
/// lightened until it reads as a foreground: the unified accent
/// rgb(0, 95, 184) sits at ~2.6:1 on the dark background, while
/// Win11's dark accent foreground is the light variant
/// (rgb(76, 194, 255) in the dark palette). The derivation keeps
/// the hue and saturation and raises HSL lightness to at least
/// 0.65, so rgb(0, 95, 184) becomes a light blue of the same hue
/// and an already-light accent is returned (nearly) unchanged.
/// Light surfaces keep the accent exactly as chosen. This never
/// changes the accent itself: fills, selection bars and the
/// stored theme value keep using `pal().accent`.
pub fn accent_glyph_color(accent: u32, dark: bool) -> u32 {
    if !dark {
        return accent;
    }
    let (r, g, b) = ((accent & 255) as f32 / 255.0, ((accent >> 8) & 255) as f32 / 255.0, ((accent >> 16) & 255) as f32 / 255.0);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let l = (mx + mn) / 2.0;
    if l >= 0.65 {
        return accent;
    }
    let d = mx - mn;
    let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    let h = if d == 0.0 {
        0.0
    } else if mx == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if mx == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    let l = 0.65f32;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let ch = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    rgb(ch(r1), ch(g1), ch(b1))
}

/// `accent_glyph_color` for the current palette accent and style:
/// the colour glyph call sites should tint with instead of
/// `pal().accent` when the glyph sits on a themed surface.
pub fn glyph_accent() -> u32 {
    accent_glyph_color(pal().accent, !style().light())
}

/// `a` moved toward `b` by `t` (0..1), per channel.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        (x + (y - x) * t.clamp(0.0, 1.0)).round() as u32
    };
    ch(0) | ch(8) << 8 | ch(16) << 16
}

/// The Win11 light background over `r`: a quiet mica-like vertical wash, no decorative pattern.
/// Does nothing in the other styles. Needs GDI+ started (GdiplusStartup) by the program.
pub unsafe fn backdrop(
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    r: windows_sys::Win32::Foundation::RECT,
    scale: f32,
) {
    use crate::dynapi::gdip::*;
    let ruby = style() == Style::Ruby;
    if !style().light() && !ruby {
        return;
    }
    let mut g: *mut GpGraphics = std::ptr::null_mut();
    if unsafe { GdipCreateFromHDC(dc, &mut g) } != 0 || g.is_null() {
        return;
    }
    let argb = |c: u32, a: f32| {
        ((a.clamp(0.0, 1.0) * 255.0) as u32) << 24
            | (c & 255) << 16
            | (c & 0xFF00)
            | (c >> 16 & 255)
    };
    if ruby {
        // smooth: a vertical ruby gradient (lighter on top, near-black garnet below) and a soft gloss over the upper third
        let (x, y, w, h) = (
            r.left,
            r.top,
            (r.right - r.left).max(1),
            (r.bottom - r.top).max(1),
        );
        unsafe {
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            let mut br: *mut GpLineGradient = std::ptr::null_mut();
            GdipCreateLineBrushI(
                &Point { X: x, Y: y },
                &Point { X: x, Y: y + h },
                argb(mix(pal().bg, rgb(150, 18, 42), 0.62), 1.0),
                argb(mix(pal().bg, rgb(0, 0, 0), 0.25), 1.0),
                WrapModeTileFlipXY,
                &mut br,
            );
            GdipFillRectangleI(g, br as *mut GpBrush, x, y, w, h);
            GdipDeleteBrush(br as *mut GpBrush);
            let gh = (h / 3).max(1);
            GdipCreateLineBrushI(
                &Point { X: x, Y: y },
                &Point { X: x, Y: y + gh },
                argb(rgb(255, 255, 255), 0.09),
                argb(rgb(255, 255, 255), 0.0),
                WrapModeTileFlipXY,
                &mut br,
            );
            GdipFillRectangleI(g, br as *mut GpBrush, x, y, w, gh);
            GdipDeleteBrush(br as *mut GpBrush);
            GdipDeleteGraphics(g);
        }
        return;
    }
    if style() != Style::Road {
        unsafe { GdipDeleteGraphics(g) };
        return;
    }
    let _ = scale;
    let (x, y, w, h) = (
        r.left,
        r.top,
        (r.right - r.left).max(1),
        (r.bottom - r.top).max(1),
    );
    unsafe {
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let mut br: *mut GpLineGradient = std::ptr::null_mut();
        GdipCreateLineBrushI(
            &Point { X: x, Y: y },
            &Point { X: x, Y: y + h },
            argb(mix(pal().bg, rgb(255, 255, 255), 0.30), 1.0),
            argb(pal().bg, 1.0),
            WrapModeTileFlipXY,
            &mut br,
        );
        GdipFillRectangleI(g, br as *mut GpBrush, x, y, w, h);
        GdipDeleteBrush(br as *mut GpBrush);
        GdipDeleteGraphics(g);
    }
}

fn font_file(name: &str) -> bool {
    std::env::var_os("WINDIR").is_some_and(|w| PathBuf::from(w).join("Fonts").join(name).is_file())
}

/// The proportional UI font: Segoe UI Variable where installed, then Segoe UI, then Microsoft
/// YaHei UI (the Chinese PE fallback), then Tahoma. A slim PE may lack the Segoe files; GDI would
/// substitute silently, but naming a face that exists keeps metrics predictable.
pub fn sans_face() -> &'static str {
    static F: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        if font_file("SegUIVar.ttf") {
            "Segoe UI Variable Text"
        } else if font_file("segoeui.ttf") {
            "Segoe UI"
        } else if font_file("msyh.ttc") || font_file("msyhl.ttc") {
            "Microsoft YaHei UI"
        } else {
            "Tahoma"
        }
    })
}

/// The UI font of the current style.
pub fn ui_face() -> &'static str {
    match style() {
        s if s.mono() => "Consolas",
        Style::Win98 => "Tahoma",
        _ => sans_face(),
    }
}

/// The icon font: Segoe Fluent Icons (Windows 11, same code points) or Segoe MDL2 Assets.
/// Empty when neither file exists (a slim PE): callers must not draw private-use glyphs then —
/// they fall back to self-drawn icons (`shell_icon` glyph icons and GDI shapes).
pub fn icon_face() -> &'static str {
    static F: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        if font_file("SegoeIcons.ttf") {
            "Segoe Fluent Icons"
        } else if font_file("segmdl2.ttf") {
            "Segoe MDL2 Assets"
        } else {
            ""
        }
    })
}

/// True when an icon-glyph font is installed and private-use glyphs will render.
pub fn icon_glyphs() -> bool {
    !icon_face().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_junk_is_normal() {
        for s in ALL {
            assert_eq!(Style::parse(s.name()), s);
        }
        assert_eq!(Style::parse(" Tiling\r\n"), Style::Tiling);
        assert_eq!(Style::parse(""), Style::Road); // light is the default
        assert_eq!(Style::parse("neon"), Style::Road);
        assert_eq!(PALS.len(), ALL.len());
    }

    #[test]
    fn mix_blends_per_channel_and_clamps() {
        assert_eq!(mix(rgb(0, 0, 0), rgb(200, 100, 50), 0.5), rgb(100, 50, 25));
        assert_eq!(
            mix(rgb(10, 20, 30), rgb(200, 100, 50), 0.0),
            rgb(10, 20, 30)
        );
        assert_eq!(
            mix(rgb(10, 20, 30), rgb(200, 100, 50), 7.0),
            rgb(200, 100, 50)
        ); // t is clamped, no channel carry
    }

    #[test]
    fn accent_glyph_color_lightens_only_on_dark() {
        // Light surfaces keep the user's accent exactly.
        assert_eq!(accent_glyph_color(rgb(0, 95, 184), false), rgb(0, 95, 184));
        // Dark: the unified accent lightens to a same-hue light
        // blue (the Win11 dark accent-foreground family), instead
        // of sitting at ~2.6:1 on the dark background.
        assert_eq!(accent_glyph_color(rgb(0, 95, 184), true), rgb(76, 169, 255));
        // An already-light dark-palette accent is kept as is.
        assert_eq!(accent_glyph_color(rgb(76, 194, 255), true), rgb(76, 194, 255));
        // Achromatic accents lighten to a readable grey, not black.
        assert_eq!(accent_glyph_color(rgb(0, 0, 0), true), rgb(166, 166, 166));
        assert_eq!(accent_glyph_color(rgb(255, 255, 255), true), rgb(255, 255, 255));
    }

    #[test]
    fn theme_line_round_trips() {
        let mut c = [u32::MAX; 7];
        c[0] = rgb(1, 2, 3);
        c[4] = rgb(250, 128, 0);
        let t = Theme {
            name: "Ночь\tтест".into(),
            style: Style::Ruby,
            colors: c,
            opacity: 70,
        };
        let back = Theme::parse(&t.line()).unwrap();
        assert_eq!(back.name, "Ночь тест");
        assert_eq!(
            (back.style, back.colors, back.opacity),
            (Style::Ruby, c, 70)
        );
        assert_eq!(Theme::parse("a\tnormal\t5\t").unwrap().opacity, 30);
        assert!(Theme::parse("").is_none() && Theme::parse("x\tnormal").is_none());
        let mut one = [u32::MAX; 7];
        one[0] = rgb(1, 2, 3);
        assert_eq!(parse_colors("bg=010203\nzz=1;text=GG"), one);
    }

    #[test]
    fn side_parses_and_defaults_to_bottom() {
        assert_eq!(
            Side::parse(
                " Left
"
            ),
            Side::Left
        );
        assert_eq!(Side::parse("right"), Side::Right);
        assert_eq!(Side::parse("TOP"), Side::Top);
        assert_eq!(Side::Top.name(), "top");
        assert_eq!(Side::parse(""), Side::Bottom);
        assert_eq!(Side::parse("unknown"), Side::Bottom);
    }

    #[test]
    fn icon_size_accepts_menu_choices_only() {
        assert_eq!(valid_icon_size(50), Some(50));
        assert_eq!(valid_icon_size(60), Some(60)); // a stored choice is still honoured
        assert_eq!(valid_icon_size(100), Some(100));
        assert_eq!(valid_icon_size(55), None);
        assert_eq!(valid_icon_size(0), None);
        // no file (or junk) means the Win11 size: 100 % of the 24 px taskbar icon
        assert_eq!(DEFAULT_ICON_SIZE, 100);
    }

    #[test]
    fn tokens_match_win11_geometry() {
        // fill() takes a diameter, the radius tokens are radii
        assert_eq!(token::fill_diameter(token::RADIUS_CONTROL), 8);
        assert_eq!(token::fill_diameter(token::RADIUS_PANEL), 16);
        assert_eq!(token::fill_diameter(0), 0);
        // 48 bar = 40 button + 4 above + 4 below; the 24 icon centres in the button
        assert_eq!(
            token::TASKBAR_H,
            token::TASKBAR_BTN + 2 * token::TASKBAR_PAD_Y
        );
        assert_eq!((token::TASKBAR_BTN - token::TASKBAR_ICON) % 2, 0);
        assert_eq!(
            [
                token::FONT_CAPTION,
                token::FONT_BODY,
                token::FONT_SUBTITLE,
                token::FONT_TITLE
            ],
            [12, 14, 20, 28]
        );
        assert_eq!(token::BG_LIGHT, rgb(243, 243, 243)); // #F3F3F3
        assert_eq!(token::BG_DARK, rgb(32, 32, 32)); // #202020
        // Start: six pinned tiles fit inside the side padding
        assert!(6 * token::START_APP_TILE <= token::START_W - 2 * token::START_PAD);
        for v in [
            token::TASKBAR_H,
            token::TASKBAR_BTN,
            token::START_W,
            token::EXPLORER_NAV_W,
            token::MENU_ITEM_H,
        ] {
            assert_eq!(v % 4, 0, "{v} off the 4 px grid");
        }
    }
}

fn size_file() -> Option<PathBuf> {
    Some(crate::config_dir().join("bar-size.txt"))
}

static SIZE: AtomicU8 = AtomicU8::new(1);
static SIZE_AT: AtomicU64 = AtomicU64::new(0);

/// Height class of the topbar: 0 small, 1 normal (default), 2 large. Re-read once a second.
pub fn bar_size() -> u8 {
    if now_ms().saturating_sub(SIZE_AT.load(Relaxed)) > 1000 {
        let v = size_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|s| s.trim().parse::<u8>().ok())
            .filter(|v| *v <= 2)
            .unwrap_or(1);
        SIZE.store(v, Relaxed);
        SIZE_AT.store(now_ms(), Relaxed);
    }
    SIZE.load(Relaxed)
}

pub fn set_bar_size(v: u8) {
    SIZE.store(v.min(2), Relaxed);
    SIZE_AT.store(now_ms(), Relaxed);
    if let Some(f) = size_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, v.min(2).to_string());
    }
}

fn icon_size_file() -> Option<PathBuf> {
    Some(crate::config_dir().join("icon-size.txt"))
}

/// Icon size with no stored choice: 100 %, the Win11 24 px taskbar icon.
pub const DEFAULT_ICON_SIZE: u8 = 100;

static ICON_SIZE: AtomicU8 = AtomicU8::new(DEFAULT_ICON_SIZE);
static ICON_SIZE_AT: AtomicU64 = AtomicU64::new(0);

fn valid_icon_size(v: u8) -> Option<u8> {
    (50..=100).contains(&v).then_some(v).filter(|v| v % 10 == 0)
}

/// Icon size as a percentage of the original, 100 by default (a stored choice is honoured). Re-read once a second.
pub fn icon_size() -> u8 {
    if now_ms().saturating_sub(ICON_SIZE_AT.load(Relaxed)) > 1000 {
        let v = icon_size_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|s| s.trim().parse::<u8>().ok())
            .and_then(valid_icon_size)
            .unwrap_or(DEFAULT_ICON_SIZE);
        ICON_SIZE.store(v, Relaxed);
        ICON_SIZE_AT.store(now_ms(), Relaxed);
    }
    ICON_SIZE.load(Relaxed)
}

pub fn set_icon_size(v: u8) {
    let v = valid_icon_size(v).unwrap_or(DEFAULT_ICON_SIZE);
    ICON_SIZE.store(v, Relaxed);
    ICON_SIZE_AT.store(now_ms(), Relaxed);
    if let Some(f) = icon_size_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, v.to_string());
    }
}

fn mon_file() -> Option<PathBuf> {
    Some(crate::config_dir().join("alttab-monitor.txt"))
}

static MON: AtomicU8 = AtomicU8::new(0);
static MON_AT: AtomicU64 = AtomicU64::new(0);

/// Alt+Tab lists only the windows of the monitor the active window is on (off unless the file says 1). Re-read once a second.
pub fn alttab_per_monitor() -> bool {
    if now_ms().saturating_sub(MON_AT.load(Relaxed)) > 1000 {
        MON.store(
            mon_file()
                .and_then(|f| std::fs::read_to_string(f).ok())
                .is_some_and(|s| s.trim() == "1") as u8,
            Relaxed,
        );
        MON_AT.store(now_ms(), Relaxed);
    }
    MON.load(Relaxed) == 1
}

pub fn set_alttab_per_monitor(on: bool) {
    MON.store(on as u8, Relaxed);
    MON_AT.store(now_ms(), Relaxed);
    if let Some(f) = mon_file() {
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, if on { "1" } else { "0" });
    }
}

/// Win11 window dressing: rounded corners and the system backdrop material where DWM offers them.
/// In WinPE (no composition) both calls simply fail and the window keeps its painted look.
pub fn win11_chrome(hwnd: isize) {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_WINDOW_CORNER_PREFERENCE,
    };
    unsafe {
        let round: u32 = 2; // DWMWCP_ROUND
        crate::dynapi::dwm::set_window_attribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &round as *const _ as _,
            4,
        );
        let backdrop: u32 = 3; // DWMSBT_TRANSIENTWINDOW
        crate::dynapi::dwm::set_window_attribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE as u32,
            &backdrop as *const _ as _,
            4,
        );
    }
}

/// Final opacity of a flyout panel: translucent enough to see the desktop tint through it even where DWM
/// composition is absent (WinPE, CI runners without a GPU), opaque enough to keep text readable.
pub const PANEL_ALPHA: u8 = 248;

/// Visible Win11 panel dressing that does not depend on DWM: a rounded window region plus layered-window
/// translucency, with the DWM material layered on top when composition exists. `diameter` is the corner
/// diameter in device px. The square styles stay square and opaque.
pub fn panel_chrome(hwnd: isize, w: i32, h: i32, diameter: i32) {
    use windows_sys::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongPtrW,
        WS_EX_LAYERED,
    };
    win11_chrome(hwnd);
    unsafe {
        let square = style().square();
        let ex = GetWindowLongPtrW(hwnd as _, GWL_EXSTYLE);
        if ex & WS_EX_LAYERED as isize == 0 {
            SetWindowLongPtrW(hwnd as _, GWL_EXSTYLE, ex | WS_EX_LAYERED as isize);
        }
        SetLayeredWindowAttributes(
            hwnd as _,
            0,
            if square { 255 } else { PANEL_ALPHA },
            LWA_ALPHA,
        );
        if square || diameter <= 0 {
            SetWindowRgn(hwnd as _, std::ptr::null_mut(), 1);
        } else {
            SetWindowRgn(
                hwnd as _,
                CreateRoundRectRgn(0, 0, w + 1, h + 1, diameter, diameter),
                1,
            );
        }
    }
}

/// Self-drawn Win11 caption for the no-composition case. DWM is integrated by default in MICPE; only
/// when a build chooses not to integrate it (or dwm.exe is not running) does composition vanish and
/// the system caption fall back to classic raised buttons. In that case our own windows paint the
/// caption themselves: flat light bar, Win11 min/max/close glyphs, red close hover. With composition
/// present this stays out of the way and DWM draws the real Win11 caption.
/// `MICPE_FORCE_CUSTOM_CAPTION=1` forces the fallback (CI uses it to prove the no-DWM look).
pub mod caption {
    use super::{mix, pal, ui_face};
    use std::cell::Cell;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::*,
        UI::{
            Input::KeyboardAndMouse::{TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent},
            WindowsAndMessaging::*,
        },
    };

    const HTMIN: isize = 8; // HTMINBUTTON
    const HTMAX: isize = 9; // HTMAXBUTTON
    const HTCLOSE_: isize = 20; // HTCLOSE
    const HTCAP: isize = 2; // HTCAPTION

    thread_local! {
        static HOT: Cell<i32> = const { Cell::new(-1) }; // 0 min, 1 max, 2 close
        static PRESS: Cell<i32> = const { Cell::new(-1) };
    }

    pub fn custom() -> bool {
        std::env::var("MICPE_FORCE_CUSTOM_CAPTION").is_ok_and(|v| v.trim() == "1")
            || !unsafe { crate::dynapi::dwm::composition_enabled() }
    }

    fn scale() -> f32 {
        unsafe {
            let dc = GetDC(std::ptr::null_mut());
            let s = GetDeviceCaps(dc, LOGPIXELSX as i32) as f32 / 96.0;
            ReleaseDC(std::ptr::null_mut(), dc);
            if s > 0.0 { s } else { 1.0 }
        }
    }
    fn sc(v: i32) -> i32 {
        (v as f32 * scale()).round() as i32
    }

    /// Caption height in window coordinates (frame + caption), and the three button rects.
    fn geom(hwnd: HWND) -> Option<(RECT, [RECT; 3])> {
        unsafe {
            let (mut wr, mut cr) = (std::mem::zeroed::<RECT>(), std::mem::zeroed::<RECT>());
            if GetWindowRect(hwnd, &mut wr) == 0 || GetClientRect(hwnd, &mut cr) == 0 {
                return None;
            }
            let mut tl = POINT {
                x: cr.left,
                y: cr.top,
            };
            ClientToScreen(hwnd, &mut tl);
            let h = tl.y - wr.top;
            if h <= 0 {
                return None;
            }
            let w = wr.right - wr.left;
            let bw = sc(46);
            let mk = |i: i32| RECT {
                left: w - bw * (3 - i),
                top: 0,
                right: w - bw * (2 - i),
                bottom: h,
            };
            Some((
                RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                },
                [mk(0), mk(1), mk(2)],
            ))
        }
    }

    fn btn_at(hwnd: HWND, x: i32, y: i32) -> i32 {
        let Some((_, btns)) = geom(hwnd) else {
            return -1;
        };
        btns.iter()
            .position(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map_or(-1, |i| i as i32)
    }

    unsafe fn fill(dc: HDC, r: &RECT, c: u32) {
        let b = CreateSolidBrush(c);
        FillRect(dc, r, b);
        DeleteObject(b);
    }

    unsafe fn line(dc: HDC, x0: i32, y0: i32, x1: i32, y1: i32, c: u32, wdt: i32) {
        let p = CreatePen(PS_SOLID, wdt, c);
        let op = SelectObject(dc, p);
        MoveToEx(dc, x0, y0, std::ptr::null_mut());
        LineTo(dc, x1, y1);
        SelectObject(dc, op);
        DeleteObject(p);
    }

    unsafe fn glyph(dc: HDC, btn: i32, r: &RECT, ink: u32, zoomed: bool) {
        let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let s = sc(5); // half glyph size
        let wdt = sc(1).max(1);
        match btn {
            0 => line(dc, cx - s, cy, cx + s, cy, ink, wdt),
            1 if zoomed => {
                let p = CreatePen(PS_SOLID, wdt, ink);
                let (op, ob) = (
                    SelectObject(dc, p),
                    SelectObject(dc, GetStockObject(NULL_BRUSH)),
                );
                Rectangle(dc, cx - s + sc(2), cy - s, cx + s, cy + s - sc(2));
                Rectangle(dc, cx - s, cy - s + sc(2), cx + s - sc(2), cy + s);
                SelectObject(dc, op);
                SelectObject(dc, ob);
                DeleteObject(p);
            }
            1 => {
                let p = CreatePen(PS_SOLID, wdt, ink);
                let (op, ob) = (
                    SelectObject(dc, p),
                    SelectObject(dc, GetStockObject(NULL_BRUSH)),
                );
                Rectangle(dc, cx - s, cy - s, cx + s, cy + s);
                SelectObject(dc, op);
                SelectObject(dc, ob);
                DeleteObject(p);
            }
            _ => {
                line(dc, cx - s, cy - s, cx + s, cy + s, ink, wdt);
                line(dc, cx - s, cy + s, cx + s, cy - s, ink, wdt);
            }
        }
    }

    /// Paints the caption over the system one (call after DefWindowProc handled WM_NCPAINT).
    pub unsafe fn paint(hwnd: isize) {
        if !custom() {
            return;
        }
        let h = hwnd as HWND;
        let Some((cap, btns)) = geom(h) else { return };
        let dc = GetWindowDC(h);
        if dc.is_null() {
            return;
        }
        let p = pal();
        let active = GetForegroundWindow() == h;
        let bg = if active { p.bg } else { mix(p.bg, p.dim, 0.08) };
        fill(dc, &cap, bg);
        fill(
            dc,
            &RECT {
                left: cap.left,
                top: cap.bottom - 1,
                right: cap.right,
                bottom: cap.bottom,
            },
            p.line,
        );
        // icon + title
        let ic = {
            let a = SendMessageW(h, WM_GETICON, ICON_SMALL as usize, 0);
            if a != 0 {
                a
            } else {
                SendMessageW(h, WM_GETICON, ICON_BIG as usize, 0)
            }
        };
        let mut tx = sc(12);
        if ic != 0 {
            let px = sc(16);
            DrawIconEx(
                dc,
                tx,
                (cap.top + cap.bottom - px) / 2,
                ic as HICON,
                px,
                px,
                0,
                std::ptr::null_mut(),
                DI_NORMAL,
            );
            tx += px + sc(8);
        }
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        if n > 0 {
            let face: Vec<u16> = ui_face().encode_utf16().chain([0]).collect();
            let f = CreateFontW(-sc(13), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
            let of = SelectObject(dc, f);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, if active { p.text } else { p.dim });
            let mut tr = RECT {
                left: tx,
                top: cap.top,
                right: btns[0].left - sc(8),
                bottom: cap.bottom,
            };
            DrawTextW(
                dc,
                buf.as_ptr(),
                n as i32,
                &mut tr,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            SelectObject(dc, of);
            DeleteObject(f);
        }
        let zoomed = IsZoomed(h) != 0;
        for (i, r) in btns.iter().enumerate() {
            let i = i as i32;
            let (hot, press) = (HOT.get() == i, PRESS.get() == i);
            if hot || press {
                let c = if i == 2 {
                    if press { 0x001F_0FB2 } else { 0x0023_11E8 } // Win11 close red (COLORREF)
                } else if press {
                    mix(bg, p.text, 0.16)
                } else {
                    mix(bg, p.text, 0.08)
                };
                fill(dc, r, c);
            }
            let ink = if i == 2 && (hot || press) {
                0x00FF_FFFF
            } else if active {
                p.text
            } else {
                p.dim
            };
            glyph(dc, i, r, ink, zoomed);
        }
        ReleaseDC(h, dc);
    }

    fn repaint(hwnd: HWND) {
        unsafe {
            RedrawWindow(
                hwnd,
                std::ptr::null(),
                std::ptr::null_mut(),
                RDW_FRAME | RDW_INVALIDATE,
            )
        };
    }

    /// WM_NCHITTEST override (v0.7.8): the whole non-client area is
    /// answered here so drag and resize work even when a caller
    /// treats Some(..) as the full hit test: resize borders and
    /// corners first (corners get a wider grab than the edge strip),
    /// then the caption buttons, then HTCAPTION for the drag area.
    /// The client area still returns None (the caller's default).
    pub unsafe fn hit(hwnd: isize, lp: LPARAM) -> Option<LRESULT> {
        if !custom() {
            return None;
        }
        let h = hwnd as HWND;
        let (mut wr, mut cr) = (std::mem::zeroed::<RECT>(), std::mem::zeroed::<RECT>());
        if GetWindowRect(h, &mut wr) == 0 || GetClientRect(h, &mut cr) == 0 {
            return None;
        }
        let (x, y) = (
            (lp & 0xFFFF) as i16 as i32 - wr.left,
            ((lp >> 16) & 0xFFFF) as i16 as i32 - wr.top,
        );
        let (w, hh) = (wr.right - wr.left, wr.bottom - wr.top);
        if IsZoomed(h) == 0 {
            let fx = GetSystemMetrics(SM_CXSIZEFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER);
            let fy = GetSystemMetrics(SM_CYSIZEFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER);
            let (cx, cy) = (fx * 2 + 4, fy * 2 + 4); // corner grab wider than the edge strip
            let (l, r, t, b) = (x < fx, x >= w - fx, y < fy, y >= hh - fy);
            if t && x < cx {
                return Some(HTTOPLEFT as isize);
            }
            if t && x >= w - cx {
                return Some(HTTOPRIGHT as isize);
            }
            if b && x < cx {
                return Some(HTBOTTOMLEFT as isize);
            }
            if b && x >= w - cx {
                return Some(HTBOTTOMRIGHT as isize);
            }
            if l && y < cy {
                return Some(HTTOPLEFT as isize);
            }
            if r && y < cy {
                return Some(HTTOPRIGHT as isize);
            }
            if l && y >= hh - cy {
                return Some(HTBOTTOMLEFT as isize);
            }
            if r && y >= hh - cy {
                return Some(HTBOTTOMRIGHT as isize);
            }
            if l {
                return Some(HTLEFT as isize);
            }
            if r {
                return Some(HTRIGHT as isize);
            }
            if t {
                return Some(HTTOP as isize);
            }
            if b {
                return Some(HTBOTTOM as isize);
            }
        }
        let mut tl = POINT {
            x: cr.left,
            y: cr.top,
        };
        ClientToScreen(h, &mut tl);
        let cap_h = tl.y - wr.top;
        if y >= cap_h {
            return None;
        } // client: the caller's default decides
        match btn_at(h, x, y) {
            0 => Some(HTMIN),
            1 => Some(HTMAX),
            2 => Some(HTCLOSE_),
            _ => Some(HTCAP),
        }
    }

    /// Non-client mouse/activation routing. Returns Some(result) when the message is fully handled;
    /// None lets the caller run its default processing (drag, activation, text/icon changes).
    pub unsafe fn mouse(hwnd: isize, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if !custom() {
            return None;
        }
        let h = hwnd as HWND;
        match msg {
            WM_NCMOUSEMOVE => {
                let mut wr = std::mem::zeroed::<RECT>();
                GetWindowRect(h, &mut wr);
                let (x, y) = (
                    (lp & 0xFFFF) as i16 as i32 - wr.left,
                    ((lp >> 16) & 0xFFFF) as i16 as i32 - wr.top,
                );
                let b = btn_at(h, x, y);
                if HOT.replace(b) != b {
                    repaint(h);
                }
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
                // MICPE-Shell v0.5.1: over a button the message is fully
                // ours. Returning None let DefWindowProc draw the classic
                // themed hover button over the painted Win11 caption
                // (the red block with a gradient button inside it).
                if b >= 0 { Some(0) } else { None }
            }
            WM_NCMOUSELEAVE => {
                if HOT.replace(-1) != -1 {
                    repaint(h);
                }
                PRESS.set(-1);
                Some(0)
            }
            WM_NCLBUTTONDOWN => {
                let b = match wp as isize {
                    HTMIN => 0,
                    HTMAX => 1,
                    HTCLOSE_ => 2,
                    _ => -1,
                };
                if b >= 0 {
                    PRESS.set(b);
                    repaint(h);
                    return Some(0);
                }
                None
            }
            WM_NCLBUTTONUP => {
                let b = match wp as isize {
                    HTMIN => 0,
                    HTMAX => 1,
                    HTCLOSE_ => 2,
                    _ => -1,
                };
                let was = PRESS.replace(-1);
                repaint(h);
                if b >= 0 && was == b {
                    match b {
                        0 => {
                            ShowWindow(h, SW_MINIMIZE);
                        }
                        1 => {
                            ShowWindow(
                                h,
                                if IsZoomed(h) != 0 {
                                    SW_RESTORE
                                } else {
                                    SW_MAXIMIZE
                                },
                            );
                        }
                        _ => {
                            PostMessageW(h, WM_CLOSE, 0, 0);
                        }
                    }
                    return Some(0);
                }
                None
            }
            WM_NCACTIVATE => {
                // v0.7.8: the non-client paint is fully ours. Let
                // DefWindowProc record the activation state (it
                // draws the classic caption), then paint our Win11
                // caption over it synchronously in the same message,
                // so no system-button frame can show through.
                DefWindowProcW(h, msg, wp, lp);
                paint(hwnd);
                Some(1)
            }
            WM_NCPAINT => {
                // Frame borders stay the system's; the caption row
                // is overpainted synchronously before returning.
                DefWindowProcW(h, msg, wp, lp);
                paint(hwnd);
                Some(0)
            }
            WM_SETTEXT | WM_SETICON => {
                // v0.7.8: DefWindowProc redraws the classic caption
                // for a text/icon change. Run it first (it owns the
                // stored text/icon), then overpaint synchronously;
                // the old repaint-then-None order let the system
                // buttons paint last and show through.
                let r = DefWindowProcW(h, msg, wp, lp);
                paint(hwnd);
                Some(r)
            }
            WM_ACTIVATE => {
                let r = DefWindowProcW(h, msg, wp, lp);
                paint(hwnd);
                Some(r)
            }
            WM_WINDOWPOSCHANGED | WM_SIZE => {
                // Size/position changes make the system repaint the
                // frame; schedule the frame repaint so the NCPAINT
                // overpaint above runs for the new geometry. The
                // caller's own sizing still runs (None).
                repaint(h);
                None
            }
            _ => None,
        }
    }

    /// Call when a window is created / restyled: with composition the DWM attributes in win11_chrome
    /// are enough; without it, force a frame repaint so the painted caption appears at once.
    pub fn apply(hwnd: isize) {
        super::win11_chrome(hwnd);
        if custom() {
            repaint(hwnd as HWND);
        }
    }
}
