use std::collections::HashSet;
use std::path::Path;

use big_media_components::playlist_order::natural_path_cmp;
use big_os_kit::subprocess::BigSubprocessSpec;

use super::super::playlist::{AUDIO_EXTENSIONS, SCAN_LIMIT, ScanResult, VIDEO_EXTENSIONS};
use super::is_media_file;

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "__pycache__",
    ".git",
    ".cache",
    ".npm",
    ".cargo",
    "target",
    "build",
    "dist",
    ".local",
    ".vscode",
    ".idea",
];

pub fn scan_folder_flat(folder: &Path) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let path_str = big_media_engines::url::path_text(&path).into_owned();
                if is_media_file(&path_str) {
                    files.push(path_str);
                }
            }
        }
    }
    files.sort_by(|a, b| natural_path_cmp(a, b));
    files
}

/// Skips hidden entries (leading `.`). A link to a folder is a folder here,
/// as the file listing follows links to files.
pub fn list_subfolders(folder: &Path) -> Vec<String> {
    let mut dirs = Vec::new();
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.starts_with('.') {
                    dirs.push(big_media_engines::url::path_text(&entry.path()).into_owned());
                }
            }
        }
    }
    dirs.sort_by(|a, b| natural_path_cmp(a, b));
    dirs
}

/// Prefers `fd` for speed; falls back to a hand-rolled walker when unavailable.
pub fn scan_folder_recursive(folder: &Path) -> ScanResult {
    let all_extensions: Vec<&str> = VIDEO_EXTENSIONS
        .iter()
        .chain(AUDIO_EXTENSIONS.iter())
        .copied()
        .collect();
    let ext_args: Vec<String> = all_extensions
        .iter()
        .flat_map(|ext| vec!["-e".to_string(), (*ext).to_string()])
        .collect();

    // Like the walker below: links followed, ignore files ignored, the same
    // folders skipped. Every match comes back and is sorted before the cut:
    // `--max-results` keeps whichever matches fd finds first, in parallel.
    let mut builder = BigSubprocessSpec::builder()
        .program("fd")
        .arg("-t")
        .arg("f")
        .arg("--follow")
        .arg("--no-ignore");
    for dir in SKIP_DIRS {
        builder = builder.arg("--exclude").arg(*dir);
    }
    for arg in &ext_args {
        builder = builder.arg(arg);
    }
    builder = builder
        .arg("--color=never")
        .arg("--absolute-path")
        .arg("--print0")
        // Pattern and folder after `--`: a folder starting with `-` stays a path.
        .arg("--")
        .arg(".")
        .arg(folder.as_os_str());

    if let Ok(output) = builder.build().run()
        && output.status.success()
    {
        use std::os::unix::ffi::OsStrExt as _;
        let mut files: Vec<String> = output
            .stdout
            .split(|&byte| byte == 0)
            .filter(|name| !name.is_empty())
            .map(|name| {
                big_media_engines::url::path_text(Path::new(std::ffi::OsStr::from_bytes(name)))
                    .into_owned()
            })
            .filter(|path| is_media_file(path))
            .collect();
        files.sort_by(|a, b| natural_path_cmp(a, b));
        let total_found = files.len();
        let truncated = total_found > SCAN_LIMIT;
        if truncated {
            files.truncate(SCAN_LIMIT);
        }
        return ScanResult {
            files,
            truncated,
            total_found,
        };
    }

    let mut files = Vec::new();
    let mut visited = HashSet::new();
    walk_dir(folder, &mut files, &mut visited, 0);
    files.sort_by(|a, b| natural_path_cmp(a, b));
    let total_found = files.len();
    let truncated = total_found > SCAN_LIMIT;
    if truncated {
        files.truncate(SCAN_LIMIT);
    }
    ScanResult {
        files,
        truncated,
        total_found,
    }
}

/// `(dev, inode)` set guards against symlink loops.
fn walk_dir(dir: &Path, result: &mut Vec<String>, visited: &mut HashSet<(u64, u64)>, depth: u32) {
    if depth > 20 || result.len() >= SCAN_LIMIT + 100 {
        return;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = std::fs::metadata(dir) {
            let key = (meta.dev(), meta.ino());
            if !visited.insert(key) {
                return;
            }
        }
    }

    let is_code_dir = dir.join("package.json").exists() || dir.join("tsconfig.json").exists();

    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if result.len() >= SCAN_LIMIT + 100 {
                return;
            }
            let path = entry.path();
            if path.is_dir() {
                let name = path
                    .file_name()
                    .map_or_default(|name| name.to_string_lossy().to_string());
                if !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_str()) {
                    walk_dir(&path, result, visited, depth + 1);
                }
            } else if path.is_file()
                && let Some(ext_lower) = big_media_components::media::files::extension(&path)
            {
                if !VIDEO_EXTENSIONS.contains(&ext_lower.as_str())
                    && !AUDIO_EXTENSIONS.contains(&ext_lower.as_str())
                {
                    continue;
                }
                if ext_lower == "ts"
                    && (is_code_dir
                        || !big_media_components::media::files::is_mpeg_ts(
                            &big_media_engines::url::path_text(&path),
                        ))
                {
                    continue;
                }
                result.push(big_media_engines::url::path_text(&path).into_owned());
            }
        }
    }
}
