// SPDX-License-Identifier: AGPL-3.0-only
use crate::sheet_chord::{Chord, PlacedHead};
use std::collections::{BTreeMap, BTreeSet};
const LIMIT: u32 = 750;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Candidate {
    note: usize,
    staff: u32,
    tip: i32,
}
impl Candidate {
    fn new(note: usize, h: PlacedHead) -> Self {
        Self {
            note,
            staff: h.head.staff,
            tip: h.head.y() + if h.up { 1500 } else { -1750 },
        }
    }
}
fn cost(a: Candidate, b: Candidate) -> Option<u64> {
    let d = a.tip.abs_diff(b.tip);
    (a.staff == b.staff && d <= LIMIT).then_some(u64::from(d))
}

type Matching = (u64, Vec<(usize, usize)>);

/// Every candidate has a distinct staff within its rhythmic category.
/// A same-staff pair is unique. The original reaches a leaf only after
/// exhausting at least one list; reject an incomplete matching.
fn match_notes(a: &[Candidate], b: &[Candidate]) -> Option<Matching> {
    let destinations: BTreeMap<_, _> = b.iter().map(|c| (c.staff, *c)).collect();
    debug_assert_eq!(destinations.len(), b.len());
    debug_assert_eq!(
        a.iter().map(|c| c.staff).collect::<BTreeSet<_>>().len(),
        a.len()
    );
    let mut total = 0;
    let mut pairs = Vec::with_capacity(a.len().min(b.len()));
    for &left in a {
        if let Some(&right) = destinations.get(&left.staff)
            && let Some(d) = cost(left, right)
        {
            total += d;
            pairs.push((left.note, right.note));
        }
    }
    (pairs.len() == a.len().min(b.len()) && total < 2_000_000).then_some((total, pairs))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Beam {
    pub from: usize,
    pub to: usize,
    pub staff: u32,
    pub flags: u8,
    pub from_note: usize,
    pub to_note: usize,
}

impl Beam {
    pub(crate) fn stem(self, chord: &Chord, note: usize) -> Option<&crate::sheet_chord::Stem> {
        let local = note.checked_sub(chord.first)?;
        chord
            .stems
            .iter()
            .find(|s| s.representative == local && s.staff == self.staff && s.flags == self.flags)
    }
    pub(crate) fn stems(
        self,
        chords: &[Chord],
    ) -> Option<(&crate::sheet_chord::Stem, &crate::sheet_chord::Stem)> {
        Some((
            self.stem(chords.get(self.from)?, self.from_note)?,
            self.stem(chords.get(self.to)?, self.to_note)?,
        ))
    }
}

/// Native scans each attack in order and categories 2,3 separately.
/// The first positive written duration of a surviving representative
/// determines the destination. Incoming members cannot start a pair.
pub fn connect(chords: &mut [Chord], written_end: impl Fn(usize) -> u64) -> Vec<Beam> {
    let mut incoming = BTreeSet::new();
    let mut beams = BTreeSet::new();
    for i in 0..chords.len() {
        let source = &chords[i];
        for category in [2, 3] {
            let candidates = |chord: &Chord, exclude_incoming: bool| {
                let mut candidates = chord
                    .stems
                    .iter()
                    .filter(|s| s.flags == category - 1)
                    .filter_map(|s| {
                        let k = s.representative;
                        let note = chord.first + k;
                        (!exclude_incoming || !incoming.contains(&note))
                            .then(|| Candidate::new(note, chord.heads[k]))
                    })
                    .collect::<Vec<_>>();
                // The native vector is populated in note order.
                candidates.sort_unstable_by_key(|c| c.note);
                candidates
            };
            let a = candidates(source, true);
            let Some(tick) = a
                .iter()
                .map(|c| written_end(c.note))
                .find(|&end| end > source.tick)
            else {
                continue;
            };
            let Ok(j) = chords.binary_search_by_key(&tick, |c| c.tick) else {
                continue;
            };
            if j <= i {
                continue;
            }
            let b = candidates(&chords[j], false);
            let Some((_, pairs)) = match_notes(&a, &b) else {
                continue;
            };
            for (left, right) in pairs {
                incoming.insert(right);
                let staff = source.heads[left - source.first].head.staff;
                beams.insert(Beam {
                    from: i,
                    to: j,
                    staff,
                    flags: category - 1,
                    from_note: left,
                    to_note: right,
                });
            }
        }
    }
    let beams: Vec<_> = beams.into_iter().collect();
    for b in &beams {
        for (i, note) in [(b.from, b.from_note), (b.to, b.to_note)] {
            let chord = &mut chords[i];
            let local = note - chord.first;
            let stem = chord
                .stems
                .iter_mut()
                .find(|s| s.representative == local)
                .expect("paired representative");
            debug_assert_eq!((stem.staff, stem.flags), (b.staff, b.flags));
            stem.beamed = true;
        }
    }
    for chord in chords
        .iter_mut()
        .filter(|c| c.stems.iter().any(|s| s.beamed))
    {
        chord.refresh_bounds();
    }
    beams
}

pub fn bars(
    a: (f64, f64),
    b: (f64, f64),
    flags: u8,
    up: bool,
) -> impl Iterator<Item = [(f64, f64); 4]> {
    (0..flags).map(move |level| {
        let em = crate::sheet_metrics::LOGICAL_EM;
        let off = f64::from(level) * em * 3. / 16. * if up { 1. } else { -1. };
        let half = em / 16.;
        [
            (a.0, a.1 + off - half),
            (b.0, b.1 + off - half),
            (b.0, b.1 + off + half),
            (a.0, a.1 + off + half),
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn c(note: usize, staff: u32, tip: i32) -> Candidate {
        Candidate { note, staff, tip }
    }
    fn reference_match(a: Vec<Candidate>, b: Vec<Candidate>) -> Option<Matching> {
        fn visit(
            a: &[Candidate],
            b: &[Candidate],
            sum: u64,
            pairs: &mut Vec<(usize, usize)>,
            best: &mut Option<Matching>,
        ) {
            if a.is_empty() || b.is_empty() {
                if sum < 2_000_000 && best.as_ref().is_none_or(|(v, _)| sum < *v) {
                    *best = Some((sum, pairs.clone()));
                }
                return;
            }
            for i in 0..a.len() {
                for j in 0..b.len() {
                    let Some(v) = cost(a[i], b[j]) else {
                        continue;
                    };
                    let (mut aa, mut bb) = (a.to_vec(), b.to_vec());
                    pairs.push((aa.swap_remove(i).note, bb.swap_remove(j).note));
                    visit(&aa, &bb, sum + v, pairs, best);
                    pairs.pop();
                }
            }
        }
        let mut best = None;
        visit(&a, &b, 0, &mut Vec::new(), &mut best);
        best
    }
    #[test]
    fn exact_threshold_staff_and_incomplete_match() {
        assert_eq!(
            match_notes(&[c(0, 1, 0)], &[c(1, 1, 750)]),
            Some((750, vec![(0, 1)]))
        );
        assert!(match_notes(&[c(0, 1, 0)], &[c(1, 1, 751)]).is_none());
        assert!(match_notes(&[c(0, 1, 0)], &[c(1, 2, 0)]).is_none());
        assert!(match_notes(&[c(0, 1, 0), c(1, 2, 0)], &[c(2, 1, 0), c(3, 3, 0)]).is_none());
        assert_eq!(
            match_notes(&[c(0, 1, 0), c(1, 2, 0)], &[c(2, 2, 0)]),
            Some((0, vec![(1, 2)]))
        );
    }
    #[test]
    fn representative_matching_matches_native_permutations() {
        let mut rng = 1234567_u32;
        let normalize = |m: Option<Matching>| {
            m.map(|(cost, mut pairs)| {
                pairs.sort_unstable();
                (cost, pairs)
            })
        };
        for n in 0..=4 {
            for m in 0..=4 {
                for _ in 0..120 {
                    let mut make = |count: usize, offset: usize| {
                        let mut a = Vec::new();
                        for staff in 1..=4 {
                            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                            a.push(c(
                                offset + staff,
                                staff as u32,
                                ((rng >> 16) % 12) as i32 * 250 - 1000,
                            ));
                        }
                        for i in (1..a.len()).rev() {
                            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                            a.swap(i, rng as usize % (i + 1));
                        }
                        a.truncate(count);
                        a
                    };
                    let a = make(n, 0);
                    let b = make(m, 100);
                    assert_eq!(
                        normalize(match_notes(&a, &b)),
                        normalize(reference_match(a, b))
                    );
                }
            }
        }
    }
    #[test]
    fn dense_chords_have_one_candidate_per_staff_without_a_budget() {
        use crate::sheet_chord::{self, Head};
        let head = |steps| Head {
            staff: 1,
            steps,
            collision_steps: steps,
            symbol: '\u{e0a4}',
            category: 2,
            dotted: false,
            staccato: false,
            accidental: None,
        };
        let a = sheet_chord::prepare(0, 0, vec![head(0); 20_000]);
        let b = sheet_chord::prepare(20_000, 240, vec![head(1); 40_000]);
        assert_eq!(a.stems.len(), 1);
        assert_eq!(b.stems.len(), 1);
        let mut chords = vec![a, b];
        let beams = connect(&mut chords, |i| if i < 20_000 { 240 } else { 480 });
        assert_eq!(beams.len(), 1);
        assert_eq!((beams[0].from_note, beams[0].to_note), (19_999, 59_999));
        assert!(chords.iter().all(|c| c.stems[0].beamed));
    }
    #[test]
    fn extreme_representative_controls_duration_and_cost() {
        use crate::sheet_chord::{self, Head};
        let head = |steps| Head {
            staff: 1,
            steps,
            collision_steps: steps,
            symbol: '\u{e0a4}',
            category: 2,
            dotted: false,
            staccato: false,
            accidental: None,
        };
        let mut chords = vec![
            sheet_chord::prepare(0, 0, vec![head(0), head(4)]),
            sheet_chord::prepare(2, 180, vec![head(0)]),
            sheet_chord::prepare(3, 240, vec![head(4)]),
            sheet_chord::prepare(4, 480, vec![head(8), head(5), head(5)]),
            sheet_chord::prepare(7, 720, vec![head(6), head(9)]),
        ];
        assert_eq!(chords[0].stems[0].representative, 1);
        assert_eq!(chords[3].stems[0].representative, 1);
        let beams = connect(&mut chords, |i| match i {
            0 => 180,
            1 | 2 => 240,
            3 => 480,
            4..=6 => 720,
            _ => 960,
        });
        assert_eq!(
            beams
                .iter()
                .map(|b| (b.from, b.to, b.from_note, b.to_note))
                .collect::<Vec<_>>(),
            [(0, 2, 1, 3), (3, 4, 5, 7)]
        );
        assert!(!chords[1].stems[0].beamed);
    }
    #[test]
    fn bar_thickness_and_direction() {
        assert_eq!(
            bars((10., 20.), (30., 24.), 2, true).collect::<Vec<_>>(),
            [
                [(10., 18.), (30., 22.), (30., 26.), (10., 22.)],
                [(10., 24.), (30., 28.), (30., 32.), (10., 28.)]
            ]
        );
        assert_eq!(
            bars((10., 20.), (30., 24.), 2, false).nth(1).unwrap()[0],
            (10., 12.)
        );
    }
}
