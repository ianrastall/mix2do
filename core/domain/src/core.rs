//! Everything behind one core handle: the library, the cache, the import workers, the current
//! project (saved to `<data>/current.mix2do` after every committed edit) and playback.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::engine::export::{ExportJob, ExportOptions, ExportStatus};
use crate::engine::playback::{Playback, StopReason, TransportState};
use crate::engine::render_plan::{DEFAULT_LIMITER_BUDGET_DB, build_plan, leveling_db};
use crate::error::{CoreError, Result};
use crate::events::{Event, EventKind, EventSink};
use crate::files::write_replacing;
use crate::import::importer::{CURRENT_ANALYSIS_VERSION, ImportTools};
use crate::import::peaks::PeakData;
use crate::import::queue::ImportQueue;
use crate::library::{Library, TrackKind, TrackRecord};
use crate::lock;
use crate::model::beats::lay_out;
use crate::model::defaults::{DEFAULT_DEAD_AIR_LU, default_entry};
use crate::model::project_file::{load_project, save_project};
use crate::model::{Beats, ClipId, Document, Entry, EntryId, Frames, NewEntry, NewSample, Project, TrackId};
use crate::saver::Saver;
use crate::tracklist::{cue_sheet, tracklist};

#[derive(Debug, Clone, Default)]
pub struct CoreConfig {
    /// library.db and current.mix2do live here; created if missing.
    pub data_dir: PathBuf,
    /// Cached FLACs and peak files; created if missing.
    pub cache_dir: PathBuf,
    /// Holds ffmpeg.exe and ffprobe.exe.
    pub ffmpeg_dir: PathBuf,
    /// 0 chooses automatically.
    pub import_threads: usize,
    /// Play into a silent stand-in device (tests without a sound card).
    pub null_audio: bool,
}

const PROJECT_FILE: &str = "current.mix2do";

struct DocState {
    doc: Document,
    saved_version: u64,
    plan_version: u64,
    dead_air_lu: f64,
    limiter_budget_db: f64,
    level_songs: bool,
}

/// Peaks are loaded once per track and kept; re-analysis drops the copy.
type PeakCache = Arc<Mutex<HashMap<u64, Arc<PeakData>>>>;

pub struct Core {
    config: CoreConfig,
    library: Arc<Library>,
    peaks: PeakCache,
    /// Tracks whose peaks a thread is reading.
    loading: Arc<Mutex<HashSet<u64>>>,
    sink: EventSink,
    saver: Saver,
    document: Mutex<DocState>,
    load_warnings: Vec<String>,
    playback: Playback,
    imports: ImportQueue,
    export: Mutex<Option<ExportJob>>,
}

impl Core {
    pub fn new(config: CoreConfig, sink: EventSink) -> Result<Self> {
        for dir in [&config.data_dir, &config.cache_dir] {
            std::fs::create_dir_all(dir)
                .map_err(|e| CoreError::internal(format!("cannot create {}: {e}", dir.display())))?;
        }
        let library = Arc::new(Library::open(&config.data_dir.join("library.db"))?);
        let peaks: PeakCache = Arc::default();

        // Re-analysis invalidates the cached peaks before anyone hears about it.
        let import_sink: EventSink = {
            let (peaks, sink) = (Arc::clone(&peaks), Arc::clone(&sink));
            Arc::new(move |e: Event| {
                if e.kind == EventKind::AnalysisUpdated {
                    lock(&peaks).remove(&e.track_id);
                }
                sink(e);
            })
        };
        let stopped_sink = Arc::clone(&sink);
        let playback = Playback::new(
            Box::new(move |reason, at| {
                stopped_sink(Event {
                    progress: at as f64,
                    message: if reason == StopReason::End { "end" } else { "device" }.into(),
                    ..Event::new(EventKind::PlaybackStopped)
                })
            }),
            config.null_audio,
        );
        let saver = Saver::new(config.data_dir.join(PROJECT_FILE), Arc::clone(&sink));
        let tools = ImportTools::in_folder(&config.ffmpeg_dir);
        let imports =
            ImportQueue::new(tools, config.cache_dir.clone(), Arc::clone(&library), import_sink, config.import_threads);

        let mut core = Self {
            config,
            library,
            peaks,
            loading: Arc::default(),
            sink,
            saver,
            document: Mutex::new(DocState {
                doc: Document::default(),
                saved_version: 0,
                plan_version: 0,
                dead_air_lu: DEFAULT_DEAD_AIR_LU,
                limiter_budget_db: DEFAULT_LIMITER_BUDGET_DB,
                level_songs: true,
            }),
            load_warnings: Vec::new(),
            playback,
            imports,
            export: Mutex::default(),
        };
        core.load_project();
        {
            let mut d = lock(&core.document);
            core.after_edit(&mut d)?;
        }

        // Tracks imported before the current analysis get re-analysed from the cache in the
        // background.
        let stale: Vec<TrackRecord> =
            core.library.list().into_iter().filter(|t| t.analysis_version < CURRENT_ANALYSIS_VERSION).collect();
        if !stale.is_empty() {
            core.imports.enqueue_reanalysis(stale);
        }
        Ok(core)
    }

    pub fn config(&self) -> &CoreConfig {
        &self.config
    }

    pub fn library(&self) -> &Library {
        &self.library
    }

    pub fn cache_path(&self, relative: &str) -> PathBuf {
        self.config.cache_dir.join(relative)
    }

    /// Problems met while loading the saved project (dropped tracks, a damaged file).
    pub fn load_warnings(&self) -> &[String] {
        &self.load_warnings
    }

    /// Queues files for import; returns the first job id (the rest follow in order).
    pub fn import(&self, files: Vec<PathBuf>, kind: TrackKind) -> Result<u64> {
        if files.is_empty() {
            return Err(CoreError::invalid("no files to import"));
        }
        Ok(self.imports.enqueue(files, kind))
    }

    pub fn cancel_imports(&self) {
        self.imports.cancel_all();
    }

    /// Empties the library and removes its cached copies. Named projects still resolve by hash
    /// when their source audio is imported again.
    pub fn clear_library(&self) -> Result<Vec<String>> {
        let export = lock(&self.export);
        if export.as_ref().is_some_and(|job| job.status().phase.active()) {
            return Err(CoreError::state("Wait for the mix export to finish, then try again."));
        }
        let mut d = lock(&self.document);
        if d.doc.in_gesture() || !d.doc.project().playlist.is_empty() {
            return Err(CoreError::state("Clear the current mix with Edit > Clear playlist first."));
        }
        self.imports.when_idle(|| {
            let tracks = self.library.list();
            if tracks.is_empty() {
                return Ok(Vec::new());
            }
            let cache = self.config.cache_dir.canonicalize()?;
            let project = Project::default();
            self.saver.flush();
            // If the working copy cannot be written, stop before deleting any library records.
            self.write_project(&self.project_path(), &project)?;
            self.library.clear()?;
            lock(&self.peaks).clear();
            self.playback.stop();
            d.doc.reset(project);
            d.saved_version = d.doc.version();
            self.update_playback_plan(&mut d);
            self.playback.seek(0);

            let mut warnings = Vec::new();
            for track in &tracks {
                for file in [&track.cache_file, &track.peaks_file].into_iter().filter(|f| !f.is_empty()) {
                    if let Err(e) = remove_cached_copy(&cache, file, &track.source_hash) {
                        warnings.push(format!("{file}: {e}"));
                    }
                }
            }
            Ok(warnings)
        })
    }

    /// Takes tracks out of the library and deletes what was stored for them. Their source files
    /// are not touched. Tracks in the current mix are refused.
    pub fn remove_tracks(&self, ids: &[TrackId]) -> Result<Vec<String>> {
        let export = lock(&self.export);
        if export.as_ref().is_some_and(|job| job.status().phase.active()) {
            return Err(CoreError::state("Wait for the mix export to finish, then try again."));
        }
        let mut d = lock(&self.document);
        if d.doc.in_gesture() {
            return Err(CoreError::state("finish editing before removing tracks"));
        }
        let tracks: Vec<TrackRecord> = ids.iter().filter_map(|id| self.library.get(*id)).collect();
        if let Some(used) = tracks.iter().find(|t| d.doc.project().uses(t.id)) {
            return Err(CoreError::state(format!("{} is in the mix. Remove it from the mix first.", used.title)));
        }
        if tracks.iter().any(|t| d.doc.history_uses(t.id)) {
            d.doc.forget_history();
        }
        let cache = self.config.cache_dir.canonicalize()?;
        let mut warnings = Vec::new();
        for track in &tracks {
            self.library.remove(track.id)?;
            lock(&self.peaks).remove(&track.id);
            for file in [&track.cache_file, &track.peaks_file].into_iter().filter(|f| !f.is_empty()) {
                if let Err(e) = remove_cached_copy(&cache, file, &track.source_hash) {
                    warnings.push(format!("{file}: {e}"));
                }
            }
        }
        Ok(warnings)
    }

    /// The file that is played for a track. It may be gone.
    pub fn audio_path(&self, track: &TrackRecord) -> PathBuf {
        track.audio_path(|f| self.cache_path(f))
    }

    /// A track's peaks if they are in memory. If not, a thread reads them and `PeaksReady`
    /// follows.
    pub fn peaks_if_ready(&self, track_id: u64) -> Option<Arc<PeakData>> {
        if let Some(p) = lock(&self.peaks).get(&track_id) {
            return Some(Arc::clone(p));
        }
        let record = self.library.get(track_id)?;
        if !lock(&self.loading).insert(track_id) {
            return None;
        }
        let path = self.cache_path(&record.peaks_file);
        let (peaks, loading, sink) = (Arc::clone(&self.peaks), Arc::clone(&self.loading), Arc::clone(&self.sink));
        std::thread::spawn(move || {
            // A track whose peaks cannot be read stays in `loading`, so it is not tried again.
            if let Ok(data) = PeakData::load(&path) {
                lock(&peaks).insert(track_id, Arc::new(data));
                lock(&loading).remove(&track_id);
                sink(Event { track_id, ..Event::new(EventKind::PeaksReady) });
            }
        });
        None
    }

    /// Adds library tracks to the playlist before `at` with their default markers.
    pub fn insert_tracks(&self, at: usize, tracks: &[TrackId]) -> Result<EntryId> {
        let entries = tracks.iter().map(|t| self.new_entry(*t)).collect::<Result<Vec<_>>>()?;
        self.edit(|d| d.insert(at.min(d.project().playlist.len()), &entries))
    }

    /// Puts the playlist in a new order. Intros and outros that meet a different song go back to
    /// their default places.
    pub fn reorder(&self, order: &[EntryId]) -> Result<()> {
        let entries: Vec<_> = self.read(|d| d.project().playlist.iter().map(|e| (e.id, e.track)).collect());
        // A track that is no longer in the library has no default and keeps its markers.
        let defaults = entries.into_iter().filter_map(|(id, t)| Some((id, self.new_entry(t).ok()?))).collect();
        self.edit(|d| d.reorder(order, &defaults))
    }

    /// Starts an empty mix. The library stays.
    pub fn new_project(&self) -> Result<()> {
        let mut d = lock(&self.document);
        if d.doc.in_gesture() {
            return Err(CoreError::state("finish editing before starting a new mix"));
        }
        self.playback.stop();
        d.doc.reset(Project::default());
        self.after_edit(&mut d)?;
        self.playback.seek(0);
        Ok(())
    }

    pub fn tracklist(&self, brackets: bool) -> String {
        self.read(|d| tracklist(d.project(), brackets, |id| self.library.get(id)))
    }

    /// Exports the current mix to `path` (FLAC) with its tracklist, and its cue sheet when the
    /// playlist fits that format, beside it. Existing files of those names are replaced.
    pub fn export_mix(&self, path: PathBuf, brackets: bool) -> Result<()> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (version, cue, list) = self.read(|d| {
            let find = |id| self.library.get(id);
            (d.version(), cue_sheet(d.project(), &name, find), tracklist(d.project(), brackets, find))
        });
        let options = ExportOptions {
            path,
            cue_sheet: cue.unwrap_or_default(),
            tracklist: list,
            replace_cue_sheet: true,
            replace_tracklist: true,
            replace_audio: true,
        };
        self.start_export(options, version)
    }

    /// Waits until the working mix is on the disk.
    pub fn flush(&self) {
        self.saver.flush();
    }

    /// A track's peaks, loaded once and then kept.
    pub fn peaks(&self, track_id: u64) -> Result<Arc<PeakData>> {
        if let Some(p) = lock(&self.peaks).get(&track_id) {
            return Ok(Arc::clone(p));
        }
        let record =
            self.library.get(track_id).ok_or_else(|| CoreError::not_found(format!("no track with id {track_id}")))?;
        let data = Arc::new(PeakData::load(&self.cache_path(&record.peaks_file))?);
        Ok(Arc::clone(lock(&self.peaks).entry(track_id).or_insert(data)))
    }

    /// A track's playlist entry with its default markers. Samples and unknown tracks are refused.
    pub fn new_entry(&self, track: TrackId) -> Result<NewEntry> {
        let record =
            self.library.get(track).ok_or_else(|| CoreError::not_found(format!("no track with id {track}")))?;
        if record.kind == TrackKind::Sample {
            return Err(CoreError::invalid(format!("{} is a sample; samples go on the sample lane", record.title)));
        }
        // Without a usable peak file the anchors fall back to In and Out.
        let momentary = self.peaks(track).map(|p| p.momentary_lufs.clone()).unwrap_or_default();
        Ok(default_entry(&record, &momentary, lock(&self.document).dead_air_lu))
    }

    /// An entry's beats. None while they are not known: its peaks are being read (`PeaksReady`
    /// follows) or the song has not been looked through for them yet (`AnalysisUpdated`).
    pub fn beats_if_ready(&self, entry: &Entry) -> Option<Beats> {
        let peaks = self.peaks_if_ready(entry.track);
        let found = peaks.as_ref().and_then(|p| p.beats.as_deref());
        if found.is_none() && entry.beats.bpm == 0.0 {
            return None;
        }
        Some(lay_out(&entry.beats, found.unwrap_or_default(), entry.length))
    }

    pub fn add_sample(&self, track: TrackId, mix_time: Frames) -> Result<ClipId> {
        let record =
            self.library.get(track).ok_or_else(|| CoreError::not_found(format!("no track with id {track}")))?;
        if record.kind != TrackKind::Sample {
            return Err(CoreError::invalid("import the file as a sample before adding it to the sample lane"));
        }
        self.edit(|d| d.add_sample(NewSample { track, length: record.frames }, mix_time))
    }

    /// Runs `f` on the document under its lock, hands the engine the new plan and saves the
    /// project if the edit was committed (outside a gesture, or ending one).
    pub fn edit<T>(&self, f: impl FnOnce(&mut Document) -> Result<T>) -> Result<T> {
        let mut d = lock(&self.document);
        let value = f(&mut d.doc)?;
        self.after_edit(&mut d)?;
        Ok(value)
    }

    pub fn read<T>(&self, f: impl FnOnce(&Document) -> T) -> T {
        f(&lock(&self.document).doc)
    }

    pub fn set_audio_preferences(&self, dead_air_lu: f64, limiter_budget_db: f64) -> Result<()> {
        if !(10.0..=30.0).contains(&dead_air_lu) || !(1.0..=2.0).contains(&limiter_budget_db) {
            return Err(CoreError::invalid("audio preferences are outside the supported range"));
        }
        let mut d = lock(&self.document);
        d.dead_air_lu = dead_air_lu;
        if d.limiter_budget_db != limiter_budget_db {
            d.limiter_budget_db = limiter_budget_db;
            self.update_playback_plan(&mut d);
        }
        Ok(())
    }

    /// Whether every song is brought to the same loudness (on at first). It applies to playback and
    /// export at once; a running export keeps what it started with.
    pub fn set_level_songs(&self, level_songs: bool) {
        let mut d = lock(&self.document);
        if d.level_songs != level_songs {
            d.level_songs = level_songs;
            self.update_playback_plan(&mut d);
        }
    }

    /// What leveling does to a song, as a linear gain.
    pub fn song_leveling(&self, track: TrackId) -> f64 {
        let level_songs = lock(&self.document).level_songs;
        self.library.get(track).map_or(1.0, |t| 10f64.powf(leveling_db(&t, level_songs) / 20.0))
    }

    /// Saves a named snapshot independently of the working copy.
    pub fn save_project_as(&self, path: &Path) -> Result<()> {
        let parent = project_folder(path)?;
        if parent.as_os_str().eq_ignore_ascii_case(self.config.data_dir.canonicalize()?.as_os_str())
            && path.file_name().is_some_and(|name| name.eq_ignore_ascii_case(PROJECT_FILE))
        {
            return Err(CoreError::invalid("choose a name other than the working copy current.mix2do"));
        }
        let d = lock(&self.document);
        if d.doc.in_gesture() {
            return Err(CoreError::state("finish editing before saving the project"));
        }
        self.write_project(&parent.join(path.file_name().expect("validated project filename")), d.doc.project())
    }

    /// Opens a named snapshot. The old working copy is replaced only after the file has been
    /// read and checked and the new working copy can be written.
    pub fn open_project(&self, path: &Path) -> Result<Vec<String>> {
        project_folder(path)?;
        let mut d = lock(&self.document);
        if d.doc.in_gesture() {
            return Err(CoreError::state("finish editing before opening a project"));
        }
        let mut warnings = Vec::new();
        let project = self.read_project(path, &mut warnings)?;
        self.saver.flush();
        self.write_project(&self.project_path(), &project)?;
        self.playback.stop();
        d.doc.reset(project);
        d.saved_version = d.doc.version();
        self.after_edit(&mut d)?;
        self.playback.seek(0);
        Ok(warnings)
    }

    pub fn play(&self, from: Option<Frames>) -> Result<()> {
        // A song may have been found in a new place since the last edit.
        self.update_playback_plan(&mut lock(&self.document));
        self.playback.play(from)
    }

    pub fn stop(&self) {
        self.playback.stop();
    }

    pub fn seek(&self, frame: Frames) {
        self.playback.seek(frame);
    }

    pub fn transport(&self) -> TransportState {
        self.playback.state()
    }

    pub fn start_export(&self, options: ExportOptions, layout_version: u64) -> Result<()> {
        let mut export = lock(&self.export);
        if export.as_ref().is_some_and(|job| job.status().phase.active()) {
            return Err(CoreError::state("an export is already running"));
        }
        if !options.path.is_absolute()
            || !options.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("flac"))
            || options.path.is_dir()
        {
            return Err(CoreError::invalid("choose a .flac file for the mix"));
        }
        let parent = options.path.parent().expect("an absolute file path has a parent");
        let folder = parent
            .canonicalize()
            .map_err(|e| CoreError::invalid(format!("cannot open the export folder {}: {e}", parent.display())))?;
        let cache = self.config.cache_dir.canonicalize()?;
        if folder.ancestors().any(|p| p.as_os_str().eq_ignore_ascii_case(cache.as_os_str())) {
            return Err(CoreError::invalid("choose a folder outside the Mix2DO audio cache"));
        }
        let plan = {
            let d = lock(&self.document);
            let doc = &d.doc;
            if doc.project().playlist.is_empty() {
                return Err(CoreError::state("add a track before exporting the mix"));
            }
            if doc.in_gesture() || doc.version() != layout_version {
                return Err(CoreError::state("the playlist changed; start the export again"));
            }
            let plan =
                build_plan(doc.project(), doc.version(), d.limiter_budget_db, d.level_songs, &self.library, |f| {
                    self.cache_path(f)
                });
            if plan.voices.len() != doc.project().playlist.len() + doc.project().samples.len() {
                return Err(CoreError::state("some audio is missing from the library"));
            }
            // FLAC STREAMINFO stores the frame count in 36 bits.
            if !(1..(1_i64 << 36)).contains(&plan.length) {
                return Err(CoreError::invalid("the mix length is outside FLAC's supported range"));
            }
            plan
        };
        *export = Some(ExportJob::start(plan, options)?);
        Ok(())
    }

    pub fn export_status(&self) -> ExportStatus {
        lock(&self.export).as_ref().map(ExportJob::status).unwrap_or_default()
    }

    pub fn cancel_export(&self) {
        if let Some(job) = lock(&self.export).as_ref() {
            job.cancel();
        }
    }

    /// Stops background work; no event is raised after this returns. Idempotent.
    pub fn shutdown(&mut self) {
        drop(lock(&self.export).take());
        self.imports.shutdown();
        self.playback.shutdown();
    }

    fn project_path(&self) -> PathBuf {
        self.config.data_dir.join(PROJECT_FILE)
    }

    fn load_project(&mut self) {
        let file = self.project_path();
        let Ok(text) = std::fs::read(&file) else { return };
        let mut warnings = Vec::new();
        match self.decode_project(&text, &mut warnings) {
            Ok(project) => {
                let d = self.document.get_mut().unwrap_or_else(|e| e.into_inner());
                d.doc.reset(project);
                d.saved_version = d.doc.version();
            }
            Err(e) => {
                // Keep the damaged file for inspection and start with an empty playlist.
                let _ = std::fs::rename(&file, self.config.data_dir.join(format!("{PROJECT_FILE}.damaged")));
                warnings.push(format!("the saved playlist could not be read: {e}"));
            }
        }
        self.load_warnings = warnings;
    }

    fn read_project(&self, path: &Path, warnings: &mut Vec<String>) -> Result<Project> {
        let text =
            std::fs::read(path).map_err(|e| CoreError::internal(format!("cannot read {}: {e}", path.display())))?;
        self.decode_project(&text, warnings)
    }

    fn decode_project(&self, bytes: &[u8], warnings: &mut Vec<String>) -> Result<Project> {
        let text = std::str::from_utf8(bytes).map_err(|_| CoreError::invalid("not a Mix2DO project: not UTF-8"))?;
        load_project(text, |hash, _| self.library.find_by_hash(hash), warnings)
    }

    fn write_project(&self, path: &Path, project: &Project) -> Result<()> {
        write_replacing(path, self.project_json(project).as_bytes())
    }

    fn project_json(&self, project: &Project) -> String {
        save_project(project, |id| self.library.get(id).map(|t| t.source_hash).unwrap_or_default())
    }

    fn after_edit(&self, d: &mut DocState) -> Result<()> {
        // Every change is heard, drags included; only committed edits are saved.
        if d.doc.version() != d.plan_version {
            self.update_playback_plan(d);
        }
        if d.doc.in_gesture() || d.doc.version() == d.saved_version {
            return Ok(());
        }
        self.saver.save(self.project_json(d.doc.project()));
        d.saved_version = d.doc.version();
        Ok(())
    }

    fn update_playback_plan(&self, d: &mut DocState) {
        d.plan_version = d.doc.version();
        let plan =
            build_plan(d.doc.project(), d.plan_version, d.limiter_budget_db, d.level_songs, &self.library, |f| {
                self.cache_path(f)
            });
        self.playback.set_plan(plan);
    }
}

fn project_folder(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("mix2do")) || path.is_dir() {
        return Err(CoreError::invalid("choose a .mix2do project file"));
    }
    let parent = path.parent().expect("an absolute file path has a parent");
    parent
        .canonicalize()
        .map_err(|e| CoreError::invalid(format!("cannot open project folder {}: {e}", parent.display())))
}

fn remove_cached_copy(cache: &Path, file: &str, hash: &str) -> Result<()> {
    if hash.len() != 32 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(CoreError::invalid("invalid cache hash"));
    }
    let relative = Path::new(file);
    let shard = &hash[..2];
    let base = Path::new(shard).join(hash);
    if relative != base.with_extension("flac") && relative != base.with_extension("peaks") {
        return Err(CoreError::invalid("unexpected cache path"));
    }
    let expected = cache.join(shard);
    match expected.canonicalize() {
        Ok(actual) if actual.as_os_str().eq_ignore_ascii_case(expected.as_os_str()) => {}
        Ok(_) => return Err(CoreError::invalid("cache folder was redirected")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    match std::fs::remove_file(cache.join(relative)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Where Mix2DO keeps its data when the shell does not say: `D:\Mix2DO` on a PC with a D: drive
/// (docs/decisions.md, "Data lives on D:"), else `%LOCALAPPDATA%\Mix2DO`.
pub fn default_data_dir() -> Option<PathBuf> {
    if Path::new("D:\\").is_dir() {
        return Some(PathBuf::from("D:\\Mix2DO"));
    }
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Mix2DO"))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::import::analyzer::tests::stereo_sine;
    use crate::source::tests::write_wav;

    /// The loudest output in the first moments of playing from the top.
    fn heard(core: &Core) -> f64 {
        core.play(Some(0)).unwrap();
        let until = Instant::now() + Duration::from_secs(1);
        let mut peak = f64::NEG_INFINITY;
        while peak < -40.0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
            peak = peak.max(core.transport().peak_db[0]);
        }
        core.stop();
        peak
    }

    #[test]
    fn a_song_whose_file_moved_is_heard_again_once_it_is_imported_from_there() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let config = CoreConfig {
            data_dir: dir.path().join("data"),
            cache_dir: dir.path().join("data").join("cache"),
            ffmpeg_dir: dir.path().to_owned(),
            import_threads: 1,
            null_audio: true,
        };
        let core = Core::new(
            config,
            Arc::new(move |e| {
                let _ = lock(&tx).send(e);
            }),
        )
        .unwrap();
        let import = |path: &Path| {
            core.import(vec![path.to_owned()], TrackKind::Track).unwrap();
            loop {
                let e = rx.recv_timeout(Duration::from_secs(20)).unwrap();
                if e.ends_job() {
                    break (e.kind, e.track_id);
                }
            }
        };

        let (old, new) = (dir.path().join("old.wav"), dir.path().join("new.wav"));
        write_wav(&old, 96_000, &stereo_sine(96_000.0, 20.0, 440.0, 0.3));
        let (_, id) = import(&old);
        core.insert_tracks(0, &[id]).unwrap();
        std::fs::rename(&old, &new).unwrap();
        assert!(heard(&core) < -100.0);

        assert_eq!(import(&new), (EventKind::ImportDuplicate, id));
        assert!(heard(&core) > -40.0);
    }
}
