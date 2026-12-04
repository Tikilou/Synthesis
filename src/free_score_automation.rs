// SPDX-License-Identifier: AGPL-3.0-only
//! Exact, channel-scoped MIDI automation and simple mix editing.
use crate::{
    free_score::{Score, TrackId},
    midi::{self, Command, ScoreChannelEvent, ScoreCommandEdit, ScoreMetaEdits},
};
use std::collections::BTreeSet;

pub(crate) struct Automation {
    bytes: Vec<u8>,
    pub events: Vec<ScoreChannelEvent>,
    pub clock: midi::TempoTimeline,
    pub shared: bool,
    pub duration: f64,
    pub id: TrackId,
}
impl Automation {
    pub fn load(score: &Score, id: TrackId) -> Result<Self, String> {
        let bytes = score
            .source
            .as_ref()
            .ok_or("Document MIDI illisible")?
            .midi
            .clone();
        let song = midi::parse(&bytes, "score.mid").map_err(|e| e.to_string())?;
        let mut timing = midi::score_timing_with_native(&bytes, &song)
            .map_err(|e| e.to_string())?
            .0
            .ok_or("Division temporelle SMPTE non prise en charge")?;
        // A staff tempo change scales the original tempo map. Use the same
        // working clock for automation editing, while preserving native ticks.
        let original_bpm = timing.tempos.first().map_or(120, |t| {
            ((60_000_000. / f64::from(t.microseconds_per_quarter.max(1))).round() as u32)
                .clamp(20, 400)
        });
        if original_bpm != score.bpm {
            for point in &mut timing.tempos {
                point.microseconds_per_quarter = ((u64::from(point.microseconds_per_quarter)
                    * u64::from(original_bpm)
                    / u64::from(score.bpm))
                .clamp(1, 0xff_ffff)) as u32;
            }
        }
        let events = midi::score_channel_events(&bytes)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|e| crate::instrument_program::channel_of(&e.command) == Some(id.1))
            .collect();
        Ok(Self {
            bytes,
            events,
            clock: midi::TempoTimeline::new(&timing),
            shared: score
                .tracks
                .keys()
                .any(|&other| other != id && other.1 == id.1),
            duration: song.duration,
            id,
        })
    }
    pub fn isolate(&self) -> Result<(u8, Vec<u8>), String> {
        if !self.shared || self.id.1 == 9 {
            return Err("Canal MIDI non disponible".into());
        }
        let song = midi::parse(&self.bytes, "score.mid").map_err(|e| e.to_string())?;
        let used = song
            .notes
            .iter()
            .map(|n| n.channel)
            .chain(
                song.commands
                    .iter()
                    .filter_map(|e| crate::instrument_program::channel_of(&e.command)),
            )
            .collect::<BTreeSet<_>>();
        let new = (0..16u8)
            .find(|c| *c != 9 && !used.contains(c))
            .ok_or("Aucun canal MIDI libre pour isoler cette piste")?;
        let bytes = midi::edit_score_notes(
            &self.bytes,
            &BTreeSet::new(),
            &[],
            None,
            Some(&ScoreMetaEdits {
                route: Some((self.id.0, self.id.1, new)),
                ..Default::default()
            }),
        )
        .map_err(|e| e.to_string())?;
        Ok((new, bytes))
    }
    fn patch(&self, commands: Vec<ScoreCommandEdit>) -> Result<Vec<u8>, String> {
        if commands.is_empty() {
            return Ok(self.bytes.clone());
        }
        midi::edit_score_notes(
            &self.bytes,
            &BTreeSet::new(),
            &[],
            None,
            Some(&ScoreMetaEdits {
                commands,
                ..Default::default()
            }),
        )
        .map_err(|e| e.to_string())
    }
    pub fn edit(&self, old: Option<usize>, new: Option<(u64, Command)>) -> Result<Vec<u8>, String> {
        let previous = old
            .map(|i| self.events.get(i).ok_or("Événement MIDI inconnu"))
            .transpose()?;
        if new
            .as_ref()
            .is_some_and(|(_, c)| crate::instrument_program::channel_of(c) != Some(self.id.1))
        {
            return Err("Valeur MIDI hors plage".into());
        }
        if let (Some(p), Some((tick, command))) = (previous, &new)
            && p.tick == *tick
            && p.command == *command
        {
            return Ok(self.bytes.clone());
        }
        self.patch(vec![ScoreCommandEdit {
            old: previous.map(|p| p.order),
            new: new.map(|(tick, c)| (previous.map_or(self.id.0, |p| p.track), tick, c)),
        }])
    }
    pub fn initial(&self) -> (u8, u8, u8) {
        let (mut volume, mut pan, mut program) = (100, 64, 0);
        for e in self.events.iter().take_while(|e| e.tick == 0) {
            match e.command {
                Command::Controller {
                    controller: 7,
                    value,
                    ..
                } => volume = value,
                Command::Controller {
                    controller: 10,
                    value,
                    ..
                } => pan = value,
                Command::Program { program: p, .. } => program = p,
                _ => {}
            }
        }
        (volume, pan, program)
    }
    /// Replace only explicitly enabled parameters. All other automation
    /// survives, including expression, pitch bend, sustain and SysEx.
    pub fn mix(
        &self,
        volume: Option<u8>,
        pan: Option<u8>,
        program: Option<u8>,
    ) -> Result<Vec<u8>, String> {
        let ch = self.id.1;
        if program.is_some() && ch == 9 {
            return Err("Valeur MIDI hors plage".into());
        }
        let mut changes = self
            .events
            .iter()
            .filter(|e| match e.command {
                Command::Controller { controller: 7, .. } => volume.is_some(),
                Command::Controller { controller: 10, .. } => pan.is_some(),
                Command::Controller {
                    controller: 0 | 32, ..
                }
                | Command::Program { .. } => program.is_some(),
                _ => false,
            })
            .map(|e| ScoreCommandEdit {
                old: Some(e.order),
                new: None,
            })
            .collect::<Vec<_>>();
        let mut add = |c| {
            changes.push(ScoreCommandEdit {
                old: None,
                new: Some((self.id.0, 0, c)),
            })
        };
        if let Some(value) = volume {
            add(Command::Controller {
                channel: ch,
                controller: 7,
                value,
            });
        }
        if let Some(value) = pan {
            add(Command::Controller {
                channel: ch,
                controller: 10,
                value,
            });
        }
        if let Some(program) = program {
            for controller in [0, 32] {
                add(Command::Controller {
                    channel: ch,
                    controller,
                    value: 0,
                });
            }
            add(Command::Program {
                channel: ch,
                program,
            });
        }
        self.patch(changes)
    }
}
const TYPES: [&str; 5] = [
    "Contrôleur MIDI",
    "Instrument GM",
    "Variation de hauteur",
    "Pression polyphonique",
    "Pression du canal",
];
fn fields(c: &Command) -> (u32, i32, i32) {
    match *c {
        Command::Controller {
            controller, value, ..
        } => (0, i32::from(controller), i32::from(value)),
        Command::Program { program, .. } => (1, 0, i32::from(program)),
        Command::PitchBend { value, .. } => (2, 0, i32::from(value)),
        Command::KeyPressure { key, value, .. } => (3, i32::from(key), i32::from(value)),
        Command::ChannelPressure { value, .. } => (4, 0, i32::from(value)),
        Command::SystemExclusive { .. } => unreachable!("channel events only"),
    }
}
fn command(ch: u8, kind: u32, key: i32, value: i32) -> Command {
    match kind {
        1 => Command::Program {
            channel: ch,
            program: value as u8,
        },
        2 => Command::PitchBend {
            channel: ch,
            value: value as i16,
        },
        3 => Command::KeyPressure {
            channel: ch,
            key: key as u8,
            value: value as u8,
        },
        4 => Command::ChannelPressure {
            channel: ch,
            value: value as u8,
        },
        _ => Command::Controller {
            channel: ch,
            controller: key as u8,
            value: value as u8,
        },
    }
}
use crate::{State, i18n::Catalog, modal::Modal};
use gtk4::{self as gtk, prelude::*};
use std::{cell::RefCell, rc::Rc};
type Shared = Rc<RefCell<State>>;
fn heading(id: TrackId, title: &str, catalog: &Catalog) -> String {
    format!("{title} · {} {}", catalog.text("Canal"), id.1 + 1)
}
fn description(content: &gtk::Box, text: &str) {
    let label = gtk::Label::new(Some(text));
    label.set_wrap(true);
    label.set_xalign(0.);
    content.append(&label);
}
fn feedback(content: &gtk::Box) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_wrap(true);
    label.set_xalign(0.);
    content.append(&label);
    label
}
fn finish_button(content: &gtk::Box, m: &Modal, catalog: &Catalog) {
    let close = gtk::Button::with_label(catalog.text("Fermer"));
    close.connect_clicked({
        let m = m.clone();
        move |_| m.close()
    });
    content.append(&close);
}
fn snapshot(state: &Shared, id: TrackId) -> Option<(Catalog, Score, Rc<Automation>)> {
    let s = state.borrow();
    let catalog = Catalog::load(s.visual_layout.theme.catalog.locale);
    let score = s.free_session.free_score.score().clone();
    let automation = Automation::load(&score, id);
    drop(s);
    match automation {
        Ok(a) => Some((catalog, score, Rc::new(a))),
        Err(e) => {
            state.borrow_mut().score_refusal(&e, None);
            None
        }
    }
}
fn commit(state: &Shared, snapshot: &Score, bytes: Vec<u8>) -> Result<(), String> {
    let mut s = state.borrow_mut();
    if !s.free_session.free_score.score().normalized_eq(snapshot) {
        return Err("La partition a changé. Rouvrez le fichier.".into());
    }
    s.free_session.free_score.apply_channel_midi(&bytes)?;
    s.refresh_score_mix();
    Ok(())
}
pub(crate) fn show_mix(
    state: &Shared,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
    id: TrackId,
) {
    let Some((catalog, score, a)) = snapshot(state, id) else {
        return;
    };
    let modal = Modal::new(
        window,
        &heading(id, catalog.text("Mixage"), &catalog),
        620,
        420,
    );
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    description(&content,catalog.text("Cochez les réglages à remplacer pour tout le morceau. Les autres automatismes restent intacts."));
    if a.shared {
        description(
            &content,
            catalog.text("Ce canal est partagé : ces réglages affectent toutes ses pistes."),
        );
    }
    let (volume, pan, program) = a.initial();
    let volume_input = gtk::SpinButton::with_range(0., 127., 1.);
    volume_input.set_value(volume.into());
    volume_input.set_widget_name("synthesis-mix-volume");
    let pan_input = gtk::SpinButton::with_range(0., 127., 1.);
    pan_input.set_value(pan.into());
    pan_input.set_widget_name("synthesis-mix-pan");
    let names = crate::instrument_program::PROGRAM_LABELS
        .iter()
        .map(|s| catalog.text(s))
        .collect::<Vec<_>>();
    let instrument = gtk::DropDown::from_strings(&names);
    instrument.set_selected(program.into());
    instrument.set_widget_name("synthesis-mix-program");
    let volume_enable = gtk::CheckButton::with_label(catalog.text("Volume MIDI"));
    volume_enable.set_widget_name("synthesis-mix-enable-volume");
    let pan_enable = gtk::CheckButton::with_label(catalog.text("Panoramique"));
    pan_enable.set_widget_name("synthesis-mix-enable-pan");
    let program_enable = gtk::CheckButton::with_label(catalog.text("Instrument GM"));
    program_enable.set_sensitive(id.1 != 9);
    for (check, input) in [
        (&volume_enable, volume_input.clone().upcast::<gtk::Widget>()),
        (&pan_enable, pan_input.clone().upcast()),
        (&program_enable, instrument.clone().upcast()),
    ] {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.append(check);
        input.set_hexpand(true);
        input.set_sensitive(false);
        row.append(&input);
        check.connect_toggled(move |b| input.set_sensitive(b.is_active()));
        content.append(&row);
    }
    description(
        &content,
        catalog.text("Panoramique : 0 à gauche, 64 au centre, 127 à droite."),
    );
    let error = feedback(&content);
    if a.shared && id.1 != 9 {
        let isolate =
            gtk::Button::with_label(catalog.text("Isoler cette piste sur un canal libre"));
        isolate.connect_clicked({
            let state = Rc::downgrade(state);
            let drawing = drawing.downgrade();
            let window = window.downgrade();
            let m = modal.clone();
            let a = a.clone();
            let score = score.clone();
            let error = error.clone();
            let catalog = Catalog::load(catalog.locale);
            move |_| {
                let Some(s) = state.upgrade() else {
                    return;
                };
                let result = a.isolate().and_then(|(new, bytes)| {
                    let mut s = s.borrow_mut();
                    if !s.free_session.free_score.score().normalized_eq(&score) {
                        return Err("La partition a changé. Rouvrez le fichier.".into());
                    }
                    s.free_session
                        .free_score
                        .apply_isolated_channel(id, new, &bytes)?;
                    s.refresh_score_mix();
                    Ok(new)
                });
                match result {
                    Ok(new) => {
                        m.dismiss();
                        if let (Some(d), Some(w)) = (drawing.upgrade(), window.upgrade()) {
                            d.queue_draw();
                            show_mix(&s, &d, &w, (id.0, new));
                        }
                    }
                    Err(e) => error.set_text(&catalog.score_message(&e)),
                }
            }
        });
        content.append(&isolate);
    }
    let apply = gtk::Button::with_label(catalog.text("Appliquer"));
    apply.connect_clicked({
        let state = Rc::downgrade(state);
        let drawing = drawing.downgrade();
        let m = modal.clone();
        let catalog = Catalog::load(catalog.locale);
        move |_| {
            let Some(s) = state.upgrade() else {
                return;
            };
            volume_input.update();
            pan_input.update();
            let result = a
                .mix(
                    volume_enable
                        .is_active()
                        .then(|| volume_input.value_as_int() as u8),
                    pan_enable
                        .is_active()
                        .then(|| pan_input.value_as_int() as u8),
                    program_enable
                        .is_active()
                        .then(|| instrument.selected() as u8),
                )
                .and_then(|b| commit(&s, &score, b));
            match result {
                Ok(()) => {
                    m.dismiss();
                    if let Some(d) = drawing.upgrade() {
                        d.queue_draw();
                    }
                }
                Err(e) => error.set_text(&catalog.score_message(&e)),
            }
        }
    });
    content.append(&apply);
    finish_button(&content, &modal, &catalog);
    modal.set_child(&content);
    modal.present();
}
pub(crate) fn show_events(
    state: &Shared,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
    id: TrackId,
    page: usize,
) {
    let Some((catalog, score, a)) = snapshot(state, id) else {
        return;
    };
    let modal = Modal::new(
        window,
        &heading(id, catalog.text("Automatisation MIDI"), &catalog),
        700,
        480,
    );
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    description(&content,catalog.text("Modifiez, ajoutez ou supprimez les événements MIDI. Les notes et les autres événements sont conservés."));
    if a.shared {
        description(
            &content,
            catalog.text("Ce canal est partagé : ces réglages affectent toutes ses pistes."),
        );
    }
    let pages = a.events.len().div_ceil(32).max(1);
    let page = page.min(pages - 1);
    let offset = page * 32;
    let pager = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    for (label, target, enabled) in [
        ("Précédent", page.saturating_sub(1), page > 0),
        ("Suivant", (page + 1).min(pages - 1), page + 1 < pages),
    ] {
        let b = gtk::Button::with_label(catalog.text(label));
        b.set_sensitive(enabled);
        b.connect_clicked({
            let m = modal.clone();
            let state = Rc::downgrade(state);
            let d = drawing.downgrade();
            let w = window.downgrade();
            move |_| {
                m.dismiss();
                if let (Some(s), Some(d), Some(w)) = (state.upgrade(), d.upgrade(), w.upgrade()) {
                    show_events(&s, &d, &w, id, target);
                }
            }
        });
        pager.append(&b);
    }
    pager.append(&gtk::Label::new(Some(&format!(
        "{}/{} · {}",
        page + 1,
        pages,
        a.events.len()
    ))));
    content.append(&pager);
    let names = a
        .events
        .iter()
        .skip(offset)
        .take(32)
        .map(|e| {
            let (kind, key, value) = fields(&e.command);
            format!(
                "{:.3} s · {} {} · {} {} : {}",
                a.clock.seconds_at_tick(e.tick as f64),
                catalog.text("Piste"),
                u32::from(e.track) + 1,
                catalog.text(TYPES[kind as usize]),
                key,
                value
            )
        })
        .collect::<Vec<_>>();
    let chooser =
        gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
    chooser.set_widget_name("synthesis-automation-event");
    content.append(&chooser);
    let grid = gtk::Grid::builder()
        .row_spacing(8)
        .column_spacing(12)
        .build();
    let start = gtk::SpinButton::with_range(0., a.duration.max(3600.) + 3600., 0.001);
    start.set_digits(6);
    start.set_widget_name("synthesis-automation-time");
    let kind = gtk::DropDown::from_strings(&TYPES.map(|s| catalog.text(s)));
    kind.set_widget_name("synthesis-automation-kind");
    let key = gtk::SpinButton::with_range(0., 127., 1.);
    key.set_widget_name("synthesis-automation-key");
    let value = gtk::SpinButton::with_range(0., 127., 1.);
    value.set_widget_name("synthesis-automation-value");
    for (i, (caption, input)) in [
        ("Début (secondes)", start.clone().upcast::<gtk::Widget>()),
        ("Type d’événement", kind.clone().upcast()),
        ("Numéro de contrôleur / note", key.clone().upcast()),
        ("Valeur MIDI", value.clone().upcast()),
    ]
    .into_iter()
    .enumerate()
    {
        let l = gtk::Label::new(Some(catalog.text(caption)));
        l.set_xalign(0.);
        grid.attach(&l, 0, i as i32, 1, 1);
        input.set_hexpand(true);
        grid.attach(&input, 1, i as i32, 1, 1);
    }
    kind.connect_selected_notify({
        let key = key.clone();
        let value = value.clone();
        move |d| {
            let k = d.selected();
            key.set_sensitive(matches!(k, 0 | 3));
            if k == 2 {
                value.set_range(-8192., 8191.);
            } else {
                value.set_range(0., 127.);
            }
        }
    });
    let update = {
        let a = a.clone();
        let kind = kind.clone();
        let start = start.clone();
        let key = key.clone();
        let value = value.clone();
        move |index: u32| {
            if let Some(e) = a.events.get(offset.saturating_add(index as usize)) {
                let (k, n, v) = fields(&e.command);
                kind.set_selected(k);
                key.set_value(n.into());
                value.set_value(v.into());
                start.set_value(a.clock.seconds_at_tick(e.tick as f64));
            } else {
                kind.set_selected(0);
                key.set_value(7.);
                value.set_value(100.);
                start.set_value(0.);
            }
        }
    };
    update(chooser.selected());
    chooser.connect_selected_notify(move |c| update(c.selected()));
    content.append(&grid);
    let error = feedback(&content);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    for (caption, action) in [
        ("Appliquer", 0),
        ("Ajouter un événement", 1),
        ("Supprimer", 2),
    ] {
        let button = gtk::Button::with_label(catalog.text(caption));
        button.set_sensitive(action == 1 || !a.events.is_empty());
        button.connect_clicked({
            let m = modal.clone();
            let state = Rc::downgrade(state);
            let d = drawing.downgrade();
            let w = window.downgrade();
            let a = a.clone();
            let score = score.clone();
            let start = start.clone();
            let kind = kind.clone();
            let key = key.clone();
            let value = value.clone();
            let chooser = chooser.clone();
            let error = error.clone();
            let catalog = Catalog::load(catalog.locale);
            move |_| {
                let Some(s) = state.upgrade() else {
                    return;
                };
                for field in [&start, &key, &value] {
                    field.update();
                }
                let old = (action != 1).then(|| offset.saturating_add(chooser.selected() as usize));
                let new = (action != 2).then(|| {
                    let time = start.value();
                    let tick = old
                        .and_then(|i| a.events.get(i))
                        .filter(|e| {
                            (a.clock.seconds_at_tick(e.tick as f64) - time).abs() < 0.00000051
                        })
                        .map_or_else(
                            || a.clock.tick_at_seconds(time).round().max(0.) as u64,
                            |e| e.tick,
                        );
                    (
                        tick,
                        command(
                            id.1,
                            kind.selected(),
                            key.value_as_int(),
                            value.value_as_int(),
                        ),
                    )
                });
                match a.edit(old, new).and_then(|b| commit(&s, &score, b)) {
                    Ok(()) => {
                        m.dismiss();
                        if let (Some(d), Some(w)) = (d.upgrade(), w.upgrade()) {
                            d.queue_draw();
                            show_events(&s, &d, &w, id, page);
                        }
                    }
                    Err(e) => error.set_text(&catalog.score_message(&e)),
                }
            }
        });
        buttons.append(&button);
    }
    content.append(&buttons);
    finish_button(&content, &modal, &catalog);
    modal.set_child(&content);
    modal.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::free_score::Editor;
    fn fixture() -> Vec<u8> {
        let a = vec![
            0, 255, 81, 3, 7, 161, 32, 0, 176, 7, 100, 0, 192, 12, 5, 144, 60, 90, 10, 176, 10, 32,
            10, 224, 0, 64, 100, 128, 60, 0, 0, 255, 47, 0,
        ];
        let b = vec![
            0, 144, 67, 81, 120, 128, 67, 0, 0, 145, 72, 82, 120, 129, 72, 0, 0, 177, 7, 90, 0,
            255, 47, 0,
        ];
        let mut smf = b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0".to_vec();
        for t in [a, b] {
            smf.extend(b"MTrk");
            smf.extend((t.len() as u32).to_be_bytes());
            smf.extend(t);
        }
        smf
    }
    fn notes(bytes: &[u8]) -> Vec<(u16, u8, u8, u8, u64, u64)> {
        let mut v = midi::parse(bytes, "fixture.mid")
            .unwrap()
            .notes
            .into_iter()
            .map(|n| {
                (
                    n.track,
                    n.channel,
                    n.pitch,
                    n.velocity,
                    n.start.to_bits(),
                    n.end.to_bits(),
                )
            })
            .collect::<Vec<_>>();
        v.sort_unstable();
        v
    }
    #[test]
    fn exact_channel_edits_preserve_notes_and_unrelated_automation() {
        let bytes = fixture();
        let mut e = Editor::default();
        e.import_bytes(&bytes, "fixture.mid").unwrap();
        let a = Automation::load(e.score(), (0, 0)).unwrap();
        assert!(a.shared);
        assert_eq!(a.initial(), (100, 64, 12));
        let volume = a
            .events
            .iter()
            .position(|v| matches!(v.command, Command::Controller { controller: 7, .. }))
            .unwrap();
        let t = a.events[volume].tick;
        let edited = a
            .edit(
                Some(volume),
                Some((
                    t,
                    Command::Controller {
                        channel: 0,
                        controller: 7,
                        value: 71,
                    },
                )),
            )
            .unwrap();
        assert_eq!(notes(&bytes), notes(&edited));
        e.apply_channel_midi(&edited).unwrap();
        assert_eq!(
            e.score().source.as_ref().unwrap().original.as_deref(),
            Some(bytes.as_slice())
        );
        let a = Automation::load(e.score(), (0, 0)).unwrap();
        assert_eq!(a.initial().0, 71);
        let mixed = a.mix(Some(42), Some(100), Some(45)).unwrap();
        assert_eq!(notes(&bytes), notes(&mixed));
        let commands = midi::score_channel_events(&mixed).unwrap();
        for (c, v) in [(7, 42), (10, 100)] {
            assert_eq!(commands.iter().filter(|e|matches!(e.command,Command::Controller{channel:0,controller,..} if controller==c)).count(),1);
            assert!(commands.iter().any(|e| e.tick == 0
                && e.command
                    == Command::Controller {
                        channel: 0,
                        controller: c,
                        value: v
                    }));
        }
        assert!(commands.iter().any(|e| e.command
            == Command::Controller {
                channel: 1,
                controller: 7,
                value: 90
            }));
        assert!(commands.iter().any(|e| e.command
            == Command::PitchBend {
                channel: 0,
                value: 0
            }));
        e.sel_voice = 0;
        e.select(0);
        e.selected_pitch = 60;
        e.adjust_velocity(1).unwrap();
        let voices = e.score().voices.clone();
        e.apply_channel_midi(&mixed).unwrap();
        assert_eq!(e.score().voices, voices);
        assert!(e.dirty());
        let a = Automation::load(e.score(), (0, 0)).unwrap();
        for c in [
            Command::PitchBend {
                channel: 0,
                value: -8192,
            },
            Command::KeyPressure {
                channel: 0,
                key: 60,
                value: 54,
            },
            Command::ChannelPressure {
                channel: 0,
                value: 31,
            },
        ] {
            let b = a.edit(None, Some((5, c.clone()))).unwrap();
            assert_eq!(notes(&mixed), notes(&b));
            assert!(
                midi::score_channel_events(&b)
                    .unwrap()
                    .iter()
                    .any(|e| e.tick == 5 && e.command == c)
            );
        }
        let removed = a.edit(Some(0), None).unwrap();
        assert_eq!(notes(&mixed), notes(&removed));
        assert_eq!(
            midi::score_channel_events(&removed).unwrap().len() + 1,
            midi::score_channel_events(&mixed).unwrap().len()
        );
        assert_eq!(
            Score::from_document(&e.score().document()).as_ref(),
            Some(e.score())
        );
        e.undo();
        assert_eq!(e.score().source.as_ref().unwrap().midi, edited);
    }
    #[test]
    fn isolate_shared_channel_preserves_notation_reference_and_other_tracks() {
        let bytes = fixture();
        let mut e = Editor::default();
        e.import_bytes(&bytes, "fixture.mid").unwrap();
        let old = e.score().clone();
        let id = (0, 0);
        let a = Automation::load(e.score(), id).unwrap();
        assert!(a.shared);
        let (ch, isolated) = a.isolate().unwrap();
        assert_eq!(ch, 2);
        let mut expected = notes(&bytes);
        for n in &mut expected {
            if (n.0, n.1) == id {
                n.1 = ch;
            }
        }
        expected.sort_unstable();
        assert_eq!(notes(&isolated), expected);
        let source = midi::score_channel_events(&bytes).unwrap();
        let events = midi::score_channel_events(&isolated).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| crate::instrument_program::channel_of(&e.command) != Some(ch))
                .map(|e| (e.track, e.tick, e.command.clone()))
                .collect::<Vec<_>>(),
            source
                .iter()
                .map(|e| (e.track, e.tick, e.command.clone()))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| crate::instrument_program::channel_of(&e.command) == Some(ch))
                .map(|e| (e.track, e.tick, e.command.clone()))
                .collect::<Vec<_>>(),
            source
                .iter()
                .filter(|e| crate::instrument_program::channel_of(&e.command) == Some(0))
                .map(|e| (
                    e.track,
                    e.tick,
                    crate::instrument_program::remap(&e.command, ch)
                ))
                .collect::<Vec<_>>()
        );
        e.apply_isolated_channel(id, ch, &isolated).unwrap();
        assert_eq!(e.score().active_track, Some((0, ch)));
        assert_eq!(e.score().voices, old.voices);
        assert!(e.score().source_unchanged());
        assert_eq!(
            crate::free_score_tracks::edited_midi(e.score()).unwrap(),
            Some(isolated.clone())
        );
        let reopened = Score::from_document(&e.score().document()).unwrap();
        assert_eq!(&reopened, e.score());
        let a = Automation::load(e.score(), (0, ch)).unwrap();
        assert!(!a.shared);
        let mixed = a.mix(Some(45), Some(20), Some(35)).unwrap();
        assert_eq!(notes(&mixed), expected);
        assert_eq!(
            midi::score_channel_events(&mixed)
                .unwrap()
                .into_iter()
                .filter(|e| crate::instrument_program::channel_of(&e.command) != Some(ch))
                .map(|e| (e.track, e.tick, e.command))
                .collect::<Vec<_>>(),
            source
                .into_iter()
                .map(|e| (e.track, e.tick, e.command))
                .collect::<Vec<_>>()
        );
        e.apply_channel_midi(&mixed).unwrap();
        e.solo_track(Some((0, ch)));
        e.cycle_playback_mode();
        let mut original = midi::parse(e.source_playback().unwrap(), "reference.mid").unwrap();
        crate::free_score_tracks::filter_audition(&e, &mut original);
        assert_eq!(original.notes.len(), 1);
        assert_eq!((original.notes[0].track, original.notes[0].channel), id);
        e.undo();
        e.undo();
        e.undo();
        assert_eq!(e.score(), &old);
    }
    #[test]
    #[ignore = "requires local retro fixture"]
    fn real_retro_automation() {
        let path = std::env::var("SYNTHESIS_TEST_RETRO_TIMING_FILE").unwrap();
        let path = std::path::Path::new(&path);
        let bytes = crate::retro_input::convert_bytes(
            path,
            &retro_midi::read_file(path).unwrap(),
            Default::default(),
        )
        .unwrap();
        let mut e = Editor::default();
        e.import_bytes(&bytes, "retro.mid").unwrap();
        let id = *e.score().tracks.keys().find(|id| id.1 != 9).unwrap();
        let a = Automation::load(e.score(), id).unwrap();
        let mixed = a.mix(Some(71), Some(53), Some(45)).unwrap();
        assert_eq!(notes(&bytes), notes(&mixed));
        let unrelated = |b: &[u8]| {
            midi::score_channel_events(b)
                .unwrap()
                .into_iter()
                .filter(|e| crate::instrument_program::channel_of(&e.command) != Some(id.1))
                .map(|e| (e.track, e.tick, e.command))
                .collect::<Vec<_>>()
        };
        assert_eq!(unrelated(&bytes), unrelated(&mixed));
        e.apply_channel_midi(&mixed).unwrap();
        assert_eq!(e.source_playback(), Some(mixed.as_slice()));
        assert_eq!(
            crate::free_score_tracks::edited_midi(e.score()).unwrap(),
            Some(mixed)
        );
        let reopened = Score::from_document(&e.score().document()).unwrap();
        assert_eq!(&reopened, e.score());
        e.cycle_playback_mode();
        assert_eq!(e.source_playback(), Some(bytes.as_slice()));
        e.undo();
        assert_eq!(e.score().source.as_ref().unwrap().midi, bytes);
        println!(
            "{} notes and all other channels unchanged after mix",
            notes(&bytes).len()
        );
    }
    #[test]
    fn automation_catalog_is_complete() {
        let mut locale = crate::i18n::Locale::default();
        for _ in 0..15 {
            let cat = Catalog::load(locale);
            for s in TYPES.into_iter().chain(["Mixage","Automatisation MIDI","Volume MIDI","Panoramique","Type d’événement","Numéro de contrôleur / note","Valeur MIDI","Ajouter un événement","Ce canal est partagé : ces réglages affectent toutes ses pistes.","Cochez les réglages à remplacer pour tout le morceau. Les autres automatismes restent intacts.","Panoramique : 0 à gauche, 64 au centre, 127 à droite.","Modifiez, ajoutez ou supprimez les événements MIDI. Les notes et les autres événements sont conservés."]){assert!(cat.has_literal(s),"{}: {s}",locale.code());}
            locale = locale.next(false);
        }
    }
}
