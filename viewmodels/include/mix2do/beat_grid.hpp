#pragma once

#include <QStringList>
#include <QtTypes>

#include <vector>

namespace mix2do {

// The steps of a bar, as note lengths. A beat is a quarter note.
enum class BeatStep { bar, half, quarter, eighth, sixteenth, thirtySecond, quarterTriplet, eighthTriplet, sixteenthTriplet };
[[nodiscard]] QStringList beatStepNames();

// The beats and bars of one song, in its own time. A position counted in beats runs on evenly
// between two beats, and past the first and last ones at their tempo. Steps start again with
// every bar.
class BeatGrid {
public:
    BeatGrid() = default;
    // `places` in order; `firstBar` is the first of them that starts a bar of `beatsInBar`.
    BeatGrid(std::vector<qint64> places, qsizetype firstBar, int beatsInBar, double bpm);

    // No beat was found in the song, and no tempo is set.
    [[nodiscard]] bool isEmpty() const { return places_.size() < 2; }
    [[nodiscard]] double bpm() const { return bpm_; }
    [[nodiscard]] int beatsInBar() const { return beatsInBar_; }

    [[nodiscard]] double beatAt(double frame) const;
    [[nodiscard]] double frameAt(double beat) const;
    // Bar 1 is the first whole one. The beat in front of it is in bar 0.
    [[nodiscard]] qint64 barAt(double beat) const;
    [[nodiscard]] double barStart(qint64 bar) const { return static_cast<double>(firstBar_ + (bar - 1) * beatsInBar_); }

    // Length of a step in beats.
    [[nodiscard]] double length(BeatStep step) const;
    // The line of `step` nearest to `frame`.
    [[nodiscard]] qint64 snap(qint64 frame, BeatStep step) const;
    // The next line after `frame`, or the last one before it.
    [[nodiscard]] qint64 next(qint64 frame, BeatStep step, bool forward) const;

private:
    struct Lines {
        double before, after;
    };
    [[nodiscard]] Lines around(double beat, BeatStep step) const;

    std::vector<qint64> places_;
    qint64 firstBar_ = 0;
    int beatsInBar_ = 4;
    double bpm_ = 0;
};

}
