//! Formats and lookup rules of configuration files.

pub mod json;
pub mod packages;
pub mod plist;
pub mod settings;
pub mod sha256;
pub mod value;
pub mod xml;
pub mod yaml;
pub mod zip;

pub use packages::Packages;
pub use settings::Settings;
pub use value::{Map, Value};

/// The program that downloads: every Mac has it, and most others.
pub const CURL: &str = if cfg!(target_os = "macos") { "/usr/bin/curl" } else { "curl" };

/// What to tell when a program does not start.
pub fn not_started(program: &str, e: &std::io::Error) -> String {
    match e.kind() == std::io::ErrorKind::NotFound && !program.starts_with('/') {
        true => format!("{program} is missing. Install it with the package manager of your system."),
        false => format!("{program}: {e}"),
    }
}

/// Replaces `%20` and the like in an address.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).filter(|h| b[i] == b'%' && h.iter().all(u8::is_ascii_hexdigit));
        let byte = hex.and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        out.push(byte.unwrap_or(b[i]));
        i += if byte.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The address of a file.
pub fn file_url(path: &std::path::Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().replace('\\', "/").bytes() {
        match b {
            b'/' | b'-' | b'.' | b'_' | b'~' | b':' => out.push(b as char),
            _ if b.is_ascii_alphanumeric() => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The file that has this address, if it is one.
pub fn path_of_url(url: &str) -> Option<std::path::PathBuf> {
    let rest = url.strip_prefix("file:")?;
    // The name of a computer may be in front of the path.
    let path = match rest.strip_prefix("//") {
        Some(r) => &r[r.find('/')?..],
        None => rest,
    };
    let (b, mut out) = (path.as_bytes(), vec![]);
    let mut i = 0;
    while i < b.len() {
        let code = path.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok());
        match code.filter(|_| b[i] == b'%') {
            Some(c) => (out.push(c), i += 3).0,
            None => (out.push(b[i]), i += 1).0,
        }
    }
    #[cfg(unix)]
    let path = <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(out).into();
    #[cfg(not(unix))]
    let path = String::from_utf8_lossy(&out).into_owned().into();
    Some(path)
}

#[cfg(test)]
mod tests;
