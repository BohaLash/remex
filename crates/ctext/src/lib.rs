//! Reads the text of input methods of X11. It can switch between a dozen old
//! character sets. The usual crate for this has tables for them, which are the
//! largest part of the program that hardly anybody needs. libX11 has them too,
//! and is there where such input methods are.

use std::fmt;

const UTF8: &[u8] = b"\x1b%G";
const END: &[u8] = b"\x1b%@";

/// The text is damaged, or nothing here can read it.
#[derive(Clone, Copy, Debug)]
pub struct DecodeError;

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid compound text")
    }
}

impl std::error::Error for DecodeError {}

pub fn utf8_to_compound_text(text: &str) -> Vec<u8> {
    [UTF8, text.as_bytes(), END].concat()
}

pub fn compound_text_to_utf8(bytes: &[u8]) -> Result<String, DecodeError> {
    simple(bytes).or_else(|| by_x11(bytes)).ok_or(DecodeError)
}

/// Text in UTF-8 or Latin-1, as nearly all input methods send it.
fn simple(mut bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    while !bytes.is_empty() {
        if let Some(rest) = bytes.strip_prefix(UTF8) {
            let end = rest.windows(END.len()).position(|w| w == END);
            out.push_str(std::str::from_utf8(&rest[..end.unwrap_or(rest.len())]).ok()?);
            bytes = end.map_or(&[], |e| &rest[e + END.len()..]);
        } else {
            let end = bytes.iter().position(|b| *b == 0x1b).unwrap_or(bytes.len());
            if end == 0 {
                return None;
            }
            out.extend(bytes[..end].iter().map(|b| *b as char));
            bytes = &bytes[end..];
        }
    }
    Some(out)
}

#[cfg(not(target_os = "linux"))]
fn by_x11(_: &[u8]) -> Option<String> {
    None
}

#[cfg(target_os = "linux")]
fn by_x11(bytes: &[u8]) -> Option<String> {
    use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
    use std::ptr::{null, null_mut};

    #[repr(C)]
    struct Property {
        value: *const u8,
        encoding: c_ulong,
        format: c_int,
        items: c_ulong,
    }
    type Pointer = *mut c_void;
    type Open = unsafe extern "C" fn(*const c_char) -> Pointer;
    type Close = unsafe extern "C" fn(Pointer) -> c_int;
    type Intern = unsafe extern "C" fn(Pointer, *const c_char, c_int) -> c_ulong;
    type Convert = unsafe extern "C" fn(Pointer, *const Property, *mut *mut *mut c_char, *mut c_int) -> c_int;
    type Free = unsafe extern "C" fn(*mut *mut c_char);

    let text = [bytes, b"\0"].concat();
    // Safety: the types are those of Xlib.h. The connection is only used here,
    // and the list is freed after its strings were copied.
    unsafe {
        let library = libc::dlopen(c"libX11.so.6".as_ptr(), libc::RTLD_LAZY);
        if library.is_null() {
            return None;
        }
        let find = |name: &CStr| Some(libc::dlsym(library, name.as_ptr())).filter(|f| !f.is_null());
        let open = std::mem::transmute::<Pointer, Open>(find(c"XOpenDisplay")?);
        let close = std::mem::transmute::<Pointer, Close>(find(c"XCloseDisplay")?);
        let intern = std::mem::transmute::<Pointer, Intern>(find(c"XInternAtom")?);
        let convert = std::mem::transmute::<Pointer, Convert>(find(c"Xutf8TextPropertyToTextList")?);
        let free = std::mem::transmute::<Pointer, Free>(find(c"XFreeStringList")?);
        let display = open(null());
        if display.is_null() {
            return None;
        }
        let encoding = intern(display, c"COMPOUND_TEXT".as_ptr(), 0);
        let property = Property { value: text.as_ptr(), encoding, format: 8, items: bytes.len() as c_ulong };
        let (mut list, mut count) = (null_mut(), 0);
        // Above 0 is the number of letters that could not be converted.
        let result = convert(display, &property, &mut list, &mut count);
        let mut out = None;
        if !list.is_null() {
            if result == 0 && count > 0 {
                out = CStr::from_ptr(*list).to_str().ok().map(str::to_owned);
            }
            free(list);
        }
        close(display);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_text() {
        assert_eq!(simple(&utf8_to_compound_text("日本 é")).as_deref(), Some("日本 é"));
        assert_eq!(simple(b"a\xe9\x1b%G\xe6\x97\xa5\x1b%@z").as_deref(), Some("aé日z"));
        assert_eq!(simple(b"").as_deref(), Some(""));
        assert_eq!(simple(b"\x1b%G\xff"), None);
        assert_eq!(simple(b"\x1b$(B\x46\x7c"), None);
    }

    /// Needs an X server: `DISPLAY=:1 cargo test -p xim-ctext -- --ignored`.
    #[test]
    #[ignore = "needs an X server"]
    fn old_character_sets() {
        for (bytes, text) in [
            (&b"\x1b$(B\x46\x7c\x4b\x5c"[..], "日本"),
            (b"2026\x1b$(A\x44\x6a\x1b(B07", "2026年07"),
            (b"\x1b$(C\x33\x4d\x43\x56\x30\x6d\x3e\x5f", "넌최고야"),
            (b"\x1b-B\xa1\xa3", "ĄŁ"),
        ] {
            assert_eq!(compound_text_to_utf8(bytes).unwrap(), text);
        }
    }
}
