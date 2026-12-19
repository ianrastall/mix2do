#pragma once

#include <QObject>
#include <QString>

namespace mix2do {

// State and commands for the main window. Links Qt Core and Gui only; widgets bind to it.
class MainViewModel final : public QObject {
    Q_OBJECT
    Q_PROPERTY(QString version READ version CONSTANT)
    Q_PROPERTY(QString status READ status NOTIFY statusChanged)

public:
    explicit MainViewModel(QObject* parent = nullptr);

    // The release version, available before any QApplication exists.
    [[nodiscard]] static QString applicationVersion();

    [[nodiscard]] QString version() const;
    [[nodiscard]] QString status() const;

signals:
    void statusChanged();

private:
    void setStatus(const QString& status);

    QString status_;
};

}
