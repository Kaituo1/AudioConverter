# 音频格式转换器 v3.0 — Rust 重写版

把原来的 `音频格式转换器v3.0.py`（pywebview + FFmpeg 套壳）完整重写为 **纯 Rust 后端 + WebView2 前端**，界面资源（`web/` 下的 HTML/CSS/JS 与图片）原样复用，JS 调用的 `window.pywebview.api` 接口保持不变。

## 架构对应关系

| 原 Python 实现 | Rust 实现 |
| --- | --- |
| `webview.create_window` + `pywebview` | `tao`（窗口/事件循环）+ `wry`（WebView2） |
| `js_api = AudioConverterApi` | `window.ipc.postMessage` → `dispatch()` → Promise resolve |
| `window.evaluate_js("window.appEvent(...)")` | `EventLoopProxy<UserEvent::Eval>` → `WebView::evaluate_script` |
| `threading.Thread` 转换线程 | `std::thread::spawn` 工作线程 + `AtomicBool` 停止/暂停 |
| `ctypes` + `NtSuspendProcess` | 直接 `extern "system"` 调用 `ntdll.dll` |
| `shutil.which` 查找 FFmpeg | 手写 PATH/目录扫描 |
| `subprocess.PIPE` 解析 `time=` | 逐字节读取 stderr，正则提取进度 |
| `%APPDATA%/AudioConverter/settings.json` | `serde` 读写同一路径，兼容原配置 |

关键模块：

- `src/main.rs`：窗口、事件循环、JS 桥接、原生文件对话框、窗口置顶、退出确认
- `src/model.rs`：文件列表、格式常量、配置持久化、文件大小格式化、路径去重
- `src/engine.rs`：FFmpeg/FFprobe 查找、编码预设、探测时长、批量转换、暂停/停止/进度事件
- `src/assets.rs`：把 web 资源编译进 exe 并生成自包含 HTML
- `src/msvc_compat.rs`：GNU 静态链接 WebView2 Loader 所需的 MSVC CRT 符号兼容层

## 功能

- 批量添加文件 / 文件夹、拖拽添加（去重）
- 输出格式：MP3 / WAV / FLAC / AAC / OGG / M4A / OPUS，参数与原版逐项一致
- 真实进度（ffprobe 时长 + FFmpeg `time=` 解析）、逐文件状态、总进度
- 暂停/继续（挂起 FFmpeg 进程）、停止、转换中锁定文件与设置修改
- 完成后可选打开输出目录、窗口置顶、作者链接与打赏弹窗
- 设置保存到 `%APPDATA%\AudioConverter\settings.json`

## 构建

需要 Windows 10/11 x64、Rust（1.92+，因为 `wry 0.58`）、以及可用的 MSVC 或 MinGW 链接器。WebView2 运行时在 Win11 / 新版 Win10 已内置；旧系统需安装 Evergreen Runtime。

```bash
rustup toolchain install stable-x86_64-pc-windows-msvc   # 推荐，需 VS C++ Build Tools
cd audio-converter-rs
cargo build --release
```

若机器没有 MSVC 链接器，可用 MinGW-w64：

```bash
rustup toolchain install stable-x86_64-pc-windows-gnu
rustup override set stable-x86_64-pc-windows-gnu
# 把 mingw64/bin 加入 PATH（提供 gcc.exe / dlltool.exe / ar.exe）
cargo build --release
```

产物：`target/release/audio-converter-rs.exe`

### 图标

- `build.rs` 通过 `winresource` 把 `logo.ico` 嵌入 exe，资源管理器与任务栏显示程序图标
- 窗口标题栏图标由 `web/assets/logo.png` 解码后设置（`tao::window::Icon`）
- 注意：原项目的 `logo.ico` 实际是改了扩展名的 PNG，windres 无法识别；本项目中的 `logo.ico` 是由 `web/assets/logo.png` 转换出的真正多尺寸 ICO（256/128/64/48/32/16）
- GNU 构建需要 `windres.exe` 在 PATH 中（MinGW-w64 自带）；MSVC 构建需要 `rc.exe`（Visual Studio C++ Build Tools 自带）

## 单文件说明

发布版只需要 **一个 exe**，不需要 `WebView2Loader.dll`，也不需要 `web/` 文件夹。启动时不会出现黑色控制台窗口（`src/main.rs` 的 `#![windows_subsystem = "windows"]` 让链接器使用 GUI 子系统，PE 头 `Subsystem = 2`）：

- `build.rs` 把 `WebView2LoaderStatic.lib` 伪装成 `libWebView2Loader.dll.a` 放到构建输出目录，链接器优先解析它，从而静态链接 WebView2 Loader
- GNU 目标下静态库引用的 MSVC CRT 内部符号由 `src/msvc_compat.rs` 提供最小实现（栈保护 cookie、C++ 线程安全静态变量和 `nothrow new/delete`）
- `src/assets.rs` 用 `include_str!` / `include_bytes!` 把 `index.html`、`app.js`、`style.css` 与三张图片编译进 exe；CSS/JS 内联、图片转 data URI，WebView 通过 `with_html()` 加载完整自包含页面

若静态链接在你的工具链上出问题，可在构建时设置 `NO_STATIC_WEBVIEW2=1` 回退到动态 DLL 模式，此时需把 `WebView2Loader.dll` 放在 exe 旁边。

## 运行与分发

直接运行 `audio-converter-rs.exe` 即可。转换功能还需要 FFmpeg：把 `ffmpeg.exe`（推荐同时放 `ffprobe.exe` 以获得精确进度）放在 exe 同级目录、`ffmpeg/` 子目录，或加入系统 PATH。

```
任意目录/
└── audio-converter-rs.exe      # 单文件，界面已内嵌
    ffmpeg.exe / ffprobe.exe    # 可选，也可在 PATH 中
```

源码开发时仍保留原始 `web/` 目录，便于直接修改界面后重新 `include`。

## 与原版的差异

- 无 Python 运行时、无 pywebview 依赖；只依赖 WebView2（系统组件）
- JS 层不改动，Rust 侧注入兼容垫片实现相同的 Promise API 与事件协议（含 `pywebviewready` 事件和 IPC 消息队列兜底）
- FFmpeg 编码参数、进度算法、设置路径与原版保持逐项一致
- 发布版为单文件 exe（约 3 MB），无需 PyInstaller 打包
