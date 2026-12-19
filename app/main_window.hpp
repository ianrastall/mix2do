#pragma once

#include <QMainWindow>
#include <QPointer>

#include <functional>

class QAction;
class QActionGroup;
class QComboBox;
class QLabel;
class QLineEdit;
class QMenu;
class QProgressBar;
class QTableView;
class QToolButton;

namespace ads {
class CDockManager;
class CDockWidget;
}

namespace titania {
class SettingsWindow;
}

namespace mix2do {
class LibraryFilter;
class MainViewModel;
}

namespace mix2do::ui {

class Inspector;
class MessageStrip;
class TimelineView;

class MainWindow final : public QMainWindow {
    Q_OBJECT

public:
    // Settings and layout are read and kept only when `persistent`.
    explicit MainWindow(MainViewModel& model, bool persistent, QWidget* parent = nullptr);

    // Exercises the panes, the menus and the settings window; used by the offscreen app.smoke test.
    [[nodiscard]] bool smokeTest();

protected:
    void closeEvent(QCloseEvent* event) override;
    void dragEnterEvent(QDragEnterEvent* event) override;
    void dropEvent(QDropEvent* event) override;

private:
    QAction* command(QMenu* menu, const QString& text, const QKeySequence& key, std::function<void()> run, char16_t glyph = 0);
    void buildPanes();
    void buildMenus();
    void buildSongMenu();
    void buildBeatCommands(QMenu* edit, QMenu* view);
    void keepBeatSettings();
    void buildToolBar();
    void buildStatusBar();
    void refreshCommands();
    void refreshTransport();
    void refreshSegue();
    void refreshTitle();
    void refreshProgress();
    void refreshMissing();
    void selectCurrentRow();
    [[nodiscard]] QList<quint64> chosenTracks() const;
    [[nodiscard]] QList<quint64> chosenEntries() const;
    void addToMix();
    void removeFromMix();
    void moveCurrent(int by);
    void previewSegue(qsizetype row);
    void stepSegue(int by);
    void importAudio(bool samples);
    void importFolder();
    // Runs `go` at once, or after asking when the mix has changes that are not in a file.
    void replaceMix(const QString& question, const std::function<void()>& go);
    void openMix();
    void saveMix(bool as);
    void exportMix();
    void showSettings();
    void restoreSaved();
    void saveAndStop();
    void finishClosing();

    MainViewModel& model_;
    const bool persistent_;
    ads::CDockManager* docks_ = nullptr;
    ads::CDockWidget* libraryDock_ = nullptr;
    ads::CDockWidget* playlistDock_ = nullptr;
    MessageStrip* message_ = nullptr;
    MessageStrip* missing_ = nullptr; // shown while files of the mix are gone
    QStringList missingFiles_;
    TimelineView* timeline_ = nullptr;
    Inspector* inspector_ = nullptr;
    QLineEdit* filter_ = nullptr;
    LibraryFilter* libraryRows_ = nullptr;
    QTableView* library_ = nullptr;
    QTableView* playlist_ = nullptr;
    QLabel* status_ = nullptr;
    QLabel* time_ = nullptr;
    QProgressBar* progress_ = nullptr;
    QToolButton* cancel_ = nullptr;
    QMenu* songMenu_ = nullptr;
    QAction *save_ = nullptr, *saveAs_ = nullptr, *export_ = nullptr, *copyList_ = nullptr;
    QAction *undo_ = nullptr, *redo_ = nullptr, *addToMix_ = nullptr, *removeTracks_ = nullptr;
    QAction *start_ = nullptr, *play_ = nullptr;
    QAction *previewBefore_ = nullptr, *preview_ = nullptr, *previewNext_ = nullptr;
    QAction *zoomIn_ = nullptr, *zoomOut_ = nullptr, *wholeMix_ = nullptr, *showSong_ = nullptr, *showSegue_ = nullptr;
    QAction *addPoint_ = nullptr, *removePoint_ = nullptr, *resetVolume_ = nullptr;
    QAction *moveUp_ = nullptr, *moveDown_ = nullptr, *removeEntry_ = nullptr;
    QList<QAction*> atCursor_; // need the cursor inside the chosen song
    QList<QAction*> fades_;
    QAction *snap_ = nullptr, *showBeats_ = nullptr, *followSong_ = nullptr, *steady_ = nullptr;
    QActionGroup* steps_ = nullptr;
    QComboBox* step_ = nullptr;
    QMenu* beats_ = nullptr;
    QPointer<titania::SettingsWindow> settings_;
    bool syncing_ = false;
    bool layoutReady_ = false, closing_ = false, saving_ = false, stopped_ = false;
};

}
