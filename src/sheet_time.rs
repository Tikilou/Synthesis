// SPDX-License-Identifier: AGPL-3.0-only
use crate::{
    midi::{Measure, ScoreTiming},
    sheet_layout::PositionedDivision,
    sheet_rhythm::NativeClock,
};
use std::rc::Rc;

#[derive(Clone, Debug)]
pub(crate) struct Intervals {
    pub measure: [i64; 2],
    pub divisions: Rc<[[i64; 2]]>,
}
impl Intervals {
    pub fn slot(&self, at: i64) -> Option<usize> {
        // Zero-length intervals are real; don't extend them to the next
        // engraved tick. A raw attack may straddle a quantized boundary.
        self.divisions.iter().position(|d| d[0] <= at && at < d[1])
    }
}
fn finalize(system: usize, local: usize, measure: [i64; 2], mut starts: Vec<i64>) -> Intervals {
    let mut next = 0;
    for (i, t) in starts.iter_mut().enumerate().rev() {
        if *t > 0 {
            next = *t;
        } else if next > 0 && (system != 0 || i != 0) {
            *t = next;
        }
    }
    for (i, t) in starts.iter_mut().enumerate().rev() {
        if *t != 0 {
            break;
        }
        if i != 0 || system != 0 || local != 0 {
            *t = measure[1];
        }
    }
    if let Some(t) = starts.first_mut().filter(|t| **t == 0) {
        *t = measure[0];
    }
    let divisions = starts
        .iter()
        .enumerate()
        .map(|(i, &t)| [t, starts.get(i + 1).copied().unwrap_or(measure[1])])
        .collect::<Vec<_>>()
        .into();
    Intervals { measure, divisions }
}

/// Only one raw timestamp per NoteOn, sorted by identity. Build once
/// per native score, not per raster or assignment revision.
pub(crate) struct SourceTimes {
    clock: NativeClock,
    attacks: Vec<(u64, i64)>,
    first: i64,
}
impl SourceTimes {
    pub fn new(score: &ScoreTiming) -> Option<Self> {
        let clock = NativeClock::new(score)?;
        let mut attacks = score
            .notes
            .iter()
            .map(|n| {
                Some((
                    n.source_order.0,
                    i64::try_from(clock.micros(n.start_tick)).ok()?,
                ))
            })
            .collect::<Option<Vec<_>>>()?;
        let first = attacks.first()?.1;
        attacks.sort_unstable_by_key(|a| a.0);
        // Parsed SMF IDs are unique. Refuse ambiguous fabricated scores.
        if attacks.windows(2).any(|p| p[0].0 == p[1].0) {
            return None;
        }
        Some(Self {
            clock,
            attacks,
            first,
        })
    }

    pub fn intervals(
        &self,
        score: &ScoreTiming,
        m: &Measure,
        system: usize,
        local: usize,
        divisions: &[PositionedDivision],
    ) -> Option<Intervals> {
        let (a, b) = m.ticks?;
        let end = i64::try_from(self.clock.micros(b as u64)).ok()?;
        let measure = [
            if system == 0 && local == 0 && self.first < end {
                self.first
            } else {
                i64::try_from(self.clock.micros(a as u64)).ok()?
            },
            end,
        ];
        let mut i = score.notes.partition_point(|n| (n.start_tick as f64) < a);
        let mut raw = Vec::with_capacity(divisions.len());
        for d in divisions {
            while score
                .notes
                .get(i)
                .is_some_and(|n| (n.start_tick as f64) < d.tick)
            {
                i += 1;
            }
            let mut at = 0;
            while let Some(n) = score
                .notes
                .get(i)
                .filter(|n| n.start_tick as f64 == d.tick && d.tick < b)
            {
                let time = self
                    .attacks
                    .get(
                        self.attacks
                            .binary_search_by_key(&n.source_order.0, |a| a.0)
                            .ok()?,
                    )?
                    .1;
                if time > 0 && (at == 0 || time < at) {
                    at = time;
                }
                i += 1;
            }
            raw.push(at);
        }
        Some(finalize(system, local, measure, raw))
    }
}
#[cfg(test)]
mod tests {}
