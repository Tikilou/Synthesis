// SPDX-License-Identifier: AGPL-3.0-only

use gtk4::gio;
use gtk4::prelude::FileExt;
use std::path::PathBuf;

/// Select only the first file. Its origin
/// must be local; never convert an arbitrary remote URL into a local path.
/// Unsupported extensions do not silently skip to another item in a bundle.
pub(crate) fn first_local_song(files: &[gio::File]) -> Option<PathBuf> {
    let path = files.first()?.path()?;
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "mid" | "midi" | "kar" | "rmi" | "xml" | "musicxml" | "mxl"
    )
    .then_some(path.clone())
    .or_else(|| crate::retro_input::is_retro(&path).then_some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_file_url_preserves_the_first_local_midi_path() {
        let path = PathBuf::from("/tmp/open synthesia épreuve.MID");
        let files = [
            gio::File::for_path(&path),
            gio::File::for_path("/tmp/other.mid"),
        ];
        assert_eq!(first_local_song(&files), Some(path));
    }

    #[test]
    fn remote_or_nonmidi_first_file_is_not_silently_opened() {
        let remote = gio::File::for_uri("https://example.org/song.mid");
        let local = gio::File::for_path("/tmp/song.mid");
        assert_eq!(first_local_song(&[remote, local.clone()]), None);
        assert_eq!(
            first_local_song(&[gio::File::for_path("/tmp/readme.txt"), local]),
            None
        );
    }

    #[test]
    fn supported_extensions_are_case_insensitive_and_empty_is_safe() {
        assert_eq!(first_local_song(&[]), None);
        for name in [
            "track.mid",
            "track.MIDI",
            "track.Kar",
            "track.RMI",
            "score.XML",
            "score.musicxml",
            "score.mxl",
        ] {
            let file = gio::File::for_path(PathBuf::from("/tmp").join(name));
            assert!(first_local_song(&[file]).is_some(), "{name}");
        }
        assert_eq!(first_local_song(&[gio::File::for_path("/tmp")]), None);
    }
}
