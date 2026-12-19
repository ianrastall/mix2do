#include <mix2do/models.hpp>

#include <QMimeData>

#include <algorithm>
#include <cmath>

namespace mix2do {

namespace {

QMimeData* idsData(const QModelIndexList& indexes, int role, const char* type)
{
    QList<std::pair<int, quint64>> rows;
    for (const QModelIndex& index : indexes) {
        const std::pair row(index.row(), index.data(role).toULongLong());
        if (!rows.contains(row)) {
            rows.append(row);
        }
    }
    std::ranges::sort(rows);
    QByteArray text;
    for (const auto& row : rows) {
        text += QByteArray::number(row.second) + ' ';
    }
    auto* data = new QMimeData;
    data->setData(QString::fromLatin1(type), text.trimmed());
    return data;
}

QString missingText(const QString& file)
{
    return LibraryModel::tr("The file is missing, so this plays as silence:\n%1").arg(file);
}

QString decibels(double value, const char* unit)
{
    return std::isfinite(value) ? QStringLiteral("%1 %2").arg(value, 0, 'f', 1).arg(QLatin1String(unit)) : QString();
}

}

QList<quint64> idsFrom(const QMimeData* data, const char* type)
{
    QList<quint64> ids;
    for (const QByteArray& word : data->data(QString::fromLatin1(type)).split(' ')) {
        if (const quint64 id = word.toULongLong()) {
            ids.append(id);
        }
    }
    return ids;
}

LibraryModel::LibraryModel(MainViewModel& model)
    : QAbstractTableModel(&model)
    , model_(model)
{
}

void LibraryModel::reload(const std::function<void()>& change)
{
    beginResetModel();
    change();
    endResetModel();
}

void LibraryModel::announceMissing()
{
    if (rowCount() > 0) {
        emit dataChanged(index(0, 0), index(rowCount() - 1, columnCount_ - 1),
            { missingRole, Qt::ToolTipRole, Qt::AccessibleTextRole });
    }
}

int LibraryModel::rowCount(const QModelIndex& parent) const
{
    return parent.isValid() ? 0 : static_cast<int>(model_.tracks().size());
}

int LibraryModel::columnCount(const QModelIndex& parent) const
{
    return parent.isValid() ? 0 : columnCount_;
}

QVariant LibraryModel::data(const QModelIndex& index, int role) const
{
    if (!index.isValid() || index.row() >= rowCount()) {
        return {};
    }
    const Track& t = model_.tracks()[static_cast<size_t>(index.row())];
    if (role == idRole) {
        return t.id;
    }
    const bool missing = model_.isMissing(t.id);
    if (role == missingRole) {
        return missing;
    }
    if (role == Qt::ToolTipRole) {
        return missing ? missingText(t.file) : t.path;
    }
    if (role == Qt::AccessibleTextRole && missing && index.column() == title) {
        return tr("%1, file missing").arg(t.title);
    }
    if (role == Qt::TextAlignmentRole) {
        return QVariant::fromValue((index.column() == length || index.column() == loudness ? Qt::AlignRight : Qt::AlignLeft)
            | Qt::AlignVCenter);
    }
    if (role != Qt::DisplayRole && role != sortRole) {
        return {};
    }
    switch (index.column()) {
    case title: return t.title;
    case artist: return t.artist;
    case album: return t.album;
    case length: return role == sortRole ? QVariant(t.length) : QVariant(formatTime(t.length));
    case kind: return t.sample ? tr("Sample") : tr("Song");
    case format: return t.format;
    case loudness: return role == sortRole ? QVariant(std::isfinite(t.loudness) ? t.loudness : -1000.0)
                                           : QVariant(decibels(t.loudness, "LUFS"));
    default: return {};
    }
}

QVariant LibraryModel::headerData(int section, Qt::Orientation orientation, int role) const
{
    if (orientation != Qt::Horizontal || role != Qt::DisplayRole) {
        return {};
    }
    switch (section) {
    case title: return tr("Title");
    case artist: return tr("Artist");
    case album: return tr("Album");
    case length: return tr("Length");
    case kind: return tr("Type");
    case format: return tr("Format");
    case loudness: return tr("Loudness");
    default: return {};
    }
}

Qt::ItemFlags LibraryModel::flags(const QModelIndex& index) const
{
    return QAbstractTableModel::flags(index) | (index.isValid() ? Qt::ItemIsDragEnabled : Qt::NoItemFlags);
}

QStringList LibraryModel::mimeTypes() const
{
    return { QString::fromLatin1(trackMime) };
}

QMimeData* LibraryModel::mimeData(const QModelIndexList& indexes) const
{
    return idsData(indexes, idRole, trackMime);
}

LibraryFilter::LibraryFilter(QObject* parent)
    : QSortFilterProxyModel(parent)
{
    setSortRole(LibraryModel::sortRole);
    setSortCaseSensitivity(Qt::CaseInsensitive);
    setSortLocaleAware(true);
}

void LibraryFilter::setWords(const QString& text)
{
    beginFilterChange();
    words_ = text.split(u' ', Qt::SkipEmptyParts);
    endFilterChange(QSortFilterProxyModel::Direction::Rows);
}

bool LibraryFilter::filterAcceptsRow(int row, const QModelIndex& parent) const
{
    const auto text = [&](int column) { return sourceModel()->index(row, column, parent).data().toString(); };
    const QString whole = text(LibraryModel::title) + u'\n' + text(LibraryModel::artist) + u'\n' + text(LibraryModel::album);
    return std::ranges::all_of(words_, [&](const QString& word) { return whole.contains(word, Qt::CaseInsensitive); });
}

PlaylistModel::PlaylistModel(MainViewModel& model)
    : QAbstractTableModel(&model)
    , model_(model)
{
}

void PlaylistModel::reload(const std::function<void()>& change)
{
    const auto ids = [this] {
        std::vector<quint64> list;
        for (const Entry& e : model_.entries()) {
            list.push_back(e.id);
        }
        return list;
    };
    const auto before = ids();
    change();
    if (ids() == before) {
        if (!before.empty()) {
            emit dataChanged(index(0, 0), index(rowCount() - 1, columnCount_ - 1));
        }
        return;
    }
    beginResetModel();
    endResetModel();
}

void PlaylistModel::announceMissing()
{
    if (rowCount() > 0) {
        emit dataChanged(index(0, 0), index(rowCount() - 1, columnCount_ - 1),
            { missingRole, Qt::ToolTipRole, Qt::AccessibleTextRole });
    }
}

int PlaylistModel::rowCount(const QModelIndex& parent) const
{
    return parent.isValid() ? 0 : static_cast<int>(model_.entries().size());
}

int PlaylistModel::columnCount(const QModelIndex& parent) const
{
    return parent.isValid() ? 0 : columnCount_;
}

QVariant PlaylistModel::data(const QModelIndex& index, int role) const
{
    if (!index.isValid() || index.row() >= rowCount()) {
        return {};
    }
    const auto row = static_cast<size_t>(index.row());
    const Entry& e = model_.entries()[row];
    if (role == idRole) {
        return e.id;
    }
    const bool missing = model_.isMissing(e.track);
    if (role == missingRole) {
        return missing;
    }
    if (role == Qt::ToolTipRole && missing) {
        const Track* t = model_.track(e.track);
        return t ? missingText(t->file) : QVariant();
    }
    if (role == Qt::AccessibleTextRole && missing && index.column() == title) {
        return tr("%1, file missing").arg(e.title);
    }
    if (role == Qt::TextAlignmentRole) {
        const bool text = index.column() == title || index.column() == artist;
        return QVariant::fromValue((text ? Qt::AlignLeft : Qt::AlignRight) | Qt::AlignVCenter);
    }
    if (role == Qt::EditRole && index.column() == gain) {
        return e.gainDb;
    }
    if (role != Qt::DisplayRole) {
        return {};
    }
    switch (index.column()) {
    case number: return index.row() + 1;
    case title: return e.title;
    case artist: return e.artist;
    case start: return formatTime(e.start);
    case length: return formatTime(e.end - e.start);
    case overlap: {
        if (row == 0) {
            return {};
        }
        const double seconds = static_cast<double>(model_.entries()[row - 1].end - e.start) / static_cast<double>(sampleRate);
        return tr("%1 s").arg(seconds, 0, 'f', 1);
    }
    case gain: return QStringLiteral("%1%2 dB").arg(e.gainDb > 0 ? QStringLiteral("+") : QString()).arg(e.gainDb, 0, 'f', 1);
    default: return {};
    }
}

bool PlaylistModel::setData(const QModelIndex& index, const QVariant& value, int role)
{
    if (role != Qt::EditRole || index.column() != gain || index.row() >= rowCount()) {
        return false;
    }
    bool number = false;
    const double db = value.toDouble(&number);
    if (!number) {
        return false;
    }
    model_.setGain(model_.entries()[static_cast<size_t>(index.row())].id, db);
    return true;
}

QVariant PlaylistModel::headerData(int section, Qt::Orientation orientation, int role) const
{
    if (orientation != Qt::Horizontal) {
        return {};
    }
    if (role == Qt::ToolTipRole && section == overlap) {
        return tr("How long the song plays together with the one before it");
    }
    if (role != Qt::DisplayRole) {
        return {};
    }
    switch (section) {
    case number: return tr("#");
    case title: return tr("Title");
    case artist: return tr("Artist");
    case start: return tr("Start");
    case length: return tr("Length");
    case overlap: return tr("Overlap");
    case gain: return tr("Gain");
    default: return {};
    }
}

Qt::ItemFlags PlaylistModel::flags(const QModelIndex& index) const
{
    Qt::ItemFlags flags = QAbstractTableModel::flags(index);
    if (!index.isValid()) {
        return flags | Qt::ItemIsDropEnabled;
    }
    flags |= Qt::ItemIsDragEnabled;
    return index.column() == gain ? flags | Qt::ItemIsEditable : flags;
}

Qt::DropActions PlaylistModel::supportedDropActions() const
{
    return Qt::CopyAction | Qt::MoveAction;
}

QStringList PlaylistModel::mimeTypes() const
{
    return { QString::fromLatin1(entryMime), QString::fromLatin1(trackMime) };
}

QMimeData* PlaylistModel::mimeData(const QModelIndexList& indexes) const
{
    return idsData(indexes, idRole, entryMime);
}

bool PlaylistModel::canDropMimeData(const QMimeData* data, Qt::DropAction, int, int, const QModelIndex&) const
{
    return data->hasFormat(QString::fromLatin1(entryMime)) || data->hasFormat(QString::fromLatin1(trackMime));
}

bool PlaylistModel::dropMimeData(const QMimeData* data, Qt::DropAction, int row, int, const QModelIndex& parent)
{
    const int to = row >= 0 ? row : parent.isValid() ? parent.row() : rowCount();
    if (const auto moved = idsFrom(data, entryMime); !moved.isEmpty()) {
        model_.moveEntries(moved, to);
    } else if (const auto added = idsFrom(data, trackMime); !added.isEmpty()) {
        model_.addToMix(added, to);
    }
    // The view would remove the dragged rows after a move that reports success; they have moved.
    return false;
}

}
