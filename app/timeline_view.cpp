#include "timeline_view.hpp"

#include "status_icon.hpp"

#include <mix2do/models.hpp>

#include <titania/icons.hpp>
#include <titania/theme.hpp>

#include <QDragEnterEvent>
#include <QMimeData>
#include <QMouseEvent>
#include <QPainter>
#include <QPainterPath>
#include <QScrollBar>
#include <QToolTip>
#include <QWheelEvent>

#include <algorithm>
#include <cmath>

namespace mix2do::ui {

namespace {

constexpr double timesHeight = 24;
constexpr double barsHeight = 18;
constexpr double gap = 4;
constexpr double reach = 6;
constexpr double pointRadius = 4;
constexpr double mostDetail = 64; // frames per pixel

// The volume line's height: 1 is +6 dB, 0 is silence. The core joins points with straight lines
// on this scale.
double levelOf(double gain) { return std::sqrt(std::clamp(gain, 0.0, 2.0) / 2); }
double gainOf(double level) { return 2 * level * level; }

double volumeLevel(const std::vector<VolumePoint>& points, qint64 at)
{
    if (points.empty()) {
        return levelOf(1);
    }
    const auto after = std::ranges::upper_bound(points, at, {}, &VolumePoint::at);
    if (after == points.begin()) {
        return levelOf(points.front().gain);
    }
    if (after == points.end()) {
        return levelOf(points.back().gain);
    }
    const VolumePoint& a = *(after - 1);
    const double t = static_cast<double>(at - a.at) / static_cast<double>(after->at - a.at);
    return std::lerp(levelOf(a.gain), levelOf(after->gain), t);
}

QString gainText(double gain)
{
    return gain < 0.001 ? TimelineView::tr("Silent")
                        : QStringLiteral("%1%2 dB").arg(gain > 1.0005 ? QStringLiteral("+") : QString()).arg(20 * std::log10(gain), 0, 'f', 1);
}

QColor faded(QColor color, double alpha)
{
    color.setAlphaF(static_cast<float>(alpha));
    return color;
}

}

TimelineView::TimelineView(MainViewModel& model, QWidget* parent)
    : QWidget(parent)
    , model_(model)
    , bar_(new QScrollBar(Qt::Horizontal, this))
{
    setObjectName(QStringLiteral("timeline"));
    setAccessibleName(tr("Timeline"));
    setMouseTracking(true);
    setFocusPolicy(Qt::StrongFocus);
    setAcceptDrops(true);
    setMinimumHeight(180);
    connect(bar_, &QScrollBar::valueChanged, this, [this](int value) {
        scroll_ = value * scale_;
        update();
    });
    connect(&model_, &MainViewModel::projectChanged, this, [this] {
        if (active_.part == Part::marker || active_.part == Part::point) {
            const Entry* e = model_.entry(active_.id);
            if (!e || (active_.part == Part::point && active_.point >= e->volume.size())) {
                setActive({});
            }
        }
        if (whole_ && drag_.part == Part::none) {
            showWholeMix();
        }
        updateBar();
        update();
    });
    connect(&model_, &MainViewModel::currentChanged, this, qOverload<>(&QWidget::update));
    connect(&model_, &MainViewModel::waveformsChanged, this, qOverload<>(&QWidget::update));
    connect(&model_, &MainViewModel::missingChanged, this, qOverload<>(&QWidget::update));
    connect(&model_, &MainViewModel::transportChanged, this, [this] {
        follow();
        update();
    });
}

QSize TimelineView::sizeHint() const
{
    return { 1200, 380 };
}

// ---- Places ----------------------------------------------------------------------------------

double TimelineView::rulerHeight() const
{
    return timesHeight + (showBeats_ ? barsHeight : 0);
}

TimelineView::Lanes TimelineView::lanes() const
{
    int rows = 1;
    for (const Sample& s : model_.samples()) {
        rows = std::max(rows, s.row + 1);
    }
    const double bottom = height() - bar_->height();
    const double room = bottom - rulerHeight();
    const double row = std::min(40.0, room * 0.35 / rows);
    const double strip = (room - rows * row - 3 * gap) / 2;
    return { rulerHeight() + gap, strip, bottom - rows * row, row };
}

QRectF TimelineView::songRect(const Entry& e) const
{
    const Lanes l = lanes();
    const double left = x(static_cast<double>(e.start));
    return { left, l.top + e.strip * (l.height + gap), x(static_cast<double>(e.end)) - left, l.height };
}

QRectF TimelineView::sampleRect(const Sample& s) const
{
    const Lanes l = lanes();
    const double left = x(static_cast<double>(s.start));
    return { left, l.sampleTop + s.row * l.sampleRow, x(static_cast<double>(s.end)) - left, l.sampleRow - 2 };
}

double TimelineView::volumeY(const Entry& e, const QRectF& r, qint64 local) const
{
    return r.bottom() - volumeLevel(e.volume, local) * r.height();
}

TimelineView::Hit TimelineView::hitTest(const QPointF& p) const
{
    if (p.y() < rulerHeight()) {
        return { .part = Part::ruler };
    }
    if (p.y() >= lanes().sampleTop) {
        const auto& samples = model_.samples();
        for (auto s = samples.rbegin(); s != samples.rend(); ++s) {
            const QRectF r = sampleRect(*s);
            if (!r.adjusted(-reach, 0, reach, 0).contains(p)) {
                continue;
            }
            if (std::abs(p.x() - r.right()) <= reach && r.width() > 2) {
                return { .part = Part::sampleEnd, .id = s->id };
            }
            return { .part = std::abs(p.x() - r.left()) <= reach ? Part::sampleStart : Part::sampleBody, .id = s->id };
        }
        return {};
    }
    for (const Entry& e : model_.entries()) {
        const QRectF r = songRect(e);
        if (!r.adjusted(-reach, 0, reach, 0).contains(p)) {
            continue;
        }
        const auto at = [&](qint64 local) { return x(static_cast<double>(e.toMix(local))); };
        for (size_t i = 0; i < e.volume.size(); ++i) {
            const QPointF point(at(e.volume[i].at), r.bottom() - levelOf(e.volume[i].gain) * r.height());
            if ((point - p).manhattanLength() <= 2 * reach) {
                return { .part = Part::point, .id = e.id, .point = i };
            }
        }
        for (const bool fadeIn : { true, false }) {
            const double a = fadeIn ? r.left() : at(e.marker(Marker::outro));
            const double b = fadeIn ? at(e.marker(Marker::intro)) : r.right();
            const Fade& fade = fadeIn ? e.fadeIn : e.fadeOut;
            const QPointF middle(std::lerp(a, b, fade.u[1]), r.bottom() - fade.gain[1] * r.height());
            if (b - a > 4 * reach && (middle - p).manhattanLength() <= 2 * reach) {
                return { .part = Part::fade, .id = e.id, .fadeIn = fadeIn };
            }
        }
        const bool upper = p.y() < r.center().y();
        const Marker left = upper ? Marker::intro : Marker::in;
        const Marker right = upper ? Marker::outro : Marker::out;
        const double toLeft = std::abs(p.x() - at(e.marker(left)));
        const double toRight = std::abs(p.x() - at(e.marker(right)));
        if (std::min(toLeft, toRight) <= reach) {
            return { .part = Part::marker, .id = e.id, .marker = toLeft <= toRight ? left : right };
        }
        if (r.contains(p)) {
            return { .part = Part::song, .id = e.id };
        }
    }
    return {};
}

const Entry* TimelineView::songAt(qint64 frame) const
{
    const auto holds = [frame](const Entry& e) { return e.start <= frame && frame <= e.end; };
    if (const Entry* e = model_.entry(model_.currentEntry()); e && holds(*e)) {
        return e;
    }
    const auto& entries = model_.entries();
    const auto at = std::find_if(entries.rbegin(), entries.rend(), holds);
    return at == entries.rend() ? nullptr : &*at;
}

qint64 TimelineView::snapped(const Entry& e, qint64 local, Qt::KeyboardModifiers keys) const
{
    const BeatGrid* grid = snaps_ && !keys.testFlag(Qt::ShiftModifier) ? model_.beats(e.id) : nullptr;
    return grid ? grid->snap(local, step_) : local;
}

qint64 TimelineView::snappedInMix(qint64 frame, Qt::KeyboardModifiers keys) const
{
    const Entry* e = songAt(frame);
    return e ? std::clamp<qint64>(e->toMix(snapped(*e, frame - e->origin(), keys)), 0, model_.mixLength()) : frame;
}

void TimelineView::setShowsBeats(bool on)
{
    showBeats_ = on;
    update();
}

void TimelineView::setSnaps(bool on)
{
    snaps_ = on;
    update();
}

void TimelineView::setStep(BeatStep step)
{
    step_ = step;
    update();
}

std::optional<qint64> TimelineView::cursorInCurrent() const
{
    const Entry* e = model_.entry(model_.currentEntry());
    const qint64 at = model_.transport().position;
    if (!e || at < e->start || at > e->end) {
        return {};
    }
    return at - e->origin();
}

// ---- Drawing ---------------------------------------------------------------------------------

void TimelineView::paintEvent(QPaintEvent*)
{
    QPainter painter(this);
    painter.fillRect(rect(), palette().base());
    const Lanes l = lanes();
    for (int strip = 0; strip < 2; ++strip) {
        painter.fillRect(QRectF(0, l.top + strip * (l.height + gap), width(), l.height), palette().alternateBase());
    }
    painter.fillRect(QRectF(0, l.sampleTop, width(), height() - l.sampleTop), palette().window());
    drawRuler(painter);
    if (showBeats_) {
        drawBars(painter);
    }

    if (model_.entries().empty()) {
        painter.setPen(palette().color(QPalette::PlaceholderText));
        painter.drawText(QRectF(0, rulerHeight(), width(), l.sampleTop - rulerHeight()), Qt::AlignCenter,
            tr("Add songs from the library to the mix"));
    }
    if (model_.samples().empty()) {
        painter.setPen(palette().color(QPalette::PlaceholderText));
        painter.drawText(QRectF(12, l.sampleTop, width() - 24, l.sampleRow), Qt::AlignVCenter, tr("Samples"));
    }
    for (size_t i = 0; i < model_.entries().size(); ++i) {
        drawSong(painter, model_.entries()[i], static_cast<qsizetype>(i));
    }
    for (size_t i = 0; i < model_.samples().size(); ++i) {
        drawSample(painter, model_.samples()[i], static_cast<qsizetype>(i));
    }

    const double cursor = x(static_cast<double>(model_.transport().position));
    if (cursor >= -1 && cursor <= width()) {
        painter.setPen(QPen(palette().color(QPalette::Text), 1));
        painter.drawLine(QPointF(cursor, 0), QPointF(cursor, height()));
    }
}

void TimelineView::drawRuler(QPainter& painter)
{
    painter.fillRect(QRectF(0, 0, width(), rulerHeight()), palette().window());
    static constexpr double steps[] = { 0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600 };
    const double secondsPerPixel = scale_ / static_cast<double>(sampleRate);
    double step = steps[std::size(steps) - 1];
    for (const double candidate : steps) {
        if (candidate / secondsPerPixel >= 90) {
            step = candidate;
            break;
        }
    }
    const double stepFrames = step * static_cast<double>(sampleRate);
    const QColor tick = faded(palette().color(QPalette::PlaceholderText), 0.7);
    QFont font = painter.font();
    font.setPointSizeF(font.pointSizeF() * 0.9);
    painter.save();
    painter.setFont(font);
    for (double k = std::max(0.0, std::floor(scroll_ / stepFrames)); x(k * stepFrames) < width(); ++k) {
        const double at = std::round(x(k * stepFrames)) + 0.5;
        painter.setPen(tick);
        painter.drawLine(QPointF(at, timesHeight - 8), QPointF(at, timesHeight));
        painter.setPen(palette().color(QPalette::PlaceholderText));
        painter.drawText(QPointF(at + 4, timesHeight - 8), formatTime(qRound64(k * stepFrames), step < 1));
    }
    painter.restore();
}

// The bar numbers of the song at each place, in the row under the times.
void TimelineView::drawBars(QPainter& painter)
{
    std::vector<const Entry*> songs;
    for (const Entry& e : model_.entries()) {
        if (e.id != model_.currentEntry()) {
            songs.push_back(&e);
        }
    }
    if (const Entry* current = model_.entry(model_.currentEntry())) {
        songs.push_back(current); // over the ones it overlaps
    }
    painter.save();
    const QColor tick = faded(palette().color(QPalette::PlaceholderText), 0.7);
    QFont font = painter.font();
    font.setPointSizeF(font.pointSizeF() * 0.9);
    painter.setFont(font);
    const QFontMetricsF metrics(font);
    const double room = metrics.horizontalAdvance(QStringLiteral("0000")) + 12;
    for (size_t i = 0; i < songs.size(); ++i) {
        const Entry* e = songs[i];
        const double left = std::max(0.0, x(static_cast<double>(e->start)));
        const double right = std::min<double>(width(), x(static_cast<double>(e->end)));
        if (left >= right) {
            continue;
        }
        const QRectF row(left, timesHeight, right - left, barsHeight);
        painter.fillRect(row, palette().window());
        const BeatGrid* grid = model_.beats(e->id);
        if (!grid || grid->isEmpty()) {
            continue;
        }
        painter.setClipRect(row);
        // A number is left out where the bars of a song drawn over this one would cut it off.
        double end = right;
        for (size_t over = i + 1; over < songs.size(); ++over) {
            if (songs[over]->start > e->start) {
                end = std::min(end, std::max(left, x(static_cast<double>(songs[over]->start))));
            }
        }
        const auto label = [&](double place, const QString& text) {
            if (place + 4 + metrics.horizontalAdvance(text) <= end) {
                painter.drawText(QPointF(place + 4, timesHeight + barsHeight - 5), text);
            }
        };
        const double beat = 60.0 * static_cast<double>(sampleRate) / grid->bpm() / scale_; // pixels
        const double bar = beat * grid->beatsInBar();
        qint64 every = 1;
        while (static_cast<double>(every) * bar < room) {
            every *= 2;
        }
        const auto at = [&](double beats) { return std::round(x(grid->frameAt(beats) + static_cast<double>(e->origin()))) + 0.5; };
        const qint64 first = grid->barAt(grid->beatAt(frameAt(left) - static_cast<double>(e->origin())));
        for (qint64 number = every == 1 ? first : first - ((first - 1) % every + every) % every;; number += every) {
            const double start = grid->barStart(number);
            if (at(start) > right) {
                break;
            }
            painter.setPen(tick);
            painter.drawLine(QPointF(at(start), timesHeight + 2), QPointF(at(start), timesHeight + barsHeight));
            painter.setPen(palette().color(e->id == model_.currentEntry() ? QPalette::Text : QPalette::PlaceholderText));
            if (number > 0) {
                label(at(start), QString::number(number));
            }
            for (int k = 1; every == 1 && beat >= 6 && k < grid->beatsInBar(); ++k) {
                painter.setPen(tick);
                painter.drawLine(QPointF(at(start + k), timesHeight + barsHeight - 5), QPointF(at(start + k), timesHeight + barsHeight));
                if (beat >= room + 12 && number > 0) {
                    painter.setPen(palette().color(QPalette::PlaceholderText));
                    label(at(start + k), QStringLiteral("%1.%2").arg(number).arg(k + 1));
                }
            }
        }
        painter.setClipping(false);
    }
    painter.restore();
}

// Lines at the bars and beats, and at the steps while snapping, as far as there is room for them.
void TimelineView::drawBeatLines(QPainter& painter, const Entry& e, const QRectF& r)
{
    constexpr double least = 8;
    const BeatGrid* grid = model_.beats(e.id);
    if (!grid || grid->isEmpty()) {
        return;
    }
    const double left = std::max(0.0, r.left());
    const double right = std::min<double>(width(), r.right());
    const double beat = 60.0 * static_cast<double>(sampleRate) / grid->bpm() / scale_; // pixels
    const QColor color = palette().color(QPalette::Text);
    const auto origin = static_cast<double>(e.origin());
    const auto line = [&](double beats, double strength) {
        const double at = std::round(x(grid->frameAt(beats) + origin)) + 0.5;
        painter.setPen(QPen(faded(color, strength), 1));
        painter.drawLine(QPointF(at, r.top()), QPointF(at, r.bottom()));
    };
    if (beat * grid->beatsInBar() < least) {
        return;
    }
    const double each = grid->length(step_);
    for (qint64 bar = grid->barAt(grid->beatAt(frameAt(left) - origin));; ++bar) {
        const double start = grid->barStart(bar);
        if (x(grid->frameAt(start) + origin) > right) {
            break;
        }
        if (snaps_ && each * beat >= least) {
            for (int k = 1; k * each < grid->beatsInBar() - 0.01; ++k) {
                if (std::abs(k * each - std::round(k * each)) > 0.01) {
                    line(start + k * each, 0.10);
                }
            }
        }
        for (int k = 1; beat >= least && k < grid->beatsInBar(); ++k) {
            line(start + k, 0.18);
        }
        line(start, 0.40);
    }
}

void TimelineView::drawWave(QPainter& painter, const QRectF& clip, double middle, double half, bool sample, qsizetype index, const QColor& color)
{
    const int from = std::max(0, static_cast<int>(std::floor(clip.left())));
    const int to = std::min(width(), static_cast<int>(std::ceil(clip.right())));
    if (from >= to) {
        gains_.clear();
        return;
    }
    const auto columns = static_cast<size_t>(to - from);
    lows_.resize(columns);
    highs_.resize(columns);
    gains_.resize(columns);
    model_.draw(sample, index, frameAt(from), scale_, lows_, highs_, gains_);
    painter.setPen(color);
    for (size_t c = 0; c < columns; ++c) {
        const double low = std::clamp(static_cast<double>(lows_[c]) * gains_[c], -1.0, 1.0);
        const double high = std::clamp(static_cast<double>(highs_[c]) * gains_[c], -1.0, 1.0);
        const double at = from + static_cast<double>(c) + 0.5;
        painter.drawLine(QPointF(at, middle - high * half), QPointF(at, middle - low * half));
    }
}

void TimelineView::drawSong(QPainter& painter, const Entry& e, qsizetype index)
{
    const QRectF r = songRect(e);
    if (r.right() < 0 || r.left() > width()) {
        return;
    }
    const bool current = e.id == model_.currentEntry();
    const bool missing = model_.isMissing(e.track);
    const QColor accent = palette().color(QPalette::Accent);
    const QColor line = palette().color(QPalette::Link);
    const QColor textColor = palette().color(QPalette::Text);
    const auto at = [&](qint64 local) { return x(static_cast<double>(e.toMix(local))); };
    const double intro = at(e.marker(Marker::intro));
    const double outro = at(e.marker(Marker::outro));

    painter.save();
    painter.setClipRect(r.adjusted(-1, 0, 1, 0).intersected(QRectF(rect())));
    painter.fillRect(r, faded(accent, current ? 0.30 : 0.14));
    drawWave(painter, r, r.center().y(), r.height() / 2 - 2, false, index,
        faded(current ? line : palette().color(QPalette::PlaceholderText), missing ? 0.35 : 1));
    if (showBeats_) {
        drawBeatLines(painter, e, r);
    }

    // The fades, as curves over the parts that overlap the neighbours.
    painter.setRenderHint(QPainter::Antialiasing);
    const int firstColumn = std::max(0, static_cast<int>(std::floor(r.left())));
    const double songGain = std::pow(10.0, e.gainDb / 20);
    for (const bool fadeIn : { true, false }) {
        const double a = fadeIn ? r.left() : outro;
        const double b = fadeIn ? intro : r.right();
        if (b - a < 3) {
            continue;
        }
        painter.fillRect(QRectF(a, r.top(), b - a, r.height()), faded(textColor, 0.06));
        QPainterPath curve;
        for (int c = std::max(firstColumn, static_cast<int>(a)); c < std::min<int>(width(), static_cast<int>(std::ceil(b))); ++c) {
            const auto k = static_cast<size_t>(c - firstColumn);
            if (k >= gains_.size()) {
                break;
            }
            // The core returns everything that shapes the level; divide the rest out.
            const double other = songGain * gainOf(volumeLevel(e.volume, qRound64(frameAt(c + 0.5)) - e.origin()));
            const double fade = other > 1e-6 ? std::clamp(gains_[k] / other, 0.0, 1.0) : 0.0;
            const QPointF point(c + 0.5, r.bottom() - fade * r.height());
            if (curve.elementCount()) {
                curve.lineTo(point);
            } else {
                curve.moveTo(point);
            }
        }
        painter.setPen(QPen(line, 1.5, Qt::DashLine));
        painter.setBrush(Qt::NoBrush);
        painter.drawPath(curve);
        if (b - a > 4 * reach) {
            const Fade& fade = fadeIn ? e.fadeIn : e.fadeOut;
            const bool hot = hover_.part == Part::fade && hover_.id == e.id && hover_.fadeIn == fadeIn;
            painter.setPen(QPen(line, 1.5));
            painter.setBrush(hot ? line : palette().color(QPalette::Base));
            painter.drawEllipse(QPointF(std::lerp(a, b, fade.u[1]), r.bottom() - fade.gain[1] * r.height()), pointRadius, pointRadius);
        }
    }

    // The volume line.
    QPainterPath volume;
    const double lineStart = std::max(r.left(), -10.0);
    volume.moveTo(lineStart, volumeY(e, r, qRound64(frameAt(lineStart)) - e.origin()));
    for (const VolumePoint& p : e.volume) {
        const QPointF point(at(p.at), r.bottom() - levelOf(p.gain) * r.height());
        if (point.x() > lineStart && point.x() < r.right()) {
            volume.lineTo(point);
        }
    }
    volume.lineTo(r.right(), volumeY(e, r, e.marker(Marker::out)));
    painter.setBrush(Qt::NoBrush);
    painter.setPen(QPen(faded(textColor, e.volume.empty() && !current ? 0.35 : 0.9), 1.2));
    painter.drawPath(volume);
    for (size_t i = 0; i < e.volume.size(); ++i) {
        const Hit me { .part = Part::point, .id = e.id, .point = i };
        painter.setBrush(me == hover_ || me == active_ ? textColor : palette().color(QPalette::Base));
        painter.setPen(QPen(textColor, 1.2));
        painter.drawEllipse(QPointF(at(e.volume[i].at), r.bottom() - levelOf(e.volume[i].gain) * r.height()), pointRadius, pointRadius);
    }

    // Intro and Outro lines with their names, and the song's ends.
    painter.setRenderHint(QPainter::Antialiasing, false);
    const QFontMetricsF metrics(font());
    const double flag = metrics.height();
    const bool flags = outro - intro > 4 * metrics.horizontalAdvance(tr("Outro"));
    const bool first = index == 0;
    const bool last = index + 1 == static_cast<qsizetype>(model_.entries().size());
    for (const Marker marker : { Marker::intro, Marker::outro }) {
        const double lineX = std::round(marker == Marker::intro ? intro : outro);
        const Hit me { .part = Part::marker, .id = e.id, .marker = marker };
        const bool hot = me == hover_ || me == active_;
        const bool joins = marker == Marker::intro ? !first : !last;
        const QColor color = joins || hot ? line : palette().color(QPalette::PlaceholderText);
        painter.setPen(QPen(color, hot ? 2 : 1));
        painter.drawLine(QPointF(lineX, r.top()), QPointF(lineX, r.bottom()));
        const QString name = marker == Marker::intro ? tr("Intro") : tr("Outro");
        const double wide = metrics.horizontalAdvance(name) + 8;
        if (flags) {
            const QRectF tab(marker == Marker::intro ? lineX : lineX - wide, r.top(), wide, flag);
            painter.fillRect(tab, color);
            painter.setPen(palette().color(QPalette::Base));
            painter.drawText(tab, Qt::AlignCenter, name);
        }
    }
    for (const Marker marker : { Marker::in, Marker::out }) {
        const Hit me { .part = Part::marker, .id = e.id, .marker = marker };
        const bool hot = me == hover_ || me == active_;
        const double wide = hot ? 4 : 2;
        painter.fillRect(QRectF(marker == Marker::in ? r.left() : r.right() - wide, r.center().y(), wide, r.height() / 2),
            hot ? line : palette().color(QPalette::PlaceholderText));
    }

    // The title stays in view while any of the song is.
    const double wide = flags ? metrics.horizontalAdvance(tr("Intro")) + 16 : 4;
    const double left = std::max(std::max(r.left(), 0.0) + 8, intro + wide);
    const double right = std::min<double>(width(), outro - wide);
    if (right - left > 16) {
        painter.setPen(textColor);
        const QString name = QStringLiteral("%1. %2").arg(index + 1).arg(e.title);
        painter.drawText(QRectF(left, r.top(), right - left, flag), Qt::AlignVCenter,
            metrics.elidedText(name, Qt::ElideRight, right - left));
    }
    if (missing) {
        drawMissing(painter, r);
    }
    if (current) {
        painter.setPen(QPen(line, 1));
        painter.setBrush(Qt::NoBrush);
        painter.drawRect(r.adjusted(0, 0, -1, -1));
    }
    painter.restore();
}

// A warning in the middle of what is in view of a song whose file is gone.
void TimelineView::drawMissing(QPainter& painter, const QRectF& r)
{
    const QRectF seen = r.intersected(QRectF(rect()));
    QFont bold = font();
    bold.setWeight(QFont::DemiBold);
    const QFontMetricsF metrics(bold);
    const QString text = tr("File missing");
    const double icon = 16;
    const double whole = icon + 6 + metrics.horizontalAdvance(text);
    const bool named = seen.width() >= whole + 24;
    if (seen.width() < icon + 4) {
        return;
    }
    QRectF label(0, 0, named ? whole : icon, std::max(icon, metrics.height()));
    label.moveCenter(seen.center());
    label.moveLeft(std::round(label.left()));
    label.moveTop(std::round(label.top()));
    painter.fillRect(label.adjusted(named ? -8 : -2, -4, named ? 8 : 2, 4), palette().base());
    painter.drawPixmap(QPointF(label.left(), std::round(label.center().y() - icon / 2)),
        statusPixmap(titania::glyph::warning, titania::colors::warning));
    if (named) {
        painter.setFont(bold);
        painter.setPen(QColor(titania::colors::warning));
        painter.drawText(label.adjusted(icon + 6, 0, 1, 0), Qt::AlignLeft | Qt::AlignVCenter, text);
        painter.setFont(font());
    }
}

void TimelineView::drawSample(QPainter& painter, const Sample& s, qsizetype index)
{
    const QRectF r = sampleRect(s);
    if (r.right() < 0 || r.left() > width()) {
        return;
    }
    const bool current = s.id == model_.currentSample();
    painter.save();
    painter.setClipRect(r.adjusted(0, 0, 1, 1).intersected(QRectF(rect())));
    painter.fillRect(r, faded(palette().color(QPalette::Accent), current ? 0.5 : 0.25));
    const QColor wave = palette().color(current ? QPalette::Link : QPalette::PlaceholderText);
    drawWave(painter, r, r.center().y(), r.height() / 2 - 2, true, index, wave);
    painter.setPen(palette().color(QPalette::Text));
    QRectF name = r.adjusted(std::max(0.0, -r.left()) + 6, 0, -4, 0);
    if (model_.isMissing(s.track)) {
        painter.drawPixmap(QPointF(name.left(), std::round(name.center().y()) - 8),
            statusPixmap(titania::glyph::warning, titania::colors::warning));
        name.setLeft(name.left() + 22);
    }
    painter.drawText(name, Qt::AlignVCenter, s.title);
    painter.setPen(current ? palette().color(QPalette::Link) : wave);
    painter.drawRect(r.adjusted(0, 0, -1, -1));
    painter.restore();
}

// ---- Zoom and scrolling ----------------------------------------------------------------------

double TimelineView::mostScroll() const
{
    // A little room after the end, so its handles can be reached. None when the whole mix fits.
    const double length = static_cast<double>(model_.mixLength());
    return length <= width() * scale_ ? 0 : length - width() * 0.9 * scale_;
}

void TimelineView::updateBar()
{
    const QSignalBlocker block(bar_);
    bar_->setRange(0, static_cast<int>(mostScroll() / scale_));
    bar_->setPageStep(width());
    bar_->setSingleStep(std::max(1, width() / 10));
    bar_->setValue(static_cast<int>(scroll_ / scale_));
}

void TimelineView::setScroll(double scroll)
{
    scroll_ = std::clamp(scroll, 0.0, mostScroll());
    updateBar();
    update();
}

void TimelineView::zoom(double factor, double aroundX)
{
    const double frame = frameAt(aroundX);
    const double widest = std::max(mostDetail, static_cast<double>(model_.mixLength()) * 1.05 / std::max(1, width()));
    scale_ = std::clamp(scale_ * factor, mostDetail, widest);
    whole_ = scale_ == widest;
    setScroll(frame - aroundX * scale_);
}

void TimelineView::zoomIn()
{
    const double cursor = x(static_cast<double>(model_.transport().position));
    zoom(0.5, cursor >= 0 && cursor <= width() ? cursor : width() / 2.0);
}

void TimelineView::zoomOut()
{
    zoom(2, width() / 2.0);
}

void TimelineView::showWholeMix()
{
    scale_ = std::max(mostDetail, static_cast<double>(model_.mixLength()) * 1.05 / std::max(1, width()));
    whole_ = true;
    setScroll(0);
}

void TimelineView::showCurrent()
{
    if (const Entry* e = model_.entry(model_.currentEntry())) {
        whole_ = false;
        scale_ = std::max(mostDetail, static_cast<double>(e->end - e->start) * 1.1 / std::max(1, width()));
        setScroll(static_cast<double>(e->start) - 0.05 * width() * scale_);
    }
}

bool TimelineView::showsSegue(qsizetype row) const
{
    const double start = x(static_cast<double>(model_.entries()[static_cast<size_t>(row)].start));
    return start >= 0 && start < width();
}

void TimelineView::showSegue(qsizetype row)
{
    const auto& entries = model_.entries();
    if (row < 1 || row >= static_cast<qsizetype>(entries.size())) {
        return;
    }
    const auto e = entries.begin() + row;
    const qint64 overlap = (e - 1)->end - e->start;
    const double span = static_cast<double>(std::max<qint64>(30 * sampleRate, overlap * 2));
    whole_ = false;
    scale_ = span / std::max(1, width());
    setScroll(static_cast<double>(e->start + overlap / 2) - span / 2);
}

void TimelineView::follow()
{
    if (!model_.transport().playing || drag_.part != Part::none || whole_) {
        return;
    }
    const double cursor = x(static_cast<double>(model_.transport().position));
    if (cursor > width() * 0.95 && cursor < width() * 1.1) {
        setScroll(scroll_ + width() * 0.85 * scale_);
    }
}

void TimelineView::resizeEvent(QResizeEvent*)
{
    const int tall = bar_->sizeHint().height();
    bar_->setGeometry(0, height() - tall, width(), tall);
    if (whole_) {
        showWholeMix();
    } else {
        setScroll(scroll_);
    }
}

void TimelineView::wheelEvent(QWheelEvent* event)
{
    const QPoint turn = event->angleDelta();
    const int delta = turn.y() ? turn.y() : turn.x();
    if (drag_.part != Part::none || !delta) {
        event->ignore();
        return;
    }
    if (event->modifiers().testFlag(Qt::ControlModifier)) {
        zoom(std::pow(0.8, delta / 120.0), event->position().x());
    } else {
        setScroll(scroll_ - delta / 120.0 * width() * 0.1 * scale_);
    }
    event->accept();
}

// ---- Editing ---------------------------------------------------------------------------------

void TimelineView::moveMarker(quint64 id, Marker marker, qint64 local)
{
    const Entry* before = model_.entry(id);
    if (!before) {
        return;
    }
    const qint64 origin = before->origin();
    model_.setMarker(id, marker, local);
    // Moving a marker moves the song within the mix. Follow it, so the song stays put on screen
    // and the marker stays under the mouse.
    if (const Entry* after = model_.entry(id)) {
        scroll_ += static_cast<double>(after->origin() - origin);
        updateBar();
        update();
    }
}

void TimelineView::setActive(const Hit& hit)
{
    if (hit != active_) {
        active_ = hit;
        emit activeChanged();
        update();
    }
}

void TimelineView::markAtCursor(Marker marker)
{
    const auto cursor = cursorInCurrent();
    const quint64 id = model_.currentEntry();
    if (!cursor) {
        return;
    }
    const qint64 local = snapped(*model_.entry(id), *cursor);
    moveMarker(id, marker, local);
    setActive({ .part = Part::marker, .id = id, .marker = marker });
    if (const Entry* e = model_.entry(id)) {
        model_.seek(e->toMix(model_.transport().playing ? *cursor : local));
    }
}

void TimelineView::addVolumePointAtCursor()
{
    const auto cursor = cursorInCurrent();
    const Entry* e = model_.entry(model_.currentEntry());
    if (!cursor || !e) {
        return;
    }
    const qint64 local = std::clamp<qint64>(snapped(*e, *cursor), 0, e->length);
    auto points = e->volume;
    const quint64 id = e->id;
    const double gain = gainOf(volumeLevel(points, local));
    const auto place = std::ranges::lower_bound(points, local, {}, &VolumePoint::at);
    const auto index = static_cast<size_t>(place - points.begin());
    if (place == points.end() || place->at != local) {
        points.insert(place, VolumePoint { local, gain });
        model_.setVolume(id, points);
    }
    setActive({ .part = Part::point, .id = id, .point = index });
}

void TimelineView::startBarAtCursor()
{
    if (const auto local = cursorInCurrent()) {
        model_.setBarStart(model_.currentEntry(), *local);
    }
}

void TimelineView::removeVolumePoint()
{
    const Entry* e = model_.entry(active_.id);
    if (active_.part != Part::point || !e || active_.point >= e->volume.size()) {
        return;
    }
    auto points = e->volume;
    const quint64 id = active_.id;
    points.erase(points.begin() + static_cast<ptrdiff_t>(active_.point));
    setActive({});
    hover_ = {};
    model_.setVolume(id, points);
}

void TimelineView::movePoint(const QPointF& p, Qt::KeyboardModifiers keys)
{
    const Entry* e = model_.entry(drag_.id);
    if (!e || drag_.point >= e->volume.size()) {
        return;
    }
    auto points = e->volume;
    const size_t i = drag_.point;
    const qint64 low = i ? points[i - 1].at + 1 : 0;
    const qint64 high = i + 1 < points.size() ? points[i + 1].at - 1 : e->length;
    const QRectF r = songRect(*e);
    const double unity = r.bottom() - levelOf(1) * r.height();
    const double level = std::abs(p.y() - unity) < 4 ? levelOf(1) : std::clamp((r.bottom() - p.y()) / r.height(), 0.0, 1.0);
    points[i] = { std::clamp(snapped(*e, qRound64(frameAt(p.x())) - e->origin(), keys), low, std::max(low, high)), std::min(2.0, gainOf(level)) };
    QToolTip::showText(mapToGlobal(p.toPoint()) + QPoint(12, 12), gainText(points[i].gain), this);
    model_.setVolume(drag_.id, points);
}

void TimelineView::mousePressEvent(QMouseEvent* event)
{
    const QPointF p = event->position();
    if (drag_.part != Part::none || !model_.isReady()) {
        return;
    }
    const Hit hit = hitTest(p);
    const bool sampleHit = hit.part == Part::sampleBody || hit.part == Part::sampleStart || hit.part == Part::sampleEnd;
    if (sampleHit) {
        model_.setCurrentSample(hit.id);
    } else if (hit.id) {
        model_.setCurrentEntry(hit.id);
    }
    if (event->button() == Qt::RightButton) {
        setActive(hit.part == Part::point ? hit : Hit {});
        if (hit.id) {
            if (!model_.transport().playing) {
                model_.seek(snappedInMix(qRound64(frameAt(p.x())), event->modifiers()));
            }
            emit menuRequested(event->globalPosition().toPoint());
        }
        return;
    }
    if (event->button() != Qt::LeftButton) {
        return;
    }
    pressed_ = p;
    setActive(hit.part == Part::marker || hit.part == Part::point ? hit : Hit {});
    switch (hit.part) {
    case Part::ruler:
        drag_ = hit;
        model_.seek(snappedInMix(qRound64(frameAt(p.x())), event->modifiers()));
        break;
    case Part::none:
    case Part::song:
        if (!model_.transport().playing) {
            model_.seek(snappedInMix(qRound64(frameAt(p.x())), event->modifiers()));
        }
        break;
    case Part::marker:
        grabbed_ = model_.entry(hit.id)->marker(hit.marker);
        drag_ = hit;
        model_.beginGesture();
        break;
    case Part::sampleBody:
        grabbed_ = model_.sample(hit.id)->start;
        drag_ = hit;
        model_.beginGesture();
        break;
    case Part::sampleStart:
        grabbed_ = model_.sample(hit.id)->trimIn;
        drag_ = hit;
        model_.beginGesture();
        break;
    case Part::sampleEnd:
        grabbed_ = model_.sample(hit.id)->trimOut;
        drag_ = hit;
        model_.beginGesture();
        break;
    case Part::fade:
    case Part::point:
        drag_ = hit;
        model_.beginGesture();
        break;
    }
    update();
}

void TimelineView::mouseMoveEvent(QMouseEvent* event)
{
    const QPointF p = event->position();
    if (drag_.part == Part::none) {
        const Hit hit = hitTest(p);
        if (hit != hover_) {
            hover_ = hit;
            updateCursor(hit);
            update();
        }
        return;
    }
    const qint64 moved = qRound64((p.x() - pressed_.x()) * scale_);
    const Qt::KeyboardModifiers keys = event->modifiers();
    switch (drag_.part) {
    case Part::ruler:
        model_.seek(snappedInMix(qRound64(frameAt(p.x())), keys));
        break;
    case Part::marker:
        if (const Entry* e = model_.entry(drag_.id)) {
            moveMarker(drag_.id, drag_.marker, snapped(*e, grabbed_ + moved, keys));
        }
        break;
    case Part::point:
        movePoint(p, keys);
        break;
    case Part::fade:
        if (const Entry* e = model_.entry(drag_.id)) {
            const QRectF r = songRect(*e);
            const double a = drag_.fadeIn ? r.left() : x(static_cast<double>(e->toMix(e->marker(Marker::outro))));
            const double b = drag_.fadeIn ? x(static_cast<double>(e->toMix(e->marker(Marker::intro)))) : r.right();
            Fade fade = drag_.fadeIn ? e->fadeIn : e->fadeOut;
            fade.u[1] = std::clamp((p.x() - a) / std::max(1.0, b - a), fade.u[0], fade.u[2]);
            fade.gain[1] = std::clamp((r.bottom() - p.y()) / r.height(), 0.0, 1.0);
            model_.setFade(drag_.id, drag_.fadeIn, fade);
        }
        break;
    case Part::sampleBody:
        model_.moveSample(drag_.id, snappedInMix(std::max<qint64>(0, grabbed_ + moved), keys));
        break;
    case Part::sampleStart:
        if (const Sample* s = model_.sample(drag_.id)) {
            const qint64 origin = s->start - s->trimIn; // stays where it is
            model_.trimSample(drag_.id, snappedInMix(origin + grabbed_ + moved, keys) - origin, s->trimOut);
        }
        break;
    case Part::sampleEnd:
        if (const Sample* s = model_.sample(drag_.id)) {
            const qint64 origin = s->start - s->trimIn;
            model_.trimSample(drag_.id, s->trimIn, snappedInMix(origin + grabbed_ + moved, keys) - origin);
        }
        break;
    default:
        break;
    }
}

void TimelineView::mouseReleaseEvent(QMouseEvent* event)
{
    if (event->button() != Qt::LeftButton || drag_.part == Part::none) {
        return;
    }
    const bool gesture = drag_.part != Part::ruler;
    drag_ = {};
    if (gesture) {
        model_.endGesture(true);
    }
    setScroll(scroll_);
}

void TimelineView::mouseDoubleClickEvent(QMouseEvent* event)
{
    const QPointF p = event->position();
    const Hit hit = hitTest(p);
    const Entry* e = model_.entry(hit.id);
    if (event->button() != Qt::LeftButton || !e || hit.part != Part::song) {
        mousePressEvent(event);
        return;
    }
    // Add a volume point where the mouse is, and let it be dragged at once.
    const qint64 at = std::clamp<qint64>(snapped(*e, qRound64(frameAt(p.x())) - e->origin(), event->modifiers()), 0, e->length);
    auto points = e->volume;
    const double gain = gainOf(volumeLevel(points, at));
    const auto place = std::ranges::lower_bound(points, at, {}, &VolumePoint::at);
    if (place != points.end() && place->at == at) {
        return;
    }
    drag_ = { .part = Part::point, .id = e->id, .point = static_cast<size_t>(place - points.begin()) };
    points.insert(place, VolumePoint { at, gain });
    model_.setCurrentEntry(drag_.id);
    model_.beginGesture();
    model_.setVolume(drag_.id, points);
    setActive(drag_);
    movePoint(p, event->modifiers());
}

void TimelineView::leaveEvent(QEvent*)
{
    if (drag_.part == Part::none) {
        hover_ = {};
        update();
    }
}

void TimelineView::keyPressEvent(QKeyEvent* event)
{
    if (event->key() == Qt::Key_Escape && drag_.part != Part::none) {
        const bool gesture = drag_.part != Part::ruler;
        drag_ = {};
        if (gesture) {
            model_.endGesture(false);
        }
        setScroll(scroll_);
        return;
    }
    QWidget::keyPressEvent(event);
}

// Moves the last used volume point, as far as its neighbours let it.
void TimelineView::placePoint(qint64 local)
{
    const Entry* e = model_.entry(active_.id);
    auto points = e->volume;
    const size_t i = active_.point;
    const qint64 low = i ? points[i - 1].at + 1 : 0;
    const qint64 high = i + 1 < points.size() ? points[i + 1].at - 1 : e->length;
    points[i].at = std::clamp(local, low, std::max(low, high));
    model_.setVolume(active_.id, points);
}

void TimelineView::nudgeToStep(bool forward)
{
    const Entry* e = model_.entry(active_.id);
    const bool point = e && active_.part == Part::point && active_.point < e->volume.size();
    const bool marker = e && active_.part == Part::marker;
    const qint64 cursor = model_.transport().position;
    // At the place where one song ends and another starts, going on means the other one.
    const Entry* song = marker || point ? e : songAt(std::max<qint64>(0, cursor + (forward ? 2 : -2)));
    const BeatGrid* grid = song ? model_.beats(song->id) : nullptr;
    if (drag_.part != Part::none || !grid) {
        return;
    }
    if (marker) {
        moveMarker(song->id, active_.marker, grid->next(song->marker(active_.marker), step_, forward));
        setScroll(scroll_);
    } else if (point) {
        placePoint(grid->next(song->volume[active_.point].at, step_, forward));
    } else {
        const qint64 to = song->toMix(grid->next(cursor - song->origin(), step_, forward));
        model_.seek(std::clamp<qint64>(to, 0, model_.mixLength()));
    }
}

void TimelineView::nudge(qint64 frames)
{
    const Entry* e = model_.entry(active_.id);
    if (drag_.part != Part::none) {
        return;
    }
    if (e && active_.part == Part::marker) {
        moveMarker(active_.id, active_.marker, e->marker(active_.marker) + frames);
        setScroll(scroll_);
    } else if (e && active_.part == Part::point && active_.point < e->volume.size()) {
        placePoint(e->volume[active_.point].at + frames);
    } else {
        model_.seek(std::clamp<qint64>(model_.transport().position + frames, 0, model_.mixLength()));
    }
}

void TimelineView::updateCursor(const Hit& hit)
{
    QString tip;
    switch (hit.part) {
    case Part::marker:
        setCursor(Qt::SizeHorCursor);
        tip = hit.marker == Marker::intro ? tr("Intro: the song before reaches its outro here")
            : hit.marker == Marker::outro ? tr("Outro: the next song reaches its intro here")
            : hit.marker == Marker::in    ? tr("Start of the song")
                                          : tr("End of the song");
        break;
    case Part::sampleStart:
    case Part::sampleEnd:
        setCursor(Qt::SizeHorCursor);
        break;
    case Part::fade:
        setCursor(Qt::SizeAllCursor);
        tip = tr("Bend the fade");
        break;
    case Part::point:
        setCursor(Qt::SizeAllCursor);
        tip = tr("Volume point");
        break;
    case Part::sampleBody:
        setCursor(Qt::OpenHandCursor);
        break;
    default:
        unsetCursor();
    }
    setToolTip(tip);
}

// ---- Dropping library items ------------------------------------------------------------------

void TimelineView::dragEnterEvent(QDragEnterEvent* event)
{
    if (event->mimeData()->hasFormat(QString::fromLatin1(trackMime))) {
        event->acceptProposedAction();
    }
}

void TimelineView::dragMoveEvent(QDragMoveEvent* event)
{
    event->acceptProposedAction();
}

void TimelineView::dropEvent(QDropEvent* event)
{
    const auto ids = idsFrom(event->mimeData(), trackMime);
    const double frame = std::max(0.0, frameAt(event->position().x()));
    QList<quint64> songs;
    for (const quint64 id : ids) {
        const Track* t = model_.track(id);
        if (t && t->sample) {
            model_.addSample(id, snappedInMix(qRound64(frame), event->modifiers()));
        } else if (t) {
            songs.append(id);
        }
    }
    // Songs go in front of the first one whose middle is to the right of the mouse.
    const auto& entries = model_.entries();
    const auto next = std::ranges::find_if(entries, [&](const Entry& e) { return static_cast<double>(e.start + e.end) / 2 > frame; });
    model_.addToMix(songs, static_cast<int>(next - entries.begin()));
    event->acceptProposedAction();
}

}
