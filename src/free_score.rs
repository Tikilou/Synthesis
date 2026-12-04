// SPDX-License-Identifier: AGPL-3.0-only
use crate::free_score_capture as capture;
use crate::free_score_notation as nt;
use crate::persistence::Snapshot;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) const VOICES: usize = 4;
pub(crate) const MAX_CHORD: usize = 16;
pub(crate) const MAX_NOTES: usize = 20_000;
const HISTORY: usize = 64;
/// Durations offered by the legacy OSD1 grid, in sixteenths.
const V1_DURATIONS: [u32; 8] = [1, 2, 3, 4, 6, 8, 12, 16];
/// Legacy OSD1 grid: sixteenth slot -> (sixteenths, pitch -> velocity).
type V1Slots = BTreeMap<u32, (u32, BTreeMap<u8, u8>)>;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct Chord {
    pub duration: u32,
    pub pitches: BTreeMap<u8, u8>,
    /// Pitches also present in the contiguous following chord of the same
    /// voice are tied to it.
    pub tie: bool,
    /// Pitches written with their alternative enharmonic spelling.
    pub flip: BTreeSet<u8>,
}

/// The performance is independent of the quantized notation. Share its
/// bytes across undo snapshots, and persist the original MIDI with the score.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourcePerformance {
    pub midi: Vec<u8>,
    pub original: Option<Vec<u8>>,
    baseline: String,
}
const MAX_SOURCE_MIDI: usize = 2 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PlaybackMode {
    #[default]
    Auto,
    Original,
    Notation,
}
pub(crate) type Voices = [BTreeMap<u32, Chord>; VOICES];
pub(crate) type TrackId = (u16, u8);
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct ScoreTrack {
    pub voices: Voices,
    pub muted: bool,
    /// Original source channel if the working track was isolated.
    pub reference_channel: Option<u8>,
}
const MAX_SCORE_TRACKS: usize = 256;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Score {
    /// Voice index = staff * 2 + voice; staff 0 is the treble staff.
    pub voices: [BTreeMap<u32, Chord>; VOICES],
    pub bpm: u32,
    pub measures: u16,
    pub times: BTreeMap<u16, (u8, u8)>,
    pub keys: BTreeMap<u16, i8>,
    pub source: Option<Arc<SourcePerformance>>,
    pub tracks: BTreeMap<TrackId, ScoreTrack>,
    pub active_track: Option<TrackId>,
}

impl Default for Score {
    fn default() -> Self {
        Self {
            voices: Default::default(),
            bpm: 100,
            measures: nt::DEFAULT_MEASURES as u16,
            times: BTreeMap::from([(0, (4, 4))]),
            keys: BTreeMap::from([(0, 0)]),
            source: None,
            tracks: BTreeMap::new(),
            active_track: None,
        }
    }
}

pub(crate) fn staff_for(pitch: u8) -> usize {
    usize::from(pitch < 60)
}

impl Score {
    pub(crate) fn switch_track(&mut self, id: TrackId) -> bool {
        if self.active_track == Some(id) {
            return true;
        }
        if !self.tracks.contains_key(&id) {
            return false;
        }
        if let Some(old) = self.active_track {
            self.tracks.get_mut(&old).expect("active track").voices =
                std::mem::take(&mut self.voices);
        }
        self.voices = std::mem::take(&mut self.tracks.get_mut(&id).unwrap().voices);
        self.active_track = Some(id);
        true
    }
    pub(crate) fn track_voices(&self, id: TrackId) -> Option<&Voices> {
        if self.active_track == Some(id) {
            Some(&self.voices)
        } else {
            self.tracks.get(&id).map(|t| &t.voices)
        }
    }
    pub(crate) fn track_score(&self, id: TrackId) -> Option<Self> {
        Some(Self {
            voices: self.track_voices(id)?.clone(),
            bpm: self.bpm,
            measures: self.measures,
            times: self.times.clone(),
            keys: self.keys.clone(),
            ..Self::default()
        })
    }
    pub(crate) fn normalized_eq(&self, other: &Self) -> bool {
        if self.active_track == other.active_track {
            return self == other;
        }
        let mut s = self.clone();
        if let Some(id) = other.active_track {
            s.switch_track(id);
        }
        &s == other
    }
    pub fn layout(&self) -> nt::Layout {
        nt::Layout::with_count(&self.times, &self.keys, usize::from(self.measures))
    }
    pub fn is_empty(&self) -> bool {
        self.voices.iter().all(BTreeMap::is_empty)
    }
    pub fn end(&self) -> u32 {
        self.voices
            .iter()
            .filter_map(|v| v.iter().next_back().map(|(&t, c)| t + c.duration))
            .max()
            .unwrap_or(0)
    }
    pub fn note_count(&self) -> usize {
        self.voices
            .iter()
            .flat_map(BTreeMap::values)
            .map(|c| c.pitches.len())
            .sum()
    }
    pub(crate) fn total_note_count(&self) -> usize {
        self.note_count()
            + self
                .tracks
                .values()
                .flat_map(|t| t.voices.iter())
                .flat_map(BTreeMap::values)
                .map(|c| c.pitches.len())
                .sum::<usize>()
    }
    pub fn chord_count(&self) -> usize {
        self.voices.iter().map(BTreeMap::len).sum()
    }
    /// True when `pitch` at `tick` continues a tie from the previous chord.
    pub fn tied_from_previous(&self, vi: usize, tick: u32, pitch: u8) -> bool {
        self.voices[vi]
            .range(..tick)
            .next_back()
            .is_some_and(|(&t, c)| {
                c.tie && t + c.duration == tick && c.pitches.contains_key(&pitch)
            })
    }
    /// The chord a tie from (`vi`, `tick`) reaches, when it exists.
    pub fn tie_target(&self, vi: usize, tick: u32) -> Option<(u32, &Chord)> {
        let c = self.voices[vi].get(&tick)?;
        let next = tick + c.duration;
        c.tie
            .then(|| self.voices[vi].get(&next).map(|n| (next, n)))
            .flatten()
            .filter(|(_, n)| n.pitches.keys().any(|p| c.pitches.contains_key(p)))
    }
    /// Clear a tie that no longer has a common pitch in its next chord.
    /// Only the edited onset and its immediate predecessor can be affected.
    fn prune_ties_near(&mut self, vi: usize, tick: u32) {
        let prev = self.voices[vi].range(..tick).next_back().map(|(&t, _)| t);
        for at in prev.into_iter().chain(std::iter::once(tick)) {
            if self.voices[vi].get(&at).is_some_and(|c| c.tie) && self.tie_target(vi, at).is_none()
            {
                self.voices[vi].get_mut(&at).unwrap().tie = false;
            }
        }
    }
    /// Whether a chord of `len` at `start` stays in its measure without
    /// overlapping another chord of the voice (a chord at `start` excepted).
    pub fn fits(&self, layout: &nt::Layout, vi: usize, start: u32, len: u32) -> bool {
        if len == 0 || start >= layout.end() {
            return false;
        }
        let m = layout.measure_of(start);
        if start + len > layout.start(m + 1) {
            return false;
        }
        let v = &self.voices[vi];
        v.range(..start)
            .next_back()
            .is_none_or(|(&t, c)| t + c.duration <= start)
            && v.range(start + 1..)
                .next()
                .is_none_or(|(&t, _)| t >= start + len)
    }
    /// Insert a note group of any length, split at barlines and into
    /// engravable values joined by ties.
    #[allow(clippy::too_many_arguments)]
    pub fn place(
        &mut self,
        layout: &nt::Layout,
        vi: usize,
        start: u32,
        len: u32,
        pitches: &BTreeMap<u8, u8>,
        flip: &BTreeSet<u8>,
        tie_end: bool,
    ) -> Result<(), &'static str> {
        if pitches.is_empty() || pitches.len() > MAX_CHORD {
            return Err("16 notes par accord au maximum");
        }
        let end = start.checked_add(len).ok_or("Durée invalide")?;
        if len == 0 || end > layout.end() {
            return Err("Au-delà de la dernière mesure");
        }
        let mut pieces = Vec::new();
        let mut at = start;
        while at < end {
            let m = layout.measure_of(at);
            let seg = end.min(layout.start(m + 1));
            for d in
                nt::split_note(at - layout.start(m), seg - at).ok_or("Durée non représentable")?
            {
                pieces.push((at, d));
                at += d;
            }
        }
        if pieces
            .iter()
            .any(|&(t, d)| self.voices[vi].contains_key(&t) || !self.fits(layout, vi, t, d))
        {
            return Err("Durée hors mesure ou chevauchement");
        }
        let last = pieces.len() - 1;
        for (i, (t, d)) in pieces.into_iter().enumerate() {
            self.voices[vi].insert(
                t,
                Chord {
                    duration: d,
                    pitches: pitches.clone(),
                    tie: i < last || tie_end,
                    flip: flip.clone(),
                },
            );
        }
        Ok(())
    }
    /// Remove everything sounding in [from, to) of a voice, keeping the
    /// parts of chords outside the range.
    pub fn clear_range(&mut self, layout: &nt::Layout, vi: usize, from: u32, to: u32) {
        let hit: Vec<_> = self.voices[vi]
            .range(..to)
            .filter(|&(&t, c)| t + c.duration > from)
            .map(|(&t, c)| (t, c.clone()))
            .collect();
        for (t, c) in hit {
            self.voices[vi].remove(&t);
            if t < from {
                let _ = self.place(layout, vi, t, from - t, &c.pitches, &c.flip, false);
            }
            if t + c.duration > to {
                let _ = self.place(
                    layout,
                    vi,
                    to,
                    t + c.duration - to,
                    &c.pitches,
                    &c.flip,
                    c.tie,
                );
            }
        }
    }
    /// Complete structural validation used for every decoded or imported score.
    pub fn valid(&self) -> bool {
        if !(20..=400).contains(&self.bpm)
            || !(nt::DEFAULT_MEASURES..=nt::MAX_MEASURES).contains(&usize::from(self.measures))
            || !self.times.contains_key(&0)
            || !self.keys.contains_key(&0)
            || self
                .times
                .iter()
                .any(|(&m, &(n, d))| m >= self.measures || !nt::valid_signature(n, d))
            || self
                .keys
                .iter()
                .any(|(&m, &k)| m >= self.measures || !(-7..=7).contains(&k))
            || self.note_count() > MAX_NOTES
        {
            return false;
        }
        if self.tracks.len() > MAX_SCORE_TRACKS
            || self.active_track.is_some() != !self.tracks.is_empty()
            || self.active_track.is_some_and(|id| {
                !self.tracks.contains_key(&id)
                    || self.tracks[&id].voices.iter().any(|v| !v.is_empty())
            })
            || self.tracks.keys().any(|&(_, ch)| ch > 15)
            || self.tracks.iter().any(|(&(_, ch), t)| {
                t.reference_channel
                    .is_some_and(|c| c >= 16 || c == ch || c == 9 || ch == 9)
            })
            || self
                .tracks
                .iter()
                .map(|(&(track, ch), t)| (track, t.reference_channel.unwrap_or(ch)))
                .collect::<BTreeSet<_>>()
                .len()
                != self.tracks.len()
            || self.total_note_count() > 200_000
            || self
                .tracks
                .keys()
                .any(|&id| Some(id) != self.active_track && !self.track_score(id).unwrap().valid())
        {
            return false;
        }
        let layout = self.layout();
        self.voices.iter().all(|v| {
            let mut end = 0;
            v.iter().all(|(&t, c)| {
                let m = layout.measure_of(t);
                let ok = t >= end
                    && t < layout.end()
                    && nt::value(c.duration).is_some()
                    && t + c.duration <= layout.start(m + 1)
                    && (1..=MAX_CHORD).contains(&c.pitches.len())
                    && c.pitches
                        .iter()
                        .all(|(&p, &v)| p <= 127 && (1..=127).contains(&v))
                    && c.flip.iter().all(|p| c.pitches.contains_key(p));
                end = t.saturating_add(c.duration);
                ok
            })
        })
    }
    fn encode(&self, out: &mut String) {
        self.encode_notation(out);
        self.encode_tracks(out, true);
        if let Some(source) = &self.source {
            let _ = writeln!(
                out,
                "source {} {}",
                source.baseline,
                STANDARD.encode(&source.midi)
            );
            if let Some(original) = &source.original {
                let _ = writeln!(out, "reference {}", STANDARD.encode(original));
            }
        }
        out.push_str("end\n");
    }
    fn encode_tracks(&self, out: &mut String, include_mute: bool) {
        if let Some((track, ch)) = self.active_track {
            let _ = writeln!(out, "active {track} {ch}");
        }
        for (&(track, ch), layer) in &self.tracks {
            let doc = Self {
                voices: layer.voices.clone(),
                bpm: self.bpm,
                measures: self.measures,
                times: self.times.clone(),
                keys: self.keys.clone(),
                ..Self::default()
            }
            .document();
            let _ = writeln!(
                out,
                "layer {track} {ch} {} {}",
                u8::from(include_mute && layer.muted),
                STANDARD.encode(doc)
            );
            if include_mute && let Some(reference) = layer.reference_channel {
                let _ = writeln!(out, "origin {track} {ch} {reference}");
            }
        }
    }
    fn encode_notation(&self, out: &mut String) {
        let _ = writeln!(out, "bpm {}", self.bpm);
        if usize::from(self.measures) != nt::DEFAULT_MEASURES {
            let _ = writeln!(out, "measures {}", self.measures);
        }
        for (m, (n, d)) in &self.times {
            let _ = writeln!(out, "time {m} {n} {d}");
        }
        for (m, k) in &self.keys {
            let _ = writeln!(out, "key {m} {k}");
        }
        for (vi, v) in self.voices.iter().enumerate() {
            for (t, c) in v {
                let _ = write!(
                    out,
                    "chord {vi} {t} {} {} {}",
                    c.duration,
                    u8::from(c.tie),
                    c.pitches.len()
                );
                for (p, vel) in &c.pitches {
                    let _ = write!(out, " {p} {vel} {}", u8::from(c.flip.contains(p)));
                }
                out.push('\n');
            }
        }
    }
    fn decode(lines: &mut std::str::Lines<'_>) -> Option<Self> {
        let mut s = Self {
            times: BTreeMap::new(),
            keys: BTreeMap::new(),
            ..Self::default()
        };
        let mut bpm = None;
        let mut measure_count = None;
        loop {
            let line = lines.next()?;
            let mut f = line.split(' ');
            match f.next()? {
                "end" => break,
                "bpm" if bpm.is_none() => bpm = Some(f.next()?.parse().ok()?),
                "measures" if measure_count.is_none() => {
                    let count = f.next()?.parse::<u16>().ok()?;
                    if !(nt::DEFAULT_MEASURES..=nt::MAX_MEASURES).contains(&usize::from(count)) {
                        return None;
                    }
                    measure_count = Some(count);
                    s.measures = count;
                }
                "time" => {
                    let m = f.next()?.parse().ok()?;
                    let sig = (f.next()?.parse().ok()?, f.next()?.parse().ok()?);
                    s.times.insert(m, sig).is_none().then_some(())?;
                }
                "key" => {
                    let m = f.next()?.parse().ok()?;
                    s.keys
                        .insert(m, f.next()?.parse().ok()?)
                        .is_none()
                        .then_some(())?;
                }
                "active" if s.active_track.is_none() => {
                    s.active_track = Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?));
                }
                "layer" if s.tracks.len() < MAX_SCORE_TRACKS => {
                    let id = (f.next()?.parse().ok()?, f.next()?.parse().ok()?);
                    let muted = flag(f.next()?)?;
                    let raw = f.next()?;
                    if raw.len() > 2 * 1024 * 1024 {
                        return None;
                    }
                    let doc = String::from_utf8(STANDARD.decode(raw).ok()?).ok()?;
                    // A layer is notation only; disallow nested documents.
                    if doc.lines().any(|l| {
                        l.starts_with("layer ")
                            || l.starts_with("source ")
                            || l.starts_with("reference ")
                            || l.starts_with("active ")
                            || l.starts_with("origin ")
                    }) {
                        return None;
                    }
                    let layer = Self::from_document(&doc)?;
                    if s.tracks
                        .insert(
                            id,
                            ScoreTrack {
                                voices: layer.voices,
                                muted,
                                reference_channel: None,
                            },
                        )
                        .is_some()
                    {
                        return None;
                    }
                }
                "origin" => {
                    let id = (f.next()?.parse().ok()?, f.next()?.parse().ok()?);
                    let channel = f.next()?.parse::<u8>().ok()?;
                    let track = s.tracks.get_mut(&id)?;
                    if track.reference_channel.replace(channel).is_some() {
                        return None;
                    }
                }
                "source" if s.source.is_none() => {
                    let baseline = f.next()?;
                    if baseline.len() != 64 || !baseline.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return None;
                    }
                    let encoded = f.next()?;
                    if encoded.len() > MAX_SOURCE_MIDI.div_ceil(3) * 4 {
                        return None;
                    }
                    let midi = STANDARD.decode(encoded).ok()?;
                    if midi.len() > MAX_SOURCE_MIDI
                        || !midi.starts_with(b"MThd")
                        || crate::midi::parse(&midi, "source.mid").is_err()
                    {
                        return None;
                    }
                    s.source = Some(Arc::new(SourcePerformance {
                        midi,
                        original: None,
                        baseline: baseline.into(),
                    }));
                }
                "reference" => {
                    let source = Arc::get_mut(s.source.as_mut()?)?;
                    if source.original.is_some() {
                        return None;
                    }
                    let encoded = f.next()?;
                    if encoded.len() > MAX_SOURCE_MIDI.div_ceil(3) * 4 {
                        return None;
                    }
                    let data = STANDARD.decode(encoded).ok()?;
                    if data.len() > MAX_SOURCE_MIDI
                        || crate::midi::parse(&data, "reference.mid").is_err()
                    {
                        return None;
                    }
                    source.original = Some(data);
                }
                "chord" => {
                    let vi: usize = f.next()?.parse().ok()?;
                    let t: u32 = f.next()?.parse().ok()?;
                    let duration = f.next()?.parse().ok()?;
                    let tie = match f.next()? {
                        "0" => false,
                        "1" => true,
                        _ => return None,
                    };
                    let n: usize = f.next()?.parse().ok()?;
                    if vi >= VOICES || n > MAX_CHORD {
                        return None;
                    }
                    let mut c = Chord {
                        duration,
                        tie,
                        ..Chord::default()
                    };
                    for _ in 0..n {
                        let p = f.next()?.parse().ok()?;
                        let v = f.next()?.parse().ok()?;
                        match f.next()? {
                            "0" => {}
                            "1" => {
                                c.flip.insert(p);
                            }
                            _ => return None,
                        }
                        c.pitches.insert(p, v).is_none().then_some(())?;
                    }
                    s.voices[vi].insert(t, c).is_none().then_some(())?;
                }
                _ => return None,
            }
            if f.next().is_some() {
                return None;
            }
        }
        s.bpm = bpm?;
        if !s.tracks.is_empty() && s.source.is_none() {
            return None;
        }
        s.valid().then_some(s)
    }
    /// Native editable document text (OSD2 without editor settings).
    pub fn document(&self) -> String {
        let mut out = String::from("OSD2\nscore\n");
        self.encode(&mut out);
        out
    }
    pub fn from_document(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != "OSD2" || lines.next()? != "score" {
            return None;
        }
        let s = Self::decode(&mut lines)?;
        lines.next().is_none().then_some(s)
    }
    /// Legacy single-voice 4/4 grid (OSD1): slot -> (sixteenths, pitches).
    fn to_v1(&self) -> Option<V1Slots> {
        if self.source.is_some()
            || !self.tracks.is_empty()
            || usize::from(self.measures) != nt::DEFAULT_MEASURES
            || self.times != Score::default().times
            || self.keys != Score::default().keys
            || !self.voices[1].is_empty()
            || !self.voices[3].is_empty()
        {
            return None;
        }
        let mut slots: V1Slots = BTreeMap::new();
        for (vi, treble) in [(0, true), (2, false)] {
            for (&t, c) in &self.voices[vi] {
                if c.tie
                    || !c.flip.is_empty()
                    || t % 6 != 0
                    || c.duration % 6 != 0
                    || !V1_DURATIONS.contains(&(c.duration / 6))
                    || c.pitches.keys().any(|&p| (p >= 60) != treble)
                {
                    return None;
                }
                let e = slots
                    .entry(t / 6)
                    .or_insert((c.duration / 6, BTreeMap::new()));
                if e.0 != c.duration / 6 {
                    return None;
                }
                e.1.extend(c.pitches.iter().map(|(&p, &v)| (p, v)));
                if e.1.len() > MAX_CHORD {
                    return None;
                }
            }
        }
        let mut end = 0;
        for (&s, (d, _)) in &slots {
            if s < end {
                return None;
            }
            end = s + d;
        }
        Some(slots)
    }
    fn from_v1(bpm: u32, slots: V1Slots) -> Self {
        let mut s = Self {
            bpm,
            ..Self::default()
        };
        for (slot, (d, pitches)) in slots {
            for (vi, treble) in [(0, true), (2, false)] {
                let part: BTreeMap<u8, u8> = pitches
                    .iter()
                    .filter(|&(&p, _)| (p >= 60) == treble)
                    .map(|(&p, &v)| (p, v))
                    .collect();
                if !part.is_empty() {
                    s.voices[vi].insert(
                        slot * 6,
                        Chord {
                            duration: d * 6,
                            pitches: part,
                            ..Chord::default()
                        },
                    );
                }
            }
        }
        s
    }
    pub(crate) fn retain_source(&mut self, bytes: &[u8]) -> bool {
        if bytes.len() > MAX_SOURCE_MIDI || !bytes.starts_with(b"MThd") {
            return false;
        }
        self.source = Some(Arc::new(SourcePerformance {
            midi: bytes.to_vec(),
            original: None,
            baseline: self.notation_identity(),
        }));
        true
    }
    fn notation_identity(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut text = String::new();
        let mut normalized = self.clone();
        if let Some(&id) = normalized.tracks.keys().next() {
            normalized.switch_track(id);
        }
        normalized.encode_notation(&mut text);
        normalized.encode_tracks(&mut text, false);
        format!("{:x}", Sha256::digest(text.as_bytes()))
    }
    pub(crate) fn source_unchanged(&self) -> bool {
        self.source
            .as_ref()
            .is_some_and(|s| s.baseline == self.notation_identity())
    }
    fn identity(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut text = String::new();
        self.encode(&mut text);
        Sha256::digest(text.as_bytes())
            .iter()
            .fold(String::new(), |mut s, b| {
                let _ = write!(s, "{b:02x}");
                s
            })
    }
}

type HistoryEntry = (Score, u32, usize);

pub(crate) struct Editor {
    score: Score,
    saved: Score,
    undo: VecDeque<HistoryEntry>,
    redo: VecDeque<HistoryEntry>,
    pub cursor: u32,
    pub duration: u32,
    /// Forced written alteration for mouse entry; None follows the key.
    pub accidental: Option<i8>,
    pub step_entry: bool,
    pub auto_duration: bool,
    first_attack: Option<std::time::Instant>,
    pub selected_pitch: u8,
    /// Active voice index (staff * 2 + voice).
    pub sel_voice: usize,
    pub click_track: bool,
    pub rhythm_style: Option<usize>,
    pub looping: bool,
    pub playback_mode: PlaybackMode,
    pending: BTreeMap<u8, u8>,
    draft_snapshot: Option<Snapshot>,
    history_snapshot: Option<Snapshot>,
    /// Non-fatal warning of the optional undo/redo persistence.
    pub history_warning: Option<String>,
    /// Continuous real-time capture, quantized when it stops.
    pub capture: Option<capture::Capture>,
    pub latency_ms: u16,
    pub sustain: bool,
    pub detect_triplets: bool,
    pub quant_grid: u32,
    /// Native document opened or saved by this editor, with its snapshot.
    document: Option<(PathBuf, Snapshot)>,
    /// Set by the UI to ask the window for the open-file dialog.
    pub request_open: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            score: Score::default(),
            saved: Score::default(),
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            cursor: 0,
            duration: 24,
            accidental: None,
            step_entry: false,
            auto_duration: false,
            first_attack: None,
            selected_pitch: 60,
            sel_voice: 0,
            click_track: false,
            rhythm_style: None,
            looping: false,
            playback_mode: PlaybackMode::Auto,
            pending: BTreeMap::new(),
            draft_snapshot: None,
            history_snapshot: None,
            history_warning: None,
            capture: None,
            latency_ms: 0,
            sustain: true,
            detect_triplets: true,
            quant_grid: 6,
            document: None,
            request_open: false,
        }
    }
}

fn flag(v: &str) -> Option<bool> {
    match v {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

impl Editor {
    /// Room for four fully populated voices of 16-note chords.
    const DRAFT_LIMIT: u64 = 32 * 1024 * 1024;
    const HISTORY_LIMIT: u64 = 16 * 1024 * 1024;
    pub(crate) fn draft_path() -> PathBuf {
        crate::history::History::default_path().with_file_name("free-score-draft.tsv")
    }
    fn history_path(draft: &Path) -> PathBuf {
        draft.with_file_name(format!(
            "{}.history",
            draft
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("free-score-draft")
        ))
    }
    pub(crate) fn scores_dir() -> PathBuf {
        crate::imported::library_dir().with_file_name("scores")
    }
    pub fn score(&self) -> &Score {
        &self.score
    }
    pub fn layout(&self) -> nt::Layout {
        self.score.layout()
    }
    fn settings_default(&self) -> bool {
        let d = Self::default();
        self.latency_ms == d.latency_ms
            && self.sustain == d.sustain
            && self.detect_triplets == d.detect_triplets
            && self.quant_grid == d.quant_grid
            && matches!(self.accidental, None | Some(1))
            && self.sel_voice == staff_for(self.selected_pitch) * 2
            && self.cursor.is_multiple_of(6)
            && self.duration.is_multiple_of(6)
            && V1_DURATIONS.contains(&(self.duration / 6))
    }
    /// The oldest format able to hold the draft is written, so that a
    /// simple single-voice 4/4 draft remains readable by older versions.
    fn encode_draft(&self) -> String {
        let d = Self::default();
        if self.score == d.score
            && self.saved == d.saved
            && self.cursor == d.cursor
            && self.duration == d.duration
            && self.selected_pitch == d.selected_pitch
            && self.sel_voice == d.sel_voice
            && self.accidental == d.accidental
            && self.step_entry == d.step_entry
            && self.auto_duration == d.auto_duration
            && self.click_track == d.click_track
            && self.rhythm_style == d.rhythm_style
            && self.looping == d.looping
            && self.latency_ms == d.latency_ms
            && self.sustain == d.sustain
            && self.detect_triplets == d.detect_triplets
            && self.quant_grid == d.quant_grid
            && self.document.is_none()
        {
            return "OSD1\n".into();
        }
        if let (Some(cur), Some(saved), true) = (
            self.score.to_v1(),
            self.saved.to_v1(),
            self.settings_default() && self.document.is_none(),
        ) {
            let mut out = String::from("OSD1\n");
            let _ = writeln!(
                out,
                "{} {} {} {} {} {} {} {} {}",
                self.cursor / 6,
                self.duration / 6,
                self.selected_pitch,
                u8::from(self.accidental == Some(1)),
                u8::from(self.step_entry),
                u8::from(self.auto_duration),
                u8::from(self.click_track),
                self.rhythm_style.map_or(0, |i| i + 1),
                u8::from(self.looping)
            );
            for (score, slots) in [(&self.score, cur), (&self.saved, saved)] {
                let _ = writeln!(out, "{} {}", score.bpm, slots.len());
                for (slot, (d, pitches)) in slots {
                    let _ = write!(out, "{slot} {d} {}", pitches.len());
                    for (p, v) in pitches {
                        let _ = write!(out, " {p} {v}");
                    }
                    out.push('\n');
                }
            }
            return out;
        }
        let mut out = String::from("OSD2\n");
        let _ = writeln!(
            out,
            "settings {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
            self.cursor,
            self.duration,
            self.selected_pitch,
            self.sel_voice,
            self.accidental.map_or(0, |a| a + 3),
            u8::from(self.step_entry),
            u8::from(self.auto_duration),
            u8::from(self.click_track),
            self.rhythm_style.map_or(0, |i| i + 1),
            u8::from(self.looping),
            self.latency_ms,
            u8::from(self.sustain),
            u8::from(self.detect_triplets),
            self.quant_grid
        );
        out.push_str("score\n");
        self.score.encode(&mut out);
        out.push_str("saved\n");
        self.saved.encode(&mut out);
        if let Some((path, snap)) = &self.document
            && let Some(text) = snap.text()
        {
            use sha2::{Digest, Sha256};
            // Preserve a byte-exact filesystem path, including non-UTF8 names.
            let absolute = if path.is_absolute() {
                path.clone()
            } else {
                std::env::current_dir().unwrap_or_default().join(path)
            };
            let _ = writeln!(
                out,
                "document {} {:x}",
                STANDARD.encode(absolute.as_os_str().as_encoded_bytes()),
                Sha256::digest(text.as_bytes())
            );
        }
        out
    }
    fn decode_v1(lines: &mut std::str::Lines<'_>) -> Option<Self> {
        let Some(settings) = lines.next() else {
            return Some(Self::default());
        };
        let vals = settings
            .split_whitespace()
            .map(str::parse::<u16>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let [
            cursor,
            duration,
            pitch,
            sharp,
            step,
            auto,
            click,
            rhythm,
            looping,
        ]: [u16; 9] = vals.try_into().ok()?;
        if cursor >= 2048
            || !V1_DURATIONS.contains(&u32::from(duration))
            || pitch > 127
            || rhythm > 5
            || [sharp, step, auto, click, looping].iter().any(|&v| v > 1)
        {
            return None;
        }
        fn score(lines: &mut std::str::Lines<'_>) -> Option<Score> {
            let mut header = lines.next()?.split_whitespace();
            let bpm = header.next()?.parse::<u32>().ok()?;
            let count = header.next()?.parse::<usize>().ok()?;
            if !(20..=400).contains(&bpm) || count > 2048 || header.next().is_some() {
                return None;
            }
            let mut slots = BTreeMap::new();
            let mut end = 0;
            for _ in 0..count {
                let mut row = lines.next()?.split_whitespace();
                let slot = row.next()?.parse::<u32>().ok()?;
                let duration = row.next()?.parse::<u32>().ok()?;
                let n = row.next()?.parse::<usize>().ok()?;
                if slot >= 2048
                    || slot < end
                    || !V1_DURATIONS.contains(&duration)
                    || slot % 16 + duration > 16
                    || !(1..=16).contains(&n)
                {
                    return None;
                }
                let mut pitches = BTreeMap::new();
                for _ in 0..n {
                    let p = row.next()?.parse::<u8>().ok()?;
                    let v = row.next()?.parse::<u8>().ok()?;
                    if p > 127 || !(1..=127).contains(&v) || pitches.insert(p, v).is_some() {
                        return None;
                    }
                }
                if row.next().is_some() {
                    return None;
                }
                end = slot + duration;
                slots.insert(slot, (duration, pitches));
            }
            Some(Score::from_v1(bpm, slots))
        }
        let current = score(lines)?;
        let saved = score(lines)?;
        if lines.next().is_some() {
            return None;
        }
        let mut e = Self {
            score: current,
            saved,
            cursor: u32::from(cursor) * 6,
            duration: u32::from(duration) * 6,
            accidental: (sharp == 1).then_some(1),
            step_entry: step == 1,
            auto_duration: auto == 1,
            click_track: click == 1,
            rhythm_style: rhythm.checked_sub(1).map(usize::from),
            looping: looping == 1,
            ..Self::default()
        };
        e.select_pitch(pitch as u8);
        Some(e)
    }
    fn decode_v2(lines: &mut std::str::Lines<'_>) -> Option<Self> {
        let settings = lines.next()?;
        let f: Vec<&str> = settings.split(' ').collect();
        if f.len() != 15 || f[0] != "settings" {
            return None;
        }
        let n = |i: usize| f[i].parse::<u32>().ok();
        let (cursor, duration, pitch, sel_voice, acc) = (n(1)?, n(2)?, n(3)?, n(4)?, n(5)?);
        let rhythm = n(9)?;
        let (latency, grid) = (n(11)?, n(14)?);
        if nt::value(duration).is_none()
            || pitch > 127
            || sel_voice >= VOICES as u32
            || ![0, 2, 3, 4].contains(&acc)
            || rhythm > 5
            || latency > 500
            || ![6, 12, 24].contains(&grid)
        {
            return None;
        }
        if lines.next()? != "score" {
            return None;
        }
        let score = Score::decode(lines)?;
        if lines.next()? != "saved" {
            return None;
        }
        let saved = Score::decode(lines)?;
        if cursor >= score.layout().end() {
            return None;
        }
        // Accept an optional private draft association. Do not follow the
        // path here: opening an arbitrary imported draft must not read it.
        if let Some(line) = lines.next() {
            Self::decode_document_link(line)?;
            if lines.next().is_some() {
                return None;
            }
        }
        Some(Self {
            score,
            saved,
            cursor,
            duration,
            selected_pitch: pitch as u8,
            sel_voice: sel_voice as usize,
            accidental: (acc != 0).then(|| acc as i8 - 3),
            step_entry: flag(f[6])?,
            auto_duration: flag(f[7])?,
            click_track: flag(f[8])?,
            rhythm_style: rhythm.checked_sub(1).map(|i| i as usize),
            looping: flag(f[10])?,
            latency_ms: latency as u16,
            sustain: flag(f[12])?,
            detect_triplets: flag(f[13])?,
            quant_grid: grid,
            ..Self::default()
        })
    }
    fn decode_draft(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        match lines.next()? {
            "OSD1" => Self::decode_v1(&mut lines),
            "OSD2" => Self::decode_v2(&mut lines),
            _ => None,
        }
    }
    fn decode_document_link(line: &str) -> Option<(PathBuf, &str)> {
        use std::os::unix::ffi::OsStringExt;
        let mut f = line.split(' ');
        if f.next()? != "document" {
            return None;
        }
        let encoded = f.next()?;
        if encoded.len() > 8192 {
            return None;
        }
        let data = STANDARD.decode(encoded).ok()?;
        if data.contains(&0) {
            return None;
        }
        let path = PathBuf::from(std::ffi::OsString::from_vec(data));
        let hash = f.next()?;
        if !path.is_absolute()
            || hash.len() != 64
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
            || f.next().is_some()
        {
            return None;
        }
        Some((path, hash))
    }
    fn restore_document_link(&mut self, text: &str) {
        use sha2::{Digest, Sha256};
        let Some((path, hash)) = text.lines().last().and_then(Self::decode_document_link) else {
            return;
        };
        let snap = Snapshot::read(&path, Self::DRAFT_LIMIT);
        // Never attach to a replacement document or overwrite external
        // modifications. Recovered notes remain available for Save As.
        if snap.text().is_some_and(|t| {
            format!("{:x}", Sha256::digest(t.as_bytes())) == hash
                && Score::from_document(t).is_some_and(|s| s.normalized_eq(&self.saved))
        }) {
            self.document = Some((path, snap));
        } else {
            self.saved = Score::default();
        }
    }
    pub(crate) fn load_draft(path: &Path) -> Self {
        let mut snap = Snapshot::read(path, Self::DRAFT_LIMIT);
        let mut editor = match &snap {
            Snapshot::Present(text) => match Self::decode_draft(text) {
                Some(mut editor) => {
                    editor.restore_document_link(text);
                    editor
                }
                None => {
                    eprintln!("Brouillon de partition illisible : {}", path.display());
                    snap = Snapshot::Unreadable;
                    Self::default()
                }
            },
            _ => Self::default(),
        };
        editor.draft_snapshot = Some(snap);
        editor.load_history(&Self::history_path(path));
        editor
    }
    pub(crate) fn save_draft(&mut self, path: &Path) -> std::io::Result<()> {
        let text = self.encode_draft();
        if Self::decode_draft(&text)
            .is_none_or(|decoded| decoded.score != self.score || decoded.saved != self.saved)
        {
            return Err(std::io::Error::other("Brouillon de partition non valide"));
        }
        let dirty = text != "OSD1\n" || !self.undo.is_empty() || !self.redo.is_empty();
        // An untouched window must not clear a draft published by another.
        if self.draft_snapshot.is_none() && !dirty {
            return Ok(());
        }
        let snapshot = self
            .draft_snapshot
            .get_or_insert_with(|| Snapshot::read(path, Self::DRAFT_LIMIT));
        if snapshot.text() != Some(text.as_str())
            && (dirty || !matches!(snapshot, Snapshot::Missing | Snapshot::Unreadable))
        {
            snapshot.replace(path, Self::DRAFT_LIMIT, |b| {
                b.extend_from_slice(text.as_bytes());
                Ok(())
            })?;
        }
        self.history_warning = self
            .save_history(&Self::history_path(path))
            .err()
            .map(|e| e.to_string());
        Ok(())
    }
    fn encode_history(&self) -> String {
        let mut header = String::from("OSH1\n");
        let _ = writeln!(header, "{}", self.score.identity());
        let mut chunks = VecDeque::new();
        let mut size = header.len();
        for (kind, (score, cursor, vi)) in self
            .undo
            .iter()
            .map(|e| ("undo", e))
            .chain(self.redo.iter().map(|e| ("redo", e)))
            .rev()
        {
            let mut chunk = String::new();
            let _ = writeln!(chunk, "{kind} {cursor} {vi}");
            score.encode(&mut chunk);
            if size + chunk.len() > Self::HISTORY_LIMIT as usize {
                break;
            }
            size += chunk.len();
            chunks.push_front(chunk);
        }
        for chunk in chunks {
            header.push_str(&chunk);
        }
        header
    }
    fn save_history(&mut self, path: &Path) -> std::io::Result<()> {
        if self.undo.is_empty() && self.redo.is_empty() && self.history_snapshot.is_none() {
            return Ok(());
        }
        let text = self.encode_history();
        let snapshot = self
            .history_snapshot
            .get_or_insert_with(|| Snapshot::read(path, Self::HISTORY_LIMIT));
        if snapshot.text() == Some(text.as_str()) {
            return Ok(());
        }
        if matches!(snapshot, Snapshot::Unreadable) {
            *snapshot = Snapshot::read(path, Self::HISTORY_LIMIT);
            if matches!(snapshot, Snapshot::Unreadable) {
                return Err(std::io::Error::other(
                    "Historique illisible ; non remplacé.",
                ));
            }
        }
        let result = snapshot.replace(path, Self::HISTORY_LIMIT, |b| {
            b.extend_from_slice(text.as_bytes());
            Ok(())
        });
        if result.is_err() {
            // Another window wrote its own history; re-read next time.
            self.history_snapshot = None;
        }
        result
    }
    fn load_history(&mut self, path: &Path) {
        let snap = Snapshot::read(path, Self::HISTORY_LIMIT);
        if let Some(text) = snap.text() {
            let mut lines = text.lines();
            if lines.next() == Some("OSH1") && lines.next() == Some(self.score.identity().as_str())
            {
                let mut undo = VecDeque::new();
                let mut redo = VecDeque::new();
                let ok = (|| -> Option<()> {
                    while let Some(head) = lines.next() {
                        let f: Vec<&str> = head.split(' ').collect();
                        let [kind, cursor, vi] = f[..] else {
                            return None;
                        };
                        let entry = (
                            Score::decode(&mut lines)?,
                            cursor.parse().ok()?,
                            vi.parse::<usize>().ok().filter(|&v| v < VOICES)?,
                        );
                        match kind {
                            "undo" => undo.push_back(entry),
                            "redo" => redo.push_back(entry),
                            _ => return None,
                        }
                    }
                    Some(())
                })();
                if ok.is_some() && undo.len() <= HISTORY && redo.len() <= HISTORY {
                    self.undo = undo;
                    self.redo = redo;
                }
            }
        }
        self.history_snapshot = Some(snap);
    }
    pub fn dirty(&self) -> bool {
        !self.score.normalized_eq(&self.saved)
    }
    pub(crate) fn select_track(&mut self, id: TrackId) -> bool {
        self.cancel_pending();
        if !self.score.switch_track(id) {
            return false;
        }
        self.refresh_selection();
        true
    }
    pub(crate) fn set_track_muted(&mut self, id: TrackId, muted: bool) {
        if self.score.tracks.get(&id).is_some_and(|t| t.muted != muted) {
            self.checkpoint();
            self.score.tracks.get_mut(&id).unwrap().muted = muted;
        }
    }
    pub(crate) fn solo_track(&mut self, id: Option<TrackId>) {
        if self
            .score
            .tracks
            .iter()
            .any(|(key, t)| t.muted != id.is_some_and(|i| i != *key))
        {
            self.checkpoint();
            for (key, t) in &mut self.score.tracks {
                t.muted = id.is_some_and(|i| i != *key);
            }
        }
    }
    pub(crate) fn source_playback(&self) -> Option<&[u8]> {
        let source = self.score.source.as_ref()?;
        match self.playback_mode {
            PlaybackMode::Original => Some(source.original.as_deref().unwrap_or(&source.midi)),
            PlaybackMode::Auto if self.score.source_unchanged() => Some(&source.midi),
            _ => None,
        }
    }
    /// Materialize an exact event edit as a new working performance while
    /// retaining the original comparison, all track selections and undo.
    pub(crate) fn apply_exact_midi(&mut self, id: TrackId, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > MAX_SOURCE_MIDI || !self.score.tracks.contains_key(&id) {
            return Err("Partition hors des limites de l’éditeur".into());
        }
        let old = self
            .score
            .source
            .as_ref()
            .ok_or("Document MIDI illisible")?;
        let working =
            crate::free_score_tracks::edited_midi(&self.score)?.ok_or("Document MIDI illisible")?;
        if working == bytes {
            return Ok(());
        }
        let original = old.original.as_ref().unwrap_or(&old.midi).clone();
        // The event editor receives the working performance. Write back
        // only its selected lane to the original source, not a flattened
        // projection of every independently edited staff.
        let patched = if working == old.midi {
            bytes.to_vec()
        } else {
            crate::free_score_tracks::replace_source_lane(&old.midi, bytes, id)?
        };
        if patched.len() > MAX_SOURCE_MIDI {
            return Err("Partition hors des limites de l’éditeur".into());
        }
        let song = crate::midi::parse(&patched, "edited.mid").map_err(|e| e.to_string())?;
        let mut baseline = if song.notes.is_empty() {
            Score {
                bpm: self.score.bpm,
                measures: self.score.measures,
                times: self.score.times.clone(),
                keys: self.score.keys.clone(),
                ..Score::default()
            }
        } else {
            crate::free_score_import::import(&patched, "edited.mid")?.score
        };
        for &track in self.score.tracks.keys() {
            baseline.tracks.entry(track).or_default();
        }
        if let Some(active) = self.score.active_track {
            baseline.switch_track(active);
        }
        let mut next = self.score.clone();
        let voices = baseline.track_voices(id).ok_or("Piste inconnue")?.clone();
        if next.active_track == Some(id) {
            next.voices = voices;
        } else {
            next.tracks.get_mut(&id).unwrap().voices = voices;
        }
        next.measures = next.measures.max(baseline.measures);
        next.source = Some(Arc::new(SourcePerformance {
            midi: patched,
            original: Some(original),
            baseline: baseline.notation_identity(),
        }));
        if !next.valid() || next.document().len() as u64 > Self::DRAFT_LIMIT / 2 {
            return Err("Partition hors des limites de l’éditeur".into());
        }
        // Verify the exact audible result before committing, including edits
        // to other lanes and to the tempo/meter map which were left pending.
        let projected =
            crate::free_score_tracks::edited_midi(&next)?.ok_or("Document MIDI illisible")?;
        let signature = |data: &[u8]| -> Result<_, String> {
            let song = crate::midi::parse(data, "edited.mid").map_err(|e| e.to_string())?;
            let mut notes = song
                .notes
                .iter()
                .map(|n| {
                    (
                        n.track,
                        n.channel,
                        n.pitch,
                        n.velocity,
                        n.start.to_bits(),
                        n.end.to_bits(),
                    )
                })
                .collect::<Vec<_>>();
            notes.sort_unstable();
            let commands = song
                .commands
                .into_iter()
                .map(|c| (c.track, c.at.to_bits(), c.command))
                .collect::<Vec<_>>();
            Ok((notes, commands))
        };
        if signature(&projected)? != signature(bytes)? {
            return Err("Modification MIDI impossible".into());
        }
        self.cancel_pending();
        self.checkpoint();
        self.score = next;
        self.playback_mode = PlaybackMode::Auto;
        self.clamp_cursor();
        self.refresh_selection();
        Ok(())
    }
    /// Controller-only changes keep the written notation and its source
    /// identity intact, including unsaved edits to the staff.
    pub(crate) fn apply_channel_midi(&mut self, bytes: &[u8]) -> Result<(), String> {
        let old = self
            .score
            .source
            .as_ref()
            .ok_or("Document MIDI illisible")?;
        if old.midi == bytes {
            return Ok(());
        }
        if bytes.len() > MAX_SOURCE_MIDI {
            return Err("Partition hors des limites de l’éditeur".into());
        }
        let mut next = self.score.clone();
        let source = Arc::make_mut(next.source.as_mut().unwrap());
        if source.original.is_none() {
            source.original = Some(source.midi.clone());
        }
        source.midi = bytes.to_vec();
        if next.document().len() as u64 > Self::DRAFT_LIMIT / 2 {
            return Err("Partition hors des limites de l’éditeur".into());
        }
        self.cancel_pending();
        self.checkpoint();
        self.score = next;
        self.playback_mode = PlaybackMode::Auto;
        Ok(())
    }
    pub(crate) fn apply_isolated_channel(
        &mut self,
        old: TrackId,
        new: u8,
        bytes: &[u8],
    ) -> Result<(), String> {
        if bytes.len() > MAX_SOURCE_MIDI {
            return Err("Partition hors des limites de l’éditeur".into());
        }
        let source = self
            .score
            .source
            .as_ref()
            .ok_or("Document MIDI illisible")?;
        let original = source.original.as_ref().unwrap_or(&source.midi).clone();
        let baseline = crate::free_score_import::import(bytes, "isolated.mid")?.score;
        let mut next = self.score.clone();
        let destination = (old.0, new);
        if next.tracks.contains_key(&destination) || !baseline.tracks.contains_key(&destination) {
            return Err("Canal MIDI non disponible".into());
        }
        let mut layer = next.tracks.remove(&old).ok_or("Piste inconnue")?;
        layer.reference_channel = Some(layer.reference_channel.unwrap_or(old.1));
        next.tracks.insert(destination, layer);
        if next.active_track == Some(old) {
            next.active_track = Some(destination);
        }
        next.source = Some(Arc::new(SourcePerformance {
            midi: bytes.to_vec(),
            original: Some(original),
            baseline: baseline.notation_identity(),
        }));
        if !next.valid() || next.document().len() as u64 > Self::DRAFT_LIMIT / 2 {
            return Err("Partition hors des limites de l’éditeur".into());
        }
        self.cancel_pending();
        self.checkpoint();
        self.score = next;
        self.playback_mode = PlaybackMode::Auto;
        Ok(())
    }
    pub(crate) fn cycle_playback_mode(&mut self) {
        self.playback_mode = match self.playback_mode {
            PlaybackMode::Auto => PlaybackMode::Original,
            PlaybackMode::Original => PlaybackMode::Notation,
            PlaybackMode::Notation => PlaybackMode::Auto,
        };
    }
    pub fn bpm(&self) -> u32 {
        self.score.bpm
    }
    pub fn adjust_bpm(&mut self, delta: i32) {
        let bpm = (self.score.bpm as i32 + delta).clamp(20, 400) as u32;
        if bpm != self.score.bpm {
            self.checkpoint();
            self.score.bpm = bpm;
        }
    }
    pub fn all_common_time(&self) -> bool {
        self.score.times.values().all(|&s| s == (4, 4))
    }
    pub fn cycle_rhythm(&mut self) {
        self.rhythm_style = match self.rhythm_style {
            None => Some(0),
            Some(i) if i < 4 => Some(i + 1),
            _ => None,
        };
        if self.rhythm_style.is_some() {
            self.click_track = false;
        }
    }
    pub fn value(&self) -> nt::Value {
        nt::value(self.duration).unwrap_or(nt::Value {
            base: 24,
            dotted: false,
            triplet: false,
        })
    }
    /// Choose a plain value, keeping the current dot or triplet modifier
    /// when it applies.
    #[cfg(test)]
    pub fn choose_base(&mut self, base: u32) -> Result<(), &'static str> {
        self.choose_base_for(base, true)
    }
    pub(crate) fn choose_base_for(&mut self, base: u32, edit: bool) -> Result<(), &'static str> {
        let v = self.value();
        let d = nt::compose(base, v.dotted, v.triplet)
            .or_else(|| nt::compose(base, false, false))
            .ok_or("Durée invalide")?;
        self.set_duration_for(d, edit)
    }
    #[cfg(test)]
    pub fn toggle_dot(&mut self) -> Result<(), &'static str> {
        self.toggle_dot_for(true)
    }
    pub(crate) fn toggle_dot_for(&mut self, edit: bool) -> Result<(), &'static str> {
        let v = self.value();
        let d = nt::compose(v.base, !v.dotted, false).ok_or("Durée pointée non disponible")?;
        self.set_duration_for(d, edit)
    }
    #[cfg(test)]
    pub fn toggle_triplet(&mut self) -> Result<(), &'static str> {
        self.toggle_triplet_for(true)
    }
    pub(crate) fn toggle_triplet_for(&mut self, edit: bool) -> Result<(), &'static str> {
        let v = self.value();
        let d = nt::compose(v.base, false, !v.triplet)
            .ok_or("Triolet non disponible pour cette valeur")?;
        self.set_duration_for(d, edit)
    }
    fn set_duration_for(&mut self, duration: u32, edit: bool) -> Result<(), &'static str> {
        if edit {
            self.resize(duration)
        } else {
            self.duration = duration;
            Ok(())
        }
    }
    /// Cursor grid: triplet values move on their own grid.
    pub fn grid(&self) -> u32 {
        let mut a = self.duration;
        let mut b = if self.value().triplet { 8 } else { 6 };
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a.max(1)
    }
    pub fn end_tick(&self) -> u32 {
        self.score.end()
    }
    pub fn staff(&self) -> usize {
        self.sel_voice / 2
    }
    pub fn voice(&self) -> usize {
        self.sel_voice % 2
    }
    pub fn set_voice(&mut self, voice: usize) {
        self.cancel_pending();
        self.sel_voice = self.staff() * 2 + voice.min(1);
        self.refresh_selection();
    }
    pub fn chord_at(&self, vi: usize, tick: u32) -> Option<&Chord> {
        self.score.voices[vi].get(&tick)
    }
    pub fn select_pitch(&mut self, pitch: u8) {
        self.cancel_pending();
        self.selected_pitch = pitch.min(127);
        if !self
            .chord_at(self.sel_voice, self.cursor)
            .is_some_and(|c| c.pitches.contains_key(&self.selected_pitch))
        {
            self.sel_voice = staff_for(self.selected_pitch) * 2 + self.voice();
        }
    }
    /// Select an existing note of a given voice (mouse or chord navigation).
    pub fn select_note(&mut self, vi: usize, tick: u32, pitch: u8) {
        self.cancel_pending();
        self.cursor = tick;
        self.sel_voice = vi.min(VOICES - 1);
        self.selected_pitch = pitch;
        if let Some(c) = self.chord_at(vi, tick) {
            self.duration = c.duration;
        }
    }
    pub fn move_pitch(&mut self, delta: i16) {
        self.select_pitch((i16::from(self.selected_pitch) + delta).clamp(0, 127) as u8);
    }
    /// All notes sounding at the cursor onset, across voices, low to high.
    pub fn stack(&self) -> Vec<(u8, usize)> {
        let mut v: Vec<_> = (0..VOICES)
            .filter_map(|vi| self.chord_at(vi, self.cursor).map(|c| (vi, c)))
            .flat_map(|(vi, c)| c.pitches.keys().map(move |&p| (p, vi)))
            .collect();
        v.sort_unstable();
        v
    }
    /// Move the selection to the next/previous note of the superposed chords.
    pub fn cycle_stack(&mut self, up: bool) {
        let stack = self.stack();
        if stack.is_empty() {
            return;
        }
        let cur = stack
            .iter()
            .position(|&(p, vi)| p == self.selected_pitch && vi == self.sel_voice);
        let next = match (cur, up) {
            (None, true) => 0,
            (None, false) => stack.len() - 1,
            (Some(i), true) => (i + 1) % stack.len(),
            (Some(i), false) => (i + stack.len() - 1) % stack.len(),
        };
        let (p, vi) = stack[next];
        self.select_note(vi, self.cursor, p);
    }
    /// Next/previous onset of the active voice, or of any voice.
    pub fn jump_chord(&mut self, forward: bool, all_voices: bool) {
        let voices: Vec<usize> = if all_voices {
            (0..VOICES).collect()
        } else {
            vec![self.sel_voice]
        };
        let found = voices
            .iter()
            .filter_map(|&vi| {
                let v = &self.score.voices[vi];
                if forward {
                    v.range(self.cursor + 1..).next().map(|(&t, _)| (t, vi))
                } else {
                    v.range(..self.cursor).next_back().map(|(&t, _)| (t, vi))
                }
            })
            .reduce(|a, b| {
                if (forward && b.0 < a.0) || (!forward && b.0 > a.0) {
                    b
                } else {
                    a
                }
            });
        if let Some((t, vi)) = found {
            let pitch = self.score.voices[vi][&t]
                .pitches
                .keys()
                .copied()
                .find(|&p| p == self.selected_pitch)
                .unwrap_or_else(|| *self.score.voices[vi][&t].pitches.keys().next().unwrap());
            self.select_note(vi, t, pitch);
        }
    }
    fn refresh_selection(&mut self) {
        if let Some(c) = self.chord_at(self.sel_voice, self.cursor) {
            let (d, keep, first) = (
                c.duration,
                c.pitches.contains_key(&self.selected_pitch),
                *c.pitches.keys().next().unwrap(),
            );
            self.duration = d;
            if !keep {
                self.selected_pitch = first;
            }
        }
    }
    pub fn select(&mut self, tick: u32) {
        self.cancel_pending();
        self.cursor = tick.min(self.layout().end() - 1);
        self.refresh_selection();
    }
    pub fn move_ticks(&mut self, delta: i64) {
        let end = i64::from(self.layout().end() - 1);
        self.select((i64::from(self.cursor) + delta).clamp(0, end) as u32);
    }
    pub fn step(&mut self, forward: bool) {
        let g = i64::from(self.grid());
        self.move_ticks(if forward { g } else { -g });
    }
    pub fn move_measure(&mut self, delta: i32) {
        let l = self.layout();
        let m = (l.measure_of(self.cursor) as i32 + delta).clamp(0, l.count() as i32 - 1);
        self.select(l.start(m as usize));
    }
    pub fn measure_edge(&mut self, end: bool) {
        let l = self.layout();
        let m = l.measure_of(self.cursor);
        self.select(if end {
            l.start(m + 1) - self.grid().min(l.len(m))
        } else {
            l.start(m)
        });
    }
    pub fn move_selected(&mut self, delta: i16) -> Result<(), &'static str> {
        let old = self.selected_pitch;
        let next = (i16::from(old) + delta).clamp(0, 127) as u8;
        let Some(&v) = self
            .chord_at(self.sel_voice, self.cursor)
            .and_then(|c| c.pitches.get(&old))
        else {
            self.select_pitch(next);
            return Ok(());
        };
        if old == next {
            return Ok(());
        }
        if self
            .chord_at(self.sel_voice, self.cursor)
            .unwrap()
            .pitches
            .contains_key(&next)
        {
            return Err("Cette hauteur existe déjà dans l’accord");
        }
        self.checkpoint();
        let ch = self.score.voices[self.sel_voice]
            .get_mut(&self.cursor)
            .unwrap();
        ch.pitches.remove(&old);
        ch.flip.remove(&old);
        ch.pitches.insert(next, v);
        self.score.prune_ties_near(self.sel_voice, self.cursor);
        self.selected_pitch = next;
        Ok(())
    }
    pub fn adjust_velocity(&mut self, delta: i16) -> Result<(), &'static str> {
        let Some(&v) = self
            .chord_at(self.sel_voice, self.cursor)
            .and_then(|c| c.pitches.get(&self.selected_pitch))
        else {
            return Err("Sélectionnez une note existante");
        };
        let n = (i16::from(v) + delta).clamp(1, 127) as u8;
        if n != v {
            self.checkpoint();
            self.score.voices[self.sel_voice]
                .get_mut(&self.cursor)
                .unwrap()
                .pitches
                .insert(self.selected_pitch, n);
        }
        Ok(())
    }
    pub fn selected_velocity(&self) -> Option<u8> {
        self.chord_at(self.sel_voice, self.cursor)
            .and_then(|c| c.pitches.get(&self.selected_pitch))
            .copied()
    }
    pub(crate) fn delete_notes(&mut self, notes: &BTreeSet<(usize, u32, u8)>) -> usize {
        let mut next = self.score.clone();
        let mut removed = 0;
        let mut touched = BTreeSet::new();
        for &(vi, tick, pitch) in notes {
            if let Some(chord) = next.voices.get_mut(vi).and_then(|v| v.get_mut(&tick))
                && chord.pitches.remove(&pitch).is_some()
            {
                removed += 1;
                chord.flip.remove(&pitch);
                touched.insert((vi, tick));
                if chord.pitches.is_empty() {
                    next.voices[vi].remove(&tick);
                }
            }
        }
        for (vi, tick) in touched {
            next.prune_ties_near(vi, tick);
        }
        if removed > 0 {
            self.checkpoint();
            self.score = next;
        }
        removed
    }
    pub(crate) fn transpose_notes(
        &mut self,
        notes: &BTreeSet<(usize, u32, u8)>,
        delta: i16,
    ) -> Result<BTreeSet<(usize, u32, u8)>, &'static str> {
        let mut next = self.score.clone();
        let mut moved = BTreeSet::new();
        let mut groups = BTreeMap::new();
        for &(vi, tick, pitch) in notes {
            let Some(chord) = next.voices.get_mut(vi).and_then(|v| v.get_mut(&tick)) else {
                return Err("Sélection périmée");
            };
            let target = i16::from(pitch) + delta;
            if !(0..=127).contains(&target) {
                return Err("Hauteur MIDI hors limites");
            }
            let v = chord.pitches.remove(&pitch).ok_or("Sélection périmée")?;
            chord.flip.remove(&pitch);
            groups
                .entry((vi, tick))
                .or_insert_with(Vec::new)
                .push((target as u8, v));
            moved.insert((vi, tick, target as u8));
        }
        let touched: Vec<_> = groups.keys().copied().collect();
        for ((vi, tick), values) in groups {
            let chord = next.voices[vi].get_mut(&tick).unwrap();
            for (p, v) in values {
                if chord.pitches.insert(p, v).is_some() {
                    return Err("Une note de destination existe déjà");
                }
            }
        }
        for (vi, tick) in touched {
            next.prune_ties_near(vi, tick);
        }
        if next != self.score {
            self.checkpoint();
            self.score = next;
        }
        Ok(moved)
    }
    pub(crate) fn copy_notes(
        &self,
        notes: &BTreeSet<(usize, u32, u8)>,
    ) -> Vec<(usize, u32, Chord)> {
        let start = notes.iter().map(|n| n.1).min().unwrap_or(0);
        let mut groups: BTreeMap<(usize, u32), Chord> = BTreeMap::new();
        for &(vi, t, p) in notes {
            if let Some(c) = self.score.voices.get(vi).and_then(|v| v.get(&t))
                && let Some(&v) = c.pitches.get(&p)
            {
                let item = groups.entry((vi, t - start)).or_insert_with(|| Chord {
                    duration: c.duration,
                    tie: c.tie,
                    ..Chord::default()
                });
                item.pitches.insert(p, v);
                if c.flip.contains(&p) {
                    item.flip.insert(p);
                }
            }
        }
        let ties: Vec<_> = groups
            .iter()
            .filter(|(_, c)| c.tie)
            .map(|(&(vi, t), c)| {
                (
                    (vi, t),
                    groups
                        .get(&(vi, t + c.duration))
                        .is_some_and(|next| c.pitches.keys().any(|p| next.pitches.contains_key(p))),
                )
            })
            .collect();
        for (key, tie) in ties {
            groups.get_mut(&key).unwrap().tie = tie;
        }
        groups.into_iter().map(|((vi, t), c)| (vi, t, c)).collect()
    }
    pub(crate) fn paste_notes(
        &mut self,
        clip: &[(usize, u32, Chord)],
    ) -> Result<BTreeSet<(usize, u32, u8)>, &'static str> {
        if clip.is_empty() {
            return Err("Presse-papiers de partition vide");
        }
        let mut next = self.score.clone();
        let layout = next.layout();
        let mut selection = BTreeSet::new();
        for (vi, t, c) in clip {
            let t = self
                .cursor
                .checked_add(*t)
                .ok_or("Position hors partition")?;
            if *vi >= VOICES
                || !next.fits(&layout, *vi, t, c.duration)
                || next.voices[*vi].contains_key(&t)
            {
                return Err(
                    "Collage impossible : chevauchement ou fin de mesure. Placez le curseur dans un espace libre.",
                );
            }
            next.voices[*vi].insert(t, c.clone());
            selection.extend(c.pitches.keys().map(|&p| (*vi, t, p)));
        }
        if !next.valid() {
            return Err("Collage impossible : limites de la partition dépassées");
        }
        for &(vi, t, _) in &selection {
            next.prune_ties_near(vi, t);
        }
        self.checkpoint();
        self.score = next;
        Ok(selection)
    }
    pub(crate) fn resize_notes(
        &mut self,
        notes: &BTreeSet<(usize, u32, u8)>,
        duration: u32,
    ) -> Result<(), &'static str> {
        if nt::value(duration).is_none() {
            return Err("Durée invalide");
        }
        let mut next = self.score.clone();
        let groups: BTreeSet<_> = notes.iter().map(|&(vi, tick, _)| (vi, tick)).collect();
        for &(vi, tick) in &groups {
            let c = next
                .voices
                .get_mut(vi)
                .and_then(|v| v.get_mut(&tick))
                .ok_or("Sélection périmée")?;
            c.duration = duration;
        }
        if !next.valid() {
            return Err("Durée hors mesure ou chevauchement : aucun changement appliqué");
        }
        for (vi, tick) in groups {
            next.prune_ties_near(vi, tick);
        }
        if next != self.score {
            self.checkpoint();
            self.score = next;
        }
        self.duration = duration;
        Ok(())
    }
    pub fn remove_selected(&mut self) {
        let vi = self.sel_voice;
        let pitch = self.selected_pitch;
        if !self
            .chord_at(vi, self.cursor)
            .is_some_and(|c| c.pitches.contains_key(&pitch))
        {
            return;
        }
        self.checkpoint();
        let c = self.score.voices[vi].get_mut(&self.cursor).unwrap();
        c.pitches.remove(&pitch);
        c.flip.remove(&pitch);
        if c.pitches.is_empty() {
            self.score.voices[vi].remove(&self.cursor);
        }
        self.score.prune_ties_near(vi, self.cursor);
    }
    pub fn mark_saved(&mut self) {
        self.saved = self.score.clone();
    }
    pub fn discard_changes(&mut self) {
        self.cancel_pending();
        if self.dirty() {
            self.checkpoint();
            self.score = self.saved.clone();
            self.clamp_cursor();
            self.refresh_selection();
            if self.score.source.is_none() {
                self.playback_mode = PlaybackMode::Auto;
            }
        }
    }
    fn clamp_cursor(&mut self) {
        let end = self.layout().end();
        if self.cursor >= end {
            self.cursor = end - 1;
        }
    }
    pub fn chord_count(&self) -> usize {
        self.score.chord_count()
    }
    /// 1-based measure number, signature text and key at the cursor.
    pub fn cursor_measure(&self) -> (usize, String, i8) {
        let l = self.layout();
        let m = l.measure_of(self.cursor);
        let (n, d) = l.sigs[m];
        (m + 1, format!("{n}/{d}"), l.keys[m])
    }
    pub fn note_count(&self) -> usize {
        self.score.note_count()
    }
    fn checkpoint(&mut self) {
        self.undo
            .push_back((self.score.clone(), self.cursor, self.sel_voice));
        if self.undo.len() > HISTORY {
            self.undo.pop_front();
        }
        self.redo.clear();
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo(&mut self) {
        if let Some((score, cursor, vi)) = self.undo.pop_back() {
            self.redo.push_back((
                std::mem::replace(&mut self.score, score),
                self.cursor,
                self.sel_voice,
            ));
            self.sel_voice = vi;
            self.select(cursor);
        }
    }
    pub fn redo(&mut self) {
        if let Some((score, cursor, vi)) = self.redo.pop_back() {
            self.undo.push_back((
                std::mem::replace(&mut self.score, score),
                self.cursor,
                self.sel_voice,
            ));
            self.sel_voice = vi;
            self.select(cursor);
        }
    }
    pub fn clear(&mut self) {
        self.cancel_pending();
        if !self.score.is_empty() || self.score.source.is_some() {
            self.checkpoint();
            self.score.voices = Default::default();
            self.score.source = None;
            self.score.tracks.clear();
            self.score.active_track = None;
        }
    }
    /// Insert or remove `pitch` at the cursor. An existing pitch of the
    /// active voice is removed; otherwise the pitch enters the active voice
    /// of its own staff. A value longer than the measure is tied over the
    /// barline.
    #[cfg(test)]
    pub fn toggle(&mut self, pitch: u8, velocity: u8) -> Result<(), &'static str> {
        if pitch > 127 || velocity == 0 || velocity > 127 {
            return Err("Note MIDI invalide");
        }
        let vi = if self
            .chord_at(self.sel_voice, self.cursor)
            .is_some_and(|c| c.pitches.contains_key(&pitch))
        {
            self.sel_voice
        } else {
            staff_for(pitch) * 2 + self.voice()
        };
        self.toggle_in_voice(vi, pitch, velocity)
    }
    /// One explicitly entered rhythmic value is one engraved chord. Do not
    /// decompose it according to the import/quantization alignment rules.
    fn add_manual_group(
        score: &mut Score,
        layout: &nt::Layout,
        vi: usize,
        tick: u32,
        duration: u32,
        pitches: &BTreeMap<u8, u8>,
        flip: &BTreeSet<u8>,
    ) -> Result<(), &'static str> {
        if pitches.is_empty() || pitches.len() > MAX_CHORD || nt::value(duration).is_none() {
            return Err("Durée ou accord invalide");
        }
        if tick >= layout.end() || tick + duration > layout.start(layout.measure_of(tick) + 1) {
            return Err(
                "Durée au-delà de la mesure : choisissez une durée plus courte ou la mesure suivante",
            );
        }
        if !score.fits(layout, vi, tick, duration) {
            return Err("Durée en conflit avec une autre note de cette voix");
        }
        let existing = score.voices[vi].get(&tick);
        if existing.is_some_and(|c| c.duration != duration) {
            return Err("Durée différente de l’accord : sélectionnez-le pour le modifier");
        }
        let additions = pitches
            .keys()
            .filter(|p| existing.is_none_or(|c| !c.pitches.contains_key(p)))
            .count();
        if existing.map_or(0, |c| c.pitches.len()) + additions > MAX_CHORD {
            return Err("16 notes par accord au maximum");
        }
        if score.note_count() + additions > MAX_NOTES
            || score.total_note_count() + additions > 200_000
        {
            return Err("Limite de notes atteinte");
        }
        score.prune_ties_near(vi, tick);
        let c = score.voices[vi].entry(tick).or_insert_with(|| Chord {
            duration,
            pitches: BTreeMap::new(),
            tie: false,
            flip: BTreeSet::new(),
        });
        for (&pitch, &velocity) in pitches {
            if let std::collections::btree_map::Entry::Vacant(slot) = c.pitches.entry(pitch) {
                slot.insert(velocity);
                if flip.contains(&pitch) {
                    c.flip.insert(pitch);
                }
            }
        }
        Ok(())
    }
    /// Move the insertion caret without inheriting a nearby chord's duration.
    pub(crate) fn entry_seek(&mut self, tick: u32, staff: usize, pitch: u8) {
        self.cancel_pending();
        self.cursor = tick.min(self.layout().end() - 1);
        self.sel_voice = staff.min(1) * 2 + self.voice();
        self.selected_pitch = pitch.min(127);
    }
    pub(crate) fn advance_entry(&mut self, duration: u32) {
        self.entry_seek(
            self.cursor.saturating_add(duration),
            self.staff(),
            self.selected_pitch,
        );
    }
    pub(crate) fn insert_on_staff(
        &mut self,
        tick: u32,
        staff: usize,
        pitch: u8,
        diatonic: i16,
    ) -> Result<(), &'static str> {
        if pitch > 127 || staff > 1 || tick >= self.layout().end() {
            return Err("Note MIDI invalide");
        }
        let layout = self.layout();
        let vi = staff * 2 + self.voice();
        let key = layout.keys[layout.measure_of(tick)];
        let normal = nt::spell(pitch, key, false);
        let alternate = nt::spell(pitch, key, true);
        let flip = if normal.diatonic() == diatonic {
            false
        } else if alternate.diatonic() == diatonic {
            true
        } else {
            return Err("Altération non représentable à cette position");
        };
        let mut next = self.score.clone();
        let spelling = if flip {
            BTreeSet::from([pitch])
        } else {
            BTreeSet::new()
        };
        Self::add_manual_group(
            &mut next,
            &layout,
            vi,
            tick,
            self.duration,
            &BTreeMap::from([(pitch, 100)]),
            &spelling,
        )?;
        if next != self.score {
            self.checkpoint();
            self.score = next;
        }
        self.entry_seek(tick, staff, pitch);
        Ok(())
    }
    pub(crate) fn insert_keyboard(&mut self, advance: bool) -> Result<(), &'static str> {
        let pitch = self.selected_pitch;
        let key = self.layout().keys[self.layout().measure_of(self.cursor)];
        let diatonic = nt::spell(pitch, key, false).diatonic();
        self.insert_on_staff(self.cursor, self.staff(), pitch, diatonic)?;
        if advance {
            self.advance_entry(self.duration);
        }
        Ok(())
    }
    #[cfg(test)]
    fn toggle_in_voice(&mut self, vi: usize, pitch: u8, velocity: u8) -> Result<(), &'static str> {
        let layout = self.layout();
        if let Some(c) = self.chord_at(vi, self.cursor) {
            if !c.pitches.contains_key(&pitch) {
                if c.pitches.len() >= MAX_CHORD {
                    return Err("16 notes par accord au maximum");
                }
                if self.score.note_count() >= MAX_NOTES {
                    return Err("Limite de 20 000 notes atteinte");
                }
            }
            self.checkpoint();
            let c = self.score.voices[vi].get_mut(&self.cursor).unwrap();
            if c.pitches.remove(&pitch).is_none() {
                c.pitches.insert(pitch, velocity);
                self.selected_pitch = pitch;
                if self.accidental.is_some_and(|a| a != 0)
                    && nt::spell(pitch, layout.keys[layout.measure_of(self.cursor)], true).alter
                        == self.accidental.unwrap()
                {
                    c.flip.insert(pitch);
                }
            } else {
                c.flip.remove(&pitch);
            }
            if c.pitches.is_empty() {
                self.score.voices[vi].remove(&self.cursor);
            }
            self.sel_voice = vi;
            return Ok(());
        }
        let mut flip = BTreeSet::new();
        if self.accidental.is_some_and(|a| a != 0)
            && nt::spell(pitch, layout.keys[layout.measure_of(self.cursor)], true).alter
                == self.accidental.unwrap()
        {
            flip.insert(pitch);
        }
        let mut next = self.score.clone();
        next.place(
            &layout,
            vi,
            self.cursor,
            self.duration,
            &BTreeMap::from([(pitch, velocity)]),
            &flip,
            false,
        )?;
        if next.note_count() > MAX_NOTES {
            return Err("Limite de 20 000 notes atteinte");
        }
        self.checkpoint();
        self.score = next;
        self.sel_voice = vi;
        self.selected_pitch = pitch;
        Ok(())
    }
    pub fn resize(&mut self, duration: u32) -> Result<(), &'static str> {
        if nt::value(duration).is_none() {
            return Err("Durée invalide");
        }
        if let Some(c) = self.chord_at(self.sel_voice, self.cursor)
            && c.duration != duration
        {
            if !self
                .score
                .fits(&self.layout(), self.sel_voice, self.cursor, duration)
            {
                return Err("Durée hors mesure ou chevauchement");
            }
            self.checkpoint();
            self.score.voices[self.sel_voice]
                .get_mut(&self.cursor)
                .unwrap()
                .duration = duration;
            self.score.prune_ties_near(self.sel_voice, self.cursor);
        }
        self.duration = duration;
        Ok(())
    }
    pub fn delete(&mut self) {
        if self.chord_at(self.sel_voice, self.cursor).is_some() {
            self.checkpoint();
            self.score.voices[self.sel_voice].remove(&self.cursor);
            self.score.prune_ties_near(self.sel_voice, self.cursor);
        }
    }
    /// Toggle the tie from the selected chord to the following one.
    pub fn toggle_tie(&mut self) -> Result<(), &'static str> {
        let vi = self.sel_voice;
        let Some(c) = self.chord_at(vi, self.cursor) else {
            return Err("Sélectionnez une note existante");
        };
        let next = self.cursor + c.duration;
        let linked = self.score.voices[vi]
            .get(&next)
            .is_some_and(|n| n.pitches.keys().any(|p| c.pitches.contains_key(p)));
        if !c.tie && !linked {
            return Err("Aucune note identique ne suit immédiatement dans cette voix");
        }
        self.checkpoint();
        let c = self.score.voices[vi].get_mut(&self.cursor).unwrap();
        c.tie = !c.tie;
        Ok(())
    }
    pub fn flip_enharmonic(&mut self) -> Result<(), &'static str> {
        let (vi, p) = (self.sel_voice, self.selected_pitch);
        if !self
            .chord_at(vi, self.cursor)
            .is_some_and(|c| c.pitches.contains_key(&p))
        {
            return Err("Sélectionnez une note existante");
        }
        self.checkpoint();
        let c = self.score.voices[vi].get_mut(&self.cursor).unwrap();
        if !c.flip.remove(&p) {
            c.flip.insert(p);
        }
        Ok(())
    }
    pub fn cycle_accidental(&mut self) {
        self.accidental = match self.accidental {
            None => Some(1),
            Some(1) => Some(-1),
            Some(-1) => Some(0),
            _ => None,
        };
    }
    fn with_measure_attr(
        &mut self,
        change: impl FnOnce(&mut Score, u16),
    ) -> Result<(), &'static str> {
        let m = self.layout().measure_of(self.cursor) as u16;
        let mut next = self.score.clone();
        change(&mut next, m);
        if !next.valid() {
            return Err("Des notes franchiraient la barre de mesure");
        }
        if next != self.score {
            self.checkpoint();
            self.score = next;
            self.clamp_cursor();
        }
        Ok(())
    }
    /// Cycle the time signature from the cursor measure onwards.
    pub fn cycle_signature(&mut self) -> Result<(), &'static str> {
        let l = self.layout();
        let m = l.measure_of(self.cursor);
        let cur = l.sigs[m];
        let i = nt::SIGNATURES
            .iter()
            .position(|&s| s == cur)
            .map_or(0, |i| (i + 1) % nt::SIGNATURES.len());
        let sig = nt::SIGNATURES[i];
        let prev = if m == 0 { None } else { Some(l.sigs[m - 1]) };
        self.with_measure_attr(|s, m| {
            if prev == Some(sig) {
                s.times.remove(&m);
            } else {
                s.times.insert(m, sig);
            }
        })
    }
    /// Change the key signature from the cursor measure onwards.
    pub fn adjust_key(&mut self, delta: i8) -> Result<(), &'static str> {
        let l = self.layout();
        let m = l.measure_of(self.cursor);
        let k = (l.keys[m] + delta).clamp(-7, 7);
        let prev = if m == 0 { None } else { Some(l.keys[m - 1]) };
        self.with_measure_attr(|s, m| {
            if prev == Some(k) {
                s.keys.remove(&m);
            } else {
                s.keys.insert(m, k);
            }
        })
    }
    pub fn attack(&mut self, pitch: u8, velocity: u8) {
        if self.step_entry
            && self.capture.is_none()
            && pitch <= 127
            && (1..=127).contains(&velocity)
            && self.pending.len() < MAX_CHORD
        {
            self.first_attack
                .get_or_insert_with(std::time::Instant::now);
            self.pending.entry(pitch).or_insert(velocity);
        }
    }
    pub fn finish_chord(&mut self) -> Result<(), &'static str> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut self.pending);
        let elapsed = self.first_attack.take().map(|t| t.elapsed().as_secs_f64());
        if !self.step_entry {
            return Ok(());
        }
        let duration = if self.auto_duration {
            elapsed.map_or(self.duration, |s| quantized_duration(s, self.bpm()))
        } else {
            self.duration
        };
        let layout = self.layout();
        let mut next = self.score.clone();
        for staff in 0..2 {
            let part: BTreeMap<u8, u8> = pending
                .iter()
                .filter(|&(&p, _)| staff_for(p) == staff)
                .map(|(&p, &v)| (p, v))
                .collect();
            if !part.is_empty() {
                Self::add_manual_group(
                    &mut next,
                    &layout,
                    staff * 2 + self.voice(),
                    self.cursor,
                    duration,
                    &part,
                    &BTreeSet::new(),
                )?;
            }
        }
        if next.note_count() > MAX_NOTES {
            return Err("Limite de 20 000 notes atteinte");
        }
        if next != self.score {
            self.checkpoint();
            self.score = next;
        }
        self.selected_pitch = *pending.keys().next().unwrap();
        self.sel_voice = staff_for(self.selected_pitch) * 2 + self.voice();
        self.advance_entry(duration);
        Ok(())
    }
    pub fn cancel_pending(&mut self) {
        self.first_attack = None;
        self.pending.clear();
    }
    pub fn pending(&self) -> impl Iterator<Item = u8> + '_ {
        self.pending.keys().copied()
    }
    /// Commit a quantized real-time capture, replacing what both staves held
    /// in the captured range. Undoable as a single step.
    pub fn commit_capture(
        &mut self,
        notes: Vec<capture::Raw>,
    ) -> Result<capture::Report, &'static str> {
        if notes.is_empty() {
            return Err("Aucune note capturée");
        }
        let opts = capture::Options {
            grid: self.quant_grid,
            triplets: self.detect_triplets,
        };
        let mut next = self.score.clone();
        let report = capture::commit(&mut next, notes, opts);
        if !next.valid() {
            return Err("Capture hors des limites de la partition");
        }
        if report.placed == 0 {
            return Err("Aucune note capturée dans les mesures disponibles");
        }
        self.checkpoint();
        self.score = next;
        self.select(report.from);
        Ok(report)
    }
    /// Replace the score by an opened document or an imported file.
    /// Undo history is document-local; never overwrite another document through undo.
    pub fn replace_score(&mut self, score: Score, document: Option<(PathBuf, Snapshot)>) {
        self.cancel_pending();
        self.undo.clear();
        self.redo.clear();
        self.score = score;
        self.playback_mode = PlaybackMode::Auto;
        self.saved = self.score.clone();
        self.document = document;
        self.cursor = 0;
        self.sel_voice = 0;
        self.refresh_selection();
    }
    pub fn document_path(&self) -> Option<&Path> {
        self.document.as_ref().map(|(p, _)| p.as_path())
    }
    /// Save the native document. A new document receives a unique name and
    /// is never written over an existing file; an opened document is only
    /// replaced if nobody changed it since it was read.
    pub fn save_document_in(&mut self, dir: &Path) -> Result<PathBuf, String> {
        let text = self.score.document();
        if text.len() as u64 > Self::DRAFT_LIMIT
            || Score::from_document(&text).as_ref() != Some(&self.score)
        {
            return Err("Validation du document échouée".into());
        }
        if let Some((path, snap)) = &mut self.document {
            snap.replace(path, Self::DRAFT_LIMIT, |b| {
                b.extend_from_slice(text.as_bytes());
                Ok(())
            })
            .map_err(|e| format!("{e} ({})", path.display()))?;
            let path = path.clone();
            self.mark_saved();
            return Ok(path);
        }
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let path = crate::persistence::publish_unique(dir, text.as_bytes(), |i| {
            if i == 0 {
                "Partition libre.osscore".into()
            } else {
                format!("Partition libre-{i:03}.osscore")
            }
        })
        .map_err(|e| e.to_string())?;
        self.document = Some((path.clone(), Snapshot::Present(text)));
        self.mark_saved();
        Ok(path)
    }
    pub fn save_document_at(&mut self, path: &Path) -> Result<PathBuf, String> {
        if self.document_path() == Some(path) {
            return self.save_document_in(path.parent().unwrap_or(Path::new(".")));
        }
        let text = self.score.document();
        if text.len() as u64 > Self::DRAFT_LIMIT
            || Score::from_document(&text).as_ref() != Some(&self.score)
        {
            return Err("Validation du document échouée".into());
        }
        let path =
            crate::persistence::publish_named(path, text.as_bytes()).map_err(|e| e.to_string())?;
        self.document = Some((path.clone(), Snapshot::Present(text)));
        self.mark_saved();
        Ok(path)
    }
    /// Open a native document (OSD2/OSD1) or import MIDI/MusicXML.
    pub fn open_path(&mut self, path: &Path) -> Result<String, String> {
        let bytes = crate::persistence::read_regular_bytes(path, 64 * 1024 * 1024)
            .map_err(|e| e.to_string())?;
        if bytes.starts_with(b"OSD") {
            let text = String::from_utf8(bytes).map_err(|_| "Document illisible".to_string())?;
            let score = Score::from_document(&text)
                .or_else(|| Self::decode_draft(&text).map(|e| e.score))
                .ok_or("Document de partition illisible ou version inconnue")?;
            let snap = Snapshot::Present(text);
            let doc = text_is_native(&snap).then(|| (path.to_path_buf(), snap));
            self.replace_score(score, doc);
            return Ok(format!("Partition ouverte : {}", path.display()));
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("partition");
        self.import_bytes(&bytes, name)
    }
    pub(crate) fn import_bytes(&mut self, bytes: &[u8], name: &str) -> Result<String, String> {
        let imported = crate::free_score_import::import(bytes, name)?;
        let summary = imported.summary();
        self.replace_score(imported.score, None);
        self.saved = Score::default();
        Ok(summary)
    }
    /// Exact export of the authoritative model.
    pub fn musicxml(&self, bpm: u32, program: u8) -> Result<Vec<u8>, &'static str> {
        crate::free_score_tracks::musicxml(&self.with_bpm(bpm)?, program)
    }
    pub fn midi(&self, bpm: u32, program: u8) -> Result<Vec<u8>, &'static str> {
        let score = self.with_bpm(bpm)?;
        if let Some(bytes) = crate::free_score_tracks::edited_midi(&score)? {
            return Ok(bytes);
        }
        crate::free_score_export::midi(&score, program, false)
    }
    /// Audition SMF; an empty score yields a tempo-only track.
    pub fn playback_midi(&self, program: u8) -> Result<Vec<u8>, &'static str> {
        crate::free_score_export::midi(&self.score, program.min(127), true)
    }
    fn with_bpm(&self, bpm: u32) -> Result<Score, &'static str> {
        if !(20..=400).contains(&bpm) {
            return Err("Tempo ou instrument invalide");
        }
        let mut s = self.score.clone();
        s.bpm = bpm;
        Ok(s)
    }
}

fn text_is_native(snap: &Snapshot) -> bool {
    snap.text().is_some_and(|t| t.starts_with("OSD2\nscore\n"))
}

/// Step-entry automatic duration, in ticks, from the held time.
fn quantized_duration(seconds: f64, bpm: u32) -> u32 {
    let ticks = seconds * f64::from(bpm) / 60. * f64::from(nt::TPQ);
    [6u32, 12, 18, 24, 36, 48, 72, 96]
        .into_iter()
        .min_by(|a, b| {
            (f64::from(*a) - ticks)
                .abs()
                .total_cmp(&(f64::from(*b) - ticks).abs())
        })
        .unwrap_or(24)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "osyn-score-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        root
    }
    #[test]
    fn chord_step_entry_undo_export_and_bounds() {
        let mut e = Editor {
            step_entry: true,
            ..Default::default()
        };
        e.attack(60, 80);
        e.attack(64, 100);
        e.attack(67, 110);
        e.finish_chord().unwrap();
        assert_eq!(e.cursor, 24);
        assert_eq!(e.chord_at(0, 0).unwrap().pitches.len(), 3);
        e.select(12);
        assert!(e.toggle(62, 90).is_err());
        e.select(24);
        e.toggle(72, 90).unwrap();
        e.resize(48).unwrap();
        assert!(e.dirty());
        e.undo();
        assert_eq!(e.chord_at(0, 24).unwrap().duration, 24);
        e.redo();
        assert_eq!(e.chord_at(0, 24).unwrap().duration, 48);
        let x = String::from_utf8(e.musicxml(120, 0).unwrap()).unwrap();
        assert_eq!(x.matches("<chord/>").count(), 2);
        assert!(x.contains("<rest"));
        let m = e.midi(120, 0).unwrap();
        assert_eq!(&m[..4], b"MThd");
        assert!(m.windows(3).any(|w| w == [0x90, 60, 80]));
        e.mark_saved();
        assert!(!e.dirty());
        e.clear();
        assert!(e.dirty());
        e.undo();
        assert!(!e.dirty());
        let end = e.layout().end();
        e.select(end - 1);
        assert!(e.toggle(60, 100).is_err());
    }
    #[test]
    fn transpose_replace_tempo_and_dotted_duration_are_undoable() {
        let mut e = Editor {
            step_entry: true,
            ..Default::default()
        };
        e.toggle(60, 80).unwrap();
        e.toggle(64, 100).unwrap();
        e.select_pitch(60);
        e.move_selected(1).unwrap();
        assert_eq!(e.chord_at(0, 0).unwrap().pitches[&61], 80);
        e.adjust_velocity(5).unwrap();
        assert_eq!(e.chord_at(0, 0).unwrap().pitches[&61], 85);
        e.attack(62, 90);
        e.finish_chord().unwrap();
        assert_eq!(
            e.chord_at(0, 0)
                .unwrap()
                .pitches
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            [61, 62, 64]
        );
        e.select(0);
        e.toggle_dot().unwrap();
        assert_eq!(e.end_tick(), 36);
        e.adjust_bpm(25);
        assert_eq!(e.bpm(), 125);
        assert!(
            String::from_utf8(e.musicxml(e.bpm(), 0).unwrap())
                .unwrap()
                .contains("<type>quarter</type><dot/>")
        );
        e.undo();
        assert_eq!(e.bpm(), 100);
        e.undo();
        assert_eq!(e.end_tick(), 24);
        e.redo();
        assert_eq!(e.end_tick(), 36);
        e.mark_saved();
        assert!(!e.dirty());
        e.adjust_bpm(5);
        e.discard_changes();
        assert!(!e.dirty());
        e.cycle_rhythm();
        assert_eq!(e.rhythm_style, Some(0));
        for _ in 0..5 {
            e.cycle_rhythm();
        }
        assert_eq!(e.rhythm_style, None);
    }
    #[test]
    fn duration_quantization_at_two_tempos() {
        for (s, n) in [
            (0.125, 6),
            (0.25, 12),
            (0.375, 18),
            (0.5, 24),
            (0.75, 36),
            (1., 48),
            (1.5, 72),
            (2., 96),
        ] {
            assert_eq!(quantized_duration(s, 120), n);
            assert_eq!(quantized_duration(s * 2., 60), n);
        }
        assert_eq!(quantized_duration(0.01, 120), 6);
    }
    #[test]
    fn independent_voices_ties_triplets_and_signatures() {
        let mut e = Editor::default();
        // Right hand: a half note in voice 1 against two quarters in voice 2.
        e.resize(48).unwrap();
        e.toggle(72, 90).unwrap();
        e.set_voice(1);
        e.resize(24).unwrap();
        e.toggle(64, 70).unwrap();
        e.select(24);
        e.toggle(65, 70).unwrap();
        // Left hand: independent triplet eighths.
        e.set_voice(0);
        e.select(0);
        e.select_pitch(48);
        assert_eq!(e.sel_voice, 2);
        e.resize(8).unwrap();
        for t in [0, 8, 16] {
            e.select(t);
            e.toggle(48, 80).unwrap();
        }
        assert_eq!(e.score().voices[0].len(), 1);
        assert_eq!(e.score().voices[1].len(), 2);
        assert_eq!(e.score().voices[2].len(), 3);
        // A whole note entered on beat 3 is tied over the barline.
        e.select(48);
        e.resize(96).unwrap();
        e.toggle(76, 90).unwrap();
        assert!(e.chord_at(0, 48).unwrap().tie);
        assert_eq!(e.chord_at(0, 96).unwrap().duration, 48);
        assert!(e.score().tied_from_previous(0, 96, 76));
        // Changing the signature of measure 1 would cut the tie: refused.
        e.select(0);
        assert!(e.cycle_signature().is_err());
        e.select(96 * 3);
        e.cycle_signature().unwrap();
        assert_eq!(e.layout().sigs[3], (3, 4));
        e.adjust_key(-3).unwrap();
        assert_eq!(e.layout().keys[3], -3);
        let midi = crate::midi::parse(&e.midi(120, 0).unwrap(), "v.mid").unwrap();
        let tied = midi.notes.iter().find(|n| n.pitch == 76).unwrap();
        assert!((tied.end - tied.start - 2.).abs() < 1e-6);
        assert_eq!(midi.notes.iter().filter(|n| n.pitch == 48).count(), 3);
        // Superposed chord navigation crosses voices.
        e.select(0);
        e.select_pitch(48);
        e.cycle_stack(true);
        assert_eq!((e.selected_pitch, e.sel_voice), (64, 1));
        e.cycle_stack(true);
        assert_eq!((e.selected_pitch, e.sel_voice), (72, 0));
        e.flip_enharmonic().unwrap();
        e.toggle_tie().unwrap_err();
    }
    #[test]
    fn draft_roundtrip_migration_and_concurrent_write_safety() {
        let root = temp("draft");
        let path = root.join("draft.tsv");
        let mut editor = Editor::load_draft(&path);
        editor.toggle(60, 73).unwrap();
        editor.mark_saved();
        editor.move_ticks(24);
        editor.toggle(67, 94).unwrap();
        editor.adjust_bpm(20);
        editor.auto_duration = true;
        editor.step_entry = true;
        editor.save_draft(&path).unwrap();
        // A simple single-voice draft keeps the legacy format.
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .starts_with("OSD1\n")
        );
        let mut first = Editor::load_draft(&path);
        let mut second = Editor::load_draft(&path);
        assert!(first.dirty());
        assert_eq!(first.encode_draft(), editor.encode_draft());
        assert_eq!(first.chord_at(0, 24).unwrap().pitches[&67], 94);
        assert_eq!(first.bpm(), 120);
        assert!(first.auto_duration);
        // Undo history is persisted next to the draft.
        assert_eq!(first.undo.len(), editor.undo.len());
        first.undo();
        assert_eq!(first.bpm(), 100);
        first.redo();
        // A second voice requires OSD2, migrated without loss.
        first.set_voice(1);
        first.select(48);
        first.toggle(72, 81).unwrap();
        first.save_draft(&path).unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .starts_with("OSD2\n")
        );
        second.adjust_bpm(5);
        assert!(second.save_draft(&path).is_err());
        let mut reloaded = Editor::load_draft(&path);
        assert_eq!(reloaded.encode_draft(), first.encode_draft());
        assert_eq!(reloaded.chord_at(1, 48).unwrap().pitches[&72], 81);
        reloaded.discard_changes();
        assert_eq!(reloaded.chord_count(), 1);
        assert!(!reloaded.dirty());
        reloaded.save_draft(&path).unwrap();
        assert!(!Editor::load_draft(&path).dirty());
        assert_eq!(Editor::load_draft(&path).chord_count(), 1);
        std::fs::write(
            &path,
            "OSD1\n0 4 60 0 0 0 0 0 0\n100 1\n15 4 1 60 80\n100 0\n",
        )
        .unwrap();
        let mut bad = Editor::load_draft(&path);
        assert_eq!(bad.chord_count(), 0);
        bad.toggle(60, 90).unwrap();
        assert!(bad.save_draft(&path).is_err());
        assert!(std::fs::read_to_string(&path).unwrap().contains("15 4 1"));
        // Legacy chords spanning both staves are split per staff.
        std::fs::write(
            &path,
            "OSD1\n0 4 60 1 0 0 0 0 0\n100 1\n4 8 2 48 70 72 90\n100 0\n",
        )
        .unwrap();
        let legacy = Editor::load_draft(&path);
        assert_eq!(legacy.chord_at(0, 24).unwrap().duration, 48);
        assert_eq!(legacy.chord_at(2, 24).unwrap().pitches[&48], 70);
        assert_eq!(legacy.accidental, Some(1));
        assert_eq!(
            legacy.encode_draft(),
            std::fs::read_to_string(&path).unwrap()
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn native_document_association_survives_draft_restart_without_overwriting_changes() {
        let root = temp("document-link");
        let draft = root.join("draft.tsv");
        let mut e = Editor::load_draft(&draft);
        e.toggle(60, 90).unwrap();
        let path = e.save_document_in(&root).unwrap();
        e.toggle(62, 90).unwrap();
        e.save_draft(&draft).unwrap();
        let mut restored = Editor::load_draft(&draft);
        assert_eq!(restored.document_path(), Some(path.as_path()));
        assert!(restored.dirty());
        assert_eq!(restored.score(), e.score());
        assert_eq!(restored.save_document_in(&root).unwrap(), path);
        restored.save_draft(&draft).unwrap();
        let replacement = "OSD2\nscore\nbpm 90\ntime 0 4 4\nkey 0 0\nend\n";
        std::fs::write(&path, replacement).unwrap();
        let mut recovered = Editor::load_draft(&draft);
        assert!(recovered.document_path().is_none());
        assert!(recovered.dirty());
        assert_eq!(recovered.score(), restored.score());
        let next = recovered.save_document_in(&root).unwrap();
        assert_ne!(next, path);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), replacement);
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn native_document_never_overwrites_and_detects_conflicts() {
        let root = temp("doc");
        let mut e = Editor::default();
        e.toggle(60, 90).unwrap();
        e.select(0);
        e.cycle_signature().unwrap();
        let first = e.save_document_in(&root).unwrap();
        assert!(!e.dirty());
        let mut other = Editor::default();
        other.toggle(62, 90).unwrap();
        let second = other.save_document_in(&root).unwrap();
        assert_ne!(first, second);
        e.toggle(64, 90).unwrap();
        assert_eq!(e.save_document_in(&root).unwrap(), first);
        // A third party edits the opened document: our save is refused.
        let mut reopened = Editor::default();
        reopened.open_path(&first).unwrap();
        assert_eq!(reopened.score(), e.score());
        assert_eq!(reopened.layout().sigs[0], (3, 4));
        std::fs::write(&first, "OSD2\nscore\nbpm 90\ntime 0 4 4\nkey 0 0\nend\n").unwrap();
        reopened.toggle(65, 90).unwrap();
        assert!(reopened.save_document_in(&root).is_err());
        assert!(std::fs::read_to_string(&first).unwrap().contains("bpm 90"));
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn empty_draft_keeps_controls_and_explicit_staff_roundtrips() {
        let root = temp("empty-controls");
        let path = root.join("draft.tsv");
        let mut e = Editor::load_draft(&path);
        e.step_entry = true;
        e.auto_duration = true;
        e.latency_ms = 25;
        e.click_track = true;
        e.save_draft(&path).unwrap();
        let mut e = Editor::load_draft(&path);
        assert!(e.step_entry && e.auto_duration && e.click_track);
        assert_eq!(e.latency_ms, 25);
        assert_eq!(e.note_count(), 0);
        // Middle C is drawable on either staff. Mouse entry keeps the clicked staff.
        let d = nt::spell(60, 0, false).diatonic();
        e.insert_on_staff(0, 1, 60, d).unwrap();
        assert_eq!(e.sel_voice, 2);
        assert_eq!(e.chord_at(2, 0).unwrap().pitches[&60], 100);
        assert!(e.chord_at(0, 0).is_none());
        e.insert_on_staff(0, 1, 60, d).unwrap();
        assert_eq!(e.note_count(), 1);
        e.save_draft(&path).unwrap();
        let restored = Editor::load_draft(&path);
        assert_eq!(restored.score(), e.score());
        assert_eq!(restored.sel_voice, 2);
        assert_eq!(restored.encode_draft(), e.encode_draft());
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn document_open_resets_undo_and_two_staff_chords_use_lossless_format() {
        let root = temp("document-history");
        let mut e = Editor::default();
        for p in 40..49 {
            e.toggle(p, 90).unwrap();
        }
        for p in 60..69 {
            e.toggle(p, 90).unwrap();
        }
        assert_eq!(e.note_count(), 18);
        let draft = root.join("draft.tsv");
        e.save_draft(&draft).unwrap();
        assert!(
            std::fs::read_to_string(&draft)
                .unwrap()
                .starts_with("OSD2\n")
        );
        assert_eq!(Editor::load_draft(&draft).score(), e.score());
        let first = e.save_document_in(&root).unwrap();
        let mut other = Editor::default();
        other.toggle(77, 90).unwrap();
        let second = other.save_document_in(&root).unwrap();
        e.open_path(&second).unwrap();
        assert!(!e.can_undo() && !e.can_redo());
        e.undo();
        assert_eq!(e.note_count(), 1);
        assert_eq!(e.save_document_in(&root).unwrap(), second);
        assert_eq!(
            Score::from_document(&std::fs::read_to_string(&first).unwrap())
                .unwrap()
                .note_count(),
            18
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn small_duration_grid_and_note_count_are_consistent() {
        let mut e = Editor::default();
        e.choose_base(6).unwrap();
        e.toggle_dot().unwrap();
        assert_eq!((e.duration, e.grid()), (9, 3));
        e.choose_base(3).unwrap();
        assert_eq!(e.duration, 3);
        assert!(e.toggle_dot().is_err());
        assert_eq!(e.duration, 3);
        e.toggle_triplet().unwrap();
        assert_eq!((e.duration, e.grid()), (2, 2));
        e.toggle_triplet().unwrap();
        assert_eq!(e.duration, 3);
    }
    #[test]
    fn manual_note_entry_does_not_split_offbeat_values_or_duplicate_notes() {
        for &(duration, onset) in &[
            (24, 6),
            (48, 6),
            (36, 6),
            (12, 3),
            (18, 9),
            (8, 6),
            (3, 5),
            (2, 5),
            (96, 0),
        ] {
            let mut e = Editor {
                duration,
                ..Editor::default()
            };
            let d = nt::spell(60, 0, false).diatonic();
            e.insert_on_staff(onset, 0, 60, d).unwrap();
            assert_eq!(e.score().note_count(), 1, "{duration} at {onset}");
            assert_eq!(e.chord_at(0, onset).unwrap().duration, duration);
            assert!(!e.chord_at(0, onset).unwrap().tie);
            let before = e.score().clone();
            e.insert_on_staff(onset, 0, 60, d).unwrap();
            assert_eq!(e.score(), &before);
            assert!(e.score().valid());
            e.undo();
            assert_eq!(e.note_count(), 0);
            e.redo();
            assert_eq!(e.score(), &before);
            let midi = crate::midi::parse(&e.midi(120, 0).unwrap(), "manual").unwrap();
            assert_eq!(midi.notes.len(), 1);
            let restored = Score::from_document(&e.score().document()).unwrap();
            assert_eq!(restored, before);
        }
    }
    #[test]
    fn manual_keyboard_and_piano_entry_advance_without_modifying_other_notes() {
        let mut e = Editor::default();
        e.insert_keyboard(true).unwrap();
        assert_eq!((e.note_count(), e.cursor), (1, 24));
        e.move_pitch(2);
        e.insert_keyboard(false).unwrap();
        assert_eq!((e.note_count(), e.cursor), (2, 24));
        e.move_pitch(2);
        e.insert_keyboard(true).unwrap();
        assert_eq!((e.note_count(), e.cursor), (3, 48));
        e.choose_base_for(48, false).unwrap();
        assert_eq!(e.chord_at(0, 24).unwrap().duration, 24);
        e.insert_keyboard(true).unwrap();
        assert_eq!((e.note_count(), e.cursor), (4, 96));
        e.step_entry = true;
        e.duration = 24;
        e.attack(60, 90);
        for _ in 0..10 {
            e.attack(60, 90);
        }
        e.finish_chord().unwrap();
        e.finish_chord().unwrap();
        assert_eq!((e.note_count(), e.cursor), (5, 120));
        e.entry_seek(90, 0, 60);
        let before = e.score().clone();
        assert!(e.insert_keyboard(true).is_err());
        assert_eq!(e.score(), &before);
        assert_eq!(e.cursor, 90);
    }
    #[test]
    fn cursor_keeps_remaining_fraction_of_measure_and_editing_does_not_revive_ties() {
        let mut e = Editor::default();
        e.entry_seek(72, 0, 60);
        e.duration = 18;
        e.insert_keyboard(true).unwrap();
        assert_eq!(e.cursor, 90);
        e.choose_base_for(6, false).unwrap();
        assert_eq!(e.duration, 9); // Existing dotted modifier is retained.
        e.toggle_dot_for(false).unwrap();
        e.insert_keyboard(true).unwrap();
        assert_eq!(e.cursor, 96);
        assert_eq!(e.note_count(), 2);

        let mut e = Editor::default();
        e.insert_keyboard(true).unwrap();
        e.insert_keyboard(false).unwrap();
        e.select_note(0, 0, 60);
        e.toggle_tie().unwrap();
        assert_eq!(crate::free_score_export::sounding(e.score()).len(), 1);
        e.select_note(0, 24, 60);
        e.remove_selected();
        assert!(!e.chord_at(0, 0).unwrap().tie);
        e.undo();
        assert!(e.chord_at(0, 0).unwrap().tie);
        e.redo();
        assert!(!e.chord_at(0, 0).unwrap().tie);
        e.entry_seek(24, 0, 60);
        e.insert_keyboard(false).unwrap();
        assert_eq!(crate::free_score_export::sounding(e.score()).len(), 2);
        e.select_note(0, 0, 60);
        e.toggle_tie().unwrap();
        e.resize(12).unwrap();
        assert!(!e.chord_at(0, 0).unwrap().tie);
        e.resize(24).unwrap();
        assert_eq!(crate::free_score_export::sounding(e.score()).len(), 2);
    }
    #[test]
    fn multi_edit_clipboard_is_atomic_and_undoable() {
        let mut e = Editor::default();
        e.insert_keyboard(true).unwrap();
        e.insert_keyboard(true).unwrap();
        e.select_note(0, 0, 60);
        e.toggle_tie().unwrap();
        let notes = BTreeSet::from([(0, 0, 60), (0, 24, 60)]);
        let original = e.score().clone();
        let moved = e.transpose_notes(&notes, 2).unwrap();
        assert_eq!(moved, BTreeSet::from([(0, 0, 62), (0, 24, 62)]));
        assert!(e.chord_at(0, 0).unwrap().tie);
        e.undo();
        assert_eq!(e.score(), &original);
        e.redo();
        assert!(e.chord_at(0, 0).unwrap().pitches.contains_key(&62));
        let before = e.score().clone();
        assert!(e.resize_notes(&moved, 48).is_err());
        assert_eq!(e.score(), &before);
        let clip = e.copy_notes(&moved);
        e.entry_seek(24, 0, 62);
        assert!(e.paste_notes(&clip).is_err());
        assert_eq!(e.score(), &before);
        e.entry_seek(48, 0, 62);
        let pasted = e.paste_notes(&clip).unwrap();
        assert_eq!(pasted, BTreeSet::from([(0, 48, 62), (0, 72, 62)]));
        assert!(e.chord_at(0, 48).unwrap().tie);
        assert_eq!(e.note_count(), 4);
        assert_eq!(e.delete_notes(&moved), 2);
        assert_eq!(e.note_count(), 2);
        e.undo();
        assert_eq!(e.note_count(), 4);
        e.undo();
        assert_eq!(e.note_count(), 2);
        assert_eq!(e.score(), &before);
        e.resize_notes(&moved, 12).unwrap();
        assert_eq!(e.chord_at(0, 0).unwrap().duration, 12);
        assert_eq!(e.chord_at(0, 24).unwrap().duration, 12);
        assert!(!e.chord_at(0, 0).unwrap().tie);
    }
    #[test]
    fn pending_cancel() {
        let mut e = Editor {
            step_entry: true,
            ..Default::default()
        };
        e.attack(60, 100);
        assert_eq!(e.pending().collect::<Vec<_>>(), vec![60]);
        e.cancel_pending();
        e.finish_chord().unwrap();
        assert_eq!(e.chord_count(), 0);
    }
}
