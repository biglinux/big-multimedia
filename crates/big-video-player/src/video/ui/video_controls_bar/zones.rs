//! The buttons of the bar in their three groups: at the start, in the middle
//! and at the end.

use big_gtk_kit::tooltip;
use big_media_components::player_chrome::{
    build_speed_popover, build_voice_popover, build_volume_popover, percent_text,
    setup_exclusive_hover_popover_group, speed_label_text, volume_icon_name, volume_readout,
};
use big_media_widgets::layout::action_popover::attach_popover_to_button;

use super::*;
use crate::video::ui::appearance::OSD_BUTTON;

/// START box widgets: the reparentable control boxes and the hover popovers.
pub(super) struct StartBoxWidgets {
    pub(super) start_box: gtk::Box,
    /// Both volume controls, placed as one.
    pub(super) volume_zone: gtk::Box,
    pub(super) speed_box: gtk::Box,
    pub(super) voice_box: gtk::Box,
    pub(super) speed_scale: gtk::Scale,
    /// Set while the scale shows mpv's speed, so it is not written back.
    pub(super) speed_suppress: Rc<std::cell::Cell<bool>>,
    pub(super) hover_popovers: Vec<gtk::Popover>,
    /// The player's volume, the TV's while a TV has the controls.
    pub(super) volume: VolumeControl,
    /// The PC's own, while the player plays along with the TV.
    pub(super) pc_volume: VolumeControl,
}

/// Where the volume control shows its state: its button and the face on it,
/// whose name is the readout, and the popover's mute button.
#[derive(Clone)]
pub(super) struct SoundIndicator {
    volume_box: gtk::Box,
    button: gtk::Button,
    face: ButtonFace,
    toggle: gtk::Button,
    muted: Rc<std::cell::Cell<bool>>,
}

impl SoundIndicator {
    pub(super) fn muted(&self) -> bool {
        self.muted.get()
    }

    /// Show `muted` at `volume`: the control's name at the normal level and the
    /// level at any other. Silent, by mute or at level 0, reads "No sound" with
    /// the crossed-out speaker and the `sound-off` color, not color alone.
    /// The button names the action it will take and reports pressed while muted.
    pub(super) fn show(&self, muted: bool, volume: f64) {
        self.muted.set(muted);
        self.face.set_icon(volume_icon_name(volume, muted));
        let silent = muted || volume <= 0.0;
        self.face.set_level(
            &volume_readout(volume, muted),
            !silent && volume.round() == NORMAL_VOLUME,
        );
        let action = if muted { i18n("Unmute") } else { i18n("Mute") };
        // A name and no tooltip: the hover popover names the control.
        self.button
            .update_property(&[gtk::accessible::Property::Label(&action)]);
        self.button
            .update_state(&[gtk::accessible::State::Pressed(if muted {
                gtk::AccessibleTristate::True
            } else {
                gtk::AccessibleTristate::False
            })]);
        big_media_components::player_chrome::name_mute_button(&self.toggle, muted);
        if silent {
            self.volume_box.add_css_class("sound-off");
        } else {
            self.volume_box.remove_css_class("sound-off");
        }
    }

    fn downgrade(&self) -> WeakSoundIndicator {
        WeakSoundIndicator {
            volume_box: self.volume_box.downgrade(),
            button: self.button.downgrade(),
            face: self.face.downgrade(),
            toggle: self.toggle.downgrade(),
            muted: self.muted.clone(),
        }
    }
}

/// What the volume handlers hold: the popover they live on can outlive
/// teardown ordering, and a strong widget capture there is a leak.
struct WeakSoundIndicator {
    volume_box: glib::WeakRef<gtk::Box>,
    button: glib::WeakRef<gtk::Button>,
    face: glib::WeakRef<ButtonFace>,
    toggle: glib::WeakRef<gtk::Button>,
    muted: Rc<std::cell::Cell<bool>>,
}

impl WeakSoundIndicator {
    fn upgrade(&self) -> Option<SoundIndicator> {
        Some(SoundIndicator {
            volume_box: self.volume_box.upgrade()?,
            button: self.button.upgrade()?,
            face: self.face.upgrade()?,
            toggle: self.toggle.upgrade()?,
            muted: self.muted.clone(),
        })
    }
}

/// START box: volume / voice / speed hover popovers (shared builders) in one
/// exclusive-hover group. Returns the box plus the three hover popovers so the
/// shell's OSD auto-hide can keep the OSD shown while one is open.
pub(super) fn build_start_box(
    settings: &Settings,
    mpv: &MpvSlot,
    tv: &Rc<big_media_runtime::cast::tv::TvLink>,
) -> StartBoxWidgets {
    let start_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .build();

    // Volume: the one the player has, and the PC's own beside it while the
    // player plays along with a TV that has the first.
    let initial_volume = settings.video_volume_percent();
    let volume = build_volume_control(settings, mpv, Some(tv), &i18n("TV"), initial_volume);
    let pc_volume = build_volume_control(settings, mpv, None, &i18n("PC"), initial_volume);
    pc_volume.volume_box.set_visible(false);
    if let Some(title) = &pc_volume.title {
        title.set_label(&i18n("PC Volume"));
    }
    pc_volume
        .scale
        .update_property(&[gtk::accessible::Property::Label(&i18n("PC Volume"))]);
    let volume_zone = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    volume_zone.append(&volume.volume_box);
    volume_zone.append(&pc_volume.volume_box);
    start_box.append(&volume_zone);

    // Speed.
    let speed_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let (speed_button, speed_face) = hover_button(
        "power-profile-performance-symbolic",
        &i18n("Speed"),
        &i18n("Speed"),
    );
    speed_face.hold_width(|| vec![speed_label_text(1.25)]);
    speed_box.append(&speed_button);

    // Reduce background noise.
    let voice_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let (voice_button, _) = hover_button(
        "avatar-default-symbolic",
        &i18n("Reduce Background Noise"),
        &i18n("Voice"),
    );
    voice_box.append(&voice_button);
    start_box.append(&voice_box);
    start_box.append(&speed_box);

    let speed_suppress = Rc::new(std::cell::Cell::new(false));
    let (speed_popover, speed_scale) =
        build_speed_popover(&speed_box, &speed_button, speed_face.name_label(), {
            let mpv = mpv.clone();
            let suppress = speed_suppress.clone();
            move |speed| {
                if !suppress.get()
                    && let Some(mpv) = mpv.borrow().as_ref()
                {
                    mpv.set_speed(speed);
                }
            }
        });

    // The name at the normal speed, and the speed at any other.
    speed_face.set_level(&speed_label_text(1.0), true);
    speed_scale.connect_value_changed({
        let speed_box = speed_box.downgrade();
        let face = speed_face.downgrade();
        move |scale| {
            let (Some(speed_box), Some(face)) = (speed_box.upgrade(), face.upgrade()) else {
                return;
            };
            let level = speed_label_text(scale.value());
            let is_normal = level == speed_label_text(1.0);
            face.set_level(&level, is_normal);
            if is_normal {
                speed_box.remove_css_class("changed");
            } else {
                speed_box.add_css_class("changed");
            }
        }
    });

    let stored_noise_reduction_strength = settings.noise_strength();
    let initial_noise_reduction_percent =
        (stored_noise_reduction_strength * 100.0).clamp(0.0, 100.0);
    let voice_strength = Rc::new(big_media_runtime::audio_effects::VoiceStrength::new(
        stored_noise_reduction_strength > 0.0,
    ));
    let voice_settings =
        big_media_runtime::audio_effects::nr_settings_panel(settings, &voice_strength, {
            let settings = settings.clone();
            let mpv = mpv.clone();
            move || {
                if let Some(mpv) = mpv.borrow().as_ref()
                    && settings.noise_strength() > 0.0
                {
                    big_media_runtime::audio_effects::apply_voice_change(&settings, mpv);
                }
            }
        });
    let (voice_popover, _) = build_voice_popover(
        &voice_box,
        &voice_button,
        initial_noise_reduction_percent,
        {
            let settings = settings.clone();
            let mpv = mpv.clone();
            move |pct| {
                big_media_runtime::audio_effects::handle_voice_strength_changed(
                    &settings,
                    mpv.borrow().as_ref(),
                    pct,
                    &voice_strength,
                );
            }
        },
        &voice_settings,
    );
    // The shared pill around the control; here its icon's disc takes the color.
    voice_box.remove_css_class("voice-control");

    let _hover_group = setup_exclusive_hover_popover_group([
        (&volume.volume_box, &volume.popover),
        (&pc_volume.volume_box, &pc_volume.popover),
        (&speed_box, &speed_popover),
        (&voice_box, &voice_popover),
    ]);
    // The hover group keeps the popovers alive via the boxes' controllers; the
    // boxes are owned by `start_box`, so the returned handle can drop here.

    StartBoxWidgets {
        start_box,
        volume_zone,
        speed_box,
        voice_box,
        speed_scale,
        speed_suppress,
        hover_popovers: vec![
            volume.popover.clone(),
            pc_volume.popover.clone(),
            speed_popover,
            voice_popover,
        ],
        volume,
        pc_volume,
    }
}

/// One volume control: its button on the bar, and the slider in its hover
/// popover.
pub(super) struct VolumeControl {
    pub(super) volume_box: gtk::Box,
    /// Says whose sound it is, shown while there are two.
    pub(super) mark: gtk::Label,
    popover: gtk::Popover,
    pub(super) scale: gtk::Scale,
    pub(super) sound: SoundIndicator,
    /// Set while mirroring a change from elsewhere onto the slider, so it is
    /// not pushed back.
    pub(super) suppress: Rc<std::cell::Cell<bool>>,
    /// The popover's heading: "Volume", "TV Volume" or "PC Volume".
    pub(super) title: Option<gtk::Label>,
}

impl VolumeControl {
    /// Follow the Maximum Volume preference; the player already holds its
    /// level within it, so a lowered value is only mirrored.
    pub(super) fn set_maximum(&self, maximum: f64) {
        big_media_components::player_chrome::set_volume_maximum(&self.scale, maximum);
        if self.scale.value() > maximum {
            self.suppress.set(true);
            self.scale.set_value(maximum);
            self.suppress.set(false);
        }
    }
}

/// A volume control for mpv, or for the TV while `tv` has the controls.
/// `mark` is the word that tells it apart from the other one.
fn build_volume_control(
    settings: &Settings,
    mpv: &MpvSlot,
    tv: Option<&Rc<big_media_runtime::cast::tv::TvLink>>,
    mark: &str,
    initial_volume: f64,
) -> VolumeControl {
    let volume_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let mark = gtk::Label::builder()
        .label(mark)
        .css_classes(["caption-heading", "dimmed"])
        .margin_start(4)
        .visible(false)
        .build();
    let (volume_button, volume_face) =
        hover_button("audio-volume-high-symbolic", &i18n("Mute"), &i18n("Volume"));
    volume_face.hold_width(|| vec![i18n("No sound"), percent_text(NORMAL_VOLUME)]);
    volume_box.append(&mark);
    volume_box.append(&volume_button);

    let maximum_volume = f64::from(settings.volume_max_percent());
    let (volume_popover, volume_scale, mute_toggle) = build_volume_popover(
        &volume_box,
        i18n("Volume"),
        i18n("Volume level"),
        maximum_volume,
        initial_volume,
    );
    let volume_title = volume_popover
        .child()
        .and_then(|content| content.first_child())
        .and_downcast::<gtk::Label>();
    let sound = SoundIndicator {
        volume_box: volume_box.clone(),
        button: volume_button.clone(),
        face: volume_face,
        toggle: mute_toggle.clone(),
        muted: Rc::new(std::cell::Cell::new(false)),
    };
    sound.show(false, initial_volume);
    // Set true while mirroring an external mixer change onto the scale, so the
    // handler updates only the readout/icon and does not push the value back to
    // the sound server (or clear mute), which would fight the external change.
    let suppress_volume = Rc::new(std::cell::Cell::new(false));
    {
        // Capture the button weakly: the scale's handler must not keep the
        // button alive (mutual cycle → leak on close).
        let mpv = mpv.clone();
        let tv = tv.cloned();
        let sound = sound.downgrade();
        let suppress_volume = suppress_volume.clone();
        volume_scale.connect_value_changed(move |scale| {
            let value = scale.value();
            // A mixer change mirrored here keeps its mute; moving the slider
            // is asking for sound.
            let external = suppress_volume.get();
            if let Some(sound) = sound.upgrade() {
                sound.show(external && sound.muted(), value);
            }
            if external {
                return;
            }
            // The TV's level is 0–1: its own 100 is the ceiling there.
            if let Some((tv, state)) = tv.as_ref().and_then(|tv| Some((tv, tv.attached()?))) {
                tv.set_volume(value / 100.0);
                if state.muted == Some(true) {
                    tv.set_muted(false);
                }
                return;
            }
            if let Some(mpv) = mpv.borrow().as_ref() {
                mpv.set_volume(value);
                mpv.set_mute(false);
            }
        });
    }
    // Mute toggle on the volume button and on the popover's button. Weak
    // scale and indicator refs: no cycle through the widgets they live on.
    for button in [&volume_button, &mute_toggle] {
        let mpv = mpv.clone();
        let tv = tv.cloned();
        let scale = volume_scale.downgrade();
        let sound = sound.downgrade();
        button.connect_clicked(move |_| {
            if let Some((tv, state)) = tv.as_ref().and_then(|tv| Some((tv, tv.attached()?))) {
                let muted = state.muted != Some(true);
                tv.set_muted(muted);
                if let (Some(sound), Some(scale)) = (sound.upgrade(), scale.upgrade()) {
                    sound.show(muted, scale.value());
                }
                return;
            }
            let (Some(mpv), Some(scale)) = (mpv.borrow().clone(), scale.upgrade()) else {
                return;
            };
            let muted = !mpv.get_mute();
            mpv.set_mute(muted);
            // Unmuting at level 0 would still be silent.
            if !muted && scale.value() <= 0.0 {
                scale.set_value(UNMUTE_MINIMUM_VOLUME);
            }
            if let Some(sound) = sound.upgrade() {
                sound.show(muted, scale.value());
            }
        });
    }
    VolumeControl {
        volume_box,
        mark,
        popover: volume_popover,
        scale: volume_scale,
        sound,
        suppress: suppress_volume,
        title: volume_title,
    }
}

pub(super) struct CenterBoxWidgets {
    pub(super) center_box: gtk::Box,
    pub(super) previous_button: gtk::Button,
    pub(super) play_button: gtk::Button,
    pub(super) play_face: ButtonFace,
    pub(super) next_button: gtk::Button,
}

/// CENTER box: previous · play/pause · next, whose icons everybody knows: they
/// take no name under them.
pub(super) fn build_center_box() -> CenterBoxWidgets {
    let center_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();

    let (previous_button, _) = osd_button("media-skip-backward-symbolic", &i18n("Previous"), "");
    let (play_button, play_face) = osd_button("media-playback-start-symbolic", &i18n("Play"), "");
    play_button.add_css_class("osd-btn-play");
    let (next_button, _) = osd_button("media-skip-forward-symbolic", &i18n("Next"), "");
    for button in [&previous_button, &next_button] {
        button.add_css_class("osd-btn-skip");
    }

    center_box.append(&previous_button);
    center_box.append(&play_button);
    center_box.append(&next_button);
    CenterBoxWidgets {
        center_box,
        previous_button,
        play_button,
        play_face,
        next_button,
    }
}

/// END box: cut · TV · subtitle popover · fullscreen; and the audio-track
/// popover button, which the layout puts beside the volume.
pub(super) struct EndBoxWidgets {
    pub(super) end_box: gtk::Box,
    pub(super) cut_button: gtk::Button,
    pub(super) subtitle_menu_button: gtk::Button,
    pub(super) subtitle_menu_popover: gtk::Popover,
    pub(super) audio_track_menu_button: gtk::Button,
    pub(super) audio_track_menu_popover: gtk::Popover,
    pub(super) tv_button: gtk::Button,
    pub(super) tv_popover: gtk::Popover,
    pub(super) fullscreen_button: gtk::Button,
    pub(super) fullscreen_face: ButtonFace,
}

pub(super) fn build_end_box() -> EndBoxWidgets {
    let end_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .build();

    let (cut_button, _) = osd_button("edit-cut-symbolic", &i18n("Cut Video"), &i18n("Cut"));
    cut_button.set_action_name(Some("win.cut"));

    let subtitle_menu_button = named_button("media-view-subtitles-symbolic", &i18n("Subtitles"));
    // Both track menus are groups, set here: the role cannot change once an
    // assistive technology has read it.
    let subtitle_menu_popover = gtk::Popover::builder()
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    setup_end_menu_popover(&subtitle_menu_button, &subtitle_menu_popover);

    let (audio_track_menu_button, _) = osd_button(
        "audio-x-generic-symbolic",
        &i18n("Audio Track"),
        &i18n("Audio"),
    );
    let audio_track_menu_popover = gtk::Popover::builder()
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    setup_end_menu_popover(&audio_track_menu_button, &audio_track_menu_popover);

    // Here rather than in the menu, where many never look: the corner is
    // where a person finds it's there.
    let tv_button = named_button("tv-symbolic", &i18n("Watch on TV"));
    let tv_popover = gtk::Popover::builder()
        .accessible_role(gtk::AccessibleRole::Group)
        .width_request(TV_CARD_WIDTH)
        .build();
    tv_popover.update_property(&[gtk::accessible::Property::Label(&i18n("Watch on TV"))]);
    // Closed, it keeps neither its page nor the player the page sends from.
    let scroller = menu_scroller(&tv_popover);
    tv_popover.connect_hide(move |_| scroller.set_child(None::<&gtk::Widget>));
    setup_end_menu_popover(&tv_button, &tv_popover);

    let fullscreen = i18n("Fullscreen");
    let (fullscreen_button, fullscreen_face) =
        osd_button("view-fullscreen-symbolic", &fullscreen, &fullscreen);

    end_box.append(&cut_button);
    end_box.append(&tv_button);
    end_box.append(&subtitle_menu_button);
    end_box.append(&fullscreen_button);
    EndBoxWidgets {
        end_box,
        cut_button,
        subtitle_menu_button,
        subtitle_menu_popover,
        audio_track_menu_button,
        audio_track_menu_popover,
        tv_button,
        tv_popover,
        fullscreen_button,
        fullscreen_face,
    }
}

/// Have the button say what it does next in the window `bar` is in, and the row
/// take its width for a whole monitor.
pub(super) fn follow_fullscreen(
    bar: &impl IsA<gtk::Widget>,
    row: &ButtonRow,
    button: &gtk::Button,
    face: &ButtonFace,
) {
    let window = gtk::Widget::this_expression("root");
    let is_fullscreen = window.chain_property::<gtk::Window>("fullscreened");
    let (row, button, face) = (row.downgrade(), button.downgrade(), face.downgrade());
    let watched = is_fullscreen.clone();
    let of = bar.as_ref().downgrade();
    is_fullscreen.watch(Some(bar.as_ref()), move || {
        let (Some(bar), Some(row), Some(button), Some(face)) = (
            of.upgrade(),
            row.upgrade(),
            button.upgrade(),
            face.upgrade(),
        ) else {
            return;
        };
        let on = watched.evaluate_as::<bool, _>(Some(&bar)).unwrap_or(false);
        let (icon, name) = if on {
            ("view-restore-symbolic", i18n("Exit Fullscreen"))
        } else {
            ("view-fullscreen-symbolic", i18n("Fullscreen"))
        };
        row.set_fullscreen(on);
        face.set_icon(icon);
        face.set_name(&name);
        tooltip::name_control(&button, &name);
    });
}

/// Anchor an end-zone menu popover to its button and open it upward, clear of the
/// bottom bar. `set_autohide(false)` matches the start-zone controls: an autohide
/// popover takes a Wayland grab that anchors to the window origin (top-left)
/// instead of the button. The button click toggles it and selecting a row pops it
/// down; the OSD keeps itself shown while it is open (see
/// `VideoControlsBar::menu_popovers`). The button looks and reads pressed
/// while its menu is open.
fn setup_end_menu_popover(button: &gtk::Button, popover: &gtk::Popover) {
    popover.set_position(gtk::PositionType::Top);
    popover.set_autohide(false);
    attach_popover_to_button(button, popover);
    button.update_property(&[gtk::accessible::Property::HasPopup(true)]);
    let pressed = |open: bool| {
        let button = button.downgrade();
        move |_: &gtk::Popover| {
            let Some(button) = button.upgrade() else {
                return;
            };
            if open {
                button.set_state_flags(gtk::StateFlags::CHECKED, false);
            } else {
                button.unset_state_flags(gtk::StateFlags::CHECKED);
            }
            button.update_state(&[gtk::accessible::State::Expanded(Some(open))]);
        }
    };
    popover.connect_map(pressed(true));
    popover.connect_unmap(pressed(false));
    // Centered on a button near the window's edge, the menu would hang past
    // it: shift it back inside, as far from the edge as the side cards keep.
    popover.connect_show({
        let button = button.downgrade();
        move |popover| {
            let Some(button) = button.upgrade() else {
                return;
            };
            let Some(window) = button.root() else {
                return;
            };
            let window: &gtk::Widget = window.upcast_ref();
            let Some(bounds) = button.compute_bounds(window) else {
                return;
            };
            // The menu's own width: the popover's also counts its shadow.
            let Some(menu) = popover.child() else {
                return;
            };
            let width = f64::from(
                menu.measure(gtk::Orientation::Horizontal, -1)
                    .1
                    .max(popover.width_request()),
            );
            let center = f64::from(bounds.x() + bounds.width() / 2.0);
            let right = center + width / 2.0 - (f64::from(window.width()) - MENU_EDGE_MARGIN);
            let left = MENU_EDGE_MARGIN - (center - width / 2.0);
            let shift = if right > 0.0 {
                -right
            } else if left > 0.0 {
                left
            } else {
                0.0
            };
            popover.set_offset(shift.round() as i32, 0);
        }
    });
}

/// The scroller a bar menu shows its content in, never taller than the room the
/// window leaves above the controls.
pub(super) fn menu_scroller(popover: &gtk::Popover) -> gtk::ScrolledWindow {
    popover.child().and_downcast().unwrap_or_else(|| {
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .build();
        popover.set_child(Some(&scroller));
        popover.connect_show({
            let scroller = scroller.downgrade();
            move |popover| {
                let window = popover.parent().and_then(|anchor| anchor.root());
                if let (Some(window), Some(scroller)) = (window, scroller.upgrade()) {
                    scroller.set_max_content_height(menu_height(window.height()));
                }
            }
        });
        scroller
    })
}

/// The most a menu over the controls takes of a window `window` pixels tall:
/// what is left above them, and a few rows in the shortest one.
fn menu_height(window: i32) -> i32 {
    (window - 160).max(200)
}

/// Wide enough for the name of a TV beside its kind.
const TV_CARD_WIDTH: i32 = 400;

/// How far a bar menu keeps from the window's sides, in pixels.
const MENU_EDGE_MARGIN: f64 = 8.0;

/// A button of the bar: `label` in the tooltip and for screen readers, and the
/// shorter `name` with its icon.
fn osd_button(icon_name: &str, label: &str, name: &str) -> (gtk::Button, ButtonFace) {
    let button = tooltip::icon_button(icon_name, label, OSD_BUTTON);
    button.set_valign(gtk::Align::Center);
    let face = ButtonFace::put_on(&button, icon_name, name);
    (button, face)
}

/// [`osd_button`] whose name is its whole label.
fn named_button(icon_name: &str, label: &str) -> gtk::Button {
    osd_button(icon_name, label, label).0
}

/// [`osd_button`] for a control whose popover opens on hover and names it: a
/// tooltip would open beside it.
fn hover_button(icon_name: &str, label: &str, name: &str) -> (gtk::Button, ButtonFace) {
    let (button, face) = osd_button(icon_name, label, name);
    button.set_has_tooltip(false);
    // The box around it holds the popover and takes the whole place.
    button.set_hexpand(true);
    (button, face)
}

/// The level at which the sound is as the file has it.
const NORMAL_VOLUME: f64 = 100.0;

/// Level restored by unmuting a control left at 0.
const UNMUTE_MINIMUM_VOLUME: f64 = 20.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn end_menus_open_at_their_buttons() {
        gtk::init().unwrap();
        let end = build_end_box();
        end.end_box.append(&end.audio_track_menu_button);
        let window = gtk::Window::builder().child(&end.end_box).build();
        window.present();
        for (button, popover) in [
            (&end.subtitle_menu_button, &end.subtitle_menu_popover),
            (&end.audio_track_menu_button, &end.audio_track_menu_popover),
            (&end.tv_button, &end.tv_popover),
        ] {
            assert_eq!(popover.parent().as_ref(), Some(button.upcast_ref()));
            assert!(popover.has_arrow());
            button.emit_clicked();
            assert!(popover.is_visible());
            button.emit_clicked();
            assert!(!popover.is_visible());
        }
        window.destroy();
    }
}
