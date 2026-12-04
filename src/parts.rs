// SPDX-License-Identifier: AGPL-3.0-only
//! Explicit user-assigned instrument parts; never infer a hand from pitch or track number.
mod persistence;

use crate::midi::{Note, Song};
use crate::native_split::{self, NativeStroke};
use crate::persistence::Snapshot;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const HEADER: &str = "OPART1";
const HEADER_V2: &str = "OPART2";
const HEADER_V3: &str = "OPART3";
const HEADER_V4: &str = "OPART4";
const HEADER_V5: &str = "OPART5";
const HEADER_V6: &str = "OPART6";
const HEADER_V7: &str = "OPART7";
const HEADER_V8: &str = "OPART8";
const HEADER_V9: &str = "OPART9";
const MAX_BYTES: u64 = 16384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Unassigned,
    Left,
    Right,
    Both,
    Background,
    Discard,
}
impl Role {
    pub const OPTIONS: [Self; 6] = [
        Self::Unassigned,
        Self::Left,
        Self::Right,
        Self::Both,
        Self::Background,
        Self::Discard,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Unassigned => "Non attribué",
            Self::Left => "Gauche",
            Self::Right => "Droite",
            Self::Both => "Deux mains",
            Self::Background => "Fond",
            Self::Discard => "Ignoré",
        }
    }
    fn code(self) -> &'static str {
        match self {
            Self::Unassigned => "U",
            Self::Left => "L",
            Self::Right => "R",
            Self::Both => "B",
            Self::Background => "F",
            Self::Discard => "D",
        }
    }
    fn parse(value: &str) -> Option<Self> {
        match value {
            "U" => Some(Self::Unassigned),
            "L" => Some(Self::Left),
            "R" => Some(Self::Right),
            "B" => Some(Self::Both),
            "F" => Some(Self::Background),
            "D" => Some(Self::Discard),
            _ => None,
        }
    }
    pub fn playable(self, hand: Hand) -> bool {
        match hand {
            Hand::Both => matches!(
                self,
                Self::Unassigned | Self::Left | Self::Right | Self::Both
            ),
            Hand::Left => matches!(self, Self::Left | Self::Both),
            Hand::Right => matches!(self, Self::Right | Self::Both),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePaletteMode {
    Background,
    Left,
    Right,
    Custom,
}
impl NativePaletteMode {
    pub fn from_category_presence(
        background: bool,
        left: bool,
        right: bool,
        discard: bool,
    ) -> Self {
        let count = u8::from(background) + u8::from(left) + u8::from(right) + u8::from(discard);
        if count >= 2 || discard {
            return Self::Custom;
        }
        if background {
            Self::Background
        } else if left {
            Self::Left
        } else if right {
            Self::Right
        } else {
            Self::Custom
        }
    }
    #[cfg(test)]
    pub const fn native_selector(self) -> u8 {
        match self {
            Self::Background => 0,
            Self::Left => 1,
            Self::Right => 2,
            Self::Custom => 4,
        }
    }
    pub const fn columns(self) -> &'static [u8] {
        match self {
            Self::Background => &[0],
            Self::Left => &[1],
            Self::Right => &[2],
            Self::Custom => &[0, 1, 2],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hand {
    Both,
    Left,
    Right,
}
impl Hand {
    pub fn name(self) -> &'static str {
        match self {
            Self::Both => "Deux mains",
            Self::Left => "Gauche",
            Self::Right => "Droite",
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Both => Self::Left,
            Self::Left => Self::Right,
            Self::Right => Self::Both,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeCardPalette {
    /// uVar4 after background/left/right presence fallback.
    pub primary: u8,
    /// local_34 and local_38 after recombination. Equal -> a single
    /// localized color label; different -> native "custom" label.
    pub compare_a: u8,
    pub compare_b: u8,
    /// Actual note categories: background, left, right, discard.
    pub categories: [bool; 4],
}
impl NativeCardPalette {
    pub fn from_native_counts(
        slots: [u8; 3],
        has_background: bool,
        has_left: bool,
        has_right: bool,
    ) -> Self {
        let [background, left, right] = slots;
        let bg = if has_background { background } else { 6 };
        let right_or_bg = if has_right { right } else { bg };
        let mut compare_b = if right_or_bg == 6 { left } else { right_or_bg };
        let mut left_or_bg = left;
        if !has_left {
            compare_b = right_or_bg;
            left_or_bg = bg;
        }
        let mut compare_a = if left_or_bg == 6 { right } else { left_or_bg };
        let primary = if has_right {
            right
        } else {
            compare_a = left_or_bg;
            left_or_bg
        };
        Self {
            primary,
            compare_a,
            compare_b,
            categories: [has_background, has_left, has_right, false],
        }
    }
    pub fn with_discard(mut self, discard: bool) -> Self {
        self.categories[3] = discard;
        self
    }
    pub fn has_single_color(self) -> bool {
        self.compare_a == self.compare_b
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Part {
    pub track: u16,
    pub channel: u8,
}
impl Part {
    pub fn of(note: &Note) -> Self {
        Self {
            track: note.track,
            channel: note.channel,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitRule {
    pub from_ms: i64,
    pub threshold: u8,
    pub lower: Role,
    pub upper: Role,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewNote {
    pub source_order: Option<(u64, Option<u64>)>,
    pub start: f64,
    pub end: f64,
    pub pitch: u8,
}
pub const SPLIT_PREVIEW_LIMIT: usize = 2500;
const MAX_GESTURES: usize = 64;
#[derive(Clone, Copy, Debug)]
pub struct GestureRule {
    pub part: Part,
    pub stroke: NativeStroke,
    pub lower: Role,
    pub upper: Role,
}

/// Read-only view of one verified prepared track. Track numbers are
/// the original normalized indices, not the raw SMF card indices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedCard {
    pub(crate) track: u16,
    pub(crate) raw: Part,
    pub(crate) counts: [usize; 6],
    pub(crate) muted: bool,
    pub(crate) source_muted: bool,
    pub(crate) color: Option<u8>,
    pub(crate) hand_colors: [Option<u8>; 2],
    pub(crate) source_colors: [u8; 3],
    pub(crate) first_pitch: u8,
    pub(crate) program: Option<u8>,
    pub(crate) original_program: u8,
    pub(crate) source_program: Option<u8>,
}
impl PreparedCard {
    pub(crate) fn effective_program(&self) -> u8 {
        self.program
            .or(self.source_program)
            .unwrap_or(self.original_program)
    }
    pub(crate) fn palette_mode(&self) -> NativePaletteMode {
        let [_, left, right, both, background, discard] = self.counts;
        NativePaletteMode::from_category_presence(
            background > 0,
            left + both > 0,
            right + both > 0,
            discard > 0,
        )
    }
    pub(crate) fn color_slots(&self) -> [u8; 3] {
        [
            self.color.unwrap_or(self.source_colors[0]),
            self.hand_colors[0]
                .or(self.color)
                .unwrap_or(self.source_colors[1]),
            self.hand_colors[1]
                .or(self.color)
                .unwrap_or(self.source_colors[2]),
        ]
    }
    pub(crate) fn card_palette(&self) -> NativeCardPalette {
        let [unassigned, left, right, both, bg, discard] = self.counts;
        NativeCardPalette::from_native_counts(
            self.color_slots(),
            bg > 0 || (unassigned > 0 && left + right + both + discard == 0),
            left + both > 0,
            right + both > 0,
        )
        .with_discard(discard > 0)
    }
    pub(crate) fn uniform_role(&self) -> Option<Role> {
        let mut present = Role::OPTIONS
            .iter()
            .zip(self.counts)
            .filter(|(_, n)| *n != 0);
        let first = *present.next()?.0;
        present.next().is_none().then_some(first)
    }
}

pub struct Assignments {
    source: String,
    path: PathBuf,
    snapshot: Snapshot,
    revision: u64,
    duration: f64,
    parts: BTreeMap<Part, Role>,
    // Compact persisted role overrides by prepared track, bound to the
    // exact verified per-attack projection, not just the source pathname.
    prepared_roles: BTreeMap<(Part, u16), Role>,
    // Canonical runs keyed by source attack ID within each raw part.
    // Sparse even for long uniform passages; never infer from pitch.
    individual_roles: BTreeMap<Part, Vec<(u64, Role)>>,
    prepared_muted: BTreeSet<(Part, u16)>,
    prepared_colors: BTreeMap<(Part, u16), u8>,
    prepared_hand_colors: BTreeMap<(Part, u16), [Option<u8>; 2]>,
    prepared_programs: BTreeMap<(Part, u16), u8>,
    prepared_volumes: BTreeMap<(Part, u16), u8>,
    prepared_fingerprint: Option<String>,
    prepared_layout: Option<crate::midi::NativeSourceTimes>,
    native_playback: Option<crate::midi::NativeSourceTimes>,
    prepared_unresolved: bool,
    /// Immutable per-part note counts calculated once on song load.
    /// Rendering instrument cards must never rescan the entire MIDI score.
    note_counts: BTreeMap<Part, usize>,
    first_pitches: BTreeMap<Part, u8>,
    original_programs: BTreeMap<Part, u8>,
    split_previews: BTreeMap<Part, Vec<PreviewNote>>,
    splits: BTreeMap<Part, SplitRule>,
    gestures: Vec<GestureRule>,
    muted: BTreeSet<Part>,
    percussion_muted: bool,
    default_colors: BTreeMap<Part, u8>,
    colors: BTreeMap<Part, u8>,
    /// Per-hand palette indices (defaults 0 and 1).
    /// Store only overrides.
    hand_colors: BTreeMap<Part, [u8; 2]>,
    programs: BTreeMap<Part, u8>,
    volumes: BTreeMap<Part, u8>,
}
fn catalog_role(key: &str, hand_parts: &[String; 3]) -> Option<Role> {
    if hand_parts[1..].iter().any(|h| h == key) {
        Some(Role::Right)
    } else if hand_parts[0] == key {
        Some(Role::Left)
    } else {
        None
    }
}
fn identity(source: &str) -> String {
    let mut h = 0xcbf29ce484222325u64;
    for b in source.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}
fn encode(value: &str) -> String {
    value.bytes().map(|b| format!("{b:02x}")).collect()
}
/// Prepared ownership and fingerprint are both derived from the complete
/// source note set. Reject stale data or a partial mapping rather than
/// transferring a role to the wrong attack after a file replacement.
fn prepared_groups(
    song: &Song,
    times: &crate::midi::NativeSourceTimes,
) -> Option<(BTreeMap<u16, Part>, String)> {
    use sha2::{Digest, Sha256};
    let mut owners = BTreeMap::new();
    let mut ids = BTreeSet::new();
    let mut hash = Sha256::new();
    hash.update(b"OPART4-layout-v1");
    for note in &song.notes {
        if note.channel == 9 {
            continue;
        }
        let (id, raw_off) = note.source_order?;
        if !ids.insert(id) {
            return None;
        }
        let prepared = times.prepared_track(note)?;
        let &(start, end) = times.get(&id)?;
        let part = Part::of(note);
        if owners.insert(prepared, part).is_some_and(|old| old != part) {
            return None;
        }
        hash.update(id.to_le_bytes());
        hash.update(raw_off.unwrap_or(u64::MAX).to_le_bytes());
        hash.update(part.track.to_le_bytes());
        hash.update([part.channel, note.pitch, note.velocity]);
        hash.update(prepared.to_le_bytes());
        hash.update(start.to_le_bytes());
        hash.update(end.to_le_bytes());
        hash.update(times.prepared_release(id).unwrap_or(u64::MAX).to_le_bytes());
    }
    Some((owners, format!("{:x}", hash.finalize())))
}
fn encode_role_runs(runs: &[(u64, Role)]) -> String {
    runs.iter()
        .map(|(id, role)| format!("{id:x}:{}", role.code()))
        .collect::<Vec<_>>()
        .join(",")
}
fn decode_role_runs(text: &str) -> Option<Vec<(u64, Role)>> {
    let mut runs = Vec::new();
    for token in text.split(',') {
        let (id, role) = token.split_once(':')?;
        let id = u64::from_str_radix(id, 16).ok()?;
        let role = Role::parse(role)?;
        if !matches!(
            role,
            Role::Background | Role::Left | Role::Right | Role::Discard
        ) || runs
            .last()
            .is_some_and(|&(prev, old)| prev >= id || old == role)
        {
            return None;
        }
        runs.push((id, role));
    }
    (runs.len() >= 2 && encode_role_runs(&runs) == text).then_some(runs)
}
impl Assignments {
    /// Playback projection is immutable and separate from persisted edits.
    /// Resetting Parts must not reset this verified source representation.
    pub(crate) fn attach_native_playback(
        &mut self,
        times: Option<&crate::midi::NativeSourceTimes>,
    ) {
        self.native_playback = times.filter(|t| t.has_prepared_playback()).cloned();
    }
    pub(crate) fn native_playback_enabled(&self) -> bool {
        self.native_playback.is_some() && !self.prepared_unresolved
    }
    fn has_prepared_overrides(&self) -> bool {
        !self.prepared_roles.is_empty()
            || !self.individual_roles.is_empty()
            || !self.prepared_muted.is_empty()
            || !self.prepared_colors.is_empty()
            || !self.prepared_hand_colors.is_empty()
            || !self.prepared_programs.is_empty()
            || !self.prepared_volumes.is_empty()
    }
    /// Restore only a complete matching OPART4/5/6 layout. If the source
    /// changed, keep the on-disk assignment records intact and read-only.
    pub fn restore_prepared_roles(
        &mut self,
        song: &Song,
        times: Option<&crate::midi::NativeSourceTimes>,
    ) -> bool {
        if !self.prepared_unresolved {
            return true;
        }
        let Some(times) = times else {
            return false;
        };
        let Some((owners, fingerprint)) = prepared_groups(song, times) else {
            return false;
        };
        if self.prepared_fingerprint.as_deref() != Some(fingerprint.as_str())
            || !self.has_prepared_overrides()
        {
            return false;
        }
        let affected: BTreeSet<_> = self.prepared_roles.keys().map(|&(p, _)| p).collect();
        if self
            .prepared_roles
            .keys()
            .any(|&(p, t)| owners.get(&t) != Some(&p))
            || self
                .prepared_muted
                .iter()
                .any(|&(p, t)| owners.get(&t) != Some(&p))
            || self
                .prepared_colors
                .keys()
                .chain(self.prepared_programs.keys())
                .chain(self.prepared_hand_colors.keys())
                .chain(self.prepared_volumes.keys())
                .any(|&(p, t)| owners.get(&t) != Some(&p))
            || owners
                .iter()
                .any(|(&t, &p)| affected.contains(&p) && !self.prepared_roles.contains_key(&(p, t)))
        {
            return false;
        }
        // A Q run must start on the first actual attack of its raw part,
        // and every boundary must be an attack in that same part. Validate
        // all records before publishing either override layer.
        let mut attacks = BTreeMap::<Part, Vec<u64>>::new();
        for note in &song.notes {
            let part = Part::of(note);
            if self.individual_roles.contains_key(&part) {
                let Some((id, _)) = note.source_order else {
                    return false;
                };
                attacks.entry(part).or_default().push(id);
            }
        }
        for (&part, runs) in &self.individual_roles {
            if affected.contains(&part) || self.role(part) != Some(Role::Unassigned) {
                return false;
            }
            let Some(ids) = attacks.get_mut(&part) else {
                return false;
            };
            ids.sort_unstable();
            if ids.first() != runs.first().map(|r| &r.0)
                || runs.iter().any(|(id, _)| ids.binary_search(id).is_err())
            {
                return false;
            }
        }
        self.prepared_layout = Some(times.clone());
        if !self.prepared_programs.is_empty() && self.program_projection(song).is_err() {
            self.prepared_layout = None;
            return false;
        }
        self.prepared_unresolved = false;
        if self.validate_volume_projection(song).is_err() {
            self.prepared_layout = None;
            self.prepared_unresolved = true;
            return false;
        }
        true
    }
    /// Atomically collapse uniform prepared roles into ordinary raw roles;
    /// heterogeneous roles remain a compact mapping, applied per attack.
    fn install_prepared_roles(
        &mut self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
        roles: &BTreeMap<u16, Role>,
    ) -> bool {
        let Some((owners, fingerprint)) = prepared_groups(song, times) else {
            return false;
        };
        if owners.len() != roles.len() || owners.keys().ne(roles.keys()) {
            return false;
        }
        let mut grouped = BTreeMap::<Part, BTreeMap<u16, Role>>::new();
        for (t, p) in owners {
            if !self.parts.contains_key(&p) {
                return false;
            }
            grouped.entry(p).or_default().insert(t, roles[&t]);
        }
        let mut defaults = BTreeMap::new();
        let mut mixed = BTreeMap::new();
        for (p, group) in grouped {
            let first = *group.values().next().unwrap();
            if group.values().all(|&r| r == first) {
                defaults.insert(p, first);
            } else {
                // The raw UI card is a coarse summary; note_role is the
                // authoritative assignment for learning, rendering and audio.
                defaults.insert(p, Role::Unassigned);
                mixed.extend(group.into_iter().map(|(t, r)| ((p, t), r)));
            }
        }
        if !mixed.is_empty() && self.parts.len() + mixed.len() + 1 > 1024 {
            return false;
        }
        let old_parts = self.parts.clone();
        for (p, r) in defaults {
            self.parts.insert(p, r);
        }
        let old_mixed = std::mem::replace(&mut self.prepared_roles, mixed);
        let old_runs = std::mem::take(&mut self.individual_roles);
        let old_hash = std::mem::replace(
            &mut self.prepared_fingerprint,
            (!self.prepared_roles.is_empty() || !self.prepared_muted.is_empty())
                .then_some(fingerprint),
        );
        if self.encoded_settings().is_err() {
            self.parts = old_parts;
            self.prepared_roles = old_mixed;
            self.individual_roles = old_runs;
            self.prepared_fingerprint = old_hash;
            return false;
        }
        self.prepared_layout = self.has_prepared_overrides().then(|| times.clone());
        self.prepared_unresolved = false;
        self.revision = self.revision.wrapping_add(1);
        true
    }
    pub fn has_prepared_roles(&self, part: Part) -> bool {
        !self.prepared_unresolved
            && (self.individual_roles.contains_key(&part)
                || self
                    .prepared_roles
                    .range((part, 0)..=(part, u16::MAX))
                    .next()
                    .is_some())
    }
    /// Seed only a new settings file, never replace persisted or unreadable
    /// user settings. Native explicit role serialization is handled upstream.
    pub fn apply_catalog_hands(
        &mut self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
        hand_parts: &[String; 3],
    ) {
        if !matches!(self.snapshot, Snapshot::Missing) {
            return;
        }
        let Some((owners, _)) = prepared_groups(song, times) else {
            return;
        };
        let mut tracks = BTreeMap::<u16, Vec<crate::native_score_result::ExpectedNote>>::new();
        for note in &song.notes {
            if note.channel == 9 {
                continue;
            }
            let Some(track) = times.prepared_track(note) else {
                return;
            };
            let Some((start, end)) = note
                .source_order
                .and_then(|(id, _)| times.get(&id).copied())
            else {
                return;
            };
            tracks
                .entry(track)
                .or_default()
                .push(crate::native_score_result::ExpectedNote {
                    start,
                    end,
                    pitch: i32::from(note.pitch),
                    hand: 0,
                });
        }
        let mut roles = BTreeMap::new();
        for (track, notes) in &mut tracks {
            notes.sort_by_key(|n| (n.start, n.end, n.pitch));
            let key = crate::native_score_result::track_key(notes);
            let default = self.role(owners[track]).unwrap_or(Role::Unassigned);
            roles.insert(*track, catalog_role(&key, hand_parts).unwrap_or(default));
        }
        self.install_prepared_roles(song, times, &roles);
    }
    pub fn apply_catalog_explicit_parts(
        &mut self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
        markup: &str,
    ) -> bool {
        if !matches!(self.snapshot, Snapshot::Missing) || markup.len() > 65_536 {
            return false;
        }
        let Some((owners, fingerprint)) = prepared_groups(song, times) else {
            return false;
        };
        let mut raw = vec![Vec::new(); usize::from(song.tracks)];
        let mut ids = BTreeSet::new();
        for note in &song.notes {
            let Some((id, _)) = note.source_order else {
                return false;
            };
            let Some(track) = raw.get_mut(usize::from(note.track)) else {
                return false;
            };
            let Some(prepared) = times.prepared_track(note) else {
                return false;
            };
            if !ids.insert(id) {
                return false;
            }
            let melodic = note.channel != 9;
            track.push((id, prepared, Part::of(note), melodic));
        }
        for track in &mut raw {
            track.sort_unstable_by_key(|x| x.0);
        }
        let measures = times.anchor_ticks();
        let counts: Vec<_> = raw.iter().map(Vec::len).collect();
        if !crate::native_parts_markup::valid_catalog_markup(markup, &counts, measures.is_some()) {
            return false;
        }
        let Some(ordinals): Option<Vec<Vec<u32>>> = raw
            .iter()
            .map(|row| {
                row.iter()
                    .map(|&(id, _, _, _)| {
                        if measures.is_some() {
                            times.source_tick(id)
                        } else {
                            Some(0)
                        }
                    })
                    .collect()
            })
            .collect()
        else {
            return false;
        };
        let Some(parsed) =
            crate::native_parts_markup::parse(&ordinals, measures.unwrap_or(&[]), markup)
        else {
            return false;
        };
        let mut grouped = BTreeMap::<Part, Vec<(u64, u16, Role)>>::new();
        for (track, row) in raw.iter().zip(parsed) {
            for (&(id, prepared, part, melodic), code) in track.iter().zip(row) {
                if !melodic {
                    // Percussion has no editable role in this port. Do not
                    // silently accept and discard an explicit non-background role.
                    if code != 0 {
                        return false;
                    }
                    continue;
                }
                let role =
                    [Role::Background, Role::Left, Role::Right, Role::Discard][usize::from(code)];
                if owners.get(&prepared) != Some(&part) {
                    return false;
                }
                grouped.entry(part).or_default().push((id, prepared, role));
            }
        }
        if grouped.is_empty() {
            return false;
        }
        let mut defaults = BTreeMap::new();
        let mut mixed = BTreeMap::new();
        let mut individual = BTreeMap::new();
        let mut bytes = 0usize;
        for (part, mut notes) in grouped {
            notes.sort_unstable_by_key(|n| n.0);
            let first = notes[0].2;
            if notes.iter().all(|n| n.2 == first) {
                defaults.insert(part, first);
                continue;
            }
            defaults.insert(part, Role::Unassigned);
            let mut prepared = BTreeMap::new();
            let mut conflict = false;
            for &(_, track, role) in &notes {
                conflict |= prepared.insert(track, role).is_some_and(|old| old != role);
            }
            if conflict {
                let mut runs = Vec::new();
                for (id, _, role) in notes {
                    if runs.last().is_none_or(|&(_, previous)| previous != role) {
                        runs.push((id, role));
                        // Do not construct an unpersistably large assignment.
                        bytes = bytes.saturating_add(format!("{id:x}:{}", role.code()).len() + 1);
                        if bytes > MAX_BYTES as usize {
                            return false;
                        }
                    }
                }
                individual.insert(part, runs);
            } else {
                mixed.extend(prepared.into_iter().map(|(t, r)| ((part, t), r)));
            }
        }
        if self.parts.len() + mixed.len() + individual.len() + 1 > 1024 {
            return false;
        }
        // Check the complete serialized size with the same encoder as save;
        // no I/O and no observable partial install on refusal.
        let old_parts = self.parts.clone();
        for (p, role) in defaults {
            self.parts.insert(p, role);
        }
        let old_mixed = std::mem::replace(&mut self.prepared_roles, mixed);
        let old_individual = std::mem::replace(&mut self.individual_roles, individual);
        let has_overrides = self.has_prepared_overrides();
        let old_hash = std::mem::replace(
            &mut self.prepared_fingerprint,
            has_overrides.then_some(fingerprint),
        );
        if self.encoded_settings().is_err() {
            self.parts = old_parts;
            self.prepared_roles = old_mixed;
            self.individual_roles = old_individual;
            self.prepared_fingerprint = old_hash;
            return false;
        }
        self.prepared_layout = has_overrides.then(|| times.clone());
        self.prepared_unresolved = false;
        self.revision = self.revision.wrapping_add(1);
        true
    }
    fn checked_prepared_groups(
        &self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
    ) -> Option<(BTreeMap<u16, Part>, String)> {
        if self.prepared_unresolved || song.notes.len() > 1_000_000 {
            return None;
        }
        let (owners, fingerprint) = prepared_groups(song, times)?;
        if self.has_prepared_overrides()
            && self.prepared_fingerprint.as_deref() != Some(fingerprint.as_str())
        {
            return None;
        }
        Some((owners, fingerprint))
    }

    pub(crate) fn prepared_cards(
        &self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
    ) -> Option<Vec<PreparedCard>> {
        let (owners, _) = self.checked_prepared_groups(song, times)?;
        // The normalized program state may differ at a same-tick
        // foreign command. Prefer the event-chain result, not raw SMF order.
        let originals = if owners.keys().all(|&t| times.prepared_program(t).is_some()) {
            BTreeMap::new()
        } else {
            let mut indexed = Song {
                name: String::new(),
                metadata: Vec::new(),
                notes: song.notes.clone(),
                commands: song.commands.clone(),
                duration: song.duration,
                ppq: song.ppq,
                tracks: song.tracks,
            };
            for note in &mut indexed.notes {
                if note.channel != 9 {
                    note.track = times.prepared_track(note)?;
                }
            }
            crate::instrument_program::programs_for_parts(
                &indexed,
                owners.iter().map(|(&track, raw)| Part {
                    track,
                    channel: raw.channel,
                }),
            )
        };
        let mut cards: BTreeMap<_, _> = owners
            .into_iter()
            .map(|(track, raw)| {
                (
                    track,
                    PreparedCard {
                        track,
                        raw,
                        counts: [0; 6],
                        muted: self.prepared_muted.contains(&(raw, track)),
                        source_muted: !self.audible(raw),
                        color: self.prepared_colors.get(&(raw, track)).copied(),
                        hand_colors: self
                            .prepared_hand_colors
                            .get(&(raw, track))
                            .copied()
                            .unwrap_or([None; 2]),
                        source_colors: self.color_slots(raw).unwrap_or([6, 0, 1]),
                        first_pitch: 72,
                        program: self.prepared_programs.get(&(raw, track)).copied(),
                        source_program: self.program_index(raw),
                        original_program: times
                            .prepared_program(track)
                            .or_else(|| {
                                originals
                                    .get(&Part {
                                        track,
                                        channel: raw.channel,
                                    })
                                    .copied()
                            })
                            .unwrap_or(0),
                    },
                )
            })
            .collect();
        for n in song.notes.iter().filter(|n| n.channel != 9) {
            let card = cards.get_mut(&times.prepared_track(n)?)?;
            let role = self.note_role(n)?;
            let index = Role::OPTIONS.iter().position(|&r| r == role)?;
            if card.counts.iter().all(|&n| n == 0) {
                card.first_pitch = n.pitch;
            }
            card.counts[index] += 1;
        }
        for card in cards.values_mut() {
            if card.uniform_role() == Some(Role::Unassigned)
                && let Some(color) = self.effective_color_index(card.raw, Role::Unassigned)
            {
                card.source_colors[0] = color;
            }
        }
        Some(cards.into_values().collect())
    }

    /// Edit exactly one normalized track. Preserve the effective roles of
    /// every other attack on the same raw part, including OPART5 runs.
    /// Explicit gestures/splits are a higher-priority editable layer;
    /// don't silently erase them or claim an ineffective change.
    pub(crate) fn set_prepared_role(
        &mut self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
        track: u16,
        role: Role,
    ) -> io::Result<()> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
        let (owners, fingerprint) = self
            .checked_prepared_groups(song, times)
            .ok_or_else(|| invalid("prepared source mismatch"))?;
        let part = *owners
            .get(&track)
            .ok_or_else(|| invalid("prepared track unknown"))?;
        if self.splits.contains_key(&part) || self.gestures.iter().any(|g| g.part == part) {
            return Err(invalid(
                "remove the split/stroke before editing a prepared track",
            ));
        }
        let mut notes = Vec::new();
        for n in song.notes.iter().filter(|n| Part::of(n) == part) {
            let t = times
                .prepared_track(n)
                .ok_or_else(|| invalid("prepared attack missing"))?;
            let id = n
                .source_order
                .ok_or_else(|| invalid("source attack missing"))?
                .0;
            let r = if t == track {
                role
            } else {
                self.note_role(n).ok_or_else(|| invalid("role missing"))?
            };
            notes.push((id, t, r));
        }
        notes.sort_unstable_by_key(|n| n.0);
        let first = notes
            .first()
            .ok_or_else(|| invalid("empty prepared track"))?
            .2;
        let mut group = BTreeMap::new();
        let mut conflict = false;
        for &(_, t, r) in &notes {
            conflict |= group.insert(t, r).is_some_and(|old| old != r);
        }
        let mut new_mixed = BTreeMap::new();
        let mut new_runs = None;
        let default = if notes.iter().all(|n| n.2 == first) {
            first
        } else {
            if conflict {
                let mut runs = Vec::new();
                let mut bytes = 0usize;
                for (id, _, r) in notes {
                    if !matches!(
                        r,
                        Role::Background | Role::Left | Role::Right | Role::Discard
                    ) {
                        return Err(invalid(
                            "mixed individual roles cannot encode Unassigned/Both",
                        ));
                    }
                    if runs.last().is_none_or(|&(_, prev)| prev != r) {
                        bytes += format!("{id:x}:{}", r.code()).len() + 1;
                        if bytes > MAX_BYTES as usize {
                            return Err(invalid("too many individual role runs"));
                        }
                        runs.push((id, r));
                    }
                }
                new_runs = Some(runs);
            } else {
                new_mixed.extend(group.into_iter().map(|(t, r)| ((part, t), r)));
            }
            Role::Unassigned
        };
        let old_default = self.role(part).ok_or_else(|| invalid("raw part unknown"))?;
        self.parts.insert(part, default);
        let old_mixed = self.prepared_roles.clone();
        let old_runs = self.individual_roles.remove(&part);
        let old_hash = self.prepared_fingerprint.clone();
        let old_layout = self.prepared_layout.clone();
        self.prepared_roles.retain(|&(p, _), _| p != part);
        self.prepared_roles.extend(new_mixed);
        if let Some(runs) = new_runs {
            self.individual_roles.insert(part, runs);
        }
        let overrides = self.has_prepared_overrides();
        self.prepared_fingerprint = overrides.then_some(fingerprint);
        self.prepared_layout = overrides.then(|| times.clone());
        if let Err(error) = self.save() {
            self.parts.insert(part, old_default);
            self.prepared_roles = old_mixed;
            self.individual_roles.remove(&part);
            if let Some(runs) = old_runs {
                self.individual_roles.insert(part, runs);
            }
            self.prepared_fingerprint = old_hash;
            self.prepared_layout = old_layout;
            return Err(error);
        }
        Ok(())
    }

    /// Independent mute for one prepared melodic track. The raw part mute
    /// remains a master switch. A mute never changes learning selection.
    pub(crate) fn set_prepared_audible(
        &mut self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
        track: u16,
        audible: bool,
    ) -> io::Result<()> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
        let (owners, fingerprint) = self
            .checked_prepared_groups(song, times)
            .ok_or_else(|| invalid("prepared source mismatch"))?;
        let part = *owners
            .get(&track)
            .ok_or_else(|| invalid("prepared track unknown"))?;
        let key = (part, track);
        let was_muted = self.prepared_muted.contains(&key);
        if was_muted == !audible {
            return Ok(());
        }
        let old_hash = self.prepared_fingerprint.clone();
        let old_layout = self.prepared_layout.clone();
        if audible {
            self.prepared_muted.remove(&key);
        } else {
            self.prepared_muted.insert(key);
        }
        let overrides = self.has_prepared_overrides();
        self.prepared_fingerprint = overrides.then_some(fingerprint);
        self.prepared_layout = overrides.then(|| times.clone());
        if let Err(error) = self.save() {
            if was_muted {
                self.prepared_muted.insert(key);
            } else {
                self.prepared_muted.remove(&key);
            }
            self.prepared_fingerprint = old_hash;
            self.prepared_layout = old_layout;
            return Err(error);
        }
        Ok(())
    }

    /// Atomic setting of an independent visual or GM override. Validate the
    /// full-score allocation before persisting, including muted tracks.
    pub(crate) fn set_prepared_override(
        &mut self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
        track: u16,
        value: Option<u8>,
        program: bool,
    ) -> io::Result<()> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidInput, message);
        if value.is_some_and(|v| v > if program { 127 } else { 6 }) {
            return Err(invalid("invalid override"));
        }
        let (owners, fingerprint) = self
            .checked_prepared_groups(song, times)
            .ok_or_else(|| invalid("prepared source mismatch"))?;
        let raw = *owners
            .get(&track)
            .ok_or_else(|| invalid("prepared track unknown"))?;
        let key = (raw, track);
        let map = if program {
            &mut self.prepared_programs
        } else {
            &mut self.prepared_colors
        };
        let previous = map.get(&key).copied();
        if previous == value {
            return Ok(());
        }
        if let Some(v) = value {
            map.insert(key, v);
        } else {
            map.remove(&key);
        }
        let old_hash = self.prepared_fingerprint.clone();
        let old_layout = self.prepared_layout.clone();
        let overrides = self.has_prepared_overrides();
        self.prepared_fingerprint = overrides.then_some(fingerprint);
        self.prepared_layout = overrides.then(|| times.clone());
        let result = if program {
            self.program_projection(song)
                .and_then(|_| self.validate_volume_projection(song))
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
        } else {
            Ok(())
        };
        if let Err(error) = result.and_then(|()| self.save()) {
            let map = if program {
                &mut self.prepared_programs
            } else {
                &mut self.prepared_colors
            };
            if let Some(v) = previous {
                map.insert(key, v);
            } else {
                map.remove(&key);
            }
            self.prepared_fingerprint = old_hash;
            self.prepared_layout = old_layout;
            return Err(error);
        }
        Ok(())
    }

    /// Set an independent hand palette channel. None inherits the primary
    /// prepared color, then the raw hand channel. OPART7 K retains its
    /// historical all-note meaning until an explicit hand override exists.
    pub(crate) fn set_prepared_hand_color(
        &mut self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
        track: u16,
        hand: u8,
        value: Option<u8>,
    ) -> io::Result<()> {
        let invalid = |m| io::Error::new(io::ErrorKind::InvalidInput, m);
        if !(1..=2).contains(&hand) || value.is_some_and(|v| v > 6) {
            return Err(invalid("invalid hand color"));
        }
        let (owners, _) = self
            .checked_prepared_groups(song, times)
            .ok_or_else(|| invalid("prepared source mismatch"))?;
        let key = (
            *owners
                .get(&track)
                .ok_or_else(|| invalid("prepared track unknown"))?,
            track,
        );
        let mut hands = self
            .prepared_hand_colors
            .get(&key)
            .copied()
            .unwrap_or([None; 2]);
        hands[usize::from(hand - 1)] = value;
        self.set_prepared_palette(
            song,
            times,
            track,
            [self.prepared_colors.get(&key).copied(), hands[0], hands[1]],
        )
    }
    /// Copy or change all three explicit channels in one durable transaction.
    pub(crate) fn set_prepared_palette(
        &mut self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
        track: u16,
        values: [Option<u8>; 3],
    ) -> io::Result<()> {
        let invalid = |m| io::Error::new(io::ErrorKind::InvalidInput, m);
        if values.into_iter().flatten().any(|v| v > 6) {
            return Err(invalid("invalid palette"));
        }
        let (owners, fingerprint) = self
            .checked_prepared_groups(song, times)
            .ok_or_else(|| invalid("prepared source mismatch"))?;
        let key = (
            *owners
                .get(&track)
                .ok_or_else(|| invalid("prepared track unknown"))?,
            track,
        );
        let old_main = self.prepared_colors.get(&key).copied();
        let old_hands = self.prepared_hand_colors.get(&key).copied();
        let [main, left, right] = values;
        let hands = [left, right];
        if old_main == main && old_hands.unwrap_or([None; 2]) == hands {
            return Ok(());
        }
        if let Some(v) = main {
            self.prepared_colors.insert(key, v);
        } else {
            self.prepared_colors.remove(&key);
        }
        if hands == [None; 2] {
            self.prepared_hand_colors.remove(&key);
        } else {
            self.prepared_hand_colors.insert(key, hands);
        }
        let old_hash = self.prepared_fingerprint.clone();
        let old_layout = self.prepared_layout.clone();
        let overrides = self.has_prepared_overrides();
        self.prepared_fingerprint = overrides.then_some(fingerprint);
        self.prepared_layout = overrides.then(|| times.clone());
        if let Err(e) = self.save() {
            if let Some(old) = old_main {
                self.prepared_colors.insert(key, old);
            } else {
                self.prepared_colors.remove(&key);
            }
            if let Some(old) = old_hands {
                self.prepared_hand_colors.insert(key, old);
            } else {
                self.prepared_hand_colors.remove(&key);
            }
            self.prepared_fingerprint = old_hash;
            self.prepared_layout = old_layout;
            return Err(e);
        }
        Ok(())
    }
    pub(crate) fn prepared_note_color(&self, note: &Note) -> Option<u8> {
        if self.prepared_colors.is_empty() && self.prepared_hand_colors.is_empty() {
            return None;
        }
        let track = self.prepared_layout.as_ref()?.prepared_track(note)?;
        let key = (Part::of(note), track);
        let main = self.prepared_colors.get(&key).copied();
        if let Some(slots) = self.prepared_hand_colors.get(&key) {
            let i = match self.note_role(note)? {
                Role::Left => Some(0),
                Role::Right => Some(1),
                _ => None,
            };
            if let Some(i) = i {
                return slots[i]
                    .or(main)
                    .or_else(|| self.color_slots(key.0).map(|s| s[i + 1]));
            }
        }
        main
    }

    /// Explicit native metadata export. Never guess an original role for a
    /// port-only Unassigned/Both part, or serialize an unresolved snapshot.
    /// Percussion remains native background in the admitted port subset.
    pub(crate) fn native_markup(
        &self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
        anchored: bool,
    ) -> Option<String> {
        self.checked_prepared_groups(song, times)?;
        let measures = if anchored {
            Some(times.anchor_ticks()?)
        } else {
            None
        };
        let mut raw = vec![Vec::new(); usize::from(song.tracks)];
        let mut ids = BTreeSet::new();
        for note in &song.notes {
            let (id, _) = note.source_order?;
            if !ids.insert(id) {
                return None;
            }
            let role = if note.channel == 9 {
                0
            } else {
                match self.note_role(note)? {
                    Role::Background => 0,
                    Role::Left => 1,
                    Role::Right => 2,
                    Role::Discard => 3,
                    _ => return None,
                }
            };
            raw.get_mut(usize::from(note.track))?.push((
                id,
                role,
                if anchored { times.source_tick(id)? } else { 0 },
            ));
        }
        for row in &mut raw {
            row.sort_unstable_by_key(|r| r.0);
        }
        let roles = raw
            .iter()
            .map(|r| r.iter().map(|x| x.1).collect())
            .collect::<Vec<Vec<u8>>>();
        if let Some(measures) = measures {
            let ticks = raw
                .iter()
                .map(|r| r.iter().map(|x| x.2).collect())
                .collect::<Vec<Vec<u32>>>();
            crate::native_parts_markup::serialize_anchored(&ticks, measures, &roles)
        } else {
            crate::native_parts_markup::serialize_literal(&roles)
        }
    }
    /// An all-background native serialization is empty. A sidecar's Parts
    /// attribute must be explicit to suppress the HandParts fallback.
    /// Do not change the byte-exact native serializer or infer empty XML semantics.
    pub(crate) fn catalog_markup(
        &self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
        anchored: bool,
    ) -> Option<String> {
        let markup = self.native_markup(song, times, anchored)?;
        if !markup.is_empty() {
            return Some(markup);
        }
        let track = song
            .notes
            .iter()
            .filter(|n| n.channel != 9)
            .map(|n| n.track)
            .min()?;
        Some(format!("t{track}:BA"))
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn has_notation_edits(&self) -> bool {
        self.parts.values().any(|&r| r != Role::Unassigned)
            || !self.prepared_roles.is_empty()
            || !self.individual_roles.is_empty()
            || !self.splits.is_empty()
            || !self.gestures.is_empty()
    }
    pub fn list(&self) -> Vec<(Part, Role)> {
        self.parts.iter().map(|(p, r)| (*p, *r)).collect()
    }
    pub fn count(&self) -> usize {
        self.parts.len()
    }
    /// Return the original MIDI note count, unaffected by assignments,
    /// mute state, colors, programs or the current split threshold.
    pub fn note_count(&self, part: Part) -> Option<usize> {
        self.note_counts.get(&part).copied()
    }
    /// The chronological split-editor sample, across the *whole* MIDI part.
    pub fn split_preview(&self, part: Part) -> &[PreviewNote] {
        self.split_previews.get(&part).map_or(&[], Vec::as_slice)
    }
    /// Pitch used for instrument previews: first note of this (track, channel).
    /// Source notes are immutable while a song is being edited.
    pub fn preview_pitch(&self, part: Part) -> Option<u8> {
        self.first_pitches.get(&part).copied()
    }
    /// First original GM program event for the instrument, default piano.
    pub fn original_program(&self, part: Part) -> Option<u8> {
        self.note_counts
            .contains_key(&part)
            .then(|| self.original_programs.get(&part).copied().unwrap_or(0))
    }
    pub fn role(&self, p: Part) -> Option<Role> {
        self.parts.get(&p).copied()
    }
    pub fn set(&mut self, p: Part, new: Role) -> io::Result<()> {
        let old = self
            .parts
            .get_mut(&p)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "part unknown"))?;
        let previous = *old;
        *old = new;
        let previous_prepared = self.prepared_roles.clone();
        self.prepared_roles.retain(|&(part, _), _| part != p);
        let previous_individual = self.individual_roles.remove(&p);
        if let Err(err) = self.save() {
            self.parts.insert(p, previous);
            self.prepared_roles = previous_prepared;
            if let Some(runs) = previous_individual {
                self.individual_roles.insert(p, runs);
            }
            return Err(err);
        }
        Ok(())
    }
    pub fn auto_colors(&mut self, song: &Song) -> io::Result<()> {
        let has_hand_notes = song.notes.iter().any(|note| {
            note.channel != 9
                && matches!(
                    self.note_role(note),
                    Some(Role::Left | Role::Right | Role::Both)
                )
        });
        let next = if has_hand_notes {
            BTreeMap::new()
        } else {
            self.parts
                .keys()
                .copied()
                .enumerate()
                .map(|(i, part)| (part, (i % 6) as u8))
                .collect()
        };
        if self.colors == next
            && self.hand_colors.is_empty()
            && self.prepared_colors.is_empty()
            && self.prepared_hand_colors.is_empty()
        {
            return Ok(());
        }
        let previous = std::mem::replace(&mut self.colors, next);
        let previous_hands = std::mem::take(&mut self.hand_colors);
        let previous_prepared = std::mem::take(&mut self.prepared_colors);
        let previous_prepared_hands = std::mem::take(&mut self.prepared_hand_colors);
        if let Err(err) = self.save() {
            self.colors = previous;
            self.hand_colors = previous_hands;
            self.prepared_colors = previous_prepared;
            self.prepared_hand_colors = previous_prepared_hands;
            return Err(err);
        }
        Ok(())
    }
    /// Native autoColor in the prepared grid: cycle by normalized instrument
    /// rather than collapsing program-split tracks back into a raw part.
    pub(crate) fn auto_prepared_colors(
        &mut self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
    ) -> io::Result<()> {
        let (owners, fingerprint) = self.checked_prepared_groups(song, times).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "prepared source mismatch")
        })?;
        let has_hand_notes = song.notes.iter().any(|n| {
            matches!(
                self.note_role(n),
                Some(Role::Left | Role::Right | Role::Both)
            )
        });
        let next = if has_hand_notes {
            BTreeMap::new()
        } else {
            owners
                .into_iter()
                .enumerate()
                .map(|(i, (track, part))| ((part, track), (i % 6) as u8))
                .collect()
        };
        let old_colors = std::mem::take(&mut self.colors);
        let old_hands = std::mem::take(&mut self.hand_colors);
        let old_prepared = std::mem::replace(&mut self.prepared_colors, next);
        let old_prepared_hands = std::mem::take(&mut self.prepared_hand_colors);
        let old_hash = self.prepared_fingerprint.clone();
        let old_layout = self.prepared_layout.clone();
        let overrides = self.has_prepared_overrides();
        self.prepared_fingerprint = overrides.then_some(fingerprint);
        self.prepared_layout = overrides.then(|| times.clone());
        if let Err(e) = self.save() {
            self.colors = old_colors;
            self.hand_colors = old_hands;
            self.prepared_colors = old_prepared;
            self.prepared_hand_colors = old_prepared_hands;
            self.prepared_fingerprint = old_hash;
            self.prepared_layout = old_layout;
            return Err(e);
        }
        Ok(())
    }
    pub fn color_index(&self, p: Part) -> Option<u8> {
        self.colors.get(&p).copied()
    }
    pub(crate) fn effective_color_index(&self, p: Part, role: Role) -> Option<u8> {
        self.color_index(p).or_else(|| {
            (role == Role::Unassigned)
                .then(|| self.default_colors.get(&p).copied())
                .flatten()
        })
    }
    pub fn color_slots(&self, p: Part) -> Option<[u8; 3]> {
        self.parts.contains_key(&p).then(|| {
            let [left, right] = self.hand_colors.get(&p).copied().unwrap_or([0, 1]);
            [self.color_index(p).unwrap_or(6), left, right]
        })
    }
    /// Build the native mode from all notes, not the bounded split-preview
    /// sample. This scan is run on popup open, never during every frame.
    /// Legacy unsplit roles count every original note of this part; split
    /// rules and paint gestures classify individual notes via note_role().
    pub fn native_palette_mode(&self, part: Part, song: &Song) -> Option<NativePaletteMode> {
        if !self.parts.contains_key(&part) {
            return None;
        }
        let mut present = [false; 4];
        for note in &song.notes {
            if Part::of(note) != part {
                continue;
            }
            match self.note_role(note) {
                Some(Role::Background) => present[0] = true,
                Some(Role::Left) => present[1] = true,
                Some(Role::Right) => present[2] = true,
                Some(Role::Both) => {
                    present[1] = true;
                    present[2] = true;
                }
                Some(Role::Discard) => present[3] = true,
                _ => {}
            }
            // All four category bits cannot produce a different selector.
            if present.iter().filter(|&&v| v).count() >= 2 {
                break;
            }
        }
        Some(NativePaletteMode::from_category_presence(
            present[0], present[1], present[2], present[3],
        ))
    }

    /// Single pass over the MIDI score builds all native card previews.
    /// Renderer uses this cached result; it must never rescan the entire
    /// score for each painted frame or mouse hover.
    pub fn native_card_palettes(&self, song: &Song) -> BTreeMap<Part, NativeCardPalette> {
        let mut presence: BTreeMap<Part, [bool; 4]> = self
            .parts
            .keys()
            .copied()
            .map(|p| (p, [false; 4]))
            .collect();
        for note in &song.notes {
            let Some(flags) = presence.get_mut(&Part::of(note)) else {
                continue;
            };
            match self.note_role(note) {
                Some(Role::Background) => flags[0] = true,
                Some(Role::Left) => flags[1] = true,
                Some(Role::Right) => flags[2] = true,
                Some(Role::Both) => {
                    flags[1] = true;
                    flags[2] = true;
                }
                Some(Role::Discard) => flags[3] = true,
                _ => {}
            }
        }
        presence
            .into_iter()
            .filter_map(|(part, [background, left, right, discard])| {
                self.color_slots(part).map(|mut slots| {
                    let unassigned = !background && !left && !right && !discard;
                    if unassigned {
                        slots[0] = self
                            .effective_color_index(part, Role::Unassigned)
                            .unwrap_or(6);
                    }
                    (
                        part,
                        NativeCardPalette::from_native_counts(
                            slots,
                            background || unassigned,
                            left,
                            right,
                        )
                        .with_discard(discard),
                    )
                })
            })
            .collect()
    }

    /// Separate hand colors of a mixed instrument, persisted in optional
    /// OPART3 "V" records so pre-0.68 song settings still load unchanged.
    pub fn set_hand_colors(&mut self, p: Part, left: u8, right: u8) -> io::Result<()> {
        if !self.parts.contains_key(&p) || left >= 7 || right >= 7 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid hand colors",
            ));
        }
        let previous = self.hand_colors.get(&p).copied();
        if [left, right] == [0, 1] {
            self.hand_colors.remove(&p);
        } else {
            self.hand_colors.insert(p, [left, right]);
        }
        if let Err(error) = self.save() {
            match previous {
                Some(colors) => {
                    self.hand_colors.insert(p, colors);
                }
                None => {
                    self.hand_colors.remove(&p);
                }
            }
            return Err(error);
        }
        Ok(())
    }
    /// Native independent palette channels for notes affected by a split.
    /// Unsplit instruments use the primary color and legacy OPART3 behavior.
    pub fn split_note_color_index(&self, note: &Note) -> Option<u8> {
        let p = Part::of(note);
        // Painted notes receive the independent hand-color channels even
        // without a previous threshold split.
        for g in self.gestures.iter().rev().filter(|g| g.part == p) {
            if native_split::classify_preview_note(g.stroke, note).is_some() {
                let slots = self.color_slots(p)?;
                return match self.note_role(note)? {
                    Role::Left => Some(slots[1]),
                    Role::Right => Some(slots[2]),
                    _ => None,
                };
            }
        }
        let rule = self.splits.get(&p)?;
        // The palette follows the note's onset, independently of the
        // assignment rule for notes sustained across the split.
        if note.start * 1000. < rule.from_ms as f64 {
            return None;
        }
        let role = if note.pitch <= rule.threshold {
            rule.lower
        } else {
            rule.upper
        };
        let slots = self.color_slots(p)?;
        match role {
            Role::Left => Some(slots[1]),
            Role::Right => Some(slots[2]),
            _ => None,
        }
    }
    /// Drag-copy all three native palette channels in one transaction.
    pub fn copy_colors(&mut self, from: Part, to: Part) -> io::Result<()> {
        if !self.parts.contains_key(&from) || !self.parts.contains_key(&to) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "unknown part"));
        }
        if from == to {
            return Ok(());
        }
        let old_main = self.colors.get(&to).copied();
        let old_hands = self.hand_colors.get(&to).copied();
        match self.colors.get(&from).copied() {
            Some(value) => {
                self.colors.insert(to, value);
            }
            None => {
                self.colors.remove(&to);
            }
        }
        match self.hand_colors.get(&from).copied() {
            Some(value) => {
                self.hand_colors.insert(to, value);
            }
            None => {
                self.hand_colors.remove(&to);
            }
        }
        if let Err(error) = self.save() {
            match old_main {
                Some(value) => {
                    self.colors.insert(to, value);
                }
                None => {
                    self.colors.remove(&to);
                }
            }
            match old_hands {
                Some(value) => {
                    self.hand_colors.insert(to, value);
                }
                None => {
                    self.hand_colors.remove(&to);
                }
            }
            return Err(error);
        }
        Ok(())
    }
    pub fn set_color_index(&mut self, p: Part, choice: Option<u8>) -> io::Result<()> {
        if !self.parts.contains_key(&p) || choice.is_some_and(|c| c >= 7) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid instrument color",
            ));
        }
        let previous = match choice {
            Some(c) => self.colors.insert(p, c),
            None => self.colors.remove(&p),
        };
        if let Err(err) = self.save() {
            match previous {
                Some(c) => {
                    self.colors.insert(p, c);
                }
                None => {
                    self.colors.remove(&p);
                }
            }
            return Err(err);
        }
        Ok(())
    }
    pub(crate) fn volume(&self, part: Part, prepared: Option<u16>) -> u8 {
        self.volume_choice(part, prepared).unwrap_or(100)
    }
    fn volume_choice(&self, part: Part, prepared: Option<u16>) -> Option<u8> {
        prepared
            .filter(|_| !self.prepared_unresolved)
            .and_then(|t| self.prepared_volumes.get(&(part, t)).copied())
            .or_else(|| self.volumes.get(&part).copied())
    }
    fn note_volume(&self, n: &Note) -> Option<u8> {
        let prepared = if self.prepared_volumes.is_empty() {
            None
        } else {
            self.prepared_layout
                .as_ref()
                .and_then(|t| t.prepared_track(n))
        };
        self.volume_choice(Part::of(n), prepared)
    }
    pub(crate) fn set_volume(&mut self, part: Part, gain: u8, song: &Song) -> io::Result<()> {
        if !self.parts.contains_key(&part) || gain > 100 {
            return Err(io::Error::other("Volume ou instrument invalide"));
        }
        let old = self.volumes.get(&part).copied();
        if old == Some(gain) || old.is_none() && gain == 100 {
            return Ok(());
        }
        self.volumes.insert(part, gain);
        let result = self
            .validate_volume_projection(song)
            .map_err(io::Error::other)
            .and_then(|()| self.save());
        if result.is_err() {
            if let Some(old) = old {
                self.volumes.insert(part, old);
            } else {
                self.volumes.remove(&part);
            }
        }
        result
    }
    pub(crate) fn set_prepared_volume(
        &mut self,
        song: &Song,
        times: &crate::midi::NativeSourceTimes,
        track: u16,
        gain: u8,
    ) -> io::Result<()> {
        if gain > 100 {
            return Err(io::Error::other("Volume invalide"));
        }
        let (owners, fingerprint) = self
            .checked_prepared_groups(song, times)
            .ok_or_else(|| io::Error::other("Piste préparée non vérifiée"))?;
        let raw = *owners
            .get(&track)
            .ok_or_else(|| io::Error::other("Piste préparée inconnue"))?;
        let key = (raw, track);
        let old = self.prepared_volumes.get(&key).copied();
        if self.volume(raw, Some(track)) == gain {
            return Ok(());
        }
        let old_hash = self.prepared_fingerprint.clone();
        let old_layout = self.prepared_layout.clone();
        self.prepared_volumes.insert(key, gain);
        self.prepared_fingerprint = Some(fingerprint);
        self.prepared_layout = Some(times.clone());
        let result = self
            .validate_volume_projection(song)
            .map_err(io::Error::other)
            .and_then(|()| self.save());
        if result.is_err() {
            if let Some(old) = old {
                self.prepared_volumes.insert(key, old);
            } else {
                self.prepared_volumes.remove(&key);
            }
            self.prepared_fingerprint = old_hash;
            self.prepared_layout = old_layout;
        }
        result
    }
    fn validate_volume_projection(&self, song: &Song) -> Result<(), String> {
        if self.volumes.is_empty() && self.prepared_volumes.is_empty() {
            return Ok(());
        }
        let (mut projection, mask) = self.program_projection(song)?;
        let gains = song
            .notes
            .iter()
            .map(|n| self.note_volume(n))
            .collect::<Vec<_>>();
        crate::part_volume::apply(&mut projection, mask, &gains).map(|_| ())
    }
    fn volume_projection<'a>(
        &self,
        mut output: Song,
        mask: u16,
        prepared: bool,
        raw: impl Iterator<Item = &'a Note>,
    ) -> (Song, u16, bool) {
        if self.volumes.is_empty() && self.prepared_volumes.is_empty() {
            return (output, mask, prepared);
        }
        let gains = raw.map(|n| self.note_volume(n)).collect::<Vec<_>>();
        if gains.iter().all(Option::is_none) {
            return (output, mask, prepared);
        }
        match crate::part_volume::apply(&mut output, mask, &gains) {
            Ok(mask) => (output, mask, false),
            Err(e) => {
                eprintln!("Volumes individuels indisponibles : {e}");
                (output, mask, prepared)
            }
        }
    }
    pub fn program_index(&self, part: Part) -> Option<u8> {
        self.programs.get(&part).copied()
    }
    pub fn set_program_index(
        &mut self,
        part: Part,
        program: Option<u8>,
        song: &Song,
    ) -> io::Result<()> {
        if !self.parts.contains_key(&part) || program.is_some_and(|p| p > 127) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid GM program",
            ));
        }
        let previous = self.programs.get(&part).copied();
        match program {
            Some(value) => {
                self.programs.insert(part, value);
            }
            None => {
                self.programs.remove(&part);
            }
        }
        if let Err(reason) = (if self.prepared_programs.is_empty() && self.native_playback.is_none()
        {
            crate::instrument_program::routes(song, &self.programs).map(|_| ())
        } else {
            self.program_projection(song).map(|_| ())
        })
        .and_then(|()| self.validate_volume_projection(song))
        {
            match previous {
                Some(v) => {
                    self.programs.insert(part, v);
                }
                None => {
                    self.programs.remove(&part);
                }
            }
            return Err(io::Error::new(io::ErrorKind::InvalidInput, reason));
        }
        if let Err(err) = self.save() {
            match previous {
                Some(v) => {
                    self.programs.insert(part, v);
                }
                None => {
                    self.programs.remove(&part);
                }
            }
            return Err(err);
        }
        Ok(())
    }
    pub fn audible(&self, p: Part) -> bool {
        !self.muted.contains(&p)
    }
    pub(crate) fn percussion_enabled(&self) -> bool {
        !self.percussion_muted
    }
    pub(crate) fn toggle_percussion(&mut self) -> io::Result<()> {
        self.percussion_muted = !self.percussion_muted;
        if let Err(e) = self.save() {
            self.percussion_muted = !self.percussion_muted;
            return Err(e);
        }
        Ok(())
    }
    pub(crate) fn note_audible(&self, note: &Note) -> bool {
        if note.channel == 9 {
            return !self.percussion_muted;
        }
        let part = Part::of(note);
        self.audible(part)
            && (self.prepared_muted.is_empty()
                || self
                    .prepared_layout
                    .as_ref()
                    .and_then(|times| times.prepared_track(note))
                    .is_none_or(|t| !self.prepared_muted.contains(&(part, t))))
    }
    pub fn toggle_audible(&mut self, p: Part) -> io::Result<()> {
        if !self.parts.contains_key(&p) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "part unknown"));
        }
        if !self.muted.insert(p) {
            self.muted.remove(&p);
        }
        if let Err(e) = self.save() {
            if !self.muted.insert(p) {
                self.muted.remove(&p);
            }
            return Err(e);
        }
        Ok(())
    }
    /// Keep only overrides with surviving notes in a single pass, not one
    /// full-MIDI scan per instrument (which scaled as parts × notes).
    fn relevant_programs(&self, notes: &[Note]) -> BTreeMap<Part, u8> {
        let present = notes.iter().map(Part::of).collect::<BTreeSet<_>>();
        self.programs
            .iter()
            .filter(|(part, _)| present.contains(part))
            .map(|(part, program)| (*part, *program))
            .collect()
    }
    fn program_projection(&self, song: &Song) -> Result<(Song, u16), String> {
        self.program_projection_with_owner(song, None)
    }

    fn program_projection_with_owner(
        &self,
        song: &Song,
        owner: Option<&std::sync::Arc<Song>>,
    ) -> Result<(Song, u16), String> {
        if let Some(times) = &self.native_playback {
            let mut output = times
                .prepared_playback_with(song, owner, |_, prepared| Some(prepared.clone()))
                .ok_or("native audio source mismatch")?;
            let mut overrides = BTreeMap::new();
            for (raw, native) in song.notes.iter().zip(&output.notes) {
                if raw.channel == 9 {
                    continue;
                }
                let p = Part::of(raw);
                let value = self
                    .prepared_programs
                    .get(&(p, native.track))
                    .copied()
                    .or_else(|| self.program_index(p));
                if let Some(value) = value
                    && overrides
                        .insert(Part::of(native), value)
                        .is_some_and(|old| old != value)
                {
                    return Err("conflicting overrides on prepared MIDI channel".into());
                }
            }
            let mask = crate::instrument_program::apply_with_mask(&mut output, &overrides)?;
            // Keep original track ownership for callers, but use the
            // normalized per-channel event order on this audio-only copy.
            for (raw, native) in song.notes.iter().zip(&mut output.notes) {
                native.track = raw.track;
            }
            return Ok((output, mask));
        }
        let mut output = song.clone();
        let mut aliases = BTreeMap::<(Part, u16), Part>::new();
        let mut reverse = BTreeMap::<u16, u16>::new();
        let mut overrides = BTreeMap::new();
        if !self.prepared_programs.is_empty() {
            let times = self
                .prepared_layout
                .as_ref()
                .ok_or("prepared programs unresolved")?;
            for (next, (&(raw, t), &program)) in
                (u32::from(song.tracks)..).zip(self.prepared_programs.iter())
            {
                let track = u16::try_from(next).map_err(|_| "prepared track aliases exhausted")?;
                let alias = Part {
                    track,
                    channel: raw.channel,
                };
                aliases.insert((raw, t), alias);
                reverse.insert(track, raw.track);
                overrides.insert(alias, program);
            }
            for note in &mut output.notes {
                if note.channel != 9 {
                    let t = times
                        .prepared_track(note)
                        .ok_or("prepared note identity missing")?;
                    if let Some(alias) = aliases.get(&(Part::of(note), t)) {
                        note.track = alias.track;
                    }
                }
            }
        }
        overrides.extend(self.relevant_programs(&output.notes));
        let mask = crate::instrument_program::apply_with_mask(&mut output, &overrides)?;
        for note in &mut output.notes {
            if let Some(&raw) = reverse.get(&note.track) {
                note.track = raw;
            }
        }
        for command in &mut output.commands {
            if let Some(&raw) = reverse.get(&command.track) {
                command.track = raw;
            }
        }
        Ok((output, mask))
    }
    /// The routing mask travels with the exact projection, including a
    /// backing subset. Never infer it later from a different note set.
    fn projected_subset(
        &self,
        song: &Song,
        owner: Option<&std::sync::Arc<Song>>,
        keep: impl Fn(&Note) -> bool,
    ) -> (Song, u16, bool) {
        if (!self.prepared_programs.is_empty()
            || self.native_playback.is_some()
            || !self.volumes.is_empty()
            || !self.prepared_volumes.is_empty())
            && !self.prepared_unresolved
        {
            // Without overrides there is no route allocation to perform.
            // Copy only surviving notes, preserving raw track ownership.
            if self.programs.is_empty()
                && self.prepared_programs.is_empty()
                && let Some(output) = self.native_playback.as_ref().and_then(|times| {
                    times.prepared_playback_with(song, owner, |raw, prepared| {
                        keep(raw).then(|| Note {
                            track: raw.track,
                            ..prepared.clone()
                        })
                    })
                })
            {
                return self.volume_projection(
                    output,
                    0,
                    true,
                    song.notes.iter().filter(|n| keep(n)),
                );
            }
            if let Ok((mut output, mask)) = self.program_projection_with_owner(song, owner) {
                let mut raw = song.notes.iter();
                output.notes.retain(|_| raw.next().is_some_and(&keep));
                return self.volume_projection(
                    output,
                    mask,
                    false,
                    song.notes.iter().filter(|n| keep(n)),
                );
            }
        }
        let mut output = song.clone();
        output.notes.retain(&keep);
        let relevant = self.relevant_programs(&output.notes);
        let mask = crate::instrument_program::apply_with_mask(&mut output, &relevant).unwrap_or(0);
        self.volume_projection(output, mask, false, song.notes.iter().filter(|n| keep(n)))
    }
    pub(crate) fn audible_transport_projection(&self, song: &Song) -> (Song, u16, bool) {
        self.projected_subset(song, None, |n| {
            self.note_audible(n) && self.note_role(n) != Some(Role::Discard)
        })
    }
    #[cfg(test)]
    pub(crate) fn audible_projection(&self, song: &Song) -> (Song, u16) {
        let (song, mask, _) = self.audible_transport_projection(song);
        (song, mask)
    }
    #[cfg(test)]
    pub fn audible_song(&self, song: &Song) -> Song {
        self.audible_projection(song).0
    }
    #[cfg(test)]
    pub fn program_override_mask(&self, song: &Song) -> u16 {
        self.audible_projection(song).1
    }
    pub fn reset_all(&mut self) -> io::Result<()> {
        let roles = self.parts.clone();
        let prepared_roles = self.prepared_roles.clone();
        let individual_roles = std::mem::take(&mut self.individual_roles);
        let prepared_muted = std::mem::take(&mut self.prepared_muted);
        let prepared_colors = std::mem::take(&mut self.prepared_colors);
        let prepared_hand_colors = std::mem::take(&mut self.prepared_hand_colors);
        let prepared_programs = std::mem::take(&mut self.prepared_programs);
        let splits = self.splits.clone();
        let gestures = self.gestures.clone();
        let muted = self.muted.clone();
        let colors = self.colors.clone();
        let hand_colors = self.hand_colors.clone();
        let programs = self.programs.clone();
        let volumes = self.volumes.clone();
        let prepared_volumes = self.prepared_volumes.clone();
        self.volumes.values_mut().for_each(|g| *g = 100);
        self.prepared_volumes.values_mut().for_each(|g| *g = 100);
        self.parts
            .values_mut()
            .for_each(|role| *role = Role::Unassigned);
        self.prepared_roles.clear();
        self.splits.clear();
        self.gestures.clear();
        self.muted.clear();
        self.colors.clear();
        self.hand_colors.clear();
        self.programs.clear();
        if let Err(e) = self.save() {
            self.parts = roles;
            self.prepared_roles = prepared_roles;
            self.individual_roles = individual_roles;
            self.prepared_muted = prepared_muted;
            self.prepared_colors = prepared_colors;
            self.prepared_hand_colors = prepared_hand_colors;
            self.prepared_programs = prepared_programs;
            self.splits = splits;
            self.gestures = gestures;
            self.muted = muted;
            self.colors = colors;
            self.hand_colors = hand_colors;
            self.programs = programs;
            self.volumes = volumes;
            self.prepared_volumes = prepared_volumes;
            return Err(e);
        }
        Ok(())
    }
    pub fn split_rule(&self, p: Part) -> Option<SplitRule> {
        self.splits.get(&p).copied()
    }
    #[cfg(test)]
    pub fn has_native_gesture(&self, part: Part) -> bool {
        self.gestures.iter().any(|g| g.part == part)
    }
    pub fn paint_native_stroke(
        &mut self,
        part: Part,
        stroke: NativeStroke,
        lower: Role,
        upper: Role,
        audible: bool,
    ) -> io::Result<()> {
        if !self.parts.contains_key(&part)
            || !stroke.valid()
            || stroke.start_us < 0
            || stroke.end_us < 0
            || stroke.start_us as f64 > self.duration * 1_000_000.
            || stroke.end_us as f64 > self.duration * 1_000_000.
            || !(0. ..=1.).contains(&stroke.start_x)
            || !(0. ..=1.).contains(&stroke.end_x)
            || self.gestures.len() >= MAX_GESTURES
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid native split stroke",
            ));
        }
        let old_mute = self.muted.contains(&part);
        self.gestures.push(GestureRule {
            part,
            stroke,
            lower,
            upper,
        });
        if audible {
            self.muted.remove(&part);
        } else {
            self.muted.insert(part);
        }
        if let Err(err) = self.save() {
            self.gestures.pop();
            if old_mute {
                self.muted.insert(part);
            } else {
                self.muted.remove(&part);
            }
            return Err(err);
        }
        Ok(())
    }

    pub fn split_from(&mut self, p: Part, seconds: f64, threshold: u8) -> io::Result<()> {
        self.split_with_roles(p, seconds, threshold, Role::Left, Role::Right)
    }
    pub fn split_with_roles(
        &mut self,
        p: Part,
        seconds: f64,
        threshold: u8,
        lower: Role,
        upper: Role,
    ) -> io::Result<()> {
        if !self.parts.contains_key(&p)
            || !seconds.is_finite()
            || seconds < 0.
            || seconds > self.duration
            || threshold > 127
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid split"));
        }
        self.split_with_roles_and_audible(p, seconds, threshold, lower, upper, self.audible(p))
    }
    /// Commit a custom split and its mute control in one OPART3 transaction.
    /// A cancelled editor never calls this method. If persistence fails,
    /// restore both independent fields before returning the error.
    pub fn split_with_roles_and_audible(
        &mut self,
        p: Part,
        seconds: f64,
        threshold: u8,
        lower: Role,
        upper: Role,
        audible: bool,
    ) -> io::Result<()> {
        if !self.parts.contains_key(&p)
            || !seconds.is_finite()
            || seconds < 0.
            || seconds > self.duration
            || seconds * 1000. >= i64::MAX as f64
            || threshold > 127
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid split"));
        }
        let previous_split = self.splits.insert(
            p,
            SplitRule {
                from_ms: (seconds * 1000.).round() as i64,
                threshold,
                lower,
                upper,
            },
        );
        let was_muted = self.muted.contains(&p);
        if audible {
            self.muted.remove(&p);
        } else {
            self.muted.insert(p);
        }
        if let Err(err) = self.save() {
            match previous_split {
                Some(rule) => {
                    self.splits.insert(p, rule);
                }
                None => {
                    self.splits.remove(&p);
                }
            }
            if was_muted {
                self.muted.insert(p);
            } else {
                self.muted.remove(&p);
            }
            return Err(err);
        }
        Ok(())
    }
    pub fn clear_split(&mut self, p: Part) -> io::Result<()> {
        let old = self.splits.remove(&p);
        let previous_gestures = self.gestures.clone();
        self.gestures.retain(|g| g.part != p);
        if let Err(e) = self.save() {
            if let Some(previous) = old {
                self.splits.insert(p, previous);
            }
            self.gestures = previous_gestures;
            return Err(e);
        }
        Ok(())
    }
    /// Per-note paint layer of native stroke gestures, without falling back
    /// to legacy whole-part assignments. Used by the renderer and score engine.
    pub fn gesture_role(&self, n: &Note) -> Option<Role> {
        let part = Part::of(n);
        if !self.parts.contains_key(&part) {
            return None;
        }
        self.gestures
            .iter()
            .rev()
            .filter(|g| g.part == part)
            .find_map(|gesture| {
                native_split::classify_preview_note(gesture.stroke, n)
                    .map(|above| if above { gesture.upper } else { gesture.lower })
            })
    }
    pub fn note_role(&self, n: &Note) -> Option<Role> {
        let part = Part::of(n);
        self.role(part)?;
        // Per-note overrides supersede legacy whole-track split rules.
        if let Some(role) = self.gesture_role(n) {
            return Some(role);
        }
        if let Some(rule) = self.splits.get(&part)
            && n.end * 1000. >= rule.from_ms as f64
        {
            return Some(if n.pitch <= rule.threshold {
                rule.lower
            } else {
                rule.upper
            });
        }
        self.base_note_role(n)
    }
    /// Preview the exact assignment that a pending threshold or stroke would commit.
    pub(crate) fn preview_split_role(
        &self,
        n: &Note,
        seconds: f64,
        threshold: u8,
        lower: Role,
        upper: Role,
        stroke: Option<native_split::NativeStroke>,
    ) -> Option<Role> {
        if let Some(stroke) = stroke {
            return native_split::classify_preview_note(stroke, n)
                .map(|above| if above { upper } else { lower })
                .or_else(|| self.note_role(n));
        }
        self.gesture_role(n).or_else(|| {
            if n.end * 1000. >= (seconds * 1000.).round() {
                Some(if n.pitch <= threshold { lower } else { upper })
            } else {
                self.base_note_role(n)
            }
        })
    }
    fn base_note_role(&self, n: &Note) -> Option<Role> {
        let part = Part::of(n);
        let default = self.role(part)?;
        if !self.prepared_unresolved
            && let (Some(runs), Some((id, _))) = (self.individual_roles.get(&part), n.source_order)
        {
            let i = runs.partition_point(|&(start, _)| start <= id);
            if i != 0 {
                return Some(runs[i - 1].1);
            }
        }
        let prepared = self
            .prepared_layout
            .as_ref()
            .and_then(|times| times.prepared_track(n))
            .and_then(|track| self.prepared_roles.get(&(part, track)).copied());
        Some(prepared.unwrap_or(default))
    }
    /// All explicitly eligible melodic tracks, for track cycling in lessons.
    #[cfg(test)]
    pub fn exercise_song(&self, song: &Song, hand: Hand) -> Song {
        let mut selected = song.clone();
        selected.notes.retain(|n| {
            n.channel != 9 && self.note_role(n).is_some_and(|role| role.playable(hand))
        });
        selected
    }
    #[cfg(test)]
    pub fn filtered(&self, song: &Song, track: u16, hand: Hand) -> Song {
        let mut selection = song.clone();
        selection.notes.retain(|n| {
            n.track == track
                && n.channel != 9
                && self.note_role(n).is_some_and(|role| role.playable(hand))
        });
        selection
    }
    #[cfg(test)]
    pub fn backing(&self, song: &Song, track: u16, hand: Hand) -> Song {
        self.backing_projection(song, track, hand).0
    }
    #[cfg(test)]
    pub(crate) fn backing_projection(&self, song: &Song, track: u16, hand: Hand) -> (Song, u16) {
        let (song, mask, _) = self.backing_projection_with_owner(song, None, track, hand);
        (song, mask)
    }

    pub(crate) fn backing_projection_shared(
        &self,
        song: &std::sync::Arc<Song>,
        track: u16,
        hand: Hand,
    ) -> (Song, u16, bool) {
        self.backing_projection_with_owner(song, Some(song), track, hand)
    }

    fn backing_projection_with_owner(
        &self,
        song: &Song,
        owner: Option<&std::sync::Arc<Song>>,
        track: u16,
        hand: Hand,
    ) -> (Song, u16, bool) {
        let keep = |n: &Note| {
            // Muting also applies to lesson accompaniment. Exercise notes remain in exercise_song
            // regardless of mute and must not leak into the backing track.
            if !self.note_audible(n) {
                return false;
            }
            if n.channel == 9 {
                return true;
            }
            !((track == crate::midi::ALL_TRACKS || n.track == track)
                && self.note_role(n).is_some_and(|role| role.playable(hand)))
                && self.note_role(n) != Some(Role::Discard)
        };
        self.projected_subset(song, owner, keep)
    }
    #[cfg(test)]
    pub fn available(&self, song: &Song, track: u16, hand: Hand) -> bool {
        song.notes.iter().any(|note| {
            note.track == track
                && note.channel != 9
                && self.note_role(note).is_some_and(|role| role.playable(hand))
        })
    }
}
#[cfg(test)]
mod tests;
