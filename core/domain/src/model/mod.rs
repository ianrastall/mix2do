//! The project model: playlist, markers, fades, the layout rule, its constraints and history.

pub mod beats;
pub mod constraints;
pub mod defaults;
pub mod document;
pub mod fade;
pub mod layout;
pub mod project;
pub mod project_file;

#[cfg(test)]
mod tests;

pub use beats::{BeatSettings, Beats};
pub use constraints::FrameRange;
pub use document::{Document, NewEntry, NewSample};
pub use fade::{Fade, FadePoint, FadeShape};
pub use layout::{EntryLayout, Layout, SampleLayout, compute_layout};
pub use project::{
    ClipId, Entry, EntryId, Frames, MAX_VOLUME, MIN_PLAY_FRAMES, Marker, Project, SampleClip, TrackId, VolumePoint,
    volume_at,
};
