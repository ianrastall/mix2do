#include <mix2do/main_view_model.hpp>
#include <mix2do/models.hpp>

#include <QCoreApplication>
#include <QDir>
#include <QDirIterator>
#include <QFileInfo>

#include <algorithm>
#include <cmath>

namespace mix2do {

namespace {

QString text(MixStr s)
{
    return QString::fromUtf8(reinterpret_cast<const char*>(s.data), static_cast<qsizetype>(s.size));
}

MixStr utf8(const QByteArray& s)
{
    return { reinterpret_cast<const uint8_t*>(s.constData()), static_cast<size_t>(s.size()) };
}

// The core's messages are fragments; a sentence reads better in the window.
QString sentence(QString message)
{
    if (!message.isEmpty()) {
        message[0] = message[0].toUpper();
        if (!message.endsWith(u'.')) {
            message += u'.';
        }
    }
    return message;
}

}

QString formatTime(qint64 frames, bool tenths)
{
    const qint64 unit = tenths ? sampleRate / 10 : sampleRate;
    const qint64 units = (std::max<qint64>(frames, 0) + (tenths ? 0 : unit / 2)) / unit;
    const qint64 seconds = tenths ? units / 10 : units;
    QString time = seconds >= 3600
        ? QStringLiteral("%1:%2:%3").arg(seconds / 3600).arg(seconds / 60 % 60, 2, 10, QLatin1Char('0')).arg(seconds % 60, 2, 10, QLatin1Char('0'))
        : QStringLiteral("%1:%2").arg(seconds / 60).arg(seconds % 60, 2, 10, QLatin1Char('0'));
    if (tenths) {
        time += QStringLiteral(".%1").arg(units % 10);
    }
    return time;
}

MainViewModel::MainViewModel(QObject* parent)
    : QObject(parent)
    , libraryModel_(new LibraryModel(*this))
    , playlistModel_(new PlaylistModel(*this))
    , status_(tr("Opening the library…"))
{
    worker_.setMaxThreadCount(1);
    checker_.setMaxThreadCount(1);
    checkTimer_.setInterval(3000);
    connect(&checkTimer_, &QTimer::timeout, this, &MainViewModel::checkFiles);
    transportTimer_.setInterval(33);
    connect(&transportTimer_, &QTimer::timeout, this, &MainViewModel::readTransport);
    exportTimer_.setInterval(200);
    connect(&exportTimer_, &QTimer::timeout, this, &MainViewModel::pollExport);
}

MainViewModel::~MainViewModel()
{
    checker_.waitForDone();
    worker_.waitForDone();
    if (core_) {
        mix_destroy(core_);
    }
}

QString MainViewModel::applicationVersion()
{
    return text(mix_version());
}

void MainViewModel::start(const QString& dataFolder, bool silent)
{
    const QByteArray data = QDir::toNativeSeparators(dataFolder).toUtf8();
    const QByteArray ffmpeg = QDir::toNativeSeparators(QCoreApplication::applicationDirPath() + QStringLiteral("/ffmpeg")).toUtf8();
    worker_.start([this, data, ffmpeg, silent] {
        MixCore* core = nullptr;
        QString error, warnings;
        if (mix_create(utf8(data), utf8(ffmpeg), silent, &MainViewModel::receive, this, &core) != MIX_OK) {
            error = sentence(text(mix_last_error()));
        } else {
            MixText* raw = nullptr;
            if (mix_load_warnings(core, &raw) == MIX_OK) {
                const native::Text owned(raw);
                warnings = text(mix_text(raw));
            }
        }
        QMetaObject::invokeMethod(this, [this, core, error, warnings] {
            core_ = core;
            if (core && !levelSongs_) {
                mix_set_level_songs(core, 0);
            }
            if (!core) {
                setStatus(tr("The library could not be opened"));
                emit problem(tr("The library could not be opened"), error);
                return;
            }
            setStatus(tr("Ready"));
            readLibrary();
            readProject();
            modified_ = !entries_.empty() || !samples_.empty();
            readTransport();
            if (!warnings.isEmpty()) {
                emit problem(tr("Part of the last mix could not be restored"), sentence(warnings));
            }
            checkTimer_.start();
            emit ready();
        });
    });
}

void MainViewModel::stop()
{
    checkTimer_.stop();
    transportTimer_.stop();
    exportTimer_.stop();
    worker_.start([this, core = std::exchange(core_, nullptr)] {
        if (core) {
            mix_destroy(core);
        }
        QMetaObject::invokeMethod(this, &MainViewModel::stopped);
    });
}

const Track* MainViewModel::track(quint64 id) const
{
    const auto at = trackIndex_.constFind(id);
    return at == trackIndex_.cend() ? nullptr : &tracks_[static_cast<size_t>(*at)];
}

const Entry* MainViewModel::entry(quint64 id) const
{
    const auto at = std::ranges::find(entries_, id, &Entry::id);
    return at == entries_.end() ? nullptr : &*at;
}

const Sample* MainViewModel::sample(quint64 id) const
{
    const auto at = std::ranges::find(samples_, id, &Sample::id);
    return at == samples_.end() ? nullptr : &*at;
}

void MainViewModel::setCurrentEntry(quint64 id)
{
    if (id != currentEntry_ || currentSample_) {
        currentEntry_ = id;
        currentSample_ = 0;
        emit currentChanged();
    }
}

void MainViewModel::setCurrentSample(quint64 id)
{
    if (id != currentSample_ || currentEntry_) {
        currentSample_ = id;
        currentEntry_ = 0;
        emit currentChanged();
    }
}

// ---- Events ----------------------------------------------------------------------------------

void MainViewModel::receive(void* self, const MixEvent* e)
{
    auto* model = static_cast<MainViewModel*>(self);
    Event event { e->kind, e->job, e->track, e->progress, text(e->path), text(e->message) };
    QMetaObject::invokeMethod(model, [model, event = std::move(event)] { model->handle(event); }, Qt::QueuedConnection);
}

void MainViewModel::handle(const Event& event)
{
    if (!core_) {
        return;
    }
    switch (event.kind) {
    case MIX_IMPORT_PROGRESS:
        importProgress_[event.job] = event.progress;
        break;
    case MIX_IMPORT_FAILED:
        importFailures_ << tr("%1: %2").arg(QFileInfo(event.path).fileName(), event.message);
        [[fallthrough]];
    case MIX_IMPORT_FINISHED:
    case MIX_IMPORT_DUPLICATE:
    case MIX_IMPORT_CANCELLED:
        importProgress_.remove(event.job);
        importsAdded_ += event.kind == MIX_IMPORT_FINISHED;
        importsLeft_ = std::max(0, importsLeft_ - 1);
        if (importsLeft_ == 0) {
            setProgress(-1);
            setStatus(tr("Imported %n file(s)", nullptr, importsAdded_)
                + (importsTotal_ > importsAdded_ ? tr(", skipped %n", nullptr, importsTotal_ - importsAdded_) : QString()));
            importsTotal_ = importsAdded_ = 0;
            if (!importFailures_.isEmpty()) {
                emit problem(tr("%n file(s) could not be imported", nullptr, static_cast<int>(importFailures_.size())),
                    importFailures_.join(u'\n'));
                importFailures_.clear();
            }
            return;
        }
        break;
    case MIX_LIBRARY_CHANGED:
        readLibrary();
        readProject();
        return;
    case MIX_PEAKS_READY:
    case MIX_ANALYSIS_UPDATED:
        std::erase_if(beats_, [&](const auto& known) { return known.second.track == event.track; });
        emit waveformsChanged();
        return;
    case MIX_PLAYBACK_STOPPED:
        readTransport();
        if (event.message == QStringLiteral("device")) {
            emit problem(tr("Playback stopped"), tr("The audio device is no longer available. Press Play to use the current default device."));
        }
        return;
    case MIX_SAVE_FAILED:
        emit problem(tr("The mix could not be saved"), sentence(event.message));
        return;
    default:
        return;
    }
    if (importsLeft_ > 0) {
        double done = importsTotal_ - importsLeft_;
        for (const double part : std::as_const(importProgress_)) {
            done += part;
        }
        setProgress(done / importsTotal_);
        setStatus(tr("Importing %1 of %2").arg(importsTotal_ - importsLeft_ + 1).arg(importsTotal_));
    }
}

void MainViewModel::setStatus(const QString& status)
{
    if (status_ != status) {
        status_ = status;
        emit statusChanged();
    }
}

void MainViewModel::setProgress(double progress)
{
    if (progress_ != progress) {
        progress_ = progress;
        emit progressChanged();
    }
}

void MainViewModel::run(const QString& title, std::function<int32_t(MixCore*)> work, std::function<void()> done)
{
    if (!core_) {
        return;
    }
    worker_.start([this, core = core_, title, work = std::move(work), done = std::move(done)] {
        const bool ok = work(core) == MIX_OK;
        const QString error = ok ? QString() : sentence(text(mix_last_error()));
        QMetaObject::invokeMethod(this, [this, ok, error, title, done] {
            if (!core_) {
                return;
            }
            if (!ok) {
                emit problem(title, error);
            } else if (done) {
                done();
            }
        });
    });
}

void MainViewModel::edited(int32_t status)
{
    if (status != MIX_OK) {
        emit problem(tr("The mix was not changed"), sentence(text(mix_last_error())));
    } else {
        setModified(true);
    }
    readProject();
}

void MainViewModel::setModified(bool modified)
{
    if (modified_ != modified) {
        modified_ = modified;
        emit mixPathChanged();
    }
}

// ---- Reading the core ------------------------------------------------------------------------

void MainViewModel::readLibrary()
{
    MixLibrary* raw = nullptr;
    size_t count = 0;
    if (!core_ || mix_library_read(core_, &raw, &count) != MIX_OK) {
        return;
    }
    const native::Library owned(raw);
    std::vector<Track> tracks;
    tracks.reserve(count);
    QHash<quint64, qsizetype> index;
    for (size_t i = 0; i < count; ++i) {
        MixTrack t {};
        if (mix_library_track(raw, i, &t) == MIX_OK) {
            index.insert(t.id, static_cast<qsizetype>(tracks.size()));
            tracks.push_back({ t.id, t.kind == 1, t.length, t.loudness, text(t.title), text(t.artist), text(t.album),
                text(t.format), text(t.path), text(t.file) });
        }
    }
    libraryModel_->reload([&] {
        tracks_ = std::move(tracks);
        trackIndex_ = std::move(index);
    });
    emit libraryChanged();
    checkFiles();
}

void MainViewModel::readProject()
{
    MixProject* raw = nullptr;
    MixProjectInfo info {};
    if (!core_ || mix_project_read(core_, &raw, &info) != MIX_OK) {
        return;
    }
    native::Project project(raw);
    std::vector<Entry> entries;
    entries.reserve(info.entries);
    for (size_t i = 0; i < info.entries; ++i) {
        MixEntry e {};
        if (mix_project_entry(raw, i, &e) != MIX_OK) {
            continue;
        }
        Entry entry;
        entry.id = e.id;
        entry.track = e.track;
        entry.length = e.length;
        std::ranges::copy(e.markers, entry.markers);
        entry.start = e.start;
        entry.end = e.end;
        entry.strip = e.strip;
        entry.gainDb = e.gain_db;
        entry.fadeIn = e.fade_in;
        entry.fadeOut = e.fade_out;
        entry.volume.assign(e.volume, e.volume + e.volume_count);
        entry.beats = e.beats;
        if (const Track* t = track(e.track)) {
            entry.title = t->title;
            entry.artist = t->artist;
        } else {
            entry.title = tr("(missing track)");
        }
        entries.push_back(std::move(entry));
    }
    std::vector<Sample> samples;
    samples.reserve(info.samples);
    for (size_t i = 0; i < info.samples; ++i) {
        MixSample s {};
        if (mix_project_sample(raw, i, &s) == MIX_OK) {
            const Track* t = track(s.track);
            samples.push_back({ s.id, s.track, s.length, s.trim_in, s.trim_out, s.start, s.end, s.row, s.gain_db,
                s.fade_in, s.fade_out, t ? t->title : tr("(missing track)") });
        }
    }
    playlistModel_->reload([&] {
        entries_ = std::move(entries);
        samples_ = std::move(samples);
        project_ = std::move(project);
        length_ = info.length;
        canUndo_ = info.can_undo != 0;
        canRedo_ = info.can_redo != 0;
    });
    std::erase_if(beats_, [this](const auto& known) { return !entry(known.first); });
    const bool gone = (currentEntry_ && !entry(currentEntry_)) || (currentSample_ && !sample(currentSample_));
    if (gone) {
        currentEntry_ = currentSample_ = 0;
    }
    emit projectChanged();
    // The details of the chosen sound may have changed, so its controls are refreshed too.
    emit currentChanged();
    if (!transport_.playing) {
        readTransport();
    }
}

void MainViewModel::readTransport()
{
    MixTransport t {};
    if (!core_ || mix_transport(core_, &t) != MIX_OK) {
        return;
    }
    transport_ = { t.playing != 0, t.position, t.length };
    checkPreview();
    if (transport_.playing != transportTimer_.isActive()) {
        transport_.playing ? transportTimer_.start() : transportTimer_.stop();
    }
    emit transportChanged();
}

QStringList MainViewModel::missingInMix() const
{
    QStringList names;
    if (missing_.isEmpty()) {
        return names;
    }
    const auto add = [&](quint64 id) {
        const Track* t = isMissing(id) ? track(id) : nullptr;
        if (!t) {
            return;
        }
        if (const QString name = tr("%1 (%2)").arg(t->title, t->file); !names.contains(name)) {
            names << name;
        }
    };
    for (const Entry& e : entries_) {
        add(e.track);
    }
    for (const Sample& s : samples_) {
        add(s.track);
    }
    return names;
}

void MainViewModel::checkFiles()
{
    if (!core_ || checking_) {
        return;
    }
    checking_ = true;
    std::vector<std::pair<quint64, QString>> files;
    files.reserve(tracks_.size());
    for (const Track& t : tracks_) {
        files.emplace_back(t.id, t.file);
    }
    checker_.start([this, files = std::move(files)] {
        QSet<quint64> missing;
        for (const auto& [id, file] : files) {
            if (!QFileInfo(file).isFile()) {
                missing.insert(id);
            }
        }
        QMetaObject::invokeMethod(this, [this, missing = std::move(missing)] {
            checking_ = false;
            if (core_ && missing != missing_) {
                missing_ = missing;
                libraryModel_->announceMissing();
                playlistModel_->announceMissing();
                emit missingChanged();
            }
        });
    });
}

// ---- Library ---------------------------------------------------------------------------------

void MainViewModel::importFiles(const QStringList& paths, bool asSamples)
{
    if (!core_ || paths.isEmpty()) {
        return;
    }
    auto files = std::make_shared<QStringList>();
    // Looking into folders reads the disk, so it happens on the worker. The count is announced
    // before the first file can finish, because events queue behind this one.
    run(tr("The files could not be imported"), [this, paths, files, asSamples](MixCore* core) -> int32_t {
        static const QStringList audio { QStringLiteral("*.wav"), QStringLiteral("*.flac"), QStringLiteral("*.mp3"),
            QStringLiteral("*.m4a"), QStringLiteral("*.aac"), QStringLiteral("*.ogg"), QStringLiteral("*.opus"),
            QStringLiteral("*.wma"), QStringLiteral("*.aif"), QStringLiteral("*.aiff"), QStringLiteral("*.ape"),
            QStringLiteral("*.wv"), QStringLiteral("*.alac") };
        for (const QString& path : paths) {
            if (QFileInfo(path).isDir()) {
                QStringList found;
                QDirIterator each(path, audio, QDir::Files, QDirIterator::Subdirectories);
                while (each.hasNext()) {
                    found << each.next();
                }
                found.sort(Qt::CaseInsensitive);
                *files << found;
            } else {
                *files << path;
            }
        }
        if (files->isEmpty()) {
            return MIX_OK;
        }
        QMetaObject::invokeMethod(this, [this, count = static_cast<int>(files->size())] {
            importsLeft_ += count;
            importsTotal_ += count;
            setProgress(static_cast<double>(importsTotal_ - importsLeft_) / importsTotal_);
            setStatus(tr("Importing %1 of %2").arg(importsTotal_ - importsLeft_ + 1).arg(importsTotal_));
        });
        QList<QByteArray> bytes;
        std::vector<MixStr> views;
        for (const QString& path : std::as_const(*files)) {
            bytes.append(QDir::toNativeSeparators(path).toUtf8());
        }
        for (const QByteArray& path : std::as_const(bytes)) {
            views.push_back(utf8(path));
        }
        const int32_t status = mix_import(core, views.data(), views.size(), asSamples ? 1 : 0);
        if (status != MIX_OK) {
            QMetaObject::invokeMethod(this, [this, count = static_cast<int>(files->size())] {
                importsLeft_ -= count;
                importsTotal_ -= count;
                setProgress(-1);
            });
        }
        return status;
    }, [this, files] {
        if (files->isEmpty()) {
            setStatus(tr("No audio files were found"));
        }
    });
}

void MainViewModel::cancelImports()
{
    if (core_) {
        mix_cancel_imports(core_);
    }
}

void MainViewModel::removeFromLibrary(const QList<quint64>& tracks)
{
    if (tracks.isEmpty()) {
        return;
    }
    run(tr("Nothing was removed from the library"), [tracks](MixCore* core) {
        return mix_remove_tracks(core, tracks.constData(), static_cast<size_t>(tracks.size()));
    }, [this, count = tracks.size()] {
        setStatus(tr("Removed %n item(s) from the library. The files were not deleted.", nullptr, static_cast<int>(count)));
        readLibrary();
        readProject();
    });
}

// ---- The mix ---------------------------------------------------------------------------------

void MainViewModel::addToMix(const QList<quint64>& tracks, int at)
{
    QList<quint64> songs;
    std::ranges::copy_if(tracks, std::back_inserter(songs), [this](quint64 id) {
        const Track* t = track(id);
        return t && !t->sample;
    });
    if (songs.isEmpty()) {
        return;
    }
    const size_t row = at < 0 ? entries_.size() : static_cast<size_t>(at);
    auto first = std::make_shared<uint64_t>(0);
    run(tr("The songs could not be added"), [songs, row, first](MixCore* core) {
        return mix_insert(core, row, songs.constData(), static_cast<size_t>(songs.size()), first.get());
    }, [this, first] {
        setModified(true);
        readProject();
        setCurrentEntry(*first);
    });
}

void MainViewModel::removeFromMix(const QList<quint64>& entries)
{
    if (core_ && !entries.isEmpty()) {
        edited(mix_remove(core_, entries.constData(), static_cast<size_t>(entries.size())));
    }
}

void MainViewModel::moveEntries(const QList<quint64>& entries, int to)
{
    QList<quint64> order;
    QList<quint64> moving;
    qsizetype insertAt = -1;
    for (size_t i = 0; i <= entries_.size(); ++i) {
        if (static_cast<int>(i) == to) {
            insertAt = order.size();
        }
        if (i < entries_.size()) {
            (entries.contains(entries_[i].id) ? moving : order).append(entries_[i].id);
        }
    }
    if (!core_ || moving.isEmpty() || insertAt < 0) {
        return;
    }
    for (const quint64 id : std::as_const(moving)) {
        order.insert(insertAt++, id);
    }
    edited(mix_reorder(core_, order.constData(), static_cast<size_t>(order.size())));
}

void MainViewModel::setMarker(quint64 entry, Marker marker, qint64 local)
{
    int64_t applied = 0;
    if (core_) {
        edited(mix_set_marker(core_, entry, static_cast<int32_t>(marker), local, &applied));
    }
}

void MainViewModel::setGain(quint64 entry, double db)
{
    if (core_) {
        edited(mix_set_gain(core_, entry, std::clamp(db, -24.0, 12.0)));
    }
}

void MainViewModel::setFade(quint64 entry, bool fadeIn, const Fade& fade)
{
    if (core_) {
        edited(mix_set_fade(core_, entry, fadeIn, &fade));
    }
}

void MainViewModel::setFadeShape(quint64 entry, bool fadeIn, int shape)
{
    Fade fade {};
    if (core_ && mix_default_fade(fadeIn, shape, &fade) == MIX_OK) {
        setFade(entry, fadeIn, fade);
    }
}

void MainViewModel::setVolume(quint64 entry, const std::vector<VolumePoint>& points)
{
    if (core_) {
        edited(mix_set_volume(core_, entry, points.data(), points.size()));
    }
}

const BeatGrid* MainViewModel::beats(quint64 id) const
{
    const auto at = std::ranges::find(entries_, id, &Entry::id);
    if (!core_ || !project_ || at == entries_.end()) {
        return nullptr;
    }
    const BeatSettings& now = at->beats;
    const auto known = beats_.find(id);
    if (known != beats_.end()) {
        const BeatSettings& then = known->second.settings;
        if (then.bpm == now.bpm && then.scale == now.scale && then.anchor == now.anchor && then.bar == now.bar) {
            return known->second.grid.get();
        }
    }
    MixBeats* raw = nullptr;
    const int64_t* places = nullptr;
    size_t count = 0, firstBar = 0;
    double bpm = 0;
    std::unique_ptr<BeatGrid> grid;
    if (mix_beats_read(core_, project_.get(), static_cast<size_t>(at - entries_.begin()), &raw, &places, &count, &firstBar, &bpm)
        == MIX_OK) {
        const native::Beats owned(raw);
        grid = std::make_unique<BeatGrid>(
            std::vector<qint64>(places, places + count), static_cast<qsizetype>(firstBar), now.bar, bpm);
    }
    return (beats_[id] = { at->track, now, std::move(grid) }).grid.get();
}

void MainViewModel::setBeats(quint64 entry, const BeatSettings& settings)
{
    if (core_) {
        edited(mix_set_beats(core_, entry, &settings));
    }
}

void MainViewModel::setSteady(quint64 id, bool steady)
{
    const Entry* e = entry(id);
    if (!e || steady == (e->beats.bpm > 0)) {
        return;
    }
    const BeatGrid* grid = beats(id);
    BeatSettings settings = e->beats;
    settings.bpm = !steady ? 0 : grid && !grid->isEmpty() ? std::round(grid->bpm() * 100) / 100 : 120;
    setBeats(id, settings);
}

void MainViewModel::setTempo(quint64 id, double bpm)
{
    if (const Entry* e = entry(id)) {
        BeatSettings settings = e->beats;
        settings.bpm = std::clamp(bpm, 20.0, 400.0);
        setBeats(id, settings);
    }
}

void MainViewModel::scaleTempo(quint64 id, bool twice)
{
    const Entry* e = entry(id);
    if (!e) {
        return;
    }
    BeatSettings settings = e->beats;
    if (settings.bpm > 0) {
        settings.bpm = std::clamp(settings.bpm * (twice ? 2 : 0.5), 20.0, 400.0);
    } else {
        settings.scale = std::clamp(settings.scale + (twice ? 1 : -1), -2, 2);
    }
    setBeats(id, settings);
}

void MainViewModel::setBarStart(quint64 id, qint64 local)
{
    if (const Entry* e = entry(id)) {
        BeatSettings settings = e->beats;
        settings.anchor = std::clamp<qint64>(local, 0, e->length);
        setBeats(id, settings);
    }
}

void MainViewModel::setBeatsInBar(quint64 id, int count)
{
    if (const Entry* e = entry(id)) {
        BeatSettings settings = e->beats;
        settings.bar = std::clamp(count, 1, 16);
        setBeats(id, settings);
    }
}

void MainViewModel::addSample(quint64 track, qint64 at)
{
    uint64_t id = 0;
    if (!core_) {
        return;
    }
    const int32_t status = mix_add_sample(core_, track, at, &id);
    edited(status);
    if (status == MIX_OK) {
        setCurrentSample(id);
    }
}

void MainViewModel::moveSample(quint64 sample, qint64 at)
{
    if (core_) {
        edited(mix_move_sample(core_, sample, at));
    }
}

void MainViewModel::trimSample(quint64 sample, qint64 trimIn, qint64 trimOut)
{
    if (core_) {
        edited(mix_trim_sample(core_, sample, trimIn, trimOut));
    }
}

void MainViewModel::setSample(quint64 sample, double gainDb, qint64 fadeIn, qint64 fadeOut)
{
    if (core_) {
        edited(mix_set_sample(core_, sample, std::clamp(gainDb, -24.0, 12.0), fadeIn, fadeOut));
    }
}

void MainViewModel::removeSample(quint64 sample)
{
    if (core_) {
        edited(mix_remove_sample(core_, sample));
    }
}

void MainViewModel::beginGesture()
{
    if (core_) {
        edited(mix_begin_gesture(core_));
    }
}

void MainViewModel::endGesture(bool commit)
{
    if (core_) {
        edited(mix_end_gesture(core_, commit));
    }
}

void MainViewModel::undo()
{
    if (core_) {
        edited(mix_undo(core_));
    }
}

void MainViewModel::redo()
{
    if (core_) {
        edited(mix_redo(core_));
    }
}

void MainViewModel::setLevelSongs(bool on)
{
    if (levelSongs_ != on) {
        levelSongs_ = on;
        if (core_) {
            mix_set_level_songs(core_, on);
        }
        emit waveformsChanged();
    }
}

QStringList MainViewModel::fadeShapeNames()
{
    return { tr("Straight"), tr("Equal power"), tr("S-curve"), tr("Exponential") };
}

int MainViewModel::fadeShape(bool fadeIn, const Fade& fade)
{
    Fade plain {};
    if (mix_default_fade(fadeIn, fade.shape, &plain) != MIX_OK || !std::ranges::equal(plain.u, fade.u)
        || !std::ranges::equal(plain.gain, fade.gain)) {
        return -1;
    }
    return fade.shape;
}

void MainViewModel::newMix()
{
    run(tr("A new mix could not be started"), &mix_new_project, [this] {
        mixPath_.clear();
        modified_ = false;
        readProject();
        emit mixPathChanged();
    });
}

void MainViewModel::openMix(const QString& path)
{
    auto warnings = std::make_shared<QString>();
    run(tr("The mix could not be opened"), [bytes = QDir::toNativeSeparators(path).toUtf8(), warnings](MixCore* core) {
        MixText* raw = nullptr;
        const int32_t status = mix_open_project(core, utf8(bytes), &raw);
        const native::Text owned(raw);
        *warnings = text(mix_text(raw));
        return status;
    }, [this, path, warnings] {
        mixPath_ = path;
        modified_ = false;
        readProject();
        setStatus(tr("Opened %1").arg(QFileInfo(path).fileName()));
        emit mixPathChanged();
        if (!warnings->isEmpty()) {
            emit problem(tr("Part of the mix could not be opened"), sentence(*warnings));
        }
    });
}

void MainViewModel::saveMix(const QString& path)
{
    run(tr("The mix could not be saved"), [bytes = QDir::toNativeSeparators(path).toUtf8()](MixCore* core) {
        return mix_save_project(core, utf8(bytes));
    }, [this, path] {
        mixPath_ = path;
        modified_ = false;
        setStatus(tr("Saved %1").arg(QFileInfo(path).fileName()));
        emit mixPathChanged();
    });
}

// ---- Playback --------------------------------------------------------------------------------

void MainViewModel::play(qint64 from)
{
    if (!entries_.empty()) {
        run(tr("Playback could not start"), [from](MixCore* core) { return mix_play(core, from); }, [this] {
            previewEntry_ = 0;
            readTransport();
        });
    }
}

void MainViewModel::pause()
{
    run(tr("Playback could not stop"), &mix_stop, [this] { readTransport(); });
}

void MainViewModel::seek(qint64 frame)
{
    if (core_) {
        previewEntry_ = 0; // playback goes on from the new place
        mix_seek(core_, std::max<qint64>(frame, 0));
        readTransport();
    }
}

qsizetype MainViewModel::currentSegue() const
{
    const auto count = static_cast<qsizetype>(entries_.size());
    if (count < 2) {
        return 0;
    }
    const auto chosen = std::ranges::find(entries_, currentEntry_, &Entry::id);
    if (chosen != entries_.end()) {
        return std::max<qsizetype>(1, chosen - entries_.begin());
    }
    const auto before = std::ranges::find_if(entries_, [this](const Entry& e) { return e.end > transport_.position; });
    return std::clamp<qsizetype>(before - entries_.begin() + 1, 1, count - 1);
}

void MainViewModel::previewSegue(qsizetype row)
{
    if (row < 1 || row >= static_cast<qsizetype>(entries_.size())) {
        return;
    }
    const Entry& before = entries_[static_cast<size_t>(row - 1)];
    const Entry& after = entries_[static_cast<size_t>(row)];
    const qint64 from = std::max<qint64>(0, after.start - previewMargin_);
    const QString about = tr("Segue %1 of %2: %3 into %4").arg(row).arg(entries_.size() - 1).arg(before.title, after.title);
    run(tr("Playback could not start"), [from](MixCore* core) {
        // Stopped first, so that the old position is never taken for the end of the preview.
        const int32_t status = mix_stop(core);
        return status == MIX_OK ? mix_play(core, from) : status;
    }, [this, about, id = after.id] {
        previewEntry_ = id;
        setStatus(about);
        readTransport();
    });
}

void MainViewModel::checkPreview()
{
    if (!previewEntry_) {
        return;
    }
    if (!transport_.playing) {
        previewEntry_ = 0;
        return;
    }
    const auto after = std::ranges::find(entries_, previewEntry_, &Entry::id);
    const bool gone = after == entries_.end() || after == entries_.begin();
    if (!gone && transport_.position < (after - 1)->end + previewMargin_) {
        return;
    }
    const qint64 rest = gone ? transport_.position : after->toMix(after->marker(Marker::intro));
    previewEntry_ = 0;
    run(tr("Playback could not stop"), [rest](MixCore* core) {
        const int32_t status = mix_stop(core);
        return status == MIX_OK ? mix_seek(core, rest) : status;
    }, [this] { readTransport(); });
}

// ---- Export ----------------------------------------------------------------------------------

QString MainViewModel::tracklist() const
{
    MixText* raw = nullptr;
    if (!core_ || mix_tracklist(core_, 0, &raw) != MIX_OK) {
        return {};
    }
    const native::Text owned(raw);
    return text(mix_text(raw));
}

void MainViewModel::exportMix(const QString& path)
{
    exportPath_ = path;
    run(tr("The mix could not be exported"), [bytes = QDir::toNativeSeparators(path).toUtf8()](MixCore* core) {
        return mix_export_start(core, utf8(bytes), 0);
    }, [this] {
        exportTimer_.start();
        pollExport();
    });
}

void MainViewModel::cancelExport()
{
    if (core_) {
        mix_export_cancel(core_);
    }
}

void MainViewModel::pollExport()
{
    MixExport e {};
    MixText* raw = nullptr;
    if (!core_ || mix_export_status(core_, &e, &raw) != MIX_OK) {
        return;
    }
    const native::Text owned(raw);
    const QString message = text(mix_text(raw));
    const QString name = QFileInfo(exportPath_).fileName();
    const auto finish = [this](const QString& status) {
        exportTimer_.stop();
        setProgress(-1);
        setStatus(status);
        emit progressChanged();
    };
    switch (e.phase) {
    case MIX_EXPORT_ANALYZING:
    case MIX_EXPORT_ENCODING:
    case MIX_EXPORT_VERIFYING: {
        const int step = e.phase - MIX_EXPORT_ANALYZING;
        static constexpr double before[] = { 0, 0.35, 0.85 };
        static constexpr double share[] = { 0.35, 0.5, 0.15 };
        const QString phases[] = { tr("measuring"), tr("writing"), tr("checking") };
        setProgress(before[step] + share[step] * e.progress);
        setStatus(tr("Exporting %1: %2").arg(name, phases[step]));
        break;
    }
    case MIX_EXPORT_COMPLETED:
        finish(tr("Exported %1. Peak %2 dBTP, whole mix lowered %3 dB.").arg(name).arg(e.true_peak, 0, 'f', 1).arg(e.reduction_db, 0, 'f', 1));
        if (!message.isEmpty()) {
            emit problem(tr("The mix was exported, but a file beside it was not"), sentence(message));
        }
        break;
    case MIX_EXPORT_CANCELLED:
        finish(tr("Export cancelled"));
        break;
    case MIX_EXPORT_FAILED:
        finish(tr("Export failed"));
        emit problem(tr("The mix could not be exported"), sentence(message));
        break;
    case MIX_EXPORT_CANCELLING:
        setStatus(tr("Cancelling the export"));
        break;
    case MIX_EXPORT_IDLE:
        exportTimer_.stop();
        break;
    default:
        break;
    }
}

void MainViewModel::draw(bool sample, qsizetype index, double first, double framesPerColumn, std::span<float> lows,
    std::span<float> highs, std::span<float> gains) const
{
    Q_ASSERT(lows.size() == highs.size() && lows.size() == gains.size());
    if (!core_ || !project_
        || mix_draw(core_, project_.get(), sample, static_cast<size_t>(index), first, framesPerColumn, lows.size(),
               lows.data(), highs.data(), gains.data())
            == MIX_FAILED) {
        std::ranges::fill(lows, 0.0F);
        std::ranges::fill(highs, 0.0F);
        std::ranges::fill(gains, 1.0F);
    }
}

}
