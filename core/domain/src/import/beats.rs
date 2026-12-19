//! Finds the beats of a song from a 96 kHz interleaved stereo float stream.
//!
//! 1. Onset strength every 5 ms: how much louder the bands of the spectrum have just become.
//! 2. The tempo around every second, from how well the onsets repeat, along a path that does not
//!    jump about.
//! 3. The run of beats that meets the most onset strength while keeping near that tempo (Ellis,
//!    "Beat Tracking by Dynamic Programming", 2007).
//!
//! People do not play like clocks, so the result is a place for every beat rather than one tempo.

use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

/// The work is done at 24 kHz.
const DECIMATION: usize = 4;
const RATE: f64 = 24_000.0;
const WINDOW: usize = 1024;
/// 5 ms.
const HOP: usize = 120;
/// Onset values in a second.
const STEPS: f64 = RATE / HOP as f64;
const BANDS: usize = 36;
/// How far back "just become louder" looks, in hops.
const LAG: usize = 2;
/// The window hears a sound before its middle reaches it. Measured with clicks and drums (see the tests).
const EARLY: f64 = 0.010;

const SLOWEST: f64 = 50.0;
const FASTEST: f64 = 210.0;
const TEMPOS: usize = 100;
/// What a listener would tap, all else being equal.
const USUAL: f64 = 115.0;
/// How strongly beats keep to the tempo rather than run after onsets.
const TIGHTNESS: f64 = 120.0;
/// How much of the onsets must come back a beat later for there to be a beat at all.
const FAINTEST: f64 = 0.1;

pub struct BeatFinder {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    edges: [usize; BANDS + 1],
    /// Sum and count of the frames of a decimated sample not yet complete.
    sum: f32,
    count: usize,
    samples: Vec<f32>,
    input: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    /// The bands of the last `LAG` hops, oldest first.
    before: [[f32; BANDS]; LAG],
    hops: usize,
    onsets: Vec<f32>,
    frames: i64,
}

impl Default for BeatFinder {
    fn default() -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(WINDOW);
        let window = (0..WINDOW)
            .map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / WINDOW as f64).cos()) as f32)
            .collect();
        // Bands of equal width in octaves from 40 Hz to 11 kHz, at least one bin each.
        let mut edges = [0; BANDS + 1];
        for (i, e) in edges.iter_mut().enumerate() {
            let hz = 40.0 * (11_000.0f64 / 40.0).powf(i as f64 / BANDS as f64);
            *e = (hz * WINDOW as f64 / RATE).round() as usize;
        }
        for i in 1..edges.len() {
            edges[i] = edges[i].max(edges[i - 1] + 1);
        }
        Self {
            input: fft.make_input_vec(),
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            window,
            edges,
            sum: 0.0,
            count: 0,
            samples: vec![0.0; WINDOW / 2], // so that window k is centred on hop k
            before: [[0.0; BANDS]; LAG],
            hops: 0,
            onsets: Vec::new(),
            frames: 0,
        }
    }
}

impl BeatFinder {
    pub fn add(&mut self, interleaved: &[f32]) {
        for frame in interleaved.as_chunks::<2>().0 {
            self.sum += frame[0] + frame[1];
            self.count += 1;
            if self.count == DECIMATION {
                self.samples.push(self.sum / (2 * DECIMATION) as f32);
                (self.sum, self.count) = (0.0, 0);
            }
        }
        self.frames += (interleaved.len() / 2) as i64;
        self.take_hops();
    }

    fn take_hops(&mut self) {
        let mut at = 0;
        while at + WINDOW <= self.samples.len() {
            for (x, (s, w)) in self.input.iter_mut().zip(self.samples[at..].iter().zip(&self.window)) {
                *x = s * w;
            }
            at += HOP;
            if self.fft.process_with_scratch(&mut self.input, &mut self.spectrum, &mut self.scratch).is_err() {
                continue; // the lengths are fixed above
            }
            let mut bands = [0.0f32; BANDS];
            for (band, edge) in bands.iter_mut().zip(self.edges.windows(2)) {
                let power: f32 = self.spectrum[edge[0]..edge[1]].iter().map(|c| c.norm_sqr()).sum();
                *band = (1.0 + 20.0 * (power / (edge[1] - edge[0]) as f32).sqrt()).ln();
            }
            let mut rise = 0.0;
            if self.hops >= LAG {
                for (now, then) in bands.iter().zip(&self.before[0]) {
                    rise += (now - then).max(0.0);
                }
            }
            self.onsets.push(rise);
            self.before.rotate_left(1);
            self.before[LAG - 1] = bands;
            self.hops += 1;
        }
        self.samples.drain(..at);
    }

    /// The place of every beat, in frames and in order. Empty when nothing in the song repeats.
    pub fn finish(mut self) -> Vec<i64> {
        self.samples.resize(self.samples.len() + WINDOW / 2, 0.0);
        self.take_hops();
        let Some(onsets) = normalised(&self.onsets) else { return Vec::new() };
        let (path, strength) = tempo_path(&onsets);
        if strength < FAINTEST {
            return Vec::new();
        }
        let per_hop = (HOP * DECIMATION) as f64;
        let early = EARLY * RATE * DECIMATION as f64;
        follow(&onsets, &path)
            .into_iter()
            .map(|t| (t * per_hop + early).round() as i64)
            .filter(|at| (0..self.frames).contains(at))
            .collect()
    }
}

/// Onsets above their surroundings, scaled to a standard deviation of 1. None for silence, a
/// steady tone or something too short.
fn normalised(onsets: &[f32]) -> Option<Vec<f64>> {
    let n = onsets.len();
    if (n as f64) < 4.0 * STEPS {
        return None;
    }
    let reach = (0.4 * STEPS) as usize;
    let mut total = vec![0.0f64; n + 1];
    for (i, v) in onsets.iter().enumerate() {
        total[i + 1] = total[i] + f64::from(*v);
    }
    let mut out: Vec<f64> = (0..n)
        .map(|i| {
            let (a, b) = (i.saturating_sub(reach), (i + reach + 1).min(n));
            (f64::from(onsets[i]) - (total[b] - total[a]) / (b - a) as f64).max(0.0)
        })
        .collect();
    let mean = out.iter().sum::<f64>() / n as f64;
    let deviation = (out.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / n as f64).sqrt();
    if deviation < 0.02 {
        return None;
    }
    for v in &mut out {
        // One crash must not outweigh a bar of playing.
        *v = (*v / deviation).min(6.0);
    }
    Some(out)
}

fn tempo(state: usize) -> f64 {
    SLOWEST * (FASTEST / SLOWEST).powf(state as f64 / (TEMPOS - 1) as f64)
}

/// Hops in a beat at that tempo.
fn period(state: usize) -> f64 {
    60.0 * STEPS / tempo(state)
}

/// The likeliest tempo for every second of the song, as a state, and how much of the onsets comes
/// back after one beat of it, from 0 to 1.
fn tempo_path(onsets: &[f64]) -> (Vec<usize>, f64) {
    // Half the steps are enough to tell tempos apart, and four times as fast.
    const COARSE: f64 = STEPS / 2.0;
    let coarse: Vec<f64> = onsets.chunks(2).map(|pair| pair.iter().sum()).collect();
    let half = (6.0 * COARSE) as usize;
    let longest = (2.0 * period(0)).ceil() as usize + 2;
    let seconds = (onsets.len() as f64 / STEPS).ceil() as usize;
    let mut scores: Vec<[f64; TEMPOS]> = Vec::with_capacity(seconds);
    let mut returns: Vec<[f64; TEMPOS]> = Vec::with_capacity(seconds);
    let mut repeats = vec![0.0f64; longest + 1];
    for second in 0..seconds {
        let middle = (second as f64 * COARSE) as usize;
        let part = &coarse[middle.saturating_sub(half)..(middle + half).min(coarse.len())];
        // Where next to nothing happens, nothing repeats either: the tempo before it carries on.
        let power = part.iter().map(|v| v * v).sum::<f64>().max(0.04 * part.len() as f64);
        for (lag, r) in repeats.iter_mut().enumerate() {
            *r = if lag < part.len() {
                let sum: f64 = part.iter().zip(&part[lag..]).map(|(a, b)| a * b).sum();
                // Fewer pairs at long lags must not look like less repetition.
                sum / power * part.len() as f64 / (part.len() - lag).max(part.len() / 4) as f64
            } else {
                0.0
            };
        }
        let around = |lag: f64| {
            let i = lag as usize;
            if i + 1 >= repeats.len() { 0.0 } else { repeats[i] + (repeats[i + 1] - repeats[i]) * lag.fract() }
        };
        let mut row = [0.0; TEMPOS];
        returns.push(std::array::from_fn(|state| around(period(state) / 2.0)));
        for (state, score) in row.iter_mut().enumerate() {
            let p = period(state) / 2.0;
            let octaves = (tempo(state) / USUAL).log2();
            let usual = (-0.5 * (octaves / 0.8) * (octaves / 0.8)).exp();
            // A beat repeats after one beat, and after two and four.
            *score = usual * (around(p) + 0.5 * around(2.0 * p) + 0.5 * around(4.0 * p));
        }
        scores.push(row);
    }
    // The best path, where moving to another tempo costs; a jump to half or double the most.
    let cost = |a: usize, b: usize| 0.08 * a.abs_diff(b) as f64;
    let mut best = scores[0];
    let mut from: Vec<[usize; TEMPOS]> = vec![[0; TEMPOS]];
    for row in &scores[1..] {
        let mut next = [0.0; TEMPOS];
        let mut back = [0; TEMPOS];
        for (state, value) in next.iter_mut().enumerate() {
            let (b, v) = (0..TEMPOS)
                .map(|b| (b, best[b] - cost(b, state)))
                .max_by(|x, y| x.1.total_cmp(&y.1))
                .expect("there are tempos");
            *value = v + row[state];
            back[state] = b;
        }
        best = next;
        from.push(back);
    }
    let mut state = (0..TEMPOS).max_by(|a, b| best[*a].total_cmp(&best[*b])).expect("there are tempos");
    let mut path = vec![0; scores.len()];
    for second in (0..scores.len()).rev() {
        path[second] = state;
        state = from[second][state];
    }
    let strength = path.iter().zip(&returns).map(|(state, r)| r[*state]).sum::<f64>() / path.len() as f64;
    (path, strength)
}

/// The beats, in hops.
fn follow(onsets: &[f64], path: &[usize]) -> Vec<f64> {
    let n = onsets.len();
    let state_at = |t: usize| path[((t as f64 / STEPS) as usize).min(path.len() - 1)];

    // Onsets a little before or after a beat count for it too.
    let smooth: Vec<f64> = (0..n)
        .map(|t| {
            let mut v = 0.0;
            for d in -6i64..=6 {
                if let Some(o) = usize::try_from(t as i64 + d).ok().and_then(|i| onsets.get(i)) {
                    v += o * (-0.5 * (d as f64 / 2.5) * (d as f64 / 2.5)).exp();
                }
            }
            v
        })
        .collect();

    // For each tempo, what it costs to have had the last beat so many hops ago.
    let mut costs: Vec<Vec<f64>> = vec![Vec::new(); TEMPOS];
    for &state in path {
        if costs[state].is_empty() {
            let p = period(state);
            costs[state] = (0..=(2.0 * p) as usize)
                .map(|gap| if (gap as f64) < p / 2.0 { f64::MIN } else { -TIGHTNESS * (gap as f64 / p).ln().powi(2) })
                .collect();
        }
    }
    let mut total = vec![0.0f64; n];
    let mut from = vec![usize::MAX; n];
    for t in 0..n {
        let state = state_at(t);
        let costs = &costs[state];
        let mut best = 0.0; // the first beat
        for gap in (period(state) / 2.0).ceil() as usize..costs.len().min(t + 1) {
            let v = total[t - gap] + costs[gap];
            if v > best {
                best = v;
                from[t] = t - gap;
            }
        }
        total[t] = smooth[t] + best;
    }

    // The last beat is the best place in the last beat's length.
    let tail = (period(state_at(n - 1)) as usize + 1).min(n);
    let mut t = (n - tail..n).max_by(|a, b| total[*a].total_cmp(&total[*b])).expect("the song has a length");
    let mut beats = Vec::new();
    loop {
        // The top of the onset lies between hops.
        let top = if t > 0 && t + 1 < n {
            let (a, b, c) = (smooth[t - 1], smooth[t], smooth[t + 1]);
            let bend = a - 2.0 * b + c;
            if b >= a && b >= c && bend < -1e-9 { t as f64 + 0.5 * (a - c) / bend } else { t as f64 }
        } else {
            t as f64
        };
        beats.push(top);
        if from[t] == usize::MAX {
            break;
        }
        t = from[t];
    }
    beats.reverse();
    if beats.len() < 4 { Vec::new() } else { beats }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: f64 = 96_000.0;

    struct Noise(u32);
    impl Noise {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
        }
    }

    /// Kick on the odd beats, snare on the even ones and a hat twice a beat, over a chord.
    fn band(beats: &[f64], seconds: f64) -> Vec<f32> {
        let mut mono = vec![0.0f32; (seconds * S) as usize];
        let mut noise = Noise(1);
        for (i, v) in mono.iter_mut().enumerate() {
            let t = i as f64 / S;
            let chord: f64 = [220.0, 277.2, 329.6].iter().map(|hz| (2.0 * std::f64::consts::PI * hz * t).sin()).sum();
            *v = (0.04 * chord) as f32 + 0.002 * noise.next();
        }
        let mut strike = |at: f64, level: f32, decay: f64, hz: f64| {
            let start = (at * S) as usize;
            for i in 0..(decay * 5.0 * S) as usize {
                let Some(v) = mono.get_mut(start + i) else { break };
                let t = i as f64 / S;
                let body = if hz > 0.0 { (2.0 * std::f64::consts::PI * hz * t).cos() as f32 } else { noise.next() };
                *v += level * (-t / decay).exp() as f32 * body;
            }
        };
        for (i, pair) in beats.windows(2).enumerate() {
            strike(pair[0], 0.5, 0.08, if i % 2 == 0 { 60.0 } else { 0.0 });
            strike(pair[0], 0.1, 0.01, 0.0);
            strike((pair[0] + pair[1]) / 2.0, 0.1, 0.01, 0.0);
        }
        mono.iter().flat_map(|v| [*v, *v]).collect()
    }

    fn find(audio: &[f32]) -> Vec<f64> {
        let mut finder = BeatFinder::default();
        for part in audio.chunks(2 * 7_777) {
            finder.add(part);
        }
        finder.finish().into_iter().map(|b| b as f64 / S).collect()
    }

    /// Every beat well inside the song is found once, within 12 ms, and no others.
    fn assert_found(beats: &[f64], found: &[f64], name: &str) {
        let inside = |v: &&f64| **v > beats[4] - 0.1 && **v < beats[beats.len() - 5] + 0.1;
        let (want, got): (Vec<_>, Vec<_>) =
            (beats.iter().filter(inside).collect(), found.iter().filter(inside).collect());
        assert_eq!(want.len(), got.len(), "{name}: {got:?}");
        let mean = want.iter().zip(&got).map(|(w, g)| **g - **w).sum::<f64>() / want.len() as f64;
        for (w, g) in want.iter().zip(&got) {
            assert!(
                (**w - **g).abs() < 0.012,
                "{name}: beat at {w:.3} found at {g:.3}, {:.1} ms on average",
                mean * 1e3
            );
        }
    }

    #[test]
    fn steady_songs_are_followed_to_the_millisecond() {
        for bpm in [84.0, 92.0, 100.0, 120.0, 133.3, 150.0] {
            let beats: Vec<f64> = (0..(40.0 * bpm / 60.0) as usize).map(|i| 0.7 + i as f64 * 60.0 / bpm).collect();
            assert_found(&beats, &find(&band(&beats, 42.0)), &format!("{bpm} BPM"));
        }
    }

    #[test]
    fn a_drummer_who_speeds_up_and_wavers_is_followed() {
        let mut noise = Noise(7);
        let mut beats = vec![0.5f64];
        while beats[beats.len() - 1] < 80.0 {
            let t = beats[beats.len() - 1];
            let bpm = 100.0 + 12.0 * t / 80.0 + 2.0 * (t / 5.0).sin();
            beats.push(t + 60.0 / bpm + 0.004 * f64::from(noise.next()));
        }
        assert_found(&beats, &find(&band(&beats, 82.0)), "a live drummer");
    }

    #[test]
    fn a_new_tempo_half_way_is_taken_up() {
        let mut beats: Vec<f64> = (0..60).map(|i| 0.5 + i as f64 * 60.0 / 90.0).collect();
        let turn = beats[59];
        beats.extend((1..80).map(|i| turn + i as f64 * 60.0 / 124.0));
        let found = find(&band(&beats, beats[beats.len() - 1] + 1.0));
        let near = |v: f64| found.iter().any(|f| (f - v).abs() < 0.015);
        assert!(beats[5..50].iter().all(|b| near(*b)));
        assert!(beats[70..130].iter().all(|b| near(*b)));
    }

    #[test]
    fn silence_a_tone_and_a_blip_have_no_beats() {
        assert!(find(&vec![0.0; 2 * 96_000 * 10]).is_empty());
        let tone: Vec<f32> = (0..96_000 * 10).flat_map(|i| [(f64::from(i) * 0.0288).sin() as f32 * 0.5; 2]).collect();
        assert!(find(&tone).is_empty());
        assert!(find(&[0.5; 2_000]).is_empty());
        assert!(find(&[]).is_empty());
    }
}
