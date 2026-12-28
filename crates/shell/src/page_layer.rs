//! The native view that shows a page's shared GPU surfaces (macOS).
//!
//! GPUI composites this `NSView` beneath its own content. The view hosts a
//! Core Animation layer whose contents are set to the engine's latest
//! surface, so a frame goes from the engine's GPU memory to the screen
//! without being copied.

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_core_foundation::CGAffineTransform;
use surface_share::SharedSurface;

/// `kCALayerWidthSizable | kCALayerHeightSizable`: follow the parent layer's size.
const FILL_PARENT: u32 = (1 << 1) | (1 << 4);

pub struct PageLayer {
    view: Retained<AnyObject>,
    /// The layer whose contents are the page's surface.
    content: Retained<AnyObject>,
    /// Keeps the surface on screen alive.
    shown: Option<SharedSurface>,
}

impl PageLayer {
    pub fn new() -> Self {
        // SAFETY: Messages to freshly created, live AppKit and Core Animation
        // objects, with argument types matching each method's signature. The
        // shell's views are only ever touched on the main thread.
        unsafe {
            let root: Retained<AnyObject> = msg_send![class!(CALayer), new];
            let content: Retained<AnyObject> = msg_send![class!(CALayer), new];
            let _: () = msg_send![&*content, setAutoresizingMask: FILL_PARENT];
            let _: () = msg_send![&*content, setOpaque: true];
            // Surfaces hold the bottom row of the page first; flip them upright.
            let flip = CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: -1.0,
                tx: 0.0,
                ty: 0.0,
            };
            let _: () = msg_send![&*content, setAffineTransform: flip];
            let _: () = msg_send![&*root, addSublayer: &*content];

            // Setting the layer before `wantsLayer` makes the view host our
            // layer rather than create its own.
            let view: Retained<AnyObject> = msg_send![class!(NSView), new];
            let _: () = msg_send![&*view, setLayer: &*root];
            let _: () = msg_send![&*view, setWantsLayer: true];

            Self {
                view,
                content,
                shown: None,
            }
        }
    }

    /// The `NSView`, for attaching to a GPUI window.
    pub fn view(&self) -> NonNull<c_void> {
        NonNull::from(&*self.view).cast()
    }

    /// Puts a surface on screen, replacing the previous one.
    pub fn show(&mut self, surface: SharedSurface) {
        surface.tag_as_srgb();
        // SAFETY: `content` is a live layer, and an IOSurface is a valid value
        // for a layer's contents. The transaction turns off the implicit
        // cross-fade Core Animation would otherwise run between frames.
        unsafe {
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![class!(CATransaction), setDisableActions: true];
            let contents: *mut AnyObject = surface.as_ptr().cast();
            let _: () = msg_send![&*self.content, setContents: contents];
            let _: () = msg_send![class!(CATransaction), commit];
        }
        // The layer now refers to the new surface; the old one can go.
        self.shown = Some(surface);
    }
}
