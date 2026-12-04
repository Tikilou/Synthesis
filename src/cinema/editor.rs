// SPDX-License-Identifier: AGPL-3.0-only
//! Live material/effect editor with reusable artistic profiles. Only Apply
//! persists the active session; saving a named slot is a separate action.
use super::{
    preferences::{Background, EFFECT_CONTROLS, Effects, Preferences, Preset},
    studio::{Bank, SLOTS, Style},
};
use gtk4::{self as gtk, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone)]
struct Controls {
    style: gtk::DropDown,
    background: gtk::DropDown,
    particles: gtk::CheckButton,
    scales: Vec<gtk::Scale>,
}
impl Controls {
    fn read(&self, old: Preferences) -> Preferences {
        let mut next = old;
        next.preset = Preset::decode(self.style.selected()).unwrap_or(old.preset);
        next.background = Background::decode(self.background.selected()).unwrap_or(old.background);
        next.particles = self.particles.is_active();
        next.intensity = (self.scales[0].value() / 25.).round().clamp(1., 6.) as u32 * 25;
        next.effects = Effects(std::array::from_fn(|i| {
            self.scales[i + 1].value().round() as u32
        }));
        next
    }
    fn set(&self, style: Style) {
        self.style.set_selected(style.preset.index());
        self.background.set_selected(style.background.index());
        self.particles.set_active(style.particles);
        self.scales[0].set_value(f64::from(style.intensity));
        for (scale, value) in self.scales[1..].iter().zip(style.effects.0) {
            scale.set_value(f64::from(value));
        }
    }
    fn preview_handler(
        &self,
        old: Preferences,
        state: Rc<RefCell<crate::State>>,
        drawing: gtk::DrawingArea,
    ) -> Rc<dyn Fn()> {
        // Weak widget references prevent signal handler reference cycles.
        let style = self.style.downgrade();
        let background = self.background.downgrade();
        let particles = self.particles.downgrade();
        let scales: Vec<_> = self.scales.iter().map(|s| s.downgrade()).collect();
        Rc::new(move || {
            let (Some(style), Some(background), Some(particles), Some(scales)) = (
                style.upgrade(),
                background.upgrade(),
                particles.upgrade(),
                scales
                    .iter()
                    .map(|w| w.upgrade())
                    .collect::<Option<Vec<_>>>(),
            ) else {
                return;
            };
            let controls = Controls {
                style,
                background,
                particles,
                scales,
            };
            state.borrow_mut().cinema_preferences = controls.read(old);
            drawing.queue_draw();
        })
    }
}
fn refresh_slots(combo: &gtk::DropDown, bank: &Bank, index: u32) {
    let names: Vec<_> = bank
        .slots
        .iter()
        .enumerate()
        .map(|(i, slot)| format!("{} - {}", i + 1, slot.map_or("Vide", |s| s.preset.label())))
        .collect();
    let refs: Vec<_> = names.iter().map(String::as_str).collect();
    combo.set_model(Some(&gtk::StringList::new(&refs)));
    combo.set_selected(index.min(SLOTS as u32 - 1));
}

pub fn show_dialog(
    state: &Rc<RefCell<crate::State>>,
    drawing: &gtk::DrawingArea,
    parent: &gtk::ApplicationWindow,
) {
    let dialog = crate::modal::Modal::new(parent, "Studio Vulkan - matériaux et effets", 720, 600);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
    root.set_margin_start(18);
    root.set_margin_end(18);
    root.set_margin_top(14);
    root.set_margin_bottom(14);
    dialog.set_child(&root);
    let old = state.borrow().cinema_preferences;
    let intro = gtk::Label::new(Some(
        "Aperçu en direct. Appliquer conserve les réglages actifs ; Annuler les restaure.",
    ));
    intro.set_wrap(true);
    intro.set_xalign(0.);
    root.append(&intro);
    let selection = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let style =
        gtk::DropDown::from_strings(&Preset::ALL.iter().map(|p| p.label()).collect::<Vec<_>>());
    style.set_widget_name("osyn-studio-style");
    let background = gtk::DropDown::from_strings(
        &Background::ALL
            .iter()
            .map(|b| b.label())
            .collect::<Vec<_>>(),
    );
    background.set_widget_name("osyn-studio-background");
    let particles = gtk::CheckButton::with_label("Particules");
    selection.append(&gtk::Label::new(Some("Style")));
    selection.append(&style);
    selection.append(&gtk::Label::new(Some("Fond")));
    selection.append(&background);
    selection.append(&particles);
    root.append(&selection);

    let bank = Rc::new(RefCell::new(Bank::load()));
    let slots = gtk::DropDown::from_strings(&[]);
    slots.set_widget_name("osyn-studio-slots");
    refresh_slots(&slots, &bank.borrow(), 0);
    let bank_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let load = gtk::Button::with_label("Charger");
    let store = gtk::Button::with_label("Enregistrer le style");
    let erase = gtk::Button::with_label("Effacer");
    bank_row.append(&gtk::Label::new(Some("Styles personnels")));
    bank_row.append(&slots);
    bank_row.append(&load);
    bank_row.append(&store);
    bank_row.append(&erase);
    root.append(&bank_row);

    let notebook = gtk::Notebook::new();
    notebook.set_vexpand(true);
    root.append(&notebook);
    let pages: [gtk::Box; 3] =
        std::array::from_fn(|_| gtk::Box::new(gtk::Orientation::Vertical, 8));
    for (page, title) in pages.iter().zip(["Optique", "Matériaux", "Simulation"]) {
        page.set_margin_start(12);
        page.set_margin_end(12);
        page.set_margin_top(12);
        page.set_margin_bottom(12);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(page)
            .build();
        notebook.append_page(&scroll, Some(&gtk::Label::new(Some(title))));
    }
    let mut scales = Vec::new();
    let settings = std::iter::once(("Intensité lumineuse (%)", 25, 150, 25, old.intensity)).chain(
        EFFECT_CONTROLS
            .into_iter()
            .zip(old.effects.0)
            .map(|((label, min, max, step), value)| (label, min, max, step, value)),
    );
    for (i, (label, min, max, step, value)) in settings.enumerate() {
        let page = &pages[match i {
            0..=3 => 0,
            6..=10 => 1,
            _ => 2,
        }];
        let text = gtk::Label::new(Some(label));
        text.set_xalign(0.);
        page.append(&text);
        let scale = gtk::Scale::with_range(
            gtk::Orientation::Horizontal,
            f64::from(min),
            f64::from(max),
            f64::from(step),
        );
        scale.set_widget_name(&format!("osyn-studio-slider-{i}"));
        scale.set_digits(0);
        scale.set_draw_value(true);
        scale.set_value(f64::from(value));
        page.append(&scale);
        scales.push(scale);
    }
    let controls = Controls {
        style,
        background,
        particles,
        scales,
    };
    controls.set(Style::from(old));
    let status = gtk::Label::new(Some(
        "Enregistrer le style écrit uniquement l’emplacement sélectionné.",
    ));
    status.set_wrap(true);
    status.set_xalign(0.);
    root.append(&status);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let reset = gtk::Button::with_label("Valeurs d’origine du style");
    let cancel = gtk::Button::with_label("Annuler");
    let apply = gtk::Button::with_label("Appliquer");
    for button in [&reset, &cancel, &apply] {
        buttons.append(button);
    }
    root.append(&buttons);
    let preview = controls.preview_handler(old, state.clone(), drawing.clone());
    for scale in &controls.scales {
        let preview = preview.clone();
        scale.connect_value_changed(move |_| preview());
    }
    controls.style.connect_selected_notify({
        let preview = preview.clone();
        move |_| preview()
    });
    controls.background.connect_selected_notify({
        let preview = preview.clone();
        move |_| preview()
    });
    controls.particles.connect_toggled({
        let preview = preview.clone();
        move |_| preview()
    });

    load.connect_clicked({
        let controls = controls.clone();
        let bank = bank.clone();
        let slots = slots.clone();
        let status = status.clone();
        move |_| match bank
            .borrow()
            .slots
            .get(slots.selected() as usize)
            .copied()
            .flatten()
        {
            Some(style) => {
                controls.set(style);
                status.set_text("Style chargé pour aperçu. Appliquer pour l’activer durablement.");
            }
            _ => {
                status.set_text("Cet emplacement est vide.");
            }
        }
    });
    store.connect_clicked({
        let controls = controls.clone();
        let bank = bank.clone();
        let slots = slots.clone();
        let status = status.clone();
        move |_| {
            let index = slots.selected();
            if index >= SLOTS as u32 {
                return;
            }
            let result = bank
                .borrow()
                .save(index as usize, Some(Style::from(controls.read(old))));
            match result {
                Ok(saved) => {
                    refresh_slots(&slots, &saved, index);
                    *bank.borrow_mut() = saved;
                    status.set_text("Style personnel enregistré.");
                }
                Err(e) => status.set_text(&e.to_string()),
            }
        }
    });
    erase.connect_clicked({
        let bank = bank.clone();
        let slots = slots.clone();
        let status = status.clone();
        move |_| {
            let index = slots.selected();
            if index >= SLOTS as u32 {
                return;
            }
            let result = bank.borrow().save(index as usize, None);
            match result {
                Ok(saved) => {
                    refresh_slots(&slots, &saved, index);
                    *bank.borrow_mut() = saved;
                    status.set_text("Emplacement effacé.");
                }
                Err(e) => status.set_text(&e.to_string()),
            }
        }
    });
    let committed = Rc::new(Cell::new(false));
    dialog.on_close({
        let state = state.clone();
        let drawing = drawing.clone();
        let committed = committed.clone();
        move || {
            if !committed.get() {
                let mut app = state.borrow_mut();
                app.cinema_preferences = old;
                app.cinema.get_mut().reset();
                drawing.queue_draw();
            }
        }
    });
    reset.connect_clicked({
        let controls = controls.clone();
        move |_| {
            let preset = controls.read(old).preset;
            controls.set(Style::factory(preset));
        }
    });
    cancel.connect_clicked({
        let dialog = dialog.downgrade();
        move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        }
    });
    apply.connect_clicked({
        let dialog = dialog.downgrade();
        let state = state.clone();
        let drawing = drawing.clone();
        move |_| {
            let Some(dialog) = dialog.upgrade() else {
                return;
            };
            let next = controls.read(old);
            match next.save(old) {
                Ok(saved) => {
                    committed.set(true);
                    {
                        let mut app = state.borrow_mut();
                        app.cinema_preferences = saved;
                        app.cinema.get_mut().reset();
                        app.pointer_moved();
                    }
                    drawing.queue_draw();
                    dialog.close();
                }
                Err(e) => status.set_text(&e.to_string()),
            }
        }
    });
    dialog.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    fn find_widget(
        root: &gtk::Widget,
        predicate: &dyn Fn(&gtk::Widget) -> bool,
    ) -> Option<gtk::Widget> {
        if predicate(root) {
            return Some(root.clone());
        }
        let mut child = root.first_child();
        while let Some(widget) = child {
            if let Some(found) = find_widget(&widget, predicate) {
                return Some(found);
            }
            child = widget.next_sibling();
        }
        None
    }
    fn studio_window(parent: &gtk::ApplicationWindow) -> gtk::Widget {
        assert!(crate::modal::is_open(parent));
        assert_eq!(
            gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Window>().ok())
                .filter(|w| w.is_visible())
                .count(),
            1
        );
        find_widget(parent.upcast_ref(), &|w| {
            w.has_css_class("synthesis-modal-layer")
        })
        .unwrap()
    }
    fn named<T: IsA<gtk::Widget> + gtk::glib::object::ObjectType>(
        window: &gtk::Widget,
        name: &str,
    ) -> T {
        find_widget(window, &|w| w.widget_name() == name)
            .unwrap()
            .downcast::<T>()
            .ok()
            .unwrap()
    }
    fn click(window: &gtk::Widget, label: &str) {
        let w = find_widget(window, &|w| {
            w.downcast_ref::<gtk::Button>()
                .and_then(|b| b.label())
                .is_some_and(|s| s == label)
        })
        .unwrap();
        w.downcast::<gtk::Button>().unwrap().emit_clicked();
    }
    #[test]
    #[ignore = "requires a private GTK display and isolated application data"]
    fn cinema_studio_gtk_apply_cancel_and_slots() {
        assert_eq!(std::env::var("SYNTHESIS_UI_TEST").as_deref(), Ok("1"));
        // Explicit private-Xvfb recipe only; never write real user preferences.
        assert!(std::env::var("DISPLAY").is_ok_and(|d| !d.starts_with(":0")));
        assert!(std::env::var("HOME").is_ok_and(|h| h.contains("synthesis-ui-")));
        gtk::init().unwrap();
        let app = gtk::Application::builder()
            .application_id("org.opensynthesia.StudioTest")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let parent = gtk::ApplicationWindow::builder()
            .application(&app)
            .default_width(800)
            .default_height(600)
            .build();
        let drawing = gtk::DrawingArea::new();
        crate::modal::install(&parent, &drawing);
        parent.present();
        let state = Rc::new(RefCell::new(crate::State::new_with_scan(false)));
        let old = Preferences::default();
        state.borrow_mut().cinema_preferences = old;
        old.save(old).unwrap();
        show_dialog(&state, &drawing, &parent);
        let window = studio_window(&parent);
        named::<gtk::DropDown>(&window, "osyn-studio-style").set_selected(Preset::Crystal.index());
        click(&window, "Valeurs d’origine du style");
        named::<gtk::Scale>(&window, "osyn-studio-slider-0").set_value(125.);
        named::<gtk::Scale>(&window, "osyn-studio-slider-1").set_value(115.);
        let preview = state.borrow().cinema_preferences;
        assert_eq!(
            (preview.preset, preview.intensity, preview.effects.0[0]),
            (Preset::Crystal, 125, 115)
        );
        assert_eq!(Preferences::load(), old);
        click(&window, "Enregistrer le style");
        assert_eq!(Bank::load().slots[0], Some(Style::from(preview)));
        click(&window, "Annuler");
        assert_eq!(state.borrow().cinema_preferences, old);
        assert_eq!(Preferences::load(), old);
        show_dialog(&state, &drawing, &parent);
        let window = studio_window(&parent);
        click(&window, "Charger");
        assert_eq!(state.borrow().cinema_preferences, preview);
        click(&window, "Appliquer");
        assert_eq!(Preferences::load(), preview);
        show_dialog(&state, &drawing, &parent);
        let window = studio_window(&parent);
        click(&window, "Effacer");
        click(&window, "Annuler");
        assert_eq!(Bank::load().slots[0], None);
        assert_eq!(Preferences::load(), preview);
        parent.close();
        println!(
            "GTK studio: live preview, factory profile, slot save/load, Cancel, Apply and erase PASS"
        );
    }
}
