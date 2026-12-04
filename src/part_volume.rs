// SPDX-License-Identifier: AGPL-3.0-only
//! Independent, non-destructive instrument gain using MIDI Channel Volume.
//! Preserve velocity, source program changes, expression, pan and timing.
//! When instruments share a channel, isolate different gains on spare
//! channels; never pretend that a shared CC7 can control two instruments.
use crate::midi::{Command, Song, TimedCommand};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn scale(value: u8, percent: u8) -> u8 {
    ((u16::from(value) * u16::from(percent) + 50) / 100).min(127) as u8
}
pub(crate) fn apply(song: &mut Song, mask: u16, gains: &[Option<u8>]) -> Result<u16, String> {
    if gains.len() != song.notes.len() || gains.iter().flatten().any(|&v| v > 100) {
        return Err("Volumes MIDI invalides".into());
    }
    if gains.iter().all(Option::is_none) {
        return Ok(mask);
    }
    let mut groups = BTreeMap::<u8, BTreeSet<u8>>::new();
    let mut used = BTreeSet::<u8>::new();
    let mut affected = BTreeSet::<u8>::new();
    for (n, &g) in song.notes.iter().zip(gains) {
        if g.is_some() {
            affected.insert(n.channel);
        }
        let g = g.unwrap_or(100);
        if n.channel >= 16 {
            return Err("Canal MIDI invalide".into());
        }
        used.insert(n.channel);
        if g > 0 {
            groups.entry(n.channel).or_default().insert(g);
        }
    }
    for c in &song.commands {
        if let Some(ch) = crate::instrument_program::channel_of(&c.command) {
            used.insert(ch);
        }
    }
    let mut spare = (0..16).filter(|ch| *ch != 9 && !used.contains(ch));
    let mut routes = BTreeMap::<(u8, u8), u8>::new();
    for (&ch, values) in &groups {
        let first = if values.contains(&100) {
            100
        } else {
            *values.first().expect("nonempty gains")
        };
        routes.insert((ch, first), ch);
        for &g in values {
            if g == first {
                continue;
            }
            if ch == 9 {
                return Err("Percussions partagées : volume indépendant indisponible".into());
            }
            let dst = spare
                .next()
                .ok_or("Aucun canal MIDI libre pour séparer ces volumes")?;
            routes.insert((ch, g), dst);
        }
    }
    let mut result_mask = mask;
    // Copy complete channel state to every new route before scaling CC7.
    // Commands not associated with surviving notes are kept unchanged.
    let mut commands = Vec::with_capacity(song.commands.len());
    let mut current = BTreeMap::<u8, u8>::new();
    for (&(src, gain), &dst) in &routes {
        if mask & (1 << src) != 0 {
            result_mask |= 1 << dst;
        }
        if affected.contains(&src) {
            commands.push(volume(0., dst, scale(100, gain), None));
        }
        current.insert(src, 100);
    }
    let mut sorted: Vec<_> = song.commands.iter().collect();
    sorted.sort_by(|a, b| {
        a.at.total_cmp(&b.at)
            .then_with(|| a.source_order.cmp(&b.source_order))
    });
    for e in sorted {
        let Some(ch) = crate::instrument_program::channel_of(&e.command) else {
            commands.push(e.clone());
            if matches!(&e.command,Command::SystemExclusive{status,data} if crate::playback::is_gm_system_on(*status,data))
            {
                for (&(src, gain), &dst) in &routes {
                    current.insert(src, 100);
                    if affected.contains(&src) {
                        commands.push(volume(e.at, dst, scale(100, gain), None));
                    }
                }
            }
            continue;
        };
        let Some(values) = groups.get(&ch) else {
            commands.push(e.clone());
            continue;
        };
        if let Command::Controller {
            controller: 7,
            value,
            ..
        } = e.command
        {
            current.insert(ch, value);
        }
        for &gain in values {
            let dst = routes[&(ch, gain)];
            let command = match e.command {
                Command::Controller {
                    controller: 7,
                    value,
                    ..
                } => Command::Controller {
                    channel: dst,
                    controller: 7,
                    value: scale(value, gain),
                },
                _ => crate::instrument_program::remap(&e.command, dst),
            };
            commands.push(TimedCommand {
                command,
                ..e.clone()
            });
            // CC121 must not discard the user's attenuation. Restore the
            // latest source CC7 after this source event.
            if affected.contains(&ch)
                && matches!(
                    e.command,
                    Command::Controller {
                        controller: 121,
                        ..
                    }
                )
            {
                commands.push(volume(
                    e.at,
                    dst,
                    scale(*current.get(&ch).unwrap_or(&100), gain),
                    e.source_order,
                ));
            }
        }
    }
    let mut i = 0;
    song.notes.retain_mut(|n| {
        let gain = gains[i].unwrap_or(100);
        i += 1;
        if gain == 0 {
            return false;
        }
        n.channel = routes[&(n.channel, gain)];
        true
    });
    commands.sort_by(|a, b| a.at.total_cmp(&b.at));
    song.commands = commands;
    Ok(result_mask)
}
fn volume(at: f64, channel: u8, value: u8, source_order: Option<u64>) -> TimedCommand {
    TimedCommand {
        at,
        track: 0,
        command: Command::Controller {
            channel,
            controller: 7,
            value,
        },
        source_order,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn instrument_volume_isolates_shared_channels_preserves_attacks_and_source_dynamics() {
        use crate::midi::Note;
        let mut song = Song {
            name: "test".into(),
            metadata: vec![],
            ppq: 480,
            tracks: 3,
            duration: 2.,
            notes: vec![
                Note {
                    track: 1,
                    channel: 0,
                    pitch: 60,
                    velocity: 95,
                    start: 0.,
                    end: 1.,
                    source_order: Some((2, Some(6))),
                },
                Note {
                    track: 2,
                    channel: 0,
                    pitch: 64,
                    velocity: 81,
                    start: 0.,
                    end: 1.5,
                    source_order: Some((3, Some(7))),
                },
            ],
            commands: vec![
                TimedCommand {
                    at: 0.,
                    track: 1,
                    command: Command::Program {
                        channel: 0,
                        program: 41,
                    },
                    source_order: Some(0),
                },
                volume(0., 0, 80, Some(1)),
                volume(0.5, 0, 60, Some(4)),
            ],
        };
        let original = song.clone();
        let mask = apply(&mut song, 1, &[Some(50), None]).unwrap();
        let quiet = song.notes[0].channel;
        assert_ne!(quiet, 0);
        assert_eq!(song.notes[1], original.notes[1]);
        assert_eq!(song.notes[0].velocity, 95);
        assert_eq!(song.notes[0].start, 0.);
        assert_eq!(mask, 1 | (1 << quiet));
        for (c, v1, v2) in [(quiet, 40, 30), (0, 80, 60)] {
            assert!(song.commands.iter().any(|e| e.at == 0.
                && e.command
                    == Command::Controller {
                        channel: c,
                        controller: 7,
                        value: v1
                    }));
            assert!(song.commands.iter().any(|e| e.at == 0.5
                && e.command
                    == Command::Controller {
                        channel: c,
                        controller: 7,
                        value: v2
                    }));
            assert!(song.commands.iter().any(|e| e.command
                == Command::Program {
                    channel: c,
                    program: 41
                }));
        }
        let mut reset = original.clone();
        reset.commands.clear();
        apply(&mut reset, 0, &[Some(100), None]).unwrap();
        assert_eq!(reset.notes, original.notes);
        assert!(reset.commands.iter().any(|e| e.at == 0.
            && e.command
                == Command::Controller {
                    channel: 0,
                    controller: 7,
                    value: 100
                }));
        let mut exhausted = original.clone();
        exhausted
            .commands
            .extend((1..16).map(|c| volume(0., c, 100, None)));
        assert!(apply(&mut exhausted, 0, &[Some(50), None]).is_err());
        assert_eq!(exhausted.notes, original.notes);
        let mut muted = original.clone();
        apply(&mut muted, 0, &[Some(0), None]).unwrap();
        assert_eq!(muted.notes, vec![original.notes[1].clone()]);
    }
}
