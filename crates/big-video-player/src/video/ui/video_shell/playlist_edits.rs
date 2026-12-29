//! What the playlist panel does to the list that plays: going to a file, adding,
//! moving, renaming and removing files.

use big_media_runtime::player::mpv_backend::TargetSource;

use super::opened_list::is_remote_uri;
use super::*;

impl VideoShell {
    /// Drive mpv from a folder-browser-sidebar intent.
    pub(super) fn on_playlist(
        &mut self,
        out: VideoBrowserSidebarOutput,
        sender: &ComponentSender<VideoShell>,
    ) {
        match out {
            VideoBrowserSidebarOutput::PlayFromList { paths, start } => {
                // Same list already loaded → jump in place; else reload mpv.
                if paths == self.playlist_paths {
                    if let Some(path) = paths.get(start) {
                        self.jump_to(path);
                    }
                } else {
                    self.load_playlist(&paths, start, TargetSource::Person);
                }
            }
            VideoBrowserSidebarOutput::OpenPlaylist(path) => self.open_files(&[path], sender),
            VideoBrowserSidebarOutput::Enqueue(paths) => self.enqueue_paths(&paths),
            VideoBrowserSidebarOutput::PlayNext { path, now } => self.play_next(path, now),
            VideoBrowserSidebarOutput::MoveEntry { path, to } => self.move_entry(&path, to),
            VideoBrowserSidebarOutput::ShowTab(mode) => self.show_sidebar_mode(mode),
            VideoBrowserSidebarOutput::TurnedTo(mode) => {
                self.sidebar_mode.set(mode);
                self.mark_sidebar(self.playlist_panel.shows(), mode);
            }
            VideoBrowserSidebarOutput::RemoveEntry(path) => self.remove_playlist_entry(&path),
            VideoBrowserSidebarOutput::Clear => {
                if let Some(mpv) = self.mpv.borrow().as_ref() {
                    mpv.playlist_clear();
                }
                self.playlist_paths.clear();
            }
            VideoBrowserSidebarOutput::SendToConverter(paths) => {
                super::export::add_to_converter(&paths);
            }
            VideoBrowserSidebarOutput::TrashFiles(paths) => self.trash_files(paths, sender),
            VideoBrowserSidebarOutput::Renamed(renames) => self.rename_entries(&renames),
            VideoBrowserSidebarOutput::Notify(msg) => self.notify(&msg),
            VideoBrowserSidebarOutput::SetLoopMode(mode) => self.set_loop_mode(&mode),
            VideoBrowserSidebarOutput::SetShuffle(shuffle) => self.set_shuffle(shuffle),
        }
    }

    /// Play the listed `path`, an entry of mpv's playlist too.
    fn jump_to(&mut self, path: &str) {
        self.open_generation += 1;
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        if self.stored_urls.is_renamed(path) && self.current_file().as_deref() == Some(path) {
            mpv.seek_absolute(0.0);
            mpv.play();
            return;
        }
        let played = self.stored_urls.played_url(path).to_owned();
        if let Some(index) = playlist_index_of(&mpv.get_playlist_paths(), &played) {
            self.hand_to_tv(&mpv);
            self.set_opening(is_remote_uri(&played));
            mpv.playlist_play_index(index as i64);
        }
    }

    /// Move files to the trash, drop the trashed ones from the queue, refresh
    /// the browser, and offer an Undo that restores them, all off the main thread.
    fn trash_files(&mut self, paths: Vec<String>, sender: &ComponentSender<VideoShell>) {
        let notice = self.notice.clone();
        let pl_sender = self.playlist.sender().clone();
        let shell = sender.input_sender().clone();
        big_media_components::player_chrome::spawn_blocking_result(
            move || {
                use big_media_runtime::media::playlist;
                let total = paths.len();
                let trashed: Vec<String> = paths
                    .into_iter()
                    .filter(|p| {
                        playlist::trash_file(&big_media_engines::url::media_path(p))
                            .inspect_err(|error| {
                                log::warn!(
                                    "moving {} to the trash failed: {error}",
                                    crate::video::redaction::redact_path(p)
                                );
                            })
                            .is_ok()
                    })
                    .collect();
                (trashed, total)
            },
            move |(trashed, total): (Vec<String>, usize)| {
                if trashed.is_empty() {
                    notice.show(&i18n("Could not move to trash"));
                    return;
                }
                let _ = shell.send(VideoShellInput::Trashed(trashed.clone()));
                let _ = pl_sender.send(VideoBrowserSidebarInput::RefreshFolder);
                let title = trashed_notice(trashed.len(), total);
                let restore_sender = pl_sender.clone();
                let restore_notice = notice.clone();
                notice.show_action(&title, &i18n("Undo"), move || {
                    let to_restore = trashed;
                    big_media_components::player_chrome::spawn_blocking_result(
                        move || {
                            use big_media_runtime::media::playlist;
                            let mut failed = 0_u64;
                            for path in &to_restore {
                                if let Err(error) =
                                    playlist::restore_from_trash(&big_media_engines::url::media_path(
                                        path,
                                    ))
                                {
                                    log::warn!(
                                        "restoring {} from the trash failed: {error}",
                                        crate::video::redaction::redact_path(path)
                                    );
                                    failed += 1;
                                }
                            }
                            failed
                        },
                        move |failed| {
                            let _ = restore_sender.send(VideoBrowserSidebarInput::RefreshFolder);
                            if failed > 0 {
                                restore_notice.show(
                                    &ni18n(
                                        "{} file could not be restored. Restore it from the trash.",
                                        "{} files could not be restored. Restore them from the trash.",
                                        failed,
                                    )
                                    .replace("{}", &failed.to_string()),
                                );
                            }
                        },
                    );
                });
            },
        );
    }

    /// Append paths to the mpv playlist without disrupting playback; if nothing
    /// is loaded yet, start them. Pushes the updated queue back to the sidebar.
    fn enqueue_paths(&mut self, paths: &[String]) {
        let mut seen: std::collections::HashSet<&str> =
            self.playlist_paths.iter().map(String::as_str).collect();
        let paths: Vec<String> = paths
            .iter()
            .filter(|path| seen.insert(path.as_str()))
            .cloned()
            .collect();
        let paths = paths.as_slice();
        if paths.is_empty() {
            return;
        }
        if self.holds_nothing() {
            self.load_playlist(paths, 0, TargetSource::Person);
            return;
        }
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let played: Vec<String> = paths
            .iter()
            .map(|path| self.stored_urls.played_url(path).to_owned())
            .collect();
        mpv.load_files_append(&played, TargetSource::Person);
        self.playlist_paths.extend_from_slice(paths);
        self.show_queue();
    }

    /// Hand the sidebar the playlist as it is.
    pub(super) fn show_queue(&self) {
        self.playlist.emit(VideoBrowserSidebarInput::SetQueue(
            self.playlist_paths.clone(),
        ));
    }

    /// No list and no file: a video can play on after its list was cleared.
    fn holds_nothing(&self) -> bool {
        self.playlist_paths.is_empty() && self.current_file().is_none()
    }

    /// The listing moved `path` to position `to`: follow in mpv, by the entry
    /// that now comes after it, so a shuffled mpv order is kept too.
    fn move_entry(&mut self, path: &str, to: usize) {
        let Some(from) = playlist_index_of(&self.playlist_paths, path) else {
            return;
        };
        let entry = self.playlist_paths.remove(from);
        let to = to.min(self.playlist_paths.len());
        self.playlist_paths.insert(to, entry);
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let order = mpv.get_playlist_paths();
        let Some(mpv_from) = playlist_index_of(&order, self.stored_urls.played_url(path)) else {
            return;
        };
        let before = self
            .playlist_paths
            .get(to + 1)
            .and_then(|next| playlist_index_of(&order, self.stored_urls.played_url(next)))
            .unwrap_or(order.len());
        mpv.playlist_move(mpv_from as i64, before as i64);
    }

    /// Dropped on the playlist: the videos among `paths` join its end.
    pub(super) fn enqueue_files(&mut self, paths: &[String]) {
        let media: Vec<String> = paths
            .iter()
            .filter(|path| big_media_runtime::media::playlist::is_media_file(path))
            .cloned()
            .collect();
        self.enqueue_paths(&media);
    }

    /// Put `path` right after the playing entry, in mpv and in the listing,
    /// moving it there if it is in the list already, and start it when `now`.
    /// The rest of the list stays as it was.
    fn play_next(&mut self, path: String, now: bool) {
        if self.holds_nothing() {
            self.load_playlist(std::slice::from_ref(&path), 0, TargetSource::Person);
        } else {
            let Some(mpv) = self.mpv.borrow().clone() else {
                return;
            };
            let order = mpv.get_playlist_paths();
            let current = mpv.get_playlist_pos().max(0);
            let played = self.stored_urls.played_url(&path);
            let from = if let Some(index) = playlist_index_of(&order, played) {
                index as i64
            } else {
                mpv.load_file_append(played, TargetSource::Person);
                order.len() as i64
            };
            // mpv inserts before `to`: that is right after the playing one.
            if from != current {
                mpv.playlist_move(from, current + 1);
            }
            // Moved up from before the playing one, the playing one slid up.
            if now {
                self.open_generation += 1;
                let target = if from <= current {
                    current
                } else {
                    current + 1
                };
                self.hand_to_tv(&mpv);
                mpv.playlist_play_index(target);
            }
            // The listing: out of where it was, in after the playing one. The
            // playing one itself stays put, as in mpv.
            if from != current {
                let playing = order.get(current as usize).cloned();
                self.playlist_paths.retain(|entry| *entry != path);
                let at = playing
                    .and_then(|playing| {
                        playlist_index_of(
                            &self.playlist_paths,
                            self.stored_urls.stored_url(&playing),
                        )
                    })
                    .map_or(self.playlist_paths.len(), |index| index + 1);
                self.playlist_paths.insert(at, path);
            }
        }
        self.show_queue();
    }

    /// Files moved to the trash: out of mpv's playlist and the sidebar's
    /// queue, which, unlike a removal from the sidebar, still lists them.
    pub(super) fn remove_trashed(&mut self, paths: &[String]) {
        for path in paths {
            self.remove_playlist_entry(path);
        }
        self.show_queue();
    }

    /// Files renamed or moved on disk: the queue follows them. mpv keeps the
    /// entry it has open playing, the file stays readable under its old
    /// name until closed, and [`Self::settle_renamed_entries`] swaps it once
    /// another plays; the others are swapped in place.
    fn rename_entries(&mut self, renames: &[(String, String)]) {
        let mpv = self.mpv.borrow().clone();
        let playing = mpv.as_ref().map_or(-1, |mpv| mpv.get_playlist_pos());
        let mut changed = false;
        for (from, to) in renames {
            if let Some(i) = playlist_index_of(&self.playlist_paths, from) {
                self.playlist_paths[i].clone_from(to);
                changed = true;
            }
            if let Some(mpv) = &mpv
                && let Some(index) =
                    playlist_index_of(&mpv.get_playlist_paths(), self.stored_urls.played_url(from))
            {
                if index as i64 == playing {
                    self.stored_urls.rename_playing(from, to.clone());
                    self.cut.follow_rename(from, to);
                    self.controls
                        .emit(VideoControlsBarInput::SetCurrentFile(Some(to.clone())));
                    self.playlist
                        .emit(VideoBrowserSidebarInput::SetCurrentFile(Some(to.clone())));
                } else {
                    swap_entry(mpv, index, to);
                }
            }
        }
        if changed {
            self.show_queue();
        }
    }

    /// Another file plays, or none: give mpv the new names of the files renamed
    /// while they played, to open them by when their turn comes again.
    pub(super) fn settle_renamed_entries(&mut self) {
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let playing = mpv.get_current_file();
        for (old, new) in self.stored_urls.take_renamed(playing.as_deref()) {
            if let Some(index) = playlist_index_of(&mpv.get_playlist_paths(), &old) {
                swap_entry(&mpv, index, &new);
            }
        }
    }

    /// Remove `path` from the mpv playlist and the one kept here. No-op if the
    /// listing has since diverged from mpv.
    fn remove_playlist_entry(&mut self, path: &str) {
        if let Some(i) = playlist_index_of(&self.playlist_paths, path) {
            if let Some(mpv) = self.mpv.borrow().as_ref()
                && let Some(index) =
                    playlist_index_of(&mpv.get_playlist_paths(), self.stored_urls.played_url(path))
            {
                mpv.playlist_remove(index as i64);
            }
            self.playlist_paths.remove(i);
        }
    }
}

/// The loaded `path` when it is a file here: only then does the seek bar
/// preview it and Recent list it, where an address could show a password.
pub(super) fn file_on_disk(path: String) -> Option<String> {
    (!is_remote_uri(&path)).then_some(path)
}

/// Name mpv's playlist entry at `index`, not the one it plays, `path`.
fn swap_entry(mpv: &MpvBackend, index: usize, path: &str) {
    mpv.playlist_insert_at(path, index as i64);
    mpv.playlist_remove(index as i64 + 1);
}

/// What a move of `total` files to the trash did, `trashed` of them, one or
/// more, being there.
pub(super) fn trashed_notice(trashed: usize, total: usize) -> String {
    let failed = total - trashed;
    if failed > 0 {
        // One plural form agrees with one number, so the message counts in the total.
        return ni18n(
            "Could not move {failed} of {total} file to trash",
            "Could not move {failed} of {total} files to trash",
            total as u64,
        )
        .replace("{failed}", &failed.to_string())
        .replace("{total}", &total.to_string());
    }
    ni18n(
        "{} file moved to trash",
        "{} files moved to trash",
        trashed as u64,
    )
    .replace("{}", &trashed.to_string())
}

/// Index of `target` within the tracked mpv playlist, if present.
pub(super) fn playlist_index_of(paths: &[String], target: &str) -> Option<usize> {
    paths.iter().position(|p| p.as_str() == target)
}

#[cfg(test)]
mod tests {
    use super::{file_on_disk, playlist_index_of, trashed_notice};

    #[test]
    fn playlist_index_locates_only_exact_matches() {
        let paths = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(playlist_index_of(&paths, "a"), Some(0));
        assert_eq!(playlist_index_of(&paths, "c"), Some(2));
        assert_eq!(playlist_index_of(&paths, "z"), None);
        assert_eq!(playlist_index_of(&[], "a"), None);
    }

    #[test]
    fn only_files_reach_recent_and_the_preview() {
        assert_eq!(file_on_disk("/v/a.mkv".into()).as_deref(), Some("/v/a.mkv"));
        assert_eq!(file_on_disk("http://srv/live/ana/s3cret/1.ts".into()), None);
    }

    #[test]
    fn trash_notice_says_what_failed() {
        assert_eq!(trashed_notice(1, 1), "1 file moved to trash");
        assert_eq!(trashed_notice(3, 3), "3 files moved to trash");
        assert_eq!(trashed_notice(1, 3), "Could not move 2 of 3 files to trash");
    }
}
