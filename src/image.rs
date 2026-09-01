//! CPU-side RGBA image handling: CGImage import, crop, resize, PNG encode,
//! contact sheet composition.

use std::io::Write;

use anyhow::{anyhow, bail, Context, Result};
use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use objc2_core_graphics::{CGDataProvider, CGImage};

use crate::font;

/// Straight (non-premultiplied) RGBA8 image.
#[derive(Clone, Debug)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy)]
pub struct PngOpts {
    pub compression: png::Compression,
    pub keep_alpha: bool,
}

impl Rgba {
    #[allow(dead_code)]
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height, data: vec![0; (width * height * 4) as usize] }
    }

    pub fn filled(width: u32, height: u32, rgba: [u8; 4]) -> Self {
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..(width * height) {
            data.extend_from_slice(&rgba);
        }
        Self { width, height, data }
    }

    /// Import a 32-bit CGImage (any of BGRA/ARGB/RGBA/ABGR) as straight RGBA.
    pub fn from_cgimage(img: &CGImage) -> Result<Self> {
        let w = CGImage::width(Some(img));
        let h = CGImage::height(Some(img));
        let bpr = CGImage::bytes_per_row(Some(img));
        let bpp = CGImage::bits_per_pixel(Some(img));
        if bpp != 32 {
            bail!("unsupported CGImage bpp {bpp}");
        }
        let info = CGImage::bitmap_info(Some(img)).0;
        let alpha = CGImage::alpha_info(Some(img)).0;
        let little = (info & 0x7000) == 0x2000;
        // 2 = premultiplied first, 4 = first, 6 = none-skip-first
        let alpha_first = matches!(alpha, 2 | 4 | 6);
        let (ri, gi, bi) = match (alpha_first, little) {
            (true, true) => (2, 1, 0),   // BGRA in memory (the common SCK case)
            (true, false) => (1, 2, 3),  // ARGB
            (false, true) => (3, 2, 1),  // ABGR
            (false, false) => (0, 1, 2), // RGBA
        };

        let provider = CGImage::data_provider(Some(img)).ok_or_else(|| anyhow!("no data provider"))?;
        let data = CGDataProvider::data(Some(&provider)).ok_or_else(|| anyhow!("no data"))?;
        let bytes = unsafe { data.as_bytes_unchecked() };
        if bytes.len() < (h - 1) * bpr + w * 4 {
            bail!("CGImage data too short ({} < {})", bytes.len(), h * bpr);
        }

        let mut out = vec![0u8; w * h * 4];
        for y in 0..h {
            let src = &bytes[y * bpr..y * bpr + w * 4];
            let dst = &mut out[y * w * 4..(y + 1) * w * 4];
            if (ri, gi, bi) == (2, 1, 0) {
                for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            } else {
                for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                    d[0] = s[ri];
                    d[1] = s[gi];
                    d[2] = s[bi];
                    d[3] = 255;
                }
            }
        }
        Ok(Self { width: w as u32, height: h as u32, data: out })
    }

    /// Import raw BGRA rows (e.g. a locked CVPixelBuffer).
    ///
    /// # Safety
    /// `base` must point to `height` rows of `stride` bytes each.
    pub unsafe fn from_bgra(base: *const u8, width: usize, height: usize, stride: usize) -> Self {
        let mut out = vec![0u8; width * height * 4];
        for y in 0..height {
            let src = std::slice::from_raw_parts(base.add(y * stride), width * 4);
            let dst = &mut out[y * width * 4..(y + 1) * width * 4];
            for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }
        Self { width: width as u32, height: height as u32, data: out }
    }

    #[allow(dead_code)]
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Self {
        let x = x.min(self.width);
        let y = y.min(self.height);
        let w = w.min(self.width - x);
        let h = h.min(self.height - y);
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for row in y..y + h {
            let start = ((row * self.width + x) * 4) as usize;
            out.extend_from_slice(&self.data[start..start + (w * 4) as usize]);
        }
        Self { width: w, height: h, data: out }
    }

    pub fn resize(&self, nw: u32, nh: u32, filter: FilterType) -> Result<Self> {
        if nw == self.width && nh == self.height {
            return Ok(self.clone());
        }
        let src = ImageRef::new(self.width, self.height, &self.data, PixelType::U8x4)
            .map_err(|e| anyhow!("{e:?}"))?;
        let mut dst = Image::new(nw, nh, PixelType::U8x4);
        let mut resizer = Resizer::new();
        let opts = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(filter))
            .use_alpha(false);
        resizer
            .resize(&src, &mut dst, Some(&opts))
            .map_err(|e| anyhow!("resize: {e:?}"))?;
        Ok(Self { width: nw, height: nh, data: dst.into_vec() })
    }

    /// Downscale so that the longest edge is at most `max` pixels (no upscaling).
    pub fn fit_long_edge(&self, max: u32, filter: FilterType) -> Result<Self> {
        let long = self.width.max(self.height);
        if max == 0 || long <= max {
            return Ok(self.clone());
        }
        let k = max as f64 / long as f64;
        let nw = ((self.width as f64 * k).round() as u32).max(1);
        let nh = ((self.height as f64 * k).round() as u32).max(1);
        self.resize(nw, nh, filter)
    }

    pub fn fit_width(&self, w: u32, filter: FilterType) -> Result<Self> {
        if self.width <= w {
            return Ok(self.clone());
        }
        let k = w as f64 / self.width as f64;
        let nh = ((self.height as f64 * k).round() as u32).max(1);
        self.resize(w, nh, filter)
    }

    pub fn encode_png(&self, opts: PngOpts) -> Result<Vec<u8>> {
        let mut buf = Vec::with_capacity((self.width * self.height) as usize / 2);
        {
            let mut enc = png::Encoder::new(&mut buf, self.width, self.height);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(opts.compression);
            enc.set_filter(match opts.compression {
                png::Compression::Fast | png::Compression::Fastest | png::Compression::NoCompression => png::Filter::Sub,
                _ => png::Filter::Adaptive,
            });
            if opts.keep_alpha {
                enc.set_color(png::ColorType::Rgba);
                let mut w = enc.write_header().context("png header")?;
                w.write_image_data(&self.data).context("png data")?;
                w.finish()?;
            } else {
                enc.set_color(png::ColorType::Rgb);
                let mut rgb = Vec::with_capacity((self.width * self.height * 3) as usize);
                for px in self.data.chunks_exact(4) {
                    rgb.extend_from_slice(&px[..3]);
                }
                let mut w = enc.write_header().context("png header")?;
                w.write_image_data(&rgb).context("png data")?;
                w.finish()?;
            }
        }
        Ok(buf)
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: u32, h: u32, rgba: [u8; 4]) {
        for yy in y.max(0)..(y + h as i32).min(self.height as i32) {
            for xx in x.max(0)..(x + w as i32).min(self.width as i32) {
                let i = ((yy as u32 * self.width + xx as u32) * 4) as usize;
                if rgba[3] == 255 {
                    self.data[i..i + 4].copy_from_slice(&rgba);
                } else {
                    let a = rgba[3] as u32;
                    for c in 0..3 {
                        let d = self.data[i + c] as u32;
                        self.data[i + c] = ((rgba[c] as u32 * a + d * (255 - a)) / 255) as u8;
                    }
                }
            }
        }
    }

    pub fn blit(&mut self, src: &Rgba, x: u32, y: u32) {
        for row in 0..src.height {
            let dy = y + row;
            if dy >= self.height {
                break;
            }
            let w = src.width.min(self.width.saturating_sub(x));
            if w == 0 {
                break;
            }
            let s = (row * src.width * 4) as usize;
            let d = ((dy * self.width + x) * 4) as usize;
            self.data[d..d + (w * 4) as usize].copy_from_slice(&src.data[s..s + (w * 4) as usize]);
        }
    }

    /// Draw `text` with the bitmap font; returns the text width.
    pub fn draw_text(&mut self, text: &str, x: i32, y: i32, scale: u32, rgba: [u8; 4]) -> u32 {
        font::for_each_pixel(text, x, y, scale, |px, py, s| self.fill_rect(px, py, s, s, rgba));
        font::text_width(text, scale)
    }

    /// Text on a dark pill so it stays legible over any content.
    pub fn draw_label(&mut self, text: &str, x: i32, y: i32, scale: u32) {
        let tw = font::text_width(text, scale);
        let th = font::GLYPH_H * scale;
        let pad = 3 * scale;
        self.fill_rect(x, y, tw + pad * 2, th + pad * 2, [0, 0, 0, 200]);
        self.draw_text(text, x + pad as i32, y + pad as i32, scale, [255, 255, 255, 255]);
    }
}

/// Compose sampled video frames into a grid with timestamps.
pub fn contact_sheet(frames: &[(f64, Rgba)], max_long_edge: u32) -> Result<Rgba> {
    if frames.is_empty() {
        bail!("no frames");
    }
    let n = frames.len() as u32;
    let cols = (n as f64).sqrt().ceil() as u32;
    let cols = cols.clamp(1, 4).min(n);
    let rows = (n + cols - 1) / cols;
    let (cw, ch) = (frames[0].1.width, frames[0].1.height);
    let gap = 6u32;
    let sheet_w = cols * cw + (cols + 1) * gap;
    let sheet_h = rows * ch + (rows + 1) * gap;
    let mut sheet = Rgba::filled(sheet_w, sheet_h, [24, 24, 24, 255]);
    for (i, (t, frame)) in frames.iter().enumerate() {
        let c = i as u32 % cols;
        let r = i as u32 / cols;
        let x = gap + c * (cw + gap);
        let y = gap + r * (ch + gap);
        let frame = if frame.width == cw && frame.height == ch {
            frame.clone()
        } else {
            frame.resize(cw, ch, FilterType::Box)?
        };
        sheet.blit(&frame, x, y);
        let label = format!("{}  {}", i + 1, crate::util::fmt_duration(*t));
        sheet.draw_label(&label, x as i32 + 4, y as i32 + 4, 2);
    }
    sheet.fit_long_edge(max_long_edge, FilterType::Box)
}

/// Write bytes to `path`, creating parent directories.
pub fn write_file(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::File::create(path).with_context(|| format!("create {}", path.display()))?;
    f.write_all(bytes)?;
    Ok(())
}
