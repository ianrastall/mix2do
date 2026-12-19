//! Measures one source file, and converts it into the cache when it cannot be played in place.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::analyzer::{Analyzer, Measurements};
use super::beats::BeatFinder;
use super::decoder::Decoder;
use super::peaks::{PeakBuilder, PeakData};
use super::probe::{ProbeInfo, describe_format, probe};
use crate::SAMPLE_RATE;
use crate::engine::resampler::StreamResampler;
use crate::error::{CoreError, Result};
use crate::files::rename_replacing;
use crate::flac::FlacWriter;
use crate::library::{TrackKind, TrackRecord};
use crate::source::{AudioReader, WavInfo};

#[derive(Debug, Clone)]
pub struct ImportTools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl ImportTools {
    pub fn in_folder(dir: &Path) -> Self {
        Self { ffmpeg: dir.join("ffmpeg.exe"), ffprobe: dir.join("ffprobe.exe") }
    }

    pub fn present(&self) -> bool {
        self.ffmpeg.is_file() && self.ffprobe.is_file()
    }
}

/// Converted files are cached at exactly half amplitude, so overs up to +6 dBFS from lossy
/// decoding or resampling survive 24-bit storage (docs/decisions.md).
pub const CONVERTED_CACHE_GAIN: f32 = 0.5;
pub const CONVERTED_CACHE_GAIN_DB: f64 = -6.020_599_913_279_624;

/// Bumped when import starts measuring something new; older tracks are re-analysed from the
/// cache. 2: momentary loudness series (for the live start and live end anchors). 3: beats.
pub const CURRENT_ANALYSIS_VERSION: i32 = 3;

pub const SILENCE_THRESHOLD_DBFS: f64 = -60.0;

const CHUNK_FRAMES: usize = 8192;

/// FLAC, 24-bit, 96 kHz, stereo: what the cache holds, so such a file is played as it is.
pub fn is_cache_format(info: &ProbeInfo) -> bool {
    info.codec == "flac" && info.bits == 24 && info.sample_rate == SAMPLE_RATE as i32 && info.channels == 2
}

/// Deletes half-written cache files unless the import completes.
struct PartFiles {
    paths: Vec<PathBuf>,
    committed: bool,
}

impl Drop for PartFiles {
    fn drop(&mut self) {
        if !self.committed {
            for p in &self.paths {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

enum Input {
    InPlace(AudioReader),
    Decoded(Decoder),
}

impl Input {
    /// Frames read; 0 at the end.
    fn read(&mut self, out: &mut [f32]) -> Result<usize> {
        match self {
            Self::InPlace(r) => {
                let n = r.read(out);
                if r.had_decode_error() {
                    return Err(CoreError::internal("the file is damaged or incomplete"));
                }
                Ok(n)
            }
            Self::Decoded(d) => d.read(out),
        }
    }
}

/// Everything import learns from a song's audio.
struct Study {
    analyzer: Analyzer,
    peaks: PeakBuilder,
    beats: BeatFinder,
}

impl Study {
    fn new() -> Result<Self> {
        Ok(Self {
            analyzer: Analyzer::new(SILENCE_THRESHOLD_DBFS)?,
            peaks: PeakBuilder::default(),
            beats: BeatFinder::default(),
        })
    }

    fn add(&mut self, frames: &[f32]) -> Result<()> {
        self.analyzer.add(frames)?;
        self.peaks.add(frames);
        self.beats.add(frames);
        Ok(())
    }

    fn finish(self) -> (Measurements, PeakData) {
        let m = self.analyzer.finish();
        let mut data = self.peaks.finish();
        data.momentary_lufs.clone_from(&m.momentary_lufs);
        data.beats = Some(self.beats.finish());
        (m, data)
    }
}

/// One block of 96 kHz audio into the measurements and the cache file.
fn consume(frames: &[f32], study: &mut Study, writer: &mut Option<FlacWriter>) -> Result<()> {
    study.add(frames)?;
    if let Some(w) = writer.as_mut() {
        w.write(frames, CONVERTED_CACHE_GAIN)?;
    }
    Ok(())
}

fn path_text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Measures `source` into `<cache>/<hash[0..2]>/<hash>.peaks`, converting it to `.flac` beside
/// that unless it can be played in place (WAV, or 24-bit / 96 kHz stereo FLAC). Returns the library row
/// to store, without id or added time. Polls `cancelled` (failing with `Cancelled`) and reports
/// progress from 0 to 1.
pub fn import_file(
    tools: &ImportTools,
    cache_dir: &Path,
    source: &Path,
    hash: &str,
    kind: TrackKind,
    cancelled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(f64),
) -> Result<TrackRecord> {
    let wav = WavInfo::read(source)?;
    let info = match &wav {
        Some(w) => w.probe_info(),
        None => probe(&tools.ffprobe, source)?,
    };
    // Played where it is: nothing is converted and nothing but the peaks is stored.
    let in_place = wav.is_some() || is_cache_format(&info);

    let folder = &hash[..2];
    std::fs::create_dir_all(cache_dir.join(folder))?;
    let cache_file = if in_place { String::new() } else { format!("{folder}/{hash}.flac") };
    let peaks_file = format!("{folder}/{hash}.peaks");
    let cache_part = cache_dir.join(folder).join(format!("{hash}.flac.part"));
    let peaks_part = cache_dir.join(folder).join(format!("{hash}.peaks.part"));
    let mut parts = PartFiles { paths: vec![cache_part.clone(), peaks_part.clone()], committed: false };

    let estimate = (info.duration_s * f64::from(SAMPLE_RATE as i32)).round() as i64;
    let mut input = if in_place {
        Input::InPlace(AudioReader::open(source)?)
    } else {
        Input::Decoded(Decoder::new(&tools.ffmpeg, source, info.channels)?)
    };
    let mut resampler = if in_place || info.sample_rate == SAMPLE_RATE as i32 {
        None
    } else {
        let rate = u32::try_from(info.sample_rate).map_err(|_| CoreError::internal("bad sample rate"))?;
        Some(StreamResampler::new(rate, SAMPLE_RATE as u32)?)
    };
    let source_text = path_text(source);
    let mut writer = if in_place {
        None
    } else {
        Some(FlacWriter::create(
            &cache_part,
            estimate,
            &[
                ("TITLE", &info.title),
                ("ARTIST", &info.artist),
                ("ALBUM", &info.album),
                ("MIX2DO_SOURCE", &source_text),
                ("MIX2DO_SOURCE_HASH", hash),
                ("MIX2DO_CACHE_GAIN_DB", "-6.0206"),
            ],
        )?)
    };

    let mut study = Study::new()?;
    let mut done: i64 = 0;
    let mut buffer = vec![0.0f32; CHUNK_FRAMES * 2];
    let mut last_report = Instant::now();
    loop {
        if cancelled() {
            if let Input::Decoded(d) = &mut input {
                d.kill();
            }
            return Err(CoreError::Cancelled);
        }
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        let frames = match resampler.as_mut() {
            Some(r) => r.process(&buffer[..2 * n])?,
            None => &buffer[..2 * n],
        };
        consume(frames, &mut study, &mut writer)?;
        done += (frames.len() / 2) as i64;
        if last_report.elapsed() > Duration::from_millis(250) {
            last_report = Instant::now();
            if estimate > 0 {
                progress((done as f64 / estimate as f64).min(0.99));
            }
        }
    }
    if let Input::Decoded(d) = &mut input {
        d.finish()?;
    }
    if let Some(r) = resampler.as_mut() {
        consume(r.finish()?, &mut study, &mut writer)?;
    }

    let (m, peak_data) = study.finish();
    if m.frames == 0 {
        return Err(CoreError::internal("the file contains no audio"));
    }
    let clipped = match writer {
        Some(w) => w.finish()?,
        None => 0,
    };
    peak_data.save(&peaks_part)?;

    if !in_place {
        rename_replacing(&cache_part, &cache_dir.join(&cache_file))?;
    }
    rename_replacing(&peaks_part, &cache_dir.join(&peaks_file))?;
    parts.committed = true;
    progress(1.0);

    let title = if info.title.is_empty() {
        source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        info.title.clone()
    };
    Ok(TrackRecord {
        kind,
        source_hash: hash.to_owned(),
        source_path: source_text,
        source_format: describe_format(&info),
        source_rate: info.sample_rate,
        source_channels: info.channels,
        source_bits: info.bits,
        cache_file,
        peaks_file,
        cache_gain_db: if in_place { 0.0 } else { CONVERTED_CACHE_GAIN_DB },
        title,
        artist: info.artist,
        album: info.album,
        frames: m.frames,
        audible_begin: m.audible_begin,
        audible_end: m.audible_end,
        integrated_lufs: m.integrated_lufs,
        true_peak_dbtp: m.true_peak_dbtp,
        loudness_range_lu: m.loudness_range_lu,
        sample_peak_dbfs: m.sample_peak_dbfs,
        clipped_samples: clipped,
        analysis_version: CURRENT_ANALYSIS_VERSION,
        ..TrackRecord::default()
    })
}

/// Rebuilds a track's peak file (waveform, loudness series and beats) from the audio it plays, undoing the
/// cache gain so the analysis sees the original level. Measurements in the library are unchanged.
pub fn reanalyze_cache(cache_dir: &Path, track: &TrackRecord, cancelled: &dyn Fn() -> bool) -> Result<()> {
    let peaks_path = cache_dir.join(&track.peaks_file);
    let mut part = peaks_path.clone().into_os_string();
    part.push(".part");
    let part = PathBuf::from(part);
    let mut parts = PartFiles { paths: vec![part.clone()], committed: false };

    let mut input = Input::InPlace(AudioReader::open(&track.audio_path(|f| cache_dir.join(f)))?);
    let undo_gain = 10f64.powf(-track.cache_gain_db / 20.0) as f32;
    let mut study = Study::new()?;
    let mut buffer = vec![0.0f32; CHUNK_FRAMES * 2];
    loop {
        if cancelled() {
            return Err(CoreError::Cancelled);
        }
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        for v in &mut buffer[..2 * n] {
            *v *= undo_gain;
        }
        study.add(&buffer[..2 * n])?;
    }

    study.finish().1.save(&part)?;
    rename_replacing(&part, &peaks_path)?;
    parts.committed = true;
    Ok(())
}
