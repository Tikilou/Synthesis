// SPDX-License-Identifier: AGPL-3.0-only
//! Conservative MusicXML score-partwise to Standard MIDI conversion.
//! Score-timewise is not supported. Resource budgets bound repeat expansion,
//! navigation, notation metadata and MIDI track transformations.
mod archive;
use archive::mxl_score;
mod score_parser;
use score_parser::descendants;
use score_parser::parse_part;
use score_parser::part_info;
use score_parser::score_parts;
use score_parser::velocity_at;
mod navigation;
use navigation::expand_score_repeats;
mod smf_encoding;
use smf_encoding::distribute_channel_commands;
use smf_encoding::meta;
use smf_encoding::split_part_by_key;
use smf_encoding::split_tracks_by_channel;
use smf_encoding::split_tracks_by_program;
use smf_encoding::track_chunk;

use crate::midi::MidiError;
use roxmltree::{Document, Node};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::Component;
use zip::ZipArchive;

const PPQ: u16 = 960;
const MAX_PARTS: usize = 128;
const MAX_MEASURES: usize = 20_000;
const MAX_NOTES: usize = 500_000;
const MAX_EVENTS: usize = 1_000_000;
const MAX_EXPANDED_MEASURES: usize = 100_000;
const MAX_XML_NODES: u32 = 2_000_000;
const MAX_EXPANDED_NODES: usize = 4_000_000;
const MAX_NAME_BYTES: usize = 4096;
const MAX_VOICE_BYTES: usize = 256;
const MAX_TRACKS: usize = 1024;
const MAX_EVENT_STORAGE: usize = 128 * 1024 * 1024;
const MAX_NOTE_STORAGE: usize = 128 * 1024 * 1024;
const MAX_INTERMEDIATE_EVENTS: usize = 1_000_000;
const MAX_SMF_BYTES: usize = 64 * 1024 * 1024;

fn limit(reason: &str) -> MidiError {
    bad(format!("limite de ressources : {reason}"))
}
fn parse_document(text: &str) -> Result<Document<'_>, MidiError> {
    Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            nodes_limit: MAX_XML_NODES,
            ..Default::default()
        },
    )
    .map_err(|error| match error {
        roxmltree::Error::NodesLimitReached => limit("nombre de nœuds XML"),
        _ => bad(error.to_string()),
    })
}
#[derive(Default)]
struct ParseBudget {
    notes: usize,
    note_bytes: usize,
    nodes: usize,
    intermediate_events: usize,
}
impl ParseBudget {
    fn visit(&mut self, nodes: usize) -> Result<(), MidiError> {
        self.nodes = self.nodes.saturating_add(nodes);
        if self.nodes > MAX_EXPANDED_NODES {
            return Err(limit("parcours après répétitions"));
        }
        Ok(())
    }
    fn routed_notes(
        &mut self,
        count: usize,
        voice: &str,
        spelling: Option<&crate::midi::NotationPitchSpelling>,
    ) -> Result<(), MidiError> {
        let spelling_bytes = spelling.map_or(0, |p| {
            p.accidental
                .as_ref()
                .map_or(0, String::len)
                .saturating_add(p.accidental_smufl.as_ref().map_or(0, String::len))
        });
        // Allow for tie endpoints and the copied voice in the tie key.
        let weight = std::mem::size_of::<TieEndpoint>()
            .saturating_add(voice.len().saturating_mul(2))
            .saturating_add(spelling_bytes)
            .saturating_add(64);
        self.notes = self.notes.saturating_add(count);
        self.note_bytes = self.note_bytes.saturating_add(weight.saturating_mul(count));
        if self.notes > MAX_NOTES || self.note_bytes > MAX_NOTE_STORAGE {
            return Err(limit("notes routées sur l'ensemble de la partition"));
        }
        Ok(())
    }
    fn intermediate(&mut self, count: usize) -> Result<(), MidiError> {
        self.intermediate_events = self.intermediate_events.saturating_add(count);
        if self.intermediate_events > MAX_INTERMEDIATE_EVENTS {
            return Err(limit("événements intermédiaires"));
        }
        Ok(())
    }
}
type SmfEvent = (u64, u64, Vec<u8>);
type SmfTrack = Vec<SmfEvent>;
#[derive(Default)]
struct TrackBudget {
    events: usize,
    bytes: usize,
    tracks: usize,
}
impl TrackBudget {
    fn add(&mut self, count: usize, bytes: usize) -> Result<(), MidiError> {
        self.events = self.events.saturating_add(count);
        self.bytes = self.bytes.saturating_add(bytes);
        if self.events > MAX_EVENTS || self.bytes > MAX_EVENT_STORAGE {
            return Err(limit("nombre ou poids des événements MIDI convertis"));
        }
        Ok(())
    }
    fn event(&mut self, event: &SmfEvent, copies: usize) -> Result<(), MidiError> {
        self.add(
            copies,
            (std::mem::size_of::<SmfEvent>().saturating_add(event.2.len())).saturating_mul(copies),
        )
    }
    fn track_count(&mut self, count: usize) -> Result<(), MidiError> {
        self.tracks = self.tracks.saturating_add(count);
        if self.tracks > MAX_TRACKS {
            return Err(limit("nombre de pistes MIDI converties"));
        }
        Ok(())
    }
    fn track(&mut self, track: &SmfTrack) -> Result<(), MidiError> {
        self.track_count(1)?;
        for event in track {
            self.event(event, 1)?;
        }
        Ok(())
    }
    fn push(&mut self, track: &mut SmfTrack, event: SmfEvent) -> Result<(), MidiError> {
        self.event(&event, 1)?;
        track.push(event);
        Ok(())
    }
}
const MAX_QUARTERS: f64 = 10_000_000.;
const MAX_MXL_ENTRIES: usize = 4096;
const MAX_MXL_CONTAINER_BYTES: u64 = 1024 * 1024;
const MAX_MXL_SCORE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
struct Position {
    measure: usize,
    quarter: f64,
}

#[derive(Clone, Debug)]
struct XmlNote {
    pitch: u8,
    pitch_spelling: Option<crate::midi::NotationPitchSpelling>,
    velocity: Option<u8>,
    instrument: usize,
    voice: String,
    staff: u32,
    clef: Option<crate::midi::NotationClef>,
    key_signature: Option<crate::midi::NotationKeySignature>,
    source_order: u64,
    start: Position,
    end: Position,
}

#[derive(Clone, Debug)]
struct TieEndpoint {
    note: XmlNote,
    stops_before_start: bool,
    start_quarter: f64,
    end_quarter: f64,
}

#[derive(Clone, Debug)]
enum GlobalKind {
    Tempo(u32),
    Meter(u8, u8),
}

#[derive(Clone, Debug)]
struct GlobalEvent {
    measure: usize,
    quarter: f64,
    order: u64,
    kind: GlobalKind,
}

#[derive(Clone, Debug)]
struct Measure {
    notes: Vec<XmlNote>,
    events: Vec<(f64, u64, Vec<u8>)>,
    notation_key_events: Vec<NotationKeyEvent>,
    velocity_events: Vec<(f64, u64, u8)>,
    route_channels: Vec<(f64, u64, usize, u8)>,
    route_pan_events: Vec<(f64, u64, usize, u8)>,
    route_volume_events: Vec<(f64, u64, usize, u8)>,
    global_route_controls: Vec<(f64, u64, u8, u8, bool)>,
    route_patch_events: Vec<TimedRoutePatchChange>,
    span: f64,
    expected_span: f64,
    implicit: bool,
}

#[derive(Clone, Debug)]
struct NotationKeyEvent {
    quarter: f64,
    order: u64,
    staff: u32,
    signature: Option<crate::midi::NotationKeySignature>,
    shape: Option<crate::midi::NotationKeyShape>,
    cancel_fifths: Option<i8>,
    cancel_location: crate::midi::NotationCancelLocation,
}

#[derive(Clone, Copy, Debug)]
struct RoutePatchChange {
    route: usize,
    bank: Option<u16>,
    program: Option<u8>,
}

#[derive(Clone, Copy, Debug)]
struct TimedRoutePatchChange {
    quarter: f64,
    order: u64,
    change: RoutePatchChange,
}

#[derive(Clone, Copy, Debug)]
struct LocatedRoutePatchChange {
    tick: u64,
    order: u64,
    bank: Option<u16>,
    program: Option<u8>,
}

#[derive(Clone, Debug)]
struct Part {
    name: String,
    instruments: Vec<MidiInstrument>,
    measures: Vec<Measure>,
    staff_count: u32,
}

#[derive(Clone, Debug)]
struct RouteChannelTimeline {
    initial_channels: Vec<u8>,
    route_has_pan: Vec<bool>,
    changes: Vec<Vec<(u64, u64, u8)>>,
    used_masks: Vec<Vec<u16>>,
}

impl RouteChannelTimeline {
    fn new(instruments: &[MidiInstrument], changes: &[(u64, u64, usize, u8)]) -> Self {
        let mut by_route = vec![Vec::new(); instruments.len()];
        for &(tick, order, route, channel) in changes {
            if let Some(route_changes) = by_route.get_mut(route) {
                route_changes.push((tick, order, channel));
            }
        }
        let mut used_masks = Vec::with_capacity(by_route.len());
        for (route, route_changes) in by_route.iter_mut().enumerate() {
            route_changes.sort_by_key(|(tick, order, _)| (*tick, *order));
            let mut mask = 1u16 << instruments[route].channel;
            let mut prefix = Vec::with_capacity(route_changes.len() + 1);
            prefix.push(mask);
            for &(_, _, channel) in route_changes.iter() {
                mask |= 1u16 << channel;
                prefix.push(mask);
            }
            used_masks.push(prefix);
        }
        Self {
            initial_channels: instruments.iter().map(|item| item.channel).collect(),
            route_has_pan: instruments.iter().map(|item| item.pan.is_some()).collect(),
            changes: by_route,
            used_masks,
        }
    }
}

fn route_channel_at(
    timeline: &RouteChannelTimeline,
    route: usize,
    tick: u64,
    order: u64,
) -> Result<u8, MidiError> {
    let route_changes = timeline
        .changes
        .get(route)
        .ok_or_else(|| bad("route de canal MusicXML invalide"))?;
    let index =
        route_changes.partition_point(|(at, event_order, _)| (*at, *event_order) < (tick, order));
    Ok(index
        .checked_sub(1)
        .map_or(timeline.initial_channels[route], |index| {
            route_changes[index].2
        }))
}

fn route_channels_at(
    timeline: &RouteChannelTimeline,
    tick: u64,
    order: u64,
    only_routes_without_pan: bool,
) -> Vec<u8> {
    let mut mask = 0u16;
    for route in 0..timeline.initial_channels.len() {
        if only_routes_without_pan && timeline.route_has_pan[route] {
            continue;
        }
        let route_changes = &timeline.changes[route];
        let index = route_changes
            .partition_point(|(at, event_order, _)| (*at, *event_order) < (tick, order));
        mask |= timeline.used_masks[route][index];
    }
    (0..16)
        .filter(|channel| mask & (1u16 << channel) != 0)
        .map(|channel| channel as u8)
        .collect()
}

#[derive(Clone, Debug)]
struct MidiInstrument {
    id: Option<String>,
    channel: u8,
    /// MusicXML's 1-based 14-bit bank converted to MIDI's 0-based bank value.
    bank: Option<u16>,
    program: u8,
    volume: Option<u8>,
    pan: Option<u8>,
    /// MusicXML's 1-based percussion note converted to MIDI's 0-based pitch.
    midi_unpitched: Option<u8>,
}

#[derive(Clone, Debug)]
struct PartInfo {
    name: String,
    instruments: Vec<MidiInstrument>,
}

#[derive(Clone, Copy)]
struct MeasureSource<'a, 'input> {
    wrapper: Node<'a, 'input>,
    music: Option<Node<'a, 'input>>,
}

struct ScorePart<'a, 'input> {
    id: String,
    measures: Vec<MeasureSource<'a, 'input>>,
}

#[derive(Clone, Default)]
struct RepeatMarker {
    forward: bool,
    backward_times: Option<usize>,
    endings: Vec<EndingMarker>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum NavigationJump {
    DaCapo,
    DalSegno(String),
    ToCoda(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NavigationDirective {
    jump: NavigationJump,
    times: Vec<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct MeasureNavigation {
    segno: Option<String>,
    coda: Option<String>,
    directive: Option<NavigationDirective>,
    fine_times: Option<Vec<usize>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct EndingMarker {
    numbers: Vec<usize>,
    kind: EndingKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EndingKind {
    Start,
    Stop,
    Discontinue,
}

#[derive(Clone, Copy)]
struct RepeatLoop {
    start: usize,
    end: usize,
    times: usize,
}

fn bad(message: impl Into<String>) -> MidiError {
    MidiError(format!("MusicXML : {}", message.into()))
}

/// Convert supported MusicXML `score-partwise` content to an in-memory SMF.
/// Unsupported XML documents and malformed/oversized scores are rejected.
pub fn to_smf(bytes: &[u8]) -> Result<Vec<u8>, MidiError> {
    let prefs = crate::musicxml_prefs::Preferences::load(&crate::musicxml_prefs::default_path());
    to_smf_xml(
        &score_xml(bytes)?,
        prefs.split_voices,
        prefs.distribute_track_channels,
    )
}

fn score_xml(bytes: &[u8]) -> Result<Vec<u8>, MidiError> {
    if bytes.len() > 64 * 1024 * 1024 {
        return Err(bad("fichier supérieur à 64 Mo"));
    }
    if bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"PK\x05\x06")
        || bytes.starts_with(b"PK\x07\x08")
    {
        mxl_score(bytes)
    } else {
        Ok(bytes.to_vec())
    }
}

fn xml_int(text: &str) -> i32 {
    let bytes = text.as_bytes();
    let mut index = bytes
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .unwrap_or(bytes.len());
    let negative = bytes.get(index) == Some(&b'-');
    if matches!(bytes.get(index), Some(b'-' | b'+')) {
        index += 1;
    }
    let hex = bytes.get(index) == Some(&b'0') && matches!(bytes.get(index + 1), Some(b'x' | b'X'));
    if hex {
        index += 2;
    }
    let radix: i64 = if hex { 16 } else { 10 };
    let mut value: i64 = 0;
    while let Some(digit) = bytes
        .get(index)
        .and_then(|b| char::from(*b).to_digit(radix as u32))
    {
        value = (value * radix + i64::from(digit)).min(i64::from(u32::MAX) + 1);
        index += 1;
    }
    let value = if negative { -value } else { value };
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Count noninteger pitch alterations. Integer conversion truncates
/// microtones toward zero; report the count to the user.
pub fn non_integer_alter_count(bytes: &[u8]) -> usize {
    let Ok(xml) = score_xml(bytes) else {
        return 0;
    };
    let Ok(text) = std::str::from_utf8(&xml) else {
        return 0;
    };
    let Ok(document) = parse_document(text) else {
        return 0;
    };
    document
        .descendants()
        .filter(|node| {
            node.has_tag_name("alter")
                && node
                    .parent_element()
                    .is_some_and(|p| p.has_tag_name("pitch"))
        })
        .filter(|node| {
            node.text()
                .unwrap_or_default()
                .trim()
                .parse::<i32>()
                .is_err()
        })
        .count()
}

fn to_smf_xml(
    bytes: &[u8],
    split_voices: bool,
    distribute_track_channels: bool,
) -> Result<Vec<u8>, MidiError> {
    if bytes.len() as u64 > MAX_MXL_SCORE_BYTES {
        return Err(bad("fichier XML supérieur à 64 Mio"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| bad("encodage XML non UTF-8"))?;
    let document = parse_document(text)?;
    let score = document.root_element();
    let (mut score_parts, timewise) = score_parts(score)?;
    expand_score_repeats(&mut score_parts)?;
    let mut measure_span_hints = None;
    if timewise {
        let mut budget = ParseBudget::default();
        let mut spans = vec![0f64; score_parts[0].measures.len()];
        for (index, part) in score_parts.iter().enumerate() {
            let fallback_channel = if index % 15 == 9 {
                ((index + 1) % 15) as u8
            } else {
                (index % 16) as u8
            };
            let info = part_info(score, &part.id, fallback_channel)?;
            let mut ignored_globals = Vec::new();
            let mut ignored_order = 0;
            let parsed = parse_part(
                &part.measures,
                None,
                info.name,
                info.instruments,
                &mut ignored_globals,
                &mut ignored_order,
                &mut budget,
            )?;
            for (measure_index, measure) in parsed.measures.into_iter().enumerate() {
                spans[measure_index] = spans[measure_index].max(measure.span);
            }
        }
        measure_span_hints = Some(spans);
    }
    let mut parts = Vec::with_capacity(score_parts.len());
    let mut globals = Vec::new();
    let mut global_order = 0u64;
    let mut budget = ParseBudget::default();
    for (index, part) in score_parts.iter().enumerate() {
        let fallback_channel = if index % 15 == 9 {
            ((index + 1) % 15) as u8
        } else {
            (index % 16) as u8
        };
        let info = part_info(score, &part.id, fallback_channel)?;
        parts.push(parse_part(
            &part.measures,
            measure_span_hints.as_deref(),
            info.name,
            info.instruments,
            &mut globals,
            &mut global_order,
            &mut budget,
        )?);
    }
    let measure_count = parts
        .iter()
        .map(|part| part.measures.len())
        .max()
        .unwrap_or(0);
    let mut measure_offsets = vec![0f64; measure_count + 1];
    for measure in 0..measure_count {
        let span = parts
            .iter()
            .filter_map(|part| part.measures.get(measure))
            .map(|measure| measure.span)
            .fold(0f64, f64::max);
        measure_offsets[measure + 1] = measure_offsets[measure] + span;
        if !measure_offsets[measure + 1].is_finite() || measure_offsets[measure + 1] > MAX_QUARTERS
        {
            return Err(bad("durée totale hors limites"));
        }
    }

    let to_tick_at = |measure: usize, quarter: f64| -> Result<u64, MidiError> {
        let offset = *measure_offsets
            .get(measure)
            .ok_or_else(|| bad("position de mesure invalide"))?;
        let quarter = offset + quarter;
        if !quarter.is_finite() || !(0. ..=MAX_QUARTERS).contains(&quarter) {
            return Err(bad("position MIDI hors limites"));
        }
        Ok((quarter * f64::from(PPQ)).round() as u64)
    };
    let to_tick = |position: Position| to_tick_at(position.measure, position.quarter);

    let mut conductor = vec![
        (0, 0, meta(0x51, &[0x07, 0xa1, 0x20])),
        (0, 1, meta(0x58, &[4, 2, 24, 8])),
    ];
    globals.sort_by(|left, right| {
        left.measure
            .cmp(&right.measure)
            .then_with(|| left.quarter.total_cmp(&right.quarter))
            .then_with(|| left.order.cmp(&right.order))
    });
    // Replace same-tick values by the final declaration, as tempo and meter
    // are global score properties in the single-tempo-map SMF representation.
    let mut global_ticks = HashMap::<(u64, u8), (u64, Vec<u8>)>::new();
    for event in globals {
        let tick = to_tick(Position {
            measure: event.measure,
            quarter: event.quarter,
        })?;
        let (kind, data) = match event.kind {
            GlobalKind::Tempo(microseconds) => (0x51, meta(0x51, &microseconds.to_be_bytes()[1..])),
            GlobalKind::Meter(numerator, denominator) => {
                let log2 = denominator.trailing_zeros() as u8;
                (0x58, meta(0x58, &[numerator, log2, 24, 8]))
            }
        };
        global_ticks.insert((tick, kind), (event.order, data));
    }
    for ((tick, _kind), (order, bytes)) in global_ticks {
        conductor.push((tick, order + 2, bytes));
    }

    let route_channel_timelines = parts
        .iter()
        .map(|part| -> Result<RouteChannelTimeline, MidiError> {
            let changes =
                part.measures
                    .iter()
                    .enumerate()
                    .flat_map(|(measure_index, measure)| {
                        measure.route_channels.iter().map(
                            move |(quarter, order, route, channel)| {
                                Ok((
                                    to_tick_at(measure_index, *quarter)?,
                                    *order,
                                    *route,
                                    *channel,
                                ))
                            },
                        )
                    })
                    .collect::<Result<Vec<_>, MidiError>>()?;
            Ok(RouteChannelTimeline::new(&part.instruments, &changes))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let velocity_events_by_part = parts
        .iter()
        .map(|part| -> Result<Vec<(u64, u64, u8)>, MidiError> {
            let mut events = part
                .measures
                .iter()
                .enumerate()
                .flat_map(|(measure_index, measure)| {
                    measure
                        .velocity_events
                        .iter()
                        .map(move |(quarter, order, value)| {
                            Ok((to_tick_at(measure_index, *quarter)?, *order, *value))
                        })
                })
                .collect::<Result<Vec<_>, MidiError>>()?;
            events.sort_by_key(|(tick, order, _)| (*tick, *order));
            Ok(events)
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut route_configs =
        HashMap::<u8, std::collections::HashSet<(Option<u16>, u8, Option<u8>, Option<u8>)>>::new();
    let mut route_counts = HashMap::<u8, usize>::new();
    let mut channels_with_volume = std::collections::HashSet::<u8>::new();
    for part in &parts {
        for instrument in &part.instruments {
            *route_counts.entry(instrument.channel).or_default() += 1;
            if instrument.volume.is_some() {
                channels_with_volume.insert(instrument.channel);
            }
            route_configs
                .entry(instrument.channel)
                .or_default()
                .insert((
                    instrument.bank,
                    instrument.program,
                    instrument.volume,
                    instrument.pan,
                ));
        }
    }

    let mut shared_channels = route_configs
        .iter()
        .filter_map(|(&channel, configs)| (configs.len() > 1).then_some(channel))
        .collect::<std::collections::HashSet<_>>();
    for (part_index, part) in parts.iter().enumerate() {
        for (measure_index, measure) in part.measures.iter().enumerate() {
            for &(quarter, order, route, _) in &measure.route_volume_events {
                part.instruments
                    .get(route)
                    .ok_or_else(|| bad("route de volume MusicXML invalide"))?;
                let channel = route_channel_at(
                    &route_channel_timelines[part_index],
                    route,
                    to_tick_at(measure_index, quarter)?,
                    order.saturating_add(2),
                )?;
                channels_with_volume.insert(channel);
                if route_counts.get(&channel).is_some_and(|count| *count > 1) {
                    shared_channels.insert(channel);
                }
            }
            for event in &measure.route_patch_events {
                let route_instrument = part
                    .instruments
                    .get(event.change.route)
                    .ok_or_else(|| bad("route de programme MusicXML invalide"))?;
                let channel = route_channel_at(
                    &route_channel_timelines[part_index],
                    event.change.route,
                    to_tick_at(measure_index, event.quarter)?,
                    event.order.saturating_add(2),
                )?;
                if route_counts.get(&channel).is_some_and(|count| *count > 1)
                    || route_instrument.channel != channel
                {
                    shared_channels.insert(channel);
                }
            }
            for &(_, _, route, channel) in &measure.route_channels {
                let instrument = part
                    .instruments
                    .get(route)
                    .ok_or_else(|| bad("route de canal MusicXML invalide"))?;
                shared_channels.insert(instrument.channel);
                shared_channels.insert(channel);
            }
        }
    }
    let mut pan_events_by_channel = HashMap::<u8, Vec<(u64, u64, u8)>>::new();
    let mut pan_events_by_route = HashMap::<(usize, usize), Vec<(u64, u64, u8)>>::new();
    let mut volume_events_by_route = HashMap::<(usize, usize), Vec<(u64, u64, u8)>>::new();
    let mut patch_events_by_route = HashMap::<(usize, usize), Vec<LocatedRoutePatchChange>>::new();
    for (part_index, part) in parts.iter().enumerate() {
        for (measure_index, measure) in part.measures.iter().enumerate() {
            for (quarter, order, route, value) in &measure.route_volume_events {
                part.instruments
                    .get(*route)
                    .ok_or_else(|| bad("route de volume MusicXML invalide"))?;
                let tick = to_tick_at(measure_index, *quarter)?;
                let channel = route_channel_at(
                    &route_channel_timelines[part_index],
                    *route,
                    tick,
                    order.saturating_add(2),
                )?;
                channels_with_volume.insert(channel);
                let order =
                    order
                        .saturating_add(2)
                        .saturating_add(if shared_channels.contains(&channel) {
                            part_index as u64 * 1_000_000_000_000
                        } else {
                            0
                        });
                volume_events_by_route
                    .entry((part_index, *route))
                    .or_default()
                    .push((tick, order, *value));
            }
            for (quarter, order, route, value) in &measure.route_pan_events {
                part.instruments
                    .get(*route)
                    .ok_or_else(|| bad("route de pan MusicXML invalide"))?;
                let tick = to_tick_at(measure_index, *quarter)?;
                let channel = route_channel_at(
                    &route_channel_timelines[part_index],
                    *route,
                    tick,
                    order.saturating_add(2),
                )?;
                let conflicts = shared_channels.contains(&channel);
                let order = order.saturating_add(2).saturating_add(if conflicts {
                    part_index as u64 * 1_000_000_000_000
                } else {
                    0
                });
                pan_events_by_route
                    .entry((part_index, *route))
                    .or_default()
                    .push((tick, order, *value));
            }
            for event in &measure.route_patch_events {
                part.instruments
                    .get(event.change.route)
                    .ok_or_else(|| bad("route de programme MusicXML invalide"))?;
                let tick = to_tick_at(measure_index, event.quarter)?;
                let channel = route_channel_at(
                    &route_channel_timelines[part_index],
                    event.change.route,
                    tick,
                    event.order.saturating_add(2),
                )?;
                let order = event.order.saturating_add(2).saturating_add(
                    if shared_channels.contains(&channel) {
                        part_index as u64 * 1_000_000_000_000
                    } else {
                        0
                    },
                );
                patch_events_by_route
                    .entry((part_index, event.change.route))
                    .or_default()
                    .push(LocatedRoutePatchChange {
                        tick,
                        order,
                        bank: event.change.bank,
                        program: event.change.program,
                    });
            }
            for (quarter, order, controller, value, only_routes_without_pan) in
                &measure.global_route_controls
            {
                let tick = to_tick_at(measure_index, *quarter)?;
                for channel in route_channels_at(
                    &route_channel_timelines[part_index],
                    tick,
                    order.saturating_add(2),
                    *only_routes_without_pan,
                ) {
                    if *controller == 10 {
                        let conflicts = shared_channels.contains(&channel);
                        let event_order = order.saturating_add(2).saturating_add(if conflicts {
                            part_index as u64 * 1_000_000_000_000
                        } else {
                            0
                        });
                        pan_events_by_channel.entry(channel).or_default().push((
                            tick,
                            event_order,
                            *value,
                        ));
                    }
                }
            }
            for (quarter, order, bytes) in &measure.events {
                if bytes.len() != 3 || bytes[0] & 0xf0 != 0xb0 || bytes[1] != 10 {
                    continue;
                }
                let channel = bytes[0] & 0x0f;
                let conflicts = shared_channels.contains(&channel);
                let order = order.saturating_add(2).saturating_add(if conflicts {
                    part_index as u64 * 1_000_000_000_000
                } else {
                    0
                });
                pan_events_by_channel.entry(channel).or_default().push((
                    to_tick_at(measure_index, *quarter)?,
                    order,
                    bytes[2],
                ));
            }
        }
    }

    let mut tracks = Vec::with_capacity(parts.len() + 1);
    let mut final_budget = TrackBudget::default();
    final_budget.track(&conductor)?;
    let mut emission_budget = TrackBudget::default();
    for event in &conductor {
        emission_budget.event(event, 1)?;
    }
    tracks.push(track_chunk(conductor)?);
    let mut part_tracks = Vec::with_capacity(parts.len());
    let mut shared_events = Vec::new();
    let mut staff_tracks = Vec::new();
    let mut note_program = HashMap::<(u64, u64), u8>::new();
    for (part_index, part) in parts.into_iter().enumerate() {
        let mut events = Vec::new();
        emission_budget.push(&mut events, (0, 0, meta(0x03, part.name.as_bytes())))?;
        let mut note_staff = HashMap::<u64, u32>::new();
        let mut note_voice = HashMap::<u64, u32>::new();
        let voice_names = part
            .measures
            .iter()
            .flat_map(|measure| measure.notes.iter().map(|note| note.voice.clone()))
            .collect::<std::collections::BTreeSet<_>>();
        let voice_ids = voice_names
            .into_iter()
            .enumerate()
            .map(|(index, voice)| (voice, index as u32 + 1))
            .collect::<HashMap<_, _>>();
        let mut initialized = std::collections::HashSet::new();
        for instrument in &part.instruments {
            if shared_channels.contains(&instrument.channel) {
                continue;
            }
            if initialized.insert(instrument.channel) {
                let mut order = 1;
                if let Some(bank) = instrument.bank {
                    emission_budget.push(
                        &mut events,
                        (
                            0,
                            order,
                            vec![0xb0 | instrument.channel, 0, (bank >> 7) as u8],
                        ),
                    )?;
                    order += 1;
                    emission_budget.push(
                        &mut events,
                        (
                            0,
                            order,
                            vec![0xb0 | instrument.channel, 32, (bank & 0x7f) as u8],
                        ),
                    )?;
                    order += 1;
                }
                if let Some(volume) = instrument.volume {
                    emission_budget.push(
                        &mut events,
                        (0, order, vec![0xb0 | instrument.channel, 7, volume]),
                    )?;
                    order += 1;
                }
                emission_budget.push(
                    &mut events,
                    (
                        0,
                        order,
                        vec![0xc0 | instrument.channel, instrument.program],
                    ),
                )?;
            }
        }
        for (measure_index, measure) in part.measures.into_iter().enumerate() {
            for key_event in measure.notation_key_events {
                let tick = to_tick_at(measure_index, key_event.quarter)?;
                let part_id = u32::try_from(part_index)
                    .map_err(|_| bad("index de partie MusicXML hors limites"))?;
                emission_budget.push(
                    &mut events,
                    (
                        tick,
                        key_event.order.saturating_mul(4),
                        meta(
                            0x7f,
                            &crate::midi::notation_key_meta_payload(
                                part_id,
                                key_event.staff,
                                key_event.signature,
                                key_event.shape.as_ref(),
                                key_event.cancel_fifths,
                                key_event.cancel_location,
                            ),
                        ),
                    ),
                )?;
            }
            for (quarter, order, bytes) in measure.events {
                let tick = to_tick_at(measure_index, quarter)?;
                let channel = bytes
                    .first()
                    .copied()
                    .filter(|status| status & 0xf0 == 0xb0)
                    .map(|status| status & 0x0f);
                let conflicts = channel.is_some_and(|channel| shared_channels.contains(&channel));
                let event_order = order.saturating_add(2);
                if conflicts {
                    emission_budget.push(
                        &mut shared_events,
                        (
                            tick,
                            event_order.saturating_add(part_index as u64 * 1_000_000_000_000),
                            bytes,
                        ),
                    )?;
                } else {
                    emission_budget.push(&mut events, (tick, event_order, bytes))?;
                }
            }
            for event in &measure.route_patch_events {
                part.instruments
                    .get(event.change.route)
                    .ok_or_else(|| bad("route de programme MusicXML invalide"))?;
                let tick = to_tick_at(measure_index, event.quarter)?;
                let channel = route_channel_at(
                    &route_channel_timelines[part_index],
                    event.change.route,
                    tick,
                    event.order.saturating_add(2),
                )?;
                let conflicts = shared_channels.contains(&channel);
                let event_order = event.order.saturating_add(2).saturating_add(if conflicts {
                    part_index as u64 * 1_000_000_000_000
                } else {
                    0
                });
                let target = if conflicts {
                    &mut shared_events
                } else {
                    &mut events
                };
                let mut patch_order = event_order;
                if let Some(bank) = event.change.bank {
                    emission_budget.push(
                        target,
                        (
                            tick,
                            patch_order,
                            vec![0xb0 | channel, 0, (bank >> 7) as u8],
                        ),
                    )?;
                    patch_order += 1;
                    emission_budget.push(
                        target,
                        (
                            tick,
                            patch_order,
                            vec![0xb0 | channel, 32, (bank & 0x7f) as u8],
                        ),
                    )?;
                    patch_order += 1;
                }
                if let Some(program) = event.change.program {
                    emission_budget
                        .push(target, (tick, patch_order, vec![0xc0 | channel, program]))?;
                }
            }
            for (quarter, order, route, value) in &measure.route_volume_events {
                let tick = to_tick_at(measure_index, *quarter)?;
                let channel = route_channel_at(
                    &route_channel_timelines[part_index],
                    *route,
                    tick,
                    order.saturating_add(2),
                )?;
                let conflicts = shared_channels.contains(&channel);
                let event_order = order.saturating_add(2).saturating_add(if conflicts {
                    part_index as u64 * 1_000_000_000_000
                } else {
                    0
                });
                let target = if conflicts {
                    &mut shared_events
                } else {
                    &mut events
                };
                emission_budget
                    .push(target, (tick, event_order, vec![0xb0 | channel, 7, *value]))?;
            }
            for (quarter, order, route, value) in &measure.route_pan_events {
                let tick = to_tick_at(measure_index, *quarter)?;
                let channel = route_channel_at(
                    &route_channel_timelines[part_index],
                    *route,
                    tick,
                    order.saturating_add(2),
                )?;
                let conflicts = shared_channels.contains(&channel);
                let event_order = order.saturating_add(2).saturating_add(if conflicts {
                    part_index as u64 * 1_000_000_000_000
                } else {
                    0
                });
                let target = if conflicts {
                    &mut shared_events
                } else {
                    &mut events
                };
                emission_budget.push(
                    target,
                    (tick, event_order, vec![0xb0 | channel, 10, *value]),
                )?;
            }
            for (quarter, order, controller, value, only_routes_without_pan) in
                &measure.global_route_controls
            {
                let tick = to_tick_at(measure_index, *quarter)?;
                for channel in route_channels_at(
                    &route_channel_timelines[part_index],
                    tick,
                    order.saturating_add(2),
                    *only_routes_without_pan,
                ) {
                    let conflicts = shared_channels.contains(&channel);
                    let event_order = order.saturating_add(2).saturating_add(if conflicts {
                        part_index as u64 * 1_000_000_000_000
                    } else {
                        0
                    });
                    let target = if conflicts {
                        &mut shared_events
                    } else {
                        &mut events
                    };
                    emission_budget.push(
                        target,
                        (tick, event_order, vec![0xb0 | channel, *controller, *value]),
                    )?;
                }
            }
            for note in measure.notes {
                let instrument = part
                    .instruments
                    .get(note.instrument)
                    .ok_or_else(|| bad("route d'instrument de note invalide"))?;
                let start = to_tick(note.start)?;
                let end = to_tick(note.end)?.max(start.saturating_add(1));
                let source_note_order = note.source_order.saturating_mul(16).saturating_add(10);
                let velocity = note.velocity.unwrap_or_else(|| {
                    velocity_at(
                        &velocity_events_by_part[part_index],
                        start,
                        source_note_order,
                    )
                });
                let channel = route_channel_at(
                    &route_channel_timelines[part_index],
                    note.instrument,
                    start,
                    source_note_order,
                )?;
                let conflicts = shared_channels.contains(&channel);
                let note_order = source_note_order
                    + if conflicts {
                        part_index as u64 * 1_000_000_000_000
                    } else {
                        0
                    };
                let route_pan = pan_events_by_route
                    .get(&(part_index, note.instrument))
                    .and_then(|events| {
                        events
                            .iter()
                            .filter(|(tick, order, _)| {
                                *tick < start || (*tick == start && *order < note_order)
                            })
                            .max_by_key(|(tick, order, _)| (*tick, *order))
                            .map(|(_, _, value)| *value)
                    });
                let pan = instrument.pan.or_else(|| {
                    pan_events_by_channel
                        .get(&channel)?
                        .iter()
                        .filter(|(tick, order, _)| {
                            *tick < start || (*tick == start && *order < note_order)
                        })
                        .max_by_key(|(tick, order, _)| (*tick, *order))
                        .map(|(_, _, value)| *value)
                });
                let pan = route_pan.or(pan);
                let route_volume = volume_events_by_route
                    .get(&(part_index, note.instrument))
                    .and_then(|events| {
                        events
                            .iter()
                            .filter(|(tick, order, _)| {
                                *tick < start || (*tick == start && *order < note_order)
                            })
                            .max_by_key(|(tick, order, _)| (*tick, *order))
                            .map(|(_, _, value)| *value)
                    });
                let volume = route_volume.or(instrument.volume);
                if conflicts {
                    let mut order = note.source_order.saturating_mul(16).saturating_add(2);
                    let mut pending_bank = instrument.bank.unwrap_or(0);
                    let (mut active_bank, mut active_program) = (pending_bank, instrument.program);
                    if let Some(updates) = patch_events_by_route.get(&(part_index, note.instrument))
                    {
                        let mut updates = updates
                            .iter()
                            .filter(|change| {
                                change.tick < start
                                    || (change.tick == start && change.order < note_order)
                            })
                            .collect::<Vec<_>>();
                        updates.sort_by_key(|change| (change.tick, change.order));
                        for change in updates {
                            if let Some(bank) = change.bank {
                                pending_bank = bank;
                            }
                            if let Some(program) = change.program {
                                active_bank = pending_bank;
                                active_program = program;
                            }
                        }
                    }
                    emission_budget.push(
                        &mut shared_events,
                        (
                            start,
                            order + (part_index as u64 * 1_000_000_000_000),
                            vec![0xb0 | channel, 0, (active_bank >> 7) as u8],
                        ),
                    )?;
                    order += 1;
                    emission_budget.push(
                        &mut shared_events,
                        (
                            start,
                            order + (part_index as u64 * 1_000_000_000_000),
                            vec![0xb0 | channel, 32, (active_bank & 0x7f) as u8],
                        ),
                    )?;
                    order += 1;
                    emission_budget.push(
                        &mut shared_events,
                        (
                            start,
                            order + (part_index as u64 * 1_000_000_000_000),
                            vec![0xc0 | channel, active_program],
                        ),
                    )?;
                    order += 1;
                    if pending_bank != active_bank {
                        emission_budget.push(
                            &mut shared_events,
                            (
                                start,
                                order + (part_index as u64 * 1_000_000_000_000),
                                vec![0xb0 | channel, 0, (pending_bank >> 7) as u8],
                            ),
                        )?;
                        order += 1;
                        emission_budget.push(
                            &mut shared_events,
                            (
                                start,
                                order + (part_index as u64 * 1_000_000_000_000),
                                vec![0xb0 | channel, 32, (pending_bank & 0x7f) as u8],
                            ),
                        )?;
                        order += 1;
                    }
                    if let Some(volume) =
                        volume.or_else(|| channels_with_volume.contains(&channel).then_some(100))
                    {
                        emission_budget.push(
                            &mut shared_events,
                            (
                                start,
                                order + (part_index as u64 * 1_000_000_000_000),
                                vec![0xb0 | channel, 7, volume],
                            ),
                        )?;
                        order += 1;
                    }
                    if let Some(pan) = pan {
                        emission_budget.push(
                            &mut shared_events,
                            (
                                start,
                                order + (part_index as u64 * 1_000_000_000_000),
                                vec![0xb0 | channel, 10, pan],
                            ),
                        )?;
                    }
                } else if (instrument.pan.is_some() || route_pan.is_some())
                    && let Some(pan) = pan
                {
                    emission_budget.push(
                        &mut events,
                        (
                            start,
                            note.source_order.saturating_mul(16).saturating_add(9),
                            vec![0xb0 | channel, 10, pan],
                        ),
                    )?;
                }
                let (note_start, note_end) = if conflicts {
                    (
                        &mut shared_events,
                        note.source_order.saturating_mul(16)
                            + (part_index as u64 * 1_000_000_000_000),
                    )
                } else {
                    (&mut events, note.source_order.saturating_mul(16))
                };
                let lane_voice = *voice_ids
                    .get(&note.voice)
                    .ok_or_else(|| bad("voix de notation MusicXML absente"))?;
                let lane = crate::midi::NotationLane {
                    part_id: u32::try_from(part_index)
                        .map_err(|_| bad("index de partie MusicXML hors limites"))?,
                    voice_id: lane_voice,
                    staff: note.staff,
                    staff_count: part.staff_count,
                    clef: note.clef,
                    key_signature: note.key_signature,
                    pitch_spelling: note.pitch_spelling.clone(),
                };
                if !conflicts {
                    for offset in 9..=11 {
                        note_staff.insert(note_end + offset, note.staff);
                        note_voice.insert(note_end + offset, lane_voice);
                    }
                }
                emission_budget.push(
                    note_start,
                    (
                        start,
                        note_end + 9,
                        meta(0x7f, &crate::midi::notation_lane_meta_payload(&lane)),
                    ),
                )?;
                emission_budget.push(
                    note_start,
                    (
                        start,
                        note_end + 10,
                        vec![0x90 | channel, note.pitch, velocity],
                    ),
                )?;
                note_program.insert((start, note_end + 10), instrument.program);
                emission_budget.push(
                    note_start,
                    (end, note_end + 11, vec![0x80 | channel, note.pitch, 0]),
                )?;
            }
        }
        let mut split = split_part_by_key(
            events,
            &note_staff,
            part.name.as_bytes(),
            &mut TrackBudget::default(),
        )?;
        if split_voices {
            let mut budget = TrackBudget::default();
            let mut by_voice = Vec::new();
            for track in split {
                by_voice.extend(split_part_by_key(
                    track,
                    &note_voice,
                    part.name.as_bytes(),
                    &mut budget,
                )?);
            }
            split = by_voice;
        }
        let split = distribute_channel_commands(split, distribute_track_channels)?;
        let split = split_tracks_by_channel(split)?;
        let mut split = split_tracks_by_program(split_tracks_by_channel(split)?, &note_program)?;
        for track in &split {
            final_budget.track(track)?;
        }
        if split.len() == 1 {
            part_tracks.extend(split);
        } else {
            staff_tracks.append(&mut split);
        }
    }
    if !shared_events.is_empty() {
        for events in
            split_tracks_by_program(split_tracks_by_channel(vec![shared_events])?, &note_program)?
        {
            final_budget.track(&events)?;
            tracks.push(track_chunk(events)?);
        }
    }
    for events in part_tracks.into_iter().chain(staff_tracks) {
        tracks.push(track_chunk(events)?);
    }
    if tracks.len() > MAX_TRACKS
        || tracks
            .iter()
            .fold(14usize, |sum, track| sum.saturating_add(track.len()))
            > MAX_SMF_BYTES
    {
        return Err(limit("taille du fichier MIDI converti"));
    }
    let mut smf = b"MThd".to_vec();
    smf.extend_from_slice(&6u32.to_be_bytes());
    smf.extend_from_slice(&1u16.to_be_bytes());
    smf.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
    smf.extend_from_slice(&PPQ.to_be_bytes());
    for track in tracks {
        smf.extend(track);
    }
    Ok(smf)
}

#[cfg(test)]
mod tests;
