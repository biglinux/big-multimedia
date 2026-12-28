//! Drawing and pointer interaction of the playback bar's cut timeline.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use big_media_components::playback::cut_timeline::CutTimeline;
use gtk::prelude::*;

use crate::cut_list::{Cut, MIN_CUT_MILLISECONDS};

const EDGE_GRAB_PX: f64 = 8.0;
const MIN_CUT_SECONDS: f64 = MIN_CUT_MILLISECONDS / 1000.0;

#[derive(Clone, Copy)]
enum CutDrag {
    None,
    Start(u64),
    End(u64),
    Body { original: Cut, anchor: f64 },
}

impl CutDrag {
    fn cut_id(self) -> Option<u64> {
        match self {
            Self::Start(id) | Self::End(id) => Some(id),
            Self::Body { original, .. } => Some(original.id),
            Self::None => None,
        }
    }
}

/// Draw the cut timeline track, played range, cut segments, pending mark and
/// playhead.
pub(crate) fn install_cut_timeline_draw(
    area: &gtk::DrawingArea,
    cut_segments: &Rc<RefCell<Vec<Cut>>>,
    pending_mark: &Rc<RefCell<Option<f64>>>,
    seek_fraction: &Rc<Cell<f64>>,
    duration_secs: &Rc<Cell<f64>>,
) {
    let cut_segments = cut_segments.clone();
    let pending_mark = pending_mark.clone();
    let seek_fraction = seek_fraction.clone();
    let duration_secs = duration_secs.clone();
    area.set_draw_func(move |area, cr, width, height| {
        let duration = duration_secs.get().max(0.001);
        let width = f64::from(width);
        let height = f64::from(height);
        let track_height = (height * 0.5).clamp(6.0, 12.0);
        let track_top = (height - track_height) / 2.0;
        let radius = track_height / 2.0;
        let seek_fraction = seek_fraction.get().clamp(0.0, 1.0);
        let x_for = |time: f64| (time / duration).clamp(0.0, 1.0) * width;

        let foreground = area.color();
        cr.set_source_rgba(
            f64::from(foreground.red()),
            f64::from(foreground.green()),
            f64::from(foreground.blue()),
            0.28,
        );
        big_relm4_components::shape::rounded_rectangle(
            cr,
            0.0,
            track_top,
            width,
            track_height,
            radius,
        );
        let _ = cr.fill();

        cr.set_source_rgba(0.20, 0.52, 0.89, 0.95);
        big_relm4_components::shape::rounded_rectangle(
            cr,
            0.0,
            track_top,
            seek_fraction * width,
            track_height,
            radius,
        );
        let _ = cr.fill();

        for cut in cut_segments.borrow().iter() {
            let x0 = x_for(cut.start);
            let x1 = x_for(cut.end);
            cr.set_source_rgba(0.898, 0.647, 0.039, 0.95);
            cr.rectangle(x0, track_top, (x1 - x0).max(2.0), track_height);
            let _ = cr.fill();
        }

        if let Some(mark) = *pending_mark.borrow() {
            cr.set_source_rgba(0.18, 0.76, 0.35, 1.0);
            cr.rectangle(x_for(mark) - 1.0, 0.0, 2.0, height);
            let _ = cr.fill();
        }

        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        cr.rectangle(seek_fraction * width - 1.0, 0.0, 2.0, height);
        let _ = cr.fill();
    });
}

/// Wire click/drag interaction for a cut timeline, and the position
/// assistive technology sets on it.
pub fn wire_cut_timeline_interaction(
    area: &CutTimeline,
    cut_segments: &Rc<RefCell<Vec<Cut>>>,
    duration_secs: &Rc<Cell<f64>>,
    on_seek_fraction: impl Fn(f64) + 'static,
    on_segment_adjusted: impl Fn(Cut) + 'static,
) {
    let on_seek_fraction: Rc<dyn Fn(f64)> = Rc::new(on_seek_fraction);
    let on_segment_adjusted: Rc<dyn Fn(Cut)> = Rc::new(on_segment_adjusted);
    let drag_state: Rc<Cell<CutDrag>> = Rc::new(Cell::new(CutDrag::None));
    // A press on a cut moves it only past the drag threshold; released before
    // that, it is a click, which seeks.
    let cut_moved = Rc::new(Cell::new(false));
    {
        let duration_secs = duration_secs.clone();
        let on_seek_fraction = on_seek_fraction.clone();
        area.connect_seek_requested(move |secs| {
            on_seek_fraction((secs / duration_secs.get().max(0.001)).clamp(0.0, 1.0));
        });
    }

    let click = gtk::GestureClick::new();
    click.set_button(1);
    {
        let cut_segments = cut_segments.clone();
        let duration_secs = duration_secs.clone();
        let on_seek_fraction = on_seek_fraction.clone();
        click.connect_pressed(move |gesture, _, x, _| {
            let Some(area) = gesture.widget() else {
                return;
            };
            let width = f64::from(area.width()).max(1.0);
            let duration = duration_secs.get().max(0.001);
            let segments = cut_segments.borrow();
            if hit_handle(&segments, x, width, duration, EDGE_GRAB_PX).is_some()
                || hit_body(&segments, x, width, duration).is_some()
            {
                return;
            }
            on_seek_fraction((x / width).clamp(0.0, 1.0));
        });
    }
    area.add_controller(click);

    let drag = gtk::GestureDrag::new();
    {
        let drag_state = drag_state.clone();
        let cut_moved = cut_moved.clone();
        let cut_segments = cut_segments.clone();
        let duration_secs = duration_secs.clone();
        drag.connect_drag_begin(move |gesture, start_x, _| {
            let Some(area) = gesture.widget() else {
                return;
            };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let width = f64::from(area.width()).max(1.0);
            let duration = duration_secs.get().max(0.001);
            let segments = cut_segments.borrow();
            let mode = if let Some((id, is_end)) =
                hit_handle(&segments, start_x, width, duration, EDGE_GRAB_PX)
            {
                if is_end {
                    CutDrag::End(id)
                } else {
                    CutDrag::Start(id)
                }
            } else if let Some(original) = hit_body(&segments, start_x, width, duration) {
                CutDrag::Body {
                    original,
                    anchor: (start_x / width).clamp(0.0, 1.0) * duration,
                }
            } else {
                CutDrag::None
            };
            drag_state.set(mode);
            cut_moved.set(false);
        });
    }
    {
        let drag_state = drag_state.clone();
        let cut_segments = cut_segments.clone();
        let duration_secs = duration_secs.clone();
        let on_seek_fraction = on_seek_fraction.clone();
        let cut_moved = cut_moved.clone();
        drag.connect_drag_update(move |gesture, offset_x, _| {
            let Some(area) = gesture.widget() else {
                return;
            };
            let Some((start_x, _)) = gesture.start_point() else {
                return;
            };
            if !matches!(drag_state.get(), CutDrag::None) && !cut_moved.get() {
                if !area.drag_check_threshold(0, 0, offset_x as i32, 0) {
                    return;
                }
                cut_moved.set(true);
            }
            let width = f64::from(area.width()).max(1.0);
            let duration = duration_secs.get().max(0.001);
            let fraction = ((start_x + offset_x) / width).clamp(0.0, 1.0);
            let time = fraction * duration;
            {
                let mut segments = cut_segments.borrow_mut();
                let dragged = drag_state.get();
                let cut = dragged
                    .cut_id()
                    .and_then(|id| segments.iter_mut().find(|cut| cut.id == id));
                if let Some(cut) = cut {
                    match dragged {
                        CutDrag::Start(_) => {
                            cut.start = time.min(cut.end - MIN_CUT_SECONDS).max(0.0);
                        }
                        CutDrag::End(_) => {
                            cut.end = time.max(cut.start + MIN_CUT_SECONDS).min(duration);
                        }
                        CutDrag::Body { original, anchor } => {
                            *cut = moved_cut(original, time - anchor, duration);
                        }
                        CutDrag::None => {}
                    }
                }
            }
            on_seek_fraction(fraction);
            area.queue_draw();
        });
    }
    {
        let cut_segments = cut_segments.clone();
        let on_segment_adjusted = on_segment_adjusted.clone();
        drag.connect_drag_end(move |gesture, _, _| {
            let Some(area) = gesture.widget() else {
                return;
            };
            let id = drag_state.replace(CutDrag::None).cut_id();
            if id.is_some() && !cut_moved.get() {
                if let Some((x, _)) = gesture.start_point() {
                    let width = f64::from(area.width()).max(1.0);
                    on_seek_fraction((x / width).clamp(0.0, 1.0));
                }
                return;
            }
            let cut = id.and_then(|id| {
                let cuts = cut_segments.borrow();
                cuts.iter().find(|cut| cut.id == id).copied()
            });
            if let Some(cut) = cut {
                on_segment_adjusted(cut);
            }
            area.queue_draw();
        });
    }
    area.add_controller(drag);

    let motion = gtk::EventControllerMotion::new();
    {
        let cut_segments = cut_segments.clone();
        let duration_secs = duration_secs.clone();
        motion.connect_motion(move |controller, x, _| {
            let Some(area) = controller.widget() else {
                return;
            };
            let width = f64::from(area.width()).max(1.0);
            let duration = duration_secs.get().max(0.001);
            let segments = cut_segments.borrow();
            let cursor = if let Some((_, is_end)) =
                hit_handle(&segments, x, width, duration, EDGE_GRAB_PX)
            {
                if is_end { "e-resize" } else { "w-resize" }
            } else if hit_body(&segments, x, width, duration).is_some() {
                "move"
            } else {
                "default"
            };
            area.set_cursor_from_name(Some(cursor));
        });
    }
    area.add_controller(motion);
}

/// `cut` moved by `offset` seconds with its length kept, stopped at the ends of
/// the media.
fn moved_cut(cut: Cut, offset: f64, duration: f64) -> Cut {
    let length = (cut.end - cut.start).max(MIN_CUT_SECONDS);
    let (mut start, mut end) = (cut.start + offset, cut.end + offset);
    if start < 0.0 {
        start = 0.0;
        end = length;
    }
    if end > duration {
        end = duration;
        start = (duration - length).max(0.0);
    }
    Cut { start, end, ..cut }
}

fn hit_handle(
    segments: &[Cut],
    x: f64,
    width: f64,
    duration: f64,
    threshold: f64,
) -> Option<(u64, bool)> {
    let mut best: Option<(u64, bool, f64)> = None;
    for cut in segments {
        for (is_end, time) in [(false, cut.start), (true, cut.end)] {
            let edge_x = (time / duration).clamp(0.0, 1.0) * width;
            let distance = (x - edge_x).abs();
            if distance <= threshold
                && best.is_none_or(|(_, _, best_distance)| distance < best_distance)
            {
                best = Some((cut.id, is_end, distance));
            }
        }
    }
    best.map(|(id, is_end, _)| (id, is_end))
}

fn hit_body(segments: &[Cut], x: f64, width: f64, duration: f64) -> Option<Cut> {
    let edge = |time: f64| (time / duration).clamp(0.0, 1.0) * width;
    let holds = |cut: &&Cut| x > edge(cut.start) && x < edge(cut.end);
    segments.iter().find(holds).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(id: u64, start: f64, end: f64) -> Cut {
        Cut { id, start, end }
    }

    #[test]
    fn hit_handle_picks_nearest_edge_inside_threshold() {
        let segments = [cut(7, 10.0, 20.0), cut(9, 30.0, 40.0)];

        assert_eq!(
            hit_handle(&segments, 101.0, 1000.0, 100.0, 8.0),
            Some((7, false))
        );
        assert_eq!(
            hit_handle(&segments, 198.0, 1000.0, 100.0, 8.0),
            Some((7, true))
        );
        assert_eq!(hit_handle(&segments, 500.0, 1000.0, 100.0, 8.0), None);
    }

    #[test]
    fn hit_body_matches_inside_only() {
        let segments = [cut(7, 10.0, 20.0)];

        assert_eq!(hit_body(&segments, 150.0, 1000.0, 100.0), Some(segments[0]));
        assert_eq!(hit_body(&segments, 100.0, 1000.0, 100.0), None);
        assert_eq!(hit_body(&segments, 200.0, 1000.0, 100.0), None);
    }
}
