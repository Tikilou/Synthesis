// SPDX-License-Identifier: AGPL-3.0-only
//! Optional tempo exercise: compare key attacks with the MIDI time axis.
//! Does not require a note release, and cannot advance the "wait for notes"
//! exercise. This module is deliberately GUI/audio-framework independent.
use crate::midi::Song;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grade {
    OnTime,
    Early,
    Late,
    Wrong,
    /// Native chain intentionally does not penalize this attack.
    Ignored,
}
#[derive(Debug, Clone)]
struct Expected {
    at: f64,
    micros: i64,
    end_micros: i64,
    channel: u8,
    track: u16,
    pitch: u8,
    claimed: bool,
    source_order: Option<u64>,
    /// Fixed chord identity: never shift the grouping anchor after one hit.
    group: usize,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub on_time: u32,
    pub early: u32,
    pub late: u32,
    pub missed: u32,
    pub wrong: u32,
}
impl Stats {
    /// Do not save a cancelled countdown or an untouched exercise as a 0% attempt.
    /// Extra notes are real evaluated input even when no expected note was hit.
    pub fn evaluated(&self) -> bool {
        self.on_time != 0
            || self.early != 0
            || self.late != 0
            || self.missed != 0
            || self.wrong != 0
    }
    pub fn hits(&self) -> u32 {
        self.on_time + self.early + self.late
    }
    pub fn total(&self) -> u32 {
        self.hits() + self.missed
    }
}
#[derive(Debug, Clone, Copy)]
struct PendingRelease {
    start: i64,
    end: i64,
    attack: i64,
}
pub struct RhythmPractice {
    events: Vec<Expected>,
    scan: usize,
    pending_count: usize,
    speed: f64,
    stats: Stats,
    /// Song-time offset (input − expected start) of the last claimed attack.
    last_offset: Option<f64>,
    last_source_order: Option<u64>,
    pending_releases: BTreeMap<(u8, u8), VecDeque<PendingRelease>>,
    native: Option<crate::native_melody::Chain>,
    exact_source: bool,
    native_level: Option<u8>,
}
impl RhythmPractice {
    const WINDOW_US: i64 = 400_000;
    const ON_TIME: f64 = 0.060;
    #[cfg(test)]
    pub fn new(song: &Song, track: u16, speed: f64) -> Self {
        Self::new_in_range(song, track, speed, None)
    }
    /// Restrict expected note attacks to an explicitly configured loop.
    #[cfg(test)]
    pub fn new_in_range(song: &Song, track: u16, speed: f64, range: Option<(f64, f64)>) -> Self {
        Self::new_in_range_filtered(song, track, speed, range, |_| true)
    }
    /// Build only the expected attacks, using borrowed MIDI notes and the
    /// current hand/split assignment. Never clone the full score to start
    /// a rhythm exercise on a large file.
    pub fn new_in_range_filtered(
        song: &Song,
        track: u16,
        speed: f64,
        range: Option<(f64, f64)>,
        mut playable: impl FnMut(&crate::midi::Note) -> bool,
    ) -> Self {
        let mut events: Vec<_> = song
            .notes
            .iter()
            .filter(|n| {
                (track == crate::midi::ALL_TRACKS || n.track == track)
                    && n.channel != 9
                    && range.is_none_or(|(a, b)| n.start >= a && n.start < b)
                    && playable(n)
            })
            .map(|n| Expected {
                at: n.start,
                micros: (n.start * 1_000_000.).round() as i64,
                end_micros: (n.end * 1_000_000.).round() as i64,
                channel: n.channel,
                track: n.track,
                pitch: n.pitch,
                claimed: false,
                source_order: n.source_order.map(|(id, _)| id),
                group: 0,
            })
            .collect();
        events.sort_by(|a, b| a.at.total_cmp(&b.at).then_with(|| a.pitch.cmp(&b.pitch)));
        // The earliest onset anchors each 35ms chord. Recompute only when
        // constructing the exercise, not as individual notes are claimed or
        // expire: a moving anchor leaks notes from the following chord.
        let mut group_at = f64::NEG_INFINITY;
        let mut group = 0;
        for event in &mut events {
            if event.at - group_at > 0.035 {
                group_at = event.at;
                group += 1;
            }
            event.group = group;
        }
        let pending_count = events.len();
        Self {
            events,
            scan: 0,
            pending_count,
            speed: if speed.is_nan() {
                1.
            } else {
                speed.clamp(0.01, 5.)
            },
            stats: Stats::default(),
            last_offset: None,
            last_source_order: None,
            pending_releases: BTreeMap::new(),
            native: None,
            exact_source: false,
            native_level: None,
        }
    }
    /// Adopt the native timed state machine only for a complete, exact source selection.
    /// Legacy UI grades remain a projection of the accepted native records.
    pub(crate) fn enable_native_timed(
        &mut self,
        times: &crate::midi::NativeSourceTimes,
        selected: &crate::midi::NativeSelection,
        recital: bool,
    ) -> bool {
        use crate::{
            native_melody::{Chain, Config},
            native_score::Note,
        };
        if self.stats.evaluated() || self.native.is_some() || self.events.is_empty() {
            return false;
        }
        let Some(mut ids) = self
            .events
            .iter()
            .map(|e| e.source_order)
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        ids.sort_unstable();
        if !ids.iter().copied().eq(selected.keys().copied())
            || selected.values().any(|&(_, h)| !matches!(h, 1 | 2))
        {
            return false;
        }
        let mut events = self.events.clone();
        for e in &mut events {
            let Some(&(start, end)) = e.source_order.and_then(|id| times.get(&id)) else {
                return false;
            };
            if end < start {
                return false;
            }
            e.micros = start;
            e.end_micros = end;
            e.at = start as f64 / 1e6;
        }
        events.sort_by_key(|e| {
            (
                e.micros,
                e.end_micros,
                e.pitch,
                selected[&e.source_order.unwrap()].0,
            )
        });
        let mut anchor = f64::NEG_INFINITY;
        let mut group = 0;
        for e in &mut events {
            if e.at - anchor > 0.035 {
                anchor = e.at;
                group += 1;
            }
            e.group = group;
        }
        let Some(first) = times.values().map(|&(start, _)| start).min() else {
            return false;
        };
        let chain = Chain::new(
            events.iter().map(|e| {
                let (track, hand) = selected[&e.source_order.unwrap()];
                (
                    Note {
                        start: e.micros,
                        end: e.end_micros,
                        track,
                        pitch: i16::from(e.pitch),
                        channel: e.channel,
                    },
                    hand,
                    0,
                )
            }),
            Config {
                mode: if recital { 2 } else { 0 },
                practice: false,
                concurrent: false,
                first,
                wide: Self::WINDOW_US,
                narrow: 30_000,
                mask: 3,
                low: 0,
                high: 127,
                base: (self.speed * 100.).round() as u32,
            },
        );
        self.events = events;
        self.native = Some(chain);
        self.exact_source = true;
        true
    }

    /// The timing and scoring state machine does not require the exact
    /// integer source identity used for cross-application score publication.
    /// Use the decoded song clock when the exact pairing is unavailable.
    pub(crate) fn enable_decoded_timed(&mut self, first: f64, recital: bool) {
        use crate::{
            native_melody::{Chain, Config},
            native_score::Note,
        };
        if self.native.is_some() || self.stats.evaluated() || self.events.is_empty() {
            return;
        }
        self.events
            .sort_by_key(|e| (e.micros, e.end_micros, e.pitch, e.track));
        let mut group_at = f64::NEG_INFINITY;
        let mut group = 0;
        for e in &mut self.events {
            if e.at - group_at > 0.035 {
                group_at = e.at;
                group += 1;
            }
            e.group = group;
        }
        self.native = Some(Chain::new(
            self.events.iter().map(|e| {
                (
                    Note {
                        start: e.micros,
                        end: e.end_micros,
                        track: e.track,
                        pitch: i16::from(e.pitch),
                        channel: e.channel,
                    },
                    1,
                    0,
                )
            }),
            Config {
                mode: if recital { 2 } else { 0 },
                practice: false,
                concurrent: false,
                first: (first * 1e6).round() as i64,
                wide: Self::WINDOW_US,
                narrow: 30_000,
                mask: 3,
                low: 0,
                high: 127,
                base: (self.speed * 100.).round() as u32,
            },
        ));
        self.exact_source = false;
    }
    pub(crate) fn native_final_record(
        &self,
        user: &str,
        at_unix: u64,
    ) -> Option<(String, crate::native_score_result::StoredScore)> {
        if !self.exact_source {
            return None;
        }
        let chain = self.native.as_ref()?;
        let stats = &chain.ledger.stats;
        if self.pending_count != 0 || stats.attempts as usize != self.events.len() {
            return None;
        }
        let result = chain.final_result(0, 0);
        if !result.published || !result.score.is_finite() {
            return None;
        }
        Some((
            result.prepared_key?,
            crate::native_score_result::StoredScore {
                attempts: stats.attempts.try_into().ok()?,
                hits: stats.hits.try_into().ok()?,
                wrong: stats.wrong.try_into().ok()?,
                events: stats.events.try_into().ok()?,
                best: stats.best.try_into().ok()?,
                speed_integral: stats.base.try_into().ok()?,
                score: result.score as i64,
                credited: result.credited,
                expected_union: result.expected_union,
                expected_total: result.expected_total,
                overage: 0,
                practice: false,
                recital: chain.config.mode == 2,
                user: user.to_owned(),
                date_time: crate::native_score_result::format_utc(at_unix.try_into().ok()?)?,
            },
        ))
    }
    pub(crate) fn native_active(&self) -> bool {
        self.native.is_some()
    }
    pub(crate) fn native_feedback(&self) -> Option<(&crate::native_score::Stats, Option<u8>)> {
        self.native
            .as_ref()
            .map(|c| (&c.ledger.stats, self.native_level))
    }
    pub(crate) fn native_live_score(&self, position: f64) -> Option<f64> {
        self.native
            .as_ref()
            .map(|c| c.ledger.live_score((position * 1e6).round() as i64))
    }
    #[cfg(test)]
    pub fn set_speed(&mut self, speed: f64) {
        if !speed.is_nan() {
            self.speed = speed.clamp(0.01, 5.);
            if let Some(c) = &mut self.native {
                c.config.base = (self.speed * 100.).round() as u32;
            }
        }
    }
    pub fn stats(&self) -> Stats {
        self.stats
    }
    /// Song-time offset of the attack graded by the last `note_on` hit.
    pub fn last_offset(&self) -> Option<f64> {
        self.last_offset
    }
    pub fn last_source_order(&self) -> Option<u64> {
        self.last_source_order
    }
    pub fn expected_count(&self) -> usize {
        self.events.len()
    }
    pub fn pending(&self) -> usize {
        self.pending_count
    }
    pub fn next_pitches(&self) -> BTreeSet<u8> {
        let first = self
            .events
            .iter()
            .skip(self.scan)
            .find(|event| !event.claimed);
        let Some(first) = first else {
            return BTreeSet::new();
        };
        let group = first.group;
        self.events
            .iter()
            .skip(self.scan)
            .skip_while(|event| event.group < group)
            .take_while(|event| event.group == group)
            .filter(|event| !event.claimed)
            .map(|event| event.pitch)
            .collect()
    }
    pub fn advance(&mut self, position: f64) {
        if position.is_nan() {
            return;
        }
        if let Some(chain) = &mut self.native {
            let before = self.stats.missed;
            chain.advance_states_report((position * 1e6).round() as i64, None, |i| {
                self.events[i].claimed = true;
                self.stats.missed += 1;
                self.pending_count -= 1;
            });
            self.scan = chain.cursor;
            if before != self.stats.missed {
                self.native_level = None;
            }
            return;
        }
        let cutoff = ((position * 1_000_000.).round() as i64).saturating_sub(Self::WINDOW_US);
        while self.scan < self.events.len()
            && (position == f64::INFINITY || self.events[self.scan].micros < cutoff)
        {
            if !self.events[self.scan].claimed {
                self.stats.missed += 1;
                self.pending_count -= 1;
            }
            self.scan += 1;
        }
    }
    pub fn note_on(&mut self, pitch: u8, position: f64) -> Grade {
        self.last_source_order = None;
        if let Some(chain) = &mut self.native {
            use crate::native_melody::{Action, Input};
            self.last_offset = None;
            if !position.is_finite() {
                return Grade::Ignored;
            }
            let at = (position * 1e6).round() as i64;
            let mut actions = Vec::new();
            chain.event(
                Input {
                    status: 0x90,
                    data1: pitch,
                    data2: 100,
                },
                at,
                &mut actions,
            );
            let mut grade = Grade::Ignored;
            for action in actions {
                match action {
                    Action::Score(i, _, _, accuracy) => {
                        let e = &mut self.events[i];
                        e.claimed = true;
                        self.pending_count -= 1;
                        let offset = (at - e.micros) as f64 / 1e6;
                        if self.last_source_order.is_none() {
                            self.last_source_order = e.source_order;
                            self.last_offset = Some(offset);
                        }
                        grade = if (offset / self.speed).abs() <= Self::ON_TIME {
                            self.stats.on_time += 1;
                            Grade::OnTime
                        } else if offset < 0. {
                            self.stats.early += 1;
                            Grade::Early
                        } else {
                            self.stats.late += 1;
                            Grade::Late
                        };
                        self.native_level = Some(crate::praise::level(accuracy));
                    }
                    Action::Wrong => {
                        self.stats.wrong += 1;
                        self.native_level = None;
                        grade = Grade::Wrong;
                    }
                    _ => {}
                }
            }
            return grade;
        }
        self.advance(position);
        let mut candidates = Vec::new();
        if position.is_finite() {
            // Hand filtering occurred when the exercise was built.
            // Represent all eligible records with hand 1, and claimed
            // records with native state 2. No fake melody-state 1.
            crate::attack_candidates::scan(
                self.events
                    .iter()
                    .enumerate()
                    .skip(self.scan)
                    .map(|(i, e)| {
                        (
                            i,
                            crate::attack_candidates::Candidate {
                                onset: e.micros,
                                pitch: i16::from(e.pitch),
                                hand: 1,
                                state: if e.claimed { 2 } else { 0 },
                            },
                        )
                    }),
                i16::from(pitch),
                (position * 1_000_000.).round() as i64,
                2,
                Self::WINDOW_US,
                30_000,
                |distance, index| candidates.push((distance, index)),
            );
        }
        let group =
            crate::attack_candidates::group(candidates, |i| self.events[i].micros, false, 30_000);
        let chosen = group.first().copied();
        let Some(index) = chosen else {
            self.last_offset = None;
            self.stats.wrong += 1;
            return Grade::Wrong;
        };
        let attack = (position * 1_000_000.).round() as i64;
        for &i in &group {
            let e = &mut self.events[i];
            e.claimed = true;
            self.pending_releases
                .entry((e.pitch, e.channel))
                .or_default()
                .push_back(PendingRelease {
                    start: e.micros,
                    end: e.end_micros,
                    attack,
                });
        }
        self.last_source_order = self.events[index].source_order;
        self.pending_count -= group.len();
        self.last_offset = Some(position - self.events[index].at);
        let offset = (position - self.events[index].at) / self.speed;
        if offset.abs() <= Self::ON_TIME {
            self.stats.on_time += group.len() as u32;
            Grade::OnTime
        } else if offset < 0. {
            self.stats.early += group.len() as u32;
            Grade::Early
        } else {
            self.stats.late += group.len() as u32;
            Grade::Late
        }
    }
    pub(crate) fn provisional_credits(&self, position: f64) -> impl Iterator<Item = i64> + '_ {
        let at = (position * 1_000_000.).round() as i64;
        self.pending_releases
            .values()
            .flatten()
            .map(move |n| crate::praise::credited_us(n.start, n.end, n.attack, at))
    }
    /// Release the first scored record for each score channel matching
    /// the logical input pitch. The original performs this per rekeyed
    /// held identity; the Linux multi-device layer still consolidates pitch.
    pub(crate) fn note_off(&mut self, pitch: u8, position: f64) -> i64 {
        if !position.is_finite() {
            return 0;
        }
        let release = (position * 1_000_000.).round() as i64;
        if let Some(chain) = &mut self.native {
            chain.event(
                crate::native_melody::Input {
                    status: 0x80,
                    data1: pitch,
                    data2: 0,
                },
                release,
                &mut Vec::new(),
            );
            return 0; // the native ledger owns release credits
        }
        let mut credit = 0i64;
        for channel in 0..16 {
            let key = (pitch, channel);
            if let Some(queue) = self.pending_releases.get_mut(&key) {
                if let Some(n) = queue.pop_front() {
                    credit = credit.saturating_add(crate::praise::credited_us(
                        n.start, n.end, n.attack, release,
                    ));
                }
                if queue.is_empty() {
                    self.pending_releases.remove(&key);
                }
            }
        }
        credit
    }
    /// Restart the same exercise window while keeping cumulative results.
    /// This is used by repeated practice, not by a graded recital.
    pub fn restart(&mut self) {
        // Native timed mode is admitted only without a loop. If an external
        // caller nevertheless requests a restart, fall back to legacy state.
        self.native = None;
        self.exact_source = false;
        self.native_level = None;
        self.scan = 0;
        self.last_source_order = None;
        self.last_offset = None;
        self.pending_releases.clear();
        self.pending_count = self.events.len();
        for event in &mut self.events {
            event.claimed = false;
        }
    }
    pub fn finish(&mut self) {
        self.advance(f64::INFINITY);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decoded_timed_modes_use_reference_miss_window_without_publishing_source_identity() {
        for recital in [false, true] {
            let song = s(&[(1., 60, 0), (2., 64, 0)]);
            let mut p = RhythmPractice::new(&song, 0, 1.);
            p.enable_decoded_timed(1., recital);
            assert!(p.native_active());
            p.advance(1.199999);
            assert_eq!(p.stats().missed, 0);
            p.advance(1.2);
            assert_eq!(p.stats().missed, 1);
            assert_eq!(p.note_on(64, 2.), Grade::OnTime);
            p.note_off(64, 2.4);
            p.finish();
            assert_eq!((p.stats().hits(), p.stats().missed), (1, 1));
            assert!(p.native_final_record("Player", 1).is_none());
        }
    }

    #[test]
    fn decoded_timed_modes_do_not_grade_wrong_notes_before_first_attack() {
        for recital in [false, true] {
            let song = s(&[(1., 60, 0), (3., 64, 0)]);
            let mut practice = RhythmPractice::new(&song, 0, 1.);
            practice.enable_decoded_timed(1., recital);
            assert_eq!(practice.note_on(61, 0.999999), Grade::Ignored);
            practice.note_off(61, 0.999999);
            assert!(!practice.stats().evaluated());
            assert_eq!(practice.note_on(61, 1.), Grade::Wrong);
            practice.note_off(61, 1.);
            assert_eq!(practice.stats().wrong, 1);
            assert!(practice.stats().evaluated());
            assert_eq!(practice.note_on(60, 1.), Grade::OnTime);
            assert_eq!(practice.stats().hits(), 1);
            assert_eq!(practice.note_on(64, 2.85), Grade::Early);
            assert_eq!(practice.stats().hits(), 2);
            assert!(practice.native_final_record("Player", 1).is_none());
        }
    }

    #[test]
    fn native_timed_modes_share_exact_state_and_score_boundaries() {
        for recital in [false, true] {
            let mut song = s(&[(1., 60, 0), (1., 60, 0), (1.1, 60, 0), (2., 64, 0)]);
            song.notes[1].channel = 1;
            for (i, n) in song.notes.iter_mut().enumerate() {
                n.source_order = Some((i as u64, Some(i as u64 + 4)));
            }
            let times = std::sync::Arc::new(crate::midi::NativeTimes::test_times(
                song.notes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        (
                            i as u64,
                            ((n.start * 1e6).round() as i64, (n.end * 1e6).round() as i64),
                        )
                    })
                    .collect(),
            ));
            let mut p = RhythmPractice::new(&song, 0, 1.);
            assert!(
                !p.enable_native_timed(
                    &times,
                    &[(0, (0, 1)), (1, (1, 2)), (2, (0, 1))]
                        .into_iter()
                        .collect(),
                    recital
                )
            );
            assert!(!p.native_active());
            assert!(
                p.enable_native_timed(
                    &times,
                    &[(0, (0, 1)), (1, (1, 2)), (2, (0, 1)), (3, (0, 2))]
                        .into_iter()
                        .collect(),
                    recital
                )
            );
            assert_eq!(p.note_on(70, 0.1), Grade::Ignored);
            assert_eq!(p.stats().wrong, 0);
            assert_eq!(p.note_on(60, 1.), Grade::OnTime);
            assert_eq!(p.stats().hits(), 2);
            assert_eq!(p.native_feedback().unwrap().0.combo, 2);
            // live_score also includes provisional holding credit.
            let attack_score = p.native_feedback().unwrap().0.score;
            assert!((attack_score - 241.5).abs() < 1e-9);
            assert_eq!(p.note_off(60, 1.3), 0);
            assert!(p.native_live_score(1.3).unwrap() > attack_score);
            let settled = p.native_live_score(1.3).unwrap();
            p.note_off(60, 1.3);
            assert_eq!(p.native_live_score(1.3).unwrap(), settled);
            p.advance(1.299999);
            assert_eq!(p.stats().missed, 0);
            p.advance(1.3);
            assert_eq!(p.stats().missed, 1);
            assert_eq!(p.native_feedback().unwrap().0.combo, 0);
            p.finish();
            assert_eq!(p.stats().total(), 4);
            assert_eq!(p.stats().missed, 2);
            assert_eq!(p.pending(), 0);
            let (stats, _) = p.native_feedback().unwrap();
            assert_eq!(stats.attempts, 4);
            assert_eq!(stats.base, 400);
        }
    }
    #[test]
    fn release_credits_each_score_channel_once_and_restart_discards_pending() {
        use crate::midi::Note;
        let s = Song {
            name: "release".into(),
            metadata: vec![],
            commands: vec![],
            duration: 4.,
            ppq: 480,
            tracks: 1,
            notes: vec![
                Note {
                    start: 1.,
                    end: 2.,
                    pitch: 60,
                    velocity: 100,
                    track: 0,
                    channel: 0,
                    source_order: None,
                },
                Note {
                    start: 1.,
                    end: 2.5,
                    pitch: 60,
                    velocity: 100,
                    track: 0,
                    channel: 1,
                    source_order: None,
                },
                Note {
                    start: 3.,
                    end: 3.5,
                    pitch: 60,
                    velocity: 100,
                    track: 0,
                    channel: 0,
                    source_order: None,
                },
            ],
        };
        let mut r = RhythmPractice::new(&s, 0, 1.);
        assert_eq!(r.note_on(60, 1.), Grade::OnTime);
        assert_eq!(r.stats().hits(), 2);
        assert_eq!(r.note_off(60, 1.1), 400_000);
        assert_eq!(r.note_off(60, 1.2), 0);
        assert_eq!(r.note_on(60, 3.), Grade::OnTime);
        r.restart();
        assert_eq!(r.note_off(60, 3.5), 0);
        assert_eq!(r.last_offset(), None);
    }
    #[test]
    fn candidate_identity_and_equal_microsecond_distance_are_stable() {
        let mut song = s(&[(0.1, 60, 0), (0.3, 60, 0)]);
        song.notes[0].source_order = Some((77, None));
        song.notes[1].source_order = Some((99, None));
        let mut practice = RhythmPractice::new(&song, 0, 1.);
        assert_ne!(practice.note_on(60, 0.2), Grade::Wrong);
        assert_eq!(practice.last_source_order(), Some(77));
        assert_ne!(practice.note_on(60, 0.2), Grade::Wrong);
        assert_eq!(practice.last_source_order(), Some(99));
        assert_eq!(practice.note_on(60, 0.2), Grade::Wrong);
        assert_eq!(practice.last_source_order(), None);
    }

    use crate::midi::{Note, Song};
    fn s(list: &[(f64, u8, u16)]) -> Song {
        Song {
            name: "tempo".into(),
            metadata: Vec::new(),
            notes: list
                .iter()
                .map(|&(at, pitch, track)| Note {
                    source_order: None,
                    start: at,
                    end: at + 0.3,
                    pitch,
                    channel: 0,
                    velocity: 100,
                    track,
                })
                .collect(),
            commands: vec![],
            duration: 5.,
            ppq: 480,
            tracks: 3,
        }
    }
    #[test]
    fn last_offset_is_the_song_time_distance_of_the_claimed_attack() {
        let mut t = RhythmPractice::new(&s(&[(1., 60, 0), (2., 62, 0)]), 0, 2.);
        assert_eq!(t.last_offset(), None);
        t.note_on(60, 0.96);
        assert!((t.last_offset().unwrap() + 0.04).abs() < 1e-9);
        t.note_on(61, 1.5);
        assert_eq!(t.last_offset(), None);
        t.note_on(62, 2.1);
        assert!((t.last_offset().unwrap() - 0.1).abs() < 1e-9);
    }
    #[test]
    fn no_score_until_an_actual_rhythm_event_is_evaluated() {
        let mut practice = RhythmPractice::new(&s(&[(1., 60, 0)]), 0, 1.);
        assert!(!practice.stats().evaluated());
        practice.advance(0.25);
        assert!(!practice.stats().evaluated());
        practice.note_on(61, 0.25);
        assert!(practice.stats().evaluated());
        let mut missed = RhythmPractice::new(&s(&[(1., 60, 0)]), 0, 1.);
        missed.advance(2.0);
        assert!(missed.stats().evaluated());
    }
    #[test]
    fn chords_and_early_late_on_time_are_independently_evaluated() {
        let mut t = RhythmPractice::new(
            &s(&[(1., 60, 0), (1., 64, 0), (2., 67, 0), (3., 69, 0)]),
            0,
            1.,
        );
        assert_eq!(t.note_on(60, 0.98), Grade::OnTime);
        assert_eq!(t.note_on(64, 0.9), Grade::Early);
        assert_eq!(t.note_on(67, 2.09), Grade::Late);
        assert_eq!(t.note_on(69, 3.12), Grade::Late);
        t.finish();
        assert_eq!(
            t.stats(),
            Stats {
                on_time: 1,
                early: 1,
                late: 2,
                missed: 0,
                wrong: 0
            }
        );
    }
    #[test]
    fn misses_and_wrong_notes_are_separate() {
        let mut t = RhythmPractice::new(&s(&[(0., 60, 0), (1., 62, 0), (2., 64, 0)]), 0, 1.);
        assert_eq!(t.note_on(61, 0.), Grade::Wrong);
        // Past the 0.4 s note window of the note at 1.0 s.
        t.advance(1.45);
        assert_eq!(t.stats().missed, 2);
        assert_eq!(t.note_on(64, 2.0), Grade::OnTime);
        t.finish();
        t.finish();
        assert_eq!(
            t.stats(),
            Stats {
                on_time: 1,
                missed: 2,
                wrong: 1,
                ..Stats::default()
            }
        );
    }

    #[test]
    fn nan_speed_does_not_corrupt_rhythm_grading() {
        let score = s(&[(1., 60, 0)]);
        let mut initial = RhythmPractice::new(&score, 0, f64::NAN);
        assert_eq!(initial.note_on(60, 1.), Grade::OnTime);

        let mut changed = RhythmPractice::new(&score, 0, 2.);
        changed.set_speed(f64::NAN);
        assert_eq!(changed.note_on(60, 1.1), Grade::OnTime);
    }
    #[test]
    fn selected_range_restarts_without_losing_accumulated_hits_or_errors() {
        let song = s(&[(0.2, 58, 0), (1.0, 60, 0), (1.5, 64, 0), (3., 67, 0)]);
        let mut p = RhythmPractice::new_in_range(&song, 0, 1., Some((0.9, 2.0)));
        assert_eq!(p.expected_count(), 2);
        assert_eq!(p.note_on(60, 1.), Grade::OnTime);
        assert_eq!(p.note_on(61, 1.3), Grade::Wrong);
        p.advance(1.95);
        assert_eq!(p.stats().missed, 1);
        p.restart();
        assert_eq!(p.pending(), 2);
        assert_eq!(p.next_pitches(), BTreeSet::from([60]));
        assert_eq!(p.note_on(60, 1.), Grade::OnTime);
        assert_eq!(p.note_on(64, 1.5), Grade::OnTime);
        assert_eq!(p.stats().on_time, 3);
        assert_eq!(p.stats().wrong, 1);
        assert_eq!(p.stats().missed, 1);
        assert_eq!(p.stats().total(), 4);
    }
    #[test]
    fn simultaneous_unisons_claim_as_a_group_but_repeated_attacks_do_not() {
        let mut t = RhythmPractice::new(&s(&[(1., 60, 0), (1., 60, 0), (1.01, 60, 0)]), 0, 1.);
        assert_eq!(t.note_on(60, 1.), Grade::OnTime);
        assert_eq!(t.stats().hits(), 2);
        assert_eq!(t.pending(), 1);
        assert_eq!(t.note_on(60, 1.01), Grade::OnTime);
        assert_eq!(t.stats().hits(), 3);
        assert_eq!(t.pending(), 0);
    }
    #[test]
    fn repeated_pitch_is_not_matched_twice() {
        let mut t = RhythmPractice::new(&s(&[(1., 60, 0), (1.15, 60, 0)]), 0, 1.);
        assert_eq!(t.note_on(60, 1.01), Grade::OnTime);
        assert_eq!(t.note_on(60, 1.14), Grade::OnTime);
        assert_eq!(t.note_on(60, 1.14), Grade::Wrong);
        t.finish();
        assert_eq!(t.stats().hits(), 2);
    }
    #[test]
    fn speed_affects_acceptance_window_in_song_seconds() {
        let mut t = RhythmPractice::new(&s(&[(1., 60, 0)]), 0, 2.);
        assert_eq!(t.note_on(60, 1.18), Grade::Late);
        assert_eq!(t.stats().total(), 1);
    }
    #[test]
    fn remaining_notes_exclude_matched_chord_keys_before_deadline() {
        let mut p = RhythmPractice::new(&s(&[(1., 60, 0), (1.01, 64, 0), (2., 67, 0)]), 0, 1.);
        assert_eq!(p.pending(), 3);
        assert_eq!(p.next_pitches(), BTreeSet::from([60, 64]));
        assert_eq!(p.note_on(60, 1.), Grade::OnTime);
        assert_eq!(p.pending(), 2);
        assert_eq!(p.next_pitches(), BTreeSet::from([64]));
        assert_eq!(p.note_on(64, 1.01), Grade::OnTime);
        assert_eq!(p.pending(), 1);
        assert_eq!(p.next_pitches(), BTreeSet::from([67]));
        p.advance(3.);
        assert_eq!(p.pending(), 0);
        assert_eq!(p.stats().missed, 1);
        p.restart();
        assert_eq!(p.pending(), 3);
    }
    #[test]
    fn chord_identity_does_not_slide_into_next_onset_after_a_hit() {
        // C4 and E4 belong to the chord anchored at 1.000. G4 starts a
        // distinct attack at 1.060 despite being just 30ms after E4.
        let song = s(&[(1., 60, 0), (1.03, 64, 0), (1.06, 67, 0)]);
        let mut practice = RhythmPractice::new(&song, 0, 1.);
        assert_eq!(practice.next_pitches(), BTreeSet::from([60, 64]));
        assert_eq!(practice.note_on(60, 1.), Grade::OnTime);
        assert_eq!(practice.next_pitches(), BTreeSet::from([64]));
        // The first onset has now aged out of the scan. E4 is still pending.
        practice.advance(1.157);
        assert_eq!(practice.next_pitches(), BTreeSet::from([64]));
        assert_eq!(practice.note_on(64, 1.03), Grade::OnTime);
        assert_eq!(practice.next_pitches(), BTreeSet::from([67]));
        assert_eq!(practice.note_on(67, 1.06), Grade::OnTime);
        assert!(practice.next_pitches().is_empty());
        assert_eq!(practice.pending(), 0);
        assert_eq!(practice.stats().hits(), 3);
        practice.restart();
        assert_eq!(practice.next_pitches(), BTreeSet::from([60, 64]));
    }

    #[test]
    fn selected_range_regroups_chords_within_the_range_only() {
        let song = s(&[(0.99, 60, 0), (1.01, 64, 0), (1.043, 67, 0), (1.07, 69, 0)]);
        let mut p = RhythmPractice::new_in_range(&song, 0, 1., Some((1., 2.)));
        assert_eq!(p.expected_count(), 3);
        assert_eq!(p.next_pitches(), BTreeSet::from([64, 67]));
        p.note_on(64, 1.01);
        assert_eq!(p.next_pitches(), BTreeSet::from([67]));
        p.note_on(67, 1.043);
        assert_eq!(p.next_pitches(), BTreeSet::from([69]));
    }

    #[test]
    fn borrowed_filter_matches_copied_hand_selection_across_split_and_loop() {
        let mut score = s(&[
            (0.9, 60, 0),
            (1., 60, 0),
            (1.01, 67, 0),
            (1.03, 64, 0),
            (1.06, 70, 0),
            (1.2, 74, 0),
            (1.3, 60, 1),
            (3., 72, 0),
        ]);
        score.notes[0].channel = 9;
        score.notes[2].channel = 1;
        score.notes[4].channel = 1;
        let filtered_song = Song {
            notes: score
                .notes
                .iter()
                .filter(|n| n.channel != 9 && n.channel == 0 && n.pitch < 70)
                .cloned()
                .collect(),
            ..score.clone()
        };
        for range in [None, Some((1.005, 1.5)), Some((1.04, 2.0))] {
            let mut borrowed = RhythmPractice::new_in_range_filtered(&score, 0, 0.75, range, |n| {
                n.channel == 0 && n.pitch < 70
            });
            let mut copied = RhythmPractice::new_in_range(&filtered_song, 0, 0.75, range);
            assert_eq!(borrowed.expected_count(), copied.expected_count());
            assert_eq!(borrowed.next_pitches(), copied.next_pitches());
            for (pitch, at) in [(60, 1.), (64, 1.03), (70, 1.06), (74, 1.2)] {
                assert_eq!(borrowed.note_on(pitch, at), copied.note_on(pitch, at));
                assert_eq!(borrowed.stats(), copied.stats());
                assert_eq!(borrowed.next_pitches(), copied.next_pitches());
            }
            borrowed.finish();
            copied.finish();
            assert_eq!(borrowed.stats(), copied.stats());
            borrowed.restart();
            copied.restart();
            assert_eq!(borrowed.pending(), copied.pending());
            assert_eq!(borrowed.next_pitches(), copied.next_pitches());
        }
    }

    #[test]
    fn borrowed_large_score_counts_only_selected_part_without_copy() {
        let mut score = s(&[]);
        score.notes = (0..80_000u32)
            .map(|i| Note {
                source_order: None,
                start: f64::from(i) * 0.01,
                end: f64::from(i) * 0.01 + 0.3,
                pitch: 50 + (i % 25) as u8,
                channel: (i % 4) as u8,
                velocity: 100,
                track: (i % 3) as u16,
            })
            .collect();
        let mut inspected = 0usize;
        let practice =
            RhythmPractice::new_in_range_filtered(&score, 1, 1., Some((100., 110.)), |n| {
                inspected += 1;
                n.channel == 1 && n.pitch < 60
            });
        let expected = score
            .notes
            .iter()
            .filter(|n| {
                n.start >= 100. && n.start < 110. && n.track == 1 && n.channel == 1 && n.pitch < 60
            })
            .count();
        assert_eq!(practice.expected_count(), expected);
        assert!(expected > 0);
        assert!(
            inspected <= 1001,
            "role lookup should not inspect notes outside the selected part and region"
        );
        assert!(practice.next_pitches().iter().all(|&pitch| pitch < 60));
    }

    #[test]
    fn only_selected_track_and_non_percussion_are_included() {
        let mut song = s(&[(0., 60, 1), (0., 65, 0)]);
        song.notes[1].channel = 9;
        assert_eq!(RhythmPractice::new(&song, 1, 1.).expected_count(), 1);
        assert_eq!(RhythmPractice::new(&song, 0, 1.).expected_count(), 0);
    }
}
