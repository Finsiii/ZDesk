#pragma once

#include <QString>
#include <gst/gst.h>

#include <cstdint>
#include <thread>

class AudioPlayback final {
public:
    ~AudioPlayback();
    bool start(int64_t handle);
    void stop();
    void setVolume(double level);
    void setMuted(bool muted);
    QString takeError() const;

private:
    GstElement *pipeline_ = nullptr;
    GstElement *volume_ = nullptr;
    std::jthread feeder_;
    double level_ = 1.0;
    bool muted_ = false;
};
