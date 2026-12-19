#include "inspector.hpp"

#include <mix2do/main_view_model.hpp>

#include <QComboBox>
#include <QDoubleSpinBox>
#include <QHBoxLayout>
#include <QLabel>
#include <QPushButton>
#include <QSignalBlocker>
#include <QSpinBox>
#include <QVBoxLayout>

#include <algorithm>

namespace mix2do::ui {

namespace {

QLabel* plainLabel(QWidget* parent, const QString& text = {})
{
    auto* label = new QLabel(text, parent);
    label->setTextFormat(Qt::PlainText);
    return label;
}

// A title that gives way when the row is narrow.
QLabel* titleLabel(QWidget* parent)
{
    auto* label = plainLabel(parent);
    label->setMinimumWidth(80);
    label->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Preferred);
    return label;
}

QVBoxLayout* rows(QWidget* page)
{
    auto* layout = new QVBoxLayout(page);
    layout->setContentsMargins(12, 8, 12, 8);
    layout->setSpacing(8);
    return layout;
}

QHBoxLayout* row(QVBoxLayout* rows)
{
    auto* layout = new QHBoxLayout;
    layout->setSpacing(8);
    rows->addLayout(layout);
    return layout;
}

void addField(QHBoxLayout* layout, const QString& name, QWidget* field)
{
    auto* label = new QLabel(name, field->parentWidget());
    label->setBuddy(field);
    layout->addSpacing(8);
    layout->addWidget(label);
    layout->addWidget(field);
}

QDoubleSpinBox* spin(QWidget* parent, double low, double high, double step, const QString& unit)
{
    auto* box = new QDoubleSpinBox(parent);
    box->setRange(low, high);
    box->setSingleStep(step);
    box->setDecimals(1);
    box->setSuffix(unit);
    box->setKeyboardTracking(false);
    return box;
}

void put(QDoubleSpinBox* box, double value)
{
    const QSignalBlocker block(box);
    box->setValue(value);
}

double seconds(qint64 frames)
{
    return static_cast<double>(frames) / static_cast<double>(sampleRate);
}

}

Inspector::Inspector(MainViewModel& model, QWidget* parent)
    : QStackedWidget(parent)
    , model_(model)
{
    auto* empty = new QWidget(this);
    row(rows(empty))->addWidget(plainLabel(empty, tr("Choose a song or sample to change it")));
    addWidget(empty);
    addWidget(songPage());
    addWidget(samplePage());
    setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Fixed);
    connect(&model_, &MainViewModel::currentChanged, this, &Inspector::refresh);
    connect(&model_, &MainViewModel::waveformsChanged, this, &Inspector::refreshBeats);
    refresh();
}

QWidget* Inspector::songPage()
{
    auto* page = new QWidget(this);
    auto* both = rows(page);
    auto* layout = row(both);
    songTitle_ = titleLabel(page);
    layout->addWidget(songTitle_, 1);
    songPlace_ = plainLabel(page);
    layout->addWidget(songPlace_);
    songGain_ = spin(page, -24, 12, 0.5, tr(" dB"));
    addField(layout, tr("&Gain"), songGain_);
    fadeIn_ = new QComboBox(page);
    fadeOut_ = new QComboBox(page);
    for (QComboBox* box : { fadeIn_, fadeOut_ }) {
        box->addItems(MainViewModel::fadeShapeNames());
        box->setPlaceholderText(tr("Bent"));
        box->setSizeAdjustPolicy(QComboBox::AdjustToContents);
    }
    addField(layout, tr("Fade i&n"), fadeIn_);
    addField(layout, tr("Fade ou&t"), fadeOut_);
    connect(songGain_, &QDoubleSpinBox::valueChanged, this, [this](double db) { model_.setGain(model_.currentEntry(), db); });
    connect(fadeIn_, &QComboBox::activated, this, [this](int shape) { model_.setFadeShape(model_.currentEntry(), true, shape); });
    connect(fadeOut_, &QComboBox::activated, this, [this](int shape) { model_.setFadeShape(model_.currentEntry(), false, shape); });
    both->addLayout(beatRow(page));
    return page;
}

QHBoxLayout* Inspector::beatRow(QWidget* page)
{
    auto* layout = new QHBoxLayout;
    layout->setSpacing(8);
    const auto button = [&](const QString& text, const QString& tip, auto run) {
        auto* b = new QPushButton(text, page);
        b->setToolTip(tip);
        connect(b, &QPushButton::clicked, this, run);
        layout->addWidget(b);
    };
    beatSource_ = new QComboBox(page);
    beatSource_->addItems({ tr("Follow the song"), tr("Steady tempo") });
    beatSource_->setToolTip(tr("Follow the song: the beats found in it, also where it speeds up or slows down\nSteady tempo: beats at equal distances"));
    auto* source = new QLabel(tr("&Beats"), page);
    source->setBuddy(beatSource_);
    layout->addWidget(source);
    layout->addWidget(beatSource_);
    layout->addSpacing(8);
    tempo_ = spin(page, 0, 400, 0.1, tr(" BPM"));
    tempo_->setDecimals(2);
    tempo_->setToolTip(tr("A tempo typed here is kept steadily"));
    addField(layout, tr("T&empo"), tempo_);
    button(tr("Halve"), tr("Use half the tempo"), [this] { model_.scaleTempo(model_.currentEntry(), false); });
    button(tr("Double"), tr("Use twice the tempo"), [this] { model_.scaleTempo(model_.currentEntry(), true); });
    beatsInBar_ = new QSpinBox(page);
    beatsInBar_->setRange(1, 16);
    beatsInBar_->setKeyboardTracking(false);
    addField(layout, tr("Beats in a ba&r"), beatsInBar_);
    layout->addSpacing(8);
    button(tr("Bar starts here"), tr("Start a bar at the cursor (B)"), [this] { emit barStartWanted(); });
    layout->addStretch(1);
    connect(beatSource_, &QComboBox::activated, this, [this](int steady) { model_.setSteady(model_.currentEntry(), steady == 1); });
    connect(tempo_, &QDoubleSpinBox::valueChanged, this, [this](double bpm) { model_.setTempo(model_.currentEntry(), bpm); });
    connect(beatsInBar_, &QSpinBox::valueChanged, this, [this](int count) { model_.setBeatsInBar(model_.currentEntry(), count); });
    return layout;
}

void Inspector::refreshBeats()
{
    const Entry* e = model_.entry(model_.currentEntry());
    if (!e) {
        return;
    }
    const BeatGrid* grid = model_.beats(e->id);
    beatSource_->setCurrentIndex(e->beats.bpm > 0 ? 1 : 0);
    // The box shows this text at 0.
    tempo_->setSpecialValueText(grid ? tr("None found") : tr("Not known yet"));
    put(tempo_, grid ? grid->bpm() : 0);
    const QSignalBlocker block(beatsInBar_);
    beatsInBar_->setValue(e->beats.bar);
}

QWidget* Inspector::samplePage()
{
    auto* page = new QWidget(this);
    auto* layout = row(rows(page));
    sampleTitle_ = titleLabel(page);
    layout->addWidget(sampleTitle_, 1);
    sampleGain_ = spin(page, -24, 12, 0.5, tr(" dB"));
    sampleFadeIn_ = spin(page, 0, 3600, 0.1, tr(" s"));
    sampleFadeOut_ = spin(page, 0, 3600, 0.1, tr(" s"));
    addField(layout, tr("&Gain"), sampleGain_);
    addField(layout, tr("Fade i&n"), sampleFadeIn_);
    addField(layout, tr("Fade ou&t"), sampleFadeOut_);
    for (QDoubleSpinBox* box : { sampleGain_, sampleFadeIn_, sampleFadeOut_ }) {
        connect(box, &QDoubleSpinBox::valueChanged, this, &Inspector::applySample);
    }
    return page;
}

void Inspector::refresh()
{
    if (const Entry* e = model_.entry(model_.currentEntry())) {
        songTitle_->setText(e->artist.isEmpty() ? e->title : tr("%1 - %2").arg(e->artist, e->title));
        songTitle_->setToolTip(songTitle_->text());
        const auto& entries = model_.entries();
        const auto at = std::ranges::find(entries, e->id, &Entry::id);
        const QString starts = tr("Starts at %1").arg(formatTime(e->start, true));
        songPlace_->setText(at == entries.begin()
                ? starts
                : tr("%1, %2 s with the song before").arg(starts).arg(seconds((at - 1)->end - e->start), 0, 'f', 1));
        put(songGain_, e->gainDb);
        fadeIn_->setCurrentIndex(MainViewModel::fadeShape(true, e->fadeIn));
        fadeOut_->setCurrentIndex(MainViewModel::fadeShape(false, e->fadeOut));
        refreshBeats();
        setCurrentIndex(1);
    } else if (const Sample* s = model_.sample(model_.currentSample())) {
        sampleTitle_->setText(s->title);
        put(sampleGain_, s->gainDb);
        put(sampleFadeIn_, seconds(s->fadeIn));
        put(sampleFadeOut_, seconds(s->fadeOut));
        setCurrentIndex(2);
    } else {
        setCurrentIndex(0);
    }
}

void Inspector::applySample()
{
    const Sample* s = model_.sample(model_.currentSample());
    if (!s) {
        return;
    }
    // Both fades have to fit in what is left of the sample; the one being changed wins.
    const qint64 length = s->end - s->start;
    const auto frames = [length](const QDoubleSpinBox* box) {
        return std::clamp<qint64>(qRound64(box->value() * static_cast<double>(sampleRate)), 0, length);
    };
    qint64 in = frames(sampleFadeIn_);
    qint64 out = frames(sampleFadeOut_);
    if (sender() == sampleFadeOut_) {
        in = std::min(in, length - out);
    } else {
        out = std::min(out, length - in);
    }
    model_.setSample(s->id, sampleGain_->value(), in, out);
}

}
