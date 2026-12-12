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

/// Guards: regression: fd's output read as text replaced the bytes of a name
/// that is not UTF-8, so the scan named files that do not exist.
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
