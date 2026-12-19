//! What the core reports while it works: import progress and results, background analysis and
//! playback stopping by itself.

use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum EventKind {
    ImportStarted = 1,
    /// `progress` is 0..1.
    ImportProgress = 2,
    /// `track_id` is the new track.
    ImportFinished = 3,
    /// `message` says why.
    ImportFailed = 4,
    /// `track_id` is the existing track, or 0 if it is still being imported.
    ImportDuplicate = 5,
    LibraryChanged = 6,
    ImportCancelled = 7,
    /// `track_id` was re-analysed; its peaks and loudness series changed.
    AnalysisUpdated = 8,
    AnalysisFailed = 9,
    /// `progress` is the mix position in frames; `message` is "end" or "device".
    PlaybackStopped = 10,
    /// `track_id`'s waveform can be drawn now.
    PeaksReady = 11,
    /// The working mix could not be saved; `message` says why.
    SaveFailed = 12,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub kind: EventKind,
    pub job_id: u64,
    pub track_id: u64,
    pub progress: f64,
    pub path: String,
    pub message: String,
}

impl Event {
    pub fn new(kind: EventKind) -> Self {
        Self { kind, job_id: 0, track_id: 0, progress: 0.0, path: String::new(), message: String::new() }
    }

    /// True for the one event that ends each import job.
    pub fn ends_job(&self) -> bool {
        matches!(
            self.kind,
            EventKind::ImportFinished
                | EventKind::ImportFailed
                | EventKind::ImportDuplicate
                | EventKind::ImportCancelled
        )
    }
}

/// Receives events on core threads. It must return quickly and must not call back into the core.
pub type EventSink = Arc<dyn Fn(Event) + Send + Sync>;
