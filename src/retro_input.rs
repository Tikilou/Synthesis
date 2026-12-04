// SPDX-License-Identifier: AGPL-3.0-only
//! App-side import adapter and bounded asynchronous work. The converter
//! does not know about the GTK application, library or score parser.
use crate::midi::{self, MidiError, Song};
use retro_midi::Cancellation;
pub use retro_midi::{Format, Options};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
};
pub type Prepared = (Song, Vec<u8>, usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Open,
    Score,
    Preview,
    Setup,
    Import,
    Prefetch,
}
pub enum Outcome {
    Choice(retro_midi::Info),
    Loaded(PathBuf, Prepared, Option<u16>),
}
pub struct Job {
    pub path: PathBuf,
    pub intent: Intent,
    pub options: Options,
    cancel: Cancellation,
    rx: mpsc::Receiver<Result<Outcome, MidiError>>,
}
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}
pub fn is_retro(path: &Path) -> bool {
    Format::from_path(path).is_some()
}
pub fn convert_bytes(path: &Path, source: &[u8], options: Options) -> Result<Vec<u8>, MidiError> {
    convert_bytes_cancelled(path, source, options, &Cancellation::default())
}
fn convert_bytes_cancelled(
    path: &Path,
    source: &[u8],
    options: Options,
    cancel: &Cancellation,
) -> Result<Vec<u8>, MidiError> {
    cancel.check().map_err(MidiError)?;
    let gsf = if matches!(Format::from_path(path), Some(Format::Gsf | Format::MiniGsf)) {
        Some(retro_midi::prepare_gsf(path, source, options).map_err(MidiError)?)
    } else {
        None
    };
    cancel.check().map_err(MidiError)?;
    let key = gsf
        .as_ref()
        .map(|g| g.cache_key().to_owned())
        .or_else(|| retro_midi::cache_key(path, source, options));
    let cache = DiskCache::system();
    if let (Some(cache), Some(key)) = (&cache, &key)
        && let Some(bytes) = cache.lookup(key, |b| midi::parse(b, "cache.mid").is_ok())
    {
        cancel.check().map_err(MidiError)?;
        return Ok(bytes);
    }
    let bytes = match gsf {
        Some(g) => g.convert_cancelled(cancel),
        None => retro_midi::convert_cancelled(path, source, options, cancel),
    }
    .map_err(MidiError)?;
    cancel.check().map_err(MidiError)?;
    midi::parse(&bytes, "transcription.mid")?;
    cancel.check().map_err(MidiError)?;
    // Cache is best-effort: no overwrite of an existing entry, no
    // duplicate on races, bounded size with LRU eviction.
    if let (Some(cache), Some(key)) = (&cache, &key) {
        cache.store(key, &bytes);
    }
    cancel.check().map_err(MidiError)?;
    Ok(bytes)
}

/// Environment override of the transcription cache budget, in MiB.
/// `0` disables the disk cache (no read, no write). Invalid values fall
/// back to the default; values above `CACHE_MAX_MIB` are clamped.
pub const CACHE_LIMIT_ENV: &str = "OPEN_SYNTHESIA_RETRO_CACHE_MAX_MIB";
/// Default budget. A typical transcription is a few tens of KiB, so this
/// keeps thousands of entries while staying small next to a music library.
const CACHE_DEFAULT_MIB: u64 = 256;
const CACHE_MAX_MIB: u64 = 64 * 1024;
/// Independent bound on the number of entries (directory scan cost).
const CACHE_MAX_ENTRIES: usize = 4096;
const CACHE_LOCK: &str = ".lock";

fn cache_limit_from(value: Option<&std::ffi::OsStr>) -> u64 {
    value
        .and_then(|v| v.to_str())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(CACHE_DEFAULT_MIB)
        .min(CACHE_MAX_MIB)
        * 1024
        * 1024
}

/// Entries are `<sha256 hex>.mid`; nothing else in the directory (lock,
/// publication stages) is ever counted or removed by eviction.
fn is_entry_name(name: &str) -> bool {
    name.strip_suffix(".mid").is_some_and(|stem| {
        stem.len() == 64 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn generation_name(version: u32) -> String {
    format!("v{version}")
}

/// Advisory `flock` on a stable lock file per cache generation. Readers
/// and publishers hold it shared for the duration of their file access;
/// eviction and invalidation only run under a non-blocking exclusive lock,
/// so they never remove an entry that is being read or published. New
/// entries are published by `persistence::publish_unique` (private stage,
/// then atomic no-replace link), so a partial file is never visible.
fn open_cache_lock(dir: &Path, create: bool) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    if !std::fs::symlink_metadata(dir)?.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Cache directory is not a real directory",
        ));
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(dir.join(CACHE_LOCK))?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Cache lock is not a regular file",
        ));
    }
    Ok(file)
}
fn try_flock(file: &std::fs::File, op: libc::c_int) -> bool {
    use std::os::fd::AsRawFd;
    // SAFETY: valid owned descriptor; non-blocking advisory lock whose
    // lifetime is that of the descriptor.
    unsafe { libc::flock(file.as_raw_fd(), op | libc::LOCK_NB) == 0 }
}
/// Bounded wait (about one second) behind a running cleanup, then give up
/// and treat the cache as a miss instead of blocking the transcription.
fn shared_cache_lock(dir: &Path, create: bool) -> Option<std::fs::File> {
    let file = open_cache_lock(dir, create).ok()?;
    for _ in 0..200 {
        if try_flock(&file, libc::LOCK_SH) {
            return Some(file);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    None
}
fn exclusive_cache_lock(dir: &Path, create: bool) -> Option<std::fs::File> {
    let file = open_cache_lock(dir, create).ok()?;
    try_flock(&file, libc::LOCK_EX).then_some(file)
}

/// On-disk transcription cache, one directory per engine generation:
/// `<cache>/open-synthesia/retro-midi/v<CACHE_ENGINE_VERSION>/<key>.mid`.
/// The key itself (content, subsong, options, GSFLIB dependencies, engine
/// version and sources) comes from `retro_midi`.
struct DiskCache {
    root: PathBuf,
    dir: PathBuf,
    limit: u64,
    max_entries: usize,
}
impl DiskCache {
    fn new(root: PathBuf, limit: u64) -> Option<Self> {
        (limit > 0).then(|| Self {
            dir: root.join(generation_name(retro_midi::CACHE_ENGINE_VERSION)),
            root,
            limit,
            max_entries: CACHE_MAX_ENTRIES,
        })
    }
    fn system() -> Option<Self> {
        let root = crate::app_paths::cache_home()?.join("open-synthesia/retro-midi");
        Self::new(
            root,
            cache_limit_from(std::env::var_os(CACHE_LIMIT_ENV).as_deref()),
        )
    }
    fn entry(&self, key: &str) -> Option<PathBuf> {
        let name = format!("{key}.mid");
        is_entry_name(&name).then(|| self.dir.join(name))
    }
    /// A hit refreshes the entry's times: LRU does not depend on `atime`
    /// (often disabled by `noatime`/`relatime`). A corrupt entry is
    /// removed so that the fresh transcription can replace it.
    fn lookup(&self, key: &str, valid: impl Fn(&[u8]) -> bool) -> Option<Vec<u8>> {
        let path = self.entry(key)?;
        if !std::fs::symlink_metadata(&self.root).is_ok_and(|m| m.is_dir()) {
            return None;
        }
        {
            let _lock = shared_cache_lock(&self.dir, false)?;
            match crate::persistence::read_regular_bytes_nofollow(
                &path,
                retro_midi::MAX_MIDI as u64,
            ) {
                Ok(bytes) if valid(&bytes) => {
                    touch(&path);
                    return Some(bytes);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
                _ => {}
            }
        }
        self.discard_invalid(&path, &valid);
        None
    }
    /// Checked again under the exclusive lock: another process may have
    /// replaced the entry in between. Only symlinks and regular files that
    /// are oversized or fail validation are removed; transient I/O errors
    /// on a regular file leave it in place.
    fn discard_invalid(&self, path: &Path, valid: &impl Fn(&[u8]) -> bool) {
        let Some(_lock) = exclusive_cache_lock(&self.dir, false) else {
            return;
        };
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        let corrupt = if meta.file_type().is_symlink() {
            true
        } else if meta.file_type().is_file() {
            meta.len() > retro_midi::MAX_MIDI as u64
                || crate::persistence::read_regular_bytes_nofollow(
                    path,
                    retro_midi::MAX_MIDI as u64,
                )
                .is_ok_and(|bytes| !valid(&bytes))
        } else {
            false
        };
        if corrupt {
            let _ = std::fs::remove_file(path);
        }
    }
    fn store(&self, key: &str, bytes: &[u8]) {
        let Some(path) = self.entry(key) else {
            return;
        };
        if bytes.len() as u64 > self.limit
            || std::fs::create_dir_all(&self.root).is_err()
            || !std::fs::symlink_metadata(&self.root).is_ok_and(|m| m.is_dir())
            || std::fs::create_dir_all(&self.dir).is_err()
        {
            return;
        }
        {
            let Some(_lock) = shared_cache_lock(&self.dir, true) else {
                return;
            };
            if matches!(std::fs::symlink_metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let _ = crate::persistence::publish_unique(&self.dir, bytes, |n| {
                    if n == 0 {
                        name.to_string()
                    } else {
                        String::new()
                    }
                });
            }
        }
        self.cleanup();
    }
    /// Remove older engine generations, then evict least recently used
    /// entries until both the size and count bounds hold. Skipped (not
    /// waited for) while any reader or publisher holds the lock.
    fn cleanup(&self) {
        self.purge_stale_generations();
        let Some(_lock) = exclusive_cache_lock(&self.dir, false) else {
            return;
        };
        let Ok(dir) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let mut entries = Vec::new();
        for entry in dir.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| is_entry_name(n)) else {
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            let used = [meta.accessed(), meta.modified()]
                .into_iter()
                .flatten()
                .max()
                .unwrap_or(std::time::UNIX_EPOCH);
            entries.push((used, name.to_owned(), meta.len()));
        }
        entries.sort();
        let mut total: u64 = entries.iter().map(|e| e.2).sum();
        let mut count = entries.len();
        for (_, name, len) in entries {
            if total <= self.limit && count <= self.max_entries {
                break;
            }
            if std::fs::remove_file(self.dir.join(name)).is_ok() {
                total = total.saturating_sub(len);
                count -= 1;
            }
        }
    }
    /// Generations older than the running engine are unreachable: remove
    /// them under their own exclusive lock. Newer generations belong to a
    /// newer build that may run concurrently and are left alone. Flat
    /// `<key>.mid` files from the pre-generation layout are removed too;
    /// that layout had no lock, but its writers only published complete
    /// files by atomic link and unlinking keeps open descriptors valid.
    fn purge_stale_generations(&self) {
        if !std::fs::symlink_metadata(&self.root).is_ok_and(|m| m.is_dir()) {
            return;
        }
        let Ok(dir) = std::fs::read_dir(&self.root) else {
            return;
        };
        for entry in dir.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_file() && is_entry_name(name) {
                let _ = std::fs::remove_file(entry.path());
                continue;
            }
            let old = name
                .strip_prefix('v')
                .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|n| n.parse::<u32>().ok())
                .is_some_and(|n| n < retro_midi::CACHE_ENGINE_VERSION);
            if !old || !kind.is_dir() {
                continue;
            }
            let generation = entry.path();
            let Some(_lock) = exclusive_cache_lock(&generation, true) else {
                continue;
            };
            let files = std::fs::read_dir(&generation);
            if let Ok(files) = files {
                for file in files.flatten() {
                    let stale = file.file_name().to_str().is_some_and(is_entry_name)
                        && file
                            .file_type()
                            .is_ok_and(|t| t.is_file() || t.is_symlink());
                    if stale {
                        let _ = std::fs::remove_file(file.path());
                    }
                }
            }
            // Keep the lock inode forever. Unlinking it while holding flock
            // would let an older process lock a different inode concurrently.
            // Empty generations cost only one directory and one lock file.
        }
    }
}
fn touch(path: &Path) {
    use std::os::unix::fs::OpenOptionsExt;
    if let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    {
        let now = std::time::SystemTime::now();
        let _ = file.set_times(
            std::fs::FileTimes::new()
                .set_accessed(now)
                .set_modified(now),
        );
    }
}
/// Stable identity, separate from the actual file path.
pub fn subsong_identity(path: &Path, song: u16) -> String {
    format!("{}#osyn-subsong={song:03}", path.to_string_lossy())
}
/// Subsong selection is available for playback and explicit import.
pub fn show_choice(
    state: &std::rc::Rc<std::cell::RefCell<crate::State>>,
    parent: &gtk4::ApplicationWindow,
    path: PathBuf,
    info: retro_midi::Info,
    intent: Intent,
    options: Options,
) {
    use gtk4::{self as gtk, prelude::*};
    let catalog = crate::i18n::Catalog::load(state.borrow().visual_layout.theme.catalog.locale);
    let window = crate::modal::Modal::new(parent, catalog.text("Sous-morceau rétro"), 460, 0);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    let title = gtk::Label::new(Some(&if info.title.is_empty() {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    } else {
        info.title.clone()
    }));
    title.set_wrap(true);
    content.append(&title);
    let names: Vec<_> = (1..=info.tracks)
        .map(|n| {
            if info
                .track_titles
                .get(usize::from(n - 1))
                .is_some_and(|s| !s.is_empty())
            {
                info.track_title(n)
            } else {
                format!("{} {n:03}", catalog.text("Morceau"))
            }
        })
        .collect();
    let refs: Vec<_> = names.iter().map(String::as_str).collect();
    let songs = gtk::DropDown::from_strings(&refs);
    songs.set_selected(u32::from(info.default_track - 1));
    content.append(&songs);
    let custom = gtk::CheckButton::with_label(catalog.text("Durée personnalisée (secondes)"));
    let seconds = gtk::SpinButton::with_range(1., 300., 1.);
    seconds.set_value(f64::from(options.seconds.unwrap_or(90)));
    custom.set_active(options.seconds.is_some());
    seconds.set_sensitive(custom.is_active());
    custom.connect_toggled({
        let seconds = seconds.clone();
        move |c| seconds.set_sensitive(c.is_active())
    });
    content.append(&custom);
    content.append(&seconds);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let cancel = gtk::Button::with_label(catalog.text("Annuler"));
    let accept = gtk::Button::with_label(catalog.text(match intent {
        Intent::Import => "Importer en MIDI",
        Intent::Preview => "Écouter",
        _ => "Ouvrir",
    }));
    row.append(&cancel);
    row.append(&accept);
    content.append(&row);
    window.set_child(&content);
    state.borrow_mut().library_data.retro_dialog = Some(window.clone());
    window.on_close({
        let state = std::rc::Rc::downgrade(state);
        move || {
            if let Some(state) = state.upgrade()
                && let Ok(mut state) = state.try_borrow_mut()
            {
                state.library_data.retro_dialog = None;
                state.message = "Sélection du sous-morceau annulée.".into();
            }
        }
    });
    cancel.connect_clicked({
        let w = window.downgrade();
        move |_| {
            if let Some(w) = w.upgrade() {
                w.close();
            }
        }
    });
    accept.connect_clicked({
        let w = window.downgrade();
        let state = std::rc::Rc::downgrade(state);
        let songs = songs.clone();
        move |_| {
            if let (Some(state), Some(dialog)) = (state.upgrade(), w.upgrade()) {
                let current = state.borrow().library_data.retro_dialog.as_ref() == Some(&dialog);
                if !current {
                    return;
                }
                dialog.dismiss();
                let mut state = state.borrow_mut();
                state.library_data.retro_dialog = None;
                state.start_retro(
                    &path,
                    intent,
                    Options {
                        song: Some(songs.selected() as u16 + 1),
                        seconds: custom.is_active().then(|| seconds.value_as_int() as u16),
                    },
                );
            }
        }
    });
    window.present();
    songs.grab_focus();
}
impl Job {
    pub fn has_capacity() -> bool {
        ACTIVE.load(Ordering::Acquire) < 2
    }
    pub fn start(
        path: PathBuf,
        intent: Intent,
        options: Options,
        choose: bool,
    ) -> Result<Self, MidiError> {
        let mut active = ACTIVE.load(Ordering::Acquire);
        loop {
            if active >= 2 {
                return Err(MidiError("Deux transcriptions sont déjà en cours".into()));
            }
            match ACTIVE.compare_exchange_weak(
                active,
                active + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(now) => active = now,
            }
        }
        let slot = Slot;
        let (tx, rx) = mpsc::sync_channel(1);
        let worker_path = path.clone();
        let cancel = Cancellation::default();
        let worker_cancel = cancel.clone();
        std::thread::Builder::new()
            .name("retro-midi".into())
            .spawn(move || {
                let _slot = slot;
                let result = (|| {
                    worker_cancel.check().map_err(MidiError)?;
                    let source = retro_midi::read_file(&worker_path)
                        .map_err(|e| MidiError(e.to_string()))?;
                    let format = Format::from_path(&worker_path)
                        .ok_or_else(|| MidiError("Format rétro inconnu".into()))?;
                    worker_cancel.check().map_err(MidiError)?;
                    let info = retro_midi::info(format, &source).map_err(MidiError)?;
                    if choose && info.tracks > 1 && options.song.is_none() {
                        return Ok(Outcome::Choice(info));
                    }
                    let bytes =
                        convert_bytes_cancelled(&worker_path, &source, options, &worker_cancel)?;
                    worker_cancel.check().map_err(MidiError)?;
                    let path = if intent == Intent::Import {
                        crate::imported::publish_converted(
                            &worker_path,
                            &crate::imported::library_dir(),
                            &bytes,
                            options.song,
                        )
                        .map_err(|e| MidiError(e.to_string()))?
                    } else {
                        worker_path
                    };
                    let subsong = (intent != Intent::Import && info.tracks > 1)
                        .then_some(options.song.unwrap_or(info.default_track));
                    let mut name = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    if let Some(n) = subsong {
                        name = format!("{} - {}", name, info.track_title(n));
                    }
                    let mut song = midi::parse(&bytes, &name)?;
                    if subsong.is_some() {
                        song.name = name;
                    }
                    Ok(Outcome::Loaded(path, (song, bytes, 0), subsong))
                })();
                let _ = tx.send(result);
            })
            .map_err(|e| MidiError(e.to_string()))?;
        Ok(Self {
            path,
            intent,
            options,
            cancel,
            rx,
        })
    }
    pub fn poll(&self) -> Option<Result<Outcome, MidiError>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(MidiError("Transcription interrompue".into())))
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// At most one speculative conversion. Only a stable visible page is
/// eligible; no full-library scan or background import. An explicit
/// request can promote the exact same job, or cancel it immediately.
#[derive(Default)]
pub struct Warmup {
    page: Vec<(PathBuf, Option<u16>)>,
    changed: Option<std::time::Instant>,
    attempted: std::collections::BTreeSet<(PathBuf, Option<u16>)>,
    job: Option<Job>,
    completed: u64,
}
impl Warmup {
    pub fn stop(&mut self) {
        self.job.take();
        self.changed = None;
    }
    pub fn take(&mut self, path: &Path, options: Options) -> Option<Job> {
        if self
            .job
            .as_ref()
            .is_some_and(|j| j.path == path && j.options == options)
        {
            return self.job.take();
        }
        self.stop();
        None
    }
    pub fn tick(
        &mut self,
        paths: Vec<(PathBuf, Option<u16>)>,
        eligible: bool,
        now: std::time::Instant,
    ) {
        if !eligible {
            self.stop();
            return;
        }
        if paths != self.page {
            self.job.take();
            self.page = paths;
            self.changed = Some(now);
            // Keep a bounded attempted set across page changes. Even a
            // malformed file is not retried continuously while browsing.
            if self.attempted.len() >= 256 {
                self.attempted.clear();
            }
        }
        if let Some(job) = &self.job {
            if let Some(result) = job.poll() {
                if matches!(result, Ok(Outcome::Loaded(..))) {
                    self.completed += 1;
                }
                self.attempted.insert((job.path.clone(), job.options.song));
                self.job.take();
            }
            return;
        }
        let since = *self.changed.get_or_insert(now);
        if now.saturating_duration_since(since) < std::time::Duration::from_millis(500)
            || !Job::has_capacity()
        {
            return;
        }
        let Some((path, song)) = self
            .page
            .iter()
            .find(|p| !self.attempted.contains(*p))
            .cloned()
        else {
            return;
        };
        if let Ok(job) = Job::start(
            path.clone(),
            Intent::Prefetch,
            Options {
                song,
                seconds: None,
            },
            true,
        ) {
            self.job = Some(job);
        }
    }
    pub fn report(&self) -> serde_json::Value {
        serde_json::json!({"running":self.job.is_some(),"completed":self.completed})
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("osyn-retro-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn key(n: u8) -> String {
        format!("{n:02x}").repeat(32)
    }
    fn midi(len: usize) -> Vec<u8> {
        let mut b = b"MThd".to_vec();
        b.resize(len, 0);
        b
    }
    fn valid(b: &[u8]) -> bool {
        b.starts_with(b"MThd")
    }
    fn age(cache: &DiskCache, k: &str, secs: u64) {
        let file = std::fs::File::open(cache.entry(k).unwrap()).unwrap();
        let t = SystemTime::now() - Duration::from_secs(secs);
        file.set_times(std::fs::FileTimes::new().set_accessed(t).set_modified(t))
            .unwrap();
    }
    fn exists(cache: &DiskCache, k: &str) -> bool {
        cache.entry(k).unwrap().exists()
    }

    #[test]
    fn limit_from_environment_value() {
        use std::ffi::OsStr;
        let mib = 1024 * 1024;
        assert_eq!(cache_limit_from(None), CACHE_DEFAULT_MIB * mib);
        assert_eq!(cache_limit_from(Some(OsStr::new(" 12 "))), 12 * mib);
        assert_eq!(
            cache_limit_from(Some(OsStr::new("x"))),
            CACHE_DEFAULT_MIB * mib
        );
        assert_eq!(cache_limit_from(Some(OsStr::new("0"))), 0);
        assert_eq!(
            cache_limit_from(Some(OsStr::new("999999999"))),
            CACHE_MAX_MIB * mib
        );
        assert!(DiskCache::new(PathBuf::from("/nonexistent"), 0).is_none());
    }

    #[test]
    fn entry_names_are_strict() {
        assert!(is_entry_name(&format!("{}.mid", key(0xab))));
        assert!(!is_entry_name(&format!("{}.mid", key(0xab).to_uppercase())));
        assert!(!is_entry_name("abc.mid"));
        assert!(!is_entry_name(CACHE_LOCK));
        assert!(!is_entry_name(&key(1)));
    }

    #[test]
    fn evicts_least_recently_used_within_budget() {
        let root = scratch("lru");
        let cache = DiskCache::new(root.clone(), 3000).unwrap();
        for n in 1..=3 {
            cache.store(&key(n), &midi(1000));
        }
        age(&cache, &key(1), 300);
        age(&cache, &key(2), 200);
        age(&cache, &key(3), 100);
        // A hit refreshes entry 1: entry 2 becomes the oldest.
        assert_eq!(cache.lookup(&key(1), valid), Some(midi(1000)));
        cache.store(&key(4), &midi(1000));
        assert!(exists(&cache, &key(1)));
        assert!(!exists(&cache, &key(2)));
        assert!(exists(&cache, &key(3)));
        assert!(exists(&cache, &key(4)));
        // Larger than the whole budget: never stored.
        cache.store(&key(5), &midi(3001));
        assert!(!exists(&cache, &key(5)));
        // Count bound, independent of the size bound.
        let counted = DiskCache {
            max_entries: 2,
            ..DiskCache::new(root.clone(), 1 << 20).unwrap()
        };
        counted.cleanup();
        let left = (1..=4).filter(|&n| exists(&counted, &key(n))).count();
        assert_eq!(left, 2);
        assert!(exists(&counted, &key(4)));
        // Foreign files and the lock are never evicted.
        assert!(cache.dir.join(CACHE_LOCK).exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn entries_in_use_are_never_removed() {
        let root = scratch("busy");
        let cache = DiskCache::new(root.clone(), 1500).unwrap();
        cache.store(&key(1), &midi(1000));
        age(&cache, &key(1), 100);
        // Simulated concurrent reader (another thread or process).
        let reader = shared_cache_lock(&cache.dir, false).unwrap();
        cache.store(&key(2), &midi(1000));
        assert!(exists(&cache, &key(1)), "evicted while being read");
        assert!(exists(&cache, &key(2)));
        // A cleanup never waits: it runs again on the next publication.
        drop(reader);
        cache.cleanup();
        assert!(!exists(&cache, &key(1)));
        assert!(exists(&cache, &key(2)));
        // Readers wait (bounded) behind a cleanup and then proceed.
        let cleaner = exclusive_cache_lock(&cache.dir, false).unwrap();
        let dir = cache.dir.clone();
        let waiter = std::thread::spawn(move || shared_cache_lock(&dir, false).is_some());
        std::thread::sleep(Duration::from_millis(50));
        drop(cleaner);
        assert!(waiter.join().unwrap());
        // An existing entry is never overwritten by a racing publisher.
        cache.store(&key(2), &midi(900));
        assert_eq!(cache.lookup(&key(2), valid), Some(midi(1000)));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn corrupt_entries_are_replaced() {
        let root = scratch("corrupt");
        let cache = DiskCache::new(root.clone(), 1 << 20).unwrap();
        std::fs::create_dir_all(&cache.dir).unwrap();
        let path = cache.entry(&key(7)).unwrap();
        std::fs::write(&path, b"garbage").unwrap();
        std::fs::write(cache.dir.join(CACHE_LOCK), b"").unwrap();
        assert_eq!(cache.lookup(&key(7), valid), None);
        assert!(!path.exists());
        cache.store(&key(7), &midi(64));
        assert_eq!(cache.lookup(&key(7), valid), Some(midi(64)));
        // Symlinks are never followed and are removed as corrupt.
        let target = root.join("outside.mid");
        std::fs::write(&target, midi(64)).unwrap();
        let link = cache.entry(&key(8)).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(cache.lookup(&key(8), valid), None);
        assert!(std::fs::symlink_metadata(&link).is_err());
        assert!(target.exists());
        // Truncated publication that still looks complete is rejected by
        // the validator supplied by the caller (`midi::parse` in the app).
        std::fs::write(&path, &midi(64)[..3]).unwrap();
        assert_eq!(cache.lookup(&key(7), valid), None);
        // A missing generation is a plain miss and creates nothing.
        let empty = DiskCache::new(root.join("none"), 1 << 20).unwrap();
        assert_eq!(empty.lookup(&key(1), valid), None);
        assert!(!empty.root.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn engine_version_change_invalidates_older_generations() {
        let root = scratch("version");
        let cache = DiskCache::new(root.clone(), 1 << 20).unwrap();
        assert!(
            cache
                .dir
                .ends_with(format!("v{}", retro_midi::CACHE_ENGINE_VERSION))
        );
        let current = retro_midi::CACHE_ENGINE_VERSION;
        let older = root.join(generation_name(current - 1));
        let newer = root.join(generation_name(current + 1));
        for d in [&older, &newer] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join(format!("{}.mid", key(1))), midi(10)).unwrap();
        }
        let legacy = root.join(format!("{}.mid", key(2)));
        std::fs::write(&legacy, midi(10)).unwrap();
        let foreign = root.join("notes.txt");
        std::fs::write(&foreign, b"keep").unwrap();
        // An older generation still in use is kept until it is released.
        let busy = shared_cache_lock(&older, true).unwrap();
        cache.store(&key(3), &midi(10));
        assert!(older.join(format!("{}.mid", key(1))).exists());
        drop(busy);
        cache.cleanup();
        assert!(older.join(CACHE_LOCK).is_file());
        assert!(!older.join(format!("{}.mid", key(1))).exists());
        assert!(!legacy.exists());
        assert!(newer.join(format!("{}.mid", key(1))).exists());
        assert!(foreign.exists());
        assert!(exists(&cache, &key(3)));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cache_keys_include_engine_version_and_options() {
        let path = Path::new("song.vgm");
        let a = retro_midi::cache_key(path, b"Vgm data", Options::default()).unwrap();
        assert!(is_entry_name(&format!("{a}.mid")));
        let b = retro_midi::cache_key(
            path,
            b"Vgm data",
            Options {
                song: Some(2),
                seconds: None,
            },
        )
        .unwrap();
        assert_ne!(a, b);
        assert_eq!(
            Some(a),
            retro_midi::cache_key(path, b"Vgm data", Options::default())
        );
    }
}
