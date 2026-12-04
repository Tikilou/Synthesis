// SPDX-License-Identifier: AGPL-3.0-only
//! Versioned instrument assignment persistence.

use super::{
    Assignments, BTreeMap, BTreeSet, GestureRule, HEADER, HEADER_V2, HEADER_V3, HEADER_V4,
    HEADER_V5, HEADER_V6, HEADER_V7, HEADER_V8, HEADER_V9, MAX_BYTES, MAX_GESTURES, NativeStroke,
    Part, Path, PathBuf, PreviewNote, Role, SPLIT_PREVIEW_LIMIT, Snapshot, Song, SplitRule, Write,
    decode_role_runs, encode, encode_role_runs, identity, io,
};

impl Assignments {
    pub fn default_dir() -> PathBuf {
        crate::history::History::default_path().with_file_name("parts")
    }
    pub fn load(source: &str, song: &Song, dir: &Path) -> Self {
        let mut note_counts = BTreeMap::<Part, usize>::new();
        let mut first_pitches = BTreeMap::<Part, u8>::new();
        for note in &song.notes {
            if note.channel != 9 {
                let part = Part::of(note);
                *note_counts.entry(part).or_default() += 1;
                first_pitches.entry(part).or_insert(note.pitch);
            }
        }
        let original_programs =
            crate::instrument_program::programs_for_parts(song, note_counts.keys().copied());
        // Stratified by ordinal across the entire original part, not
        // just its first 2,500 notes. Large scores retain their last notes
        // while each repaint remains bounded by SPLIT_PREVIEW_LIMIT.
        let mut split_previews = BTreeMap::<Part, Vec<PreviewNote>>::new();
        let mut seen = BTreeMap::<Part, usize>::new();
        for note in song.notes.iter().filter(|n| n.channel != 9) {
            let part = Part::of(note);
            let total = note_counts[&part];
            let limit = total.min(SPLIT_PREVIEW_LIMIT);
            let ordinal = seen.entry(part).or_default();
            let slot = split_previews.entry(part).or_default();
            let target = if limit <= 1 {
                0
            } else {
                slot.len() * (total - 1) / (limit - 1)
            };
            if *ordinal == target {
                slot.push(PreviewNote {
                    source_order: note.source_order,
                    start: note.start,
                    end: note.end,
                    pitch: note.pitch,
                });
            }
            *ordinal += 1;
        }
        let mut parts = note_counts
            .keys()
            .copied()
            .map(|key| (key, Role::Unassigned))
            .collect::<BTreeMap<_, _>>();
        let path = dir.join(format!("{}.tsv", identity(source)));
        let snapshot = Snapshot::load(
            &path,
            MAX_BYTES,
            &[
                HEADER, HEADER_V2, HEADER_V3, HEADER_V4, HEADER_V5, HEADER_V6, HEADER_V7,
                HEADER_V8, HEADER_V9,
            ],
            Some(&encode(source)),
        );
        let mut splits = BTreeMap::new();
        let mut gestures = Vec::new();
        let mut prepared_roles = BTreeMap::new();
        let mut individual_roles = BTreeMap::new();
        let mut prepared_muted = BTreeSet::new();
        let mut prepared_colors = BTreeMap::new();
        let mut prepared_hand_colors = BTreeMap::new();
        let mut prepared_programs = BTreeMap::new();
        let mut prepared_volumes = BTreeMap::new();
        let mut prepared_fingerprint = None;
        let mut prepared_unresolved = false;
        let mut muted = BTreeSet::new();
        let mut percussion_muted = false;
        let mut colors = BTreeMap::new();
        let mut hand_colors = BTreeMap::new();
        let mut programs = BTreeMap::new();
        let mut volumes = BTreeMap::new();
        if source.len() <= 8192
            && let Some(data) = snapshot.text()
        {
            let mut lines = data.lines();
            let header = lines.next();
            let gain_version = header == Some(HEADER_V9);
            let palette_version = header == Some(HEADER_V8) || gain_version;
            let override_version = header == Some(HEADER_V7) || palette_version;
            let mute_version = header == Some(HEADER_V6) || override_version;
            let individual_version = header == Some(HEADER_V5) || mute_version;
            let prepared_version = header == Some(HEADER_V4) || individual_version;
            let version = if prepared_version {
                Some(HEADER_V3)
            } else {
                header
            };
            let mut malformed_prepared = false;
            if matches!(version, Some(HEADER) | Some(HEADER_V2) | Some(HEADER_V3))
                && lines.next() == Some(encode(source).as_str())
            {
                for line in lines.by_ref().take(1024) {
                    let cols = line.split('\t').collect::<Vec<_>>();
                    if prepared_version {
                        match cols.as_slice() {
                            ["H", hash] => {
                                if hash.len() != 64
                                    || !hash.bytes().all(|b| b.is_ascii_hexdigit())
                                    || prepared_fingerprint.replace((*hash).to_owned()).is_some()
                                {
                                    malformed_prepared = true;
                                }
                                continue;
                            }
                            ["N", track, channel, prepared, role] => {
                                if let (Ok(track), Ok(channel), Ok(prepared), Some(role)) = (
                                    track.parse(),
                                    channel.parse(),
                                    prepared.parse::<u16>(),
                                    Role::parse(role),
                                ) {
                                    let part = Part { track, channel };
                                    if !parts.contains_key(&part)
                                        || prepared_roles.insert((part, prepared), role).is_some()
                                    {
                                        malformed_prepared = true;
                                    }
                                } else {
                                    malformed_prepared = true;
                                }
                                continue;
                            }
                            ["Q", track, channel, runs] if individual_version => {
                                if let (Ok(track), Ok(channel), Some(runs)) =
                                    (track.parse(), channel.parse(), decode_role_runs(runs))
                                {
                                    let part = Part { track, channel };
                                    if !parts.contains_key(&part)
                                        || individual_roles.insert(part, runs).is_some()
                                    {
                                        malformed_prepared = true;
                                    }
                                } else {
                                    malformed_prepared = true;
                                }
                                continue;
                            }
                            ["A", track, channel, prepared] if mute_version => {
                                if let (Ok(track), Ok(channel), Ok(prepared)) =
                                    (track.parse(), channel.parse(), prepared.parse::<u16>())
                                {
                                    let part = Part { track, channel };
                                    if !parts.contains_key(&part)
                                        || !prepared_muted.insert((part, prepared))
                                    {
                                        malformed_prepared = true;
                                    }
                                } else {
                                    malformed_prepared = true;
                                }
                                continue;
                            }
                            [kind @ ("K" | "I"), track, channel, prepared, value]
                                if override_version =>
                            {
                                if let (Ok(track), Ok(channel), Ok(prepared), Ok(value)) = (
                                    track.parse(),
                                    channel.parse(),
                                    prepared.parse::<u16>(),
                                    value.parse::<u8>(),
                                ) {
                                    let part = Part { track, channel };
                                    let program = *kind == "I";
                                    let map = if program {
                                        &mut prepared_programs
                                    } else {
                                        &mut prepared_colors
                                    };
                                    if !parts.contains_key(&part)
                                        || value > if program { 127 } else { 6 }
                                        || map.insert((part, prepared), value).is_some()
                                    {
                                        malformed_prepared = true;
                                    }
                                } else {
                                    malformed_prepared = true;
                                }
                                continue;
                            }
                            ["W", track, channel, prepared, gain] if gain_version => {
                                if let (Ok(track), Ok(channel), Ok(prepared), Ok(gain)) = (
                                    track.parse(),
                                    channel.parse(),
                                    prepared.parse::<u16>(),
                                    gain.parse::<u8>(),
                                ) {
                                    let part = Part { track, channel };
                                    if !parts.contains_key(&part)
                                        || gain > 100
                                        || prepared_volumes.insert((part, prepared), gain).is_some()
                                    {
                                        malformed_prepared = true;
                                    }
                                } else {
                                    malformed_prepared = true;
                                }
                                continue;
                            }
                            ["J", track, channel, prepared, left, right] if palette_version => {
                                let slot = |s: &str| {
                                    if s == "-" {
                                        Some(None)
                                    } else {
                                        s.parse::<u8>().ok().filter(|&v| v <= 6).map(Some)
                                    }
                                };
                                if let (
                                    Ok(track),
                                    Ok(channel),
                                    Ok(prepared),
                                    Some(left),
                                    Some(right),
                                ) = (
                                    track.parse(),
                                    channel.parse(),
                                    prepared.parse::<u16>(),
                                    slot(left),
                                    slot(right),
                                ) {
                                    let part = Part { track, channel };
                                    if !parts.contains_key(&part)
                                        || [left, right] == [None; 2]
                                        || prepared_hand_colors
                                            .insert((part, prepared), [left, right])
                                            .is_some()
                                    {
                                        malformed_prepared = true;
                                    }
                                } else {
                                    malformed_prepared = true;
                                }
                                continue;
                            }
                            [kind, ..]
                                if matches!(
                                    *kind,
                                    "H" | "N" | "Q" | "A" | "K" | "I" | "J" | "W"
                                ) =>
                            {
                                malformed_prepared = true;
                                continue;
                            }
                            _ => {}
                        }
                    }
                    match (version, cols.as_slice()) {
                        (Some(HEADER), [track, channel, role])
                        | (Some(HEADER_V2) | Some(HEADER_V3), ["P", track, channel, role]) => {
                            if let (Ok(track), Ok(channel), Some(role)) =
                                (track.parse(), channel.parse(), Role::parse(role))
                                && let Some(item) = parts.get_mut(&Part { track, channel })
                            {
                                *item = role;
                            }
                        }
                        (Some(HEADER_V2), ["S", track, channel, at, pitch])
                        | (Some(HEADER_V3), ["S", track, channel, at, pitch]) => {
                            if let (Ok(track), Ok(channel), Ok(from_ms), Ok(threshold)) = (
                                track.parse(),
                                channel.parse(),
                                at.parse::<i64>(),
                                pitch.parse::<u8>(),
                            ) {
                                let part = Part { track, channel };
                                if parts.contains_key(&part)
                                    && from_ms >= 0
                                    && (from_ms as f64) <= song.duration * 1000.
                                {
                                    splits.insert(
                                        part,
                                        SplitRule {
                                            from_ms,
                                            threshold,
                                            lower: Role::Left,
                                            upper: Role::Right,
                                        },
                                    );
                                }
                            }
                        }
                        (Some(HEADER_V3), ["G", track, channel, t0, t1, x0, x1, lower, upper]) => {
                            if let (
                                Ok(track),
                                Ok(channel),
                                Ok(t0),
                                Ok(t1),
                                Ok(x0),
                                Ok(x1),
                                Some(lower),
                                Some(upper),
                            ) = (
                                track.parse(),
                                channel.parse(),
                                t0.parse::<i64>(),
                                t1.parse::<i64>(),
                                x0.parse::<i32>(),
                                x1.parse::<i32>(),
                                Role::parse(lower),
                                Role::parse(upper),
                            ) {
                                let part = Part { track, channel };
                                let stroke = NativeStroke {
                                    start_us: t0,
                                    end_us: t1,
                                    start_x: x0 as f32 / 1000.,
                                    end_x: x1 as f32 / 1000.,
                                };
                                if parts.contains_key(&part)
                                    && t0 >= 0
                                    && t1 >= 0
                                    && t0 as f64 <= song.duration * 1_000_000.
                                    && t1 as f64 <= song.duration * 1_000_000.
                                    && (0..=1000).contains(&x0)
                                    && (0..=1000).contains(&x1)
                                    && stroke.valid()
                                    && gestures.len() < MAX_GESTURES
                                {
                                    gestures.push(GestureRule {
                                        part,
                                        stroke,
                                        lower,
                                        upper,
                                    });
                                }
                            }
                        }
                        (Some(HEADER_V3), ["D", "1"]) => percussion_muted = true,
                        (Some(HEADER_V3), ["M", track, channel, "1"]) => {
                            if let (Ok(track), Ok(channel)) = (track.parse(), channel.parse()) {
                                let part = Part { track, channel };
                                if parts.contains_key(&part) {
                                    muted.insert(part);
                                }
                            }
                        }
                        (Some(HEADER_V3), ["C", track, channel, color]) => {
                            if let (Ok(track), Ok(channel), Ok(color)) =
                                (track.parse(), channel.parse(), color.parse::<u8>())
                            {
                                let part = Part { track, channel };
                                if parts.contains_key(&part) && color < 7 {
                                    colors.insert(part, color);
                                }
                            }
                        }
                        (Some(HEADER_V3), ["V", track, channel, left, right]) => {
                            if let (Ok(track), Ok(channel), Ok(left), Ok(right)) = (
                                track.parse(),
                                channel.parse(),
                                left.parse::<u8>(),
                                right.parse::<u8>(),
                            ) {
                                let part = Part { track, channel };
                                if parts.contains_key(&part)
                                    && left < 7
                                    && right < 7
                                    && [left, right] != [0, 1]
                                {
                                    hand_colors.insert(part, [left, right]);
                                }
                            }
                        }
                        (Some(HEADER_V3), ["L", track, channel, gain]) => {
                            if let (Ok(track), Ok(channel), Ok(gain)) =
                                (track.parse(), channel.parse(), gain.parse::<u8>())
                            {
                                let part = Part { track, channel };
                                if parts.contains_key(&part) && gain <= 100 {
                                    volumes.insert(part, gain);
                                }
                            }
                        }
                        (Some(HEADER_V3), ["T", track, channel, program]) => {
                            if let (Ok(track), Ok(channel), Ok(program)) =
                                (track.parse(), channel.parse(), program.parse::<u8>())
                            {
                                let part = Part { track, channel };
                                if parts.contains_key(&part) && program <= 127 {
                                    programs.insert(part, program);
                                }
                            }
                        }
                        (Some(HEADER_V3), ["S", track, channel, at, pitch, lower, upper]) => {
                            if let (
                                Ok(track),
                                Ok(channel),
                                Ok(from_ms),
                                Ok(threshold),
                                Some(lower),
                                Some(upper),
                            ) = (
                                track.parse(),
                                channel.parse(),
                                at.parse::<i64>(),
                                pitch.parse::<u8>(),
                                Role::parse(lower),
                                Role::parse(upper),
                            ) {
                                let part = Part { track, channel };
                                if parts.contains_key(&part)
                                    && from_ms >= 0
                                    && (from_ms as f64) <= song.duration * 1000.
                                {
                                    splits.insert(
                                        part,
                                        SplitRule {
                                            from_ms,
                                            threshold,
                                            lower,
                                            upper,
                                        },
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            if prepared_version {
                prepared_unresolved = true;
                if malformed_prepared
                    || (prepared_roles.is_empty()
                        && individual_roles.is_empty()
                        && prepared_muted.is_empty()
                        && prepared_colors.is_empty()
                        && prepared_programs.is_empty()
                        && prepared_hand_colors.is_empty()
                        && prepared_volumes.is_empty())
                    || (header == Some(HEADER_V5) && individual_roles.is_empty())
                    || (header == Some(HEADER_V6) && prepared_muted.is_empty())
                    || (header == Some(HEADER_V7)
                        && prepared_colors.is_empty()
                        && prepared_programs.is_empty())
                    || (header == Some(HEADER_V8) && prepared_hand_colors.is_empty())
                    || (gain_version && prepared_volumes.is_empty())
                    || lines.next().is_some()
                {
                    prepared_fingerprint = None;
                }
            }
        }
        let default_colors = parts
            .keys()
            .copied()
            .enumerate()
            .map(|(i, p)| (p, (i % 6) as u8))
            .collect();
        Self {
            source: source.into(),
            path,
            snapshot,
            revision: 0,
            duration: song.duration,
            parts,
            prepared_roles,
            individual_roles,
            prepared_muted,
            prepared_colors,
            prepared_hand_colors,
            prepared_programs,
            prepared_volumes,
            prepared_fingerprint,
            prepared_layout: None,
            native_playback: None,
            prepared_unresolved,
            note_counts,
            first_pitches,
            original_programs,
            split_previews,
            splits,
            gestures,
            muted,
            percussion_muted,
            default_colors,
            colors,
            hand_colors,
            programs,
            volumes,
        }
    }
    pub(super) fn encoded_settings(&self) -> io::Result<Vec<u8>> {
        if self.prepared_unresolved {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "prepared roles do not match the current source",
            ));
        }
        if self.source.len() > 8192 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "source too long",
            ));
        }
        // load() admits 1,024 records and at most 16 KiB. Never claim an
        // atomic save succeeded if reopening it would silently truncate
        // gesture or instrument records.
        let record_count = self.parts.len()
            + self.programs.len()
            + self.volumes.len()
            + self.colors.len()
            + self.hand_colors.len()
            + self.muted.len()
            + self.gestures.len()
            + self.splits.len()
            + self.prepared_roles.len()
            + self.individual_roles.len()
            + self.prepared_muted.len()
            + self.prepared_colors.len()
            + self.prepared_hand_colors.len()
            + self.prepared_programs.len()
            + self.prepared_volumes.len()
            + usize::from(self.has_prepared_overrides())
            + usize::from(self.percussion_muted);
        if record_count > 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "too many part records",
            ));
        }
        let mut f = Vec::new();
        {
            let header = if !self.prepared_volumes.is_empty() {
                HEADER_V9
            } else if !self.prepared_hand_colors.is_empty() {
                HEADER_V8
            } else if !self.prepared_colors.is_empty() || !self.prepared_programs.is_empty() {
                HEADER_V7
            } else if !self.prepared_muted.is_empty() {
                HEADER_V6
            } else if !self.individual_roles.is_empty() {
                HEADER_V5
            } else if self.prepared_roles.is_empty() {
                HEADER_V3
            } else {
                HEADER_V4
            };
            writeln!(f, "{header}")?;
            writeln!(f, "{}", encode(&self.source))?;
            if self.percussion_muted {
                writeln!(f, "D\t1")?;
            }
            if self.has_prepared_overrides() {
                let hash = self.prepared_fingerprint.as_ref().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "prepared role fingerprint missing",
                    )
                })?;
                writeln!(f, "H\t{hash}")?;
                for ((part, track), role) in &self.prepared_roles {
                    writeln!(
                        f,
                        "N\t{}\t{}\t{}\t{}",
                        part.track,
                        part.channel,
                        track,
                        role.code()
                    )?;
                }
            }
            for (p, track) in &self.prepared_muted {
                writeln!(f, "A\t{}\t{}\t{}", p.track, p.channel, track)?;
            }
            for ((p, track), value) in &self.prepared_colors {
                writeln!(f, "K\t{}\t{}\t{}\t{}", p.track, p.channel, track, value)?;
            }
            for ((p, track), [left, right]) in &self.prepared_hand_colors {
                let field = |v: Option<u8>| v.map_or_else(|| "-".into(), |v| v.to_string());
                writeln!(
                    f,
                    "J\t{}\t{}\t{}\t{}\t{}",
                    p.track,
                    p.channel,
                    track,
                    field(*left),
                    field(*right)
                )?;
            }
            for ((p, track), gain) in &self.prepared_volumes {
                writeln!(f, "W\t{}\t{}\t{}\t{}", p.track, p.channel, track, gain)?;
            }
            for ((p, track), value) in &self.prepared_programs {
                writeln!(f, "I\t{}\t{}\t{}\t{}", p.track, p.channel, track, value)?;
            }
            for (p, runs) in &self.individual_roles {
                writeln!(
                    f,
                    "Q\t{}\t{}\t{}",
                    p.track,
                    p.channel,
                    encode_role_runs(runs)
                )?;
            }
            for (p, role) in &self.parts {
                writeln!(f, "P\t{}\t{}\t{}", p.track, p.channel, role.code())?;
            }
            for (p, gain) in &self.volumes {
                writeln!(f, "L\t{}\t{}\t{}", p.track, p.channel, gain)?;
            }
            for (p, program) in &self.programs {
                writeln!(f, "T\t{}\t{}\t{}", p.track, p.channel, program)?;
            }
            for (p, color) in &self.colors {
                writeln!(f, "C\t{}\t{}\t{}", p.track, p.channel, color)?;
            }
            for (p, [left, right]) in &self.hand_colors {
                writeln!(f, "V\t{}\t{}\t{}\t{}", p.track, p.channel, left, right)?;
            }
            for p in &self.muted {
                writeln!(f, "M\t{}\t{}\t1", p.track, p.channel)?;
            }
            for g in &self.gestures {
                writeln!(
                    f,
                    "G\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    g.part.track,
                    g.part.channel,
                    g.stroke.start_us,
                    g.stroke.end_us,
                    (g.stroke.start_x * 1000.).round() as i32,
                    (g.stroke.end_x * 1000.).round() as i32,
                    g.lower.code(),
                    g.upper.code()
                )?;
            }
            for (p, rule) in &self.splits {
                writeln!(
                    f,
                    "S\t{}\t{}\t{}\t{}\t{}\t{}",
                    p.track,
                    p.channel,
                    rule.from_ms,
                    rule.threshold,
                    rule.lower.code(),
                    rule.upper.code()
                )?;
            }
        }
        if f.len() as u64 > MAX_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "part records too large",
            ));
        }
        Ok(f)
    }
    pub(super) fn save(&mut self) -> io::Result<()> {
        let bytes = self.encoded_settings()?;
        self.snapshot.replace(&self.path, MAX_BYTES, |f| {
            f.extend(bytes);
            Ok(())
        })?;
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }
}
