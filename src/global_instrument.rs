// SPDX-License-Identifier: AGPL-3.0-only
//! Reversible global General MIDI timbre override. Only audio projections
//! are altered; the source, part assignments, notation and scores stay intact.
use crate::midi::{Command, Song, TimedCommand};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Settings {
    pub enabled: bool,
    pub program: u8,
}
impl Settings {
    pub fn path() -> PathBuf {
        crate::app_paths::state_file("global-instrument.tsv")
    }
    fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != "OGM1" {
            return None;
        }
        let enabled = match lines.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        let program = lines.next()?.parse::<u8>().ok().filter(|&p| p < 128)?;
        lines.next().is_none().then_some(Self { enabled, program })
    }
    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 64, Self::decode)
    }
    pub fn save(self, path: &Path, previous: Self) -> std::io::Result<()> {
        crate::persistence::update_value(
            path,
            64,
            Self::decode,
            |stored: &mut Self| {
                crate::persistence::merge_field(
                    &mut stored.enabled,
                    &previous.enabled,
                    &self.enabled,
                )?;
                crate::persistence::merge_field(
                    &mut stored.program,
                    &previous.program,
                    &self.program,
                )?;
                Ok(())
            },
            |stored| {
                Ok(format!(
                    "OGM1\n{}\n{}\n",
                    u8::from(stored.enabled),
                    stored.program
                ))
            },
        )
        .map(|_| ())
    }
    pub fn effective(self, program: u8, percussion: bool) -> u8 {
        if self.enabled && !percussion {
            self.program
        } else {
            program
        }
    }
    pub fn project(self, (mut song, mut mask, prepared): (Song, u16, bool)) -> (Song, u16, bool) {
        if !self.enabled {
            return (song, mask, prepared);
        }
        let mut attacks: [Vec<(f64, u16)>; 16] = std::array::from_fn(|_| Vec::new());
        let mut forced = 0u16;
        for note in &song.notes {
            if note.channel < 16 && note.channel != 9 {
                attacks[usize::from(note.channel)].push((note.start, note.track));
                forced |= 1 << note.channel;
            }
        }
        let mut resets: Vec<_> = song
            .commands
            .iter()
            .filter_map(|event| match &event.command {
                Command::SystemExclusive { status, data }
                    if crate::playback::is_gm_system_on(*status, data) =>
                {
                    Some(event.at)
                }
                _ => None,
            })
            .collect();
        resets.sort_by(f64::total_cmp);
        resets.dedup();
        // Keep original percussion, CC7/11, pan, pitch bends and SysEx. The
        // global patch is a generated command, never an edit to the source.
        song.commands.retain(|event| match event.command {
            Command::Program { channel, .. }
            | Command::Controller {
                channel,
                controller: 0 | 32,
                ..
            } => channel >= 16 || forced & (1 << channel) == 0,
            _ => true,
        });
        for (channel, notes) in attacks.iter_mut().enumerate() {
            if notes.is_empty() {
                continue;
            }
            notes.sort_by(|a, b| a.0.total_cmp(&b.0));
            let channel = channel as u8;
            let mut add_patch = |at: f64, track: u16| {
                for controller in [0, 32] {
                    song.commands.push(TimedCommand {
                        at,
                        track,
                        command: Command::Controller {
                            channel,
                            controller,
                            value: 0,
                        },
                        source_order: None,
                    });
                }
                song.commands.push(TimedCommand {
                    at,
                    track,
                    command: Command::Program {
                        channel,
                        program: self.program,
                    },
                    source_order: None,
                });
            };
            add_patch(0., notes[0].1);
            // Reassert only at the next attack after each GM reset. A file
            // with many resets cannot amplify this beyond its note count.
            let mut last = None;
            for reset in &resets {
                let i = notes.partition_point(|(at, _)| at < reset);
                if let Some(&(at, track)) = notes.get(i)
                    && last != Some(i)
                    && at > 0.
                {
                    add_patch(at, track);
                    last = Some(i);
                }
            }
        }
        song.commands.sort_by(|a, b| a.at.total_cmp(&b.at));
        mask |= forced;
        (song, mask, prepared && forced == 0)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reversible_forcing_all_melodic_channels_preserves_drums_and_expression() {
        let bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk\0\0\0\x1c\0\xc0\x28\0\xc9\x01\0\xb0\x07\x54\0\x90\x3c\x60\0\x99\x24\x50\x60\x80\x3c\0\0\x89\x24\0\0\xff\x2f\0";
        let mut track = bytes.to_vec();
        let size = (track.len() - 22) as u32;
        track[18..22].copy_from_slice(&size.to_be_bytes());
        let original = crate::midi::parse(&track, "test").unwrap();
        let (song, mask, prepared) = Settings {
            enabled: true,
            program: 73,
        }
        .project((original.clone(), 0, true));
        assert_eq!(song.notes, original.notes);
        assert_eq!(mask, 1);
        assert!(!prepared);
        assert!(song.commands.iter().any(|e| e.command
            == (Command::Program {
                channel: 0,
                program: 73
            })));
        assert!(!song.commands.iter().any(|e| e.command
            == (Command::Program {
                channel: 0,
                program: 40
            })));
        assert!(song.commands.iter().any(|e| e.command
            == (Command::Program {
                channel: 9,
                program: 1
            })));
        assert!(song.commands.iter().any(|e| e.command
            == (Command::Controller {
                channel: 0,
                controller: 7,
                value: 84
            })));
        let (off, mask, prepared) = Settings::default().project((original.clone(), 0, true));
        assert_eq!(off.commands, original.commands);
        assert_eq!(mask, 0);
        assert!(prepared);
        assert!(Settings::decode("OGM1\n1\n128\n").is_none());
        assert_eq!(Settings::decode("OGM1\n1\n73\n").unwrap().program, 73);
        let mut reset_song = original.clone();
        let mut next = reset_song
            .notes
            .iter()
            .find(|n| n.channel == 0)
            .unwrap()
            .clone();
        next.start = 1.;
        next.end = 2.;
        reset_song.notes.push(next);
        reset_song.commands.push(TimedCommand {
            at: 0.5,
            track: 0,
            command: Command::SystemExclusive {
                status: 0xf0,
                data: vec![0x7e, 0x7f, 0x09, 0x01, 0xf7],
            },
            source_order: None,
        });
        let (reset_song, _, _) = Settings {
            enabled: true,
            program: 73,
        }
        .project((reset_song, 0, false));
        assert!(reset_song.commands.iter().any(|e| e.at == 1.
            && e.command
                == (Command::Program {
                    channel: 0,
                    program: 73
                })));
        assert!(
            reset_song
                .commands
                .iter()
                .any(|e| e.at == 0.5 && matches!(e.command, Command::SystemExclusive { .. }))
        );
    }
}
