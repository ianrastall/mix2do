#include "main_window.hpp"

#include <mix2do/main_view_model.hpp>

#include <titania/application.hpp>

#include <QApplication>
#include <QCommandLineParser>
#include <QFileInfo>
#include <QTemporaryDir>
#include <QTimer>

#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>

#include <memory>

namespace {

// Two copies would write the same library and mix, so the second one brings the first forward.
bool alreadyRunning()
{
    CreateMutexW(nullptr, FALSE, L"Local\\Titania.Mix2DO"); // held until the process ends
    if (GetLastError() != ERROR_ALREADY_EXISTS) {
        return false;
    }
    EnumWindows([](HWND window, LPARAM) -> BOOL {
        wchar_t title[512] {};
        GetWindowTextW(window, title, 512);
        const QString text = QString::fromWCharArray(title);
        if (!IsWindowVisible(window) || text.startsWith(QStringLiteral("Settings"))
            || (text != QStringLiteral("Mix2DO") && !text.endsWith(QStringLiteral(" - Mix2DO")))) {
            return TRUE;
        }
        if (IsIconic(window)) {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
        return FALSE;
    }, 0);
    return true;
}

}

int main(int argc, char* argv[])
{
    const titania::AppIdentity identity{
        QStringLiteral("Mix2DO"),
        QStringLiteral("Titania.Mix2DO"),
        mix2do::MainViewModel::applicationVersion(),
        QStringLiteral("Unlicense"),
    };
    titania::prepareProcess(identity);
    QApplication app(argc, argv);
    titania::initialize(app, identity);

    QCommandLineParser arguments;
    arguments.addHelpOption();
    arguments.addVersionOption();
    QCommandLineOption smokeTest(QStringLiteral("smoke-test"));
    QCommandLineOption dataFolder(QStringLiteral("data"), {}, QStringLiteral("folder"));
    QCommandLineOption silent(QStringLiteral("silent"));
    for (QCommandLineOption* option : { &smokeTest, &dataFolder, &silent }) {
        option->setFlags(QCommandLineOption::HiddenFromHelp);
        arguments.addOption(*option);
    }
    arguments.process(app);

    // Tests and trials use their own data and leave the settings alone.
    const bool smoke = arguments.isSet(smokeTest);
    const bool persistent = !smoke && !arguments.isSet(dataFolder);
    if (persistent && alreadyRunning()) {
        return 0;
    }
    std::unique_ptr<QTemporaryDir> sandbox;
    QString data = arguments.isSet(dataFolder) ? QFileInfo(arguments.value(dataFolder)).absoluteFilePath() : QString();
    if (smoke) {
        sandbox = std::make_unique<QTemporaryDir>();
        if (!sandbox->isValid()) {
            return 1;
        }
        data = sandbox->path();
    }

    mix2do::MainViewModel model;
    mix2do::ui::MainWindow window(model, persistent);
    window.show();
    int smokeResult = 1;
    if (smoke) {
        QObject::connect(&model, &mix2do::MainViewModel::ready, &window, [&] {
            smokeResult = window.smokeTest() ? 0 : 1;
            window.close();
        });
        QTimer::singleShot(15'000, &app, [&] { app.exit(1); });
    }
    model.start(data, smoke || arguments.isSet(silent));
    const int result = app.exec();
    return smoke ? smokeResult : result;
}
