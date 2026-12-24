//! Zero-allocation render context wrapping the mpv render C API directly.
//! Uses stack-allocated render params for the hot frame path.

use std::ffi::{CStr, c_void};
use std::sync::Arc;

use super::MpvBackend;
use super::gl_proc_address::{gl_function, gl_proc_address};

// A sized allocation provides a stable C userdata pointer to the trait object.
// Callbacks can execute on mpv threads; never capture GTK objects directly.
struct UpdateCallback(Box<dyn Fn() + Send + Sync>);

/// Makes the creation GL context current around every render/teardown call.
type ContextScope = Box<dyn Fn(&mut dyn FnMut())>;

use crate::error::{Error, Result};

const END_OF_PARAMS: mpv_sys::mpv_render_param = mpv_sys::mpv_render_param {
    type_: 0,
    data: std::ptr::null_mut(),
};

/// Client API 2.7 lets the program choose the renderer, and draws with
/// `gpu-next` when it does not. Ours is `gpu`: `sharpen` and the picture
/// profiles are written for it.
const RENDERER_CHOICE_API: std::ffi::c_ulong = (2 << 16) | 7;
/// `render.h` of client API 2.7; the bindings are older.
const MPV_RENDER_PARAM_RENDERER: mpv_sys::mpv_render_param_type = 23;

pub struct FastRenderContext {
    render_context: *mut mpv_sys::mpv_render_context,
    update_callback: Option<Box<UpdateCallback>>,
    // Dropped after the C render context, including when a widget owns the
    // last reference. Raw unsafe constructors leave this unset.
    owner: Option<Arc<MpvBackend>>,
    context_scope: Option<ContextScope>,
}

// !Send / !Sync: rendering and destruction belong to the thread
// owning the current GL context. The raw C handle must not bypass GTK affinity.

impl FastRenderContext {
    /// # Safety
    /// `mpv` must be valid, non-null and outlive the returned context. The exact
    /// creation GL context must be current for every call and destruction unless
    /// the GTK integration installs a context scope before exposing this wrapper.
    ///
    /// # Errors
    ///
    /// mpv cannot create the OpenGL render context.
    pub unsafe fn new(mpv: *mut mpv_sys::mpv_handle) -> Result<Self> {
        // SAFETY: the caller upholds this function's contract.
        unsafe { Self::new_with_wayland_display(mpv, None, false) }
    }

    /// # Safety
    /// `mpv` must be a valid, non-null mpv handle that outlives the returned
    /// context. `wl_display`, when set, must stay valid for the render context.
    ///
    /// # Errors
    ///
    /// mpv cannot create the OpenGL render context.
    pub unsafe fn new_with_wayland_display(
        mpv: *mut mpv_sys::mpv_handle,
        wl_display: Option<*mut c_void>,
        advanced_control: bool,
    ) -> Result<Self> {
        let init_params = mpv_sys::mpv_opengl_init_params {
            get_proc_address: Some(gl_proc_address_raw),
            get_proc_address_ctx: std::ptr::null_mut(),
        };

        let api_type = b"opengl\0";
        // Advanced control imposes an update-on-every-callback obligation on
        // the embedding application. It is not a shader/quality preset.
        let mut advanced: i32 = i32::from(advanced_control);
        let mut params = [
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr() as *mut c_void,
            },
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: std::ptr::addr_of!(init_params) as *mut c_void,
            },
            // Enable only for an integration that services all render updates.
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_ADVANCED_CONTROL,
                data: std::ptr::addr_of_mut!(advanced).cast(),
            },
            END_OF_PARAMS,
            END_OF_PARAMS,
            END_OF_PARAMS,
        ];
        let mut next = 3;
        if let Some(display) = wl_display {
            params[next] = mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_WL_DISPLAY,
                data: display,
            };
            next += 1;
        }
        // SAFETY: a version query with no preconditions.
        if unsafe { mpv_sys::mpv_client_api_version() } >= RENDERER_CHOICE_API {
            params[next] = mpv_sys::mpv_render_param {
                type_: MPV_RENDER_PARAM_RENDERER,
                data: c"gpu".as_ptr().cast_mut().cast(),
            };
        }

        // SAFETY: the caller's contract; params point into this frame.
        let render_context = unsafe { create_mpv_render_context(mpv, &mut params, "gl") }?;

        Ok(Self {
            render_context,
            update_callback: None,
            owner: None,
            context_scope: None,
        })
    }

    /// Returns 0 on success, negative mpv error code on failure.
    #[inline]
    pub fn render(&self, fbo: i32, width: i32, height: i32, flip_y: bool) -> i32 {
        if width <= 0 || height <= 0 {
            return -4;
        }
        let mut fbo_struct = mpv_sys::mpv_opengl_fbo {
            fbo,
            w: width,
            h: height,
            internal_format: 0, // 0 = unknown: mpv uses the fbo-format option.
        };
        let mut flip_val: i32 = i32::from(flip_y);
        // Never let the core block this call until the frame's target display
        // time: that untimed wait (`vo_libmpv.c`) runs on the GTK main thread,
        // which owns presentation, and stalls the UI until mpv's VO thread
        // flips the page. `video-timing-offset=0` (set with the other init
        // options) keeps A/V sync correct without it, as render.h recommends.
        let mut block_for_target_time: i32 = 0;

        let mut params = [
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_OPENGL_FBO,
                data: std::ptr::addr_of_mut!(fbo_struct).cast(),
            },
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_FLIP_Y,
                data: std::ptr::addr_of_mut!(flip_val).cast(),
            },
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: std::ptr::addr_of_mut!(block_for_target_time).cast(),
            },
            mpv_sys::mpv_render_param {
                type_: 0,
                data: std::ptr::null_mut(),
            },
        ];

        // SAFETY: render_context valid; params valid for the synchronous call duration.
        self.with_current(|| unsafe {
            mpv_sys::mpv_render_context_render(self.render_context, params.as_mut_ptr())
        })
    }

    /// Take the new frame without drawing it, so mpv does not wait for a
    /// picture nobody sees. The next [`Self::render`] draws it.
    pub fn skip_frame(&self) {
        let mut skip: i32 = 1;
        let mut params = [
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_SKIP_RENDERING,
                data: std::ptr::addr_of_mut!(skip).cast(),
            },
            mpv_sys::mpv_render_param {
                type_: 0,
                data: std::ptr::null_mut(),
            },
        ];
        // SAFETY: render_context valid; params valid for the synchronous call.
        let result = self.with_current(|| unsafe {
            mpv_sys::mpv_render_context_render(self.render_context, params.as_mut_ptr())
        });
        if result < 0 {
            log::warn!("mpv did not skip a hidden frame: {result}");
        }
    }

    /// `true` when `render()` would produce a different image.
    #[inline]
    pub fn has_new_frame(&self) -> bool {
        // SAFETY: caller is on the owning render thread with its GL context
        // current, never inside the mpv update callback.
        let flags = self
            .with_current(|| unsafe { mpv_sys::mpv_render_context_update(self.render_context) });
        (flags & u64::from(mpv_sys::mpv_render_update_flag_MPV_RENDER_UPDATE_FRAME)) != 0
    }

    /// Callback fires from an mpv internal thread and must not call the mpv API.
    /// Schedule work on the main thread instead (e.g. `glib::idle_add_once`).
    pub fn set_update_callback<F: Fn() + Send + Sync + 'static>(&mut self, callback: F) {
        // SAFETY: detach before replacing the allocation mpv points to; the
        // new one is owned by self until Drop unregisters it.
        self.with_current(|| unsafe {
            mpv_sys::mpv_render_context_set_update_callback(
                self.render_context,
                None,
                std::ptr::null_mut(),
            );
        });
        let installed = self
            .update_callback
            .insert(Box::new(UpdateCallback(Box::new(callback))));
        let userdata = std::ptr::from_mut(installed.as_mut()).cast();
        // SAFETY: `userdata` points into the box just stored in self, which
        // outlives the registration: Drop or the next call detaches it first.
        self.with_current(|| unsafe {
            mpv_sys::mpv_render_context_set_update_callback(
                self.render_context,
                Some(update_wrapper),
                userdata,
            );
        });
    }

    /// Install the GUI-owned context scope once, before registering callbacks.
    /// The scope must call its action exactly once and restore the prior context.
    pub(super) fn set_context_scope(&mut self, scope: impl Fn(&mut dyn FnMut()) + 'static) {
        self.context_scope = Some(Box::new(scope));
    }

    fn with_current<T>(&self, action: impl FnOnce() -> T) -> T {
        // Both closures and their result live on the stack: no per-frame heap allocation.
        let mut action = Some(action);
        let mut result = None;
        let mut run = || {
            result = Some(action.take().expect("context action called once")());
        };
        if let Some(scope) = &self.context_scope {
            scope(&mut run);
        } else {
            run();
        }
        result.expect("context scope must invoke its action")
    }

    pub(super) fn with_owner(mut self, owner: Arc<MpvBackend>) -> Self {
        self.owner = Some(owner);
        self
    }
}

impl Drop for FastRenderContext {
    fn drop(&mut self) {
        // Keep userdata and core owner alive until native teardown completes.
        // Unregistration itself is performed with the creation context current.
        // SAFETY: render_context came from new() and is freed exactly once here.
        self.with_current(|| unsafe {
            mpv_sys::mpv_render_context_set_update_callback(
                self.render_context,
                None,
                std::ptr::null_mut(),
            );
            mpv_sys::mpv_render_context_free(self.render_context);
        });
        self.update_callback.take();
    }
}

/// Software (CPU) render context, the no-GL fallback. mpv renders each frame
/// into a caller-supplied `bgr0` (B,G,R,unused) byte buffer instead of an FBO,
/// so the player can show video on hosts/compositors without an OpenGL context
/// (e.g. headless software compositors, GL-less VMs). Pairs with
/// `gdk::MemoryFormat::B8g8r8x8`.
pub struct SwRenderContext {
    render_context: *mut mpv_sys::mpv_render_context,
    update_callback: Option<Box<UpdateCallback>>,
    // Dropped after the C render context, including when a widget owns the
    // last reference. Raw unsafe constructors leave this unset.
    owner: Option<Arc<MpvBackend>>,
}

impl SwRenderContext {
    /// # Safety
    /// `mpv` must be a valid, non-null mpv handle that outlives the context.
    ///
    /// # Errors
    ///
    /// mpv cannot create the software render context.
    pub unsafe fn new(mpv: *mut mpv_sys::mpv_handle) -> Result<Self> {
        let api_type = b"sw\0";
        let mut params = [
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr() as *mut c_void,
            },
            mpv_sys::mpv_render_param {
                type_: 0,
                data: std::ptr::null_mut(),
            },
        ];

        // SAFETY: the caller's contract; params point into this frame.
        let render_context = unsafe { create_mpv_render_context(mpv, &mut params, "sw") }?;
        Ok(Self {
            render_context,
            update_callback: None,
            owner: None,
        })
    }

    /// Render the current frame into `buffer` as `bgr0` pixels. `buffer` must be
    /// at least `stride * height` bytes. Returns 0 on success, negative on error.
    #[inline]
    pub fn render_into(&self, buffer: &mut [u8], width: i32, height: i32, stride: usize) -> i32 {
        if !(buffer.as_ptr() as usize).is_multiple_of(4)
            || !super::frame_layout::buffer_fits(width, height, stride, buffer.len())
        {
            return -1;
        }
        let mut size: [i32; 2] = [width, height];
        let format = b"bgr0\0";
        let mut stride_val: usize = stride;
        // See the GL path: the core must not block this call. (Same wait.)
        let mut block_for_target_time: i32 = 0;
        let mut params = [
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_SIZE,
                data: size.as_mut_ptr().cast(),
            },
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_FORMAT,
                data: format.as_ptr() as *mut c_void,
            },
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_STRIDE,
                data: std::ptr::addr_of_mut!(stride_val).cast(),
            },
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_SW_POINTER,
                data: buffer.as_mut_ptr().cast(),
            },
            mpv_sys::mpv_render_param {
                type_: mpv_sys::mpv_render_param_type_MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                data: std::ptr::addr_of_mut!(block_for_target_time).cast(),
            },
            mpv_sys::mpv_render_param {
                type_: 0,
                data: std::ptr::null_mut(),
            },
        ];
        // SAFETY: render_context valid; all param data outlive the synchronous call.
        unsafe { mpv_sys::mpv_render_context_render(self.render_context, params.as_mut_ptr()) }
    }

    /// `true` when a new frame is available to render.
    #[inline]
    pub fn has_new_frame(&self) -> bool {
        // SAFETY: called on the owning render thread, never from the callback.
        let flags = unsafe { mpv_sys::mpv_render_context_update(self.render_context) };
        (flags & u64::from(mpv_sys::mpv_render_update_flag_MPV_RENDER_UPDATE_FRAME)) != 0
    }

    /// Callback fires from an mpv internal thread: schedule work on the main
    /// thread (e.g. `glib::idle_add_once`), never call mpv API from it.
    pub fn set_update_callback<F: Fn() + Send + Sync + 'static>(&mut self, callback: F) {
        // SAFETY: detach first: replacing the Rust allocation while mpv still
        // has its address can leave an in-flight callback reading freed memory.
        unsafe {
            mpv_sys::mpv_render_context_set_update_callback(
                self.render_context,
                None,
                std::ptr::null_mut(),
            );
        }
        let installed = self
            .update_callback
            .insert(Box::new(UpdateCallback(Box::new(callback))));
        let userdata = std::ptr::from_mut(installed.as_mut()).cast();
        // SAFETY: registration can invoke the callback immediately. The
        // allocation is already owned by self and lives until unregistration.
        unsafe {
            mpv_sys::mpv_render_context_set_update_callback(
                self.render_context,
                Some(update_wrapper),
                userdata,
            );
        }
    }

    pub(super) fn with_owner(mut self, owner: Arc<MpvBackend>) -> Self {
        self.owner = Some(owner);
        self
    }
}

impl Drop for SwRenderContext {
    fn drop(&mut self) {
        // SAFETY: unregister before dropping the callback's allocation.
        unsafe {
            mpv_sys::mpv_render_context_set_update_callback(
                self.render_context,
                None,
                std::ptr::null_mut(),
            );
        }
        self.update_callback.take();
        // SAFETY: render_context came from new() and is freed exactly once here.
        unsafe {
            mpv_sys::mpv_render_context_free(self.render_context);
        }
    }
}

/// Create a render context of the `api` named in `params`.
///
/// # Safety
/// `mpv` must be a valid mpv handle, and every pointer in `params`, which ends
/// with a zero entry, must stay valid for this call.
unsafe fn create_mpv_render_context(
    mpv: *mut mpv_sys::mpv_handle,
    params: &mut [mpv_sys::mpv_render_param],
    api: &str,
) -> Result<*mut mpv_sys::mpv_render_context> {
    let mut render_context: *mut mpv_sys::mpv_render_context = std::ptr::null_mut();
    // SAFETY: the caller's contract above.
    let err = unsafe {
        mpv_sys::mpv_render_context_create(&raw mut render_context, mpv, params.as_mut_ptr())
    };
    if err < 0 {
        return Err(Error::mpv(format!(
            "mpv_render_context_create ({api}) failed: {err}"
        )));
    }
    Ok(render_context)
}

/// # Safety
///
/// `userdata` points to the sized allocation retained by its context; the
/// callback is detached before dropping that allocation.
unsafe extern "C" fn update_wrapper(userdata: *mut c_void) {
    // A panic may not cross the C ABI boundary (release uses panic=abort).
    // SAFETY: see the function's contract above.
    let callback = unsafe { &*userdata.cast::<UpdateCallback>() };
    (callback.0)();
}

/// Whether GL runs on NVIDIA's proprietary driver, directly or under zink, from
/// the context's `GL_VENDOR` and `GL_RENDERER`. An NVIDIA GPU on Mesa (NVK) is not.
pub(super) fn is_proprietary_nvidia(vendor: &str, renderer: &str) -> bool {
    vendor.starts_with("NVIDIA") || renderer.contains("(NVIDIA_PROPRIETARY)")
}

/// The current GL context's driver strings, each empty where the driver
/// gives none.
pub(super) struct GlDriver {
    pub(super) vendor: String,
    pub(super) renderer: String,
    pub(super) version: String,
}

/// # Safety
/// A GL context must be current on the calling thread.
pub(super) unsafe fn current_gl_driver() -> GlDriver {
    const GL_VENDOR: u32 = 0x1F00;
    const GL_RENDERER: u32 = 0x1F01;
    const GL_VERSION: u32 = 0x1F02;
    type GetString = unsafe extern "C" fn(u32) -> *const std::ffi::c_char;
    // SAFETY: `glGetString` has this signature.
    let Some(get_string) = (unsafe { gl_function::<GetString>(c"glGetString") }) else {
        return GlDriver {
            vendor: String::new(),
            renderer: String::new(),
            version: String::new(),
        };
    };
    let read = |name| {
        // SAFETY: the caller has a GL context current; GL returns a static
        // NUL-terminated string or null.
        let text = unsafe { get_string(name) };
        if text.is_null() {
            String::new()
        } else {
            // SAFETY: non-null, NUL-terminated, owned by the driver.
            unsafe { std::ffi::CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        }
    };
    GlDriver {
        vendor: read(GL_VENDOR),
        renderer: read(GL_RENDERER),
        version: read(GL_VERSION),
    }
}

/// # Safety
/// `name` is a NUL-terminated string mpv keeps alive for the call.
unsafe extern "C" fn gl_proc_address_raw(
    _ctx: *mut c_void,
    name: *const std::ffi::c_char,
) -> *mut c_void {
    // SAFETY: see the function's contract above.
    gl_proc_address(unsafe { CStr::from_ptr(name) })
}
