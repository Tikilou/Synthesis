// SPDX-License-Identifier: AGPL-3.0-only
//! Library entries, view keys and asynchronous view computation.

use super::LibraryQuery;
use super::LibrarySearchFields;
use super::music_root;
use crate::imported;
use crate::library_feedback;
use crate::library_index;
use crate::library_sort;
use crate::library_stats;
use crate::midi;
use crate::persistence;
use crate::retro_input;
use crate::synthesia_metadata;
use crate::watched_folders;
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering as AtomicOrdering;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LibraryEntry {
    AllSongs,
    MetadataGroup(String),
    Folder(PathBuf, String),
}
impl LibraryEntry {
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::AllSongs => "All Songs (grouped by folder)",
            Self::MetadataGroup(name) => name,
            Self::Folder(_, name) => name,
        }
    }
}
/// Logical rows are scoped to a real retro container. Never open a row identity as a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RetroLibraryFolder {
    pub(crate) source: PathBuf,
    pub(crate) info: retro_midi::Info,
    pub(crate) stamp: Option<persistence::FileStamp>,
    pub(crate) parent_search: String,
    pub(crate) parent_offset: usize,
}
impl RetroLibraryFolder {
    pub(crate) fn identity(&self, song: u16) -> PathBuf {
        PathBuf::from(retro_input::subsong_identity(&self.source, song))
    }
    pub(crate) fn song(&self, row: &Path) -> Option<u16> {
        (1..=self.info.tracks).find(|&n| self.identity(n) == row)
    }
}
#[derive(Clone)]
pub(crate) struct LibraryViewKey {
    pub(crate) songs: Arc<Vec<PathBuf>>,
    pub(crate) index: std::sync::Arc<library_index::Snapshot>,
    pub(crate) stats: Arc<std::collections::BTreeMap<String, library_stats::Entry>>,
    pub(crate) feedback: Arc<std::collections::BTreeMap<String, library_feedback::Entry>>,
    pub(crate) search: String,
    pub(crate) group: Vec<String>,
    pub(crate) all_songs: bool,
    pub(crate) folder: Option<PathBuf>,
    pub(crate) retro_folder: Option<Arc<RetroLibraryFolder>>,
    pub(crate) roots: Vec<PathBuf>,
    pub(crate) sort: library_sort::Preferences,
}
impl LibraryViewKey {
    pub(crate) fn same_navigation(&self, other: &Self) -> bool {
        self.search == other.search
            && self.group == other.group
            && self.all_songs == other.all_songs
            && self.folder == other.folder
            && self.retro_folder == other.retro_folder
            && self.sort == other.sort
            && self.roots == other.roots
    }
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.same_navigation(other)
            && Arc::ptr_eq(&self.songs, &other.songs)
            && std::sync::Arc::ptr_eq(&self.index, &other.index)
            && Arc::ptr_eq(&self.stats, &other.stats)
            && Arc::ptr_eq(&self.feedback, &other.feedback)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LibraryViewStatus {
    Ready,
    Pending,
    Failed,
}
pub(crate) struct LibraryView {
    pub(crate) status: LibraryViewStatus,
    pub(crate) key: LibraryViewKey,
    pub(crate) groups: Vec<LibraryEntry>,
    pub(crate) songs: Vec<PathBuf>,
}
impl LibraryView {
    pub(crate) fn len(&self) -> usize {
        self.groups.len() + self.songs.len()
    }
}
// At most one computation per window. A superseded request is cancelled
// and drained before starting another, so typing cannot accumulate workers.
pub(crate) const LIBRARY_ASYNC_THRESHOLD: usize = 1024;
pub(crate) struct LibraryViewJob {
    pub(crate) key: LibraryViewKey,
    pub(crate) cancel: Arc<AtomicBool>,
    pub(crate) receiver: std::sync::mpsc::Receiver<Option<LibraryView>>,
}
impl LibraryViewJob {
    pub(crate) fn start(key: LibraryViewKey) -> std::io::Result<Self> {
        let (tx, receiver) = std::sync::mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_key = key.clone();
        std::thread::Builder::new()
            .name("osyn-library-query".into())
            .spawn(move || {
                let result = worker_key.compute(&worker_cancel);
                let _ = tx.send(result);
            })?;
        Ok(Self {
            key,
            cancel,
            receiver,
        })
    }
}
impl Drop for LibraryViewJob {
    fn drop(&mut self) {
        self.cancel.store(true, AtomicOrdering::Release);
    }
}
pub(crate) fn library_display_title(index: &library_index::Snapshot, path: &Path) -> String {
    if let Some(title) = index
        .catalog
        .cached_for_song(path)
        .map(|metadata| metadata.title.clone())
        .filter(|title| !title.trim().is_empty())
    {
        return title;
    }
    path.file_name()
        .map(|name| midi::display_name(&name.to_string_lossy()))
        .unwrap_or_default()
}
impl LibraryViewKey {
    pub(crate) fn compute(self, cancel: &AtomicBool) -> Option<LibraryView> {
        if let Some(folder) = &self.retro_folder {
            let query = self.search.to_lowercase();
            let mut songs = (1..=folder.info.tracks)
                .filter(|&n| folder.info.track_title(n).to_lowercase().contains(&query))
                .map(|n| folder.identity(n))
                .collect::<Vec<_>>();
            if !self.sort.sort_paths_with(
                &mut songs,
                |path| {
                    folder
                        .song(path)
                        .map(|n| folder.info.track_title(n))
                        .unwrap_or_default()
                },
                |p| {
                    self.stats
                        .get(p.to_string_lossy().as_ref())
                        .copied()
                        .unwrap_or_default()
                },
                |p| {
                    self.feedback
                        .get(p.to_string_lossy().as_ref())
                        .copied()
                        .unwrap_or_default()
                },
                cancel,
            ) {
                return None;
            }
            return (!cancel.load(AtomicOrdering::Acquire)).then_some(LibraryView {
                key: self,
                songs,
                groups: Vec::new(),
                status: LibraryViewStatus::Ready,
            });
        }
        let songs = self.compute_filtered_songs(&self.roots, cancel)?;
        let groups = self.compute_library_group_children(&self.roots, cancel)?;
        (!cancel.load(AtomicOrdering::Acquire)).then_some(LibraryView {
            key: self,
            songs,
            groups,
            status: LibraryViewStatus::Ready,
        })
    }
    pub(crate) fn compute_filtered_songs(
        &self,
        library_roots: &[PathBuf],
        cancel: &AtomicBool,
    ) -> Option<Vec<PathBuf>> {
        let query = LibraryQuery::parse(&self.search);
        let needs_smf_metadata = query.needs_metadata(false);
        let needs_synthesia_metadata = !self.group.is_empty() || query.needs_metadata(true);
        let mut paths = self
            .songs
            .iter()
            .take_while(|_| !cancel.load(AtomicOrdering::Acquire))
            .filter_map(|path| {
                if self.all_songs && self.search.is_empty() {
                    let parent = path.parent();
                    let in_folder = if let Some(folder) = &self.folder {
                        parent == Some(folder.as_path())
                    } else {
                        library_roots
                            .iter()
                            .any(|root| parent == Some(root.as_path()))
                    };
                    if !in_folder {
                        return None;
                    }
                }
                if self.all_songs
                    && !self.search.is_empty()
                    && self
                        .folder
                        .as_ref()
                        .is_some_and(|folder| !path.starts_with(folder))
                {
                    return None;
                }
                if self.search.is_empty() && self.group.is_empty() {
                    return Some(path.clone());
                }
                let title = path
                    .file_name()
                    .map(|name| midi::display_name(&name.to_string_lossy()))
                    .unwrap_or_default();
                let folder = path
                    .parent()
                    .map(|parent| parent.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let metadata = if needs_smf_metadata {
                    self.index.text(path)
                } else {
                    None
                };
                let proprietary = if needs_synthesia_metadata {
                    self.index.catalog.cached_for_song(path)
                } else {
                    None
                };
                if !self.group.is_empty()
                    && !proprietary.as_ref().is_some_and(|metadata| {
                        metadata
                            .groups
                            .iter()
                            .any(|membership| membership.starts_with(&self.group))
                    })
                {
                    return None;
                }
                if self.search.is_empty() {
                    return Some(path.clone());
                }
                let searchable_title = proprietary
                    .as_ref()
                    .map(|item| item.title.trim())
                    .filter(|title| !title.is_empty())
                    .map(|custom| format!("{title} {custom}"))
                    .unwrap_or_else(|| title.clone());
                let copyrights = match (metadata, proprietary) {
                    (Some(text), Some(item)) if !text.copyright.is_empty() => {
                        format!("{} {}", text.copyright, item.copyright)
                    }
                    (Some(text), _) if !text.copyright.is_empty() => text.copyright.clone(),
                    (_, Some(item)) => item.copyright.clone(),
                    _ => String::new(),
                };
                let group_names = proprietary
                    .as_ref()
                    .filter(|_| query.needs_group)
                    .map(|item| {
                        item.groups
                            .iter()
                            .flatten()
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                let smf_text = metadata.map_or("", |text| text.body.as_str());
                query
                    .matches(&LibrarySearchFields {
                        title: &searchable_title,
                        folder: &folder,
                        subtitle: proprietary
                            .as_ref()
                            .map_or("", |item| item.subtitle.as_str()),
                        composer: proprietary
                            .as_ref()
                            .map_or("", |item| item.composer.as_str()),
                        arranger: proprietary
                            .as_ref()
                            .map_or("", |item| item.arranger.as_str()),
                        copyright: &copyrights,
                        license: proprietary
                            .as_ref()
                            .map_or("", |item| item.license.as_str()),
                        tags: proprietary.as_ref().map_or("", |item| item.tags.as_str()),
                        smf_text,
                        famous_by: proprietary
                            .as_ref()
                            .map_or("", |item| item.famous_by.as_str()),
                        group: &group_names,
                    })
                    .then_some(path.clone())
            })
            .collect::<Vec<_>>();
        if cancel.load(AtomicOrdering::Acquire) {
            return None;
        }
        if !self.sort.sort_paths_with(
            &mut paths,
            |path| library_display_title(&self.index, path),
            |p| {
                self.stats
                    .get(p.to_string_lossy().as_ref())
                    .copied()
                    .unwrap_or_default()
            },
            |p| {
                self.feedback
                    .get(p.to_string_lossy().as_ref())
                    .copied()
                    .unwrap_or_default()
            },
            cancel,
        ) {
            return None;
        }
        (!cancel.load(AtomicOrdering::Acquire)).then_some(paths)
    }
    pub(crate) fn library_folder_children(
        &self,
        roots: &[PathBuf],
        cancel: &AtomicBool,
    ) -> Option<Vec<LibraryEntry>> {
        let candidates = if let Some(folder) = &self.folder {
            self.songs
                .iter()
                .take_while(|_| !cancel.load(AtomicOrdering::Acquire))
                .filter_map(|song| {
                    let relative = song.strip_prefix(folder).ok()?;
                    let mut components = relative.components();
                    let first = components.next()?;
                    components.next()?;
                    Some(folder.join(first.as_os_str()))
                })
                .collect::<HashSet<_>>()
        } else {
            roots
                .iter()
                .take_while(|_| !cancel.load(AtomicOrdering::Acquire))
                .filter(|root| {
                    self.songs
                        .iter()
                        .take_while(|_| !cancel.load(AtomicOrdering::Acquire))
                        .any(|song| song.starts_with(root))
                })
                .cloned()
                .collect::<HashSet<_>>()
        };
        if cancel.load(AtomicOrdering::Acquire) {
            return None;
        }
        let paths = candidates.into_iter().collect::<Vec<_>>();
        let mut counts = HashMap::<String, usize>::new();
        for path in &paths {
            if cancel.load(AtomicOrdering::Acquire) {
                return None;
            }
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            *counts.entry(name).or_default() += 1;
        }
        let entries = paths
            .into_iter()
            .take_while(|_| !cancel.load(AtomicOrdering::Acquire))
            .map(|path| {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let label = if counts.get(&name).copied().unwrap_or_default() > 1 {
                    path.display().to_string()
                } else {
                    name
                };
                LibraryEntry::Folder(path, label)
            })
            .collect::<Vec<_>>();
        if cancel.load(AtomicOrdering::Acquire) {
            return None;
        }
        library_sort::sort_labels(entries, LibraryEntry::label, cancel)
    }
    pub(crate) fn compute_library_group_children(
        &self,
        roots: &[PathBuf],
        cancel: &AtomicBool,
    ) -> Option<Vec<LibraryEntry>> {
        if !self.search.is_empty() {
            return Some(Vec::new());
        }
        if self.all_songs {
            return self.library_folder_children(roots, cancel);
        }
        let mut entries = Vec::new();
        if self.group.is_empty() {
            entries.push(LibraryEntry::AllSongs);
        }
        entries.extend(
            self.index
                .catalog
                .cached_group_children(&self.group, cancel)?
                .into_iter()
                .map(LibraryEntry::MetadataGroup),
        );
        (!cancel.load(AtomicOrdering::Acquire)).then_some(entries)
    }
}
pub(crate) struct DisplayedLibrary {
    pub(crate) view: Rc<LibraryView>,
    pub(crate) offset: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LibraryBreadcrumbTarget {
    Root,
    AllSongs,
    Metadata(usize),
    Folder(PathBuf),
}

pub(crate) struct LibraryState {
    pub(crate) songs: Arc<Vec<PathBuf>>,
    library_view_cache: RefCell<Option<Rc<LibraryView>>>,
    library_view_job: RefCell<Option<LibraryViewJob>>,
    pub(crate) displayed_library: Option<DisplayedLibrary>,
    pub(crate) library_index: std::sync::Arc<library_index::Snapshot>,
    pub(crate) library_index_job: Option<library_index::Job>,
    pub(crate) retro_job: Option<retro_input::Job>,
    pub(crate) preview_start_ack: Option<std::sync::mpsc::Receiver<f64>>,
    pub(crate) retro_pending: Option<(PathBuf, retro_input::Intent, retro_input::Options)>,
    pub(crate) retro_warmup: retro_input::Warmup,
    pub(crate) retro_choice: Option<(
        PathBuf,
        retro_midi::Info,
        retro_input::Intent,
        retro_input::Options,
    )>,
    pub(crate) retro_dialog: Option<crate::modal::Modal>,
    pub(crate) retro_selected: Option<(PathBuf, retro_input::Options)>,
    pub(crate) library_sidecars: Vec<PathBuf>,
    pub(crate) library_index_failed: bool,
    // Explicit file opening still reads its own metadata synchronously;
    // browsing never uses this mutable cache.
    pub(crate) synthesia_metadata: RefCell<synthesia_metadata::Cache>,
    pub(crate) watched_folders: watched_folders::Store,
    pub(crate) folder_selected: Option<usize>,
    pub(crate) folder_scroll: usize,
    pub(crate) recycle_candidate: Option<PathBuf>,
    pub(crate) library_scan_rx: Option<std::sync::mpsc::Receiver<watched_folders::ScanResults>>,
    pub(crate) library_scan_pending: bool,
    pub(crate) library_scan_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub(crate) library_scan_cache: watched_folders::ScanCache,
    pub(crate) library_scan_limits: watched_folders::ScanLimits,
    pub(crate) library_last_scan: Instant,
    pub(crate) offset: usize,
    pub(crate) library_search: String,
    pub(crate) library_group: Vec<String>,
    pub(crate) library_all_songs: bool,
    pub(crate) library_folder: Option<PathBuf>,
    pub(crate) retro_folder: Option<Arc<RetroLibraryFolder>>,
}

pub(crate) struct LibraryFeedbackState {
    pub(crate) library_stats: library_stats::Store,
    pub(crate) library_feedback: library_feedback::Store,
    /// Last library song clicked, used to distinguish selection from a double-click that opens the
    /// song.
    pub(crate) library_click: Option<(std::path::PathBuf, Instant)>,
    pub(crate) library_nav: Option<(LibraryViewKey, usize)>,
    pub(crate) library_feedback_popup: Option<library_feedback::Popup>,
    pub(crate) library_sort: library_sort::Preferences,
}

impl LibraryState {
    /// Keep asynchronous view publication and cancellation local to the library.
    pub(crate) fn new(
        songs: Vec<PathBuf>,
        library_index: Arc<library_index::Snapshot>,
        library_index_job: Option<library_index::Job>,
        library_scan: watched_folders::ScanResults,
        library_index_failed: bool,
        watched_folders: watched_folders::Store,
    ) -> Self {
        Self {
            songs: Arc::new(songs),
            library_view_cache: RefCell::new(None),
            library_view_job: RefCell::new(None),
            displayed_library: None,
            library_index,
            library_index_job,
            retro_job: None,
            preview_start_ack: None,
            retro_pending: None,
            retro_warmup: retro_input::Warmup::default(),
            retro_choice: None,
            retro_dialog: None,
            retro_selected: None,
            library_sidecars: library_scan.sidecars.clone(),
            library_index_failed,
            synthesia_metadata: RefCell::new({
                let mut cache = synthesia_metadata::Cache::default();
                cache.replace_sidecars(library_scan.sidecars);
                cache
            }),
            watched_folders,
            folder_selected: None,
            folder_scroll: 0,
            recycle_candidate: None,
            library_scan_rx: None,
            library_scan_pending: false,
            library_scan_cancel: None,
            library_scan_cache: library_scan.cache,
            library_scan_limits: library_scan.limits,
            library_last_scan: Instant::now(),
            offset: 0,
            library_search: String::new(),
            library_group: Vec::new(),
            library_all_songs: true,
            library_folder: None,
            retro_folder: None,
        }
    }
    pub(crate) fn cancel_view(&mut self) {
        self.library_view_job.get_mut().take();
    }
    pub(crate) fn view_key(&self, feedback: &LibraryFeedbackState) -> LibraryViewKey {
        LibraryViewKey {
            songs: Arc::clone(&self.songs),
            index: std::sync::Arc::clone(&self.library_index),
            stats: feedback.library_stats.snapshot(),
            feedback: feedback.library_feedback.snapshot(),
            search: self.library_search.clone(),
            group: self.library_group.clone(),
            all_songs: self.library_all_songs,
            folder: self.library_folder.clone(),
            retro_folder: self.retro_folder.clone(),
            roots: self.roots(),
            sort: feedback.library_sort,
        }
    }
    pub(crate) fn view(&self, feedback: &LibraryFeedbackState) -> Rc<LibraryView> {
        let key = self.view_key(feedback);
        if let Some(view) = self
            .library_view_cache
            .borrow()
            .as_ref()
            .filter(|v| v.key.matches(&key))
        {
            return Rc::clone(view);
        }
        let status = if key.retro_folder.is_some() || key.songs.len() < LIBRARY_ASYNC_THRESHOLD {
            if let Some(job) = self.library_view_job.borrow().as_ref() {
                job.cancel.store(true, AtomicOrdering::Release);
            }
            let view = Rc::new(
                key.compute(&AtomicBool::new(false))
                    .expect("uncancelled library view"),
            );
            *self.library_view_cache.borrow_mut() = Some(view.clone());
            return view;
        } else {
            let mut pending = self.library_view_job.borrow_mut();
            if let Some(job) = pending.as_ref() {
                if !job.key.matches(&key) {
                    job.cancel.store(true, AtomicOrdering::Release);
                }
                LibraryViewStatus::Pending
            } else {
                match LibraryViewJob::start(key.clone()) {
                    Ok(job) => {
                        *pending = Some(job);
                        LibraryViewStatus::Pending
                    }
                    Err(error) => {
                        eprintln!("Bibliothèque : calcul impossible : {error}");
                        LibraryViewStatus::Failed
                    }
                }
            }
        };
        let view = Rc::new(LibraryView {
            key,
            groups: Vec::new(),
            songs: Vec::new(),
            status,
        });
        if status == LibraryViewStatus::Failed {
            *self.library_view_cache.borrow_mut() = Some(view.clone());
        }
        view
    }
    pub(crate) fn poll_view(&mut self, feedback: &LibraryFeedbackState) -> bool {
        let Some(job) = self.library_view_job.get_mut().as_ref() else {
            return false;
        };
        let result = match job.receiver.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            result => result,
        };
        let job = self.library_view_job.get_mut().take().unwrap();
        let current = self.view_key(feedback);
        if job.key.matches(&current) && !job.cancel.load(AtomicOrdering::Acquire) {
            let view = match result {
                Ok(Some(view)) => view,
                _ => LibraryView {
                    key: current,
                    songs: Vec::new(),
                    groups: Vec::new(),
                    status: LibraryViewStatus::Failed,
                },
            };
            *self.library_view_cache.get_mut() = Some(Rc::new(view));
        }
        true
    }
    pub(crate) fn roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![music_root()];
        roots.extend(self.watched_folders.folders().iter().cloned());
        roots.push(imported::library_dir());
        roots.sort_by_key(|path| path.components().count());
        let mut normalized = Vec::<PathBuf>::new();
        for root in roots {
            if !normalized.iter().any(|parent| root.starts_with(parent)) {
                normalized.push(root);
            }
        }
        normalized
    }
    pub(crate) fn display_title(&self, path: &Path) -> String {
        if let Some(folder) = &self.retro_folder
            && let Some(n) = folder.song(path)
        {
            return folder.info.track_title(n);
        }
        library_display_title(&self.library_index, path)
    }
}

impl LibraryFeedbackState {
    pub(super) fn new() -> Self {
        Self {
            library_stats: library_stats::Store::user_default(),
            library_feedback: library_feedback::Store::user_default(),
            library_click: None,
            library_nav: None,
            library_feedback_popup: None,
            library_sort: library_sort::Preferences::load(
                &library_sort::Preferences::default_path(),
            ),
        }
    }
}
