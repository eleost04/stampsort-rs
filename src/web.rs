use crate::{
    Reader, Web,
    job::{self, Options},
    photo, reader,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Write,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tempfile::TempDir;
use tokio::{io::AsyncWriteExt, sync::Semaphore};
use uuid::Uuid;
pub type Api = Result<Json<Value>, Failure>;
pub struct Failure(pub StatusCode, pub String);
impl From<anyhow::Error> for Failure {
    fn from(e: anyhow::Error) -> Self {
        Self(StatusCode::BAD_REQUEST, format!("{e:#}"))
    }
}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
pub fn error(code: u16, msg: &str) -> Failure {
    Failure(StatusCode::from_u16(code).unwrap(), msg.into())
}
pub fn cookie(h: &HeaderMap, key: &str) -> String {
    h.get(header::COOKIE)
        .and_then(|x| x.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .filter_map(|s| s.trim().split_once('='))
        .find(|(k, _)| *k == key)
        .map_or(String::new(), |(_, v)| v.into())
}
pub fn assets(path: &str, desktop: bool) -> Response {
    macro_rules! asset {
        ($mime:expr,$p:literal) => {
            (
                [(header::CONTENT_TYPE, $mime)],
                &include_bytes!(concat!("../assets/", $p))[..],
            )
                .into_response()
        };
    }
    match (desktop, path) {
        (_, "prints.svg") => asset!("image/svg+xml", "prints.svg"),
        (false, "") => asset!("text/html; charset=utf-8", "web/index.html"),
        (false, "app.js") => asset!("application/javascript", "web/app.js"),
        (false, "sw.js") => asset!("application/javascript", "web/sw.js"),
        (false, "manifest.webmanifest") => {
            asset!("application/manifest+json", "web/manifest.webmanifest")
        }
        (false, "icon-192.png") => asset!("image/png", "web/icon-192.png"),
        (false, "icon-512.png") => asset!("image/png", "web/icon-512.png"),
        (true, "") => asset!("text/html; charset=utf-8", "desktop/index.html"),
        (true, "app.js") => asset!("application/javascript", "desktop/app.js"),
        (true, "app.css") => asset!("text/css", "desktop/app.css"),
        (true, "icon.png") => asset!("image/png", "desktop/icon.png"),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}
pub async fn receive(
    mut form: Multipart,
    dir: &std::path::Path,
    limit: usize,
) -> Result<(Vec<PathBuf>, HashMap<String, String>)> {
    let mut files = vec![];
    let mut opts = HashMap::new();
    let mut size = 0;
    while let Some(mut f) = form.next_field().await? {
        if let Some(name) = f.file_name() {
            let name = name.rsplit(['/', '\\']).next().unwrap_or("");
            ensure!(
                !name.is_empty()
                    && !matches!(name, "." | "..")
                    && !name.contains(':')
                    && files.len() < 20000,
                "文件名或数量无效"
            );
            let sub = dir.join(Uuid::new_v4().to_string());
            tokio::fs::create_dir(&sub).await?;
            let path = sub.join(name);
            let mut out = tokio::fs::File::create_new(&path).await?;
            while let Some(chunk) = f.chunk().await? {
                size += chunk.len();
                ensure!(size <= limit, "超出上传限制");
                out.write_all(&chunk).await?
            }
            out.flush().await?;
            files.push(path);
        } else {
            let k = f.name().unwrap_or("").to_string();
            let mut text = vec![];
            while let Some(chunk) = f.chunk().await? {
                ensure!(text.len() + chunk.len() <= 4096, "字段太长");
                text.extend(chunk);
            }
            opts.insert(k, String::from_utf8(text)?);
        }
    }
    ensure!(!files.is_empty(), "请选择文件");
    Ok((files, opts))
}
struct Task {
    zip: PathBuf,
    state: Mutex<Value>,
    cancel: AtomicBool,
    finished: Mutex<Option<SystemTime>>,
}
impl Task {
    fn discard(&self) {
        for p in [self.zip.with_extension("json"), self.zip.clone()] {
            if let Err(e) = std::fs::remove_file(p)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!("清理网页结果失败 {e}");
            }
        }
    }
    fn expired(&self, keep: Duration) -> bool {
        self.finished
            .lock()
            .unwrap()
            .is_some_and(|at| at.elapsed().unwrap_or_default() >= keep)
    }
}
fn restore(base: &std::path::Path, keep: Duration) -> Result<HashMap<String, Arc<Task>>> {
    let mut tasks = HashMap::new();
    for file in std::fs::read_dir(base)? {
        let path = file?.path();
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().is_none_or(|x| x != "json")
            || id.len() != 32
            || !id.bytes().all(|c| c.is_ascii_hexdigit())
            || path.is_symlink()
        {
            continue;
        }
        let zip = path.with_extension("zip");
        if !zip.is_file() || zip.is_symlink() {
            continue;
        }
        let Some(state) = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            continue;
        };
        if state["state"] != "done" || state["id"] != id {
            continue;
        }
        let t = Task {
            zip,
            state: Mutex::new(state),
            cancel: AtomicBool::new(false),
            finished: Mutex::new(Some(path.metadata()?.modified()?)),
        };
        if t.expired(keep) {
            t.discard()
        } else {
            tasks.insert(id.to_owned(), Arc::new(t));
        }
    }
    Ok(tasks)
}
struct App {
    password: String,
    limit: usize,
    base: PathBuf,
    results: PathBuf,
    keep: Duration,
    auth: Mutex<HashMap<String, Instant>>,
    tasks: Mutex<HashMap<String, Arc<Task>>>,
    reader: Option<Arc<Reader>>,
    queue: Arc<Semaphore>,
}
type Shared = Arc<App>;
async fn auth(State(s): State<Shared>, req: Request, next: Next) -> Response {
    if !s.password.is_empty()
        && !s
            .auth
            .lock()
            .unwrap()
            .get(&cookie(req.headers(), "stampsort"))
            .is_some_and(|at| at.elapsed() < Duration::from_secs(86400 * 7))
    {
        return error(401, "需要登录").into_response();
    }
    next.run(req).await
}
async fn login(State(s): State<Shared>, Json(data): Json<Value>) -> Result<Response, Failure> {
    if data["password"].as_str() != Some(s.password.as_str()) {
        tokio::time::sleep(Duration::from_millis(400)).await;
        return Err(error(401, "密码错误"));
    }
    let token = Uuid::new_v4().to_string();
    s.auth.lock().unwrap().insert(token.clone(), Instant::now());
    Ok((
        [(
            header::SET_COOKIE,
            format!("stampsort={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=604800"),
        )],
        Json(json!({"ok":true})),
    )
        .into_response())
}
fn make_zip(dir: &std::path::Path, dst: PathBuf) -> Result<()> {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(dst)?);
    for entry in walkdir::WalkDir::new(dir) {
        let f = entry?;
        if !f.file_type().is_file() || f.file_name().to_string_lossy().starts_with(".待打印_") {
            continue;
        }
        zip.start_file(
            f.path()
                .strip_prefix(dir)?
                .to_string_lossy()
                .replace('\\', "/"),
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored)
                .large_file(f.metadata()?.len() > u32::MAX as u64),
        )?;
        std::io::copy(&mut std::fs::File::open(f.path())?, &mut zip)?;
    }
    zip.finish()?.flush()?;
    Ok(())
}
fn process(t: &Task, app: &App, paths: Vec<PathBuf>, o: Options, dir: TempDir) -> Result<()> {
    let now = Instant::now();
    ensure!(!t.cancel.load(Ordering::Relaxed), "已取消");
    let (mut photos, warnings) = photo::collect(&paths, dir.path(), None)?;
    ensure!(!photos.is_empty(), "没有可处理的照片");
    *t.state.lock().unwrap() = json!({"id":t.zip.file_stem().unwrap().to_string_lossy(),"state":"running","total":photos.len(),"done":0,"warnings":warnings,"results":[]});
    let sum = job::run(
        &o,
        &mut photos,
        app.reader.as_deref(),
        &t.cancel,
        |done, row| {
            let mut j = t.state.lock().unwrap();
            j["done"] = json!(done);
            j["elapsed"] = json!(now.elapsed().as_secs_f64());
            j["results"].as_array_mut().unwrap().push(json!(row));
        },
    )?;
    ensure!(!t.cancel.load(Ordering::Relaxed), "已取消");
    let archive = dir.path().join("result.zip");
    make_zip(&o.out_dir, archive.clone())?;
    std::fs::rename(archive, &t.zip)?;
    let mut j = t.state.lock().unwrap();
    j["pdfs"] = json!(sum.pdfs);
    j["elapsed"] = json!(now.elapsed().as_secs_f64());
    j["state"] = json!("done");
    if let Err(e) = job::atomic(&t.zip.with_extension("json"), &serde_json::to_vec(&*j)?) {
        j["state"] = json!("error");
        return Err(e);
    }
    Ok(())
}
async fn create(State(s): State<Shared>, body: Multipart) -> Api {
    let dir = tempfile::Builder::new()
        .prefix("stampsort-job-")
        .tempdir_in(&s.base)
        .map_err(anyhow::Error::from)?;
    let (paths, opts) = receive(body, dir.path(), s.limit).await?;
    let mut o = Options::batch(
        opts.get("mode").map_or("all", String::as_str),
        dir.path().join("out"),
    );
    o.workers = 1;
    if let Some(v) = opts.get("layout") {
        o.layout = v.clone()
    }
    if let Some(v) = opts.get("pdf") {
        o.pdf = v == "1" || v == "true"
    }
    if let Some(v) = opts.get("bleed") {
        o.bleed = v.parse().context("出血参数错误")?;
    }
    o.validate()?;
    let id = Uuid::new_v4().simple().to_string();
    let task = Arc::new(Task {
        zip: s.results.join(format!("{id}.zip")),
        state: Mutex::new(json!({"state":"queued","done":0,"total":0})),
        cancel: AtomicBool::new(false),
        finished: Mutex::new(None),
    });
    s.tasks.lock().unwrap().insert(id.clone(), task.clone());
    tokio::spawn(async move {
        let _permit = s.queue.clone().acquire_owned().await;
        let t = task.clone();
        let result = tokio::task::spawn_blocking(move || process(&t, &s, paths, o, dir))
            .await
            .map_err(anyhow::Error::from)
            .and_then(|v| v);
        if task.cancel.load(Ordering::Relaxed) {
            task.discard();
            task.state.lock().unwrap()["state"] = json!("cancelled")
        } else if let Err(e) = result {
            task.discard();
            let mut j = task.state.lock().unwrap();
            j["state"] = json!("error");
            j["error"] = json!(e.to_string());
        }
        *task.finished.lock().unwrap() = Some(SystemTime::now());
    });
    Ok(Json(json!({"id":id})))
}
fn task(s: &App, id: &str) -> Result<Arc<Task>, Failure> {
    s.tasks
        .lock()
        .unwrap()
        .get(id)
        .filter(|t| !t.expired(s.keep))
        .cloned()
        .ok_or_else(|| error(404, "任务不存在或已过期"))
}
async fn download(State(s): State<Shared>, Path(id): Path<String>) -> Result<Response, Failure> {
    let t = task(&s, &id)?;
    if t.state.lock().unwrap()["state"] != "done" {
        return Err(error(409, "任务尚未完成"));
    }
    let f = tokio::fs::File::open(&t.zip).await.context("文件不存在")?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=stampsort.zip",
            ),
        ],
        Body::from_stream(tokio_util::io::ReaderStream::new(f)),
    )
        .into_response())
}
async fn me(State(s): State<Shared>) -> Json<Value> {
    Json(json!({
        "ocr":s.reader.is_some(), "version":env!("CARGO_PKG_VERSION"),
        "maxUpload":s.limit, "auth":!s.password.is_empty()
    }))
}

async fn get_job(State(s): State<Shared>, Path(id): Path<String>) -> Api {
    let t = task(&s, &id)?;
    let mut state = t.state.lock().unwrap().clone();
    state["id"] = json!(id);
    Ok(Json(state))
}

async fn cancel_job(State(s): State<Shared>, Path(id): Path<String>) -> Api {
    let t = task(&s, &id)?;
    t.cancel.store(true, Ordering::Relaxed);
    let finished = t.finished.lock().unwrap().is_some();
    if finished {
        t.discard();
        s.tasks.lock().unwrap().remove(&id);
    }
    Ok(Json(json!({"ok":true})))
}

async fn logout(State(s): State<Shared>, h: HeaderMap) -> impl IntoResponse {
    s.auth.lock().unwrap().remove(&cookie(&h, "stampsort"));
    (
        [(
            header::SET_COOKIE,
            "stampsort=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
        )],
        Json(json!({})),
    )
}

pub async fn serve(w: Web) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(&w.addr).await?;
    let addr = listener.local_addr()?;
    ensure!(
        addr.ip().is_loopback() || !w.password.is_empty() || w.no_auth,
        "非本机地址必须设置访问密码"
    );
    ensure!(
        (1..=20480).contains(&w.max_upload),
        "上传上限必须在 1 至 20480 MB"
    );
    let scratch = if w.data.is_none() {
        Some(tempfile::tempdir()?)
    } else {
        None
    };
    let base = w
        .data
        .unwrap_or_else(|| scratch.as_ref().unwrap().path().to_owned());
    let results = base.join("stampsort-rs-results");
    std::fs::create_dir_all(&results)?;
    let _lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(results.join("server.lock"))?;
    fs2::FileExt::try_lock_exclusive(&_lock).context("数据目录正在使用")?;
    let tasks = restore(&results, w.keep)?;
    let s = Arc::new(App {
        password: w.password,
        reader: reader(w.no_ocr, None)?,
        base,
        results,
        keep: w.keep,
        limit: w.max_upload << 20,
        auth: Mutex::new(HashMap::new()),
        tasks: Mutex::new(tasks),
        queue: Arc::new(Semaphore::new(1)),
    });
    let state = s.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            state.tasks.lock().unwrap().retain(|_, t| {
                if t.expired(w.keep) {
                    t.discard();
                    false
                } else {
                    true
                }
            });
            state
                .auth
                .lock()
                .unwrap()
                .retain(|_, at| at.elapsed() < Duration::from_secs(604800));
        }
    });
    let app = Router::new()
        .route("/api/me", get(me))
        .route("/api/jobs", post(create))
        .route("/api/jobs/{id}", get(get_job).delete(cancel_job))
        .route("/api/jobs/{id}/download", get(download))
        .route_layer(middleware::from_fn_with_state(s.clone(), auth))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/", get(|| async { assets("", false) }))
        .route(
            "/{file}",
            get(|Path(f): Path<String>| async move { assets(&f, false) }),
        )
        .layer(DefaultBodyLimit::max(s.limit + (1 << 20)))
        .with_state(s);
    println!("StampSort Web http://{addr}/");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[test]
fn restore_complete_results_until_expiry() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let id = Uuid::new_v4().simple().to_string();
    let zip = dir.join(format!("{id}.zip"));
    std::fs::write(&zip, b"test").unwrap();
    std::fs::write(
        zip.with_extension("json"),
        json!({"id":id,"state":"done"}).to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("unrelated.json"), "{}").unwrap();
    let tasks = restore(dir, Duration::from_secs(60)).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[&id].zip, zip);
    assert!(restore(dir, Duration::ZERO).unwrap().is_empty());
    assert!(!zip.exists());
    assert!(dir.join("unrelated.json").exists());
}
