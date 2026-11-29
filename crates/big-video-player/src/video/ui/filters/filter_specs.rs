//! Pure, GTK-free `vf` mapping for the video filters dialog: the single
//! source of truth for each single-parameter filter's mpv string, and the
//! parsing of mpv's `vf` property back into entries. Keeping it here lets the
//! dialog stay a thin widget layer, tested without a running mpv backend.

/// The `vf` label of the color temperature the picture page sets.
pub(crate) const TEMPERATURE_VF_LABEL: &str = "colortemp";

/// Kelvin per step of the picture page's temperature slider, whose 0 is
/// 6500 K (daylight, no change) and whose ends are 3000 K and 10000 K.
const KELVIN_PER_STEP: f64 = 35.0;
const NEUTRAL_KELVIN: f64 = 6500.0;

/// The temperature, in Kelvin, at `position` (-100 warm to 100 cool).
#[must_use]
#[allow(dead_code, reason = "the Picture page's temperature row calls it")]
pub(crate) fn temperature_kelvin(position: f64) -> f64 {
    NEUTRAL_KELVIN + position * KELVIN_PER_STEP
}

/// The slider position of the `colortemp` entry in mpv's `vf`; 0 when off.
#[must_use]
pub(crate) fn temperature_position(vf: &str) -> f64 {
    active_vf_graph(vf, TEMPERATURE_VF_LABEL)
        .and_then(|graph| vf_graph_number(&graph, "temperature"))
        .map_or(0.0, |kelvin| {
            ((kelvin - NEUTRAL_KELVIN) / KELVIN_PER_STEP).clamp(-100.0, 100.0)
        })
}

/// `colortemperature` vf string for a Kelvin temperature.
#[must_use]
#[allow(dead_code, reason = "the Picture page's temperature row calls it")]
pub(crate) fn colortemp_vf(kelvin: f64) -> String {
    format!("colortemperature=temperature={kelvin:.0}")
}

/// How a person names where a slider stands: its lower, middle or upper
/// part, in that slider's own words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Level {
    Low,
    Medium,
    High,
}

/// A slider whose value is said as a [`Level`].
pub(super) struct LevelSlider {
    pub(super) min: f64,
    pub(super) max: f64,
    pub(super) default: f64,
    pub(super) step: f64,
    /// The values the low and the medium level end below.
    pub(super) ends: [f64; 2],
}

impl LevelSlider {
    #[must_use]
    pub(super) fn level(&self, value: f64) -> Level {
        if value < self.ends[0] {
            Level::Low
        } else if value < self.ends[1] {
            Level::Medium
        } else {
            Level::High
        }
    }
}

/// Reduce Grain: `hqdn3d`'s spatial luma strength, 4 being ffmpeg's default.
pub(super) const GRAIN_STRENGTH: LevelSlider = LevelSlider {
    min: 1.0,
    max: 8.0,
    default: 4.0,
    step: 0.5,
    ends: [2.5, 5.5],
};

/// Sharpness, in percent of mpv's `sharpen` at full strength.
pub(super) const SHARPNESS: LevelSlider = LevelSlider {
    min: 10.0,
    max: 100.0,
    default: 50.0,
    step: 5.0,
    ends: [35.0, 70.0],
};

/// Mosaic: the side of a block, in pixels of the video.
pub(super) const BLOCK_SIZE: LevelSlider = LevelSlider {
    min: 4.0,
    max: 64.0,
    default: 16.0,
    step: 2.0,
    ends: [10.0, 32.0],
};

/// Blur: `gblur`'s sigma, in pixels of the video.
pub(super) const BLUR: LevelSlider = LevelSlider {
    min: 1.0,
    max: 20.0,
    default: 5.0,
    step: 0.5,
    ends: [3.0, 9.0],
};

/// Motion trail: how much of the previous frame `lagfun` keeps each frame.
pub(super) const TRAIL: LevelSlider = LevelSlider {
    min: 0.80,
    max: 0.99,
    default: 0.95,
    step: 0.01,
    ends: [0.90, 0.97],
};

/// `hqdn3d` denoise vf string from a single strength value.
#[must_use]
pub(super) fn hqdn3d_vf(strength: f64) -> String {
    format!(
        "hqdn3d=luma_spatial={strength}:chroma_spatial={}:luma_tmp={}",
        strength * 0.75,
        strength * 0.5
    )
}

/// `pixelize` vf string from a block size (rounded to an integer).
#[must_use]
pub(super) fn pixelize_vf(block: f64) -> String {
    let block = block as i32;
    format!("pixelize=width={block}:height={block}")
}

/// mpv's `vf` property split into its entries. A graph comes either as
/// `%N%` followed by N bytes taken as they are, or in balanced brackets that
/// quote everything inside them; a comma inside either belongs to the graph.
pub(crate) fn vf_entries(vf: &str) -> Vec<&str> {
    let bytes = vf.as_bytes();
    let (mut entries, mut start, mut depth, mut i) = (Vec::new(), 0, 0_usize, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'%' if depth == 0 => {
                let digits = bytes[i + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                let close = i + 1 + digits;
                if digits > 0 && bytes.get(close) == Some(&b'%') {
                    let length: usize = vf[i + 1..close].parse().unwrap_or(0);
                    i = (close + 1).saturating_add(length).min(bytes.len());
                    continue;
                }
            }
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                entries.push(&vf[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < vf.len() {
        entries.push(&vf[start..]);
    }
    entries
}

/// The lavfi graph of the `@label` entry of mpv's `vf` property, which mpv
/// lists as `@label:lavfi=graph=%N%<graph>`; `None` when no such entry is on.
#[must_use]
pub(super) fn active_vf_graph(vf: &str, label: &str) -> Option<String> {
    let prefix = format!("@{label}:");
    let entry = vf_entries(vf)
        .into_iter()
        .find_map(|entry| entry.strip_prefix(&prefix))?;
    let graph = entry.strip_prefix("lavfi=").unwrap_or(entry);
    let graph = graph.strip_prefix("graph=").unwrap_or(graph);
    if let Some(rest) = graph.strip_prefix('%')
        && let Some((length, rest)) = rest.split_once('%')
        && let Ok(length) = length.parse::<usize>()
    {
        return rest.get(..length).map(str::to_owned);
    }
    if let Some(inner) = graph.strip_prefix('[') {
        return Some(inner.strip_suffix(']').unwrap_or(inner).to_owned());
    }
    Some(graph.to_owned())
}

/// The value of `key` in a single-filter graph such as `cas=strength=0.50`.
#[must_use]
pub(super) fn vf_graph_param(graph: &str, key: &str) -> Option<String> {
    let (_, options) = graph.split_once('=')?;
    options.split(':').find_map(|option| {
        let (name, value) = option.split_once('=')?;
        (name == key).then(|| value.to_owned())
    })
}

/// [`vf_graph_param`] as a number.
#[must_use]
pub(super) fn vf_graph_number(graph: &str, key: &str) -> Option<f64> {
    vf_graph_param(graph, key)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const VF: &str = "@cas:lavfi=graph=%17%cas=strength=0.50,\
@colorize:lavfi=graph=%55%colorize=hue=120:saturation=0.80:lightness=0.5:mix=0.30,\
@curves_preset:lavfi=graph=%21%curves=preset=vintage";

    #[test]
    fn active_filters_read_back_from_mpv() {
        let cas = active_vf_graph(VF, "cas").unwrap();
        assert_eq!(cas, "cas=strength=0.50");
        assert_eq!(vf_graph_number(&cas, "strength"), Some(0.5));
        let colorize = active_vf_graph(VF, "colorize").unwrap();
        assert_eq!(vf_graph_number(&colorize, "hue"), Some(120.0));
        assert_eq!(vf_graph_number(&colorize, "mix"), Some(0.3));
        let curves = active_vf_graph(VF, "curves_preset").unwrap();
        assert_eq!(
            vf_graph_param(&curves, "preset").as_deref(),
            Some("vintage")
        );
    }

    #[test]
    fn a_label_matches_only_its_own_entry() {
        // "cas" is in "@cascade" and in the graphs: neither is the CAS filter.
        let vf = "@cascade:lavfi=graph=%6%null=1,@x:lavfi=graph=%13%cas=strength=1";
        assert_eq!(active_vf_graph(vf, "cas"), None);
        assert_eq!(active_vf_graph("", "cas"), None);
    }

    #[test]
    fn graph_keeps_its_inner_commas() {
        let vf = "@a:lavfi=graph=%11%x=1,y=2:z=3,@b:lavfi=[b=k=7]";
        assert_eq!(active_vf_graph(vf, "a").as_deref(), Some("x=1,y=2:z=3"));
        assert_eq!(active_vf_graph(vf, "b").as_deref(), Some("b=k=7"));
    }

    /// xorshift64, so every run walks the same inputs.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, bound: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % bound as u64) as usize
        }
    }

    const GRAPH_CHARS: [char; 14] = [
        'a', 'z', '0', '9', '=', ':', ',', '%', ';', ' ', 'é', '日', '🎬', '\'',
    ];

    /// A graph whose brackets balance, which mpv's `[...]` quoting requires.
    fn balanced_graph(rng: &mut Rng, depth: usize) -> String {
        let mut graph = String::new();
        for _ in 0..rng.below(8) {
            if depth < 3 && rng.below(5) == 0 {
                graph.push('[');
                graph.push_str(&balanced_graph(rng, depth + 1));
                graph.push(']');
            } else {
                graph.push(GRAPH_CHARS[rng.below(GRAPH_CHARS.len())]);
            }
        }
        graph
    }

    /// A graph with lone brackets too, which only `%N%` quoting can carry.
    fn any_graph(rng: &mut Rng) -> String {
        let mut graph = balanced_graph(rng, 0);
        for _ in 0..rng.below(3) {
            let at = graph
                .char_indices()
                .map(|(index, _)| index)
                .nth(rng.below(graph.chars().count() + 1))
                .unwrap_or(graph.len());
            graph.insert(at, if rng.below(2) == 0 { '[' } else { ']' });
        }
        graph
    }

    /// The two quotings mpv's option parser documents for a value holding
    /// commas: `%N%` with N in bytes, and balanced brackets.
    #[test]
    fn quoted_graphs_read_back_unchanged() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for _ in 0..2000 {
            let mut pairs = Vec::new();
            let mut entries = Vec::new();
            for index in 0..=rng.below(4) {
                let label =
                    ["cas", "cascade", "a-b", "x_1"][rng.below(4)].to_owned() + &index.to_string();
                let graph = if rng.below(2) == 0 {
                    let graph = any_graph(&mut rng);
                    entries.push(format!("@{label}:lavfi=graph=%{}%{graph}", graph.len()));
                    graph
                } else {
                    let graph = balanced_graph(&mut rng, 0);
                    entries.push(format!("@{label}:lavfi=[{graph}]"));
                    graph
                };
                pairs.push((label, graph));
            }
            let vf = entries.join(",");
            for (label, graph) in &pairs {
                assert_eq!(
                    active_vf_graph(&vf, label).as_deref(),
                    Some(graph.as_str()),
                    "label {label} in {vf:?}"
                );
            }
        }
    }

    #[test]
    fn vf_entries_take_any_string() {
        let hostile = [
            "%18446744073709551615%",
            "%18446744073709551615%,x",
            "%99999999999999999999999%",
            "[[[,%3%é,]]]]],",
            "%2%日",
            "%",
            "%%",
            ",,",
        ];
        for vf in hostile {
            vf_entries(vf);
        }
        let alphabet = ['%', '1', '8', '[', ']', ',', 'é', '日', '@', ':'];
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        for _ in 0..20_000 {
            let vf: String = (0..rng.below(24))
                .map(|_| alphabet[rng.below(alphabet.len())])
                .collect();
            for entry in vf_entries(&vf) {
                assert!(vf.contains(entry));
            }
        }
    }

    #[test]
    fn temperature_reads_back_its_position() {
        for position in [-100.0, -40.0, 25.0, 100.0] {
            let vf = format!(
                "@colortemp:lavfi=[{}]",
                colortemp_vf(temperature_kelvin(position))
            );
            assert!((temperature_position(&vf) - position).abs() < 1e-9, "{vf}");
        }
        assert!((temperature_kelvin(-100.0) - 3000.0).abs() < 1e-9);
        assert!((temperature_kelvin(100.0) - 10000.0).abs() < 1e-9);
        assert!(temperature_position("").abs() < 1e-9);
    }

    #[test]
    fn colortemp_rounds_kelvin() {
        assert_eq!(colortemp_vf(6500.4), "colortemperature=temperature=6500");
    }

    #[test]
    fn level_sliders_open_at_medium() {
        for slider in [GRAIN_STRENGTH, SHARPNESS, BLOCK_SIZE, BLUR, TRAIL] {
            assert_eq!(slider.level(slider.default), Level::Medium);
            assert_eq!(slider.level(slider.min), Level::Low);
            assert_eq!(slider.level(slider.max), Level::High);
        }
    }

    #[test]
    fn level_changes_at_its_ends() {
        let slider = GRAIN_STRENGTH;
        assert_eq!(slider.level(2.0), Level::Low);
        assert_eq!(slider.level(2.5), Level::Medium);
        assert_eq!(slider.level(5.0), Level::Medium);
        assert_eq!(slider.level(5.5), Level::High);
    }

    #[test]
    fn hqdn3d_derives_secondary_strengths() {
        assert_eq!(
            hqdn3d_vf(4.0),
            "hqdn3d=luma_spatial=4:chroma_spatial=3:luma_tmp=2"
        );
    }

    #[test]
    fn pixelize_truncates_block_size() {
        assert_eq!(pixelize_vf(16.9), "pixelize=width=16:height=16");
    }
}
