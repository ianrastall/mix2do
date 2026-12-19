//! The engine, ported from the C++ core's engine tests.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::limiter::{self, TruePeakLimiter};
use super::mixer::Mixer;
use super::playback::{Playback, StopReason};
use super::render_plan::{CEILING_DBTP, DEFAULT_LIMITER_BUDGET_DB, PlanVoice, RenderPlan, build_plan};
use crate::flac::FlacWriter;
use crate::import::analyzer::Analyzer;
use crate::import::analyzer::tests::{db, stereo_sine};
use crate::library::{Library, TrackRecord};
use crate::model::{Entry, Fade, FadeShape, Frames, Project, SampleClip};

const S: Frames = 96_000;

fn write_flac(dir: &Path, name: &str, audio: &[f32]) -> PathBuf {
    let path = dir.join(name);
    let mut w = FlacWriter::create(&path, (audio.len() / 2) as i64, &[]).unwrap();
    w.write(audio, 1.0).unwrap();
    w.finish().unwrap();
    path
}

fn constant(frames: Frames, value: f32) -> Vec<f32> {
    vec![value; frames as usize * 2]
}

fn voice(key: u64, file: &Path, start: Frames, length: Frames) -> PlanVoice {
    PlanVoice {
        key,
        file: file.to_owned(),
        start,
        end: start + length,
        source_start: 0,
        gain: 1.0,
        fade_in: Fade::rising(FadeShape::Linear),
        fade_in_end: start,
        fade_out: Fade::falling(FadeShape::Linear),
        fade_out_start: start + length,
        volume: Vec::new(),
    }
}

fn max_step(audio: &[f32]) -> f32 {
    (2..audio.len()).map(|i| (audio[i] - audio[i - 2]).abs()).fold(0.0, f32::max)
}

fn close(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() <= eps * (1.0 + b.abs())
}

#[test]
fn the_limiter_leaves_audio_under_the_ceiling_alone_apart_from_its_delay() {
    let mut audio = stereo_sine(96000.0, 0.5, 1000.0, db(-6.0));
    let original = audio.clone();
    let mut l = TruePeakLimiter::new(CEILING_DBTP, 80.0);
    l.process(&mut audio);
    let delay = limiter::latency() as usize;
    for i in (delay * 2..audio.len()).step_by(37) {
        assert!(close(audio[i], original[i - delay * 2], 1e-6));
    }
    assert!(l.take_max_reduction_db().abs() < 1e-9);
}

#[test]
fn the_limiter_holds_minus_1_dbtp_on_a_hot_passage_and_lets_go_afterwards() {
    let mut audio = stereo_sine(96000.0, 1.0, 997.0, db(4.0));
    audio.extend(stereo_sine(96000.0, 1.0, 997.0, db(-12.0)));
    let mut l = TruePeakLimiter::new(CEILING_DBTP, 80.0);
    l.process(&mut audio);
    let reduction = l.take_max_reduction_db();
    assert!((reduction - 5.0).abs() <= 0.5, "{reduction}");

    let mut a = Analyzer::new(-60.0).unwrap();
    a.add(&audio).unwrap();
    let m = a.finish();
    assert!(m.true_peak_dbtp <= CEILING_DBTP + 0.1, "{}", m.true_peak_dbtp);
    assert!(m.sample_peak_dbfs <= CEILING_DBTP);

    let at = (1.4 * 96000.0) as usize + limiter::latency() as usize;
    let peak = audio[at * 2..(at + 2000) * 2].iter().fold(0.0f32, |p, s| p.max(s.abs()));
    assert!(close(peak, db(-12.0) as f32, 0.005), "{peak}");
    assert!(max_step(&audio) < 0.2);
}

#[test]
fn the_mixer_sums_sounds_with_their_gains_and_fades() {
    let dir = tempfile::tempdir().unwrap();
    let a = write_flac(dir.path(), "a.flac", &constant(2 * S, 0.25));
    let b = write_flac(dir.path(), "b.flac", &constant(2 * S, 0.125));
    let mut plan = RenderPlan { length: 3 * S, master_gain: 1.0, ..RenderPlan::default() };
    plan.voices.push(voice(1, &a, 0, 2 * S));
    let mut vb = voice(2, &b, S, 2 * S);
    vb.gain = 2.0;
    vb.fade_out_start = 2 * S;
    plan.voices.push(vb);

    let mut mixer = Mixer::default();
    let mut out = vec![0.0f32; 3 * S as usize * 2];
    for pos in (0..3 * S).step_by(960) {
        let at = pos as usize * 2;
        mixer.render(&plan, pos, &mut out[at..at + 960 * 2]);
    }
    assert!(close(out[2 * 1000], 0.25, 1e-5));
    assert!(close(out[2 * (S as usize + 1000)], 0.5, 1e-5));
    assert!(close(out[2 * (2 * S as usize + S as usize / 2)], 0.125, 1e-3));
    assert!(max_step(&out) <= 0.25 + 1e-4);
}

#[test]
fn a_sound_that_jumps_or_disappears_while_playing_ramps_instead_of_clicking() {
    let dir = tempfile::tempdir().unwrap();
    let a = write_flac(dir.path(), "a.flac", &constant(4 * S, 0.4));
    let mut plan = RenderPlan { length: 4 * S, master_gain: 1.0, ..RenderPlan::default() };
    plan.voices.push(voice(1, &a, 0, 4 * S));

    let mut mixer = Mixer::default();
    let (mut first, mut second, mut third) = (vec![0.0f32; 1920], vec![0.0f32; 1920], vec![0.0f32; 1920]);
    mixer.render(&plan, 0, &mut first);

    plan.voices[0].start = S / 2;
    plan.voices[0].end = S / 2 + 4 * S;
    mixer.render(&plan, 960, &mut second);
    assert!(close(second[0], 0.4, 0.01));
    assert!(max_step(&second) < 0.01);

    plan.voices[0].start = -S;
    plan.voices[0].end = 3 * S;
    mixer.render(&plan, 1920, &mut third);
    assert!(third[0].abs() < 0.01);
    assert!(max_step(&third) < 0.01);
    assert!(close(third[2 * 959], 0.4, 1e-5));
}

#[test]
fn plans_normalize_undo_the_cache_gain_and_turn_down_when_one_track_is_too_hot() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(&dir.path().join("library.db")).unwrap();
    let id = library
        .insert(TrackRecord {
            source_hash: "h1".into(),
            cache_file: "ab/h1.flac".into(),
            peaks_file: "ab/h1.peaks".into(),
            frames: 60 * S,
            integrated_lufs: -20.0,
            true_peak_dbtp: -0.5,
            cache_gain_db: -6.0,
            ..TrackRecord::default()
        })
        .unwrap();
    let project = Project {
        playlist: vec![Entry {
            id: 1,
            track: id,
            length: 60 * S,
            r#in: 0,
            intro: S,
            outro: 50 * S,
            out: 60 * S,
            gain_db: -1.0,
            ..Entry::default()
        }],
        samples: Vec::new(),
        next_id: 2,
    };
    let plan = build_plan(&project, 7, DEFAULT_LIMITER_BUDGET_DB, true, &library, |f| dir.path().join(f));
    assert_eq!(plan.voices.len(), 1);
    assert_eq!((plan.version, plan.length), (7, 60 * S));
    let v = &plan.voices[0];
    assert!(close(v.gain, db(4.0 - 1.0 + 6.0) as f32, 1e-5));
    assert_eq!((v.fade_in_end, v.fade_out_start), (S, 50 * S));
    assert!((plan.master_gain_db - -1.5).abs() < 1e-9);
    assert_eq!(v.gain_at(0), 0.0);
    assert!(v.gain_at(60 * S - 1) < 1e-3);

    // With leveling off the song keeps its file's loudness.
    let plain = build_plan(&project, 8, DEFAULT_LIMITER_BUDGET_DB, false, &library, |f| dir.path().join(f));
    assert!(close(plain.voices[0].gain, db(-1.0 + 6.0) as f32, 1e-5));
}

#[test]
fn sample_voices_use_true_peak_and_apply_clip_gain_and_fades() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(&dir.path().join("library.db")).unwrap();
    let id = library
        .insert(TrackRecord {
            source_hash: "sample".into(),
            cache_file: "sample.flac".into(),
            frames: S,
            integrated_lufs: f64::NAN,
            true_peak_dbtp: -18.0,
            cache_gain_db: -6.0,
            ..TrackRecord::default()
        })
        .unwrap();
    let project = Project {
        playlist: vec![Entry { id: 1, length: S, out: S, ..Entry::default() }],
        samples: vec![SampleClip {
            id: 2,
            track: id,
            length: S,
            anchor: 1,
            offset: S,
            trim_out: S,
            gain_db: 10.0,
            fade_in_frames: S / 4,
            fade_out_frames: S / 2,
            ..SampleClip::default()
        }],
        next_id: 3,
    };
    let plan = build_plan(&project, 1, DEFAULT_LIMITER_BUDGET_DB, true, &library, |f| dir.path().join(f));
    let voice = &plan.voices[0];
    assert_eq!((voice.start, voice.end, plan.length), (S, 2 * S, 2 * S));
    assert_eq!((voice.fade_in_end, voice.fade_out_start), (S + S / 4, S + S / 2));
    assert!(close(voice.gain, db(12.0 + 10.0 + 6.0) as f32, 1e-5));
    assert_eq!(plan.master_gain_db, -3.0);
    assert_eq!(voice.gain_at(S), 0.0);
    assert!(close(voice.gain_at(2 * S - S / 4), voice.gain * 0.5, 1e-5));

    let quiet_id = library
        .insert(TrackRecord { source_hash: "quiet".into(), true_peak_dbtp: -900.0, ..TrackRecord::default() })
        .unwrap();
    let mut quiet_project = project;
    quiet_project.samples[0].track = quiet_id;
    let quiet_plan = build_plan(&quiet_project, 2, DEFAULT_LIMITER_BUDGET_DB, true, &library, |f| dir.path().join(f));
    assert!(close(quiet_plan.voices[0].gain, db(10.0) as f32, 1e-5));
    assert_eq!(quiet_plan.master_gain_db, 0.0);
}

#[test]
fn playback_runs_a_plan_to_its_end_on_the_null_device() {
    let dir = tempfile::tempdir().unwrap();
    let a = write_flac(dir.path(), "a.flac", &stereo_sine(96000.0, 1.0, 440.0, 0.3));
    let mut plan = RenderPlan { length: S, master_gain: 1.0, ..RenderPlan::default() };
    plan.voices.push(voice(1, &a, 0, S));

    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let playback = Playback::new(
        Box::new(move |reason, at| {
            let _ = tx.lock().unwrap().send((reason, at));
        }),
        true,
    );
    playback.set_plan(std::sync::Arc::new(plan));
    playback.play(None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mid = loop {
        let state = playback.state();
        if (state.position > 0 && state.peak_db[0] > -20.0) || !state.playing || Instant::now() >= deadline {
            break state;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(mid.playing);
    assert!(mid.device_rate > 0);
    assert!(mid.position > 0 && mid.position < S, "{}", mid.position);
    assert!(mid.peak_db[0] > -20.0, "{}", mid.peak_db[0]);

    let (reason, at) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(reason, StopReason::End);
    assert_eq!(at, S);
    assert!(!playback.state().playing);

    playback.seek(S / 2);
    assert_eq!(playback.state().position, S / 2);
}
