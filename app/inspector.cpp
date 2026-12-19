#include "inspector.hpp"

#include <mix2do/main_view_model.hpp>

#include <QComboBox>
#include <QDoubleSpinBox>
#include <QHBoxLayout>
#include <QLabel>
#include <QSignalBlocker>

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

QHBoxLayout* row(QWidget* page)
{
    auto* layout = new QHBoxLayout(page);
    layout->setContentsMargins(12, 8, 12, 8);
    layout->setSpacing(8);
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
    row(empty)->addWidget(plainLabel(empty, tr("Choose a song or sample to change it")));
    addWidget(empty);
    addWidget(songPage());
    addWidget(samplePage());
    setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Fixed);
    connect(&model_, &MainViewModel::currentChanged, this, &Inspector::refresh);
    refresh();
}

QWidget* Inspector::songPage()
{
    auto* page = new QWidget(this);
    auto* layout = row(page);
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
    return page;
}

QWidget* Inspector::samplePage()
{
    auto* page = new QWidget(this);
    auto* layout = row(page);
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
