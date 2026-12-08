//! Camera preview helpers: YUY2 conversion and framebuffer blit.

use crate::console::{self, Color};

const PREVIEW_W: usize = 320;
const PREVIEW_H: usize = 240;

/// Draw a moving test pattern into the upper-right of the framebuffer.
/// Used when a UVC device is present but isochronous streaming is not yet wired,
/// and for `camera snap` bring-up.
pub fn draw_test_frame(tick: u64) {
    let mut guard = console::CONSOLE.lock();
    let Some(console) = guard.as_mut() else {
        return;
    };
    let fb_w = console.info().width;
    let fb_h = console.info().height;
    let origin_x = fb_w.saturating_sub(PREVIEW_W + 8);
    let origin_y = 8;
    let phase = (tick as usize).wrapping_mul(3);

    for y in 0..PREVIEW_H.min(fb_h.saturating_sub(origin_y)) {
        for x in 0..PREVIEW_W.min(fb_w.saturating_sub(origin_x)) {
            let r = ((x + phase) % 256) as u8;
            let g = ((y + phase / 2) % 256) as u8;
            let b = (((x + y) / 2 + phase) % 256) as u8;
            console.put_pixel_pub(origin_x + x, origin_y + y, Color { r, g, b });
        }
    }
    // Border
    for x in 0..PREVIEW_W.min(fb_w.saturating_sub(origin_x)) {
        console.put_pixel_pub(origin_x + x, origin_y, Color::CYAN);
        console.put_pixel_pub(
            origin_x + x,
            origin_y + PREVIEW_H.min(fb_h.saturating_sub(origin_y)).saturating_sub(1),
            Color::CYAN,
        );
    }
}

/// Convert a YUY2 (YUYV) frame into RGB and blit at (origin_x, origin_y).
#[allow(dead_code)]
pub fn blit_yuy2(frame: &[u8], width: usize, height: usize, origin_x: usize, origin_y: usize) {
    let mut guard = console::CONSOLE.lock();
    let Some(console) = guard.as_mut() else {
        return;
    };
    let fb_w = console.info().width;
    let fb_h = console.info().height;
    for y in 0..height {
        if origin_y + y >= fb_h {
            break;
        }
        for x in (0..width).step_by(2) {
            let i = (y * width + x) * 2;
            if i + 3 >= frame.len() {
                return;
            }
            let y0 = frame[i] as i32;
            let u = frame[i + 1] as i32 - 128;
            let y1 = frame[i + 2] as i32;
            let v = frame[i + 3] as i32 - 128;
            let (r0, g0, b0) = yuv_to_rgb(y0, u, v);
            let (r1, g1, b1) = yuv_to_rgb(y1, u, v);
            if origin_x + x < fb_w {
                console.put_pixel_pub(origin_x + x, origin_y + y, Color { r: r0, g: g0, b: b0 });
            }
            if origin_x + x + 1 < fb_w {
                console.put_pixel_pub(
                    origin_x + x + 1,
                    origin_y + y,
                    Color { r: r1, g: g1, b: b1 },
                );
            }
        }
    }
}

fn yuv_to_rgb(y: i32, u: i32, v: i32) -> (u8, u8, u8) {
    let c = y - 16;
    let r = (298 * c + 409 * v + 128) >> 8;
    let g = (298 * c - 100 * u - 208 * v + 128) >> 8;
    let b = (298 * c + 516 * u + 128) >> 8;
    (
        r.clamp(0, 255) as u8,
        g.clamp(0, 255) as u8,
        b.clamp(0, 255) as u8,
    )
}
