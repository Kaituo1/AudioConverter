use crate::model::{exe_dir, normalize_format};
use regex::Regex;
use serde_json::{json, Value};
use std::cmp::max;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, LazyLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tao::event_loop::EventLoopProxy;

/// Events sent from the conversion worker / IPC handler back to the UI thread.
pub enum UserEvent {
    Eval(String),
    WorkerDone {
        success: usize,
    },
}

pub fn emit(proxy: &EventLoopProxy<UserEvent>, kind: &str, data: Value) {
    let payload = json!({ "type": kind, "data": data });
    let js = format!("window.appEvent && window.appEvent({});", payload);
    let _ = proxy.send_event(UserEvent::Eval(js));
}

pub fn emit_done(proxy: &EventLoopProxy<UserEvent>, success: usize, fail: usize, stopped: bool) {
    emit(
        proxy,
        "done",
        json!({ "success": success, "fail": fail, "stopped": stopped }),
    );
    let _ = proxy.send_event(UserEvent::WorkerDone { success });
}

pub fn resolve_api(proxy: &EventLoopProxy<UserEvent>, id: i64, value: Value) {
    let js = format!(
        "window.__resolveApi({}, true, {});",
        id,
        value.to_string()
    );
    let _ = proxy.send_event(UserEvent::Eval(js));
}

pub struct WorkerControl {
    pub stop: Arc<AtomicBool>,
    pub pause: Arc<AtomicBool>,
    /// 当前正在运行的 ffmpeg 子进程 PID（0 表示没有），供退出时同步清理，避免留下孤儿进程。
    pub pid: Arc<AtomicU32>,
    join: Option<JoinHandle<()>>,
}

impl WorkerControl {
    /// 直接终止当前 ffmpeg 子进程（可在 UI 线程调用，不等待工作线程）。
    pub fn kill_process(&self) {
        let pid = self.pid.load(Ordering::SeqCst);
        if pid != 0 {
            terminate_process(pid);
        }
    }
}

impl Drop for WorkerControl {
    fn drop(&mut self) {
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(windows)]
pub(crate) fn set_no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub(crate) fn set_no_window(_cmd: &mut Command) {}

#[cfg(windows)]
#[link(name = "ntdll")]
extern "system" {
    fn NtSuspendProcess(process_handle: *mut c_void) -> i32;
    fn NtResumeProcess(process_handle: *mut c_void) -> i32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn TerminateProcess(handle: *mut c_void, exit_code: u32) -> i32;
}

/// Suspend/resume all threads of the ffmpeg process.
#[cfg(windows)]
pub fn suspend_process(pid: u32, suspend: bool) -> bool {
    const PROCESS_SUSPEND_RESUME: u32 = 0x0800;
    if pid == 0 {
        return false;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_SUSPEND_RESUME, 0, pid);
        if handle.is_null() {
            return false;
        }
        let code = if suspend {
            NtSuspendProcess(handle)
        } else {
            NtResumeProcess(handle)
        };
        CloseHandle(handle);
        code == 0
    }
}

#[cfg(not(windows))]
pub fn suspend_process(_pid: u32, _suspend: bool) -> bool {
    false
}

/// Terminate a process by PID without waiting for the worker loop.
#[cfg(windows)]
pub fn terminate_process(pid: u32) -> bool {
    const PROCESS_TERMINATE: u32 = 0x0001;
    if pid == 0 {
        return false;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let ok = TerminateProcess(handle, 1) != 0;
        CloseHandle(handle);
        ok
    }
}

#[cfg(not(windows))]
pub fn terminate_process(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    Command::new("kill")
        .arg("-9")
        .arg(pid.to_string())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// 查找优先级：exe 同级目录 → exe 下 `ffmpeg/` 子目录 → 当前工作目录（含其 `ffmpeg/` 子目录）→ 系统 PATH。
fn local_search_dirs() -> Vec<PathBuf> {
    let root = exe_dir();
    let mut dirs = vec![root.clone(), root.join("ffmpeg")];
    if let Ok(cwd) = std::env::current_dir() {
        if cwd != root {
            dirs.push(cwd.clone());
            dirs.push(cwd.join("ffmpeg"));
        }
    }
    dirs
}

pub fn find_ffmpeg() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["ffmpeg.exe", "ffmpeg"]
    } else {
        &["ffmpeg", "ffmpeg.exe"]
    };
    for dir in local_search_dirs() {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for name in names {
        if let Some(p) = find_in_path(name) {
            return Some(p);
        }
    }
    None
}

pub fn find_ffprobe(ffmpeg: Option<&Path>) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["ffprobe.exe", "ffprobe"]
    } else {
        &["ffprobe", "ffprobe.exe"]
    };
    let mut dirs = Vec::new();
    if let Some(parent) = ffmpeg.and_then(|ff| ff.parent()) {
        dirs.push(parent.to_path_buf());
    }
    dirs.extend(local_search_dirs());
    for dir in dirs {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for name in names {
        if let Some(p) = find_in_path(name) {
            return Some(p);
        }
    }
    None
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

pub fn probe_duration(ffprobe: &Path, file: &Path) -> Option<f64> {
    let mut cmd = Command::new(ffprobe);
    cmd.arg("-v")
        .arg("error")
        .arg("-show_entries")
        .arg("format=duration")
        .arg("-of")
        .arg("default=noprint_wrappers=1:nokey=1")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    set_no_window(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;

    // ffprobe 输出很小（一行浮点数），先等进程结束再读管道不会塞满缓冲区。
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let mut text = String::new();
    stdout.read_to_string(&mut text).ok()?;
    let seconds: f64 = text.trim().parse().ok()?;
    if seconds.is_finite() && seconds > 0.0 {
        Some(seconds)
    } else {
        None
    }
}

fn preset(format: &str) -> (Vec<&'static str>, Vec<&'static str>) {
    match format {
        "mp3" => (
            vec!["-f", "mp3"],
            vec!["-c:a", "libmp3lame", "-b:a", "320k"],
        ),
        "wav" => (vec!["-f", "wav"], vec!["-c:a", "pcm_s32le"]),
        "flac" => (
            vec!["-f", "flac"],
            vec!["-c:a", "flac", "-compression_level", "12"],
        ),
        "aac" => (vec!["-f", "adts"], vec!["-c:a", "aac", "-vbr", "5"]),
        "ogg" => (
            vec!["-f", "ogg"],
            vec!["-c:a", "libvorbis", "-q:a", "10"],
        ),
        "m4a" => (vec!["-f", "mp4"], vec!["-c:a", "aac", "-vbr", "5"]),
        "opus" => (
            vec!["-f", "opus"],
            vec![
                "-c:a",
                "libopus",
                "-vbr",
                "on",
                "-compression_level",
                "10",
            ],
        ),
        _ => (vec![], vec!["-c:a", "copy"]),
    }
}

fn unique_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    for counter in 1..100_000 {
        let name = if ext.is_empty() {
            format!("{}_{}", stem, counter)
        } else {
            format!("{}_{}.{}", stem, counter, ext)
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    path.to_path_buf()
}

fn terminate(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn pause_gate(child: &mut Child, control: &WorkerControl) -> bool {
    if !control.pause.load(Ordering::SeqCst) {
        return true;
    }
    let suspended = suspend_process(child.id(), true);
    while control.pause.load(Ordering::SeqCst) && !control.stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(100));
    }
    if suspended {
        suspend_process(child.id(), false);
    }
    !control.stop.load(Ordering::SeqCst)
}

static TIME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"time=(\d+):(\d+):(\d+(?:\.\d+)?)").unwrap());

/// 从 FFmpeg `-stats` 输出行中解析已处理秒数（`time=HH:MM:SS.xx`）。
fn parse_time_line(line: &str) -> Option<f64> {
    let caps = TIME_RE.captures(line)?;
    let hours = caps[1].parse::<f64>().unwrap_or(0.0);
    let minutes = caps[2].parse::<f64>().unwrap_or(0.0);
    let seconds = caps[3].parse::<f64>().unwrap_or(0.0);
    let total = hours * 3600.0 + minutes * 60.0 + seconds;
    if total.is_finite() {
        Some(total)
    } else {
        None
    }
}

const DEFAULT_DURATION_SECS: f64 = 180.0;
const ERROR_TAIL_LINES: usize = 12;
const ERROR_DETAIL_CHARS: usize = 400;

/// 环形保留最近 `ERROR_TAIL_LINES` 行非进度输出。
fn push_tail(tail: &mut VecDeque<String>, line: String) {
    while tail.len() >= ERROR_TAIL_LINES {
        tail.pop_front();
    }
    tail.push_back(line);
}

/// 取字符串末尾最多 `max_chars` 个字符；按字符计数，不会切在多字节字符中间。
fn tail_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        text.to_string()
    } else {
        text.chars().skip(count - max_chars).collect()
    }
}

struct ProgressState<'a> {
    index: usize,
    total: usize,
    duration: Option<f64>,
    proxy: &'a EventLoopProxy<UserEvent>,
    last_pct: f64,
    last_emit: Instant,
    error_tail: VecDeque<String>,
}

impl ProgressState<'_> {
    fn handle_line(&mut self, raw: &str) {
        let line = raw.trim();
        if line.is_empty() {
            return;
        }
        if let Some(seconds) = parse_time_line(line) {
            let base = self.duration.unwrap_or(DEFAULT_DURATION_SECS);
            let percent = (seconds / base * 100.0).clamp(0.0, 99.0);
            let now = Instant::now();
            if percent - self.last_pct >= 1.0
                || now.duration_since(self.last_emit) >= Duration::from_millis(400)
            {
                self.last_pct = percent;
                self.last_emit = now;
                let overall =
                    (self.index as f64 + percent / 100.0) / max(self.total, 1) as f64 * 100.0;
                emit(
                    self.proxy,
                    "file-progress",
                    json!({
                        "index": self.index,
                        "percent": (percent * 10.0).round() / 10.0,
                        "overall": (overall * 10.0).round() / 10.0,
                    }),
                );
            }
        } else if !line.contains("time=") {
            push_tail(&mut self.error_tail, line.to_string());
        }
    }

    fn error_detail(&self) -> String {
        self.error_tail
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(" | ")
    }
}

fn convert_one(
    index: usize,
    total: usize,
    src: &Path,
    output_dir: &Path,
    format: &str,
    ffmpeg: &Path,
    ffprobe: Option<&Path>,
    control: &WorkerControl,
    proxy: &EventLoopProxy<UserEvent>,
) -> (bool, String) {
    if !src.exists() {
        return (false, "文件不存在".to_string());
    }

    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_string());
    let output_path = unique_path(&output_dir.join(format!("{}.{}", stem, format)));

    let (flags, params) = preset(format);
    let mut cmd = Command::new(ffmpeg);
    cmd.arg("-i")
        .arg(src)
        .arg("-y")
        .arg("-loglevel")
        .arg("error")
        .arg("-stats");
    for flag in flags {
        cmd.arg(flag);
    }
    for param in params {
        cmd.arg(param);
    }
    cmd.arg(&output_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    set_no_window(&mut cmd);

    let duration = ffprobe.and_then(|probe| probe_duration(probe, src));
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (false, format!("无法启动 FFmpeg: {}", e)),
    };
    control.pid.store(child.id(), Ordering::SeqCst);
    let result = convert_child(&mut child, index, total, duration, control, proxy);
    control.pid.store(0, Ordering::SeqCst);
    result
}

fn convert_child(
    child: &mut Child,
    index: usize,
    total: usize,
    duration: Option<f64>,
    control: &WorkerControl,
    proxy: &EventLoopProxy<UserEvent>,
) -> (bool, String) {
    let stderr = match child.stderr.take() {
        Some(s) => s,
        None => {
            terminate(child);
            return (false, "无法读取 FFmpeg 输出".to_string());
        }
    };

    let mut state = ProgressState {
        index,
        total,
        duration,
        proxy,
        last_pct: -1.0,
        last_emit: Instant::now(),
        error_tail: VecDeque::with_capacity(ERROR_TAIL_LINES),
    };
    let mut reader = BufReader::new(stderr);
    let mut buf = [0u8; 4096];
    let mut line: Vec<u8> = Vec::with_capacity(512);

    loop {
        if control.stop.load(Ordering::SeqCst) {
            terminate(child);
            return (false, "用户停止".to_string());
        }
        if control.pause.load(Ordering::SeqCst) && !pause_gate(child, control) {
            terminate(child);
            return (false, "用户停止".to_string());
        }

        let read = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };

        for &byte in &buf[..read] {
            if control.stop.load(Ordering::SeqCst) {
                terminate(child);
                return (false, "用户停止".to_string());
            }
            if byte == b'\r' || byte == b'\n' {
                if !line.is_empty() {
                    state.handle_line(&String::from_utf8_lossy(&line));
                    line.clear();
                }
            } else {
                line.push(byte);
            }
        }
    }

    if !line.is_empty() {
        state.handle_line(&String::from_utf8_lossy(&line));
    }

    let status = match child.wait() {
        Ok(s) => s,
        Err(e) => return (false, format!("等待 FFmpeg 失败: {}", e)),
    };
    if status.success() {
        return (true, "转换成功".to_string());
    }

    let code = status.code().unwrap_or(-1);
    let detail = tail_chars(&state.error_detail(), ERROR_DETAIL_CHARS);
    let message = if detail.is_empty() {
        format!("FFmpeg 错误 ({})", code)
    } else {
        format!("FFmpeg 错误 ({}): {}", code, detail)
    };
    (false, message)
}

pub fn spawn_worker(
    files: Vec<PathBuf>,
    output_dir: PathBuf,
    format: String,
    proxy: EventLoopProxy<UserEvent>,
) -> WorkerControl {
    let stop = Arc::new(AtomicBool::new(false));
    let pause = Arc::new(AtomicBool::new(false));
    let pid = Arc::new(AtomicU32::new(0));
    let worker_stop = stop.clone();
    let worker_pause = pause.clone();
    let worker_pid = pid.clone();

    let handle = thread::spawn(move || {
        let format = normalize_format(&format);
        let total = files.len();
        let mut success = 0usize;
        let mut fail = 0usize;

        let ffmpeg = find_ffmpeg();
        let ffprobe = ffmpeg.as_deref().and_then(|p| find_ffprobe(Some(p)));

        for (index, path) in files.iter().enumerate() {
            if worker_stop.load(Ordering::SeqCst) {
                break;
            }
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            emit(&proxy, "file-start", json!({ "index": index, "name": name }));
            emit(
                &proxy,
                "progress",
                json!({ "percent": (index as f64 / max(total, 1) as f64 * 100.0).round() }),
            );

            let control = WorkerControl {
                stop: worker_stop.clone(),
                pause: worker_pause.clone(),
                pid: worker_pid.clone(),
                join: None,
            };
            let (ok, message) = match ffmpeg.as_deref() {
                None => (false, "FFmpeg 未找到".to_string()),
                Some(ff) => convert_one(
                    index,
                    total,
                    path,
                    &output_dir,
                    &format,
                    ff,
                    ffprobe.as_deref(),
                    &control,
                    &proxy,
                ),
            };

            if ok {
                success += 1;
            } else {
                fail += 1;
            }
            emit(
                &proxy,
                "file-done",
                json!({ "index": index, "success": ok, "message": message }),
            );
            emit(
                &proxy,
                "progress",
                json!({ "percent": ((index + 1) as f64 / max(total, 1) as f64 * 100.0).round() }),
            );
        }

        let stopped = worker_stop.load(Ordering::SeqCst);
        emit_done(&proxy, success, fail, stopped);
    });

    WorkerControl {
        stop,
        pause,
        pid,
        join: Some(handle),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_maps_every_output_format() {
        assert_eq!(preset("mp3").0, vec!["-f", "mp3"]);
        assert_eq!(preset("wav").0, vec!["-f", "wav"]);
        assert_eq!(preset("wav").1, vec!["-c:a", "pcm_s32le"]);
        assert_eq!(preset("flac").0, vec!["-f", "flac"]);
        assert_eq!(preset("aac").0, vec!["-f", "adts"]);
        assert_eq!(preset("ogg").0, vec!["-f", "ogg"]);
        assert_eq!(preset("m4a").0, vec!["-f", "mp4"]);
        assert_eq!(preset("opus").0, vec!["-f", "opus"]);
    }

    #[test]
    fn parse_time_line_reads_ffmpeg_stats() {
        let line = "frame=  100 fps=0.0 q=-0.0 size= 256kB time=00:01:02.50 bitrate= 33.0kbits/s speed=1.2x";
        let seconds = parse_time_line(line).expect("stats line should contain time=");
        assert!((seconds - 62.5).abs() < 1e-9);

        let long = "size=1kB time=01:00:00.00 bitrate=1.0kbits/s";
        let seconds = parse_time_line(long).expect("hours should parse");
        assert!((seconds - 3600.0).abs() < 1e-9);

        assert_eq!(parse_time_line("Press [q] to stop, [?] for help"), None);
        assert_eq!(parse_time_line(""), None);
    }

    #[test]
    fn tail_chars_never_splits_multibyte_chars() {
        let text = "错".repeat(500);
        let tail = tail_chars(&text, ERROR_DETAIL_CHARS);
        assert_eq!(tail.chars().count(), ERROR_DETAIL_CHARS);
        assert_eq!(tail, "错".repeat(ERROR_DETAIL_CHARS));

        let mixed = format!("{}尾部", "a".repeat(399));
        let tail = tail_chars(&mixed, 400);
        assert_eq!(tail.chars().count(), 400);
        assert!(tail.ends_with("尾部"));

        assert_eq!(tail_chars("short", 400), "short");
        assert_eq!(tail_chars("", 400), "");
    }

    #[test]
    fn push_tail_keeps_only_last_lines() {
        let mut tail = VecDeque::new();
        for i in 0..20 {
            push_tail(&mut tail, format!("line {}", i));
        }
        assert_eq!(tail.len(), ERROR_TAIL_LINES);
        assert_eq!(tail.front().unwrap(), "line 8");
        assert_eq!(tail.back().unwrap(), "line 19");
    }

    #[test]
    fn progress_detection_does_not_pollute_error_tail() {
        let stats = "size= 1kB time=00:00:05.00 bitrate= 1.0kbits/s";
        assert!(parse_time_line(stats).is_some());
        assert!(stats.contains("time="));
        assert!(parse_time_line("Invalid data found when processing input").is_none());
    }
}
