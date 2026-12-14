//! Fixed template with a geometry-based fallback. The only metadata used by the decoder is orientation.
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDateTime};
use image::RgbImage;
use ort::{session::Session, value::Tensor};
use std::{
    f64::consts::PI,
    path::PathBuf,
    sync::{LazyLock, Mutex},
};

struct Tap {
    start: usize,
    weights: Vec<i32>,
}
// Pillow L-mode Lanczos rounds to bytes between the horizontal and vertical passes.
fn taps(n: usize, out: usize) -> Vec<Tap> {
    let scale = n as f64 / out as f64;
    (0..out)
        .map(|i| {
            let center = (i as f64 + 0.5) * scale;
            let start = (center - 3. * scale + 0.5) as usize;
            let end = ((center + 3. * scale + 0.5) as usize).min(n);
            let sinc = |x: f64| {
                if x == 0. {
                    1.
                } else {
                    (x * PI).sin() / (x * PI)
                }
            };
            let weights: Vec<_> = (start..end)
                .map(|j| {
                    let x = (j as f64 + 0.5 - center) / scale;
                    if x.abs() >= 3. {
                        0.
                    } else {
                        sinc(x) * sinc(x / 3.)
                    }
                })
                .collect();
            let total = weights.iter().sum::<f64>();
            Tap {
                start,
                weights: weights
                    .into_iter()
                    .map(|w| (w / total * 4194304.).round() as i32)
                    .collect(),
            }
        })
        .collect()
}
static X: LazyLock<[Vec<Tap>; 4]> = LazyLock::new(|| [530, 520, 510, 498].map(|w| taps(w, 192)));
static Y: LazyLock<Vec<Tap>> = LazyLock::new(|| taps(100, 32));
fn filter(src: &[u8], tap: &Tap, stride: usize) -> u8 {
    let mut sum = 1 << 21;
    for (i, &w) in tap.weights.iter().enumerate() {
        sum += w * src[(tap.start + i) * stride] as i32;
    }
    (sum >> 22).clamp(0, 255) as u8
}
fn features(row: &RgbImage, margin: usize) -> Vec<f32> {
    let w = 530 - 2 * margin;
    let tx = &X[match margin {
        0 => 0,
        5 => 1,
        10 => 2,
        16 => 3,
        _ => unreachable!(),
    }];
    let mut base = Vec::with_capacity(w * 100);
    for line in row.as_raw().as_chunks::<{ 530 * 3 }>().0 {
        for p in line[margin * 3..(530 - margin) * 3].as_chunks::<3>().0 {
            base.push(p[0].min(p[1]).min(p[2]));
        }
    }
    let mut tmp = vec![0u8; base.len()];
    let mut edge = tmp.clone();
    // Radius-five box blur with replicated borders and rounding after each axis.
    for (s, d) in base.chunks_exact(w).zip(tmp.chunks_exact_mut(w)) {
        let mut sum = 6 * s[0] as i32 + s[1..=5].iter().map(|&v| v as i32).sum::<i32>();
        for x in 0..w {
            d[x] = ((sum + 5) / 11) as u8;
            sum += s[(x + 6).min(w - 1)] as i32 - s[x.saturating_sub(5)] as i32;
        }
    }
    let mut sums = vec![0i32; w];
    for y in 0..11usize {
        for (x, s) in sums.iter_mut().enumerate() {
            *s += tmp[y.saturating_sub(5) * w + x] as i32;
        }
    }
    for y in 0..100usize {
        for (x, s) in sums.iter_mut().enumerate() {
            let i = y * w + x;
            edge[i] = ((base[i] as i32 - (*s + 5) / 11) as f32 / 0.4 + 128.) as u8;
            *s += tmp[(y + 6).min(99) * w + x] as i32 - tmp[y.saturating_sub(5) * w + x] as i32;
        }
    }
    let bright: Vec<u8> = base
        .iter()
        .map(|&v| 255 - (255 - v).saturating_mul(5))
        .collect();
    let mut out = Vec::with_capacity(3 * 192 * 32);
    let mut wide = vec![0; 192 * 100];
    for channel in [base, bright, edge] {
        for (s, d) in channel.chunks_exact(w).zip(wide.as_chunks_mut::<192>().0) {
            for (v, t) in d.iter_mut().zip(tx) {
                *v = filter(s, t, 1);
            }
        }
        for t in Y.iter() {
            for x in 0..192 {
                out.push(filter(&wide[x..], t, 192) as f32 / 127.5 - 1.);
            }
        }
    }
    out
}
#[derive(Clone, Debug)]
struct Vote {
    label: String,
    gap: f32,
    digits: Vec<f32>,
}
fn decode(scores: &[f32]) -> Result<Vote> {
    let steps = scores.len() / 11;
    ensure!(
        matches!(scores.len(), 528 | 484) && scores.iter().all(|v| v.is_finite()),
        "模型输出异常"
    );
    let mut v = Vote {
        label: String::new(),
        gap: 1000.,
        digits: vec![],
    };
    let mut prev = 10;
    for t in 0..steps {
        let mut best = f32::NEG_INFINITY;
        let mut next = best;
        let mut digit = 0;
        for i in 0..10 {
            let x = scores[i * steps + t];
            if x > best {
                next = best;
                best = x;
                digit = i;
            } else {
                next = next.max(x);
            }
        }
        let blank = scores[10 * steps + t];
        if blank > best {
            digit = 10;
        }
        if digit != 10 && digit != prev {
            v.label.push((b'0' + digit as u8) as char);
            v.gap = v.gap.min(best - next.max(blank));
            v.digits.push(best - next);
        }
        prev = digit;
    }
    Ok(v)
}
fn agree(v: &[Vote], label: &str) -> bool {
    v.iter().all(|x| x.label == label)
}
fn strong(v: &[Vote]) -> bool {
    v.iter().any(|x| x.gap >= 0.8)
}
fn decision(
    v: &[Vote],
    mut extra: impl FnMut(usize, usize) -> Result<Vec<Vote>>,
) -> Result<Option<NaiveDateTime>> {
    let full: Vec<_> = v.iter().filter(|x| x.label.len() == 12).collect();
    if full.len() < 3 {
        return Ok(None);
    }
    let s = &full[0].label;
    if full.iter().any(|x| x.label != *s) {
        return Ok(None);
    }
    for (i, d) in s.bytes().enumerate() {
        if matches!(d, b'3' | b'8') && full.iter().filter(|x| x.digits[i] >= 7.).count() < 2 {
            return Ok(None);
        }
    }
    let Ok(date) = NaiveDateTime::parse_from_str(s, "%Y%m%d%H%M") else {
        return Ok(None);
    };
    if !(1990..=2100).contains(&date.year()) {
        return Ok(None);
    }
    for (net, pair) in v.as_chunks::<2>().0.iter().enumerate() {
        if agree(pair, s) && strong(pair) {
            continue;
        }
        let retry = extra(net, if net == 0 { 10 } else { 0 })?;
        if !agree(&retry, s) {
            return Ok(None);
        }
        if !strong(&retry) {
            let last = extra(net, 16)?;
            if !agree(&last, s) || !strong(&last) {
                return Ok(None);
            }
        }
    }
    Ok(Some(date))
}
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Reading {
    pub time: Option<NaiveDateTime>,
    pub size: (u32, u32),
    pub votes: Vec<String>,
    pub region: Option<crate::locate::Region>,
    pub conflict: bool,
}
pub fn supports_strip(w: u32, h: u32) -> bool {
    // A resizer may round either dimension. Allow at most one row of deviation.
    (w, h) == (530, 100) || (w >= 1200 && (3 * u64::from(w)).abs_diff(4 * u64::from(h)) <= 4)
}

pub fn strip(im: &RgbImage) -> Option<RgbImage> {
    let (w, h) = im.dimensions();
    if (w, h) == (530, 100) {
        return Some(im.clone());
    }
    if !supports_strip(w, h) {
        return None;
    }
    let sx = |v: u32| (v * w + 1200) / 2400;
    let sy = |v: u32| (v * h + 900) / 1800;
    let (x, y) = (sx(190), sy(1550));
    let crop = image::imageops::crop_imm(im, x, y, sx(720) - x, sy(1650) - y).to_image();
    if crop.dimensions() == (530, 100) {
        Some(crop)
    } else {
        Some(image::imageops::resize(
            &crop,
            530,
            100,
            image::imageops::FilterType::Lanczos3,
        ))
    }
}
// Weak necessary condition, not a classifier: white strokes distributed across the row.
fn strokes(im: &RgbImage) -> bool {
    let low = |x, y| *im.get_pixel(x, y).0.iter().min().unwrap();
    (0..530)
        .filter(|&x| {
            (2..100)
                .filter(|&y| {
                    let v = low(x, y);
                    v > 180 && v.saturating_sub(low(x, y - 2)) > 15
                })
                .take(2)
                .count()
                == 2
        })
        .take(60)
        .count()
        == 60
}

fn review_tensor(row: &RgbImage) -> Vec<f32> {
    let small = image::imageops::resize(row, 176, 32, image::imageops::FilterType::Lanczos3);
    let mut batch = Vec::with_capacity(5 * 2 * 32 * 176);
    for (dy, dx) in [(0, 0), (0, 1), (0, -1), (-1, 2), (1, -2)] {
        for channel in 0..2 {
            for y in 0..32 {
                for x in 0..176 {
                    let p =
                        small.get_pixel(((x + dx + 176) % 176) as u32, ((y + dy + 32) % 32) as u32);
                    let a = *p.0.iter().min().unwrap() as f32 / 255.;
                    batch.push(if channel == 0 {
                        a * 2. - 1.
                    } else {
                        ((a - 0.78) * 5.).clamp(-1., 1.)
                    });
                }
            }
        }
    }
    batch
}
pub struct Reader {
    sessions: [Mutex<Session>; 3],
    pub cache: Option<crate::cache::Cache>,
}
impl Reader {
    pub fn new() -> Result<Self> {
        let name = if cfg!(windows) {
            "onnxruntime.dll"
        } else if cfg!(target_os = "macos") {
            "libonnxruntime.dylib"
        } else {
            "libonnxruntime.so"
        };
        let exe = std::env::current_exe()?.with_file_name(name);
        let lib = std::env::var_os("ORT_DYLIB_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                if exe.is_file() {
                    exe
                } else {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("lib")
                        .join(name)
                }
            });
        ort::init_from(&lib)
            .with_context(|| format!("无法加载 {}", lib.display()))?
            .commit();
        fn session(data: &[u8]) -> Result<Mutex<Session>> {
            let mut b = Session::builder()?
                .with_intra_threads(1)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            Ok(Mutex::new(b.commit_from_memory(data)?))
        }
        Ok(Self {
            cache: None,
            sessions: [
                session(include_bytes!("../models/watermark.onnx"))?,
                session(include_bytes!("../models/candidate.onnx"))?,
                session(include_bytes!("../models/review.onnx"))?,
            ],
        })
    }
    fn review(&self, row: &RgbImage) -> Result<Option<String>> {
        let tensor = Tensor::from_array(([5usize, 2, 32, 176], review_tensor(row)))?;
        let mut session = self.sessions[2].lock().unwrap_or_else(|e| e.into_inner());
        let out = session.run(ort::inputs![tensor])?;
        let scores = out[0].try_extract_tensor::<f32>()?.1;
        ensure!(scores.len() == 5 * 11 * 44, "复核输出尺寸异常");
        let mut label = None;
        let mut count = 0;
        for block in scores.as_chunks::<{ 11 * 44 }>().0 {
            let text = decode(block)?.label;
            if text.len() != 12 {
                continue;
            }
            if label.as_ref().is_some_and(|s| s != &text) {
                return Ok(None);
            }
            let Ok(t) = NaiveDateTime::parse_from_str(&text, "%Y%m%d%H%M") else {
                return Ok(None);
            };
            if !(1990..=2100).contains(&t.year()) {
                return Ok(None);
            }
            label = Some(text);
            count += 1;
        }
        Ok(label.filter(|_| count >= 3))
    }
    fn view(&self, row: &RgbImage, net: usize, m: usize) -> Result<Vec<Vote>> {
        let tensor = Tensor::from_array(([1usize, 3, 32, 192], features(row, m)))?;
        let mut guard = self.sessions[net].lock().unwrap_or_else(|e| e.into_inner());
        let out = guard.run(ort::inputs![tensor])?;
        ensure!(out.len() == 2, "需要双网络模型");
        (0..2)
            .map(|i| decode(out[i].try_extract_tensor::<f32>()?.1))
            .collect()
    }
    #[cfg(test)]
    pub fn read(&self, image: &RgbImage) -> Result<Option<NaiveDateTime>> {
        Ok(self.scan(image)?.time)
    }
    pub fn scan(&self, image: &RgbImage) -> Result<Reading> {
        let size = image.dimensions();
        let mut best = Reading {
            size,
            ..Default::default()
        };
        if let Some(row) = strip(image) {
            let scaled = !matches!(size, (530, 100) | (2400, 1800));
            best = self.read_row(&row, size, scaled)?;
            if best.time.is_some() || size == (530, 100) {
                return Ok(best);
            }
        }
        // A weak or incomplete crop may be retried, but conflicting full reads veto it.
        let mut labels = std::collections::BTreeSet::new();
        let remember = |r: &Reading, labels: &mut std::collections::BTreeSet<String>| {
            labels.extend(r.votes.iter().filter(|v| v.len() == 12).cloned());
        };
        remember(&best, &mut labels);
        let mut accepted = None;
        for region in crate::locate::candidates(image) {
            for area in region.views() {
                let Some(row) = area.extract(image) else {
                    continue;
                };
                let mut candidate = self.read_row(&row, size, true)?;
                candidate.region = Some(area);
                remember(&candidate, &mut labels);
                let full = |r: &Reading| r.votes.iter().filter(|v| v.len() == 12).count();
                if candidate.time.is_some() {
                    if accepted.is_none() {
                        accepted = Some(candidate)
                    }
                    break;
                }
                if full(&candidate) > full(&best) || (best.region.is_none() && full(&best) == 0) {
                    best = candidate;
                }
                if labels.len() != 1 {
                    break;
                }
            }
        }
        let mut result = accepted.unwrap_or(best);
        if labels.len() > 1 {
            result.time = None;
            result.conflict = true;
        }
        Ok(result)
    }
    fn read_row(&self, row: &RgbImage, size: (u32, u32), scaled: bool) -> Result<Reading> {
        let mut reading = Reading {
            size,
            ..Default::default()
        };
        if !strokes(row) {
            return Ok(reading);
        }
        let (a, b) = rayon::join(|| self.view(row, 0, 0), || self.view(row, 1, 5));
        let mut votes = a?;
        votes.extend(b?);
        let mut retried = false;
        reading.time = decision(&votes, |n, m| {
            retried = true;
            self.view(row, n, m)
        })?;

        reading.votes = votes.into_iter().map(|v| v.label).collect();
        if scaled || retried || reading.time.is_none() {
            let check = self.review(row)?;
            if let Some(time) = reading.time {
                let label = time.format("%Y%m%d%H%M").to_string();
                if (scaled && check.is_none()) || check.as_ref().is_some_and(|v| *v != label) {
                    reading.time = None;
                }
            }
            reading.votes.push(check.unwrap_or_default());
        }
        Ok(reading)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn python_features() {
        let im = image::load_from_memory(include_bytes!("../tests/strip.png"))
            .unwrap()
            .into_rgb8();
        for (m, expected) in [
            (
                0,
                "14308894f711729b8b58c20d72497f54742b2e9cea831fb47609a80f7d22f441",
            ),
            (
                5,
                "d63842b6fd8e95b0c5f996274d8d60cf023958a7769ca3549c67de3f231858c0",
            ),
            (
                10,
                "350430a8a8c16b63eeabd8222bbc960539a4bb192da7c0daa0d6d1c41a1992ec",
            ),
            (
                16,
                "a0fd9596ab9850dfcf6976d7c6bca6ead8cbbb8d90bb4cda1bf3599db83c6f2c",
            ),
        ] {
            use sha2::{Digest, Sha256};
            let bytes: Vec<_> = features(&im, m)
                .iter()
                .map(|x| ((x + 1.) * 127.5).round() as u8)
                .collect();
            assert_eq!(format!("{:x}", Sha256::digest(bytes)), expected);
        }
    }
    #[test]
    fn votes() {
        let vote = Vote {
            label: "202611081425".into(),
            gap: 1.,
            digits: vec![8.; 12],
        };
        let mut vs = vec![vote.clone(); 4];
        let check = |vs: &[Vote]| decision(vs, |_, _| panic!()).unwrap();
        assert!(check(&vs).is_some());
        for v in &mut vs[1..] {
            v.digits[7] = 6.99;
        }
        assert!(check(&vs).is_none());
        vs[1] = vote.clone();
        assert!(check(&vs).is_some());
        vs[0].label = "202611031425".into();
        assert!(check(&vs).is_none());
        let weak = Vote {
            gap: 0.1,
            ..vote.clone()
        };
        assert!(
            decision(&[weak.clone(), weak, vote.clone(), vote.clone()], |n, m| {
                assert_eq!((n, m), (0, 10));
                Ok(vec![vote.clone(); 2])
            })
            .unwrap()
            .is_some()
        );
        for v in &mut vs {
            v.label = "202602291555".into();
        }
        assert!(check(&vs).is_none());
    }
    #[test]
    fn rounded_dimensions() {
        for (w, h) in [
            (1706, 1279),
            (1706, 1280),
            (1707, 1280),
            (1920, 1439),
            (1920, 1441),
        ] {
            assert!(supports_strip(w, h));
        }
        for (w, h) in [
            (1706, 1278),
            (1706, 1281),
            (1196, 897),
            (1279, 1706),
            (1920, 1080),
        ] {
            assert!(!supports_strip(w, h));
        }
    }
    #[test]
    fn moved_watermarks() {
        let model = Reader::new().unwrap();
        let row = image::load_from_memory(include_bytes!("../tests/strip.png"))
            .unwrap()
            .into_rgb8();
        let expected = model.read(&row).unwrap();
        let mut both = RgbImage::new(900, 900);
        let mut second = row.clone();
        let digit = image::imageops::crop_imm(&row, 38, 0, 28, 100).to_image();
        image::imageops::replace(&mut second, &digit, 134, 0);
        image::imageops::replace(&mut both, &row, 0, 0);
        image::imageops::replace(&mut both, &second, 350, 780);
        let ambiguous = model.scan(&both).unwrap();
        assert!(ambiguous.time.is_none() && ambiguous.conflict);
        for (w, h, x, y) in [
            (720, 1280, 0, 0),
            (1280, 720, 750, 0),
            (1100, 820, 320, 350),
            (720, 1280, 190, 1180),
            (1200, 900, 0, 800),
        ] {
            let mut photo = RgbImage::new(w, h);
            image::imageops::replace(&mut photo, &row, x, y);
            let result = model.scan(&photo).unwrap();
            assert_eq!(
                result.time, expected,
                "{w}x{h} {x},{y} {:?} {:?}",
                result.region, result.votes
            );
            let region = result.region.unwrap();
            assert!((region.x - x as i32).abs() < 20 && (region.y - y as i32).abs() < 12);
            assert_eq!(region.extract(&photo).unwrap().dimensions(), (530, 100));
        }
    }
    #[test]
    fn network() {
        let model = Reader::new().unwrap();
        let im = image::load_from_memory(include_bytes!("../tests/strip.png"))
            .unwrap()
            .into_rgb8();
        assert_eq!(
            model
                .read(&im)
                .unwrap()
                .unwrap()
                .format("%Y%m%d%H%M")
                .to_string(),
            "201706070502"
        );
        assert_eq!(model.review(&im).unwrap().as_deref(), Some("201706070502"));
        let mut full = RgbImage::new(2400, 1800);
        image::imageops::replace(&mut full, &im, 190, 1550);
        let small =
            image::imageops::resize(&full, 1920, 1440, image::imageops::FilterType::Triangle);
        let v = model.scan(&small).unwrap();
        assert_eq!(v.votes.len(), 5);
        assert_eq!(v.time, model.read(&im).unwrap());
        let rounded =
            image::imageops::resize(&full, 1706, 1279, image::imageops::FilterType::Triangle);
        let reading = model.scan(&rounded).unwrap();
        assert_eq!(reading.votes.len(), 5);
        assert_eq!(reading.time, model.read(&im).unwrap());
        for v in [0, 128, 255] {
            let flat = RgbImage::from_pixel(530, 100, image::Rgb([v; 3]));
            assert!(model.scan(&flat).unwrap().votes.is_empty());
        }
        assert!(strip(&RgbImage::new(1200, 800)).is_none());
    }
}
