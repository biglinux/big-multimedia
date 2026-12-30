//! General page: what happens during and after playback, the window, screen
//! lock, screenshots, and the reset-everything action.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use big_gtk_kit::file_dialog::FileRequest;
use big_media_data::i18n::i18n;
use big_media_data::settings::{Settings, keys};
use big_media_runtime::player::mpv_backend::MpvBackend;

use super::{PathRowSpec, add_switch_row, live, path_row};

/// The `loop-mode` setting's values, in the order every repeat menu lists them.
pub(crate) const LOOP_MODE_VALUES: &[&str] = &["no", "file", "playlist"];

/// Names of [`LOOP_MODE_VALUES`], in the same order.
pub(crate) fn loop_mode_labels() -> [String; 3] {
    [i18n("Off"), i18n("Current video"), i18n("Whole playlist")]
}

pub(super) fn page(
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
    on_restore_defaults: impl Fn(&gtk::Window) + 'static,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();

    let playback = adw::PreferencesGroup::builder()
        .title(i18n("Playback"))
        .build();
    add_switch_row(
        &playback,
        &i18n("Resume Where You Left Off"),
        &i18n("Reopen files at the point where you stopped watching"),
        keys::RESUME_PLAYBACK,
        settings,
        live(mpv, MpvBackend::set_save_position),
    );
    add_ending_rows(&playback, settings, mpv);
    add_switch_row(
        &playback,
        &i18n("Preview While Seeking"),
        &i18n("Show a thumbnail of the video when pointing at the progress bar"),
        keys::SEEKBAR_THUMBNAIL,
        settings,
        |_| {},
    );
    page.add(&playback);

    let window = adw::PreferencesGroup::builder()
        .title(i18n("Window and Screen"))
        .build();
    add_switch_row(
        &window,
        &i18n("Fit Window to Video"),
        &i18n("Keeps the window in the video's proportions, without black bars"),
        keys::AUTO_WINDOW_RESIZE,
        settings,
        // Read by the video shell's aspect snap, not by mpv.
        |_| {},
    );
    window.add(&keep_screen_on_row(settings));
    page.add(&window);

    page.add(&screenshot_group(settings));

    let reset = adw::PreferencesGroup::new();
    let restore = adw::ButtonRow::builder()
        .title(i18n("Restore Default Settings…"))
        .build();
    // `css_classes` in a builder would replace the row's own style classes.
    restore.add_css_class("destructive-action");
    big_gtk_kit::list::offer_activation(&restore);
    restore.connect_activated(move |row| {
        if let Some(window) = row.root().and_downcast::<gtk::Window>() {
            on_restore_defaults(&window);
        }
    });
    reset.add(&restore);
    page.add(&reset);

    page
}

/// What the player does once the last video ends, as the General page names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaybackEnd {
    LastFrame,
    StartScreen,
    ClosePlayer,
}

/// The choices of the "When Playback Ends" row, in its order.
const PLAYBACK_ENDS: [PlaybackEnd; 3] = [
    PlaybackEnd::LastFrame,
    PlaybackEnd::StartScreen,
    PlaybackEnd::ClosePlayer,
];

impl PlaybackEnd {
    /// The choice the stored `keep-open` and `idle-mode` values amount to.
    fn stored(keep_open: &str, idle: &str) -> Self {
        match (keep_open, idle) {
            ("no", "no" | "once") => Self::ClosePlayer,
            ("no", _) => Self::StartScreen,
            _ => Self::LastFrame,
        }
    }
}

/// Whether the stored `keep-open` value moves on to the next video.
fn plays_next(keep_open: &str) -> bool {
    keep_open != "always"
}

/// The `keep-open` value for these choices, and the `idle-mode` value when the
/// choice decides it. Without playing the next video every video holds its
/// last frame, so the end choice does not apply.
fn ending_keys(play_next: bool, end: PlaybackEnd) -> (&'static str, Option<&'static str>) {
    match (play_next, end) {
        (false, _) => ("always", None),
        (true, PlaybackEnd::LastFrame) => ("yes", None),
        (true, PlaybackEnd::StartScreen) => ("no", Some("yes")),
        (true, PlaybackEnd::ClosePlayer) => ("no", Some("no")),
    }
}

/// "Play the Next Video Automatically" and "When Playback Ends": two rows over
/// the `keep-open` and `idle-mode` keys.
fn add_ending_rows(
    group: &adw::PreferencesGroup,
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
) {
    let keep_open = settings.get_string(keys::KEEP_OPEN);
    let choice = Rc::new(Cell::new((
        plays_next(&keep_open),
        PlaybackEnd::stored(&keep_open, &settings.get_string(keys::IDLE_MODE)),
    )));
    let store = ending_writer(settings, mpv);

    let (play_next, end) = choice.get();
    let next_row = adw::SwitchRow::builder()
        .title(i18n("Play the Next Video Automatically"))
        .subtitle(i18n(
            "When a video ends, the next one in the playlist starts",
        ))
        .active(play_next)
        .build();
    group.add(&next_row);
    let end_row = playback_end_row(end);
    group.add(&end_row);

    {
        let choice = choice.clone();
        let store = store.clone();
        next_row.connect_active_notify(move |row| {
            let (_, end) = choice.get();
            choice.set((row.is_active(), end));
            store(row.is_active(), end);
        });
    }
    end_row.connect_selected_notify(move |row| {
        let Some(&end) = PLAYBACK_ENDS.get(row.selected() as usize) else {
            return;
        };
        let (play_next, _) = choice.get();
        choice.set((play_next, end));
        store(play_next, end);
    });
    next_row
        .bind_property("active", &end_row, "sensitive")
        .sync_create()
        .build();
    next_row
        .bind_property("active", &end_row, "subtitle")
        .transform_to(|_, play_next: bool| {
            Some(if play_next {
                String::new()
            } else {
                i18n("Each video stops on its last frame")
            })
        })
        .sync_create()
        .build();
}

/// Store a choice of the ending rows and hand it to the running player.
fn ending_writer(
    settings: &Settings,
    mpv: Option<&Arc<MpvBackend>>,
) -> Rc<dyn Fn(bool, PlaybackEnd)> {
    let settings = settings.clone();
    let mpv = mpv.cloned();
    Rc::new(move |play_next, end| {
        let (keep_open, idle) = ending_keys(play_next, end);
        let _ = settings.put_string(keys::KEEP_OPEN, keep_open);
        if let Some(idle) = idle {
            let _ = settings.put_string(keys::IDLE_MODE, idle);
        }
        // A video held at its end would act on the choice at once, closing the
        // player under this window: the next one loaded takes it.
        let Some(mpv) = mpv.as_ref().filter(|mpv| !mpv.eof_reached()) else {
            return;
        };
        mpv.set_keep_open(keep_open);
        // Applied now only with a file loaded; otherwise at the next load
        // (an empty playlist plus `idle=no` would make mpv quit).
        if let Some(idle) = idle
            && mpv.get_current_file().is_some()
        {
            mpv.set_idle(idle);
        }
    })
}

/// The "When Playback Ends" row, set to `end`.
fn playback_end_row(end: PlaybackEnd) -> adw::ComboRow {
    let labels = [
        i18n("Keep the last frame"),
        i18n("Show the start screen"),
        i18n("Close the player"),
    ];
    big_relm4_components::input::dropdown::build(
        adw::ComboRow::builder()
            .title(i18n("When Playback Ends"))
            .model(&gtk::StringList::new(
                &labels.each_ref().map(String::as_str),
            ))
            .selected(
                PLAYBACK_ENDS
                    .iter()
                    .position(|choice| *choice == end)
                    .and_then(|index| u32::try_from(index).ok())
                    .unwrap_or(0),
            ),
    )
}

/// A switch over `stop-screensaver`: on keeps the screen on while a video
/// plays. A stored `always` reads as on and stays until the switch changes.
fn keep_screen_on_row(settings: &Settings) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(i18n("Keep the Screen On"))
        .subtitle(i18n("Stops the screen from dimming or locking"))
        .active(settings.get_string(keys::STOP_SCREENSAVER) != "no")
        .build();
    let settings = settings.clone();
    // The video shell holds the inhibitor; it re-reads this on every play,
    // pause and end of file, and when the preferences close.
    row.connect_active_notify(move |row| {
        let value = if row.is_active() { "yes" } else { "no" };
        let _ = settings.put_string(keys::STOP_SCREENSAVER, value);
    });
    row
}

fn screenshot_group(settings: &Settings) -> adw::PreferencesGroup {
    // Screenshots are always PNG: the player validates the file mpv writes as
    // PNG before publishing it, so there is no format to choose.
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Screenshots"))
        .build();
    group.add(&path_row(
        PathRowSpec {
            title: i18n("Save To"),
            unset: i18n("Pictures folder"),
            choose_icon: "folder-open-symbolic",
            choose_tooltip: i18n("Choose Folder"),
            clear_tooltip: i18n("Use the Pictures Folder"),
            request: || FileRequest::select_folder().titled(i18n("Screenshot Folder")),
        },
        keys::SCREENSHOT_DIRECTORY,
        settings,
        // Read by `take_screenshot` for each capture, so nothing to apply live.
        |_| {},
    ));
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pair of choices the two rows offer reads back from the keys it
    /// writes; mpv's `keep-open` and `idle` manual pages are the oracle.
    #[test]
    fn ending_choices_round_trip() {
        for play_next in [true, false] {
            for end in PLAYBACK_ENDS {
                let (keep_open, idle) = ending_keys(play_next, end);
                assert_eq!(plays_next(keep_open), play_next, "{keep_open}");
                if play_next {
                    let idle = idle.unwrap_or("yes");
                    assert_eq!(
                        PlaybackEnd::stored(keep_open, idle),
                        end,
                        "{keep_open} {idle}"
                    );
                }
            }
        }
    }

    #[test]
    fn stored_ending_values_read() {
        let cases = [
            ("yes", "no", true, PlaybackEnd::LastFrame),
            ("always", "yes", false, PlaybackEnd::LastFrame),
            ("no", "yes", true, PlaybackEnd::StartScreen),
            ("no", "no", true, PlaybackEnd::ClosePlayer),
            ("no", "once", true, PlaybackEnd::ClosePlayer),
        ];
        for (keep_open, idle, play_next, end) in cases {
            assert_eq!(plays_next(keep_open), play_next, "{keep_open}");
            assert_eq!(
                PlaybackEnd::stored(keep_open, idle),
                end,
                "{keep_open} {idle}"
            );
        }
    }
}
