#pragma once

#include <mix2do/beat_grid.hpp>
#include <mix2do/core.hpp>

#include <QHash>
#include <QObject>
#include <QSet>
#include <QString>
#include <QStringList>
#include <QThreadPool>
#include <QTimer>

#include <functional>
#include <memory>
#include <span>
#include <unordered_map>
#include <vector>

namespace mix2do {

class LibraryModel;
class PlaylistModel;

// Times are frames at 96 kHz throughout.
inline constexpr qint64 sampleRate = 96'000;

// "1:02:03" or, with tenths, "1:02:03.4". Hours appear when needed.
[[nodiscard]] QString formatTime(qint64 frames, bool tenths = false);

struct Track {
    quint64 id = 0;
    bool sample = false;
    qint64 length = 0;
    double loudness = 0; // NaN when unmeasurable
    QString title, artist, album, format;
    QString path; // the file that was imported
    QString file; // the file that is played: the same one, or its copy in the cache
};

using VolumePoint = MixVolumePoint;
using Fade = MixFade;
using BeatSettings = MixBeatSettings;
enum class Marker { in = MIX_IN, intro = MIX_INTRO, outro = MIX_OUTRO, out = MIX_OUT };

struct Entry {
    quint64 id = 0, track = 0;
    qint64 length = 0;
    qint64 markers[4] {};
    qint64 start = 0, end = 0;
    int strip = 0;
    double gainDb = 0;
    Fade fadeIn {}, fadeOut {};
    std::vector<VolumePoint> volume;
    BeatSettings beats {};
    QString title, artist;

    [[nodiscard]] qint64 marker(Marker m) const { return markers[static_cast<int>(m)]; }
    // Where the track's own time 0 falls in the mix.
    [[nodiscard]] qint64 origin() const { return start - marker(Marker::in); }
    [[nodiscard]] qint64 toMix(qint64 local) const { return origin() + local; }
};

struct Sample {
    quint64 id = 0, track = 0;
    qint64 length = 0, trimIn = 0, trimOut = 0, start = 0, end = 0;
    int row = 0;
    double gainDb = 0;
    qint64 fadeIn = 0, fadeOut = 0;
    QString title;
};

struct Transport {
    bool playing = false;
    qint64 position = 0, length = 0;
};

// The state and commands of the main window: the library, the mix and playback. Calls that may
// touch the disk or the audio device run on a worker, in order; edits are applied at once.
class MainViewModel final : public QObject {
    Q_OBJECT

public:
    explicit MainViewModel(QObject* parent = nullptr);
    ~MainViewModel() override;

    [[nodiscard]] static QString applicationVersion();

    // Opens the library in `dataFolder` (the default folder when empty) and emits ready().
    // `silent` plays without a sound device, for tests.
    void start(const QString& dataFolder = {}, bool silent = false);
    // Closes the library on the worker and emits stopped().
    void stop();

    [[nodiscard]] bool isReady() const { return core_ != nullptr; }
    [[nodiscard]] QString status() const { return status_; }

    [[nodiscard]] LibraryModel* library() const { return libraryModel_; }
    [[nodiscard]] PlaylistModel* playlist() const { return playlistModel_; }
    [[nodiscard]] const std::vector<Track>& tracks() const { return tracks_; }
    [[nodiscard]] const Track* track(quint64 id) const;
    // Whether the file a track plays from is gone; it plays as silence. Looked up every few seconds.
    [[nodiscard]] bool isMissing(quint64 track) const { return missing_.contains(track); }
    // The sounds in the mix whose file is gone, each as "Title (path)".
    [[nodiscard]] QStringList missingInMix() const;
    [[nodiscard]] const std::vector<Entry>& entries() const { return entries_; }
    [[nodiscard]] const std::vector<Sample>& samples() const { return samples_; }
    [[nodiscard]] const Entry* entry(quint64 id) const;
    [[nodiscard]] const Sample* sample(quint64 id) const;
    [[nodiscard]] qint64 mixLength() const { return length_; }
    [[nodiscard]] bool canUndo() const { return canUndo_; }
    [[nodiscard]] bool canRedo() const { return canRedo_; }

    // The song or sample that commands apply to; 0 is none. Choosing one clears the other.
    [[nodiscard]] quint64 currentEntry() const { return currentEntry_; }
    [[nodiscard]] quint64 currentSample() const { return currentSample_; }
    void setCurrentEntry(quint64 id);
    void setCurrentSample(quint64 id);

    // Files, and folders with everything in them.
    void importFiles(const QStringList& paths, bool asSamples = false);
    void cancelImports();
    [[nodiscard]] bool importing() const { return importsLeft_ > 0; }
    void removeFromLibrary(const QList<quint64>& tracks);

    // Adds library tracks before row `at`, or at the end when it is negative.
    void addToMix(const QList<quint64>& tracks, int at = -1);
    void removeFromMix(const QList<quint64>& entries);
    // Moves entries, in mix order, in front of row `to`.
    void moveEntries(const QList<quint64>& entries, int to);
    void setMarker(quint64 entry, Marker marker, qint64 local);
    void setGain(quint64 entry, double db);
    void setFade(quint64 entry, bool fadeIn, const Fade& fade);
    void setFadeShape(quint64 entry, bool fadeIn, int shape);
    void setVolume(quint64 entry, const std::vector<VolumePoint>& points);

    // A song's beats, in its own time. Null while they are not known: waveformsChanged() follows
    // when they are. An empty grid when no beat was found.
    [[nodiscard]] const BeatGrid* beats(quint64 entry) const;
    // Follows the beats found in the song, or keeps the usual tempo of them steadily.
    void setSteady(quint64 entry, bool steady);
    // A steady tempo of `bpm`.
    void setTempo(quint64 entry, double bpm);
    // Doubles or halves the tempo.
    void scaleTempo(quint64 entry, bool twice);
    void setBarStart(quint64 entry, qint64 local);
    void setBeatsInBar(quint64 entry, int beats);

    void addSample(quint64 track, qint64 at);
    void moveSample(quint64 sample, qint64 at);
    void trimSample(quint64 sample, qint64 trimIn, qint64 trimOut);
    void setSample(quint64 sample, double gainDb, qint64 fadeIn, qint64 fadeOut);
    void removeSample(quint64 sample);
    // A drag: every edit between these is one undo step, and cancelling takes them all back.
    void beginGesture();
    void endGesture(bool commit);
    void undo();
    void redo();

    // Whether every song plays at -16 LUFS before its own gain.
    [[nodiscard]] bool levelSongs() const { return levelSongs_; }
    void setLevelSongs(bool on);

    // The shape a fade still has, or -1 when it has been bent by hand.
    [[nodiscard]] static int fadeShape(bool fadeIn, const Fade& fade);
    [[nodiscard]] static QStringList fadeShapeNames();

    // The mix has changes that are not in a file the user saved. (It is always kept between runs.)
    [[nodiscard]] bool isModified() const { return modified_; }
    void newMix();
    void openMix(const QString& path);
    void saveMix(const QString& path);
    // The named file the mix was last opened from or saved to, or empty.
    [[nodiscard]] QString mixPath() const { return mixPath_; }

    [[nodiscard]] const Transport& transport() const { return transport_; }
    // From `from`, or from the cursor when it is negative.
    void play(qint64 from = -1);
    void pause();
    void seek(qint64 frame);

    // A segue is named by the row of its second song, from 1. This is the one into the chosen song
    // (out of it for the first song), or the next one at the cursor when no song is chosen; 0 when
    // the mix has none.
    [[nodiscard]] qsizetype currentSegue() const;
    // Plays from a little before the two songs overlap to a little after, then stops with the
    // cursor where they meet. The end follows edits made while it plays.
    void previewSegue(qsizetype row);
    // How much is played on each side of the overlap. Tests shorten it.
    void setPreviewMargin(qint64 frames) { previewMargin_ = frames; }
    [[nodiscard]] bool previewing() const { return previewEntry_ != 0; }

    [[nodiscard]] QString tracklist() const;
    void exportMix(const QString& path);
    void cancelExport();
    [[nodiscard]] bool exporting() const { return exportTimer_.isActive(); }
    // 0 to 1 for the running import or export; below 0 when there is none.
    [[nodiscard]] double progress() const { return progress_; }

    // Fills one value per column; see mix_draw in core.h.
    void draw(bool sample, qsizetype index, double first, double framesPerColumn, std::span<float> lows,
              std::span<float> highs, std::span<float> gains) const;

signals:
    void ready();
    void stopped();
    void statusChanged();
    void progressChanged();
    void libraryChanged();
    // Files of library tracks have gone or come back.
    void missingChanged();
    void projectChanged();
    void currentChanged();
    void transportChanged();
    void waveformsChanged();
    // The file the mix is saved in, or whether it has unsaved changes.
    void mixPathChanged();
    // Something failed. `title` says what; `text` says why or what to do.
    void problem(const QString& title, const QString& text);

private:
    struct Event {
        int kind;
        quint64 job, track;
        double progress;
        QString path, message;
    };
    static void receive(void* self, const MixEvent* event);
    void handle(const Event& event);
    void setStatus(const QString& status);
    void setProgress(double progress);
    // Runs `work` on the worker, then `done` here. A failure is reported under `title`.
    void run(const QString& title, std::function<int32_t(MixCore*)> work, std::function<void()> done = {});
    // Reports a failed edit and reads the mix again.
    void edited(int32_t status);
    void setBeats(quint64 entry, const BeatSettings& settings);
    void setModified(bool modified);
    void readLibrary();
    void readProject();
    void readTransport();
    void checkPreview();
    void checkFiles();
    void pollExport();

    MixCore* core_ = nullptr;
    native::Project project_;
    QThreadPool worker_;
    // Looks for the audio files. Apart from the worker, so a slow drive never holds up playback.
    QThreadPool checker_;
    QTimer checkTimer_;
    bool checking_ = false;
    QSet<quint64> missing_;
    LibraryModel* libraryModel_;
    PlaylistModel* playlistModel_;
    std::vector<Track> tracks_;
    QHash<quint64, qsizetype> trackIndex_;
    std::vector<Entry> entries_;
    std::vector<Sample> samples_;
    // By entry, with the settings each was made from. Null: not known yet.
    struct KnownBeats {
        quint64 track;
        BeatSettings settings;
        std::unique_ptr<BeatGrid> grid;
    };
    mutable std::unordered_map<quint64, KnownBeats> beats_;
    qint64 length_ = 0;
    bool canUndo_ = false, canRedo_ = false;
    bool levelSongs_ = true, modified_ = false;
    quint64 currentEntry_ = 0, currentSample_ = 0;
    Transport transport_;
    qint64 previewMargin_ = 8 * sampleRate;
    quint64 previewEntry_ = 0; // the second song of the segue being previewed
    QTimer transportTimer_, exportTimer_;
    int importsLeft_ = 0, importsTotal_ = 0, importsAdded_ = 0;
    QHash<quint64, double> importProgress_;
    QStringList importFailures_;
    double progress_ = -1;
    QString status_, mixPath_, exportPath_;
};

}
