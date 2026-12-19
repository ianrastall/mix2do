//! The functions declared in `core/include/mix2do/core.h`, which the C++ view models call in
//! process. The header describes the conventions. Every function contains its panics.

#![allow(clippy::missing_safety_doc)]

use std::cell::RefCell;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;

use mixcore::library::{TrackKind, TrackRecord};
use mixcore::model::{
    BeatSettings, Beats, Fade, FadePoint, FadeShape, Layout, Marker, Project, VolumePoint, volume_at,
};
use mixcore::{Core, CoreConfig, CoreError, Event, Result};

const OK: i32 = 0;
const FAILED: i32 = 1;
const PENDING: i32 = 2;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MixStr {
    data: *const u8,
    size: usize,
}

impl MixStr {
    fn of(text: &str) -> Self {
        Self { data: text.as_ptr(), size: text.len() }
    }

    unsafe fn read<'a>(self) -> Result<&'a str> {
        if self.size == 0 {
            return Ok("");
        }
        if self.data.is_null() {
            return Err(CoreError::invalid("a string pointer is null"));
        }
        // SAFETY: the caller passes a live UTF-8 view.
        let bytes = unsafe { std::slice::from_raw_parts(self.data, self.size) };
        std::str::from_utf8(bytes).map_err(|_| CoreError::invalid("a string is not UTF-8"))
    }
}

#[repr(C)]
pub struct MixEvent {
    kind: i32,
    job: u64,
    track: u64,
    progress: f64,
    path: MixStr,
    message: MixStr,
}

type MixEventSink = unsafe extern "C" fn(*mut c_void, *const MixEvent);

#[repr(C)]
pub struct MixTrack {
    id: u64,
    kind: i32,
    length: i64,
    added_ms: i64,
    loudness: f64,
    true_peak: f64,
    title: MixStr,
    artist: MixStr,
    album: MixStr,
    format: MixStr,
    path: MixStr,
    file: MixStr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MixVolumePoint {
    at: i64,
    gain: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MixFade {
    shape: i32,
    u: [f64; 3],
    gain: [f64; 3],
}

impl From<&Fade> for MixFade {
    fn from(f: &Fade) -> Self {
        Self { shape: f.shape as i32, u: f.points.map(|p| p.u), gain: f.points.map(|p| p.gain) }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MixBeatSettings {
    bpm: f64,
    scale: i32,
    anchor: i64,
    bar: i32,
}

#[repr(C)]
pub struct MixEntry {
    id: u64,
    track: u64,
    length: i64,
    markers: [i64; 4],
    start: i64,
    end: i64,
    strip: i32,
    gain_db: f64,
    fade_in: MixFade,
    fade_out: MixFade,
    volume: *const MixVolumePoint,
    volume_count: usize,
    beats: MixBeatSettings,
}

#[repr(C)]
pub struct MixSample {
    id: u64,
    track: u64,
    length: i64,
    trim_in: i64,
    trim_out: i64,
    start: i64,
    end: i64,
    row: i32,
    gain_db: f64,
    fade_in: i64,
    fade_out: i64,
}

#[repr(C)]
pub struct MixProjectInfo {
    version: u64,
    length: i64,
    entries: usize,
    samples: usize,
    can_undo: u8,
    can_redo: u8,
}

#[repr(C)]
pub struct MixTransport {
    playing: u8,
    position: i64,
    length: i64,
    peak_db: [f64; 2],
    reduction_db: f64,
    master_gain_db: f64,
    device_rate: u32,
    underruns: u64,
}

#[repr(C)]
pub struct MixExport {
    phase: i32,
    progress: f64,
    true_peak: f64,
    reduction_db: f64,
}

pub struct MixCore(Core);
/// Each track with the file that is played for it.
pub struct MixLibrary(Vec<(TrackRecord, String)>);
pub struct MixText(String);
pub struct MixBeats(Beats);
pub struct MixProject {
    project: Project,
    layout: Layout,
    volumes: Vec<Vec<MixVolumePoint>>,
}

thread_local! {
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

fn guard(body: impl FnOnce() -> Result<i32>) -> i32 {
    let message = match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(status)) => return status,
        Ok(Err(e)) => e.message().to_owned(),
        Err(_) => "The audio core stopped unexpectedly.".to_owned(),
    };
    LAST_ERROR.with(|e| *e.borrow_mut() = message);
    FAILED
}

unsafe fn get<'a, T>(p: *const T) -> Result<&'a T> {
    // SAFETY: the caller passes null or a live object.
    unsafe { p.as_ref() }.ok_or_else(|| CoreError::invalid("a required pointer is null"))
}

unsafe fn put<T>(out: *mut T, value: T) -> Result<()> {
    if out.is_null() {
        return Err(CoreError::invalid("a required output is null"));
    }
    // SAFETY: not null, and the caller owns it.
    unsafe { out.write(value) };
    Ok(())
}

unsafe fn list<'a, T>(data: *const T, count: usize) -> Result<&'a [T]> {
    if count == 0 {
        return Ok(&[]);
    }
    if data.is_null() {
        return Err(CoreError::invalid("a required list is null"));
    }
    // SAFETY: the caller passes `count` live items.
    Ok(unsafe { std::slice::from_raw_parts(data, count) })
}

/// Runs an edit or command on the core.
unsafe fn with(core: *const MixCore, body: impl FnOnce(&Core) -> Result<()>) -> i32 {
    // SAFETY: as in `get`.
    guard(|| body(&unsafe { get(core) }?.0).map(|()| OK))
}

unsafe fn give_text(out: *mut *mut MixText, text: String) -> Result<()> {
    // SAFETY: as in `put`.
    unsafe { put(out, Box::into_raw(Box::new(MixText(text)))) }
}

/// A caller's context pointer, handed back on core threads as the header says.
struct UserData(*mut c_void);
// SAFETY: the sink is documented to be called from any thread.
unsafe impl Send for UserData {}
unsafe impl Sync for UserData {}

#[unsafe(no_mangle)]
pub extern "C" fn mix_last_error() -> MixStr {
    LAST_ERROR.with(|e| MixStr::of(&e.borrow()))
}

#[unsafe(no_mangle)]
pub extern "C" fn mix_version() -> MixStr {
    MixStr::of(mixcore::VERSION)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_create(
    data_dir: MixStr,
    ffmpeg_dir: MixStr,
    silent: u8,
    sink: Option<MixEventSink>,
    user_data: *mut c_void,
    out: *mut *mut MixCore,
) -> i32 {
    guard(|| unsafe {
        let data_dir = match data_dir.read()? {
            "" => mixcore::default_data_dir().ok_or_else(|| CoreError::not_found("no folder for the library"))?,
            dir => PathBuf::from(dir),
        };
        let config = CoreConfig {
            cache_dir: data_dir.join("cache"),
            data_dir,
            ffmpeg_dir: PathBuf::from(ffmpeg_dir.read()?),
            import_threads: 0,
            null_audio: silent != 0,
        };
        let user_data = UserData(user_data);
        let core = Core::new(
            config,
            Arc::new(move |e: Event| {
                let user_data = &user_data;
                if let Some(sink) = sink {
                    let event = MixEvent {
                        kind: e.kind as i32,
                        job: e.job_id,
                        track: e.track_id,
                        progress: e.progress,
                        path: MixStr::of(&e.path),
                        message: MixStr::of(&e.message),
                    };
                    sink(user_data.0, &event);
                }
            }),
        )?;
        put(out, Box::into_raw(Box::new(MixCore(core))))?;
        Ok(OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_destroy(core: *mut MixCore) {
    if !core.is_null() {
        // SAFETY: from mix_create, destroyed once.
        let _ = catch_unwind(AssertUnwindSafe(|| drop(unsafe { Box::from_raw(core) })));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_load_warnings(core: *const MixCore, out: *mut *mut MixText) -> i32 {
    unsafe { with(core, |c| give_text(out, c.load_warnings().join("\n"))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_flush(core: *const MixCore) -> i32 {
    unsafe {
        with(core, |c| {
            c.flush();
            Ok(())
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_text(text: *const MixText) -> MixStr {
    // SAFETY: null or live.
    unsafe { text.as_ref() }.map_or(MixStr { data: ptr::null(), size: 0 }, |t| MixStr::of(&t.0))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_text_free(text: *mut MixText) {
    if !text.is_null() {
        // SAFETY: from this module, freed once.
        drop(unsafe { Box::from_raw(text) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_import(core: *const MixCore, paths: *const MixStr, count: usize, kind: i32) -> i32 {
    unsafe {
        with(core, |c| {
            let kind = TrackKind::from_i32(kind).ok_or_else(|| CoreError::invalid("unknown kind of track"))?;
            let paths = list(paths, count)?.iter().map(|p| p.read().map(PathBuf::from)).collect::<Result<Vec<_>>>()?;
            c.import(paths, kind).map(|_| ())
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_cancel_imports(core: *const MixCore) -> i32 {
    unsafe {
        with(core, |c| {
            c.cancel_imports();
            Ok(())
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_library_read(core: *const MixCore, out: *mut *mut MixLibrary, count: *mut usize) -> i32 {
    unsafe {
        with(core, |c| {
            let tracks: Vec<_> = c
                .library()
                .list()
                .into_iter()
                .map(|t| {
                    let file = c.audio_path(&t).to_string_lossy().into_owned();
                    (t, file)
                })
                .collect();
            put(count, tracks.len())?;
            put(out, Box::into_raw(Box::new(MixLibrary(tracks))))
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_library_track(library: *const MixLibrary, index: usize, out: *mut MixTrack) -> i32 {
    guard(|| unsafe {
        let (t, file) = get(library)?.0.get(index).ok_or_else(|| CoreError::invalid("no such library row"))?;
        put(
            out,
            MixTrack {
                id: t.id,
                kind: t.kind as i32,
                length: t.frames,
                added_ms: t.added_unix_ms,
                loudness: t.integrated_lufs,
                true_peak: t.true_peak_dbtp,
                title: MixStr::of(&t.title),
                artist: MixStr::of(&t.artist),
                album: MixStr::of(&t.album),
                format: MixStr::of(&t.source_format),
                path: MixStr::of(&t.source_path),
                file: MixStr::of(file),
            },
        )?;
        Ok(OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_library_free(library: *mut MixLibrary) {
    if !library.is_null() {
        // SAFETY: from mix_library_read, freed once.
        drop(unsafe { Box::from_raw(library) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_remove_tracks(core: *const MixCore, ids: *const u64, count: usize) -> i32 {
    unsafe { with(core, |c| c.remove_tracks(list(ids, count)?).map(|_| ())) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_project_read(
    core: *const MixCore,
    out: *mut *mut MixProject,
    info: *mut MixProjectInfo,
) -> i32 {
    unsafe {
        with(core, |c| {
            let (project, layout, version, can_undo, can_redo) =
                c.read(|d| (d.project().clone(), d.layout(), d.version(), d.can_undo(), d.can_redo()));
            let volumes = project
                .playlist
                .iter()
                .map(|e| e.volume.iter().map(|p| MixVolumePoint { at: p.at, gain: p.gain }).collect())
                .collect();
            put(
                info,
                MixProjectInfo {
                    version,
                    length: layout.length,
                    entries: project.playlist.len(),
                    samples: project.samples.len(),
                    can_undo: can_undo.into(),
                    can_redo: can_redo.into(),
                },
            )?;
            put(out, Box::into_raw(Box::new(MixProject { project, layout, volumes })))
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_project_entry(project: *const MixProject, index: usize, out: *mut MixEntry) -> i32 {
    guard(|| unsafe {
        let p = get(project)?;
        let e = p.project.playlist.get(index).ok_or_else(|| CoreError::invalid("no such playlist row"))?;
        let at = &p.layout.entries[index];
        put(
            out,
            MixEntry {
                id: e.id,
                track: e.track,
                length: e.length,
                markers: Marker::ALL.map(|m| e.marker(m)),
                start: at.start,
                end: at.end,
                strip: at.strip,
                gain_db: e.gain_db,
                fade_in: (&e.fade_in).into(),
                fade_out: (&e.fade_out).into(),
                volume: p.volumes[index].as_ptr(),
                volume_count: p.volumes[index].len(),
                beats: MixBeatSettings {
                    bpm: e.beats.bpm,
                    scale: e.beats.scale,
                    anchor: e.beats.anchor.unwrap_or(-1),
                    bar: e.beats.bar,
                },
            },
        )?;
        Ok(OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_project_sample(project: *const MixProject, index: usize, out: *mut MixSample) -> i32 {
    guard(|| unsafe {
        let p = get(project)?;
        let s = p.project.samples.get(index).ok_or_else(|| CoreError::invalid("no such sample"))?;
        let at = &p.layout.samples[index];
        put(
            out,
            MixSample {
                id: s.id,
                track: s.track,
                length: s.length,
                trim_in: s.trim_in,
                trim_out: s.trim_out,
                start: at.start,
                end: at.end,
                row: at.row,
                gain_db: s.gain_db,
                fade_in: s.fade_in_frames,
                fade_out: s.fade_out_frames,
            },
        )?;
        Ok(OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_project_free(project: *mut MixProject) {
    if !project.is_null() {
        // SAFETY: from mix_project_read, freed once.
        drop(unsafe { Box::from_raw(project) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_draw(
    core: *const MixCore,
    project: *const MixProject,
    sample: u8,
    index: usize,
    first: f64,
    frames_per_column: f64,
    columns: usize,
    lows: *mut f32,
    highs: *mut f32,
    gains: *mut f32,
) -> i32 {
    guard(|| unsafe {
        if columns == 0 {
            return Ok(OK);
        }
        if lows.is_null() || highs.is_null() || gains.is_null() || !first.is_finite() || !frames_per_column.is_finite()
        {
            return Err(CoreError::invalid("bad drawing arguments"));
        }
        // SAFETY: the caller owns `columns` floats behind each pointer.
        let (lows, highs, gains) = (
            std::slice::from_raw_parts_mut(lows, columns),
            std::slice::from_raw_parts_mut(highs, columns),
            std::slice::from_raw_parts_mut(gains, columns),
        );
        let (core, p) = (&get(core)?.0, get(project)?);
        let none = || CoreError::invalid("no such sound");
        let (track, source_first) = if sample != 0 {
            let (s, at) =
                (p.project.samples.get(index).ok_or_else(none)?, p.layout.samples.get(index).ok_or_else(none)?);
            let gain = 10f64.powf(s.gain_db / 20.0);
            for (c, g) in gains.iter_mut().enumerate() {
                let t = first + (c as f64 + 0.5) * frames_per_column;
                let mut level = gain;
                if s.fade_in_frames > 0 {
                    level *= ((t - at.start as f64) / s.fade_in_frames as f64).clamp(0.0, 1.0);
                }
                if s.fade_out_frames > 0 {
                    level *= ((at.end as f64 - t) / s.fade_out_frames as f64).clamp(0.0, 1.0);
                }
                *g = level as f32;
            }
            (s.track, first - at.start as f64 + s.trim_in as f64)
        } else {
            let (e, at) =
                (p.project.playlist.get(index).ok_or_else(none)?, p.layout.entries.get(index).ok_or_else(none)?);
            let gain = 10f64.powf(e.gain_db / 20.0);
            let local = first - at.start as f64 + e.r#in as f64;
            let part = |t: f64, a: i64, b: i64| if b > a { (t - a as f64) / (b - a) as f64 } else { 1.0 };
            for (c, g) in gains.iter_mut().enumerate() {
                let t = local + (c as f64 + 0.5) * frames_per_column;
                let mut level = gain * volume_at(&e.volume, t as i64);
                if t < e.intro as f64 {
                    level *= e.fade_in.gain_at(part(t, e.r#in, e.intro));
                }
                if t >= e.outro as f64 {
                    level *= e.fade_out.gain_at(part(t, e.outro, e.out));
                }
                *g = level as f32;
            }
            (e.track, local)
        };
        match core.peaks_if_ready(track) {
            Some(peaks) => {
                peaks.columns(source_first.round() as i64, frames_per_column, lows, highs);
                if sample == 0 {
                    let leveling = core.song_leveling(track) as f32;
                    lows.iter_mut().chain(highs.iter_mut()).for_each(|v| *v *= leveling);
                }
                Ok(OK)
            }
            None => {
                lows.fill(0.0);
                highs.fill(0.0);
                Ok(PENDING)
            }
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_beats_read(
    core: *const MixCore,
    project: *const MixProject,
    index: usize,
    out: *mut *mut MixBeats,
    places: *mut *const i64,
    count: *mut usize,
    first_bar: *mut usize,
    bpm: *mut f64,
) -> i32 {
    guard(|| unsafe {
        let entry =
            get(project)?.project.playlist.get(index).ok_or_else(|| CoreError::invalid("no such playlist row"))?;
        let Some(beats) = get(core)?.0.beats_if_ready(entry) else { return Ok(PENDING) };
        let beats = Box::new(MixBeats(beats));
        put(places, beats.0.places.as_ptr())?;
        put(count, beats.0.places.len())?;
        put(first_bar, beats.0.first_bar)?;
        put(bpm, beats.0.bpm)?;
        put(out, Box::into_raw(beats))?;
        Ok(OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_beats_free(beats: *mut MixBeats) {
    if !beats.is_null() {
        // SAFETY: from mix_beats_read, freed once.
        drop(unsafe { Box::from_raw(beats) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_insert(
    core: *const MixCore,
    at: usize,
    tracks: *const u64,
    count: usize,
    first_id: *mut u64,
) -> i32 {
    unsafe { with(core, |c| put(first_id, c.insert_tracks(at, list(tracks, count)?)?)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_remove(core: *const MixCore, ids: *const u64, count: usize) -> i32 {
    unsafe {
        with(core, |c| {
            let ids = list(ids, count)?;
            c.edit(|d| d.remove(ids))
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_reorder(core: *const MixCore, ids: *const u64, count: usize) -> i32 {
    unsafe { with(core, |c| c.reorder(list(ids, count)?)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_set_marker(
    core: *const MixCore,
    id: u64,
    marker: i32,
    value: i64,
    applied: *mut i64,
) -> i32 {
    unsafe {
        with(core, |c| {
            let marker = Marker::from_i32(marker).ok_or_else(|| CoreError::invalid("unknown marker"))?;
            put(applied, c.edit(|d| d.set_marker(id, marker, value))?)
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_set_gain(core: *const MixCore, id: u64, db: f64) -> i32 {
    unsafe { with(core, |c| c.edit(|d| d.set_gain(id, db))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_set_fade(core: *const MixCore, id: u64, fade_in: u8, fade: *const MixFade) -> i32 {
    unsafe {
        with(core, |c| {
            let f = get(fade)?;
            let shape = FadeShape::from_i32(f.shape).ok_or_else(|| CoreError::invalid("unknown fade shape"))?;
            let points = [0, 1, 2].map(|k| FadePoint::new(f.u[k], f.gain[k]));
            c.edit(|d| d.set_fade(id, fade_in != 0, Fade { shape, points }))
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_default_fade(fade_in: u8, shape: i32, out: *mut MixFade) -> i32 {
    guard(|| unsafe {
        let shape = FadeShape::from_i32(shape).ok_or_else(|| CoreError::invalid("unknown fade shape"))?;
        let fade = if fade_in != 0 { Fade::rising(shape) } else { Fade::falling(shape) };
        put(out, (&fade).into())?;
        Ok(OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_set_volume(
    core: *const MixCore,
    id: u64,
    points: *const MixVolumePoint,
    count: usize,
) -> i32 {
    unsafe {
        with(core, |c| {
            let points = list(points, count)?.iter().map(|p| VolumePoint { at: p.at, gain: p.gain }).collect();
            c.edit(|d| d.set_volume(id, points))
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_set_beats(core: *const MixCore, id: u64, settings: *const MixBeatSettings) -> i32 {
    unsafe {
        with(core, |c| {
            let s = get(settings)?;
            let anchor = (s.anchor >= 0).then_some(s.anchor);
            c.edit(|d| d.set_beats(id, BeatSettings { bpm: s.bpm, scale: s.scale, anchor, bar: s.bar }))
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_add_sample(core: *const MixCore, track: u64, at: i64, id: *mut u64) -> i32 {
    unsafe { with(core, |c| put(id, c.add_sample(track, at)?)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_move_sample(core: *const MixCore, id: u64, at: i64) -> i32 {
    unsafe { with(core, |c| c.edit(|d| d.move_sample(id, at))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_trim_sample(core: *const MixCore, id: u64, trim_in: i64, trim_out: i64) -> i32 {
    unsafe { with(core, |c| c.edit(|d| d.trim_sample(id, trim_in, trim_out))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_set_sample(
    core: *const MixCore,
    id: u64,
    gain_db: f64,
    fade_in: i64,
    fade_out: i64,
) -> i32 {
    unsafe { with(core, |c| c.edit(|d| d.set_sample_settings(id, gain_db, fade_in, fade_out))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_remove_sample(core: *const MixCore, id: u64) -> i32 {
    unsafe { with(core, |c| c.edit(|d| d.remove_sample(id))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_begin_gesture(core: *const MixCore) -> i32 {
    unsafe { with(core, |c| c.edit(|d| d.begin_gesture())) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_end_gesture(core: *const MixCore, commit: u8) -> i32 {
    unsafe { with(core, |c| c.edit(|d| d.end_gesture(commit != 0))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_undo(core: *const MixCore) -> i32 {
    unsafe { with(core, |c| c.edit(|d| d.undo()).map(|_| ())) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_redo(core: *const MixCore) -> i32 {
    unsafe { with(core, |c| c.edit(|d| d.redo()).map(|_| ())) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_set_level_songs(core: *const MixCore, on: u8) -> i32 {
    unsafe {
        with(core, |c| {
            c.set_level_songs(on != 0);
            Ok(())
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_new_project(core: *const MixCore) -> i32 {
    unsafe { with(core, Core::new_project) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_open_project(core: *const MixCore, path: MixStr, warnings: *mut *mut MixText) -> i32 {
    unsafe { with(core, |c| give_text(warnings, c.open_project(path.read()?.as_ref())?.join("\n"))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_save_project(core: *const MixCore, path: MixStr) -> i32 {
    unsafe { with(core, |c| c.save_project_as(path.read()?.as_ref())) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_play(core: *const MixCore, from: i64) -> i32 {
    unsafe { with(core, |c| c.play((from >= 0).then_some(from))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_stop(core: *const MixCore) -> i32 {
    unsafe {
        with(core, |c| {
            c.stop();
            Ok(())
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_seek(core: *const MixCore, frame: i64) -> i32 {
    unsafe {
        with(core, |c| {
            c.seek(frame);
            Ok(())
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_transport(core: *const MixCore, out: *mut MixTransport) -> i32 {
    unsafe {
        with(core, |c| {
            let t = c.transport();
            put(
                out,
                MixTransport {
                    playing: t.playing.into(),
                    position: t.position,
                    length: t.length,
                    peak_db: t.peak_db,
                    reduction_db: t.gain_reduction_db,
                    master_gain_db: t.master_gain_db,
                    device_rate: t.device_rate,
                    underruns: t.underruns,
                },
            )
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_tracklist(core: *const MixCore, brackets: u8, out: *mut *mut MixText) -> i32 {
    unsafe { with(core, |c| give_text(out, c.tracklist(brackets != 0))) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_export_start(core: *const MixCore, path: MixStr, brackets: u8) -> i32 {
    unsafe { with(core, |c| c.export_mix(PathBuf::from(path.read()?), brackets != 0)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_export_status(
    core: *const MixCore,
    out: *mut MixExport,
    message: *mut *mut MixText,
) -> i32 {
    unsafe {
        with(core, |c| {
            let s = c.export_status();
            put(
                out,
                MixExport {
                    phase: s.phase as i32,
                    progress: s.progress,
                    true_peak: s.true_peak_dbtp,
                    reduction_db: s.master_reduction_db,
                },
            )?;
            give_text(message, s.message)
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mix_export_cancel(core: *const MixCore) -> i32 {
    unsafe {
        with(core, |c| {
            c.cancel_export();
            Ok(())
        })
    }
}
