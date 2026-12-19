//! Imports files on a small pool of worker threads. Every job ends with exactly one of
//! finished, failed, duplicate or cancelled. Events are delivered on worker threads.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use super::hash::hash_file;
use super::importer::{CURRENT_ANALYSIS_VERSION, ImportTools, import_file, reanalyze_cache};
use crate::error::{CoreError, Result};
use crate::events::{Event, EventKind, EventSink};
use crate::library::{Library, TrackKind, TrackRecord};
use crate::lock;

enum Work {
    Import {
        id: u64,
        source: PathBuf,
        kind: TrackKind,
        generation: u64,
    },
    /// Not cancelled by `cancel_all`.
    Reanalyze(Box<TrackRecord>),
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Work>,
    running: usize,
    /// Hashes being imported right now.
    in_flight: HashSet<String>,
    next_id: u64,
}

struct Shared {
    tools: ImportTools,
    cache_dir: PathBuf,
    library: Arc<Library>,
    sink: EventSink,
    queue: Mutex<Queue>,
    wake: Condvar,
    generation: AtomicU64,
    stop: AtomicBool,
}

pub struct ImportQueue {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

impl ImportQueue {
    pub fn new(tools: ImportTools, cache_dir: PathBuf, library: Arc<Library>, sink: EventSink, threads: usize) -> Self {
        let threads = if threads == 0 {
            (std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2) / 2).clamp(1, 4)
        } else {
            threads
        };
        let shared = Arc::new(Shared {
            tools,
            cache_dir,
            library,
            sink,
            queue: Mutex::new(Queue { next_id: 1, ..Queue::default() }),
            wake: Condvar::new(),
            generation: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        });
        let workers = (0..threads)
            .map(|i| {
                let shared = Arc::clone(&shared);
                std::thread::Builder::new()
                    .name(format!("mixcore import {i}"))
                    .spawn(move || worker(&shared))
                    .expect("import worker thread")
            })
            .collect();
        Self { shared, workers }
    }

    /// Queues the files and returns the first job id; the others follow consecutively.
    pub fn enqueue(&self, files: Vec<PathBuf>, kind: TrackKind) -> u64 {
        let generation = self.shared.generation.load(Ordering::SeqCst);
        let first = {
            let mut q = lock(&self.shared.queue);
            let first = q.next_id;
            for source in files {
                let id = q.next_id;
                q.next_id += 1;
                q.jobs.push_back(Work::Import { id, source, kind, generation });
            }
            first
        };
        self.shared.wake.notify_all();
        first
    }

    /// Re-analyses tracks from their cached FLACs, after any queued imports.
    pub fn enqueue_reanalysis(&self, tracks: Vec<TrackRecord>) {
        lock(&self.shared.queue).jobs.extend(tracks.into_iter().map(|t| Work::Reanalyze(Box::new(t))));
        self.shared.wake.notify_all();
    }

    /// Runs an operation while no worker can read or write the library or its cache.
    pub fn when_idle<T>(&self, operation: impl FnOnce() -> Result<T>) -> Result<T> {
        let queue = lock(&self.shared.queue);
        if queue.running != 0 || !queue.jobs.is_empty() {
            return Err(CoreError::state("Wait for imports and background analysis to finish, then try again."));
        }
        operation()
    }

    /// Cancels queued and running imports.
    pub fn cancel_all(&self) {
        let dropped: Vec<(u64, PathBuf)> = {
            let mut q = lock(&self.shared.queue);
            self.shared.generation.fetch_add(1, Ordering::SeqCst);
            let mut dropped = Vec::new();
            q.jobs.retain(|w| match w {
                Work::Import { id, source, .. } => {
                    dropped.push((*id, source.clone()));
                    false
                }
                Work::Reanalyze(_) => true,
            });
            dropped
        };
        for (id, source) in dropped {
            (self.shared.sink)(Event {
                job_id: id,
                path: source.to_string_lossy().into_owned(),
                message: "cancelled".into(),
                ..Event::new(EventKind::ImportCancelled)
            });
        }
    }

    /// Stops the workers: running jobs are cancelled, queued ones are left. Idempotent.
    pub fn shutdown(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        {
            // Taking the lock orders the flag before any worker's next wait.
            let _q = lock(&self.shared.queue);
        }
        self.shared.wake.notify_all();
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

impl Drop for ImportQueue {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker(shared: &Shared) {
    loop {
        let work = {
            let mut q = lock(&shared.queue);
            loop {
                if shared.stop.load(Ordering::SeqCst) {
                    return;
                }
                if let Some(w) = q.jobs.pop_front() {
                    q.running += 1;
                    break w;
                }
                q = shared.wake.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        match work {
            Work::Import { id, source, kind, generation } => run(shared, id, &source, kind, generation),
            Work::Reanalyze(track) => run_reanalysis(shared, &track),
        }
        lock(&shared.queue).running -= 1;
    }
}

fn run_reanalysis(shared: &Shared, track: &TrackRecord) {
    let cancelled = || shared.stop.load(Ordering::SeqCst);
    let outcome = reanalyze_cache(&shared.cache_dir, track, &cancelled)
        .and_then(|()| shared.library.set_analysis_version(track.id, CURRENT_ANALYSIS_VERSION));
    let event = |kind, message: String| Event {
        track_id: track.id,
        path: track.source_path.clone(),
        message,
        progress: if kind == EventKind::AnalysisUpdated { 1.0 } else { 0.0 },
        ..Event::new(kind)
    };
    match outcome {
        Ok(()) => (shared.sink)(event(EventKind::AnalysisUpdated, String::new())),
        Err(CoreError::Cancelled) => {} // shutting down; it runs again next time
        Err(e) => (shared.sink)(event(EventKind::AnalysisFailed, e.message().to_owned())),
    }
}

/// Releases a hash reserved in `in_flight` when the job ends, however it ends.
struct Reservation<'a> {
    shared: &'a Shared,
    hash: Option<String>,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if let Some(h) = self.hash.take() {
            lock(&self.shared.queue).in_flight.remove(&h);
        }
    }
}

fn run(shared: &Shared, id: u64, source: &std::path::Path, kind: TrackKind, generation: u64) {
    let path = source.to_string_lossy().into_owned();
    let emit = |kind: EventKind, track: u64, progress: f64, message: &str| {
        (shared.sink)(Event {
            kind,
            job_id: id,
            track_id: track,
            progress,
            path: path.clone(),
            message: message.to_owned(),
        })
    };
    let cancelled = || shared.stop.load(Ordering::SeqCst) || shared.generation.load(Ordering::SeqCst) != generation;
    let mut reservation = Reservation { shared, hash: None };

    emit(EventKind::ImportStarted, 0, 0.0, "");
    let outcome = (|| -> crate::error::Result<Option<u64>> {
        if cancelled() {
            return Err(CoreError::Cancelled);
        }
        if !source.is_file() {
            return Err(CoreError::internal("file not found"));
        }
        let hash = hash_file(source, &cancelled)?;
        if let Some(existing) = shared.library.find_by_hash(&hash) {
            // A file played in place that has moved is found again by importing it.
            if shared
                .library
                .get(existing)
                .is_some_and(|t| t.cache_file.is_empty() && !Path::new(&t.source_path).is_file())
            {
                shared.library.set_source_path(existing, &path)?;
                emit(EventKind::LibraryChanged, existing, 0.0, "");
            }
            emit(EventKind::ImportDuplicate, existing, 0.0, "already in the library");
            return Ok(None);
        }
        if !lock(&shared.queue).in_flight.insert(hash.clone()) {
            emit(EventKind::ImportDuplicate, 0, 0.0, "already being imported");
            return Ok(None);
        }
        reservation.hash = Some(hash.clone());

        let mut progress = |p: f64| emit(EventKind::ImportProgress, 0, p, "");
        let record = import_file(&shared.tools, &shared.cache_dir, source, &hash, kind, &cancelled, &mut progress)?;
        Ok(Some(shared.library.insert(record)?))
    })();
    match outcome {
        Ok(Some(track)) => {
            emit(EventKind::ImportFinished, track, 1.0, "");
            emit(EventKind::LibraryChanged, track, 0.0, "");
        }
        Ok(None) => {}
        Err(CoreError::Cancelled) => emit(EventKind::ImportCancelled, 0, 0.0, "cancelled"),
        Err(e) => emit(EventKind::ImportFailed, 0, 0.0, e.message()),
    }
    drop(reservation);
}
