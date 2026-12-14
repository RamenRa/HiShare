#![cfg(windows)]

use std::sync::atomic::{
    AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, AtomicU8, Ordering,
};
use std::sync::Mutex;

use crate::layered::Canvas;
use crate::peers::TransState;
use crate::ui::draw as ui_draw;
use crate::ui::text::truncate;
use crate::ui::theme::{
    ACCENT as COL_ACCENT, ASK as COL_ASK, BG as COL_BG, BORDER as COL_BORDER, BTN_BG as COL_BTN_BG,
    BTN_HOVER_BG as COL_BTN_HOVER_BG, BTN_TEXT as COL_BTN_TEXT, ERROR as COL_ERROR,
    FILE_BODY as COL_FILE_BODY, FILE_LINE as COL_FILE_LINE, HINT as COL_HINT,
    ICON_BG as COL_ICON_BG, LINE as COL_TRACK, MAIN as COL_MAIN, MEDIA as COL_MEDIA,
    SUB as COL_SUB,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse, EndPaint,
    ExtCreatePen, FillRect, GetStockObject, InvalidateRect, Polygon, Polyline, ScreenToClient,
    SelectObject, SetBkMode, SetTextColor, UpdateWindow, DT_CENTER, DT_LEFT, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, FW_BOLD, FW_NORMAL, HDC, LOGBRUSH, NULL_BRUSH, PAINTSTRUCT,
    PS_GEOMETRIC, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetDesktopWindow, GetMessageW, KillTimer, PostQuitMessage, SetTimer, SetWindowPos, ShowWindow,
    TranslateMessage, MSG, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const CARD_W: i32 = 344;
const CARD_H: i32 = 108;
const RING_CX: i32 = 54;
const RING_CY: i32 = 54;
const RING_R: i32 = 32;
const RING_W: i32 = 7;

const DEVID_OFFSET_Y: i32 = 90;
const DEVID_GAP_Y: i32 = 8;
const DEVID_CARD_H: i32 = CARD_H;
const DEVID_CARD_EXTRA_H: i32 = 50;

const BTN_W: i32 = 58;
const BTN_H: i32 = 24;
const BTN_RIGHT: i32 = 14;
const BTN_BOTTOM: i32 = 13;

const WM_PAINT: u32 = 0x000F;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_CAPTURECHANGED: u32 = 0x0215;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_DROPFILES: u32 = 0x0233;
const WM_TIMER: u32 = 0x0113;
const WM_DPICHANGED: u32 = 0x02E0;
const WM_DESTROY: u32 = 0x0002;
const SW_SHOWNOACTIVATE: i32 = 4;
const SW_HIDE: i32 = 0;
const TIMER_ID: usize = 1;
const PEER_EXPIRY_TIMER_ID: usize = 3;

const ANIM_TIMER: usize = 2;

const CLASS: &str = "HiShareCard";

const ANIM_MS: u32 = 300;

const ANIM_IN_PART: f32 = 0.35;

const RESTORE_HOLD_MS: u32 = 2000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Phase {
    Hidden = 0,

    Active = 1,

    Done = 2,

    Waiting = 3,

    Failed = 4,
}

impl Phase {
    fn code(self) -> u8 {
        self as u8
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn from_code(v: u8) -> Phase {
        match v {
            1 => Phase::Active,
            2 => Phase::Done,
            3 => Phase::Waiting,
            4 => Phase::Failed,
            _ => Phase::Hidden,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Panel {
    Progress = 0,

    Drop = 1,
}

pub type View = (String, u64, u64, u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum After {
    DropPanel,

    Hidden,
}

fn after_done(back: Option<Restore>) -> After {
    match back {
        Some(r) if r.pinned => After::DropPanel,

        _ => After::Hidden,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Restore {
    panel: Panel,
    pinned: bool,
}

struct Model {
    phase: Phase,
    panel: Panel,

    pinned: bool,

    restore: Option<Restore>,
    pct: u32,
    received: u64,
    total: u64,

    speed_kb: u32,
    name: String,

    media: bool,

    outgoing: bool,
    preparing: bool,
    canceled: bool,
    hover_cancel: bool,
    views: Vec<View>,
    carousel_at: u32,
    carousel_ix: u32,
    view_dirty: bool,
    done_at: u32,
}

impl Model {
    const fn new() -> Self {
        Self {
            phase: Phase::Hidden,
            panel: Panel::Progress,
            pinned: false,
            restore: None,
            pct: 0,
            received: 0,
            total: 0,
            speed_kb: 0,
            name: String::new(),
            media: false,
            outgoing: false,
            preparing: false,
            canceled: false,
            hover_cancel: false,
            views: Vec::new(),
            carousel_at: 0,
            carousel_ix: 0,
            view_dirty: false,
            done_at: 0,
        }
    }
}

static MODEL: Mutex<Model> = Mutex::new(Model::new());

fn with_model<R>(f: impl FnOnce(&mut Model) -> R) -> R {
    let mut guard = MODEL.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

const CAROUSEL_MS: u32 = 3000;

static STARTED: AtomicU8 = AtomicU8::new(0);
static DPI: AtomicU32 = AtomicU32::new(96);

static LAST_STATE: AtomicU8 = AtomicU8::new(u8::MAX);
static LAST_PCT: AtomicU32 = AtomicU32::new(u32::MAX);
static LAST_SPEED: AtomicU32 = AtomicU32::new(u32::MAX);
static LAST_MODE: AtomicU8 = AtomicU8::new(u8::MAX);

static LAST_DOWN_HIT: AtomicU32 = AtomicU32::new(0);
static LAST_HOVER_HIT: AtomicU32 = AtomicU32::new(u32::MAX);
static CURSOR_INSIDE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq)]
struct EdgeState {
    edge: crate::float::Edge,

    restore_at: u32,

    hold_until: u32,
}

static EDGE_STATE: Mutex<EdgeState> = Mutex::new(EdgeState {
    edge: crate::float::Edge::None,
    restore_at: 0,
    hold_until: 0,
});

fn with_edge<R>(f: impl FnOnce(&mut EdgeState) -> R) -> R {
    let mut guard = EDGE_STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

fn parked_edge() -> crate::float::Edge {
    with_edge(|s| s.edge)
}

fn park(edge: crate::float::Edge) {
    with_edge(|s| s.edge = edge);
}

fn unpark() -> crate::float::Edge {
    with_edge(|s| std::mem::replace(&mut s.edge, crate::float::Edge::None))
}

static STARTUP_RESTORE: AtomicBool = AtomicBool::new(false);

static HIDE_NOW: AtomicBool = AtomicBool::new(false);

static REVEAL: AtomicBool = AtomicBool::new(false);

static FADE: AtomicU32 = AtomicU32::new(255);

static FADE_TO: AtomicU32 = AtomicU32::new(255);

static VISIBLE: AtomicBool = AtomicBool::new(false);

static LAST_ALPHA: AtomicU32 = AtomicU32::new(u32::MAX);

const FADE_STEP: u32 = 96;

static ANIM_ON: AtomicBool = AtomicBool::new(false);
static ANIM_T0: AtomicU32 = AtomicU32::new(0);
static ANIM_EDGE: AtomicU8 = AtomicU8::new(0);

static ANIM_FROM: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];
static ANIM_FULL: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];
static ANIM_REST: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];

static CANVAS: Mutex<Option<Canvas>> = Mutex::new(None);

static CARD_HWND: AtomicIsize = AtomicIsize::new(0);

static TIMER_ON: AtomicBool = AtomicBool::new(false);

static LAST_REFRESH_MS: AtomicU32 = AtomicU32::new(0);
static WIN_POS: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];
static WIN_SIZE: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];

static TARGET_VIEW: Mutex<Option<crate::peers::TargetView>> = Mutex::new(None);
static LAST_TARGET_REV: AtomicU64 = AtomicU64::new(u64::MAX);

type PeerKey = (crate::peers::PeerProtocol, String);

#[derive(Default)]
struct PeerEdgeGlow {
    online: Option<Vec<PeerKey>>,
    pulse: Option<(u32, bool, bool)>,
}

static PEER_EDGE_GLOW: Mutex<PeerEdgeGlow> = Mutex::new(PeerEdgeGlow {
    online: None,
    pulse: None,
});

const PEER_GLOW_MS: u32 = 1500;

fn tucked_edge() -> Option<crate::float::Edge> {
    let edge = parked_edge();
    if edge == crate::float::Edge::None || crate::float::is_dragging() {
        return None;
    }
    let x = WIN_POS[0].load(Ordering::SeqCst);
    let y = WIN_POS[1].load(Ordering::SeqCst);
    let w = WIN_SIZE[0].load(Ordering::SeqCst);
    let h = WIN_SIZE[1].load(Ordering::SeqCst);
    ((x, y) == crate::float::tucked_pos(edge, x, y, w, h, crate::float::PEEK)).then_some(edge)
}

fn tick_peer_glow(now: u32, peers: &[crate::peers::PeerInfo], tucked: bool) -> bool {
    let online: Vec<_> = peers
        .iter()
        .filter(|p| crate::peers::online(p))
        .map(|p| {
            (
                p.protocol,
                if p.id.is_empty() { &p.host } else { &p.id }.clone(),
            )
        })
        .collect();
    let mut glow = PEER_EDGE_GLOW.lock().unwrap_or_else(|e| e.into_inner());
    let was_glowing = glow.pulse.is_some();
    if let Some(previous) = glow.online.replace(online) {
        if tucked {
            let current = glow.online.as_ref().unwrap();
            let joined = current.iter().any(|key| !previous.contains(key));
            let left = previous.iter().any(|key| !current.contains(key));
            if joined || left {
                glow.pulse = Some((now, joined, left));
            }
        }
    }
    if !tucked
        || glow
            .pulse
            .is_some_and(|(start, _, _)| now.wrapping_sub(start) >= PEER_GLOW_MS)
    {
        glow.pulse = None;
    }
    was_glowing || glow.pulse.is_some()
}

fn now_ms() -> u32 {
    crate::clock::now_millis() as u32
}

fn apply_view(v: &View, m: &mut Model) {
    m.name = v.0.clone();
    m.received = v.1;
    m.total = v.2;
    m.pct = if v.2 > 0 {
        (v.1 as f64 * 10000.0 / v.2 as f64).min(10000.0) as u32
    } else {
        0
    };
    m.speed_kb = v.3;
}

pub fn set_views(views: Vec<View>) {
    with_model(|m| {
        let was_multi = m.views.len() > 1;
        let multi = views.len() > 1;
        m.views = views;
        if !multi {
            m.carousel_at = 0;
            m.carousel_ix = 0;
            if let Some(v) = m.views.first().cloned() {
                apply_view(&v, m);
            }
        } else {
            if !was_multi {
                m.carousel_ix = 0;
                m.carousel_at = now_ms().wrapping_add(CAROUSEL_MS);
            }
            let ix = (m.carousel_ix as usize).min(m.views.len() - 1);
            m.carousel_ix = ix as u32;
            let v = m.views[ix].clone();
            apply_view(&v, m);
        }
        m.view_dirty = true;
    });
}

fn tick_carousel(now: u32) -> bool {
    if !matches!(phase(), Phase::Active | Phase::Waiting) || panel() != Panel::Progress {
        return false;
    }
    with_model(|m| {
        if m.views.len() <= 1 || !reached(m.carousel_at) {
            return false;
        }
        let next = (m.carousel_ix as usize + 1) % m.views.len();
        m.carousel_ix = next as u32;
        m.carousel_at = now.wrapping_add(CAROUSEL_MS);
        let v = m.views[next].clone();
        apply_view(&v, m);
        true
    })
}

pub fn is_media_name(name: &str) -> bool {
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "webp"
            | "bmp"
            | "heic"
            | "heif"
            | "dng"
            | "mp4"
            | "mov"
            | "mkv"
            | "avi"
            | "3gp"
            | "webm"
            | "m4v"
    )
}

pub fn set_media(v: bool) {
    with_model(|m| m.media = v);
}

pub fn rename(name: &str) {
    with_model(|m| m.name = name.to_string());
}

fn phase() -> Phase {
    with_model(|m| m.phase)
}

fn panel() -> Panel {
    with_model(|m| m.panel)
}

/// Returns true when the floating window is showing the Drop panel (device list).
/// Used by `progress` to skip switching away from the Drop panel during transfers.
pub fn is_drop_panel() -> bool {
    panel() == Panel::Drop
}

fn pct() -> u32 {
    with_model(|m| m.pct)
}

fn speed_kb() -> u32 {
    with_model(|m| m.speed_kb)
}

fn received() -> u64 {
    with_model(|m| m.received)
}

fn total() -> u64 {
    with_model(|m| m.total)
}

fn display_name() -> String {
    with_model(|m| m.name.clone())
}

fn media_icon() -> bool {
    with_model(|m| m.media)
}

fn hover_cancel() -> bool {
    with_model(|m| m.hover_cancel)
}

fn set_hover_cancel(v: bool) -> bool {
    with_model(|m| std::mem::replace(&mut m.hover_cancel, v))
}

fn outgoing() -> bool {
    with_model(|m| m.outgoing)
}

fn canceled() -> bool {
    with_model(|m| m.canceled)
}

fn is_preparing() -> bool {
    with_model(|m| m.preparing)
}

fn done_at() -> u32 {
    with_model(|m| m.done_at)
}

pub fn set_outgoing(ours: bool) {
    with_model(|m| m.outgoing = ours);
}

pub fn show_progress(name: &str) {
    if phase() == Phase::Hidden || panel() == Panel::Drop {
        start(name);
    }
}

fn open(name: &str, to: Phase, prep: bool) {
    with_model(|m| {
        if !matches!(m.phase, Phase::Active | Phase::Waiting) || m.panel == Panel::Drop {
            m.restore = Some(Restore {
                panel: m.panel,
                pinned: m.pinned,
            });
        }

        m.pinned = false;
        m.phase = to;
        m.panel = Panel::Progress;
        m.preparing = prep;
        m.name = name.to_string();
        m.pct = 0;
        m.received = 0;
        m.total = 0;
        m.speed_kb = 0;
        m.done_at = 0;
        m.canceled = false;
        m.hover_cancel = false;
        m.views.clear();
        m.carousel_at = 0;
        m.carousel_ix = 0;
    });
    cancel_hold();
    cancel_restore_tuck();
    ensure_thread();
    arm_timer();
}

pub fn start(name: &str) {
    open(name, Phase::Active, false);
}

pub fn waiting(name: &str) {
    open(name, Phase::Waiting, false);
}

pub fn preparing(name: &str) {
    open(name, Phase::Waiting, true);
}

pub fn update(received: u64, total: u64) {
    with_model(|m| {
        if m.phase != Phase::Active {
            return;
        }
        m.received = received;
        m.total = total;
        if total > 0 {
            m.pct = (received as f64 * 10000.0 / total as f64).min(10000.0) as u32;
        }
    });
}

pub fn finish() {
    if phase() == Phase::Hidden || canceled() {
        return;
    }
    with_model(|m| {
        m.phase = Phase::Done;
        m.done_at = now_ms();
        m.pinned = false;
    });
    hold_expanded_for(RESTORE_HOLD_MS);
}

pub fn fail() {
    if matches!(phase(), Phase::Hidden | Phase::Done) || canceled() {
        return;
    }
    with_model(|m| {
        m.phase = Phase::Failed;
        m.done_at = now_ms();
        m.pinned = false;
    });
    hold_expanded_for(RESTORE_HOLD_MS);
}

pub fn abort() {
    if panel() == Panel::Progress && matches!(phase(), Phase::Active | Phase::Waiting) {
        fail();
    }
}

pub fn hide_idle() {
    if matches!(phase(), Phase::Done | Phase::Failed) {
        return;
    }
    with_model(|m| {
        m.phase = Phase::Hidden;
        m.pinned = false;
    });
}

pub fn show_drop_panel() {
    with_model(|m| {
        m.panel = Panel::Drop;
        m.pinned = true;
        m.phase = Phase::Active;
        m.hover_cancel = false;
    });
    cancel_hold();
    ensure_thread();
    arm_timer();
}

fn arm_timer() {
    let hwnd = CARD_HWND.load(Ordering::SeqCst);
    if hwnd == 0 {
        return;
    }
    if TIMER_ON.swap(true, Ordering::SeqCst) {
        return;
    }
    unsafe {
        SetTimer(hwnd as HWND, TIMER_ID, 100, None);
        SetTimer(hwnd as HWND, PEER_EXPIRY_TIMER_ID, 1000, None);
    }
}

fn disarm_timer() {
    TIMER_ON.store(false, Ordering::SeqCst);
    let hwnd = CARD_HWND.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            KillTimer(hwnd as HWND, TIMER_ID);
        }
    }
}

fn ensure_thread() {
    if STARTED.swap(1, Ordering::SeqCst) == 1 {
        return;
    }
    std::thread::spawn(|| unsafe {
        run_card();
    });
}

unsafe fn run_card() {
    crate::tray::enable_dpi_awareness();
    let instance = GetModuleHandleW(std::ptr::null());
    let class: Vec<u16> = "HiShareCard\0".encode_utf16().collect();

    crate::ui::popup::register_class(CLASS, Some(wndproc), crate::ui::popup::CS_DBLCLKS);
    let dpi = crate::ui::popup::system_dpi();
    DPI.store(dpi as u32, Ordering::SeqCst);
    let cw = CARD_W * dpi / 96;
    let ch = calc_drop_height(crate::peers::all_peers().len(), dpi);

    let (x, y, restore_edge) = match crate::float::load_layout() {
        Some(layout) if layout.edge != crate::float::Edge::None => {
            let (x, y) = crate::float::expanded_pos(layout.edge, layout.x, layout.y, cw, ch);
            (x, y, layout.edge)
        }
        Some(layout) => {
            let (x, y) = crate::float::clamp_to_work_area(layout.x, layout.y, cw, ch);
            (x, y, crate::float::Edge::None)
        }
        None => {
            let (x, y) = crate::float::initial_pos(cw, ch, dpi);
            (x, y, crate::float::Edge::None)
        }
    };
    park(restore_edge);
    STARTUP_RESTORE.store(restore_edge != crate::float::Edge::None, Ordering::SeqCst);

    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
        class.as_ptr(),
        std::ptr::null(),
        WS_POPUP,
        x,
        y,
        cw,
        ch,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        instance,
        std::ptr::null(),
    );
    if hwnd.is_null() {
        STARTED.store(2, Ordering::SeqCst);
        return;
    }

    DragAcceptFiles(hwnd, 1);

    set_canvas(Canvas::new(cw, ch));
    WIN_POS[0].store(x, Ordering::SeqCst);
    WIN_POS[1].store(y, Ordering::SeqCst);
    crate::float::remember(x, y);
    WIN_SIZE[0].store(cw, Ordering::SeqCst);
    WIN_SIZE[1].store(ch, Ordering::SeqCst);

    CARD_HWND.store(hwnd as isize, Ordering::SeqCst);
    commit(hwnd);
    arm_timer();
    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    KillTimer(hwnd, TIMER_ID);
    KillTimer(hwnd, PEER_EXPIRY_TIMER_ID);
    TIMER_ON.store(false, Ordering::SeqCst);
    DestroyWindow(hwnd);
    set_canvas(None);
    CARD_HWND.store(0, Ordering::SeqCst);
}

fn set_canvas(next: Option<Canvas>) {
    if let Ok(mut slot) = CANVAS.lock() {
        *slot = next;
    }
}

unsafe fn commit(hwnd: HWND) {
    let mut guard = CANVAS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(canvas) = guard.as_mut() else { return };
    let (w, h) = (canvas.w, canvas.h);
    if w <= 0 || h <= 0 {
        return;
    }
    let hdc = canvas.mem;

    match panel() {
        Panel::Drop => draw_drop(hdc, w, h),
        Panel::Progress => draw_progress(hdc, w, h, phase()),
    }

    let radius = crate::ui::theme::RADIUS;
    let x = WIN_POS[0].load(Ordering::SeqCst);
    let y = WIN_POS[1].load(Ordering::SeqCst);

    canvas.fade_content(COL_BG, FADE.load(Ordering::SeqCst).min(255) as u8);
    if let Some(edge) = tucked_edge() {
        draw_peer_glow(hdc, w, h, edge);
    }
    canvas.commit(
        hwnd,
        x,
        y,
        crate::ui::theme::px(radius, DPI.load(Ordering::SeqCst) as i32),
        255,
    );
}

unsafe fn draw_peer_glow(hdc: HDC, w: i32, h: i32, edge: crate::float::Edge) {
    use crate::float::Edge;
    let pulse = PEER_EDGE_GLOW
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pulse;
    let Some((start, joined, left)) = pulse else {
        return;
    };
    let elapsed = now_ms().wrapping_sub(start);
    let fade_in = (elapsed as f32 / 160.0).min(1.0);
    let fade_out = (PEER_GLOW_MS.saturating_sub(elapsed) as f32 / 900.0).min(1.0);
    let horizontal = matches!(edge, Edge::Top | Edge::Bottom);
    let length = if horizontal { w } else { h };
    let depth = crate::float::PEEK;
    let end_span = ((length as f32 * 0.15) as i32).clamp(10, length / 2);
    for pos in 0..length {
        let from_start = pos < end_span;
        let from_end = pos >= length - end_span;
        let u = if from_start {
            pos as f32 / end_span as f32
        } else if from_end {
            (length - 1 - pos) as f32 / end_span as f32
        } else {
            1.0
        };
        let red = left && (!joined || from_end);
        let rgb = if red { [237, 63, 74] } else { [34, 197, 94] };
        let transition = if from_start || from_end {
            (u * std::f32::consts::FRAC_PI_2).sin()
        } else {
            1.0
        };
        for d in 0..depth {
            let intensity = fade_in * fade_out * transition * (1.0 - 0.16 * d as f32);
            let mut color = 0;
            for (i, channel) in rgb.into_iter().enumerate() {
                let bg = 255.0;
                color |= ((bg + (channel as f32 - bg) * intensity).round() as u32) << (8 * i);
            }
            let (x, y, r, b) = match edge {
                Edge::Left => (w - 1 - d, pos, w - d, pos + 1),
                Edge::Right => (d, pos, d + 1, pos + 1),
                Edge::Top => (pos, h - 1 - d, pos + 1, h - d),
                Edge::Bottom => (pos, d, pos + 1, d + 1),
                Edge::None => return,
            };
            let brush = CreateSolidBrush(color);
            FillRect(
                hdc,
                &RECT {
                    left: x,
                    top: y,
                    right: r,
                    bottom: b,
                },
                brush,
            );
            DeleteObject(brush as _);
        }
    }
}

fn cancel_rect() -> (i32, i32, i32, i32) {
    let dpi = DPI.load(Ordering::SeqCst).max(96) as i32;
    let w = WIN_SIZE[0].load(Ordering::SeqCst);
    let h = WIN_SIZE[1].load(Ordering::SeqCst);
    let x2 = w - BTN_RIGHT * dpi / 96;
    let x1 = x2 - BTN_W * dpi / 96;
    let y2 = h - BTN_BOTTOM * dpi / 96;
    let y1 = y2 - BTN_H * dpi / 96;
    (x1, y1, x2, y2)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    None,
    Close,
    Cancel,
    Device(usize),
    /// 打开文件 button on the card of peer `usize`
    OpenFile(usize),
    /// 打开文件夹 button on the card of peer `usize`
    OpenFolder(usize),
    /// 好 (dismiss) button on the card of peer `usize`
    OkBtn(usize),
}

/// Compact hit encoding shared by LAST_DOWN_HIT:
/// 0=None, 1=Close, 2=Cancel,
/// 10 + i*4 + k where k: 0=Device, 1=OpenFile, 2=OpenFolder, 3=OkBtn
impl Hit {
    fn encode(&self) -> u32 {
        match self {
            Hit::None => 0,
            Hit::Close => 1,
            Hit::Cancel => 2,
            Hit::Device(i) => 10 + (*i as u32) * 4,
            Hit::OpenFile(i) => 10 + (*i as u32) * 4 + 1,
            Hit::OpenFolder(i) => 10 + (*i as u32) * 4 + 2,
            Hit::OkBtn(i) => 10 + (*i as u32) * 4 + 3,
        }
    }
}

fn hit_encode(hit: Hit) -> u32 {
    hit.encode()
}

#[allow(dead_code)]
fn hit_decode(val: u32) -> Hit {
    match val {
        0 => Hit::None,
        1 => Hit::Close,
        2 => Hit::Cancel,
        v if v >= 10 => {
            let i = ((v - 10) / 4) as usize;
            match (v - 10) % 4 {
                1 => Hit::OpenFile(i),
                2 => Hit::OpenFolder(i),
                3 => Hit::OkBtn(i),
                _ => Hit::Device(i),
            }
        }
        _ => Hit::None,
    }
}

fn inside(r: (i32, i32, i32, i32), x: i32, y: i32) -> bool {
    x >= r.0 && x < r.2 && y >= r.1 && y < r.3
}

/// Quick-open actions for the three-button area on a device card.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CardAction {
    OpenFile,
    OpenFolder,
    Dismiss,
}

fn open_path_wide(path: &std::path::Path) {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let op: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1, // SW_SHOWNORMAL
        );
    }
}

/// Execute a three-button action for the peer at `index`.
fn run_card_action(index: usize, action: CardAction) {
    let peers = crate::peers::all_peers();
    if index >= peers.len() {
        return;
    }
    let peer = &peers[index];
    match action {
        CardAction::OpenFile => {
            if let Some(path) = peer.received_paths.first() {
                open_path_wide(std::path::Path::new(path));
            }
        }
        CardAction::OpenFolder => {
            if let Some(path) = peer.received_paths.first() {
                let p = std::path::Path::new(path);
                let folder = p.parent().unwrap_or(p);
                open_path_wide(folder);
            }
        }
        CardAction::Dismiss => {}
    }
    crate::peers::clear_received_paths(&peer.host);
    let hwnd = CARD_HWND.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            commit(hwnd as HWND);
        }
    }
}

fn hit_test(x: i32, y: i32) -> Hit {
    if panel() == Panel::Drop {
        let w = WIN_SIZE[0].load(Ordering::SeqCst);
        if w <= 0 {
            return Hit::None;
        }
        if inside(close_rect(w), x, y) {
            return Hit::Close;
        }
        let dpi = DPI.load(Ordering::SeqCst).max(96) as i32;
        let px = |v: i32| v * dpi / 96;
        let peers = crate::peers::all_peers();
        let gap = px(DEVID_GAP_Y);
        let offset_y = px(DEVID_OFFSET_Y);
        let mut cy = offset_y;
        for (i, peer) in peers.iter().enumerate() {
            let has_btns = !peer.received_paths.is_empty();
            let card_h = px(DEVID_CARD_H + if has_btns { DEVID_CARD_EXTRA_H } else { 0 });
            let bot = cy + card_h;
            if y >= cy && y < bot {
                if has_btns && y >= cy + px(DEVID_CARD_H) {
                    let inner_left = px(8 + 12);
                    let inner_right = w - px(8 + 12);
                    let gap = px(7);
                    let btn_w = (inner_right - inner_left - gap * 2) / 3;
                    let top = cy + px(DEVID_CARD_H + 7);
                    let bottom = cy + card_h - px(8);
                    if y >= top && y < bottom {
                        for bi in 0..3 {
                            let x1 = inner_left + bi * (btn_w + gap);
                            if x >= x1 && x < x1 + btn_w {
                                return match bi {
                                    0 => Hit::OpenFile(i),
                                    1 => Hit::OpenFolder(i),
                                    _ => Hit::OkBtn(i),
                                };
                            }
                        }
                    }
                    return Hit::Device(i);
                }
                return Hit::Device(i);
            }
            cy = bot + gap;
        }
        Hit::None
    } else {
        if !matches!(phase(), Phase::Active | Phase::Waiting) {
            return Hit::None;
        }
        if inside(cancel_rect(), x, y) {
            Hit::Cancel
        } else {
            Hit::None
        }
    }
}

unsafe fn cursor_hover_hit() -> bool {
    let mut pt = POINT { x: 0, y: 0 };
    if GetCursorPos(&mut pt) == 0 {
        return false;
    }
    hit_test(
        pt.x - WIN_POS[0].load(Ordering::SeqCst),
        pt.y - WIN_POS[1].load(Ordering::SeqCst),
    ) != Hit::None
}

unsafe fn move_to(hwnd: HWND, x: i32, y: i32) {
    SetWindowPos(
        hwnd,
        std::ptr::null_mut(),
        x,
        y,
        0,
        0,
        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
    WIN_POS[0].store(x, Ordering::SeqCst);
    WIN_POS[1].store(y, Ordering::SeqCst);
}

fn cursor_inside() -> bool {
    let w = WIN_SIZE[0].load(Ordering::SeqCst);
    let h = WIN_SIZE[1].load(Ordering::SeqCst);
    let (x, y) = (
        WIN_POS[0].load(Ordering::SeqCst),
        WIN_POS[1].load(Ordering::SeqCst),
    );
    let (mx, my) = crate::float::cursor();
    mx >= x && mx < x + w && my >= y && my < y + h
}

unsafe fn tuck_tick(hwnd: HWND) {
    let edge = parked_edge();
    if edge == crate::float::Edge::None
        || crate::float::is_dragging()
        || phase() == Phase::Hidden
        || !VISIBLE.load(Ordering::SeqCst)
    {
        return;
    }

    let busy = busy_transfer();
    if busy {
        if ANIM_ON.swap(false, Ordering::SeqCst) {
            KillTimer(hwnd, ANIM_TIMER);
        }
        cancel_restore_tuck();
    } else if ANIM_ON.load(Ordering::SeqCst) || with_edge(|s| s.restore_at) != 0 {
        return;
    }
    let w = WIN_SIZE[0].load(Ordering::SeqCst);
    let h = WIN_SIZE[1].load(Ordering::SeqCst);
    let (x, y) = (
        WIN_POS[0].load(Ordering::SeqCst),
        WIN_POS[1].load(Ordering::SeqCst),
    );
    let inside = cursor_inside();

    let peek = crate::float::PEEK;
    let expanded = crate::float::expanded_pos(edge, x, y, w, h);
    let tucked = crate::float::tucked_pos(edge, x, y, w, h, peek);

    if !busy && !hold_expanded() && !inside {
        if (x, y) == tucked {
            return;
        }
        if panel() == Panel::Drop {
            arm_restore_tuck();
            return;
        }
        move_to(hwnd, tucked.0, tucked.1);
        return;
    }
    if (x, y) != expanded {
        move_to(hwnd, expanded.0, expanded.1);
        if inside {
            crate::float::save_layout(expanded.0, expanded.1, edge);
        }
    }
}

unsafe fn finish_drag(hwnd: HWND) {
    let Some(edge) = crate::float::drag_end() else {
        return;
    };
    let w = WIN_SIZE[0].load(Ordering::SeqCst);
    let h = WIN_SIZE[1].load(Ordering::SeqCst);
    let (x, y) = (
        WIN_POS[0].load(Ordering::SeqCst),
        WIN_POS[1].load(Ordering::SeqCst),
    );
    park(edge);
    if edge == crate::float::Edge::None {
        crate::float::save_layout(x, y, crate::float::Edge::None);
        return;
    }
    let expanded = crate::float::expanded_pos(edge, x, y, w, h);
    crate::float::save_layout(expanded.0, expanded.1, edge);
    if busy_transfer() {
        move_to(hwnd, expanded.0, expanded.1);
        return;
    }
    start_tuck_anim(hwnd, edge, x, y);
}

unsafe fn start_tuck_anim(hwnd: HWND, edge: crate::float::Edge, x: i32, y: i32) {
    let w = WIN_SIZE[0].load(Ordering::SeqCst);
    let h = WIN_SIZE[1].load(Ordering::SeqCst);
    let peek = crate::float::PEEK;
    let full = crate::float::tucked_pos(edge, x, y, w, h, 0);
    let rest = crate::float::tucked_pos(edge, x, y, w, h, peek);
    ANIM_FROM[0].store(x, Ordering::SeqCst);
    ANIM_FROM[1].store(y, Ordering::SeqCst);
    ANIM_FULL[0].store(full.0, Ordering::SeqCst);
    ANIM_FULL[1].store(full.1, Ordering::SeqCst);
    ANIM_REST[0].store(rest.0, Ordering::SeqCst);
    ANIM_REST[1].store(rest.1, Ordering::SeqCst);
    ANIM_EDGE.store(edge.code(), Ordering::SeqCst);
    ANIM_T0.store(now_ms(), Ordering::SeqCst);
    ANIM_ON.store(true, Ordering::SeqCst);
    SetTimer(hwnd, ANIM_TIMER, 16, None);
}

fn arm_restore_tuck() {
    let due = now_ms().wrapping_add(RESTORE_HOLD_MS);
    with_edge(|s| s.restore_at = if due == 0 { 1 } else { due });
}

fn cancel_restore_tuck() {
    with_edge(|s| s.restore_at = 0);
}

fn reached(at: u32) -> bool {
    at != 0 && now_ms().wrapping_sub(at) < 0x8000_0000
}

fn restore_tuck_due() -> bool {
    with_edge(|s| {
        if !reached(s.restore_at) {
            return false;
        }
        s.restore_at = 0;
        true
    })
}

fn busy_transfer() -> bool {
    phase() == Phase::Waiting || (phase() == Phase::Active && panel() == Panel::Progress)
}

fn hold_expanded() -> bool {
    with_edge(|s| s.hold_until != 0 && !reached(s.hold_until))
}

fn hold_expanded_for(ms: u32) {
    let due = now_ms().wrapping_add(ms);
    with_edge(|s| s.hold_until = if due == 0 { 1 } else { due });
}

fn cancel_hold() {
    with_edge(|s| s.hold_until = 0);
}

unsafe fn resize_for_dpi(hwnd: HWND, dpi: i32, lparam: LPARAM) {
    if dpi <= 0 {
        return;
    }
    let old = DPI.swap(dpi as u32, Ordering::SeqCst);
    if old == dpi as u32 {
        return;
    }
    let suggested = &*(lparam as *const RECT);
    let cw = crate::ui::theme::px(CARD_W, dpi);
    let ch = calc_drop_height(crate::peers::all_peers().len(), dpi);

    set_canvas(Canvas::new(cw, ch));
    WIN_SIZE[0].store(cw, Ordering::SeqCst);
    WIN_SIZE[1].store(ch, Ordering::SeqCst);
    WIN_POS[0].store(suggested.left, Ordering::SeqCst);
    WIN_POS[1].store(suggested.top, Ordering::SeqCst);
    SetWindowPos(
        hwnd,
        std::ptr::null_mut(),
        suggested.left,
        suggested.top,
        cw,
        ch,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );

    for slot in FONTS.iter() {
        let f = slot.swap(0, Ordering::SeqCst);
        if f != 0 {
            DeleteObject(f as _);
        }
    }
    commit(hwnd);
}

unsafe fn repaint_strip() {
    let w = WIN_SIZE[0].load(Ordering::SeqCst);
    let h = WIN_SIZE[1].load(Ordering::SeqCst);
    let (x, y) = (
        WIN_POS[0].load(Ordering::SeqCst),
        WIN_POS[1].load(Ordering::SeqCst),
    );
    let (left, top, right, bottom) = crate::float::work_area();
    let rect = RECT {
        left: x.max(left),
        top: y.max(top),
        right: (x + w).min(right),
        bottom: (y + h).min(bottom),
    };
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return;
    }
    let desktop = GetDesktopWindow();
    InvalidateRect(desktop, &rect, 1);
    UpdateWindow(desktop);
}

unsafe fn start_restore_tuck(hwnd: HWND) {
    cancel_restore_tuck();
    let edge = parked_edge();
    if edge == crate::float::Edge::None {
        return;
    }
    let (x, y) = (
        WIN_POS[0].load(Ordering::SeqCst),
        WIN_POS[1].load(Ordering::SeqCst),
    );
    start_tuck_anim(hwnd, edge, x, y);

    crate::float::remember(x, y);
}

fn lerp(a: i32, b: i32, k: f32) -> i32 {
    a + ((b - a) as f32 * k) as i32
}

fn ease_out_back(u: f32) -> f32 {
    const C1: f32 = 1.70158;
    const C3: f32 = C1 + 1.0;
    let p = u - 1.0;
    1.0 + C3 * p * p * p + C1 * p * p
}

unsafe fn anim_tick(hwnd: HWND) {
    if !ANIM_ON.load(Ordering::SeqCst) {
        KillTimer(hwnd, ANIM_TIMER);
        return;
    }
    let t = now_ms().wrapping_sub(ANIM_T0.load(Ordering::SeqCst)) as f32 / ANIM_MS as f32;
    let (fx, fy) = (
        ANIM_FROM[0].load(Ordering::SeqCst),
        ANIM_FROM[1].load(Ordering::SeqCst),
    );
    let (ux, uy) = (
        ANIM_FULL[0].load(Ordering::SeqCst),
        ANIM_FULL[1].load(Ordering::SeqCst),
    );
    let (rx, ry) = (
        ANIM_REST[0].load(Ordering::SeqCst),
        ANIM_REST[1].load(Ordering::SeqCst),
    );

    let (x, y) = if t < ANIM_IN_PART {
        let k = (t / ANIM_IN_PART).clamp(0.0, 1.0);
        (lerp(fx, ux, k), lerp(fy, uy, k))
    } else if t < 1.0 {
        let u = ((t - ANIM_IN_PART) / (1.0 - ANIM_IN_PART)).clamp(0.0, 1.0);
        let e = ease_out_back(u);
        (lerp(ux, rx, e), lerp(uy, ry, e))
    } else {
        (rx, ry)
    };
    move_to(hwnd, x, y);
    if t >= 1.0 {
        ANIM_ON.store(false, Ordering::SeqCst);
        ANIM_EDGE.store(0, Ordering::SeqCst);
        KillTimer(hwnd, ANIM_TIMER);
    }
}

unsafe fn show_expanded_keeping_edge(hwnd: HWND) {
    if ANIM_ON.swap(false, Ordering::SeqCst) {
        KillTimer(hwnd, ANIM_TIMER);
    }
    let edge = parked_edge();
    if edge == crate::float::Edge::None {
        show_expanded(hwnd);
        return;
    }
    let w = WIN_SIZE[0].load(Ordering::SeqCst);
    let h = WIN_SIZE[1].load(Ordering::SeqCst);
    let (x, y) = (
        WIN_POS[0].load(Ordering::SeqCst),
        WIN_POS[1].load(Ordering::SeqCst),
    );
    let p = crate::float::expanded_pos(edge, x, y, w, h);
    move_to(hwnd, p.0, p.1);
}

unsafe fn reveal_now(hwnd: HWND) {
    if phase() == Phase::Hidden || !VISIBLE.load(Ordering::SeqCst) || busy_transfer() {
        return;
    }
    if parked_edge() == crate::float::Edge::None {
        return;
    }
    show_expanded_keeping_edge(hwnd);
    hold_expanded_for(RESTORE_HOLD_MS);
    arm_restore_tuck();
}

unsafe fn show_expanded(hwnd: HWND) {
    if ANIM_ON.swap(false, Ordering::SeqCst) {
        KillTimer(hwnd, ANIM_TIMER);
    }

    cancel_restore_tuck();
    let edge = unpark();
    if edge == crate::float::Edge::None {
        return;
    }
    let w = WIN_SIZE[0].load(Ordering::SeqCst);
    let h = WIN_SIZE[1].load(Ordering::SeqCst);
    let (x, y) = (
        WIN_POS[0].load(Ordering::SeqCst),
        WIN_POS[1].load(Ordering::SeqCst),
    );
    let p = crate::float::expanded_pos(edge, x, y, w, h);
    move_to(hwnd, p.0, p.1);

    crate::float::save_layout(p.0, p.1, crate::float::Edge::None);
}

fn request_cancel() {
    let already = with_model(|m| std::mem::replace(&mut m.canceled, true));
    if already {
        return;
    }
    if outgoing() {
        crate::outbound::request_cancel_send();
        crate::tray::log_line("[取消] 浮窗按钮：已请求取消发送");
    } else {
        crate::receive::request_cancel_recv();
        crate::tray::log_line("[取消] 浮窗按钮：已请求取消接收");
    }
    with_model(|m| {
        m.hover_cancel = false;
        m.phase = Phase::Failed;
        m.done_at = now_ms();
    });
    hold_expanded_for(RESTORE_HOLD_MS);
}

static FONTS: [AtomicIsize; 7] = [
    AtomicIsize::new(0),
    AtomicIsize::new(0),
    AtomicIsize::new(0),
    AtomicIsize::new(0),
    AtomicIsize::new(0),
    AtomicIsize::new(0),
    AtomicIsize::new(0),
];

static DROP_NAME_FONT: AtomicIsize = AtomicIsize::new(0);

unsafe fn font(idx: usize, height: i32, weight: i32) -> *mut std::ffi::c_void {
    let cached = FONTS[idx].load(Ordering::SeqCst);
    if cached != 0 {
        return cached as *mut std::ffi::c_void;
    }
    let f = crate::ui::font::ui(height, weight);
    FONTS[idx].store(f as isize, Ordering::SeqCst);
    f
}

fn cos100(deg10: i32) -> i32 {
    let rad = (deg10 as f64) * std::f64::consts::PI / 1800.0;
    (rad.cos() * 100.0) as i32
}
fn sin100(deg10: i32) -> i32 {
    let rad = (deg10 as f64) * std::f64::consts::PI / 1800.0;
    (rad.sin() * 100.0) as i32
}

fn human(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", bytes as f64 / 1073741824.0)
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1048576.0)
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

unsafe fn draw_media_icon(hdc: HDC, cx: i32, cy: i32, px: &dyn Fn(i32) -> i32) {
    let s = px(30);
    let (x0, y0) = (cx - s / 2, cy - s / 2);

    ui_draw::round_fill(hdc, x0, y0, x0 + s, y0 + s, px(7), COL_MEDIA);

    let white = CreateSolidBrush(COL_BG);
    let wpen = CreatePen(0, 1, COL_BG);
    let ob = SelectObject(hdc, white as _);
    let op = SelectObject(hdc, wpen as _);
    let sr = px(3);
    let (scx, scy) = (x0 + px(9), y0 + px(9));
    Ellipse(hdc, scx - sr, scy - sr, scx + sr, scy + sr);

    let back = [
        POINT {
            x: x0 + px(13),
            y: y0 + px(17),
        },
        POINT {
            x: x0 + px(20),
            y: y0 + px(9),
        },
        POINT {
            x: x0 + px(27),
            y: y0 + px(17),
        },
    ];
    Polygon(hdc, back.as_ptr(), 3);
    let front = [
        POINT {
            x: x0 + px(2),
            y: y0 + px(25),
        },
        POINT {
            x: x0 + px(11),
            y: y0 + px(13),
        },
        POINT {
            x: x0 + px(20),
            y: y0 + px(25),
        },
    ];
    Polygon(hdc, front.as_ptr(), 3);

    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    DeleteObject(white as _);
    DeleteObject(wpen as _);
}

unsafe fn draw_file_icon(hdc: HDC, cx: i32, cy: i32, px: &dyn Fn(i32) -> i32) {
    let fw = px(28);
    let fh = px(35);
    let (fx, fy) = (cx - fw / 2, cy - fh / 2);

    ui_draw::round_fill_stroke(
        hdc,
        fx,
        fy,
        fx + fw,
        fy + fh,
        px(6),
        COL_FILE_BODY,
        COL_FILE_LINE,
    );

    let fold = [
        POINT {
            x: fx + fw - px(9),
            y: fy,
        },
        POINT { x: fx + fw, y: fy },
        POINT {
            x: fx + fw,
            y: fy + px(9),
        },
    ];
    let fpen = CreatePen(0, 1, COL_FILE_LINE);
    let old = SelectObject(hdc, fpen as _);
    let fbrush = CreateSolidBrush(COL_TRACK);
    let obr = SelectObject(hdc, fbrush as _);
    Polygon(hdc, fold.as_ptr(), 3);
    SelectObject(hdc, obr);
    SelectObject(hdc, old);
    DeleteObject(fpen as _);
    DeleteObject(fbrush as _);

    let r = px(8);
    ui_draw::circle_fill_stroke(hdc, cx, cy, r, COL_BG, COL_FILE_LINE);

    let f = font(3, px(12), FW_BOLD as i32);
    let old = SelectObject(hdc, f as _);
    SetTextColor(hdc, COL_ASK);
    SetBkMode(hdc, TRANSPARENT as i32);
    let mut rc = RECT {
        left: cx - r,
        top: cy - r,
        right: cx + r,
        bottom: cy + r,
    };
    let q: Vec<u16> = "?".encode_utf16().collect();
    DrawTextW(
        hdc,
        q.as_ptr(),
        q.len() as i32,
        &mut rc,
        DT_CENTER | DT_SINGLELINE | DT_VCENTER,
    );
    SelectObject(hdc, old);
}

unsafe fn draw_fail_badge(hdc: HDC, cx: i32, cy: i32, r: i32, px: &dyn Fn(i32) -> i32) {
    ui_draw::circle(hdc, cx, cy, r, COL_ERROR);

    let white_pen = CreatePen(0, px(5), COL_BG);
    let old = SelectObject(hdc, white_pen as _);
    let bar = [
        POINT {
            x: cx,
            y: cy - px(12),
        },
        POINT {
            x: cx,
            y: cy + px(3),
        },
    ];
    Polyline(hdc, bar.as_ptr(), 2);
    SelectObject(hdc, old);
    DeleteObject(white_pen as _);

    let dot = CreateSolidBrush(COL_BG);
    let dpen = CreatePen(0, 1, COL_BG);
    let ob = SelectObject(hdc, dot as _);
    let op = SelectObject(hdc, dpen as _);
    let dr = px(2).max(2);
    let dy = cy + px(8);
    Ellipse(hdc, cx - dr, dy - dr, cx + dr, dy + dr);
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    DeleteObject(dot as _);
    DeleteObject(dpen as _);
}

unsafe fn draw_progress(hdc: HDC, vw: i32, vh: i32, state: Phase) {
    let done = state == Phase::Done;
    let failed = state == Phase::Failed;
    if hdc.is_null() || vw <= 0 {
        return;
    }
    let rc = RECT {
        left: 0,
        top: 0,
        right: vw,
        bottom: vh,
    };
    let dpi = DPI.load(Ordering::SeqCst).max(96) as i32;
    let px = |v: i32| v * dpi / 96;

    let bg = CreateSolidBrush(COL_BG);
    FillRect(hdc, &rc, bg);
    DeleteObject(bg as _);
    SetBkMode(hdc, TRANSPARENT as i32);

    let (cx, cy, r, ring) = (px(RING_CX), px(RING_CY), px(RING_R), px(RING_W));

    if done {
        ui_draw::circle(hdc, cx, cy, r, COL_ACCENT);

        let white_pen = CreatePen(0, px(5), COL_BG);
        let old = SelectObject(hdc, white_pen as _);
        let pts = [
            POINT {
                x: cx - px(13),
                y: cy + px(1),
            },
            POINT {
                x: cx - px(3),
                y: cy + px(11),
            },
            POINT {
                x: cx + px(14),
                y: cy - px(10),
            },
        ];
        Polyline(hdc, pts.as_ptr(), 3);
        SelectObject(hdc, old);
        DeleteObject(white_pen as _);
    } else if failed {
        draw_fail_badge(hdc, cx, cy, r, &px);
    } else {
        let pct = pct().min(10000);
        if pct > 0 {
            let lb = LOGBRUSH {
                lbStyle: 0,
                lbColor: COL_ACCENT,
                lbHatch: 0,
            };
            let pen = ExtCreatePen(PS_GEOMETRIC as u32, ring as u32, &lb, 0, std::ptr::null());
            let old = SelectObject(hdc, pen as _);
            let null_brush = GetStockObject(NULL_BRUSH);
            let ob = SelectObject(hdc, null_brush);

            let sweep_deg = pct as f32 * 0.036;
            let aa = crate::gp::draw_arc_aa(
                hdc,
                cx - r,
                cy - r,
                r * 2,
                r * 2,
                -90.0,
                sweep_deg,
                ring,
                crate::gp::colorref_to_argb(COL_ACCENT),
            );
            if !aa {
                let start = 900i32;
                let sweep = (pct as i32 * 3600) / 10000;
                let draw_sweep = if sweep < 24 { 24 } else { sweep };
                const STEPS: i32 = 96;
                let mut pts: Vec<POINT> = Vec::with_capacity(STEPS as usize + 1);
                for i in 0..=STEPS {
                    let ang = start - draw_sweep * i / STEPS;
                    pts.push(POINT {
                        x: cx + (r * cos100(ang)) / 100,
                        y: cy - (r * sin100(ang)) / 100,
                    });
                }
                Polyline(hdc, pts.as_ptr(), pts.len() as i32);
            }

            SelectObject(hdc, ob);
            SelectObject(hdc, old);
            DeleteObject(pen as _);
        }

        if media_icon() {
            draw_media_icon(hdc, cx, cy, &px);
        } else {
            draw_file_icon(hdc, cx, cy, &px);
        }
    }

    let name = display_name();
    let shown = truncate(&name, 16);

    let left = px(102);
    let right = px(CARD_W) - px(14);

    let f0 = font(0, px(15), FW_BOLD as i32);
    SelectObject(hdc, f0 as _);
    SetTextColor(hdc, COL_MAIN);
    let mut r0 = RECT {
        left,
        top: px(16),
        right,
        bottom: px(38),
    };
    let u0: Vec<u16> = shown.encode_utf16().collect();
    DrawTextW(
        hdc,
        u0.as_ptr(),
        u0.len() as i32,
        &mut r0,
        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
    );

    let f1 = font(1, px(12), FW_NORMAL as i32);
    SelectObject(hdc, f1 as _);
    SetTextColor(hdc, if failed { COL_ERROR } else { COL_SUB });
    let sub = if done {
        format!("已完成 · {}", human(total()))
    } else if failed {
        "传输失败".to_string()
    } else {
        let waiting = state == Phase::Waiting;
        let sp = speed_kb();
        if waiting {
            if is_preparing() {
                "正在准备中…".to_string()
            } else {
                "等待对方接收…".to_string()
            }
        } else if sp > 0 {
            format!(
                "{} / {} · {:.1} MB/s",
                human(received()),
                human(total()),
                sp as f64 / 1024.0
            )
        } else {
            format!("{} / {}", human(received()), human(total()))
        }
    };
    let mut r1 = RECT {
        left,
        top: px(40),
        right,
        bottom: px(60),
    };
    let u1: Vec<u16> = sub.encode_utf16().collect();
    DrawTextW(
        hdc,
        u1.as_ptr(),
        u1.len() as i32,
        &mut r1,
        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
    );

    let f2 = font(2, px(22), FW_BOLD as i32);
    SelectObject(hdc, f2 as _);
    SetTextColor(hdc, COL_ACCENT);
    let waiting = state == Phase::Waiting;
    let pct_text = if done {
        "100%".to_string()
    } else if waiting || failed {
        String::new()
    } else {
        format!("{:.0}%", pct() as f64 / 100.0)
    };

    if !pct_text.is_empty() {
        let mut r2 = RECT {
            left,
            top: px(62),
            right,
            bottom: px(96),
        };
        let u2: Vec<u16> = pct_text.encode_utf16().collect();
        DrawTextW(
            hdc,
            u2.as_ptr(),
            u2.len() as i32,
            &mut r2,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
    }

    if !done && !failed && state != Phase::Hidden {
        let (bx1, by1, bx2, by2) = cancel_rect();
        let hover = hover_cancel();
        let bg_col = if hover { COL_BTN_HOVER_BG } else { COL_BTN_BG };
        ui_draw::round_fill(hdc, bx1, by1, bx2, by2, px(12), bg_col);
        if hover {
            ui_draw::round_stroke(
                hdc,
                bx1 + px(2),
                by1 + px(2),
                bx2 - px(2),
                by2 - px(2),
                px(10),
                COL_BG,
                px(1),
            );
        }

        let fb = font(1, px(12), FW_BOLD as i32);
        let old = SelectObject(hdc, fb as _);
        SetTextColor(hdc, COL_BTN_TEXT);
        let mut rb = RECT {
            left: bx1,
            top: by1,
            right: bx2,
            bottom: by2,
        };
        let label: Vec<u16> = "取消".encode_utf16().collect();
        DrawTextW(
            hdc,
            label.as_ptr(),
            label.len() as i32,
            &mut rb,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );
        SelectObject(hdc, old);
    }
}

fn lo_word(v: LPARAM) -> i32 {
    (v & 0xFFFF) as u16 as i16 as i32
}

fn current_targets() -> Vec<crate::peers::PeerInfo> {
    let cached = TARGET_VIEW
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|v| v.selected.clone()));
    match cached {
        Some(list) if !list.is_empty() => list,
        _ => crate::peers::selected(),
    }
}

fn offline_picks() -> usize {
    crate::peers::wanted()
        .len()
        .saturating_sub(crate::peers::selected().len())
}

fn refresh_target_view() -> bool {
    let view = crate::peers::view();
    let changed = LAST_TARGET_REV.swap(view.revision, Ordering::SeqCst) != view.revision;
    if let Ok(mut slot) = TARGET_VIEW.lock() {
        *slot = Some(view);
    }
    changed
}

fn close_rect(w: i32) -> (i32, i32, i32, i32) {
    let dpi = DPI.load(Ordering::SeqCst).max(96) as i32;
    let size = 22 * dpi / 96;
    let pad = 7 * dpi / 96;
    (w - size - pad, pad, w - pad, pad + size)
}

/// Compute the Drop-panel window height for the given peer count and DPI.
/// Cards with received files are taller (three-button area).
fn calc_drop_height(peer_count: usize, dpi: i32) -> i32 {
    let px = |v: i32| v * dpi / 96;
    if peer_count == 0 {
        return px(CARD_H);
    }
    let peers = crate::peers::all_peers();
    let cards_h: i32 = peers
        .iter()
        .take(peer_count)
        .map(|p| {
            px(DEVID_CARD_H
                + if p.received_paths.is_empty() {
                    0
                } else {
                    DEVID_CARD_EXTRA_H
                })
        })
        .sum::<i32>()
        + (peer_count as i32 - 1) * px(DEVID_GAP_Y);
    px(DEVID_OFFSET_Y) + cards_h + px(12)
}

unsafe fn start_drag(hwnd: HWND) {
    if ANIM_ON.swap(false, Ordering::SeqCst) {
        KillTimer(hwnd, ANIM_TIMER);
    }

    cancel_restore_tuck();
    let size = (
        WIN_SIZE[0].load(Ordering::SeqCst),
        WIN_SIZE[1].load(Ordering::SeqCst),
    );
    let pos = (
        WIN_POS[0].load(Ordering::SeqCst),
        WIN_POS[1].load(Ordering::SeqCst),
    );
    crate::float::drag_start(crate::float::cursor(), pos, size);
    SetCapture(hwnd);
}

unsafe fn draw_drop(hdc: HDC, vw: i32, vh: i32) {
    if hdc.is_null() || vw <= 0 {
        return;
    }
    let dpi = DPI.load(Ordering::SeqCst).max(96) as i32;
    let px = |v: i32| v * dpi / 96;

    let rc = RECT {
        left: 0,
        top: 0,
        right: vw,
        bottom: vh,
    };
    let bg = CreateSolidBrush(COL_BG);
    FillRect(hdc, &rc, bg);
    DeleteObject(bg as _);
    SetBkMode(hdc, TRANSPARENT as i32);

    ui_draw::round_stroke(
        hdc,
        px(1),
        px(1),
        vw - px(1),
        vh - px(1),
        px(crate::ui::theme::RADIUS - 2),
        COL_BORDER,
        px(1),
    );

    // Top icon area (keep original)
    let cxx = px(54);
    let cyy = px(54);
    let r = px(32);
    ui_draw::circle(hdc, cxx, cyy, r, COL_ICON_BG);

    let apen = CreatePen(0, px(3).max(1), COL_ACCENT);
    let old = SelectObject(hdc, apen as _);
    let shaft = [
        POINT {
            x: cxx,
            y: cyy - px(13),
        },
        POINT {
            x: cxx,
            y: cyy + px(4),
        },
    ];
    Polyline(hdc, shaft.as_ptr(), 2);
    let head = [
        POINT {
            x: cxx - px(7),
            y: cyy - px(3),
        },
        POINT {
            x: cxx,
            y: cyy + px(4),
        },
        POINT {
            x: cxx + px(7),
            y: cyy - px(3),
        },
    ];
    Polyline(hdc, head.as_ptr(), 3);
    let tray = [
        POINT {
            x: cxx - px(11),
            y: cyy + px(11),
        },
        POINT {
            x: cxx + px(11),
            y: cyy + px(11),
        },
    ];
    Polyline(hdc, tray.as_ptr(), 2);
    SelectObject(hdc, old);
    DeleteObject(apen as _);

    let left = px(102);
    let right = vw - px(16);

    let f_title = font(4, px(16), FW_BOLD as i32);
    let old = SelectObject(hdc, f_title as _);
    SetTextColor(hdc, COL_MAIN);
    let mut r1 = RECT {
        left,
        top: px(30),
        right: vw - px(38),
        bottom: px(58),
    };
    let title = if crate::peers::all_peers().is_empty() {
        "等待附近设备"
    } else {
        "把文件拖进这里"
    };
    let t1: Vec<u16> = title.encode_utf16().collect();
    DrawTextW(
        hdc,
        t1.as_ptr(),
        t1.len() as i32,
        &mut r1,
        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
    );
    SelectObject(hdc, old);

    let peers = crate::peers::all_peers();
    let mut cursor = POINT { x: 0, y: 0 };
    let cursor_valid = GetCursorPos(&mut cursor) != 0;
    let cursor_x = cursor.x - WIN_POS[0].load(Ordering::SeqCst);
    let cursor_y = cursor.y - WIN_POS[1].load(Ordering::SeqCst);
    let sub = if crate::peers::all_peers().is_empty() {
        "请在同一局域网打开华为分享或 LocalSend"
    } else {
        "拖入文件发送 · 右键设备卡片可发送剪贴板"
    };
    let f_sub = font(5, px(12), FW_NORMAL as i32);
    let old = SelectObject(hdc, f_sub as _);
    SetTextColor(hdc, COL_SUB);
    let mut r2 = RECT {
        left,
        top: px(58),
        right,
        bottom: px(82),
    };
    let t2: Vec<u16> = sub.encode_utf16().collect();
    DrawTextW(
        hdc,
        t2.as_ptr(),
        t2.len() as i32,
        &mut r2,
        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
    );
    SelectObject(hdc, old);

    // Device cards area (new)
    let mut card_y = px(DEVID_OFFSET_Y);

    for peer in &peers {
        let has_btns = !peer.received_paths.is_empty();
        let cy = card_y;
        let card_w = vw - px(16);
        let card_h = px(DEVID_CARD_H + if has_btns { DEVID_CARD_EXTRA_H } else { 0 });
        let cx = px(8);
        card_y = cy + card_h + px(DEVID_GAP_Y);
        let hovered = cursor_valid
            && cursor_x >= cx
            && cursor_x < cx + card_w
            && cursor_y >= cy
            && cursor_y < cy + card_h;

        // Card background (fill + 1px stroke)
        ui_draw::round_fill_stroke(
            hdc,
            cx,
            cy,
            cx + card_w,
            cy + card_h,
            px(crate::ui::theme::RADIUS - 2),
            if hovered {
                crate::ui::theme::HOVER
            } else if peer.accepts {
                COL_BG
            } else {
                COL_SUB
            },
            if hovered { COL_ACCENT } else { COL_BORDER },
        );

        // Device icon on a soft circular badge
        let icon_cx = cx + px(34);
        let icon_cy = cy + card_h / 2;
        let icon_size = px(30);
        let icon_color = if peer.accepts { COL_ACCENT } else { COL_SUB };
        ui_draw::circle(hdc, icon_cx, icon_cy, px(22), crate::ui::theme::ICON_BG);
        let kind = peer.kind.to_ascii_lowercase();
        if kind.contains("computer") || kind == "pc" {
            ui_draw::computer_icon(hdc, icon_cx, icon_cy, icon_size, icon_color);
        } else if kind.contains("tablet") {
            ui_draw::tablet_icon(hdc, icon_cx, icon_cy, icon_size, icon_color);
        } else {
            ui_draw::phone_icon(hdc, icon_cx, icon_cy, icon_size, icon_color);
        }

        // Device name and protocol label
        let mut f_name = DROP_NAME_FONT.load(Ordering::SeqCst) as *mut std::ffi::c_void;
        if f_name.is_null() {
            f_name = crate::ui::font::ui(px(15), FW_BOLD as i32);
            DROP_NAME_FONT.store(f_name as isize, Ordering::SeqCst);
        }
        let old = SelectObject(hdc, f_name as _);
        let name_color = if crate::peers::online(peer) {
            COL_MAIN
        } else {
            COL_SUB
        };
        SetTextColor(hdc, name_color);
        let base_h = px(DEVID_CARD_H);
        let mut r_name = RECT {
            left: cx + px(76),
            top: cy + px(6),
            right: cx + card_w - px(36),
            bottom: cy + px(61),
        };
        let protocol = match peer.protocol {
            crate::peers::PeerProtocol::HuaweiShare => "华为分享",
            crate::peers::PeerProtocol::LocalSend => "LocalSend",
        };
        let name_utf16: Vec<u16> = peer.name.encode_utf16().collect();
        DrawTextW(
            hdc,
            name_utf16.as_ptr(),
            name_utf16.len() as i32,
            &mut r_name,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | 0x0000_8000,
        );
        SelectObject(hdc, old);

        let protocol_font = font(5, px(11), FW_NORMAL as i32);
        let old_protocol = SelectObject(hdc, protocol_font as _);
        SetTextColor(hdc, COL_SUB);
        let mut r_protocol = RECT {
            left: cx + px(76),
            top: cy + px(56),
            right: cx + card_w - px(36),
            bottom: cy + px(78),
        };
        let protocol_utf16: Vec<u16> = protocol.encode_utf16().collect();
        DrawTextW(
            hdc,
            protocol_utf16.as_ptr(),
            protocol_utf16.len() as i32,
            &mut r_protocol,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        SelectObject(hdc, old_protocol);

        // Transmission state indicator (colored dot + error text)
        // COL_MEDIA=green, COL_ACCENT=blue(BGR), COL_ERROR=red(BGR)
        let trans_state = &peer.trans_state;
        let blink_visible = (crate::clock::now_millis() / 500) % 2 == 0;
        let rejected = peer.protocol == crate::peers::PeerProtocol::HuaweiShare
            && crate::peers::verdict(&peer.host) == Some(crate::peers::Verdict::Closed);
        let (dot_color, draw_dot, status_text, status_color) = if !crate::peers::online(peer) {
            (COL_HINT, true, Some("离线"), COL_SUB)
        } else if rejected {
            (COL_ASK, true, Some("已拒绝"), COL_ASK)
        } else {
            match &trans_state {
                TransState::Online => (COL_MEDIA, true, None, COL_SUB),
                TransState::WaitReceive => (COL_ACCENT, true, Some("等待接收"), COL_ACCENT),
                TransState::Transferring => (COL_ACCENT, blink_visible, Some("传输中"), COL_ACCENT),
                TransState::Error => (COL_ERROR, true, Some("发送失败"), COL_ERROR),
            }
        };
        let dot_x = cx + card_w - px(14);
        let dot_y = cy + base_h / 2;
        let dot_r = px(6);
        if draw_dot {
            ui_draw::circle(hdc, dot_x, dot_y, dot_r, dot_color);
        }

        if let Some(status) = status_text {
            let f_err = font(6, px(12), FW_BOLD as i32);
            let old_err = SelectObject(hdc, f_err as _);
            SetTextColor(hdc, status_color);
            let mut r_err = RECT {
                left: cx + card_w - px(104),
                top: dot_y - px(12),
                right: dot_x - px(14),
                bottom: dot_y + px(12),
            };
            let text_utf16: Vec<u16> = status.encode_utf16().collect();
            DrawTextW(
                hdc,
                text_utf16.as_ptr(),
                text_utf16.len() as i32,
                &mut r_err,
                DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
            );
            SelectObject(hdc, old_err);
        }

        // Received-file actions: separate, balanced buttons beneath the device row.
        if has_btns {
            let area_top = cy + base_h + px(7);
            let area_bottom = cy + card_h - px(8);
            let gap = px(7);
            let inner_left = cx + px(12);
            let inner_right = cx + card_w - px(12);
            let btn_w = (inner_right - inner_left - gap * 2) / 3;
            let labels = ["打开文件", "打开文件夹", "好"];
            let f_btn = font(5, px(12), FW_BOLD as i32);
            let old_btn = SelectObject(hdc, f_btn as _);
            for (bi, label) in labels.iter().enumerate() {
                let x1 = inner_left + bi as i32 * (btn_w + gap);
                let y1 = area_top;
                let x2 = x1 + btn_w;
                let y2 = area_bottom;
                let active = cursor_valid
                    && cursor_x >= x1
                    && cursor_x < x2
                    && cursor_y >= y1
                    && cursor_y < y2;
                let fill = if active { 0x00D8_EEFF } else { 0x00EB_F5FF };
                ui_draw::round_fill_stroke(
                    hdc,
                    x1,
                    y1,
                    x2,
                    y2,
                    px(9),
                    fill,
                    if active { 0x00B4_D7FF } else { 0x00D5_E8FA },
                );
                SetTextColor(hdc, if bi == 2 { COL_SUB } else { 0x0060_8AC0 });
                let mut r_btn = RECT {
                    left: x1 + px(2),
                    top: y1,
                    right: x2 - px(2),
                    bottom: y2,
                };
                let btn_utf16: Vec<u16> = label.encode_utf16().collect();
                DrawTextW(
                    hdc,
                    btn_utf16.as_ptr(),
                    btn_utf16.len() as i32,
                    &mut r_btn,
                    DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                );
            }
            SelectObject(hdc, old_btn);
        }
    }

    let f_close = font(6, px(12), FW_NORMAL as i32);
    let old = SelectObject(hdc, f_close as _);
    SetTextColor(hdc, if hover_cancel() { COL_MAIN } else { COL_HINT });
    let (x1, y1, x2, y2) = close_rect(vw);
    let mut r4 = RECT {
        left: x1,
        top: y1,
        right: x2,
        bottom: y2,
    };
    let t4: Vec<u16> = "✕".encode_utf16().collect();
    DrawTextW(
        hdc,
        t4.as_ptr(),
        t4.len() as i32,
        &mut r4,
        DT_CENTER | DT_SINGLELINE | DT_VCENTER,
    );
    SelectObject(hdc, old);
}

unsafe fn handle_drop(hdrop: *mut std::ffi::c_void, device_index: Option<usize>) {
    let t_drop = std::time::Instant::now();
    let count = DragQueryFileW(hdrop, u32::MAX, std::ptr::null_mut(), 0);

    crate::tray::log_line(&format!("[drop] 收到 {count} 个路径"));
    let mut paths: Vec<std::path::PathBuf> = Vec::with_capacity(count as usize);

    let mut buf = vec![0u16; 32768];
    for i in 0..count {
        let written = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32);
        if written > 0 {
            paths.push(std::path::PathBuf::from(String::from_utf16_lossy(
                &buf[..written as usize],
            )));
        }
    }
    DragFinish(hdrop);
    crate::tray::log_line(&format!(
        "[drop] 取完路径 {} 个，耗时 {} ms",
        paths.len(),
        t_drop.elapsed().as_millis()
    ));
    if paths.is_empty() {
        return;
    }

    let targets = if let Some(idx) = device_index {
        let peers = crate::peers::all_peers();
        if idx < peers.len() {
            vec![peers[idx].clone()]
        } else {
            return;
        }
    } else {
        // Empty index means send to all online devices
        crate::peers::all_peers()
    };

    if targets.is_empty() {
        crate::tray::alert(
            "没有在线设备",
            "当前没有检测到在线设备。\n\n\
             请在手机上打开「华为分享」并保持亮屏，\
             等浮窗里出现设备卡片后再拖入文件。",
        );
        return;
    }

    crate::tray::log_line(&format!(
        "[drop] 目标已定（{} 台：{}），准备发送，累计 {} ms",
        targets.len(),
        targets
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join("、"),
        t_drop.elapsed().as_millis()
    ));

    let count = targets.len();
    if let Err(e) = crate::dispatch::send_many(targets, paths, crate::tray::device_name()) {
        crate::tray::alert("发送失败", &e);
    } else if count > 1 {
        crate::tray::log_line(&format!("[drop] 已并发发往 {count} 台设备"));
    }
}

pub fn toggle_drop() {
    if phase() != Phase::Hidden {
        with_model(|m| {
            m.pinned = false;
            m.phase = Phase::Hidden;
        });

        HIDE_NOW.store(true, Ordering::SeqCst);
        return;
    }
    HIDE_NOW.store(false, Ordering::SeqCst);
    show_drop_panel();
}

pub fn hide_drop() {
    with_model(|m| {
        m.pinned = false;
        m.phase = Phase::Hidden;
    });
    HIDE_NOW.store(true, Ordering::SeqCst);
}

pub fn show_drop() {
    if phase() == Phase::Hidden {
        HIDE_NOW.store(false, Ordering::SeqCst);
        show_drop_panel();
    } else {
        REVEAL.store(true, Ordering::SeqCst);
        ensure_thread();
        arm_timer();
    }
    with_model(|m| {
        m.phase = Phase::Active;
        m.panel = Panel::Drop;
        m.pinned = false;
    });
    hold_expanded_for(RESTORE_HOLD_MS);
    arm_restore_tuck();
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            BeginPaint(hwnd, &mut ps);
            EndPaint(hwnd, &ps);
            0
        }
        WM_TIMER => {
            if wparam == ANIM_TIMER {
                anim_tick(hwnd);
                return 0;
            }

            if wparam == PEER_EXPIRY_TIMER_ID {
                crate::peers::expire_offline();
                return 0;
            }

            if parked_edge() != crate::float::Edge::None && VISIBLE.load(Ordering::SeqCst) {
                let edge = parked_edge();
                let w = WIN_SIZE[0].load(Ordering::SeqCst);
                let h = WIN_SIZE[1].load(Ordering::SeqCst);
                let (x, y) = (
                    WIN_POS[0].load(Ordering::SeqCst),
                    WIN_POS[1].load(Ordering::SeqCst),
                );
                let tucked = crate::float::tucked_pos(edge, x, y, w, h, crate::float::PEEK);
                if (x, y) == tucked && !crate::float::is_dragging() {
                    let (mx, my) = crate::float::cursor();
                    let hit_strip = match edge {
                        crate::float::Edge::Left => {
                            mx >= x && mx < x + crate::float::PEEK && my >= y && my < y + h
                        }
                        crate::float::Edge::Right => {
                            mx >= x + w - crate::float::PEEK && mx < x + w && my >= y && my < y + h
                        }
                        crate::float::Edge::Top => {
                            my >= y && my < y + crate::float::PEEK && mx >= x && mx < x + w
                        }
                        crate::float::Edge::Bottom => {
                            my >= y + h - crate::float::PEEK && my < y + h && mx >= x && mx < x + w
                        }
                        crate::float::Edge::None => false,
                    };
                    if hit_strip {
                        show_expanded_keeping_edge(hwnd);
                        cancel_restore_tuck();
                    }
                }
            }

            if HIDE_NOW.swap(false, Ordering::SeqCst) {
                cancel_restore_tuck();
                with_model(|m| m.restore = None);
                cancel_hold();
                FADE.store(0, Ordering::SeqCst);
                FADE_TO.store(0, Ordering::SeqCst);
                if VISIBLE.swap(false, Ordering::SeqCst) {
                    ShowWindow(hwnd, SW_HIDE);
                    repaint_strip();
                }
                disarm_timer();
            }

            let now = now_ms();
            let view_dirty = with_model(|m| std::mem::replace(&mut m.view_dirty, false));
            let carousel_changed = tick_carousel(now);

            let stale = now.wrapping_sub(LAST_REFRESH_MS.load(Ordering::SeqCst)) >= 1000;
            let target_changed =
                if stale || crate::peers::revision() != LAST_TARGET_REV.load(Ordering::SeqCst) {
                    LAST_REFRESH_MS.store(now, Ordering::SeqCst);
                    refresh_target_view()
                } else {
                    false
                };
            let peers = crate::peers::all_peers();
            let tucked = tucked_edge().is_some();
            let glow_changed = tick_peer_glow(
                now,
                &peers,
                tucked && VISIBLE.load(Ordering::SeqCst) && phase() != Phase::Hidden,
            );
            let dpi = DPI.load(Ordering::SeqCst).max(96) as i32;
            let new_ch = calc_drop_height(peers.len(), dpi);
            let prev_ch = WIN_SIZE[1].load(Ordering::SeqCst);
            // A height change at the top edge would expose part of a tucked card.
            let resized = !tucked && !ANIM_ON.load(Ordering::SeqCst) && new_ch != prev_ch;
            if resized {
                let cw = WIN_SIZE[0].load(Ordering::SeqCst);
                WIN_SIZE[1].store(new_ch, Ordering::SeqCst);
                set_canvas(Canvas::new(cw, new_ch));
                let wx = WIN_POS[0].load(Ordering::SeqCst);
                let wy = WIN_POS[1].load(Ordering::SeqCst);
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    wx,
                    wy,
                    cw,
                    new_ch,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }

            let mut state = phase();

            if matches!(state, Phase::Done | Phase::Failed) {
                let t = done_at();
                if t != 0 && now.saturating_sub(t) > RESTORE_HOLD_MS {
                    let back = with_model(|m| {
                        m.done_at = 0;
                        m.restore.take()
                    });
                    let keep_panel = after_done(back) == After::DropPanel;
                    with_model(|m| {
                        if keep_panel {
                            m.panel = Panel::Drop;
                            m.pinned = true;
                            m.phase = Phase::Active;
                            m.hover_cancel = false;
                        } else {
                            m.phase = Phase::Hidden;
                        }
                    });
                    FADE_TO.store(if keep_panel { 255 } else { 0 }, Ordering::SeqCst);
                    state = phase();
                    if keep_panel {
                        ensure_thread();
                        arm_timer();
                    }
                }
            }

            if state != Phase::Hidden && !VISIBLE.load(Ordering::SeqCst) {
                if STARTUP_RESTORE.swap(false, Ordering::SeqCst) {
                    arm_restore_tuck();
                } else if parked_edge() != crate::float::Edge::None {
                    show_expanded_keeping_edge(hwnd);
                    arm_restore_tuck();
                } else {
                    show_expanded(hwnd);
                }
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                VISIBLE.store(true, Ordering::SeqCst);
                FADE.store(0, Ordering::SeqCst);
                FADE_TO.store(255, Ordering::SeqCst);
            }

            let inside = cursor_inside();
            let was_inside = CURSOR_INSIDE.swap(inside, Ordering::SeqCst);
            if inside
                && !busy_transfer()
                && !crate::float::is_dragging()
                && panel() == Panel::Drop
                && VISIBLE.load(Ordering::SeqCst)
                && phase() != Phase::Hidden
            {
                if tucked_edge().is_some() {
                    cancel_restore_tuck();
                } else {
                    arm_restore_tuck();
                }
            } else if was_inside
                && !busy_transfer()
                && !crate::float::is_dragging()
                && panel() == Panel::Drop
                && VISIBLE.load(Ordering::SeqCst)
                && phase() != Phase::Hidden
            {
                arm_restore_tuck();
            }

            if restore_tuck_due() {
                cancel_restore_tuck();

                if !busy_transfer()
                    && !crate::float::is_dragging()
                    && !inside
                    && panel() == Panel::Drop
                    && VISIBLE.load(Ordering::SeqCst)
                    && phase() != Phase::Hidden
                {
                    start_restore_tuck(hwnd);
                }
            }

            let cur = FADE.load(Ordering::SeqCst);
            let to = FADE_TO.load(Ordering::SeqCst);
            let next = if cur < to {
                (cur + FADE_STEP).min(to)
            } else if cur > to {
                cur.saturating_sub(FADE_STEP).max(to)
            } else {
                cur
            };
            if next != cur {
                FADE.store(next, Ordering::SeqCst);
            }

            if next == 0 {
                if state == Phase::Hidden && VISIBLE.swap(false, Ordering::SeqCst) {
                    ShowWindow(hwnd, SW_HIDE);
                    if TIMER_ON.swap(false, Ordering::SeqCst) {
                        KillTimer(hwnd, TIMER_ID);
                    }
                }
            }

            let pct = pct();
            let sp = speed_kb();
            let mode = panel() as u8;
            let prev_state = LAST_STATE.swap(state.code(), Ordering::SeqCst);
            let prev_pct = LAST_PCT.swap(pct, Ordering::SeqCst);
            let prev_sp = LAST_SPEED.swap(sp, Ordering::SeqCst);
            let prev_mode = LAST_MODE.swap(mode, Ordering::SeqCst);

            let hover = cursor_hover_hit();
            let prev_hover = set_hover_cancel(hover);
            let prev_alpha = LAST_ALPHA.swap(next, Ordering::SeqCst);

            if state == Phase::Hidden {
                if VISIBLE.load(Ordering::SeqCst) && FADE_TO.load(Ordering::SeqCst) != 0 {
                    FADE_TO.store(0, Ordering::SeqCst);
                }
            } else if prev_state != state.code()
                || prev_pct != pct
                || prev_sp != sp
                || prev_hover != hover
                || prev_mode != mode
                || prev_alpha != next
                || view_dirty
                || carousel_changed
                || target_changed
                || resized
                || glow_changed
            {
                commit(hwnd);
            }
            tuck_tick(hwnd);
            if REVEAL.swap(false, Ordering::SeqCst) {
                reveal_now(hwnd);
            }
            0
        }
        WM_MOUSEMOVE => {
            if crate::float::is_dragging() {
                if let Some((nx, ny, _)) = crate::float::drag_update(crate::float::cursor()) {
                    move_to(hwnd, nx, ny);
                }
                return 0;
            }
            let (x, y) = (lo_word(lparam), lo_word(lparam >> 16));
            let hit = hit_test(x, y);
            let inside = hit != Hit::None;
            let was_inside = CURSOR_INSIDE.swap(inside, Ordering::SeqCst);
            if was_inside && !inside && panel() == Panel::Drop && phase() != Phase::Hidden {
                arm_restore_tuck();
            }
            let hover_changed =
                LAST_HOVER_HIT.swap(hit_encode(hit), Ordering::SeqCst) != hit_encode(hit);

            if set_hover_cancel(inside) != inside || (panel() == Panel::Drop && hover_changed) {
                commit(hwnd);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = (lo_word(lparam), lo_word(lparam >> 16));
            let hit = hit_test(x, y);
            LAST_DOWN_HIT.store(hit_encode(hit), Ordering::SeqCst);
            match hit {
                Hit::Close => hide_idle(),
                Hit::Cancel => request_cancel(),
                Hit::Device(_) | Hit::OpenFile(_) | Hit::OpenFolder(_) | Hit::OkBtn(_) => {}
                Hit::None => {
                    if phase() != Phase::Hidden {
                        start_drag(hwnd);
                    }
                }
            }
            0
        }
        WM_RBUTTONUP => {
            if panel() == Panel::Drop && phase() != Phase::Hidden {
                let mut point = POINT { x: 0, y: 0 };
                let target =
                    if GetCursorPos(&mut point) != 0 && ScreenToClient(hwnd, &mut point) == 1 {
                        let index = match hit_test(point.x, point.y) {
                            Hit::Device(index)
                            | Hit::OpenFile(index)
                            | Hit::OpenFolder(index)
                            | Hit::OkBtn(index) => Some(index),
                            _ => None,
                        };
                        index.and_then(|i| crate::peers::all_peers().get(i).cloned())
                    } else {
                        None
                    };
                if let Some(peer) = target {
                    crate::tray::send_clipboard_to(hwnd, peer);
                } else {
                    crate::tray::send_clipboard_all_online(hwnd);
                }
            }
            0
        }
        WM_LBUTTONDBLCLK => {
            if LAST_DOWN_HIT.load(Ordering::SeqCst) == 0u32 {
                crate::tray::open_or_pick_dest(hwnd);
            }
            0
        }
        WM_DROPFILES => {
            if panel() == Panel::Drop {
                // 取光标位置换算成客户区坐标，判断落在哪个设备卡片
                let mut pt = POINT { x: 0, y: 0 };
                let mut device_index: Option<usize> = None;
                if GetCursorPos(&mut pt) != 0 {
                    let mut local = pt;
                    if ScreenToClient(hwnd, &mut local) == 1 {
                        let hit = hit_test(local.x, local.y);
                        if let Hit::Device(i) = hit {
                            device_index = Some(i);
                        }
                    }
                }
                handle_drop(wparam as *mut std::ffi::c_void, device_index);
            }
            0
        }
        WM_LBUTTONUP => {
            if crate::float::is_dragging() {
                finish_drag(hwnd);
                ReleaseCapture();
            } else {
                // Click completed over the same target as button-down
                let (x, y) = (lo_word(lparam), lo_word(lparam >> 16));
                let hit = hit_test(x, y);
                if hit_encode(hit) == LAST_DOWN_HIT.load(Ordering::SeqCst) {
                    match hit {
                        Hit::OpenFile(i) => run_card_action(i, CardAction::OpenFile),
                        Hit::OpenFolder(i) => run_card_action(i, CardAction::OpenFolder),
                        Hit::OkBtn(i) => run_card_action(i, CardAction::Dismiss),
                        _ => {}
                    }
                }
                LAST_DOWN_HIT.store(0, Ordering::SeqCst);
            }
            0
        }
        WM_CAPTURECHANGED => {
            if crate::float::is_dragging() {
                finish_drag(hwnd);
            }
            0
        }
        WM_DPICHANGED => {
            let dpi = ((wparam >> 16) & 0xFFFF) as i32;
            resize_for_dpi(hwnd, dpi, lparam);
            0
        }
        WM_ERASEBKGND => 1,
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_codes_roundtrip() {
        for p in [
            Phase::Hidden,
            Phase::Active,
            Phase::Done,
            Phase::Waiting,
            Phase::Failed,
        ] {
            assert_eq!(Phase::from_code(p.code()), p);
        }
        assert_eq!(Phase::from_code(9), Phase::Hidden, "未知值一律当隐藏");
    }

    #[test]
    fn state_numbers_stay_stable() {
        assert_eq!(Phase::Hidden.code(), 0);
        assert_eq!(Phase::Active.code(), 1);
        assert_eq!(Phase::Done.code(), 2);
        assert_eq!(Phase::Waiting.code(), 3);
        assert_eq!(Phase::Failed.code(), 4);
    }

    #[test]
    fn parked_edge_survives_take() {
        park(crate::float::Edge::Right);
        assert_eq!(parked_edge(), crate::float::Edge::Right);
        assert_eq!(unpark(), crate::float::Edge::Right);
        assert_eq!(
            parked_edge(),
            crate::float::Edge::None,
            "取走后就不再是最外层"
        );
        park(crate::float::Edge::None);
    }

    #[test]
    fn done_goes_back_to_where_it_came_from() {
        assert_eq!(
            after_done(Some(Restore {
                panel: Panel::Drop,
                pinned: true
            })),
            After::DropPanel
        );

        assert_eq!(
            after_done(Some(Restore {
                panel: Panel::Progress,
                pinned: false
            })),
            After::Hidden
        );

        assert_eq!(after_done(None), After::Hidden);
    }

    #[test]
    fn restore_countdown_fires_once() {
        cancel_restore_tuck();
        assert!(!restore_tuck_due(), "没起倒计时时不该触发");

        arm_restore_tuck();
        assert!(!restore_tuck_due(), "刚起时还没到期");

        with_edge(|s| s.restore_at = now_ms().wrapping_sub(10));
        assert!(restore_tuck_due(), "过期应当触发");
        assert!(!restore_tuck_due(), "触发一次后必须清掉，不能连发");
    }

    #[test]
    fn hold_window_expires() {
        cancel_hold();
        assert!(!hold_expanded());

        hold_expanded_for(RESTORE_HOLD_MS);
        assert!(hold_expanded());

        with_edge(|s| s.hold_until = now_ms().wrapping_sub(1));
        assert!(!hold_expanded(), "过了期限就不再强制展开");
        cancel_hold();
    }
}
