// SPDX-License-Identifier: AGPL-3.0-only
//! Local background decoding, isolated from the audio and Vulkan workers.
//! One bounded frame mailbox; camera capture requires an explicit UI action.
//! FFmpeg is invoked without a shell and accepts local files/devices only.
use gtk4::{self as gtk, prelude::*};
use std::{
    io::{self, Read},
    os::{fd::AsRawFd, unix::fs::FileTypeExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
const W: u32 = 960;
const H: u32 = 540;
const FRAME_BYTES: usize = (W * H * 4) as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Video,
    Camera,
}
impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Image => "Image",
            Self::Video => "Vidéo",
            Self::Camera => "Caméra",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<[u32]>,
    pub camera: bool,
    pub crop: [f32; 4],
}
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
type Slot = Arc<Mutex<Option<Result<Frame, String>>>>;

pub struct Player {
    stop: Arc<AtomicBool>,
    slot: Slot,
    kind: Kind,
    path: PathBuf,
    crop: [f32; 4],
}
impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Player {
    pub fn start(kind: Kind, path: &Path, crop: [f32; 4]) -> Result<Self, String> {
        let path = validate_source(kind, path)?;
        if !valid_crop(crop) {
            return Err("Le cadre doit rester dans l'image, avec une taille positive".into());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let slot = Arc::new(Mutex::new(None));
        let (worker_stop, worker_slot, worker_path) = (stop.clone(), slot.clone(), path.clone());
        std::thread::Builder::new()
            .name("osyn-media".into())
            .spawn(move || {
                if let Err(error) = decode(kind, &worker_path, crop, &worker_stop, &worker_slot)
                    && let Ok(mut value) = worker_slot.lock()
                {
                    *value = Some(Err(error));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            stop,
            slot,
            kind,
            path,
            crop,
        })
    }
    pub fn frame(&self) -> Option<Result<Frame, String>> {
        self.slot.lock().ok()?.clone()
    }
    pub fn description(&self) -> String {
        if matches!(self.frame(), Some(Err(_))) {
            return "Source indisponible".into();
        }
        let name = self
            .path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy();
        format!("{} : {}", self.kind.label(), name)
    }
}
fn valid_crop([x, y, w, h]: [f32; 4]) -> bool {
    [x, y, w, h].iter().all(|v| v.is_finite())
        && x >= 0.
        && y >= 0.
        && w >= 0.01
        && h >= 0.01
        && x + w <= 1.000001
        && y + h <= 1.000001
}
fn validate_source(kind: Kind, path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("Sélectionnez une source locale".into());
    }
    let p = path.canonicalize().map_err(|e| e.to_string())?;
    let meta = std::fs::metadata(&p).map_err(|e| e.to_string())?;
    if kind == Kind::Camera {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.parent() != Some(Path::new("/dev"))
            || !meta.file_type().is_char_device()
            || !name
                .strip_prefix("video")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("Choisissez un périphérique local /dev/videoN".into());
        }
    } else if !meta.is_file() {
        return Err("La source doit être un fichier local ordinaire".into());
    }
    Ok(p)
}
fn decode(
    kind: Kind,
    path: &Path,
    crop: [f32; 4],
    stop: &AtomicBool,
    slot: &Slot,
) -> Result<(), String> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-protocol_whitelist",
        "file,pipe",
    ]);
    match kind {
        Kind::Video => {
            cmd.args(["-stream_loop", "-1", "-re"]);
        }
        Kind::Camera => {
            cmd.args(["-f", "v4l2"]);
        }
        Kind::Image => {}
    }
    cmd.arg("-i").arg(path).args([
        "-map",
        "0:v:0",
        "-an",
        "-sn",
        "-dn",
        "-vf",
        "scale=960:540:force_original_aspect_ratio=decrease,pad=960:540:(ow-iw)/2:(oh-ih)/2,fps=24",
        "-pix_fmt",
        "rgba",
        "-f",
        "rawvideo",
    ]);
    if kind == Kind::Image {
        cmd.args(["-frames:v", "1"]);
    }
    cmd.arg("pipe:1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = ChildGuard(
        cmd.spawn()
            .map_err(|e| format!("FFmpeg indisponible : {e}"))?,
    );
    let mut pipe = child.0.stdout.take().ok_or("Sortie FFmpeg indisponible")?;
    // SAFETY: pipe owns a valid descriptor. Nonblocking reads keep stop
    // responsive even when a camera or decoder fails to supply a frame.
    unsafe {
        let flags = libc::fcntl(pipe.as_raw_fd(), libc::F_GETFL);
        if flags < 0 || libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error().to_string());
        }
    }
    let mut bytes = vec![0; FRAME_BYTES];
    let mut used = 0;
    let mut last = Instant::now();
    while !stop.load(Ordering::Acquire) {
        match pipe.read(&mut bytes[used..]) {
            Ok(0) => return Err("La source vidéo s'est interrompue".into()),
            Ok(n) => {
                used += n;
                if used == FRAME_BYTES {
                    let pixels = bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|p| u32::from_le_bytes(*p))
                        .collect::<Vec<_>>();
                    let frame = Frame {
                        width: W,
                        height: H,
                        pixels: pixels.into(),
                        camera: kind == Kind::Camera,
                        crop,
                    };
                    match slot.lock() {
                        Ok(mut value) => {
                            *value = Some(Ok(frame));
                        }
                        _ => {
                            return Ok(());
                        }
                    }
                    if kind == Kind::Image {
                        return Ok(());
                    }
                    used = 0;
                    last = Instant::now();
                }
            }
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock
                    || e.kind() == io::ErrorKind::Interrupted =>
            {
                if last.elapsed() > Duration::from_secs(8) {
                    return Err("Aucune image reçue de FFmpeg".into());
                }
                std::thread::sleep(Duration::from_millis(8));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

/// The dialog is deliberately outside the play painter and the GPU worker.
/// Files and devices are selected locally; media sessions are not persisted.
pub fn show_dialog(
    state: &std::rc::Rc<std::cell::RefCell<crate::State>>,
    drawing: &gtk::DrawingArea,
    window: &gtk::ApplicationWindow,
) {
    let dialog = crate::modal::Modal::new(window, "Fond et caméra - Vulkan", 600, 0);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    dialog.set_child(&content);
    content.set_margin_top(16);
    content.set_margin_bottom(16);
    content.set_margin_start(16);
    content.set_margin_end(16);
    let mode = gtk::DropDown::from_strings(&[
        "Noir",
        "Dégradé",
        "Animé",
        "Image locale",
        "Vidéo locale",
        "Caméra V4L2",
    ]);
    mode.set_selected(match state.borrow().cinema_preferences.background {
        super::preferences::Background::Dark => 0,
        super::preferences::Background::Gradient => 1,
        super::preferences::Background::Animated => 2,
    });
    content.append(&gtk::Label::new(Some(
        "Source du fond (caméra : remplacement du clavier virtuel)",
    )));
    content.append(&mode);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let path = gtk::Entry::builder()
        .placeholder_text("Fichier local ou /dev/video0")
        .hexpand(true)
        .build();
    let browse = gtk::Button::with_label("Parcourir…");
    row.append(&path);
    row.append(&browse);
    content.append(&row);
    browse.connect_clicked({
        let path = path.downgrade();
        let parent = window.downgrade();
        move |_| {
            let Some(parent) = parent.upgrade() else {
                return;
            };
            let path = path.clone();
            crate::modal::choose_path(
                &parent,
                "Choisir une image ou une vidéo locale",
                false,
                None,
                move |result| {
                    if let (Some(path), Some(p)) = (path.upgrade(), result) {
                        path.set_text(&p.to_string_lossy());
                    }
                },
            );
        }
    });
    let crop = gtk::Grid::builder()
        .column_spacing(10)
        .row_spacing(8)
        .build();
    let spin = |value: f64| {
        let s = gtk::SpinButton::with_range(0., 100., 1.);
        s.set_value(value);
        s
    };
    let spins = [spin(0.), spin(0.), spin(100.), spin(100.)];
    for (i, name) in ["Gauche (%)", "Haut (%)", "Largeur (%)", "Hauteur (%)"]
        .into_iter()
        .enumerate()
    {
        crop.attach(
            &gtk::Label::new(Some(name)),
            (i % 2 * 2) as i32,
            (i / 2) as i32,
            1,
            1,
        );
        crop.attach(&spins[i], (i % 2 * 2 + 1) as i32, (i / 2) as i32, 1, 1);
    }
    content.append(&gtk::Label::new(Some(
        "Cadrage manuel de la source (en pourcentage de l’image)",
    )));
    if let Some(player) = state.borrow().cinema_media.borrow().as_ref() {
        mode.set_selected(match player.kind {
            Kind::Image => 3,
            Kind::Video => 4,
            Kind::Camera => 5,
        });
        path.set_text(&player.path.to_string_lossy());
        for (spin, value) in spins.iter().zip(player.crop) {
            spin.set_value(f64::from(value) * 100.);
        }
    }
    content.append(&crop);
    let message = gtk::Label::new(Some(
        "La caméra ne sera ouverte qu'après validation. Aucun son vidéo n'est lu.",
    ));
    message.set_wrap(true);
    content.append(&message);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let cancel = gtk::Button::with_label("Annuler");
    let apply = gtk::Button::with_label("Appliquer");
    buttons.append(&cancel);
    buttons.append(&apply);
    content.append(&buttons);
    cancel.connect_clicked({
        let dialog = dialog.downgrade();
        move |_| {
            if let Some(d) = dialog.upgrade() {
                d.close();
            }
        }
    });
    apply.connect_clicked({
        let state = state.clone();
        let drawing = drawing.clone();
        let dialog = dialog.downgrade();
        move |_| {
            let Some(dialog) = dialog.upgrade() else {
                return;
            };
            let mut app = state.borrow_mut();
            if mode.selected() < 3 {
                use super::preferences::Background;
                let old = app.cinema_preferences;
                app.cinema_preferences.background =
                    [Background::Dark, Background::Gradient, Background::Animated]
                        [mode.selected() as usize];
                match app.cinema_preferences.save(old) {
                    Ok(saved) => app.cinema_preferences = saved,
                    Err(e) => {
                        app.cinema_preferences = old;
                        message.set_text(&e.to_string());
                        return;
                    }
                }
                app.cinema_media.get_mut().take();
            } else {
                let kind = match mode.selected() {
                    3 => Kind::Image,
                    4 => Kind::Video,
                    _ => Kind::Camera,
                };
                let bounds = spins.each_ref().map(|s| (s.value() / 100.) as f32);
                match Player::start(kind, Path::new(path.text().as_str()), bounds) {
                    Ok(player) => *app.cinema_media.get_mut() = Some(player),
                    Err(e) => {
                        message.set_text(&e);
                        return;
                    }
                }
            }
            if app.cinema_preferences.mode == super::preferences::Mode::Classic
                && app.cinema_media.get_mut().is_some()
            {
                let old = app.cinema_preferences;
                app.cinema_preferences.mode = super::preferences::Mode::Immersive;
                if let Ok(saved) = app.cinema_preferences.save(old) {
                    app.cinema_preferences = saved;
                }
            }
            app.cinema.get_mut().reset();
            app.pointer_moved();
            drop(app);
            drawing.queue_draw();
            dialog.close();
        }
    });
    dialog.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cinema_media_local_source_and_crop_validation() {
        assert!(!valid_crop([0.8, 0., 0.5, 1.]));
        assert!(valid_crop([0.1, 0.1, 0.8, 0.8]));
        assert!(validate_source(Kind::Video, Path::new("https://example.org/film")).is_err());
        assert!(validate_source(Kind::Camera, Path::new("/dev/null")).is_err());
    }
    #[test]
    fn cinema_media_decodes_and_stops_local_video() {
        if std::env::var_os("OSYN_MEDIA_TEST").is_none() {
            return;
        }
        let path =
            std::env::temp_dir().join(format!("osyn-media-video-{}.mkv", std::process::id()));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _cleanup = Cleanup(path.clone());
        let status = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=128x72:rate=24:duration=0.8",
                "-threads",
                "1",
                "-c:v",
                "ffv1",
                "-y",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let crop = [0.1, 0.1, 0.8, 0.8];
        let player = Player::start(Kind::Video, &path, crop).unwrap();
        let deadline = Instant::now() + Duration::from_secs(12);
        let mut first = None::<Arc<[u32]>>;
        loop {
            if let Some(result) = player.frame() {
                let frame = result.unwrap();
                assert_eq!(
                    (frame.width, frame.height, frame.crop, frame.camera),
                    (W, H, crop, false)
                );
                if let Some(initial) = &first {
                    if initial.as_ref() != frame.pixels.as_ref() {
                        break;
                    }
                } else {
                    first = Some(frame.pixels);
                }
            }
            assert!(Instant::now() < deadline, "video frames did not advance");
            std::thread::sleep(Duration::from_millis(20));
        }
        let stop = player.stop.clone();
        let slot = player.slot.clone();
        drop(player);
        assert!(stop.load(Ordering::Acquire));
        let deadline = Instant::now() + Duration::from_secs(4);
        while Arc::strong_count(&slot) > 1 {
            assert!(Instant::now() < deadline, "decoder worker failed to stop");
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("Local FFmpeg video: changing frames, crop, and worker termination PASS");
    }
    #[test]
    fn cinema_media_decodes_local_image() {
        if std::env::var_os("OSYN_MEDIA_TEST").is_none() {
            return;
        }
        let path = std::env::temp_dir().join(format!("osyn-media-{}.ppm", std::process::id()));
        let mut bytes = b"P6\n2 2\n255\n".to_vec();
        bytes.extend([220, 30, 10].repeat(4));
        std::fs::write(&path, bytes).unwrap();
        let player = Player::start(Kind::Image, &path, [0., 0., 1., 1.]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            if let Some(result) = player.frame() {
                let frame = result.unwrap();
                assert_eq!(frame.pixels.len(), (W * H) as usize);
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
        std::fs::remove_file(path).unwrap();
    }
}
