//! A look-ahead true-peak limiter for 96 kHz stereo. Peaks are estimated at 4x oversampling;
//! the gain is the sliding minimum of what each peak needs, smoothed by a box filter as long as
//! the look-ahead (so it is already down when the peak arrives) and released over ~80 ms.
//! Below the ceiling it changes nothing except the delay.

use std::collections::VecDeque;
use std::f64::consts::PI;

pub const LOOKAHEAD: usize = 96; // 1 ms
pub const TAPS_PER_PHASE: usize = 12;
pub const OVERSAMPLING_DELAY: usize = TAPS_PER_PHASE / 2;

/// Output delay in frames.
pub const fn latency() -> i64 {
    (LOOKAHEAD - 1 + OVERSAMPLING_DELAY) as i64
}

pub struct TruePeakLimiter {
    ceiling: f32,
    gain_floor: f32,
    release: f32,
    filter: [f32; 4 * TAPS_PER_PHASE],
    /// Newest first, per channel.
    history: [[f32; TAPS_PER_PHASE]; 2],
    /// Interleaved, `latency()` frames.
    delay: Vec<f32>,
    delay_at: usize,
    /// Sliding minimum of the needed gain: (frame, gain).
    window: VecDeque<(i64, f32)>,
    /// The last LOOKAHEAD minima.
    boxcar: Vec<f32>,
    box_at: usize,
    box_sum: f64,
    frame: i64,
    gain: f32,
    min_gain: f32,
}

impl TruePeakLimiter {
    pub fn new(ceiling_dbtp: f64, release_ms: f64) -> Self {
        // Windowed-sinc interpolator for 4x oversampling, as a 4-phase polyphase filter.
        let length = 4 * TAPS_PER_PHASE;
        let centre = (length - 1) as f64 / 2.0;
        let mut filter = [0.0f32; 4 * TAPS_PER_PHASE];
        for (m, f) in filter.iter_mut().enumerate() {
            let x = (m as f64 - centre) / 4.0;
            let sinc = if x == 0.0 { 1.0 } else { (PI * x).sin() / (PI * x) };
            let n = (length - 1) as f64;
            let w = 0.42 - 0.5 * (2.0 * PI * m as f64 / n).cos() + 0.08 * (4.0 * PI * m as f64 / n).cos(); // Blackman
            *f = (sinc * w) as f32;
        }
        let mut limiter = Self {
            ceiling: 10f64.powf(ceiling_dbtp / 20.0) as f32,
            gain_floor: 0.0,
            release: (1.0 - (-1.0 / (release_ms * 0.001 * 96000.0)).exp()) as f32,
            filter,
            history: [[0.0; TAPS_PER_PHASE]; 2],
            delay: Vec::new(),
            delay_at: 0,
            window: VecDeque::new(),
            boxcar: Vec::new(),
            box_at: 0,
            box_sum: 0.0,
            frame: 0,
            gain: 1.0,
            min_gain: 1.0,
        };
        limiter.reset();
        limiter
    }

    /// Leaves peaks beyond this budget for the export's constant gain adjustment.
    pub fn with_max_reduction(mut self, db: f64) -> Self {
        self.gain_floor = 10f64.powf(-db / 20.0) as f32;
        self
    }

    pub fn reset(&mut self) {
        self.history = [[0.0; TAPS_PER_PHASE]; 2];
        self.delay = vec![0.0; latency() as usize * 2];
        self.delay_at = 0;
        self.window.clear();
        self.boxcar = vec![1.0; LOOKAHEAD];
        self.box_at = 0;
        self.box_sum = LOOKAHEAD as f64;
        self.frame = 0;
        self.gain = 1.0;
        self.min_gain = 1.0;
    }

    fn estimate_peak(&self) -> f32 {
        let mut peak = 0.0f32;
        for h in &self.history {
            for phase in 0..4 {
                let acc: f32 = h.iter().enumerate().map(|(j, x)| x * self.filter[phase + 4 * j]).sum();
                peak = peak.max(acc.abs());
            }
            peak = peak.max(h[OVERSAMPLING_DELAY].abs());
        }
        peak
    }

    /// In place; the output is delayed by `latency()` frames.
    pub fn process(&mut self, x: &mut [f32]) {
        let frames = x.len() / 2;
        for i in 0..frames {
            for ch in 0..2 {
                let h = &mut self.history[ch];
                h.copy_within(0..TAPS_PER_PHASE - 1, 1);
                h[0] = x[2 * i + ch];
            }

            // The gain the peak near frame (frame - OVERSAMPLING_DELAY) needs.
            let peak = self.estimate_peak();
            let needed = if peak > self.ceiling { (self.ceiling / peak).max(self.gain_floor) } else { 1.0 };

            // Sliding minimum over the look-ahead window.
            while self.window.back().is_some_and(|&(_, g)| g >= needed) {
                self.window.pop_back();
            }
            self.window.push_back((self.frame, needed));
            while self.window.front().is_some_and(|&(f, _)| f <= self.frame - LOOKAHEAD as i64) {
                self.window.pop_front();
            }
            let minimum = self.window.front().map_or(1.0, |&(_, g)| g);

            // Box filter: the gain ramps down over the look-ahead and reaches the minimum on the peak.
            self.box_sum += f64::from(minimum) - f64::from(self.boxcar[self.box_at]);
            self.boxcar[self.box_at] = minimum;
            self.box_at = (self.box_at + 1) % LOOKAHEAD;
            let smoothed = (self.box_sum / LOOKAHEAD as f64) as f32;

            self.gain = if smoothed < self.gain { smoothed } else { self.gain + (smoothed - self.gain) * self.release };
            self.min_gain = self.min_gain.min(self.gain);

            // Out goes the frame that went in latency() frames ago, scaled.
            let slot = self.delay_at * 2;
            let (out_l, out_r) = (self.delay[slot] * self.gain, self.delay[slot + 1] * self.gain);
            self.delay[slot] = x[2 * i];
            self.delay[slot + 1] = x[2 * i + 1];
            self.delay_at = (self.delay_at + 1) % (self.delay.len() / 2);
            x[2 * i] = out_l;
            x[2 * i + 1] = out_r;
            self.frame += 1;
        }
        // Keep the running sum from drifting.
        if self.frame % 96000 < frames as i64 {
            self.box_sum = self.boxcar.iter().map(|&v| f64::from(v)).sum();
        }
    }

    /// The deepest gain reduction since the last call, in dB (>= 0).
    pub fn take_max_reduction_db(&mut self) -> f64 {
        let db = -20.0 * f64::from(self.min_gain.max(1e-6)).log10();
        self.min_gain = self.gain;
        db
    }
}
