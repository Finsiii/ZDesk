#include "controller.hpp"

#include <QCoreApplication>
#include <QDesktopServices>
#include <QDir>
#include <QFileInfo>
#include <QJsonArray>
#include <QJsonDocument>
#include <QProcessEnvironment>
#include <QRegularExpression>
#include <QSaveFile>
#include <QSettings>
#include <QStandardPaths>
#include <utility>

namespace {
constexpr int statusIntervalMs = 1800;
constexpr int socketTimeoutMs = 1500;
constexpr int serviceStartTimeoutMs = 26000;
constexpr int responseLimit = 96 * 1024;
const auto unit = QStringLiteral("zdesk-dashboard-host.service");

bool isAccountId(const QString &id) {
    static const QRegularExpression pattern(QStringLiteral("^account-[A-Za-z0-9]{6}$"));
    return pattern.match(id).hasMatch();
}
}

DashboardController::DashboardController(QObject *parent)
    : QObject(parent),
      m_config(QStandardPaths::writableLocation(QStandardPaths::GenericConfigLocation) + "/zdesk"),
      m_socketPath(QStandardPaths::writableLocation(QStandardPaths::RuntimeLocation) + "/zdesk-dashboard/host.sock") {
    const QSettings settings;
    m_account = settings.value("account", "legacy").toString();
    if (!m_account.isEmpty() && !QFileInfo::exists(configFile()))
        m_account = "legacy";
    m_transport = settings.value("transport", QFileInfo::exists(configFile()) ? "tailnet" : "lan").toString();
    m_scope = settings.value("scope", "share").toString();
    if (m_transport != "tailnet") m_transport = "lan";
    if (m_scope != "system") m_scope = "share";
    m_poll.setInterval(statusIntervalMs);
    m_deadline.setSingleShot(true);
    m_loginDeadline.setSingleShot(true);
    m_socket.setReadBufferSize(responseLimit + 1);
    m_service.setStandardOutputFile(QProcess::nullDevice());
    m_service.setStandardErrorFile(QProcess::nullDevice());
    m_monitorApproval.setStandardOutputFile(QProcess::nullDevice());
    m_monitorApproval.setStandardErrorFile(QProcess::nullDevice());
    m_login.setStandardErrorFile(QProcess::nullDevice());
    m_removal.setStandardOutputFile(QProcess::nullDevice());

    connect(&m_poll, &QTimer::timeout, this, &DashboardController::refresh);
    connect(&m_deadline, &QTimer::timeout, this, &DashboardController::unavailable);
    connect(&m_socket, &QLocalSocket::connected, this, [this] { m_socket.write(m_request); });
    connect(&m_socket, &QLocalSocket::readyRead, this, &DashboardController::readResponse);
    connect(&m_socket, &QLocalSocket::errorOccurred, this, [this] {
        if (!m_pending.isEmpty()) unavailable();
    });
    connect(&m_service, &QProcess::finished, this, [this](int code) { serviceFinished(code); });
    connect(&m_service, &QProcess::errorOccurred, this, [this](QProcess::ProcessError error) {
        if (error == QProcess::FailedToStart) serviceFinished(1);
    });
    connect(&m_monitorApproval, &QProcess::stateChanged, this, &DashboardController::changed);
    connect(&m_monitorApproval, &QProcess::finished, this, [this](int code, QProcess::ExitStatus status) {
        if (code == 0 && status == QProcess::NormalExit) {
            setMessage(tr("Monitor permission saved."));
            refresh();
        } else {
            setMessage(tr("Monitor permission was not saved. Select a whole monitor and enable Allow a restore token."), true);
        }
    });
    connect(&m_monitorApproval, &QProcess::errorOccurred, this, [this](QProcess::ProcessError error) {
        if (error == QProcess::FailedToStart) setMessage(tr("Could not open monitor approval."), true);
    });
    connect(&m_removal, &QProcess::finished, this, [this](int code, QProcess::ExitStatus status) {
        finishRemoval(code == 0 && status == QProcess::NormalExit);
    });
    connect(&m_removal, &QProcess::errorOccurred, this, [this](QProcess::ProcessError error) {
        if (error == QProcess::FailedToStart) finishRemoval(false);
    });
    connect(&m_login, &QProcess::readyReadStandardOutput, this, &DashboardController::readLogin);
    connect(&m_login, &QProcess::stateChanged, this, &DashboardController::changed);
    connect(&m_login, &QProcess::finished, this, [this](int code) {
        readLogin();
        m_browser.clear();
        m_loginDeadline.stop();
        m_candidate.reset();
        if (code != 0 && !m_loginCanceled) {
            setMessage(m_keyEnrollment
                ? tr("Could not enroll with that key. Check the key and any pending device approval.")
                : tr("Sign-in ended before approval. Try again to open the browser."), true, Tailscale);
        }
        else emit changed();
    });
    connect(&m_login, &QProcess::errorOccurred, this, [this](QProcess::ProcessError error) {
        if (error == QProcess::FailedToStart) {
            m_loginDeadline.stop();
            m_candidate.reset();
            setMessage(tr("Could not launch Tailscale sign-in. Check the ZDesk installation."), true, Tailscale);
        }
    });
    connect(&m_loginDeadline, &QTimer::timeout, this, [this] {
        cancelSignIn();
        setMessage(tr("Tailscale sign-in timed out."), true, Tailscale);
    });
}

QString DashboardController::configFile() const { return accountConfig(m_account); }

QString DashboardController::accountConfig(const QString &account) const {
    if (account == "legacy") return m_config + "/host-tailscale.json";
    if (!isAccountId(account)) return {};
    const auto folder = m_config + "/tailscale-accounts/" + account;
    if (QFileInfo(folder).isSymLink()) return {};
    return folder + "/host-tailscale.json";
}

QString DashboardController::legacyRunningAccount() const {
    QFile settings(m_config + "/dashboard-host.env");
    if (settings.open(QIODevice::ReadOnly)) {
        constexpr auto prefix = "ZDESK_DASHBOARD_ACCOUNT=";
        for (const auto &line : settings.read(4096).split('\n')) {
            if (!line.startsWith(prefix)) continue;
            auto id = QString::fromUtf8(line.mid(qstrlen(prefix)).trimmed());
            if (id == "legacy" || isAccountId(id)) return id;
        }
    }
    return "legacy";
}

QVariantList DashboardController::accounts() const {
    QVariantList result;
    if (QFileInfo::exists(accountConfig("legacy")))
        result.append(QVariantMap{{"id", "legacy"}, {"name", tr("Original account")}});
    QSettings settings;
    const auto entries = QDir(m_config + "/tailscale-accounts")
        .entryList({"account-*"}, QDir::Dirs | QDir::NoSymLinks | QDir::NoDotAndDotDot, QDir::Name);
    for (const auto &entry : entries) {
        if (isAccountId(entry) && QFileInfo::exists(accountConfig(entry))) {
            result.append(QVariantMap{
                {"id", entry},
                {"name", settings.value("accountNames/" + entry, tr("Account %1").arg(entry.last(6))).toString()},
            });
        }
    }
    return result;
}

QString DashboardController::binary(const QString &name) const {
    return QCoreApplication::applicationDirPath() + '/' + name;
}

QString DashboardController::autostartFile() const {
    return QStandardPaths::writableLocation(QStandardPaths::GenericConfigLocation)
        + "/autostart/com.zerobits.zdesk.host.desktop";
}

bool DashboardController::startAtLogin() const {
    return QFileInfo::exists(autostartFile());
}

void DashboardController::approveMonitor() {
    if (m_state != "online" || m_monitor != "approval_required" || m_inUse || monitorApprovalBusy()) return;
    m_monitorApproval.start(binary("zdesk-host"), {"authorize-monitor", "--token-file", m_config + "/monitor-permission"});
}

void DashboardController::setStartAtLogin(bool enabled) {
    if (enabled == startAtLogin()) return;
    const auto path = autostartFile();
    bool saved = false;
    if (enabled) {
        if (m_state == "offline" && !saveServiceSettings(m_account)) return;
        auto executable = binary("zdesk-dashboard-host");
        executable.replace("\\", "\\\\").replace("\"", "\\\"")
            .replace("`", "\\`").replace("$", "\\$").replace("%", "%%");
        const auto entry = QString("[Desktop Entry]\nType=Application\nName=ZDesk host\nExec=\"%1\" --login\nNoDisplay=true\n")
            .arg(executable).toUtf8();
        QSaveFile file(path);
        saved = QDir().mkpath(QFileInfo(path).absolutePath()) && file.open(QIODevice::WriteOnly)
            && file.write(entry) == entry.size() && file.commit();
    } else {
        saved = QFile::remove(path);
    }
    if (!saved) {
        setMessage(tr("Could not update Start at login."), true);
        return;
    }
    if (m_visible && enabled) m_poll.start();
    else if (m_state == "offline") m_poll.stop();
    emit changed();
}

QString DashboardController::auth() const {
    if (m_state == "online" && m_liveTransport == "tailnet") return tr("Connected to tailnet");
    if (loginBusy() && !m_candidate) return browserReady() ? tr("Waiting for browser approval") : tr("Checking Tailscale");
    if (m_verified) return tr("Sign-in verified");
    return QFileInfo::exists(configFile()) ? tr("Configuration saved") : tr("Sign-in required");
}

void DashboardController::setTransport(const QString &transport) {
    if (m_state != "offline" || (transport != "lan" && transport != "tailnet")) return;
    m_transport = transport;
    QSettings().setValue("transport", transport);
    emit changed();
}

void DashboardController::setScope(const QString &scope) {
    if (m_state != "offline" || (scope != "share" && scope != "system")) return;
    m_scope = scope;
    QSettings().setValue("scope", scope);
    emit changed();
}

void DashboardController::setVisible(bool visible) {
    m_visible = visible;
    if (!visible) {
        m_poll.stop();
        return;
    }
    if (m_state == "online" || m_state == "starting" || startAtLogin()) m_poll.start();
    refresh();
}

void DashboardController::refresh() {
    if (m_state == "starting" && m_service.state() != QProcess::NotRunning) return;
    request({{"op", "status"}});
}

void DashboardController::start() {
    if (m_state != "offline" || loginBusy() || removeBusy() || m_service.state() != QProcess::NotRunning) return;
    if (m_transport == "tailnet" && !QFileInfo::exists(configFile())) {
        setMessage(tr("Sign in to Tailscale before starting an Internet host."), true);
        return;
    }
    if (!saveServiceSettings(m_account)) return;
    startService("start");
}

bool DashboardController::saveServiceSettings(const QString &account) {
    if (!QDir().mkpath(m_config)) {
        setMessage(tr("Could not open the ZDesk settings directory."), true);
        return false;
    }
    QSaveFile settings(m_config + "/dashboard-host.env");
    const auto content = QString("ZDESK_DASHBOARD_TRANSPORT=%1\nZDESK_DASHBOARD_SCOPE=%2\nZDESK_DASHBOARD_ACCOUNT=%3\n")
        .arg(m_transport, m_scope, account).toUtf8();
    if (!settings.open(QIODevice::WriteOnly)
        || !settings.setPermissions(QFileDevice::ReadOwner | QFileDevice::WriteOwner)
        || settings.write(content) != content.size() || !settings.commit()) {
        setMessage(tr("Could not save host settings."), true);
        return false;
    }
    return true;
}

void DashboardController::startService(const QString &action) {
    m_poll.stop();
    clearSocket();
    m_qr.clear();
    m_remaining = 0;
    m_state = "starting";
    m_starting.start();
    setMessage(tr("Starting the background host."));
    m_service.start("systemctl", {"--user", action, unit});
}

void DashboardController::stop() {
    if ((m_state != "online" && m_state != "starting") || m_service.state() != QProcess::NotRunning) return;
    m_state = "stopping";
    m_poll.stop();
    clearSocket();
    m_qr.clear();
    m_remaining = 0;
    setMessage(tr("Stopping the host and ending its active session."));
    m_service.start("systemctl", {"--user", "stop", unit});
}

void DashboardController::serviceFinished(int code) {
    if (m_state == "stopping" && code == 0) {
        unavailable();
        if (removeBusy()) beginRemoval();
        else setMessage({});
    } else if (code != 0) {
        m_starting.invalidate();
        unavailable();
        if (removeBusy()) {
            m_removingAccount.clear();
            setMessage(tr("Could not stop the host. The account is still saved."), true, Tailscale);
        } else {
            setMessage(tr("Could not control the ZDesk user service. Check the service log for details."), true);
        }
        refresh();
    } else if (m_state == "starting") {
        if (m_visible) m_poll.start();
        refresh();
    }
}

void DashboardController::pair(bool control, bool metrics, bool files, bool terminal) {
    if (m_state != "online") return;
    request({{"op", "pair"}, {"control", control}, {"metrics", metrics}, {"files", files}, {"terminal", terminal}});
}

void DashboardController::cancelPairing() {
    if (m_state != "online") return;
    request({{"op", "cancel"}});
}

void DashboardController::revoke(const QString &id) {
    if (m_state != "online" || id.isEmpty()) return;
    request({{"op", "revoke"}, {"id", id}});
}

void DashboardController::handoff(const QString &id) {
    if (m_state != "online" || !m_inUse || id.isEmpty() || id != m_handoffDevice) return;
    request({{"op", "handoff"}, {"id", id}});
}

void DashboardController::request(const QJsonObject &command) {
    const auto op = command.value("op").toString();
    if (!m_pending.isEmpty()) {
        if (m_pending != "status" || op == "status") return;
        clearSocket();
    }
    m_pending = op;
    m_request = QJsonDocument(command).toJson(QJsonDocument::Compact) + '\n';
    m_deadline.start(socketTimeoutMs);
    m_socket.connectToServer(m_socketPath);
}

void DashboardController::clearSocket() {
    m_pending.clear();
    m_request.clear();
    m_deadline.stop();
    m_socket.abort();
}

void DashboardController::readResponse() {
    if (!m_socket.canReadLine()) {
        if (m_socket.bytesAvailable() > responseLimit) unavailable();
        return;
    }
    const auto reply = QJsonDocument::fromJson(m_socket.readLine(responseLimit + 1)).object();
    const auto op = m_pending;
    clearSocket();
    if (reply.isEmpty()) {
        unavailable();
        return;
    }
    if (!reply.value("ok").toBool()) {
        setMessage(reply.value("error").toString(tr("The host rejected the request.")), true,
            op == "revoke" ? Devices : Computer);
        return;
    }

    const auto previous = m_state;
    const bool invitationFinished = !m_qr.isEmpty() && reply.value("invitation_seconds").toInt() == 0;
    const bool deviceAdded = m_paired < reply.value("paired").toInt();
    m_state = "online";
    m_liveTransport = reply.value("transport").toString();
    m_liveAccount = reply.value("tailnet_account").toString();
    if (m_liveTransport == "tailnet" && m_liveAccount.isEmpty()) m_liveAccount = legacyRunningAccount();
    m_address = reply.value("address").toString();
    m_fileRoot = reply.value("file_root").toString();
    m_input = reply.value("input").toString();
    m_monitor = reply.value("monitor").toString();
    m_paired = reply.value("paired").toInt();
    m_devices = reply.value("devices").toArray().toVariantList();
    m_inUse = reply.value("in_use").toBool();
    m_activeDevice = reply.value("active_device").toString();
    m_handoffDevice = reply.value("handoff_device").toString();
    m_remaining = reply.value("invitation_seconds").toInt();
    if (op == "pair") m_qr = "data:image/png;base64," + reply.value("qr").toString();
    if (m_remaining == 0) m_qr.clear();
    if (m_visible && !m_poll.isActive()) m_poll.start();
    if (previous != m_state) setMessage({});
    else if (deviceAdded) setMessage(tr("New device paired."));
    else if (invitationFinished && op != "cancel") setMessage(tr("The pairing invitation was used or expired."));
    else if (op == "cancel") setMessage(tr("Pairing invitation canceled."));
    else if (op == "pair") setMessage({});
    else if (op == "revoke") setMessage(tr("Pairing removed."), false, Devices);
    else if (op == "handoff") setMessage(tr("The waiting device can take over."));
    else emit changed();
}

void DashboardController::unavailable() {
    const auto op = m_pending;
    clearSocket();
    if (m_state == "starting" && m_starting.isValid()
        && m_starting.elapsed() < serviceStartTimeoutMs && !op.isEmpty()) return;
    const bool startupFailed = m_state == "starting";
    const bool hostLost = m_state == "online";
    m_state = "offline";
    m_liveAccount.clear();
    m_address.clear();
    m_fileRoot.clear();
    m_input.clear();
    m_monitor.clear();
    m_inUse = false;
    m_activeDevice.clear();
    m_handoffDevice.clear();
    m_paired = 0;
    m_devices.clear();
    m_qr.clear();
    m_remaining = 0;
    if (!m_visible || !startAtLogin()) m_poll.stop();
    if (startupFailed) setMessage(tr("The host did not become ready. Check Tailscale sign-in and the user service log."), true);
    else if (hostLost) setMessage(tr("The background host is no longer reachable."), true);
    else emit changed();
}

void DashboardController::signIn() {
    if (loginBusy() || removeBusy() || m_state != "offline") return;
    if (!QFileInfo::exists(configFile())) return;
    m_verified = false;
    startLogin(configFile(), "zdesk-host");
}

void DashboardController::addAccount(const QString &name, const QString &key, bool keyMode) {
    if (loginBusy() || removeBusy() || (m_state != "offline" && m_state != "online")) return;
    const auto enteredName = name.trimmed();
    const auto label = enteredName.isEmpty() ? tr("Account %1").arg(accounts().size() + 1) : enteredName;
    const auto authKey = key.trimmed();
    if (label.size() > 48) {
        setMessage(tr("Use an account name of up to 48 characters."), true, Tailscale);
        return;
    }
    if (keyMode && (!authKey.startsWith("tskey-auth-") || authKey.size() <= 11 || authKey.size() > 4096)) {
        setMessage(tr("Enter a Tailscale auth key beginning with tskey-auth-."), true, Tailscale);
        return;
    }
    const auto parent = m_config + "/tailscale-accounts";
    if (!QDir().mkpath(parent)) {
        setMessage(tr("Could not open the Tailscale account directory."), true, Tailscale);
        return;
    }
    auto candidate = std::make_unique<QTemporaryDir>(parent + "/account-XXXXXX");
    const auto id = QFileInfo(candidate->path()).fileName();
    if (!candidate->isValid() || !isAccountId(id)) {
        setMessage(tr("Could not create the new account directory."), true, Tailscale);
        return;
    }
    const auto config = candidate->filePath("host-tailscale.json");
    m_candidate = std::move(candidate);
    m_candidateName = label;
    startLogin(config, "zdesk-" + id.last(6).toLower(), keyMode ? authKey.toUtf8() : QByteArray{});
}

void DashboardController::useAccount(const QString &account) {
    if (loginBusy() || removeBusy() || (m_state != "offline" && m_state != "online")
        || m_service.state() != QProcess::NotRunning || m_account == account
        || !QFileInfo::exists(accountConfig(account))) return;
    const bool restart = m_state == "online" && m_liveTransport == "tailnet";
    if (restart) {
        m_transport = "tailnet";
        m_scope = m_fileRoot == "/" ? "system" : "share";
    }
    if (restart && !saveServiceSettings(account)) return;
    selectAccount(account);
    if (restart) startService("restart");
    setMessage(restart ? tr("Restarting the host with the selected account.") : tr("Account selected."), false, Tailscale);
}

void DashboardController::removeAccount(const QString &account) {
    if (loginBusy() || removeBusy() || (m_state != "offline" && m_state != "online")
        || m_service.state() != QProcess::NotRunning || !QFileInfo::exists(accountConfig(account))) return;
    m_removingAccount = account;
    if (runningAccount() == account) {
        stop();
        setMessage(tr("Stopping the host before removing its account."), false, Tailscale);
    } else {
        beginRemoval();
    }
}

void DashboardController::beginRemoval() {
    setMessage(tr("Removing account…"), false, Tailscale);
    m_removal.start(binary("zdesk-host"), {"tailscale-forget", "--account", m_removingAccount});
}

void DashboardController::finishRemoval(bool success) {
    if (m_removingAccount.isEmpty()) return;
    const auto account = std::exchange(m_removingAccount, {});
    const auto error = m_removal.readAllStandardError();
    if (!success) {
        setMessage(error.contains("The Tailscale account is in use")
            ? tr("This account is in use by another ZDesk host. Stop that host and try again.")
            : tr("Could not remove the local Tailscale account."), true, Tailscale);
        return;
    }
    QSettings settings;
    settings.remove("accountNames/" + account);
    if (m_account == account) {
        m_account.clear();
        m_verified = false;
        settings.setValue("account", m_account);
    }
    setMessage(tr("Account removed."), false, Tailscale);
}

void DashboardController::selectAccount(const QString &account) {
    m_account = account;
    m_verified = false;
    QSettings().setValue("account", account);
    if (m_state == "offline") {
        m_transport = "tailnet";
        QSettings().setValue("transport", m_transport);
    }
}

void DashboardController::startLogin(const QString &config, const QString &hostname, QByteArray key) {
    if (!QDir().mkpath(m_config)) {
        m_candidate.reset();
        setMessage(tr("Could not open the ZDesk settings directory."), true, Tailscale);
        return;
    }
    auto environment = QProcessEnvironment::systemEnvironment();
    environment.insert("ZDESK_TSNET_LIBRARY", binary("libzdesk_tsnet.so"));
    m_login.setProcessEnvironment(environment);
    m_loginOutput.clear();
    m_browser.clear();
    m_loginCanceled = false;
    m_keyEnrollment = !key.isEmpty();
    setMessage(m_keyEnrollment ? tr("Enrolling with the auth key.") : tr("Opening Tailscale sign-in."), false, Tailscale);
    m_loginDeadline.start(180000);
    QStringList args{"tailscale-login", "--config", config, "--hostname", hostname, "--json"};
    if (m_keyEnrollment) args.append("--auth-key-stdin");
    m_login.start(binary("zdesk-host"), args);
    if (m_keyEnrollment) {
        m_login.write(key);
        key.fill('\0');
        m_login.closeWriteChannel();
    }
}

void DashboardController::readLogin() {
    m_loginOutput += m_login.readAllStandardOutput();
    if (m_loginOutput.size() > 4096) {
        cancelSignIn();
        setMessage(tr("Could not read the Tailscale sign-in response."), true, Tailscale);
        return;
    }
    for (auto end = m_loginOutput.indexOf('\n'); end >= 0; end = m_loginOutput.indexOf('\n')) {
        const auto event = QJsonDocument::fromJson(m_loginOutput.first(end)).object();
        m_loginOutput.remove(0, end + 1);
        const auto state = event.value("state").toString();
        if (state == "ready") {
            if (m_candidate) {
                const auto id = QFileInfo(m_candidate->path()).fileName();
                m_candidate->setAutoRemove(false);
                m_candidate.reset();
                QSettings().setValue("accountNames/" + id, m_candidateName);
                if (!QFileInfo::exists(configFile())) selectAccount(id);
                if (m_account == id) m_verified = true;
                setMessage(tr("%1 added.").arg(m_candidateName), false, Tailscale);
            } else {
                m_verified = true;
                setMessage(tr("Sign-in verified."), false, Tailscale);
            }
        } else if (state == "browser") {
            const QUrl url(event.value("url").toString(), QUrl::StrictMode);
            if (url.isValid() && url.scheme() == "https" && url.host() == "login.tailscale.com" && url.userInfo().isEmpty()) {
                m_browser = url;
                setMessage(tr("Finish signing in in your browser."), false, Tailscale);
                openBrowser();
            } else {
                cancelSignIn();
                setMessage(tr("The enrollment profile requires its configured control server."), true, Tailscale);
            }
        }
    }
}

void DashboardController::openBrowser() {
    if (browserReady() && !QDesktopServices::openUrl(m_browser))
        setMessage(tr("Could not open the system browser."), true, Tailscale);
}

void DashboardController::cancelSignIn() {
    if (!loginBusy()) return;
    m_loginCanceled = true;
    m_browser.clear();
    m_loginDeadline.stop();
    m_login.terminate();
    setMessage(tr("Sign-in canceled."), false, Tailscale);
}

void DashboardController::openClient() {
    auto environment = QProcessEnvironment::systemEnvironment();
    environment.insert("ZDESK_TSNET_LIBRARY", binary("libzdesk_tsnet.so"));
    auto libraryPath = QCoreApplication::applicationDirPath();
    if (environment.contains("LD_LIBRARY_PATH")) libraryPath += ':' + environment.value("LD_LIBRARY_PATH");
    environment.insert("LD_LIBRARY_PATH", libraryPath);
    QProcess client;
    client.setProcessEnvironment(environment);
    client.setProgram(binary("zdesk-desktop"));
    if (!client.startDetached()) setMessage(tr("Could not open the ZDesk desktop client."), true, Devices);
}

void DashboardController::setMessage(const QString &message, bool failed, Page page) {
    m_message = message;
    m_failed = failed;
    m_messagePage = page;
    emit changed();
}
