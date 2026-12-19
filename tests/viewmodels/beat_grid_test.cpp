#include <mix2do/beat_grid.hpp>

#include <catch2/catch_approx.hpp>
#include <catch2/catch_test_macros.hpp>

using namespace mix2do;
using Catch::Approx;

namespace {

// 120 BPM (48,000 frames a beat) from frame 1000; the third beat starts a bar of four.
BeatGrid steady(int bar = 4)
{
    std::vector<qint64> places;
    for (qint64 i = 0; i < 40; ++i) {
        places.push_back(1000 + i * 48'000);
    }
    return { places, 2, bar, 120 };
}

constexpr qint64 at(double beat) { return 1000 + static_cast<qint64>(beat * 48'000); }

}

TEST_CASE("a place snaps to the nearest line of every step")
{
    const BeatGrid g = steady();
    CHECK(g.snap(at(4.2), BeatStep::bar) == at(6));
    CHECK(g.snap(at(3.9), BeatStep::bar) == at(2));
    CHECK(g.snap(at(4.9), BeatStep::half) == at(4));
    CHECK(g.snap(at(4.6), BeatStep::quarter) == at(5));
    CHECK(g.snap(at(4.6), BeatStep::eighth) == at(4.5));
    CHECK(g.snap(at(4.7), BeatStep::sixteenth) == at(4.75));
    CHECK(g.snap(at(4.7), BeatStep::thirtySecond) == at(4.75));
    CHECK(g.snap(at(2.7), BeatStep::quarterTriplet) == at(2 + 2.0 / 3));
    CHECK(g.snap(at(4.3), BeatStep::eighthTriplet) == at(4 + 1.0 / 3));
    CHECK(g.snap(at(4.15), BeatStep::sixteenthTriplet) == at(4 + 1.0 / 6));
    // Before the first beat and after the last the tempo goes on.
    CHECK(g.snap(at(-1.1), BeatStep::quarter) == at(-1));
    CHECK(g.snap(at(60.1), BeatStep::quarter) == at(60));
}

TEST_CASE("steps start again with each bar")
{
    const BeatGrid g = steady(3);
    CHECK(g.snap(at(4.4), BeatStep::half) == at(4));
    CHECK(g.snap(at(4.6), BeatStep::half) == at(5)); // the next bar, not one and a half
    CHECK(g.next(at(4), BeatStep::half, true) == at(5));
    CHECK(g.next(at(5), BeatStep::half, false) == at(4));
}

TEST_CASE("going from line to line passes each one once")
{
    const BeatGrid g = steady();
    for (const BeatStep step : { BeatStep::bar, BeatStep::quarter, BeatStep::sixteenth, BeatStep::eighthTriplet }) {
        qint64 place = at(2);
        int count = 0;
        while (place < at(10)) {
            const qint64 next = g.next(place, step, true);
            REQUIRE(next > place);
            CHECK(g.next(next, step, false) == place);
            place = next;
            ++count;
        }
        CHECK(place == at(10));
        CHECK(count == qRound(8 / g.length(step)));
    }
    CHECK(g.next(at(4.4), BeatStep::quarter, true) == at(5));
    CHECK(g.next(at(4.4), BeatStep::quarter, false) == at(4));
}

TEST_CASE("bars are counted from the first whole one, and beats follow a tempo that changes")
{
    const BeatGrid g = steady();
    CHECK(g.barAt(2) == 1);
    CHECK(g.barAt(5.9) == 1);
    CHECK(g.barAt(6) == 2);
    CHECK(g.barAt(1.9) == 0);
    CHECK(g.barStart(3) == 10);

    const BeatGrid bent({ 0, 100, 300, 700 }, 0, 4, 120);
    CHECK(bent.beatAt(200) == Approx(1.5));
    CHECK(bent.frameAt(2.25) == Approx(400));
    CHECK(bent.frameAt(bent.beatAt(650)) == Approx(650));
    CHECK(bent.snap(190, BeatStep::eighth) == 200);
}

TEST_CASE("without beats nothing snaps")
{
    const BeatGrid none;
    CHECK(none.isEmpty());
    CHECK(none.snap(1234, BeatStep::bar) == 1234);
    CHECK(none.next(1234, BeatStep::bar, true) == 1234);
    CHECK(beatStepNames().size() == static_cast<int>(BeatStep::sixteenthTriplet) + 1);
}
