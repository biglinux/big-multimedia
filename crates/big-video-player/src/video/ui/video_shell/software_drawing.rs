//! The picture mpv draws in memory, without OpenGL: where no graphics card
//! draws, where OpenGL fails and where the person asked for it.

use std::sync::Weak;

use big_media_components::surface::MediaNotice;
use big_media_runtime::player::mpv_backend::frame_layout::aligned_layout;
use big_media_runtime::player::mpv_backend::software_frames::SoftwareFramePool;

use super::*;

/// Shows mpv's frames as textures on `picture`, and wakes on mpv's updates,
/// the release of a buffer or a resize, never on a timer.
pub(super) struct SoftwareDrawing {
    picture: glib::WeakRef<gtk::Picture>,
    context: RefCell<Option<SoftwareRenderContext>>,
    pool: SoftwareFramePool,
    /// One pending wake is enough.
    wake: Arc<async_channel::Sender<()>>,
    /// Taken by the task [`Self::start`] runs once.
    wakes: Cell<Option<async_channel::Receiver<()>>>,
    notice: MediaNotice,
}

impl SoftwareDrawing {
    pub(super) fn new(picture: &gtk::Picture, notice: &MediaNotice) -> Rc<Self> {
        let (wake, wakes) = async_channel::bounded(1);
        Rc::new(Self {
            picture: picture.downgrade(),
            context: RefCell::default(),
            pool: SoftwareFramePool::default(),
            wake: Arc::new(wake),
            wakes: Cell::new(Some(wakes)),
            notice: notice.clone(),
        })
    }

    pub(super) fn is_drawing(&self) -> bool {
        self.context.borrow().is_some()
    }

    /// Draw `mpv` on the picture, which shows from now on.
    pub(super) fn start(self: &Rc<Self>, mpv: &Arc<MpvBackend>) {
        let Some(picture) = self.picture.upgrade() else {
            return;
        };
        if self.is_drawing() {
            return;
        }
        let mut context = match mpv.create_sw_render_context() {
            Ok(context) => context,
            Err(error) => {
                error!("video: software render context failed: {error}");
                big_media_runtime::app::show_start_problem(
                    &self.notice,
                    &i18n(
                        "Video could not start. Set Compatibility Mode to Automatic in Settings, or check that mpv is installed.",
                    ),
                );
                return;
            }
        };
        let wake = self.wake.clone();
        context.set_update_callback(move || {
            let _ = wake.try_send(());
        });
        self.context.replace(Some(context));
        picture.set_visible(true);
        if let Some(wakes) = self.wakes.take() {
            self.watch_size(&picture);
            glib::spawn_future_local(draw_at_wakes(Rc::downgrade(self), wakes));
        }
    }

    /// Leave mpv free for another way to draw.
    pub(super) fn stop(&self) {
        drop(self.context.take());
        if let Some(picture) = self.picture.upgrade() {
            picture.set_visible(false);
            picture.set_paintable(gdk::Paintable::NONE);
        }
    }

    /// Picture has no resize signal. A transparent DrawingArea in the same
    /// overlay observes allocation changes without polling or painting pixels.
    fn watch_size(&self, picture: &gtk::Picture) {
        let Some(overlay) = picture.parent().and_downcast::<gtk::Overlay>() else {
            return;
        };
        let probe = gtk::DrawingArea::builder()
            .can_target(false)
            .opacity(0.0)
            .hexpand(true)
            .vexpand(true)
            .build();
        let wake: Weak<_> = Arc::downgrade(&self.wake);
        probe.connect_resize(move |_, _, _| {
            if let Some(wake) = wake.upgrade() {
                let _ = wake.try_send(());
            }
        });
        overlay.add_overlay(&probe);
    }

    /// `false` while every buffer is on screen or nothing is allocated yet.
    fn draw(
        &self,
        picture: &gtk::Picture,
        context: &SoftwareRenderContext,
    ) -> std::result::Result<bool, String> {
        let scale = picture.scale_factor().max(1);
        let width = picture.width().checked_mul(scale).unwrap_or(0);
        let height = picture.height().checked_mul(scale).unwrap_or(0);
        if width <= 0 || height <= 0 {
            return Ok(false);
        }
        let message = || {
            i18n(
                "The video area is too large for compatibility mode. Reduce the window size or set Compatibility Mode to Automatic in Settings.",
            )
        };
        let (stride, length) = aligned_layout(width, height).ok_or_else(message)?;
        let frame = self.pool.acquire(length, self.wake.clone());
        let Some(mut frame) = frame.map_err(|_| message())? else {
            return Ok(false);
        };
        if context.render_into(frame.pixels_mut(), width, height, stride) < 0 {
            return Err(i18n(
                "The video frame could not be displayed. Set Compatibility Mode to Automatic in Settings.",
            ));
        }
        let bytes = glib::Bytes::from_owned(frame);
        let texture =
            gdk::MemoryTexture::new(width, height, gdk::MemoryFormat::B8g8r8x8, &bytes, stride);
        picture.set_paintable(Some(&texture));
        Ok(true)
    }
}

/// Ends with the drawing, whose sender is the last one mpv and the buffers
/// leave.
async fn draw_at_wakes(
    drawing: std::rc::Weak<SoftwareDrawing>,
    wakes: async_channel::Receiver<()>,
) {
    let mut pending = true;
    let mut last_size = (0, 0, 0);
    let mut error_shown = false;
    while wakes.recv().await.is_ok() {
        let Some(drawing) = drawing.upgrade() else {
            break;
        };
        let Some(picture) = drawing.picture.upgrade() else {
            break;
        };
        let context = drawing.context.borrow();
        let Some(context) = context.as_ref() else {
            pending = true;
            continue;
        };
        let size = (picture.width(), picture.height(), picture.scale_factor());
        pending |= context.has_new_frame() || size != last_size;
        if !pending {
            continue;
        }
        match drawing.draw(&picture, context) {
            Ok(true) => {
                pending = false;
                last_size = size;
                error_shown = false;
            }
            Ok(false) => {}
            Err(message) => {
                pending = false;
                if !error_shown {
                    big_media_runtime::app::show_start_problem(&drawing.notice, &message);
                    error_shown = true;
                }
            }
        }
    }
}
