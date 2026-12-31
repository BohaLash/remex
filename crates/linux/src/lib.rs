//! The Linux application: windows for Wayland and X11, drawing, fonts and input.
#![cfg(target_os = "linux")]

mod bus;
mod desktop;
pub mod display;
mod dl;
pub mod fonts;
mod keys;
mod memory;
mod picture;
pub mod raster;
mod shell;
mod spelling;
mod tabs;
mod trash;
mod watch;
mod wayland;
mod x11;

pub use shell::{Options, run};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::time::Duration;

/// What desktops know the application by.
pub const APP_ID: &str = "io.github.bohalash.remex";

/// Waits until something can be read.
fn wait_for(fd: RawFd, time: Duration) -> bool {
    let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    // Safety: there is one entry.
    unsafe { libc::poll(&mut p, 1, time.as_millis().clamp(1, 60_000) as i32) > 0 }
}

fn host_name() -> String {
    let mut name = [0u8; 256];
    // Safety: the last byte stays zero.
    unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len() - 1) };
    let end = name.iter().position(|b| *b == 0).unwrap_or(0);
    String::from_utf8_lossy(&name[..end]).into_owned()
}

/// What the desktop calls the start of this program, until the first window
/// used it.
fn take_startup_id() -> Option<String> {
    static USED: std::sync::Once = std::sync::Once::new();
    let mut id = None;
    USED.call_once(|| id = std::env::var("DESKTOP_STARTUP_ID").ok().filter(|i| !i.is_empty()));
    id
}

/// Something that a thread can wait for and others can signal.
fn new_event() -> Option<OwnedFd> {
    // Safety: the number is checked and owned from here on.
    unsafe {
        let fd = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
        (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
    }
}

fn signal(fd: RawFd) {
    // Safety: eight bytes are written.
    unsafe { libc::write(fd, (&raw const ONE).cast(), 8) };
}

static ONE: u64 = 1;

fn clear(fd: RawFd) {
    let mut n = 0u64;
    // Safety: eight bytes are read.
    unsafe { libc::read(fd, (&raw mut n).cast(), 8) };
}
