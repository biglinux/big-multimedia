//! Audio player preferences: a native `adw::PreferencesDialog` with the Music
//! page (volume leveling, gapless, resume, taskbar progress, tray icon) and the Audio page
//! shared with the video player.

use adw::prelude::*;
use std::sync::Arc;

use big_player_ui::audio_preferences::create_music_audio_page;

use crate::i18n::i18n;
use crate::player::mpv_backend::MpvBackend;
use crate::settings::{Settings, keys};
use big_player_ui::preference_rows::{add_combo_row, add_spin_double_row, add_switch_row};

/// What the shell does when a desktop-integration switch changes, so the
/// choice applies without a restart.
pub struct DesktopToggles {
    /// Taskbar progress: the MPRIS service shows or clears it.
    pub taskbar_progress: Box<dyn Fn(bool) + 'static>,
    /// Tray icon: the shell adds or removes it.
    pub tray_icon: Box<dyn Fn(bool) + 'static>,
}

pub(super) fn create_music_page(
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
    toggles: DesktopToggles,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title(i18n("Music"))
        .icon_name("emblem-music-symbolic")
        .build();

    let leveling_group = adw::PreferencesGroup::builder()
        .title(i18n("Same Volume Across Songs"))
        .description(i18n(
            "So you do not have to adjust the volume between songs",
        ))
        .build();

    let m = mpv.cloned();
    let leveling_row = add_combo_row(
        &leveling_group,
        &i18n("Level By"),
        &i18n("Uses the loudness stored in the files"),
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
            &i18n("Leveling Boost"),
            &i18n("In decibels; positive values play louder, negative softer"),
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
    {
        let mpv = mpv.cloned();
        let chain_settings = settings.clone();
        add_switch_row(
            &leveling_group,
            &i18n("Even Volume While Playing"),
            &i18n(
                "Works without stored loudness, but softens the contrast between loud and quiet parts",
            ),
            keys::AUDIO_NORMALIZE,
            settings,
            move |_| {
                if let Some(mpv) = &mpv {
                    big_media_runtime::audio_effects::apply_voice_change(&chain_settings, mpv);
                }
            },
        );
    }
    page.add(&leveling_group);

    let playback_group = adw::PreferencesGroup::builder()
        .title(i18n("Playback"))
        .build();

    {
        let mpv = mpv.cloned();
        add_switch_row(
            &playback_group,
            &i18n("No Gaps Between Songs"),
            &i18n("Albums recorded as one continuous piece play without pauses"),
            keys::GAPLESS_AUDIO,
            settings,
            move |active| {
                if let Some(mpv) = &mpv {
                    mpv.set_gapless(active);
                }
            },
        );
    }
    {
        let mpv = mpv.cloned();
        add_switch_row(
            &playback_group,
            &i18n("Resume Where You Left Off"),
            &i18n("Playing a song again continues from where it stopped"),
            keys::RESUME_PLAYBACK,
            settings,
            move |active| {
                if let Some(mpv) = &mpv {
                    mpv.set_save_position(active);
                }
            },
        );
    }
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
        &i18n("A one-color icon that follows the panel theme, with playback controls"),
        keys::TRAY_ICON,
        settings,
        toggles.tray_icon,
    );

    page.add(&playback_group);

    page
}

/// `toggles` and `volume_max_changed` fire when their preference changes, so
/// the shell applies it without a restart.
pub fn show_audio_preferences(
    parent: &impl IsA<gtk::Widget>,
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
    toggles: DesktopToggles,
    volume_max_changed: impl Fn() + 'static,
) {
    let dialog = adw::PreferencesDialog::builder()
        .title(i18n("Settings"))
        .search_enabled(true)
        .content_width(640)
        .content_height(720)
        .build();
    let pages = [
        create_music_page(settings, mpv, toggles),
        create_music_audio_page(
            settings,
            big_media_runtime::audio_effects::audio_preference_actions(
                settings,
                mpv,
                volume_max_changed,
            ),
        ),
    ];
    for page in &pages {
        crate::settings::attach_save_status_banner(page, settings);
        dialog.add(page);
    }
    dialog.present(Some(parent));
}
