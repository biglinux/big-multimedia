//! The effects as FFmpeg filters.

use big_audio_effects::noise_reduction::{NoiseModel, VoiceGate, lavfi_chain};
use big_audio_effects::{LOUDNORM_STREAMING, equalizer};
use big_media_data::i18n::i18n;

use crate::error::{Error, Result};
use crate::job::{Effects, Noise};
use crate::process;

/// DPDFNet outside FFmpeg: the plugin's model and result, on several cores.
pub(crate) const OFFLINE_DENOISER: &str = "dpdfnet-enhance";
/// Each filter would round 16-bit samples again.
const IN_FLOAT: &str = "aformat=sample_fmts=fltp";
/// Loudness and true-peak limit of the standard volume.
const TARGET_LUFS: f64 = -16.0;
const PEAK_LIMIT_DBTP: f64 = -1.5;
/// Prints the loudness and the true peak of what passes, once at the end.
pub(crate) const MEASURE: &str = "ebur128=peak=true:framelog=quiet";

/// The effects of a job in order, around the denoiser that runs outside
/// FFmpeg when there is one.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Chain {
    /// All the filters, or those before `denoiser`.
    pub(crate) first: Vec<String>,
    pub(crate) denoiser: Option<OfflineDenoiser>,
    /// The filters after `denoiser`.
    pub(crate) last: Vec<String>,
    /// Running the chain twice costs more than keeping its result.
    pub(crate) is_slow: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OfflineDenoiser {
    pub(crate) attenuation: String,
    pub(crate) voice_only: Option<u8>,
}

impl Chain {
    pub(crate) fn new(effects: &Effects) -> Result<Self> {
        let offline = process::installed(OFFLINE_DENOISER);
        Self::with_denoiser(effects, offline, NoiseModel::plugin_available)
    }

    fn with_denoiser(
        effects: &Effects,
        offline: bool,
        plugin: impl Fn(NoiseModel) -> bool,
    ) -> Result<Self> {
        if !is_valid(effects) {
            return Err(invalid());
        }
        let mut first = Vec::new();
        let mut denoiser = None;
        if let Some(frequency) = effects.low_cut {
            first.push(format!("{IN_FLOAT},highpass=frequency={frequency}"));
        }
        if let Some(intensity) = effects.compressor {
            first.push(compressor(intensity));
        }
        match effects.noise {
            Some(noise) if offline && noise.model == NoiseModel::DpdfNet2 => {
                denoiser = Some(OfflineDenoiser {
                    attenuation: noise.model.attenuation_control(noise.strength),
                    voice_only: noise.voice_only,
                });
            }
            Some(Noise {
                model,
                strength,
                voice_only,
            }) => {
                if !plugin(model) {
                    return Err(Error::new(i18n(
                        "The selected noise reduction plugin is unavailable. Install it or turn noise reduction off.",
                    )));
                }
                first.push(lavfi_chain(
                    model,
                    strength,
                    false,
                    voice_only.map(VoiceGate::silencing),
                ));
            }
            None => {}
        }
        let mut last: Vec<_> = effects.gate.map(gate).into_iter().collect();
        last.extend(equalizer::lavfi_filters(&effects.equalizer));
        if effects.volume != 1.0 {
            if last.is_empty() {
                last.push(IN_FLOAT.to_owned());
            }
            last.push(format!("volume={}", effects.volume));
        }
        last.extend(tempo(effects.speed));
        if denoiser.is_none() {
            first.append(&mut last);
        }
        Ok(Self {
            first,
            denoiser,
            last,
            is_slow: effects.noise.is_some(),
        })
    }
}

/// The one filter of [`preview_filters`] that takes FFmpeg's `volume` command
/// for [`Effects::volume`]: the equalizer has a volume of its own.
pub const PREVIEW_VOLUME: &str = "volume@heard";

/// The filters that let a person hear `effects` before converting. The speed is
/// left to the player. The volume is always there, as [`PREVIEW_VOLUME`], so
/// that it can change while it plays.
///
/// # Errors
///
/// A number is out of range, or the noise reduction chosen is not installed.
pub fn preview_filters(effects: &Effects) -> Result<Vec<String>> {
    let heard = Effects {
        volume: 1.0,
        speed: 1.0,
        ..effects.clone()
    };
    if !is_valid(effects) {
        return Err(invalid());
    }
    let mut filters = Chain::with_denoiser(&heard, false, NoiseModel::plugin_available)?.first;
    filters.push(format!("{PREVIEW_VOLUME}={}", effects.volume));
    if effects.standard_volume {
        // The one gain a conversion applies is known only at the end.
        filters.push(LOUDNORM_STREAMING.to_owned());
    }
    Ok(filters)
}

pub(crate) fn invalid() -> Error {
    Error::new(i18n(
        "The media information or conversion settings are invalid.",
    ))
}

/// Whether FFmpeg takes every number of `effects`. `NaN` is in no range.
fn is_valid(effects: &Effects) -> bool {
    let unit = 0.0..=1.0;
    effects.compressor.is_none_or(|value| unit.contains(&value))
        && effects.gate.is_none_or(|value| unit.contains(&value))
        && effects
            .low_cut
            .is_none_or(|frequency| (20.0..=500.0).contains(&frequency))
        && effects.noise.is_none_or(|noise| {
            unit.contains(&noise.strength)
                && noise
                    .voice_only
                    .is_none_or(|level| (1..=5).contains(&level))
        })
        && effects
            .equalizer
            .iter()
            .all(|gain| (-40.0..=40.0).contains(gain))
        && (0.0..=10.0).contains(&effects.volume)
        && (0.1..=10.0).contains(&effects.speed)
}

fn amplitude(decibels: f64) -> f64 {
    10_f64.powf(decibels / 20.0)
}

/// Lower what is quieter than -50 to -15 dB by 40 to 90 dB, as `intensity`
/// goes from 0 to 1.
fn gate(intensity: f64) -> String {
    let intensity = intensity.sqrt();
    format!(
        "agate=threshold={:.6}:range={:.8}:attack=10:release=250:ratio=4:detection=rms",
        amplitude(-50.0 + intensity * 35.0),
        amplitude(-40.0 - intensity * 50.0),
    )
}

/// Lift quiet parts by `intensity`, 0 to 1.
fn compressor(intensity: f64) -> String {
    format!(
        "acompressor=threshold={:.6}:ratio={:.1}:attack=150:release=800:makeup={:.4}:knee={:.4}:detection=rms",
        amplitude(-20.0 - intensity * 20.0),
        3.0 + intensity * 7.0,
        amplitude(6.0 + intensity * 12.0),
        amplitude(12.0 + intensity * 4.0),
    )
}

/// Speed without a change of pitch. A step above 2 skips samples, and one
/// under 0.5 is refused.
fn tempo(speed: f64) -> Vec<String> {
    let mut steps = Vec::new();
    let mut left = speed;
    while left < 0.5 {
        steps.push("atempo=0.5".to_owned());
        left /= 0.5;
    }
    while left > 2.0 {
        steps.push("atempo=2".to_owned());
        left /= 2.0;
    }
    if left != 1.0 {
        steps.push(format!("atempo={left}"));
    }
    steps
}

/// The one gain that brings a sound to the standard volume, from what
/// [`MEASURE`] printed; none for silence.
pub(crate) fn standard_gain(printed: &[u8]) -> Vec<String> {
    let printed = String::from_utf8_lossy(printed);
    let Some((_, summary)) = printed.rsplit_once("Summary:") else {
        return Vec::new();
    };
    let value = |label: &str| {
        let (_, after) = summary.split_once(label)?;
        let value: f64 = after.split_whitespace().next()?.parse().ok()?;
        value.is_finite().then_some(value)
    };
    // -70 LUFS is where the measure stops hearing.
    let (Some(loudness), Some(peak)) = (value("I:").filter(|&lufs| lufs > -70.0), value("Peak:"))
    else {
        return Vec::new();
    };
    let gain = (TARGET_LUFS - loudness).min(PEAK_LIMIT_DBTP - peak);
    vec![IN_FLOAT.to_owned(), format!("volume={gain:.2}dB")]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(effects: &Effects, offline: bool) -> Chain {
        Chain::with_denoiser(effects, offline, |_| true).unwrap()
    }

    fn noise(model: NoiseModel) -> Effects {
        Effects {
            noise: Some(Noise {
                model,
                strength: 1.0,
                voice_only: Some(4),
            }),
            volume: 2.0,
            ..Effects::NONE
        }
    }

    #[test]
    fn no_effect_makes_no_filter() {
        let chain = chain(&Effects::NONE, true);
        assert!(chain.first.is_empty() && chain.last.is_empty());
        assert_eq!(chain.denoiser, None);
    }

    #[test]
    fn dpdfnet_leaves_ffmpeg_when_its_program_is_there() {
        let effects = noise(NoiseModel::DpdfNet2);
        let offline = chain(&effects, true);
        assert!(offline.first.is_empty());
        assert_eq!(offline.last, [IN_FLOAT, "volume=2"]);
        let denoiser = offline.denoiser.unwrap();
        assert_eq!(denoiser.attenuation, "48.00");
        assert_eq!(denoiser.voice_only, Some(4));
        for in_ffmpeg in [
            chain(&effects, false),
            chain(&noise(NoiseModel::DeepFilterNet3), true),
        ] {
            assert_eq!(in_ffmpeg.denoiser, None);
            assert!(in_ffmpeg.first[0].contains("ladspa="));
            // Down to silence, where a player leaves 20 dB more.
            assert!(in_ffmpeg.first[0].contains("=60|"), "{in_ffmpeg:?}");
            assert_eq!(in_ffmpeg.first[1..], [IN_FLOAT, "volume=2"]);
        }
    }

    #[test]
    fn a_missing_plugin_is_refused() {
        let effects = noise(NoiseModel::DeepFilterNet3);
        let error = Chain::with_denoiser(&effects, true, |_| false).unwrap_err();
        assert!(error.to_string().contains("unavailable"));
    }

    #[test]
    fn a_level_the_voice_detector_lacks_is_refused() {
        for (level, is_taken) in [(0, false), (1, true), (5, true), (6, false)] {
            let mut effects = noise(NoiseModel::DpdfNet2);
            effects.noise.as_mut().unwrap().voice_only = Some(level);
            assert_eq!(is_valid(&effects), is_taken, "{level}");
        }
    }

    /// Expected levels by hand: a quarter of the way is half of each range.
    #[test]
    fn the_gate_hears_what_was_cleaned() {
        let effects = Effects {
            low_cut: Some(80.0),
            gate: Some(0.25),
            ..noise(NoiseModel::DpdfNet2)
        };
        let chain = chain(&effects, true);
        assert_eq!(chain.first, [format!("{IN_FLOAT},highpass=frequency=80")]);
        let level = |decibels: f64| 10_f64.powf(decibels / 20.0);
        let (threshold, range) = (level(-32.5), level(-65.0));
        let wanted = format!("agate=threshold={threshold:.6}:range={range:.8}:");
        assert!(chain.last[0].starts_with(&wanted), "{:?}", chain.last);
        for (low_cut, gate) in [(Some(19.0), None), (Some(501.0), None), (None, Some(1.1))] {
            let effects = Effects {
                low_cut,
                gate,
                ..Effects::NONE
            };
            assert!(!is_valid(&effects), "{effects:?}");
        }
    }

    #[test]
    fn speed_is_split_into_steps_the_filter_does_well() {
        for (speed, steps) in [
            (1.0, &[][..]),
            (1.5, &["atempo=1.5"]),
            (5.0, &["atempo=2", "atempo=2", "atempo=1.25"]),
            (4.0, &["atempo=2", "atempo=2"]),
            (0.2, &["atempo=0.5", "atempo=0.5", "atempo=0.8"]),
        ] {
            assert_eq!(tempo(speed), steps, "{speed}");
        }
    }

    #[test]
    fn a_preview_keeps_a_volume_to_change_and_no_speed() {
        assert_eq!(preview_filters(&Effects::NONE).unwrap(), ["volume@heard=1"]);
        let effects = Effects {
            compressor: Some(0.5),
            volume: 1.5,
            speed: 2.0,
            standard_volume: true,
            ..Effects::NONE
        };
        let filters = preview_filters(&effects).unwrap();
        assert!(filters[0].starts_with("acompressor="));
        assert_eq!(filters[1..], ["volume@heard=1.5", LOUDNORM_STREAMING]);
        let loud = Effects {
            volume: 11.0,
            ..Effects::NONE
        };
        assert!(preview_filters(&loud).is_err());
    }

    fn summary(loudness: &str, peak: &str) -> Vec<u8> {
        format!(
            "  title : Summary: I: 3\n[Parsed_ebur128_0 @ 0x1] Summary:\n\n  Integrated loudness:\n    \
             I:         {loudness} LUFS\n    Threshold: -22.0 LUFS\n\n  True peak:\n    Peak:       {peak} dBFS\n"
        )
        .into_bytes()
    }

    /// Expected gains by hand: 4 dB lower to -16 LUFS; 14 dB higher would pass
    /// the peak limit, which leaves 6.5 dB.
    #[test]
    fn standard_volume_stops_at_the_peak_limit() {
        let gain = |loudness, peak| standard_gain(&summary(loudness, peak)).pop();
        assert_eq!(gain("-12.0", "-9.3").as_deref(), Some("volume=-4.00dB"));
        assert_eq!(gain("-30.0", "-8.0").as_deref(), Some("volume=6.50dB"));
        assert_eq!(gain("-70.0", "-inf"), None);
        assert_eq!(gain("-70.0", "-90.0"), None);
        assert_eq!(standard_gain(b""), Vec::<String>::new());
    }
}
