use crate::{
    Gui, Reader,
    job::{self, Options},
    native,
    photo::{self, Photo},
    print, update,
    web::{self, Api, Failure, error},
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State},
    http::{Method, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Redirect, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{any, get, post},
};
use chrono::Local;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::Write,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{runtime::Runtime, sync::watch};
use uuid::Uuid;
struct App {
    host: String,
    token: String,
    config: PathBuf,
    temp: tempfile::TempDir,
    model: Option<Arc<Reader>>,
    ocr_error: String,
    items: Mutex<BTreeMap<usize, Photo>>,
    next: AtomicUsize,
    settings: Mutex<Options>,
    export: Mutex<Value>,
    cancel: AtomicBool,
    update: Mutex<Value>,
    notify: watch::Sender<()>,
    rate: Mutex<f64>,
    scan_lock: Mutex<()>,
}
type Shared = Arc<App>;
impl App {
    fn changed(&self) {
        self.notify.send_replace(());
    }
    fn log(&self, msg: &str) {
        if let Ok(mut f) = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(self.config.join("stampsort.log"))
        {
            let _ = writeln!(f, "{} {msg}", Local::now().format("%F %T"));
        }
    }
    fn settings(&self) -> Options {
        self.settings.lock().unwrap().clone()
    }
    fn patch(&self, change: Value) -> Result<Value> {
        let mut guard = self.settings.lock().unwrap();
        let mut v = serde_json::to_value(&*guard)?;
        for (k, item) in change.as_object().context("需要 JSON 对象")? {
            v[k] = item.clone()
        }
        let mut next: Options = serde_json::from_value(v)?;
        next.desktop = true;
        if change.get("updateProxies").is_some() {
            update::custom_sources(&next.update_proxies)?;
        }
        next.validate()?;
        job::atomic(
            &self.config.join("settings.json"),
            &serde_json::to_vec_pretty(&next)?,
        )?;
        *guard = next.clone();
        self.changed();
        Ok(json!(next))
    }
    fn get(&self, id: usize) -> Result<Photo> {
        self.items
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .context("照片不存在")
    }
    fn snapshot(&self) -> Value {
        let settings = self.settings();
        let items = self
            .items
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>();
        let pending = items.iter().filter(|p| p.status == "pending").count();
        let export = self.export.lock().unwrap().clone();
        let update = self.update.lock().unwrap().clone();
        json!({"items":items,"pending":pending,"export":export,"settings":settings,"ocr":self.model.is_some(),"ocrError":self.ocr_error,"version":env!("CARGO_PKG_VERSION"),"platform":std::env::consts::OS,"cpu":Options::default().parallel(),"workers":settings.parallel(),"rate":*self.rate.lock().unwrap(),"native":cfg!(windows),"update":update})
    }
    fn schedule(self: &Shared, mut list: Vec<Photo>, refresh: bool) {
        if list.is_empty() {
            return;
        }
        let app = self.clone();
        std::thread::spawn(move || {
            let _guard = app.scan_lock.lock().unwrap();
            let n = app.settings().parallel();
            let start = Instant::now();
            let done = AtomicUsize::new(0);
            let detect = |p: &mut Photo| {
                if !app.items.lock().unwrap().contains_key(&p.id) {
                    return;
                }
                let result = p.load(app.model.as_deref(), refresh).and_then(|_| {
                    if let Some(c) = app.model.as_ref().and_then(|r| r.cache.as_ref())
                        && let Some(value) = c.manual(&p.fingerprint.unwrap())?
                    {
                        p.edit(&value)?;
                    }
                    Ok(())
                });
                if let Err(e) = result {
                    p.status = "error".into();
                    p.err = format!("{e:#}");
                }
                if let Some(item) = app.items.lock().unwrap().get_mut(&p.id) {
                    *item = p.clone()
                }
                *app.rate.lock().unwrap() = (done.fetch_add(1, Ordering::Relaxed) + 1) as f64
                    / start.elapsed().as_secs_f64();
                app.changed()
            };
            if let Ok(pool) = rayon::ThreadPoolBuilder::new()
                .num_threads(n.max(2))
                .build()
            {
                for chunk in list.chunks_mut(n) {
                    pool.install(|| chunk.par_iter_mut().for_each(detect))
                }
            } else {
                list.iter_mut().for_each(detect)
            }
        });
    }
    fn add(self: &Shared, paths: Vec<PathBuf>) -> Result<Value> {
        let (photos, warnings) =
            photo::collect(&paths, self.temp.path(), Some(&self.settings().out_dir))?;
        let mut items = self.items.lock().unwrap();
        let mut seen: HashSet<_> = items.values().map(|p| p.path.clone()).collect();
        let mut new = vec![];
        let mut dup = 0;
        for mut p in photos {
            p.path = p.path.canonicalize().unwrap_or(p.path);
            if !seen.insert(p.path.clone()) {
                dup += 1;
                continue;
            }
            p.id = self.next.fetch_add(1, Ordering::Relaxed);
            p.status = "pending".into();
            items.insert(p.id, p.clone());
            new.push(p);
        }
        drop(items);
        let result = json!({"added":new.len(),"dup":dup,"warnings":warnings});
        self.changed();
        self.schedule(new, false);
        Ok(result)
    }
    fn export(self: &Shared) -> Result<Value> {
        let mut o = self.settings();
        o.validate()?;
        if o.new_folder {
            o.out_dir = o
                .out_dir
                .join(Local::now().format("%F %H%M%S-%3f 导出").to_string());
        }
        let mut list = self
            .items
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>();
        ensure!(list.iter().all(|p| p.status != "pending"), "请等待识别结束");
        let total = list.len();
        list.retain(|p| p.status == "ready" && (o.mode != "print" || p.date().is_some()));
        if o.deduplicate {
            let mut seen = HashSet::new();
            list.retain(|p| seen.insert((p.fingerprint, p.time.clone())));
        }
        ensure!(!list.is_empty(), "没有可以导出的照片，请先核验水印时间");
        let mut status = self.export.lock().unwrap();
        ensure!(status["running"] != true, "已经在导出");
        self.cancel.store(false, Ordering::Relaxed);
        *status = json!({"running":true,"finished":false,"outDir":o.out_dir,"total":list.len(),"done":0,"failed":0,"ok":0,"unknown":0,"elapsed":0,"skipped":total-list.len()});
        drop(status);
        self.changed();
        let app = self.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            let result = job::run(
                &o,
                &mut list,
                app.model.as_deref(),
                &app.cancel,
                |done, r| {
                    let mut status = app.export.lock().unwrap();
                    status["done"] = json!(done);
                    status["current"] = json!(r.name);
                    if !r.err.is_empty() {
                        app.log(&r.err);
                    }
                    app.changed();
                },
            );
            let mut status = app.export.lock().unwrap();
            match result {
                Ok(sum) => {
                    status["ok"] = json!(sum.ok);
                    status["failed"] = json!(sum.failed);
                    status["unknown"] = json!(sum.unknown);
                    status["pdfs"] = json!(
                        sum.pdfs
                            .iter()
                            .map(|p| o.out_dir.join(p))
                            .collect::<Vec<_>>()
                    );
                }
                Err(e) => {
                    status["error"] = json!(e.to_string());
                    app.log(&e.to_string());
                }
            }
            status["running"] = json!(false);
            status["finished"] = json!(true);
            status["elapsed"] = json!(start.elapsed().as_secs_f64());
            app.changed();
        });
        Ok(json!({"ok":true}))
    }
    fn check(&self) -> Value {
        let result =
            update::check(&self.settings()).unwrap_or_else(|e| json!({"error":e.to_string()}));
        *self.update.lock().unwrap() = result.clone();
        self.changed();
        result
    }
    fn open(&self, path: PathBuf) -> Result<()> {
        let exp = self.export.lock().unwrap();
        let allowed = path == self.settings().out_dir
            || exp["outDir"]
                .as_str()
                .is_some_and(|s| path == std::path::Path::new(s));
        if allowed {
            fs::create_dir_all(&path)?;
            ensure!(path.is_dir(), "目标不是目录");
        } else {
            ensure!(
                exp["pdfs"].as_array().is_some_and(|ps| ps
                    .iter()
                    .any(|p| p.as_str().is_some_and(|s| path == std::path::Path::new(s)))),
                "仅支持打开导出目录及 PDF"
            );
        }
        open::that_detached(path)?;
        Ok(())
    }
    fn urls(&self, data: &Value) -> Result<Vec<PathBuf>> {
        let mut files = vec![];
        for item in data["urls"]
            .as_array()
            .context("没有图片地址")?
            .iter()
            .take(32)
        {
            let url = url::Url::parse(item.as_str().context("无效地址")?)?;
            if url.scheme() == "file" {
                files.push(
                    url.to_file_path()
                        .map_err(|_| anyhow::anyhow!("无效的路径"))?,
                );
                continue;
            }
            ensure!(matches!(url.scheme(), "https" | "http"), "仅支持图片链接");
            let mut res = ureq::get(url.as_str())
                .config()
                .timeout_global(Some(Duration::from_secs(30)))
                .build()
                .call()?;
            let bytes = res.body_mut().with_config().limit(32 << 20).read_to_vec()?;
            let format = image::guess_format(&bytes)?;
            let file =
                self.temp
                    .path()
                    .join(format!("{}.{}", Uuid::new_v4(), format.extensions_str()[0]));
            fs::write(&file, bytes)?;
            files.push(file);
        }
        Ok(files)
    }
    fn action(self: &Shared, name: &str, data: Value) -> Result<Value> {
        match name {
            "add/paths" | "remote/open" => self.add(serde_json::from_value(data["paths"].clone())?),
            "add/urls" => self.add(self.urls(&data)?),
            "paste-native" => self.add(native::clipboard()),
            "pick" => {
                let kind = data["kind"].as_str().context("缺少类型")?;
                let paths = native::pick(kind);
                if kind == "outdir" {
                    if let Some(path) = paths.first() {
                        self.patch(json!({"outDir":path}))?;
                    }
                    Ok(json!({"paths":paths}))
                } else {
                    self.add(paths)
                }
            }
            "settings" => self.patch(data),
            "remove" => {
                let ids: Vec<usize> =
                    serde_json::from_value(data.get("ids").cloned().unwrap_or(json!([])))?;
                let mut items = self.items.lock().unwrap();
                if data["all"] == true {
                    items.clear()
                } else {
                    for id in ids {
                        items.remove(&id);
                    }
                }
                self.changed();
                Ok(json!({}))
            }
            "export" => self.export(),
            "export/cancel" => {
                self.cancel.store(true, Ordering::Relaxed);
                Ok(json!({}))
            }
            "open" => {
                self.open(serde_json::from_value(data["path"].clone())?)?;
                Ok(json!({}))
            }
            "open-logs" => {
                open::that_detached(&self.config)?;
                Ok(json!({}))
            }
            "help/vcredist" => {
                open::that_detached("https://aka.ms/vs/17/release/vc_redist.x64.exe")?;
                Ok(json!({}))
            }
            "diag" => {
                let kind = if data["kind"] == "paste" {
                    "粘贴"
                } else {
                    "拖放"
                };
                let n = |key: &str| data[key].as_u64().unwrap_or_default();
                let result = if data["failed"] == true {
                    "失败"
                } else {
                    "完成"
                };
                self.log(&format!(
                    "{kind}{result} 加入 {} 重复 {} 警告 {} 耗时 {} ms",
                    n("added"),
                    n("dup"),
                    n("warnings"),
                    n("ms")
                ));
                Ok(json!({}))
            }
            "update/check" => Ok(self.check()),
            "update/dismiss" => {
                self.update.lock().unwrap()["dismissed"] = json!(true);
                self.changed();
                Ok(json!({}))
            }
            "update/install" => {
                ensure!(self.export.lock().unwrap()["running"] != true, "正在导出");
                let status = {
                    let mut u = self.update.lock().unwrap();
                    ensure!(u["downloading"] != true, "更新中");
                    u["downloading"] = json!(true);
                    u.clone()
                };
                self.changed();
                let result = update::install(&self.config, &status, &self.settings());
                self.update.lock().unwrap()["downloading"] = json!(false);
                self.changed();
                result?;
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(500));
                    std::process::exit(0)
                });
                Ok(json!({}))
            }
            _ if name.starts_with("items/") => {
                let id = name
                    .split('/')
                    .nth(1)
                    .context("缺少编号")?
                    .parse::<usize>()?;
                let mut items = self.items.lock().unwrap();
                let item = items.get_mut(&id).context("照片不存在")?;
                ensure!(item.status != "pending", "正在识别");
                if name.ends_with("/redetect") {
                    item.status = "pending".into();
                    self.schedule(vec![item.clone()], true);
                } else {
                    ensure!(item.status == "ready", "无法读取照片");
                    let value = data["time"].as_str().context("缺少时间")?.trim();
                    let mut edited = item.clone();
                    edited.edit(value)?;
                    if let Some(c) = self.model.as_ref().and_then(|r| r.cache.as_ref()) {
                        c.edit(&item.fingerprint.context("缺少图片指纹")?, value)?;
                    }
                    *item = edited;
                }
                self.changed();
                Ok(json!(item))
            }
            _ => anyhow::bail!("不支持的操作"),
        }
    }
}
async fn auth(State(s): State<Shared>, req: Request, next: Next) -> Response {
    let h = req.headers();
    if h.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(s.host.as_str())
        || h.get(header::ORIGIN)
            .is_some_and(|v| v != format!("http://{}", s.host).as_str())
    {
        return error(403, "请使用本机地址").into_response();
    }
    if req.uri().path() == "/" && req.uri().query() == Some(&format!("t={}", s.token)) {
        return (
            [
                (
                    header::SET_COOKIE,
                    format!(
                        "stampsort_desktop={}; HttpOnly; SameSite=Strict; Path=/",
                        s.token
                    ),
                ),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            Redirect::to("/"),
        )
            .into_response();
    }
    if web::cookie(h, "stampsort_desktop") != s.token {
        return error(403, "请从 StampSort RS 打开").into_response();
    }
    next.run(req).await
}
async fn action(
    State(s): State<Shared>,
    Path(name): Path<String>,
    method: Method,
    bytes: Bytes,
) -> Api {
    if name == "pick" && !cfg!(windows) {
        return Err(error(501, "使用浏览器文件选择器"));
    }
    let expected = if name == "settings" {
        Method::PUT
    } else if name.starts_with("items/") && !name.ends_with("/redetect") {
        Method::PATCH
    } else {
        Method::POST
    };
    if method != expected {
        return Err(error(405, "请求方式错误"));
    }
    let data = if bytes.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&bytes).context("参数格式无效")?
    };
    let result = tokio::task::spawn_blocking(move || s.action(&name, data))
        .await
        .context("处理失败")??;
    Ok(Json(result))
}
async fn upload(State(s): State<Shared>, form: Multipart) -> Api {
    let (paths, _) = web::receive(form, s.temp.path(), 1 << 30).await?;
    Ok(Json(
        tokio::task::spawn_blocking(move || s.add(paths))
            .await
            .context("导入失败")??,
    ))
}
async fn preview(
    State(s): State<Shared>,
    Path(id): Path<usize>,
    uri: axum::http::Uri,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response, Failure> {
    let thumb = uri.path().contains("/thumb/");
    let data = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let p = s.get(id)?;
        let cache = s.temp.path().join(format!("thumb-{id}.jpg"));
        if thumb && cache.is_file() {
            return Ok(fs::read(cache)?);
        }
        let im = photo::decode(&photo::read_bytes(&p.path)?)?;
        let scaled = if thumb {
            image::imageops::thumbnail(
                &im,
                im.width().min(360),
                ((im.height() as f64 * 360. / im.width() as f64) as u32)
                    .clamp(1, 640)
                    .min(im.height()),
            )
        } else if q.get("kind").is_some_and(|v| v == "strip") {
            match p.region {
                Some(region) => region.extract(&im),
                None => crate::ocr::strip(&im),
            }
            .context("没有可定位的时间行")?
        } else if q.get("kind").is_some_and(|v| v == "print") {
            print::layout(&im, &s.settings(), p.region).0
        } else {
            im
        };
        let bytes = print::jpeg(&scaled, if thumb { 83 } else { 95 }, 100)?;
        if thumb {
            job::atomic(&cache, &bytes)?
        }
        Ok(bytes)
    })
    .await
    .context("预览出错")??;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (
                header::CACHE_CONTROL,
                if thumb {
                    "private, max-age=86400"
                } else {
                    "no-store"
                },
            ),
        ],
        data,
    )
        .into_response())
}
async fn events(State(s): State<Shared>) -> Response {
    let mut rx = s.notify.subscribe();
    let stream = async_stream::stream! {
    loop{
    yield Ok::<_,std::convert::Infallible>(Event::default().event("changed").data("{}"));
    tokio::time::sleep(Duration::from_millis(120)).await;
    if rx.changed().await.is_err(){break}
    }
    };
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}
fn routes(s: Shared) -> Router {
    Router::new()
        .route("/", get(|| async { web::assets("", true) }))
        .route(
            "/assets/{file}",
            get(|Path(f): Path<String>| async move { web::assets(&f, true) }),
        )
        .route(
            "/api/state",
            get(|State(s): State<Shared>| async move { Json(s.snapshot()) }),
        )
        .route("/api/events", get(events))
        .route("/api/thumb/{id}", get(preview))
        .route("/api/preview/{id}", get(preview))
        .route(
            "/api/add/upload",
            post(upload).layer(DefaultBodyLimit::max(1 << 30)),
        )
        .route(
            "/api/{*action}",
            any(action).layer(DefaultBodyLimit::max(65536)),
        )
        .layer(middleware::from_fn_with_state(s.clone(), auth))
        .with_state(s)
}

pub fn serve(g: Gui, rt: &Runtime) -> Result<()> {
    let config = std::env::var_os("STAMPSORT_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            directories::BaseDirs::new()
                .map_or_else(std::env::temp_dir, |b| b.config_dir().to_owned())
                .join("stampsort-rs")
        });
    fs::create_dir_all(&config)?;
    let instance = config.join("instance.json");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(config.join("instance.lock"))?;
    let unique = !g.browser && !g.no_open;
    if unique && fs2::FileExt::try_lock_exclusive(&lock).is_err() {
        let record: Value = serde_json::from_slice(&fs::read(instance)?)?;
        let addr: std::net::SocketAddr = record["host"].as_str().context("实例无地址")?.parse()?;
        ensure!(addr.ip().is_loopback(), "无效实例地址");
        let paths: Vec<_> = g
            .paths
            .iter()
            .map(|p| p.canonicalize().unwrap_or(p.clone()))
            .collect();
        ureq::post(format!("http://{addr}/api/remote/open"))
            .header(
                "Cookie",
                format!(
                    "stampsort_desktop={}",
                    record["token"].as_str().context("实例信息不完整")?
                ),
            )
            .send_json(json!({"paths":paths}))?;
        return Ok(());
    }
    let listener = rt.block_on(tokio::net::TcpListener::bind(&g.addr))?;
    let addr = listener.local_addr()?;
    ensure!(addr.ip().is_loopback(), "桌面模式只监听本机");
    let (model, ocr_error) = match crate::reader(g.no_ocr, None) {
        Ok(mut r) => {
            if let Some(model) = r.as_mut().and_then(Arc::get_mut) {
                model.cache = crate::cache::Cache::open(&config.join("ocr.sqlite3")).ok();
            }
            (r, String::new())
        }
        Err(e) => (None, format!("{e:#}")),
    };
    let mut options: Options = fs::read(config.join("settings.json"))
        .ok()
        .and_then(|v| serde_json::from_slice(&v).ok())
        .filter(|o: &Options| o.validate().is_ok())
        .unwrap_or_default();
    if options.update_source == "openlist" {
        options.update_source = "auto".into();
    }
    options.desktop = true;
    let app = Arc::new(App {
        host: addr.to_string(),
        token: Uuid::new_v4().simple().to_string(),
        config: config.clone(),
        temp: tempfile::tempdir()?,
        model,
        ocr_error,
        items: Mutex::default(),
        next: AtomicUsize::new(1),
        settings: Mutex::new(options),
        export: Mutex::new(Value::Null),
        cancel: AtomicBool::new(false),
        update: Mutex::new(json!({})),
        notify: watch::channel(()).0,
        rate: Mutex::new(0.),
        scan_lock: Mutex::default(),
    });
    if unique {
        job::atomic(
            &instance,
            &serde_json::to_vec(&json!({"host":app.host,"token":app.token}))?,
        )?;
    }
    app.add(g.paths)?;
    let url = format!("http://{addr}/?t={}", app.token);
    let router = routes(app.clone());
    let server = rt.spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await
    });
    if cfg!(windows) && !app.settings().no_auto_update && !g.no_open {
        let s = app.clone();
        rt.spawn_blocking(move || {
            let path = s.config.join("last-check");
            if fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_none_or(|d| d.as_secs() >= 86400)
                && s.check().get("error").is_none()
            {
                let _ = fs::write(path, b"");
            }
        });
    }
    if !g.no_open {
        #[cfg(windows)]
        if !g.browser {
            if let Err(e) = native::window(&url, &config) {
                app.log(&e.to_string())
            }
        }
        if let Err(e) = open::that_detached(&url) {
            app.log(&e.to_string());
            println!("{url}")
        }
    } else {
        println!("{url}")
    }
    rt.block_on(server)??;
    if unique {
        let _ = fs::remove_file(instance);
    }
    Ok(())
}
