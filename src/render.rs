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
    let progress_extra = if settings.progress.enabled {
        (settings.progress.gap + settings.progress.height) * scale
    } else {
        0
    };
    let height = (fonts.line_height + settings.padding_y() * 2) * scale + progress_extra;
    LayoutSize {
        width: width.max(1) as u32,
        height: height.max(1) as u32,
    }
}

/// Available text width in font units for the output, or None when the cap is disabled.
pub fn max_text_width(settings: &Settings, min_logical_width: Option<i32>) -> Option<f32> {
    if settings.max_width.is_nan() || settings.max_width <= 0.0 {
        return None;
    }
    let logical_w = min_logical_width? as f32;
    if logical_w.is_nan() || logical_w <= 0.0 {
        return None;
    }
    let scale = settings.scale_factor.max(1) as f32;
    let edge = 2.0 * (settings.padding_x() + settings.outline_px()) as f32 * scale;
    let available = (logical_w * settings.max_width - edge) / scale;
    Some(available.max(1.0))
}

#[inline]
#[allow(clippy::too_many_arguments)]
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
    scale: f64,
    color_rgb: (u8, u8, u8),
    alpha: u8,
    clip_x: Option<(i32, i32)>,
) {
    let (r, g, b) = color_rgb;
    let scale = scale.max(0.01);
    let mut cursor_x = start_x as f64;
    for ch in text.chars() {
        let Some((font_idx, glyph)) = fonts.resolve(ch) else {
            continue;
        };
        let font = fonts.font(font_idx);
        if glyph.width > 0 && glyph.height > 0 && alpha > 0 {
            let dest_x0 = cursor_x.round() as i32 + (glyph.x_offset as f64 * scale).round() as i32;
            let dest_y0 = start_y + (glyph.y_offset as f64 * scale).round() as i32;
            let gw = (glyph.width as f64 * scale).round() as i32;
            let gh = (glyph.height as f64 * scale).round() as i32;
            let horizontally_visible =
                clip_x.is_none_or(|(x0, x1)| dest_x0 + gw > x0 && dest_x0 < x1);
            if horizontally_visible {
                let max_sx = glyph.width as i32 - 1;
                let max_sy = glyph.height as i32 - 1;
                for dy in 0..gh {
                    let py = dest_y0 + dy;
                    if py < 0 || py >= height as i32 {
                        continue;
                    }
                    let sy = glyph.y + ((dy as f64 / scale).floor() as i32).clamp(0, max_sy) as u32;
                    for dx in 0..gw {
                        let px = dest_x0 + dx;
                        if px < 0 || px >= width as i32 {
                            continue;
                        }
                        if let Some((x0, x1)) = clip_x {
                            if px < x0 || px >= x1 {
                                continue;
                            }
                        }
                        let sx =
                            glyph.x + ((dx as f64 / scale).floor() as i32).clamp(0, max_sx) as u32;
                        let cov = font.alpha_at(sx, sy);
                        if cov == 0 {
                            continue;
                        }
                        let a = ((cov as u32 * alpha as u32) / 255) as u8;
                        blend(buf, width, height, px, py, r, g, b, a);
                    }
                }
            }
        }
        cursor_x += glyph.x_advance as f64 * scale;
    }
}

#[allow(clippy::too_many_arguments)]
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

#[allow(clippy::too_many_arguments)]
fn draw_text_styled(
    buf: &mut [u8],
    width: u32,
    height: u32,
    fonts: &Fonts,
    text: &str,
    start_x: i32,
    start_y: i32,
    glyph_scale: f64,
    outline_enabled: bool,
    outline_thickness: i32,
    outline_rgb: (u8, u8, u8),
    outline_alpha: u8,
    text_rgb: (u8, u8, u8),
    text_alpha: u8,
    clip_x: Option<(i32, i32)>,
) {
    if outline_enabled && outline_thickness > 0 {
        let t = outline_thickness;
        for i in -t..=t {
            for j in -t..=t {
                if i == 0 && j == 0 {
                    continue;
                }
                let ox = (j as f64 * glyph_scale).round() as i32;
                let oy = (i as f64 * glyph_scale).round() as i32;
                draw_text(
                    buf,
                    width,
                    height,
                    fonts,
                    text,
                    start_x + ox,
                    start_y + oy,
                    glyph_scale,
                    outline_rgb,
                    outline_alpha,
                    clip_x,
                );
            }
        }
    }
    draw_text(
        buf,
        width,
        height,
        fonts,
        text,
        start_x,
        start_y,
        glyph_scale,
        text_rgb,
        text_alpha,
        clip_x,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_slot(
    buf: &mut [u8],
    width: u32,
    height: u32,
    slot: &Slot,
    settings: &Settings,
    fonts: &Fonts,
    render_scale: f64,
) {
    if !slot.is_drawn() {
        return;
    }
    let rs = render_scale.max(0.01);
    let scale_factor = settings.scale_factor.max(1);
    let glyph_scale = scale_factor as f64 * rs;
    let pad_x = settings.padding_x() * scale_factor;
    let pad_y = settings.padding_y() * scale_factor;
    let outline = settings.outline_px() * scale_factor;
    let base_x = (pad_x + outline) as f64;
    let base_y = pad_y as f64;
    let to_px = |logical: f64| -> i32 { (logical.round() * rs).round() as i32 };

    let draw_x = to_px(base_x + slot.offset_x as f64);
    let draw_y = to_px(base_y);
    let opacity = slot.opacity.clamp(0.0, 1.0);
    let bg_color = settings.effective_background_color();
    let outline_color = settings.effective_outline_color();
    let text_color = settings.effective_text_color();

    let outline_alpha =
        ((outline_color.a as f32 / 255.0) * opacity * settings.window_opacity as f32 * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
    let text_alpha =
        ((text_color.a as f32 / 255.0) * opacity * settings.window_opacity as f32 * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;

    if settings.background.enabled {
        let bg_x = to_px((base_x + slot.offset_x as f64 - pad_x as f64).floor());
        let bg_y = to_px((base_y - pad_y as f64).floor());
        let bg_w_logical = (slot.text_width * scale_factor as f32 + (pad_x * 2) as f32)
            .ceil()
            .max(0.0);
        let bg_w = (bg_w_logical as f64 * rs).round() as i32;
        let bg_h = ((fonts.line_height + pad_y * 2) as f64 * glyph_scale).round() as i32;
        let radius = ((settings.background.corner_radius as f64 * glyph_scale).round() as i32)
            .min((bg_h.max(0)) / 2);
        let a = ((bg_color.a as f32 / 255.0) * opacity * settings.window_opacity as f32 * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
        draw_background(
            buf, width, height, bg_x, bg_y, bg_w, bg_h, radius, bg_color.r, bg_color.g, bg_color.b,
            a,
        );
    }

    let outline_rgb = (outline_color.r, outline_color.g, outline_color.b);
    let text_rgb = (text_color.r, text_color.g, text_color.b);
    let clipping = slot.marquee_overflow && settings.marquee.enabled;
    let clip_x = if clipping {
        let x0 = to_px(outline as f64);
        let x1 = to_px(outline as f64 + slot.text_width as f64 * scale_factor as f64);
        Some((x0, x1.max(x0)))
    } else {
        None
    };

    if clipping {
        let period = ((slot.full_text_width + settings.marquee.gap.max(0.0)) as f64 * glyph_scale)
            .max(1.0)
            .round() as i32;
        let offset_px = (slot.marquee_offset as f64 * glyph_scale).round() as i32;
        let first_x = draw_x - offset_px;
        // Two copies cover the viewport while the text wraps around.
        for copy in 0..3 {
            let start_x = first_x + copy * period;
            if let Some((x0, x1)) = clip_x {
                let text_px = (slot.full_text_width as f64 * glyph_scale).ceil() as i32;
                if start_x >= x1 || start_x + text_px <= x0 {
                    continue;
                }
            }
            draw_text_styled(
                buf,
                width,
                height,
                fonts,
                &slot.full_text,
                start_x,
                draw_y,
                glyph_scale,
                settings.outline.enabled,
                settings.outline.thickness,
                outline_rgb,
                outline_alpha,
                text_rgb,
                text_alpha,
                clip_x,
            );
        }
    } else {
        draw_text_styled(
            buf,
            width,
            height,
            fonts,
            &slot.text,
            draw_x,
            draw_y,
            glyph_scale,
            settings.outline.enabled,
            settings.outline.thickness,
            outline_rgb,
            outline_alpha,
            text_rgb,
            text_alpha,
            None,
        );
    }

    if settings.progress.enabled {
        let track_color = settings.effective_progress_background();
        let fill_color = settings.effective_progress_color();
        let alpha_of = |c: crate::config::Rgba| -> u8 {
            ((c.a as f32 / 255.0) * opacity * settings.window_opacity as f32 * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        let bar_x = to_px(outline as f64);
        let bar_w_logical = slot.text_width as f64 * scale_factor as f64 + (pad_x * 2) as f64;
        let bar_w = (bar_w_logical * rs).round() as i32;
        let line_h_logical = (fonts.line_height + pad_y * 2) as f64 * scale_factor as f64;
        let gap_logical = settings.progress.gap as f64 * scale_factor as f64;
        let bar_y = to_px(line_h_logical + gap_logical);
        let bar_h = ((settings.progress.height as f64 * scale_factor as f64) * rs)
            .round()
            .max(1.0) as i32;
        let radius = (bar_h / 2).min(bar_w.max(0) / 2);
        if bar_w > 0 {
            let track_a = alpha_of(track_color);
            draw_background(
                buf,
                width,
                height,
                bar_x,
                bar_y,
                bar_w,
                bar_h,
                radius,
                track_color.r,
                track_color.g,
                track_color.b,
                track_a,
            );
            let (pos, dur) = match slot.content.as_ref() {
                Some(c) => (c.position_us.max(0), c.duration_us.filter(|d| *d > 0)),
                None => (0, None),
            };
            if let Some(dur) = dur {
                let frac = (pos as f64 / dur as f64).clamp(0.0, 1.0);
                let fill_w = (bar_w as f64 * frac).round() as i32;
                if fill_w > 0 {
                    let fill_r = radius.min(fill_w / 2);
                    draw_background(
                        buf,
                        width,
                        height,
                        bar_x,
                        bar_y,
                        fill_w,
                        bar_h,
                        fill_r,
                        fill_color.r,
                        fill_color.g,
                        fill_color.b,
                        alpha_of(fill_color),
                    );
                }
            }
        }
    }
}

pub fn render(
    buf: &mut [u8],
    width: u32,
    height: u32,
    display: &Display,
    settings: &Settings,
    fonts: &Fonts,
    render_scale: f64,
) {
    buf.fill(0);
    draw_slot(
        buf,
        width,
        height,
        &display.primary,
        settings,
        fonts,
        render_scale,
    );
    draw_slot(
        buf,
        width,
        height,
        &display.secondary,
        settings,
        fonts,
        render_scale,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::{MediaInfo, PlaybackStatus};

    fn pixel(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn progress_bar_draws_track_and_fill() {
        let fonts = Fonts::load().unwrap();
        let mut settings = Settings {
            format: "{title}".into(),
            ..Settings::default()
        };
        settings.progress.enabled = true;
        settings.progress.height = 2;
        settings.progress.gap = 4;
        settings.progress.background = crate::config::ColorSpec::Rgba(crate::config::Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        });
        settings.progress.color = crate::config::ColorSpec::Rgba(crate::config::Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        });
        settings.outline.enabled = false;
        settings.background.enabled = false;
        settings.max_width = 0.0;
        let mut media = MediaInfo {
            title: "Song".into(),
            status: PlaybackStatus::Playing,
            duration_us: Some(100_000_000),
            position_us: 50_000_000,
            ..MediaInfo::default()
        };
        media.artist.clear();
        media.album.clear();
        media.player.clear();
        let mut display = Display::new();
        display.set_max_text_width(None, &settings, &fonts);
        display.on_media(Some(media), &settings, &fonts);
        display.tick(1.0, &settings);
        let size = logical_size(&display, &settings, &fonts);
        assert_eq!(size.height, (19 + 6) * 2);
        let mut buf = vec![0u8; (size.width * size.height * 4) as usize];
        render(
            &mut buf,
            size.width,
            size.height,
            &display,
            &settings,
            &fonts,
            1.0,
        );
        let bar_y = size.height - 4;
        let left = pixel(&buf, size.width, 2, bar_y);
        let right = pixel(&buf, size.width, size.width - 10, bar_y);
        assert_eq!(left[2], 255, "left half should be filled red");
        assert_eq!(right[2], 0, "right half should be black track");
        assert_eq!(right[3], 255);
    }
}
