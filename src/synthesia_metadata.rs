// SPDX-License-Identifier: AGPL-3.0-only
//! Reader for Synthesia's XML sidecar metadata files.
//!
//! The public Metadata Editor format defines a Base64 MD5 song id. Catalog XML
//! shipped with Synthesia 10.9 also contains 32-character hex IDs, so both
//! textual representations are accepted when indexing records. Duplicate
//! resolution and ID compatibility are limited to the supported format.
use crate::persistence::{self, FileStamp};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_SIDECAR_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOTAL_SIDECAR_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SONG_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RECORDS: usize = 100_000;
const MAX_GROUP_DEPTH: usize = 32;
const MAX_GROUP_REFERENCES: usize = 200_000;
const MAX_MEMBERSHIPS_PER_SONG: usize = 256;
const MAX_GROUP_BYTES: usize = 32 * 1024 * 1024;
const MAX_FIELD_BYTES: usize = 64 * 1024;
const MAX_NAMED_BOOKMARKS: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedBookmark {
    /// One-based measure number from the metadata catalog.
    pub measure: usize,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimedNamedBookmark {
    pub at: f64,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SongMetadata {
    pub title: String,
    pub subtitle: String,
    pub composer: String,
    pub arranger: String,
    pub copyright: String,
    pub license: String,
    pub tags: String,
    pub famous_by: String,
    /// Public metadata-editor markup: track/measure-addressed finger hints.
    pub finger_hints: String,
    /// Native hand digests. Explicit Parts has precedence.
    pub hand_parts: Option<[String; 3]>,
    /// Preserve the presence of explicit native markup even when oversized
    /// or unsupported, so it cannot silently fall back to guessed hands.
    pub parts_markup: Option<String>,
    /// `Bookmarks="measure,name;..."` from Synthesia metadata catalogs.
    pub named_bookmarks: Vec<NamedBookmark>,
    /// Group membership paths, represented as components to preserve names
    /// containing separators.
    pub groups: Vec<Vec<String>>,
}

impl SongMetadata {
    fn from_node(node: roxmltree::Node<'_, '_>) -> Self {
        fn field(node: roxmltree::Node<'_, '_>, name: &str) -> String {
            node.attribute(name)
                .filter(|value| value.len() <= MAX_FIELD_BYTES)
                .unwrap_or_default()
                .to_owned()
        }
        Self {
            title: field(node, "Title"),
            subtitle: field(node, "Subtitle"),
            composer: field(node, "Composer"),
            arranger: field(node, "Arranger"),
            copyright: field(node, "Copyright"),
            license: field(node, "License"),
            tags: field(node, "Tags"),
            famous_by: field(node, "MadeFamousBy"),
            finger_hints: field(node, "FingerHints"),
            hand_parts: parse_hand_parts(node.attribute("HandParts").unwrap_or_default()),
            parts_markup: node.attribute("Parts").filter(|s| !s.is_empty()).map(|s| {
                if s.len() <= MAX_FIELD_BYTES {
                    s.to_owned()
                } else {
                    String::new()
                }
            }),
            named_bookmarks: parse_named_bookmarks(&field(node, "Bookmarks")),
            groups: Vec::new(),
        }
    }

    /// Resolve one-based catalog measures against the score's existing bar
    /// starts. Entries beyond the parsed score (including SMPTE files with no
    /// musical bar grid) are omitted rather than assigned guessed timestamps.
    pub fn timed_bookmarks(
        &self,
        measure_starts: &[f64],
        duration: f64,
    ) -> Vec<TimedNamedBookmark> {
        if !duration.is_finite() || duration < 0. {
            return Vec::new();
        }
        self.named_bookmarks
            .iter()
            .filter_map(|bookmark| {
                let at = *measure_starts.get(bookmark.measure.checked_sub(1)?)?;
                (at.is_finite() && at >= 0. && at <= duration).then(|| TimedNamedBookmark {
                    at,
                    name: bookmark.name.clone(),
                })
            })
            .collect()
    }
}

fn parse_hand_parts(raw: &str) -> Option<[String; 3]> {
    let mut fields = raw.split(';');
    let parts = [fields.next()?, fields.next()?, fields.next()?];
    if fields.next().is_some()
        || parts.iter().all(|s| s.is_empty())
        || parts.iter().any(|s| {
            !s.is_empty()
                && (s.len() != 32
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        })
    {
        return None;
    }
    Some(parts.map(str::to_owned))
}

fn parse_named_bookmarks(raw: &str) -> Vec<NamedBookmark> {
    raw.split(';')
        .take(MAX_NAMED_BOOKMARKS)
        .filter_map(|entry| {
            let (measure, name) = entry.split_once(',')?;
            let measure = measure.trim().parse::<usize>().ok()?;
            let name = name.trim();
            (measure > 0 && !name.is_empty() && name.len() <= MAX_FIELD_BYTES).then(|| {
                NamedBookmark {
                    measure,
                    name: name.to_owned(),
                }
            })
        })
        .collect()
}

#[derive(Default, PartialEq, Eq)]
struct Index {
    records: HashMap<[u8; 16], SongMetadata>,
    ambiguous: HashSet<[u8; 16]>,
    group_count: usize,
    group_references: usize,
    group_bytes: usize,
    limited: bool,
    retry: bool,
}

impl Index {
    fn insert(&mut self, id: &str, metadata: SongMetadata) {
        let Some(digest) = parse_id(id) else {
            return;
        };
        if self.ambiguous.contains(&digest) {
            return;
        }
        match self.records.entry(digest) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(metadata);
            }
            std::collections::hash_map::Entry::Occupied(entry) => {
                entry.remove();
                self.ambiguous.insert(digest);
            }
        }
    }

    fn parse_xml(&mut self, xml: &str) {
        let Ok(doc) = roxmltree::Document::parse(xml) else {
            return;
        };
        let root = doc.root_element();
        if root.tag_name().name() != "SynthesiaMetadata" || root.attribute("Version") != Some("1") {
            return;
        }
        let Some(songs) = root
            .children()
            .find(|node| node.is_element() && node.tag_name().name() == "Songs")
        else {
            return;
        };
        for node in songs
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "Song")
        {
            if self.records.len() + self.ambiguous.len() >= MAX_RECORDS {
                self.limited = true;
                break;
            }
            let Some(id) = node.attribute("UniqueId") else {
                continue;
            };
            self.insert(id, SongMetadata::from_node(node));
        }
        if let Some(groups) = root
            .children()
            .find(|node| node.is_element() && node.tag_name().name() == "Groups")
        {
            for group in groups
                .children()
                .filter(|node| node.is_element() && node.tag_name().name() == "Group")
            {
                self.collect_group(group, &mut Vec::new(), 0);
            }
        }
    }

    fn collect_group(
        &mut self,
        group: roxmltree::Node<'_, '_>,
        parents: &mut Vec<String>,
        depth: usize,
    ) {
        if depth >= MAX_GROUP_DEPTH || self.group_count >= MAX_RECORDS {
            self.limited = true;
            return;
        }
        self.group_count += 1;
        let name = group.attribute("Name").unwrap_or_default();
        if name.len() > MAX_FIELD_BYTES {
            self.limited = true;
            return;
        }
        parents.push(name.to_owned());
        let weight = parents
            .iter()
            .fold(std::mem::size_of::<Vec<String>>(), |sum, name| {
                sum.saturating_add(std::mem::size_of::<String>())
                    .saturating_add(name.len())
            });
        for child in group.children().filter(|node| node.is_element()) {
            match child.tag_name().name() {
                "Song" => {
                    if self.group_references >= MAX_GROUP_REFERENCES {
                        self.limited = true;
                        break;
                    }
                    self.group_references += 1;
                    if let Some(id) = child.attribute("UniqueId").and_then(parse_id)
                        && let Some(metadata) = self.records.get_mut(&id)
                    {
                        if metadata.groups.len() >= MAX_MEMBERSHIPS_PER_SONG
                            || self.group_bytes.saturating_add(weight) > MAX_GROUP_BYTES
                        {
                            self.limited = true;
                            continue;
                        }
                        // Compare borrowed paths; only clone after the
                        // aggregate and per-record budgets have passed.
                        if !metadata.groups.iter().any(|existing| existing == parents) {
                            metadata.groups.push(parents.clone());
                            self.group_bytes += weight;
                        }
                    }
                }
                "Group" => self.collect_group(child, parents, depth + 1),
                _ => {}
            }
        }
        parents.pop();
    }

    fn load_files(paths: &[PathBuf]) -> Self {
        Self::load_files_with(paths, persistence::read_regular_bytes)
    }
    fn load_files_with(
        paths: &[PathBuf],
        read: impl Fn(&Path, u64) -> std::io::Result<Vec<u8>>,
    ) -> Self {
        let mut index = Self::default();
        let mut total_bytes = 0u64;
        for path in paths {
            let limit = MAX_SIDECAR_BYTES.min(MAX_TOTAL_SIDECAR_BYTES - total_bytes);
            let metadata = match std::fs::metadata(path) {
                Ok(metadata) => metadata,
                Err(_) => {
                    index.limited = true;
                    index.retry = true;
                    continue;
                }
            };
            if !metadata.is_file() || metadata.len() > limit {
                index.limited = true;
                continue;
            }
            let stamp = FileStamp::from_metadata(&metadata);
            let Ok(bytes) = read(path, limit) else {
                index.limited = true;
                index.retry = true;
                continue;
            };
            if bytes.len() as u64 != metadata.len() || FileStamp::read(path) != stamp {
                index.limited = true;
                index.retry = true;
                continue;
            }
            total_bytes += bytes.len() as u64;
            if let Ok(xml) = std::str::from_utf8(&bytes) {
                index.parse_xml(xml);
            }
        }
        index
    }

    fn get(&self, digest: &[u8; 16]) -> Option<&SongMetadata> {
        self.records.get(digest)
    }

    fn group_children(
        &self,
        parent: &[String],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Option<Vec<String>> {
        use std::sync::atomic::Ordering;
        let mut names = HashSet::new();
        for metadata in self.records.values() {
            if cancel.load(Ordering::Acquire) {
                return None;
            }
            for membership in &metadata.groups {
                if cancel.load(Ordering::Acquire) {
                    return None;
                }
                if membership.len() > parent.len() && membership.starts_with(parent) {
                    names.insert(membership[parent.len()].clone());
                }
            }
        }
        crate::library_sort::sort_labels(names.into_iter().collect(), String::as_str, cancel)
    }
}

fn parse_id(id: &str) -> Option<[u8; 16]> {
    if id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        let mut digest = [0; 16];
        for (index, pair) in id.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            digest[index] = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
        }
        return Some(digest);
    }
    if !matches!(id.len(), 22 | 24) {
        return None;
    }
    STANDARD
        .decode(id)
        .or_else(|_| STANDARD_NO_PAD.decode(id))
        .ok()?
        .try_into()
        .ok()
}

/// Lazily associates metadata records with file contents and keeps the index
/// until the next library rescan.
#[derive(Default, Clone)]
pub struct Cache {
    sidecars: Vec<PathBuf>,
    sidecar_stamps: Vec<Option<FileStamp>>,
    index: Option<Arc<Index>>,
    // Store only digest identities, not duplicated catalog metadata.
    songs: HashMap<PathBuf, (Option<FileStamp>, Option<[u8; 16]>)>,
}

impl Cache {
    /// Compare cached identities without traversing metadata payloads.
    pub(crate) fn same_snapshot(&self, other: &Self) -> bool {
        self.sidecars == other.sidecars
            && self.sidecar_stamps == other.sidecar_stamps
            && self.songs == other.songs
            && match (&self.index, &other.index) {
                (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
    }

    pub fn replace_sidecars(&mut self, sidecars: Vec<PathBuf>) {
        self.replace_sidecars_with(sidecars, Index::load_files);
    }
    fn replace_sidecars_with(
        &mut self,
        sidecars: Vec<PathBuf>,
        load: impl FnOnce(&[PathBuf]) -> Index,
    ) {
        let stamps = sidecars
            .iter()
            .map(|path| FileStamp::read(path))
            .collect::<Vec<_>>();
        if sidecars != self.sidecars || stamps != self.sidecar_stamps {
            self.sidecars = sidecars;
            self.sidecar_stamps = stamps;
            self.index = None;
        } else if let Some(previous) = self.index.as_ref().filter(|index| index.retry) {
            let next = load(&self.sidecars);
            // Only publish a new Arc when recovered catalog content or flags
            // actually changed, not on every persistent transient failure.
            if **previous != next {
                self.index = Some(Arc::new(next));
            }
        }
        // Song digests depend on the song bytes, not the sidecar catalog.
    }

    pub fn limited(&self) -> bool {
        self.index.as_ref().is_some_and(|index| index.limited)
    }
    pub fn prepare(&mut self) {
        self.index
            .get_or_insert_with(|| Arc::new(Index::load_files(&self.sidecars)));
    }
    pub fn retain_songs(&mut self, paths: &[PathBuf]) {
        let paths: HashSet<_> = paths.iter().collect();
        self.songs.retain(|path, _| paths.contains(path));
    }
    pub fn cached_for_song(&self, path: &Path) -> Option<&SongMetadata> {
        let digest = self.songs.get(path)?.1?;
        self.index.as_ref()?.get(&digest)
    }
    pub fn for_song(&mut self, path: &Path) -> Option<SongMetadata> {
        self.index_song(path).cloned()
    }
    pub fn index_song(&mut self, path: &Path) -> Option<&SongMetadata> {
        let index = self
            .index
            .get_or_insert_with(|| Arc::new(Index::load_files(&self.sidecars)));
        // With no usable catalog entries, no file hashing is needed.
        if index.records.is_empty() {
            return None;
        }
        let stamp = FileStamp::read(path);
        if !self
            .songs
            .get(path)
            .is_some_and(|(previous, digest)| *previous == stamp && digest.is_some())
        {
            let digest = stamp.and_then(|_| {
                persistence::with_regular_file(path, MAX_SONG_BYTES, |reader| {
                    let mut context = md5::Context::new();
                    let mut buffer = [0u8; 32768];
                    loop {
                        let n = reader.read(&mut buffer)?;
                        if n == 0 {
                            break;
                        }
                        context.consume(&buffer[..n]);
                    }
                    Ok(context.compute().0)
                })
                .ok()
            });
            // Do not cache a read performed across a pathname replacement.
            if FileStamp::read(path) != stamp {
                // A previous positive digest is no longer evidence for this path.
                self.songs.remove(path);
                return None;
            }
            if self.songs.len() >= 30_000 && !self.songs.contains_key(path) {
                self.songs.clear();
            }
            self.songs.insert(path.to_path_buf(), (stamp, digest));
        }
        let digest = self.songs.get(path)?.1?;
        index.get(&digest)
    }

    /// A digest published alongside text must describe the same observed file.
    pub(crate) fn song_digest_pending(&mut self, path: &Path, stamp: Option<FileStamp>) -> bool {
        if self.songs.get(path).is_some_and(|(old, _)| *old != stamp) {
            self.songs.remove(path);
        }
        self.index
            .as_ref()
            .is_some_and(|index| !index.records.is_empty())
            && !self
                .songs
                .get(path)
                .is_some_and(|(_, digest)| digest.is_some())
    }

    pub fn cached_group_children(
        &self,
        parent: &[String],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Option<Vec<String>> {
        self.index.as_ref().map_or_else(
            || Some(Vec::new()),
            |index| index.group_children(parent, cancel),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIXTURE_HEX: &str = "900150983cd24fb0d6963f7d28e17f72";
    const FIXTURE_BASE64: &str = "kAFQmDzST7DWlj99KOF/cg==";

    fn xml(id: &str, title: &str) -> String {
        format!(
            r#"<?xml version="1.0"?><SynthesiaMetadata Version="1"><Songs><Song UniqueId="{id}" Title="{title}" Subtitle="Étude" Composer="C. Debussy" Arranger="A. Test" Copyright="Copyright text" License="CC BY" Tags="piano;classical" MadeFamousBy="Artist" FingerHints="t1:12s3 m2:-0" Bookmarks="1,Intro;4,Chorus"/></Songs><Groups><Group Name="group"><Song UniqueId="not-a-record"/></Group></Groups></SynthesiaMetadata>"#
        )
    }

    fn temp_dir() -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "osynth-metadata-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_native_handparts_with_explicit_parts_precedence() {
        let key = "d935178663b7f7d884d3fe89816803ab";
        assert_eq!(parse_hand_parts(&format!(";;{key}")).unwrap()[2], key);
        for invalid in ["", ";;", "bad;;", ";;;;", ";;UPPER"] {
            assert!(parse_hand_parts(invalid).is_none());
        }
        let text = format!("<Song HandParts=\";;{key}\" Parts=\"L1\"/>");
        let doc = roxmltree::Document::parse(&text).unwrap();
        let parsed = SongMetadata::from_node(doc.root_element());
        assert_eq!(parsed.parts_markup.as_deref(), Some("L1"));
        assert_eq!(parsed.hand_parts.unwrap()[2], key);
        let text = format!("<Song HandParts=\";;{key}\"/>");
        let doc = roxmltree::Document::parse(&text).unwrap();
        assert_eq!(
            SongMetadata::from_node(doc.root_element())
                .hand_parts
                .unwrap()[2],
            key
        );
    }

    #[test]
    fn parses_documented_fields_and_ignores_group_references() {
        let mut index = Index::default();
        index.parse_xml(&xml(FIXTURE_BASE64, "Reflected Light"));
        let found = index.get(&md5::compute(b"abc").0).unwrap();
        assert_eq!(found.title, "Reflected Light");
        assert_eq!(found.subtitle, "Étude");
        assert_eq!(found.composer, "C. Debussy");
        assert_eq!(found.arranger, "A. Test");
        assert_eq!(found.copyright, "Copyright text");
        assert_eq!(found.license, "CC BY");
        assert_eq!(found.tags, "piano;classical");
        assert_eq!(found.famous_by, "Artist");
        assert_eq!(found.finger_hints, "t1:12s3 m2:-0");
        assert!(parse_id("not-a-record").is_none());
    }

    #[test]
    fn associates_nested_groups_with_song_records_without_losing_memberships() {
        let xml = format!(
            r#"<SynthesiaMetadata Version="1"><Songs><Song UniqueId="{id}" Title="Study" /></Songs><Groups><Group Name="Lessons"><Group Name="Scales"><Song UniqueId="{id}" /></Group></Group><Group Name="Favorites"><Song UniqueId="{id}" /></Group></Groups></SynthesiaMetadata>"#,
            id = FIXTURE_HEX
        );
        let mut index = Index::default();
        index.parse_xml(&xml);
        let metadata = index.get(&md5::compute(b"abc").0).unwrap();
        assert_eq!(
            metadata.groups,
            [
                vec![String::from("Lessons"), String::from("Scales")],
                vec![String::from("Favorites")]
            ]
        );
        let cancel = std::sync::atomic::AtomicBool::new(false);
        assert_eq!(
            index.group_children(&[], &cancel).unwrap(),
            ["Favorites", "Lessons"]
        );
        assert_eq!(
            index
                .group_children(&[String::from("Lessons")], &cancel)
                .unwrap(),
            ["Scales"]
        );
        cancel.store(true, std::sync::atomic::Ordering::Release);
        assert!(index.group_children(&[], &cancel).is_none());
    }

    #[test]
    fn audit_regression_group_membership_budget() {
        let mut index = Index::default();
        let mut groups = String::new();
        for n in 0..MAX_MEMBERSHIPS_PER_SONG + 10 {
            groups.push_str(&format!(r#"<Group Name="G{n}"><Song UniqueId="{FIXTURE_HEX}"/><Song UniqueId="{FIXTURE_HEX}"/></Group>"#));
        }
        let xml = format!(
            r#"<SynthesiaMetadata Version="1"><Songs><Song UniqueId="{FIXTURE_HEX}"/></Songs><Groups>{groups}</Groups></SynthesiaMetadata>"#
        );
        index.parse_xml(&xml);
        assert_eq!(
            index.get(&md5::compute(b"abc").0).unwrap().groups.len(),
            MAX_MEMBERSHIPS_PER_SONG
        );
        assert!(index.limited);
        assert!(index.group_bytes <= MAX_GROUP_BYTES);
        // Exercise the aggregate limit without allocating 32 MiB of clones.
        let mut index = Index {
            group_bytes: MAX_GROUP_BYTES - 8,
            ..Index::default()
        };
        index.parse_xml(&xml);
        assert!(
            index
                .get(&md5::compute(b"abc").0)
                .unwrap()
                .groups
                .is_empty()
        );
        assert!(index.limited);
        let mut index = Index {
            group_references: MAX_GROUP_REFERENCES,
            ..Index::default()
        };
        index.parse_xml(&xml);
        assert!(
            index
                .get(&md5::compute(b"abc").0)
                .unwrap()
                .groups
                .is_empty()
        );
        assert!(index.limited);
    }

    #[test]
    fn caps_group_nesting_depth() {
        let mut xml = format!(
            "<SynthesiaMetadata Version=\"1\"><Songs><Song UniqueId=\"{FIXTURE_HEX}\" /></Songs><Groups>"
        );
        for depth in 0..MAX_GROUP_DEPTH + 2 {
            xml.push_str(&format!("<Group Name=\"G{depth}\">"));
        }
        xml.push_str(&format!("<Song UniqueId=\"{FIXTURE_HEX}\" />"));
        for _ in 0..MAX_GROUP_DEPTH + 2 {
            xml.push_str("</Group>");
        }
        xml.push_str("</Groups></SynthesiaMetadata>");
        let mut index = Index::default();
        index.parse_xml(&xml);
        let metadata = index.get(&md5::compute(b"abc").0).unwrap();
        assert!(metadata.groups.is_empty());
    }

    #[test]
    fn associates_by_base64_and_hex_md5_of_file_bytes() {
        let no_pad = STANDARD_NO_PAD.encode(md5::compute(b"abc").0);
        for id in [FIXTURE_BASE64.to_owned(), FIXTURE_HEX.to_owned(), no_pad] {
            let dir = temp_dir();
            let midi = dir.join("fixture.mid");
            let sidecar = dir.join("catalog.synthesia");
            fs::write(&midi, b"abc").unwrap();
            fs::write(&sidecar, xml(&id, "Matched Song")).unwrap();
            let mut cache = Cache::default();
            cache.replace_sidecars(vec![sidecar]);
            let metadata = cache.for_song(&midi).unwrap();
            assert_eq!(metadata.title, "Matched Song");
            assert_eq!(metadata.finger_hints, "t1:12s3 m2:-0");
            assert_eq!(
                metadata.named_bookmarks,
                [
                    NamedBookmark {
                        measure: 1,
                        name: "Intro".into()
                    },
                    NamedBookmark {
                        measure: 4,
                        name: "Chorus".into()
                    },
                ]
            );
            assert_eq!(
                metadata.timed_bookmarks(&[0., 2., 4., 6.], 6.),
                [
                    TimedNamedBookmark {
                        at: 0.,
                        name: "Intro".into()
                    },
                    TimedNamedBookmark {
                        at: 6.,
                        name: "Chorus".into()
                    },
                ]
            );
            assert!(metadata.timed_bookmarks(&[], 6.).is_empty());
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn rejects_wrong_root_or_version_and_ambiguous_ids() {
        let mut index = Index::default();
        index.parse_xml(&xml(FIXTURE_BASE64, "First"));
        index.parse_xml(&xml(FIXTURE_HEX, "Second"));
        assert!(index.get(&md5::compute(b"abc").0).is_none());

        let mut version = Index::default();
        version.parse_xml(&xml(FIXTURE_BASE64, "Known").replace("Version=\"1\"", "Version=\"2\""));
        assert!(version.records.is_empty());

        let mut root = Index::default();
        root.parse_xml(&xml(FIXTURE_BASE64, "Known").replace("SynthesiaMetadata", "Other"));
        assert!(root.records.is_empty());
    }

    #[test]
    fn audit_regression_metadata_cache_identity_and_special_files() {
        use std::os::unix::ffi::OsStrExt;
        let dir = temp_dir();
        let song = dir.join("song.mid");
        let sidecar = dir.join("catalog.synthesia");
        let fifo = dir.join("fifo.synthesia");
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: private scratch path, valid NUL-terminated name.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        fs::write(&song, b"abc").unwrap();
        fs::write(&sidecar, xml(FIXTURE_HEX, "First")).unwrap();
        let paths = vec![fifo.clone(), sidecar.clone()];
        let mut cache = Cache::default();
        cache.replace_sidecars(paths.clone());
        assert_eq!(cache.for_song(&song).unwrap().title, "First");
        let stamp = FileStamp::read(&song);
        // Simulate an earlier read failure with an otherwise identical stamp.
        cache.songs.insert(song.clone(), (stamp, None));
        assert!(cache.song_digest_pending(&song, stamp));
        assert_eq!(cache.for_song(&song).unwrap().title, "First");
        assert!(!cache.song_digest_pending(&song, stamp));
        // If text and digest observe different identities, discard the digest.
        assert!(cache.song_digest_pending(&song, None));
        assert!(cache.cached_for_song(&song).is_none());
        assert_eq!(cache.for_song(&song).unwrap().title, "First");
        assert!(cache.for_song(&fifo).is_none());
        cache.replace_sidecars(paths.clone());
        assert!(cache.index.is_some());
        fs::write(&sidecar, xml(FIXTURE_HEX, "Other")).unwrap();
        cache.replace_sidecars(paths);
        assert!(cache.index.is_none());
        assert_eq!(cache.for_song(&song).unwrap().title, "Other");
        fs::write(&song, b"xyz").unwrap();
        assert!(cache.for_song(&song).is_none());
        fs::write(&song, b"abc").unwrap();
        assert_eq!(cache.for_song(&song).unwrap().title, "Other");
        assert!(persistence::read_regular_bytes(&fifo, 1024).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn audit_regression_sidecar_retry_keeps_identity_until_recovery() {
        let dir = temp_dir();
        let sidecar = dir.join("catalog.synthesia");
        fs::write(&sidecar, xml(FIXTURE_HEX, "Recovered")).unwrap();
        let paths = vec![sidecar];
        let mut cache = Cache::default();
        cache.replace_sidecars(paths.clone());
        let fail = |paths: &[PathBuf]| {
            Index::load_files_with(paths, |_, _| {
                Err(std::io::Error::other("injected transient read error"))
            })
        };
        cache.index = Some(Arc::new(fail(&paths)));
        assert!(cache.limited());
        let before = Arc::clone(cache.index.as_ref().unwrap());
        cache.replace_sidecars_with(paths.clone(), fail);
        assert!(Arc::ptr_eq(&before, cache.index.as_ref().unwrap()));
        cache.replace_sidecars(paths.clone());
        assert!(!cache.limited());
        let recovered = Arc::clone(cache.index.as_ref().unwrap());
        assert_eq!(
            recovered.get(&md5::compute(b"abc").0).unwrap().title,
            "Recovered"
        );
        cache.replace_sidecars(paths);
        assert!(Arc::ptr_eq(&recovered, cache.index.as_ref().unwrap()));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn ignores_oversized_sidecar_and_song_files() {
        let dir = temp_dir();
        let sidecar = dir.join("large.synthesia");
        let file = fs::File::create(&sidecar).unwrap();
        file.set_len(MAX_SIDECAR_BYTES + 1).unwrap();
        assert!(
            Index::load_files(std::slice::from_ref(&sidecar))
                .records
                .is_empty()
        );

        let song = dir.join("large.mid");
        let file = fs::File::create(&song).unwrap();
        file.set_len(MAX_SONG_BYTES + 1).unwrap();
        let mut cache = Cache::default();
        cache.replace_sidecars(vec![sidecar]);
        assert!(cache.for_song(&song).is_none());
        let _ = fs::remove_dir_all(dir);
    }
}
