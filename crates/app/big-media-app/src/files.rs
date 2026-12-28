// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Names of files and folders, for people to read or to be made of text, and
//! the drives that are there.

use std::path::{Path, PathBuf};

/// Longest stem [`sanitize_filename_stem_preserve_unicode`] returns, leaving
/// room under the usual 255-byte limit for the suffix the caller adds.
const MAX_STEM_BYTES: usize = 200;

/// Sanitize a user-facing filename stem while preserving Unicode letters/numbers,
/// cut to 200 bytes on a character boundary.
#[must_use]
pub fn sanitize_filename_stem_preserve_unicode(input: &str, fallback: &str) -> String {
    let mut safe = input
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || character == ' ' || character == '-' {
                character
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .replace(' ', "_");
    safe.truncate(safe.floor_char_boundary(MAX_STEM_BYTES));
    if safe.is_empty() {
        fallback.to_string()
    } else {
        safe
    }
}

/// Return the file stem of `path` (basename without final extension);
/// falls back to the raw input when no stem is recoverable.
#[must_use]
pub fn file_stem_display_name(path: &str) -> String {
    big_media_engines::url::media_path(path)
        .file_stem()
        .map_or_else(
            || path.to_string(),
            |name| name.to_string_lossy().to_string(),
        )
}

/// The name of the file or folder at `path` for people to read; a path
/// without one, such as `/`, whole.
#[must_use]
pub fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Return the basename of `path` for use as a folder label; falls back
/// to the raw input for roots like `"/"`.
#[must_use]
pub fn folder_display_name(path: &str) -> String {
    big_media_engines::url::media_path(path)
        .file_name()
        .map_or_else(
            || path.to_string(),
            |name| name.to_string_lossy().to_string(),
        )
}

/// Rewrite a path inside the home folder to a `~`-abbreviated display form.
#[must_use]
pub fn abbreviate_home(path: &str) -> String {
    let Some(home) = big_os_kit::settings::home_dir() else {
        return path.to_string();
    };
    let path = big_media_engines::url::media_path(path);
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// The removable drives mounted for this user now, by path.
#[must_use]
pub fn mounted_drives() -> Vec<PathBuf> {
    let Some(user) = std::env::var_os("USER") else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(Path::new("/run/media").join(user)) else {
        return Vec::new();
    };
    let mut drives: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    drives.sort_unstable();
    drives
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(miri))]
    #[test]
    fn abbreviate_home_rewrites_prefix() {
        let home = big_os_kit::settings::home_dir().expect("an absolute home folder");
        let input = home.join("Music/Albums");
        assert_eq!(
            abbreviate_home(&input.to_string_lossy()),
            "~/Music/Albums".to_string()
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn abbreviate_home_keeps_external_path() {
        assert_eq!(
            abbreviate_home("/mnt/media/lib"),
            "/mnt/media/lib".to_string()
        );
        let home = big_os_kit::settings::home_dir().expect("an absolute home folder");
        let sibling = format!("{}2/Music", home.display());
        assert_eq!(abbreviate_home(&sibling), sibling);
    }

    #[test]
    fn unicode_stem_keeps_letters() {
        assert_eq!(
            sanitize_filename_stem_preserve_unicode("Rádio Brasil", "radio"),
            "Rádio_Brasil"
        );
        assert_eq!(
            sanitize_filename_stem_preserve_unicode("Rock & Roll!", "radio"),
            "Rock___Roll_"
        );
        assert_eq!(
            sanitize_filename_stem_preserve_unicode("  Radio  ", "radio"),
            "Radio"
        );
        assert_eq!(
            sanitize_filename_stem_preserve_unicode("", "radio"),
            "radio"
        );
    }

    #[test]
    fn unicode_stem_is_one_short_component() {
        // 200 bytes hold 66 three-byte characters.
        assert_eq!(
            sanitize_filename_stem_preserve_unicode(&"東".repeat(100), "radio"),
            "東".repeat(66)
        );
        let pool = [
            'a', 'É', '東', '🎵', '.', '/', '\0', ' ', '-', '_', '\u{301}',
        ];
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % 1024).unwrap()
        };
        for _ in 0..5000 {
            let length = next() % 400;
            let input: String = (0..length).map(|_| pool[next() % pool.len()]).collect();
            let stem = sanitize_filename_stem_preserve_unicode(&input, "radio");
            assert!(
                !stem.is_empty()
                    && stem != "."
                    && stem != ".."
                    && !stem.contains(['/', '\0'])
                    && stem.len() <= 200,
                "{input:?} gave {stem:?}"
            );
        }
    }

    #[test]
    fn stem_name_strips_path_and_extension() {
        assert_eq!(file_stem_display_name("/home/user/video.mp4"), "video");
        assert_eq!(file_stem_display_name("video.mp4"), "video");
        assert_eq!(file_stem_display_name("/home/user/folder"), "folder");
    }

    #[test]
    fn folder_name_falls_back_to_path() {
        assert_eq!(folder_display_name("/home/user/Videos"), "Videos");
        assert_eq!(folder_display_name("/"), "/");
        assert_eq!(folder_display_name("myfolder"), "myfolder");
    }
}
