// SPDX-License-Identifier: AGPL-3.0-only
//! Validated Standard MIDI File (SMF 0, 1 and 2) parser and tempo map.
//! No C/C++ code is used by the application for MIDI processing.
mod notation_metadata;
#[cfg(test)]
use notation_metadata::NOTATION_KEY_META_PREFIX;
#[cfg(test)]
use notation_metadata::NOTATION_KEY_META_V2_PREFIX;
#[cfg(test)]
use notation_metadata::NOTATION_KEY_META_V3_PREFIX;
#[cfg(test)]
use notation_metadata::NOTATION_KEY_META_V4_PREFIX;
#[cfg(test)]
use notation_metadata::NOTATION_LANE_META_PREFIX;
#[cfg(test)]
use notation_metadata::NOTATION_LANE_META_V4_PREFIX;
#[cfg(test)]
use notation_metadata::NOTATION_LANE_META_V5_PREFIX;
use notation_metadata::decode_notation_key_meta;
use notation_metadata::decode_notation_lane_meta;
pub(crate) use notation_metadata::notation_key_meta_payload;
pub(crate) use notation_metadata::notation_lane_meta_payload;
mod musical_grid;
pub use musical_grid::Beat;
pub use musical_grid::Measure;
pub use musical_grid::beat_grid;
pub use musical_grid::measure_grid;
pub use musical_grid::measure_step_target;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::io;
use std::path::Path;
#[path = "native_pairing.rs"]
mod native_pairing;

/// Local history scope for an exercise covering every selected track.
/// Valid SMF tracks are bounded far below this reserved value.
pub(crate) const ALL_TRACKS: u16 = u16::MAX;
pub(crate) fn track_label(track: u16) -> String {
    if track == ALL_TRACKS {
        "Toutes".into()
    } else {
        (u32::from(track) + 1).to_string()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub pitch: u8,
    pub velocity: u8,
    pub channel: u8,
    pub track: u16,
    pub start: f64,
    pub end: f64,
    /// Original SMF NoteOn order and optional NoteOff order. None for synthesized notes.
    pub source_order: Option<(u64, Option<u64>)>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Program {
        channel: u8,
        program: u8,
    },
    Controller {
        channel: u8,
        controller: u8,
        value: u8,
    },
    PitchBend {
        channel: u8,
        value: i16,
    },
    /// Polyphonic key pressure (MIDI status A0).
    KeyPressure {
        channel: u8,
        key: u8,
        value: u8,
    },
    /// Channel pressure (MIDI status D0).
    ChannelPressure {
        channel: u8,
        value: u8,
    },
    /// Raw SMF SysEx payload. `status` preserves whether the file used F0
    /// (start) or F7 (escape/continuation); `data` excludes that status byte.
    SystemExclusive {
        status: u8,
        data: Vec<u8>,
    },
}
#[derive(Debug, Clone, PartialEq)]
pub struct TimedCommand {
    pub at: f64,
    pub track: u16,
    pub command: Command,
    /// Stable order of this event in the parsed SMF; None for generated commands.
    pub source_order: Option<u64>,
}
#[derive(Debug, Clone)]
pub struct Song {
    pub name: String,
    /// Standard SMF text metadata, kept per track (track 0 for format 0).
    pub metadata: Vec<TrackMetadata>,
    pub notes: Vec<Note>,
    pub commands: Vec<TimedCommand>,
    pub duration: f64,
    /// SMF division (zero for SMPTE), retained for measure grids and tools but not shown on the
    /// playback screen.
    pub ppq: u16,
    /// Track count retained for tools and tests, not the playback screen.
    pub tracks: u16,
}

/// Musical-time data retained from an SMF for notation and measure layout.
/// These ticks are distinct from `Note.start/end`, which are playback seconds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NotationLane {
    /// Source part ordinal; several parts may be serialized into one SMF lane.
    pub part_id: u32,
    /// Stable, part-local index assigned to the MusicXML `<voice>` value.
    pub voice_id: u32,
    /// MusicXML staff number, where 1 is the first staff in the part.
    pub staff: u32,
    /// Declared MusicXML staff count, bounded to eight when imported.
    pub staff_count: u32,
    /// MusicXML clef active at this note's onset, when explicitly declared.
    pub clef: Option<NotationClef>,
    /// Traditional MusicXML key signature active on this staff at the onset.
    pub key_signature: Option<NotationKeySignature>,
    /// Written MusicXML pitch for this attack, when available.
    pub pitch_spelling: Option<NotationPitchSpelling>,
}

/// Written pitch spelling retained independently of the sounding MIDI pitch.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NotationPitchSpelling {
    /// MusicXML step C,D,E,F,G,A,B encoded as 0 through 6.
    pub step: u8,
    pub alter: i32,
    /// MusicXML octave, where 4 contains middle C.
    pub octave: u8,
    /// Explicit MusicXML note accidental, kept separate from sounding pitch.
    pub accidental: Option<String>,
    /// Optional MusicXML SMuFL accidental glyph name.
    pub accidental_smufl: Option<String>,
}

/// Clef metadata needed to map a MusicXML pitch onto a staff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NotationClef {
    /// G=1, F=2, C=3, percussion=4, TAB=5, none=6.
    pub sign: u8,
    /// MusicXML line number, counted from the bottom of the staff.
    pub line: u8,
    /// MusicXML octave displacement for octave clefs.
    pub octave_change: i8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NotationKeySignature {
    pub sharps_flats: i8,
    pub minor: bool,
}

/// Ordered MusicXML key-signature item retained for notation-specific forms.
/// `step` uses MusicXML order C,D,E,F,G,A,B and `alter` preserves its decimal
/// semitone alteration; `octave` is a display-only MusicXML octave.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NotationKeyElement {
    pub step: u8,
    pub alter: String,
    pub octave: Option<i8>,
    pub accidental: Option<String>,
    pub smufl: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct NotationKeyShape {
    pub elements: Vec<NotationKeyElement>,
    pub cancelled_elements: Vec<NotationKeyElement>,
}

pub(crate) fn valid_key_alter_decimal(value: &str) -> bool {
    if value.is_empty() || value.len() > u8::MAX as usize {
        return false;
    }
    let unsigned = value.strip_prefix(['+', '-']).unwrap_or(value);
    let mut decimal_points = 0;
    let mut digits = 0;
    for byte in unsigned.bytes() {
        match byte {
            b'0'..=b'9' => digits += 1,
            b'.' => decimal_points += 1,
            _ => return false,
        }
    }
    decimal_points <= 1 && digits > 0 && value.parse::<f64>().is_ok_and(f64::is_finite)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotationCancelLocation {
    Left,
    Right,
    BeforeBarline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotationKeySignaturePoint {
    pub tick: u64,
    pub part_id: u32,
    /// Zero applies to every staff in the part.
    pub staff: u32,
    /// `None` explicitly clears/resets a prior traditional key signature.
    pub key_signature: Option<NotationKeySignature>,
    /// Ordered MusicXML key items, including octave-specific display data.
    pub key_shape: Option<NotationKeyShape>,
    /// Old key signature explicitly cancelled by a MusicXML `<cancel>`.
    pub cancel_fifths: Option<i8>,
    pub cancel_location: NotationCancelLocation,
    pub source_order: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScoreNoteTiming {
    pub pitch: u8,
    pub channel: u8,
    pub track: u16,
    pub start_tick: u64,
    pub end_tick: u64,
    pub source_order: (u64, Option<u64>),
    /// Present only when the source carries explicit notation lane metadata.
    pub notation_lane: Option<NotationLane>,
}

/// A score-wide interval in which no note on any parsed track is sounding.
/// These gaps can be shown as rests without assigning them to a MIDI voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScoreRestTiming {
    pub start_tick: u64,
    pub end_tick: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TempoPoint {
    pub tick: u64,
    pub microseconds_per_quarter: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeterPoint {
    pub tick: u64,
    pub numerator: u8,
    pub denominator: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeySignaturePoint {
    pub tick: u64,
    pub track: u16,
    pub sharps_flats: i8,
    pub minor: bool,
    pub source_order: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScoreTiming {
    pub ppq: u16,
    pub notes: Vec<ScoreNoteTiming>,
    /// Prefix maximum end tick, aligned with `notes` for efficient measure queries.
    pub(crate) note_prefix_max_end: Vec<u64>,
    pub rests: Vec<ScoreRestTiming>,
    pub tempos: Vec<TempoPoint>,
    pub meters: Vec<MeterPoint>,
    pub key_signatures: Vec<KeySignaturePoint>,
    /// MusicXML key changes, including staff-scoped changes not representable
    /// by the standard SMF key-signature meta event.
    pub notation_key_signatures: Vec<NotationKeySignaturePoint>,
}

fn global_silence_ranges(notes: &[ScoreNoteTiming]) -> Vec<ScoreRestTiming> {
    let mut intervals = notes
        .iter()
        .filter(|note| note.end_tick > note.start_tick)
        .map(|note| (note.start_tick, note.end_tick))
        .collect::<Vec<_>>();
    intervals.sort_unstable();
    let mut rests = Vec::new();
    let mut sounding_end = None;
    for (start, end) in intervals {
        if let Some(previous_end) = sounding_end {
            if start > previous_end {
                rests.push(ScoreRestTiming {
                    start_tick: previous_end,
                    end_tick: start,
                });
            }
            sounding_end = Some(previous_end.max(end));
        } else {
            sounding_end = Some(end);
        }
    }
    rests
}

impl ScoreTiming {
    /// Rebuild the derived indexes after a render-only projection of the score.
    pub(crate) fn rebuild_note_indexes(&mut self) {
        let mut latest_end = 0;
        self.note_prefix_max_end = self
            .notes
            .iter()
            .map(|note| {
                latest_end = latest_end.max(note.end_tick);
                latest_end
            })
            .collect();
        self.rests = global_silence_ranges(&self.notes);
    }
    /// The latest explicit MusicXML signature for a staff, including an
    /// explicit clear. `None` means there was no scoped MusicXML event.
    pub fn notation_key_signature_at(
        &self,
        part_id: u32,
        staff: u32,
        tick: u64,
    ) -> Option<Option<NotationKeySignature>> {
        self.notation_key_signatures
            .iter()
            .filter(|point| {
                point.tick <= tick
                    && point.part_id == part_id
                    && (point.staff == 0 || point.staff == staff)
            })
            .max_by_key(|point| (point.tick, point.source_order))
            .map(|point| point.key_signature)
    }

    /// Return the ordered MusicXML key items active on a notation staff.
    pub fn notation_key_shape_at(
        &self,
        part_id: u32,
        staff: u32,
        tick: u64,
    ) -> Option<NotationKeyShape> {
        self.notation_key_signatures
            .iter()
            .filter(|point| {
                point.tick <= tick
                    && point.part_id == part_id
                    && (point.staff == 0 || point.staff == staff)
            })
            .max_by_key(|point| (point.tick, point.source_order))
            .and_then(|point| point.key_shape.clone())
    }

    /// Return the smallest contiguous candidate range containing notes that
    /// may overlap `[start_tick, end_tick)`. Notes are sorted by onset; the
    /// prefix maximum lets this skip the inactive prefix without missing a
    /// long note that began several measures earlier.
    pub(crate) fn note_indices_overlapping(
        &self,
        start_tick: f64,
        end_tick: f64,
    ) -> std::ops::Range<usize> {
        let first = self
            .note_prefix_max_end
            .partition_point(|end| *end as f64 <= start_tick.max(0.0));
        let end = self
            .notes
            .partition_point(|note| (note.start_tick as f64) < end_tick);
        first.min(end)..end
    }
}

/// Indexed score tempo conversion. SMF tempo points are sorted, nonzero
/// and tick values are exactly representable (parser event budget).
/// Accumulate at tempo boundaries, not at every audio event, to preserve
/// the existing ScoreTiming conversion and its rounding at boundaries.
pub struct TempoTimeline {
    ppq: u16,
    anchors: Vec<(u64, f64, u32)>,
}
impl TempoTimeline {
    pub fn new(score: &ScoreTiming) -> Self {
        let mut anchors = vec![(0_u64, 0., 500_000_u32)];
        for point in &score.tempos {
            let (tick, elapsed, tempo) = *anchors.last().expect("initial anchor");
            let at = elapsed
                + (point.tick - tick) as f64 * f64::from(tempo)
                    / (f64::from(score.ppq.max(1)) * 1_000_000.);
            if tick == point.tick {
                *anchors.last_mut().expect("initial anchor") =
                    (tick, elapsed, point.microseconds_per_quarter);
            } else {
                anchors.push((point.tick, at, point.microseconds_per_quarter));
            }
        }
        Self {
            ppq: score.ppq,
            anchors,
        }
    }

    pub fn tick_at_seconds(&self, seconds: f64) -> f64 {
        if !seconds.is_finite() || seconds <= 0. || self.ppq == 0 {
            return 0.;
        }
        let i = self
            .anchors
            .partition_point(|&(_, at, _)| at <= seconds)
            .saturating_sub(1);
        let (tick, at, tempo) = self.anchors[i];
        tick as f64 + (seconds - at) * f64::from(self.ppq) * 1_000_000. / f64::from(tempo)
    }
    pub fn seconds_at_tick(&self, tick: f64) -> f64 {
        if !tick.is_finite() || tick <= 0. || self.ppq == 0 {
            return 0.;
        }
        let i = self
            .anchors
            .partition_point(|&(start, _, _)| start as f64 <= tick)
            .saturating_sub(1);
        let (start, at, tempo) = self.anchors[i];
        at + (tick - start as f64) * f64::from(tempo) / (f64::from(self.ppq) * 1_000_000.)
    }
}

impl ScoreTiming {
    /// Convert playback seconds to the file's musical tick position, applying
    /// each tempo change from its own tick onward.
    pub fn tick_at_seconds(&self, seconds: f64) -> f64 {
        if !seconds.is_finite() || seconds <= 0.0 || self.ppq == 0 {
            return 0.0;
        }
        let mut elapsed = 0.0;
        let mut previous_tick = 0u64;
        let mut tempo = 500_000u32;
        for point in &self.tempos {
            if point.tick == 0 {
                tempo = point.microseconds_per_quarter;
                continue;
            }
            let segment = (point.tick - previous_tick) as f64 * f64::from(tempo)
                / (f64::from(self.ppq) * 1_000_000.0);
            if seconds < elapsed + segment {
                return previous_tick as f64
                    + (seconds - elapsed) * f64::from(self.ppq) * 1_000_000.0 / f64::from(tempo);
            }
            elapsed += segment;
            previous_tick = point.tick;
            tempo = point.microseconds_per_quarter;
        }
        previous_tick as f64
            + (seconds - elapsed) * f64::from(self.ppq) * 1_000_000.0 / f64::from(tempo)
    }

    /// Linear reference retained for differential tests of TempoTimeline.
    #[cfg(test)]
    pub fn seconds_at_tick(&self, tick: f64) -> f64 {
        if !tick.is_finite() || tick <= 0.0 || self.ppq == 0 {
            return 0.0;
        }
        let denominator = f64::from(self.ppq) * 1_000_000.0;
        let mut previous = 0.0;
        let mut elapsed = 0.0;
        let mut tempo = 500_000u32;
        for point in &self.tempos {
            let at = point.tick as f64;
            if tick <= at {
                return elapsed + (tick - previous) * f64::from(tempo) / denominator;
            }
            elapsed += (at - previous) * f64::from(tempo) / denominator;
            previous = at;
            tempo = point.microseconds_per_quarter;
        }
        elapsed + (tick - previous) * f64::from(tempo) / denominator
    }

    /// Return the notated measure containing `tick`. Meter changes anchor a
    /// new measure grid at their event tick; a following change truncates it.
    pub fn measure_bounds(&self, tick: f64) -> (f64, f64) {
        let fallback = MeterPoint {
            tick: 0,
            numerator: 4,
            denominator: 4,
        };
        let index = self
            .meters
            .partition_point(|point| point.tick as f64 <= tick.max(0.0))
            .saturating_sub(1);
        let meter = self.meters.get(index).copied().unwrap_or(fallback);
        let measure_ticks = f64::from(self.ppq) * f64::from(meter.numerator) * 4.0
            / f64::from(meter.denominator.max(1));
        let start = meter.tick as f64
            + ((tick.max(meter.tick as f64) - meter.tick as f64) / measure_ticks).floor()
                * measure_ticks;
        let mut end = start + measure_ticks;
        if let Some(next) = self.meters.get(index + 1) {
            end = end.min(next.tick as f64);
        }
        (start, end.max(start))
    }

    /// Return a score-wide key only when the conductor track defines one or
    /// every note-bearing track agrees. Conflicting per-part keys are left
    /// unresolved instead of silently choosing a track.
    #[cfg(test)]
    pub fn key_signature_at(&self, tick: u64) -> Option<(i8, bool)> {
        let mut latest = BTreeMap::<u16, KeySignaturePoint>::new();
        for point in self
            .key_signatures
            .iter()
            .filter(|point| point.tick <= tick)
        {
            latest
                .entry(point.track)
                .and_modify(|previous| {
                    if (point.tick, point.source_order) > (previous.tick, previous.source_order) {
                        *previous = *point;
                    }
                })
                .or_insert(*point);
        }
        let track_zero_has_notes = self.notes.iter().any(|note| note.track == 0);
        if !track_zero_has_notes && let Some(conductor) = latest.get(&0) {
            return Some((conductor.sharps_flats, conductor.minor));
        }
        let note_tracks = self
            .notes
            .iter()
            .map(|note| note.track)
            .collect::<BTreeSet<_>>();
        if note_tracks.is_empty() || note_tracks.iter().any(|track| !latest.contains_key(track)) {
            return None;
        }
        let mut values = note_tracks
            .iter()
            .filter_map(|track| latest.get(track))
            .map(|point| (point.sharps_flats, point.minor));
        let first = values.next()?;
        values.all(|value| value == first).then_some(first)
    }
}
/// Cached version of the score-wide key resolution rule. Never scan the
/// entire note vector for each rendered measure or note.
#[derive(Clone)]
pub struct KeyTimeline {
    changes: Vec<(u64, Option<(i8, bool)>)>,
}
impl KeyTimeline {
    pub fn new(score: &ScoreTiming) -> Self {
        let tracks: BTreeSet<_> = score.notes.iter().map(|n| n.track).collect();
        let conductor = !tracks.contains(&0);
        let mut events = score.key_signatures.clone();
        // Stable sorting preserves the first source record on exact ties.
        events.sort_by_key(|p| (p.tick, p.source_order));
        let mut latest = BTreeMap::<u16, KeySignaturePoint>::new();
        let mut votes = BTreeMap::<(i8, bool), usize>::new();
        let mut known = 0usize;
        let mut changes = Vec::new();
        for p in events {
            if latest
                .get(&p.track)
                .is_some_and(|old| (old.tick, old.source_order) == (p.tick, p.source_order))
            {
                continue;
            }
            let old = latest.insert(p.track, p);
            if tracks.contains(&p.track) {
                if let Some(old) = old {
                    let key = (old.sharps_flats, old.minor);
                    let count = votes.get_mut(&key).expect("previous vote");
                    *count -= 1;
                    if *count == 0 {
                        votes.remove(&key);
                    }
                } else {
                    known += 1;
                }
                *votes.entry((p.sharps_flats, p.minor)).or_default() += 1;
            }
            let key = if conductor && latest.contains_key(&0) {
                latest.get(&0).map(|p| (p.sharps_flats, p.minor))
            } else if known == tracks.len() && votes.len() == 1 {
                votes.keys().next().copied()
            } else {
                None
            };
            if let Some(last) = changes
                .last_mut()
                .filter(|last: &&mut (u64, Option<(i8, bool)>)| last.0 == p.tick)
            {
                last.1 = key;
            } else {
                changes.push((p.tick, key));
            }
        }
        Self { changes }
    }
    pub fn at(&self, tick: u64) -> Option<(i8, bool)> {
        self.changes
            .partition_point(|p| p.0 <= tick)
            .checked_sub(1)
            .and_then(|i| self.changes[i].1)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackMetadata {
    pub track: u16,
    pub track_name: Option<String>,
    pub instrument_name: Option<String>,
    pub copyright: Option<String>,
    pub text: Vec<String>,
    pub lyrics: Vec<String>,
    pub markers: Vec<String>,
    pub marker_events: Vec<MidiMarker>,
    /// MIDI key signature changes (SMF meta event FF 59).
    pub key_signatures: Vec<KeySignature>,
    pub cue_points: Vec<String>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct MidiMarker {
    pub at: f64,
    pub text: String,
}
#[derive(Debug, Clone, PartialEq)]
pub struct KeySignature {
    pub at: f64,
    /// Signed number of sharps (positive) or flats (negative), in -7..=7.
    pub sharps_flats: i8,
    pub minor: bool,
}
#[derive(Debug, PartialEq, Eq)]
pub struct MidiError(pub String);
impl fmt::Display for MidiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for MidiError {}

#[derive(Debug, Clone, Copy)]
enum TimeDivision {
    Ppqn(u16),
    Smpte { ticks_per_second: f64 },
}

impl TimeDivision {
    fn parse(raw: u16) -> Result<Self, MidiError> {
        if raw & 0x8000 == 0 {
            let ppqn = raw & 0x7fff;
            return (ppqn != 0)
                .then_some(Self::Ppqn(ppqn))
                .ok_or_else(|| MidiError("Résolution MIDI nulle".into()));
        }
        let fps_code = (raw >> 8) as u8 as i8;
        let ticks_per_frame = raw as u8;
        let fps = match fps_code {
            -24 => 24.,
            -25 => 25.,
            -29 => 30_000. / 1_001.,
            -30 => 30.,
            _ => return Err(MidiError("Format SMPTE MIDI invalide".into())),
        };
        if ticks_per_frame == 0 {
            return Err(MidiError("Résolution SMPTE MIDI nulle".into()));
        }
        Ok(Self::Smpte {
            ticks_per_second: fps * f64::from(ticks_per_frame),
        })
    }

    fn seconds_per_tick(self, tempo_us_per_quarter: u32) -> f64 {
        match self {
            Self::Ppqn(ppqn) => f64::from(tempo_us_per_quarter) / (f64::from(ppqn) * 1_000_000.),
            Self::Smpte { ticks_per_second } => 1. / ticks_per_second,
        }
    }

    fn ppqn(self) -> u16 {
        match self {
            Self::Ppqn(ppqn) => ppqn,
            // Zero marks SMPTE timing; musical ticks per quarter note do not
            // exist in this timebase.
            Self::Smpte { .. } => 0,
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }
    fn take(&mut self, size: usize) -> Result<&'a [u8], MidiError> {
        let last = self
            .pos
            .checked_add(size)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| MidiError("Fichier MIDI tronqué".into()))?;
        let result = &self.bytes[self.pos..last];
        self.pos = last;
        Ok(result)
    }
    fn byte(&mut self) -> Result<u8, MidiError> {
        Ok(self.take(1)?[0])
    }
    fn be16(&mut self) -> Result<u16, MidiError> {
        let a = self.take(2)?;
        Ok(u16::from_be_bytes([a[0], a[1]]))
    }
    fn be32(&mut self) -> Result<u32, MidiError> {
        let a = self.take(4)?;
        Ok(u32::from_be_bytes([a[0], a[1], a[2], a[3]]))
    }
    fn var(&mut self) -> Result<u32, MidiError> {
        let mut value = 0u32;
        for _ in 0..4 {
            let b = self.byte()?;
            value = (value << 7) | u32::from(b & 0x7f);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(MidiError("Delta MIDI invalide".into()))
    }
}
#[derive(Clone, Debug)]
enum Kind {
    /// A format-2 pattern has its own end, independent of later tracks.
    PatternEnd,
    Metadata {
        track: u16,
        event: u8,
        text: String,
    },
    Tempo(u32),
    Meter {
        numerator: u8,
        denominator: u16,
    },
    KeySignature {
        track: u16,
        sharps_flats: i8,
        minor: bool,
    },
    NotationLane {
        track: u16,
        lane: NotationLane,
    },
    NotationKeySignature {
        part_id: u32,
        staff: u32,
        key_signature: Option<NotationKeySignature>,
        key_shape: Option<NotationKeyShape>,
        cancel_fifths: Option<i8>,
        cancel_location: NotationCancelLocation,
    },
    Command {
        track: u16,
        command: Command,
    },
    On {
        track: u16,
        channel: u8,
        pitch: u8,
        velocity: u8,
    },
    Off {
        track: u16,
        channel: u8,
        pitch: u8,
    },
}
#[derive(Clone, Debug)]
struct Event {
    tick: u64,
    order: u64,
    kind: Kind,
}
// Keep each note's source identity while pairing independent SMF tracks.
struct PendingNote {
    start: f64,
    velocity: u8,
    onset_order: u64,
}

struct TimedScoreAttack {
    start_tick: u64,
    source_order: u64,
    notation_lane: Option<NotationLane>,
}
// The previous 2-million-event count cap did not account for heap-backed
// text, SysEx or notation payloads. Bound both retained and logical storage.
const MAX_EVENTS: u64 = 2_000_000;
const MAX_EVENT_BYTES: usize = 192 * 1024 * 1024;
const MAX_INDEX_EVENT_BYTES: usize = 8 * 1024 * 1024;
const MAX_SINGLE_PAYLOAD: usize = 4 * 1024 * 1024;
fn resource_limit(reason: &str) -> MidiError {
    MidiError(format!("Limite MIDI : {reason}"))
}
impl MidiError {
    pub fn is_resource_limit(&self) -> bool {
        self.0.starts_with("Limite MIDI :")
            || self.0.starts_with("MusicXML : limite de ressources :")
    }
}
fn event_weight(kind: &Kind) -> usize {
    let optional_string = |value: &Option<String>| value.as_ref().map_or(0, String::capacity);
    let heap = match kind {
        Kind::Metadata { text, .. } => text.capacity(),
        Kind::Command {
            command: Command::SystemExclusive { data, .. },
            ..
        } => data.capacity(),
        Kind::NotationLane { lane, .. } => lane.pitch_spelling.as_ref().map_or(0, |pitch| {
            optional_string(&pitch.accidental)
                .saturating_add(optional_string(&pitch.accidental_smufl))
        }),
        Kind::NotationKeySignature {
            key_shape: Some(shape),
            ..
        } => [&shape.elements, &shape.cancelled_elements]
            .into_iter()
            .fold(0usize, |sum, elements| {
                elements.iter().fold(
                    sum.saturating_add(
                        elements
                            .capacity()
                            .saturating_mul(std::mem::size_of::<NotationKeyElement>()),
                    ),
                    |sum, element| {
                        sum.saturating_add(element.alter.capacity())
                            .saturating_add(optional_string(&element.accidental))
                            .saturating_add(optional_string(&element.smufl))
                    },
                )
            }),
        _ => 0,
    };
    std::mem::size_of::<Event>().saturating_add(heap)
}
struct EventBudget {
    order: u64,
    weight: usize,
    retained: usize,
    metadata_only: bool,
}
impl EventBudget {
    fn new(metadata_only: bool) -> Self {
        Self {
            order: 0,
            weight: 0,
            retained: 0,
            metadata_only,
        }
    }
    fn push(&mut self, all: &mut Vec<Event>, tick: u64, kind: Kind) -> Result<(), MidiError> {
        let weight = event_weight(&kind);
        if self.order >= MAX_EVENTS || self.weight.saturating_add(weight) > MAX_EVENT_BYTES {
            return Err(resource_limit("nombre ou poids des événements"));
        }
        let order = self.order;
        self.order += 1;
        self.weight += weight;
        if self.metadata_only && !matches!(kind, Kind::Metadata { .. }) {
            return Ok(());
        }
        let limit = if self.metadata_only {
            MAX_INDEX_EVENT_BYTES
        } else {
            MAX_EVENT_BYTES
        };
        if self.retained.saturating_add(weight) > limit {
            return Err(resource_limit("poids des métadonnées"));
        }
        // Grow in bounded chunks rather than doubling a very large vector.
        if all.len() == all.capacity() {
            let available = (limit - self.retained) / std::mem::size_of::<Event>();
            all.try_reserve_exact(available.max(1).min(all.capacity().clamp(1024, 16384)))
                .map_err(|_| resource_limit("allocation des événements"))?;
        }
        self.retained += weight;
        all.push(Event { tick, order, kind });
        Ok(())
    }
}
fn track_events(
    data: &[u8],
    track: u16,
    offset: u64,
    budget: &mut EventBudget,
    all: &mut Vec<Event>,
) -> Result<u64, MidiError> {
    let mut r = Reader::new(data);
    // Running status never crosses a track boundary (SMF 1.0, MTrk chunks).
    let mut ticks = offset;
    let mut running = 0u8;
    let mut sysex_packet: Option<Vec<u8>> = None;
    while r.pos < data.len() {
        ticks = ticks
            .checked_add(u64::from(r.var()?))
            .ok_or_else(|| MidiError("Temps MIDI dépassé".into()))?;
        let mut status = r.byte()?;
        if status < 0x80 {
            if running == 0 {
                return Err(MidiError(format!(
                    "Statut MIDI manquant dans la piste {} : le running status ne \
                     traverse ni les pistes ni les messages système (F0–F7)",
                    u32::from(track) + 1
                )));
            }
            r.pos -= 1;
            status = running;
        } else if status < 0xf0 {
            running = status;
        } else if status < 0xf8 {
            running = 0;
        }
        let kind = match status {
            0xff => {
                let id = r.byte()?;
                let length = r.var()? as usize;
                let payload = r.take(length)?;
                if id == 0x2f {
                    break;
                }
                if matches!(id, 0x01..=0x09) {
                    if length > MAX_SINGLE_PAYLOAD {
                        return Err(resource_limit("champ texte"));
                    }
                    let text = decode_text(payload).trim().to_owned();
                    if !text.is_empty() {
                        Some(Kind::Metadata {
                            track,
                            event: id,
                            text,
                        })
                    } else {
                        None
                    }
                } else if id == 0x51 && length == 3 {
                    let tempo = (u32::from(payload[0]) << 16)
                        | (u32::from(payload[1]) << 8)
                        | u32::from(payload[2]);
                    if tempo > 0 {
                        Some(Kind::Tempo(tempo))
                    } else {
                        None
                    }
                } else if id == 0x58
                    && length == 4
                    && payload[0] > 0
                    && payload[0] <= 32
                    && payload[1] <= 7
                {
                    Some(Kind::Meter {
                        numerator: payload[0],
                        denominator: 1u16 << payload[1],
                    })
                } else if id == 0x59
                    && length == 2
                    && (-7..=7).contains(&(payload[0] as i8))
                    && payload[1] <= 1
                {
                    Some(Kind::KeySignature {
                        track,
                        sharps_flats: payload[0] as i8,
                        minor: payload[1] == 1,
                    })
                } else if id == 0x7f {
                    decode_notation_lane_meta(payload)
                        .map(|lane| Kind::NotationLane { track, lane })
                        .or_else(|| {
                            decode_notation_key_meta(payload).map(
                                |(
                                    part_id,
                                    staff,
                                    key_signature,
                                    key_shape,
                                    cancel_fifths,
                                    cancel_location,
                                )| {
                                    Kind::NotationKeySignature {
                                        part_id,
                                        staff,
                                        key_signature,
                                        key_shape,
                                        cancel_fifths,
                                        cancel_location,
                                    }
                                },
                            )
                        })
                } else {
                    None
                }
            }
            0xf0 => {
                let size = r.var()? as usize;
                if size > MAX_SINGLE_PAYLOAD {
                    return Err(resource_limit("paquet SysEx"));
                }
                let data = r.take(size)?.to_vec();
                if data.last() == Some(&0xf7) {
                    sysex_packet = None;
                    Some(Kind::Command {
                        track,
                        command: Command::SystemExclusive { status, data },
                    })
                } else {
                    sysex_packet = Some(data);
                    None
                }
            }
            0xf7 => {
                let size = r.var()? as usize;
                let data = r.take(size)?;
                if let Some(packet) = sysex_packet.as_mut() {
                    if packet.len().saturating_add(size) > MAX_SINGLE_PAYLOAD {
                        return Err(resource_limit("paquet SysEx fragmenté"));
                    }
                    packet.extend_from_slice(data);
                    if packet.last() == Some(&0xf7) {
                        let complete = sysex_packet.take().expect("active SysEx packet");
                        Some(Kind::Command {
                            track,
                            command: Command::SystemExclusive {
                                status: 0xf0,
                                data: complete,
                            },
                        })
                    } else {
                        None
                    }
                } else if data.first() == Some(&0xf0) && data.last() == Some(&0xf7) {
                    // SMF F7 escape carrying a complete raw SysEx message.
                    if size > MAX_SINGLE_PAYLOAD {
                        return Err(resource_limit("paquet SysEx échappé"));
                    }
                    Some(Kind::Command {
                        track,
                        command: Command::SystemExclusive {
                            status,
                            data: data.to_vec(),
                        },
                    })
                } else {
                    None
                }
            }
            0xf1 | 0xf3 => {
                r.take(1)?;
                None
            }
            0xf2 => {
                r.take(2)?;
                None
            }
            0xf6 | 0xf8..=0xfe => None,
            0x80..=0xef => {
                let channel = status & 15;
                let pitch = r.byte()?;
                let cmd = status & 0xf0;
                let velocity = if cmd == 0xc0 || cmd == 0xd0 {
                    0
                } else {
                    r.byte()?
                };
                if pitch > 127 || velocity > 127 {
                    return Err(MidiError("Valeur MIDI hors plage".into()));
                }
                match cmd {
                    0x80 => Some(Kind::Off {
                        track,
                        channel,
                        pitch,
                    }),
                    0x90 if velocity > 0 => Some(Kind::On {
                        track,
                        channel,
                        pitch,
                        velocity,
                    }),
                    0x90 => Some(Kind::Off {
                        track,
                        channel,
                        pitch,
                    }),
                    0xb0 => Some(Kind::Command {
                        track,
                        command: Command::Controller {
                            channel,
                            controller: pitch,
                            value: velocity,
                        },
                    }),
                    0xc0 => Some(Kind::Command {
                        track,
                        command: Command::Program {
                            channel,
                            program: pitch,
                        },
                    }),
                    0xa0 => Some(Kind::Command {
                        track,
                        command: Command::KeyPressure {
                            channel,
                            key: pitch,
                            value: velocity,
                        },
                    }),
                    0xd0 => Some(Kind::Command {
                        track,
                        command: Command::ChannelPressure {
                            channel,
                            value: pitch,
                        },
                    }),
                    0xe0 => Some(Kind::Command {
                        track,
                        command: Command::PitchBend {
                            channel,
                            value: ((u16::from(velocity) << 7) | u16::from(pitch)) as i16 - 8192,
                        },
                    }),
                    _ => None,
                }
            }
            _ => return Err(MidiError("Statut MIDI inconnu".into())),
        };
        if let Some(kind) = kind {
            budget.push(all, ticks, kind)?;
        }
    }
    Ok(ticks)
}
/// SMF text is untyped bytes. Karaoke (.kar) files are mostly Latin-1:
/// keep valid UTF-8, otherwise map each byte to its Latin-1 character
/// instead of replacement characters.
fn decode_text(payload: &[u8]) -> String {
    match std::str::from_utf8(payload) {
        Ok(text) => text.to_owned(),
        Err(_) => payload.iter().map(|&b| char::from(b)).collect(),
    }
}
/// User-facing title of Synthesia's bundled MIDI filenames.
/// Their filenames end with a 32-digit content hash that isn't part of the song name.
pub fn display_name(filename: &str) -> String {
    let stem = filename.rsplit_once('.').map_or(filename, |(stem, ext)| {
        if matches!(
            ext.to_ascii_lowercase().as_str(),
            "mid" | "midi" | "kar" | "rmi" | "xml" | "musicxml" | "mxl"
        ) || retro_midi::EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
        {
            stem
        } else {
            filename
        }
    });
    let title = stem.rsplit_once('.').map_or(stem, |(title, suffix)| {
        if suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
            title
        } else {
            stem
        }
    });
    title.to_string()
}
pub(crate) const MAX_SCORE_BYTES: u64 = 64 * 1024 * 1024;

/// Open the descriptor nonblocking so a FIFO cannot hang the GTK thread.
/// Inspect the opened file, then enforce the limit during the actual read.
pub(crate) fn read_score_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let bytes = crate::persistence::read_regular_bytes(path, MAX_SCORE_BYTES)?;
    if bytes.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Morceau vide"));
    }
    Ok(bytes)
}

#[cfg(test)]
pub fn load(path: &Path) -> Result<Song, MidiError> {
    load_score(path, false).map(|(song, _, _)| song)
}

/// Return the normalized SMF and diagnostics derived from the same source
/// buffer, without reopening the user's file.
pub fn load_with_playback_bytes(path: &Path) -> Result<(Song, Vec<u8>, usize), MidiError> {
    load_score(path, true)
}

fn playback_bytes(path: &Path, diagnostics: bool) -> Result<(Vec<u8>, usize), MidiError> {
    let source = read_score_bytes(path).map_err(|e| MidiError(e.to_string()))?;
    normalize_playback_bytes(path, source, diagnostics)
}
fn normalize_playback_bytes(
    path: &Path,
    source: Vec<u8>,
    diagnostics: bool,
) -> Result<(Vec<u8>, usize), MidiError> {
    if crate::retro_input::is_retro(path) {
        return crate::retro_input::convert_bytes(path, &source, retro_midi::Options::default())
            .map(|b| (b, 0));
    }
    let musicxml = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "xml" | "musicxml" | "mxl"
            )
        });
    let truncated = if musicxml && diagnostics {
        crate::musicxml::non_integer_alter_count(&source)
    } else {
        0
    };
    let playback = if musicxml {
        crate::musicxml::to_smf(&source)?
    } else {
        let smf = smf_payload(&source)?;
        if smf.len() == source.len() {
            source
        } else {
            smf.to_vec()
        }
    };
    Ok((playback, truncated))
}
fn load_score(path: &Path, diagnostics: bool) -> Result<(Song, Vec<u8>, usize), MidiError> {
    let (playback, truncated) = playback_bytes(path, diagnostics)?;
    let song = parse(
        &playback,
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .as_ref(),
    )?;
    Ok((song, playback, truncated))
}
/// A single event-free interval longer than one day is outside the
/// supported playback model. Do not cap the total duration: valid large
/// scores may accumulate thousands of hours while remaining bounded by
/// the existing event and measure limits.
const MAX_EVENT_GAP_SECONDS: f64 = 24. * 3600.;
/// Most tracks accepted in one SMF.
const MAX_TRACKS: u16 = 1024;

/// Return the Standard MIDI File carried by `bytes`. A RIFF RMID container
/// (`.rmi`) wraps an unchanged SMF in its `data` chunk; anything else is
/// returned as is and validated by the SMF parser.
pub(crate) fn smf_payload(bytes: &[u8]) -> Result<&[u8], MidiError> {
    if !bytes.starts_with(b"RIFF") {
        return Ok(bytes);
    }
    if bytes.len() < 12 {
        return Err(MidiError("Conteneur RIFF tronqué".into()));
    }
    if &bytes[8..12] != b"RMID" {
        return Err(MidiError(format!(
            "Conteneur RIFF « {} » non MIDI : seul RIFF RMID (.rmi) est pris en charge",
            String::from_utf8_lossy(&bytes[8..12]).escape_debug()
        )));
    }
    // Some writers store a wrong RIFF size; never read past either bound.
    let declared = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let end = declared.saturating_add(8).min(bytes.len());
    let mut pos = 12usize;
    while pos.saturating_add(8) <= end {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let start = pos + 8;
        if id == b"data" {
            return start
                .checked_add(size)
                .filter(|&stop| stop <= end)
                .map(|stop| &bytes[start..stop])
                .ok_or_else(|| MidiError("Bloc data RMI tronqué".into()));
        }
        // RIFF chunks are padded to an even size.
        pos = start.saturating_add(size).saturating_add(size & 1);
    }
    Err(MidiError("Fichier RMI sans bloc data MIDI".into()))
}

/// Bound an individual event-free interval, not the accumulated length.
fn validate_timeline(
    division: TimeDivision,
    final_tick: u64,
    events: &[Event],
) -> Result<(), MidiError> {
    let mut at = 0u64;
    let mut tempo = 500_000u32;
    let validate_gap = |delta: u64, tempo: u32| {
        let seconds = delta as f64 * division.seconds_per_tick(tempo);
        if !seconds.is_finite() || seconds > MAX_EVENT_GAP_SECONDS {
            Err(MidiError(format!(
                "Durée MIDI aberrante ({:.0} h sans événement) : tempo ou delta hors limites",
                seconds / 3600.
            )))
        } else {
            Ok(())
        }
    };
    for event in events {
        validate_gap(event.tick - at, tempo)?;
        at = event.tick;
        if let Kind::Tempo(value) = event.kind {
            tempo = value;
        }
    }
    validate_gap(final_tick.saturating_sub(at), tempo)
}

fn parse_events(
    bytes: &[u8],
    metadata_only: bool,
) -> Result<(TimeDivision, u16, u64, Vec<Event>), MidiError> {
    let bytes = smf_payload(bytes)?;
    let mut r = Reader::new(bytes);
    if bytes.len() < 4 || &bytes[..4] != b"MThd" {
        return Err(MidiError(
            "Fichier non MIDI : bloc d’en-tête MThd absent".into(),
        ));
    }
    r.take(4)?;
    let header_len = r
        .be32()
        .map_err(|_| MidiError("En-tête MIDI tronqué".into()))? as usize;
    if header_len < 6 {
        return Err(MidiError(format!(
            "En-tête MIDI invalide : longueur {header_len} inférieure à 6"
        )));
    }
    // Longer headers are allowed by the SMF specification; the extra bytes
    // belong to future revisions and are skipped.
    let header = r
        .take(header_len)
        .map_err(|_| MidiError("En-tête MIDI tronqué".into()))?;
    let mut h = Reader::new(header);
    let format = h.be16()?;
    let tracks = h.be16()?;
    let division = TimeDivision::parse(h.be16()?)?;
    if format > 2 {
        return Err(MidiError(format!(
            "Format SMF {format} inconnu : seuls les formats 0, 1 et 2 sont pris en charge"
        )));
    }
    if tracks == 0 {
        return Err(MidiError("Fichier MIDI sans aucune piste".into()));
    }
    if tracks > MAX_TRACKS {
        return Err(resource_limit(&format!(
            "{tracks} pistes annoncées (maximum {MAX_TRACKS})"
        )));
    }
    let mut events = Vec::new();
    let mut budget = EventBudget::new(metadata_only);
    let mut final_tick = 0;
    // Format 2 holds independent sequential patterns: each starts where the
    // previous one ended, with the SMF default tempo and meter.
    let sequential = format == 2;
    let mut offset = 0u64;
    let mut track = 0u16;
    while track < tracks {
        if r.pos >= bytes.len() {
            return Err(MidiError(format!(
                "Fichier MIDI tronqué : {tracks} piste(s) annoncée(s), {track} trouvée(s)"
            )));
        }
        let id = r.take(4).and_then(|id| Ok((id, r.be32()? as usize)));
        let Ok((id, len)) = id else {
            return Err(MidiError(format!(
                "Fichier MIDI tronqué : en-tête de la piste {} incomplet",
                u32::from(track) + 1
            )));
        };
        let data = r.take(len).map_err(|_| {
            MidiError(format!(
                "Fichier MIDI tronqué : piste {} incomplète",
                u32::from(track) + 1
            ))
        })?;
        if id != b"MTrk" {
            // The SMF specification requires readers to skip unknown chunks;
            // random bytes are not a chunk and are refused.
            if id.iter().all(|b| b.is_ascii_alphanumeric() || *b == b' ') {
                continue;
            }
            return Err(MidiError(format!(
                "Bloc MTrk absent : octets inattendus avant la piste {}",
                u32::from(track) + 1
            )));
        }
        if sequential && track > 0 {
            budget.push(&mut events, offset, Kind::Tempo(500_000))?;
            budget.push(
                &mut events,
                offset,
                Kind::Meter {
                    numerator: 4,
                    denominator: 4,
                },
            )?;
        }
        let first = events.len();
        let end = track_events(data, track, offset, &mut budget, &mut events)?;
        final_tick = final_tick.max(end);
        if sequential {
            if !metadata_only {
                let mut channels = BTreeSet::new();
                for event in &events[first..] {
                    match &event.kind {
                        Kind::On { channel, .. } | Kind::Off { channel, .. } => {
                            channels.insert(*channel);
                        }
                        Kind::Command { command, .. } => match command {
                            Command::Program { channel, .. }
                            | Command::Controller { channel, .. }
                            | Command::PitchBend { channel, .. }
                            | Command::KeyPressure { channel, .. }
                            | Command::ChannelPressure { channel, .. } => {
                                channels.insert(*channel);
                            }
                            // Global device-specific SysEx cannot safely be undone by a channel reset.
                            Command::SystemExclusive { .. } => {}
                        },
                        _ => {}
                    }
                }
                budget.push(&mut events, end, Kind::PatternEnd)?;
                if track + 1 < tracks {
                    for channel in channels {
                        // Silence the previous pattern, clear pedals/controllers and restore
                        // explicit GM channel defaults (CC121 alone preserves volume/banks).
                        // No global GM SysEx: preserve other live device channels.
                        for (controller, value) in [
                            (120, 0),
                            (121, 0),
                            (64, 0),
                            (66, 0),
                            (69, 0),
                            (0, 0),
                            (32, 0),
                            (7, 100),
                            (10, 64),
                            (11, 127),
                            (91, 0),
                            (93, 0),
                        ] {
                            budget.push(
                                &mut events,
                                end,
                                Kind::Command {
                                    track,
                                    command: Command::Controller {
                                        channel,
                                        controller,
                                        value,
                                    },
                                },
                            )?;
                        }
                        budget.push(
                            &mut events,
                            end,
                            Kind::Command {
                                track,
                                command: Command::Program {
                                    channel,
                                    program: 0,
                                },
                            },
                        )?;
                        budget.push(
                            &mut events,
                            end,
                            Kind::Command {
                                track,
                                command: Command::PitchBend { channel, value: 0 },
                            },
                        )?;
                        budget.push(
                            &mut events,
                            end,
                            Kind::Command {
                                track,
                                command: Command::ChannelPressure { channel, value: 0 },
                            },
                        )?;
                    }
                }
            }
            offset = end;
        }
        track += 1;
    }
    // Bytes after the last announced track are ignored, as in other players.
    // (tick, order) is unique, so unstable sorting preserves the exact
    // ordering while avoiding the temporary stable-sort allocation.
    events.sort_unstable_by_key(|e| (e.tick, e.order));
    if !metadata_only {
        validate_timeline(division, final_tick, &events)?;
    }
    Ok((division, tracks, final_tick, events))
}
fn empty_metadata(tracks: u16) -> Vec<TrackMetadata> {
    (0..tracks)
        .map(|track| TrackMetadata {
            track,
            ..TrackMetadata::default()
        })
        .collect()
}
fn store_metadata(meta: &mut TrackMetadata, event: u8, text: String, seconds: Option<f64>) {
    match event {
        0x01 => meta.text.push(text),
        0x02 if meta.copyright.is_none() => meta.copyright = Some(text),
        0x03 if meta.track_name.is_none() => meta.track_name = Some(text),
        0x04 if meta.instrument_name.is_none() => meta.instrument_name = Some(text),
        0x05 => meta.lyrics.push(text),
        0x06 => {
            if let Some(at) = seconds {
                meta.marker_events.push(MidiMarker {
                    at,
                    text: text.clone(),
                });
            }
            meta.markers.push(text);
        }
        0x07 => meta.cue_points.push(text),
        _ => {}
    }
}
fn parse_metadata(bytes: &[u8]) -> Result<Vec<TrackMetadata>, MidiError> {
    let (_, tracks, _, events) = parse_events(bytes, true)?;
    let mut metadata = empty_metadata(tracks);
    for event in events {
        if let Kind::Metadata { track, event, text } = event.kind {
            store_metadata(&mut metadata[usize::from(track)], event, text, None);
        }
    }
    Ok(metadata)
}
pub enum MetadataLoadError {
    Read,
    Parse(MidiError),
}
/// Full playback validation for discovery, with transient file I/O
/// distinguished from deterministic score rejection.
pub(crate) fn validate_library_score(path: &Path) -> Result<(), MetadataLoadError> {
    let source = crate::persistence::read_regular_bytes(path, MAX_SCORE_BYTES)
        .map_err(|_| MetadataLoadError::Read)?;
    let (playback, _) =
        normalize_playback_bytes(path, source, false).map_err(MetadataLoadError::Parse)?;
    parse(
        &playback,
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .as_ref(),
    )
    .map(|_| ())
    .map_err(MetadataLoadError::Parse)
}

/// Extract metadata and an optional retro container description in one read.
pub fn load_metadata_with_retro(
    path: &Path,
) -> Result<(Vec<TrackMetadata>, Option<retro_midi::Info>), MetadataLoadError> {
    let source = read_score_bytes(path).map_err(|_| MetadataLoadError::Read)?;
    // Metadata indexing must not execute a retro driver or fill the cache.
    if let Some(format) = retro_midi::Format::from_path(path) {
        let info = retro_midi::info(format, &source)
            .map_err(|e| MetadataLoadError::Parse(MidiError(e)))?;
        let metadata = vec![TrackMetadata {
            track_name: (!info.title.is_empty()).then(|| info.title.clone()),
            text: vec![format!("{format:?} - {} morceau(x)", info.tracks)],
            ..TrackMetadata::default()
        }];
        return Ok((metadata, (info.tracks > 1).then_some(info)));
    }
    let (playback, _) =
        normalize_playback_bytes(path, source, false).map_err(MetadataLoadError::Parse)?;
    parse_metadata(&playback)
        .map(|metadata| (metadata, None))
        .map_err(MetadataLoadError::Parse)
}
pub fn parse(bytes: &[u8], name: &str) -> Result<Song, MidiError> {
    let (division, tracks, final_tick, events) = parse_events(bytes, false)?;
    let sequential = events.iter().any(|e| matches!(e.kind, Kind::PatternEnd));
    let mut active: HashMap<(u16, u8, u8), VecDeque<PendingNote>> = HashMap::new();
    let mut notes = Vec::new();
    let mut commands = Vec::new();
    let mut metadata = empty_metadata(tracks);
    let mut current_tick = 0u64;
    let mut seconds = 0f64;
    let mut tempo = 500_000u32;
    for event in events {
        seconds += (event.tick - current_tick) as f64 * division.seconds_per_tick(tempo);
        current_tick = event.tick;
        match event.kind {
            Kind::PatternEnd => {
                for ((track, channel, pitch), queue) in active.drain() {
                    for PendingNote {
                        start,
                        velocity,
                        onset_order,
                    } in queue
                    {
                        notes.push(Note {
                            pitch,
                            velocity,
                            channel,
                            track,
                            start,
                            end: seconds.max(start),
                            source_order: Some((onset_order, Some(event.order))),
                        });
                    }
                }
            }
            Kind::Metadata { track, event, text } => {
                store_metadata(
                    &mut metadata[usize::from(track)],
                    event,
                    text,
                    Some(seconds),
                );
            }
            Kind::Tempo(v) => tempo = v,
            Kind::Meter { .. } => {}
            Kind::NotationLane { .. } => {}
            Kind::NotationKeySignature { .. } => {}
            Kind::KeySignature {
                track,
                sharps_flats,
                minor,
            } => metadata[usize::from(track)]
                .key_signatures
                .push(KeySignature {
                    at: seconds,
                    sharps_flats,
                    minor,
                }),
            Kind::Command { track, command } => commands.push(TimedCommand {
                at: seconds,
                track,
                command,
                source_order: Some(event.order),
            }),
            Kind::On {
                track,
                channel,
                pitch,
                velocity,
            } => {
                active
                    .entry((track, channel, pitch))
                    .or_default()
                    .push_back(PendingNote {
                        start: seconds,
                        velocity,
                        onset_order: event.order,
                    });
            }
            Kind::Off {
                track,
                channel,
                pitch,
            } => {
                if let Some(q) = active.get_mut(&(track, channel, pitch))
                    && let Some(PendingNote {
                        start,
                        velocity,
                        onset_order,
                    }) = q.pop_front()
                {
                    notes.push(Note {
                        pitch,
                        velocity,
                        channel,
                        track,
                        start,
                        end: if sequential {
                            seconds.max(start)
                        } else {
                            seconds.max(start + 0.001)
                        },
                        source_order: Some((onset_order, Some(event.order))),
                    });
                }
            }
        }
    }
    let end = seconds
        + (final_tick.saturating_sub(current_tick)) as f64 * division.seconds_per_tick(tempo);
    for ((track, channel, pitch), mut q) in active {
        for PendingNote {
            start,
            velocity,
            onset_order,
        } in q.drain(..)
        {
            notes.push(Note {
                pitch,
                velocity,
                channel,
                track,
                start,
                end: end.max(start + 0.1),
                source_order: Some((onset_order, None)),
            });
        }
    }
    if sequential {
        notes.sort_by(|a, b| {
            a.start
                .total_cmp(&b.start)
                .then_with(|| a.source_order.cmp(&b.source_order))
        });
    } else {
        notes.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
    let duration = notes.iter().map(|n| n.end).fold(end.max(0.1), f64::max);
    Ok(Song {
        name: display_name(name),
        metadata,
        notes,
        commands,
        duration,
        ppq: division.ppqn(),
        tracks,
    })
}

/// Native score-source times, keyed by raw SMF attack ID. This is not a
/// proof of original normalized track indices, hand labels or song identity.
#[path = "native_normalization.rs"]
mod native_normalization;
pub(crate) type NativeSourceTimes = std::sync::Arc<NativeTimes>;
/// Prepared identity is separate from the raw SMF attack/release pair.
/// The original may reuse a raw note-off across prepared program tracks.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PreparedNoteIdentity {
    track: u16,
    start_tick: u64,
    end_tick: u64,
    release: Option<u64>,
}
pub(crate) struct NativeTimes {
    times: BTreeMap<u64, (i64, i64)>,
    normalized: BTreeMap<u64, PreparedNoteIdentity>,
    anchor_ticks: Option<Vec<u32>>,
    native_span_us: Option<(i64, i64)>,
    prepared_programs: BTreeMap<u16, u8>,
    playback: Option<NativePlayback>,
}
impl std::ops::Deref for NativeTimes {
    type Target = BTreeMap<u64, (i64, i64)>;
    fn deref(&self) -> &Self::Target {
        &self.times
    }
}
impl NativeTimes {
    pub(crate) fn prepared_track(&self, note: &Note) -> Option<u16> {
        self.prepared_attack(note.source_order?.0)
    }
    pub(crate) fn prepared_attack(&self, id: u64) -> Option<u16> {
        self.normalized.get(&id).map(|n| n.track)
    }
    pub(crate) fn source_tick(&self, id: u64) -> Option<u32> {
        let tick = self.normalized.get(&id)?.start_tick;
        u32::try_from(tick).ok().filter(|&t| t <= i32::MAX as u32)
    }
    pub(crate) fn anchor_ticks(&self) -> Option<&[u32]> {
        self.anchor_ticks.as_deref()
    }
    pub(crate) fn native_span_us(&self) -> Option<(i64, i64)> {
        self.native_span_us
    }
    pub(crate) fn prepared_release(&self, id: u64) -> Option<u64> {
        self.normalized.get(&id)?.release
    }
    pub(crate) fn prepared_program(&self, track: u16) -> Option<u8> {
        self.prepared_programs.get(&track).copied()
    }
    pub(crate) fn has_prepared_playback(&self) -> bool {
        self.playback.is_some()
    }
    pub(crate) fn prepared_playback(&self, song: &Song) -> Option<Song> {
        self.prepared_playback_with(song, None, |_, prepared| Some(prepared.clone()))
    }

    /// The owner, when provided, must own exactly this source. A weak
    /// reference caches successful authentication without keeping an old
    /// song alive. Arc mutation cannot reuse a live weak identity.
    pub(crate) fn prepared_playback_with(
        &self,
        song: &Song,
        owner: Option<&std::sync::Arc<Song>>,
        mut select: impl FnMut(&Note, &Note) -> Option<Note>,
    ) -> Option<Song> {
        let playback = self.playback.as_ref()?;
        if !playback.matches_source(song, owner) || song.notes.len() != playback.notes.len() {
            return None;
        }
        Some(Song {
            name: song.name.clone(),
            metadata: song.metadata.clone(),
            notes: song
                .notes
                .iter()
                .zip(&playback.notes)
                .filter_map(|(raw, prepared)| select(raw, prepared))
                .collect(),
            commands: playback.commands.clone(),
            duration: song.duration,
            ppq: song.ppq,
            tracks: playback.tracks,
        })
    }
    #[cfg(test)]
    pub(crate) fn test_times(times: BTreeMap<u64, (i64, i64)>) -> Self {
        Self {
            times,
            normalized: BTreeMap::new(),
            anchor_ticks: None,
            native_span_us: None,
            prepared_programs: BTreeMap::new(),
            playback: None,
        }
    }
}
fn native_prepared_layout(events: &[Event], tracks: u16) -> Option<native_normalization::Layout> {
    use native_normalization::ChannelEvent;
    let mut voice = Vec::new();
    for event in events {
        let (track, channel, attack, program) = match &event.kind {
            Kind::On {
                track,
                channel,
                velocity,
                ..
            } => (*track, *channel, *velocity > 0, None),
            Kind::Off { track, channel, .. } => (*track, *channel, false, None),
            Kind::Command { track, command } => {
                let (channel, program) = match command {
                    Command::Program { channel, program } => (*channel, Some(*program)),
                    Command::Controller { channel, .. }
                    | Command::PitchBend { channel, .. }
                    | Command::ChannelPressure { channel, .. }
                    | Command::KeyPressure { channel, .. } => (*channel, None),
                    Command::SystemExclusive { .. } => continue,
                };
                (*track, channel, false, program)
            }
            Kind::NotationLane { .. } | Kind::NotationKeySignature { .. } => return None,
            _ => continue,
        };
        voice.push(ChannelEvent {
            track,
            channel,
            attack,
            program,
        });
    }
    native_normalization::layout(tracks, &voice)
}
/// Complete selected attack identities mapped to (prepared part order, hand).
/// Track index is the original prepared-track projection in the admitted subset.
pub(crate) type NativeSelection = BTreeMap<u64, (u16, u8)>;

fn native_source_pairs(
    events: &[Event],
    tracks: u16,
) -> Option<Vec<(u16, native_pairing::Paired)>> {
    let mut channels = vec![0u16; usize::from(tracks)];
    let mut attacks = vec![0u16; usize::from(tracks)];
    for e in events {
        let (track, channel, on) = match &e.kind {
            Kind::On {
                track,
                channel,
                velocity,
                ..
            } => (*track, *channel, *velocity > 0),
            Kind::Off { track, channel, .. } => (*track, *channel, false),
            Kind::NotationLane { .. } | Kind::NotationKeySignature { .. } => return None,
            _ => continue,
        };
        let t = usize::from(track);
        channels[t] |= 1 << channel;
        if on {
            attacks[t] |= 1 << channel;
        }
    }
    // Off-only parts are not covered by the source-pairing differential.
    if channels.iter().zip(&attacks).any(|(c, a)| c & !a != 0) {
        return None;
    }
    let mut pairers = BTreeMap::<(u16, u8), native_pairing::Pairer>::new();
    for e in events {
        let (track, channel, pitch, velocity) = match &e.kind {
            Kind::On {
                track,
                channel,
                pitch,
                velocity,
            } => (*track, *channel, *pitch, *velocity),
            Kind::Off {
                track,
                channel,
                pitch,
            } => (*track, *channel, *pitch, 0),
            _ => continue,
        };
        pairers
            .entry((track, channel))
            .or_default()
            .event(native_pairing::Attack {
                tick: e.tick,
                order: e.order,
                pitch,
                channel,
                velocity,
            })?;
    }
    let mut pairs = Vec::new();
    for ((track, _), pairer) in pairers {
        pairs.extend(pairer.finish()?.into_iter().map(|n| (track, n)));
    }
    Some(pairs)
}

/// Normalize event records for complex programs, retaining the raw attack IDs.
/// Validate the bijection of attacks, not releases. Native off events may
/// be copied into multiple tracks; raw Song identities remain unchanged.
fn native_prepared_events(
    events: &[Event],
    tracks: u16,
) -> Option<Vec<Vec<native_normalization::PreparedEvent>>> {
    use native_normalization::PreparedEvent;
    // The normalizer has a separate bounded workspace; do not build a
    // duplicate raw event vector beyond its admitted size.
    if events.len() > 1_000_000 {
        return None;
    }
    let mut prepared = vec![Vec::new(); usize::from(tracks)];
    for e in events {
        let (track, status, data, velocity) = match &e.kind {
            Kind::On {
                track,
                channel,
                pitch,
                velocity,
            } => (*track, 0x90 | channel, *pitch, *velocity),
            Kind::Off {
                track,
                channel,
                pitch,
            } => (*track, 0x80 | channel, *pitch, 0),
            Kind::Command { track, command } => {
                let (status, data, velocity) = match command {
                    Command::Program { channel, program } => (0xc0 | channel, *program, 0),
                    Command::Controller {
                        channel,
                        controller,
                        value,
                    } => (0xb0 | channel, *controller, *value),
                    Command::KeyPressure {
                        channel,
                        key,
                        value,
                    } => (0xa0 | channel, *key, *value),
                    Command::ChannelPressure { channel, value } => (0xd0 | channel, *value, 0),
                    Command::PitchBend { channel, value } => {
                        let raw = (*value as i32 + 8192) as u16;
                        (0xe0 | channel, (raw & 127) as u8, (raw >> 7) as u8)
                    }
                    Command::SystemExclusive { status, .. } => (*status, 0, 0),
                };
                (*track, status, data, velocity)
            }
            Kind::NotationLane { .. } | Kind::NotationKeySignature { .. } => return None,
            _ => continue,
        };
        prepared.get_mut(usize::from(track))?.push(PreparedEvent {
            tick: e.tick,
            status,
            data,
            velocity,
            id: e.order,
        });
    }
    // FluidSynth keeps its live and metronome channels outside 0..15.
    native_normalization::normalize(prepared, 0)
}
fn native_program_projection(
    normalized: &[Vec<native_normalization::PreparedEvent>],
    raw_pairs: &[(u16, native_pairing::Paired)],
) -> Option<BTreeMap<u64, PreparedNoteIdentity>> {
    let raw: BTreeMap<_, _> = raw_pairs.iter().map(|(_, p)| (p.attack.order, p)).collect();
    let mut result = BTreeMap::new();
    for (track, events) in normalized.iter().enumerate() {
        for pair in native_normalization::pair_prepared_track(events)? {
            let original = raw.get(&pair.attack.order)?;
            if (
                original.attack.tick,
                original.attack.pitch,
                original.attack.velocity,
            ) != (pair.attack.tick, pair.attack.pitch, pair.attack.velocity)
                || result
                    .insert(
                        pair.attack.order,
                        PreparedNoteIdentity {
                            track: u16::try_from(track).ok()?,
                            start_tick: pair.attack.tick,
                            end_tick: pair.end_tick,
                            release: pair.release,
                        },
                    )
                    .is_some()
            {
                return None;
            }
        }
    }
    (result.len() == raw_pairs.len()).then_some(result)
}

struct NativePlayback {
    source: [u8; 32],
    verified_owner: std::sync::Mutex<std::sync::Weak<Song>>,
    notes: Vec<Note>,
    commands: Vec<TimedCommand>,
    tracks: u16,
}

impl NativePlayback {
    fn matches_source(&self, song: &Song, owner: Option<&std::sync::Arc<Song>>) -> bool {
        let Some(owner) = owner.filter(|owner| std::ptr::eq(song, owner.as_ref())) else {
            return self.source == playback_fingerprint(song);
        };
        let identity = std::sync::Arc::downgrade(owner);
        let mut verified = self
            .verified_owner
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if verified.ptr_eq(&identity) {
            return true;
        }
        if self.source != playback_fingerprint(song) {
            return false;
        }
        *verified = identity;
        true
    }
}
fn playback_fingerprint(song: &Song) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"OSYN-native-audio-v1");
    h.update(song.ppq.to_le_bytes());
    h.update(song.tracks.to_le_bytes());
    h.update(song.duration.to_bits().to_le_bytes());
    h.update((song.notes.len() as u64).to_le_bytes());
    for n in &song.notes {
        h.update([n.channel, n.pitch, n.velocity]);
        h.update(n.track.to_le_bytes());
        h.update(n.start.to_bits().to_le_bytes());
        h.update(n.end.to_bits().to_le_bytes());
        h.update(n.source_order.map_or(u64::MAX, |p| p.0).to_le_bytes());
        h.update(
            n.source_order
                .and_then(|p| p.1)
                .unwrap_or(u64::MAX)
                .to_le_bytes(),
        );
    }
    h.update((song.commands.len() as u64).to_le_bytes());
    for c in &song.commands {
        h.update(c.at.to_bits().to_le_bytes());
        h.update(c.track.to_le_bytes());
        h.update(c.source_order.unwrap_or(u64::MAX).to_le_bytes());
        match &c.command {
            Command::Program { channel, program } => h.update([0xc0 | channel, *program]),
            Command::Controller {
                channel,
                controller,
                value,
            } => h.update([0xb0 | channel, *controller, *value]),
            Command::PitchBend { channel, value } => {
                h.update([0xe0 | channel]);
                h.update(value.to_le_bytes());
            }
            Command::ChannelPressure { channel, value } => h.update([0xd0 | channel, *value]),
            Command::KeyPressure {
                channel,
                key,
                value,
            } => h.update([0xa0 | channel, *key, *value]),
            Command::SystemExclusive { status, data } => {
                h.update([*status]);
                h.update((data.len() as u64).to_le_bytes());
                h.update(data);
            }
        }
    }
    h.finalize().into()
}
/// Use complete normalized records only when channel-local ordering is
/// sufficient: independent tracks, no SysEx, no forced releases, no
/// ambiguous simultaneous tempo values. Preserve raw notes for UI/score IDs.
/// No inferred total order between channels is claimed as original.
fn native_playback(
    song: &Song,
    clock: &crate::sheet_rhythm::NativeClock,
    tracks: &[Vec<native_normalization::PreparedEvent>],
    identities: &BTreeMap<u64, PreparedNoteIdentity>,
) -> Option<NativePlayback> {
    let mut owners = [None; 16];
    let mut orders = BTreeMap::<(u16, u64), u64>::new();
    let mut attacks = BTreeMap::<u64, (u16, u8, u64)>::new();
    let mut commands = Vec::new();
    let mut serial = 0u64;
    for (i, events) in tracks.iter().enumerate() {
        let track = u16::try_from(i).ok()?;
        for e in events {
            let channel = e.status & 15;
            if e.status >= 0xf0 {
                return None;
            }
            if owners[channel as usize]
                .replace(track)
                .is_some_and(|old| old != track)
            {
                return None;
            }
            if orders.insert((track, e.id), serial).is_some() {
                return None;
            }
            if e.attack() {
                if attacks.insert(e.id, (track, channel, serial)).is_some() {
                    return None;
                }
            } else if !e.release() {
                let command = match e.status & 0xf0 {
                    0xc0 => Command::Program {
                        channel,
                        program: e.data,
                    },
                    0xb0 => Command::Controller {
                        channel,
                        controller: e.data,
                        value: e.velocity,
                    },
                    0xe0 => Command::PitchBend {
                        channel,
                        value: i16::from(e.data) + 128 * i16::from(e.velocity) - 8192,
                    },
                    0xd0 => Command::ChannelPressure {
                        channel,
                        value: e.data,
                    },
                    0xa0 => Command::KeyPressure {
                        channel,
                        key: e.data,
                        value: e.velocity,
                    },
                    _ => return None,
                };
                let at = clock.micros(e.tick) as f64 / 1e6;
                if at > song.duration + 1e-6 {
                    return None;
                }
                commands.push(TimedCommand {
                    at,
                    track,
                    command,
                    source_order: Some(serial),
                });
            }
            serial = serial.checked_add(1)?;
        }
    }
    let mut changed = false;
    let mut notes = Vec::with_capacity(song.notes.len());
    for n in &song.notes {
        let (raw_id, raw_off) = n.source_order?;
        let identity = identities.get(&raw_id)?;
        let (track, channel, on) = attacks.remove(&raw_id)?;
        if track != identity.track {
            return None;
        }
        let release = identity.release?;
        let off = *orders.get(&(track, release))?;
        let start = clock.micros(identity.start_tick) as f64 / 1e6;
        let end = clock.micros(identity.end_tick) as f64 / 1e6;
        if end < start || end > song.duration + 1e-6 {
            return None;
        }
        changed |= channel != n.channel || Some(release) != raw_off;
        notes.push(Note {
            track,
            channel,
            start,
            end,
            source_order: Some((on, Some(off))),
            ..n.clone()
        });
    }
    if !attacks.is_empty() || !changed {
        return None;
    }
    commands.sort_by(|a, b| {
        a.at.total_cmp(&b.at)
            .then(a.source_order.cmp(&b.source_order))
    });
    Some(NativePlayback {
        source: playback_fingerprint(song),
        verified_owner: std::sync::Mutex::new(std::sync::Weak::new()),
        notes,
        commands,
        tracks: u16::try_from(tracks.len()).ok()?,
    })
}

fn prepared_programs(tracks: &[Vec<native_normalization::PreparedEvent>]) -> BTreeMap<u16, u8> {
    let mut result = BTreeMap::new();
    for (i, events) in tracks.iter().enumerate() {
        let mut program = 0;
        for e in events {
            if e.status & 0xf0 == 0xc0 {
                program = e.data;
            }
            if e.attack() {
                result.insert(i as u16, program);
                break;
            }
        }
    }
    result
}

fn native_source_times(
    song: &Song,
    score: &ScoreTiming,
    pairs: &[(u16, native_pairing::Paired)],
    normalized: BTreeMap<u64, PreparedNoteIdentity>,
    meter_order_exact: bool,
    tempo_order_exact: bool,
    prepared: Option<&[Vec<native_normalization::PreparedEvent>]>,
) -> Option<NativeSourceTimes> {
    if pairs.len() != song.notes.len() || pairs.len() != score.notes.len() {
        return None;
    }
    let clock = crate::sheet_rhythm::NativeClock::new(score)?;
    let indexed = song
        .notes
        .iter()
        .filter_map(|n| Some((n.source_order?.0, n)))
        .collect::<BTreeMap<_, _>>();
    if indexed.len() != song.notes.len() {
        return None;
    }
    let mut times = BTreeMap::new();
    for &(track, ref paired) in pairs {
        let a = paired.attack;
        let n = indexed.get(&a.order)?;
        if n.source_order != Some((a.order, paired.release))
            || (n.track, n.channel, n.pitch, n.velocity) != (track, a.channel, a.pitch, a.velocity)
        {
            return None;
        }
        let prepared = normalized.get(&a.order)?;
        let start = i64::try_from(clock.micros(a.tick)).ok()?;
        let end = i64::try_from(clock.micros(prepared.end_tick)).ok()?;
        // The raw Song is the playback transport. Native learning/notation
        // may shorten or change releases, but must not extend that transport.
        if end < start
            || ((prepared.release.is_none() || prepared.end_tick != paired.end_tick)
                && end > (song.duration * 1e6).round() as i64)
        {
            return None;
        }
        if times.insert(a.order, (start, end)).is_some() {
            return None;
        }
    }
    let anchor_ticks = if meter_order_exact {
        normalized
            .values()
            .map(|n| n.end_tick)
            .max()
            .and_then(|end| {
                crate::native_parts_markup::measure_boundaries(score.ppq, &score.meters, end)
            })
    } else {
        None
    };
    let native_span_us = anchor_ticks.as_ref().and_then(|ticks| {
        let first = times.values().map(|&(start, _)| start).min()?;
        let last = i64::try_from(clock.micros(u64::from(*ticks.last()?))).ok()?;
        (last >= first).then_some((first, last))
    });
    let prepared =
        prepared.filter(|tr| native_program_projection(tr, pairs).as_ref() == Some(&normalized));
    let prepared_programs = prepared.map_or_else(BTreeMap::new, prepared_programs);
    let playback = if tempo_order_exact {
        prepared.and_then(|tr| native_playback(song, &clock, tr, &normalized))
    } else {
        None
    };
    Some(std::sync::Arc::new(NativeTimes {
        times,
        normalized,
        anchor_ticks,
        native_span_us,
        prepared_programs,
        playback,
    }))
}

/// Parse notation and the independently paired source records in one pass
/// over the same normalized bytes as the playback Song.
pub(crate) fn score_timing_with_native(
    bytes: &[u8],
    song: &Song,
) -> Result<(Option<ScoreTiming>, Option<NativeSourceTimes>), MidiError> {
    let (division, tracks, final_tick, events) = parse_events(bytes, false)?;
    let pairs = match division {
        // Independent format-2 patterns contain synthetic boundary records.
        // Never authenticate them as the original format-0/1 normalization.
        TimeDivision::Ppqn(_) if !events.iter().any(|e| matches!(e.kind, Kind::PatternEnd)) => {
            native_source_pairs(&events, tracks)
        }
        _ => None,
    };
    let prepared = pairs
        .as_ref()
        .and_then(|_| native_prepared_events(&events, tracks));
    let normalized = pairs.as_ref().and_then(|pairs| {
        if let Some(layout) = native_prepared_layout(&events, tracks) {
            pairs
                .iter()
                .map(|(track, p)| {
                    Some((
                        p.attack.order,
                        PreparedNoteIdentity {
                            track: *layout.get(&(*track, p.attack.channel))?,
                            start_tick: p.attack.tick,
                            end_tick: p.end_tick,
                            release: p.release,
                        },
                    ))
                })
                .collect()
        } else {
            native_program_projection(prepared.as_deref()?, pairs)
        }
    });
    // Normalized track scan order for conflicting same-tick signatures
    // is not yet reproduced: decline anchor imports for those files.
    let mut previous_meter = None;
    let meter_order_exact = events.iter().all(|event| {
        if let Kind::Meter {
            numerator,
            denominator,
        } = event.kind
        {
            let current = (event.tick, numerator, denominator);
            let exact = previous_meter
                .is_none_or(|old: (u64, u8, u16)| old.0 != current.0 || old == current);
            previous_meter = Some(current);
            exact
        } else {
            true
        }
    });
    let mut previous_tempo = None;
    let tempo_order_exact = events.iter().all(|event| {
        if let Kind::Tempo(value) = event.kind {
            let current = (event.tick, value);
            let exact =
                previous_tempo.is_none_or(|old: (u64, u32)| old.0 != current.0 || old == current);
            previous_tempo = Some(current);
            exact
        } else {
            true
        }
    });
    let mut score = score_timing_events(division, final_tick, events)?;
    let times = pairs.as_ref().and_then(|p| {
        native_source_times(
            song,
            score.as_ref()?,
            p,
            normalized?,
            meter_order_exact,
            tempo_order_exact,
            prepared.as_deref(),
        )
    });
    // Render-only projection of the native prepared endings. Keep raw
    // source_order unchanged for all cross-references to the playback Song.
    if let (Some(score), Some(times)) = (&mut score, &times) {
        let mut changed = false;
        for note in &mut score.notes {
            if let Some(prepared) = times.normalized.get(&note.source_order.0) {
                changed |= note.end_tick != prepared.end_tick;
                note.end_tick = prepared.end_tick;
            }
        }
        if changed {
            score.rebuild_note_indexes();
        }
    }
    Ok((score, times))
}

/// Preserve note positions, tempo changes, and meters in their native SMF
/// timebase. Returns `None` for SMPTE files, whose ticks do not represent beats.
#[cfg(test)]
pub fn score_timing(bytes: &[u8]) -> Result<Option<ScoreTiming>, MidiError> {
    let (division, _tracks, final_tick, events) = parse_events(bytes, false)?;
    score_timing_events(division, final_tick, events)
}

/// Rewrite only selected note identities in a PPQN sequence. Preserve the
/// original timing, track/channel, commands and recognized metadata of every
/// other event. Sequential SMF patterns are refused rather than flattened.
#[derive(Default)]
pub(crate) struct ScoreMetaEdits {
    pub meters: Option<Vec<(u64, u8, u8)>>,
    pub keys: Option<Vec<(u64, i8)>>,
    pub commands: Vec<ScoreCommandEdit>,
    /// Move one source track/channel onto an unused melodic channel,
    /// copying channel-wide automation at its exact original event order.
    pub route: Option<(u16, u8, u8)>,
}
#[derive(Clone, Debug)]
pub(crate) struct ScoreChannelEvent {
    pub track: u16,
    pub tick: u64,
    pub order: u64,
    pub command: Command,
}
#[derive(Clone, Debug)]
pub(crate) struct ScoreCommandEdit {
    pub old: Option<u64>,
    pub new: Option<(u16, u64, Command)>,
}
pub(crate) fn score_channel_events(bytes: &[u8]) -> Result<Vec<ScoreChannelEvent>, MidiError> {
    let (_, _, _, events) = parse_events(bytes, false)?;
    Ok(events
        .into_iter()
        .filter_map(|e| match e.kind {
            Kind::Command { track, command }
                if crate::instrument_program::channel_of(&command).is_some() =>
            {
                Some(ScoreChannelEvent {
                    track,
                    tick: e.tick,
                    order: e.order,
                    command,
                })
            }
            _ => None,
        })
        .collect())
}
fn encode_channel_command(command: &Command) -> Option<Vec<u8>> {
    use Command::*;
    let ch = crate::instrument_program::channel_of(command)?;
    if ch > 15 {
        return None;
    }
    Some(match *command {
        Program { program, .. } if program < 128 => vec![0xc0 | ch, program],
        Controller {
            controller, value, ..
        } if controller < 128 && value < 128 => vec![0xb0 | ch, controller, value],
        PitchBend { value, .. } if (-8192..=8191).contains(&value) => {
            let v = (i32::from(value) + 8192) as u16;
            vec![0xe0 | ch, (v & 127) as u8, (v >> 7) as u8]
        }
        KeyPressure { key, value, .. } if key < 128 && value < 128 => vec![0xa0 | ch, key, value],
        ChannelPressure { value, .. } if value < 128 => vec![0xd0 | ch, value],
        _ => return None,
    })
}
pub(crate) fn edit_score_notes(
    bytes: &[u8],
    removed: &BTreeSet<u64>,
    added: &[(u16, u8, u64, u64, u8, u8)],
    tempo_ratio: Option<(u32, u32)>,
    meta_edits: Option<&ScoreMetaEdits>,
) -> Result<Vec<u8>, MidiError> {
    let (division, tracks, final_tick, events) = parse_events(bytes, false)?;
    let ppq = division.ppqn();
    if ppq == 0 || events.iter().any(|e| matches!(e.kind, Kind::PatternEnd)) {
        return Err(MidiError("Format MIDI non modifiable".into()));
    }
    fn vlq(mut n: u64, out: &mut Vec<u8>) -> Result<(), MidiError> {
        if n > 0x0fff_ffff {
            return Err(MidiError("Delta MIDI trop grand".into()));
        }
        let mut b = [0; 4];
        let mut i = 3;
        b[i] = (n & 127) as u8;
        n >>= 7;
        while n > 0 {
            i -= 1;
            b[i] = (n & 127) as u8 | 128;
            n >>= 7;
        }
        out.extend_from_slice(&b[i..]);
        Ok(())
    }
    fn meta(kind: u8, b: &[u8]) -> Result<Vec<u8>, MidiError> {
        let mut v = vec![255, kind];
        vlq(b.len() as u64, &mut v)?;
        v.extend_from_slice(b);
        Ok(v)
    }
    let route = meta_edits.and_then(|m| m.route);
    if let Some((track, old, new)) = route {
        if old == 9
            || new == 9
            || new > 15
            || old == new
            || track >= tracks
            || !removed.is_empty()
            || !added.is_empty()
            || tempo_ratio.is_some()
            || meta_edits
                .is_some_and(|m| m.keys.is_some() || m.meters.is_some() || !m.commands.is_empty())
        {
            return Err(MidiError("Canal MIDI non disponible".into()));
        }
        let channel = |e: &Event| match &e.kind {
            Kind::On { channel, .. } | Kind::Off { channel, .. } => Some(*channel),
            Kind::Command { command, .. } => crate::instrument_program::channel_of(command),
            _ => None,
        };
        if events.iter().any(|e| channel(e) == Some(new))
            || !events
                .iter()
                .any(|e| matches!(e.kind,Kind::On{track:t,channel:c,..} if t==track&&c==old))
        {
            return Err(MidiError("Canal MIDI non disponible".into()));
        }
    }
    let before = score_timing_events(division, final_tick, events.clone())?
        .ok_or_else(|| MidiError("Format MIDI non modifiable".into()))?;
    let velocity: BTreeMap<u64, u8> = events
        .iter()
        .filter_map(|e| match e.kind {
            Kind::On { velocity, .. } => Some((e.order, velocity)),
            _ => None,
        })
        .collect();
    let mut expected = before
        .notes
        .iter()
        .filter(|n| !removed.contains(&n.source_order.0))
        .map(|n| {
            (
                n.track,
                n.channel,
                n.start_tick,
                n.end_tick,
                n.pitch,
                velocity[&n.source_order.0],
            )
        })
        .collect::<Vec<_>>();
    if let Some((track, old, new)) = route {
        for note in &mut expected {
            if (note.0, note.1) == (track, old) {
                note.1 = new;
            }
        }
    }
    expected.extend_from_slice(added);
    expected.sort_unstable();
    // Keep the original raw chunks. In particular, unedited tracks are
    // byte-identical and proprietary metadata and fragmented SysEx survive.
    let scale = |us: u32| -> u32 {
        tempo_ratio.map_or(us, |(old, new)| {
            ((u64::from(us) * u64::from(old) / u64::from(new)).clamp(1, 0xff_ffff)) as u32
        })
    };
    let has_initial_tempo = events
        .iter()
        .any(|e| e.tick == 0 && matches!(e.kind, Kind::Tempo(_)));
    let mut note_orders = vec![Vec::<(u64, u64, u8, u8, bool)>::new(); usize::from(tracks)];
    for event in &events {
        let (track, ch, pitch, on) = match event.kind {
            Kind::On {
                track,
                channel,
                pitch,
                ..
            } => (track, channel, pitch, true),
            Kind::Off {
                track,
                channel,
                pitch,
            } => (track, channel, pitch, false),
            _ => continue,
        };
        note_orders[usize::from(track)].push((event.order, event.tick, ch, pitch, on));
    }
    for list in &mut note_orders {
        list.sort_unstable_by_key(|n| n.0);
    }
    let mut replacements = BTreeMap::<u64, (u8, Option<u8>)>::new();
    let mut candidates = BTreeMap::<(u16, u8, u64, u64, u8), Vec<(u64, u64)>>::new();
    for n in &before.notes {
        if removed.contains(&n.source_order.0)
            && let Some(off) = n.source_order.1
            && removed.contains(&off)
        {
            candidates
                .entry((n.track, n.channel, n.start_tick, n.end_tick, n.pitch))
                .or_default()
                .push((n.source_order.0, off));
        }
    }
    let mut additions = vec![Vec::new(); usize::from(tracks)];
    for &(track, ch, start, end, pitch, vel) in added {
        let list = additions
            .get_mut(usize::from(track))
            .ok_or_else(|| MidiError("Piste inconnue".into()))?;
        if ch > 15 || pitch > 127 || vel == 0 || vel > 127 || start >= end {
            return Err(MidiError("Note MIDI invalide".into()));
        }
        if let Some((on, off)) = candidates
            .get_mut(&(track, ch, start, end, pitch))
            .and_then(Vec::pop)
        {
            replacements.insert(on, (pitch, Some(vel)));
            replacements.insert(off, (pitch, None));
        } else {
            list.push((start, 1, vec![0x90 | ch, pitch, vel]));
            list.push((end, 0, vec![0x80 | ch, pitch, 0]));
        }
    }
    // Identity mapping is obtained from the same parsed event stream,
    // not reconstructed from rounded seconds or note order.
    let mut command_orders = vec![Vec::<(u64, u64, Vec<u8>)>::new(); usize::from(tracks)];
    for event in &events {
        if let Kind::Command { track, command } = &event.kind
            && let Some(data) = encode_channel_command(command)
        {
            command_orders[usize::from(*track)].push((event.order, event.tick, data));
        }
    }
    for list in &mut command_orders {
        list.sort_unstable_by_key(|e| e.0);
    }
    let command_index: BTreeMap<_, _> = command_orders
        .iter()
        .enumerate()
        .flat_map(|(track, events)| events.iter().map(move |e| (e.0, (track, e))))
        .collect();
    let mut cmd_remove = BTreeMap::new();
    let mut cmd_add = vec![Vec::<(u64, Vec<u8>)>::new(); usize::from(tracks)];
    if let Some(edits) = meta_edits {
        for edit in &edits.commands {
            let old = if let Some(id) = edit.old {
                let Some(&(track, event)) = command_index.get(&id) else {
                    return Err(MidiError("Événement MIDI inconnu".into()));
                };
                if cmd_remove.contains_key(&id) {
                    return Err(MidiError("Événement MIDI inconnu".into()));
                }
                Some((track, event))
            } else {
                None
            };
            let new = edit
                .new
                .as_ref()
                .map(|(track, tick, c)| {
                    let data = encode_channel_command(c)
                        .ok_or_else(|| MidiError("Valeur MIDI hors plage".into()))?;
                    if usize::from(*track) >= usize::from(tracks) {
                        return Err(MidiError("Piste inconnue".into()));
                    }
                    Ok((usize::from(*track), *tick, data))
                })
                .transpose()?;
            if let Some((track, event)) = old {
                if let Some((t, tick, data)) = &new
                    && *t == track
                    && *tick == event.1
                {
                    cmd_remove.insert(event.0, Some(data.clone()));
                    continue;
                }
                cmd_remove.insert(event.0, None);
            }
            if let Some((t, tick, data)) = new {
                cmd_add[t].push((tick, data));
            }
        }
    }
    let bytes = smf_payload(bytes)?;
    let mut r = Reader::new(bytes);
    r.take(4)?;
    let header_len = r.be32()? as usize;
    r.take(header_len)?;
    let mut smf = bytes[..r.pos].to_vec();
    let mut track = 0usize;
    while track < usize::from(tracks) {
        let chunk = r.pos;
        let tag = r.take(4)?;
        let len = r.be32()? as usize;
        let data = r.take(len)?;
        if tag != b"MTrk" {
            smf.extend_from_slice(&bytes[chunk..r.pos]);
            continue;
        }
        let orders = &note_orders[track];
        let need_notes = orders.iter().any(|n| removed.contains(&n.0))
            || !additions[track].is_empty()
            || route.is_some_and(|(t, old, _)| {
                usize::from(t) == track && orders.iter().any(|n| n.2 == old)
            });
        let need_commands = command_orders[track]
            .iter()
            .any(|e| cmd_remove.contains_key(&e.0))
            || !cmd_add[track].is_empty();
        if !need_notes && !need_commands && tempo_ratio.is_none() && meta_edits.is_none() {
            smf.extend_from_slice(&bytes[chunk..r.pos]);
            track += 1;
            continue;
        }
        let mut reader = Reader::new(data);
        let mut raw = Vec::<(u64, u64, Vec<u8>)>::new();
        let mut order = 1u64;
        let mut ticks = 0u64;
        let mut running = 0u8;
        let mut note_index = 0usize;
        let mut command_index = 0usize;
        let mut eot = None;
        let mut changed = need_notes || need_commands;
        if track == 0 && tempo_ratio.is_some() && !has_initial_tempo {
            raw.push((0, 0, meta(81, &scale(500_000).to_be_bytes()[1..])?));
            changed = true;
        }
        if track == 0
            && let Some(edits) = meta_edits
        {
            if let Some(meters) = &edits.meters {
                for &(tick, n, d) in meters {
                    raw.push((tick, 0, meta(88, &[n, d.trailing_zeros() as u8, 24, 8])?));
                }
                changed = true;
            }
            if let Some(keys) = &edits.keys {
                for &(tick, k) in keys {
                    raw.push((tick, 0, meta(89, &[k as u8, 0])?));
                }
                changed = true;
            }
        }
        while reader.pos < data.len() {
            ticks = ticks
                .checked_add(u64::from(reader.var()?))
                .ok_or_else(|| MidiError("Temps MIDI dépassé".into()))?;
            let mut status = reader.byte()?;
            if status < 0x80 {
                if running == 0 {
                    return Err(MidiError("Statut MIDI manquant".into()));
                }
                reader.pos -= 1;
                status = running;
            } else if status < 0xf0 {
                running = status;
            } else if status < 0xf8 {
                running = 0;
            }
            let body_start = reader.pos;
            let mut replace = None;
            let mut copy = None;
            let mut skip = false;
            match status {
                0xff => {
                    let id = reader.byte()?;
                    let size = reader.var()? as usize;
                    let payload = reader.take(size)?;
                    if id == 47 {
                        eot = Some((ticks, reader.pos));
                        break;
                    }
                    if (id == 88 && meta_edits.is_some_and(|e| e.meters.is_some()))
                        || (id == 89 && meta_edits.is_some_and(|e| e.keys.is_some()))
                    {
                        skip = true;
                        changed = true;
                    }
                    if id == 81 && size == 3 && tempo_ratio.is_some() {
                        let us = u32::from_be_bytes([0, payload[0], payload[1], payload[2]]);
                        if us > 0 {
                            replace = Some(meta(81, &scale(us).to_be_bytes()[1..])?);
                            changed = true;
                        }
                    }
                }
                0xf0 | 0xf7 => {
                    let size = reader.var()? as usize;
                    reader.take(size)?;
                }
                0xf1 | 0xf3 => {
                    reader.take(1)?;
                }
                0xf2 => {
                    reader.take(2)?;
                }
                0xf6 | 0xf8..=0xfe => {}
                0x80..=0xef => {
                    let kind = status & 0xf0;
                    let p = reader.byte()?;
                    let v = if matches!(kind, 0xc0 | 0xd0) {
                        0
                    } else {
                        reader.byte()?
                    };
                    if matches!(kind, 0x80 | 0x90) {
                        let Some(&(id, t, ch, pitch, on)) = orders.get(note_index) else {
                            return Err(MidiError("Identité MIDI incohérente".into()));
                        };
                        note_index += 1;
                        if (t, ch, pitch, on) != (ticks, status & 15, p, kind == 0x90 && v > 0) {
                            return Err(MidiError("Identité MIDI incohérente".into()));
                        }
                        if let Some(&(pitch, velocity)) = replacements.get(&id) {
                            replace = Some(vec![status, pitch, velocity.unwrap_or(v)]);
                        } else {
                            skip = removed.contains(&id);
                        }
                        if let Some((t, old, new)) = route
                            && usize::from(t) == track
                            && ch == old
                        {
                            replace = Some(vec![kind | new, p, v]);
                        }
                    } else {
                        let Some((id, t, original)) = command_orders[track].get(command_index)
                        else {
                            return Err(MidiError("Identité MIDI incohérente".into()));
                        };
                        command_index += 1;
                        let mut data = vec![status, p];
                        if !matches!(kind, 0xc0 | 0xd0) {
                            data.push(v);
                        }
                        if *t != ticks || *original != data {
                            return Err(MidiError("Identité MIDI incohérente".into()));
                        }
                        if let Some((_, old, new)) = route
                            && status & 15 == old
                        {
                            let mut duplicated = data.clone();
                            duplicated[0] = kind | new;
                            copy = Some(duplicated);
                            changed = true;
                        }
                        if let Some(edit) = cmd_remove.get(id) {
                            if let Some(data) = edit {
                                replace = Some(data.clone());
                            } else {
                                skip = true;
                            }
                        }
                    }
                }
                _ => return Err(MidiError("Statut MIDI invalide".into())),
            }
            if !skip {
                let payload = replace.unwrap_or_else(|| {
                    let mut b = vec![status];
                    b.extend_from_slice(&data[body_start..reader.pos]);
                    b
                });
                raw.push((ticks, order, payload));
                if let Some(duplicated) = copy {
                    raw.push((ticks, order, duplicated));
                }
            }
            order += 1;
        }
        if note_index != orders.len() || command_index != command_orders[track].len() {
            return Err(MidiError("Identité MIDI incohérente".into()));
        }
        if !changed {
            smf.extend_from_slice(&bytes[chunk..r.pos]);
            track += 1;
            continue;
        }
        // New automation events apply before notes at the same tick.
        // Existing events retain relative order, including program changes.
        for (tick, data) in cmd_add[track].drain(..) {
            raw.push((tick, 0, data));
        }
        for (tick, priority, payload) in additions[track].drain(..) {
            raw.push((tick, order + priority, payload));
        }
        raw.sort_by_key(|e| (e.0, e.1));
        let mut output = Vec::new();
        let mut last = 0u64;
        for (tick, _, payload) in raw {
            vlq(tick - last, &mut output)?;
            output.extend(payload);
            last = tick;
        }
        let end = eot.map_or(ticks, |e| e.0).max(last);
        vlq(end - last, &mut output)?;
        output.extend([255, 47, 0]);
        if let Some((_, pos)) = eot {
            output.extend_from_slice(&data[pos..]);
        }
        smf.extend(b"MTrk");
        smf.extend((output.len() as u32).to_be_bytes());
        smf.extend(output);
        track += 1;
    }
    smf.extend_from_slice(&bytes[r.pos..]);
    let (d, _, end, events) = parse_events(&smf, false)?;
    let velocity: BTreeMap<u64, u8> = events
        .iter()
        .filter_map(|e| match e.kind {
            Kind::On { velocity, .. } => Some((e.order, velocity)),
            _ => None,
        })
        .collect();
    let mut expected_commands = Vec::new();
    for (track, list) in command_orders.iter().enumerate() {
        for (id, tick, data) in list {
            match cmd_remove.get(id) {
                Some(Some(new)) => expected_commands.push((track as u16, *tick, new.clone())),
                Some(None) => {}
                None => expected_commands.push((track as u16, *tick, data.clone())),
            }
        }
    }
    if let Some((_, old, new)) = route {
        let duplicates = expected_commands
            .iter()
            .filter(|(_, _, data)| data[0] & 15 == old)
            .map(|(track, tick, data)| {
                let mut data = data.clone();
                data[0] = (data[0] & 0xf0) | new;
                (*track, *tick, data)
            })
            .collect::<Vec<_>>();
        expected_commands.extend(duplicates);
    }
    if let Some(edits) = meta_edits {
        for edit in &edits.commands {
            if let Some((track, tick, c)) = &edit.new
                && !edit
                    .old
                    .is_some_and(|id| cmd_remove.get(&id).is_some_and(Option::is_some))
            {
                expected_commands.push((*track, *tick, encode_channel_command(c).unwrap()));
            }
        }
    }
    let mut actual_commands = events
        .iter()
        .filter_map(|e| match &e.kind {
            Kind::Command { track, command } => {
                encode_channel_command(command).map(|v| (*track, e.tick, v))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    expected_commands.sort_unstable();
    actual_commands.sort_unstable();
    if expected_commands != actual_commands {
        return Err(MidiError("Identité MIDI incohérente".into()));
    }
    let timing = score_timing_events(d, end, events)?
        .ok_or_else(|| MidiError("Format MIDI non modifiable".into()))?;
    let mut actual = timing
        .notes
        .iter()
        .map(|n| {
            (
                n.track,
                n.channel,
                n.start_tick,
                n.end_tick,
                n.pitch,
                velocity[&n.source_order.0],
            )
        })
        .collect::<Vec<_>>();
    actual.sort_unstable();
    if actual != expected {
        return Err(MidiError(
            "Chevauchement MIDI ambigu : modification refusée".into(),
        ));
    }
    Ok(smf)
}

fn score_timing_events(
    division: TimeDivision,
    final_tick: u64,
    events: Vec<Event>,
) -> Result<Option<ScoreTiming>, MidiError> {
    let TimeDivision::Ppqn(ppq) = division else {
        return Ok(None);
    };
    let mut active: HashMap<(u16, u8, u8), VecDeque<TimedScoreAttack>> = HashMap::new();
    let mut pending_notation_lane = HashMap::<u16, NotationLane>::new();
    let mut notes = Vec::new();
    let mut tempos = vec![TempoPoint {
        tick: 0,
        microseconds_per_quarter: 500_000,
    }];
    let mut meters = vec![MeterPoint {
        tick: 0,
        numerator: 4,
        denominator: 4,
    }];
    let mut key_signatures = Vec::new();
    let mut notation_key_signatures = Vec::new();
    for event in events {
        match event.kind {
            Kind::PatternEnd => {
                for ((track, channel, pitch), queue) in active.drain() {
                    for attack in queue {
                        notes.push(ScoreNoteTiming {
                            pitch,
                            channel,
                            track,
                            start_tick: attack.start_tick,
                            end_tick: event.tick.max(attack.start_tick),
                            source_order: (attack.source_order, Some(event.order)),
                            notation_lane: attack.notation_lane,
                        });
                    }
                }
                pending_notation_lane.clear();
            }
            Kind::On {
                track,
                channel,
                pitch,
                velocity,
            } if velocity > 0 => active
                .entry((track, channel, pitch))
                .or_default()
                .push_back(TimedScoreAttack {
                    start_tick: event.tick,
                    source_order: event.order,
                    notation_lane: pending_notation_lane.remove(&track),
                }),
            Kind::NotationLane { track, lane } => {
                pending_notation_lane.insert(track, lane);
            }
            Kind::NotationKeySignature {
                part_id,
                staff,
                key_signature,
                key_shape,
                cancel_fifths,
                cancel_location,
            } => notation_key_signatures.push(NotationKeySignaturePoint {
                tick: event.tick,
                part_id,
                staff,
                key_signature,
                key_shape,
                cancel_fifths,
                cancel_location,
                source_order: event.order,
            }),
            Kind::On {
                track,
                channel,
                pitch,
                ..
            }
            | Kind::Off {
                track,
                channel,
                pitch,
            } => {
                if let Some(queue) = active.get_mut(&(track, channel, pitch))
                    && let Some(attack) = queue.pop_front()
                {
                    notes.push(ScoreNoteTiming {
                        pitch,
                        channel,
                        track,
                        start_tick: attack.start_tick,
                        end_tick: event.tick.max(attack.start_tick),
                        source_order: (attack.source_order, Some(event.order)),
                        notation_lane: attack.notation_lane,
                    });
                }
            }
            Kind::Tempo(microseconds_per_quarter) => {
                let point = TempoPoint {
                    tick: event.tick,
                    microseconds_per_quarter,
                };
                if let Some(previous) = tempos.last_mut().filter(|p| p.tick == event.tick) {
                    *previous = point;
                } else {
                    tempos.push(point);
                }
            }
            Kind::Meter {
                numerator,
                denominator,
            } => {
                let point = MeterPoint {
                    tick: event.tick,
                    numerator,
                    denominator,
                };
                if let Some(previous) = meters.last_mut().filter(|p| p.tick == event.tick) {
                    *previous = point;
                } else {
                    meters.push(point);
                }
            }
            Kind::KeySignature {
                track,
                sharps_flats,
                minor,
            } => key_signatures.push(KeySignaturePoint {
                tick: event.tick,
                track,
                sharps_flats,
                minor,
                source_order: event.order,
            }),
            _ => {}
        }
    }
    for ((track, channel, pitch), queue) in active {
        for attack in queue {
            notes.push(ScoreNoteTiming {
                pitch,
                channel,
                track,
                start_tick: attack.start_tick,
                end_tick: final_tick.max(attack.start_tick),
                source_order: (attack.source_order, None),
                notation_lane: attack.notation_lane,
            });
        }
    }
    notes.sort_by_key(|note| (note.start_tick, note.source_order.0));
    let mut latest_end = 0;
    let note_prefix_max_end = notes
        .iter()
        .map(|note| {
            latest_end = latest_end.max(note.end_tick);
            latest_end
        })
        .collect();
    let rests = global_silence_ranges(&notes);
    Ok(Some(ScoreTiming {
        ppq,
        notes,
        note_prefix_max_end,
        rests,
        tempos,
        meters,
        key_signatures,
        notation_key_signatures,
    }))
}

#[cfg(test)]
mod tests;
