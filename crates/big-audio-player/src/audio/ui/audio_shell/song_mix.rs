//! When the loaded song starts mixing into the next.

use super::*;
use crate::audio::song_mix::{
    LONGEST_SECONDS, LONGEST_SKIP_SECONDS, follows_on_album, seconds as mix_seconds,
};

/// How long before the mix mpv gets the next song. The queue is read again at
/// every position until then, so a late change of it counts.
const LEAD_SECONDS: f64 = 10.0;

impl AudioShell {
    fn chosen_mix_seconds(&self) -> f64 {
        f64::from(self.settings.get_int(keys::CROSSFADE_SECONDS)).clamp(0.0, LONGEST_SECONDS)
    }

    /// Whether the loaded song is the queue's and plays here, untrimmed.
    fn song_can_mix(&self) -> bool {
        self.beside_queue.is_none()
            && !self.is_stream
            && !self.podcast_mode
            && !self.trim_active
            && self.tv.attached().is_none()
    }

    /// Near the end of the loaded song, queue the next one to mix into it, and
    /// follow the queue and the preference until the mix starts.
    pub(super) fn follow_song_mix(&mut self, position: f64) {
        if position < self.duration_secs - LONGEST_SECONDS - LEAD_SECONDS {
            return;
        }
        let Some(mpv) = &self.mpv else {
            return;
        };
        if self.skip_mixes && mpv.waits_to_mix() {
            return;
        }
        let chosen = self.chosen_mix_seconds();
        if chosen == 0.0 || !self.song_can_mix() || self.queue.repeat() == RepeatMode::One {
            mpv.cancel_mix();
            return;
        }
        let Some((position, duration)) = mpv.mix_clock() else {
            return;
        };
        let mix = self
            .queue
            .current()
            .zip(self.queue.following())
            .filter(|(song, next)| !follows_on_album(song, next))
            .and_then(|(song, next)| {
                let seconds = mix_seconds(chosen, song, duration, next)?;
                Some((next, duration - seconds, seconds))
            });
        match mix {
            None => mpv.cancel_mix(),
            Some((next, start, seconds)) => {
                // Past the cut, what mpv holds is what follows.
                if position + mpv.decoded_ahead() < start
                    && position > start - LEAD_SECONDS
                    && !mpv.mixes_into(&next.file_path, seconds)
                    && mpv.mix_into(
                        &self.current_file,
                        &next.file_path,
                        TargetSource::List(ListOrigin::LocalFile),
                        start,
                        seconds,
                    )
                {
                    self.skip_mixes = false;
                }
            }
        }
    }

    /// Mix the loaded song into the next one now, for a person's Next. False
    /// when the next song has to start at once.
    pub(super) fn mix_to_next(&mut self) -> bool {
        let Some(mpv) = self.mpv.clone() else {
            return false;
        };
        if self.skip_mixes && mpv.waits_to_mix() {
            // A second Next before the first one's mix started: two songs on,
            // or the waiting one at once when it is the last.
            self.skip_mixes = false;
            if self.skip_forward()
                && self.without_repeat_one(|shell| shell.queue.following().is_none())
            {
                self.play_current();
                self.sync_current_to_panels();
                return true;
            }
            return false;
        }
        let Some((position, duration)) = mpv.mix_clock() else {
            return false;
        };
        let start = position + mpv.decoded_ahead();
        let chosen = self
            .chosen_mix_seconds()
            .min(LONGEST_SKIP_SECONDS)
            .min(duration - start);
        if !self.is_playing || !self.song_can_mix() || mpv.is_mixing() {
            return false;
        }
        let mix = self.without_repeat_one(|shell| {
            let next = shell.queue.following()?;
            let seconds = mix_seconds(chosen, shell.queue.current()?, duration, next)?;
            Some((next.file_path.clone(), seconds))
        });
        let Some((next, seconds)) = mix else {
            return false;
        };
        self.skip_mixes = mpv.mix_into(
            &self.current_file,
            &next,
            TargetSource::List(ListOrigin::LocalFile),
            start,
            seconds,
        );
        self.skip_mixes
    }
}
