// SPDX-License-Identifier: AGPL-3.0-only
//! "Composer" dialog of the library: the melody network of the `composer` crate writes a piece in the chosen style, and
//! the MIDI file lands in the library like any imported piece.
use crate::State;
use composer::music::{ALL_STYLE_NAMES, FORMS, Form};
use composer::settings::{BOLDNESS, Settings};
use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FORM_LABELS: [&str; 5] = [
    "Courte (8 mesures)",
    "Moyenne (16 mesures)",
    "Longue (36 mesures)",
    "Très longue (68 mesures)",
    "Épique (100 mesures)",
];
const BOLDNESS_LABELS: [&str; BOLDNESS as usize] =
    ["Très sage", "Sage", "Équilibré", "Audacieux", "Très libre"];
const KEYS: [&str; 12] = [
    "Do", "Do♯", "Ré", "Ré♯", "Mi", "Fa", "Fa♯", "Sol", "Sol♯", "La", "La♯", "Si",
];
/// Longest seed typed by the user.
const SEED_DIGITS: usize = 18;

/// The settings the dialog's controls stand for.
struct Choices {
    style: gtk::DropDown,
    form: gtk::DropDown,
    key: gtk::DropDown,
    boldness: gtk::DropDown,
    second: gtk::DropDown,
    share: gtk::DropDown,
    band: gtk::CheckButton,
}

impl Choices {
    fn settings(&self) -> Settings {
        let second = self.second.selected().checked_sub(1).map(|s| s as u8);
        let style = self.style.selected() as u8;
        Settings {
            style,
            second: second.filter(|s| *s != style),
            share: (self.share.selected() as u8 + 1) * 10,
            boldness: self.boldness.selected() as u8,
            key: self.key.selected().checked_sub(1).map(|k| k as u8),
            form: FORMS[(self.form.selected() as usize).min(FORMS.len() - 1)],
            band: self.band.is_active(),
            ..Settings::default()
        }
    }
}

fn dropdown(items: &[&str], selected: u32) -> gtk::DropDown {
    let d = gtk::DropDown::from_strings(items);
    d.set_selected(selected);
    d
}

fn row(content: &gtk::Box, label: &str, widget: &impl IsA<gtk::Widget>) {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let text = gtk::Label::new(Some(label));
    text.set_xalign(0.);
    text.set_width_chars(16);
    line.append(&text);
    widget.set_hexpand(true);
    line.append(widget);
    content.append(&line);
}

pub(crate) fn random_seed() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    // splitmix64: the nanoseconds alone differ little from one click to the next
    let mut z = now.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Names of the lengths for the MCP tool, in the order of [`FORMS`].
pub(crate) const FORM_NAMES: [&str; 5] = ["short", "medium", "long", "very_long", "epic"];

/// The settings an already validated MCP `compose` call asks for.
pub(crate) fn settings_from_json(args: &serde_json::Value) -> Settings {
    let number = |key: &str| args.get(key).and_then(serde_json::Value::as_u64);
    let default = Settings::default();
    Settings {
        style: number("style").map_or(default.style, |v| v as u8),
        second: number("second").map(|v| v as u8),
        share: number("share").map_or(default.share, |v| v as u8),
        boldness: number("boldness").map_or(default.boldness, |v| v as u8),
        key: number("key").map(|v| v as u8),
        form: args
            .get("length")
            .and_then(serde_json::Value::as_str)
            .and_then(|name| FORM_NAMES.iter().position(|n| *n == name))
            .map_or(default.form, |i| FORMS[i]),
        band: args
            .get("band")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(default.band),
        ..default
    }
}

/// Writes the piece in the library; the file is named after its style and seed, so a seed finds its piece again.
pub(crate) fn save(settings: &Settings, seed: u64) -> std::io::Result<std::path::PathBuf> {
    let (title, midi) = composer::generate(settings, seed);
    let stem: String = title
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    crate::persistence::publish_unique(&crate::imported::library_dir(), &midi, |index| {
        let n = if index == 0 {
            String::new()
        } else {
            format!("-{index:03}")
        };
        format!("Composition-{stem}-{:08x}{n}.mid", seed as u32)
    })
}

pub(crate) fn show_dialog(
    state: &Rc<RefCell<State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
) {
    let dialog = crate::modal::Modal::new_vertical(window, "Composer un morceau", 620);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    for set in [
        gtk::Widget::set_margin_start,
        gtk::Widget::set_margin_end,
        gtk::Widget::set_margin_top,
        gtk::Widget::set_margin_bottom,
    ] {
        set(content.upcast_ref(), 8);
    }
    let second_items: Vec<&str> = std::iter::once("Aucun").chain(ALL_STYLE_NAMES).collect();
    let choices = Rc::new(Choices {
        style: dropdown(&ALL_STYLE_NAMES, 0),
        form: dropdown(&FORM_LABELS, Form::Medium as u32),
        key: dropdown(
            &std::iter::once("Au hasard").chain(KEYS).collect::<Vec<_>>(),
            0,
        ),
        boldness: dropdown(&BOLDNESS_LABELS, Settings::default().boldness.into()),
        second: dropdown(&second_items, 0),
        share: dropdown(
            &[
                "10 %", "20 %", "30 %", "40 %", "50 %", "60 %", "70 %", "80 %", "90 %",
            ],
            2,
        ),
        band: gtk::CheckButton::with_label("Avec accompagnement (basse, accords, batterie)"),
    });
    choices.band.set_active(true);
    choices.share.set_sensitive(false);
    choices.second.connect_selected_notify({
        let choices = Rc::clone(&choices);
        move |_| choices.share.set_sensitive(choices.second.selected() > 0)
    });
    row(&content, "Style", &choices.style);
    row(&content, "Durée", &choices.form);
    row(&content, "Tonalité", &choices.key);
    row(&content, "Audace", &choices.boldness);
    let mix = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    choices.second.set_hexpand(true);
    mix.append(&choices.second);
    mix.append(&choices.share);
    row(&content, "Mélanger avec", &mix);
    choices.band.set_tooltip_text(Some(
        "Un réseau de neurones écrit la mélodie, puis un petit orchestre joue dessous",
    ));
    content.append(&choices.band);
    let seed = gtk::Entry::new();
    seed.set_max_length(SEED_DIGITS as i32);
    seed.set_placeholder_text(Some("Au hasard"));
    row(&content, "Graine", &seed);

    let status = gtk::Label::new(None);
    status.set_wrap(true);
    status.set_max_width_chars(60);
    content.append(&status);
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let close = gtk::Button::with_label("Fermer");
    let write = gtk::Button::with_label("Composer");
    controls.append(&close);
    controls.append(&write);
    content.append(&controls);
    dialog.set_child(&content);
    close.connect_clicked({
        let dialog = dialog.clone();
        move |_| dialog.close()
    });
    write.connect_clicked({
        let state = Rc::clone(state);
        let drawing = drawing.clone();
        let choices = Rc::clone(&choices);
        let seed = seed.clone();
        let status = status.clone();
        move |button| {
            let typed = seed.text();
            let seed_value = if typed.trim().is_empty() {
                random_seed()
            } else if let Ok(v) = typed.trim().parse::<u64>() {
                v
            } else {
                status.set_text("La graine doit être un nombre entier positif.");
                return;
            };
            let settings = choices.settings();
            button.set_sensitive(false);
            status.set_text("Composition en cours…");
            // the network works off the interface thread: it writes several candidates
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = sender.send(save(&settings, seed_value));
            });
            let (button, status, state, drawing) = (
                button.clone(),
                status.clone(),
                Rc::clone(&state),
                drawing.clone(),
            );
            glib::timeout_add_local(Duration::from_millis(100), move || {
                match receiver.try_recv() {
                    Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                    Ok(Ok(path)) => {
                        let name = path
                            .file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                        status.set_text(&format!(
                            "Ajouté à la bibliothèque : {name} (graine {seed_value})"
                        ));
                        state.borrow_mut().message = format!("Composition ajoutée : {name}");
                        state.borrow_mut().schedule_library_scan();
                    }
                    Ok(Err(error)) => status.set_text(&format!("Composition impossible : {error}")),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        status.set_text("La composition a échoué.");
                    }
                }
                button.set_sensitive(true);
                drawing.queue_draw();
                glib::ControlFlow::Break
            });
        }
    });
    dialog.present();
    choices.style.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_and_length_gives_a_file_the_application_reads() {
        // every style at the default length, and every length for one style: the pieces are long to write unoptimised
        let cases = (0..ALL_STYLE_NAMES.len() as u8)
            .map(|style| (style, Form::Medium))
            .chain(FORMS.map(|form| (7, form)));
        for (style, form) in cases {
            let settings = Settings {
                style,
                form,
                ..Settings::default()
            };
            let (title, midi) = composer::generate(&settings, 1000 + u64::from(style));
            let song = crate::midi::parse(&midi, &title)
                .unwrap_or_else(|e| panic!("style {style}, {form:?}: {e}"));
            assert!(song.notes.len() > 8, "style {style}, {form:?}");
            assert!(song.duration.is_finite() && song.duration > 1.0);
            // only the classical pieces (style 2) are played without drums
            let drums = song.notes.iter().any(|n| n.channel == 9);
            assert!(drums || style == 2, "no drums: style {style}, {form:?}");
        }
    }

    #[test]
    fn the_choices_of_the_dialog_stay_inside_what_the_composer_accepts() {
        assert_eq!(FORM_LABELS.len(), FORMS.len());
        assert_eq!(BOLDNESS_LABELS.len(), BOLDNESS as usize);
        assert_eq!(KEYS.len(), 12);
    }
}
