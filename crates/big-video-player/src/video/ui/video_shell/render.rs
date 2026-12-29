//! The picture on screen: straight to the compositor where the card allows it,
//! else drawn with OpenGL, else by the processor.

use big_media_components::surface::{MediaNotice, add_media_layer};

use super::software_drawing::SoftwareDrawing;
use super::*;

/// Shared, interior-mutable handle to the live mpv render context.
type FastRenderContextSlot = Rc<RefCell<Option<FastRenderContext>>>;

/// Builds the GL render path on first use, before the first `loadfile`.
/// Creating the libmpv render context loads every hwdec interop (for libmpv,
/// `gpu-hwdec-interop=auto` means all of them): on NVIDIA that starts CUDA,
/// ~100 MiB and hundreds of wakeups a second that a window with nothing to
/// play must not pay.
pub(in crate::video::ui) type VideoStart = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

/// Where mpv draws: the widgets that can show its picture, one of them at a
/// time, and mpv itself once the content is realized.
pub(in crate::video::ui) struct Screen {
    /// Black, under the picture.
    pub(in crate::video::ui) background: gtk::Box,
    pub(in crate::video::ui) overlay: gtk::Overlay,
    pub(in crate::video::ui) gl_area: gtk::GLArea,
    /// Hidden until mpv draws in memory, as where no graphics card draws or GL
    /// fails: frames show here as textures.
    pub(in crate::video::ui) software_picture: gtk::Picture,
    pub(in crate::video::ui) mpv: Rc<RefCell<Option<Arc<MpvBackend>>>>,
    pub(in crate::video::ui) backend: Rc<RefCell<Option<VideoBackend>>>,
    pub(in crate::video::ui) start: VideoStart,
}

/// How mpv comes up on a [`Screen`].
pub(in crate::video::ui) struct ScreenOptions {
    pub(in crate::video::ui) custom_mpv_options: String,
    pub(in crate::video::ui) audio_output: String,
    /// The `render-mode` setting: `"sw"` draws in memory, `"gl"` with OpenGL
    /// even where the processor has to do it; any other value takes the best
    /// backend, and memory when that fails.
    pub(in crate::video::ui) render_mode: String,
    /// Where a video that cannot be drawn says so.
    pub(in crate::video::ui) notice: MediaNotice,
    pub(in crate::video::ui) events: async_channel::Sender<PlayerEvent>,
    /// What mpv must be told before it plays anything.
    pub(in crate::video::ui) prepare: Box<dyn Fn(&MpvBackend)>,
    /// Told why mpv did not come up.
    pub(in crate::video::ui) failed: Box<dyn Fn(String)>,
}

impl Screen {
    pub(in crate::video::ui) fn new() -> Self {
        let background = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["background"])
            .build();
        let gl_area = gtk::GLArea::new();
        let overlay = gtk::Overlay::builder()
            .hexpand(true)
            .vexpand(true)
            .child(&background)
            .build();
        // The offload path hides it and stacks a GraphicsOffload widget.
        add_media_layer(&overlay, &gl_area, true);
        let software_picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .hexpand(true)
            .vexpand(true)
            .visible(false)
            .build();
        add_media_layer(&overlay, &software_picture, true);
        Self {
            background,
            overlay,
            gl_area,
            software_picture,
            mpv: Rc::default(),
            backend: Rc::default(),
            start: VideoStart::default(),
        }
    }

    /// When `host` realizes, pick the best video backend, bring up mpv and
    /// wire the render path. `host` is the mountable content, not a window:
    /// the GL backend needs only a `gdk::Display` and the widgets here.
    pub(in crate::video::ui) fn wire(&self, host: &impl IsA<gtk::Widget>, options: ScreenOptions) {
        let main_overlay = self.overlay.clone();
        let gl_area = self.gl_area.clone();
        let software = SoftwareDrawing::new(&self.software_picture, &options.notice);
        let fast_render_context_slot = FastRenderContextSlot::default();
        let mpv = self.mpv.clone();
        let video_backend = self.backend.clone();
        let video_start = self.start.clone();
        host.connect_realize(move |realized_widget| {
            // Realize can fire again after an unrealize; bring mpv up only once.
            if mpv.borrow().is_some() {
                return;
            }
            let mpv_backend = match MpvBackend::new(
                options.events.clone(),
                &options.custom_mpv_options,
                &options.audio_output,
            ) {
                Ok(backend) => Arc::new(backend),
                Err(e) => {
                    error!("video: failed to init mpv: {e}");
                    (options.failed)(i18n(
                        "The playback engine could not start. Check mpv Options in Settings → Advanced, then reopen the player.",
                    ));
                    return;
                }
            };
            (options.prepare)(&mpv_backend);
            mpv.replace(Some(mpv_backend.clone()));

        // "sw" never touches GL, so video plays where GL is not viable, such as
        // a VM without it. The GL paths come to the same on a render-context
        // error (see `wire_render`).
        if options.render_mode == "sw" {
            log::info!("video: render-mode=sw, drawing in memory");
            draw_in_memory(&mpv_backend, &gl_area, &software);
            return;
        }
        let display = WidgetExt::display(realized_widget);
        let mut selected_video_backend =
            video_surface::install_best_backend(&display, &main_overlay, &gl_area, "Player");
        if options.render_mode == "gl" && matches!(selected_video_backend, VideoBackend::Software) {
            gl_area.set_visible(true);
            selected_video_backend = VideoBackend::GlArea;
        }
        // The idle background covers the GL area already; the offload widget
        // that comes in its place takes the same cover.
        if let VideoBackend::Offload(renderer) = &selected_video_backend {
            renderer.widget().set_opacity(gl_area.opacity());
        }
        video_backend.replace(Some(selected_video_backend));
        // Held by the shell, which the widgets do not own; weak all the same,
        // so a window closed before anything played lets mpv go.
        let start = {
            let mpv_backend = Arc::downgrade(&mpv_backend);
            let gl_area = gl_area.downgrade();
            let main_overlay = main_overlay.downgrade();
            let fast_render_context_slot = fast_render_context_slot.clone();
            let software = software.clone();
            let video_backend = video_backend.clone();
            move || {
                let (Some(mpv_backend), Some(gl_area), Some(main_overlay)) = (
                    mpv_backend.upgrade(),
                    gl_area.upgrade(),
                    main_overlay.upgrade(),
                ) else {
                    return;
                };
                wire_render(
                    &mpv_backend,
                    &gl_area,
                    &main_overlay,
                    &fast_render_context_slot,
                    &software,
                    &video_backend,
                );
            }
        };
        video_start.replace(Some(Box::new(start)));
    });
    }
}

/// Wire the mpv render path of the backend chosen for this screen.
fn wire_render(
    mpv: &Arc<MpvBackend>,
    gl_area: &gtk::GLArea,
    main_overlay: &gtk::Overlay,
    fast_render_context_slot: &FastRenderContextSlot,
    software: &Rc<SoftwareDrawing>,
    video_backend: &Rc<RefCell<Option<VideoBackend>>>,
) {
    if matches!(*video_backend.borrow(), Some(VideoBackend::Software)) {
        draw_by_need(mpv, gl_area, fast_render_context_slot, software);
        return;
    }
    let is_offload = video_backend
        .borrow()
        .as_ref()
        .is_some_and(VideoBackend::is_offload);
    if is_offload {
        // This callback is stored inside `fast_render_context_slot`, so it must not capture
        // `fast_render_context_slot` strongly. Otherwise the offload path keeps the render
        // context, video backend, overlay, and mpv backend alive after the host
        // window is closed.
        let render_frame_callback = {
            let video_backend = Rc::downgrade(video_backend);
            let fast_render_context_slot = Rc::downgrade(fast_render_context_slot);
            let overlay = main_overlay.downgrade();
            move || {
                let (Some(video_backend), Some(fast_render_context_slot), Some(overlay)) = (
                    video_backend.upgrade(),
                    fast_render_context_slot.upgrade(),
                    overlay.upgrade(),
                ) else {
                    return;
                };
                let fast_context_borrow = fast_render_context_slot.borrow();
                let Some(fast_render_context) = fast_context_borrow.as_ref() else {
                    return;
                };
                video_surface::request_offload_render(
                    video_backend.borrow().as_ref(),
                    fast_render_context,
                    &overlay,
                );
            }
        };
        match video_surface::create_render_context(
            mpv,
            video_backend.borrow().as_ref(),
            gl_area,
            "Player",
            render_frame_callback,
        ) {
            Ok(fast_render_context) => {
                fast_render_context_slot.replace(Some(fast_render_context));
            }
            Err(e) => {
                error!("video: offload render context failed: {e}; trying software fallback");
                if let Some(VideoBackend::Offload(renderer)) = video_backend.borrow().as_ref() {
                    renderer.widget().set_visible(false);
                }
                draw_in_memory(mpv, gl_area, software);
            }
        }
        // `create_render_context` makes the offload renderer's GL context current
        // to build the mpv render context but does not release it; leaving it
        // current on the main thread collides with GTK's own GSK GL renderer
        // (frozen UI + no video, while audio keeps playing on its own thread).
        gtk::gdk::GLContext::clear_current();
        return;
    }

    wire_glarea(mpv, gl_area, fast_render_context_slot, software);
}

/// Let `gl_area` draw `mpv` once it is realized, which it may already be.
fn wire_glarea(
    mpv: &Arc<MpvBackend>,
    gl_area: &gtk::GLArea,
    fast_render_context_slot: &FastRenderContextSlot,
    software: &Rc<SoftwareDrawing>,
) {
    // It keeps drawing at every snapshot: without that a paused
    // picture that GTK snapshots again shows an older texture of its pool.
    gl_area.set_has_depth_buffer(false);
    gl_area.set_has_stencil_buffer(false);

    {
        // Handler lives on the GLArea and captures only render state; no
        // ancestor widget capture, so closing the content can tear the tree down.
        let fast_render_context_slot = fast_render_context_slot.clone();
        gl_area.connect_render(move |area, _context| {
            render_glarea_frame(&fast_render_context_slot, area);
            glib::Propagation::Stop
        });
    }
    {
        let mpv = mpv.clone();
        let fast_render_context_slot = fast_render_context_slot.clone();
        let software = software.clone();
        gl_area.connect_realize(move |area| {
            ensure_glarea_context(&mpv, area, &fast_render_context_slot, &software);
        });
    }
    gl_area.connect_resize(|area, _, _| area.queue_render());
    if gl_area.is_realized() {
        ensure_glarea_context(mpv, gl_area, fast_render_context_slot, software);
    }
}

/// Create the GLArea-path render context once (GL must be current → realize).
/// Where GL is unavailable the context creation fails and mpv draws in memory.
fn ensure_glarea_context(
    mpv: &Arc<MpvBackend>,
    gl_area: &gtk::GLArea,
    fast_render_context_slot: &FastRenderContextSlot,
    software: &Rc<SoftwareDrawing>,
) {
    if fast_render_context_slot.borrow().is_some() || software.is_drawing() {
        return;
    }
    match video_surface::create_render_context(mpv, None, gl_area, "Player GLArea", || {}) {
        Ok(fast_render_context) => {
            fast_render_context_slot.replace(Some(fast_render_context));
        }
        Err(e) => {
            error!("video: GLArea render context failed: {e}; drawing in memory");
            draw_in_memory(mpv, gl_area, software);
        }
    }
}

/// Draw `mpv` in memory from here on, turning the frames that ask for it.
fn draw_in_memory(mpv: &Arc<MpvBackend>, gl_area: &gtk::GLArea, software: &Rc<SoftwareDrawing>) {
    gl_area.set_visible(false);
    software.start(mpv);
    let changes = mpv.drawing_changes();
    let mpv = Arc::downgrade(mpv);
    glib::spawn_future_local(async move {
        while changes.recv().await.is_ok() {
            let Some(mpv) = mpv.upgrade() else {
                break;
            };
            mpv.turn_frames();
        }
    });
}

/// No graphics card draws: mpv draws in memory, a third of the work of OpenGL
/// done by the processor, and with OpenGL only while the picture needs it. A
/// file that began with OpenGL keeps it, so a control passing by its normal
/// value does not stop the picture.
fn draw_by_need(
    mpv: &Arc<MpvBackend>,
    gl_area: &gtk::GLArea,
    fast_render_context_slot: &FastRenderContextSlot,
    software: &Rc<SoftwareDrawing>,
) {
    mpv.decode_on_processor();
    wire_glarea(mpv, gl_area, fast_render_context_slot, software);
    if mpv.needs_gl() {
        show_glarea(mpv, gl_area, fast_render_context_slot, software);
    } else {
        software.start(mpv);
    }

    let changes = mpv.drawing_changes();
    let mpv = Arc::downgrade(mpv);
    let gl_area = gl_area.downgrade();
    let slot = Rc::downgrade(fast_render_context_slot);
    let software = Rc::downgrade(software);
    glib::spawn_future_local(async move {
        let mut drawn_with_gl = String::new();
        let mut gl_fails = false;
        while changes.recv().await.is_ok() {
            let (Some(mpv), Some(gl_area), Some(slot), Some(software)) = (
                mpv.upgrade(),
                gl_area.upgrade(),
                slot.upgrade(),
                software.upgrade(),
            ) else {
                break;
            };
            let Some(file) = mpv.shown_file() else {
                continue;
            };
            if gl_fails {
                mpv.turn_frames();
            } else if mpv.needs_gl() {
                if software.is_drawing() {
                    mpv.keep_video_through(|| {
                        software.stop();
                        show_glarea(&mpv, &gl_area, &slot, &software);
                    });
                    gl_fails = software.is_drawing();
                }
                drawn_with_gl = file;
            } else if !software.is_drawing() && file != drawn_with_gl {
                mpv.keep_video_through(|| {
                    drop(slot.take());
                    gl_area.set_visible(false);
                    software.start(&mpv);
                });
            }
        }
    });
}

/// Show `gl_area`, hidden until then, drawing `mpv`.
fn show_glarea(
    mpv: &Arc<MpvBackend>,
    gl_area: &gtk::GLArea,
    fast_render_context_slot: &FastRenderContextSlot,
    software: &Rc<SoftwareDrawing>,
) {
    gl_area.set_visible(true);
    gl_area.realize();
    ensure_glarea_context(mpv, gl_area, fast_render_context_slot, software);
}

/// Render one mpv frame into the GLArea's framebuffer (fallback path).
fn render_glarea_frame(fast_render_context_slot: &FastRenderContextSlot, gl_area: &gtk::GLArea) {
    let fast_context_borrow = fast_render_context_slot.borrow();
    let Some(fast_render_context) = fast_context_borrow.as_ref() else {
        return;
    };
    // A GTK resize/expose request must redraw even while mpv is paused.
    // Still service update() with the area's GL context current.
    let _ = fast_render_context.has_new_frame();
    gl_area.attach_buffers();
    let mut framebuffer_binding: i32 = 0;
    if let Some(get_integerv) = get_gl_get_integerv() {
        // SAFETY: the cached proc matches `glGetIntegerv`; GL_FRAMEBUFFER_BINDING
        // writes a single i32.
        unsafe { get_integerv(GL_FRAMEBUFFER_BINDING, &raw mut framebuffer_binding) };
    }
    let scale = gl_area.scale_factor();
    fast_render_context.render(
        framebuffer_binding,
        gl_area.width().checked_mul(scale).unwrap_or(0),
        gl_area.height().checked_mul(scale).unwrap_or(0),
        true,
    );
}

/// Connected before the close check that may keep the window open, so a change
/// still inside [`big_media_runtime::saving::VOLUME_SAVE_DELAY`] is part of it.
/// Only a window that closes is unrealized, a host's own reference to it or not.
pub(super) fn wire_close(
    window: &gtk::Window,
    mpv: &Rc<RefCell<Option<Arc<MpvBackend>>>>,
    settings: &Settings,
) {
    let settings = settings.clone();
    let playing = mpv.clone();
    window.connect_close_request(move |_| {
        if let Some(mpv) = playing.borrow().as_ref() {
            settings.put_video_volume_percent(mpv.get_volume());
        }
        glib::Propagation::Proceed
    });
    let mpv = mpv.clone();
    window.connect_unrealize(move |_| {
        if let Some(mpv) = mpv.borrow().as_ref() {
            mpv.save_resume_position();
            mpv.shutdown_audio();
        }
        big_media_runtime::media::playlist::save_metadata_cache();
    });
}
