//! Heaptrack workload: pass 5 and 25 cycles in two isolated runs and compare
//! retained allocations. Use `heaptrack --record-only` to avoid opening its GUI.

use gtk::prelude::*;
use relm4::gtk;

fn main() {
    gtk::init().expect("GTK needs a display");
    let cycles: usize = std::env::args()
        .nth(1)
        .and_then(|cycles| cycles.parse().ok())
        .expect("usage: give the number of cycles");
    for _ in 0..cycles {
        let button = gtk::Button::new();
        let label = gtk::Label::new(Some("Name"));
        big_gtk_kit::accessible::relate(
            &button,
            gtk::AccessibleRelation::LabelledBy,
            &[label.upcast_ref()],
        );
    }
}
