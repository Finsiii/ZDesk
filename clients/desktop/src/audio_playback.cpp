#include "audio_playback.hpp"
#include "core.h"

#include <QDebug>
#include <gst/app/gstappsrc.h>

#include <array>

namespace {
constexpr size_t maxOpusPacket = 1275;
constexpr auto packetDuration = 20 * GST_MSECOND;
constexpr auto maxPlayoutOffset = 120 * GST_MSECOND;
constexpr auto startupBuffer = 30 * GST_MSECOND;
constexpr uint64_t audioLengthMask = (1ULL << 11) - 1;

void feedAudio(std::stop_token stop, GstAppSrc *source, int64_t handle) {
    std::array<uint8_t, maxOpusPacket> encoded{};
    uint64_t firstPacketUs = 0;
    GstClockTime firstPlayout = GST_CLOCK_TIME_NONE;
    while (!stop.stop_requested()) {
        const auto packet = zdesk_synchronized_audio(handle, encoded.data(), encoded.size(), 40);
        if (packet < 0 || stop.stop_requested()) break;
        if (packet == 0) continue;
        const auto size = uint64_t(packet) & audioLengthMask;
        if (!size || size > encoded.size()) break;
        const auto metadata = uint64_t(packet);
        const auto timeUs = (metadata & ~zdeskCaptureTime) >> 11;
        const auto running = gst_element_get_current_running_time(GST_ELEMENT(source));
        const auto now = GST_CLOCK_TIME_IS_VALID(running) ? running : 0;
        auto playback = GST_CLOCK_TIME_NONE;
        const bool synchronized = (metadata & zdeskCaptureTime) != 0;
        if (synchronized)
            playback = now + zdesk_playout_delay(handle, timeUs) * GST_USECOND;
        else if (GST_CLOCK_TIME_IS_VALID(firstPlayout) && timeUs >= firstPacketUs)
            playback = firstPlayout + (timeUs - firstPacketUs) * GST_USECOND;
        const bool reset = !synchronized && (!GST_CLOCK_TIME_IS_VALID(playback)
            || playback > now + maxPlayoutOffset || now > playback + maxPlayoutOffset);
        if (reset) {
            firstPacketUs = timeUs;
            firstPlayout = now + startupBuffer;
            playback = firstPlayout;
        }
        auto *buffer = gst_buffer_new_allocate(nullptr, size, nullptr);
        if (!buffer) break;
        gst_buffer_fill(buffer, 0, encoded.data(), size);
        GST_BUFFER_PTS(buffer) = playback;
        GST_BUFFER_DURATION(buffer) = packetDuration;
        if (reset) GST_BUFFER_FLAG_SET(buffer, GST_BUFFER_FLAG_DISCONT);
        if (gst_app_src_push_buffer(source, buffer) != GST_FLOW_OK) break;
    }
    if (!stop.stop_requested()) gst_app_src_end_of_stream(source);
    gst_object_unref(source);
}

GstPadProbeReturn playbackStarted(GstPad *, GstPadProbeInfo *, gpointer) {
    qInfo("ZDesk audio playing (GStreamer Opus)");
    return GST_PAD_PROBE_REMOVE;
}
}

AudioPlayback::~AudioPlayback() { stop(); }

bool AudioPlayback::start(int64_t handle) {
    stop();
    GError *error = nullptr;
    pipeline_ = gst_parse_launch(
        "appsrc name=audio_source is-live=true format=time max-bytes=0 "
        "max-buffers=4 block=false leaky-type=downstream "
        "caps=\"audio/x-opus,rate=(int)48000,channels=(int)2,channel-mapping-family=(int)0\" "
        "! opusdec ! audioconvert ! audioresample ! volume name=audio_volume ! autoaudiosink", &error);
    if (error || !pipeline_ || !GST_IS_BIN(pipeline_)) {
        if (error) {
            qWarning("Could not initialize ZDesk audio playback: %s", error->message);
            g_error_free(error);
        }
        stop();
        return false;
    }
    auto *source = gst_bin_get_by_name(GST_BIN(pipeline_), "audio_source");
    volume_ = gst_bin_get_by_name(GST_BIN(pipeline_), "audio_volume");
    if (!source || !volume_) {
        if (source) gst_object_unref(source);
        stop();
        return false;
    }
    g_object_set(volume_, "volume", level_, "mute", gboolean(muted_), nullptr);
    if (auto *pad = gst_element_get_static_pad(volume_, "src")) {
        gst_pad_add_probe(pad, GST_PAD_PROBE_TYPE_BUFFER, playbackStarted, nullptr, nullptr);
        gst_object_unref(pad);
    }
    if (gst_element_set_state(pipeline_, GST_STATE_PLAYING) == GST_STATE_CHANGE_FAILURE) {
        gst_object_unref(source);
        stop();
        return false;
    }
    feeder_ = std::jthread(feedAudio, GST_APP_SRC(source), handle);
    return true;
}

void AudioPlayback::stop() {
    if (feeder_.joinable()) {
        feeder_.request_stop();
        feeder_.join();
    }
    if (volume_) {
        gst_object_unref(volume_);
        volume_ = nullptr;
    }
    if (pipeline_) {
        gst_element_set_state(pipeline_, GST_STATE_NULL);
        gst_object_unref(pipeline_);
        pipeline_ = nullptr;
    }
}

void AudioPlayback::setVolume(double level) {
    level_ = qBound(0.0, level, 1.0);
    if (volume_) g_object_set(volume_, "volume", level_, nullptr);
}

void AudioPlayback::setMuted(bool muted) {
    muted_ = muted;
    if (volume_) g_object_set(volume_, "mute", gboolean(muted_), nullptr);
}

QString AudioPlayback::takeError() const {
    if (!pipeline_) return {};
    auto *bus = gst_element_get_bus(pipeline_);
    if (!bus) return {};
    auto *message = gst_bus_pop_filtered(bus, GstMessageType(GST_MESSAGE_ERROR | GST_MESSAGE_EOS));
    gst_object_unref(bus);
    if (!message) return {};
    GError *error = nullptr;
    if (GST_MESSAGE_TYPE(message) == GST_MESSAGE_ERROR)
        gst_message_parse_error(message, &error, nullptr);
    const auto description = error ? QString::fromUtf8(error->message) : QStringLiteral("Audio pipeline stopped");
    if (error) g_error_free(error);
    gst_message_unref(message);
    return description;
}
