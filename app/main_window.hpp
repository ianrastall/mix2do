#pragma once

#include <QMainWindow>
#include <QPointer>

class QLabel;

namespace titania {
class SettingsWindow;
}

namespace mix2do {
class MainViewModel;
}

namespace mix2do::ui {

class MainWindow final : public QMainWindow {
    Q_OBJECT

public:
    explicit MainWindow(MainViewModel& viewModel, QWidget* parent = nullptr);

    // Exercises the menus and the settings window; used by the offscreen app.smoke test.
    [[nodiscard]] bool smokeTest();

protected:
    void closeEvent(QCloseEvent* event) override;

private:
    void buildMenus();
    void showSettings();
    void restoreLayout();

    MainViewModel& viewModel_;
    QLabel* status_ = nullptr;
    QPointer<titania::SettingsWindow> settings_;
};

}
