#pragma once

#include <QFrame>

class QLabel;
class QPushButton;
class QToolButton;

namespace mix2do::ui {

// A one-line message at the top of a pane: an icon, a title, the message, an optional action
// and a close button.
class MessageStrip final : public QFrame {
    Q_OBJECT

public:
    enum class Kind { error, warning, info };
    MessageStrip(Kind kind, QWidget* parent = nullptr);

    // Shows the strip, or hides it when title and text are empty.
    void show(const QString& title, const QString& text, const QString& action = {});
    [[nodiscard]] QString text() const;

signals:
    void actionClicked();
    void closed();

private:
    QLabel* icon_;
    QLabel* title_;
    QLabel* text_;
    QPushButton* action_;
    QToolButton* close_;
};

}
