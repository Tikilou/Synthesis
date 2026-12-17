// SPDX-License-Identifier: AGPL-3.0-only
//! Local MCP command dispatch and state capture.

use super::LibraryViewStatus;
use super::PendingResult;
use super::Screen;
use super::State;
use super::handle_key_press;
use super::handle_press;
use super::notify_shared_preferences;
use crate::audio;
use crate::i18n;
use crate::mcp;
use crate::melody_concurrent;
use crate::notation;
use crate::parts;
use crate::present_layers;
use crate::retro_input;
use crate::shortcuts;
use gtk4 as gtk;
use gtk4::cairo;
use gtk4::cairo::Context;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

/// Screens reachable through the MCP `goto` tool and reported by `state`.
pub(crate) const SCREEN_NAMES: [(Screen, &str); 17] = [
    (Screen::Home, "Home"),
    (Screen::Library, "Library"),
    (Screen::Folders, "Folders"),
    (Screen::FolderHelp, "FolderHelp"),
    (Screen::RecycleConfirm, "RecycleConfirm"),
    (Screen::SongSetup, "SongSetup"),
    (Screen::Benchmark, "Benchmark"),
    (Screen::PartSetup, "PartSetup"),
    (Screen::TimbreSetup, "TimbreSetup"),
    (Screen::SplitSetup, "SplitSetup"),
    (Screen::Play, "Play"),
    (Screen::Settings, "Settings"),
    (Screen::Profiles, "Profiles"),
    (Screen::ProfileDeleteConfirm, "ProfileDeleteConfirm"),
    (Screen::MidiOutputs, "MidiOutputs"),
    (Screen::KeyLights, "KeyLights"),
    (Screen::Shortcuts, "Shortcuts"),
];
pub(crate) fn screen_name(screen: Screen) -> &'static str {
    SCREEN_NAMES
        .iter()
        .find(|(s, _)| *s == screen)
        .map_or("Unknown", |(_, name)| name)
}
/// Off-screen render of the drawing area content, exactly as `draw` paints it.
pub(crate) fn render_capture_pixels(
    state: &Rc<RefCell<State>>,
    width: i32,
    height: i32,
) -> Result<(usize, Vec<u8>), String> {
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height)
        .map_err(|e| e.to_string())?;
    {
        let ctx = Context::new(&surface).map_err(|e| e.to_string())?;
        state.borrow_mut().draw_capture(&ctx, width, height);
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().map_err(|e| e.to_string())?;
    Ok((stride, data.to_vec()))
}
/// Execute one MCP tool call on the main loop and send its response.
pub(crate) fn mcp_execute(
    call: mcp::Call,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
) {
    let id = call.id.clone();
    let args = &call.arguments;
    if crate::modal::is_open(window)
        && !matches!(call.name.as_str(), "state" | "wait" | "screenshot")
        && !(call.name == "key"
            && args.get("key").and_then(serde_json::Value::as_str) == Some("Escape"))
    {
        mcp::send(mcp::text(
            &id,
            "Une boîte modale est ouverte. Fermez-la avant cette commande.",
            true,
        ));
        return;
    }
    let reply = |outcome: Result<String, String>| match outcome {
        Ok(text) => mcp::text(&id, text, false),
        Err(text) => mcp::text(&id, text, true),
    };
    let message = match call.name.as_str() {
        "screenshot" => {
            let size = |name: &str, fallback: i32, minimum: i32| {
                args.get(name)
                    .and_then(serde_json::Value::as_i64)
                    .map_or(fallback, |v| v as i32)
                    .clamp(minimum, 4096)
            };
            let width = size("width", drawing.width(), 320);
            let height = size("height", drawing.height(), 240);
            let Some(permit) = mcp::begin_capture() else {
                mcp::send(mcp::text(&id, "another screenshot is in progress", true));
                return;
            };
            let pixels = if crate::modal::is_open(window) {
                crate::modal::capture(window, width, height)
            } else {
                render_capture_pixels(state, width, height)
            };
            match pixels {
                Ok((stride, pixels)) => {
                    let path = args
                        .get("path")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned);
                    if let Err(error) =
                        mcp::submit_capture(permit, id.clone(), width, height, stride, pixels, path)
                    {
                        mcp::send(mcp::text(
                            &id,
                            format!("screenshot worker unavailable: {error}"),
                            true,
                        ));
                    }
                    return;
                }
                Err(err) => mcp::text(&id, err, true),
            }
        }
        "present_parity" => reply(
            present_layers::parity(
                state,
                drawing,
                args.get("path_prefix").and_then(serde_json::Value::as_str),
            )
            .map(|value| value.to_string()),
        ),
        "state" => mcp::text(&id, command_state(state, drawing, window), false),
        "parts_native_markup" => reply(command_parts_native_markup(args, state)),
        "parts_prepared" => reply(command_parts_prepared(state)),
        "parts_set_prepared_role" => reply(command_parts_set_prepared_role(args, state, drawing)),
        "parts_set_prepared_audible" => {
            reply(command_parts_set_prepared_audible(args, state, drawing))
        }
        "parts_set_prepared_hand_color" => {
            reply(command_parts_set_prepared_hand_color(args, state, drawing))
        }
        "parts_set_prepared_color" | "parts_set_prepared_program" => reply(
            command_parts_set_prepared_color(args, state, drawing, call.name.as_str()),
        ),
        "melody_concurrent" => reply(command_melody_concurrent(args, state, drawing)),
        "notation_user_notes" => reply(command_notation_user_notes(args, state, drawing)),
        "key" => reply(command_key(args, state, drawing, window)),
        "click" => reply(command_click(args, state, drawing, window)),
        "move" => reply(command_move(args, state, drawing)),
        "scroll" => reply(command_scroll(args, state, drawing)),
        "open" => reply(command_open(args, state, drawing)),
        "compose" => {
            command_compose(id, args, state, drawing);
            return;
        }
        "goto" => reply(command_goto(args, state, drawing)),
        "wait" => {
            let ms = args
                .get("ms")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
                .min(60_000);
            if !mcp::begin_wait() {
                mcp::send(mcp::error(&id, -32000, "too many pending wait requests"));
                return;
            }
            glib::timeout_add_local_once(Duration::from_millis(ms), move || {
                mcp::finish_wait();
                mcp::send(mcp::text(&id, format!("waited {ms} ms"), false));
            });
            return;
        }
        other => mcp::error(&id, -32602, &format!("unknown tool {other}")),
    };
    mcp::send(message);
}

fn command_parts_native_markup(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
) -> Result<String, String> {
    let anchored = args
        .get("anchored")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let app = state.borrow();
    let (Some(song), Some(parts), Some(times)) = (&app.song, &app.parts, &app.native_source_times)
    else {
        return Err("Aucun morceau avec identités MIDI natives vérifiées".into());
    };
    let catalog = args
        .get("catalog_compatible")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let markup = if catalog {
        parts.catalog_markup(song, times, anchored)
    } else {
        parts.native_markup(song, times, anchored)
    }
    .ok_or("Affectations ou grille native non résolues")?;
    Ok(serde_json::json!({"Parts":markup,"anchored":anchored}).to_string())
}

fn command_parts_prepared(state: &Rc<RefCell<State>>) -> Result<String, String> {
    let app = state.borrow();
    let cards = app
        .prepared_part_cards()
        .ok_or("Projection préparée non vérifiée")?;
    Ok(serde_json::json!(cards.iter().map(|c| serde_json::json!({
        "prepared_track": c.track, "source_track": c.raw.track, "source_channel": c.raw.channel,
        "role_counts": c.counts, "uniform_role": c.uniform_role().map(|r| r.name()), "muted":c.muted, "source_muted":c.source_muted, "color":c.color, "hand_colors":c.hand_colors, "source_colors":c.source_colors, "program":c.program, "source_program":c.source_program, "original_program":c.original_program
    })).collect::<Vec<_>>()).to_string())
}

fn command_parts_set_prepared_role(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) -> Result<String, String> {
    let track = args["prepared_track"]
        .as_u64()
        .ok_or("prepared_track required")? as u16;
    let role = match args["role"].as_str() {
        Some("unassigned") => parts::Role::Unassigned,
        Some("left") => parts::Role::Left,
        Some("right") => parts::Role::Right,
        Some("both") => parts::Role::Both,
        Some("background") => parts::Role::Background,
        Some("discard") => parts::Role::Discard,
        _ => return Err("invalid role".into()),
    };
    state.borrow_mut().edit_prepared_part(track, role)?;
    drawing.queue_draw();
    Ok(format!(
        "Piste préparée {} : {}",
        u32::from(track) + 1,
        role.name()
    ))
}

fn command_parts_set_prepared_audible(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) -> Result<String, String> {
    let track = args["prepared_track"]
        .as_u64()
        .ok_or("prepared_track required")? as u16;
    let audible = args["audible"].as_bool().ok_or("audible must be boolean")?;
    state.borrow_mut().edit_prepared_audible(track, audible)?;
    drawing.queue_draw();
    Ok(format!(
        "Piste préparée {} : {}",
        u32::from(track) + 1,
        if audible { "son activé" } else { "muette" }
    ))
}

fn command_parts_set_prepared_hand_color(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) -> Result<String, String> {
    let track = args["prepared_track"]
        .as_u64()
        .ok_or("prepared_track required")? as u16;
    let hand = args["hand"].as_u64().ok_or("hand required")? as u8;
    let value = args["value"].as_u64().map(|v| v as u8);
    state
        .borrow_mut()
        .edit_prepared_hand_color(track, hand, value)?;
    drawing.queue_draw();
    Ok("Couleur de main enregistrée".into())
}

fn command_parts_set_prepared_color(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    name: &str,
) -> Result<String, String> {
    let track = args["prepared_track"]
        .as_u64()
        .ok_or("prepared_track required")? as u16;
    let value = args["value"].as_u64().map(|v| v as u8);
    state.borrow_mut().edit_prepared_override(
        track,
        value,
        name == "parts_set_prepared_program",
    )?;
    drawing.queue_draw();
    Ok("Piste préparée : réglage enregistré".into())
}

fn command_melody_concurrent(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) -> Result<String, String> {
    let enabled = args
        .get("enabled")
        .and_then(serde_json::Value::as_bool)
        .ok_or("enabled must be boolean")?;
    let mut app = state.borrow_mut();
    if app.practice_session.lesson.is_some() || app.hold_mode {
        return Err("Changez les accords simultanés hors exercice et hors mode de tenue".into());
    }
    melody_concurrent::Preference(enabled)
        .save(&melody_concurrent::Preference::path())
        .map_err(|e| e.to_string())?;
    app.concurrent_chords = enabled;
    notify_shared_preferences();
    drawing.queue_draw();
    Ok(format!("Accords simultanés={enabled}"))
}

fn command_notation_user_notes(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) -> Result<String, String> {
    let value = args
        .get("show")
        .and_then(serde_json::Value::as_bool)
        .ok_or("show must be boolean")?;
    notation::UserNotesPreference(value)
        .save(&notation::UserNotesPreference::default_path())
        .map_err(|e| e.to_string())?;
    state.borrow_mut().show_user_notes = value;
    notify_shared_preferences();
    drawing.queue_draw();
    Ok(format!("Notation.ShowUserNotes={}", u8::from(value)))
}

fn command_key(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
) -> Result<String, String> {
    let name = mcp::string(args, "key")?;
    let key = gdk::Key::from_name(name).ok_or_else(|| format!("unknown key {name}"))?;
    let mut modifiers = gdk::ModifierType::empty();
    for m in mcp::modifier_names(args)? {
        modifiers |= match m.as_str() {
            "ctrl" => gdk::ModifierType::CONTROL_MASK,
            "shift" => gdk::ModifierType::SHIFT_MASK,
            _ => gdk::ModifierType::ALT_MASK,
        };
    }
    let was_modal = crate::modal::is_open(window);
    handle_key_press(state, drawing, window, key, modifiers, None);
    if !was_modal && !crate::modal::is_open(window) {
        state.borrow_mut().key(key, false);
    }
    drawing.queue_draw();
    Ok(format!(
        "key {name} sent; screen {}",
        screen_name(state.borrow().screen)
    ))
}

fn command_click(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
) -> Result<String, String> {
    let (x, y) = (mcp::number(args, "x")?, mcp::number(args, "y")?);
    state.borrow_mut().update_pointer(x, y);
    handle_press(state, drawing, window, x, y);
    state.borrow_mut().release_mouse();
    drawing.queue_draw();
    Ok(format!(
        "clicked {x},{y}; screen {}",
        screen_name(state.borrow().screen)
    ))
}

fn command_move(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) -> Result<String, String> {
    let (x, y) = (mcp::number(args, "x")?, mcp::number(args, "y")?);
    state.borrow_mut().update_pointer(x, y);
    drawing.queue_draw();
    Ok(format!("pointer at {x},{y}"))
}

fn command_scroll(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) -> Result<String, String> {
    let dy = mcp::number(args, "dy")?;
    state.borrow_mut().scroll(dy);
    drawing.queue_draw();
    Ok(format!("scrolled {dy}"))
}

fn command_open(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) -> Result<String, String> {
    let path = mcp::string(args, "path")?;
    let options = retro_input::Options {
        song: args
            .get("subsong")
            .and_then(serde_json::Value::as_u64)
            .map(|n| n as u16),
        seconds: args
            .get("seconds")
            .and_then(serde_json::Value::as_u64)
            .map(|n| n as u16),
    };
    let opened = if retro_input::is_retro(Path::new(path)) {
        state
            .borrow_mut()
            .start_retro(Path::new(path), retro_input::Intent::Open, options)
    } else {
        if options != retro_input::Options::default() {
            return Err("subsong/seconds are only valid for retro formats".into());
        }
        state.borrow_mut().load(Path::new(path))
    };
    drawing.queue_draw();
    if opened {
        if retro_input::is_retro(Path::new(path)) {
            Ok(format!("queued MIDI transcription {path}"))
        } else {
            Ok(format!("opened {path}"))
        }
    } else {
        Err(format!("could not open {path}: {}", state.borrow().message))
    }
}

/// Writes a piece off the main loop; the answer is sent once the file is in the library.
fn command_compose(
    id: serde_json::Value,
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) {
    if !mcp::begin_wait() {
        mcp::send(mcp::error(&id, -32000, "too many pending requests"));
        return;
    }
    let settings = crate::compose_ui::settings_from_json(args);
    let seed = args
        .get("seed")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or_else(crate::compose_ui::random_seed);
    let open = args
        .get("open")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(crate::compose_ui::save(&settings, seed));
    });
    let (state, drawing) = (Rc::clone(state), drawing.clone());
    glib::timeout_add_local(Duration::from_millis(50), move || {
        let written = match receiver.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Ok(written) => written.map_err(|e| format!("composition failed: {e}")),
            Err(_) => Err("composition failed".to_owned()),
        };
        mcp::finish_wait();
        let outcome = written.and_then(|path| {
            state.borrow_mut().schedule_library_scan();
            let shown = path.display().to_string();
            if open {
                command_open(&serde_json::json!({ "path": shown }), &state, &drawing)?;
            }
            Ok(serde_json::json!({"path": shown, "seed": seed, "opened": open}).to_string())
        });
        mcp::send(match outcome {
            Ok(text) => mcp::text(&id, text, false),
            Err(text) => mcp::text(&id, text, true),
        });
        glib::ControlFlow::Break
    });
}

fn command_goto(
    args: &serde_json::Value,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) -> Result<String, String> {
    let name = mcp::string(args, "screen")?;
    let screen = SCREEN_NAMES
        .iter()
        .find(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|(s, _)| *s)
        .ok_or_else(|| format!("unknown screen {name}"))?;
    let mut app = state.borrow_mut();
    app.screen = screen;
    if screen == Screen::MidiOutputs {
        app.enter_output_settings();
    }
    if screen == Screen::PartSetup {
        app.open_advanced_cards();
        app.refresh_parts_card_palette();
    }
    if let Some(tab) = args.get("tab").and_then(serde_json::Value::as_u64) {
        app.settings_nav.settings_tab = (tab as usize).min(State::SETTINGS_TABS.len() - 1);
        app.settings_nav.settings_scroll_px = 0.;
        app.settings_nav.keyboard_focus = 0;
    }
    drop(app);
    drawing.queue_draw();
    Ok(format!("screen {}", screen_name(screen)))
}

fn command_state(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
) -> String {
    let app = state.borrow();
    let native_final_score=app.practice_session.lesson.as_ref().filter(|_| app.practice_session.rhythm.is_none()).and_then(|l|l.final_native_result().map(|r|serde_json::json!({"prepared_key":r.prepared_key,"identity_scope":"selected_port_notes","integer_source_clock":l.native_source_clock_exact(),"score":r.score,"weighted":r.weighted,"credited_us":r.credited,"expected_union_us":r.expected_union,"expected_total_us":r.expected_total,"overage_us":r.overage,"eligible_for_publication":r.published,"application_scope_verified":app.native_publication_scope(),"persisted":l.native_persisted()})));
    let mut value = serde_json::json!({
        "screen": screen_name(app.screen),
        "screens": SCREEN_NAMES.iter().map(|(_, n)| *n).collect::<Vec<_>>(),
        "message": app.message,
        "song": app.song.as_ref().map(|song| song.name.clone()),
        "seconds": app.transport_clock.seconds,
        "speed": app.transport_clock.speed,
        "falling_scale": app.falling_scale,
        "shortcut_scroll": app.settings_nav.shortcut_scroll,
        "shortcut_count": shortcuts::COMMANDS.len(),
        "finger_edit": app.fingering_state.finger_edit,
        "desktop_octave": app.desktop_octave,
        "hardware_octave": app.hardware_octave,
        "part_preview_active": app.audio_state.synth.as_ref().is_some_and(audio::AudioService::part_preview_active),
        "played_notes": app.played_note_feedback().0.into_iter().collect::<Vec<_>>(),
        "loop_editor": app.loop_overlay,
        "playing": app.playing,
        "player_midi_channel": app.audio_state.player_channel.map(|c|c+1),
        "player_midi_channel_pending": app.audio_state.player_channel_result.is_some(),
        "free_play": app.free_session.free_play,
        "notation": {"visible":app.show_staff,"points":app.staff_size_points,"show_user_notes":app.show_user_notes},
        "falling_labels": app.falling_labels,
        "caption_aids": app.caption_aids.0,
        "cinema_mode": app.cinema_preferences.mode.label(),
        "cinema_style": app.cinema_preferences.preset.label(),
        "cinema_intensity": app.cinema_preferences.intensity,
        "cinema_effects": app.cinema_preferences.effects.0,
        "cinema_ready": app.cinema.borrow().ready(),
        "cinema_status": app.cinema.borrow().status(),
        "keyboard_range": app.note_range(),
        "keyboard_zoom_mode": app.zoom.mode.value(),
        "popup": app.popup.is_some(),
        "help": app.game_help_open,
        "lesson": app.practice_session.lesson.is_some(),
        "concurrent_chords":app.concurrent_chords,
        "rhythm": app.practice_session.rhythm.is_some(),
        "rhythm_countdown": app.rhythm_countdown.is_some(),
        "rhythm_stats": app.practice_session.rhythm.as_ref().map(|r| { let s = r.stats(); serde_json::json!({"hits":s.hits(),"wrong":s.wrong,"missed":s.missed}) }),
        "score_pending": app.practice_session.pending_lesson_score.is_some() || app.practice_session.pending_rhythm_score.is_some(),
        "prepared_audio": app.parts.as_ref().is_some_and(parts::Assignments::native_playback_enabled),
        "advanced_prepared": app.part_editor.advanced_prepared_cards.is_some(),
        "score_worker_running": app.practice_session.pending_lesson_score.as_ref().is_some_and(PendingResult::running) || app.practice_session.pending_rhythm_score.as_ref().is_some_and(PendingResult::running),

    });
    value["strict_melody"] = serde_json::json!(app.strict_melody);
    value["melody_paused"] = serde_json::json!(
        app.practice_session.melody_paused
            && app.practice_session.lesson.is_some()
            && app.practice_session.rhythm.is_none()
    );
    value["lesson_progress"]=serde_json::json!(app.practice_session.lesson.as_ref().map(|l|serde_json::json!({"track":l.track(),"good":l.good(),"errors":l.errors(),"steps_done":l.steps_done(),"steps_total":l.steps_total(),"completed":l.completed(),"expected":l.expected()})));
    value["global_instrument"] = serde_json::json!({"enabled": app.audio_state.global_instrument.enabled, "program": app.audio_state.global_instrument.program});
    value["midi_hotplug"] = app.hotplug_state();
    value["midi_output"] = serde_json::json!({"available":app.midi_output_state.output_names,"selected":app.midi_output_state.output_settings.selected,"enabled":app.midi_output_state.output_settings.active_names(),"connected":app.midi_output_state.output_connected,"local_audio":app.midi_output_state.output_settings.local_audio,"pending":app.midi_output_state.output_result.is_some(),"test_pending":app.midi_output_state.output_test_result.is_some(),"status":app.midi_output_state.output_status});
    value["library_navigation"] = serde_json::json!({"folders":app.library_data.library_all_songs,"folder":app.library_data.library_folder,"group":app.library_data.library_group});
    value["settings_scroll"] = serde_json::json!(app.settings_nav.settings_scroll_px);
    let toggle = app.settings_toggle_rect();
    let viewport = app.settings_viewport();
    let keyboard = if app.settings_nav.settings_tab == 1 && app.settings_nav.settings_detail.0 {
        let k = app.midi_keyboard_bounds();
        Some([k.x, k.y, k.w, k.h])
    } else {
        None
    };
    value["settings_ui"] = serde_json::json!({
        "advanced":app.settings_nav.settings_detail.0,
        "rows":app.settings_visible_ids().iter().map(|&i| {
            let r=app.settings_item_rect(i);
            serde_json::json!({"id":i,"rect":[r.x,r.y,r.w,r.h],"steppers":app.settings_stepper_rects(i).iter().map(|r|[r.x,r.y,r.w,r.h]).collect::<Vec<_>>()})
        }).collect::<Vec<_>>(),
        "scroll_max":app.settings_scroll_max(),
        "toggle":[toggle.x,toggle.y,toggle.w,toggle.h],
        "viewport":[viewport.x,viewport.y,viewport.w,viewport.h],
        "keyboard":keyboard,
        "tab":app.settings_nav.settings_tab,
        "output_list_top":app.output_list_top(),
        "output_page_size":app.output_page_size(),
        "output_local":[app.output_local_rect().x,app.output_local_rect().y,app.output_local_rect().w,app.output_local_rect().h]
    });
    value["midi_notice"] = app.midi_notice_state();
    value["midi_disconnect"] = serde_json::json!(app.midi_input_state.midi_disconnect_visible);
    let d = app.midi_disconnect_rect();
    value["midi_disconnect_rect"] = serde_json::json!([d.x, d.y, d.w, d.h]);
    value["help_scroll"] = serde_json::json!(app.game_help_scroll);
    value["free_score_panel"] = serde_json::json!(app.free_session.free_score_panel);
    value["free_score_mode"] = serde_json::json!(if app.free_session.free_score_erase_mode {
        "erase"
    } else if app.free_session.free_score_select_mode {
        "select"
    } else if app.free_session.free_score.step_entry {
        "piano"
    } else {
        "insert"
    });
    value["free_score_selection"] = serde_json::json!(app.free_session.free_score_selection);
    value["free_score_context"] = serde_json::json!(app.free_session.free_score_context);
    value["free_score_context_hover"] = serde_json::json!(
        app.free_session
            .free_score_hover
            .and_then(|(x, y)| app.score_context_row(x, y))
    );
    value["free_score_has_selection"] =
        serde_json::json!(app.free_session.free_score_has_selection);
    value["folder_scroll"] = serde_json::json!(app.library_data.folder_scroll);
    value["folder_selected"] = serde_json::json!(app.library_data.folder_selected);
    value["popup_rows"] = serde_json::json!(app.popup.map(|(kind, _)| {
        app.popup_layout(kind)
            .rows
            .iter()
            .map(|r| r.id.clone())
            .collect::<Vec<_>>()
    }));
    let header_results = app.song_setup_layout.results_button();
    value["song_setup_header"] = serde_json::json!({
        "continue": [app.song_setup_layout.continue_button.x,app.song_setup_layout.continue_button.y,app.song_setup_layout.continue_button.w,app.song_setup_layout.continue_button.h],
        "results": [header_results.x,header_results.y,header_results.w,header_results.h]
    });
    value["popup_rects"] = serde_json::json!(app.popup.map(|(kind, anchor)| {
        let spec = app.popup_layout(kind);
        let b = spec.bounds_in(anchor, app.visual_layout.stage_width);
        spec.rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                spec.row_bounds(b, i)
                    .map(|r| (row.id.clone(), [r.x, r.y, r.w, r.h]))
            })
            .collect::<HashMap<_, _>>()
    }));
    value["preview_speed"] = serde_json::json!(if app.screen == Screen::Library && app.playing {
        Some(1.)
    } else {
        None
    });
    if app.screen == Screen::SongSetup {
        value["song_setup_options"]=serde_json::json!(app.song_setup_option_labels().iter().map(|(y,label,enabled)|serde_json::json!({"label":label,"enabled":enabled,"rect":[7.,*y,167.,50.]})).collect::<Vec<_>>());
    }
    if app.screen == Screen::TimbreSetup
        && !app.part_editor.global_timbre_picker
        && let Some((parts, part)) = app.parts.as_ref().zip(app.part_editor.timbre_selected)
    {
        value["instrument_volume"] = serde_json::json!({"percent":parts.volume(part,app.part_editor.timbre_prepared),"track":part.track,"channel":part.channel,
                "controls":app.instrument_volume_rects().iter().map(|r|[r.x,r.y,r.w,r.h]).collect::<Vec<_>>()});
    }
    if app.free_session.free_play {
        let r = app.visual_layout.free_play_header.record;
        let b = app.visual_layout.free_play_header.save;
        value["free_record"] = serde_json::json!({"recording":app.free_session.free_recorder.recording(),"notes":app.free_session.free_recorder.note_count(),"takes":app.free_session.free_recorder.track_count(),"record":[r.x,r.y,r.w,r.h],"save":[b.x,b.y,b.w,b.h]});
    }
    value["clean_expression"] = serde_json::json!({"global":app.audio_state.clean_expression_global.0,"song":app.audio_state.clean_expression_song.0,"effective":app.clean_expression_enabled()});
    value["window_client_size"] = serde_json::json!(app.window_client_size);
    value["display_scale"] = serde_json::json!(app.render_cache.display_scale);
    value["language"] = serde_json::json!(app.visual_layout.theme.catalog.locale.code());
    value["product"] = serde_json::json!(i18n::PRODUCT);
    value["free_score_tracks"] = serde_json::json!({
        "active":app.free_session.free_score.score().active_track,
        "tracks":app.free_session.free_score.score().tracks.iter().map(|(id,t)|serde_json::json!({"id":id,"muted":t.muted})).collect::<Vec<_>>()
    });
    value["free_score_transport"]=serde_json::json!(app.free_session.free_score_transport.as_ref().map(|t|serde_json::json!({"position":t.position,"duration":t.duration,"slot":t.slot(),"bpm":t.bpm})));
    value["free_score"] = serde_json::json!({"visible":app.free_score_visible(),"cursor":app.free_session.free_score.cursor,"duration":app.free_session.free_score.duration,"step_entry":app.free_session.free_score.step_entry,"auto_duration":app.free_session.free_score.auto_duration,"bpm":app.free_session.free_score.bpm(),"pitch":app.free_session.free_score.selected_pitch,"click_track":app.free_session.free_score.click_track,"looping":app.free_session.free_score.looping,"dirty":app.free_session.free_score.dirty(),"chords":app.free_session.free_score.chord_count(),"notes":app.free_session.free_score.note_count(),"voice":app.free_session.free_score.sel_voice,"measure":app.free_session.free_score.cursor_measure().0,"signature":app.free_session.free_score.cursor_measure().1,"key":app.free_session.free_score.cursor_measure().2,"capture":app.free_session.free_score.capture.as_ref().map(|c|c.count()),"latency_ms":app.free_session.free_score.latency_ms,"can_undo":app.free_session.free_score.can_undo(),"can_redo":app.free_session.free_score.can_redo(),"document":app.free_session.free_score.document_path().map(|p|p.display().to_string()),"voices":app.free_session.free_score.score().voices.iter().map(|v|v.len()).collect::<Vec<_>>(),"ties":app.free_session.free_score.score().voices.iter().flat_map(|v|v.values()).filter(|c|c.tie).count()});
    value["cinema_presentation"] = app.cinema.borrow().presentation_report();
    value["draw_fps"] = serde_json::json!(app.fps_value);
    value["draw_profile"] = app.render_cache.draw_profile.report();
    value["present_profile"] = present_layers::report();
    value["vulkan_profile"] = app.cinema.borrow().performance_report();
    value["preview_start_pending"] =
        serde_json::json!(app.library_data.preview_start_ack.is_some());
    value["retro_loading"] = serde_json::json!(
        app.library_data.retro_job.is_some() || app.library_data.retro_pending.is_some()
    );
    value["retro_prefetch"] = app.library_data.retro_warmup.report();
    value["retro_folder"] = serde_json::json!(
        app.library_data
            .retro_folder
            .as_ref()
            .map(|f| serde_json::json!({"path": f.source, "tracks": f.info.tracks}))
    );
    value["retro_subsong"] = serde_json::json!(
        app.library_data
            .retro_selected
            .as_ref()
            .and_then(|(_, options)| options.song)
    );
    value["retro_seconds"] = serde_json::json!(
        app.library_data
            .retro_selected
            .as_ref()
            .and_then(|(_, options)| options.seconds)
    );
    value["modal_open"] = serde_json::json!(crate::modal::is_open(window));
    value["retro_dialog"] = serde_json::json!(
        app.library_data.retro_choice.is_some() || app.library_data.retro_dialog.is_some()
    );
    value["song_identity"] = serde_json::json!(app.song_source);
    value["song_note_count"] = serde_json::json!(app.song.as_ref().map(|s| s.notes.len()));
    let details = serde_json::json!({
        "weighted_score": app.weighted_score(),
        "history_counts": {"melody": app.profile_data.history.len(), "rhythm": app.practice_session.rhythm_history.len(), "hand": app.hand_history.len()},
        "native_melody":app.practice_session.lesson.as_ref().and_then(|l|l.native_stats().map(|s|serde_json::json!({"hits":s.hits,"attempts":s.attempts,"wrong":s.wrong,"events":s.events,"combo":s.combo,"best":s.best,"base":s.base,"settled_score":s.score,"elapsed_us":l.native_elapsed()}))),
        "native_timed":app.practice_session.rhythm.as_ref().and_then(|p|p.native_feedback().map(|(s,_)|serde_json::json!({"hits":s.hits,"attempts":s.attempts,"wrong":s.wrong,"events":s.events,"combo":s.combo,"best":s.best,"base":s.base,"settled_score":s.score,"recital":app.practice_session.recital_active}))),
        "native_final_score":native_final_score,
        "stage": [app.visual_layout.stage_width, app.visual_layout.stage_height],
        "library_view": app.library_data.displayed_library.as_ref().filter(|_| app.screen == Screen::Library).map(|d| {
            serde_json::json!({
                "query": d.view.key.search,
                "status": match d.view.status {
                    LibraryViewStatus::Ready => "ready",
                    LibraryViewStatus::Pending => "pending",
                    LibraryViewStatus::Failed => "failed",
                },
                "current": d.view.key.matches(&app.library_view_key()),
                "songs": d.view.songs.len(),
                "groups": d.view.groups.len(),
                "offset": d.offset,
            })
        }),
        "library_index": {
            "scanning": app.library_data.library_scan_rx.is_some() || app.library_data.library_scan_pending,
            "indexing": app.library_data.library_index_job.is_some(),
            "partial": app.library_data.library_index.limited || app.library_data.library_scan_limits.partial(),
            "musicxml_pending": app.library_data.library_scan_limits.musicxml_pending,
            "musicxml_retry": app.library_data.library_scan_limits.musicxml_retry,
            "traversal_errors": app.library_data.library_scan_limits.traversal_errors,
            "failed": app.library_data.library_index_failed,
            "songs": app.library_data.songs.len(),
        },
        "window": [drawing.width(), drawing.height()],
        "fullscreen": window.is_fullscreen(),
    });
    value
        .as_object_mut()
        .expect("state object")
        .extend(details.as_object().expect("details object").clone());
    let (pitches, _, _, caption_attacks) = app.played_note_feedback();
    let (held, fresh) = app.note_caption.segments_for(&pitches);
    value["played_note_caption"] = serde_json::Value::String(held + &fresh);
    if app.screen == Screen::Play {
        let details = app.caption_details(&pitches, &caption_attacks);
        let notes: serde_json::Map<String, serde_json::Value> = details.notes.iter().map(|(name,d)| {
            (name.clone(),serde_json::json!({"remaining":d.remaining,"hand_color":d.hand.map(|c| [c.r,c.g,c.b])}))
        }).collect();
        value["caption_details"] =
            serde_json::json!({"chord":details.chord,"next":details.next,"notes":notes});
    }
    value.to_string()
}
