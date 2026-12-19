//! Audio read straight from a file as 96 kHz interleaved stereo float, sequentially or from any
//! frame: WAV at (almost) any sample rate, and 24-bit / 96 kHz stereo FLAC.
//!
//! A WAV is resampled as it is read by a windowed-sinc filter that keeps no state between reads:
//! output frame k depends only on the file and on k. Seeking is therefore exact, blocks of any
//! size join without a seam, and there is no delay to compensate.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::fs::File;
use std::os::windows::fs::FileExt;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use crate::error::{CoreError, Result};
use crate::flac::TrackReader;
use crate::import::probe::ProbeInfo;
use crate::{SAMPLE_RATE, lock};

/// Rates whose ratio to 96 kHz needs more filter phases than this go through ffmpeg instead.
const MAX_PHASES: i64 = 1280;

/// Bytes read from the disk at a time.
const READ_AHEAD: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Int16,
    Int24,
    Int32,
    Float32,
}

impl Encoding {
    fn bytes(self) -> usize {
        match self {
            Encoding::Int16 => 2,
            Encoding::Int24 => 3,
            Encoding::Int32 | Encoding::Float32 => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WavInfo {
    rate: u32,
    channels: usize,
    encoding: Encoding,
    data_offset: u64,
    /// At the file's own rate.
    frames: i64,
    title: String,
    artist: String,
    album: String,
}

fn bad(path: &Path, what: &str) -> CoreError {
    CoreError::internal(format!("{}: {what}", path.display()))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

/// RIFF tags carry no encoding: UTF-8 if it is valid, else Latin-1.
fn tag_text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let bytes = &bytes[..end];
    match std::str::from_utf8(bytes) {
        Ok(s) => s.trim().to_owned(),
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect::<String>().trim().to_owned(),
    }
}

impl WavInfo {
    /// `None` when the file is not a WAV this module can play in place.
    pub fn read(path: &Path) -> Result<Option<Self>> {
        let file = File::open(path).map_err(|e| CoreError::internal(format!("cannot open {}: {e}", path.display())))?;
        let size = file.metadata()?.len();
        let mut head = [0u8; 12];
        if size < 12 || read_at(&file, 0, &mut head)? < 12 || &head[8..12] != b"WAVE" {
            return Ok(None);
        }
        let rf64 = match &head[..4] {
            b"RIFF" => false,
            b"RF64" => true,
            _ => return Ok(None),
        };
        let mut info = Self {
            rate: 0,
            channels: 0,
            encoding: Encoding::Int16,
            data_offset: 0,
            frames: 0,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
        };
        let mut data_size = None;
        let mut data_size_64 = None;
        let mut at = 12u64;
        while at + 8 <= size {
            let mut chunk = [0u8; 8];
            if read_at(&file, at, &mut chunk)? < 8 {
                break;
            }
            let length = u64::from(u32_at(&chunk, 4));
            let body_at = at + 8;
            let mut next = length;
            match &chunk[..4] {
                b"ds64" if rf64 => {
                    let mut body = [0u8; 16];
                    if read_at(&file, body_at, &mut body)? == 16 {
                        data_size_64 = Some(u64::from(u32_at(&body, 8)) | u64::from(u32_at(&body, 12)) << 32);
                    }
                }
                b"fmt " => {
                    let mut body = [0u8; 40];
                    let got = read_at(&file, body_at, &mut body[..(length as usize).min(40)])?;
                    if got < 16 {
                        return Err(bad(path, "the WAV format header is damaged"));
                    }
                    let mut format = u16_at(&body, 0);
                    if format == 0xFFFE && got >= 26 {
                        format = u16_at(&body, 24); // the sub-format of an extensible header
                    }
                    info.channels = usize::from(u16_at(&body, 2));
                    info.rate = u32_at(&body, 4);
                    info.encoding = match (format, u16_at(&body, 14)) {
                        (1, 16) => Encoding::Int16,
                        (1, 24) => Encoding::Int24,
                        (1, 32) => Encoding::Int32,
                        (3, 32) => Encoding::Float32,
                        _ => return Ok(None),
                    };
                    let block = info.channels * info.encoding.bytes();
                    if !matches!(info.channels, 1 | 2) || usize::from(u16_at(&body, 12)) != block {
                        return Ok(None);
                    }
                }
                b"data" => {
                    info.data_offset = body_at;
                    let left = size - body_at;
                    // A streamed file leaves the size at 0 or the maximum: use what is there.
                    let stated = match data_size_64 {
                        Some(n) if length == 0xFFFF_FFFF => n,
                        _ if length == 0 || length == 0xFFFF_FFFF => left,
                        _ => length,
                    };
                    data_size = Some(stated.min(left));
                    next = stated;
                }
                b"LIST" if (4..1 << 20).contains(&length) => {
                    let mut body = vec![0u8; length as usize];
                    let got = read_at(&file, body_at, &mut body)?;
                    info.read_tags(&body[..got]);
                }
                _ => {}
            }
            let Some(after) = body_at.checked_add(next).and_then(|n| n.checked_add(next & 1)) else { break };
            at = after;
        }
        let (Some(bytes), true) = (data_size, info.rate > 0) else {
            return Err(bad(path, "the WAV has no audio"));
        };
        info.frames = (bytes / (info.channels * info.encoding.bytes()) as u64) as i64;
        if info.frames == 0 {
            return Err(bad(path, "the WAV has no audio"));
        }
        Ok((ratio(info.rate).0 <= MAX_PHASES).then_some(info))
    }

    fn read_tags(&mut self, body: &[u8]) {
        if body.len() < 4 || &body[..4] != b"INFO" {
            return;
        }
        let mut at = 4;
        while at + 8 <= body.len() {
            let length = u32_at(body, at + 4) as usize;
            let text = &body[at + 8..(at + 8).saturating_add(length).min(body.len())];
            match &body[at..at + 4] {
                b"INAM" => self.title = tag_text(text),
                b"IART" => self.artist = tag_text(text),
                b"IPRD" => self.album = tag_text(text),
                _ => {}
            }
            at = (at + 8).saturating_add(length).saturating_add(length & 1);
        }
    }

    pub fn probe_info(&self) -> ProbeInfo {
        ProbeInfo {
            codec: if self.encoding == Encoding::Float32 { "pcm_f32le" } else { "pcm_s24le" }.into(),
            sample_rate: self.rate as i32,
            channels: self.channels as i32,
            bits: self.encoding.bytes() as i32 * 8,
            duration_s: self.frames as f64 / f64::from(self.rate),
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
        }
    }
}

fn read_at(file: &File, at: u64, out: &mut [u8]) -> std::io::Result<usize> {
    let mut done = 0;
    while done < out.len() {
        match file.seek_read(&mut out[done..], at + done as u64) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            // Reading past the end is not an error here.
            Err(e) if e.raw_os_error() == Some(38) => break,
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

/// (phases, step): output frame k sits at input position `k * step / phases`.
fn ratio(rate: u32) -> (i64, i64) {
    let (mut a, mut b) = (SAMPLE_RATE, i64::from(rate));
    while b != 0 {
        (a, b) = (b, a % b);
    }
    (SAMPLE_RATE / a, i64::from(rate) / a)
}

/// A Kaiser-windowed sinc, one row of coefficients per phase.
struct Filter {
    phases: i64,
    step: i64,
    /// Input frames on each side.
    half: i64,
    /// `phases` rows of `2 * half` coefficients, each doubled for left and right.
    rows: Vec<f32>,
}

/// The modified Bessel function of order 0.
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > sum * 1e-16 {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

impl Filter {
    /// About 118 dB of stop band. Going down to 96 kHz everything that would alias is removed and
    /// the response is flat beyond 35 kHz; going up, it is flat to 0.45 of the source's rate.
    fn new(rate: u32) -> Self {
        const BETA: f64 = 12.0;
        let (phases, step) = ratio(rate);
        let shrink = (step as f64 / phases as f64).max(1.0);
        let half = (40.0 * shrink).ceil() as i64;
        let transition = 110.0 / (14.36 * 2.0 * half as f64);
        let cutoff = if shrink > 1.0 { 0.5 / shrink - transition / 2.0 } else { 0.5 };
        let mut rows = Vec::with_capacity((phases * half * 4) as usize);
        for phase in 0..phases {
            let fraction = phase as f64 / phases as f64;
            let row: Vec<f64> = (1 - half..=half)
                .map(|k| {
                    let x = k as f64 - fraction;
                    let w = x / half as f64;
                    let window = if w.abs() >= 1.0 { 0.0 } else { bessel_i0(BETA * (1.0 - w * w).sqrt()) };
                    let sinc = if x == 0.0 { 2.0 * cutoff } else { (2.0 * PI * cutoff * x).sin() / (PI * x) };
                    sinc * window
                })
                .collect();
            let sum: f64 = row.iter().sum();
            for c in row {
                let c = (c / sum) as f32;
                rows.extend([c, c]);
            }
        }
        Self { phases, step, half, rows }
    }

    fn shared(rate: u32) -> Arc<Self> {
        static FILTERS: OnceLock<Mutex<HashMap<u32, Arc<Filter>>>> = OnceLock::new();
        Arc::clone(lock(FILTERS.get_or_init(Mutex::default)).entry(rate).or_insert_with(|| Arc::new(Self::new(rate))))
    }

    fn row(&self, phase: i64) -> &[f32] {
        let width = (self.half * 4) as usize;
        &self.rows[phase as usize * width..(phase as usize + 1) * width]
    }
}

/// The left and right sums of `samples * coefficients`, both interleaved. Eight running sums let
/// the compiler use vector instructions.
fn dot(samples: &[f32], coefficients: &[f32]) -> [f32; 2] {
    let mut sums = [0.0f32; 8];
    let (a, rest_a) = samples.as_chunks::<8>();
    let (b, rest_b) = coefficients.as_chunks::<8>();
    for (x, c) in a.iter().zip(b) {
        for i in 0..8 {
            sums[i] += x[i] * c[i];
        }
    }
    for (i, (x, c)) in rest_a.iter().zip(rest_b).enumerate() {
        sums[i] += x * c;
    }
    [sums[0] + sums[2] + sums[4] + sums[6], sums[1] + sums[3] + sums[5] + sums[7]]
}

pub struct WavReader {
    file: File,
    info: WavInfo,
    /// `None` when the file is already at 96 kHz.
    filter: Option<Arc<Filter>>,
    /// In 96 kHz frames.
    frames: i64,
    position: i64,
    bytes: Vec<u8>,
    /// Where `bytes` starts, in the file's frames.
    bytes_at: i64,
    /// The file's own frames for the block being made, as stereo float.
    input: Vec<f32>,
    failed: bool,
}

impl WavReader {
    pub fn open(path: &Path) -> Result<Self> {
        let info = WavInfo::read(path)?.ok_or_else(|| bad(path, "this kind of WAV cannot be played in place"))?;
        let rate = i64::from(info.rate);
        let frames =
            ((i128::from(info.frames) * i128::from(SAMPLE_RATE) + i128::from(rate / 2)) / i128::from(rate)) as i64;
        Ok(Self {
            file: File::open(path)?,
            filter: (rate != SAMPLE_RATE).then(|| Filter::shared(info.rate)),
            info,
            frames,
            position: 0,
            bytes: Vec::new(),
            bytes_at: 0,
            input: Vec::new(),
            failed: false,
        })
    }

    /// Puts the file's frames `[first, first + count)` in `input`, silent outside the file.
    fn load(&mut self, first: i64, count: usize) {
        let width = self.info.channels * self.info.encoding.bytes();
        self.input.clear();
        self.input.resize(count * 2, 0.0);
        let from = first.clamp(0, self.info.frames);
        let to = (first + count as i64).clamp(0, self.info.frames);
        if from >= to {
            return;
        }
        let held = (self.bytes.len() / width) as i64;
        if from < self.bytes_at || to > self.bytes_at + held {
            let want = ((to - from) as usize * width).max(READ_AHEAD / width * width);
            let want = want.min((self.info.frames - from) as usize * width);
            self.bytes.resize(want, 0);
            let got = read_at(&self.file, self.info.data_offset + from as u64 * width as u64, &mut self.bytes);
            self.bytes_at = from;
            match got {
                Ok(n) if n == want => {}
                // Shorter than its header says, or unreadable: what is missing plays as silence.
                Ok(n) => {
                    self.failed = true;
                    self.bytes[n..].fill(0);
                }
                Err(_) => {
                    self.failed = true;
                    self.bytes.fill(0);
                }
            }
        }
        let start = (from - self.bytes_at) as usize * width;
        let source = &self.bytes[start..start + (to - from) as usize * width];
        let target = &mut self.input[(from - first) as usize * 2..(to - first) as usize * 2];
        let mono = self.info.channels == 1;
        match self.info.encoding {
            Encoding::Int16 => {
                convert(source, target, mono, |b: [u8; 2]| f32::from(i16::from_le_bytes(b)) / 32_768.0);
            }
            Encoding::Int24 => convert(source, target, mono, |b: [u8; 3]| {
                (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0
            }),
            Encoding::Int32 => {
                convert(source, target, mono, |b: [u8; 4]| i32::from_le_bytes(b) as f32 / 2_147_483_648.0);
            }
            Encoding::Float32 => convert(source, target, mono, |b: [u8; 4]| {
                let v = f32::from_le_bytes(b);
                if v.is_finite() { v } else { 0.0 }
            }),
        }
    }

    fn read(&mut self, out: &mut [f32]) -> usize {
        let count = ((out.len() / 2) as i64).min(self.frames - self.position).max(0) as usize;
        if count == 0 {
            return 0;
        }
        let Some(filter) = self.filter.clone() else {
            self.load(self.position, count);
            out[..count * 2].copy_from_slice(&self.input);
            self.position += count as i64;
            return count;
        };
        let place = |k: i64| {
            let p = i128::from(k) * i128::from(filter.step);
            ((p / i128::from(filter.phases)) as i64, (p % i128::from(filter.phases)) as i64)
        };
        let first = place(self.position).0 + 1 - filter.half;
        let last = place(self.position + count as i64 - 1).0 + filter.half;
        self.load(first, (last - first + 1) as usize);
        let (mut at, mut phase) = place(self.position);
        let taps = (filter.half * 4) as usize;
        for frame in out[..count * 2].as_chunks_mut::<2>().0 {
            let from = (at + 1 - filter.half - first) as usize * 2;
            *frame = dot(&self.input[from..from + taps], filter.row(phase));
            phase += filter.step;
            at += phase / filter.phases;
            phase %= filter.phases;
        }
        self.position += count as i64;
        count
    }
}

fn convert<const N: usize>(source: &[u8], target: &mut [f32], mono: bool, value: impl Fn([u8; N]) -> f32) {
    let samples = source.as_chunks::<N>().0;
    if mono {
        // Dual mono: both sides at full level.
        for (frame, s) in target.as_chunks_mut::<2>().0.iter_mut().zip(samples) {
            *frame = [value(*s); 2];
        }
    } else {
        for (t, s) in target.iter_mut().zip(samples) {
            *t = value(*s);
        }
    }
}

/// One open sound. One per voice; not shared between threads.
pub enum AudioReader {
    Flac(TrackReader),
    Wav(Box<WavReader>),
}

impl AudioReader {
    pub fn open(path: &Path) -> Result<Self> {
        let mut magic = [0u8; 4];
        let file = File::open(path).map_err(|e| CoreError::internal(format!("cannot open {}: {e}", path.display())))?;
        read_at(&file, 0, &mut magic)?;
        match &magic {
            b"RIFF" | b"RF64" => Ok(Self::Wav(Box::new(WavReader::open(path)?))),
            _ => Ok(Self::Flac(TrackReader::open(path)?)),
        }
    }

    /// The length in 96 kHz frames.
    pub fn frames(&self) -> i64 {
        match self {
            Self::Flac(r) => r.frames(),
            Self::Wav(r) => r.frames,
        }
    }

    /// The frame the next read starts at.
    pub fn position(&self) -> i64 {
        match self {
            Self::Flac(r) => r.position(),
            Self::Wav(r) => r.position,
        }
    }

    pub fn had_decode_error(&self) -> bool {
        match self {
            Self::Flac(r) => r.had_decode_error(),
            Self::Wav(r) => r.failed,
        }
    }

    /// Fills `out` (interleaved stereo) with up to `out.len() / 2` frames; returns how many
    /// (fewer only at the end of the file).
    pub fn read(&mut self, out: &mut [f32]) -> usize {
        match self {
            Self::Flac(r) => r.read(out),
            Self::Wav(r) => r.read(out),
        }
    }

    pub fn seek(&mut self, frame: i64) -> Result<()> {
        match self {
            Self::Flac(r) => r.seek(frame),
            Self::Wav(r) => {
                r.position = frame.clamp(0, r.frames);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A 24-bit stereo WAV with an extensible header and tags, as ffmpeg writes them.
    pub fn write_wav(path: &Path, rate: u32, audio: &[f32]) {
        let mut data = Vec::with_capacity(audio.len() * 3);
        for s in audio {
            let v = (f64::from(*s) * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
            data.extend_from_slice(&v.to_le_bytes()[..3]);
        }
        let mut f = Vec::new();
        f.extend_from_slice(b"WAVEfmt ");
        f.extend_from_slice(&40u32.to_le_bytes());
        f.extend_from_slice(&0xFFFEu16.to_le_bytes());
        f.extend_from_slice(&2u16.to_le_bytes());
        f.extend_from_slice(&rate.to_le_bytes());
        f.extend_from_slice(&(rate * 6).to_le_bytes());
        f.extend_from_slice(&6u16.to_le_bytes());
        f.extend_from_slice(&24u16.to_le_bytes());
        f.extend_from_slice(&[22, 0, 24, 0, 3, 0, 0, 0]);
        f.extend_from_slice(&[1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
        let list = b"INFOIART\x05\0\0\0Rush\0\0INAM\x04\0\0\0YYZ\0";
        f.extend_from_slice(b"LIST");
        f.extend_from_slice(&(list.len() as u32).to_le_bytes());
        f.extend_from_slice(list);
        f.extend_from_slice(b"data");
        f.extend_from_slice(&(data.len() as u32).to_le_bytes());
        f.extend_from_slice(&data);
        let mut whole = b"RIFF".to_vec();
        whole.extend_from_slice(&(f.len() as u32).to_le_bytes());
        whole.extend_from_slice(&f);
        std::fs::write(path, whole).unwrap();
    }

    fn sine(rate: u32, seconds: f64, hz: f64) -> Vec<f32> {
        (0..(f64::from(rate) * seconds) as usize)
            .flat_map(|i| {
                let s = (0.5 * (2.0 * PI * hz * i as f64 / f64::from(rate)).sin()) as f32;
                [s, -s]
            })
            .collect()
    }

    fn read_all(r: &mut AudioReader, chunk: usize) -> Vec<f32> {
        let mut out = vec![0.0; r.frames() as usize * 2];
        let mut at = 0;
        while at < out.len() {
            let end = (at + chunk * 2).min(out.len());
            assert_eq!(r.read(&mut out[at..end]), (end - at) / 2);
            at = end;
        }
        out
    }

    #[test]
    fn any_rate_plays_at_the_right_pitch_level_and_length() {
        let dir = tempfile::tempdir().unwrap();
        for rate in [44_100u32, 48_000, 88_200, 96_000, 176_400, 192_000, 196_000] {
            let path = dir.path().join(format!("{rate}.wav"));
            for hz in [100.0, 1_000.0, 15_000.0] {
                write_wav(&path, rate, &sine(rate, 1.0, hz));
                let mut r = AudioReader::open(&path).unwrap();
                assert_eq!(r.frames(), 96_000, "{rate}");
                let out = read_all(&mut r, 960);
                for k in (5_000..91_000).step_by(17) {
                    let expected = 0.5 * (2.0 * PI * hz * k as f64 / 96_000.0).sin();
                    assert!((f64::from(out[2 * k]) - expected).abs() < 2e-5, "{rate} {hz} at {k}");
                    assert!((f64::from(out[2 * k + 1]) + expected).abs() < 2e-5);
                }
            }
        }
    }

    #[test]
    fn what_96_khz_cannot_hold_is_removed_rather_than_aliased() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ultrasonic.wav");
        for hz in [49_000.0, 60_000.0, 90_000.0] {
            write_wav(&path, 196_000, &sine(196_000, 0.5, hz));
            let out = read_all(&mut AudioReader::open(&path).unwrap(), 4096);
            let peak = out[4_000..out.len() - 4_000].iter().fold(0.0f32, |p, s| p.max(s.abs()));
            assert!(peak < 2e-5, "{hz}: {peak}");
        }
    }

    #[test]
    fn seeking_and_block_size_never_change_a_sample() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_wav(&path, 196_000, &sine(196_000, 2.0, 777.0));
        let mut r = AudioReader::open(&path).unwrap();
        let whole = read_all(&mut r, 8192);
        assert_eq!(read_all(&mut AudioReader::open(&path).unwrap(), 333), whole);
        for at in [150_000i64, 3, 96_001, 0] {
            r.seek(at).unwrap();
            let mut block = vec![0.0; 2000];
            assert_eq!(r.read(&mut block), 1000);
            assert_eq!(block, whole[at as usize * 2..at as usize * 2 + 2000]);
            assert_eq!(r.position(), at + 1000);
        }
        r.seek(r.frames()).unwrap();
        assert_eq!(r.read(&mut [0.0; 20]), 0);
    }

    #[test]
    fn tags_and_format_come_from_the_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_wav(&path, 196_000, &sine(196_000, 0.1, 100.0));
        let info = WavInfo::read(&path).unwrap().unwrap().probe_info();
        assert_eq!((info.artist.as_str(), info.title.as_str()), ("Rush", "YYZ"));
        assert_eq!((info.sample_rate, info.bits, info.channels), (196_000, 24, 2));
        std::fs::write(&path, b"RIFF\x04\0\0\0WAVE").unwrap();
        assert!(WavInfo::read(&path).is_err());
        std::fs::write(&path, b"not audio at all").unwrap();
        assert_eq!(WavInfo::read(&path).unwrap(), None);
    }
}
