#include "main_window.hpp"

#include "inspector.hpp"
#include "message_strip.hpp"
#include "status_icon.hpp"
#include "timeline_view.hpp"

#include <mix2do/main_view_model.hpp>
#include <mix2do/models.hpp>

#include <titania/application.hpp>
#include <titania/docking.hpp>
#include <titania/icons.hpp>
#include <titania/settings.hpp>
#include <titania/settings_window.hpp>
#include <titania/theme.hpp>

#include <DockAreaWidget.h>
#include <DockManager.h>
#include <DockWidget.h>
#include <IconProvider.h>

#include <QAbstractButton>
#include <QAction>
#include <QActionGroup>
#include <QCheckBox>
#include <QClipboard>
#include <QCloseEvent>
#include <QComboBox>
#include <QDragEnterEvent>
#include <QFileDialog>
#include <QFileInfo>
#include <QFutureWatcher>
#include <QGuiApplication>
#include <QHeaderView>
#include <QLabel>
#include <QLineEdit>
#include <QMenuBar>
#include <QMessageBox>
#include <QMimeData>
#include <QProgressBar>
#include <QPushButton>
#include <QScreen>
#include <QStatusBar>
#include <QStyledItemDelegate>
#include <QTableView>
#include <QToolBar>
#include <QToolButton>
#include <QVBoxLayout>

#include <algorithm>

namespace mix2do::ui {

namespace {

constexpr char16_t glyphStart = 0xE892;
constexpr char16_t glyphEarlier = 0xE76B;
constexpr char16_t glyphLater = 0xE76C;
constexpr char16_t glyphZoomIn = 0xE8A3;
constexpr char16_t glyphZoomOut = 0xE71F;
constexpr char16_t glyphWhole = 0xE9A6;
const QString levelKey = QStringLiteral("audio/levelSongs");
const QString snapKey = QStringLiteral("beats/snap");
const QString stepKey = QStringLiteral("beats/step");
const QString showBeatsKey = QStringLiteral("beats/show");
const QString geometryKey = QStringLiteral("window/geometry");
const QString docksKey = QStringLiteral("window/docks");

ads::CDockWidget* pane(ads::CDockManager& manager, const QString& name, const QString& title, QWidget* contents)
{
    auto* dock = new ads::CDockWidget(&manager, title);
    dock->setObjectName(name);
    contents->setBackgroundRole(QPalette::Window);
    contents->setAutoFillBackground(true);
    dock->setWidget(contents, ads::CDockWidget::ForceNoScrollArea);
    dock->setMinimumSizeHintMode(ads::CDockWidget::MinimumSizeHintFromContent);
    return dock;
}

// Puts a warning icon before the title of a song whose file is gone.
class TitleDelegate final : public QStyledItemDelegate {
public:
    using QStyledItemDelegate::QStyledItemDelegate;

protected:
    void initStyleOption(QStyleOptionViewItem* option, const QModelIndex& index) const override
    {
        QStyledItemDelegate::initStyleOption(option, index);
        if (index.data(missingRole).toBool()) {
            const QPixmap pixmap = statusPixmap(titania::glyph::warning, titania::colors::warning);
            QIcon icon(pixmap);
            icon.addPixmap(pixmap, QIcon::Selected);
            option->features |= QStyleOptionViewItem::HasDecoration;
            option->decorationSize = { 16, 16 };
            option->icon = icon;
        }
    }
};

QTableView* table(QWidget* parent, const QString& name, const QString& title, QAbstractItemModel* model, std::initializer_list<int> widths)
{
    auto* view = new QTableView(parent);
    view->setObjectName(name);
    view->setAccessibleName(title);
    view->setModel(model);
    view->setSelectionBehavior(QAbstractItemView::SelectRows);
    view->setSelectionMode(QAbstractItemView::ExtendedSelection);
    view->setAlternatingRowColors(true);
    view->setShowGrid(false);
    view->setWordWrap(false);
    view->setTabKeyNavigation(false);
    view->verticalHeader()->hide();
    view->verticalHeader()->setDefaultSectionSize(28);
    view->horizontalHeader()->setHighlightSections(false);
    view->setContextMenuPolicy(Qt::CustomContextMenu);
    int column = 0;
    for (const int width : widths) {
        view->setColumnWidth(column++, width);
    }
    return view;
}

}

MainWindow::MainWindow(MainViewModel& model, bool persistent, QWidget* parent)
    : QMainWindow(parent)
    , model_(model)
    , persistent_(persistent)
{
    setMinimumSize(800, 500);
    setAcceptDrops(true);
    buildPanes();
    buildMenus();
    buildToolBar();
    buildStatusBar();

    connect(&model_, &MainViewModel::problem, this,
        [this](const QString& title, const QString& text) { message_->show(title, text); });
    connect(&model_, &MainViewModel::statusChanged, this, [this] { status_->setText(model_.status()); });
    connect(&model_, &MainViewModel::progressChanged, this, &MainWindow::refreshProgress);
    connect(&model_, &MainViewModel::mixPathChanged, this, &MainWindow::refreshTitle);
    connect(&model_, &MainViewModel::missingChanged, this, &MainWindow::refreshMissing);
    connect(&model_, &MainViewModel::projectChanged, this, &MainWindow::refreshMissing);
    connect(&model_, &MainViewModel::ready, this, [this] {
        refreshTitle();
        refreshCommands();
    });
    connect(&model_, &MainViewModel::currentChanged, this, [this] {
        selectCurrentRow();
        refreshCommands();
    });
    connect(&model_, &MainViewModel::transportChanged, this, &MainWindow::refreshTransport);
    connect(&model_, &MainViewModel::stopped, this, [this] {
        stopped_ = true;
        finishClosing();
    });
    connect(timeline_, &TimelineView::activeChanged, this, &MainWindow::refreshCommands);
    connect(inspector_, &Inspector::barStartWanted, timeline_, &TimelineView::startBarAtCursor);

    resize(1280, 800);
    if (const QScreen* screen = QGuiApplication::primaryScreen()) {
        move(screen->availableGeometry().center() - rect().center());
    }
    refreshTitle();
    refreshProgress();
    refreshTransport();
    restoreSaved();
}

// ---- Panes -----------------------------------------------------------------------------------

void MainWindow::buildPanes()
{
    auto* central = new QWidget(this);
    auto* layout = new QVBoxLayout(central);
    layout->setContentsMargins(0, 0, 0, 0);
    layout->setSpacing(0);
    message_ = new MessageStrip(MessageStrip::Kind::warning, central);
    layout->addWidget(message_);
    missing_ = new MessageStrip(MessageStrip::Kind::warning, central);
    missing_->setObjectName(QStringLiteral("missing"));
    layout->addWidget(missing_);

    ads::CDockManager::setConfigFlag(ads::CDockManager::DockAreaHasCloseButton, false);
    auto& icons = ads::CDockManager::iconProvider();
    icons.registerCustomIcon(ads::TabCloseIcon, titania::fluentIcon(titania::glyph::cancel));
    icons.registerCustomIcon(ads::DockAreaMenuIcon, titania::fluentIcon(0xE70D));
    icons.registerCustomIcon(ads::DockAreaUndockIcon, titania::fluentIcon(0xE8A7));
    docks_ = new ads::CDockManager(central);
    layout->addWidget(docks_, 1);
    setCentralWidget(central);

    auto* timelinePane = new QWidget(docks_);
    auto* timelineLayout = new QVBoxLayout(timelinePane);
    timelineLayout->setContentsMargins(0, 0, 0, 0);
    timelineLayout->setSpacing(0);
    timeline_ = new TimelineView(model_, timelinePane);
    inspector_ = new Inspector(model_, timelinePane);
    timelineLayout->addWidget(timeline_, 1);
    timelineLayout->addWidget(inspector_);
    ads::CDockAreaWidget* top = docks_->setCentralWidget(pane(*docks_, QStringLiteral("timelinePane"), tr("Timeline"), timelinePane));

    auto* libraryPane = new QWidget(docks_);
    auto* libraryLayout = new QVBoxLayout(libraryPane);
    libraryLayout->setContentsMargins(12, 12, 12, 12);
    libraryLayout->setSpacing(8);
    filter_ = new QLineEdit(libraryPane);
    filter_->setPlaceholderText(tr("Filter by title, artist or album"));
    filter_->setAccessibleName(tr("Filter the library"));
    filter_->setClearButtonEnabled(true);
    libraryLayout->addWidget(filter_);
    libraryRows_ = new LibraryFilter(this);
    libraryRows_->setSourceModel(model_.library());
    library_ = table(libraryPane, QStringLiteral("library"), tr("Library"), libraryRows_, { 230, 80, 130, 60, 60, 190, 80 });
    library_->setItemDelegateForColumn(LibraryModel::title, new TitleDelegate(library_));
    library_->setSortingEnabled(true);
    library_->sortByColumn(LibraryModel::title, Qt::AscendingOrder);
    library_->setEditTriggers(QAbstractItemView::NoEditTriggers);
    library_->setDragDropMode(QAbstractItemView::DragOnly);
    libraryLayout->addWidget(library_, 1);
    libraryDock_ = pane(*docks_, QStringLiteral("libraryPane"), tr("Library"), libraryPane);
    ads::CDockAreaWidget* bottom = docks_->addDockWidget(ads::BottomDockWidgetArea, libraryDock_, top);

    auto* playlistPane = new QWidget(docks_);
    auto* playlistLayout = new QVBoxLayout(playlistPane);
    playlistLayout->setContentsMargins(12, 12, 12, 12);
    playlist_ = table(playlistPane, QStringLiteral("playlist"), tr("Playlist"), model_.playlist(), { 32, 200, 70, 64, 60, 64, 68 });
    playlist_->setItemDelegateForColumn(PlaylistModel::title, new TitleDelegate(playlist_));
    playlist_->setEditTriggers(QAbstractItemView::DoubleClicked | QAbstractItemView::EditKeyPressed);
    playlist_->setDragDropMode(QAbstractItemView::DragDrop);
    playlist_->setDefaultDropAction(Qt::MoveAction);
    playlist_->setDragDropOverwriteMode(false);
    playlist_->setDropIndicatorShown(true);
    playlistLayout->addWidget(playlist_);
    playlistDock_ = pane(*docks_, QStringLiteral("playlistPane"), tr("Playlist"), playlistPane);
    docks_->addDockWidget(ads::RightDockWidgetArea, playlistDock_, bottom);
    titania::styleDockManager(*docks_);
    // The docking library's own style gave these first panes its dark icons.
    const std::pair<const char*, char16_t> paneIcons[] = {
        { "tabCloseButton", titania::glyph::cancel }, { "tabsMenuButton", 0xE70D }, { "detachGroupButton", 0xE8A7 } };
    for (const auto& [name, glyph] : paneIcons) {
        for (auto* button : docks_->findChildren<QAbstractButton*>(QLatin1String(name))) {
            button->setIcon(titania::fluentIcon(glyph));
        }
    }
    docks_->setSplitterSizes(top, { 440, 300 });
    docks_->setSplitterSizes(bottom, { 640, 640 });

    connect(filter_, &QLineEdit::textChanged, libraryRows_, &LibraryFilter::setWords);
    connect(library_, &QTableView::activated, this, &MainWindow::addToMix);
    connect(library_->selectionModel(), &QItemSelectionModel::selectionChanged, this, &MainWindow::refreshCommands);
    connect(library_, &QWidget::customContextMenuRequested, this, [this](const QPoint& at) {
        QMenu menu(this);
        menu.addActions({ addToMix_, removeTracks_ });
        menu.exec(library_->viewport()->mapToGlobal(at));
    });
    connect(playlist_->selectionModel(), &QItemSelectionModel::currentRowChanged, this, [this](const QModelIndex& now) {
        if (!syncing_ && now.isValid()) {
            model_.setCurrentEntry(now.data(PlaylistModel::idRole).toULongLong());
        }
    });
    connect(playlist_, &QTableView::doubleClicked, this, [this](const QModelIndex& index) {
        if (index.column() != PlaylistModel::gain) {
            timeline_->showCurrent();
        }
    });
    connect(playlist_, &QWidget::customContextMenuRequested, this,
        [this](const QPoint& at) { songMenu_->exec(playlist_->viewport()->mapToGlobal(at)); });
    connect(timeline_, &TimelineView::menuRequested, this, [this](const QPoint& at) { songMenu_->exec(at); });
}

void MainWindow::selectCurrentRow()
{
    const auto& entries = model_.entries();
    const auto at = std::ranges::find(entries, model_.currentEntry(), &Entry::id);
    syncing_ = true;
    if (at == entries.end()) {
        playlist_->clearSelection();
    } else {
        const int row = static_cast<int>(at - entries.begin());
        if (!playlist_->selectionModel()->isRowSelected(row)) {
            playlist_->selectRow(row);
            playlist_->scrollTo(model_.playlist()->index(row, 0));
        }
    }
    syncing_ = false;
}

QList<quint64> MainWindow::chosenTracks() const
{
    QList<quint64> ids;
    auto rows = library_->selectionModel()->selectedRows();
    std::ranges::sort(rows, {}, &QModelIndex::row);
    for (const QModelIndex& row : std::as_const(rows)) {
        ids.append(row.data(LibraryModel::idRole).toULongLong());
    }
    return ids;
}

QList<quint64> MainWindow::chosenEntries() const
{
    QList<quint64> ids;
    for (const QModelIndex& row : playlist_->selectionModel()->selectedRows()) {
        ids.append(row.data(PlaylistModel::idRole).toULongLong());
    }
    return ids;
}

// ---- Commands --------------------------------------------------------------------------------

QAction* MainWindow::command(QMenu* menu, const QString& text, const QKeySequence& key, std::function<void()> run, char16_t glyph)
{
    QAction* action = glyph ? menu->addAction(titania::fluentIcon(glyph), text) : menu->addAction(text);
    action->setShortcut(key);
    connect(action, &QAction::triggered, this, [run = std::move(run)] { run(); });
    return action;
}

void MainWindow::buildMenus()
{
    QMenu* file = menuBar()->addMenu(tr("&File"));
    command(file, tr("&New mix"), QKeySequence::New, [this] { replaceMix(tr("Start a new mix?"), [this] { model_.newMix(); }); });
    command(file, tr("&Open mix…"), QKeySequence::Open, [this] { openMix(); }, titania::glyph::open);
    save_ = command(file, tr("&Save mix"), QKeySequence::Save, [this] { saveMix(false); }, titania::glyph::save);
    saveAs_ = command(file, tr("Save mix &as…"), QKeySequence(Qt::CTRL | Qt::SHIFT | Qt::Key_S), [this] { saveMix(true); });
    file->addSeparator();
    command(file, tr("&Import songs…"), QKeySequence(Qt::CTRL | Qt::Key_I), [this] { importAudio(false); });
    command(file, tr("Import a &folder of songs…"), {}, [this] { importFolder(); });
    command(file, tr("Import sa&mples…"), {}, [this] { importAudio(true); });
    file->addSeparator();
    export_ = command(file, tr("&Export mix…"), QKeySequence(Qt::CTRL | Qt::Key_E), [this] { exportMix(); });
    copyList_ = command(file, tr("Copy &tracklist"), {}, [this] { QGuiApplication::clipboard()->setText(model_.tracklist()); });
    file->addSeparator();
    command(file, tr("Settin&gs"), QKeySequence(Qt::CTRL | Qt::Key_Comma), [this] { showSettings(); }, titania::glyph::settings);
    file->addSeparator();
    command(file, tr("E&xit"), {}, [this] { close(); });

    QMenu* edit = menuBar()->addMenu(tr("&Edit"));
    undo_ = command(edit, tr("&Undo"), QKeySequence(Qt::CTRL | Qt::Key_Z), [this] { model_.undo(); }, titania::glyph::undo);
    redo_ = command(edit, tr("&Redo"), QKeySequence(Qt::CTRL | Qt::Key_Y), [this] { model_.redo(); }, titania::glyph::redo);
    edit->addSeparator();
    command(edit, tr("&Find in library"), QKeySequence::Find, [this] {
        libraryDock_->toggleView(true);
        filter_->setFocus();
        filter_->selectAll();
    }, titania::glyph::search);
    addToMix_ = command(edit, tr("&Add to mix"), {}, [this] { addToMix(); }, titania::glyph::add);
    removeTracks_ = command(edit, tr("Remove from &library"), QKeySequence::Delete, [this] { model_.removeFromLibrary(chosenTracks()); });
    // Delete acts on the pane that has the focus.
    removeTracks_->setShortcutContext(Qt::WidgetWithChildrenShortcut);
    library_->addAction(removeTracks_);

    QMenu* view = menuBar()->addMenu(tr("&View"));
    view->addAction(libraryDock_->toggleViewAction());
    view->addAction(playlistDock_->toggleViewAction());
    view->addSeparator();
    zoomIn_ = command(view, tr("Zoom &in"), {}, [this] { timeline_->zoomIn(); }, glyphZoomIn);
    zoomIn_->setShortcuts({ QKeySequence(Qt::CTRL | Qt::Key_Equal), QKeySequence(Qt::CTRL | Qt::Key_Plus) });
    zoomOut_ = command(view, tr("Zoom &out"), QKeySequence(Qt::CTRL | Qt::Key_Minus), [this] { timeline_->zoomOut(); }, glyphZoomOut);
    wholeMix_ = command(view, tr("&Whole mix"), QKeySequence(Qt::CTRL | Qt::Key_0), [this] { timeline_->showWholeMix(); }, glyphWhole);
    showSong_ = command(view, tr("Chosen &song"), QKeySequence(Qt::CTRL | Qt::Key_1), [this] { timeline_->showCurrent(); });
    showSegue_ = command(view, tr("S&egue"), QKeySequence(Qt::CTRL | Qt::Key_2), [this] { timeline_->showSegue(model_.currentSegue()); });
    view->addSeparator();
    QAction* full = command(view, tr("&Full screen"), QKeySequence(Qt::Key_F11), [this] { setWindowState(windowState() ^ Qt::WindowFullScreen); });
    full->setCheckable(true);
    connect(view, &QMenu::aboutToShow, full, [this, full] { full->setChecked(isFullScreen()); });

    buildBeatCommands(edit, view);

    QMenu* playback = menuBar()->addMenu(tr("&Playback"));
    play_ = command(playback, tr("&Play"), QKeySequence(Qt::Key_Space), [this] {
        if (model_.transport().playing) {
            model_.pause();
        } else {
            model_.play();
        }
    }, titania::glyph::play);
    start_ = command(playback, tr("Go to &start"), QKeySequence(Qt::Key_Home), [this] { model_.seek(0); }, glyphStart);
    playback->addSeparator();
    previewBefore_ = command(playback, tr("P&revious segue"), QKeySequence(Qt::Key_J), [this] { stepSegue(-1); }, glyphEarlier);
    preview_ = command(playback, tr("Preview &segue"), QKeySequence(Qt::Key_P), [this] {
        if (model_.previewing()) {
            model_.pause();
        } else {
            previewSegue(model_.currentSegue());
        }
    }, titania::glyph::play);
    previewNext_ = command(playback, tr("&Next segue"), QKeySequence(Qt::Key_K), [this] { stepSegue(1); }, glyphLater);

    songMenu_ = menuBar()->addMenu(tr("&Song"));
    buildSongMenu();

    QMenu* help = menuBar()->addMenu(tr("&Help"));
    command(help, tr("&About %1").arg(titania::identity().name), {}, [this] { titania::showAbout(this); });
}

void MainWindow::buildBeatCommands(QMenu* edit, QMenu* view)
{
    edit->addSeparator();
    snap_ = command(edit, tr("&Snap to the beat"), QKeySequence(Qt::Key_S), [this] { keepBeatSettings(); });
    snap_->setIconText(tr("Snap"));
    snap_->setCheckable(true);
    snap_->setToolTip(tr("Snap to the beat (S)\nHold Shift while dragging or clicking to place freely"));
    connect(snap_, &QAction::toggled, this, [this](bool on) {
        timeline_->setSnaps(on);
        if (on) {
            showBeats_->setChecked(true); // so it can be seen what things snap to
        }
    });
    QMenu* steps = edit->addMenu(tr("S&nap to"));
    steps_ = new QActionGroup(this);
    const QStringList names = beatStepNames();
    for (int i = 0; i < names.size(); ++i) {
        QAction* action = command(steps, names[i], {}, [this] { keepBeatSettings(); });
        action->setCheckable(true);
        action->setData(i);
        steps_->addAction(action);
        connect(action, &QAction::toggled, this, [this, i](bool on) {
            if (on) {
                timeline_->setStep(static_cast<BeatStep>(i));
                if (step_) {
                    step_->setCurrentIndex(i);
                }
            }
        });
    }
    steps_->actions().at(static_cast<int>(timeline_->step()))->setChecked(true);

    view->insertSeparator(zoomIn_);
    showBeats_ = new QAction(tr("&Bars and beats"), this);
    showBeats_->setCheckable(true);
    showBeats_->setChecked(timeline_->showsBeats());
    view->insertAction(view->actions().at(view->actions().indexOf(zoomIn_) - 1), showBeats_);
    connect(showBeats_, &QAction::toggled, timeline_, &TimelineView::setShowsBeats);
    connect(showBeats_, &QAction::triggered, this, &MainWindow::keepBeatSettings);
}

void MainWindow::keepBeatSettings()
{
    if (persistent_) {
        titania::writeSettings({ { snapKey, snap_->isChecked() }, { stepKey, static_cast<int>(timeline_->step()) },
            { showBeatsKey, showBeats_->isChecked() } });
    }
}

void MainWindow::buildSongMenu()
{
    const auto mark = [this](const QString& text, Qt::Key key, Marker marker) {
        atCursor_.append(command(songMenu_, text, QKeySequence(key), [this, marker] { timeline_->markAtCursor(marker); }));
    };
    mark(tr("Set &intro at the cursor"), Qt::Key_I, Marker::intro);
    mark(tr("Set &outro at the cursor"), Qt::Key_O, Marker::outro);
    mark(tr("&Start the song at the cursor"), Qt::Key_BracketLeft, Marker::in);
    mark(tr("&End the song at the cursor"), Qt::Key_BracketRight, Marker::out);

    QMenu* nudge = songMenu_->addMenu(tr("&Nudge"));
    const auto nudgeBy = [&](const QString& text, const QKeySequence& key, qint64 milliseconds) {
        QAction* action = command(nudge, text, key, [this, milliseconds] { timeline_->nudge(milliseconds * sampleRate / 1000); });
        action->setShortcutContext(Qt::WidgetWithChildrenShortcut);
        timeline_->addAction(action);
    };
    nudgeBy(tr("10 ms left"), QKeySequence(Qt::Key_Left), -10);
    nudgeBy(tr("10 ms right"), QKeySequence(Qt::Key_Right), 10);
    nudgeBy(tr("100 ms left"), QKeySequence(Qt::SHIFT | Qt::Key_Left), -100);
    nudgeBy(tr("100 ms right"), QKeySequence(Qt::SHIFT | Qt::Key_Right), 100);
    for (const bool forward : { false, true }) {
        QAction* action = command(nudge, forward ? tr("To the next line of the snapping step") : tr("To the last line of the snapping step"),
            QKeySequence(Qt::CTRL | (forward ? Qt::Key_Right : Qt::Key_Left)), [this, forward] { timeline_->nudgeToStep(forward); });
        action->setShortcutContext(Qt::WidgetWithChildrenShortcut);
        timeline_->addAction(action);
    }
    songMenu_->addSeparator();

    addPoint_ = command(songMenu_, tr("Add a &volume point at the cursor"), QKeySequence(Qt::Key_V), [this] { timeline_->addVolumePointAtCursor(); });
    atCursor_.append(addPoint_);
    removePoint_ = command(songMenu_, tr("Remove volume &point"), QKeySequence(Qt::SHIFT | Qt::Key_V), [this] { timeline_->removeVolumePoint(); });
    resetVolume_ = command(songMenu_, tr("&Reset volume line"), {}, [this] { model_.setVolume(model_.currentEntry(), {}); });
    songMenu_->addSeparator();

    const QStringList shapes = MainViewModel::fadeShapeNames();
    for (const bool fadeIn : { true, false }) {
        QMenu* menu = songMenu_->addMenu(fadeIn ? tr("&Fade in") : tr("Fade ou&t"));
        fades_.append(menu->menuAction());
        for (int shape = 0; shape < shapes.size(); ++shape) {
            command(menu, shapes[shape], {}, [this, fadeIn, shape] { model_.setFadeShape(model_.currentEntry(), fadeIn, shape); });
        }
    }
    songMenu_->addSeparator();

    beats_ = songMenu_->addMenu(tr("&Beats"));
    atCursor_.append(command(beats_, tr("Start a &bar at the cursor"), QKeySequence(Qt::Key_B), [this] { timeline_->startBarAtCursor(); }));
    beats_->addSeparator();
    command(beats_, tr("&Halve the tempo"), {}, [this] { model_.scaleTempo(model_.currentEntry(), false); });
    command(beats_, tr("&Double the tempo"), {}, [this] { model_.scaleTempo(model_.currentEntry(), true); });
    beats_->addSeparator();
    auto* source = new QActionGroup(this);
    followSong_ = command(beats_, tr("&Follow the song"), {}, [this] { model_.setSteady(model_.currentEntry(), false); });
    steady_ = command(beats_, tr("&Steady tempo"), {}, [this] { model_.setSteady(model_.currentEntry(), true); });
    for (QAction* action : { followSong_, steady_ }) {
        action->setCheckable(true);
        source->addAction(action);
    }
    songMenu_->addSeparator();

    moveUp_ = command(songMenu_, tr("&Move earlier"), QKeySequence(Qt::CTRL | Qt::Key_Up), [this] { moveCurrent(-1); });
    moveDown_ = command(songMenu_, tr("Move &later"), QKeySequence(Qt::CTRL | Qt::Key_Down), [this] { moveCurrent(1); });
    removeEntry_ = command(songMenu_, tr("Remove from mi&x"), QKeySequence::Delete, [this] { removeFromMix(); }, titania::glyph::del);
    removeEntry_->setShortcutContext(Qt::WidgetWithChildrenShortcut);
    timeline_->addAction(removeEntry_);
    playlist_->addAction(removeEntry_);
}

void MainWindow::buildToolBar()
{
    auto* bar = addToolBar(tr("Playback and zoom"));
    bar->setObjectName(QStringLiteral("toolbar"));
    bar->setMovable(false);
    bar->setContextMenuPolicy(Qt::PreventContextMenu);
    bar->setIconSize({ 16, 16 });
    bar->addActions({ start_, play_ });
    time_ = new QLabel(bar);
    time_->setAccessibleName(tr("Cursor and length of the mix"));
    time_->setMargin(8);
    QFont digits = time_->font();
    digits.setFeature("tnum", 1); // the time does not jitter while it runs
    time_->setFont(digits);
    time_->setMinimumWidth(QFontMetrics(digits).horizontalAdvance(QStringLiteral("0:00:00.0 / 0:00:00")) + 16);
    bar->addWidget(time_);
    bar->addSeparator();
    for (QAction* action : { previewBefore_, preview_, previewNext_ }) {
        bar->addAction(action);
        if (auto* button = qobject_cast<QToolButton*>(bar->widgetForAction(action))) {
            button->setToolButtonStyle(Qt::ToolButtonTextBesideIcon);
            button->setMinimumWidth(button->sizeHint().width()); // the next one stays put when this one says Stop
        }
    }
    bar->addSeparator();
    bar->addAction(snap_);
    step_ = new QComboBox(bar);
    step_->setAccessibleName(tr("Snap to"));
    step_->setToolTip(tr("The step to snap to"));
    step_->addItems(beatStepNames());
    step_->setCurrentIndex(static_cast<int>(timeline_->step()));
    step_->setSizeAdjustPolicy(QComboBox::AdjustToContents);
    step_->setMaxVisibleItems(static_cast<int>(step_->count()));
    step_->setFocusPolicy(Qt::TabFocus);
    bar->addWidget(step_);
    connect(step_, &QComboBox::activated, this, [this](int index) { steps_->actions().at(index)->trigger(); });
    bar->addSeparator();
    bar->addActions({ undo_, redo_ });
    bar->addSeparator();
    bar->addActions({ zoomOut_, zoomIn_, wholeMix_ });
}

void MainWindow::buildStatusBar()
{
    status_ = new QLabel(model_.status(), this);
    status_->setTextFormat(Qt::PlainText);
    statusBar()->addWidget(status_, 1);
    progress_ = new QProgressBar(this);
    progress_->setRange(0, 1000);
    progress_->setTextVisible(false);
    progress_->setFixedWidth(200);
    progress_->setAccessibleName(tr("Progress"));
    statusBar()->addPermanentWidget(progress_);
    cancel_ = new QToolButton(this);
    cancel_->setText(tr("Cancel"));
    statusBar()->addPermanentWidget(cancel_);
    connect(cancel_, &QToolButton::clicked, this, [this] {
        if (model_.exporting()) {
            model_.cancelExport();
        } else {
            model_.cancelImports();
        }
    });
}

void MainWindow::refreshCommands()
{
    const bool ready = model_.isReady();
    const auto& entries = model_.entries();
    const auto at = std::ranges::find(entries, model_.currentEntry(), &Entry::id);
    const bool song = at != entries.end();
    const bool first = song && at == entries.begin();
    const bool last = song && at + 1 == entries.end();
    undo_->setEnabled(model_.canUndo());
    redo_->setEnabled(model_.canRedo());
    for (QAction* action : { save_, saveAs_, copyList_, play_, start_, wholeMix_, zoomIn_, zoomOut_ }) {
        action->setEnabled(ready && !entries.empty());
    }
    export_->setEnabled(ready && !entries.empty() && !model_.exporting());
    const bool cursor = timeline_->cursorInCurrent().has_value();
    for (QAction* action : std::as_const(atCursor_)) {
        action->setEnabled(cursor);
    }
    for (QAction* action : std::as_const(fades_)) {
        action->setEnabled(song);
    }
    beats_->menuAction()->setEnabled(song);
    (song && at->beats.bpm > 0 ? steady_ : followSong_)->setChecked(true);
    const bool chosen = library_->selectionModel()->hasSelection();
    addToMix_->setEnabled(ready && chosen);
    removeTracks_->setEnabled(ready && chosen);
    showSong_->setEnabled(song);
    moveUp_->setEnabled(song && !first);
    moveDown_->setEnabled(song && !last);
    refreshSegue();
    removePoint_->setEnabled(song && timeline_->hasVolumePoint());
    resetVolume_->setEnabled(song && !at->volume.empty());
    removeEntry_->setEnabled(song || model_.currentSample());
}

void MainWindow::refreshSegue()
{
    const qsizetype segue = model_.isReady() ? model_.currentSegue() : 0;
    showSegue_->setEnabled(segue > 0);
    preview_->setEnabled(segue > 0);
    previewBefore_->setEnabled(segue > 1);
    previewNext_->setEnabled(segue > 0 && segue + 1 < static_cast<qsizetype>(model_.entries().size()));
    const QString text = model_.previewing() ? tr("Stop &segue") : tr("Preview &segue");
    if (preview_->text() != text) {
        preview_->setText(text);
        preview_->setIcon(titania::fluentIcon(model_.previewing() ? titania::glyph::stop : titania::glyph::play));
    }
}

void MainWindow::refreshTransport()
{
    refreshSegue();
    const Transport& t = model_.transport();
    const QString text = t.playing ? tr("Sto&p") : tr("&Play");
    if (play_->text() != text) {
        play_->setText(text);
        play_->setIcon(titania::fluentIcon(t.playing ? titania::glyph::stop : titania::glyph::play));
    }
    time_->setText(tr("%1 / %2").arg(formatTime(t.position, true), formatTime(model_.mixLength())));
    const bool cursor = timeline_->cursorInCurrent().has_value();
    for (QAction* action : std::as_const(atCursor_)) {
        action->setEnabled(cursor);
    }
}

void MainWindow::refreshTitle()
{
    const QString app = titania::identity().name;
    const QString path = model_.mixPath();
    setWindowTitle(path.isEmpty() ? app : tr("%1[*] - %2").arg(QFileInfo(path).completeBaseName(), app));
    setWindowModified(!path.isEmpty() && model_.isModified());
}

void MainWindow::refreshProgress()
{
    const double progress = model_.progress();
    progress_->setVisible(progress >= 0);
    cancel_->setVisible(progress >= 0);
    progress_->setValue(static_cast<int>(progress * 1000));
    refreshCommands();
}

void MainWindow::refreshMissing()
{
    const QStringList files = model_.missingInMix();
    if (files == missingFiles_) {
        return;
    }
    const bool more = std::ranges::any_of(files, [this](const QString& file) { return !missingFiles_.contains(file); });
    missingFiles_ = files;
    if (files.isEmpty()) {
        missing_->hide();
    } else if (more || !missing_->isHidden()) { // closed by the user, it stays closed until another one goes
        constexpr qsizetype most = 3;
        QString list = files.first(std::min(most, files.size())).join(u'\n');
        if (files.size() > most) {
            list += u'\n' + tr("and %1 more").arg(files.size() - most);
        }
        const bool one = files.size() == 1;
        missing_->show(one ? tr("A file in the mix is missing") : tr("%1 files in the mix are missing").arg(files.size()),
            (one ? tr("It plays as silence. If it has moved, import it again from where it is now.\n%1")
                 : tr("They play as silence. If they have moved, import them again from where they are now.\n%1"))
                .arg(list));
    }
}

void MainWindow::addToMix()
{
    // Songs go to the end of the playlist, samples to the cursor.
    const auto ids = chosenTracks();
    model_.addToMix(ids);
    for (const quint64 id : ids) {
        if (const Track* t = model_.track(id); t && t->sample) {
            model_.addSample(id, model_.transport().position);
        }
    }
}

void MainWindow::removeFromMix()
{
    if (model_.currentSample()) {
        model_.removeSample(model_.currentSample());
        return;
    }
    auto ids = chosenEntries();
    if (!ids.contains(model_.currentEntry())) {
        ids = { model_.currentEntry() };
    }
    model_.removeFromMix(ids);
}

void MainWindow::moveCurrent(int by)
{
    const auto& entries = model_.entries();
    const auto at = std::ranges::find(entries, model_.currentEntry(), &Entry::id);
    if (at != entries.end()) {
        const int row = static_cast<int>(at - entries.begin());
        model_.moveEntries({ at->id }, by < 0 ? row - 1 : row + 2);
    }
}

void MainWindow::previewSegue(qsizetype row)
{
    if (row < 1) {
        return;
    }
    if (!timeline_->showsSegue(row)) {
        timeline_->showSegue(row);
    }
    model_.previewSegue(row);
}

void MainWindow::stepSegue(int by)
{
    const qsizetype row = model_.currentSegue() + by;
    if (row < 1 || row >= static_cast<qsizetype>(model_.entries().size())) {
        return;
    }
    model_.setCurrentEntry(model_.entries()[static_cast<size_t>(row)].id);
    previewSegue(row);
}

// ---- Files -----------------------------------------------------------------------------------

void MainWindow::importAudio(bool samples)
{
    const QStringList files = QFileDialog::getOpenFileNames(this, samples ? tr("Import samples") : tr("Import songs"), {},
        tr("Audio (*.wav *.flac *.mp3 *.m4a *.aac *.ogg *.opus *.wma *.aif *.aiff *.ape *.wv *.alac);;All files (*)"));
    model_.importFiles(files, samples);
}

void MainWindow::importFolder()
{
    const QString folder = QFileDialog::getExistingDirectory(this, tr("Import a folder of songs"));
    if (!folder.isEmpty()) {
        model_.importFiles({ folder });
    }
}

void MainWindow::replaceMix(const QString& question, const std::function<void()>& go)
{
    if (!model_.isModified() || (model_.entries().empty() && model_.samples().empty())) {
        go();
        return;
    }
    QMessageBox box(QMessageBox::Warning, question, question, QMessageBox::NoButton, this);
    box.setInformativeText(tr("The mix you are working on has changes that are not saved in a file. They will be lost."));
    const auto* save = box.addButton(tr("Save mix first"), QMessageBox::AcceptRole);
    const auto* discard = box.addButton(tr("Discard changes"), QMessageBox::DestructiveRole);
    auto* cancel = box.addButton(tr("Cancel"), QMessageBox::RejectRole);
    box.setDefaultButton(cancel);
    box.setEscapeButton(cancel);
    box.exec();
    if (box.clickedButton() == save) {
        saveMix(false);
    } else if (box.clickedButton() == discard) {
        go();
    }
}

void MainWindow::openMix()
{
    replaceMix(tr("Open another mix?"), [this] {
        const QString path = QFileDialog::getOpenFileName(this, tr("Open mix"), {}, tr("Mixes (*.mix2do)"));
        if (!path.isEmpty()) {
            model_.openMix(path);
        }
    });
}

void MainWindow::saveMix(bool as)
{
    QString path = model_.mixPath();
    if (as || path.isEmpty()) {
        path = QFileDialog::getSaveFileName(this, tr("Save mix"), path, tr("Mixes (*.mix2do)"));
    }
    if (!path.isEmpty()) {
        model_.saveMix(path);
    }
}

void MainWindow::exportMix()
{
    QString name = model_.mixPath();
    name.replace(QStringLiteral(".mix2do"), QStringLiteral(".flac"), Qt::CaseInsensitive);
    const QString path = QFileDialog::getSaveFileName(this, tr("Export mix"), name, tr("FLAC, 24-bit 96 kHz (*.flac)"));
    if (!path.isEmpty()) {
        model_.exportMix(path);
    }
}

void MainWindow::dragEnterEvent(QDragEnterEvent* event)
{
    if (event->mimeData()->hasUrls()) {
        event->acceptProposedAction();
    }
}

void MainWindow::dropEvent(QDropEvent* event)
{
    QStringList files;
    for (const QUrl& url : event->mimeData()->urls()) {
        if (url.isLocalFile()) {
            files << url.toLocalFile();
        }
    }
    event->acceptProposedAction();
    model_.importFiles(files);
}

// ---- Settings and closing --------------------------------------------------------------------

void MainWindow::showSettings()
{
    if (!settings_) {
        settings_ = new titania::SettingsWindow(this);
        QVBoxLayout* section = settings_->addSection(tr("Loudness"));
        auto* level = new QCheckBox(tr("Level all songs to -16 LUFS"), settings_);
        level->setObjectName(QStringLiteral("levelSongs"));
        level->setChecked(model_.levelSongs());
        section->addWidget(level);
        auto* note = new QLabel(tr("Applies to playback and export. Your audio files are not changed. When this is off, songs play as loud as their files."), settings_);
        note->setWordWrap(true);
        section->addWidget(note);
        connect(level, &QCheckBox::toggled, this, [this](bool on) {
            model_.setLevelSongs(on);
            if (persistent_) {
                titania::writeSettings({ { levelKey, on } });
            }
        });
    }
    settings_->present();
}

void MainWindow::restoreSaved()
{
    if (!persistent_) {
        layoutReady_ = true;
        return;
    }
    auto* load = new QFutureWatcher<QVariantMap>(this);
    connect(load, &QFutureWatcher<QVariantMap>::finished, this, [this, load] {
        load->deleteLater();
        if (closing_) {
            return;
        }
        const QVariantMap saved = load->future().takeResult();
        model_.setLevelSongs(saved.value(levelKey).toBool());
        steps_->actions().at(std::clamp<qsizetype>(saved.value(stepKey).toInt(), 0, steps_->actions().size() - 1))->setChecked(true);
        showBeats_->setChecked(saved.value(showBeatsKey).toBool());
        snap_->setChecked(saved.value(snapKey).toBool());
        if (const auto geometry = saved.value(geometryKey).toByteArray(); !geometry.isEmpty()) {
            restoreGeometry(geometry);
        }
        if (const auto docks = saved.value(docksKey).toByteArray(); !docks.isEmpty()) {
            docks_->restoreState(docks);
        }
        layoutReady_ = true;
    });
    load->setFuture(titania::readSettings({ { levelKey, true }, { snapKey, false }, { stepKey, static_cast<int>(BeatStep::quarter) }, { showBeatsKey, true }, { geometryKey, QByteArray() }, { docksKey, QByteArray() } }));
}

void MainWindow::saveAndStop()
{
    if (persistent_ && layoutReady_) {
        saving_ = true;
        auto* save = new QFutureWatcher<QSettings::Status>(this);
        connect(save, &QFutureWatcher<QSettings::Status>::finished, this, [this, save] {
            save->deleteLater();
            saving_ = false;
            finishClosing();
        });
        save->setFuture(titania::writeSettings({ { geometryKey, saveGeometry() }, { docksKey, docks_->saveState() } }));
    }
    model_.stop();
}

void MainWindow::finishClosing()
{
    if (stopped_ && !saving_) {
        QMetaObject::invokeMethod(this, &QWidget::close, Qt::QueuedConnection);
    }
}

void MainWindow::closeEvent(QCloseEvent* event)
{
    if (stopped_ && !saving_) {
        QMainWindow::closeEvent(event);
        return;
    }
    event->ignore();
    if (closing_) {
        return;
    }
    if (model_.exporting()) {
        const QString question = tr("Stop the export and exit?");
        QMessageBox box(QMessageBox::Warning, question, question, QMessageBox::NoButton, this);
        box.setInformativeText(tr("The exported file will not be finished."));
        const auto* leave = box.addButton(tr("Stop and exit"), QMessageBox::DestructiveRole);
        auto* stay = box.addButton(tr("Keep exporting"), QMessageBox::RejectRole);
        box.setDefaultButton(stay);
        box.setEscapeButton(stay);
        box.exec();
        if (box.clickedButton() != leave) {
            return;
        }
    }
    closing_ = true;
    if (settings_) {
        settings_->close();
    }
    menuBar()->setEnabled(false);
    centralWidget()->setEnabled(false);
    status_->setText(tr("Saving the mix…"));
    saveAndStop();
}

bool MainWindow::smokeTest()
{
    showSettings();
    const bool settingsShown = settings_ && settings_->isVisible()
        && settings_->windowTitle() == QStringLiteral("Settings - %1").arg(titania::identity().name)
        && settings_->findChild<QCheckBox*>(QStringLiteral("levelSongs"));
    settings_->close();
    return settingsShown && model_.isReady() && menuBar()->actions().size() == 6
        && play_->shortcut() == QKeySequence(Qt::Key_Space) && !timeline_->grab().isNull();
}

}
