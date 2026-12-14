use windows_sys::Win32::Graphics::Gdi::{
    CreatePen, CreateSolidBrush, DeleteObject, Ellipse, FillRect, GetStockObject, RoundRect,
    SelectObject, HDC, NULL_BRUSH,
};

use windows_sys::Win32::Foundation::RECT;

fn rect_of(x1: i32, y1: i32, x2: i32, y2: i32) -> RECT {
    RECT {
        left: x1,
        top: y1,
        right: x2,
        bottom: y2,
    }
}

pub unsafe fn fill(hdc: HDC, x1: i32, y1: i32, x2: i32, y2: i32, color: u32) {
    let rc = rect_of(x1, y1, x2, y2);
    let brush = CreateSolidBrush(color);
    FillRect(hdc, &rc, brush);
    DeleteObject(brush as _);
}

pub unsafe fn circle(hdc: HDC, cx: i32, cy: i32, r: i32, color: u32) {
    let brush = CreateSolidBrush(color);
    let pen = CreatePen(0, 1, color);
    let ob = SelectObject(hdc, brush as _);
    let op = SelectObject(hdc, pen as _);
    Ellipse(hdc, cx - r, cy - r, cx + r, cy + r);
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    DeleteObject(brush as _);
    DeleteObject(pen as _);
}

pub unsafe fn round_fill(hdc: HDC, x1: i32, y1: i32, x2: i32, y2: i32, radius: i32, color: u32) {
    let brush = CreateSolidBrush(color);
    let pen = CreatePen(0, 1, color);
    let ob = SelectObject(hdc, brush as _);
    let op = SelectObject(hdc, pen as _);
    RoundRect(hdc, x1, y1, x2, y2, radius, radius);
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    DeleteObject(brush as _);
    DeleteObject(pen as _);
}

pub unsafe fn round_stroke(
    hdc: HDC,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    radius: i32,
    color: u32,
    width: i32,
) {
    let pen = CreatePen(0, width.max(1), color);
    let null = GetStockObject(NULL_BRUSH);
    let op = SelectObject(hdc, pen as _);
    let ob = SelectObject(hdc, null);
    RoundRect(hdc, x1, y1, x2, y2, radius, radius);
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    DeleteObject(pen as _);
}

pub unsafe fn circle_stroke(hdc: HDC, cx: i32, cy: i32, r: i32, color: u32, width: i32) {
    let pen = CreatePen(0, width.max(1), color);
    let null = GetStockObject(NULL_BRUSH);
    let op = SelectObject(hdc, pen as _);
    let ob = SelectObject(hdc, null);
    Ellipse(hdc, cx - r, cy - r, cx + r, cy + r);
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    DeleteObject(pen as _);
}

pub unsafe fn round_fill_stroke(
    hdc: HDC,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    radius: i32,
    fill_color: u32,
    stroke: u32,
) {
    let brush = CreateSolidBrush(fill_color);
    let pen = CreatePen(0, 1, stroke);
    let ob = SelectObject(hdc, brush as _);
    let op = SelectObject(hdc, pen as _);
    RoundRect(hdc, x1, y1, x2, y2, radius, radius);
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    DeleteObject(brush as _);
    DeleteObject(pen as _);
}

pub unsafe fn circle_fill_stroke(hdc: HDC, cx: i32, cy: i32, r: i32, fill_color: u32, stroke: u32) {
    let brush = CreateSolidBrush(fill_color);
    let pen = CreatePen(0, 1, stroke);
    let ob = SelectObject(hdc, brush as _);
    let op = SelectObject(hdc, pen as _);
    Ellipse(hdc, cx - r, cy - r, cx + r, cy + r);
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    DeleteObject(brush as _);
    DeleteObject(pen as _);
}

pub unsafe fn hline(hdc: HDC, x1: i32, x2: i32, y: i32, color: u32) {
    fill(hdc, x1, y, x2, y + 1, color);
}

/// Draw a phone icon centered at (cx, cy) with the given size.
/// Draws a rounded rectangle body + a small speaker bar near the top.
pub unsafe fn phone_icon(hdc: HDC, cx: i32, cy: i32, size: i32, color: u32) {
    let w = size * 11 / 20;
    let h = size;
    let r = size / 6;
    let x1 = cx - w / 2;
    let y1 = cy - h / 2;
    let x2 = cx + w / 2;
    let y2 = cy + h / 2;

    // Body outline (rounded rect, no fill)
    round_stroke(hdc, x1, y1, x2, y2, r, color, 1.max(size / 16));

    // Speaker bar near top
    let bar_w = w / 3;
    let bar_y = y1 + size / 8;
    fill(
        hdc,
        cx - bar_w / 2,
        bar_y,
        cx + bar_w / 2,
        bar_y + 1.max(size / 20),
        color,
    );
}

pub unsafe fn tablet_icon(hdc: HDC, cx: i32, cy: i32, size: i32, color: u32) {
    let w = size * 7 / 8;
    let h = size;
    let x1 = cx - w / 2;
    let y1 = cy - h / 2;
    let x2 = cx + w / 2;
    let y2 = cy + h / 2;
    round_stroke(hdc, x1, y1, x2, y2, size / 8, color, 1.max(size / 16));
    fill(
        hdc,
        cx - size / 12,
        y2 - size / 6,
        cx + size / 12,
        y2 - size / 6 + 1.max(size / 20),
        color,
    );
}

pub unsafe fn computer_icon(hdc: HDC, cx: i32, cy: i32, size: i32, color: u32) {
    let w = size;
    let h = size * 2 / 3;
    let x1 = cx - w / 2;
    let y1 = cy - h / 2 - size / 10;
    let x2 = cx + w / 2;
    let y2 = cy + h / 2 - size / 10;
    round_stroke(hdc, x1, y1, x2, y2, size / 10, color, 1.max(size / 16));
    fill(
        hdc,
        cx - size / 16,
        y2,
        cx + size / 16,
        cy + size / 3,
        color,
    );
    fill(
        hdc,
        cx - size / 4,
        cy + size / 3,
        cx + size / 4,
        cy + size / 3 + 1.max(size / 16),
        color,
    );
}
