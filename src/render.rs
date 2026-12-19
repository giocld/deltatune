use crate::config::Settings;
use crate::display::{Display, Slot};
use crate::font::Fonts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutSize {
    pub width: u32,
    pub height: u32,
}

pub fn logical_size(display: &Display, settings: &Settings, fonts: &Fonts) -> LayoutSize {
    let scale = settings.scale_factor.max(1);
    let text_width = display.window_text_width();
    let edge = (settings.padding_x() + settings.outline_px()) * scale;
    let width = (text_width * scale as f32).ceil() as i32 + edge * 2;
    let height = (fonts.line_height + settings.padding_y() * 2) * scale;
    LayoutSize {
        width: width.max(1) as u32,
        height: height.max(1) as u32,
    }
}

#[inline]
fn blend(buf: &mut [u8], width: u32, height: u32, x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 || a == 0 {
        return;
    }
    let idx = ((y as u32 * width + x as u32) * 4) as usize;
    let sa = a as u32;
    let inv = 255 - sa;
    let dr = buf[idx + 2] as u32;
    let dg = buf[idx + 1] as u32;
    let db = buf[idx] as u32;
    let da = buf[idx + 3] as u32;
    buf[idx + 2] = ((r as u32 * sa + dr * inv) / 255) as u8;
    buf[idx + 1] = ((g as u32 * sa + dg * inv) / 255) as u8;
    buf[idx] = ((b as u32 * sa + db * inv) / 255) as u8;
    buf[idx + 3] = (sa + da * inv / 255) as u8;
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
    buf: &mut [u8],
    width: u32,
    height: u32,
    fonts: &Fonts,
    text: &str,
    start_x: i32,
    start_y: i32,
    scale: i32,
    color_rgb: (u8, u8, u8),
    alpha: u8,
) {
    let (r, g, b) = color_rgb;
    let mut cursor_x = start_x;
    for ch in text.chars() {
        let Some((font_idx, glyph)) = fonts.resolve(ch) else { continue };
        let font = fonts.font(font_idx);
        if glyph.width > 0 && glyph.height > 0 && alpha > 0 {
            let dest_x0 = cursor_x + glyph.x_offset * scale;
            let dest_y0 = start_y + glyph.y_offset * scale;
            let gw = (glyph.width as i32) * scale;
            let gh = (glyph.height as i32) * scale;
            for dy in 0..gh {
                let py = dest_y0 + dy;
                if py < 0 || py >= height as i32 {
                    continue;
                }
                let sy = glyph.y + (dy / scale) as u32;
                for dx in 0..gw {
                    let px = dest_x0 + dx;
                    if px < 0 || px >= width as i32 {
                        continue;
                    }
                    let sx = glyph.x + (dx / scale) as u32;
                    let cov = font.alpha_at(sx, sy);
                    if cov == 0 {
                        continue;
                    }
                    let a = ((cov as u32 * alpha as u32) / 255) as u8;
                    blend(buf, width, height, px, py, r, g, b, a);
                }
            }
        }
        cursor_x += glyph.x_advance * scale;
    }
}

fn draw_background(
    buf: &mut [u8],
    width: u32,
    height: u32,
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    radius: i32,
    r: u8,
    g: u8,
    b: u8,
    a: u8,
) {
    if w <= 0 || h <= 0 || a == 0 {
        return;
    }
    let r2 = radius * radius;
    for yy in 0..h {
        let py = y0 + yy;
        if py < 0 || py >= height as i32 {
            continue;
        }
        for xx in 0..w {
            let px = x0 + xx;
            if px < 0 || px >= width as i32 {
                continue;
            }
            let inside = if radius <= 0 {
                true
            } else {
                let dx = (radius - xx - 1).max(xx - (w - radius));
                let dy = (radius - yy - 1).max(yy - (h - radius));
                dx <= 0 || dy <= 0 || dx * dx + dy * dy <= r2
            };
            if inside {
                blend(buf, width, height, px, py, r, g, b, a);
            }
        }
    }
}

fn draw_slot(
    buf: &mut [u8],
    width: u32,
    height: u32,
    slot: &Slot,
    settings: &Settings,
    fonts: &Fonts,
    buffer_scale: i32,
) {
    if !slot.is_drawn() {
        return;
    }
    let scale_factor = settings.scale_factor.max(1);
    let scale = scale_factor * buffer_scale;
    let pad_x = settings.padding_x() * scale_factor;
    let pad_y = settings.padding_y() * scale_factor;
    let outline = settings.outline_px() * scale_factor;
    let base_x = (pad_x + outline) as f32;
    let base_y = pad_y as f32;

    let draw_x = (base_x as f32 + slot.offset_x).round() as i32 * buffer_scale;
    let draw_y = (base_y as f32).round() as i32 * buffer_scale;
    let opacity = slot.opacity.clamp(0.0, 1.0);
    let bg_color = settings.effective_background_color();
    let outline_color = settings.effective_outline_color();
    let text_color = settings.effective_text_color();

    if settings.background.enabled {
        let bg_x = ((base_x + slot.offset_x - pad_x as f32).floor() as i32) * buffer_scale;
        let bg_y = ((base_y - pad_y as f32).floor() as i32) * buffer_scale;
        let bg_w = ((slot.text_width * scale_factor as f32 + (pad_x * 2) as f32).ceil() as i32)
            .max(0)
            * buffer_scale;
        let bg_h = ((fonts.line_height + pad_y * 2) * scale_factor) * buffer_scale;
        let radius = (settings.background.corner_radius * scale)
            .min((bg_h.max(0)) / 2);
        let a = ((bg_color.a as f32 / 255.0)
            * opacity
            * settings.window_opacity as f32
            * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
        draw_background(
            buf,
            width,
            height,
            bg_x,
            bg_y,
            bg_w,
            bg_h,
            radius,
            bg_color.r,
            bg_color.g,
            bg_color.b,
            a,
        );
    }

    if settings.outline.enabled && settings.outline.thickness > 0 {
        let a = ((outline_color.a as f32 / 255.0)
            * opacity
            * settings.window_opacity as f32
            * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
        let rgb = (outline_color.r, outline_color.g, outline_color.b);
        let t = settings.outline.thickness;
        for i in -t..=t {
            for j in -t..=t {
                if i == 0 && j == 0 {
                    continue;
                }
                draw_text(
                    buf,
                    width,
                    height,
                    fonts,
                    &slot.text,
                    draw_x + j * scale,
                    draw_y + i * scale,
                    scale,
                    rgb,
                    a,
                );
            }
        }
    }

    let a = ((text_color.a as f32 / 255.0)
        * opacity
        * settings.window_opacity as f32
        * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    draw_text(
        buf,
        width,
        height,
        fonts,
        &slot.text,
        draw_x,
        draw_y,
        scale,
        (text_color.r, text_color.g, text_color.b),
        a,
    );
}

pub fn render(
    buf: &mut [u8],
    width: u32,
    height: u32,
    display: &Display,
    settings: &Settings,
    fonts: &Fonts,
    buffer_scale: i32,
) {
    buf.fill(0);
    draw_slot(buf, width, height, &display.primary, settings, fonts, buffer_scale);
    draw_slot(buf, width, height, &display.secondary, settings, fonts, buffer_scale);
}
