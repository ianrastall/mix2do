#pragma once

#include <mix2do/main_view_model.hpp>

#include <QWidget>

#include <optional>
#include <vector>

class QScrollBar;

namespace mix2do::ui {

// The mix drawn against time: songs alternate between two strips so overlaps are visible, with a
// lane for samples below. Songs are placed by their intros and outros and cannot be dragged.
//
// In the upper half of a song the Intro and Outro lines can be dragged; in the lower half, its
// two ends. While one is dragged the song stays still on screen and its neighbours move.
class TimelineView final : public QWidget {
    Q_OBJECT

public:
    explicit TimelineView(MainViewModel& model, QWidget* parent = nullptr);

    void zoomIn();
    void zoomOut();
    void showWholeMix();
    void showCurrent();
    // Shows the stretch where the chosen song takes over from the one before it.
    // `row` is that of the segue's second song.
    void showSegue(qsizetype row);
    [[nodiscard]] bool showsSegue(qsizetype row) const;
    // Moves the marker, volume point or cursor that was last used by `frames`.
    void nudge(qint64 frames);

    // Commands at the cursor, for the chosen song. The cursor stays on the same moment of the song.
    void markAtCursor(Marker marker);
    void addVolumePointAtCursor();
    void removeVolumePoint();
    [[nodiscard]] bool hasVolumePoint() const { return active_.part == Part::point; }

    // The cursor when it is inside the chosen song, in that song's own time.
    [[nodiscard]] std::optional<qint64> cursorInCurrent() const;

    [[nodiscard]] QSize sizeHint() const override;

signals:
    // A right-click on a song or sample; the cursor and the choice have already moved there.
    void menuRequested(const QPoint& globalPosition);
    // Another marker or volume point is the one that Remove volume point and the arrow keys act on.
    void activeChanged();

protected:
    void paintEvent(QPaintEvent* event) override;
    void resizeEvent(QResizeEvent* event) override;
    void mousePressEvent(QMouseEvent* event) override;
    void mouseMoveEvent(QMouseEvent* event) override;
    void mouseReleaseEvent(QMouseEvent* event) override;
    void mouseDoubleClickEvent(QMouseEvent* event) override;
    void leaveEvent(QEvent* event) override;
    void wheelEvent(QWheelEvent* event) override;
    void keyPressEvent(QKeyEvent* event) override;
    void dragEnterEvent(QDragEnterEvent* event) override;
    void dragMoveEvent(QDragMoveEvent* event) override;
    void dropEvent(QDropEvent* event) override;

private:
    enum class Part { none, ruler, marker, fade, point, song, sampleBody, sampleStart, sampleEnd };
    struct Hit {
        Part part = Part::none;
        quint64 id = 0;
        Marker marker = Marker::in;
        bool fadeIn = false;
        size_t point = 0;
        bool operator==(const Hit&) const = default;
    };
    struct Lanes {
        double top, height, sampleTop, sampleRow;
    };

    [[nodiscard]] Lanes lanes() const;
    [[nodiscard]] QRectF songRect(const Entry& e) const;
    [[nodiscard]] QRectF sampleRect(const Sample& s) const;
    [[nodiscard]] double x(double frame) const { return (frame - scroll_) / scale_; }
    [[nodiscard]] double frameAt(double x) const { return scroll_ + x * scale_; }
    [[nodiscard]] Hit hitTest(const QPointF& p) const;
    [[nodiscard]] double volumeY(const Entry& e, const QRectF& r, qint64 local) const;
    void drawRuler(QPainter& painter);
    void drawSong(QPainter& painter, const Entry& e, qsizetype index);
    void drawMissing(QPainter& painter, const QRectF& r);
    void drawSample(QPainter& painter, const Sample& s, qsizetype index);
    void drawWave(QPainter& painter, const QRectF& clip, double middle, double half, bool sample, qsizetype index, const QColor& color);
    void zoom(double factor, double aroundX);
    void setScroll(double scroll);
    [[nodiscard]] double mostScroll() const;
    void updateBar();
    void updateCursor(const Hit& hit);
    void setActive(const Hit& hit);
    void moveMarker(quint64 id, Marker marker, qint64 local);
    void movePoint(const QPointF& p);
    void follow();

    MainViewModel& model_;
    QScrollBar* bar_;
    double scroll_ = 0; // mix frame at the left edge
    double scale_ = 1; // frames per pixel
    bool whole_ = true; // keep the whole mix in view until the user zooms
    Hit hover_, drag_, active_;
    QPointF pressed_;
    qint64 grabbed_ = 0; // where the dragged thing was when the drag began
    std::vector<float> lows_, highs_, gains_;
};

}
