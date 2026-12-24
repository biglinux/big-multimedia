//! Hearing a file as it will be converted.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use big_audio_effects::noise_reduction::NoiseModel;
use big_gtk_kit::timer::OnceTimer;
use big_media_convert::{Cut, Effects, Error, PREVIEW_VOLUME, preview_filters};
use big_media_data::i18n::i18n;
use big_media_engines::url::path_text;
use big_media_runtime::player::mpv_backend::{
    AudioCacheProfile, EndReason, MpvBackend, PlayerEvent, TargetSource,
};

/// The positions told right after a seek are those from before it.
const SEEK_SETTLES: Duration = Duration::from_millis(700);
/// Positions come ten times a second: the end of a part within two of them is
/// waited for by the clock.
const PART_ENDS_SOON: f64 = 0.25;

/// What reaches [`Preview::handle`].
#[derive(Debug)]
pub enum Signal {
    /// The player's.
    Player(PlayerEvent),
    /// The part being heard is over.
    PartEnded,
}

/// What the window shows of it.
#[derive(Debug, PartialEq)]
pub enum News {
    /// The second being heard.
    Position(f64),
    /// The end of the file.
    Ended,
    /// It stopped after the last of the parts.
    PartsEnded,
    /// It cannot be heard, and why.
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Player {
    /// It has no file open.
    Empty,
    Opening,
    Open,
}

/// Plays one file through the filters of a conversion. The player is made when
/// something is first heard.
pub struct Preview {
    engine: Option<MpvBackend>,
    signal: Rc<dyn Fn(Signal)>,
    source: Option<(PathBuf, u32)>,
    player: Player,
    is_playing: bool,
    position: f64,
    sought: Option<Instant>,
    /// The parts to hear, one after the other; all of the file without any.
    parts: Vec<Cut>,
    part: usize,
    part_end: OnceTimer,
    /// What is heard.
    effects: Effects,
    /// What the filters were made for: the volume and the strength change
    /// without making them again.
    filtered: Effects,
    output: Option<String>,
}

impl Preview {
    /// `signal` hands what it gets to [`Self::handle`], later.
    pub fn new(signal: impl Fn(Signal) + 'static) -> Self {
        Self {
            engine: None,
            signal: Rc::new(signal),
            source: None,
            player: Player::Empty,
            is_playing: false,
            position: 0.0,
            sought: None,
            parts: Vec::new(),
            part: 0,
            part_end: OnceTimer::new(),
            effects: Effects::NONE,
            filtered: Effects::NONE,
            output: None,
        }
    }

    /// Whether it plays, or will as soon as the file is open.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.is_playing
    }

    /// The second being heard, or to be heard from.
    #[must_use]
    pub fn position(&self) -> f64 {
        self.position
    }

    /// Take the sound `stream` of the file at `path` in place of the one
    /// before, from its beginning; `None` takes none.
    pub fn open(&mut self, source: Option<(PathBuf, u32)>) {
        self.close_file();
        self.source = source;
        self.position = 0.0;
        self.parts.clear();
    }

    /// Stop, and let go of the file.
    pub fn close_file(&mut self) {
        self.is_playing = false;
        self.part_end.cancel();
        if self.player != Player::Empty
            && let Some(engine) = &self.engine
        {
            engine.stop();
        }
        self.player = Player::Empty;
    }

    /// Hear only `parts`, one after the other, or all of the file when empty.
    pub fn set_parts(&mut self, parts: Vec<Cut>) {
        if self.parts == parts {
            return;
        }
        self.part_end.cancel();
        self.parts = parts;
        if self.is_playing {
            let position = self.position;
            let placed = self.placed(position);
            if placed != position {
                self.go_to(placed);
            }
        }
    }

    /// `position`, or the start of the next part when no part holds it.
    fn placed(&mut self, position: f64) -> f64 {
        let holds = |cut: &Cut| (cut.start..cut.stop).contains(&position);
        if self.parts.get(self.part).is_some_and(holds) {
            return position;
        }
        if let Some(part) = self.parts.iter().position(holds) {
            self.part = part;
            return position;
        }
        let next = self.parts.iter().position(|cut| cut.start >= position);
        self.part = next.unwrap_or(0);
        self.parts.get(self.part).map_or(position, |cut| cut.start)
    }

    /// Play from where it is.
    ///
    /// # Errors
    ///
    /// There is no player to be had.
    pub fn play(&mut self) -> Result<(), String> {
        let Some((path, _)) = &self.source else {
            return Ok(());
        };
        let path = path_text(path).into_owned();
        let position = self.position;
        let placed = self.placed(position);
        self.make_engine()?;
        let Some(engine) = &self.engine else {
            return Ok(());
        };
        self.is_playing = true;
        match self.player {
            Player::Empty => {
                self.position = placed;
                self.player = Player::Opening;
                let profile = AudioCacheProfile::Podcast;
                engine.load_audio_paused(&path, TargetSource::Person, profile, true);
            }
            Player::Opening => self.position = placed,
            Player::Open => {
                if placed != position {
                    self.go_to(placed);
                }
                if let Some(engine) = &self.engine {
                    engine.play();
                }
            }
        }
        Ok(())
    }

    fn make_engine(&mut self) -> Result<(), String> {
        if self.engine.is_some() {
            return Ok(());
        }
        let signal = Rc::clone(&self.signal);
        let engine = MpvBackend::new_preview(move |event| signal(Signal::Player(event)));
        let engine = engine.map_err(|error| error.to_string())?;
        if let Some(output) = &self.output {
            engine.set_audio_output(output);
        }
        self.engine = Some(engine);
        self.filter();
        Ok(())
    }

    /// Stay where it is.
    pub fn pause(&mut self) {
        self.is_playing = false;
        self.part_end.cancel();
        if let Some(engine) = &self.engine {
            engine.pause();
        }
    }

    /// Go on from the second `position`; where only parts are heard, from the
    /// one it is in or the next. Gives where it went.
    pub fn seek(&mut self, position: f64) -> f64 {
        let placed = self.placed(position);
        self.go_to(placed);
        placed
    }

    fn go_to(&mut self, position: f64) {
        self.part_end.cancel();
        self.position = position;
        if self.player == Player::Open
            && let Some(engine) = &self.engine
        {
            self.sought = Some(Instant::now());
            engine.seek_absolute(position);
        }
    }

    /// Let `effects` be heard, as it plays.
    ///
    /// # Errors
    ///
    /// The noise reduction chosen is not installed: all else is heard.
    pub fn set_effects(&mut self, effects: &Effects) -> Result<(), Error> {
        let refusal = preview_filters(effects).err();
        let mut effects = effects.clone();
        if refusal.is_some() {
            effects.noise = None;
        }
        if self.effects != effects {
            self.effects = effects;
            if live(&self.filtered) == live(&self.effects) {
                self.send_live();
            } else {
                self.filter();
            }
        }
        refusal.map_or(Ok(()), Err)
    }

    /// Make the filters again.
    fn filter(&mut self) {
        let Some(engine) = &self.engine else {
            return;
        };
        match preview_filters(&self.effects) {
            Ok(filters) => engine.set_audio_filters(&filters),
            Err(error) => log::warn!("the effects are not heard: {error}"),
        }
        engine.set_speed(self.effects.speed);
        self.filtered = self.effects.clone();
    }

    /// Bring the running filters to the volume, strength and speed wanted.
    fn send_live(&self) {
        let Some(engine) = &self.engine else {
            return;
        };
        engine.set_speed(self.effects.speed);
        if self.effects.volume != self.filtered.volume {
            let volume = self.effects.volume.to_string();
            engine.command_audio_filter(PREVIEW_VOLUME, "volume", &volume);
        }
        let strength = |effects: &Effects| effects.noise.map(|noise| (noise.model, noise.strength));
        let wanted = strength(&self.effects);
        if let Some((model, strength)) = wanted.filter(|_| wanted != strength(&self.filtered)) {
            engine.set_noise_strength(model, strength);
        }
    }

    /// The outputs the sound can go to, as the player's name and the words for
    /// a person; the first is the system's choice.
    ///
    /// # Errors
    ///
    /// There is no player to be had.
    pub fn outputs(&mut self) -> Result<Vec<(String, String)>, String> {
        self.make_engine()?;
        let outputs = self.engine.as_ref().map(MpvBackend::audio_outputs);
        Ok(outputs.unwrap_or_default())
    }

    /// Send the sound to the output of this name.
    pub fn set_output(&mut self, name: String) {
        if let Some(engine) = &self.engine {
            engine.set_audio_output(&name);
        }
        self.output = Some(name);
    }

    /// Follow the player. Gives what changed on screen.
    pub fn handle(&mut self, signal: Signal) -> Option<News> {
        match signal {
            Signal::PartEnded => self.end_part(),
            Signal::Player(PlayerEvent::FileLoaded(_)) if self.player == Player::Opening => {
                self.start();
                None
            }
            Signal::Player(PlayerEvent::Seeked(_)) => {
                self.sought = None;
                // A seek makes the filters again as they were first made.
                self.send_live();
                None
            }
            Signal::Player(PlayerEvent::PositionChanged(position)) => self.moved(position),
            Signal::Player(PlayerEvent::EndFile(reason)) if self.player != Player::Empty => {
                self.ended(reason)
            }
            Signal::Player(_) => None,
        }
    }

    /// The file is open.
    fn start(&mut self) {
        self.player = Player::Open;
        let Some(engine) = &self.engine else {
            return;
        };
        if let Some((_, stream)) = &self.source
            && !engine.select_audio_stream(*stream)
        {
            log::warn!("the player does not have track {stream}");
        }
        if self.position > 0.0 {
            self.sought = Some(Instant::now());
            engine.seek_absolute(self.position);
        }
        if self.is_playing {
            engine.play();
        }
    }

    fn moved(&mut self, position: f64) -> Option<News> {
        let is_stale = self.sought.is_some_and(|at| at.elapsed() < SEEK_SETTLES);
        if self.player != Player::Open || !self.is_playing || is_stale {
            return None;
        }
        self.sought = None;
        self.position = position;
        if let Some(part) = self.parts.get(self.part) {
            let left = (part.stop - position) / self.effects.speed;
            if left < PART_ENDS_SOON && !self.part_end.is_pending() {
                let signal = Rc::clone(&self.signal);
                let left = Duration::from_secs_f64(left.max(0.0));
                self.part_end.arm(left, move || signal(Signal::PartEnded));
            }
        }
        Some(News::Position(position))
    }

    fn end_part(&mut self) -> Option<News> {
        if !self.is_playing || self.player != Player::Open {
            return None;
        }
        self.part += 1;
        if let Some(next) = self.parts.get(self.part) {
            let start = next.start;
            self.go_to(start);
            return Some(News::Position(start));
        }
        self.pause();
        self.part = 0;
        let first = self.parts.first().map_or(0.0, |cut| cut.start);
        self.go_to(first);
        Some(News::PartsEnded)
    }

    fn ended(&mut self, reason: EndReason) -> Option<News> {
        let told = match reason {
            EndReason::Eof => {
                self.player = Player::Empty;
                if self.parts.get(self.part + 1).is_some() {
                    // The part reached the end of the file, others come before.
                    self.part += 1;
                    self.position = self.parts[self.part].start;
                    return match self.play() {
                        Ok(()) => Some(News::Position(self.position)),
                        Err(problem) => Some(News::Failed(problem)),
                    };
                }
                self.is_playing = false;
                self.part = 0;
                self.position = self.parts.first().map_or(0.0, |cut| cut.start);
                return Some(if self.parts.is_empty() {
                    News::Ended
                } else {
                    News::PartsEnded
                });
            }
            EndReason::AudioOutputFailed => i18n(
                "Sound could not start. Check that your speakers or headphones are connected, or choose another audio output in the menu.",
            ),
            EndReason::Error | EndReason::Unknown(_) => i18n("This file could not be played."),
            // The answer to this window's own request.
            EndReason::Stop | EndReason::Quit | EndReason::Redirect => return None,
        };
        self.close_file();
        Some(News::Failed(told))
    }
}

/// What the filters have to be made again for.
fn live(effects: &Effects) -> (Effects, Option<(NoiseModel, Option<u8>)>) {
    let made_again = Effects {
        volume: 1.0,
        speed: 1.0,
        noise: None,
        ..effects.clone()
    };
    let noise = effects.noise.map(|noise| (noise.model, noise.voice_only));
    (made_again, noise)
}
