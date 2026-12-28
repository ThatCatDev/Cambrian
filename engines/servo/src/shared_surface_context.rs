//! A rendering context that draws each frame on the GPU into a surface the
//! shell can display directly, with no pixels copied between the processes.
//!
//! Surfaces hold the bottom row of the page first, as OpenGL draws them; the
//! shell flips them when it shows them.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::Arc;

use dpi::PhysicalSize;
use euclid::Size2D;
use euclid::default::Size2D as UntypedSize2D;
use gleam::gl::{self, Gl};
use servo::{DeviceIntRect, RenderingContext, RgbaImage};
use surface_share::{SurfaceSender, surface_in_use};
use surfman::{
    Adapter, Connection, Context, ContextAttributeFlags, ContextAttributes, Device, Error, GLApi,
    GLVersion, Surface, SurfaceAccess, SurfaceInfo, SurfaceTexture, SurfaceType,
};

/// Surfaces sent this recently are never drawn to again, even if nothing
/// reports using them: the shell may have received one but not shown it yet.
const RECENTLY_SENT: usize = 2;
/// Retired surfaces kept for reuse. Beyond this the oldest are destroyed.
const MAX_RETIRED: usize = 6;

pub struct SharedSurfaceContext {
    gleam_gl: Rc<dyn Gl>,
    glow_gl: Arc<glow::Context>,
    device: RefCell<Device>,
    context: RefCell<Context>,
    size: Cell<PhysicalSize<u32>>,
    sender: SurfaceSender,
    /// Surfaces already sent to the shell, oldest first.
    retired: RefCell<VecDeque<Surface>>,
}

impl SharedSurfaceContext {
    pub fn new(size: PhysicalSize<u32>, sender: SurfaceSender) -> Result<Self, Error> {
        let connection = Connection::new()?;
        let adapter = connection.create_adapter()?;
        let device = connection.create_device(&adapter)?;

        let flags = ContextAttributeFlags::ALPHA
            | ContextAttributeFlags::DEPTH
            | ContextAttributeFlags::STENCIL;
        let gl_api = connection.gl_api();
        let version = match gl_api {
            GLApi::GLES => GLVersion { major: 3, minor: 0 },
            GLApi::GL => GLVersion { major: 3, minor: 2 },
        };
        let descriptor = device.create_context_descriptor(&ContextAttributes { flags, version })?;
        let mut context = device.create_context(&descriptor, None)?;

        // Loading the GL function tables queries the context, so it must be current.
        if let Err(error) = device.make_context_current(&context) {
            let _ = device.destroy_context(&mut context);
            return Err(error);
        }
        // SAFETY: The context is current, and the loader returns addresses
        // from that context's own GL library.
        let (gleam_gl, glow_gl) = unsafe {
            let gleam_gl = match gl_api {
                GLApi::GL => gl::GlFns::load_with(|name| device.get_proc_address(&context, name)),
                GLApi::GLES => {
                    gl::GlesFns::load_with(|name| device.get_proc_address(&context, name))
                }
            };
            let glow_gl =
                glow::Context::from_loader_function(|name| device.get_proc_address(&context, name));
            (gleam_gl, Arc::new(glow_gl))
        };

        let this = Self {
            gleam_gl,
            glow_gl,
            device: RefCell::new(device),
            context: RefCell::new(context),
            size: Cell::new(size),
            sender,
            retired: RefCell::default(),
        };
        let surface = this.create_surface(size)?;
        this.bind(surface)?;
        Ok(this)
    }

    fn create_surface(&self, size: PhysicalSize<u32>) -> Result<Surface, Error> {
        let size = Size2D::new(size.width as i32, size.height as i32);
        self.device.borrow_mut().create_surface(
            &self.context.borrow(),
            SurfaceAccess::GPUOnly,
            SurfaceType::Generic { size },
        )
    }

    fn bind(&self, surface: Surface) -> Result<(), Error> {
        let device = self.device.borrow();
        let context = &mut self.context.borrow_mut();
        device
            .bind_surface_to_context(context, surface)
            .map_err(|(error, mut surface)| {
                let _ = device.destroy_surface(context, &mut surface);
                error
            })
    }

    fn unbind(&self) -> Option<Surface> {
        let device = self.device.borrow();
        device
            .unbind_surface_from_context(&mut self.context.borrow_mut())
            .ok()
            .flatten()
    }

    fn destroy(&self, mut surface: Surface) {
        let device = self.device.borrow();
        let _ = device.destroy_surface(&mut self.context.borrow_mut(), &mut surface);
    }

    fn surface_size(&self, surface: &Surface) -> PhysicalSize<u32> {
        let size = self.device.borrow().surface_info(surface).size;
        PhysicalSize::new(size.width as u32, size.height as u32)
    }

    /// The system surface behind a surfman surface, as an `IOSurfaceRef`.
    fn native_pointer(&self, surface: &Surface) -> *mut c_void {
        let native = self.device.borrow().native_surface(surface);
        // The surfman surface holds its own reference, so the pointer stays
        // valid after `native` (another reference) is dropped here.
        (&raw const *native.0).cast_mut().cast()
    }

    /// Takes a retired surface that is safe to draw to again, or makes a new one.
    fn next_surface(&self) -> Result<Surface, Error> {
        let size = self.size.get();
        let reusable = {
            let retired = self.retired.borrow();
            let candidates = retired.len().saturating_sub(RECENTLY_SENT);
            retired.iter().take(candidates).position(|surface| {
                // SAFETY: The pointer comes from a live surfman surface.
                self.surface_size(surface) == size
                    && !unsafe { surface_in_use(self.native_pointer(surface)) }
            })
        };
        match reusable.and_then(|index| self.retired.borrow_mut().remove(index)) {
            Some(surface) => Ok(surface),
            None => self.create_surface(size),
        }
    }

    fn retire(&self, surface: Surface) {
        self.retired.borrow_mut().push_back(surface);
        while self.retired.borrow().len() > MAX_RETIRED {
            // Destroying drops only this process's reference; a surface the
            // shell still shows stays alive until the shell lets go of it.
            let oldest = self.retired.borrow_mut().pop_front();
            if let Some(oldest) = oldest {
                self.destroy(oldest);
            }
        }
    }

    fn framebuffer(&self) -> u32 {
        let device = self.device.borrow();
        device
            .context_surface_info(&self.context.borrow())
            .ok()
            .flatten()
            .and_then(|info| info.framebuffer_object)
            .map_or(0, |framebuffer| framebuffer.0.into())
    }
}

impl Drop for SharedSurfaceContext {
    fn drop(&mut self) {
        if let Some(surface) = self.unbind() {
            self.destroy(surface);
        }
        let retired = std::mem::take(&mut *self.retired.borrow_mut());
        for surface in retired {
            self.destroy(surface);
        }
        let _ = self
            .device
            .borrow()
            .destroy_context(&mut self.context.borrow_mut());
    }
}

impl RenderingContext for SharedSurfaceContext {
    fn prepare_for_rendering(&self) {
        self.gleam_gl
            .bind_framebuffer(gl::FRAMEBUFFER, self.framebuffer());
    }

    fn read_to_image(&self, source_rectangle: DeviceIntRect) -> Option<RgbaImage> {
        let (width, height) = (source_rectangle.width(), source_rectangle.height());
        if width <= 0 || height <= 0 {
            return None;
        }
        self.gleam_gl
            .bind_framebuffer(gl::FRAMEBUFFER, self.framebuffer());
        // GL counts rows from the bottom; the rectangle and the image count from the top.
        let bottom = self.size.get().height as i32 - source_rectangle.max.y;
        let pixels = self.gleam_gl.read_pixels(
            source_rectangle.min.x,
            bottom,
            width,
            height,
            gl::RGBA,
            gl::UNSIGNED_BYTE,
        );
        let row = width as usize * 4;
        let flipped: Vec<u8> = pixels.chunks_exact(row).rev().flatten().copied().collect();
        RgbaImage::from_raw(width as u32, height as u32, flipped)
    }

    fn size(&self) -> PhysicalSize<u32> {
        self.size.get()
    }

    fn resize(&self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 || self.size.get() == size {
            return;
        }
        self.size.set(size);
        if let Some(old) = self.unbind() {
            self.destroy(old);
        }
        // Retired surfaces of the old size can never be reused.
        let retired = std::mem::take(&mut *self.retired.borrow_mut());
        for surface in retired {
            self.destroy(surface);
        }
        match self.create_surface(size) {
            Ok(surface) => {
                if let Err(error) = self.bind(surface) {
                    eprintln!("could not bind a surface of {size:?}: {error:?}");
                }
            }
            Err(error) => eprintln!("could not create a surface of {size:?}: {error:?}"),
        }
    }

    /// Hands the finished frame to the shell and starts drawing into another surface.
    fn present(&self) {
        // The shell reads the surface from another process, so every drawing
        // command must have been submitted before it is told about the frame.
        self.gleam_gl.flush();

        let next = match self.next_surface() {
            Ok(next) => next,
            Err(error) => {
                // Keep drawing into the current surface rather than lose the context's target.
                eprintln!("could not get a surface for the next frame: {error:?}");
                return;
            }
        };
        let Some(finished) = self.unbind() else {
            self.destroy(next);
            return;
        };
        if let Err(error) = self.bind(next) {
            eprintln!("could not bind the next frame's surface: {error:?}");
        }

        // SAFETY: The pointer comes from `finished`, a live surfman surface.
        if let Err(error) = unsafe { self.sender.send(self.native_pointer(&finished)) } {
            eprintln!("could not send a frame to the shell: {error}");
        }
        self.retire(finished);
    }

    fn make_current(&self) -> Result<(), Error> {
        self.device
            .borrow()
            .make_context_current(&self.context.borrow())
    }

    fn gleam_gl_api(&self) -> Rc<dyn Gl> {
        self.gleam_gl.clone()
    }

    fn glow_gl_api(&self) -> Arc<glow::Context> {
        self.glow_gl.clone()
    }

    fn create_texture(
        &self,
        surface: Surface,
    ) -> Option<(SurfaceTexture, u32, UntypedSize2D<i32>)> {
        let device = self.device.borrow();
        let SurfaceInfo { size, .. } = device.surface_info(&surface);
        let texture = device
            .create_surface_texture(&mut self.context.borrow_mut(), surface)
            .ok()?;
        let gl_texture = device
            .surface_texture_object(&texture)
            .map_or(0, |texture| texture.0.get());
        Some((texture, gl_texture, size))
    }

    fn destroy_texture(&self, surface_texture: SurfaceTexture) -> Option<Surface> {
        let device = self.device.borrow();
        device
            .destroy_surface_texture(&mut self.context.borrow_mut(), surface_texture)
            .ok()
    }

    fn connection(&self) -> Option<Connection> {
        Some(self.device.borrow().connection())
    }

    fn adapter(&self) -> Option<Adapter> {
        Some(self.device.borrow().adapter())
    }
}
