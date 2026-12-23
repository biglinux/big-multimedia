// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Playlist ordering helpers.
//!
//! Pure functions that sort playlists and apply permutations to them.

use std::cmp::Ordering;

use crate::text::without_accents;

/// Compare names the way people read them: ignoring case and accents, and with
/// runs of digits compared as numbers, so "Episode 2" comes before "Episode 10".
/// Names equal that way fall back to a plain comparison, so the order is
/// total.
#[must_use]
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (a_rest, b_rest) = where_they_part(a, b);
    // Most names differ before their first accent, and taking accents out
    // copies both.
    cmp_until(a_rest, b_rest, |character| !character.is_ascii())
        .or_else(|| {
            cmp_until(&without_accents(a_rest), &without_accents(b_rest), |_| {
                false
            })
        })
        .unwrap_or(Ordering::Equal)
        .then_with(|| a.cmp(b))
}

/// The ends of `a` and `b` that decide their order. They start at the last
/// ASCII character both share that is no digit, so neither a number nor a
/// letter with a combining accent is cut.
fn where_they_part<'a>(a: &'a str, b: &'a str) -> (&'a str, &'a str) {
    let same = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    let shared = &a[..a.floor_char_boundary(same)];
    let from = shared
        .rfind(|character: char| character.is_ascii() && !character.is_ascii_digit())
        .unwrap_or(0);
    (&a[from..], &b[from..])
}

/// How two names without accents compare, or `None` when neither comes first
/// before a character `stops` at.
fn cmp_until(a: &str, b: &str, stops: fn(char) -> bool) -> Option<Ordering> {
    let (mut left, mut right) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (Some(x), _) if stops(x) => return None,
            (_, Some(y)) if stops(y) => return None,
            (None, None) => return Some(Ordering::Equal),
            (None, Some(_)) => return Some(Ordering::Less),
            (Some(_), None) => return Some(Ordering::Greater),
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(digit) = chars.next_if(char::is_ascii_digit) {
                        digits.push(digit);
                    }
                    digits
                };
                let (x, y) = (take(&mut left), take(&mut right));
                // The number may go on after an accent.
                if left.peek().copied().is_some_and(stops)
                    || right.peek().copied().is_some_and(stops)
                {
                    return None;
                }
                let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                let order = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
                if order != Ordering::Equal {
                    return Some(order);
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return Some(order);
                }
                left.next();
                right.next();
            }
        }
    }
}

/// [`natural_cmp`] folder by folder over the files `a` and `b` name
/// ([`big_media_engines::url::media_path`]), so the files of a folder stay
/// together ahead of a sibling folder whose name merely sorts between them.
#[must_use]
pub fn natural_path_cmp(a: &str, b: &str) -> Ordering {
    let (a_path, b_path) = (
        big_media_engines::url::media_path(a),
        big_media_engines::url::media_path(b),
    );
    let (a_name, b_name) = (a_path.to_string_lossy(), b_path.to_string_lossy());
    let mut left = a_name.split('/');
    let mut right = b_name.split('/');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let order = natural_cmp(x, y);
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

/// Sort `paths` in place by `sort_by` key and optional descending order.
///
/// Recognized keys are `"date"` (filesystem modified time), `"size"`
/// (filesystem length in bytes), and anything else, which falls back to a
/// [`natural_cmp`] sort on the file stem, each folder's files together. An
/// entry the filesystem cannot answer for sorts as `UNIX_EPOCH` or `0`.
pub fn sort_paths(paths: &mut [String], sort_key: &str, descending: bool) {
    match sort_key {
        "date" => sort_paths_by_metadata_key(paths, descending, |path| {
            std::fs::metadata(big_media_engines::url::media_path(path))
                .and_then(|metadata| metadata.modified())
                .unwrap_or(std::time::UNIX_EPOCH)
        }),
        "size" => sort_paths_by_metadata_key(paths, descending, |path| {
            std::fs::metadata(big_media_engines::url::media_path(path))
                .map_or(0, |metadata| metadata.len())
        }),
        _ => {
            paths.sort_by(|a, b| {
                natural_path_cmp(folder(a), folder(b))
                    .then_with(|| natural_cmp(&display_stem(a), &display_stem(b)))
            });
            if descending {
                paths.reverse();
            }
        }
    }
}

/// Apply `permutation` to `playlist_entries` in place using a cycle-following swap.
///
/// `permutation[i]` is the *source* index of the element that should end up
/// at position `i`.
///
/// # Panics
///
/// `permutation` is shorter than `playlist_entries`, or one of its first
/// `playlist_entries.len()` indices is outside it.
pub fn apply_permutation(playlist_entries: &mut [String], permutation: &[usize]) {
    assert!(
        permutation.len() >= playlist_entries.len(),
        "permutation must provide one source index for each playlist entry"
    );

    let original_playlist_entries = playlist_entries.to_vec();
    for (target_index, source_index) in permutation
        .iter()
        .take(playlist_entries.len())
        .copied()
        .enumerate()
    {
        playlist_entries[target_index].clone_from(&original_playlist_entries[source_index]);
    }
}

/// The folder part of `path`, a path or a URI.
fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn sort_paths_by_metadata_key<T: Ord>(
    paths: &mut [String],
    descending: bool,
    metadata_key_for_path: impl Fn(&str) -> T,
) {
    let mut indexed: Vec<(usize, T)> = paths
        .iter()
        .enumerate()
        .map(|(source_index, path)| (source_index, metadata_key_for_path(path)))
        .collect();
    indexed.sort_by(|left, right| left.1.cmp(&right.1));
    if descending {
        indexed.reverse();
    }
    apply_permutation(
        paths,
        &indexed.iter().map(|(idx, _)| *idx).collect::<Vec<_>>(),
    );
}

fn display_stem(path: &str) -> String {
    big_media_engines::url::media_path(path)
        .file_stem()
        .map_or_else(
            || path.to_string(),
            |name| name.to_string_lossy().to_string(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accented_names_stay_with_their_letter() {
        let mut names = ["Zona", "Água", "Azul", "ébano", "Fim", "agua"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["agua", "Água", "Azul", "ébano", "Fim", "Zona"]);
    }

    #[test]
    fn natural_order_reads_numbers_as_numbers() {
        let mut names = vec![
            "Episode 10.mkv",
            "episode 2.mkv",
            "Episode 1.mkv",
            "10.mp3",
            "2.mp3",
            "02.mp3",
            "1.mp3",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            [
                "1.mp3",
                "02.mp3",
                "2.mp3",
                "10.mp3",
                "Episode 1.mkv",
                "episode 2.mkv",
                "Episode 10.mkv"
            ]
        );
    }

    /// Sorting checks the laws on its own, as `sort_by` panics on some
    /// inconsistent comparators; the pairwise pass catches the rest.
    #[test]
    fn natural_order_is_total() {
        let pool = [
            '0', '1', '9', 'a', 'A', 'b', ' ', '.', '/', ':', 'İ', 'ß', 'é', '\u{301}',
        ];
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % 1024).unwrap()
        };
        for _ in 0..20 {
            let mut names: Vec<String> = (0..300)
                .map(|_| (0..next() % 7).map(|_| pool[next() % pool.len()]).collect())
                .collect();
            names.sort_by(|a, b| natural_cmp(a, b));
            for (index, a) in names.iter().enumerate() {
                for b in &names[index..] {
                    let order = natural_cmp(a, b);
                    assert!(!order.is_gt(), "{a:?} sorted before {b:?}");
                    let whole = cmp_until(&without_accents(a), &without_accents(b), |_| false);
                    assert_eq!(order, whole.unwrap().then_with(|| a.cmp(b)), "{a:?}, {b:?}");
                    assert_eq!(natural_cmp(b, a), order.reverse(), "{a:?} vs {b:?}");
                    assert_eq!(order.is_eq(), a == b, "{a:?} vs {b:?}");
                }
            }
        }
    }

    #[test]
    fn natural_path_order_keeps_a_folder_together() {
        let mut paths = vec!["/m/a b/x.mkv", "/m/a/y.mkv", "/m/a/x.mkv", "/m/a2/x.mkv"];
        paths.sort_by(|a, b| natural_path_cmp(a, b));
        assert_eq!(
            paths,
            ["/m/a/x.mkv", "/m/a/y.mkv", "/m/a b/x.mkv", "/m/a2/x.mkv"]
        );
        // A name that is not UTF-8 travels as a URI and sorts by the file it names.
        let mut paths = vec!["/m/track 2.wav", "file:///m/track%201%FF.wav"];
        paths.sort_by(|a, b| natural_path_cmp(a, b));
        assert_eq!(paths, ["file:///m/track%201%FF.wav", "/m/track 2.wav"]);
    }

    #[test]
    fn name_sort_is_natural() {
        let mut paths = vec!["/v/Ep 10.mkv".to_string(), "/v/Ep 9.mkv".to_string()];
        sort_paths(&mut paths, "name", false);
        assert_eq!(paths, ["/v/Ep 9.mkv", "/v/Ep 10.mkv"]);
    }
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime};

    static TEST_DIRECTORY_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn create(test_name: &str) -> Self {
            let directory_index = TEST_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "big_media_components_playlist_order_{test_name}_{}_{}",
                std::process::id(),
                directory_index
            ));
            std::fs::create_dir_all(&path).expect("test temp directory must be created");
            Self { path }
        }

        fn file_with_contents(&self, name: &str, contents: &[u8]) -> String {
            let path = self.path.join(name);
            std::fs::write(&path, contents).expect("test file must be written");
            path_string(&path)
        }

        fn file_with_modified_time(
            &self,
            name: &str,
            contents: &[u8],
            modified_seconds: u64,
        ) -> String {
            let path = self.path.join(name);
            std::fs::write(&path, contents).expect("test file must be written");
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .expect("test file must reopen for modified time");
            file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(modified_seconds))
                .expect("test file modified time must be set");
            path_string(&path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            if self.path.starts_with(std::env::temp_dir()) {
                let _ = std::fs::remove_dir_all(&self.path);
            }
        }
    }

    fn path_string(path: &Path) -> String {
        path.to_string_lossy().to_string()
    }

    #[test]
    fn sort_paths_by_name_uses_file_stem() {
        let mut paths = vec![
            "/videos/charlie.mp4".into(),
            "/videos/alice.mp4".into(),
            "/videos/bob.mp4".into(),
        ];
        sort_paths(&mut paths, "name", false);
        assert_eq!(
            paths,
            vec![
                "/videos/alice.mp4",
                "/videos/bob.mp4",
                "/videos/charlie.mp4"
            ]
        );
    }

    #[test]
    fn name_sort_keeps_each_folder_together() {
        let mut paths = [
            "/show/Season 2/01.mkv",
            "/show/Season 10/01.mkv",
            "/show/Season 1/02 b.mkv",
            "/show/Season 1/02.mkv",
            "/show/Season 1/01.mkv",
            "/show/trailer.mkv",
        ]
        .map(String::from);
        sort_paths(&mut paths, "name", false);
        assert_eq!(
            paths,
            [
                "/show/trailer.mkv",
                "/show/Season 1/01.mkv",
                "/show/Season 1/02.mkv",
                "/show/Season 1/02 b.mkv",
                "/show/Season 2/01.mkv",
                "/show/Season 10/01.mkv",
            ]
        );
    }

    #[test]
    fn sort_paths_by_name_supports_descending_order() {
        let mut paths = vec![
            "/videos/alice.mp4".into(),
            "/videos/charlie.mp4".into(),
            "/videos/bob.mp4".into(),
        ];
        sort_paths(&mut paths, "name", true);
        assert_eq!(
            paths,
            vec![
                "/videos/charlie.mp4",
                "/videos/bob.mp4",
                "/videos/alice.mp4"
            ]
        );
    }

    #[test]
    fn sort_paths_by_size_uses_filesystem_lengths() {
        let directory = TestDirectory::create("size");
        let small = directory.file_with_contents("small.mp4", b"1");
        let large = directory.file_with_contents("large.mp4", b"12345");
        let medium = directory.file_with_contents("medium.mp4", b"123");
        let mut paths = vec![large.clone(), small.clone(), medium.clone()];

        sort_paths(&mut paths, "size", false);
        assert_eq!(paths, vec![small.clone(), medium.clone(), large.clone()]);

        sort_paths(&mut paths, "size", true);
        assert_eq!(paths, vec![large, medium, small]);
    }

    // Setting filesystem mtimes calls futimens on Linux, which Miri cannot execute.
    // Normal tests still cover the real metadata path; Miri covers ordering logic above.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn date_sort_uses_modified_time() {
        let directory = TestDirectory::create("date");
        let older = directory.file_with_modified_time("older.mp4", b"older", 10);
        let newer = directory.file_with_modified_time("newer.mp4", b"newer", 30);
        let middle = directory.file_with_modified_time("middle.mp4", b"middle", 20);
        let mut paths = vec![newer.clone(), older.clone(), middle.clone()];

        sort_paths(&mut paths, "date", false);
        assert_eq!(paths, vec![older.clone(), middle.clone(), newer.clone()]);

        sort_paths(&mut paths, "date", true);
        assert_eq!(paths, vec![newer, middle, older]);
    }

    #[test]
    fn apply_permutation_reorders_in_place() {
        let mut playlist_entries = vec!["a".into(), "b".into(), "c".into()];
        apply_permutation(&mut playlist_entries, &[2, 1, 0]);
        assert_eq!(playlist_entries, vec!["c", "b", "a"]);
    }

    #[test]
    #[should_panic(expected = "permutation must provide one source index")]
    fn apply_permutation_rejects_missing_source_indices() {
        let mut playlist_entries = vec!["a".into(), "b".into(), "c".into()];
        apply_permutation(&mut playlist_entries, &[0, 1]);
    }
}
