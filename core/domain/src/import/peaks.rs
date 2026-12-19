//! Waveform summaries (`.peaks` files). Drawing reads only these, never audio.
//!
//! Format (little-endian): "M2PK", u32 version (3), i64 frames,
//! u32 level count, per level (i64 block frames, u64 blocks), then each level's i16 data
//! (per block: ch0 min, ch0 max, ch1 min, ch1 max), then u64 count and the f32 momentary
//! loudness series (from version 2), then u64 count and the i64 beats (from version 3).

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

use crate::error::{CoreError, Result};

const MAGIC: &[u8; 4] = b"M2PK";
const VERSION: u32 = 3;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PeakLevel {
    pub block_frames: i64,
    /// Per block: ch0 min, ch0 max, ch1 min, ch1 max, quantised to full scale = 32767.
    pub data: Vec<i16>,
}

impl PeakLevel {
    pub fn blocks(&self) -> usize {
        self.data.len() / 4
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PeakData {
    pub frames: i64,
    /// Fine first.
    pub levels: Vec<PeakLevel>,
    /// Momentary loudness every `LOUDNESS_HOP` frames. Empty in files from before version 2.
    pub momentary_lufs: Vec<f32>,
    /// The place of every beat found, in frames. None in files from before version 3.
    pub beats: Option<Vec<i64>>,
}

pub const FINE_BLOCK: i64 = 256;
pub const COARSE_BLOCK: i64 = 4096;

fn quantise(v: f32) -> i16 {
    (f64::from(v) * 32767.0).round().clamp(-32767.0, 32767.0) as i16
}

fn truncated(path: &Path) -> CoreError {
    CoreError::internal(format!("peak file is truncated: {}", path.display()))
}

fn corrupt(path: &Path) -> CoreError {
    CoreError::internal(format!("corrupt peak file: {}", path.display()))
}

struct Reader<R: Read> {
    inner: R,
}

impl<R: Read> Reader<R> {
    fn bytes<const N: usize>(&mut self) -> std::io::Result<[u8; N]> {
        let mut b = [0u8; N];
        self.inner.read_exact(&mut b)?;
        Ok(b)
    }
    fn u32(&mut self) -> std::io::Result<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn i64(&mut self) -> std::io::Result<i64> {
        Ok(i64::from_le_bytes(self.bytes()?))
    }
    fn u64(&mut self) -> std::io::Result<u64> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }
}

impl PeakData {
    pub fn save(&self, path: &Path) -> Result<()> {
        let cannot = |e: std::io::Error| CoreError::internal(format!("cannot write {}: {e}", path.display()));
        let mut out = BufWriter::new(File::create(path).map_err(cannot)?);
        let mut bytes = Vec::with_capacity(64);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&self.frames.to_le_bytes());
        bytes.extend_from_slice(&(self.levels.len() as u32).to_le_bytes());
        for level in &self.levels {
            bytes.extend_from_slice(&level.block_frames.to_le_bytes());
            bytes.extend_from_slice(&(level.blocks() as u64).to_le_bytes());
        }
        out.write_all(&bytes).map_err(cannot)?;
        for level in &self.levels {
            let raw: Vec<u8> = level.data.iter().flat_map(|v| v.to_le_bytes()).collect();
            out.write_all(&raw).map_err(cannot)?;
        }
        out.write_all(&(self.momentary_lufs.len() as u64).to_le_bytes()).map_err(cannot)?;
        let raw: Vec<u8> = self.momentary_lufs.iter().flat_map(|v| v.to_le_bytes()).collect();
        out.write_all(&raw).map_err(cannot)?;
        let beats = self.beats.as_deref().unwrap_or_default();
        out.write_all(&(beats.len() as u64).to_le_bytes()).map_err(cannot)?;
        let raw: Vec<u8> = beats.iter().flat_map(|v| v.to_le_bytes()).collect();
        out.write_all(&raw).map_err(cannot)?;
        out.flush().map_err(cannot)?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|e| CoreError::internal(format!("cannot open {}: {e}", path.display())))?;
        let mut r = Reader { inner: BufReader::new(file) };
        let magic: [u8; 4] = r.bytes().map_err(|_| truncated(path))?;
        if &magic != MAGIC {
            return Err(CoreError::internal(format!("not a Mix2DO peak file: {}", path.display())));
        }
        let version = r.u32().map_err(|_| truncated(path))?;
        if !(1..=VERSION).contains(&version) {
            return Err(CoreError::internal(format!("unsupported peak file version: {}", path.display())));
        }
        let mut data = PeakData { frames: r.i64().map_err(|_| truncated(path))?, ..PeakData::default() };
        let count = r.u32().map_err(|_| truncated(path))?;
        if count > 8 {
            return Err(corrupt(path));
        }
        let mut blocks = Vec::new();
        for _ in 0..count {
            let block_frames = r.i64().map_err(|_| truncated(path))?;
            let n = r.u64().map_err(|_| truncated(path))?;
            if block_frames <= 0 || n > (1u64 << 32) {
                return Err(corrupt(path));
            }
            data.levels.push(PeakLevel { block_frames, data: Vec::new() });
            blocks.push(n);
        }
        for (level, n) in data.levels.iter_mut().zip(blocks) {
            let mut raw = vec![0u8; n as usize * 4 * 2];
            r.inner.read_exact(&mut raw).map_err(|_| truncated(path))?;
            level.data = raw.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        }
        if version >= 2 {
            let n = r.u64().map_err(|_| truncated(path))?;
            if n > (1u64 << 28) {
                return Err(corrupt(path));
            }
            let mut raw = vec![0u8; n as usize * 4];
            r.inner.read_exact(&mut raw).map_err(|_| truncated(path))?;
            data.momentary_lufs = raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        }
        if version >= 3 {
            let n = r.u64().map_err(|_| truncated(path))?;
            if n > (1u64 << 24) {
                return Err(corrupt(path));
            }
            let mut raw = vec![0u8; n as usize * 8];
            r.inner.read_exact(&mut raw).map_err(|_| truncated(path))?;
            data.beats = Some(raw.as_chunks::<8>().0.iter().map(|b| i64::from_le_bytes(*b)).collect());
        }
        Ok(data)
    }

    /// For each column, the min and max over both channels (-1..1) of the frames
    /// `[first_frame + c * frames_per_column, first_frame + (c + 1) * frames_per_column)`.
    /// Columns outside the track are 0.
    pub fn columns(&self, first_frame: i64, frames_per_column: f64, mins: &mut [f32], maxs: &mut [f32]) {
        mins.fill(0.0);
        maxs.fill(0.0);
        if self.levels.is_empty() || frames_per_column.is_nan() || frames_per_column <= 0.0 {
            return;
        }
        // The coarsest level whose blocks still fit inside one column.
        let mut level = &self.levels[0];
        for candidate in &self.levels {
            if candidate.block_frames as f64 <= frames_per_column && candidate.block_frames > level.block_frames {
                level = candidate;
            }
        }
        let block_count = level.blocks() as i64;
        let bs = level.block_frames as f64;
        for c in 0..mins.len().min(maxs.len()) {
            let a = first_frame as f64 + c as f64 * frames_per_column;
            let b = a + frames_per_column;
            if b <= 0.0 || a >= self.frames as f64 {
                continue;
            }
            let first = (a.max(0.0) / bs).floor() as i64;
            let last = (first + 1).max((b / bs).ceil() as i64);
            let first = first.clamp(0, block_count);
            let last = last.clamp(0, block_count);
            if first >= last {
                continue;
            }
            let mut lo: i16 = 32767;
            let mut hi: i16 = -32767;
            for k in first..last {
                let v = &level.data[4 * k as usize..4 * k as usize + 4];
                lo = lo.min(v[0]).min(v[2]);
                hi = hi.max(v[1]).max(v[3]);
            }
            mins[c] = f32::from(lo) / 32767.0;
            maxs[c] = f32::from(hi) / 32767.0;
        }
    }
}

#[derive(Default)]
pub struct PeakBuilder {
    fine: Vec<i16>,
    min: [f32; 2],
    max: [f32; 2],
    in_block: i64,
    frames: i64,
}

impl PeakBuilder {
    pub fn add(&mut self, interleaved: &[f32]) {
        for frame in interleaved.as_chunks::<2>().0 {
            for (ch, &s) in frame.iter().enumerate() {
                if self.in_block == 0 {
                    self.min[ch] = s;
                    self.max[ch] = s;
                } else {
                    self.min[ch] = self.min[ch].min(s);
                    self.max[ch] = self.max[ch].max(s);
                }
            }
            self.in_block += 1;
            if self.in_block == FINE_BLOCK {
                self.flush_block();
            }
        }
        self.frames += (interleaved.len() / 2) as i64;
    }

    fn flush_block(&mut self) {
        self.fine.extend([quantise(self.min[0]), quantise(self.max[0]), quantise(self.min[1]), quantise(self.max[1])]);
        self.in_block = 0;
    }

    pub fn finish(mut self) -> PeakData {
        if self.in_block > 0 {
            self.flush_block();
        }
        // The coarse level is built from the fine one: 16 fine blocks make one coarse block.
        let ratio = (COARSE_BLOCK / FINE_BLOCK) as usize;
        let fine_blocks = self.fine.len() / 4;
        let mut coarse = Vec::with_capacity(fine_blocks / ratio * 4 + 4);
        for b in (0..fine_blocks).step_by(ratio) {
            let f = &self.fine;
            let mut v = [f[4 * b], f[4 * b + 1], f[4 * b + 2], f[4 * b + 3]];
            for k in b + 1..(b + ratio).min(fine_blocks) {
                v[0] = v[0].min(f[4 * k]);
                v[1] = v[1].max(f[4 * k + 1]);
                v[2] = v[2].min(f[4 * k + 2]);
                v[3] = v[3].max(f[4 * k + 3]);
            }
            coarse.extend(v);
        }
        PeakData {
            frames: self.frames,
            levels: vec![
                PeakLevel { block_frames: FINE_BLOCK, data: self.fine },
                PeakLevel { block_frames: COARSE_BLOCK, data: coarse },
            ],
            momentary_lufs: Vec::new(),
            beats: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Left ramps from -1 towards +1; right is minus half of it.
    fn ramp(frames: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; frames * 2];
        for i in 0..frames {
            let v = -1.0 + 2.0 * i as f32 / frames as f32;
            out[2 * i] = v;
            out[2 * i + 1] = -v * 0.5;
        }
        out
    }

    #[test]
    fn makes_a_fine_and_a_coarse_level_including_a_partial_last_block() {
        let audio = ramp(5000);
        let mut b = PeakBuilder::default();
        b.add(&audio[..6000]);
        b.add(&audio[6000..]);
        let data = b.finish();
        assert_eq!(data.frames, 5000);
        assert_eq!(data.levels.len(), 2);
        assert_eq!((data.levels[0].block_frames, data.levels[0].blocks()), (256, 20));
        assert_eq!((data.levels[1].block_frames, data.levels[1].blocks()), (4096, 2));
        assert_eq!(data.levels[0].data[0], -32767);
        assert_eq!(data.levels[1].data[1], data.levels[0].data[4 * 15 + 1]);
    }

    #[test]
    fn round_trips_through_a_file_and_rejects_others() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = PeakBuilder::default();
        b.add(&ramp(10000));
        let mut data = b.finish();
        data.momentary_lufs = vec![-14.0, -200.0, -23.5];
        data.beats = Some(vec![480, 48_500]);
        data.save(&dir.path().join("t.peaks")).unwrap();
        assert_eq!(PeakData::load(&dir.path().join("t.peaks")).unwrap(), data);

        std::fs::write(dir.path().join("bad.peaks"), "not a peak file at all").unwrap();
        assert!(PeakData::load(&dir.path().join("bad.peaks")).is_err());
    }

    #[test]
    fn columns_combine_both_channels_and_leave_outside_columns_at_zero() {
        let mut b = PeakBuilder::default();
        b.add(&ramp(8192));
        let data = b.finish();
        let (mut lo, mut hi) = ([0.0f32; 4], [0.0f32; 4]);
        data.columns(0, 4096.0, &mut lo, &mut hi);
        assert!((lo[0] - -1.0).abs() < 0.001);
        assert!((hi[0] - 0.5).abs() < 0.001);
        assert!((hi[1] - 1.0).abs() < 0.002);
        assert_eq!((lo[2], hi[3]), (0.0, 0.0));
        data.columns(-1000, 500.0, &mut lo, &mut hi);
        assert_eq!((lo[0], hi[0]), (0.0, 0.0));
        assert!(lo[2] < 0.0);
    }
}
