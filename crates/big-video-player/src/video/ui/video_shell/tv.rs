//! The player while a TV plays what it sent: the card over the video, the
//! controls bar showing and driving the TV, and "Use the Player", which leaves
//! the TV playing and gives the controls back to mpv.

// kept: the rules both players share are `TvSession`'s; the audio player's
// copies of what stays here move its queue and its transport bar.

use big_media_runtime::cast::daemon::{State, TvTracks};
use big_media_runtime::cast::tv::{TvCardAction, TvChange, keep_in_step};

use super::playback::seek_fraction;
use super::*;
use crate::video::ui::iptv::fetcher::ChannelUrls;

impl VideoShell {
    pub(super) fn on_tv_card(&mut self, action: TvCardAction) {
        match action {
            TvCardAction::Stop => {
                self.tv_pill.popdown();
                self.tv.stop();
            }
            TvCardAction::ToggleRelease if self.tv.released() => self.attach_tv(),
            TvCardAction::ToggleRelease => self.release_tv(),
            TvCardAction::Here => self.toggle_tv_here(),
            TvCardAction::Replace => self.replace_tv(),
            TvCardAction::Follow => self.follow_tv(),
        }
    }

    /// Fill the card "Watch on TV" opened, for the video open now.
    pub(super) fn fill_tv_card(&self) {
        let page = super::panel::page_box();
        page.set_margin_top(super::panel::PAGE_INSET);
        page.append(&self.tv_page());
        self.controls.model().set_tv_page(page.upcast_ref());
        super::panel::focus_first(page.upcast_ref());
    }

    /// What the card shows: hand the loaded video,
    /// at its current position, to a Chromecast or DLNA TV, pausing it here once the
    /// TV plays.
    fn tv_page(&self) -> gtk::Widget {
        use big_media_runtime::cast::daemon::{PlaybackStart, TvTracks};
        use big_media_runtime::cast::tv::{TvMedia, tv_page};
        let mpv = self.mpv.borrow().clone();
        let current = mpv.clone();
        let settings = self.settings.clone();
        // A file renamed since it opened is sent by its new name.
        let opened_as = mpv.as_ref().and_then(|mpv| mpv.get_current_file());
        let on_disk = self.current_file();
        let media = move || {
            let mpv = current.as_ref()?;
            let playing = mpv.get_current_file()?;
            Some(TvMedia {
                source: on_disk
                    .clone()
                    .filter(|_| opened_as.as_ref() == Some(&playing))
                    .unwrap_or(playing),
                title: mpv.get_media_title().unwrap_or_default(),
                audio: false,
                format: mpv.get_file_format(),
                start: PlaybackStart::from_player(mpv),
                tracks: TvTracks::of(mpv),
                subtitle_style: big_media_runtime::cast::daemon::tv_subtitle_style(&settings),
            })
        };
        let card = self.controls.model().tv_popover().downgrade();
        tv_page(&self.tv, &self.settings, true, media, move || {
            if let Some(mpv) = &mpv {
                mpv.pause();
            }
            // The card over the video says it from here; this one repeating it
            // only doubled it.
            if let Some(card) = card.upgrade() {
                card.popdown();
            }
        })
    }

    /// No card over the video, and no TV backdrop behind it.
    fn hide_tv_card(&self) {
        self.idle_bg.show_tv(None, 0.0);
        self.tv_card.hide();
    }

    pub(super) fn on_tv_changed(&mut self) {
        if let Some(failure) = self.tv.take_failure() {
            self.notify(&failure);
        }
        match self.tv_session.changed() {
            TvChange::Playing(state) => {
                // A track chosen while the TV was still starting.
                if self.tv_session.started() {
                    self.tv_follow_tracks();
                }
                let released = self.tv.released();
                let here = self.tv_session.here();
                self.tv_pill.set_visible(released || here);
                self.tv_pill.set_tooltip_text(Some(&if here {
                    i18n("On the TV and here")
                } else {
                    i18n("The TV is still playing")
                }));
                if released {
                    self.hide_tv_card();
                    self.tv_menu.show_released(&state, !self.holds_the_tvs());
                } else if here {
                    self.hide_tv_card();
                    self.tv_menu.show_synced(&state);
                    self.keep_up_with_tv(&state);
                    self.show_tv_in_controls(&state);
                } else {
                    // Only the TV shows it: the player's frozen frame gives
                    // way to the video's own picture, darkened. From where
                    // the player stopped, which is where the TV began: a TV
                    // just started still says 0:00, often a black frame.
                    let at = self
                        .mpv
                        .borrow()
                        .as_ref()
                        .map_or(state.position, |mpv| mpv.get_position());
                    self.idle_bg.show_tv(self.tv.source(), at);
                    self.tv_card.show(Some(&state));
                    self.show_tv_in_controls(&state);
                }
            }
            TvChange::Switching => self.tv_card.show(None),
            // The file ended on the TV: the next one goes there too.
            TvChange::Ended(last) if self.tv_skip(true, last.receiver_id.clone()) => {
                self.tv_pill.set_visible(false);
                self.tv_card.show(None);
            }
            // Stopped while the controls had it: pick up where it was.
            TvChange::Ended(last) | TvChange::Stopped(last) => {
                self.tv_pill.set_visible(false);
                self.stop_here();
                self.hide_tv_card();
                self.follow_tv_position(&last);
                self.show_mpv_in_controls();
            }
            TvChange::Gone => {
                self.tv_pill.set_visible(false);
                self.stop_here();
                self.hide_tv_card();
            }
        }
        self.show_tv_in_mpris();
    }

    /// "Use the Player": the TV plays on; the player picks up where it is.
    fn release_tv(&mut self) {
        self.tv_pill.popdown();
        let Some(state) = self.tv.attached() else {
            return;
        };
        self.follow_tv_position(&state);
        self.stop_here();
        self.tv.release();
        self.show_mpv_in_controls();
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            mpv.play();
        }
    }

    /// "On the TV": the controls drive the TV again, and the player pauses
    /// so the two do not play over each other.
    fn attach_tv(&mut self) {
        self.tv_pill.popdown();
        if let Some(mpv) = self.mpv.borrow().as_ref() {
            mpv.pause();
        }
        self.tv.attach();
    }

    /// "Watch Here Too" and back: the player plays the TV's file in step
    /// with it, muted (both at once would echo, a TV being a second or more
    /// behind), or waits paused for the TV again.
    fn toggle_tv_here(&mut self) {
        self.tv_pill.popdown();
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        if self.tv_session.here() {
            self.stop_here();
            mpv.pause();
        } else {
            self.tv_session.start_here(&mpv);
            self.controls
                .emit(VideoControlsBarInput::ShowPcVolume(Some((
                    mpv.get_volume(),
                    true,
                ))));
            if !self.holds_the_tvs() {
                // The TV's file first; it catches up once loaded.
                self.follow_tv();
                return;
            }
        }
        self.on_tv_changed();
    }

    /// Leave "Watch Here Too", giving the player its sound back.
    fn stop_here(&mut self) {
        let mpv = self.mpv.borrow().clone();
        if let Some(mpv) = mpv
            && self.tv_session.stop_here(&mpv)
        {
            self.controls
                .emit(VideoControlsBarInput::ShowPcVolume(None));
        }
    }

    /// Keep the player where the TV is, when it holds the TV's file.
    fn keep_up_with_tv(&self, state: &State) {
        if let Some(mpv) = self.mpv.borrow().as_ref()
            && self.holds_the_tvs()
        {
            keep_in_step(mpv, state);
        }
    }

    /// Offer in the "On the TV" menu what fits the file just loaded, while the
    /// TV plays without the controls.
    pub(super) fn offer_tv_file(&self) {
        if self.tv.released()
            && let Some(state) = self.tv.playing()
        {
            self.tv_menu.show_released(&state, !self.holds_the_tvs());
        }
    }

    /// Whether the player holds the file the TV plays.
    fn holds_the_tvs(&self) -> bool {
        let opened_as = self
            .mpv
            .borrow()
            .as_ref()
            .and_then(|mpv| mpv.get_current_file());
        // It may have been renamed since the TV got it.
        self.tv
            .source()
            .is_some_and(|source| [opened_as, self.current_file()].contains(&Some(source)))
    }

    /// "Show This One on the TV": the TV plays what the player holds, from
    /// where the player is, and the controls drive the TV again.
    fn replace_tv(&mut self) {
        self.tv_pill.popdown();
        let (Some(mpv), Some(state)) = (self.mpv.borrow().clone(), self.tv.playing()) else {
            return;
        };
        let Some(source) = self.current_file() else {
            return;
        };
        self.tv_session.send(
            state.receiver_id.clone(),
            &mpv,
            source,
            mpv.get_position(),
            Some(&state),
            false,
        );
    }

    /// "Play the TV's Here": open in the player what the TV plays, at the
    /// TV's point. The TV plays on; the player stays free.
    fn follow_tv(&mut self) {
        self.tv_pill.popdown();
        let (Some(mpv), Some(source)) = (self.mpv.borrow().clone(), self.tv.source()) else {
            return;
        };
        self.tv_session.start_catch_up();
        // Within the playlist, jump to it and keep the list; otherwise open it.
        // By mpv's own order, which shuffle changes.
        match mpv
            .get_playlist_paths()
            .iter()
            .position(|path| path == self.stored_urls.played_url(&source))
        {
            Some(index) => mpv.playlist_play_index(i64::try_from(index).unwrap_or(0)),
            // The TV holds the played URL: a channel keeps out of the queue
            // the credentials its stored form leaves out.
            None => {
                if let Some(target) = self.stored_urls.unlisted(&source) {
                    let urls = ChannelUrls {
                        played: source,
                        stored: None,
                    };
                    self.play_stream(urls, "", target);
                } else {
                    let entry = self.stored_urls.stored_url(&source).to_owned();
                    super::send_to_shell(VideoShellInput::OpenFiles(vec![entry]));
                }
            }
        }
    }

    /// The TV's file loaded after "Play the TV's Here": catch up with the TV.
    pub(super) fn tv_catch_up_loaded(&mut self) {
        if !self.tv_session.take_catch_up() || !self.holds_the_tvs() {
            return;
        }
        let (Some(mpv), Some(state)) = (self.mpv.borrow().clone(), self.tv.playing()) else {
            return;
        };
        // The player loaded the file with its own default tracks.
        if let Some(tracks) = self.tv.tracks() {
            tracks.apply_to(&mpv);
        }
        mpv.seek_absolute(state.position);
        mpv.play();
        self.on_tv_changed();
    }

    /// Send what the person chose, once it loads, to the TV that has the
    /// controls, and hold the player; false when it plays here.
    pub(super) fn hand_to_tv(&mut self, mpv: &MpvBackend) -> bool {
        // "Watch Here Too" opens the TV's own file.
        if self.tv_session.catching_up() {
            return false;
        }
        let Some(receiver) = self.tv_session.receiver() else {
            return false;
        };
        self.tv_session.follow_next(receiver);
        mpv.pause();
        true
    }

    /// Move the playlist and send the file that loads to `receiver`. False
    /// when there is nowhere to go, or while the TV still moves to the last
    /// one: that switch would drop this one's.
    pub(super) fn tv_skip(&mut self, forward: bool, receiver: String) -> bool {
        if self.tv.switching() {
            return false;
        }
        let Some(mpv) = self.mpv.borrow().clone() else {
            return false;
        };
        let (position, count) = (mpv.get_playlist_pos(), mpv.get_playlist_count());
        let target = if forward { position + 1 } else { position - 1 };
        if target < 0 || target >= count {
            return false;
        }
        self.tv_session.follow_next(receiver);
        mpv.pause();
        if forward {
            mpv.playlist_next();
        } else {
            mpv.playlist_prev();
        }
        true
    }

    /// A file loaded after Next/Previous: the TV follows, from its start.
    pub(super) fn tv_follow_loaded(&mut self) {
        let mpv = self.mpv.borrow().clone();
        if let Some(mpv) = mpv {
            self.tv_session.send_loaded(&mpv, mpv.get_current_file());
        }
    }

    /// Another audio or subtitle track chosen in the player while the TV
    /// plays its file: the TV starts again from its point with them.
    pub(super) fn tv_follow_tracks(&mut self) {
        if self.tv.switching() || self.tv_session.catching_up() || !self.holds_the_tvs() {
            return;
        }
        let (Some(mpv), Some(state)) = (self.mpv.borrow().clone(), self.tv.attached()) else {
            return;
        };
        let (Some(sent), Some(source)) = (self.tv.tracks(), self.tv.source()) else {
            return;
        };
        if sent == TvTracks::of(&mpv) {
            return;
        }
        self.tv_session.send(
            state.receiver_id.clone(),
            &mpv,
            source,
            state.position,
            Some(&state),
            // A track chosen on a paused TV leaves it paused.
            state.paused,
        );
    }

    /// Seek the player to where the TV is, if it plays the same file.
    fn follow_tv_position(&self, state: &State) {
        if self.holds_the_tvs()
            && let Some(mpv) = self.mpv.borrow().as_ref()
        {
            mpv.seek_absolute(state.position);
        }
    }

    fn show_tv_in_controls(&self, state: &State) {
        let controls = self.controls.sender();
        let _ = controls.send(VideoControlsBarInput::SetVolumeOfTv(true));
        let _ = controls.send(VideoControlsBarInput::SetPaused(state.paused));
        let _ = controls.send(VideoControlsBarInput::SetPosition(playback_time(
            state.position,
        )));
        let _ = controls.send(VideoControlsBarInput::SetDuration(playback_time(
            state.duration,
        )));
        if let Some(fraction) = seek_fraction(state.position, state.duration) {
            let _ = controls.send(VideoControlsBarInput::SetSeekFraction(fraction));
        }
        if let Some(volume) = state.volume {
            let _ = controls.send(VideoControlsBarInput::SetVolume(volume * 100.0));
        }
        if let Some(muted) = state.muted {
            let _ = controls.send(VideoControlsBarInput::SetMuted(muted));
        }
    }

    /// Give the controls back what mpv says, after the TV had them.
    fn show_mpv_in_controls(&self) {
        let Some(mpv) = self.mpv.borrow().clone() else {
            return;
        };
        let controls = self.controls.sender();
        let _ = controls.send(VideoControlsBarInput::SetVolumeOfTv(false));
        let position = mpv.get_position();
        let _ = controls.send(VideoControlsBarInput::SetPaused(
            mpv.is_paused() || self.ended,
        ));
        let _ = controls.send(VideoControlsBarInput::SetPosition(playback_time(position)));
        let _ = controls.send(VideoControlsBarInput::SetDuration(playback_time(
            self.duration_secs,
        )));
        if let Some(fraction) = seek_fraction(position, self.duration_secs) {
            let _ = controls.send(VideoControlsBarInput::SetSeekFraction(fraction));
        }
        let _ = controls.send(VideoControlsBarInput::SetVolume(mpv.get_volume()));
        let _ = controls.send(VideoControlsBarInput::SetMuted(mpv.get_mute()));
    }
}
