#![cfg(windows)]

use crate::ui::draw as ui_draw;
use crate::ui::font::{WEIGHT_BOLD, WEIGHT_NORMAL};
use crate::ui::popup;
use crate::ui::theme::{
    ACCENT as COL_ACCENT, BG as COL_BG, HOVER as COL_HOVER, LINE as COL_LINE, MAIN as COL_MAIN,
    RADIUS, SUB as COL_SUB,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, DrawTextW, SelectObject, SetBkMode, SetTextColor, DT_CENTER, DT_SINGLELINE,
    DT_VCENTER, DT_WORDBREAK, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, DestroyWindow, FlashWindow, GetClientRect, PostQuitMessage,
    SetForegroundWindow, ShowWindow, WS_EX_LAYERED, WS_EX_TOPMOST,
};

const CLASS: &str = "HiShareNotice";

const CARD_W: i32 = 380;
const CARD_H: i32 = 208;
const BTN_H: i32 = 50;

// Three-button layout constants
const CARD_H_3BTN: i32 = 230;
const BTN_H_3BTN: i32 = 44;

const WM_PAINT: u32 = 0x000F;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_CLOSE: u32 = 0x0010;
const WM_DESTROY: u32 = 0x0002;
const WM_KEYDOWN: u32 = 0x0100;
const WM_GETDLGCODE: u32 = 0x0087;
const SW_SHOW: i32 = 5;
const VK_RETURN: usize = 0x0D;
const VK_ESCAPE: usize = 0x1B;
const DLGC_WANTALLKEYS: isize = 0x0004;

// Return values: 0 = OK/dismissed, 1 = open file, 2 = open folder
static CLICKED: AtomicI32 = AtomicI32::new(0);
static HOVER: AtomicI32 = AtomicI32::new(0);
static CARD_DPI: AtomicI32 = AtomicI32::new(96);
static TITLE: Mutex<String> = Mutex::new(String::new());
static BODY: Mutex<String> = Mutex::new(String::new());
static CANVAS: std::sync::OnceLock<Mutex<Option<crate::layered::Canvas>>> =
    std::sync::OnceLock::new();
static WIN_POS: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];
static FONT_TITLE: AtomicIsize = AtomicIsize::new(0);
static FONT_BODY: AtomicIsize = AtomicIsize::new(0);
static FONT_BTN: AtomicIsize = AtomicIsize::new(0);

// Whether we are in three-button mode (file receive notice)
static THREE_BTN: AtomicI32 = AtomicI32::new(0);
// Saved file paths for the open-file / open-folder actions
static SAVED_PATHS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

static SHOW_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Simple one-button notice. Returns true when user clicked OK.
pub fn show(title: &str, body: &str) -> bool {
    show_inner(title, body, &[]) == 0
}

/// Notice with "Open File" / "Open Folder" / "OK" buttons for received files.
/// Opens the first saved file or its parent folder when the user clicks.
pub fn show_receive(title: &str, body: &str, paths: &[PathBuf]) {
    let result = show_inner(title, body, paths);
    match result {
        1 => {
            // Open first file
            if let Some(path) = paths.first() {
                open_path(path);
            }
        }
        2 => {
            // Open containing folder
            if let Some(path) = paths.first() {
                let folder = path.parent().unwrap_or(path);
                open_path(folder);
            }
        }
        _ => {}
    }
}

fn open_path(path: &std::path::Path) {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            wide_literal("open").as_ptr(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1, // SW_SHOWNORMAL
        );
    }
}

fn wide_literal(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn show_inner(title: &str, body: &str, paths: &[PathBuf]) -> i32 {
    let _guard = match SHOW_LOCK.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::WouldBlock) => return 0,
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
    };

    let three_btn = !paths.is_empty();
    let card_h = if three_btn { CARD_H_3BTN } else { CARD_H };

    crate::tray::enable_dpi_awareness();
    popup::register_class(CLASS, Some(wndproc), 0);
    let Some(win) = popup::create_layered(
        CLASS,
        "HiShare",
        (CARD_W, card_h),
        WS_EX_TOPMOST | WS_EX_LAYERED,
        popup::Placement::Centered,
    ) else {
        return 0;
    };

    CARD_DPI.store(win.dpi, Ordering::SeqCst);
    if let Ok(mut s) = TITLE.lock() {
        *s = title.to_string();
    }
    if let Ok(mut s) = BODY.lock() {
        *s = body.to_string();
    }
    if let Ok(mut v) = SAVED_PATHS.lock() {
        *v = paths.to_vec();
    }
    THREE_BTN.store(if three_btn { 1 } else { 0 }, Ordering::SeqCst);
    CLICKED.store(0, Ordering::SeqCst);
    HOVER.store(-1, Ordering::SeqCst);

    WIN_POS[0].store(win.x, Ordering::SeqCst);
    WIN_POS[1].store(win.y, Ordering::SeqCst);
    crate::layered::install_canvas(&CANVAS, unsafe {
        crate::layered::Canvas::new(win.w, win.h)
    });

    let (f_title, f_body, f_btn) = unsafe {
        let mk =
            |h: i32, weight: i32| crate::ui::font::ui(crate::ui::theme::px(h, win.dpi), weight);
        (
            mk(17, WEIGHT_BOLD),
            mk(14, WEIGHT_NORMAL),
            mk(15, WEIGHT_BOLD),
        )
    };
    FONT_TITLE.store(f_title as isize, Ordering::SeqCst);
    FONT_BODY.store(f_body as isize, Ordering::SeqCst);
    FONT_BTN.store(f_btn as isize, Ordering::SeqCst);

    unsafe {
        paint(win.hwnd);
        ShowWindow(win.hwnd, SW_SHOW);
        SetForegroundWindow(win.hwnd);
        BringWindowToTop(win.hwnd);
        FlashWindow(win.hwnd, 1);
    }

    popup::run_message_loop();

    for f in [f_title, f_body, f_btn] {
        if !f.is_null() {
            unsafe { DeleteObject(f as _) };
        }
    }
    CLICKED.load(Ordering::SeqCst)
}

unsafe fn paint(hwnd: HWND) {
    let Some((hdc, w, h)) = crate::layered::canvas_info(CANVAS.get()) else {
        return;
    };
    let dpi = CARD_DPI.load(Ordering::SeqCst).max(96);
    let px = |v: i32| v * dpi / 96;
    let three_btn = THREE_BTN.load(Ordering::SeqCst) != 0;
    let hover = HOVER.load(Ordering::SeqCst);

    ui_draw::fill(hdc, 0, 0, w, h, COL_BG);
    SetBkMode(hdc, TRANSPARENT as i32);

    // Title
    let title = TITLE.lock().map(|s| s.clone()).unwrap_or_default();
    SelectObject(hdc, FONT_TITLE.load(Ordering::SeqCst) as _);
    SetTextColor(hdc, COL_MAIN);
    let mut r0 = RECT {
        left: px(24),
        top: px(22),
        right: w - px(24),
        bottom: px(50),
    };
    let u0: Vec<u16> = title.encode_utf16().collect();
    DrawTextW(
        hdc,
        u0.as_ptr(),
        u0.len() as i32,
        &mut r0,
        DT_CENTER | DT_SINGLELINE | DT_VCENTER,
    );

    // Body text
    let body = BODY.lock().map(|s| s.clone()).unwrap_or_default();
    SelectObject(hdc, FONT_BODY.load(Ordering::SeqCst) as _);
    SetTextColor(hdc, COL_SUB);
    let btn_area_top = if three_btn {
        h - px(BTN_H_3BTN) * 3
    } else {
        h - px(BTN_H)
    };
    let mut r1 = RECT {
        left: px(28),
        top: px(56),
        right: w - px(28),
        bottom: btn_area_top - px(8),
    };
    let u1: Vec<u16> = body.encode_utf16().collect();
    DrawTextW(
        hdc,
        u1.as_ptr(),
        u1.len() as i32,
        &mut r1,
        DT_CENTER | DT_WORDBREAK,
    );

    if three_btn {
        // Three-button layout: "打开文件" / "打开文件夹" / "好"
        // button 0 = open file (top), button 1 = open folder (mid), button 2 = ok (bottom)
        let btn_h = px(BTN_H_3BTN);
        for btn_idx in 0i32..3 {
            let y_top = h - btn_h * (3 - btn_idx);
            let y_bot = y_top + btn_h;
            ui_draw::hline(hdc, 0, w, y_top, COL_LINE);
            if hover == btn_idx {
                ui_draw::fill(hdc, 0, y_top + 1, w, y_bot, COL_HOVER);
            }
        }
        SelectObject(hdc, FONT_BTN.load(Ordering::SeqCst) as _);
        let labels = ["打开文件", "打开文件夹", "好"];
        let colors = [COL_ACCENT, COL_ACCENT, COL_ACCENT];
        let btn_h = px(BTN_H_3BTN);
        for (btn_idx, (label, color)) in labels.iter().zip(colors.iter()).enumerate() {
            let y_top = h - btn_h * (3 - btn_idx as i32);
            let y_bot = y_top + btn_h;
            SetTextColor(hdc, *color);
            let mut r = RECT {
                left: 0,
                top: y_top + 1,
                right: w,
                bottom: y_bot,
            };
            let u: Vec<u16> = label.encode_utf16().collect();
            DrawTextW(
                hdc,
                u.as_ptr(),
                u.len() as i32,
                &mut r,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
        }
    } else {
        // Single "好" button
        let btn_top = h - px(BTN_H);
        ui_draw::hline(hdc, 0, w, btn_top, COL_LINE);
        if hover == 0 {
            ui_draw::fill(hdc, 0, btn_top + 1, w, h, COL_HOVER);
        }
        SelectObject(hdc, FONT_BTN.load(Ordering::SeqCst) as _);
        SetTextColor(hdc, COL_ACCENT);
        let mut r2 = RECT {
            left: 0,
            top: btn_top + 1,
            right: w,
            bottom: h,
        };
        let u2: Vec<u16> = "好".encode_utf16().collect();
        DrawTextW(
            hdc,
            u2.as_ptr(),
            u2.len() as i32,
            &mut r2,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );
    }

    let radius = RADIUS * dpi / 96;
    crate::layered::commit_canvas(
        &CANVAS,
        hwnd,
        WIN_POS[0].load(Ordering::SeqCst),
        WIN_POS[1].load(Ordering::SeqCst),
        radius,
        255,
    );
}

/// Returns which button (0..2) the y coordinate falls in, or -1 if none.
fn hit_button(y: i32, h: i32, dpi: i32, three_btn: bool) -> i32 {
    let px = |v: i32| v * dpi / 96;
    if three_btn {
        let btn_h = px(BTN_H_3BTN);
        for btn_idx in 0i32..3 {
            let y_top = h - btn_h * (3 - btn_idx);
            if y >= y_top {
                return btn_idx;
            }
        }
    } else {
        let btn_top = h - px(BTN_H);
        if y >= btn_top {
            return 0;
        }
    }
    -1
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_MOUSEMOVE => {
            let y = ((lparam >> 16) & 0xFFFF) as i32;
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            let dpi = CARD_DPI.load(Ordering::SeqCst).max(96);
            let three_btn = THREE_BTN.load(Ordering::SeqCst) != 0;
            let over = hit_button(y, rc.bottom, dpi, three_btn);
            if HOVER.swap(over, Ordering::SeqCst) != over {
                paint(hwnd);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let y = ((lparam >> 16) & 0xFFFF) as i32;
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            let dpi = CARD_DPI.load(Ordering::SeqCst).max(96);
            let three_btn = THREE_BTN.load(Ordering::SeqCst) != 0;
            let btn = hit_button(y, rc.bottom, dpi, three_btn);
            if btn >= 0 {
                // Map button index to return value:
                //   three-btn: 0=open file, 1=open folder, 2=ok(0)
                //   one-btn:   0=ok(0)
                let result = if three_btn {
                    match btn {
                        0 => 1, // open file
                        1 => 2, // open folder
                        _ => 0, // ok
                    }
                } else {
                    0
                };
                CLICKED.store(result, Ordering::SeqCst);
                DestroyWindow(hwnd);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_CLOSE => {
            CLICKED.store(0, Ordering::SeqCst);
            DestroyWindow(hwnd);
            0
        }
        WM_KEYDOWN => {
            if wparam == VK_RETURN || wparam == VK_ESCAPE || wparam == 32 {
                CLICKED.store(0, Ordering::SeqCst);
                DestroyWindow(hwnd);
            }
            0
        }
        WM_GETDLGCODE => DLGC_WANTALLKEYS,
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
