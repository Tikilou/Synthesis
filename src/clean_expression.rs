// SPDX-License-Identifier: AGPL-3.0-only
//! Optional non-destructive suppression of pitch modulation and effect sends.
//! Settings apply only to the score projection, never to live MIDI input.
use crate::midi::{Command, Song, TimedCommand};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Preference(pub bool);
impl Preference {
    pub fn global_path() -> PathBuf {
        crate::app_paths::state_file("clean-expression.tsv")
    }
    pub fn song_path(source: &str) -> PathBuf {
        let hash = Sha256::digest(source.as_bytes());
        Self::global_path()
            .with_file_name("clean-expression")
            .join(format!("{hash:x}.tsv"))
    }
    fn decode(s: &str) -> Option<Self> {
        match s {
            "OSEX1\t0\n" => Some(Self(false)),
            "OSEX1\t1\n" => Some(Self(true)),
            _ => None,
        }
    }
    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 16, Self::decode)
    }
    pub fn save(self, path: &Path, previous: Self) -> std::io::Result<()> {
        crate::persistence::update_value(
            path,
            16,
            Self::decode,
            |stored| crate::persistence::merge_field(stored, &previous, &self),
            |v| Ok(format!("OSEX1\t{}\n", u8::from(v.0))),
        )
        .map(|_| ())
    }
}
/// A song inherits the global default until the user makes an explicit
/// choice. Legacy OSEX1 records remain valid explicit preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SongPreference(pub Option<bool>);
impl SongPreference {
    fn decode(raw: &str) -> Option<Self> {
        match raw {
            "OSEX1\t0\n" | "OSEX2\tI\n" => Some(Self(None)),
            "OSEX2\t0\n" => Some(Self(Some(false))),
            "OSEX1\t1\n" | "OSEX2\t1\n" => Some(Self(Some(true))),
            _ => None,
        }
    }
    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 16, Self::decode)
    }
    pub fn save(self, path: &Path, previous: Self) -> std::io::Result<()> {
        crate::persistence::update_value(
            path,
            16,
            Self::decode,
            |stored| crate::persistence::merge_field(stored, &previous, &self),
            |v| {
                Ok(match v.0 {
                    Some(false) => "OSEX2\t0\n",
                    Some(true) => "OSEX2\t1\n",
                    None => "OSEX2\tI\n",
                }
                .into())
            },
        )
        .map(|_| ())
    }
    pub fn effective(self, global: Preference) -> bool {
        self.0.unwrap_or(global.0)
    }
}
const FILTERED: [u8; 15] = [1, 5, 33, 37, 65, 68, 76, 77, 78, 84, 91, 92, 93, 94, 95];
fn unwanted(c: &Command) -> bool {
    match c {
        Command::PitchBend { channel, .. } => *channel < 16 && *channel != 9,
        Command::Controller {
            channel,
            controller,
            ..
        } => *channel < 16 && *channel != 9 && FILTERED.contains(controller),
        _ => false,
    }
}
pub(crate) fn project(
    enabled: bool,
    (mut song, mask, prepared): (Song, u16, bool),
) -> (Song, u16, bool) {
    if !enabled {
        return (song, mask, prepared);
    }
    song.commands.retain(|e| !unwanted(&e.command));
    // Explicitly neutralise modulation, portamento, pitch bend and effect
    // sends at score start and after controller/GM resets. Do not remove
    // volume, expression, pan, sustain, program, timing or percussion.
    let mut attacks: [Vec<(f64, u16)>; 16] = std::array::from_fn(|_| Vec::new());
    for note in &song.notes {
        if note.channel < 16 && note.channel != 9 {
            attacks[usize::from(note.channel)].push((note.start, note.track));
        }
    }
    let mut gm_resets = Vec::new();
    let mut channel_resets = Vec::new();
    for e in &song.commands {
        match &e.command {
            Command::SystemExclusive { status, data }
                if crate::playback::is_gm_system_on(*status, data) =>
            {
                gm_resets.push(e.at)
            }
            Command::Controller {
                channel,
                controller: 121,
                ..
            } if *channel < 16 && *channel != 9 => {
                channel_resets.push((e.at, *channel, e.track, e.source_order))
            }
            _ => {}
        }
    }
    gm_resets.sort_by(f64::total_cmp);
    gm_resets.dedup();
    let mut add_neutral = |at, channel, track, source_order| {
        for controller in [1, 33, 65, 91, 93, 94] {
            song.commands.push(TimedCommand {
                at,
                track,
                command: Command::Controller {
                    channel,
                    controller,
                    value: 0,
                },
                source_order,
            });
        }
        song.commands.push(TimedCommand {
            at,
            track,
            command: Command::PitchBend { channel, value: 0 },
            source_order,
        });
    };
    for (c, notes) in attacks.iter_mut().enumerate() {
        if notes.is_empty() {
            continue;
        }
        notes.sort_by(|a, b| a.0.total_cmp(&b.0));
        add_neutral(0., c as u8, notes[0].1, None);
        // Only one reassertion per subsequent attack, even for reset floods.
        let mut last = None;
        for &reset in &gm_resets {
            let i = notes.partition_point(|(at, _)| *at < reset);
            if let Some(&(at, track)) = notes.get(i)
                && last != Some(i)
                && at > 0.
            {
                add_neutral(at, c as u8, track, None);
                last = Some(i);
            }
        }
    }
    // Same source serial as CC121: generated commands follow the original
    // reset in the stable timeline order, without reordering note attacks.
    for (at, channel, track, order) in channel_resets {
        if !attacks[usize::from(channel)].is_empty() {
            add_neutral(at, channel, track, order);
        }
    }
    song.commands.sort_by(|a, b| a.at.total_cmp(&b.at));
    (song, mask, false)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn song_choice_overrides_global_and_legacy_inherits() {
        let g = Preference(true);
        assert!(SongPreference::default().effective(g));
        assert!(!SongPreference(Some(false)).effective(g));
        assert!(SongPreference(Some(true)).effective(Preference(false)));
        assert_eq!(
            SongPreference::decode("OSEX1\t0\n"),
            Some(SongPreference(None))
        );
        assert_eq!(
            SongPreference::decode("OSEX2\t0\n"),
            Some(SongPreference(Some(false)))
        );
    }
    #[test]
    fn neutral_projection_preserves_notes_and_musical_dynamics() {
        let mut bytes=b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk\0\0\0\0\0\x90\x3c\x60\0\x99\x24\x50\x60\x80\x3c\0\0\x89\x24\0\0\xff\x2f\0".to_vec();
        let size = (bytes.len() - 22) as u32;
        bytes[18..22].copy_from_slice(&size.to_be_bytes());
        let mut s = crate::midi::parse(&bytes, "test").unwrap();
        for (channel, controller, value) in [
            (0, 1, 80),
            (0, 91, 127),
            (0, 7, 70),
            (0, 11, 60),
            (0, 64, 127),
            (9, 91, 90),
        ] {
            s.commands.push(TimedCommand {
                at: 0.1,
                track: 0,
                command: Command::Controller {
                    channel,
                    controller,
                    value,
                },
                source_order: None,
            });
        }
        s.commands.push(TimedCommand {
            at: 0.1,
            track: 0,
            command: Command::PitchBend {
                channel: 0,
                value: 512,
            },
            source_order: None,
        });
        let (p, mask, prepared) = project(true, (s.clone(), 1, true));
        assert_eq!(p.notes.len(), s.notes.len());
        assert_eq!(p.duration, s.duration);
        assert_eq!(mask, 1);
        assert!(!prepared);
        assert!(
            p.commands
                .iter()
                .all(|e| !unwanted(&e.command) || e.at == 0.)
        );
        for (channel, controller, value) in [(0, 7, 70), (0, 11, 60), (0, 64, 127), (9, 91, 90)] {
            assert!(p.commands.iter().any(|e| e.command
                == Command::Controller {
                    channel,
                    controller,
                    value
                }));
        }
        assert_eq!(project(false, (s.clone(), 1, true)).0.commands, s.commands);
        assert_ne!(
            Preference::song_path("a#osyn-subsong=001"),
            Preference::song_path("a#osyn-subsong=002")
        );
    }
}
