use std::collections::HashMap;
use std::io::Cursor;

const MUSIC_FNT: &[u8] = include_bytes!("../Content/Fonts/MusicTitleFont.fnt");
const MUSIC_PNG: &[u8] = include_bytes!("../Content/Fonts/MusicTitleFont.png");
const SHINO_FNT: &[u8] = include_bytes!("../Content/Fonts/ShinonomeGothic.fnt");
const SHINO_PNG: &[u8] = include_bytes!("../Content/Fonts/ShinonomeGothic.png");
const RAMCHE_FNT: &[u8] = include_bytes!("../Content/Fonts/Ramche.fnt");
const RAMCHE_PNG: &[u8] = include_bytes!("../Content/Fonts/Ramche.png");

#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub x_offset: i32,
    pub y_offset: i32,
    pub x_advance: i32,
}

pub struct BmfFont {
    pub line_height: i32,
    pub atlas_width: u32,
    pub atlas_height: u32,
    pub alpha: Vec<u8>,
    glyphs: HashMap<char, Glyph>,
}

impl BmfFont {
    fn load(fnt: &[u8], png: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(fnt).map_err(|e| e.to_string())?;
        let mut line_height = 0;
        let mut alpha_channel = 0i32;
        let mut red_channel = 0i32;
        let mut glyphs = HashMap::new();

        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let (kind, rest) = match line.split_once(' ') {
                Some((k, r)) => (k, r),
                None => (line, ""),
            };
            let mut kv: HashMap<&str, &str> = HashMap::new();
            for tok in rest.split_whitespace() {
                if let Some((k, v)) = tok.split_once('=') {
                    kv.insert(k, v.trim_matches('"'));
                }
            }
            let get_i = |key: &str, fallback: i32| -> i32 {
                kv.get(key)
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(fallback)
            };
            match kind {
                "common" => {
                    line_height = get_i("lineHeight", line_height);
                    alpha_channel = get_i("alphaChnl", alpha_channel);
                    red_channel = get_i("redChnl", red_channel);
                }
                "char" => {
                    let id = get_i("id", 0);
                    if let Some(ch) = char::from_u32(id as u32) {
                        let width = get_i("width", 0).max(0) as u32;
                        let height = get_i("height", 0).max(0) as u32;
                        glyphs.insert(
                            ch,
                            Glyph {
                                x: get_i("x", 0).max(0) as u32,
                                y: get_i("y", 0).max(0) as u32,
                                width,
                                height,
                                x_offset: get_i("xoffset", 0),
                                y_offset: get_i("yoffset", 0),
                                x_advance: get_i("xadvance", width as i32),
                            },
                        );
                    }
                }
                _ => {}
            }
        }

        let mut decoder = png::Decoder::new(Cursor::new(png));
        decoder.set_transformations(
            png::Transformations::EXPAND
                | png::Transformations::STRIP_16
                | png::Transformations::ALPHA,
        );
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
        let data = &buf[..info.buffer_size()];
        let pixels = (info.width as usize) * (info.height as usize);
        let mut alpha = Vec::with_capacity(pixels);
        let channels = match info.color_type {
            png::ColorType::Grayscale => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            png::ColorType::Indexed => return Err("PNG palette was not expanded".into()),
        };
        for px in data.chunks_exact(channels) {
            let _ = red_channel;
            let a = if alpha_channel == 1 {
                match info.color_type {
                    png::ColorType::Grayscale => px[0],
                    png::ColorType::GrayscaleAlpha => px[1],
                    png::ColorType::Rgb => 255,
                    png::ColorType::Rgba => px[3],
                    png::ColorType::Indexed => 0,
                }
            } else {
                match info.color_type {
                    png::ColorType::Grayscale => px[0],
                    png::ColorType::GrayscaleAlpha => px[0],
                    png::ColorType::Rgb => px[0].max(px[1]).max(px[2]),
                    png::ColorType::Rgba => px[0].max(px[1]).max(px[2]),
                    png::ColorType::Indexed => 0,
                }
            };
            alpha.push(a);
        }
        if alpha.len() < pixels {
            alpha.resize(pixels, 0);
        }

        Ok(Self {
            line_height,
            atlas_width: info.width,
            atlas_height: info.height,
            alpha,
            glyphs,
        })
    }

    pub fn glyph(&self, ch: char) -> Option<&Glyph> {
        self.glyphs.get(&ch)
    }

    pub fn alpha_at(&self, x: u32, y: u32) -> u8 {
        if x >= self.atlas_width || y >= self.atlas_height {
            return 0;
        }
        self.alpha[(y * self.atlas_width + x) as usize]
    }
}

pub struct Fonts {
    fonts: [BmfFont; 3],
    pub line_height: i32,
}

impl Fonts {
    pub fn load() -> Result<Self, String> {
        let music = BmfFont::load(MUSIC_FNT, MUSIC_PNG)
            .map_err(|e| format!("failed to load MusicTitleFont: {e}"))?;
        let shino = BmfFont::load(SHINO_FNT, SHINO_PNG)
            .map_err(|e| format!("failed to load ShinonomeGothic: {e}"))?;
        let ramche = BmfFont::load(RAMCHE_FNT, RAMCHE_PNG)
            .map_err(|e| format!("failed to load Ramche: {e}"))?;
        let line_height = music.line_height;
        Ok(Self {
            fonts: [music, shino, ramche],
            line_height,
        })
    }

    pub fn resolve(&self, ch: char) -> Option<(usize, &Glyph)> {
        for (i, font) in self.fonts.iter().enumerate() {
            if let Some(g) = font.glyph(ch) {
                return Some((i, g));
            }
        }
        for (i, font) in self.fonts.iter().enumerate() {
            if let Some(g) = font.glyph('\u{25AF}') {
                return Some((i, g));
            }
        }
        None
    }

    pub fn font(&self, index: usize) -> &BmfFont {
        &self.fonts[index]
    }

    pub fn measure(&self, text: &str) -> f32 {
        let mut width = 0i32;
        for ch in text.chars() {
            if let Some((_, g)) = self.resolve(ch) {
                width += g.x_advance;
            }
        }
        width as f32
    }

    pub fn advance(&self, ch: char) -> f32 {
        self.resolve(ch)
            .map(|(_, g)| g.x_advance as f32)
            .unwrap_or(0.0)
    }
}
