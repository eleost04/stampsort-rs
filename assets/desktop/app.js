"use strict";
// stampsort 桌面版界面：加入照片 → 自动识别 → 核对 → 导出。
const $ = (id) => document.getElementById(id);
const show = (el, on = true) => el.classList.toggle("hidden", !on);
const ICON = (name, cls = "ic") => `<svg class="${cls}"><use href="#i-${name}"/></svg>`;
const SRC = { ocr: "水印", exif: "EXIF", filename: "文件名", manual: "手动", mark: "已标注", none: "待核验" };
const WEEK = "日一二三四五六";

let state = { items: [], pending: 0, settings: {}, export: null, native: false, ocr: true };
let filter = "all";
let order = []; // 当前可见顺序（核对弹窗用）
const cards = new Map(); // id -> 卡片元素
const diags = [];

// ------------------------------------------------------------------ 接口

async function api(path, opts = {}) {
  const init = { ...opts, headers: { ...(opts.headers || {}) } };
  if (opts.json !== undefined) {
    init.body = JSON.stringify(opts.json);
    init.headers["Content-Type"] = "application/json";
    init.method = init.method || "POST";
  }
  const r = await fetch(path, init);
  let body = {};
  try { body = await r.json(); } catch {}
  if (!r.ok) {
    const err = new Error(body.error || r.statusText);
    err.status = r.status;
    err.body = body;
    throw err;
  }
  return body;
}

// 状态：SSE 只通知"有变化"，这里节流拉取完整状态
let fetching = false, dirty = false;
async function refresh() {
  if (fetching) { dirty = true; return; }
  fetching = true;
  try {
    state = await api("/api/state");
    render();
  } catch (e) {
    console.error(e);
  } finally {
    fetching = false;
    if (dirty) { dirty = false; setTimeout(refresh, 120); }
  }
}
function connect() {
  const es = new EventSource("/api/events");
  es.addEventListener("changed", refresh);
  es.onerror = () => { es.close(); setTimeout(connect, 1500); };
}

// ------------------------------------------------------------------ 渲染

// 只有通过核验的水印或手工填写的时间用于分类。
function isCheck(it) { return it.status === "ready" && !["ocr", "manual", "mark"].includes(it.source); }
function isBad(it) { return it.status === "error" || (it.status === "ready" && it.source === "none"); }

function dateLabel(t) {
  const [y, m, d] = t.slice(0, 10).split("-").map(Number);
  const wd = new Date(y, m - 1, d).getDay();
  return `${y}年${m}月${d}日 · 周${WEEK[wd]}`;
}

function render() {
  const items = state.items || [];
  const s = state.settings || {};
  const counts = { total: items.length, ready: 0, pending: 0, bad: 0, check: 0, err: 0 };
  for (const it of items) {
    if (it.status === "pending") counts.pending++;
    else if (it.status === "error") counts.err++;
    else counts.ready++;
    if (isBad(it)) counts.bad++;
    if (isCheck(it)) counts.check++;
  }
  show($("ocrWarn"), !state.ocr);
  if (!items.length) {
    $("search").value = "";
    filter = "all";
    document.querySelector("input[name=filter][value=all]").checked = true;
  }
  show($("engine"), state.ocr);
  $("engine").textContent = "本地识别 · " + state.workers + " 张并行";
  show($("libraryHead"), items.length > 0);
  show($("reviewNow"), counts.check > 0);
  $("reviewNow").textContent = "核验 " + counts.check + " 张";
  show($("empty"), items.length === 0);
  show($("toolbar"), items.length > 0);

  // 统计
  const st = [`<span>共 <b>${counts.total}</b> 张</span>`];
  const hits = items.filter(it => it.cached).length;
  if (hits) st.push(`缓存命中 <b>${hits}</b> 张`);
  if (counts.pending) st.push(`<span class="run"><span class="spinner sm"></span>识别中 <b>${counts.pending}</b>${state.rate ? ` · 每秒 ${state.rate.toFixed(1)} 张` : ""}</span>`);
  if (counts.bad) st.push(`<span class="bad">待核验 <b>${counts.bad}</b></span>`);
  $("stats").innerHTML = st.join("");
  $("checkCount").textContent = counts.bad;
  show($("checkCount"), counts.bad > 0);

  renderGroups(items);
  renderSettings(s);
  renderUpdate(state.update || {});
  renderSummary(counts, s);
  renderExport();
}

function groupsOf(items) {
  const groups = [];
  const by = new Map();
  const add = (key, title, cls, it) => {
    let g = by.get(key);
    if (!g) { g = { key, title, cls, items: [] }; by.set(key, g); groups.push(g); }
    g.items.push(it);
  };
  const q = $("search").value.trim().toLowerCase();
  const vis = items.filter(it => (filter === "all" || isBad(it)) &&
    (!q || it.name.toLowerCase().includes(q) || it.time.includes(q)));
  // 固定顺序：待核对 → 识别中 → 按日期 → 无法打开
  for (const it of vis) if (it.status === "ready" && it.source === "none") add("check", "没识别出时间", "check", it);
  for (const it of vis) if (it.status === "pending") add("pending", "识别中", "pending", it);
  for (const it of vis) if (it.status === "ready" && it.source !== "none") add(it.time.slice(0, 10), dateLabel(it.time), "", it);
  for (const it of vis) if (it.status === "error") add("error", "无法打开", "check", it);
  return groups;
}

function renderGroups(items) {
  const groups = groupsOf(items);
  const host = $("groups");
  const seen = new Set();
  order = [];
  const frag = document.createDocumentFragment();
  for (const g of groups) {
    const sec = document.createElement("section");
    sec.className = "group " + g.cls;
    const head = document.createElement("div");
    head.className = "group-head";
    if (g.key === "check") head.innerHTML = `${g.title}<span class="tag">${g.items.length}</span><small>点开照片填写时间，未确认的照片不打印</small>`;
    else if (g.key === "pending") head.innerHTML = `${g.title}<span class="tag">${g.items.length}</span>`;
    else if (g.key === "error") head.innerHTML = `${g.title}<span class="tag">${g.items.length}</span><small>文件损坏或格式不支持，导出时会跳过</small>`;
    else head.innerHTML = `${g.title}<small>${g.items.length} 张</small>`;
    const grid = document.createElement("div");
    grid.className = "grid";
    for (const it of g.items) {
      grid.append(card(it));
      seen.add(it.id);
      order.push(it.id);
    }
    sec.append(head, grid);
    frag.append(sec);
  }
  host.replaceChildren(frag);
  for (const id of [...cards.keys()]) if (!seen.has(id)) cards.delete(id);
  $("emptyMessage").textContent = $("search").value.trim() ? "没有匹配的照片" : "没有需要核验的照片";
  show($("filterEmpty"), items.length > 0 && groups.length === 0);
}

// card 复用已有元素，只更新变化的部分（缩略图不会闪）
function card(it) {
  let el = cards.get(it.id);
  if (!el) {
    el = document.createElement("div");
    el.tabIndex = 0;
    el.dataset.id = it.id;
    el.innerHTML = `<div class="thumb"><img loading="lazy" decoding="async" alt="" draggable="false"></div>
      <div class="meta"><span class="time"></span><span class="src"></span><span class="name"></span></div>
      <button class="rm" title="移出列表（不会删除原图）">${ICON("close")}</button>`;
    el.classList.add("enter");
    el.querySelector("img").onload = (e) => e.target.classList.add("loaded");
    cards.set(it.id, el);
  }
  const key = `${it.status}|${it.time}|${it.source}|${it.name}`;
  if (el.dataset.key === key) return el;
  el.dataset.key = key;
  el.className = "card" + (it.status === "pending" ? " pending" : "") + (isBad(it) ? " bad" : "");
  const img = el.querySelector("img");
  if (it.status === "ready" && !img.getAttribute("src")) img.src = `/api/thumb/${it.id}`;
  const time = el.querySelector(".time"), src = el.querySelector(".src");
  el.querySelector(".name").textContent = it.name;
  el.title = it.name + (it.raw ? `\n识别原文：${it.raw}` : "") + (it.err ? `\n${it.err}` : "");
  if (it.status === "pending") {
    time.textContent = "识别中…";
    src.className = "src hidden";
  } else if (it.status === "error") {
    time.textContent = "打不开";
    src.className = "src error";
    src.textContent = "错误";
  } else if (it.source === "none") {
    time.textContent = "点击填写时间";
    src.className = "src none";
    src.textContent = "待核验";
  } else {
    time.textContent = it.clock ? it.time.slice(11) : "仅日期";
    src.className = "src " + it.source;
    src.textContent = SRC[it.source] + (isCheck(it) ? " · 请核对" : "");
  }
  return el;
}

function renderSettings(s) {
  for (const name of ["mode", "layout"]) {
    const input = document.querySelector(`input[name=${name}][value="${s[name]}"]`);
    if (input && !input.checked) input.checked = true;
  }
  // 通用绑定：data-str / data-num 是下拉框，data-bool / data-inv（取反）是开关
  document.querySelectorAll("[data-str]").forEach((el) => { if (el !== document.activeElement) el.value = s[el.dataset.str]; });
  document.querySelectorAll("[data-num]").forEach((el) => { if (el !== document.activeElement) el.value = String(s[el.dataset.num]); });
  document.querySelectorAll("[data-bool]").forEach((el) => (el.checked = !!s[el.dataset.bool]));
  document.querySelectorAll("[data-inv]").forEach((el) => (el.checked = !s[el.dataset.inv]));
  const nf = document.querySelector(`input[name=newFolder][value="${s.newFolder ? 1 : 0}"]`);
  if (nf) nf.checked = true;
  $("bleed").checked = s.bleed > 0;
  for (const id of ["outDir", "outDir2"]) {
    const bdi = document.createElement("bdi");
    bdi.textContent = s.outDir || "";
    $(id).replaceChildren(bdi);
    $(id).title = s.outDir || "";
  }
  const print = s.mode !== "sort";
  document.querySelectorAll("[data-for-print]").forEach((el) => show(el, print));
  $("layoutHint").textContent = s.layout === "crop"
    ? "按 3∶2 裁切，导出前可预览水印位置。"
    : "减少顶部裁切，轻微压缩主体，保留水印比例。";
  $("presetSel").value = presetOf(s);
  document.querySelectorAll("[data-tpl]").forEach((el) => {
    if (el !== document.activeElement) { el.value = (s[el.dataset.tpl] || "").replace(/\//g, state.platform === "windows" ? "\\" : "/"); el.classList.remove("bad"); }
  });
  const ex = examplePaths(s);
  $("example").innerHTML = ex;
  $("example2").innerHTML = ex;
  // 识别
  const sel = $("workersSel");
  if (sel.options.length === 0) {
    sel.add(new Option(`均衡（自动，当前 ${state.cpu || "?"} 张）`, "0"));
    for (const n of [1, 2, 3, 4, 6]) sel.add(new Option(({1:"节能（1 张）",6:"极速（最多 6 张）"})[n] || `${n} 张`, String(n)));
    sel.value = String(s.workers || 0);
  }
  $("verText").textContent = state.version || "";
}

// 导出结构预设（只放通用的；具体文件夹名由用户在设置里自己填）
const PRESETS = {
  ymd: ["分类/{年}/{月}/{日}", "6寸/{年}/{月}/{日}"],
  ym: ["分类/{年}/{月}", "6寸/{年}/{月}"],
  ymcd: ["{年}/{月份}月/原图/{日}", "{年}/{月份}月/6寸/{日}"],
  flat: ["分类/{日期}", "6寸/{日期}"],
};
const norm = (t) => (t || "").replace(/\\/g, "/").split("/").map((x) => x.trim()).filter(Boolean).join("/");
function presetOf(s) {
  for (const [k, [a, b]] of Object.entries(PRESETS)) if (norm(s.sortTemplate) === a && norm(s.printTemplate) === b) return k;
  return "custom";
}
// renderTpl 和 Rust 端 render 一致
function renderTpl(t, d) {
  const segs = norm(t).split("/").filter(Boolean);
  if (!d) return [...segs.filter((x) => !x.includes("{")), "待核验"];
  const [y, m, day] = d.split("-");
  return segs.map((x) => x.replaceAll("{日期}", d).replaceAll("{年}", y).replaceAll("{月份}", String(Number(m))).replaceAll("{月}", m).replaceAll("{日}", day));
}
const splits = (t) => ({ year: /\{年\}|\{日期\}/.test(t), month: /\{月\}|\{月份\}|\{日期\}/.test(t) });

// 路径示例：用第一张已识别的照片（没有就用示例时间）演示导出后放在哪里
const PAD = (n) => String(n).padStart(2, "0");
function examplePaths(s) {
  const it = (state.items || []).find((x) => x.status === "ready" && x.time && x.clock);
  const [d, t] = (it ? it.time : "2026-10-19 08:21").split(" ");
  const [y, m, day] = d.split("-");
  const sep = state.platform === "windows" ? "\\" : "/";
  const name = { datetime: `${d}_${t.replace(":", "-")}`, time: t.replace(":", "-"), orig: it ? it.name.split("/").pop().replace(/\.[^.]+$/, "") : "IMG_0001" }[s.nameFormat];
  let root = (s.outDir || "").replace(/[\\/]+$/, "");
  if (s.newFolder) root += sep + "2026-10-19 103000 导出";
  const esc = (x) => x.replace(/&/g, "&amp;").replace(/</g, "&lt;");
  const line = (dirs, file) => `${esc(root)}${dirs.length ? sep + "<b>" + esc(dirs.join(sep)) + "</b>" : ""}${sep}${esc(file)}`;
  const lines = [];
  if (s.mode !== "print") lines.push(line(renderTpl(s.sortTemplate, d), name + ".jpg"));
  if (s.mode !== "sort") {
    lines.push(line(s.mode === "print" && s.printFlat ? [] : renderTpl(s.printTemplate, d), name + "_6寸.jpg"));
    if (s.pdf) lines.push(line(norm(s.pdfTemplate) ? renderTpl(s.pdfTemplate, d) : [], `待打印_${d}_横版.pdf`));
  }
  return "导出后：<br>" + lines.join("<br>");
}

function renderSummary(c, s) {
  const btn = $("exportBtn");
  const exporting = state.export && state.export.running;
  const n = c.ready - (s.mode === "print" ? c.check : 0);
  btn.disabled = n === 0 || c.pending > 0 || exporting;
  btn.textContent = exporting ? "正在导出…" : c.pending > 0 ? `识别中，请稍候（${c.pending}）` : n ? "开始导出" : "导出照片";
  const what = { all: "分类 + 6 寸打印", sort: "按 年/月/日 分类", print: "6 寸打印文件" }[s.mode] || "";
  const lines = [];
  if (!c.total) lines.push("添加照片后即可导出，原图保留在原位置。");
  if (n && (filter !== "all" || $("search").value.trim())) lines.push("筛选仅影响浏览，导出包含全部符合条件的照片。");
  if (n) lines.push(`<b>${what}</b>${s.mode !== "sort" && s.pdf ? " + PDF" : ""}`);
  const bad = (state.items || []).filter((it) => it.status === "ready" && it.source === "none").length;
  if (bad) lines.push(`<span class="warn">${bad} 张待核验，${s.copyReview && s.mode !== "print" ? "仅复制到待核验目录" : "跳过分类和打印"}</span>`);
  if (c.err) lines.push(`${c.err} 张打不开，会跳过`);
  $("summary").innerHTML = lines.join("<br>");
}

// ------------------------------------------------------------------ 加入照片

function toast(msg, kind = "info", opts = {}) {
  const el = document.createElement("div");
  el.className = "toast " + kind;
  const icon = { ok: "check", warn: "warn", err: "warn", info: "image" }[kind];
  el.innerHTML = `${ICON(icon)}<span></span>`;
  el.querySelector("span").textContent = msg;
  if (opts.action) {
    const a = document.createElement("a");
    a.textContent = opts.action;
    a.onclick = () => { opts.onAction(); el.remove(); };
    el.append(a);
  }
  if (opts.progress) {
    const bar = document.createElement("div");
    bar.className = "bar";
    bar.innerHTML = "<div></div>";
    el.append(bar);
  }
  $("toasts").append(el);
  if (!opts.sticky) setTimeout(() => el.remove(), opts.ms || 4000);
  return el;
}

function reportAdd(r, origin) {
  if (!r) return;
  const parts = [];
  if (r.added) parts.push(`已加入 ${r.added} 张`);
  if (r.dup) parts.push(`跳过 ${r.dup} 张重复的`);
  if (parts.length) toast(parts.join("，"), r.added ? "ok" : "info");
  else toast(`${origin}里没有找到 jpg / png 照片或 zip`, "warn", { action: "拖放诊断", onAction: openDiag });
  if (r.warnings && r.warnings.length) toast(r.warnings.slice(0, 3).join("；"), "warn", { ms: 7000 });
}

async function pick(kind) {
  $("addMenu").classList.add("hidden");
  try {
    const r = await api("/api/pick", { json: { kind } });
    if (kind !== "outdir" && (r.added !== undefined)) reportAdd(r, "选择的文件");
  } catch (e) {
    if (e.status === 501) return pickFallback(kind); // 非 Windows：用网页自带的选择框
    toast(e.message, "err");
  }
}

function pickFallback(kind) {
  if (kind === "outdir") {
    const p = prompt("输出目录（完整路径）", state.settings.outDir || "");
    if (p) saveSettings({ outDir: p });
    return;
  }
  const input = kind === "folder" ? $("dirInput") : $("fileInput");
  input.accept = kind === "zip" ? ".zip" : "image/jpeg,image/png,.zip";
  input.onchange = () => { upload([...input.files], "选择的文件"); input.value = ""; };
  input.click();
}

// upload 分批上传（每批最多 24 个或 200MB），显示进度
async function upload(files, origin = "拖入的内容") {
  files = files.filter(supportedFile);
  if (!files.length) return reportAdd({}, origin);
  const total = files.reduce((s, f) => s + f.size, 0);
  const t = files.length > 6 ? toast(`正在加入 ${files.length} 个文件…`, "info", { sticky: true, progress: true }) : null;
  let sent = 0;
  const sum = { added: 0, dup: 0, warnings: [] };
  try {
    for (let i = 0; i < files.length;) {
      const fd = new FormData();
      let size = 0, n = 0;
      while (i < files.length && n < 24 && (n === 0 || size + files[i].size < 200 << 20)) {
        const f = files[i++];
        fd.append("files", f, uploadName(f));
        size += f.size; n++;
      }
      const r = await xhrUpload(fd, (loaded) => {
        if (t) t.querySelector(".bar > div").style.width = `${Math.round(((sent + loaded) / total) * 100)}%`;
      });
      sent += size;
      sum.added += r.added || 0;
      sum.dup += r.dup || 0;
      sum.warnings.push(...(r.warnings || []));
    }
    reportAdd(sum, origin);
    return sum;
  } catch (e) {
    toast("加入失败：" + e.message, "err");
    return { ...sum, failed: true, status: e.status };
  } finally {
    if (t) t.remove();
  }
}

// 粘贴的位图在 Chromium 里都叫 image.png，换个不重复的名字。
// 上传名称只用于展示。
let pasteSeq = 0;
function uploadName(f) {
  if (supportedName(f.name) && f.name !== "image.png" && f.name !== "image.jpg") return f.webkitRelativePath || f.relPath || f.name;
  return `粘贴图片-${++pasteSeq}-${Math.random().toString(36).slice(2, 7)}.${f.type === "image/jpeg" ? "jpg" : "png"}`;
}

function xhrUpload(fd, onProgress) {
  return new Promise((resolve, reject) => {
    const x = new XMLHttpRequest();
    x.open("POST", "/api/add/upload");
    x.upload.onprogress = (e) => e.lengthComputable && onProgress(e.loaded);
    x.onload = () => {
      let b = {};
      try { b = JSON.parse(x.responseText); } catch {}
      x.status === 200 ? resolve(b) : reject(Object.assign(new Error(b.error || `HTTP ${x.status}`), { status: x.status }));
    };
    x.onerror = () => reject(new Error("网络错误"));
    x.send(fd);
  });
}

// ------------------------------------------------------------------ 拖放 / 粘贴（重点兼容微信）

function readEntry(entry, prefix = "") {
  return new Promise((resolve) => {
    if (entry.isFile) {
      entry.file((f) => { f.relPath = prefix + f.name; resolve([f]); }, () => resolve([]));
    } else if (entry.isDirectory) {
      const reader = entry.createReader();
      const all = [];
      const next = () => reader.readEntries(async (batch) => {
        if (!batch.length) {
          const nested = await Promise.all(all.map((e) => readEntry(e, prefix + entry.name + "/")));
          resolve(nested.flat());
          return;
        }
        all.push(...batch);
        next();
      }, () => resolve([]));
      next();
    } else resolve([]);
  });
}

// 从 uri-list / html / 纯文本里找图片地址（有的程序拖出来只给链接）
function extractURLs(uri, html, text) {
  const out = new Set();
  for (const line of (uri || "").split(/\r?\n/)) if (line && !line.startsWith("#")) out.add(line.trim());
  if (html) {
    const doc = new DOMParser().parseFromString(html, "text/html");
    doc.querySelectorAll("img[src]").forEach((img) => out.add(img.getAttribute("src")));
  }
  for (const line of (text || "").split(/\r?\n/)) {
    const s = line.trim().replace(/^"|"$/g, "");
    if (/^(https?|file):\/\//i.test(s)) out.add(s);
    else if (/^[a-zA-Z]:\\.+\.(jpe?g|png|zip)$/i.test(s)) out.add("file:///" + s.replace(/\\/g, "/"));
  }
  return [...out].filter((u) => /^(https?|file):/i.test(u));
}

function snapshotDT(dt, kind) {
  // DataTransfer 在 await 之后就失效了，先同步取出所有内容
  const entries = [], items = [];
  const files = [...(dt.files || [])];
  for (const it of dt.items || []) {
    items.push({ kind: it.kind, type: it.type });
    if (it.kind !== "file") continue;
    const fallback = files[entries.length];
    let entry, file;
    try { entry = it.webkitGetAsEntry?.(); } catch {}
    try { file = it.getAsFile?.(); } catch {}
    entries.push({ entry, file: file || fallback });
  }
  const get = (t) => { try { return dt.getData(t) || ""; } catch { return ""; } };
  const strings = { uri: get("text/uri-list"), html: get("text/html"), text: get("text/plain") };
  const diag = {
    kind, count: files.length, directories: entries.filter(({ entry }) => entry?.isDirectory).length,
    types: [...new Set([...(dt.types || []), ...items.map(i => i.type)].filter(Boolean)
      .map(t => /^(Files|image\/(jpeg|png|gif|webp|bmp|tiff)|text\/(plain|html|uri-list)|application\/zip)$/i.test(t) ? t : "其他"))],
  };
  return { entries, files, strings, diag };
}

function supportedName(name) {
  return /\.(jpe?g|png|webp|bmp|tiff?|gif|zip)$/i.test(name);
}

function supportedFile(f) {
  return supportedName(f.name) || /^image\/(jpeg|png)$/.test(f.type);
}

async function handleTransfer(snap, origin) {
  // Keep each item's fallback separately so one failed entry cannot lose
  // the rest of a batch. Different chat images can have identical names.
  const files = [];
  for (const { entry, file } of snap.entries) {
    if (entry?.isDirectory) files.push(...await readEntry(entry));
    else if (file && supportedFile(file)) files.push(file);
    else if (entry) files.push(...await readEntry(entry));
  }
  files.push(...snap.files.slice(snap.entries.length).filter(supportedFile));
  const usable = files.filter(supportedFile);
  snap.diag.result = usable.length ? `files:${usable.length}` : "no-files";
  if (usable.length) {
    trace("正在导入文件", snap.diag);
    return upload(usable, origin);
  }
  const urls = extractURLs(snap.strings.uri, snap.strings.html, snap.strings.text);
  snap.diag.result = urls.length ? `urls:${urls.length}` : "nothing";
  if (urls.length) {
    trace("正在读取图片地址", snap.diag);
    const result = await api("/api/add/urls", { json: { urls } });
    reportAdd(result, origin);
    return result;
  }
  reportAdd({}, origin);
  return {};
}

// 只保留固定的阶段名称和汇总数字，错误正文可能包含路径或聊天链接。
const debugging = () => $("debugMode").checked;
function record(stage, data = {}) {
  const d = { at: new Date().toLocaleTimeString(), stage, ...data };
  diags.push(d);
  if (diags.length > 60) diags.shift();
  $("debugStatus").textContent = "调试 · " + stage;
  if ($("diagDlg").open) renderDiag();
}
function trace(stage, data) {
  if (debugging()) record(stage, data);
}

async function receiveTransfer(dt, kind) {
  const start = performance.now();
  const paste = kind === "paste";
  const origin = paste ? "剪贴板" : "拖入的内容";
  let diag = { kind }, result;
  record(paste ? "收到粘贴" : "收到松手事件", diag);
  try {
    const snap = dt && snapshotDT(dt, kind);
    if (snap) {
      diag = snap.diag;
      trace("已读取数据格式", diag);
    }
    if (paste) {
      try {
        const r = await api("/api/paste-native", { method: "POST" });
        if (r.added || r.dup) {
          result = r;
          diag.result = "native";
          reportAdd(r, origin);
        }
      } catch { trace("系统剪贴板读取失败，尝试窗口数据", diag); }
    }
    if (!result && snap) result = await handleTransfer(snap, origin);
    if (!result) { result = {}; reportAdd({}, origin); }
  } catch (e) {
    result = { failed: true, status: e.status };
    toast("读取失败，请查看拖放诊断", "err", { action: "拖放诊断", onAction: openDiag });
  }
  const stage = result.failed ? "导入失败" : result.added ? "已加入 " + result.added + " 张"
    : result.dup ? "已跳过重复照片" : "未找到可导入的图片";
  const summary = { ...diag, added: result.added || 0, dup: result.dup || 0,
    warnings: result.warnings?.length || 0, status: result.status, ms: Math.round(performance.now() - start) };
  record(stage, summary);
  api("/api/diag", { json: { kind, failed: !!result.failed, added: summary.added, dup: summary.dup, warnings: summary.warnings, ms: summary.ms } })
    .catch(() => trace("本机诊断日志写入失败"));
}

let dragDepth = 0;
window.addEventListener("dragenter", (e) => {
  e.preventDefault();
  if (dragDepth++ === 0) { show($("dropmask")); record("拖动进入窗口"); }
});
window.addEventListener("dragover", (e) => { e.preventDefault(); if (e.dataTransfer) e.dataTransfer.dropEffect = "copy"; });
window.addEventListener("dragleave", () => {
  if (dragDepth && --dragDepth === 0) { show($("dropmask"), false); record("离开窗口，未收到松手事件"); }
});
window.addEventListener("drop", (e) => {
  e.preventDefault();
  dragDepth = 0;
  show($("dropmask"), false);
  receiveTransfer(e.dataTransfer, "drop");
});
document.addEventListener("paste", (e) => {
  if (e.target instanceof Element && e.target.closest("input, textarea")) return;
  e.preventDefault();
  receiveTransfer(e.clipboardData, "paste");
});

// ------------------------------------------------------------------ 列表操作

$("groups").addEventListener("click", (e) => {
  const el = e.target.closest(".card");
  if (!el) return;
  const id = Number(el.dataset.id);
  if (e.target.closest(".rm")) {
    api("/api/remove", { json: { ids: [id] } }).catch((err) => toast(err.message, "err"));
    return;
  }
  openViewer(id);
});
$("groups").addEventListener("keydown", (e) => {
  const el = e.target.closest(".card");
  if (!el || e.target.closest("button")) return;
  if (e.key === "Enter" || e.key === " ") { e.preventDefault(); openViewer(Number(el.dataset.id)); }
  if (e.key === "Delete") api("/api/remove", { json: { ids: [Number(el.dataset.id)] } });
});

$("search").oninput = () => { render(); $("scroll").scrollTop = 0; };
$("viewToggle").onclick = () => {
  const list = $("groups").classList.toggle("list-view");
  $("viewToggle").setAttribute("aria-pressed", String(list));
  $("viewToggle").title = list ? "切换网格视图" : "切换列表视图";
};
$("reviewNow").onclick = () => {
  $("search").value = "";
  document.querySelector("input[name=filter][value=check]").checked = true;
  filter = "check";
  render();
  const first = state.items.find(isCheck);
  if (first) openViewer(first.id);
};
document.querySelectorAll("input[name=filter]").forEach((r) => r.addEventListener("change", () => { filter = r.value; render(); }));

$("clearBtn").onclick = async () => {
  if (await confirmDlg("清空列表？", "只是从列表里移除，不会删除你电脑上的原图。", "清空", "取消")) {
    api("/api/remove", { json: { all: true } });
  }
};

$("addBtn").onclick = (e) => { e.stopPropagation(); $("addMenu").classList.toggle("hidden"); };
document.addEventListener("click", () => $("addMenu").classList.add("hidden"));
document.querySelectorAll("[data-pick]").forEach((b) => b.addEventListener("click", (e) => { e.stopPropagation(); pick(b.dataset.pick); }));

// ------------------------------------------------------------------ 设置

async function saveSettings(patch) {
  try {
    state.settings = await api("/api/settings", { method: "PUT", json: patch });
    render();
  } catch (e) { toast(e.message, "err"); }
}
document.querySelectorAll("input[name=mode], input[name=layout]").forEach((r) =>
  r.addEventListener("change", () => saveSettings({ [r.name]: r.value })));
document.querySelectorAll("input[name=newFolder]").forEach((r) => r.addEventListener("change", () => saveSettings({ newFolder: r.value === "1" })));
document.querySelectorAll("[data-str]").forEach((el) => el.addEventListener("change", () => saveSettings({ [el.dataset.str]: el.value })));
document.querySelectorAll("[data-num]").forEach((el) => el.addEventListener("change", () => saveSettings({ [el.dataset.num]: Number(el.value) })));
document.querySelectorAll("[data-bool]").forEach((el) => el.addEventListener("change", () => saveSettings({ [el.dataset.bool]: el.checked })));
document.querySelectorAll("[data-inv]").forEach((el) => el.addEventListener("change", () => saveSettings({ [el.dataset.inv]: !el.checked })));
$("bleed").onchange = () => saveSettings({ bleed: $("bleed").checked ? 2.5 : 0 });
const applyPreset = (k) => PRESETS[k] && saveSettings({ sortTemplate: PRESETS[k][0], printTemplate: PRESETS[k][1] });
$("presetSel").onchange = () => {
  const k = $("presetSel").value;
  if (k === "custom") { openSettings(); $("setDlg").querySelector("[data-tpl]").focus(); return; }
  applyPreset(k);
};
document.querySelectorAll("[data-preset]").forEach((b) => (b.onclick = () => applyPreset(b.dataset.preset)));
// 模板输入框：停止输入 0.6 秒后保存，写错了就地提示。每个框各自计时，
// 否则很快改完一个框再改另一个时，前一个框的保存会被取消。
const tplTimers = {};
async function saveTpl(el) {
  clearTimeout(tplTimers[el.dataset.tpl]);
  if (norm(el.value) === norm(state.settings[el.dataset.tpl]) && !el.classList.contains("bad")) return;
  try {
    state.settings = await api("/api/settings", { method: "PUT", json: { [el.dataset.tpl]: el.value } });
    el.classList.remove("bad");
    $("tplErr").textContent = "";
    const ex = examplePaths(state.settings);
    $("example").innerHTML = ex;
    $("example2").innerHTML = ex;
    $("presetSel").value = presetOf(state.settings);
  } catch (e) {
    el.classList.add("bad");
    $("tplErr").textContent = e.message;
  }
}
document.querySelectorAll("[data-tpl]").forEach((el) => {
  el.addEventListener("input", () => {
    clearTimeout(tplTimers[el.dataset.tpl]);
    tplTimers[el.dataset.tpl] = setTimeout(() => saveTpl(el), 600);
  });
  el.addEventListener("change", () => saveTpl(el)); // 离开输入框（或关闭设置）时立即保存
});
document.querySelectorAll("[data-outdir]").forEach((b) => (b.onclick = () => pick("outdir")));
$("outOpen").onclick = () => api("/api/open", { json: { path: state.settings.outDir } }).catch((e) => toast(e.message, "err"));

// ------------------------------------------------------------------ 核对大图

// 弹窗按照片 id 跟踪当前项。不能记列表下标：改完时间后列表会重新排序（SSE 随时刷新），
// 同一个下标会指向别的照片，修改就会存到错的照片上。
let vId = -1, vKind = "orig";
const viewer = $("viewer");

function currentItem() { return (state.items || []).find((it) => it.id === vId); }

function openViewer(id) {
  if (order.indexOf(id) < 0) return;
  vId = id;
  if (!viewer.open) viewer.showModal();
  showViewerItem();
}

function renderVotes(it) {
  const panel = $("vVotes");
  panel.replaceChildren();
  const candidates = new Map();
  (it.votes || []).forEach((value, i) => {
    if (!/^\d{12}$/.test(value)) return;
    if (!candidates.has(value)) candidates.set(value, new Set());
    candidates.get(value).add(["A", "A", "B", "B", "复核"][i]);
  });
  const labels = [...candidates.keys()];
  show(panel, isCheck(it) && labels.length > 0);
  if (!isCheck(it)) return;
  labels.forEach((value, index) => {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "btn";
    button.append(`Alt+${index + 1} · ${[...candidates.get(value)].join("/")}  `);
    [...value].forEach((digit, i) => {
      button.append(({4:"-",6:"-",8:" ",10:":"})[i] || "");
      const el = document.createElement(labels.some(s => s[i] !== digit) ? "mark" : "span");
      el.textContent = digit;
      button.append(el);
    });
    button.onclick = () => {
      const date = `${value.slice(0,4)}-${value.slice(4,6)}-${value.slice(6,8)}`;
      const time = `${value.slice(8,10)}:${value.slice(10)}`;
      $("vDate").value = date;
      $("vClock").value = time;
      if (!$("vDate").value || !$("vClock").value) {
        $("vDate").value = $("vClock").value = "";
        toast("候选时间无效，请手动填写", "err");
      }
    };
    panel.append(button);
  });
}

function showViewerItem() {
  const it = currentItem();
  if (!it) { viewer.close(); return; }
  const idx = order.indexOf(it.id);
  $("vName").textContent = it.name;
  $("vPos").textContent = `${idx + 1} / ${order.length}`;
  $("vPrev").disabled = idx <= 0;
  $("vNext").disabled = idx < 0 || idx === order.length - 1;
  const canCrop = it.canCrop;
  $("vStrip").disabled = !canCrop;
  if (it.conflict) vKind = "orig";
  else if (isCheck(it) && canCrop) vKind = "strip";
  else if (vKind === "strip") vKind = "orig";
  document.querySelector(`input[name=vkind][value="${vKind}"]`).checked = true;
  renderVotes(it);
  loadViewerImage(it);
  const src = $("vSrc");
  if (it.status === "ready") {
    src.innerHTML = `<span class="src ${it.source}">${SRC[it.source] || ""}</span><span class="raw"></span>`;
    src.querySelector(".raw").textContent = it.raw ? `${it.region ? "自动定位" : "识别到"}「${it.raw}」` : it.source === "none"
      ? !state.ocr ? "识别未启用，请检查运行库"
        : it.conflict ? "时间读数冲突，请核对原图"
        : !canCrop ? "没有定位到完整的水印时间行"
        : !it.votes?.length ? "未检测到清晰的白色水印笔画"
        : "读数未通过核验，请对照水印填写" : "";
  } else src.innerHTML = `<span class="src error">${it.status === "pending" ? "识别中" : "打不开"}</span>`;
  $("vDate").value = it.time ? it.time.slice(0, 10) : "";
  $("vClock").value = it.time && it.clock ? it.time.slice(11, 16) : "";
  show($("vReset"), it.source === "manual");
  show($("vRedetect"), state.ocr && it.status === "ready" && !["manual", "ocr", "mark"].includes(it.source));
  $("vForm").querySelectorAll("input, button[type=submit]").forEach((el) => (el.disabled = it.status !== "ready"));
  if (it.status === "ready" && !viewer.contains(document.activeElement)) $("vDate").focus();
}

// 缩放只改变预览，不影响打印裁切。
let zoom = 1, panX = 0, panY = 0, drag = null;
const stage = $("vImgWrap"), picture = $("vImg");
function setZoom(value, x = 0, y = 0) {
  const scale = Math.min(8, Math.max(1, value));
  const limit = (v, size) => Math.sign(v) * Math.min(Math.abs(v), size * (scale - 1) / 2);
  panX = limit(x + (panX - x) * scale / zoom, picture.offsetWidth);
  panY = limit(y + (panY - y) * scale / zoom, picture.offsetHeight);
  zoom = scale;
  picture.style.transform = `translate(${panX}px,${panY}px) scale(${zoom})`;
  stage.classList.toggle("zoomed", zoom > 1);
  $("zoomFit").textContent = zoom === 1 ? "适应" : Math.round(zoom * 100) + "%";
  $("zoomOut").disabled = zoom === 1;
  $("zoomIn").disabled = zoom === 8;
}
$("zoomFit").onclick = () => setZoom(1);
$("zoomOut").onclick = () => setZoom(zoom / 1.5);
$("zoomIn").onclick = () => setZoom(zoom * 1.5);
function zoomAt(e, value) {
  const rect = stage.getBoundingClientRect();
  setZoom(value, e.clientX - rect.left - rect.width / 2, e.clientY - rect.top - rect.height / 2);
}
stage.addEventListener("wheel", e => {
  if (e.ctrlKey) return;
  e.preventDefault();
  zoomAt(e, zoom * (e.deltaY < 0 ? 1.2 : 1 / 1.2));
}, {passive:false});
stage.ondblclick = e => zoomAt(e, zoom === 1 ? 2 : 1);
stage.onpointerdown = e => {
  if (zoom === 1 || e.button !== 0) return;
  stage.setPointerCapture(e.pointerId);
  drag = {x:e.clientX - panX, y:e.clientY - panY, id:e.pointerId};
};
stage.onpointermove = e => {
  if (drag?.id !== e.pointerId) return;
  panX = e.clientX - drag.x;
  panY = e.clientY - drag.y;
  setZoom(zoom);
};
stage.onlostpointercapture = () => { drag = null; };

function loadViewerImage(it) {
  const img = $("vImg"), wrap = $("vImgWrap");
  wrap.classList.toggle("strip", vKind === "strip");
  wrap.classList.toggle("print", vKind === "print");
  show($("vPaper"), vKind === "print");
  if (it.status !== "ready") {
    img.removeAttribute("src");
    delete img.dataset.url; // 否则切回同一张时以为已加载，图片一直空白
    show($("vSpin"), it.status === "pending");
    return;
  }
  const url = `/api/preview/${it.id}?kind=${vKind}` + (vKind === "print" ? `&l=${state.settings.layout}` : "");
  if (img.dataset.url === url) return;
  setZoom(1);
  img.dataset.url = url;
  img.style.opacity = 0;
  show($("vSpin"));
  img.onload = () => { img.style.opacity = 1; show($("vSpin"), false); };
  img.onerror = () => { show($("vSpin"), false); toast("预览加载失败，请检查原文件", "err"); };
  img.src = url;
}

function step(d) {
  const n = order.indexOf(vId) + d;
  if (n < 0 || n >= order.length) return;
  vId = order[n];
  showViewerItem();
}
$("vPrev").onclick = () => step(-1);
$("vNext").onclick = () => step(1);
document.querySelectorAll("input[name=vkind]").forEach((r) => r.addEventListener("change", () => {
  vKind = r.value;
  const it = currentItem();
  if (it) loadViewerImage(it);
}));
viewer.addEventListener("keydown", (e) => {
  if (e.altKey && /^[1-5]$/.test(e.key) && isCheck(currentItem() || {})) {
    e.preventDefault();
    $("vVotes").children[Number(e.key) - 1]?.click();
    return;
  }
  // 焦点在日期框里时 Esc 会被输入框吃掉，这里统一处理
  if (e.key === "Escape") { e.preventDefault(); viewer.close(); return; }
  if (e.target.matches("input") && (e.key === "ArrowLeft" || e.key === "ArrowRight")) return;
  if (e.key === "ArrowLeft") { e.preventDefault(); step(-1); }
  if (e.key === "ArrowRight") { e.preventDefault(); step(1); }
});
viewer.addEventListener("click", (e) => { if (e.target === viewer) viewer.close(); });

$("vForm").onsubmit = async (e) => {
  e.preventDefault();
  const it = currentItem();
  if (!it) return;
  const curID = it.id; // 先记下，后面的 await 期间列表可能重排
  const date = $("vDate").value, clock = $("vClock").value;
  const value = date + (clock ? " " + clock : "");
  const old = it.time || "";
  if (date && value !== old) {
    try {
      await api(`/api/items/${curID}`, { method: "PATCH", json: { time: value } });
    } catch (err) { return toast(err.message, "err"); }
  }
  // 跳到下一张需要核对的（优先排在后面的），没有就下一张
  await refresh();
  const idx = order.indexOf(curID);
  const items = state.items || [];
  const needs = (id) => id !== curID && items.find((x) => x.id === id && isCheck(x));
  const next = order.find((id, i) => i > idx && needs(id)) ?? order.find(needs);
  if (next !== undefined) { vId = next; showViewerItem(); }
  else if (idx >= 0 && idx < order.length - 1) { vId = order[idx + 1]; showViewerItem(); }
  else { viewer.close(); toast("核对完成", "ok"); }
};
$("vRedetect").onclick = async () => {
  const it = currentItem();
  if (!it) return;
  try {
    await api(`/api/items/${it.id}/redetect`, { method: "POST" });
  } catch (e) { return toast(e.message, "err"); }
  const curID = it.id;
  toast("正在重新识别…");
  // 等这张识别完再刷新弹窗
  for (let i = 0; i < 50; i++) {
    await new Promise((r) => setTimeout(r, 200));
    await refresh();
    const now = (state.items || []).find((x) => x.id === curID);
    if (now && now.status !== "pending") {
      toast(now.source === "ocr" ? `读到了：${now.time}` : "还是没读到水印，请手动填写", now.source === "ocr" ? "ok" : "warn");
      break;
    }
  }
  vId = curID;
  showViewerItem();
};
$("vReset").onclick = async () => {
  const it = currentItem();
  if (!it) return;
  await api(`/api/items/${it.id}`, { method: "PATCH", json: { time: "" } }).catch((e) => toast(e.message, "err"));
  await refresh();
  vId = it.id;
  showViewerItem();
};

// ------------------------------------------------------------------ 导出

$("exportBtn").onclick = async () => {
  const s = state.settings;
  const bad = (state.items || []).filter((it) => it.status === "ready" && it.source === "none").length;
  if (bad && s.mode !== "print") {
    const go = await confirmDlg("还有照片没有时间", `${bad} 张照片的水印时间尚未确认，导出时会跳过分类和打印。现在核验吗？`, "先去核对", "直接导出");
    if (go) {
      return $("reviewNow").click();
    }
  }
  if (s.mode !== "print" || !s.printFlat) {
    // 层级里没有月（或年）而照片跨月（跨年）时，不同月份同一天的照片会混进同一个文件夹
    const ready = (state.items || []).filter((it) => it.status === "ready" && it.time);
    const months = [...new Set(ready.map((it) => it.time.slice(0, 7)))].sort();
    const years = [...new Set(months.map((m) => m.slice(0, 4)))];
    const label = (m) => `${Number(m.slice(0, 4))}年${Number(m.slice(5, 7))}月`;
    const tpls = [s.mode !== "print" && s.sortTemplate, s.mode !== "sort" && !(s.mode === "print" && s.printFlat) && s.printTemplate].filter(Boolean);
    const noMonth = tpls.some((t) => !splits(t).month), noYear = tpls.some((t) => !splits(t).year);
    let msg = "";
    if (noMonth && months.length > 1) msg = `这批照片包含 ${months.map(label).join("、")}。现在的导出结构不分月份，不同月份同一天的照片会放进同一个文件夹。`;
    else if (noYear && years.length > 1) msg = `这批照片包含 ${years.join("、")} 年。现在的导出结构不分年份，不同年份的照片会放到一起。`;
    if (msg && await confirmDlg("照片跨了月份或年份", msg, "去改导出结构", "仍然导出")) {
      return openSettings();
    }
  }
  try {
    await api("/api/export", { method: "POST" });
    $("exportDlg").showModal();
    refresh();
  } catch (e) { toast(e.message, "err"); }
};

function renderExport() {
  const x = state.export;
  const dlg = $("exportDlg");
  if (!x || !dlg.open) return;
  show($("expRunning"), x.running);
  show($("expDone"), !x.running);
  if (x.running) {
    $("expBar").style.width = `${x.total ? Math.round((x.done / x.total) * 100) : 0}%`;
    $("expText").textContent = `${x.done} / ${x.total}` + (x.current ? `　${x.current}` : "");
    return;
  }
  const ok = !x.error;
  $("expIcon").className = "done-icon" + (ok && !x.failed ? "" : " warn");
  $("expIcon").innerHTML = ICON(ok && !x.failed ? "check" : "warn");
  $("expTitle").textContent = x.error ? (x.error === "已取消" ? "导出已取消" : "导出出错") : "导出完成";
  const chips = [`<span>成功 ${x.ok} 张</span>`];
  if (x.unknown) chips.push(`<span class="bad">待核验 ${x.unknown}</span>`);
  if (x.failed) chips.push(`<span class="bad">失败 ${x.failed}</span>`);
  if (x.skipped) chips.push(`<span>跳过 ${x.skipped}</span>`);
  chips.push(`<span>用时 ${x.elapsed.toFixed(1)} 秒</span>`);
  $("expChips").innerHTML = chips.join("");
  $("expPath").textContent = (x.error && x.error !== "已取消" ? x.error + "　" : "") + x.outDir;
  const list = $("expPdfs");
  list.replaceChildren(...(x.pdfs || []).map((p) => {
    const b = document.createElement("button");
    const parts = p.split(/[\\/]/);
    b.innerHTML = `${ICON("pdf")}<span></span>`;
    b.querySelector("span").textContent = parts.slice(-4).join(" / ");
    b.onclick = () => api("/api/open", { json: { path: p } }).catch((e) => toast(e.message, "err"));
    return b;
  }));
}
$("expCancel").onclick = () => api("/api/export/cancel", { method: "POST" });
$("expOpen").onclick = () => api("/api/open", { json: { path: state.export.outDir } }).catch((e) => toast(e.message, "err"));
$("expClear").onclick = () => { $("exportDlg").close(); api("/api/remove", { json: { all: true } }); };

// ------------------------------------------------------------------ 通用对话框

function confirmDlg(title, text, okText, cancelText) {
  const d = $("confirmDlg");
  $("cfTitle").textContent = title;
  $("cfText").textContent = text;
  $("cfOk").textContent = okText;
  $("cfCancel").textContent = cancelText;
  d.showModal();
  return new Promise((resolve) => {
    $("cfOk").onclick = () => { d.close(); resolve(true); };
    $("cfCancel").onclick = () => { d.close(); resolve(false); };
    d.oncancel = () => resolve(false);
  });
}
document.querySelectorAll("[data-close]").forEach((b) => b.addEventListener("click", () => b.closest("dialog").close()));

function renderDiag() {
  const last = diags.at(-1);
  let hint = "记录仅含导入状态和数据格式，复制前可在下方查看。";
  if (!last || !diags.some(d => d.kind || d.stage.includes("窗口"))) {
    hint = "未检测到拖放。请关闭对话框，确认微信和本软件都以普通权限运行，再试从资源管理器拖入一张图片。";
  } else if (last.stage.includes("窗口")) {
    hint = "已检测到拖动，但未收到松手事件。请在窗口内松开鼠标，或尝试 Ctrl+V。";
  } else if (last.stage.startsWith("未找到")) {
    hint = "窗口收到了数据，但没有可加入的照片。请在微信中打开原图，复制后按 Ctrl+V，或保存后再拖入。";
  } else if (last.stage === "导入失败") {
    hint = "请确认文件仍可读取，或将图片保存到本地后重试。";
  }
  $("diagHint").textContent = hint;
  const lines = [`StampSort RS ${state.version || ""} · ${state.platform || ""} · 调试${debugging() ? "开启" : "关闭"}`];
  if (!last) lines.push("尚未收到拖放或粘贴事件");
  for (const d of diags.slice().reverse()) {
    const info = [d.at, d.stage, d.kind === "paste" ? "粘贴" : d.kind === "drop" ? "拖放" : ""];
    if (d.added != null) info.push(`加入 ${d.added} / 重复 ${d.dup} / 警告 ${d.warnings}`);
    if (d.status) info.push("HTTP " + d.status);
    if (debugging()) {
      if (d.types) info.push(`格式 ${d.types.join(", ") || "无"}，文件 ${d.count}，文件夹 ${d.directories}`);
      if (d.result) info.push(d.result);
      if (d.ms != null) info.push(d.ms + " ms");
    }
    lines.push(info.filter(Boolean).join(" · "));
  }
  $("diagText").textContent = lines.join("\n");
}
function openDiag() {
  renderDiag();
  $("diagDlg").showModal();
}
$("debugMode").checked = false;
$("debugMode").onchange = () => {
  show($("debugStatus"), debugging());
  $("debugStatus").textContent = "调试 · 等待拖入或粘贴";
};
$("diagClear").onclick = () => {
  diags.length = 0;
  $("debugStatus").textContent = "调试 · 等待拖入或粘贴";
  renderDiag();
};
$("debugStatus").onclick = $("diagBtn2").onclick = openDiag;
const sections = [...document.querySelectorAll(".set-body > section")];
function selectSettings(index) {
  sections.forEach((section, i) => {
    show(section, index === i);
    $("settingsNav").children[i].setAttribute("aria-pressed", String(index === i));
  });
  document.querySelector(".set-body").scrollTop = 0;
}
sections.forEach((section, index) => {
  const button = document.createElement("button");
  button.textContent = section.querySelector("h3").textContent;
  button.onclick = () => selectSettings(index);
  $("settingsNav").append(button);
});
function openSettings() {
  $("updateSource").value = state.settings.updateSource || "auto";
  $("proxyList").value = state.settings.updateProxies || "";
  $("proxyResult").textContent = "";
  show($("customProxy"), $("updateSource").value === "custom");
  renderSettings(state.settings);
  selectSettings(0);
  $("setDlg").showModal();
}
$("setBtn").onclick = openSettings;
$("openLogs").onclick = () => api("/api/open-logs", { method: "POST" }).catch((e) => toast(e.message, "err"));
async function saveSource() {
  const updateSource = $("updateSource").value;
  const patch = { updateSource };
  if (updateSource === "custom") patch.updateProxies = $("proxyList").value.trim();
  try {
    state.settings = await api("/api/settings", { method: "PUT", json: patch });
    $("proxyResult").textContent = "已保存";
    return true;
  } catch (e) {
    $(updateSource === "custom" ? "proxyResult" : "updCheckText").textContent = e.message;
    return false;
  }
}
$("updateSource").onchange = () => {
  const custom = $("updateSource").value === "custom";
  show($("customProxy"), custom);
  $("updCheckText").textContent = $("proxyResult").textContent = $("usedSource").textContent = "";
  if (!custom || $("proxyList").value.trim()) saveSource();
};
$("proxyList").oninput = () => $("proxyResult").textContent = "未保存";
$("applyProxy").onclick = saveSource;
$("updCheck").onclick = async () => {
  $("updCheck").disabled = true;
  $("usedSource").textContent = $("updCheckText").textContent = "";
  try {
    if (!await saveSource()) return;
    $("updCheckText").textContent = "正在检查…";
    const u = await api("/api/update/check", { method: "POST" });
    $("updCheckText").textContent = u.error ? `检查失败：${u.error}` : u.available ? `发现新版本 ${u.latest}` : "已是最新版本";
    if (u.source) $("usedSource").textContent = "本次检查使用 " + (u.source === "github" ? "GitHub 直连" : u.source);
    await refresh();
  } catch (e) { $("updCheckText").textContent = e.message; }
  finally { $("updCheck").disabled = false; }
};

function renderUpdate(u) {
  // 设置页里的更新状态：有新版时直接给「立即更新」，下载中显示进度
  show($("updGo2"), !!u.available && !u.downloading && !u.installing);
  if (u.downloading) $("updCheckText").textContent = `正在下载并校验 ${u.latest}…`;
  else if (u.installing) $("updCheckText").textContent = "正在安装，程序会自动重新打开…";
  else if (u.available && !$("updCheckText").textContent) $("updCheckText").textContent = `发现新版本 ${u.latest}`;
  const show_ = (u.available && !u.dismissed) || u.downloading || u.installing;
  show($("updBanner"), !!show_);
  if (!show_) return;
  show($("updBarWrap"), false);
  show($("updGo"), !u.downloading && !u.installing);
  show($("updNotes"), !!u.notes && !u.downloading && !u.installing);
  show($("updClose"), !u.downloading && !u.installing);
  if (u.installing) $("updText").textContent = "正在安装新版本，程序会自动关闭并重新打开…";
  else if (u.downloading) {
    $("updText").textContent = `正在下载并校验新版本 ${u.latest}…`;
  } else $("updText").textContent = `发现新版本 ${u.latest}（当前 ${u.current}）` + (u.error ? `　${u.error}` : "");
}
$("updGo").onclick = async () => {
  const x = state.export;
  if (x && x.running) return toast("正在导出，完成后再更新", "warn");
  try { await api("/api/update/install", { method: "POST" }); refresh(); }
  catch (e) { toast(e.message, "err"); }
};
$("updGo2").onclick = () => $("updGo").onclick();
$("updClose").onclick = () => api("/api/update/dismiss", { method: "POST" }).then(refresh);
$("updNotes").onclick = () => confirmDlg(`新版本 ${state.update.latest}`, state.update.notes || "", "立即更新", "稍后").then((ok) => ok && $("updGo").onclick());
$("ocrWarn").onclick = () => { $("ocrErr").textContent = state.ocrError || "未知"; $("ocrDlg").showModal(); };
$("ocrFix").onclick = () => api("/api/help/vcredist", { method: "POST" }).catch((e) => toast(e.message, "err"));
$("diagCopy").onclick = async () => {
  try { await navigator.clipboard.writeText($("diagText").textContent); $("diagCopy").textContent = "已复制"; }
  catch { $("diagCopy").textContent = "请手动选择复制"; }
  setTimeout(() => $("diagCopy").textContent = "复制诊断", 1800);
};

// 快捷键
document.addEventListener("keydown", (e) => {
  if (document.querySelector("dialog[open]")) return;
  if (e.ctrlKey && e.key.toLowerCase() === "f" && state.items.length) {
    e.preventDefault(); $("search").focus(); $("search").select();
  }
  if (e.ctrlKey && e.key.toLowerCase() === "o") { e.preventDefault(); pick("files"); }
});

connect();
refresh();
