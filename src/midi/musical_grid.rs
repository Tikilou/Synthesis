// SPDX-License-Identifier: AGPL-3.0-only
//! Musical beat and measure grid generation.

use super::{Kind, MidiError, TimeDivision, parse_events};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Beat {
    pub at: f64,
    pub strong: bool,
}

/// Find the start of the adjacent bar from a sorted list of measure starts.
/// Arrow-key seeking advances one measure, rather than a
/// fixed number of seconds; `duration` is the terminal position when there is
/// no later bar start in a truncated final measure.
pub fn measure_step_target(measures: &[f64], at: f64, duration: f64, forward: bool) -> Option<f64> {
    if !at.is_finite() || !duration.is_finite() || duration < 0. {
        return None;
    }
    // A pre-roll position before 0 s steps forward to the first bar and
    // backward stays where it is (there is no earlier bar).
    let at = at.min(duration);
    let after_current = measures.partition_point(|measure| *measure <= at);
    if forward {
        Some(
            measures
                .get(after_current)
                .copied()
                .unwrap_or(duration)
                .clamp(0., duration),
        )
    } else {
        Some(
            after_current
                .checked_sub(2)
                .and_then(|index| measures.get(index).copied())
                .unwrap_or(at.min(0.))
                .clamp(at.min(0.), duration),
        )
    }
}

/// Extract a musical beat grid from actual MIDI tempo (FF 51) and time
/// signature (FF 58) events. Never derive metronome ticks from screen frames
/// or assume the entire composition remains at 120 BPM / 4/4.
/// Tempo anchors and meter segments shared by the beat and measure grids.
struct MusicalMap {
    division: TimeDivision,
    anchors: Vec<(f64, f64, u32)>,
    meters: Vec<(f64, u8, u16)>,
    last_tick: u64,
}

impl MusicalMap {
    fn tick_to_sec(&self, tick: f64) -> f64 {
        if let TimeDivision::Smpte { ticks_per_second } = self.division {
            return tick / ticks_per_second;
        }
        let index = self
            .anchors
            .partition_point(|entry| entry.0 <= tick)
            .saturating_sub(1);
        let (start, at, us) = self.anchors[index];
        at + (tick - start) * f64::from(us) / (f64::from(self.division.ppqn()) * 1_000_000.)
    }
}

/// Parse tempo and meter events. SMPTE files have wall-clock timestamps,
/// not musical ticks, so no measure grid is inferred from tempo metadata.
fn musical_map(bytes: &[u8]) -> Result<Option<MusicalMap>, MidiError> {
    let (division, _tracks, last_tick, events) = parse_events(bytes, false)?;
    if matches!(division, TimeDivision::Smpte { .. }) {
        return Ok(None);
    }
    let mut anchors = vec![(0f64, 0f64, 500_000u32)];
    let mut meters = vec![(0f64, 4u8, 4u16)];
    let mut second = 0.;
    let mut at_tick = 0u64;
    let mut tempo = 500_000u32;
    for event in events {
        second += (event.tick - at_tick) as f64 * division.seconds_per_tick(tempo);
        at_tick = event.tick;
        match event.kind {
            Kind::Tempo(us) => {
                tempo = us;
                if let Some(last) = anchors.last_mut().filter(|a| a.0 == event.tick as f64) {
                    *last = (event.tick as f64, second, us);
                } else {
                    anchors.push((event.tick as f64, second, us))
                }
            }
            Kind::Meter {
                numerator,
                denominator,
            } => {
                let value = (event.tick as f64, numerator, denominator);
                if let Some(last) = meters.last_mut().filter(|a| a.0 == event.tick as f64) {
                    *last = value;
                } else {
                    meters.push(value)
                }
            }
            _ => {}
        }
    }
    Ok(Some(MusicalMap {
        division,
        anchors,
        meters,
        last_tick,
    }))
}

pub fn beat_grid(bytes: &[u8]) -> Result<Vec<Beat>, MidiError> {
    let Some(map) = musical_map(bytes)? else {
        return Ok(Vec::new());
    };
    let MusicalMap {
        division,
        ref meters,
        last_tick,
        ..
    } = map;
    let tick_to_sec = |tick: f64| map.tick_to_sec(tick);
    let mut result = Vec::new();
    let final_tick = last_tick as f64;
    for (i, &(start, numerator, denominator)) in meters.iter().enumerate() {
        if start > final_tick {
            break;
        }
        let end = meters.get(i + 1).map_or(final_tick + 0.00001, |entry| {
            entry.0.min(final_tick + 0.00001)
        });
        let TimeDivision::Ppqn(ppqn) = division else {
            unreachable!("SMPTE returned before musical beat-grid calculation")
        };
        let ticks_per_beat = f64::from(ppqn) * 4. / f64::from(denominator);
        if !ticks_per_beat.is_finite() || ticks_per_beat < 0.1 {
            continue;
        }
        let available = ((end - start) / ticks_per_beat).ceil().max(0.) as usize;
        for k in 0..available.min(500_000usize.saturating_sub(result.len())) {
            let tick = start + k as f64 * ticks_per_beat;
            if tick >= end || tick > final_tick + 1e-8 {
                break;
            }
            result.push(Beat {
                at: tick_to_sec(tick),
                strong: k % numerator as usize == 0,
            });
        }
        if result.len() >= 500_000 {
            break;
        }
    }
    Ok(result)
}
/// One notated measure with its meter, in playback seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measure {
    pub start: f64,
    pub end: f64,
    /// Original musical tick bounds; absent for synthetic count-in measures.
    pub ticks: Option<(f64, f64)>,
    pub numerator: u8,
    pub denominator: u16,
}

/// Measures of a PPQN SMF, restarted at every meter event like `beat_grid`.
/// A measure interrupted by a meter change ends at that change. The final
/// measure keeps its nominal length even past the last event, so that its
/// beats exist. SMPTE files have no musical grid and return an empty list.
pub fn measure_grid(bytes: &[u8]) -> Result<Vec<Measure>, MidiError> {
    let Some(map) = musical_map(bytes)? else {
        return Ok(Vec::new());
    };
    let TimeDivision::Ppqn(ppqn) = map.division else {
        return Ok(Vec::new());
    };
    let final_tick = map.last_tick as f64;
    let mut result = Vec::new();
    for (i, &(start, numerator, denominator)) in map.meters.iter().enumerate() {
        if start > final_tick || numerator == 0 || denominator == 0 {
            continue;
        }
        let next_meter = map.meters.get(i + 1).map(|entry| entry.0);
        let length = f64::from(ppqn) * 4. * f64::from(numerator) / f64::from(denominator);
        if !length.is_finite() || length < 0.1 {
            continue;
        }
        let mut tick = start;
        while tick <= final_tick && result.len() < 100_000 {
            if next_meter.is_some_and(|next| tick >= next) {
                break;
            }
            let nominal_end = tick + length;
            let end = next_meter.map_or(nominal_end, |next| nominal_end.min(next));
            result.push(Measure {
                start: map.tick_to_sec(tick),
                end: map.tick_to_sec(end),
                ticks: Some((tick, end)),
                numerator,
                denominator,
            });
            if end >= final_tick && next_meter.is_none() {
                break;
            }
            tick = end;
        }
    }
    Ok(result)
}
