use big_audio_effects::noise_reduction::{NoiseModel, lavfi_chain};

use crate::player::mpv_backend::AudioEffects;

/// EBU R128 streaming target (-16 LUFS, TP=-1.5). Use for live playback effects.
/// loudnorm outputs at 192 kHz, its true-peak rate: the resampler brings the
/// stream back to the rate the sound server runs at.
const LOUDNORM_STREAMING: &str = "loudnorm=I=-16:TP=-1.5:LRA=11,aresample=48000";

/// Build the lavfi audio filter chain string from AudioEffects.
/// Returns individual filter entries, joined with `,` into one lavfi graph.
pub fn build_audio_filter_chain(fx: &AudioEffects) -> Vec<String> {
    let mut filters = Vec::new();

    if fx.nr_strength > 0.0 {
        // A missing plugin would fail the whole graph, silencing playback.
        let model = NoiseModel::from_i32_or_default(fx.nr_model);
        if model.plugin_available() {
            filters.push(lavfi_chain(
                model,
                fx.nr_strength,
                fx.nr_mono,
                fx.nr_voice_only,
            ));
        }
    }

    for &(freq, gain) in fx.eq_bands {
        if gain.abs() > 0.1 {
            filters.push(format!("equalizer=f={freq}:t=o:w=1.0:g={gain}"));
        }
    }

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

    fn effects(normalize: bool, nr_strength: f64, eq_bands: &[(f64, f64)]) -> AudioEffects<'_> {
        AudioEffects {
            normalize,
            nr_strength,
            nr_model: NoiseModel::DpdfNet2.index() as i32,
            nr_mono: false,
            nr_voice_only: None,
            eq_bands,
        }
    }

    /// Expected graph written from DPDFNet-2's plugin, half strength being
    /// -10 log2(1 - 0.5 (1 - 2^-4.8)) = 9.5 dB of its 48, the 2880-sample
    /// delay and the 24000-sample lead-in.
    #[test]
    fn noise_reduction_requires_installed_chain() {
        let chain = build_audio_filter_chain(&effects(false, 0.5, &[]));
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
            build_audio_filter_chain(&effects(false, 0.0, &[])),
            Vec::<String>::new()
        );
    }

    #[test]
    fn normalize_adds_loudnorm() {
        let chain = build_audio_filter_chain(&effects(true, 0.0, &[]));
        assert_eq!(chain.len(), 1);
        assert!(chain[0].contains("loudnorm"));
    }

    #[test]
    fn loudnorm_follows_the_other_effects() {
        let chain = build_audio_filter_chain(&effects(true, 0.5, &[(100.0, 3.0)]));
        assert_eq!(chain.last().map(String::as_str), Some(LOUDNORM_STREAMING));
    }

    #[test]
    fn eq_skips_flat_bands() {
        let bands = [(100.0, 3.0), (1000.0, -2.0), (5000.0, 0.05)];
        let chain = build_audio_filter_chain(&effects(false, 0.0, &bands));
        assert_eq!(chain.len(), 2);
        assert!(chain[0].contains("f=100"));
        assert!(chain[1].contains("f=1000"));
    }
}
