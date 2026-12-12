#pragma once

#include <QElapsedTimer>
#include <QJsonObject>
#include <QLocalSocket>
#include <QProcess>
#include <QTimer>

class DashboardController final : public QObject {
    Q_OBJECT
    Q_PROPERTY(QString state READ state NOTIFY changed)
    Q_PROPERTY(QString transport READ transport NOTIFY changed)
    Q_PROPERTY(QString scope READ scope NOTIFY changed)
    Q_PROPERTY(QString address READ address NOTIFY changed)
    Q_PROPERTY(QString fileRoot READ fileRoot NOTIFY changed)
    Q_PROPERTY(int paired READ paired NOTIFY changed)
    Q_PROPERTY(bool inUse READ inUse NOTIFY changed)
    Q_PROPERTY(QString qr READ qr NOTIFY changed)
    Q_PROPERTY(int remaining READ remaining NOTIFY changed)
    Q_PROPERTY(QString auth READ auth NOTIFY changed)
    Q_PROPERTY(bool loginBusy READ loginBusy NOTIFY changed)
    Q_PROPERTY(bool browserReady READ browserReady NOTIFY changed)
    Q_PROPERTY(QString message READ message NOTIFY changed)
    Q_PROPERTY(bool failed READ failed NOTIFY changed)

public:
    explicit DashboardController(QObject *parent = nullptr);

    QString state() const { return m_state; }
    QString transport() const { return m_transport; }
    QString scope() const { return m_scope; }
    QString address() const { return m_address; }
    QString fileRoot() const { return m_fileRoot; }
    int paired() const { return m_paired; }
    bool inUse() const { return m_inUse; }
    QString qr() const { return m_qr; }
    int remaining() const { return m_remaining; }
    QString auth() const;
    bool loginBusy() const { return m_login.state() != QProcess::NotRunning; }
    bool browserReady() const { return m_browser.isValid(); }
    QString message() const { return m_message; }
    bool failed() const { return m_failed; }

    Q_INVOKABLE void setTransport(const QString &transport);
    Q_INVOKABLE void setScope(const QString &scope);
    Q_INVOKABLE void setVisible(bool visible);
    Q_INVOKABLE void refresh();
    Q_INVOKABLE void start();
    Q_INVOKABLE void stop();
    Q_INVOKABLE void pair(bool control, bool metrics, bool files, bool terminal);
    Q_INVOKABLE void cancelPairing();
    Q_INVOKABLE void signIn();
    Q_INVOKABLE void openBrowser();
    Q_INVOKABLE void cancelSignIn();
    Q_INVOKABLE void openClient();

signals:
    void changed();

private:
    void request(const QJsonObject &command);
    void readResponse();
    void unavailable();
    void clearSocket();
    void readLogin();
    void serviceFinished(int code);
    void setMessage(const QString &message, bool failed = false);
    QString configFile() const;
    QString binary(const QString &name) const;

    QString m_config;
    QString m_socketPath;
    QString m_state = QStringLiteral("offline");
    QString m_transport;
    QString m_liveTransport;
    QString m_scope;
    QString m_address;
    QString m_fileRoot;
    QString m_qr;
    QString m_message;
    QString m_pending;
    QByteArray m_request;
    QByteArray m_loginOutput;
    QUrl m_browser;
    QLocalSocket m_socket;
    QProcess m_service;
    QProcess m_login;
    QTimer m_poll;
    QTimer m_deadline;
    QTimer m_loginDeadline;
    QElapsedTimer m_starting;
    int m_paired = 0;
    int m_remaining = 0;
    bool m_inUse = false;
    bool m_failed = false;
    bool m_visible = false;
    bool m_verified = false;
    bool m_loginCanceled = false;
};
