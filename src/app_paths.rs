// SPDX-License-Identifier: AGPL-3.0-only
//! XDG base-directory resolution. Never fall back to the working directory.
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::OnceLock,
};

fn absolute(value: Option<&OsStr>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|p| p.is_absolute())
}
pub(crate) fn home() -> Option<PathBuf> {
    if let Some(path) = absolute(std::env::var_os("HOME").as_deref()) {
        return Some(path);
    }
    // HOME absent/invalid: consult the effective user's account with a
    // bounded reentrant lookup, not a relative working directory.
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = vec![0u8; 16384];
    loop {
        let mut pw = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result = std::ptr::null_mut();
        let code = unsafe {
            libc::getpwuid_r(
                libc::geteuid(),
                pw.as_mut_ptr(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
                &mut result,
            )
        };
        if code == libc::ERANGE && bytes.len() < 1024 * 1024 {
            bytes.resize(bytes.len() * 2, 0);
            continue;
        }
        if code != 0 || result.is_null() {
            return None;
        }
        let pw = unsafe { pw.assume_init() };
        if pw.pw_dir.is_null() {
            return None;
        }
        let value = unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) }.to_bytes();
        return absolute(Some(OsStr::from_bytes(value)));
    }
}
fn base(value: Option<&OsStr>, home: Option<&Path>, suffix: &str) -> Option<PathBuf> {
    absolute(value).or_else(|| home.filter(|p| p.is_absolute()).map(|p| p.join(suffix)))
}
fn resolve(var: &str, suffix: &str) -> Option<PathBuf> {
    let v = std::env::var_os(var);
    if v.as_ref()
        .is_some_and(|p| !p.is_empty() && !Path::new(p).is_absolute())
    {
        eprintln!("{var} relatif ignoré : aucune migration des données existantes.");
    }
    absolute(v.as_deref()).or_else(|| base(None, home().as_deref(), suffix))
}
static DATA: OnceLock<Option<PathBuf>> = OnceLock::new();
static STATE: OnceLock<Option<PathBuf>> = OnceLock::new();
static CACHE: OnceLock<Option<PathBuf>> = OnceLock::new();
pub(crate) fn cache_home() -> Option<&'static Path> {
    CACHE
        .get_or_init(|| resolve("XDG_CACHE_HOME", ".cache"))
        .as_deref()
}
pub(crate) fn data_home() -> Option<&'static Path> {
    DATA.get_or_init(|| resolve("XDG_DATA_HOME", ".local/share"))
        .as_deref()
}
pub(crate) fn state_home() -> Option<&'static Path> {
    STATE
        .get_or_init(|| resolve("XDG_STATE_HOME", ".local/state"))
        .as_deref()
}
/// Application state file in XDG_STATE_HOME/open-synthesia, alongside score history.
pub(crate) fn state_file(name: &str) -> PathBuf {
    state_home()
        .expect("absolute state directory validated at startup")
        .join("open-synthesia")
        .join(name)
}
fn dirs(value: Option<OsString>) -> Vec<PathBuf> {
    let v = value
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::env::split_paths(&v)
        .filter(|p| p.is_absolute())
        .collect()
}
pub(crate) fn data_dirs() -> Vec<PathBuf> {
    dirs(std::env::var_os("XDG_DATA_DIRS"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xdg_bases_never_resolve_relative_to_cwd() {
        let home = Path::new("/home/test");
        for v in [None, Some(OsStr::new("")), Some(OsStr::new("relative"))] {
            assert_eq!(
                base(v, Some(home), ".local/share"),
                Some(home.join(".local/share"))
            );
            assert_eq!(base(v, None, ".local/state"), None);
        }
        assert_eq!(
            base(Some(OsStr::new("/custom")), None, ".local/state"),
            Some(PathBuf::from("/custom"))
        );
        assert_eq!(
            dirs(Some("".into())),
            [
                PathBuf::from("/usr/local/share"),
                PathBuf::from("/usr/share")
            ]
        );
        assert_eq!(
            dirs(Some(":/one:relative:/two".into())),
            [PathBuf::from("/one"), PathBuf::from("/two")]
        );
    }

    #[test]
    fn state_file_matches_the_legacy_history_sibling() {
        // Ancienne forme : `History::default_path().with_file_name(name)`.
        let scores = state_home()
            .expect("tests run with an absolute XDG_STATE_HOME")
            .join("open-synthesia")
            .join("scores.tsv");
        for name in [
            "scores.tsv",
            "audio.tsv",
            "exports",
            "fingering",
            "loops",
            "bookmarks",
            "rhythm.tsv",
            "diagnostics.log",
        ] {
            assert_eq!(state_file(name), scores.with_file_name(name));
        }
        assert_eq!(crate::history::History::default_path(), scores);
    }
}
