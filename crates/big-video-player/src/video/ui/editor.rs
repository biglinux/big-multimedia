//! The editor: one video of the converter's list in a window of its own,
//! changed while it plays. The list takes every change at once, so there is
//! nothing to save. `film` knows the files it is made of and `clips` shows them
//! as one, `crop` is where the picture is cut, `picture` makes mpv show the
//! changes, and `side` has the tools beside it; marking the parts is the cutting
//! screen's.

mod bottom;
mod box_layer;
mod cards;
mod clip_pane;
mod clips;
mod color_table;
mod covers;
mod crop;
mod crop_frame;
mod crop_pane;
mod days;
mod exact_place;
mod files;
mod film;
mod found;
mod in_step;
mod laid;
mod layout;
mod music;
mod near;
mod on_top;
mod pauses;
mod photo_clock;
mod pick_dialog;
mod picture;
mod playing_on_top;
mod put_on_menu;
mod saving;
mod shapes;
mod shown_times;
mod side;
mod sides;
mod sound_pane;
mod sounds_read;
mod start_page;
mod starting;
mod taken;
mod tiles;
mod timeline;
mod title_layer;
mod titles;
mod transport;

use std::cell::Cell;
use std::ops::RangeFrom;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use big_converter_ui::{
    Key, Named, OnlyWindow, PauseAct, Search, SearchNews, action, action_on_id, least_window,
    show_keys,
};
use big_gtk_kit::dialog::WeakDialog;
use big_gtk_kit::timer::OnceTimer;
use big_media_convert::{Brightness, Cancel, Crop, Error, Fill, Look, VideoSource};
use big_media_data::i18n::gettext_noop;
use big_media_runtime::app::close_after_writes;
use big_media_runtime::audio_effects::present_equalizer;
use big_media_runtime::playback_shortcuts::ShortcutKeys;
use big_media_widgets::input::debounce::finish_resting;
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::task::spawn_blocking_result;
use big_video_converter::{
    EditRequest, Edited, Edits, News, Saving, Shape, StartRequest, turned_text,
};
use gtk::{gdk, gio, glib};
use relm4::{Component, ComponentParts, ComponentSender};

use self::bottom::Bottom;
use self::clips::{Adding, Start};
use self::color_table::TableAct;
use self::covers::CoverAct;
use self::crop::Grip;
use self::files::{FileRead, Files};
use self::film::Film;
use self::laid::{Laid, LaidAct};
use self::layout::Parts;
use self::music::Song;
use self::on_top::{OnTopAct, Stills};
use self::pauses::Finder;
use self::photo_clock::PhotoClock;
use self::picture::Picture;
use self::playing_on_top::Playing;
use self::side::{Shown, Side, Tool};
use self::sound_pane::SoundAct;
use self::start_page::StartPage;
use self::timeline::Timeline;
use self::titles::TitleAct;
use crate::video::keybindings::{SHORTCUTS, build_single_key_map, resolve_accels};
use crate::video::ui::appearance::load_style;
use crate::video::ui::preferences::{apply_picture_preferences, mpv_options};
use crate::video::ui::video_shell::cutting::CutAction;
use crate::video::ui::video_shell::cutting::marking::Marking;
use crate::video::ui::video_shell::cutting::sound::SoundSource;
use crate::video::ui::video_shell::dialogs::{TILE_STILL, video_still};
use crate::video::ui::video_shell::edits::Rectangle;
use crate::video::ui::video_shell::keyboard::{
    activate_on_space, arrow_direction, cutting_action, playback_action,
};
use crate::video::ui::video_shell::playback::{toggle_play, unplayable_text};
use crate::video::ui::video_shell::render::{Screen, ScreenOptions};
use big_media_data::i18n::i18n;
use big_media_data::settings::{Settings, keys};
use big_media_runtime::player::mpv_backend::{EndReason, MpvBackend, PlayerEvent};

/// The row of buttons above and the tray under the picture need it.
const LEAST_WIDTH: f64 = 480.0;
const DEFAULT_SIZE: (i32, i32) = (1200, 760);
/// mpv takes a change of several properties one by one.
const SETTLED: Duration = Duration::from_millis(60);
/// A slider moved on is told to the list once it rests.
const RESTED: Duration = Duration::from_millis(300);
/// The rows of a tool hand mpv what was last typed this late at most.
const ROWS_WAIT: Duration = Duration::from_millis(450);

/// What the window's keys do, beside those of the video.
const KEYS: [Key; 5] = [
    (
        "win.add",
        ("<Control>o", gettext_noop("Add Photos and Videos")),
    ),
    ("win.save", ("<Control>s", gettext_noop("Save New Video"))),
    ("window.close", ("<Control>w", gettext_noop("Close"))),
    ("window.close", ("<Control>q", gettext_noop("Close"))),
    (
        "win.show-shortcuts",
        ("<Control>question", gettext_noop("Keyboard Shortcuts")),
    ),
];

const NAMED: [Named; 12] = [
    ("<Control>o", gettext_noop("Add Photos and Videos")),
    ("i", gettext_noop("Mark From Here")),
    ("o", gettext_noop("Up to Here")),
    ("Delete", gettext_noop("Unmark the Chosen Segment")),
    ("Delete", gettext_noop("Remove the Photo or Video")),
    (
        "<Alt>Left <Alt>Right",
        gettext_noop("Move the Photo or Video in the Row"),
    ),
    ("<Control>z", gettext_noop("Undo")),
    ("<Control><Shift>z", gettext_noop("Redo")),
    ("Escape", gettext_noop("Leave the Tool")),
    ("<Control>s", gettext_noop("Save New Video")),
    ("<Control>w", gettext_noop("Close")),
    ("<Control>question", gettext_noop("Keyboard Shortcuts")),
];

/// What is known of a video the list told nothing of yet.
const NO_NEWS: News = News {
    name: None,
    saving: Saving::No,
    is_unkept: false,
    making_way: None,
};

thread_local! {
    static OPEN: OnlyWindow<Input> = const { OnlyWindow::new() };
}

/// What the converter's list opens. There is one window, which leaves the video
/// it had for another, or for those kept.
pub(crate) const EDITOR: big_video_converter::Editor = big_video_converter::Editor {
    edit: |app, request| show(app, Input::Open(Box::new(request))),
    start: |app, request| show(app, Input::Start(Box::new(request))),
    tell: |news| {
        if let Some((_, input)) = OPEN.with(OnlyWindow::get) {
            let _ = input.send(Input::News(news));
        }
    },
};

fn show(app: &gtk::Application, what: Input) {
    let (window, input) = OPEN.with(OnlyWindow::get).unwrap_or_else(|| {
        let content = Editor::builder().launch(()).detach();
        OPEN.with(|open| open.open(app, content, "big-video-editor", &KEYS))
    });
    let _ = input.send(what);
    // mpv is there once the window is.
    window.present();
}

#[derive(Debug)]
enum Input {
    Open(Box<EditRequest>),
    /// Offer the edits kept.
    Start(Box<StartRequest>),
    /// Go on with this one, unless files of it are missing.
    GoOn(u64),
    /// None is.
    Begin(u64),
    /// Ask before this one is deleted.
    Forget(u64),
    Forgotten(u64),
    /// From a video to those kept.
    GoHome,
    /// The rows of a tool told mpv the last of what they changed.
    Home,
    Player(PlayerEvent),
    EngineFailed(String),
    Cut(CutAction),

    /// Ask for files to put into the video.
    ChooseFiles,
    /// Put these into the video in the order they were made.
    Add(Vec<PathBuf>),
    /// Put these into the video in this order.
    AddInOrder(Vec<PathBuf>),
    /// Open this clip, or go this far through it where it is open.
    ChooseClip(u64, Option<f64>),
    /// Put this clip where the one at this place is.
    MoveClip(u64, usize),
    RemoveClip(u64),
    MoveOpen {
        is_after: bool,
    },
    RemoveOpen,
    /// Show the photo for so many seconds.
    ShowFor(f64),
    /// Show every photo for as long as this one.
    ShowAllFor,
    Fill(Fill),
    /// The shape of the whole video; that of its only clip without one.
    Form(Option<Shape>),
    /// From the parts of one clip to all of them.
    LeaveParts,
    /// Time passes for a photo.
    Tick,
    /// mpv drew the picture of the clip it was given.
    Reveal,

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
    Table(TableAct),
    ChooseEqualizer,
    Sound(SoundAct),
    /// Have what the tool changed here in the other clips too.
    UseInAll(Tool),

    /// Show the photos and videos along their time, or their cards.
    LookCloser,
    Laid(LaidAct),
    Title(TitleAct),
    Cover(CoverAct),
    OnTop(OnTopAct),

    /// Show the song's choices, or ask for one where there is none.
    Music,
    /// Ask for a song in the place of the one there is.
    ChooseMusic,
    /// Whether this file can be the song.
    MusicRead(PathBuf, Result<(), String>),
    MusicVolume(f64),
    /// Make room for who speaks.
    LowerMusic(bool),
    RepeatMusic(bool),
    /// The second of the video at which it begins, or is over.
    MusicFrom(f64),
    MusicUntil(f64),
    RemoveMusic,
    /// From the song's choices to the tools.
    LeaveMusic,
    /// What mpv says of the song.
    Song(PlayerEvent),

    /// The shape to keep, width by height; any without one.
    Shape(Option<f64>),
    /// The frame was dragged here, and maybe let go.
    Crop(Rectangle, bool),
    /// Leave out this many pixels of one side.
    CropSide(Grip, i64),
    UncropPicture,
    FindBorders,
    Borders(Arc<Cancel>, Result<Option<Crop>, Error>),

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

    /// The list knows more of the video.
    News(News),
    /// Back to the list with it, or save it here.
    Finish,
    Save,
    /// The rows of a tool told mpv the last of what they changed.
    SaveNow,
    Close {
        shows_list: bool,
    },
    Closed,
    /// The list takes no more changes.
    Over,
}

/// What comes from other threads.
#[derive(Debug)]
enum Heard {
    Search(Search, SearchNews),
    Read(u64, Result<FileRead, Error>),
}

struct Editor {
    root: adw::ApplicationWindow,
    parts: Parts,
    bottom: Bottom,
    screen: Screen,
    picture: Picture,
    marking: Marking,
    side: Side,
    start_page: StartPage,
    /// Those kept are offered, or files of a new video read.
    starting: Option<StartRequest>,
    request: Option<EditRequest>,
    news: News,
    /// What the list has.
    reported: Option<Edited>,
    film: Film,
    /// Names clips; one that was read late is never taken for another.
    ids: RangeFrom<u64>,
    files: Files,
    adding: Option<Adding>,
    /// Files to begin a video with once the start page is there.
    to_begin: Vec<PathBuf>,
    /// The dialog that asks for files.
    picking: Option<WeakDialog>,
    /// Where to start in the clip that mpv loads.
    start: Start,
    /// Runs while a photo is open.
    photo: Option<PhotoClock>,
    /// What has its choices beside the picture, of all that lies over that of
    /// the open clip.
    chosen: Option<Laid>,
    /// What is chosen once its clip is open.
    choosing: Option<Laid>,
    /// The cover that follows the hand, and hides nothing until it is let go.
    grasped: Option<usize>,
    stills: Stills,
    /// The videos over the picture, by their places among what is on top.
    playing: Vec<(usize, Playing)>,
    playing_ids: RangeFrom<u64>,
    /// Plays the music along with the video.
    song: Option<Song>,
    /// The parts of one clip of several are marked.
    is_marking: bool,
    /// The shape of the picture that leaves something beside it empty.
    beside: Option<f64>,
    /// When what is beside the picture last followed it.
    beside_at: Option<Instant>,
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
    /// The stream heard of the open clip, -1 for none, once it was chosen.
    heard_track: Option<i64>,
    equalizer: glib::WeakRef<gtk::Window>,
    settling: OnceTimer,
    resting: OnceTimer,
    closing: OnceTimer,
    ticking: OnceTimer,
    revealing: OnceTimer,
    input: relm4::Sender<Input>,
    heard: relm4::Sender<Heard>,
}

impl Component for Editor {
    type Init = ();
    type Input = Input;
    type Output = ();
    type CommandOutput = Heard;
    type Root = adw::ApplicationWindow;
    type Widgets = ();

    fn init_root() -> Self::Root {
        let window = least_window(&i18n("Edit Video"));
        let width = adw::LengthUnit::Sp.to_px(LEAST_WIDTH, None);
        window.set_width_request(width.ceil() as i32);
        window.set_default_size(DEFAULT_SIZE.0, DEFAULT_SIZE.1);
        window
    }

    fn init((): (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let input = sender.input_sender().clone();
        let settings = Settings::for_video();
        load_style(&root);
        let act: Rc<dyn Fn(CutAction)> = Rc::new({
            let input = input.clone();
            move |action| _ = input.send(Input::Cut(action))
        });
        let marking = Marking::new(&act);
        marking.tray.hide_steps_back();
        let side = Side::new(&input);
        let screen = Screen::new();
        let bottom = Bottom::new(&marking.tray.root, &input);
        let start_page = StartPage::new(&input);
        let parts = layout::build(&root, &screen, &side.root, &bottom, &start_page, &input);
        bring_up(&root, &screen, &parts, &settings, &input);
        remember_closer(&bottom.transport.look_closer, &settings, &input);
        add_actions(&root, &settings, &input);
        give_keys_back(&root);
        let timeline = &bottom.near.timeline;
        follow_keys(
            &root,
            &parts.column,
            &side.root,
            timeline,
            &settings,
            &input,
        );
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
        let heard = sender.command_sender().clone();
        let files = Files::new({
            let heard = heard.clone();
            move |id, read| _ = heard.send(Heard::Read(id, read))
        });
        let model = Self {
            root,
            parts,
            bottom,
            screen,
            picture: Picture::new(&settings),
            marking,
            side,
            start_page,
            starting: None,
            request: None,
            news: NO_NEWS,
            reported: None,
            film: Film::default(),
            ids: 1..,
            files,
            adding: None,
            to_begin: Vec::new(),
            picking: None,
            start: Start::File(0.0),
            photo: None,
            chosen: None,
            choosing: None,
            grasped: None,
            stills: Stills::default(),
            playing: Vec::new(),
            playing_ids: 1..,
            song: None,
            is_marking: false,
            beside: None,
            beside_at: None,
            is_loaded: false,
            is_playing: false,
            is_ended: false,
            is_plain: false,
            ratio: None,
            borderless: None,
            looking: None,
            pauses: Finder::default(),
            heard_track: None,
            equalizer: glib::WeakRef::new(),
            settling: OnceTimer::new(),
            resting: OnceTimer::new(),
            closing: OnceTimer::new(),
            ticking: OnceTimer::new(),
            revealing: OnceTimer::new(),
            input,
            heard,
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
                let edited = self.request.as_ref().map(|request| &request.over);
                let over = edited.or(self.starting.as_ref().map(|starting| &starting.over));
                if over.is_some_and(CancellableExt::is_cancelled) {
                    self.close();
                }
            }
            message @ (Input::Start(_)
            | Input::GoOn(_)
            | Input::Begin(_)
            | Input::Forget(_)
            | Input::Forgotten(_)
            | Input::GoHome
            | Input::Home) => self.leave_or_begin(message),
            Input::Close { shows_list } => {
                self.close();
                if let Some(app) = self.root.application().filter(|_| shows_list) {
                    big_video_converter::open(&app, EDITOR, &[]);
                }
            }
            Input::Relayout => self.fit_tray(),
            _ if self.film.len() == 0 && self.starting.is_none() => {}
            Input::ChooseFiles => self.choose_files(),
            Input::Add(paths) => self.add(paths, false),
            Input::AddInOrder(paths) => self.add(paths, true),
            _ if self.film.len() == 0 => {}
            message @ (Input::News(_) | Input::Finish | Input::Save | Input::SaveNow) => {
                self.save_or_finish(message);
            }
            Input::ChooseClip(id, share) => self.choose_clip(id, share),
            Input::LeaveParts => {
                self.end_begun_part();
                self.show_parts(false);
            }
            Input::Tick => self.tick(),
            Input::Song(event) => self.song_told(event),
            message @ (Input::Music
            | Input::ChooseMusic
            | Input::MusicRead(..)
            | Input::MusicVolume(_)
            | Input::LowerMusic(_)
            | Input::RepeatMusic(_)
            | Input::MusicFrom(_)
            | Input::MusicUntil(_)
            | Input::RemoveMusic
            | Input::LeaveMusic) => self.change_music(message),
            Input::Reveal => self.reveal(),
            Input::Report => self.report(),
            Input::LookCloser => self.show_film(),
            Input::Laid(LaidAct::ChooseIn(clip, laid)) => self.choose_laid_in(clip, laid),
            Input::Cut(CutAction::Undo) | Input::Undo => self.step_back(true),
            Input::Cut(CutAction::Redo) | Input::Redo => self.step_back(false),
            Input::Cut(action) => self.cut(action),
            message @ (Input::MoveClip(..)
            | Input::RemoveClip(_)
            | Input::MoveOpen { .. }
            | Input::RemoveOpen
            | Input::ShowFor(_)
            | Input::ShowAllFor
            | Input::Fill(_)
            | Input::Form(_)) => self.arrange(message),
            Input::OnTop(OnTopAct::FileRead(path, read)) => self.file_read(path, read),
            _ if !self.is_loaded => {}
            Input::Settled => {
                if self.take_rows() {
                    self.show_edits();
                }
            }
            Input::Pauses(act) => self.act_on_pauses(act),
            Input::Laid(act) => self.change_laid(act),
            Input::Title(act) => self.change_title(act),
            Input::Cover(act) => self.change_cover(act),
            Input::OnTop(act) => self.change_on_top(act),
            message => {
                if let Some(mpv) = self.mpv() {
                    self.change(message, &mpv);
                }
            }
        }
    }

    fn update_cmd(&mut self, heard: Heard, _: ComponentSender<Self>, _: &Self::Root) {
        match heard {
            Heard::Search(search, news) => {
                if self.pauses.search.hear(search, news) {
                    self.take_pauses_out();
                }
                self.show_pauses();
            }
            Heard::Read(id, read) => self.read(id, read),
        }
    }
}

impl Editor {
    fn mpv(&self) -> Option<Arc<MpvBackend>> {
        self.screen.mpv.borrow().clone()
    }

    /// Pause the clip that is open.
    fn hold_clip(&self) {
        if let Some(mpv) = self.mpv() {
            mpv.pause();
        }
    }

    fn open(&mut self, request: EditRequest) {
        self.closing.cancel();
        let input = self.input.clone();
        request
            .over
            .connect_cancelled_local(move |_| _ = input.send(Input::Over));
        let is_same = self.request.is_some()
            && self
                .reported
                .as_ref()
                .is_some_and(|reported| reported.is_same(&request.video));
        if is_same {
            self.request = Some(request);
            return;
        }
        self.finish_changes();
        self.films_over();
        self.film = Film::of(&request.video, self.ids.by_ref());
        self.starting = None;
        self.show_start(false);
        self.side.scroll_to_top();
        self.start = Start::File(request.position);
        self.request = Some(request);
        self.load_clip();
        // The window gave it to its first button, which Space would press
        // instead of playing.
        GtkWindowExt::set_focus(&self.root, None::<&gtk::Widget>);
    }

    /// Reflect what happens in mpv.
    fn follow(&mut self, event: PlayerEvent) {
        let Some(mpv) = self.mpv() else {
            return;
        };
        match event {
            PlayerEvent::FileLoaded => self.loaded(&mpv),
            PlayerEvent::VideoChanged if self.is_loaded => self.video_changed(&mpv),
            PlayerEvent::DurationChanged(seconds) if self.is_loaded && self.photo.is_none() => {
                self.marking.marks.set_duration(seconds);
                if self.marking.is_open() {
                    self.marking.show(mpv.get_position());
                }
            }
            // Until the file is there, they are told of the one before it.
            PlayerEvent::PositionChanged(position) if self.is_loaded => {
                self.follow_position(position, &mpv);
            }
            PlayerEvent::Seeked(position) if self.is_loaded => {
                if self.picture.misses_crop(&mpv) {
                    mpv.seek_absolute(position);
                }
                self.marking.seek_landed();
                self.follow_position(position, &mpv);
                if self.beside.is_some() {
                    self.wait_for_picture();
                }
            }
            PlayerEvent::PauseChanged(is_paused) => {
                self.is_playing = !is_paused;
                self.show_paused();
                self.tick();
            }
            PlayerEvent::EndFile(reason) => self.ended(reason, &mpv),
            _ => {}
        }
    }

    fn follow_position(&mut self, position: f64, mpv: &MpvBackend) {
        if self.shows_cards() {
            self.follow_film(position, mpv);
        } else {
            if self.is_ended && !mpv.eof_reached() {
                self.is_ended = false;
                self.show_paused();
            }
            self.marking.follow(position, self.is_playing, Some(mpv));
            self.follow_song();
        }
        self.follow_beside();
        self.show_laid();
    }

    fn show_paused(&mut self) {
        self.follow_song();
        self.follow_on_top();
        let is_paused = !self.is_playing || self.is_ended;
        self.marking.tray.set_paused(is_paused);
        self.bottom.transport.set_paused(is_paused);
    }

    fn loaded(&mut self, mpv: &MpvBackend) {
        // One given to mpv twice in a row is told twice.
        if self.is_loaded {
            self.begin(mpv);
            return;
        }
        if self.film.len() == 0 {
            return;
        }
        let path = big_media_engines::url::path_text(&self.film.open().path);
        let tracks = mpv.get_track_list();
        // Told of the clip before, while mpv opens this one: its length, by which
        // its parts are taken, is not known yet.
        if mpv.get_current_file().as_deref() != Some(&*path) || tracks.is_empty() {
            return;
        }
        self.parts.notice.withdraw(&unplayable_text());
        let duration = mpv.get_duration();
        let is_known = duration.is_finite() && !self.film.is_photo(self.film.place());
        let duration = if is_known { duration } else { 0.0 };
        self.marking.marks = self.film.take_marks(duration);
        self.is_loaded = true;
        self.heard_track = None;
        if !self.choose_track(mpv) {
            self.turn_to_track(mpv);
        }
        self.show_song();
        self.show_film();
        self.begin(mpv);
        self.video_changed(mpv);
        if let Some(laid) = self.choosing.take() {
            self.choose_laid(laid);
        }
        self.show_steps();
    }

    /// Play the first sound of the open clip that stays. Returns whether it is
    /// not the one before.
    fn choose_track(&mut self, mpv: &MpvBackend) -> bool {
        let Some(source) = self.film.open().source.as_ref() else {
            return false;
        };
        let left_out = &self.marking.marks.changes().left_out;
        let track = source.first_sound(left_out);
        let stream = track.map_or(-1, |track| i64::from(track.stream));
        if self.heard_track == Some(stream) {
            return false;
        }
        self.heard_track = Some(stream);
        match u32::try_from(stream) {
            Ok(stream) => _ = mpv.select_audio_stream(stream),
            Err(_) => mpv.set_audio_track(-1),
        }
        self.turn_to_track(mpv);
        true
    }

    /// Look for pauses in the sound that plays, and look closer at it.
    fn turn_to_track(&mut self, mpv: &MpvBackend) {
        let path = &self.film.open().path;
        if self.marking.marks.duration() > 0.0 {
            let sound = SoundSource::playing(path, &mpv.get_track_list());
            self.pauses.turn_to(sound);
        }
        if self.marking.is_open() {
            self.marking.hear(path, Some(mpv));
        }
    }

    fn ended(&mut self, reason: EndReason, mpv: &MpvBackend) {
        if self.is_loaded && mpv.eof_reached() {
            if self.shows_cards() {
                self.clip_over();
            } else {
                self.is_ended = true;
                self.marking.end_playback(mpv.get_position(), Some(mpv));
                self.show_paused();
            }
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
        mpv.show_as_converted();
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
        if self.shows_cards() && self.cut_film(&action) || !self.is_loaded {
            return;
        }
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
                if let Some(position) = self.marking.change(action, mpv) {
                    self.marking.show(position);
                    self.show_steps();
                } else if self.side.shows_music() {
                    self.side.show_music(false);
                } else if self.chosen.is_some() {
                    self.leave_laid();
                } else if self.is_marking && self.side.open().is_none() {
                    self.show_parts(false);
                } else {
                    self.leave_tool();
                    self.show_edits();
                }
            }
        }
    }

    fn fit_tray(&self) {
        let height = self.root.height();
        self.marking.tray.graph.fit(height);
    }

    /// Have a screen reader say `text`, which others see.
    fn announce(&self, text: &str) {
        let priority = gtk::AccessibleAnnouncementPriority::Medium;
        announce_from_window(&self.root, text, priority);
    }

    /// Undo a step, or do the last one undone again.
    fn step_back(&mut self, undoes: bool) {
        self.finish_rows();
        let (film, marks) = (&mut self.film, &mut self.marking.marks);
        let (can, told, elsewhere) = if undoes {
            (film.can_undo(), i18n("Undone"), film.undo(marks))
        } else {
            (film.can_redo(), i18n("Done again"), film.redo(marks))
        };
        if can {
            self.announce(&told);
        }
        if let Some(place) = elsewhere {
            self.turn_to(place, Start::Left(0.0));
        } else if let Some(mpv) = self.mpv().filter(|_| self.is_loaded) {
            if self.marking.is_open() {
                self.marking
                    .show(self.marking.heading_to(mpv.get_position()));
            }
            self.show_other_edits(&mpv);
        }
        self.arranged();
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
            still: video_still(&self.screen.overlay, TILE_STILL),
            is_photo: self.photo.is_some(),
            tracks: self.film.open().sounds(),
            has_others: self.film.len() > 1,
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
                self.announce(&turned_text(is_right));
            }
            Input::Mirror(is_mirrored) => {
                marks.edit(None, |edits| edits.is_mirrored = is_mirrored);
            }
            Input::Steady(is_steady) => {
                marks.edit(None, |edits| edits.look.is_steady = is_steady);
            }
            Input::Table(act) => {
                self.change_table(act);
                return;
            }
            Input::Sound(act) => {
                let level = act.level(&marks.edits());
                marks.edit(level, |edits| act.apply(edits));
            }
            Input::UseInAll(tool) => {
                let edits = marks.edits();
                let seen = self.picture.seen(&edits);
                self.film
                    .change_all(&mut self.marking.marks, |other, source| {
                        tool.copy((&edits, seen), (other, source));
                    });
                self.show_film();
            }
            Input::Clear => {
                marks.clear();
                if !self.is_film() {
                    self.film.leave_alone(&mut self.marking.marks);
                    self.show_song();
                }
                if self.marking.is_open() {
                    self.marking.show(mpv.get_position());
                }
                self.show_film();
                self.show_other_edits(mpv);
                return;
            }
            Input::ChooseEqualizer => {
                let gains = marks.changes().equalizer.unwrap_or_default();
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
            let _ = input.send(Input::Sound(SoundAct::Equalizer(gains)));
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
            Input::Borders(asked, found) => self.borders_found(&asked, found),
            _ => {}
        }
    }

    fn crop_to(&mut self, level: Option<&'static str>, crop: Option<Crop>) {
        self.marking.marks.edit(level, |edits| edits.crop = crop);
        self.show_edits();
    }

    fn find_borders(&mut self) {
        let Some(pane) = self.side.crop_pane() else {
            return;
        };
        pane.tell_borders(&i18n("Looking for them…"), true);
        let path = self.film.open().path.clone();
        let cancel = Arc::new(Cancel::default());
        self.looking = Some(Arc::clone(&cancel));
        let (input, asked) = (self.input.clone(), Arc::clone(&cancel));
        spawn_blocking_result(
            move || VideoSource::open(&path, &cancel)?.without_borders(&cancel),
            move |found| _ = input.send(Input::Borders(asked, found)),
        );
    }

    fn borders_found(&mut self, asked: &Arc<Cancel>, found: Result<Option<Crop>, Error>) {
        // The person left the tool, or the video, and may have asked again.
        let is_awaited = |looking: &mut Arc<Cancel>| Arc::ptr_eq(looking, asked);
        if self.looking.take_if(is_awaited).is_none() {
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
        let heard = self.heard.clone();
        self.pauses.search.find(
            sound.path.clone(),
            format!("a:{}", sound.track),
            seconds.filter(|seconds| *seconds > 0.0),
            self.pauses.sensitivity,
            move |search, news| _ = heard.send(Heard::Search(search, news)),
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
        if self.marking.is_open() {
            let position = self.mpv().map_or(0.0, |mpv| mpv.get_position());
            self.marking.show(position);
        }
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
            shown = Edits {
                sound_delay: 0.0,
                volume: 1.0,
                standard_volume: false,
                noise: None,
                compressor: None,
                equalizer: None,
                ..shown
            };
        }
        self.picture.show(shown, &mpv);
        if self.is_loaded {
            self.choose_track(&mpv);
        }
        self.show_strip();
        let tracks = self.film.open().sounds();
        let is_silenced = tracks
            .iter()
            .any(|track| edits.left_out.contains(&track.stream));
        self.side.show(&edits, seen, is_silenced);
        self.side.show_in_all(&edits, seen, |change| {
            self.film.is_in_all(&self.marking.marks, change)
        });
        self.parts.crop_frame.set_visible(is_cropping);
        if let Some(seen) = seen {
            let inside = seen.shown(edits.crop);
            let around = if is_cropping { seen.whole() } else { inside };
            self.place_picture(seen.ratio(around), is_cropping, &mpv);
            if let Some(pane) = self.side.crop_pane() {
                self.parts.crop_frame.show(seen, inside, self.ratio);
                pane.show(seen, inside, self.ratio);
            }
        }
        self.list_laid();
        self.show_steps();
    }

    /// Whether there are steps to go back or forth and a video left to convert.
    fn show_steps(&mut self) {
        self.film.notice(&self.marking.marks);
        self.parts.undo.set_sensitive(self.film.can_undo());
        self.parts.redo.set_sensitive(self.film.can_redo());
        self.show_finish();
        self.show_pauses();
        let input = self.input.clone();
        self.resting
            .arm(RESTED, move || _ = input.send(Input::Report));
    }

    /// Tell the list what changed. Files wait until they were read, and marks
    /// that leave nothing of the only clip until they leave something.
    fn report(&mut self) {
        self.resting.cancel();
        if self.film.len() == 0 {
            return;
        }
        if self.shows_cards() {
            self.show_film();
        }
        let Some(video) = self.film.edited(&self.marking.marks) else {
            return;
        };
        let reported = self.reported.as_ref();
        let is_new = reported.is_none_or(|reported| !reported.is_same(&video));
        let has_steps = self.film.can_undo() || self.film.can_redo();
        if let Some(request) = self.request.as_ref().filter(|_| is_new && has_steps) {
            (request.changed)(video.clone());
        }
        self.reported = Some(video);
        self.show_saved();
    }

    /// Say that the list has the changes, unless files are being read.
    fn show_saved(&self) {
        let is_changed = self.reported.as_ref().is_some_and(|video| {
            video.edits != Edits::NONE || video.joined.is_some() || video.music.is_some()
        });
        let told = if self.adding.is_some() {
            i18n("Reading the files added…")
        } else if is_changed && self.news.is_unkept {
            i18n("The changes could not be saved")
        } else if is_changed {
            i18n("Changes saved")
        } else {
            String::new()
        };
        self.parts.told.set_label(&told);
        self.parts.told.set_visible(!told.is_empty());
        self.show_finish();
    }

    /// Take what the rows of a tool changed last.
    fn finish_rows(&mut self) {
        if self.is_loaded {
            finish_resting();
            self.take_rows();
        }
    }

    fn finish_changes(&mut self) {
        self.finish_rows();
        self.report();
    }

    fn close(&mut self) {
        if self.closing.is_pending() {
            return;
        }
        self.stop_looking();
        self.close_equalizer();
        self.root.set_visible(false);
        self.hold_clip();
        let input = self.input.clone();
        self.closing
            .arm(self.rows_wait(), move || _ = input.send(Input::Closed));
    }

    /// How long until mpv has all of what an open tool changed.
    fn rows_wait(&self) -> Duration {
        if self.side.open().is_some() {
            ROWS_WAIT
        } else {
            Duration::ZERO
        }
    }

    fn end(&mut self) {
        self.finish_changes();
        if let Some(request) = self.request.take() {
            (request.closed)();
        }
        if let Some(starting) = self.starting.take() {
            (starting.closed)();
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
                mpv.hold_images();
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

/// Keep whether the row is seen from nearer from one video to the next.
fn remember_closer(
    look_closer: &gtk::ToggleButton,
    settings: &Settings,
    input: &relm4::Sender<Input>,
) {
    look_closer.set_active(settings.get_bool(keys::EDITOR_LOOKS_CLOSER));
    let (settings, input) = (settings.clone(), input.clone());
    look_closer.connect_toggled(move |look_closer| {
        let _ = settings.put_bool(keys::EDITOR_LOOKS_CLOSER, look_closer.is_active());
        let _ = input.send(Input::LookCloser);
    });
}

fn add_actions(root: &adw::ApplicationWindow, settings: &Settings, input: &relm4::Sender<Input>) {
    let settings = settings.clone();
    let act = |name: &str, message: fn() -> Input| action(input, name, message);
    root.add_action_entries([
        act("add", || Input::ChooseFiles),
        act("save", || Input::Save),
        act("home", || Input::GoHome),
        action_on_id(input, "forget", Input::Forget),
        act("clear", || Input::Clear),
        act("clear-clip", || Input::Clear),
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

/// The keys the video, all of it in `column`, is played and marked with, where
/// what has the focus has no use for them. In the tools the arrows move between
/// the controls.
fn follow_keys(
    root: &adw::ApplicationWindow,
    column: &gtk::Box,
    side: &impl IsA<gtk::Widget>,
    timeline: &Timeline,
    settings: &Settings,
    input: &relm4::Sender<Input>,
) {
    let shortcuts = ShortcutKeys::new(settings.clone(), build_single_key_map);
    let side = side.upcast_ref().downgrade();
    let timeline = timeline.downgrade();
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
            let message = cutting_action(key, state).map(Input::Cut);
            let message = message
                .or_else(|| moving(key, state, &timeline))
                .or_else(|| {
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
        let column = column.downgrade();
        move |keys, key, _, state| {
            let has_video = column.upgrade().is_some_and(|column| column.is_visible());
            match focus_beside(keys) {
                None if has_video => press(None, key, state),
                _ => glib::Propagation::Proceed,
            }
        }
    });
    root.add_controller(unfocused);
    let focused = gtk::EventControllerKey::new();
    focused.connect_key_pressed(move |keys, key, _, state| {
        press(focus_beside(keys).as_ref(), key, state)
    });
    column.add_controller(focused);
}

/// Leave the focus nowhere after a dialog that found it nowhere, or the next
/// Space would press the first button instead of playing.
fn give_keys_back(root: &adw::ApplicationWindow) {
    let was_free = Rc::new(Cell::new(true));
    root.connect_focus_widget_notify({
        let was_free = Rc::clone(&was_free);
        move |root| {
            if root.visible_dialog().is_none() {
                was_free.set(GtkWindowExt::focus(root).is_none());
            }
        }
    });
    root.connect_visible_dialog_notify(move |root| {
        if root.visible_dialog().is_none() && was_free.get() {
            let root = root.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(root) = root.upgrade() {
                    GtkWindowExt::set_focus(&root, None::<&gtk::Widget>);
                }
            });
        }
    });
}

/// Alt with an arrow moves the open photo or video that way in the row, whose
/// cards are mirrored where people read to the left and whose `timeline` is not.
fn moving(
    key: gdk::Key,
    state: gdk::ModifierType,
    timeline: &glib::WeakRef<Timeline>,
) -> Option<Input> {
    let is_right = match key {
        gdk::Key::Right | gdk::Key::KP_Right => true,
        gdk::Key::Left | gdk::Key::KP_Left => false,
        _ => return None,
    };
    let is_mirrored = gtk::Widget::default_direction() == gtk::TextDirection::Rtl
        && !timeline.upgrade().is_some_and(|it| it.is_mapped());
    let is_alone = state & gtk::accelerator_get_default_mod_mask() == gdk::ModifierType::ALT_MASK;
    is_alone.then_some(Input::MoveOpen {
        is_after: is_right != is_mirrored,
    })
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
    use big_media_convert::{PREVIEW_VOLUME, Turn};
    use big_video_converter::{Begun, Mark, MarkShape, OnTopKind};
    use relm4::{ComponentController, Controller};
    use serde_json::json;

    use super::box_layer::{Face, Handled, Shown};
    use super::laid::Grasp;
    use super::on_top::Size;
    use super::title_layer::Touched;
    use super::*;

    thread_local! {
        /// Whether the list was asked to save the video.
        static SAVED: Cell<bool> = const { Cell::new(false) };
    }

    /// Have ffmpeg make the file that `arguments` ask for.
    pub(super) fn make(arguments: impl FnOnce(&mut Command) -> &mut Command) {
        let mut ffmpeg = Command::new("ffmpeg");
        arguments(ffmpeg.args(["-v", "error", "-nostdin"]));
        assert!(ffmpeg.status().expect("ffmpeg").success());
    }

    /// Two seconds with black borders of 20 pixels above and below.
    fn video(path: &Path) {
        let source = "testsrc2=size=320x160:rate=25:duration=2,pad=320:200:0:20:black";
        make(|ffmpeg| {
            ffmpeg
                .args(["-f", "lavfi", "-i", source])
                .args(["-pix_fmt", "yuv420p", "-c:v", "mpeg4", "-q:v", "2"])
                .arg(path)
        });
    }

    /// Two words two seconds apart, over one color.
    fn speech(path: &Path) {
        let word = "/usr/share/sounds/alsa/Front_Center.wav";
        let sound = "[0:a]apad=pad_dur=2[a];[a][1:a]concat=n=2:v=0:a=1[a]";
        make(|ffmpeg| {
            ffmpeg
                .args(["-i", word, "-i", word])
                .args(["-f", "lavfi", "-i", "color=c=gray:s=160x90:r=25"])
                .args(["-filter_complex", sound, "-map", "2:v", "-map", "[a]"])
                .args(["-c:v", "mpeg4", "-c:a", "flac", "-shortest"])
                .arg(path)
        });
    }

    fn launch() -> Controller<Editor> {
        // mpv needs the C locale of the test.
        gtk::disable_setlocale();
        gtk::init().expect("GTK");
        adw::init().expect("libadwaita");
        big_media_runtime::app::register_resource_bytes(crate::resources::VIDEO_PLAYER_SHELL);
        let window = Editor::builder().launch(()).detach();
        window.widget().present();
        window
    }

    /// Have `window` change `video` until its picture is there. Gives what the
    /// list took of its changes and what ends them.
    fn change(
        window: &Controller<Editor>,
        video: Edited,
    ) -> (Rc<RefCell<Edited>>, gio::Cancellable) {
        let taken = Rc::new(RefCell::new(video.clone()));
        let over = gio::Cancellable::new();
        let input = window.sender().clone();
        window.emit(Input::Open(Box::new(EditRequest {
            video,
            position: 0.0,
            is_from_list: true,
            save: Box::new(|_| SAVED.set(true)),
            changed: Box::new({
                let taken = Rc::clone(&taken);
                move |changed| _ = taken.replace(changed)
            }),
            home: Box::new(move || {
                let _ = input.send(Input::Start(Box::new(started(|_| {}).0)));
            }),
            closed: Box::new(|| {}),
            over: over.clone(),
        })));
        wait("picture", || {
            let model = window.model();
            model.is_loaded && model.picture.seen(&Edits::NONE).is_some()
        });
        (taken, over)
    }

    /// The editor of the video at `path`, as [`change`] opens it.
    fn edit(path: PathBuf) -> (Controller<Editor>, Rc<RefCell<Edited>>, gio::Cancellable) {
        let window = launch();
        let video = Edited {
            path,
            edits: Edits::NONE,
            joined: None,
            music: None,
            sources: Vec::new(),
        };
        let (taken, over) = change(&window, video);
        (window, taken, over)
    }

    /// One kept edit, of files that are gone, and what ends the start page.
    fn started(begin: impl Fn(Begun) + 'static) -> (StartRequest, gio::Cancellable) {
        let own = json!({"preset": null, "is_trimmed": false, "left_out": []});
        let video = json!({"path": "/gone.mkv", "own": own, "is_forced": false});
        let kept = json!({"id": 7, "changed": 0, "seconds": 2.0, "video": video});
        let over = gio::Cancellable::new();
        let request = StartRequest {
            kept: vec![serde_json::from_value(kept).expect("a kept edit")],
            files: Vec::new(),
            is_from_list: true,
            begin: Box::new(begin),
            forget: Box::new(|_| {}),
            closed: Box::new(|| {}),
            over: over.clone(),
        };
        (request, over)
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
        let cuts = || taken.borrow().edits.cuts.clone();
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

    /// Phones store the picture lying and tell how to turn it.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn a_kept_crop_shows_in_a_turned_file() {
        let folder = tempfile::tempdir().expect("folder");
        let [flat, path] = ["flat.mp4", "phone.mp4"].map(|name| folder.path().join(name));
        for (options, input, output) in [
            (&["-f", "lavfi"][..], "testsrc2=s=640x360:d=2", &flat),
            (&["-display_rotation", "90"], flat.to_str().unwrap(), &path),
        ] {
            let codec = if options[0] == "-f" {
                &["-c:v", "libx264"]
            } else {
                &["-c", "copy"]
            };
            make(|ffmpeg| {
                ffmpeg
                    .args(options)
                    .args(["-i", input])
                    .args(codec)
                    .arg(output)
            });
        }
        let window = launch();
        let crop = Crop {
            left: 60,
            top: 100,
            width: 200,
            height: 300,
        };
        let video = Edited {
            path,
            edits: Edits {
                crop: Some(crop),
                ..Edits::NONE
            },
            joined: None,
            music: None,
            sources: Vec::new(),
        };
        let (_, over) = change(&window, video);
        let mpv = window.model().mpv().expect("mpv");
        wait("the crop", || {
            mpv.video_display_size()
                .is_some_and(|(width, height)| (width / height - 2.0 / 3.0).abs() < 0.01)
        });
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
        wait("turn", || taken.borrow().edits.turn == Turn::Right);
        window.emit(Input::Use(Tool::Crop));
        window.emit(Input::FindBorders);
        let inside = Some(Crop {
            left: 0,
            top: 20,
            width: 320,
            height: 160,
        });
        wait("borders", || taken.borrow().edits.crop == inside);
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
        wait("contrast", || taken.borrow().edits.look.contrast == 20);
        assert_eq!(taken.borrow().edits.crop, inside);
        for _ in 0..3 {
            window.emit(Input::Undo);
        }
        wait("undoing", || taken.borrow().edits == Edits::NONE);
        wait("video as it came", || mpv.get_contrast() == 0);
        window.emit(Input::Clear);
        window.emit(Input::Redo);
        wait("redoing", || taken.borrow().edits.turn == Turn::Right);

        goes_with_all_it_has(window, &over, mpv);
    }

    /// Each choice reaches the list and what is heard, and the way of a slider
    /// is one step.
    #[test]
    #[ignore = "requires an isolated GTK session, dpdfnet-native and alsa-utils"]
    fn the_sound_is_made_better() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("words.mkv");
        speech(&path);
        let (window, taken, over) = edit(path);
        let edits = || taken.borrow().edits.clone();
        window.emit(Input::Use(Tool::Sound));
        let is_open = || window.model().side.open().is_some();
        wait("the tool", is_open);

        let row = |title: &str| {
            let side = window.model().side.root.clone();
            let mut rows =
                descendants(&side).filter_map(|row| row.downcast::<adw::PreferencesRow>().ok());
            rows.find(|row| row.title() == title).expect("a row")
        };
        let turn = |title: &str, is_on: bool| match row(title).downcast::<adw::ExpanderRow>() {
            Ok(row) => row.set_enable_expansion(is_on),
            Err(row) => row.set_property("active", is_on),
        };
        let noise = i18n("Reduce Background Noise");
        let level = || {
            let row = row(&noise);
            let scale = descendants(&row).find_map(|part| part.downcast::<gtk::Scale>().ok());
            scale.expect("a slider").adjustment()
        };
        turn(&noise, true);
        wait("clean voice", || edits().noise.is_some());
        level().set_value(60.0);
        level().set_value(40.0);
        let strength = || {
            edits()
                .noise
                .map(|noise| (noise.strength, noise.voice_only))
        };
        wait("some noise", || strength() == Some((0.4, None)));
        turn(&i18n("Even Volume"), true);
        wait("quiet words lifted", || edits().compressor == Some(1.0));
        let mpv = window.model().mpv().expect("mpv");
        let goes_through = |name: &str| mpv.command_audio_filter(name, "volume", "1");
        wait("better sound", || goes_through(PREVIEW_VOLUME));

        // Silence between words needs no cleaner voice.
        turn(&noise, false);
        turn(&i18n("Mute When No One Speaks"), true);
        wait("silence", || strength() == Some((0.0, Some(3))));

        for expected in [
            None,
            Some((0.4, None)),
            Some((0.4, None)),
            Some((1.0, None)),
            None,
        ] {
            window.emit(Input::Undo);
            wait("undoing", || strength() == expected);
        }
        assert_eq!(edits(), Edits::NONE);
        wait("the sound as it was", || !goes_through(PREVIEW_VOLUME));
        goes_with_all_it_has(window, &over, mpv);
    }

    /// Any of the sounds of a video goes to the new file, and one of those of a
    /// clip in a film; the first is heard.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn the_tracks_of_a_video_are_chosen() {
        let folder = tempfile::tempdir().expect("folder");
        let [path, other] = ["talk.mkv", "other.mkv"].map(|name| folder.path().join(name));
        video(&other);
        make(|ffmpeg| {
            ffmpeg
                .arg("-i")
                .arg(&other)
                .args(["-f", "lavfi", "-i", "sine=d=2"])
                .args(["-f", "lavfi", "-i", "sine=f=900:d=2"])
                .args(["-map", "0", "-map", "1", "-map", "2", "-c:v", "copy"])
                .args(["-metadata:s:a:0", "title=Microphone"])
                .args(["-metadata:s:a:0", "language=eng", "-c:a", "flac"])
                // Players begin with this one.
                .args(["-disposition:a:0", "0", "-disposition:a:1", "default"])
                .arg(&path)
        });
        Settings::for_video().put_string(keys::AUDIO_OUTPUT, "null");
        let (window, taken, over) = edit(path);
        let left_out = || taken.borrow().edits.left_out.clone();
        let mpv = window.model().mpv().expect("mpv");
        let heard = || {
            let tracks = mpv.get_track_list();
            let mut sounds = tracks.iter().filter(|track| track.track_type == "audio");
            sounds.position(|track| track.selected)
        };
        wait("the first track", || heard() == Some(0));

        window.emit(Input::Use(Tool::Sound));
        wait("the tool", || window.model().side.open().is_some());
        let row = |title: &str| {
            let side = window.model().side.root.clone();
            let mut rows =
                descendants(&side).filter_map(|row| row.downcast::<adw::ActionRow>().ok());
            rows.find(|row| row.title() == title)
        };
        let press = |title: &str| {
            let row = row(title).expect("a track");
            adw::prelude::ActionRowExt::activate(&row);
        };
        wait("the tracks", || row("Microphone").is_some());
        let first = row("Microphone").expect("the first track");
        let subtitle = first.subtitle().unwrap_or_default();
        assert!(subtitle.starts_with("English, "), "{subtitle}");
        drop(first);
        press("Microphone");
        wait("the other track", || heard() == Some(1));
        wait("the list", || left_out() == [1].into());
        press("Track 2");
        wait("silence", || heard().is_none());
        wait("neither", || left_out() == [1, 2].into());
        for _ in 0..2 {
            window.emit(Input::Undo);
        }
        wait("both tracks", || {
            left_out().is_empty() && heard() == Some(0)
        });

        window.emit(Input::Add(vec![other]));
        wait("a film", || taken.borrow().joined.is_some());
        wait("the tool of a film", || {
            let model = window.model();
            model.side.open().is_some_and(|open| open.is_made_for(true))
        });
        press("Track 2");
        wait("only the second", || left_out() == [1].into());
        wait("the second", || heard() == Some(1));
        press("Microphone");
        wait("only the first", || left_out() == [2].into());
        wait("the first", || heard() == Some(0));
        goes_with_all_it_has(window, &over, mpv);
    }

    /// It goes where the video goes, and each choice about it reaches the list.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn the_music_goes_with_the_video() {
        let folder = tempfile::tempdir().expect("folder");
        let [path, song] = ["film.mkv", "song.wav"].map(|name| folder.path().join(name));
        video(&path);
        make(|ffmpeg| ffmpeg.args(["-f", "lavfi", "-i", "sine=d=9"]).arg(&song));
        Settings::for_video().put_string(keys::AUDIO_OUTPUT, "null");
        let (window, taken, over) = edit(path);
        window.emit(Input::MusicRead(song, Ok(())));
        let volume = || taken.borrow().music.as_ref().map(|music| music.volume);
        wait("music", || volume() == Some(0.6));
        assert!(window.model().side.shows_music());
        for volume in [0.7, 0.8] {
            window.emit(Input::MusicVolume(volume));
        }
        wait("louder", || volume() == Some(0.8));
        window.emit(Input::Undo);
        wait("one step", || volume() == Some(0.6));

        let heard = || {
            let edited = taken.borrow();
            let music = edited.music.as_ref().expect("music");
            (music.starts, music.ends)
        };
        let total = window.model().total();
        window.emit(Input::MusicFrom(0.5));
        window.emit(Input::MusicUntil(total - 0.5));
        wait("a part", || heard() == (0.5, Some(total - 0.5)));
        // Past the end it goes with the video, however long that gets.
        window.emit(Input::MusicUntil(total + 5.0));
        wait("until the end", || heard() == (0.5, None));
        window.emit(Input::Cut(CutAction::Seek(1.0)));
        let mpv = window.model().mpv().expect("mpv");
        wait("seek", || (mpv.get_position() - 1.0).abs() < 0.05);
        window.emit(Input::Cut(CutAction::TogglePlay));
        let place = || {
            let model = window.model();
            model.song.as_ref().map_or(0.0, Song::place)
        };
        wait("the song", || (0.5..0.9).contains(&place()));
        let kept = taken.borrow().clone();
        window.emit(Input::RemoveMusic);
        wait("none", || volume().is_none());
        assert!(!window.model().side.shows_music() && window.model().song.is_none());
        over.cancel();
        wait("end", || !window.widget().is_realized());

        let window = Editor::builder().launch(()).detach();
        window.widget().present();
        let (_, over) = change(&window, kept);
        wait("the song again", || window.model().song.is_some());
        Settings::for_video().put_string(keys::AUDIO_OUTPUT, "");
        over.cancel();
        wait("end", || !window.widget().is_realized());
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn a_title_shows_in_its_time() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("film.mkv");
        video(&path);
        let (window, taken, over) = edit(path);
        let act = |act| window.emit(Input::Title(act));
        let titles = || taken.borrow().edits.titles.clone();
        let seen = || window.model().parts.titles.places();
        act(TitleAct::Add);
        for text in ["N", "Na", "Natal"] {
            act(TitleAct::Text(text.to_owned()));
        }
        window.emit(Input::Laid(LaidAct::Time(Grasp::Stop, 1.0)));
        wait("title", || {
            let titles = titles();
            titles
                .first()
                .is_some_and(|title| title.text == "Natal" && title.shown.stop == 1.0)
        });
        assert_eq!(seen(), [0]);
        window.emit(Input::Cut(CutAction::Seek(1.25)));
        wait("its end", || seen().is_empty());
        act(TitleAct::Add);
        wait("another", || titles().len() == 2);
        assert_eq!(
            (seen(), window.model().chosen),
            (vec![1], Some(Laid::Title(1)))
        );

        // Chosen from the list, it is gone to.
        window.emit(Input::Laid(LaidAct::Choose(Laid::Title(0))));
        wait("the first", || seen() == [0]);
        act(TitleAct::Touch(Touched::Moved(0, (0.25, 0.75))));
        wait("moved", || titles()[0].center == (0.25, 0.75));
        window.emit(Input::Laid(LaidAct::Remove));
        wait("one less", || titles().len() == 1);
        assert_eq!(window.model().chosen, None);
        // Each word typed is no step of its own.
        for left in [2, 2, 1, 1, 1, 0] {
            window.emit(Input::Undo);
            wait("a step back", || titles().len() == left);
        }
        assert!(!window.model().film.can_undo());
        over.cancel();
        wait("end", || !window.widget().is_realized());
    }

    /// It shows at once and goes to the list; one that is gone is told of, and
    /// the video still shows.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn a_file_changes_the_colors() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("film.mkv");
        video(&path);
        // mpv and FFmpeg would take these letters for their own.
        let table = folder.path().join(r"it's a, [table];1:x\y%.cube");
        std::fs::write(&table, format!("LUT_3D_SIZE 2{}", "\n1 0 0".repeat(8))).expect("table");
        let (window, taken, over) = edit(path);
        let mpv = window.model().mpv().expect("mpv");
        let is_shown = || mpv.get_vf().contains(MpvBackend::TABLE_VF_LABEL);
        let told = || {
            let side = window.model().side.root.clone();
            let mut rows =
                descendants(&side).filter_map(|row| row.downcast::<adw::ActionRow>().ok());
            let row = rows.find(|row| row.title() == i18n("Color File"));
            row.map(|row| row.subtitle().map_or_default(String::from))
        };
        let act = |act| window.emit(Input::Table(act));
        window.emit(Input::Use(Tool::Colors));
        wait("the row", || told().is_some());
        act(TableAct::Read(table.clone(), Ok(())));
        wait("the table", || {
            taken.borrow().edits.look.table.as_ref() == Some(&table) && is_shown()
        });
        assert_eq!(told().as_deref(), Some(r"it's a, [table];1:x\y%.cube"));
        window.emit(Input::Cut(CutAction::Seek(1.0)));
        wait("a picture", || (mpv.get_position() - 1.0).abs() < 0.05);
        // Another level is moved after it, and has it stay.
        mpv.set_contrast(20);
        window.emit(Input::Report);
        wait("contrast", || taken.borrow().edits.look.contrast == 20);
        assert!(taken.borrow().edits.look.table.is_some() && is_shown());

        window.emit(Input::Compare(true));
        wait("it unchanged", || !is_shown());
        window.emit(Input::Compare(false));
        wait("it changed", is_shown);
        act(TableAct::Remove);
        wait("none", || {
            taken.borrow().edits.look.table.is_none() && !is_shown()
        });
        std::fs::remove_file(&table).expect("table");
        window.emit(Input::Undo);
        wait("one that is gone", || {
            taken.borrow().edits.look.table.is_some()
                && told().is_some_and(|told| told != r"it's a, [table];1:x\y%.cube")
        });
        assert!(!is_shown());
        goes_with_all_it_has(window, &over, mpv);
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn a_cover_hides_what_it_is_put_on() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("film.mkv");
        video(&path);
        let (window, taken, over) = edit(path);
        let act = |act| window.emit(Input::Cover(act));
        let covers = || taken.borrow().edits.covers.clone();
        let is_hidden = || {
            let mpv = window.model().mpv();
            let vf = mpv.map_or_default(|mpv| mpv.get_vf());
            vf.contains(MpvBackend::COVERS_VF_LABEL)
        };
        act(CoverAct::Add);
        wait("a cover", || covers().len() == 1 && is_hidden());
        assert_eq!(window.model().chosen, Some(Laid::Cover(0)));
        assert_eq!(
            covers()[0].shown.stop,
            window.model().marking.marks.duration()
        );

        // It hides nothing while the hand looks for its place.
        act(CoverAct::Handle(Handled::Grasped(0)));
        wait("a held one", || !is_hidden());
        act(CoverAct::Handle(Handled::Moved(0, [0.0, 0.5, 0.3, 0.2])));
        wait("its place", || {
            is_hidden() && covers()[0].places[0].left == 0.0
        });
        window.emit(Input::Cut(CutAction::Seek(1.0)));
        wait("a second", || window.model().second_of_file() == 1.0);
        act(CoverAct::Handle(Handled::Moved(0, [0.5, 0.5, 0.3, 0.2])));
        wait("another place", || covers()[0].places.len() == 2);
        act(CoverAct::GoToPlace { is_next: false });
        wait("the first place", || {
            let boxes = window.model().parts.covers.boxes();
            boxes
                .first()
                .is_some_and(|shown| shown.part[0].abs() < 1e-9)
        });

        window.emit(Input::Laid(LaidAct::Time(Grasp::Stop, 1.5)));
        wait("its end", || covers()[0].shown.stop == 1.5);
        window.emit(Input::Cut(CutAction::Seek(1.8)));
        wait("no box", || window.model().parts.covers.boxes().is_empty());
        window.emit(Input::Laid(LaidAct::Remove));
        wait("none", || covers().is_empty() && !is_hidden());
        for places in [2, 2, 1, 1] {
            window.emit(Input::Undo);
            wait("a step back", || {
                covers()
                    .first()
                    .is_some_and(|cover| cover.places.len() == places)
            });
        }
        window.emit(Input::Undo);
        wait("nothing", || covers().is_empty() && !is_hidden());
        over.cancel();
        wait("end", || !window.widget().is_realized());
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn a_photo_and_a_mark_go_on_top() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("film.mkv");
        video(&path);
        let photo = folder.path().join("photo.png");
        let pixels = [200, 60, 60].repeat(40 * 30);
        let bytes = glib::Bytes::from_owned(pixels);
        let texture = gdk::MemoryTexture::new(40, 30, gdk::MemoryFormat::R8g8b8, &bytes, 120);
        texture.save_to_png(&photo).expect("a photo");
        let (window, taken, over) = edit(path);
        let act = |act| window.emit(Input::OnTop(act));
        let on_top = || taken.borrow().edits.on_top.clone();
        let boxes = || window.model().parts.on_top.boxes();
        act(OnTopAct::AddFile(photo));
        wait("a photo", || on_top().len() == 1 && boxes().len() == 1);
        assert_eq!(window.model().chosen, Some(Laid::OnTop(0)));
        assert!(matches!(boxes()[0].face, Face::Photo(_)));
        let [left, top, width, _] = on_top()[0].place;
        assert!(left > 0.5 && top < 0.1 && width < 0.4, "in a corner");
        act(OnTopAct::Size(Size::Whole));
        wait("all of it", || on_top()[0].place == [0.0, 0.0, 1.0, 1.0]);

        act(OnTopAct::AddMark);
        wait("a mark", || on_top().len() == 2 && boxes().len() == 2);
        act(OnTopAct::Rotate { is_right: false });
        act(OnTopAct::Rotate { is_right: false });
        let arrow = |eighths| {
            OnTopKind::Mark(Mark {
                shape: MarkShape::Arrow { eighths },
                color: [224, 27, 36],
            })
        };
        wait("another direction", || on_top()[1].kind == arrow(7));
        act(OnTopAct::Handle(Handled::Moved(1, [0.0, 0.5, 0.25, 0.25])));
        window.emit(Input::Laid(LaidAct::Time(Grasp::Stop, 1.0)));
        wait("its end", || on_top()[1].shown.stop == 1.0);
        window.emit(Input::Cut(CutAction::Seek(1.5)));
        wait("the photo alone", || boxes().len() == 1);

        window.emit(Input::Laid(LaidAct::Remove));
        wait("one less", || on_top().len() == 1);
        for left in [2, 2, 2, 2, 2, 1, 1, 0] {
            window.emit(Input::Undo);
            wait("a step back", || on_top().len() == left);
        }
        assert!(!window.model().film.can_undo());

        // One that is not there says so, and nothing goes on the picture.
        let gone = folder.path().join("gone.png");
        act(OnTopAct::AddFile(gone.clone()));
        wait("the problem", || {
            window.model().stills.problem(&gone).is_some()
        });
        assert!(on_top().is_empty());
        over.cancel();
        wait("end", || !window.widget().is_realized());
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn a_video_on_top_keeps_in_step() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("film.mkv");
        video(&path);
        let other = folder.path().join("other.mkv");
        std::fs::copy(&path, &other).expect("another video");
        let (window, taken, over) = edit(path);
        let act = |act| window.emit(Input::OnTop(act));
        let on_top = || taken.borrow().edits.on_top.clone();
        let playing = || window.model().playing_at(0).and_then(Playing::mpv);
        let is_at =
            |second: f64| playing().is_some_and(|mpv| (mpv.get_position() - second).abs() < 0.1);
        let gain = || playing().map(|mpv| mpv.volume_gain());
        window.emit(Input::Cut(CutAction::Seek(0.5)));
        act(OnTopAct::AddFile(other.clone()));
        wait("a video", || on_top().len() == 1);
        assert_eq!(
            on_top()[0].kind,
            OnTopKind::Video {
                path: other,
                from: 0.0,
                volume: 0.0
            }
        );
        let boxes = window.model().parts.on_top.boxes();
        assert!(matches!(boxes[0].face, Face::Video(_)), "{boxes:?}");
        window.emit(Input::Cut(CutAction::Seek(1.5)));
        wait("a second of it", || is_at(1.0));
        assert_eq!(gain(), Some(-96.0), "silent");
        act(OnTopAct::PlayFrom(0.4));
        wait("a later part of it", || is_at(1.4));

        for level in [0.5, 0.8] {
            act(OnTopAct::Volume(level));
        }
        wait("its sound", || {
            gain().is_some_and(|gain| (gain + 1.94).abs() < 0.01)
        });
        window.emit(Input::Undo);
        window.emit(Input::Undo);
        wait("two steps back", || is_at(1.0));
        window.emit(Input::Laid(LaidAct::Choose(Laid::OnTop(0))));
        window.emit(Input::Laid(LaidAct::Remove));
        wait("none", || {
            on_top().is_empty() && window.model().playing.is_empty()
        });
        over.cancel();
        wait("end", || !window.widget().is_realized());
    }

    /// A title over the chosen mark leaves a drag to the mark.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn the_chosen_one_is_dragged_from_under_others() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("film.mkv");
        video(&path);
        let (window, taken, over) = edit(path);
        window.emit(Input::OnTop(OnTopAct::AddMark));
        window.emit(Input::Title(TitleAct::Add));
        wait("both", || {
            let taken = taken.borrow();
            taken.edits.titles.len() == 1 && taken.edits.on_top.len() == 1
        });
        let (across, down) = taken.borrow().edits.titles[0].center;
        let is_titles = || {
            let model = window.model();
            let titles = &model.parts.titles;
            let (width, height) = (f64::from(titles.width()), f64::from(titles.height()));
            titles.contains(across * width, down * height)
        };
        wait("the chosen title", is_titles);
        window.emit(Input::OnTop(OnTopAct::Handle(Handled::Chosen(0))));
        wait("the mark under it", || !is_titles());
        window.emit(Input::Title(TitleAct::Touch(Touched::Chosen(0))));
        wait("the title again", is_titles);
        over.cancel();
        wait("end", || !window.widget().is_realized());
    }

    /// The one button in blue goes back to the list, or tells of the video that
    /// is saved here, which the list is asked for with all that was changed.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn the_blue_button_ends_the_work() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("film.mkv");
        video(&path);
        let (window, taken, over) = edit(path);
        let says = || {
            let finish = &window.model().parts.finish;
            (finish.long.label(), finish.short.label())
        };
        assert_eq!(says().0, "Finish and Return to the List");
        let focus = GtkWindowExt::focus(window.widget());
        assert!(focus.is_none(), "Space plays");
        window.emit(Input::Use(Tool::Colors));
        window.emit(Input::Report);
        let mpv = window.model().mpv().expect("mpv");
        wait("tool", || window.model().side.open().is_some());
        mpv.set_contrast(20);
        window.emit(Input::Cut(CutAction::Seek(0.5)));
        wait("its place", || (mpv.get_position() - 0.5).abs() < 0.1);
        window.emit(Input::Cut(CutAction::Mark));
        window.emit(Input::Cut(CutAction::Seek(1.5)));
        WidgetExt::activate_action(window.widget(), "win.save", None).expect("the action");
        wait("saving", || SAVED.take());
        assert_eq!(taken.borrow().edits.look.contrast, 20);
        let cuts = taken.borrow().edits.cuts.clone();
        assert_eq!(cuts.len(), 1, "the part without its end");
        assert!((cuts[0].stop - 1.5).abs() < 0.01, "{cuts:?}");

        window.emit(Input::News(News {
            name: Some("Natal".to_owned()),
            saving: Saving::Running(0.428),
            is_unkept: true,
            making_way: Some("Easter".to_owned()),
        }));
        wait("news", || says().1 == "42%");
        let leaves = window.model().parts.making_way.title();
        assert!(leaves.contains("Easter"), "{leaves}");
        let told = window.model().parts.told.label();
        assert_eq!(told, "The changes could not be saved");
        assert_eq!(says().0, "Saving: 42%");
        assert_eq!(window.model().parts.title.label(), "Natal");
        window.emit(Input::Finish);
        wait("the dialog", || SAVED.take());
        assert!(window.widget().is_visible());
        goes_with_all_it_has(window, &over, mpv);
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn files_added_in_order_keep_it() {
        let folder = tempfile::tempdir().expect("folder");
        let files = [
            "first.mkv",
            "VID_20240103_101010.mkv",
            "VID_20240102_101010.mkv",
        ];
        let [first, newest, older] = files.map(|name| folder.path().join(name));
        for path in [&first, &newest, &older] {
            video(path);
        }
        let (window, taken, over) = edit(first);
        let mpv = window.model().mpv().expect("mpv");
        window.emit(Input::AddInOrder(vec![newest.clone(), older.clone()]));
        wait("files", || taken.borrow().joined.is_some());
        let then: Vec<_> = {
            let taken = taken.borrow();
            let joined = taken.joined.iter().flat_map(|joined| &joined.then);
            joined.map(|clip| clip.path.clone()).collect()
        };
        assert_eq!(then, [newest, older]);
        goes_with_all_it_has(window, &over, mpv);
    }

    /// Files of a camera come in the order they were made, play as one video and
    /// leave in one step.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn several_files_become_one_video() {
        let folder = tempfile::tempdir().expect("folder");
        let named = |name: &str| folder.path().join(name);
        let (first, later) = (named("first.mkv"), named("VID_20240102_101010.mkv"));
        let photo = named("IMG_20240103_101010.png");
        video(&first);
        video(&later);
        make(|ffmpeg| {
            ffmpeg
                .args(["-f", "lavfi", "-i"])
                .args(["color=c=red:s=90x160", "-frames:v", "1"])
                .arg(&photo)
        });
        let (window, taken, over) = edit(first);
        let mpv = window.model().mpv().expect("mpv");
        let then = || -> Vec<PathBuf> {
            let taken = taken.borrow();
            let joined = taken.joined.iter().flat_map(|joined| &joined.then);
            joined.map(|clip| clip.path.clone()).collect()
        };
        let is_at = |place: usize| {
            let model = window.model();
            model.is_loaded && model.film.place() == place
        };

        window.emit(Input::Add(vec![
            photo.clone(),
            later.clone(),
            named("none"),
        ]));
        wait("files", || then() == [later.clone(), photo.clone()]);
        assert_eq!(taken.borrow().sources.len(), 3);
        assert!(window.model().shows_cards());

        window.emit(Input::Cut(CutAction::SeekBy(1.7)));
        window.emit(Input::Cut(CutAction::TogglePlay));
        wait("second clip", || is_at(1));
        wait("its picture", || !window.model().parts.cover.is_visible());
        window.emit(Input::Cut(CutAction::SeekBy(1.7)));
        wait("photo", || is_at(2));
        assert!(window.model().is_playing);
        wait("sides of the photo", || {
            window.model().parts.beside.is_drawn()
        });
        window.emit(Input::ShowFor(3.0));
        window.emit(Input::Cut(CutAction::SeekBy(2.8)));
        wait("last end", || window.model().is_ended);
        window.emit(Input::Cut(CutAction::TogglePlay));
        wait("beginning", || is_at(0) && !mpv.is_paused());

        let time = window.model().bottom.transport.time.entry.clone();
        time.grab_focus();
        time.set_text("0:02,5");
        time.emit_activate();
        wait("time typed", || is_at(1));
        wait("time followed again", || time.text() != "0:02,5");
        drop(time);
        window.emit(Input::Cut(CutAction::Seek(0.0)));
        wait("beginning again", || is_at(0));

        let id = window.model().film.clip(2).id;
        window.emit(Input::MoveClip(id, 0));
        wait("photo first", || taken.borrow().path == photo);
        assert_eq!(taken.borrow().edits.cuts[0].stop, 3.0);
        window.emit(Input::ChooseClip(id, None));
        wait("photo", || is_at(0));
        window.emit(Input::Cut(CutAction::Unmark));
        wait("photo gone", || then() == [later.clone()]);
        for _ in 0..4 {
            window.emit(Input::Undo);
        }
        wait("one video", || taken.borrow().joined.is_none());
        wait("its tray", || window.model().marking.is_open());
        goes_with_all_it_has(window, &over, mpv);
    }

    /// What goes or greys under the keyboard hands it to what comes next, never
    /// to the first button of the window.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn the_keyboard_stays_where_it_works() {
        let folder = tempfile::tempdir().expect("folder");
        let files = ["first.mkv", "later.mkv"].map(|name| folder.path().join(name));
        for file in &files {
            video(file);
        }
        let (window, _taken, over) = edit(files[0].clone());
        let mpv = window.model().mpv().expect("mpv");
        window.emit(Input::Add(vec![files[1].clone()]));
        wait("a film", || window.model().shows_cards());
        assert!(window.model().bottom.has_focus());
        let press = |tip: &str| {
            let mut parts = descendants(window.widget());
            let button = parts.find(|part| part.tooltip_text().as_deref() == Some(tip));
            let button = button.and_downcast::<gtk::Button>().expect(tip);
            wait(tip, || button.is_mapped());
            assert!(button.grab_focus(), "{tip}");
            button.emit_clicked();
        };
        let held = || RootExt::focus(window.widget()).expect("a focus");

        press("Move one place later");
        wait("the other place", || window.model().film.place() == 1);
        let tip = held().tooltip_text();
        assert_eq!(tip.as_deref(), Some("Move one place earlier"));

        press("Choose the segments that stay or that leave");
        wait("the tray", || window.model().marking.is_open());
        assert!(window.model().marking.tray.has_focus());
        window.emit(Input::LeaveParts);
        wait("the cards", || window.model().bottom.has_focus());

        window.emit(Input::Use(Tool::Colors));
        let slider = || {
            let content = window.model().side.root.visible_child().expect("a page");
            descendants(&content).find_map(|part| part.downcast::<gtk::Scale>().ok())
        };
        wait("the colors", || slider().is_some());
        let first = slider().expect("a slider");
        assert!(first.grab_focus());
        window.emit(Input::Mirror(true));
        window.emit(Input::Undo);
        wait("the rows made anew", || {
            slider().is_some_and(|slider| slider != first)
        });
        assert_eq!(held(), slider().expect("a slider"));
        goes_with_all_it_has(window, &over, mpv);
    }

    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn a_crop_goes_to_all_the_videos() {
        let folder = tempfile::tempdir().expect("folder");
        let files = ["first.mkv", "later.mkv"].map(|name| folder.path().join(name));
        for file in &files {
            video(file);
        }
        let (window, taken, over) = edit(files[0].clone());
        let mpv = window.model().mpv().expect("mpv");
        window.emit(Input::Add(vec![files[1].clone()]));
        wait("a film", || window.model().shows_cards());
        let crops = || {
            let taken = taken.borrow();
            let then = taken.joined.as_ref().map(|joined| &joined.then[0]);
            (taken.edits.crop, then.and_then(|then| then.edits.crop))
        };
        window.emit(Input::Use(Tool::Crop));
        window.emit(Input::Shape(Some(1.0)));
        wait("a square", || {
            crops()
                .0
                .is_some_and(|crop| (crop.width, crop.height) == (200, 200))
        });
        assert_eq!(crops().1, None);
        window.emit(Input::UseInAll(Tool::Crop));
        wait("two squares", || {
            crops().1.is_some() && crops().0 == crops().1
        });
        window.emit(Input::Undo);
        wait("one square", || crops().1.is_none());
        goes_with_all_it_has(window, &over, mpv);
    }

    /// What lies over any of the videos is there, is chosen from any of them and
    /// is brought to when it shows.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn videos_are_seen_from_nearer() {
        let folder = tempfile::tempdir().expect("folder");
        let files = ["first.mkv", "later.mkv"].map(|name| folder.path().join(name));
        video(&files[0]);
        make(|ffmpeg| {
            ffmpeg
                .arg("-i")
                .arg(&files[0])
                .args(["-t", "1", "-c", "copy"])
                .arg(&files[1])
        });
        let (window, taken, over) = edit(files[0].clone());
        let mpv = window.model().mpv().expect("mpv");
        window.emit(Input::OnTop(OnTopAct::AddFile(files[1].clone())));
        let boxes = || window.model().parts.on_top.boxes();
        let is_video = |shown: &Shown| matches!(shown.face, Face::Video(_));
        wait("a video on top", || boxes().iter().any(is_video));
        window.emit(Input::Add(vec![files[1].clone()]));
        wait("a film", || window.model().shows_cards());

        let is_near = || window.model().bottom.near.root.is_mapped();
        assert!(!is_near());
        let look_closer = |is_on: bool| {
            let model = window.model();
            model.bottom.transport.look_closer.set_active(is_on);
        };
        look_closer(true);
        wait("the row", is_near);
        let is_at = |place: usize| {
            let model = window.model();
            model.is_loaded && model.film.place() == place
        };
        let ids = [0, 1].map(|place| window.model().film.clip(place).id);
        window.model().mpv().expect("mpv").play();
        window.emit(Input::ChooseClip(ids[1], None));
        // As when mpv tells of the first one too late.
        window.emit(Input::Player(PlayerEvent::FileLoaded));
        wait("the second", || window.model().film.place() == 1);
        wait("its picture", || is_at(1));
        let is_still = || window.model().mpv().expect("mpv").is_paused();
        assert!(is_still(), "it would play on to another one");
        let duration = window.model().marking.marks.duration();
        assert!((duration - 1.0).abs() < 0.1, "{duration}");
        window.emit(Input::Title(TitleAct::Add));
        window.emit(Input::Title(TitleAct::Text("Natal".to_owned())));
        let names = || -> Vec<String> {
            descendants(&window.model().bottom.near.timeline)
                .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                .map(|name| name.label().into())
                .collect()
        };
        wait("all names", || {
            let names = names();
            names.len() == 4 && names.contains(&"Natal".to_owned())
        });

        window.emit(Input::Laid(LaidAct::ChooseIn(ids[0], Laid::OnTop(0))));
        wait("that of the first", || {
            is_at(0) && window.model().chosen == Some(Laid::OnTop(0))
        });
        window.emit(Input::Laid(LaidAct::ChooseIn(ids[1], Laid::Title(0))));
        wait("the title", || {
            is_at(1) && window.model().chosen == Some(Laid::Title(0))
        });
        let shown = || {
            let taken = taken.borrow();
            taken.joined.as_ref().map(|joined| {
                let shown = joined.then[0].edits.titles[0].shown;
                (shown.start, shown.stop)
            })
        };
        // The second video begins at 2 seconds of the film.
        for (grasp, told, expected) in [
            (Grasp::Stop, 2.8, (0.0, 0.8)),
            (Grasp::Start, 2.3, (0.3, 0.8)),
            (Grasp::All, 9.0, (0.5, 1.0)),
        ] {
            window.emit(Input::Laid(LaidAct::Time(grasp, told)));
            wait("its time", || {
                shown().is_some_and(|(start, stop)| {
                    (start - expected.0).abs() < 0.05 && (stop - expected.1).abs() < 0.05
                })
            });
        }
        look_closer(false);
        wait("the cards", || !is_near());
        // A test beside this one may hold the file of the settings, and the
        // window waits for what was not written.
        wait("the choice written", || {
            let is_written = !Settings::any_unsaved();
            if !is_written {
                let _ = Settings::for_video().request_flush();
            }
            is_written
        });
        goes_with_all_it_has(window, &over, mpv);
    }

    /// Files added to the start page become a video, which is left for those
    /// kept with all that was changed in it.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn a_video_begins_and_is_left() {
        let folder = tempfile::tempdir().expect("folder");
        let named = |name: &str| folder.path().join(name);
        let files = ["VID_20240102_101010.mkv", "VID_20240101_101010.mkv"].map(named);
        for path in &files {
            video(path);
        }
        let window = launch();
        let begun = Rc::new(RefCell::new(None));
        let (request, _) = started({
            let begun = Rc::clone(&begun);
            move |what| _ = begun.replace(Some(what))
        });
        let has_start = || {
            let page = &window.model().start_page;
            page.root.is_mapped() && page.back.is_mapped()
        };
        window.emit(Input::Start(Box::new(request)));
        wait("start page", has_start);
        window.emit(Input::GoOn(7));
        let dialog = || window.widget().visible_dialog();
        wait("what is missing", || dialog().is_some());
        assert!(begun.borrow().is_none());
        dialog().expect("a dialog").force_close();

        window.emit(Input::Add([&files[..], &[named("none")]].concat()));
        wait("video", || begun.borrow().is_some());
        let Some(Begun::New(made)) = begun.take() else {
            panic!("a new video");
        };
        assert_eq!((&made.path, made.sources.len()), (&files[1], 2));
        let (taken, _) = change(&window, *made);
        assert!(!has_start());
        window.emit(Input::Turn { is_right: true });
        window.emit(Input::GoHome);
        wait("start page again", has_start);
        assert_eq!(taken.borrow().edits.turn, Turn::Right);

        let mpv = window.model().mpv().expect("mpv");
        let (mut request, over) = started(|_| {});
        request.kept = vec![request.kept[0].clone(); 24];
        (1..)
            .zip(&mut request.kept)
            .for_each(|(id, edit)| edit.id = id);
        window.emit(Input::Start(Box::new(request)));
        let names_oldest = || window.model().start_page.note.label().contains("gone.mkv");
        wait("which one leaves", names_oldest);
        window.emit(Input::Forgotten(3));
        wait("room for another", || !names_oldest());
        goes_with_all_it_has(window, &over, mpv);
    }

    /// With photos and videos it goes into the new video, and into the one that
    /// is open; alone it begins none.
    #[test]
    #[ignore = "requires an isolated GTK session and home"]
    fn an_added_song_is_the_music() {
        let folder = tempfile::tempdir().expect("folder");
        let named = |name: &str| folder.path().join(name);
        let [path, song, other] = ["film.mkv", "song.wav", "other.wav"].map(named);
        video(&path);
        for song in [&song, &other] {
            make(|ffmpeg| ffmpeg.args(["-f", "lavfi", "-i", "sine=d=3"]).arg(song));
        }
        Settings::for_video().put_string(keys::AUDIO_OUTPUT, "null");
        let window = launch();
        let dialog = || window.widget().visible_dialog();
        let (mut request, _) = started(|_| panic!("a video of a song alone"));
        request.files = vec![song.clone()];
        window.emit(Input::Start(Box::new(request)));
        wait("why not", || dialog().is_some());
        dialog().expect("a dialog").force_close();

        let begun = Rc::new(RefCell::new(None));
        let (mut request, _) = started({
            let begun = Rc::clone(&begun);
            move |what| _ = begun.replace(Some(what))
        });
        request.files = vec![song.clone(), path.clone()];
        window.emit(Input::Start(Box::new(request)));
        wait("video", || begun.borrow().is_some());
        let Some(Begun::New(made)) = begun.take() else {
            panic!("a new video");
        };
        assert_eq!((&made.path, made.sources.len()), (&path, 1));
        let heard = |video: &Edited| video.music.as_ref().map(|music| music.path.clone());
        assert_eq!(heard(&made), Some(song));

        let (taken, over) = change(&window, *made);
        window.emit(Input::Add(vec![other.clone()]));
        wait("the other", || {
            heard(&taken.borrow()).as_ref() == Some(&other)
        });
        assert!(taken.borrow().joined.is_none() && dialog().is_none());
        over.cancel();
        wait("end", || !window.widget().is_realized());
    }

    /// The list takes no more, and every widget of the window goes.
    fn goes_with_all_it_has(
        window: Controller<Editor>,
        over: &gio::Cancellable,
        mpv: Arc<MpvBackend>,
    ) {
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
