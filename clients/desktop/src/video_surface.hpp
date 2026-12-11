#pragma once

#include <QElapsedTimer>
#include <QWidget>

#include <gst/gst.h>

#include <cstdint>
#include <thread>

class VideoSurface final : public QWidget {
    Q_OBJECT
public:
    explicit VideoSurface(QWidget *parent = nullptr);
    ~VideoSurface() override;

    bool start(int64_t handle, QSize resolution, bool control, bool hardware);
    void stop();
    QString decoder() const { return decoder_; }
    QString takeError();

protected:
    void mouseMoveEvent(QMouseEvent *event) override;
    void mousePressEvent(QMouseEvent *event) override;
    void mouseReleaseEvent(QMouseEvent *event) override;
    void wheelEvent(QWheelEvent *event) override;
    void keyPressEvent(QKeyEvent *event) override;
    void keyReleaseEvent(QKeyEvent *event) override;
    void focusOutEvent(QFocusEvent *event) override;

private:
    void send(int kind, int a = 0, int b = 0) const;
    bool movePointer(QPointF position) const;
    void button(QMouseEvent *event, bool pressed);
    void key(QKeyEvent *event, bool pressed);

    int64_t handle_ = 0;
    bool control_ = false;
    QSize resolution_;
    QString decoder_;
    GstElement *pipeline_ = nullptr;
    std::jthread feeder_;
    QElapsedTimer motion_;
};
