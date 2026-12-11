use std::path::Path;

use crate::i18n::i18n;

pub fn folder_display_name(path: &str) -> String {
    big_media_app::files::folder_display_name(path)
}

/// Returns `(display_name, full_path)` per ancestor up to `~` or `/`; up to
/// `/` when no absolute home folder is known.
pub fn breadcrumb_segments(folder: &str) -> Vec<(String, String)> {
    let path = big_media_engines::url::media_path(folder);
    let home = big_os_kit::settings::home_dir();
    let mut segments = Vec::new();
    let mut current = path.to_path_buf();

    loop {
        let at_home = home.as_ref() == Some(&current);
        let name = if at_home {
            i18n("Home")
        } else {
            current.file_name().map_or_else(
                || "/".to_string(),
                |name| name.to_string_lossy().to_string(),
            )
        };
        segments.push((
            name,
            big_media_engines::url::path_text(&current).into_owned(),
        ));

        if at_home || current == Path::new("/") {
            break;
        }
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent.to_path_buf();
    }

    segments.reverse();
    segments
}
