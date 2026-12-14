use crate::ocr::Reader;
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDate, NaiveDateTime};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage};
use serde::Serialize;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use walkdir::WalkDir;

#[derive(Clone, Serialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Photo {
    pub id: usize,
    pub name: String,
    pub status: String,
    pub time: String,
    pub clock: bool,
    pub source: String,
    pub raw: String,
    pub votes: Vec<String>,
    pub cached: bool,
    pub can_crop: bool,
    pub region: Option<crate::locate::Region>,
    pub conflict: bool,
    pub w: u32,
    pub h: u32,
    pub err: String,
    #[serde(skip)]
    pub path: PathBuf,
    #[serde(skip)]
    pub auto: Option<NaiveDateTime>,
    #[serde(skip)]
    pub archived: bool,
    #[serde(skip)]
    pub fingerprint: Option<[u8; 32]>,
}
impl Photo {
    pub fn load(
        &mut self,
        reader: Option<&Reader>,
        refresh: bool,
    ) -> Result<(Vec<u8>, Option<RgbImage>)> {
        let bytes = read_bytes(&self.path)?;
        let key = hash(&bytes);
        if !self.status.is_empty() && self.status != "pending" {
            ensure!(self.status == "ready", "{}", self.err);
            ensure!(
                self.fingerprint == Some(key),
                "识别后文件发生变化，请重新添加"
            );
            return Ok((bytes, None));
        }
        self.err.clear();
        self.fingerprint = Some(key);
        let mut decoded = None;
        let cache = reader.and_then(|r| r.cache.as_ref());
        let hit = cache.filter(|_| !refresh).and_then(|c| c.get(&key));
        self.cached = hit.is_some();
        let result = if let Some(v) = hit {
            v
        } else {
            let im = decode(&bytes)?;
            let result = if let Some(r) = reader {
                r.scan(&im)?
            } else {
                crate::ocr::Reading {
                    size: im.dimensions(),
                    ..Default::default()
                }
            };
            if let Some(c) = cache {
                let _ = c.put(&key, &result);
            }
            decoded = Some(im);
            result
        };
        (self.w, self.h) = result.size;
        self.region = result.region;
        self.conflict = result.conflict;
        self.can_crop = self.region.is_some() || crate::ocr::supports_strip(self.w, self.h);
        self.auto = result.time;
        self.votes = result.votes;
        self.raw = self
            .auto
            .map(|d| d.format("%Y.%m.%d %H:%M").to_string())
            .unwrap_or_default();
        self.status = "ready".into();
        self.edit("")?;
        Ok((bytes, decoded))
    }
    pub fn edit(&mut self, s: &str) -> Result<()> {
        let (time, source, clock) = if s.is_empty() {
            match self.auto {
                Some(d) => (d.format("%Y-%m-%d %H:%M").to_string(), "ocr", true),
                None => (String::new(), "none", false),
            }
        } else {
            let date = if s.len() == 10 {
                NaiveDate::parse_from_str(s, "%Y-%m-%d")?
            } else {
                NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M")?.date()
            };
            ensure!(
                (1990..=2100).contains(&date.year()) && matches!(s.len(), 10 | 16),
                "日期超出范围"
            );
            (s.to_string(), "manual", s.len() > 10)
        };
        self.time = time;
        self.source = source.into();
        self.clock = clock;
        Ok(())
    }
    pub fn date(&self) -> Option<NaiveDateTime> {
        if self.clock {
            NaiveDateTime::parse_from_str(&self.time, "%Y-%m-%d %H:%M").ok()
        } else {
            NaiveDate::parse_from_str(&self.time, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
        }
    }
}
pub fn hash(data: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(data).into()
}
pub fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    let f = File::open(path)?;
    ensure!(f.metadata()?.len() <= 128 << 20, "单张超过128 MB");
    let mut bytes = Vec::new();
    f.take((128 << 20) + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 128 << 20, "单张超过128 MB");
    Ok(bytes)
}
pub fn decode(bytes: &[u8]) -> Result<RgbImage> {
    let mut d = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let (w, h) = d.dimensions();
    ensure!(
        w > 0
            && h > 0
            && w <= 20000
            && h <= 20000
            && d.total_bytes() <= 160 << 20
            && u64::from(w) * u64::from(h) <= 40_000_000,
        "图片尺寸超限"
    );
    let orientation = d.orientation()?;
    let mut im = DynamicImage::from_decoder(d)?;
    im.apply_orientation(orientation);
    Ok(im.into_rgb8())
}
fn wanted(s: &str) -> bool {
    let name = s.rsplit('/').next().unwrap_or("");
    !name.starts_with('.')
        && !name.contains("_6寸")
        && matches!(
            name.rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str(),
            "jpg" | "jpeg" | "png" | "webp" | "bmp" | "tiff" | "tif" | "gif"
        )
}
pub fn collect(
    paths: &[PathBuf],
    tmp: &Path,
    exclude: Option<&Path>,
) -> Result<(Vec<Photo>, Vec<String>)> {
    let mut files = vec![];
    let mut warnings = vec![];
    let mut remaining = 20u64 << 30;
    let exclude = exclude.and_then(|p| p.canonicalize().ok());
    for src in paths {
        let root = if src.is_dir() {
            src.as_path()
        } else {
            src.parent().unwrap_or(src)
        };
        let walk = WalkDir::new(src)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.depth() == 0
                    || (!e.file_name().to_string_lossy().starts_with('.')
                        && (!e.file_type().is_dir()
                            || exclude.is_none()
                            || e.path().canonicalize().ok() != exclude))
            });
        for entry in walk {
            let e = match entry {
                Ok(v) => v,
                Err(e) => {
                    warnings.push(e.to_string());
                    continue;
                }
            };
            if !e.file_type().is_file() {
                continue;
            }
            let path = e.into_path();
            let name = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if name.to_lowercase().ends_with(".zip") {
                let mut ar = match zip::ZipArchive::new(File::open(&path)?) {
                    Ok(ar) => ar,
                    Err(e) => {
                        warnings.push(format!("{name}: {e}"));
                        continue;
                    }
                };
                ensure!(ar.len() <= 50000, "压缩包条目过多");
                for i in 0..ar.len() {
                    let z = ar.by_index(i)?;
                    let raw = z.name_raw();
                    let key = std::str::from_utf8(raw)
                        .map(str::to_owned)
                        .unwrap_or_else(|_| encoding_rs::GBK.decode(raw).0.into_owned())
                        .replace('\\', "/");
                    if !wanted(&key)
                        || key.starts_with("__MACOSX/")
                        || z.is_dir()
                        || z.is_symlink()
                        || z.enclosed_name().is_none()
                        || key.split('/').any(|p| matches!(p, ".." | "" | "."))
                    {
                        continue;
                    }
                    ensure!(
                        files.len() < 20000 && z.size() <= remaining.min(128 << 20),
                        "压缩包超出限制"
                    );
                    let dst = tmp.join(Uuid::new_v4().to_string());
                    let mut out = File::create_new(&dst)?;
                    let n = std::io::copy(&mut z.take(remaining.min(128 << 20) + 1), &mut out)?;
                    ensure!(n <= remaining.min(128 << 20), "解压超出限制");
                    remaining -= n;
                    files.push(Photo {
                        name: format!("{name}/{key}"),
                        path: dst,
                        archived: true,
                        ..Default::default()
                    });
                }
            } else if wanted(&name) {
                ensure!(files.len() < 20000, "一次最多两万张");
                files.push(Photo {
                    path,
                    name,
                    ..Default::default()
                });
            } else if !src.is_dir() {
                warnings.push(format!("跳过 {name}"))
            }
        }
    }
    files.sort_by(|a, b| natord::compare(&a.name, &b.name));
    for (i, f) in files.iter_mut().enumerate() {
        f.id = i + 1;
    }
    Ok((files, warnings))
}

const NS: &str = "https://github.com/eleost04/stampsort/ns/1.0/";
fn exif(d: NaiveDateTime) -> Vec<u8> {
    let mut buf = b"Exif\0\0II*\0\x08\0\0\0".to_vec();
    fn entry(buf: &mut Vec<u8>, tag: u16, kind: u16, count: u32, offset: u32) {
        buf.extend(tag.to_le_bytes());
        buf.extend(kind.to_le_bytes());
        buf.extend(count.to_le_bytes());
        buf.extend(offset.to_le_bytes());
    }
    buf.extend(3u16.to_le_bytes());
    entry(&mut buf, 0x131, 2, 10, 80);
    entry(&mut buf, 0x132, 2, 20, 90);
    entry(&mut buf, 0x8769, 4, 1, 50);
    buf.extend([0; 4]);
    buf.extend(2u16.to_le_bytes());
    for tag in [0x9003, 0x9004] {
        entry(&mut buf, tag, 2, 20, 90);
    }
    buf.extend([0; 4]);
    buf.extend(b"stampsort\0");
    buf.extend(d.format("%Y:%m:%d %H:%M:%S").to_string().bytes());
    buf.push(0);
    buf
}
pub fn mark(data: &[u8], p: &Photo) -> Result<Vec<u8>> {
    let Some(date) = p.date() else {
        return Ok(data.to_vec());
    };
    if !data.starts_with(&[255, 216]) {
        return Ok(data.to_vec());
    }
    let mut i = 2;
    let mut segs = vec![];
    loop {
        let h = data.get(i..i + 4).context("JPEG 段不完整")?;
        ensure!(h[0] == 255, "JPEG 标记无效");
        if matches!(h[1], 0xda | 0xd9) {
            break;
        }
        let n = u16::from_be_bytes([h[2], h[3]]) as usize;
        ensure!(n >= 2 && i + 2 + n <= data.len(), "JPEG 长度无效");
        let seg = &data[i..i + 2 + n];
        i += 2 + n;
        if seg[1] == 225
            && seg[4..].starts_with(b"http://ns.adobe.com/xap/1.0/\0")
            && seg.windows(NS.len()).any(|x| x == NS.as_bytes())
        {
            continue;
        }
        segs.push(seg);
    }
    let mut out = data[..2].to_vec();
    if segs.first().is_some_and(|s| s[1] == 224) {
        out.extend(segs.remove(0))
    }
    let ex = segs
        .iter()
        .position(|seg| seg[1] == 0xe1 && seg[4..].starts_with(b"Exif\0\0"));
    if let Some(idx) = ex {
        out.extend(segs.remove(idx));
    }
    let mut append = |b: &[u8]| {
        out.extend([255, 225]);
        out.extend(((b.len() + 2) as u16).to_be_bytes());
        out.extend(b);
    };
    if ex.is_none() {
        append(&exif(date))
    }
    let ts = date.format(if p.clock {
        "%Y-%m-%dT%H:%M:%S"
    } else {
        "%Y-%m-%d"
    });
    let xml = format!(
        "http://ns.adobe.com/xap/1.0/\0<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:stampsort='{NS}' stampsort:Time=\"{ts}\" stampsort:Clock=\"{}\" stampsort:Source=\"{}\"/></rdf:RDF></x:xmpmeta>",
        p.clock, p.source
    );
    append(xml.as_bytes());
    for s in segs {
        out.extend(s)
    }
    out.extend(&data[i..]);
    Ok(out)
}
pub fn output_date(path: &Path) -> Option<String> {
    let mut buf = vec![];
    File::open(path)
        .ok()?
        .take(65536)
        .read_to_end(&mut buf)
        .ok()?;
    let s = String::from_utf8_lossy(&buf);
    Some(
        s.split_once(NS)?
            .1
            .split_once("stampsort:Time=\"")?
            .1
            .get(..10)?
            .to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn correction_and_reset() {
        let mut p = Photo {
            auto: Some(
                NaiveDate::from_ymd_opt(2026, 11, 3)
                    .unwrap()
                    .and_hms_opt(14, 25, 0)
                    .unwrap(),
            ),
            ..Default::default()
        };
        p.edit("2024-02-29").unwrap();
        assert!(!p.clock);
        assert!(p.edit("2026-02-29 12:00").is_err());
        p.edit("").unwrap();
        assert_eq!(p.time, "2026-11-03 14:25");
        assert_eq!(p.source, "ocr");
    }
    #[test]
    fn marking_preserves_image_and_existing_exif() {
        let jpg = crate::print::jpeg(&RgbImage::new(50, 40), 95, 300).unwrap();
        let mut p = Photo::default();
        p.edit("2026-11-03 14:25").unwrap();
        let tagged = mark(&jpg, &p).unwrap();
        assert_eq!(mark(&tagged, &p).unwrap(), tagged);
        p.edit("2026-12-01 02:04").unwrap();
        let next = mark(&tagged, &p).unwrap();
        let s = String::from_utf8_lossy(&next);
        assert!(s.contains("2026:11:03 14:25:00") && s.contains("2026-12-01T02:04:00"));
        assert_eq!(s.matches(NS).count(), 1);
        assert_eq!(decode(&jpg).unwrap(), decode(&next).unwrap());
    }
}
