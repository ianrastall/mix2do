#pragma once

#include <QStackedWidget>

class QComboBox;
class QDoubleSpinBox;
class QHBoxLayout;
class QLabel;
class QSpinBox;

namespace mix2do {
class MainViewModel;
}

namespace mix2do::ui {

// The controls for the chosen song or sample: for a song, a second row for its beats.
class Inspector final : public QStackedWidget {
    Q_OBJECT

public:
    explicit Inspector(MainViewModel& model, QWidget* parent = nullptr);

signals:
    // The song's bars should start where the cursor is.
    void barStartWanted();

private:
    QWidget* songPage();
    QHBoxLayout* beatRow(QWidget* page);
    QWidget* samplePage();
    void refresh();
    void refreshBeats();
    void applySample();

    MainViewModel& model_;
    QLabel* songTitle_ = nullptr;
    QLabel* songPlace_ = nullptr;
    QDoubleSpinBox* songGain_ = nullptr;
    QComboBox* fadeIn_ = nullptr;
    QComboBox* fadeOut_ = nullptr;
    QComboBox* beatSource_ = nullptr;
    QDoubleSpinBox* tempo_ = nullptr;
    QSpinBox* beatsInBar_ = nullptr;
    QLabel* sampleTitle_ = nullptr;
    QDoubleSpinBox* sampleGain_ = nullptr;
    QDoubleSpinBox* sampleFadeIn_ = nullptr;
    QDoubleSpinBox* sampleFadeOut_ = nullptr;
};

}
