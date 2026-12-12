#include "session_window.hpp"
#include "connection_report.hpp"
#include "core.h"
#include "video_surface.hpp"
#include "workspace.hpp"

#include <QApplication>
#include <QClipboard>
#include <QDialog>
#include <QDialogButtonBox>
#include <QDir>
#include <QHBoxLayout>
#include <QJsonDocument>
#include <QJsonObject>
#include <QLabel>
#include <QMenu>
#include <QPlainTextEdit>
#include <QPushButton>
#include <QQmlContext>
#include <QQuickWidget>
#include <QShortcut>
#include <QSlider>
#include <QStackedWidget>
#include <QVBoxLayout>
#include <QWidgetAction>
#include <QDebug>

#include <array>
#include <utility>

SessionWindow::SessionWindow(QString identity)
    : identity_(std::move(identity)), pages_(new QStackedWidget(this)),
      viewer_(new QWidget(pages_)), video_(new VideoSurface(viewer_)), status_(new QLabel(viewer_)),
      workspace_(new Workspace(pages_)) {
    setWindowTitle(tr("ZDesk"));
    resize(940, 640);
    setCentralWidget(pages_);
    auto *connectPage = new QQuickWidget(pages_);
    connectPage->setResizeMode(QQuickWidget::SizeRootObjectToView);
    connectPage->rootContext()->setContextProperty(QStringLiteral("zdesk"), this);
    connectPage->setSource(QUrl(QStringLiteral("qrc:/qml/Connect.qml")));
    pages_->addWidget(connectPage);

    auto *content = new QVBoxLayout(viewer_);
    content->setContentsMargins(0, 0, 0, 0);
    content->setSpacing(0);
    auto *toolbar = new QWidget(viewer_);
    auto *controls = new QHBoxLayout(toolbar);
    controls->setContentsMargins(12, 6, 12, 6);
    audioControls_ = new QPushButton(tr("Audio"), toolbar);
    auto *audioMenu = new QMenu(audioControls_);
    auto *mute = audioMenu->addAction(tr("Mute audio"));
    mute->setCheckable(true);
    auto *levelAction = new QWidgetAction(audioMenu);
    auto *levelControls = new QWidget(audioMenu);
    auto *levelLayout = new QHBoxLayout(levelControls);
    auto *levelLabel = new QLabel(tr("Volume"), levelControls);
    auto *level = new QSlider(Qt::Horizontal, levelControls);
    level->setRange(0, 100);
    level->setValue(100);
    level->setMinimumWidth(130);
    level->setAccessibleName(tr("Audio volume"));
    levelLayout->addWidget(levelLabel);
    levelLayout->addWidget(level);
    levelAction->setDefaultWidget(levelControls);
    audioMenu->addAction(levelAction);
    audioControls_->setMenu(audioMenu);
    audioControls_->hide();
    connect(mute, &QAction::toggled, this, [this](bool value) { audio_.setMuted(value); });
    connect(level, &QSlider::valueChanged, this, [this](int value) { audio_.setVolume(value / 100.0); });
    auto *fullscreen = new QPushButton(tr("Full screen"), toolbar);
    auto *doctor = new QPushButton(tr("Connection Doctor"), toolbar);
    doctor->setObjectName(QStringLiteral("diagnosticsButton"));
    auto *close = new QPushButton(tr("Disconnect"), toolbar);
    controls->addWidget(status_, 1);
    controls->addWidget(audioControls_);
    controls->addWidget(doctor);
    controls->addWidget(fullscreen);
    controls->addWidget(close);
    content->addWidget(toolbar);
    content->addWidget(video_, 1);
    pages_->addWidget(viewer_);
    pages_->addWidget(workspace_);
    connect(workspace_, &Workspace::disconnected, this, &SessionWindow::disconnect);
    connect(close, &QPushButton::clicked, this, &SessionWindow::disconnect);
    connect(doctor, &QPushButton::clicked, this, &SessionWindow::showConnectionDoctor);
    auto *diagnosticsShortcut = new QShortcut(QKeySequence(QStringLiteral("Ctrl+Shift+D")), toolbar);
    diagnosticsShortcut->setContext(Qt::WidgetWithChildrenShortcut);
    connect(diagnosticsShortcut, &QShortcut::activated, this, &SessionWindow::showConnectionDoctor);
    connect(fullscreen, &QPushButton::clicked, this, [this, fullscreen] {
        if (isFullScreen()) {
            showNormal();
            fullscreen->setText(tr("Full screen"));
        } else {
            showFullScreen();
            fullscreen->setText(tr("Windowed"));
        }
        video_->setFocus();
    });
    connect(&update_, &QTimer::timeout, this, &SessionWindow::updateSession);
    update_.setInterval(200);
}

SessionWindow::~SessionWindow() { end({}); }

void SessionWindow::connectTo(const QString &address, const QString &pin) {
    open(address, pin, false);
}

void SessionWindow::connectWorkspace(const QString &address, const QString &pin) {
    open(address, pin, true);
}

void SessionWindow::open(const QString &address, const QString &pin, bool workspace) {
    if (handle_ != 0) return;
    lastReport_.clear();
    std::array<uint8_t, 4096> error{};
    const auto path = QDir::toNativeSeparators(identity_).toUtf8();
    const auto endpoint = address.trimmed().toUtf8();
    const auto certificate = pin.trimmed().toUtf8();
    const auto openSession = workspace ? &zdesk_open_workspace : &zdesk_open;
    handle_ = openSession(path.constData(), endpoint.constData(), certificate.constData(), error.data(), error.size());
    if (handle_ == 0) {
        setMessage(QString::fromUtf8(reinterpret_cast<const char *>(error.data())));
        return;
    }
    workspaceMode_ = workspace;
    setMessage(tr("Authenticating device"));
    update_.start();
}

void SessionWindow::copyCertificate() {
    std::array<uint8_t, 8193> data{};
    const auto path = QDir::toNativeSeparators(identity_).toUtf8();
    const int size = zdesk_identity(path.constData(), data.data(), data.size());
    const auto text = QString::fromUtf8(reinterpret_cast<const char *>(data.data()));
    if (size <= 0) {
        setMessage(text.isEmpty() ? tr("Could not load device certificate") : text);
        return;
    }
    QApplication::clipboard()->setText(text);
    setMessage(tr("Public certificate copied"));
}

void SessionWindow::disconnect() { end(tr("Disconnected")); }

void SessionWindow::showConnectionDoctor() {
    const auto report = handle_ != 0
        ? connectionReport(details_, videoStarted_ ? QStringView(video_->decoder()) : QStringView())
        : lastReport_;
    if (report.isEmpty()) return;
    auto *dialog = new QDialog(this);
    dialog->setAttribute(Qt::WA_DeleteOnClose);
    dialog->setObjectName(QStringLiteral("connectionDoctor"));
    dialog->setWindowTitle(tr("Connection Doctor"));
    dialog->resize(510, 410);
    auto *layout = new QVBoxLayout(dialog);
    auto *contents = new QPlainTextEdit(report, dialog);
    contents->setReadOnly(true);
    contents->setAccessibleName(tr("Session diagnostics"));
    layout->addWidget(contents);
    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Close, dialog);
    auto *copy = buttons->addButton(tr("Copy report"), QDialogButtonBox::ActionRole);
    connect(buttons, &QDialogButtonBox::rejected, dialog, &QDialog::reject);
    connect(copy, &QPushButton::clicked, dialog, [report, copy] {
        QApplication::clipboard()->setText(tr("ZDesk Connection Doctor") + QStringLiteral("\n\n") + report);
        copy->setText(tr("Copied"));
    });
    layout->addWidget(buttons);
    dialog->open();
}

void SessionWindow::updateSession() {
    std::array<uint8_t, 4096> bytes{};
    const int size = zdesk_details(handle_, bytes.data(), bytes.size());
    if (size <= 0) {
        fail(tr("Session closed"));
        return;
    }
    const auto info = QJsonDocument::fromJson(QByteArray(reinterpret_cast<char *>(bytes.data()), size)).object();
    details_ = info;
    const auto state = info.value(QStringLiteral("state")).toString();
    if (state == QStringLiteral("failed") || state == QStringLiteral("closed")) {
        const auto message = info.value(QStringLiteral("message")).toString(tr("Session closed"));
        const auto recovery = message.contains(QStringLiteral("certificate"), Qt::CaseInsensitive)
            ? tr("Verify the imported certificate and confirm that the device is authorized on the host.")
            : QString();
        fail(message, recovery);
        return;
    }
    if (state == QStringLiteral("reconnecting")) {
        if (workspaceMode_) {
            workspace_->detach();
            pages_->setCurrentIndex(0);
            setMessage(tr("Reconnecting workspace"));
            return;
        }
        if (videoStarted_) video_->stop();
        updateAudio(false);
        videoStarted_ = false;
        status_->setText(tr("Reconnecting"));
        return;
    }
    if (state != QStringLiteral("connected")) return;
    const auto generation = info.value(QStringLiteral("generation")).toInteger();
    if (workspaceMode_) {
        if (pages_->currentWidget() != workspace_ || generation != generation_) {
            workspace_->attach(handle_, info);
            pages_->setCurrentWidget(workspace_);
            generation_ = generation;
        }
        return;
    }
    if (generation != generation_) {
        if (videoStarted_) video_->stop();
        updateAudio(false);
        videoStarted_ = false;
        generation_ = generation;
    }
    if (!videoStarted_) {
        const auto format = info.value(QStringLiteral("format")).toObject();
        resolution_ = QSize(format.value(QStringLiteral("width")).toInt(), format.value(QStringLiteral("height")).toInt());
        control_ = info.value(QStringLiteral("control")).toBool();
        pages_->setCurrentWidget(viewer_);
        if (!startVideo(true) && !startVideo(false)) {
            fail(tr("No usable H.264 decoder or native video sink"),
                 tr("Install a GStreamer H.264 decoder and the native video sink for this platform."));
            return;
        }
    }
    const auto error = video_->takeError();
    if (!error.isEmpty() && (!allowHardware_ || !startVideo(false))) {
        fail(error, tr("Check the local H.264 decoder and video sink. If video still fails, try a lower host resolution."));
        return;
    }
    updateAudio(info.value(QStringLiteral("audio")).toBool());
    const auto audioError = audio_.takeError();
    if (!audioError.isEmpty()) {
        qWarning().noquote() << "ZDesk audio playback stopped:" << audioError;
        audio_.stop();
        audioUnavailable();
    }
    auto status = tr("%1 × %2   ·   %3   ·   %4 received")
        .arg(resolution_.width()).arg(resolution_.height()).arg(video_->decoder())
        .arg(info.value(QStringLiteral("frames")).toInteger());
    const auto rtt = info.value(QStringLiteral("rtt_us")).toInteger();
    if (rtt > 0) status.append(tr("   ·   %1 ms RTT").arg(rtt / 1000.0, 0, 'f', 1));
    const auto path = info.value(QStringLiteral("connection_type")).toString();
    if (path == QStringLiteral("lan")) status.append(tr("   ·   LAN"));
    if (path == QStringLiteral("direct")) status.append(tr("   ·   Direct"));
    if (path == QStringLiteral("relay")) status.append(tr("   ·   TURN relay"));
    if (!control_) status.append(tr("   ·   View only"));
    status_->setText(status);
}

bool SessionWindow::startVideo(bool hardware) {
    allowHardware_ = hardware;
    videoStarted_ = video_->start(handle_, resolution_, control_, hardware);
    if (videoStarted_) qInfo().noquote() << "ZDesk video pipeline:" << video_->decoder();
    return videoStarted_;
}

void SessionWindow::updateAudio(bool offered) {
    if (audioOffered_ == offered) return;
    audioOffered_ = offered;
    audioControls_->setVisible(offered);
    if (!offered) {
        audio_.stop();
        return;
    }
    audioControls_->setEnabled(true);
    audioControls_->setText(tr("Audio"));
    audioControls_->setToolTip({});
    if (!audio_.start(handle_)) audioUnavailable();
}

void SessionWindow::audioUnavailable() {
    audioControls_->setEnabled(false);
    audioControls_->setText(tr("Audio unavailable"));
    audioControls_->setToolTip(tr("Check the local GStreamer Opus decoder and audio output."));
}

void SessionWindow::setMessage(QString text) {
    message_ = std::move(text);
    Q_EMIT messageChanged();
}

void SessionWindow::fail(QString text, const QString &recovery) {
    lastReport_ = connectionReport(details_, videoStarted_ ? QStringView(video_->decoder()) : QStringView());
    if (!recovery.isEmpty()) lastReport_.append(QStringLiteral("\n\n") + recovery);
    end(recovery.isEmpty() ? std::move(text) : text + u'\n' + recovery);
}

void SessionWindow::end(QString text) {
    update_.stop();
    updateAudio(false);
    video_->stop();
    workspace_->detach();
    if (handle_ != 0) zdesk_close(std::exchange(handle_, 0));
    videoStarted_ = false;
    workspaceMode_ = false;
    generation_ = 0;
    details_ = {};
    if (isFullScreen()) showNormal();
    pages_->setCurrentIndex(0);
    setMessage(std::move(text));
}
