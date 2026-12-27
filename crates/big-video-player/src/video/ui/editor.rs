//! The editor: one video of the converter's list in a window of its own,
//! changed while it plays. The list takes every change at once, so there is
//! nothing to save. `crop` is where the picture is cut, `picture` makes mpv
//! show the changes, and `side` has the tools beside it; marking the parts is
//! the cutting screen's.

mod crop;
mod crop_frame;
mod crop_pane;
mod layout;
mod pauses;
mod picture;
mod side;

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use big_converter_ui::{Key, Named, OnlyWindow, PauseAct, Search, SearchNews, show_keys};
use big_gtk_kit::timer::OnceTimer;
use big_media_convert::{Brightness, Cancel, Crop, Error, Look, VideoSource};
use big_media_data::i18n::gettext_noop;
use big_media_runtime::app::close_after_writes;
use big_media_runtime::audio_effects::present_equalizer;
use big_media_runtime::playback_shortcuts::ShortcutKeys;
use big_media_widgets::time::playback_time;
use big_relm4_components::task::spawn_blocking_result;
use big_video_converter::{EditRequest, Edited, Edits};
use gtk::{gdk, gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};

use self::crop::Grip;
use self::layout::Parts;
use self::pauses::Finder;
use self::picture::Picture;
use self::side::{Shown, Side, Tool};
use crate::i18n::i18n;
use crate::player::mpv_backend::{EndReason, MpvBackend, PlayerEvent, TargetSource};
use crate::settings::{Settings, keys};
use crate::video::keybindings::{SHORTCUTS, build_single_key_map, resolve_accels};
use crate::video::ui::preferences::{apply_picture_preferences, mpv_options};
use crate::video::ui::video_shell::cutting::CutAction;
use crate::video::ui::video_shell::cutting::closer::SoundSource;
use crate::video::ui::video_shell::cutting::marking::Marking;
use crate::video::ui::video_shell::cutting::marks::Marks;
use crate::video::ui::video_shell::dialogs::video_still;
use crate::video::ui::video_shell::edits::Rectangle;
use crate::video::ui::video_shell::keyboard::{
    activate_on_space, arrow_direction, cutting_action, playback_action,
};
use crate::video::ui::video_shell::playback::{toggle_play, unplayable_text};
use crate::video::ui::video_shell::render::{Screen, ScreenOptions};

const DEFAULT_SIZE: (i32, i32) = (1200, 760);
const LEAST_SIZE: (i32, i32) = (440, 480);
/// mpv takes a change of several properties one by one.
const SETTLED: Duration = Duration::from_millis(60);
/// A slider moved on is told to the list once it rests.
const RESTED: Duration = Duration::from_millis(300);
/// The rows of a tool hand mpv what was last typed this late at most.
const ROWS_WAIT: Duration = Duration::from_millis(450);

/// What the window's keys do, beside those of the video.
const KEYS: [Key; 3] = [
    ("window.close", ("<Control>w", gettext_noop("Close"))),
    ("window.close", ("<Control>q", gettext_noop("Close"))),
    (
        "win.show-shortcuts",
        ("<Control>question", gettext_noop("Keyboard Shortcuts")),
    ),
];

const NAMED: [Named; 8] = [
    ("i", gettext_noop("Mark From Here")),
    ("o", gettext_noop("Up to Here")),
    ("Delete", gettext_noop("Unmark the Chosen Part")),
    ("<Control>z", gettext_noop("Undo")),
    ("<Control><Shift>z", gettext_noop("Redo")),
    ("Escape", gettext_noop("Leave the Tool")),
    ("<Control>w", gettext_noop("Close")),
    ("<Control>question", gettext_noop("Keyboard Shortcuts")),
];

thread_local! {
    static OPEN: OnlyWindow<Input> = const { OnlyWindow::new() };
}

/// Change the video of `request` in the window that `app` has for it, in the
/// place of the one changed there before.
pub(crate) fn open(app: &gtk::Application, request: EditRequest) {
    let (window, input) = OPEN.with(OnlyWindow::get).unwrap_or_else(|| {
        let content = Editor::builder().launch(()).detach();
        OPEN.with(|open| open.open(app, content, "big-video-editor", &KEYS))
    });
    let _ = input.send(Input::Open(Box::new(request)));
    // mpv is there once the window is.
    window.present();
}

#[derive(Debug)]
enum Input {
    Open(Box<EditRequest>),
    Player(PlayerEvent),
    EngineFailed(String),
    Cut(CutAction),

    Turn {
        is_right: bool,
    },
    Mirror(bool),
    Use(Tool),
    /// From a tool to the list of them.
    Back,
    /// Show the video without its colors, effects and sound.
    Compare(bool),
    Steady(bool),
    ChooseEqualizer,
    Equalizer([f64; 10]),
    SoundDelay(f64),

    /// The shape to keep, width by height; any without one.
    Shape(Option<f64>),
    /// The frame was dragged here, and maybe let go.
    Crop(Rectangle, bool),
    /// Leave out this many pixels of one side.
    CropSide(Grip, i64),
    UncropPicture,
    FindBorders,
    Borders(Result<Option<Crop>, Error>),

    Pauses(PauseAct),

    /// mpv has all of what the rows of a tool changed.
    Settled,
    Report,
    Undo,
    Redo,
    /// Back to the video as it came.
    Clear,
    /// The window changed size.
    Relayout,

    Close {
        shows_list: bool,
    },
    Closed,
    /// The list takes no more changes.
    Over,
}

struct Editor {
    root: adw::ApplicationWindow,
    parts: Parts,
    screen: Screen,
    picture: Picture,
    marking: Marking,
    side: Side,
    request: Option<EditRequest>,
    /// What the list has.
    reported: Edits,
    /// The marks are those of the video that plays.
    is_loaded: bool,
    is_playing: bool,
    /// Held on the last picture of the video.
    is_ended: bool,
    /// Its colors, effects and sound are left out to compare.
    is_plain: bool,
    /// The shape the crop keeps.
    ratio: Option<f64>,
    /// The picture without its black borders, once they were found.
    borderless: Option<Crop>,
    /// Stops looking for black borders.
    looking: Option<Arc<Cancel>>,
    pauses: Finder,
    equalizer: glib::WeakRef<gtk::Window>,
    settling: OnceTimer,
    resting: OnceTimer,
    closing: OnceTimer,
    input: relm4::Sender<Input>,
    /// Takes what a search for pauses tells from its own thread.
    searched: relm4::Sender<(Search, SearchNews)>,
}

impl Component for Editor {
    type Init = ();
    type Input = Input;
    type Output = ();
    type CommandOutput = (Search, SearchNews);
    type Root = adw::ApplicationWindow;
    type Widgets = ();

    fn init_root() -> Self::Root {
        adw::ApplicationWindow::builder()
            .title(i18n("Edit Video"))
            .default_width(DEFAULT_SIZE.0)
            .default_height(DEFAULT_SIZE.1)
            .width_request(LEAST_SIZE.0)
            .height_request(LEAST_SIZE.1)
            .build()
    }

    fn init((): (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let input = sender.input_sender().clone();
        let settings = Settings::for_video();
        let provider = big_gtk_kit::css::provider();
        provider.load_from_resource(&format!(
            "{}/style.css",
            crate::config::video::RESOURCE_PREFIX
        ));
        big_gtk_kit::css::add_provider_for_widget_lifetime(
            &root,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let act: Rc<dyn Fn(CutAction)> = Rc::new({
            let input = input.clone();
            move |action| _ = input.send(Input::Cut(action))
        });
        let marking = Marking::new(&act);
        marking.tray.hide_steps_back();
        let side = Side::new(&input);
        let screen = Screen::new();
        let parts = layout::build(&root, &screen, &side.root, &marking.tray.root, &input);
        bring_up(&root, &screen, &parts, &settings, &input);
        add_actions(&root, &settings, &input);
        follow_keys(&root, &side.root, &settings, &input);
        for beside in [
            marking.tray.root.upcast_ref::<gtk::Widget>(),
            parts.picture.upcast_ref(),
        ] {
            leave_keys_to_video(beside);
        }
        root.connect_close_request({
            let input = input.clone();
            move |_| {
                let _ = input.send(Input::Close { shows_list: false });
                glib::Propagation::Stop
            }
        });
        root.connect_default_height_notify({
            let input = input.clone();
            move |_| _ = input.send(Input::Relayout)
        });
        let model = Self {
            root,
            parts,
            screen,
            picture: Picture::new(&settings),
            marking,
            side,
            request: None,
            reported: Edits::NONE,
            is_loaded: false,
            is_playing: false,
            is_ended: false,
            is_plain: false,
            ratio: None,
            borderless: None,
            looking: None,
            pauses: Finder::default(),
            equalizer: glib::WeakRef::new(),
            settling: OnceTimer::new(),
            resting: OnceTimer::new(),
            closing: OnceTimer::new(),
            input,
            searched: sender.command_sender().clone(),
        };
        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, message: Input, _: ComponentSender<Self>, _: &Self::Root) {
        match message {
            Input::Open(request) => self.open(*request),
            Input::Player(event) => self.follow(event),
            Input::EngineFailed(message) => self.parts.notice.show(&message),
            Input::Closed => self.end(),
            Input::Over => {
                let request = self.request.as_ref();
                if request.is_some_and(|request| request.over.is_cancelled()) {
                    self.close();
                }
            }
            Input::Close { shows_list } => {
                self.close();
                if let Some(app) = self.root.application().filter(|_| shows_list) {
                    big_video_converter::open(&app, open, &[]);
                }
            }
            Input::Relayout => self.fit_tray(),
            _ if !self.is_loaded => {}
            Input::Cut(CutAction::Undo) | Input::Undo => self.step_back(CutAction::Undo),
            Input::Cut(CutAction::Redo) | Input::Redo => self.step_back(CutAction::Redo),
            Input::Cut(action) => self.cut(action),
            Input::Settled => {
                if self.take_rows() {
                    self.show_edits();
                }
            }
            Input::Report => self.report(),
            Input::Pauses(act) => self.act_on_pauses(act),
            message => {
                if let Some(mpv) = self.mpv() {
                    self.change(message, &mpv);
                }
            }
        }
    }

    fn update_cmd(
        &mut self,
        (search, news): Self::CommandOutput,
        _: ComponentSender<Self>,
        _: &Self::Root,
    ) {
        if self.pauses.search.hear(search, news) {
            self.take_pauses_out();
        }
        self.show_pauses();
    }
}

impl Editor {
    fn mpv(&self) -> Option<Arc<MpvBackend>> {
        self.screen.mpv.borrow().clone()
    }

    fn open(&mut self, request: EditRequest) {
        self.closing.cancel();
        let input = self.input.clone();
        request
            .over
            .connect_cancelled_local(move |_| _ = input.send(Input::Over));
        let is_same = self.request.as_ref().is_some_and(|open| {
            open.video.path == request.video.path && self.reported == request.video.edits
        });
        if is_same {
            self.request = Some(request);
            return;
        }
        self.finish_changes();
        self.leave_tool();
        self.is_loaded = false;
        self.borderless = None;
        self.pauses.turn_to(None);
        self.marking.close();
        let name = request.video.path.file_name().unwrap_or_default();
        let name = name.to_string_lossy().into_owned();
        self.parts.title.set_title(&name);
        self.parts.title.set_subtitle("");
        self.side.name(&name, "");
        self.side.show(&Edits::NONE, None);
        self.show_steps();
        if let Some(mpv) = self.mpv() {
            self.picture.clear(&mpv);
            if let Some(start) = self.screen.start.take() {
                start();
            }
            mpv.pause();
            let path = big_media_engines::url::path_text(&request.video.path);
            mpv.load_file(&path, TargetSource::Person);
        }
        self.request = Some(request);
    }

    /// Reflect what happens in mpv.
    fn follow(&mut self, event: PlayerEvent) {
        let Some(mpv) = self.mpv() else {
            return;
        };
        match event {
            PlayerEvent::FileLoaded(_) => self.loaded(&mpv),
            PlayerEvent::VideoChanged if self.is_loaded => self.video_changed(&mpv),
            PlayerEvent::DurationChanged(seconds) if self.is_loaded => {
                self.marking.marks.set_duration(seconds);
                self.marking.show(mpv.get_position());
            }
            PlayerEvent::PositionChanged(position) => {
                if self.is_ended && !mpv.eof_reached() {
                    self.is_ended = false;
                    self.marking.tray.set_paused(!self.is_playing);
                }
                self.marking.follow(position, self.is_playing, Some(&mpv));
            }
            PlayerEvent::Seeked(position) => {
                self.marking.seek_landed();
                self.marking.follow(position, self.is_playing, Some(&mpv));
            }
            PlayerEvent::PauseChanged(is_paused) => {
                self.is_playing = !is_paused;
                self.marking.tray.set_paused(is_paused || self.is_ended);
            }
            PlayerEvent::EndFile(reason) => self.ended(reason, &mpv),
            _ => {}
        }
    }

    fn loaded(&mut self, mpv: &MpvBackend) {
        let Some(request) = &self.request else {
            return;
        };
        self.parts.notice.withdraw(&unplayable_text());
        let duration = mpv.get_duration();
        let duration = if duration.is_finite() { duration } else { 0.0 };
        self.marking.marks = Marks::of(request.video.edits.clone(), duration);
        self.reported = self.marking.marks.edits();
        self.is_ended = false;
        self.is_loaded = true;
        if duration > 0.0 {
            self.side
                .name(&self.parts.title.title(), &playback_time(duration));
            let tracks = mpv.get_track_list();
            self.pauses
                .turn_to(SoundSource::playing(&request.video.path, &tracks));
            self.marking.open(&request.video.path, Some(mpv));
            self.marking.tray.set_paused(!self.is_playing);
            self.marking.tray.measure_names();
            self.marking.show(0.0);
            if request.position > 0.0 {
                self.marking.seek(request.position.min(duration), Some(mpv));
            }
        }
        self.video_changed(mpv);
    }

    fn ended(&mut self, reason: EndReason, mpv: &MpvBackend) {
        if mpv.eof_reached() {
            self.is_ended = true;
            self.marking.end_playback(mpv.get_position(), Some(mpv));
            self.marking.tray.set_paused(true);
        }
        match reason {
            EndReason::Error => self.parts.notice.show(&unplayable_text()),
            EndReason::AudioOutputFailed => {
                let notice = EndReason::audio_output_failed_notice();
                self.parts.notice.show(&notice);
            }
            _ => {}
        }
    }

    /// The first picture tells its size; from then on it is the rows of a tool
    /// that change something.
    fn video_changed(&mut self, mpv: &MpvBackend) {
        if self.picture.measure(mpv) {
            self.show_edits();
        } else if !self.is_plain {
            let input = self.input.clone();
            self.settling
                .arm(SETTLED, move || _ = input.send(Input::Settled));
        }
    }

    /// Mark parts, or play.
    fn cut(&mut self, action: CutAction) {
        let mpv = self.mpv();
        let mpv = mpv.as_deref();
        match action {
            CutAction::TogglePlay => {
                if let Some(mpv) = mpv {
                    toggle_play(mpv);
                }
            }
            CutAction::Reached => {
                let position = mpv.map_or(0.0, MpvBackend::get_position);
                self.marking.follow(position, self.is_playing, mpv);
            }
            CutAction::Seek(time) => self.marking.seek(time, mpv),
            CutAction::Relayout => self.fit_tray(),
            action => {
                // The strip stays under the hand that drags it.
                let is_dragging = matches!(action, CutAction::MoveEdge { .. });
                if let Some(position) = self.marking.change(action, mpv) {
                    self.marking.show(position);
                    self.show_steps();
                    if !is_dragging {
                        self.fit_tray();
                    }
                } else {
                    self.leave_tool();
                    self.show_edits();
                }
            }
        }
    }

    fn fit_tray(&self) {
        let height = self.root.height();
        self.marking.tray.fit(self.marking.doing, height);
    }

    /// Undo a step, or do it again.
    fn step_back(&mut self, action: CutAction) {
        let Some(mpv) = self.mpv() else {
            return;
        };
        self.take_rows();
        if let Some(position) = self.marking.change(action, Some(&mpv)) {
            self.marking.show(position);
        }
        self.show_other_edits(&mpv);
    }

    /// Show edits that the open tool did not make.
    fn show_other_edits(&mut self, mpv: &Arc<MpvBackend>) {
        self.close_equalizer();
        self.ratio = None;
        self.show_edits();
        // Its rows read mpv as they are made.
        let open = self.side.open().map(|open| open.tool);
        if let Some(tool) = open.filter(|tool| !matches!(tool, Tool::Crop | Tool::Pauses)) {
            self.use_tool(tool, mpv);
            self.show_edits();
        }
    }

    fn use_tool(&mut self, tool: Tool, mpv: &Arc<MpvBackend>) {
        self.is_plain = false;
        self.ratio = None;
        let shown = Shown {
            mpv,
            transform: &self.picture.transform,
            edits: &self.marking.marks.edits(),
            still: video_still(self.screen.stack.overlay()),
        };
        self.side.use_tool(tool, &shown);
    }

    fn leave_tool(&mut self) {
        self.close_equalizer();
        self.stop_looking();
        self.is_plain = false;
        self.side.leave_tool();
    }

    fn close_equalizer(&self) {
        if let Some(window) = self.equalizer.upgrade() {
            window.close();
        }
    }

    fn stop_looking(&mut self) {
        if let Some(cancel) = self.looking.take() {
            cancel.cancel();
        }
    }

    /// Change what is no mark, or how it is shown.
    fn change(&mut self, message: Input, mpv: &Arc<MpvBackend>) {
        self.take_rows();
        let marks = &mut self.marking.marks;
        match message {
            Input::Turn { is_right } => {
                marks.edit(None, |edits| edits.turn_by_quarter(is_right));
            }
            Input::Mirror(is_mirrored) => {
                marks.edit(None, |edits| edits.is_mirrored = is_mirrored);
            }
            Input::Steady(is_steady) => {
                marks.edit(None, |edits| edits.look.is_steady = is_steady);
            }
            Input::SoundDelay(seconds) => marks.edit(Some("delay"), |edits| {
                edits.sound_delay = (seconds * 100.0).round() / 100.0;
            }),
            Input::Equalizer(gains) => marks.edit(Some("equalizer"), |edits| {
                edits.equalizer = (gains != [0.0; 10]).then_some(gains);
            }),
            Input::Clear => {
                marks.clear();
                self.marking.show(mpv.get_position());
                self.show_other_edits(mpv);
                return;
            }
            Input::ChooseEqualizer => {
                let gains = marks.edits().equalizer.unwrap_or_default();
                self.choose_equalizer(gains);
                return;
            }
            Input::Use(tool) => self.use_tool(tool, mpv),
            Input::Back => self.leave_tool(),
            Input::Compare(is_plain) => {
                self.is_plain = is_plain;
                self.side.set_changing(!is_plain);
            }
            message => {
                self.crop(message);
                return;
            }
        }
        self.show_edits();
    }

    fn choose_equalizer(&self, gains: [f64; 10]) {
        let input = self.input.clone();
        let window = present_equalizer(&self.root, gains, move |gains| {
            let _ = input.send(Input::Equalizer(gains));
        });
        if let Some(window) = window {
            self.equalizer.set(Some(&window));
        }
    }

    fn crop(&mut self, message: Input) {
        let edits = self.marking.marks.edits();
        let Some(seen) = self.picture.seen(&edits) else {
            return;
        };
        let inside = seen.shown(edits.crop);
        match message {
            Input::Shape(ratio) => {
                self.ratio = ratio;
                let shaped =
                    ratio.map_or(inside, |ratio| seen.shaped(ratio, inside, self.borderless));
                self.crop_to(None, seen.crop(shaped));
            }
            Input::Crop(dragged, false) => {
                if let Some(pane) = self.side.crop_pane() {
                    pane.show(seen, dragged, self.ratio);
                }
            }
            Input::Crop(dragged, true) => self.crop_to(None, seen.crop(dragged)),
            Input::CropSide(grip, taken) => {
                self.ratio = None;
                let by = seen.pull_to_leave_out(inside, grip, taken);
                let dragged = seen.dragged(inside, grip, by, None);
                self.crop_to(grip.level(), seen.crop(dragged));
            }
            Input::UncropPicture => {
                self.ratio = None;
                self.crop_to(None, None);
            }
            Input::FindBorders => self.find_borders(),
            Input::Borders(found) => self.borders_found(found),
            _ => {}
        }
    }

    fn crop_to(&mut self, level: Option<&'static str>, crop: Option<Crop>) {
        self.marking.marks.edit(level, |edits| edits.crop = crop);
        self.show_edits();
    }

    fn find_borders(&mut self) {
        let (Some(request), Some(pane)) = (&self.request, self.side.crop_pane()) else {
            return;
        };
        pane.tell_borders(&i18n("Looking for them…"), true);
        let (path, cancel) = (request.video.path.clone(), Arc::new(Cancel::default()));
        self.looking = Some(Arc::clone(&cancel));
        let input = self.input.clone();
        spawn_blocking_result(
            move || VideoSource::open(&path, &cancel)?.without_borders(&cancel),
            move |found| _ = input.send(Input::Borders(found)),
        );
    }

    fn borders_found(&mut self, found: Result<Option<Crop>, Error>) {
        // The person left the tool, or the video.
        if self.looking.take().is_none() {
            return;
        }
        let told = match found {
            Ok(Some(inside)) => {
                self.ratio = None;
                self.borderless = Some(inside);
                self.crop_to(None, Some(inside));
                String::new()
            }
            Ok(None) => i18n("This video has none"),
            Err(error) => i18n("Its black borders could not be found: {problem}")
                .replace("{problem}", &error.to_string()),
        };
        if let Some(pane) = self.side.crop_pane() {
            pane.tell_borders(&told, false);
        }
    }

    fn act_on_pauses(&mut self, act: PauseAct) {
        match act {
            PauseAct::Find => self.find_pauses(),
            PauseAct::Cancel => self.pauses.search.stop(),
            PauseAct::Undo => {
                let taken = std::mem::take(&mut self.pauses.taken);
                self.marking.marks.take_out(&[], &taken);
                self.show_marks();
            }
            PauseAct::Length(least) => {
                self.pauses.least = least;
                self.take_pauses_out();
            }
            PauseAct::Sensitivity(level) => {
                let is_asked_for =
                    self.pauses.search.is_searching() || self.pauses.search.speech().is_some();
                self.pauses.sensitivity = level;
                if is_asked_for {
                    self.find_pauses();
                }
            }
        }
        self.show_pauses();
    }

    fn find_pauses(&mut self) {
        let Some(sound) = &self.pauses.sound else {
            return;
        };
        let seconds = Some(self.marking.marks.duration());
        let searched = self.searched.clone();
        self.pauses.search.find(
            sound.path.clone(),
            format!("a:{}", sound.track),
            seconds.filter(|seconds| *seconds > 0.0),
            self.pauses.sensitivity,
            move |search, news| _ = searched.send((search, news)),
        );
    }

    /// Have the pauses found leave the video, in place of those that left it
    /// before.
    fn take_pauses_out(&mut self) {
        let before = std::mem::take(&mut self.pauses.taken);
        let duration = self.marking.marks.duration();
        let pauses = self.pauses.leaving(duration).to_vec();
        let taken = self.marking.marks.take_out(&pauses, &before);
        // Left out when the video was edited before, they are its pauses all
        // the same.
        self.pauses.taken = if taken.is_empty() { pauses } else { taken };
        self.show_marks();
    }

    /// Show marks that the tray did not make.
    fn show_marks(&mut self) {
        let position = self.mpv().map_or(0.0, |mpv| mpv.get_position());
        self.marking.show(position);
        self.show_steps();
        self.fit_tray();
    }

    fn show_pauses(&self) {
        self.side
            .show_pauses(&self.pauses, &self.marking.marks.leaving());
    }

    /// Take the light and the colors from mpv, where the rows of a tool changed
    /// them. Returns whether they had.
    fn take_rows(&mut self) -> bool {
        self.settling.cancel();
        let changed = self
            .mpv()
            .filter(|_| !self.is_plain)
            .and_then(|mpv| self.picture.changed(&mpv));
        let Some((look, brightness, level)) = changed else {
            return false;
        };
        self.marking.marks.edit(level, |edits| {
            edits.look = look;
            edits.brightness = brightness;
        });
        true
    }

    /// Show the changes in the picture and beside it, and tell them to the list
    /// once they rest.
    fn show_edits(&mut self) {
        let Some(mpv) = self.mpv() else {
            return;
        };
        let edits = self.marking.marks.edits();
        let seen = self.picture.seen(&edits);
        let is_cropping = self.side.crop_pane().is_some();
        let mut shown = edits.clone();
        if is_cropping {
            shown.crop = None;
        }
        if self.is_plain {
            shown.look = Look::NONE;
            shown.brightness = Brightness::AsWritten;
            shown.sound_delay = 0.0;
            shown.equalizer = None;
        }
        self.picture.show(shown, &mpv);
        self.side.show(&edits, seen);
        self.parts.crop_frame.set_visible(is_cropping);
        if let Some(seen) = seen {
            let inside = seen.shown(edits.crop);
            let around = if is_cropping { seen.whole() } else { inside };
            self.parts.picture.set_ratio(seen.ratio(around) as f32);
            if let Some(pane) = self.side.crop_pane() {
                self.parts.crop_frame.show(seen, inside, self.ratio);
                pane.show(seen, inside, self.ratio);
            }
        }
        self.show_steps();
    }

    /// Whether there are steps to go back or forth and a video left to convert.
    fn show_steps(&self) {
        let marks = &self.marking.marks;
        let parts = &self.parts;
        parts.undo.set_sensitive(self.is_loaded && marks.can_undo());
        parts.redo.set_sensitive(self.is_loaded && marks.can_redo());
        parts
            .finish
            .set_sensitive(!self.is_loaded || !marks.leave_nothing());
        self.show_pauses();
        if self.is_loaded {
            let input = self.input.clone();
            self.resting
                .arm(RESTED, move || _ = input.send(Input::Report));
        }
    }

    /// Tell the list what changed. Marks that leave no video wait until they
    /// leave one.
    fn report(&mut self) {
        self.resting.cancel();
        if self.marking.marks.leave_nothing() {
            return;
        }
        let edits = self.marking.marks.edits();
        if edits != self.reported
            && let Some(request) = &self.request
        {
            (request.changed)(Edited {
                edits: edits.clone(),
                ..request.video.clone()
            });
            self.reported = edits;
        }
        let told = if self.reported == Edits::NONE {
            String::new()
        } else {
            i18n("Changes saved")
        };
        self.parts.title.set_subtitle(&told);
    }

    fn finish_changes(&mut self) {
        if self.is_loaded {
            self.take_rows();
            self.report();
        }
    }

    fn close(&mut self) {
        if self.closing.is_pending() {
            return;
        }
        self.stop_looking();
        self.close_equalizer();
        self.root.set_visible(false);
        if let Some(mpv) = self.mpv() {
            mpv.pause();
        }
        let input = self.input.clone();
        let wait = if self.side.open().is_some() {
            ROWS_WAIT
        } else {
            Duration::ZERO
        };
        self.closing
            .arm(wait, move || _ = input.send(Input::Closed));
    }

    fn end(&mut self) {
        self.finish_changes();
        if let Some(request) = self.request.take() {
            (request.closed)();
        }
        close_after_writes(&self.root);
    }
}

/// Have mpv come up on `screen` once `root` is realized, and go with it.
fn bring_up(
    root: &adw::ApplicationWindow,
    screen: &Screen,
    parts: &Parts,
    settings: &Settings,
    input: &relm4::Sender<Input>,
) {
    let (events, heard) = async_channel::bounded::<PlayerEvent>(32);
    let told = input.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = heard.recv().await {
            if told.send(Input::Player(event)).is_err() {
                break;
            }
        }
    });
    let failed = input.clone();
    let preferences = settings.clone();
    screen.wire(
        root,
        ScreenOptions {
            custom_mpv_options: mpv_options(settings),
            audio_output: settings.get_string(keys::AUDIO_OUTPUT),
            render_mode: settings.get_string(keys::RENDER_MODE),
            notice: parts.notice.clone(),
            events,
            prepare: Box::new(move |mpv| {
                mpv.set_volume_max(i64::from(preferences.volume_max_percent()));
                mpv.set_volume(preferences.video_volume_percent());
                apply_picture_preferences(mpv, &preferences);
                mpv.set_save_position(false);
                mpv.set_sub_visibility(false);
                mpv.hold_at_end(true);
                mpv.follow_changes();
            }),
            failed: Box::new(move |message| _ = failed.send(Input::EngineFailed(message))),
        },
    );
    let playing = Rc::clone(&screen.mpv);
    root.connect_unrealize(move |_| {
        if let Some(mpv) = playing.borrow().as_ref() {
            mpv.shutdown_audio();
        }
    });
}

fn add_actions(root: &adw::ApplicationWindow, settings: &Settings, input: &relm4::Sender<Input>) {
    let (settings, input) = (settings.clone(), input.clone());
    root.add_action_entries([
        gio::ActionEntry::builder("clear")
            .activate(move |_: &adw::ApplicationWindow, _, _| _ = input.send(Input::Clear))
            .build(),
        gio::ActionEntry::builder("show-shortcuts")
            .activate(move |root: &adw::ApplicationWindow, _, _| {
                let playback =
                    resolve_accels(SHORTCUTS, &settings.get_string(keys::CUSTOM_KEYBINDINGS));
                let playback = playback
                    .iter()
                    .filter(|(shortcut, _)| playback_action(shortcut.action).is_some())
                    .map(|(shortcut, accel)| (accel.as_str(), shortcut.display_name));
                show_keys(root, playback.chain(NAMED));
            })
            .build(),
    ]);
}

/// The keys the video is played and marked with, where what has the focus has
/// no use for them. In the tools the arrows move between the controls.
fn follow_keys(
    root: &adw::ApplicationWindow,
    side: &impl IsA<gtk::Widget>,
    settings: &Settings,
    input: &relm4::Sender<Input>,
) {
    let shortcuts = ShortcutKeys::new(settings.clone(), build_single_key_map);
    let side = side.upcast_ref().downgrade();
    let input = input.clone();
    let press = Rc::new(
        move |focus: Option<&gtk::Widget>, key: gdk::Key, state: gdk::ModifierType| {
            if matches!(key, gdk::Key::space | gdk::Key::KP_Space)
                && focus.is_some_and(activate_on_space)
            {
                return glib::Propagation::Stop;
            }
            let is_in_tools = side
                .upgrade()
                .is_some_and(|side| focus.is_some_and(|focus| focus.is_ancestor(&side)));
            let message = cutting_action(key, state).map(Input::Cut).or_else(|| {
                let is_free = arrow_direction(key).is_none() || !is_in_tools;
                let action = shortcuts.action_for(key, state).filter(|_| is_free)?;
                playback_action(&action).map(Input::Cut)
            });
            let Some(message) = message else {
                return glib::Propagation::Proceed;
            };
            let _ = input.send(message);
            glib::Propagation::Stop
        },
    );
    // The window's own bindings take Space and the arrows, so the keys are
    // read under it, or before it where nothing has the focus.
    let unfocused = gtk::EventControllerKey::new();
    unfocused.set_propagation_phase(gtk::PropagationPhase::Capture);
    unfocused.connect_key_pressed({
        let press = Rc::clone(&press);
        move |keys, key, _, state| match focus_beside(keys) {
            None => press(None, key, state),
            Some(_) => glib::Propagation::Proceed,
        }
    });
    root.add_controller(unfocused);
    if let Some(content) = adw::prelude::AdwApplicationWindowExt::content(root) {
        let focused = gtk::EventControllerKey::new();
        focused.connect_key_pressed(move |keys, key, _, state| {
            press(focus_beside(keys).as_ref(), key, state)
        });
        content.add_controller(focused);
    }
}

/// What has the focus in the window of `keys`.
fn focus_beside(keys: &gtk::EventControllerKey) -> Option<gtk::Widget> {
    RootExt::focus(&keys.widget()?.root()?)
}

/// Take the focus from the tools at a click on `widget`, or the next Space
/// would press what was last used there instead of playing.
fn leave_keys_to_video(widget: &gtk::Widget) {
    let click = gtk::GestureClick::new();
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    click.connect_pressed(|click, _, _, _| {
        let window = click.widget().and_then(|widget| widget.root());
        if let Some(window) = window {
            window.set_focus(None::<&gtk::Widget>);
        }
    });
    widget.add_controller(click);
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Instant;

    use big_converter_ui::PauseStage;
    use big_gtk_kit::widget_tree::descendants;
    use big_media_convert::Turn;
    use relm4::{ComponentController, Controller};

    use super::*;

    /// Two seconds with black borders of 20 pixels above and below.
    fn video(path: &Path) {
        let source = "testsrc2=size=320x160:rate=25:duration=2,pad=320:200:0:20:black";
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", source])
            .args(["-pix_fmt", "yuv420p", "-c:v", "mpeg4", "-q:v", "2"])
            .arg(path)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
    }

    /// Two words two seconds apart, over one color.
    fn speech(path: &Path) {
        let word = "/usr/share/sounds/alsa/Front_Center.wav";
        let sound = "[0:a]apad=pad_dur=2[a];[a][1:a]concat=n=2:v=0:a=1[a]";
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-i", word, "-i", word])
            .args(["-f", "lavfi", "-i", "color=c=gray:s=160x90:r=25"])
            .args(["-filter_complex", sound, "-map", "2:v", "-map", "[a]"])
            .args(["-c:v", "mpeg4", "-c:a", "flac", "-shortest"])
            .arg(path)
            .status()
            .expect("ffmpeg");
        assert!(made.success());
    }

    /// The editor of the video at `path`, once its picture is there, what the
    /// list took of its changes and what ends them.
    fn edit(path: PathBuf) -> (Controller<Editor>, Rc<RefCell<Edits>>, gio::Cancellable) {
        // mpv needs the C locale of the test.
        gtk::disable_setlocale();
        gtk::init().expect("GTK");
        adw::init().expect("libadwaita");
        big_media_runtime::app::register_resource_bytes(crate::resources::VIDEO_PLAYER_SHELL);
        let taken = Rc::new(RefCell::new(Edits::NONE));
        let over = gio::Cancellable::new();
        let window: Controller<Editor> = Editor::builder().launch(()).detach();
        window.emit(Input::Open(Box::new(EditRequest {
            video: Edited {
                path,
                edits: Edits::NONE,
                joined: None,
                sources: Vec::new(),
            },
            position: 0.0,
            changed: Box::new({
                let taken = Rc::clone(&taken);
                move |changed| _ = taken.replace(changed.edits)
            }),
            closed: Box::new(|| {}),
            over: over.clone(),
        })));
        window.widget().present();
        wait("picture", || {
            let model = window.model();
            model.is_loaded && model.picture.seen(&Edits::NONE).is_some()
        });
        (window, taken, over)
    }

    fn wait(what: &str, is_done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !is_done() {
            assert!(Instant::now() < end, "no {what}");
            while glib::MainContext::default().iteration(false) {}
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session, dpdfnet-native and alsa-utils"]
    fn the_pauses_leave_and_come_back() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("words.mkv");
        speech(&path);
        let (window, taken, over) = edit(path);
        let cuts = || taken.borrow().cuts.clone();
        window.emit(Input::Use(Tool::Pauses));
        window.emit(Input::Pauses(PauseAct::Find));
        wait("pause", || cuts().len() == 2);
        let gone = cuts()[1].start - cuts()[0].stop;
        assert!((1.5..3.0).contains(&gone), "{:?}", cuts());

        window.emit(Input::Pauses(PauseAct::Undo));
        wait("coming back", || cuts().is_empty());
        window.emit(Input::Pauses(PauseAct::Length(0.5)));
        wait("shorter pauses", || cuts().len() >= 2);
        // One brought back by hand is no longer among those told.
        window.emit(Input::Cut(CutAction::Neighbor { forward: true }));
        window.emit(Input::Cut(CutAction::Unmark));
        let leaving = || window.model().marking.marks.leaving();
        wait("one back", || leaving().is_empty());
        let model = window.model();
        assert!(matches!(
            model.pauses.stage(&leaving()),
            PauseStage::Found(_)
        ));
        drop(model);
        over.cancel();
        wait("end", || !window.widget().is_realized());
    }

    /// Every change reaches the list and goes back, those that the rows make in
    /// mpv too, and a list that takes no more ends the window.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn the_list_takes_every_change() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("film.mkv");
        video(&path);
        let (window, taken, over) = edit(path);

        // The second is asked for before the first is there.
        for _ in 0..2 {
            window.emit(Input::Cut(CutAction::SeekBy(0.5)));
        }
        let mpv = window.model().mpv().expect("mpv");
        wait("seek", || (mpv.get_position() - 1.0).abs() < 0.05);

        window.emit(Input::Turn { is_right: true });
        wait("turn", || taken.borrow().turn == Turn::Right);
        window.emit(Input::Use(Tool::Crop));
        window.emit(Input::FindBorders);
        let inside = Some(Crop {
            left: 0,
            top: 20,
            width: 320,
            height: 160,
        });
        wait("borders", || taken.borrow().crop == inside);
        window.emit(Input::Use(Tool::Colors));
        window.emit(Input::Report);
        wait("tool", || {
            let model = window.model();
            model
                .side
                .open()
                .is_some_and(|open| open.tool == Tool::Colors)
        });
        mpv.set_contrast(20);
        wait("contrast", || taken.borrow().look.contrast == 20);
        assert_eq!(taken.borrow().crop, inside);
        for _ in 0..3 {
            window.emit(Input::Undo);
        }
        wait("undoing", || *taken.borrow() == Edits::NONE);
        wait("video as it came", || mpv.get_contrast() == 0);
        window.emit(Input::Clear);
        window.emit(Input::Redo);
        wait("redoing", || taken.borrow().turn == Turn::Right);

        let root = window.widget().clone();
        let widgets: Vec<_> = std::iter::once(root.clone().upcast())
            .chain(descendants(&root))
            .map(|widget: gtk::Widget| (widget.type_(), widget.downgrade()))
            .collect();
        over.cancel();
        wait("end", || !root.is_realized());
        drop((window, root, mpv));
        let kept = || -> Vec<_> {
            let kept = widgets.iter().filter(|(_, it)| it.upgrade().is_some());
            kept.map(|(kind, _)| *kind).collect()
        };
        let end = Instant::now() + Duration::from_secs(5);
        while !kept().is_empty() && Instant::now() < end {
            glib::MainContext::default().iteration(false);
        }
        assert!(kept().is_empty(), "still here: {:?}", kept());
    }
}
