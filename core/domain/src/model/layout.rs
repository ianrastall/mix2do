//! The layout rule: where every entry and sample sits in the mix.

use std::collections::HashMap;

use super::project::{ClipId, EntryId, Frames, Project, TrackId};

#[derive(Debug, Clone, PartialEq)]
pub struct EntryLayout {
    pub id: EntryId,
    pub track: TrackId,
    /// 0 or 1, alternating, so overlaps are visible.
    pub strip: i32,
    /// Mix time of the entry's In.
    pub start: Frames,
    /// Mix time of its Out.
    pub end: Frames,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SampleLayout {
    pub id: ClipId,
    pub track: TrackId,
    pub anchor: EntryId,
    pub start: Frames,
    pub end: Frames,
    /// Overlapping samples stack in sub-rows of the lane.
    pub row: i32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    /// Playlist order.
    pub entries: Vec<EntryLayout>,
    pub samples: Vec<SampleLayout>,
    /// End of the last entry or sample, whichever is later.
    pub length: Frames,
}

/// The first entry's In plays at mix time 0; each next entry is placed so its live start
/// (intro) plays at the previous entry's live end (outro):
///
/// ```text
/// start[0]   = 0
/// start[i+1] = start[i] + (outro[i] - in[i]) - (intro[i+1] - in[i+1])
/// ```
///
/// Samples sit at their anchor's start plus their offset, never before 0.
pub fn compute_layout(p: &Project) -> Layout {
    let mut layout = Layout { entries: Vec::with_capacity(p.playlist.len()), ..Layout::default() };
    let mut start_of: HashMap<EntryId, Frames> = HashMap::new();

    let mut start: Frames = 0;
    for (i, e) in p.playlist.iter().enumerate() {
        if i > 0 {
            let prev = &p.playlist[i - 1];
            start += (prev.outro - prev.r#in) - (e.intro - e.r#in);
        }
        let end = start + (e.out - e.r#in);
        layout.entries.push(EntryLayout { id: e.id, track: e.track, strip: (i % 2) as i32, start, end });
        start_of.insert(e.id, start);
        layout.length = layout.length.max(end);
    }

    for s in &p.samples {
        let anchor_start = start_of.get(&s.anchor).copied().unwrap_or(0);
        let clip_start = (anchor_start + s.offset).max(0);
        layout.samples.push(SampleLayout {
            id: s.id,
            track: s.track,
            anchor: s.anchor,
            start: clip_start,
            end: clip_start + (s.trim_out - s.trim_in),
            row: 0,
        });
    }

    // Greedy sub-rows: each sample takes the lowest row that is free at its start.
    let mut order: Vec<usize> = (0..layout.samples.len()).collect();
    order.sort_by_key(|&i| layout.samples[i].start); // stable
    let mut row_end: Vec<Frames> = Vec::new();
    for i in order {
        let s = &mut layout.samples[i];
        let mut row = 0;
        while row < row_end.len() && row_end[row] > s.start {
            row += 1;
        }
        if row == row_end.len() {
            row_end.push(0);
        }
        row_end[row] = s.end;
        s.row = row as i32;
        layout.length = layout.length.max(s.end);
    }
    layout
}
