//! Fades: three draggable points over a region, following a shape between them.

use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum FadeShape {
    Linear = 0,
    EqualPower = 1,
    SCurve = 2,
    /// Straight in dB, from -60 dB.
    Exponential = 3,
}

impl FadeShape {
    pub const ALL: [FadeShape; 4] =
        [FadeShape::Linear, FadeShape::EqualPower, FadeShape::SCurve, FadeShape::Exponential];

    pub fn from_i32(value: i32) -> Option<Self> {
        Self::ALL.get(usize::try_from(value).ok()?).copied()
    }
}

const FLOOR_DB: f64 = -60.0;

/// The shape as a rising function of phase 0..1.
pub fn shape_gain(shape: FadeShape, p: f64) -> f64 {
    let p = p.clamp(0.0, 1.0);
    match shape {
        FadeShape::Linear => p,
        FadeShape::EqualPower => (p * PI / 2.0).sin(),
        FadeShape::SCurve => p * p * (3.0 - 2.0 * p),
        FadeShape::Exponential => {
            if p <= 0.0 {
                0.0
            } else {
                10f64.powf(FLOOR_DB * (1.0 - p) / 20.0)
            }
        }
    }
}

/// The inverse of [`shape_gain`].
pub fn shape_phase(shape: FadeShape, g: f64) -> f64 {
    let g = g.clamp(0.0, 1.0);
    match shape {
        FadeShape::Linear => g,
        FadeShape::EqualPower => g.asin() * 2.0 / PI,
        FadeShape::SCurve => 0.5 - ((1.0 - 2.0 * g).asin() / 3.0).sin(),
        FadeShape::Exponential => {
            if g <= 0.0 {
                0.0
            } else {
                (1.0 - 20.0 * g.log10() / FLOOR_DB).clamp(0.0, 1.0)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FadePoint {
    /// 0..1 across the fade's region.
    pub u: f64,
    /// Linear amplitude, 0..1.
    pub gain: f64,
}

impl FadePoint {
    pub const fn new(u: f64, gain: f64) -> Self {
        Self { u, gain }
    }
}

/// A fade over one region of a track: In to live start (fade-in) or live end to Out (fade-out).
/// Between two points the curve follows the shape: their gains are mapped back to the shape's
/// phase and the phase is interpolated, so with the middle point at its default the curve is
/// exactly the shape, and moving it bends the curve. Before the first point its gain holds,
/// after the last point the last gain holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fade {
    pub shape: FadeShape,
    pub points: [FadePoint; 3],
}

impl Fade {
    /// Silent to full.
    pub fn rising(shape: FadeShape) -> Self {
        Self {
            shape,
            points: [FadePoint::new(0.0, 0.0), FadePoint::new(0.5, shape_gain(shape, 0.5)), FadePoint::new(1.0, 1.0)],
        }
    }

    /// Full to silent.
    pub fn falling(shape: FadeShape) -> Self {
        Self {
            shape,
            points: [FadePoint::new(0.0, 1.0), FadePoint::new(0.5, shape_gain(shape, 0.5)), FadePoint::new(1.0, 0.0)],
        }
    }

    pub fn gain_at(&self, u: f64) -> f64 {
        let [p0, p1, p2] = self.points;
        if u <= p0.u {
            return p0.gain;
        }
        if u >= p2.u {
            return p2.gain;
        }
        let (a, b) = if u <= p1.u { (p0, p1) } else { (p1, p2) };
        if b.u <= a.u {
            return b.gain;
        }
        let t = (u - a.u) / (b.u - a.u);
        let pa = shape_phase(self.shape, a.gain);
        let pb = shape_phase(self.shape, b.gain);
        shape_gain(self.shape, pa + (pb - pa) * t)
    }

    /// Points ordered in u and within 0..1, gains within 0..1.
    pub fn valid(&self) -> bool {
        let mut last = 0.0;
        for p in &self.points {
            if !(p.u >= last && p.u <= 1.0 && p.gain >= 0.0 && p.gain <= 1.0) {
                return false;
            }
            last = p.u;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() <= eps * (1.0 + b.abs())
    }

    #[test]
    fn default_fades_are_exactly_their_shapes() {
        for shape in FadeShape::ALL {
            let rise = Fade::rising(shape);
            let fall = Fade::falling(shape);
            let mut u = 0.0;
            while u <= 1.0 {
                assert!(approx(rise.gain_at(u), shape_gain(shape, u), 1e-9), "{shape:?} rising at {u}");
                assert!(approx(fall.gain_at(u), shape_gain(shape, 1.0 - u), 1e-9), "{shape:?} falling at {u}");
                u += 0.0625;
            }
            assert_eq!(rise.gain_at(0.0), 0.0);
            assert_eq!(rise.gain_at(1.0), 1.0);
            assert_eq!(fall.gain_at(1.0), 0.0);
        }
    }

    #[test]
    fn equal_power_fades_keep_the_summed_power_constant() {
        let rise = Fade::rising(FadeShape::EqualPower);
        let fall = Fade::falling(FadeShape::EqualPower);
        let mut u = 0.0;
        while u <= 1.0 {
            let power = rise.gain_at(u).powi(2) + fall.gain_at(u).powi(2);
            assert!(approx(power, 1.0, 1e-9));
            u += 0.05;
        }
    }

    #[test]
    fn shape_phase_inverts_shape_gain() {
        for shape in FadeShape::ALL {
            let mut p = 0.05;
            while p <= 1.0 {
                assert!(approx(shape_phase(shape, shape_gain(shape, p)), p, 1e-9), "{shape:?} at {p}");
                p += 0.05;
            }
        }
    }

    #[test]
    fn moving_the_middle_point_bends_the_curve_through_it() {
        let mut f = Fade::rising(FadeShape::SCurve);
        f.points = [FadePoint::new(0.2, 0.0), FadePoint::new(0.3, 0.8), FadePoint::new(0.9, 1.0)];
        assert!(f.valid());
        assert_eq!(f.gain_at(0.1), 0.0);
        assert!(approx(f.gain_at(0.3), 0.8, 1e-9));
        assert_eq!(f.gain_at(0.95), 1.0);
        let mut last = 0.0;
        let mut u = 0.2;
        while u <= 0.9 {
            assert!(f.gain_at(u) >= last - 1e-12);
            last = f.gain_at(u);
            u += 0.01;
        }
        f.points[1].u = 0.1;
        assert!(!f.valid());
    }
}
