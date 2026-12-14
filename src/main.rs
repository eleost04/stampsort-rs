#![cfg_attr(windows, windows_subsystem = "windows")]
mod cache;
mod desktop;
mod job;
mod locate;
mod native;
mod ocr;
mod photo;
mod print;
mod update;
mod web;
use anyhow::{Result, ensure};
use clap::{Args, Parser, Subcommand};
use job::Options;
use ocr::Reader;
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

#[derive(Parser)]
#[command(version, about = "StampSort 水印照片分类与 6 寸排版")]
struct Cli {
    #[command(subcommand)]
    cmd: Command,
}
#[derive(Subcommand)]
enum Command {
    /// 分类、6 寸及 PDF
    All(Batch),
    /// 复制到日期目录
    Sort(Batch),
    /// 生成 6 寸打印文件
    Print(Batch),
    /// 启动网页服务
    Web(Web),
    /// 桌面核验与导出
    Gui(Gui),
    Healthcheck,
    Version,
}
#[derive(Args)]
struct Batch {
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    #[arg(short = 'o', long)]
    out: Option<PathBuf>,
    #[arg(long = "move")]
    move_files: bool,
    #[arg(long)]
    no_ocr: bool,
    /// 启用本地识别缓存，指定 SQLite 文件
    #[arg(long)]
    cache: Option<PathBuf>,
    #[arg(long, default_value = "c")]
    mode: String,
    #[arg(long, default_value_t = 300)]
    dpi: u32,
    #[arg(long, default_value_t = 0.5)]
    crop_ratio: f64,
    #[arg(long,default_value_t=-1,allow_hyphen_values=true)]
    crop_top: i32,
    #[arg(long,num_args=0..=1,require_equals=true,default_missing_value="true")]
    pdf: Option<bool>,
    #[arg(long)]
    no_pdf: bool,
    #[arg(long, default_value_t = 0.)]
    bleed: f64,
    #[arg(long, default_value_t = 30)]
    chunk: usize,
    #[arg(long, default_value_t = 95)]
    quality: u8,
    #[arg(long)]
    no_jpg: bool,
    #[arg(short = 'j', long, default_value_t = 0)]
    workers: usize,
    #[arg(long)]
    no_mark: bool,
    #[arg(long)]
    no_report: bool,
    /// 额外复制待核验照片，仍然不移动、不打印
    #[arg(long)]
    copy_review: bool,
    #[arg(long)]
    sort_dir: Option<String>,
    #[arg(long)]
    print_dir: Option<String>,
    #[arg(long)]
    pdf_dir: Option<String>,
    #[arg(long,default_value="datetime",value_parser=["datetime","orig","time"])]
    name_format: String,
}
#[derive(Args)]
pub struct Web {
    #[arg(long, env = "STAMPSORT_ADDR", default_value = "127.0.0.1:8930")]
    addr: String,
    #[arg(long, env = "STAMPSORT_DATA")]
    data: Option<PathBuf>,
    #[arg(
        long,
        env = "STAMPSORT_PASSWORD",
        hide_env_values = true,
        default_value = ""
    )]
    password: String,
    #[arg(long, env = "STAMPSORT_MAX_UPLOAD_MB", default_value_t = 1024)]
    max_upload: usize,
    #[arg(long,default_value="24h",value_parser=humantime::parse_duration)]
    keep: Duration,
    #[arg(long)]
    no_auth: bool,
    #[arg(long)]
    no_ocr: bool,
}
#[derive(Args)]
pub struct Gui {
    #[arg(long, default_value = "127.0.0.1:0")]
    addr: String,
    #[arg(long)]
    browser: bool,
    #[arg(long)]
    no_open: bool,
    #[arg(long)]
    no_ocr: bool,
    paths: Vec<PathBuf>,
}
fn reader(disabled: bool, path: Option<&std::path::Path>) -> Result<Option<Arc<Reader>>> {
    if disabled {
        Ok(None)
    } else {
        let mut r = Reader::new()?;
        r.cache = path.map(cache::Cache::open).transpose()?;
        Ok(Some(Arc::new(r)))
    }
}
fn batch(mode: &str, b: Batch) -> Result<()> {
    let first = &b.paths[0];
    let suffix = match mode {
        "all" => "整理",
        "sort" => "分类",
        _ => "6寸",
    };
    let dst = b.out.unwrap_or_else(|| {
        first.with_file_name(format!(
            "{}_{}",
            if first.is_dir() {
                first.file_name()
            } else {
                first.file_stem()
            }
            .unwrap_or_default()
            .to_string_lossy(),
            suffix
        ))
    });
    let mut o = Options::batch(mode, dst);
    o.layout = b.mode;
    o.dpi = b.dpi;
    o.chunk = b.chunk;
    o.crop_top = b.crop_top;
    o.crop_ratio = b.crop_ratio;
    o.no_jpg = b.no_jpg;
    o.quality = b.quality;
    o.bleed = b.bleed;
    o.no_mark = b.no_mark;
    o.report = !b.no_report;
    o.copy_review = b.copy_review;
    o.workers = b.workers;
    o.move_files = b.move_files;
    o.name_format = b.name_format;
    o.pdf = b.no_jpg || (!b.no_pdf && b.pdf.unwrap_or(o.pdf));
    if let Some(t) = b.print_dir {
        o.print_template = t;
        o.print_flat = false
    }
    if let Some(t) = b.sort_dir {
        o.sort_template = t
    }
    if let Some(t) = b.pdf_dir {
        o.pdf_template = t
    }
    o.validate()?;
    let tmp = tempfile::tempdir()?;
    let (mut photos, warnings) = photo::collect(&b.paths, tmp.path(), Some(&o.out_dir))?;
    for msg in warnings {
        eprintln!("{msg}")
    }
    ensure!(!photos.is_empty(), "没有可处理的图片");
    let total = photos.len();
    let model = reader(b.no_ocr, b.cache.as_deref())?;
    let sum = job::run(
        &o,
        &mut photos,
        model.as_deref(),
        &AtomicBool::new(false),
        |i, r| {
            println!(
                "[{i}/{total}] {}  {}",
                r.name,
                if !r.err.is_empty() {
                    &r.err
                } else if r.time.is_empty() {
                    "待核验"
                } else {
                    &r.time
                }
            )
        },
    )?;
    println!(
        "输出 {}，成功 {}，待核验 {}，失败 {}，PDF {} 份",
        o.out_dir.display(),
        sum.ok,
        sum.unknown,
        sum.failed,
        sum.pdfs.len()
    );
    ensure!(sum.failed == 0, "部分文件处理失败");
    Ok(())
}
fn main() -> Result<()> {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(u32::MAX);
    }
    let mut args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_none_or(|a| {
        !matches!(
            a.to_str(),
            Some(
                "all"
                    | "sort"
                    | "print"
                    | "gui"
                    | "web"
                    | "version"
                    | "healthcheck"
                    | "help"
                    | "--version"
                    | "--help"
                    | "-h"
                    | "-V"
                    | "-v"
            )
        )
    }) {
        if cfg!(windows) {
            args.insert(1, "gui".into())
        } else if args.len() > 1 {
            args.insert(1, "all".into())
        }
    }
    if args.get(1).is_some_and(|s| s == "-v") {
        args[1] = "version".into()
    }
    let cli = Cli::parse_from(args);
    match cli.cmd {
        Command::All(b) => batch("all", b),
        Command::Sort(b) => batch("sort", b),
        Command::Print(b) => batch("print", b),
        Command::Version => {
            println!("stampsort {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::Healthcheck => {
            let addr = std::env::var("STAMPSORT_ADDR").unwrap_or_default();
            let port = addr.rsplit_once(':').map_or("8930", |(_, p)| p);
            ureq::get(format!("http://127.0.0.1:{port}/"))
                .config()
                .timeout_global(Some(Duration::from_secs(3)))
                .build()
                .call()?;
            Ok(())
        }
        other => {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?;
            match other {
                Command::Web(w) => runtime.block_on(web::serve(w)),
                Command::Gui(g) => desktop::serve(g, &runtime),
                _ => unreachable!(),
            }
        }
    }
}
