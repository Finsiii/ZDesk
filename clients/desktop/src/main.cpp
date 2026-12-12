#include "session_window.hpp"

#include <QApplication>
#include <QCommandLineParser>
#include <QDir>
#include <QFile>
#include <QIcon>
#include <QQuickStyle>
#include <QStandardPaths>

#include <gst/gst.h>
#include <csignal>

int main(int argc, char **argv) {
#ifdef Q_OS_LINUX
    std::signal(SIGPIPE, SIG_IGN);
    if (qEnvironmentVariableIsEmpty("QT_QPA_PLATFORM")) qputenv("QT_QPA_PLATFORM", "xcb");
#endif
    QApplication app(argc, argv);
    QApplication::setOrganizationName(QStringLiteral("ZeroBits"));
    QApplication::setApplicationName(QStringLiteral("ZDesk"));
    QApplication::setDesktopFileName(QStringLiteral("com.zerobits.zdesk"));
    QApplication::setWindowIcon(QIcon(QStringLiteral(":/brand/com.zerobits.zdesk.svg")));
    QQuickStyle::setStyle(QStringLiteral("Basic"));
    QCommandLineParser arguments;
    arguments.addHelpOption();
    const QCommandLineOption address(QStringLiteral("host"), QStringLiteral("Connect to a LAN host or rendezvous endpoint"), QStringLiteral("address"));
    const QCommandLineOption pin(QStringLiteral("host-cert"), QStringLiteral("Read a verified host certificate or connection profile"), QStringLiteral("file"));
    const QCommandLineOption identity(QStringLiteral("identity"), QStringLiteral("Use a specific device identity file"), QStringLiteral("file"));
    const QCommandLineOption workspace(QStringLiteral("workspace"), QStringLiteral("Connect in Zero Video Mode"));
    arguments.addOptions({address, pin, identity, workspace});
    arguments.process(app);
    gst_init(nullptr, nullptr);

    const auto configuration = QStandardPaths::writableLocation(QStandardPaths::AppLocalDataLocation);
    if (configuration.isEmpty() || !QDir().mkpath(configuration)) return 1;
    SessionWindow window(arguments.isSet(identity) ? arguments.value(identity) : configuration + QStringLiteral("/device.identity"));
    window.show();
    if (arguments.isSet(address) && arguments.isSet(pin)) {
        QFile file(arguments.value(pin));
        if (!file.open(QIODevice::ReadOnly) || file.size() > 8192) return 1;
        const auto certificate = QString::fromUtf8(file.readAll());
        if (arguments.isSet(workspace)) window.connectWorkspace(arguments.value(address), certificate);
        else window.connectTo(arguments.value(address), certificate);
    }
    return app.exec();
}
