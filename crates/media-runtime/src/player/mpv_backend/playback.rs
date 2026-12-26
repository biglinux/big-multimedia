//! Playback control: load, play, pause, seek, playlist, chapters, stream record.

use std::ffi::CString;
use std::sync::atomic::Ordering;

use log::error;

use super::MpvBackend;
use super::types::{AudioCacheProfile, TargetSource};

/// Fallback audio policy only. Panels with known intent override this heuristic.
#[must_use]
pub(super) fn profile_for_uri(target: &str) -> Option<AudioCacheProfile> {
    if !big_media_engines::url::is_stream_uri(target) {
        return None;
    }
    let extension =
        big_media_components::media::files::extension(big_media_engines::url::uri_path(target));
    Some(
        if extension
            .is_some_and(|ext| ["mp3", "m4a", "ogg", "opus", "flac"].contains(&ext.as_str()))
        {
            AudioCacheProfile::Podcast
        } else {
            AudioCacheProfile::Radio
        },
    )
}

/// Whether mpv may open `target` named by `source`; a refusal is logged.
pub(super) fn admits(source: TargetSource, target: &str) -> bool {
    let TargetSource::List(origin) = source else {
        return true;
    };
    let admitted = big_media_engines::url::is_list_target(target, origin);
    if !admitted {
        log::warn!(
            "Refused a list entry: {}",
            big_media_engines::url::MediaLogTarget(target)
        );
    }
    admitted
}

impl MpvBackend {
    pub(super) fn queue_command<A: AsRef<std::ffi::OsStr>>(
        &self,
        command: &str,
        arguments: &[A],
    ) -> Result<(), super::MpvError> {
        use std::os::unix::ffi::OsStrExt as _;
        let mut strings = Vec::with_capacity(arguments.len() + 1);
        strings.push(CString::new(command)?);
        for arg in arguments {
            strings.push(CString::new(arg.as_ref().as_bytes())?);
        }
        let mut args: Vec<*const std::os::raw::c_char> =
            strings.iter().map(|s| s.as_ptr()).collect();
        args.push(std::ptr::null());
        // SAFETY: `args` is null-terminated and its strings outlive the call,
        // which copies them; the handle is live while `self` exists.
        let status =
            unsafe { mpv_sys::mpv_command_async(self.raw_mpv_handle, 0, args.as_mut_ptr()) };
        if status < 0 {
            Err(super::MpvError::Raw(status))
        } else {
            Ok(())
        }
    }
    /// Per-file pause is supplied before load, never Play immediately followed by Pause.
    pub fn load_audio_paused(
        &self,
        path: &str,
        source: TargetSource,
        profile: AudioCacheProfile,
        paused: bool,
    ) {
        if !admits(source, path) {
            return;
        }
        if self.audio_only {
            self.set_audio_cache_profile(profile);
        }
        self.load_replacing(
            path,
            Some(if paused { "pause=yes" } else { "pause=no" }),
            profile == AudioCacheProfile::Podcast,
        );
    }

    pub fn load_file_with_audio_profile(
        &self,
        path: &str,
        source: TargetSource,
        profile: AudioCacheProfile,
    ) {
        if !admits(source, path) {
            return;
        }
        if self.audio_only {
            self.set_audio_cache_profile(profile);
        }
        self.load_replacing(path, None, profile == AudioCacheProfile::Podcast);
    }

    pub fn load_file(&self, path: &str, source: TargetSource) {
        if !admits(source, path) {
            return;
        }
        let profile = profile_for_uri(path).unwrap_or(AudioCacheProfile::Music);
        if self.audio_only {
            self.set_audio_cache_profile(profile);
        }
        self.load_replacing(
            path,
            None,
            !self.audio_only || profile == AudioCacheProfile::Podcast,
        );
    }

    /// Queue `path` in place of the playlist, with mpv's per-file `options`.
    /// `short_file_resumes` tells an episode or a video from a song.
    fn load_replacing(&self, path: &str, options: Option<&str>, short_file_resumes: bool) {
        self.cancel_mix();
        // With resume on, `loadfile replace` saves the position of the file it
        // replaces. Commands run in order, so the delete follows that save.
        let forgotten = self.with_mpv(|mpv| {
            let replaced_resumes = self
                .short_file_resumes
                .swap(short_file_resumes, Ordering::Relaxed);
            super::backend::forgets_position(mpv, replaced_resumes)
                .then(|| mpv.get_property::<std::ffi::OsString>("path").ok())
                .flatten()
        });
        self.loading.store(true, Ordering::Relaxed);
        let queued = match options {
            Some(options) => self.queue_command("loadfile", &[path, "replace", "-1", options]),
            None => self.queue_command("loadfile", &[path, "replace"]),
        };
        if let Err(error) = queued {
            self.loading.store(false, Ordering::Relaxed);
            error!(
                "Failed to load {}: {error}",
                big_media_engines::url::MediaLogTarget(path)
            );
            return;
        }
        if let Some(forgotten) = forgotten
            && let Err(error) = self.queue_command("delete-watch-later-config", &[&forgotten])
        {
            error!("Failed to forget a file's position: {error}");
        }
    }

    /// Load an IPTV channel in place of the playlist, shown as `title`, where
    /// the URL ends in `560.m3u8`. One whose URL `holds_login` is never tried
    /// as a web page: yt-dlp would get the login on its command line, which
    /// other programs can read. The next file has neither option.
    pub fn load_channel(&self, path: &str, source: TargetSource, title: &str, holds_login: bool) {
        if !admits(source, path) {
            return;
        }
        let mut options = Vec::new();
        if !title.is_empty() {
            // `%N%` takes the next N bytes as they are: a comma or `=` in the
            // name stays in it.
            options.push(format!("force-media-title=%{}%{title}", title.len()));
        }
        if holds_login {
            options.push("ytdl=no".into());
        }
        let options = options.join(",");
        self.load_replacing(
            path,
            (!options.is_empty()).then_some(options.as_str()),
            true,
        );
    }

    pub fn load_file_append(&self, path: &str, source: TargetSource) {
        if !admits(source, path) {
            return;
        }
        if let Err(e) = self.queue_command("loadfile", &[path, "append-play"]) {
            error!(
                "Failed to append {}: {e}",
                big_media_engines::url::MediaLogTarget(path)
            );
        }
    }

    /// Append `paths` in order, after whatever the playlist holds when mpv
    /// gets to them.
    pub fn load_files_append(&self, paths: &[String], source: TargetSource) {
        self.load_files_at(paths, source, None);
    }

    /// Insert `paths` in order at playlist `index`, or append them with
    /// `None`, with as few commands as mpv's plaintext playlist allows. Every
    /// async command holds a reply slot in mpv's bounded client event queue
    /// until the event thread drains it, so one `loadfile` per entry
    /// overflows it on a large folder, and a synchronous one blocks the GTK
    /// loop while mpv opens the first file.
    ///
    /// mpv runs `loadlist` on a thread of its own, so commands queued after
    /// it may run before the entries are in: callers must not address the
    /// new entries by index right away. Where they land does not depend on
    /// that timing. The parser splits lines and strips blanks at both ends,
    /// so a list holding such a path goes one `loadfile` at a time, which mpv
    /// runs in order.
    pub fn load_files_at(&self, paths: &[String], source: TargetSource, index: Option<usize>) {
        let paths: Vec<String> = paths
            .iter()
            .filter(|path| admits(source, path))
            .cloned()
            .collect();
        if paths.is_empty() {
            return;
        }
        let at = index.map(|index| index.to_string());
        let flags: &[&str] = match &at {
            Some(at) => &["insert-at", at],
            None => &["append-play"],
        };
        if paths.iter().any(|path| !fits_plaintext_playlist(path)) {
            for (offset, path) in paths.iter().enumerate() {
                let at = index.map(|index| (index + offset).to_string());
                let flags: &[&str] = match &at {
                    Some(at) => &["insert-at", at],
                    None => &["append-play"],
                };
                if let Err(e) = self.queue_command("loadfile", &[&[path.as_str()], flags].concat())
                {
                    error!(
                        "Failed to queue {}: {e}",
                        big_media_engines::url::MediaLogTarget(path)
                    );
                }
            }
            return;
        }
        let url = format!("memory://{}\n", paths.join("\n"));
        if let Err(e) = self.queue_command("loadlist", &[&[url.as_str()], flags].concat()) {
            error!("Failed to queue a playlist: {e}");
        }
    }

    pub fn play(&self) {
        let _ = self.queue_command("set", &["pause", "no"]);
    }
    pub fn pause(&self) {
        let _ = self.queue_command("set", &["pause", "yes"]);
    }
    pub fn toggle_pause(&self) {
        let _ = self.queue_command("cycle", &["pause"]);
    }
    pub fn stop(&self) {
        self.cancel_mix();
        let _ = self.queue_command::<&str>("stop", &[]);
    }
    pub fn seek(&self, seconds: f64) {
        if seconds.is_finite() {
            self.leave_mix();
            let _ = self.queue_command("seek", &[&seconds.to_string(), "relative"]);
        }
    }
    pub fn seek_absolute(&self, seconds: f64) {
        self.seek_absolute_async(seconds);
    }
    pub fn seek_absolute_async(&self, seconds: f64) {
        if seconds.is_finite() && seconds >= 0.0 {
            self.leave_mix();
            let _ = self.queue_command("seek", &[&seconds.to_string(), "absolute"]);
        }
    }

    /// Queue a PNG screenshot into private staging. Call off the GTK thread:
    /// staging setup performs filesystem I/O. The backend retains resources
    /// through cancellation until a terminal receipt or native termination.
    ///
    /// # Errors
    ///
    /// The target folder cannot take the file, the window closed, as many
    /// screenshots as the backend holds are pending, or mpv refuses the command.
    pub fn screenshot_to_file_async(
        &self,
        target: &std::path::Path,
        alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<u64, super::ScreenshotRequestError> {
        use super::ScreenshotRequestError;
        let stage = big_media_data::staging::StagedFile::new(target)
            .map_err(ScreenshotRequestError::Folder)?;
        let path = stage
            .path()
            .to_str()
            .and_then(|path| CString::new(path).ok())
            .ok_or_else(|| {
                ScreenshotRequestError::Folder(std::io::Error::other(
                    "the folder name is not valid UTF-8",
                ))
            })?;
        let mut args = [
            c"screenshot-to-file".as_ptr(),
            path.as_ptr(),
            c"video".as_ptr(),
            std::ptr::null(),
        ];
        let id = self
            .screenshots
            .register(stage, target.to_path_buf(), alive)?;
        // SAFETY: as in `queue_command`; the registry owns the staging file
        // until mpv's reply for `id`.
        let status =
            unsafe { mpv_sys::mpv_command_async(self.raw_mpv_handle, id, args.as_mut_ptr()) };
        if status < 0 {
            self.screenshots.rejected(id);
            Err(ScreenshotRequestError::Rejected(
                super::MpvError::Raw(status).to_string(),
            ))
        } else {
            // Paused, the loop sleeps without looking at the request's deadline.
            self.wake_event_loop();
            Ok(id)
        }
    }

    pub fn playlist_next(&self) {
        self.with_mpv(|m| {
            let _ = m.command("playlist-next", &["force"]);
        });
    }

    pub fn playlist_prev(&self) {
        self.with_mpv(|m| {
            let _ = m.command("playlist-prev", &["force"]);
        });
    }

    /// Queued like the loads: set synchronously, it could run before mpv has
    /// taken the appended entries and land on the wrong one.
    pub fn playlist_play_index(&self, index: i64) {
        if let Err(error) = self.queue_command("playlist-play-index", &[&index.to_string()]) {
            error!("Failed to play playlist entry {index}: {error}");
        }
    }

    /// Move the entry at `from` to just before `to` (mpv's own meaning: `to`
    /// past the end appends). Queued like the loads, so a move right after an
    /// append sees the appended entry.
    pub fn playlist_move(&self, from: i64, to: i64) {
        if let Err(error) =
            self.queue_command("playlist-move", &[&from.to_string(), &to.to_string()])
        {
            error!("Failed to move playlist entry {from} to {to}: {error}");
        }
    }

    pub fn playlist_clear(&self) {
        self.with_mpv(|m| {
            let _ = m.command("playlist-clear", &[]);
        });
    }

    /// Put `path` at playlist `index`, without opening it. Synchronous, so
    /// the entry is in place on return.
    pub fn playlist_insert_at(&self, path: &str, index: i64) {
        self.with_mpv(|m| {
            let _ = m.command("loadfile", &[path, "insert-at", &index.to_string()]);
        });
    }

    pub fn playlist_remove(&self, index: i64) {
        self.with_mpv(|m| {
            let _ = m.command("playlist-remove", &[&index.to_string()]);
        });
    }

    /// Shuffle the playlist, or restore the order it was loaded in. The playing
    /// entry keeps playing and moves to the front: mpv shuffles it too, and
    /// Next only reaches what sits after it.
    pub fn playlist_shuffle(&self, shuffle: bool) {
        self.with_mpv(|m| {
            if !shuffle {
                let _ = m.command("playlist-unshuffle", &[]);
                return;
            }
            let _ = m.command("playlist-shuffle", &[]);
            if let Ok(current) = m.get_property::<i64>("playlist-pos")
                && current > 0
            {
                let _ = m.command("playlist-move", &[&current.to_string(), "0"]);
            }
        });
    }

    /// Playlist entries in mpv's current (possibly shuffled) order; one mpv
    /// cannot name is empty, so positions stay mpv's.
    pub fn get_playlist_paths(&self) -> Vec<String> {
        self.with_mpv(|m| {
            let count = m.get_property::<i64>("playlist-count").unwrap_or(0);
            (0..count)
                .map(|index| {
                    super::backend::file_name(m, &format!("playlist/{index}/filename"))
                        .unwrap_or_default()
                })
                .collect()
        })
    }

    /// The file of one playlist entry, in mpv's current order: one property
    /// read where [`Self::get_playlist_paths`] reads them all.
    pub fn get_playlist_entry(&self, index: usize) -> Option<String> {
        self.with_mpv(|m| super::backend::file_name(m, &format!("playlist/{index}/filename")))
    }

    pub fn get_playlist_pos(&self) -> i64 {
        self.with_mpv(|m| m.get_property::<i64>("playlist-pos").unwrap_or(-1))
    }

    pub fn get_playlist_count(&self) -> i64 {
        self.with_mpv(|m| m.get_property::<i64>("playlist-count").unwrap_or(0))
    }

    /// `(dwidth, dheight)`, which accounts for SAR/DAR. `None` when no video.
    pub fn get_video_dimensions(&self) -> Option<(i64, i64)> {
        self.with_mpv(|m| {
            let w = m.get_property::<i64>("dwidth").ok()?;
            let h = m.get_property::<i64>("dheight").ok()?;
            if w > 0 && h > 0 { Some((w, h)) } else { None }
        })
    }

    pub fn frame_step(&self) {
        self.with_mpv(|m| {
            let _ = m.command("frame-step", &[]);
        });
    }

    pub fn frame_back_step(&self) {
        self.with_mpv(|m| {
            let _ = m.command("frame-back-step", &[]);
        });
    }

    pub fn set_stream_record(&self, path: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("stream-record", path.to_string());
        });
    }

    pub fn set_chapter(&self, idx: i64) {
        self.leave_mix();
        self.with_mpv(|m| {
            m.set_property_logged("chapter", idx);
        });
    }

    /// Where `dvd://` (or `bd://` when `bluray`) reads from: a drive, an
    /// ISO or a folder.
    pub fn set_disc_device(&self, bluray: bool, device: &str) {
        let property = if bluray {
            "bluray-device"
        } else {
            "dvd-device"
        };
        self.with_mpv(|m| {
            m.set_property_logged(property, device.to_string());
        });
    }

    /// Go back to where the last seek started.
    pub fn revert_seek(&self) {
        let _ = self.queue_command::<&str>("revert-seek", &[]);
    }

    /// Seek to the start of the next (`1`) or previous (`-1`) subtitle line.
    pub fn sub_seek(&self, lines: i64) {
        let _ = self.queue_command("sub-seek", &[&lines.to_string()]);
    }

    /// Step `property` to its next value, wrapping (`sub`, `edition`, …).
    pub fn cycle(&self, property: &str) {
        let _ = self.queue_command("cycle", &[property]);
    }
}

/// Whether mpv's plaintext playlist parser reads `path` back unchanged.
fn fits_plaintext_playlist(path: &str) -> bool {
    !(path.contains('\n')
        || path.starts_with(char::is_whitespace)
        || path.ends_with(char::is_whitespace))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plaintext_playlist_keeps_ordinary_paths_only() {
        assert!(fits_plaintext_playlist("/videos/a b.mkv"));
        assert!(!fits_plaintext_playlist("/videos/a\nb.mkv"));
        assert!(!fits_plaintext_playlist("/videos/a.mkv\r"));
        assert!(!fits_plaintext_playlist(" leading.mkv"));
        assert!(!fits_plaintext_playlist("/videos/trailing.mkv "));
        assert!(!fits_plaintext_playlist("/videos/tab.mkv\t"));
        assert!(fits_plaintext_playlist("/videos/#hash.mkv"));
    }

    #[test]
    fn local_path_no_profile_override() {
        assert!(profile_for_uri("/home/me/track.mp3").is_none());
        assert!(profile_for_uri("file:///home/me/track.mp3").is_none());
    }

    #[test]
    fn http_to_mp3_is_podcast() {
        assert_eq!(
            profile_for_uri("https://feed.example.com/ep042.mp3"),
            Some(AudioCacheProfile::Podcast)
        );
    }

    #[test]
    fn http_to_pls_is_radio() {
        assert_eq!(
            profile_for_uri("http://stream.example.com/live.pls"),
            Some(AudioCacheProfile::Radio)
        );
    }

    #[test]
    fn https_stream_without_audio_ext_is_radio() {
        assert_eq!(
            profile_for_uri("https://icecast.example.com/main"),
            Some(AudioCacheProfile::Radio)
        );
    }

    #[test]
    fn case_insensitive_scheme_match() {
        assert_eq!(
            profile_for_uri("HTTPS://Feed.example.COM/EP042.MP3"),
            Some(AudioCacheProfile::Podcast)
        );
    }
}
