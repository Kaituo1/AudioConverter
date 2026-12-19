use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn find_static_loader() -> Option<PathBuf> {
    let home = env::var("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|_| env::var("HOME").map(|h| Path::new(&h).join(".cargo")))
        .ok()?;
    let src_root = home.join("registry").join("src");
    for registry in fs::read_dir(src_root).ok()?.flatten() {
        for entry in fs::read_dir(registry.path()).ok()?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("webview2-com-sys-") {
                continue;
            }
            let candidate = entry.path().join("x64").join("WebView2LoaderStatic.lib");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=logo.ico");
    println!("cargo:rerun-if-env-changed=NO_STATIC_WEBVIEW2");
    println!("cargo::rustc-check-cfg=cfg(static_webview2)");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("logo.ico")
            .compile()
            .expect("嵌入 logo.ico 失败");
    }

    // GNU 目标下 webview2-com-sys 用 #[link(name = "WebView2Loader.dll")] 动态链接。
    // 在自己的 OUT_DIR 放一个同名文件、内容为静态库；链接器优先从我们的 -L 路径解析，
    // 于是 loader 被静态链进 exe，不再依赖外部 WebView2Loader.dll。
    if env::var_os("NO_STATIC_WEBVIEW2").is_none()
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
    {
        let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
        let source = find_static_loader().expect("找不到 WebView2LoaderStatic.lib");
        // -lWebView2Loader.dll 会先找 libWebView2Loader.dll.a，这里用这个规范名伪装成静态归档
        fs::copy(&source, out.join("libWebView2Loader.dll.a")).expect("复制静态 loader 失败");
        println!("cargo:rustc-cfg=static_webview2");
        println!("cargo:rustc-link-search=native={}", out.display());
        println!("cargo:rerun-if-changed={}", source.display());
    }
}
