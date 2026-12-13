use std::collections::HashMap;

use super::*;
use crate::video::ui::appearance::layout::{CONTROLS, OsdControl, ZONE_KEYS};
use big_gtk_kit::tooltip;
use big_media_components::player_chrome::{
    build_speed_popover, build_voice_popover, build_volume_popover,
    setup_exclusive_hover_popover_group, volume_icon_name,
};
use big_media_widgets::input::zone_layout::{ZoneLayout, ZonePlacement, slot_key};
use big_media_widgets::layout::action_popover::attach_popover_to_button;
use big_media_widgets::layout::zone_applier::apply_zone_layout;

#[derive(Clone)]
pub(crate) struct ButtonLayoutWidgets {
    pub(super) start_zone: gtk::Box,
    pub(super) center_zone: gtk::Box,
    pub(super) end_zone: gtk::Box,
    pub(super) volume_box: gtk::Box,
    pub(super) speed_box: gtk::Box,
    pub(super) voice_box: gtk::Box,
    pub(super) previous_button: gtk::Button,
    pub(super) play_button: gtk::Button,
    pub(super) next_button: gtk::Button,
    pub(super) edit_button: gtk::ToggleButton,
    pub(super) subtitle_menu_button: gtk::Button,
    pub(super) audio_track_menu_button: gtk::Button,
    pub(super) tv_button: gtk::Button,
    pub(super) fullscreen_button: gtk::Button,
    /// A file is open. Without one the controls that act on it are hidden,
    /// whatever the layout says: on the welcome screen they did nothing.
    pub(super) has_media: Rc<std::cell::Cell<bool>>,
}

impl ButtonLayoutWidgets {
    /// Place and show the bottom-bar controls as the `ui-zone-bottom-*` and
    /// `ui-show-*` settings say; voice also needs a noise-reduction backend.
    pub(crate) fn apply_settings(&self, settings: &Settings) {
        let start = slot_key("bottom", ZonePlacement::Start);
        let center = slot_key("bottom", ZonePlacement::Center);
        let end = slot_key("bottom", ZonePlacement::End);
        let layout = read_zones(settings, "bottom", &bottom_control_ids());

        let controls: HashMap<String, gtk::Widget> = [
            ("volume", self.volume_box.clone().upcast::<gtk::Widget>()),
            ("speed", self.speed_box.clone().upcast()),
            ("voice", self.voice_box.clone().upcast()),
            ("prev", self.previous_button.clone().upcast()),
            ("play", self.play_button.clone().upcast()),
            ("next", self.next_button.clone().upcast()),
            (EDIT, self.edit_button.clone().upcast()),
            ("subtitle", self.subtitle_menu_button.clone().upcast()),
            ("audio-track", self.audio_track_menu_button.clone().upcast()),
            ("tv", self.tv_button.clone().upcast()),
            ("fullscreen", self.fullscreen_button.clone().upcast()),
        ]
        .into_iter()
        .map(|(id, widget)| (id.to_owned(), widget))
        .collect();

        let slots = [
            (start.as_str(), &self.start_zone),
            (center.as_str(), &self.center_zone),
            (end.as_str(), &self.end_zone),
        ];

        // The Edit button leads the end zone.
        let fallback_slots: Vec<(&str, String)> = [(EDIT, end.clone())]
            .into_iter()
            .chain(
                bottom_bar_controls()
                    .map(|control| (control.id, slot_key(control.bar, control.placement))),
            )
            .collect();
        let fallback: Vec<(&str, &str)> = fallback_slots
            .iter()
            .map(|(id, slot)| (*id, slot.as_str()))
            .collect();

        // Visibility: the `ui-show-*` flags, and for what acts on the open
        // file, one being open. The Edit button has no flag of its own. Voice is
        // also gated on a real noise-reduction backend.
        let media = self.has_media.get();
        let mut visibility: HashMap<String, bool> = bottom_bar_controls()
            .map(|control| {
                let shown = settings.get_bool(control.show)
                    && match control.id {
                        "volume" | "speed" | "fullscreen" => true,
                        "voice" => big_media_runtime::audio_effects::has_noise_reduction_backend(),
                        _ => media,
                    };
                (control.id.to_owned(), shown)
            })
            .collect();
        visibility.insert(EDIT.to_owned(), media);

        apply_zone_layout(&layout, &controls, &slots, &fallback, &visibility);
    }
}

/// The Edit button: always in the bottom bar, so the Buttons page does not
/// list it.
const EDIT: &str = "edit";

fn bottom_bar_controls() -> impl Iterator<Item = &'static OsdControl> {
    CONTROLS.iter().filter(|control| control.bar == "bottom")
}

/// The ids the bottom bar places.
fn bottom_control_ids() -> Vec<&'static str> {
    bottom_bar_controls()
        .map(|control| control.id)
        .chain([EDIT])
        .collect()
}

/// `bar`'s `ui-zone-*` CSVs, each into its slot. Ids outside `known` are
/// dropped here; a repeated id is left to [`apply_zone_layout`], which places
/// it once, in the first zone that names it.
pub(crate) fn read_zones(settings: &Settings, bar: &str, known: &[&str]) -> ZoneLayout {
    let mut layout = ZoneLayout::default();
    for (zone_bar, placement, csv_key) in ZONE_KEYS {
        if *zone_bar != bar {
            continue;
        }
        let ids = settings
            .get_string(*csv_key)
            .split(',')
            .map(str::trim)
            .filter(|id| known.contains(id))
            .map(String::from)
            .collect();
        layout.slots.insert(slot_key(bar, *placement), ids);
    }
    layout
}

/// START box widgets: the reparentable control boxes, the readout value labels
/// the responsive breakpoint hides on a narrow bar, and the hover popovers.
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
    pub(super) readout_labels: [gtk::Label; 4],
    /// The player's volume, the TV's while a TV has the controls.
    pub(super) volume: VolumeControl,
    /// The PC's own, while the player plays along with the TV.
    pub(super) pc_volume: VolumeControl,
}

/// The volume control's face: its button, the readout beside it and the
/// popover's mute button, plus the mute state they show.
#[derive(Clone)]
pub(super) struct SoundIndicator {
    volume_box: gtk::Box,
    button: gtk::Button,
    label: gtk::Label,
    toggle: gtk::Button,
    muted: Rc<std::cell::Cell<bool>>,
}

impl SoundIndicator {
    pub(super) fn muted(&self) -> bool {
        self.muted.get()
    }

    /// Show `muted` at `volume`: silent, by mute or at level 0, reads "No sound"
    /// with the crossed-out speaker and the `sound-off` pill, not color alone.
    /// The button names the action it will take and reports pressed while muted.
    pub(super) fn show(&self, muted: bool, volume: f64) {
        self.muted.set(muted);
        self.button.set_icon_name(volume_icon_name(volume, muted));
        let silent = muted || volume <= 0.0;
        self.label
            .set_label(&big_media_components::player_chrome::volume_readout(
                volume, muted,
            ));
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
        self.toggle.set_label(&action);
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
            label: self.label.downgrade(),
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
    label: glib::WeakRef<gtk::Label>,
    toggle: glib::WeakRef<gtk::Button>,
    muted: Rc<std::cell::Cell<bool>>,
}

impl WeakSoundIndicator {
    fn upgrade(&self) -> Option<SoundIndicator> {
        Some(SoundIndicator {
            volume_box: self.volume_box.upgrade()?,
            button: self.button.upgrade()?,
            label: self.label.upgrade()?,
            toggle: self.toggle.upgrade()?,
            muted: self.muted.clone(),
        })
    }
}

/// START box: volume / speed / voice hover popovers (shared builders) in one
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
        .valign(gtk::Align::Center)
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
    let speed_button = hover_button("power-profile-performance-symbolic", &i18n("Speed"));
    let speed_label = gtk::Label::builder()
        .label("1×")
        .width_chars(5)
        .xalign(0.0)
        .css_classes(["osd-value-label"])
        .build();
    speed_box.append(&speed_button);
    speed_box.append(&speed_label);
    start_box.append(&speed_box);

    // Reduce background noise.
    let voice_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let voice_button = hover_button("avatar-default-symbolic", &i18n("Reduce Background Noise"));
    let voice_label = gtk::Label::builder()
        .label(i18n("Voice"))
        .xalign(0.0)
        .css_classes(["osd-value-label"])
        .build();
    voice_box.append(&voice_button);
    voice_box.append(&voice_label);
    start_box.append(&voice_box);

    let speed_suppress = Rc::new(std::cell::Cell::new(false));
    let (speed_popover, speed_scale) =
        build_speed_popover(&speed_box, &speed_button, &speed_label, {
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
    let voice_popover = build_voice_popover(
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

    // Hide the voice control if no noise-reduction backend is installed (old
    // `setup_hover_popovers` did the same).
    if !big_media_runtime::audio_effects::has_noise_reduction_backend() {
        voice_box.set_visible(false);
    }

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
        readout_labels: [
            volume.label.clone(),
            pc_volume.label.clone(),
            speed_label,
            voice_label,
        ],
        volume,
        pc_volume,
    }
}

/// One volume control: its button and readout on the bar, and the slider in
/// its hover popover.
pub(super) struct VolumeControl {
    pub(super) volume_box: gtk::Box,
    /// Says whose sound it is, shown while there are two.
    pub(super) mark: gtk::Label,
    label: gtk::Label,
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
        .css_classes(["caption-heading", "dim-label"])
        .margin_start(4)
        .visible(false)
        .build();
    let volume_button = hover_button("audio-volume-high-symbolic", &i18n("Mute"));
    let volume_label = gtk::Label::builder()
        .label("100")
        .width_chars(3)
        .xalign(0.0)
        .css_classes(["osd-value-label"])
        .build();
    big_media_components::player_chrome::hold_volume_readout_width(&volume_label);
    volume_box.append(&mark);
    volume_box.append(&volume_button);
    volume_box.append(&volume_label);

    let maximum_volume = f64::from(settings.volume_max_percent());
    let (volume_popover, volume_scale) = build_volume_popover(
        &volume_box,
        i18n("Volume"),
        i18n("Volume level"),
        maximum_volume,
        initial_volume,
    );
    // Mute said in words, for whoever reaches the volume by hovering and does
    // not know that the speaker button itself silences.
    let mute_toggle = gtk::Button::builder()
        .label(i18n("Mute"))
        .css_classes(["flat"])
        .build();
    let volume_title = volume_popover
        .child()
        .and_then(|content| content.first_child())
        .and_downcast::<gtk::Label>();
    if let Some(content) = volume_popover.child().and_downcast::<gtk::Box>() {
        content.append(&mute_toggle);
    }
    let sound = SoundIndicator {
        volume_box: volume_box.clone(),
        button: volume_button.clone(),
        label: volume_label.clone(),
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
        label: volume_label,
        popover: volume_popover,
        scale: volume_scale,
        sound,
        suppress: suppress_volume,
        title: volume_title,
    }
}

/// CENTER box: previous · play/pause · next.
pub(super) fn build_center_box() -> (gtk::Box, gtk::Button, gtk::Button, gtk::Button) {
    let center = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();

    let previous_button = osd_button("media-skip-backward-symbolic", &i18n("Previous"));
    let play_button = osd_button("media-playback-start-symbolic", &i18n("Play"));
    play_button.add_css_class("osd-btn-play");
    let next_button = osd_button("media-skip-forward-symbolic", &i18n("Next"));

    center.append(&previous_button);
    center.append(&play_button);
    center.append(&next_button);
    (center, previous_button, play_button, next_button)
}

/// END box: Edit · subtitle popover · audio-track popover · TV · fullscreen.
pub(super) struct EndBoxWidgets {
    pub(super) end_box: gtk::Box,
    pub(super) edit_button: gtk::ToggleButton,
    pub(super) subtitle_menu_button: gtk::Button,
    pub(super) subtitle_menu_popover: gtk::Popover,
    pub(super) audio_track_menu_button: gtk::Button,
    pub(super) audio_track_menu_popover: gtk::Popover,
    pub(super) tv_button: gtk::Button,
    pub(super) fullscreen_button: gtk::Button,
}

pub(super) fn build_end_box() -> EndBoxWidgets {
    let end_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();

    let edit_button = tooltip::icon_toggle_button(
        "edit-cut-symbolic",
        &i18n("Edit Video"),
        false,
        &["osd-btn"],
    );
    edit_button.set_valign(gtk::Align::Center);

    let subtitle_menu_button = tooltip::icon_button(
        "media-view-subtitles-symbolic",
        &i18n("Subtitles"),
        &["osd-btn"],
    );
    // Both track menus are groups, set here: the role cannot change once an
    // assistive technology has read it.
    let subtitle_menu_popover = gtk::Popover::builder()
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    setup_end_menu_popover(&subtitle_menu_button, &subtitle_menu_popover);

    let audio_track_menu_button = tooltip::icon_button(
        "audio-x-generic-symbolic",
        &i18n("Audio Track"),
        &["osd-btn"],
    );
    let audio_track_menu_popover = gtk::Popover::builder()
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    setup_end_menu_popover(&audio_track_menu_button, &audio_track_menu_popover);

    // Here rather than in the menu, where many never look: the corner is
    // where a person finds it's there.
    let tv_button = osd_button("tv-symbolic", &i18n("Play on a TV"));
    tv_button.set_action_name(Some("win.cast"));

    let fullscreen_button = osd_button("view-fullscreen-symbolic", &i18n("Fullscreen"));

    end_box.append(&edit_button);
    end_box.append(&subtitle_menu_button);
    end_box.append(&audio_track_menu_button);
    end_box.append(&tv_button);
    end_box.append(&fullscreen_button);
    EndBoxWidgets {
        end_box,
        edit_button,
        subtitle_menu_button,
        subtitle_menu_popover,
        audio_track_menu_button,
        audio_track_menu_popover,
        tv_button,
        fullscreen_button,
    }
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

/// How far a bar menu keeps from the window's sides, in pixels.
const MENU_EDGE_MARGIN: f64 = 8.0;

/// OSD icon button, its name in the tooltip and for screen readers.
fn osd_button(icon_name: &str, label: &str) -> gtk::Button {
    let button = tooltip::icon_button(icon_name, label, &["osd-btn"]);
    button.set_valign(gtk::Align::Center);
    button
}

/// [`osd_button`] for a control whose popover opens on hover and names it: a
/// tooltip would open beside it.
fn hover_button(icon_name: &str, label: &str) -> gtk::Button {
    let button = osd_button(icon_name, label);
    button.set_has_tooltip(false);
    button
}

/// Level restored by unmuting a control left at 0.
const UNMUTE_MINIMUM_VOLUME: f64 = 20.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::keys;

    #[test]
    fn bottom_zones_drop_unknown_ids() {
        let settings = Settings::memory_only();
        settings.set_string(keys::UI_ZONE_BOTTOM_LEFT.0, "volume, speed,voice,previous");
        settings.set_string(keys::UI_ZONE_BOTTOM_CENTER.0, "prev,play,next,export");
        settings.set_string(
            keys::UI_ZONE_BOTTOM_RIGHT.0,
            "edit,subtitles,subtitle,audio,audio-track,tv,fullscreen,unknown",
        );
        let start = slot_key("bottom", ZonePlacement::Start);
        let center = slot_key("bottom", ZonePlacement::Center);
        let end = slot_key("bottom", ZonePlacement::End);

        let layout = read_zones(&settings, "bottom", &bottom_control_ids());

        assert_eq!(layout.slots[&start], ["volume", "speed", "voice"]);
        assert_eq!(layout.slots[&center], ["prev", "play", "next"]);
        assert_eq!(
            layout.slots[&end],
            ["edit", "subtitle", "audio-track", "tv", "fullscreen"]
        );
    }
}
