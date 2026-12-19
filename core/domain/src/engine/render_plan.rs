//! An immutable snapshot of what to play, made after every edit and handed to the engine.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::library::{Library, TrackRecord};
use crate::model::{Fade, FadeShape, Frames, Project, VolumePoint, compute_layout, volume_at};

/// Every song plays at this integrated loudness, before its own gain, unless leveling is off.
pub const TARGET_LUFS: f64 = -16.0;
/// Samples can be too short for integrated loudness. Use their measured true peak.
pub const SAMPLE_TARGET_DBTP: f64 = -6.0;
/// One step of the 24-bit cache, rounded up to a whole decibel.
const MIN_CACHED_SAMPLE_PEAK_DBFS: f64 = -138.0;

/// The limiter's ceiling, and how much it may take off before the whole mix is turned down
/// instead (docs/decisions.md, "Peaks").
pub const CEILING_DBTP: f64 = -1.0;
pub const DEFAULT_LIMITER_BUDGET_DB: f64 = 2.0;

/// One sound in the mix, everything resolved to mix time and one linear gain.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanVoice {
    /// The entry or clip id: the same sound keeps its key across edits.
    pub key: u64,
    pub file: PathBuf,
    /// Mix time it starts.
    pub start: Frames,
    /// Mix time it stops.
    pub end: Frames,
    /// Frame of the file that plays at `start`.
    pub source_start: Frames,
    /// Normalization and its own gain, with the cache gain undone.
    pub gain: f32,
    pub fade_in: Fade,
    /// Mix time; the fade-in runs start..fade_in_end.
    pub fade_in_end: Frames,
    pub fade_out: Fade,
    /// Mix time; the fade-out runs fade_out_start..end.
    pub fade_out_start: Frames,
    /// The volume line, in mix time.
    pub volume: Vec<VolumePoint>,
}

impl PlanVoice {
    /// Linear gain at mix time t (inside start..end), fades included.
    pub fn gain_at(&self, t: Frames) -> f32 {
        let mut g = f64::from(self.gain);
        if t < self.fade_in_end && self.fade_in_end > self.start {
            g *= self.fade_in.gain_at((t - self.start) as f64 / (self.fade_in_end - self.start) as f64);
        }
        if t >= self.fade_out_start && self.end > self.fade_out_start {
            g *= self.fade_out.gain_at((t - self.fade_out_start) as f64 / (self.end - self.fade_out_start) as f64);
        }
        if !self.volume.is_empty() {
            g *= volume_at(&self.volume, t);
        }
        g as f32
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RenderPlan {
    /// By start.
    pub voices: Vec<PlanVoice>,
    pub length: Frames,
    /// Below 1 when a track would need more than the limiter's budget.
    pub master_gain: f32,
    pub master_gain_db: f64,
    pub limiter_budget_db: f64,
    pub version: u64,
}

fn from_db(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// What leveling adds to a song, in decibels. Off, or for a song too quiet to measure, it adds
/// nothing and the song plays as loud as its file.
pub fn leveling_db(track: &TrackRecord, level_songs: bool) -> f64 {
    if level_songs && track.integrated_lufs.is_finite() { TARGET_LUFS - track.integrated_lufs } else { 0.0 }
}

/// Builds the plan for a project. Tracks the library no longer has are left out.
pub fn build_plan(
    project: &Project,
    version: u64,
    limiter_budget_db: f64,
    level_songs: bool,
    library: &Library,
    cache_path: impl Fn(&str) -> PathBuf,
) -> Arc<RenderPlan> {
    let layout = compute_layout(project);
    let mut plan = RenderPlan { version, length: layout.length, limiter_budget_db, ..RenderPlan::default() };
    // The loudest true peak any one sound reaches in the mix, to size the master gain.
    let mut loudest_peak_db = f64::NEG_INFINITY;

    for (e, at) in project.playlist.iter().zip(&layout.entries) {
        let Some(track) = library.get(e.track) else { continue };
        let gain_db = leveling_db(&track, level_songs) + e.gain_db;
        if track.true_peak_dbtp.is_finite() {
            let loudest_point = e.volume.iter().map(|p| p.gain).reduce(f64::max).unwrap_or(1.0);
            loudest_peak_db = loudest_peak_db.max(track.true_peak_dbtp + gain_db + 20.0 * loudest_point.log10());
        }
        plan.voices.push(PlanVoice {
            key: e.id,
            file: track.audio_path(&cache_path),
            start: at.start,
            end: at.end,
            source_start: e.r#in,
            gain: from_db(gain_db - track.cache_gain_db) as f32,
            fade_in: e.fade_in,
            fade_in_end: at.start + (e.intro - e.r#in),
            fade_out: e.fade_out,
            fade_out_start: at.start + (e.outro - e.r#in),
            volume: e.volume.iter().map(|p| VolumePoint { at: at.start + p.at - e.r#in, gain: p.gain }).collect(),
        });
    }

    let layout_of: HashMap<u64, usize> = layout.samples.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
    for s in &project.samples {
        let Some(track) = library.get(s.track) else { continue };
        let at = &layout.samples[layout_of[&s.id]];
        let peak_known = track.true_peak_dbtp.is_finite();
        let normalization = if peak_known && track.true_peak_dbtp + track.cache_gain_db >= MIN_CACHED_SAMPLE_PEAK_DBFS {
            SAMPLE_TARGET_DBTP - track.true_peak_dbtp
        } else {
            0.0
        };
        let gain_db = normalization + s.gain_db;
        if peak_known {
            loudest_peak_db = loudest_peak_db.max(track.true_peak_dbtp + gain_db);
        }
        plan.voices.push(PlanVoice {
            key: s.id,
            file: track.audio_path(&cache_path),
            start: at.start,
            end: at.end,
            source_start: s.trim_in,
            gain: from_db(gain_db - track.cache_gain_db) as f32,
            fade_in: Fade::rising(FadeShape::Linear),
            fade_in_end: at.start + s.fade_in_frames,
            fade_out: Fade::falling(FadeShape::Linear),
            fade_out_start: at.end - s.fade_out_frames,
            volume: Vec::new(),
        });
    }
    plan.voices.sort_by_key(|v| v.start);

    // A sound that would need more than the limiter's budget turns the whole mix down instead.
    // (Overlaps can sum higher; the limiter still holds the ceiling.)
    let excess = loudest_peak_db - CEILING_DBTP - limiter_budget_db;
    plan.master_gain_db = if excess.is_finite() && excess > 0.0 { -excess } else { 0.0 };
    plan.master_gain = from_db(plan.master_gain_db) as f32;
    Arc::new(plan)
}
