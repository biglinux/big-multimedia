//! The video player's colors and the look of its bars: makes the style sheet
//! from the `ui-*` settings. [`Appearance`] keeps it on the display, and a new
//! one takes the place of the last.

use adw::prelude::*;
use big_gtk_kit::floating::{self, EDGE_PX};
use big_media_widgets::theme::CssSlot;
use gtk::glib;

use big_media_data::settings::{Settings, keys};

/// The style classes of a button in the bars. `flat` keeps a desktop theme's
/// relief off it.
pub(in crate::video) const OSD_BUTTON: &[&str] = &["osd-btn", "flat"];

/// Have the window of `root` look as the stylesheet of the program says.
pub(in crate::video) fn load_style(root: &impl IsA<gtk::Widget>) {
    let provider = big_gtk_kit::css::provider();
    provider.load_from_resource(&format!(
        "{}/style.css",
        big_media_data::config::video::RESOURCE_PREFIX
    ));
    big_gtk_kit::css::add_provider_for_widget_lifetime(
        root,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// Height in pixels of the fade beyond each bar in the video's colors.
const GRADIENT_FADE_PX: i32 = 80;

/// Height in pixels of the fade the controls bar has above it.
pub(in crate::video) fn fade_height(settings: &Settings) -> i32 {
    let has_fade = !is_floating(settings)
        && settings.get_string(keys::UI_COLOR_SOURCE)
            == big_media_widgets::theme::COLOR_SOURCE_GRADIENT;
    if has_fade { GRADIENT_FADE_PX } else { 0 }
}

pub(in crate::video) fn is_floating(settings: &Settings) -> bool {
    settings.get_string(keys::UI_LOOK) == "floating"
}

/// Black at `opacity` fading to nothing `direction`-wards along an eased
/// curve: a straight fade leaves a line where it starts over the picture.
fn eased_fade(direction: &str, opacity: f64) -> String {
    // (position %, share of `opacity`), an ease-out curve sampled.
    const STOPS: [(f64, f64); 13] = [
        (0.0, 1.0),
        (19.0, 0.738),
        (34.0, 0.541),
        (47.0, 0.382),
        (56.5, 0.278),
        (65.0, 0.194),
        (73.0, 0.126),
        (80.2, 0.075),
        (86.1, 0.042),
        (91.0, 0.021),
        (95.2, 0.008),
        (98.2, 0.002),
        (100.0, 0.0),
    ];
    let stops: Vec<String> = STOPS
        .iter()
        .map(|(at, share)| format!("rgba(0,0,0,{:.3}) {at}%", opacity * share))
        .collect();
    format!("linear-gradient({direction}, {})", stops.join(", "))
}

/// All `ui-*` settings the OSD CSS reads, snapshotted once per apply.
struct OsdCssConfig {
    is_floating: bool,
    fade: i32,
    color_source: String,
    bg_opacity: f64,
    menu_opacity: f64,
    ctrl_radius: i32,
    margin_bottom: i32,
    margin_side: i32,
    pad_top: i32,
    pad_bottom: i32,
    pad_left: i32,
    pad_right: i32,
    btn_custom: bool,
    btn_size: i32,
    btn_radius: i32,
    win_radius_custom: bool,
    win_radius: i32,
    win_btn_custom: bool,
    osd_shadow: bool,
}

/// The opacity from which a solid bar hides the picture enough for its icons
/// to read without an outline, which has the bar's own color.
const PLAIN_ICONS_OPACITY: f64 = 0.7;

/// The largest control bar button, in pixels, whose bar fits a 640 px window.
const NARROW_BUTTON_SIZE: i32 = 44;

impl OsdCssConfig {
    fn from_settings(settings: &Settings) -> Self {
        Self {
            is_floating: is_floating(settings),
            fade: fade_height(settings),
            color_source: settings.get_string(keys::UI_COLOR_SOURCE),
            bg_opacity: settings.get_double(keys::UI_BG_OPACITY),
            menu_opacity: settings.get_double(keys::UI_MENU_OPACITY),
            ctrl_radius: settings.get_int(keys::UI_CONTROLS_RADIUS),
            margin_bottom: settings.get_int(keys::UI_CONTROLS_MARGIN_BOTTOM),
            margin_side: settings.get_int(keys::UI_CONTROLS_MARGIN_SIDE),
            pad_top: settings.get_int(keys::UI_CONTROLS_PADDING_TOP),
            pad_bottom: settings.get_int(keys::UI_CONTROLS_PADDING_BOTTOM),
            pad_left: settings.get_int(keys::UI_CONTROLS_PADDING_LEFT),
            pad_right: settings.get_int(keys::UI_CONTROLS_PADDING_RIGHT),
            btn_custom: settings.get_bool(keys::UI_BUTTON_CUSTOM),
            btn_size: settings.get_int(keys::UI_BUTTON_SIZE),
            btn_radius: settings.get_int(keys::UI_BUTTON_RADIUS),
            win_radius_custom: settings.get_bool(keys::UI_WINDOW_RADIUS_CUSTOM),
            win_radius: settings.get_int(keys::UI_WINDOW_RADIUS),
            win_btn_custom: settings.get_bool(keys::UI_WINDOW_BUTTON_CUSTOM_SIZE),
            osd_shadow: settings.get_bool(keys::UI_OSD_SHADOW),
        }
    }

    // Following the system, `player_icon_color` is `window_fg_color`.
    fn css_color_foundation(&self, settings: &Settings) -> String {
        big_media_runtime::theming::build_palette_css(
            settings,
            &self.color_source,
            keys::UI_BG_COLOR,
            keys::UI_FONT_COLOR,
            keys::UI_ICON_COLOR,
            keys::UI_DIALOG_COLOR,
        )
        .unwrap_or_else(|| "@define-color player_icon_color @window_fg_color;\n".to_string())
    }

    fn css_widget_styles(&self) -> String {
        format!(
            r"
.osd-btn {{
  background: transparent;
  color: @player_icon_color;
}}
button.osd-btn:hover {{
  background: alpha(@window_fg_color, 0.12);
  color: @player_icon_color;
}}
button.osd-btn:active, button.osd-btn:checked {{
  background: alpha(@window_fg_color, 0.20);
  color: @player_icon_color;
}}
.time-label, .osd-value-label {{
  color: @window_fg_color;
}}
.osd-controls button.osd-btn,
.osd-controls button.osd-btn:hover,
.osd-controls button.osd-btn:active,
.osd-controls button.osd-btn:checked {{
  background: none;
}}
.osd-controls .osd-btn > buttonface > image {{
  background-color: alpha(currentColor, 0.14);
}}
.osd-controls .osd-btn-skip > buttonface > image {{
  background-color: transparent;
}}
.osd-controls .osd-btn:hover > buttonface > image {{
  background-color: alpha(currentColor, 0.24);
}}
.osd-controls .osd-btn:active > buttonface > image,
.osd-controls .osd-btn:checked > buttonface > image {{
  background-color: alpha(currentColor, 0.34);
}}
.osd-controls:not(.classic-bar) .osd-btn-play > buttonface > image {{
  background-color: @player_icon_color;
  color: @window_bg_color;
  -gtk-icon-shadow: none;
}}
.osd-controls:not(.classic-bar) .osd-btn-play:hover > buttonface > image {{
  background-color: mix(@player_icon_color, @window_bg_color, 0.12);
}}
.osd-controls:not(.classic-bar) .osd-btn-play:active > buttonface > image {{
  background-color: mix(@player_icon_color, @window_bg_color, 0.24);
}}
/* The classic bar: plain icons of one size, shaded only under the pointer. */
.classic-bar .osd-btn > buttonface > image {{
  background-color: transparent;
}}
.classic-bar .osd-btn:hover > buttonface > image {{
  background-color: alpha(currentColor, 0.12);
}}
.classic-bar .osd-btn:active > buttonface > image,
.classic-bar .osd-btn:checked > buttonface > image {{
  background-color: alpha(currentColor, 0.20);
}}
/* A speed or a voice other than the file's own colors the disc alone. */
.changed > .osd-btn > buttonface > image,
.voice-on > .osd-btn > buttonface > image,
.osd-controls .changed > .osd-btn > buttonface > image,
.osd-controls .voice-on > .osd-btn > buttonface > image {{
  background-color: @accent_bg_color;
  color: @accent_fg_color;
  -gtk-icon-shadow: none;
}}
@media (prefers-contrast: more) {{
  .osd-controls .osd-btn > buttonface > image {{
    box-shadow: inset 0 0 0 1px currentColor;
  }}
}}
.osd-header headerbar button.osd-btn {{
  min-width: 24px;
  min-height: 24px;
  padding: 4px;
  -gtk-icon-size: 16px;
}}
.osd-header headerbar button.osd-btn.named {{
  padding: 4px 8px;
}}
.osd-header headerbar button.osd-btn.keep-above:checked {{
  background: @accent_bg_color;
  color: @accent_fg_color;
}}
.osd-header headerbar button.osd-btn.keep-above:checked image,
.osd-header headerbar button.osd-btn.keep-above:checked label {{
  -gtk-icon-shadow: none;
  text-shadow: none;
}}
/* On the dark card the theme's own mark of the open tab barely shows. */
.settings-panel toggle-group > toggle:checked {{
  background: alpha(@window_fg_color, 0.18);
}}
/* The header is drawn over the video in the player's colors. Desktop themes
 * restyle headerbar through libadwaita's variables (BigStyle maps them to the
 * KDE title bar, dark text on dark video) and give :backdrop a light plate, so
 * the header names its own in every focus state. */
.osd-header headerbar,
.osd-header headerbar:backdrop {{
  --headerbar-fg-color: @player_icon_color;
  --headerbar-bg-color: transparent;
  --headerbar-backdrop-color: transparent;
  color: @player_icon_color;
}}
.osd-header headerbar windowcontrols,
.osd-header windowcontrols {{
  background: transparent;
  color: @player_icon_color;
}}
windowcontrols button image {{
  color: @player_icon_color;
}}
popover > contents {{
  background: alpha(@popover_bg_color, {menu_op:.2});
}}
.settings-panel {{
  background: alpha(@window_bg_color, {menu_op:.2});
}}
popover > arrow {{
  background: alpha(@popover_bg_color, {menu_op:.2});
}}
button.adjustment-reset {{
  background: alpha(@window_fg_color, 0.10);
  border-radius: 999px;
  min-height: 30px;
  padding: 0 14px;
  font-weight: bold;
}}
.osd-header headerbar button.header-pill,
.osd-header headerbar menubutton.header-pill > button {{
  background: @accent_bg_color;
  color: @accent_fg_color;
  border-radius: 999px;
  min-height: 22px;
  padding: 0 10px;
  margin: 0 4px;
}}
.osd-header headerbar button.header-pill:hover,
.osd-header headerbar menubutton.header-pill > button:hover {{
  background: @accent_bg_color;
}}
",
            menu_op = self.menu_opacity,
        )
    }

    /// The two bars across the window, in the shape the person gave them.
    fn css_full_bars(&self) -> String {
        format!(
            r"
.osd-controls {{
  background: alpha(@window_bg_color, {bg_op:.2});
  border-radius: {cr}px;
  margin-bottom: {mb}px;
  margin-left: {ms}px;
  margin-right: {ms}px;
  padding-top: {pt}px;
  padding-bottom: {pb}px;
  padding-left: {pl}px;
  padding-right: {pr}px;
}}
.osd-controls buttonrow {{
  margin-bottom: 6px;
}}
.osd-header {{
  background: alpha(@headerbar_bg_color, {bg_op:.2});
}}
",
            bg_op = self.bg_opacity,
            cr = self.ctrl_radius,
            mb = self.margin_bottom,
            ms = self.margin_side,
            pt = self.pad_top,
            pb = self.pad_bottom,
            pl = self.pad_left,
            pr = self.pad_right,
        )
    }

    /// What the video player adds to the kit's floating material.
    fn css_floating(&self) -> String {
        format!(
            r"
/* Around the picture while the controls keep clear of it. */
.big-video-player box.background:not(.idle-bg) {{
  background: black;
}}
.osd-controls,
.osd-header headerbar {{
  --big-float-opacity: {opacity:.0}%;
}}
.osd-controls {{
  margin: 0 {EDGE_PX}px {EDGE_PX}px {EDGE_PX}px;
}}
/* Round in an island, whatever radius the person gave the buttons. */
.osd-header headerbar button {{
  border-radius: 999px;
}}
.settings-panel {{
  margin: 0 4px;
  --panel-radius: 24px;
}}
",
            opacity = self.bg_opacity * 100.0,
        )
    }

    fn css_customizations(&self) -> String {
        let mut css = String::new();

        if self.fade > 0 {
            css += &format!(
                ".osd-controls {{\n\
                   background: {bottom};\n\
                   padding-top: {fade}px;\n\
                 }}\n\
                 .osd-header {{\n\
                   background: {top};\n\
                   padding-bottom: {fade}px;\n\
                 }}\n",
                bottom = eased_fade("to top", self.bg_opacity),
                top = eased_fade("to bottom", self.bg_opacity),
                fade = self.fade,
            );
        }

        if self.btn_custom {
            let icon_sz = (self.btn_size / 2).max(12);
            let play_sz = (self.btn_size * 4 / 3).max(32);
            let play_isz = (play_sz / 2).max(16);
            css += &format!(
                ".osd-btn {{ border-radius: {brad}px; }}\n\
                 .osd-header headerbar button.osd-btn {{\n\
                   min-width: {bsz}px;\n\
                   min-height: {bsz}px;\n\
                   padding: 0;\n\
                   -gtk-icon-size: {isz}px;\n\
                 }}\n\
                 .osd-controls {{\n\
                   --disc: {bsz}px;\n\
                   --disc-icon: {isz}px;\n\
                   --disc-radius: {brad}px;\n\
                   --play-disc: {psz}px;\n\
                   --play-icon: {pisz}px;\n\
                 }}\n",
                bsz = self.btn_size,
                brad = self.btn_radius,
                isz = icon_sz,
                psz = play_sz,
                pisz = play_isz
            );
            if self.btn_size > NARROW_BUTTON_SIZE {
                css += &format!(
                    ".osd-controls .narrow-controls {{\n\
                       --disc: {size}px;\n\
                       --disc-icon: {icon}px;\n\
                       --play-disc: {play}px;\n\
                       --play-icon: {play_icon}px;\n\
                     }}\n",
                    size = NARROW_BUTTON_SIZE,
                    icon = NARROW_BUTTON_SIZE / 2,
                    play = NARROW_BUTTON_SIZE * 4 / 3,
                    play_icon = NARROW_BUTTON_SIZE * 2 / 3,
                );
            }
        }

        if !self.btn_custom {
            // Names beside the icons need the width.
            css += ".osd-controls .names-beside { --disc: 36px; --disc-icon: 18px; }\n\
                 .osd-controls.classic-bar {\n\
                   --disc: 36px;\n\
                   --disc-icon: 16px;\n\
                   --play-disc: 36px;\n\
                   --play-icon: 20px;\n\
                 }\n";
        }

        if self.win_radius_custom {
            css += &format!(
                "window.csd:not(.maximized):not(.fullscreen) {{\n\
                   border-radius: {}px;\n\
                 }}\n",
                self.win_radius
            );
        }

        if self.btn_custom && self.win_btn_custom {
            css += &format!(
                ".osd-header headerbar button.big-media-window-control {{\n\
                   min-width: {bsz}px;\n\
                   min-height: {bsz}px;\n\
                   border-radius: {brad}px;\n\
                   padding: 0;\n\
                   -gtk-icon-size: {isz}px;\n\
                 }}\n",
                bsz = self.btn_size,
                brad = self.btn_radius,
                isz = (self.btn_size / 2).max(12),
            );
        }

        // 8-position text-shadow simulates a 1px stroke (no real CSS stroke).
        // `@window_bg_color` auto-adapts to light/dark/custom theme.
        if self.osd_shadow {
            css += "\
                 .time-label, .osd-value-label {\n\
                   text-shadow:\n\
                     -1px -1px 0 @window_bg_color,  1px -1px 0 @window_bg_color,\n\
                     -1px  1px 0 @window_bg_color,  1px  1px 0 @window_bg_color,\n\
                      0px -1px 0 @window_bg_color,  0px  1px 0 @window_bg_color,\n\
                     -1px  0px 0 @window_bg_color,  1px  0px 0 @window_bg_color;\n\
                 }\n";
        }
        // In a window GTK draws the bars again with every video frame, and an
        // icon shadow goes through a texture of its own each time.
        if self.osd_shadow && (self.fade > 0 || self.bg_opacity < PLAIN_ICONS_OPACITY) {
            css += "\
                 .osd-btn > buttonface > image,\n\
                 .osd-header .big-media-window-control image {\n\
                   -gtk-icon-shadow:\n\
                     -1px -1px 0 @window_bg_color,  1px -1px 0 @window_bg_color,\n\
                     -1px  1px 0 @window_bg_color,  1px  1px 0 @window_bg_color,\n\
                      0px -1px 0 @window_bg_color,  0px  1px 0 @window_bg_color,\n\
                     -1px  0px 0 @window_bg_color,  1px  0px 0 @window_bg_color;\n\
                 }\n";
        }

        css
    }
}

/// The volume control while no sound plays (muted or at 0): its icon on the
/// theme's warning color, after every palette rule so no customization dims it.
/// Its text ("No sound") and the crossed-out speaker say it too, not color
/// alone.
const SOUND_OFF_CSS: &str = "
.sound-off > .osd-btn > buttonface > image,
.sound-off > .osd-btn:hover > buttonface > image {
  background-color: @warning_bg_color;
  color: @warning_fg_color;
  -gtk-icon-shadow: none;
}
.osd-header .sound-off > .osd-btn > buttonface > image,
.osd-header .voice-on > .osd-btn > buttonface > image,
.osd-header .changed > .osd-btn > buttonface > image {
  border-radius: 999px;
}
";

/// The settings panel, as see-through as the menus: what holds controls adds
/// its own 0.55 layer and secondary text stays at 90%, so both keep their
/// contrast over any frame even when the menus are made much more see-through.
const PANEL_CSS: &str = "
.settings-panel {
  --dim-opacity: 90%;
  color: @window_fg_color;
  border: 1px solid alpha(@window_fg_color, 0.12);
  border-radius: var(--panel-radius, 14px);
}
.settings-panel button.settings-block,
.settings-panel button.recent-card,
.settings-panel list.boxed-list,
.settings-panel .panel-backed {
  background-color: alpha(@window_bg_color, 0.55);
}
.settings-panel list.boxed-list {
  background-image: linear-gradient(@card_bg_color, @card_bg_color);
}
.settings-panel .panel-backed {
  border-radius: 10px;
  padding: 8px 10px;
}
.settings-panel button.settings-block {
  background-image: linear-gradient(alpha(@window_fg_color, 0.08), alpha(@window_fg_color, 0.08));
  border-radius: 10px;
  padding: 8px 12px;
  min-height: 52px;
}
.settings-panel .block-state {
  font-weight: normal;
}
.settings-panel button.settings-link {
  font-weight: normal;
}
.settings-panel.compact button.settings-block {
  min-height: 40px;
  padding: 4px 10px;
}
.settings-panel button.settings-block:hover {
  background-image: linear-gradient(alpha(@window_fg_color, 0.14), alpha(@window_fg_color, 0.14));
}
.settings-panel .block-state.block-changed {
  font-weight: bold;
}
.settings-panel button.recent-card {
  background-image: linear-gradient(alpha(@window_fg_color, 0.08), alpha(@window_fg_color, 0.08));
  border-radius: 10px;
  padding: 6px;
  font-weight: normal;
}
.settings-panel button.recent-card:hover {
  background-image: linear-gradient(alpha(@window_fg_color, 0.14), alpha(@window_fg_color, 0.14));
}
.settings-panel .recent-thumb {
  border-radius: 7px;
  background-color: alpha(black, 0.35);
}
.settings-panel .recent-length {
  background: alpha(black, 0.75);
  color: white;
  border-radius: 6px;
  padding: 1px 6px;
  font-size: smaller;
  font-weight: bold;
}
.settings-panel scale trough,
.osd-controls scale trough {
  background-color: alpha(currentColor, 0.55);
}
/* While a level moves, the panel steps aside: only that row keeps a face. */
.settings-panel.peek,
.settings-panel.peek list.boxed-list {
  background: none;
  border-color: transparent;
  box-shadow: none;
}
.settings-panel.peek scrollbar {
  opacity: 0;
}
.settings-panel.peek row.level-row.keep {
  background-color: @window_bg_color;
  border-radius: 12px;
}
";

/// The start screen, over the idle background, which is dark in every theme.
const START_SCREEN_CSS: &str = "
.start-screen { color: white; }
.start-screen button.start-button,
.start-screen .start-button > button {
  background-color: @window_bg_color;
  background-image: none;
  color: @window_fg_color;
}
.start-screen button.start-button:hover,
.start-screen .start-button > button:hover,
.start-screen .start-button > button:checked {
  background-image: linear-gradient(alpha(@window_fg_color, 0.12), alpha(@window_fg_color, 0.12));
}
.start-screen button.recent-card {
  background: none;
  box-shadow: none;
  color: white;
  font-weight: normal;
  padding: 0;
  border-radius: 12px;
}
.start-screen .recent-frame {
  border-radius: 12px;
  background-color: alpha(black, 0.45);
}
.start-screen button.recent-card:hover .recent-frame { box-shadow: 0 0 0 2px white; }
.start-screen button.recent-card:focus-visible { outline: 2px solid white; outline-offset: 4px; }
";

/// Secondary text (descriptions, subtitles, captions) at 75% instead of
/// Adwaita's 55%: 55% reads at about 3.2:1 even on the plain window color,
/// under WCAG's 4.5:1; 75% gives 5.6:1 there, and over the see-through
/// panel and bars on the worst frame.
const DIM_TEXT_CSS: &str = "
window {
  --dim-opacity: 75%;
}
";

fn build_osd_css(settings: &Settings, osd_css_config: &OsdCssConfig) -> String {
    let mut css = osd_css_config.css_color_foundation(settings);
    css += &if osd_css_config.is_floating {
        osd_css_config.css_floating()
    } else {
        osd_css_config.css_full_bars()
    };
    css += &osd_css_config.css_widget_styles();
    css += &osd_css_config.css_customizations();
    css += SOUND_OFF_CSS;
    css += PANEL_CSS;
    css += START_SCREEN_CSS;
    css += DIM_TEXT_CSS;
    css
}

/// The video controls' appearance: the sheet made from the settings, on the
/// display while the player lives, and the kit's floating classes.
#[derive(Clone)]
pub(in crate::video) struct Appearance {
    sheet: CssSlot,
    header: glib::WeakRef<adw::HeaderBar>,
    controls: glib::WeakRef<gtk::Box>,
}

impl Appearance {
    pub(in crate::video) fn new(
        player: &gtk::Box,
        header: &adw::HeaderBar,
        controls: &gtk::Box,
    ) -> Self {
        floating::install();
        header.add_css_class("big-float-header");
        Self {
            sheet: CssSlot::new(player, gtk::STYLE_PROVIDER_PRIORITY_USER + 1),
            header: header.downgrade(),
            controls: controls.downgrade(),
        }
    }

    /// Put the saved colors, layout and look on the controls. Call at boot and
    /// after a change of settings.
    pub(in crate::video) fn apply(&self, settings: &Settings) {
        let osd_css_config = OsdCssConfig::from_settings(settings);
        let header = self.header.upgrade().map(Cast::upcast::<gtk::Widget>);
        let controls = self.controls.upgrade().map(Cast::upcast);
        for (widget, class) in [
            (&header, "big-float-islands"),
            (&controls, "big-float"),
            (&controls, "big-float-dock"),
        ] {
            match widget {
                Some(widget) if osd_css_config.is_floating => widget.add_css_class(class),
                Some(widget) => widget.remove_css_class(class),
                None => {}
            }
        }
        big_media_runtime::theming::apply_color_scheme(
            settings,
            &osd_css_config.color_source,
            keys::UI_BG_COLOR,
        );
        self.sheet.set(&build_osd_css(settings, &osd_css_config));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_high_contrast_leaves_video_css() {
        let settings = Settings::memory_only();
        settings.put_bool(keys::AUDIO_HIGH_CONTRAST, true);
        let css = build_osd_css(&settings, &OsdCssConfig::from_settings(&settings));
        assert!(!css.contains(big_media_runtime::theming::HIGH_CONTRAST_CSS));
    }

    #[test]
    fn icons_get_outline_over_picture() {
        let outlined = |look: &str, opacity: f64| {
            let settings = Settings::memory_only();
            settings.put_string(keys::UI_LOOK, look);
            settings.put_double(keys::UI_BG_OPACITY, opacity);
            build_osd_css(&settings, &OsdCssConfig::from_settings(&settings))
                .contains("-gtk-icon-shadow:\n")
        };
        assert!(!outlined("floating", 0.9));
        assert!(outlined("floating", 0.3));
        assert!(outlined("bars", 0.9), "the video's colors fade to nothing");
    }

    #[test]
    #[cfg(not(miri))]
    #[ignore = "requires an isolated GTK session"]
    fn look_changes_while_player_runs() {
        gtk::init().unwrap();
        adw::init().unwrap();
        let settings = Settings::memory_only();
        let player = gtk::Box::default();
        let header =
            big_relm4_components::layout::window_handle::header_bar(adw::HeaderBar::builder());
        let controls = gtk::Box::default();
        let appearance = Appearance::new(&player, &header, &controls);
        let floats = || {
            (
                header.has_css_class("big-float-islands"),
                controls.has_css_class("big-float") && controls.has_css_class("big-float-dock"),
            )
        };

        appearance.apply(&settings);
        assert_eq!(floats(), (true, true));
        settings.put_string(keys::UI_LOOK, "bars");
        appearance.apply(&settings);
        assert_eq!(floats(), (false, false));
        assert!(header.has_css_class("big-float-header"), "in either look");
    }
}
