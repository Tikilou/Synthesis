// SPDX-License-Identifier: AGPL-3.0-only
use crate::{
    layout::Rect,
    midi::{Measure, ScoreTiming, TempoTimeline},
    notation::{self, MeasureAxis, MeasureDrawing, NotationIndex, SheetPalette, StaffGeometry},
    sheet_layout::{PlanSet, System},
    sheet_metrics,
};
use gtk4::cairo::{Context, Format, ImageSurface};
use std::cell::{Cell, OnceCell, RefCell};
use std::{collections::VecDeque, rc::Rc};

pub fn count_in_width(width: f64, remaining: f64, speed: f64) -> f64 {
    if !width.is_finite()
        || width <= 0.
        || !remaining.is_finite()
        || remaining <= 0.
        || !speed.is_finite()
    {
        return 0.;
    }
    let percent = (speed * 100.).round().max(1.);
    let micros = (remaining * 1_000_000.).trunc();
    let real_micros = (micros * 100. / percent).trunc();
    width * real_micros.clamp(0., 2_000_000.) / 2_000_000.
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub region: Rect,
    pub scale: f64,
    pub rows: usize,
    pub row_height: f64,
    pub mixed: bool,
    pub points: u8,
}

impl View {
    pub fn new(
        width: f64,
        top: f64,
        bottom: f64,
        mixed: bool,
        points: u8,
        staff_count: u32,
    ) -> Option<Self> {
        if !width.is_finite()
            || !top.is_finite()
            || !bottom.is_finite()
            || width < 200.0
            || bottom <= top
        {
            return None;
        }
        let available = bottom - top;
        let height_limit = if mixed {
            (available - 110.0).max(available * 0.5)
        } else {
            available
        };
        let nominal_height = notation::staff_height(staff_count);
        let scale = notation::sheet_scale(points).min(height_limit / nominal_height);
        let row_height = nominal_height * scale;
        let rows = if mixed {
            1
        } else {
            ((available / row_height).floor() as usize).clamp(1, 12)
        };
        let region = Rect {
            x: 0.0,
            y: top,
            w: width,
            h: if mixed { row_height } else { available },
        };
        Some(Self {
            region,
            scale,
            rows,
            row_height,
            mixed,
            points,
        })
    }

    pub fn bottom(self) -> f64 {
        self.region.y + self.region.h
    }

    fn available(self) -> f64 {
        (self.region.w / self.scale - 2.0 * sheet_metrics::system_margin()).max(1.0)
    }
}

/// Viewport position in system units, independent of zoom. Manual vertical
/// panning suspends automatic following when the highlighted row leaves view.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pan {
    top: f64,
    anchor: Option<f64>,
}
impl Default for Pan {
    fn default() -> Self {
        Self {
            top: 0.,
            anchor: Some(0.),
        }
    }
}
#[derive(Clone, Copy)]
struct PanSpan {
    start: f64,
    height: f64,
    max: f64,
}
impl Pan {
    fn follow_span(&mut self, span: PanSpan, visible: f64) {
        if let Some(anchor) = self.anchor {
            let anchor = anchor.clamp(-span.height + 0.000_001, (visible - 0.000_001).max(0.));
            self.top = (span.start - anchor).clamp(0., span.max);
        } else {
            self.top = self.top.clamp(0., span.max);
        }
    }
    fn drag_span(&mut self, span: PanSpan, visible: f64, delta: f64) {
        if !delta.is_finite() {
            return;
        }
        self.follow_span(span, visible);
        self.top = (self.top - delta).clamp(0., span.max);
        let relative = span.start - self.top;
        self.anchor = (relative < visible && relative + span.height > 0.).then_some(relative);
    }
    #[cfg(test)]
    fn follow(&mut self, active: usize, count: usize, visible: f64) {
        self.follow_span(
            PanSpan {
                start: active as f64,
                height: 1.,
                max: count.saturating_sub(1) as f64,
            },
            visible,
        );
    }
    #[cfg(test)]
    fn drag(&mut self, active: usize, count: usize, visible: f64, delta: f64) {
        self.drag_span(
            PanSpan {
                start: active as f64,
                height: 1.,
                max: count.saturating_sub(1) as f64,
            },
            visible,
            delta,
        );
    }
}

#[derive(Clone)]
struct Hit {
    number: usize,
    rect: Rect,
    // Global clip of the system, including the horizontal wipe.
    clip: Rect,
    scale: f64,
    vertical_scale: f64,
    geometry: StaffGeometry,
    axis: MeasureAxis,
    times: Option<crate::sheet_time::Intervals>,
}

impl Hit {
    fn measure_times(&self, tempo: &TempoTimeline) -> (f64, f64) {
        self.times.as_ref().map_or_else(
            || {
                (
                    tempo.seconds_at_tick(self.axis.start),
                    tempo.seconds_at_tick(self.axis.end),
                )
            },
            |t| (t.measure[0] as f64 / 1e6, t.measure[1] as f64 / 1e6),
        )
    }
    fn selected_seconds(&self, tempo: &TempoTimeline, x: f64) -> Option<f64> {
        if let Some(t) = &self.times {
            let i = self.axis.selected_slot(x)?;
            Some(t.divisions.get(i)?[0] as f64 / 1e6)
        } else {
            self.axis.selected_tick(x).map(|t| tempo.seconds_at_tick(t))
        }
    }
    fn active_slot(&self, at: f64, tick: f64) -> Option<usize> {
        if let Some(t) = &self.times {
            t.slot((at * 1e6).round() as i64)
        } else {
            self.axis
                .divisions
                .partition_point(|d| d.tick <= tick)
                .checked_sub(1)
        }
    }
}

struct Frame {
    view: View,
    hits: Vec<Hit>,
    split: Option<f64>,
}

fn intersection(a: Rect, b: Rect) -> Option<Rect> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let w = (a.x + a.w).min(b.x + b.w) - x;
    let h = (a.y + a.h).min(b.y + b.h) - y;
    (w > 0. && h > 0.).then_some(Rect { x, y, w, h })
}

// Cairo backing surface device scale is independent of its CTM.
fn device_scale(ctx: &Context) -> Option<(f64, f64)> {
    let (xx, xy) = ctx.user_to_device_distance(1., 0.).ok()?;
    let (yx, yy) = ctx.user_to_device_distance(0., 1.).ok()?;
    let (sx, sy) = ctx.target().device_scale();
    let d = (xx * sx, yy * sy);
    (xy.abs() < 1e-8
        && yx.abs() < 1e-8
        && d.0.is_finite()
        && d.1.is_finite()
        && d.0 > 0.
        && d.1 > 0.)
        .then_some(d)
}

/// Each cache entry owns the system bitmap AND the axis produced by
/// exactly that rendering. Neutral Cairo engraving is converted to A8 coverage.
/// Theme, highlight, cursor, bookmarks and flip remain dynamic.
/// Width, zoom, device resolution and layout/projection lifetime
/// invalidate the mask and its associated navigation geometry.
const RASTER_BYTES: usize = 16 * 1024 * 1024;
const RASTER_ROWS: usize = 8;
#[derive(Clone, Copy, PartialEq)]
struct RasterKey {
    row: usize,
    view: View,
    device: (f64, f64),
    font: bool,
}
struct RasterRow {
    surface: ImageSurface,
    hits: Vec<Hit>,
    bytes: usize,
}
/// Real CPU phases of the Cairo backend. Only a completed mask may
/// enter the LRU. The in-flight job owns its temporary memory.
enum RasterWork {
    Allocated(ImageSurface),
    Engraved(ImageSurface, Vec<Hit>),
    Ready(RasterRow),
}
impl RasterWork {
    fn allocate(key: RasterKey, height: f64) -> Option<Self> {
        let w = (key.view.region.w * key.device.0).ceil();
        let h = (height * key.device.1).ceil();
        if !(1. ..=16384.).contains(&w) || !(1. ..=16384.).contains(&h) {
            return None;
        }
        let stride = Format::ARgb32.stride_for_width(w as u32).ok()? as usize;
        let mask_stride = Format::A8.stride_for_width(w as u32).ok()? as usize;
        // Both buffers coexist during extraction. Bound their sum,
        // not just the individual allocations.
        if stride.checked_add(mask_stride)?.checked_mul(h as usize)? > RASTER_BYTES {
            return None;
        }
        let surface = ImageSurface::create(Format::ARgb32, w as i32, h as i32).ok()?;
        surface.set_device_scale(key.device.0, key.device.1);
        Some(Self::Allocated(surface))
    }
    fn step(self, key: RasterKey, draw: impl FnOnce(&Context) -> Vec<Hit>) -> Option<Self> {
        match self {
            Self::Allocated(surface) => {
                let ctx = Context::new(&surface).ok()?;
                let mut options = ctx.font_options().ok()?;
                options.set_antialias(gtk4::cairo::Antialias::Gray);
                ctx.set_font_options(&options);
                let hits = crate::sheet_blit::neutral_cache(&ctx, || draw(&ctx));
                ctx.status().ok()?;
                drop(ctx);
                Some(Self::Engraved(surface, hits))
            }
            Self::Engraved(mut surface, hits) => {
                let (w, h) = (surface.width(), surface.height());
                surface.flush();
                let mask_stride = Format::A8.stride_for_width(w as u32).ok()? as usize;
                let mut mask = vec![0; mask_stride.checked_mul(h as usize)?];
                {
                    let stride = surface.stride() as usize;
                    let pixels = surface.data().ok()?;
                    for (y, line) in pixels.chunks_exact(stride).enumerate() {
                        for (x, px) in line[..w as usize * 4].as_chunks::<4>().0.iter().enumerate()
                        {
                            let argb = u32::from_ne_bytes(*px);
                            mask[y * mask_stride + x] =
                                ((argb >> 24) as u8).saturating_sub(argb as u8);
                        }
                    }
                }
                drop(surface);
                let bytes = mask
                    .len()
                    .checked_add(hits.capacity().checked_mul(std::mem::size_of::<Hit>())?)?
                    .checked_add(
                        hits.iter()
                            .map(|h| {
                                (h.axis.divisions.len()
                                    + h.axis.engraving.as_ref().map_or(0, |d| d.len()))
                                    * std::mem::size_of::<crate::sheet_layout::PositionedDivision>()
                                    + h.times.as_ref().map_or(0, |t| {
                                        t.divisions.len() * std::mem::size_of::<[i64; 2]>()
                                    })
                            })
                            .sum::<usize>(),
                    )?;
                let surface =
                    ImageSurface::create_for_data(mask, Format::A8, w, h, mask_stride as i32)
                        .ok()?;
                surface.set_device_scale(key.device.0, key.device.1);
                Some(Self::Ready(RasterRow {
                    surface,
                    hits,
                    bytes,
                }))
            }
            ready @ Self::Ready(_) => Some(ready),
        }
    }
}

#[derive(Default)]
struct RasterCache {
    rows: VecDeque<(RasterKey, Rc<RasterRow>)>,
    bytes: usize,
    // Avoid retrying the same oversized speculative raster on every
    // frame. Visible rows can still fall back to the direct painter.
    rejected_prefetch: Option<RasterKey>,
    pending: Option<(RasterKey, RasterWork)>,
    #[cfg(test)]
    builds: usize,
}
impl RasterCache {
    fn contains(&self, key: RasterKey) -> bool {
        self.rows.iter().any(|(k, _)| *k == key)
    }
    fn get(&mut self, key: RasterKey) -> Option<Rc<RasterRow>> {
        let i = self.rows.iter().position(|(k, _)| *k == key)?;
        let entry = self.rows.remove(i)?;
        let row = Rc::clone(&entry.1);
        self.rows.push_back(entry);
        Some(row)
    }
    #[cfg(test)]
    fn put(&mut self, key: RasterKey, row: RasterRow) -> Rc<RasterRow> {
        self.put_protected(key, row, &[])
    }
    fn put_protected(
        &mut self,
        key: RasterKey,
        row: RasterRow,
        protected: &[usize],
    ) -> Rc<RasterRow> {
        let row = Rc::new(row);
        #[cfg(test)]
        {
            self.builds += 1;
        }
        if row.bytes <= RASTER_BYTES {
            while self.rows.len() >= RASTER_ROWS || self.bytes + row.bytes > RASTER_BYTES {
                let Some(i) = self
                    .rows
                    .iter()
                    .position(|(k, _)| !protected.contains(&k.row))
                else {
                    return row;
                };
                let (_, old) = self.rows.remove(i).expect("existing row");
                self.bytes -= old.bytes;
            }
            self.bytes += row.bytes;
            self.rows.push_back((key, Rc::clone(&row)));
        }
        row
    }
    fn render(
        &mut self,
        key: RasterKey,
        height: f64,
        draw: impl FnOnce(&Context) -> Vec<Hit>,
    ) -> Option<Rc<RasterRow>> {
        self.render_protected(key, height, draw, &[])
    }
    fn render_protected(
        &mut self,
        key: RasterKey,
        height: f64,
        draw: impl FnOnce(&Context) -> Vec<Hit>,
        protected: &[usize],
    ) -> Option<Rc<RasterRow>> {
        if let Some(row) = self.get(key) {
            return Some(row);
        }
        // Promote a partly prepared row synchronously if it becomes
        // visible; discard a job for any other key before allocating.
        let work = self
            .pending
            .take()
            .filter(|(k, _)| *k == key)
            .map(|(_, w)| w);
        let work = match work {
            Some(w) => w,
            None => RasterWork::allocate(key, height)?,
        };
        let work = match work {
            w @ RasterWork::Allocated(_) => w.step(key, draw)?,
            w => w,
        };
        let work = work.step(key, |_| unreachable!("already engraved"))?;
        let RasterWork::Ready(row) = work else {
            return None;
        };
        Some(self.put_protected(key, row, protected))
    }
    fn prefetch(
        &mut self,
        key: RasterKey,
        height: f64,
        draw: impl FnOnce(&Context) -> Vec<Hit>,
        protected: &[usize],
    ) {
        if self.contains(key) || self.rejected_prefetch == Some(key) {
            self.pending = None;
            return;
        }
        let next = match self.pending.take().filter(|(k, _)| *k == key) {
            None => RasterWork::allocate(key, height),
            Some((_, RasterWork::Ready(row))) => {
                let _ = self.put_protected(key, row, protected);
                self.rejected_prefetch = (!self.contains(key)).then_some(key);
                return;
            }
            Some((_, work)) => work.step(key, draw),
        };
        if let Some(work) = next {
            self.pending = Some((key, work));
        } else {
            self.rejected_prefetch = Some(key);
        }
    }
}

#[derive(Clone, Copy)]
enum Annotation {
    Bookmark,
    LoopStart,
    LoopEnd,
}

/// Use the same measure/division intervals as the last real paint.
/// Native tolerance is three microseconds at measure edges; division
/// positions use raster boundaries, not interpolated notehead positions.
fn annotation_geometry(
    frame: &Frame,
    tempo: &TempoTimeline,
    at: f64,
    kind: Annotation,
) -> Option<((usize, usize), Rect)> {
    if !at.is_finite() {
        return None;
    }
    let end = matches!(kind, Annotation::LoopEnd);
    let query = if end { (at - 1e-6).max(0.) } else { at + 1e-6 };
    let tick = tempo.tick_at_seconds(query);
    let i = frame
        .hits
        .partition_point(|h| h.measure_times(tempo).1 <= query);
    let hit = frame.hits.get(i)?;
    let (start, stop) = hit.measure_times(tempo);
    if query < start || query >= stop {
        return None;
    }
    let scale = hit.scale;
    let width = (crate::sheet_metrics::LOGICAL_EM / 8.).max(1.) * scale;
    let at_measure_edge = if end {
        (stop - at).abs() <= 3e-6
    } else {
        (start - at).abs() <= 3e-6
    };
    let (slot, x) = if at_measure_edge {
        (
            usize::MAX,
            if end {
                hit.rect.x + hit.rect.w - width
            } else {
                hit.rect.x
            },
        )
    } else {
        let j = hit.active_slot(query, tick)?;
        let d = hit.axis.divisions.get(j)?;
        (
            j,
            match kind {
                Annotation::Bookmark => hit.rect.x + d.left * scale - width,
                Annotation::LoopStart => hit.rect.x + d.left * scale - 2. * width,
                Annotation::LoopEnd => hit.rect.x + d.right * scale + width,
            },
        )
    };
    let y = hit.rect.y + hit.vertical_scale;
    let h = (hit.rect.h - 5. * hit.vertical_scale).max(1.);
    intersection(Rect { x, y, w: width, h }, hit.clip).map(|r| ((i, slot), r))
}

/// Stable song marker sources. User bookmarks are supplied separately,
/// already sorted and live-editable. Source order of equal timestamps is
/// retained by category when passed to paint_annotations.
#[derive(Default)]
pub struct MarkerTimes {
    pub midi: Vec<f64>,
    pub keys: Vec<f64>,
    pub metadata: Vec<f64>,
}
impl MarkerTimes {
    pub fn new(
        song: &crate::midi::Song,
        metadata: &[crate::synthesia_metadata::TimedNamedBookmark],
    ) -> Self {
        fn sorted(values: impl Iterator<Item = f64>) -> Vec<f64> {
            let mut times = values
                .filter(|t| t.is_finite() && *t >= 0.)
                .collect::<Vec<_>>();
            times.sort_by(f64::total_cmp);
            times
        }
        Self {
            midi: sorted(
                song.metadata
                    .iter()
                    .flat_map(|t| t.marker_events.iter())
                    .map(|m| m.at),
            ),
            keys: sorted(
                song.metadata
                    .iter()
                    .flat_map(|t| t.key_signatures.iter())
                    .map(|m| m.at),
            ),
            metadata: sorted(metadata.iter().map(|m| m.at)),
        }
    }
}

/// Both bounds are inclusive to preserve the native edge tolerance.
pub fn visible_markers(times: &[f64], range: (f64, f64)) -> &[f64] {
    let first = times.partition_point(|&t| t < range.0);
    let last = times.partition_point(|&t| t <= range.1);
    &times[first.min(last)..last]
}

struct Layout {
    available: f64,
    raster_em: i32,
    systems: Vec<System>,
    raster: RefCell<RasterCache>,
    flip_from: Cell<Option<usize>>,
    geometries: Vec<StaffGeometry>,
    // Cumulative heights in nominal row units, including terminal end.
    offsets: Vec<f64>,
}
impl Layout {
    fn new(available: f64, plans: &PlanSet, count: u32, raster_em: i32) -> Self {
        let systems = plans.systems(available);
        let geometries = plans
            .geometries(&systems, count)
            .into_iter()
            .map(|g| g.rasterized(raster_em))
            .collect::<Vec<_>>();
        let mut offsets = Vec::with_capacity(systems.len() + 1);
        let mut top = 0.;
        offsets.push(top);
        let nominal = notation::staff_height(count);
        for g in &geometries {
            top += g.height / nominal;
            offsets.push(top);
        }
        Self {
            available,
            raster_em,
            systems,
            raster: RefCell::new(RasterCache::default()),
            flip_from: Cell::new(None),
            geometries,
            offsets,
        }
    }
    fn row(&self, row: usize, view: View, plans: &PlanSet) -> RowGeometry {
        let system = &self.systems[row];
        let mut geometry = self.geometries[row];
        let mut scale = if view.mixed {
            view.scale.min(view.row_height / geometry.height)
        } else {
            view.scale
        };
        // Recompute the native vertical integer origins at the actual
        // smaller raster em of a row fitted into the mixed viewport.
        if view.mixed && scale < view.scale {
            let em = (f64::from(self.raster_em) * scale / view.scale)
                .round()
                .max(1.) as i32;
            geometry = geometry.rasterized(em);
            scale = view.scale.min(view.row_height / geometry.height);
        }
        let native = system.native_divisions > 0;
        let available = if native {
            self.available * view.scale / scale
        } else {
            self.available
        };
        let last = row + 1 == self.systems.len();
        let (available, fit) = if native {
            plans.native_row_fit(system, available, last)
        } else {
            (available, 1.)
        };
        let horizontal = scale * fit;
        let width_scale = if native { horizontal } else { view.scale };
        let margin = sheet_metrics::system_margin() * view.scale;
        let width = margin
            + system
                .measures
                .clone()
                .map(|n| plans.cell_width(n, system, available, last) * width_scale)
                .sum::<f64>();
        RowGeometry {
            geometry,
            scale,
            horizontal,
            width_scale,
            available,
            signed_spacing: native && fit == 1. && system.extra(available, last) < 0.,
            last,
            margin,
            width,
        }
    }
    fn span(&self, active: usize, visible: f64) -> PanSpan {
        let start = self.offsets[active];
        let end = self.offsets[active + 1];
        let last = self.offsets[self.systems.len() - 1];
        PanSpan {
            start,
            height: end - start,
            max: last.max(self.offsets[self.systems.len()] - visible),
        }
    }
}

#[derive(Clone, Copy)]
struct RowGeometry {
    geometry: StaffGeometry,
    scale: f64,
    horizontal: f64,
    width_scale: f64,
    available: f64,
    signed_spacing: bool,
    last: bool,
    margin: f64,
    width: f64,
}
impl RowGeometry {
    fn height(self) -> f64 {
        self.geometry.height * self.scale
    }
}

/// Move the existing cache out during an offscreen capture, without
/// cloning measure geometry or allowing screenshot dimensions to leak
/// into the live hit map.
pub struct CaptureState {
    layout: Option<Layout>,
    frame: Option<Frame>,
    pan: Pan,
    capture_flip: Option<(f64, usize)>,
    capturing: bool,
}

struct Projection {
    score: ScoreTiming,
    index: NotationIndex,
    plans: OnceCell<PlanSet>,
}

pub struct Sheet {
    measures: Vec<Measure>,
    key_samples: std::rc::Rc<[(u64, u64)]>,
    plans: OnceCell<PlanSet>,
    index: OnceCell<NotationIndex>,
    quantized: OnceCell<Option<ScoreTiming>>,
    tempo: OnceCell<TempoTimeline>,
    source_times: OnceCell<Option<crate::sheet_time::SourceTimes>>,
    markers: OnceCell<MarkerTimes>,
    layout: RefCell<Option<Layout>>,
    frame: RefCell<Option<Frame>>,
    projection: RefCell<Option<Projection>>,
    assignment_revision: Cell<Option<u64>>,
    pan: Cell<Pan>,
    capture_flip: Cell<Option<(f64, usize)>>,
    capturing: Cell<bool>,
}

impl Sheet {
    pub fn for_score(score: &ScoreTiming, transport_measures: Vec<Measure>) -> Option<Self> {
        if let Some(grid) = crate::sheet_rhythm::native_grid(score) {
            let mut sheet = Self::new(grid.measures)?;
            sheet.key_samples = grid.key_samples.into();
            Some(sheet)
        } else {
            Self::new(transport_measures)
        }
    }

    pub fn new(measures: Vec<Measure>) -> Option<Self> {
        if measures.is_empty() {
            return None;
        }
        Some(Self {
            measures,
            key_samples: std::rc::Rc::from([]),
            plans: OnceCell::new(),
            index: OnceCell::new(),
            quantized: OnceCell::new(),
            tempo: OnceCell::new(),
            source_times: OnceCell::new(),
            markers: OnceCell::new(),
            layout: RefCell::new(None),
            frame: RefCell::new(None),
            projection: RefCell::new(None),
            assignment_revision: Cell::new(None),
            pan: Cell::new(Pan::default()),
            capture_flip: Cell::new(None),
            capturing: Cell::new(false),
        })
    }

    fn tempo(&self, score: &ScoreTiming) -> &TempoTimeline {
        self.tempo.get_or_init(|| TempoTimeline::new(score))
    }
    pub fn markers(
        &self,
        song: &crate::midi::Song,
        metadata: &[crate::synthesia_metadata::TimedNamedBookmark],
    ) -> &MarkerTimes {
        self.markers
            .get_or_init(|| MarkerTimes::new(song, metadata))
    }
    pub fn visible_time_range(&self, score: &ScoreTiming, view: View) -> Option<(f64, f64)> {
        let frame = self.frame.borrow();
        let frame = frame.as_ref().filter(|f| f.view == view)?;
        let tempo = self.tempo(score);
        Some((
            frame.hits.first()?.measure_times(tempo).0 - 3e-6,
            frame.hits.last()?.measure_times(tempo).1 + 3e-6,
        ))
    }
    /// The score is projected lazily and only if a note changes. Keep
    /// the source tempo and NoteOn identities intact for transport and roles.
    fn base_score<'a>(&'a self, score: &'a ScoreTiming) -> &'a ScoreTiming {
        self.quantized
            .get_or_init(|| crate::sheet_rhythm::quantized_score(score, &self.measures))
            .as_ref()
            .unwrap_or(score)
    }
    fn base_index(&self, score: &ScoreTiming) -> &NotationIndex {
        self.index.get_or_init(|| {
            let projected = self.base_score(score);
            let mut index = NotationIndex::new(projected);
            index.key_samples = self.key_samples.clone();
            index.prepare_native(projected, &self.measures);
            index
        })
    }
    fn base_plans(&self, score: &ScoreTiming) -> &PlanSet {
        self.plans.get_or_init(|| {
            PlanSet::new(
                self.base_score(score),
                &self.measures,
                self.base_index(score),
            )
        })
    }

    pub fn begin_capture(&self) -> CaptureState {
        let layout = self.layout.borrow_mut().take();
        let seed = layout
            .as_ref()
            .and_then(|l| l.flip_from.get().map(|row| (l.available, row)));
        CaptureState {
            layout,
            frame: self.frame.borrow_mut().take(),
            pan: self.pan.get(),
            capture_flip: self.capture_flip.replace(seed),
            capturing: self.capturing.replace(true),
        }
    }
    pub fn end_capture(&self, state: CaptureState) {
        *self.layout.borrow_mut() = state.layout;
        *self.frame.borrow_mut() = state.frame;
        self.pan.set(state.pan);
        self.capture_flip.set(state.capture_flip);
        self.capturing.set(state.capturing);
    }

    /// Rebuild once after a successfully persisted edit, not on each frame.
    pub fn sync_assignments(
        &self,
        score: &ScoreTiming,
        song: &crate::midi::Song,
        parts: &crate::parts::Assignments,
        native_times: Option<&crate::midi::NativeSourceTimes>,
    ) {
        let revision = parts.revision();
        if self.assignment_revision.get() == Some(revision) {
            return;
        }
        let mut projected = self.projection.borrow_mut();
        if parts.has_notation_edits() {
            let source = self.base_index(score);
            let score = crate::sheet_staff::project(
                self.base_score(score),
                song,
                parts,
                native_times,
                |tick| {
                    let i = self
                        .measures
                        .partition_point(|m| m.ticks.is_some_and(|b| b.0 <= tick))
                        .saturating_sub(1);
                    let start = self
                        .measures
                        .get(i)
                        .and_then(|m| m.ticks)
                        .map_or_else(|| score.measure_bounds(tick).0, |b| b.0);
                    source.measure_key(start)
                },
            );
            let mut index = NotationIndex::new(&score);
            // The source key remains authoritative if other tracks are hidden.
            index.keys = source.keys.clone();
            index.key_samples = source.key_samples.clone();
            index.native_midi = source.native_midi;
            index.prepare_native(&score, &self.measures);
            *projected = Some(Projection {
                score,
                index,
                plans: OnceCell::new(),
            });
        } else {
            *projected = None;
        }
        self.assignment_revision.set(Some(revision));
        *self.layout.borrow_mut() = None;
        *self.frame.borrow_mut() = None;
        self.pan.set(Pan::default());
        self.capture_flip.set(None);
    }

    pub fn view(
        &self,
        score: &ScoreTiming,
        width: f64,
        top: f64,
        bottom: f64,
        mixed: bool,
        points: u8,
    ) -> Option<View> {
        let p = self.projection.borrow();
        if p.as_ref().is_some_and(|p| p.score.notes.is_empty()) {
            return None;
        }
        View::new(
            width,
            top,
            bottom,
            mixed,
            points,
            p.as_ref().map_or_else(
                || self.base_index(score).staff_count,
                |p| p.index.staff_count,
            ),
        )
    }

    fn active(&self, seconds: f64) -> usize {
        self.measures
            .partition_point(|m| m.start <= seconds)
            .saturating_sub(1)
            .min(self.measures.len() - 1)
    }

    fn visible_systems(view: View) -> f64 {
        (view.region.h / view.row_height).clamp(1., 12.)
    }

    /// Pan only in the full notation view, using the same layout as paint.
    /// A stale geometry must not be used for navigation after a resize.
    pub fn pan_by(&self, view: View, seconds: f64, delta_y: f64) -> bool {
        if view.mixed || !delta_y.is_finite() || delta_y == 0. {
            return false;
        }
        let cache = self.layout.borrow();
        let Some(layout) = cache.as_ref().filter(|l| l.available == view.available()) else {
            return false;
        };
        let active = layout
            .systems
            .partition_point(|s| s.measures.end <= self.active(seconds));
        let mut pan = self.pan.get();
        let visible = Self::visible_systems(view);
        pan.drag_span(
            layout.span(active, visible),
            visible,
            delta_y / view.row_height,
        );
        if pan == self.pan.get() {
            return false;
        }
        self.pan.set(pan);
        *self.frame.borrow_mut() = None;
        true
    }

    /// A click explicitly navigates to the selected row, resuming follow.
    pub fn resume_at(&self, view: View, seconds: f64) {
        if view.mixed {
            self.reset_flip();
            return;
        }
        let cache = self.layout.borrow();
        let Some(layout) = cache.as_ref().filter(|l| l.available == view.available()) else {
            return;
        };
        let active = layout
            .systems
            .partition_point(|s| s.measures.end <= self.active(seconds));
        let mut pan = self.pan.get();
        let relative = layout.offsets[active] - pan.top;
        pan.anchor = Some(
            if relative >= 0. && relative < Self::visible_systems(view) {
                relative
            } else {
                0.
            },
        );
        self.pan.set(pan);
    }

    /// A transport discontinuity must not reuse a stale predecessor.
    pub fn reset_flip(&self) {
        if let Some(l) = self.layout.borrow().as_ref() {
            l.flip_from.set(None);
            l.raster.borrow_mut().pending = None;
        }
        self.capture_flip.set(None);
    }

    pub fn paint(
        &self,
        ctx: &Context,
        score: &ScoreTiming,
        view: View,
        seconds: f64,
        palette: SheetPalette,
    ) {
        let source_times = if self.key_samples.is_empty() {
            None
        } else {
            self.source_times
                .get_or_init(|| crate::sheet_time::SourceTimes::new(score))
                .as_ref()
        };
        let projected = self.projection.borrow();
        let (score, index, plans) = if let Some(p) = projected.as_ref() {
            (
                &p.score,
                &p.index,
                p.plans
                    .get_or_init(|| PlanSet::new(&p.score, &self.measures, &p.index)),
            )
        } else {
            (
                self.base_score(score),
                self.base_index(score),
                self.base_plans(score),
            )
        };
        let mut active = self.active(seconds);
        let tick = self.tempo(score).tick_at_seconds(seconds);
        let available = view.available();
        let device = device_scale(ctx);
        let em = (sheet_metrics::LOGICAL_EM * view.scale * device.map_or(1., |d| d.1))
            .round()
            .clamp(1., 4096.) as i32;
        let mut cached = self.layout.borrow_mut();
        if cached
            .as_ref()
            .is_none_or(|l| l.available != available || l.raster_em != em)
        {
            let next = Layout::new(available, plans, index.staff_count, em);
            if let Some((width, row)) = self
                .capture_flip
                .take()
                .filter(|(width, row)| *width == available && *row < next.systems.len())
            {
                debug_assert_eq!(width, available);
                next.flip_from.set(Some(row));
            }
            *cached = Some(next);
        }
        let layout = cached.as_ref().expect("layout initialized");
        let mut active_system = layout.systems.partition_point(|s| s.measures.end <= active);
        // Use a strict start < time boundary. Preserve the outgoing
        // row at the exact boundary during continuous playback; direct
        // seeks still navigate to the explicitly selected measure.
        if view.mixed
            && active_system > 0
            && layout.flip_from.get() == Some(active_system - 1)
            && active == layout.systems[active_system].measures.start
            && (seconds * 1e6).trunc() == (self.measures[active].start * 1e6).trunc()
            && layout.systems[active_system - 1].native_divisions > 0
            && layout.systems[active_system].native_divisions > 0
        {
            active_system -= 1;
            active = layout.systems[active_system].measures.end - 1;
        }
        let visible = Self::visible_systems(view);
        let r = view.region;
        let mut rows = Vec::new();
        let mut split = None;
        if view.mixed {
            self.pan.set(Pan::default());
            let system = &layout.systems[active_system];
            let bounds = (
                self.measures[system.measures.start].start,
                self.measures[system.measures.end - 1].end,
            );
            // Only MIDI rendering uses this system geometry.
            // Keep explicit MusicXML staff layouts on their separate path.
            let native = system.native_divisions > 0;
            let flip = native
                .then(|| {
                    crate::sheet_flip::transition(
                        active_system,
                        layout.systems.len(),
                        seconds,
                        bounds,
                        r.w,
                        layout.flip_from.get(),
                        |row| layout.row(row, view, plans).width,
                    )
                })
                .flatten();
            let cut = flip.map(|f| f.split().clamp(0., r.w));
            let mut left = active_system;
            let mut right = None;
            match flip {
                Some(crate::sheet_flip::Flip::Outgoing { next, split: at })
                    if layout.systems[next].native_divisions > 0 =>
                {
                    layout.flip_from.set(Some(active_system));
                    left = next;
                    right = Some(active_system);
                    split = Some(at);
                }
                Some(crate::sheet_flip::Flip::Incoming {
                    previous,
                    split: at,
                }) if layout.systems[previous].native_divisions > 0 => {
                    right = Some(previous);
                    split = Some(at);
                }
                _ => {
                    layout.flip_from.set(None);
                }
            }
            let mut add = |row: usize, x: f64, w: f64| {
                if w <= 0. {
                    return;
                }
                let g = layout.row(row, view, plans);
                let y = if layout.systems[row].native_divisions > 0 {
                    r.y + (r.h - g.height()).max(0.) * 0.5
                } else {
                    r.y
                };
                rows.push((
                    row,
                    g,
                    y,
                    Rect {
                        x: r.x + x,
                        y: r.y,
                        w,
                        h: r.h,
                    },
                ));
            };
            if let (Some(right), Some(cut)) = (right, cut) {
                add(left, 0., cut);
                add(right, cut, r.w - cut);
            } else {
                add(active_system, 0., r.w);
            }
        } else {
            layout.flip_from.set(None);
            let mut pan = self.pan.get();
            pan.follow_span(layout.span(active_system, visible), visible);
            self.pan.set(pan);
            let top = pan.top;
            let first = layout
                .offsets
                .partition_point(|&p| p <= top)
                .saturating_sub(1)
                .min(layout.systems.len() - 1);
            let end = layout
                .offsets
                .partition_point(|&p| p < top + visible)
                .min(layout.systems.len());
            for row in first..end {
                let g = layout.row(row, view, plans);
                let y = r.y + (layout.offsets[row] - top) * view.row_height;
                rows.push((row, g, y, r));
            }
        }
        let mut hits = Vec::new();
        let _ = ctx.save();
        ctx.rectangle(r.x, r.y, r.w, r.h);
        ctx.clip();
        crate::rect(ctx, r.x, r.y, r.w, r.h, palette.paper);
        let draw = |target: &Context,
                    row: usize,
                    g: RowGeometry,
                    palette: SheetPalette,
                    highlighted: bool| {
            let system = &layout.systems[row];
            let active_cell = system.measures.contains(&active).then_some(active);
            let mut row_hits = Vec::new();
            // The native renderer draws the five lines once over the entire
            // system, before any division. Do the same on the empty neutral
            // cache; direct / compressed / mixed legacy rows retain Cairo.
            let staff_prepainted = if !highlighted
                && system.native_divisions > 0
                && system
                    .measures
                    .clone()
                    .all(|n| plans.header(n, n == system.measures.start).is_some())
            {
                let _ = target.save();
                target.scale(g.horizontal, g.scale);
                crate::source(target, palette.lines);
                let baselines = (1..=index.staff_count)
                    .map(|staff| g.geometry.bottom(staff))
                    .collect::<Vec<_>>();
                let ok = crate::sheet_blit::staff(
                    target,
                    g.margin / g.horizontal,
                    g.width / g.horizontal,
                    &baselines,
                );
                let _ = target.restore();
                ok
            } else {
                false
            };
            let mut x = g.margin;
            for number in system.measures.clone() {
                let plan = plans.plan(number, score, &self.measures, index);
                let w = plans.cell_width(number, system, g.available, g.last) * g.width_scale;
                let cell = Rect {
                    x,
                    y: 0.,
                    w,
                    h: g.height(),
                };
                let _ = target.save();
                target.translate(x, 0.);
                target.scale(g.horizontal, g.scale);
                let axis = notation::draw_sheet_measure(
                    target,
                    score,
                    index,
                    MeasureDrawing {
                        x: 0.,
                        y: 0.,
                        width: w / g.horizontal,
                        scale: 1.,
                        bounds: plan.bounds,
                        active_tick: None,
                        highlighted: highlighted && active_cell == Some(number),
                        raster: device.and_then(|(dx, dy)| {
                            notation::RasterProjection::new(
                                x / g.horizontal,
                                (32. * g.horizontal * dx).round().clamp(1., 4096.) as i32,
                                (32. * g.scale * dy).round().clamp(1., 4096.) as i32,
                            )
                            .map(|r| r.with_system_margin(g.margin / g.horizontal))
                        }),
                        number: number + 1,
                        palette,
                        diagnostic: false,
                        plan: Some(&plan),
                        geometry: Some(g.geometry),
                        native_rests: plan.native_rests.as_deref(),
                        header: plans.header(number, number == system.measures.start),
                        staff_prepainted,
                        signed_spacing: g.signed_spacing,
                        native_right_edge: number + 1 == system.measures.end
                            || plans.header(number + 1, false).is_none(),
                    },
                );
                let _ = target.restore();
                let times = source_times.filter(|_| plan.native_body).and_then(|t| {
                    t.intervals(
                        score,
                        &self.measures[number],
                        row,
                        number - system.measures.start,
                        &axis.divisions,
                    )
                });
                row_hits.push(Hit {
                    times,
                    number,
                    rect: cell,
                    clip: cell,
                    scale: g.horizontal,
                    vertical_scale: g.scale,
                    geometry: g.geometry,
                    axis,
                });
                x += w;
            }
            if staff_prepainted && index.staff_count == 2 {
                let _ = target.save();
                target.scale(g.horizontal, g.scale);
                crate::source(target, palette.ink);
                crate::sheet_font::paint_brace(
                    target,
                    g.margin / g.horizontal,
                    g.geometry.bottom(1),
                    g.geometry.bottom(2),
                );
                let _ = target.restore();
            }
            row_hits
        };
        // A8 can tint the same glyph coverage for every active
        // measure and theme. For nonuniform ink or translucent
        // palettes, preserve the direct renderer.
        let cache_key = |row: usize| {
            device
                .filter(|_| {
                    layout.systems[row].native_divisions > 0
                        && palette.paper.a == 1.
                        && palette.active.a == 1.
                        && palette.ink == palette.lines
                        && palette.ink.a == 1.
                })
                .map(|device| RasterKey {
                    row,
                    view,
                    device,
                    font: crate::music_font::bravura_registered(),
                })
        };
        let white = crate::Color::rgba(1., 1., 1., 1.);
        let black = crate::Color::rgba(0., 0., 0., 1.);
        let neutral = SheetPalette {
            paper: white,
            active: white,
            ink: black,
            lines: black,
            division: black,
        };
        let protected: Vec<_> = rows.iter().map(|r| r.0).collect();
        let mut visible_cached = true;
        for (row, g, y, clip) in rows {
            let system = &layout.systems[row];
            let active_cell = system.measures.contains(&active).then_some(active);
            let _ = ctx.save();
            ctx.rectangle(clip.x, clip.y, clip.w, clip.h);
            ctx.clip();
            let key = cache_key(row);
            visible_cached &= key.is_some_and(|k| layout.raster.borrow().contains(k));
            let cached_row = key.and_then(|key| {
                layout
                    .raster
                    .borrow_mut()
                    .render(key, g.height(), |c| draw(c, row, g, neutral, false))
            });
            let row_hits = if let Some(image) = cached_row {
                if let Some(h) = image.hits.iter().find(|h| active_cell == Some(h.number)) {
                    let c = h.rect;
                    crate::rect(ctx, r.x + c.x, y + c.y, c.w, c.h, palette.active);
                }
                crate::source(ctx, palette.ink);
                let _ = ctx.mask_surface(&image.surface, r.x, y);
                image.hits.clone()
            } else {
                ctx.translate(r.x, y);
                let h = draw(ctx, row, g, palette, true);
                ctx.translate(-r.x, -y);
                h
            };
            for mut h in row_hits {
                h.rect.x += r.x;
                h.rect.y += y;
                h.clip = clip;
                if intersection(h.rect, clip).is_none() {
                    continue;
                }
                if active_cell == Some(h.number) {
                    let _ = ctx.save();
                    ctx.rectangle(h.rect.x, h.rect.y, h.rect.w, h.rect.h);
                    ctx.clip();
                    ctx.translate(h.rect.x, h.rect.y);
                    ctx.scale(h.scale, h.vertical_scale);
                    notation::draw_sheet_cursor(
                        ctx,
                        &h.axis,
                        tick,
                        0.,
                        g.geometry,
                        index.staff_count,
                        plans
                            .header(h.number, h.number == system.measures.start)
                            .is_some(),
                        false,
                        palette.division,
                    );
                    let _ = ctx.restore();
                }
                hits.push(h);
            }
            let _ = ctx.restore();
        }
        let _ = ctx.restore();
        hits.sort_unstable_by_key(|h| h.number);
        *self.frame.borrow_mut() = Some(Frame { view, hits, split });
        // Limit background preparation to one row per frame.
        // In Cairo an A8 image has no separate GPU upload
        // phase. Prepare at most one *future* row only after all visible
        // rows were cache hits, and never evict a displayed row for it.
        // Capture is isolated and must not perform speculative work.
        let next = protected.iter().copied().max().unwrap_or(active_system) + 1;
        let speculative_key = (view.mixed && !self.capturing.get() && next < layout.systems.len())
            .then(|| cache_key(next))
            .flatten();
        {
            let mut raster = layout.raster.borrow_mut();
            if raster
                .pending
                .as_ref()
                .is_some_and(|(k, _)| Some(*k) != speculative_key)
            {
                raster.pending = None;
            }
        }
        if visible_cached && let Some(key) = speculative_key {
            let g = layout.row(next, view, plans);
            layout.raster.borrow_mut().prefetch(
                key,
                g.height(),
                |c| draw(c, next, g, neutral, false),
                &protected,
            );
        }
    }

    /// Draw the page-fold texture over the split after both systems and
    /// annotations. The wipe remains active without the texture.
    pub fn paint_flip(&self, ctx: &Context, view: View, texture: Option<&ImageSurface>) {
        let frame = self.frame.borrow();
        let Some(split) = frame
            .as_ref()
            .filter(|f| f.view == view)
            .and_then(|f| f.split)
        else {
            return;
        };
        let Some(texture) = texture.filter(|s| s.width() > 0 && s.height() > 0) else {
            return;
        };
        let r = view.region;
        let _ = ctx.save();
        ctx.rectangle(r.x, r.y, r.w, r.h);
        ctx.clip();
        ctx.translate(r.x + split - crate::sheet_flip::WIDTH * 0.5, r.y);
        ctx.scale(
            crate::sheet_flip::WIDTH / f64::from(texture.width()),
            r.h / f64::from(texture.height()),
        );
        if ctx.set_source_surface(texture, 0., 0.).is_ok() {
            let _ = ctx.paint();
        }
        let _ = ctx.restore();
    }

    /// Paint dynamic held notes only in actually visible native measures.
    /// The score identity survives quantization and part projection.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_user_notes(
        &self,
        ctx: &Context,
        score: &ScoreTiming,
        view: View,
        seconds: f64,
        notes: &crate::sheet_user_notes::UserNotes,
        matched: crate::Color,
        unknown: crate::Color,
    ) {
        if notes.is_empty() {
            return;
        }
        let frame = self.frame.borrow();
        let Some(frame) = frame.as_ref().filter(|f| f.view == view) else {
            return;
        };
        let projected = self.projection.borrow();
        let (score, index, plans) = if let Some(p) = projected.as_ref() {
            (
                &p.score,
                &p.index,
                p.plans
                    .get_or_init(|| PlanSet::new(&p.score, &self.measures, &p.index)),
            )
        } else {
            (
                self.base_score(score),
                self.base_index(score),
                self.base_plans(score),
            )
        };
        let active = self.active(seconds);
        let tick = self.tempo(score).tick_at_seconds(seconds);
        for h in &frame.hits {
            let Some(clip) = intersection(h.rect, h.clip) else {
                continue;
            };
            let Some(clip) = intersection(clip, view.region) else {
                continue;
            };
            let mask = if index.staff_count == 2 {
                3
            } else if plans.header(h.number, false).is_some_and(|header| {
                header.symbols.clefs[0] == Some(crate::sheet_header::Clef::Bass)
            }) {
                2
            } else {
                1
            };
            let plan = plans.plan(h.number, score, &self.measures, index);
            let _ = ctx.save();
            ctx.rectangle(clip.x, clip.y, clip.w, clip.h);
            ctx.clip();
            ctx.translate(h.rect.x, h.rect.y);
            ctx.scale(h.scale, h.vertical_scale);
            notation::draw_user_notes(
                ctx,
                score,
                index,
                &plan,
                &h.axis,
                h.geometry,
                (h.number == active)
                    .then(|| h.active_slot(seconds, tick))
                    .flatten(),
                mask,
                notes,
                matched,
                unknown,
            );
            let _ = ctx.restore();
        }
    }

    pub fn paint_annotations(
        &self,
        ctx: &Context,
        score: &ScoreTiming,
        view: View,
        markers: &[(f64, crate::Color)],
        loop_region: Option<(f64, f64, crate::Color)>,
    ) {
        let frame = self.frame.borrow();
        let Some(frame) = frame.as_ref().filter(|f| f.view == view) else {
            return;
        };
        let (Some(first), Some(last)) = (frame.hits.first(), frame.hits.last()) else {
            return;
        };
        let tempo = self.tempo(score);
        let start = first.measure_times(tempo).0 - 3e-6;
        let end = last.measure_times(tempo).1 + 3e-6;
        let mut slots = std::collections::BTreeMap::new();
        for &(at, color) in markers {
            if at < start || at > end {
                continue;
            }
            if let Some((key, rect)) = annotation_geometry(frame, tempo, at, Annotation::Bookmark) {
                let entry = slots.entry(key).or_insert((at, color, rect));
                if at < entry.0 {
                    *entry = (at, color, rect);
                }
            }
        }
        let _ = ctx.save();
        let r = view.region;
        ctx.rectangle(r.x, r.y, r.w, r.h);
        ctx.clip();
        for (_, color, r) in slots.into_values() {
            crate::rect(
                ctx,
                r.x,
                r.y,
                r.w,
                r.h,
                crate::Color {
                    a: 96. / 255.,
                    ..color
                },
            );
        }
        if let Some((a, b, color)) = loop_region {
            for (at, kind) in [(a, Annotation::LoopStart), (b, Annotation::LoopEnd)] {
                if let Some((_, r)) = annotation_geometry(frame, tempo, at, kind) {
                    crate::rect(
                        ctx,
                        r.x,
                        r.y,
                        r.w,
                        r.h,
                        crate::Color {
                            a: 64. / 255.,
                            ..color
                        },
                    );
                }
            }
        }
        let _ = ctx.restore();
    }

    /// Select the midpoint of the closest actual drawn division, with the
    /// native half-open measure interval and earlier-wins tie rule.
    pub fn seek_at(&self, score: &ScoreTiming, view: View, x: f64, y: f64) -> Option<f64> {
        let frame = self.frame.borrow();
        let frame = frame
            .as_ref()
            .filter(|f| f.view == view && view.region.hit(x, y))?;
        let hit = frame.hits.iter().find(|h| {
            h.clip.hit(x, y)
                && y >= h.rect.y
                && y < h.rect.y + h.rect.h
                && h.axis
                    .contains_raster_x((x - h.rect.x) / h.scale, h.rect.w / h.scale)
                    .unwrap_or_else(|| h.rect.hit(x, y))
        })?;
        let local_x = (x - hit.rect.x) / hit.scale;
        hit.selected_seconds(self.tempo(score), local_x)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    fn score() -> ScoreTiming {
        ScoreTiming {
            ppq: 480,
            notes: Vec::new(),
            note_prefix_max_end: Vec::new(),
            rests: Vec::new(),
            tempos: vec![
                crate::midi::TempoPoint {
                    tick: 0,
                    microseconds_per_quarter: 500_000,
                },
                crate::midi::TempoPoint {
                    tick: 480,
                    microseconds_per_quarter: 1_000_000,
                },
            ],
            meters: vec![crate::midi::MeterPoint {
                tick: 0,
                numerator: 4,
                denominator: 4,
            }],
            key_signatures: Vec::new(),
            notation_key_signatures: Vec::new(),
        }
    }
    fn palette() -> SheetPalette {
        let white = crate::Color::rgba(1., 1., 1., 1.);
        let black = crate::Color::rgba(0., 0., 0., 1.);
        SheetPalette {
            paper: white,
            active: white,
            division: black,
            ink: black,
            lines: black,
        }
    }
    // Called after the process-wide Bravura registration test, so it
    // exercises actual music glyphs rather than the no-font fallback.

    #[test]
    fn sheet_raster_promotes_or_discards_speculative_work_without_reengraving() {
        let view = View::new(300., 91., 575., true, 32, 2).unwrap();
        let key = |row| RasterKey {
            row,
            view,
            device: (1., 1.),
            font: false,
        };
        let mut cache = RasterCache::default();
        let calls = Cell::new(0);
        let draw = |_: &Context| {
            calls.set(calls.get() + 1);
            vec![]
        };
        cache.prefetch(key(1), 50., draw, &[]);
        assert!(matches!(
            cache.pending.as_ref().map(|(_, w)| w),
            Some(RasterWork::Allocated(_))
        ));
        assert_eq!(calls.get(), 0);
        cache.prefetch(key(1), 50., draw, &[]);
        assert!(matches!(
            cache.pending.as_ref().map(|(_, w)| w),
            Some(RasterWork::Engraved(..))
        ));
        assert_eq!(calls.get(), 1);
        assert!(
            cache
                .render(key(1), 50., |_| panic!("already engraved"))
                .is_some()
        );
        assert_eq!(calls.get(), 1);
        cache.prefetch(key(2), 50., draw, &[1]);
        cache.prefetch(key(3), 50., draw, &[1]);
        assert!(
            cache
                .pending
                .as_ref()
                .is_some_and(|(k, w)| *k == key(3) && matches!(w, RasterWork::Allocated(_)))
        );
        assert!(!cache.contains(key(2)));
        assert!(cache.render(key(3), 50., draw).is_some());
        assert_eq!(calls.get(), 2);
        assert!(cache.contains(key(1)) && cache.contains(key(3)));
        assert!(cache.pending.is_none());
    }

    #[test]
    fn sheet_raster_cache_enforces_count_and_byte_budgets() {
        let view = View::new(300., 91., 575., true, 32, 2).unwrap();
        let key = |row| RasterKey {
            row,
            view,
            device: (1., 1.),
            font: false,
        };
        let mut cache = RasterCache::default();
        let row = |bytes| RasterRow {
            surface: ImageSurface::create(Format::A8, 1, 1).unwrap(),
            hits: vec![],
            bytes,
        };
        for i in 0..20 {
            cache.put(key(i), row(1));
        }
        assert_eq!(cache.rows.len(), RASTER_ROWS);
        assert_eq!(cache.bytes, RASTER_ROWS);
        assert!(cache.get(key(0)).is_none());
        assert!(cache.get(key(12)).is_some());
        cache.put(key(20), row(1));
        assert!(cache.get(key(12)).is_some());
        assert!(cache.get(key(13)).is_none());
        cache.put(key(21), row(RASTER_BYTES));
        assert_eq!(cache.rows.len(), 1);
        assert_eq!(cache.bytes, RASTER_BYTES);
        cache.put(key(22), row(RASTER_BYTES + 1));
        assert!(cache.get(key(22)).is_none());
        cache.put_protected(key(23), row(1), &[21]);
        assert!(cache.get(key(21)).is_some());
        assert!(cache.get(key(23)).is_none());
        assert_eq!(cache.bytes, RASTER_BYTES);
        assert!(
            cache
                .render(key(23), 1e9, |_| panic!("oversized raster allocated"))
                .is_none()
        );
    }

    #[test]
    fn indexed_tempo_matches_linear_reference_and_boundary_selection() {
        let mut score = score();
        // Nonuniform and duplicate changes (parser normally coalesces).
        for i in 2..=1000 {
            score.tempos.push(crate::midi::TempoPoint {
                tick: i * 480,
                microseconds_per_quarter: (250_000 + i * 113) as u32,
            });
            if i % 17 == 0 {
                score.tempos.push(crate::midi::TempoPoint {
                    tick: i * 480,
                    microseconds_per_quarter: 800_000,
                });
            }
        }
        let map = TempoTimeline::new(&score);
        for i in 0..=1000 {
            for offset in [-0.5, 0., 0.5, 239.75] {
                let tick = i as f64 * 480. + offset;
                let sec = score.seconds_at_tick(tick);
                assert_eq!(map.seconds_at_tick(tick), sec);
                assert_eq!(map.tick_at_seconds(sec), score.tick_at_seconds(sec));
            }
        }
        for v in [f64::NAN, f64::INFINITY, -1.] {
            assert_eq!(map.seconds_at_tick(v), 0.);
            assert_eq!(map.tick_at_seconds(v), 0.);
        }
        let times = (0..100_000).map(|i| i as f64).collect::<Vec<_>>();
        assert_eq!(
            visible_markers(&times, (99_990., 99_992.)),
            &[99_990., 99_991., 99_992.]
        );
        assert!(visible_markers(&times, (100_001., 100_002.)).is_empty());
    }

    #[test]
    fn native_count_in_caps_at_two_real_seconds() {
        assert_eq!(count_in_width(1000., 3., 1.), 1000.);
        assert_eq!(count_in_width(1000., 1., 1.), 500.);
        assert_eq!(count_in_width(1000., 1., 0.5), 1000.);
        assert_eq!(count_in_width(1000., 1., 2.), 250.);
        assert_eq!(count_in_width(1000., 0., 1.), 0.);
        assert_eq!(count_in_width(1000., -1., 1.), 0.);
        assert_eq!(count_in_width(1000., 1., f64::NAN), 0.);
    }

    #[test]
    fn pan_suspends_follow_until_user_reveals_active_system() {
        let mut p = Pan::default();
        p.follow(4, 20, 3.5);
        assert_eq!(p.top, 4.);
        p.drag(4, 20, 3.5, 1.25);
        assert_eq!(p.top, 2.75);
        assert_eq!(p.anchor, Some(1.25));
        p.follow(5, 20, 3.5);
        assert_eq!(p.top, 3.75);
        p.drag(5, 20, 3.5, -5.);
        assert_eq!(p.top, 8.75);
        assert_eq!(p.anchor, None);
        p.follow(9, 20, 3.5);
        assert_eq!(p.top, 8.75);
        assert_eq!(p.anchor, None);
        p.drag(9, 20, 3.5, 0.75);
        assert_eq!(p.top, 8.);
        assert_eq!(p.anchor, Some(1.));
        p.follow(10, 20, 3.5);
        assert_eq!(p.top, 9.);
        p.drag(10, 20, 3.5, -100.);
        assert_eq!(p.top, 19.);
        assert_eq!(p.anchor, None);
        p.drag(10, 20, 3.5, 100.);
        assert_eq!(p.top, 0.);
        assert_eq!(p.anchor, None);
        p.follow(0, 2, 1.);
        assert_eq!(p.top, 0.);
    }

    #[test]
    fn annotation_geometry_uses_measure_and_division_edges() {
        let score = score();
        let sheet = Sheet::new(vec![Measure {
            start: 0.,
            end: 3.5,
            ticks: Some((0., 1920.)),
            numerator: 4,
            denominator: 4,
        }])
        .unwrap();
        let view = sheet.view(&score, 1024., 91., 575., true, 32).unwrap();
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1024, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 0., palette());
        {
            let frame = sheet.frame.borrow();
            let f = frame.as_ref().unwrap();
            let h = &f.hits[0];
            let (_, start) =
                annotation_geometry(f, sheet.tempo(&score), 0., Annotation::Bookmark).unwrap();
            assert_eq!(start.x, h.rect.x);
            let (_, middle) =
                annotation_geometry(f, sheet.tempo(&score), 1.5, Annotation::Bookmark).unwrap();
            assert_eq!(
                middle.x,
                h.rect.x + h.axis.divisions[2].left * view.scale - middle.w
            );
            let (_, end) =
                annotation_geometry(f, sheet.tempo(&score), 3.5, Annotation::LoopEnd).unwrap();
            assert_eq!(end.x, h.rect.x + h.rect.w - end.w);
            assert!(
                annotation_geometry(f, sheet.tempo(&score), 10., Annotation::Bookmark).is_none()
            );
        }
        sheet.paint_annotations(
            &ctx,
            &score,
            view,
            &[
                (0., crate::Color::rgba(1., 0., 0., 1.)),
                (1.5, crate::Color::rgba(1., 0., 0., 1.)),
            ],
            Some((0., 3.5, crate::Color::rgba(0., 1., 0., 1.))),
        );
    }

    #[test]
    fn integrated_midi_rhythm_keeps_audio_and_per_staff_rests_separate() {
        let mut score = score();
        let note = |pitch, start, end| crate::midi::ScoreNoteTiming {
            pitch,
            channel: 0,
            track: 0,
            start_tick: start,
            end_tick: end,
            source_order: (start, None),
            notation_lane: None,
        };
        // Two simultaneous treble attacks with different lengths, a bass
        // note which crosses the bar, and a later treble attack.
        score.notes = vec![
            note(72, 0, 240),
            note(76, 0, 360),
            note(48, 0, 2400),
            note(72, 480, 720),
        ];
        score.rebuild_note_indexes();
        let sheet = Sheet::new(vec![
            Measure {
                start: 0.,
                end: 3.5,
                ticks: Some((0., 1920.)),
                numerator: 4,
                denominator: 4,
            },
            Measure {
                start: 3.5,
                end: 7.5,
                ticks: Some((1920., 3840.)),
                numerator: 4,
                denominator: 4,
            },
        ])
        .unwrap();
        assert_eq!(
            sheet.base_index(&score).written_end(0, &score.notes[0]),
            480
        );
        assert_eq!(
            sheet.base_index(&score).written_end(1, &score.notes[1]),
            480
        );
        assert_eq!(
            sheet.base_index(&score).written_end(2, &score.notes[2]),
            2400
        );
        assert_eq!(
            sheet.base_index(&score).written_end(3, &score.notes[3]),
            960
        );
        assert_eq!(
            score.notes.iter().map(|n| n.end_tick).collect::<Vec<_>>(),
            [240, 360, 2400, 720]
        );
        let first_plan = sheet.base_plans(&score).plan(
            0,
            sheet.base_score(&score),
            &sheet.measures,
            sheet.base_index(&score),
        );
        let first = first_plan.native_rests.as_ref().unwrap();
        assert_eq!(
            first
                .iter()
                .map(|r| (r.start, r.end, r.staff))
                .collect::<Vec<_>>(),
            [(960, 1920, 1)]
        );
        let next_plan = sheet.base_plans(&score).plan(
            1,
            sheet.base_score(&score),
            &sheet.measures,
            sheet.base_index(&score),
        );
        let next = next_plan.native_rests.as_ref().unwrap();
        assert!(next.iter().any(|r| r.staff == 1 && r.full_measure));
        assert!(next.iter().any(|r| r.staff == 2 && r.full_measure));
        assert_eq!(first_plan.chords[0].heads.len(), 3);
        assert!(next_plan.chords.is_empty());
        assert!(first_plan.native_body && next_plan.native_body);
        let view = sheet.view(&score, 1024., 91., 575., true, 32).unwrap();
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1024, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 0., palette());
        assert!(sheet.frame.borrow().is_some());
    }

    #[test]
    fn offscreen_capture_restores_live_pan_layout_and_hit_map() {
        let score = score();
        let measures = (0..20)
            .map(|i| Measure {
                start: i as f64 * 4.,
                end: (i + 1) as f64 * 4.,
                ticks: Some((i as f64 * 1920., (i + 1) as f64 * 1920.)),
                numerator: 4,
                denominator: 4,
            })
            .collect();
        let sheet = Sheet::new(measures).unwrap();
        let view = sheet.view(&score, 300., 91., 575., false, 32).unwrap();
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1600, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 0., palette());
        assert!(sheet.pan_by(view, 0., -view.row_height * 1.5));
        sheet.paint(&ctx, &score, view, 0., palette());
        let hit = sheet.seek_at(&score, view, 100., 200.);
        assert!(hit.is_some());
        let pan = sheet.pan.get();
        let saved = sheet.begin_capture();
        let capture = sheet.view(&score, 1600., 91., 575., false, 64).unwrap();
        sheet.paint(&ctx, &score, capture, 0., palette());
        assert_eq!(sheet.seek_at(&score, view, 100., 200.), None);
        sheet.end_capture(saved);
        assert_eq!(sheet.pan.get(), pan);
        assert_eq!(sheet.seek_at(&score, view, 100., 200.), hit);
        assert_eq!(
            sheet.layout.borrow().as_ref().unwrap().available,
            view.available()
        );
        assert!(sheet.pan_by(view, 0., view.row_height * 0.5));
    }

    #[test]
    fn pan_hit_map_uses_clipped_rows_and_mixed_view_resets() {
        let score = score();
        let measures = (0..20)
            .map(|i| Measure {
                start: i as f64 * 4.,
                end: (i + 1) as f64 * 4.,
                ticks: Some((i as f64 * 1920., (i + 1) as f64 * 1920.)),
                numerator: 4,
                denominator: 4,
            })
            .collect();
        let sheet = Sheet::new(measures).unwrap();
        let view = sheet.view(&score, 300., 91., 575., false, 32).unwrap();
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 0., palette());
        assert!(sheet.pan_by(view, 0., -view.row_height * 1.5));
        assert!(sheet.frame.borrow().is_none());
        sheet.paint(&ctx, &score, view, 0., palette());
        let first = sheet.frame.borrow().as_ref().unwrap().hits[0].rect;
        assert!((first.y - (view.region.y - view.row_height * 0.5)).abs() < 1e-8);
        assert_eq!(
            sheet.seek_at(&score, view, first.x + 10., view.region.y - 1.),
            None
        );
        assert!(
            sheet
                .seek_at(&score, view, first.x + 10., view.region.y + 1.)
                .is_some()
        );
        let mixed = sheet.view(&score, 300., 91., 575., true, 32).unwrap();
        sheet.paint(&ctx, &score, mixed, 0., palette());
        assert_eq!(sheet.pan.get(), Pan::default());
        assert!(!sheet.pan_by(mixed, 0., -100.));
    }

    #[test]
    fn mixed_and_full_views_reflow_and_keep_all_staves_visible() {
        let mixed = View::new(1024., 91., 575., true, 32, 2).unwrap();
        assert_eq!(mixed.rows, 1);
        assert_eq!(mixed.available(), 976.);
        let full = View::new(1024., 91., 575., false, 32, 2).unwrap();
        assert_eq!(full.rows, 3);
        assert_eq!(full.bottom(), 575.);
        let large = View::new(1024., 91., 575., false, 64, 2).unwrap();
        assert!(large.available() < full.available());
        assert!(large.row_height > full.row_height);
        let multi = View::new(1024., 91., 575., true, 64, 8).unwrap();
        assert!(multi.bottom() <= 575. - 110.);
    }
    #[test]
    fn hit_map_uses_painted_axis_and_tempo_map() {
        let score = score();
        let sheet = Sheet::new(vec![Measure {
            start: 0.,
            end: 3.5,
            ticks: Some((0., 1920.)),
            numerator: 4,
            denominator: 4,
        }])
        .unwrap();
        let view = sheet.view(&score, 1024., 91., 575., true, 32).unwrap();
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1024, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 0., palette());
        let x = {
            let f = sheet.frame.borrow();
            let hit = &f.as_ref().unwrap().hits[0];
            let division = &hit.axis.divisions[2];
            assert_eq!(division.tick, 960.);
            assert_eq!(hit.axis.position(division.tick), division.middle());
            hit.rect.x + division.middle() * view.scale
        };
        assert!((sheet.seek_at(&score, view, x, 120.).unwrap() - 1.5).abs() < 1e-9);
        assert_eq!(sheet.seek_at(&score, view, 900., 120.), None);
        assert_eq!(sheet.seek_at(&score, view, x, 600.), None);
        let zoomed = sheet.view(&score, 1024., 91., 575., true, 40).unwrap();
        assert_eq!(sheet.seek_at(&score, zoomed, x, 120.), None);
    }
    #[test]
    fn assignment_changes_rebuild_staff_geometry_and_filter_by_source_order() {
        use crate::parts::{Assignments, Part, Role};
        // A real format-0 MIDI file: two high notes in channel 0, one bass
        // note in channel 1, then one channel-0 attack below middle C.
        let track = [
            0, 0x90, 72, 100, 0x81, 0x70, 0x80, 72, 0, 0, 0x90, 74, 100, 0x81, 0x70, 0x80, 74, 0,
            0, 0x91, 45, 100, 0x81, 0x70, 0x81, 45, 0, 0, 0x90, 59, 100, 0x81, 0x70, 0x80, 59, 0,
            0, 0xff, 0x2f, 0,
        ];
        let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
        bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&track);
        let song = crate::midi::parse(&bytes, "staff-test.mid").unwrap();
        let score = crate::midi::score_timing(&bytes).unwrap().unwrap();
        let sheet = Sheet::new(crate::midi::measure_grid(&bytes).unwrap()).unwrap();
        let dir = std::env::temp_dir().join(format!("osyn-sheet-role-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut roles = Assignments::load("staff-test", &song, &dir);
        let a = Part {
            track: 0,
            channel: 0,
        };
        let b = Part {
            track: 0,
            channel: 1,
        };
        sheet.sync_assignments(&score, &song, &roles, None);
        assert!(sheet.projection.borrow().is_none());
        roles.set(a, Role::Right).unwrap();
        roles.set(b, Role::Background).unwrap();
        sheet.sync_assignments(&score, &song, &roles, None);
        {
            let p = sheet.projection.borrow();
            let p = p.as_ref().unwrap();
            assert_eq!(p.index.staff_count, 1);
            assert_eq!(
                p.score.notes.iter().map(|n| n.pitch).collect::<Vec<_>>(),
                vec![72, 74, 59]
            );
            assert!(
                p.score
                    .notes
                    .iter()
                    .all(|n| n.notation_lane.as_ref().unwrap().clef.unwrap().sign == 1)
            );
            assert_eq!(p.score.note_prefix_max_end.len(), 3);
            assert_eq!(p.score.rests.len(), 1);
        }
        assert_eq!(score.notes.len(), 4);
        assert!(score.notes.iter().all(|n| n.notation_lane.is_none()));
        let view = sheet.view(&score, 1024., 91., 575., true, 32).unwrap();
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1024, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 0., palette());
        assert!(sheet.frame.borrow().is_some());
        sheet.sync_assignments(&score, &song, &roles, None);
        assert!(
            sheet.frame.borrow().is_some(),
            "unchanged revision must not invalidate"
        );
        roles.set(a, Role::Discard).unwrap();
        roles.set(b, Role::Left).unwrap();
        sheet.sync_assignments(&score, &song, &roles, None);
        assert!(sheet.frame.borrow().is_none());
        {
            let p = sheet.projection.borrow();
            let p = p.as_ref().unwrap();
            assert_eq!(p.index.staff_count, 1);
            assert_eq!(p.score.notes[0].pitch, 45);
            assert_eq!(
                p.score.notes[0]
                    .notation_lane
                    .as_ref()
                    .unwrap()
                    .clef
                    .unwrap()
                    .sign,
                2
            );
        }
        roles.set(b, Role::Background).unwrap();
        sheet.sync_assignments(&score, &song, &roles, None);
        assert!(sheet.view(&score, 1024., 91., 575., true, 32).is_none());
        roles.reset_all().unwrap();
        sheet.sync_assignments(&score, &song, &roles, None);
        assert!(sheet.projection.borrow().is_none());
        assert_eq!(
            sheet
                .view(&score, 1024., 91., 575., true, 32)
                .unwrap()
                .row_height,
            notation::staff_height(2)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    fn stress_score(count: usize) -> (ScoreTiming, Vec<Measure>) {
        let mut score = score();
        score.tempos.truncate(1);
        score.meters[0].numerator = 255;
        score.meters[0].denominator = 1;
        let length = 480 * 4 * 255_u64;
        let measures = (0..count)
            .map(|i| {
                let start = i as u64 * length;
                score.notes.push(crate::midi::ScoreNoteTiming {
                    pitch: 72,
                    channel: 0,
                    track: 0,
                    start_tick: start,
                    end_tick: start + 480,
                    source_order: (i as u64, None),
                    notation_lane: None,
                });
                Measure {
                    start: start as f64 / 960.,
                    end: (start + length) as f64 / 960.,
                    ticks: Some((start as f64, (start + length) as f64)),
                    numerator: 255,
                    denominator: 1,
                }
            })
            .collect();
        score.rebuild_note_indexes();
        (score, measures)
    }

    fn valid_wide_midi(count: usize) -> Vec<u8> {
        fn vlq(mut v: u32, track: &mut Vec<u8>) {
            let mut bytes = [0; 4];
            let mut i = 3;
            bytes[i] = (v & 127) as u8;
            while v >= 128 {
                v >>= 7;
                i -= 1;
                bytes[i] = (v & 127) as u8 | 128;
            }
            track.extend_from_slice(&bytes[i..]);
        }
        let mut track = vec![0, 0xff, 0x58, 4, 32, 0, 24, 8];
        for i in 0..count {
            vlq(if i == 0 { 0 } else { 480 * 4 * 32 - 480 }, &mut track);
            track.extend_from_slice(&[0x90, 72, 100]);
            vlq(480, &mut track);
            track.extend_from_slice(&[0x80, 72, 0]);
        }
        track.extend_from_slice(&[0, 0xff, 0x2f, 0]);
        let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
        bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
        bytes.extend(track);
        bytes
    }

    #[test]
    fn compound_midi_and_variable_height_share_rendered_geometry() {
        fn vlq(mut value: u32, track: &mut Vec<u8>) {
            let mut buf = [0; 4];
            let mut i = 3;
            buf[i] = (value & 127) as u8;
            while value >= 128 {
                value >>= 7;
                i -= 1;
                buf[i] = (value & 127) as u8 | 128;
            }
            track.extend_from_slice(&buf[i..]);
        }
        let mut track = Vec::new();
        let mut previous = 0;
        for (tick, duration, pitches) in [
            (0, 240, &[61][..]),
            (480, 480, &[61, 62, 63, 64, 65][..]),
            (1920, 480, &[0, 127][..]),
            (3840, 480, &[72][..]),
        ] {
            for (i, &pitch) in pitches.iter().enumerate() {
                vlq(if i == 0 { tick - previous } else { 0 }, &mut track);
                track.extend_from_slice(&[0x90, pitch, 100]);
            }
            for (i, &pitch) in pitches.iter().enumerate() {
                vlq(if i == 0 { duration } else { 0 }, &mut track);
                track.extend_from_slice(&[0x80, pitch, 0]);
            }
            previous = tick + duration;
        }
        vlq(5760 - previous, &mut track);
        track.extend_from_slice(&[0xff, 0x2f, 0]);
        let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
        bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
        bytes.extend(track);
        let score = crate::midi::score_timing(&bytes).unwrap().unwrap();
        let sheet = Sheet::new(crate::midi::measure_grid(&bytes).unwrap()).unwrap();
        assert_eq!(sheet.measures.len(), 3);
        let index = sheet.base_index(&score);
        let plans = sheet.base_plans(&score);
        let first = plans.plan(0, sheet.base_score(&score), &sheet.measures, index);
        let chord = first.chords.iter().find(|c| c.tick == 480).unwrap();
        assert_eq!(chord.tick, 480);
        assert_eq!(chord.heads.len(), 5);
        assert_eq!(chord.stems.len(), 1);
        assert_eq!(chord.heads[0].head.accidental, None);
        assert_eq!(chord.heads[1].head.accidental, Some('\u{e261}'));
        assert!(chord.heads[2].accidental_x.is_some());
        assert_ne!(chord.heads[1].accidental_x, chord.heads[2].accidental_x);
        assert!(
            first
                .divisions
                .iter()
                .find(|d| d.tick == 480.)
                .unwrap()
                .weight
                >= f64::from(chord.width() + 250)
        );
        let extreme = plans.plan(1, sheet.base_score(&score), &sheet.measures, index);
        let chord = &extreme.chords[0];
        assert_eq!(chord.heads.len(), 2);
        assert_eq!(chord.stems.len(), 2);
        let normal = plans.geometry(0..1, 2);
        let tall = plans.geometry(1..2, 2);
        assert!(tall.height > normal.height + 100.);
        assert_eq!(score.notes[6].start_tick, 1920);
        assert_eq!(score.notes[6].end_tick, 2400);

        let view = sheet.view(&score, 300., 91., 575., false, 32).unwrap();
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 300, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 2., palette());
        let centers = {
            let frame = sheet.frame.borrow();
            let hit = frame
                .as_ref()
                .unwrap()
                .hits
                .iter()
                .find(|h| h.axis.start == 1920.)
                .expect("active measure visible");
            let layout = sheet.layout.borrow();
            let row = layout
                .as_ref()
                .unwrap()
                .systems
                .iter()
                .position(|s| s.measures.contains(&1))
                .unwrap();
            let tall = layout.as_ref().unwrap().geometries[row];
            assert!((hit.rect.h - tall.height * hit.vertical_scale).abs() < 1e-8);
            assert!((hit.rect.y - view.region.y).abs() < 1e-8);
            let mid = hit.axis.position(1920.);
            let origin =
                mid - crate::sheet_chord::logical(chord.bounds.left + chord.bounds.right) * 0.5;
            chord
                .heads
                .iter()
                .map(|h| {
                    let x = hit.rect.x
                        + (origin
                            + crate::sheet_chord::logical(
                                h.x + crate::sheet_chord::head_width(h.head) / 2,
                            ))
                            * hit.scale;
                    let y = hit.rect.y
                        + (tall.bottom(h.head.staff) - crate::sheet_chord::logical(h.head.y()))
                            * hit.vertical_scale;
                    assert!(hit.rect.hit(x, y));
                    assert!(view.region.hit(x, y));
                    (x.round() as usize, y.round() as usize)
                })
                .collect::<Vec<_>>()
        };
        drop(ctx);
        surface.flush();
        let stride = surface.stride() as usize;
        {
            let data = surface.data().unwrap();
            for (x, y) in centers {
                assert!(
                    (y - 3..=y + 3).any(|yy| (x - 3..=x + 3).any(|xx| {
                        let i = yy * stride + xx * 4;
                        data[i] < 128 && data[i + 1] < 128 && data[i + 2] < 128
                    })),
                    "extreme note head not painted at {x},{y}"
                );
            }
        }
        let ctx = Context::new(&surface).unwrap();
        let mixed = sheet.view(&score, 300., 91., 575., true, 32).unwrap();
        sheet.paint(&ctx, &score, mixed, 2., palette());
        let (x, y) = {
            let f = sheet.frame.borrow();
            let hit = f
                .as_ref()
                .unwrap()
                .hits
                .iter()
                .find(|h| h.axis.start == 1920.)
                .unwrap();
            assert!(hit.vertical_scale < mixed.scale);
            assert_eq!(hit.scale, hit.vertical_scale);
            assert!((hit.rect.h - mixed.row_height).abs() < 1e-8);
            (
                hit.rect.x + hit.axis.position(1920.) * hit.scale,
                hit.rect.y + 10.,
            )
        };
        assert_eq!(sheet.seek_at(&score, mixed, x, y), Some(2.));
        let saved = sheet.begin_capture();
        let capture = sheet.view(&score, 1024., 91., 575., false, 64).unwrap();
        sheet.paint(&ctx, &score, capture, 2., palette());
        sheet.end_capture(saved);
        assert_eq!(sheet.seek_at(&score, mixed, x, y), Some(2.));
    }

    #[test]
    fn native_pairs_connect_chords_on_both_staves_and_paint_bars() {
        let mut score = score();
        score.tempos.truncate(1);
        for (tick, duration, pitches) in [
            (0, 240, &[48, 50, 72, 76][..]),
            (240, 240, &[48, 50, 72, 76][..]),
            (480, 240, &[48, 50, 72, 76][..]),
            (720, 240, &[48, 50, 72, 76][..]),
            (960, 120, &[72, 76][..]),
            (1080, 120, &[72, 76][..]),
        ] {
            for &pitch in pitches {
                score.notes.push(crate::midi::ScoreNoteTiming {
                    pitch,
                    channel: 0,
                    track: 0,
                    start_tick: tick,
                    end_tick: tick + duration,
                    source_order: (score.notes.len() as u64, None),
                    notation_lane: None,
                });
            }
        }
        score.rebuild_note_indexes();
        let sheet = Sheet::new(vec![Measure {
            start: 0.,
            end: 2.,
            ticks: Some((0., 1920.)),
            numerator: 4,
            denominator: 4,
        }])
        .unwrap();
        let index = sheet.base_index(&score);
        let plans = sheet.base_plans(&score);
        let plan = plans.plan(0, sheet.base_score(&score), &sheet.measures, index);
        assert_eq!(
            plan.beams
                .iter()
                .map(|b| (
                    plan.chords[b.from].tick,
                    plan.chords[b.to].tick,
                    b.staff,
                    b.flags
                ))
                .collect::<Vec<_>>(),
            [
                (0, 240, 1, 1),
                (0, 240, 2, 1),
                (480, 720, 1, 1),
                (480, 720, 2, 1),
                (960, 1080, 1, 2)
            ]
        );
        assert!(plan.chords.iter().flat_map(|c| &c.stems).all(|s| s.beamed));
        assert_eq!(score.notes[0].end_tick, 240);
        assert_eq!(score.notes[16].end_tick, 1080);
        let geometry = plans.geometry(0..1, 2);
        let view = sheet.view(&score, 1400., 91., 575., true, 32).unwrap();
        let mut surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1400, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 0., palette());
        let samples = {
            use crate::sheet_chord::logical;
            let f = sheet.frame.borrow();
            let h = &f.as_ref().unwrap().hits[0];
            plan.beams
                .iter()
                .flat_map(|b| {
                    let point = |i: usize| {
                        let c = &plan.chords[i];
                        let s = c
                            .stems
                            .iter()
                            .find(|s| s.staff == b.staff && s.flags == b.flags)
                            .unwrap();
                        let x = h.axis.position(c.tick as f64)
                            - logical(c.bounds.left + c.bounds.right) * 0.5
                            + logical(s.x);
                        let y =
                            geometry.bottom(s.staff) - logical(if s.up { s.high } else { s.low });
                        ((x, y), s.up)
                    };
                    let (a, up) = point(b.from);
                    let (z, _) = point(b.to);
                    crate::sheet_beam::bars(a, z, b.flags, up)
                        .map(|bar| {
                            let x = (bar[0].0 + bar[2].0) / 2.;
                            let y = (bar[0].1 + bar[2].1) / 2.;
                            (
                                (h.rect.x + x * h.scale).round() as usize,
                                (h.rect.y + y * h.scale).round() as usize,
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        drop(ctx);
        surface.flush();
        let stride = surface.stride() as usize;
        let pixels = surface.data().unwrap();
        for (x, y) in samples {
            let i = y * stride + x * 4;
            assert!(
                pixels[i] < 128 && pixels[i + 1] < 128 && pixels[i + 2] < 128,
                "missing beam at {x},{y}"
            );
        }
    }

    #[test]
    fn native_header_flags_and_justification_share_actual_hit_geometry() {
        let mut score = score();
        score.tempos.truncate(1);
        // One note per beat, alternating dense and sparse bars.
        for m in 0..8_u64 {
            let count = if m % 2 == 0 { 4 } else { 1 };
            for j in 0..count {
                let tick = m * 1920 + j * 480;
                score.notes.push(crate::midi::ScoreNoteTiming {
                    pitch: if m % 2 == 0 { 72 } else { 48 },
                    channel: 0,
                    track: 0,
                    start_tick: tick,
                    end_tick: tick + 480,
                    source_order: (tick, None),
                    notation_lane: None,
                });
            }
        }
        score.key_signatures = vec![
            crate::midi::KeySignaturePoint {
                tick: 0,
                track: 0,
                sharps_flats: 2,
                minor: false,
                source_order: 0,
            },
            crate::midi::KeySignaturePoint {
                tick: 2 * 1920,
                track: 0,
                sharps_flats: 0,
                minor: false,
                source_order: 1,
            },
        ];
        score.rebuild_note_indexes();
        let sheet = Sheet::new(
            (0..8)
                .map(|i| Measure {
                    start: i as f64 * 2.,
                    end: (i + 1) as f64 * 2.,
                    ticks: Some((i as f64 * 1920., (i + 1) as f64 * 1920.)),
                    numerator: 4,
                    denominator: 4,
                })
                .collect(),
        )
        .unwrap();
        let plans = sheet.base_plans(&score);
        let h = plans.header(0, true).unwrap();
        assert!(h.clef && h.key && h.meter);
        assert!(h.leading() > 0.);
        assert_eq!(plans.header(1, false).unwrap().leading(), 0.);
        assert_eq!(
            plans.header(2, false).unwrap().key_pattern(),
            ('\u{e261}', 2)
        );
        assert!(plans.header(2, false).unwrap().key);
        assert!(plans.header(3, true).unwrap().clef);
        assert!(!plans.header(3, true).unwrap().meter);
        assert_eq!(plans.header(7, false).unwrap().trailing(), 32.);
        let view = sheet.view(&score, 430., 91., 575., false, 32).unwrap();
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 430, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 0., palette());
        let layout = sheet.layout.borrow();
        let layout = layout.as_ref().unwrap();
        assert!(layout.systems.len() > 1);
        let system = &layout.systems[0];
        let extra = system.extra(view.available(), false);
        assert!(extra > 0.);
        assert!(
            (extra / (sheet_metrics::LOGICAL_EM / 720.)
                - (extra / (sheet_metrics::LOGICAL_EM / 720.)).round())
            .abs()
                < 1e-8
        );
        let frame = sheet.frame.borrow();
        let frame = frame.as_ref().unwrap();
        let mut sum = 0.;
        for n in system.measures.clone() {
            let hit = &frame.hits[n];
            let plan = plans.plan(
                n,
                sheet.base_score(&score),
                &sheet.measures,
                sheet.base_index(&score),
            );
            let header = plans.header(n, n == system.measures.start).unwrap();
            assert!((hit.axis.left - header.leading()).abs() < 1e-8);
            assert!((hit.axis.right + header.trailing() - hit.rect.w / hit.scale).abs() < 1e-8);
            for pair in hit.axis.engraving.as_ref().unwrap().windows(2) {
                assert!(
                    (pair[1].left - pair[0].right - sheet_metrics::logical(250) - extra).abs()
                        < 1e-8
                );
            }
            assert_eq!(hit.axis.divisions.len(), plan.divisions.len());
            for (raw, pixel) in hit
                .axis
                .engraving
                .as_ref()
                .unwrap()
                .iter()
                .zip(hit.axis.divisions.iter())
            {
                let offset = hit.rect.x / hit.scale;
                for (a, b) in [(raw.left, pixel.left), (raw.right, pixel.right)] {
                    let expected = (offset + a).trunc() - offset;
                    assert!(
                        (b - expected).abs() < 1e-7
                            || ((b + offset) - (offset + a).round()).abs() < 1e-7
                                && ((offset + a).round() - (offset + a)).abs() < 1e-7
                    );
                }
            }
            let x = hit.rect.x + hit.axis.divisions[0].middle() * hit.scale;
            assert!(
                (sheet.seek_at(&score, view, x, hit.rect.y + 10.).unwrap()
                    - sheet.measures[n].start)
                    .abs()
                    < 1e-8
            );
            sum += hit.rect.w / view.scale;
        }
        assert!(sum <= view.available() + 1e-8);
        assert!(
            view.available() - sum
                < system.native_divisions as f64 * sheet_metrics::LOGICAL_EM / 720. + 1e-8
        );
        assert_eq!(
            layout.systems.last().unwrap().extra(view.available(), true),
            0.
        );
    }

    #[test]
    fn complete_midi_bar_has_no_synthetic_beats_and_exact_division_margins() {
        let mut score = score();
        score.tempos.truncate(1);
        // Two long complete notes and a short note on a non-grid
        // attack. No subdivision should be invented in the held span.
        for (pitch, start, end) in [(72, 0, 1440), (48, 0, 1920), (74, 1440, 1920)] {
            score.notes.push(crate::midi::ScoreNoteTiming {
                pitch,
                channel: 0,
                track: 0,
                start_tick: start,
                end_tick: end,
                source_order: (score.notes.len() as u64, None),
                notation_lane: None,
            });
        }
        score.rebuild_note_indexes();
        let sheet = Sheet::new(vec![Measure {
            start: 0.,
            end: 2.,
            ticks: Some((0., 1920.)),
            numerator: 4,
            denominator: 4,
        }])
        .unwrap();
        let plan = sheet.base_plans(&score).plan(
            0,
            sheet.base_score(&score),
            &sheet.measures,
            sheet.base_index(&score),
        );
        assert_eq!(
            plan.divisions.iter().map(|d| d.tick).collect::<Vec<_>>(),
            [0., 1440.]
        );
        let axis = plan.positioned(48., plan.width - 14., false);
        let gap = sheet_metrics::logical(sheet_metrics::INTER_GLYPH);
        assert!((axis[0].left - 48. - gap).abs() < 1e-8);
        assert!((axis[1].left - axis[0].right - gap).abs() < 1e-8);
        assert!((plan.width - 14. - axis[1].right - gap).abs() < 1e-8);
        for (division, chord) in axis.iter().zip(&plan.chords) {
            assert!(
                (division.right
                    - division.left
                    - crate::sheet_chord::logical(chord.bounds.right - chord.bounds.left))
                .abs()
                    < 1e-8
            );
        }
    }

    /// Real SMF input, 6/8 as in the user's report, through the same
    /// quantization, measure planning, glyph variants and renderer as Play.
    #[test]
    fn midi_half_notes_survive_quantization_in_compound_meter() {
        fn vlq(mut value: u32, track: &mut Vec<u8>) {
            let mut bytes = [0; 4];
            let mut i = 3;
            bytes[i] = (value & 127) as u8;
            while value >= 128 {
                value >>= 7;
                i -= 1;
                bytes[i] = (value & 127) as u8 | 128;
            }
            track.extend_from_slice(&bytes[i..]);
        }
        let mut track = vec![0, 0xff, 0x58, 4, 6, 3, 24, 8];
        let mut prior = 0;
        // Off-grid endings and attacks emulate real MIDI articulation.
        // The 960/1440 tick classes must remain open, stemmed heads.
        for (start, end, pitch) in [
            (0, 953, 72),
            (1440, 2874, 74),
            (2884, 3846, 48),
            (4320, 5754, 50),
            (5760, 7680, 76),
        ] {
            vlq(start - prior, &mut track);
            track.extend_from_slice(&[0x90, pitch, 100]);
            vlq(end - start, &mut track);
            track.extend_from_slice(&[0x80, pitch, 0]);
            prior = end;
        }
        track.extend_from_slice(&[0, 0xff, 0x2f, 0]);
        let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
        bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
        bytes.extend(track);
        let score = crate::midi::score_timing(&bytes).unwrap().unwrap();
        let original = score.clone();
        let sheet = Sheet::for_score(&score, crate::midi::measure_grid(&bytes).unwrap()).unwrap();
        let engraved = sheet.base_score(&score);
        let index = sheet.base_index(&score);
        let plans = sheet.base_plans(&score);
        let mut found = Vec::new();
        for i in 0..sheet.measures.len() {
            let plan = plans.plan(i, engraved, &sheet.measures, index);
            for chord in &plan.chords {
                let head = &chord.heads[0];
                found.push((
                    chord.tick,
                    head.head.symbol,
                    head.head.dotted,
                    chord.stems.len(),
                ));
                if head.head.symbol == '\u{e0a3}' {
                    assert_eq!(head.head.category, 0);
                    assert!(matches!(
                        head.variant,
                        crate::sheet_head::Variant::HalfLeft
                            | crate::sheet_head::Variant::HalfRight
                    ));
                    assert_eq!(chord.stems[0].flags, 0);
                }
            }
        }
        assert_eq!(
            found,
            [
                (0, '\u{e0a3}', false, 1),
                (1440, '\u{e0a3}', true, 1),
                (2880, '\u{e0a3}', false, 1),
                (4320, '\u{e0a3}', true, 1),
                (5760, '\u{e0a2}', false, 0),
            ]
        );
        let view = sheet.view(&score, 1400., 91., 575., false, 32).unwrap();
        let surface = ImageSurface::create(Format::ARgb32, 1400, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 0., palette());
        assert!(sheet.frame.borrow().is_some());
        assert_eq!(score, original, "engraving must not change MIDI durations");
    }

    #[test]
    fn quantized_midi_attacks_are_visual_only_and_share_divisions_across_boundaries() {
        fn vlq(mut value: u32, track: &mut Vec<u8>) {
            let mut buf = [0; 4];
            let mut i = 3;
            buf[i] = (value & 127) as u8;
            while value >= 128 {
                value >>= 7;
                i -= 1;
                buf[i] = (value & 127) as u8 | 128;
            }
            track.extend_from_slice(&buf[i..]);
        }
        let mut track = Vec::new();
        // A tiny zero-quantized attack, a long held bass note, two
        // offset attacks rounded together across the barline, and
        // a final attack rounded to the excluded terminal boundary.
        let events = [
            (0, 0x90, 48),
            (1, 0x90, 72),
            (20, 0x80, 72),
            (1860, 0x90, 74),
            (1910, 0x90, 76),
            (2010, 0x80, 74),
            (2050, 0x80, 76),
            (2401, 0x80, 48),
            (3810, 0x90, 79),
            (3830, 0x80, 79),
        ];
        let mut prior = 0;
        for (tick, status, pitch) in events {
            vlq(tick - prior, &mut track);
            track.extend_from_slice(&[status, pitch, if status == 0x90 { 100 } else { 0 }]);
            prior = tick;
        }
        track.extend_from_slice(&[0, 0xff, 0x2f, 0]);
        let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
        bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
        bytes.extend(track);
        let score = crate::midi::score_timing(&bytes).unwrap().unwrap();
        let song = crate::midi::parse(&bytes, "quantized.mid").unwrap();
        let original = score.clone();
        let original_song = song.clone();
        let sheet = Sheet::for_score(&score, crate::midi::measure_grid(&bytes).unwrap()).unwrap();
        assert!(sheet.quantized.get().is_none());
        let rendered = sheet.base_score(&score);
        assert_eq!(
            rendered
                .notes
                .iter()
                .map(|n| (n.pitch, n.start_tick, n.end_tick))
                .collect::<Vec<_>>(),
            [
                (48, 0, 2400),
                (72, 0, 0),
                (74, 1920, 2040),
                (76, 1920, 2040),
                (79, 3810, 3830)
            ]
        );
        assert_eq!(score, original);
        assert_eq!(
            song.notes
                .iter()
                .map(|n| (n.start, n.end, n.source_order))
                .collect::<Vec<_>>(),
            original_song
                .notes
                .iter()
                .map(|n| (n.start, n.end, n.source_order))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            rendered
                .notes
                .iter()
                .map(|n| n.source_order)
                .collect::<Vec<_>>(),
            score
                .notes
                .iter()
                .map(|n| n.source_order)
                .collect::<Vec<_>>()
        );
        let index = sheet.base_index(&score);
        let plans = sheet.base_plans(&score);
        let a = plans.plan(0, rendered, &sheet.measures, index);
        let b = plans.plan(1, rendered, &sheet.measures, index);
        assert!(a.native_body && b.native_body);
        assert_eq!(a.chords.len(), 1);
        assert_eq!(a.chords[0].heads.len(), 2);
        assert_eq!(a.chords[0].heads[0].head.category, 4);
        assert_eq!(a.chords[0].heads[1].head.category, 3);
        assert_eq!(
            b.chords
                .iter()
                .map(|c| (c.tick, c.heads.len()))
                .collect::<Vec<_>>(),
            [(1920, 2), (3810, 1)]
        );
        assert!(
            b.native_rests
                .as_ref()
                .unwrap()
                .iter()
                .any(|r| r.staff == 2 && r.full_measure)
        );
        // Source identities survive the quantized projection and role edit.
        let path =
            std::env::temp_dir().join(format!("osyn-sheet-quantized-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let mut parts = crate::parts::Assignments::load("quantized", &song, &path);
        parts
            .set(
                crate::parts::Part {
                    track: 0,
                    channel: 0,
                },
                crate::parts::Role::Right,
            )
            .unwrap();
        sheet.sync_assignments(&score, &song, &parts, None);
        {
            let p = sheet.projection.borrow();
            let p = p.as_ref().unwrap();
            assert_eq!(
                p.score
                    .notes
                    .iter()
                    .map(|n| (n.start_tick, n.end_tick, n.source_order))
                    .collect::<Vec<_>>(),
                rendered
                    .notes
                    .iter()
                    .map(|n| (n.start_tick, n.end_tick, n.source_order))
                    .collect::<Vec<_>>()
            );
        }
        let view = sheet.view(&score, 1024., 91., 575., false, 32).unwrap();
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1024, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 2., palette());
        let (x, y) = {
            let f = sheet.frame.borrow();
            let h = f
                .as_ref()
                .unwrap()
                .hits
                .iter()
                .find(|h| h.axis.start == 1920.)
                .unwrap();
            (h.rect.x + h.axis.position(1920.) * h.scale, h.rect.y + 10.)
        };
        // The first raw attack is tick 1860, not the engraved 1920.
        assert_eq!(sheet.seek_at(&score, view, x, y), Some(1.9375));
        assert_eq!(score, original);
        let _ = std::fs::remove_dir_all(path);
        // Explicit MusicXML lanes must keep all original ticks.
        let mut xml = score.clone();
        xml.notes[0].notation_lane = Some(crate::midi::NotationLane {
            part_id: 0,
            voice_id: 0,
            staff: 1,
            staff_count: 1,
            clef: None,
            key_signature: None,
            pitch_spelling: None,
        });
        assert!(crate::sheet_rhythm::quantized_score(&xml, &sheet.measures).is_none());
        let mut fractional = sheet.measures.clone();
        fractional[0].ticks = Some((0., 1919.5));
        assert!(crate::sheet_rhythm::quantized_score(&score, &fractional).is_none());
    }

    #[test]
    fn native_grid_uses_note_end_integer_boundaries_and_current_boundary_metadata() {
        // SMF: first attack is off-grid, two signatures fall inside the
        // first measure and another arrives 521us after the next bar.
        // The metadata sample sees the latter, the grid iterator consumes
        // only one pending signature per boundary.
        fn vlq(mut value: u32, track: &mut Vec<u8>) {
            let mut buf = [0; 4];
            let mut i = 3;
            buf[i] = (value & 127) as u8;
            while value >= 128 {
                value >>= 7;
                i -= 1;
                buf[i] = (value & 127) as u8 | 128;
            }
            track.extend_from_slice(&buf[i..]);
        }
        let events: &[(u32, &[u8])] = &[
            (0, &[0xff, 0x51, 3, 0x03, 0xd0, 0x90]),
            (50, &[0xff, 0x59, 2, 1, 0]),
            (61, &[0x90, 66, 100]),
            (200, &[0x80, 66, 0]),
            (600, &[0xff, 0x58, 4, 3, 2, 24, 8]),
            (1000, &[0xff, 0x58, 4, 5, 3, 24, 8]),
            (1920, &[0x90, 66, 100]),
            (1921, &[0xff, 0x58, 4, 7, 3, 24, 8]),
            (1921, &[0xff, 0x59, 2, 2, 0]),
            (2400, &[0x80, 66, 0]),
            (4800, &[0x90, 72, 100]),
            (4900, &[0x80, 72, 0]),
            (10000, &[0xff, 0x2f, 0]),
        ];
        let mut track = Vec::new();
        let mut prior = 0;
        for &(tick, event) in events {
            vlq(tick - prior, &mut track);
            track.extend_from_slice(event);
            prior = tick;
        }
        let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
        bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
        bytes.extend(track);
        let score = crate::midi::score_timing(&bytes).unwrap().unwrap();
        let raw = score.clone();
        let transport = crate::midi::measure_grid(&bytes).unwrap();
        assert_eq!(transport[0].ticks, Some((0., 600.)));
        assert!(transport.last().unwrap().ticks.unwrap().1 >= 10000.);
        let sheet = Sheet::for_score(&score, transport.clone()).unwrap();
        let bounds = sheet
            .measures
            .iter()
            .map(|m| (m.ticks.unwrap(), m.numerator, m.denominator))
            .collect::<Vec<_>>();
        assert_eq!(
            bounds,
            [
                ((120., 1920.), 4, 4),
                ((1920., 3360.), 7, 8),
                ((3360., 4560.), 7, 8),
                ((4560., 6240.), 7, 8)
            ]
        );
        assert_eq!(sheet.measures[0].start, 31_770. / 1e6);
        assert_eq!(sheet.measures[0].end, 1.);
        assert_eq!(
            sheet.key_samples.as_ref(),
            &[(120, 1), (1920, 1921), (3360, 3361), (4560, 4561)]
        );
        let index = sheet.base_index(&score);
        assert_eq!(index.measure_key(120.), None);
        assert_eq!(index.measure_key(1920.), Some((2, false)));
        let rendered = sheet.base_score(&score);
        let plans = sheet.base_plans(&score);
        let a = plans.plan(0, rendered, &sheet.measures, index);
        let b = plans.plan(1, rendered, &sheet.measures, index);
        assert_eq!(a.chords[0].tick, 120);
        assert_eq!(a.chords[0].heads[0].head.accidental, Some('\u{e262}'));
        assert_eq!(b.chords[0].tick, 1920);
        assert_eq!(b.chords[0].heads[0].head.accidental, None);
        assert!(a.divisions.iter().all(|d| d.tick >= 120.));
        assert_eq!(plans.header(0, true).unwrap().symbols.fifths, 0);
        assert_eq!(plans.header(1, false).unwrap().symbols.fifths, 2);
        assert_eq!(plans.header(1, false).unwrap().symbols.meter, (7, 8));
        let view = sheet.view(&score, 1024., 91., 575., false, 32).unwrap();
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1024, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 1., palette());
        let (x, y) = {
            let f = sheet.frame.borrow();
            let h = f
                .as_ref()
                .unwrap()
                .hits
                .iter()
                .find(|h| h.axis.start == 1920.)
                .unwrap();
            (h.rect.x + h.axis.position(1920.) * h.scale, h.rect.y + 10.)
        };
        assert_eq!(sheet.seek_at(&score, view, x, y), Some(1.));
        assert_eq!(score, raw);
        assert_eq!(crate::midi::measure_grid(&bytes).unwrap(), transport);
        // The MusicXML path must use the supplied transport/explicit grid.
        let mut xml = score.clone();
        xml.notes[0].notation_lane = Some(crate::midi::NotationLane {
            part_id: 0,
            voice_id: 1,
            staff: 1,
            staff_count: 1,
            clef: None,
            key_signature: None,
            pitch_spelling: None,
        });
        let xml_sheet = Sheet::for_score(&xml, transport.clone()).unwrap();
        assert_eq!(xml_sheet.measures, transport);
        assert!(xml_sheet.key_samples.is_empty());
    }

    #[test]
    fn native_grid_handles_fractional_steps_terminal_attacks_and_zero_step() {
        let (mut score, _) = stress_score(1);
        score.ppq = 101;
        score.meters[0].numerator = 3;
        score.meters[0].denominator = 8;
        score.notes[0].start_tick = 0;
        score.notes[0].end_tick = 302;
        score.rebuild_note_indexes();
        let grid = crate::sheet_rhythm::native_grid(&score).unwrap();
        assert_eq!(
            grid.measures
                .iter()
                .map(|m| m.ticks.unwrap())
                .collect::<Vec<_>>(),
            [(0., 151.), (151., 302.)]
        );
        // Retain a raw zero-length terminal attack rather than discarding it.
        let mut last = score.notes[0].clone();
        last.start_tick = 302;
        last.end_tick = 302;
        last.source_order = (1, None);
        score.notes.push(last);
        score.rebuild_note_indexes();
        let grid = crate::sheet_rhythm::native_grid(&score).unwrap();
        assert_eq!(grid.measures.last().unwrap().ticks, Some((302., 453.)));
        score.ppq = 1;
        score.meters[0].numerator = 1;
        score.meters[0].denominator = 128;
        assert!(crate::sheet_rhythm::native_grid(&score).is_none());
    }

    #[test]
    fn native_extreme_note_expands_only_its_attack_system() {
        let (mut score, measures) = stress_score(4);
        score.notes[0].pitch = 0;
        score.notes[0].end_tick = measures[2].ticks.unwrap().1 as u64;
        score.rebuild_note_indexes();
        let sheet = Sheet::new(measures).unwrap();
        let plans = sheet.base_plans(&score);
        let height = |i| plans.geometry(i..i + 1, 2).height;
        assert!(height(0) > height(3));
        assert_eq!(height(1), height(3));
        assert_eq!(height(2), height(3));
        // Clef G2: top = 1/4 + 1.098 em, gap = 2 em,
        // outside margins = 1/2 em. No legacy fixed 157 px row.
        let expected = (0.25 + 1.098 + 2. + 0.5) * sheet_metrics::LOGICAL_EM;
        assert!((height(3) - expected).abs() < 1e-9, "{}", height(3));
    }

    #[test]
    fn valid_wide_midi_has_all_measures_and_no_eager_plan_expansion() {
        let bytes = valid_wide_midi(100_000);
        let score = crate::midi::score_timing(&bytes).unwrap().unwrap();
        let measures = crate::midi::measure_grid(&bytes).unwrap();
        assert_eq!(score.notes.len(), 100_000);
        assert_eq!(measures.len(), 100_000);
        assert!(
            measures
                .iter()
                .all(|m| m.numerator == 32 && m.denominator == 1)
        );
        let sheet = Sheet::for_score(&score, measures).unwrap();
        assert_eq!(sheet.key_samples.len(), 100_000);
        assert!(sheet.plans.get().is_none());
        let plans = sheet.base_plans(&score);
        assert_eq!(plans.widths.len(), 100_000);
        assert_eq!(plans.cache_usage(), (0, 0));
        let first = plans.plan(
            0,
            sheet.base_score(&score),
            &sheet.measures,
            sheet.base_index(&score),
        );
        let last = plans.plan(
            99_999,
            sheet.base_score(&score),
            &sheet.measures,
            sheet.base_index(&score),
        );
        assert_eq!(first.width, last.width);
        assert_eq!(
            first.native_rests.as_ref().unwrap().len(),
            last.native_rests.as_ref().unwrap().len()
        );
        assert!(last.native_rests.as_ref().unwrap().len() >= 32);
    }

    #[test]
    fn wide_sparse_scores_keep_details_lazy_and_cache_bounded() {
        let (score, measures) = stress_score(100_000);
        let sheet = Sheet::new(measures).unwrap();
        assert!(sheet.index.get().is_none());
        assert!(sheet.plans.get().is_none());
        let view = sheet.view(&score, 1024., 91., 575., true, 32).unwrap();
        assert!(sheet.index.get().is_some());
        assert!(sheet.plans.get().is_none());
        let plans = sheet.base_plans(&score);
        assert_eq!(plans.widths.len(), 100_000);
        assert!(plans.widths.iter().all(|&w| w == plans.widths[0]));
        assert_eq!(plans.cache_usage(), (0, 0));
        let index = sheet.base_index(&score);
        let first = plans.plan(0, sheet.base_score(&score), &sheet.measures, index);
        assert!(first.native_rests.as_ref().unwrap().len() > 250);
        assert!(std::rc::Rc::ptr_eq(
            &first,
            &plans.plan(0, sheet.base_score(&score), &sheet.measures, index)
        ));
        let positioned = first.positioned(62., 500., false);
        assert!(std::rc::Rc::ptr_eq(
            &positioned,
            &first.positioned(62., 500., false)
        ));
        let resized = first.positioned(62., 600., false);
        assert!(!std::rc::Rc::ptr_eq(&positioned, &resized));
        // Native divisions occupy their symbol envelopes; the final
        // quarter-em gap remains after the final division. These wide
        // bars are compressed, so its projected width is proportional
        // to the exact natural body width.
        let gap = f64::from(sheet_metrics::INTER_GLYPH);
        let natural = gap + first.divisions.iter().map(|d| d.weight).sum::<f64>();
        for (axis, right) in [(&positioned, 500.), (&resized, 600.)] {
            let trailing = (right - 62.) * gap / natural;
            assert!((axis.last().unwrap().right - (right - trailing)).abs() < 1e-8);
        }
        for i in 1..200 {
            let p = plans.plan(i, sheet.base_score(&score), &sheet.measures, index);
            assert_eq!(p.width, first.width);
            assert_eq!(p.divisions.len(), first.divisions.len());
            assert_eq!(
                p.native_rests.as_ref().unwrap().len(),
                first.native_rests.as_ref().unwrap().len()
            );
        }
        let (len, bytes) = plans.cache_usage();
        assert!(len <= 64 && bytes <= 4 * 1024 * 1024);
        assert!(!std::rc::Rc::ptr_eq(
            &first,
            &plans.plan(0, sheet.base_score(&score), &sheet.measures, index)
        ));
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1024, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        let seconds = sheet.measures.last().unwrap().start;
        sheet.paint(&ctx, &score, view, seconds, palette());
        assert!(sheet.seek_at(&score, view, 512., 140.).unwrap() >= seconds);
    }

    #[test]
    #[ignore = "Explicit memory/time profiling fixture"]
    fn profile_sparse_wide_measures() {
        let count = std::env::var("OSYN_SHEET_STRESS_MEASURES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(10_000);
        let (score, measures) = stress_score(count);
        let t = std::time::Instant::now();
        let sheet = Sheet::new(measures).unwrap();
        eprintln!("open: {:?}; {} measures", t.elapsed(), count);
        let t = std::time::Instant::now();
        let view = sheet.view(&score, 1024., 91., 575., true, 32).unwrap();
        eprintln!("first view: {:?}", t.elapsed());
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1024, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        let t = std::time::Instant::now();
        sheet.paint(&ctx, &score, view, 0., palette());
        eprintln!("first paint: {:?}", t.elapsed());
        let t = std::time::Instant::now();
        sheet.paint(
            &ctx,
            &score,
            view,
            sheet.measures[count - 1].start,
            palette(),
        );
        eprintln!("last paint: {:?}", t.elapsed());
        assert!(sheet.seek_at(&score, view, 512., 140.).is_some());
    }

    #[test]
    fn reflow_caches_by_actual_width_and_gives_dense_measures_more_room() {
        let mut score = score();
        for tick in (1920..3840).step_by(30) {
            score.notes.push(crate::midi::ScoreNoteTiming {
                pitch: 61,
                channel: 0,
                track: 0,
                start_tick: tick,
                end_tick: tick + 30,
                source_order: (tick, None),
                notation_lane: None,
            });
        }
        let measures = (0..3)
            .map(|i| Measure {
                start: i as f64 * 4.,
                end: (i + 1) as f64 * 4.,
                ticks: Some((i as f64 * 1920., (i + 1) as f64 * 1920.)),
                numerator: 4,
                denominator: 4,
            })
            .collect();
        let sheet = Sheet::new(measures).unwrap();
        let widths = &sheet.base_plans(&score).widths;
        assert!(widths[1] > widths[0] * 2.);
        let view = sheet.view(&score, 1024., 91., 575., false, 32).unwrap();
        let surface =
            gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 1024, 768).unwrap();
        let ctx = Context::new(&surface).unwrap();
        sheet.paint(&ctx, &score, view, 0., palette());
        let before = sheet.layout.borrow().as_ref().unwrap().available;
        let wide = sheet.view(&score, 1500., 91., 575., false, 32).unwrap();
        sheet.paint(&ctx, &score, wide, 0., palette());
        assert!(sheet.layout.borrow().as_ref().unwrap().available > before);
        assert_eq!(sheet.seek_at(&score, view, 100., 120.), None);
    }
}
