//! Subtitle properties: appearance, colors, delay, language, SDH, secondary subs,
//! closed captions, image subs, border/scaling.

use super::MpvBackend;
use std::sync::atomic::Ordering;

impl MpvBackend {
    /// The second subtitle track's id, -1 for none.
    pub fn secondary_subtitle_track(&self) -> i64 {
        self.with_mpv(|m| m.get_property::<i64>("secondary-sid").unwrap_or(-1))
    }

    /// Show track `id`; a negative id shows no subtitle, since mpv refuses a
    /// negative track id. mpv shows a track once: the one already shown second
    /// trades places with the main one.
    pub fn set_subtitle_track(&self, id: i64) {
        let main = self.subtitle_track();
        if id >= 0 && id == self.secondary_subtitle_track() && id != main {
            self.with_mpv(|m| {
                m.set_property_logged("secondary-sid", false);
                m.set_property_logged("sid", id);
                if main >= 0 {
                    m.set_property_logged("secondary-sid", main);
                }
            });
            return;
        }
        self.with_mpv(|m| {
            if id < 0 {
                m.set_property_logged("sid", false);
            } else {
                m.set_property_logged("sid", id);
            }
        });
    }

    /// Load an external subtitle file as a new track, and show it; `false`
    /// when mpv cannot read it as a subtitle.
    #[must_use]
    pub fn add_subtitle_file(&self, path: &str) -> bool {
        let added = self.with_mpv(|m| m.command("sub-add", &[path, "select"]).is_ok());
        // The subtitle menu lists the new track only when told.
        if added {
            self.republish_tracks();
        }
        added
    }

    /// Largest subtitle delay, earlier or later, in seconds.
    pub const SUB_DELAY_LIMIT_SECONDS: f64 = 10.0;

    /// Seconds the subtitles show after the speech; negative is earlier.
    pub fn sub_delay(&self) -> f64 {
        self.get_property_f64("sub-delay")
    }

    /// Held within ±[`Self::SUB_DELAY_LIMIT_SECONDS`].
    pub fn set_sub_delay(&self, delay: f64) {
        let delay = delay.clamp(
            -Self::SUB_DELAY_LIMIT_SECONDS,
            Self::SUB_DELAY_LIMIT_SECONDS,
        );
        self.with_mpv(|m| {
            m.set_property_logged("sub-delay", delay);
        });
    }

    /// Shift the subtitle delay so the line `skip` lines away shows now:
    /// 1 for the next line, -1 for the previous one. False when mpv has read
    /// no such line; nothing changes then.
    pub fn sub_step(&self, skip: i64) -> bool {
        let before = self.sub_delay();
        self.with_mpv(|m| m.command("sub-step", &[&skip.to_string()]).is_ok())
            && (self.sub_delay() - before).abs() > f64::EPSILON
    }

    /// Draw the selected primary and secondary subtitles, or keep them off
    /// the picture while their style is previewed elsewhere.
    pub fn set_sub_visibility(&self, visible: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-visibility", visible);
            m.set_property_logged("secondary-sub-visibility", visible);
        });
    }

    pub fn set_sub_font_size(&self, size: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-font-size", size);
        });
    }

    /// Empty is the default font, mpv's own `sans-serif`.
    pub fn set_sub_font(&self, font: &str) {
        let font = if font.is_empty() { "sans-serif" } else { font };
        self.with_mpv(|m| {
            m.set_property_logged("sub-font", font.to_string());
        });
    }

    pub fn set_sub_bold(&self, bold: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-bold", bold);
        });
    }

    pub fn set_sub_color(&self, color: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-color", color.to_string());
        });
    }

    pub fn set_sub_border_color(&self, color: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-border-color", color.to_string());
        });
    }

    pub fn set_sub_shadow_color(&self, color: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-shadow-color", color.to_string());
        });
    }

    pub fn set_sub_border_size(&self, size: f64) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-border-size", size);
        });
    }

    pub fn set_sub_shadow_offset(&self, offset: f64) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-shadow-offset", offset);
        });
    }

    /// The person's own distance from the bottom; [`Self::set_chrome_clearance`]
    /// adds to it.
    pub fn set_sub_margin_y(&self, val: i64) {
        self.sub_margin_base.store(val, Ordering::Relaxed);
        self.apply_sub_margin_y();
    }

    /// Keep text subtitles clear of bars drawn over the video, in scaled
    /// pixels: the subtitles `bottom` above the person's margin, and the
    /// second subtitle, drawn at the top, `top` below the top edge. Zeros put
    /// them back.
    pub fn set_chrome_clearance(&self, bottom: i64, top: i64) {
        self.sub_margin_lift.store(bottom, Ordering::Relaxed);
        self.secondary_sub_clearance.store(top, Ordering::Relaxed);
        self.apply_sub_margin_y();
    }

    fn apply_sub_margin_y(&self) {
        let margin = self
            .sub_margin_base
            .load(Ordering::Relaxed)
            .saturating_add(self.sub_margin_lift.load(Ordering::Relaxed));
        let clearance = self.secondary_sub_clearance.load(Ordering::Relaxed);
        self.with_mpv(|m| {
            m.set_property_logged("sub-margin-y", margin);
            let font = m.get_property::<f64>("sub-font-size").unwrap_or(0.0)
                * m.get_property::<f64>("sub-scale").unwrap_or(1.0);
            m.set_property_logged(
                "secondary-sub-pos",
                secondary_sub_pos(clearance, margin, font),
            );
        });
    }

    pub fn set_preferred_sub_lang(&self, lang: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("slang", lang.to_string());
        });
    }

    pub fn set_sub_auto(&self, mode: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-auto", mode.to_string());
        });
    }

    pub fn set_sub_border_style(&self, style: &str) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-border-style", style.to_string());
        });
    }

    pub fn set_sub_scale_with_window(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-scale-with-window", enable);
        });
    }

    pub fn set_sub_ass_scale_with_window(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-ass-scale-with-window", enable);
        });
    }

    pub fn set_sub_filter_sdh(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-filter-sdh", enable);
        });
    }

    pub fn set_sub_filter_sdh_harder(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-filter-sdh-harder", enable);
        });
    }

    pub fn set_sub_gauss(&self, blur: f64) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-gauss", blur);
        });
    }

    pub fn set_sub_gray(&self, enable: bool) {
        self.with_mpv(|m| {
            m.set_property_logged("sub-gray", enable);
        });
    }

    pub fn set_secondary_sid(&self, id: i64) {
        self.with_mpv(|m| {
            m.set_property_logged("secondary-sid", id);
        });
    }

    /// Whether a secondary subtitle track is showing.
    pub fn has_secondary_sub(&self) -> bool {
        self.with_mpv(|m| {
            m.get_property::<i64>("secondary-sid")
                .is_ok_and(|id| id > 0)
        })
    }

    pub fn disable_secondary_sub(&self) {
        self.with_mpv(|m| {
            m.set_property_logged("secondary-sid", false);
        });
    }
}

/// Height of one line of subtitle text, outline included, per unit of font size.
const SUBTITLE_LINE_HEIGHT: f64 = 1.3;

/// mpv's `secondary-sub-pos` that puts a one-line second subtitle `clearance`
/// scaled pixels below the top, with `margin` the bottom margin and `font` the
/// font size. libass ends the line `pos` percent of the way from the top down
/// to the bottom margin, in a picture 720 scaled pixels tall.
fn secondary_sub_pos(clearance: i64, margin: i64, font: f64) -> f64 {
    if clearance <= 0 {
        return 0.0;
    }
    let room = (720 - margin).max(1) as f64;
    (100.0 * (clearance as f64 + font * SUBTITLE_LINE_HEIGHT) / room).clamp(0.0, 150.0)
}

#[cfg(test)]
mod tests {
    use super::secondary_sub_pos;

    #[test]
    fn second_subtitle_clears_header() {
        assert_eq!(secondary_sub_pos(0, 34, 38.0), 0.0);
        // (46 + 38 × 1.3) / (720 - 34) of the way down: 13.9 %.
        assert!((secondary_sub_pos(46, 34, 38.0) - 13.907).abs() < 0.01);
        assert_eq!(secondary_sub_pos(2000, 34, 38.0), 150.0);
    }
}
