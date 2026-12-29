//! What the engine needs of macOS: an application object Chromium accepts,
//! and the surfaces frames are shared with the shell in.

use std::cell::Cell;
use std::io;

use cef::application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol};
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::{DefinedClass, MainThreadMarker, define_class, extern_methods, msg_send};
use objc2_app_kit::{NSApp, NSApplication, NSApplicationActivationPolicy, NSEvent};
use surface_share::{OwnedSurface, SurfaceSender};

#[derive(Default)]
struct Ivars {
    handling_send_event: Cell<Bool>,
}

define_class!(
    /// The application object. Chromium asks it whether an event is being
    /// handled, which a plain `NSApplication` cannot answer.
    #[unsafe(super(NSApplication))]
    #[ivars = Ivars]
    struct EngineApplication;

    impl EngineApplication {
        #[unsafe(method(sendEvent:))]
        unsafe fn send_event(&self, event: &NSEvent) {
            let was = self.ivars().handling_send_event.replace(Bool::YES);
            let _: () = unsafe { msg_send![super(self), sendEvent: event] };
            self.ivars().handling_send_event.set(was);
        }
    }

    unsafe impl CrAppControlProtocol for EngineApplication {
        #[unsafe(method(setHandlingSendEvent:))]
        unsafe fn set_handling_send_event(&self, handling: Bool) {
            self.ivars().handling_send_event.set(handling);
        }
    }

    unsafe impl CrAppProtocol for EngineApplication {
        #[unsafe(method(isHandlingSendEvent))]
        unsafe fn is_handling_send_event(&self) -> Bool {
            self.ivars().handling_send_event.get()
        }
    }

    unsafe impl CefAppProtocol for EngineApplication {}
);

impl EngineApplication {
    extern_methods! {
        #[unsafe(method(sharedApplication))]
        fn shared_application() -> Retained<Self>;
    }
}

/// Makes this process's application object one Chromium accepts. Must run
/// before anything else asks for the application. The engine has no windows
/// of its own, so it stays out of the Dock.
pub fn become_application() {
    let _ = EngineApplication::shared_application();
    if let Some(main_thread) = MainThreadMarker::new() {
        NSApp(main_thread).setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    }
}

/// How many surfaces are kept to paint into. The shell holds on to the one
/// on screen and may not yet have taken up the one before it.
const KEPT: usize = 4;

/// The surfaces frames are copied into and sent to the shell in.
pub struct Surfaces {
    sender: SurfaceSender,
    /// Oldest sent first.
    kept: Vec<OwnedSurface>,
}

impl Surfaces {
    pub fn connect(service: &str) -> io::Result<Self> {
        Ok(Self {
            sender: SurfaceSender::connect(service)?,
            kept: Vec::new(),
        })
    }

    /// Shows a frame of `width` by `height` four-byte pixels, top row first.
    /// Returns whether it reached a surface, even if the shell then had no
    /// room for it; `false` means the pixels must go another way.
    pub fn show(&mut self, pixels: &[u8], width: usize, height: usize) -> bool {
        // Surfaces of another size are from before the page was resized.
        self.kept
            .retain(|surface| surface.width() == width && surface.height() == height);
        // The two sent last may be on screen or about to be; an older one
        // the shell has let go of can be painted again.
        let reusable = self.kept.len().saturating_sub(2);
        let free = self.kept[..reusable]
            .iter()
            .position(|surface| !surface.in_use());
        let mut surface = match free {
            Some(index) => self.kept.remove(index),
            None => {
                if self.kept.len() >= KEPT {
                    self.kept.remove(0);
                }
                match OwnedSurface::new(width, height) {
                    Ok(surface) => surface,
                    Err(_) => return false,
                }
            }
        };
        if !surface.fill_from_top_down(pixels, width * 4) {
            return false;
        }
        // SAFETY: The surface is live, and is kept below for as long as the
        // shell may show it.
        let _ = unsafe { self.sender.send(surface.as_ptr()) };
        self.kept.push(surface);
        true
    }
}
