//! Render an immutable mix to stereo 24-bit FLAC. All passes use bounded buffers.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use ebur128::{EbuR128, Mode};
use tempfile::{NamedTempFile, TempPath};

use super::limiter::{self, TruePeakLimiter};
use super::mixer::Mixer;
use super::render_plan::{CEILING_DBTP, RenderPlan};
use crate::error::{CoreError, Result};
use crate::files::rename_replacing;
use crate::flac::{FlacWriter, TrackReader};
use crate::model::Frames;
use crate::{SAMPLE_RATE, lock};

const BLOCK: usize = 8192;
// Leave room for quantization and differences between true-peak interpolators.
const RENDER_CEILING: f64 = CEILING_DBTP - 0.10;
const RECHECK_THRESHOLD: f64 = CEILING_DBTP - 0.05;

pub struct ExportOptions {
    pub path: PathBuf,
    pub cue_sheet: String,
    pub tracklist: String,
    pub replace_cue_sheet: bool,
    pub replace_tracklist: bool,
    pub replace_audio: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum ExportPhase {
    #[default]
    Idle = 0,
    Analyzing = 1,
    Encoding = 2,
    Verifying = 3,
    Cancelling = 4,
    Completed = 5,
    Cancelled = 6,
    Failed = 7,
    Publishing = 8,
}

impl ExportPhase {
    pub fn active(self) -> bool {
        matches!(self, Self::Analyzing | Self::Encoding | Self::Verifying | Self::Cancelling | Self::Publishing)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExportStatus {
    pub phase: ExportPhase,
    pub progress: f64,
    pub path: PathBuf,
    pub frames: Frames,
    pub true_peak_dbtp: f64,
    pub master_reduction_db: f64,
    pub message: String,
}

pub(crate) struct ExportJob {
    status: Arc<Mutex<ExportStatus>>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ExportJob {
    pub fn start(plan: Arc<RenderPlan>, options: ExportOptions) -> Result<Self> {
        let status = Arc::new(Mutex::new(ExportStatus {
            phase: ExportPhase::Analyzing,
            path: options.path.clone(),
            frames: plan.length,
            ..ExportStatus::default()
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let (worker_status, worker_cancel) = (Arc::clone(&status), Arc::clone(&cancel));
        let worker = thread::Builder::new().name("mixcore export".into()).spawn(move || {
            let progress = |phase, fraction| {
                let mut status = lock(&worker_status);
                if status.phase != ExportPhase::Cancelling {
                    status.phase = phase;
                    status.progress = fraction;
                }
            };
            let outcome = std::panic::catch_unwind(|| export_mix(&plan, options, &worker_cancel, progress))
                .unwrap_or_else(|_| Err(CoreError::internal("the export worker stopped unexpectedly")));
            let mut status = lock(&worker_status);
            match outcome {
                Ok((peak, reduction, warning)) => {
                    status.phase = ExportPhase::Completed;
                    status.progress = 1.0;
                    status.true_peak_dbtp = peak;
                    status.master_reduction_db = reduction;
                    status.message = warning;
                }
                Err(CoreError::Cancelled) => status.phase = ExportPhase::Cancelled,
                Err(e) => {
                    status.phase = ExportPhase::Failed;
                    status.message = e.to_string();
                }
            }
        })?;
        Ok(Self { status, cancel, worker: Some(worker) })
    }

    pub fn status(&self) -> ExportStatus {
        lock(&self.status).clone()
    }

    pub fn cancel(&self) {
        let mut status = lock(&self.status);
        if matches!(status.phase, ExportPhase::Analyzing | ExportPhase::Encoding | ExportPhase::Verifying) {
            self.cancel.store(true, Ordering::Relaxed);
            status.phase = ExportPhase::Cancelling;
        }
    }
}

impl Drop for ExportJob {
    fn drop(&mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) { Err(CoreError::Cancelled) } else { Ok(()) }
}

fn mix_blocks(
    plan: &RenderPlan,
    tail: Frames,
    cancel: &AtomicBool,
    mut consume: impl FnMut(Frames, &mut [f32]) -> Result<()>,
) -> Result<()> {
    let mut mixer = Mixer::default();
    let mut buffer = vec![0.0; BLOCK * 2];
    let end = plan.length + tail;
    let mut pos = 0;
    while pos < end {
        check_cancel(cancel)?;
        let count = (end - pos).min(BLOCK as Frames);
        let mixed = (plan.length - pos).clamp(0, count) as usize;
        let block = &mut buffer[..count as usize * 2];
        if mixed > 0 {
            mixer.render(plan, pos, &mut block[..mixed * 2]);
            if let Some(path) = mixer.take_failures().into_iter().next() {
                return Err(CoreError::internal(format!("cannot read audio from {}", path.display())));
            }
        }
        block[mixed * 2..].fill(0.0);
        if !block.iter().all(|v| v.is_finite()) {
            return Err(CoreError::internal("the mix contains an invalid audio level"));
        }
        consume(pos, block)?;
        pos += count;
    }
    Ok(())
}

fn meter() -> Result<EbuR128> {
    EbuR128::new(2, SAMPLE_RATE as u32, Mode::TRUE_PEAK)
        .map_err(|e| CoreError::internal(format!("true peak meter: {e}")))
}

fn measure(meter: &mut EbuR128, block: &[f32]) -> Result<()> {
    meter.add_frames_f32(block).map_err(|e| CoreError::internal(format!("true peak meter: {e}")))
}

fn peak_db(mut meter: EbuR128) -> Result<f64> {
    // Flush the interpolation filter so a peak in the last frames is measured.
    measure(&mut meter, &[0.0; 256])?;
    let peak = [0, 1]
        .into_iter()
        .try_fold(0.0f64, |peak, ch| meter.true_peak(ch).map(|value| peak.max(value)))
        .map_err(|e| CoreError::internal(format!("true peak meter: {e}")))?;
    Ok(20.0 * peak.log10())
}

fn encode(
    plan: &RenderPlan,
    path: &Path,
    master_db: f64,
    trim_db: f64,
    cancel: &AtomicBool,
    progress: &impl Fn(ExportPhase, f64),
) -> Result<(f64, i64)> {
    let delay = limiter::latency();
    let mut limiter = TruePeakLimiter::new(RENDER_CEILING, 80.0).with_max_reduction(plan.limiter_budget_db);
    let master = 10f64.powf(master_db / 20.0) as f32;
    let trim = 10f64.powf(trim_db / 20.0) as f32;
    let mut writer = FlacWriter::create(path, plan.length, &[])?;
    let mut meter = meter()?;
    progress(ExportPhase::Encoding, 0.0);
    mix_blocks(plan, delay, cancel, |pos, block| {
        for x in &mut *block {
            *x *= master;
        }
        limiter.process(block);
        let count = block.len() as Frames / 2;
        let skip = (delay - pos).clamp(0, count) as usize * 2;
        let block = &mut block[skip..];
        if !block.is_empty() {
            for x in &mut *block {
                *x *= trim;
            }
            measure(&mut meter, block)?;
            writer.write(block, 1.0)?;
        }
        let written = (pos + count - delay).max(0);
        progress(ExportPhase::Encoding, written as f64 / plan.length as f64);
        Ok(())
    })?;
    Ok((peak_db(meter)?, writer.finish()?))
}

fn verify_file(path: &Path, length: Frames, cancel: &AtomicBool, progress: &impl Fn(ExportPhase, f64)) -> Result<f64> {
    let mut reader = TrackReader::open(path)?;
    if reader.frames() != length {
        return Err(CoreError::internal("the saved FLAC has the wrong length"));
    }
    let mut meter = meter()?;
    let mut buffer = vec![0.0; BLOCK * 2];
    progress(ExportPhase::Verifying, 0.0);
    while reader.position() < length {
        check_cancel(cancel)?;
        let count = (length - reader.position()).min(BLOCK as Frames) as usize;
        let block = &mut buffer[..count * 2];
        if reader.read(block) != count || reader.had_decode_error() {
            return Err(CoreError::internal("the saved FLAC could not be verified"));
        }
        measure(&mut meter, block)?;
        progress(ExportPhase::Verifying, reader.position() as f64 / length as f64);
    }
    peak_db(meter)
}

fn temporary_file(parent: &Path) -> Result<NamedTempFile> {
    tempfile::Builder::new()
        .prefix(".mix2do-export-")
        .tempfile_in(parent)
        .map_err(|e| CoreError::internal(format!("cannot write in {}: {e}", parent.display())))
}

fn stage_companion(parent: &Path, path: PathBuf, text: &str, replace: bool) -> Result<(TempPath, PathBuf)> {
    if path.is_dir() || (path.exists() && !replace) {
        return Err(CoreError::state(format!("{} already exists", path.display())));
    }
    let mut file = temporary_file(parent)?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.as_file().sync_data())
        .map_err(|e| CoreError::internal(format!("cannot write {}: {e}", path.display())))?;
    Ok((file.into_temp_path(), path))
}

fn publish_file(temp: TempPath, path: &Path, replace: bool) -> Result<()> {
    if replace {
        rename_replacing(&temp, path)
    } else {
        temp.persist_noclobber(path)
            .map_err(|e| CoreError::internal(format!("cannot save {}: {}", path.display(), e.error)))
    }
}

fn export_mix(
    plan: &RenderPlan,
    options: ExportOptions,
    cancel: &AtomicBool,
    progress: impl Fn(ExportPhase, f64),
) -> Result<(f64, f64, String)> {
    let parent = options.path.parent().ok_or_else(|| CoreError::invalid("choose an export folder"))?;
    if options.path.exists() && !options.replace_audio {
        return Err(CoreError::state(format!("{} already exists", options.path.display())));
    }
    let audio = temporary_file(parent)?.into_temp_path();
    let mut companions = Vec::new();
    for (extension, text, replace) in
        [("cue", options.cue_sheet, options.replace_cue_sheet), ("txt", options.tracklist, options.replace_tracklist)]
    {
        if !text.is_empty() {
            let (temp, path) = stage_companion(parent, options.path.with_extension(extension), &text, replace)?;
            companions.push((temp, path, replace));
        }
    }
    let mut dry = meter()?;
    mix_blocks(plan, 0, cancel, |pos, block| {
        measure(&mut dry, block)?;
        progress(ExportPhase::Analyzing, (pos + block.len() as Frames / 2) as f64 / plan.length as f64);
        Ok(())
    })?;
    let master_db = (RENDER_CEILING + plan.limiter_budget_db - peak_db(dry)?).min(0.0);
    let (peak, clipped) = encode(plan, &audio, master_db, 0.0, cancel, &progress)?;
    let mut trim_db = 0.0;
    if peak > RECHECK_THRESHOLD || clipped > 0 {
        trim_db = RENDER_CEILING - peak;
        let (_, clipped) = encode(plan, &audio, master_db, trim_db, cancel, &progress)?;
        if clipped > 0 {
            return Err(CoreError::internal("peak protection could not prevent clipping"));
        }
    }
    let peak = verify_file(&audio, plan.length, cancel, &progress)?;
    if peak > CEILING_DBTP {
        return Err(CoreError::internal("the saved FLAC exceeded the true-peak ceiling"));
    }
    OpenOptions::new().write(true).open(&audio).and_then(|file| file.sync_data())?;
    progress(ExportPhase::Publishing, 0.0);
    check_cancel(cancel)?;
    // Once publication starts, finish it. A cancellation before here leaves existing files intact.
    publish_file(audio, &options.path, options.replace_audio)?;
    let mut warnings = Vec::new();
    for (temp, path, replace) in companions {
        if let Err(e) = publish_file(temp, &path, replace) {
            warnings.push(e.to_string());
        }
    }
    Ok((peak, -(master_db + trim_db), warnings.join(". ")))
}

#[cfg(test)]
mod tests {
    use super::super::render_plan::PlanVoice;
    use super::*;
    use crate::model::{Fade, FadeShape};

    fn one_voice(file: PathBuf, length: Frames) -> RenderPlan {
        RenderPlan {
            length,
            limiter_budget_db: super::super::render_plan::DEFAULT_LIMITER_BUDGET_DB,
            voices: vec![PlanVoice {
                key: 1,
                file,
                start: 0,
                end: length,
                source_start: 0,
                gain: 1.0,
                fade_in: Fade::rising(FadeShape::Linear),
                fade_in_end: 0,
                fade_out: Fade::falling(FadeShape::Linear),
                fade_out_start: length,
                volume: Vec::new(),
            }],
            ..RenderPlan::default()
        }
    }

    #[test]
    fn cancellation_preserves_existing_files_and_removes_staged_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.flac");
        let cue = path.with_extension("cue");
        std::fs::write(&path, b"original audio").unwrap();
        std::fs::write(&cue, b"original cue").unwrap();
        let plan = RenderPlan { length: SAMPLE_RATE, ..RenderPlan::default() };
        let options = ExportOptions {
            path: path.clone(),
            cue_sheet: "new cue".into(),
            tracklist: "new tracklist".into(),
            replace_audio: true,
            replace_cue_sheet: true,
            replace_tracklist: false,
        };
        let cancel = AtomicBool::new(false);
        let result = export_mix(&plan, options, &cancel, |phase, progress| {
            if phase == ExportPhase::Encoding && progress > 0.0 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(result, Err(CoreError::Cancelled));
        assert_eq!(std::fs::read(&path).unwrap(), b"original audio");
        assert_eq!(std::fs::read(&cue).unwrap(), b"original cue");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_missing_cache_file_leaves_no_export() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.flac");
        let plan = one_voice(dir.path().join("missing.flac"), SAMPLE_RATE);
        let options = ExportOptions {
            path,
            cue_sheet: "new cue".into(),
            tracklist: "new tracklist".into(),
            replace_audio: false,
            replace_cue_sheet: false,
            replace_tracklist: false,
        };
        let err = export_mix(&plan, options, &AtomicBool::new(false), |_, _| {}).unwrap_err();
        assert!(err.message().contains("cannot read audio"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_limiter_delay_does_not_shift_or_drop_the_first_and_last_samples() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("source.flac");
        let output = dir.path().join("mix.flac");
        let frames = BLOCK + 13;
        let mut signal = vec![0.0; frames * 2];
        signal[0] = 0.25;
        signal[frames * 2 - 1] = -0.25;
        let mut writer = FlacWriter::create(&input, frames as Frames, &[]).unwrap();
        writer.write(&signal, 1.0).unwrap();
        writer.finish().unwrap();
        let options = ExportOptions {
            path: output.clone(),
            cue_sheet: String::new(),
            tracklist: String::new(),
            replace_audio: false,
            replace_cue_sheet: false,
            replace_tracklist: false,
        };
        let plan = one_voice(input, frames as Frames);
        let (_, reduction, _) = export_mix(&plan, options, &AtomicBool::new(false), |_, _| {}).unwrap();
        assert_eq!(reduction, 0.0);
        let mut reader = TrackReader::open(&output).unwrap();
        assert_eq!(reader.frames(), frames as Frames);
        let mut decoded = vec![0.0; frames * 2];
        assert_eq!(reader.read(&mut decoded), frames);
        assert!(decoded.iter().zip(signal).all(|(actual, expected)| (actual - expected).abs() < 3e-7));
    }
}
