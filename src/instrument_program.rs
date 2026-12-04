// SPDX-License-Identifier: AGPL-3.0-only
//! General MIDI instrument overrides. An override belongs to one
//! track/channel. Source channels shared by multiple tracks receive a spare
//! score channel instead of changing the timbre of the other instruments.
//! No allocation crosses the reserved 0..15 score channel group.
use crate::midi::{Command, Note, Song, TimedCommand};
use crate::parts::Part;
use std::collections::{BTreeMap, BTreeSet};

pub const FAMILY_LABELS: [&str; 16] = [
    "Pianos",
    "Percussions chromatiques",
    "Orgues",
    "Guitares",
    "Basses",
    "Cordes",
    "Ensembles",
    "Cuivres",
    "Anches",
    "Flûtes",
    "Synthétiseurs solo",
    "Synthétiseurs poly",
    "Synthés d'effets",
    "Instruments ethniques",
    "Percussions",
    "Effets sonores",
];
pub const PROGRAM_LABELS: [&str; 128] = [
    "Piano à queue",
    "Piano brillant",
    "Piano électrique à queue",
    "Piano bastringue",
    "Piano électrique 1",
    "Piano électrique 2",
    "Clavecin",
    "Clavinet",
    "Célesta",
    "Glockenspiel",
    "Boîte à musique",
    "Vibraphone",
    "Marimba",
    "Xylophone",
    "Cloches tubulaires",
    "Dulcimer",
    "Orgue à roues phoniques",
    "Orgue percussif",
    "Orgue rock",
    "Orgue d'église",
    "Orgue à anches",
    "Accordéon",
    "Harmonica",
    "Accordéon tango",
    "Guitare nylon",
    "Guitare acier",
    "Guitare jazz",
    "Guitare claire",
    "Guitare étouffée",
    "Guitare saturée",
    "Guitare distordue",
    "Harmoniques guitare",
    "Basse acoustique",
    "Basse électrique doigt",
    "Basse électrique médiator",
    "Basse fretless",
    "Basse slap 1",
    "Basse slap 2",
    "Basse synthé 1",
    "Basse synthé 2",
    "Violon",
    "Alto",
    "Violoncelle",
    "Contrebasse",
    "Cordes trémolo",
    "Cordes pizzicato",
    "Harpe orchestrale",
    "Timbales",
    "Ensemble de cordes 1",
    "Ensemble de cordes 2",
    "Cordes synthé 1",
    "Cordes synthé 2",
    "Chœur Aahs",
    "Voix Oohs",
    "Voix synthé",
    "Coup d'orchestre",
    "Trompette",
    "Trombone",
    "Tuba",
    "Trompette sourdine",
    "Cor français",
    "Section de cuivres",
    "Cuivres synthé 1",
    "Cuivres synthé 2",
    "Saxophone soprano",
    "Saxophone alto",
    "Saxophone ténor",
    "Saxophone baryton",
    "Hautbois",
    "Cor anglais",
    "Basson",
    "Clarinette",
    "Piccolo",
    "Flûte traversière",
    "Flûte à bec",
    "Flûte de pan",
    "Bouteille",
    "Shakuhachi",
    "Sifflet",
    "Ocarina",
    "Onde carrée",
    "Onde dent de scie",
    "Calliope",
    "Chiff",
    "Charang",
    "Voix solo synthé",
    "Quintes",
    "Basse + solo",
    "Fantaisie",
    "Chaude",
    "Polysynth",
    "Chœur synthé",
    "Archet synthé",
    "Métallique",
    "Halo",
    "Balayage",
    "Pluie",
    "Bande-son",
    "Cristal",
    "Atmosphère",
    "Luminosité",
    "Gobelins",
    "Échos",
    "Science-fiction",
    "Sitar",
    "Banjo",
    "Shamisen",
    "Koto",
    "Kalimba",
    "Cornemuse",
    "Violon folklorique",
    "Shanai",
    "Clochettes",
    "Agogo",
    "Steel drums",
    "Woodblock",
    "Taiko",
    "Tom mélodique",
    "Batterie synthé",
    "Cymbale inversée",
    "Bruit de frette",
    "Souffle",
    "Bord de mer",
    "Oiseaux",
    "Téléphone",
    "Hélicoptère",
    "Applaudissements",
    "Coup de feu",
];
const ORIGINAL_ICON_CELLS: [u8; 129] = [
    0, 0, 0, 0, 1, 1, 0, 0, 0, 2, 1, 2, 2, 2, 2, 1, 3, 3, 3, 3, 3, 5, 4, 5, 6, 6, 7, 7, 7, 7, 7, 7,
    6, 7, 7, 6, 6, 6, 7, 7, 8, 8, 8, 8, 8, 8, 1, 9, 10, 10, 10, 10, 11, 12, 11, 10, 13, 14, 15, 13,
    15, 13, 13, 13, 16, 16, 16, 16, 17, 17, 17, 17, 18, 18, 18, 1, 1, 1, 1, 1, 19, 19, 19, 19, 19,
    19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 1, 1, 1, 1, 1, 1,
    8, 1, 1, 1, 20, 20, 20, 20, 20, 20, 6, 1, 1, 1, 1, 1, 1, 1, 20,
];
pub(crate) fn icon_cell(program: u8, percussion: bool) -> u8 {
    let index = if percussion {
        128
    } else {
        usize::from(program)
    };
    ORIGINAL_ICON_CELLS.get(index).copied().unwrap_or(1)
}
#[derive(Clone, Copy)]
struct IndexedProgram {
    at: f64,
    source_order: Option<u64>,
    sequence: usize,
    program: u8,
}

/// Resolve the effective channel program at each part's first attack.
/// ProgramChange is channel-scoped, so this must consider commands from every
/// track. Build the note index and per-channel command timelines once because
/// Assignments uses the result for every displayed part when a song loads.
pub fn programs_for_parts(
    song: &Song,
    parts: impl IntoIterator<Item = Part>,
) -> BTreeMap<Part, u8> {
    let requested = parts.into_iter().collect::<BTreeSet<_>>();
    let mut first_attacks = BTreeMap::<Part, (f64, Option<(u64, Option<u64>)>)>::new();
    for note in &song.notes {
        let part = Part::of(note);
        if !requested.contains(&part) {
            continue;
        }
        let candidate = (note.start, note.source_order);
        let earlier = |left: &(f64, Option<(u64, Option<u64>)>),
                       right: &(f64, Option<(u64, Option<u64>)>)| {
            left.0
                .total_cmp(&right.0)
                .then_with(|| match (left.1, right.1) {
                    (Some((a, _)), Some((b, _))) => a.cmp(&b),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                })
        };
        first_attacks
            .entry(part)
            .and_modify(|current| {
                if earlier(&candidate, current).is_lt() {
                    *current = candidate;
                }
            })
            .or_insert(candidate);
    }

    let mut by_channel = BTreeMap::<u8, Vec<IndexedProgram>>::new();
    for (sequence, event) in song.commands.iter().enumerate() {
        if let Command::Program { channel, program } = event.command {
            by_channel.entry(channel).or_default().push(IndexedProgram {
                at: event.at,
                source_order: event.source_order,
                sequence,
                program,
            });
        }
    }
    for events in by_channel.values_mut() {
        events.sort_by(|a, b| {
            a.at.total_cmp(&b.at)
                .then_with(|| a.source_order.cmp(&b.source_order))
                .then_with(|| a.sequence.cmp(&b.sequence))
        });
    }

    requested
        .into_iter()
        .map(|part| {
            let program = first_attacks
                .get(&part)
                .and_then(|&(start, note_order)| {
                    by_channel
                        .get(&part.channel)
                        .map(|events| (start, note_order, events))
                })
                .and_then(|(start, note_order, events)| {
                    let preceding = events.partition_point(|event| {
                        event.at < start
                            || (event.at == start
                                && !matches!(
                                    (event.source_order, note_order),
                                    (Some(command_order), Some((note_order, _)))
                                        if command_order >= note_order
                                ))
                    });
                    events
                        .get(preceding.checked_sub(1)?)
                        .map(|event| event.program)
                })
                .unwrap_or(0);
            (part, program)
        })
        .collect()
}

pub fn program_for_part(song: &Song, part: Part) -> u8 {
    programs_for_parts(song, [part])
        .get(&part)
        .copied()
        .unwrap_or(0)
}
pub(crate) fn channel_of(c: &Command) -> Option<u8> {
    match *c {
        Command::Program { channel, .. }
        | Command::Controller { channel, .. }
        | Command::PitchBend { channel, .. }
        | Command::KeyPressure { channel, .. }
        | Command::ChannelPressure { channel, .. } => Some(channel),
        Command::SystemExclusive { .. } => None,
    }
}
pub(crate) fn remap(c: &Command, new: u8) -> Command {
    match *c {
        Command::Program { program, .. } => Command::Program {
            channel: new,
            program,
        },
        Command::Controller {
            controller, value, ..
        } => Command::Controller {
            channel: new,
            controller,
            value,
        },
        Command::PitchBend { value, .. } => Command::PitchBend {
            channel: new,
            value,
        },
        Command::KeyPressure { key, value, .. } => Command::KeyPressure {
            channel: new,
            key,
            value,
        },
        Command::ChannelPressure { value, .. } => Command::ChannelPressure {
            channel: new,
            value,
        },
        Command::SystemExclusive { .. } => c.clone(),
    }
}
pub fn routes(song: &Song, overrides: &BTreeMap<Part, u8>) -> Result<BTreeMap<Part, u8>, String> {
    let mut used = BTreeSet::<u8>::new();
    let mut origins = BTreeMap::<u8, BTreeSet<Part>>::new();
    for Note { track, channel, .. } in &song.notes {
        used.insert(*channel);
        origins.entry(*channel).or_default().insert(Part {
            track: *track,
            channel: *channel,
        });
    }
    for cmd in &song.commands {
        if let Some(channel) = channel_of(&cmd.command) {
            used.insert(channel);
        }
    }
    let mut free = (0u8..16).filter(|c| *c != 9 && !used.contains(c));
    let mut result = BTreeMap::new();
    for (part, &program) in overrides {
        if program > 127
            || part.channel >= 16
            || part.channel == 9
            || !origins
                .get(&part.channel)
                .is_some_and(|set| set.contains(part))
        {
            return Err("Partie MIDI invalide pour l'instrument".into());
        }
        let shared = origins
            .get(&part.channel)
            .is_some_and(|parts| parts.len() > 1);
        let destination = if shared {
            free.next()
                .ok_or("Aucun canal MIDI libre pour isoler cet instrument")?
        } else {
            part.channel
        };
        result.insert(*part, destination);
    }
    Ok(result)
}
#[cfg(test)]
pub fn apply(song: &Song, overrides: &BTreeMap<Part, u8>) -> Result<Song, String> {
    let mut output = song.clone();
    apply_in_place(&mut output, overrides)?;
    Ok(output)
}
/// Transform a uniquely owned score without a second whole-song clone.
/// Routing is validated before any MIDI note or controller is changed.
#[cfg(test)]
pub fn apply_in_place(out: &mut Song, overrides: &BTreeMap<Part, u8>) -> Result<(), String> {
    apply_with_mask(out, overrides).map(|_| ())
}
/// Return the exact mask of the channels that actually received a user
/// program, from the same validated route table used for the transformation.
pub(crate) fn apply_with_mask(
    out: &mut Song,
    overrides: &BTreeMap<Part, u8>,
) -> Result<u16, String> {
    if overrides.is_empty() {
        return Ok(0);
    }
    let assignments = routes(out, overrides)?;
    let mask = assignments
        .values()
        .fold(0u16, |m, &channel| m | (1u16 << channel));
    let first_attacks = assignments
        .keys()
        .map(|part| {
            let first = out
                .notes
                .iter()
                .filter(|note| Part::of(note) == *part)
                .min_by(|left, right| {
                    left.start.total_cmp(&right.start).then_with(|| {
                        match (left.source_order, right.source_order) {
                            (Some((left, _)), Some((right, _))) => left.cmp(&right),
                            (Some(_), None) => std::cmp::Ordering::Less,
                            (None, Some(_)) => std::cmp::Ordering::Greater,
                            (None, None) => std::cmp::Ordering::Equal,
                        }
                    })
                })
                .map(|note| (note.start, note.source_order));
            (*part, first)
        })
        .collect::<BTreeMap<_, _>>();
    for note in &mut out.notes {
        if let Some(&channel) = assignments.get(&Part {
            track: note.track,
            channel: note.channel,
        }) {
            note.channel = channel;
        }
    }
    // Shared source channels must retain all their original program
    // changes for the other tracks, even when one selected track has been
    // moved to a spare score channel. Only a *unique* overridden channel
    // loses its original changes, otherwise it would overwrite the choice.
    let uniquely_overridden = assignments
        .iter()
        .filter(|(part, destination)| part.channel == **destination)
        .map(|(part, _)| part.channel)
        .collect::<BTreeSet<_>>();
    let mut additional = Vec::new();
    for (part, &target) in &assignments {
        let has_program_before_first_attack = first_attacks
            .get(part)
            .copied()
            .flatten()
            .is_some_and(|(start, note_order)| {
            out.commands.iter().any(|event| {
                if !matches!(event.command, Command::Program { channel, .. } if channel == part.channel)
                {
                    return false;
                }
                event.at < start
                    || (event.at == start
                        && match (event.source_order, note_order) {
                            (Some(command), Some((attack, _))) => command < attack,
                            (Some(_), None) | (None, Some(_)) | (None, None) => true,
                        })
            })
        });
        for cmd in &out.commands {
            if channel_of(&cmd.command) != Some(part.channel) {
                continue;
            }
            if target != part.channel {
                if !matches!(cmd.command, Command::Program { .. }) {
                    additional.push(TimedCommand {
                        // Preserve relative SMF controller order on a remapped channel.
                        source_order: cmd.source_order,
                        at: cmd.at,
                        track: part.track,
                        command: remap(&cmd.command, target),
                    });
                } else {
                    additional.push(TimedCommand {
                        source_order: cmd.source_order,
                        at: cmd.at,
                        track: part.track,
                        command: Command::Program {
                            channel: target,
                            program: overrides[part],
                        },
                    });
                }
            } else if matches!(cmd.command, Command::Program { .. }) {
                // Keep the selected program fixed while replaying source patch
                // changes. This also activates Bank Select values received
                // immediately before each source ProgramChange.
                additional.push(TimedCommand {
                    source_order: cmd.source_order,
                    at: cmd.at,
                    track: cmd.track,
                    command: Command::Program {
                        channel: target,
                        program: overrides[part],
                    },
                });
            }
        }
        if !has_program_before_first_attack {
            let (at, source_order) = first_attacks
                .get(part)
                .copied()
                .flatten()
                .map(|(start, note_order)| {
                    let last_preceding_order = out
                        .commands
                        .iter()
                        .filter(|event| {
                            event.at == start && channel_of(&event.command) == Some(part.channel)
                        })
                        .filter_map(|event| match (event.source_order, note_order) {
                            (Some(command), Some((attack, _))) if command < attack => Some(command),
                            (Some(command), None) => Some(command),
                            _ => None,
                        })
                        .max();
                    (start, last_preceding_order)
                })
                .unwrap_or((0., None));
            additional.push(TimedCommand {
                // Activate any bank selected at the first-attack tick before
                // the note, while keeping the synthetic ProgramChange after
                // those same-tick source commands.
                source_order,
                at,
                track: part.track,
                command: Command::Program {
                    channel: target,
                    program: overrides[part],
                },
            });
        }
    }
    out.commands.retain(|event| {
        !matches!(event.command, Command::Program { channel, .. }
            if uniquely_overridden.contains(&channel))
    });
    out.commands.extend(additional);
    out.commands.sort_by(|a, b| a.at.total_cmp(&b.at));
    Ok(mask)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Song {
        Song {
            name: "test".into(),
            metadata: Vec::new(),
            duration: 2.,
            tracks: 2,
            ppq: 480,
            notes: vec![
                Note {
                    source_order: None,
                    track: 0,
                    channel: 0,
                    pitch: 60,
                    velocity: 100,
                    start: 0.,
                    end: 1.,
                },
                Note {
                    source_order: None,
                    track: 1,
                    channel: 0,
                    pitch: 70,
                    velocity: 100,
                    start: 0.,
                    end: 1.,
                },
            ],
            commands: vec![
                TimedCommand {
                    source_order: None,
                    at: 0.,
                    track: 0,
                    command: Command::Program {
                        channel: 0,
                        program: 1,
                    },
                },
                TimedCommand {
                    source_order: None,
                    at: 0.5,
                    track: 0,
                    command: Command::Program {
                        channel: 0,
                        program: 4,
                    },
                },
                TimedCommand {
                    source_order: None,
                    at: 0.1,
                    track: 0,
                    command: Command::Controller {
                        channel: 0,
                        controller: 7,
                        value: 92,
                    },
                },
            ],
        }
    }
    #[test]
    fn remapped_track_does_not_change_shared_channel_instrument() {
        let song = song();
        let selected = Part {
            track: 1,
            channel: 0,
        };
        let output = apply(&song, &BTreeMap::from([(selected, 40)])).unwrap();
        assert_eq!(output.notes[0].channel, 0);
        assert_ne!(output.notes[1].channel, 0);
        let new = output.notes[1].channel;
        assert!(new < 16 && new != 9);
        assert!(output.commands.iter().any(|c| c.at == 0.
            && c.command
                == Command::Program {
                    channel: new,
                    program: 40
                }));
        assert!(output.commands.iter().any(|c| c.command
            == Command::Controller {
                channel: new,
                controller: 7,
                value: 92
            }));
        assert!(output.commands.iter().any(|c| c.command
            == Command::Program {
                channel: 0,
                program: 4
            }));
        assert_eq!(
            song.notes[1].channel, 0,
            "Original training notes must remain immutable"
        );
    }
    #[test]
    fn shared_channel_keeps_original_programs_when_their_source_track_is_remapped() {
        let song = song();
        let routed = apply(
            &song,
            &BTreeMap::from([(
                Part {
                    track: 0,
                    channel: 0,
                },
                40,
            )]),
        )
        .unwrap();
        assert_ne!(routed.notes[0].channel, 0);
        assert_eq!(routed.notes[1].channel, 0);
        assert!(routed.commands.iter().any(|e| e.command
            == Command::Program {
                channel: 0,
                program: 4
            }));
        assert!(routed.commands.iter().any(|e| e.command
            == Command::Program {
                channel: routed.notes[0].channel,
                program: 40
            }));
    }

    #[test]
    fn every_overridden_part_on_a_shared_channel_gets_its_own_free_channel() {
        let mut source = song();
        source.commands.push(TimedCommand {
            source_order: Some(7),
            at: 0.25,
            track: 1,
            command: Command::Controller {
                channel: 0,
                controller: 64,
                value: 127,
            },
        });
        source.commands.extend([
            TimedCommand {
                source_order: Some(5),
                at: 0.1,
                track: 0,
                command: Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 3,
                },
            },
            TimedCommand {
                source_order: Some(6),
                at: 0.1,
                track: 1,
                command: Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 8,
                },
            },
        ]);
        let parts = BTreeMap::from([
            (
                Part {
                    track: 0,
                    channel: 0,
                },
                41,
            ),
            (
                Part {
                    track: 1,
                    channel: 0,
                },
                72,
            ),
        ]);
        let routed = apply(&source, &parts).unwrap();
        let channels = routed
            .notes
            .iter()
            .map(|note| note.channel)
            .collect::<BTreeSet<_>>();
        assert_eq!(channels.len(), 2);
        assert!(!channels.contains(&0) && !channels.contains(&9));
        for (part, program) in parts {
            let channel = routed
                .notes
                .iter()
                .find(|note| note.track == part.track)
                .unwrap()
                .channel;
            assert!(routed.commands.iter().any(|event| {
                event.track == part.track
                    && event.at == 0.
                    && event.command == Command::Program { channel, program }
            }));
            assert!(routed.commands.iter().any(|event| {
                event.source_order == Some(7)
                    && event.command
                        == Command::Controller {
                            channel,
                            controller: 64,
                            value: 127,
                        }
            }));
            for (source_order, controller, value) in [(5, 0, 3), (6, 32, 8)] {
                assert!(routed.commands.iter().any(|event| {
                    event.source_order == Some(source_order)
                        && event.at == 0.1
                        && event.command
                            == Command::Controller {
                                channel,
                                controller,
                                value,
                            }
                }));
            }
        }
        assert!(routed.commands.iter().any(|event| {
            event.command
                == Command::Program {
                    channel: 0,
                    program: 4,
                }
        }));
    }

    #[test]
    fn insufficient_channels_for_multiple_overrides_leave_song_unchanged() {
        let mut source = song();
        for channel in (1u8..16).filter(|channel| *channel != 9) {
            source.notes.push(Note {
                source_order: None,
                track: u16::from(channel) + 2,
                channel,
                pitch: 55,
                velocity: 100,
                start: 0.,
                end: 1.,
            });
        }
        let before = source.clone();
        let parts = BTreeMap::from([
            (
                Part {
                    track: 0,
                    channel: 0,
                },
                41,
            ),
            (
                Part {
                    track: 1,
                    channel: 0,
                },
                72,
            ),
        ]);
        assert!(apply_in_place(&mut source, &parts).is_err());
        assert_eq!(source.notes, before.notes);
        assert_eq!(source.commands, before.commands);
    }

    #[test]
    fn shared_channel_remap_copies_both_bank_selects_with_source_order() {
        let mut source = song();
        source.commands = vec![
            TimedCommand {
                source_order: Some(3),
                at: 0.1,
                track: 0,
                command: Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 2,
                },
            },
            TimedCommand {
                source_order: Some(4),
                at: 0.1,
                track: 1,
                command: Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 7,
                },
            },
        ];
        let routed = apply(
            &source,
            &BTreeMap::from([(
                Part {
                    track: 1,
                    channel: 0,
                },
                40,
            )]),
        )
        .unwrap();
        let target = routed.notes.iter().find(|n| n.track == 1).unwrap().channel;
        for (order, controller, value) in [(3, 0, 2), (4, 32, 7)] {
            assert!(routed.commands.iter().any(|event| {
                event.source_order == Some(order)
                    && event.at == 0.1
                    && event.command
                        == Command::Controller {
                            channel: target,
                            controller,
                            value,
                        }
            }));
            assert!(routed.commands.iter().any(|event| {
                event.source_order == Some(order)
                    && event.command
                        == Command::Controller {
                            channel: 0,
                            controller,
                            value,
                        }
            }));
        }
    }

    #[test]
    fn parsed_smf_cc7_from_command_track_is_routed_to_a_remapped_part() {
        fn track(events: &[u8]) -> Vec<u8> {
            let mut bytes = b"MTrk".to_vec();
            bytes.extend_from_slice(&(events.len() as u32).to_be_bytes());
            bytes.extend_from_slice(events);
            bytes
        }
        let tracks = [
            track(&[
                0, 0xc0, 10, 0, 0x90, 60, 90, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0,
            ]),
            track(&[
                0, 0xc0, 20, 0, 0x90, 67, 90, 0x83, 0x60, 0x80, 67, 0, 0, 0xff, 0x2f, 0,
            ]),
            track(&[0x81, 0x70, 0xb0, 7, 40, 0, 0xff, 0x2f, 0]),
        ];
        let mut smf = b"MThd\0\0\0\x06\0\x01\0\x03\x01\xe0".to_vec();
        smf.extend(tracks.into_iter().flatten());
        let parsed = crate::midi::parse(&smf, "shared-cc7.mid").unwrap();
        assert_eq!(parsed.notes.len(), 2);
        let original = parsed
            .commands
            .iter()
            .find(|event| {
                matches!(
                    event.command,
                    Command::Controller {
                        channel: 0,
                        controller: 7,
                        value: 40
                    }
                )
            })
            .unwrap()
            .clone();
        assert_eq!(original.track, 2);
        assert!((original.at - 0.25).abs() < 1e-6);
        let part = Part {
            track: 1,
            channel: 0,
        };
        let routed = apply(&parsed, &BTreeMap::from([(part, 40)])).unwrap();
        let target = routed
            .notes
            .iter()
            .find(|note| note.track == part.track)
            .unwrap()
            .channel;
        assert_ne!(target, 0);
        assert!(routed.commands.iter().any(|event| {
            event.track == 2
                && event.source_order == original.source_order
                && event.command == original.command
        }));
        assert!(routed.commands.iter().any(|event| {
            event.track == part.track
                && event.source_order == original.source_order
                && event.at == original.at
                && event.command
                    == Command::Controller {
                        channel: target,
                        controller: 7,
                        value: 40,
                    }
        }));
    }

    #[test]
    fn shared_channel_remap_copies_commands_from_a_command_only_track() {
        let mut source = song();
        source.commands = vec![
            TimedCommand {
                source_order: Some(20),
                at: 0.1,
                track: 2,
                command: Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 3,
                },
            },
            TimedCommand {
                source_order: Some(21),
                at: 0.1,
                track: 2,
                command: Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 7,
                },
            },
            TimedCommand {
                source_order: Some(22),
                at: 0.1,
                track: 2,
                command: Command::Program {
                    channel: 0,
                    program: 11,
                },
            },
            TimedCommand {
                source_order: Some(23),
                at: 0.15,
                track: 2,
                command: Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127,
                },
            },
            TimedCommand {
                source_order: Some(24),
                at: 0.2,
                track: 2,
                command: Command::PitchBend {
                    channel: 0,
                    value: 2048,
                },
            },
        ];
        let part = Part {
            track: 1,
            channel: 0,
        };
        let routed = apply(&source, &BTreeMap::from([(part, 40)])).unwrap();
        let target = routed
            .notes
            .iter()
            .find(|note| note.track == part.track)
            .unwrap()
            .channel;
        assert_ne!(target, part.channel);

        for (source_order, expected_original, expected_routed) in [
            (
                20,
                Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 3,
                },
                Command::Controller {
                    channel: target,
                    controller: 0,
                    value: 3,
                },
            ),
            (
                21,
                Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 7,
                },
                Command::Controller {
                    channel: target,
                    controller: 32,
                    value: 7,
                },
            ),
            (
                22,
                Command::Program {
                    channel: 0,
                    program: 11,
                },
                Command::Program {
                    channel: target,
                    program: 40,
                },
            ),
            (
                23,
                Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127,
                },
                Command::Controller {
                    channel: target,
                    controller: 64,
                    value: 127,
                },
            ),
            (
                24,
                Command::PitchBend {
                    channel: 0,
                    value: 2048,
                },
                Command::PitchBend {
                    channel: target,
                    value: 2048,
                },
            ),
        ] {
            assert!(routed.commands.iter().any(|event| {
                event.source_order == Some(source_order)
                    && event.track == 2
                    && event.command == expected_original
            }));
            assert!(routed.commands.iter().any(|event| {
                event.source_order == Some(source_order)
                    && event.track == part.track
                    && event.command == expected_routed
            }));
        }
    }
    #[test]
    fn shared_channel_remap_copies_both_aftertouch_messages() {
        let mut source = song();
        source.commands = vec![
            TimedCommand {
                source_order: Some(11),
                at: 0.2,
                track: 0,
                command: Command::KeyPressure {
                    channel: 0,
                    key: 70,
                    value: 85,
                },
            },
            TimedCommand {
                source_order: Some(12),
                at: 0.3,
                track: 1,
                command: Command::ChannelPressure {
                    channel: 0,
                    value: 91,
                },
            },
        ];
        let routed = apply(
            &source,
            &BTreeMap::from([(
                Part {
                    track: 1,
                    channel: 0,
                },
                40,
            )]),
        )
        .unwrap();
        let target = routed.notes.iter().find(|n| n.track == 1).unwrap().channel;
        for expected in [
            Command::KeyPressure {
                channel: target,
                key: 70,
                value: 85,
            },
            Command::ChannelPressure {
                channel: target,
                value: 91,
            },
        ] {
            assert!(
                routed
                    .commands
                    .iter()
                    .any(|event| { event.command == expected && event.source_order.is_some() })
            );
        }
    }
    #[test]
    fn in_place_routing_matches_cloned_reference_and_leaves_invalid_score_unchanged() {
        let baseline = song();
        for selections in [
            BTreeMap::new(),
            BTreeMap::from([(
                Part {
                    track: 0,
                    channel: 0,
                },
                41,
            )]),
            BTreeMap::from([(
                Part {
                    track: 1,
                    channel: 0,
                },
                74,
            )]),
            BTreeMap::from([
                (
                    Part {
                        track: 0,
                        channel: 0,
                    },
                    41,
                ),
                (
                    Part {
                        track: 1,
                        channel: 0,
                    },
                    74,
                ),
            ]),
        ] {
            let expected = apply(&baseline, &selections).unwrap();
            let mut owned = baseline.clone();
            apply_in_place(&mut owned, &selections).unwrap();
            assert_eq!(owned.notes, expected.notes);
            assert_eq!(owned.commands, expected.commands);
            assert_eq!(owned.duration, expected.duration);
        }
        let mut unchanged = baseline.clone();
        let invalid = BTreeMap::from([(
            Part {
                track: 404,
                channel: 0,
            },
            120,
        )]);
        assert!(apply_in_place(&mut unchanged, &invalid).is_err());
        assert_eq!(unchanged.notes, baseline.notes);
        assert_eq!(unchanged.commands, baseline.commands);
    }

    #[test]
    fn large_shared_channel_scores_match_in_place_routing() {
        let mut score = song();
        score.notes = (0..75_000u32)
            .map(|i| Note {
                source_order: None,
                track: (i % 6) as u16,
                channel: (i % 3) as u8,
                pitch: 48 + (i % 36) as u8,
                velocity: 96,
                start: f64::from(i) / 100.,
                end: f64::from(i) / 100. + 0.25,
            })
            .collect();
        score.tracks = 6;
        score.duration = 751.;
        let overrides = BTreeMap::from([
            (
                Part {
                    track: 1,
                    channel: 1,
                },
                41,
            ),
            (
                Part {
                    track: 4,
                    channel: 1,
                },
                72,
            ),
        ]);
        let expected = apply(&score, &overrides).unwrap();
        let mut actual = score.clone();
        apply_in_place(&mut actual, &overrides).unwrap();
        assert_eq!(actual.notes.len(), 75_000);
        assert_eq!(actual.notes, expected.notes);
        assert_eq!(actual.commands, expected.commands);
        assert_eq!(
            score.notes[1].channel, 1,
            "Reference score must stay unchanged"
        );
    }

    #[test]
    fn original_program_changes_do_not_override_selected_unique_channel() {
        let mut song = song();
        song.notes.retain(|n| n.track == 0);
        let changed = apply(
            &song,
            &BTreeMap::from([(
                Part {
                    track: 0,
                    channel: 0,
                },
                10,
            )]),
        )
        .unwrap();
        assert_eq!(changed.notes[0].channel, 0);
        assert_eq!(
            changed
                .commands
                .iter()
                .filter(|c| matches!(c.command, Command::Program { .. }))
                .count(),
            2
        );
        assert!(
            changed
                .commands
                .iter()
                .filter_map(|event| match event.command {
                    Command::Program { channel, program } => Some((channel, program)),
                    _ => None,
                })
                .all(|patch| patch == (0, 10))
        );
    }

    #[test]
    fn later_source_program_change_keeps_override_active_from_first_attack() {
        use crate::playback::{Action, Timeline};

        let mut source = song();
        source.notes.retain(|note| note.track == 0);
        source
            .commands
            .retain(|event| matches!(event.command, Command::Program { .. }) && event.at > 0.);
        let mut routed = source;
        apply_in_place(
            &mut routed,
            &BTreeMap::from([(
                Part {
                    track: 0,
                    channel: 0,
                },
                10,
            )]),
        )
        .unwrap();
        let mut timeline = Timeline::new(&routed);
        assert_eq!(
            timeline.advance(0.),
            vec![
                Action::Command(Command::Program {
                    channel: 0,
                    program: 10,
                }),
                Action::NoteOn {
                    channel: 0,
                    pitch: 60,
                    velocity: 100,
                },
            ]
        );
        assert_eq!(
            timeline.advance(0.5),
            vec![Action::Command(Command::Program {
                channel: 0,
                program: 10,
            })]
        );
    }

    #[test]
    fn part_program_comes_from_shared_channel_at_first_attack() {
        let mut score = song();
        score.notes[0].start = 0.0;
        score.notes[1].start = 0.25;
        score.commands = vec![
            TimedCommand {
                at: 0.,
                track: 0,
                source_order: Some(0),
                command: Command::Program {
                    channel: 0,
                    program: 41,
                },
            },
            TimedCommand {
                at: 0.6,
                track: 1,
                source_order: Some(4),
                command: Command::Program {
                    channel: 0,
                    program: 72,
                },
            },
        ];
        assert_eq!(
            program_for_part(
                &score,
                Part {
                    track: 1,
                    channel: 0
                }
            ),
            41,
            "Instrument picker must show the sound selected when the backing part first plays"
        );
        assert_eq!(
            program_for_part(
                &score,
                Part {
                    track: 0,
                    channel: 0
                }
            ),
            41
        );
    }

    #[test]
    fn program_for_part_honors_note_on_and_program_source_order_at_same_tick() {
        let mut score = song();
        score.notes.truncate(1);
        score.notes[0].start = 0.;
        score.notes[0].source_order = Some((2, Some(8)));
        score.commands = vec![
            TimedCommand {
                at: 0.,
                track: 1,
                source_order: Some(1),
                command: Command::Program {
                    channel: 0,
                    program: 12,
                },
            },
            TimedCommand {
                at: 0.,
                track: 0,
                source_order: Some(3),
                command: Command::Program {
                    channel: 0,
                    program: 80,
                },
            },
        ];
        assert_eq!(
            program_for_part(
                &score,
                Part {
                    track: 0,
                    channel: 0
                }
            ),
            12,
            "A program change after NoteOn at the same tick cannot retimbre the attack"
        );
        score.notes[0].source_order = Some((4, Some(8)));
        assert_eq!(
            program_for_part(
                &score,
                Part {
                    track: 0,
                    channel: 0
                }
            ),
            80,
            "A later NoteOn must use the new program"
        );
    }

    #[test]
    fn program_for_part_uses_last_pre_attack_change_not_last_song_change() {
        let mut score = song();
        score.notes.truncate(1);
        score.notes[0].start = 0.5;
        score.commands = vec![
            TimedCommand {
                at: 0.0,
                track: 0,
                source_order: None,
                command: Command::Program {
                    channel: 0,
                    program: 11,
                },
            },
            TimedCommand {
                at: 0.2,
                track: 1,
                source_order: None,
                command: Command::Program {
                    channel: 0,
                    program: 42,
                },
            },
            TimedCommand {
                at: 0.75,
                track: 0,
                source_order: None,
                command: Command::Program {
                    channel: 0,
                    program: 88,
                },
            },
        ];
        assert_eq!(
            program_for_part(
                &score,
                Part {
                    track: 0,
                    channel: 0
                }
            ),
            42
        );
    }
    #[test]
    fn exhausted_channels_reject_without_mutation() {
        let mut song = song();
        for ch in 1u8..16 {
            if ch != 9 {
                song.notes.push(Note {
                    source_order: None,
                    track: u16::from(ch) + 2,
                    channel: ch,
                    pitch: 55,
                    velocity: 100,
                    start: 0.,
                    end: 1.,
                });
            }
        }
        assert!(
            apply(
                &song,
                &BTreeMap::from([(
                    Part {
                        track: 1,
                        channel: 0
                    },
                    33
                )])
            )
            .is_err()
        );
        assert_eq!(song.notes[1].channel, 0);
    }
    #[test]
    fn percussion_channel_cannot_be_overridden_or_mutated() {
        // The bundled original UI has helpCannotChangePercussion and says
        // percussion can only remain percussion (language.xml lines 271-272).
        let mut percussion = song();
        for note in &mut percussion.notes {
            note.channel = 9;
        }
        for command in &mut percussion.commands {
            match &mut command.command {
                Command::Program { channel, .. }
                | Command::Controller { channel, .. }
                | Command::PitchBend { channel, .. }
                | Command::KeyPressure { channel, .. }
                | Command::ChannelPressure { channel, .. } => *channel = 9,
                Command::SystemExclusive { .. } => {}
            }
        }
        let before = percussion.clone();
        let override_part = Part {
            track: 0,
            channel: 9,
        };
        assert!(routes(&percussion, &BTreeMap::from([(override_part, 40)])).is_err());
        assert!(apply_in_place(&mut percussion, &BTreeMap::from([(override_part, 40)])).is_err());
        assert_eq!(percussion.notes, before.notes);
        assert_eq!(percussion.commands, before.commands);
    }
}
