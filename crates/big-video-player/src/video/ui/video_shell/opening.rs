//! Opening files, web addresses and TV channels, up to the moment mpv has them.

use big_media_runtime::player::mpv_backend::TargetSource;

use super::opened_list::{OpenedList, is_remote_uri, resolve_open_files, with_played_channels};
use super::playlist_edits::playlist_index_of;
use super::*;
use crate::video::ui::iptv::fetcher::ChannelUrls;

impl VideoShell {
    /// Open `paths` with folder-scan / playlist semantics:
    ///   • single playlist file (`.m3u`/`.pls`) → parse it into the playlist;
    ///   • single media file → scan its folder flat, start at that file;
    ///   • multiple → keep the media ones, in the order given (the file
    ///     manager's own, or the order they were picked).
    /// The resulting list replaces the mpv playlist; the first entry plays.
    ///
    /// The folder scan / playlist-file parse are blocking disk I/O, so they run
    /// off the GTK main loop; the resolved list is dispatched back as
    /// [`VideoShellInput::PlaylistResolved`] and applied in [`Self::apply_open`].
    pub(super) fn open_files(&mut self, paths: &[String], sender: &ComponentSender<VideoShell>) {
        if paths.is_empty() {
            return;
        }
        // A scan of a slow folder must not replace a file opened after it.
        self.open_generation += 1;
        let generation = self.open_generation;
        let paths = paths.to_vec();
        let sender = sender.clone();
        // The folder plays in the order the sidebar lists it.
        let sort = (
            self.settings.get_string(keys::PLAYLIST_SORT),
            self.settings.get_bool(keys::PLAYLIST_SORT_DESC),
        );
        let providers = self.iptv.model().providers();
        gtk::glib::spawn_future_local(async move {
            let resolved = gtk::gio::spawn_blocking(move || {
                resolve_open_files(paths, &sort).map(|list| with_played_channels(list, &providers))
            })
            .await
            .ok()
            .flatten();
            // Nothing playable still answers, so a launch that skipped the
            // welcome screen can bring it back.
            let _ = sender
                .input_sender()
                .send(VideoShellInput::PlaylistResolved {
                    list: resolved.unwrap_or_default(),
                    generation,
                });
        });
    }

    /// Apply a resolved open request on the main thread: load the playlist into
    /// mpv and push the listing to the sidebar.
    pub(super) fn apply_open(&mut self, list: OpenedList) {
        if let Some(reason) = self.refusal.take() {
            self.notice.withdraw(&reason);
        }
        if let Some(reason) = list.refusal() {
            self.notify(&reason);
            self.refusal = Some(reason);
            self.reveal_pending_welcome();
            return;
        }
        if let Some(notice) =
            big_media_runtime::media::iptv::left_out_notice(list.truncated, list.skipped)
        {
            self.notify(&notice);
        }
        if self.report_missing_engine() {
            self.reveal_pending_welcome();
            return;
        }
        for (stored, played) in list.channels {
            self.stored_urls.insert(stored, played);
        }
        // A played channel URL comes back from the TV.
        let entries: Vec<String> = list
            .entries
            .iter()
            .map(|entry| self.stored_urls.stored_url(entry).to_owned())
            .collect();
        let (entries, start) = each_once(entries, list.start);
        self.load_playlist(&entries, start, list.source);
        self.playlist.emit(VideoBrowserSidebarInput::SetPlaylist {
            paths: entries,
            folder: list.folder,
        });
    }

    /// Load a resolved playlist into mpv in natural order and start at `start`,
    /// then shuffle it when that setting is on. No-op until mpv is live.
    /// `playlist_paths` keeps the natural order to recognize the same list
    /// again; mpv indices always come from mpv's live order, which shuffle
    /// changes. Pushes the new queue to the sidebar; an external open also
    /// sends the folder listing.
    pub(super) fn load_playlist(&mut self, entries: &[String], start: usize, source: TargetSource) {
        // An open still being resolved must not replace this list.
        self.open_generation += 1;
        self.stored_urls.take_renamed(None);
        // mpv starts its video output only with a render context in place.
        if let Some(start_video) = self.video_start.take() {
            start_video();
        }
        let Some(mpv) = self.mpv.borrow().clone() else {
            self.report_missing_engine();
            return;
        };
        let Some(chosen) = entries.get(start).or(entries.first()) else {
            return;
        };
        let start = start.min(entries.len() - 1);
        let played: Vec<String> = entries
            .iter()
            .map(|entry| self.stored_urls.played_url(entry).to_owned())
            .collect();
        let listed = chosen;
        let chosen = self.stored_urls.played_url(listed).to_owned();
        // The chosen file plays first and the rest of the folder goes around
        // it. A large folder goes in over some time, so a jump by index queued
        // after it could run too early and leave the first file playing; an
        // insert at 0 and an append land right whenever they run.
        if chosen == *listed {
            mpv.load_file(&chosen, source);
        } else {
            mpv.load_channel(&chosen, source, "", true);
        }
        self.set_opening(is_remote_uri(&chosen));
        mpv.load_files_at(&played[..start], source, Some(0));
        mpv.load_files_append(&played[start + 1..], source);
        if !self.hand_to_tv(&mpv) {
            mpv.play();
        }
        self.playlist_paths = entries.to_vec();
        // Shuffle once the chosen file plays with the whole list in place,
        // which may come after the file has loaded.
        self.shuffle_on_load = self
            .settings
            .get_bool(keys::PLAYLIST_SHUFFLE)
            .then_some((chosen, entries.len()));
        self.show_queue();
    }

    /// Shuffle a freshly opened list once mpv plays its chosen file with every
    /// entry in: the entries around it arrive later than the file loads.
    pub(super) fn shuffle_when_listed(&mut self) {
        let Some((path, count)) = &self.shuffle_on_load else {
            return;
        };
        let mpv_ref = self.mpv.borrow();
        let Some(mpv) = mpv_ref.as_ref() else {
            return;
        };
        if mpv.get_current_file().as_ref() != Some(path) {
            // Another file plays: the open this shuffle was for is over.
            drop(mpv_ref);
            self.shuffle_on_load = None;
            return;
        }
        if usize::try_from(mpv.get_playlist_count()).ok() == Some(*count) {
            mpv.playlist_shuffle(true);
            drop(mpv_ref);
            self.shuffle_on_load = None;
        }
    }

    /// Whether the address asked for is still being opened, which a slow
    /// server can make last.
    pub(super) fn set_opening(&mut self, opening: bool) {
        self.opening = opening;
        self.show_waiting();
    }

    pub(super) fn show_waiting(&self) {
        self.waiting_overlay
            .set_visible(self.opening || self.buffering);
    }

    /// Open the playing web page again in the quality just chosen, going on
    /// from the same point.
    pub(super) fn reopen_web_page(&mut self) {
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let Some(page) = mpv.get_current_file() else {
            return;
        };
        // A live one has no point to go back to.
        self.reopened_at = (self.duration_secs > 0.0).then(|| (page, mpv.get_position()));
        self.set_opening(true);
        mpv.playlist_play_index(mpv.get_playlist_pos());
    }

    pub(super) fn resume_reopened(&mut self, loaded: Option<&str>) {
        if let Some((page, position)) = self.reopened_at.take()
            && loaded == Some(page.as_str())
            && let Some(mpv) = self.mpv.borrow().as_ref()
        {
            mpv.seek_absolute(position);
        }
    }

    /// Route an IPTV browser intent: play the selected channel URL through the
    /// existing playback path (replaces the playlist with the single stream).
    pub(super) fn on_iptv(&mut self, out: VideoIptvBrowserOutput) {
        match out {
            VideoIptvBrowserOutput::ChannelChosen => {
                self.open_generation += 1;
                self.channel_generation = self.open_generation;
            }
            VideoIptvBrowserOutput::PlayChannel {
                urls,
                title,
                origin,
            } => {
                if self.channel_generation == self.open_generation {
                    self.play_stream(urls, &title, TargetSource::List(origin));
                    self.channel_generation = self.open_generation;
                }
            }
        }
    }

    /// Play one stream under its own name: an IPTV channel. It replaces the
    /// playlist, like opening a URL, and nothing on disk is resolved for it.
    /// The playlist, which Save writes to a file, lists the stored URL; a
    /// channel without one stays out of it.
    pub(super) fn play_stream(&mut self, urls: ChannelUrls, title: &str, source: TargetSource) {
        // A folder scan still running must not replace the channel.
        self.open_generation += 1;
        self.stored_urls.take_renamed(None);
        if let Some(start_video) = self.video_start.take() {
            start_video();
        }
        let Some(mpv) = self.mpv.borrow().clone() else {
            self.report_missing_engine();
            return;
        };
        self.set_opening(is_remote_uri(&urls.played));
        let holds_login = urls.stored.as_deref() != Some(&urls.played);
        mpv.load_channel(&urls.played, source, title, holds_login);
        if !self.hand_to_tv(&mpv) {
            mpv.play();
        }
        self.shuffle_on_load = None;
        self.playlist_paths.clear();
        match urls.stored {
            Some(stored) => {
                self.playlist_paths.push(stored.clone());
                self.stored_urls.insert(stored, urls.played);
            }
            None => self.stored_urls.insert_unlisted(urls.played, source),
        }
        self.show_queue();
        self.playlist.emit(VideoBrowserSidebarInput::SetPlaylist {
            paths: self.playlist_paths.clone(),
            folder: None,
        });
    }
}

/// `entries` with each file once, and where the one at `start` is among them:
/// the queue is keyed by path, so removing or playing a second copy would act
/// on the first.
pub(super) fn each_once(mut entries: Vec<String>, start: usize) -> (Vec<String>, usize) {
    let chosen = entries.get(start).cloned();
    let mut seen = std::collections::HashSet::new();
    entries.retain(|entry| seen.insert(entry.clone()));
    let start = chosen
        .and_then(|chosen| playlist_index_of(&entries, &chosen))
        .unwrap_or(0);
    (entries, start)
}

#[cfg(test)]
mod tests {
    use super::each_once;

    #[test]
    fn opened_list_keeps_each_file_once() {
        let listed = |entries: &[&str]| entries.iter().map(ToString::to_string).collect::<Vec<_>>();
        let twice = listed(&["/a.mkv", "/b.mkv", "/a.mkv", "/c.mkv"]);
        let once = listed(&["/a.mkv", "/b.mkv", "/c.mkv"]);
        assert_eq!(each_once(twice.clone(), 2), (once.clone(), 0));
        assert_eq!(each_once(twice, 3), (once, 2));
        assert_eq!(each_once(Vec::new(), 0), (Vec::new(), 0));
    }
}
