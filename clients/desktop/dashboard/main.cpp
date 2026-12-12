#include "controller.hpp"

#include <QGuiApplication>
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
    QQuickStyle::setStyle(QStringLiteral("Basic"));

    DashboardController controller;
    QQmlApplicationEngine engine;
    engine.rootContext()->setContextProperty(QStringLiteral("host"), &controller);
    engine.load(QUrl(QStringLiteral("qrc:/Dashboard.qml")));
    if (engine.rootObjects().isEmpty()) return 1;
    return app.exec();
}
