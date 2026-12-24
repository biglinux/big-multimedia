// SPDX-License-Identifier: MIT

//! Canonical 10-band equalizer layout: the number of bands, their center
//! frequencies and the labels rendered under each slider, and the gains that
//! make ten filters in a row follow the curve a person draws.
//!
//! Saved band gains are stored per band index, so reordering or resizing
//! these constants is a breaking change to user data.

/// Number of bands in the canonical equalizer.
pub const EQ_BAND_COUNT: usize = 10;

/// Canonical 10-band EQ center frequencies as `f64`.
///
/// Provided so DSP code that already works in double precision does not
/// need to convert each time.
pub const EQ_BAND_FREQUENCIES_F64: [f64; EQ_BAND_COUNT] = [
    31.0, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// Short labels rendered under each equalizer slider in the UI.
pub const EQ_BAND_LABELS: [&str; EQ_BAND_COUNT] = [
    "31", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
];

/// Rates the filters commonly run at. The top band sits close to their limit,
/// so its response differs a little between them.
const SAMPLE_RATES: [f64; 2] = [48_000.0, 44_100.0];

/// Level change in dB at `frequency` of FFmpeg's `equalizer` filter, one octave
/// wide around `center`: the peaking filter of the Audio EQ Cookbook.
fn band_response(center: f64, gain: f64, frequency: f64, rate: f64) -> f64 {
    let amplitude = 10_f64.powf(gain / 40.0);
    let turn = std::f64::consts::TAU * center / rate;
    let alpha = turn.sin() * (std::f64::consts::LN_2 / 2.0 * turn / turn.sin()).sinh();
    // |b0 + b1 z^-1 + b2 z^-2|^2 with b0 and b2 = 1 ± width, b1 = -2 cos(turn).
    let (sin, cos) = (std::f64::consts::TAU * frequency / rate).sin_cos();
    let power = |width: f64| (2.0 * (cos - turn.cos())).powi(2) + (2.0 * width * sin).powi(2);
    10.0 * (power(alpha * amplitude) / power(alpha / amplitude)).log10()
}

/// Level change in dB at `frequency` of one filter per band in a row.
fn response(gains: &[f64; EQ_BAND_COUNT], frequency: f64, rate: f64) -> f64 {
    EQ_BAND_FREQUENCIES_F64
        .iter()
        .zip(gains)
        .map(|(&center, &gain)| band_response(center, gain, frequency, rate))
        .sum()
}

/// The gain of each band's filter that makes all of them in a row pass through
/// `points`, the level in dB wanted at each center frequency. A filter also
/// moves its neighbors' bands, so the points used as gains would add up.
#[must_use]
pub fn filter_gains(points: &[f64; EQ_BAND_COUNT]) -> [f64; EQ_BAND_COUNT] {
    const ROUNDS: usize = 4;
    /// A flat filter still needs a share: what a small gain spreads.
    const SMALL: f64 = 1e-3;
    if points.iter().all(|&point| point == 0.0) {
        return *points;
    }
    let mut gains = *points;
    for _ in 0..ROUNDS {
        let shares = EQ_BAND_FREQUENCIES_F64.map(|frequency| {
            std::array::from_fn(|band| {
                let gain = if gains[band].abs() < SMALL {
                    SMALL
                } else {
                    gains[band]
                };
                band_response(
                    EQ_BAND_FREQUENCIES_F64[band],
                    gain,
                    frequency,
                    SAMPLE_RATES[0],
                ) / gain
            })
        });
        let missing = std::array::from_fn(|band| {
            points[band] - response(&gains, EQ_BAND_FREQUENCIES_F64[band], SAMPLE_RATES[0])
        });
        for (gain, step) in gains.iter_mut().zip(solved(shares, missing)) {
            *gain += step;
        }
    }
    gains
}

/// Gaussian elimination. Each filter acts most on its own band, so the
/// diagonal leads and no row needs swapping.
fn solved(
    mut rows: [[f64; EQ_BAND_COUNT]; EQ_BAND_COUNT],
    mut values: [f64; EQ_BAND_COUNT],
) -> [f64; EQ_BAND_COUNT] {
    for pivot in 0..EQ_BAND_COUNT {
        let pivot_row = rows[pivot];
        for row in pivot + 1..EQ_BAND_COUNT {
            let factor = rows[row][pivot] / pivot_row[pivot];
            for (cell, above) in rows[row].iter_mut().zip(pivot_row) {
                *cell -= factor * above;
            }
            values[row] -= factor * values[pivot];
        }
    }
    for row in (0..EQ_BAND_COUNT).rev() {
        let known: f64 = (row + 1..EQ_BAND_COUNT)
            .map(|band| rows[row][band] * values[band])
            .sum();
        values[row] = (values[row] - known) / rows[row][row];
    }
    values
}

/// The highest level change in dB that filters with these `gains` in a row
/// make between 20 Hz and 20 kHz; 0 when they boost nothing.
#[must_use]
pub fn highest_boost(gains: &[f64; EQ_BAND_COUNT]) -> f64 {
    /// Twelve steps an octave: the peaks are an octave wide.
    const STEPS: i32 = 120;
    SAMPLE_RATES
        .iter()
        .flat_map(|&rate| {
            (0..STEPS)
                .map(move |step| response(gains, 20.0 * 2_f64.powf(f64::from(step) / 12.0), rate))
        })
        .fold(0.0, f64::max)
}

/// FFmpeg filters that make a sound follow `points`, the level in dB wanted at
/// each center frequency. None for a flat curve.
#[must_use]
pub fn lavfi_filters(points: &[f64; EQ_BAND_COUNT]) -> Vec<String> {
    /// In dB. Nobody hears less.
    const LEAST: f64 = 0.1;
    let gains = filter_gains(points);
    let mut filters = Vec::new();
    if gains.iter().any(|gain| gain.abs() > LEAST) {
        // In 16-bit sound each band would round its result again.
        filters.push("aformat=sample_fmts=fltp".to_string());
    }
    let boost = highest_boost(&gains);
    if boost > LEAST {
        // Loud music has no room for a boost: it would go past full scale.
        filters.push(format!("volume=-{boost:.2}dB"));
    }
    for (frequency, gain) in EQ_BAND_FREQUENCIES_F64.into_iter().zip(gains) {
        if gain.abs() > LEAST {
            filters.push(format!("equalizer=f={frequency}:t=o:w=1.0:g={gain:.2}"));
        }
    }
    filters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_pass_through_the_points() {
        let zigzag = std::array::from_fn(|band| if band % 2 == 0 { 12.0 } else { -12.0 });
        let one = std::array::from_fn(|band| if band == 4 { 12.0 } else { 0.0 });
        let bass = [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        for points in [zigzag, one, bass, [12.0; 10], [-12.0; 10], [0.0; 10]] {
            let gains = filter_gains(&points);
            for (point, frequency) in points.iter().zip(EQ_BAND_FREQUENCIES_F64) {
                let level = response(&gains, frequency, 48_000.0);
                assert!((level - point).abs() < 0.05, "{level} for {point}");
            }
            let highest = points.iter().copied().fold(0.0, f64::max);
            let boost = highest_boost(&gains);
            assert!((highest - 0.05..highest + 1.0).contains(&boost), "{boost}");
        }
    }
}
