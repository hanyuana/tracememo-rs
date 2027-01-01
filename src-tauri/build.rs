use std::path::{Path, PathBuf};

fn copy_webview2_loader_if_needed() {
    let Ok(out_dir) = std::env::var("OUT_DIR") else { return };
    let out_path = PathBuf::from(&out_dir);
    let Some(build_dir) = out_path
        .ancestors()
        .find(|p| p.file_name().and_then(|s| s.to_str()) == Some("build"))
    else {
        return;
    };
    let Some(target_dir) = build_dir.parent() else { return };
    find_and_copy_dll(build_dir, target_dir, 0);
}

fn find_and_copy_dll(dir: &Path, target_dir: &Path, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.file_name().and_then(|s| s.to_str()) == Some("WebView2Loader.dll")
            && p.to_string_lossy().contains("x64")
        {
            let _ = std::fs::copy(&p, target_dir.join("WebView2Loader.dll"));
            return true;
        }
        if p.is_dir() && find_and_copy_dll(&p, target_dir, depth + 1) {
            return true;
        }
    }
    false
}

fn main() {
    // 若本机未安装 MinGW windres.exe，捕获图标编译步 panic 并补齐 WebView2Loader.dll 拷贝
    if std::panic::catch_unwind(|| tauri_build::build()).is_err() {
        println!("cargo:warning=未检测到 windres.exe，已跳过 Windows .rc 图标嵌入并继续纯 Rust 构建");
        copy_webview2_loader_if_needed();
    }
}
