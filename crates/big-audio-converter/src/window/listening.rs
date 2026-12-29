//! The file whose waveform is drawn: hearing it and marking its segments and
//! pauses.

use std::sync::Arc;

use adw::prelude::*;
use big_converter_ui::segment_editor::{self, Edited};
use big_converter_ui::waveform::{self, Asked};
use big_converter_ui::{PauseAct, enable_action};
use big_media_convert::{Cut, Effects, Error, Peaks, between};
use big_media_data::i18n::i18n;
use big_media_runtime::audio_effects::present_equalizer;
use relm4::ComponentSender;

use super::{Heard, Input, Window};
use crate::choices::Choices;
use crate::pauses::Before;
use crate::player_bar::BarEvent;
use crate::preview::{self, Signal};
use crate::queue::{Queue, QueueEntry};

impl Window {
    /// Show the first file of the queue when none shows yet.
    pub(super) fn activate_first(&mut self, sender: &ComponentSender<Self>) {
        if self.active.is_none() {
            // Files are read side by side: the first one may be late.
            let is_pending = self.queue.is_reading();
            let first = self
                .queue
                .iter()
                .find(|entry| is_pending || entry.state().sound.is_some());
            self.activate(first, sender);
        }
    }

    /// Draw and hear `entry` in place of the one before; what plays goes on
    /// with it.
    pub(super) fn activate(&mut self, entry: Option<QueueEntry>, sender: &ComponentSender<Self>) {
        // A file still being read has no sound to show.
        let entry = entry.filter(|entry| entry.state().sound.is_some());
        if entry == self.active {
            return;
        }
        let was_playing = self.preview.is_playing();
        if let Some(before) = &self.active {
            before.update(|state| {
                state.is_active = false;
                state.is_playing = false;
            });
        }
        self.pauses.forget();
        self.active = entry;
        self.show_active();
        let source = self.active.as_ref().and_then(|entry| {
            let state = entry.state();
            Some((state.path.clone(), state.sound.clone()?))
        });
        if let (Some(entry), Some((path, track))) = (&self.active, source) {
            self.preview.open(Some((path.clone(), track.stream)));
            let id = entry.id();
            let heard = sender.command_sender().clone();
            self.levels.read(path, track, move |reading| {
                let _ = heard.send(Heard::Levels(id, reading));
            });
            entry.update(|state| state.is_active = true);
        } else {
            self.preview.open(None);
            self.levels.stop();
        }
        self.show_choices();
        if was_playing && self.active.is_some() {
            self.play();
        } else {
            self.show_playing();
        }
    }

    /// Put the active sound in the panel, from its beginning.
    pub(super) fn show_active(&mut self) {
        let panel = &self.widgets.panel;
        panel.widget.set_visible(self.active.is_some());
        enable_action(&self.root, "play-pause", self.active.is_some());
        enable_action(&self.root, "edit-segments", self.active.is_some());
        if let Some(entry) = &self.active {
            let state = entry.state();
            panel.waveform.open(state.seconds, &state.cuts);
            panel.set_seconds(state.seconds);
            panel.set_position(0.0, false);
        }
    }

    /// Take entries out with `remove`; when the active one is among them, the
    /// nearest one left takes its place.
    pub(super) fn take_out(
        &mut self,
        remove: impl FnOnce(&mut Queue),
        sender: &ComponentSender<Self>,
    ) {
        let Some(active) = self.active.clone() else {
            remove(&mut self.queue);
            return;
        };
        let before: Vec<_> = self.queue.iter().collect();
        remove(&mut self.queue);
        if self.queue.position(&active).is_some() {
            return;
        }
        let place = before.iter().position(|entry| *entry == active);
        let (ahead, after) = before.split_at(place.unwrap_or(0));
        let nearest = after
            .iter()
            .chain(ahead.iter().rev())
            .find(|entry| entry.state().sound.is_some() && self.queue.position(entry).is_some());
        self.activate(nearest.cloned(), sender);
    }

    pub(super) fn show_levels(&mut self, id: u64, reading: Result<Arc<Peaks>, Error>) {
        if self.active.as_ref().is_none_or(|entry| entry.id() != id) {
            return;
        }
        let panel = &self.widgets.panel;
        match reading {
            Ok(peaks) => {
                panel.waveform.set_levels(waveform::Levels::Read(peaks));
                panel.set_seconds(panel.waveform.seconds());
            }
            Err(error) => {
                log::warn!("the waveform could not be read: {error}");
                panel.waveform.set_levels(waveform::Levels::Failed);
            }
        }
    }

    /// Bring what is heard and the panel to `choices`.
    pub(super) fn show_heard(&mut self, choices: &Choices) {
        let mut parts = match &self.active {
            Some(entry) => entry.state().cuts.clone(),
            None => Vec::new(),
        };
        let panel = &self.widgets.panel;
        panel.waveform.set_cuts(&parts);
        panel.waveform.set_removes(self.removes_cuts);
        panel.show(choices, !parts.is_empty(), self.hears_original);
        panel.set_has_neighbors(self.queue.len() > 1);
        self.hears_parts &= !parts.is_empty();
        if !self.hears_parts {
            parts.clear();
        } else if self.removes_cuts || !choices.in_marked_order {
            parts.sort_by(|one, other| one.start.total_cmp(&other.start));
            if self.removes_cuts {
                parts = between(&parts, panel.waveform.seconds());
            }
        }
        self.preview.set_parts(parts);
        let effects = if self.hears_original {
            Effects::NONE
        } else {
            choices.effects()
        };
        if let Err(error) = self.preview.set_effects(&effects)
            && self.preview.is_playing()
        {
            self.toast(&error.to_string());
        }
    }

    pub(super) fn play_or_pause(&mut self) {
        if self.preview.is_playing() {
            self.preview.pause();
            self.show_playing();
        } else {
            self.play();
        }
    }

    pub(super) fn play(&mut self) {
        if let Err(problem) = self.preview.play() {
            self.toast(&problem);
        }
        self.show_playing();
    }

    pub(super) fn show_playing(&self) {
        let is_playing = self.preview.is_playing();
        self.widgets.panel.set_playing(is_playing);
        self.widgets
            .panel
            .set_position(self.preview.position(), is_playing);
        if let Some(entry) = &self.active
            && entry.state().is_playing != is_playing
        {
            entry.update(|state| state.is_playing = is_playing);
        }
    }

    pub(super) fn hear(&mut self, signal: Signal, sender: &ComponentSender<Self>) {
        match self.preview.handle(signal) {
            None => {}
            Some(preview::News::Position(position)) => {
                self.widgets.panel.set_position(position, true);
            }
            Some(preview::News::PartsEnded) => self.show_playing(),
            Some(preview::News::Ended) => {
                self.show_playing();
                if self.choices.plays_next {
                    self.play_neighbor(1, false, sender);
                }
            }
            Some(preview::News::Failed(problem)) => {
                self.show_playing();
                self.toast(&problem);
            }
        }
    }

    fn play_neighbor(&mut self, step: i64, wraps: bool, sender: &ComponentSender<Self>) {
        let neighbor = self
            .active
            .as_ref()
            .and_then(|active| self.queue.neighbor(active, step, wraps));
        if neighbor.is_some() {
            self.activate(neighbor, sender);
            self.play();
        }
    }

    pub(super) fn act_on_bar(&mut self, event: BarEvent, sender: &ComponentSender<Self>) {
        let is_converting = self.batch.is_some();
        match event {
            BarEvent::PlayPause => self.play_or_pause(),
            BarEvent::Previous => self.play_neighbor(-1, true, sender),
            BarEvent::Next => self.play_neighbor(1, true, sender),
            BarEvent::PartsOnly(only) => {
                self.hears_parts = only;
                self.show_choices();
            }
            BarEvent::Original(is_original) => {
                self.hears_original = is_original;
                self.show_choices();
            }
            BarEvent::Waveform(asked) => self.act_on_waveform(asked, sender),
            // What converts was decided when it began.
            _ if is_converting => {}
            BarEvent::EditParts => self.edit_parts(sender),
            BarEvent::Equalizer => {
                let input = sender.input_sender().clone();
                let window = present_equalizer(&self.root, self.choices.equalizer, move |gains| {
                    let _ = input.send(Input::Equalizer(gains));
                });
                if let Some(window) = window {
                    self.equalizer.set(Some(&window));
                }
            }
            BarEvent::Volume(volume) => self.choose(|choices| choices.volume = volume),
            BarEvent::Speed(speed) => self.choose(|choices| choices.speed = speed),
            BarEvent::NoiseStrength(strength) => {
                self.choose(|choices| choices.noise_strength = strength);
            }
            BarEvent::Noise(model) => self.choose(|choices| choices.noise_model = model),
            BarEvent::VoiceOnly(level) => self.choose(|choices| choices.voice_only = level),
        }
    }

    fn act_on_waveform(&mut self, asked: Asked, sender: &ComponentSender<Self>) {
        let Some(entry) = &self.active else {
            return;
        };
        let id = entry.id();
        match asked {
            Asked::Seek(position) => {
                let position = self.preview.seek(position);
                let is_playing = self.preview.is_playing();
                self.widgets.panel.set_position(position, is_playing);
            }
            Asked::Mark(cuts) => self.set_parts(id, |marked| *marked = cuts),
            Asked::Remove(index) => {
                let Some(cut) = entry.state().cuts.get(index).copied() else {
                    return;
                };
                let body = i18n("Delete segment {number}?");
                self.ask(
                    &i18n("Delete Segment"),
                    &body.replace("{number}", &(index + 1).to_string()),
                    &i18n("Delete"),
                    Input::RemovePart(id, cut),
                    sender,
                );
            }
            Asked::Start(_) | Asked::Drag(_) => {}
            Asked::Zoomed(zoom) => self.widgets.panel.set_zoom(zoom),
        }
    }

    /// Change the parts of the entry `id`, which may not be the active one any
    /// more.
    pub(super) fn set_parts(&mut self, id: u64, change: impl FnOnce(&mut Vec<Cut>)) {
        let entry = self.queue.iter().find(|entry| entry.id() == id);
        if let Some(entry) = entry.filter(|_| self.batch.is_none()) {
            entry.update(|state| change(&mut state.cuts));
        }
        self.show_choices();
    }

    pub(super) fn act_on_pauses(&mut self, act: PauseAct, sender: &ComponentSender<Self>) {
        match act {
            PauseAct::Find => self.find_pauses(sender),
            PauseAct::Cancel => {
                self.pauses.stop();
                self.show_pauses();
            }
            PauseAct::Undo => self.unmark_speech(),
            PauseAct::Length(least) => {
                self.choices.pause_length = least;
                self.save();
                if self.pauses.is_found() {
                    self.mark_speech();
                }
            }
            PauseAct::Sensitivity(level) => {
                self.choices.voice_sensitivity = level;
                self.save();
                if self.pauses.is_asked_for() {
                    // What was found is of another voice.
                    self.unmark_speech();
                    self.find_pauses(sender);
                }
            }
        }
    }

    fn find_pauses(&mut self, sender: &ComponentSender<Self>) {
        let source = self.active.as_ref().and_then(|entry| {
            let state = entry.state();
            Some((state.path.clone(), state.sound.clone()?))
        });
        let Some((path, track)) = source.filter(|_| self.batch.is_none()) else {
            return;
        };
        let heard = sender.command_sender().clone();
        self.pauses.find(
            path,
            &track,
            self.choices.voice_sensitivity,
            move |search, news| _ = heard.send(Heard::Pauses(search, news)),
        );
        self.show_pauses();
    }

    /// Mark the speech found, in place of what the last marking put there.
    pub(super) fn mark_speech(&mut self) {
        self.unmark_speech();
        let Some(entry) = &self.active else {
            return;
        };
        let id = entry.id();
        let now = Before {
            cuts: entry.state().cuts.clone(),
            removes_cuts: self.removes_cuts,
            is_one_piece: self.is_one_piece,
        };
        if let Some(cuts) = self.pauses.mark(self.choices.pause_length, now) {
            self.removes_cuts = false;
            self.is_one_piece = true;
            self.set_parts(id, |marked| *marked = cuts);
        } else {
            self.show_pauses();
        }
    }

    /// Give back what marking the speech replaced, unless the parts were
    /// changed since then.
    fn unmark_speech(&mut self) {
        let Some(entry) = &self.active else {
            return;
        };
        let id = entry.id();
        let before = self.pauses.undo(&entry.state().cuts);
        if let Some(before) = before {
            self.removes_cuts = before.removes_cuts;
            self.is_one_piece = before.is_one_piece;
            self.set_parts(id, |marked| *marked = before.cuts);
        }
    }

    pub(super) fn show_pauses(&self) {
        let state = self.active.as_ref().map(QueueEntry::state);
        let stage = self
            .pauses
            .stage(state.as_deref().map(|state| &*state.cuts));
        self.widgets.sidebar.show_pauses(&self.choices, &stage);
    }

    fn edit_parts(&self, sender: &ComponentSender<Self>) {
        let Some(entry) = &self.active else {
            return;
        };
        let id = entry.id();
        let state = entry.state();
        let edited = Edited {
            name: state.title(),
            seconds: self.widgets.panel.waveform.seconds(),
            position: self.preview.position(),
            cuts: &state.cuts,
            is_ordered: true,
        };
        let input = sender.input_sender().clone();
        let listen = move |position| {
            let _ = input.send(Input::Bar(BarEvent::Waveform(Asked::Seek(position))));
        };
        let input = sender.input_sender().clone();
        let apply = move |cuts| _ = input.send(Input::Parts(id, cuts));
        segment_editor::present(&self.root, &edited, listen, apply);
    }
}
