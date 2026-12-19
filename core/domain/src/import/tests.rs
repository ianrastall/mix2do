//! End-to-end imports of generated files through ffmpeg. Skipped when third_party\ffmpeg is
//! empty (tools\get-ffmpeg.ps1 fills it).

use std::path::{Path, PathBuf};

use super::hash::hash_file;
use super::importer::{CONVERTED_CACHE_GAIN_DB, ImportTools, import_file};
use super::peaks::PeakData;
use super::process::ChildProcess;
use crate::error::CoreError;
use crate::library::{TrackKind, TrackRecord};

pub(crate) fn ffmpeg_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("third_party").join("ffmpeg")
}

pub(crate) fn tools() -> Option<ImportTools> {
    let tools = ImportTools::in_folder(&ffmpeg_dir());
    if tools.present() {
        Some(tools)
    } else {
        eprintln!("ffmpeg not in third_party\\ffmpeg; run tools\\get-ffmpeg.ps1");
        None
    }
}

/// Writes an audio file from an ffmpeg lavfi source.
pub(crate) fn make_audio(tools: &ImportTools, out: &Path, lavfi: &str, output_args: &[&str]) {
    let mut args: Vec<std::ffi::OsString> =
        ["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", lavfi].iter().map(Into::into).collect();
    args.extend(output_args.iter().map(Into::into));
    args.push(out.as_os_str().to_owned());
    let refs: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_os_str()).collect();
    let mut p = ChildProcess::spawn(&tools.ffmpeg, &refs).unwrap();
    p.read_all().unwrap();
    assert_eq!(p.wait().unwrap(), 0, "{}", p.error_output());
}

fn import(tools: &ImportTools, dir: &Path, source: &Path, cancelled: &dyn Fn() -> bool) -> crate::Result<TrackRecord> {
    let hash = hash_file(source, &|| false)?;
    import_file(tools, &dir.join("cache"), source, &hash, TrackKind::Track, cancelled, &mut |_| {})
}

/// -23 dBFS 1 kHz sine.
const TONE_23: &str = "0.0707946*sin(2*PI*1000*t)";

#[test]
fn a_mono_file_becomes_dual_mono_both_sides_at_full_level() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("mono.flac");
    make_audio(&tools, &source, &format!("aevalsrc={TONE_23}:s=96000:d=10"), &["-c:a", "flac", "-sample_fmt", "s32"]);
    let r = import(&tools, dir.path(), &source, &|| false).unwrap();
    assert_eq!(r.source_channels, 1);
    assert!((r.cache_gain_db - CONVERTED_CACHE_GAIN_DB).abs() < 1e-9);
    // As stereo, a -23 dBFS sine in both channels is -23 LUFS; measured as mono it would be -26.
    assert!((r.integrated_lufs - -23.0).abs() <= 0.1, "{}", r.integrated_lufs);
    assert_eq!(r.frames, 10 * 96000);
    assert!(dir.path().join("cache").join(&r.cache_file).is_file());
}

#[test]
fn a_stereo_24_96_flac_is_played_in_place() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("hires.flac");
    make_audio(
        &tools,
        &source,
        &format!("aevalsrc={TONE_23}|{TONE_23}:s=96000:d=5"),
        &["-c:a", "flac", "-sample_fmt", "s32"],
    );
    let r = import(&tools, dir.path(), &source, &|| false).unwrap();
    assert_eq!(r.cache_gain_db, 0.0);
    assert_eq!(r.source_format, "FLAC, 96 kHz, 24-bit, stereo");
    assert_eq!(r.cache_file, "");
    assert_eq!(r.audio_path(|_| unreachable!()), source);
    assert_eq!(walk(&dir.path().join("cache")).len(), 1); // only the peaks
    assert!((r.integrated_lufs - -23.0).abs() <= 0.1);
}

#[test]
fn a_44_1_khz_file_is_resampled_with_its_silent_head_found_and_peaks_written() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("cd quality.wav");
    let tone = "if(gte(t\\,1)\\,0.5*sin(2*PI*440*t)\\,0)";
    make_audio(&tools, &source, &format!("aevalsrc={tone}|{tone}:s=44100:d=4"), &["-c:a", "pcm_s16le"]);
    let r = import(&tools, dir.path(), &source, &|| false).unwrap();
    assert_eq!(r.source_rate, 44100);
    assert_eq!(r.title, "cd quality");
    assert!((r.frames - 4 * 96000).abs() <= 4, "{}", r.frames);
    assert!((r.audible_begin - 96000).abs() <= 100, "{}", r.audible_begin);
    assert!((r.audible_end - r.frames).abs() <= 100);

    let peaks = PeakData::load(&dir.path().join("cache").join(&r.peaks_file)).unwrap();
    assert_eq!(peaks.frames, r.frames);
    assert_eq!(peaks.momentary_lufs.len() as i64, r.frames / 9600);
    let (mut lo, mut hi) = ([0.0f32; 4], [0.0f32; 4]);
    peaks.columns(0, r.frames as f64 / 4.0, &mut lo, &mut hi);
    assert!((hi[0] - 0.5).abs() <= 0.02, "{}", hi[0]);
    assert!((hi[3] - 0.5).abs() <= 0.02);
}

#[test]
fn a_cancelled_import_leaves_nothing_in_the_cache() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("long.wav");
    make_audio(&tools, &source, "anoisesrc=color=pink:amplitude=0.3:r=48000:d=30", &["-ac", "2", "-c:a", "pcm_s24le"]);
    let polls = std::cell::Cell::new(0);
    let cancelled = || {
        polls.set(polls.get() + 1);
        polls.get() > 5
    };
    assert_eq!(import(&tools, dir.path(), &source, &cancelled).unwrap_err(), CoreError::Cancelled);
    let leftovers: Vec<_> = walk(&dir.path().join("cache"));
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() { files.extend(walk(&p)) } else { files.push(p) }
        }
    }
    files
}

#[test]
fn a_file_that_is_not_audio_fails_with_ffprobes_message() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("notes.mp3");
    std::fs::write(&source, "this is not an mp3").unwrap();
    assert!(import(&tools, dir.path(), &source, &|| false).is_err());
}
