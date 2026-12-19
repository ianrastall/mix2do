#include "message_strip.hpp"

#include "status_icon.hpp"

#include <titania/icons.hpp>
#include <titania/theme.hpp>

#include <QHBoxLayout>
#include <QLabel>
#include <QPushButton>
#include <QToolButton>

namespace mix2do::ui {

MessageStrip::MessageStrip(Kind kind, QWidget* parent)
    : QFrame(parent)
{
    setFrameShape(QFrame::StyledPanel);
    setBackgroundRole(QPalette::Button);
    setAutoFillBackground(true);
    auto* layout = new QHBoxLayout(this);
    layout->setContentsMargins(12, 8, 8, 8);
    layout->setSpacing(8);

    icon_ = new QLabel(this);
    const char16_t glyph = kind == Kind::error ? titania::glyph::error
        : kind == Kind::warning              ? titania::glyph::warning
                                             : titania::glyph::info;
    // Status colors mark the icon only.
    icon_->setPixmap(kind == Kind::info ? titania::fluentIcon(glyph).pixmap(16, 16)
                                        : statusPixmap(glyph, kind == Kind::error ? titania::colors::error : titania::colors::warning));
    icon_->setAlignment(Qt::AlignTop);
    layout->addWidget(icon_);

    title_ = new QLabel(this);
    QFont bold = title_->font();
    bold.setWeight(QFont::DemiBold);
    title_->setFont(bold);
    title_->setAlignment(Qt::AlignTop);
    layout->addWidget(title_);

    text_ = new QLabel(this);
    text_->setWordWrap(true);
    text_->setTextInteractionFlags(Qt::TextSelectableByMouse);
    text_->setAlignment(Qt::AlignTop | Qt::AlignLeft);
    layout->addWidget(text_, 1);

    action_ = new QPushButton(this);
    action_->hide();
    connect(action_, &QPushButton::clicked, this, &MessageStrip::actionClicked);
    layout->addWidget(action_, 0, Qt::AlignTop);

    close_ = new QToolButton(this);
    close_->setIcon(titania::fluentIcon(titania::glyph::cancel));
    close_->setAutoRaise(true);
    close_->setToolTip(QStringLiteral("Close"));
    close_->setAccessibleName(QStringLiteral("Close"));
    connect(close_, &QToolButton::clicked, this, [this] {
        hide();
        emit closed();
    });
    layout->addWidget(close_, 0, Qt::AlignTop);
    hide();
}

void MessageStrip::show(const QString& title, const QString& text, const QString& action)
{
    if (title.isEmpty() && text.isEmpty()) {
        hide();
        return;
    }
    title_->setText(title);
    title_->setVisible(!title.isEmpty());
    text_->setText(text);
    action_->setText(action);
    action_->setVisible(!action.isEmpty());
    setAccessibleName(title + QStringLiteral(". ") + text);
    QFrame::show();
}

QString MessageStrip::text() const
{
    return text_->text();
}

}
