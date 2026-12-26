//! Per-mode mpv `MpvInitializer` option helpers (video, audio-only,
//! playback, watch-later, IPC, custom).

use log::{error, warn};

use super::MpvBackend;
use super::client::{MpvError, MpvInitializer};

/// PulseAudio/PipeWire client name reported to the sound server. mpv's default
/// ("mpv") is what audio mixers show and what `module-stream-restore` keys the
/// remembered per-application volume on. Use the stable program name so the
/// stream is attributed to this player and its volume memory survives restarts.
pub(super) fn audio_client_name() -> String {
    gtk::glib::prgname()
        .map(|name| name.to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "big-media-player".to_string())
}

/// Parse `key=value,key2="a,b"` into owned pairs: a comma between quotes
/// belongs to the value, and quotes around a whole value are taken off. Quotes
/// open right after a `=` and close before a comma or the end. A bare key means `yes`, and empty segments are dropped.
pub(super) fn parse_custom_options(custom: &str) -> Vec<(String, String)> {
    let mut rest = custom;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let (option, after) = rest.split_at(option_end(rest));
        rest = after.strip_prefix(',').unwrap_or(after);
        Some(option)
    })
    .filter_map(|opt| {
        let opt = opt.trim();
        if opt.is_empty() {
            return None;
        }
        let mut parts = opt.splitn(2, '=');
        let key = parts.next()?.trim().to_string();
        let value = parts.next().unwrap_or("yes").trim();
        let value = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or(value);
        Some((key, value.to_string()))
    })
    .collect()
}

/// Where the first option of `options` ends: at its first comma outside quotes.
fn option_end(options: &str) -> usize {
    let mut from = 0;
    loop {
        let comma = options[from..].find(',').map(|at| from + at);
        let end = comma.unwrap_or(options.len());
        let Some(open) = options[from..end].find("=\"").map(|at| from + at + 2) else {
            return end;
        };
        // A quote that never closes is a character of the value.
        let Some(close) = options[open..]
            .match_indices('"')
            .map(|(at, _)| open + at + 1)
            .find(|&close| {
                matches!(
                    options[close..].trim_start().chars().next(),
                    None | Some(',')
                )
            })
        else {
            return end;
        };
        from = close;
    }
}

/// mpv starts a Lua VM and thread for each of its built-in scripts. The players
/// drive mpv through their own UI (no OSD, no default bindings), so the stats
/// overlay, console, select menu, commands, positioning, context menu and
/// auto-profiles are never reachable, and each costs memory. `ytdl` stays on:
/// it plays web video URLs. A mpv without one of these options just keeps it.
pub(super) fn disable_unused_builtin_scripts(init: &MpvInitializer) {
    for option in [
        "load-stats-overlay",
        "load-console",
        "load-select",
        "load-commands",
        "load-positioning",
        "load-context-menu",
        "load-auto-profiles",
    ] {
        if let Err(error) = init.set_option(option, "no") {
            log::debug!("mpv has no {option}: {error}");
        }
    }
}

pub(super) fn apply_video_options(init: &MpvInitializer) -> Result<(), MpvError> {
    init.set_option("vo", "libmpv")?;
    init.set_option("hwdec", "auto-safe")?;
    init.set_option("gpu-hwdec-interop", "auto")?;
    init.set_option("dither-depth", "auto")?;
    init.set_option("correct-downscaling", "no")?;
    init.set_option("sigmoid-upscaling", "no")?;
    init.set_option("linear-downscaling", "no")?;
    init.set_option("hdr-compute-peak", "no")?;
    init.set_option("scale", "bilinear")?;
    init.set_option("dscale", "bilinear")?;
    init.set_option("video-sync", "audio")?;
    // The render API is called with BLOCK_FOR_TARGET_TIME=0, so mpv must not
    // render ahead of the target display time: without this the frames it hands
    // us are early and A/V sync is slightly off (render.h, MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME).
    init.set_option("video-timing-offset", "0")?;
    init.set_option("interpolation", "no")?;
    init.set_option("vd-lavc-dr", "auto")?;
    Ok(())
}

/// Empty `audio_output` leaves mpv's auto-detection in place.
pub(super) fn apply_audio_output(init: &MpvInitializer, audio_output: &str) {
    if audio_output.is_empty() {
        return;
    }
    if let Err(error) = init.set_option("ao", audio_output.to_string()) {
        error!("Failed to set audio output '{audio_output}': {error}");
    }
}

/// Lua patterns, over the lowercased URL without its scheme, of the IPTV
/// addresses mpv never hands to yt-dlp: its command line, which other
/// programs can read, would show the login they hold.
const YTDL_EXCLUDE: &str = concat!(
    "ytdl_hook-exclude=",
    "/live/[^/]+/[^/]+/%d+%.?%w*%f[?%z]|",
    "/movie/[^/]+/[^/]+/%d+%.%w+%f[?%z]|",
    "/series/[^/]+/[^/]+/%d+%.%w+%f[?%z]|",
    "/timeshift/[^/]+/[^/]+/[^/]+/[^/]+/%d+%.?%w*%f[?%z]|",
    "/playlist/[^/]+/[^/]+/m3u|",
    "^[^/]*@|",
    "[?&]password=[^&]|",
    "[?&]passwd=[^&]|",
    "[?&]pass=[^&]|",
    "[?&]pwd=[^&]|",
    "[?&]token=[^&]|",
    "[?&]access_token=[^&]",
);

/// What both players set alike: the player stays open and idle, takes no
/// input or on-screen display of its own, and starts at the shared volume cap.
fn apply_shared_options(init: &MpvInitializer) -> Result<(), MpvError> {
    disable_unused_builtin_scripts(init);
    init.set_option("script-opts", YTDL_EXCLUDE)?;
    // On only for what says it leads elsewhere, as each file opens.
    init.set_option("access-references", "no")?;
    init.set_option("keep-open", "yes")?;
    init.set_option("keep-open-pause", "no")?;
    init.set_option("idle", "yes")?;
    init.set_option("input-default-bindings", "no")?;
    init.set_option("input-vo-keyboard", "no")?;
    init.set_option("osc", "no")?;
    init.set_option("osd-level", "0")?;
    init.set_option("volume-max", super::volume::VOLUME_MAX_AT_START)?;
    init.set_option("audio-client-name", audio_client_name())?;
    Ok(())
}

pub(super) fn apply_playback_options(init: &MpvInitializer) -> Result<(), MpvError> {
    apply_shared_options(init)?;
    init.set_option("sub-auto", "fuzzy")?;
    init.set_option("sub-file-paths", "Subs:subs:Subtitles:subtitles:Sub:sub")?;
    init.set_option("demuxer-max-bytes", "10MiB")?;
    init.set_option("demuxer-max-back-bytes", "4MiB")?;
    init.set_option("framedrop", "vo")?;
    // The sync pages set both for one video; a saved position brings its own back.
    init.set_option("reset-on-next-file", "sub-delay,audio-delay")?;
    init.set_option("screenshot-format", "png")?;
    init.set_option("screenshot-template", "%F-%p")?;
    Ok(())
}

/// Audio-only variant: no video output, with the demuxer cache of
/// [`AudioCacheProfile::Music`](crate::player::mpv_backend::AudioCacheProfile::Music). Loads switch the profile through
/// [`super::MpvBackend::set_audio_cache_profile`].
pub(super) fn apply_audio_only_options(init: &MpvInitializer) -> Result<(), MpvError> {
    apply_shared_options(init)?;
    init.set_option("vo", "null")?;
    init.set_option("video", "no")?;
    init.set_option("hwdec", "no")?;
    init.set_option("gapless-audio", "yes")?;
    // A song queued to mix into the one that plays is open before that ends.
    init.set_option("prefetch-playlist", "yes")?;
    // In milliseconds: the sound server asks for sound half as often as with
    // its own choice.
    init.set_option("pipewire-buffer", "85")?;
    let profile = crate::player::mpv_backend::types::AudioCacheProfile::Music;
    init.set_option("demuxer-max-bytes", profile.forward_bytes())?;
    init.set_option("demuxer-max-back-bytes", profile.back_bytes())?;
    Ok(())
}

/// A player of files a program is about to convert: it keeps no position, opens
/// nothing a file names and holds little of it in memory.
pub(super) fn apply_preview_options(init: &MpvInitializer) -> Result<(), MpvError> {
    apply_audio_only_options(init)?;
    init.set_option("config", "no")?;
    init.set_option("keep-open", "no")?;
    init.set_option("ytdl", "no")?;
    init.set_option("resume-playback", "no")?;
    // An HLS playlist under the name of a song would reach the network.
    init.set_option("demuxer-lavf-o", "protocol_whitelist=file")?;
    init.set_option("audio-file-auto", "no")?;
    init.set_option("replaygain", "no")?;
    let profile = crate::player::mpv_backend::types::AudioCacheProfile::Podcast;
    init.set_option("demuxer-max-bytes", profile.forward_bytes())?;
    init.set_option("demuxer-max-back-bytes", profile.back_bytes())
}

/// What mpv restores per file. Filters, speed, volume and picture settings
/// belong to the apps' own settings: restored behind their back, the UI
/// would disagree with what mpv plays.
pub(super) const VIDEO_WATCH_LATER_OPTIONS: &str = "start,aid,sid,sub-delay,audio-delay";
pub(super) const AUDIO_WATCH_LATER_OPTIONS: &str = "start";

/// Persist mpv's per-file resume state under XDG data. `subdir` is the
/// path below `$XDG_DATA_HOME` (e.g. `"big-video-player/watch_later"`).
pub(super) fn apply_watch_later(
    init: &MpvInitializer,
    subdir: &str,
    options: &str,
) -> Result<(), MpvError> {
    if let Some(data_dir) = big_os_kit::settings::data_home_checked()
        && let Some(data_dir) = data_dir.to_str()
    {
        let watch_dir = format!("{data_dir}/{subdir}");
        let _ = std::fs::create_dir_all(&watch_dir);
        init.set_option("watch-later-directory", watch_dir)?;
    } else {
        warn!("No XDG data directory; mpv keeps resume points in its own default");
    }
    init.set_option("watch-later-options", options)
}

/// Apply user-supplied `key=value` pairs; individual failures are logged
/// but don't abort initialization. The log leaves out the value, which may
/// hold a header or a password.
pub(super) fn apply_custom_options(init: &MpvInitializer, opts: &[(String, String)]) {
    for (key, value) in opts {
        // It replaces the whole list, with what keeps a login from yt-dlp.
        let value = if key == "script-opts" {
            format!("{value},{YTDL_EXCLUDE}")
        } else {
            value.clone()
        };
        if let Err(error) = init.set_option(key, value) {
            error!("Custom mpv option {key:?} rejected: {error}");
        }
    }
}

/// What the custom options left on a player, to survive its saved preferences.
pub struct CustomOptionValues(Vec<(String, String)>);

impl MpvBackend {
    /// The values the options named in `custom` hold on this player. Read
    /// before the saved preferences, for [`Self::restore_custom_options`].
    #[must_use]
    pub fn custom_option_values(&self, custom: &str) -> CustomOptionValues {
        let values = parse_custom_options(custom)
            .into_iter()
            .filter_map(|(key, given)| {
                // A profile sets other options and has no value to read.
                if key == "profile" {
                    return Some((key, given));
                }
                let value = self.with_mpv(|mpv| mpv.get_property::<String>(&key).ok())?;
                Some((key, value))
            });
        CustomOptionValues(values.collect())
    }

    /// Put back each custom option the saved preferences replaced.
    pub fn restore_custom_options(&self, values: &CustomOptionValues) {
        self.with_mpv(|mpv| {
            for (name, value) in &values.0 {
                if mpv.get_property::<String>(name).ok().as_ref() != Some(value)
                    && let Err(error) = mpv.set_property(name, value.as_str())
                {
                    error!("Custom mpv option {name:?} not restored: {error}");
                }
            }
        });
    }
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use crate::player::mpv_backend::MpvBackend;

    #[test]
    fn audio_player_takes_shared_options() {
        let (sender, _events) = async_channel::unbounded();
        let backend = MpvBackend::new_audio_only_with_output(sender, "").unwrap();
        backend.with_mpv(|mpv| {
            assert_eq!(mpv.get_property::<String>("idle").unwrap(), "yes");
            assert_eq!(mpv.get_property::<String>("keep-open").unwrap(), "yes");
            assert_eq!(mpv.get_property::<i64>("osd-level").unwrap(), 0);
            assert_eq!(
                mpv.get_property::<f64>("volume-max").unwrap(),
                super::super::volume::VOLUME_MAX_AT_START as f64
            );
            assert_eq!(
                mpv.get_property::<String>("audio-client-name").unwrap(),
                super::audio_client_name()
            );
        });
    }
}
