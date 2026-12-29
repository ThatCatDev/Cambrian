use std::ffi::{CString, c_char, c_void};
use std::io;
use std::mem::size_of;
use std::time::Duration;

use mach2::bootstrap::{bootstrap_look_up, bootstrap_port};
use mach2::kern_return::{KERN_SUCCESS, kern_return_t};
use mach2::mach_port::{
    mach_port_allocate, mach_port_deallocate, mach_port_insert_right, mach_port_mod_refs,
};
use mach2::message::{
    MACH_MSG_PORT_DESCRIPTOR, MACH_MSG_SUCCESS, MACH_MSG_TYPE_COPY_SEND, MACH_MSG_TYPE_MAKE_SEND,
    MACH_MSG_TYPE_MOVE_SEND, MACH_MSGH_BITS, MACH_MSGH_BITS_COMPLEX, MACH_RCV_MSG,
    MACH_RCV_TIMED_OUT, MACH_RCV_TIMEOUT, MACH_SEND_MSG, MACH_SEND_TIMED_OUT, MACH_SEND_TIMEOUT,
    mach_msg, mach_msg_body_t, mach_msg_header_t, mach_msg_port_descriptor_t,
};
use mach2::port::{MACH_PORT_NULL, MACH_PORT_RIGHT_RECEIVE, mach_port_t};
use mach2::traps::mach_task_self;

/// Identifies our messages; anything else arriving on the port is discarded.
const SURFACE_MESSAGE_ID: i32 = 0x5355_5246; // "SURF"

/// How long a send waits for room in the shell's queue before the frame is
/// dropped. A shell that is not keeping up should skip frames, not stall the page.
const SEND_TIMEOUT: Duration = Duration::from_millis(100);

type IOSurfaceRef = *mut c_void;

#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceCreateMachPort(surface: IOSurfaceRef) -> mach_port_t;
    fn IOSurfaceLookupFromMachPort(port: mach_port_t) -> IOSurfaceRef;
    fn IOSurfaceGetWidth(surface: IOSurfaceRef) -> usize;
    fn IOSurfaceGetHeight(surface: IOSurfaceRef) -> usize;
    fn IOSurfaceGetID(surface: IOSurfaceRef) -> u32;
    fn IOSurfaceIsInUse(surface: IOSurfaceRef) -> u8;
    fn IOSurfaceLock(surface: IOSurfaceRef, options: u32, seed: *mut u32) -> kern_return_t;
    fn IOSurfaceUnlock(surface: IOSurfaceRef, options: u32, seed: *mut u32) -> kern_return_t;
    fn IOSurfaceGetBaseAddress(surface: IOSurfaceRef) -> *mut c_void;
    fn IOSurfaceGetBytesPerRow(surface: IOSurfaceRef) -> usize;
    fn IOSurfaceSetValue(surface: IOSurfaceRef, key: *const c_void, value: *const c_void);
    static kIOSurfaceColorSpace: *const c_void;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: *const c_void;
    fn CGColorSpaceCreateWithName(name: *const c_void) -> *const c_void;
    fn CGColorSpaceCopyPropertyList(space: *const c_void) -> *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
    #[cfg(test)]
    fn CFRetain(object: *const c_void) -> *const c_void;
}

unsafe extern "C" {
    fn bootstrap_register2(
        bootstrap: mach_port_t,
        service_name: *const c_char,
        service_port: mach_port_t,
        flags: u64,
    ) -> kern_return_t;
    fn mach_msg_destroy(message: *mut mach_msg_header_t);
}

/// A message carrying one surface: a header and a single port descriptor.
#[repr(C, packed(4))]
struct SurfaceMessage {
    header: mach_msg_header_t,
    body: mach_msg_body_t,
    surface: mach_msg_port_descriptor_t,
}

/// The trailer the kernel appends when asked for the sender's audit token
/// (`mach_msg_audit_trailer_t`). The kernel fills it in, so a sender cannot forge it.
#[repr(C, packed(4))]
struct AuditTrailer {
    trailer_type: u32,
    trailer_size: u32,
    sequence_number: u32,
    security_token: [u32; 2],
    audit_token: [u32; 8],
}

impl AuditTrailer {
    /// Index of the process ID within an audit token.
    const PID_INDEX: usize = 5;

    fn sender_pid(&self) -> Option<u32> {
        let (size, token) = (self.trailer_size, self.audit_token);
        (size as usize >= size_of::<Self>()).then_some(token[Self::PID_INDEX])
    }
}

/// `MACH_RCV_TRAILER_ELEMENTS(MACH_RCV_TRAILER_AUDIT)`: ask for the audit trailer.
const RECEIVE_AUDIT_TRAILER: i32 = 3 << 24;

#[repr(C, packed(4))]
struct ReceivedSurfaceMessage {
    message: SurfaceMessage,
    trailer: AuditTrailer,
}

fn kernel_error(what: &str, code: kern_return_t) -> io::Error {
    io::Error::other(format!("{what} failed with Mach error {code:#x}"))
}

fn timeout_ms(timeout: Duration) -> u32 {
    u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX)
}

/// Whether any process is displaying or otherwise using the surface, which
/// is how a sender learns that a surface it sent earlier can be drawn to again.
///
/// # Safety
///
/// `surface` must be a live `IOSurfaceRef`.
pub unsafe fn surface_in_use(surface: *mut c_void) -> bool {
    // SAFETY: The caller guarantees `surface` is a live IOSurface.
    unsafe { IOSurfaceIsInUse(surface) != 0 }
}

/// A surface received from another process. Releases its reference on drop.
pub struct SharedSurface(IOSurfaceRef);

// SAFETY: IOSurface objects are reference counted and safe to use from any thread.
unsafe impl Send for SharedSurface {}

impl SharedSurface {
    /// The underlying `IOSurfaceRef`, valid for as long as `self` is alive.
    pub fn as_ptr(&self) -> *mut c_void {
        self.0
    }

    /// The surface's system-wide ID.
    pub fn id(&self) -> u32 {
        // SAFETY: `self.0` is a live IOSurface for the lifetime of `self`.
        unsafe { IOSurfaceGetID(self.0) }
    }

    pub fn width(&self) -> usize {
        // SAFETY: as in `id`.
        unsafe { IOSurfaceGetWidth(self.0) }
    }

    pub fn height(&self) -> usize {
        // SAFETY: as in `id`.
        unsafe { IOSurfaceGetHeight(self.0) }
    }

    /// Marks the surface's pixels as sRGB, which is what web content is
    /// drawn in. An untagged surface is shown in the display's own colour
    /// space, which oversaturates colours on wide-gamut screens.
    pub fn tag_as_srgb(&self) {
        /// The sRGB colour space in the form a surface stores, made once.
        static SRGB: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let description = *SRGB.get_or_init(|| {
            // SAFETY: Creating a named system colour space and copying its
            // description; the description is kept for the process's lifetime.
            unsafe {
                let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
                let description = CGColorSpaceCopyPropertyList(space);
                CFRelease(space);
                description as usize
            }
        });
        if description != 0 {
            // SAFETY: The surface is live, and the key and value are valid
            // CoreFoundation objects; the surface retains the value.
            unsafe {
                IOSurfaceSetValue(self.0, kIOSurfaceColorSpace, description as *const c_void)
            };
        }
    }

    /// Reads the four bytes of the pixel at `(x, y)`, counted from the first
    /// row in memory, by mapping the surface into this process. Slow; meant
    /// for tests and diagnostics.
    pub fn read_pixel(&self, x: usize, y: usize) -> Option<[u8; 4]> {
        const READ_ONLY: u32 = 1;
        if x >= self.width() || y >= self.height() {
            return None;
        }
        // SAFETY: The surface is live. Between a successful lock and the
        // unlock, its base address points at `height * bytes_per_row` readable
        // bytes, and `(x, y)` was checked to be inside the surface.
        unsafe {
            if IOSurfaceLock(self.0, READ_ONLY, std::ptr::null_mut()) != KERN_SUCCESS {
                return None;
            }
            let base = IOSurfaceGetBaseAddress(self.0).cast::<u8>();
            let pixel = if base.is_null() {
                None
            } else {
                let offset = y * IOSurfaceGetBytesPerRow(self.0) + x * 4;
                Some(base.add(offset).cast::<[u8; 4]>().read_unaligned())
            };
            IOSurfaceUnlock(self.0, READ_ONLY, std::ptr::null_mut());
            pixel
        }
    }
}

impl Drop for SharedSurface {
    fn drop(&mut self) {
        // SAFETY: `self.0` holds the reference `IOSurfaceLookupFromMachPort` returned.
        unsafe { CFRelease(self.0) }
    }
}

/// The shell's end: receives surfaces sent by one engine process.
pub struct SurfaceReceiver {
    port: mach_port_t,
    /// When set, surfaces from any other process are discarded.
    accepted_sender: Option<u32>,
}

// SAFETY: A Mach port name is an integer valid process-wide, and receiving on
// a port is safe from any single thread at a time, which `&mut`/ownership gives.
unsafe impl Send for SurfaceReceiver {}

impl SurfaceReceiver {
    /// Creates a receiver and returns it with the service name an engine
    /// passes to [`SurfaceSender::connect`]. The name is unguessable, but it
    /// stays registered for the receiver's lifetime, so restrict who may send
    /// with [`Self::accept_only`] once the engine's process ID is known.
    pub fn new() -> io::Result<(Self, String)> {
        let mut random = [0u8; 16];
        io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut random)?;
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let name = format!("browser.surface.{}.{suffix}", std::process::id());
        let c_name = CString::new(name.clone()).map_err(io::Error::other)?;

        // SAFETY: Plain Mach calls on this task's own port namespace. `port`
        // is only used after allocation succeeds, and is released on every
        // error path.
        unsafe {
            let task = mach_task_self();
            let mut port = MACH_PORT_NULL;
            let result = mach_port_allocate(task, MACH_PORT_RIGHT_RECEIVE, &mut port);
            if result != KERN_SUCCESS {
                return Err(kernel_error("allocating a Mach port", result));
            }
            let result = mach_port_insert_right(task, port, port, MACH_MSG_TYPE_MAKE_SEND);
            if result != KERN_SUCCESS {
                mach_port_mod_refs(task, port, MACH_PORT_RIGHT_RECEIVE, -1);
                return Err(kernel_error("creating a send right", result));
            }
            let result = bootstrap_register2(bootstrap_port, c_name.as_ptr(), port, 0);
            // The registration holds its own send right from here on.
            mach_port_deallocate(task, port);
            if result != KERN_SUCCESS {
                mach_port_mod_refs(task, port, MACH_PORT_RIGHT_RECEIVE, -1);
                return Err(kernel_error("registering the surface service", result));
            }
            Ok((
                Self {
                    port,
                    accepted_sender: None,
                },
                name,
            ))
        }
    }

    /// Discards surfaces from every process but `process_id` from now on. The
    /// sender's identity comes from the kernel, not from the message.
    pub fn accept_only(&mut self, process_id: u32) {
        self.accepted_sender = Some(process_id);
    }

    /// Waits up to `timeout` for the next surface. Returns `Ok(None)` when
    /// none arrived in time. Malformed messages and messages from a process
    /// that is not accepted are discarded.
    pub fn receive(&mut self, timeout: Duration) -> io::Result<Option<SharedSurface>> {
        // SAFETY: `buffer` is a properly sized, zeroed receive buffer. The
        // kernel fills it; fields are only trusted after the checks below, and
        // a message failing them is destroyed, which releases any rights it carried.
        unsafe {
            let mut buffer: ReceivedSurfaceMessage = std::mem::zeroed();
            let result = mach_msg(
                &raw mut buffer.message.header,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT | RECEIVE_AUDIT_TRAILER,
                0,
                size_of::<ReceivedSurfaceMessage>() as u32,
                self.port,
                timeout_ms(timeout),
                MACH_PORT_NULL,
            );
            if result == MACH_RCV_TIMED_OUT {
                return Ok(None);
            }
            if result != MACH_MSG_SUCCESS {
                return Err(kernel_error("receiving a surface", result));
            }

            let header = buffer.message.header;
            let descriptor = buffer.message.surface;
            let well_formed = header.msgh_id == SURFACE_MESSAGE_ID
                && header.msgh_bits & MACH_MSGH_BITS_COMPLEX != 0
                && header.msgh_size as usize == size_of::<SurfaceMessage>()
                && buffer.message.body.msgh_descriptor_count == 1
                && u32::from(descriptor.type_) == MACH_MSG_PORT_DESCRIPTOR
                && u32::from(descriptor.disposition) == MACH_MSG_TYPE_MOVE_SEND;
            let accepted = match self.accepted_sender {
                Some(process_id) => buffer.trailer.sender_pid() == Some(process_id),
                None => true,
            };
            if !well_formed || !accepted {
                mach_msg_destroy(&raw mut buffer.message.header);
                return Ok(None);
            }

            let surface = IOSurfaceLookupFromMachPort(descriptor.name);
            mach_port_deallocate(mach_task_self(), descriptor.name);
            // A port that is not a surface yields null; treat it as a bad message.
            Ok((!surface.is_null()).then_some(SharedSurface(surface)))
        }
    }
}

impl Drop for SurfaceReceiver {
    fn drop(&mut self) {
        // SAFETY: `self.port` is the receive right this value allocated.
        // Dropping it destroys the port and any queued messages, and the
        // system then removes the service registration.
        unsafe { mach_port_mod_refs(mach_task_self(), self.port, MACH_PORT_RIGHT_RECEIVE, -1) };
    }
}

#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceCreate(properties: *const c_void) -> IOSurfaceRef;
    static kIOSurfaceWidth: *const c_void;
    static kIOSurfaceHeight: *const c_void;
    static kIOSurfaceBytesPerElement: *const c_void;
    static kIOSurfacePixelFormat: *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDictionaryCreateMutable(
        allocator: *const c_void,
        capacity: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *mut c_void;
    fn CFDictionarySetValue(dictionary: *mut c_void, key: *const c_void, value: *const c_void);
    fn CFNumberCreate(allocator: *const c_void, kind: isize, value: *const c_void)
    -> *const c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
}

/// `kCFNumberSInt32Type`.
const NUMBER_I32: isize = 3;
/// Four bytes a pixel: blue, green, red, alpha (`'BGRA'`).
const FORMAT_BGRA: i32 = i32::from_be_bytes(*b"BGRA");

/// A surface an engine makes for itself, to fill with a painted frame and
/// send to the shell. Releases its reference on drop.
pub struct OwnedSurface {
    surface: IOSurfaceRef,
    width: usize,
    height: usize,
}

impl OwnedSurface {
    /// Makes a surface of `width` by `height` pixels.
    pub fn new(width: usize, height: usize) -> io::Result<Self> {
        let (Ok(wide), Ok(high)) = (i32::try_from(width), i32::try_from(height)) else {
            return Err(io::Error::other("the surface is too large"));
        };
        if wide == 0 || high == 0 {
            return Err(io::Error::other("the surface has no size"));
        }
        // SAFETY: Core Foundation calls with live objects and the system's
        // own callback tables and keys. Each number is released once the
        // dictionary holds it, and the dictionary once the surface is made.
        let surface = unsafe {
            let properties = CFDictionaryCreateMutable(
                std::ptr::null(),
                0,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            let entries = [
                (kIOSurfaceWidth, wide),
                (kIOSurfaceHeight, high),
                (kIOSurfaceBytesPerElement, 4),
                (kIOSurfacePixelFormat, FORMAT_BGRA),
            ];
            for (key, value) in entries {
                let number =
                    CFNumberCreate(std::ptr::null(), NUMBER_I32, (&raw const value).cast());
                CFDictionarySetValue(properties, key, number);
                CFRelease(number);
            }
            let surface = IOSurfaceCreate(properties);
            CFRelease(properties);
            surface
        };
        if surface.is_null() {
            return Err(io::Error::other("the system would not make a surface"));
        }
        Ok(Self {
            surface,
            width,
            height,
        })
    }

    /// The underlying `IOSurfaceRef`, valid while this value lives.
    pub fn as_ptr(&self) -> *mut c_void {
        self.surface
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// Whether the shell, or anything else, still has the surface on screen.
    pub fn in_use(&self) -> bool {
        // SAFETY: The surface is live.
        unsafe { surface_in_use(self.surface) }
    }

    /// Fills the surface from `pixels`: rows of `stride` bytes, of which the
    /// first `width * 4` are a row's pixels, top row first. The surface keeps
    /// them bottom row first, as the shell expects of a surface. Returns
    /// whether `pixels` held a whole frame and it was copied.
    pub fn fill_from_top_down(&mut self, pixels: &[u8], stride: usize) -> bool {
        let row_bytes = self.width * 4;
        if stride < row_bytes || pixels.len() < stride * (self.height - 1) + row_bytes {
            return false;
        }
        // SAFETY: The surface is live. Between a successful lock and the
        // unlock its base address points at `height` rows of
        // `bytes_per_row >= width * 4` writable bytes, and every source row
        // was checked above to lie inside `pixels`.
        unsafe {
            if IOSurfaceLock(self.surface, 0, std::ptr::null_mut()) != KERN_SUCCESS {
                return false;
            }
            let base = IOSurfaceGetBaseAddress(self.surface).cast::<u8>();
            let surface_stride = IOSurfaceGetBytesPerRow(self.surface);
            let ok = !base.is_null() && surface_stride >= row_bytes;
            if ok {
                for row in 0..self.height {
                    let source = pixels.as_ptr().add(row * stride);
                    let target = base.add((self.height - 1 - row) * surface_stride);
                    std::ptr::copy_nonoverlapping(source, target, row_bytes);
                }
            }
            IOSurfaceUnlock(self.surface, 0, std::ptr::null_mut());
            ok
        }
    }

    /// Fills the surface from another one of the same size whose rows run
    /// top row first, such as one a GPU process painted. Returns whether it
    /// was copied.
    ///
    /// # Safety
    ///
    /// `source` must be a live `IOSurfaceRef` of four-byte pixels.
    pub unsafe fn fill_from_surface(&mut self, source: *mut c_void) -> bool {
        const READ_ONLY: u32 = 1;
        // SAFETY: The caller guarantees `source` is live. While it is
        // locked, its base address points at `height` rows of its own
        // `bytes_per_row`, which `fill_from_top_down` checks against.
        unsafe {
            if IOSurfaceGetWidth(source) != self.width || IOSurfaceGetHeight(source) != self.height
            {
                return false;
            }
            if IOSurfaceLock(source, READ_ONLY, std::ptr::null_mut()) != KERN_SUCCESS {
                return false;
            }
            let base = IOSurfaceGetBaseAddress(source).cast::<u8>();
            let stride = IOSurfaceGetBytesPerRow(source);
            let ok = !base.is_null() && {
                let pixels = std::slice::from_raw_parts(base, stride * self.height);
                self.fill_from_top_down(pixels, stride)
            };
            IOSurfaceUnlock(source, READ_ONLY, std::ptr::null_mut());
            ok
        }
    }
}

impl Drop for OwnedSurface {
    fn drop(&mut self) {
        // SAFETY: `self.surface` holds the reference `IOSurfaceCreate` returned.
        unsafe { CFRelease(self.surface) };
    }
}

/// The engine's end: sends surfaces to the shell.
pub struct SurfaceSender {
    port: mach_port_t,
}

impl SurfaceSender {
    /// Connects to the receiver registered under `service_name`.
    pub fn connect(service_name: &str) -> io::Result<Self> {
        let c_name = CString::new(service_name).map_err(io::Error::other)?;
        let mut port = MACH_PORT_NULL;
        // SAFETY: `c_name` is a valid C string and `port` a valid out-pointer.
        let result = unsafe { bootstrap_look_up(bootstrap_port, c_name.as_ptr(), &mut port) };
        if result != KERN_SUCCESS {
            return Err(kernel_error("looking up the surface service", result));
        }
        Ok(Self { port })
    }

    /// Sends a surface. Returns `Ok(false)` if the shell's queue stayed full
    /// and the frame was dropped.
    ///
    /// # Safety
    ///
    /// `surface` must be a live `IOSurfaceRef`.
    pub unsafe fn send(&self, surface: *mut c_void) -> io::Result<bool> {
        // SAFETY: The caller guarantees `surface` is a live IOSurface. The
        // message is fully initialised and its size matches `msgh_size`. If
        // the send fails the kernel has not taken the surface's port right,
        // so it is released here.
        unsafe {
            let surface_port = IOSurfaceCreateMachPort(surface);
            if surface_port == MACH_PORT_NULL {
                return Err(io::Error::other(
                    "could not create a Mach port for the surface",
                ));
            }
            let mut message = SurfaceMessage {
                header: mach_msg_header_t {
                    msgh_bits: MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, 0) | MACH_MSGH_BITS_COMPLEX,
                    msgh_size: size_of::<SurfaceMessage>() as u32,
                    msgh_remote_port: self.port,
                    msgh_local_port: MACH_PORT_NULL,
                    msgh_voucher_port: MACH_PORT_NULL,
                    msgh_id: SURFACE_MESSAGE_ID,
                },
                body: mach_msg_body_t {
                    msgh_descriptor_count: 1,
                },
                surface: mach_msg_port_descriptor_t::new(surface_port, MACH_MSG_TYPE_MOVE_SEND),
            };
            let result = mach_msg(
                &raw mut message.header,
                MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                size_of::<SurfaceMessage>() as u32,
                0,
                MACH_PORT_NULL,
                timeout_ms(SEND_TIMEOUT),
                MACH_PORT_NULL,
            );
            if result == MACH_MSG_SUCCESS {
                return Ok(true);
            }
            mach_port_deallocate(mach_task_self(), surface_port);
            if result == MACH_SEND_TIMED_OUT {
                Ok(false)
            } else {
                Err(kernel_error("sending a surface", result))
            }
        }
    }
}

impl Drop for SurfaceSender {
    fn drop(&mut self) {
        // SAFETY: `self.port` is the send right `bootstrap_look_up` returned.
        unsafe { mach_port_deallocate(mach_task_self(), self.port) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates a 32-bit BGRA surface whose first pixel is `first_pixel`.
    fn create_surface(width: i32, height: i32, first_pixel: [u8; 4]) -> SharedSurface {
        let surface = OwnedSurface::new(width as usize, height as usize).unwrap();
        // SAFETY: The surface is live and, while locked, its base address
        // points at its first pixel. The reference taken for the returned
        // value is released when that value is dropped.
        unsafe {
            assert_eq!(
                IOSurfaceLock(surface.as_ptr(), 0, std::ptr::null_mut()),
                KERN_SUCCESS
            );
            IOSurfaceGetBaseAddress(surface.as_ptr())
                .cast::<[u8; 4]>()
                .write_unaligned(first_pixel);
            IOSurfaceUnlock(surface.as_ptr(), 0, std::ptr::null_mut());
            CFRetain(surface.as_ptr());
            SharedSurface(surface.as_ptr())
        }
    }

    #[test]
    fn a_frame_fills_a_surface_bottom_row_first() {
        // Two rows of two pixels with two bytes of padding after each row.
        let frame = [
            1, 1, 1, 255, 2, 2, 2, 255, 0, 0, //
            3, 3, 3, 255, 4, 4, 4, 255, 0, 0,
        ];
        let mut surface = OwnedSurface::new(2, 2).unwrap();
        assert!(surface.fill_from_top_down(&frame, 10));
        // Too short to be a frame of this size: left alone.
        assert!(!surface.fill_from_top_down(&frame[..12], 10));

        let mut copy = OwnedSurface::new(2, 2).unwrap();
        // SAFETY: `surface` is live. Its rows now run bottom first, so
        // copying it as if they ran top first turns it over again.
        assert!(unsafe { copy.fill_from_surface(surface.as_ptr()) });

        let read = |surface: &OwnedSurface, x, y| {
            // SAFETY: The surface is live; the extra reference is released
            // when the reader is dropped.
            let reader = unsafe {
                CFRetain(surface.as_ptr());
                SharedSurface(surface.as_ptr())
            };
            reader.read_pixel(x, y).unwrap()
        };
        assert_eq!(read(&surface, 0, 0), [3, 3, 3, 255]);
        assert_eq!(read(&surface, 1, 1), [2, 2, 2, 255]);
        assert_eq!(read(&copy, 0, 0), [1, 1, 1, 255]);
        assert_eq!(read(&copy, 1, 1), [4, 4, 4, 255]);
    }

    #[test]
    fn a_sent_surface_arrives_as_the_same_surface() {
        let (mut receiver, name) = SurfaceReceiver::new().unwrap();
        let sender = SurfaceSender::connect(&name).unwrap();
        let surface = create_surface(8, 4, [10, 20, 30, 255]);

        assert!(unsafe { sender.send(surface.as_ptr()) }.unwrap());
        let received = receiver
            .receive(Duration::from_secs(5))
            .unwrap()
            .expect("a surface");

        assert_eq!(received.id(), surface.id());
        assert_eq!((received.width(), received.height()), (8, 4));
        assert_eq!(received.read_pixel(0, 0), Some([10, 20, 30, 255]));
        assert_eq!(received.read_pixel(8, 0), None);
    }

    #[test]
    fn receive_times_out_when_nothing_was_sent() {
        let (mut receiver, _name) = SurfaceReceiver::new().unwrap();
        assert!(
            receiver
                .receive(Duration::from_millis(10))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn surfaces_from_a_process_that_is_not_accepted_are_discarded() {
        let (mut receiver, name) = SurfaceReceiver::new().unwrap();
        let sender = SurfaceSender::connect(&name).unwrap();
        let surface = create_surface(2, 2, [1, 2, 3, 4]);

        // Some other process ID: this test's own sends must be thrown away.
        receiver.accept_only(std::process::id() + 1);
        assert!(unsafe { sender.send(surface.as_ptr()) }.unwrap());
        assert!(
            receiver
                .receive(Duration::from_millis(200))
                .unwrap()
                .is_none()
        );

        receiver.accept_only(std::process::id());
        assert!(unsafe { sender.send(surface.as_ptr()) }.unwrap());
        assert!(receiver.receive(Duration::from_secs(5)).unwrap().is_some());
    }

    #[test]
    fn the_service_name_is_gone_once_the_receiver_is_dropped() {
        let (receiver, name) = SurfaceReceiver::new().unwrap();
        assert!(SurfaceSender::connect(&name).is_ok());
        drop(receiver);
        // The system removes the name shortly after the port dies, not at once.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while SurfaceSender::connect(&name).is_ok() {
            assert!(
                std::time::Instant::now() < deadline,
                "the service name was never removed"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_full_queue_drops_the_frame_instead_of_blocking() {
        let (_receiver, name) = SurfaceReceiver::new().unwrap();
        let sender = SurfaceSender::connect(&name).unwrap();
        let surface = create_surface(2, 2, [0; 4]);

        // Nothing is receiving, so the port's small queue fills up.
        let delivered: Vec<bool> = (0..32)
            .map(|_| unsafe { sender.send(surface.as_ptr()) }.unwrap())
            .collect();
        assert_eq!(delivered.first(), Some(&true));
        assert_eq!(delivered.last(), Some(&false));
    }
}
