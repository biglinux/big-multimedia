//! A subtitle line drawn in a given style over the playing video, as mpv
//! would draw it there.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, pango};

use super::subtitle_style::{Backdrop, SubtitleStyle};
use big_media_components::mpv_color::mpv_to_rgba;

/// mpv's subtitle sizes are in pixels of a 720-pixel-tall window.
const MPV_REFERENCE_HEIGHT: f32 = 720.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SubtitlePreview {
        pub(super) video: RefCell<Option<gdk::Paintable>>,
        pub(super) video_handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub(super) text: RefCell<String>,
        pub(super) style: RefCell<Option<SubtitleStyle>>,
        /// Distance from the bottom, in mpv's scaled pixels.
        pub(super) margin: Cell<i32>,
        /// Letters this many pixels tall, centered, instead of the video's scale.
        pub(super) fixed_size: Cell<Option<f32>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SubtitlePreview {
        const NAME: &'static str = "BigVideoSubtitlePreview";
        type Type = super::SubtitlePreview;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("subtitle-preview");
        }
    }

    impl ObjectImpl for SubtitlePreview {
        fn dispose(&self) {
            self.obj().set_video(None);
        }
    }

    impl WidgetImpl for SubtitlePreview {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let preview = self.obj();
            let (width, height) = (preview.width() as f32, preview.height() as f32);
            if width <= 0.0 || height <= 0.0 {
                return;
            }
            snapshot.append_color(
                &gdk::RGBA::BLACK,
                &graphene::Rect::new(0.0, 0.0, width, height),
            );
            let video_height = preview.draw_video(snapshot, width, height);
            if let Some(style) = self.style.borrow().as_ref() {
                let scale = match self.fixed_size.get() {
                    Some(pixels) => pixels / style.size.max(1) as f32,
                    None => video_height / MPV_REFERENCE_HEIGHT,
                };
                let bottom = match self.fixed_size.get() {
                    Some(_) => None,
                    None => Some(height - self.margin.get() as f32 * scale),
                };
                preview.draw_text(snapshot, style, scale, width, height, bottom);
            }
        }
    }
}

glib::wrapper! {
    /// Decorative: what it shows is described by the controls beside it.
    pub struct SubtitlePreview(ObjectSubclass<imp::SubtitlePreview>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SubtitlePreview {
    /// `text` over `video`; `fixed_size` draws letters that tall, centered,
    /// whatever the video's scale.
    pub(super) fn new(text: &str, video: Option<gdk::Paintable>, fixed_size: Option<f32>) -> Self {
        // The stylesheet rounds the corners; hidden overflow clips the video to them.
        let preview: Self = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .property("overflow", gtk::Overflow::Hidden)
            .build();
        preview.imp().text.replace(text.to_owned());
        preview.imp().fixed_size.set(fixed_size);
        preview.set_video(video);
        preview
    }

    pub(super) fn set_style(&self, style: &SubtitleStyle, margin: i32) {
        self.imp().style.replace(Some(style.clone()));
        self.imp().margin.set(margin);
        self.queue_draw();
    }

    fn set_video(&self, video: Option<gdk::Paintable>) {
        let imp = self.imp();
        if let Some(old) = imp.video.take() {
            for handler in imp.video_handlers.take() {
                old.disconnect(handler);
            }
        }
        if let Some(video) = &video {
            let redraw = glib::clone!(
                #[weak(rename_to = preview)]
                self,
                move |_: &gdk::Paintable| preview.queue_draw()
            );
            imp.video_handlers.replace(vec![
                video.connect_invalidate_contents(redraw.clone()),
                video.connect_invalidate_size(redraw),
            ]);
        }
        imp.video.replace(video);
        self.queue_draw();
    }

    /// The video across the full width, its bottom on the preview's bottom,
    /// where subtitles sit. Returns the drawn video's height.
    fn draw_video(&self, snapshot: &gtk::Snapshot, width: f32, height: f32) -> f32 {
        let Some(video) = self.imp().video.borrow().clone() else {
            return height;
        };
        let (intrinsic_width, intrinsic_height) = (
            video.intrinsic_width() as f32,
            video.intrinsic_height() as f32,
        );
        if intrinsic_width <= 0.0 || intrinsic_height <= 0.0 {
            return height;
        }
        let drawn_height = (intrinsic_height * width / intrinsic_width).max(height);
        let drawn_width = intrinsic_width * drawn_height / intrinsic_height;
        snapshot.save();
        snapshot.translate(&graphene::Point::new(
            (width - drawn_width) / 2.0,
            height - drawn_height,
        ));
        video.snapshot(snapshot, f64::from(drawn_width), f64::from(drawn_height));
        snapshot.restore();
        drawn_height
    }

    /// The text in the style's font at `scale`, centered and wrapped within
    /// most of `width`, as mpv lays out a line.
    fn text_layout(&self, style: &SubtitleStyle, scale: f32, width: f32) -> pango::Layout {
        let layout = self.create_pango_layout(Some(&self.imp().text.borrow()));
        let mut font = pango::FontDescription::new();
        font.set_family(if style.font.is_empty() {
            "sans-serif"
        } else {
            &style.font
        });
        font.set_absolute_size(f64::from(style.size as f32 * scale) * f64::from(pango::SCALE));
        font.set_weight(if style.look.bold {
            pango::Weight::Bold
        } else {
            pango::Weight::Normal
        });
        layout.set_font_description(Some(&font));
        layout.set_alignment(pango::Alignment::Center);
        layout.set_width((width * 0.9) as i32 * pango::SCALE);
        layout.set_wrap(pango::WrapMode::WordChar);
        layout
    }

    /// The line as mpv draws it: box or shadow, then outline, then letters.
    /// `bottom` is where the last line ends; `None` centers it.
    fn draw_text(
        &self,
        snapshot: &gtk::Snapshot,
        style: &SubtitleStyle,
        scale: f32,
        width: f32,
        height: f32,
        bottom: Option<f32>,
    ) {
        let look = &style.look;
        let layout = self.text_layout(style, scale, width);
        let (_, logical) = layout.pixel_extents();
        let text_height = logical.height() as f32;
        let top = bottom.map_or((height - text_height) / 2.0, |bottom| bottom - text_height);
        let left = (width - layout.width() as f32 / pango::SCALE as f32) / 2.0;

        let builder = gsk::PathBuilder::new();
        builder.add_layout(&layout);
        let glyphs = builder.to_path();
        let outline = look.outline_size as f32 * scale;
        let stroke = gsk::Stroke::builder(outline * 2.0)
            .line_join(gsk::LineJoin::Round)
            .build();

        snapshot.save();
        snapshot.translate(&graphene::Point::new(left, top));
        draw_backdrop(snapshot, look, &glyphs, &stroke, logical, scale);
        if outline > 0.0 {
            snapshot.append_stroke(&glyphs, &stroke, &mpv_to_rgba(&look.outline_color));
        }
        snapshot.append_fill(&glyphs, gsk::FillRule::Winding, &mpv_to_rgba(&look.color));
        snapshot.restore();
    }
}

/// What mpv draws behind the letters: one box around the text, or the
/// letters' shadow, outline included.
fn draw_backdrop(
    snapshot: &gtk::Snapshot,
    look: &super::subtitle_style::Look,
    glyphs: &gsk::Path,
    stroke: &gsk::Stroke,
    logical: pango::Rectangle,
    scale: f32,
) {
    let shadow = look.shadow_offset as f32 * scale;
    let color = mpv_to_rgba(&look.shadow_color);
    match look.backdrop {
        Backdrop::Box => snapshot.append_color(
            &color,
            &graphene::Rect::new(
                logical.x() as f32 - shadow,
                logical.y() as f32 - shadow,
                logical.width() as f32 + shadow * 2.0,
                logical.height() as f32 + shadow * 2.0,
            ),
        ),
        Backdrop::Outline if shadow > 0.0 => {
            snapshot.save();
            snapshot.translate(&graphene::Point::new(shadow, shadow));
            if look.outline_size > 0.0 {
                snapshot.append_stroke(glyphs, stroke, &color);
            }
            snapshot.append_fill(glyphs, gsk::FillRule::Winding, &color);
            snapshot.restore();
        }
        Backdrop::Outline => {}
    }
}
