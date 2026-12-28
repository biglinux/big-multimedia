//! Audio player preferences: one window with a sidebar of Music (volume
//! leveling, gapless, resume, taskbar progress, tray icon), Audio and
//! Appearance, the last two built by the pages the video player shares.

use adw::prelude::*;
use std::rc::Rc;
use std::sync::Arc;

use big_player_ui::appearance::create_audio_colors_page;
use big_player_ui::audio_preferences::create_music_audio_page;
use big_player_ui::preferences_window::{PreferencesCategory, show_preferences_window};

use crate::audio::reset::{self, RESET_ACTION, ResetChoice, ResetPart};
use crate::i18n::i18n;
use crate::player::mpv_backend::MpvBackend;
use crate::settings::{Settings, keys};
use big_media_components::player_chrome::spawn_blocking_result;
use big_player_ui::preference_rows::{
    add_combo_row, add_spin_double_row, add_spin_int_row, add_switch_row,
};

/// What the shell does when a desktop-integration switch changes, so the
/// choice applies without a restart.
pub struct DesktopToggles {
    /// Taskbar progress: the MPRIS service shows or clears it.
    pub taskbar_progress: Box<dyn Fn(bool) + 'static>,
    /// Tray icon: the shell adds or removes it.
    pub tray_icon: Box<dyn Fn(bool) + 'static>,
}

fn create_music_page(
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
    toggles: DesktopToggles,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.add(&leveling_group(settings, mpv));
    page.add(&playback_group(settings, mpv, toggles));
    page
}

/// ReplayGain and the live leveler, the two ways to even out songs.
fn leveling_group(settings: &Settings, mpv: Option<&Arc<MpvBackend>>) -> adw::PreferencesGroup {
    let leveling_group = adw::PreferencesGroup::builder()
        .title(i18n("Same Volume Across Songs"))
        .description(i18n(
            "So you do not have to adjust the volume between songs",
        ))
        .build();

    let m = mpv.cloned();
    let leveling_row = add_combo_row(
        &leveling_group,
        &i18n("Match Volume By"),
        &i18n("Uses the volume information saved in the songs"),
        &[&i18n("Off"), &i18n("Per Song"), &i18n("Per Album")],
        &MpvBackend::REPLAYGAIN_MODES,
        keys::REPLAYGAIN,
        settings,
        move |v| {
            if let Some(ref mpv) = m {
                mpv.set_replaygain(v);
            }
        },
    );

    let rg_preamp_row = {
        let mpv = mpv.cloned();
        add_spin_double_row(
            &leveling_group,
            &i18n("Extra Volume"),
            &i18n(
                "For songs that say how loud they are: positive values play louder and negative ones softer, in decibels",
            ),
            keys::REPLAYGAIN_PREAMP,
            -15.0,
            15.0,
            0.5,
            1,
            settings,
            move |value| {
                if let Some(mpv) = &mpv {
                    mpv.set_replaygain_preamp(value);
                }
            },
        )
    };
    // "Off" (index 0) ignores the stored loudness, so the boost has no effect.
    leveling_row
        .bind_property("selected", &rg_preamp_row, "sensitive")
        .transform_to(|_, selected: u32| Some(selected != 0))
        .sync_create()
        .build();
    add_live_leveler_row(&leveling_group, settings, mpv);
    leveling_group
}

/// The loudness filter, which rebuilds the playing effect chain when switched.
fn add_live_leveler_row(
    group: &adw::PreferencesGroup,
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
) {
    let mpv = mpv.cloned();
    let chain_settings = settings.clone();
    add_switch_row(
        group,
        &i18n("Even Volume While Playing"),
        &i18n("Works with any song, but brings loud and quiet parts closer together"),
        keys::AUDIO_NORMALIZE,
        settings,
        move |_| {
            if let Some(mpv) = &mpv {
                big_media_runtime::audio_effects::apply_voice_change(&chain_settings, mpv);
            }
        },
    );
}

fn playback_group(
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
    toggles: DesktopToggles,
) -> adw::PreferencesGroup {
    let playback_group = adw::PreferencesGroup::builder()
        .title(i18n("Playback"))
        .build();

    let gapless_mpv = mpv.cloned();
    add_switch_row(
        &playback_group,
        &i18n("No Gaps Between Songs"),
        &i18n("Albums made to play without breaks, such as live ones, play straight through"),
        keys::GAPLESS_AUDIO,
        settings,
        move |active| {
            if let Some(mpv) = &gapless_mpv {
                mpv.set_gapless(active);
            }
        },
    );
    let mix_mpv = mpv.cloned();
    let mix_row = add_spin_int_row(
        &playback_group,
        &i18n("Mix Each Song Into the Next"),
        &i18n(
            "The end of a song plays over the start of the next. Songs in a row on an album are not mixed",
        ),
        keys::CROSSFADE_SECONDS,
        0.0,
        crate::audio::song_mix::LONGEST_SECONDS,
        1.0,
        settings,
        move |seconds| {
            if let Some(mpv) = &mix_mpv {
                mpv.set_song_mixes(seconds > 0);
            }
        },
    );
    let off = i18n("Off");
    mix_row.set_width_chars(off.chars().count().try_into().unwrap_or(-1));
    mix_row.connect_output(move |row| {
        let seconds = row.value();
        if seconds == 0.0 {
            row.set_text(&off);
        } else {
            row.set_text(&i18n("{seconds} s").replace("{seconds}", &seconds.to_string()));
        }
        true
    });
    let resume_mpv = mpv.cloned();
    add_switch_row(
        &playback_group,
        &i18n("Resume Where You Left Off"),
        &i18n("A file of 20 minutes or more continues from where it stopped"),
        keys::RESUME_PLAYBACK,
        settings,
        move |active| {
            if let Some(mpv) = &resume_mpv {
                mpv.set_save_position(active);
            }
        },
    );
    add_switch_row(
        &playback_group,
        &i18n("Find Covers and Lyrics Online"),
        &i18n(
            "For a song without them, sends its artist, album and title to MusicBrainz and lyrics sites",
        ),
        keys::ONLINE_COVERS_AND_LYRICS,
        settings,
        |_| {},
    );
    // Taskbar progress (KDE Plasma / Unity → Unity launcher protocol).
    add_switch_row(
        &playback_group,
        &i18n("Progress on the Taskbar"),
        &i18n("Shows how far the song has played on the player icon"),
        keys::TASKBAR_PROGRESS,
        settings,
        toggles.taskbar_progress,
    );
    add_switch_row(
        &playback_group,
        &i18n("Icon in the System Tray"),
        &i18n("Playback controls in a small icon near the clock"),
        keys::TRAY_ICON,
        settings,
        toggles.tray_icon,
    );
    playback_group
}

/// Reset, where the player can reopen itself: standalone, not inside a host
/// application.
fn reset_group(parent: &gtk::Window) -> Option<adw::PreferencesGroup> {
    let app = parent.application()?;
    app.lookup_action(RESET_ACTION)?;
    let app = app.downgrade();
    let row = adw::ButtonRow::builder().title(i18n("Reset…")).build();
    // `css_classes` in a builder would replace the row's own style classes.
    row.add_css_class("destructive-action");
    big_gtk_kit::list::offer_activation(&row);
    // The Preferences window has no application of its own.
    row.connect_activated(move |row| {
        let Some(window) = row.root().and_downcast::<gtk::Window>() else {
            return;
        };
        if converter_is_in_the_way(&window) {
            return;
        }
        let app = app.clone();
        spawn_blocking_result(reset::stored_parts, move |stored| {
            if let Some(app) = app.upgrade() {
                ask_what_to_reset(&window, app, stored);
            }
        });
    });
    let group = adw::PreferencesGroup::new();
    group.add(&row);
    Some(group)
}

/// Whether the converter is open, told over `window`: the reset restarts the
/// program both share, which would end a conversion.
fn converter_is_in_the_way(window: &gtk::Window) -> bool {
    let is_open = big_audio_converter::is_open();
    if is_open {
        let alert = big_gtk_kit::alert::Alert::new(
            Some(window),
            Some(&i18n("Close Big Audio Converter First")),
            Some(&i18n(
                "To reset, the player closes and opens again, and the converter would close with it.",
            )),
        );
        alert.add_response("close", &i18n("Close"));
        alert.present();
    }
    is_open
}

/// One check per `stored` part, none checked: the person picks what goes, and
/// Reset stays off until they do.
fn ask_what_to_reset(window: &gtk::Window, app: gtk::Application, stored: Vec<ResetPart>) {
    if stored.is_empty() {
        let alert = big_gtk_kit::alert::Alert::new(
            Some(window),
            Some(&i18n("Nothing to Reset")),
            Some(&i18n("The player is already as on its first use.")),
        );
        alert.add_response("close", &i18n("Close"));
        alert.present();
        return;
    }
    let (list, checks) = reset_choices(&stored);
    let chosen: Vec<_> = checks.clone();
    let parent = window.downgrade();
    let alert = big_relm4_components::feedback::confirm::confirm_destructive(
        Some(window),
        &i18n("Reset the Player?"),
        &i18n(
            "Choose what is deleted. The player closes and opens again. Your music files stay where they are.",
        ),
        // The verb names what this button does: the checked items go.
        &i18n("Delete"),
        &i18n("Cancel"),
        move |confirmed| {
            let is_refused = || {
                parent
                    .upgrade()
                    .is_some_and(|w| converter_is_in_the_way(&w))
            };
            if !confirmed || is_refused() {
                return;
            }
            let chosen = chosen
                .iter()
                .filter(|(_, check)| check.is_active())
                .map(|(part, _)| *part)
                .collect();
            let choice = ResetChoice::for_chosen(chosen, &stored);
            app.activate_action(RESET_ACTION, Some(&choice.to_parameter().to_variant()));
        },
    );
    alert.set_extra_child(Some(&list));
    // An alert is 372 px wide by itself. At this width each row keeps its
    // subtitle on one line and the whole list fits a 720 px screen.
    alert.set_follows_content_size(false);
    alert.set_content_width(560);
    alert.set_content_height(-1);
    enable_verb_while_checked(&alert, &checks);
}

/// The list of `stored` parts, each with its unchecked check.
fn reset_choices(stored: &[ResetPart]) -> (gtk::ListBox, Vec<(ResetPart, gtk::CheckButton)>) {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let mut checks = Vec::with_capacity(stored.len());
    for &part in stored {
        let check = gtk::CheckButton::builder()
            .valign(gtk::Align::Center)
            .build();
        let row = adw::ActionRow::builder()
            .title(part.title())
            .subtitle(part.subtitle())
            .activatable_widget(&check)
            .build();
        row.add_prefix(&check);
        // One Tab stop per choice: the check, which says its name and state.
        row.set_focusable(false);
        list.append(&row);
        checks.push((part, check));
    }
    (list, checks)
}

/// Keep `alert`'s verb off while none of `checks` is checked.
fn enable_verb_while_checked(alert: &adw::AlertDialog, checks: &[(ResetPart, gtk::CheckButton)]) {
    // The verb's response id in big_relm4_components' confirm.
    const VERB: &str = "go";
    alert.set_response_enabled(VERB, false);
    let checked = Rc::new(std::cell::Cell::new(0_usize));
    let weak = alert.downgrade();
    for (_, check) in checks {
        let checked = Rc::clone(&checked);
        let weak = weak.clone();
        check.connect_toggled(move |check| {
            let count = if check.is_active() {
                checked.get() + 1
            } else {
                checked.get().saturating_sub(1)
            };
            checked.set(count);
            if let Some(alert) = weak.upgrade() {
                alert.set_response_enabled(VERB, count > 0);
            }
        });
    }
}

/// Present the Preferences window over `parent` at Music. `toggles`,
/// `volume_max_changed` and `appearance_changed` fire when their preference
/// changes, so the shell applies it without a restart.
pub fn show_preferences(
    parent: &gtk::Window,
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
    toggles: DesktopToggles,
    volume_max_changed: impl Fn() + 'static,
    appearance_changed: impl Fn() + 'static,
) {
    let music_page = create_music_page(settings, mpv, toggles);
    if let Some(group) = reset_group(parent) {
        music_page.add(&group);
    }
    let appearance_changed: Rc<dyn Fn()> = Rc::new(appearance_changed);
    let appearance_page = create_audio_colors_page(settings, &appearance_changed);
    let audio_actions = big_media_runtime::audio_effects::audio_preference_actions(
        settings,
        mpv,
        volume_max_changed,
    );
    let start = music_page.clone();
    let categories = [
        (i18n("Music"), "emblem-music-symbolic", music_page),
        (
            i18n("Audio"),
            "audio-speakers-symbolic",
            create_music_audio_page(settings, audio_actions),
        ),
        (
            i18n("Appearance"),
            "preferences-desktop-appearance-symbolic",
            appearance_page,
        ),
    ]
    .map(|(title, icon_name, page)| {
        crate::settings::attach_save_status_banner(&page, settings);
        PreferencesCategory {
            title,
            icon_name,
            page,
        }
    });
    show_preferences_window(
        parent,
        settings,
        (
            keys::PREFERENCES_WINDOW_WIDTH,
            keys::PREFERENCES_WINDOW_HEIGHT,
        ),
        (860, 640),
        categories.into(),
        &start,
    );
}
