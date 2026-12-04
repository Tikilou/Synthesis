// SPDX-License-Identifier: AGPL-3.0-only
//! Persistent choice of the built-in color palettes.
#[cfg(test)]
use std::fs;
use std::{
    io,
    path::{Path, PathBuf},
};

pub const TAG: &str = "OSTHEME1";
/// Default palette name: the base colors.xml palette without a theme override.
pub const DEFAULT: &str = "";
pub const NAMES: [&str; 3] = [DEFAULT, "Tangerine", "Classique"];
pub fn label(name: &str) -> &str {
    match name {
        "Tangerine" => "Tangerine",
        "Classique" => "Classique",
        _ => "Palette par défaut",
    }
}
pub fn next(name: &str) -> &'static str {
    let index = NAMES.iter().position(|n| *n == name).unwrap_or(0);
    NAMES[(index + 1) % NAMES.len()]
}
pub fn default_path() -> PathBuf {
    crate::app_paths::state_file("theme.tsv")
}
fn decode(text: &str) -> Option<String> {
    let line = text.strip_suffix('\n').unwrap_or(text);
    let name = line.strip_prefix(TAG)?.strip_prefix('\t')?;
    if name == label(DEFAULT) || name == "Couleurs de Synthesia 10.9" {
        return Some(DEFAULT.to_owned());
    }
    if name == "Synthesia Classic" {
        return Some("Classique".into());
    }
    NAMES.contains(&name).then(|| name.to_owned())
}
pub fn load(path: &Path) -> String {
    crate::persistence::load_value(path, 256, decode)
}
pub fn save_changes(path: &Path, previous: &str, name: &str) -> io::Result<()> {
    if !NAMES.contains(&name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid theme"));
    }
    crate::persistence::update_value(
        path,
        256,
        decode,
        |stored: &mut String| {
            crate::persistence::merge_field(stored, &previous.to_owned(), &name.to_owned())
        },
        |stored| Ok(format!("{TAG}\t{stored}\n")),
    )
    .map(|_| ())
}
#[cfg(test)]
fn save(path: &Path, name: &str) -> io::Result<()> {
    save_changes(path, &load(path), name)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("osyn-theme-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
    #[test]
    fn unknown_or_missing_file_falls_back_to_the_default_palette() {
        let dir = dir("off");
        let path = dir.join("theme.tsv");
        assert_eq!(load(&path), DEFAULT);
        fs::write(&path, "OSTHEME1\tVert fluo\n").unwrap();
        assert_eq!(load(&path), DEFAULT);
        fs::write(&path, "autre chose\n").unwrap();
        assert_eq!(load(&path), DEFAULT);
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn selection_round_trips_through_the_state_file() {
        let dir = dir("rt");
        let path = dir.join("theme.tsv");
        for name in NAMES {
            save(&path, name).unwrap();
            assert_eq!(load(&path), name);
            assert!(fs::read_to_string(&path).unwrap().starts_with(TAG));
        }
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn selector_cycles_through_the_three_named_palettes() {
        let mut chain = vec![DEFAULT.to_string()];
        let mut name = DEFAULT;
        for _ in 0..2 {
            name = next(name);
            chain.push(name.to_string());
        }
        assert_eq!(chain, vec!["", "Tangerine", "Classique"]);
        assert_eq!(next(name), DEFAULT);
    }
}
