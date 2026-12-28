#![windows_subsystem = "windows"]

mod assets;
mod engine;
mod model;
#[cfg(static_webview2)]
mod msvc_compat;

use engine::{emit, find_ffmpeg, resolve_api, spawn_worker, UserEvent, WorkerControl};
use model::{add_paths, exe_dir, is_supported, snapshot, Settings, ALLOWED_URLS, OUTPUT_FORMATS, SUPPORTED_AUDIO, SUPPORTED_VIDEO};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::Window,
    window::WindowBuilder,
};
use wry::{WebContext, WebViewBuilder};

const APP_TITLE: &str = "音频格式转换器 v3.0.0";
const WINDOW_WIDTH: u32 = 695;
const WINDOW_HEIGHT: u32 = 820;

/// JS shim exposing the exact `window.pywebview.api` contract used by web/app.js.
const BRIDGE_JS: &str = r#"(function () {
  var pending = {};
  var seq = 0;
  var outbox = [];
  function post(msg) {
    if (window.ipc && window.ipc.postMessage) {
      window.ipc.postMessage(msg);
    } else {
      outbox.push(msg);
      var retry = setInterval(function () {
        if (window.ipc && window.ipc.postMessage) {
          clearInterval(retry);
          while (outbox.length) window.ipc.postMessage(outbox.shift());
        }
      }, 20);
    }
  }
  window.__resolveApi = function (id, ok, value) {
    var p = pending[id];
    if (!p) return;
    delete pending[id];
    if (ok) p.resolve(value); else p.reject(value);
  };
  var methods = [
    "get_state", "add_files_dialog", "add_folder_dialog", "remove_files",
    "clear_files", "browse_output_dir", "set_format", "set_open_folder",
    "set_on_top", "start_conversion", "toggle_pause", "stop_conversion", "open_url"
  ];
  var api = {};
  methods.forEach(function (m) {
    api[m] = function () {
      var args = Array.prototype.slice.call(arguments);
      return new Promise(function (resolve, reject) {
        var id = ++seq;
        pending[id] = { resolve: resolve, reject: reject };
        post(JSON.stringify({ id: id, method: m, args: args }));
      });
    };
  });
  window.pywebview = { api: api };
  window.dispatchEvent(new Event("pywebviewready"));
})();"#;

struct AppState {
    files: Vec<PathBuf>,
    output_format: String,
    output_dir: PathBuf,
    open_folder: bool,
    on_top: bool,
    converting: bool,
    worker: Option<WorkerControl>,
    settings: Settings,
    window: Option<Window>,
}

type SharedState = Rc<RefCell<AppState>>;

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn SetWindowPos(
        hwnd: isize,
        insert_after: isize,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
}

#[cfg(windows)]
fn set_topmost(window: &Window, enabled: bool) {
    use tao::platform::windows::WindowExtWindows;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_SHOWWINDOW: u32 = 0x0040;
    let hwnd = window.hwnd() as isize;
    if hwnd == 0 {
        return;
    }
    unsafe {
        SetWindowPos(
            hwnd,
            if enabled { -1 } else { -2 },
            0,
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOMOVE | SWP_SHOWWINDOW,
        );
    }
}

#[cfg(not(windows))]
fn set_topmost(_window: &Window, _enabled: bool) {}

fn logo_icon() -> Option<tao::window::Icon> {
    let image = image::load_from_memory(assets::LOGO_PNG).ok()?.to_rgba8();
    tao::window::Icon::from_rgba(image.as_raw().to_vec(), image.width(), image.height()).ok()
}

fn files_value(state: &AppState) -> Value {
    serde_json::to_value(snapshot(
        &state.files,
        &state.output_format,
        &state.output_dir,
        state.open_folder,
        state.converting,
    ))
    .unwrap_or_else(|_| json!({}))
}

fn error(message: &str) -> Value {
    json!({ "error": message })
}

fn confirm(title: &str, description: &str) -> bool {
    matches!(
        MessageDialog::new()
            .set_title(title)
            .set_description(description)
            .set_buttons(MessageButtons::YesNo)
            .show(),
        MessageDialogResult::Yes
    )
}

#[cfg(windows)]
fn open_path(path: &Path) {
    let _ = Command::new("explorer.exe").arg(path).spawn();
}

#[cfg(not(windows))]
fn open_path(path: &Path) {
    let _ = Command::new("xdg-open").arg(path).spawn();
}

#[cfg(windows)]
fn open_link(url: &str) {
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", "start", "", url]);
    engine::set_no_window(&mut cmd);
    let _ = cmd.spawn();
}

#[cfg(not(windows))]
fn open_link(url: &str) {
    let _ = Command::new("xdg-open").arg(url).spawn();
}

fn dispatch(state: &SharedState, proxy: &tao::event_loop::EventLoopProxy<UserEvent>, method: &str, args: &[Value]) -> Value {
    match method {
        "get_state" => {
            let s = state.borrow();
            files_value(&s)
        }

        "add_files_dialog" => {
            if state.borrow().converting {
                return error("转换进行中，暂不能添加文件");
            }
            let extensions: Vec<String> = SUPPORTED_AUDIO
                .iter()
                .chain(SUPPORTED_VIDEO.iter())
                .map(|e| e.to_string())
                .collect();
            let picked = FileDialog::new()
                .set_title("选择音频或视频文件")
                .add_filter("支持的文件", &extensions)
                .add_filter("所有文件", &["*"])
                .pick_files();
            let paths = match picked {
                Some(p) => p,
                None => return Value::Null,
            };
            let mut s = state.borrow_mut();
            let added = add_paths(&mut s.files, paths);
            json!({ "files": s.files.iter().map(|p| model::file_info(p)).collect::<Vec<_>>(), "added": added })
        }

        "add_folder_dialog" => {
            if state.borrow().converting {
                return error("转换进行中，暂不能添加文件");
            }
            let picked = FileDialog::new()
                .set_title("选择包含音频或视频的文件夹")
                .pick_folder();
            let folder = match picked {
                Some(p) => p,
                None => return Value::Null,
            };
            let mut s = state.borrow_mut();
            let added = add_paths(&mut s.files, vec![folder]);
            json!({ "files": s.files.iter().map(|p| model::file_info(p)).collect::<Vec<_>>(), "added": added })
        }

        "remove_files" => {
            if state.borrow().converting {
                return error("转换进行中，暂不能移除文件");
            }
            let targets: Vec<String> = args
                .first()
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| model::normalize_key(Path::new(s)))).collect())
                .unwrap_or_default();
            let mut s = state.borrow_mut();
            s.files.retain(|p| !targets.contains(&model::normalize_key(p)));
            json!({ "files": s.files.iter().map(|p| model::file_info(p)).collect::<Vec<_>>() })
        }

        "clear_files" => {
            if state.borrow().converting {
                return error("转换进行中，暂不能清空文件");
            }
            let mut s = state.borrow_mut();
            s.files.clear();
            json!({ "files": Vec::<Value>::new() })
        }

        "browse_output_dir" => {
            let picked = FileDialog::new()
                .set_title("选择输出文件夹")
                .set_directory(&state.borrow().output_dir)
                .pick_folder();
            let folder = match picked {
                Some(p) => p,
                None => return Value::Null,
            };
            let mut s = state.borrow_mut();
            s.output_dir = folder;
            s.settings.output_dir = Some(s.output_dir.to_string_lossy().into_owned());
            s.settings.save();
            json!({ "output_dir": s.output_dir.to_string_lossy().into_owned() })
        }

        "set_format" => {
            let requested = args
                .first()
                .and_then(|v| v.as_str())
                .unwrap_or("MP3")
                .trim()
                .to_ascii_uppercase();
            let mut s = state.borrow_mut();
            if OUTPUT_FORMATS.iter().any(|f| f.to_ascii_uppercase() == requested) {
                s.output_format = requested;
            }
            json!({ "format": s.output_format })
        }

        "set_open_folder" => {
            let enabled = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
            let mut s = state.borrow_mut();
            s.open_folder = enabled;
            s.settings.open_folder = enabled;
            s.settings.save();
            json!({ "open_folder": enabled })
        }

        "set_on_top" => {
            let enabled = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
            if let Some(window) = state.borrow().window.as_ref() {
                set_topmost(window, enabled);
            }
            state.borrow_mut().on_top = enabled;
            json!({ "on_top": enabled })
        }

        "start_conversion" => {
            if state.borrow().converting {
                return json!({ "ok": false, "error": "转换正在进行中" });
            }
            let files = state.borrow().files.clone();
            if files.is_empty() {
                return json!({ "ok": false, "error": "请先添加要转换的文件" });
            }
            if find_ffmpeg().is_none() {
                return json!({
                    "ok": false,
                    "error": "未找到 FFmpeg，请将 ffmpeg.exe 放在程序目录或加入系统 PATH"
                });
            }
            let current_format = state.borrow().output_format.clone();
            let requested_format = args
                .first()
                .and_then(|v| v.as_str())
                .unwrap_or(&current_format)
                .trim()
                .to_ascii_uppercase();
            if !OUTPUT_FORMATS
                .iter()
                .any(|f| f.to_ascii_uppercase() == requested_format)
            {
                return json!({ "ok": false, "error": "不支持的输出格式" });
            }
            let (output_dir, format) = {
                let mut s = state.borrow_mut();
                s.output_format = requested_format;
                (s.output_dir.clone(), s.output_format.clone())
            };
            if let Err(e) = fs::create_dir_all(&output_dir) {
                return json!({ "ok": false, "error": format!("无法创建输出目录: {}", e) });
            }
            let worker = spawn_worker(files, output_dir, format, proxy.clone());
            let mut s = state.borrow_mut();
            s.converting = true;
            s.worker = Some(worker);
            json!({ "ok": true })
        }

        "toggle_pause" => {
            let paused = match state.borrow().worker.as_ref() {
                Some(worker) => {
                    let next = !worker.pause.load(std::sync::atomic::Ordering::SeqCst);
                    worker.pause.store(next, std::sync::atomic::Ordering::SeqCst);
                    next
                }
                None => false,
            };
            json!({ "paused": paused })
        }

        "stop_conversion" => {
            if !confirm("确认", "确定要停止转换吗？") {
                return json!({ "stopped": false });
            }
            let stopped = if let Some(worker) = state.borrow().worker.as_ref() {
                worker.stop.store(true, std::sync::atomic::Ordering::SeqCst);
                worker.pause.store(false, std::sync::atomic::Ordering::SeqCst);
                true
            } else {
                false
            };
            json!({ "stopped": stopped })
        }

        "open_url" => {
            let name = args.first().and_then(|v| v.as_str()).unwrap_or("");
            let url = ALLOWED_URLS
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, url)| *url);
            if let Some(url) = url {
                open_link(url);
            }
            json!({ "ok": url.is_some() })
        }

        _ => json!({ "error": format!("未知方法: {}", method) }),
    }
}

#[allow(unreachable_code)] // tao 的 event_loop.run 永不返回
fn main() -> wry::Result<()> {
    let settings = Settings::load();
    let output_dir = settings
        .output_dir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| exe_dir().join("AudioOutput"));
    let open_folder = settings.open_folder;

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title(APP_TITLE)
        .with_inner_size(tao::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT))
        .with_resizable(false)
        .with_window_icon(logo_icon())
        .build(&event_loop)
        .map_err(|e| wry::Error::Io(std::io::Error::other(e)))?;

    let proxy = event_loop.create_proxy();
    let state: SharedState = Rc::new(RefCell::new(AppState {
        files: Vec::new(),
        output_format: "MP3".to_string(),
        output_dir,
        open_folder,
        on_top: false,
        converting: false,
        worker: None,
        settings,
        window: Some(window),
    }));

    let ipc_state = Rc::clone(&state);
    let ipc_proxy = proxy.clone();
    let drop_state = Rc::clone(&state);
    let drop_proxy = proxy.clone();

    // WebView2 内核必须有一个可写目录，这里把它放到系统临时目录并开启 InPrivate，
    // 每次启动先清理上次的残留。这样程序目录与 %APPDATA% 都不会再出现 WebView2 文件夹。
    let web_data_dir = std::env::var_os("TEMP")
        .or_else(|| std::env::var_os("TMP"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("AudioConverterWebView2");
    if web_data_dir.exists() {
        let _ = fs::remove_dir_all(&web_data_dir);
    }
    let _ = fs::create_dir_all(&web_data_dir);
    let mut web_context = WebContext::new(Some(web_data_dir));

    let webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_incognito(true)
        .with_html(&assets::html())
        .with_initialization_script(BRIDGE_JS)
        .with_ipc_handler(move |request: wry::http::Request<String>| {
            let body = request.body().as_str();
            let message: Value = match serde_json::from_str(body) {
                Ok(v) => v,
                Err(_) => return,
            };
            let id = message.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let method = message.get("method").and_then(|v| v.as_str()).unwrap_or("");
            let args: Vec<Value> = message
                .get("args")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let result = dispatch(&ipc_state, &ipc_proxy, method, &args);
            resolve_api(&ipc_proxy, id, result);
        })
        .with_drag_drop_handler(move |event| {
            if let wry::DragDropEvent::Drop { paths, .. } = event {
                let paths: Vec<PathBuf> = paths
                    .into_iter()
                    .filter(|p| is_supported(p) || p.is_dir())
                    .collect();
                if paths.is_empty() {
                    return true;
                }
                let mut s = drop_state.borrow_mut();
                if s.converting {
                    emit(&drop_proxy, "toast", json!({ "message": "转换进行中，暂不能添加文件", "kind": "error" }));
                } else {
                    let added = add_paths(&mut s.files, paths);
                    emit(
                        &drop_proxy,
                        "files-updated",
                        json!({ "files": s.files.iter().map(|p| model::file_info(p)).collect::<Vec<_>>(), "added": added }),
                    );
                    if added > 0 {
                        emit(&drop_proxy, "toast", json!({ "message": format!("已添加 {} 个文件", added) }));
                    }
                }
            }
            true
        })
        .build(state.borrow().window.as_ref().unwrap())?;

    let loop_state = Rc::clone(&state);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::UserEvent(UserEvent::Eval(js)) => {
                let _ = webview.evaluate_script(&js);
            }

            Event::UserEvent(UserEvent::WorkerDone { success, .. }) => {
                let open_dir = {
                    let mut s = loop_state.borrow_mut();
                    s.converting = false;
                    s.worker = None;
                    s.open_folder && success > 0
                };
                if open_dir {
                    let dir = loop_state.borrow().output_dir.clone();
                    open_path(&dir);
                }
            }

            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                let converting = loop_state.borrow().converting;
                if converting && !confirm("确认", "转换正在进行中，确定要退出吗？") {
                    return;
                }
                {
                    let mut s = loop_state.borrow_mut();
                    s.settings.output_dir = Some(s.output_dir.to_string_lossy().into_owned());
                    s.settings.open_folder = s.open_folder;
                    s.settings.save();
                    if let Some(worker) = s.worker.as_mut() {
                        worker.stop.store(true, std::sync::atomic::Ordering::SeqCst);
                        worker.pause.store(false, std::sync::atomic::Ordering::SeqCst);
                    }
                }
                *control_flow = ControlFlow::Exit;
            }

            _ => {}
        }
    });

    Ok(())
}
