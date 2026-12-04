// SPDX-License-Identifier: AGPL-3.0-only
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub start: i64,
    pub end: i64,
    pub track: u16,
    pub pitch: i16,
    pub channel: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Record {
    pub note: Note,
    pub attack: i64,
    pub release: i64,
    pub earned: f64,
    pub base: u32,
    pub state: u8,
}
impl Record {
    fn new(note: Note) -> Self {
        Self {
            note,
            attack: 0,
            release: 0,
            earned: 0.,
            base: 0,
            state: 0,
        }
    }
    fn duration(&self) -> f64 {
        crate::praise::credited_us(self.note.start, self.note.end, self.attack, self.release) as f64
            * 250.
            / 1e6
    }
}
// Preserve native vector iteration order and first-match removal,
// but index the two identity keys to avoid quadratic seek/release work.
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::Hash;
#[derive(Clone, Debug)]
struct OrderedRecords<K> {
    records: BTreeMap<u64, Record>,
    by_key: HashMap<K, VecDeque<u64>>,
    next: u64,
}
impl<K: Eq + Hash + Copy> OrderedRecords<K> {
    fn new() -> Self {
        Self {
            records: BTreeMap::new(),
            by_key: HashMap::new(),
            next: 0,
        }
    }
    fn push(&mut self, key: K, r: Record) {
        let id = self.next;
        self.next = self.next.checked_add(1).expect("record serial");
        self.records.insert(id, r);
        self.by_key.entry(key).or_default().push_back(id);
    }
    fn pop(&mut self, key: K) -> Option<Record> {
        let q = self.by_key.get_mut(&key)?;
        let id = q.pop_front()?;
        if q.is_empty() {
            self.by_key.remove(&key);
        }
        self.records.remove(&id)
    }
    fn clear(&mut self) {
        self.records.clear();
        self.by_key.clear();
        self.next = 0;
    }
    fn iter(&self) -> impl Iterator<Item = &Record> {
        self.records.values()
    }
}
type ReleaseKey = (i16, u8);
type RetractKey = (i64, i64, u16, i16);
fn release_key(n: Note) -> ReleaseKey {
    (n.pitch, n.channel)
}
fn retract_key(n: Note) -> RetractKey {
    (n.start, n.end, n.track, n.pitch)
}
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub attempts: u32,
    pub base: u64,
    pub hits: u32,
    pub wrong: u32,
    /// Native press counter, independent of awarded hits and strays.
    pub events: u32,
    pub combo: u32,
    pub best: u32,
    pub score: f64,
}
#[derive(Clone, Debug)]
pub struct Ledger {
    pub records: Vec<Record>,
    pending: OrderedRecords<ReleaseKey>,
    completed: OrderedRecords<RetractKey>,
    pub stats: Stats,
    melody: bool,
}
impl Ledger {
    pub fn new(notes: impl IntoIterator<Item = Note>, melody: bool) -> Self {
        Self {
            records: notes.into_iter().map(Record::new).collect(),
            pending: OrderedRecords::new(),
            completed: OrderedRecords::new(),
            stats: Stats::default(),
            melody,
        }
    }
    /// Source-record index remains valid for the lifetime of a song.
    /// Reject double scoring and malformed indices at the API boundary.
    pub fn hit(&mut self, index: usize, at: i64, base: u32, accuracy: f64) -> bool {
        let Some(r) = self.records.get_mut(index) else {
            return false;
        };
        if r.state >= 2 || !accuracy.is_finite() {
            return false;
        }
        let s = &mut self.stats;
        let factor = if self.melody {
            1.
        } else {
            (f64::from(s.combo) / 10. + 1.).min(2.5)
        };
        r.earned = crate::praise::score(base, factor, crate::praise::level(accuracy));
        r.attack = at;
        r.base = base;
        r.state = 2;
        s.attempts = s.attempts.saturating_add(1);
        s.base = s.base.saturating_add(u64::from(base));
        s.hits = s.hits.saturating_add(1);
        s.combo = s.combo.saturating_add(1);
        s.best = s.best.max(s.combo);
        s.score += r.earned;
        self.pending.push(release_key(r.note), *r);
        true
    }
    pub fn miss(&mut self, index: usize, base: u32) -> bool {
        let Some(r) = self.records.get_mut(index) else {
            return false;
        };
        if r.state >= 2 {
            return false;
        }
        r.base = base;
        r.state = 3;
        let s = &mut self.stats;
        s.attempts = s.attempts.saturating_add(1);
        s.base = s.base.saturating_add(u64::from(base));
        s.combo = 0;
        true
    }
    pub fn wrong(&mut self) {
        let s = &mut self.stats;
        s.wrong = s.wrong.saturating_add(1);
        s.combo = 0;
        s.score = (s.score - 10.).max(0.);
    }
    pub fn release(&mut self, pitch: i16, channel: u8, at: i64) -> bool {
        let Some(mut r) = self.pending.pop((pitch, channel)) else {
            return false;
        };
        r.release = at;
        self.stats.score += r.duration();
        self.completed.push(retract_key(r.note), r);
        true
    }
    pub fn count_press(&mut self, candidates: usize) {
        self.stats.events = self
            .stats
            .events
            .saturating_add(u32::try_from(candidates.max(1)).unwrap_or(u32::MAX));
    }
    /// Snapshot the final result without mutating the live release queues.
    pub fn final_result(
        &self,
        mode: u8,
        expected: (i64, i64),
        elapsed: i64,
        length: i64,
    ) -> crate::native_score_result::FinalResult {
        use crate::native_score_result::{FinalInput, Hold, finalize};
        let holds = self
            .completed
            .iter()
            .map(|r| (r, Some(r.release)))
            .chain(self.pending.iter().map(|r| (r, None)))
            .map(|(r, release)| Hold {
                start: r.note.start,
                end: r.note.end,
                attack: r.attack,
                release,
            })
            .collect::<Vec<_>>();
        finalize(
            &FinalInput {
                mode,
                settled: self.stats.score,
                hits: self.stats.hits,
                attempts: self.stats.attempts,
                wrong: self.stats.wrong,
                events: self.stats.events,
                expected_union: expected.0,
                expected_total: expected.1,
                elapsed,
                length,
            },
            &holds,
        )
    }

    pub fn live_score(&self, at: i64) -> f64 {
        self.stats.score
            + self
                .pending
                .iter()
                .map(|r| {
                    crate::praise::credited_us(r.note.start, r.note.end, r.attack, at) as f64 * 250.
                        / 1e6
                })
                .sum::<f64>()
    }
    /// Native calculator clears ALL pending records, searches first
    /// completed record by its four-field key, and debits ten points even
    /// for state 0. Caller resets the source record immediately after.
    pub fn retract(&mut self, index: usize) -> bool {
        let Some(r) = self.records.get_mut(index) else {
            return false;
        };
        self.pending.clear();
        if let Some(c) = self.completed.pop(retract_key(r.note)) {
            r.release = c.release;
        }
        let s = &mut self.stats;
        s.score = (s.score - (r.earned + 10. + r.duration())).max(0.);
        if r.state == 2 || r.state == 3 {
            s.attempts = s.attempts.saturating_sub(1);
            s.base = s.base.saturating_sub(u64::from(r.base));
            if r.state == 2 {
                s.hits = s.hits.saturating_sub(1)
            }
        }
        s.combo = 0;
        *r = Record::new(r.note);
        true
    }
}

pub fn seek_retraction(
    ledger: &mut Ledger,
    old: i64,
    new: i64,
    cursor: usize,
    anchors: &[(i64, usize)],
    window: i64,
) -> Option<(usize, Vec<usize>)> {
    if ledger.records.is_empty()
        || cursor > ledger.records.len()
        || anchors.is_empty()
        || anchors.iter().any(|&(_, i)| i >= ledger.records.len())
        || anchors.windows(2).any(|w| w[0].0 > w[1].0)
    {
        return None;
    }
    let limit = old.saturating_add(window.max(0)).saturating_add(1000);
    let mut j = cursor;
    while j < ledger.records.len() && ledger.records[j].note.start <= limit {
        j += 1
    }
    let mut i = j.saturating_sub(1);
    let mut retracted = Vec::new();
    while ledger.records[i].note.start >= new {
        ledger.retract(i);
        retracted.push(i);
        if i == 0 {
            break;
        }
        i -= 1;
    }
    let next = anchors
        .partition_point(|&(t, _)| t < new)
        .min(anchors.len() - 1);
    Some((anchors[next].1, retracted))
}

/// Waiting melody elapsed-time update before score retraction. Saturating
/// integer arithmetic is intentional for malformed extreme timestamps.
pub fn seek_elapsed(
    elapsed: i64,
    old: i64,
    new: i64,
    first: i64,
    length: i64,
    waiting: bool,
) -> i64 {
    if !waiting {
        return elapsed;
    }
    let end = first.saturating_add(length);
    let delta = if (new < 0 && old < 0) || (end < new && end < old) {
        0
    } else {
        (if end <= new { old } else { old.min(end) }).saturating_sub(new)
    };
    if new < first {
        0
    } else {
        elapsed.saturating_sub(delta).max(0)
    }
}
