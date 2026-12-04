// SPDX-License-Identifier: AGPL-3.0-only
//! GSF (PSF version 0x22) reconstruction. Dependencies are local sibling
//! files only, never remote, absolute, traversal paths or symlinks.
use crate::{Result, read_file};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};
const ROM_LIMIT: usize = 32 * 1024 * 1024;
const GRAPH_LIMIT: usize = 16;
pub struct Psf {
    pub title: String,
    tags: BTreeMap<String, String>,
    offset: usize,
    program: Vec<u8>,
}
pub fn parse(b: &[u8]) -> Result<Psf> {
    if !b.starts_with(b"PSF\x22") || b.len() < 16 {
        return Err("En-tête GSF invalide".into());
    }
    let u32at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let start = 16usize.checked_add(u32at(4) as usize).ok_or("Taille GSF")?;
    let end = start.checked_add(u32at(8) as usize).ok_or("Taille GSF")?;
    let compressed = b.get(start..end).ok_or("GSF tronqué")?;
    if crc32fast::hash(compressed) != u32at(12) {
        return Err("CRC GSF incorrect".into());
    }
    let mut decoded = Vec::new();
    flate2::read::ZlibDecoder::new(compressed)
        .take((ROM_LIMIT + 13) as u64)
        .read_to_end(&mut decoded)
        .map_err(|e| e.to_string())?;
    if decoded.len() < 12 {
        return Err("Programme GSF incomplet".into());
    }
    let read = |i: usize| u32::from_le_bytes(decoded[i..i + 4].try_into().unwrap());
    let entry = read(0);
    let address = read(4);
    let size = read(8) as usize;
    if entry != 0x08000000 {
        return Err("GSF multiboot ou point d'entrée non couvert".into());
    }
    let offset = if address < 0x02000000 {
        address as usize
    } else if (0x08000000..0x0e000000).contains(&address) {
        (address & 0x01ffffff) as usize
    } else {
        return Err("Adresse GSF invalide".into());
    };
    if size != decoded.len() - 12 || offset.checked_add(size).is_none_or(|end| end > ROM_LIMIT) {
        return Err("Taille du programme GSF invalide".into());
    }
    let tail = &b[end..];
    let mut tags = BTreeMap::new();
    if !tail.is_empty() {
        let raw = tail.strip_prefix(b"[TAG]").ok_or("Tags GSF invalides")?;
        if raw.len() > 65536 {
            return Err("Tags GSF trop volumineux".into());
        }
        for line in String::from_utf8_lossy(raw).lines() {
            if let Some((key, value)) = line.split_once('=') {
                let key = key.trim().to_ascii_lowercase();
                if tags.insert(key.clone(), value.trim().to_owned()).is_some()
                    && key.starts_with("_lib")
                {
                    return Err("Bibliothèque GSF dupliquée".into());
                }
            }
        }
    }
    Ok(Psf {
        title: tags.get("title").cloned().unwrap_or_default(),
        tags,
        offset,
        program: decoded.split_off(12),
    })
}
pub struct Image {
    pub rom: Vec<u8>,
    pub base: Option<Vec<u8>>,
    pub patch: Option<(usize, Vec<u8>)>,
}
fn dependency(path: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty()
        || name.contains(['/', '\\', '\0'])
        || name == "."
        || name == ".."
        || Path::new(name)
            .extension()
            .and_then(|x| x.to_str())
            .is_none_or(|x| !x.eq_ignore_ascii_case("gsflib"))
    {
        return Err("Bibliothèque GSF hors dossier ou extension interdite".into());
    }
    Ok(path.parent().unwrap_or(Path::new(".")).join(name))
}
struct Assembly {
    rom: Vec<u8>,
    visited: BTreeSet<PathBuf>,
    count: usize,
    total: usize,
    base: Option<Vec<u8>>,
    patch: Option<(usize, Vec<u8>)>,
}
impl Assembly {
    fn load(&mut self, path: &Path, name: &str) -> Result<()> {
        let file = dependency(path, name)?;
        if self.count >= GRAPH_LIMIT || self.visited.contains(&file) {
            return Err("Cycle ou trop de bibliothèques GSF".into());
        }
        let bytes =
            read_file(&file).map_err(|e| format!("Bibliothèque {} : {e}", file.display()))?;
        let p = parse(&bytes)?;
        drop(bytes);
        self.apply(&file, p, false)
    }
    fn apply(&mut self, path: &Path, p: Psf, root: bool) -> Result<()> {
        self.count += 1;
        self.total = self.total.saturating_add(p.program.len());
        if self.count > GRAPH_LIMIT
            || self.total > 96 * 1024 * 1024
            || !self.visited.insert(path.to_owned())
        {
            return Err("Graphe GSF trop grand ou cyclique".into());
        }
        if p.tags.keys().any(|k| {
            k.starts_with("_lib")
                && k != "_lib"
                && k[4..]
                    .parse::<usize>()
                    .ok()
                    .is_none_or(|n| !(2..=GRAPH_LIMIT).contains(&n))
        }) {
            return Err("Index de bibliothèque GSF invalide".into());
        }
        if let Some(lib) = p.tags.get("_lib") {
            self.load(path, lib)?;
            // Only the four-byte table-pointer case needs the original base.
            // Capture the SAME immutable assembly, never reread a library.
            if root && p.program.len() == 4 {
                self.base = Some(self.rom.clone());
                self.patch = Some((p.offset, p.program.clone()));
            }
        }
        let end = p.offset + p.program.len();
        if self.rom.len() < end {
            self.rom.resize(end, 0);
        }
        self.rom[p.offset..end].copy_from_slice(&p.program);
        drop(p.program);
        for n in 2..=GRAPH_LIMIT {
            if let Some(lib) = p.tags.get(&format!("_lib{n}")) {
                self.load(path, lib)?;
            }
        }
        self.visited.remove(path);
        Ok(())
    }
}
pub fn assemble(path: &Path, source: &[u8]) -> Result<Image> {
    let mut a = Assembly {
        rom: Vec::new(),
        visited: BTreeSet::new(),
        count: 0,
        total: 0,
        base: None,
        patch: None,
    };
    a.apply(path, parse(source)?, true)?;
    Ok(Image {
        rom: a.rom,
        base: a.base,
        patch: a.patch,
    })
}
