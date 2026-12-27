//! Video player preferences: one window with a sidebar of General, Video,
//! Audio, Subtitles, Appearance, Bar Buttons and Advanced. Rows persist to
//! `crate::settings` and, when a player is running, apply to mpv at once.
//! Technical options live on the Advanced page instead of behind a mode switch.

use adw::prelude::*;
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_gtk_kit::tooltip;
use big_player_ui::appearance::create_video_colors_page;
use big_player_ui::audio_preferences::create_player_audio_page;
use big_player_ui::preferences_window::{PreferencesCategory, show_preferences_window};
use std::rc::Rc;
use std::sync::Arc;

use crate::i18n::i18n;
use crate::player::mpv_backend::MpvBackend;
use crate::settings::{Settings, keys};
use crate::video::ui::appearance::layout::{add_layout_groups, create_buttons_page};
use big_player_ui::preference_rows::{
    add_combo_row, add_entry_row, add_index_combo_row, add_spin_double_row, add_spin_int_row,
    add_switch_row,
};

mod advanced;
pub(crate) mod general;
mod subtitles;
mod video;

/// The category the window opens at.
#[derive(Clone, Copy)]
pub enum OpenAt {
    General,
    Subtitles,
}

/// Present the preferences over `parent`, at `open_at`. `mpv` is `None` before
/// playback starts; rows then only store their value. `volume_max_changed`
/// fires after mpv took a new Maximum Volume, `appearance_changed` after a
/// color, shape or bar button row changed. `on_restore_defaults` receives the
/// window so the confirmation can stack on it and close it afterwards.
/// Returns the presented window, for callers that react to it closing.
pub fn show_preferences(
    parent: &adw::ApplicationWindow,
    settings: &Settings,
    mpv: Option<Arc<MpvBackend>>,
    open_at: OpenAt,
    volume_max_changed: impl Fn() + 'static,
    appearance_changed: impl Fn() + 'static,
    on_restore_defaults: impl Fn(&gtk::Window) + 'static,
) -> adw::Window {
    let mpv = mpv.as_ref();
    let (advanced_page, refresh_preset_rows) = advanced::page(settings, mpv);
    let audio_page = create_player_audio_page(
        settings,
        big_media_runtime::audio_effects::audio_preference_actions(
            settings,
            mpv,
            volume_max_changed,
        ),
    );
    let appearance_changed: Rc<dyn Fn()> = Rc::new(appearance_changed);
    let appearance_page = create_video_colors_page(settings, &appearance_changed);
    add_layout_groups(&appearance_page, settings, &appearance_changed);
    let general_page = general::page(settings, mpv, on_restore_defaults);
    let subtitles_page = subtitles::page(settings, mpv);
    let start = match open_at {
        OpenAt::General => general_page.clone(),
        OpenAt::Subtitles => subtitles_page.clone(),
    };
    let categories = [
        (i18n("General"), "preferences-system-symbolic", general_page),
        (
            i18n("Video"),
            "video-display-symbolic",
            video::page(settings, mpv, refresh_preset_rows),
        ),
        (i18n("Audio"), "audio-speakers-symbolic", audio_page),
        (
            i18n("Subtitles"),
            "media-view-subtitles-symbolic",
            subtitles_page,
        ),
        (
            i18n("Appearance"),
            "preferences-desktop-appearance-symbolic",
            appearance_page,
        ),
        (
            i18n("Bar Buttons"),
            "view-more-horizontal-symbolic",
            create_buttons_page(settings, &appearance_changed),
        ),
        (
            i18n("Advanced"),
            "applications-utilities-symbolic",
            advanced_page,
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
    )
}

/// The options mpv starts with, as the person wrote them.
pub(crate) fn mpv_options(s: &Settings) -> String {
    let mut options = s.get_string(keys::CUSTOM_MPV_OPTIONS);
    if s.get_bool(keys::GPU_DUMB_MODE) {
        if !options.is_empty() {
            options.push(',');
        }
        options.push_str("gpu-dumb-mode=yes");
    }
    options
}

/// Hand `mpv` the preferences of the picture, for any window that plays a video.
pub(crate) fn apply_picture_preferences(mpv: &MpvBackend, s: &Settings) {
    let custom_options = mpv.custom_option_values(&s.get_string(keys::CUSTOM_MPV_OPTIONS));
    // The preset first: the individual rows below may refine what it set.
    mpv.apply_render_profile(&s.get_string(keys::RENDER_PROFILE));
    mpv.set_hwdec(&s.get_string(keys::HWDEC));
    mpv.set_deinterlace(s.get_bool(keys::DEINTERLACE));
    mpv.set_tone_mapping(&s.get_string(keys::TONE_MAPPING));
    mpv.set_hdr_compute_peak(s.get_bool(keys::HDR_COMPUTE_PEAK));
    mpv.set_target_peak(i64::from(s.get_int(keys::TARGET_PEAK)));
    mpv.set_gamut_mapping_mode(&s.get_string(keys::GAMUT_MAPPING_MODE));
    mpv.set_icc_profile(&s.get_string(keys::ICC_PROFILE));
    mpv.set_icc_intent(i64::from(s.get_int(keys::ICC_INTENT)));
    mpv.restore_custom_options(&custom_options);
}

/// Hand every stored preference to a freshly started player. The rows only
/// push values while the window is open, so without this a restart silently
/// fell back to mpv's defaults. Keep this list in step with the pages. A custom
/// mpv option wins over the row for the same thing.
pub fn apply_saved_preferences(mpv: &MpvBackend, s: &Settings) {
    let custom_options = mpv.custom_option_values(&s.get_string(keys::CUSTOM_MPV_OPTIONS));
    apply_picture_preferences(mpv, s);

    // General
    mpv.set_loop_mode(&s.get_string(keys::LOOP_MODE));
    mpv.set_save_position(s.get_bool(keys::RESUME_PLAYBACK));
    mpv.set_keep_open(&s.get_string(keys::KEEP_OPEN));
    mpv.set_keep_open_pause(s.get_bool(keys::KEEP_OPEN_PAUSE));
    // An empty playlist with `idle=no` would make mpv quit; a load applies it.
    if mpv.get_current_file().is_some() {
        mpv.set_idle(&s.get_string(keys::IDLE_MODE));
    }

    // Audio
    big_media_runtime::audio_effects::apply_audio_preferences(s, mpv);

    // Subtitles
    mpv.set_preferred_sub_lang(&s.get_string(keys::PREFERRED_SUB_LANG));
    mpv.set_sub_auto(&s.get_string(keys::SUB_AUTO));
    crate::video::ui::track_options::apply_saved_subtitle_style(mpv, s);
    mpv.set_sub_margin_y(i64::from(s.get_int(keys::SUB_MARGIN_Y)));
    mpv.set_sub_scale_with_window(s.get_bool(keys::SUB_SCALE_WITH_WINDOW));
    mpv.set_sub_ass_scale_with_window(s.get_bool(keys::SUB_ASS_SCALE_WITH_WINDOW));
    mpv.set_sub_filter_sdh(s.get_bool(keys::SUB_FILTER_SDH));
    mpv.set_sub_filter_sdh_harder(s.get_bool(keys::SUB_FILTER_SDH_HARDER));

    // Advanced
    mpv.set_sub_gauss(s.get_double(keys::SUB_GAUSS));
    mpv.set_sub_gray(s.get_bool(keys::SUB_GRAY));
    mpv.set_cache(s.get_bool(keys::CACHE));
    mpv.set_cache_secs(i64::from(s.get_int(keys::CACHE_SECS)));
    mpv.set_cache_pause(s.get_bool(keys::CACHE_PAUSE));
    mpv.set_cache_on_disk(s.get_bool(keys::CACHE_ON_DISK));
    mpv.set_demuxer_readahead_secs(s.get_double(keys::DEMUXER_READAHEAD_SECS));
    mpv.set_screenshot_png_compression(i64::from(s.get_int(keys::SCREENSHOT_PNG_COMPRESSION)));
    mpv.set_screenshot_tag_colorspace(s.get_bool(keys::SCREENSHOT_TAG_COLORSPACE));
    mpv.set_screenshot_high_bit_depth(s.get_bool(keys::SCREENSHOT_HIGH_BIT_DEPTH));
    mpv.set_custom_shaders(&s.get_string(keys::GLSL_SHADERS));
    crate::video::ui::filters::apply_saved_enhancement(mpv, s);
    mpv.restore_custom_options(&custom_options);
}

/// Forward a row's new value to the running player, if there is one.
fn live<T: 'static>(
    mpv: Option<&Arc<MpvBackend>>,
    apply: fn(&MpvBackend, T),
) -> impl Fn(T) + 'static {
    let mpv = mpv.cloned();
    move |value| {
        if let Some(mpv) = &mpv {
            apply(mpv, value);
        }
    }
}

/// [`live`] for text values, which arrive borrowed.
fn live_str(
    mpv: Option<&Arc<MpvBackend>>,
    apply: fn(&MpvBackend, &str),
) -> impl Fn(&str) + 'static {
    let mpv = mpv.cloned();
    move |value| {
        if let Some(mpv) = &mpv {
            apply(mpv, value);
        }
    }
}

/// What a [`path_row`] shows and asks.
struct PathRowSpec {
    title: String,
    /// The subtitle while no path is stored.
    unset: String,
    choose_icon: &'static str,
    choose_tooltip: String,
    clear_tooltip: String,
    /// Builds the chooser each time the choose button is pressed.
    request: fn() -> FileRequest,
}

/// A row showing the path stored in `key`, with a button that picks another
/// one and a button, shown while a path is stored, that clears it. `on_change`
/// gets each stored value, empty when cleared.
fn path_row(
    spec: PathRowSpec,
    key: keys::StringKey,
    settings: &Settings,
    on_change: impl Fn(&str) + 'static,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(&spec.title).build();
    let choose = tooltip::icon_button(
        spec.choose_icon,
        &spec.choose_tooltip,
        &["image-button", "flat"],
    );
    let clear = tooltip::icon_button(
        "edit-undo-symbolic",
        &spec.clear_tooltip,
        &["image-button", "flat"],
    );
    choose.set_valign(gtk::Align::Center);
    clear.set_valign(gtk::Align::Center);
    row.add_suffix(&clear);
    row.add_suffix(&choose);
    row.set_activatable_widget(Some(&choose));

    let show = path_display(&row, &clear, spec.unset);
    show(&settings.get_string(key));

    let save = {
        let settings = settings.clone();
        Rc::new(move |path: &str| {
            let _ = settings.put_string(key, path);
            show(path);
            on_change(path);
        })
    };
    {
        let save = save.clone();
        clear.connect_clicked(move |_| save(""));
    }
    let request = spec.request;
    choose.connect_clicked(move |button| {
        let parent = button.root().and_downcast::<gtk::Window>();
        let save = save.clone();
        let alert_parent = parent.clone();
        file_dialog::present(parent.as_ref(), request(), move |answer| {
            let Some(path) = file_dialog::local_path(answer) else {
                return;
            };
            // The color profile goes to mpv, and the screenshot folder to staging, as UTF-8 text.
            match path.to_str() {
                Some(path) => save(path),
                None => big_relm4_components::feedback::statement::tell(
                    alert_parent.as_ref(),
                    &i18n("Name Cannot Be Used"),
                    &i18n(
                        "This name, or the name of a folder that holds it, uses an older text encoding. Rename it in the file manager, then choose it again.",
                    ),
                    &i18n("Close"),
                )
                .present(),
            }
        });
    });
    row
}

/// Show `path` as `row`'s subtitle, `unset` when empty, with `clear` only
/// while there is a path to clear.
fn path_display(row: &adw::ActionRow, clear: &gtk::Button, unset: String) -> impl Fn(&str) + use<> {
    let row = row.downgrade();
    let clear = clear.downgrade();
    move |path: &str| {
        if let Some(row) = row.upgrade() {
            row.set_subtitle(&if path.is_empty() {
                unset.clone()
            } else {
                glib::markup_escape_text(path).to_string()
            });
        }
        if let Some(clear) = clear.upgrade() {
            clear.set_visible(!path.is_empty());
        }
    }
}
