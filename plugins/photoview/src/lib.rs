// MICPE-PhotoView [picture] — Windows 11 Photos-style picture viewer (WIC decoder, GDI window).
// Top command bar (prev/next, zoom, fit, rotate, delete, fullscreen), centered picture, bottom filmstrip
// of the folder's pictures. Left/Right, Space, Backspace, PgUp/PgDn: previous / next; Home/End: first / last;
// wheel: zoom; drag: pan; double click or F: fit <-> 100%; 1: 100%; R: rotate; Del: to the Recycle Bin; Esc: close.
mod decode;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};
use winrust_common::t;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForSystem,
        Input::KeyboardAndMouse::*,
        Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, FOF_ALLOWUNDO, FO_DELETE, HDROP, SHFileOperationW, SHFILEOPSTRUCTW},
        WindowsAndMessaging::*,
    },
};

pub const EXTS: [&str; 11] = ["jpg", "jpeg", "jfif", "png", "bmp", "gif", "tif", "tiff", "webp", "heic", "avif"];
const WM_IMG: u32 = WM_APP + 1; // lparam = Box<(u32, Result<Img, String>)>
const WM_THUMB: u32 = WM_APP + 2; // wp = index, lparam = Box<Option<Img>>

static GEN: AtomicU32 = AtomicU32::new(0); // newest load; older decodes that finish late are dropped

#[derive(Default)]
struct App {
    files: Vec<PathBuf>,
    idx: usize,
    img: Option<decode::Img>,
    thumbs: Vec<Option<decode::Img>>,
    note: String,
    zoom: Option<f64>, // None = fit
    off: (f64, f64),
    drag: Option<(i32, i32)>,
    hover: i32, // command-bar button under the pointer, -1 = none
    font: isize,
    glyph: isize,
    dpi: i32,
    fullscreen: bool,
    saved_style: isize,
    saved_rect: RECT,
}
thread_local! { static APP: RefCell<App> = RefCell::new(App::default()) }

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
fn sc(v: i32) -> i32 { APP.with_borrow(|a| v * a.dpi.max(96) / 96) }

fn bg_bgr() -> [u8; 3] {
    let bg = winrust_common::style::pal().bg; // COLORREF 0x00BBGGRR
    [(bg >> 16) as u8, (bg >> 8) as u8, bg as u8]
}

fn is_pic(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

fn open(hwnd: HWND, path: &Path) {
    let Some(dir) = path.parent() else { return };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| is_pic(p)).collect();
    files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    let idx = files.iter().position(|p| p.as_os_str().eq_ignore_ascii_case(path.as_os_str())).unwrap_or_else(|| {
        files.insert(0, path.to_path_buf());
        0
    });
    let n = files.len();
    APP.with_borrow_mut(|a| (a.files, a.idx, a.thumbs) = (files, idx, (0..n).map(|_| None).collect()));
    load(hwnd);
    load_thumbs(hwnd);
}

fn load(hwnd: HWND) {
    let Some(path) = APP.with_borrow_mut(|a| {
        (a.zoom, a.off) = (None, (0.0, 0.0));
        a.note = "...".into();
        a.files.get(a.idx).cloned()
    }) else {
        return;
    };
    let g = GEN.fetch_add(1, Relaxed) + 1;
    let h = hwnd as isize;
    std::thread::spawn(move || {
        decode::com_init();
        let r = decode::decode(&path.to_string_lossy(), bg_bgr()).map_err(|e| e.message());
        unsafe { PostMessageW(h as HWND, WM_IMG, 0, Box::into_raw(Box::new((g, r))) as isize) };
    });
    unsafe { InvalidateRect(hwnd, null(), 0) };
    title(hwnd);
}

/// Filmstrip thumbnails: decoded small in the background, one message per picture.
fn load_thumbs(hwnd: HWND) {
    let files = APP.with_borrow(|a| a.files.clone());
    let h = hwnd as isize;
    std::thread::spawn(move || {
        decode::com_init();
        for (i, p) in files.iter().enumerate().take(80) {
            let thumb = decode::decode(&p.to_string_lossy(), bg_bgr()).ok().map(|img| downscale(img, 160));
            unsafe { PostMessageW(h as HWND, WM_THUMB, i, Box::into_raw(Box::new(thumb)) as isize) };
        }
    });
}

fn downscale(img: decode::Img, max_h: i32) -> decode::Img {
    if img.h <= max_h { return img; }
    let nh = max_h;
    let nw = (img.w * max_h / img.h).max(1);
    let mut bgra = vec![0u8; nw as usize * nh as usize * 4];
    for y in 0..nh {
        let sy = y * img.h / nh;
        for x in 0..nw {
            let sx = x * img.w / nw;
            let (s, d) = ((sy * img.w + sx) as usize * 4, (y * nw + x) as usize * 4);
            bgra[d..d + 4].copy_from_slice(&img.bgra[s..s + 4]);
        }
    }
    decode::Img { w: nw, h: nh, bgra }
}

fn rotate_cw(img: decode::Img) -> decode::Img {
    let (w, h) = (img.w, img.h);
    let mut bgra = vec![0u8; img.bgra.len()];
    for y in 0..h {
        for x in 0..w {
            let (s, d) = ((y * w + x) as usize * 4, (x * h + (h - 1 - y)) as usize * 4);
            bgra[d..d + 4].copy_from_slice(&img.bgra[s..s + 4]);
        }
    }
    decode::Img { w: h, h: w, bgra }
}

fn go(hwnd: HWND, to: impl FnOnce(usize, usize) -> usize) {
    let moved = APP.with_borrow_mut(|a| {
        let n = to(a.idx, a.files.len());
        (!a.files.is_empty() && n != a.idx).then(|| a.idx = n).is_some()
    });
    if moved { load(hwnd); }
}

/// Layout: (command-bar height, filmstrip height) in client pixels.
fn bars() -> (i32, i32) { (sc(52), sc(92)) }

/// (scale, x, y) of the picture inside the viewing area.
fn view(a: &App, cw: f64, ch: f64) -> Option<(f64, f64, f64)> {
    let i = a.img.as_ref()?;
    let (bar, film) = bars();
    let (top, vh) = (bar as f64, ch - bar as f64 - film as f64);
    let z = a.zoom.unwrap_or_else(|| (cw / i.w as f64).min(vh / i.h as f64).min(1.0));
    Some((z, (cw - i.w as f64 * z) / 2.0 + a.off.0, top + (vh - i.h as f64 * z) / 2.0 + a.off.1))
}

/// Command-bar buttons: (glyph, label). Fluent/MDL2 codepoints, labels keep them unambiguous.
fn buttons() -> [(&'static str, &'static str); 8] {
    [
        ("\u{E76B}", t!("Назад", "Previous", ja: "前へ", pt: "Anterior", zh: "上一张")),
        ("\u{E76C}", t!("Вперёд", "Next", ja: "次へ", pt: "Próxima", zh: "下一张")),
        ("\u{E71F}", t!("Меньше", "Zoom out", ja: "縮小", pt: "Reduzir", zh: "缩小")),
        ("\u{E8A3}", t!("Больше", "Zoom in", ja: "拡大", pt: "Ampliar", zh: "放大")),
        ("\u{E9A6}", t!("По размеру", "Fit", ja: "フィット", pt: "Ajustar", zh: "适应")),
        ("\u{E7AD}", t!("Повернуть", "Rotate", ja: "回転", pt: "Girar", zh: "旋转")),
        ("\u{E74D}", t!("Удалить", "Delete", ja: "削除", pt: "Excluir", zh: "删除")),
        ("\u{E740}", t!("Во весь экран", "Full screen", ja: "全画面", pt: "Tela cheia", zh: "全屏")),
    ]
}

fn button_rect(i: usize, cw: i32) -> RECT {
    let (bw, gap) = (sc(58), sc(6));
    let total = bw * 8 + gap * 7;
    let x = (cw - total) / 2 + i as i32 * (bw + gap);
    RECT { left: x, top: sc(6), right: x + bw, bottom: sc(46) }
}

/// Filmstrip cell for picture `i`, centered on the current one.
fn film_rect(i: usize, cw: i32, ch: i32, idx: usize) -> RECT {
    let (cell, gap) = (sc(72), sc(8));
    let (_, film) = bars();
    let top = ch - film + sc(10);
    let x = cw / 2 - cell / 2 + (i as i32 - idx as i32) * (cell + gap);
    RECT { left: x, top, right: x + cell, bottom: top + cell }
}

fn title(hwnd: HWND) {
    let t = APP.with_borrow(|a| match (a.files.get(a.idx), &a.img) {
        (Some(p), img) => {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let size = img.as_ref().map_or(String::new(), |i| format!("  {}x{}", i.w, i.h));
            format!("{name}  ({}/{}){size}  - {}", a.idx + 1, a.files.len(), t!("Фото", "Photos", ja: "フォト", pt: "Fotos", zh: "照片"))
        }
        _ => t!("Фото", "Photos", ja: "フォト", pt: "Fotos", zh: "照片").into(),
    });
    unsafe { SetWindowTextW(hwnd, wide(&t).as_ptr()) };
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let pal = winrust_common::style::pal();
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (cw, ch) = (rc.right, rc.bottom);
        let mem = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, cw, ch);
        let old = SelectObject(mem, bmp);
        let fill = |r: &RECT, color: u32| {
            let b = CreateSolidBrush(color);
            FillRect(mem, r, b);
            DeleteObject(b as _);
        };
        fill(&rc, pal.bg);
        APP.with_borrow(|a| {
            // picture (or the note) in the viewing area
            if let (Some(i), Some((z, x, y))) = (&a.img, view(a, cw as f64, ch as f64)) {
                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: i.w, biHeight: -i.h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..std::mem::zeroed() };
                SetStretchBltMode(mem, if z < 1.0 { HALFTONE } else { COLORONCOLOR } as _);
                SetBrushOrgEx(mem, 0, 0, null_mut());
                StretchDIBits(mem, x as i32, y as i32, (i.w as f64 * z).round() as i32, (i.h as f64 * z).round() as i32, 0, 0, i.w, i.h, i.bgra.as_ptr() as _, &bi, DIB_RGB_COLORS, SRCCOPY);
            } else {
                SelectObject(mem, a.font as _);
                SetBkMode(mem, TRANSPARENT as _);
                SetTextColor(mem, pal.dim);
                let (bar, film) = bars();
                let mut r = RECT { left: 0, top: bar, right: cw, bottom: ch - film };
                let text = wide(if a.files.is_empty() { t!("Откройте фото этой программой или перетащите его сюда", "Open a picture with this program, or drop one here", ja: "このプログラムで画像を開くか、ここにドロップしてください", pt: "Abra uma imagem com este programa ou solte uma aqui", zh: "用它打开一张图片，或把图片拖到这里") } else { &a.note });
                DrawTextW(mem, text.as_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            }
            // command bar
            let (bar, film) = bars();
            fill(&RECT { left: 0, top: 0, right: cw, bottom: bar }, pal.bg);
            fill(&RECT { left: 0, top: bar - 1, right: cw, bottom: bar }, pal.line);
            for (i, (glyph, label)) in buttons().iter().enumerate() {
                let r = button_rect(i, cw);
                if a.hover == i as i32 {
                    let b = CreateSolidBrush(pal.hover);
                    let pen = CreatePen(0, 1, pal.line);
                    let (ob, op) = (SelectObject(mem, b), SelectObject(mem, pen));
                    RoundRect(mem, r.left, r.top, r.right, r.bottom, sc(8), sc(8));
                    SelectObject(mem, ob); SelectObject(mem, op);
                    DeleteObject(b as _); DeleteObject(pen as _);
                }
                SetBkMode(mem, TRANSPARENT as _);
                SetTextColor(mem, pal.text);
                let gr = RECT { left: r.left, top: r.top + sc(2), right: r.right, bottom: r.top + sc(24) };
                if winrust_common::style::icon_glyphs() {
                    SelectObject(mem, a.glyph as _);
                    let mut gr = gr;
                    DrawTextW(mem, wide(glyph).as_ptr(), -1, &mut gr, DT_CENTER | DT_SINGLELINE | DT_NOPREFIX);
                } else {
                    // MICPE-Shell v0.5.1: no icon font in the PE — draw the shape stand-in
                    let cp = glyph.chars().next().map_or(0, |c| c as u32);
                    let px = sc(18);
                    winrust_common::shell_icon::draw_fluent_fallback(mem as isize, cp, (gr.left + gr.right - px) / 2, (gr.top + gr.bottom - px) / 2, px, pal.text);
                }
                SelectObject(mem, a.font as _);
                SetTextColor(mem, pal.dim);
                let mut lr = RECT { left: r.left, top: r.bottom - sc(16), right: r.right, bottom: r.bottom };
                DrawTextW(mem, wide(label).as_ptr(), -1, &mut lr, DT_CENTER | DT_SINGLELINE | DT_NOPREFIX);
            }
            // filmstrip
            fill(&RECT { left: 0, top: ch - film, right: cw, bottom: ch }, pal.bg);
            fill(&RECT { left: 0, top: ch - film, right: cw, bottom: ch - film + 1 }, pal.line);
            for (i, thumb) in a.thumbs.iter().enumerate() {
                let r = film_rect(i, cw, ch, a.idx);
                if r.right < 0 || r.left > cw { continue; }
                if let Some(timg) = thumb {
                    let mut bi: BITMAPINFO = std::mem::zeroed();
                    bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: timg.w, biHeight: -timg.h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..std::mem::zeroed() };
                    SetStretchBltMode(mem, HALFTONE as _);
                    SetBrushOrgEx(mem, 0, 0, null_mut());
                    // cover-crop: scale to fill the cell, centered, clipped so wide thumbs never bleed into neighbours
                    let z = ((r.right - r.left) as f64 / timg.w as f64).max((r.bottom - r.top) as f64 / timg.h as f64);
                    let (dw, dh) = ((timg.w as f64 * z).round() as i32, (timg.h as f64 * z).round() as i32);
                    let saved = SaveDC(mem);
                    IntersectClipRect(mem, r.left, r.top, r.right, r.bottom);
                    StretchDIBits(mem, r.left + ((r.right - r.left) - dw) / 2, r.top + ((r.bottom - r.top) - dh) / 2, dw, dh, 0, 0, timg.w, timg.h, timg.bgra.as_ptr() as _, &bi, DIB_RGB_COLORS, SRCCOPY);
                    RestoreDC(mem, saved);
                } else {
                    fill(&r, pal.hover);
                }
                if i == a.idx {
                    let pen = CreatePen(0, 2, pal.accent);
                    let op = SelectObject(mem, pen);
                    let ob = SelectObject(mem, GetStockObject(NULL_BRUSH as _));
                    RoundRect(mem, r.left - 2, r.top - 2, r.right + 2, r.bottom + 2, sc(8), sc(8));
                    SelectObject(mem, op); SelectObject(mem, ob);
                    DeleteObject(pen as _);
                }
            }
        });
        BitBlt(dc, 0, 0, cw, ch, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp as _);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
    }
}

/// Moves the current file to the Recycle Bin (the same $Recycle.Bin our file manager shows) and shows the next picture.
fn delete_current(hwnd: HWND) {
    let Some(p) = APP.with_borrow(|a| a.files.get(a.idx).cloned()) else { return };
    let mut from = wide(&p.to_string_lossy());
    from.push(0); // the list ends with a double NUL
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    (op.hwnd, op.wFunc, op.pFrom, op.fFlags) = (hwnd, FO_DELETE, from.as_ptr(), FOF_ALLOWUNDO as u16);
    if unsafe { SHFileOperationW(&mut op) } == 0 && op.fAnyOperationsAborted == 0 {
        APP.with_borrow_mut(|a| {
            a.files.remove(a.idx);
            if a.idx < a.thumbs.len() { a.thumbs.remove(a.idx); }
            a.idx = a.idx.min(a.files.len().saturating_sub(1));
            a.img = None;
        });
        load(hwnd);
    }
}

fn toggle_fullscreen(hwnd: HWND) {
    APP.with_borrow_mut(|a| unsafe {
        if a.fullscreen {
            SetWindowLongPtrW(hwnd, GWL_STYLE, a.saved_style);
            SetWindowPos(hwnd, null_mut(), a.saved_rect.left, a.saved_rect.top, a.saved_rect.right - a.saved_rect.left, a.saved_rect.bottom - a.saved_rect.top, SWP_FRAMECHANGED | SWP_NOZORDER);
            a.fullscreen = false;
        } else {
            a.saved_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            GetWindowRect(hwnd, &mut a.saved_rect);
            let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            SetWindowLongPtrW(hwnd, GWL_STYLE, WS_POPUP as isize | WS_VISIBLE as isize);
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, sw, sh, SWP_FRAMECHANGED);
            a.fullscreen = true;
        }
    });
    unsafe { InvalidateRect(hwnd, null(), 0) };
}

fn act(hwnd: HWND, i: usize) {
    match i {
        0 => go(hwnd, |x, _| x.saturating_sub(1)),
        1 => go(hwnd, |x, n| (x + 1).min(n.saturating_sub(1))),
        2 | 3 => {
            let k = if i == 3 { 1.25 } else { 1.0 / 1.25 };
            APP.with_borrow_mut(|a| {
                let mut rc: RECT = unsafe { std::mem::zeroed() };
                unsafe { GetClientRect(hwnd, &mut rc) };
                if let Some((z, _, _)) = view(a, rc.right as f64, rc.bottom as f64) { a.zoom = Some((z * k).clamp(0.02, 32.0)); }
            });
            unsafe { InvalidateRect(hwnd, null(), 0) };
        }
        4 => { APP.with_borrow_mut(|a| (a.zoom, a.off) = (None, (0.0, 0.0))); unsafe { InvalidateRect(hwnd, null(), 0) }; }
        5 => {
            APP.with_borrow_mut(|a| {
                if let Some(img) = a.img.take() { a.img = Some(rotate_cw(img)); }
                (a.zoom, a.off) = (None, (0.0, 0.0));
            });
            unsafe { InvalidateRect(hwnd, null(), 0) };
            title(hwnd);
        }
        6 => delete_current(hwnd),
        7 => toggle_fullscreen(hwnd),
        _ => {}
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let client = || {
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            (rc.right as f64, rc.bottom as f64)
        };
        let pt = || ((lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32);
        match msg {
            // Win11 caption: DWM's when composition exists, self-painted without DWM
            WM_NCPAINT => {
                let r = DefWindowProcW(hwnd, msg, wp, lp);
                winrust_common::style::caption::paint(hwnd as isize);
                r
            }
            WM_NCHITTEST => {
                if let Some(r) = winrust_common::style::caption::hit(hwnd as isize, lp) { r } else { DefWindowProcW(hwnd, msg, wp, lp) }
            }
            WM_NCMOUSEMOVE | WM_NCMOUSELEAVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONUP | WM_NCACTIVATE | WM_SETTEXT | WM_SETICON => {
                if let Some(r) = winrust_common::style::caption::mouse(hwnd as isize, msg, wp, lp) { r } else { DefWindowProcW(hwnd, msg, wp, lp) }
            }
            WM_CREATE => {
                let dpi = GetDpiForSystem() as i32;
                let f = CreateFontW(-(13 * dpi / 96), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(winrust_common::style::sans_face()).as_ptr());
                let g = CreateFontW(-(18 * dpi / 96), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(winrust_common::style::icon_face()).as_ptr());
                APP.with_borrow_mut(|a| (a.dpi, a.font, a.glyph) = (dpi, f as isize, g as isize));
                DragAcceptFiles(hwnd, 1);
                0
            }
            WM_PAINT => { paint(hwnd); 0 }
            WM_ERASEBKGND => 1,
            WM_SIZE => { InvalidateRect(hwnd, null(), 0); 0 }
            WM_DROPFILES => {
                let d = wp as HDROP;
                let mut buf = [0u16; 1024];
                let n = DragQueryFileW(d, 0, buf.as_mut_ptr(), buf.len() as u32) as usize;
                DragFinish(d);
                open(hwnd, Path::new(&String::from_utf16_lossy(&buf[..n])));
                0
            }
            WM_IMG => {
                let (g, r) = *Box::from_raw(lp as *mut (u32, Result<decode::Img, String>));
                if g == GEN.load(Relaxed) {
                    APP.with_borrow_mut(|a| match r {
                        Ok(i) => (a.img, a.note) = (Some(i), String::new()),
                        Err(e) => (a.img, a.note) = (None, winrust_common::tf!("Не удалось открыть это изображение: {}", "Cannot open this picture: {}", ja: "この画像を開けません: {}", pt: "Não foi possível abrir esta imagem: {}", zh: "无法打开这张图片：{}", e)),
                    });
                    InvalidateRect(hwnd, null(), 0);
                    title(hwnd);
                }
                0
            }
            WM_THUMB => {
                let thumb = *Box::from_raw(lp as *mut Option<decode::Img>);
                APP.with_borrow_mut(|a| {
                    if let Some(slot) = a.thumbs.get_mut(wp) { *slot = thumb; }
                });
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_MOUSEWHEEL => {
                let mut p = POINT { x: (lp & 0xFFFF) as i16 as i32, y: (lp >> 16) as i16 as i32 };
                ScreenToClient(hwnd, &mut p);
                let (cw, ch) = client();
                let k = if (wp >> 16) as i16 > 0 { 1.15 } else { 1.0 / 1.15 };
                APP.with_borrow_mut(|a| {
                    if let (Some(i), Some((z, x, y))) = (&a.img, view(a, cw, ch)) {
                        let z2 = (z * k).clamp(0.02, 32.0);
                        let (u, v) = ((p.x as f64 - x) / z, (p.y as f64 - y) / z);
                        a.off = (p.x as f64 - u * z2 - (cw - i.w as f64 * z2) / 2.0, p.y as f64 - v * z2 - ((ch - bars().0 as f64 - bars().1 as f64) - i.h as f64 * z2) / 2.0);
                        a.zoom = Some(z2);
                    }
                });
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_LBUTTONDOWN => {
                let (x, y) = pt();
                let (cw, ch) = client();
                let (cw, ch) = (cw as i32, ch as i32);
                if y < bars().0 {
                    if let Some(i) = (0..8).find(|&i| { let r = button_rect(i, cw); x >= r.left && x < r.right && y >= r.top && y < r.bottom }) {
                        act(hwnd, i);
                        return 0;
                    }
                }
                if y >= ch - bars().1 {
                    let hit = APP.with_borrow(|a| (0..a.files.len()).find(|&i| { let r = film_rect(i, cw, ch, a.idx); x >= r.left && x < r.right && y >= r.top && y < r.bottom }));
                    if let Some(i) = hit {
                        APP.with_borrow_mut(|a| a.idx = i);
                        load(hwnd);
                        return 0;
                    }
                }
                SetCapture(hwnd);
                APP.with_borrow_mut(|a| a.drag = Some((x, y)));
                0
            }
            WM_MOUSEMOVE => {
                let (x, y) = pt();
                let (cw, _) = client();
                let hover = if y < bars().0 { (0..8).find(|&i| { let r = button_rect(i, cw as i32); x >= r.left && x < r.right && y >= r.top && y < r.bottom }).map(|i| i as i32).unwrap_or(-1) } else { -1 };
                let changed = APP.with_borrow_mut(|a| {
                    let c = a.hover != hover;
                    a.hover = hover;
                    if let Some((px, py)) = a.drag {
                        a.off = (a.off.0 + (x - px) as f64, a.off.1 + (y - py) as f64);
                        a.drag = Some((x, y));
                        return true;
                    }
                    c
                });
                if changed { InvalidateRect(hwnd, null(), 0); }
                0
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                APP.with_borrow_mut(|a| a.drag = None);
                0
            }
            WM_LBUTTONDBLCLK => {
                APP.with_borrow_mut(|a| (a.zoom, a.off) = (a.zoom.is_none().then_some(1.0), (0.0, 0.0)));
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_KEYDOWN => {
                match wp as u16 {
                    VK_ESCAPE => {
                        if APP.with_borrow(|a| a.fullscreen) { toggle_fullscreen(hwnd); } else { DestroyWindow(hwnd); }
                    }
                    VK_RIGHT | VK_SPACE | VK_NEXT => go(hwnd, |i, n| (i + 1).min(n.saturating_sub(1))),
                    VK_LEFT | VK_BACK | VK_PRIOR => go(hwnd, |i, _| i.saturating_sub(1)),
                    VK_HOME => go(hwnd, |_, _| 0),
                    VK_END => go(hwnd, |_, n| n.saturating_sub(1)),
                    VK_DELETE => delete_current(hwnd),
                    k if k == b'R' as u16 => act(hwnd, 5),
                    k if k == b'1' as u16 || k == b'F' as u16 || k == b'0' as u16 => {
                        APP.with_borrow_mut(|a| (a.zoom, a.off) = (if k == b'1' as u16 { Some(1.0) } else { None }, (0.0, 0.0)));
                        InvalidateRect(hwnd, null(), 0);
                    }
                    _ => {}
                }
                0
            }
            WM_DESTROY => { PostQuitMessage(0); 0 }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub fn run() { run_with_args(winrust_common::host::args()) }

pub fn run_with_args(args: Vec<String>) {
    winrust_common::host::set_args(args);
    unsafe {
        decode::com_init();
        SetProcessDPIAware();
        let (inst, class) = (GetModuleHandleW(null()), wide("MicpePhoto"));
        let wc = WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(proc), cbClsExtra: 0, cbWndExtra: 0, hInstance: inst, hIcon: LoadIconW(inst, 1 as _), hCursor: LoadCursorW(null_mut(), IDC_ARROW), hbrBackground: null_mut(), lpszMenuName: null(), lpszClassName: class.as_ptr() };
        RegisterClassW(&wc);
        let mut wa: RECT = std::mem::zeroed();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut _, 0) == 0 {
            wa = RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) };
        }
        let (aw, ah) = ((wa.right - wa.left).max(320), (wa.bottom - wa.top).max(240));
        let (ww, wh) = (1280.min(aw * 94 / 100).max(320), 800.min(ah * 94 / 100).max(240));
        let (wx, wy) = (wa.left + (aw - ww) / 2, wa.top + (ah - wh) / 2);
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide(t!("Фото", "Photos", ja: "フォト", pt: "Fotos", zh: "照片")).as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, wx, wy, ww, wh, null_mut(), null_mut(), inst, null());
        winrust_common::style::caption::apply(hwnd as isize);
        if let Some(p) = winrust_common::host::argv().get(1).cloned() {
            open(hwnd, Path::new(&p));
        }
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}
