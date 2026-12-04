// SPDX-License-Identifier: AGPL-3.0-only
//! GTK application construction, lifecycle wiring and process entry.

use super::HISTORY_EPOCH;
use super::HISTORY_REFRESH;
use super::MCP_ENABLED;
use super::MIDI_WINDOW_OWNER;
use super::SHARED_PREFERENCE_EPOCH;
use super::Screen;
use super::State;
use super::handle_key_press;
use super::handle_press;
use super::mcp_execute;
use crate::advanced_parts;
use crate::app_paths;
use crate::cinema;
use crate::file_drop;
use crate::free_score;
use crate::i18n;
use crate::mcp;
use crate::music_font;
use crate::retro_input;
use crate::viewport;
use crate::window_state;
use gtk4 as gtk;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::Cell;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use std::time::Instant;

pub(crate) fn build_ui(app: &gtk::Application, state: Rc<RefCell<State>>) {
    let midi_window_id =
        MIDI_WINDOW_OWNER.with(|owner| owner.borrow_mut().register(Instant::now()));
    let window_file = window_state::Geometry::state_path();
    let saved_window = window_state::Geometry::load(&window_file);
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title(i18n::PRODUCT)
        .default_width(saved_window.width)
        .default_height(saved_window.height)
        .build();
    let drawing = cinema::presentation::Surface::create(&state);
    configure_surface(&state, &drawing);
    crate::modal::install(&window, &drawing);
    connect_file_drop(&state, &drawing, &window);
    let last_windowed =
        connect_window_geometry(&state, &drawing, &window, midi_window_id, saved_window);
    let (closed, close_after_score) =
        connect_window_close(&state, &window, midi_window_id, &last_windowed, window_file);
    let sheet_click = connect_click(&state, &drawing, &window);
    connect_drag(&state, &drawing, &sheet_click);
    connect_motion_and_scroll(&state, &drawing);
    connect_keys(&state, &drawing, &window);
    connect_mcp(&state, &drawing, &window, &closed);
    connect_frame_clock(&state, &drawing);
    connect_transport_timer(
        &state,
        &drawing,
        &window,
        midi_window_id,
        closed,
        close_after_score,
    );
    window.present();
    // Start in fullscreen; Escape or F11 exits fullscreen.
    window.fullscreen();
}

fn configure_surface(state: &Rc<RefCell<State>>, drawing: &gtk::DrawingArea) {
    drawing.set_draw_func({
        let state = Rc::clone(state);
        move |widget, cr, w, h| {
            let mut state = state.borrow_mut();
            state.render_cache.display_scale = cinema::presentation::surface_scale(widget);
            state.render_cache.note_device_scale = if state.render_cache.display_scale > 2.1 {
                4
            } else if state.render_cache.display_scale > 1.1 {
                2
            } else {
                1
            };
            state.draw(cr, w, h);
        }
    });
    drawing.connect_notify_local(Some("scale-factor"), {
        let state = Rc::clone(state);
        move |widget, _| {
            let scale = cinema::presentation::surface_scale(widget);
            let mut app_state = state.borrow_mut();
            if (app_state.render_cache.display_scale - scale).abs() > 1e-6 {
                app_state.render_cache.display_scale = scale;
                app_state.render_cache.note_device_scale = if scale > 2.1 {
                    4
                } else if scale > 1.1 {
                    2
                } else {
                    1
                };
                drop(app_state);
                widget.queue_draw();
            }
        }
    });
}

fn connect_file_drop(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
) {
    let file_target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    file_target.connect_drop({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let window = window.downgrade();
        move |_, value, _, _| {
            let Some(drawing) = drawing.upgrade() else {
                return false;
            };
            let Ok(files) = value.get::<gdk::FileList>() else {
                return false;
            };
            if state.borrow().free_score_visible() {
                if let Some(path) = files.files().iter().filter_map(|f| f.path()).find(|p| {
                    crate::retro_input::is_retro(p)
                        || p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                            ["mid", "midi", "musicxml", "xml", "mxl", "osscore"]
                                .contains(&e.to_ascii_lowercase().as_str())
                        })
                }) && let Some(window) = window.upgrade()
                {
                    crate::free_score_ui::open_score_confirm(&state, &drawing, &window, path);
                    return true;
                }
                state.borrow_mut().message = "Déposez une partition ou une musique rétro".into();
                drawing.queue_draw();
                return false;
            }
            let Some(path) = file_drop::first_local_song(&files.files()) else {
                state.borrow_mut().message =
                    "Déposez un morceau MIDI, MusicXML ou rétro local".into();
                drawing.queue_draw();
                return false;
            };
            let opened = state.borrow_mut().load(&path);
            drawing.queue_draw();
            opened
        }
    });
    drawing.add_controller(file_target);
}

fn connect_window_geometry(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
    midi_window_id: u64,
    saved_window: window_state::Geometry,
) -> Rc<Cell<(i32, i32)>> {
    // Unlike Cocoa's complete key and mouse event stream, a GTK4 window can
    // lose focus while a key or piano tile is held. A matching release may
    // never reach its controller. Prevent stuck manual notes while preserving
    // separate physical MIDI holds and their sustained voices.
    window.connect_notify_local(Some("is-active"), {
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        move |win, _| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            if win.is_active() {
                MIDI_WINDOW_OWNER
                    .with(|owner| owner.borrow_mut().activate(midi_window_id, Instant::now()));
                // History changes are delivered through the per-window
                // epoch in the frame callback, not by reading three files
                // on every focus event.
            } else {
                state.borrow_mut().release_desktop_inputs();
                drawing.queue_draw();
            }
        }
    });
    window.connect_notify_local(Some("fullscreened"), {
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        move |win, _| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            state.borrow_mut().fullscreen = win.is_fullscreen();
            drawing.queue_draw();
        }
    });
    let last_windowed = Rc::new(Cell::new((saved_window.width, saved_window.height)));
    drawing.connect_resize({
        let state = Rc::clone(state);
        let last = Rc::clone(&last_windowed);
        let window = window.downgrade();
        move |_, w, h| {
            let Some(window) = window.upgrade() else {
                return;
            };
            state.borrow_mut().window_client_size = (w, h);
            state.borrow_mut().update_stage_size(
                viewport::Viewport::playback(w, h).scene_width(),
                viewport::Viewport::playback(w, h).scene_height(),
            );
            if !window.is_fullscreen() && window_state::Geometry::valid(w, h).is_some() {
                last.set((w, h));
            }
        }
    });
    last_windowed
}

fn connect_window_close(
    state: &Rc<RefCell<State>>,
    window: &gtk::ApplicationWindow,
    midi_window_id: u64,
    last_windowed: &Rc<Cell<(i32, i32)>>,
    window_file: std::path::PathBuf,
) -> (Rc<Cell<bool>>, Rc<Cell<bool>>) {
    let closed = Rc::new(Cell::new(false));
    let close_after_score = Rc::new(Cell::new(false));
    let draft_close_dialog = Rc::new(Cell::new(false));
    let close_without_draft = Rc::new(Cell::new(false));
    window.connect_close_request({
        let last = Rc::clone(last_windowed);
        let state = Rc::clone(state);
        let closed = Rc::clone(&closed);
        let close_after_score = Rc::clone(&close_after_score);
        let draft_close_dialog = Rc::clone(&draft_close_dialog);
        let close_without_draft = Rc::clone(&close_without_draft);
        move |window| {
            if crate::modal::is_open(window) {
                crate::modal::cancel_top(window);
                return glib::Propagation::Stop;
            }
            // A failed native pair must keep its exact in-memory retry
            // receipt alive. Do not close a window and discard it.
            {
                let mut state = state.borrow_mut();
                state.release_desktop_inputs();
                state.stop_free_score_transport(false);
                state.finish_free_score_capture();
                if !close_without_draft.get()
                    && let Err(e) = state.free_session.free_score.save_draft(&free_score::Editor::draft_path()) {
                        state.message = format!("Impossible de conserver le brouillon de partition : {e}");
                        if !draft_close_dialog.replace(true) {
                            let title = state.visual_layout.theme.text("Impossible de sauvegarder le brouillon").to_owned();
                            let detail = format!("{}\n{e}", state.visual_layout.theme.text("Vous pouvez rester pour conserver vos modifications, ou fermer sans les sauvegarder."));
                            let stay = state.visual_layout.theme.text("Rester").to_owned();
                            let quit = state.visual_layout.theme.text("Quitter sans sauvegarder").to_owned();
                            let palette = state.visual_layout.theme_name.clone();
                            state.release_desktop_inputs();
                            let weak = window.downgrade();
                            let open = Rc::clone(&draft_close_dialog);
                            let skip = Rc::clone(&close_without_draft);
                            glib::idle_add_local_once(move || {
                                let Some(parent) = weak.upgrade() else { open.set(false); return; };
                                crate::modal::set_palette(&parent, &palette);
                                let dialog = crate::modal::Modal::new(&parent, &title, 560, 0);
                                let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
                                let label = gtk::Label::new(Some(&detail));
                                label.set_wrap(true);
                                content.append(&label);
                                let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                                let cancel = gtk::Button::with_label(&stay);
                                let accept = gtk::Button::with_label(&quit);
                                buttons.append(&cancel);
                                buttons.append(&accept);
                                content.append(&buttons);
                                dialog.set_child(&content);
                                dialog.on_close({ let open = open.clone(); move || open.set(false) });
                                cancel.connect_clicked({ let dialog = dialog.clone(); move |_| dialog.close() });
                                accept.connect_clicked({
                                    let dialog = dialog.clone();
                                    move |_| {
                                        skip.set(true);
                                        dialog.close();
                                        let weak = weak.clone();
                                        glib::idle_add_local_once(move || {
                                            if let Some(window) = weak.upgrade() { window.close(); }
                                        });
                                    }
                                });
                                dialog.present();
                                cancel.grab_focus();
                            });
                        }
                        return glib::Propagation::Stop;
                    }
                if (state.practice_session.lesson.is_some()
                    || state.practice_session.rhythm.is_some()
                    || state.practice_session.pending_lesson_score.is_some()
                    || state.practice_session.pending_rhythm_score.is_some())
                    && !state.play_stop()
                {
                    close_after_score.set(true);
                    return glib::Propagation::Stop;
                }
            }
            if !closed.replace(true) {
                MIDI_WINDOW_OWNER
                    .with(|owner| owner.borrow_mut().remove(midi_window_id, Instant::now()));
                state.borrow_mut().shutdown_window();
            }
            let (width, height) = last.get();
            if let Err(err) = (window_state::Geometry { width, height }).save(&window_file) {
                eprintln!("Unable to save window geometry: {err}");
            }
            glib::Propagation::Proceed
        }
    });
    (closed, close_after_score)
}

fn connect_click(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
) -> Rc<Cell<Option<(f64, f64)>>> {
    let sheet_click = Rc::new(Cell::new(None::<(f64, f64)>));
    let click = gtk::GestureClick::new();
    click.set_button(1);
    click.connect_pressed({
        let sheet_click = Rc::clone(&sheet_click);
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let window = window.downgrade();
        move |gesture, count, x, y| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            let Some(window) = window.upgrade() else {
                return;
            };
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            let Some((x, y)) = vp.map_pointer(x, y) else {
                return;
            };
            sheet_click.set(None);
            if !crate::modal::is_open(&window)
                && state
                    .borrow_mut()
                    .score_modified_click(x, y, gesture.current_event_state())
            {
                drawing.queue_draw();
                return;
            }
            if count == 2 {
                let mut app = state.borrow_mut();
                if app.speed_controls_available()
                    && !app.free_session.free_play
                    && app.visual_layout.play_layout.speed_box.hit(x, y)
                {
                    let delta = 1. - app.transport_clock.speed;
                    app.transport_clock.speed_repeat = None;
                    app.adjust_playback_speed(delta);
                    drawing.queue_draw();
                    return;
                }
            }
            if state.borrow().sheet_pan_view_at(x, y).is_some() {
                // A drag must not seek on mouse-down. Commit the click
                // only if no pan gesture claims this sequence.
                sheet_click.set(Some((x, y)));
            } else {
                handle_press(&state, &drawing, &window, x, y);
            }
        }
    });
    click.connect_released({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let window = window.downgrade();
        let sheet_click = Rc::clone(&sheet_click);
        move |_, _, wx, wy| {
            let pending = sheet_click.take();
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            if state.borrow().part_editor.timbre_volume_drag.is_some() {
                let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
                if let Some((x, y)) = vp.map_pointer(wx, wy) {
                    state.borrow_mut().update_pointer(x, y);
                }
            }
            state.borrow_mut().release_mouse();
            if let (Some((x, y)), Some(window)) = (pending, window.upgrade()) {
                let valid = state.borrow().sheet_pan_view_at(x, y).is_some();
                if valid {
                    handle_press(&state, &drawing, &window, x, y);
                }
            }
            drawing.queue_draw();
        }
    });
    click.connect_cancel({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let sheet_click = Rc::clone(&sheet_click);
        move |_, _| {
            sheet_click.set(None);
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            state.borrow_mut().part_editor.timbre_volume_drag = None;
            state.borrow_mut().release_mouse();
            drawing.queue_draw();
        }
    });
    // "stopped" also fires when the multi-click timer expires, even while
    // the primary button remains down. It is not a piano note-off. Keep
    // the existing sheet-click policy; track piano drag cancellation
    // separately from the click recognizer's time/distance counter.
    click.connect_stopped({
        let sheet_click = Rc::clone(&sheet_click);
        move |_| sheet_click.set(None)
    });
    click.connect_unpaired_release({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        move |_, _, _, button, _| {
            if button == 1 {
                state.borrow_mut().release_mouse();
                if let Some(drawing) = drawing.upgrade() {
                    drawing.queue_draw();
                }
            }
        }
    });
    drawing.add_controller(click);
    let secondary = gtk::GestureClick::new();
    secondary.set_button(3);
    secondary.connect_pressed({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let window = window.downgrade();
        move |_, _, x, y| {
            let (Some(drawing), Some(window)) = (drawing.upgrade(), window.upgrade()) else {
                return;
            };
            if crate::modal::is_open(&window) {
                return;
            }
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            if let Some((x, y)) = vp.map_pointer(x, y)
                && state.borrow_mut().score_right_click(x, y)
            {
                drawing.queue_draw();
            }
        }
    });
    drawing.add_controller(secondary);
    sheet_click
}

fn connect_drag(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    sheet_click: &Rc<Cell<Option<(f64, f64)>>>,
) {
    let drag = gtk::GestureDrag::new();
    // Only the primary button participates in these drags.
    drag.set_button(1);
    connect_timbre_volume_drag(&drag, state, drawing);
    connect_piano_release_drag(&drag, state, drawing);
    connect_fingering_drag(&drag, state, drawing);
    connect_midi_range_drag(&drag, state, drawing);
    connect_part_copy_drag(&drag, state, drawing);
    connect_split_drag(&drag, state, drawing);
    connect_scrollbar_drag(&drag, state, drawing);
    connect_sheet_pan_drag(&drag, state, drawing, sheet_click);
    connect_score_selection_drag(&drag, state, drawing);
    drawing.add_controller(drag);
}

fn connect_timbre_volume_drag(
    drag: &gtk::GestureDrag,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) {
    let volume_drag = Rc::new(Cell::new(None::<f64>));
    drag.connect_drag_begin({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&volume_drag);
        move |_, wx, wy| {
            start.set(None);
            let Some(d) = drawing.upgrade() else {
                return;
            };
            let vp = viewport::Viewport::playback(d.width(), d.height());
            let Some((x, y)) = vp.map_pointer(wx, wy) else {
                return;
            };
            let app = state.borrow();
            if app.screen == Screen::TimbreSetup
                && !app.part_editor.global_timbre_picker
                && app.instrument_volume_rects()[1].hit(x, y)
            {
                start.set(Some(wx));
            }
        }
    });
    drag.connect_drag_update({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&volume_drag);
        move |_, dx, _| {
            let (Some(wx), Some(d)) = (start.get(), drawing.upgrade()) else {
                return;
            };
            let vp = viewport::Viewport::playback(d.width(), d.height());
            let mut app = state.borrow_mut();
            if app.screen == Screen::TimbreSetup && !app.part_editor.global_timbre_picker {
                let slider = app.instrument_volume_rects()[1];
                app.part_editor.timbre_volume_drag = Some(
                    (((wx + dx - vp.x) / vp.scale - slider.x) / slider.w * 100.)
                        .round()
                        .clamp(0., 100.) as u8,
                );
                d.queue_draw();
            }
        }
    });
    drag.connect_drag_end({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&volume_drag);
        move |_, dx, _| {
            let (Some(wx), Some(d)) = (start.take(), drawing.upgrade()) else {
                return;
            };
            let vp = viewport::Viewport::playback(d.width(), d.height());
            let mut app = state.borrow_mut();
            if app.screen == Screen::TimbreSetup && !app.part_editor.global_timbre_picker {
                let slider = app.instrument_volume_rects()[1];
                app.part_editor.timbre_volume_drag = Some(
                    (((wx + dx - vp.x) / vp.scale - slider.x) / slider.w * 100.)
                        .round()
                        .clamp(0., 100.) as u8,
                );
                app.commit_timbre_volume_drag();
                d.queue_draw();
            }
        }
    });
}

fn connect_piano_release_drag(
    drag: &gtk::GestureDrag,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) {
    // GestureDrag continues tracking displacement after GestureClick's
    // double-click timer has expired. Apply the same widget-space GTK
    // distance threshold to a held piano key, without ending a stationary
    // note or affecting independent MIDI / computer-keyboard inputs.
    drag.connect_drag_update({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        move |_, dx, dy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            let mut app = state.borrow_mut();
            if app.mouse_pitch.is_some() {
                let threshold = f64::from(
                    drawing
                        .settings()
                        .property::<i32>("gtk-dnd-drag-threshold")
                        .max(1),
                );
                if dx.abs() >= threshold || dy.abs() >= threshold {
                    app.release_mouse();
                    drawing.queue_draw();
                }
            }
        }
    });
}

fn connect_fingering_drag(
    drag: &gtk::GestureDrag,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) {
    // A note can be dragged directly onto one of the ten finger targets.
    let drag_start = Rc::new(Cell::new(None::<(f64, f64)>));
    drag.connect_drag_begin({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&drag_start);
        move |_, wx, wy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            start.set(None);
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            if let Some((x, y)) = vp.map_pointer(wx, wy) {
                let mut s = state.borrow_mut();
                if s.screen == Screen::Play
                    && s.fingering_state.finger_edit
                    && let Some(note) = s.falling_note_at(x, y)
                {
                    s.fingering_state.finger_selected = Some(note);
                    s.fingering_state.finger_slot = 0;
                    start.set(Some((wx, wy)));
                    drawing.queue_draw();
                }
            }
        }
    });
    drag.connect_drag_end({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&drag_start);
        move |_, dx, dy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            if let Some((wx, wy)) = start.take() {
                let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
                if let Some((x, y)) = vp.map_pointer(wx + dx, wy + dy) {
                    let mut s = state.borrow_mut();
                    if s.finger_target_at(x, y).is_some() {
                        s.choose_fingering_at(x, y);
                        drawing.queue_draw();
                    }
                }
            }
        }
    });
}

fn connect_midi_range_drag(
    drag: &gtk::GestureDrag,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) {
    let midi_drag = Rc::new(Cell::new(None::<(f64, f64, usize)>));
    // Preserve the selected keyboard endpoint during dragging so only one
    // range bound changes at a time.
    drag.connect_drag_begin({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let drag_start = Rc::clone(&midi_drag);
        move |_, wx, wy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            drag_start.set(None);
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            let Some((x, y)) = vp.map_pointer(wx, wy) else {
                return;
            };
            let s = state.borrow();
            if s.screen == Screen::Settings
                && s.settings_nav.settings_tab == 1
                && let (Some(pitch), Some(profile)) =
                    (s.midi_keyboard_hit(x, y), s.selected_midi_settings())
            {
                let field = if pitch.abs_diff(profile.low) <= pitch.abs_diff(profile.high) {
                    5
                } else {
                    6
                };
                drag_start.set(Some((wx, wy, field)));
            }
        }
    });
    drag.connect_drag_update({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let drag_start = Rc::clone(&midi_drag);
        move |_, dx, dy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            let Some((wx, wy, field)) = drag_start.get() else {
                return;
            };
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            let Some((x, y)) = vp.map_pointer(wx + dx, wy + dy) else {
                return;
            };
            let mut s = state.borrow_mut();
            if s.screen != Screen::Settings || s.settings_nav.settings_tab != 1 {
                return;
            }
            let Some(pitch) = s.midi_keyboard_hit(x, y) else {
                return;
            };
            let Some(profile) = s.selected_midi_settings() else {
                return;
            };
            let target = if field == 5 {
                pitch.min(profile.high)
            } else {
                pitch.max(profile.low)
            };
            if (field == 5 && target != profile.low) || (field == 6 && target != profile.high) {
                s.set_midi_device_bounds(field, target);
                drawing.queue_draw();
            }
        }
    });
    drag.connect_drag_end({
        let midi_drag = Rc::clone(&midi_drag);
        move |_, _, _| midi_drag.set(None)
    });
}

fn connect_part_copy_drag(
    drag: &gtk::GestureDrag,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) {
    // Copy a role or palette between two visible cards using one gesture,
    // not two independent clicks.
    let part_drag = Rc::new(Cell::new(None::<(f64, f64)>));
    drag.connect_drag_begin({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&part_drag);
        move |_, wx, wy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            start.set(None);
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            let Some((x, y)) = vp.map_pointer(wx, wy) else {
                return;
            };
            let s = state.borrow();
            if s.screen == Screen::PartSetup
                && matches!(
                    advanced_parts::hit_card(
                        s.visual_layout.stage_width,
                        x,
                        y + advanced_parts::scroll_offset_fraction(s.part_editor.parts_scroll_px)
                    ),
                    Some((_, advanced_parts::Area::Mode | advanced_parts::Area::Color))
                )
            {
                start.set(Some((wx, wy)));
            }
        }
    });
    drag.connect_drag_end({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&part_drag);
        move |_, dx, dy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            let Some((wx, wy)) = start.take() else {
                return;
            };
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            if let (Some((sx, sy)), Some((tx, ty))) =
                (vp.map_pointer(wx, wy), vp.map_pointer(wx + dx, wy + dy))
            {
                state.borrow_mut().drag_copy_instrument(sx, sy, tx, ty);
                // Also surface any transactional save error to the user.
                drawing.queue_draw();
            }
        }
    });
}

fn connect_split_drag(
    drag: &gtk::GestureDrag,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) {
    // Spatial split gestures are separate from instrument drag-copy and
    // fingering drags. Only the custom-note plot may start this edit.
    let split_drag = Rc::new(Cell::new(None::<(f64, f64)>));
    drag.connect_drag_begin({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&split_drag);
        move |_, wx, wy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            start.set(None);
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            let Some((x, y)) = vp.map_pointer(wx, wy) else {
                return;
            };
            let s = state.borrow();
            if s.screen == Screen::SplitSetup
                && s.split_plot().is_some_and(|plot| plot.contains(x, y))
            {
                start.set(Some((wx, wy)));
            }
        }
    });
    drag.connect_drag_end({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&split_drag);
        move |_, dx, dy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            let Some((wx, wy)) = start.take() else { return };
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            if let (Some(from), Some(to)) =
                (vp.map_pointer(wx, wy), vp.map_pointer(wx + dx, wy + dy))
            {
                state.borrow_mut().stage_native_split_drag(from, to);
                drawing.queue_draw();
            }
        }
    });
}

fn connect_scrollbar_drag(
    drag: &gtk::GestureDrag,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) {
    // ScrollContainer thumb drags are independent of note painting and
    // advanced-card drag-copy, and remain active if the pointer exits the
    // scrollbar track while the mouse button is held.
    let instrument_scroll_drag = Rc::new(Cell::new(None::<(f64, f64)>));
    drag.connect_drag_begin({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&instrument_scroll_drag);
        move |_, wx, wy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            start.set(None);
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            let Some((x, y)) = vp.map_pointer(wx, wy) else {
                return;
            };
            let s = state.borrow();
            if (s.screen == Screen::Settings
                && s.settings_scrollbar()
                    .is_some_and(|(track, _)| track.hit(x, y)))
                || (s.screen == Screen::PartSetup
                    && (s.visual_layout.stage_width - 13. ..s.visual_layout.stage_width - 5.)
                        .contains(&x)
                    && (advanced_parts::PANE_TOP..advanced_parts::PANE_BOTTOM).contains(&y)
                    && advanced_parts::native_scroll_limit(s.advanced_card_count()) > 0.)
            {
                start.set(Some((wx, wy)));
            }
        }
    });
    drag.connect_drag_update({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&instrument_scroll_drag);
        move |_, dx, dy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            let Some((wx, wy)) = start.get() else { return };
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            if let Some((_, y)) = vp.map_pointer(wx + dx, wy + dy) {
                let mut app = state.borrow_mut();
                let changed = if app.screen == Screen::Settings {
                    app.scroll_settings_at(y)
                } else {
                    app.drag_instrument_scrollbar(y)
                };
                if changed {
                    drawing.queue_draw();
                }
            }
        }
    });
    drag.connect_drag_end({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&instrument_scroll_drag);
        move |_, dx, dy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            let Some((wx, wy)) = start.take() else { return };
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            if let Some((_, y)) = vp.map_pointer(wx + dx, wy + dy) {
                let mut app = state.borrow_mut();
                let changed = if app.screen == Screen::Settings {
                    app.scroll_settings_at(y)
                } else {
                    app.drag_instrument_scrollbar(y)
                };
                if changed {
                    drawing.queue_draw();
                }
            }
        }
    });
}

fn connect_sheet_pan_drag(
    drag: &gtk::GestureDrag,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    sheet_click: &Rc<Cell<Option<(f64, f64)>>>,
) {
    let sheet_drag = Rc::new(Cell::new(None::<(f64, f64, f64, bool)>));
    drag.connect_drag_begin({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&sheet_drag);
        move |_, wx, wy| {
            start.set(None);
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            if let Some((x, y)) = vp.map_pointer(wx, wy)
                && state.borrow().sheet_pan_view_at(x, y).is_some()
            {
                start.set(Some((x, y, 0., false)));
            }
        }
    });
    drag.connect_drag_update({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let start = Rc::clone(&sheet_drag);
        let pending = Rc::clone(sheet_click);
        move |gesture, _, dy| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            let Some((x, y, last, claimed)) = start.get() else {
                return;
            };
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            let dy = dy / vp.scale;
            if !claimed && dy.abs() < 4. {
                return;
            }
            let view = state.borrow().sheet_pan_view_at(x, y);
            let Some(view) = view else {
                start.set(None);
                return;
            };
            pending.set(None);
            if !claimed {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
            start.set(Some((x, y, dy, true)));
            let app = state.borrow();
            if app
                .sheet
                .as_ref()
                .is_some_and(|sheet| sheet.pan_by(view, app.transport_clock.seconds, dy - last))
            {
                drawing.queue_draw();
            }
        }
    });
    drag.connect_drag_end({
        let start = Rc::clone(&sheet_drag);
        move |_, _, _| {
            start.set(None);
        }
    });
    drag.connect_cancel({
        let start = Rc::clone(&sheet_drag);
        move |_, _| {
            start.set(None);
        }
    });
}

fn connect_score_selection_drag(
    drag: &gtk::GestureDrag,
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
) {
    let origin = Rc::new(Cell::new(None::<(f64, f64)>));
    drag.connect_drag_begin({
        let origin = origin.clone();
        let state = state.clone();
        let drawing = drawing.downgrade();
        move |_, wx, wy| {
            origin.set(None);
            if let Some(drawing) = drawing.upgrade() {
                let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
                if let Some((x, y)) = vp.map_pointer(wx, wy)
                    && state.borrow().score_drag_start(x, y)
                {
                    origin.set(Some((x, y)));
                }
            }
        }
    });
    drag.connect_drag_update({
        let origin = origin.clone();
        let state = state.clone();
        let drawing = drawing.downgrade();
        move |gesture, dx, dy| {
            let (Some((x, y)), Some(drawing)) = (origin.get(), drawing.upgrade()) else {
                return;
            };
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            if dx.hypot(dy) / vp.scale < 4. {
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            state
                .borrow_mut()
                .score_drag_update((x, y, x + dx / vp.scale, y + dy / vp.scale));
            drawing.queue_draw();
        }
    });
    drag.connect_drag_end({
        let origin = origin.clone();
        let state = state.clone();
        let drawing = drawing.downgrade();
        move |_, _, _| {
            if origin.take().is_some() {
                state.borrow_mut().score_drag_finish();
                if let Some(drawing) = drawing.upgrade() {
                    drawing.queue_draw();
                }
            }
        }
    });
    drag.connect_cancel({
        let origin = origin.clone();
        let state = state.clone();
        let drawing = drawing.downgrade();
        move |_, _| {
            if origin.take().is_some() {
                state.borrow_mut().free_session.free_score_rectangle = None;
                if let Some(drawing) = drawing.upgrade() {
                    drawing.queue_draw();
                }
            }
        }
    });
}

fn connect_motion_and_scroll(state: &Rc<RefCell<State>>, drawing: &gtk::DrawingArea) {
    let motion = gtk::EventControllerMotion::new();
    motion.connect_motion({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        move |_, x, y| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            let vp = viewport::Viewport::playback(drawing.width(), drawing.height());
            let point = vp.map_pointer(x, y).unwrap_or((-1., -1.));
            let needs_draw = {
                let mut app_state = state.borrow_mut();
                app_state.pointer_moved();
                app_state.update_pointer(point.0, point.1)
            };
            let tooltip_changed = state.borrow_mut().update_ui_tooltip(point.0, point.1);
            if needs_draw || tooltip_changed {
                drawing.queue_draw();
            }
        }
    });
    motion.connect_leave({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        move |_| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            let mut app = state.borrow_mut();
            let changed = app.update_pointer(-1., -1.);
            let tooltip = app.settings_nav.ui_tooltip.take().is_some();
            if changed || tooltip {
                drawing.queue_draw();
            }
        }
    });
    drawing.add_controller(motion);
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.connect_scroll({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        move |controller, _, dy| {
            let Some(drawing) = drawing.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let control = controller
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK);
            state.borrow_mut().scroll_modified(dy, control);
            drawing.queue_draw();
            glib::Propagation::Stop
        }
    });
    drawing.add_controller(scroll);
}

fn connect_keys(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
) {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let window = window.downgrade();
        move |controller, key, _, modifiers| {
            let Some(drawing) = drawing.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let Some(window) = window.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if crate::modal::is_open(&window) {
                return glib::Propagation::Proceed;
            }
            handle_key_press(
                &state,
                &drawing,
                &window,
                key,
                modifiers,
                Some(controller.current_event_time()),
            )
        }
    });
    let releases = gtk::EventControllerKey::new();
    releases.set_propagation_phase(gtk::PropagationPhase::Capture);
    releases.connect_key_released({
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let window = window.downgrade();
        move |controller, key, _, _| {
            let Some(drawing) = drawing.upgrade() else {
                return;
            };
            if window.upgrade().is_some_and(|w| crate::modal::is_open(&w)) {
                if state
                    .borrow_mut()
                    .release_held_desktop_key(key, Some(controller.current_event_time()))
                {
                    drawing.queue_draw();
                }
                return;
            }
            state
                .borrow_mut()
                .key_at(key, false, Some(controller.current_event_time()));
            drawing.queue_draw();
        }
    });
    window.add_controller(keys);
    window.add_controller(releases);
}

fn connect_mcp(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
    closed: &Rc<Cell<bool>>,
) {
    if MCP_ENABLED.swap(false, std::sync::atomic::Ordering::SeqCst) {
        let calls = mcp::spawn();
        let state = Rc::clone(state);
        let drawing = drawing.downgrade();
        let window = window.downgrade();
        let closed = Rc::clone(closed);
        let mut eof_since: Option<Instant> = None;
        glib::timeout_add_local(Duration::from_millis(10), move || {
            if closed.get() {
                mcp::close_transport();
                return glib::ControlFlow::Break;
            }
            let (Some(drawing), Some(window)) = (drawing.upgrade(), window.upgrade()) else {
                mcp::close_transport();
                return glib::ControlFlow::Break;
            };
            if mcp::transport_failed() {
                mcp::close_transport();
                window.close();
                return glib::ControlFlow::Break;
            }
            // Bound each dispatch batch to preserve GTK responsiveness.
            for _ in 0..16 {
                match calls.try_recv() {
                    Ok(call) => {
                        mcp_execute(call, &state, &drawing, &window);
                        if closed.get() || mcp::transport_failed() {
                            mcp::close_transport();
                            if !closed.get() {
                                window.close();
                            }
                            return glib::ControlFlow::Break;
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        // Drain queued replies and one in-flight capture,
                        // but do not keep the window alive indefinitely on
                        // stalled storage or a peer no longer reading.
                        let since = *eof_since.get_or_insert_with(Instant::now);
                        if (mcp::capture_pending() || mcp::has_pending_output())
                            && since.elapsed() < Duration::from_secs(15)
                        {
                            return glib::ControlFlow::Continue;
                        }
                        // EOF ends the MCP-controlled window, not other GIO windows.
                        mcp::close_transport();
                        window.close();
                        return glib::ControlFlow::Break;
                    }
                }
            }
            glib::ControlFlow::Continue
        });
    }
}

fn connect_frame_clock(state: &Rc<RefCell<State>>, drawing: &gtk::DrawingArea) {
    // Both classic and Vulkan motion follow the display frame clock.
    // The independent timer remains responsible for transport/MIDI.
    let cinematic_state = Rc::downgrade(state);
    drawing.add_tick_callback(move |widget, _| {
        let Some(state) = cinematic_state.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let redraw = {
            let s = state.borrow();
            s.cinema_requested()
                || (s.screen == Screen::Play
                    && (s.playing
                        || s.accompaniment_until.is_some()
                        || s.free_session.free_score_transport.is_some()))
        };
        if redraw {
            widget.queue_draw();
        }
        glib::ControlFlow::Continue
    });
}

fn connect_transport_timer(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
    midi_window_id: u64,
    closed: Rc<Cell<bool>>,
    close_after_score: Rc<Cell<bool>>,
) {
    let mut cursor_hidden = false;
    let transparent_cursor_bytes = glib::Bytes::from_owned(vec![0u8; 4]);
    let transparent_cursor_texture = gdk::MemoryTexture::new(
        1,
        1,
        gdk::MemoryFormat::R8g8b8a8,
        &transparent_cursor_bytes,
        4,
    );
    let transparent_cursor = gdk::Cursor::from_texture(&transparent_cursor_texture, 0, 0, None);
    let state = Rc::clone(state);
    let drawing = drawing.downgrade();
    let closing_window = window.downgrade();
    let mut history_epoch = None;
    let mut preference_epoch = SHARED_PREFERENCE_EPOCH.with(Cell::get);
    glib::timeout_add_local(Duration::from_millis(16), move || {
        if closed.get() {
            return glib::ControlFlow::Break;
        }
        let Some(drawing) = drawing.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let midi_owner_since = MIDI_WINDOW_OWNER.with(|owner| owner.borrow().since(midi_window_id));
        let epoch = HISTORY_EPOCH.with(Cell::get);
        let needs_draw = {
            let mut state = state.borrow_mut();
            let changed = HISTORY_REFRESH.with(|refresh| {
                refresh
                    .borrow_mut()
                    .poll(&mut state, &mut history_epoch, epoch, Instant::now())
            });
            let current = SHARED_PREFERENCE_EPOCH.with(Cell::get);
            let prefs_changed =
                if preference_epoch != current && state.can_refresh_shared_preferences() {
                    preference_epoch = current;
                    state.refresh_shared_preferences()
                } else {
                    false
                };
            state.tick(midi_owner_since) || changed || prefs_changed
        };
        let choice = if closing_window
            .upgrade()
            .is_some_and(|w| !crate::modal::is_open(&w))
        {
            state.borrow_mut().library_data.retro_choice.take()
        } else {
            None
        };
        if let (Some((path, info, intent, options)), Some(window)) =
            (choice, closing_window.upgrade())
        {
            state.borrow_mut().release_desktop_inputs();
            crate::modal::set_palette(&window, &state.borrow().visual_layout.theme_name);
            retro_input::show_choice(&state, &window, path, info, intent, options);
        }
        if let Some(window) = closing_window.upgrade()
            && !crate::modal::is_open(&window)
        {
            let guidance = state.borrow_mut().free_session.score_guidance.take();
            let visible = state.borrow().free_score_visible();
            if let Some(guidance) = guidance
                && visible
            {
                crate::free_score_ui::show_score_guidance(&state, &window, guidance);
            }
        }
        if close_after_score.get() {
            let saved = {
                let state = state.borrow();
                !state.native_score_deferred
                    && state.practice_session.pending_lesson_score.is_none()
                    && state.practice_session.pending_rhythm_score.is_none()
            };
            if saved {
                close_after_score.set(false);
                if let Some(window) = closing_window.upgrade() {
                    window.close();
                    if closed.get() {
                        return glib::ControlFlow::Break;
                    }
                }
            }
        }
        let should_hide = state.borrow().cursor_hidden;
        if should_hide != cursor_hidden {
            drawing.set_cursor(should_hide.then_some(&transparent_cursor));
            cursor_hidden = should_hide;
        }
        if needs_draw {
            drawing.queue_draw();
        }
        glib::ControlFlow::Continue
    });
}
pub(crate) fn run() {
    let mut args = std::env::args().collect::<Vec<_>>();
    let mcp_requested = mcp::take_flag(&mut args);
    if mcp_requested {
        if let Err(error) = mcp::reserve_stdout() {
            eprintln!("MCP: stdout unavailable: {error}");
            std::process::exit(2);
        }
        MCP_ENABLED.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    if app_paths::data_home().is_none() || app_paths::state_home().is_none() {
        eprintln!(
            "Impossible de déterminer les chemins de données et d'état absolus : configurez XDG_DATA_HOME et XDG_STATE_HOME."
        );
        std::process::exit(2);
    }
    if let Err(error) = music_font::register_bravura() {
        eprintln!("SMuFL glyphs unavailable: {error}");
    }
    let app = gtk::Application::builder()
        .application_id("org.opensynthesia.player")
        .flags(gtk::gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_activate(|app| {
        build_ui(app, Rc::new(RefCell::new(State::new())));
    });
    app.connect_open(|app, files, _| {
        let state = Rc::new(RefCell::new(State::new_with_scan(true)));
        if let Some(path) = file_drop::first_local_song(files) {
            state.borrow_mut().load(&path);
        } else {
            state.borrow_mut().message = "Ouvrez un morceau MIDI, MusicXML ou rétro local".into();
        }
        build_ui(app, state);
    });
    // MCP is bound to the process's own stdin/stdout. A secondary
    // invocation must not forward an activation and pretend to serve it.
    if mcp_requested {
        if let Err(error) = app.register(None::<&gtk::gio::Cancellable>) {
            eprintln!("MCP: unable to register GTK application: {error}");
            std::process::exit(2);
        }
        if app.is_remote() {
            eprintln!(
                "MCP: une instance Synthesis existe déjà dans cette session D-Bus ; utilisez une session isolée."
            );
            std::process::exit(2);
        }
    }
    app.run_with_args(&args);
}
