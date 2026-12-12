#pragma once

#include <QElapsedTimer>
#include <QJsonObject>
#include <QLocalSocket>
#include <QProcess>
#include <QTemporaryDir>
#include <QTimer>
#include <QVariantList>
#include <memory>

class DashboardController final : public QObject {
    Q_OBJECT
    Q_PROPERTY(QString state READ state NOTIFY changed)
    Q_PROPERTY(QString transport READ transport NOTIFY changed)
    Q_PROPERTY(QString scope READ scope NOTIFY changed)
    Q_PROPERTY(QString address READ address NOTIFY changed)
    Q_PROPERTY(QString fileRoot READ fileRoot NOTIFY changed)
    Q_PROPERTY(QString input READ input NOTIFY changed)
    Q_PROPERTY(QString monitor READ monitor NOTIFY changed)
    Q_PROPERTY(bool monitorApprovalBusy READ monitorApprovalBusy NOTIFY changed)
    Q_PROPERTY(bool startAtLogin READ startAtLogin NOTIFY changed)
    Q_PROPERTY(int paired READ paired NOTIFY changed)
    Q_PROPERTY(QVariantList devices READ devices NOTIFY changed)
    Q_PROPERTY(bool inUse READ inUse NOTIFY changed)
    Q_PROPERTY(QString activeDevice READ activeDevice NOTIFY changed)
    Q_PROPERTY(QString handoffDevice READ handoffDevice NOTIFY changed)
    Q_PROPERTY(QString qr READ qr NOTIFY changed)
    Q_PROPERTY(int remaining READ remaining NOTIFY changed)
    Q_PROPERTY(QString auth READ auth NOTIFY changed)
    Q_PROPERTY(QVariantList accounts READ accounts NOTIFY changed)
    Q_PROPERTY(QString account READ account NOTIFY changed)
    Q_PROPERTY(QString runningAccount READ runningAccount NOTIFY changed)
    Q_PROPERTY(bool removeBusy READ removeBusy NOTIFY changed)
    Q_PROPERTY(bool loginBusy READ loginBusy NOTIFY changed)
    Q_PROPERTY(bool browserReady READ browserReady NOTIFY changed)
    Q_PROPERTY(QString message READ message NOTIFY changed)
    Q_PROPERTY(int messagePage READ messagePage NOTIFY changed)
    Q_PROPERTY(bool failed READ failed NOTIFY changed)

public:
    explicit DashboardController(QObject *parent = nullptr);

    QString state() const { return m_state; }
    QString transport() const { return m_transport; }
    QString scope() const { return m_scope; }
    QString address() const { return m_address; }
    QString fileRoot() const { return m_fileRoot; }
    QString input() const { return m_input; }
    QString monitor() const { return m_monitor; }
    bool monitorApprovalBusy() const { return m_monitorApproval.state() != QProcess::NotRunning; }
    bool startAtLogin() const;
    int paired() const { return m_paired; }
    QVariantList devices() const { return m_devices; }
    bool inUse() const { return m_inUse; }
    QString activeDevice() const { return m_activeDevice; }
    QString handoffDevice() const { return m_handoffDevice; }
    QString qr() const { return m_qr; }
    int remaining() const { return m_remaining; }
    QString auth() const;
    QVariantList accounts() const;
    QString account() const { return m_account; }
    QString runningAccount() const { return m_state == "online" ? m_liveAccount : QString(); }
    bool removeBusy() const { return !m_removingAccount.isEmpty(); }
    bool loginBusy() const { return m_login.state() != QProcess::NotRunning; }
    bool browserReady() const { return m_browser.isValid(); }
    QString message() const { return m_message; }
    int messagePage() const { return m_messagePage; }
    bool failed() const { return m_failed; }

    Q_INVOKABLE void setTransport(const QString &transport);
    Q_INVOKABLE void setScope(const QString &scope);
    Q_INVOKABLE void setVisible(bool visible);
    Q_INVOKABLE void setStartAtLogin(bool enabled);
    Q_INVOKABLE void approveMonitor();
    Q_INVOKABLE void refresh();
    Q_INVOKABLE void start();
    Q_INVOKABLE void stop();
    Q_INVOKABLE void pair(bool control, bool metrics, bool files, bool terminal);
    Q_INVOKABLE void cancelPairing();
    Q_INVOKABLE void revoke(const QString &id);
    Q_INVOKABLE void handoff(const QString &id);
    Q_INVOKABLE void signIn();
    Q_INVOKABLE void addAccount(const QString &name, const QString &key, bool keyMode);
    Q_INVOKABLE void useAccount(const QString &account);
    Q_INVOKABLE void removeAccount(const QString &account);
    Q_INVOKABLE void openBrowser();
    Q_INVOKABLE void cancelSignIn();
    Q_INVOKABLE void openClient();

signals:
    void changed();

private:
    enum Page { Computer = 0, Devices = 1, Tailscale = 2 };

    void request(const QJsonObject &command);
    void readResponse();
    void unavailable();
    void clearSocket();
    void readLogin();
    void serviceFinished(int code);
    void beginRemoval();
    void finishRemoval(bool success);
    void setMessage(const QString &message, bool failed = false, Page page = Computer);
    QString configFile() const;
    QString accountConfig(const QString &account) const;
    QString legacyRunningAccount() const;
    void startLogin(const QString &config, const QString &hostname, QByteArray key = {});
    void startService(const QString &action);
    bool saveServiceSettings(const QString &account);
    void selectAccount(const QString &account);
    QString binary(const QString &name) const;
    QString autostartFile() const;

    QString m_config;
    QString m_socketPath;
    QString m_state = QStringLiteral("offline");
    QString m_transport;
    QString m_account;
    QString m_liveAccount;
    QString m_removingAccount;
    QString m_liveTransport;
    QString m_scope;
    QString m_address;
    QString m_fileRoot;
    QString m_input;
    QString m_monitor;
    QString m_handoffDevice;
    QString m_activeDevice;
    QString m_qr;
    QString m_message;
    QString m_pending;
    QVariantList m_devices;
    QByteArray m_request;
    QByteArray m_loginOutput;
    QUrl m_browser;
    std::unique_ptr<QTemporaryDir> m_candidate;
    QString m_candidateName;
    QLocalSocket m_socket;
    QProcess m_service;
    QProcess m_monitorApproval;
    QProcess m_login;
    QProcess m_removal;
    QTimer m_poll;
    QTimer m_deadline;
    QTimer m_loginDeadline;
    QElapsedTimer m_starting;
    int m_paired = 0;
    int m_remaining = 0;
    Page m_messagePage = Computer;
    bool m_inUse = false;
    bool m_failed = false;
    bool m_visible = false;
    bool m_verified = false;
    bool m_loginCanceled = false;
    bool m_keyEnrollment = false;
};
