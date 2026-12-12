#include "controller.hpp"

#include <QGuiApplication>
#include <QFontDatabase>
#include <QIcon>
#include <QQmlApplicationEngine>
#include <QQmlContext>
#include <QQuickStyle>
#include <QQuickWindow>

int main(int argc, char **argv) {
    if (qEnvironmentVariableIsEmpty("QT_QUICK_BACKEND"))
        QQuickWindow::setGraphicsApi(QSGRendererInterface::Software);
    QGuiApplication app(argc, argv);
    QGuiApplication::setOrganizationName(QStringLiteral("ZeroBits"));
    QGuiApplication::setApplicationName(QStringLiteral("ZDesk Dashboard"));
    QGuiApplication::setDesktopFileName(QStringLiteral("com.zerobits.zdesk.dashboard"));
    QGuiApplication::setWindowIcon(QIcon(QStringLiteral(":/brand/com.zerobits.zdesk.svg")));
    const auto families = QFontDatabase::applicationFontFamilies(
        QFontDatabase::addApplicationFont(QStringLiteral(":/fonts/instrument_sans.ttf")));
    if (!families.isEmpty()) app.setFont(QFont(families.first()));
    QQuickStyle::setStyle(QStringLiteral("Basic"));

    DashboardController controller;
    QQmlApplicationEngine engine;
    engine.rootContext()->setContextProperty(QStringLiteral("host"), &controller);
    engine.load(QUrl(QStringLiteral("qrc:/Dashboard.qml")));
    if (engine.rootObjects().isEmpty()) return 1;
    return app.exec();
}
