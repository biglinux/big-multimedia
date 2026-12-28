//! The button that says which shape the video has, and lets another be chosen.

use adw::prelude::*;
use big_gtk_kit::tooltip::name_control;
use big_video_converter::Shape;

use super::Input;
use crate::i18n::i18n;

/// How high a shape is drawn, in pixels.
const DRAWN: u32 = 48;

pub(super) struct ShapeButton {
    pub(super) root: gtk::MenuButton,
    name: gtk::Label,
    shapes: Vec<(Option<Shape>, gtk::ToggleButton)>,
}

impl ShapeButton {
    /// `keeps` lets the video stay in the shape it was recorded in.
    pub(super) fn new(keeps: bool, input: &relm4::Sender<Input>) -> Self {
        let offered = [
            None,
            Some(Shape::Wide),
            Some(Shape::Tall),
            Some(Shape::Square),
        ];
        let offered = offered.into_iter().filter(|shape| keeps || shape.is_some());
        let row = gtk::Box::builder().spacing(8).build();
        let popover = gtk::Popover::builder()
            .child(&row)
            .css_classes(["shape-menu"])
            .build();
        let mut shapes: Vec<(Option<Shape>, gtk::ToggleButton)> = Vec::new();
        for shape in offered {
            let button = shape_button(shape);
            if let Some((_, first)) = shapes.first() {
                button.set_group(Some(first));
            }
            let (input, popover) = (input.clone(), popover.downgrade());
            button.connect_clicked(move |_| {
                let _ = input.send(Input::Form(shape));
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
            });
            row.append(&button);
            shapes.push((shape, button));
        }
        let name = gtk::Label::new(None);
        let face = gtk::Box::builder().spacing(6).build();
        face.append(&name);
        face.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
        let root = gtk::MenuButton::builder()
            .child(&face)
            .popover(&popover)
            .valign(gtk::Align::Center)
            .build();
        Self { root, name, shapes }
    }

    pub(super) fn show(&self, shape: Option<Shape>) {
        let (name, _) = words(shape);
        self.name.set_label(&name);
        let told = i18n("Shape of the video: {shape}").replace("{shape}", &name);
        name_control(&self.root, &told);
        if let Some((_, button)) = self.shapes.iter().find(|(of, _)| *of == shape) {
            button.set_active(true);
        }
    }
}

fn shape_button(shape: Option<Shape>) -> gtk::ToggleButton {
    let (name, purpose) = words(shape);
    let (width, height) = match shape {
        Some(Shape::Tall) => (DRAWN * 9 / 16, DRAWN),
        Some(shape) => shape.size(DRAWN),
        None => Shape::Wide.size(DRAWN),
    };
    let outline = gtk::Box::builder()
        .width_request(width.cast_signed())
        .height_request(height.cast_signed())
        .halign(gtk::Align::Center)
        .css_classes(if shape.is_none() {
            ["shape-outline", "recorded"].as_slice()
        } else {
            &["shape-outline"]
        })
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .build();
    let told = gtk::Label::builder()
        .label(&purpose)
        .css_classes(["caption", "dimmed"])
        .build();
    content.append(&outline);
    content.append(&gtk::Label::new(Some(&name)));
    content.append(&told);
    let button = gtk::ToggleButton::builder()
        .child(&content)
        .css_classes(["flat", "shape"])
        .build();
    button.update_property(&[
        gtk::accessible::Property::Label(&name),
        gtk::accessible::Property::Description(&purpose),
    ]);
    button
}

/// The name of `shape` and where it is seen best.
fn words(shape: Option<Shape>) -> (String, String) {
    match shape {
        None => (i18n("As Recorded"), i18n("Nothing changes")),
        Some(Shape::Wide) => (i18n("Horizontal"), i18n("TV and computer")),
        Some(Shape::Tall) => (i18n("Vertical"), i18n("Phone held upright")),
        Some(Shape::Square) => (i18n("Square"), i18n("Posts")),
    }
}
