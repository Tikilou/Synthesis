// SPDX-License-Identifier: AGPL-3.0-only
//! Application action dispatch shared by GTK callbacks.

use super::Action;
use super::State;
use crate::audio_prefs;
use crate::cinema;
use crate::free_record;
use crate::free_score_ui;
use crate::imported;
use crate::retro_input;
use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

pub(crate) fn handle_action(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
    action: Action,
) {
    if crate::modal::is_open(window) {
        return;
    }
    if matches!(
        action,
        Action::CinemaMedia
            | Action::CinemaEffects
            | Action::AddProfile
            | Action::SaveRecording
            | Action::ChooseSoundfont
            | Action::ChooseFolder
            | Action::FreeScoreCommand(_)
            | Action::FreeScoreHelp
            | Action::OpenFreeScore
            | Action::Compose
            | Action::OpenFile
    ) {
        state.borrow_mut().release_desktop_inputs();
        crate::modal::set_palette(window, &state.borrow().visual_layout.theme_name);
    }
    match action {
        Action::None => {}
        Action::Compose => crate::compose_ui::show_dialog(state, drawing, window),
        Action::CinemaMedia => cinema::media::show_dialog(state, drawing, window),
        Action::CinemaEffects => cinema::editor::show_dialog(state, drawing, window),
        Action::ToggleFullscreen => {
            if window.is_fullscreen() {
                window.unfullscreen();
            } else {
                window.fullscreen();
            }
        }
        Action::ResizeWindow(w, h) => {
            if !window.is_fullscreen() {
                window.unmaximize();
                window.set_default_size(w, h);
                drawing.queue_draw();
            }
        }
        Action::Quit => window.close(),
        Action::TestAudio => {
            let response = state
                .borrow()
                .audio_state
                .synth
                .as_ref()
                .map(|a| a.test_tone());
            if let Some(response) = response {
                state.borrow_mut().message = "Test de la sortie audio...".into();
                let state = Rc::clone(state);
                let drawing = drawing.clone();
                glib::timeout_add_local(Duration::from_millis(60), move || {
                    match response.try_recv() {
                        Ok(result) => {
                            state.borrow_mut().message = match result {
                                Ok(message) => message,
                                Err(error) => format!("Test audio impossible : {error}"),
                            };
                            drawing.queue_draw();
                            glib::ControlFlow::Break
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            state.borrow_mut().message = "Le thread audio ne répond plus".into();
                            drawing.queue_draw();
                            glib::ControlFlow::Break
                        }
                    }
                });
            } else {
                state.borrow_mut().message = "Service audio indisponible".into();
            }
        }
        Action::AddProfile => {
            let dialog = crate::modal::Modal::new(window, "Créer un profil", 580, 0);
            let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
            content.set_margin_start(16);
            content.set_margin_end(16);
            content.set_margin_top(16);
            content.set_margin_bottom(16);
            content.append(&gtk::Label::new(Some(
                "Nom du nouveau profil (32 caractères maximum)",
            )));
            let name = gtk::Entry::new();
            name.set_max_length(32);
            content.append(&name);
            let result_label = gtk::Label::new(None);
            content.append(&result_label);
            let controls = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let cancel = gtk::Button::with_label("Annuler");
            let accept = gtk::Button::with_label("Créer le profil");
            controls.append(&cancel);
            controls.append(&accept);
            content.append(&controls);
            dialog.set_child(&content);
            cancel.connect_clicked({
                let dialog = dialog.clone();
                move |_| dialog.close()
            });
            accept.connect_clicked({
                let state = Rc::clone(state);
                let drawing = drawing.clone();
                let dialog = dialog.clone();
                let name = name.clone();
                move |_| {
                    let created = state.borrow_mut().profile_add(name.text().as_str());
                    let msg = state.borrow().message.clone();
                    if created {
                        dialog.close();
                    } else {
                        result_label.set_text(&msg);
                    }
                    drawing.queue_draw();
                }
            });
            name.connect_activate({
                let accept = accept.downgrade();
                move |_| {
                    if let Some(accept) = accept.upgrade() {
                        accept.emit_clicked();
                    }
                }
            });
            dialog.present();
            name.grab_focus();
        }
        Action::SaveRecording => {
            let save_window =
                crate::modal::Modal::new(window, "Enregistrer le morceau MIDI", 620, 0);
            let area = gtk::Box::new(gtk::Orientation::Vertical, 12);
            area.set_margin_start(16);
            area.set_margin_end(16);
            area.set_margin_top(16);
            area.set_margin_bottom(16);
            area.append(&gtk::Label::new(Some(
                "Nom du morceau (enregistré dans la bibliothèque MIDI)",
            )));
            let name = gtk::Entry::new();
            name.set_max_length(200);
            name.set_text("Ma session");
            area.append(&name);
            area.append(&gtk::Label::new(Some("Précision rythmique")));
            let help = gtk::Label::new(Some(
                "Sans quantification : conserve le rythme et les durées réellement joués.",
            ));
            help.set_wrap(true);
            help.set_max_width_chars(46);
            area.append(&help);
            let quant = gtk::DropDown::from_strings(&[
                "Sans quantification (jeu original)",
                free_record::Quantization::Quarter.label(),
                free_record::Quantization::Eighth.label(),
                free_record::Quantization::Sixteenth.label(),
            ]);
            quant.set_selected(0);
            area.append(&quant);
            let save_status = gtk::Label::new(None);
            area.append(&save_status);
            let actions = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let cancel = gtk::Button::with_label("Annuler");
            let save = gtk::Button::with_label("Sauvegarder");
            actions.append(&cancel);
            actions.append(&save);
            area.append(&actions);
            save_window.set_child(&area);
            cancel.connect_clicked({
                let save_window = save_window.clone();
                move |_| save_window.close()
            });
            save.connect_clicked({
                let state = Rc::clone(state);
                let drawing = drawing.clone();
                let save_window = save_window.clone();
                let name = name.clone();
                move |_| {
                    let grid = quant
                        .selected()
                        .checked_sub(1)
                        .map(free_record::Quantization::from_menu_index);
                    state
                        .borrow_mut()
                        .free_record_save(name.text().as_str(), grid);
                    drawing.queue_draw();
                    let saved = !state.borrow().free_session.free_recorder.has_notes();
                    if saved {
                        save_window.close();
                    } else {
                        save_status.set_text(&state.borrow().message);
                    }
                }
            });
            name.connect_activate({
                let save = save.downgrade();
                move |_| {
                    if let Some(save) = save.upgrade() {
                        save.emit_clicked();
                    }
                }
            });
            save_window.present();
            name.grab_focus();
        }
        Action::ChooseSoundfont => {
            if state.borrow().audio_state.audio_loading
                || state.borrow().audio_state.synth.is_none()
            {
                state.borrow_mut().message =
                    "Audio indisponible ou chargement déjà en cours".into();
                return;
            }
            state.borrow_mut().audio_state.audio_loading = true;
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Banques SoundFont (*.sf2, *.sf3)"));
            filter.add_pattern("*.sf2");
            filter.add_pattern("*.sf3");
            let weak_state = Rc::downgrade(state);
            let drawing = drawing.downgrade();
            crate::modal::choose_path(
                window,
                "Sélectionner une banque SoundFont SF2/SF3",
                false,
                Some(&filter),
                move |result| {
                    let (Some(state), Some(drawing)) = (weak_state.upgrade(), drawing.upgrade())
                    else {
                        return;
                    };
                    let mut s = state.borrow_mut();
                    if !s.audio_state.audio_loading || s.audio_state.synth.is_none() {
                        return;
                    }
                    match result {
                        Some(path) if audio_prefs::Preferences::valid_soundfont(&path) => {
                            let rx = s
                                .audio_state
                                .synth
                                .as_ref()
                                .expect("live service")
                                .change_soundfont(path.clone());
                            s.audio_state.soundfont_result = Some((path, rx));
                            s.message = "Chargement de la banque SoundFont...".into();
                        }
                        Some(_) => {
                            s.audio_state.audio_loading = false;
                            s.message = "Sélectionnez un fichier SF2 ou SF3 existant".into();
                        }
                        None => {
                            s.audio_state.audio_loading = false;
                        }
                    }
                    drawing.queue_draw();
                },
            );
        }
        Action::TrashSong(path) => {
            let file = gtk::gio::File::for_path(&path);
            let state = Rc::clone(state);
            let drawing = drawing.clone();
            file.trash_async(
                glib::Priority::DEFAULT,
                None::<&gtk::gio::Cancellable>,
                move |result| {
                    let status = result.map(|()| path.clone()).map_err(|e| e.to_string());
                    state.borrow_mut().recycle_finished(status);
                    drawing.queue_draw();
                },
            );
        }
        Action::ChooseFolder => {
            let state = Rc::clone(state);
            let drawing = drawing.clone();
            crate::modal::choose_path(
                window,
                "Ajouter un dossier musical à surveiller",
                true,
                None,
                move |result| {
                    if let Some(path) = result {
                        state.borrow_mut().add_watch_folder(&path);
                    }
                    drawing.queue_draw();
                },
            );
        }
        Action::FreeScoreCommand(command) => {
            free_score_ui::show_score_command(state, drawing, window, command)
        }
        Action::FreeScoreHelp => free_score_ui::show_score_help(state, drawing, window),
        Action::OpenFreeScore => free_score_ui::open_free_score_dialog(state, drawing, window),
        Action::OpenFile => {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("MIDI, MusicXML, musiques de consoles rétro"));
            for ext in retro_midi::EXTENSIONS {
                filter.add_pattern(&format!("*.{ext}"));
                filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
            }
            for pattern in [
                "*.mid",
                "*.midi",
                "*.kar",
                "*.rmi",
                "*.xml",
                "*.musicxml",
                "*.mxl",
            ] {
                filter.add_pattern(pattern);
            }
            let state = Rc::clone(state);
            let drawing = drawing.clone();
            crate::modal::choose_path(
                window,
                "Importer un morceau MIDI, MusicXML ou rétro",
                false,
                Some(&filter),
                move |result| {
                    if let Some(path) = result {
                        let mut state = state.borrow_mut();
                        if retro_input::is_retro(&path) {
                            state.start_retro(
                                &path,
                                retro_input::Intent::Import,
                                retro_input::Options::default(),
                            );
                        } else {
                            match imported::import_midi(&path, &imported::library_dir()) {
                                Ok(imported) => {
                                    state.load(&imported);
                                    state.schedule_library_scan();
                                }
                                Err(error) => {
                                    state.message = format!("Import de morceau refusé : {error}");
                                }
                            }
                        }
                    }
                    drawing.queue_draw();
                },
            );
        }
    }
    drawing.queue_draw();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Screen, modal};
    use std::{path::Path, time::Instant};

    fn find(root: &gtk::Widget, predicate: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
        if predicate(root) {
            return Some(root.clone());
        }
        let mut child = root.first_child();
        while let Some(widget) = child {
            if let Some(found) = find(&widget, predicate) {
                return Some(found);
            }
            child = widget.next_sibling();
        }
        None
    }

    fn pump() {
        let until = Instant::now() + Duration::from_millis(100);
        while Instant::now() < until {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn layer(window: &gtk::ApplicationWindow) -> gtk::Widget {
        let mut child = window.child().unwrap().last_child();
        while let Some(widget) = child {
            if widget.has_css_class("synthesis-modal-layer") && widget.is_visible() {
                return widget;
            }
            child = widget.prev_sibling();
        }
        panic!("No visible modal");
    }

    fn button(window: &gtk::ApplicationWindow, text: &str) -> gtk::Button {
        find(&layer(window), &|w| {
            w.downcast_ref::<gtk::Button>()
                .and_then(|b| b.label())
                .is_some_and(|label| label == text)
        })
        .unwrap_or_else(|| panic!("Missing modal button: {text}"))
        .downcast()
        .unwrap()
    }

    fn entry(window: &gtk::ApplicationWindow) -> gtk::Entry {
        find(&layer(window), &|w| w.is::<gtk::Entry>())
            .unwrap()
            .downcast()
            .unwrap()
    }

    fn verify(window: &gtk::ApplicationWindow, drawing: &gtk::DrawingArea) {
        pump();
        assert!(modal::is_open(window));
        assert!(!drawing.is_sensitive());
        assert_eq!(
            gtk::Window::list_toplevels()
                .into_iter()
                .filter(|w| w.is_visible())
                .count(),
            1,
            "Configuration must stay in the application window"
        );
        let panel = find(&layer(window), &|w| {
            w.has_css_class("synthesis-modal-panel")
        })
        .unwrap();
        assert!(panel.width() > 0 && panel.height() > 0);
        let bounds = panel.compute_bounds(window).unwrap();
        assert!(bounds.x() >= 0. && bounds.y() >= 0.);
        assert!(bounds.x() + bounds.width() <= window.width() as f32 + 1.);
        assert!(bounds.y() + bounds.height() <= window.height() as f32 + 1.);
        let (stride, pixels) = modal::capture(window, window.width(), window.height()).unwrap();
        assert_eq!(pixels.len(), stride * window.height() as usize);
        assert!(
            pixels.iter().any(|b| *b > 100),
            "Modal capture is not blank"
        );
        assert!(pixels[0] < 100, "Background must be dimmed");
    }

    fn pick(window: &gtk::ApplicationWindow, path: &Path, accept: &str) {
        let entry = find(&layer(window), &|w| {
            w.widget_name() == "synthesis-picker-path"
        })
        .unwrap()
        .downcast::<gtk::Entry>()
        .unwrap();
        entry.set_text(&path.to_string_lossy());
        button(window, accept).emit_clicked();
        pump();
        assert!(!modal::is_open(window));
    }

    #[test]
    #[ignore = "requires a private GTK display and isolated application data"]
    fn practice_keyboard_help_and_text_modal_are_independent() {
        assert_eq!(std::env::var("SYNTHESIS_UI_TEST").as_deref(), Ok("1"));
        gtk::init().unwrap();
        let app = gtk::Application::builder()
            .application_id("org.synthesis.PracticeInputTest")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let window = gtk::ApplicationWindow::builder()
            .application(&app)
            .default_width(1024)
            .default_height(768)
            .build();
        let drawing = gtk::DrawingArea::new();
        modal::install(&window, &drawing);
        window.present();
        pump();
        let state = Rc::new(RefCell::new(crate::State::new_with_scan(false)));
        {
            let mut s = state.borrow_mut();
            s.audio_state.synth = None;
            let track = b"\0\x90\x3c\x64\0\x90\x3e\x64\x83\x60\x80\x3c\0\0\x80\x3e\0\0\xff\x2f\0";
            let bytes = [
                b"MThd".as_slice(),
                &6u32.to_be_bytes(),
                b"\0\0\0\x01\x01\xe0",
                b"MTrk",
                &(track.len() as u32).to_be_bytes(),
                track,
            ]
            .concat();
            let song = crate::midi::parse(&bytes, "fixture.mid").unwrap();
            s.play_span = crate::play_span::PlaySpan::new(Some(0.), None, song.duration);
            s.song = Some(std::sync::Arc::new(song));
            s.parts = None;
            s.screen = Screen::Play;
            s.free_session.free_play = false;
            s.concurrent_chords = false;
            s.accompaniment = false;
            s.desktop_octave = 0;
            s.toggle_learning_scope(true);
            s.game_help_open = true;
        }
        let press = |key| {
            super::super::handle_key_press(
                &state,
                &drawing,
                &window,
                key,
                gtk::gdk::ModifierType::empty(),
                None,
            )
        };
        press(gtk::gdk::Key::q);
        assert!(state.borrow().pressed.contains(&(0, 60)));
        assert_eq!(
            state
                .borrow()
                .practice_session
                .lesson
                .as_ref()
                .unwrap()
                .good(),
            1
        );
        let dialog = modal::Modal::new(&window, "Text entry", 480, 220);
        let input = gtk::Entry::new();
        dialog.set_child(&input);
        dialog.present();
        pump();
        assert!(
            state
                .borrow_mut()
                .release_held_desktop_key(gtk::gdk::Key::q, None)
        );
        assert!(state.borrow().pressed.is_empty());
        press(gtk::gdk::Key::s);
        assert!(
            state.borrow().pressed.is_empty(),
            "text dialog must not play behind it"
        );
        assert_eq!(
            state
                .borrow()
                .practice_session
                .lesson
                .as_ref()
                .unwrap()
                .good(),
            1
        );
        dialog.close();
        pump();
        press(gtk::gdk::Key::s);
        assert!(
            state
                .borrow()
                .practice_session
                .lesson
                .as_ref()
                .unwrap()
                .completed()
        );
        state
            .borrow_mut()
            .release_held_desktop_key(gtk::gdk::Key::s, None);
        window.close();
        println!(
            "Musical input through help, release during dialog, and protected text input: PASS"
        );
    }

    #[test]
    #[ignore = "requires a private GTK display and isolated application data"]
    fn score_confirmation_fits_content_in_every_language() {
        assert_eq!(std::env::var("SYNTHESIS_UI_TEST").as_deref(), Ok("1"));
        gtk::init().unwrap();
        let app = gtk::Application::builder()
            .application_id("org.synthesis.ConfirmationLayoutTest")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let window = gtk::ApplicationWindow::builder()
            .application(&app)
            .default_width(1024)
            .default_height(768)
            .build();
        let drawing = gtk::DrawingArea::new();
        drawing.set_draw_func(|_, cr, _, _| {
            cr.set_source_rgb(0.65, 0.65, 0.65);
            cr.paint().unwrap();
        });
        modal::install(&window, &drawing);
        window.present();
        pump();
        let state = Rc::new(RefCell::new(crate::State::new_with_scan(false)));
        let track = b"\0\x90\x3c\x64\x83\x60\x80\x3c\0\0\xff\x2f\0";
        let bytes = [
            b"MThd".as_slice(),
            &6u32.to_be_bytes(),
            b"\0\0\0\x01\x01\xe0",
            b"MTrk",
            &(track.len() as u32).to_be_bytes(),
            track,
        ]
        .concat();
        state
            .borrow_mut()
            .free_session
            .free_score
            .import_bytes(&bytes, "fixture.mid")
            .unwrap();
        assert!(state.borrow().free_session.free_score.dirty());
        let before = state.borrow().free_session.free_score.score().clone();
        for (width, height) in [(640, 480), (1024, 768), (1600, 900)] {
            window.set_default_size(width, height);
            pump();
            assert_eq!((window.width(), window.height()), (width, height));
            let mut locale = crate::i18n::Locale::default();
            for _ in 0..15 {
                let catalog = crate::i18n::Catalog::load(locale);
                state.borrow_mut().visual_layout.theme.catalog = crate::i18n::Catalog::load(locale);
                crate::free_score_ui::open_score_confirm(
                    &state,
                    &drawing,
                    &window,
                    std::path::PathBuf::from("another.mid"),
                );
                verify(&window, &drawing);
                let scroll = find(&layer(&window), &|w| w.is::<gtk::ScrolledWindow>())
                    .unwrap()
                    .downcast::<gtk::ScrolledWindow>()
                    .unwrap();
                for caption in [
                    "Enregistrer puis ouvrir",
                    "Continuer sans enregistrer",
                    "Annuler",
                ] {
                    let b = button(&window, catalog.text(caption));
                    let bounds = b.compute_bounds(&scroll).unwrap();
                    assert!(
                        bounds.y() >= -1.
                            && bounds.y() + bounds.height() <= scroll.height() as f32 + 1.,
                        "clipped {caption}, {} at {width}x{height}: {:?}, viewport height {}",
                        locale.code(),
                        bounds,
                        scroll.height()
                    );
                    assert!(
                        bounds.x() >= -1.
                            && bounds.x() + bounds.width() <= scroll.width() as f32 + 1.
                    );
                }
                assert!(
                    scroll.vadjustment().upper() <= scroll.vadjustment().page_size() + 1.,
                    "unnecessary scrolling {} at {width}x{height}",
                    locale.code()
                );
                button(&window, catalog.text("Annuler")).emit_clicked();
                pump();
                assert!(!modal::is_open(&window));
                assert_eq!(state.borrow().free_session.free_score.score(), &before);
                locale = locale.next(false);
            }
            println!(
                "Dirty score confirmation {width}x{height}: 15 locales, all three buttons fully visible PASS"
            );
        }
        // A compact modal must grow with a dynamic message, then scroll
        // only after it genuinely exceeds available space.
        let dialog = modal::Modal::new(&window, "Dynamic content", 500, 160);
        let box_ = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let message = gtk::Label::new(Some("Short message"));
        message.set_wrap(true);
        box_.append(&message);
        let end = gtk::Button::with_label("Last action");
        box_.append(&end);
        dialog.set_child(&box_);
        dialog.present();
        verify(&window, &drawing);
        let scroll = find(&layer(&window), &|w| w.is::<gtk::ScrolledWindow>())
            .unwrap()
            .downcast::<gtk::ScrolledWindow>()
            .unwrap();
        let initial = scroll.height();
        message.set_text(&"A longer localized error message. ".repeat(30));
        pump();
        assert!(scroll.height() > initial);
        assert!(
            end.compute_bounds(&scroll).unwrap().bottom_right().y() <= scroll.height() as f32 + 1.
        );
        message.set_text(&"An exceptionally long message.\n".repeat(150));
        pump();
        verify(&window, &drawing);
        assert!(scroll.vadjustment().upper() > scroll.vadjustment().page_size());
        scroll
            .vadjustment()
            .set_value(scroll.vadjustment().upper() - scroll.vadjustment().page_size());
        pump();
        assert!(
            end.compute_bounds(&scroll).unwrap().bottom_right().y() <= scroll.height() as f32 + 1.
        );
        dialog.close();
        window.close();
    }

    #[test]
    #[ignore = "requires a private GTK display and isolated application data"]
    fn score_track_modal_adapts_to_viewport_and_language() {
        assert_eq!(std::env::var("SYNTHESIS_UI_TEST").as_deref(), Ok("1"));
        gtk::init().unwrap();
        let app = gtk::Application::builder()
            .application_id("org.synthesis.TrackLayoutTest")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let window = gtk::ApplicationWindow::builder()
            .application(&app)
            .default_width(1024)
            .default_height(768)
            .build();
        let drawing = gtk::DrawingArea::new();
        drawing.set_draw_func(|_, cr, _, _| {
            cr.set_source_rgb(0.65, 0.65, 0.65);
            cr.paint().unwrap();
        });
        modal::install(&window, &drawing);
        window.present();
        pump();
        let state = Rc::new(RefCell::new(crate::State::new_with_scan(false)));
        // Eight tracks with deliberately very long, unbroken metadata.
        let mut smf = b"MThd\0\0\0\x06\0\x01\0\x08\x01\xe0".to_vec();
        let name = "OrchestraLongInstrumentName".repeat(4);
        for ch in 0..8u8 {
            let mut track = vec![0, 255, 3, name.len() as u8];
            track.extend(name.as_bytes());
            track.extend([
                0,
                0x90 | ch,
                60 + ch,
                90,
                0x83,
                0x60,
                0x80 | ch,
                60 + ch,
                0,
                0,
                255,
                47,
                0,
            ]);
            smf.extend(b"MTrk");
            smf.extend((track.len() as u32).to_be_bytes());
            smf.extend(track);
        }
        state
            .borrow_mut()
            .free_session
            .free_score
            .import_bytes(&smf, "layout.mid")
            .unwrap();
        fn descendants(w: &gtk::Widget, output: &mut Vec<gtk::Widget>) {
            output.push(w.clone());
            let mut child = w.first_child();
            while let Some(c) = child {
                descendants(&c, output);
                child = c.next_sibling();
            }
        }
        for (width, height) in [(640, 480), (1024, 768), (1600, 900)] {
            window.set_default_size(width, height);
            pump();
            assert_eq!(
                (window.width(), window.height()),
                (width, height),
                "viewport"
            );
            let mut locale = crate::i18n::Locale::default();
            for _ in 0..15 {
                state.borrow_mut().visual_layout.theme.catalog = crate::i18n::Catalog::load(locale);
                handle_action(
                    &state,
                    &drawing,
                    &window,
                    Action::FreeScoreCommand(crate::free_score_ui::ScoreCommand::Tracks),
                );
                verify(&window, &drawing);
                let root = layer(&window);
                let mut widgets = vec![];
                descendants(&root, &mut widgets);
                let scrolls = widgets
                    .iter()
                    .filter_map(|w| w.downcast_ref::<gtk::ScrolledWindow>())
                    .collect::<Vec<_>>();
                assert_eq!(scrolls.len(), 1, "one scrolling surface");
                let scroll = scrolls[0];
                assert_eq!(scroll.hscrollbar_policy(), gtk::PolicyType::Never);
                assert!(scroll.vadjustment().upper() > scroll.vadjustment().page_size());
                assert!(
                    scroll.hadjustment().upper() <= scroll.hadjustment().page_size() + 1.,
                    "horizontal overflow {} {} {}: {} > {}",
                    width,
                    height,
                    locale.code(),
                    scroll.hadjustment().upper(),
                    scroll.hadjustment().page_size()
                );
                let list =
                    find(&root, &|w| w.widget_name() == "synthesis-score-track-list").unwrap();
                let mut contents = vec![];
                descendants(&list, &mut contents);
                let cards = contents
                    .iter()
                    .filter(|w| w.has_css_class("synthesis-track-card"))
                    .collect::<Vec<_>>();
                assert_eq!(cards.len(), 8);
                assert_eq!(
                    cards.iter().filter(|w| w.has_css_class("active")).count(),
                    1
                );
                for card in &cards {
                    let mut children = vec![];
                    descendants(card, &mut children);
                    let bounds = card.compute_bounds(&list).unwrap();
                    assert!(
                        bounds.x() >= -1.
                            && bounds.x() + bounds.width() <= list.width() as f32 + 1.
                    );
                    assert_eq!(children.iter().filter(|w| w.is::<gtk::Button>()).count(), 5);
                    assert_eq!(
                        children
                            .iter()
                            .filter(|w| w.is::<gtk::CheckButton>())
                            .count(),
                        1
                    );
                    for w in children.iter().filter(|w| {
                        w.is::<gtk::Label>() || w.is::<gtk::Button>() || w.is::<gtk::CheckButton>()
                    }) {
                        let b = w.compute_bounds(*card).unwrap();
                        assert!(
                            b.x() >= -1. && b.x() + b.width() <= card.width() as f32 + 1.,
                            "{} {:?} {} {}",
                            locale.code(),
                            b,
                            card.width(),
                            w.widget_name()
                        );
                        assert!(
                            b.height() + 1.
                                >= w.measure(gtk::Orientation::Vertical, b.width() as i32).0 as f32,
                            "clipped vertical content {} {:?} bounds {:?} measured {:?}",
                            locale.code(),
                            w,
                            b,
                            w.measure(gtk::Orientation::Vertical, b.width() as i32)
                        );
                        if let Some(label) = w.downcast_ref::<gtk::Label>() {
                            assert!(
                                !label.layout().is_ellipsized(),
                                "truncated label {}",
                                label.text()
                            );
                        }
                    }
                }
                let toolbar =
                    find(&root, &|w| w.widget_name() == "synthesis-modal-toolbar").unwrap();
                let initial = toolbar.compute_bounds(&window).unwrap();
                scroll
                    .vadjustment()
                    .set_value(scroll.vadjustment().upper() - scroll.vadjustment().page_size());
                pump();
                assert_eq!(toolbar.compute_bounds(&window).unwrap(), initial);
                let last = cards.last().unwrap().compute_bounds(scroll).unwrap();
                assert!(
                    last.y() + last.height() <= scroll.height() as f32 + 1.,
                    "last track cannot be reached"
                );
                assert!(modal::cancel_top(&window));
                pump();
                locale = locale.next(false);
            }
            println!(
                "Track modal {width}x{height}: 15 locales, vertical-only scrolling, full track labels and controls PASS"
            );
        }
        window.close();
    }

    #[test]
    #[ignore = "requires a private GTK display and isolated application data"]
    fn all_configuration_modals_share_one_window() {
        assert_eq!(std::env::var("SYNTHESIS_UI_TEST").as_deref(), Ok("1"));
        assert!(std::env::var("DISPLAY").is_ok_and(|d| !d.starts_with(":0")));
        assert!(std::env::var("HOME").is_ok_and(|h| h.contains("synthesis-ui-")));
        gtk::init().unwrap();
        let app = gtk::Application::builder()
            .application_id("org.synthesis.ModalTest")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let window = gtk::ApplicationWindow::builder()
            .application(&app)
            .default_width(1024)
            .default_height(768)
            .build();
        let drawing = gtk::DrawingArea::new();
        drawing.set_draw_func(|_, cr, _, _| {
            cr.set_source_rgb(0.65, 0.65, 0.65);
            cr.paint().unwrap();
        });
        drawing.set_focusable(true);
        modal::install(&window, &drawing);
        window.present();
        pump();
        let state = Rc::new(RefCell::new(crate::State::new_with_scan(false)));
        let show = |action| {
            handle_action(&state, &drawing, &window, action);
            verify(&window, &drawing);
        };
        let cancel = || {
            assert!(modal::cancel_top(&window));
            pump();
            assert!(!modal::is_open(&window));
            assert!(drawing.is_sensitive());
        };

        // Profile entry must not type through to the underlying keyboard or
        // change its screen. Enter confirms the profile; Escape cancels.
        show(Action::AddProfile);
        let previous_screen = state.borrow().screen;
        super::super::handle_press(&state, &drawing, &window, 180., 225.);
        super::super::handle_key_press(
            &state,
            &drawing,
            &window,
            gtk::gdk::Key::q,
            gtk::gdk::ModifierType::empty(),
            None,
        );
        assert!(state.borrow().screen == previous_screen);
        assert!(state.borrow().pressed.is_empty());
        entry(&window).set_text("Modal test");
        entry(&window).emit_activate();
        pump();
        assert!(!modal::is_open(&window));
        assert!(
            state
                .borrow()
                .profile_data
                .profile_store
                .names()
                .iter()
                .any(|n| n == "Modal test")
        );
        show(Action::AddProfile);
        cancel();

        // Both cancel and save preserve the normal recording semantics.
        {
            let mut s = state.borrow_mut();
            let recorder = &mut s.free_session.free_recorder;
            assert!(recorder.start());
            recorder.note_on(0, 60, 90);
            std::thread::sleep(Duration::from_millis(20));
            recorder.note_off(0, 60);
            recorder.stop();
        }
        show(Action::SaveRecording);
        cancel();
        assert!(state.borrow().free_session.free_recorder.has_notes());
        show(Action::SaveRecording);
        entry(&window).set_text("Modal exercise");
        entry(&window).emit_activate();
        pump();
        assert!(!state.borrow().free_session.free_recorder.has_notes());
        assert!(!modal::is_open(&window));

        // Studio cancellation is tested in its separate full workflow.
        show(Action::CinemaEffects);
        cancel();

        // Nested media browser must disable the parent modal until it closes.
        show(Action::CinemaMedia);
        let parent_layer = layer(&window);
        button(&window, "Parcourir…").emit_clicked();
        verify(&window, &drawing);
        assert!(layer(&window) != parent_layer);
        assert!(!parent_layer.is_sensitive());
        assert!(modal::cancel_top(&window));
        pump();
        assert_eq!(layer(&window), parent_layer);
        assert!(parent_layer.is_sensitive());
        assert!(!drawing.is_sensitive());
        cancel();

        // SoundFont cancellation clears the busy flag.
        show(Action::ChooseSoundfont);
        assert!(state.borrow().audio_state.audio_loading);
        cancel();
        assert!(!state.borrow().audio_state.audio_loading);

        let directory = std::env::temp_dir().join("watched");
        std::fs::create_dir(&directory).unwrap();
        show(Action::ChooseFolder);
        pick(&window, &directory, "Sélectionner");
        assert!(
            state
                .borrow()
                .library_data
                .watched_folders
                .folders()
                .contains(&directory)
        );

        let track = b"\0\x90\x3c\x64\x83\x60\x80\x3c\0\0\xff\x2f\0";
        let midi = std::env::temp_dir().join("import.mid");
        let bytes = [
            b"MThd".as_slice(),
            &6u32.to_be_bytes(),
            b"\0\0\0\x01\x01\xe0",
            b"MTrk",
            &(track.len() as u32).to_be_bytes(),
            track,
        ]
        .concat();
        std::fs::write(&midi, bytes).unwrap();
        show(Action::OpenFile);
        let invalid = std::env::temp_dir().join("not-music.txt");
        std::fs::write(&invalid, "invalid").unwrap();
        let path_entry = find(&layer(&window), &|w| {
            w.widget_name() == "synthesis-picker-path"
        })
        .unwrap()
        .downcast::<gtk::Entry>()
        .unwrap();
        path_entry.set_text(&invalid.to_string_lossy());
        button(&window, "Ouvrir").emit_clicked();
        assert!(modal::is_open(&window));
        path_entry.set_text(&std::env::temp_dir().to_string_lossy());
        button(&window, "Aller").emit_clicked();
        let list = find(&layer(&window), &|w| {
            w.widget_name() == "synthesis-picker-list"
        })
        .unwrap()
        .downcast::<gtk::ListView>()
        .unwrap();
        let model = list
            .model()
            .unwrap()
            .downcast::<gtk::SingleSelection>()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        let position = loop {
            if let Some(position) = (0..model.n_items()).find(|&i| {
                model
                    .item(i)
                    .and_downcast::<gtk::gio::FileInfo>()
                    .is_some_and(|info| info.name() == Path::new("import.mid"))
            }) {
                break position;
            }
            assert!(
                Instant::now() < until,
                "Local browser did not list MIDI file"
            );
            pump();
        };
        assert!(!(0..model.n_items()).any(|i| {
            model
                .item(i)
                .and_downcast::<gtk::gio::FileInfo>()
                .is_some_and(|info| info.name() == Path::new("not-music.txt"))
        }));
        model.set_selected(position);
        assert_eq!(path_entry.text().as_str(), midi.to_string_lossy());
        pick(&window, &midi, "Ouvrir");
        assert!(state.borrow().song.is_some());
        show(Action::OpenFreeScore);
        cancel();
        // The score editor must open an actual MIDI file, including with a dirty score.
        show(Action::FreeScoreHelp);
        assert!(
            find(&layer(&window), &|w| w
                .downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.text().as_str() == "Glossaire"))
            .is_some()
        );
        cancel();
        show(Action::OpenFreeScore);
        pick(&window, &midi, "Ouvrir");
        assert_eq!(state.borrow().free_session.free_score.note_count(), 1);
        assert!(state.borrow().free_session.free_score.dirty());
        let before = state.borrow().free_session.free_score.score().clone();
        let midi2 = std::env::temp_dir().join("another.MIDI");
        let mut bytes = std::fs::read(&midi).unwrap();
        for i in 0..bytes.len() - 1 {
            if matches!(bytes[i], 0x90 | 0x80) && bytes[i + 1] == 60 {
                bytes[i + 1] = 64;
            }
        }
        std::fs::write(&midi2, bytes).unwrap();
        let choose_dirty = |path: &Path| {
            show(Action::OpenFreeScore);
            let e = find(&layer(&window), &|w| {
                w.widget_name() == "synthesis-picker-path"
            })
            .unwrap()
            .downcast::<gtk::Entry>()
            .unwrap();
            e.set_text(&path.to_string_lossy());
            button(&window, "Ouvrir").emit_clicked();
            pump();
            verify(&window, &drawing);
        };
        choose_dirty(&midi2);
        cancel();
        assert_eq!(state.borrow().free_session.free_score.score(), &before);
        let bad = std::env::temp_dir().join("broken.mid");
        std::fs::write(&bad, b"not midi").unwrap();
        choose_dirty(&bad);
        button(&window, "Continuer sans enregistrer").emit_clicked();
        pump();
        assert!(!modal::is_open(&window));
        assert!(state.borrow().message.starts_with("Ouverture impossible"));
        assert_eq!(state.borrow().free_session.free_score.score(), &before);
        let score_dir = std::env::temp_dir().join("named-scores");
        std::fs::create_dir(&score_dir).unwrap();
        let set_destination = |name: &str| {
            for (id, value) in [
                (
                    "synthesis-score-save-folder",
                    score_dir.to_string_lossy().to_string(),
                ),
                ("synthesis-score-save-name", name.to_owned()),
            ] {
                find(&layer(&window), &|w| w.widget_name() == id)
                    .unwrap()
                    .downcast::<gtk::Entry>()
                    .unwrap()
                    .set_text(&value);
            }
        };
        choose_dirty(&midi2);
        button(&window, "Enregistrer puis ouvrir").emit_clicked();
        pump();
        verify(&window, &drawing);
        set_destination("Before opening");
        button(&window, "Enregistrer").emit_clicked();
        pump();
        assert!(!modal::is_open(&window));
        assert!(score_dir.join("Before opening.osscore").is_file());
        assert!(
            state.borrow().message.starts_with("Partition importée"),
            "{}",
            state.borrow().message
        );
        assert_ne!(state.borrow().free_session.free_score.score(), &before);
        assert!(state.borrow().free_session.free_score.dirty());
        use crate::free_score_ui::ScoreCommand;
        show(Action::FreeScoreCommand(ScoreCommand::Save));
        set_destination("My editable score");
        button(&window, "Enregistrer").emit_clicked();
        pump();
        assert!(!modal::is_open(&window));
        let native = score_dir.join("My editable score.osscore");
        assert!(native.is_file());
        assert_eq!(
            state.borrow().free_session.free_score.document_path(),
            Some(native.as_path())
        );
        assert!(!state.borrow().free_session.free_score.dirty());
        // A track selector and exact-event editor share the same in-window host.
        show(Action::FreeScoreCommand(ScoreCommand::Tracks));
        verify(&window, &drawing);
        button(&window, "Solo").emit_clicked();
        pump();
        button(&window, "Toutes les pistes").emit_clicked();
        pump();
        button(&window, "Notes exactes").emit_clicked();
        pump();
        verify(&window, &drawing);
        let velocity = find(&layer(&window), &|w| {
            w.widget_name() == "synthesis-exact-velocity"
        })
        .unwrap()
        .downcast::<gtk::SpinButton>()
        .unwrap();
        let old = velocity.value();
        velocity.set_value(if old < 127. { old + 1. } else { old - 1. });
        button(&window, "Appliquer").emit_clicked();
        pump();
        verify(&window, &drawing);
        button(&window, "Fermer").emit_clicked();
        pump();
        assert!(!modal::is_open(&window));
        assert!(state.borrow().free_session.free_score.dirty());
        assert!(
            state
                .borrow()
                .free_session
                .free_score
                .score()
                .source
                .as_ref()
                .unwrap()
                .original
                .is_some()
        );
        state.borrow_mut().free_session.free_score.undo();
        assert!(!state.borrow().free_session.free_score.dirty());
        // Mixer and channel automation use the same exact native document
        // and must participate in its undo history.
        show(Action::FreeScoreCommand(ScoreCommand::Tracks));
        button(&window, "Mixage").emit_clicked();
        verify(&window, &drawing);
        let enabled = find(&layer(&window), &|w| {
            w.widget_name() == "synthesis-mix-enable-volume"
        })
        .unwrap()
        .downcast::<gtk::CheckButton>()
        .unwrap();
        enabled.set_active(true);
        let volume = find(&layer(&window), &|w| {
            w.widget_name() == "synthesis-mix-volume"
        })
        .unwrap()
        .downcast::<gtk::SpinButton>()
        .unwrap();
        volume.set_value(71.);
        button(&window, "Appliquer").emit_clicked();
        pump();
        assert!(!modal::is_open(&window));
        assert_eq!(
            crate::free_score_automation::Automation::load(
                state.borrow().free_session.free_score.score(),
                (0, 0)
            )
            .unwrap()
            .initial()
            .0,
            71
        );
        state.borrow_mut().free_session.free_score.undo();
        assert!(!state.borrow().free_session.free_score.dirty());
        show(Action::FreeScoreCommand(ScoreCommand::Tracks));
        button(&window, "Automatisation MIDI").emit_clicked();
        verify(&window, &drawing);
        let kind = find(&layer(&window), &|w| {
            w.widget_name() == "synthesis-automation-kind"
        })
        .unwrap()
        .downcast::<gtk::DropDown>()
        .unwrap();
        kind.set_selected(2);
        let value = find(&layer(&window), &|w| {
            w.widget_name() == "synthesis-automation-value"
        })
        .unwrap()
        .downcast::<gtk::SpinButton>()
        .unwrap();
        value.set_value(-123.);
        button(&window, "Ajouter un événement").emit_clicked();
        verify(&window, &drawing);
        assert!(
            crate::free_score_automation::Automation::load(
                state.borrow().free_session.free_score.score(),
                (0, 0)
            )
            .unwrap()
            .events
            .iter()
            .any(|e| e.command
                == crate::midi::Command::PitchBend {
                    channel: 0,
                    value: -123
                })
        );
        button(&window, "Fermer").emit_clicked();
        pump();
        state.borrow_mut().free_session.free_score.undo();
        assert!(!state.borrow().free_session.free_score.dirty());

        // Test actual playback with two long-held notes, without involving
        // the user's audio devices or modifying their preferences.
        let (old_editor, old_screen, old_free, old_staff) = {
            let mut s = state.borrow_mut();
            let tracks = [
                vec![0, 0x90, 60, 90, 0x96, 0x40, 0x80, 60, 0, 0, 255, 47, 0],
                vec![0, 0x91, 64, 90, 0x96, 0x40, 0x81, 64, 0, 0, 255, 47, 0],
            ];
            let mut smf = b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0".to_vec();
            for track in tracks {
                smf.extend(b"MTrk");
                smf.extend((track.len() as u32).to_be_bytes());
                smf.extend(track);
            }
            let mut e = crate::free_score::Editor::default();
            e.import_bytes(&smf, "live.mid").unwrap();
            e.click_track = false;
            let old = (
                std::mem::replace(&mut s.free_session.free_score, e),
                s.screen,
                s.free_session.free_play,
                s.show_staff,
            );
            s.screen = crate::Screen::Play;
            s.free_session.free_play = true;
            s.show_staff = true;
            s.toggle_free_score_transport(true);
            assert!(s.free_session.free_score_transport.is_some());
            old
        };
        let until = Instant::now() + Duration::from_secs(2);
        let before_position = loop {
            pump();
            let mut s = state.borrow_mut();
            s.tick_free_score_transport();
            let t = s.free_session.free_score_transport.as_ref().unwrap();
            if t.position > 0.1 {
                break t.position;
            }
            assert!(Instant::now() < until, "score playback failed to advance");
        };
        let x = 12. + 5.5 * (state.borrow().visual_layout.stage_width - 24.) / 7.;
        super::super::handle_press(&state, &drawing, &window, x, 168.);
        verify(&window, &drawing);
        button(&window, "Solo").emit_clicked();
        pump();
        {
            let mut s = state.borrow_mut();
            s.tick_free_score_transport();
            let t = s.free_session.free_score_transport.as_ref().unwrap();
            assert!(t.position >= before_position, "solo reset playback");
            assert_eq!(t.notes.len(), 1);
            assert_eq!(t.notes[0].track, 0);
        }
        button(&window, "Toutes les pistes").emit_clicked();
        pump();
        {
            let mut s = state.borrow_mut();
            s.tick_free_score_transport();
            let t = s.free_session.free_score_transport.as_ref().unwrap();
            assert!(t.position >= before_position);
            assert_eq!(t.notes.len(), 2);
        }
        button(&window, "Fermer").emit_clicked();
        pump();
        {
            let mut s = state.borrow_mut();
            s.stop_free_score_transport(false);
            s.free_session.free_score = old_editor;
            s.screen = old_screen;
            s.free_session.free_play = old_free;
            s.show_staff = old_staff;
        }
        println!("Score mixer, automation and live solo/all tracks: PASS");
        let saved = state.borrow().free_session.free_score.score().clone();
        for (command, name, ext) in [
            (ScoreCommand::Midi, "My MIDI", "mid"),
            (ScoreCommand::MusicXml, "My MusicXML", "musicxml"),
        ] {
            show(Action::FreeScoreCommand(command));
            set_destination(name);
            button(&window, "Enregistrer").emit_clicked();
            pump();
            assert!(!modal::is_open(&window));
            let path = score_dir.join(format!("{name}.{ext}"));
            let bytes = std::fs::read(&path).unwrap();
            assert!(!bytes.is_empty());
            show(Action::FreeScoreCommand(command));
            set_destination(name);
            button(&window, "Enregistrer").emit_clicked();
            pump();
            assert!(modal::is_open(&window));
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            cancel();
        }
        show(Action::FreeScoreCommand(ScoreCommand::Clear));
        cancel();
        assert_eq!(state.borrow().free_session.free_score.score(), &saved);
        show(Action::FreeScoreCommand(ScoreCommand::Clear));
        button(&window, "Confirmer").emit_clicked();
        pump();
        assert!(state.borrow().free_session.free_score.score().is_empty());
        show(Action::FreeScoreCommand(ScoreCommand::Discard));
        cancel();
        assert!(state.borrow().free_session.free_score.score().is_empty());
        show(Action::FreeScoreCommand(ScoreCommand::Discard));
        button(&window, "Confirmer").emit_clicked();
        pump();
        assert_eq!(state.borrow().free_session.free_score.score(), &saved);
        // Keep a dirty document for the following discard/import path.
        state.borrow_mut().free_session.free_score.clear();
        choose_dirty(&midi);
        button(&window, "Continuer sans enregistrer").emit_clicked();
        pump();
        assert_eq!(state.borrow().free_session.free_score.score(), &before);
        assert!(!modal::is_open(&window));

        // The retro selector uses the same modal host, and Escape clears the
        // tracked identity. Supersession dismisses without a cancellation.
        let retro = std::env::temp_dir().join("fixture.nsf");
        let info = retro_midi::Info {
            tracks: 3,
            default_track: 2,
            title: "Test music".into(),
            track_titles: vec!["First".into(), "Second".into(), "Third".into()],
        };
        retro_input::show_choice(
            &state,
            &window,
            retro.clone(),
            info.clone(),
            retro_input::Intent::Open,
            retro_input::Options::default(),
        );
        verify(&window, &drawing);
        assert!(state.borrow().library_data.retro_dialog.is_some());
        assert_eq!(
            super::super::handle_key_press(
                &state,
                &drawing,
                &window,
                gtk::gdk::Key::Escape,
                gtk::gdk::ModifierType::empty(),
                None
            ),
            glib::Propagation::Stop
        );
        assert!(!modal::is_open(&window));
        assert!(state.borrow().library_data.retro_dialog.is_none());
        retro_input::show_choice(
            &state,
            &window,
            retro,
            info,
            retro_input::Intent::Open,
            retro_input::Options::default(),
        );
        verify(&window, &drawing);
        state.borrow_mut().load(&midi);
        assert!(!modal::is_open(&window));
        assert!(state.borrow().library_data.retro_dialog.is_none());

        {
            let mut s = state.borrow_mut();
            s.screen = Screen::Play;
            s.free_session.free_play = true;
            s.show_staff = true;
            s.free_session.free_score = crate::free_score::Editor::default();
            s.score_refusal("Durée au-delà de la mesure : choisissez une durée plus courte ou la mesure suivante",Some((90,0,72,35)));
        }
        let guide = state
            .borrow_mut()
            .free_session
            .score_guidance
            .take()
            .unwrap();
        crate::free_score_ui::show_score_guidance(&state, &window, guide);
        pump();
        verify(&window, &drawing);
        button(&window, "Choisir une durée plus courte").emit_clicked();
        pump();
        assert!(!modal::is_open(&window));
        assert_eq!(state.borrow().free_session.free_score.duration, 6);
        assert_eq!(state.borrow().free_session.free_score.cursor, 90);
        assert_eq!(state.borrow().free_session.free_score.note_count(), 0);

        // Palette and small-window bounds are exercised with real allocation.
        state.borrow_mut().screen = Screen::Settings;
        for name in crate::theme_choice::NAMES {
            modal::set_palette(&window, name);
            let d = modal::Modal::new(&window, "Palette", 720, 600);
            d.set_child(&gtk::Button::with_label("Test"));
            d.present();
            verify(&window, &drawing);
            cancel();
        }
        window.close();
        println!(
            "All configuration modals: one window, capture, focus, cancellation, nested picker and commits PASS"
        );
    }

    #[test]
    #[ignore = "requires a private GTK display and isolated application data"]
    fn the_compose_dialog_writes_a_piece_into_the_library() {
        assert_eq!(std::env::var("SYNTHESIS_UI_TEST").as_deref(), Ok("1"));
        gtk::init().unwrap();
        let app = gtk::Application::builder()
            .application_id("org.synthesis.ComposeDialogTest")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let window = gtk::ApplicationWindow::builder()
            .application(&app)
            .default_width(960)
            .default_height(540)
            .build();
        let drawing = gtk::DrawingArea::new();
        modal::install(&window, &drawing);
        window.present();
        pump();
        let state = Rc::new(RefCell::new(crate::State::new_with_scan(false)));
        crate::compose_ui::show_dialog(&state, &drawing, &window);
        pump();
        assert!(modal::is_open(&window));
        let root: gtk::Widget = window.clone().upcast();
        let seed = find(&root, &|w| w.downcast_ref::<gtk::Entry>().is_some())
            .and_downcast::<gtk::Entry>()
            .unwrap();
        seed.set_text("2026");
        let button = |label: &str| {
            find(&root, &|w| {
                w.downcast_ref::<gtk::Button>()
                    .is_some_and(|b| b.label().as_deref() == Some(label))
            })
            .and_downcast::<gtk::Button>()
            .unwrap_or_else(|| panic!("no {label} button"))
        };
        let write = button("Composer");
        write.emit_clicked();
        assert!(!write.is_sensitive(), "the button waits for the piece");
        let dir = crate::imported::library_dir();
        let until = Instant::now() + Duration::from_secs(120);
        let found = loop {
            pump();
            let files: Vec<_> = std::fs::read_dir(&dir)
                .map(|d| d.flatten().map(|e| e.path()).collect())
                .unwrap_or_default();
            if let Some(file) = files
                .into_iter()
                .find(|f| f.extension().is_some_and(|e| e == "mid"))
            {
                break file;
            }
            assert!(Instant::now() < until, "no piece after two minutes");
        };
        pump();
        assert!(write.is_sensitive(), "the button is free again");
        let name = found.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name, "Composition-Chiptune-000007ea.mid");
        let bytes = std::fs::read(&found).unwrap();
        let song = crate::midi::parse(&bytes, &name).unwrap();
        assert!(song.notes.len() > 8 && song.duration > 1.0);
        // the same seed and settings give the same file
        let (_, again) = composer::generate(
            &composer::settings::Settings {
                style: 0,
                ..composer::settings::Settings::default()
            },
            2026,
        );
        assert_eq!(bytes, again);
        assert!(state.borrow().message.contains("Composition ajoutée"));
    }
}
