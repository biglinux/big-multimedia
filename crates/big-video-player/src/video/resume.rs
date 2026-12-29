//! How far a video was watched before it was closed.

use gtk::glib;

/// Where mpv would resume `path` (seconds), from its watch-later file: the
/// MD5 of the path, under the player's own directory.
pub(crate) fn resume_seconds(path: &str) -> Option<f64> {
    let name =
        glib::compute_checksum_for_string(glib::ChecksumType::Md5, path)?.to_ascii_uppercase();
    let file = big_os_kit::settings::data_home_checked()?
        .join(big_media_data::config::video::WATCH_LATER_RELATIVE)
        .join(name);
    std::fs::read_to_string(file)
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("start=")?.trim().parse::<f64>().ok())
        .filter(|seconds| *seconds > 0.0)
}
