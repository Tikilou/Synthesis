// SPDX-License-Identifier: AGPL-3.0-only
//! Dedicated audio worker and its monotonic transport loop.

use super::{
    Arc, AtomicU64, Duration, Instant, LiveSustainSet, LiveVoices, METRONOME_CHANNEL, MailboxState,
    MidiPermissions, MidiSink, Ordering, OutputChange, Queued, Request, Setting, Song, Synth,
    SynthVoiceTracker, Timeline, TransportMode, accompaniment_song, clear_part_preview_error,
    configure_external_metronome, emit_external_metronome_click, emit_live_control,
    emit_part_preview, emit_timeline, external_output_channel, live_output_channel, metronome,
    midi_output, mpsc, reset, reset_external_channel_controls, spare_live_channel,
};

pub(super) fn run(
    rx: mpsc::Receiver<Queued>,
    mailbox: Arc<MailboxState>,
    prefs: crate::audio_prefs::Preferences,
    shared: Arc<AtomicU64>,
    #[cfg(test)] metronome_pulses: Arc<AtomicU64>,
    initial: mpsc::SyncSender<(String, Option<std::path::PathBuf>, Option<f64>)>,
) {
    // FluidSynth is created, used and destroyed exclusively on this thread.
    let synth = Synth::open_with_preferences(prefs.clone());
    let (mut synth, status) = match synth {
        Ok(s) => {
            let status = s.status.clone();
            (Some(s), status)
        }
        Err(e) => (None, format!("Audio indisponible : {e}")),
    };
    let initial_font = synth.as_ref().map(|s| s.loaded_soundfont.clone());
    let _ = initial.send((
        status,
        initial_font,
        synth.as_ref().map(Synth::current_gain),
    ));
    let mut output_router: Option<midi_output::OutputSet> = None;
    let mut synth_voice_tracker = SynthVoiceTracker::default();
    let mut allow_sysex = prefs.allow_sysex;
    let mut allow_bank_select = prefs.allow_bank_select;
    let mut loaded_program_override_mask = 0u16;
    let mut allow_program_change = prefs.allow_program_change;
    let mut output_test: Option<Instant> = None;
    let mut output_settings = midi_output::Settings {
        local_audio: true,
        ..Default::default()
    };
    let mut timeline: Option<Timeline> = None;
    let mut loaded_song: Option<Song> = None;
    let mut loaded_prepared = false;
    let mut live_channel: Option<u8> = None;
    let mut player_channel: Option<u8> = None;
    let mut mode = TransportMode::Normal;
    let mut duration = 0.;
    let mut position = 0.;
    let mut speed = 1.;
    let mut playing = false;
    let mut loop_enabled = false;
    let mut loop_region: Option<(f64, f64)> = None;
    let mut loop_delay = Duration::ZERO;
    let mut loop_wait_until: Option<Instant> = None;
    let mut loop_wait_frozen: Option<Duration> = None;
    let mut loop_wait_started: Option<Instant> = None;
    let mut loop_wait_origin = 0.0;
    let mut metro = metronome::Clock::default();
    let mut metro_voice: Option<(u8, Instant)> = None;
    let mut metro_settings = metronome::Settings::default();
    let mut metro_external: Option<(u8, u8)> = None;
    let mut lighting_request = (crate::native_midi_routing::LightingFrame::new(), 0u16);
    // Keep logical live attacks even when no external device is connected.
    // A bounded stack preserves overlapping attacks and their velocities.
    let mut live_held = LiveVoices::default();
    let mut test_voice: Option<(Instant, u8)> = None;
    let mut part_preview: Option<(Instant, f64, Timeline, bool)> = None;
    let mut next_reconnect = Instant::now();
    let mut previous = Instant::now();
    while !mailbox.stopping.load(Ordering::Acquire) {
        let now = Instant::now();
        if let Some(out) = &output_router {
            out.begin_cycle();
        }
        if let Some(message) = output_router.as_mut().and_then(|out| out.poll_fault(now)) {
            eprintln!("{message}");
            *mailbox
                .output_fault
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some((
                message,
                output_router
                    .as_ref()
                    .is_some_and(midi_output::OutputSet::active),
                output_router
                    .as_ref()
                    .map_or_else(Default::default, midi_output::OutputSet::connected),
            ));
        }
        if output_test.is_some_and(|start| now.duration_since(start) >= Duration::from_millis(350))
        {
            if let Some(out) = output_router.as_mut() {
                out.aux_off(midi_output::AuxSource::Test, 0, 72);
            }
            output_test = None;
        }
        if let Some((started, duration, line, local)) = &mut part_preview {
            let at = now
                .saturating_duration_since(*started)
                .as_secs_f64()
                .min(*duration);
            emit_part_preview(
                synth.as_ref().filter(|_| *local),
                &mut output_router,
                line.advance(at),
            );
            let lost_output = !*local
                && !output_router
                    .as_ref()
                    .is_some_and(midi_output::OutputSet::part_preview_active);
            if at >= *duration || lost_output {
                if lost_output {
                    *mailbox
                        .part_preview_error
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) =
                        Some("Préécoute interrompue : sortie MIDI indisponible".into());
                }
                if *local && let Some(s) = &synth {
                    s.controller(16, 120, 0);
                    s.controller(16, 7, 100);
                }
                part_preview = None;
                if let Some(out) = &mut output_router {
                    out.stop_part_preview();
                }
                mailbox.part_preview_active.store(false, Ordering::Release);
            }
        }
        if let Some((started, pitch)) = test_voice
            && now.duration_since(started) >= Duration::from_millis(360)
        {
            if let Some(s) = &synth {
                s.stop(16, pitch);
            }
            test_voice = None;
        }
        if let Some((note, started)) = metro_voice
            && now.duration_since(started) >= Duration::from_millis(65)
        {
            if let Some(s) = &synth {
                s.stop(METRONOME_CHANNEL, note);
            }
            metro_voice = None;
        }
        if playing && loop_wait_until.is_some_and(|deadline| now >= deadline) {
            live_held.clear();
            loop_wait_until = None;
            loop_wait_started = None;
            position = loop_region.map_or(0., |(start, _)| start);
            metro.seek(position);
            if let Some(line) = &mut timeline {
                let events = line.seek_routed(position);
                emit_timeline(
                    synth.as_ref(),
                    &mut synth_voice_tracker,
                    &mut output_router,
                    output_settings.local_audio,
                    events,
                    true,
                    MidiPermissions {
                        sysex: allow_sysex,
                        bank_select: allow_bank_select,
                        program_change: allow_program_change,
                        program_override_mask: mode.program_mask(loaded_program_override_mask),
                    },
                );
            }
            shared.store(position.to_bits(), Ordering::Relaxed);
        }
        if playing && loop_wait_until.is_none() {
            let dt = now.duration_since(previous).as_secs_f64();
            let limit = mode.end().unwrap_or_else(|| {
                if loop_enabled {
                    loop_region.map_or(duration, |(_, to)| to)
                } else {
                    duration
                }
            });
            position = (position + dt * speed).min(limit);
            if let Some(line) = &mut timeline {
                let events = line.advance_routed(position);
                emit_timeline(
                    synth.as_ref(),
                    &mut synth_voice_tracker,
                    &mut output_router,
                    output_settings.local_audio,
                    events,
                    true,
                    MidiPermissions {
                        sysex: allow_sysex,
                        bank_select: allow_bank_select,
                        program_change: allow_program_change,
                        program_override_mask: mode.program_mask(loaded_program_override_mask),
                    },
                );
            }
            if position >= limit && duration > 0. {
                live_held.clear();
                if matches!(mode, TransportMode::Accompany { .. }) {
                    playing = false;
                    if let Some(out) = output_router.as_mut() {
                        out.all_off();
                    }
                    if let Some(s) = &synth {
                        s.score_off();
                    }
                } else if loop_enabled && !mode.active() {
                    if loop_delay > Duration::ZERO {
                        if let Some(out) = output_router.as_mut() {
                            out.all_off();
                        }
                        if let Some(s) = &synth {
                            s.score_off();
                        }
                        metro_voice = None;
                        loop_wait_until = Some(now + loop_delay);
                        loop_wait_started = Some(now);
                        loop_wait_origin = position;
                    } else {
                        position = loop_region.map_or(0., |(from, _)| from);
                        metro.seek(position);
                        if let Some(line) = &mut timeline {
                            let events = line.seek_routed(position);
                            emit_timeline(
                                synth.as_ref(),
                                &mut synth_voice_tracker,
                                &mut output_router,
                                output_settings.local_audio,
                                events,
                                true,
                                MidiPermissions {
                                    sysex: allow_sysex,
                                    bank_select: allow_bank_select,
                                    program_change: allow_program_change,
                                    program_override_mask: mode
                                        .program_mask(loaded_program_override_mask),
                                },
                            );
                        }
                    }
                } else {
                    playing = false;
                    if let Some(out) = output_router.as_mut() {
                        out.all_off();
                    }
                    if let Some(s) = &synth {
                        s.score_off();
                    }
                }
            }
            shared.store(position.to_bits(), Ordering::Relaxed);
        }
        if playing {
            let metronome_position = if loop_wait_until.is_some() {
                loop_wait_origin
                    + loop_wait_started.map_or(0.0, |started| {
                        now.duration_since(started).as_secs_f64() * speed
                    })
            } else {
                position
            };
            for click in metro.due(metronome_position) {
                #[cfg(test)]
                metronome_pulses.fetch_add(1, Ordering::Relaxed);
                // The built-in synthesizer is one output: it clicks only
                // while it is enabled.
                if let (Some(s), true) = (&synth, output_settings.local_audio) {
                    if let Some((pitch, _)) = metro_voice {
                        s.stop(METRONOME_CHANNEL, pitch);
                    }
                    s.start(METRONOME_CHANNEL, click.note, click.velocity);
                    metro_voice = Some((click.note, Instant::now()));
                }
                if let Some(out) = output_router.as_mut() {
                    emit_external_metronome_click(out, &mut metro_external, &metro_settings, click);
                }
            }
        }
        if let Some(out) = output_router.as_mut() {
            out.refresh_lights(
                &lighting_request.0,
                lighting_request.1,
                metro_settings.channel,
            );
        }
        previous = now;
        let timeout = if playing || part_preview.is_some() {
            Duration::from_millis(2)
        } else {
            Duration::from_millis(100)
        };
        let mut message = rx.recv_timeout(timeout).map(Queued::into_request);
        let mut automatic_reconnect = false;
        if matches!(message, Err(mpsc::RecvTimeoutError::Timeout))
            && Instant::now() >= next_reconnect
        {
            next_reconnect = Instant::now() + Duration::from_secs(1);
            if output_router
                .as_ref()
                .is_some_and(midi_output::OutputSet::reconnect_needed)
            {
                let (reply, _ignored) = mpsc::sync_channel(1);
                message = Ok(Request::SetOutput(output_settings.clone(), true, reply));
                automatic_reconnect = true;
            }
        }
        if mailbox.stopping.load(Ordering::Acquire) {
            break;
        }
        // The diagnostic and score preview lane is private. Stop the
        // excerpt before any operation that changes the score or its patch.
        let conflicting_live = match &message {
            Ok(
                Request::NoteOn(c, _, 1..=127)
                | Request::Control(c, ..)
                | Request::Program(c, ..)
                | Request::Bend(c, ..)
                | Request::KeyPressure(c, ..)
                | Request::ChannelPressure(c, ..),
            ) => output_router.as_ref().is_some_and(|out| {
                out.part_preview_conflicts_with_live(external_output_channel(*c))
            }),
            _ => false,
        };
        if (conflicting_live
            || matches!(
                &message,
                Ok(Request::Load(..)
                    | Request::Play
                    | Request::Pause
                    | Request::StopAll
                    | Request::Seek(..)
                    | Request::Accompany { .. }
                    | Request::FinishAccompaniment
                    | Request::RhythmStart { .. }
                    | Request::RhythmStop
                    | Request::Preview(..)
                    | Request::PreviewPart(..)
                    | Request::StopPartPreview
                    | Request::TestTone(..)
                    | Request::Soundfont(..)
                    | Request::SetOutput(..)
                    | Request::TestMidi(..)
                    | Request::ResetChannelControls { .. })
            ))
            && part_preview.take().is_some()
        {
            if let Some(out) = &mut output_router {
                out.stop_part_preview();
            }
            if let Some(s) = &synth {
                s.controller(16, 120, 0);
                s.controller(16, 7, 100);
            }
            mailbox.part_preview_active.store(false, Ordering::Release);
        }
        match message {
            Ok(Request::SetOutput(settings, startup, reply)) => {
                let result = midi_output::OutputSet::prepare_mode(
                    &settings,
                    output_router.as_ref(),
                    startup,
                );
                match result {
                    Ok(mut new_router) => {
                        new_router.set_player_channel(player_channel);
                        if let Some(old) = output_router.as_mut() {
                            old.retire(&settings, &new_router);
                        }
                        let mut pending = Some(new_router);
                        mailbox
                            .output_fault
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .take();
                        let was_local = output_settings.local_audio;
                        output_settings = settings;
                        if was_local
                            && !output_settings.local_audio
                            && let Some(s) = &synth
                        {
                            s.all_off();
                        }
                        // Rebuild a newly selected ALSA port without
                        // interrupting FluidSynth. Conversely, when local
                        // audio is re-enabled, restore local instruments and
                        // currently held notes without disrupting ALSA.
                        let restore_local = !was_local && output_settings.local_audio;
                        if (pending
                            .as_ref()
                            .is_some_and(midi_output::OutputSet::has_new_routers)
                            || restore_local)
                            && let Some(line) = &timeline
                        {
                            // Share immutable events; reconstruction must not
                            // alter the cursor/state of already playing outputs.
                            let events = line.clone().seek_routed(position);
                            emit_timeline(
                                if restore_local { synth.as_ref() } else { None },
                                &mut synth_voice_tracker,
                                &mut pending,
                                restore_local,
                                events,
                                playing && loop_wait_until.is_none(),
                                MidiPermissions {
                                    sysex: allow_sysex,
                                    bank_select: allow_bank_select,
                                    program_change: allow_program_change,
                                    program_override_mask: mode
                                        .program_mask(loaded_program_override_mask),
                                },
                            );
                        }
                        if let Some(out) = pending.as_mut() {
                            if timeline.is_none() {
                                out.reapply_tuning();
                            }
                            if out.has_new_routers() {
                                for control in live_held.controls.snapshot() {
                                    emit_live_control(out, control);
                                }
                                // Only independent physical channels with a
                                // complete patch snapshot are recoverable.
                                // Replay released tails before held keys.
                                if timeline.is_none()
                                    && output_test.is_none()
                                    && !metro_settings.enabled()
                                    && metro_settings.program.is_none()
                                    && live_held.controls.is_complete()
                                {
                                    out.each(|r| live_held.sustain.restore(r));
                                }
                            }
                            for (&(channel, pitch), velocities) in &live_held.held {
                                for &velocity in velocities {
                                    out.aux_on(
                                        midi_output::AuxSource::Live(channel),
                                        external_output_channel(channel),
                                        pitch,
                                        velocity,
                                    );
                                }
                            }
                            if let Some(program) = metro_settings.program {
                                out.metronome_program(metro_settings.channel, program);
                            }
                            out.set_lights(
                                &lighting_request.0,
                                lighting_request.1,
                                metro_settings.channel,
                            );
                        }
                        let save_allowed =
                            pending.as_ref().is_none_or(|out| !out.new_router_faulted());
                        // Restore only newly opened endpoints; never replay
                        // attacks or resets into unchanged destinations.
                        if let Some(new) = pending.take() {
                            if let Some(old) = output_router.as_mut() {
                                old.merge(new);
                            } else {
                                output_router = Some(new);
                            }
                        }
                        if let Some(old) = output_router.as_mut() {
                            old.set_focus(output_settings.selected.clone());
                        }
                        if output_router
                            .as_ref()
                            .is_some_and(midi_output::OutputSet::is_empty)
                        {
                            output_router = None;
                        }
                        let text = if output_router.is_some() {
                            format!(
                                "{} sortie(s) MIDI configurée(s)",
                                output_settings.active_names().len()
                            )
                        } else {
                            "Sortie MIDI externe désactivée".into()
                        };
                        let faulted = output_router
                            .as_ref()
                            .is_some_and(midi_output::OutputSet::faulted);
                        let active = output_router
                            .as_ref()
                            .is_some_and(midi_output::OutputSet::active);
                        let connected = output_router
                            .as_ref()
                            .map_or_else(Default::default, midi_output::OutputSet::connected);
                        let message = if faulted {
                            format!(
                                "{} sortie(s) connectée(s) ; {}",
                                connected.len(),
                                output_router.as_ref().unwrap().unavailable().join(" ; ")
                            )
                        } else {
                            text
                        };
                        let message = if !save_allowed {
                            format!("{message} ; nouvelle restauration non sauvegardée")
                        } else {
                            message
                        };
                        if automatic_reconnect {
                            *mailbox
                                .output_fault
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = Some((
                                format!("Reconnexion MIDI : {message}"),
                                active,
                                connected.clone(),
                            ));
                        }
                        let _ = reply.send(Ok(OutputChange {
                            message,
                            active,
                            faulted,
                            connected,
                            save_allowed,
                        }));
                    }
                    Err(err) => {
                        let _ = reply.send(Err(err));
                    }
                }
            }
            Ok(Request::TestMidi(reply)) => {
                live_held.sustain.invalidate();
                let result = if let Some(out) = output_router.as_mut() {
                    if output_test.take().is_some() {
                        out.aux_off(midi_output::AuxSource::Test, 0, 72);
                    }
                    if out.focus_is_lighting_only() {
                        let _ = reply.send(Err(
                            "Sortie réservée à l'éclairage ; test sonore interdit".into(),
                        ));
                        continue;
                    }
                    out.aux_on(midi_output::AuxSource::Test, 0, 72, 92);
                    if !out.focus_healthy() {
                        Err("Sortie MIDI en défaut ; note de test non confirmée".into())
                    } else {
                        output_test = Some(Instant::now());
                        Ok(())
                    }
                } else {
                    Err("Aucune sortie MIDI active".into())
                };
                let _ = reply.send(result);
            }
            Ok(Request::Lights(notes, occupied)) => {
                lighting_request = (notes, occupied);
                if let Some(out) = output_router.as_mut() {
                    out.set_lights(
                        &lighting_request.0,
                        lighting_request.1,
                        metro_settings.channel,
                    );
                }
            }
            Ok(Request::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(Request::Load(song, override_mask, preserve_transport, prepared, preview)) => {
                // Replacement is only a projection of the same loaded song.
                // Never turn a live lesson's backing into ordinary playback.
                if preserve_transport && mode.active() {
                    continue;
                }
                let preserve =
                    preserve_transport && timeline.is_some() && duration == song.duration;
                loaded_program_override_mask = override_mask;
                live_held.clear();
                if !preserve {
                    lighting_request.0.clear();
                    lighting_request.1 = 0;
                }
                // The initial timeline reconstruction already resets the
                // outputs, including every held note and pedal. Avoid a
                // second full hardware silence pass for an atomic preview.
                if preview.is_none() {
                    if let Some(out) = output_router.as_mut() {
                        out.all_off();
                    }
                    if let Some(s) = &synth {
                        reset(s);
                    }
                }
                duration = song.duration;
                if !preserve {
                    loop_region = None;
                    loop_wait_until = None;
                    loop_wait_frozen = None;
                    loop_wait_started = None;
                }
                live_channel = spare_live_channel(&song);
                mode = TransportMode::Normal;
                loaded_song = Some(song.clone());
                loaded_prepared = prepared && override_mask == 0;
                if !preserve {
                    metro.replace(metronome::Grid::default(), 0.);
                    metro_voice = None;
                    position = preview.unwrap_or(0.).clamp(0., duration.max(0.));
                    playing = preview.is_some();
                    if playing {
                        speed = 1.;
                        loop_enabled = false;
                        metro_settings.velocity = 0;
                        metro = metronome::Clock::default();
                    }
                }
                timeline = Some(Timeline::with_prepared_frames(&song, loaded_prepared));
                if let Some(line) = &mut timeline {
                    let events = line.seek_routed(position);
                    emit_timeline(
                        synth.as_ref(),
                        &mut synth_voice_tracker,
                        &mut output_router,
                        output_settings.local_audio,
                        events,
                        playing && loop_wait_until.is_none(),
                        MidiPermissions {
                            sysex: allow_sysex,
                            bank_select: allow_bank_select,
                            program_change: allow_program_change,
                            program_override_mask: mode.program_mask(loaded_program_override_mask),
                        },
                    );
                }
                // Do not charge CPU time or MIDI initialization to the
                // new transport. Publish only after the first attacks.
                previous = Instant::now();
                shared.store(position.to_bits(), Ordering::Release);
            }
            Ok(Request::Play) => {
                if timeline.is_some() {
                    playing = true;
                    if let Some(remaining) = loop_wait_frozen.take() {
                        let resumed_at = Instant::now();
                        loop_wait_until = Some(resumed_at + remaining);
                        loop_wait_started = Some(resumed_at);
                        previous = resumed_at;
                        continue;
                    }
                    live_held.clear();
                    if position >= duration {
                        position = 0.;
                    }
                    metro.seek(position);
                    if let Some(line) = &mut timeline {
                        let events = line.seek_routed(position);
                        emit_timeline(
                            synth.as_ref(),
                            &mut synth_voice_tracker,
                            &mut output_router,
                            output_settings.local_audio,
                            events,
                            true,
                            MidiPermissions {
                                sysex: allow_sysex,
                                bank_select: allow_bank_select,
                                program_change: allow_program_change,
                                program_override_mask: mode
                                    .program_mask(loaded_program_override_mask),
                            },
                        );
                    }
                    previous = Instant::now();
                    shared.store(position.to_bits(), Ordering::Release);
                }
            }
            Ok(Request::Barrier(reply)) => {
                let _ = reply.send(f64::from_bits(shared.load(Ordering::Relaxed)));
            }
            #[cfg(test)]
            Ok(Request::TransportSnapshot(reply)) => {
                let _ = reply.send((
                    mode,
                    mode.program_mask(loaded_program_override_mask),
                    live_channel,
                ));
            }
            #[cfg(test)]
            Ok(Request::PreparedFramesSnapshot(reply)) => {
                let _ = reply.send(
                    timeline
                        .as_ref()
                        .is_some_and(Timeline::uses_prepared_frames),
                );
            }
            Ok(Request::Pause) => {
                live_held.clear();
                if let Some(out) = output_router.as_mut() {
                    out.all_off();
                }
                if let Some(deadline) = loop_wait_until.take() {
                    let paused_at = Instant::now();
                    loop_wait_frozen = Some(deadline.saturating_duration_since(paused_at));
                    if let Some(started) = loop_wait_started.take() {
                        loop_wait_origin += paused_at.duration_since(started).as_secs_f64() * speed;
                    }
                }
                playing = false;
                metro_voice = None;
                if let Some(s) = &synth {
                    s.score_off();
                }
            }
            Ok(Request::StopAll) => {
                live_held.clear();
                lighting_request.0.clear();
                if let Some(out) = output_router.as_mut() {
                    out.all_off();
                }
                loop_wait_until = None;
                loop_wait_frozen = None;
                loop_wait_started = None;
                playing = false;
                metro_voice = None;
                if let Some(s) = &synth {
                    s.all_off();
                }
                // A full stop abandons the backing, unlike a pause.
                // Keep the cursor; the next Play restores the loaded score.
                if mode.active() {
                    mode = TransportMode::Normal;
                    if let Some(song) = &loaded_song {
                        live_channel = spare_live_channel(song);
                        timeline = Some(Timeline::with_prepared_frames(song, loaded_prepared));
                    }
                }
            }
            Ok(Request::Seek(to)) => {
                live_held.clear();
                if let Some(out) = output_router.as_mut() {
                    out.all_off();
                }
                loop_wait_until = None;
                loop_wait_frozen = None;
                position = to.clamp(crate::playback::MIN_POSITION, duration);
                metro.seek(position);
                metro_voice = None;
                if let Some(line) = &mut timeline {
                    let events = line.seek_routed(position);
                    emit_timeline(
                        synth.as_ref(),
                        &mut synth_voice_tracker,
                        &mut output_router,
                        output_settings.local_audio,
                        events,
                        playing,
                        MidiPermissions {
                            sysex: allow_sysex,
                            bank_select: allow_bank_select,
                            program_change: allow_program_change,
                            program_override_mask: mode.program_mask(loaded_program_override_mask),
                        },
                    );
                }
                previous = Instant::now();
                shared.store(position.to_bits(), Ordering::Release);
            }
            Ok(Request::Speed(value)) => speed = value.clamp(0.01, 5.),
            Ok(Request::Loop(value)) => {
                loop_enabled = value;
                if !value {
                    loop_wait_until = None;
                    loop_wait_frozen = None;
                    if position >= duration {
                        playing = false;
                    }
                }
            }
            Ok(Request::LoopDelay(value)) => {
                let new_delay = Duration::from_secs(u64::from(value.min(8)));
                if let Some(deadline) = loop_wait_until {
                    let now = Instant::now();
                    let elapsed =
                        loop_delay.saturating_sub(deadline.saturating_duration_since(now));
                    if let Some(started) = loop_wait_started.replace(now) {
                        loop_wait_origin += now.duration_since(started).as_secs_f64() * speed;
                    }
                    loop_wait_until = Some(now + new_delay.saturating_sub(elapsed));
                }
                if let Some(remaining) = loop_wait_frozen {
                    let elapsed = loop_delay.saturating_sub(remaining);
                    loop_wait_frozen = Some(new_delay.saturating_sub(elapsed));
                }
                loop_delay = new_delay;
            }
            Ok(Request::LoopRegion(range)) => {
                loop_wait_until = None;
                loop_wait_frozen = None;
                loop_wait_started = None;
                loop_region = range.filter(|&(start, end)| {
                    start.is_finite()
                        && end.is_finite()
                        && start >= 0.
                        && end <= duration
                        && end - start >= 0.1
                });
            }
            Ok(Request::MetronomeGrid(grid)) => {
                metro.replace(grid, position);
            }
            Ok(Request::MetronomeSettings(settings)) => {
                if settings.enabled() || settings.program.is_some() {
                    live_held.sustain.invalidate();
                }
                metro.configure(settings, position);
                metro_settings = settings;
                if let Some(out) = output_router.as_mut() {
                    configure_external_metronome(out, &mut metro_external, &settings);
                    out.set_lights(&lighting_request.0, lighting_request.1, settings.channel);
                }
                if let Some(s) = &synth {
                    s.metronome_patch(settings.percussion(), settings.program);
                }
                if let Some((pitch, _)) = metro_voice.take()
                    && let Some(s) = &synth
                {
                    s.stop(METRONOME_CHANNEL, pitch);
                }
            }
            Ok(Request::Accompany {
                track,
                from,
                to,
                backing,
            }) => {
                if let Some(song) = &loaded_song {
                    let start = from.clamp(0., duration);
                    let end = to.clamp(start, duration);
                    if end > start + 0.01 {
                        loop_wait_until = None;
                        loop_wait_frozen = None;
                        let (background, mask, prepared) = backing.unwrap_or_else(|| {
                            (
                                accompaniment_song(song, track),
                                loaded_program_override_mask,
                                loaded_prepared,
                            )
                        });
                        live_held.clear();
                        mode = TransportMode::Accompany { end, mask };
                        live_channel = spare_live_channel(&background);
                        if let Some(s) = &synth {
                            reset(s);
                        }
                        timeline = Some(Timeline::with_prepared_frames(
                            &background,
                            prepared && mask == 0,
                        ));
                        position = start;
                        if let Some(timeline) = &mut timeline {
                            let events = timeline.seek_routed(position);
                            emit_timeline(
                                synth.as_ref(),
                                &mut synth_voice_tracker,
                                &mut output_router,
                                output_settings.local_audio,
                                events,
                                true,
                                MidiPermissions {
                                    sysex: allow_sysex,
                                    bank_select: allow_bank_select,
                                    program_change: allow_program_change,
                                    program_override_mask: mode
                                        .program_mask(loaded_program_override_mask),
                                },
                            );
                        }
                        previous = Instant::now();
                        shared.store(position.to_bits(), Ordering::Release);
                        playing = true;
                    }
                }
            }
            Ok(Request::FinishAccompaniment) => {
                if matches!(mode, TransportMode::Accompany { .. }) {
                    loop_wait_until = None;
                    loop_wait_frozen = None;
                    live_held.clear();
                    mode = TransportMode::Normal;
                    playing = false;
                    if let Some(s) = &synth {
                        reset(s);
                    }
                    if let Some(song) = &loaded_song {
                        live_channel = spare_live_channel(song);
                        timeline = Some(Timeline::with_prepared_frames(song, loaded_prepared));
                        if let Some(line) = &mut timeline {
                            let events = line.seek_routed(position);
                            emit_timeline(
                                synth.as_ref(),
                                &mut synth_voice_tracker,
                                &mut output_router,
                                output_settings.local_audio,
                                events,
                                false,
                                MidiPermissions {
                                    sysex: allow_sysex,
                                    bank_select: allow_bank_select,
                                    program_change: allow_program_change,
                                    program_override_mask: mode
                                        .program_mask(loaded_program_override_mask),
                                },
                            );
                        }
                    }
                }
            }
            Ok(Request::RhythmStart {
                track,
                from,
                to,
                backing,
            }) => {
                loop_wait_until = None;
                loop_wait_frozen = None;
                if let Some(song) = &loaded_song {
                    let end = to.unwrap_or(duration);
                    let (mut background, mask, prepared) = backing.unwrap_or_else(|| {
                        (
                            accompaniment_song(song, track),
                            loaded_program_override_mask,
                            loaded_prepared,
                        )
                    });
                    live_held.clear();
                    mode = TransportMode::Rhythm { end, mask };
                    live_channel = spare_live_channel(&background);
                    background.duration = background.duration.max(end);
                    if let Some(s) = &synth {
                        reset(s);
                    }
                    timeline = Some(Timeline::with_prepared_frames(
                        &background,
                        prepared && mask == 0,
                    ));
                    position = from.clamp(0., end);
                    if let Some(line) = &mut timeline {
                        let events = line.seek_routed(position);
                        emit_timeline(
                            synth.as_ref(),
                            &mut synth_voice_tracker,
                            &mut output_router,
                            output_settings.local_audio,
                            events,
                            true,
                            MidiPermissions {
                                sysex: allow_sysex,
                                bank_select: allow_bank_select,
                                program_change: allow_program_change,
                                program_override_mask: mode
                                    .program_mask(loaded_program_override_mask),
                            },
                        );
                    }
                    previous = Instant::now();
                    shared.store(position.to_bits(), Ordering::Release);
                    playing = true;
                }
            }
            Ok(Request::RhythmStop) => {
                if matches!(mode, TransportMode::Rhythm { .. }) {
                    loop_wait_until = None;
                    loop_wait_frozen = None;
                    live_held.clear();
                    mode = TransportMode::Normal;
                    playing = false;
                    if let Some(s) = &synth {
                        reset(s);
                    }
                    if let Some(song) = &loaded_song {
                        live_channel = spare_live_channel(song);
                        timeline = Some(Timeline::with_prepared_frames(song, loaded_prepared));
                        if let Some(line) = &mut timeline {
                            let events = line.seek_routed(position);
                            emit_timeline(
                                synth.as_ref(),
                                &mut synth_voice_tracker,
                                &mut output_router,
                                output_settings.local_audio,
                                events,
                                false,
                                MidiPermissions {
                                    sysex: allow_sysex,
                                    bank_select: allow_bank_select,
                                    program_change: allow_program_change,
                                    program_override_mask: mode
                                        .program_mask(loaded_program_override_mask),
                                },
                            );
                        }
                    }
                }
            }
            Ok(Request::StopPartPreview) => clear_part_preview_error(&mailbox),
            Ok(Request::PreviewPart(clip, program, percussion, volume)) => {
                clear_part_preview_error(&mailbox);
                let local = !playing
                    && output_settings.local_audio
                    && synth
                        .as_ref()
                        .is_some_and(|s| s.has_output() && s.preview_patch(program, percussion));
                let external = !playing
                    && clip.notes.first().is_some_and(|note| {
                        output_router.as_mut().is_some_and(|out| {
                            out.start_part_preview(
                                note.channel,
                                program,
                                allow_program_change,
                                volume,
                            )
                        })
                    });
                if local || external {
                    if test_voice.take().is_some()
                        && let Some(s) = &synth
                    {
                        s.controller(16, 120, 0);
                    }
                    if local && let Some(s) = &synth {
                        s.controller(16, 7, crate::part_volume::scale(100, volume));
                    }
                    let duration = clip.duration;
                    let mut line = Timeline::new(&clip);
                    emit_part_preview(
                        synth.as_ref().filter(|_| local),
                        &mut output_router,
                        line.advance(0.),
                    );
                    part_preview = Some((Instant::now(), duration, line, local));
                    mailbox.part_preview_active.store(true, Ordering::Release);
                } else {
                    *mailbox
                        .part_preview_error
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) =
                        Some("Préécoute indisponible : aucune sortie musicale utilisable".into());
                }
                mailbox.part_preview_pending.fetch_sub(1, Ordering::AcqRel);
            }
            Ok(Request::Preview(program, pitch)) => {
                if let Some(s) = &synth
                    && s.has_output()
                {
                    if let Some((_, previous)) = test_voice {
                        s.stop(16, previous);
                    }
                    s.preview_patch(program, false);
                    s.start(16, pitch, 105);
                    test_voice = Some((Instant::now(), pitch));
                }
            }
            Ok(Request::TestTone(reply)) => {
                let result = if let Some(s) = &synth {
                    if s.has_output() {
                        s.stop(16, 72);
                        s.preview_patch(0, false);
                        s.start(16, 72, 110);
                        test_voice = Some((Instant::now(), 72));
                        Ok("Note de test envoyée à la sortie audio".into())
                    } else {
                        Err("Synthétiseur chargé, mais aucune sortie audio connectée".into())
                    }
                } else {
                    Err("Synthétiseur FluidSynth non initialisé".into())
                };
                let _ = reply.send(result);
            }
            Ok(Request::Setting(setting, reply)) => {
                let result = match setting {
                    Setting::Gain(value) => synth
                        .as_ref()
                        .ok_or_else(|| "Synthétiseur FluidSynth non initialisé".to_owned())
                        .and_then(|s| s.gain(value))
                        .map(Setting::Gain),
                    Setting::SysEx(value) => {
                        allow_sysex = value;
                        Ok(setting)
                    }
                    Setting::BankSelect(value) => {
                        allow_bank_select = value;
                        Ok(setting)
                    }
                    Setting::ProgramChange(value) => {
                        allow_program_change = value;
                        Ok(setting)
                    }
                };
                let _ = reply.send(result);
            }
            Ok(Request::ResetChannelControls {
                bank_select,
                volume,
                all_sound_off,
                gm2,
                full_master_volume,
            }) => {
                if all_sound_off || gm2 {
                    live_held.clear();
                }
                reset_external_channel_controls(
                    &mut output_router,
                    bank_select,
                    volume,
                    all_sound_off,
                    gm2,
                    full_master_volume,
                );
            }
            Ok(Request::Soundfont(path, reply)) => {
                let result = if let Some(s) = &mut synth {
                    let result = s.load_soundfont(&path);
                    if result.is_ok() {
                        live_held.clear();

                        if let Some(line) = &mut timeline {
                            let events = line.seek_routed(position);
                            emit_timeline(
                                Some(s),
                                &mut synth_voice_tracker,
                                &mut output_router,
                                output_settings.local_audio,
                                events,
                                playing,
                                MidiPermissions {
                                    sysex: allow_sysex,
                                    bank_select: allow_bank_select,
                                    program_change: allow_program_change,
                                    program_override_mask: mode
                                        .program_mask(loaded_program_override_mask),
                                },
                            );
                        }
                    }
                    result
                } else {
                    Err("Synthétiseur FluidSynth indisponible".into())
                };
                let _ = reply.send(result);
            }
            Ok(Request::NoteOn(c, p, v)) => {
                if external_output_channel(c) < 16 && p < 128 && v < 128 {
                    if v == 0 {
                        if !live_held.release(c, p) {
                            continue;
                        }
                    } else if !live_held.admit(c, p, v) {
                        continue;
                    }
                }
                if let Some(out) = output_router.as_mut() {
                    // Input lanes 17..31 correspond to independent keyboards.
                    let ch = external_output_channel(c);
                    out.aux_on(midi_output::AuxSource::Live(c), ch, p, v);
                }
                if let Some(s) = synth.as_ref().filter(|_| output_settings.local_audio) {
                    s.start(live_output_channel(c, mode.active(), live_channel), p, v);
                }
            }
            Ok(Request::NoteOff(c, p)) => {
                if !live_held.release(c, p) {
                    continue;
                }
                if let Some(out) = output_router.as_mut() {
                    let ch = external_output_channel(c);
                    out.aux_off(midi_output::AuxSource::Live(c), ch, p);
                }
                if let Some(s) = synth.as_ref().filter(|_| output_settings.local_audio) {
                    s.stop(live_output_channel(c, mode.active(), live_channel), p);
                }
            }
            Ok(Request::CyclePlayerChannel(reply)) => {
                // Do not change the routing of an admitted attack or an
                // active pedal. Device-forced channels retain precedence.
                let active = !live_held.held.is_empty()
                    || !live_held.suppressed.is_empty()
                    || live_held.controls.snapshot().iter().any(|event| {
                        matches!(
                            event,
                            crate::live_midi_controls::LiveControl::Controller(_, 64, 64..=127)
                        )
                    })
                    || output_router
                        .as_ref()
                        .is_some_and(|out| !out.can_cycle_player_channel());
                if active {
                    let _ = reply.send(Err(
                        "Relâchez les notes et les pédales MIDI avant de changer de canal".into(),
                    ));
                } else {
                    let next = player_channel.map_or(0, |c| (c + 1) % 5);
                    player_channel = Some(next);
                    // Do not replay the old channel's patch/controller state
                    // into a different, potentially preconfigured instrument.
                    live_held.controls.clear();
                    live_held.sustain = LiveSustainSet::default();
                    if let Some(out) = output_router.as_mut() {
                        out.set_player_channel(player_channel);
                    }
                    let _ = reply.send(Ok(next));
                }
            }
            Ok(Request::ResetInputLane(channel)) => {
                // Only lift a physical pedal when its owner is unambiguous.
                // A forced channel can otherwise contain unrelated score,
                // metronome or live voices.
                if timeline.is_none()
                    && output_test.is_none()
                    && !metro_settings.enabled()
                    && metro_settings.program.is_none()
                    && let Some(out) = output_router.as_ref()
                {
                    out.each_user(|r| {
                        r.release_owned_live_pedals(channel, external_output_channel(channel))
                    });
                }
                // Release the endpoint's own admitted attacks, even if the
                // reconstruction ledger was cleared by a channel-mode event.
                let _ = live_held.remove_lane(channel);
                if let Some(out) = output_router.as_mut() {
                    out.each(|r| r.release_live_lane(channel));
                }
                // Virtual input lanes are local synth state, not external
                // hardware channels. Resetting the mapped external channel
                // would also silence unrelated score voices.
                if (crate::midi_input::LIVE_LANES.contains(&channel)
                    || crate::synth::EXTERNAL_PERCUSSION_LANES.contains(&channel))
                    && let Some(s) = &synth
                {
                    for (controller, value) in [
                        (120, 0),
                        (121, 0),
                        (64, 0),
                        (66, 0),
                        (69, 0),
                        (0, 0),
                        (32, 0),
                    ] {
                        s.controller(channel, controller, value);
                    }
                    s.program(channel, 0);
                    s.pitch_bend(channel, 0);
                }
            }
            Ok(Request::Control(c, n, v)) => {
                // A channel-mode reset may affect multiple owners on a forced
                // channel. Conservatively do not resurrect their old attacks.
                if matches!(n, 120 | 123..=127) {
                    live_held.clear();
                }

                let event = crate::live_midi_controls::LiveControl::Controller(c, n, v);
                if external_output_channel(c) < 16 {
                    live_held.controls.record(event);
                    live_held.sustain.control(event);
                }
                if let Some(out) = output_router.as_ref() {
                    emit_live_control(out, event);
                }
                if let Some(s) = synth.as_ref().filter(|_| output_settings.local_audio) {
                    s.controller(live_output_channel(c, mode.active(), live_channel), n, v);
                }
            }
            Ok(Request::Program(c, p)) => {
                let event = crate::live_midi_controls::LiveControl::Program(c, p);
                if external_output_channel(c) < 16 {
                    live_held.controls.record(event);
                    live_held.sustain.control(event);
                }
                if let Some(out) = output_router.as_ref() {
                    emit_live_control(out, event);
                }
                if let Some(s) = synth.as_ref().filter(|_| output_settings.local_audio) {
                    s.program(live_output_channel(c, mode.active(), live_channel), p);
                }
            }
            Ok(Request::Bend(c, v)) => {
                let event = crate::live_midi_controls::LiveControl::Bend(c, v);
                if external_output_channel(c) < 16 {
                    live_held.controls.record(event);
                    live_held.sustain.control(event);
                }
                if let Some(out) = output_router.as_ref() {
                    emit_live_control(out, event);
                }
                if let Some(s) = synth.as_ref().filter(|_| output_settings.local_audio) {
                    s.pitch_bend(live_output_channel(c, mode.active(), live_channel), v);
                }
            }
            Ok(Request::KeyPressure(c, key, value)) => {
                if external_output_channel(c) < 16 {
                    live_held.sustain.invalidate_lane(c);
                }
                if let Some(out) = output_router.as_ref() {
                    out.each_user(|r| {
                        r.observe_live(c, external_output_channel(c));
                        r.key_pressure(
                            r.mapped_live_channel(external_output_channel(c)),
                            key,
                            value,
                        )
                    });
                }
                if let Some(s) = synth.as_ref().filter(|_| output_settings.local_audio) {
                    s.key_pressure(
                        live_output_channel(c, mode.active(), live_channel),
                        key,
                        value,
                    );
                }
            }
            Ok(Request::ChannelPressure(c, value)) => {
                let event = crate::live_midi_controls::LiveControl::Pressure(c, value);
                if external_output_channel(c) < 16 {
                    live_held.controls.record(event);
                    live_held.sustain.control(event);
                }
                if let Some(out) = output_router.as_ref() {
                    emit_live_control(out, event);
                }
                if let Some(s) = synth.as_ref().filter(|_| output_settings.local_audio) {
                    s.channel_pressure(live_output_channel(c, mode.active(), live_channel), value);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    // Stop local and external voices even if the last queued command was
    // a NoteOn and the following NoteOff could not be admitted.
    if let Some(s) = &synth {
        s.all_off();
    }
    if let Some(out) = output_router.as_mut() {
        out.all_off();
    }
    let shutdown_reset = mailbox
        .shutdown_reset
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some([bank, volume, sound_off, gm2, master]) = shutdown_reset {
        reset_external_channel_controls(&mut output_router, bank, volume, sound_off, gm2, master);
    }
}
