#include <mix2do/beat_grid.hpp>

#include <QCoreApplication>

#include <algorithm>
#include <cmath>

namespace mix2do {

QStringList beatStepNames()
{
    const auto triplet = [](const char* step) { return QCoreApplication::translate("BeatStep", "%1 triplet").arg(QLatin1String(step)); };
    return { QCoreApplication::translate("BeatStep", "Bar"), QStringLiteral("1/2"), QStringLiteral("1/4"), QStringLiteral("1/8"),
        QStringLiteral("1/16"), QStringLiteral("1/32"), triplet("1/4"), triplet("1/8"), triplet("1/16") };
}

BeatGrid::BeatGrid(std::vector<qint64> places, qsizetype firstBar, int beatsInBar, double bpm)
    : places_(std::move(places))
    , firstBar_(firstBar)
    , beatsInBar_(std::max(1, beatsInBar))
    , bpm_(bpm)
{
}

double BeatGrid::beatAt(double frame) const
{
    if (isEmpty()) {
        return 0;
    }
    const auto after = std::ranges::upper_bound(places_, frame, {}, [](qint64 place) { return static_cast<double>(place); });
    const auto i = std::clamp<qsizetype>(after - places_.begin(), 1, static_cast<qsizetype>(places_.size()) - 1);
    const auto a = static_cast<double>(places_[static_cast<size_t>(i - 1)]);
    const auto b = static_cast<double>(places_[static_cast<size_t>(i)]);
    return static_cast<double>(i - 1) + (frame - a) / std::max(1.0, b - a);
}

double BeatGrid::frameAt(double beat) const
{
    if (isEmpty()) {
        return 0;
    }
    const auto i = static_cast<size_t>(std::clamp(std::floor(beat), 0.0, static_cast<double>(places_.size() - 2)));
    const auto a = static_cast<double>(places_[i]);
    const auto b = static_cast<double>(places_[i + 1]);
    return a + (beat - static_cast<double>(i)) * (b - a);
}

qint64 BeatGrid::barAt(double beat) const
{
    return static_cast<qint64>(std::floor((beat - static_cast<double>(firstBar_)) / beatsInBar_)) + 1;
}

double BeatGrid::length(BeatStep step) const
{
    switch (step) {
    case BeatStep::bar:
        return beatsInBar_;
    case BeatStep::half:
        return 2;
    case BeatStep::quarter:
        return 1;
    case BeatStep::eighth:
        return 1.0 / 2;
    case BeatStep::sixteenth:
        return 1.0 / 4;
    case BeatStep::thirtySecond:
        return 1.0 / 8;
    case BeatStep::quarterTriplet:
        return 2.0 / 3;
    case BeatStep::eighthTriplet:
        return 1.0 / 3;
    case BeatStep::sixteenthTriplet:
        return 1.0 / 6;
    }
    return 1;
}

BeatGrid::Lines BeatGrid::around(double beat, BeatStep step) const
{
    const double start = barStart(barAt(beat));
    const double each = length(step);
    const double before = std::floor((beat - start) / each) * each;
    return { start + before, start + std::min<double>(before + each, beatsInBar_) };
}

qint64 BeatGrid::snap(qint64 frame, BeatStep step) const
{
    if (isEmpty()) {
        return frame;
    }
    const Lines lines = around(beatAt(static_cast<double>(frame)), step);
    const double before = frameAt(lines.before);
    const double after = frameAt(lines.after);
    return qRound64(static_cast<double>(frame) - before <= after - static_cast<double>(frame) ? before : after);
}

qint64 BeatGrid::next(qint64 frame, BeatStep step, bool forward) const
{
    if (isEmpty()) {
        return frame;
    }
    // A frame on a line counts as on it, though lines fall between frames.
    const Lines lines = around(beatAt(static_cast<double>(frame) + (forward ? 2 : -2)), step);
    return qRound64(frameAt(forward ? lines.after : lines.before));
}

}
