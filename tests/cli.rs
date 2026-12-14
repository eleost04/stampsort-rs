use std::{fs, io::Write, path::Path, process::Command};

const STRIP: &[u8] = include_bytes!("strip.png");
fn run(path: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_stampsort"))
        .args(args)
        .current_dir(path)
        .output()
        .unwrap()
}
fn success(path: &Path, args: &[&str]) {
    let result = run(path, args);
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
#[test]
fn watermark_beats_name_and_repeated_runs_are_idempotent() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    fs::write(dir.join("IMG_19991231_235900.png"), STRIP).unwrap();
    for _ in 0..2 {
        success(dir, &["sort", "IMG_19991231_235900.png", "-o", "out"]);
    }
    let folder = dir.join("out/2017/06/07");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    assert_eq!(
        fs::read(folder.join("2017-06-07_05-02.png")).unwrap(),
        STRIP
    );
    assert!(dir.join("IMG_19991231_235900.png").is_file());
}
#[test]
fn review_never_moves_archives() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    image::RgbImage::new(530, 100)
        .save(dir.join("202601011200.png"))
        .unwrap();
    success(dir, &["all", "--move", "202601011200.png", "-o", "out"]);
    assert!(dir.join("202601011200.png").exists());
    assert_eq!(fs::read_dir(dir.join("out")).unwrap().count(), 1);
    let report = fs::read_to_string(dir.join("out/report.csv")).unwrap();
    assert!(report.contains("待核验") && report.contains("none"));
    success(
        dir,
        &[
            "sort",
            "202601011200.png",
            "--move",
            "--copy-review",
            "-o",
            "out",
        ],
    );
    assert!(dir.join("out/待核验/202601011200.png").is_file());
    assert!(dir.join("202601011200.png").exists());
}
#[test]
fn zip_and_custom_templates() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    let mut z = zip::ZipWriter::new(fs::File::create(dir.join("photos.zip")).unwrap());
    for name in ["目录/测试.png", "目录/测试_6寸.png", "../outside.png"] {
        z.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(STRIP).unwrap();
    }
    z.finish().unwrap();
    success(
        dir,
        &[
            "sort",
            "photos.zip",
            "--sort-dir",
            "{年}\\{月份}月\\{日期}",
            "-o",
            "out",
            "--move",
        ],
    );
    assert!(
        dir.join("out/2017/6月/2017-06-07/2017-06-07_05-02.png")
            .is_file()
    );
    assert!(!dir.join("outside.png").exists());
    assert!(dir.join("photos.zip").exists());
    assert_eq!(
        fs::read_to_string(dir.join("out/report.csv"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    assert!(
        !run(
            dir,
            &["sort", "photos.zip", "--sort-dir", "../escape", "-o", "out"]
        )
        .status
        .success()
    );
}
#[test]
fn print_and_pdf() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    fs::write(dir.join("time.png"), STRIP).unwrap();
    success(
        dir,
        &[
            "all", "time.png", "--dpi", "60", "--bleed", "2.5", "-o", "out",
        ],
    );
    let print = dir.join("out/6寸/2017/06/07");
    let img = print.join("2017-06-07_05-02_6寸.jpg");
    assert_eq!(image::image_dimensions(&img).unwrap(), (360, 240));
    let bytes = fs::read(img).unwrap();
    assert!(bytes.windows(19).any(|s| s == b"2017:06:07 05:02:00"));
    assert_eq!(
        image::image_dimensions(print.join("2017-06-07_05-02_6寸_出血2.5%.jpg")).unwrap(),
        (372, 248)
    );
    let pdf = fs::read(print.join("待打印_横版.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF-1.4") && pdf.ends_with(b"%%EOF\n"));
    success(
        dir,
        &[
            "print", "time.png", "--no-jpg", "--mode", "crop", "--dpi", "72", "-o", "pdf",
        ],
    );
    assert!(dir.join("pdf/待打印_横版.pdf").is_file());
    assert!(!dir.join("pdf/time_6寸.jpg").exists());
}
