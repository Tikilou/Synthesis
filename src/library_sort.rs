// SPDX-License-Identifier: AGPL-3.0-only
//! User-selectable library ordering. Ratings and difficulty are local per-song edits.
use std::cmp::Ordering;
#[cfg(test)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

const HEADER: &str = "OSLS1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Column {
    #[default]
    Title,
    Folder,
    Difficulty,
    Rating,
    PlayCount,
    LastPlayed,
}

impl Column {
    fn code(self) -> u8 {
        match self {
            Self::Title => 0,
            Self::Folder => 1,
            Self::Difficulty => 2,
            Self::Rating => 3,
            Self::PlayCount => 4,
            Self::LastPlayed => 5,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Title),
            1 => Some(Self::Folder),
            2 => Some(Self::Difficulty),
            3 => Some(Self::Rating),
            4 => Some(Self::PlayCount),
            5 => Some(Self::LastPlayed),
            _ => None,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Title => Self::Folder,
            Self::Folder => Self::Difficulty,
            Self::Difficulty => Self::Rating,
            Self::Rating => Self::PlayCount,
            Self::PlayCount => Self::LastPlayed,
            Self::LastPlayed => Self::Title,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Preferences {
    pub column: Column,
    /// Sort direction is stored separately from the selected column.
    pub descending: bool,
}

impl Preferences {
    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("library-sort.tsv")
    }

    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 32, Self::decode)
    }

    fn decode(data: &str) -> Option<Self> {
        let mut lines = data.lines();
        if lines.next()? != HEADER {
            return None;
        }
        let column = Column::from_code(lines.next()?.parse::<u8>().ok()?)?;
        let descending = match lines.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        lines
            .next()
            .is_none()
            .then_some(Self { column, descending })
    }

    pub fn save_changes(&self, path: &Path, previous: &Self) -> io::Result<()> {
        crate::persistence::update_value(
            path,
            32,
            Self::decode,
            |stored: &mut Self| {
                crate::persistence::merge_field(
                    &mut stored.column,
                    &previous.column,
                    &self.column,
                )?;
                crate::persistence::merge_field(
                    &mut stored.descending,
                    &previous.descending,
                    &self.descending,
                )?;
                Ok(())
            },
            |stored| {
                Ok(format!(
                    "{HEADER}\n{}\n{}\n",
                    stored.column.code(),
                    u8::from(stored.descending)
                ))
            },
        )
        .map(|_| ())
    }

    #[cfg(test)]
    fn save(&self, path: &Path) -> io::Result<()> {
        self.save_changes(path, &Self::load(path))
    }

    pub fn cycle_column(&mut self) {
        self.column = self.column.next();
    }

    pub fn toggle_direction(&mut self) {
        self.descending = !self.descending;
    }

    #[cfg(test)]
    pub fn sort_paths(
        self,
        paths: &mut [PathBuf],
        title: impl Fn(&Path) -> String,
        stats: &crate::library_stats::Store,
        feedback: &crate::library_feedback::Store,
    ) {
        assert!(self.sort_paths_with(
            paths,
            title,
            |p| stats.entry(&p.to_string_lossy()),
            |p| feedback.entry(&p.to_string_lossy()),
            &AtomicBool::new(false),
        ));
    }
    pub fn sort_paths_with(
        self,
        paths: &mut [PathBuf],
        title: impl Fn(&Path) -> String,
        stats: impl Fn(&Path) -> crate::library_stats::Entry,
        feedback: impl Fn(&Path) -> crate::library_feedback::Entry,
        cancel: &AtomicBool,
    ) -> bool {
        // Build per-path keys by index so duplicate paths still have a total,
        // stable order.
        let mut keyed = Vec::with_capacity(paths.len());
        for (index, path) in paths.iter().enumerate() {
            if cancel.load(AtomicOrdering::Acquire) {
                return false;
            }
            let entry = stats(path);
            let rating = feedback(path);
            let title = crate::watched_folders::natural_key(&title(path).to_lowercase());
            let folder = if self.column == Column::Folder {
                path.parent()
                    .unwrap_or_else(|| Path::new(""))
                    .to_string_lossy()
                    .to_lowercase()
            } else {
                String::new()
            };
            keyed.push((
                index,
                title,
                folder,
                rating.difficulty,
                rating.rating,
                entry.play_count,
                entry.last_played_unix,
            ));
        }
        let cmp = |a: usize, b: usize| {
            let left = &keyed[a];
            let right = &keyed[b];
            let primary = match self.column {
                Column::Title => crate::watched_folders::natural_cmp_keys(&left.1, &right.1),
                Column::Folder => left.2.cmp(&right.2),
                Column::Difficulty => left.3.cmp(&right.3),
                Column::Rating => left.4.cmp(&right.4),
                Column::PlayCount => left.5.cmp(&right.5),
                Column::LastPlayed => left.6.cmp(&right.6),
            };
            let primary = if self.descending {
                primary.reverse()
            } else {
                primary
            };
            primary
                // Use title as an ascending
                // secondary key for every non-title column.
                .then_with(|| {
                    if self.column == Column::Title {
                        Ordering::Equal
                    } else {
                        crate::watched_folders::natural_cmp_keys(&left.1, &right.1)
                    }
                })
                .then_with(|| left.5.cmp(&right.5))
                .then_with(|| left.0.cmp(&right.0))
        };
        let Some(order) = sort_indices(paths.len(), cmp, cancel) else {
            return false;
        };
        // Publish only after complete ordering. A cancelled request never
        // leaves its input slice partially emptied or reordered.
        let mut sorted = Vec::with_capacity(paths.len());
        for i in order {
            if cancel.load(AtomicOrdering::Acquire) {
                return false;
            }
            sorted.push(paths[i].clone());
        }
        if cancel.load(AtomicOrdering::Acquire) {
            return false;
        }
        paths.clone_from_slice(&sorted);
        true
    }
}

/// Group and folder labels use the existing case-insensitive lexical
/// order, not the song-title natural comparator. Cache keys once and
/// preserve the previous stable tie ordering.
pub(crate) fn sort_labels<T>(
    items: Vec<T>,
    label: impl Fn(&T) -> &str,
    cancel: &AtomicBool,
) -> Option<Vec<T>> {
    let mut keys = Vec::with_capacity(items.len());
    for item in &items {
        if cancel.load(AtomicOrdering::Acquire) {
            return None;
        }
        keys.push(label(item).to_lowercase());
    }
    let order = sort_indices(
        items.len(),
        |a, b| {
            keys[a]
                .cmp(&keys[b])
                .then_with(|| label(&items[a]).cmp(label(&items[b])))
                .then_with(|| a.cmp(&b))
        },
        cancel,
    )?;
    let mut slots = items.into_iter().map(Some).collect::<Vec<_>>();
    let mut sorted = Vec::with_capacity(slots.len());
    for i in order {
        if cancel.load(AtomicOrdering::Acquire) {
            return None;
        }
        sorted.push(slots[i].take().expect("permutation"));
    }
    (!cancel.load(AtomicOrdering::Acquire)).then_some(sorted)
}

/// Fixed-size sorted runs and a cancellable merge. Never change the
/// comparator's ordering in response to cancellation (would violate sort).
fn sort_indices(
    len: usize,
    cmp: impl Fn(usize, usize) -> Ordering,
    cancel: &AtomicBool,
) -> Option<Vec<usize>> {
    const RUN: usize = 1024;
    let cancelled = || cancel.load(AtomicOrdering::Acquire);
    let mut order = (0..len).collect::<Vec<_>>();
    for run in order.chunks_mut(RUN) {
        if cancelled() {
            return None;
        }
        run.sort_unstable_by(|&a, &b| cmp(a, b));
    }
    if len > RUN {
        let mut temp = vec![0; len];
        let mut width = RUN;
        while width < len {
            for start in (0..len).step_by(width.saturating_mul(2)) {
                let mid = start.saturating_add(width).min(len);
                let end = mid.saturating_add(width).min(len);
                let (mut i, mut j) = (start, mid);
                for (k, slot) in temp.iter_mut().enumerate().take(end).skip(start) {
                    if k % 256 == 0 && cancelled() {
                        return None;
                    }
                    if i < mid && (j >= end || cmp(order[i], order[j]) != Ordering::Greater) {
                        *slot = order[i];
                        i += 1;
                    } else {
                        *slot = order[j];
                        j += 1;
                    }
                }
            }
            std::mem::swap(&mut order, &mut temp);
            width = width.saturating_mul(2);
        }
    }
    (!cancelled()).then_some(order)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_feedback::{Field, Store as FeedbackStore};
    use crate::library_stats::Store;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("open-synthesia-library-sort-{nonce}.tsv"))
    }

    #[test]
    fn cancellable_sort_matches_total_order_and_preserves_input_on_cancel() {
        use std::cell::Cell;
        let cancel = AtomicBool::new(false);
        let cmp = |a: usize, b: usize| ((a * 7919) % 1001, a).cmp(&((b * 7919) % 1001, b));
        let mut expected = (0..30000).collect::<Vec<_>>();
        expected.sort_unstable_by(|&a, &b| cmp(a, b));
        assert_eq!(sort_indices(30000, cmp, &cancel), Some(expected));
        let comparisons = Cell::new(0);
        assert!(
            sort_indices(
                30000,
                |a, b| {
                    comparisons.set(comparisons.get() + 1);
                    if comparisons.get() == 15000 {
                        cancel.store(true, AtomicOrdering::Release);
                    }
                    cmp(a, b)
                },
                &cancel
            )
            .is_none()
        );
        assert!(comparisons.get() < 30000);
        let mut paths = (0..3000)
            .rev()
            .map(|i| PathBuf::from(format!("{i}.mid")))
            .collect::<Vec<_>>();
        let before = paths.clone();
        cancel.store(false, AtomicOrdering::Release);
        let visits = Cell::new(0);
        assert!(!Preferences::default().sort_paths_with(
            &mut paths,
            |p| {
                visits.set(visits.get() + 1);
                if visits.get() == 50 {
                    cancel.store(true, AtomicOrdering::Release);
                }
                p.to_string_lossy().into_owned()
            },
            |_| Default::default(),
            |_| Default::default(),
            &cancel
        ));
        assert_eq!(visits.get(), 50);
        assert_eq!(paths, before);
    }
    #[test]
    fn group_label_sort_preserves_order_and_cancels_without_partial_result() {
        let cancel = AtomicBool::new(false);
        let items = (0..30000)
            .map(|i| {
                (
                    format!("{} {}", if i % 2 == 0 { "École" } else { "école" }, i % 100),
                    i,
                )
            })
            .collect::<Vec<_>>();
        let mut expected = items.clone();
        expected.sort_by(|a, b| {
            a.0.to_lowercase()
                .cmp(&b.0.to_lowercase())
                .then_with(|| a.0.cmp(&b.0))
        });
        assert_eq!(
            sort_labels(items.clone(), |v| &v.0, &cancel),
            Some(expected)
        );
        let n = std::cell::Cell::new(0);
        assert!(
            sort_labels(
                items,
                |v| {
                    n.set(n.get() + 1);
                    if n.get() == 1000 {
                        cancel.store(true, AtomicOrdering::Release);
                    }
                    &v.0
                },
                &cancel
            )
            .is_none()
        );
        assert_eq!(n.get(), 1000);
    }
    #[test]
    fn preference_round_trip_and_invalid_input_fall_back() {
        let path = temp_path();
        let preferences = Preferences {
            column: Column::PlayCount,
            descending: true,
        };
        preferences.save(&path).unwrap();
        assert_eq!(Preferences::load(&path), preferences);
        fs::write(&path, "OSLS1\n6\n1\n").unwrap();
        assert_eq!(Preferences::load(&path), Preferences::default());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn all_available_columns_sort_with_title_tiebreak_and_direction() {
        let dir = temp_path();
        fs::create_dir_all(&dir).unwrap();
        let stats_path = dir.join("stats.tsv");
        let mut stats = Store::open(stats_path);
        let mut feedback = FeedbackStore::open(dir.join("feedback.tsv"));
        let alpha_folder = dir.join("A Folder");
        let zeta_folder = dir.join("Z Folder");
        fs::create_dir_all(&alpha_folder).unwrap();
        fs::create_dir_all(&zeta_folder).unwrap();
        let paths = [alpha_folder.join("zeta.mid"), zeta_folder.join("alpha.mid")];
        stats
            .record_completion(&paths[0].to_string_lossy(), 200)
            .unwrap();
        stats
            .record_completion(&paths[0].to_string_lossy(), 201)
            .unwrap();
        stats
            .record_completion(&paths[1].to_string_lossy(), 100)
            .unwrap();

        let title = |path: &Path| path.file_stem().unwrap().to_string_lossy().into_owned();
        let mut sorted = paths.to_vec();
        Preferences::default().sort_paths(&mut sorted, title, &stats, &feedback);
        assert_eq!(sorted, vec![paths[1].clone(), paths[0].clone()]);

        let mut sorted = paths.to_vec();
        Preferences {
            column: Column::Folder,
            descending: false,
        }
        .sort_paths(&mut sorted, title, &stats, &feedback);
        assert_eq!(sorted, vec![paths[0].clone(), paths[1].clone()]);

        let mut sorted = paths.to_vec();
        Preferences {
            column: Column::PlayCount,
            descending: true,
        }
        .sort_paths(&mut sorted, title, &stats, &feedback);
        assert_eq!(sorted, vec![paths[0].clone(), paths[1].clone()]);

        let mut sorted = paths.to_vec();
        Preferences {
            column: Column::LastPlayed,
            descending: false,
        }
        .sort_paths(&mut sorted, title, &stats, &feedback);

        feedback
            .set(&paths[0].to_string_lossy(), Field::Difficulty, 80)
            .unwrap();
        feedback
            .set(&paths[1].to_string_lossy(), Field::Difficulty, 30)
            .unwrap();
        let mut sorted = paths.to_vec();
        Preferences {
            column: Column::Difficulty,
            descending: true,
        }
        .sort_paths(&mut sorted, title, &stats, &feedback);
        assert_eq!(sorted, vec![paths[0].clone(), paths[1].clone()]);

        feedback
            .set(&paths[0].to_string_lossy(), Field::Rating, 25)
            .unwrap();
        feedback
            .set(&paths[1].to_string_lossy(), Field::Rating, 100)
            .unwrap();
        let mut sorted = paths.to_vec();
        Preferences {
            column: Column::Rating,
            descending: true,
        }
        .sort_paths(&mut sorted, title, &stats, &feedback);
        assert_eq!(sorted, vec![paths[1].clone(), paths[0].clone()]);

        let natural = [dir.join("piece 10.mid"), dir.join("piece 2.mid")];
        let mut sorted = natural.to_vec();
        Preferences::default().sort_paths(
            &mut sorted,
            |path| path.file_stem().unwrap().to_string_lossy().into_owned(),
            &stats,
            &feedback,
        );
        assert_eq!(sorted, vec![natural[1].clone(), natural[0].clone()]);
        fs::remove_dir_all(dir).unwrap();
    }
}
