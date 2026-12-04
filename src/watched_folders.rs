// SPDX-License-Identifier: AGPL-3.0-only
use crate::persistence::Snapshot;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const HEADER: &str = "OWATCH1";
const MAX_FOLDERS: usize = 64;
const MAX_DIR_ENTRIES: usize = 30_000;
const MAX_SIDECAR_FILES: usize = 512;
const MAX_MUSICXML_CANDIDATES: usize = 128;
const MAX_FILE_BYTES: u64 = 64 * 1024;

pub struct Store {
    path: PathBuf,
    folders: Vec<PathBuf>,
    snapshot: Snapshot,
}
impl Store {
    pub fn default_path() -> PathBuf {
        crate::history::History::default_path().with_file_name("watched_folders.tsv")
    }
    pub fn load(path: PathBuf) -> Self {
        let mut snapshot = Snapshot::load(&path, MAX_FILE_BYTES, &[HEADER], None);
        let mut folders = Vec::new();
        let mut invalid = false;
        if let Some(raw) = snapshot.text() {
            for (i, line) in raw.lines().skip(1).enumerate() {
                if i >= MAX_FOLDERS {
                    invalid = true;
                    break;
                }
                let decoded = (line.len() <= 16384)
                    .then(|| crate::persistence::decode_hex(line))
                    .flatten();
                match decoded.map(PathBuf::from) {
                    Some(p)
                        if p.is_absolute()
                            && !folders.contains(&p)
                            && !p.to_string_lossy().contains('\0') =>
                    {
                        folders.push(p)
                    }
                    _ => invalid = true,
                }
            }
        }
        if invalid {
            snapshot = Snapshot::Unreadable;
        }
        Self {
            path,
            folders,
            snapshot,
        }
    }
    pub fn user_default() -> Self {
        Self::load(Self::default_path())
    }
    pub fn folders(&self) -> &[PathBuf] {
        &self.folders
    }
    pub fn add(&mut self, folder: &Path) -> io::Result<bool> {
        if !folder.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "dossier inexistant",
            ));
        }
        let canonical = folder.canonicalize()?;
        if self.folders.contains(&canonical) {
            return Ok(false);
        }
        if self.folders.len() >= MAX_FOLDERS {
            return Err(io::Error::other("limite de dossiers atteinte"));
        }
        self.folders.push(canonical);
        if let Err(e) = self.save() {
            self.folders.pop();
            return Err(e);
        }
        Ok(true)
    }
    pub fn remove(&mut self, index: usize) -> io::Result<()> {
        if index >= self.folders.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "dossier inconnu",
            ));
        }
        let removed = self.folders.remove(index);
        if let Err(err) = self.save() {
            self.folders.insert(index, removed);
            return Err(err);
        }
        Ok(())
    }
    fn save(&mut self) -> io::Result<()> {
        self.snapshot.replace(&self.path, MAX_FILE_BYTES, |file| {
            writeln!(file, "{HEADER}")?;
            for folder in &self.folders {
                let name = folder.to_str().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "chemin non UTF-8")
                })?;
                if name.len() > 8192 || name.contains('\0') {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Chemin invalide ou trop long",
                    ));
                }
                for byte in name.bytes() {
                    write!(file, "{byte:02x}")?;
                }
                writeln!(file)?;
            }
            Ok(())
        })
    }
}
/// File identity and change times invalidate both positive and negative
/// validation results. ctime also detects rewrites that preserve mtime/size.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    dev: u64,
    ino: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl FileStamp {
    fn read(path: &Path) -> Option<Self> {
        let m = fs::symlink_metadata(path).ok()?;
        m.is_file().then_some(Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.size(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Validation {
    Valid,
    Invalid,
    Retry(u64),
}

#[derive(Default)]
pub struct ScanCache {
    prefs: Option<crate::musicxml_prefs::Preferences>,
    xml: HashMap<PathBuf, (FileStamp, Validation)>,
    generation: u64,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct ScanLimits {
    pub traversal_truncated: bool,
    pub sidecars_truncated: bool,
    pub musicxml_pending: usize,
    pub musicxml_retry: usize,
    pub traversal_errors: usize,
}

impl ScanLimits {
    pub(crate) fn partial(self) -> bool {
        self.traversal_truncated
            || self.sidecars_truncated
            || self.musicxml_retry > 0
            || self.traversal_errors > 0
    }
    pub fn status(self) -> Option<&'static str> {
        match (self.partial(), self.musicxml_pending > 0) {
            (true, true) => Some("Index partiel / analyse XML…"),
            (true, false) => Some("Index partiel (limites ou lectures)"),
            (false, true) => Some("Analyse MusicXML…"),
            (false, false) => None,
        }
    }
}

#[derive(Default)]
pub struct ScanResults {
    pub songs: Vec<PathBuf>,
    pub sidecars: Vec<PathBuf>,
    pub cache: ScanCache,
    pub limits: ScanLimits,
}

/// Start a scan without cached validations.
pub fn scan_with_sidecars(root: &Path, folders: &[PathBuf]) -> ScanResults {
    scan_with_cache(root, folders, ScanCache::default())
}

/// Walk bounded directories, then validate at most 128 new MusicXML
/// candidates per pass. Subsequent passes resume from the cache rather than
/// permanently excluding everything after candidate 128.
pub fn scan_with_cache(root: &Path, folders: &[PathBuf], cache: ScanCache) -> ScanResults {
    scan_cancelable(root, folders, cache, || false).expect("noncancelable scan")
}
pub fn scan_cancelable(
    root: &Path,
    folders: &[PathBuf],
    cache: ScanCache,
    canceled: impl Fn() -> bool,
) -> Option<ScanResults> {
    scan_with_validator(
        root,
        folders,
        cache,
        canceled,
        crate::midi::validate_library_score,
    )
}

fn scan_with_validator(
    root: &Path,
    folders: &[PathBuf],
    mut cache: ScanCache,
    canceled: impl Fn() -> bool,
    validate: impl Fn(&Path) -> Result<(), crate::midi::MetadataLoadError>,
) -> Option<ScanResults> {
    if canceled() {
        return None;
    }
    let mut output = Vec::new();
    let mut sidecars = Vec::new();
    let mut candidates = Vec::new();
    let mut limits = ScanLimits::default();
    let prefs = crate::musicxml_prefs::Preferences::load(&crate::musicxml_prefs::default_path());
    if cache.prefs != Some(prefs) {
        cache.xml.clear();
        cache.prefs = Some(prefs);
    }
    cache.generation = cache.generation.saturating_add(1);
    let mut dirs = vec![(root.to_path_buf(), true)];
    let imported = crate::imported::library_dir();
    dirs.extend(folders.iter().map(|path| (path.clone(), *path == imported)));
    let mut visited = HashSet::new();
    let mut inspected = 0usize;
    while let Some((dir, optional)) = dirs.pop() {
        if canceled() {
            return None;
        }
        if inspected >= MAX_DIR_ENTRIES {
            limits.traversal_truncated = true;
            break;
        }
        let identity = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        if !visited.insert(identity) {
            continue;
        }
        let directory_entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) => {
                if !(optional && error.kind() == io::ErrorKind::NotFound) {
                    limits.traversal_errors += 1;
                }
                continue;
            }
        };
        let remaining = MAX_DIR_ENTRIES - inspected;
        let mut entries = Vec::new();
        for entry in directory_entries.take(remaining + 1) {
            if canceled() {
                return None;
            }
            entries.push(entry);
        }
        if entries.len() > remaining {
            limits.traversal_truncated = true;
            entries.truncate(remaining);
        }
        inspected += entries.len();
        let mut entries: Vec<_> = entries
            .into_iter()
            .filter_map(|entry| match entry {
                Ok(entry) => Some(entry),
                Err(_) => {
                    limits.traversal_errors += 1;
                    None
                }
            })
            .collect();
        entries.sort_unstable_by_key(|entry| entry.file_name());
        for entry in entries {
            if canceled() {
                return None;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                limits.traversal_errors += 1;
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                dirs.push((path, false));
            } else if kind.is_file() {
                match path
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("mid" | "midi" | "kar" | "rmi") => output.push(path),
                    Some(ext) if retro_midi::EXTENSIONS.contains(&ext) => output.push(path),
                    Some("musicxml" | "mxl") => candidates.push((0, path)),
                    Some("xml") => candidates.push((1, path)),
                    Some("synthesia") => sidecars.push(path),
                    _ => {}
                }
            }
        }
    }

    // Prefer explicit MusicXML extensions. Within each group, stable path
    // order avoids read_dir-order-dependent starvation.
    candidates.sort_unstable();
    candidates.dedup();
    let mut next_cache = HashMap::new();
    let mut work = Vec::new();
    for (priority, path) in candidates {
        if canceled() {
            return None;
        }
        let Some(stamp) = FileStamp::read(&path) else {
            limits.traversal_errors += 1;
            continue;
        };
        match cache
            .xml
            .get(&path)
            .filter(|(old, _)| *old == stamp)
            .map(|(_, status)| *status)
        {
            Some(Validation::Valid) => {
                next_cache.insert(path.clone(), (stamp, Validation::Valid));
                output.push(path);
            }
            Some(Validation::Invalid) => {
                next_cache.insert(path, (stamp, Validation::Invalid));
            }
            Some(Validation::Retry(last)) => work.push((true, last, priority, path, stamp)),
            None => work.push((false, 0, priority, path, stamp)),
        }
    }
    // Never-attempted candidates first; oldest temporary failures first
    // among retries, so a permanently unreadable prefix cannot starve them.
    work.sort_unstable_by(|a, b| (&a.0, &a.1, &a.2, &a.3).cmp(&(&b.0, &b.1, &b.2, &b.3)));
    for (index, (retry, last, _, path, stamp)) in work.into_iter().enumerate() {
        if canceled() {
            return None;
        }
        if index >= MAX_MUSICXML_CANDIDATES {
            if retry {
                limits.musicxml_retry += 1;
                next_cache.insert(path, (stamp, Validation::Retry(last)));
            } else {
                limits.musicxml_pending += 1;
            }
            continue;
        }
        let status = if stamp.size == 0 || stamp.size > crate::midi::MAX_SCORE_BYTES {
            Validation::Invalid
        } else {
            match validate(&path) {
                Ok(()) => Validation::Valid,
                Err(crate::midi::MetadataLoadError::Parse(_)) => Validation::Invalid,
                Err(crate::midi::MetadataLoadError::Read) => Validation::Retry(cache.generation),
            }
        };
        if FileStamp::read(&path) != Some(stamp) {
            limits.traversal_errors += 1;
            continue;
        }
        next_cache.insert(path.clone(), (stamp, status));
        match status {
            Validation::Valid => output.push(path),
            Validation::Retry(_) => limits.musicxml_retry += 1,
            Validation::Invalid => {}
        }
    }
    cache.xml = next_cache;
    // Compute normalized natural-sort keys once, rather than allocating
    // two titles and two vectors on each comparison.
    let mut keyed: Vec<_> = output
        .into_iter()
        .map(|path| {
            let name = path
                .file_name()
                .map(|name| crate::midi::display_name(&name.to_string_lossy()))
                .unwrap_or_default();
            (natural_key(&name), path)
        })
        .collect();
    keyed.sort_unstable_by(|(left_key, left), (right_key, right)| {
        natural_cmp_keys(left_key, right_key).then_with(|| left.cmp(right))
    });
    let mut output: Vec<_> = keyed.into_iter().map(|(_, path)| path).collect();
    output.dedup();
    sidecars.sort();
    sidecars.dedup();
    limits.sidecars_truncated = sidecars.len() > MAX_SIDECAR_FILES;
    sidecars.truncate(MAX_SIDECAR_FILES);
    (!canceled()).then_some(ScanResults {
        songs: output,
        sidecars,
        cache,
        limits,
    })
}

/// Compare song titles in natural order so numeric runs sort by value
/// (`Piece 2` before `Piece 10`) rather than by their first digit.
pub(crate) fn natural_key(value: &str) -> Vec<char> {
    value.chars().flat_map(char::to_lowercase).collect()
}
pub(crate) fn natural_cmp_keys(left: &[char], right: &[char]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut i, mut j) = (0, 0);
    while i < left.len() && j < right.len() {
        if left[i].is_ascii_digit() && right[j].is_ascii_digit() {
            let (left_end, right_end) = (
                (i..left.len())
                    .find(|&index| !left[index].is_ascii_digit())
                    .unwrap_or(left.len()),
                (j..right.len())
                    .find(|&index| !right[index].is_ascii_digit())
                    .unwrap_or(right.len()),
            );
            let left_significant = (i..left_end)
                .find(|&index| left[index] != '0')
                .unwrap_or(left_end);
            let right_significant = (j..right_end)
                .find(|&index| right[index] != '0')
                .unwrap_or(right_end);
            let left_digits = &left[left_significant..left_end];
            let right_digits = &right[right_significant..right_end];
            let numeric_order = left_digits
                .len()
                .cmp(&right_digits.len())
                .then_with(|| left_digits.cmp(right_digits));
            if numeric_order != Ordering::Equal {
                return numeric_order;
            }
            let width_order = (left_end - i).cmp(&(right_end - j));
            if width_order != Ordering::Equal {
                return width_order;
            }
            i = left_end;
            j = right_end;
        } else {
            let order = left[i].cmp(&right[j]);
            if order != Ordering::Equal {
                return order;
            }
            i += 1;
            j += 1;
        }
    }
    left.len().cmp(&right.len())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folders_are_reloaded_and_removed_transactionally() {
        let temp = std::env::temp_dir().join(format!("osynth-watch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(temp.join("dir with space")).unwrap();
        let path = temp.join("config.tsv");
        let mut store = Store::load(path.clone());
        assert!(store.add(&temp.join("dir with space")).unwrap());
        assert!(!store.add(&temp.join("dir with space")).unwrap());
        assert_eq!(Store::load(path.clone()).folders().len(), 1);
        assert!(store.remove(5).is_err());
        assert_eq!(Store::load(path.clone()).folders().len(), 1);
        store.remove(0).unwrap();
        assert!(Store::load(path).folders().is_empty());
        let _ = fs::remove_dir_all(temp);
    }
    #[test]
    fn overlapping_roots_and_symlink_loops_do_not_duplicate_songs() {
        let temp = std::env::temp_dir().join(format!("osynth-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(temp.join("a/b")).unwrap();
        fs::write(temp.join("a/b/real.MID"), b"midi").unwrap();
        fs::write(temp.join("a/b/catalog.synthesia"), b"metadata").unwrap();
        fs::write(temp.join("a/b/ignore.wav"), b"sound").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(temp.join("a"), temp.join("a/b/loop")).unwrap();
        let found = scan_with_sidecars(&temp.join("a"), &[temp.join("a/b")]);
        assert_eq!(found.songs, vec![temp.join("a/b/real.MID")]);
        assert_eq!(found.sidecars, vec![temp.join("a/b/catalog.synthesia")]);
        let _ = fs::remove_dir_all(temp);
    }

    #[test]
    fn lexically_aliased_roots_do_not_duplicate_songs() {
        let temp = std::env::temp_dir().join(format!("osynth-scan-alias-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        let library = temp.join("library");
        fs::create_dir_all(library.join("nested")).unwrap();
        let song = library.join("nested/song.mid");
        fs::write(&song, b"midi").unwrap();

        let alias = library.join("nested/..");
        let found = scan_with_sidecars(&library, &[alias]);

        assert_eq!(found.songs.len(), 1);
        assert_eq!(
            found.songs[0].canonicalize().unwrap(),
            song.canonicalize().unwrap()
        );
        let _ = fs::remove_dir_all(temp);
    }

    #[test]
    fn scan_indexes_valid_musicxml_and_skips_unrelated_xml() {
        let temp = std::env::temp_dir().join(format!("osynth-scan-xml-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();
        let score = br#"<score-partwise><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>4</duration></note></measure></part></score-partwise>"#;
        fs::write(temp.join("score.xml"), score).unwrap();
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        archive
            .start_file(
                "META-INF/container.xml",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        use std::io::Write;
        archive.write_all(b"<container><rootfiles><rootfile full-path=\"score.musicxml\"/></rootfiles></container>").unwrap();
        archive
            .start_file("score.musicxml", zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(score).unwrap();
        fs::write(
            temp.join("score.mxl"),
            archive.finish().unwrap().into_inner(),
        )
        .unwrap();
        fs::write(temp.join("readme.xml"), b"<root>ordinary XML</root>").unwrap();
        let found = scan_with_sidecars(&temp, &[]);
        assert_eq!(
            found.songs,
            vec![temp.join("score.mxl"), temp.join("score.xml")]
        );
        let _ = fs::remove_dir_all(temp);
    }

    #[test]
    fn audit_regression_progressive_musicxml_scan_prioritizes_and_invalidates_cache() {
        let temp = std::env::temp_dir().join(format!("osynth-progressive-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();
        let score = br#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
        for i in 0..129 {
            fs::write(temp.join(format!("a-{i:03}.xml")), b"<other/>").unwrap();
            fs::write(temp.join(format!("z-{i:03}.musicxml")), score).unwrap();
        }
        let first = scan_with_sidecars(&temp, &[]);
        assert_eq!(first.songs.len(), 128);
        assert_eq!(first.limits.musicxml_pending, 130);
        let second = scan_with_cache(&temp, &[], first.cache);
        assert_eq!(second.songs.len(), 129);
        assert_eq!(second.limits.musicxml_pending, 2);
        let third = scan_with_cache(&temp, &[], second.cache);
        assert_eq!(third.songs.len(), 129);
        assert_eq!(third.limits.musicxml_pending, 0);
        fs::write(temp.join("z-000.musicxml"), b"<invalid/>").unwrap();
        fs::write(temp.join("a-000.xml"), score).unwrap();
        let fourth = scan_with_cache(&temp, &[], third.cache);
        assert_eq!(fourth.songs.len(), 129);
        assert!(fourth.songs.contains(&temp.join("a-000.xml")));
        assert!(!fourth.songs.contains(&temp.join("z-000.musicxml")));
        let _ = fs::remove_dir_all(temp);
    }

    #[test]
    fn audit_regression_xml_read_failures_retry_without_starving_new_files() {
        use std::cell::RefCell;
        let temp = std::env::temp_dir().join(format!("osynth-scan-retry-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();
        for i in 0..260 {
            fs::write(temp.join(format!("{i:03}.musicxml")), b"fixture").unwrap();
        }
        let unavailable = temp.join("unavailable");
        let attempts = RefCell::new(Vec::new());
        let fail = |path: &Path| {
            attempts.borrow_mut().push(path.to_owned());
            Err(crate::midi::MetadataLoadError::Read)
        };
        let first = scan_with_validator(
            &temp,
            std::slice::from_ref(&unavailable),
            ScanCache::default(),
            || false,
            fail,
        )
        .unwrap();
        assert_eq!(first.limits.musicxml_pending, 132);
        assert_eq!(first.limits.musicxml_retry, 128);
        assert_eq!(first.limits.traversal_errors, 1);
        assert!(first.limits.partial());
        assert_eq!(attempts.borrow().len(), 128);
        attempts.borrow_mut().clear();
        let second = scan_with_validator(&temp, &[], first.cache, || false, fail).unwrap();
        assert_eq!(second.limits.musicxml_pending, 4);
        assert_eq!(second.limits.musicxml_retry, 256);
        assert_eq!(attempts.borrow()[0], temp.join("128.musicxml"));
        attempts.borrow_mut().clear();
        let third = scan_with_validator(&temp, &[], second.cache, || false, fail).unwrap();
        assert_eq!(third.limits.musicxml_pending, 0);
        assert_eq!(third.limits.musicxml_retry, 260);
        assert_eq!(attempts.borrow()[0], temp.join("256.musicxml"));
        assert_eq!(attempts.borrow()[4], temp.join("000.musicxml"));
        attempts.borrow_mut().clear();
        // The oldest four failures (124–127) now precede the next batch.
        let recover = |path: &Path| {
            attempts.borrow_mut().push(path.to_owned());
            Ok(())
        };
        let fourth = scan_with_validator(&temp, &[], third.cache, || false, recover).unwrap();
        assert_eq!(attempts.borrow()[0], temp.join("124.musicxml"));
        assert_eq!(fourth.songs.len(), 128);
        assert_eq!(fourth.limits.musicxml_retry, 132);
        let fifth = scan_with_validator(&temp, &[], fourth.cache, || false, recover).unwrap();
        assert_eq!(fifth.songs.len(), 256);
        let sixth = scan_with_validator(&temp, &[], fifth.cache, || false, recover).unwrap();
        assert_eq!(sixth.songs.len(), 260);
        assert_eq!(sixth.limits.musicxml_retry, 0);
        assert!(!sixth.limits.partial());
        let _ = fs::remove_dir_all(temp);
    }

    #[test]
    fn audit_regression_watched_file_cannot_exceed_read_limit() {
        let temp = std::env::temp_dir().join(format!("osynth-watch-limit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();
        let path = temp.join("folders.tsv");
        let mut store = Store::load(path.clone());
        store.folders.push(PathBuf::from("/existing"));
        store.save().unwrap();
        let original = fs::read(&path).unwrap();
        for i in 0..40 {
            store
                .folders
                .push(PathBuf::from(format!("/{i}/{}", "a".repeat(1000))));
        }
        assert!(store.save().is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(Store::load(path).folders(), [PathBuf::from("/existing")]);
        let _ = fs::remove_dir_all(temp);
    }

    #[test]
    fn song_scan_sorts_numeric_title_runs_naturally() {
        let temp = std::env::temp_dir().join(format!("osynth-natural-sort-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();
        for name in ["Piece 10.mid", "Piece 2.mid", "Piece 1.mid", "piece 11.mid"] {
            fs::write(temp.join(name), b"midi").unwrap();
        }
        let found = scan_with_sidecars(&temp, &[]);
        let names = found
            .songs
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            ["Piece 1.mid", "Piece 2.mid", "Piece 10.mid", "piece 11.mid"]
        );
        let _ = fs::remove_dir_all(temp);
    }

    #[test]
    fn unavailable_watched_mount_survives_other_folder_edits_and_recovers() {
        let temp =
            std::env::temp_dir().join(format!("osynth-watch-missing-mount-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();
        let config = temp.join("watched.tsv");
        let missing = temp.join("external-drive/MIDI");
        let available = temp.join("local-music");
        fs::create_dir_all(&available).unwrap();

        let mut store = Store::load(config.clone());
        store.folders.push(missing.clone());
        store.save().unwrap();

        let reloaded = Store::load(config.clone());
        assert_eq!(reloaded.folders(), std::slice::from_ref(&missing));
        assert!(
            scan_with_sidecars(&temp.join("library"), reloaded.folders())
                .songs
                .is_empty()
        );

        let mut reloaded = reloaded;
        reloaded.add(&available).unwrap();
        let reloaded = Store::load(config.clone());
        assert_eq!(reloaded.folders(), &[missing.clone(), available.clone()]);

        fs::create_dir_all(&missing).unwrap();
        fs::write(missing.join("returned.mid"), b"midi").unwrap();
        assert_eq!(
            scan_with_sidecars(&temp.join("library"), reloaded.folders()).songs,
            vec![missing.join("returned.mid")]
        );
        let _ = fs::remove_dir_all(temp);
    }
}
