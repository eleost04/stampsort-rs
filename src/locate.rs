//! Find horizontal white timestamp rows from digit geometry, independently of OCR scores.
use image::{RgbImage, imageops};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Region {
    // Restore the margins expected by the reader even when a crop touches a photo edge.
    pub fn extract(self, im: &RgbImage) -> Option<RgbImage> {
        let (w, h) = im.dimensions();
        if self.w == 0
            || self.h == 0
            || self.w > w + w / 2
            || self.h > h * 3
            || self.h > 640
            || self.w > 3200
        {
            return None;
        }
        let row = RgbImage::from_fn(self.w, self.h, |x, y| {
            let clamp =
                |v: i32, i: u32, n: u32| v.saturating_add(i as i32).clamp(0, n as i32 - 1) as u32;
            *im.get_pixel(clamp(self.x, x, w), clamp(self.y, y, h))
        });
        Some(imageops::resize(
            &row,
            530,
            100,
            imageops::FilterType::Lanczos3,
        ))
    }
    // Anchor at the first digit. Different fonts have different advances,
    // particularly for the "1" in months, days and times.
    pub fn views(self) -> [Self; 3] {
        let narrower = |percent: u32| {
            let dw = (self.w * percent + 50) / 100;
            let dh = (self.h * percent + 50) / 100;
            Self {
                x: self.x + (dw as i32 + 3) / 10,
                y: self.y + (dh as i32 + 1) / 2,
                w: self.w - dw,
                h: self.h - dh,
            }
        };
        [self, narrower(3), narrower(5)]
    }
    fn overlaps(self, b: Self) -> bool {
        (self.x - b.x).unsigned_abs() < self.w / 2 && (self.y - b.y).unsigned_abs() < self.h / 3
    }
}

#[derive(Clone, Copy)]
struct Glyph {
    w: f32,
    x: f32,
    y: f32,
    h: f32,
}

// Flood fill on a padded binary mask. Only keep components with plausible digit sizes.
fn glyphs(gray: &[u8], w: usize, h: usize, level: u8) -> Vec<Glyph> {
    let stride = w + 2;
    let mut mask = vec![0u8; stride * (h + 2)];
    for (row, dst) in gray
        .chunks_exact(w)
        .zip(mask[stride..].chunks_exact_mut(stride))
    {
        for (v, m) in row.iter().zip(&mut dst[1..]) {
            *m = u8::from(*v >= level);
        }
    }
    let mut found = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    for start in stride..stride * (h + 1) {
        if mask[start] == 0 {
            continue;
        }
        queue.push_back(start);
        mask[start] = 0;
        let (mut l, mut r, mut t, mut b) = (w + 1, 0, h + 1, 0);
        let mut count = 0;
        while let Some(p) = queue.pop_front() {
            let (x, y) = (p % stride, p / stride);
            l = l.min(x);
            r = r.max(x);
            t = t.min(y);
            b = b.max(y);
            count += 1;
            for k in [
                p - stride - 1,
                p - stride,
                p - stride + 1,
                p - 1,
                p + 1,
                p + stride - 1,
                p + stride,
                p + stride + 1,
            ] {
                if mask[k] != 0 {
                    mask[k] = 0;
                    queue.push_back(k);
                }
            }
            if queue.len() > 100_000 {
                return vec![];
            }
        }
        let (gw, gh) = (r - l + 1, b - t + 1);
        if (12..=210).contains(&gh)
            && gw * 5 >= gh
            && gw <= gh
            && count * 10 >= gw * gh
            && count * 10 <= gw * gh * 9
        {
            found.push(Glyph {
                w: gw as f32,
                x: (l + r - 1) as f32 / 2.,
                y: (t + b - 1) as f32 / 2.,
                h: gh as f32,
            });
            if found.len() > 12000 {
                return vec![];
            }
        }
    }
    found.sort_unstable_by(|a, b| a.x.total_cmp(&b.x));
    found
}

// Approximate centers on the normalized 530 px template, including date separators
// and the larger gap before hours. Permit missing components on bright backgrounds.
const CENTERS: [f32; 12] = [
    50., 82., 114., 146., 191., 223., 268., 300., 360., 392., 437., 469.,
];
fn record(out: &mut Vec<(i32, Region)>, score: i32, region: Region) {
    if let Some(old) = out.iter_mut().find(|(_, r)| r.overlaps(region)) {
        if old.0 < score {
            *old = (score, region)
        }
    } else if out.len() < 48 {
        out.push((score, region))
    }
}
fn fit(glyphs: &[Glyph], out: &mut Vec<(i32, Region)>) {
    for (i, &first) in glyphs.iter().enumerate() {
        let mut line = vec![first];
        for &g in glyphs[i + 1..].iter().take(256) {
            if g.x - first.x > first.h * 13. {
                break;
            }
            if (g.y - first.y).abs() <= first.h * 0.17 && (g.h - first.h).abs() <= first.h * 0.25 {
                line.push(g);
            }
        }
        if line.len() < 8 || line.len() > 24 {
            continue;
        }
        // Fit complete runs first. The digit "1" advances about eleven fewer
        // pixels than the other digits in this watermark font.
        if line.len() >= 12 {
            let digits = &line[..12];
            // The calendar and clock can also use fixed-width numerals.
            // Their gap varies; measure the baseline and total span separately.
            let span = digits[11].x - first.x;
            let unit = span / 418.;
            let cy = digits.iter().map(|g| g.y).sum::<f32>() / 12.;
            if (0.26..=5.1).contains(&unit)
                && (32.0..=48.).contains(&(first.h / unit))
                && digits.windows(2).enumerate().all(|(i, pair)| {
                    let step = (pair[1].x - pair[0].x) / unit;
                    match i {
                        3 | 5 | 9 => (31.0..=60.).contains(&step),
                        7 => (34.0..=92.).contains(&step),
                        _ => (18.0..=41.).contains(&step),
                    }
                })
            {
                record(
                    out,
                    1400,
                    Region {
                        x: (first.x - 50. * unit).round() as i32,
                        y: (cy - 49. * unit).round() as i32,
                        w: (530. * unit).round() as u32,
                        h: (100. * unit).round() as u32,
                    },
                );
            }
            let mut reference = [
                50., 82., 114., 146., 191., 223., 268., 300., 366., 398., 448., 480.,
            ];
            let mut shift = 0.;
            for (p, g) in reference.iter_mut().zip(digits) {
                let narrow = g.w / g.h < 0.435;
                *p -= shift + if narrow { 8. } else { 0. };
                if narrow {
                    shift += 11.
                }
            }
            let scale = (digits[11].x - first.x) / (reference[11] - reference[0]);
            let height = digits.iter().map(|g| g.h).sum::<f32>() / 12.;
            if (0.26..=5.1).contains(&scale) && (34.0..=48.).contains(&(height / scale)) {
                let x = first.x - reference[0] * scale;
                let errors: Vec<f32> = digits
                    .iter()
                    .zip(reference)
                    .map(|(g, c)| ((g.x - x) / scale - c).abs())
                    .collect();
                if errors.iter().all(|e| *e < 16.) {
                    let score = 1600 - errors.iter().sum::<f32>().round() as i32;

                    record(
                        out,
                        score,
                        Region {
                            x: x.round() as i32,
                            y: (cy - 49. * scale).round() as i32,
                            w: (530. * scale).round() as u32,
                            h: (100. * scale).round() as u32,
                        },
                    );
                }
            }
        }
        for &last in &line[7..] {
            let span = last.x - first.x;
            if span < first.h * 6. {
                continue;
            }
            for &a in &CENTERS[..3] {
                for &b in &CENTERS[9..] {
                    let scale = span / (b - a);
                    if !(0.26..=5.1).contains(&scale) || !(34.0..=49.).contains(&(first.h / scale))
                    {
                        continue;
                    }
                    let x = first.x - a * scale;
                    let mut n = 0;
                    let mut err = 0.;
                    let mut y = 0.;
                    let mut height = 0.;
                    for cx in CENTERS {
                        let expect = x + cx * scale;
                        let Some(g) = line.iter().find(|g| (g.x - expect).abs() <= scale * 11.)
                        else {
                            continue;
                        };
                        n += 1;
                        err += (g.x - expect).abs() / scale;
                        y += g.y;
                        height += g.h;
                    }
                    if n < 8 {
                        continue;
                    }
                    height /= n as f32;
                    let score =
                        100 * n - err.round() as i32 - ((height / scale - 41.).abs() * 5.) as i32;
                    let region = Region {
                        x: x.round() as i32,
                        y: (y / n as f32 - 48. * scale).round() as i32,
                        w: (530. * scale).round() as u32,
                        h: (100. * scale).round() as u32,
                    };
                    record(out, score, region);
                }
            }
        }
    }
}

pub fn candidates(im: &RgbImage) -> Vec<Region> {
    let (w, h) = im.dimensions();
    if w < 132 || h < 16 {
        return vec![];
    }
    let gray: Vec<_> = im.pixels().map(|p| p[0].min(p[1]).min(p[2])).collect();
    if !gray.iter().any(|&v| v >= 190) || !gray.iter().any(|&v| v < 235) {
        return vec![];
    }
    let mut out = vec![];
    for level in [225, 245, 190, 210, 252] {
        let parts = glyphs(&gray, w as usize, h as usize, level);
        fit(&parts, &mut out);
        if out.iter().any(|(score, _)| *score >= 1400) {
            break;
        }
    }
    out.sort_unstable_by_key(|(score, _)| std::cmp::Reverse(*score));
    out.into_iter().take(4).map(|(_, r)| r).collect()
}
