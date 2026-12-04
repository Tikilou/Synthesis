// SPDX-License-Identifier: AGPL-3.0-only
//! Background catalog preparation. GTK only reads a published snapshot;
//! a new request never publishes a partially constructed index.
use crate::{midi, persistence::FileStamp, synthesia_metadata};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

const MAX_SONG_TEXT: usize = 1024 * 1024;
const MAX_TOTAL_TEXT: usize = 64 * 1024 * 1024;

#[derive(Default)]
pub struct SearchText {
    pub copyright: String,
    pub body: String,
}
impl SearchText {
    fn bytes(&self) -> usize {
        self.copyright
            .capacity()
            .saturating_add(self.body.capacity())
    }
    fn from_metadata(metadata: &[midi::TrackMetadata]) -> Option<Self> {
        fn append(
            target: &mut String,
            first: &mut bool,
            value: &str,
            remaining: usize,
        ) -> Option<()> {
            let separator = usize::from(!*first);
            if target
                .len()
                .saturating_add(value.len())
                .saturating_add(separator)
                > remaining
            {
                return None;
            }
            if !*first {
                target.push(' ');
            }
            *first = false;
            target.push_str(value);
            Some(())
        }
        let mut result = Self::default();
        let mut first = true;
        for value in metadata.iter().filter_map(|item| item.copyright.as_deref()) {
            append(&mut result.copyright, &mut first, value, MAX_SONG_TEXT)?;
        }
        first = true;
        let remaining = MAX_SONG_TEXT - result.copyright.len();
        for value in metadata.iter().flat_map(|item| {
            item.text
                .iter()
                .chain(item.lyrics.iter())
                .chain(item.markers.iter())
                .chain(item.cue_points.iter())
                .chain(item.track_name.iter())
                .chain(item.instrument_name.iter())
                .chain(item.copyright.iter())
        }) {
            append(&mut result.body, &mut first, value, remaining)?;
        }
        result.copyright.shrink_to_fit();
        result.body.shrink_to_fit();
        Some(result)
    }
}

#[derive(Clone)]
struct TextEntry {
    stamp: Option<FileStamp>,
    text: Option<Arc<SearchText>>,
    retro: Option<Arc<retro_midi::Info>>,
    oversized: bool,
    // I/O failures are not evidence that the format is permanently invalid.
    retry: bool,
}
#[derive(Default)]
pub struct Snapshot {
    pub catalog: synthesia_metadata::Cache,
    texts: HashMap<PathBuf, TextEntry>,
    pub limited: bool,
}
impl Snapshot {
    pub fn text(&self, path: &Path) -> Option<&SearchText> {
        self.texts.get(path)?.text.as_deref()
    }
    pub fn retro_info(&self, path: &Path) -> Option<&retro_midi::Info> {
        self.texts.get(path)?.retro.as_deref()
    }
    pub fn current_retro_info(&self, path: &Path) -> Option<&retro_midi::Info> {
        let entry = self.texts.get(path)?;
        if entry.stamp != FileStamp::read(path) {
            return None;
        }
        entry.retro.as_deref()
    }
    fn same_snapshot(&self, other: &Self) -> bool {
        self.limited == other.limited
            && self.catalog.same_snapshot(&other.catalog)
            && self.texts.len() == other.texts.len()
            && self.texts.iter().all(|(path, entry)| {
                other.texts.get(path).is_some_and(|previous| {
                    entry.stamp == previous.stamp
                        && entry.oversized == previous.oversized
                        && entry.retry == previous.retry
                        && entry.retro == previous.retro
                        && match (&entry.text, &previous.text) {
                            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                            (None, None) => true,
                            _ => false,
                        }
                })
            })
    }
    fn build(
        paths: &[PathBuf],
        sidecars: &[PathBuf],
        previous: &Self,
        cancel: &AtomicBool,
    ) -> Option<Self> {
        let mut catalog = previous.catalog.clone();
        catalog.replace_sidecars(sidecars.to_vec());
        catalog.retain_songs(paths);
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        catalog.prepare();
        let mut result = Self {
            limited: catalog.limited(),
            catalog,
            ..Self::default()
        };
        let mut used = 0usize;
        for path in paths {
            if cancel.load(Ordering::Acquire) {
                return None;
            }
            result.catalog.index_song(path);
            let stamp = FileStamp::read(path);
            result.limited |= result.catalog.song_digest_pending(path, stamp);
            let entry = previous
                .texts
                .get(path)
                .filter(|entry| entry.stamp == stamp && !entry.retry)
                .cloned()
                .unwrap_or_else(|| {
                    let (text, retro, oversized, retry) =
                        match stamp.map(|_| midi::load_metadata_with_retro(path)) {
                            Some(Ok((metadata, retro))) => {
                                let retro = retro.map(Arc::new);
                                match SearchText::from_metadata(&metadata) {
                                    Some(text) => (Some(Arc::new(text)), retro, false, false),
                                    None => (None, retro, true, false),
                                }
                            }
                            Some(Err(midi::MetadataLoadError::Parse(error))) => {
                                (None, None, error.is_resource_limit(), false)
                            }
                            Some(Err(midi::MetadataLoadError::Read)) | None => {
                                (None, None, false, true)
                            }
                        };
                    TextEntry {
                        stamp,
                        text,
                        retro,
                        oversized,
                        retry,
                    }
                });
            let after = FileStamp::read(path);
            if after != stamp {
                result.catalog.song_digest_pending(path, after);
                result.limited = true;
                continue;
            }
            result.limited |= entry.oversized || entry.retry;
            let bytes = entry
                .text
                .as_ref()
                .map_or(0, |text| text.bytes())
                .saturating_add(entry.retro.as_ref().map_or(0, |info| {
                    info.title
                        .capacity()
                        .saturating_add(
                            info.track_titles
                                .capacity()
                                .saturating_mul(std::mem::size_of::<String>()),
                        )
                        .saturating_add(
                            info.track_titles
                                .iter()
                                .map(String::capacity)
                                .sum::<usize>(),
                        )
                }));
            if used.saturating_add(bytes) > MAX_TOTAL_TEXT {
                result.limited = true;
                continue;
            }
            used += bytes;
            result.texts.insert(path.clone(), entry);
        }
        (!cancel.load(Ordering::Acquire)).then_some(result)
    }
}

pub struct Job {
    paths: Vec<PathBuf>,
    sidecars: Vec<PathBuf>,
    cancel: Arc<AtomicBool>,
    receiver: mpsc::Receiver<Option<Arc<Snapshot>>>,
}
impl Job {
    pub fn start(
        paths: Vec<PathBuf>,
        sidecars: Vec<PathBuf>,
        previous: Arc<Snapshot>,
    ) -> std::io::Result<Self> {
        let (tx, receiver) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let worker_paths = paths.clone();
        let worker_sidecars = sidecars.clone();
        std::thread::Builder::new()
            .name("osyn-library-index".into())
            .spawn(move || {
                let result =
                    Snapshot::build(&worker_paths, &worker_sidecars, &previous, &worker_cancel)
                        .and_then(|snapshot| {
                            let unchanged = snapshot.same_snapshot(&previous);
                            if worker_cancel.load(Ordering::Acquire) {
                                None
                            } else if unchanged {
                                Some(previous)
                            } else {
                                Some(Arc::new(snapshot))
                            }
                        });
                let _ = tx.try_send(result);
            })?;
        Ok(Self {
            paths,
            sidecars,
            cancel,
            receiver,
        })
    }
    pub fn matches(&self, paths: &[PathBuf], sidecars: &[PathBuf]) -> bool {
        self.paths == paths && self.sidecars == sidecars && !self.cancel.load(Ordering::Acquire)
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub fn poll(&self) -> Result<Option<Arc<Snapshot>>, mpsc::TryRecvError> {
        self.receiver.try_recv()
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audit_regression_library_index_snapshot_is_immutable_and_cancelable() {
        let root = std::env::temp_dir().join(format!("osyn-library-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("song.mid");
        let write = |text: &[u8; 3]| {
            let mut track = vec![0, 0xff, 1, 3];
            track.extend_from_slice(text);
            track.extend_from_slice(&[0, 0x90, 60, 100, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0]);
            let mut midi = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
            midi.extend_from_slice(&(track.len() as u32).to_be_bytes());
            midi.extend(track);
            std::fs::write(&path, midi).unwrap();
        };
        write(b"old");
        let cancel = AtomicBool::new(false);
        let paths = vec![path.clone()];
        let first = Snapshot::build(&paths, &[], &Snapshot::default(), &cancel).unwrap();
        assert!(first.text(&path).unwrap().body.contains("old"));
        // A read error recorded for this very stamp must be retried without
        // relying on a filesystem change to invalidate the negative cache.
        let mut failed = Snapshot::build(&paths, &[], &first, &cancel).unwrap();
        let entry = failed.texts.get_mut(&path).unwrap();
        entry.text = None;
        entry.retry = true;
        failed.limited = true;
        let recovered = Snapshot::build(&paths, &[], &failed, &cancel).unwrap();
        assert!(recovered.text(&path).unwrap().body.contains("old"));
        assert!(!recovered.limited);
        let first = Arc::new(first);
        let unchanged = Job::start(paths.clone(), vec![], Arc::clone(&first)).unwrap();
        let unchanged = unchanged
            .receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&first, &unchanged));
        write(b"new");
        let changed = Job::start(paths.clone(), vec![], Arc::clone(&first)).unwrap();
        let second = changed
            .receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(second.text(&path).unwrap().body.contains("new"));
        assert!(first.text(&path).unwrap().body.contains("old"));
        cancel.store(true, Ordering::Release);
        assert!(Snapshot::build(&paths, &[], &second, &cancel).is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
