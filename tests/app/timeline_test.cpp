#include "../support/session.hpp"
#include "timeline_view.hpp"

#include <catch2/catch_approx.hpp>
#include <catch2/catch_session.hpp>
#include <catch2/catch_test_macros.hpp>

#include <titania/theme.hpp>

#include <QApplication>
#include <QScrollBar>
#include <QTest>

using namespace mix2do;
using ui::TimelineView;

namespace {

// Sends the mouse the way a hand does: press, a few moves, release.
void drag(QWidget& view, QPoint from, QPoint to, bool release = true, Qt::KeyboardModifiers keys = {})
{
    QTest::mouseMove(&view, from);
    QTest::mousePress(&view, Qt::LeftButton, keys, from);
    for (int step = 1; step <= 4; ++step) {
        const QPoint at = from + (to - from) * step / 4;
        QMouseEvent move(QEvent::MouseMove, at, view.mapToGlobal(at), Qt::NoButton, Qt::LeftButton, keys);
        QApplication::sendEvent(&view, &move);
    }
    if (release) {
        QTest::mouseRelease(&view, Qt::LeftButton, keys, to);
    }
}

// Two songs of 20 s and 21 s on a view 1000 pixels wide that shows the whole mix.
struct Bench : Session {
    TimelineView view { model };

    Bench()
    {
        view.resize(1000, 400);
        view.show();
        addSongs(2);
        model.setMarker(model.entries()[0].id, Marker::outro, 12 * sampleRate);
        model.setMarker(model.entries()[1].id, Marker::intro, 4 * sampleRate);
        view.showWholeMix();
    }
    [[nodiscard]] double framesPerPixel() const { return static_cast<double>(model.mixLength()) * 1.05 / view.width(); }
    [[nodiscard]] int x(qint64 frame) const { return qRound(static_cast<double>(frame) / framesPerPixel()); }
};

constexpr int firstUpper = 60;
constexpr int firstLower = 160;

}

TEST_CASE("dragging the outro moves the next song and nothing else")
{
    Bench b;
    const Entry before = b.model.entries()[0];
    const qint64 nextStart = b.model.entries()[1].start;
    const int from = b.x(before.toMix(before.marker(Marker::outro)));
    const double perPixel = b.framesPerPixel();
    drag(b.view, { from, firstUpper }, { from + 60, firstUpper });

    const Entry& after = b.model.entries()[0];
    const auto moved = static_cast<double>(after.marker(Marker::outro) - before.marker(Marker::outro));
    CHECK(moved == Catch::Approx(60 * perPixel).margin(2 * perPixel));
    CHECK(static_cast<double>(b.model.entries()[1].start - nextStart) == Catch::Approx(moved));
    CHECK(after.start == before.start);
    CHECK(after.marker(Marker::in) == before.marker(Marker::in));

    b.model.undo();
    CHECK(b.model.entries()[0].marker(Marker::outro) == before.marker(Marker::outro));
}

TEST_CASE("the ends are trimmed in the lower half, and Escape takes a drag back")
{
    Bench b;
    const Entry before = b.model.entries()[0];
    const int end = b.x(before.end);
    drag(b.view, { end, firstLower }, { end - 40, firstLower });
    CHECK(b.model.entries()[0].marker(Marker::out) < before.marker(Marker::out));
    CHECK(b.model.entries()[0].marker(Marker::outro) == before.marker(Marker::outro));
    b.model.undo();

    drag(b.view, { end, firstLower }, { end - 40, firstLower }, false);
    QTest::keyClick(&b.view, Qt::Key_Escape);
    CHECK(b.model.entries()[0].marker(Marker::out) == before.marker(Marker::out));
}

TEST_CASE("a song cannot be dragged along the timeline")
{
    Bench b;
    const qint64 start = b.model.entries()[1].start;
    const int middle = b.x((b.model.entries()[1].start + b.model.entries()[1].end) / 2);
    drag(b.view, { middle, 250 }, { middle + 100, 250 });
    CHECK(b.model.entries()[1].start == start);
    CHECK(b.model.currentEntry() == b.model.entries()[1].id);
}

TEST_CASE("a double-click adds a volume point that can be dragged and removed")
{
    Bench b;
    const int x = b.x(6 * sampleRate);
    QTest::mouseMove(&b.view, { x, 150 });
    QTest::mouseDClick(&b.view, Qt::LeftButton, {}, { x, 150 });
    QTest::mouseRelease(&b.view, Qt::LeftButton, {}, { x, 150 });
    REQUIRE(b.model.entries()[0].volume.size() == 1);
    const double gain = b.model.entries()[0].volume[0].gain;
    CHECK(gain < 1);
    CHECK(b.view.hasVolumePoint());

    drag(b.view, { x, 150 }, { x, 180 });
    REQUIRE(b.model.entries()[0].volume.size() == 1);
    CHECK(b.model.entries()[0].volume[0].gain < gain);
    b.view.removeVolumePoint();
    CHECK(b.model.entries()[0].volume.empty());
}

TEST_CASE("a click puts the cursor there, and the whole mix does not scroll")
{
    Bench b;
    const int x = b.x(6 * sampleRate);
    QTest::mouseClick(&b.view, Qt::LeftButton, {}, { x, 150 });
    const qint64 cursor = b.model.transport().position;
    CHECK(static_cast<double>(cursor) == Catch::Approx(6.0 * sampleRate).margin(b.framesPerPixel()));
    const auto* bar = b.view.findChild<QScrollBar*>();
    REQUIRE(bar);
    CHECK(bar->maximum() == 0);
    for (int i = 0; i < 4; ++i) {
        b.view.zoomIn();
    }
    CHECK(bar->maximum() > 0);
    CHECK(b.model.transport().position == cursor);
}

TEST_CASE("the intro is set where the cursor is, and the cursor stays in the music")
{
    Bench b;
    const quint64 second = b.model.entries()[1].id;
    b.model.setCurrentEntry(second);
    b.model.seek(b.model.entry(second)->toMix(6 * sampleRate));
    REQUIRE(b.view.cursorInCurrent() == 6 * sampleRate);
    b.view.markAtCursor(Marker::intro);
    CHECK(b.model.entry(second)->marker(Marker::intro) == 6 * sampleRate);
    CHECK(b.view.cursorInCurrent() == 6 * sampleRate);
    b.view.nudge(sampleRate / 100);
    CHECK(b.model.entry(second)->marker(Marker::intro) == 6 * sampleRate + sampleRate / 100);
}

TEST_CASE("while snapping is on, what is moved goes to the beat unless Shift is held")
{
    Bench b;
    const quint64 id = b.model.entries()[0].id;
    b.model.setTempo(id, 120); // a beat every half second from the start of the file
    const auto outro = [&] { return b.model.entry(id)->marker(Marker::outro); };
    const auto onLine = [](qint64 frame, qint64 step) { return frame % step == 0; };
    constexpr qint64 beat = sampleRate / 2;
    const auto dragOutro = [&](int by, Qt::KeyboardModifiers keys = {}) {
        const int from = b.x(b.model.entry(id)->toMix(outro()));
        drag(b.view, { from, firstUpper }, { from + by, firstUpper }, true, keys);
    };

    dragOutro(-37);
    CHECK_FALSE(onLine(outro(), beat));
    b.view.setSnaps(true);
    b.view.setStep(BeatStep::quarter);
    b.view.showWholeMix();
    dragOutro(-50);
    CHECK(onLine(outro(), beat));
    b.view.setStep(BeatStep::bar);
    b.view.showWholeMix();
    dragOutro(-30);
    CHECK(onLine(outro(), 4 * beat));
    b.view.showWholeMix();
    dragOutro(13, Qt::ShiftModifier);
    CHECK_FALSE(onLine(outro(), beat));

    // The cursor, by a click and by the keys.
    b.view.showWholeMix();
    b.view.setStep(BeatStep::sixteenth);
    QTest::mouseClick(&b.view, Qt::LeftButton, {}, { b.x(6 * sampleRate) + 5, 150 });
    const auto cursor = [&] { return *b.view.cursorInCurrent(); };
    REQUIRE(b.view.cursorInCurrent());
    CHECK(onLine(cursor(), beat / 4));
    const qint64 before = cursor();
    b.view.nudgeToStep(true);
    CHECK(cursor() == before + beat / 4);
    b.view.nudgeToStep(false);
    b.view.nudgeToStep(false);
    CHECK(cursor() == before - beat / 4);

    // A marker set where the cursor is, and then moved along the steps.
    b.view.setStep(BeatStep::quarter);
    b.model.seek(b.model.entry(id)->toMix(8 * sampleRate + 4000));
    b.view.markAtCursor(Marker::outro);
    CHECK(outro() == 8 * sampleRate);
    CHECK(cursor() == 8 * sampleRate);
    b.view.nudgeToStep(true);
    CHECK(outro() == 8 * sampleRate + beat);

    // A bar can start anywhere, and everything then snaps to that.
    b.model.seek(b.model.entry(id)->toMix(5 * sampleRate + 7777));
    b.view.startBarAtCursor();
    b.view.setStep(BeatStep::bar);
    b.model.seek(b.model.entry(id)->toMix(9 * sampleRate));
    b.view.markAtCursor(Marker::outro);
    CHECK(outro() == 9 * sampleRate + 7777);
}

TEST_CASE("bars and beats are drawn, and a whole mix of them draws quickly")
{
    Bench b;
    b.view.setShowsBeats(false);
    const QImage without = b.view.grab().toImage();
    b.view.setShowsBeats(true);
    b.model.setTempo(b.model.entries()[0].id, 400);
    b.model.setTempo(b.model.entries()[1].id, 400);
    CHECK(b.view.grab().toImage() != without);
    QElapsedTimer clock;
    clock.start();
    b.view.grab();
    CHECK(clock.elapsed() < 200);
}

TEST_CASE("a song whose file is gone says so in the timeline")
{
    Bench b;
    const auto warned = [&] {
        const QImage image = b.view.grab().toImage();
        int count = 0;
        for (int y = 0; y < image.height(); ++y) {
            for (int x = 0; x < image.width(); ++x) {
                count += image.pixelColor(x, y) == QColor(titania::colors::warning);
            }
        }
        return count > 0;
    };
    CHECK_FALSE(warned());
    const Track song = *b.model.track(b.model.entries()[1].track);
    REQUIRE(QFile::remove(song.path));
    REQUIRE(waitFor([&] { return b.model.isMissing(song.id); }));
    CHECK(warned());
}

int main(int argc, char* argv[])
{
    QApplication app(argc, argv);
    return Catch::Session().run(argc, argv);
}
