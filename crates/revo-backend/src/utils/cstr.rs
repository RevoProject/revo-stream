//! C string conversion for user-controlled text.

/// Converts text to a C string, dropping interior NUL bytes instead of
/// panicking: JSON settings can legally carry them.
pub fn lossy(text: impl AsRef<str>) -> std::ffi::CString {
    let bytes: Vec<u8> = text.as_ref().bytes().filter(|byte| *byte != 0).collect();
    std::ffi::CString::new(bytes).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn interior_nul_bytes_are_dropped() {
        assert_eq!(super::lossy("a\0b").to_bytes(), b"ab");
    }
}
