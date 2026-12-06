//! Optional Windows APIs loaded at runtime: DWM (dwmapi.dll), GDI+ (gdiplus.dll) and the WLAN API
//! (wlanapi.dll). A PE image may lack any of these DLLs or the service behind them; linking them
//! statically would stop the shell/taskbar/desktop before `main` even runs. Every wrapper here
//! returns an error code when its DLL or entry point is missing, so callers keep their existing
//! failure paths (plain GDI shapes, no DWM material, no Wi-Fi state) and the core UI still starts.

use std::ffi::c_void;
use std::sync::OnceLock;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

unsafe fn sym<T>(module: *mut c_void, name: &[u8]) -> Option<T> {
    let p = GetProcAddress(module as _, name.as_ptr())?;
    Some(std::mem::transmute_copy(&p))
}

unsafe fn load<T>(dll: &str, build: impl FnOnce(*mut c_void) -> Option<T>) -> Option<T> {
    let module = LoadLibraryW(wide(dll).as_ptr());
    if module.is_null() {
        return None;
    }
    build(module as *mut c_void)
}

/// DWM window attributes and thumbnails (dwmapi.dll). All wrappers return a nonzero HRESULT when
/// DWM is unavailable; callers already treat that as "keep the painted look".
pub mod dwm {
    use super::*;
    use windows_sys::Win32::{Foundation::SIZE, Graphics::Dwm::DWM_THUMBNAIL_PROPERTIES};

    type SetAttr = unsafe extern "system" fn(isize, u32, *const c_void, u32) -> i32;
    type GetAttr = unsafe extern "system" fn(isize, u32, *mut c_void, u32) -> i32;
    type Register = unsafe extern "system" fn(isize, isize, *mut isize) -> i32;
    type QuerySize = unsafe extern "system" fn(isize, *mut SIZE) -> i32;
    type Update = unsafe extern "system" fn(isize, *const DWM_THUMBNAIL_PROPERTIES) -> i32;
    type Unregister = unsafe extern "system" fn(isize) -> i32;
    type CompositionEnabled = unsafe extern "system" fn(*mut i32) -> i32;

    struct Fns {
        set_attr: SetAttr,
        get_attr: GetAttr,
        register: Register,
        query_size: QuerySize,
        update: Update,
        unregister: Unregister,
        composition: Option<CompositionEnabled>,
    }

    fn fns() -> Option<&'static Fns> {
        static FNS: OnceLock<Option<Fns>> = OnceLock::new();
        FNS.get_or_init(|| unsafe {
            load("dwmapi.dll", |m| {
                Some(Fns {
                    set_attr: sym(m, b"DwmSetWindowAttribute\0")?,
                    get_attr: sym(m, b"DwmGetWindowAttribute\0")?,
                    register: sym(m, b"DwmRegisterThumbnail\0")?,
                    query_size: sym(m, b"DwmQueryThumbnailSourceSize\0")?,
                    update: sym(m, b"DwmUpdateThumbnailProperties\0")?,
                    unregister: sym(m, b"DwmUnregisterThumbnail\0")?,
                    composition: sym(m, b"DwmIsCompositionEnabled\0"),
                })
            })
        })
        .as_ref()
    }

    const E_FAIL: i32 = -2147467259;

    pub unsafe fn set_window_attribute(hwnd: isize, attr: u32, value: *const c_void, size: u32) -> i32 {
        match fns() {
            Some(f) => (f.set_attr)(hwnd, attr, value, size),
            None => E_FAIL,
        }
    }

    pub unsafe fn get_window_attribute(hwnd: isize, attr: u32, value: *mut c_void, size: u32) -> i32 {
        match fns() {
            Some(f) => (f.get_attr)(hwnd, attr, value, size),
            None => E_FAIL,
        }
    }

    pub unsafe fn register_thumbnail(dest: isize, src: isize, id: *mut isize) -> i32 {
        match fns() {
            Some(f) => (f.register)(dest, src, id),
            None => E_FAIL,
        }
    }

    pub unsafe fn query_thumbnail_source_size(id: isize, size: *mut SIZE) -> i32 {
        match fns() {
            Some(f) => (f.query_size)(id, size),
            None => E_FAIL,
        }
    }

    pub unsafe fn update_thumbnail_properties(id: isize, props: *const DWM_THUMBNAIL_PROPERTIES) -> i32 {
        match fns() {
            Some(f) => (f.update)(id, props),
            None => E_FAIL,
        }
    }

    pub unsafe fn unregister_thumbnail(id: isize) -> i32 {
        match fns() {
            Some(f) => (f.unregister)(id),
            None => E_FAIL,
        }
    }

    /// Whether the desktop compositor is actually running. WinPE with DWM disabled (or no dwmapi at
    /// all) reports false, which is the signal to paint Win11 chrome by hand instead of trusting the
    /// system caption (the classic buttons it falls back to without composition).
    pub unsafe fn composition_enabled() -> bool {
        let Some(f) = fns() else { return false };
        let Some(comp) = f.composition else { return false };
        let mut on: i32 = 0;
        (comp)(&mut on) >= 0 && on != 0
    }
}

/// GDI+ anti-aliased shapes and image encode/decode (gdiplus.dll), with the same names and shapes
/// the call sites used from windows-sys. Every function returns a nonzero GpStatus when GDI+ is
/// unavailable; the shape code already falls back to plain GDI on that.
pub mod gdip {
    use super::*;
    use windows_sys::{core::GUID, Win32::Graphics::Gdi::{HBITMAP, HDC}};

    pub struct GpGraphics {
        _private: [u8; 0],
    }
    pub struct GpBrush {
        _private: [u8; 0],
    }
    pub struct GpSolidFill {
        _private: [u8; 0],
    }
    pub struct GpPath {
        _private: [u8; 0],
    }
    pub struct GpPen {
        _private: [u8; 0],
    }
    pub struct GpLineGradient {
        _private: [u8; 0],
    }
    pub struct GpBitmap {
        _private: [u8; 0],
    }
    pub struct GpImage {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct Point {
        pub X: i32,
        pub Y: i32,
    }

    #[repr(C)]
    pub struct GdiplusStartupInput {
        pub GdiplusVersion: u32,
        pub DebugEventCallback: *mut c_void,
        pub SuppressBackgroundThread: i32,
        pub SuppressExternalCodecs: i32,
    }

    pub const FillModeAlternate: i32 = 0;
    pub const SmoothingModeAntiAlias: i32 = 4;
    pub const PixelOffsetModeHalf: i32 = 4;
    pub const WrapModeTileFlipXY: i32 = 3;
    pub const LineCapRound: i32 = 2;
    pub const UnitPixel: i32 = 2;

    type Startup = unsafe extern "system" fn(*mut usize, *const GdiplusStartupInput, *mut *mut c_void) -> i32;
    type Shutdown = unsafe extern "system" fn(usize) -> i32;
    type CreateFromHdc = unsafe extern "system" fn(HDC, *mut *mut GpGraphics) -> i32;
    type DeleteGraphics = unsafe extern "system" fn(*mut GpGraphics) -> i32;
    type SetSmoothing = unsafe extern "system" fn(*mut GpGraphics, i32) -> i32;
    type SetPixelOffset = unsafe extern "system" fn(*mut GpGraphics, i32) -> i32;
    type CreatePath = unsafe extern "system" fn(i32, *mut *mut GpPath) -> i32;
    type AddPathArc = unsafe extern "system" fn(*mut GpPath, f32, f32, f32, f32, f32, f32) -> i32;
    type ClosePath = unsafe extern "system" fn(*mut GpPath) -> i32;
    type CreateSolidFill = unsafe extern "system" fn(u32, *mut *mut GpSolidFill) -> i32;
    type FillPath = unsafe extern "system" fn(*mut GpGraphics, *mut GpBrush, *mut GpPath) -> i32;
    type DeleteBrush = unsafe extern "system" fn(*mut GpBrush) -> i32;
    type DeletePath = unsafe extern "system" fn(*mut GpPath) -> i32;
    type CreateLineBrush = unsafe extern "system" fn(*const Point, *const Point, u32, u32, i32, *mut *mut GpLineGradient) -> i32;
    type FillRectI = unsafe extern "system" fn(*mut GpGraphics, *mut GpBrush, i32, i32, i32, i32) -> i32;
    type CreatePen1 = unsafe extern "system" fn(u32, f32, i32, *mut *mut GpPen) -> i32;
    type SetPenCap = unsafe extern "system" fn(*mut GpPen, i32) -> i32;
    type DrawArc = unsafe extern "system" fn(*mut GpGraphics, *mut GpPen, f32, f32, f32, f32, f32, f32) -> i32;
    type DrawLine = unsafe extern "system" fn(*mut GpGraphics, *mut GpPen, f32, f32, f32, f32) -> i32;
    type FillEllipse = unsafe extern "system" fn(*mut GpGraphics, *mut GpBrush, f32, f32, f32, f32) -> i32;
    type DeletePen = unsafe extern "system" fn(*mut GpPen) -> i32;
    type LoadImage = unsafe extern "system" fn(*const u16, *mut *mut GpImage) -> i32;
    type SaveImage = unsafe extern "system" fn(*mut GpImage, *const u16, *const GUID, *const c_void) -> i32;
    type DisposeImage = unsafe extern "system" fn(*mut GpImage) -> i32;
    type CreateBitmap = unsafe extern "system" fn(HBITMAP, *mut c_void, *mut *mut GpBitmap) -> i32;

    struct Fns {
        startup: Startup,
        shutdown: Shutdown,
        create_from_hdc: CreateFromHdc,
        delete_graphics: DeleteGraphics,
        set_smoothing: SetSmoothing,
        set_pixel_offset: SetPixelOffset,
        create_path: CreatePath,
        add_path_arc: AddPathArc,
        close_path: ClosePath,
        create_solid_fill: CreateSolidFill,
        fill_path: FillPath,
        delete_brush: DeleteBrush,
        delete_path: DeletePath,
        create_line_brush: CreateLineBrush,
        fill_rect_i: FillRectI,
        create_pen1: CreatePen1,
        set_pen_start_cap: SetPenCap,
        set_pen_end_cap: SetPenCap,
        draw_arc: DrawArc,
        draw_line: DrawLine,
        fill_ellipse: FillEllipse,
        delete_pen: DeletePen,
        load_image: LoadImage,
        save_image: SaveImage,
        dispose_image: DisposeImage,
        create_bitmap: CreateBitmap,
    }

    fn fns() -> Option<&'static Fns> {
        static FNS: OnceLock<Option<Fns>> = OnceLock::new();
        FNS.get_or_init(|| unsafe {
            load("gdiplus.dll", |m| {
                Some(Fns {
                    startup: sym(m, b"GdiplusStartup\0")?,
                    shutdown: sym(m, b"GdiplusShutdown\0")?,
                    create_from_hdc: sym(m, b"GdipCreateFromHDC\0")?,
                    delete_graphics: sym(m, b"GdipDeleteGraphics\0")?,
                    set_smoothing: sym(m, b"GdipSetSmoothingMode\0")?,
                    set_pixel_offset: sym(m, b"GdipSetPixelOffsetMode\0")?,
                    create_path: sym(m, b"GdipCreatePath\0")?,
                    add_path_arc: sym(m, b"GdipAddPathArc\0")?,
                    close_path: sym(m, b"GdipClosePathFigure\0")?,
                    create_solid_fill: sym(m, b"GdipCreateSolidFill\0")?,
                    fill_path: sym(m, b"GdipFillPath\0")?,
                    delete_brush: sym(m, b"GdipDeleteBrush\0")?,
                    delete_path: sym(m, b"GdipDeletePath\0")?,
                    create_line_brush: sym(m, b"GdipCreateLineBrushI\0")?,
                    fill_rect_i: sym(m, b"GdipFillRectangleI\0")?,
                    create_pen1: sym(m, b"GdipCreatePen1\0")?,
                    set_pen_start_cap: sym(m, b"GdipSetPenStartCap\0")?,
                    set_pen_end_cap: sym(m, b"GdipSetPenEndCap\0")?,
                    draw_arc: sym(m, b"GdipDrawArc\0")?,
                    draw_line: sym(m, b"GdipDrawLine\0")?,
                    fill_ellipse: sym(m, b"GdipFillEllipse\0")?,
                    delete_pen: sym(m, b"GdipDeletePen\0")?,
                    load_image: sym(m, b"GdipLoadImageFromFile\0")?,
                    save_image: sym(m, b"GdipSaveImageToFile\0")?,
                    dispose_image: sym(m, b"GdipDisposeImage\0")?,
                    create_bitmap: sym(m, b"GdipCreateBitmapFromHBITMAP\0")?,
                })
            })
        })
        .as_ref()
    }

    const ERR: i32 = 1; // GpStatus GenericError

    pub unsafe fn GdiplusStartup(token: *mut usize, input: *const GdiplusStartupInput, output: *mut *mut c_void) -> i32 {
        match fns() {
            Some(f) => (f.startup)(token, input, output),
            None => ERR,
        }
    }

    pub unsafe fn GdiplusShutdown(token: usize) -> i32 {
        match fns() {
            Some(f) => (f.shutdown)(token),
            None => ERR,
        }
    }

    pub unsafe fn GdipCreateFromHDC(dc: HDC, graphics: *mut *mut GpGraphics) -> i32 {
        match fns() {
            Some(f) => (f.create_from_hdc)(dc, graphics),
            None => ERR,
        }
    }

    pub unsafe fn GdipDeleteGraphics(graphics: *mut GpGraphics) -> i32 {
        match fns() {
            Some(f) => (f.delete_graphics)(graphics),
            None => ERR,
        }
    }

    pub unsafe fn GdipSetSmoothingMode(graphics: *mut GpGraphics, mode: i32) -> i32 {
        match fns() {
            Some(f) => (f.set_smoothing)(graphics, mode),
            None => ERR,
        }
    }

    pub unsafe fn GdipSetPixelOffsetMode(graphics: *mut GpGraphics, mode: i32) -> i32 {
        match fns() {
            Some(f) => (f.set_pixel_offset)(graphics, mode),
            None => ERR,
        }
    }

    pub unsafe fn GdipCreatePath(fill_mode: i32, path: *mut *mut GpPath) -> i32 {
        match fns() {
            Some(f) => (f.create_path)(fill_mode, path),
            None => ERR,
        }
    }

    pub unsafe fn GdipAddPathArc(path: *mut GpPath, x: f32, y: f32, width: f32, height: f32, start: f32, sweep: f32) -> i32 {
        match fns() {
            Some(f) => (f.add_path_arc)(path, x, y, width, height, start, sweep),
            None => ERR,
        }
    }

    pub unsafe fn GdipClosePathFigure(path: *mut GpPath) -> i32 {
        match fns() {
            Some(f) => (f.close_path)(path),
            None => ERR,
        }
    }

    pub unsafe fn GdipCreateSolidFill(color: u32, brush: *mut *mut GpSolidFill) -> i32 {
        match fns() {
            Some(f) => (f.create_solid_fill)(color, brush),
            None => ERR,
        }
    }

    pub unsafe fn GdipFillPath(graphics: *mut GpGraphics, brush: *mut GpBrush, path: *mut GpPath) -> i32 {
        match fns() {
            Some(f) => (f.fill_path)(graphics, brush, path),
            None => ERR,
        }
    }

    pub unsafe fn GdipDeleteBrush(brush: *mut GpBrush) -> i32 {
        match fns() {
            Some(f) => (f.delete_brush)(brush),
            None => ERR,
        }
    }

    pub unsafe fn GdipDeletePath(path: *mut GpPath) -> i32 {
        match fns() {
            Some(f) => (f.delete_path)(path),
            None => ERR,
        }
    }

    pub unsafe fn GdipCreateLineBrushI(p1: *const Point, p2: *const Point, c1: u32, c2: u32, wrap: i32, brush: *mut *mut GpLineGradient) -> i32 {
        match fns() {
            Some(f) => (f.create_line_brush)(p1, p2, c1, c2, wrap, brush),
            None => ERR,
        }
    }

    pub unsafe fn GdipFillRectangleI(graphics: *mut GpGraphics, brush: *mut GpBrush, x: i32, y: i32, width: i32, height: i32) -> i32 {
        match fns() {
            Some(f) => (f.fill_rect_i)(graphics, brush, x, y, width, height),
            None => ERR,
        }
    }

    pub unsafe fn GdipCreatePen1(color: u32, width: f32, unit: i32, pen: *mut *mut GpPen) -> i32 {
        match fns() {
            Some(f) => (f.create_pen1)(color, width, unit, pen),
            None => ERR,
        }
    }

    pub unsafe fn GdipSetPenStartCap(pen: *mut GpPen, cap: i32) -> i32 {
        match fns() {
            Some(f) => (f.set_pen_start_cap)(pen, cap),
            None => ERR,
        }
    }

    pub unsafe fn GdipSetPenEndCap(pen: *mut GpPen, cap: i32) -> i32 {
        match fns() {
            Some(f) => (f.set_pen_end_cap)(pen, cap),
            None => ERR,
        }
    }

    pub unsafe fn GdipDrawArc(graphics: *mut GpGraphics, pen: *mut GpPen, x: f32, y: f32, width: f32, height: f32, start: f32, sweep: f32) -> i32 {
        match fns() {
            Some(f) => (f.draw_arc)(graphics, pen, x, y, width, height, start, sweep),
            None => ERR,
        }
    }

    pub unsafe fn GdipDrawLine(graphics: *mut GpGraphics, pen: *mut GpPen, x1: f32, y1: f32, x2: f32, y2: f32) -> i32 {
        match fns() {
            Some(f) => (f.draw_line)(graphics, pen, x1, y1, x2, y2),
            None => ERR,
        }
    }

    pub unsafe fn GdipFillEllipse(graphics: *mut GpGraphics, brush: *mut GpBrush, x: f32, y: f32, width: f32, height: f32) -> i32 {
        match fns() {
            Some(f) => (f.fill_ellipse)(graphics, brush, x, y, width, height),
            None => ERR,
        }
    }

    pub unsafe fn GdipDeletePen(pen: *mut GpPen) -> i32 {
        match fns() {
            Some(f) => (f.delete_pen)(pen),
            None => ERR,
        }
    }

    pub unsafe fn GdipLoadImageFromFile(path: *const u16, image: *mut *mut GpImage) -> i32 {
        match fns() {
            Some(f) => (f.load_image)(path, image),
            None => ERR,
        }
    }

    pub unsafe fn GdipSaveImageToFile(image: *mut GpImage, path: *const u16, encoder: *const GUID, params: *const c_void) -> i32 {
        match fns() {
            Some(f) => (f.save_image)(image, path, encoder, params),
            None => ERR,
        }
    }

    pub unsafe fn GdipDisposeImage(image: *mut GpImage) -> i32 {
        match fns() {
            Some(f) => (f.dispose_image)(image),
            None => ERR,
        }
    }

    pub unsafe fn GdipCreateBitmapFromHBITMAP(bitmap: HBITMAP, palette: *mut c_void, out: *mut *mut GpBitmap) -> i32 {
        match fns() {
            Some(f) => (f.create_bitmap)(bitmap, palette, out),
            None => ERR,
        }
    }
}

/// The WLAN API (wlanapi.dll), same names and signatures as windows-sys. Every wrapper returns a
/// nonzero error when wlanapi.dll or an entry point is missing, which the callers already read as
/// "no Wi-Fi here".
pub mod wlan {
    use super::*;
    use windows_sys::{
        core::GUID,
        Win32::{
            Foundation::HANDLE,
            NetworkManagement::WiFi::{
                DOT11_SSID, WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO_LIST, WLAN_INTF_OPCODE, WLAN_NOTIFICATION_CALLBACK, WLAN_OPCODE_VALUE_TYPE, WLAN_RAW_DATA,
            },
        },
    };

    type Open = unsafe extern "system" fn(u32, *const c_void, *mut u32, *mut HANDLE) -> u32;
    type Close = unsafe extern "system" fn(HANDLE, *const c_void) -> u32;
    type EnumIfaces = unsafe extern "system" fn(HANDLE, *const c_void, *mut *mut WLAN_INTERFACE_INFO_LIST) -> u32;
    type FreeMem = unsafe extern "system" fn(*const c_void);
    type Query = unsafe extern "system" fn(HANDLE, *const GUID, WLAN_INTF_OPCODE, *const c_void, *mut u32, *mut *mut c_void, *mut WLAN_OPCODE_VALUE_TYPE) -> u32;
    type Available = unsafe extern "system" fn(HANDLE, *const GUID, u32, *const c_void, *mut *mut WLAN_AVAILABLE_NETWORK_LIST) -> u32;
    type Scan = unsafe extern "system" fn(HANDLE, *const GUID, *const DOT11_SSID, *const WLAN_RAW_DATA, *const c_void) -> u32;
    type Connect = unsafe extern "system" fn(HANDLE, *const GUID, *const WLAN_CONNECTION_PARAMETERS, *const c_void) -> u32;
    type Disconnect = unsafe extern "system" fn(HANDLE, *const GUID, *const c_void) -> u32;
    type DeleteProfile = unsafe extern "system" fn(HANDLE, *const GUID, *const u16, *const c_void) -> u32;
    type SetProfile = unsafe extern "system" fn(HANDLE, *const GUID, u32, *const u16, *const u16, i32, *const c_void, *mut u32) -> u32;
    type SetEap = unsafe extern "system" fn(HANDLE, *const GUID, *const u16, u32, *const u16, *const c_void) -> u32;
    type SetIface = unsafe extern "system" fn(HANDLE, *const GUID, WLAN_INTF_OPCODE, u32, *const c_void, *const c_void) -> u32;
    type Reason = unsafe extern "system" fn(u32, u32, *mut u16, *const c_void) -> u32;
    type Register = unsafe extern "system" fn(HANDLE, u32, i32, WLAN_NOTIFICATION_CALLBACK, *mut c_void, *const c_void, *mut u32) -> u32;

    struct Fns {
        open: Open,
        close: Close,
        enum_ifaces: EnumIfaces,
        free_mem: FreeMem,
        query: Query,
        available: Available,
        scan: Scan,
        connect: Connect,
        disconnect: Disconnect,
        delete_profile: DeleteProfile,
        set_profile: SetProfile,
        set_eap: SetEap,
        set_iface: SetIface,
        reason: Reason,
        register: Register,
    }

    fn fns() -> Option<&'static Fns> {
        static FNS: OnceLock<Option<Fns>> = OnceLock::new();
        FNS.get_or_init(|| unsafe {
            load("wlanapi.dll", |m| {
                Some(Fns {
                    open: sym(m, b"WlanOpenHandle\0")?,
                    close: sym(m, b"WlanCloseHandle\0")?,
                    enum_ifaces: sym(m, b"WlanEnumInterfaces\0")?,
                    free_mem: sym(m, b"WlanFreeMemory\0")?,
                    query: sym(m, b"WlanQueryInterface\0")?,
                    available: sym(m, b"WlanGetAvailableNetworkList\0")?,
                    scan: sym(m, b"WlanScan\0")?,
                    connect: sym(m, b"WlanConnect\0")?,
                    disconnect: sym(m, b"WlanDisconnect\0")?,
                    delete_profile: sym(m, b"WlanDeleteProfile\0")?,
                    set_profile: sym(m, b"WlanSetProfile\0")?,
                    set_eap: sym(m, b"WlanSetProfileEapXmlUserData\0")?,
                    set_iface: sym(m, b"WlanSetInterface\0")?,
                    reason: sym(m, b"WlanReasonCodeToString\0")?,
                    register: sym(m, b"WlanRegisterNotification\0")?,
                })
            })
        })
        .as_ref()
    }

    const ERR: u32 = 50; // ERROR_NOT_SUPPORTED

    pub unsafe fn WlanOpenHandle(version: u32, reserved: *const c_void, negotiated: *mut u32, handle: *mut HANDLE) -> u32 {
        match fns() {
            Some(f) => (f.open)(version, reserved, negotiated, handle),
            None => ERR,
        }
    }

    pub unsafe fn WlanCloseHandle(handle: HANDLE, reserved: *const c_void) -> u32 {
        match fns() {
            Some(f) => (f.close)(handle, reserved),
            None => ERR,
        }
    }

    pub unsafe fn WlanEnumInterfaces(handle: HANDLE, reserved: *const c_void, list: *mut *mut WLAN_INTERFACE_INFO_LIST) -> u32 {
        match fns() {
            Some(f) => (f.enum_ifaces)(handle, reserved, list),
            None => ERR,
        }
    }

    pub unsafe fn WlanFreeMemory(memory: *const c_void) {
        if let Some(f) = fns() {
            (f.free_mem)(memory);
        }
    }

    pub unsafe fn WlanQueryInterface(handle: HANDLE, guid: *const GUID, opcode: WLAN_INTF_OPCODE, reserved: *const c_void, size: *mut u32, data: *mut *mut c_void, value_type: *mut WLAN_OPCODE_VALUE_TYPE) -> u32 {
        match fns() {
            Some(f) => (f.query)(handle, guid, opcode, reserved, size, data, value_type),
            None => ERR,
        }
    }

    pub unsafe fn WlanGetAvailableNetworkList(handle: HANDLE, guid: *const GUID, flags: u32, reserved: *const c_void, list: *mut *mut WLAN_AVAILABLE_NETWORK_LIST) -> u32 {
        match fns() {
            Some(f) => (f.available)(handle, guid, flags, reserved, list),
            None => ERR,
        }
    }

    pub unsafe fn WlanScan(handle: HANDLE, guid: *const GUID, ssid: *const DOT11_SSID, ie: *const WLAN_RAW_DATA, reserved: *const c_void) -> u32 {
        match fns() {
            Some(f) => (f.scan)(handle, guid, ssid, ie, reserved),
            None => ERR,
        }
    }

    pub unsafe fn WlanConnect(handle: HANDLE, guid: *const GUID, params: *const WLAN_CONNECTION_PARAMETERS, reserved: *const c_void) -> u32 {
        match fns() {
            Some(f) => (f.connect)(handle, guid, params, reserved),
            None => ERR,
        }
    }

    pub unsafe fn WlanDisconnect(handle: HANDLE, guid: *const GUID, reserved: *const c_void) -> u32 {
        match fns() {
            Some(f) => (f.disconnect)(handle, guid, reserved),
            None => ERR,
        }
    }

    pub unsafe fn WlanDeleteProfile(handle: HANDLE, guid: *const GUID, profile: *const u16, reserved: *const c_void) -> u32 {
        match fns() {
            Some(f) => (f.delete_profile)(handle, guid, profile, reserved),
            None => ERR,
        }
    }

    pub unsafe fn WlanSetProfile(handle: HANDLE, guid: *const GUID, flags: u32, xml: *const u16, security: *const u16, overwrite: i32, reserved: *const c_void, reason: *mut u32) -> u32 {
        match fns() {
            Some(f) => (f.set_profile)(handle, guid, flags, xml, security, overwrite, reserved, reason),
            None => ERR,
        }
    }

    pub unsafe fn WlanSetProfileEapXmlUserData(handle: HANDLE, guid: *const GUID, profile: *const u16, flags: u32, xml: *const u16, reserved: *const c_void) -> u32 {
        match fns() {
            Some(f) => (f.set_eap)(handle, guid, profile, flags, xml, reserved),
            None => ERR,
        }
    }

    pub unsafe fn WlanSetInterface(handle: HANDLE, guid: *const GUID, opcode: WLAN_INTF_OPCODE, size: u32, data: *const c_void, reserved: *const c_void) -> u32 {
        match fns() {
            Some(f) => (f.set_iface)(handle, guid, opcode, size, data, reserved),
            None => ERR,
        }
    }

    pub unsafe fn WlanReasonCodeToString(code: u32, size: u32, buffer: *mut u16, reserved: *const c_void) -> u32 {
        match fns() {
            Some(f) => (f.reason)(code, size, buffer, reserved),
            None => ERR,
        }
    }

    pub unsafe fn WlanRegisterNotification(handle: HANDLE, source: u32, ignore_duplicate: i32, callback: WLAN_NOTIFICATION_CALLBACK, context: *mut c_void, reserved: *const c_void, prev_source: *mut u32) -> u32 {
        match fns() {
            Some(f) => (f.register)(handle, source, ignore_duplicate, callback, context, reserved, prev_source),
            None => ERR,
        }
    }
}
