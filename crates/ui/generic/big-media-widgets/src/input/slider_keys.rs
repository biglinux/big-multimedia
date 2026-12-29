// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! How far the keyboard moves a slider.

/// What PageUp and PageDown move on a slider from `min` to `max` by `step`: a
/// fifth of the range on the step grid, and no more than GTK's ten steps, which
/// are most of a short range.
#[must_use]
pub fn page_step(min: f64, max: f64, step: f64) -> f64 {
    ((max - min) / step / 5.0).round().clamp(1.0, 10.0) * step
}

#[cfg(test)]
mod tests {
    use super::page_step;

    #[test]
    fn page_keys_move_a_fifth() {
        for (range, page) in [
            ((50.0, 200.0, 10.0), 30.0),
            ((0.0, 6.0, 0.5), 1.0),
            ((0.0, 1.0, 0.5), 0.5),
            ((0.0, 2.0, 0.1), 0.4),
            ((1.0, 5.0, 1.0), 1.0),
            ((-100.0, 100.0, 1.0), 10.0),
        ] {
            let (min, max, step) = range;
            assert_eq!(page_step(min, max, step), page, "{range:?}");
        }
    }
}
