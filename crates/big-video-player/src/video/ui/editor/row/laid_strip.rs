//! When what lies over one video shows, over the graph of its sound: the bars
//! that the row seen from nearer has too, along the time that the graph shows.

use std::cell::{Cell, OnceCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use big_media_widgets::time::view::View;
use gtk::glib;

use super::laid_bars::{Held, LaidBars, LaidSpan, draw_playhead, settled};
use crate::video::ui::editor::Input;
use crate::video::ui::editor::over_picture::overlay_selection::{Laid, LaidAct};
use crate::video::ui::video_shell::cutting::CutAction;

mod imp {
    use super::*;

    pub struct LaidStrip {
        pub(super) bars: LaidBars,
        pub(super) view: Cell<View>,
        pub(super) position: Cell<f64>,
        pub(super) held: Cell<Option<Held>>,
        pub(super) input: OnceCell<relm4::Sender<Input>>,
    }

    impl Default for LaidStrip {
        fn default() -> Self {
            Self {
                bars: LaidBars::default(),
                view: Cell::new(View::of(0.0)),
                position: Cell::default(),
                held: Cell::default(),
                input: OnceCell::new(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LaidStrip {
        const NAME: &'static str = "BigVideoLaidStrip";
        type Type = super::LaidStrip;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("laid-strip");
            // The list beside the picture has all of them, and their times.
            klass.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for LaidStrip {
        fn constructed(&self) {
            self.parent_constructed();
            let strip = self.obj();
            strip.set_visible(false);
            strip.set_overflow(gtk::Overflow::Hidden);
            strip.install_controllers();
        }

        fn dispose(&self) {
            self.bars.clear();
        }
    }

    impl WidgetImpl for LaidStrip {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                return (0, 0, -1, -1);
            }
            let height = self.bars.height() as i32;
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            self.bars.place_names(self.view.get(), width);
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (strip, view) = (self.obj(), self.view.get());
            self.bars.draw(&*strip, snapshot, view);
            draw_playhead(&*strip, snapshot, view, self.position.get());
        }
    }
}

glib::wrapper! {
    pub struct LaidStrip(ObjectSubclass<imp::LaidStrip>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl LaidStrip {
    pub fn new(input: &relm4::Sender<Input>) -> Self {
        let strip: Self = glib::Object::new();
        let _ = strip.imp().input.set(input.clone());
        strip
    }

    /// Show `spans`, told in seconds of the file, with `chosen` chosen.
    pub fn show(&self, spans: Vec<LaidSpan>, chosen: Option<(u64, Laid)>) {
        let imp = self.imp();
        self.set_visible(!spans.is_empty());
        let is_held = matches!(imp.held.get(), Some(Held::Bar(..)));
        if imp.bars.show(self, spans, chosen, is_held) {
            self.queue_resize();
        }
        self.queue_allocate();
        self.queue_draw();
    }

    /// Follow the graph, which shows `view`, with the playhead at `position`.
    pub fn follow(&self, view: View, position: f64) {
        let imp = self.imp();
        let width = f64::from(self.width());
        let before = imp.view.get().x_of(imp.position.get(), width);
        let is_moved = (view.x_of(position, width) - before).abs() >= 0.5;
        if imp.view.replace(view) != view {
            self.queue_allocate();
            self.queue_draw();
        } else if is_moved {
            self.queue_draw();
        } else {
            return;
        }
        imp.position.set(position);
    }

    fn send(&self, message: Input) {
        if let Some(input) = self.imp().input.get() {
            let _ = input.send(message);
        }
    }

    fn second_at(&self, x: f64) -> f64 {
        self.imp().view.get().time_at(x, f64::from(self.width()))
    }

    fn press(&self, x: f64, y: f64) {
        let imp = self.imp();
        let second = self.second_at(x);
        let reached = imp.bars.at(x, y, imp.view.get(), self.width());
        imp.held.set(Some(if let Some(bar) = reached {
            self.send(Input::Laid(LaidAct::ChooseIn(bar.clip, bar.laid)));
            bar.held(second)
        } else {
            self.send(Input::Cut(CutAction::Seek(second)));
            Held::Playhead
        }));
    }

    fn drag(&self, x: f64) {
        let imp = self.imp();
        let second = self.second_at(x);
        match imp.held.get() {
            Some(Held::Playhead) => self.send(Input::Cut(CutAction::Seek(second))),
            Some(Held::Bar(grasp, before)) => {
                let (view, playhead) = (imp.view.get(), imp.position.get());
                let second = settled(second, before, playhead, view, self.width());
                self.send(Input::Laid(LaidAct::TimeInFile(grasp, second)));
            }
            None => {}
        }
    }

    fn install_controllers(&self) {
        big_gtk_kit::tooltip::set_area_tips(self, |strip, x, y| {
            let imp = strip.downcast_ref::<Self>()?.imp();
            if imp.held.get().is_some() {
                return None;
            }
            imp.bars.cut_name_at(x, y, imp.view.get(), strip.width())
        });
        let of = |widget: Option<gtk::Widget>| widget.and_downcast::<Self>();
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(move |motion, x, y| {
            let Some(strip) = of(motion.widget()) else {
                return;
            };
            let imp = strip.imp();
            if imp.held.get().is_none() {
                let bar = imp.bars.at(x, y, imp.view.get(), strip.width());
                strip.set_cursor_from_name(bar.map(|bar| bar.cursor()));
            }
        });
        self.add_controller(motion);

        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(move |drag, x, y| {
            if let Some(strip) = of(drag.widget()) {
                drag.set_state(gtk::EventSequenceState::Claimed);
                strip.press(x, y);
            }
        });
        drag.connect_drag_update(move |drag, by, _| {
            if let (Some(strip), Some((x, _))) = (of(drag.widget()), drag.start_point()) {
                strip.drag(x + by);
            }
        });
        drag.connect_drag_end(move |drag, _, _| {
            if let Some(strip) = of(drag.widget()) {
                strip.imp().held.set(None);
            }
        });
        self.add_controller(drag);
    }
}
