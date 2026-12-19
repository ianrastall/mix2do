//! A track's markers when it joins the playlist ("no dead air", docs/decisions.md).

use super::document::NewEntry;
use super::project::{Frames, MIN_PLAY_FRAMES};
use crate::import::analyzer::LOUDNESS_HOP;
use crate::library::TrackRecord;

/// Quieter than this far below a track's own integrated loudness counts as dead air.
pub const DEFAULT_DEAD_AIR_LU: f64 = 20.0;

/// ```text
/// In / Out           first and last audible frame (-60 dBFS)
/// intro (live start) start of the first 400 ms window at or above integrated - dead_air_lu
/// outro (live end)   middle of the last such window
/// ```
///
/// Erring early on both keeps the joint free of dead air. Without a loudness series (a track
/// not yet re-analysed) or a measurable loudness, the anchors sit on In and Out: the tracks
/// butt up.
pub fn default_entry(track: &TrackRecord, momentary: &[f32], dead_air_lu: f64) -> NewEntry {
    const WINDOW: Frames = 4 * LOUDNESS_HOP; // the 400 ms momentary window

    let mut e = NewEntry { track: track.id, length: track.frames, ..NewEntry::default() };
    e.r#in = track.audible_begin.clamp(0, track.frames.max(0));
    e.out = track.audible_end.clamp(e.r#in, track.frames.max(e.r#in));
    // A short audible span (a click before a long silence, say) falls back to the whole track.
    if e.out - e.r#in < MIN_PLAY_FRAMES {
        e.r#in = 0;
        e.out = track.frames;
    }
    e.intro = e.r#in;
    e.outro = e.out;

    if !track.integrated_lufs.is_finite() || momentary.is_empty() {
        return e;
    }
    let threshold = (track.integrated_lufs - dead_air_lu) as f32;
    let first = momentary.iter().position(|&m| m >= threshold);
    let last = momentary.iter().rposition(|&m| m >= threshold);
    let (Some(first), Some(last)) = (first, last) else { return e };
    let window_end = |k: usize| (k as Frames + 1) * LOUDNESS_HOP;
    let live_start = (window_end(first) - WINDOW).clamp(e.r#in, e.out);
    let live_end = (window_end(last) - WINDOW / 2).clamp(live_start, e.out);
    e.intro = live_start;
    e.outro = live_end;
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Frames = 96_000;

    #[test]
    fn default_anchors_come_from_the_loudness_series() {
        let t = TrackRecord {
            id: 7,
            frames: 60 * S,
            audible_begin: S / 10,
            audible_end: 58 * S,
            integrated_lufs: -14.0,
            ..TrackRecord::default()
        };
        // Dead (-60) for 1 s, live (-14) until 50 s, a fade below -34 from 50 s.
        let mut m = vec![-60.0f32; 600];
        for v in &mut m[10..500] {
            *v = -14.0;
        }
        let e = default_entry(&t, &m, DEFAULT_DEAD_AIR_LU);
        assert_eq!(e.r#in, S / 10);
        assert_eq!(e.out, 58 * S);
        assert_eq!(e.intro, 11 * LOUDNESS_HOP - 4 * LOUDNESS_HOP);
        assert_eq!(e.outro, 500 * LOUDNESS_HOP - 2 * LOUDNESS_HOP);

        let plain = default_entry(&t, &[], DEFAULT_DEAD_AIR_LU);
        assert_eq!(plain.intro, plain.r#in);
        assert_eq!(plain.outro, plain.out);
    }
}
