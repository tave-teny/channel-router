//! The app's own virtual device on macOS, "Channel Router".
//!
//! The driver in `driver/` publishes the device only while an app holds it: the app
//! sets the "acquired" property of the driver's box to 1 and repeats that every
//! second. When the app lets go, or stops repeating because it quit or crashed, the
//! driver takes the device away again.
//!
//! On other systems nothing here does anything.

/// Name of the device, as other apps show it.
pub const DEVICE_NAME: &str = "Channel Router";

/// True when the name is the app's own virtual device.
pub fn is_own_device(name: &str) -> bool {
    name == DEVICE_NAME
}

/// Keeps the device present for as long as it lives.
pub struct Holder {
    #[cfg(target_os = "macos")]
    stop: Option<std::sync::mpsc::Sender<()>>,
    #[cfg(target_os = "macos")]
    thread: Option<std::thread::JoinHandle<()>>,
    /// Another holder had the device first.
    #[cfg(target_os = "macos")]
    shared: bool,
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::Holder;

    pub fn installed() -> bool {
        false
    }

    impl Holder {
        pub fn start() -> Option<Holder> {
            None
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use super::{Holder, DEVICE_NAME};

    /// Identifies the driver's box. Set by the driver's build options.
    const BOX_UID: &str = "Channel Router_UID";
    /// How often the driver is told that the app is still there. The driver waits
    /// four seconds before it gives up on the app.
    const KEEP_ALIVE: Duration = Duration::from_secs(1);
    /// How long to wait for the device to show up after acquiring it.
    const APPEAR_TIMEOUT: Duration = Duration::from_secs(3);

    type ObjectId = u32;
    type Status = i32;

    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }

    const fn fourcc(code: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*code)
    }

    const SYSTEM_OBJECT: ObjectId = 1;
    const SCOPE_GLOBAL: u32 = fourcc(b"glob");
    const HARDWARE_BOX_LIST: u32 = fourcc(b"box#");
    const HARDWARE_DEVICES: u32 = fourcc(b"dev#");
    const BOX_UID_PROPERTY: u32 = fourcc(b"buid");
    const BOX_ACQUIRED: u32 = fourcc(b"bxon");
    const OBJECT_NAME: u32 = fourcc(b"lnam");
    const UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectGetPropertyDataSize(
            object: ObjectId, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: *mut u32,
        ) -> Status;
        fn AudioObjectGetPropertyData(
            object: ObjectId, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: *mut u32,
            data: *mut c_void,
        ) -> Status;
        fn AudioObjectSetPropertyData(
            object: ObjectId, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: u32,
            data: *const c_void,
        ) -> Status;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringGetCString(string: *const c_void, buffer: *mut u8, size: isize, encoding: u32) -> u8;
        fn CFRelease(object: *const c_void);
    }

    fn global(selector: u32) -> Address {
        Address { selector, scope: SCOPE_GLOBAL, element: 0 }
    }

    /// Reads a property that is a list of object IDs.
    fn object_list(object: ObjectId, selector: u32) -> Vec<ObjectId> {
        let address = global(selector);
        let mut size = 0u32;
        unsafe {
            if AudioObjectGetPropertyDataSize(object, &address, 0, std::ptr::null(), &mut size) != 0 {
                return vec![];
            }
            let mut ids = vec![0 as ObjectId; size as usize / size_of::<ObjectId>()];
            if AudioObjectGetPropertyData(object, &address, 0, std::ptr::null(), &mut size, ids.as_mut_ptr().cast()) != 0 {
                return vec![];
            }
            ids.truncate(size as usize / size_of::<ObjectId>());
            ids
        }
    }

    /// Reads a property that is a string.
    fn string(object: ObjectId, selector: u32) -> Option<String> {
        let address = global(selector);
        let mut cf: *const c_void = std::ptr::null();
        let mut size = size_of::<*const c_void>() as u32;
        unsafe {
            let status = AudioObjectGetPropertyData(object, &address, 0, std::ptr::null(), &mut size, (&raw mut cf).cast());
            if status != 0 || cf.is_null() {
                return None;
            }
            let mut buffer = [0u8; 256];
            let ok = CFStringGetCString(cf, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) != 0;
            CFRelease(cf);
            if !ok {
                return None;
            }
            let end = buffer.iter().position(|&b| b == 0)?;
            String::from_utf8(buffer[..end].to_vec()).ok()
        }
    }

    /// The driver's box, if the driver is installed and loaded.
    fn find_box() -> Option<ObjectId> {
        object_list(SYSTEM_OBJECT, HARDWARE_BOX_LIST)
            .into_iter()
            .find(|&id| string(id, BOX_UID_PROPERTY).as_deref() == Some(BOX_UID))
    }

    fn set_acquired(id: ObjectId, acquired: bool) -> bool {
        let value: u32 = acquired.into();
        let address = global(BOX_ACQUIRED);
        unsafe {
            AudioObjectSetPropertyData(id, &address, 0, std::ptr::null(), size_of::<u32>() as u32, (&raw const value).cast()) == 0
        }
    }

    fn is_acquired(id: ObjectId) -> bool {
        let address = global(BOX_ACQUIRED);
        let mut value = 0u32;
        let mut size = size_of::<u32>() as u32;
        unsafe {
            AudioObjectGetPropertyData(id, &address, 0, std::ptr::null(), &mut size, (&raw mut value).cast()) == 0 && value != 0
        }
    }

    fn device_present() -> bool {
        object_list(SYSTEM_OBJECT, HARDWARE_DEVICES)
            .into_iter()
            .any(|id| string(id, OBJECT_NAME).as_deref() == Some(DEVICE_NAME))
    }

    /// True when the driver is installed, whether or not the device is showing.
    pub fn installed() -> bool {
        find_box().is_some()
    }

    impl Holder {
        /// Makes the device appear and keeps it there until the holder is dropped.
        /// Returns once other code can see the device. `None` when the driver is not
        /// installed.
        pub fn start() -> Option<Holder> {
            let id = find_box()?;
            // If another copy of the app already holds the device, leave it to that
            // one to take the device away.
            let shared = is_acquired(id);
            if !set_acquired(id, true) {
                return None;
            }
            let (stop, stopped) = mpsc::channel::<()>();
            let thread = std::thread::Builder::new()
                .name("own-device".into())
                .spawn(move || {
                    let mut id = id;
                    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(KEEP_ALIVE) {
                        // The audio server may have restarted and handed out new IDs.
                        if !set_acquired(id, true) {
                            if let Some(found) = find_box() {
                                id = found;
                                set_acquired(id, true);
                            }
                        }
                    }
                    if !shared {
                        set_acquired(id, false);
                    }
                })
                .ok()?;

            let deadline = Instant::now() + APPEAR_TIMEOUT;
            while !device_present() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(25));
            }
            Some(Holder { stop: Some(stop), thread: Some(thread), shared })
        }
    }

    impl Drop for Holder {
        fn drop(&mut self) {
            // Closing the channel wakes the thread, which releases the device.
            self.stop.take();
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            if self.shared {
                return;
            }
            let deadline = Instant::now() + APPEAR_TIMEOUT;
            while device_present() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

pub use imp::installed;

#[cfg(test)]
mod tests {
    use super::is_own_device;

    #[test]
    fn recognises_only_its_own_device() {
        assert!(is_own_device("Channel Router"));
        assert!(!is_own_device("BlackHole 2ch"));
        assert!(!is_own_device("Channel Router Mirror"));
    }
}
