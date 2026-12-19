//! Sums a render plan into 96 kHz stereo float, one block at a time.
//!
//! Each sound keeps an open reader while it plays, so consecutive blocks read sequentially. When
//! a sound's place jumps (an edit moved it, or it was removed) the last sample it played ramps
//! to silence over 5 ms and the sound resumes at its new place with a 5 ms fade-in, so edits
//! during playback don't click.

use std::collections::HashMap;
use std::path::PathBuf;

use super::render_plan::{PlanVoice, RenderPlan};
use crate::model::Frames;
use crate::source::AudioReader;

/// 5 ms.
pub const DECLICK_FRAMES: usize = 480;

/// Readers idle this many blocks (about 2 s of 10 ms blocks) are closed.
const IDLE_BLOCKS: u64 = 200;

#[derive(Default)]
struct Voice {
    reader: Option<AudioReader>,
    /// Mix time the voice would continue at.
    next: Frames,
    /// Its last output sample.
    last: [f32; 2],
    /// The last block it sounded in.
    played: u64,
    /// The last block it was in the plan or prepared.
    seen: u64,
    failed: bool,
}

struct Declick {
    from: [f32; 2],
    left: usize,
}

pub struct Mixer {
    voices: HashMap<u64, Voice>,
    declicks: Vec<Declick>,
    scratch: Vec<f32>,
    failures: Vec<PathBuf>,
    block: u64,
}

impl Default for Mixer {
    fn default() -> Self {
        Self { voices: HashMap::new(), declicks: Vec::new(), scratch: Vec::new(), failures: Vec::new(), block: 1 }
    }
}

impl Mixer {
    fn open<'a>(voices: &'a mut HashMap<u64, Voice>, failures: &mut Vec<PathBuf>, v: &PlanVoice) -> &'a mut Voice {
        let s = voices.entry(v.key).or_insert_with(|| Voice { next: -1, ..Voice::default() });
        if s.reader.is_none() && !s.failed {
            match AudioReader::open(&v.file) {
                Ok(r) => s.reader = Some(r),
                Err(_) => {
                    s.failed = true;
                    failures.push(v.file.clone());
                }
            }
        }
        s
    }

    /// Opens and positions readers for sounds starting in `[pos, pos + lookahead)`, so starting
    /// them later doesn't wait on the disk.
    pub fn prepare(&mut self, plan: &RenderPlan, pos: Frames, lookahead: Frames) {
        for v in &plan.voices {
            if v.start >= pos + lookahead {
                break;
            }
            if v.start < pos {
                continue;
            }
            let block = self.block;
            let s = Self::open(&mut self.voices, &mut self.failures, v);
            s.seen = block;
            if let Some(r) = s.reader.as_mut()
                && s.next != v.start
                && r.seek(v.source_start).is_ok()
            {
                s.next = v.start;
            }
        }
    }

    /// Renders frames `[pos, pos + out.len() / 2)` into `out` (overwritten). No master gain or
    /// limiting.
    pub fn render(&mut self, plan: &RenderPlan, pos: Frames, out: &mut [f32]) {
        self.block += 1;
        let block = self.block;
        out.fill(0.0);
        let frames = out.len() / 2;
        let block_end = pos + frames as Frames;
        self.scratch.resize(frames * 2, 0.0);

        for v in &plan.voices {
            if v.start >= block_end {
                break;
            }
            if v.end <= pos {
                continue;
            }
            let s = Self::open(&mut self.voices, &mut self.failures, v);
            s.seen = block;
            let Some(reader) = s.reader.as_mut() else { continue };

            let t0 = pos.max(v.start);
            let t1 = block_end.min(v.end);
            let source = v.source_start + (t0 - v.start);
            let continuous = s.next == t0 && reader.position() == source;
            if !continuous {
                if s.played == block - 1 {
                    self.declicks.push(Declick { from: s.last, left: DECLICK_FRAMES });
                }
                if reader.seek(source).is_err() {
                    if !s.failed {
                        self.failures.push(v.file.clone());
                        s.failed = true;
                    }
                    continue;
                }
            }
            // Coming in mid-sound (after a jump or a seek) fades in; a sound's own start does not.
            let fade_in = !continuous && t0 != v.start;

            let n = (t1 - t0) as usize;
            let scratch = &mut self.scratch[..2 * n];
            let got = reader.read(scratch);
            if (got != n || reader.had_decode_error()) && !s.failed {
                self.failures.push(v.file.clone());
                s.failed = true;
            }
            scratch[2 * got..].fill(0.0);

            let offset = (t0 - pos) as usize * 2;
            let dst = &mut out[offset..offset + 2 * n];
            let mut g = 0.0f32;
            for i in 0..n {
                g = v.gain_at(t0 + i as Frames);
                if fade_in && i < DECLICK_FRAMES {
                    g *= i as f32 / DECLICK_FRAMES as f32;
                }
                dst[2 * i] += scratch[2 * i] * g;
                dst[2 * i + 1] += scratch[2 * i + 1] * g;
            }
            if n > 0 {
                s.last = [scratch[2 * (n - 1)] * g, scratch[2 * (n - 1) + 1] * g];
            }
            s.next = t1;
            s.played = block;
        }

        // Sounds that played last block but stopped short of their end (moved or removed) ramp out.
        let declicks = &mut self.declicks;
        self.voices.retain(|key, s| {
            if s.played == block - 1 {
                let ended_naturally = plan.voices.iter().find(|v| v.key == *key).is_some_and(|v| s.next == v.end);
                if !ended_naturally {
                    declicks.push(Declick { from: s.last, left: DECLICK_FRAMES });
                }
            }
            block - s.seen <= IDLE_BLOCKS
        });

        for d in &mut self.declicks {
            let n = frames.min(d.left);
            for i in 0..n {
                let k = (d.left - i) as f32 / DECLICK_FRAMES as f32;
                out[2 * i] += d.from[0] * k;
                out[2 * i + 1] += d.from[1] * k;
            }
            d.left -= n;
        }
        self.declicks.retain(|d| d.left > 0);
    }

    /// Forgets every sound's continuity (after a seek): nothing ramps out. Files that could not be
    /// read are tried again; they may be back.
    pub fn reset(&mut self) {
        self.voices.retain(|_, s| !s.failed);
        for s in self.voices.values_mut() {
            s.played = 0;
            s.next = -1;
        }
        self.declicks.clear();
    }

    /// Sounds whose file could not be read since the last call (each reported once).
    pub fn take_failures(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.failures)
    }
}
