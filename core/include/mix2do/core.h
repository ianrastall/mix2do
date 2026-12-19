#ifndef MIX2DO_CORE_H
#define MIX2DO_CORE_H

/* The internal interface between the Rust core (core/bridge) and the view models. It is linked
   statically, not versioned, and changes with the code (stack standard 1.1).

   Times are frames at 96 kHz. Strings are UTF-8, pointer and length, not NUL-terminated. Views
   borrow the object they came from. Every function returns a MixStatus; mix_last_error describes
   the latest failure on the calling thread. Any thread may call any function. */

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum MixStatus { MIX_OK = 0, MIX_FAILED = 1, MIX_PENDING = 2 };

typedef struct MixCore MixCore;
typedef struct MixLibrary MixLibrary;
typedef struct MixProject MixProject;
typedef struct MixText MixText;
typedef struct MixBeats MixBeats;

typedef struct { const uint8_t* data; size_t size; } MixStr;

enum MixEventKind {
    MIX_IMPORT_STARTED = 1, MIX_IMPORT_PROGRESS = 2, MIX_IMPORT_FINISHED = 3, MIX_IMPORT_FAILED = 4,
    MIX_IMPORT_DUPLICATE = 5, MIX_LIBRARY_CHANGED = 6, MIX_IMPORT_CANCELLED = 7, MIX_ANALYSIS_UPDATED = 8,
    MIX_ANALYSIS_FAILED = 9, MIX_PLAYBACK_STOPPED = 10, MIX_PEAKS_READY = 11, MIX_SAVE_FAILED = 12
};

typedef struct {
    int32_t kind;
    uint64_t job, track;
    double progress;
    MixStr path, message;
} MixEvent;

/* Called on core threads. It must return quickly and must not call the core. */
typedef void (*MixEventSink)(void* user_data, const MixEvent* event);

typedef struct {
    uint64_t id;
    int32_t kind; /* 0 track, 1 sample */
    int64_t length, added_ms;
    double loudness, true_peak; /* NaN when unmeasurable */
    MixStr title, artist, album, format;
    MixStr path; /* the file that was imported */
    MixStr file; /* the file that is played: the same one, or its copy in the cache */
} MixTrack;

typedef struct { int64_t at; double gain; } MixVolumePoint;
typedef struct { int32_t shape; double u[3], gain[3]; } MixFade;

/* How an entry's beats are laid out. */
typedef struct {
    double bpm;     /* a steady tempo, or 0 to follow the beats found in the song */
    int32_t scale;  /* the found tempo doubled this often, or halved when below 0; -2 to 2 */
    int64_t anchor; /* a bar starts here, in the track's own time; -1 for the first beat found */
    int32_t bar;    /* beats in a bar, 1 to 16 */
} MixBeatSettings;

enum MixMarker { MIX_IN = 0, MIX_INTRO = 1, MIX_OUTRO = 2, MIX_OUT = 3 };

typedef struct {
    uint64_t id, track;
    int64_t length;
    int64_t markers[4]; /* by MixMarker, in the track's own time */
    int64_t start, end; /* in the mix */
    int32_t strip;      /* 0 or 1 */
    double gain_db;
    MixFade fade_in, fade_out;
    const MixVolumePoint* volume;
    size_t volume_count;
    MixBeatSettings beats;
} MixEntry;

typedef struct {
    uint64_t id, track;
    int64_t length, trim_in, trim_out;
    int64_t start, end;
    int32_t row;
    double gain_db;
    int64_t fade_in, fade_out;
} MixSample;

typedef struct {
    uint64_t version;
    int64_t length;
    size_t entries, samples;
    uint8_t can_undo, can_redo;
} MixProjectInfo;

typedef struct {
    uint8_t playing;
    int64_t position, length;
    double peak_db[2];
    double reduction_db, master_gain_db;
    uint32_t device_rate;
    uint64_t underruns;
} MixTransport;

enum MixExportPhase {
    MIX_EXPORT_IDLE = 0, MIX_EXPORT_ANALYZING = 1, MIX_EXPORT_ENCODING = 2, MIX_EXPORT_VERIFYING = 3,
    MIX_EXPORT_CANCELLING = 4, MIX_EXPORT_COMPLETED = 5, MIX_EXPORT_CANCELLED = 6, MIX_EXPORT_FAILED = 7,
    MIX_EXPORT_PUBLISHING = 8
};

typedef struct { int32_t phase; double progress, true_peak, reduction_db; } MixExport;

MixStr mix_last_error(void);
MixStr mix_version(void);

/* An empty data folder means the default one. */
int32_t mix_create(MixStr data_dir, MixStr ffmpeg_dir, uint8_t silent, MixEventSink sink, void* user_data, MixCore** out);
/* No event arrives after this returns. */
void mix_destroy(MixCore* core);
int32_t mix_load_warnings(const MixCore* core, MixText** out);
int32_t mix_flush(const MixCore* core);

MixStr mix_text(const MixText* text);
void mix_text_free(MixText* text);

int32_t mix_import(const MixCore* core, const MixStr* paths, size_t count, int32_t kind);
int32_t mix_cancel_imports(const MixCore* core);
int32_t mix_library_read(const MixCore* core, MixLibrary** out, size_t* count);
int32_t mix_library_track(const MixLibrary* library, size_t index, MixTrack* out);
void mix_library_free(MixLibrary* library);
int32_t mix_remove_tracks(const MixCore* core, const uint64_t* ids, size_t count);

int32_t mix_project_read(const MixCore* core, MixProject** out, MixProjectInfo* info);
int32_t mix_project_entry(const MixProject* project, size_t index, MixEntry* out);
int32_t mix_project_sample(const MixProject* project, size_t index, MixSample* out);
void mix_project_free(MixProject* project);

/* Draws one entry (sample = 0) or clip (sample = 1): the lowest and highest level, after leveling,
   and the gain, fade and volume for each of `columns` columns starting at mix time `first`. MIX_PENDING when the
   waveform is still being read; MIX_PEAKS_READY follows, and the gains are valid already. */
int32_t mix_draw(const MixCore* core, const MixProject* project, uint8_t sample, size_t index, double first,
                 double frames_per_column, size_t columns, float* lows, float* highs, float* gains);

/* An entry's beats over its whole track, in the track's own time and in order: none when none were
   found and no tempo is set. `first_bar` is the first that starts a bar, `bpm` the usual tempo.
   MIX_PENDING while they are not known; MIX_PEAKS_READY or MIX_ANALYSIS_UPDATED follows. */
int32_t mix_beats_read(const MixCore* core, const MixProject* project, size_t index, MixBeats** out,
                       const int64_t** places, size_t* count, size_t* first_bar, double* bpm);
void mix_beats_free(MixBeats* beats);

int32_t mix_insert(const MixCore* core, size_t at, const uint64_t* tracks, size_t count, uint64_t* first_id);
int32_t mix_remove(const MixCore* core, const uint64_t* ids, size_t count);
int32_t mix_reorder(const MixCore* core, const uint64_t* ids, size_t count);
int32_t mix_set_marker(const MixCore* core, uint64_t id, int32_t marker, int64_t value, int64_t* applied);
int32_t mix_set_gain(const MixCore* core, uint64_t id, double db);
int32_t mix_set_fade(const MixCore* core, uint64_t id, uint8_t fade_in, const MixFade* fade);
int32_t mix_default_fade(uint8_t fade_in, int32_t shape, MixFade* out);
int32_t mix_set_volume(const MixCore* core, uint64_t id, const MixVolumePoint* points, size_t count);
int32_t mix_set_beats(const MixCore* core, uint64_t id, const MixBeatSettings* settings);
int32_t mix_add_sample(const MixCore* core, uint64_t track, int64_t at, uint64_t* id);
int32_t mix_move_sample(const MixCore* core, uint64_t id, int64_t at);
int32_t mix_trim_sample(const MixCore* core, uint64_t id, int64_t trim_in, int64_t trim_out);
int32_t mix_set_sample(const MixCore* core, uint64_t id, double gain_db, int64_t fade_in, int64_t fade_out);
int32_t mix_remove_sample(const MixCore* core, uint64_t id);
int32_t mix_begin_gesture(const MixCore* core);
int32_t mix_end_gesture(const MixCore* core, uint8_t commit);
int32_t mix_undo(const MixCore* core);
int32_t mix_redo(const MixCore* core);

/* Whether every song plays at -16 LUFS before its own gain. On at first. */
int32_t mix_set_level_songs(const MixCore* core, uint8_t on);

int32_t mix_new_project(const MixCore* core);
int32_t mix_open_project(const MixCore* core, MixStr path, MixText** warnings);
int32_t mix_save_project(const MixCore* core, MixStr path);

/* `from` below 0 continues from the cursor. */
int32_t mix_play(const MixCore* core, int64_t from);
int32_t mix_stop(const MixCore* core);
int32_t mix_seek(const MixCore* core, int64_t frame);
int32_t mix_transport(const MixCore* core, MixTransport* out);

int32_t mix_tracklist(const MixCore* core, uint8_t brackets, MixText** out);
int32_t mix_export_start(const MixCore* core, MixStr path, uint8_t brackets);
int32_t mix_export_status(const MixCore* core, MixExport* out, MixText** message);
int32_t mix_export_cancel(const MixCore* core);

#ifdef __cplusplus
}
#endif

#endif
