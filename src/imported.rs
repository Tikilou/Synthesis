// SPDX-License-Identifier: AGPL-3.0-only
#[cfg(test)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
pub fn library_dir() -> PathBuf {
    let data = crate::app_paths::data_home().expect("absolute data directory validated at startup");
    data.join("open-synthesia/music")
}
pub fn import_midi(source: &Path, destination: &Path) -> io::Result<PathBuf> {
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if crate::retro_input::is_retro(source) {
        let bytes = retro_midi::read_file(source)?;
        let midi =
            crate::retro_input::convert_bytes(source, &bytes, retro_midi::Options::default())
                .map_err(io::Error::other)?;
        return publish_converted(source, destination, &midi, None);
    }
    let is_musicxml = matches!(ext.as_str(), "xml" | "musicxml" | "mxl");
    if !matches!(
        ext.as_str(),
        "mid" | "midi" | "kar" | "rmi" | "xml" | "musicxml" | "mxl"
    ) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "format non MIDI",
        ));
    }
    let bytes = crate::midi::read_score_bytes(source)?;
    let filename = source
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("morceau");
    if is_musicxml {
        let smf = crate::musicxml::to_smf(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        crate::midi::parse(&smf, filename)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    } else {
        let smf = crate::midi::smf_payload(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        crate::midi::parse(smf, filename)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if smf.len() != bytes.len() {
            // Store the SMF carried by a RIFF RMID file as a plain `.mid`.
            return publish_converted(source, destination, smf, None);
        }
    }
    publish(source, destination, &bytes, &ext, None)
}
/// Publish the normalized MIDI only; the source (and GSF libraries) stay untouched.
pub fn publish_converted(
    source: &Path,
    destination: &Path,
    bytes: &[u8],
    song: Option<u16>,
) -> io::Result<PathBuf> {
    publish(source, destination, bytes, "mid", song)
}
fn publish(
    source: &Path,
    destination: &Path,
    bytes: &[u8],
    ext: &str,
    song: Option<u16>,
) -> io::Result<PathBuf> {
    let raw = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("morceau");
    let mut stem: String = raw
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .take(95)
        .collect();
    if let Some(song) = song {
        stem.push_str(&format!(" - morceau {song:03}"));
    }
    crate::persistence::truncate_filename(&mut stem);
    let stem = if stem.trim().is_empty() {
        "morceau"
    } else {
        &stem
    };
    crate::persistence::publish_unique(destination, bytes, |n| {
        if n == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-{n:03}.{ext}")
        }
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    const MUSICXML: &[u8] = br#"<score-partwise><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>4</duration></note></measure></part></score-partwise>"#;
    #[test]
    fn import_copies_without_overwriting_or_changing_source() {
        let dir = std::env::temp_dir().join(format!("osynth-import-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("Morceau.mid");
        let bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk\0\0\0\x04\0\xff\x2f\0";
        fs::write(&input, bytes).unwrap();
        let folder = dir.join("library");
        let first = import_midi(&input, &folder).unwrap();
        let second = import_midi(&input, &folder).unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), bytes);
        assert_eq!(fs::read(&second).unwrap(), bytes);
        assert_eq!(fs::read(&input).unwrap(), bytes);
        fs::write(dir.join("bad.mid"), b"not midi").unwrap();
        assert!(import_midi(&dir.join("bad.mid"), &folder).is_err());
        assert_eq!(fs::read_dir(folder).unwrap().count(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rmi_import_stores_the_embedded_smf_as_mid() {
        let dir = std::env::temp_dir().join(format!("osynth-import-rmi-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let smf = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk\0\0\0\x0c\0\x90\x3c\x40\x60\x80\x3c\0\0\xff\x2f\0";
        let mut rmi = b"RIFF".to_vec();
        rmi.extend_from_slice(&(4 + 8 + smf.len() as u32).to_le_bytes());
        rmi.extend_from_slice(b"RMIDdata");
        rmi.extend_from_slice(&(smf.len() as u32).to_le_bytes());
        rmi.extend_from_slice(smf);
        let source = dir.join("Chanson.RMI");
        fs::write(&source, &rmi).unwrap();
        let library = dir.join("library");
        let imported = import_midi(&source, &library).unwrap();
        assert_eq!(imported.file_name().unwrap(), "Chanson.mid");
        assert_eq!(fs::read(&imported).unwrap(), smf);
        assert_eq!(fs::read(&source).unwrap(), rmi);
        assert_eq!(crate::midi::load(&imported).unwrap().notes.len(), 1);
        // A RIFF file that is not RMID is refused without a library entry.
        rmi[8..12].copy_from_slice(b"WAVE");
        let wave = dir.join("son.rmi");
        fs::write(&wave, &rmi).unwrap();
        let error = import_midi(&wave, &library).unwrap_err();
        assert!(error.to_string().contains("RMID"), "{error}");
        assert_eq!(fs::read_dir(&library).unwrap().count(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_malformed_smf_without_creating_library_entry() {
        let dir =
            std::env::temp_dir().join(format!("osynth-import-invalid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("broken.mid");
        // Valid SMF header and track chunk length, but truncated event data.
        fs::write(
            &source,
            b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk\0\0\0\x04\0\x90",
        )
        .unwrap();
        let library = dir.join("library");
        assert!(import_midi(&source, &library).is_err());
        assert!(!library.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn imports_musicxml_source_unchanged_and_loads_it_from_library() {
        let dir = std::env::temp_dir().join(format!("osynth-import-xml-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("Étude.musicxml");
        fs::write(&source, MUSICXML).unwrap();
        let library = dir.join("library");
        let imported = import_midi(&source, &library).unwrap();
        assert_eq!(fs::read(&source).unwrap(), MUSICXML);
        assert_eq!(fs::read(&imported).unwrap(), MUSICXML);
        let song = crate::midi::load(&imported).unwrap();
        assert_eq!(song.notes.len(), 1);
        assert_eq!(song.notes[0].pitch, 60);

        let invalid = dir.join("readme.xml");
        fs::write(&invalid, b"<root>generic XML</root>").unwrap();
        assert!(import_midi(&invalid, &library).is_err());
        assert_eq!(fs::read_dir(&library).unwrap().count(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn imports_compressed_mxl_byte_for_byte_and_reloads_it() {
        let dir = std::env::temp_dir().join(format!("osynth-import-mxl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("Étude.mxl");
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        archive
            .start_file("META-INF/container.xml", options)
            .unwrap();
        archive.write_all(b"<container><rootfiles><rootfile full-path=\"score.musicxml\" media-type=\"application/vnd.recordare.musicxml+xml\"/></rootfiles></container>").unwrap();
        archive.start_file("score.musicxml", options).unwrap();
        archive.write_all(MUSICXML).unwrap();
        let bytes = archive.finish().unwrap().into_inner();
        fs::write(&source, &bytes).unwrap();

        let library = dir.join("library");
        let imported = import_midi(&source, &library).unwrap();
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert_eq!(fs::read(&imported).unwrap(), bytes);
        let song = crate::midi::load(&imported).unwrap();
        assert_eq!(song.notes.len(), 1);
        assert_eq!(song.notes[0].pitch, 60);
        let _ = fs::remove_dir_all(dir);
    }
}
