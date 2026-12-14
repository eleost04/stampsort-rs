use crate::job::Options;
use anyhow::Result;
use image::{
    RgbImage,
    imageops::{self, FilterType::Lanczos3},
};
use jpeg_encoder::{ColorType, Density, Encoder, SamplingFactor};
use std::{
    io::{Seek, Write},
    path::PathBuf,
};

fn watermark(img: &RgbImage) -> Option<(u32, u32)> {
    let (w, h) = img.dimensions();
    let white = |x, y| {
        let [r, g, b] = img.get_pixel(x, y).0;
        299 * r as u32 + 587 * g as u32 + 114 * b as u32 > 235500
    };
    let mut band: Option<(u32, u32)> = None;
    let mut start = None;
    for y in h * 65 / 100..=h {
        if y < h && (0..w).filter(|&x| white(x, y)).take(4).count() == 4 {
            start.get_or_insert(y);
        } else if let Some(first) = start.take().filter(|s| y - *s >= 4) {
            let top = band
                .filter(|(_, bottom)| first - *bottom <= 90)
                .map_or(first, |b| b.0);
            band = Some((top, y - 1));
        }
    }
    let (top, bottom) = band?;
    let left = (0..w)
        .find(|&x| (top..=bottom).filter(|&y| white(x, y)).take(3).count() == 3)
        .unwrap_or(0);
    Some((top, left))
}

// Shift a proposed crop as little as possible to keep a detected timestamp inside.
fn include(start: u32, keep: u32, total: u32, at: i32, span: u32) -> u32 {
    let left = at.max(0) as u32;
    let right = at.saturating_add(span as i32).max(0) as u32;
    start.clamp(
        right.min(total).saturating_sub(keep).min(left),
        left.min(total - keep),
    )
}

pub fn layout(
    im: &RgbImage,
    o: &Options,
    region: Option<crate::locate::Region>,
) -> (RgbImage, u32, f64) {
    let (w, h) = im.dimensions();
    let (ow, oh) = if w >= h {
        (6 * o.dpi, 4 * o.dpi)
    } else {
        (4 * o.dpi, 6 * o.dpi)
    };
    let need = w as f64 * oh as f64 / ow as f64;
    let wm = watermark(im);
    if need >= h as f64 {
        let keep = ((h as f64 * ow as f64 / oh as f64).round_ties_even() as u32).clamp(1, w);
        let x = ((w - keep) / 2).min(wm.map_or(w, |(_, l)| l.saturating_sub(8)));
        let x = region.map_or(x, |r| include((w - keep) / 2, keep, w, r.x, r.w));
        return (
            imageops::resize(&*imageops::crop_imm(im, x, 0, keep, h), ow, oh, Lanczos3),
            0,
            0.,
        );
    }
    let excess = h as f64 - need;
    let top = if o.layout == "crop" {
        excess
    } else if o.crop_top >= 0 {
        o.crop_top as f64
    } else {
        excess * o.crop_ratio
    };
    let top = (top.round_ties_even() as u32)
        .min(excess as u32)
        .min(wm.map_or(h, |(t, _)| t.saturating_sub(1)));
    let top = region.map_or(top, |r| top.min(r.y.max(0) as u32));
    let height = h - top;
    if o.layout == "crop" {
        let rows = height.min((need.round_ties_even() as u32).max(1));
        let top = region.map_or(top, |r| include(top, rows, h, r.y, r.h));
        return (
            imageops::resize(&*imageops::crop_imm(im, 0, top, w, rows), ow, oh, Lanczos3),
            top,
            0.,
        );
    }
    let protect = wm.map_or(height * 85 / 100, |(t, _)| t.saturating_sub(top + 30));
    let wide = imageops::resize(
        &*imageops::crop_imm(im, 0, top, w, height),
        ow,
        height,
        Lanczos3,
    );
    // Integrate the smooth body weights, solving the linear height equation exactly.
    let sx = ow as f64 / w as f64;
    let weights: Vec<_> = (0..height)
        .map(|r| {
            let distance = if let Some(area) = region {
                let start = area.y.max(0) as u32;
                start
                    .saturating_sub(r + top)
                    .max((r + top).saturating_sub(start + area.h))
            } else {
                protect.saturating_sub(r)
            };
            let t = (distance as f64 / 140.).min(1.);
            t * t * (3. - 2. * t)
        })
        .collect();
    let sum = weights.iter().sum::<f64>();
    if sum == 0. {
        return (
            imageops::resize(&wide, ow, oh, Lanczos3),
            top,
            1. - need / height as f64,
        );
    }
    let body = (sx + (oh as f64 - height as f64 * sx) / sum).clamp(0.0001f64.min(sx), sx);
    let mut pos = vec![0.];
    for v in weights {
        pos.push(pos.last().unwrap() + sx * (1. - v) + body * v);
    }
    let step = pos[height as usize] / oh as f64;
    let mut dst = RgbImage::new(ow, oh);
    let mut a = 0f64;
    let mut j = 0;
    let mut row = vec![0f64; ow as usize * 3];
    for y in 0..oh as usize {
        let target = (y + 1) as f64 * step;
        while j + 2 < pos.len() && pos[j + 1] < target {
            j += 1
        }
        let b = (j as f64 + (target - pos[j]) / (pos[j + 1] - pos[j])).min(height as f64);
        row.fill(0.);
        let stride = row.len();
        for r in a as usize..b.ceil() as usize {
            let overlap = b.min((r + 1) as f64) - a.max(r as f64);
            for (v, c) in row.iter_mut().zip(&wide.as_raw()[r * stride..]) {
                *v += overlap * (*c as f64);
            }
        }
        for (c, v) in dst.as_mut()[y * stride..].iter_mut().zip(&row) {
            *c = (v / (b - a)).round() as u8;
        }
        a = b;
    }
    (dst, top, 1. - body / sx)
}

pub fn bleed(im: &RgbImage, pct: f64) -> RgbImage {
    let (w, h) = im.dimensions();
    let (p, q) = if w >= h { (3, 2) } else { (2, 3) };
    let units = ((h as f64 * pct / 200. / q as f64).round_ties_even() as u32).max(1);
    let (dx, dy) = (p * units, q * units);
    let mirror = |i: u32, d: u32, n: u32| {
        if i < d {
            d - i - 1
        } else if i >= n + d {
            2 * n + d - i - 1
        } else {
            i - d
        }
    };
    let border = RgbImage::from_fn(w + 2 * dx, h + 2 * dy, |x, y| {
        *im.get_pixel(mirror(x, dx, w), mirror(y, dy, h))
    });
    let mut out = imageops::fast_blur(&border, 25.);
    imageops::replace(&mut out, im, dx.into(), dy.into());
    out
}

pub fn jpeg(im: &RgbImage, quality: u8, dpi: u32) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    let mut enc = Encoder::new(&mut bytes, quality);
    enc.set_sampling_factor(SamplingFactor::F_1_1);
    enc.set_density(Density::Inch {
        x: dpi as u16,
        y: dpi as u16,
    });
    enc.encode(
        im.as_raw(),
        im.width().try_into()?,
        im.height().try_into()?,
        ColorType::Rgb,
    )?;
    Ok(bytes)
}

// PDF image streams contain the JPEG unchanged. Keep only the cross-reference table in memory.
pub fn pdf(out: &mut std::fs::File, paths: &[PathBuf], portrait: bool) -> Result<()> {
    let (w, h) = if portrait { (288, 432) } else { (432, 288) };
    let mut offsets = vec![];
    writeln!(out, "%PDF-1.4")?;
    macro_rules! object {
        () => {{
            offsets.push(out.stream_position()?);
            writeln!(out, "{} 0 obj", offsets.len())?;
        }};
    }
    object!();
    writeln!(out, "<< /Type /Catalog /Pages 2 0 R >>\nendobj")?;
    object!();
    write!(out, "<< /Type /Pages /Count {} /Kids [", paths.len())?;
    for i in 0..paths.len() {
        write!(out, "{} 0 R ", 3 + 3 * i)?
    }
    writeln!(out, "] >>\nendobj")?;
    for (i, path) in paths.iter().enumerate() {
        let id = 3 + 3 * i;
        object!();
        writeln!(
            out,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources << /XObject << /Im {} 0 R >> >> /Contents {} 0 R >>\nendobj",
            id + 2,
            id + 1
        )?;
        let cmd = format!("q {w} 0 0 {h} 0 0 cm /Im Do Q\n");
        object!();
        writeln!(
            out,
            "<< /Length {} >>\nstream\n{cmd}endstream\nendobj",
            cmd.len()
        )?;
        let (iw, ih) = image::image_dimensions(path)?;
        let mut f = std::fs::File::open(path)?;
        object!();
        writeln!(
            out,
            "<< /Type /XObject /Subtype /Image /Width {iw} /Height {ih} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream",
            f.metadata()?.len()
        )?;
        std::io::copy(&mut f, out)?;
        writeln!(out, "\nendstream\nendobj")?;
    }
    let start = out.stream_position()?;
    let count = offsets.len() + 1;
    writeln!(out, "xref\n0 {count}\n0000000000 65535 f ")?;
    for x in offsets {
        writeln!(out, "{x:010} 00000 n ")?;
    }
    writeln!(
        out,
        "trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keep_located_time() {
        assert_eq!(include(0, 600, 800, 600, 180), 180);
        assert_eq!(include(180, 600, 800, -8, 140), 0);
        assert_eq!(include(80, 600, 800, 200, 130), 80);
    }
    #[test]
    fn portrait_and_landscape() {
        let mut o = Options {
            dpi: 60,
            ..Default::default()
        };
        let (im, cut, squash) = layout(&RgbImage::new(480, 360), &o, None);
        assert_eq!((im.dimensions(), cut), ((360, 240), 20));
        assert!(squash > 0.0 && squash < 0.2);
        o.layout = "crop".into();
        let (im, _, _) = layout(&RgbImage::new(320, 530), &o, None);
        assert_eq!(im.dimensions(), (240, 360));
    }
    #[test]
    fn bleed_does_not_change_the_center() {
        let im = RgbImage::from_fn(360, 240, |x, y| image::Rgb([x as u8, y as u8, 255]));
        let b = bleed(&im, 2.5);
        assert_eq!(imageops::crop_imm(&b, 6, 4, 360, 240).to_image(), im);
    }
}
