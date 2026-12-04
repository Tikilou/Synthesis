// SPDX-License-Identifier: AGPL-3.0-only
use crate::midi::{Beat, Measure};
#[cfg(test)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// GM percussion key used for an emphasized first beat (Claves).
pub const FIRST_NOTE: u8 = 75;
/// GM percussion key used for every other beat (Cowbell).
pub const OTHER_NOTE: u8 = 56;
/// Initial volume, independent of activation.
pub const DEFAULT_ON_VELOCITY: u8 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Explicit activation, independent of volume.
    pub active: bool,
    pub velocity: u8,
    /// `Metronome.Mode == 2`; otherwise only count-in beats are heard.
    pub always_running: bool,
    /// `Metronome.Speed == 1`.
    pub double_speed: bool,
    /// `Metronome.Style == 0`.
    pub emphasize_first: bool,
    /// `Metronome.Channel` (0-based, 0..=15). 9 is the GM percussion kit.
    pub channel: u8,
    /// `Metronome.ProgramChange` (0..=127), `None` for "-1": no program
    /// change is sent.
    pub program: Option<u8>,
    /// `Metronome.LatencyOffsetUs`: a positive value sounds clicks earlier.
    pub latency_us: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            active: false,
            velocity: DEFAULT_ON_VELOCITY,
            always_running: true,
            double_speed: false,
            emphasize_first: true,
            channel: DEFAULT_CHANNEL,
            program: None,
            latency_us: 0,
        }
    }
}

pub const DEFAULT_CHANNEL: u8 = 9;
/// Supported latency-offset bound and UI step.
pub const MAX_LATENCY_US: i64 = 500_000;
pub const LATENCY_STEP_US: i64 = 5_000;

const TAG: &str = "OSMET3";
const TAG_V2: &str = "OSMET2";
const TAG_V1: &str = "OSMET1";

impl Settings {
    pub fn enabled(self) -> bool {
        self.active
    }

    /// Channel 9 uses the percussion kit; other channels a melodic patch.
    pub fn percussion(self) -> bool {
        self.channel == 9
    }

    pub fn clamp_channel(value: i64) -> u8 {
        value.clamp(0, 15) as u8
    }

    pub fn clamp_program(value: i64) -> Option<u8> {
        (value >= 0).then(|| value.min(127) as u8)
    }

    pub fn clamp_latency(value: i64) -> i64 {
        value.clamp(-MAX_LATENCY_US, MAX_LATENCY_US)
    }

    pub fn latency_seconds(self) -> f64 {
        self.latency_us as f64 / 1_000_000.
    }

    /// Slider position (0–200) shown for the stored velocity.
    pub fn slider(self) -> f64 {
        2. * f64::from(self.velocity) * 100. / 127.
    }

    /// Convert a slider position (0..=200) to velocity (0..=127),
    /// truncating toward zero and clamping. NaN maps to Off.
    pub fn velocity_from_slider(slider: f64) -> u8 {
        if !slider.is_finite() {
            return if slider == f64::INFINITY { 127 } else { 0 };
        }
        (slider / 200. * 127.).trunc().clamp(0., 127.) as u8
    }

    /// Volume percentage, or `None` for zero volume (independent of activation).
    pub fn percent(self) -> Option<u8> {
        if self.velocity == 0 {
            return None;
        }
        Some(
            (f64::from(self.velocity) * 100. / 127.)
                .trunc()
                .clamp(1., 100.) as u8,
        )
    }

    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("metronome.tsv")
    }

    pub fn load(path: &Path) -> Self {
        crate::persistence::load_value(path, 64, Self::decode)
    }

    fn decode(text: &str) -> Option<Self> {
        let mut lines = text.strip_suffix('\n')?.split('\n');
        let version = lines.next()?;
        if version != TAG && version != TAG_V2 && version != TAG_V1 {
            return None;
        }
        let velocity = lines.next()?.parse::<u8>().ok().filter(|v| *v <= 127)?;
        let flag = |value: Option<&str>| match value? {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
        // Legacy files used volume as the activation flag. Preserve the
        // volume and other settings, but require an explicit opt-in.
        let active = if version == TAG {
            flag(lines.next())?
        } else {
            false
        };
        let mut settings = Self {
            active,
            velocity: if version != TAG && velocity == 0 {
                DEFAULT_ON_VELOCITY
            } else {
                velocity
            },
            always_running: flag(lines.next())?,
            double_speed: flag(lines.next())?,
            emphasize_first: flag(lines.next())?,
            ..Self::default()
        };
        if version != TAG_V1 {
            let channel = lines.next()?.parse::<u8>().ok().filter(|c| *c <= 15)?;
            let program = match lines.next()?.parse::<i16>().ok()? {
                -1 => None,
                value @ 0..=127 => Some(value as u8),
                _ => return None,
            };
            let latency_us = lines
                .next()?
                .parse::<i64>()
                .ok()
                .filter(|value| (-MAX_LATENCY_US..=MAX_LATENCY_US).contains(value))?;
            settings.channel = channel;
            settings.program = program;
            settings.latency_us = latency_us;
        }
        lines.next().is_none().then_some(settings)
    }

    fn encode(self) -> String {
        format!(
            "{TAG}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            self.velocity,
            u8::from(self.active),
            u8::from(self.always_running),
            u8::from(self.double_speed),
            u8::from(self.emphasize_first),
            self.channel,
            self.program.map_or(-1, i16::from),
            self.latency_us
        )
    }

    pub fn save_changes(&self, path: &Path, previous: &Self) -> io::Result<()> {
        crate::persistence::update_value(
            path,
            64,
            Self::decode,
            |stored: &mut Self| {
                crate::persistence::merge_field(
                    &mut stored.active,
                    &previous.active,
                    &self.active,
                )?;
                crate::persistence::merge_field(
                    &mut stored.velocity,
                    &previous.velocity,
                    &self.velocity,
                )?;
                crate::persistence::merge_field(
                    &mut stored.always_running,
                    &previous.always_running,
                    &self.always_running,
                )?;
                crate::persistence::merge_field(
                    &mut stored.double_speed,
                    &previous.double_speed,
                    &self.double_speed,
                )?;
                crate::persistence::merge_field(
                    &mut stored.emphasize_first,
                    &previous.emphasize_first,
                    &self.emphasize_first,
                )?;
                crate::persistence::merge_field(
                    &mut stored.channel,
                    &previous.channel,
                    &self.channel,
                )?;
                crate::persistence::merge_field(
                    &mut stored.program,
                    &previous.program,
                    &self.program,
                )?;
                crate::persistence::merge_field(
                    &mut stored.latency_us,
                    &previous.latency_us,
                    &self.latency_us,
                )?;
                Ok(())
            },
            |stored| {
                let encoded = stored.encode();
                if Self::decode(&encoded) != Some(*stored) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid metronome settings",
                    ));
                }
                Ok(encoded)
            },
        )
        .map(|_| ())
    }

    #[cfg(test)]
    fn save(&self, path: &Path) -> io::Result<()> {
        self.save_changes(path, &Self::load(path))
    }
}

fn compound(numerator: u8, denominator: u16) -> bool {
    denominator >= 8 && numerator > 3 && numerator.is_multiple_of(3)
}

/// Clicks per measure at normal speed.
pub fn beats_per_measure(numerator: u8, denominator: u16) -> u32 {
    if compound(numerator, denominator) {
        u32::from(numerator / 3)
    } else {
        u32::from(numerator)
    }
}

/// Expand each measure into evenly spaced clicks.
pub fn expand(measures: &[Measure], double_speed: bool) -> Vec<Beat> {
    let mut out = Vec::new();
    for measure in measures {
        let length = measure.end - measure.start;
        if !(length.is_finite() && length > 0. && measure.start.is_finite()) {
            continue;
        }
        let mut count = beats_per_measure(measure.numerator, measure.denominator);
        if double_speed {
            count *= if compound(measure.numerator, measure.denominator) {
                3
            } else {
                2
            };
        }
        for i in 0..count {
            out.push(Beat {
                at: measure.start + length * f64::from(i) / f64::from(count),
                strong: i == 0,
            });
        }
    }
    out
}

/// Normal and double-speed click lists plus the count-in end time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Grid {
    pub normal: Vec<Beat>,
    pub double: Vec<Beat>,
    /// Outside Always running, beats at or after the first note start are silent.
    pub count_in_end: f64,
}

pub fn with_count_in(measures: &[Measure], first_note: f64) -> Vec<Measure> {
    if measures.is_empty() || !first_note.is_finite() {
        return measures.to_vec();
    }
    let index = measures
        .partition_point(|measure| measure.start < first_note)
        .saturating_sub(1);
    let anchor = measures[index];
    let length = anchor.end - anchor.start;
    if !(length.is_finite() && length > 0.) {
        return measures.to_vec();
    }
    let count = ((5. / length + 0.5) as i64).max(1);
    let meter = measures[0];
    let mut out: Vec<Measure> = (0..count)
        .map(|k| {
            let start = anchor.start - (count - k) as f64 * length;
            Measure {
                start,
                end: start + length,
                ticks: None,
                numerator: meter.numerator,
                denominator: meter.denominator,
            }
        })
        .collect();
    out.extend_from_slice(&measures[index..]);
    out
}

impl Grid {
    pub fn new(measures: &[Measure], first_note: f64) -> Self {
        let measures = with_count_in(measures, first_note);
        let measures = measures.as_slice();
        Self {
            normal: expand(measures, false),
            double: expand(measures, true),
            count_in_end: if first_note.is_finite() {
                first_note
            } else {
                f64::INFINITY
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Click {
    pub note: u8,
    pub velocity: u8,
}

pub const MAX_STEP_SECONDS: f64 = 0.25;

#[derive(Debug, Default)]
pub struct Clock {
    grid: Grid,
    settings: Settings,
    next: usize,
    last: Option<f64>,
}

impl Clock {
    fn beats(&self) -> &[Beat] {
        if self.settings.double_speed {
            &self.grid.double
        } else {
            &self.grid.normal
        }
    }
    pub fn replace(&mut self, grid: Grid, at: f64) {
        self.grid = grid;
        self.seek(at);
    }
    pub fn configure(&mut self, settings: Settings, at: f64) {
        self.settings = settings;
        self.seek(at);
    }
    pub fn seek(&mut self, at: f64) {
        let at = at + self.settings.latency_seconds();
        self.next = self.beats().partition_point(|beat| beat.at < at - 0.001);
        self.last = at.is_finite().then_some(at);
    }
    pub fn due(&mut self, at: f64) -> Vec<Click> {
        if !at.is_finite() {
            return Vec::new();
        }
        if self.last.is_some_and(|previous| {
            at + self.settings.latency_seconds() - previous > MAX_STEP_SECONDS
        }) {
            self.seek(at);
            return Vec::new();
        }
        let at = at + self.settings.latency_seconds();
        self.last = Some(at);
        let settings = self.settings;
        let count_in_end = self.grid.count_in_end;
        let mut emitted = Vec::new();
        let limit = 24;
        let mut next = self.next;
        let beats_len = self.beats().len();
        while next < beats_len && self.beats()[next].at <= at + 0.001 {
            let beat = self.beats()[next];
            next += 1;
            let audible = settings.enabled()
                && settings.velocity > 0
                && (settings.always_running || beat.at < count_in_end);
            if audible {
                emitted.push(Click {
                    note: if beat.strong && settings.emphasize_first {
                        FIRST_NOTE
                    } else {
                        OTHER_NOTE
                    },
                    velocity: settings.velocity,
                });
            }
            if emitted.len() >= limit {
                next = self.beats().partition_point(|beat| beat.at <= at + 0.001);
                break;
            }
        }
        self.next = next;
        emitted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(start: f64, end: f64, numerator: u8, denominator: u16) -> Measure {
        Measure {
            start,
            end,
            ticks: None,
            numerator,
            denominator,
        }
    }

    /// Advance in 50 ms steps (below the 250 ms jump limit).
    fn play(clock: &mut Clock, from: f64, to: f64) -> Vec<Click> {
        let mut clicks = Vec::new();
        let mut at = from;
        while at < to - 1e-9 {
            at = (at + 0.05).min(to);
            clicks.extend(clock.due(at));
        }
        clicks
    }

    fn on() -> Settings {
        Settings {
            active: true,
            velocity: 90,
            ..Settings::default()
        }
    }

    #[test]
    fn defaults_match_the_original_registry() {
        let d = Settings::default();
        assert_eq!(d.velocity, DEFAULT_ON_VELOCITY);
        assert!(!d.enabled());
        assert!(d.always_running, "Mode 2 checks metAlways");
        assert!(!d.double_speed, "Speed 0 leaves met2x unchecked");
        assert!(d.emphasize_first, "Style 0 checks metFirst");
        assert_eq!((FIRST_NOTE, OTHER_NOTE), (75, 56));
    }

    #[test]
    fn legacy_volume_does_not_activate_and_new_switch_is_independent() {
        let legacy = Settings::decode("OSMET2\n100\n0\n0\n0\n9\n-1\n0\n").unwrap();
        assert!(!legacy.enabled());
        assert_eq!(legacy.percent(), Some(78));
        assert!(!legacy.always_running);
        let mut settings = legacy;
        settings.active = true;
        assert_eq!(Settings::decode(&settings.encode()), Some(settings));
        settings.velocity = 0;
        assert!(settings.enabled());
        let mut clock = Clock::default();
        clock.replace(Grid::new(&[measure(0., 2., 4, 4)], 0.), 0.);
        clock.configure(settings, 0.);
        assert!(play(&mut clock, 0., 2.).is_empty());
        settings.active = false;
        settings.velocity = 127;
        clock.configure(settings, 0.);
        assert!(play(&mut clock, 0., 2.).is_empty());
        settings.active = true;
        settings.always_running = true;
        clock.configure(settings, 0.);
        assert_eq!(play(&mut clock, 0., 2.).len(), 4);
        assert!(Settings::decode("OSMET3\n100\n2\n1\n0\n1\n9\n-1\n0\n").is_none());
    }

    #[test]
    fn slider_round_trip_and_label_follow_the_original_arithmetic() {
        assert_eq!(Settings::velocity_from_slider(0.), 0);
        assert_eq!(Settings::velocity_from_slider(200.), 127);
        assert_eq!(Settings::velocity_from_slider(250.), 127);
        assert_eq!(Settings::velocity_from_slider(-5.), 0);
        assert_eq!(Settings::velocity_from_slider(f64::NAN), 0);
        assert_eq!(Settings::velocity_from_slider(100.), 63);
        assert_eq!(Settings::velocity_from_slider(1.), 0);
        assert_eq!(Settings::velocity_from_slider(1.6), 1);
        assert_eq!(on().percent(), Some(70));
        assert_eq!(Settings::default().percent(), Some(78));
        let one = Settings {
            velocity: 1,
            ..Settings::default()
        };
        assert_eq!(one.percent(), Some(1), "label percentage is clamped to 1");
        let max = Settings {
            velocity: 127,
            ..Settings::default()
        };
        assert_eq!(max.percent(), Some(100));
        assert!((max.slider() - 200.).abs() < 1e-9);
        for velocity in 0..=127u8 {
            let s = Settings {
                velocity,
                ..Settings::default()
            };
            let back = Settings::velocity_from_slider(s.slider());
            assert!(
                back == velocity || back + 1 == velocity,
                "{velocity} -> {back}"
            );
        }
    }

    #[test]
    fn compound_meters_group_by_three_and_double_speed_triples_them() {
        assert_eq!(beats_per_measure(4, 4), 4);
        assert_eq!(beats_per_measure(3, 4), 3);
        assert_eq!(beats_per_measure(6, 8), 2);
        assert_eq!(beats_per_measure(9, 8), 3);
        assert_eq!(beats_per_measure(12, 8), 4);
        assert_eq!(beats_per_measure(3, 8), 3, "numerator must exceed 3");
        assert_eq!(beats_per_measure(6, 4), 6, "quarter-note meters are simple");
        let six_eight = [measure(0., 1.2, 6, 8)];
        let normal = expand(&six_eight, false);
        assert_eq!(normal.len(), 2);
        assert!((normal[1].at - 0.6).abs() < 1e-9);
        let double = expand(&six_eight, true);
        assert_eq!(double.len(), 6);
        assert!(double[0].strong && double[1..].iter().all(|beat| !beat.strong));
        let four = expand(&[measure(1., 3., 4, 4)], true);
        assert_eq!(four.len(), 8);
        assert!((four[1].at - 1.25).abs() < 1e-9);
    }

    #[test]
    fn invalid_measures_are_skipped() {
        let beats = expand(
            &[
                measure(0., 0., 4, 4),
                measure(1., f64::NAN, 4, 4),
                measure(2., 1., 4, 4),
                measure(3., 4., 0, 4),
            ],
            false,
        );
        assert!(beats.is_empty());
    }

    #[test]
    fn emphasis_velocity_and_off_state_follow_the_settings() {
        let grid = Grid::new(&[measure(0., 2., 2, 4)], 0.);
        let mut clock = Clock::default();
        clock.replace(grid, 0.);
        assert!(
            play(&mut clock, 0., 5.).is_empty(),
            "inactive with nonzero volume is silent"
        );
        clock.configure(on(), 0.);
        assert_eq!(
            play(&mut clock, 0., 1.5),
            vec![
                Click {
                    note: FIRST_NOTE,
                    velocity: 90
                },
                Click {
                    note: OTHER_NOTE,
                    velocity: 90
                }
            ]
        );
        clock.configure(
            Settings {
                emphasize_first: false,
                ..on()
            },
            0.,
        );
        assert!(
            play(&mut clock, 0., 1.5)
                .iter()
                .all(|click| click.note == OTHER_NOTE && click.velocity == 90)
        );
    }

    #[test]
    fn count_in_mode_stops_at_the_first_note() {
        let measures = [measure(0., 2., 4, 4), measure(2., 4., 4, 4)];
        let mut clock = Clock::default();
        clock.replace(Grid::new(&measures, 1.0), 0.);
        clock.configure(
            Settings {
                always_running: false,
                ..on()
            },
            0.,
        );
        assert_eq!(
            play(&mut clock, 0., 4.).len(),
            2,
            "beats at 0 s and 0.5 s only"
        );
        clock.configure(on(), 0.);
        assert_eq!(play(&mut clock, 0., 4.).len(), 8);
    }

    #[test]
    fn count_in_spans_at_least_five_seconds_before_the_bar_preceding_the_first_note() {
        // 4/4 bars of 2 s; first note in the second bar at 3 s.
        let measures = [
            measure(0., 2., 4, 4),
            measure(2., 4., 4, 4),
            measure(4., 6., 4, 4),
        ];
        let with = with_count_in(&measures, 3.);
        let starts = with.iter().map(|m| m.start).collect::<Vec<_>>();
        // Anchor bar starts at 2 s; round(5 / 2) = 3 count-in bars.
        assert_eq!(starts, vec![-4., -2., 0., 2., 4.]);
        // A note exactly on a bar line anchors on the previous bar.
        let on_bar = with_count_in(&measures, 2.);
        assert_eq!(on_bar[3].start, 0.);
        assert_eq!(on_bar.len(), 6);
        // Short bars give more count-in bars; long ones still give one.
        let short = [measure(0., 0.5, 2, 4)];
        assert_eq!(with_count_in(&short, 0.).len(), 11);
        let long = [measure(0., 12., 4, 4)];
        assert_eq!(with_count_in(&long, 0.)[0].start, -12.);
        assert_eq!(with_count_in(&[], 0.), Vec::<Measure>::new());
        let grid = Grid::new(&measures, 3.);
        assert!(grid.normal[0].strong && (grid.normal[0].at + 4.).abs() < 1e-9);
        let mut clock = Clock::default();
        clock.replace(grid, -2.5);
        clock.configure(on(), -2.5);
        assert_eq!(
            play(&mut clock, -2.5, 0.).len(),
            6,
            "pre-roll clicks from -2.5 s to 0 s"
        );
    }

    #[test]
    fn switching_speed_reseeks_without_replaying_old_clicks() {
        let measures = [measure(0., 2., 4, 4)];
        let mut clock = Clock::default();
        clock.replace(Grid::new(&measures, 0.), 0.);
        clock.configure(on(), 0.);
        assert_eq!(play(&mut clock, 0., 0.6).len(), 2);
        clock.configure(
            Settings {
                double_speed: true,
                ..on()
            },
            0.6,
        );
        assert_eq!(
            play(&mut clock, 0.6, 1.).len(),
            2,
            "double-speed beats at 0.75 s and 1 s"
        );
    }

    #[test]
    fn a_jump_longer_than_250_ms_is_silent() {
        let measures = [measure(0., 2., 4, 4)];
        let mut clock = Clock::default();
        clock.replace(Grid::new(&measures, 0.), 0.);
        clock.configure(on(), 0.);
        assert_eq!(
            clock.due(0.),
            vec![Click {
                note: FIRST_NOTE,
                velocity: 90
            }]
        );
        // A 300 ms step is a jump: silent even though no beat lies in it.
        assert!(clock.due(0.3).is_empty(), "jump of 300 ms");
        // Small steps afterwards click normally at 0.5 s.
        assert!(clock.due(0.45).is_empty());
        assert_eq!(clock.due(0.5).len(), 1);
        // A long jump over two beats is silent and does not replay them.
        assert!(clock.due(1.6).is_empty());
        assert!(clock.due(1.65).is_empty());
        assert_eq!(clock.due(1.8).len(), 0);
        assert_eq!(clock.due(2.0).len(), 0, "grid ends at 2 s");
    }

    #[test]
    fn large_gui_pause_is_silent_and_never_emits_a_backlog() {
        let measures: Vec<Measure> = (0..125)
            .map(|n| measure(n as f64 * 0.4, (n + 1) as f64 * 0.4, 4, 4))
            .collect();
        let mut clock = Clock::default();
        clock.replace(Grid::new(&measures, 0.), 0.);
        clock.configure(on(), 0.);
        assert!(clock.due(35.).is_empty(), "35 s jump is silent");
        // The beat at the landing position sounds in the next interval,
        // then clicks continue.
        assert_eq!(clock.due(35.).len(), 1);
        assert!(clock.due(35.05).is_empty());
        assert_eq!(clock.due(35.1).len(), 1);
    }

    #[test]
    fn advanced_channel_program_and_latency_defaults_and_bounds() {
        let d = Settings::default();
        assert_eq!(d.channel, 9, "Metronome.Channel registers \"9\"");
        assert_eq!(d.program, None, "Metronome.ProgramChange registers \"-1\"");
        assert_eq!(d.latency_us, 0, "Metronome.LatencyOffsetUs registers \"0\"");
        assert!(d.percussion());
        let melodic = Settings {
            channel: 15,
            program: Some(115),
            ..d
        };
        assert!(!melodic.percussion());
        assert_eq!(Settings::clamp_channel(-3), 0);
        assert_eq!(Settings::clamp_channel(40), 15);
        assert_eq!(Settings::clamp_program(-7), None);
        assert_eq!(Settings::clamp_program(200), Some(127));
        assert_eq!(Settings::clamp_program(12), Some(12));
    }

    #[test]
    fn positive_latency_offset_sounds_clicks_earlier() {
        let measures = [measure(0., 2., 4, 4)];
        let mut clock = Clock::default();
        clock.replace(Grid::new(&measures, 0.), 0.2);
        clock.configure(
            Settings {
                latency_us: 100_000,
                ..on()
            },
            0.2,
        );
        // The 0.5 s beat sounds when the song is at 0.4 s.
        assert!(play(&mut clock, 0.2, 0.35).is_empty());
        assert_eq!(play(&mut clock, 0.35, 0.4).len(), 1);
        clock.configure(
            Settings {
                latency_us: -100_000,
                ..on()
            },
            0.65,
        );
        assert!(play(&mut clock, 0.65, 1.05).is_empty());
        assert_eq!(play(&mut clock, 1.05, 1.1).len(), 1, "1.0 s beat at 1.1 s");
    }

    #[test]
    fn settings_round_trip_and_reject_malformed_files() {
        let dir = std::env::temp_dir().join(format!("osyn-metronome-{}", std::process::id()));
        let path = dir.join("metronome.tsv");
        assert_eq!(Settings::load(&path), Settings::default());
        let custom = Settings {
            velocity: 127,
            always_running: false,
            double_speed: true,
            emphasize_first: false,
            ..Settings::default()
        };
        custom.save(&path).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "OSMET3\n127\n0\n0\n1\n0\n9\n-1\n0\n"
        );
        assert_eq!(Settings::load(&path), custom);
        let advanced = Settings {
            channel: 15,
            program: Some(115),
            latency_us: -20_000,
            ..custom
        };
        advanced.save(&path).unwrap();
        assert_eq!(Settings::load(&path), advanced);
        // Old files preserve volume and remain inactive until explicitly enabled.
        fs::write(&path, "OSMET1\n127\n0\n1\n0\n").unwrap();
        assert_eq!(Settings::load(&path), custom);
        for bad in [
            "OSMET1\n128\n1\n0\n1\n",
            "OSMET1\n10\n2\n0\n1\n",
            "OSMET1\n10\n1\n0\n",
            "OSMET1\n10\n1\n0\n1\n1\n",
            "OSMET2\n10\n1\n0\n1\n",
            "OSMET1\n10\n1\n0\n1",
            "OSMET2\n10\n1\n0\n1\n16\n-1\n0\n",
            "OSMET2\n10\n1\n0\n1\n9\n128\n0\n",
            "OSMET2\n10\n1\n0\n1\n9\n-2\n0\n",
            "OSMET2\n10\n1\n0\n1\n9\n-1\n600000\n",
        ] {
            fs::write(&path, bad).unwrap();
            assert_eq!(Settings::load(&path), Settings::default(), "{bad:?}");
        }
        let _ = fs::remove_dir_all(dir);
    }
}
