//! Puts files into the trash of the desktop, as the specification of
//! freedesktop.org wants it.

use std::fs;
use std::io::{Error, ErrorKind, Result, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

fn escape(path: &Path) -> String {
    let mut out = String::new();
    for b in path.as_os_str().as_bytes() {
        match b {
            b'/' | b'-' | b'.' | b'_' | b'~' => out.push(*b as char),
            _ if b.is_ascii_alphanumeric() => out.push(*b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The local time like `2024-05-31T17:02:09`.
fn now() -> String {
    // Safety: the structure is filled before it is read.
    unsafe {
        let mut t: libc::tm = std::mem::zeroed();
        libc::localtime_r(&libc::time(std::ptr::null_mut()), &mut t);
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            t.tm_year + 1900,
            t.tm_mon + 1,
            t.tm_mday,
            t.tm_hour,
            t.tm_min,
            t.tm_sec
        )
    }
}

fn folder(path: &Path) -> Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
}

/// Moves a file into one of the trashes. Its old place is noted first.
fn put(trash: &Path, file: &Path, noted: &Path) -> Result<()> {
    folder(&trash.join("files"))?;
    folder(&trash.join("info"))?;
    let name = file.file_name().ok_or(ErrorKind::InvalidInput)?;
    for n in 1..10_000 {
        let mut to = name.to_owned();
        if n > 1 {
            // Keeps the ending.
            let (stem, end) = (file.file_stem().unwrap_or(name), file.extension());
            to = stem.to_owned();
            to.push(format!(" {n}"));
            if let Some(end) = end {
                to.push(".");
                to.push(end);
            }
        }
        let mut info = to.clone();
        info.push(".trashinfo");
        let info = trash.join("info").join(info);
        let mut f = match fs::OpenOptions::new().write(true).create_new(true).open(&info) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let target = trash.join("files").join(&to);
        if fs::symlink_metadata(&target).is_ok() {
            fs::remove_file(&info)?;
            continue;
        }
        write!(f, "[Trash Info]\nPath={}\nDeletionDate={}\n", escape(noted), now())?;
        return fs::rename(file, &target).inspect_err(|_| drop(fs::remove_file(&info)));
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// The highest folder that is on the same disk.
fn top_of_disk(file: &Path) -> Result<PathBuf> {
    let mut at = file.parent().ok_or(ErrorKind::InvalidInput)?.to_owned();
    let disk = at.metadata()?.dev();
    while let Some(up) = at.parent() {
        if up.metadata()?.dev() != disk {
            break;
        }
        at = up.to_owned();
    }
    Ok(at)
}

pub fn put_away(file: &Path) -> Result<()> {
    let file = std::path::absolute(file)?;
    fs::symlink_metadata(&file)?;
    let home = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()).map(PathBuf::from);
    let home = home.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")));
    let home = home.ok_or(Error::other("there is no home folder"))?;
    match put(&home.join("Trash"), &file, &file) {
        Err(e) if e.kind() == ErrorKind::CrossesDevices => {}
        done => return done,
    }
    // Files on other disks stay there.
    let top = top_of_disk(&file)?;
    // Safety: this only asks about the process.
    let user = unsafe { libc::getuid() }.to_string();
    let noted = file.strip_prefix(&top).unwrap_or(&file);
    let shared = top.join(".Trash");
    let is_safe = fs::symlink_metadata(&shared).is_ok_and(|m| m.is_dir() && m.mode() & 0o1000 != 0);
    if is_safe && put(&shared.join(&user), &file, noted).is_ok() {
        return Ok(());
    }
    let own = top.join(format!(".Trash-{user}"));
    folder(&own)?;
    // Somebody else could have made it, to get what is deleted.
    let about = fs::symlink_metadata(&own)?;
    if !about.is_dir() || about.uid().to_string() != user {
        return Err(Error::other("the trash of this disk belongs to somebody else"));
    }
    put(&own, &file, noted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_can_come_back() {
        let dir = std::env::temp_dir().join(format!("remex-trash-{}", std::process::id()));
        let trash = dir.join("Trash");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ä b.txt");
        for (n, name) in ["ä b.txt", "ä b 2.txt"].into_iter().enumerate() {
            fs::write(&file, format!("{n}")).unwrap();
            put(&trash, &file, &file).unwrap();
            assert!(!file.exists());
            assert_eq!(fs::read_to_string(trash.join("files").join(name)).unwrap(), format!("{n}"));
            let info = fs::read_to_string(trash.join(format!("info/{name}.trashinfo"))).unwrap();
            assert!(
                info.starts_with("[Trash Info]\nPath=/") && info.contains("/%C3%A4%20b.txt\nDeletionDate=2")
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
