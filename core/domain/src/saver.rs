//! Writes the working mix on its own thread, so an edit never waits for the disk. Only the newest
//! version matters: one that is replaced before its turn is not written.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::events::{Event, EventKind, EventSink};
use crate::files::write_replacing;
use crate::lock;

#[derive(Default)]
struct State {
    pending: Option<String>,
    writing: bool,
    quit: bool,
}

pub struct Saver {
    shared: Arc<(Mutex<State>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl Saver {
    pub fn new(path: PathBuf, sink: EventSink) -> Self {
        let shared: Arc<(Mutex<State>, Condvar)> = Arc::default();
        let worker_shared = Arc::clone(&shared);
        let worker = std::thread::Builder::new()
            .name("mixcore save".into())
            .spawn(move || run(&worker_shared, &path, &sink))
            .expect("save thread");
        Self { shared, worker: Some(worker) }
    }

    pub fn save(&self, text: String) {
        lock(&self.shared.0).pending = Some(text);
        self.shared.1.notify_all();
    }

    /// Returns once everything given to `save` is on the disk.
    pub fn flush(&self) {
        let mut s = lock(&self.shared.0);
        while s.pending.is_some() || s.writing {
            s = self.shared.1.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        lock(&self.shared.0).quit = true;
        self.shared.1.notify_all();
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

fn run(shared: &(Mutex<State>, Condvar), path: &Path, sink: &EventSink) {
    let mut s = lock(&shared.0);
    loop {
        if let Some(text) = s.pending.take() {
            s.writing = true;
            drop(s);
            if let Err(e) = write_replacing(path, text.as_bytes()) {
                sink(Event { message: e.message().to_owned(), ..Event::new(EventKind::SaveFailed) });
            }
            s = lock(&shared.0);
            s.writing = false;
            shared.1.notify_all();
        } else if s.quit {
            return;
        } else {
            s = shared.1.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }
}
