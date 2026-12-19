//! Streaming stereo resampler between fixed rates (rubato's synchronous FFT resampler, its
//! highest-quality choice for a fixed ratio). Used at import (source rate to 96 kHz) and in
//! playback (96 kHz to the device rate).
//!
//! The resampler's own delay is trimmed from the start of the output, so output frame k lines
//! up with input time k / output rate; `finish` flushes the tail so the whole output is exactly
//! `round(input frames * output rate / input rate)` frames long.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler};

use crate::error::{CoreError, Result};

pub struct StreamResampler {
    inner: Fft<f32>,
    input_rate: u64,
    output_rate: u64,
    pending: Vec<f32>,
    out: Vec<f32>,
    /// Output frames still to drop (the resampler's delay).
    skip: usize,
    input_frames: u64,
    output_frames: u64,
}

fn err(e: impl std::fmt::Display) -> CoreError {
    CoreError::internal(format!("resampler: {e}"))
}

impl StreamResampler {
    pub fn new(input_rate: u32, output_rate: u32) -> Result<Self> {
        let inner =
            Fft::<f32>::new(input_rate as usize, output_rate as usize, 1024, 2, FixedSync::Input).map_err(err)?;
        let skip = inner.output_delay();
        Ok(Self {
            inner,
            input_rate: u64::from(input_rate),
            output_rate: u64::from(output_rate),
            pending: Vec::new(),
            out: Vec::new(),
            skip,
            input_frames: 0,
            output_frames: 0,
        })
    }

    fn run(&mut self) -> Result<()> {
        loop {
            let need = self.inner.input_frames_next();
            if self.pending.len() / 2 < need {
                return Ok(());
            }
            let max = self.inner.output_frames_max();
            let at = self.out.len();
            self.out.resize(at + max * 2, 0.0);
            let source = InterleavedSlice::new(&self.pending[..], 2, self.pending.len() / 2).map_err(err)?;
            let mut target = InterleavedSlice::new_mut(&mut self.out[at..], 2, max).map_err(err)?;
            let (used, made) =
                self.inner.process_into_buffer(&source, &mut target, Some(&Indexing::new())).map_err(err)?;
            self.out.truncate(at + made * 2);
            self.pending.drain(..used * 2);
            // Trim the start-up delay.
            let drop_now = self.skip.min(made);
            if drop_now > 0 {
                self.out.drain(at..at + drop_now * 2);
                self.skip -= drop_now;
            }
        }
    }

    /// Appends interleaved stereo input and returns whatever output is ready.
    pub fn process(&mut self, input: &[f32]) -> Result<&[f32]> {
        self.pending.extend_from_slice(input);
        self.input_frames += (input.len() / 2) as u64;
        self.out.clear();
        self.run()?;
        self.output_frames += (self.out.len() / 2) as u64;
        Ok(&self.out)
    }

    /// Flushes the tail: returns the last of the output, so the total is the input's length at
    /// the output rate.
    pub fn finish(&mut self) -> Result<&[f32]> {
        let expected = (self.input_frames * self.output_rate + self.input_rate / 2) / self.input_rate;
        self.out.clear();
        let mut guard = 0;
        while self.output_frames + ((self.out.len() / 2) as u64) < expected && guard < 64 {
            let need = self.inner.input_frames_next();
            self.pending.resize(self.pending.len() + need * 2, 0.0);
            let before = self.out.len();
            self.run()?;
            if self.out.len() == before {
                guard += 1;
            }
        }
        let missing = expected.saturating_sub(self.output_frames) as usize;
        self.out.truncate(missing.min(self.out.len() / 2) * 2);
        self.output_frames += (self.out.len() / 2) as u64;
        Ok(&self.out)
    }

    pub fn reset(&mut self) {
        self.inner.reset();
        self.pending.clear();
        self.skip = self.inner.output_delay();
        self.input_frames = 0;
        self.output_frames = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::analyzer::tests::stereo_sine;

    fn rms(v: &[f32], skip_frames: usize) -> f64 {
        let body = &v[skip_frames * 2..v.len() - skip_frames * 2];
        (body.iter().map(|&s| f64::from(s) * f64::from(s)).sum::<f64>() / body.len() as f64).sqrt()
    }

    fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
        let mut r = StreamResampler::new(from, to).unwrap();
        let mut out = Vec::new();
        let mut at = 0;
        let mut chunk = 1000usize;
        while at < input.len() / 2 {
            let n = chunk.min(input.len() / 2 - at);
            out.extend_from_slice(r.process(&input[at * 2..(at + n) * 2]).unwrap());
            at += n;
            chunk = chunk * 3 % 7919 + 1;
        }
        out.extend_from_slice(r.finish().unwrap());
        out
    }

    #[test]
    fn keeps_exact_length_level_and_timing_when_fed_in_odd_sized_chunks() {
        for (from, to) in [(44100u32, 96000u32), (48000, 96000), (96000, 48000), (96000, 44100), (22050, 96000)] {
            let input = stereo_sine(f64::from(from), 3.0, 1000.0, 0.5);
            let out = resample(&input, from, to);
            let expected = (3 * to) as usize;
            assert_eq!(out.len() / 2, expected, "{from} -> {to}");
            let skip = to as usize / 10;
            assert!((rms(&out, skip) - rms(&input, from as usize / 10)).abs() < 0.001, "{from} -> {to}");
            // No delay: the sine's phase lines up with the input's at the same time.
            let t = 1.5f64;
            let expected_sample = 0.5 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin();
            let k = (t * f64::from(to)).round() as usize;
            // Within one output sample of timing (the sine's steepest slope over one sample).
            let one_sample = 0.5 * 2.0 * std::f64::consts::PI * 1000.0 / f64::from(to);
            assert!((f64::from(out[2 * k]) - expected_sample).abs() < one_sample, "{from} -> {to}: {}", out[2 * k]);
        }
    }
}
