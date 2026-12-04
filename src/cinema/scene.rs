// SPDX-License-Identifier: AGPL-3.0-only
//! GPU-independent scene data and bounded spatial binning.
//! The shader receives a compact std430 array of u32 words, not Rust structs
//! with implicit padding. Each tile references only overlapping primitives.
use super::preferences::{Preferences, Quality};

const TILE: usize = 32;
pub const MAX_ITEMS: usize = 16384;
const MAX_REFERENCES: usize = 4_000_000;
const HEADER: usize = 32;
const ITEM_WORDS: usize = 12;

#[derive(Clone, Copy, Debug)]
pub enum Shape {
    Bar = 0,
    WhiteKey = 1,
    BlackKey = 2,
    Impact = 3,
    Guide = 4,
    Camera = 5,
    Case = 6,
}

#[derive(Clone, Copy, Debug)]
pub struct Primitive {
    pub rect: [f32; 4], // x, y, width, height in normalized scene coordinates
    pub color: [f32; 4],
    pub shape: Shape,
    pub strength: f32,
    pub age: f32,
    pub seed: f32,
}
impl Primitive {
    pub fn new(rect: [f32; 4], color: [f32; 4], shape: Shape) -> Self {
        Self {
            rect,
            color,
            shape,
            strength: 0.,
            age: 0.,
            seed: 0.,
        }
    }
    fn valid(self) -> bool {
        self.rect
            .iter()
            .chain(self.color.iter())
            .chain([&self.strength, &self.age, &self.seed])
            .all(|v| v.is_finite())
            && self.rect[2] > 0.
            && self.rect[3] > 0.
    }
}
#[derive(Clone, Debug)]
pub struct Scene {
    pub width: u32,
    pub height: u32,
    pub prefs: Preferences,
    pub time: f32,
    pub items: Vec<Primitive>,
    pub media: Option<super::media::Frame>,
    pub attacks: Option<Vec<super::attacks::WireAttack>>,
}
impl Scene {
    pub fn dimensions(width: f64, height: f64, quality: Quality, scale: f64) -> (u32, u32) {
        let max_width = match quality {
            Quality::Economy => 960.,
            Quality::Balanced => 1600.,
            Quality::Auto | Quality::High => 3840.,
        };
        let max_height = match quality {
            Quality::Economy => 540.,
            Quality::Balanced => 900.,
            Quality::Auto | Quality::High => 2160.,
        };
        let w = (width * scale).clamp(1., 16384.);
        let h = (height * scale).clamp(1., 16384.);
        let factor = (max_width / w).min(max_height / h).min(1.);
        (
            (w * factor).round().max(1.) as u32,
            (h * factor).round().max(1.) as u32,
        )
    }
    pub fn push(&mut self, item: Primitive) {
        if self.items.len() < MAX_ITEMS && item.valid() {
            self.items.push(item);
        }
    }
    pub fn pack(&self) -> Result<Vec<u32>, String> {
        if self.width == 0
            || self.height == 0
            || self.width > 3840
            || self.height > 2160
            || self.items.len() > MAX_ITEMS
        {
            return Err("Dimensions de scène Vulkan invalides".into());
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let tx = w.div_ceil(TILE);
        let ty = h.div_ceil(TILE);
        let count = tx * ty;
        let mut bins = vec![Vec::<u32>::new(); count];
        let mut refs = 0;
        for (i, item) in self.items.iter().enumerate() {
            if !item.valid() {
                return Err("Primitive Vulkan invalide".into());
            }
            let [x, y, iw, ih] = item.rect;
            // Bloom is now a separate pass. Only the native SDF's
            // one-pixel antialiasing margin needs extra tile references.
            let pad = if matches!(item.shape, Shape::BlackKey) {
                1. + 9. * h as f32 / 768.
            } else {
                1.
            };
            let tile = |v: f32, n: usize| {
                ((v / TILE as f32).floor() as isize).clamp(0, n as isize - 1) as usize
            };
            let min_x = tile(x * w as f32 - pad, tx);
            let max_x = tile((x + iw) * w as f32 + pad, tx);
            let min_y = tile(y * h as f32 - pad, ty);
            let max_y = tile((y + ih) * h as f32 + pad, ty);
            for row in min_y..=max_y {
                for col in min_x..=max_x {
                    refs += 1;
                    if refs > MAX_REFERENCES {
                        return Err("Scène Vulkan trop dense".into());
                    }
                    bins[row * tx + col].push(i as u32);
                }
            }
        }
        let list = HEADER + count + 1;
        let items = list + refs;
        let [preset, bg, intensity, particles] = self.prefs.shader_options();
        let mut words = vec![0; HEADER];
        words[..12].copy_from_slice(&[
            self.width,
            self.height,
            tx as u32,
            ty as u32,
            list as u32,
            items as u32,
            preset,
            bg,
            intensity,
            particles,
            self.time.to_bits(),
            self.items.len() as u32,
        ]);
        words[16..21].copy_from_slice(&self.prefs.effects.0[..5]);
        words[24..32 - 1].copy_from_slice(&self.prefs.effects.0[5..]);
        // The keyboard strike line is a scene-space coordinate shared by
        // the case and the planar reflection of actual falling geometry.
        words[31] = self
            .items
            .iter()
            .find(|p| matches!(p.shape, Shape::Case))
            .map_or(1.0f32, |p| p.rect[1].clamp(0., 1.))
            .to_bits();
        let mut offset = 0;
        for bin in &bins {
            words.push(offset);
            offset += bin.len() as u32;
        }
        words.push(offset);
        for bin in bins {
            words.extend(bin);
        }
        for p in &self.items {
            words.extend(p.rect.map(f32::to_bits));
            words.extend(p.color.map(f32::to_bits));
            words.extend([
                p.shape as u32,
                p.strength.to_bits(),
                p.age.to_bits(),
                p.seed.to_bits(),
            ]);
        }
        debug_assert_eq!(words.len(), items + self.items.len() * ITEM_WORDS);
        if let Some(frame) = &self.media {
            let len = frame.width as usize * frame.height as usize;
            if len != frame.pixels.len() || len == 0 || len > 960 * 540 {
                return Err("Image Vulkan invalide".into());
            }
            words[12] = frame.width;
            words[13] = frame.height;
            words[14] = words.len() as u32;
            words[15] = if frame.camera { 2 } else { 1 };
            words.extend(frame.crop.map(f32::to_bits));
            words.extend_from_slice(&frame.pixels);
        }
        // Compact emitter list avoids scanning all visible notes for every
        // fluid cell. The adapter supplies at most 128 physical pitches.
        words[21] = words.len() as u32;
        let mut emitters = Vec::new();
        let mut pitch_map = [u32::MAX; 128];
        for (i, item) in self
            .items
            .iter()
            .enumerate()
            .filter(|(_, p)| matches!(p.shape, Shape::Impact))
        {
            // Impact seeds are stable MIDI pitch identities, not item indexes.
            if !(0. ..=127.).contains(&item.seed) || item.seed.fract() != 0. {
                return Err("Identifiant d’impact MIDI invalide".into());
            }
            let slot = &mut pitch_map[item.seed as usize];
            if *slot != u32::MAX {
                return Err("Impact MIDI dupliqué".into());
            }
            *slot = i as u32;
            emitters.push(i as u32);
        }
        words[22] = emitters.len() as u32;
        words.extend(emitters);
        words.extend(pitch_map);
        // Fixed per-pitch cohort table. It travels with every frame so
        // dropped/coalesced requests cannot erase intervening attacks.
        words.push(u32::from(self.attacks.is_some()));
        if let Some(attacks) = &self.attacks {
            use super::attacks::{COHORTS, PITCHES};
            let mut table = vec![0u32; PITCHES * COHORTS * 4];
            for a in attacks {
                if usize::from(a.pitch) >= PITCHES
                    || a.serial == 0
                    || a.serial > 16_777_215
                    || !a.age.is_finite()
                    || a.age < 0.
                    || a.color.iter().any(|v| !v.is_finite())
                    || !a.strength.is_finite()
                {
                    return Err("Attaque visuelle invalide".into());
                }
                let at = (usize::from(a.pitch) * COHORTS + a.serial as usize % COHORTS) * 4;
                if table[at] != 0 {
                    return Err("Cohorte visuelle dupliquée".into());
                }
                let rgb = a.color[..3].iter().enumerate().fold(0u32, |v, (i, c)| {
                    v | (((c.clamp(0., 1.) * 255.).round() as u32) << (8 * i))
                });
                table[at..at + 4].copy_from_slice(&[
                    a.serial,
                    a.age.to_bits(),
                    rgb,
                    a.strength.clamp(0., 1.).to_bits(),
                ]);
            }
            words.extend(table);
        }
        Ok(words)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cinema_scene_bins_are_bounded_and_preserve_order() {
        let mut scene = Scene {
            width: 100,
            height: 100,
            prefs: Preferences::default(),
            time: 0.,
            items: vec![],
            media: None,
            attacks: None,
        };
        for shape in [Shape::Bar, Shape::WhiteKey, Shape::Impact] {
            scene.push(Primitive::new(
                [0.2, 0.2, 0.15, 0.4],
                [1., 0.5, 0.1, 1.],
                shape,
            ));
        }
        let packed = scene.pack().unwrap();
        assert_eq!(packed[2], 4);
        let list = packed[4] as usize;
        let items = packed[5] as usize;
        assert_eq!(packed[21] as usize - items, 36);
        assert_eq!(packed[22], 1);
        let emitter = packed[21] as usize;
        assert_eq!(packed[emitter], 2);
        assert_eq!(packed[emitter + 1], 2);
        let events = emitter + 1 + 128;
        assert!(packed[emitter + 2..events].iter().all(|&i| i == u32::MAX));
        assert_eq!(&packed[events..], &[0]);
        scene.attacks = Some(vec![super::super::attacks::WireAttack {
            pitch: 0,
            serial: 1,
            age: 0.125,
            color: [1., 0., 0., 1.],
            strength: 0.75,
        }]);
        let explicit = scene.pack().unwrap();
        assert_eq!(explicit[events], 1);
        assert_eq!(explicit.len(), events + 1 + 128 * 3 * 4);
        assert_eq!(
            &explicit[events + 5..events + 9],
            &[1, 0.125f32.to_bits(), 255, 0.75f32.to_bits()]
        );
        assert!(explicit[events + 9..].iter().all(|&v| v == 0));
        assert_eq!(&explicit[..events], &packed[..events]);
        for t in 0..16 {
            let a = packed[HEADER + t] as usize + list;
            let b = packed[HEADER + t + 1] as usize + list;
            assert!(packed[a..b].windows(2).all(|p| p[0] < p[1]));
        }
        scene.width = 0;
        assert!(scene.pack().is_err());
    }
    #[test]
    fn cinema_quality_bounds_and_aspect() {
        assert_eq!(
            Scene::dimensions(3840., 2160., Quality::High, 1.),
            (3840, 2160)
        );
        assert_eq!(
            Scene::dimensions(3840., 2160., Quality::Economy, 1.),
            (960, 540)
        );
        assert_eq!(
            Scene::dimensions(1024., 768., Quality::High, 1.),
            (1024, 768)
        );
    }
}
