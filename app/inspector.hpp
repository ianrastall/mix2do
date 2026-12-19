#pragma once

#include <QStackedWidget>

class QComboBox;
class QDoubleSpinBox;
class QLabel;

namespace mix2do {
class MainViewModel;
}

namespace mix2do::ui {

// One row of controls for the chosen song or sample.
class Inspector final : public QStackedWidget {
    Q_OBJECT

public:
    explicit Inspector(MainViewModel& model, QWidget* parent = nullptr);

private:
    QWidget* songPage();
    QWidget* samplePage();
    void refresh();
    void applySample();

    MainViewModel& model_;
    QLabel* songTitle_ = nullptr;
    QLabel* songPlace_ = nullptr;
    QDoubleSpinBox* songGain_ = nullptr;
    QComboBox* fadeIn_ = nullptr;
    QComboBox* fadeOut_ = nullptr;
    QLabel* sampleTitle_ = nullptr;
    QDoubleSpinBox* sampleGain_ = nullptr;
    QDoubleSpinBox* sampleFadeIn_ = nullptr;
    QDoubleSpinBox* sampleFadeOut_ = nullptr;
};

}
