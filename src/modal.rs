// SPDX-License-Identifier: AGPL-3.0-only
//! In-window modal host for application configuration and local file selection.
//! GTK controls are children of the main surface, never separate windows.
use gtk4::{self as gtk, gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::{Rc, Weak},
};

const LAYER: &str = "synthesis-modal-layer";

pub(crate) fn install(window: &gtk::ApplicationWindow, drawing: &gtk::DrawingArea) {
    let host = gtk::Overlay::new();
    host.set_child(Some(drawing));
    window.set_child(Some(&host));
    install_styles();
}

fn install_styles() {
    // All supported palettes share the same GTK control hierarchy. Register
    // CSS once, and select the palette on the individual modal layer.
    thread_local! {
        static INSTALLED: Cell<bool> = const { Cell::new(false) };
    }
    if INSTALLED.with(|installed| installed.replace(true)) {
        return;
    }
    let mut css_text = String::new();
    for (index, name) in crate::theme_choice::NAMES.iter().enumerate() {
        let theme = crate::State::theme_for(name);
        let color = |key| {
            let c = theme.get(key);
            format!(
                "#{:02x}{:02x}{:02x}",
                (c.r * 255.).round() as u8,
                (c.g * 255.).round() as u8,
                (c.b * 255.).round() as u8
            )
        };
        let base = format!(".synthesis-modal-palette-{index}");
        let panel = format!("{base} .synthesis-modal-panel");
        let text = color("textAgainstBackground");
        let background = color("menuBackground");
        let accent = color("menuBackgroundAccent");
        let header = color("header");
        let header_text = color("headerText");
        let button = color("buttonFace");
        let hover = color("buttonFaceHover");
        let selected = color("datagridRowBackgroundSelected");
        let faded = color("textAgainstBackgroundFaded");
        css_text.push_str(&format!(r#"
{base} {{ background-color: rgba(0,0,0,0.65); }}
{panel} {{ background-color: {background}; color: {text}; border: 1px solid {button}; border-radius: 12px; padding: 16px; }}
{panel} label {{ color: inherit; }}
{panel} .synthesis-modal-title {{ background-color: {header}; color: {header_text}; border-radius: 7px; padding: 10px; font-size: 19px; font-weight: bold; }}
{panel} button, {panel} dropdown button {{ background: linear-gradient({hover},{button}); color: {text}; border: 1px solid {button}; border-radius: 7px; padding: 6px 12px; }}
{panel} button:hover {{ background: {hover}; }}
{panel} button:disabled {{ opacity: 0.55; }}
{panel} button.destructive-action {{ background: #932a2a; color: white; }}
{panel} button.destructive-action:hover {{ background: #b13b3b; color: white; }}
{panel} entry, {panel} spinbutton {{ background-color: {accent}; color: {text}; border: 1px solid {button}; border-radius: 5px; }}
{panel} notebook, {panel} notebook header, {panel} filechooser, {panel} placesview, {panel} sidebar, {panel} list, {panel} listview, {panel} treeview, {panel} columnview {{ background-color: {accent}; color: {text}; }}
{panel} row:selected, {panel} treeview:selected {{ background-color: {selected}; color: {text}; }}
{panel} :focus-visible {{ outline: 2px solid {faded}; outline-offset: -2px; }}
{panel} .synthesis-track-card {{ background-color: {accent}; border: 1px solid {button}; border-radius: 9px; padding: 14px; }}
{panel} .synthesis-track-card.active {{ border: 2px solid {selected}; }}
{panel} .synthesis-track-title {{ font-weight: bold; font-size: 15px; }}
{panel} .synthesis-track-card button.suggested-action {{ background: {selected}; color: {text}; }}
{panel} .synthesis-track-card button.suggested-action:hover {{ background: {hover}; }}
{panel} .synthesis-track-card button {{ min-height: 28px; }}

{panel} notebook.synthesis-score-help,
{panel} notebook.synthesis-score-help > stack,
{panel} notebook.synthesis-score-help scrolledwindow,
{panel} notebook.synthesis-score-help viewport,
{panel} notebook.synthesis-score-help grid {{ background-color: {background}; color: {text}; }}
{panel} notebook.synthesis-score-help label {{ color: {text}; }}
{panel} notebook.synthesis-score-help header,
{panel} notebook.synthesis-score-help header tabs,
{panel} notebook.synthesis-score-help header tab {{ background-color: {header}; color: {header_text}; }}
{panel} notebook.synthesis-score-help header tab label {{ color: {header_text}; }}
{panel} notebook.synthesis-score-help header tab:checked {{ background-color: {button}; }}
{panel} notebook.synthesis-score-help header tab:checked label {{ color: {text}; }}

"#));
    }
    let css = gtk::CssProvider::new();
    css.load_from_data(&css_text);
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn host(window: &gtk::ApplicationWindow) -> gtk::Overlay {
    window
        .child()
        .and_downcast::<gtk::Overlay>()
        .expect("application modal host")
}

fn top(host: &gtk::Overlay) -> Option<gtk::Widget> {
    let mut child = host.last_child();
    while let Some(widget) = child {
        if widget.has_css_class(LAYER) && widget.is_visible() {
            return Some(widget);
        }
        child = widget.prev_sibling();
    }
    None
}

pub(crate) fn set_palette(window: &gtk::ApplicationWindow, name: &str) {
    let host = host(window);
    for (i, palette) in crate::theme_choice::NAMES.iter().enumerate() {
        let class = format!("synthesis-palette-{i}");
        if *palette == name {
            host.add_css_class(&class);
        } else {
            host.remove_css_class(&class);
        }
    }
}

pub(crate) fn capture(
    window: &gtk::ApplicationWindow,
    width: i32,
    height: i32,
) -> Result<(usize, Vec<u8>), String> {
    let host = host(window);
    let renderer = window.renderer().ok_or("Moteur graphique indisponible")?;
    let paintable = gtk::WidgetPaintable::new(Some(&host));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
    let node = snapshot.to_node().ok_or("Modale non encore affichée")?;
    let texture = renderer.render_texture(
        &node,
        Some(&gtk::graphene::Rect::new(
            0.,
            0.,
            width as f32,
            height as f32,
        )),
    );
    let stride = width as usize * 4;
    let mut pixels = vec![0; stride * height as usize];
    texture.download(&mut pixels, stride);
    Ok((stride, pixels))
}

pub(crate) fn is_open(window: &gtk::ApplicationWindow) -> bool {
    window
        .child()
        .and_downcast::<gtk::Overlay>()
        .is_some_and(|host| top(&host).is_some())
}

pub(crate) fn cancel_top(window: &gtk::ApplicationWindow) -> bool {
    top(&host(window)).is_some_and(|widget| widget.activate_action("modal.cancel", None).is_ok())
}

struct Inner {
    host: glib::WeakRef<gtk::Overlay>,
    layer: glib::WeakRef<gtk::Box>,
    body: glib::WeakRef<gtk::ScrolledWindow>,
    toolbar: glib::WeakRef<gtk::Box>,
    previous_focus: glib::WeakRef<gtk::Widget>,
    closed: Cell<bool>,
    on_close: RefCell<Option<Box<dyn FnOnce()>>>,
}

#[derive(Clone)]
pub(crate) struct Modal(Rc<Inner>);

pub(crate) struct WeakModal(Weak<Inner>);
impl WeakModal {
    pub(crate) fn upgrade(&self) -> Option<Modal> {
        self.0.upgrade().map(Modal).filter(Modal::is_open)
    }
}
impl PartialEq for Modal {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Modal {
    pub(crate) fn new(
        window: &gtk::ApplicationWindow,
        title: &str,
        width: i32,
        height: i32,
    ) -> Self {
        Self::with_scroll_policy(window, title, width, height, false)
    }

    /// Responsive, wide panels with a single vertical scroll surface.
    /// Their children must have wrapping labels and bounded minimum widths.
    pub(crate) fn new_vertical(window: &gtk::ApplicationWindow, title: &str, width: i32) -> Self {
        Self::with_scroll_policy(window, title, width, 0, true)
    }

    fn with_scroll_policy(
        window: &gtk::ApplicationWindow,
        title: &str,
        width: i32,
        height: i32,
        vertical_only: bool,
    ) -> Self {
        let host = host(window);
        let layer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        layer.add_css_class(LAYER);
        let index = (0..crate::theme_choice::NAMES.len())
            .find(|i| host.has_css_class(&format!("synthesis-palette-{i}")))
            .unwrap_or(0);
        layer.add_css_class(&format!("synthesis-modal-palette-{index}"));
        layer.set_halign(gtk::Align::Fill);
        layer.set_valign(gtk::Align::Fill);
        layer.set_hexpand(true);
        layer.set_vexpand(true);
        layer.set_can_target(true);
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 10);
        panel.add_css_class("synthesis-modal-panel");
        panel.set_halign(gtk::Align::Center);
        panel.set_valign(gtk::Align::Center);
        panel.set_vexpand(true);
        if vertical_only {
            panel.set_halign(gtk::Align::Fill);
            panel.set_valign(gtk::Align::Fill);
            panel.set_hexpand(true);
            panel.set_margin_top(24);
            panel.set_margin_bottom(24);
        }
        let title = gtk::Label::new(Some(title));
        title.set_wrap(true);
        title.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        title.set_width_chars(1);
        title.add_css_class("synthesis-modal-title");
        panel.append(&title);
        let toolbar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        toolbar.set_widget_name("synthesis-modal-toolbar");
        if vertical_only {
            panel.append(&toolbar);
        }
        let body = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(if vertical_only {
                gtk::PolicyType::Never
            } else {
                gtk::PolicyType::Automatic
            })
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_width(false)
            .propagate_natural_height(false)
            .vexpand(vertical_only)
            .hexpand(vertical_only)
            .build();
        panel.append(&body);
        layer.append(&panel);
        let resize = {
            let panel = panel.downgrade();
            let title = title.downgrade();
            move |w: i32, h: i32, body: &gtk::ScrolledWindow| {
                if vertical_only {
                    // GTK allocates the remaining height to the expanding
                    // scroller, after title and persistent controls.
                    if let Some(panel) = panel.upgrade() {
                        let margin = ((w - width - 34) / 2).max(24);
                        panel.set_margin_start(margin);
                        panel.set_margin_end(margin);
                    }
                    return;
                }
                // A window can still report zero dimensions before its
                // first allocation. Defer measuring until it has a viewport.
                if w <= 72 || h <= 100 {
                    return;
                }
                // The caller's dimensions are preferred sizes, not a limit
                // on the height of translated or dynamically changing content.
                // Measure at the actual available width, not the unconstrained
                // natural width used by a GtkScrolledWindow.
                let w = width.min((w - 72).max(1));
                let title_height = title
                    .upgrade()
                    .map_or(0, |t| t.measure(gtk::Orientation::Vertical, w).1);
                // Panel padding/border (34), title spacing (10), and
                // 24 pixels of breathing room above and below the panel.
                let max_h = (h - title_height - 34 - 10 - 48).max(1);
                let child = body.child().and_then(|c| {
                    if let Some(viewport) = c.downcast_ref::<gtk::Viewport>() {
                        viewport.child()
                    } else {
                        Some(c)
                    }
                });
                let natural = child.map_or(0, |c| {
                    let min_w = c.measure(gtk::Orientation::Horizontal, -1).0;
                    let content_w = (w - 20).max(min_w);
                    let horizontal_bar = if min_w > w { 20 } else { 0 };
                    c.measure(gtk::Orientation::Vertical, content_w).1 + horizontal_bar + 4
                });
                let target = natural.max(height.saturating_sub(75)).min(max_h).max(1);
                // Only change properties when necessary, avoiding a resize
                // loop while the content changes or the window is resized.
                if body.min_content_width() != w || body.max_content_width() != w {
                    body.set_min_content_width(-1);
                    body.set_max_content_width(w);
                    body.set_min_content_width(w);
                }
                if body.min_content_height() != target || body.max_content_height() != target {
                    body.set_min_content_height(-1);
                    body.set_max_content_height(target);
                    body.set_min_content_height(target);
                }
            }
        };
        resize(window.width(), window.height(), &body);
        layer.add_tick_callback({
            let body = body.downgrade();
            let last = Cell::new((0, 0));
            let host = host.downgrade();
            move |widget, _| {
                let size = host
                    .upgrade()
                    .map_or((widget.width(), widget.height()), |host| {
                        (host.width(), host.height())
                    });
                // Natural size can change without a window resize (validation
                // messages, tabs, file enumeration, or localized labels).
                if (!vertical_only || last.replace(size) != size)
                    && let Some(body) = body.upgrade()
                {
                    resize(size.0, size.1, &body);
                }
                glib::ControlFlow::Continue
            }
        });
        let previous_focus = gtk::prelude::GtkWindowExt::focus(window)
            .map(|w| w.downgrade())
            .unwrap_or_default();
        let modal = Self(Rc::new(Inner {
            host: host.downgrade(),
            layer: layer.downgrade(),
            body: body.downgrade(),
            toolbar: toolbar.downgrade(),
            previous_focus,
            closed: Cell::new(false),
            on_close: RefCell::new(None),
        }));
        let actions = gio::SimpleActionGroup::new();
        let cancel = gio::SimpleAction::new("cancel", None);
        cancel.connect_activate({
            let modal = modal.clone();
            move |_, _| modal.close()
        });
        actions.add_action(&cancel);
        layer.insert_action_group("modal", Some(&actions));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed({
            let modal = modal.clone();
            move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    modal.close();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        });
        layer.add_controller(keys);
        layer.set_visible(false);
        host.add_overlay(&layer);
        host.set_measure_overlay(&layer, false);
        host.set_clip_overlay(&layer, true);
        modal
    }

    /// Controls outside the vertical scrolling area of a wide modal.
    pub(crate) fn set_toolbar(&self, child: &impl IsA<gtk::Widget>) {
        if let Some(toolbar) = self.0.toolbar.upgrade() {
            toolbar.append(child);
        }
    }

    pub(crate) fn set_child(&self, child: &impl IsA<gtk::Widget>) {
        if let Some(body) = self.0.body.upgrade() {
            body.set_child(Some(child));
        }
    }

    pub(crate) fn on_close(&self, callback: impl FnOnce() + 'static) {
        *self.0.on_close.borrow_mut() = Some(Box::new(callback));
    }

    pub(crate) fn downgrade(&self) -> WeakModal {
        WeakModal(Rc::downgrade(&self.0))
    }

    pub(crate) fn is_open(&self) -> bool {
        !self.0.closed.get() && self.0.layer.upgrade().is_some()
    }

    pub(crate) fn present(&self) {
        let (Some(host), Some(layer)) = (self.0.host.upgrade(), self.0.layer.upgrade()) else {
            return;
        };
        if let Some(previous) = top(&host).or_else(|| host.child()) {
            previous.set_sensitive(false);
        }
        layer.set_visible(true);
        layer.set_sensitive(true);
        layer.child_focus(gtk::DirectionType::TabForward);
    }

    pub(crate) fn close(&self) {
        self.finish(true);
    }

    // Programmatic supersession is not a user cancellation.
    pub(crate) fn dismiss(&self) {
        self.finish(false);
    }

    fn finish(&self, notify: bool) {
        if self.0.closed.replace(true) {
            return;
        }
        if let (Some(host), Some(layer)) = (self.0.host.upgrade(), self.0.layer.upgrade()) {
            let was_top = top(&host).is_some_and(|w| w == *layer.upcast_ref::<gtk::Widget>());
            host.remove_overlay(&layer);
            if was_top {
                if let Some(previous) = top(&host).or_else(|| host.child()) {
                    previous.set_sensitive(true);
                }
                let focus = self.0.previous_focus.clone();
                glib::idle_add_local_once(move || {
                    if let Some(focus) = focus.upgrade()
                        && focus.is_sensitive()
                        && focus.is_mapped()
                    {
                        focus.grab_focus();
                    }
                });
            }
        }
        let callback = self.0.on_close.borrow_mut().take();
        if notify && let Some(callback) = callback {
            callback();
        }
    }
}

/// Local filesystem browser. Directory enumeration is asynchronous; no
/// desktop file chooser, volume mounting or authentication UI is invoked.
pub(crate) fn choose_path(
    window: &gtk::ApplicationWindow,
    title: &str,
    folder: bool,
    filter: Option<&gtk::FileFilter>,
    callback: impl FnOnce(Option<PathBuf>) + 'static,
) {
    choose_path_localized(
        window,
        title,
        folder,
        filter,
        crate::i18n::Locale::load(),
        callback,
    );
}
pub(crate) fn choose_path_localized(
    window: &gtk::ApplicationWindow,
    title: &str,
    folder: bool,
    filter: Option<&gtk::FileFilter>,
    locale: crate::i18n::Locale,
    callback: impl FnOnce(Option<PathBuf>) + 'static,
) {
    choose_path_from(window, title, folder, filter, locale, None, callback);
}
pub(crate) fn choose_path_from(
    window: &gtk::ApplicationWindow,
    title: &str,
    folder: bool,
    filter: Option<&gtk::FileFilter>,
    locale: crate::i18n::Locale,
    initial: Option<&std::path::Path>,
    callback: impl FnOnce(Option<PathBuf>) + 'static,
) {
    let catalog = Rc::new(crate::i18n::Catalog::load(locale));
    let modal = Modal::new(window, title, 850, 620);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let home = glib::home_dir();
    let initial = initial
        .filter(|p| p.is_absolute() && p.is_dir())
        .unwrap_or(&home);
    let directory = gtk::DirectoryList::new(
        Some("standard::name,standard::display-name,standard::type"),
        Some(&gio::File::for_path(initial)),
    );
    directory.set_monitored(false);
    let path = gtk::Entry::new();
    path.set_widget_name("synthesis-picker-path");
    path.set_hexpand(true);
    path.set_text(&initial.to_string_lossy());
    let navigation = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let home_button = gtk::Button::with_label(catalog.text("Dossier personnel"));
    let parent = gtk::Button::with_label(catalog.text("Dossier parent"));
    let go = gtk::Button::with_label(catalog.text("Aller"));
    navigation.append(&home_button);
    navigation.append(&parent);
    navigation.append(&path);
    navigation.append(&go);
    content.append(&navigation);
    let filter = filter.cloned();
    let visible = gtk::CustomFilter::new({
        let filter = filter.clone();
        move |item| {
            let Some(info) = item.downcast_ref::<gio::FileInfo>() else {
                return false;
            };
            info.file_type() == gio::FileType::Directory
                || (!folder
                    && info.file_type() == gio::FileType::Regular
                    && filter.as_ref().is_none_or(|f| f.match_(info)))
        }
    });
    let sorted = gtk::SortListModel::new(
        Some(gtk::FilterListModel::new(
            Some(directory.clone()),
            Some(visible),
        )),
        Some(gtk::CustomSorter::new(|a, b| {
            let a = a.downcast_ref::<gio::FileInfo>().expect("directory entry");
            let b = b.downcast_ref::<gio::FileInfo>().expect("directory entry");
            let rank = |i: &gio::FileInfo| i.file_type() != gio::FileType::Directory;
            rank(a)
                .cmp(&rank(b))
                .then_with(|| {
                    a.display_name()
                        .to_lowercase()
                        .cmp(&b.display_name().to_lowercase())
                })
                .into()
        })),
    );
    let selection = gtk::SingleSelection::new(Some(sorted));
    selection.set_autoselect(false);
    selection.set_can_unselect(true);
    selection.set_selected(gtk::INVALID_LIST_POSITION);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().expect("list item");
        let label = gtk::Label::new(None);
        label.set_xalign(0.);
        label.set_margin_top(5);
        label.set_margin_bottom(5);
        label.set_margin_start(10);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        item.set_child(Some(&label));
    });
    factory.connect_bind(|_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().expect("list item");
        let Some(info) = item.item().and_downcast::<gio::FileInfo>() else {
            return;
        };
        let Some(label) = item.child().and_downcast::<gtk::Label>() else {
            return;
        };
        let suffix = if info.file_type() == gio::FileType::Directory {
            "/"
        } else {
            ""
        };
        label.set_text(&format!("{}{suffix}", info.display_name()));
    });
    let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
    list.set_widget_name("synthesis-picker-list");
    list.set_single_click_activate(false);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .min_content_height(260)
        .vexpand(true)
        .build();
    content.append(&scroll);
    let status = gtk::Label::new(None);
    status.set_wrap(true);
    status.set_xalign(0.);
    content.append(&status);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label(catalog.text("Annuler"));
    let accept =
        gtk::Button::with_label(catalog.text(if folder { "Sélectionner" } else { "Ouvrir" }));
    row.append(&cancel);
    row.append(&accept);
    content.append(&row);
    modal.set_child(&content);
    // Keep the original filesystem name even when it is not valid UTF-8.
    let selected = Rc::new(RefCell::new(None::<PathBuf>));
    let resolve = {
        let path = path.clone();
        let directory = directory.clone();
        let selected = selected.clone();
        move || {
            let text = path.text();
            if let Some(p) = selected
                .borrow()
                .as_ref()
                .filter(|p| p.to_string_lossy() == text.as_str())
            {
                return p.clone();
            }
            let p = PathBuf::from(text.as_str());
            if p.is_absolute() {
                p
            } else {
                directory
                    .file()
                    .and_then(|f| f.path())
                    .unwrap_or_else(glib::home_dir)
                    .join(p)
            }
        }
    };
    let navigate = {
        let directory = directory.clone();
        let path = path.clone();
        let selection = selection.downgrade();
        let selected = selected.clone();
        move |target: PathBuf| {
            if let Some(selection) = selection.upgrade() {
                selection.set_selected(gtk::INVALID_LIST_POSITION);
            }
            *selected.borrow_mut() = Some(target.clone());
            path.set_text(&target.to_string_lossy());
            directory.set_file(Some(&gio::File::for_path(target)));
        }
    };
    let update_status = {
        let catalog = catalog.clone();
        let status = status.downgrade();
        move |directory: &gtk::DirectoryList| {
            if let Some(status) = status.upgrade() {
                status.set_text(&if let Some(error) = directory.error() {
                    catalog
                        .text("Dossier inaccessible : %1%")
                        .replace("%1%", &error.to_string())
                } else if directory.is_loading() {
                    catalog.text("Lecture du dossier…").into()
                } else {
                    String::new()
                });
            }
        }
    };
    directory.connect_loading_notify(update_status.clone());
    directory.connect_error_notify(update_status);
    selection.connect_selected_item_notify({
        let directory = directory.clone();
        let path = path.downgrade();
        let selected = selected.clone();
        move |selection| {
            if let (Some(info), Some(base), Some(path)) = (
                selection.selected_item().and_downcast::<gio::FileInfo>(),
                directory.file().and_then(|f| f.path()),
                path.upgrade(),
            ) {
                let target = base.join(info.name());
                path.set_text(&target.to_string_lossy());
                *selected.borrow_mut() = Some(target);
            }
        }
    });
    home_button.connect_clicked({
        let navigate = navigate.clone();
        move |_| navigate(home.clone())
    });
    parent.connect_clicked({
        let navigate = navigate.clone();
        let directory = directory.clone();
        move |_| {
            if let Some(p) = directory
                .file()
                .and_then(|f| f.path())
                .and_then(|p| p.parent().map(ToOwned::to_owned))
            {
                navigate(p);
            }
        }
    });
    go.connect_clicked({
        let catalog = catalog.clone();
        let resolve = resolve.clone();
        let navigate = navigate.clone();
        let status = status.clone();
        move |_| {
            let p = resolve();
            if p.is_dir() {
                navigate(p);
            } else {
                status.set_text(catalog.text("Sélectionnez un dossier local valide."));
            }
        }
    });
    let callback = Rc::new(RefCell::new(Some(callback)));
    modal.on_close({
        let callback = callback.clone();
        move || {
            if let Some(callback) = callback.borrow_mut().take() {
                callback(None);
            }
        }
    });
    cancel.connect_clicked({
        let modal = modal.clone();
        move |_| modal.close()
    });
    accept.connect_clicked({
        let modal = modal.clone();
        let navigate = navigate.clone();
        move |_| {
            let p = resolve();
            if !folder && p.is_dir() {
                navigate(p);
                return;
            }
            let valid = if folder {
                p.is_dir()
            } else {
                p.is_file()
                    && filter.as_ref().is_none_or(|f| {
                        let info = gio::FileInfo::new();
                        if let Some(name) = p.file_name() {
                            info.set_name(name);
                            info.set_display_name(&name.to_string_lossy());
                        }
                        f.match_(&info)
                    })
            };
            if !valid {
                status
                    .set_text(catalog.text("Sélectionnez un chemin local valide du type attendu."));
                return;
            }
            let callback = callback.borrow_mut().take();
            modal.dismiss();
            if let Some(callback) = callback {
                callback(Some(p));
            }
        }
    });
    path.connect_activate({
        let accept = accept.downgrade();
        move |_| {
            if let Some(accept) = accept.upgrade() {
                accept.emit_clicked();
            }
        }
    });
    list.connect_activate({
        let directory = directory.clone();
        let selection = selection.downgrade();
        let accept = accept.downgrade();
        move |_, position| {
            if let (Some(selection), Some(base)) =
                (selection.upgrade(), directory.file().and_then(|f| f.path()))
                && let Some(info) = selection.item(position).and_downcast::<gio::FileInfo>()
            {
                if info.file_type() == gio::FileType::Directory {
                    navigate(base.join(info.name()));
                } else {
                    selection.set_selected(position);
                    if let Some(accept) = accept.upgrade() {
                        accept.emit_clicked();
                    }
                }
            }
        }
    });
    modal.present();
}
