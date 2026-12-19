#include "../support/session.hpp"

#include <mix2do/main_view_model.hpp>
#include <mix2do/models.hpp>
#include <mix2do/version.hpp>

#include <catch2/catch_approx.hpp>
#include <catch2/catch_session.hpp>
#include <catch2/catch_test_macros.hpp>

#include <QCoreApplication>
#include <QDir>
#include <QFile>
#include <QFileInfo>

#include <algorithm>
#include <cmath>

using namespace mix2do;

TEST_CASE("the view model reports the release version")
{
    CHECK(MainViewModel::applicationVersion().toStdString() == version());
}

TEST_CASE("times read as clock times")
{
    CHECK(formatTime(0) == QStringLiteral("0:00"));
    CHECK(formatTime(75 * sampleRate) == QStringLiteral("1:15"));
    CHECK(formatTime(3723 * sampleRate + sampleRate / 2, true) == QStringLiteral("1:02:03.5"));
}

TEST_CASE("a segue preview plays the overlap of two songs and stops where they meet")
{
    Session s;
    s.addSongs(3);
    MainViewModel& m = s.model;
    m.setPreviewMargin(sampleRate / 2);
    const Entry first = m.entries()[0], second = m.entries()[1];
    const qint64 meet = second.toMix(second.marker(Marker::intro));

    // The segue into the chosen song, or out of the first one.
    m.setCurrentEntry(first.id);
    CHECK(m.currentSegue() == 1);
    m.setCurrentEntry(m.entries()[2].id);
    CHECK(m.currentSegue() == 2);
    // With no song chosen, the next one at the cursor.
    m.setCurrentEntry(0);
    CHECK(m.currentSegue() == 1);
    m.seek(m.mixLength());
    CHECK(m.currentSegue() == 2);

    // Started from a place after its end, which must not stop it at once.
    m.previewSegue(1);
    REQUIRE(waitFor([&] { return m.previewing(); }));
    CHECK(m.transport().playing);
    CHECK(m.transport().position < second.start);
    CHECK(m.transport().position >= second.start - sampleRate / 2);
    qint64 furthest = 0;
    REQUIRE(waitFor([&] {
        furthest = std::max(furthest, m.transport().position);
        return !m.transport().playing;
    }));
    CHECK_FALSE(m.previewing());
    CHECK(furthest >= first.end);
    CHECK(m.transport().position == meet);

    // Ordinary playback from the same place does not stop there.
    m.play(first.end);
    REQUIRE(waitFor([&] { return m.transport().playing && m.transport().position > first.end + sampleRate; }));
    CHECK_FALSE(m.previewing());
    m.pause();
    REQUIRE(waitFor([&] { return !m.transport().playing; }));

    // Seeking out of a preview carries on playing.
    m.previewSegue(2);
    REQUIRE(waitFor([&] { return m.previewing(); }));
    m.seek(0);
    CHECK_FALSE(m.previewing());
    CHECK(m.transport().playing);
    m.pause();
    REQUIRE(waitFor([&] { return !m.transport().playing; }));

    // There is none before the first song or after the last.
    m.previewSegue(0);
    m.previewSegue(3);
    CHECK_FALSE(m.previewing());
    CHECK(s.problems.isEmpty());
}

TEST_CASE("a song's beats are found, and can be changed and undone")
{
    Session s;
    s.addFiles({ drums(s.folder.filePath(QStringLiteral("drums.wav")), 20), tone(s.folder.filePath(QStringLiteral("tone.wav")), 48'000, 20) });
    MainViewModel& m = s.model;
    const auto titled = [&](const QString& title) { return std::ranges::find(m.entries(), title, &Entry::title)->id; };
    const quint64 song = titled(QStringLiteral("drums")), held = titled(QStringLiteral("tone"));
    REQUIRE(waitFor([&] { return m.beats(song) && m.beats(held); }));
    CHECK(m.beats(held)->isEmpty());

    const BeatGrid* grid = m.beats(song);
    CHECK(grid->bpm() == Catch::Approx(120).margin(0.1));
    for (int beat = 4; beat < 36; ++beat) {
        const qint64 drum = sampleRate / 2 * (beat + 1);
        CHECK(std::abs(grid->snap(drum + sampleRate / 10, BeatStep::quarter) - drum) < sampleRate / 100);
    }
    CHECK(m.beats(song) == grid); // kept, not made again

    m.scaleTempo(song, false);
    CHECK(m.beats(song)->bpm() == Catch::Approx(60).margin(0.1));
    m.undo();
    CHECK(m.beats(song)->bpm() == Catch::Approx(120).margin(0.1));

    m.setSteady(song, true);
    CHECK(m.entry(song)->beats.bpm == Catch::Approx(120).margin(0.1));
    m.setTempo(song, 90);
    m.setBeatsInBar(song, 3);
    m.setBarStart(song, 5 * sampleRate);
    grid = m.beats(song);
    CHECK(grid->snap(5 * sampleRate + 9000, BeatStep::bar) == 5 * sampleRate);
    CHECK(grid->next(5 * sampleRate, BeatStep::bar, true) == 7 * sampleRate);
    m.setSteady(song, false);
    CHECK(m.beats(song)->bpm() == Catch::Approx(120).margin(0.1));
    CHECK(m.beats(song)->beatsInBar() == 3);

    // A tempo can be given to a song in which no beat was found.
    m.setTempo(held, 100);
    CHECK(m.beats(held)->bpm() == 100);
    CHECK(s.problems.isEmpty());
}

TEST_CASE("songs go from files to a mix that is edited, undone and saved")
{
    Session s;
    s.addSongs(3);
    MainViewModel& m = s.model;
    CHECK(s.problems.isEmpty());
    CHECK(m.isModified());

    // Each song's intro plays at the outro of the one before.
    const auto joined = [&] {
        for (size_t i = 1; i < m.entries().size(); ++i) {
            const Entry &a = m.entries()[i - 1], &b = m.entries()[i];
            if (a.toMix(a.marker(Marker::outro)) != b.toMix(b.marker(Marker::intro))) {
                return false;
            }
        }
        return true;
    };
    CHECK(joined());

    const quint64 first = m.entries()[0].id;
    const quint64 second = m.entries()[1].id;
    const qint64 startingIntro = m.entry(second)->marker(Marker::intro);
    const qint64 startingOutro = m.entry(first)->marker(Marker::outro);
    REQUIRE(startingIntro != 3 * sampleRate);
    REQUIRE(startingOutro != 15 * sampleRate);
    m.setMarker(first, Marker::outro, 15 * sampleRate);
    m.setMarker(second, Marker::intro, 3 * sampleRate);
    CHECK(m.entry(second)->marker(Marker::intro) == 3 * sampleRate);
    CHECK(m.entry(second)->toMix(3 * sampleRate) == m.entry(first)->toMix(15 * sampleRate));
    CHECK(joined());

    // A drag is one undo step.
    m.beginGesture();
    m.setVolume(second, { { 5 * sampleRate, 1.0 }, { 8 * sampleRate, 0.4 } });
    m.setVolume(second, { { 5 * sampleRate, 1.0 }, { 8 * sampleRate, 0.25 } });
    m.endGesture(true);
    CHECK(m.entry(second)->volume.size() == 2);
    m.undo();
    CHECK(m.entry(second)->volume.empty());
    m.redo();
    CHECK(m.entry(second)->volume.back().gain == Catch::Approx(0.25));

    // A move puts the intros and outros that meet a new song back where they started, and undo
    // brings them back. Volume lines stay.
    m.moveEntries({ second }, 0);
    CHECK(m.entries()[0].id == second);
    CHECK(m.entries()[0].marker(Marker::intro) == startingIntro);
    CHECK(m.entry(first)->marker(Marker::outro) == startingOutro);
    CHECK(m.entries()[0].volume.size() == 2);
    CHECK(joined());
    m.undo();
    CHECK(m.entry(second)->marker(Marker::intro) == 3 * sampleRate);
    CHECK(m.entry(first)->marker(Marker::outro) == 15 * sampleRate);
    m.redo();

    CHECK(MainViewModel::fadeShape(true, m.entry(second)->fadeIn) == 1);
    m.setFadeShape(second, true, 2);
    CHECK(MainViewModel::fadeShape(true, m.entry(second)->fadeIn) == 2);
    Fade bent = m.entry(second)->fadeIn;
    bent.gain[1] = 0.9;
    m.setFade(second, true, bent);
    CHECK(MainViewModel::fadeShape(true, m.entry(second)->fadeIn) == -1);

    const QString file = s.folder.filePath(QStringLiteral("mix.mix2do"));
    m.saveMix(file);
    REQUIRE(waitFor([&] { return m.mixPath() == file; }));
    CHECK_FALSE(m.isModified());
    m.newMix();
    REQUIRE(waitFor([&] { return m.entries().empty(); }));
    m.openMix(file);
    REQUIRE(waitFor([&] { return m.entries().size() == 3; }));
    CHECK(m.entries()[0].volume.size() == 2);
    CHECK(m.tracklist().count(u'\n') >= 2);
    CHECK(s.problems.isEmpty());
}

TEST_CASE("leveling can be turned off, and the waveform shows it")
{
    Session s;
    s.addSongs(1);
    MainViewModel& m = s.model;
    std::vector<float> lows(8), highs(8), gains(8);
    const auto peak = [&] {
        m.draw(false, 0, 5.0 * sampleRate, 9600, lows, highs, gains);
        return static_cast<double>(*std::ranges::max_element(highs));
    };
    REQUIRE(waitFor([&] { return peak() > 0; }));
    const double leveled = peak();
    m.setLevelSongs(false);
    CHECK(peak() == Catch::Approx(3000.0 / 32768).margin(0.002));
    // A stereo sine's loudness in LUFS is its peak in dBFS, near enough at 440 Hz.
    CHECK(leveled == Catch::Approx(std::pow(10, -16.0 / 20)).margin(0.02));
    m.setLevelSongs(true);
    CHECK(peak() == Catch::Approx(leveled));
}

TEST_CASE("samples are placed, trimmed and removed")
{
    Session s;
    s.addSongs(2);
    MainViewModel& m = s.model;
    m.importFiles({ tone(s.folder.filePath(QStringLiteral("hit.wav")), 44'100, 4) }, true);
    REQUIRE(waitFor([&] { return m.tracks().size() == 3 && !m.importing(); }));
    const auto hit = std::ranges::find_if(m.tracks(), [](const Track& t) { return t.sample; });
    REQUIRE(hit != m.tracks().end());
    m.addSample(hit->id, 6 * sampleRate);
    REQUIRE(m.samples().size() == 1);
    const quint64 id = m.samples()[0].id;
    CHECK(m.currentSample() == id);
    CHECK(m.samples()[0].start == 6 * sampleRate);
    m.trimSample(id, sampleRate, 3 * sampleRate);
    CHECK(m.samples()[0].end - m.samples()[0].start == 2 * sampleRate);
    m.setSample(id, -3, sampleRate / 10, sampleRate / 5);
    CHECK(m.samples()[0].gainDb == Catch::Approx(-3));
    m.removeSample(id);
    CHECK(m.samples().empty());
    CHECK(s.problems.isEmpty());
}

TEST_CASE("a folder is imported with everything in it")
{
    Session s;
    QDir(s.folder.path()).mkpath(QStringLiteral("album/disc 2"));
    tone(s.folder.filePath(QStringLiteral("album/a.wav")), 48'000, 2);
    tone(s.folder.filePath(QStringLiteral("album/disc 2/b.wav")), 96'000, 3);
    s.model.importFiles({ s.folder.filePath(QStringLiteral("album")) });
    CHECK(waitFor([&] { return s.model.tracks().size() == 2 && !s.model.importing(); }));
    CHECK(s.problems.isEmpty());

    // A song that is in no mix can leave the library; its file stays.
    const Track gone = s.model.tracks()[0];
    s.model.removeFromLibrary({ gone.id });
    CHECK(waitFor([&] { return s.model.tracks().size() == 1; }));
    CHECK(QFile::exists(gone.path));
}

TEST_CASE("a song whose file is gone is marked until the file is found again")
{
    Session s;
    s.addSongs(2);
    MainViewModel& m = s.model;
    const Track song = *m.track(m.entries()[1].track);
    CHECK(m.missingInMix().isEmpty());

    const QString moved = s.folder.filePath(QStringLiteral("moved.wav"));
    REQUIRE(QFile::rename(song.path, moved));
    REQUIRE(waitFor([&] { return m.isMissing(song.id); }));
    CHECK_FALSE(m.isMissing(m.entries()[0].track));
    REQUIRE(m.missingInMix().size() == 1);
    CHECK(m.missingInMix()[0].contains(song.title));
    const QModelIndex title = m.playlist()->index(1, PlaylistModel::title);
    CHECK(title.data(missingRole).toBool());
    CHECK(title.data(Qt::ToolTipRole).toString().contains(QFileInfo(song.path).fileName()));
    CHECK_FALSE(m.playlist()->index(0, PlaylistModel::title).data(missingRole).toBool());

    // Imported from its new place it is the same song, still in the mix.
    m.importFiles({ moved });
    REQUIRE(waitFor([&] { return !m.isMissing(song.id); }));
    CHECK(m.missingInMix().isEmpty());
    CHECK(QFileInfo(m.track(song.id)->path) == QFileInfo(moved));
    CHECK(m.entries().size() == 2);
    CHECK(s.problems.isEmpty());
}

TEST_CASE("a file that is not audio is reported")
{
    Session s;
    QFile file(s.folder.filePath(QStringLiteral("notes.wav")));
    REQUIRE(file.open(QIODevice::WriteOnly));
    file.write("not audio");
    file.close();
    s.model.importFiles({ file.fileName() });
    CHECK(waitFor([&] { return s.problems.size() == 1; }));
    CHECK_FALSE(s.model.importing());
}

int main(int argc, char* argv[])
{
    QCoreApplication app(argc, argv);
    return Catch::Session().run(argc, argv);
}
