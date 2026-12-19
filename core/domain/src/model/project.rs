//! The project: playlist entries with track-local markers, and samples anchored to entries.

use super::beats::BeatSettings;
use super::fade::{Fade, FadeShape};

/// Frames at 96 kHz. All model times use it.
pub type Frames = i64;
pub type TrackId = u64;
pub type EntryId = u64;
pub type ClipId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum Marker {
    /// First frame played.
    In = 0,
    /// Live start: aligned with the previous track's live end.
    Intro = 1,
    /// Live end: the next track's live start plays here.
    Outro = 2,
    /// Last frame played (exclusive).
    Out = 3,
}

impl Marker {
    pub const ALL: [Marker; 4] = [Marker::In, Marker::Intro, Marker::Outro, Marker::Out];

    pub fn from_i32(value: i32) -> Option<Self> {
        Self::ALL.get(usize::try_from(value).ok()?).copied()
    }
}

/// The shortest stretch of a track that may be played.
pub const MIN_PLAY_FRAMES: Frames = 96_000;

/// A point of a track's volume line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumePoint {
    /// Track-local, like the markers, so the line stays with the music when the track moves.
    pub at: Frames,
    /// Linear amplitude, 0..=[`MAX_VOLUME`].
    pub gain: f64,
}

/// +6 dB, the top of the volume line.
pub const MAX_VOLUME: f64 = 2.0;

/// The volume line's gain at `at`: level before the first point and after the last. Between
/// points the square root of the gain is a straight line, which is how the timeline draws it, so
/// what looks straight is what plays.
pub fn volume_at(points: &[VolumePoint], at: Frames) -> f64 {
    let after = points.partition_point(|p| p.at <= at);
    match (after.checked_sub(1).map(|i| points[i]), points.get(after)) {
        (Some(a), Some(b)) => {
            let t = (at - a.at) as f64 / (b.at - a.at) as f64;
            let level = a.gain.sqrt() + (b.gain.sqrt() - a.gain.sqrt()) * t;
            level * level
        }
        (Some(a), None) => a.gain,
        (None, Some(b)) => b.gain,
        (None, None) => 1.0,
    }
}

/// One playlist row. Markers are track-local; where the entry sits in the mix is never stored,
/// it follows from the playlist order and the markers (see `layout`).
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: EntryId,
    pub track: TrackId,
    /// The track's full length.
    pub length: Frames,
    pub r#in: Frames,
    pub intro: Frames,
    pub outro: Frames,
    pub out: Frames,
    /// The user's track gain, on top of normalization.
    pub gain_db: f64,
    /// Over In..intro.
    pub fade_in: Fade,
    /// Over outro..Out.
    pub fade_out: Fade,
    /// In time order; empty is level.
    pub volume: Vec<VolumePoint>,
    pub beats: BeatSettings,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            id: 0,
            track: 0,
            length: 0,
            r#in: 0,
            intro: 0,
            outro: 0,
            out: 0,
            gain_db: 0.0,
            fade_in: Fade::rising(FadeShape::EqualPower),
            fade_out: Fade::falling(FadeShape::EqualPower),
            volume: Vec::new(),
            beats: BeatSettings::default(),
        }
    }
}

impl Entry {
    pub fn marker(&self, m: Marker) -> Frames {
        match m {
            Marker::In => self.r#in,
            Marker::Intro => self.intro,
            Marker::Outro => self.outro,
            Marker::Out => self.out,
        }
    }

    pub fn set_marker(&mut self, m: Marker, value: Frames) {
        match m {
            Marker::In => self.r#in = value,
            Marker::Intro => self.intro = value,
            Marker::Outro => self.outro = value,
            Marker::Out => self.out = value,
        }
    }
}

/// A sample on the sample lane. It belongs to a playlist entry and is stored as an offset from
/// that entry's mix start, so it moves with the entry.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SampleClip {
    pub id: ClipId,
    pub track: TrackId,
    pub length: Frames,
    pub anchor: EntryId,
    pub offset: Frames,
    /// First frame of the sample played.
    pub trim_in: Frames,
    /// Last frame played (exclusive).
    pub trim_out: Frames,
    pub gain_db: f64,
    pub fade_in_frames: Frames,
    pub fade_out_frames: Frames,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub playlist: Vec<Entry>,
    pub samples: Vec<SampleClip>,
    /// Entry and clip ids share one counter.
    pub next_id: u64,
}

impl Default for Project {
    fn default() -> Self {
        Self { playlist: Vec::new(), samples: Vec::new(), next_id: 1 }
    }
}

impl Project {
    pub fn uses(&self, track: TrackId) -> bool {
        self.playlist.iter().any(|e| e.track == track) || self.samples.iter().any(|s| s.track == track)
    }

    pub fn index_of(&self, id: EntryId) -> Option<usize> {
        self.playlist.iter().position(|e| e.id == id)
    }
}
