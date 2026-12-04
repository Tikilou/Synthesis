// SPDX-License-Identifier: AGPL-3.0-only
//! Regression tests.

use super::*;
use crate::midi::{self, Command};
use std::io::Write;

const SCORE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<score-partwise version="3.1"><part-list><score-part id="P1"><part-name>Piano</part-name><midi-instrument id="P1-I1"><midi-channel>1</midi-channel><midi-program>2</midi-program></midi-instrument></score-part></part-list>
<part id="P1"><measure number="1"><attributes><divisions>2</divisions><time><beats>3</beats><beat-type>4</beat-type></time></attributes><direction><sound tempo="60"/></direction><note><pitch><step>C</step><octave>4</octave></pitch><duration>2</duration><type>quarter</type></note><note><chord/><pitch><step>E</step><octave>4</octave></pitch><duration>2</duration><type>quarter</type></note><note><rest/><duration>2</duration><type>quarter</type></note><note><pitch><step>G</step><octave>4</octave></pitch><duration>2</duration><type>quarter</type></note></measure></part></score-partwise>"#;

#[test]
fn audit_regression_musicxml_route_and_track_expansion_budgets() {
    let mut budget = ParseBudget {
        notes: MAX_NOTES - 1,
        ..Default::default()
    };
    assert!(
        budget
            .routed_notes(2, "1", None)
            .unwrap_err()
            .is_resource_limit()
    );
    let mut budget = ParseBudget {
        note_bytes: MAX_NOTE_STORAGE - 1,
        ..Default::default()
    };
    assert!(
        budget
            .routed_notes(1, "1", None)
            .unwrap_err()
            .is_resource_limit()
    );
    let mut budget = ParseBudget {
        nodes: MAX_EXPANDED_NODES - 1,
        ..Default::default()
    };
    assert!(budget.visit(2).is_err());
    let mut budget = ParseBudget {
        intermediate_events: MAX_INTERMEDIATE_EVENTS,
        ..Default::default()
    };
    assert!(budget.intermediate(1).is_err());
    let mut budget = TrackBudget {
        tracks: MAX_TRACKS,
        ..Default::default()
    };
    assert!(budget.track_count(1).is_err());
    // 128 programs would duplicate a long common metadata event more
    // than 128 MiB. Reject before making those copies.
    let mut track = vec![(0, 0, vec![0xff; 1024 * 1024])];
    for program in 0..128u8 {
        track.push((0, u64::from(program) + 1, vec![0xc0, program]));
    }
    assert!(
        split_tracks_by_program(vec![track], &HashMap::new())
            .unwrap_err()
            .is_resource_limit()
    );
    // Actual distribution path: a full set of tracks and a command list
    // whose product exceeds the aggregate event count.
    let mut tracks = vec![Vec::new(); MAX_TRACKS];
    tracks[0] = (0..1000)
        .map(|order| (0, order, vec![0xb0, 64, 0]))
        .collect();
    assert!(
        distribute_channel_commands(tracks, true)
            .unwrap_err()
            .is_resource_limit()
    );
    assert!(to_smf_xml(SCORE.as_bytes(), true, true).is_ok());
}

fn mxl(score_path: &str, score: &[u8]) -> Vec<u8> {
    use zip::write::SimpleFileOptions;

    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    archive.start_file("mimetype", options).unwrap();
    archive
        .write_all(b"application/vnd.recordare.musicxml")
        .unwrap();
    archive
        .start_file("META-INF/container.xml", options)
        .unwrap();
    write!(
            archive,
            "<container><rootfiles><rootfile full-path=\"{score_path}\" media-type=\"application/vnd.recordare.musicxml+xml\"/><rootfile full-path=\"notes.pdf\" media-type=\"application/pdf\"/></rootfiles></container>"
        )
        .unwrap();
    archive.start_file(score_path, options).unwrap();
    archive.write_all(score).unwrap();
    archive.finish().unwrap().into_inner()
}

#[test]
fn converts_partwise_score_to_playable_smf_with_tempo_meter_and_program() {
    let smf = to_smf(SCORE.as_bytes()).unwrap();
    let song = midi::parse(&smf, "fixture.musicxml").unwrap();
    assert_eq!(song.tracks, 2);
    assert_eq!(song.metadata[1].track_name.as_deref(), Some("Piano"));
    assert_eq!(song.notes.len(), 3);
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [60, 64, 67]
    );
    assert_eq!(song.notes[0].start, 0.);
    assert_eq!(song.notes[1].start, 0.);
    assert!((song.notes[2].start - 2.).abs() < 1e-6);
    assert!(song.commands.iter().any(|command| matches!(
        command.command,
        Command::Program {
            channel: 0,
            program: 1
        }
    )));
    assert!((song.duration - 3.).abs() < 1e-6);
    let grid = midi::beat_grid(&smf).unwrap();
    assert!(
        grid.iter()
            .any(|beat| beat.strong && (beat.at - 3.).abs() < 1e-6)
    );
}

#[test]
fn score_timing_retains_musicxml_voice_and_staff_without_changing_playback() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Two voices</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>2</duration><voice>upper</voice><staff>1</staff></note><backup><duration>2</duration></backup><note><pitch><step>E</step><octave>4</octave></pitch><duration>2</duration><voice>lower</voice><staff>1</staff></note><backup><duration>2</duration></backup><note><pitch><step>G</step><octave>2</octave></pitch><duration>4</duration><voice>upper</voice><staff>2</staff><tie type="start"/></note></measure><measure number="2"><note><pitch><step>G</step><octave>2</octave></pitch><duration>2</duration><voice>upper</voice><staff>2</staff><tie type="stop"/></note></measure></part></score-partwise>"#;
    let smf = to_smf(score.as_bytes()).unwrap();
    let song = midi::parse(&smf, "voices.musicxml").unwrap();
    assert_eq!(song.notes.len(), 3);
    assert!(
        song.notes
            .iter()
            .all(|note| note.channel == 0 && note.start == 0.)
    );

    let timing = midi::score_timing(&smf).unwrap().unwrap();
    let mut lanes = timing
        .notes
        .iter()
        .map(|note| {
            (
                note.pitch,
                note.notation_lane
                    .as_ref()
                    .map(|lane| (lane.voice_id, lane.staff)),
            )
        })
        .collect::<Vec<_>>();
    lanes.sort_unstable();
    assert_eq!(
        lanes,
        vec![(43, Some((2, 2))), (60, Some((2, 1))), (64, Some((1, 1)))]
    );
    let tied = timing
        .notes
        .iter()
        .filter(|note| note.pitch == 43)
        .collect::<Vec<_>>();
    assert_eq!(tied.len(), 1, "tied segments must remain one sounding note");
    assert_eq!(tied[0].end_tick, 5_760);
    assert_eq!(
        tied[0].notation_lane,
        Some(midi::NotationLane {
            part_id: 0,
            voice_id: 2,
            staff: 2,
            staff_count: 2,
            clef: None,
            key_signature: None,
            pitch_spelling: Some(midi::NotationPitchSpelling {
                step: 4,
                alter: 0,
                octave: 2,
                accidental: None,
                accidental_smufl: None,
            }),
        })
    );
}

#[test]
fn shared_channel_parts_keep_distinct_notation_lane_origins() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>First</part-name><midi-instrument id="I1"><midi-channel>1</midi-channel><midi-program>1</midi-program></midi-instrument></score-part><score-part id="P2"><part-name>Second</part-name><midi-instrument id="I2"><midi-channel>1</midi-channel><midi-program>2</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>2</duration><voice>1</voice><staff>1</staff></note></measure></part><part id="P2"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>E</step><octave>4</octave></pitch><duration>2</duration><voice>1</voice><staff>1</staff></note></measure></part></score-partwise>"#;
    let smf = to_smf(score.as_bytes()).unwrap();
    let song = midi::parse(&smf, "shared-parts.musicxml").unwrap();
    assert_eq!(song.notes.len(), 2);
    assert!(song.notes.iter().all(|note| note.channel == 0));

    let timing = midi::score_timing(&smf).unwrap().unwrap();
    let mut lanes = timing
        .notes
        .iter()
        .map(|note| {
            let lane = note.notation_lane.as_ref().unwrap();
            (lane.part_id, lane.voice_id, lane.staff)
        })
        .collect::<Vec<_>>();
    lanes.sort_unstable();
    assert_eq!(lanes, [(0, 1, 1), (1, 1, 1)]);
    assert_eq!(
        timing
            .notes
            .iter()
            .map(|note| note.track)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        2,
        "shared-channel notes should still use the converter's shared SMF track"
    );
}

#[test]
fn declared_musicxml_staff_count_reaches_score_timing_without_changing_playback() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><staves>3</staves></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><voice>1</voice><staff>1</staff></note></measure></part></score-partwise>"#;
    let smf = to_smf(score.as_bytes()).unwrap();
    let song = midi::parse(&smf, "three-staves.musicxml").unwrap();
    assert_eq!(song.notes.len(), 1);
    assert_eq!(song.notes[0].pitch, 60);
    let timing = midi::score_timing(&smf).unwrap().unwrap();
    assert_eq!(timing.notes.len(), 1);
    assert_eq!(
        timing.notes[0].notation_lane,
        Some(midi::NotationLane {
            part_id: 0,
            voice_id: 1,
            staff: 1,
            staff_count: 3,
            clef: None,
            key_signature: None,
            pitch_spelling: Some(midi::NotationPitchSpelling {
                step: 0,
                alter: 0,
                octave: 4,
                accidental: None,
                accidental_smufl: None,
            }),
        })
    );
}

#[test]
fn musicxml_clef_changes_are_attached_to_onsets_without_changing_midi_pitch() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><staves>3</staves><clef number="1"><sign>G</sign><line>2</line></clef><clef number="2"><sign>F</sign><line>4</line></clef><clef number="3"><sign>C</sign><line>3</line></clef></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><staff>1</staff></note><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><staff>2</staff></note><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><staff>3</staff></note><attributes><clef number="3"><sign>F</sign><line>4</line><clef-octave-change>1</clef-octave-change></clef></attributes><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration><staff>3</staff></note></measure></part></score-partwise>"#;
    let smf = to_smf(score.as_bytes()).unwrap();
    let song = midi::parse(&smf, "clef-changes.musicxml").unwrap();
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [60, 60, 60, 62]
    );
    let timing = midi::score_timing(&smf).unwrap().unwrap();
    let clefs = timing
        .notes
        .iter()
        .map(|note| note.notation_lane.as_ref().unwrap().clef)
        .collect::<Vec<_>>();
    assert_eq!(
        clefs,
        [
            Some(midi::NotationClef {
                sign: 1,
                line: 2,
                octave_change: 0,
            }),
            Some(midi::NotationClef {
                sign: 2,
                line: 4,
                octave_change: 0,
            }),
            Some(midi::NotationClef {
                sign: 3,
                line: 3,
                octave_change: 0,
            }),
            Some(midi::NotationClef {
                sign: 2,
                line: 4,
                octave_change: 1,
            }),
        ]
    );
}

#[test]
fn carries_staff_key_changes_at_their_exact_musicxml_tick() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><staves>2</staves><key number="2"><fifths>2</fifths></key></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><staff>2</staff></note><attributes><key number="2"><cancel>2</cancel><fifths>-3</fifths><mode>minor</mode></key></attributes><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration><staff>2</staff></note></measure></part></score-partwise>"#;
    let smf = to_smf(score.as_bytes()).unwrap();
    let timing = midi::score_timing(&smf).unwrap().unwrap();
    assert_eq!(timing.notation_key_signatures.len(), 2);
    assert_eq!(
        timing.notation_key_signature_at(0, 2, 959),
        Some(Some(midi::NotationKeySignature {
            sharps_flats: 2,
            minor: false,
        }))
    );
    assert_eq!(
        timing.notation_key_signature_at(0, 2, 960),
        Some(Some(midi::NotationKeySignature {
            sharps_flats: -3,
            minor: true,
        }))
    );
    assert_eq!(
        timing
            .notation_key_signatures
            .iter()
            .find(|point| point.tick == 960)
            .unwrap()
            .cancel_fifths,
        Some(2)
    );
    assert_eq!(
        timing
            .notation_key_signatures
            .iter()
            .find(|point| point.tick == 960)
            .unwrap()
            .cancel_location,
        midi::NotationCancelLocation::Left
    );
    assert_eq!(
        timing
            .notes
            .iter()
            .map(|note| note.notation_lane.as_ref().unwrap().key_signature)
            .collect::<Vec<_>>(),
        [
            Some(midi::NotationKeySignature {
                sharps_flats: 2,
                minor: false,
            }),
            Some(midi::NotationKeySignature {
                sharps_flats: -3,
                minor: true,
            }),
        ]
    );
}

#[test]
fn carries_musicxml_cancel_location_through_smf_metadata() {
    for (attribute, expected) in [
        ("", midi::NotationCancelLocation::Left),
        (" location=\"left\"", midi::NotationCancelLocation::Left),
        (" location=\"right\"", midi::NotationCancelLocation::Right),
        (
            " location=\"before-barline\"",
            midi::NotationCancelLocation::BeforeBarline,
        ),
    ] {
        let score = format!(
            r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><key><fifths>2</fifths></key></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><attributes><key><cancel{attribute}>2</cancel><fifths>-1</fifths></key></attributes><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#
        );
        let smf = to_smf(score.as_bytes()).unwrap();
        let timing = midi::score_timing(&smf).unwrap().unwrap();
        assert_eq!(
            timing.notation_key_signatures[1].cancel_location, expected,
            "cancel location attribute: {attribute}"
        );
    }

    let invalid = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><key><cancel location="center">2</cancel><fifths>-1</fifths></key></attributes></measure></part></score-partwise>"#;
    assert!(to_smf(invalid.as_bytes()).is_err());
}

#[test]
fn invalid_musicxml_clef_declarations_are_rejected() {
    for clef in [
        r#"<clef><sign>F</sign><line>4</line><clef-octave-change>3</clef-octave-change></clef>"#,
        r#"<clef><sign>G</sign><line>7</line></clef>"#,
    ] {
        let score = format!(
            r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions>{clef}</attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#
        );
        assert!(to_smf(score.as_bytes()).is_err(), "accepted {clef}");
    }
}

#[test]
fn score_timing_recovers_unambiguous_musicxml_inter_note_rest() {
    let smf = to_smf(SCORE.as_bytes()).unwrap();
    let timing = midi::score_timing(&smf).unwrap().unwrap();
    assert_eq!(
        timing.rests,
        [midi::ScoreRestTiming {
            start_tick: 960,
            end_tick: 1920,
        }]
    );
}

/// Regression scenario for correct MusicXML voice and track grouping.
#[test]
fn voices_and_staves_become_separate_tracks() {
    const TWO_STAVES_TWO_VOICES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Piano</part-name></score-part></part-list>
<part id="P1">
<measure number="1">
<attributes><divisions>1</divisions><key><fifths>0</fifths></key><time><beats>4</beats><beat-type>4</beat-type></time>
<staves>2</staves><clef number="1"><sign>G</sign><line>2</line></clef><clef number="2"><sign>F</sign><line>4</line></clef></attributes>
<note><pitch><step>C</step><octave>5</octave></pitch><duration>4</duration><voice>1</voice><type>whole</type><staff>1</staff></note>
<backup><duration>4</duration></backup>
<note><pitch><step>E</step><octave>5</octave></pitch><duration>4</duration><voice>2</voice><type>whole</type><staff>1</staff></note>
<backup><duration>4</duration></backup>
<note><pitch><step>C</step><octave>3</octave></pitch><duration>4</duration><voice>5</voice><type>whole</type><staff>2</staff></note>
</measure></part></score-partwise>"#;
    let smf = to_smf_xml(TWO_STAVES_TWO_VOICES.as_bytes(), true, true).unwrap();
    let song = midi::parse(&smf, "staves-voices.musicxml").unwrap();
    assert!(
        song.tracks >= 3,
        "attendu au moins 3 pistes (portée 1 voix 1, portée 1 voix 2, portée 2), obtenu {}",
        song.tracks
    );
}

#[test]
fn ignores_transpose_like_the_original() {
    let score = r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><transpose><diatonic>-1</diatonic><chromatic>-2</chromatic><octave-change>1</octave-change><double/></transpose></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "transpose.musicxml").unwrap();
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [60]
    );
    // Malformed transpositions no longer reject the file either.
    let odd = score.replace("<chromatic>-2</chromatic>", "<chromatic>0.5</chromatic>");
    assert!(to_smf(odd.as_bytes()).is_ok());
}

#[test]
fn carries_traditional_key_signature_changes_on_part_tracks() {
    let partwise = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time><key><fifths>-3</fifths><mode>minor</mode></key></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><attributes><key><fifths>4</fifths><mode>major</mode></key></attributes><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note></measure><measure number="2"><attributes><key><fifths>0</fifths></key></attributes><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;

    let partwise_smf = to_smf(partwise.as_bytes()).unwrap();
    // A key declaration in an attributes block belongs to the current
    // musical cursor; both document organizations must encode identically.
    let timing = midi::score_timing(&partwise_smf).unwrap().unwrap();
    assert_eq!(timing.key_signature_at(0), Some((-3, true)));
    let changed_key = timing.key_signatures.get(1).unwrap();
    assert_eq!(timing.key_signature_at(changed_key.tick), Some((4, false)));
    let song = midi::parse(&partwise_smf, "keys.musicxml").unwrap();
    let keys = song.metadata[1]
        .key_signatures
        .iter()
        .map(|key| (key.at, key.sharps_flats, key.minor))
        .collect::<Vec<_>>();
    assert_eq!(keys, [(0., -3, true), (0.5, 4, false), (2., 0, false)]);
}

#[test]
fn score_timing_keeps_musicxml_key_for_one_note_part_and_conductor_track() {
    let score = r#"<score-partwise version="3.1"><part-list><score-part id="P1"><part-name>Solo</part-name><midi-instrument id="P1-I1"><midi-channel>1</midi-channel><midi-program>1</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1" implicit="yes"><attributes><divisions>1</divisions><key><fifths>-3</fifths></key><time><beats>1</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>B</step><octave>4</octave></pitch><duration>1</duration></note><barline location="right"><repeat direction="backward"/></barline></measure></part></score-partwise>"#;
    let bytes = to_smf(score.as_bytes()).unwrap();
    let timing = midi::score_timing(&bytes).unwrap().unwrap();
    assert!(!timing.notes.is_empty());
    assert!(!timing.key_signatures.is_empty());
    assert_eq!(timing.key_signature_at(0), Some((-3, false)));
}

#[test]
fn preserves_nontraditional_key_shapes_and_key_octaves_without_changing_playback() {
    let score = |key: &str| {
        format!(
            r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><key>{key}</key></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#
        )
    };
    let nontraditional = score(
        "<cancel>2</cancel><key-step>F</key-step><key-alter>1.5</key-alter><key-accidental smufl=\"accidentalSharp\">quarter-sharp</key-accidental><key-step>G</key-step><key-alter>-1</key-alter><key-octave number=\"1\" cancel=\"yes\">3</key-octave><key-octave number=\"1\">4</key-octave>",
    );
    let smf = to_smf(nontraditional.as_bytes()).unwrap();
    let song = midi::parse(&smf, "custom-key.musicxml").unwrap();
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [60]
    );
    assert!(song.metadata[1].key_signatures.is_empty());
    let timing = midi::score_timing(&smf).unwrap().unwrap();
    assert_eq!(
        timing.notation_key_shape_at(0, 1, 0),
        Some(midi::NotationKeyShape {
            elements: vec![
                midi::NotationKeyElement {
                    step: 3,
                    alter: "1.5".to_owned(),
                    octave: Some(4),
                    accidental: Some("quarter-sharp".to_owned()),
                    smufl: Some("accidentalSharp".to_owned()),
                },
                midi::NotationKeyElement {
                    step: 4,
                    alter: "-1".to_owned(),
                    octave: None,
                    accidental: None,
                    smufl: None,
                },
            ],
            cancelled_elements: vec![
                midi::NotationKeyElement {
                    step: 3,
                    alter: "1".to_owned(),
                    octave: Some(3),
                    accidental: None,
                    smufl: None,
                },
                midi::NotationKeyElement {
                    step: 0,
                    alter: "1".to_owned(),
                    octave: None,
                    accidental: None,
                    smufl: None,
                },
            ],
        })
    );

    let traditional = score("<fifths>2</fifths><key-octave number=\"2\">7</key-octave>");
    let traditional_smf = to_smf(traditional.as_bytes()).unwrap();
    let traditional_timing = midi::score_timing(&traditional_smf).unwrap().unwrap();
    assert_eq!(
        traditional_timing.notation_key_shape_at(0, 1, 0),
        Some(midi::NotationKeyShape {
            elements: vec![
                midi::NotationKeyElement {
                    step: 3,
                    alter: "1".to_owned(),
                    octave: None,
                    accidental: None,
                    smufl: None,
                },
                midi::NotationKeyElement {
                    step: 0,
                    alter: "1".to_owned(),
                    octave: Some(7),
                    accidental: None,
                    smufl: None,
                },
            ],
            cancelled_elements: vec![],
        })
    );

    for invalid in [
        "<key-step>C</key-step>",
        "<key-step>C</key-step><key-alter>twice</key-alter>",
        "<key-step>C</key-step><key-alter>1</key-alter><key-accidental>microsharp</key-accidental>",
        "<key-step>C</key-step><key-alter>1</key-alter><key-octave number=\"2\">4</key-octave>",
        "<key-step>C</key-step><key-alter>1</key-alter><key-octave number=\"1\" cancel=\"yes\">4</key-octave>",
    ] {
        assert!(
            to_smf(score(invalid).as_bytes()).is_err(),
            "accepted {invalid}"
        );
    }
    let dorian = midi::parse(
        &to_smf(score("<fifths>2</fifths><mode>dorian</mode>").as_bytes()).unwrap(),
        "modal-key.musicxml",
    )
    .unwrap();
    assert_eq!(
        dorian.metadata[1]
            .key_signatures
            .iter()
            .map(|key| (key.sharps_flats, key.minor))
            .collect::<Vec<_>>(),
        [(2, false)],
        "SMF preserves fifths but its mode flag is only major/minor"
    );
    for invalid in ["-8", "8", "many"] {
        let xml = score(&format!("<fifths>{invalid}</fifths>"));
        assert!(to_smf(xml.as_bytes()).is_err(), "accepted fifths={invalid}");
    }
    let missing_fifths = score("<mode>minor</mode>");
    assert!(to_smf(missing_fifths.as_bytes()).is_err());
}

#[test]
fn written_pitch_spelling_survives_smf_conversion_without_changing_audio_pitch() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><key><key-step>G</key-step><key-alter>-1</key-alter></key></attributes><note><pitch><step>G</step><alter>-1</alter><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let smf = to_smf(score.as_bytes()).unwrap();
    let song = midi::parse(&smf, "written-spelling.musicxml").unwrap();
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [66]
    );
    let timing = midi::score_timing(&smf).unwrap().unwrap();
    assert_eq!(
        timing.notes[0]
            .notation_lane
            .as_ref()
            .and_then(|lane| lane.pitch_spelling.clone()),
        Some(midi::NotationPitchSpelling {
            step: 4,
            alter: -1,
            octave: 4,
            accidental: None,
            accidental_smufl: None,
        })
    );
    assert_eq!(timing.notes[0].pitch, 66);
    assert_eq!(
        timing.notation_key_shape_at(0, 1, 0).unwrap().elements[0].alter,
        "-1"
    );
}

#[test]
fn explicit_note_accidental_and_smufl_survive_without_changing_midi_pitch() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><key><fifths>7</fifths></key></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><accidental smufl="accidentalQuarterToneSharpStein">quarter-sharp</accidental></note></measure></part></score-partwise>"#;
    let smf = to_smf(score.as_bytes()).unwrap();
    let song = midi::parse(&smf, "explicit-accidental.musicxml").unwrap();
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [60]
    );
    let timing = midi::score_timing(&smf).unwrap().unwrap();
    let spelling = timing.notes[0]
        .notation_lane
        .as_ref()
        .unwrap()
        .pitch_spelling
        .as_ref()
        .unwrap();
    assert_eq!(spelling.alter, 0);
    assert_eq!(spelling.accidental.as_deref(), Some("quarter-sharp"));
    assert_eq!(
        spelling.accidental_smufl.as_deref(),
        Some("accidentalQuarterToneSharpStein")
    );
    assert_eq!(timing.notes[0].pitch, 60);
}

#[test]
fn rejects_unknown_explicit_note_accidental() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><accidental>microsharp</accidental></note></measure></part></score-partwise>"#;
    assert!(to_smf(score.as_bytes()).is_err());
}

#[test]
fn preserves_staff_specific_key_signatures_without_changing_playback() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Grand staff</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><staves>2</staves><key number="1"><fifths>-2</fifths><mode>minor</mode></key><key number="2"><fifths>3</fifths><mode>major</mode></key><clef number="1"><sign>G</sign><line>2</line></clef><clef number="2"><sign>F</sign><line>4</line></clef></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><staff>1</staff></note><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><staff>2</staff></note></measure></part></score-partwise>"#;
    let smf = to_smf(score.as_bytes()).unwrap();
    let song = midi::parse(&smf, "staff-keys.musicxml").unwrap();
    let timing = midi::score_timing(&smf).unwrap().unwrap();
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [60, 60]
    );
    assert!(song.metadata[1].key_signatures.is_empty());
    assert_eq!(
        timing
            .notes
            .iter()
            .map(|note| note.notation_lane.as_ref().unwrap().key_signature)
            .collect::<Vec<_>>(),
        [
            Some(midi::NotationKeySignature {
                sharps_flats: -2,
                minor: true
            }),
            Some(midi::NotationKeySignature {
                sharps_flats: 3,
                minor: false
            }),
        ]
    );
    assert_eq!(timing.notation_key_signatures.len(), 2);
    assert_eq!(
        timing.notation_key_signature_at(0, 1, 0),
        Some(Some(midi::NotationKeySignature {
            sharps_flats: -2,
            minor: true,
        }))
    );
    assert_eq!(
        timing.notation_key_signature_at(0, 2, 0),
        Some(Some(midi::NotationKeySignature {
            sharps_flats: 3,
            minor: false,
        }))
    );
}

#[test]
fn rejects_staff_specific_key_numbers_outside_supported_staff_range() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><key number="9"><fifths>2</fifths></key></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    assert!(to_smf(score.as_bytes()).is_err());
}

#[test]
fn converts_damper_pedal_sound_and_marks_in_source_order() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Piano</part-name><midi-instrument id="I1"><midi-channel>1</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><direction><sound damper-pedal="yes"/></direction><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound damper-pedal="no"/></direction><direction><sound damper-pedal="50"/></direction></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "pedal.musicxml").unwrap();
    let controllers = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: 0,
                controller: 64,
                value,
            } => Some((event.at, value, event.source_order.unwrap())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        controllers
            .iter()
            .map(|(at, value, _)| (*at, *value))
            .collect::<Vec<_>>(),
        [(0., 127), (1., 0), (1., 64)]
    );
    let first_note = song.notes.iter().find(|note| note.pitch == 60).unwrap();
    let second_note = song.notes.iter().find(|note| note.pitch == 62).unwrap();
    assert!(controllers[0].2 < first_note.source_order.unwrap().0);
    assert!(controllers[1].2 > second_note.source_order.unwrap().1.unwrap());
    assert!(controllers[2].2 > controllers[1].2);
}

#[test]
fn converts_declared_instrument_volumes_to_midi_channel_volume() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Split</part-name><score-instrument id="A"/><score-instrument id="B"/><midi-instrument id="A"><midi-channel>1</midi-channel><volume>80</volume></midi-instrument><midi-instrument id="B"><midi-channel>2</midi-channel><volume>50.4</volume></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "volume.musicxml").unwrap();
    let volumes = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel,
                controller: 7,
                value,
            } => Some((channel, value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(volumes, [(0, 102), (1, 64)]);
}

#[test]
fn shared_channel_reasserts_route_volume_before_each_attack() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Layered</part-name><score-instrument id="A"/><score-instrument id="B"/><midi-instrument id="A"><midi-channel>1</midi-channel><midi-program>1</midi-program><volume>80</volume></midi-instrument><midi-instrument id="B"><midi-channel>1</midi-channel><midi-program>2</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "shared-volume.musicxml").unwrap();
    let volumes = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: 0,
                controller: 7,
                value,
            } => Some((event.at, value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(volumes, [(0.0, 102), (0.0, 102), (0.5, 100), (0.5, 100)]);
}

#[test]
fn applies_dynamic_midi_instrument_volume_to_its_route() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Solo</part-name><score-instrument id="A"/><midi-instrument id="A"><midi-channel>1</midi-channel><volume>80</volume></midi-instrument></score-part></part-list><part id="P1"><measure number="1" implicit="yes"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound><midi-instrument id="A"><volume>25.5</volume></midi-instrument></sound></direction><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "dynamic-volume.musicxml",
    )
    .unwrap();
    let volumes = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: 0,
                controller: 7,
                value,
            } => Some((event.at, value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(volumes, [(0., 102), (0.5, 32)]);
}

#[test]
fn applies_volume_from_standalone_sound_in_a_measure() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Solo</part-name><score-instrument id="A"/><midi-instrument id="A"><midi-channel>1</midi-channel><volume>80</volume></midi-instrument></score-part></part-list><part id="P1"><measure number="1" implicit="yes"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><sound><midi-instrument id="A"><volume>40</volume></midi-instrument></sound><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "standalone-route-volume.musicxml",
    )
    .unwrap();
    assert!(song.commands.iter().any(|event| event.command
        == Command::Controller {
            channel: 0,
            controller: 7,
            value: 51,
        }));
    assert_eq!(song.notes.len(), 1);
}

#[test]
fn rejects_invalid_dynamic_instrument_volume_values() {
    for value in ["-1", "100.1", "NaN", "invalid"] {
        let score = format!(
            r#"<score-partwise><part-list><score-part id="P1"><score-instrument id="A"/><midi-instrument id="A"/></score-part></part-list><part id="P1"><measure number="1"><direction><sound><midi-instrument id="A"><volume>{value}</volume></midi-instrument></sound></direction></measure></part></score-partwise>"#
        );
        assert!(
            to_smf(score.as_bytes()).is_err(),
            "accepted dynamic volume {value}"
        );
    }
}

#[test]
fn shared_channel_restores_dynamic_volume_for_the_next_instrument() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Layered</part-name><score-instrument id="A"/><score-instrument id="B"/><midi-instrument id="A"><midi-channel>1</midi-channel><midi-program>1</midi-program><volume>80</volume></midi-instrument><midi-instrument id="B"><midi-channel>1</midi-channel><midi-program>1</midi-program><volume>80</volume></midi-instrument></score-part></part-list><part id="P1"><measure number="1" implicit="yes"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound><midi-instrument id="A"><volume>25.5</volume></midi-instrument></sound></direction><note><instrument id="A"/><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "dynamic-shared-volume.musicxml",
    )
    .unwrap();
    let volumes = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: 0,
                controller: 7,
                value,
            } => Some((event.at, value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(volumes, [(0., 102), (0.5, 32), (0.5, 32), (1., 102)]);
}

#[test]
fn rejects_dynamic_volume_without_a_matching_instrument_id() {
    let score = r#"<score-partwise><part-list><score-part id="P1"><midi-instrument id="A"/></score-part></part-list><part id="P1"><measure number="1"><direction><sound><midi-instrument id="Missing"><volume>50</volume></midi-instrument></sound></direction></measure></part></score-partwise>"#;
    assert!(
        to_smf(score.as_bytes())
            .unwrap_err()
            .0
            .contains("sans route correspondante")
    );
}

#[test]
fn rejects_invalid_declared_instrument_volumes() {
    for value in ["-1", "100.1", "NaN", "invalid"] {
        let score = format!(
            r#"<score-partwise><part-list><score-part id="P1"><midi-instrument id="I1"><volume>{value}</volume></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#
        );
        assert!(to_smf(score.as_bytes()).is_err(), "accepted volume {value}");
    }
}

#[test]
fn converts_sound_pan_to_stereo_midi_pan_for_directions_and_measures() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Piano</part-name><midi-instrument id="I1"><midi-channel>1</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><sound pan="-90"/><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound pan="90"/></direction><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><sound pan="180"/><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "pan.musicxml").unwrap();
    let pans = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: 0,
                controller: 10,
                value,
            } => Some((event.at, value, event.source_order.unwrap())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        pans.iter()
            .map(|(at, value, _)| (*at, *value))
            .collect::<Vec<_>>(),
        [(0., 0), (0.5, 127), (1., 64)]
    );
    for (index, pan) in pans.iter().enumerate() {
        let pitch = [60, 62, 64][index];
        let note = song.notes.iter().find(|note| note.pitch == pitch).unwrap();
        assert!(pan.2 < note.source_order.unwrap().0);
    }
}

#[test]
fn rejects_sound_pan_outside_musicxml_rotation_range() {
    for pan in ["-181", "181", "NaN", "inf", "not-a-number"] {
        let score = format!(
            r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><sound pan="{pan}"/><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#
        );
        assert!(to_smf(score.as_bytes()).is_err(), "pan {pan} accepted");
    }
}

#[test]
fn routes_midi_instrument_pan_to_each_instrument_channel() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Split</part-name><score-instrument id="A"><instrument-name>Left</instrument-name></score-instrument><score-instrument id="B"><instrument-name>Right</instrument-name></score-instrument><midi-instrument id="A"><midi-channel>1</midi-channel><pan>-90</pan></midi-instrument><midi-instrument id="B"><midi-channel>2</midi-channel><pan>90</pan></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "route-pan.musicxml").unwrap();
    let pans = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel,
                controller: 10,
                value,
            } => Some((event.at, channel, value, event.source_order.unwrap())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        pans.iter()
            .map(|(at, channel, value, _)| (*at, *channel, *value))
            .collect::<Vec<_>>(),
        [(0., 0, 0), (0.5, 1, 127)]
    );
    for (pan, pitch) in pans.iter().zip([60, 64]) {
        let note = song.notes.iter().find(|note| note.pitch == pitch).unwrap();
        assert!(pan.3 < note.source_order.unwrap().0);
    }
}

#[test]
fn shared_channel_instrument_pan_is_reasserted_before_each_route_attack() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Layered</part-name><score-instrument id="A"><instrument-name>Left</instrument-name></score-instrument><score-instrument id="B"><instrument-name>Right</instrument-name></score-instrument><midi-instrument id="A"><midi-channel>1</midi-channel><midi-program>2</midi-program><pan>-90</pan></midi-instrument><midi-instrument id="B"><midi-channel>1</midi-channel><midi-program>41</midi-program><pan>90</pan></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "shared-route-pan.musicxml",
    )
    .unwrap();
    let channel = song
        .notes
        .iter()
        .find(|note| note.pitch == 60)
        .unwrap()
        .channel;
    assert_eq!(
        song.notes
            .iter()
            .find(|note| note.pitch == 64)
            .unwrap()
            .channel,
        channel
    );
    let pans = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: event_channel,
                controller: 10,
                value,
            } if event_channel == channel => Some((event.at, value, event.source_order.unwrap())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        pans.iter()
            .map(|(at, value, _)| (*at, *value))
            .collect::<Vec<_>>(),
        [(0.0, 0), (0.0, 0), (0.5, 127), (0.5, 127)]
    );
    for (pan, pitch) in pans.iter().zip([60, 64]) {
        let note = song.notes.iter().find(|note| note.pitch == pitch).unwrap();
        assert!(pan.2 < note.source_order.unwrap().0);
    }
}

#[test]
fn midi_instrument_pan_takes_priority_over_sound_pan() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Piano</part-name><midi-instrument id="I1"><midi-channel>1</midi-channel><pan>-90</pan></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><direction><sound pan="90"/></direction><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "pan-priority.musicxml").unwrap();
    let pans = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: 0,
                controller: 10,
                value,
            } => Some(value),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(pans, [0]);
}

#[test]
fn sound_midi_instrument_pan_changes_only_the_referenced_route() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Split</part-name><score-instrument id="A"><instrument-name>A</instrument-name></score-instrument><score-instrument id="B"><instrument-name>B</instrument-name></score-instrument><midi-instrument id="A"><midi-channel>1</midi-channel><pan>-90</pan></midi-instrument><midi-instrument id="B"><midi-channel>2</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound><midi-instrument id="A"><pan>90</pan></midi-instrument></sound></direction><note><instrument id="A"/><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "dynamic-route-pan.musicxml",
    )
    .unwrap();
    let channel_a = song
        .notes
        .iter()
        .find(|note| note.pitch == 60)
        .unwrap()
        .channel;
    let channel_b = song
        .notes
        .iter()
        .find(|note| note.pitch == 64)
        .unwrap()
        .channel;
    let pans = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel,
                controller: 10,
                value,
            } => Some((event.at, channel, value, event.source_order.unwrap())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        pans.iter()
            .map(|(at, channel, value, _)| (*at, *channel, *value))
            .collect::<Vec<_>>(),
        [
            (0., channel_a, 0),
            (0.5, channel_a, 127),
            (0.5, channel_a, 127)
        ]
    );
    let second_a = song.notes.iter().find(|note| note.pitch == 62).unwrap();
    assert!(
        pans[1..]
            .iter()
            .all(|pan| pan.3 < second_a.source_order.unwrap().0)
    );
    assert_eq!(channel_b, 1);
}

#[test]
fn rejects_sound_midi_instrument_pan_without_required_id() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Piano</part-name><score-instrument id="I1"><instrument-name>Piano</instrument-name></score-instrument><midi-instrument id="I1"><midi-channel>1</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><direction><sound><midi-instrument><pan>90</pan></midi-instrument></sound></direction><note><instrument id="I1"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    assert!(to_smf(score.as_bytes()).is_err());
}

#[test]
fn shared_channel_restores_dynamic_pan_after_another_route_static_pan() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Layered</part-name><score-instrument id="A"><instrument-name>Fixed left</instrument-name></score-instrument><score-instrument id="B"><instrument-name>Dynamic</instrument-name></score-instrument><midi-instrument id="A"><midi-channel>1</midi-channel><midi-program>2</midi-program><pan>-90</pan></midi-instrument><midi-instrument id="B"><midi-channel>1</midi-channel><midi-program>41</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><direction><sound pan="90"/></direction><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "shared-dynamic-pan.musicxml",
    )
    .unwrap();
    let channel = song
        .notes
        .iter()
        .find(|note| note.pitch == 60)
        .unwrap()
        .channel;
    let pans = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: event_channel,
                controller: 10,
                value,
            } if event_channel == channel => Some((event.at, value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        pans,
        [
            (0.0, 127),
            (0.0, 0),
            (0.0, 127),
            (0.0, 0),
            (0.5, 127),
            (0.5, 127)
        ]
    );
}

#[test]
fn rejects_midi_instrument_pan_outside_musicxml_rotation_range() {
    for pan in ["-181", "181", "NaN", "inf", "not-a-number"] {
        let score = format!(
            r#"<score-partwise><part-list><score-part id="P1"><midi-instrument id="I1"><pan>{pan}</pan></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#
        );
        assert!(to_smf(score.as_bytes()).is_err(), "pan {pan} accepted");
    }
}

#[test]
fn converts_soft_and_sostenuto_sound_pedals_to_their_midi_controllers() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Piano</part-name><midi-instrument id="I1"><midi-channel>1</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><direction><sound sostenuto-pedal="yes" soft-pedal="50"/></direction><direction><direction-type><pedal number="2" type="sostenuto"/></direction-type></direction><direction><direction-type><pedal number="2" type="stop"/></direction-type></direction><direction><sound sostenuto-pedal="no" soft-pedal="no"/></direction></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "piano-pedals.musicxml").unwrap();
    let controls = song
        .commands
        .iter()
        .filter_map(|event| match &event.command {
            Command::Controller {
                channel: 0,
                controller: 66 | 67,
                value,
            } => Some((
                event.at,
                match &event.command {
                    Command::Controller { controller, .. } => *controller,
                    _ => unreachable!(),
                },
                *value,
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        controls,
        [
            (0., 66, 127),
            (0., 67, 64),
            (0., 66, 127),
            (0., 66, 0),
            (0., 66, 0),
            (0., 67, 0),
        ]
    );
}

#[test]
fn free_score_export_roundtrip() {
    let mut e = crate::free_score::Editor::default();
    e.toggle(48, 60).unwrap();
    e.toggle(64, 97).unwrap();
    e.select(24);
    e.toggle(67, 110).unwrap();
    e.resize(48).unwrap();
    let direct = midi::parse(&e.midi(120, 0).unwrap(), "direct.mid").unwrap();
    let xml = e.musicxml(120, 0).unwrap();
    let imported = midi::parse(&to_smf(&xml).unwrap(), "export.musicxml").unwrap();
    let signature = |s: &midi::Song| {
        let mut rows = s
            .notes
            .iter()
            .map(|n| {
                (
                    n.pitch,
                    n.velocity,
                    (n.start * 1000.).round() as i64,
                    (n.end * 1000.).round() as i64,
                )
            })
            .collect::<Vec<_>>();
        rows.sort_unstable();
        rows
    };
    assert_eq!(
        signature(&direct),
        vec![(48, 60, 0, 500), (64, 97, 0, 500), (67, 110, 500, 1500)]
    );
    assert_eq!(signature(&imported), signature(&direct));
}

#[test]
fn converts_sound_dynamics_percent_of_midi_forte_to_note_velocity() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Piano</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><direction><sound dynamics="100"/></direction><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound dynamics="50"/></direction><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><direction><direction-type><dynamics><ff/></dynamics></direction-type></direction><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><direction><direction-type><dynamics><mf/></dynamics></direction-type><sound dynamics="200"/></direction><note><pitch><step>F</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "dynamics.musicxml").unwrap();

    assert_eq!(
        song.notes
            .iter()
            .map(|note| (note.pitch, note.velocity))
            .collect::<Vec<_>>(),
        [(60, 90), (62, 45), (64, 108), (65, 127)]
    );
}

#[test]
fn playback_offsets_resolve_sound_and_mark_dynamics_at_note_attacks() {
    let future = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><direction><offset sound="yes">2</offset><direction-type><dynamics><ff/></dynamics></direction-type><sound dynamics="50"/></direction><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><note><pitch><step>F</step><octave>4</octave></pitch><duration>1</duration><dynamics dynamics="70"/></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(future.as_bytes()).unwrap(),
        "future-dynamics.musicxml",
    )
    .unwrap();
    assert_eq!(
        song.notes
            .iter()
            .map(|note| note.velocity)
            .collect::<Vec<_>>(),
        [88, 88, 45, 70]
    );

    let negative = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>2</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><direction><offset sound="yes">-1</offset><direction-type><dynamics><mf/></dynamics></direction-type></direction><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(negative.as_bytes()).unwrap(),
        "negative-dynamics.musicxml",
    )
    .unwrap();
    assert_eq!(
        song.notes
            .iter()
            .map(|note| note.velocity)
            .collect::<Vec<_>>(),
        [88, 80]
    );

    let standalone = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>2</beats><beat-type>4</beat-type></time></attributes><sound dynamics="25"><offset sound="yes">1</offset></sound><forward><duration>1</duration></forward><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(standalone.as_bytes()).unwrap(),
        "standalone-offset-dynamics.musicxml",
    )
    .unwrap();
    assert_eq!(song.notes[0].velocity, 23);
}

#[test]
fn converts_standalone_measure_sound_dynamics() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Piano</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><sound dynamics="50"/><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "standalone-dynamics.musicxml",
    )
    .unwrap();

    assert_eq!(song.notes.len(), 1);
    assert_eq!(song.notes[0].velocity, 45);
}

#[test]
fn converts_standalone_measure_sound_tempo_and_damper() {
    let score = r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><sound tempo="60" damper-pedal="yes"/><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "standalone-sound.musicxml",
    )
    .unwrap();

    assert!((song.notes[1].start - 0.5).abs() < 1e-9);
    assert!((song.notes[2].start - 1.5).abs() < 1e-9);
    assert!(song.commands.iter().any(|event| {
        event.at == 0.5
            && event.command
                == Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127,
                }
    }));
}

#[test]
fn applies_playback_offset_to_standalone_sound_tempo_and_pedal() {
    let score = r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><sound tempo="60" damper-pedal="yes"><offset sound="yes">1</offset></sound><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><note><pitch><step>F</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "standalone-sound-offset.musicxml",
    )
    .unwrap();

    assert!((song.notes[1].start - 0.5).abs() < 1e-9);
    assert!((song.notes[2].start - 1.0).abs() < 1e-9);
    assert!((song.notes[3].start - 2.0).abs() < 1e-9);
    assert!(song.commands.iter().any(|event| {
        event.at == 1.0
            && event.command
                == Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127,
                }
    }));
}

#[test]
fn clamps_zero_sound_dynamics_to_a_nonzero_note_on_velocity() {
    let score = r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><sound dynamics="0"/><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "silent-dynamics.musicxml",
    )
    .unwrap();

    assert_eq!(song.notes[0].velocity, 1);
}

#[test]
fn rejects_invalid_sound_dynamics_values() {
    for value in ["-1", "NaN", "not-a-number"] {
        let score = format!(
            r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><sound dynamics="{value}"/><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#
        );
        assert!(
            to_smf(score.as_bytes())
                .unwrap_err()
                .0
                .contains("dynamics MusicXML invalide")
        );
    }
}

#[test]
fn routes_damper_pedal_to_each_channel_in_a_shared_patch_track() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Split</part-name><score-instrument id="A"><instrument-name>A</instrument-name></score-instrument><score-instrument id="B"><instrument-name>B</instrument-name></score-instrument><midi-instrument id="A"><midi-channel>1</midi-channel><midi-program>1</midi-program></midi-instrument><midi-instrument id="B"><midi-channel>1</midi-channel><midi-program>2</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><direction><direction-type><pedal type="start"/></direction-type></direction><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><direction><direction-type><pedal type="change"/></direction-type></direction><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><direction><direction-type><pedal type="stop"/></direction-type></direction></measure></part></score-partwise>"#;
    let smf = to_smf(score.as_bytes()).unwrap();
    let song = midi::parse(&smf, "shared-pedal.musicxml").unwrap();
    let pedal = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: 0,
                controller: 64,
                value,
            } => Some((event.at, value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        pedal,
        [
            (0.0, 127),
            (0.0, 127),
            (0.5, 0),
            (0.5, 127),
            (0.5, 0),
            (0.5, 127),
            (1.0, 0),
            (1.0, 0),
        ]
    );
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [60, 64]
    );
    assert_eq!(song.tracks, 4);
}

#[test]
fn rejects_musicxml_damper_values_outside_the_defined_percentage_range() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Piano</part-name></score-part></part-list><part id="P1"><measure number="1"><direction><sound damper-pedal="101"/></direction><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let error = to_smf(score.as_bytes()).unwrap_err();
    assert!(error.0.contains("damper-pedal hors limites"));
}

#[test]
fn applies_only_playback_offsets_and_honors_negative_sound_offset_override() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Piano</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><direction><offset>2</offset><sound damper-pedal="yes"/></direction><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><direction><offset sound="yes">2</offset><sound damper-pedal="no"><offset>-1</offset></sound></direction><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><direction><offset sound="yes">2</offset><sound damper-pedal="yes"><offset sound="yes">-1</offset></sound></direction></measure><measure number="2"><direction><offset sound="yes">-1</offset><sound damper-pedal="yes"/></direction><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "offset.musicxml").unwrap();
    let pedal = song
        .commands
        .iter()
        .filter_map(|event| match &event.command {
            Command::Controller {
                channel: 0,
                controller: 64,
                value,
            } => Some((event.at, *value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(pedal, [(0., 127), (0.5, 0), (0.5, 127), (1.5, 127)]);

    let before_origin = score.replace("<offset>2</offset>", "<offset sound=\"yes\">-1</offset>");
    assert!(
        to_smf(before_origin.as_bytes())
            .unwrap_err()
            .0
            .contains("position MIDI hors limites")
    );
}

#[test]
fn routes_notes_to_declared_instruments_and_selects_midi_banks() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Split</part-name><score-instrument id="P1-A"><instrument-name>One</instrument-name></score-instrument><score-instrument id="P1-B"><instrument-name>Two</instrument-name></score-instrument><midi-instrument id="P1-A"><midi-channel>1</midi-channel><midi-bank>129</midi-bank><midi-program>2</midi-program></midi-instrument><midi-instrument id="P1-B"><midi-channel>2</midi-channel><midi-bank>257</midi-bank><midi-program>41</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><note><instrument id="P1-A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="P1-B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "routes.musicxml").unwrap();
    assert_eq!(song.notes.len(), 2);
    assert_eq!((song.notes[0].pitch, song.notes[0].channel), (60, 0));
    assert_eq!((song.notes[1].pitch, song.notes[1].channel), (64, 1));
    assert!(song.commands.iter().any(|event| event.command
        == Command::Controller {
            channel: 0,
            controller: 0,
            value: 1
        }));
    assert!(song.commands.iter().any(|event| event.command
        == Command::Controller {
            channel: 0,
            controller: 32,
            value: 0
        }));
    assert!(song.commands.iter().any(|event| event.command
        == Command::Controller {
            channel: 1,
            controller: 0,
            value: 2
        }));
    assert!(song.commands.iter().any(|event| event.command
        == Command::Controller {
            channel: 1,
            controller: 32,
            value: 0
        }));
    assert!(song.commands.iter().any(|event| event.command
        == Command::Program {
            channel: 0,
            program: 1
        }));
    assert!(song.commands.iter().any(|event| event.command
        == Command::Program {
            channel: 1,
            program: 40
        }));
}

#[test]
fn converts_unpitched_percussion_using_declared_midi_note_numbers() {
    use crate::playback::{Action, Timeline};

    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Drums</part-name><score-instrument id="P1-K"><instrument-name>Kick</instrument-name></score-instrument><score-instrument id="P1-S"><instrument-name>Snare</instrument-name></score-instrument><midi-instrument id="P1-K"><midi-channel>10</midi-channel><midi-program>1</midi-program><midi-unpitched>37</midi-unpitched></midi-instrument><midi-instrument id="P1-S"><midi-channel>10</midi-channel><midi-program>1</midi-program><midi-unpitched>39</midi-unpitched></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><note><instrument id="P1-K"/><unpitched><display-step>C</display-step><display-octave>4</display-octave></unpitched><duration>1</duration><voice>1</voice></note><note><instrument id="P1-S"/><unpitched><display-step>D</display-step><display-octave>4</display-octave></unpitched><duration>1</duration><voice>1</voice></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "drums.musicxml").unwrap();

    assert_eq!(
        song.notes
            .iter()
            .map(|note| (note.pitch, note.channel))
            .collect::<Vec<_>>(),
        [(36, 9), (38, 9)]
    );
    assert!(song.commands.iter().any(|event| event.command
        == Command::Program {
            channel: 9,
            program: 0
        }));
    let mut timeline = Timeline::new(&song);
    assert!(timeline.advance(0.).iter().any(|action| matches!(
        action,
        Action::NoteOn {
            channel: 9,
            pitch: 36 | 38,
            ..
        }
    )));
}

#[test]
fn unpitched_notes_require_a_valid_midi_unpitched_mapping() {
    let missing = r#"<score-partwise><part-list><score-part id="P1"><midi-instrument id="P1-I"><midi-channel>10</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><note><unpitched><display-step>C</display-step><display-octave>4</display-octave></unpitched><duration>1</duration></note></measure></part></score-partwise>"#;
    assert!(
        to_smf(missing.as_bytes())
            .unwrap_err()
            .to_string()
            .contains("midi-unpitched déclaré")
    );

    let invalid = r#"<score-partwise><part-list><score-part id="P1"><midi-instrument id="P1-I"><midi-channel>10</midi-channel><midi-unpitched>129</midi-unpitched></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><note><unpitched><display-step>C</display-step><display-octave>4</display-octave></unpitched><duration>1</duration></note></measure></part></score-partwise>"#;
    assert!(
        to_smf(invalid.as_bytes())
            .unwrap_err()
            .to_string()
            .contains("midi-unpitched hors limites")
    );
}

#[test]
fn applies_dynamic_unpitched_mappings_by_route_in_both_sound_forms() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Drums</part-name><score-instrument id="K"/><score-instrument id="S"/><midi-instrument id="K"><midi-channel>10</midi-channel><midi-program>1</midi-program><midi-unpitched>37</midi-unpitched></midi-instrument><midi-instrument id="S"><midi-channel>10</midi-channel><midi-program>1</midi-program><midi-unpitched>40</midi-unpitched></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><instrument id="K"/><unpitched><display-step>C</display-step><display-octave>4</display-octave></unpitched><duration>1</duration></note><sound><midi-instrument id="K"><midi-unpitched>39</midi-unpitched></midi-instrument></sound><note><instrument id="K"/><unpitched><display-step>C</display-step><display-octave>4</display-octave></unpitched><duration>1</duration></note><direction><sound><midi-instrument id="K"><midi-unpitched>41</midi-unpitched></midi-instrument></sound></direction><note><instrument id="K"/><unpitched><display-step>C</display-step><display-octave>4</display-octave></unpitched><duration>1</duration></note><note><instrument id="S"/><unpitched><display-step>D</display-step><display-octave>4</display-octave></unpitched><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "dynamic-drums.musicxml").unwrap();
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [36, 38, 40, 39]
    );
    assert!(song.notes.iter().all(|note| note.channel == 9));
}

#[test]
fn rejects_invalid_dynamic_unpitched_ids_and_values() {
    let wrap = |change: &str| {
        format!(
            r#"<score-partwise version="4.0"><part-list><score-part id="P1"><score-instrument id="A"/><midi-instrument id="A"><midi-channel>10</midi-channel><midi-unpitched>37</midi-unpitched></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><direction><sound>{change}</sound></direction><note><instrument id="A"/><unpitched><display-step>C</display-step><display-octave>4</display-octave></unpitched><duration>1</duration></note></measure></part></score-partwise>"#
        )
    };
    for (change, expected) in [
        (
            r#"<midi-instrument id="missing"><midi-unpitched>40</midi-unpitched></midi-instrument>"#,
            "sans route correspondante",
        ),
        (
            r#"<midi-instrument><midi-unpitched>40</midi-unpitched></midi-instrument>"#,
            "midi-instrument dynamique sans id",
        ),
        (
            r#"<midi-instrument id="A"><midi-unpitched>129</midi-unpitched></midi-instrument>"#,
            "midi-unpitched hors limites",
        ),
        (
            r#"<midi-instrument id="A"><midi-unpitched>39</midi-unpitched></midi-instrument><midi-instrument id="A"><midi-unpitched>40</midi-unpitched></midi-instrument>"#,
            "midi-unpitched de route dupliqué",
        ),
    ] {
        let error = to_smf(wrap(change).as_bytes()).unwrap_err();
        assert!(error.0.contains(expected), "{error}");
    }
}

#[test]
fn configures_shared_channel_before_each_note_instrument() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Shared</part-name><score-instrument id="P1-A"><instrument-name>One</instrument-name></score-instrument><score-instrument id="P1-B"><instrument-name>Two</instrument-name></score-instrument><midi-instrument id="P1-A"><midi-channel>1</midi-channel><midi-bank>129</midi-bank><midi-program>2</midi-program></midi-instrument><midi-instrument id="P1-B"><midi-channel>1</midi-channel><midi-program>41</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><note><instrument id="P1-A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="P1-B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let smf = to_smf(score.as_bytes()).unwrap();
    let song = midi::parse(&smf, "shared.musicxml").unwrap();
    let events = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Program {
                channel: 0,
                program,
            } => Some((event.at, program)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(events, [(0., 1), (0.5, 40)]);
    let bank_events = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: 0,
                controller,
                value,
            } if controller == 0 || controller == 32 => Some((event.at, controller, value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        bank_events,
        [
            (0.0, 0, 1),
            (0.0, 32, 0),
            (0.0, 0, 1),
            (0.0, 32, 0),
            (0.5, 0, 0),
            (0.5, 32, 0),
            (0.5, 0, 0),
            (0.5, 32, 0),
        ]
    );
    assert_eq!(
        song.notes
            .iter()
            .map(|note| (note.pitch, note.channel))
            .collect::<Vec<_>>(),
        [(60, 0), (64, 0)]
    );
    assert!(song.notes.iter().all(|note| note.source_order.is_some()));
    assert!(
        song.commands
            .iter()
            .all(|event| event.source_order.is_some())
    );
    let second_note = song.notes.iter().find(|note| note.pitch == 64).unwrap();
    let second_program = song
        .commands
        .iter()
        .find(|event| {
            event.command
                == Command::Program {
                    channel: 0,
                    program: 40,
                }
        })
        .unwrap();
    assert!(second_program.source_order < second_note.source_order.map(|order| order.0));
}

#[test]
fn applies_dynamic_bank_and_program_changes_to_shared_musicxml_routes() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Layered</part-name><score-instrument id="A"/><score-instrument id="B"/><midi-instrument id="A"><midi-channel>1</midi-channel><midi-bank>1</midi-bank><midi-program>1</midi-program></midi-instrument><midi-instrument id="B"><midi-channel>1</midi-channel><midi-bank>1</midi-bank><midi-program>1</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound><midi-instrument id="A"><midi-bank>129</midi-bank><midi-program>5</midi-program></midi-instrument></sound></direction><note><instrument id="A"/><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="A"/><pitch><step>F</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "dynamic-routes.musicxml",
    )
    .unwrap();
    let programs = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Program {
                channel: 0,
                program,
            } => Some((event.at, program)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(programs, [(0., 0), (0.5, 4), (0.5, 4), (1., 0), (1.5, 4)]);
    let banks = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: 0,
                controller: 0 | 32,
                value,
            } => Some((event.at, event.command.clone(), value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(banks.iter().any(|(at, command, value)| {
        *at == 0.5
            && *value == 1
            && *command
                == Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 1,
                }
    }));
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [60, 62, 64, 65]
    );
}

#[test]
fn applies_dynamic_route_patch_from_standalone_sound() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Solo</part-name><score-instrument id="A"/><midi-instrument id="A"><midi-channel>1</midi-channel><midi-bank>1</midi-bank><midi-program>1</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>2</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><sound><midi-instrument id="A"><midi-bank>129</midi-bank></midi-instrument><midi-instrument id="A"><midi-program>2</midi-program></midi-instrument></sound><note><instrument id="A"/><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "sound-patch.musicxml").unwrap();
    let programs = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Program {
                channel: 0,
                program,
            } => Some((event.at, program)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(programs, [(0., 0), (0.5, 1)]);
    assert!(song.commands.iter().any(|event| {
        event.at == 0.5
            && event.command
                == Command::Controller {
                    channel: 0,
                    controller: 0,
                    value: 1,
                }
    }));
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [60, 62]
    );
}

#[test]
fn shared_route_bank_only_update_stays_pending_until_program_change() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Layered</part-name><score-instrument id="A"/><score-instrument id="B"/><midi-instrument id="A"><midi-channel>1</midi-channel><midi-bank>1</midi-bank><midi-program>1</midi-program></midi-instrument><midi-instrument id="B"><midi-channel>1</midi-channel><midi-bank>1</midi-bank><midi-program>2</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound><midi-instrument id="A"><midi-bank>257</midi-bank></midi-instrument></sound></direction><note><instrument id="A"/><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound><midi-instrument id="A"><midi-program>3</midi-program></midi-instrument></sound></direction><note><instrument id="A"/><pitch><step>F</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "pending-bank.musicxml").unwrap();
    let programs = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Program {
                channel: 0,
                program,
            } => Some((event.at, program)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(programs, [(0., 0), (0.5, 0), (1., 1), (1.5, 2), (1.5, 2)]);
    let bank_msb = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel: 0,
                controller: 0,
                value,
            } => Some((event.at, value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        bank_msb,
        [
            (0.0, 0),
            (0.0, 0),
            (0.0, 0),
            (0.5, 2),
            (0.5, 0),
            (0.5, 2),
            (0.5, 2),
            (0.5, 0),
            (0.5, 2),
            (0.5, 2),
            (0.5, 0),
            (0.5, 2),
            (1.0, 0),
            (1.0, 0),
            (1.0, 0),
            (1.5, 2),
            (1.5, 2),
            (1.5, 2),
        ]
    );
}

#[test]
fn rejects_invalid_dynamic_musicxml_patch_references_and_values() {
    let wrap = |change: &str| {
        format!(
            r#"<score-partwise version="4.0"><part-list><score-part id="P1"><score-instrument id="A"/><midi-instrument id="A"><midi-channel>1</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><direction><sound>{change}</sound></direction><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#
        )
    };
    for (change, expected) in [
        (
            r#"<midi-instrument id="missing"><midi-program>2</midi-program></midi-instrument>"#,
            "sans route correspondante",
        ),
        (
            r#"<midi-instrument><midi-bank>1</midi-bank></midi-instrument>"#,
            "midi-instrument dynamique sans id",
        ),
        (
            r#"<midi-instrument id="A"><midi-bank>16385</midi-bank></midi-instrument>"#,
            "midi-bank hors limites",
        ),
        (
            r#"<midi-instrument id="A"><midi-program>129</midi-program></midi-instrument>"#,
            "midi-program hors limites",
        ),
        (
            r#"<midi-instrument id="A"><midi-program>2</midi-program></midi-instrument><midi-instrument id="A"><midi-program>3</midi-program></midi-instrument>"#,
            "programme de route dupliqué",
        ),
    ] {
        let error = to_smf(wrap(change).as_bytes()).unwrap_err();
        assert!(error.0.contains(expected), "{error}");
    }
}

#[test]
fn routes_dynamic_musicxml_channels_and_patch_controls() {
    let score = |placement: &str| {
        format!(
            r#"<score-partwise version="4.0"><part-list><score-part id="P1"><score-instrument id="A"/><midi-instrument id="A"><midi-channel>1</midi-channel><midi-bank>1</midi-bank><midi-program>1</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note>{placement}<note><instrument id="A"/><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#
        )
    };
    for placement in [
        r#"<sound damper-pedal="yes"><midi-instrument id="A"><midi-channel>2</midi-channel><midi-bank>129</midi-bank><midi-program>5</midi-program><volume>50</volume><pan>45</pan></midi-instrument></sound>"#,
        r#"<direction><sound damper-pedal="yes"><midi-instrument id="A"><midi-channel>2</midi-channel><midi-bank>129</midi-bank><midi-program>5</midi-program><volume>50</volume><pan>45</pan></midi-instrument></sound></direction>"#,
    ] {
        let song = midi::parse(
            &to_smf(score(placement).as_bytes()).unwrap(),
            "dynamic-channel.musicxml",
        )
        .unwrap();
        assert_eq!(
            song.notes
                .iter()
                .map(|note| (note.pitch, note.channel))
                .collect::<Vec<_>>(),
            [(60, 0), (62, 1)]
        );
        assert!(song.commands.iter().any(|event| {
            event.command
                == Command::Program {
                    channel: 1,
                    program: 4,
                }
        }));
        assert!(song.commands.iter().any(|event| {
            event.command
                == Command::Controller {
                    channel: 1,
                    controller: 0,
                    value: 1,
                }
        }));
        assert!(song.commands.iter().any(|event| {
            event.command
                == Command::Controller {
                    channel: 1,
                    controller: 7,
                    value: 64,
                }
        }));
        assert!(song.commands.iter().any(|event| {
            matches!(
                event.command,
                Command::Controller {
                    channel: 1,
                    controller: 10,
                    ..
                }
            )
        }));
        assert!(song.commands.iter().any(|event| {
            event.command
                == Command::Controller {
                    channel: 0,
                    controller: 64,
                    value: 127,
                }
        }));
        assert!(song.commands.iter().any(|event| {
            event.command
                == Command::Controller {
                    channel: 1,
                    controller: 64,
                    value: 127,
                }
        }));
    }
}

#[test]
fn tied_musicxml_note_keeps_attack_channel_after_route_change() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><score-instrument id="A"/><midi-instrument id="A"><midi-channel>1</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="start"/></note><sound><midi-instrument id="A"><midi-channel>2</midi-channel></midi-instrument></sound></measure><measure number="2"><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="stop"/></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "dynamic-tie.musicxml").unwrap();
    assert_eq!(song.notes.len(), 1);
    assert_eq!(song.notes[0].channel, 0);
    assert!((song.notes[0].end - song.notes[0].start - 1.).abs() < 1e-6);
}

#[test]
fn dynamic_musicxml_channel_collision_restores_each_route_program() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><score-instrument id="A"/><score-instrument id="B"/><midi-instrument id="A"><midi-channel>1</midi-channel><midi-program>1</midi-program></midi-instrument><midi-instrument id="B"><midi-channel>2</midi-channel><midi-program>41</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><sound><midi-instrument id="A"><midi-channel>2</midi-channel></midi-instrument></sound><note><instrument id="A"/><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "dynamic-collision.musicxml",
    )
    .unwrap();
    assert_eq!(
        song.notes
            .iter()
            .map(|note| (note.pitch, note.channel))
            .collect::<Vec<_>>(),
        [(60, 0), (62, 1), (64, 1)]
    );
    let channel_one_programs = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Program {
                channel: 1,
                program,
            } => Some((event.at, program)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(channel_one_programs, [(0.5, 0), (1., 40)]);
}

#[test]
fn rejects_invalid_dynamic_musicxml_channels() {
    let wrap = |change: &str| {
        format!(
            r#"<score-partwise version="4.0"><part-list><score-part id="P1"><score-instrument id="A"/><midi-instrument id="A"><midi-channel>1</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><direction><sound>{change}</sound></direction><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#
        )
    };
    for (change, expected) in [
        (
            r#"<midi-instrument id="A"><midi-channel>17</midi-channel></midi-instrument>"#,
            "midi-channel hors limites",
        ),
        (
            r#"<midi-instrument id="missing"><midi-channel>2</midi-channel></midi-instrument>"#,
            "sans route correspondante",
        ),
        (
            r#"<midi-instrument id="A"><midi-channel>2</midi-channel></midi-instrument><midi-instrument id="A"><midi-channel>3</midi-channel></midi-instrument>"#,
            "canal de route dupliqué",
        ),
    ] {
        let error = to_smf(wrap(change).as_bytes()).unwrap_err();
        assert!(error.0.contains(expected), "{error}");
    }
}

#[test]
fn playback_offsets_route_notes_by_musical_time_and_preserve_attack_channel() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><score-instrument id="A"/><midi-instrument id="A"><midi-channel>1</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><direction><offset sound="yes">2</offset><sound><midi-instrument id="A"><midi-channel>2</midi-channel><midi-program>2</midi-program></midi-instrument></sound></direction><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="A"/><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="A"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound damper-pedal="yes"/></direction><note><instrument id="A"/><pitch><step>F</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "offset-channel.musicxml",
    )
    .unwrap();
    assert_eq!(
        song.notes
            .iter()
            .map(|note| (note.pitch, note.channel))
            .collect::<Vec<_>>(),
        [(60, 0), (62, 0), (64, 1), (65, 1)]
    );
    assert!(song.commands.iter().any(|event| event.at == 1.
        && event.command
            == Command::Program {
                channel: 1,
                program: 1,
            }));
    let pedal_channels = song
        .commands
        .iter()
        .filter_map(|event| match event.command {
            Command::Controller {
                channel,
                controller: 64,
                value: 127,
            } if event.at == 1.5 => Some(channel),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(pedal_channels, [0, 1, 1]);
}

#[test]
fn offset_route_change_restores_each_shared_bank_and_program() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><score-instrument id="A"/><score-instrument id="B"/><midi-instrument id="A"><midi-channel>1</midi-channel><midi-bank>1</midi-bank><midi-program>1</midi-program></midi-instrument><midi-instrument id="B"><midi-channel>2</midi-channel><midi-bank>2</midi-bank><midi-program>2</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="B"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="A"/><pitch><step>G</step><octave>4</octave></pitch><duration>1</duration></note><direction><offset sound="yes">-1</offset><sound><midi-instrument id="A"><midi-channel>2</midi-channel><midi-bank>129</midi-bank><midi-program>6</midi-program></midi-instrument></sound></direction><note><instrument id="B"/><pitch><step>F</step><octave>4</octave></pitch><duration>1</duration></note><note><instrument id="A"/><pitch><step>A</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(score.as_bytes()).unwrap(),
        "offset-shared-patch.musicxml",
    )
    .unwrap();

    assert_eq!(
        song.notes
            .iter()
            .map(|note| (note.pitch, note.channel, note.start))
            .collect::<Vec<_>>(),
        [
            (60, 0, 0.0),
            (64, 1, 0.5),
            (67, 0, 1.0),
            (65, 1, 1.5),
            (69, 1, 2.0),
        ]
    );

    let patch_at = |at: f64| {
        song.commands
            .iter()
            .filter(|event| event.at == at)
            .filter_map(|event| match event.command {
                Command::Controller {
                    channel: 1,
                    controller: 0 | 32,
                    value,
                } => Some((event.source_order.unwrap(), event.command.clone(), value)),
                Command::Program {
                    channel: 1,
                    program,
                } => Some((event.source_order.unwrap(), event.command.clone(), program)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let original_route_patch = patch_at(1.5);
    assert_eq!(original_route_patch.len(), 7, "{original_route_patch:?}");
    assert_eq!(
        original_route_patch[0].1,
        Command::Controller {
            channel: 1,
            controller: 0,
            value: 0,
        }
    );
    assert_eq!(
        original_route_patch[1].1,
        Command::Controller {
            channel: 1,
            controller: 32,
            value: 1,
        }
    );
    assert_eq!(
        original_route_patch[2].1,
        Command::Controller {
            channel: 1,
            controller: 0,
            value: 0,
        }
    );

    let moved_route_patch = patch_at(2.0);
    assert_eq!(moved_route_patch.len(), 7, "{moved_route_patch:?}");
    assert_eq!(
        moved_route_patch[0].1,
        Command::Controller {
            channel: 1,
            controller: 0,
            value: 1,
        }
    );
    assert_eq!(
        moved_route_patch[1].1,
        Command::Controller {
            channel: 1,
            controller: 32,
            value: 0,
        }
    );
    assert_eq!(
        moved_route_patch[2].1,
        Command::Controller {
            channel: 1,
            controller: 0,
            value: 1,
        }
    );
    assert!(original_route_patch[0].0 < original_route_patch[1].0);
    assert!(original_route_patch[1].0 < original_route_patch[2].0);
    assert!(moved_route_patch[0].0 < moved_route_patch[1].0);
    assert!(moved_route_patch[1].0 < moved_route_patch[2].0);
}

#[test]
fn standalone_and_negative_playback_offsets_route_by_tick_then_source_order() {
    let standalone = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><score-instrument id="A"/><midi-instrument id="A"><midi-channel>1</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions></attributes><sound><offset sound="yes">2</offset><midi-instrument id="A"><midi-channel>2</midi-channel></midi-instrument></sound><forward><duration>2</duration></forward><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(standalone.as_bytes()).unwrap(),
        "standalone-offset-channel.musicxml",
    )
    .unwrap();
    assert_eq!(song.notes.len(), 1);
    assert_eq!(song.notes[0].channel, 1);

    let negative = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><score-instrument id="A"/><midi-instrument id="A"><midi-channel>1</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>2</beats><beat-type>4</beat-type></time></attributes><note><instrument id="A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note><direction><offset sound="yes">-1</offset><sound><midi-instrument id="A"><midi-channel>2</midi-channel><midi-program>3</midi-program></midi-instrument></sound></direction><note><instrument id="A"/><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(negative.as_bytes()).unwrap(),
        "negative-offset-channel.musicxml",
    )
    .unwrap();
    assert_eq!(
        song.notes
            .iter()
            .map(|note| (note.pitch, note.channel))
            .collect::<Vec<_>>(),
        [(60, 0), (62, 1)]
    );
    assert!(song.notes[0].end > song.notes[0].start);
    assert!(song.commands.iter().any(|event| event.at == 0.
        && event.command
            == Command::Program {
                channel: 1,
                program: 2,
            }));

    let across_bar = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><score-instrument id="A"/><midi-instrument id="A"><midi-channel>1</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><forward><duration>3</duration></forward><direction><offset sound="yes">1</offset><sound><midi-instrument id="A"><midi-channel>2</midi-channel></midi-instrument></sound></direction></measure><measure number="2"><note><instrument id="A"/><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(
        &to_smf(across_bar.as_bytes()).unwrap(),
        "offset-channel-across-bar.musicxml",
    )
    .unwrap();
    assert_eq!(song.notes.len(), 1);
    assert_eq!(song.notes[0].channel, 1);
    assert_eq!(song.notes[0].start, 2.);
}

#[test]
fn ties_same_pitch_independently_per_instrument_route() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Layered</part-name><score-instrument id="P1-A"><instrument-name>One</instrument-name></score-instrument><score-instrument id="P1-B"><instrument-name>Two</instrument-name></score-instrument><midi-instrument id="P1-A"><midi-channel>1</midi-channel><midi-program>2</midi-program></midi-instrument><midi-instrument id="P1-B"><midi-channel>2</midi-channel><midi-program>41</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><note><instrument id="P1-A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><voice>1</voice><tie type="start"/></note><note><chord/><instrument id="P1-B"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><voice>1</voice><tie type="start"/></note></measure><measure number="2"><note><instrument id="P1-A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><voice>1</voice><tie type="stop"/></note><note><chord/><instrument id="P1-B"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><voice>1</voice><tie type="stop"/></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "route-ties.musicxml").unwrap();
    assert_eq!(song.notes.len(), 2);
    assert_eq!(
        song.notes
            .iter()
            .map(|note| note.channel)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    assert!(
        song.notes
            .iter()
            .all(|note| (note.end - note.start - 1.0).abs() < 1e-6)
    );
}

#[test]
fn rejects_undeclared_note_instrument_references_and_invalid_banks() {
    let unknown = r#"<score-partwise><part-list><score-part id="P1"><score-instrument id="P1-A"><instrument-name>A</instrument-name></score-instrument></score-part></part-list><part id="P1"><measure number="1"><note><instrument id="missing"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    assert!(to_smf(unknown.as_bytes()).is_err());
    let ambiguous = r#"<score-partwise><part-list><score-part id="P1"><score-instrument id="P1-A"><instrument-name>A</instrument-name></score-instrument><score-instrument id="P1-B"><instrument-name>B</instrument-name></score-instrument></score-part></part-list><part id="P1"><measure number="1"><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    assert!(to_smf(ambiguous.as_bytes()).is_err());
    let invalid_bank = r#"<score-partwise><part-list><score-part id="P1"><midi-instrument id="P1-A"><midi-bank>16385</midi-bank></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    assert!(to_smf(invalid_bank.as_bytes()).is_err());
    let invalid_program = r#"<score-partwise><part-list><score-part id="P1"><midi-instrument id="P1-A"><midi-program>129</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    assert!(to_smf(invalid_program.as_bytes()).is_err());
    let invalid_channel = r#"<score-partwise><part-list><score-part id="P1"><midi-instrument id="P1-A"><midi-channel>17</midi-channel></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    assert!(to_smf(invalid_channel.as_bytes()).is_err());
    let missing_assignment_id = r#"<score-partwise><part-list><score-part id="P1"><score-instrument id="P1-A"><instrument-name>A</instrument-name></score-instrument><midi-instrument><midi-program>2</midi-program></midi-instrument></score-part></part-list><part id="P1"><measure number="1"><note><instrument id="P1-A"/><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    assert!(to_smf(missing_assignment_id.as_bytes()).is_err());
}

#[test]
fn dacapo_returns_to_the_start_and_fine_stops_after_the_return() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1">
<measure number="1" implicit="yes"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure>
<measure number="2" implicit="yes"><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound fine="yes"/></direction></measure>
<measure number="3" implicit="yes"><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound dacapo="yes"/></direction></measure>
</part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "da-capo.musicxml").unwrap();
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [60, 62, 64, 60, 62]
    );
    assert_eq!(
        song.notes.iter().map(|note| note.start).collect::<Vec<_>>(),
        [0., 0.5, 1., 1.5, 2.]
    );
}

#[test]
fn dal_segno_al_coda_jumps_to_named_markers_after_the_return() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1">
<measure number="1" implicit="yes"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><direction><sound segno="S"/></direction><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure>
<measure number="2" implicit="yes"><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note></measure>
<measure number="3" implicit="yes"><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note></measure>
<measure number="4" implicit="yes"><note><pitch><step>F</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound dalsegno="S"/></direction></measure>
<measure number="5" implicit="yes"><note><pitch><step>G</step><octave>4</octave></pitch><duration>1</duration></note></measure>
<measure number="6" implicit="yes"><note><pitch><step>A</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound tocoda="C"/></direction></measure>
<measure number="7" implicit="yes"><direction><sound coda="C"/></direction><note><pitch><step>B</step><octave>4</octave></pitch><duration>1</duration></note></measure>
</part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "dal-segno.musicxml").unwrap();
    assert_eq!(
        song.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(),
        [60, 62, 64, 65, 60, 62, 64, 65, 67, 69, 71]
    );
}

#[test]
fn rejects_ambiguous_or_unsupported_navigation_instead_of_ignoring_it() {
    let wrap = |content: &str| {
        format!(
            r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes>{content}</measure></part></score-partwise>"#
        )
    };
    for (content, expected_error) in [
        (
            r#"<direction><sound dacapo="yes"/></direction><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note>"#,
            "non placé en fin de mesure",
        ),
        (
            r#"<direction><sound dalsegno="missing"/></direction>"#,
            "cible dalsegno absente",
        ),
        (
            r#"<direction><sound dacapo="yes" time-only="2,1"/></direction>"#,
            "strictement croissant",
        ),
        (
            r#"<direction><sound fine=""/></direction>"#,
            "fine MusicXML vide",
        ),
        (
            r#"<direction><sound fine="2"/></direction>"#,
            "durée numérique de sound fine non prise en charge",
        ),
    ] {
        let score = wrap(content);
        let error = to_smf(score.as_bytes()).unwrap_err();
        assert!(error.0.contains(expected_error), "{error}");
    }

    let repeats_and_jump = r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1">
<measure number="1"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><barline location="left"><repeat direction="forward"/></barline><direction><sound segno="S"/></direction><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure>
<measure number="2"><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><direction><sound dalsegno="S"/></direction><barline location="right"><repeat direction="backward"/></barline></measure>
</part></score-partwise>"#;
    let error = to_smf(repeats_and_jump.as_bytes()).unwrap_err();
    assert!(error.0.contains("combinée aux repeats/endings"));
}

#[test]
fn plays_simple_backward_repeat_twice_by_default() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1"><measure number="1" implicit="yes"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure><measure number="2" implicit="yes"><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration><voice>1</voice></note><barline location="right"><repeat direction="backward"/></barline></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "repeat.musicxml").unwrap();
    let mut notes = song
        .notes
        .iter()
        .map(|note| (note.pitch, note.start))
        .collect::<Vec<_>>();
    notes.sort_by(|left, right| left.1.total_cmp(&right.1));
    assert_eq!(notes, [(60, 0.), (62, 0.5), (60, 1.), (62, 1.5)]);
    assert!((song.duration - 2.).abs() < 1e-6);
}

#[test]
fn explicit_repeat_passes_apply_to_all_parts() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"><part-name>Upper</part-name></score-part><score-part id="P2"><part-name>Lower</part-name></score-part></part-list><part id="P1"><measure number="1" implicit="yes"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure><measure number="2" implicit="yes"><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><barline location="right"><repeat direction="backward" times="3"/></barline></measure></part><part id="P2"><measure number="1" implicit="yes"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>E</step><octave>3</octave></pitch><duration>1</duration></note></measure><measure number="2" implicit="yes"><note><pitch><step>F</step><octave>3</octave></pitch><duration>1</duration></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "parts-repeat.musicxml").unwrap();

    assert_eq!(song.notes.len(), 12);
    for (pitch, starts) in [
        (60, vec![0., 1., 2.]),
        (62, vec![0.5, 1.5, 2.5]),
        (52, vec![0., 1., 2.]),
        (53, vec![0.5, 1.5, 2.5]),
    ] {
        let mut actual = song
            .notes
            .iter()
            .filter(|note| note.pitch == pitch)
            .map(|note| note.start)
            .collect::<Vec<_>>();
        actual.sort_by(f64::total_cmp);
        assert_eq!(actual, starts, "repeat expansion for pitch {pitch}");
    }
}

#[test]
fn nested_repeats_expand_inner_loop_on_each_outer_pass() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1" implicit="yes"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><barline location="left"><repeat direction="forward"/></barline><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure><measure number="2" implicit="yes"><barline location="left"><repeat direction="forward"/></barline><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><barline location="right"><repeat direction="backward"/></barline></measure><measure number="3" implicit="yes"><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><barline location="right"><repeat direction="backward" times="2"/></barline></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "nested-repeat.musicxml").unwrap();
    let mut actual = song
        .notes
        .iter()
        .map(|note| (note.pitch, note.start))
        .collect::<Vec<_>>();
    actual.sort_by(|left, right| left.1.total_cmp(&right.1));
    assert_eq!(
        actual,
        [
            (60, 0.),
            (62, 0.5),
            (62, 1.),
            (64, 1.5),
            (60, 2.),
            (62, 2.5),
            (62, 3.),
            (64, 3.5),
        ]
    );
}

#[test]
fn first_and_second_endings_select_their_repeat_passes() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1">
<measure number="1" implicit="yes"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><barline location="left"><repeat direction="forward"/></barline><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure>
<measure number="2" implicit="yes"><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note></measure>
<measure number="3" implicit="yes"><barline location="left"><ending number="1" type="start"/></barline><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><barline location="right"><ending number="1" type="stop"/><repeat direction="backward"/></barline></measure>
<measure number="4" implicit="yes"><barline location="left"><ending number="2" type="start"/></barline><note><pitch><step>F</step><octave>4</octave></pitch><duration>1</duration></note><barline location="right"><ending number="2" type="discontinue"/></barline></measure>
</part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "volta.musicxml").unwrap();
    let mut actual = song
        .notes
        .iter()
        .map(|note| (note.pitch, note.start))
        .collect::<Vec<_>>();
    actual.sort_by(|left, right| left.1.total_cmp(&right.1));
    assert_eq!(
        actual,
        [
            (60, 0.),
            (62, 0.5),
            (64, 1.),
            (60, 1.5),
            (62, 2.),
            (65, 2.5)
        ]
    );
    assert!((song.duration - 3.).abs() < 1e-6);
}

#[test]
fn skipped_first_ending_still_repeats_until_the_final_pass() {
    let score = r#"<score-partwise version="4.0"><part-list><score-part id="P1"/></part-list><part id="P1">
<measure number="1" implicit="yes"><attributes><divisions>1</divisions><time><beats>1</beats><beat-type>4</beat-type></time></attributes><barline location="left"><repeat direction="forward"/></barline><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure>
<measure number="2" implicit="yes"><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note></measure>
<measure number="3" implicit="yes"><barline location="left"><ending number="1" type="start"/></barline><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><barline location="right"><ending number="1" type="stop"/><repeat direction="backward" times="3"/></barline></measure>
<measure number="4" implicit="yes"><barline location="left"><ending number="2,3" type="start"/></barline><note><pitch><step>F</step><octave>4</octave></pitch><duration>1</duration></note><barline location="right"><ending number="2,3" type="discontinue"/></barline></measure>
</part></score-partwise>"#;
    let song = midi::parse(&to_smf(score.as_bytes()).unwrap(), "volta-three.musicxml").unwrap();
    let mut actual = song
        .notes
        .iter()
        .map(|note| (note.pitch, note.start))
        .collect::<Vec<_>>();
    actual.sort_by(|left, right| left.1.total_cmp(&right.1));
    assert_eq!(
        actual,
        [
            (60, 0.),
            (62, 0.5),
            (64, 1.),
            (60, 1.5),
            (62, 2.),
            (60, 2.5),
            (62, 3.),
            (65, 3.5)
        ]
    );
    assert!((song.duration - 4.).abs() < 1e-6);
}

#[test]
fn ending_ranges_require_matching_start_and_end_markers() {
    let ending = r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><barline location="right"><ending number="1" type="stop"/></barline></measure></part></score-partwise>"#;
    assert!(
        to_smf(ending.as_bytes())
            .unwrap_err()
            .0
            .contains("fin ending MusicXML sans début")
    );

    let zero_passes = r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><barline location="right"><repeat direction="backward" times="0"/></barline></measure></part></score-partwise>"#;
    assert!(
        to_smf(zero_passes.as_bytes())
            .unwrap_err()
            .0
            .contains("repeat à zéro passage non pris en charge")
    );

    for times in ["20001", "invalid"] {
        let score = format!(
            r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><barline location="right"><repeat direction="backward" times="{times}"/></barline></measure></part></score-partwise>"#
        );
        assert!(
            to_smf(score.as_bytes())
                .unwrap_err()
                .0
                .contains("nombre de passages repeat invalide ou hors limites")
        );
    }

    let unmatched = r#"<score-partwise><part-list><score-part id="P1"/></part-list><part id="P1"><measure number="1"><barline location="left"><repeat direction="forward"/></barline></measure></part></score-partwise>"#;
    assert!(
        to_smf(unmatched.as_bytes())
            .unwrap_err()
            .0
            .contains("marqueur repeat forward sans fin")
    );
}

#[test]
fn converts_compressed_mxl_using_the_first_musicxml_rootfile() {
    let mxl = mxl("scores/score.musicxml", SCORE.as_bytes());
    let smf = to_smf(&mxl).unwrap();
    let song = midi::parse(&smf, "fixture.mxl").unwrap();
    assert_eq!(song.notes.len(), 3);
    assert_eq!(song.metadata[1].track_name.as_deref(), Some("Piano"));
    assert!((song.duration - 3.).abs() < 1e-6);
}

#[test]
fn mxl_accepts_deflate_and_rejects_nonregular_or_inconsistent_members() {
    use zip::write::SimpleFileOptions;
    let container =
        b"<container><rootfiles><rootfile full-path=\"score.musicxml\"/></rootfiles></container>";
    let build = |link: Option<&str>, compression| {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(compression);
        for (name, data) in [
            ("META-INF/container.xml", container.as_slice()),
            ("score.musicxml", SCORE.as_bytes()),
        ] {
            if link == Some(name) {
                archive
                    .add_symlink(name, "elsewhere", SimpleFileOptions::default())
                    .unwrap();
            } else {
                archive.start_file(name, options).unwrap();
                archive.write_all(data).unwrap();
            }
        }
        archive.finish().unwrap().into_inner()
    };
    for method in [
        zip::CompressionMethod::Stored,
        zip::CompressionMethod::Deflated,
    ] {
        let valid = build(None, method);
        let song = midi::parse(&to_smf(&valid).unwrap(), "fixture.mxl").unwrap();
        assert_eq!(song.notes.len(), 3);
        for member in ["META-INF/container.xml", "score.musicxml"] {
            assert!(to_smf(&build(Some(member), method)).is_err());
        }
        let mut mismatch = valid;
        let name = b"score.musicxml";
        let header = {
            let mut archive = zip::ZipArchive::new(Cursor::new(&mismatch)).unwrap();
            archive.by_name("score.musicxml").unwrap().header_start() as usize
        };
        // Change only the local header name, not the XML payload or central directory.
        let local = header + 30;
        assert_eq!(&mismatch[local..local + name.len()], name);
        mismatch[local] = b'X';
        assert!(to_smf(&mismatch).is_err());
    }
}

#[test]
fn mxl_accepts_streamed_zip_with_data_descriptors() {
    let mut archive = zip::ZipWriter::new_stream(Vec::new());
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive
        .start_file("META-INF/container.xml", options)
        .unwrap();
    archive.write_all(b"<container><rootfiles><rootfile full-path=\"score.musicxml\"/></rootfiles></container>").unwrap();
    archive.start_file("score.musicxml", options).unwrap();
    archive.write_all(SCORE.as_bytes()).unwrap();
    let bytes = archive.finish().unwrap().into_inner();
    assert_eq!(
        midi::parse(&to_smf(&bytes).unwrap(), "stream.mxl")
            .unwrap()
            .notes
            .len(),
        3
    );
}

#[test]
fn rejects_mxl_rootfiles_that_escape_the_archive_or_are_not_musicxml() {
    let escaping = mxl("../score.musicxml", SCORE.as_bytes());
    assert!(to_smf(&escaping).is_err());

    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    archive
        .start_file("META-INF/container.xml", options)
        .unwrap();
    archive
            .write_all(b"<container><rootfiles><rootfile full-path=\"score.pdf\" media-type=\"application/pdf\"/></rootfiles></container>")
            .unwrap();
    archive.start_file("score.pdf", options).unwrap();
    archive.write_all(b"not musicxml").unwrap();
    let archive = archive.finish().unwrap().into_inner();
    assert!(to_smf(&archive).is_err());
}

#[test]
fn rejects_non_musicxml_and_invalid_score_timing() {
    assert!(to_smf(b"<root><not-a-score/></root>").is_err());
    let invalid = SCORE.replace(
        "<duration>2</duration><type>quarter</type></note><note><chord/>",
        "<duration>999999999</duration><type>quarter</type></note><note><chord/>",
    );
    assert!(to_smf(invalid.as_bytes()).is_err());
}

#[test]
fn rejects_tempos_that_cannot_be_encoded_in_smf() {
    for tempo in ["0", "1", "3.5", "NaN", "inf", "not-a-number"] {
        let xml = SCORE.replace("tempo=\"60\"", &format!("tempo=\"{tempo}\""));
        assert!(to_smf(xml.as_bytes()).is_err(), "tempo {tempo} accepted");
    }
    let fastest = SCORE.replace("tempo=\"60\"", "tempo=\"120000001\"");
    assert!(to_smf(fastest.as_bytes()).is_err());
    let lower_boundary = SCORE.replace("tempo=\"60\"", "tempo=\"3.576279\"");
    assert!(to_smf(lower_boundary.as_bytes()).is_ok());
}

#[test]
fn carries_ties_across_measure_boundaries_without_retriggering() {
    let xml = r#"<score-partwise><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>4</duration><tie type="start"/></note></measure><measure number="2"><note><pitch><step>C</step><octave>4</octave></pitch><duration>2</duration><tie type="stop"/></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(xml.as_bytes()).unwrap(), "tie.xml").unwrap();
    assert_eq!(song.notes.len(), 1);
    assert!((song.notes[0].end - 3.).abs() < 1e-6);
}

#[test]
fn accepts_a_tie_stop_before_its_start_in_document_order() {
    let xml = r#"<score-partwise><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="stop"/></note><backup><duration>2</duration></backup><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="start"/></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(xml.as_bytes()).unwrap(), "out-of-order-tie.xml").unwrap();
    let tied = song.notes.iter().find(|note| note.pitch == 60).unwrap();
    assert_eq!(tied.start, 0.);
    assert_eq!(tied.end, 1.);
}

#[test]
fn matches_multiple_out_of_order_ties_by_musical_position() {
    let xml = r#"<score-partwise><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>D</step><octave>4</octave></pitch><duration>1</duration></note><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="stop"/></note><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="stop"/></note><backup><duration>4</duration></backup><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="start"/></note><forward><duration>1</duration></forward><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="start"/></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(xml.as_bytes()).unwrap(), "multiple-ties.xml").unwrap();
    let mut tied: Vec<_> = song.notes.iter().filter(|note| note.pitch == 60).collect();
    tied.sort_by(|left, right| left.start.total_cmp(&right.start));
    assert_eq!(tied.len(), 2, "unexpected C notes: {tied:?}");
    assert_eq!((tied[0].start, tied[0].end), (0., 1.));
    assert_eq!((tied[1].start, tied[1].end), (1., 2.));
}

#[test]
fn matches_multiple_in_order_ties_by_musical_position() {
    let xml = r#"<score-partwise><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="start"/></note><note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="start"/></note><note><pitch><step>F</step><octave>4</octave></pitch><duration>1</duration></note><backup><duration>3</duration></backup><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="stop"/></note><forward><duration>1</duration></forward><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="stop"/></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(xml.as_bytes()).unwrap(), "ordered-ties.xml").unwrap();
    let mut tied: Vec<_> = song.notes.iter().filter(|note| note.pitch == 60).collect();
    tied.sort_by(|left, right| left.start.total_cmp(&right.start));
    assert_eq!(tied.len(), 2, "unexpected C notes: {tied:?}");
    assert_eq!((tied[0].start, tied[0].end), (0., 1.));
    assert_eq!((tied[1].start, tied[1].end), (1., 2.));
}

#[test]
fn does_not_join_tie_segments_across_a_musical_gap() {
    let xml = r#"<score-partwise><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1"><measure number="1"><attributes><divisions>1</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="start"/></note><forward><duration>1</duration></forward><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration><tie type="stop"/></note></measure></part></score-partwise>"#;
    let song = midi::parse(&to_smf(xml.as_bytes()).unwrap(), "gapped-tie.xml").unwrap();
    let mut notes: Vec<_> = song.notes.iter().filter(|note| note.pitch == 60).collect();
    notes.sort_by(|left, right| left.start.total_cmp(&right.start));
    assert_eq!(notes.len(), 2, "non-adjacent pitches were tied: {notes:?}");
    assert_eq!((notes[0].start, notes[0].end), (0., 0.5));
    assert_eq!((notes[1].start, notes[1].end), (1., 1.5));
}

fn solo_note_timings(measures: &str) -> Vec<(u8, u64, u64)> {
    let xml = format!(
        r#"<score-partwise><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1">{measures}</part></score-partwise>"#
    );
    let smf = to_smf(xml.as_bytes()).unwrap();
    let timing = midi::score_timing(&smf).unwrap().unwrap();
    assert_eq!(timing.ppq, PPQ);
    let mut notes = timing
        .notes
        .iter()
        .map(|note| (note.pitch, note.start_tick, note.end_tick))
        .collect::<Vec<_>>();
    notes.sort_by_key(|&(pitch, start, _)| (start, pitch));
    notes
}

fn first_measure(divisions: u32, body: &str) -> String {
    format!(
        "<measure number=\"1\"><attributes><divisions>{divisions}</divisions><time><beats>4</beats><beat-type>4</beat-type></time></attributes>{body}</measure>"
    )
}

/// MusicXML element order: grace and chord come before pitch, duration,
/// voice and type; this builds a schema-ordered note.
fn ordered_note(prefix: &str, step: char, suffix: &str) -> String {
    format!("<note>{prefix}<pitch><step>{step}</step><octave>4</octave></pitch>{suffix}</note>")
}

#[test]
fn grace_note_without_duration_does_not_delay_the_measure() {
    let measure = first_measure(
        1,
        &[
            ordered_note(
                "<grace slash=\"yes\"/>",
                'D',
                "<voice>1</voice><type>eighth</type>",
            ),
            ordered_note(
                "",
                'C',
                "<duration>1</duration><voice>1</voice><type>quarter</type>",
            ),
            ordered_note(
                "",
                'E',
                "<duration>1</duration><voice>1</voice><type>quarter</type>",
            ),
            ordered_note(
                "",
                'F',
                "<duration>2</duration><voice>1</voice><type>half</type>",
            ),
        ]
        .concat(),
    );
    let second = format!(
        "<measure number=\"2\">{}</measure>",
        ordered_note(
            "",
            'G',
            "<duration>4</duration><voice>1</voice><type>whole</type>"
        )
    );
    assert_eq!(
        solo_note_timings(&(measure + &second)),
        vec![
            (62, 0, 120),
            (60, 120, 960),
            (64, 960, 1920),
            (65, 1920, 3840),
            (67, 3840, 7680),
        ]
    );
}

#[test]
fn grace_note_without_type_or_duration_uses_a_short_fallback() {
    let measure = first_measure(
        1,
        &[
            ordered_note("<grace/>", 'D', "<voice>1</voice>"),
            ordered_note("", 'C', "<duration>4</duration><voice>1</voice>"),
        ]
        .concat(),
    );
    assert_eq!(
        solo_note_timings(&measure),
        vec![(62, 0, 120), (60, 120, 3840)]
    );
}

#[test]
fn grace_note_with_duration_still_takes_no_measure_time() {
    // Non-standard but seen in the wild: a grace note carrying <duration>.
    let measure = first_measure(
        2,
        &[
            ordered_note(
                "<grace/>",
                'D',
                "<duration>1</duration><voice>1</voice><type>eighth</type>",
            ),
            ordered_note(
                "",
                'C',
                "<duration>2</duration><voice>1</voice><type>quarter</type>",
            ),
            ordered_note(
                "",
                'E',
                "<duration>6</duration><voice>1</voice><type>half</type><dot/>",
            ),
        ]
        .concat(),
    );
    // Unslashed appoggiatura: its notated eighth is taken from the
    // principal's attack, the principal still ends on its written end.
    assert_eq!(
        solo_note_timings(&measure),
        vec![(62, 0, 480), (60, 480, 960), (64, 960, 3840)]
    );
}

#[test]
fn grace_group_and_grace_chord_share_the_principal_beat() {
    let measure = first_measure(
        4,
        &[
            ordered_note(
                "",
                'C',
                "<duration>4</duration><voice>1</voice><type>quarter</type>",
            ),
            ordered_note("<grace/>", 'E', "<voice>1</voice><type>16th</type>"),
            ordered_note("<grace/>", 'F', "<voice>1</voice><type>16th</type>"),
            ordered_note(
                "",
                'G',
                "<duration>4</duration><voice>1</voice><type>quarter</type>",
            ),
            ordered_note(
                "<grace slash=\"yes\"/>",
                'D',
                "<voice>1</voice><type>eighth</type>",
            ),
            ordered_note(
                "<grace slash=\"yes\"/><chord/>",
                'F',
                "<voice>1</voice><type>eighth</type>",
            ),
            ordered_note(
                "",
                'C',
                "<duration>8</duration><voice>1</voice><type>half</type>",
            ),
            ordered_note(
                "<chord/>",
                'E',
                "<duration>8</duration><voice>1</voice><type>half</type>",
            ),
        ]
        .concat(),
    );
    assert_eq!(
        solo_note_timings(&measure),
        vec![
            (60, 0, 960),
            (64, 960, 1200),
            (65, 1200, 1440),
            (67, 1440, 1920),
            (62, 1920, 2040),
            (65, 1920, 2040),
            (60, 2040, 3840),
            (64, 2040, 3840),
        ]
    );
}

#[test]
fn grace_steal_time_following_delays_only_the_principal_attack() {
    let measure = first_measure(
        1,
        &[
            ordered_note("", 'C', "<duration>1</duration><voice>1</voice>"),
            ordered_note(
                "<grace steal-time-following=\"25\"/>",
                'D',
                "<voice>1</voice><type>eighth</type>",
            ),
            ordered_note("", 'E', "<duration>2</duration><voice>1</voice>"),
            ordered_note("", 'F', "<duration>1</duration><voice>1</voice>"),
        ]
        .concat(),
    );
    assert_eq!(
        solo_note_timings(&measure),
        vec![
            (60, 0, 960),
            (62, 960, 1440),
            (64, 1440, 2880),
            (65, 2880, 3840)
        ]
    );
}

#[test]
fn grace_steal_time_previous_shortens_the_previous_note() {
    let measure = first_measure(
        1,
        &[
            ordered_note("", 'C', "<duration>2</duration><voice>1</voice>"),
            ordered_note(
                "<grace slash=\"yes\" steal-time-previous=\"50\"/>",
                'D',
                "<voice>1</voice><type>eighth</type>",
            ),
            ordered_note("", 'E', "<duration>2</duration><voice>1</voice>"),
        ]
        .concat(),
    );
    assert_eq!(
        solo_note_timings(&measure),
        vec![(60, 0, 960), (62, 960, 1920), (64, 1920, 3840)]
    );
}

#[test]
fn grace_steal_time_previous_without_previous_note_plays_on_the_beat() {
    let measure = first_measure(
        1,
        &[
            ordered_note(
                "<grace steal-time-previous=\"50\"/>",
                'D',
                "<voice>1</voice><type>16th</type>",
            ),
            ordered_note("", 'E', "<duration>4</duration><voice>1</voice>"),
        ]
        .concat(),
    );
    assert_eq!(
        solo_note_timings(&measure),
        vec![(62, 0, 240), (64, 240, 3840)]
    );
}

#[test]
fn trailing_grace_notes_end_on_the_barline_without_lengthening_it() {
    let measure = first_measure(
        1,
        &[
            ordered_note("", 'C', "<duration>4</duration><voice>1</voice>"),
            ordered_note("<grace/>", 'D', "<voice>1</voice><type>16th</type>"),
        ]
        .concat(),
    );
    let second = format!(
        "<measure number=\"2\">{}</measure>",
        ordered_note("", 'E', "<duration>4</duration><voice>1</voice>")
    );
    assert_eq!(
        solo_note_timings(&(measure + &second)),
        vec![(60, 0, 3600), (62, 3600, 3840), (64, 3840, 7680)]
    );
}

#[test]
fn grace_notes_keep_their_voice_lane_and_follow_their_own_voice() {
    let measure = first_measure(
        1,
        &[
            ordered_note(
                "<grace slash=\"yes\"/>",
                'D',
                "<voice>2</voice><type>eighth</type>",
            ),
            ordered_note("", 'C', "<duration>4</duration><voice>1</voice>"),
            "<backup><duration>4</duration></backup>".to_owned(),
            ordered_note("", 'E', "<duration>2</duration><voice>2</voice>"),
            ordered_note("", 'F', "<duration>2</duration><voice>2</voice>"),
        ]
        .concat(),
    );
    let xml = format!(
        r#"<score-partwise><part-list><score-part id="P1"><part-name>Solo</part-name></score-part></part-list><part id="P1">{measure}</part></score-partwise>"#
    );
    let smf = to_smf(xml.as_bytes()).unwrap();
    let timing = midi::score_timing(&smf).unwrap().unwrap();
    let lane = |pitch: u8| {
        let note = timing
            .notes
            .iter()
            .find(|note| note.pitch == pitch)
            .unwrap();
        (
            note.start_tick,
            note.end_tick,
            note.notation_lane.as_ref().map(|lane| lane.voice_id),
        )
    };
    let (grace_start, grace_end, grace_voice) = lane(62);
    let (_, _, upper_voice) = lane(60);
    let (lower_start, _, lower_voice) = lane(64);
    assert_eq!((grace_start, grace_end), (0, 120));
    assert_eq!(lane(60).0, 0, "voice 1 must not wait for voice 2's grace");
    assert_eq!(lower_start, 120);
    assert_eq!(lane(65).0, 1920);
    assert_eq!(grace_voice, lower_voice);
    assert_ne!(grace_voice, upper_voice);
}

#[test]
fn time_modification_scales_typed_notes_without_duration() {
    let triplet = "<voice>1</voice><type>eighth</type><time-modification><actual-notes>3</actual-notes><normal-notes>2</normal-notes></time-modification>";
    let quintuplet = "<voice>1</voice><type>16th</type><time-modification><actual-notes>5</actual-notes><normal-notes>4</normal-notes></time-modification>";
    // A triplet of sixteenths nested in a quintuplet: ratios multiply.
    let nested = "<voice>1</voice><type>16th</type><time-modification><actual-notes>15</actual-notes><normal-notes>8</normal-notes></time-modification>";
    let measure = first_measure(
        1,
        &[
            ordered_note("", 'C', triplet),
            ordered_note("", 'D', triplet),
            ordered_note("", 'E', triplet),
            ordered_note("", 'C', quintuplet),
            ordered_note("", 'D', quintuplet),
            ordered_note("", 'E', nested),
            ordered_note("", 'F', nested),
            ordered_note("", 'G', nested),
            ordered_note("", 'C', quintuplet),
            ordered_note("", 'F', "<voice>1</voice><type>half</type>"),
        ]
        .concat(),
    );
    let starts = solo_note_timings(&measure)
        .into_iter()
        .map(|(pitch, start, end)| (pitch, start, end - start))
        .collect::<Vec<_>>();
    assert_eq!(
        starts,
        vec![
            (60, 0, 320),
            (62, 320, 320),
            (64, 640, 320),
            (60, 960, 192),
            (62, 1152, 192),
            (64, 1344, 128),
            (65, 1472, 128),
            (67, 1600, 128),
            (60, 1728, 192),
            (65, 1920, 1920),
        ]
    );
}

#[test]
fn explicit_duration_wins_over_time_modification() {
    let triplet = "<duration>1</duration><voice>1</voice><type>eighth</type><time-modification><actual-notes>3</actual-notes><normal-notes>2</normal-notes></time-modification>";
    let measure = first_measure(
        3,
        &[
            ordered_note("", 'C', triplet),
            ordered_note("", 'D', triplet),
            ordered_note("", 'E', triplet),
            ordered_note(
                "<grace slash=\"yes\"/>",
                'G',
                "<voice>1</voice><type>eighth</type>",
            ),
            ordered_note(
                "",
                'F',
                "<duration>9</duration><voice>1</voice><type>half</type><dot/>",
            ),
        ]
        .concat(),
    );
    assert_eq!(
        solo_note_timings(&measure),
        vec![
            (60, 0, 320),
            (62, 320, 640),
            (64, 640, 960),
            (67, 960, 1080),
            (65, 1080, 3840),
        ]
    );
}
