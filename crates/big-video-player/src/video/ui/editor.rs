//! The editor: one video of the converter's list in a window of its own,
//! changed while it plays. The list takes every change at once, so there is
//! nothing to save. `adding` brings files in, `row` holds and shows them under
//! the picture, `over_picture` has what lies over it and `tools` the pages
//! beside it. `picture` makes mpv show the changes, `playback` follows it, and
//! marking the parts is shared with the cutting screen.

mod adding;
mod drag;
mod in_step;
mod layout;
mod over_picture;
mod picture;
mod playback;
mod row;
mod saving;
#[cfg(test)]
mod tests;
mod tools;
mod window_keys;

use std::ops::RangeFrom;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use big_converter_ui::{OnlyWindow, PauseAct, Search, SearchNews, least_window};
use big_gtk_kit::dialog::WeakDialog;
use big_gtk_kit::timer::OnceTimer;
use big_media_convert::{Brightness, Cancel, Crop, Error, Fill, Look};
use big_media_data::i18n::i18n;
use big_media_data::settings::{Settings, keys};
use big_media_runtime::app::close_after_writes;
use big_media_runtime::audio_effects::present_equalizer;
use big_media_runtime::player::mpv_backend::{MpvBackend, PlayerEvent};
use big_media_widgets::input::debounce::finish_resting;
use big_relm4_components::feedback::announce::announce_from_window;
use big_video_converter::{
    EditRequest, Edited, Edits, News, Saving, Shape, StartRequest, turned_text,
};
use gtk::glib;
use relm4::{Component, ComponentParts, ComponentSender};

use self::adding::files::{FileRead, Files};
use self::adding::start_page::StartPage;
use self::layout::Widgets;
use self::over_picture::covers::CoverAct;
use self::over_picture::on_top::{OnTopAct, Stills};
use self::over_picture::overlay_selection::{Laid, LaidAct};
use self::over_picture::playing_on_top::Playing;
use self::over_picture::titles::TitleAct;
use self::picture::Picture;
use self::playback::bring_up;
use self::row::bottom::Bottom;
use self::row::clips::{Adding, Start};
use self::row::film::Film;
use self::row::laid_strip::LaidStrip;
use self::row::photo_clock::PhotoClock;
use self::tools::color_table::TableAct;
use self::tools::crop::Grip;
use self::tools::music::Song;
use self::tools::pauses::Finder;
use self::tools::side::{Shown, Side, Tool};
use self::tools::sound_pane::SoundAct;
use self::window_keys::{KEYS, add_actions, follow_keys, give_keys_back, leave_keys_to_video};
use crate::video::ui::appearance::load_style;
use crate::video::ui::marking::session::Marking;
use crate::video::ui::video_shell::cutting::CutAction;
use crate::video::ui::video_shell::dialogs::{TILE_STILL, video_still};
use crate::video::ui::video_shell::edits::Rectangle;
use crate::video::ui::video_shell::playback::toggle_play;
use crate::video::ui::video_shell::render::Screen;

/// The row of buttons above and the tray under the picture need it.
const LEAST_WIDTH: f64 = 480.0;
const DEFAULT_SIZE: (i32, i32) = (1200, 760);
/// mpv takes a change of several properties one by one.
const SETTLED: Duration = Duration::from_millis(60);
/// A slider moved on is told to the list once it rests.
const RESTED: Duration = Duration::from_millis(300);
/// The rows of a tool hand mpv what was last typed this late at most.
const ROWS_WAIT: Duration = Duration::from_millis(450);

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
pub enum Input {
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
    widgets: Widgets,
    bottom: Bottom,
    screen: Screen,
    picture: Picture,
    marking: Marking,
    /// When what lies over the open clip shows, over the graph.
    laid_strip: LaidStrip,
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
        let laid_strip = LaidStrip::new(&input);
        marking.tray.put_over_graph(&laid_strip);
        marking.tray.graph.waveform.connect_view({
            let laid_strip = laid_strip.downgrade();
            move |view, position| {
                if let Some(laid_strip) = laid_strip.upgrade() {
                    laid_strip.follow(view, position);
                }
            }
        });
        let side = Side::new(&input);
        let screen = Screen::new();
        let bottom = Bottom::new(&marking.tray.root, &input);
        let start_page = StartPage::new(&input);
        let widgets = layout::build(&root, &screen, &side.root, &bottom, &start_page, &input);
        bring_up(&root, &screen, &widgets, &settings, &input);
        remember_closer(&bottom.transport.look_closer, &settings, &input);
        add_actions(&root, &settings, &input);
        give_keys_back(&root);
        let timeline = &bottom.near.timeline;
        follow_keys(
            &root,
            &widgets.column,
            &side.root,
            timeline,
            &settings,
            &input,
        );
        for beside in [
            marking.tray.root.upcast_ref::<gtk::Widget>(),
            widgets.picture.upcast_ref(),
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
            widgets,
            bottom,
            screen,
            picture: Picture::new(&settings),
            marking,
            laid_strip,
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
            Input::EngineFailed(message) => self.widgets.notice.show(&message),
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

    /// Show marks that the tray did not make.
    fn show_marks(&mut self) {
        if self.marking.is_open() {
            let position = self.mpv().map_or(0.0, |mpv| mpv.get_position());
            self.marking.show(position);
        }
        self.show_steps();
        self.fit_tray();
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
        self.widgets.crop_frame.set_visible(is_cropping);
        if let Some(seen) = seen {
            let inside = seen.shown(edits.crop);
            let around = if is_cropping { seen.whole() } else { inside };
            self.place_picture(seen.ratio(around), is_cropping, &mpv);
            if let Some(pane) = self.side.crop_pane() {
                self.widgets.crop_frame.show(seen, inside, self.ratio);
                pane.show(seen, inside, self.ratio);
            }
        }
        self.list_laid();
        self.show_steps();
    }

    /// Whether there are steps to go back or forth and a video left to convert.
    fn show_steps(&mut self) {
        self.film.notice(&self.marking.marks);
        self.widgets.undo.set_sensitive(self.film.can_undo());
        self.widgets.redo.set_sensitive(self.film.can_redo());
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
        self.widgets.told.set_label(&told);
        self.widgets.told.set_visible(!told.is_empty());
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
