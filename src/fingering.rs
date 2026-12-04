// SPDX-License-Identifier: AGPL-3.0-only
//! Editable fingering associated with individual MIDI note events, not pitch classes.
use crate::midi::{Note, Song};
use crate::persistence::{Snapshot, encode_hex};
use std::collections::{BTreeMap, HashSet};
#[cfg(test)]
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const HEADER_V1: &str = "OFINGER1";
const HEADER_V2: &str = "OFINGER2";
const MAX_BYTES: u64 = 2_000_000;
const MAX_ASSIGNMENTS: usize = 30_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NoteId {
    pub track: u16,
    pub channel: u8,
    pub pitch: u8,
    pub start_ms: i64,
    pub end_ms: i64,
    /// Disambiguates repeated/overlapping note events with identical visible
    /// fields. SMF source order is stable within a parsed track.
    pub source_order: Option<u64>,
}
impl NoteId {
    pub fn from_note(note: &Note) -> Self {
        Self {
            track: note.track,
            channel: note.channel,
            pitch: note.pitch,
            start_ms: (note.start * 1000.).round() as i64,
            end_ms: (note.end * 1000.).round() as i64,
            source_order: note.source_order.map(|(onset, _)| onset),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Finger {
    pub hand: u8,   // 0 left, 1 right
    pub number: u8, // 1 thumb, 5 little finger
}
impl Finger {
    fn valid(self) -> bool {
        self.hand < 2 && (1..=5).contains(&self.number)
    }
    pub fn label(self) -> String {
        format!("{}{}", if self.hand == 0 { "G" } else { "D" }, self.number)
    }
}
pub fn format_sequence(sequence: &[Finger]) -> String {
    sequence
        .iter()
        .map(|finger| finger.label())
        .collect::<Vec<_>>()
        .join("→")
}
pub struct Assignments {
    source: String,
    path: PathBuf,
    snapshot: Snapshot,
    known: HashSet<NoteId>,
    values: BTreeMap<NoteId, Vec<Finger>>,
}
fn hashed(source: &str) -> String {
    let mut h = 0xcbf29ce484222325_u64;
    for b in source.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}
fn encode_finger(finger: Finger) -> Option<char> {
    match (finger.hand, finger.number) {
        (0, 1..=5) => Some(char::from(b'0' + finger.number)),
        (1, 1..=4) => Some(char::from(b'5' + finger.number)),
        (1, 5) => Some('0'),
        _ => None,
    }
}
fn decode_finger(code: u8) -> Option<Finger> {
    match code {
        b'1'..=b'5' => Some(Finger {
            hand: 0,
            number: code - b'0',
        }),
        b'6'..=b'9' => Some(Finger {
            hand: 1,
            number: code - b'5',
        }),
        b'0' => Some(Finger { hand: 1, number: 5 }),
        _ => None,
    }
}
fn encode_sequence(sequence: &[Finger]) -> String {
    sequence
        .iter()
        .filter_map(|finger| encode_finger(*finger))
        .collect()
}
fn decode_sequence(encoded: &str) -> Vec<Finger> {
    encoded.bytes().filter_map(decode_finger).collect()
}

/// Apply the public Metadata Editor grammar to note events in each SMF track.
/// The grammar and digit assignments are documented by Synthesia-LLC's
/// metadata-editor project. Only supported measure and note mappings are used.
fn parse_metadata_hints(
    song: &Song,
    hints: &str,
    measure_starts: &[f64],
) -> BTreeMap<NoteId, Vec<Finger>> {
    let mut measures = vec![0.];
    for &at in measure_starts {
        if at.is_finite() && at >= 0. && at > *measures.last().unwrap() {
            measures.push(at);
        }
    }
    let mut by_track = BTreeMap::<u16, Vec<(NoteId, usize, usize)>>::new();
    for (sequence, note) in song.notes.iter().enumerate() {
        let measure = measures
            .partition_point(|&start| start <= note.start)
            .max(1);
        by_track
            .entry(note.track)
            .or_default()
            .push((NoteId::from_note(note), measure, sequence));
    }
    for notes in by_track.values_mut() {
        notes.sort_by(|left, right| {
            let left_order = left.0.source_order;
            let right_order = right.0.source_order;
            match (left_order, right_order) {
                (Some(a), Some(b)) => a.cmp(&b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => song.notes[left.2]
                    .start
                    .total_cmp(&song.notes[right.2].start)
                    .then_with(|| left.2.cmp(&right.2)),
            }
        });
    }

    let mut output = BTreeMap::<NoteId, Vec<Finger>>::new();
    if hints.len() > 64 * 1024 {
        return output;
    }
    let bytes = hints.as_bytes();
    let mut cursor = HintCursor::default();
    let mut index = 0;
    while index < bytes.len() {
        let marker = bytes[index];
        if matches!(marker, b't' | b'm') {
            let mut end = index + 1;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end > index + 1 && bytes.get(end) == Some(&b':') {
                if let Ok(value) = std::str::from_utf8(&bytes[index + 1..end])
                    .unwrap_or_default()
                    .parse::<i32>()
                {
                    if marker == b't' {
                        cursor.track(value);
                    } else {
                        cursor.measure(value, |track, measure| {
                            let Ok(track) = u16::try_from(track) else {
                                return -1;
                            };
                            if track >= song.tracks {
                                return -1;
                            }
                            if measure >= measures.len() {
                                return 0;
                            }
                            by_track.get(&track).map_or(0, |notes| {
                                notes.partition_point(|(_, m, _)| *m <= measure) as i32
                            })
                        });
                    }
                }
                index = end + 1;
                continue;
            }
        }
        if let Some((track, ordinal, finger, substitution)) = cursor.token(marker)
            && let (Ok(track), Ok(ordinal)) = (u16::try_from(track), usize::try_from(ordinal))
            && let Some((id, _, _)) = by_track.get(&track).and_then(|notes| notes.get(ordinal))
        {
            let entry = output.entry(*id).or_default();
            if !substitution {
                entry.clear();
            }
            entry.push(finger);
        }
        index += 1;
    }
    output
}

#[derive(Default)]
struct HintCursor {
    track: i32,
    ordinal: i32,
    previous_digit: bool,
    substitution: bool,
}
impl HintCursor {
    fn track(&mut self, track: i32) {
        *self = Self {
            track,
            ..Self::default()
        };
    }
    fn measure(&mut self, measure: i32, lookup: impl FnOnce(i32, usize) -> i32) {
        self.ordinal = lookup(self.track, (measure.max(1) - 1) as usize);
        self.previous_digit = false;
        self.substitution = false;
    }
    fn token(&mut self, marker: u8) -> Option<(i32, i32, Finger, bool)> {
        match marker {
            b'-' => {
                if self.ordinal >= 0 {
                    self.ordinal = self.ordinal.wrapping_add(1);
                }
                self.previous_digit = false;
                self.substitution = false;
                None
            }
            b's' => {
                if self.previous_digit {
                    self.ordinal = self.ordinal.saturating_sub(1).max(0);
                    self.previous_digit = false;
                    self.substitution = true;
                }
                None
            }
            _ => {
                let finger = decode_finger(marker)?;
                if self.ordinal == -1 {
                    return None;
                }
                let row = (self.track, self.ordinal, finger, self.substitution);
                self.ordinal = self.ordinal.wrapping_add(1);
                self.previous_digit = true;
                self.substitution = false;
                Some(row)
            }
        }
    }
}

impl Assignments {
    pub fn default_dir() -> PathBuf {
        crate::app_paths::state_file("fingering")
    }
    #[cfg(test)]
    pub fn load(source: &str, song: &Song, dir: &Path) -> Self {
        Self::load_with_hints(source, song, dir, "", &[0.])
    }

    /// Load public Synthesia FingerHints as defaults, then overlay this
    /// application's persisted edits. `measure_starts` is zero-based in time;
    /// the markup itself numbers measures from one.
    pub fn load_with_hints(
        source: &str,
        song: &Song,
        dir: &Path,
        hints: &str,
        measure_starts: &[f64],
    ) -> Self {
        let path = dir.join(format!("{}.tsv", hashed(source)));
        let snapshot = Snapshot::load(
            &path,
            MAX_BYTES,
            &[HEADER_V1, HEADER_V2],
            Some(&encode_hex(source)),
        );
        let mut result = Self {
            source: source.into(),
            path,
            snapshot,
            known: song.notes.iter().map(NoteId::from_note).collect(),
            values: parse_metadata_hints(song, hints, measure_starts),
        };
        if source.len() > 8192 {
            return result;
        }
        let Some(data) = result.snapshot.text() else {
            return result;
        };
        let mut lines = data.lines();
        let Some(header) = lines.next() else {
            return result;
        };
        let snapshot = header == HEADER_V2;
        if (!snapshot && header != HEADER_V1) || lines.next() != Some(encode_hex(source).as_str()) {
            return result;
        }
        // OFINGER2 stores a complete effective snapshot, including imported
        // hints. Absence from that snapshot means the user removed the hint.
        if snapshot {
            result.values.clear();
        }
        for line in lines.take(MAX_ASSIGNMENTS) {
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() != 7 {
                continue;
            }
            let (Ok(track), Ok(channel), Ok(pitch), Ok(start_ms), Ok(end_ms)) = (
                fields[0].parse(),
                fields[1].parse(),
                fields[2].parse(),
                fields[3].parse(),
                fields[4].parse(),
            ) else {
                continue;
            };
            let id = if snapshot {
                let source_order = if fields[5] == "-" {
                    None
                } else {
                    match fields[5].parse() {
                        Ok(order) => Some(order),
                        Err(_) => continue,
                    }
                };
                NoteId {
                    track,
                    channel,
                    pitch,
                    start_ms,
                    end_ms,
                    source_order,
                }
            } else {
                // Migrate OFINGER1 rows. Old files did not distinguish exact
                // duplicate note events; accept only a unique matching note.
                let candidates = result
                    .known
                    .iter()
                    .filter(|id| {
                        id.track == track
                            && id.channel == channel
                            && id.pitch == pitch
                            && id.start_ms == start_ms
                            && id.end_ms == end_ms
                    })
                    .copied()
                    .collect::<Vec<_>>();
                if candidates.len() != 1 {
                    continue;
                }
                candidates[0]
            };
            if !result.known.contains(&id) {
                continue;
            }
            let sequence = if snapshot {
                decode_sequence(fields[6])
            } else {
                match (fields[5].parse::<u8>(), fields[6].parse::<u8>()) {
                    (Ok(hand), Ok(number)) => {
                        let finger = Finger { hand, number };
                        finger.valid().then_some(vec![finger]).unwrap_or_default()
                    }
                    _ => Vec::new(),
                }
            };
            if !sequence.is_empty() {
                result.values.insert(id, sequence);
            }
        }
        result
    }
    #[cfg(test)]
    pub fn get(&self, note: &Note) -> Option<Finger> {
        self.values.get(&NoteId::from_note(note))?.first().copied()
    }
    pub fn get_all(&self, note: &Note) -> Option<&[Finger]> {
        self.values.get(&NoteId::from_note(note)).map(Vec::as_slice)
    }
    pub fn contains_id(&self, id: NoteId, finger: Finger) -> bool {
        self.values
            .get(&id)
            .is_some_and(|sequence| sequence.contains(&finger))
    }
    pub fn count(&self) -> usize {
        self.values.len()
    }
    pub(crate) fn sequence(&self, note: NoteId) -> &[Finger] {
        self.values.get(&note).map_or(&[], Vec::as_slice)
    }
    pub(crate) fn edit_slot(
        &mut self,
        note: NoteId,
        slot: usize,
        finger: Option<Finger>,
    ) -> io::Result<()> {
        let mut sequence = self.sequence(note).to_vec();
        match finger {
            Some(f) if slot < sequence.len() => sequence[slot] = f,
            Some(f) if slot == sequence.len() && sequence.len() < 64 => sequence.push(f),
            None if slot < sequence.len() => {
                sequence.remove(slot);
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid fingering slot",
                ));
            }
        }
        self.assign_sequence(note, sequence)
    }
    pub fn assign(&mut self, note: NoteId, finger: Option<Finger>) -> io::Result<()> {
        self.assign_sequence(note, finger.into_iter().collect())
    }
    fn assign_sequence(&mut self, note: NoteId, sequence: Vec<Finger>) -> io::Result<()> {
        if !self.known.contains(&note) || sequence.iter().any(|f| !f.valid()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid fingering",
            ));
        }
        let old = self.values.get(&note).cloned();
        if sequence.is_empty() {
            self.values.remove(&note);
        } else if old.is_some() || self.values.len() < MAX_ASSIGNMENTS {
            self.values.insert(note, sequence);
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "fingering limit",
            ));
        }
        if let Err(err) = self.save() {
            match old {
                Some(f) => {
                    self.values.insert(note, f);
                }
                None => {
                    self.values.remove(&note);
                }
            }
            return Err(err);
        }
        Ok(())
    }
    fn save(&mut self) -> io::Result<()> {
        if self.source.len() > 8192 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "source too long",
            ));
        }
        if self.values.len() > MAX_ASSIGNMENTS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "too many fingering records",
            ));
        }
        self.snapshot.replace(&self.path, MAX_BYTES, |file| {
            writeln!(file, "{HEADER_V2}")?;
            writeln!(file, "{}", encode_hex(&self.source))?;
            for (id, finger) in &self.values {
                writeln!(
                    file,
                    "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    id.track,
                    id.channel,
                    id.pitch,
                    id.start_ms,
                    id.end_ms,
                    id.source_order
                        .map_or_else(|| "-".to_owned(), |order| order.to_string()),
                    encode_sequence(finger)
                )?;
            }
            Ok(())
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn song() -> Song {
        Song {
            name: "fingers".into(),
            metadata: Vec::new(),
            notes: vec![
                Note {
                    source_order: None,
                    track: 0,
                    channel: 0,
                    pitch: 60,
                    velocity: 90,
                    start: 0.,
                    end: 1.,
                },
                Note {
                    source_order: None,
                    track: 0,
                    channel: 0,
                    pitch: 60,
                    velocity: 90,
                    start: 2.,
                    end: 3.,
                },
                Note {
                    source_order: None,
                    track: 1,
                    channel: 1,
                    pitch: 60,
                    velocity: 90,
                    start: 0.,
                    end: 1.,
                },
            ],
            commands: vec![],
            duration: 3.,
            ppq: 480,
            tracks: 2,
        }
    }
    #[test]
    fn audit_regression_fingering_conflict() {
        let dir = std::env::temp_dir().join(format!("osynth-audit-fingers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let score = song();
        let mut a = Assignments::load("song", &score, &dir);
        let mut b = Assignments::load("song", &score, &dir);
        let finger = Finger { hand: 0, number: 1 };
        a.assign(NoteId::from_note(&score.notes[0]), Some(finger))
            .unwrap();
        assert!(
            b.assign(NoteId::from_note(&score.notes[1]), Some(finger))
                .is_err()
        );
        assert_eq!(b.count(), 0);
        assert_eq!(
            Assignments::load("song", &score, &dir).get(&score.notes[0]),
            Some(finger)
        );
        let original = fs::read(&a.path).unwrap();
        let mut b = Assignments::load("song", &score, &dir);
        fs::write(&a.path, b"OFINGER2\nwrong\n").unwrap();
        assert!(b.assign(NoteId::from_note(&score.notes[0]), None).is_err());
        assert_eq!(b.get(&score.notes[0]), Some(finger));
        assert_ne!(fs::read(&a.path).unwrap(), original);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn separate_hands_simultaneous_tracks_and_repeated_notes() {
        let dir = std::env::temp_dir().join(format!("osynth-fingers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let song = song();
        let mut a = Assignments::load("midi/♫.mid", &song, &dir);
        let left = Finger { hand: 0, number: 5 };
        let right = Finger { hand: 1, number: 1 };
        a.assign(NoteId::from_note(&song.notes[0]), Some(left))
            .unwrap();
        a.assign(NoteId::from_note(&song.notes[1]), Some(right))
            .unwrap();
        a.assign(NoteId::from_note(&song.notes[2]), Some(right))
            .unwrap();
        let mut b = Assignments::load("midi/♫.mid", &song, &dir);
        assert_eq!(b.get(&song.notes[0]), Some(left));
        assert_eq!(b.get(&song.notes[1]), Some(right));
        assert_eq!(b.get(&song.notes[2]), Some(right));
        assert_eq!(Assignments::load("other.mid", &song, &dir).count(), 0);
        assert!(
            b.assign(
                NoteId::from_note(&song.notes[1]),
                Some(Finger { hand: 2, number: 5 })
            )
            .is_err()
        );
        b.assign(NoteId::from_note(&song.notes[0]), None).unwrap();
        assert_eq!(
            Assignments::load("midi/♫.mid", &song, &dir).get(&song.notes[0]),
            None
        );
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn obsolete_note_ids_are_ignored() {
        let dir =
            std::env::temp_dir().join(format!("osynth-fingers-filter-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let original = song();
        let mut a = Assignments::load("path", &original, &dir);
        let id = NoteId::from_note(&original.notes[0]);
        a.assign(id, Some(Finger { hand: 0, number: 1 })).unwrap();
        let mut altered = song();
        altered.notes.remove(0);
        assert_eq!(Assignments::load("path", &altered, &dir).count(), 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn metadata_markup_addresses_tracks_measures_skips_and_substitutions() {
        let mut score = song();
        score.notes[0].source_order = Some((10, None));
        score.notes[1].source_order = Some((20, None));
        score.notes.swap(0, 1);
        score.notes.push(Note {
            source_order: Some((30, None)),
            track: 0,
            channel: 0,
            pitch: 72,
            velocity: 90,
            start: 4.1,
            end: 4.5,
        });
        // Track order in the vector is deliberately different from the SMF
        // event order; the public markup follows source event order.
        let mut hints = parse_metadata_hints(&score, "1s2s3- m3:0 t1:5", &[0., 2., 4.]);
        let first = NoteId::from_note(&score.notes[1]);
        let skipped = NoteId::from_note(&score.notes[0]);
        let third_measure = NoteId::from_note(&score.notes[3]);
        let other_track = NoteId::from_note(&score.notes[2]);
        assert_eq!(
            hints.remove(&first),
            Some(vec![
                Finger { hand: 0, number: 1 },
                Finger { hand: 0, number: 2 },
                Finger { hand: 0, number: 3 },
            ])
        );
        assert!(!hints.contains_key(&skipped));
        assert_eq!(
            hints.remove(&third_measure),
            Some(vec![Finger { hand: 1, number: 5 }])
        );
        assert_eq!(
            hints.remove(&other_track),
            Some(vec![Finger { hand: 0, number: 5 }])
        );
    }

    #[test]
    fn identical_notes_are_disambiguated_and_snapshot_removal_persists() {
        let dir =
            std::env::temp_dir().join(format!("osynth-fingers-duplicate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut score = song();
        score.notes.truncate(2);
        score.notes[1].start = 0.;
        score.notes[1].end = 1.;
        score.notes[0].source_order = Some((12, None));
        score.notes[1].source_order = Some((13, None));
        assert_ne!(
            NoteId::from_note(&score.notes[0]),
            NoteId::from_note(&score.notes[1])
        );
        let mut assignments = Assignments::load_with_hints("same.mid", &score, &dir, "1", &[0.]);
        assert_eq!(assignments.count(), 1);
        let second = NoteId::from_note(&score.notes[1]);
        assignments
            .assign(second, Some(Finger { hand: 1, number: 2 }))
            .unwrap();
        assignments
            .assign(NoteId::from_note(&score.notes[0]), None)
            .unwrap();
        let restored = Assignments::load_with_hints("same.mid", &score, &dir, "1", &[0.]);
        assert_eq!(restored.get(&score.notes[0]), None);
        assert_eq!(
            restored.get(&score.notes[1]),
            Some(Finger { hand: 1, number: 2 })
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn old_store_rows_migrate_only_when_note_identity_is_unambiguous() {
        let dir = std::env::temp_dir().join(format!("osynth-fingers-v1-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let score = song();
        let id = NoteId::from_note(&score.notes[0]);
        let path = dir.join(format!("{}.tsv", hashed("legacy.mid")));
        fs::write(
            &path,
            format!(
                "{HEADER_V1}\n{}\n{}\t{}\t{}\t{}\t{}\t0\t4\n",
                encode_hex("legacy.mid"),
                id.track,
                id.channel,
                id.pitch,
                id.start_ms,
                id.end_ms
            ),
        )
        .unwrap();
        let assignments = Assignments::load("legacy.mid", &score, &dir);
        assert_eq!(
            assignments.get(&score.notes[0]),
            Some(Finger { hand: 0, number: 4 })
        );
        assert!(fs::read_to_string(path).unwrap().starts_with(HEADER_V1));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn substitutions_edit_independent_slots_and_rollback_on_conflict() {
        let dir =
            std::env::temp_dir().join(format!("osyn-substitution-slots-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let score = song();
        let note = NoteId::from_note(&score.notes[0]);
        let f = |hand, number| Finger { hand, number };
        let mut a = Assignments::load_with_hints("slots", &score, &dir, "1s2s0", &[0.]);
        assert_eq!(a.sequence(note), &[f(0, 1), f(0, 2), f(1, 5)]);
        a.edit_slot(note, 1, Some(f(1, 3))).unwrap();
        assert_eq!(a.sequence(note), &[f(0, 1), f(1, 3), f(1, 5)]);
        a.edit_slot(note, 3, Some(f(0, 4))).unwrap();
        a.edit_slot(note, 1, None).unwrap();
        assert_eq!(a.sequence(note), &[f(0, 1), f(1, 5), f(0, 4)]);
        assert!(a.edit_slot(note, 5, Some(f(0, 1))).is_err());
        assert!(a.edit_slot(note, 0, Some(f(2, 1))).is_err());
        let mut b = Assignments::load("slots", &score, &dir);
        assert_eq!(b.sequence(note), a.sequence(note));
        a.edit_slot(note, 0, None).unwrap();
        assert!(b.edit_slot(note, 0, Some(f(0, 5))).is_err());
        assert_eq!(b.sequence(note), &[f(0, 1), f(1, 5), f(0, 4)]);
        assert_eq!(
            Assignments::load("slots", &score, &dir).sequence(note),
            &[f(1, 5), f(0, 4)]
        );
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn substitution_labels_keep_finger_sequence_order() {
        assert_eq!(
            format_sequence(&[Finger { hand: 0, number: 1 }, Finger { hand: 1, number: 5 },]),
            "G1→D5"
        );
        assert_eq!(
            decode_sequence("120"),
            vec![
                Finger { hand: 0, number: 1 },
                Finger { hand: 0, number: 2 },
                Finger { hand: 1, number: 5 },
            ]
        );
    }
}
