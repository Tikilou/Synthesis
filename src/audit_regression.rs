// SPDX-License-Identifier: AGPL-3.0-only
//! Regression fixtures for the November 2026 integrity audit.
//! All files are isolated from the user's XDG directories.
use crate::{hand_history, history, latency, profiles, rhythm, rhythm_history, watched_folders};
use std::fs;
use std::path::PathBuf;

struct Scratch(PathBuf);
impl Scratch {
    fn new(label: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("osynth-audit-{}-{label}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn audit_regression_legacy_writers_preserve_corruption_and_unowned_temporaries() {
    use crate::library_feedback::{Field, Store};
    let dir = Scratch::new("legacy-writers");
    let path = dir.0.join("profiles.tsv");
    let old_temp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&old_temp, b"another writer's file").unwrap();
    let mut profiles = profiles::Store::load(path.clone());
    profiles.add("Alice").unwrap();
    assert_eq!(fs::read(&old_temp).unwrap(), b"another writer's file");
    let corrupted = b"OPROFILES1\n416c696365\nmalformed\n";
    fs::write(&path, corrupted).unwrap();
    let mut profiles = profiles::Store::load(path.clone());
    assert_eq!(profiles.names(), &["Alice"]);
    assert!(profiles.add("Bob").is_err());
    assert_eq!(fs::read(&path).unwrap(), corrupted);
    let path = dir.0.join("folders.tsv");
    fs::write(&path, b"OWATCH1\nmalformed\n").unwrap();
    let mut folders = watched_folders::Store::load(path.clone());
    assert!(folders.add(&dir.0).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"OWATCH1\nmalformed\n");
    let path = dir.0.join("feedback.tsv");
    let data = b"OSLIBRARY1\n2f6d69642e6d6964\t100\t90\nzz\t25\t20\n";
    fs::write(&path, data).unwrap();
    let mut feedback = Store::open(path.clone());
    assert_eq!(feedback.entry("/mid.mid").rating, 100);
    assert!(feedback.set("/mid.mid", Field::Difficulty, 20).is_err());
    assert_eq!(fs::read(&path).unwrap(), data);
    let path = dir.0.join("latency.tsv");
    let data = b"Alice\t20\nBob\tbroken\n";
    fs::write(&path, data).unwrap();
    let mut latency = latency::Latency::open(path.clone());
    assert_eq!(latency.get("Alice"), 20);
    assert!(latency.adjust("Alice", 10).is_err());
    assert_eq!(fs::read(&path).unwrap(), data);
}

#[test]
fn audit_regression_global_preference_transactions() {
    use crate::{
        audio_prefs::Preferences as Audio, loop_settings::Settings as Loop,
        metronome::Settings as Metro, play_title_bar::Preferences as Title,
    };
    let dir = Scratch::new("global-pref-merge");
    let path = dir.0.join("audio.tsv");
    let initial = Audio::load(&path);
    let mut a = initial.clone();
    a.gain = 0.7;
    a.save_changes(&path, &initial).unwrap();
    let mut b = initial.clone();
    b.allow_sysex = true;
    b.save_changes(&path, &initial).unwrap();
    let current = Audio::load(&path);
    assert_eq!(current.gain, 0.7);
    assert!(current.allow_sysex);
    let before = fs::read(&path).unwrap();
    b.gain = 0.8;
    assert!(b.save_changes(&path, &initial).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    fs::write(&path, "OAUDIO8\ncorrupt\n").unwrap();
    assert!(a.save_changes(&path, &initial).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "OAUDIO8\ncorrupt\n");
    let path = dir.0.join("loop.tsv");
    let initial = Loop::default();
    Loop {
        delay: 5,
        ..initial
    }
    .save_changes(&path, &initial)
    .unwrap();
    Loop {
        max_errors: 3,
        ..initial
    }
    .save_changes(&path, &initial)
    .unwrap();
    assert_eq!(
        Loop::load(&path),
        Loop {
            delay: 5,
            max_errors: 3
        }
    );
    let path = dir.0.join("title.tsv");
    let initial = Title::default();
    Title {
        show_title: false,
        ..initial
    }
    .save_changes(&path, &initial)
    .unwrap();
    Title {
        reduce_motion: Some(true),
        ..initial
    }
    .save_changes(&path, &initial)
    .unwrap();
    assert_eq!(
        Title::load(&path),
        Title {
            show_title: false,
            reduce_motion: Some(true)
        }
    );
    let path = dir.0.join("metro.tsv");
    let initial = Metro::default();
    Metro {
        channel: 3,
        ..initial
    }
    .save_changes(&path, &initial)
    .unwrap();
    Metro {
        velocity: 80,
        ..initial
    }
    .save_changes(&path, &initial)
    .unwrap();
    assert_eq!(
        Metro::load(&path),
        Metro {
            channel: 3,
            velocity: 80,
            ..initial
        }
    );
    assert!(
        Metro {
            latency_us: i64::MIN,
            ..initial
        }
        .save_changes(&path, &initial)
        .is_err()
    );
}

#[test]
fn audit_regression_preferences_reject_special_files_and_oversize() {
    use std::os::unix::ffi::OsStrExt;
    let dir = Scratch::new("pref-fifo");
    let path = dir.0.join("fifo");
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: valid nul-terminated pathname in our private scratch directory.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let defaults = crate::audio_prefs::Preferences::default();
    assert_eq!(crate::audio_prefs::Preferences::load(&path), defaults);
    assert!(defaults.save_changes(&path, &defaults).is_err());
    assert_eq!(
        crate::musicxml_prefs::Preferences::load(&path),
        crate::musicxml_prefs::Preferences::default()
    );
    assert_eq!(
        crate::theme_choice::load(&path),
        crate::theme_choice::DEFAULT
    );
    fs::remove_file(&path).unwrap();
    fs::write(&path, vec![b'x'; 16385]).unwrap();
    assert_eq!(crate::audio_prefs::Preferences::load(&path), defaults);
    assert!(defaults.save_changes(&path, &defaults).is_err());
    assert_eq!(fs::metadata(&path).unwrap().len(), 16385);
    assert!(crate::musicxml_prefs::Preferences::default().distribute_track_channels);
}

#[test]
fn audit_regression_oversized_and_corrupt_history_remains_readable() {
    let dir = Scratch::new("oversized-history");
    let path = dir.0.join("scores.tsv");
    let mut original = b"OSCORE1\t41\t42\t0\t1\t0\t1\t1\t1\t1\n".to_vec();
    original.extend_from_slice(b"\xff\nOSCORE1\t41\t42\t0\t2\t0\t2\t2\t1\t2\n");
    original.resize(8 * 1024 * 1024 + 1, b'x');
    fs::write(&path, &original).unwrap();
    let h = history::History::open(path.clone());
    assert_eq!(h.entries().len(), 2);
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn audit_regression_corrupt_settings_not_overwritten() {
    let dir = Scratch::new("corrupt-settings");
    let path = dir.0.join("profiles.tsv");
    fs::write(&path, b"unknown format").unwrap();
    assert!(profiles::Store::load(path.clone()).add("Alice").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"unknown format");
    let path = dir.0.join("folders.tsv");
    fs::write(&path, vec![b'x'; 64 * 1024 + 1]).unwrap();
    assert!(
        watched_folders::Store::load(path.clone())
            .add(&dir.0)
            .is_err()
    );
    assert_eq!(fs::metadata(path).unwrap().len(), 64 * 1024 + 1);
}

#[test]
fn audit_regression_library_feedback_and_counts_merge_between_windows() {
    use crate::{library_feedback, library_stats};
    let dir = Scratch::new("library-multi");
    let path = dir.0.join("feedback.tsv");
    let mut a = library_feedback::Store::open(path.clone());
    let mut b = library_feedback::Store::open(path.clone());
    a.set("/music/a.mid", library_feedback::Field::Rating, 75)
        .unwrap();
    b.set("/music/a.mid", library_feedback::Field::Difficulty, 50)
        .unwrap();
    let entry = library_feedback::Store::open(path).entry("/music/a.mid");
    assert_eq!((entry.rating, entry.difficulty), (75, 50));
    let path = dir.0.join("plays.tsv");
    let mut a = library_stats::Store::open(path.clone());
    let mut b = library_stats::Store::open(path.clone());
    a.record_completion("song", 1).unwrap();
    assert_eq!(b.record_completion("song", 2).unwrap().play_count, 2);
    assert_eq!(library_stats::Store::open(path).entry("song").play_count, 2);
}

#[test]
fn audit_regression_malformed_profile_hex() {
    let dir = Scratch::new("profile-hex");
    let path = dir.0.join("profiles.tsv");
    fs::write(&path, "OPROFILES1\n416c696365\naéa\n426f62\n").unwrap();
    assert_eq!(profiles::Store::load(path).names(), ["Alice", "Bob"]);
}

#[test]
fn audit_regression_malformed_folder_hex() {
    let dir = Scratch::new("folder-hex");
    let path = dir.0.join("folders.tsv");
    fs::write(&path, "OWATCH1\n2f61\naéa\n2f62\n").unwrap();
    assert_eq!(
        watched_folders::Store::load(path).folders(),
        [PathBuf::from("/a"), PathBuf::from("/b")]
    );
}

#[test]
fn audit_regression_malformed_rhythm_hex() {
    let dir = Scratch::new("rhythm-hex");
    let path = dir.0.join("rhythm.tsv");
    fs::write(
        &path,
        "ORHYTHM1\t41\t42\t0\t1\t0\t0\t0\t0\t1\t1\nORHYTHM1\taéa\t42\t0\t1\t0\t0\t0\t0\t1\t2\nORHYTHM1\t41\t42\t0\t2\t0\t0\t0\t0\t1\t3\n",
    ).unwrap();
    let h = rhythm_history::History::open(path);
    assert_eq!(h.for_song("A", "B").len(), 2);
}

#[test]
fn audit_regression_custom_profile_latency() {
    let dir = Scratch::new("latency");
    let path = dir.0.join("latency.tsv");
    let mut settings = latency::Latency::open(path.clone());
    let mut second = latency::Latency::open(path.clone());
    settings.adjust("Élève piano", 80).unwrap();
    second.adjust("Bob", -20).unwrap();
    second.adjust("Élève piano", 10).unwrap();
    let loaded = latency::Latency::open(path);
    assert_eq!(loaded.get("Élève piano"), 90);
    assert_eq!(loaded.get("Bob"), -20);
}

#[test]
fn audit_regression_bounded_open_and_import() {
    use std::os::unix::ffi::OsStrExt;
    let dir = Scratch::new("bounded-score");
    let oversized = dir.0.join("large.mid");
    fs::File::create(&oversized)
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    assert!(crate::midi::read_score_bytes(&oversized).is_err());
    assert!(crate::midi::read_score_bytes(&dir.0).is_err());
    let fifo = dir.0.join("pipe.mid");
    let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: NUL-terminated filename in a private test directory.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert!(crate::midi::read_score_bytes(&fifo).is_err());
    assert!(crate::imported::import_midi(&fifo, &dir.0.join("imports")).is_err());
    let regular = dir.0.join("small.mid");
    fs::write(&regular, b"MThd").unwrap();
    assert_eq!(crate::midi::read_score_bytes(&regular).unwrap(), b"MThd");
}

#[test]
fn audit_regression_mcp_rejects_malformed_envelopes_and_arguments() {
    use serde_json::json;
    let (tx, rx) = std::sync::mpsc::sync_channel(16);
    let mut session = crate::mcp::Session::Ready;
    for invalid in [
        "[]",
        "true",
        "{}",
        r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
        r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#,
    ] {
        assert_eq!(
            crate::mcp::dispatch(&mut session, invalid, &tx).unwrap()["error"]["code"],
            -32600
        );
    }
    for (name, args) in [
        ("screenshot", json!({"width":319})),
        ("screenshot", json!({"height":"640"})),
        ("screenshot", json!({"path":42})),
        ("wait", json!({})),
        ("wait", json!({"ms":60001})),
        ("goto", json!({"screen":"Settings","tab":7})),
        ("click", json!({"x":12})),
        ("key", json!({"key":"a","modifiers":["meta"]})),
        ("state", json!([])),
    ] {
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
        assert_eq!(
            crate::mcp::dispatch(&mut session, &request.to_string(), &tx).unwrap()["error"]["code"],
            -32602,
            "{request}"
        );
    }
    assert!(rx.try_recv().is_err());
    let request = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"screenshot","arguments":{"width":320,"height":240}}});
    assert!(crate::mcp::dispatch(&mut session, &request.to_string(), &tx).is_none());
    assert_eq!(rx.try_recv().unwrap().name, "screenshot");
}

#[test]
fn audit_regression_stale_profiles_cannot_erase_updates() {
    let dir = Scratch::new("profile-conflict");
    let path = dir.0.join("profiles.tsv");
    let mut first = profiles::Store::load(path.clone());
    let mut second = profiles::Store::load(path.clone());
    first.add("Alice").unwrap();
    assert!(second.add("Bob").is_err());
    assert!(second.remove(0).is_err());
    let mut reloaded = profiles::Store::load(path.clone());
    assert!(reloaded.names().iter().any(|n| n == "Alice"));
    reloaded.add("Bob").unwrap();
    assert!(
        profiles::Store::load(path)
            .names()
            .iter()
            .any(|n| n == "Bob")
    );
}

#[test]
fn audit_regression_stale_folders_cannot_erase_updates() {
    let dir = Scratch::new("folder-conflict");
    let path = dir.0.join("folders.tsv");
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let mut first = watched_folders::Store::load(path.clone());
    let mut second = watched_folders::Store::load(path.clone());
    first.add(&a).unwrap();
    assert!(second.add(&b).is_err());
    let mut reloaded = watched_folders::Store::load(path.clone());
    assert!(reloaded.folders().contains(&a.canonicalize().unwrap()));
    reloaded.add(&b).unwrap();
    assert_eq!(watched_folders::Store::load(path).folders().len(), 2);
}

#[test]
fn audit_regression_pending_result_reconciles_all_three_histories() {
    use crate::{PendingResult, PendingScore, persistence};
    let dir = Scratch::new("pending-receipts");
    let scores = dir.0.join("scores.tsv");
    let rhythms = dir.0.join("rhythm.tsv");
    let hands = dir.0.join("hand_scores.tsv");
    let mut melody = history::History::open(scores.clone());
    let mut rhythm = rhythm_history::History::open(rhythms.clone());
    let mut hand = hand_history::History::open(hands.clone());
    let entries = [
        PendingScore::Melody(history::ResultEntry {
            version: history::Version::V2,
            profile: "A".into(),
            song: "B".into(),
            track: 0,
            good: 1,
            errors: 0,
            steps_done: 1,
            steps_total: 1,
            completed: true,
            at_unix: 1,
            hold_correct: 0,
            hold_errors: 0,
        }),
        PendingScore::Rhythm(rhythm_history::Entry {
            profile: "A".into(),
            song: "B".into(),
            track: 0,
            stats: crate::rhythm::Stats {
                on_time: 1,
                ..Default::default()
            },
            completed: true,
            timestamp: 1,
        }),
        PendingScore::Hand(hand_history::Entry {
            profile: "A".into(),
            song: "B".into(),
            track: 0,
            hand: crate::parts::Hand::Left,
            mode: hand_history::Mode::Recital,
            good: 1,
            errors: 0,
            total: 1,
            completed: true,
            at_unix: 1,
            holds: None,
        }),
    ];
    for score in entries {
        let mut pending = PendingResult::new(score);
        let (path, line) = match &pending.score {
            PendingScore::Melody(entry) => (&scores, entry.encode()),
            PendingScore::Rhythm(entry) => (&rhythms, entry.line()),
            PendingScore::Hand(entry) => (&hands, entry.encode()),
        };
        let gate = persistence::lock(&dir.0.join("scores.xml")).unwrap();
        assert!(pending.save(&mut melody, &mut rhythm, &mut hand).is_err());
        assert!(pending.running());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !pending.finished() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(pending.save(&mut melody, &mut rhythm, &mut hand).is_err());
        assert!(pending.native_retry_at.is_some());
        let record = pending
            .legacy
            .as_ref()
            .unwrap()
            .record()
            .unwrap()
            .to_owned();
        assert!(record.exists() && !path.exists());
        drop(gate);
        // A live unplanned record is not stolen by the other window.
        match &pending.score {
            PendingScore::Melody(entry) => history::History::open(scores.clone())
                .save(entry.clone())
                .unwrap(),
            PendingScore::Rhythm(entry) => rhythm_history::History::open(rhythms.clone())
                .save(entry.clone())
                .unwrap(),
            PendingScore::Hand(entry) => hand_history::History::open(hands.clone())
                .save(entry.clone())
                .unwrap(),
        }
        loop {
            match pending.save(&mut melody, &mut rhythm, &mut hand) {
                Ok(()) => break,
                Err(e) => assert!(
                    pending.running() || pending.native_retry_at.is_some(),
                    "{e}"
                ),
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(!record.exists());
        assert_eq!(fs::read(path).unwrap(), line.repeat(2).as_bytes());
        assert!(!persistence::has_append_intent(path));
    }
    assert_eq!(melody.for_song("A", "B").len(), 2);
    assert_eq!(rhythm.for_song("A", "B").len(), 2);
    assert_eq!(hand.for_song("A", "B").len(), 2);
}

#[test]
fn audit_regression_score_history_respects_write_limit() {
    let dir = Scratch::new("scores-limit");
    let path = dir.0.join("scores.tsv");
    let prefix = b"OSCORE1\t41\t42\t0\t1\t0\t1\t1\t1\t1\n";
    let mut original = prefix.to_vec();
    original.resize(8 * 1024 * 1024 - 1, b'x');
    fs::write(&path, &original).unwrap();
    let mut h = history::History::open(path.clone());
    assert!(
        h.save(history::ResultEntry {
            version: history::Version::V2,
            profile: "A".into(),
            song: "B".into(),
            track: 0,
            good: 1,
            errors: 0,
            steps_done: 1,
            steps_total: 1,
            completed: true,
            at_unix: 1,
            hold_correct: 0,
            hold_errors: 0,
        })
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(history::History::open(path).entries().len(), 1);
}

#[test]
fn audit_regression_hand_history_respects_write_limit() {
    let dir = Scratch::new("hand-limit");
    let path = dir.0.join("hand.tsv");
    let mut original = b"OHAND1\t41\t42\t0\tB\tM\t1\t0\t1\t1\t1\n".to_vec();
    original.resize(8 * 1024 * 1024 - 1, b'x');
    fs::write(&path, &original).unwrap();
    let mut h = hand_history::History::open(path.clone());
    assert!(
        h.save(hand_history::Entry {
            profile: "A".into(),
            song: "B".into(),
            track: 0,
            hand: crate::parts::Hand::Both,
            mode: hand_history::Mode::Melody,
            good: 1,
            errors: 0,
            total: 1,
            completed: true,
            at_unix: 1,
            holds: None,
        })
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(
        hand_history::History::open(path).for_song("A", "B").len(),
        1
    );
}

#[test]
fn audit_regression_rhythm_history_respects_write_limit() {
    let dir = Scratch::new("rhythm-limit");
    let path = dir.0.join("rhythm.tsv");
    let mut original = b"ORHYTHM1\t41\t42\t0\t1\t0\t0\t0\t0\t1\t1\n".to_vec();
    original.resize(8 * 1024 * 1024 - 1, b'x');
    fs::write(&path, &original).unwrap();
    let mut h = rhythm_history::History::open(path.clone());
    assert!(
        h.save(rhythm_history::Entry {
            profile: "A".into(),
            song: "B".into(),
            track: 0,
            stats: rhythm::Stats {
                on_time: 1,
                early: 0,
                late: 0,
                missed: 0,
                wrong: 0
            },
            completed: true,
            timestamp: 1,
        })
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(
        rhythm_history::History::open(path).for_song("A", "B").len(),
        1
    );
}
