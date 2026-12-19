//! The rules every project obeys after every edit.
//!
//! ```text
//! Inside each entry:   0 <= In <= intro <= outro <= Out <= length,  Out - In >= MIN_PLAY_FRAMES
//! At each joint between entries i and i+1:
//!   starts in order:   start[i+1] >= start[i]
//!   ends in order:     end[i+1]   >= end[i]
//! And around each entry i with neighbours on both sides:
//!   at most two sound: start[i+1] >= end[i-1]
//! ```
//!
//! Gaps are impossible by construction: `start[i+1] <= start[i] + (outro[i] - In[i]) <= end[i]`.
//! Every rule is linear in every marker, which is what lets [`marker_range`] clamp drags exactly.

use std::collections::HashSet;

use super::project::{Entry, Frames, MAX_VOLUME, MIN_PLAY_FRAMES, Marker, Project, VolumePoint};

/// In to live start.
fn head(e: &Entry) -> Frames {
    e.intro - e.r#in
}

/// Live end to Out.
fn tail(e: &Entry) -> Frames {
    e.out - e.outro
}

/// In to live end.
fn to_outro(e: &Entry) -> Frames {
    e.outro - e.r#in
}

/// Live start to live end.
fn live(e: &Entry) -> Frames {
    e.outro - e.intro
}

/// Each rule as a slack that must be >= 0, appended to `out` in a fixed order.
fn entry_rules(e: &Entry, out: &mut Vec<Frames>) {
    out.push(e.r#in);
    out.push(e.intro - e.r#in);
    out.push(e.outro - e.intro);
    out.push(e.out - e.outro);
    out.push(e.length - e.out);
    out.push(e.out - e.r#in - MIN_PLAY_FRAMES);
}

/// Starts and ends in order at the joint between entries i and i+1.
fn joint_rules(p: &[Entry], i: usize, out: &mut Vec<Frames>) {
    out.push(to_outro(&p[i]) - head(&p[i + 1])); // start[i+1] - start[i]
    out.push((p[i + 1].out - p[i + 1].intro) - tail(&p[i])); // end[i+1] - end[i]
}

/// At most two sounding around entry m: start[m+1] - end[m-1].
fn triple_rule(p: &[Entry], m: usize) -> Frames {
    live(&p[m]) - head(&p[m + 1]) - tail(&p[m - 1])
}

/// Every rule that can involve entry `center`, in a fixed order.
fn rules_near(p: &[Entry], center: usize) -> Vec<Frames> {
    let mut out = Vec::with_capacity(16);
    let n = p.len();
    entry_rules(&p[center], &mut out);
    if center >= 1 {
        joint_rules(p, center - 1, &mut out);
    }
    if center + 1 < n {
        joint_rules(p, center, &mut out);
    }
    let first = center.saturating_sub(1);
    let mut m = first;
    while m <= center + 1 && m + 1 < n {
        if m >= 1 {
            out.push(triple_rule(p, m));
        }
        m += 1;
    }
    out
}

/// Points in time order inside the track, with gains the volume line can show.
pub fn valid_volume(points: &[VolumePoint], length: Frames) -> bool {
    points.iter().all(|p| (0..=length).contains(&p.at) && (0.0..=MAX_VOLUME).contains(&p.gain))
        && points.windows(2).all(|w| w[0].at < w[1].at)
}

/// Empty when the project obeys every rule (and its ids and sample anchors are sound), else a
/// description of the first broken one.
pub fn check(p: &Project) -> String {
    let e = &p.playlist;
    let mut ids = HashSet::new();
    const NAMES: [&str; 6] =
        ["In >= 0", "intro >= In", "outro >= intro", "Out >= outro", "length >= Out", "Out - In >= minimum"];
    for (i, entry) in e.iter().enumerate() {
        if entry.id == 0 || entry.id >= p.next_id || !ids.insert(entry.id) {
            return format!("entry {i} has a bad or repeated id");
        }
        let mut slack = Vec::new();
        entry_rules(entry, &mut slack);
        for (k, s) in slack.iter().enumerate() {
            if *s < 0 {
                return format!("entry {i}: {}", NAMES[k]);
            }
        }
        if !entry.fade_in.valid() || !entry.fade_out.valid() {
            return format!("entry {i}: invalid fade");
        }
        if !valid_volume(&entry.volume, entry.length) {
            return format!("entry {i}: invalid volume line");
        }
    }
    for i in 0..e.len().saturating_sub(1) {
        let mut slack = Vec::new();
        joint_rules(e, i, &mut slack);
        if slack[0] < 0 {
            return format!("entry {} starts before entry {i}", i + 1);
        }
        if slack[1] < 0 {
            return format!("entry {} ends before entry {i}", i + 1);
        }
    }
    for m in 1..e.len().saturating_sub(1) {
        if triple_rule(e, m) < 0 {
            return format!("entries {}, {m} and {} sound at once", m - 1, m + 1);
        }
    }
    for s in &p.samples {
        if s.id == 0 || s.id >= p.next_id || !ids.insert(s.id) {
            return "sample has a bad or repeated id".into();
        }
        if p.index_of(s.anchor).is_none() {
            return format!("sample {} is anchored to a missing entry", s.id);
        }
        if s.trim_in < 0 || s.trim_in >= s.trim_out || s.trim_out > s.length || s.offset < 0 {
            return format!("sample {} has bad trims or offset", s.id);
        }
    }
    String::new()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRange {
    pub lo: Frames,
    pub hi: Frames,
}

fn floor_div(a: Frames, b: Frames) -> Frames {
    let q = a / b;
    if a % b != 0 && ((a < 0) != (b < 0)) { q - 1 } else { q }
}

/// The values marker `m` of `playlist[index]` may take with everything else unchanged. Always
/// contains the current value.
pub fn marker_range(p: &Project, index: usize, m: Marker) -> FrameRange {
    let mut e = p.playlist.clone();
    let v0 = e[index].marker(m);
    let s0 = rules_near(&e, index);
    e[index].set_marker(m, v0 + 1);
    let s1 = rules_near(&e, index);

    let mut lo = Frames::MIN;
    let mut hi = Frames::MAX;
    for (a, b) in s0.iter().zip(&s1) {
        let c = b - a; // the rule's coefficient on this marker
        if c > 0 {
            lo = lo.max(v0 - floor_div(*a, c));
        } else if c < 0 {
            hi = hi.min(v0 + floor_div(*a, -c));
        }
    }
    FrameRange { lo: lo.min(v0), hi: hi.max(v0) }
}

/// After inserting, removing or reordering, shortens overlaps (moving the next entry's intro
/// towards its In, then the previous entry's outro towards its Out) until every joint rule
/// holds. Markers inside each entry must already be valid.
pub fn repair_joints(p: &mut Project) {
    let e = &mut p.playlist;
    let n = e.len();
    // Each fix only loosens the other rules, so a couple of passes settle it.
    for _ in 0..4 {
        let mut changed = false;
        for i in 0..n.saturating_sub(1) {
            let d = to_outro(&e[i]) - head(&e[i + 1]);
            if d < 0 {
                e[i + 1].intro = e[i + 1].r#in + to_outro(&e[i]);
                changed = true;
            }
            let d = (e[i + 1].out - e[i + 1].intro) - tail(&e[i]);
            if d < 0 {
                e[i].outro = e[i].out - (e[i + 1].out - e[i + 1].intro);
                changed = true;
            }
        }
        for m in 1..n.saturating_sub(1) {
            let mut d = triple_rule(e, m);
            if d < 0 {
                let from_next = head(&e[m + 1]).min(-d);
                e[m + 1].intro -= from_next;
                d += from_next;
                if d < 0 {
                    let take = tail(&e[m - 1]).min(-d);
                    e[m - 1].outro += take;
                }
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}
