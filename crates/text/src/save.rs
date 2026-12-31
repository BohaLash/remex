//! Writing buffers to disk without ever leaving a half-written file behind.

use crate::encoding::{Encoding, LineEnding};
use crate::rope::{Data, Rope};
use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, fchown};
use std::path::{Path, PathBuf};

const CHUNK: usize = 1 << 20;

/// Follows symlinks so that saving replaces the target, not the link.
fn real_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    let own = path.file_name().unwrap_or_default().as_bytes();
    // Names may have 255 bytes at most.
    name.push(OsStr::from_bytes(&own[..own.len().min(200)]));
    name.push(format!(".{}.remex-tmp", std::process::id()));
    path.with_file_name(name)
}

/// Removes the temporary file unless the save was completed.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn finish(file: File, temp: Temp, target: &Path) -> io::Result<()> {
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temp.0, target)
}

/// The text as it is in a file, if the encoding has all characters.
pub fn encode(rope: &Rope, encoding: Encoding, ending: LineEnding) -> Option<Vec<u8>> {
    let mut text = rope.text(0..rope.len());
    if ending != LineEnding::Unix {
        text = text.replace('\n', ending.as_str());
    }
    let mut bytes = encoding.encode(&text)?;
    bytes.splice(0..0, encoding.bom().iter().copied());
    Some(bytes)
}

/// Gives a file that will replace another one its owner, rights and attributes.
fn take_over(file: &File, old: &File, meta: &Metadata) -> io::Result<()> {
    let own = file.metadata()?;
    if (own.uid(), own.gid()) != (meta.uid(), meta.gid()) {
        fchown(file, Some(meta.uid()), Some(meta.gid()))?;
    }
    file.set_permissions(meta.permissions())?;
    copy_attributes(old, file)
}

/// Copies extended attributes, such as access lists.
#[cfg(target_os = "linux")]
fn copy_attributes(from: &File, to: &File) -> io::Result<()> {
    let (from, to) = (from.as_raw_fd(), to.as_raw_fd());
    let mut names = vec![0u8; 64 << 10];
    // SAFETY: the sizes are those of the buffers.
    let n = unsafe { libc::flistxattr(from, names.as_mut_ptr().cast(), names.len()) };
    let mut value = vec![0u8; if n > 0 { 64 << 10 } else { 0 }];
    for name in names[..n.max(0) as usize].split_inclusive(|b| *b == 0) {
        let key = name.as_ptr().cast();
        // SAFETY: as above, and each name ends with a zero.
        let ok = unsafe {
            let len = libc::fgetxattr(from, key, value.as_mut_ptr().cast(), value.len());
            len >= 0 && libc::fsetxattr(to, key, value.as_ptr().cast(), len as usize, 0) == 0
        };
        // The system gives new files the right label itself.
        if !ok && !name.starts_with(b"security.") {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn copy_attributes(_: &File, _: &File) -> io::Result<()> {
    Ok(())
}

/// Puts a new file in the place of the old one, if there is one.
fn replace(target: &Path, meta: Option<&Metadata>, bytes: &[u8]) -> io::Result<()> {
    let temp = Temp(temp_path(target));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&temp.0)?;
    if let Some(meta) = meta {
        take_over(&file, &File::open(target)?, meta)?;
    }
    file.write_all(bytes)?;
    finish(file, temp, target)
}

/// Writes into the file that is there.
fn overwrite(target: &Path, meta: &Metadata, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).open(target)?;
    file.write_all(bytes)?;
    if !meta.is_file() {
        return Ok(());
    }
    file.set_len(bytes.len() as u64)?;
    file.sync_all()
}

/// Encodes and saves a normal, in-memory buffer. If `atomic`, a new file takes
/// the place of the old one where possible, so that there is no moment with half
/// of the text in it.
pub fn save(
    rope: &Rope,
    path: &Path,
    encoding: Encoding,
    ending: LineEnding,
    atomic: bool,
) -> io::Result<()> {
    let bytes = encode(rope, encoding, ending).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("the text contains characters that {} cannot represent", encoding.name()),
        )
    })?;
    let target = real_path(path);
    let meta = std::fs::metadata(&target).ok();
    let Some(old) = &meta else { return replace(&target, None, &bytes) };
    // Devices stay what they are, and all names of a file keep the same text.
    if !atomic || !old.is_file() || old.nlink() > 1 {
        return overwrite(&target, old, &bytes);
    }
    match replace(&target, meta.as_ref(), &bytes) {
        // The folder may be read-only, or the file belong to somebody else or be
        // mounted, while it can still be written.
        Err(e) if e.raw_os_error().is_some_and(|c| KEEPS.contains(&c)) => overwrite(&target, old, &bytes),
        done => done,
    }
}

/// Errors after which writing into the file itself may work.
const KEEPS: [i32; 6] =
    [libc::EPERM, libc::EACCES, libc::EBUSY, libc::EXDEV, libc::ENAMETOOLONG, libc::ENOTSUP];

/// Makes `to` a copy-on-write clone of the file behind `from`.
#[cfg(target_os = "macos")]
fn clone_file(from: &File, to: &Path) -> bool {
    let Ok(to) = std::ffi::CString::new(to.as_os_str().as_bytes()) else { return false };
    // SAFETY: valid descriptor and a NUL-terminated path.
    unsafe { libc::fclonefileat(from.as_raw_fd(), libc::AT_FDCWD, to.as_ptr(), 0) == 0 }
}

#[cfg(not(target_os = "macos"))]
fn clone_file(_: &File, _: &Path) -> bool {
    false
}

/// Outcome of [`save_streaming`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamStats {
    pub written: usize,
    /// Bytes shared with the original through a copy-on-write clone.
    pub reused: usize,
}

/// Saves a disk-backed buffer as raw bytes, holding one chunk in memory.
///
/// On file systems with clones (APFS) the original is cloned first and only
/// the parts that changed or moved are written. A small edit that keeps the
/// length, or one near the end, therefore saves instantly and needs almost no
/// extra disk space. `progress` gets the bytes handled so far and may cancel
/// by returning `false`.
pub fn save_streaming(
    rope: &Rope,
    path: &Path,
    progress: &mut dyn FnMut(usize) -> bool,
) -> io::Result<StreamStats> {
    let target = real_path(path);
    let temp = Temp(temp_path(&target));
    let _ = std::fs::remove_file(&temp.0);

    let mut source = None;
    rope.for_each_leaf(&mut |leaf| {
        if let Data::File(s) = &leaf.data {
            source.get_or_insert_with(|| s.clone());
        }
    });
    let cloned = source.as_ref().filter(|s| clone_file(s.file(), &temp.0));
    let file = match cloned {
        Some(_) => OpenOptions::new().write(true).open(&temp.0)?,
        None => OpenOptions::new().write(true).create_new(true).open(&temp.0)?,
    };
    if let Ok(old) = File::open(&target) {
        let meta = old.metadata()?;
        // The text may still come from the old file, so that it cannot be
        // written into that one.
        if take_over(&file, &old, &meta).is_err() {
            file.set_permissions(meta.permissions())?;
        }
    }

    let mut stats = StreamStats::default();
    let mut result = Ok(());
    let mut pos = 0;
    let mut buf = Vec::new();
    rope.for_each_leaf(&mut |leaf| {
        if result.is_err() {
            return;
        }
        let len = leaf.m.bytes;
        let mut step = || -> io::Result<()> {
            match &leaf.data {
                Data::Mem(b) => {
                    file.write_all_at(&b[leaf.start..leaf.start + len], pos as u64)?;
                    stats.written += len;
                }
                Data::File(s)
                    if leaf.start == pos && cloned.is_some_and(|c| std::sync::Arc::ptr_eq(c, s)) =>
                {
                    stats.reused += len;
                }
                Data::File(s) => {
                    let mut done = 0;
                    while done < len {
                        buf.resize(CHUNK.min(len - done), 0);
                        // A failed read must abort the save, not write zeros.
                        s.file().read_exact_at(&mut buf, (leaf.start + done) as u64)?;
                        file.write_all_at(&buf, (pos + done) as u64)?;
                        done += buf.len();
                    }
                    stats.written += len;
                }
            }
            Ok(())
        };
        result = step();
        pos += len;
        if result.is_ok() && !progress(pos) {
            result = Err(io::Error::new(io::ErrorKind::Interrupted, "save cancelled"));
        }
    });
    result?;
    file.set_len(pos as u64)?;
    finish(file, temp, &target)?;
    Ok(stats)
}
