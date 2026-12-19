//! Single-producer, single-consumer ring of interleaved stereo float frames. The producer is
//! the engine thread, the consumer the audio callback; neither ever blocks or allocates.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU64, Ordering};

pub struct SpscRing {
    buffer: Box<[UnsafeCell<f32>]>,
    capacity: usize,
    read: AtomicU64,
    write: AtomicU64,
}

// SAFETY: the producer only writes the free region and the consumer only reads the filled
// region; the acquire/release pairs on `read` and `write` order those accesses, so no cell is
// touched by both sides at once. Callers keep to one producer and one consumer.
unsafe impl Sync for SpscRing {}

impl SpscRing {
    pub fn new(capacity_frames: usize) -> Self {
        let buffer = (0..capacity_frames * 2).map(|_| UnsafeCell::new(0.0)).collect();
        Self { buffer, capacity: capacity_frames, read: AtomicU64::new(0), write: AtomicU64::new(0) }
    }

    /// Frames queued.
    pub fn len(&self) -> usize {
        (self.write.load(Ordering::Acquire) - self.read.load(Ordering::Acquire)) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Producer. Returns frames written (fewer when full).
    pub fn write(&self, frames: &[f32]) -> usize {
        let w = self.write.load(Ordering::Relaxed);
        let r = self.read.load(Ordering::Acquire);
        let count = (frames.len() / 2).min(self.capacity - (w - r) as usize);
        for (i, &value) in frames.iter().enumerate().take(count * 2) {
            let at = ((w as usize % self.capacity) * 2 + i) % (self.capacity * 2);
            // SAFETY: this slot is in the free region, which only the producer touches.
            unsafe { *self.buffer[at].get() = value };
        }
        self.write.store(w + count as u64, Ordering::Release);
        count
    }

    /// Consumer. Returns frames read (fewer when empty).
    pub fn read(&self, frames: &mut [f32]) -> usize {
        let r = self.read.load(Ordering::Relaxed);
        let w = self.write.load(Ordering::Acquire);
        let count = (frames.len() / 2).min((w - r) as usize);
        for (i, out) in frames.iter_mut().enumerate().take(count * 2) {
            let at = ((r as usize % self.capacity) * 2 + i) % (self.capacity * 2);
            // SAFETY: this slot is in the filled region, which only the consumer touches.
            *out = unsafe { *self.buffer[at].get() };
        }
        self.read.store(r + count as u64, Ordering::Release);
        count
    }

    /// Consumer: discards everything written so far.
    pub fn drop_all(&self) {
        self.read.store(self.write.load(Ordering::Acquire), Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_and_reports_fill() {
        let ring = SpscRing::new(5);
        let input: Vec<f32> = (0..8).map(|v| v as f32).collect();
        assert_eq!(ring.write(&input), 4);
        let mut out = [0.0f32; 6];
        assert_eq!(ring.read(&mut out), 3);
        assert_eq!(out, [0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
        assert_eq!(ring.write(&[10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0]), 4);
        assert_eq!(ring.len(), 5);
        let mut all = [0.0f32; 10];
        assert_eq!(ring.read(&mut all), 5);
        assert_eq!(all, [6.0, 7.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0]);
        ring.write(&[1.0, 1.0]);
        ring.drop_all();
        assert!(ring.is_empty());
    }
}
