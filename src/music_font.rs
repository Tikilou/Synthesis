// SPDX-License-Identifier: AGPL-3.0-only
//! Embedded SMuFL font. No installed or user-supplied font is required.
use libloading::Library;
use std::ffi::{CString, c_int, c_void};
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::OnceLock;

const FONT: &[u8] = include_bytes!("../assets/fonts/bravura/Bravura.otf");
static REGISTERED: OnceLock<Result<File, String>> = OnceLock::new();
type ConfigGetCurrent = unsafe extern "C" fn() -> *mut c_void;
type ConfigAppFontAddFile = unsafe extern "C" fn(*mut c_void, *const u8) -> c_int;

fn install() -> Result<File, String> {
    let fd = unsafe {
        libc::memfd_create(
            c"synthesis-bravura".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(FONT).map_err(|e| e.to_string())?;
    if unsafe {
        libc::fcntl(
            file.as_raw_fd(),
            libc::F_ADD_SEALS,
            libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL,
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let path =
        CString::new(format!("/proc/self/fd/{}", file.as_raw_fd())).map_err(|e| e.to_string())?;
    let lib = unsafe { Library::new("libfontconfig.so.1") }.map_err(|e| e.to_string())?;
    let current = unsafe {
        *lib.get::<ConfigGetCurrent>(b"FcConfigGetCurrent\0")
            .map_err(|e| e.to_string())?
    };
    let add = unsafe {
        *lib.get::<ConfigAppFontAddFile>(b"FcConfigAppFontAddFile\0")
            .map_err(|e| e.to_string())?
    };
    let config = unsafe { current() };
    if config.is_null() || unsafe { add(config, path.as_ptr().cast()) } == 0 {
        return Err("Fontconfig rejected embedded Bravura".into());
    }
    Ok(file)
}
pub fn register_bravura() -> Result<(), String> {
    REGISTERED
        .get_or_init(install)
        .as_ref()
        .map(|_| ())
        .map_err(Clone::clone)
}
pub(crate) fn font_bytes() -> Option<&'static [u8]> {
    Some(FONT)
}
pub fn bravura_registered() -> bool {
    REGISTERED.get().is_some_and(Result::is_ok)
}
#[cfg(test)]
mod tests {
    #[test]
    fn embedded_music_font_has_required_glyphs() {
        // Direct FreeType memory rendering needs no font registration and
        // does not mutate process-wide fontconfig state during unit tests.
        for c in ['\u{e050}', '\u{e062}', '\u{e0a4}', '\u{e260}', '\u{e4e5}'] {
            let glyph = crate::sheet_font::glyph(c, 32).expect("SMuFL glyph");
            assert!(glyph.width > 0 && glyph.height > 0 && glyph.pixels.iter().any(|&v| v > 0));
        }
    }
}
