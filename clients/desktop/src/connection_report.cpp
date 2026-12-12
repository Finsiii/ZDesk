#include "connection_report.hpp"

#include <QCoreApplication>
#include <QJsonObject>
#include <QStringList>

namespace {
QString tr(const char *text) {
    return QCoreApplication::translate("ConnectionDoctor", text);
}
}

QString connectionReport(const QJsonObject &details, QStringView decoder) {
    const auto state = details.value(QStringLiteral("state")).toString();
    const auto route = details.value(QStringLiteral("connection_type")).toString();
    const auto format = details.value(QStringLiteral("format")).toObject();
    const auto host = details.value(QStringLiteral("host_stats")).toObject();
    const auto frames = details.value(QStringLiteral("frames")).toInteger();
    const auto dropped = details.value(QStringLiteral("dropped")).toInteger();
    QStringList lines;
    if (state == QStringLiteral("reconnecting")) lines << tr("Reconnecting");
    if (state == QStringLiteral("failed")) lines << tr("Connection failed");
    if (state == QStringLiteral("closed")) lines << tr("Session ended");
    if (route == QStringLiteral("lan")) lines << tr("LAN session");
    if (route == QStringLiteral("direct")) lines << tr("Direct Internet session");
    if (route == QStringLiteral("relay")) lines << tr("TURN relay session");
    const auto provider = details.value(QStringLiteral("provider")).toString();
    if (provider == QStringLiteral("native_lan")) lines << tr("Networking provider · Native LAN");
    if (provider == QStringLiteral("rendezvous")) lines << tr("Networking provider · ZDesk rendezvous");
    const auto connectMs = details.value(QStringLiteral("connect_ms")).toInteger();
    if (connectMs > 0) lines << tr("Connection setup · %1 ms").arg(connectMs);
    const auto rtt = details.value(QStringLiteral("rtt_us")).toInteger();
    if (rtt > 0) lines << tr("Round-trip time · %1 ms").arg(rtt / 1000.0, 0, 'f', 1);

    const auto width = format.value(QStringLiteral("width")).toInt();
    const auto height = format.value(QStringLiteral("height")).toInt();
    if (width > 0 && height > 0) {
        lines << QString() << tr("Video · H.264, %1 × %2").arg(width).arg(height);
        if (decoder == u"avdec_h264" || decoder == u"vah264dec" || decoder == u"d3d11h264dec")
            lines << tr("Decoder · %1").arg(decoder);
        lines << tr("Received frames · %1").arg(frames);
        lines << tr("Dropped at client · %1").arg(dropped);
    }

    if (host.isEmpty()) {
        lines << QString() << tr("Host statistics unavailable");
    } else {
        lines << QString() << tr("Host");
        const auto capture = host.value(QStringLiteral("capture_backend")).toString();
        if (capture == QStringLiteral("x11")) lines << tr("Capture · X11");
        if (capture == QStringLiteral("wayland-portal")) lines << tr("Capture · Wayland portal");
        if (capture == QStringLiteral("wayland-hyprland"))
            lines << tr("Capture · Wayland portal · Hyprland input");
        const auto encoder = host.value(QStringLiteral("encoder")).toString();
        if (encoder == QStringLiteral("x264enc") || encoder == QStringLiteral("nvh264enc") ||
            encoder == QStringLiteral("vah264enc"))
            lines << tr("Encoder · %1").arg(encoder);
        const auto profile = host.value(QStringLiteral("profile")).toString().toLower();
        if (profile == QStringLiteral("fixed")) lines << tr("Profile · Fixed");
        if (profile == QStringLiteral("eco")) lines << tr("Profile · Eco");
        if (profile == QStringLiteral("balanced")) lines << tr("Profile · Balanced");
        if (profile == QStringLiteral("performance")) lines << tr("Profile · Performance");
        if (profile == QStringLiteral("quality")) lines << tr("Profile · Quality");
        if (profile == QStringLiteral("custom")) lines << tr("Profile · Custom");
        lines << tr("Video startup · %1 ms").arg(host.value(QStringLiteral("startup_ms")).toInteger());
        lines << tr("Frame rate limit · %1 FPS").arg(host.value(QStringLiteral("fps_limit")).toInteger());
        lines << tr("Encoder target · %1 kbit/s").arg(host.value(QStringLiteral("target_kbps")).toInteger());
        lines << tr("Sent frames · %1").arg(host.value(QStringLiteral("frames")).toInteger());
        lines << tr("Skipped before encoding · %1").arg(host.value(QStringLiteral("skipped_frames")).toInteger());
        const auto elapsed = host.value(QStringLiteral("elapsed_ms")).toInteger();
        if (elapsed > 0) {
            const auto bytes = host.value(QStringLiteral("bytes")).toInteger();
            lines << tr("Average H.264 payload · %1 kbit/s").arg(8.0 * bytes / elapsed, 0, 'f', 1);
        }
    }
    if (state == QStringLiteral("connected") && frames == 0)
        lines << QString() << tr("If video stays blank, check the host’s screen sharing prompt and encoder.");
    if (dropped > 0)
        lines << QString() << tr("If video stutters, try lowering the host’s frame rate or resolution.");
    return lines.join(u'\n').trimmed();
}
