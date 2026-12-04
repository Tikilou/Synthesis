// SPDX-License-Identifier: AGPL-3.0-only
//! Bounded extraction of compressed MusicXML documents.

use super::{
    Component, Cursor, Document, MAX_MXL_CONTAINER_BYTES, MAX_MXL_ENTRIES, MAX_MXL_SCORE_BYTES,
    MidiError, Read, ZipArchive, bad,
};

pub(super) fn mxl_score(bytes: &[u8]) -> Result<Vec<u8>, MidiError> {
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|error| bad(error.to_string()))?;
    if archive.len() > MAX_MXL_ENTRIES {
        return Err(bad("trop d'entrées dans le conteneur MXL"));
    }
    // Reject ambiguous names, overlapping entries and inconsistent headers
    // before consuming any archive member. Never extract files to disk.
    archive
        .validate_header_consistency()
        .map_err(|error| bad(error.to_string()))?;
    let container_bytes = {
        let container = archive
            .by_name("META-INF/container.xml")
            .map_err(|_| bad("META-INF/container.xml absent du MXL"))?;
        if !container.is_file() {
            return Err(bad("container.xml MXL n'est pas un fichier ordinaire"));
        }
        if container.size() > MAX_MXL_CONTAINER_BYTES {
            return Err(bad("container.xml MXL supérieur à 1 Mio"));
        }
        let mut bytes = Vec::with_capacity(container.size() as usize);
        container
            .take(MAX_MXL_CONTAINER_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| bad(error.to_string()))?;
        bytes
    };
    if container_bytes.len() as u64 > MAX_MXL_CONTAINER_BYTES {
        return Err(bad("container.xml MXL supérieur à 1 Mio"));
    }
    let container_text =
        std::str::from_utf8(&container_bytes).map_err(|_| bad("container.xml non UTF-8"))?;
    let container_doc = Document::parse(container_text).map_err(|error| bad(error.to_string()))?;
    let rootfile = container_doc
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "rootfile")
        .ok_or_else(|| bad("rootfile absent de container.xml"))?;
    if rootfile.attribute("media-type").is_some_and(|media| {
        !matches!(
            media,
            "application/vnd.recordare.musicxml+xml" | "application/vnd.recordare.musicxml"
        )
    }) {
        return Err(bad("le premier rootfile MXL n'est pas MusicXML"));
    }
    let path = rootfile
        .attribute("full-path")
        .ok_or_else(|| bad("chemin du rootfile absent"))?;
    if path.is_empty()
        || path.contains('\\')
        || path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
        || std::path::Path::new(path).is_absolute()
        || std::path::Path::new(path)
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(bad("chemin de rootfile MXL invalide"));
    }
    let score_bytes = {
        let score = archive
            .by_name(path)
            .map_err(|_| bad("rootfile MusicXML absent du MXL"))?;
        if !score.is_file() {
            return Err(bad("rootfile MXL n'est pas un fichier ordinaire"));
        }
        if score.size() > MAX_MXL_SCORE_BYTES {
            return Err(bad("score MusicXML décompressé supérieur à 64 Mio"));
        }
        let mut bytes = Vec::with_capacity(score.size() as usize);
        score
            .take(MAX_MXL_SCORE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| bad(error.to_string()))?;
        bytes
    };
    if score_bytes.len() as u64 > MAX_MXL_SCORE_BYTES {
        return Err(bad("score MusicXML décompressé supérieur à 64 Mio"));
    }
    Ok(score_bytes)
}
