//! Tells when files change, with FSEvents.

use objc2_core_foundation::{CFArray, CFRetained, CFString};
use std::collections::BTreeSet;
use std::ffi::{CStr, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

type Stream = *mut c_void;
type Callback =
    extern "C" fn(*const c_void, *mut c_void, usize, *const *const c_char, *const u32, *const u64);

#[repr(C)]
struct Context {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    describe: *const c_void,
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: *const c_void,
        callback: Callback,
        context: *const Context,
        paths: *const c_void,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> Stream;
    fn FSEventStreamSetDispatchQueue(s: Stream, queue: *mut c_void);
    fn FSEventStreamStart(s: Stream) -> u8;
    fn FSEventStreamStop(s: Stream);
    fn FSEventStreamInvalidate(s: Stream);
    fn FSEventStreamRelease(s: Stream);
}

const SINCE_NOW: u64 = u64::MAX;
const NO_DEFER: u32 = 2;
const FILE_EVENTS: u32 = 16;

type Notify = Box<dyn Fn(Vec<PathBuf>) + Send + Sync>;

pub struct Watcher {
    stream: Stream,
    folders: BTreeSet<PathBuf>,
    notify: Box<Notify>,
}

extern "C" fn changed(
    _: *const c_void,
    info: *mut c_void,
    count: usize,
    paths: *const *const c_char,
    _: *const u32,
    _: *const u64,
) {
    // Safety: `info` is the function of a watcher that is still alive, and the
    // system passes `count` paths.
    let (notify, paths) = unsafe { (&*info.cast::<Notify>(), std::slice::from_raw_parts(paths, count)) };
    let path = |p: &*const c_char| {
        let bytes = unsafe { CStr::from_ptr(*p) }.to_bytes();
        PathBuf::from(std::ffi::OsStr::from_bytes(bytes.strip_suffix(b"/").unwrap_or(bytes)))
    };
    notify(paths.iter().map(path).collect());
}

impl Watcher {
    /// `notify` runs on the main thread.
    pub fn new(notify: Notify) -> Watcher {
        Watcher { stream: null_mut(), folders: BTreeSet::new(), notify: Box::new(notify) }
    }

    pub fn watch(&mut self, folders: BTreeSet<PathBuf>) {
        if folders == self.folders {
            return;
        }
        self.stop();
        self.folders = folders;
        let paths: Vec<CFRetained<CFString>> = self
            .folders
            .iter()
            .filter(|p| p.is_dir())
            .map(|p| CFString::from_str(&p.to_string_lossy()))
            .collect();
        if paths.is_empty() {
            return;
        }
        let list = CFArray::from_retained_objects(&paths);
        let info = (&raw const *self.notify).cast_mut().cast();
        let context = Context { version: 0, info, retain: null(), release: null(), describe: null() };
        // Safety: the list lives until the stream has copied it, and the
        // function until the stream is stopped.
        unsafe {
            let list = CFRetained::as_ptr(&list).as_ptr().cast_const().cast();
            let flags = NO_DEFER | FILE_EVENTS;
            self.stream = FSEventStreamCreate(null(), changed, &context, list, SINCE_NOW, 0.15, flags);
            if !self.stream.is_null() {
                let main = dispatch2::DispatchQueue::main();
                FSEventStreamSetDispatchQueue(self.stream, std::ptr::from_ref(main).cast_mut().cast());
                FSEventStreamStart(self.stream);
            }
        }
    }

    fn stop(&mut self) {
        if !self.stream.is_null() {
            // Safety: the stream was started above and is not used again.
            unsafe {
                FSEventStreamStop(self.stream);
                FSEventStreamInvalidate(self.stream);
                FSEventStreamRelease(self.stream);
            }
            self.stream = null_mut();
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop();
    }
}
