//! The model's rules, ported from the C++ core's model tests.

use std::collections::HashMap;

use super::constraints::check;
use super::project_file::{load_project, save_project};
use super::*;

const S: Frames = 96_000;

fn track(id: TrackId, length: Frames, r#in: Frames, intro: Frames, outro: Frames, out: Frames) -> NewEntry {
    NewEntry { track: id, length, r#in, intro, outro, out }
}

/// A 3-minute track whose live part runs from 2 s to 170 s, audible 0.5 s to 178 s.
fn song(id: TrackId) -> NewEntry {
    track(id, 180 * S, S / 2, 2 * S, 170 * S, 178 * S)
}

/// The layout invariants, checked independently of `constraints`.
fn require_sound_layout(p: &Project) {
    assert_eq!(check(p), "");
    let l = compute_layout(p);
    for (i, at) in l.entries.iter().enumerate() {
        let e = &p.playlist[i];
        if i == 0 {
            assert_eq!(at.start, 0, "no leading gap");
            continue;
        }
        let prev = &l.entries[i - 1];
        let pe = &p.playlist[i - 1];
        assert_eq!(at.start + (e.intro - e.r#in), prev.start + (pe.outro - pe.r#in), "live start meets live end");
        assert!(at.start >= prev.start);
        assert!(at.end >= prev.end);
        assert!(at.start <= prev.end, "no gap");
        if i >= 2 {
            assert!(at.start >= l.entries[i - 2].end, "never three at once");
        }
    }
    for s in &l.samples {
        assert!(s.start >= 0);
    }
}

#[test]
fn each_next_tracks_live_start_plays_at_the_previous_live_end() {
    let mut d = Document::default();
    d.insert(0, &[song(1), song(2), song(3)]).unwrap();
    let l = d.layout();
    assert_eq!(l.entries.len(), 3);
    assert_eq!(l.entries[0].start, 0);
    assert_eq!(l.entries[1].start, 168 * S);
    assert_eq!(l.entries[2].start, 336 * S);
    assert_eq!((l.entries[0].strip, l.entries[1].strip, l.entries[2].strip), (0, 1, 0));
    assert_eq!(l.length, l.entries[2].end);
    require_sound_layout(d.project());
}

#[test]
fn marker_drags_are_clamped_to_the_rules() {
    let mut d = Document::default();
    d.insert(0, &[song(1), song(2)]).unwrap();
    let a = d.project().playlist[0].id;
    let b = d.project().playlist[1].id;

    assert_eq!(d.set_marker(a, Marker::In, -5 * S).unwrap(), 0);
    assert_eq!(d.set_marker(a, Marker::Out, 500 * S).unwrap(), 180 * S);
    assert_eq!(d.set_marker(a, Marker::Intro, 175 * S).unwrap(), 170 * S);
    d.set_marker(a, Marker::Intro, 2 * S).unwrap();
    let r = d.marker_range(b, Marker::Intro).unwrap();
    assert_eq!(r.hi, 168 * S);
    assert!(d.set_marker(b, Marker::Intro, 179 * S).unwrap() <= r.hi);
    require_sound_layout(d.project());
}

#[test]
fn inserting_a_short_track_between_two_long_ones_shortens_the_overlaps() {
    let mut d = Document::default();
    d.insert(0, &[song(1), song(3)]).unwrap();
    d.insert(1, &[track(2, 10 * S, 0, 4 * S, 6 * S, 10 * S)]).unwrap();
    require_sound_layout(d.project());
    assert_eq!(d.project().playlist.len(), 3);
}

#[test]
fn undo_and_redo_step_through_edits_and_a_gesture_is_one_step() {
    let mut d = Document::default();
    d.insert(0, &[song(1), song(2)]).unwrap();
    let after_insert = d.project().clone();
    let b = d.project().playlist[1].id;

    d.begin_gesture().unwrap();
    let mut v = 2 * S;
    while v <= 20 * S {
        d.set_marker(b, Marker::Intro, v).unwrap();
        v += S;
    }
    d.end_gesture(true).unwrap();
    let after_drag = d.project().clone();
    assert_ne!(after_drag, after_insert);

    assert!(d.undo().unwrap());
    assert_eq!(d.project(), &after_insert);
    assert!(d.redo().unwrap());
    assert_eq!(d.project(), &after_drag);

    d.begin_gesture().unwrap();
    d.set_marker(b, Marker::Intro, 3 * S).unwrap();
    assert!(d.undo().is_err());
    d.end_gesture(false).unwrap(); // Escape
    assert_eq!(d.project(), &after_drag);
    assert!(d.can_undo());
    assert!(!d.can_redo());

    let version = d.version();
    let intro = d.project().playlist[1].intro;
    d.set_marker(b, Marker::Intro, intro).unwrap(); // no change: no undo step
    assert_eq!(d.version(), version);
}

#[test]
fn samples_move_with_their_track_and_survive_its_removal() {
    let mut d = Document::default();
    d.insert(0, &[song(1), song(2), song(3)]).unwrap();
    let entry = |d: &Document, i: usize| d.project().playlist[i].id;

    let before = d.layout();
    let clip = d.add_sample(NewSample { track: 9, length: 3 * S }, before.entries[1].start + 10 * S).unwrap();
    assert_eq!(d.project().samples[0].anchor, entry(&d, 1));
    assert_eq!(d.project().samples[0].offset, 10 * S);

    d.set_marker(entry(&d, 0), Marker::Outro, 100 * S).unwrap();
    assert_eq!(d.layout().samples[0].start, d.layout().entries[1].start + 10 * S);

    let order = [entry(&d, 2), entry(&d, 1), entry(&d, 0)];
    d.reorder(&order, &HashMap::new()).unwrap();
    assert_eq!(d.project().samples[0].anchor, d.project().playlist[1].id);

    let at = d.layout().samples[0].start;
    let middle = d.project().playlist[1].id;
    d.remove(&[middle]).unwrap();
    assert_eq!(d.project().samples[0].anchor, d.project().playlist[0].id);
    assert_eq!(d.layout().samples[0].start, at);
    require_sound_layout(d.project());

    d.remove_sample(clip).unwrap();
    assert!(d.project().samples.is_empty());
}

#[test]
fn clearing_the_playlist_is_one_undo_step() {
    let mut d = Document::default();
    d.insert(0, &[song(1), song(2), song(3)]).unwrap();
    let start = d.layout().entries[1].start;
    d.add_sample(NewSample { track: 9, length: 3 * S }, start).unwrap();
    let full = d.project().clone();

    let all: Vec<_> = d.project().playlist.iter().map(|e| e.id).collect();
    d.remove(&all).unwrap();
    assert!(d.project().playlist.is_empty());
    assert!(d.project().samples.is_empty());
    assert_eq!(d.layout().length, 0);

    assert!(d.undo().unwrap());
    assert_eq!(d.project(), &full);
}

#[test]
fn overlapping_samples_stack_in_rows() {
    let mut d = Document::default();
    d.insert(0, &[song(1)]).unwrap();
    for t in [10, 12, 20] {
        d.add_sample(NewSample { track: 9, length: 4 * S }, t * S).unwrap();
    }
    let l = d.layout();
    assert_eq!((l.samples[0].row, l.samples[1].row, l.samples[2].row), (0, 1, 0));
}

#[test]
fn projects_round_trip_through_json_and_drop_tracks_that_are_gone() {
    let mut d = Document::default();
    d.insert(0, &[song(1), song(2), song(3)]).unwrap();
    let first = d.project().playlist[0].id;
    d.set_gain(first, -2.5).unwrap();
    let mut custom = Fade::falling(FadeShape::SCurve);
    custom.points[1] = FadePoint::new(0.3, 0.6);
    let second = d.project().playlist[1].id;
    d.set_fade(second, false, custom).unwrap();
    d.add_sample(NewSample { track: 9, length: 2 * S }, 30 * S).unwrap();
    d.set_beats(second, BeatSettings { bpm: 133.4, scale: -1, anchor: Some(4321), bar: 7 }).unwrap();

    let json = save_project(d.project(), |id| format!("hash{id}"));
    let all = |h: &str, _: TrackId| h[4..].parse::<TrackId>().ok();
    let mut warnings = Vec::new();
    assert_eq!(&load_project(&json, all, &mut warnings).unwrap(), d.project());
    assert!(warnings.is_empty());

    let without_2 = |h: &str, _: TrackId| h[4..].parse::<TrackId>().ok().filter(|&id| id != 2);
    let partial = load_project(&json, without_2, &mut warnings).unwrap();
    assert_eq!(partial.playlist.len(), 2);
    assert_eq!(warnings.len(), 1);
    require_sound_layout(&partial);

    assert!(load_project("{\"format\":\"something else\"}", all, &mut warnings).is_err());
    assert!(load_project("not json", all, &mut warnings).is_err());
}

#[test]
fn the_saved_project_in_the_users_format_loads() {
    // The shape of a current.mix2do written by the C++ core (keys sorted, pretty printed).
    let json = r#"{
  "format": "mix2do-project",
  "next_id": 3,
  "playlist": [
    { "fade_in": { "points": [[0.0, 0.0], [0.5, 0.7071067811865476], [1.0, 1.0]], "shape": 1 },
      "fade_out": { "points": [[0.0, 1.0], [0.5, 0.7071067811865476], [1.0, 0.0]], "shape": 1 },
      "gain_db": 0.0, "id": 1, "in": 7, "intro": 38400, "length": 2142720, "out": 2142720,
      "outro": 2088867, "track": 1, "track_hash": "ebae2447ba24010b6cd68cbec46ebef0" }
  ],
  "sample_rate": 96000,
  "samples": [],
  "version": 1
}"#;
    let mut warnings = Vec::new();
    let p = load_project(json, |_, hint| Some(hint), &mut warnings).unwrap();
    assert_eq!(p.playlist.len(), 1);
    assert_eq!(p.playlist[0].outro, 2_088_867);
    assert_eq!(p.playlist[0].fade_in.shape, FadeShape::EqualPower);
    assert_eq!(p.playlist[0].beats, BeatSettings::default());
    let again = save_project(&p, |_| "ebae2447ba24010b6cd68cbec46ebef0".into());
    assert!(again.starts_with("{\n  \"format\": \"mix2do-project\",\n  \"next_id\": 3,"), "{again}");
}

/// splitmix64: enough randomness for a reproducible stress test.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in lo..=hi.
    fn uniform(&mut self, lo: Frames, hi: Frames) -> Frames {
        let span = (hi - lo) as u64 + 1;
        lo + (self.next() % span) as Frames
    }
}

#[test]
fn thousands_of_random_edits_never_break_a_rule_and_undo_always_restores() {
    let mut operations = 0;
    for seed in 1..=24u64 {
        let mut rng = Rng(seed);
        let mut d = Document::default();
        for _ in 0..500 {
            operations += 1;
            let before = d.project().clone();
            let n = d.project().playlist.len();
            let pick = |rng: &mut Rng, d: &Document| {
                let n = d.project().playlist.len();
                d.project().playlist[rng.uniform(0, n as Frames - 1) as usize].id
            };
            let op = rng.uniform(0, 99);
            let mut undoable = true;

            if op < 15 || n < 2 {
                let count = rng.uniform(1, 3);
                let add: Vec<NewEntry> = (0..count)
                    .map(|_| {
                        let length = rng.uniform(S + S / 2, 600 * S);
                        let r#in = rng.uniform(0, length - S - 1);
                        let out = rng.uniform(r#in + S, length);
                        let intro = rng.uniform(r#in, out);
                        let outro = rng.uniform(intro, out);
                        track(rng.uniform(1, 50) as TrackId, length, r#in, intro, outro, out)
                    })
                    .collect();
                let at = rng.uniform(0, n as Frames) as usize;
                d.insert(at, &add).unwrap();
            } else if op < 22 {
                let mut gone = vec![pick(&mut rng, &d)];
                if rng.uniform(0, 1) == 1 {
                    gone.push(pick(&mut rng, &d));
                }
                gone.sort_unstable();
                gone.dedup();
                d.remove(&gone).unwrap();
            } else if op < 30 {
                let mut order: Vec<EntryId> = d.project().playlist.iter().map(|e| e.id).collect();
                for i in (1..order.len()).rev() {
                    let j = rng.uniform(0, i as Frames) as usize;
                    order.swap(i, j);
                }
                d.reorder(&order, &HashMap::new()).unwrap();
            } else if op < 70 {
                let id = pick(&mut rng, &d);
                let m = Marker::ALL[rng.uniform(0, 3) as usize];
                let length = d.project().playlist[d.project().index_of(id).unwrap()].length;
                let applied = d.set_marker(id, m, rng.uniform(-length, 2 * length)).unwrap();
                let r = d.marker_range(id, m).unwrap();
                assert!(applied >= r.lo && applied <= r.hi);
            } else if op < 78 {
                let id = pick(&mut rng, &d);
                let m = Marker::ALL[rng.uniform(0, 3) as usize];
                d.begin_gesture().unwrap();
                for _ in 0..8 {
                    let length = d.project().playlist[d.project().index_of(id).unwrap()].length;
                    d.set_marker(id, m, rng.uniform(0, length)).unwrap();
                    require_sound_layout(d.project());
                }
                let commit = rng.uniform(0, 1) == 1;
                d.end_gesture(commit).unwrap();
                if !commit {
                    assert_eq!(d.project(), &before);
                    undoable = false;
                }
            } else if op < 86 {
                let length = rng.uniform(S / 10, 20 * S);
                let at = rng.uniform(-S, d.layout().length + 10 * S);
                d.add_sample(NewSample { track: 99, length }, at).unwrap();
            } else if op < 90 && !d.project().samples.is_empty() {
                let k = rng.uniform(0, d.project().samples.len() as Frames - 1) as usize;
                let id = d.project().samples[k].id;
                let at = rng.uniform(0, d.layout().length);
                d.move_sample(id, at).unwrap();
            } else if op < 95 {
                d.undo().unwrap();
                undoable = false;
            } else {
                d.redo().unwrap();
                undoable = false;
            }

            require_sound_layout(d.project());

            if undoable && d.project() != &before {
                let after = d.project().clone();
                assert!(d.undo().unwrap());
                assert_eq!(d.project(), &before);
                assert!(d.redo().unwrap());
                assert_eq!(d.project(), &after);
            }
        }
    }
    assert_eq!(operations, 24 * 500);
}

#[test]
fn a_volume_line_is_checked_and_undone() {
    let mut d = Document::default();
    let id = d.insert(0, &[song(1)]).unwrap();
    let points = vec![VolumePoint { at: 10 * S, gain: 1.0 }, VolumePoint { at: 20 * S, gain: 0.5 }];
    d.set_volume(id, points.clone()).unwrap();
    assert!(d.set_volume(id, points.iter().rev().copied().collect()).is_err());
    assert!(d.set_volume(id, vec![VolumePoint { at: 0, gain: 2.5 }]).is_err());
    assert!(d.set_volume(id, vec![VolumePoint { at: 181 * S, gain: 1.0 }]).is_err());
    assert_eq!(d.project().playlist[0].volume, points);

    // Level before the first point and after the last, straight in between on the drawn scale.
    assert!((volume_at(&points, 0) - 1.0).abs() < 1e-12);
    assert!((volume_at(&points, 30 * S) - 0.5).abs() < 1e-12);
    let middle = volume_at(&points, 15 * S);
    assert!((middle.sqrt() - (1.0 + 0.5f64.sqrt()) / 2.0).abs() < 1e-12);

    assert!(d.undo().unwrap());
    assert!(d.project().playlist[0].volume.is_empty());
}

#[test]
fn beat_settings_are_checked_and_undone() {
    let mut d = Document::default();
    let id = d.insert(0, &[song(1)]).unwrap();
    let steady = BeatSettings { bpm: 120.0, anchor: Some(S), ..BeatSettings::default() };
    d.set_beats(id, steady).unwrap();
    assert!(d.set_beats(id, BeatSettings { bpm: 1000.0, ..steady }).is_err());
    assert_eq!(d.project().playlist[0].beats, steady);
    assert!(d.undo().unwrap());
    assert_eq!(d.project().playlist[0].beats, BeatSettings::default());
}

#[test]
fn trimming_a_samples_start_keeps_the_rest_where_it_was() {
    let mut d = Document::default();
    d.insert(0, &[song(1)]).unwrap();
    let id = d.add_sample(NewSample { track: 9, length: 10 * S }, 20 * S).unwrap();
    d.trim_sample(id, 2 * S, 8 * S).unwrap();
    let l = d.layout();
    assert_eq!((l.samples[0].start, l.samples[0].end), (22 * S, 28 * S));
    require_sound_layout(d.project());
}

#[test]
fn moving_a_song_resets_only_the_intros_and_outros_that_meet_a_new_song() {
    let mut d = Document::default();
    d.insert(0, &[song(1), song(2), song(3), song(4), song(5)]).unwrap();
    let ids: Vec<EntryId> = d.project().playlist.iter().map(|e| e.id).collect();
    for id in &ids {
        d.set_marker(*id, Marker::Intro, 20 * S).unwrap();
        d.set_marker(*id, Marker::Outro, 150 * S).unwrap();
    }
    let before = d.project().clone();
    let defaults: HashMap<EntryId, NewEntry> = d.project().playlist.iter().map(|e| (e.id, song(e.track))).collect();
    let markers = |d: &Document| -> Vec<(Frames, Frames)> {
        d.project().playlist.iter().map(|e| (e.intro / S, e.outro / S)).collect()
    };

    // 1 2 3 4 5 -> 1 2 3 5 4: the changes from 1 to 2 and 2 to 3 stay as they were set.
    d.reorder(&[ids[0], ids[1], ids[2], ids[4], ids[3]], &defaults).unwrap();
    assert_eq!(markers(&d), [(20, 150), (20, 150), (20, 170), (2, 170), (2, 170)]);
    require_sound_layout(d.project());

    // One undo step brings every marker back, and the same order again changes nothing.
    assert!(d.undo().unwrap());
    assert_eq!(d.project(), &before);
    d.reorder(&ids, &defaults).unwrap();
    assert_eq!(d.project(), &before);

    // Trims stay, and a default outside them stops at the trim.
    d.set_marker(ids[4], Marker::In, 10 * S).unwrap();
    d.set_marker(ids[4], Marker::Out, 160 * S).unwrap();
    d.reorder(&[ids[4], ids[0], ids[1], ids[2], ids[3]], &defaults).unwrap();
    let first = &d.project().playlist[0];
    assert_eq!((first.r#in / S, first.intro / S, first.outro / S, first.out / S), (10, 10, 160, 160));
    require_sound_layout(d.project());
}
