// SPDX-License-Identifier: AGPL-3.0-only
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Note {
    pub onset: i64,
    pub end: i64,
    pub source_order: Option<u64>,
    pub pitch: i16,
    pub channel: u8,
    pub hand: u8,
    pub state: u8,
}

pub(crate) struct StateWindow {
    pub at: i64,
    pub mask: u8,
    pub practice: bool,
    pub loop_end: Option<i64>,
    pub wide: i64,
    pub narrow: i64,
}
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct StateAdvance {
    pub cursor: usize,
    pub misses: usize,
}
impl StateWindow {
    pub(crate) fn advance(&self, notes: &mut [Note], start: usize) -> StateAdvance {
        let mut result = StateAdvance {
            cursor: start.min(notes.len()),
            misses: 0,
        };
        let mut prefix = true;
        for (i, n) in notes.iter_mut().enumerate().skip(result.cursor) {
            let state = self.transition(n.onset, n.hand, n.state);
            if state == 3 && n.state != 3 {
                result.misses += 1;
            }
            n.state = state;
            if n.onset > self.at.saturating_add(self.wide) {
                break;
            }
            prefix &=
                n.onset.saturating_add(self.wide.saturating_mul(4)) <= self.at && n.end <= self.at;
            if prefix {
                result.cursor = i + 1;
            }
        }
        result
    }
    pub(crate) fn transition(&self, onset: i64, hand: u8, state: u8) -> u8 {
        let eligible = (hand == 1 && self.mask & 2 != 0) || (hand == 2 && self.mask & 1 != 0);
        if eligible && state < 2 && self.loop_end.is_none_or(|end| onset < end) {
            if self.at >= onset.saturating_add(self.wide / 2) {
                return 3;
            }
            if self.practice && onset <= self.at.saturating_add(self.narrow) {
                return 1;
            }
        }
        state
    }
    pub(crate) fn waiting(at: i64) -> Self {
        Self {
            at,
            mask: 3,
            practice: true,
            loop_end: None,
            wide: 400_000,
            narrow: 30_000,
        }
    }
}

pub(crate) struct TransportWindow {
    pub at: i64,
    pub delta: i64,
    pub budget: i64,
    pub mask: u8,
    pub practice: bool,
    pub range: (i16, i16),
    pub loop_end: Option<i64>,
}
impl TransportWindow {
    pub(crate) fn cap(&self, notes: &[Note], cursor: usize) -> i64 {
        self.cap_records(
            notes
                .iter()
                .skip(cursor)
                .map(|n| (n.onset, n.pitch, n.hand, n.state)),
        )
    }
    pub(crate) fn cap_records(&self, notes: impl IntoIterator<Item = (i64, i16, u8, u8)>) -> i64 {
        let mut budget = self.budget;
        if !self.practice
            || self
                .loop_end
                .is_some_and(|end| end <= self.at.saturating_add(100))
        {
            return budget;
        }
        for (onset, pitch, hand, state) in notes {
            if onset > self.at.saturating_add(self.delta) {
                break;
            }
            if onset < self.at
                || state >= 2
                || !((hand == 1 && self.mask & 2 != 0) || (hand == 2 && self.mask & 1 != 0))
                || !(self.range.0..=self.range.1).contains(&pitch)
            {
                continue;
            }
            budget = budget.min(onset.saturating_sub(self.at).saturating_sub(100));
        }
        budget
    }
    pub(crate) fn wait_position(notes: &[Note], at: i64) -> i64 {
        let delta = notes
            .first()
            .map_or(0, |n| n.onset.saturating_sub(at).max(0));
        at.saturating_add(
            Self {
                at,
                delta,
                budget: delta,
                mask: 3,
                practice: true,
                range: (0, 127),
                loop_end: None,
            }
            .cap(notes, 0)
            .max(0),
        )
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Preference(pub bool);
impl Preference {
    pub fn path() -> std::path::PathBuf {
        crate::app_paths::state_file("melody-concurrent.tsv")
    }
    fn decode(s: &str) -> Option<Self> {
        match s {
            "OSCONCURRENT1\t0\n" => Some(Self(false)),
            "OSCONCURRENT1\t1\n" => Some(Self(true)),
            _ => None,
        }
    }
    pub fn load(path: &std::path::Path) -> Self {
        crate::persistence::load_value(path, 64, Self::decode)
    }
    pub(crate) fn read_valid(path: &std::path::Path) -> Option<Self> {
        crate::persistence::Snapshot::read(path, 64)
            .text()
            .and_then(Self::decode)
    }
    pub fn save(self, path: &std::path::Path) -> std::io::Result<()> {
        crate::persistence::update_value(
            path,
            64,
            Self::decode,
            |v| {
                *v = self;
                Ok(())
            },
            |v| Ok(format!("OSCONCURRENT1\t{}\n", u8::from(v.0))),
        )
        .map(|_| ())
    }
}
/// Strict melody is enabled for new profiles. Existing settings remain separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StrictPreference(pub bool);
impl Default for StrictPreference {
    fn default() -> Self {
        Self(true)
    }
}
impl StrictPreference {
    fn path() -> std::path::PathBuf {
        crate::app_paths::state_file("melody-strict.tsv")
    }
    fn decode(s: &str) -> Option<Self> {
        match s {
            "OSSTRICT1\t0\n" => Some(Self(false)),
            "OSSTRICT1\t1\n" => Some(Self(true)),
            _ => None,
        }
    }
    pub(crate) fn load() -> Self {
        crate::persistence::load_value(&Self::path(), 64, Self::decode)
    }
    pub(crate) fn read_valid() -> Option<Self> {
        crate::persistence::Snapshot::read(&Self::path(), 64)
            .text()
            .and_then(Self::decode)
    }
    pub(crate) fn save(self) -> std::io::Result<()> {
        crate::persistence::update_value(
            &Self::path(),
            64,
            Self::decode,
            |v| {
                *v = self;
                Ok(())
            },
            |v| Ok(format!("OSSTRICT1\t{}\n", u8::from(v.0))),
        )
        .map(|_| ())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_preference_defaults_and_decodes() {
        assert!(StrictPreference::default().0);
        assert_eq!(
            StrictPreference::decode("OSSTRICT1\t0\n"),
            Some(StrictPreference(false))
        );
        assert_eq!(
            StrictPreference::decode("OSSTRICT1\t1\n"),
            Some(StrictPreference(true))
        );
        assert!(StrictPreference::decode("OSSTRICT1\t2\n").is_none());
    }
}
