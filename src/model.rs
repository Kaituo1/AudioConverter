use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub const SUPPORTED_AUDIO: &[&str] = &[
    "wav", "mp3", "flac", "aac", "ogg", "wma", "m4a",
    "aiff", "alac", "ape", "opus", "wv", "dsf", "dff",
];

pub const SUPPORTED_VIDEO: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm",
    "mpg", "mpeg", "ts", "m2ts", "3gp", "vob", "ogv",
];

pub const OUTPUT_FORMATS: &[&str] = &["mp3", "wav", "flac", "aac", "ogg", "m4a", "opus"];

/// 前端/界面层使用大写格式名（`"MP3"`、`"FLAC"`…），这里统一规范成
/// `OUTPUT_FORMATS` 与 FFmpeg preset 使用的小写名；未知格式回退为 `"mp3"`。
pub fn normalize_format(format: &str) -> String {
    let lower = format.to_ascii_lowercase();
    if OUTPUT_FORMATS.contains(&lower.as_str()) {
        lower
    } else {
        "mp3".to_string()
    }
}

pub const ALLOWED_URLS: &[(&str, &str)] = &[
    ("github", "https://github.com/Kaituo1/AudioConverter"),
    ("bilibili", "https://space.bilibili.com/209568678"),
];

#[derive(Clone, Serialize)]
pub struct FileInfo {
    pub path: String,
    pub name: String,
    pub size: i64,
    pub size_text: String,
    pub ext: String,
}

#[derive(Clone, Serialize)]
pub struct StateSnapshot {
    pub files: Vec<FileInfo>,
    pub format: String,
    pub output_dir: String,
    pub open_folder: bool,
    pub converting: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Settings {
    pub output_dir: Option<String>,
    #[serde(default = "default_true")]
    pub open_folder: bool,
}

impl Settings {
    pub fn path() -> PathBuf {
        let base = env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("AudioConverter").join("settings.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, text);
        }
    }
}

/// WebView2 用户数据目录：放到 `%LOCALAPPDATA%\AudioConverter\WebView2`，
/// 避免默认写在 exe 旁边（放在 `Program Files` 等只读目录时会直接启动失败）。
pub fn webview_data_dir() -> PathBuf {
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| env::var_os("APPDATA").map(PathBuf::from))
        .unwrap_or_else(env::temp_dir);
    base.join("AudioConverter").join("WebView2")
}

pub fn exe_dir() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

pub fn format_size(size: i64) -> String {
    if size < 0 {
        return "未知".to_string();
    }
    let mut value = size as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if value < 1024.0 {
            return format!("{:.1} {}", value, unit);
        }
        value /= 1024.0;
    }
    format!("{:.1} TB", value)
}

pub fn normalize_key(path: &Path) -> String {
    let absolute: PathBuf = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    #[cfg(windows)]
    {
        absolute.to_string_lossy().to_lowercase().replace('/', "\\")
    }
    #[cfg(not(windows))]
    {
        absolute.to_string_lossy()
    }
}

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|s| {
            let s = s.to_ascii_lowercase();
            SUPPORTED_AUDIO.contains(&s.as_str()) || SUPPORTED_VIDEO.contains(&s.as_str())
        })
        .unwrap_or(false)
}

const MAX_WALK_DEPTH: usize = 64;

/// 递归扫描目录下的受支持文件；记录已访问的真实路径并限制深度，
/// 防止符号链接 / NTFS junction 造成循环递归。
pub fn walk_supported(folder: &Path, out: &mut Vec<PathBuf>) {
    let mut visited = HashSet::new();
    walk_supported_inner(folder, out, &mut visited, 0);
}

fn walk_supported_inner(
    folder: &Path,
    out: &mut Vec<PathBuf>,
    visited: &mut HashSet<PathBuf>,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    let key = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    if !visited.insert(key) {
        return;
    }
    let entries = match fs::read_dir(folder) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_supported_inner(&path, out, visited, depth + 1);
        } else if is_supported(&path) {
            out.push(path);
        }
    }
}

pub fn file_info(path: &Path) -> FileInfo {
    let size = fs::metadata(path).map(|m| m.len() as i64).unwrap_or(-1);
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_uppercase();
    FileInfo {
        path: path.to_string_lossy().into_owned(),
        name,
        size,
        size_text: format_size(size),
        ext,
    }
}

/// Add files (walking folders), deduplicating by normalized path.
pub fn add_paths(files: &mut Vec<PathBuf>, incoming: Vec<PathBuf>) -> usize {
    let known: HashSet<String> = files.iter().map(|p| normalize_key(p)).collect();
    let mut seen = known;
    let mut added = 0usize;
    for raw in incoming {
        let mut candidates = Vec::new();
        if raw.is_dir() {
            walk_supported(&raw, &mut candidates);
        } else if is_supported(&raw) {
            candidates.push(raw.clone());
        }
        for candidate in candidates {
            let key = normalize_key(&candidate);
            if seen.contains(&key) {
                continue;
            }
            seen.insert(key);
            files.push(candidate);
            added += 1;
        }
    }
    added
}

pub fn snapshot(files: &[PathBuf], format: &str, output_dir: &Path, open_folder: bool, converting: bool) -> StateSnapshot {
    StateSnapshot {
        files: files.iter().map(|p| file_info(p)).collect(),
        format: format.to_string(),
        output_dir: output_dir.to_string_lossy().into_owned(),
        open_folder,
        converting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_test_dir(tag: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = env::temp_dir().join(format!(
            "audio_converter_test_{}_{}_{}",
            tag,
            std::process::id(),
            stamp
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn normalize_format_accepts_ui_uppercase_names() {
        assert_eq!(normalize_format("MP3"), "mp3");
        assert_eq!(normalize_format("WAV"), "wav");
        assert_eq!(normalize_format("FLAC"), "flac");
        assert_eq!(normalize_format("AAC"), "aac");
        assert_eq!(normalize_format("OGG"), "ogg");
        assert_eq!(normalize_format("M4A"), "m4a");
        assert_eq!(normalize_format("OPUS"), "opus");
        assert_eq!(normalize_format("mp3"), "mp3");
        assert_eq!(normalize_format("FlAc"), "flac");
    }

    #[test]
    fn normalize_format_falls_back_to_mp3() {
        assert_eq!(normalize_format(""), "mp3");
        assert_eq!(normalize_format("exe"), "mp3");
        assert_eq!(normalize_format("wma"), "mp3");
        assert_eq!(normalize_format(" mp3 "), "mp3");
    }

    #[test]
    fn format_size_handles_negative_and_units() {
        assert_eq!(format_size(-1), "未知");
        assert_eq!(format_size(0), "0.0 B");
        assert_eq!(format_size(1023), "1023.0 B");
        assert_eq!(format_size(1024), "1.0 KB");
        assert_eq!(format_size(1024 * 1024), "1.0 MB");
        assert_eq!(format_size(1024 * 1024 * 1024), "1.0 GB");
        assert_eq!(format_size(1024_i64.pow(4)), "1.0 TB");
    }

    #[test]
    fn is_supported_checks_extension_case_insensitively() {
        assert!(is_supported(Path::new("song.mp3")));
        assert!(is_supported(Path::new("song.MP3")));
        assert!(is_supported(Path::new("clip.mkv")));
        assert!(!is_supported(Path::new("notes.txt")));
        assert!(!is_supported(Path::new("no_extension")));
    }

    #[test]
    fn add_paths_walks_folders_and_deduplicates() {
        let root = temp_test_dir("add");
        fs::create_dir_all(root.join("sub").join("deep")).unwrap();
        fs::write(root.join("a.mp3"), b"x").unwrap();
        fs::write(root.join("b.txt"), b"x").unwrap();
        fs::write(root.join("sub").join("c.wav"), b"x").unwrap();
        fs::write(root.join("sub").join("deep").join("d.flac"), b"x").unwrap();

        let mut files: Vec<PathBuf> = Vec::new();
        let added = add_paths(&mut files, vec![root.clone()]);
        assert_eq!(added, 3);
        assert_eq!(files.len(), 3);

        let names: HashSet<String> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains("a.mp3"));
        assert!(names.contains("c.wav"));
        assert!(names.contains("d.flac"));
        assert!(!names.contains("b.txt"));

        // 再次添加同一目录或单个已存在文件都不应重复。
        assert_eq!(add_paths(&mut files, vec![root.clone()]), 0);
        assert_eq!(add_paths(&mut files, vec![root.join("a.mp3")]), 0);

        // 不支持的单个文件被忽略。
        assert_eq!(add_paths(&mut files, vec![root.join("b.txt")]), 0);

        // 新增一个受支持文件后只增加 1。
        fs::write(root.join("e.ogg"), b"x").unwrap();
        assert_eq!(add_paths(&mut files, vec![root.join("e.ogg")]), 1);
        assert_eq!(files.len(), 4);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn snapshot_reports_current_state() {
        let files = vec![PathBuf::from("demo.mp3")];
        let snap = snapshot(&files, "MP3", Path::new("out"), true, false);
        assert_eq!(snap.files.len(), 1);
        assert_eq!(snap.format, "MP3");
        assert_eq!(snap.output_dir, "out");
        assert!(snap.open_folder);
        assert!(!snap.converting);
    }
}
