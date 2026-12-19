#include "status_icon.hpp"

#include <titania/icons.hpp>

#include <QPainter>

namespace mix2do::ui {

QPixmap statusPixmap(char16_t glyph, QRgb color)
{
    QPixmap pixmap = titania::fluentIcon(glyph).pixmap(16, 16);
    QPainter painter(&pixmap);
    painter.setCompositionMode(QPainter::CompositionMode_SourceIn);
    painter.fillRect(pixmap.rect(), QColor(color));
    return pixmap;
}

}
