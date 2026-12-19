//! Projects are JSON (`current.mix2do`). Tracks are referred to by source hash (with the library
//! id as a hint), so a project survives a rebuilt library as long as the same files are in it.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::beats::BeatSettings;
use super::constraints;
use super::fade::{Fade, FadePoint, FadeShape};
use super::project::{Entry, Project, SampleClip, TrackId, VolumePoint};
use crate::error::{CoreError, Result};

const FORMAT_NAME: &str = "mix2do-project";
/// 2: volume lines. 3: beats.
const FORMAT_VERSION: i64 = 3;

fn fade_to_json(f: &Fade) -> Value {
    let points: Vec<Value> = f.points.iter().map(|p| json!([p.u, p.gain])).collect();
    json!({ "shape": f.shape as i32, "points": points })
}

fn fade_from_json(j: &Value, fallback: Fade) -> Result<Fade> {
    let shape = j.get("shape").and_then(Value::as_i64).ok_or_else(|| damaged("fade without a shape"))?;
    let points = j.get("points").and_then(Value::as_array).ok_or_else(|| damaged("fade without points"))?;
    let Some(shape) = i32::try_from(shape).ok().and_then(FadeShape::from_i32) else { return Ok(fallback) };
    if points.len() != 3 {
        return Ok(fallback);
    }
    let mut fade = Fade { shape, points: [FadePoint::default(); 3] };
    for (k, p) in points.iter().enumerate() {
        let u = p.get(0).and_then(Value::as_f64).ok_or_else(|| damaged("bad fade point"))?;
        let gain = p.get(1).and_then(Value::as_f64).ok_or_else(|| damaged("bad fade point"))?;
        fade.points[k] = FadePoint::new(u, gain);
    }
    Ok(if fade.valid() { fade } else { fallback })
}

fn damaged(what: &str) -> CoreError {
    CoreError::internal(format!("damaged project file: {what}"))
}

/// Pretty JSON with sorted keys, as the C++ core wrote it.
pub fn save_project(p: &Project, hash_of: impl Fn(TrackId) -> String) -> String {
    let playlist: Vec<Value> = p
        .playlist
        .iter()
        .map(|e| {
            json!({
                "id": e.id,
                "track": e.track,
                "track_hash": hash_of(e.track),
                "length": e.length,
                "in": e.r#in,
                "intro": e.intro,
                "outro": e.outro,
                "out": e.out,
                "gain_db": e.gain_db,
                "fade_in": fade_to_json(&e.fade_in),
                "fade_out": fade_to_json(&e.fade_out),
                "volume": e.volume.iter().map(|p| json!([p.at, p.gain])).collect::<Vec<_>>(),
                "beats": json!({
                    "bpm": e.beats.bpm,
                    "scale": e.beats.scale,
                    "anchor": e.beats.anchor,
                    "bar": e.beats.bar,
                }),
            })
        })
        .collect();
    let samples: Vec<Value> = p
        .samples
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "track": s.track,
                "track_hash": hash_of(s.track),
                "length": s.length,
                "anchor": s.anchor,
                "offset": s.offset,
                "trim_in": s.trim_in,
                "trim_out": s.trim_out,
                "gain_db": s.gain_db,
                "fade_in_frames": s.fade_in_frames,
                "fade_out_frames": s.fade_out_frames,
            })
        })
        .collect();
    let doc = json!({
        "format": FORMAT_NAME,
        "version": FORMAT_VERSION,
        "sample_rate": 96000,
        "next_id": p.next_id,
        "playlist": playlist,
        "samples": samples,
    });
    serde_json::to_string_pretty(&doc).expect("a JSON value always serializes")
}

fn field<'a>(j: &'a Value, key: &str) -> Result<&'a Value> {
    j.get(key).ok_or_else(|| damaged(&format!("missing \"{key}\"")))
}

fn int(j: &Value, key: &str) -> Result<i64> {
    field(j, key)?.as_i64().ok_or_else(|| damaged(&format!("\"{key}\" is not an integer")))
}

fn uint(j: &Value, key: &str) -> Result<u64> {
    field(j, key)?.as_u64().ok_or_else(|| damaged(&format!("\"{key}\" is not an id")))
}

fn text<'a>(j: &'a Value, key: &str) -> Result<&'a str> {
    field(j, key)?.as_str().ok_or_else(|| damaged(&format!("\"{key}\" is not text")))
}

fn real_or(j: &Value, key: &str, default: f64) -> f64 {
    j.get(key).and_then(Value::as_f64).unwrap_or(default)
}

fn volume_from_json(entry: &Value) -> Result<Vec<VolumePoint>> {
    let Some(points) = entry.get("volume").and_then(Value::as_array) else { return Ok(Vec::new()) };
    points
        .iter()
        .map(|p| {
            let at = p.get(0).and_then(Value::as_i64).ok_or_else(|| damaged("bad volume point"))?;
            let gain = p.get(1).and_then(Value::as_f64).ok_or_else(|| damaged("bad volume point"))?;
            Ok(VolumePoint { at, gain })
        })
        .collect()
}

/// Missing or unusable settings are the default ones.
fn beats_from_json(entry: &Value, length: i64) -> BeatSettings {
    let read = || {
        let j = entry.get("beats")?;
        let small = |key| j.get(key)?.as_i64().and_then(|v| i32::try_from(v).ok());
        Some(BeatSettings {
            bpm: j.get("bpm")?.as_f64()?,
            scale: small("scale")?,
            anchor: j.get("anchor").and_then(Value::as_i64),
            bar: small("bar")?,
        })
    };
    read().filter(|b| b.valid(length)).unwrap_or_default()
}

/// Entries whose track cannot be resolved are dropped (with a warning), along with their
/// samples; the rest are repaired to obey every rule. Fails for a file that is not a Mix2DO
/// project, or one saved by a newer version.
pub fn load_project(
    text_in: &str,
    resolve: impl Fn(&str, TrackId) -> Option<TrackId>,
    warnings: &mut Vec<String>,
) -> Result<Project> {
    let doc: Value =
        serde_json::from_str(text_in).map_err(|e| CoreError::internal(format!("not a Mix2DO project: {e}")))?;
    if doc.get("format").and_then(Value::as_str) != Some(FORMAT_NAME) {
        return Err(CoreError::internal("not a Mix2DO project"));
    }
    if doc.get("version").and_then(Value::as_i64).unwrap_or(0) > FORMAT_VERSION {
        return Err(CoreError::internal("the project was saved by a newer Mix2DO"));
    }

    let mut p = Project { next_id: uint(&doc, "next_id")?, ..Project::default() };
    let mut kept = HashSet::new();
    for j in field(&doc, "playlist")?.as_array().ok_or_else(|| damaged("\"playlist\" is not a list"))? {
        let Some(track) = resolve(text(j, "track_hash")?, uint(j, "track")?) else {
            warnings.push("a playlist track is no longer in the library and was left out".into());
            continue;
        };
        let e = Entry {
            id: uint(j, "id")?,
            track,
            length: int(j, "length")?,
            r#in: int(j, "in")?,
            intro: int(j, "intro")?,
            outro: int(j, "outro")?,
            out: int(j, "out")?,
            gain_db: real_or(j, "gain_db", 0.0),
            fade_in: fade_from_json(field(j, "fade_in")?, Fade::rising(FadeShape::EqualPower))?,
            fade_out: fade_from_json(field(j, "fade_out")?, Fade::falling(FadeShape::EqualPower))?,
            volume: volume_from_json(j)?,
            beats: beats_from_json(j, int(j, "length")?),
        };
        kept.insert(e.id);
        p.playlist.push(e);
    }
    for j in field(&doc, "samples")?.as_array().ok_or_else(|| damaged("\"samples\" is not a list"))? {
        let track = resolve(text(j, "track_hash")?, uint(j, "track")?);
        let anchor = uint(j, "anchor")?;
        let Some(track) = track.filter(|_| kept.contains(&anchor)) else {
            warnings.push("a sample's track or entry is gone and it was left out".into());
            continue;
        };
        p.samples.push(SampleClip {
            id: uint(j, "id")?,
            track,
            length: int(j, "length")?,
            anchor,
            offset: int(j, "offset")?,
            trim_in: int(j, "trim_in")?,
            trim_out: int(j, "trim_out")?,
            gain_db: real_or(j, "gain_db", 0.0),
            fade_in_frames: j.get("fade_in_frames").and_then(Value::as_i64).unwrap_or(0),
            fade_out_frames: j.get("fade_out_frames").and_then(Value::as_i64).unwrap_or(0),
        });
    }

    constraints::repair_joints(&mut p);
    let problem = constraints::check(&p);
    if !problem.is_empty() {
        return Err(damaged(&problem));
    }
    Ok(p)
}
