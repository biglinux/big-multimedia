use super::*;

#[test]
fn scan_folder_flat_filters_media_files() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.mp3"), "").unwrap();
    std::fs::write(dir.path().join("b.txt"), "").unwrap();
    std::fs::write(dir.path().join("c.mp4"), "").unwrap();
    let files = scan_folder_flat(dir.path());
    assert_eq!(files.len(), 2);
    assert!(files.iter().any(|file| file.ends_with("a.mp3")));
    assert!(files.iter().any(|file| file.ends_with("c.mp4")));
}

#[test]
fn list_subfolders_returns_visible_directories_only() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("albums")).unwrap();
    std::fs::create_dir(dir.path().join(".cache")).unwrap();
    let dirs = list_subfolders(dir.path());
    assert_eq!(dirs.len(), 1);
    assert!(dirs[0].ends_with("albums"));
}

/// Guards: regression: text read from a name that is not UTF-8 named files that
/// do not exist.
#[test]
fn recursive_scan_names_files_on_disk() {
    use std::os::unix::ffi::OsStrExt as _;
    let dir = tempfile::tempdir().unwrap();
    let folder = dir
        .path()
        .join(std::ffi::OsStr::from_bytes(b"Batalh\xe4es"));
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("1.mp4"), "").unwrap();
    std::fs::write(dir.path().join("2.mkv"), "").unwrap();
    let scan = scan_folder_recursive(dir.path());
    assert_eq!(scan.files.len(), 2, "{:?}", scan.files);
    for file in &scan.files {
        assert!(big_media_engines::url::media_path(file).is_file(), "{file}");
    }
}

/// macOS leaves a `._film.mkv` beside each film on a stick it wrote.
#[test]
fn scans_leave_hidden_files_out() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("build/.hidden")).unwrap();
    for name in [
        "film.mkv",
        "._film.mkv",
        "build/2.mkv",
        "build/.hidden/3.mkv",
    ] {
        std::fs::write(dir.path().join(name), "").unwrap();
    }
    std::os::unix::fs::symlink(dir.path(), dir.path().join("build/loop")).unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
    assert_eq!(scan_folder_flat(dir.path()), [path("film.mkv")]);
    assert_eq!(
        scan_folder_recursive(dir.path()).files,
        [path("build/2.mkv"), path("film.mkv")]
    );
}

#[test]
fn recursive_scan_keeps_first_files_in_order() {
    use crate::media::playlist::SCAN_LIMIT;
    let dir = tempfile::tempdir().unwrap();
    for number in 1..=SCAN_LIMIT + 200 {
        std::fs::write(dir.path().join(format!("{number}.mp4")), "").unwrap();
    }
    let scan = scan_folder_recursive(dir.path());
    assert!(scan.truncated);
    assert_eq!(scan.total_found, SCAN_LIMIT + 200);
    assert_eq!(scan.files.len(), SCAN_LIMIT);
    assert!(scan.files[SCAN_LIMIT - 1].ends_with(&format!("/{SCAN_LIMIT}.mp4")));
}
