//! Plays render plans through the default output device (shared-mode WASAPI through cpal).
//!
//! An engine thread renders the plan in 10 ms blocks (mixer, master gain, true-peak limiter),
//! resamples to the device rate and keeps about 100 ms queued in a lock-free ring. The audio
//! callback only copies from the ring, so it never waits, allocates or touches the disk. A new
//! plan takes effect at the next block, so edits are heard within about 100 ms.
//!
//! With `null_audio` the output is a silent stand-in device that consumes audio in real time
//! (for tests without a sound card).

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use super::limiter::{self, TruePeakLimiter};
use super::mixer::Mixer;
use super::render_plan::{CEILING_DBTP, RenderPlan};
use super::resampler::StreamResampler;
use super::ring::SpscRing;
use crate::SAMPLE_RATE;
use crate::error::{CoreError, Result};
use crate::lock;
use crate::model::Frames;

/// 10 ms at 96 kHz.
pub const BLOCK_FRAMES: usize = 960;

/// Readers for sounds starting this soon are opened while the ring is full.
const PREPARE_LOOKAHEAD: Frames = 3 * SAMPLE_RATE;

/// The null device's rate.
const NULL_RATE: u32 = 48000;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TransportState {
    pub playing: bool,
    /// The mix time being heard (the cursor when stopped).
    pub position: Frames,
    pub length: Frames,
    /// Output peaks per channel since the last call; -200 is silence.
    pub peak_db: [f64; 2],
    /// The limiter's deepest reduction since the last call (>= 0).
    pub gain_reduction_db: f64,
    pub master_gain_db: f64,
    /// 0 until the device has been opened.
    pub device_rate: u32,
    pub underruns: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    End,
    DeviceLost,
}

pub type StoppedSink = Box<dyn Fn(StopReason, Frames) + Send + Sync>;

/// Shared with the audio callback; lock-free.
#[derive(Default)]
struct Meters {
    flush_request: AtomicU64,
    flush_ack: AtomicU64,
    /// Device frames played since the last start or seek.
    consumed: AtomicI64,
    underruns: AtomicU64,
    stopping: AtomicBool,
    device_lost: AtomicBool,
    /// Everything rendered: running dry is the end, not an underrun.
    draining: AtomicBool,
    peak: [AtomicU32; 2],
    reduction_db: AtomicU32,
}

fn raise_max(target: &AtomicU32, value: f32) {
    let mut current = target.load(Ordering::Relaxed);
    while value > f32::from_bits(current) {
        match target.compare_exchange_weak(current, value.to_bits(), Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return,
            Err(seen) => current = seen,
        }
    }
}

fn take(target: &AtomicU32) -> f32 {
    f32::from_bits(target.swap(0f32.to_bits(), Ordering::Relaxed))
}

fn to_db(linear: f32) -> f64 {
    if linear > 0.0 { 20.0 * f64::from(linear).log10() } else { -200.0 }
}

/// The audio callback: copies from the ring and counts.
fn on_audio(meters: &Meters, ring: &SpscRing, out: &mut [f32]) {
    // A seek asks for everything queued to be dropped; only this thread may do that.
    let request = meters.flush_request.load(Ordering::Acquire);
    if request != meters.flush_ack.load(Ordering::Relaxed) {
        ring.drop_all();
        meters.consumed.store(0, Ordering::Relaxed);
        meters.flush_ack.store(request, Ordering::Release);
    }
    let frames = out.len() / 2;
    let got = ring.read(out);
    if got < frames {
        out[got * 2..].fill(0.0);
        // Running dry after the first audio arrived, and before the end, is an underrun.
        if meters.consumed.load(Ordering::Relaxed) > 0 && !meters.draining.load(Ordering::Relaxed) {
            meters.underruns.fetch_add(1, Ordering::Relaxed);
        }
    }
    meters.consumed.fetch_add(got as i64, Ordering::Relaxed);
}

struct State {
    plan: Option<Arc<RenderPlan>>,
    playing: bool,
    reset_pending: bool,
    seek_request: Option<Frames>,
    /// Where playback starts when stopped.
    cursor: Frames,
    /// Mix time of the first frame the device plays after a start or seek.
    base: Frames,
    /// Next mix frame to render.
    render_pos: Frames,
    /// The open device's rate, 0 before the first play.
    rate: u32,
    ring: Option<Arc<SpscRing>>,
    target_fill: usize,
    quit: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    meters: Arc<Meters>,
    device: Mutex<Option<Output>>,
    on_stopped: StoppedSink,
    null_audio: bool,
}

/// A silent device that consumes `NULL_RATE` frames a second.
struct NullOutput {
    running: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for NullOutput {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

enum Output {
    Device(cpal::Stream),
    Null(NullOutput),
}

impl Output {
    fn start(&self) -> Result<()> {
        match self {
            Output::Device(s) => {
                s.play().map_err(|e| CoreError::internal(format!("the audio device could not be started: {e}")))
            }
            Output::Null(n) => {
                n.running.store(true, Ordering::SeqCst);
                Ok(())
            }
        }
    }

    fn stop(&self) {
        match self {
            Output::Device(s) => {
                let _ = s.pause();
            }
            Output::Null(n) => n.running.store(false, Ordering::SeqCst),
        }
    }
}

pub struct Playback {
    shared: Arc<Shared>,
    engine: Option<JoinHandle<()>>,
}

impl Playback {
    pub fn new(on_stopped: StoppedSink, null_audio: bool) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                plan: None,
                playing: false,
                reset_pending: false,
                seek_request: None,
                cursor: 0,
                base: 0,
                render_pos: 0,
                rate: 0,
                ring: None,
                target_fill: 0,
                quit: false,
            }),
            wake: Condvar::new(),
            meters: Arc::new(Meters::default()),
            device: Mutex::new(None),
            on_stopped,
            null_audio,
        });
        let engine_shared = Arc::clone(&shared);
        let engine = std::thread::Builder::new()
            .name("mixcore playback".into())
            .spawn(move || engine_loop(&engine_shared))
            .expect("playback engine thread");
        Self { shared, engine: Some(engine) }
    }

    pub fn set_plan(&self, plan: Arc<RenderPlan>) {
        let mut s = lock(&self.shared.state);
        if !s.playing {
            s.cursor = s.cursor.clamp(0, plan.length);
        }
        s.plan = Some(plan);
    }

    /// Opens the default output device if it is not open yet. Caller holds the state lock.
    fn open_device(&self, s: &mut State) -> Result<()> {
        let mut device = lock(&self.shared.device);
        if device.is_some() {
            return Ok(());
        }
        let (output, rate, ring) =
            if self.shared.null_audio { open_null(&self.shared.meters) } else { open_cpal(&self.shared)? };
        s.rate = rate;
        s.ring = Some(ring);
        s.target_fill = rate as usize / 10; // keep 100 ms queued
        *device = Some(output);
        Ok(())
    }

    /// Starts at `from` (the cursor if `None`), or jumps there if already playing. Fails when
    /// there is no output device.
    pub fn play(&self, from: Option<Frames>) -> Result<()> {
        let mut s = lock(&self.shared.state);
        let length = s.plan.as_ref().map_or(0, |p| p.length);
        if s.playing {
            if let Some(f) = from {
                s.seek_request = Some(f.clamp(0, length));
                self.shared.wake.notify_all();
            }
            return Ok(());
        }
        self.open_device(&mut s)?;
        let mut start = from.unwrap_or(s.cursor).clamp(0, length);
        if start >= length {
            start = 0; // at the end: play from the top
        }
        let m = &self.shared.meters;
        // The device is stopped, so nothing reads the ring: it can be emptied from here.
        if let Some(ring) = &s.ring {
            ring.drop_all();
        }
        m.flush_ack.store(m.flush_request.load(Ordering::SeqCst), Ordering::SeqCst);
        m.consumed.store(0, Ordering::SeqCst);
        m.underruns.store(0, Ordering::SeqCst);
        m.device_lost.store(false, Ordering::SeqCst);
        m.stopping.store(false, Ordering::SeqCst);
        m.draining.store(false, Ordering::SeqCst);
        s.base = start;
        s.render_pos = start;
        s.cursor = start;
        s.reset_pending = true;
        s.playing = true;
        drop(s);
        self.shared.wake.notify_all();

        let started = lock(&self.shared.device).as_ref().map_or(Ok(()), Output::start);
        if let Err(e) = started {
            lock(&self.shared.state).playing = false;
            return Err(e);
        }
        Ok(())
    }

    pub fn stop(&self) {
        {
            let mut s = lock(&self.shared.state);
            if !s.playing {
                return;
            }
            s.cursor = heard_position(&s, &self.shared.meters);
            s.playing = false;
        }
        self.shared.meters.stopping.store(true, Ordering::SeqCst);
        if let Some(d) = lock(&self.shared.device).as_ref() {
            d.stop();
        }
    }

    /// Moves the cursor, or the playing position.
    pub fn seek(&self, to: Frames) {
        let mut s = lock(&self.shared.state);
        let length = s.plan.as_ref().map_or(0, |p| p.length);
        let to = to.clamp(0, length);
        if s.playing {
            s.seek_request = Some(to);
            self.shared.wake.notify_all();
        } else {
            s.cursor = to;
        }
    }

    /// Reading it resets the peak and gain-reduction meters.
    pub fn state(&self) -> TransportState {
        let s = lock(&self.shared.state);
        let m = &self.shared.meters;
        TransportState {
            playing: s.playing,
            position: heard_position(&s, m),
            length: s.plan.as_ref().map_or(0, |p| p.length),
            master_gain_db: s.plan.as_ref().map_or(0.0, |p| p.master_gain_db),
            peak_db: [to_db(take(&m.peak[0])), to_db(take(&m.peak[1]))],
            gain_reduction_db: f64::from(take(&m.reduction_db)),
            device_rate: s.rate,
            underruns: m.underruns.load(Ordering::Relaxed),
        }
    }

    /// Stops the engine and closes the device. Idempotent.
    pub fn shutdown(&mut self) {
        {
            let mut s = lock(&self.shared.state);
            s.playing = false;
            s.quit = true;
        }
        self.shared.wake.notify_all();
        if let Some(t) = self.engine.take() {
            let _ = t.join();
        }
        self.shared.meters.stopping.store(true, Ordering::SeqCst);
        if let Some(d) = lock(&self.shared.device).take() {
            d.stop();
        }
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn heard_position(s: &State, m: &Meters) -> Frames {
    if !s.playing {
        return s.cursor;
    }
    let played = m.consumed.load(Ordering::Relaxed);
    let heard = s.base + played * SAMPLE_RATE / Frames::from(s.rate.max(1)) - limiter::latency();
    heard.clamp(s.base, s.base.max(s.render_pos))
}

fn open_null(meters: &Arc<Meters>) -> (Output, u32, Arc<SpscRing>) {
    let ring = Arc::new(SpscRing::new(NULL_RATE as usize / 2));
    let running = Arc::new(AtomicBool::new(false));
    let quit = Arc::new(AtomicBool::new(false));
    let thread = {
        let (ring, meters, running, quit) =
            (Arc::clone(&ring), Arc::clone(meters), Arc::clone(&running), Arc::clone(&quit));
        std::thread::Builder::new()
            .name("mixcore null audio".into())
            .spawn(move || {
                let period = Duration::from_millis(10);
                let mut buffer = vec![0.0f32; NULL_RATE as usize / 100 * 2];
                let mut next = std::time::Instant::now();
                while !quit.load(Ordering::SeqCst) {
                    next += period;
                    if running.load(Ordering::SeqCst) {
                        on_audio(&meters, &ring, &mut buffer);
                    }
                    let now = std::time::Instant::now();
                    if next > now {
                        std::thread::sleep(next - now);
                    } else {
                        next = now;
                    }
                }
            })
            .expect("null audio thread")
    };
    (Output::Null(NullOutput { running, quit, thread: Some(thread) }), NULL_RATE, ring)
}

fn open_cpal(shared: &Arc<Shared>) -> Result<(Output, u32, Arc<SpscRing>)> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or_else(|| CoreError::internal("no audio output device"))?;
    let default =
        device.default_output_config().map_err(|e| CoreError::internal(format!("no audio output device: {e}")))?;
    // The device's own rate; we resample to it. Windows converts our stereo float to its mix
    // format (AUTOCONVERTPCM).
    let rate = default.sample_rate();
    let config = cpal::StreamConfig { channels: 2, sample_rate: rate, buffer_size: cpal::BufferSize::Default };
    let ring = Arc::new(SpscRing::new(rate as usize / 2)); // 500 ms
    let (callback_ring, meters) = (Arc::clone(&ring), Arc::clone(&shared.meters));
    let error_shared = Arc::downgrade(shared);
    let stream = device
        .build_output_stream::<f32, _, _>(
            config,
            move |data: &mut [f32], _| on_audio(&meters, &callback_ring, data),
            move |err: cpal::Error| {
                let lost =
                    matches!(err.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated);
                if let (true, Some(shared)) = (lost, error_shared.upgrade())
                    && !shared.meters.stopping.load(Ordering::SeqCst)
                {
                    // Unplugged, or the system took the device away.
                    shared.meters.device_lost.store(true, Ordering::SeqCst);
                    shared.wake.notify_all();
                }
            },
            None,
        )
        .map_err(|e| CoreError::internal(format!("no audio output device: {e}")))?;
    Ok((Output::Device(stream), rate, ring))
}

/// What the engine thread owns.
struct Engine {
    mixer: Mixer,
    limiter: TruePeakLimiter,
    resampler: Option<StreamResampler>,
    block: Vec<f32>,
}

impl Engine {
    /// The resampler trims its own delay, so device frames line up with mix frames.
    fn reset(&mut self, rate: u32) {
        self.mixer.reset();
        self.limiter.reset();
        self.resampler = if rate != SAMPLE_RATE as u32 && rate != 0 {
            StreamResampler::new(SAMPLE_RATE as u32, rate).ok()
        } else {
            None
        };
    }

    fn render_block(&mut self, plan: &RenderPlan, pos: Frames, ring: &SpscRing, meters: &Meters) {
        self.block.resize(BLOCK_FRAMES * 2, 0.0);
        self.mixer.render(plan, pos, &mut self.block);
        if plan.master_gain != 1.0 {
            for s in &mut self.block {
                *s *= plan.master_gain;
            }
        }
        self.limiter.process(&mut self.block);

        let (mut peak_l, mut peak_r) = (0.0f32, 0.0f32);
        for f in self.block.as_chunks::<2>().0 {
            peak_l = peak_l.max(f[0].abs());
            peak_r = peak_r.max(f[1].abs());
        }
        raise_max(&meters.peak[0], peak_l);
        raise_max(&meters.peak[1], peak_r);
        raise_max(&meters.reduction_db, self.limiter.take_max_reduction_db() as f32);

        match self.resampler.as_mut() {
            Some(r) => {
                if let Ok(out) = r.process(&self.block) {
                    ring.write(out);
                }
            }
            None => {
                ring.write(&self.block);
            }
        }
    }
}

fn wait_for<'a>(shared: &'a Shared, guard: MutexGuard<'a, State>, timeout: Duration) -> MutexGuard<'a, State> {
    shared.wake.wait_timeout(guard, timeout).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0)
}

fn stop_device(shared: &Shared) {
    shared.meters.stopping.store(true, Ordering::SeqCst);
    if let Some(d) = lock(&shared.device).as_ref() {
        d.stop();
    }
}

fn engine_loop(shared: &Shared) {
    let meters = &shared.meters;
    let mut engine = Engine {
        mixer: Mixer::default(),
        limiter: TruePeakLimiter::new(CEILING_DBTP, 80.0),
        resampler: None,
        block: Vec::new(),
    };
    let mut s = lock(&shared.state);
    loop {
        while !s.playing && !s.quit {
            s = shared.wake.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if s.quit {
            return;
        }
        if s.reset_pending {
            s.reset_pending = false;
            engine.reset(s.rate);
        }
        if meters.device_lost.load(Ordering::SeqCst) {
            let at = heard_position(&s, meters);
            s.cursor = at;
            s.playing = false;
            drop(s);
            // The stream is gone; the next play opens the default device again.
            lock(&shared.device).take();
            lock(&shared.state).ring = None;
            (shared.on_stopped)(StopReason::DeviceLost, at);
            s = lock(&shared.state);
            continue;
        }
        if let Some(to) = s.seek_request.take() {
            let request = meters.flush_request.fetch_add(1, Ordering::SeqCst) + 1;
            drop(s);
            for _ in 0..200 {
                if meters.flush_ack.load(Ordering::SeqCst) == request {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            s = lock(&shared.state);
            s.base = to;
            s.render_pos = to;
            meters.draining.store(false, Ordering::SeqCst);
            engine.reset(s.rate);
            continue;
        }

        let (Some(ring), plan) = (s.ring.clone(), s.plan.clone()) else {
            s.playing = false;
            continue;
        };
        let length = plan.as_ref().map_or(0, |p| p.length);
        let Some(plan) = plan.filter(|_| s.render_pos < length + limiter::latency() + 2 * BLOCK_FRAMES as Frames)
        else {
            // Everything rendered: stop once the device has played it all.
            meters.draining.store(true, Ordering::SeqCst);
            if ring.is_empty() {
                s.cursor = length;
                s.playing = false;
                drop(s);
                stop_device(shared);
                (shared.on_stopped)(StopReason::End, length);
                s = lock(&shared.state);
            } else {
                s = wait_for(shared, s, Duration::from_millis(5));
            }
            continue;
        };

        if ring.len() >= s.target_fill {
            // Queue full: use the time to open what's coming, then wait for the device.
            let at = s.render_pos;
            drop(s);
            engine.mixer.prepare(&plan, at, PREPARE_LOOKAHEAD);
            std::thread::sleep(Duration::from_millis(2));
            s = lock(&shared.state);
            continue;
        }

        meters.draining.store(false, Ordering::SeqCst);
        let pos = s.render_pos;
        drop(s);
        engine.render_block(&plan, pos, &ring, meters);
        s = lock(&shared.state);
        s.render_pos += BLOCK_FRAMES as Frames;
    }
}
