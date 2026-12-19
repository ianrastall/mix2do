//! The project plus its edit history.

use std::collections::{HashMap, HashSet};

use super::beats::BeatSettings;
use super::constraints::{self, FrameRange};
use super::fade::Fade;
use super::layout::{Layout, compute_layout};
use super::project::{
    ClipId, Entry, EntryId, Frames, MIN_PLAY_FRAMES, Marker, Project, SampleClip, TrackId, VolumePoint,
};
use crate::error::{CoreError, Result};

/// A track about to join the playlist, with its default markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NewEntry {
    pub track: TrackId,
    pub length: Frames,
    pub r#in: Frames,
    pub intro: Frames,
    pub outro: Frames,
    pub out: Frames,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NewSample {
    pub track: TrackId,
    pub length: Frames,
}

/// The project plus its edit history. Every edit keeps every rule in `constraints`; outside a
/// gesture each edit is one undo step, and a gesture (a drag) is one step however many edits it
/// makes. Invalid arguments are errors and leave the project unchanged.
#[derive(Debug, Clone)]
pub struct Document {
    project: Project,
    undo: Vec<Project>,
    redo: Vec<Project>,
    gesture_start: Option<Project>,
    version: u64,
}

impl Default for Document {
    fn default() -> Self {
        Self { project: Project::default(), undo: Vec::new(), redo: Vec::new(), gesture_start: None, version: 1 }
    }
}

impl Document {
    pub const MAX_UNDO: usize = 500;

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn layout(&self) -> Layout {
        compute_layout(&self.project)
    }

    /// Changes on every edit, undo and redo; the UI uses it to know its picture is current.
    pub fn version(&self) -> u64 {
        self.version
    }

    fn edit(&mut self, change: impl FnOnce(&mut Project) -> Result<()>) -> Result<()> {
        let before = self.project.clone();
        if let Err(e) = change(&mut self.project) {
            self.project = before;
            return Err(e);
        }
        if self.project == before {
            return Ok(());
        }
        if self.gesture_start.is_none() {
            self.push_undo(before);
            self.redo.clear();
        }
        self.version += 1;
        Ok(())
    }

    fn push_undo(&mut self, project: Project) {
        self.undo.push(project);
        if self.undo.len() > Self::MAX_UNDO {
            self.undo.remove(0);
        }
    }

    fn index(&self, id: EntryId) -> Result<usize> {
        self.project.index_of(id).ok_or_else(|| CoreError::invalid(format!("no playlist entry with id {id}")))
    }

    /// Inserts before `playlist[at]` (`at == len` appends). Returns the first new entry's id; the
    /// rest follow in order.
    pub fn insert(&mut self, at: usize, entries: &[NewEntry]) -> Result<EntryId> {
        if at > self.project.playlist.len() {
            return Err(CoreError::invalid("insert position is past the end of the playlist"));
        }
        for n in entries {
            let ordered = 0 <= n.r#in
                && n.r#in <= n.intro
                && n.intro <= n.outro
                && n.outro <= n.out
                && n.out <= n.length
                && n.out - n.r#in >= MIN_PLAY_FRAMES;
            if !ordered {
                return Err(CoreError::invalid("a track's markers are out of order, or it is shorter than a second"));
            }
        }
        let first = self.project.next_id;
        self.edit(|p| {
            let fresh: Vec<Entry> = entries
                .iter()
                .map(|n| {
                    let id = p.next_id;
                    p.next_id += 1;
                    Entry {
                        id,
                        track: n.track,
                        length: n.length,
                        r#in: n.r#in,
                        intro: n.intro,
                        outro: n.outro,
                        out: n.out,
                        ..Entry::default()
                    }
                })
                .collect();
            p.playlist.splice(at..at, fresh);
            constraints::repair_joints(p);
            Ok(())
        })?;
        Ok(first)
    }

    /// Samples on a removed entry move to the previous remaining entry, keeping their mix time
    /// where they can; with no entries left they are removed too.
    pub fn remove(&mut self, ids: &[EntryId]) -> Result<()> {
        for id in ids {
            self.index(*id)?;
        }
        let gone: HashSet<EntryId> = ids.iter().copied().collect();
        self.edit(|p| {
            let before = compute_layout(p);
            let start_of: HashMap<EntryId, Frames> = before.entries.iter().map(|e| (e.id, e.start)).collect();

            // Re-home samples whose entry is going: to the previous remaining entry, else the next.
            let playlist = p.playlist.clone();
            let index_of = |id: EntryId| playlist.iter().position(|e| e.id == id);
            for s in &mut p.samples {
                if !gone.contains(&s.anchor) {
                    continue;
                }
                let at = start_of[&s.anchor] + s.offset;
                let from = index_of(s.anchor).expect("anchors are sound");
                let home = (0..from)
                    .rev()
                    .find(|&i| !gone.contains(&playlist[i].id))
                    .or_else(|| (from + 1..playlist.len()).find(|&i| !gone.contains(&playlist[i].id)));
                match home {
                    Some(h) => {
                        s.anchor = playlist[h].id;
                        s.offset = (at - start_of[&s.anchor]).max(0);
                    }
                    None => s.anchor = 0, // removed below
                }
            }
            p.samples.retain(|s| s.anchor != 0);
            p.playlist.retain(|e| !gone.contains(&e.id));
            constraints::repair_joints(p);
            Ok(())
        })
    }

    /// `order` is the whole playlist in its new order. Samples travel with their entries.
    ///
    /// An intro is set against the song before and an outro against the song after, so where that
    /// neighbour changes the marker goes back to its place in `defaults`, kept between the
    /// entry's In and Out. A marker whose neighbour stays, or that has no default, is not touched.
    pub fn reorder(&mut self, order: &[EntryId], defaults: &HashMap<EntryId, NewEntry>) -> Result<()> {
        let bad = || CoreError::invalid("reorder must list every playlist entry once");
        if order.len() != self.project.playlist.len() {
            return Err(bad());
        }
        let position: HashMap<EntryId, usize> =
            self.project.playlist.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
        let mut seen = HashSet::new();
        for id in order {
            if !position.contains_key(id) || !seen.insert(*id) {
                return Err(bad());
            }
        }
        self.edit(|p| {
            let old: Vec<EntryId> = p.playlist.iter().map(|e| e.id).collect();
            p.playlist = order.iter().map(|id| p.playlist[position[id]].clone()).collect();
            for (i, e) in p.playlist.iter_mut().enumerate() {
                let Some(d) = defaults.get(&e.id) else { continue };
                let was = position[&e.id];
                let new_before = i.checked_sub(1).map(|k| order[k]) != was.checked_sub(1).map(|k| old[k]);
                let new_after = order.get(i + 1) != old.get(was + 1);
                if new_before {
                    let last = if new_after { e.out } else { e.outro };
                    e.intro = d.intro.clamp(e.r#in, last);
                }
                if new_after {
                    e.outro = d.outro.clamp(e.intro, e.out);
                }
            }
            constraints::repair_joints(p);
            Ok(())
        })
    }

    pub fn marker_range(&self, id: EntryId, m: Marker) -> Result<FrameRange> {
        Ok(constraints::marker_range(&self.project, self.index(id)?, m))
    }

    /// Clamps to [`Self::marker_range`] and returns the value applied.
    pub fn set_marker(&mut self, id: EntryId, m: Marker, value: Frames) -> Result<Frames> {
        let range = self.marker_range(id, m)?;
        let applied = value.clamp(range.lo, range.hi);
        let i = self.index(id)?;
        self.edit(|p| {
            p.playlist[i].set_marker(m, applied);
            Ok(())
        })?;
        Ok(applied)
    }

    pub fn set_gain(&mut self, id: EntryId, gain_db: f64) -> Result<()> {
        if !(-60.0..=24.0).contains(&gain_db) {
            return Err(CoreError::invalid("track gain must be between -60 and +24 dB"));
        }
        let i = self.index(id)?;
        self.edit(|p| {
            p.playlist[i].gain_db = gain_db;
            Ok(())
        })
    }

    pub fn set_fade(&mut self, id: EntryId, fade_in: bool, fade: Fade) -> Result<()> {
        if !fade.valid() {
            return Err(CoreError::invalid("fade points must be in order and within 0..1"));
        }
        let i = self.index(id)?;
        self.edit(|p| {
            if fade_in {
                p.playlist[i].fade_in = fade;
            } else {
                p.playlist[i].fade_out = fade;
            }
            Ok(())
        })
    }

    /// Replaces an entry's volume line; no points is level.
    pub fn set_volume(&mut self, id: EntryId, points: Vec<VolumePoint>) -> Result<()> {
        let i = self.index(id)?;
        if !constraints::valid_volume(&points, self.project.playlist[i].length) {
            return Err(CoreError::invalid("volume points must be in time order, inside the track and at most +6 dB"));
        }
        self.edit(|p| {
            p.playlist[i].volume = points;
            Ok(())
        })
    }

    pub fn set_beats(&mut self, id: EntryId, beats: BeatSettings) -> Result<()> {
        let i = self.index(id)?;
        if !beats.valid(self.project.playlist[i].length) {
            return Err(CoreError::invalid("a tempo must be 20 to 400 beats a minute, and a bar 1 to 16 beats"));
        }
        self.edit(|p| {
            p.playlist[i].beats = beats;
            Ok(())
        })
    }

    /// The entry sounding at mix time t, preferring the later-starting one where two overlap.
    fn anchor_at(layout: &Layout, t: Frames) -> Result<(EntryId, Frames)> {
        let last = layout
            .entries
            .last()
            .ok_or_else(|| CoreError::invalid("samples need a track in the playlist to belong to"))?;
        let t = t.clamp(0, last.end);
        let home = layout.entries.iter().rev().find(|e| e.start <= t).unwrap_or(&layout.entries[0]);
        Ok((home.id, t - home.start))
    }

    /// Samples belong to the entry sounding at `mix_time` (the later-starting one in an overlap).
    pub fn add_sample(&mut self, sample: NewSample, mix_time: Frames) -> Result<ClipId> {
        if sample.length <= 0 {
            return Err(CoreError::invalid("a sample must have some length"));
        }
        let (anchor, offset) = Self::anchor_at(&self.layout(), mix_time)?;
        let id = self.project.next_id;
        self.edit(|p| {
            let clip = SampleClip {
                id: p.next_id,
                track: sample.track,
                length: sample.length,
                anchor,
                offset,
                trim_out: sample.length,
                ..SampleClip::default()
            };
            p.next_id += 1;
            p.samples.push(clip);
            Ok(())
        })?;
        Ok(id)
    }

    pub fn move_sample(&mut self, id: ClipId, mix_time: Frames) -> Result<()> {
        let at = self
            .project
            .samples
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| CoreError::invalid(format!("no sample with id {id}")))?;
        let (anchor, offset) = Self::anchor_at(&self.layout(), mix_time)?;
        self.edit(|p| {
            p.samples[at].anchor = anchor;
            p.samples[at].offset = offset;
            Ok(())
        })
    }

    /// Plays only `[trim_in, trim_out)` of a sample. What is heard stays where it is in the mix;
    /// fades are shortened to fit.
    pub fn trim_sample(&mut self, id: ClipId, trim_in: Frames, trim_out: Frames) -> Result<()> {
        const SHORTEST: Frames = 960; // 10 ms
        self.edit(|p| {
            let clip = p
                .samples
                .iter_mut()
                .find(|s| s.id == id)
                .ok_or_else(|| CoreError::invalid(format!("no sample with id {id}")))?;
            let shortest = SHORTEST.min(clip.length);
            // The anchor's start is as far left as the clip can begin.
            let first = (clip.trim_in - clip.offset).max(0);
            let trim_out = trim_out.clamp(shortest, clip.length);
            let trim_in = trim_in.clamp(first.min(trim_out - shortest), trim_out - shortest);
            clip.offset = (clip.offset + trim_in - clip.trim_in).max(0);
            clip.trim_in = trim_in;
            clip.trim_out = trim_out;
            let duration = trim_out - trim_in;
            clip.fade_in_frames = clip.fade_in_frames.min(duration);
            clip.fade_out_frames = clip.fade_out_frames.min(duration - clip.fade_in_frames);
            Ok(())
        })
    }

    pub fn remove_sample(&mut self, id: ClipId) -> Result<()> {
        if !self.project.samples.iter().any(|s| s.id == id) {
            return Err(CoreError::invalid(format!("no sample with id {id}")));
        }
        self.edit(|p| {
            p.samples.retain(|s| s.id != id);
            Ok(())
        })
    }

    pub fn set_sample_settings(
        &mut self,
        id: ClipId,
        gain_db: f64,
        fade_in_frames: Frames,
        fade_out_frames: Frames,
    ) -> Result<()> {
        if !(-24.0..=12.0).contains(&gain_db) {
            return Err(CoreError::invalid("sample gain must be between -24 and +12 dB"));
        }
        self.edit(|p| {
            let clip = p
                .samples
                .iter_mut()
                .find(|s| s.id == id)
                .ok_or_else(|| CoreError::invalid(format!("no sample with id {id}")))?;
            let duration = clip.trim_out - clip.trim_in;
            if fade_in_frames < 0
                || fade_out_frames < 0
                || fade_in_frames > duration
                || fade_out_frames > duration - fade_in_frames
            {
                return Err(CoreError::invalid("sample fades must fit within the clip"));
            }
            clip.gain_db = gain_db;
            clip.fade_in_frames = fade_in_frames;
            clip.fade_out_frames = fade_out_frames;
            Ok(())
        })
    }

    pub fn begin_gesture(&mut self) -> Result<()> {
        if self.gesture_start.is_some() {
            return Err(CoreError::state("a gesture is already in progress"));
        }
        self.gesture_start = Some(self.project.clone());
        Ok(())
    }

    pub fn end_gesture(&mut self, commit: bool) -> Result<()> {
        let start = self.gesture_start.take().ok_or_else(|| CoreError::state("no gesture in progress"))?;
        if !commit {
            if self.project != start {
                self.project = start;
                self.version += 1;
            }
            return Ok(());
        }
        if self.project != start {
            self.push_undo(start);
            self.redo.clear();
        }
        Ok(())
    }

    pub fn in_gesture(&self) -> bool {
        self.gesture_start.is_some()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> Result<bool> {
        if self.gesture_start.is_some() {
            return Err(CoreError::state("cannot undo during a gesture"));
        }
        let Some(previous) = self.undo.pop() else { return Ok(false) };
        self.redo.push(std::mem::replace(&mut self.project, previous));
        self.version += 1;
        Ok(true)
    }

    pub fn redo(&mut self) -> Result<bool> {
        if self.gesture_start.is_some() {
            return Err(CoreError::state("cannot redo during a gesture"));
        }
        let Some(next) = self.redo.pop() else { return Ok(false) };
        self.undo.push(std::mem::replace(&mut self.project, next));
        self.version += 1;
        Ok(true)
    }

    /// Whether undo or redo could bring this track back.
    pub fn history_uses(&self, track: TrackId) -> bool {
        self.undo.iter().chain(&self.redo).any(|p| p.uses(track))
    }

    pub fn forget_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Replaces the project (after loading a file) and clears the history.
    pub fn reset(&mut self, project: Project) {
        self.project = project;
        self.undo.clear();
        self.redo.clear();
        self.gesture_start = None;
        self.version += 1;
    }
}
