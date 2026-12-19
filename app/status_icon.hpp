#pragma once

#include <QPixmap>

namespace mix2do::ui {

// A glyph of titania::glyph in one of the status colors of titania::colors.
[[nodiscard]] QPixmap statusPixmap(char16_t glyph, QRgb color);

}
