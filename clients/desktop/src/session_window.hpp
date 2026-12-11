#pragma once

#include "audio_playback.hpp"

#include <QJsonObject>
#include <QMainWindow>
#include <QSize>
#include <QString>
#include <QTimer>

#include <cstdint>

class QLabel;
class QPushButton;
class QStackedWidget;
class VideoSurface;
class Workspace;

class SessionWindow final : public QMainWindow {
    Q_OBJECT
    Q_PROPERTY(QString message READ message NOTIFY messageChanged)
    Q_PROPERTY(bool hasReport READ hasReport NOTIFY messageChanged)
public:
    explicit SessionWindow(QString identity);
    ~SessionWindow() override;
    QString message() const { return message_; }
    bool hasReport() const { return !lastReport_.isEmpty(); }

    Q_INVOKABLE void connectTo(const QString &address, const QString &pin);
    Q_INVOKABLE void connectWorkspace(const QString &address, const QString &pin);
    Q_INVOKABLE void copyCertificate();
    Q_INVOKABLE void disconnect();
    Q_INVOKABLE void showConnectionDoctor();

Q_SIGNALS:
    void messageChanged();

private:
    void open(const QString &address, const QString &pin, bool workspace);
    void updateSession();
    void setMessage(QString text);
    void end(QString text);
    void fail(QString text, const QString &recovery = {});
    bool startVideo(bool hardware);
    void updateAudio(bool offered);
    void audioUnavailable();

    QString identity_;
    QString message_;
    QString lastReport_;
    QJsonObject details_;
    int64_t handle_ = 0;
    int64_t generation_ = 0;
    QSize resolution_;
    bool control_ = false;
    bool videoStarted_ = false;
    bool allowHardware_ = true;
    bool workspaceMode_ = false;
    bool audioOffered_ = false;
    AudioPlayback audio_;
    QStackedWidget *pages_;
    QWidget *viewer_;
    VideoSurface *video_;
    QLabel *status_;
    QPushButton *audioControls_;
    Workspace *workspace_;
    QTimer update_;
};
