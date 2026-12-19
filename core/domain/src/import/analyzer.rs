//! Measures a 96 kHz interleaved stereo float stream: EBU R 128 loudness, true peak, loudness
//! range, sample peak, the audible span and the momentary loudness series.

use ebur128::{EbuR128, Mode};

use crate::SAMPLE_RATE;
use crate::error::{CoreError, Result};

/// 100 ms at 96 kHz.
pub const LOUDNESS_HOP: i64 = 9600;
pub const SILENT_LUFS: f32 = -200.0;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Measurements {
    pub frames: i64,
    /// NaN when nothing rises above the BS.1770 gate.
    pub integrated_lufs: f64,
    /// NaN for digital silence.
    pub true_peak_dbtp: f64,
    /// NaN when too short to measure.
    pub loudness_range_lu: f64,
    /// NaN for digital silence.
    pub sample_peak_dbfs: f64,
    /// First frame and one past the last frame where either channel exceeds the silence
    /// threshold; 0 and `frames` when it never does.
    pub audible_begin: i64,
    pub audible_end: i64,
    /// Momentary loudness (400 ms window) at the end of every [`LOUDNESS_HOP`] frames, in LUFS;
    /// -200 stands for silence. Where the live start and live end anchors come from.
    pub momentary_lufs: Vec<f32>,
}

pub struct Analyzer {
    meter: EbuR128,
    threshold: f32,
    sample_peak: f32,
    frames: i64,
    first_loud: i64,
    last_loud: i64,
    in_hop: i64,
    momentary: Vec<f32>,
}

fn to_db(linear: f64) -> f64 {
    if linear > 0.0 { 20.0 * linear.log10() } else { f64::NAN }
}

impl Analyzer {
    pub fn new(silence_threshold_dbfs: f64) -> Result<Self> {
        let meter = EbuR128::new(2, SAMPLE_RATE as u32, Mode::M | Mode::I | Mode::LRA | Mode::TRUE_PEAK)
            .map_err(|e| CoreError::internal(format!("loudness meter: {e:?}")))?;
        Ok(Self {
            meter,
            threshold: 10f64.powf(silence_threshold_dbfs / 20.0) as f32,
            sample_peak: 0.0,
            frames: 0,
            first_loud: -1,
            last_loud: -1,
            in_hop: 0,
            momentary: Vec::new(),
        })
    }

    pub fn add(&mut self, interleaved: &[f32]) -> Result<()> {
        let frames = interleaved.len() / 2;
        // Feed the meter in whole hops so the momentary loudness can be read at each boundary.
        let mut done = 0;
        while done < frames {
            let take = (frames - done).min((LOUDNESS_HOP - self.in_hop) as usize);
            self.meter
                .add_frames_f32(&interleaved[2 * done..2 * (done + take)])
                .map_err(|e| CoreError::internal(format!("loudness meter: {e:?}")))?;
            done += take;
            self.in_hop += take as i64;
            if self.in_hop == LOUDNESS_HOP {
                self.in_hop = 0;
                let m = match self.meter.loudness_momentary() {
                    Ok(v) if v.is_finite() => v.max(-200.0) as f32,
                    _ => SILENT_LUFS,
                };
                self.momentary.push(m);
            }
        }
        for (i, frame) in interleaved.as_chunks::<2>().0.iter().enumerate() {
            let a = frame[0].abs().max(frame[1].abs());
            self.sample_peak = self.sample_peak.max(a);
            if a > self.threshold {
                let at = self.frames + i as i64;
                if self.first_loud < 0 {
                    self.first_loud = at;
                }
                self.last_loud = at;
            }
        }
        self.frames += frames as i64;
        Ok(())
    }

    pub fn finish(self) -> Measurements {
        let finite = |r: std::result::Result<f64, ebur128::Error>| r.ok().filter(|v| v.is_finite()).unwrap_or(f64::NAN);
        let true_peak =
            (0..2).filter_map(|ch| self.meter.true_peak(ch).ok()).fold(0.0f64, |acc, v| if v > acc { v } else { acc });
        let (audible_begin, audible_end) =
            if self.first_loud >= 0 { (self.first_loud, self.last_loud + 1) } else { (0, self.frames) };
        Measurements {
            frames: self.frames,
            integrated_lufs: finite(self.meter.loudness_global()),
            loudness_range_lu: finite(self.meter.loudness_range()),
            true_peak_dbtp: to_db(true_peak),
            sample_peak_dbfs: to_db(f64::from(self.sample_peak)),
            audible_begin,
            audible_end,
            momentary_lufs: self.momentary,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn stereo_sine(rate: f64, seconds: f64, frequency: f64, amplitude: f64) -> Vec<f32> {
        let frames = (rate * seconds) as usize;
        let mut out = vec![0.0f32; frames * 2];
        for i in 0..frames {
            let s = (amplitude * (2.0 * std::f64::consts::PI * frequency * i as f64 / rate).sin()) as f32;
            out[2 * i] = s;
            out[2 * i + 1] = s;
        }
        out
    }

    pub fn db(db: f64) -> f64 {
        10f64.powf(db / 20.0)
    }

    fn measure(audio: &[f32]) -> Measurements {
        let mut a = Analyzer::new(-60.0).unwrap();
        a.add(audio).unwrap();
        a.finish()
    }

    #[test]
    fn a_minus_23_dbfs_sine_measures_minus_23_lufs() {
        // EBU Tech 3341, case 1.
        let m = measure(&stereo_sine(96000.0, 20.0, 1000.0, db(-23.0)));
        assert_eq!(m.frames, 20 * 96000);
        assert!((m.integrated_lufs - -23.0).abs() <= 0.1, "{}", m.integrated_lufs);
        assert!((m.true_peak_dbtp - -23.0).abs() <= 0.2, "{}", m.true_peak_dbtp);
        assert!((m.sample_peak_dbfs - -23.0).abs() <= 0.05);
        assert_eq!(m.audible_begin, 1); // sin(0) = 0
        assert_eq!(m.audible_end, m.frames);
        assert_eq!(m.momentary_lufs.len(), 200);
    }

    #[test]
    fn the_audible_span_skips_leading_and_trailing_silence() {
        let mut audio = vec![0.0f32; 3 * 96000 * 2];
        let tone = stereo_sine(96000.0, 1.0, 1000.0, 0.5);
        audio[96000 * 2..96000 * 4].copy_from_slice(&tone);
        let m = measure(&audio);
        assert!((96000..=96001).contains(&m.audible_begin));
        assert!((2 * 96000 - 2..=2 * 96000).contains(&m.audible_end));
    }

    #[test]
    fn digital_silence_is_unmeasurable_not_infinite() {
        let m = measure(&vec![0.0f32; 96000 * 2]);
        assert!(m.integrated_lufs.is_nan());
        assert!(m.true_peak_dbtp.is_nan());
        assert!(m.sample_peak_dbfs.is_nan());
        assert_eq!((m.audible_begin, m.audible_end), (0, 96000));
    }
}
