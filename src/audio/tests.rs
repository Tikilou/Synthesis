// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use crate::midi::Beat;
fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    predicate()
}

/// Open an ALSA capture client with a writable port for virtual MIDI output tests. Return None if
/// the sequencer is unavailable.
fn test_sink(client: &str, port: &str) -> Option<alsa::seq::Seq> {
    use alsa::seq::{PortCap, PortType, Seq};
    use std::ffi::CString;
    let seq = Seq::open(None, Some(alsa::Direction::Capture), true).ok()?;
    seq.set_client_name(&CString::new(client).unwrap()).unwrap();
    seq.create_simple_port(
        &CString::new(port).unwrap(),
        PortCap::WRITE | PortCap::SUBS_WRITE,
        PortType::MIDI_GENERIC | PortType::APPLICATION,
    )
    .unwrap();
    Some(seq)
}

#[test]
fn native_tuning_and_live_controls_recover_only_new_destination() {
    use alsa::seq::{EvCtrl, EvNote, EventType, Seq};
    let an = format!("OSYN tuning A {}", std::process::id());
    let bn = format!("OSYN tuning B {}", std::process::id());
    let Some(a) = test_sink(&an, "Sink") else {
        eprintln!("SKIP: ALSA sequencer unavailable");
        return;
    };
    let b = test_sink(&bn, "Sink").expect("second ALSA client");
    let an = format!("{an} / Sink");
    let bn = format!("{bn} / Sink");
    let drain = |seq: &Seq| {
        let mut events = Vec::<(u8, u8, u32, i32)>::new();
        let mut input = seq.input();
        while let Ok(ev) = input.event_input() {
            match ev.get_type() {
                EventType::Noteon | EventType::Noteoff | EventType::Keypress => {
                    let n = ev.get_data::<EvNote>().unwrap();
                    events.push((
                        match ev.get_type() {
                            EventType::Noteon => 1,
                            EventType::Noteoff => 2,
                            _ => 7,
                        },
                        n.channel,
                        u32::from(n.note),
                        i32::from(n.velocity),
                    ));
                }
                EventType::Controller
                | EventType::Pgmchange
                | EventType::Pitchbend
                | EventType::Chanpress => {
                    let c = ev.get_data::<EvCtrl>().unwrap();
                    events.push((
                        match ev.get_type() {
                            EventType::Controller => 3,
                            EventType::Pgmchange => 4,
                            EventType::Pitchbend => 5,
                            _ => 6,
                        },
                        c.channel,
                        if ev.get_type() == EventType::Controller {
                            c.param
                        } else {
                            0
                        },
                        c.value,
                    ));
                }
                EventType::PortSubscribed | EventType::PortUnsubscribed => {}
                k => panic!("unexpected {k:?}"),
            }
        }
        events
    };
    let service = AudioService::open().unwrap();
    let apply = |cfg: &midi_output::Settings| {
        service
            .set_output(cfg.clone())
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap()
    };
    let mut cfg = midi_output::Settings::default();
    cfg.enable_focus(an.clone()).unwrap();
    assert!(apply(&cfg).active);
    assert!(drain(&a).is_empty());
    service.controller(17, 0, 2);
    service.controller(17, 32, 5);
    service.program(18, 40);
    service.controller(17, 0, 3);
    service.controller(17, 64, 127);
    service.controller(18, 64, 0);
    service.controller(17, 7, 90);
    service.controller(17, 7, 91);
    service.controller(18, 98, 3);
    service.pitch_bend(18, -100);
    service.channel_pressure(17, 5);
    service.start(17, 60, 80);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&a).len(), 12);
    assert!(drain(&b).is_empty());
    cfg.enable_focus(bn.clone()).unwrap();
    cfg.tuning_hz = Some(432);
    cfg.forced_channel = Some(4);
    cfg.lights_channel = Some(15);
    assert!(apply(&cfg).active);
    assert!(drain(&a).is_empty(), "healthy output must not be replayed");
    let tuning = |hz| {
        let mut out = Vec::new();
        for c in 0..16 {
            if c == 9 || c == 15 {
                continue;
            }
            for (n, v) in crate::native_midi_endpoint::Tuning::from_frequency(hz)
                .controls()
                .unwrap()
            {
                out.push((3, c, u32::from(n), i32::from(v)));
            }
        }
        out
    };
    let mut expected = tuning(432);
    expected.extend([
        (3, 4, 0, 2),
        (3, 4, 32, 5),
        (4, 4, 0, 40),
        (3, 4, 0, 3),
        (3, 4, 64, 127),
        (3, 4, 64, 0),
        (3, 4, 7, 91),
        (5, 4, 0, -100),
        (6, 4, 0, 5),
        (1, 4, 60, 80),
    ]);
    assert_eq!(drain(&b), expected);
    service.stop(17, 60);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&a), vec![(2, 1, 60, 0)]);
    assert_eq!(drain(&b), vec![(2, 4, 60, 0)]);
    service.all_off();
    assert!(apply(&cfg).active);
    drain(&a);
    drain(&b);
    // Reopening the tuned endpoint after full stop must not resurrect
    // its previous patch, controller values, sustain or live notes.
    cfg.disable_device(&bn).unwrap();
    assert!(apply(&cfg).active);
    drain(&b);
    cfg.enable_focus(bn.clone()).unwrap();
    cfg.tuning_hz = Some(440);
    assert!(apply(&cfg).active);
    assert!(drain(&a).is_empty());
    assert_eq!(drain(&b), tuning(440));
    eprintln!("ALSA native tuning and controller restoration on new endpoint: PASS");

    // New epoch: one logical lane, no score, no metronome, known
    // patch. A released note is still sounding under the damper.
    cfg.disable_device(&bn).unwrap();
    assert!(apply(&cfg).active);
    drain(&b);
    service.controller(17, 0, 0);
    service.controller(17, 32, 0);
    service.program(17, 8);
    service.controller(17, 64, 127);
    service.start(17, 60, 70);
    service.stop(17, 60);
    service.start(17, 62, 81);
    assert!(apply(&cfg).active);
    assert_eq!(
        drain(&a),
        vec![
            (3, 1, 0, 0),
            (3, 1, 32, 0),
            (4, 1, 0, 8),
            (3, 1, 64, 127),
            (1, 1, 60, 70),
            (2, 1, 60, 0),
            (1, 1, 62, 81)
        ]
    );
    cfg.enable_focus(bn.clone()).unwrap();
    cfg.tuning_hz = None;
    assert!(apply(&cfg).active);
    assert!(drain(&a).is_empty());
    assert_eq!(
        drain(&b),
        vec![
            (3, 4, 0, 0),
            (3, 4, 32, 0),
            (4, 4, 0, 8),
            (3, 4, 64, 127),
            (1, 4, 60, 70),
            (2, 4, 60, 0),
            (1, 4, 62, 81)
        ]
    );
    service.reset_input_lane(17);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&a), vec![(3, 1, 64, 0), (2, 1, 62, 0)]);
    assert_eq!(drain(&b), vec![(3, 4, 64, 0), (2, 4, 62, 0)]);
    cfg.disable_device(&bn).unwrap();
    assert!(apply(&cfg).active);
    drain(&b);
    cfg.enable_focus(bn.clone()).unwrap();
    assert!(apply(&cfg).active);
    assert!(drain(&a).is_empty());
    assert!(drain(&b).is_empty(), "removed lane must not resurrect");
    eprintln!("ALSA live sustain tail restoration and lane cleanup: PASS");

    // Ownership remains known after a same-lane controller invalidates
    // tail recovery. CC66/69 are never replayed on newly opened devices.
    service.all_off();
    assert!(apply(&cfg).active);
    drain(&a);
    drain(&b);
    cfg.disable_device(&bn).unwrap();
    assert!(apply(&cfg).active);
    drain(&b);
    service.controller(17, 64, 127);
    service.controller(17, 66, 127);
    service.controller(17, 69, 64);
    service.controller(17, 7, 100);
    service.start(17, 63, 75);
    assert!(apply(&cfg).active);
    assert_eq!(
        drain(&a),
        vec![
            (3, 1, 64, 127),
            (3, 1, 66, 127),
            (3, 1, 69, 64),
            (3, 1, 7, 100),
            (1, 1, 63, 75)
        ]
    );
    cfg.enable_focus(bn.clone()).unwrap();
    assert!(apply(&cfg).active);
    assert!(drain(&a).is_empty());
    assert_eq!(
        drain(&b),
        vec![(3, 4, 64, 127), (3, 4, 7, 100), (1, 4, 63, 75)]
    );
    service.reset_input_lane(17);
    assert!(apply(&cfg).active);
    assert_eq!(
        drain(&a),
        vec![(3, 1, 64, 0), (3, 1, 66, 0), (3, 1, 69, 0), (2, 1, 63, 0)]
    );
    assert_eq!(drain(&b), vec![(3, 4, 64, 0), (2, 4, 63, 0)]);

    service.all_off();
    assert!(apply(&cfg).active);
    drain(&a);
    drain(&b);
    service.controller(17, 66, 127);
    service.start(17, 60, 75);
    service.start(18, 61, 76);
    assert!(apply(&cfg).active);
    drain(&a);
    drain(&b);
    service.reset_input_lane(17);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&a), vec![(3, 1, 66, 0), (2, 1, 60, 0)]);
    assert_eq!(drain(&b), vec![(2, 4, 60, 0)]);
    service.reset_input_lane(18);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&a), vec![(2, 2, 61, 0)]);
    assert_eq!(drain(&b), vec![(2, 4, 61, 0)]);
    service.all_off();
    assert!(apply(&cfg).active);
    assert!(!drain(&a).contains(&(3, 1, 66, 0)));
    assert!(drain(&b).contains(&(3, 4, 66, 0)));
    eprintln!("ALSA physical-channel pedal ownership, independent and merged lanes: PASS");

    // A channel-mode command clears reconstruction but not the actual
    // accepted attacks on other channels. Reset the real owner anyway.
    service.start(17, 63, 75);
    service.start(18, 64, 76);
    service.controller(18, 123, 0);
    assert!(apply(&cfg).active);
    drain(&a);
    drain(&b);
    service.reset_input_lane(17);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&a), vec![(2, 1, 63, 0)]);
    assert_eq!(drain(&b), vec![(2, 4, 63, 0)]);
    service.reset_input_lane(18);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&a), vec![(2, 2, 64, 0)]);
    assert_eq!(drain(&b), vec![(2, 4, 64, 0)]);
    eprintln!("ALSA reset lane uses endpoint ledger after channel-mode command: PASS");

    // Independent logical histories can now be restored on a normal
    // destination. The same histories MUST NOT be recreated on a
    // destination forcing both lanes onto channel 4.
    service.all_off();
    cfg.disable_all().unwrap();
    assert!(!apply(&cfg).active);
    drain(&a);
    drain(&b);
    for (lane, pitch, velocity) in [(17, 62, 81), (18, 67, 82)] {
        service.controller(lane, 0, 0);
        service.controller(lane, 32, 0);
        service.program(lane, lane - 10);
        service.controller(lane, 64, 127);
        service.start(lane, pitch, velocity);
        service.stop(lane, pitch);
    }
    cfg.enable_focus(an.clone()).unwrap();
    assert!(apply(&cfg).active);
    let notes = |events: Vec<(u8, u8, u32, i32)>| {
        events
            .into_iter()
            .filter(|e| e.0 == 1 || e.0 == 2)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        notes(drain(&a)),
        vec![(1, 1, 62, 81), (2, 1, 62, 0), (1, 2, 67, 82), (2, 2, 67, 0)]
    );
    assert!(drain(&b).is_empty());
    cfg.enable_focus(bn.clone()).unwrap();
    assert!(apply(&cfg).active);
    assert!(drain(&a).is_empty());
    assert!(
        notes(drain(&b)).is_empty(),
        "no historical tails on merged physical channel"
    );
    service.reset_input_lane(17);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&a), vec![(3, 1, 64, 0)]);
    assert!(drain(&b).is_empty());
    service.reset_input_lane(18);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&a), vec![(3, 2, 64, 0)]);
    assert!(drain(&b).is_empty());
    eprintln!("ALSA independent sustain-tail recovery and forced-channel exclusion: PASS");

    service.all_off();
    assert!(apply(&cfg).active);
    drain(&a);
    drain(&b);
    let cycle = || {
        service
            .cycle_player_channel()
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
    };
    assert_eq!(cycle().unwrap(), 0);
    assert!(drain(&a).is_empty() && drain(&b).is_empty());
    service.program(17, 7);
    service.pitch_bend(17, -100);
    service.channel_pressure(17, 9);
    service.start(17, 65, 90);
    assert!(cycle().is_err(), "cannot reroute an admitted attack");
    assert_eq!(
        drain(&a),
        vec![(4, 0, 0, 7), (5, 0, 0, -100), (6, 0, 0, 9), (1, 0, 65, 90)]
    );
    assert_eq!(
        drain(&b),
        vec![(4, 4, 0, 7), (5, 4, 0, -100), (6, 4, 0, 9), (1, 4, 65, 90)]
    );
    service.stop(17, 65);
    service.controller(17, 66, 127);
    assert!(cycle().is_err(), "cannot abandon a contextual pedal");
    assert_eq!(drain(&a), vec![(2, 0, 65, 0), (3, 0, 66, 127)]);
    assert_eq!(drain(&b), vec![(2, 4, 65, 0), (3, 4, 66, 127)]);
    service.controller(17, 66, 0);
    assert_eq!(cycle().unwrap(), 1);
    assert_eq!(drain(&a), vec![(3, 0, 66, 0)]);
    assert_eq!(drain(&b), vec![(3, 4, 66, 0)]);
    for expected in [2, 3, 4, 0, 1, 2] {
        assert_eq!(cycle().unwrap(), expected);
    }
    assert!(drain(&a).is_empty() && drain(&b).is_empty());
    cfg.disable_device(&an).unwrap();
    assert!(apply(&cfg).active);
    drain(&a);
    service.start(17, 66, 91);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&b), vec![(1, 4, 66, 91)]);
    cfg.enable_focus(an.clone()).unwrap();
    cfg.forced_channel = None;
    assert!(apply(&cfg).active);
    assert_eq!(
        drain(&a),
        vec![(1, 2, 66, 91)],
        "new endpoint uses the current player route without the previous patch"
    );
    assert!(drain(&b).is_empty());
    service.reset_input_lane(17);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&a), vec![(2, 2, 66, 0)]);
    assert_eq!(drain(&b), vec![(2, 4, 66, 0)]);
    eprintln!(
        "ALSA session player-channel cycle, held/pedal guard, per-device precedence and reopening: PASS"
    );

    // One normal output and one dedicated native lighting output.
    // Change protocols while a frame is active and ensure the previous
    // destination is extinguished before the replacement receives it.
    cfg.enable_focus(bn.clone()).unwrap();
    cfg.light_protocol = Some(-2);
    cfg.lights_channel = None;
    cfg.forced_channel = None;
    cfg.tuning_hz = None;
    cfg.user_notes = false;
    cfg.background_notes = false;
    cfg.percussion = false;
    cfg.metronome = false;
    assert!(apply(&cfg).active);
    drain(&a);
    drain(&b);
    service.set_lights(
        std::collections::BTreeMap::from([(60, (0, -1)), (64, (1, -1))]),
        u16::MAX,
    );
    assert!(apply(&cfg).active);
    assert!(drain(&a).is_empty());
    assert_eq!(drain(&b), vec![(1, 11, 60, 1), (1, 12, 64, 1)]);
    assert!(
        service
            .test_midi()
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .is_err()
    );
    service.start(17, 65, 90);
    service.controller(17, 7, 91);
    assert!(apply(&cfg).active);
    assert_eq!(drain(&a), vec![(1, 2, 65, 90), (3, 2, 7, 91)]);
    assert!(drain(&b).is_empty());
    cfg.light_protocol = Some(-3);
    assert!(apply(&cfg).active);
    assert!(drain(&a).is_empty());
    assert_eq!(
        drain(&b),
        vec![(2, 0, 60, 0), (2, 0, 64, 0), (7, 2, 39, 2), (7, 2, 43, 1)]
    );
    service.set_lights(
        std::collections::BTreeMap::from([(60, (1, -1)), (64, (1, -1))]),
        u16::MAX,
    );
    assert!(apply(&cfg).active);
    assert_eq!(drain(&b), vec![(7, 2, 39, 0), (7, 2, 39, 1)]);
    assert!(drain(&a).is_empty());
    service.all_off();
    assert!(apply(&cfg).active);
    assert!(drain(&a).contains(&(2, 2, 65, 0)));
    assert_eq!(drain(&b), vec![(7, 2, 39, 0), (7, 2, 43, 0)]);
    eprintln!(
        "ALSA worker dedicated lighting protocol replacement and ordinary output isolation: PASS"
    );
}

#[test]
fn live_contextual_pedals_and_other_controls_prevent_unsafe_tail_recovery() {
    use crate::live_midi_controls::LiveControl::*;
    let mut ledger = LiveVoices::default();
    for event in [
        Controller(17, 64, 127),
        Controller(17, 66, 64),
        Controller(17, 69, 127),
        Controller(17, 7, 90),
        Bend(17, 300),
    ] {
        ledger.sustain.control(event);
    }
    assert!(!ledger.sustain.lanes[&17].can_restore());
    assert!(ledger.sustain.lanes[&17].tails.is_empty());
    ledger.sustain.control(Controller(17, 69, 63));
    assert!(!ledger.sustain.lanes[&17].can_restore());
    ledger.sustain.control(Controller(17, 121, 0));
    assert!(!ledger.sustain.lanes[&17].pedal);
    ledger.sustain.control(Controller(17, 66, 127));
    assert!(ledger.admit(18, 60, 75));
    assert!(!ledger.sustain.lanes[&17].can_restore());
    ledger.clear();
    ledger.sustain.control(Controller(17, 66, 127));
    assert!(!ledger.sustain.lanes[&17].can_restore());
}

#[test]
fn live_sustain_recovery_refuses_ambiguous_history() {
    use crate::live_midi_controls::LiveControl::*;
    let mut ledger = LiveVoices::default();
    let pedal = Controller(17, 64, 127);
    ledger.sustain.control(pedal);
    assert!(ledger.admit(17, 60, 70));
    assert!(ledger.release(17, 60));
    assert!(ledger.sustain.lanes[&17].owns_pedal());
    assert!(!ledger.sustain.lanes[&17].can_restore(), "unknown patch");
    ledger.clear();
    let prepare = |ledger: &mut LiveVoices| {
        for ev in [
            Controller(17, 0, 0),
            Controller(17, 32, 0),
            Program(17, 8),
            pedal,
        ] {
            ledger.controls.record(ev);
            ledger.sustain.control(ev);
        }
    };
    prepare(&mut ledger);
    assert!(ledger.admit(17, 60, 70));
    assert!(ledger.release(17, 60));
    assert!(ledger.sustain.lanes[&17].can_restore());
    assert_eq!(ledger.sustain.lanes[&17].tails.get(&60), Some(&70));
    assert!(ledger.held.is_empty());
    ledger.sustain.control(Controller(17, 64, 0));
    assert!(ledger.sustain.lanes[&17].tails.is_empty());
    assert!(!ledger.sustain.lanes[&17].can_restore());
    ledger.sustain.control(pedal);
    assert!(ledger.admit(17, 61, 80));
    assert!(ledger.release(17, 61));
    ledger.sustain.control(Controller(18, 64, 0));
    assert!(ledger.sustain.lanes[&17].can_restore());
    assert_eq!(ledger.sustain.lanes[&17].tails.get(&61), Some(&80));
    assert!(!ledger.sustain.lanes[&18].can_restore());
    for event in [
        Controller(17, 66, 127),
        Controller(17, 69, 127),
        Controller(17, 121, 0),
        Program(17, 2),
    ] {
        ledger.clear();
        prepare(&mut ledger);
        assert!(ledger.admit(17, 60, 70));
        assert!(ledger.release(17, 60));
        ledger.sustain.control(event);
        assert!(!ledger.sustain.lanes[&17].can_restore());
        assert!(ledger.sustain.lanes[&17].tails.is_empty());
    }
    ledger.clear();
    prepare(&mut ledger);
    assert!(ledger.admit(17, 60, 70));
    assert!(ledger.release(17, 60));
    assert!(ledger.admit(17, 60, 80));
    assert!(!ledger.sustain.lanes[&17].can_restore());
    ledger.clear();
    prepare(&mut ledger);
    assert!(ledger.admit(17, 60, 70));
    assert!(ledger.admit(17, 60, 80));
    assert!(ledger.release(17, 60));
    assert!(!ledger.sustain.lanes[&17].can_restore());
    ledger.clear();
    prepare(&mut ledger);
    assert!(ledger.admit(17, 60, 70));
    assert!(ledger.release(17, 60));
    assert!(ledger.sustain.lanes[&17].can_restore());
    ledger.remove_lane(17);
    assert!(!ledger.sustain.lanes[&17].can_restore());
    assert!(ledger.sustain.lanes[&17].tails.is_empty());
}

#[test]
fn live_reconstruction_has_bounded_voice_ownership() {
    let mut ledger = LiveVoices::default();
    for i in 0..64 {
        assert!(ledger.admit(0, 60, 1 + i));
    }
    for _ in 0..3 {
        assert!(!ledger.admit(0, 60, 90));
    }
    for _ in 0..3 {
        assert!(!ledger.release(0, 60));
    }
    assert_eq!(ledger.count, 64);
    assert_eq!(ledger.held[&(0, 60)].len(), 64);
    assert!(ledger.release(0, 60));
    assert_eq!(ledger.count, 63);
    assert!(ledger.admit(1, 60, 100));
    assert_eq!(ledger.remove_lane(0), vec![(60, 63)]);
    assert_eq!(ledger.count, 1);
    ledger.clear();
    assert_eq!(ledger.count, 0);
    for p in 0..64 {
        for _ in 0..64 {
            assert!(ledger.admit(0, p, 80));
        }
    }
    assert_eq!(ledger.count, 4096);
    assert!(!ledger.admit(1, 60, 90));
    assert!(!ledger.release(1, 60));
    assert_eq!(ledger.count, 4096);
    assert_eq!(ledger.remove_lane(0).len(), 64);
    assert_eq!(ledger.count, 0);
}

#[test]
fn forced_channel_and_partial_startup_preserve_logical_voices() {
    use alsa::seq::{EvCtrl, EvNote, EventType, Seq};
    let name = format!("OSYN forced {}", std::process::id());
    let Some(sink) = test_sink(&name, "Sink") else {
        eprintln!("SKIP: ALSA sequencer unavailable");
        return;
    };
    let name = format!("{name} / Sink");
    let missing = format!("OSYN absent {} / Sink", std::process::id());
    let mut config = midi_output::Settings::default();
    config.enable_focus(missing.clone()).unwrap();
    config.enable_focus(name.clone()).unwrap();
    config.forced_channel = Some(9);
    config.background_notes = false;
    config.percussion = true;
    let drain = |seq: &Seq| {
        let mut out = Vec::new();
        let mut input = seq.input();
        while let Ok(e) = input.event_input() {
            match e.get_type() {
                EventType::Noteon | EventType::Noteoff => {
                    let n = e.get_data::<EvNote>().unwrap();
                    out.push((
                        if e.get_type() == EventType::Noteon {
                            1
                        } else {
                            2
                        },
                        n.channel,
                        n.note,
                        n.velocity,
                    ));
                }
                EventType::Controller => {
                    let n = e.get_data::<EvCtrl>().unwrap();
                    out.push((3, n.channel, n.param as u8, n.value as u8));
                }
                EventType::PortSubscribed | EventType::PortUnsubscribed => {}
                kind => panic!("unexpected {kind:?}"),
            }
        }
        out
    };
    let mut set = midi_output::OutputSet::prepare_mode(&config, None, true).unwrap();
    assert_eq!(
        set.connected(),
        std::collections::BTreeSet::from([name.clone()])
    );
    assert!(set.active() && set.faulted());
    // Native lane gating uses channel *after* per-device override.
    // Three logical owners of one key must not consume each other's release.
    for c in [0, 1] {
        set.song_action(&Action::NoteOn {
            channel: c,
            pitch: 60,
            velocity: 80,
        });
    }
    set.aux_on(midi_output::AuxSource::Live(17), 1, 60, 70);
    set.song_action(&Action::NoteOff {
        channel: 2,
        pitch: 60,
    });
    set.song_action(&Action::NoteOff {
        channel: 0,
        pitch: 60,
    });
    set.song_action(&Action::NoteOff {
        channel: 0,
        pitch: 60,
    });
    set.aux_off(midi_output::AuxSource::Live(17), 1, 60);
    set.song_action(&Action::NoteOff {
        channel: 1,
        pitch: 60,
    });
    set.song_action(&Action::Command(crate::midi::Command::Controller {
        channel: 3,
        controller: 7,
        value: 90,
    }));
    assert_eq!(
        drain(&sink),
        vec![
            (1, 9, 60, 80),
            (1, 9, 60, 80),
            (1, 9, 60, 70),
            (2, 9, 60, 0),
            (3, 9, 7, 90)
        ]
    );
    drop(set);
    drain(&sink);
    let service = AudioService::open().unwrap();
    let result = service
        .restore_output(config.clone())
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert!(result.active && result.faulted);
    assert_eq!(
        result.connected,
        std::collections::BTreeSet::from([name.clone()])
    );
    service.start(0, 62, 64);
    service.controller(0, 7, 91);
    let result = service
        .set_output(config.clone())
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert!(result.active && result.faulted && result.save_allowed);
    assert_eq!(drain(&sink), vec![(1, 9, 62, 64), (3, 9, 7, 91)]);
    let mut retry = config.clone();
    retry.enable_focus(missing.clone()).unwrap();
    assert!(
        service
            .set_output(retry.clone())
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .is_err()
    );
    assert!(drain(&sink).is_empty());
    let recovered =
        test_sink(missing.strip_suffix(" / Sink").unwrap(), "Sink").expect("recovered ALSA client");
    let result = service
        .set_output(retry)
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert!(result.active && !result.faulted && result.save_allowed);
    assert_eq!(result.connected.len(), 2);
    assert!(drain(&sink).is_empty(), "recovery reset healthy peer");
    assert_eq!(
        drain(&recovered),
        vec![(3, 0, 7, 91), (1, 0, 62, 64)],
        "new output must restore controller and held voice once"
    );
    service.stop(0, 62);
    assert!(
        service
            .set_output(config.clone())
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap()
            .active
    );
    assert_eq!(drain(&recovered), vec![(2, 0, 62, 0)]);
    config.disable_device(&missing).unwrap();
    let result = service
        .set_output(config.clone())
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert!(result.active && !result.faulted && result.save_allowed);
    assert_eq!(drain(&sink), vec![(2, 9, 62, 0)]);
    // Idle disconnect is reported even without a subsequent note.
    drop(sink);
    let mut fault = None;
    assert!(wait_until(Duration::from_secs(3), || {
        fault = service.take_output_fault();
        fault.is_some()
    }));
    let (_, active, connected) = fault.unwrap();
    assert!(!active && connected.is_empty());
    eprintln!("ALSA forced channel, logical ownership, partial startup and idle disconnect: PASS");
}

#[test]
fn simultaneous_external_outputs_keep_independent_groups_and_faults() {
    use alsa::seq::{EvCtrl, EvNote, EventType, Seq};
    let an = format!("OSYN multi A {}", std::process::id());
    let bn = format!("OSYN multi B {}", std::process::id());
    let Some(a) = test_sink(&an, "Sink") else {
        eprintln!("SKIP: ALSA sequencer unavailable");
        return;
    };
    let b = test_sink(&bn, "Sink").expect("second ALSA client");
    let an = format!("{an} / Sink");
    let bn = format!("{bn} / Sink");
    let mut cfg = midi_output::Settings::default();
    cfg.enable_focus(an.clone()).unwrap();
    cfg.velocity_percent = 150;
    cfg.percussion = false;
    cfg.metronome = false;
    cfg.enable_focus(bn.clone()).unwrap();
    cfg.velocity_percent = 50;
    cfg.user_notes = false;
    cfg.background_notes = false;
    let drain = |seq: &Seq| {
        let mut events = Vec::new();
        let mut input = seq.input();
        while let Ok(e) = input.event_input() {
            match e.get_type() {
                EventType::Noteon | EventType::Noteoff => {
                    let n = e.get_data::<EvNote>().unwrap();
                    events.push((
                        if e.get_type() == EventType::Noteon {
                            1
                        } else {
                            2
                        },
                        n.channel,
                        n.note,
                        n.velocity,
                    ));
                }
                EventType::Controller => {
                    let c = e.get_data::<EvCtrl>().unwrap();
                    events.push((3, c.channel, c.param as u8, c.value as u8));
                }
                EventType::PortSubscribed | EventType::PortUnsubscribed => {}
                kind => panic!("unexpected {kind:?}"),
            }
        }
        events
    };
    // The actual timeline routing helper must filter each output,
    // including commands; not merely test whether *any* accepts a lane.
    let mut set = Some(midi_output::OutputSet::prepare(&cfg, None).unwrap());
    let mut events = Vec::new();
    for channel in [0, 9] {
        events.push(Action::Command(crate::midi::Command::Controller {
            channel,
            controller: 7,
            value: 90,
        }));
        events.push(Action::NoteOn {
            channel,
            pitch: 60,
            velocity: 40,
        });
        events.push(Action::NoteOff { channel, pitch: 60 });
    }
    emit(None, &mut set, false, events, true);
    assert_eq!(
        drain(&a),
        vec![(3, 0, 7, 90), (1, 0, 60, 123), (2, 0, 60, 0)]
    );
    assert_eq!(
        drain(&b),
        vec![(3, 9, 7, 90), (1, 9, 60, 20), (2, 9, 60, 0)]
    );
    let out = set.as_mut().unwrap();
    out.aux_on(midi_output::AuxSource::Metronome, 9, 75, 40);
    out.aux_off(midi_output::AuxSource::Metronome, 9, 75);
    assert!(drain(&a).is_empty());
    assert_eq!(drain(&b), vec![(1, 9, 75, 20), (2, 9, 75, 0)]);
    drop(set);
    drain(&a);
    drain(&b);

    // Through the real audio worker, focus changes and an unrelated
    // reconfiguration must preserve the other endpoint's live voice.
    let service = AudioService::open().unwrap();
    let apply = |config: &midi_output::Settings| {
        service
            .set_output(config.clone())
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
    };
    assert!(apply(&cfg).unwrap().active);
    service.start(0, 62, 40);
    service.controller(0, 7, 91);
    assert!(apply(&cfg).unwrap().active); // FIFO barrier, no reconfiguration.
    assert_eq!(drain(&a), vec![(1, 0, 62, 123), (3, 0, 7, 91)]);
    assert!(drain(&b).is_empty());
    cfg.enable_focus(an.clone()).unwrap();
    assert!(apply(&cfg).unwrap().active);
    assert!(drain(&a).is_empty() && drain(&b).is_empty());
    service
        .test_midi()
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert_eq!(drain(&a), vec![(1, 0, 72, 127)]);
    assert!(drain(&b).is_empty());
    cfg.enable_focus(bn.clone()).unwrap();
    cfg.velocity_percent = 60;
    assert!(apply(&cfg).unwrap().active);
    assert!(drain(&a).is_empty(), "unchanged output was reset");
    drain(&b);
    let mut invalid = cfg.clone();
    invalid
        .enable_focus("OSYN absent virtual output".into())
        .unwrap();
    assert!(apply(&invalid).is_err());
    assert!(drain(&a).is_empty() && drain(&b).is_empty());
    service.stop(0, 62);
    assert!(apply(&cfg).unwrap().active);
    assert!(drain(&a).contains(&(2, 0, 62, 0)));
    // Disconnect B; A must still accept notes and remain active.
    drop(b);
    service
        .test_midi()
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap_err();
    let mut fault = None;
    assert!(wait_until(Duration::from_secs(3), || {
        fault = service.take_output_fault();
        fault.is_some()
    }));
    assert!(fault.unwrap().1, "healthy peer incorrectly deactivated");
    service.start(0, 64, 40);
    cfg.enable_focus(an.clone()).unwrap();
    cfg.disable_device(&bn).unwrap();
    let result = apply(&cfg).unwrap();
    assert!(result.active && !result.faulted);
    let notes = drain(&a);
    assert!(notes.contains(&(1, 0, 64, 123)));
    assert!(!notes.iter().any(|e| e.0 == 3 && e.2 == 123));
    service.stop(0, 64);
    assert!(apply(&cfg).unwrap().active);
    assert!(drain(&a).contains(&(2, 0, 64, 0)));
    eprintln!("ALSA simultaneous output routing, focus, fault isolation: PASS");
}

#[test]
fn audit_regression_midi_output_startup_and_test_acknowledgement() {
    let audio = AudioService::open().unwrap();
    let unavailable = midi_output::Settings {
        selected: Some(format!("OSYN nonexistent {}", std::process::id())),
        ..Default::default()
    };
    assert!(
        audio
            .set_output(unavailable)
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .is_err()
    );
    assert!(
        audio
            .test_midi()
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .is_err()
    );
    let disabled = audio
        .set_output(midi_output::Settings::default())
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
        .unwrap();
    assert!(!disabled.active && !disabled.faulted);
    assert!(
        audio
            .test_midi()
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .is_err()
    );
}

#[test]
fn audio_setting_receipts_are_ordered_and_latest_wins() {
    let audio = AudioService::open().unwrap();
    let mut acks = SettingAcks::default();
    acks.request(Some(&audio), Setting::SysEx(true));
    acks.request(Some(&audio), Setting::SysEx(false));
    acks.request(Some(&audio), Setting::BankSelect(true));
    let end = Instant::now() + Duration::from_secs(5);
    while acks.pending.iter().any(Option::is_some) {
        assert!(Instant::now() < end);
        for result in acks.poll() {
            assert!(result.is_ok());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(acks.suffix(Setting::SysEx(false)), "");
    assert_ne!(acks.suffix(Setting::SysEx(true)), "");
    assert_eq!(acks.suffix(Setting::BankSelect(true)), "");
    assert!(
        audio
            .setting(Setting::Gain(f64::NAN))
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .is_err()
    );
    acks.request(None, Setting::SysEx(true));
    assert_ne!(acks.suffix(Setting::SysEx(true)), "");
}
#[test]
fn audit_regression_audio_queue_saturation_stops_instead_of_losing_note_off() {
    let (sender, rx) = mpsc::sync_channel(1);
    let mailbox = Arc::new(MailboxState::default());
    let service = AudioService {
        sender,
        mailbox: Arc::clone(&mailbox),
        position: Arc::new(AtomicU64::new(0)),
        metronome_pulses: Arc::new(AtomicU64::new(0)),
        thread: None,
        status: String::new(),
        initial_soundfont: None,
        initial_gain: None,
    };
    service.send(Request::NoteOn(0, 60, 80));
    assert!(!mailbox.failed.load(Ordering::Acquire));
    assert!(mailbox.bytes.load(Ordering::Acquire) > 0);
    service.send(Request::NoteOff(0, 60));
    assert!(mailbox.failed.load(Ordering::Acquire));
    assert!(mailbox.stopping.load(Ordering::Acquire));
    assert!(matches!(
        rx.try_recv().unwrap().into_request(),
        Request::NoteOn(0, 60, 80)
    ));
    assert_eq!(mailbox.bytes.load(Ordering::Acquire), 0);
    service.send(Request::NoteOn(0, 62, 80));
    assert!(rx.try_recv().is_err());
    assert!(mailbox.reserve(MAX_PENDING_BYTES));
    assert!(!mailbox.reserve(1));
    mailbox.bytes.store(0, Ordering::Release);
}

#[derive(Default)]
struct RecordingOutput(Vec<Action>, Option<bool>);
impl MidiSink for RecordingOutput {
    fn reset(&mut self, bank_select: bool) {
        self.0.push(Action::Reset);
        self.1 = Some(bank_select);
    }
    fn note_on(&mut self, c: u8, p: u8, v: u8) {
        self.0.push(Action::NoteOn {
            channel: c,
            pitch: p,
            velocity: v,
        });
    }
    fn note_off(&mut self, c: u8, p: u8) {
        self.0.push(Action::NoteOff {
            channel: c,
            pitch: p,
        });
    }
    fn program(&mut self, c: u8, p: u8) {
        self.0.push(Action::Command(crate::midi::Command::Program {
            channel: c,
            program: p,
        }));
    }
    fn controller(&mut self, c: u8, n: u8, v: u8) {
        self.0
            .push(Action::Command(crate::midi::Command::Controller {
                channel: c,
                controller: n,
                value: v,
            }));
    }
    fn bend(&mut self, c: u8, v: i16) {
        self.0
            .push(Action::Command(crate::midi::Command::PitchBend {
                channel: c,
                value: v,
            }));
    }
    fn key_pressure(&mut self, c: u8, key: u8, value: u8) {
        self.0
            .push(Action::Command(crate::midi::Command::KeyPressure {
                channel: c,
                key,
                value,
            }));
    }
    fn channel_pressure(&mut self, c: u8, value: u8) {
        self.0
            .push(Action::Command(crate::midi::Command::ChannelPressure {
                channel: c,
                value,
            }));
    }
    fn sysex(&mut self, status: u8, data: &[u8]) {
        self.0
            .push(Action::Command(crate::midi::Command::SystemExclusive {
                status,
                data: data.to_vec(),
            }));
    }
}
#[test]
fn reset_patch_selectors_clear_melodic_banks_but_keep_percussion_bank() {
    use crate::midi::Command;
    let mut output = RecordingOutput::default();
    reset_external_patch(&mut output, 2, true);
    assert_eq!(
        output.0,
        [
            Action::Command(Command::Controller {
                channel: 2,
                controller: 0,
                value: 0,
            }),
            Action::Command(Command::Controller {
                channel: 2,
                controller: 32,
                value: 0,
            }),
            Action::Command(Command::Program {
                channel: 2,
                program: 0,
            }),
            Action::Command(Command::PitchBend {
                channel: 2,
                value: 0,
            }),
        ]
    );

    output.0.clear();
    reset_external_patch(&mut output, 9, true);
    assert_eq!(
        output.0,
        [
            Action::Command(Command::Program {
                channel: 9,
                program: 0,
            }),
            Action::Command(Command::PitchBend {
                channel: 9,
                value: 0,
            }),
        ],
        "Do not replace the external percussion bank while resetting melodic patches"
    );

    output.0.clear();
    reset_external_patch(&mut output, 2, false);
    assert_eq!(
        output.0,
        [
            Action::Command(Command::Program {
                channel: 2,
                program: 0,
            }),
            Action::Command(Command::PitchBend {
                channel: 2,
                value: 0,
            }),
        ],
        "The bank-select preference also gates reset CC0/CC32 on external outputs"
    );
}

#[test]
fn timeline_reset_honors_external_bank_select_preference() {
    for bank_select in [false, true] {
        let mut output = Some(RecordingOutput::default());
        emit_midi_with_preferences(
            None,
            &mut output,
            false,
            vec![Action::Reset],
            false,
            MidiPermissions {
                bank_select,
                ..ALL_MIDI_PERMISSIONS
            },
        );
        let output = output.unwrap();
        assert_eq!(output.0, [Action::Reset]);
        assert_eq!(output.1, Some(bank_select));
    }
}

#[test]
fn midi_seek_sustain_restoration_respects_play_pause_and_pedal_up() {
    use crate::midi::{Command, Note, TimedCommand};
    let song = Song {
        name: "sustain seek".into(),
        metadata: Vec::new(),
        duration: 3.,
        ppq: 480,
        tracks: 1,
        notes: vec![Note {
            source_order: None,
            start: 0.2,
            end: 0.5,
            pitch: 60,
            velocity: 90,
            channel: 0,
            track: 0,
        }],
        commands: vec![
            TimedCommand {
                source_order: None,
                at: 0.1,
                track: 0,
                command: Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127,
                },
            },
            TimedCommand {
                source_order: None,
                at: 2.,
                track: 0,
                command: Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 0,
                },
            },
        ],
    };
    let mut line = Timeline::new(&song);
    let mut external = Some(RecordingOutput::default());
    emit(None, &mut external, false, line.seek(1.), false);
    let paused = &external.as_ref().unwrap().0;
    assert_eq!(paused.len(), 2, "Paused seeks restore controls, not voices");
    assert!(matches!(paused[0], Action::Reset));
    let mut audible = Some(RecordingOutput::default());
    emit(None, &mut audible, false, line.seek(1.), true);
    assert_eq!(
        &audible.as_ref().unwrap().0[2..],
        &[
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90
            },
            Action::NoteOff {
                channel: 0,
                pitch: 60
            },
        ],
        "A playing seek must recreate the pedal-held voice on external MIDI"
    );
    emit(None, &mut audible, false, line.advance(2.), true);
    assert!(matches!(
        audible.as_ref().unwrap().0.last(),
        Some(Action::Command(Command::Controller {
            controller: 64,
            value: 0,
            ..
        }))
    ));
}

#[test]
fn seek_patch_reconstruction_is_audible_only_not_sent_during_pause() {
    use crate::midi::{Command, Note, TimedCommand};
    let song = Song {
        name: "patch seek".into(),
        metadata: Vec::new(),
        duration: 2.,
        ppq: 480,
        tracks: 1,
        notes: vec![Note {
            source_order: None,
            start: 0.2,
            end: 1.5,
            channel: 0,
            pitch: 60,
            velocity: 90,
            track: 0,
        }],
        commands: vec![
            TimedCommand {
                at: 0.,
                track: 0,
                source_order: None,
                command: Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 2,
                },
            },
            TimedCommand {
                at: 0.,
                track: 0,
                source_order: None,
                command: Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 7,
                },
            },
            TimedCommand {
                at: 0.,
                track: 0,
                source_order: None,
                command: Command::Program {
                    channel: 0,
                    program: 10,
                },
            },
            TimedCommand {
                at: 0.8,
                track: 0,
                source_order: None,
                command: Command::Program {
                    channel: 0,
                    program: 40,
                },
            },
            TimedCommand {
                at: 0.8,
                track: 0,
                source_order: None,
                command: Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 3,
                },
            },
            TimedCommand {
                at: 0.8,
                track: 0,
                source_order: None,
                command: Command::Controller {
                    channel: 0,
                    controller: 32,
                    value: 4,
                },
            },
        ],
    };
    let mut timeline = Timeline::new(&song);
    let actions = timeline.seek(1.);
    let mut audible = Some(RecordingOutput::default());
    emit(None, &mut audible, false, actions.clone(), true);
    assert_eq!(
        audible.unwrap().0,
        vec![
            Action::Reset,
            Action::Command(Command::Controller {
                channel: 0,
                controller: 0,
                value: 2
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 32,
                value: 7
            }),
            Action::Command(Command::Program {
                channel: 0,
                program: 10
            }),
            Action::Command(Command::Program {
                channel: 0,
                program: 40
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 0,
                value: 3
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 32,
                value: 4
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 0,
                value: 2
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 32,
                value: 7
            }),
            Action::Command(Command::Program {
                channel: 0,
                program: 10
            }),
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90
            },
            Action::Command(Command::Program {
                channel: 0,
                program: 40
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 0,
                value: 3
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 32,
                value: 4
            }),
        ]
    );
    let mut paused = Some(RecordingOutput::default());
    emit(None, &mut paused, false, actions, false);
    assert_eq!(
        paused.unwrap().0,
        vec![
            Action::Reset,
            Action::Command(Command::Controller {
                channel: 0,
                controller: 0,
                value: 2
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 32,
                value: 7
            }),
            Action::Command(Command::Program {
                channel: 0,
                program: 10
            }),
            Action::Command(Command::Program {
                channel: 0,
                program: 40
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 0,
                value: 3
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 32,
                value: 4
            }),
        ],
        "A paused seek must not briefly switch MIDI patches just to rebuild silent voices"
    );
}

#[test]
fn external_seek_after_note_overlap_uses_surviving_velocity() {
    use crate::midi::Note;
    let long = Note {
        source_order: None,
        velocity: 111,
        start: 0.,
        end: 3.,
        channel: 2,
        pitch: 64,
        track: 0,
    };
    let short = Note {
        velocity: 25,
        start: 1.,
        end: 2.,
        ..long.clone()
    };
    let song = Song {
        name: "overlap".into(),
        metadata: Vec::new(),
        notes: vec![long, short],
        commands: Vec::new(),
        duration: 3.,
        ppq: 480,
        tracks: 1,
    };
    let mut line = Timeline::new(&song);
    let mut external = Some(RecordingOutput::default());
    emit(None, &mut external, false, line.seek(2.5), true);
    assert_eq!(
        external.as_ref().unwrap().0,
        vec![
            Action::Reset,
            Action::NoteOn {
                channel: 2,
                pitch: 64,
                velocity: 111
            },
        ],
        "External MIDI hotplug or seek must not replay the ended note's velocity"
    );
    emit(None, &mut external, false, line.advance(3.), true);
    assert_eq!(
        external.as_ref().unwrap().0.last(),
        Some(&Action::NoteOff {
            channel: 2,
            pitch: 64
        }),
    );
}

#[test]
fn external_midi_works_without_fluid_synth_or_local_audio() {
    use crate::midi::Command;
    let events = vec![
        Action::Reset,
        Action::Command(Command::SystemExclusive {
            status: 0xf0,
            data: vec![0x7e, 0x7f, 0x09, 0x01, 0xf7],
        }),
        Action::Command(Command::Controller {
            channel: 3,
            controller: 0,
            value: 2,
        }),
        Action::Command(Command::Controller {
            channel: 3,
            controller: 32,
            value: 1,
        }),
        Action::Command(Command::Program {
            channel: 3,
            program: 17,
        }),
        Action::Command(Command::Controller {
            channel: 3,
            controller: 64,
            value: 127,
        }),
        Action::Command(Command::PitchBend {
            channel: 3,
            value: 1234,
        }),
        Action::Command(Command::KeyPressure {
            channel: 3,
            key: 64,
            value: 73,
        }),
        Action::Command(Command::ChannelPressure {
            channel: 3,
            value: 84,
        }),
        Action::NoteOn {
            channel: 3,
            pitch: 64,
            velocity: 90,
        },
        Action::NoteOff {
            channel: 3,
            pitch: 64,
        },
    ];
    let mut external = Some(RecordingOutput::default());
    // Reproduces the audio worker's case when Synth::open() fails:
    // no local engine exists, but a valid ALSA destination is selected.
    emit(None, &mut external, true, events.clone(), true);
    assert_eq!(external.unwrap().0, events);
    let mut filtered = Some(RecordingOutput::default());
    emit_midi_with_preferences(
        None,
        &mut filtered,
        false,
        events.clone(),
        true,
        MidiPermissions {
            sysex: false,
            bank_select: true,
            program_change: true,

            program_override_mask: 0,
        },
    );
    assert_eq!(
        filtered.unwrap().0,
        events
            .iter()
            .filter(|action| !matches!(action, Action::Command(Command::SystemExclusive { .. })))
            .cloned()
            .collect::<Vec<_>>(),
        "Disabling SysEx must preserve all other MIDI traffic"
    );
    let mut filtered = Some(RecordingOutput::default());
    emit_midi_with_preferences(
        None,
        &mut filtered,
        false,
        events.clone(),
        true,
        MidiPermissions {
            sysex: true,
            bank_select: false,
            program_change: true,

            program_override_mask: 0,
        },
    );
    assert_eq!(
        filtered.unwrap().0,
        events
            .iter()
            .filter(|action| !matches!(
                action,
                Action::Command(Command::Controller {
                    controller: 0 | 32,
                    ..
                })
            ))
            .cloned()
            .collect::<Vec<_>>(),
        "Disabling bank select must preserve SysEx and other MIDI traffic"
    );
    let mut external = Some(RecordingOutput::default());
    emit(None, &mut external, false, events.clone(), true);
    assert_eq!(
        external.unwrap().0,
        events,
        "Disabling local audio must never silence an external piano"
    );
    let mut external = Some(RecordingOutput::default());
    emit(None, &mut external, false, events, false);
    assert_eq!(
        external.unwrap().0,
        vec![
            Action::Reset,
            Action::Command(Command::SystemExclusive {
                status: 0xf0,
                data: vec![0x7e, 0x7f, 0x09, 0x01, 0xf7],
            }),
            Action::Command(Command::Controller {
                channel: 3,
                controller: 0,
                value: 2,
            }),
            Action::Command(Command::Controller {
                channel: 3,
                controller: 32,
                value: 1,
            }),
            Action::Command(Command::Program {
                channel: 3,
                program: 17
            }),
            Action::Command(Command::Controller {
                channel: 3,
                controller: 64,
                value: 127
            }),
            Action::Command(Command::PitchBend {
                channel: 3,
                value: 1234
            }),
            Action::Command(Command::KeyPressure {
                channel: 3,
                key: 64,
                value: 73
            }),
            Action::Command(Command::ChannelPressure {
                channel: 3,
                value: 84
            })
        ],
        "Seeking while paused restores external MIDI state but not notes"
    );
}

#[test]
fn disabled_bank_select_drops_historical_and_temporary_bank_events() {
    use crate::midi::Command;
    let events = vec![
        Action::RestoreBank {
            channel: 2,
            msb: 4,
            lsb: 8,
        },
        Action::RestoreProgram {
            channel: 2,
            program: 40,
        },
        Action::Command(Command::Controller {
            channel: 2,
            controller: 0,
            value: 4,
        }),
        Action::Command(Command::Controller {
            channel: 2,
            controller: 32,
            value: 8,
        }),
        Action::Command(Command::Controller {
            channel: 2,
            controller: 64,
            value: 127,
        }),
        Action::NoteOn {
            channel: 2,
            pitch: 60,
            velocity: 90,
        },
    ];
    let mut external = Some(RecordingOutput::default());
    emit_midi_with_preferences(
        None,
        &mut external,
        false,
        events,
        true,
        MidiPermissions {
            sysex: true,
            bank_select: false,
            program_change: true,

            program_override_mask: 0,
        },
    );
    assert_eq!(
        external.unwrap().0,
        vec![
            Action::Command(Command::Program {
                channel: 2,
                program: 40,
            }),
            Action::Command(Command::Controller {
                channel: 2,
                controller: 64,
                value: 127,
            }),
            Action::NoteOn {
                channel: 2,
                pitch: 60,
                velocity: 90,
            },
        ],
        "Bank Select filtering must cover seek restoration but keep the active program and pedal"
    );
}

#[test]
fn disabled_program_change_filters_song_and_seek_programs_only() {
    use crate::midi::Command;
    let events = vec![
        Action::RestoreProgram {
            channel: 2,
            program: 40,
        },
        Action::Command(Command::Program {
            channel: 2,
            program: 55,
        }),
        Action::Command(Command::Controller {
            channel: 2,
            controller: 64,
            value: 127,
        }),
        Action::NoteOn {
            channel: 2,
            pitch: 60,
            velocity: 90,
        },
    ];
    let mut external = Some(RecordingOutput::default());
    emit_midi_with_preferences(
        None,
        &mut external,
        false,
        events.clone(),
        true,
        MidiPermissions {
            sysex: true,
            bank_select: true,
            program_change: false,

            program_override_mask: 0,
        },
    );
    assert_eq!(
        external.unwrap().0,
        vec![
            Action::Command(Command::Controller {
                channel: 2,
                controller: 64,
                value: 127,
            }),
            Action::NoteOn {
                channel: 2,
                pitch: 60,
                velocity: 90,
            },
        ],
        "ProgramChange filtering must cover historical and temporary changes without muting notes or controllers"
    );
    let mut external = Some(RecordingOutput::default());
    emit_midi_with_preferences(
        None,
        &mut external,
        false,
        events,
        true,
        ALL_MIDI_PERMISSIONS,
    );
    assert_eq!(external.unwrap().0.len(), 4);
}

#[test]
fn program_change_filter_allows_only_routed_user_override_channels() {
    use crate::midi::Command;
    let events = vec![
        Action::Command(Command::Program {
            channel: 0,
            program: 12,
        }),
        Action::RestoreProgram {
            channel: 2,
            program: 40,
        },
        Action::Command(Command::Program {
            channel: 2,
            program: 40,
        }),
    ];
    let mut external = Some(RecordingOutput::default());
    emit_midi_with_preferences(
        None,
        &mut external,
        false,
        events,
        true,
        MidiPermissions {
            sysex: true,
            bank_select: true,
            program_change: false,
            program_override_mask: 1 << 2,
        },
    );
    assert_eq!(
        external.unwrap().0,
        [
            Action::Command(Command::Program {
                channel: 2,
                program: 40,
            }),
            Action::Command(Command::Program {
                channel: 2,
                program: 40,
            }),
        ]
    );
}

#[test]
fn between_screen_channel_resets_send_selected_controls_to_all_sixteen_channels() {
    use crate::midi::Command;
    let mut external = Some(RecordingOutput::default());
    reset_external_channel_controls(&mut external, true, false, false, false, false);
    let actions = external.unwrap().0;
    assert_eq!(actions.len(), 32);
    for (channel, pair) in actions.as_chunks::<2>().0.iter().enumerate() {
        assert_eq!(
            *pair,
            [
                Action::Command(Command::Controller {
                    channel: channel as u8,
                    controller: 0,
                    value: 0,
                }),
                Action::Command(Command::Controller {
                    channel: channel as u8,
                    controller: 32,
                    value: 0,
                }),
            ]
        );
    }
    let mut disabled = Some(RecordingOutput::default());
    reset_external_channel_controls(&mut disabled, false, false, false, false, false);
    assert!(disabled.unwrap().0.is_empty());
    let mut volume = Some(RecordingOutput::default());
    reset_external_channel_controls(&mut volume, false, true, false, false, false);
    let actions = volume.unwrap().0;
    assert_eq!(actions.len(), 64);
    for (channel, group) in actions.as_chunks::<4>().0.iter().enumerate() {
        for (a, (controller, value)) in group.iter().zip([(7, 100), (39, 0), (11, 127), (43, 127)])
        {
            assert_eq!(
                *a,
                Action::Command(Command::Controller {
                    channel: channel as u8,
                    controller,
                    value
                })
            );
        }
    }
    let mut unavailable = None::<RecordingOutput>;
    reset_external_channel_controls(&mut unavailable, true, true, false, false, false);
    assert!(unavailable.is_none());
    let mut all_sound_off = Some(RecordingOutput::default());
    reset_external_channel_controls(&mut all_sound_off, false, false, true, false, false);
    let actions = all_sound_off.unwrap().0;
    assert_eq!(actions.len(), 48);
    for (channel, triple) in actions.as_chunks::<3>().0.iter().enumerate() {
        assert_eq!(
            *triple,
            [
                Action::Command(Command::Controller {
                    channel: channel as u8,
                    controller: 64,
                    value: 0,
                }),
                Action::Command(Command::Controller {
                    channel: channel as u8,
                    controller: 123,
                    value: 0,
                }),
                Action::Command(Command::Controller {
                    channel: channel as u8,
                    controller: 120,
                    value: 0,
                }),
            ]
        );
    }
    let mut resets = Some(RecordingOutput::default());
    reset_external_channel_controls(&mut resets, false, false, false, true, true);
    let actions = resets.unwrap().0;
    assert_eq!(actions.len(), 2);
    assert_eq!(
        actions,
        [
            Action::Command(Command::SystemExclusive {
                status: 0xf0,
                data: vec![0x7e, 0x7f, 0x09, 0x03, 0xf7],
            }),
            Action::Command(Command::SystemExclusive {
                status: 0xf0,
                data: vec![0x7f, 0x7f, 0x04, 0x01, 0x7f, 0x7f, 0xf7],
            }),
        ]
    );
}

#[test]
fn parsed_smf_bank_select_filter_preserves_program_pedal_and_attack() {
    use crate::midi::{Command, parse};
    // One real SMF track: select bank 1/2, program 5, hold CC64, then
    // attack a note. Delta 480 ends the note after the assertion window.
    let track = [
        0, 0xb0, 0, 1, 0, 0xb0, 32, 2, 0, 0xc0, 5, 0, 0xb0, 64, 127, 0, 0x90, 60, 90, 0x83, 0x60,
        0x80, 60, 0, 0, 0xff, 0x2f, 0,
    ];
    let mut smf = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
    smf.extend_from_slice(&(track.len() as u32).to_be_bytes());
    smf.extend_from_slice(&track);
    let song = parse(&smf, "bank-filter.mid").unwrap();
    let mut timeline = Timeline::new(&song);
    let actions = timeline.advance(0.);
    assert_eq!(
        actions,
        vec![
            Action::Command(Command::Controller {
                channel: 0,
                controller: 0,
                value: 1,
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 32,
                value: 2,
            }),
            Action::Command(Command::Program {
                channel: 0,
                program: 5,
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 64,
                value: 127,
            }),
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90,
            },
        ]
    );
    let mut external = Some(RecordingOutput::default());
    emit_midi_with_preferences(
        None,
        &mut external,
        false,
        actions.clone(),
        true,
        MidiPermissions {
            sysex: true,
            bank_select: false,
            program_change: true,

            program_override_mask: 0,
        },
    );
    assert_eq!(
        external.unwrap().0,
        vec![
            Action::Command(Command::Program {
                channel: 0,
                program: 5,
            }),
            Action::Command(Command::Controller {
                channel: 0,
                controller: 64,
                value: 127,
            }),
            Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90,
            },
        ]
    );
    let mut external = Some(RecordingOutput::default());
    emit_midi_with_preferences(
        None,
        &mut external,
        false,
        actions,
        true,
        ALL_MIDI_PERMISSIONS,
    );
    assert_eq!(external.unwrap().0.len(), 5);
}

#[test]
fn parsed_smf_seek_restoration_obeys_bank_select_filter() {
    use crate::midi::{Command, parse};

    // Select bank 1/2, attack a held note, then select bank 3/4 and a
    // different program while that note remains active. Seeking to 0.75s
    // must recreate the voice with its attack-time patch, restore the
    // current patch, and retain the later selected bank for future events.
    let track = [
        0, 0xb0, 0, 1, 0, 0xb0, 32, 2, 0, 0xc0, 5, 0, 0xb0, 64, 127, 0, 0x90, 60, 90, 0x83, 0x60,
        0xb0, 0, 3, 0, 0xb0, 32, 4, 0, 0xc0, 6, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0,
    ];
    let mut smf = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
    smf.extend_from_slice(&(track.len() as u32).to_be_bytes());
    smf.extend_from_slice(&track);
    let song = parse(&smf, "bank-seek-filter.mid").unwrap();
    let mut timeline = Timeline::new(&song);
    let _ = timeline.advance(0.);
    let actions = timeline.seek(0.75);

    let bank_events = actions
        .iter()
        .filter(|action| {
            matches!(
                action,
                Action::RestoreBank { .. }
                    | Action::Command(Command::Controller {
                        controller: 0 | 32,
                        ..
                    })
            )
        })
        .count();
    assert!(
        bank_events >= 4,
        "seek must restore the attack and current bank state"
    );
    assert!(actions.contains(&Action::NoteOn {
        channel: 0,
        pitch: 60,
        velocity: 90,
    }));
    assert!(actions.contains(&Action::Command(Command::Controller {
        channel: 0,
        controller: 64,
        value: 127,
    })));

    let mut external = Some(RecordingOutput::default());
    emit_midi_with_preferences(
        None,
        &mut external,
        false,
        actions,
        true,
        MidiPermissions {
            sysex: true,
            bank_select: false,
            program_change: true,
            program_override_mask: 0,
        },
    );
    let emitted = external.unwrap().0;
    assert!(emitted.iter().all(|action| !matches!(
        action,
        Action::RestoreBank { .. }
            | Action::Command(Command::Controller {
                controller: 0 | 32,
                ..
            })
    )));
    assert!(emitted.contains(&Action::NoteOn {
        channel: 0,
        pitch: 60,
        velocity: 90,
    }));
    assert!(emitted.contains(&Action::Command(Command::Controller {
        channel: 0,
        controller: 64,
        value: 127,
    })));
}

#[test]
fn parsed_shared_override_keeps_bank_and_program_preferences_independent() {
    use crate::instrument_program;
    use crate::midi::{Command, parse};
    use crate::parts::Part;
    use std::collections::{BTreeMap, BTreeSet};

    let track_a = [
        0, 0xb0, 0, 2, 0, 0xb0, 32, 7, 0, 0xc0, 5, 0, 0x90, 60, 90, 0x83, 0x60, 0x80, 60, 0, 0,
        0xff, 0x2f, 0,
    ];
    let track_b = [0, 0x90, 64, 80, 0x83, 0x60, 0x80, 64, 0, 0, 0xff, 0x2f, 0];
    let mut smf = b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0MTrk".to_vec();
    smf.extend_from_slice(&(track_a.len() as u32).to_be_bytes());
    smf.extend_from_slice(&track_a);
    smf.extend_from_slice(b"MTrk");
    smf.extend_from_slice(&(track_b.len() as u32).to_be_bytes());
    smf.extend_from_slice(&track_b);

    let mut song = parse(&smf, "shared-bank-override.mid").unwrap();
    let part = Part {
        track: 1,
        channel: 0,
    };
    let overrides = BTreeMap::from([(part, 40)]);
    instrument_program::apply_in_place(&mut song, &overrides).unwrap();
    let target = song
        .notes
        .iter()
        .find(|note| note.track == 1)
        .unwrap()
        .channel;
    assert_ne!(target, 0);
    let mut timeline = Timeline::new(&song);
    let actions = timeline.advance(0.);

    for (bank_select, program_change) in [(false, false), (true, false), (false, true)] {
        let mut external = Some(RecordingOutput::default());
        emit_midi_with_preferences(
            None,
            &mut external,
            false,
            actions.clone(),
            true,
            MidiPermissions {
                sysex: true,
                bank_select,
                program_change,
                program_override_mask: 1u16 << target,
            },
        );
        let emitted = external.unwrap().0;
        assert!(
            emitted.iter().any(|action| matches!(action,
                Action::Command(Command::Program { channel, program: 40 }) if *channel == target
            )),
            "the selected replacement program must pass both independent filters"
        );
        let bank_events = emitted
            .iter()
            .filter_map(|action| match action {
                Action::Command(Command::Controller {
                    channel,
                    controller: controller @ (0 | 32),
                    value,
                }) => Some((*channel, *controller, *value)),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        let expected_bank_events = if bank_select {
            BTreeSet::from([(0, 0, 2), (0, 32, 7), (target, 0, 2), (target, 32, 7)])
        } else {
            BTreeSet::new()
        };
        assert_eq!(
            bank_events, expected_bank_events,
            "Bank Select forwarding and channel cloning must follow their own preference"
        );
        assert_eq!(
            emitted.iter().any(|action| matches!(
                action,
                Action::Command(Command::Program {
                    channel: 0,
                    program: 5
                })
            )),
            program_change,
            "the source track program must follow the ProgramChange preference"
        );
        assert!(
            emitted.contains(&Action::NoteOn {
                channel: 0,
                pitch: 60,
                velocity: 90,
            }) && emitted.contains(&Action::NoteOn {
                channel: target,
                pitch: 64,
                velocity: 80,
            }),
            "neither preference may suppress the source or overridden note"
        );
    }
}
#[test]
fn external_native_song_groups_gate_notes_and_commands() {
    use alsa::seq::{EvCtrl, EvNote, EventType};
    let name = format!("OSYN song lanes {}", std::process::id());
    let Some(sink) = test_sink(&name, "Sink") else {
        eprintln!("SKIP: ALSA sequencer unavailable");
        return;
    };
    for (background, percussion, channel) in [(true, false, 2), (false, true, 9)] {
        let mut out = midi_output::Router::open(&midi_output::Settings {
            selected: Some(format!("{name} / Sink")),
            background_notes: background,
            percussion,
            ..Default::default()
        })
        .unwrap();
        let mut events = Vec::new();
        for c in [2, 9] {
            events.push(Action::Command(crate::midi::Command::Controller {
                channel: c,
                controller: 7,
                value: 90,
            }));
            events.push(Action::NoteOn {
                channel: c,
                pitch: 60,
                velocity: 90,
            });
            events.push(Action::NoteOff {
                channel: c,
                pitch: 60,
            });
        }
        emit(None, &mut out, false, events, true);
        let mut actual = Vec::new();
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            let mut input = sink.input();
            match input.event_input() {
                Ok(ev) => match ev.get_type() {
                    EventType::Controller => {
                        let c = ev.get_data::<EvCtrl>().unwrap();
                        actual.push((0, c.channel, c.param as u8, c.value as u8));
                    }
                    EventType::Noteon | EventType::Noteoff => {
                        let n = ev.get_data::<EvNote>().unwrap();
                        actual.push((
                            if ev.get_type() == EventType::Noteon {
                                1
                            } else {
                                2
                            },
                            n.channel,
                            n.note,
                            n.velocity,
                        ));
                    }
                    EventType::PortSubscribed | EventType::PortUnsubscribed => {}
                    _ => panic!("unexpected event: {:?}", ev.get_type()),
                },
                Err(_) => break,
            }
        }
        assert_eq!(
            actual,
            vec![
                (0, channel, 7, 90),
                (1, channel, 60, 90),
                (2, channel, 60, 0)
            ]
        );
        drop(out);
        // Drain cleanup packets before opening the next configuration.
        let mut input = sink.input();
        while input.event_input().is_ok() {}
    }
    eprintln!("ALSA native song groups: PASS");
}

#[test]
fn external_output_connected_mid_song_recovers_instrument_and_held_notes() {
    use crate::midi::{Command, Note, TimedCommand};
    let song = Song {
        name: "hotplug".into(),
        metadata: Vec::new(),
        duration: 3.,
        ppq: 480,
        tracks: 1,
        notes: vec![Note {
            source_order: None,
            start: 0.4,
            end: 2.6,
            pitch: 67,
            velocity: 85,
            channel: 2,
            track: 0,
        }],
        commands: vec![
            TimedCommand {
                source_order: None,
                at: 0.,
                track: 0,
                command: Command::Controller {
                    channel: 2,
                    controller: 0,
                    value: 2,
                },
            },
            TimedCommand {
                source_order: None,
                at: 0.,
                track: 0,
                command: Command::Controller {
                    channel: 2,
                    controller: 32,
                    value: 7,
                },
            },
            TimedCommand {
                source_order: None,
                at: 0.,
                track: 0,
                command: Command::Program {
                    channel: 2,
                    program: 42,
                },
            },
            TimedCommand {
                source_order: None,
                at: 0.8,
                track: 0,
                command: Command::Controller {
                    channel: 2,
                    controller: 7,
                    value: 90,
                },
            },
            TimedCommand {
                source_order: None,
                at: 0.8,
                track: 0,
                command: Command::Controller {
                    channel: 2,
                    controller: 0,
                    value: 3,
                },
            },
            TimedCommand {
                source_order: None,
                at: 0.8,
                track: 0,
                command: Command::Controller {
                    channel: 2,
                    controller: 32,
                    value: 4,
                },
            },
            TimedCommand {
                source_order: None,
                at: 1.2,
                track: 0,
                command: Command::Program {
                    channel: 2,
                    program: 50,
                },
            },
        ],
    };
    let mut line = Timeline::new(&song);
    // Played without hardware output so far; a keyboard is plugged in
    // at 1.5 seconds. Synchronization must not depend on FluidSynth.
    let _ = line.advance(1.5);
    let mut plugged = Some(RecordingOutput::default());
    emit(None, &mut plugged, false, line.seek(1.5), true);
    let result = plugged.as_ref().unwrap().0.clone();
    assert_eq!(
        result,
        vec![
            Action::Reset,
            Action::Command(Command::Controller {
                channel: 2,
                controller: 0,
                value: 2,
            }),
            Action::Command(Command::Controller {
                channel: 2,
                controller: 32,
                value: 7,
            }),
            Action::Command(Command::Program {
                channel: 2,
                program: 42
            }),
            Action::Command(Command::Controller {
                channel: 2,
                controller: 7,
                value: 90
            }),
            Action::Command(Command::Controller {
                channel: 2,
                controller: 0,
                value: 3,
            }),
            Action::Command(Command::Controller {
                channel: 2,
                controller: 32,
                value: 4,
            }),
            Action::Command(Command::Program {
                channel: 2,
                program: 50,
            }),
            Action::Command(Command::Controller {
                channel: 2,
                controller: 0,
                value: 2,
            }),
            Action::Command(Command::Controller {
                channel: 2,
                controller: 32,
                value: 7,
            }),
            Action::Command(Command::Program {
                channel: 2,
                program: 42,
            }),
            Action::NoteOn {
                channel: 2,
                pitch: 67,
                velocity: 85
            },
            Action::Command(Command::Controller {
                channel: 2,
                controller: 0,
                value: 3,
            }),
            Action::Command(Command::Controller {
                channel: 2,
                controller: 32,
                value: 4,
            }),
            Action::Command(Command::Program {
                channel: 2,
                program: 50,
            }),
        ]
    );
    let mut bank_filtered = Some(RecordingOutput::default());
    emit_midi_with_preferences(
        None,
        &mut bank_filtered,
        false,
        line.seek(1.5),
        true,
        MidiPermissions {
            sysex: true,
            bank_select: false,
            program_change: true,

            program_override_mask: 0,
        },
    );
    assert_eq!(
        bank_filtered.unwrap().0,
        vec![
            Action::Reset,
            Action::Command(Command::Program {
                channel: 2,
                program: 42,
            }),
            Action::Command(Command::Controller {
                channel: 2,
                controller: 7,
                value: 90,
            }),
            Action::Command(Command::Program {
                channel: 2,
                program: 50,
            }),
            Action::Command(Command::Program {
                channel: 2,
                program: 42,
            }),
            Action::NoteOn {
                channel: 2,
                pitch: 67,
                velocity: 85,
            },
            Action::Command(Command::Program {
                channel: 2,
                program: 50,
            }),
        ]
    );
    emit(None, &mut plugged, false, line.advance(2.7), true);
    assert_eq!(
        plugged.unwrap().0.last(),
        Some(&Action::NoteOff {
            channel: 2,
            pitch: 67
        })
    );
}
#[test]
fn part_preview_fifo_stop_and_seek_retire_pending_requests() {
    let audio = AudioService::open().unwrap();
    let clip = Song {
        name: "preview probe".into(),
        metadata: vec![],
        notes: vec![crate::midi::Note {
            track: 0,
            channel: 0,
            pitch: 60,
            velocity: 90,
            start: 0.,
            end: 6.,
            source_order: None,
        }],
        commands: vec![],
        duration: 6.,
        ppq: 480,
        tracks: 1,
    };
    let barrier = || {
        let (tx, rx) = mpsc::sync_channel(1);
        audio.send(Request::Barrier(tx));
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
    };
    audio.preview_part(clip.clone(), 0, false);
    audio.stop_part_preview();
    barrier();
    assert!(!audio.part_preview_requested_or_active());
    assert_eq!(
        audio.mailbox.part_preview_pending.load(Ordering::Acquire),
        0
    );
    audio.preview_part(clip.clone(), 0, false);
    barrier();
    assert!(
        audio.part_preview_active(),
        "file audio preview did not start"
    );
    audio.preview_part(clip, 40, false);
    audio.seek(0.);
    barrier();
    assert!(!audio.part_preview_active());
    assert_eq!(
        audio.mailbox.part_preview_pending.load(Ordering::Acquire),
        0
    );
    assert!(!audio.failed());
}
#[test]
fn audit_regression_audio_pause_fifo_barrier() {
    let audio = AudioService::open().unwrap();
    audio.load(
        Song {
            name: "pause probe".into(),
            metadata: vec![],
            notes: vec![],
            commands: vec![],
            duration: 30.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    audio.play();
    assert!(wait_until(Duration::from_secs(3), || audio.position() > 0.03));
    // Enqueue many preceding transport changes, without making GTK
    // synchronously wait for them. The barrier observes the worker,
    // not a screenshot or a fixed sleep before Pause is processed.
    for n in 0..256 {
        audio.seek(1. + f64::from(n) / 1000.);
    }
    audio.pause();
    let (tx, rx) = mpsc::sync_channel(1);
    audio.send(Request::Barrier(tx));
    let paused = rx.recv_timeout(Duration::from_secs(3)).unwrap();
    thread::sleep(Duration::from_millis(120));
    assert_eq!(audio.position(), paused);
    audio.play();
    assert!(wait_until(Duration::from_secs(3), || audio.position() > paused + 0.03));
    audio.pause();
    let (tx, rx) = mpsc::sync_channel(1);
    audio.send(Request::Barrier(tx));
    let paused = rx.recv_timeout(Duration::from_secs(3)).unwrap();
    thread::sleep(Duration::from_millis(120));
    assert_eq!(audio.position(), paused);
}

#[test]
fn audible_replacement_keeps_position_loop_tail_and_metronome() {
    let audio = AudioService::open().unwrap();
    let song = Song {
        name: "replace".into(),
        metadata: vec![],
        notes: vec![],
        commands: vec![],
        duration: 3.,
        ppq: 480,
        tracks: 1,
    };
    let barrier = || {
        let (tx, rx) = mpsc::sync_channel(1);
        audio.send(Request::Barrier(tx));
        rx.recv_timeout(Duration::from_secs(3)).unwrap()
    };
    audio.load(song.clone(), 0);
    let beats = (0..100)
        .map(|i| crate::midi::Beat {
            at: f64::from(i) * 0.02,
            strong: i % 4 == 0,
        })
        .collect::<Vec<_>>();
    audio.metronome_grid(metronome::Grid {
        normal: beats.clone(),
        double: beats,
        count_in_end: 3.,
    });
    audio.metronome_settings(audible_metronome());
    audio.loop_playback(true);
    audio.loop_region(Some((0.6, 0.9)));
    audio.seek(0.71);
    assert!((barrier() - 0.71).abs() < 1e-8);
    audio.replace_audible_song(song.clone(), 0);
    assert!((barrier() - 0.71).abs() < 1e-8, "paused position changed");
    audio.play();
    let pulses = audio.metronome_pulses();
    assert!(wait_until(Duration::from_secs(2), || audio.position() > 0.78));
    audio.replace_audible_song(song.clone(), 0);
    let after = barrier();
    assert!((0.6..=0.9).contains(&after));
    assert!(wait_until(Duration::from_secs(2), || audio.position() < 0.73));
    assert!(audio.metronome_pulses() > pulses, "metronome grid lost");
    audio.loop_playback(false);
    audio.seek(2.6);
    audio.replace_audible_song(song, 0);
    assert!(
        wait_until(Duration::from_secs(2), || audio.position() > 2.8),
        "tail lost or playback stopped"
    );
}

#[test]
fn audio_worker_loops_inside_selected_region_at_double_speed() {
    let audio = AudioService::open().unwrap();
    audio.load(
        Song {
            name: "partial loop".into(),
            metadata: Vec::new(),
            notes: vec![],
            commands: vec![],
            duration: 2.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    audio.loop_playback(true);
    audio.loop_region(Some((0.20, 0.45)));
    audio.seek(0.40);
    audio.speed(2.);
    audio.play();
    assert!(
        wait_until(Duration::from_secs(1), || {
            let position = audio.position();
            (0.19..0.30).contains(&position)
        }),
        "Loop did not return to its start after crossing the end"
    );
    let location = audio.position();
    assert!(
        (0.19..=0.46).contains(&location),
        "Expected a repeated range 0.20..0.45, got {location}"
    );
    audio.pause();
    let stationary = audio.position();
    thread::sleep(Duration::from_millis(40));
    assert!((audio.position() - stationary).abs() < 0.009);
    audio.loop_region(None);
    audio.seek(0.60);
    audio.play();
    thread::sleep(Duration::from_millis(60));
    assert!(
        audio.position() > 0.65,
        "Whole-song playback should resume without a stale loop"
    );
}
#[test]
fn repeat_delay_silences_and_pauses_without_losing_remaining_time() {
    let audio = AudioService::open().unwrap();
    audio.load(
        Song {
            name: "delay".into(),
            metadata: Vec::new(),
            notes: vec![],
            commands: vec![],
            duration: 2.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    audio.loop_delay(1);
    audio.loop_playback(true);
    audio.loop_region(Some((0.2, 0.9)));
    audio.seek(0.84);
    audio.play();
    assert!(
        wait_until(Duration::from_secs(1), || (audio.position() - 0.9).abs()
            < 0.025),
        "Playback did not reach the loop boundary: {}",
        audio.position()
    );
    thread::sleep(Duration::from_millis(170));
    assert!(
        (audio.position() - 0.9).abs() < 0.025,
        "Repeats must not restart before the delay expires"
    );
    audio.pause();
    thread::sleep(Duration::from_millis(120));
    audio.play();
    thread::sleep(Duration::from_millis(190));
    assert!(
        (audio.position() - 0.9).abs() < 0.025,
        "The waiting time must freeze during pause"
    );
    thread::sleep(Duration::from_millis(880));
    assert!(
        (0.2..0.84).contains(&audio.position()),
        "Expected playback to restart after the remaining delay; got {}",
        audio.position()
    );
    audio.pause();
}

fn beats_only(beats: Vec<Beat>) -> metronome::Grid {
    metronome::Grid {
        normal: beats,
        double: Vec::new(),
        count_in_end: f64::INFINITY,
    }
}
fn audible_metronome() -> metronome::Settings {
    metronome::Settings {
        active: true,
        velocity: 100,
        ..metronome::Settings::default()
    }
}
#[test]
fn metronome_clicks_reach_a_virtual_external_midi_output() {
    // Uses only APIs present before and after the 3 November backlog:
    // the real worker, an ALSA capture port and the metronome requests.
    use alsa::seq::{EvNote, EventType};
    let Some(sink) = test_sink("OSYN Metronome sink test", "Clicks") else {
        eprintln!("SKIP: ALSA sequencer unavailable");
        return;
    };
    let audio = AudioService::open().unwrap();
    let opened = audio
        .set_output(midi_output::Settings {
            selected: Some("OSYN Metronome sink test / Clicks".into()),
            local_audio: true,
            ..midi_output::Settings::default()
        })
        .recv_timeout(Duration::from_secs(3));
    assert!(
        matches!(opened, Ok(Ok(_))),
        "virtual output not opened: {opened:?}"
    );
    audio.load(
        Song {
            name: "external metronome".into(),
            metadata: Vec::new(),
            notes: vec![],
            commands: vec![],
            duration: 2.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    audio.metronome_grid(beats_only(vec![
        Beat {
            at: 0.05,
            strong: true,
        },
        Beat {
            at: 0.15,
            strong: false,
        },
        Beat {
            at: 0.25,
            strong: false,
        },
    ]));
    audio.metronome_settings(audible_metronome());
    audio.play();
    let mut clicks = Vec::new();
    let limit = Instant::now() + Duration::from_secs(3);
    while Instant::now() < limit && clicks.len() < 2 {
        let mut input = sink.input();
        match input.event_input() {
            Ok(event) => {
                if event.get_type() == EventType::Noteon
                    && let Some(n) = event.get_data::<EvNote>()
                    && n.velocity > 0
                {
                    clicks.push((n.channel, n.note));
                }
            }
            Err(_) => thread::sleep(Duration::from_millis(5)),
        }
    }
    audio.pause();
    assert!(
        clicks.len() >= 2 && clicks.iter().all(|&(c, n)| c == 9 && (n == 75 || n == 56)),
        "metronome NoteOn on channel 10 expected on the external output, got {clicks:?}"
    );
}
/// Preview sequence: load, seek to the first note while paused, then play. The first attack must
/// reach the external output and pausing must release the held note. Do not seek again after
/// starting playback. Send a warm-up note after Reset to confirm the virtual connection before
/// asserting the first attack.
#[test]
fn preview_sequence_emits_the_first_attack_and_pause_cuts_it() {
    use alsa::seq::{EvNote, EventType};
    let Some(sink) = test_sink("OSYN Preview worker sink", "Notes") else {
        eprintln!("SKIP: ALSA sequencer unavailable");
        return;
    };
    let audio = AudioService::open().unwrap();
    let opened = audio
        .set_output(midi_output::Settings {
            selected: Some("OSYN Preview worker sink / Notes".into()),
            local_audio: true,
            ..midi_output::Settings::default()
        })
        .recv_timeout(Duration::from_secs(3));
    assert!(
        matches!(opened, Ok(Ok(_))),
        "virtual output not opened: {opened:?}"
    );
    let mut events: Vec<(u8, bool)> = Vec::new();
    let pump = |events: &mut Vec<(u8, bool)>, span: Duration| {
        let start = Instant::now();
        while start.elapsed() < span {
            let mut input = sink.input();
            match input.event_input() {
                Ok(event) => {
                    let kind = event.get_type();
                    if matches!(kind, EventType::Noteon | EventType::Noteoff)
                        && let Some(note) = event.get_data::<EvNote>()
                    {
                        let on = kind == EventType::Noteon && note.velocity > 0;
                        events.push((note.note, on));
                    }
                }
                Err(_) => thread::sleep(Duration::from_millis(2)),
            }
        }
    };
    let note = |pitch: u8, start: f64, end: f64| crate::midi::Note {
        pitch,
        velocity: 100,
        channel: 0,
        track: 0,
        start,
        end,
        source_order: None,
    };
    audio.load(
        Song {
            name: "preview".into(),
            metadata: Vec::new(),
            notes: vec![note(60, 0., 3.)],
            commands: vec![],
            duration: 4.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    audio.seek(0.);
    let mut warm = false;
    for _ in 0..5 {
        let _ = audio.test_midi();
        pump(&mut events, Duration::from_millis(400));
        if events.iter().any(|(pitch, on)| *pitch == 72 && *on) {
            warm = true;
            break;
        }
    }
    assert!(warm, "la sortie virtuelle ne recoit aucune note de chauffe");
    events.clear();
    audio.play();
    pump(&mut events, Duration::from_millis(400));
    assert!(
        events.iter().any(|(pitch, on)| *pitch == 60 && *on),
        "le premier clic doit emettre l'attaque de la note tenue : {events:?}"
    );
    events.clear();
    audio.pause();
    pump(&mut events, Duration::from_millis(400));
    assert!(
        events.iter().any(|(pitch, on)| *pitch == 60 && !*on),
        "la pause doit relacher la note tenue : {events:?}"
    );
}
#[test]
fn metronome_keeps_ticking_during_repeat_delay() {
    let audio = AudioService::open().unwrap();
    audio.load(
        Song {
            name: "metronome repeat delay".into(),
            metadata: Vec::new(),
            notes: vec![],
            commands: vec![],
            duration: 2.0,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    audio.metronome_grid(beats_only(
        (0..=40)
            .map(|index| Beat {
                at: f64::from(index) * 0.05,
                strong: index % 4 == 0,
            })
            .collect(),
    ));
    audio.metronome_settings(audible_metronome());
    audio.loop_delay(1);
    audio.loop_playback(true);
    audio.loop_region(Some((0.1, 0.4)));
    audio.seek(0.35);
    audio.play();
    assert!(
        wait_until(Duration::from_secs(1), || (audio.position() - 0.4).abs()
            < 0.02),
        "Playback did not reach the repeat boundary: {}",
        audio.position()
    );
    thread::sleep(Duration::from_millis(80));
    let before_delay_ticks = audio.metronome_pulses();
    thread::sleep(Duration::from_millis(220));
    assert!(
        audio.metronome_pulses() > before_delay_ticks,
        "metronome did not emit during the frozen repeat delay"
    );
    audio.pause();
}

#[test]
fn seeking_cancels_pending_loop_delay() {
    let audio = AudioService::open().unwrap();
    audio.load(
        Song {
            name: "delay seek".into(),
            metadata: Vec::new(),
            notes: vec![],
            commands: vec![],
            duration: 2.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    audio.loop_delay(2);
    audio.loop_playback(true);
    audio.loop_region(Some((0.2, 1.0)));
    audio.seek(0.95);
    audio.play();
    assert!(
        wait_until(Duration::from_secs(3), || (audio.position() - 1.).abs()
            < 0.03),
        "Playback did not reach the pending loop boundary: {}",
        audio.position()
    );
    assert!((audio.position() - 1.).abs() < 0.03);
    audio.seek(0.3);
    assert!(
        wait_until(Duration::from_millis(500), || {
            (0.39..0.58).contains(&audio.position())
        }),
        "Seek must leave repeat wait immediately, got {}",
        audio.position()
    );
    assert!(
        (0.39..0.58).contains(&audio.position()),
        "Seek must leave repeat wait immediately, got {}",
        audio.position()
    );
    audio.loop_playback(false);
    audio.pause();
}
#[test]
fn metronome_stays_on_audio_clock_across_pause_seek_and_speed() {
    let audio = AudioService::open().unwrap();
    audio.load(
        Song {
            name: "metronome".into(),
            metadata: Vec::new(),
            notes: vec![],
            commands: vec![],
            duration: 2.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    audio.metronome_grid(beats_only(vec![
        Beat {
            at: 0.,
            strong: true,
        },
        Beat {
            at: 0.06,
            strong: false,
        },
        Beat {
            at: 0.12,
            strong: false,
        },
        Beat {
            at: 0.18,
            strong: true,
        },
        Beat {
            at: 0.40,
            strong: false,
        },
    ]));
    audio.metronome_settings(audible_metronome());
    audio.play();
    assert!(
        wait_until(Duration::from_secs(1), || audio.metronome_pulses() >= 2),
        "Audio clock did not emit two metronome beats"
    );
    assert!(audio.metronome_pulses() >= 2);
    audio.pause();
    thread::sleep(Duration::from_millis(35));
    let frozen = audio.metronome_pulses();
    thread::sleep(Duration::from_millis(65));
    assert_eq!(
        audio.metronome_pulses(),
        frozen,
        "paused audio must not continue sounding the metronome"
    );
    audio.seek(0.18);
    audio.speed(2.);
    audio.play();
    thread::sleep(Duration::from_millis(160));
    assert!(audio.metronome_pulses() > frozen);
    audio.metronome_settings(metronome::Settings::default());
    thread::sleep(Duration::from_millis(25));
    let disabled = audio.metronome_pulses();
    thread::sleep(Duration::from_millis(120));
    assert_eq!(audio.metronome_pulses(), disabled);
}

#[test]
fn prepared_frames_survive_audio_worker_transitions() {
    fn prepared(audio: &AudioService) -> bool {
        let (tx, rx) = mpsc::sync_channel(1);
        audio.send(Request::PreparedFramesSnapshot(tx));
        rx.recv_timeout(Duration::from_secs(2)).unwrap()
    }
    let audio = AudioService::open().unwrap();
    let song = Song {
        name: "Prepared transport".into(),
        metadata: vec![],
        notes: vec![crate::midi::Note {
            source_order: Some((0, Some(1))),
            pitch: 60,
            velocity: 90,
            channel: 0,
            track: 0,
            start: 1.,
            end: 2.,
        }],
        commands: vec![],
        duration: 8.,
        ppq: 480,
        tracks: 1,
    };
    audio.load_projection(song.clone(), 0, true);
    assert!(prepared(&audio));
    audio.seek(0.5);
    audio.pause();
    assert!(prepared(&audio));
    audio.accompany_with_projection(0, 0., 3., (song.clone(), 0, false));
    assert!(!prepared(&audio));
    audio.finish_accompaniment();
    assert!(prepared(&audio));
    audio.rhythm_start_projection(0, 0., 3., Some((song.clone(), 0, true)));
    assert!(prepared(&audio));
    audio.replace_projection(song.clone(), 0, false); // rejected while active
    assert!(prepared(&audio));
    audio.all_off();
    assert!(prepared(&audio));
    audio.replace_projection(song.clone(), 1, true); // GM override refuses native order
    assert!(!prepared(&audio));
    audio.load(song, 0); // ordinary source, no inferred provenance
    assert!(!prepared(&audio));
}

#[test]
fn backing_transitions_restore_loaded_mask_and_isolate_active_channels() {
    fn snapshot(audio: &AudioService) -> (TransportMode, u16, Option<u8>) {
        let (tx, rx) = mpsc::sync_channel(1);
        audio.send(Request::TransportSnapshot(tx));
        rx.recv_timeout(Duration::from_secs(2)).unwrap()
    }
    let service = AudioService::open().unwrap();
    let song = Song {
        name: "Transport mode test".into(),
        metadata: vec![],
        notes: vec![crate::midi::Note {
            source_order: None,
            pitch: 60,
            velocity: 90,
            channel: 0,
            track: 0,
            start: 0.,
            end: 4.,
        }],
        commands: vec![],
        duration: 8.,
        ppq: 480,
        tracks: 1,
    };
    let mut backing = song.clone();
    backing.notes[0].channel = 15;
    let normal = (TransportMode::Normal, 1, Some(15));
    let rhythm = (
        TransportMode::Rhythm {
            end: 7.,
            mask: 1 << 15,
        },
        1 << 15,
        Some(14),
    );
    // The backing has a different channel allocation and a different
    // permission mask. Neither must leak into normal playback.
    let accompany = (
        TransportMode::Accompany {
            end: 5.,
            mask: 1 << 15,
        },
        1 << 15,
        Some(14),
    );
    service.load(song.clone(), 1);
    assert_eq!(snapshot(&service), normal);
    service.rhythm_start_to(0, 0., 7., Some((backing.clone(), 1 << 15)));
    assert_eq!(snapshot(&service), rhythm);
    service.pause();
    service.seek(1.);
    assert_eq!(snapshot(&service), rhythm);
    service.accompany_with_backing(0, 1., 5., (backing.clone(), 1 << 15));
    assert_eq!(snapshot(&service), accompany);
    service.rhythm_stop(); // obsolete stop for the previous mode
    assert_eq!(snapshot(&service), accompany);
    service.finish_accompaniment();
    assert_eq!(snapshot(&service), normal);

    service.accompany_with_backing(0, 1., 5., (backing.clone(), 1 << 15));
    service.rhythm_start_to(0, 0., 7., Some((backing.clone(), 1 << 15)));
    service.finish_accompaniment(); // obsolete stop
    assert_eq!(snapshot(&service), rhythm);
    service.rhythm_stop();
    assert_eq!(snapshot(&service), normal);

    service.rhythm_start_to(0, 0., 7., Some((backing.clone(), 1 << 15)));
    service.all_off();
    assert_eq!(snapshot(&service), normal);
    service.accompany_with_backing(0, 0., 5., (backing.clone(), 1 << 15));
    service.all_off();
    assert_eq!(snapshot(&service), normal);
    service.accompany_with_backing(0, 0., 5., (backing, 1 << 15));
    service.replace_audible_song(song.clone(), 2);
    assert_eq!(snapshot(&service), accompany);
    service.load(song, 2);
    assert_eq!(snapshot(&service), (TransportMode::Normal, 2, Some(15)));
}

#[test]
fn rhythm_clock_runs_then_stops_independently() {
    let service = AudioService::open().unwrap();
    let song = Song {
        name: "Rhythm test".into(),
        metadata: Vec::new(),
        notes: vec![
            crate::midi::Note {
                source_order: None,
                pitch: 60,
                velocity: 100,
                channel: 0,
                track: 0,
                start: 0.,
                end: 0.3,
            },
            crate::midi::Note {
                source_order: None,
                pitch: 65,
                velocity: 100,
                channel: 1,
                track: 1,
                start: 0.,
                end: 0.3,
            },
        ],
        commands: vec![],
        duration: 1.,
        ppq: 480,
        tracks: 2,
    };
    service.load(song, 0);
    service.rhythm_start(0, 0.);
    assert!(
        wait_until(Duration::from_secs(1), || service.position() > 0.035),
        "Rhythm audio clock did not advance"
    );
    let moved = service.position();
    assert!(
        moved > 0.035 && moved < 0.35,
        "Unexpected rhythm clock: {moved}"
    );
    service.rhythm_stop();
    thread::sleep(Duration::from_millis(35));
    let stopped = service.position();
    thread::sleep(Duration::from_millis(35));
    assert!((service.position() - stopped).abs() < 0.008);
}
#[test]
fn rhythm_clock_reaches_explicit_tail_beyond_backing_and_loaded_song() {
    let service = AudioService::open().unwrap();
    let song = Song {
        name: "short backing".into(),
        metadata: vec![],
        notes: vec![],
        commands: vec![],
        duration: 0.05,
        ppq: 480,
        tracks: 1,
    };
    service.load(song.clone(), 0);
    service.rhythm_start_to(0, 0., 0.25, Some((song, 0)));
    assert!(wait_until(Duration::from_secs(2), || service.position() == 0.25));
    thread::sleep(Duration::from_millis(35));
    assert_eq!(service.position(), 0.25);
    service.rhythm_stop();
    service.seek(0.);
    service.play();
    assert!(wait_until(Duration::from_secs(1), || service.position() == 0.05));
}
#[test]
fn playback_clock_is_independent_of_gtk_frames() {
    let service = AudioService::open().unwrap();
    let song = Song {
        name: "Timing regression".into(),
        metadata: Vec::new(),
        notes: vec![],
        commands: vec![],
        duration: 2.,
        ppq: 480,
        tracks: 1,
    };
    service.load(song, 0);
    service.play();
    assert!(
        wait_until(Duration::from_secs(1), || service.position() > 0.035),
        "Audio playback clock did not advance"
    );
    let first = service.position();
    assert!(
        first > 0.035 && first < 0.35,
        "Audio clock first position: {first}"
    );
    service.pause();
    thread::sleep(Duration::from_millis(25));
    let paused = service.position();
    thread::sleep(Duration::from_millis(45));
    let still = service.position();
    assert!(
        (paused - still).abs() < 0.008,
        "Pause changed position: {paused} -> {still}"
    );
    service.seek(0.5);
    thread::sleep(Duration::from_millis(18));
    assert!((service.position() - 0.5).abs() < 0.005);
    service.speed(2.);
    service.play();
    thread::sleep(Duration::from_millis(65));
    let fast = service.position();
    assert!(fast > 0.57 && fast < 0.82, "2x playback unexpected: {fast}");
}
#[test]
fn playback_speed_worker_supports_extended_positive_range_and_pause() {
    let service = AudioService::open().unwrap();
    service.load(
        Song {
            name: "Extended speed".into(),
            metadata: vec![],
            notes: vec![],
            commands: vec![],
            duration: 100.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    service.speed(5.);
    service.play();
    assert!(wait_until(Duration::from_secs(1), || service.position() > 0.2));
    let start = Instant::now();
    let from = service.position();
    thread::sleep(Duration::from_millis(150));
    let rate = (service.position() - from) / start.elapsed().as_secs_f64();
    assert!((4.2..5.8).contains(&rate), "5x clock rate {rate}");
    service.pause();
    thread::sleep(Duration::from_millis(30));
    let frozen = service.position();
    thread::sleep(Duration::from_millis(60));
    assert_eq!(service.position(), frozen);
    service.speed(0.05);
    service.play();
    thread::sleep(Duration::from_millis(35));
    let start = Instant::now();
    let from = service.position();
    thread::sleep(Duration::from_millis(180));
    let rate = (service.position() - from) / start.elapsed().as_secs_f64();
    assert!((0.035..0.065).contains(&rate), "5% clock rate {rate}");
}

#[test]
fn audio_worker_nan_seek_preserves_shared_position() {
    let service = AudioService::open().unwrap();
    service.load(
        Song {
            name: "invalid seek".into(),
            metadata: Vec::new(),
            notes: vec![],
            commands: vec![],
            duration: 2.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    service.seek(0.5);
    assert!(
        wait_until(Duration::from_secs(3), || {
            (service.position() - 0.5).abs() < 0.005
        }),
        "Audio worker did not apply seek to 0.5s; position={}",
        service.position()
    );

    service.seek(f64::NAN);
    thread::sleep(Duration::from_millis(30));
    let position = service.position();
    assert!(
        (position - 0.5).abs() < 0.005,
        "NaN seek corrupted the shared audio clock: {position}"
    );
}
#[test]
fn audio_worker_nan_speed_does_not_jump_to_song_end() {
    let service = AudioService::open().unwrap();
    service.load(
        Song {
            name: "invalid speed".into(),
            metadata: Vec::new(),
            notes: vec![],
            commands: vec![],
            duration: 2.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    service.seek(0.5);
    let seek_reached = wait_until(Duration::from_millis(1500), || {
        (service.position() - 0.5).abs() < 0.005
    });
    assert!(
        seek_reached,
        "Audio worker did not apply seek to 0.5s; position={}",
        service.position()
    );

    service.speed(f64::NAN);
    service.play();
    thread::sleep(Duration::from_millis(60));
    let position = service.position();
    assert!(
        (0.5..0.9).contains(&position),
        "NaN speed moved the audio clock outside its bounded advance: {position}"
    );
    service.pause();
}
#[test]
fn nan_accompaniment_bounds_do_not_kill_audio_worker() {
    let service = AudioService::open().unwrap();
    service.load(
        Song {
            name: "invalid accompaniment bounds".into(),
            metadata: Vec::new(),
            notes: vec![],
            commands: vec![],
            duration: 2.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    service.accompany(0, f64::NAN, 1.);
    thread::sleep(Duration::from_millis(30));
    service.seek(0.5);
    assert!(
        wait_until(Duration::from_millis(1500), || {
            (service.position() - 0.5).abs() < 0.005
        }),
        "NaN accompaniment bounds killed or corrupted the audio worker: {}",
        service.position()
    );
}
#[test]
fn nan_rhythm_start_does_not_poison_audio_position() {
    let service = AudioService::open().unwrap();
    service.load(
        Song {
            name: "invalid rhythm start".into(),
            metadata: Vec::new(),
            notes: vec![],
            commands: vec![],
            duration: 2.,
            ppq: 480,
            tracks: 1,
        },
        0,
    );
    service.rhythm_start(0, f64::NAN);
    thread::sleep(Duration::from_millis(30));
    let position = service.position();
    assert!(
        position.is_finite() && position < 0.5,
        "NaN rhythm start corrupted or advanced the audio clock: {position}"
    );
    service.rhythm_stop();
}
#[test]
fn accompaniment_retains_shared_channel_controllers_and_pitch_bend() {
    use crate::midi::{Command, Note, TimedCommand};
    let note = |track: u16, channel: u8, pitch: u8| Note {
        source_order: None,
        track,
        channel,
        pitch,
        velocity: 90,
        start: 0.2,
        end: 1.0,
    };
    let cmd = |track: u16, at: f64, command| TimedCommand {
        source_order: None,
        track,
        at,
        command,
    };
    let song = Song {
        name: "shared-channel-controls".into(),
        metadata: Vec::new(),
        notes: vec![note(0, 0, 60), note(1, 0, 67), note(0, 2, 72)],
        commands: vec![
            cmd(
                0,
                0.0,
                Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127,
                },
            ),
            cmd(
                0,
                0.1,
                Command::PitchBend {
                    channel: 0,
                    value: 2048,
                },
            ),
            cmd(
                0,
                0.1,
                Command::Controller {
                    channel: 2,
                    controller: 64,
                    value: 127,
                },
            ),
            cmd(
                0,
                0.2,
                Command::Controller {
                    channel: 0,
                    controller: 74,
                    value: 80,
                },
            ),
            cmd(
                0,
                0.7,
                Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 0,
                },
            ),
        ],
        ppq: 480,
        tracks: 2,
        duration: 1.1,
    };
    let background = accompaniment_song(&song, 0);
    assert_eq!(background.notes.len(), 1);
    assert_eq!(background.notes[0].pitch, 67);
    assert_eq!(
        background.commands.len(),
        4,
        "Channel 0 commands belong to audible backing"
    );
    assert!(background.commands.iter().all(|e| e.track == 0));
    assert!(background.commands.iter().all(|e| match e.command {
        Command::Controller { channel, .. } | Command::PitchBend { channel, .. } => channel == 0,
        _ => false,
    }));
    let mut line = Timeline::new(&background);
    assert_eq!(
        line.advance(0.1),
        vec![
            Action::Command(Command::Controller {
                channel: 0,
                controller: 64,
                value: 127
            }),
            Action::Command(Command::PitchBend {
                channel: 0,
                value: 2048
            }),
        ]
    );
    assert!(line.seek(0.5).contains(&Action::NoteOn {
        channel: 0,
        pitch: 67,
        velocity: 90,
    }));
}

#[test]
fn muted_track_pedal_keeps_backing_note_sustained_on_external_output() {
    use crate::midi::{Command, Note, TimedCommand};
    let song = Song {
        name: "pedal on conductor track".into(),
        metadata: Vec::new(),
        notes: vec![
            Note {
                source_order: None,
                channel: 0,
                track: 0,
                pitch: 60,
                velocity: 100,
                start: 0.2,
                end: 0.5,
            },
            Note {
                source_order: None,
                channel: 0,
                track: 1,
                pitch: 67,
                velocity: 90,
                start: 0.2,
                end: 0.5,
            },
        ],
        commands: vec![
            TimedCommand {
                source_order: Some(0),
                at: 0.0,
                track: 0,
                command: Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127,
                },
            },
            TimedCommand {
                source_order: Some(1),
                at: 0.1,
                track: 0,
                command: Command::PitchBend {
                    channel: 0,
                    value: 2048,
                },
            },
            TimedCommand {
                source_order: Some(4),
                at: 0.9,
                track: 0,
                command: Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 0,
                },
            },
        ],
        duration: 1.,
        ppq: 480,
        tracks: 2,
    };
    let backing = accompaniment_song(&song, 0);
    assert_eq!(backing.notes.len(), 1);
    assert_eq!(backing.notes[0].pitch, 67);
    let mut line = Timeline::new(&backing);
    let actions = line.seek(0.75);
    let expected = vec![
        Action::Reset,
        Action::Command(Command::Controller {
            channel: 0,
            controller: 64,
            value: 127,
        }),
        Action::Command(Command::PitchBend {
            channel: 0,
            value: 2048,
        }),
        Action::NoteOn {
            channel: 0,
            pitch: 67,
            velocity: 90,
        },
        Action::NoteOff {
            channel: 0,
            pitch: 67,
        },
    ];
    assert_eq!(
        actions, expected,
        "Backing note must survive key release under shared CC64"
    );
    let mut external = Some(RecordingOutput::default());
    emit(None, &mut external, false, actions, true);
    assert_eq!(external.as_ref().unwrap().0, expected);
    let pedal_up = line.advance(0.9);
    assert_eq!(
        pedal_up,
        vec![Action::Command(Command::Controller {
            channel: 0,
            controller: 64,
            value: 0,
        })]
    );
    assert!(
        !line
            .seek(0.95)
            .iter()
            .any(|event| matches!(event, Action::NoteOn { .. }))
    );
}

#[test]
fn accompaniment_keeps_conductor_program_until_later_backing_program() {
    use crate::midi::{Command, Note, TimedCommand};
    let mut song = Song {
        name: "program-after-first-note".into(),
        metadata: Vec::new(),
        notes: vec![
            Note {
                source_order: None,
                track: 0,
                channel: 0,
                pitch: 60,
                velocity: 90,
                start: 0.2,
                end: 0.9,
            },
            Note {
                source_order: None,
                track: 1,
                channel: 0,
                pitch: 65,
                velocity: 90,
                start: 0.2,
                end: 0.9,
            },
        ],
        commands: vec![
            TimedCommand {
                source_order: Some(0),
                track: 0,
                at: 0.,
                command: Command::Program {
                    channel: 0,
                    program: 41,
                },
            },
            TimedCommand {
                source_order: Some(1),
                track: 1,
                at: 0.6,
                command: Command::Program {
                    channel: 0,
                    program: 72,
                },
            },
        ],
        ppq: 480,
        tracks: 2,
        duration: 1.,
    };
    let filtered = accompaniment_song(&song, 0);
    let programs: Vec<_> = filtered
        .commands
        .iter()
        .filter_map(|e| match e.command {
            Command::Program { program, .. } => Some((e.at, program)),
            _ => None,
        })
        .collect();
    assert_eq!(programs, vec![(0., 41), (0.6, 72)]);
    assert_eq!(
        Timeline::new(&filtered).seek(0.3),
        vec![
            Action::Reset,
            Action::Command(Command::Program {
                channel: 0,
                program: 41
            }),
            Action::NoteOn {
                channel: 0,
                pitch: 65,
                velocity: 90
            },
        ]
    );
    song.commands.push(TimedCommand {
        source_order: Some(2),
        track: 1,
        at: 0.,
        command: Command::Program {
            channel: 0,
            program: 12,
        },
    });
    let filtered = accompaniment_song(&song, 0);
    assert_eq!(
        filtered
            .commands
            .iter()
            .filter(|e| matches!(e.command, Command::Program { .. }))
            .count(),
        2,
        "Backing's own initial program should override the learned track's program"
    );
}

#[test]
fn shared_channel_program_changes_follow_background_track() {
    use crate::midi::{Command, Note, TimedCommand};
    let note = |track: u16, pitch: u8| Note {
        source_order: None,
        track,
        pitch,
        start: 0.,
        end: 1.,
        channel: 0,
        velocity: 95,
    };
    let song = Song {
        name: "shared".into(),
        metadata: Vec::new(),
        notes: vec![note(0, 60), note(1, 64)],
        commands: vec![
            TimedCommand {
                source_order: None,
                track: 0,
                at: 0.,
                command: Command::Program {
                    channel: 0,
                    program: 40,
                },
            },
            TimedCommand {
                source_order: None,
                track: 1,
                at: 0.,
                command: Command::Program {
                    channel: 0,
                    program: 12,
                },
            },
            TimedCommand {
                source_order: None,
                track: 0,
                at: 0.4,
                command: Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127,
                },
            },
            TimedCommand {
                source_order: None,
                track: 1,
                at: 0.5,
                command: Command::Controller {
                    channel: 0,
                    controller: 7,
                    value: 96,
                },
            },
        ],
        duration: 1.,
        ppq: 480,
        tracks: 2,
    };
    let background = accompaniment_song(&song, 0);
    assert_eq!(background.notes.len(), 1);
    assert_eq!(background.notes[0].track, 1);
    assert_eq!(background.commands.len(), 3);
    assert!(background.commands.iter().any(|cmd| cmd.track == 0
        && matches!(
            cmd.command,
            Command::Controller {
                controller: 64,
                value: 127,
                ..
            }
        )));
    assert!(
        background
            .commands
            .iter()
            .any(|cmd| matches!(cmd.command, Command::Program { program: 12, .. }))
    );
    let fallback = accompaniment_song(
        &Song {
            commands: vec![
                song.commands[0].clone(),
                TimedCommand {
                    source_order: None,
                    track: 0,
                    at: 0.8,
                    command: Command::Program {
                        channel: 0,
                        program: 70,
                    },
                },
            ],
            ..song.clone()
        },
        0,
    );
    assert_eq!(fallback.commands.len(), 1);
    assert_eq!(fallback.commands[0].track, 0);
    assert_eq!(fallback.commands[0].at, 0.);
}
#[test]
fn input_uses_unused_channel_during_accompaniment() {
    use crate::midi::Note;
    let song = Song {
        name: "channel".into(),
        metadata: Vec::new(),
        notes: vec![Note {
            source_order: None,
            track: 0,
            channel: 0,
            pitch: 60,
            velocity: 100,
            start: 0.,
            end: 1.,
        }],
        commands: vec![],
        duration: 1.,
        ppq: 480,
        tracks: 1,
    };
    assert_eq!(spare_live_channel(&song), Some(15));
    assert_eq!(live_output_channel(0, true, spare_live_channel(&song)), 15);
    assert_eq!(live_output_channel(0, false, spare_live_channel(&song)), 0);
    assert_eq!(live_output_channel(9, true, spare_live_channel(&song)), 9);
    // ALSA external keyboards are already on dedicated FluidSynth
    // channels and must never be redirected into an SMF channel.
    for live in [17, 18, 24, 26, 31]
        .into_iter()
        .chain(crate::synth::EXTERNAL_PERCUSSION_LANES)
    {
        assert_eq!(
            live_output_channel(live, true, spare_live_channel(&song)),
            live
        );
        assert_eq!(
            live_output_channel(live, false, spare_live_channel(&song)),
            live
        );
    }
    assert_eq!(external_output_channel(0), 0);
    assert_eq!(external_output_channel(15), 15);
    assert_eq!(external_output_channel(17), 1);
    assert_eq!(external_output_channel(31), 15);
    for channel in crate::synth::EXTERNAL_PERCUSSION_LANES {
        assert_eq!(external_output_channel(channel), 9);
    }
    let mut saturated = song.clone();
    for channel in 0u8..16 {
        if channel != 9 {
            saturated.notes.push(Note {
                channel,
                ..song.notes[0].clone()
            });
        }
    }
    assert_eq!(spare_live_channel(&saturated), None);
    assert_eq!(live_output_channel(0, true, None), 0);
}
#[test]
fn accompaniment_mutes_the_learned_track_but_keeps_others() {
    let note = |track: u16, pitch: u8| crate::midi::Note {
        source_order: None,
        pitch,
        velocity: 90,
        channel: 0,
        track,
        start: 0.,
        end: 0.3,
    };
    let song = Song {
        name: "Test".into(),
        metadata: Vec::new(),
        notes: vec![note(0, 60), note(1, 65), note(2, 67)],
        commands: vec![],
        ppq: 480,
        tracks: 3,
        duration: 1.,
    };
    let back = accompaniment_song(&song, 1);
    assert_eq!(back.notes.len(), 2);
    assert!(back.notes.iter().all(|n| n.track != 1));
    assert_eq!(song.notes.len(), 3);
}
#[test]
fn accompaniment_stops_at_next_chord_without_gtk_timing() {
    let service = AudioService::open().unwrap();
    let song = Song {
        name: "Two tracks".into(),
        metadata: Vec::new(),
        notes: vec![
            crate::midi::Note {
                source_order: None,
                pitch: 60,
                velocity: 100,
                channel: 0,
                track: 0,
                start: 0.,
                end: 0.1,
            },
            crate::midi::Note {
                source_order: None,
                pitch: 55,
                velocity: 85,
                channel: 1,
                track: 1,
                start: 0.02,
                end: 0.20,
            },
            crate::midi::Note {
                source_order: None,
                pitch: 62,
                velocity: 100,
                channel: 0,
                track: 0,
                start: 0.30,
                end: 0.5,
            },
        ],
        commands: vec![],
        duration: 0.6,
        ppq: 480,
        tracks: 2,
    };
    service.load(song, 0);
    service.accompany(0, 0., 0.16);
    assert!(
        wait_until(Duration::from_secs(1), || service.position() >= 0.16),
        "Accompaniment did not stop at its endpoint: {}",
        service.position()
    );
    let position = service.position();
    assert!(
        (position - 0.16).abs() < 0.008,
        "Accompaniment end={position}"
    );
    thread::sleep(Duration::from_millis(35));
    assert!(
        (service.position() - position).abs() < 0.005,
        "stopped accompaniment cursor moved from {position} to {}",
        service.position()
    );
    service.finish_accompaniment();
    service.seek(0.3);
    assert!(
        wait_until(Duration::from_secs(3), || {
            (service.position() - 0.3).abs() < 0.008
        }),
        "Seek after accompaniment did not reach 0.3s: {}",
        service.position()
    );
}
#[test]
fn audio_test_tone_reports_real_driver_availability() {
    let audio = AudioService::open().unwrap();
    let result = audio
        .test_tone()
        .recv_timeout(Duration::from_secs(5))
        .expect("audio worker must reply");
    if audio.status.contains("sortie pulseaudio")
        || audio.status.contains("sortie pipewire")
        || audio.status.contains("sortie alsa")
        || audio.status.contains("sortie sdl2")
        || audio.status.contains("sortie file")
    {
        // The file driver is a real FluidSynth rendering backend, but
        // this isolated test makes no assertion about audible output.
        assert!(result.is_ok(), "{}", audio.status);
    } else {
        assert!(
            result.is_err(),
            "A test tone must not report success without a driver"
        );
    }
}
#[test]
fn invalid_live_soundfont_does_not_replace_a_working_bank() {
    let audio = AudioService::open().unwrap();
    if audio.status.starts_with("Audio indisponible") {
        return; // CI without the optional FluidSynth/SF2 packages.
    }
    let dir = std::env::temp_dir().join(format!("osynth-invalid-sf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("invalid.sf2");
    std::fs::write(&file, b"not a RIFF SoundFont").unwrap();
    let answer = audio.change_soundfont(file.clone());
    assert!(
        answer
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .is_err()
    );
    let gain = audio
        .setting(Setting::Gain(0.45))
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert!(gain.agrees(Setting::Gain(0.45)));
    let fallback = [
        "/usr/share/sounds/sf2/FluidR3_GM.sf2",
        "/usr/share/sounds/sf2/default-GM.sf2",
        "/usr/share/sounds/sf2/TimGM6mb.sf2",
        "/usr/share/soundfonts/FluidR3_GM.sf2",
    ]
    .iter()
    .map(std::path::PathBuf::from)
    .find(|p| p.is_file());
    if let Some(font) = fallback {
        let answer = audio.change_soundfont(font);
        assert!(
            answer
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .is_ok()
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}
#[test]
fn empty_audio_service_can_start_and_stop() {
    let service = AudioService::open().unwrap();
    assert!(!service.status.is_empty());
    service.speed(1.5);
    service.loop_playback(true);
    service.play();
    service.pause();
    service.all_off();
    assert_eq!(service.position(), 0.);
}

#[test]
fn part_preview_external_only_full_duration_and_independent_release() {
    use alsa::seq::{EvCtrl, EvNote, EventType};
    let name = format!("OSYN part preview {}", std::process::id());
    let Some(sink) = test_sink(&name, "Sink") else {
        eprintln!("SKIP: ALSA sequencer unavailable");
        return;
    };
    let audio = AudioService::open().unwrap();
    let mut cfg = midi_output::Settings::default();
    cfg.enable_focus(format!("{name} / Sink")).unwrap();
    cfg.local_audio = false;
    assert!(
        audio
            .set_output(cfg)
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap()
            .active
    );
    let barrier = || {
        audio
            .position_barrier()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    };
    let drain = || {
        let mut events = Vec::new();
        let mut input = sink.input();
        while let Ok(ev) = input.event_input() {
            if let Some(n) = ev.get_data::<EvNote>() {
                events.push((ev.get_type(), n.channel, n.note, i32::from(n.velocity)));
            } else if ev.get_type() == EventType::Pgmchange {
                let c = ev.get_data::<EvCtrl>().unwrap();
                events.push((EventType::Pgmchange, c.channel, 0, c.value));
            }
        }
        events
    };
    let clip = |first, late| Song {
        name: "full audition".into(),
        metadata: vec![],
        commands: vec![],
        notes: vec![
            crate::midi::Note {
                track: 0,
                channel: 2,
                pitch: first,
                velocity: 87,
                start: 0.,
                end: 0.4,
                source_order: None,
            },
            crate::midi::Note {
                track: 0,
                channel: 2,
                pitch: late,
                velocity: 91,
                start: 8.3,
                end: 9.,
                source_order: None,
            },
        ],
        duration: 9.,
        ppq: 480,
        tracks: 1,
    };
    // Known patch and an unrelated held note on channel 1.
    audio.program(18, 8);
    audio.start(17, 49, 77);
    barrier();
    drain();
    audio.speed(5.);
    let start = Instant::now();
    audio.preview_part(clip(60, 67), 40, false);
    barrier();
    assert!(
        audio.part_preview_active(),
        "{:?}",
        audio.take_part_preview_error()
    );
    let mut events = drain();
    assert!(events.contains(&(EventType::Pgmchange, 2, 0, 40)));
    assert!(events.contains(&(EventType::Noteon, 2, 60, 87)));
    // A speed change must not accelerate the preview. Require the late
    // real MIDI attack after eight seconds of wall time.
    assert!(wait_until(Duration::from_secs(12), || {
        events.extend(drain());
        events.contains(&(EventType::Noteon, 2, 67, 91))
    }));
    assert!(start.elapsed() >= Duration::from_secs(8));
    assert!(audio.part_preview_active());
    assert!(wait_until(Duration::from_secs(3), || !audio.part_preview_active()));
    barrier();
    events.extend(drain());
    assert!(events.contains(&(EventType::Noteoff, 2, 60, 0)));
    assert!(events.contains(&(EventType::Noteoff, 2, 67, 0)));
    assert!(events.contains(&(EventType::Pgmchange, 2, 0, 8)));
    assert!(
        !events
            .iter()
            .any(|(t, c, p, _)| *t == EventType::Noteoff && *c == 1 && *p == 49)
    );
    // Switch and stop without cutting the unrelated keyboard key.
    audio.preview_part(clip(62, 69), 0, false);
    barrier();
    audio.preview_part(clip(64, 71), 0, false);
    barrier();
    audio.stop_part_preview();
    barrier();
    let events = drain();
    for pitch in [62, 64] {
        assert!(
            events
                .iter()
                .any(|(t, c, p, _)| *t == EventType::Noteon && *c == 2 && *p == pitch)
        );
        assert!(events.contains(&(EventType::Noteoff, 2, pitch, 0)));
    }
    assert!(
        !events
            .iter()
            .any(|(t, c, p, _)| *t == EventType::Noteoff && *c == 1 && *p == 49)
    );
    audio.stop(17, 49);
    barrier();
    assert!(drain().contains(&(EventType::Noteoff, 1, 49, 0)));
    assert!(!audio.part_preview_requested_or_active());
    assert!(!audio.failed());
    audio.preview_part(clip(65, 72), 40, false);
    barrier();
    drain();
    audio.start(17, 53, 90);
    barrier();
    assert!(
        audio.part_preview_active(),
        "unrelated live note stopped preview"
    );
    assert!(drain().contains(&(EventType::Noteon, 1, 53, 90)));
    audio.start(18, 54, 95);
    barrier();
    assert!(
        !audio.part_preview_active(),
        "conflicting live channel did not stop preview"
    );
    let events = drain();
    let release = events
        .iter()
        .position(|e| *e == (EventType::Noteoff, 2, 65, 0))
        .unwrap();
    let attack = events
        .iter()
        .position(|e| *e == (EventType::Noteon, 2, 54, 95))
        .unwrap();
    assert!(
        release < attack,
        "preview release must precede new live attack"
    );
    audio.stop(17, 53);
    audio.stop(18, 54);
    barrier();
    drain();
    let mut forced = midi_output::Settings::default();
    forced.enable_focus(format!("{name} / Sink")).unwrap();
    forced.local_audio = false;
    forced.forced_channel = Some(5);
    assert!(
        audio
            .set_output(forced)
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap()
            .active
    );
    drain();
    audio.preview_part(clip(61, 68), 0, false);
    barrier();
    assert!(audio.part_preview_active());
    audio.stop_part_preview();
    barrier();
    let events = drain();
    assert!(events.contains(&(EventType::Noteon, 5, 61, 87)));
    assert!(events.contains(&(EventType::Noteoff, 5, 61, 0)));
    // A configured lights channel must never be treated as an audition
    // output, even if the source is mapped to it.
    let mut blocked = midi_output::Settings::default();
    blocked.enable_focus(format!("{name} / Sink")).unwrap();
    blocked.local_audio = false;
    blocked.lights_channel = Some(2);
    assert!(
        audio
            .set_output(blocked)
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap()
            .active
    );
    drain();
    audio.preview_part(clip(63, 70), 0, false);
    barrier();
    assert!(!audio.part_preview_active());
    assert!(audio.take_part_preview_error().is_some());
    assert!(!drain().iter().any(|e| e.0 == EventType::Noteon));
    eprintln!(
        "ALSA external-only preview: actual MIDI after 8 s, natural stop, switch, restore patch, independent release, forced mapping and LED exclusion PASS"
    );
}

#[test]
fn hotplug_automatically_reopens_absent_and_reappearing_nonfocused_output() {
    use alsa::seq::{EvNote, EventType};
    let label = format!("OSYN auto hotplug {}", std::process::id());
    let peer = format!("{label} peer");
    let Some(healthy) = test_sink(&peer, "Sink") else {
        eprintln!("SKIP: ALSA sequencer unavailable");
        return;
    };
    let wanted = format!("{label} / Sink");
    let other = format!("{peer} / Sink");
    let audio = AudioService::open().unwrap();
    let mut cfg = midi_output::Settings::default();
    cfg.enable_focus(wanted.clone()).unwrap();
    cfg.forced_channel = Some(6);
    cfg.enable_focus(other.clone()).unwrap();
    cfg.local_audio = false;
    let result = audio
        .restore_output(cfg)
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert!(
        result.faulted && result.connected.contains(&other) && !result.connected.contains(&wanted)
    );
    let wait_connected = |connected: bool| {
        assert!(
            wait_until(Duration::from_secs(5), || {
                audio.take_output_fault().is_some_and(|(_, _, names)| {
                    names.contains(&wanted) == connected && names.contains(&other)
                })
            }),
            "automatic recognition not reported"
        );
    };
    let drain = |seq: &alsa::seq::Seq| {
        let mut result = Vec::new();
        let mut input = seq.input();
        while let Ok(event) = input.event_input() {
            if matches!(event.get_type(), EventType::Noteon | EventType::Noteoff) {
                let n = event.get_data::<EvNote>().unwrap();
                result.push((event.get_type(), n.channel, n.note, n.velocity));
            }
        }
        result
    };
    let first = test_sink(&label, "Sink").expect("virtual output");
    wait_connected(true);
    drain(&healthy);
    drain(&first);
    audio.start(17, 60, 90);
    audio
        .position_barrier()
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    assert_eq!(drain(&first), vec![(EventType::Noteon, 6, 60, 90)]);
    assert_eq!(drain(&healthy), vec![(EventType::Noteon, 1, 60, 90)]);
    drop(first);
    wait_connected(false);
    let returned = test_sink(&label, "Sink").expect("reappearing virtual output");
    wait_connected(true);
    assert_eq!(drain(&returned), vec![(EventType::Noteon, 6, 60, 90)]);
    assert!(drain(&healthy).is_empty(), "healthy output was reset");
    audio.stop(17, 60);
    audio
        .position_barrier()
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    assert_eq!(drain(&returned), vec![(EventType::Noteoff, 6, 60, 0)]);
    assert_eq!(drain(&healthy), vec![(EventType::Noteoff, 1, 60, 0)]);
    eprintln!(
        "ALSA automatic hotplug, absent startup, secondary output, forced channel and peer continuity PASS"
    );
}

#[test]
fn built_in_clap_pattern_loops_on_the_audio_timeline() {
    let audio = AudioService::open().unwrap();
    let song = crate::free_play_styles::load(0).unwrap();
    let duration = song.duration;
    audio.load(song, 0);
    audio.loop_playback(true);
    audio.play();
    assert!(wait_until(Duration::from_secs(3), || audio.position() > duration * 0.9));
    assert!(wait_until(Duration::from_secs(2), || audio.position() < duration * 0.1));
    audio.pause();
    audio.loop_playback(false);
}
