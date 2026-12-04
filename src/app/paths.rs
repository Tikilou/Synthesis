// SPDX-License-Identifier: AGPL-3.0-only
//! Application resource and music path discovery.

use crate::app_paths;
use std::path::Path;
use std::path::PathBuf;

pub(crate) fn find_data_dir(
    override_var: &str,
    kind: &str,
    marker: Option<&str>,
    fallback: PathBuf,
) -> PathBuf {
    fn valid(path: &Path, marker: Option<&str>) -> bool {
        path.is_dir() && marker.is_none_or(|file| path.join(file).is_file())
    }
    if let Some(path) = std::env::var_os(override_var).map(PathBuf::from)
        && valid(&path, marker)
    {
        return path;
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        candidates.push(parent.join(kind));
        candidates.push(parent.join("../share/open-synthesia").join(kind));
        candidates.push(parent.join("../../share/open-synthesia").join(kind));
    }
    if let Some(xdg) = app_paths::data_home() {
        candidates.push(xdg.join("open-synthesia").join(kind));
    }
    for dir in app_paths::data_dirs() {
        candidates.push(dir.join("open-synthesia").join(kind));
    }
    candidates.push(fallback.clone());
    candidates
        .into_iter()
        .find(|p| valid(p, marker))
        .unwrap_or(fallback)
}
pub(crate) fn music_root() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        find_data_dir(
            "OPEN_SYNTHESIA_MUSIC_DIR",
            "music",
            None,
            app_paths::data_home()
                .expect("absolute data directory validated at startup")
                .join("open-synthesia/music"),
        )
    })
    .clone()
}
