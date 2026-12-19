#include "main_window.hpp"

#include <mix2do/main_view_model.hpp>

#include <titania/application.hpp>
#include <titania/icons.hpp>
#include <titania/settings_window.hpp>

#include <QAction>
#include <QApplication>
#include <QCloseEvent>
#include <QLabel>
#include <QMenuBar>
#include <QScreen>
#include <QSettings>
#include <QStatusBar>

mix2do::ui::MainWindow::MainWindow(MainViewModel& viewModel, QWidget* parent)
    : QMainWindow(parent)
    , viewModel_(viewModel)
{
    setWindowTitle(titania::identity().name);
    setMinimumSize(800, 500);

    auto* content = new QWidget(this);
    content->setBackgroundRole(QPalette::Base);
    content->setAutoFillBackground(true);
    setCentralWidget(content);

    status_ = new QLabel(viewModel_.status(), this);
    statusBar()->addWidget(status_, 1);
    connect(&viewModel_, &MainViewModel::statusChanged, this, [this] { status_->setText(viewModel_.status()); });

    buildMenus();
    restoreLayout();
}

void mix2do::ui::MainWindow::buildMenus()
{
    QMenu* file = menuBar()->addMenu(QStringLiteral("&File"));
    QAction* settings = file->addAction(titania::fluentIcon(titania::glyph::settings), QStringLiteral("Settings"));
    settings->setShortcut(QKeySequence(Qt::CTRL | Qt::Key_Comma));
    connect(settings, &QAction::triggered, this, &MainWindow::showSettings);
    file->addSeparator();
    QAction* exit = file->addAction(QStringLiteral("E&xit"));
    connect(exit, &QAction::triggered, this, &QWidget::close);

    QMenu* help = menuBar()->addMenu(QStringLiteral("&Help"));
    QAction* about = help->addAction(QStringLiteral("&About %1").arg(titania::identity().name));
    connect(about, &QAction::triggered, this, [this] { titania::showAbout(this); });
}

void mix2do::ui::MainWindow::showSettings()
{
    if (!settings_) {
        settings_ = new titania::SettingsWindow(this);
    }
    settings_->present();
}

void mix2do::ui::MainWindow::restoreLayout()
{
    const QSettings settings;
    if (restoreGeometry(settings.value(QStringLiteral("window/geometry")).toByteArray())) {
        restoreState(settings.value(QStringLiteral("window/state")).toByteArray());
        return;
    }
    resize(1280, 800);
    if (const QScreen* screen = QApplication::primaryScreen()) {
        move(screen->availableGeometry().center() - rect().center());
    }
}

void mix2do::ui::MainWindow::closeEvent(QCloseEvent* event)
{
    QSettings settings;
    settings.setValue(QStringLiteral("window/geometry"), saveGeometry());
    settings.setValue(QStringLiteral("window/state"), saveState());
    if (settings_) {
        settings_->close();
    }
    event->accept();
}

bool mix2do::ui::MainWindow::smokeTest()
{
    const auto menus = menuBar()->actions();
    if (menus.size() != 2 || status_->text() != QStringLiteral("Ready")) {
        return false;
    }
    showSettings();
    const bool settingsShown = settings_ && settings_->isVisible()
        && settings_->windowTitle() == QStringLiteral("Settings - %1").arg(titania::identity().name);
    settings_->close();
    return settingsShown;
}
