//! The HTTP client of GPUI asks for xattr 0.2.3, which uses `libc::uint32_t` on
//! macOS. libc 0.2.191, which zbus needs, no longer has it. The functions of the
//! current release are the same.

pub use current::*;
