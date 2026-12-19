//! The track library: a SQLite file (`library.db`), mirrored in memory so reads never touch disk.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, Row, params};

use crate::error::{CoreError, Result};
use crate::lock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(i32)]
pub enum TrackKind {
    #[default]
    Track = 0,
    Sample = 1,
}

impl TrackKind {
    pub fn from_i32(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Track),
            1 => Some(Self::Sample),
            _ => None,
        }
    }
}

/// One library row. Times are frames at 96 kHz; text is UTF-8. NaN means unmeasurable.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackRecord {
    pub id: u64,
    pub kind: TrackKind,
    /// XXH3-128 of the source file.
    pub source_hash: String,
    /// Where it was imported from.
    pub source_path: String,
    /// "MP3, 44.1 kHz, stereo".
    pub source_format: String,
    pub source_rate: i32,
    pub source_channels: i32,
    pub source_bits: i32,
    /// The converted copy, relative to the cache folder. Empty when the source file itself is
    /// played (`source_path`).
    pub cache_file: String,
    /// Relative to the cache folder.
    pub peaks_file: String,
    pub cache_gain_db: f64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub frames: i64,
    /// Default In.
    pub audible_begin: i64,
    /// Default Out (exclusive).
    pub audible_end: i64,
    pub integrated_lufs: f64,
    pub true_peak_dbtp: f64,
    pub loudness_range_lu: f64,
    pub sample_peak_dbfs: f64,
    pub clipped_samples: i64,
    pub added_unix_ms: i64,
    /// See `importer::CURRENT_ANALYSIS_VERSION`.
    pub analysis_version: i32,
}

impl Default for TrackRecord {
    fn default() -> Self {
        Self {
            id: 0,
            kind: TrackKind::Track,
            source_hash: String::new(),
            source_path: String::new(),
            source_format: String::new(),
            source_rate: 0,
            source_channels: 0,
            source_bits: 0,
            cache_file: String::new(),
            peaks_file: String::new(),
            cache_gain_db: 0.0,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            frames: 0,
            audible_begin: 0,
            audible_end: 0,
            integrated_lufs: f64::NAN,
            true_peak_dbtp: f64::NAN,
            loudness_range_lu: f64::NAN,
            sample_peak_dbfs: f64::NAN,
            clipped_samples: 0,
            added_unix_ms: 0,
            analysis_version: 1,
        }
    }
}

impl TrackRecord {
    /// The file that is played: the source itself, or its converted copy.
    pub fn audio_path(&self, cache_path: impl Fn(&str) -> PathBuf) -> PathBuf {
        if self.cache_file.is_empty() { PathBuf::from(&self.source_path) } else { cache_path(&self.cache_file) }
    }
}

const SCHEMA_VERSION: i64 = 2;

const SCHEMA_V1: &str = "
CREATE TABLE tracks (
    id                INTEGER PRIMARY KEY,
    kind              INTEGER NOT NULL,
    source_hash       TEXT    NOT NULL UNIQUE,
    source_path       TEXT    NOT NULL,
    source_format     TEXT    NOT NULL,
    source_rate       INTEGER NOT NULL,
    source_channels   INTEGER NOT NULL,
    source_bits       INTEGER NOT NULL,
    cache_file        TEXT    NOT NULL,
    peaks_file        TEXT    NOT NULL,
    cache_gain_db     REAL    NOT NULL,
    title             TEXT    NOT NULL,
    artist            TEXT    NOT NULL,
    album             TEXT    NOT NULL,
    frames            INTEGER NOT NULL,
    audible_begin     INTEGER NOT NULL,
    audible_end       INTEGER NOT NULL,
    integrated_lufs   REAL,
    true_peak_dbtp    REAL,
    loudness_range_lu REAL,
    sample_peak_dbfs  REAL,
    clipped_samples   INTEGER NOT NULL,
    added_unix_ms     INTEGER NOT NULL
);";

/// 2: analysis_version, so tracks imported by older builds can be re-analysed.
const SCHEMA_V2: &str = "ALTER TABLE tracks ADD COLUMN analysis_version INTEGER NOT NULL DEFAULT 1;";

const COLUMNS: &str = "id, kind, source_hash, source_path, source_format, source_rate, source_channels, source_bits, \
     cache_file, peaks_file, cache_gain_db, title, artist, album, frames, audible_begin, audible_end, \
     integrated_lufs, true_peak_dbtp, loudness_range_lu, sample_peak_dbfs, clipped_samples, added_unix_ms, \
     analysis_version";

/// NULL stands for NaN.
fn real(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

fn from_row(row: &Row<'_>) -> rusqlite::Result<TrackRecord> {
    let nan = |v: Option<f64>| v.unwrap_or(f64::NAN);
    Ok(TrackRecord {
        id: row.get::<_, i64>(0)? as u64,
        kind: TrackKind::from_i32(row.get(1)?).unwrap_or_default(),
        source_hash: row.get(2)?,
        source_path: row.get(3)?,
        source_format: row.get(4)?,
        source_rate: row.get(5)?,
        source_channels: row.get(6)?,
        source_bits: row.get(7)?,
        cache_file: row.get(8)?,
        peaks_file: row.get(9)?,
        cache_gain_db: nan(row.get(10)?),
        title: row.get(11)?,
        artist: row.get(12)?,
        album: row.get(13)?,
        frames: row.get(14)?,
        audible_begin: row.get(15)?,
        audible_end: row.get(16)?,
        integrated_lufs: nan(row.get(17)?),
        true_peak_dbtp: nan(row.get(18)?),
        loudness_range_lu: nan(row.get(19)?),
        sample_peak_dbfs: nan(row.get(20)?),
        clipped_samples: row.get(21)?,
        added_unix_ms: row.get(22)?,
        analysis_version: row.get(23)?,
    })
}

struct State {
    db: Connection,
    tracks: BTreeMap<u64, TrackRecord>,
    by_hash: HashMap<String, u64>,
    last_id: u64,
}

/// Safe to use from several threads.
pub struct Library {
    state: Mutex<State>,
}

impl Library {
    pub fn open(db_path: &Path) -> Result<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = Connection::open_with_flags(db_path, flags)
            .map_err(|e| CoreError::internal(format!("cannot open library {}: {e}", db_path.display())))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        migrate(&db)?;

        let mut tracks = BTreeMap::new();
        let mut by_hash = HashMap::new();
        {
            let mut select = db.prepare(&format!("SELECT {COLUMNS} FROM tracks"))?;
            for row in select.query_map([], from_row)? {
                let r = row?;
                by_hash.insert(r.source_hash.clone(), r.id);
                tracks.insert(r.id, r);
            }
        }
        let last_id = tracks.last_key_value().map_or(0, |(&id, _)| id);
        Ok(Self { state: Mutex::new(State { db, tracks, by_hash, last_id }) })
    }

    pub fn find_by_hash(&self, hash: &str) -> Option<u64> {
        lock(&self.state).by_hash.get(hash).copied()
    }

    /// Stores a new track and returns its id. `id` and `added_unix_ms` are assigned here.
    pub fn insert(&self, mut r: TrackRecord) -> Result<u64> {
        let mut state = lock(&self.state);
        let row_id = i64::try_from(state.last_id)
            .ok()
            .and_then(|id| id.checked_add(1))
            .ok_or_else(|| CoreError::internal("the library has no more track IDs"))?;
        r.added_unix_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        state.db.execute(
            "INSERT INTO tracks (id, kind, source_hash, source_path, source_format, source_rate, source_channels, \
             source_bits, cache_file, peaks_file, cache_gain_db, title, artist, album, frames, audible_begin, \
             audible_end, integrated_lufs, true_peak_dbtp, loudness_range_lu, sample_peak_dbfs, clipped_samples, \
             added_unix_ms, analysis_version) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                row_id,
                r.kind as i32,
                r.source_hash,
                r.source_path,
                r.source_format,
                r.source_rate,
                r.source_channels,
                r.source_bits,
                r.cache_file,
                r.peaks_file,
                real(r.cache_gain_db),
                r.title,
                r.artist,
                r.album,
                r.frames,
                r.audible_begin,
                r.audible_end,
                real(r.integrated_lufs),
                real(r.true_peak_dbtp),
                real(r.loudness_range_lu),
                real(r.sample_peak_dbfs),
                r.clipped_samples,
                r.added_unix_ms,
                r.analysis_version,
            ],
        )?;
        r.id = row_id as u64;
        let id = r.id;
        state.last_id = id;
        state.by_hash.insert(r.source_hash.clone(), id);
        state.tracks.insert(id, r);
        Ok(id)
    }

    pub(crate) fn clear(&self) -> Result<()> {
        let mut state = lock(&self.state);
        state.db.execute("DELETE FROM tracks", [])?;
        state.tracks.clear();
        state.by_hash.clear();
        Ok(())
    }

    pub(crate) fn remove(&self, id: u64) -> Result<()> {
        let mut state = lock(&self.state);
        state.db.execute("DELETE FROM tracks WHERE id = ?", params![id as i64])?;
        if let Some(t) = state.tracks.remove(&id) {
            state.by_hash.remove(&t.source_hash);
        }
        Ok(())
    }

    /// The same file was found somewhere else.
    pub(crate) fn set_source_path(&self, id: u64, path: &str) -> Result<()> {
        let mut state = lock(&self.state);
        state.db.execute("UPDATE tracks SET source_path = ? WHERE id = ?", params![path, id as i64])?;
        if let Some(t) = state.tracks.get_mut(&id) {
            t.source_path = path.to_owned();
        }
        Ok(())
    }

    pub fn set_analysis_version(&self, id: u64, version: i32) -> Result<()> {
        let mut state = lock(&self.state);
        state.db.execute("UPDATE tracks SET analysis_version = ? WHERE id = ?", params![version, id as i64])?;
        if let Some(t) = state.tracks.get_mut(&id) {
            t.analysis_version = version;
        }
        Ok(())
    }

    pub fn get(&self, id: u64) -> Option<TrackRecord> {
        lock(&self.state).tracks.get(&id).cloned()
    }

    /// In id order.
    pub fn list(&self) -> Vec<TrackRecord> {
        lock(&self.state).tracks.values().cloned().collect()
    }

    pub fn len(&self) -> usize {
        lock(&self.state).tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn migrate(db: &Connection) -> Result<()> {
    let current: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if current > SCHEMA_VERSION {
        return Err(CoreError::internal(format!("the library was written by a newer Mix2DO (schema {current})")));
    }
    if current < 1 {
        db.execute_batch(&format!("BEGIN; {SCHEMA_V1} PRAGMA user_version = 1; COMMIT;"))?;
    }
    if current < 2 {
        db.execute_batch(&format!("BEGIN; {SCHEMA_V2} PRAGMA user_version = 2; COMMIT;"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_record(hash: &str) -> TrackRecord {
        TrackRecord {
            kind: TrackKind::Sample,
            source_hash: hash.into(),
            source_path: "C:\\music\\Björk.flac".into(),
            source_format: "FLAC, 44.1 kHz, 16-bit, stereo".into(),
            source_rate: 44100,
            source_channels: 2,
            source_bits: 16,
            cache_file: format!("ab/{hash}.flac"),
            peaks_file: format!("ab/{hash}.peaks"),
            cache_gain_db: -6.0206,
            title: "Jóga".into(),
            frames: 123_456_789,
            audible_begin: 100,
            audible_end: 123_456_000,
            integrated_lufs: -14.25,
            true_peak_dbtp: f64::NAN,
            clipped_samples: 3,
            ..TrackRecord::default()
        }
    }

    #[test]
    fn the_library_survives_a_reopen_nan_included() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        let id = {
            let lib = Library::open(&path).unwrap();
            assert!(lib.is_empty());
            lib.insert(sample_record("abcd")).unwrap()
        };
        assert!(id > 0);

        let lib = Library::open(&path).unwrap();
        assert_eq!(lib.len(), 1);
        assert_eq!(lib.find_by_hash("abcd"), Some(id));
        assert_eq!(lib.find_by_hash("other"), None);
        let r = lib.get(id).unwrap();
        assert_eq!(r.kind, TrackKind::Sample);
        assert_eq!(r.source_path, "C:\\music\\Björk.flac");
        assert_eq!(r.title, "Jóga");
        assert_eq!(r.frames, 123_456_789);
        assert_eq!(r.integrated_lufs, -14.25);
        assert!(r.true_peak_dbtp.is_nan());
        assert!((r.cache_gain_db - -6.0206).abs() < 1e-12);
        assert!(r.added_unix_ms > 0);
        assert_eq!(r.analysis_version, 1);
    }

    #[test]
    fn a_source_hash_can_only_be_stored_once() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(&dir.path().join("library.db")).unwrap();
        lib.insert(sample_record("same")).unwrap();
        assert!(lib.insert(sample_record("same")).is_err());
        assert_eq!(lib.len(), 1);
    }
}
