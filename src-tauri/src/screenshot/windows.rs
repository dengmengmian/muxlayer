//! One worker for the lifetime of a selection. GetMessage sleeps between input
//! events. A pin retains only the cropped bitmap, with no screen capture loop.
use super::ScreenshotSettings;
use std::{
    borrow::Cow,
    mem::size_of,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Mutex,
    },
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::CoTaskMemFree, LibraryLoader::GetModuleHandleW},
        UI::{
            Controls::Dialogs::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*,
            WindowsAndMessaging::*,
        },
    },
};

static SELECTING: AtomicBool = AtomicBool::new(false);
static GENERATION: AtomicUsize = AtomicUsize::new(0);
static WINDOWS: Mutex<Vec<isize>> = Mutex::new(Vec::new());
static STYLE: AtomicUsize = AtomicUsize::new(1);
// GDI COLORREF values use BGR byte order. Slot zero keeps the original mosaic.
static MOSAIC_STYLE: AtomicUsize = AtomicUsize::new(0);
const COLORS: [u32; 8] = [
    0x505bff, 0x2d98ff, 0x31d4ff, 0x73c836, 0xff8730, 0xec629a, 0xffffff, 0,
];
const MOSAIC_BRUSH: usize = 13;
const SOLID: usize = 14;
const COPY_HEX: usize = 15;
const COPY_RGB: usize = 16;
const OCR: usize = 17;
const TRANSLATE: usize = 18;
const TOOLS: [(usize, &str); 15] = [
    (0, "□"),
    (1, "○"),
    (2, "↗"),
    (3, "✎"),
    (4, "▦"),
    (5, "T"),
    (6, "①"),
    (OCR, "OCR"),
    (TRANSLATE, "译"),
    (7, "⚑"),
    (8, "↶"),
    (9, "↷"),
    (10, "↓"),
    (11, "×"),
    (12, "✓"),
];

pub fn authorized() -> Option<bool> {
    None
}
pub fn permission() {}
pub fn folder() -> Result<Option<String>, String> {
    unsafe {
        let info = BROWSEINFOW {
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            ..Default::default()
        };
        let item = SHBrowseForFolderW(&info);
        if item.is_null() {
            return Ok(None);
        }
        let mut path = [0u16; 260];
        let ok = SHGetPathFromIDListW(item, path.as_mut_ptr());
        CoTaskMemFree(item.cast());
        if ok == 0 {
            return Err("Cannot read destination".into());
        }
        Ok(Some(decode(&path)))
    }
}
fn decode(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
}
unsafe fn choose_save_path(owner: HWND, s: &ScreenshotSettings) -> Result<Option<PathBuf>, String> {
    let mut directory: Vec<u16> = s.directory.encode_utf16().chain([0]).collect();
    if s.directory.is_empty() {
        directory.resize(260, 0);
        if SHGetFolderPathW(
            null_mut(),
            CSIDL_MYPICTURES as i32,
            null_mut(),
            0,
            directory.as_mut_ptr(),
        ) < 0
        {
            return Err("Cannot locate Pictures".into());
        }
    }
    let name = format!(
        "MuxLayer {}.{}",
        chrono::Local::now().format("%Y-%m-%d %H.%M.%S%.3f"),
        s.format
    );
    let mut path: Vec<u16> = name.encode_utf16().collect();
    path.resize(32768, 0);
    let jpg = s.format == "jpg";
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrInitialDir: directory.as_ptr(),
        lpstrFilter: if jpg {
            w!("JPEG\0*.jpg;*.jpeg\0")
        } else {
            w!("PNG\0*.png\0")
        },
        lpstrDefExt: if jpg { w!("jpg") } else { w!("png") },
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT,
        ..Default::default()
    };
    if GetSaveFileNameW(&mut dialog) == 0 {
        let code = CommDlgExtendedError();
        return if code == 0 {
            Ok(None)
        } else {
            Err(format!("Save dialog failed ({code})"))
        };
    }
    let file = PathBuf::from(decode(&path));
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    if !(ext.eq_ignore_ascii_case(&s.format) || jpg && ext.eq_ignore_ascii_case("jpeg")) {
        return Err(format!("Expected a .{} file", s.format));
    }
    Ok(Some(file))
}

pub fn stop() {
    GENERATION.fetch_add(1, SeqCst);
    for &hwnd in WINDOWS.lock().unwrap().iter() {
        unsafe {
            PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
        }
    }
}
pub fn start(settings: &ScreenshotSettings) -> Result<(), String> {
    if SELECTING.swap(true, SeqCst) {
        return Ok(());
    }
    let token = GENERATION.load(SeqCst);
    let options = settings.clone();
    std::thread::Builder::new()
        .name("screenshot".into())
        .spawn(move || {
            // Win32 drawing handles stay on their creating thread.
            let result = unsafe { capture(options, token) };
            SELECTING.store(false, SeqCst);
            match result {
                Ok(Some((image, rect))) if GENERATION.load(SeqCst) == token => unsafe {
                    pin(image, rect, token)
                },
                Err(error) => unsafe {
                    let msg: Vec<u16> = error.encode_utf16().chain([0]).collect();
                    MessageBoxW(null_mut(), msg.as_ptr(), w!("MuxLayer"), MB_ICONERROR);
                },
                _ => {}
            }
        })
        .map_err(|e| {
            SELECTING.store(false, SeqCst);
            e.to_string()
        })?;
    Ok(())
}

struct Bitmap {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    data: *mut u8,
    w: i32,
    h: i32,
}

#[test]
fn save_preserves_rgba_for_copy_and_writes_readable_png_and_jpeg() {
    let rgba = [255, 0, 0, 255].repeat(64);
    for format in [image::ImageFormat::Png, image::ImageFormat::Jpeg] {
        let mut file = std::io::Cursor::new(Vec::new());
        encode(&mut file, &rgba, 8, 8, format).unwrap();
        let bytes = file.into_inner();
        assert_eq!(image::guess_format(&bytes).unwrap(), format);
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!(decoded.dimensions(), (8, 8));
        assert!(decoded.get_pixel(0, 0)[0] > 245);
    }
}

fn encode(
    out: &mut (impl std::io::Write + std::io::Seek),
    rgba: &[u8],
    width: u32,
    height: u32,
    format: image::ImageFormat,
) -> image::ImageResult<()> {
    if format == image::ImageFormat::Jpeg {
        // The raw JPEG writer rejects RGBA. Borrow the pixels and let the
        // encoder read RGB blocks without allocating another full-size frame.
        let pixels = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(width, height, rgba)
            .ok_or_else(|| std::io::Error::other("Invalid screenshot size"))?;
        image::codecs::jpeg::JpegEncoder::new_with_quality(out, 94).encode_image(&pixels)
    } else {
        image::write_buffer_with_format(out, rgba, width, height, image::ColorType::Rgba8, format)
    }
}

impl Bitmap {
    unsafe fn new(w: i32, h: i32) -> Result<Self, String> {
        if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > 100_000_000 {
            return Err("Invalid screenshot size".into());
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut ptr = null_mut();
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return Err("Cannot create display context".into());
        }
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
        if bitmap.is_null() {
            DeleteDC(dc);
            return Err("Cannot allocate screenshot".into());
        }
        let previous = SelectObject(dc, bitmap);
        Ok(Self {
            dc,
            bitmap,
            previous,
            data: ptr.cast(),
            w,
            h,
        })
    }
    unsafe fn rgba(&mut self) -> &[u8] {
        GdiFlush();
        let data = std::slice::from_raw_parts_mut(self.data, (self.w * self.h * 4) as usize);
        for p in data.chunks_exact_mut(4) {
            p.swap(0, 2);
            p[3] = 255;
        }
        data
    }
    unsafe fn export(
        &mut self,
        s: &ScreenshotSettings,
        destination: Option<&Path>,
    ) -> Result<(), String> {
        let (w, h) = (self.w, self.h);
        let data = self.rgba();
        if let Some(path) = destination {
            use std::io::{BufWriter, Write};
            let parent = path.parent().ok_or("Invalid save path")?;
            let file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
            let mut f = BufWriter::new(&file);
            let format = if s.format == "jpg" {
                image::ImageFormat::Jpeg
            } else {
                image::ImageFormat::Png
            };
            encode(&mut f, data, w as u32, h as u32, format).map_err(|e| e.to_string())?;
            f.flush().map_err(|e| e.to_string())?;
            drop(f);
            file.persist(path).map_err(|e| e.to_string())?;
        }
        if destination.is_none() || s.copy_on_save {
            arboard::Clipboard::new()
                .and_then(|mut cb| {
                    cb.set_image(arboard::ImageData {
                        width: w as usize,
                        height: h as usize,
                        bytes: Cow::Borrowed(data),
                    })
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

struct Window(HWND);
impl Window {
    unsafe fn new(r: RECT, token: usize) -> Result<Self, String> {
        let instance = GetModuleHandleW(null());
        let class = w!("MuxLayerScreenshot");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_CROSS),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let h = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_COMPOSITED,
            class,
            w!("MuxLayer"),
            WS_POPUP,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if h.is_null() {
            return Err("Cannot open screenshot window".into());
        }
        WINDOWS.lock().unwrap().push(h as isize);
        if token == GENERATION.load(SeqCst) {
            ShowWindow(h, SW_SHOW);
            SetForegroundWindow(h);
            SetFocus(h);
            InvalidateRect(h, null(), 0);
        } else {
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
        Ok(Self(h))
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        WINDOWS.lock().unwrap().retain(|h| *h != self.0 as isize);
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

unsafe fn pin(image: Bitmap, mut r: RECT, token: usize) {
    let window = match Window::new(r, token) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("[screenshot] {e}");
            return;
        }
    };
    let h = window.0;
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 && IsWindow(h) != 0 {
        match msg.message {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                GetClientRect(h, &mut r);
                SetStretchBltMode(dc, HALFTONE);
                StretchBlt(
                    dc, 0, 0, r.right, r.bottom, image.dc, 0, 0, image.w, image.h, SRCCOPY,
                );
                EndPaint(h, &ps);
            }
            WM_LBUTTONDOWN => {
                SendMessageW(h, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
            }
            WM_MOUSEWHEEL => {
                GetWindowRect(h, &mut r);
                let scale = if msg.wParam as i32 > 0 { 1.1 } else { 0.91 };
                let w = (((r.right - r.left) as f64 * scale) as i32).clamp(20, 16384);
                SetWindowPos(
                    h,
                    null_mut(),
                    0,
                    0,
                    w,
                    (w * image.h / image.w).clamp(1, 16384),
                    SWP_NOMOVE | SWP_NOZORDER,
                );
                InvalidateRect(h, null(), 0);
            }
            WM_CLOSE | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN => break,
            WM_KEYDOWN if msg.wParam == VK_ESCAPE as usize => break,
            _ => {
                DispatchMessageW(&msg);
            }
        }
    }
}

fn between(a: POINT, b: POINT) -> RECT {
    RECT {
        left: a.x.min(b.x),
        right: a.x.max(b.x),
        top: a.y.min(b.y),
        bottom: a.y.max(b.y),
    }
}
fn contains(r: RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}
unsafe fn fill(dc: HDC, r: RECT, c: u32) {
    let brush = CreateSolidBrush(c);
    FillRect(dc, &r, brush);
    DeleteObject(brush);
}
unsafe fn label(dc: HDC, x: i32, y: i32, text: &str, color: u32) {
    let text: Vec<u16> = text.encode_utf16().collect();
    SetTextColor(dc, color);
    SetBkMode(dc, TRANSPARENT as i32);
    TextOutW(dc, x, y, text.as_ptr(), text.len() as i32);
}
struct Mark {
    kind: usize,
    points: Vec<POINT>,
    color: u32,
    width: i32,
    text: Vec<u16>,
}
impl Mark {
    unsafe fn paint(
        &self,
        dc: HDC,
        frame: &Bitmap,
        mosaic: Option<&Bitmap>,
        tint: Option<&Bitmap>,
    ) {
        let a = self.points[0];
        let b = *self.points.last().unwrap();
        let r = between(a, b);
        let saved = SaveDC(dc);
        let pen = CreatePen(PS_SOLID, self.width, self.color);
        SelectObject(dc, pen);
        SelectObject(dc, GetStockObject(NULL_BRUSH));
        let mut font = null_mut();
        match self.kind {
            0 => {
                Rectangle(dc, r.left, r.top, r.right, r.bottom);
            }
            1 => {
                Ellipse(dc, r.left, r.top, r.right, r.bottom);
            }
            2 => {
                let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
                let len = dx.hypot(dy);
                if len > 0. {
                    let unit = (self.width as f64).min(len / 16.);
                    let axis = |x: f64, y: f64| POINT {
                        x: a.x + ((x * dx - y * dy) / len).round() as i32,
                        y: a.y + ((x * dy + y * dx) / len).round() as i32,
                    };
                    let neck = len - 6.8 * unit;
                    let wing = len - 8. * unit;
                    let tail = 0.8 * unit;
                    let shape = [
                        axis(0., -tail),
                        axis(neck, -2. * unit),
                        axis(wing, -5. * unit),
                        b,
                        axis(wing, 5. * unit),
                        axis(neck, 2. * unit),
                        axis(0., tail),
                        axis(-0.7 * tail, 0.7 * tail),
                        axis(-tail, 0.),
                        axis(-0.7 * tail, -0.7 * tail),
                    ];
                    SelectObject(dc, GetStockObject(NULL_PEN));
                    SelectObject(dc, GetStockObject(DC_BRUSH));
                    SetDCBrushColor(dc, self.color);
                    Polygon(dc, shape.as_ptr(), shape.len() as i32);
                }
            }
            6 => {
                let radius = (8 + self.width * 3 / 2).max(4 + 5 * self.text.len() as i32);
                let mut bounds = RECT {
                    left: b.x - radius,
                    top: b.y - radius,
                    right: b.x + radius,
                    bottom: b.y + radius,
                };
                SelectObject(dc, GetStockObject(NULL_PEN));
                SelectObject(dc, GetStockObject(DC_BRUSH));
                SetDCBrushColor(dc, self.color);
                Ellipse(dc, bounds.left, bounds.top, bounds.right, bounds.bottom);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(
                    dc,
                    if (self.color >> 8) & 255 > 178 {
                        0
                    } else {
                        0xffffff
                    },
                );
                DrawTextW(
                    dc,
                    self.text.as_ptr(),
                    self.text.len() as i32,
                    &mut bounds,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            }
            3 => {
                Polyline(dc, self.points.as_ptr(), self.points.len() as i32);
            }
            5 => {
                font = CreateFontW(
                    16 + self.width * 3,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    0,
                    0,
                    w!("Segoe UI"),
                );
                SelectObject(dc, font);
                label(
                    dc,
                    a.x,
                    a.y,
                    &String::from_utf16_lossy(&self.text),
                    self.color,
                );
            }
            4 | MOSAIC_BRUSH => {
                // Clip the same pixelated image to either a round stroke or a box.
                let brush = self.kind == MOSAIC_BRUSH;
                let clipped = if brush {
                    let radius = self.width / 2;
                    let dot = self.points.iter().all(|p| p.x == a.x && p.y == a.y);
                    SetPolyFillMode(dc, WINDING);
                    BeginPath(dc) != 0
                        && (if dot {
                            Ellipse(dc, a.x - radius, a.y - radius, a.x + radius, a.y + radius) != 0
                        } else {
                            Polyline(dc, self.points.as_ptr(), self.points.len() as i32) != 0
                        })
                        && EndPath(dc) != 0
                        && (dot || WidenPath(dc) != 0)
                        && SelectClipPath(dc, RGN_AND) != 0
                } else {
                    IntersectClipRect(dc, r.left, r.top, r.right, r.bottom) != 0
                };
                if !clipped {
                    AbortPath(dc);
                    // If GDI cannot construct the path, redact the stroke bounds.
                    let mut bounds = r;
                    for p in &self.points {
                        bounds.left = bounds.left.min(p.x);
                        bounds.top = bounds.top.min(p.y);
                        bounds.right = bounds.right.max(p.x);
                        bounds.bottom = bounds.bottom.max(p.y);
                    }
                    if brush {
                        InflateRect(&mut bounds, self.width / 2 + 1, self.width / 2 + 1);
                    }
                    fill(dc, bounds, 0);
                } else if let Some(small) = mosaic {
                    SetStretchBltMode(dc, COLORONCOLOR);
                    if StretchBlt(
                        dc, 0, 0, frame.w, frame.h, small.dc, 0, 0, small.w, small.h, SRCCOPY,
                    ) == 0
                    {
                        PatBlt(dc, 0, 0, frame.w, frame.h, BLACKNESS);
                    } else if let Some(pixel) = tint {
                        // Tint only the pixelated result, within the stroke's active clip.
                        let mut clip = RECT::default();
                        if GetClipBox(dc, &mut clip) > 1 {
                            SetPixelV(pixel.dc, 0, 0, self.color);
                            AlphaBlend(
                                dc,
                                clip.left,
                                clip.top,
                                clip.right - clip.left,
                                clip.bottom - clip.top,
                                pixel.dc,
                                0,
                                0,
                                1,
                                1,
                                BLENDFUNCTION {
                                    BlendOp: AC_SRC_OVER as u8,
                                    BlendFlags: 0,
                                    SourceConstantAlpha: 145,
                                    AlphaFormat: 0,
                                },
                            );
                        }
                    }
                } else {
                    PatBlt(dc, 0, 0, frame.w, frame.h, BLACKNESS);
                }
            }
            _ => fill(dc, r, self.color),
        }
        RestoreDC(dc, saved);
        DeleteObject(pen);
        if !font.is_null() {
            DeleteObject(font);
        }
    }
}

fn loupe_rows(p: POINT, color: u32, zh: bool) -> [(&'static str, String); 3] {
    // GetPixel returns COLORREF (BGR), while HEX and RGB are red first.
    let [r, g, b, _] = color.to_le_bytes();
    [
        (if zh { "坐标" } else { "XY" }, format!("{}, {}", p.x, p.y)),
        (
            "HEX",
            if color == CLR_INVALID {
                "—".into()
            } else {
                format!("#{r:02X}{g:02X}{b:02X}")
            },
        ),
        (
            "RGB",
            if color == CLR_INVALID {
                "—".into()
            } else {
                format!("{r}, {g}, {b}")
            },
        ),
    ]
}

#[test]
fn magnifier_formats_one_colorref_in_rgb_order() {
    let p = POINT { x: 112, y: 52 };
    assert_eq!(
        loupe_rows(p, 0xe78223, true),
        [
            ("坐标", "112, 52".into()),
            ("HEX", "#2382E7".into()),
            ("RGB", "35, 130, 231".into())
        ]
    );
    assert_eq!(loupe_rows(p, CLR_INVALID, false)[1].1, "—");
}

struct Editor {
    frame: Bitmap,
    mosaic: std::cell::OnceCell<Option<Bitmap>>,
    windows: Vec<RECT>,
    options: ScreenshotSettings,
    unit: i32,
    zh: bool,
    mouse: POINT,
    selection: Option<RECT>,
    tool: Option<usize>,
    mosaic_box: bool,
    mosaic_color: usize,
    tint: std::cell::OnceCell<Option<Bitmap>>,
    filled: bool,
    color: usize,
    width: usize,
    marks: Vec<Mark>,
    redo: Vec<Mark>,
}
enum Drag {
    New(POINT),
    Move(POINT, RECT),
    Resize(POINT, RECT, i32, i32),
    Draw,
}

impl Editor {
    fn area(&self) -> RECT {
        self.selection
            .or_else(|| {
                self.windows
                    .iter()
                    .copied()
                    .find(|r| contains(*r, self.mouse))
            })
            .unwrap_or(RECT {
                left: 0,
                top: 0,
                right: self.frame.w,
                bottom: self.frame.h,
            })
    }
    fn bar(&self) -> RECT {
        let r = self.area();
        let u = self.unit;
        let h = if self.tool.is_some() { u * 2 } else { u };
        let width = u * TOOLS.len() as i32;
        let left = (r.right - width).clamp(0, (self.frame.w - width).max(0));
        let top = if r.bottom + h + 6 < self.frame.h {
            r.bottom + 6
        } else if r.top > h + 6 {
            r.top - h - 6
        } else {
            r.top + 6
        };
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + h,
        }
    }
    fn shows_widths(&self) -> bool {
        !(self.tool == Some(4) && self.mosaic_box || self.tool == Some(0) && self.filled)
    }
    fn palette_click(&mut self, slot: usize) {
        match slot {
            0..=3 if self.tool == Some(4) => self.mosaic_box = slot >= 2,
            0..=3 if self.tool == Some(0) => self.filled = slot >= 2,
            4..=6 if self.shows_widths() => self.width = slot - 4,
            7..=15 if self.tool == Some(4) => self.mosaic_color = slot - 7,
            8..=15 => self.color = slot - 8,
            _ => return,
        }
        if self.options.remember_style {
            STYLE.store(self.color * 3 + self.width, SeqCst);
            MOSAIC_STYLE.store(self.mosaic_color, SeqCst);
        }
    }
    fn translate(&mut self, r: RECT, x: i32, y: i32) {
        let x = x.clamp(-r.left, self.frame.w - r.right);
        let y = y.clamp(-r.top, self.frame.h - r.bottom);
        self.selection = Some(RECT {
            left: r.left + x,
            right: r.right + x,
            top: r.top + y,
            bottom: r.bottom + y,
        });
    }
    unsafe fn paint_marks(&self, dc: HDC) {
        let r = self.area();
        let saved = SaveDC(dc);
        IntersectClipRect(dc, r.left, r.top, r.right, r.bottom);
        for m in &self.marks {
            if matches!(m.kind, 4 | MOSAIC_BRUSH) {
                self.mosaic.get_or_init(|| {
                    let (w, h) = (self.frame.w, self.frame.h);
                    let small = Bitmap::new((w + 11) / 12, (h + 11) / 12).ok()?;
                    SetStretchBltMode(small.dc, HALFTONE);
                    (StretchBlt(
                        small.dc,
                        0,
                        0,
                        small.w,
                        small.h,
                        self.frame.dc,
                        0,
                        0,
                        w,
                        h,
                        SRCCOPY,
                    ) != 0)
                        .then_some(small)
                });
            }
            let tint = if matches!(m.kind, 4 | MOSAIC_BRUSH) && m.color != CLR_INVALID {
                self.tint.get_or_init(|| Bitmap::new(1, 1).ok()).as_ref()
            } else {
                None
            };
            m.paint(
                dc,
                &self.frame,
                self.mosaic.get().and_then(Option::as_ref),
                tint,
            );
        }
        RestoreDC(dc, saved);
    }
    unsafe fn paint(&self, dc: HDC, dragging: bool) {
        let r = self.area();
        let u = self.unit;
        let (w, h) = (self.frame.w, self.frame.h);
        PatBlt(dc, 0, 0, w, h, BLACKNESS);
        AlphaBlend(
            dc,
            0,
            0,
            w,
            h,
            self.frame.dc,
            0,
            0,
            w,
            h,
            BLENDFUNCTION {
                BlendOp: 0,
                BlendFlags: 0,
                SourceConstantAlpha: 163,
                AlphaFormat: 0,
            },
        );
        BitBlt(
            dc,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            self.frame.dc,
            r.left,
            r.top,
            SRCCOPY,
        );
        self.paint_marks(dc);
        let blue = CreateSolidBrush(0xff8b29);
        FrameRect(dc, &r, blue);
        if self.selection.is_some() && self.tool.is_none() && !dragging {
            let saved = SaveDC(dc);
            let pen = CreatePen(PS_SOLID, 1, 0xff8b29);
            SelectObject(dc, pen);
            SelectObject(dc, GetStockObject(WHITE_BRUSH));
            let radius = (u / 10).max(3);
            let cx = (r.left + r.right) / 2;
            let cy = (r.top + r.bottom) / 2;
            for x in [r.left, cx, r.right] {
                for y in [r.top, cy, r.bottom] {
                    if x != cx || y != cy {
                        Ellipse(dc, x - radius, y - radius, x + radius + 1, y + radius + 1);
                    }
                }
            }
            RestoreDC(dc, saved);
            DeleteObject(pen);
        }
        DeleteObject(blue);
        if self.options.dimensions {
            let x = r.left.min(w - 150);
            let y = (r.top - 26).max(4);
            fill(
                dc,
                RECT {
                    left: x,
                    top: y,
                    right: x + 146,
                    bottom: y + 24,
                },
                0x202020,
            );
            label(
                dc,
                x + 6,
                y + 3,
                &format!("{} × {}", r.right - r.left, r.bottom - r.top),
                0xffffff,
            );
        }
        if self.selection.is_some() && !dragging {
            let bar = self.bar();
            fill(dc, bar, 0xfdfdfd);
            let font = CreateFontW(
                u * 2 / 3,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                0,
                0,
                w!("Segoe UI Symbol"),
            );
            let old = SelectObject(dc, font);
            for (slot, &(i, name)) in TOOLS.iter().enumerate() {
                let x = bar.left + u * slot as i32;
                let box_rect = RECT {
                    left: x,
                    top: bar.top,
                    right: x + u,
                    bottom: bar.top + u,
                };
                let active = self.tool == Some(i);
                let disabled =
                    (i == 8 && self.marks.is_empty()) || (i == 9 && self.redo.is_empty());
                if active || (!disabled && contains(box_rect, self.mouse)) {
                    fill(dc, box_rect, if active { 0xffefe4 } else { 0xeeeeee });
                }
                let ink = if disabled {
                    0xcacaca
                } else if active || i == 12 {
                    0xe27920
                } else {
                    0x303030
                };
                if i == OCR {
                    let small = CreateFontW(
                        -u * 3 / 8,
                        0,
                        0,
                        0,
                        600,
                        0,
                        0,
                        0,
                        1,
                        0,
                        0,
                        0,
                        0,
                        w!("Segoe UI"),
                    );
                    let previous = SelectObject(dc, small);
                    SetTextAlign(dc, TA_CENTER);
                    label(dc, x + u / 2, bar.top + u / 4, name, ink);
                    SetTextAlign(dc, TA_LEFT);
                    SelectObject(dc, previous);
                    DeleteObject(small);
                } else {
                    label(dc, x + u / 5, bar.top + u / 6, name, ink);
                }
            }
            SelectObject(dc, old);
            DeleteObject(font);
            if self.tool.is_some() {
                let mosaic = self.tool == Some(4);
                let saved = SaveDC(dc);
                let at = |n: i32| bar.left + (bar.right - bar.left) * n / 32;
                let y = bar.top + u + u / 2;
                if mosaic || self.tool == Some(0) {
                    let modes = if !mosaic {
                        ["□", "■"]
                    } else if self.zh {
                        ["画笔", "框选"]
                    } else {
                        ["Brush", "Box"]
                    };
                    for (i, mode) in modes.iter().enumerate() {
                        let x = at(4 * i as i32 + 2);
                        let selected =
                            (if mosaic { self.mosaic_box } else { self.filled }) == (i == 1);
                        SetTextAlign(dc, TA_CENTER);
                        label(
                            dc,
                            x,
                            y - 8,
                            mode,
                            if selected { 0xe27920 } else { 0x303030 },
                        );
                    }
                }
                SelectObject(dc, GetStockObject(DC_BRUSH));
                SelectObject(dc, GetStockObject(DC_PEN));
                for i in 4..16 {
                    if i < 7 && !self.shows_widths() || i == 7 && !mosaic {
                        continue;
                    }
                    let x = at(i * 2 + 1);
                    let selected = if i < 7 {
                        i as usize == 4 + self.width
                    } else if mosaic {
                        i as usize == 7 + self.mosaic_color
                    } else {
                        i as usize == 8 + self.color
                    };
                    if selected {
                        let r = u / 3;
                        SetDCBrushColor(dc, 0xffffff);
                        SetDCPenColor(dc, 0xe27920);
                        Ellipse(dc, x - r, y - r, x + r + 1, y + r + 1);
                    }
                    if i == 7 {
                        SetTextAlign(dc, TA_CENTER);
                        label(dc, x, y - 8, "▦", 0x303030);
                        continue;
                    }
                    let radius = if i < 7 { (i - 3) * u / 18 } else { u / 4 };
                    let color = if i < 7 {
                        0x303030
                    } else {
                        COLORS[i as usize - 8]
                    };
                    SetDCPenColor(dc, if color == 0xffffff { 0xcccccc } else { color });
                    SetDCBrushColor(dc, color);
                    Ellipse(dc, x - radius, y - radius, x + radius + 1, y + radius + 1);
                }
                RestoreDC(dc, saved);
            }
        } else if self.options.magnifier {
            self.paint_loupe(dc, self.can_copy_color(dragging));
        }
    }
    fn can_copy_color(&self, dragging: bool) -> bool {
        self.options.magnifier && self.selection.is_none() && !dragging
    }
    unsafe fn paint_loupe(&self, dc: HDC, show_keys: bool) {
        let p = self.mouse;
        let size = |v: i32| (v * self.unit + 16) / 32;
        let (width, height, gap) = (size(178), size(if show_keys { 226 } else { 202 }), size(20));
        let position = |at: i32, limit: i32, span: i32| {
            let pos = if at + gap + span + 4 <= limit {
                at + gap
            } else {
                at - gap - span
            };
            pos.clamp(4, (limit - span - 4).max(4))
        };
        let x = position(p.x, self.frame.w, width);
        let y = position(p.y, self.frame.h, height);
        let saved = SaveDC(dc);
        let clip = CreateRoundRectRgn(x, y, x + width + 1, y + height + 1, size(24), size(24));
        ExtSelectClipRgn(dc, clip, RGN_AND);
        DeleteObject(clip);
        fill(
            dc,
            RECT {
                left: x,
                top: y,
                right: x + width,
                bottom: y + height,
            },
            0x303030,
        );
        let zoom = SaveDC(dc);
        let clip = CreateRoundRectRgn(
            x + 1,
            y + 1,
            x + width,
            y + size(117) + 1,
            size(22),
            size(22),
        );
        ExtSelectClipRgn(dc, clip, RGN_AND);
        DeleteObject(clip);
        let (cx, cy) = (x + width / 2, y + size(59));
        let step = size(4);
        SetStretchBltMode(dc, COLORONCOLOR);
        StretchBlt(
            dc,
            cx - 45 * step / 2,
            cy - 29 * step / 2,
            45 * step,
            29 * step,
            self.frame.dc,
            p.x - 22,
            p.y - 14,
            45,
            29,
            SRCCOPY,
        );
        let line = size(1).max(1);
        fill(
            dc,
            RECT {
                left: cx - line / 2,
                top: y,
                right: cx - line / 2 + line,
                bottom: y + size(118),
            },
            0xff882e,
        );
        fill(
            dc,
            RECT {
                left: x,
                top: cy - line / 2,
                right: x + width,
                bottom: cy - line / 2 + line,
            },
            0xff882e,
        );
        RestoreDC(dc, zoom);
        let font = CreateFontW(
            -size(15),
            0,
            0,
            0,
            FW_MEDIUM as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            ANTIALIASED_QUALITY as u32,
            0,
            w!("Segoe UI"),
        );
        SelectObject(dc, font);
        let color = GetPixel(self.frame.dc, p.x, p.y);
        let rows = loupe_rows(p, color, self.zh);
        for (i, (key, value)) in rows.iter().enumerate() {
            let top = y + size(126 + 24 * i as i32);
            SetTextAlign(dc, TA_LEFT);
            label(dc, x + size(11), top, key, 0xffffff);
            SetTextAlign(dc, TA_RIGHT);
            label(dc, x + width - size(11), top, value, 0xffffff);
        }
        if show_keys {
            let hint = if self.zh {
                "H 复制 HEX   R 复制 RGB"
            } else {
                "H Copy HEX   R Copy RGB"
            };
            SetTextAlign(dc, TA_CENTER);
            label(dc, cx, y + size(199), hint, 0xd9d9d9);
        }
        RestoreDC(dc, saved);
        DeleteObject(font);
    }
    fn press(&mut self) -> Drag {
        let p = self.mouse;
        let r = self.area();
        if self.selection.is_none() {
            return Drag::New(p);
        }
        if let Some(kind) = self.tool {
            if contains(r, p) {
                self.redo.clear();
                let brush = kind == 4 && !self.mosaic_box;
                self.marks.push(Mark {
                    kind: if brush {
                        MOSAIC_BRUSH
                    } else if kind == 0 && self.filled {
                        SOLID
                    } else {
                        kind
                    },
                    points: vec![p, p],
                    width: if brush {
                        (16 + 12 * self.width as i32) * self.unit / 32
                    } else {
                        (1 + 2 * self.width) as i32
                    },
                    color: if kind == 4 {
                        if self.mosaic_color == 0 {
                            CLR_INVALID
                        } else {
                            COLORS[self.mosaic_color - 1]
                        }
                    } else {
                        COLORS[self.color]
                    },
                    text: if kind == 6 {
                        (self.marks.iter().filter(|m| m.kind == 6).count() + 1)
                            .to_string()
                            .encode_utf16()
                            .collect()
                    } else {
                        vec![]
                    },
                });
                return Drag::Draw;
            }
        }
        let edge = |p: i32, lo: i32, hi: i32| {
            if (p - lo).abs() < 6 {
                -1
            } else if (p - hi).abs() < 6 {
                1
            } else {
                0
            }
        };
        let (x, y) = (edge(p.x, r.left, r.right), edge(p.y, r.top, r.bottom));
        if x != 0 || y != 0 {
            Drag::Resize(p, r, x, y)
        } else if contains(r, p) {
            Drag::Move(p, r)
        } else {
            Drag::New(p)
        }
    }
    fn motion(&mut self, drag: &Drag) {
        let p = self.mouse;
        match *drag {
            Drag::New(a) => {
                let r = between(a, p);
                if r.left < r.right && r.top < r.bottom {
                    self.selection = Some(r);
                }
            }
            Drag::Move(a, r) => self.translate(r, p.x - a.x, p.y - a.y),
            Drag::Resize(a, mut r, x, y) => {
                if x == -1 {
                    r.left = (r.left + p.x - a.x).clamp(0, r.right - 1);
                }
                if x == 1 {
                    r.right = (r.right + p.x - a.x).clamp(r.left + 1, self.frame.w);
                }
                if y == -1 {
                    r.top = (r.top + p.y - a.y).clamp(0, r.bottom - 1);
                }
                if y == 1 {
                    r.bottom = (r.bottom + p.y - a.y).clamp(r.top + 1, self.frame.h);
                }
                self.selection = Some(r);
            }
            Drag::Draw => {
                if let Some(m) = self.marks.last_mut() {
                    if matches!(m.kind, 3 | MOSAIC_BRUSH) {
                        m.points.push(p);
                    } else {
                        m.points[1] = p;
                    }
                }
            }
        }
    }
    fn action(&mut self, n: usize) -> Option<usize> {
        match n {
            0..=6 => self.tool = if self.tool == Some(n) { None } else { Some(n) },
            8 => {
                if let Some(m) = self.marks.pop() {
                    self.redo.push(m)
                }
            }
            9 => {
                if let Some(m) = self.redo.pop() {
                    self.marks.push(m)
                }
            }
            7 | 10..=12 | OCR | TRANSLATE => return Some(n),
            _ => {}
        }
        None
    }
    unsafe fn input(&mut self, h: HWND) -> usize {
        let mut drag = None;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 && IsWindow(h) != 0 {
            match msg.message {
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let dc = BeginPaint(h, &mut ps);
                    self.paint(dc, drag.is_some());
                    EndPaint(h, &ps);
                    continue;
                }
                WM_CLOSE => break,
                WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    let old = self.mouse;
                    self.mouse = POINT {
                        x: (msg.lParam as i16 as i32).clamp(0, self.frame.w - 1),
                        y: ((msg.lParam >> 16) as i16 as i32).clamp(0, self.frame.h - 1),
                    };
                    match msg.message {
                        WM_LBUTTONDOWN => {
                            let bar = self.bar();
                            if self.selection.is_some() && contains(bar, self.mouse) {
                                let n = ((self.mouse.x - bar.left) / self.unit) as usize;
                                if self.mouse.y >= bar.top + self.unit {
                                    self.palette_click(
                                        ((self.mouse.x - bar.left) * 16 / (bar.right - bar.left))
                                            as usize,
                                    );
                                } else if let Some(action) = self.action(TOOLS[n].0) {
                                    return action;
                                }
                            } else {
                                SetCapture(h);
                                drag = Some(self.press());
                            }
                        }
                        WM_LBUTTONUP => {
                            if let Some(d) = drag.take() {
                                ReleaseCapture();
                                self.motion(&d);
                                self.selection = Some(self.area());
                            }
                        }
                        WM_LBUTTONDBLCLK if self.selection.is_some() => return 12,
                        _ => {
                            if let Some(d) = &drag {
                                self.motion(d);
                            } else if self.selection.is_some() {
                                let bar = self.bar();
                                if !contains(bar, self.mouse) && !contains(bar, old) {
                                    continue;
                                }
                                InvalidateRect(h, &bar, 0);
                                continue;
                            }
                        }
                    }
                }
                WM_RBUTTONDOWN => {
                    if self.tool.take().is_none() {
                        if self.marks.is_empty() {
                            if self.selection.take().is_none() {
                                break;
                            }
                            self.redo.clear();
                        } else {
                            self.action(8);
                        }
                    }
                }
                WM_KEYDOWN => {
                    let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                    match msg.wParam as u16 {
                        VK_ESCAPE => break,
                        VK_RETURN => return 12,
                        VK_S if ctrl => return 10,
                        VK_C if ctrl => return 12,
                        VK_O | VK_T
                            if !ctrl
                                && drag.is_none()
                                && self.selection.is_some()
                                && self.tool != Some(5)
                                && GetKeyState(VK_MENU as i32) >= 0 =>
                        {
                            return if msg.wParam as u16 == VK_O {
                                OCR
                            } else {
                                TRANSLATE
                            };
                        }
                        VK_H | VK_R
                            if self.can_copy_color(drag.is_some())
                                && !ctrl
                                && GetKeyState(VK_MENU as i32) >= 0 =>
                        {
                            return if msg.wParam as u16 == VK_H {
                                COPY_HEX
                            } else {
                                COPY_RGB
                            };
                        }
                        VK_T if ctrl => return 7,
                        VK_Z if ctrl => {
                            self.action(if GetKeyState(VK_SHIFT as i32) < 0 {
                                9
                            } else {
                                8
                            });
                        }
                        VK_LEFT => self.translate(self.area(), -1, 0),
                        VK_RIGHT => self.translate(self.area(), 1, 0),
                        VK_UP => self.translate(self.area(), 0, -1),
                        VK_DOWN => self.translate(self.area(), 0, 1),
                        _ => {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                            continue;
                        }
                    }
                }
                WM_CHAR => {
                    if let Some(m) = self
                        .marks
                        .last_mut()
                        .filter(|m| m.kind == 5 && self.tool == Some(5))
                    {
                        if msg.wParam == 8 {
                            m.text.pop();
                        } else if msg.wParam >= 32 {
                            m.text.push(msg.wParam as u16);
                        }
                    }
                }
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    continue;
                }
            }
            InvalidateRect(h, null(), 0);
        }
        11
    }
}

unsafe fn capture(
    options: ScreenshotSettings,
    token: usize,
) -> Result<Option<(Bitmap, RECT)>, String> {
    SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let mut p = POINT::default();
    GetCursorPos(&mut p);
    let display = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(display, &mut info) == 0 {
        return Err("Cannot locate monitor".into());
    }
    let bounds = info.rcMonitor;
    let (x, y) = (bounds.left, bounds.top);
    let (w, h) = (bounds.right - x, bounds.bottom - y);
    let frame = Bitmap::new(w, h)?;
    let desktop = GetDC(null_mut());
    let ok = BitBlt(frame.dc, 0, 0, w, h, desktop, x, y, SRCCOPY | CAPTUREBLT);
    ReleaseDC(null_mut(), desktop);
    if ok == 0 {
        return Err("Cannot capture display".into());
    }
    if options.cursor {
        let mut c = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        let mut icon = ICONINFO::default();
        if GetCursorInfo(&mut c) != 0
            && c.flags == CURSOR_SHOWING
            && GetIconInfo(c.hCursor, &mut icon) != 0
        {
            DrawIconEx(
                frame.dc,
                c.ptScreenPos.x - x - icon.xHotspot as i32,
                c.ptScreenPos.y - y - icon.yHotspot as i32,
                c.hCursor,
                0,
                0,
                0,
                null_mut(),
                DI_NORMAL,
            );
            DeleteObject(icon.hbmMask);
            DeleteObject(icon.hbmColor);
        }
    }
    let mut windows: Vec<RECT> = vec![];
    if options.smart_window {
        unsafe extern "system" fn collect(win: HWND, data: LPARAM) -> i32 {
            let list = &mut *(data as *mut Vec<RECT>);
            let mut r = RECT::default();
            if IsWindowVisible(win) != 0 && IsIconic(win) == 0 && GetWindowRect(win, &mut r) != 0 {
                list.push(r);
            }
            1
        }
        EnumWindows(Some(collect), (&mut windows as *mut Vec<RECT>) as isize);
        windows.retain_mut(|r| {
            r.left = (r.left - x).max(0);
            r.top = (r.top - y).max(0);
            r.right = (r.right - x).min(w);
            r.bottom = (r.bottom - y).min(h);
            r.right - r.left > 12 && r.bottom - r.top > 12
        });
    }
    let window = Window::new(bounds, token)?;
    let style = if options.remember_style {
        STYLE.load(SeqCst)
    } else {
        1
    };
    let mut editor = Editor {
        frame,
        mosaic: Default::default(),
        windows,
        mouse: POINT {
            x: p.x - x,
            y: p.y - y,
        },
        selection: None,
        zh: crate::is_chinese_locale_pub(),
        unit: ((GetDpiForWindow(window.0) as i32 / 3).max(28)).min((w / TOOLS.len() as i32).max(1)),
        tool: None,
        mosaic_box: false,
        mosaic_color: if options.remember_style {
            MOSAIC_STYLE.load(SeqCst)
        } else {
            0
        },
        tint: Default::default(),
        filled: false,
        options,
        color: style / 3,
        width: style % 3,
        marks: vec![],
        redo: vec![],
    };
    let (action, destination) = loop {
        let action = editor.input(window.0);
        if action != 10 || GENERATION.load(SeqCst) != token {
            break (action, None);
        }
        ShowWindow(window.0, SW_HIDE);
        let path = choose_save_path(window.0, &editor.options)?;
        if path.is_some() || GENERATION.load(SeqCst) != token {
            break (action, path);
        }
        ShowWindow(window.0, SW_SHOW);
        SetFocus(window.0);
        InvalidateRect(window.0, null(), 0);
    };
    if action == 11 || GENERATION.load(SeqCst) != token {
        return Ok(None);
    }
    if matches!(action, COPY_HEX | COPY_RGB) {
        let p = editor.mouse;
        let color = GetPixel(editor.frame.dc, p.x, p.y);
        if color == CLR_INVALID {
            return Err(if editor.zh {
                "无法读取颜色"
            } else {
                "Cannot sample color"
            }
            .into());
        }
        let rows = loupe_rows(p, color, editor.zh);
        let value = &rows[if action == COPY_HEX { 1 } else { 2 }].1;
        arboard::Clipboard::new()
            .and_then(|mut board| board.set_text(value.as_str()))
            .map_err(|error| error.to_string())?;
        return Ok(None);
    }
    let mut r = editor.area();
    let mut image = Bitmap::new(r.right - r.left, r.bottom - r.top)?;
    if BitBlt(
        image.dc,
        0,
        0,
        image.w,
        image.h,
        editor.frame.dc,
        r.left,
        r.top,
        SRCCOPY,
    ) == 0
    {
        return Err("Cannot crop screenshot".into());
    }
    SetViewportOrgEx(image.dc, -r.left, -r.top, null_mut());
    editor.paint_marks(image.dc);
    SetViewportOrgEx(image.dc, 0, 0, null_mut());
    drop(window);
    drop(editor.frame);
    if action == 7 {
        OffsetRect(&mut r, x, y);
        return Ok(Some((image, r)));
    }
    if matches!(action, OCR | TRANSLATE) {
        let mut png = std::io::Cursor::new(Vec::new());
        let (width, height) = (image.w as u32, image.h as u32);
        encode(
            &mut png,
            image.rgba(),
            width,
            height,
            image::ImageFormat::Png,
        )
        .map_err(|e| e.to_string())?;
        super::super::text::open(png.into_inner(), action == TRANSLATE)?;
    } else {
        image.export(&editor.options, destination.as_deref())?;
    }
    Ok(None)
}

#[cfg(test)]
fn test_editor() -> Editor {
    Editor {
        frame: unsafe { Bitmap::new(200, 200).unwrap() },
        mosaic: Default::default(),
        windows: vec![],
        options: ScreenshotSettings::default(),
        zh: true,
        unit: 28,
        mouse: POINT { x: 10, y: 10 },
        selection: Some(RECT {
            left: 0,
            top: 0,
            right: 180,
            bottom: 180,
        }),
        tool: Some(4),
        mosaic_box: false,
        mosaic_color: 0,
        tint: Default::default(),
        filled: false,
        color: 0,
        width: 1,
        marks: vec![],
        redo: vec![],
    }
}

#[test]
fn mosaic_starts_untinted_and_numbers_follow_undo() {
    let mut editor = test_editor();
    editor.press();
    assert_eq!(editor.marks[0].color, CLR_INVALID);
    editor.action(6);
    editor.press();
    editor.press();
    editor.action(8);
    editor.press();
    assert_eq!(editor.marks[1].text, vec![b'1' as u16]);
    assert_eq!(editor.marks[2].text, vec![b'2' as u16]);
}

#[test]
fn tinted_mosaic_does_not_recolor_other_marks() {
    let mut editor = test_editor();
    editor.palette_click(12);
    editor.press();
    editor.palette_click(3);
    editor.press();
    editor.palette_click(7);
    editor.press();
    editor.action(0);
    editor.palette_click(3);
    editor.press();
    assert_eq!(editor.marks[0].kind, MOSAIC_BRUSH);
    assert_eq!(editor.marks[0].color, COLORS[4]);
    assert_eq!(editor.marks[1].kind, 4);
    assert_eq!(editor.marks[1].color, COLORS[4]);
    assert_eq!(editor.marks[2].color, CLR_INVALID);
    assert_eq!(editor.marks[3].kind, SOLID);
    assert_eq!(editor.marks[3].color, COLORS[0]);
}

#[test]
fn mosaic_keeps_the_turn_in_a_brush_stroke() {
    let mut editor = test_editor();
    let drag = editor.press();
    editor.mouse.x = 100;
    editor.motion(&drag);
    editor.mouse.y = 100;
    editor.motion(&drag);
    assert!(editor.marks[0]
        .points
        .iter()
        .any(|p| p.x == 100 && p.y == 10));
    editor.action(8);
    assert!(editor.marks.is_empty());
}
