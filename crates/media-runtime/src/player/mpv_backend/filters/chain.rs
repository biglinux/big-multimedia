//! Builds mpv's audio filters from the equalizer, noise reduction and volume
//! settings.

use big_audio_effects::noise_reduction::{VoiceGate, lavfi_chain};
use big_audio_effects::{LOUDNORM_STREAMING, equalizer};

use crate::player::mpv_backend::AudioEffects;

/// Build the lavfi audio filter chain string from AudioEffects.
/// Returns individual filter entries, joined with `,` into one lavfi graph.
pub(super) fn build_audio_filter_chain(fx: &AudioEffects) -> Vec<String> {
    let mut filters = Vec::new();

    if fx.nr_strength > 0.0 {
        // A missing plugin would fail the whole graph, silencing playback.
        if fx.nr_model.plugin_available() {
            filters.push(lavfi_chain(
                fx.nr_model,
                fx.nr_strength,
                fx.nr_mono,
                fx.nr_voice_only.map(VoiceGate::lowering),
            ));
        }
    }

    filters.extend(equalizer::lavfi_filters(&fx.eq_points));

    // Last, so the denoiser taking out music and noise or an equalizer boost
    // leaves the loudness heard where it was.
    if fx.normalize {
        filters.push(LOUDNORM_STREAMING.to_string());
    }

    filters
}

#[cfg(test)]
mod tests {
    use super::*;
    use big_audio_effects::equalizer::EQ_BAND_FREQUENCIES;
    use big_audio_effects::noise_reduction::NoiseModel;
    use proptest::prelude::*;

    fn effects(normalize: bool, nr_strength: f64, eq_points: [f64; 10]) -> AudioEffects {
        AudioEffects {
            normalize,
            nr_strength,
            nr_model: NoiseModel::DpdfNet2,
            nr_mono: false,
            nr_voice_only: None,
            eq_points,
        }
    }

    /// Expected graph written from DPDFNet-2's plugin, half strength being
    /// -10 log2(1 - 0.5 (1 - 2^-4.8)) = 9.5 dB of its 48, the 2880-sample
    /// delay and the 24000-sample lead-in.
    #[test]
    fn noise_reduction_requires_installed_chain() {
        let chain = build_audio_filter_chain(&effects(false, 0.5, [0.0; 10]));
        if NoiseModel::DpdfNet2.plugin_available() {
            assert_eq!(
                chain,
                [concat!(
                    "aresample=48000,asplit[bvcnr_main][bvcnr_head];",
                    "[bvcnr_head]atrim=end_sample=24000,apad=whole_len=24000,areverse,",
                    "asetpts=PTS-STARTPTS-24000/SR/TB[bvcnr_pre];",
                    "[bvcnr_pre][bvcnr_main]concat=n=2:v=0:a=1,apad=pad_len=2880,",
                    "ladspa=file=/usr/lib/ladspa/libdpdfnet_native.so:plugin=dpdfnet_native_48hr:",
                    "controls=c0=9.50,atrim=start_sample=26880,asetpts=PTS-2880/SR/TB",
                )]
            );
        } else {
            assert!(chain.is_empty(), "{chain:?}");
        }
    }

    #[test]
    fn no_effects_build_empty_chain() {
        assert_eq!(
            build_audio_filter_chain(&effects(false, 0.0, [0.0; 10])),
            Vec::<String>::new()
        );
    }

    #[test]
    fn normalize_adds_loudnorm() {
        let chain = build_audio_filter_chain(&effects(true, 0.0, [0.0; 10]));
        assert_eq!(chain.len(), 1);
        assert!(chain[0].contains("loudnorm"));
    }

    #[test]
    fn loudnorm_follows_other_effects() {
        let chain = build_audio_filter_chain(&effects(true, 0.5, [3.0; 10]));
        assert_eq!(chain.last().map(String::as_str), Some(LOUDNORM_STREAMING));
    }

    #[test]
    fn flat_bands_add_no_filter() {
        let mut points = [0.0; 10];
        points[0] = -6.0;
        let chain = build_audio_filter_chain(&effects(false, 0.0, points));
        let chain = chain.join(",");
        assert!(chain.contains("equalizer=f=31:"), "{chain}");
        assert!(!chain.contains("f=1000:"), "{chain}");
    }

    #[test]
    fn equalizer_runs_in_floating_point() {
        let chain = build_audio_filter_chain(&effects(false, 0.0, [3.0; 10]));
        assert_eq!(chain[0], "aformat=sample_fmts=fltp");
    }

    /// Level of a tone of `frequency` after FFmpeg ran `chain` on it, in dB
    /// over the tone's own.
    fn level_through(chain: &str, frequency: f64) -> f64 {
        let output = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-f", "lavfi", "-i"])
            .arg(format!(
                "aevalsrc=0.1*sin(2*PI*{frequency}*t):s=48000:d=1.5"
            ))
            .args(["-af", chain, "-ss", "0.5", "-f", "f64le", "-"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let samples = output.stdout.as_chunks::<8>().0;
        let power: f64 = samples
            .iter()
            .map(|bytes| f64::from_le_bytes(*bytes).powi(2))
            .sum::<f64>()
            / samples.len() as f64;
        10.0 * (power / 0.005).log10()
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn sound_follows_drawn_curve() {
        let treble = [0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 4.0, 5.0, 6.0, 6.0];
        let zigzag = std::array::from_fn(|band| if band % 2 == 0 { 12.0 } else { -12.0 });
        for (points, highest) in [(treble, 6.0), (zigzag, 12.0)] {
            let chain = build_audio_filter_chain(&effects(false, 0.0, points)).join(",");
            for (point, frequency) in points.into_iter().zip(EQ_BAND_FREQUENCIES) {
                let level = level_through(&chain, frequency);
                assert!(level < 0.05, "{level} dB louder at {frequency} Hz");
                let off = level - (point - highest);
                assert!(off.abs() < 1.0, "{off} dB off at {frequency} Hz");
            }
        }
    }

    proptest! {
        #[test]
        #[cfg_attr(miri, ignore)]
        fn any_curve_joins_into_one_graph(
            normalize in any::<bool>(),
            points in proptest::array::uniform10(-12.0_f64..=12.0),
        ) {
            let chain = build_audio_filter_chain(&effects(normalize, 0.0, points));
            prop_assert!(chain.iter().all(|filter| !filter.is_empty()));
            let graph = format!(",{},", chain.join(","));
            prop_assert!(chain.is_empty() || !graph.contains(",,"), "{graph}");
            prop_assert!(!graph.contains("[]") && !graph.contains("()"), "{graph}");
        }

        #[test]
        #[cfg_attr(miri, ignore)]
        fn inaudible_bands_build_empty_chain(
            points in proptest::array::uniform10(-0.03_f64..=0.03),
        ) {
            let chain = build_audio_filter_chain(&effects(false, 0.0, points));
            prop_assert!(chain.is_empty(), "{chain:?}");
        }
    }
}
