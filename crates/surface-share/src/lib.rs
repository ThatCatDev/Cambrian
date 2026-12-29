//! Passes GPU surfaces from a content-engine process to the shell.
//!
//! On macOS a surface is an `IOSurface`. One process cannot look up another's
//! surface by ID unless the surface is created "global", which would let every
//! program on the machine read page pixels. Instead the engine sends a Mach
//! port right for each surface to a port only the shell can receive on.
//!
//! The shell creates a [`SurfaceReceiver`] and gives its service name to the
//! engine it starts; the engine connects a [`SurfaceSender`] to that name.

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::{OwnedSurface, SharedSurface, SurfaceReceiver, SurfaceSender, surface_in_use};
