//! End-to-end imports through ffmpeg. Skipped when third_party\ffmpeg is
//! empty (tools\build-ffmpeg.ps1 fills it).

use std::path::{Path, PathBuf};

use super::analyzer::tests::stereo_sine;
use super::hash::hash_file;
use super::importer::{CONVERTED_CACHE_GAIN_DB, ImportTools, import_file};
use super::peaks::PeakData;
use crate::error::CoreError;
use crate::flac::FlacWriter;
use crate::library::{TrackKind, TrackRecord};
use crate::source::tests::write_wav;

pub(crate) fn ffmpeg_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("third_party").join("ffmpeg")
}

pub(crate) fn tools() -> Option<ImportTools> {
    let tools = ImportTools::in_folder(&ffmpeg_dir());
    if tools.present() {
        Some(tools)
    } else {
        eprintln!("ffmpeg not in third_party\\ffmpeg; run tools\\build-ffmpeg.ps1");
        None
    }
}

/// Two seconds of [`TONE_23`], one file for each kind of file the app offers to open.
fn testdata(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join(name)
}

fn import(tools: &ImportTools, dir: &Path, source: &Path, cancelled: &dyn Fn() -> bool) -> crate::Result<TrackRecord> {
    let hash = hash_file(source, &|| false)?;
    import_file(tools, &dir.join("cache"), source, &hash, TrackKind::Track, cancelled, &mut |_| {})
}

/// The level of a -23 dBFS sine.
const TONE_23: f64 = 0.070_794_6;

#[test]
fn every_kind_of_file_the_app_offers_is_read() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    for (file, format) in [
        ("tone.mp3", "MP3, 44.1 kHz, stereo"),
        ("aac.m4a", "AAC, 44.1 kHz, stereo"),
        ("tone.aac", "AAC, 44.1 kHz, stereo"),
        ("alac.m4a", "ALAC, 44.1 kHz, 24-bit, stereo"),
        ("tone.ogg", "VORBIS, 44.1 kHz, stereo"),
        ("tone.opus", "OPUS, 48 kHz, stereo"),
        ("tone.wma", "WMAV2, 44.1 kHz, stereo"),
        ("tone.aiff", "PCM, 22.1 kHz, 16-bit, stereo"),
        ("tone.wv", "WAVPACK, 44.1 kHz, 32-bit, stereo"),
        ("tone.flac", "FLAC, 44.1 kHz, 24-bit, stereo"),
    ] {
        let r = import(&tools, dir.path(), &testdata(file), &|| false).unwrap_or_else(|e| panic!("{file}: {e:?}"));
        assert_eq!(r.source_format, format, "{file}");
        // Lossy formats add a little near-silence at the ends.
        assert!((r.integrated_lufs - -23.0).abs() <= 0.6, "{file}: {}", r.integrated_lufs);
        assert!((r.frames - 2 * 96000).abs() <= 9600, "{file}: {}", r.frames);
        // An AAC stream has no tags, so it goes by its file name.
        let tags = if file == "tone.aac" { ("tone", "") } else { ("Tone", "Mix2DO") };
        assert_eq!((r.title.as_str(), r.artist.as_str()), tags, "{file}");
    }
}

#[test]
fn a_mono_file_becomes_dual_mono_both_sides_at_full_level() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let source = testdata("mono.flac");
    let r = import(&tools, dir.path(), &source, &|| false).unwrap();
    assert_eq!(r.source_channels, 1);
    assert!((r.cache_gain_db - CONVERTED_CACHE_GAIN_DB).abs() < 1e-9);
    // As stereo, a -23 dBFS sine in both channels is -23 LUFS; measured as mono it would be -26.
    assert!((r.integrated_lufs - -23.0).abs() <= 0.1, "{}", r.integrated_lufs);
    assert_eq!(r.frames, 2 * 96000);
    assert!(dir.path().join("cache").join(&r.cache_file).is_file());
}

#[test]
fn a_stereo_24_96_flac_is_played_in_place() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("hires.flac");
    let mut flac = FlacWriter::create(&source, 5 * 96000, &[]).unwrap();
    flac.write(&stereo_sine(96000.0, 5.0, 1000.0, TONE_23), 1.0).unwrap();
    flac.finish().unwrap();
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
    let mut audio = vec![0.0; 2 * 44100];
    audio.extend(stereo_sine(44100.0, 3.0, 440.0, 0.5));
    write_wav(&source, 44100, &audio);
    let r = import(&tools, dir.path(), &source, &|| false).unwrap();
    assert_eq!(r.source_rate, 44100);
    assert_eq!(r.title, "YYZ"); // from its tags
    assert!((r.frames - 4 * 96000).abs() <= 4, "{}", r.frames);
    assert!((r.audible_begin - 96000).abs() <= 100, "{}", r.audible_begin);
    assert!((r.audible_end - r.frames).abs() <= 100);

    let peaks = PeakData::load(&dir.path().join("cache").join(&r.peaks_file)).unwrap();
    assert_eq!(peaks.frames, r.frames);
    assert_eq!(peaks.momentary_lufs.len() as i64, r.frames / 9600);
    assert_eq!(peaks.beats, Some(Vec::new())); // looked for, and a tone has none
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
    write_wav(&source, 48000, &stereo_sine(48000.0, 30.0, 440.0, 0.3));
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
