use std::path::PathBuf;

#[cfg(not(windows))]
pub fn pick(_: &str) -> Vec<PathBuf> {
    vec![]
}
#[cfg(windows)]
pub fn pick(kind: &str) -> Vec<PathBuf> {
    let dialog = rfd::FileDialog::new();
    match kind {
        "folder" | "outdir" => dialog.pick_folder().into_iter().collect(),
        "zip" => dialog
            .add_filter("ZIP", &["zip"])
            .pick_files()
            .unwrap_or_default(),
        _ => dialog
            .add_filter(
                "照片",
                &["jpg", "jpeg", "png", "webp", "bmp", "tiff", "tif"],
            )
            .pick_files()
            .unwrap_or_default(),
    }
}
#[cfg(not(windows))]
pub fn clipboard() -> Vec<PathBuf> {
    vec![]
}
#[cfg(windows)]
pub fn clipboard() -> Vec<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr::null_mut};
    use windows_sys::Win32::{
        System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
        UI::Shell::DragQueryFileW,
    };
    let mut paths = vec![];
    // CF_HDROP is owned by the clipboard. Copy filenames before closing it.
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return paths;
        }
        let handle = GetClipboardData(15);
        if !handle.is_null() {
            for i in 0..DragQueryFileW(handle, u32::MAX, null_mut(), 0) {
                let len = DragQueryFileW(handle, i, null_mut(), 0);
                let mut buf = vec![0; len as usize + 1];
                let n = DragQueryFileW(handle, i, buf.as_mut_ptr(), len + 1);
                if n > 0 {
                    paths.push(PathBuf::from(OsString::from_wide(&buf[..n as usize])))
                }
            }
        }
        CloseClipboard();
    }
    paths
}
#[cfg(windows)]
pub fn window(
    url: &str,
    data: &std::path::Path,
    drop_files: impl Fn(Vec<PathBuf>) + 'static,
) -> anyhow::Result<()> {
    use tao::{
        dpi::LogicalSize,
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoop},
        window::WindowBuilder,
    };
    let event_loop = EventLoop::new();
    let icon = image::load_from_memory(include_bytes!("../assets/desktop/icon.png"))?.into_rgba8();
    let (w, h) = icon.dimensions();
    let window = WindowBuilder::new()
        .with_title("StampSort RS · 水印照片整理")
        .with_window_icon(tao::window::Icon::from_rgba(icon.into_raw(), w, h).ok())
        .with_inner_size(LogicalSize::new(1180., 800.))
        .build(&event_loop)?;
    let origin = format!("{}/", url.split("/?").next().unwrap());
    let mut ctx = wry::WebContext::new(Some(data.join("WebView")));
    let view = wry::WebViewBuilder::new_with_web_context(&mut ctx)
        .with_url(url)
        .with_navigation_handler(move |u| u.starts_with(&origin))
        .with_drag_drop_handler(move |event| {
            if let wry::DragDropEvent::Drop { paths, .. } = event {
                drop_files(paths);
            }
            true
        })
        .build(&window)?;
    event_loop.run(move |event, _, control| {
        let _keep = (&view, &window, &ctx);
        *control = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control = ControlFlow::Exit;
        }
    })
}

#[cfg(windows)]
pub fn free_mib() -> Option<usize> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // The structure is writable and its length matches the Windows API contract.
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some((m.ullAvailPhys >> 20) as usize)
}
#[cfg(not(windows))]
pub fn free_mib() -> Option<usize> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    Some(
        s.lines()
            .find(|l| l.starts_with("MemAvailable:"))?
            .split_whitespace()
            .nth(1)?
            .parse::<usize>()
            .ok()?
            / 1024,
    )
}
