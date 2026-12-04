// SPDX-License-Identifier: AGPL-3.0-only
//! One gain for the entire console mix, never a separate gain per voice.
//! A nominal piano amplitude law A ~ v² implies power ~ v⁴.
//! Register-level sources already encode sqrt(amplitude) in their velocities;
//! SPC supplies measured amplitude in higher precision instead.
//! No percentile soft knee: it destroys lead/accompaniment ratios.
//! The common gain is anchored on the loudest pitched note: noise channels
//! rendered as GM percussion are not level-comparable with the piano and,
//! when they set the reference, push every melodic voice down (dull,
//! muffled piano timbre). Louder percussion is clipped at the ceiling.
pub(crate) const MAX_ATTACK: f64 = 112.;
#[derive(Default)]
pub(crate) struct Histogram {
    peak: u8,
    pitched_peak: u8,
}
impl Histogram {
    pub(crate) fn add(&mut self, channel: u8, velocity: u8) {
        if velocity <= 127 {
            self.peak = self.peak.max(velocity);
            if channel != 9 {
                self.pitched_peak = self.pitched_peak.max(velocity);
            }
        }
    }
    pub(crate) fn curve(&self) -> Curve {
        let reference = if self.pitched_peak > 0 {
            self.pitched_peak
        } else {
            self.peak
        };
        // At most a modest common gain on very quiet material.
        Curve {
            gain: (MAX_ATTACK / f64::from(reference.max(1))).min(3.),
        }
    }
}
pub(crate) struct Curve {
    gain: f64,
}
impl Curve {
    pub(crate) fn map(&self, velocity: u8) -> u8 {
        if velocity == 0 {
            return 0;
        }
        (f64::from(velocity) * self.gain)
            .round()
            .clamp(1., MAX_ATTACK) as u8
    }
}
/// Map measured linear RMS amplitude using a common reference. Neither
/// frequency nor track identity changes the conversion. Quantization is
/// performed only at the MIDI boundary.
pub(crate) fn amplitude_velocity(amplitude: f64, reference: f64) -> u8 {
    if amplitude <= 0. || !amplitude.is_finite() {
        return 0;
    }
    (MAX_ATTACK * (amplitude / reference.max(1.)).sqrt())
        .round()
        .clamp(1., MAX_ATTACK) as u8
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_gain_preserves_ratios_and_rare_accents() {
        let mut h = Histogram::default();
        for _ in 0..20 {
            h.add(0, 40);
            h.add(1, 20);
        }
        h.add(0, 120);
        let c = h.curve();
        assert_eq!(c.map(120), 112);
        assert_eq!(c.map(40), 37);
        assert_eq!(c.map(20), 19);
        assert_eq!(c.map(0), 0);
        let ratio = (f64::from(c.map(40)) / f64::from(c.map(20))).powi(2);
        assert!((ratio - 4.).abs() < 0.25);
        assert!(c.map(100) < c.map(120));
    }
    #[test]
    fn percussion_never_sets_the_melodic_reference() {
        let mut h = Histogram::default();
        for _ in 0..20 {
            h.add(0, 56);
            h.add(1, 28);
        }
        h.add(9, 120);
        let c = h.curve();
        // The loudest pitched note reaches the ceiling, ratios unchanged.
        assert_eq!(c.map(56), 112);
        assert_eq!(c.map(28), 56);
        assert_eq!(c.map(120), 112);
        // Percussion-only material still uses its own peak.
        let mut d = Histogram::default();
        d.add(9, 56);
        assert_eq!(d.curve().map(56), 112);
    }
    #[test]
    fn quiet_recording_has_bounded_gain_and_amplitude_law() {
        let mut h = Histogram::default();
        h.add(0, 1);
        assert_eq!(h.curve().map(1), 3);
        assert_eq!(amplitude_velocity(0., 100.), 0);
        assert_eq!(amplitude_velocity(100., 100.), 112);
        assert_eq!(amplitude_velocity(25., 100.), 56);
        assert_eq!(amplitude_velocity(6.25, 100.), 28);
    }
}
