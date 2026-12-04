// SPDX-License-Identifier: AGPL-3.0-only
//! Bounded, asynchronous Vulkan submission. GTK never waits on a fence.
//! At most one queued scene and one completed frame are retained.
use super::{
    preferences::{Preferences, Quality},
    scene::Scene,
    vulkan::{Rendered, Renderer},
};
use gtk4::{
    cairo::{self, Context, ImageSurface},
    gdk,
    prelude::*,
};

enum Cached {
    Host(ImageSurface),
    Dma(gdk::Texture),
}
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    width: u32,
    height: u32,
    prefs: Preferences,
    epoch: u64,
}
struct Request {
    key: Key,
    scene: Scene,
    request_dma: bool,
}
struct Frame {
    key: Key,
    output: Rendered,
    name: String,
    elapsed: Duration,
    stages: [f64; 7],
    cpu: [f64; 5],
}
type Mailbox = Arc<Mutex<Option<Result<Frame, String>>>>;
struct Worker {
    sender: SyncSender<Request>,
    result: Mailbox,
}

impl Worker {
    fn start() -> Result<Self, String> {
        let (sender, rx) = mpsc::sync_channel::<Request>(1);
        let result: Mailbox = Arc::new(Mutex::new(None));
        let out = result.clone();
        std::thread::Builder::new()
            .name("osyn-vulkan".into())
            .spawn(move || {
                let mut renderer = match Renderer::new() {
                    Ok(r) => r,
                    Err(e) => {
                        if let Ok(mut slot) = out.lock() {
                            *slot = Some(Err(e));
                        }
                        return;
                    }
                };
                let mut last_epoch = None;
                while let Ok(mut req) = rx.recv() {
                    // Render the latest queued state, never an unlimited backlog.
                    while let Ok(new) = rx.try_recv() {
                        req = new;
                    }
                    if last_epoch != Some(req.key.epoch) {
                        renderer.reset_simulation();
                        last_epoch = Some(req.key.epoch);
                    }
                    let at = Instant::now();
                    let frame = renderer
                        .render_frame(&req.scene, req.request_dma)
                        .map(|output| Frame {
                            output,
                            key: req.key,
                            name: renderer.name.clone(),
                            elapsed: at.elapsed(),
                            stages: renderer.stage_ms,
                            cpu: renderer.cpu_ms,
                        });
                    let failed = frame.is_err();
                    match out.lock() {
                        Ok(mut slot) => {
                            *slot = Some(frame);
                        }
                        _ => {
                            return;
                        }
                    }
                    if failed {
                        return;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { sender, result })
    }
}

#[derive(Clone, Copy)]
pub struct Impact {
    pub born: Instant,
    pub color: [f32; 4],
    pub velocity: f32,
}
pub struct Controller {
    worker: Option<Worker>,
    cached: Option<(Key, Cached)>,
    snapshot_active: bool,
    snapshot_dma: bool,
    dma_failed: bool,
    presented: Option<gdk::Texture>,
    image_generation: u64,
    telemetry: super::telemetry::PresentationStats,
    pub pixel_extent: Option<(f64, f64)>,
    error: Option<String>,
    device: String,
    last_submit: Option<Instant>,
    epoch: u64,
    last_position: Option<f64>,
    pub impacts: [Option<Impact>; 128],
    pub journal: super::attacks::Journal,
    pub drawn_serial: [u32; 128],
    pub held: [bool; 128],
    pub resolution_scale: f64,
    pub animation_origin: Instant,
    slow_frames: u8,
    fast_frames: u8,
    averaged_ms: Option<f64>,
    render_profile: crate::render_profile::Stats,
    last_metrics: Option<([f64; 7], [f64; 5], u32, u32)>,
}
impl Default for Controller {
    fn default() -> Self {
        Self {
            worker: None,
            cached: None,
            snapshot_active: false,
            snapshot_dma: false,
            dma_failed: false,
            presented: None,
            image_generation: 0,
            telemetry: super::telemetry::PresentationStats::default(),
            pixel_extent: None,
            error: None,
            device: String::new(),
            last_submit: None,
            epoch: 0,
            last_position: None,
            impacts: [None; 128],
            journal: super::attacks::Journal::default(),
            drawn_serial: [0; 128],
            held: [false; 128],
            resolution_scale: 1.,
            animation_origin: Instant::now(),
            slow_frames: 0,
            fast_frames: 0,
            averaged_ms: None,
            render_profile: Default::default(),
            last_metrics: None,
        }
    }
}
impl Controller {
    pub fn begin_snapshot(&mut self, dma: bool) {
        self.snapshot_active = true;
        self.snapshot_dma = dma;
        self.presented = None;
    }
    pub fn end_snapshot(&mut self) -> Option<gdk::Texture> {
        self.snapshot_active = false;
        self.snapshot_dma = false;
        self.presented.take()
    }
    pub fn record_snapshot(&mut self, clock: &gdk::FrameClock) {
        self.telemetry.snapshot(clock, self.image_generation);
    }
    pub fn performance_report(&self) -> serde_json::Value {
        serde_json::json!({"render":self.render_profile.report(),"scale":self.resolution_scale,"last":self.last_metrics.map(|(gpu,cpu,w,h)|serde_json::json!({"gpu_ms":gpu,"cpu_ms":cpu,"size":[w,h]}))})
    }
    pub fn presentation_report(&self) -> serde_json::Value {
        self.telemetry.report()
    }
    pub fn generation(&self) -> u64 {
        self.epoch
    }
    pub fn reset(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.cached = None;
        self.last_position = None;
        self.last_submit = None;
        self.impacts = [None; 128];
        self.journal = super::attacks::Journal::default();
        self.drawn_serial = [0; 128];
        self.held = [false; 128];
        if self.error.take().is_some() {
            self.worker = None;
        }
    }
    pub fn stop(&mut self) {
        *self = Self::default();
    }
    pub fn record_attack(&mut self, pitch: u8, born: Instant, color: [f32; 4], velocity: f32) {
        if let Some(a) = self.journal.record(pitch, born, color, velocity) {
            self.impacts[usize::from(pitch)] = Some(Impact {
                born: a.born,
                color: a.color,
                velocity: a.velocity,
            });
        }
    }
    pub fn observe_position(&mut self, position: f64) {
        if self
            .last_position
            .is_some_and(|p| position < p - 0.1 || (position - p).abs() > 1.)
        {
            self.reset();
        }
        self.last_position = Some(position);
    }
    pub fn status(&self) -> String {
        if let Some(e) = &self.error {
            format!("Repli classique : {e}")
        } else if self.device.is_empty() {
            "Initialisation Vulkan".into()
        } else {
            format!(
                "{} · {}",
                self.device,
                if matches!(self.cached, Some((_, Cached::Dma(_)))) {
                    "DMA-BUF"
                } else {
                    "Cairo"
                }
            )
        }
    }
    pub fn ready(&self) -> bool {
        self.cached.is_some() && self.error.is_none()
    }
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }
    pub fn paint(&mut self, ctx: &Context, scene: Scene, stage: (f64, f64)) -> bool {
        if self.error.is_some() {
            return false;
        }
        let key = Key {
            width: scene.width,
            height: scene.height,
            prefs: scene.prefs,
            epoch: self.epoch,
        };
        if self.worker.is_none() {
            match Worker::start() {
                Ok(w) => self.worker = Some(w),
                Err(e) => {
                    self.error = Some(e);
                    return false;
                }
            }
        }
        let worker = self.worker.as_ref().unwrap();
        let result = worker.result.lock().ok().and_then(|mut r| r.take());
        if let Some(result) = result {
            match result {
                Ok(frame) if frame.key == key => {
                    self.device = frame.name;
                    self.render_profile.record(frame.elapsed);
                    self.last_metrics = Some((frame.stages, frame.cpu, key.width, key.height));
                    // Automatic resolution is hysteretic, not a per-frame
                    // oscillation. Fixed quality modes never change scale.
                    if key.prefs.quality == Quality::Auto {
                        let ms = frame.elapsed.as_secs_f64() * 1000.;
                        let mean = self.averaged_ms.map_or(ms, |old| old * 0.85 + ms * 0.15);
                        self.averaged_ms = Some(mean);
                        // Keep headroom for GTK and the compositor, rather
                        // than targeting a full 16.7ms GPU fence alone.
                        if mean > 14. {
                            self.slow_frames = self.slow_frames.saturating_add(1);
                            self.fast_frames = 0;
                        } else if mean < 8. {
                            self.fast_frames = self.fast_frames.saturating_add(1);
                            self.slow_frames = self.slow_frames.saturating_sub(1);
                        } else {
                            self.fast_frames = 0;
                            self.slow_frames = self.slow_frames.saturating_sub(1);
                        }
                        if self.slow_frames >= 8 {
                            self.resolution_scale = (self.resolution_scale * 0.85).max(0.35);
                            self.slow_frames = 0;
                            self.averaged_ms = None;
                        }
                        if self.fast_frames >= 120 {
                            self.resolution_scale = (self.resolution_scale * 1.05).min(1.);
                            self.fast_frames = 0;
                            self.averaged_ms = None;
                        }
                    }
                    match frame.output {
                        Rendered::Host(bytes) => match ImageSurface::create_for_data(
                            bytes,
                            cairo::Format::ARgb32,
                            key.width as i32,
                            key.height as i32,
                            (key.width * 4) as i32,
                        ) {
                            Ok(surface) => self.cached = Some((key, Cached::Host(surface))),
                            Err(e) => self.error = Some(e.to_string()),
                        },
                        Rendered::Dma(frame) => match super::presentation::import(frame) {
                            Ok(texture) => {
                                self.image_generation = self.image_generation.wrapping_add(1);
                                self.cached = Some((key, Cached::Dma(texture)));
                            }
                            Err(e) => {
                                eprintln!("Import DMA-BUF : {e}; repli Cairo");
                                self.dma_failed = true;
                                self.cached = None;
                            }
                        },
                    }
                }
                Ok(_) => {} // Outdated resolution or preference generation.
                Err(e) => {
                    self.error = Some(e);
                    self.cached = None;
                    return false;
                }
            }
        }
        let now = Instant::now();
        if self
            .last_submit
            .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(6))
        {
            match worker.sender.try_send(Request {
                key,
                scene,
                request_dma: self.snapshot_dma && !self.dma_failed,
            }) {
                Ok(()) => self.last_submit = Some(now),
                Err(mpsc::TrySendError::Full(_)) => {}
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.error = Some("Thread Vulkan arrêté".into());
                    self.cached = None;
                    return false;
                }
            }
        }
        let Some((cached, surface)) = &self.cached else {
            return false;
        };
        // A change of adaptive resolution alone can display the preceding
        // image for one frame; all other changes require a new matching frame.
        if cached.prefs != key.prefs || cached.epoch != key.epoch {
            return false;
        }
        if self.snapshot_active
            && self.snapshot_dma
            && let Cached::Dma(texture) = surface
        {
            // Clear the original opaque stage; the subclass inserts this
            // exact texture below the independently painted Cairo HUD.
            let _ = ctx.save();
            ctx.set_operator(cairo::Operator::Clear);
            ctx.rectangle(0., 0., stage.0, stage.1);
            let _ = ctx.fill();
            let _ = ctx.restore();
            self.presented = Some(texture.clone());
            return true;
        }
        // Explicit MCP captures may download a DMA texture; live snapshot
        // presentation never does so when negotiated Vulkan import works.
        let downloaded;
        let surface = match surface {
            Cached::Host(surface) => surface,
            Cached::Dma(texture) => {
                let mut bytes = vec![0u8; (cached.width * cached.height * 4) as usize];
                texture.download(&mut bytes, (cached.width * 4) as usize);
                downloaded = match ImageSurface::create_for_data(
                    bytes,
                    cairo::Format::ARgb32,
                    cached.width as i32,
                    cached.height as i32,
                    (cached.width * 4) as i32,
                ) {
                    Ok(s) => s,
                    Err(_) => return false,
                };
                &downloaded
            }
        };
        let _ = ctx.save();
        ctx.scale(
            stage.0 / f64::from(cached.width),
            stage.1 / f64::from(cached.height),
        );
        let ok = ctx
            .set_source_surface(surface, 0., 0.)
            .and_then(|_| ctx.paint())
            .is_ok();
        let _ = ctx.restore();
        ok
    }
}
