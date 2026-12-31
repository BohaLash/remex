//! Memory that is shared with the display server.

use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::ptr::null_mut;

pub struct Memory {
    fd: OwnedFd,
    at: *mut u32,
    /// In pixels.
    len: usize,
}

impl Memory {
    /// Pages take no memory until something is written to them.
    pub fn new(len: usize) -> Option<Memory> {
        // Safety: the size is that of the file, and errors are checked.
        unsafe {
            let flags = libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING;
            let fd = libc::memfd_create(c"remex".as_ptr(), flags);
            if fd < 0 {
                return None;
            }
            let fd = OwnedFd::from_raw_fd(fd);
            if libc::ftruncate(fd.as_raw_fd(), (len * 4) as libc::off_t) != 0 {
                return None;
            }
            // The server need not guard against a file that becomes shorter.
            libc::fcntl(fd.as_raw_fd(), libc::F_ADD_SEALS, libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL);
            let protection = libc::PROT_READ | libc::PROT_WRITE;
            let at = libc::mmap(null_mut(), len * 4, protection, libc::MAP_SHARED, fd.as_raw_fd(), 0);
            (at != libc::MAP_FAILED).then_some(Memory { fd, at: at.cast(), len })
        }
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        // Safety: the mapping lives as long as this. The server may read it at
        // the same time, which at worst shows half a frame.
        unsafe { std::slice::from_raw_parts_mut(self.at, self.len) }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // Safety: nothing points there anymore.
        unsafe { libc::munmap(self.at.cast(), self.len * 4) };
    }
}
