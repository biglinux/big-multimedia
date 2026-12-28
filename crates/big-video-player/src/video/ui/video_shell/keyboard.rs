//! Window-level keyboard shortcuts for the video player.
//!
//! [`crate::video::keybindings::SHORTCUTS`] is the display/rebind catalog; this
//! module is what makes the bare-key bindings actually *do* something. An
//! `EventControllerKey` on the content root maps each pressed accelerator to its
//! action id and dispatches it: menu/toggle actions go through
//! [`VideoShellInput`], playback primitives (seek / volume / speed / frame-step)
//! drive the live mpv backend directly. Mirrors the audio player's controller
//! (`big_audio_player::audio::ui::audio_shell` key handler).

use super::*;

use crate::video::keybindings::build_single_key_map;
use big_media_app::keybindings::focus_accepts_text;
use big_media_components::key_answer::KeyAnswer;
use big_media_components::player_chrome::{speed_label_text, volume_readout};
use big_media_components::seek_bar::{SEEK_LONG_SECS, SEEK_SHORT_SECS};
use big_media_components::time::playback_time;
use big_media_runtime::playback_shortcuts::{MediaKey, ShortcutKeys, media_key};

const VOLUME_STEP: f64 = 5.0;
const SPEED_STEP: f64 = 0.1;
const SPEED_MIN: f64 = 0.25;
const SPEED_MAX: f64 = 4.0;
const PANSCAN_STEP: f64 = 0.1;

/// Install the keyboard shortcuts and the keys of the cutting screen, which is
/// open while `cutting` (I and O mark the start and end of a part, Esc steps
/// out).
///
/// Controllers on the content root see a key only when the focus is inside
/// it. Clicking the video focuses nothing, and the focus also goes away when
/// the auto-hidden OSD takes the focused button with it: the key then goes to
/// the window alone, and the window's own bindings eat Space and the arrows.
/// A capture-phase controller on the window handles exactly that case, the
/// window with no focus widget, so a dialog or a sidebar list holding the
/// focus keeps its keys. It also takes Space from a button of the OSD
/// (`osd_areas`), where it would press the button again instead of pausing;
/// Enter still presses it.
pub(super) fn wire_keyboard_shortcuts(
    root: &gtk::Box,
    mpv: &Rc<RefCell<Option<Arc<MpvBackend>>>>,
    tv: &Rc<big_media_runtime::cast::tv::TvLink>,
    settings: &Settings,
    sender: &ComponentSender<VideoShell>,
    cutting: Rc<Cell<bool>>,
    popovers: &[gtk::Popover],
    osd_areas: &[gtk::Widget],
) {
    let input = sender.input_sender().clone();
    let shortcuts = Rc::new(Shortcuts {
        keys: ShortcutKeys::new(settings.clone(), build_single_key_map),
        mpv: mpv.clone(),
        tv: tv.clone(),
        input: input.clone(),
        settings: settings.clone(),
        popovers: popovers.iter().map(ObjectExt::downgrade).collect(),
        is_cutting: Rc::clone(&cutting),
        root: root.downgrade(),
        key_answer: KeyAnswer::default(),
    });

    // The cutting keys run before the normal map, and only on their screen, so
    // outside it I, O and Esc keep their usual meaning.
    let menus = Rc::clone(&shortcuts);
    let mark = Rc::new(
        move |keyval: gtk::gdk::Key, state: gtk::gdk::ModifierType| {
            if !cutting.get() {
                return glib::Propagation::Proceed;
            }
            let Some(action) = cutting_action(keyval, state) else {
                return glib::Propagation::Proceed;
            };
            let closes_menu =
                keyval == gtk::gdk::Key::Escape && close_open_popovers(&menus.popovers);
            if !closes_menu {
                let _ = input.send(VideoShellInput::Cut(action));
            }
            glib::Propagation::Stop
        },
    );

    let mark_controller = gtk::EventControllerKey::new();
    mark_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    mark_controller.connect_key_pressed({
        let mark = Rc::clone(&mark);
        move |controller, keyval, _code, state| {
            // Escape is no text: on the cutting screen it leaves a time field.
            if keyval != gtk::gdk::Key::Escape
                && controller
                    .widget()
                    .is_some_and(|widget| focus_accepts_text(&widget))
            {
                return glib::Propagation::Proceed;
            }
            mark(keyval, state)
        }
    });
    root.add_controller(mark_controller);

    let key_controller = gtk::EventControllerKey::new();
    key_controller.connect_key_pressed({
        let shortcuts = shortcuts.clone();
        move |controller, keyval, _code, state| {
            let in_text = controller
                .widget()
                .is_some_and(|widget| focus_accepts_text(&widget));
            if !in_text
                && matches!(keyval, gtk::gdk::Key::space | gtk::gdk::Key::KP_Space)
                && controller
                    .widget()
                    .and_then(|widget| widget.root())
                    .and_then(|root| gtk::prelude::RootExt::focus(&root))
                    .is_some_and(|focus| activate_on_space(&focus))
            {
                return glib::Propagation::Stop;
            }
            // In a card beside the video the arrows move between its
            // controls, as in a dialog, never seeking or changing the volume.
            if !in_text
                && let Some(direction) = arrow_direction(keyval)
                && let Some(panel) = controller
                    .widget()
                    .and_then(|widget| widget.root())
                    .and_then(|root| gtk::prelude::RootExt::focus(&root))
                    .and_then(|focus| super::panel::panel_holding(&focus))
            {
                panel.child_focus(direction);
                return glib::Propagation::Stop;
            }
            shortcuts.handle(keyval, state, in_text)
        }
    });
    root.add_controller(key_controller);

    let window_controller = gtk::EventControllerKey::new();
    window_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    let osd_areas: Vec<glib::WeakRef<gtk::Widget>> =
        osd_areas.iter().map(ObjectExt::downgrade).collect();
    window_controller.connect_key_pressed(move |controller, keyval, _code, state| {
        let Some(window) = controller.widget().and_downcast::<gtk::Window>() else {
            return glib::Propagation::Proceed;
        };
        match gtk::prelude::GtkWindowExt::focus(&window) {
            None => {
                if mark(keyval, state) == glib::Propagation::Stop {
                    return glib::Propagation::Stop;
                }
                shortcuts.handle(keyval, state, false)
            }
            Some(focus)
                if is_osd_button(&focus, &osd_areas)
                    && shortcuts.keys.action_for(keyval, state).as_deref()
                        == Some("play-pause") =>
            {
                shortcuts.handle(keyval, state, false)
            }
            Some(_) => glib::Propagation::Proceed,
        }
    });
    big_media_app::keybindings::attach_to_window(root, window_controller);
}

/// Have `act` undo and redo from `entry` too while `is_free` says that nothing
/// typed waits in it. An entry takes these keys even with no undo of its own.
pub(in crate::video::ui) fn undo_from_entry<E: IsA<gtk::Widget> + IsA<gtk::Editable>>(
    entry: &E,
    is_free: impl Fn(&E) -> bool + 'static,
    act: impl Fn(super::cutting::CutAction) + 'static,
) {
    use super::cutting::CutAction;
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let field = entry.downgrade();
    keys.connect_key_pressed(move |_, key, _, state| {
        let is_free = field.upgrade().is_some_and(|entry| is_free(&entry));
        match cutting_action(key, state) {
            Some(step @ (CutAction::Undo | CutAction::Redo)) if is_free => {
                act(step);
                gtk::glib::Propagation::Stop
            }
            _ => gtk::glib::Propagation::Proceed,
        }
    });
    entry.add_controller(keys);
}

/// What a key does on the cutting screen.
pub(in crate::video::ui) fn cutting_action(
    key: gtk::gdk::Key,
    state: gtk::gdk::ModifierType,
) -> Option<super::cutting::CutAction> {
    use super::cutting::CutAction;
    use gtk::gdk::{Key, ModifierType};
    let modifiers = state
        & (ModifierType::CONTROL_MASK
            | ModifierType::SHIFT_MASK
            | ModifierType::ALT_MASK
            | ModifierType::SUPER_MASK);
    let undoes = matches!(key, Key::z | Key::Z);
    if undoes && modifiers == ModifierType::CONTROL_MASK {
        return Some(CutAction::Undo);
    }
    if undoes && modifiers == ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK {
        return Some(CutAction::Redo);
    }
    if !(modifiers - ModifierType::SHIFT_MASK).is_empty() {
        return None;
    }
    Some(match key {
        Key::i | Key::I => CutAction::Begin,
        Key::o | Key::O => CutAction::Finish,
        Key::Delete | Key::KP_Delete => CutAction::Unmark,
        Key::Escape => CutAction::Escape,
        _ => return None,
    })
}

/// What the shortcut `action` does where parts are marked: seeks end at the
/// very time, not at a picture near it as they may while watching.
pub(in crate::video::ui) fn playback_action(action: &str) -> Option<super::cutting::CutAction> {
    use super::cutting::CutAction;
    Some(match action {
        "play-pause" => CutAction::TogglePlay,
        "seek-forward" => CutAction::SeekBy(SEEK_SHORT_SECS),
        "seek-backward" => CutAction::SeekBy(-SEEK_SHORT_SECS),
        "seek-forward-long" => CutAction::SeekBy(SEEK_LONG_SECS),
        "seek-backward-long" => CutAction::SeekBy(-SEEK_LONG_SECS),
        "frame-step" => CutAction::Frame { forward: true },
        "frame-back-step" => CutAction::Frame { forward: false },
        _ => return None,
    })
}

/// Activate `focus` as Space would, `true` when it took the key. GTK gives a
/// focused list row or switch the key only after this controller, which
/// would pause the video instead; a widget with nothing to activate (the
/// video, a slider) leaves Space to play and pause.
pub(in crate::video::ui) fn activate_on_space(focus: &gtk::Widget) -> bool {
    if let Some(row) = focus.downcast_ref::<gtk::ListBoxRow>()
        && !row.is_activatable()
    {
        return false;
    }
    focus.activate()
}

/// A button on the header or the control bar, outside any of their menus.
fn is_osd_button(focus: &gtk::Widget, osd_areas: &[glib::WeakRef<gtk::Widget>]) -> bool {
    focus.is::<gtk::Button>()
        && focus.ancestor(gtk::Popover::static_type()).is_none()
        && osd_areas
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .any(|area| focus.is_ancestor(&area))
}

/// What the shortcut keys act on.
struct Shortcuts {
    keys: ShortcutKeys,
    mpv: Rc<RefCell<Option<Arc<MpvBackend>>>>,
    tv: Rc<big_media_runtime::cast::tv::TvLink>,
    input: relm4::Sender<VideoShellInput>,
    settings: Settings,
    /// The control-bar and header menus: Escape closes them first.
    popovers: Vec<glib::WeakRef<gtk::Popover>>,
    is_cutting: Rc<Cell<bool>>,
    root: glib::WeakRef<gtk::Box>,
    key_answer: KeyAnswer,
}

impl Shortcuts {
    // kept: the audio player's handler differs: there a text field lets the
    // keys it has no use for act, and Ctrl+Y redoes.
    fn handle(
        &self,
        keyval: gtk::gdk::Key,
        state: gtk::gdk::ModifierType,
        in_text: bool,
    ) -> glib::Propagation {
        // Read the same volume ceiling the slider uses, so the keyboard step
        // reaches the >100% boost region instead of a hardcoded 100 cap.
        let volume_max = f64::from(self.settings.volume_max_percent());
        // Hardware media keys fire regardless of focus.
        if let Some(action) = media_key_action(keyval)
            && dispatch_video_shortcut(action, &self.mpv, &self.tv, &self.input, volume_max)
        {
            return glib::Propagation::Stop;
        }
        // A text field has no use for a function key.
        if in_text && !is_function_key(keyval) {
            return glib::Propagation::Proceed;
        }
        if keyval == gtk::gdk::Key::Escape && close_open_popovers(&self.popovers) {
            return glib::Propagation::Stop;
        }
        let Some(action) = self.keys.action_for(keyval, state) else {
            return glib::Propagation::Proceed;
        };
        if self.is_cutting.get()
            && let Some(action) = playback_action(&action)
        {
            let _ = self.input.send(VideoShellInput::Cut(action));
            return glib::Propagation::Stop;
        }
        if dispatch_video_shortcut(&action, &self.mpv, &self.tv, &self.input, volume_max) {
            self.answer(action);
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    }

    /// Tell a screen reader what the keys of `action` left playing. A TV
    /// answers later than the keys rest, and shows it on its own screen.
    fn answer(&self, action: String) {
        let (Some(root), Some(mpv)) = (self.root.upgrade(), self.mpv.borrow().clone()) else {
            return;
        };
        if self.tv.attached().is_none() && key_answer(&action, &mpv).is_some() {
            let mpv = Arc::downgrade(&mpv);
            self.key_answer
                .say_rested(&root, move |_| key_answer(&action, &*mpv.upgrade()?));
        }
    }
}

/// What the shortcut `action` changed, as the controls show it; nothing for
/// one that opens something or is heard.
fn key_answer(action: &str, mpv: &MpvBackend) -> Option<String> {
    Some(match action {
        "seek-forward" | "seek-backward" | "seek-forward-long" | "seek-backward-long"
        | "revert-seek" | "frame-step" | "frame-back-step" | "chapter-next" | "chapter-prev"
        | "chapter-next-alt" | "chapter-prev-alt" | "sub-seek-forward" | "sub-seek-backward" => {
            playback_time(mpv.get_position())
        }
        "volume-up" | "volume-down" | "mute" => volume_readout(mpv.get_volume(), mpv.get_mute()),
        "speed-up" | "speed-down" | "speed-reset" => speed_label_text(mpv.get_speed()),
        "play-pause" if mpv.is_paused() => i18n("Paused"),
        "play-pause" => i18n("Playing"),
        _ => return None,
    })
}

fn is_function_key(keyval: gtk::gdk::Key) -> bool {
    use gtk::{gdk::Key, glib::translate::IntoGlib};
    (Key::F1.into_glib()..=Key::F12.into_glib()).contains(&keyval.into_glib())
}

/// Pop down every open menu in `popovers`; `true` when one was open.
fn close_open_popovers(popovers: &[glib::WeakRef<gtk::Popover>]) -> bool {
    let mut closed = false;
    for popover in popovers.iter().filter_map(glib::WeakRef::upgrade) {
        if popover.is_visible() {
            popover.popdown();
            closed = true;
        }
    }
    closed
}

/// Play what the clipboard holds: a stream URL, a `file://` URI or a path to
/// a file that exists.
pub(super) fn paste_and_play(root: &gtk::Box, sender: &ComponentSender<VideoShell>) {
    let clipboard = root.clipboard();
    let sender = sender.clone();
    glib::spawn_future_local(async move {
        let Ok(Some(text)) = clipboard.read_text_future().await else {
            return;
        };
        let text = text.trim();
        let target = super::dialogs::accepted_open_url(text).or_else(|| {
            let path = gtk::gio::File::for_commandline_arg(text).path()?;
            path.is_file()
                .then(|| big_media_engines::url::path_text(&path).into_owned())
        });
        if let Some(target) = target {
            let _ = sender
                .input_sender()
                .send(VideoShellInput::OpenFiles(vec![target]));
        }
    });
}

/// Map a shortcut action id to its effect. Menu/toggle actions are sent as shell
/// messages; playback primitives drive the live mpv backend directly. Returns
/// `false` for actions with no live target (e.g. mpv not up) so the key event
/// keeps propagating.
fn dispatch_video_shortcut(
    action: &str,
    mpv: &Rc<RefCell<Option<Arc<MpvBackend>>>>,
    tv: &Rc<big_media_runtime::cast::tv::TvLink>,
    input: &relm4::Sender<VideoShellInput>,
    volume_max: f64,
) -> bool {
    use VideoShellInput as In;
    let message = match action {
        "play-pause" => Some(In::TogglePlayback),
        "fullscreen" | "fullscreen-f11" => Some(In::ToggleFullscreen),
        "exit-fullscreen" => Some(In::Escape),
        "screenshot" => Some(In::Screenshot),
        "goto-time" => Some(In::ShowGotoTime),
        "media-info" => Some(In::ShowMediaInfo),
        "main-menu" => Some(In::TogglePanel),
        "open-file" => Some(In::ShowOpenFile),
        "open-url" => Some(In::ShowOpenUrl),
        "toggle-files-sidebar" => Some(In::ToggleFilesSidebar),
        "toggle-playlist-sidebar" => Some(In::TogglePlaylistSidebar),
        "playlist-next" => Some(In::Controls(VideoControlsBarOutput::Next)),
        "playlist-prev" => Some(In::Controls(VideoControlsBarOutput::Previous)),
        "crop" => Some(In::ShowPanel(super::panel::PanelPage::Framing)),
        "music-shuffle" => Some(In::ToggleShuffle),
        "music-repeat" => Some(In::CycleRepeat),
        "paste-play" => Some(In::PastePlay),
        _ => None,
    };
    if let Some(message) = message {
        let _ = input.send(message);
        return true;
    }

    // While a TV has the controls, seeking and volume keys drive it.
    if let Some(state) = tv.attached() {
        let volume = state.volume.unwrap_or(1.0);
        match action {
            "seek-forward" => tv.seek_by(SEEK_SHORT_SECS),
            "seek-backward" => tv.seek_by(-SEEK_SHORT_SECS),
            "seek-forward-long" => tv.seek_by(SEEK_LONG_SECS),
            "seek-backward-long" => tv.seek_by(-SEEK_LONG_SECS),
            "volume-up" | "volume-down" => {
                let step = VOLUME_STEP / 100.0;
                tv.set_volume(if action == "volume-up" {
                    volume + step
                } else {
                    volume - step
                });
                if state.muted == Some(true) {
                    tv.set_muted(false);
                }
            }
            "mute" => tv.set_muted(state.muted != Some(true)),
            // Speed and frame steps have no meaning on a TV stream.
            _ => return false,
        }
        return true;
    }

    // Playback primitives: drive the backend directly (no shell round-trip).
    let Some(mpv) = mpv.borrow().as_ref().cloned() else {
        return false;
    };
    match action {
        "seek-forward" => mpv.seek(SEEK_SHORT_SECS),
        "seek-backward" => mpv.seek(-SEEK_SHORT_SECS),
        "seek-forward-long" => mpv.seek(SEEK_LONG_SECS),
        "seek-backward-long" => mpv.seek(-SEEK_LONG_SECS),
        // As the slider does, asking for a level asks for sound.
        "volume-up" => {
            mpv.set_volume((mpv.get_volume() + VOLUME_STEP).min(volume_max));
            mpv.set_mute(false);
        }
        "volume-down" => {
            mpv.set_volume((mpv.get_volume() - VOLUME_STEP).max(0.0));
            mpv.set_mute(false);
        }
        "mute" => mpv.toggle_mute(),
        "speed-up" => mpv.step_speed(SPEED_STEP, SPEED_MIN, SPEED_MAX),
        "speed-down" => mpv.step_speed(-SPEED_STEP, SPEED_MIN, SPEED_MAX),
        "speed-reset" => mpv.set_speed(1.0),
        "frame-step" => mpv.frame_step(),
        "frame-back-step" => mpv.frame_back_step(),
        "revert-seek" => mpv.revert_seek(),
        "chapter-next" | "chapter-prev" | "chapter-next-alt" | "chapter-prev-alt" => {
            let count = mpv.get_chapter_count();
            if count <= 0 {
                return false;
            }
            let current = mpv.get_current_chapter();
            if action.starts_with("chapter-prev") {
                mpv.set_chapter((current - 1).max(0));
            } else if current + 1 < count {
                mpv.set_chapter(current + 1);
            }
        }
        "deinterlace" => mpv.set_deinterlace(!mpv.deinterlace()),
        "hwdec" => mpv.set_hwdec(if mpv.get_hwdec() == "no" {
            "auto-safe"
        } else {
            "no"
        }),
        "panscan-up" => mpv.set_panscan((mpv.get_panscan() + PANSCAN_STEP).min(1.0)),
        "panscan-down" => mpv.set_panscan((mpv.get_panscan() - PANSCAN_STEP).max(0.0)),
        "audio-passthrough" => mpv.toggle_audio_passthrough(),
        "secondary-sub" if mpv.has_secondary_sub() => mpv.disable_secondary_sub(),
        "secondary-sub" => mpv.cycle("secondary-sid"),
        "sub-seek-forward" => mpv.sub_seek(1),
        "sub-seek-backward" => mpv.sub_seek(-1),
        "cycle-cc" => mpv.cycle("sub"),
        "cycle-edition" => mpv.cycle("edition"),
        _ => return false,
    }
    // Speed and zoom show as "away from normal" in the settings panel.
    if ["speed-", "panscan-"]
        .iter()
        .any(|changed| action.starts_with(changed))
    {
        let _ = input.send(VideoShellInput::RefreshAdjustments);
    }
    true
}

/// Map hardware media keys to shortcut action ids.
fn media_key_action(keyval: gtk::gdk::Key) -> Option<&'static str> {
    Some(match media_key(keyval)? {
        MediaKey::PlayPause => "play-pause",
        MediaKey::Next => "playlist-next",
        MediaKey::Previous => "playlist-prev",
    })
}

/// The focus direction an arrow key moves in.
pub(in crate::video::ui) fn arrow_direction(keyval: gtk::gdk::Key) -> Option<gtk::DirectionType> {
    use gtk::gdk::Key;
    match keyval {
        Key::Up | Key::KP_Up => Some(gtk::DirectionType::Up),
        Key::Down | Key::KP_Down => Some(gtk::DirectionType::Down),
        Key::Left | Key::KP_Left => Some(gtk::DirectionType::Left),
        Key::Right | Key::KP_Right => Some(gtk::DirectionType::Right),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_mpv() -> Rc<RefCell<Option<Arc<MpvBackend>>>> {
        Rc::new(RefCell::new(None))
    }

    /// Never connected, so no TV has the keys.
    fn no_tv() -> Rc<big_media_runtime::cast::tv::TvLink> {
        big_media_runtime::cast::tv::TvLink::new()
    }

    #[test]
    fn menu_and_toggle_actions_dispatch_without_mpv() {
        let (tx, _rx) = relm4::channel::<VideoShellInput>();
        let mpv = no_mpv();
        for action in [
            "play-pause",
            "fullscreen",
            "exit-fullscreen",
            "screenshot",
            "goto-time",
            "media-info",
            "open-file",
            "open-url",
            "toggle-files-sidebar",
            "toggle-playlist-sidebar",
            "playlist-next",
            "playlist-prev",
        ] {
            assert!(
                dispatch_video_shortcut(action, &mpv, &no_tv(), &tx, 150.0),
                "{action} should dispatch a shell message"
            );
        }
    }

    #[test]
    fn playback_primitives_report_unhandled_without_mpv() {
        // No backend → the primitive can't act, so the key event must keep
        // propagating (return false), never silently swallowed.
        let (tx, _rx) = relm4::channel::<VideoShellInput>();
        let mpv = no_mpv();
        for action in [
            "seek-forward",
            "seek-backward",
            "volume-up",
            "volume-down",
            "mute",
            "speed-up",
            "speed-reset",
            "frame-step",
        ] {
            assert!(
                !dispatch_video_shortcut(action, &mpv, &no_tv(), &tx, 150.0),
                "{action} needs a live backend"
            );
        }
    }

    #[test]
    fn key_lookup_ignores_caps_lock_shift() {
        use gtk::gdk::{Key, ModifierType};
        let map = build_single_key_map("");
        let lookup = |key, state| big_media_app::keybindings::lookup_shortcut(&map, key, state);
        assert_eq!(
            lookup(Key::space, ModifierType::empty()),
            Some("play-pause")
        );
        // Caps Lock turns `f` into `F`.
        assert_eq!(lookup(Key::F, ModifierType::LOCK_MASK), Some("fullscreen"));
        // `>` and `!` need Shift on the keyboard but are bound without it.
        assert_eq!(
            lookup(Key::greater, ModifierType::SHIFT_MASK),
            Some("playlist-next")
        );
        assert_eq!(
            lookup(Key::exclam, ModifierType::SHIFT_MASK),
            Some("chapter-next-alt")
        );
        // Shift+E arrives as `E` with Shift; bound as `<Shift>e`.
        assert_eq!(
            lookup(Key::E, ModifierType::SHIFT_MASK),
            Some("cycle-edition")
        );
        assert_eq!(
            lookup(Key::Right, ModifierType::SHIFT_MASK),
            Some("seek-forward-long")
        );
        assert_eq!(
            lookup(Key::o, ModifierType::CONTROL_MASK),
            Some("open-file")
        );
    }

    #[test]
    fn every_listed_shortcut_has_a_target() {
        // Without a backend the mpv actions report unhandled, so tell them
        // apart from ids nothing dispatches by the list below.
        let (tx, _rx) = relm4::channel::<VideoShellInput>();
        let needs_backend = [
            "seek-forward",
            "seek-backward",
            "seek-forward-long",
            "seek-backward-long",
            "speed-up",
            "speed-down",
            "speed-reset",
            "chapter-next",
            "chapter-prev",
            "chapter-next-alt",
            "chapter-prev-alt",
            "frame-step",
            "frame-back-step",
            "revert-seek",
            "deinterlace",
            "hwdec",
            "panscan-up",
            "panscan-down",
            "volume-up",
            "volume-down",
            "mute",
            "audio-passthrough",
            "secondary-sub",
            "sub-seek-forward",
            "sub-seek-backward",
            "cycle-cc",
            "cycle-edition",
        ];
        for shortcut in crate::video::keybindings::SHORTCUTS {
            let dispatched =
                dispatch_video_shortcut(shortcut.action, &no_mpv(), &no_tv(), &tx, 150.0);
            assert!(
                dispatched || needs_backend.contains(&shortcut.action),
                "{} does nothing",
                shortcut.action
            );
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn space_turns_focused_switch_row() {
        gtk::init().unwrap();
        adw::init().unwrap();
        // An animated switch turns on its frame clock, which an unshown one lacks.
        gtk::Settings::default()
            .unwrap()
            .set_gtk_enable_animations(false);
        let list = gtk::ListBox::new();
        let switch_row = adw::SwitchRow::new();
        let plain_row = adw::ActionRow::new();
        list.append(&switch_row);
        list.append(&plain_row);
        let window = gtk::Window::builder().child(&list).build();

        assert!(activate_on_space(switch_row.upcast_ref()));
        assert!(switch_row.is_active());
        assert!(!activate_on_space(plain_row.upcast_ref()));
        let slider = big_gtk_kit::slider::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.1);
        assert!(!activate_on_space(slider.upcast_ref()));
        window.destroy();
    }

    #[test]
    fn unknown_action_is_unhandled() {
        let (tx, _rx) = relm4::channel::<VideoShellInput>();
        assert!(!dispatch_video_shortcut(
            "does-not-exist",
            &no_mpv(),
            &no_tv(),
            &tx,
            150.0
        ));
    }

    #[test]
    fn single_key_map_binds_core_player_keys() {
        let map = build_single_key_map("");
        assert_eq!(map.get("space").map(String::as_str), Some("play-pause"));
        assert_eq!(map.get("f").map(String::as_str), Some("fullscreen"));
        assert_eq!(
            map.get("F9").map(String::as_str),
            Some("toggle-files-sidebar")
        );
        assert_eq!(
            map.get("<Shift>F9").map(String::as_str),
            Some("toggle-playlist-sidebar")
        );
        assert_eq!(map.get("s").map(String::as_str), Some("screenshot"));
    }
}
