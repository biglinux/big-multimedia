//! Public `VideoBackend` enum and detection logic.

use gtk::gdk;
use log::info;

use super::OffloadRenderer;

/// Truthy draws video through a GL area instead of graphics offload.
const DISABLE_GRAPHICS_OFFLOAD: &str = "BIG_MEDIA_DISABLE_GRAPHICS_OFFLOAD";

/// Test switch: truthy asks for graphics offload even where it is refused,
/// to measure the refusal.
pub(super) const FORCE_GRAPHICS_OFFLOAD: &str = "BIG_MEDIA_FORCE_GRAPHICS_OFFLOAD";

pub enum VideoBackend {
    /// GdkDmabufTexture/GdkGLTexture + GraphicsOffload (Wayland subsurface when available).
    Offload(Box<OffloadRenderer>),
    /// GtkGLArea fallback.
    GlArea,
    /// Memory mpv draws on, where the processor would do OpenGL's work: a frame
    /// costs it a third of what it costs through a GL area.
    Software,
}

impl VideoBackend {
    /// Offload where the card allows it, else a GL area; memory where no card
    /// draws.
    pub fn detect(display: &gdk::Display) -> Self {
        let forced = std::env::var(FORCE_GRAPHICS_OFFLOAD).is_ok_and(|v| truthy(&v));
        let disabled = std::env::var(DISABLE_GRAPHICS_OFFLOAD).is_ok_and(|v| truthy(&v));
        let card_draws = crate::graphics_card::draws();
        if !offload_requested(forced, disabled, card_draws) {
            if disabled {
                info!("Using GLArea video backend: {DISABLE_GRAPHICS_OFFLOAD} is set");
                return Self::GlArea;
            }
            info!("Using software video backend: no graphics card draws");
            return Self::Software;
        }

        let renderer = match OffloadRenderer::try_new(display, forced) {
            Ok(renderer) => renderer,
            Err(instead) => return instead,
        };
        let mode = if renderer.has_egl_dmabuf() {
            "DMA-BUF + GraphicsOffload"
        } else {
            "GdkGLTexture + GraphicsOffload"
        };
        info!("Using offload video backend ({mode})");
        Self::Offload(Box::new(renderer))
    }

    pub fn is_offload(&self) -> bool {
        matches!(self, Self::Offload(_))
    }
}

/// Whether the environment lets the player try offload before it knows the GL
/// driver: unless opted out or where no card draws, both of which `forced`
/// overrides.
fn offload_requested(forced: bool, disabled: bool, card_draws: bool) -> bool {
    forced || (card_draws && !disabled)
}

/// `1`, `true`, `yes` or `on`, in any case and surrounded by spaces.
fn truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn force_overrides_environment_refusals() {
        for (forced, disabled, card_draws, requested) in [
            (false, false, true, true),
            (false, true, true, false),
            (false, false, false, false),
            (false, true, false, false),
            (true, false, true, true),
            (true, true, true, true),
            (true, false, false, true),
            (true, true, false, true),
        ] {
            assert_eq!(
                super::offload_requested(forced, disabled, card_draws),
                requested,
                "forced {forced}, opted out {disabled}, card draws {card_draws}"
            );
        }
    }
}
