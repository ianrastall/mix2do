#pragma once

#include <mix2do/main_view_model.hpp>

#include <QAbstractTableModel>
#include <QSortFilterProxyModel>

namespace mix2do {

// Drag data: ids as decimal text separated by spaces.
inline constexpr auto trackMime = "application/x-mix2do-tracks";
inline constexpr auto entryMime = "application/x-mix2do-entries";
[[nodiscard]] QList<quint64> idsFrom(const QMimeData* data, const char* type);

// Whether the file of a library or playlist row is gone.
inline constexpr int missingRole = Qt::UserRole + 2;

class LibraryModel final : public QAbstractTableModel {
    Q_OBJECT

public:
    enum Column { title, artist, album, length, kind, format, loudness, columnCount_ };
    static constexpr int sortRole = Qt::UserRole;
    static constexpr int idRole = Qt::UserRole + 1;

    explicit LibraryModel(MainViewModel& model);
    void reload(const std::function<void()>& change);
    void announceMissing();

    int rowCount(const QModelIndex& parent = {}) const override;
    int columnCount(const QModelIndex& parent = {}) const override;
    QVariant data(const QModelIndex& index, int role) const override;
    QVariant headerData(int section, Qt::Orientation orientation, int role) const override;
    Qt::ItemFlags flags(const QModelIndex& index) const override;
    QStringList mimeTypes() const override;
    QMimeData* mimeData(const QModelIndexList& indexes) const override;

private:
    MainViewModel& model_;
};

// Finds every word of the filter in the title, artist or album.
class LibraryFilter final : public QSortFilterProxyModel {
    Q_OBJECT

public:
    explicit LibraryFilter(QObject* parent = nullptr);
    void setWords(const QString& text);

protected:
    bool filterAcceptsRow(int row, const QModelIndex& parent) const override;

private:
    QStringList words_;
};

class PlaylistModel final : public QAbstractTableModel {
    Q_OBJECT

public:
    enum Column { number, title, artist, start, length, overlap, gain, columnCount_ };
    static constexpr int idRole = Qt::UserRole + 1;

    explicit PlaylistModel(MainViewModel& model);
    // Applies `change` to the entries: only values are announced when the rows stay the same.
    void reload(const std::function<void()>& change);
    void announceMissing();

    int rowCount(const QModelIndex& parent = {}) const override;
    int columnCount(const QModelIndex& parent = {}) const override;
    QVariant data(const QModelIndex& index, int role) const override;
    bool setData(const QModelIndex& index, const QVariant& value, int role) override;
    QVariant headerData(int section, Qt::Orientation orientation, int role) const override;
    Qt::ItemFlags flags(const QModelIndex& index) const override;
    Qt::DropActions supportedDropActions() const override;
    QStringList mimeTypes() const override;
    QMimeData* mimeData(const QModelIndexList& indexes) const override;
    bool canDropMimeData(const QMimeData* data, Qt::DropAction, int row, int column, const QModelIndex& parent) const override;
    bool dropMimeData(const QMimeData* data, Qt::DropAction, int row, int column, const QModelIndex& parent) override;

private:
    MainViewModel& model_;
};

}
