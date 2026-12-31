//! Opens libraries of the system when they are needed.

use std::ffi::{CStr, c_void};

/// The first of these libraries that there is.
pub fn open(names: &[&CStr]) -> Option<*mut c_void> {
    // Safety: the names end with a zero. These libraries do nothing harmful when
    // they are loaded, and are never closed.
    names.iter().map(|n| unsafe { libc::dlopen(n.as_ptr(), libc::RTLD_LAZY) }).find(|h| !h.is_null())
}

pub fn symbol(library: *mut c_void, name: &CStr) -> Option<*mut c_void> {
    // Safety: the library is open and the name ends with a zero.
    Some(unsafe { libc::dlsym(library, name.as_ptr()) }).filter(|s| !s.is_null())
}

/// Declares a library as a struct that has its functions as methods. It is only
/// there if all of them are.
macro_rules! library {
    ($(#[$about:meta])* $name:ident = $files:expr;
     $(fn $f:ident($($a:ident: $t:ty),* $(,)?) $(-> $r:ty)?;)*) => {
        $(#[$about])*
        #[allow(non_snake_case)]
        pub struct $name { $($f: unsafe extern "C" fn($($t),*) $(-> $r)?),* }

        #[allow(non_snake_case, clippy::too_many_arguments, clippy::missing_safety_doc)]
        impl $name {
            pub fn get() -> Option<&'static $name> {
                static LIBRARY: std::sync::OnceLock<Option<$name>> = std::sync::OnceLock::new();
                LIBRARY.get_or_init(|| {
                    let library = $crate::dl::open(&$files)?;
                    // Safety: the functions have the types of the headers.
                    Some($name { $($f: unsafe {
                        let name = concat!(stringify!($f), "\0").as_bytes();
                        let name = std::ffi::CStr::from_bytes_with_nul_unchecked(name);
                        std::mem::transmute::<*mut std::ffi::c_void, unsafe extern "C" fn($($t),*) $(-> $r)?>(
                            $crate::dl::symbol(library, name)?,
                        )
                    }),* })
                }).as_ref()
            }

            $(pub unsafe fn $f(&self, $($a: $t),*) $(-> $r)? {
                unsafe { (self.$f)($($a),*) }
            })*
        }
    };
}
pub(crate) use library;
