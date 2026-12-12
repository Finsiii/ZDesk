#include "video_surface.hpp"
#include "core.h"

#include <QFocusEvent>
#include <QKeyEvent>
#include <QMouseEvent>
#include <QWheelEvent>

#include <gst/app/gstappsrc.h>
#include <gst/video/videooverlay.h>

#include <algorithm>
#include <cmath>
#include <memory>
#include <vector>

namespace {
constexpr uint64_t lengthMask = (1ULL << 22) - 1;
constexpr uint64_t keyframeBit = 1ULL << 22;
constexpr size_t frameLimit = 2 * 1024 * 1024;

bool hasElement(const char *name) {
    auto *factory = gst_element_factory_find(name);
    if (!factory) return false;
    gst_object_unref(factory);
    return true;
}

int keyCode(const QKeyEvent &event) {
    const auto scan = event.nativeScanCode();
#ifdef Q_OS_WIN
    if (scan > 0 && scan < 0x100) return int(scan);
    switch (event.key()) {
    case Qt::Key_Control: return 97;
    case Qt::Key_AltGr: return 100;
    case Qt::Key_Meta: return 125;
    case Qt::Key_Return: case Qt::Key_Enter: return 96;
    case Qt::Key_Insert: return 110;
    case Qt::Key_Delete: return 111;
    case Qt::Key_Home: return 102;
    case Qt::Key_End: return 107;
    case Qt::Key_PageUp: return 104;
    case Qt::Key_PageDown: return 109;
    case Qt::Key_Left: return 105;
    case Qt::Key_Right: return 106;
    case Qt::Key_Up: return 103;
    case Qt::Key_Down: return 108;
    case Qt::Key_Slash: return 98;
    default: return 0;
    }
#else
    return scan > 8 && scan <= 255 ? int(scan - 8) : 0;
#endif
}

void feed(std::stop_token stop, GstAppSrc *source, int64_t handle) {
    std::vector<uint8_t> encoded(frameLimit);
    bool waitingForKeyframe = true;
    while (!stop.stop_requested()) {
        const auto value = zdesk_timed_frame(handle, encoded.data(), encoded.size(), 30);
        if (value < 0) break;
        if (value == 0) continue;
        const auto metadata = uint64_t(value);
        const bool keyframe = (metadata & keyframeBit) != 0;
        if (waitingForKeyframe && !keyframe) continue;
        if (gst_app_src_get_current_level_buffers(source) >= 3) {
            waitingForKeyframe = true;
            continue;
        }
        waitingForKeyframe = false;
        const auto size = metadata & lengthMask;
        auto *buffer = gst_buffer_new_allocate(nullptr, size, nullptr);
        if (!buffer) break;
        gst_buffer_fill(buffer, 0, encoded.data(), size);
        const auto running = gst_element_get_current_running_time(GST_ELEMENT(source));
        const auto now = GST_CLOCK_TIME_IS_VALID(running) ? running : 0;
        const auto delayUs = (metadata & zdeskCaptureTime)
            ? zdesk_playout_delay(handle, (metadata & ~zdeskCaptureTime) >> 23) : 0;
        GST_BUFFER_PTS(buffer) = now + delayUs * GST_USECOND;
        if (!keyframe) GST_BUFFER_FLAG_SET(buffer, GST_BUFFER_FLAG_DELTA_UNIT);
        if (gst_app_src_push_buffer(source, buffer) != GST_FLOW_OK) break;
    }
    gst_object_unref(source);
}
}

VideoSurface::VideoSurface(QWidget *parent) : QWidget(parent) {
    setAttribute(Qt::WA_NativeWindow);
    setAutoFillBackground(true);
    auto background = palette();
    background.setColor(QPalette::Window, Qt::black);
    setPalette(background);
    setFocusPolicy(Qt::StrongFocus);
    setMouseTracking(true);
}

VideoSurface::~VideoSurface() { stop(); }

bool VideoSurface::start(int64_t handle, QSize resolution, bool control, bool hardware) {
    stop();
    handle_ = handle;
    resolution_ = resolution;
    control_ = control;
    motion_.start();
#ifdef Q_OS_WIN
    const bool accelerated = hardware && hasElement("d3d11h264dec");
    const char *decoder = accelerated ? "d3d11h264dec" : "avdec_h264";
    const char *sink = "d3d11videosink";
#else
    const bool accelerated = hardware && hasElement("vah264dec") && hasElement("glimagesink");
    const char *decoder = accelerated ? "vah264dec" : "avdec_h264";
    const char *sink = accelerated ? "glimagesink" : "ximagesink";
#endif
    decoder_ = QString::fromLatin1(decoder);
    if (!hasElement(decoder) || !hasElement(sink)) return false;
    const auto middle = accelerated ? QString() : QStringLiteral(" ! videoconvert");
    const auto launch = QStringLiteral(
        "appsrc name=encoded is-live=true block=false format=time max-buffers=3 max-bytes=0 "
        "caps=\"video/x-h264,stream-format=(string)byte-stream,alignment=(string)au\" "
        "! h264parse ! %1%2 ! %3 name=output sync=true force-aspect-ratio=true")
        .arg(decoder_, middle, QString::fromLatin1(sink)).toUtf8();
    GError *problem = nullptr;
    pipeline_ = gst_parse_launch(launch.constData(), &problem);
    if (problem || !pipeline_ || !GST_IS_BIN(pipeline_)) {
        if (problem) g_error_free(problem);
        stop();
        return false;
    }
    auto *output = gst_bin_get_by_name(GST_BIN(pipeline_), "output");
    auto *source = gst_bin_get_by_name(GST_BIN(pipeline_), "encoded");
    const bool valid = output && GST_IS_VIDEO_OVERLAY(output) && source;
    if (valid) {
        auto *overlay = GST_VIDEO_OVERLAY(output);
        gst_video_overlay_set_window_handle(overlay, guintptr(winId()));
        gst_video_overlay_handle_events(overlay, FALSE);
    }
    if (output) gst_object_unref(output);
    if (!valid || gst_element_set_state(pipeline_, GST_STATE_PLAYING) == GST_STATE_CHANGE_FAILURE) {
        if (source) gst_object_unref(source);
        stop();
        return false;
    }
    feeder_ = std::jthread(feed, GST_APP_SRC(source), handle);
    setFocus(Qt::OtherFocusReason);
    return true;
}

void VideoSurface::stop() {
    send(6);
    handle_ = 0;
    if (feeder_.joinable()) {
        feeder_.request_stop();
        feeder_.join();
    }
    if (pipeline_) {
        gst_element_set_state(pipeline_, GST_STATE_NULL);
        gst_object_unref(pipeline_);
        pipeline_ = nullptr;
    }
}

QString VideoSurface::takeError() {
    if (!pipeline_) return {};
    auto *bus = gst_element_get_bus(pipeline_);
    auto *message = gst_bus_pop_filtered(bus, GstMessageType(GST_MESSAGE_ERROR | GST_MESSAGE_EOS));
    gst_object_unref(bus);
    if (!message) return {};
    QString detail = tr("Video pipeline stopped");
    if (GST_MESSAGE_TYPE(message) == GST_MESSAGE_ERROR) {
        GError *error = nullptr;
        gst_message_parse_error(message, &error, nullptr);
        if (error) {
            detail = QString::fromUtf8(error->message);
            g_error_free(error);
        }
    }
    gst_message_unref(message);
    return detail;
}

void VideoSurface::send(int kind, int a, int b) const {
    if (control_ && handle_ > 0) zdesk_input(handle_, kind, a, b);
}

bool VideoSurface::movePointer(QPointF position) const {
    if (!resolution_.isValid()) return false;
    const auto fitted = resolution_.scaled(size(), Qt::KeepAspectRatio);
    if (fitted.isEmpty()) return false;
    const double x = (position.x() - (width() - fitted.width()) / 2.0) / fitted.width();
    const double y = (position.y() - (height() - fitted.height()) / 2.0) / fitted.height();
    if (x < 0 || y < 0 || x > 1 || y > 1) return false;
    send(0, int(std::lround(x * 65535.0)), int(std::lround(y * 65535.0)));
    return true;
}

void VideoSurface::mouseMoveEvent(QMouseEvent *event) {
    if (motion_.elapsed() >= 8) {
        motion_.restart();
        movePointer(event->position());
    }
}

void VideoSurface::button(QMouseEvent *event, bool pressed) {
    const bool inside = movePointer(event->position());
    if (pressed && !inside) return;
    int kind;
    switch (event->button()) {
    case Qt::LeftButton: kind = 1; break;
    case Qt::MiddleButton: kind = 2; break;
    case Qt::RightButton: kind = 3; break;
    default: return;
    }
    send(kind, pressed ? 1 : 0);
}

void VideoSurface::mousePressEvent(QMouseEvent *event) { button(event, true); }
void VideoSurface::mouseReleaseEvent(QMouseEvent *event) { button(event, false); }

void VideoSurface::wheelEvent(QWheelEvent *event) {
    if (!movePointer(event->position())) return;
    const auto delta = event->angleDelta();
    send(4, std::clamp(delta.x() / 120, -8, 8), std::clamp(-delta.y() / 120, -8, 8));
}

void VideoSurface::key(QKeyEvent *event, bool pressed) {
    const int code = keyCode(*event);
    if (code > 0 && !event->isAutoRepeat()) send(5, code, int(pressed));
    event->accept();
}

void VideoSurface::keyPressEvent(QKeyEvent *event) { key(event, true); }
void VideoSurface::keyReleaseEvent(QKeyEvent *event) { key(event, false); }

void VideoSurface::focusOutEvent(QFocusEvent *event) {
    send(6);
    QWidget::focusOutEvent(event);
}
