use crate::{
    ocr::Reader,
    photo::{self, Photo},
    print,
};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Local};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::{NamedTempFile, TempDir};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub mode: String,
    pub layout: String,
    pub pdf: bool,
    pub bleed: f64,
    pub out_dir: PathBuf,
    pub new_folder: bool,
    pub sort_template: String,
    pub print_template: String,
    #[serde(rename = "pdfTemplate")]
    pub pdf_template: String,
    pub name_format: String,
    pub print_flat: bool,
    pub no_mark: bool,
    pub copy_review: bool,
    pub report: bool,
    pub dpi: u32,
    pub quality: u8,
    pub workers: usize,
    pub deduplicate: bool,
    pub no_auto_update: bool,
    pub update_source: String,
    pub update_proxies: String,
    #[serde(skip)]
    pub crop_top: i32,
    #[serde(skip)]
    pub crop_ratio: f64,
    #[serde(skip)]
    pub no_jpg: bool,
    #[serde(skip)]
    pub chunk: usize,
    #[serde(skip)]
    pub move_files: bool,
    #[serde(skip)]
    pub desktop: bool,
}
impl Default for Options {
    fn default() -> Self {
        let home = directories::UserDirs::new();
        let base = home
            .as_ref()
            .map(|d| d.picture_dir().unwrap_or(d.home_dir()))
            .unwrap_or(Path::new("."));
        Self {
            mode: "all".into(),
            layout: "c".into(),
            pdf: true,
            bleed: 0.,
            out_dir: base.join("stampsort"),
            new_folder: false,
            sort_template: "分类/{年}/{月}/{日}".into(),
            print_template: "6寸/{年}/{月}/{日}".into(),
            pdf_template: "待打印".into(),
            name_format: "datetime".into(),
            print_flat: false,
            no_mark: false,
            copy_review: false,
            report: false,
            dpi: 300,
            quality: 95,
            workers: 0,
            deduplicate: true,
            no_auto_update: false,
            update_source: "auto".into(),
            update_proxies: String::new(),
            crop_top: -1,
            crop_ratio: 0.5,
            no_jpg: false,
            chunk: 30,
            move_files: false,
            desktop: false,
        }
    }
}
impl Options {
    pub fn batch(mode: &str, out: PathBuf) -> Self {
        let mut o = Self {
            mode: mode.into(),
            out_dir: out,
            report: true,
            pdf: mode == "all",
            pdf_template: String::new(),
            print_flat: mode == "print",
            ..Default::default()
        };
        if mode == "sort" {
            o.sort_template = "{年}/{月}/{日}".into()
        }
        o
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.mode.as_str(), "print" | "all" | "sort")
                && matches!(self.layout.as_str(), "c" | "crop"),
            "无效的处理模式"
        );
        ensure!(
            (1..=600).contains(&self.dpi)
                && (1..=100).contains(&self.quality)
                && (0.0..=10.).contains(&self.bleed)
                && (0.0..=1.).contains(&self.crop_ratio)
                && self.chunk > 0
                && self.workers <= 128,
            "打印或并发参数超出范围"
        );
        ensure!(!self.out_dir.as_os_str().is_empty(), "请选择保存位置");
        ensure!(
            !self.move_files || self.mode != "print",
            "只打印时不能移动原图"
        );
        for template in [
            &self.sort_template,
            &self.print_template,
            &self.pdf_template,
        ] {
            validate_template(template)?;
        }
        Ok(())
    }
    pub fn parallel(&self) -> usize {
        let n = std::thread::available_parallelism().map_or(2, usize::from);
        concurrency(self.workers, n, crate::native::free_mib())
    }
}
fn concurrency(workers: usize, threads: usize, mib: Option<usize>) -> usize {
    let desired = if workers == 0 {
        threads.div_ceil(3).clamp(1, 4)
    } else {
        workers.min(6)
    };
    let capacity = mib.map_or(3, |free| free.saturating_sub(1024) / 512);
    desired.min(capacity).min(threads).max(1)
}
#[test]
fn desktop_limits() {
    assert_eq!(concurrency(0, 12, Some(8192)), 4);
    assert_eq!(concurrency(6, 12, Some(8192)), 6);
    assert_eq!(concurrency(6, 12, Some(1300)), 1);
}
fn validate_template(t: &str) -> Result<()> {
    ensure!(
        t.chars().count() <= 200
            && !t.contains([':', '*', '?', '"', '<', '>', '|'])
            && !t.chars().any(char::is_control),
        "目录模板含非法字符或过长"
    );
    for part in t.split(['/', '\\']) {
        ensure!(!part.trim().ends_with('.'), "文件夹不能以点结束")
    }
    let mut s = t.to_owned();
    for key in ["{年}", "{月}", "{月份}", "{日}", "{日期}"] {
        s = s.replace(key, "");
    }
    ensure!(!s.contains(['{', '}']), "未知的目录占位符");
    Ok(())
}
fn render(template: &str, p: &Photo) -> String {
    let mut parts: Vec<_> = template
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if let Some(d) = p.date() {
        parts
            .join("/")
            .replace("{日期}", &d.format("%Y-%m-%d").to_string())
            .replace("{年}", &d.year().to_string())
            .replace("{月份}", &d.month().to_string())
            .replace("{月}", &format!("{:02}", d.month()))
            .replace("{日}", &format!("{:02}", d.day()))
    } else {
        parts.retain(|v| !v.contains('{'));
        parts.push("待核验");
        parts.join("/")
    }
}
fn safe_name(s: &str) -> String {
    let s = s
        .trim_matches(['.', ' '])
        .replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
    if s.is_empty() {
        "photo".into()
    } else {
        s.chars().take(120).collect()
    }
}
fn target(root: &Path, rel: &Path) -> Result<PathBuf> {
    ensure!(
        rel.components()
            .all(|c| matches!(c, std::path::Component::Normal(_))),
        "无效输出路径"
    );
    let dst = root.join(rel);
    let dir = dst.parent().context("没有上级目录")?;
    fs::create_dir_all(dir)?;
    ensure!(
        dir.canonicalize()?.starts_with(root) && !dst.is_symlink(),
        "不能写出保存目录"
    );
    Ok(dst)
}
pub fn atomic(dst: &Path, data: &[u8]) -> Result<()> {
    let mut tmp = NamedTempFile::new_in(dst.parent().context("路径无效")?)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(dst)?;
    Ok(())
}
fn save(root: &Path, dir: &str, stem: &str, ext: &str, data: &[u8]) -> Result<PathBuf> {
    for i in 1..=100000 {
        let suffix = if i == 1 {
            String::new()
        } else {
            format!("_{i}")
        };
        let rel = Path::new(dir).join(format!("{stem}{suffix}.{ext}"));
        let dst = target(root, &rel)?;
        if dst.exists() {
            if dst.is_file()
                && dst.metadata()?.len() == data.len() as u64
                && fs::read(&dst)? == data
            {
                return Ok(rel);
            }
            continue;
        }
        let mut temp = NamedTempFile::new_in(dst.parent().unwrap())?;
        temp.write_all(data)?;
        temp.as_file().sync_all()?;
        match temp.persist_noclobber(&dst) {
            Ok(_) => return Ok(rel),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("重名文件过多")
}
#[derive(Default, Serialize, Clone, Debug)]
pub struct Row {
    pub name: String,
    pub time: String,
    pub source: String,
    pub raw: String,
    pub cached: bool,
    pub sorted: PathBuf,
    pub print: PathBuf,
    pub err: String,
    pub warnings: Vec<String>,
    pub crop: u32,
    pub squash: f64,
}
#[derive(Default, Serialize, Clone)]
pub struct Summary {
    pub ok: usize,
    pub failed: usize,
    pub unknown: usize,
    pub pdfs: Vec<PathBuf>,
    pub report: Option<PathBuf>,
    pub results: Vec<Row>,
}
#[derive(Default)]
struct Pages {
    files: BTreeSet<PathBuf>,
    dirs: BTreeSet<PathBuf>,
}
struct Export<'a> {
    root: PathBuf,
    o: &'a Options,
    temp: TempDir,
    groups: BTreeMap<(String, String, bool), Pages>,
}
// Keep CPU-intensive work parallel, then commit names and pages in input order.
#[derive(Default)]
struct Prepared {
    data: Vec<u8>,
    encoded: Vec<u8>,
    bleed: Option<Vec<u8>>,
    top: u32,
    ratio: f64,
    portrait: bool,
}
fn prepare(o: &Options, p: &mut Photo, reader: Option<&Reader>) -> Result<Prepared> {
    let (data, decoded) = p.load(reader, false)?;
    let mut out = Prepared::default();
    if p.date().is_none() {
        if o.copy_review {
            out.data = data
        }
        return Ok(out);
    }
    let mark = |bytes: Vec<u8>| {
        if o.no_mark {
            Ok(bytes)
        } else {
            photo::mark(&bytes, p)
        }
    };
    if o.mode != "sort" {
        let img = match decoded {
            Some(im) => im,
            None => photo::decode(&data)?,
        };
        let (im, top, ratio) = print::layout(&img, o, p.region);
        drop(img);
        out.top = top;
        out.ratio = ratio;
        out.portrait = im.height() > im.width();
        let encode = |img| mark(print::jpeg(img, o.quality, o.dpi)?);
        out.encoded = encode(&im)?;
        if !o.no_jpg && o.bleed > 0. {
            out.bleed = Some(encode(&print::bleed(&im, o.bleed))?);
        }
    }
    if o.mode != "print" {
        out.data = mark(data)?;
    }
    Ok(out)
}
impl Export<'_> {
    fn one(&mut self, p: &Photo, r: &mut Row, prepared: Prepared) -> Result<()> {
        let o = self.o;
        let Prepared {
            data,
            encoded,
            bleed,
            top,
            ratio,
            portrait,
        } = prepared;
        let orig = Path::new(&p.name);
        let origstem = safe_name(&orig.file_stem().unwrap_or_default().to_string_lossy());
        let mut stem = match p.date() {
            Some(d) if o.name_format != "orig" => d
                .format(if !p.clock {
                    "%Y-%m-%d"
                } else if o.name_format == "time" {
                    "%H-%M"
                } else {
                    "%Y-%m-%d_%H-%M"
                })
                .to_string(),
            _ => origstem.clone(),
        };
        let ext = orig
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        let ext = if ext == "jpeg" { "jpg" } else { &ext };
        // A failed read is never a reason to move an archive photo or send it to the printer.
        if p.date().is_none() {
            r.warnings.push("待核验，原文件未移动，未生成打印页".into());
            if o.copy_review {
                r.sorted = save(&self.root, &render(&o.sort_template, p), &stem, ext, &data)?;
            }
            return Ok(());
        }
        if o.mode != "print" {
            r.sorted = save(&self.root, &render(&o.sort_template, p), &stem, ext, &data)?;
            stem = r.sorted.file_stem().unwrap().to_string_lossy().into_owned();
        }
        if o.mode != "sort" {
            let dir = if o.mode == "print" && o.print_flat {
                stem = origstem;
                String::new()
            } else {
                render(&o.print_template, p)
            };
            r.crop = top;
            r.squash = ratio * 100.;
            let file = if o.no_jpg {
                let file = self.temp.path().join(format!("{}.jpg", p.id));
                fs::write(&file, encoded)?;
                file
            } else {
                r.print = save(&self.root, &dir, &format!("{stem}_6寸"), "jpg", &encoded)?;
                if let Some(b) = bleed {
                    let prefix = r.print.file_stem().unwrap().to_string_lossy();
                    save(
                        &self.root,
                        &dir,
                        &format!("{prefix}_出血{}%", o.bleed),
                        "jpg",
                        &b,
                    )?;
                }
                self.root.join(&r.print)
            };
            if o.pdf {
                let (pdfdir, day) = if o.pdf_template.is_empty() {
                    (dir.clone(), String::new())
                } else {
                    (render(&o.pdf_template, p), p.time[..10].to_owned())
                };
                let group = self.groups.entry((pdfdir, day, portrait)).or_default();
                group.files.insert(file);
                if !o.no_jpg {
                    group.dirs.insert(self.root.join(dir));
                }
            }
        }
        Ok(())
    }
    fn pdfs(&mut self, cancel: &AtomicBool) -> Result<Vec<PathBuf>> {
        let mut out = vec![];
        for ((dir, day, portrait), mut group) in std::mem::take(&mut self.groups) {
            if self.o.desktop && !self.o.new_folder && !day.is_empty() {
                for folder in group.dirs {
                    for entry in fs::read_dir(folder)? {
                        let path = entry?.path();
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        if !name.contains("_6寸")
                            || name.contains("_出血")
                            || !name.ends_with(".jpg")
                            || path.is_symlink()
                            || group.files.contains(&path)
                        {
                            continue;
                        }
                        if (photo::output_date(&path).as_ref() == Some(&day)
                            || name.starts_with(&format!("{day}_")))
                            && let Ok((w, h)) = image::image_dimensions(&path)
                            && (h > w) == portrait
                        {
                            group.files.insert(path);
                        }
                    }
                }
            }
            let mut files: Vec<_> = group.files.into_iter().collect();
            files.sort_by(|a, b| natord::compare(&a.to_string_lossy(), &b.to_string_lossy()));
            let tag = if portrait { "竖版" } else { "横版" };
            let date = if day.is_empty() {
                String::new()
            } else {
                format!("{day}_")
            };
            let prefix = format!("待打印_{date}{tag}");
            let manifest = target(&self.root, &Path::new(&dir).join(format!(".{prefix}.json")))?;
            let previous: BTreeMap<String, String> = fs::read(&manifest)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            let mut current = BTreeMap::new();
            for (i, pages) in files.chunks(self.o.chunk).enumerate() {
                ensure!(!cancel.load(Ordering::Relaxed), "已取消");
                let part = if files.len() > self.o.chunk {
                    format!("_{}", i + 1)
                } else {
                    String::new()
                };
                let name = format!("{prefix}{part}.pdf");
                let rel = Path::new(&dir).join(&name);
                let dst = target(&self.root, &rel)?;
                let mut tmp = NamedTempFile::new_in(dst.parent().unwrap())?;
                print::pdf(tmp.as_file_mut(), pages, portrait)?;
                tmp.as_file().sync_all()?;
                current.insert(name, digest(tmp.path())?);
                tmp.persist(&dst)?;
                out.push(rel);
            }
            // Only retire this group's unchanged volumes from the previous successful run.
            for (name, hash) in previous {
                let Some(part) = name
                    .strip_prefix(&prefix)
                    .and_then(|s| s.strip_suffix(".pdf"))
                else {
                    continue;
                };
                if current.contains_key(&name)
                    || !(part.is_empty()
                        || part
                            .strip_prefix('_')
                            .is_some_and(|s| s.parse::<usize>().is_ok()))
                {
                    continue;
                }
                let old = target(&self.root, &Path::new(&dir).join(name))?;
                if old.is_file() && digest(&old)? == hash {
                    fs::remove_file(old)?;
                }
            }
            atomic(&manifest, &serde_json::to_vec(&current)?)?;
        }
        Ok(out)
    }
}
fn digest(path: &Path) -> Result<String> {
    use sha2::Digest;
    let mut sha = sha2::Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

fn finish_moves(
    o: &Options,
    root: &Path,
    photos: &[Photo],
    rows: &[Row],
    cancel: &AtomicBool,
) -> Result<()> {
    let mut pending = BTreeMap::new();
    for (p, r) in photos.iter().zip(rows) {
        if p.archived || p.date().is_none() || r.sorted.as_os_str().is_empty() {
            continue;
        }
        let dst = root.join(&r.sorted);
        if p.path.canonicalize()? == dst.canonicalize()? {
            continue;
        }
        let data = photo::read_bytes(&p.path)?;
        ensure!(
            Some(photo::hash(&data)) == p.fingerprint,
            "原文件已更改，取消移动"
        );
        let expected = if o.no_mark {
            data
        } else {
            photo::mark(&data, p)?
        };
        ensure!(fs::read(&dst)? == expected, "分类副本校验失败，取消移动");
        pending.insert(&p.path, p.fingerprint);
    }
    for (path, fingerprint) in pending {
        ensure!(!cancel.load(Ordering::Relaxed), "已取消");
        ensure!(
            Some(photo::hash(&photo::read_bytes(path)?)) == fingerprint,
            "原文件已更改，停止移动"
        );
        fs::remove_file(path)?;
    }
    Ok(())
}
pub fn run(
    o: &Options,
    photos: &mut [Photo],
    reader: Option<&Reader>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, &Row),
) -> Result<Summary> {
    o.validate()?;
    fs::create_dir_all(&o.out_dir)?;
    let mut export = Export {
        root: o.out_dir.canonicalize()?,
        o,
        temp: tempfile::tempdir()?,
        groups: BTreeMap::new(),
    };
    let mut sum = Summary::default();
    let workers = o.parallel();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers.max(2))
        .build()?;
    for chunk in photos.chunks_mut(workers) {
        ensure!(!cancel.load(Ordering::Relaxed), "已取消");
        let results: Vec<_> = pool.install(|| {
            chunk
                .par_iter_mut()
                .map(|p| {
                    ensure!(!cancel.load(Ordering::Relaxed), "已取消");
                    prepare(o, p, reader)
                })
                .collect()
        });
        for (p, result) in chunk.iter().zip(results) {
            ensure!(!cancel.load(Ordering::Relaxed), "已取消");
            let mut row = Row {
                name: p.name.clone(),
                time: p.time.clone(),
                source: p.source.clone(),
                raw: p.raw.clone(),
                cached: p.cached,
                ..Default::default()
            };
            match result.and_then(|out| export.one(p, &mut row, out)) {
                Ok(()) => {
                    if p.date().is_none() {
                        sum.unknown += 1
                    } else {
                        sum.ok += 1;
                    }
                }
                Err(e) => {
                    sum.failed += 1;
                    row.err = format!("{e:#}")
                }
            }
            progress(sum.results.len() + 1, &row);
            sum.results.push(row);
        }
    }
    sum.pdfs = export.pdfs(cancel)?;
    if o.report {
        let name = if o.desktop && !o.new_folder {
            format!(
                "导出记录/{}.csv",
                Local::now().format("%Y-%m-%d %H%M%S-%3f")
            )
        } else {
            "report.csv".into()
        };
        let mut csv = csv::Writer::from_writer(vec![0xef, 0xbb, 0xbf]);
        csv.write_record([
            "序号",
            "原文件",
            "时间",
            "来源",
            "识别原文",
            "分类后",
            "6寸文件",
            "裁顶px",
            "主体压缩%",
            "备注",
            "识别缓存",
        ])?;
        for (i, r) in sum.results.iter().enumerate() {
            let note = if r.err.is_empty() {
                r.warnings.join("；")
            } else {
                r.err.clone()
            };
            let text = |s: &str| {
                if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
                    format!("'{s}")
                } else {
                    s.to_owned()
                }
            };
            csv.write_record([
                (i + 1).to_string(),
                text(&r.name),
                r.time.clone(),
                r.source.clone(),
                r.raw.clone(),
                text(&r.sorted.to_string_lossy()),
                text(&r.print.to_string_lossy()),
                r.crop.to_string(),
                format!("{:.2}", r.squash),
                text(&note),
                r.cached.to_string(),
            ])?;
        }
        atomic(&target(&export.root, Path::new(&name))?, &csv.into_inner()?)?;
        sum.report = Some(name.into());
    }
    if o.move_files && sum.failed == 0 {
        finish_moves(o, &export.root, photos, &sum.results, cancel)?;
    }
    Ok(sum)
}
