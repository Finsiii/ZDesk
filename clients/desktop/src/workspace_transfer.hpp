#pragma once

#include <QCryptographicHash>
#include <QFile>
#include <QJsonObject>
#include <QTemporaryFile>

class WorkspaceTransfer {
public:
    enum class Direction { Upload, Download };

    WorkspaceTransfer(Direction direction, const QString &local, QString remote);
    QJsonObject next();
    void reply(const QString &operation, const QJsonObject &response);
    void cancel();

    bool finished() const { return state_ == State::Done; }
    bool cancellable() const { return state_ != State::Cancel && state_ != State::Finish && !finished(); }
    bool uploaded() const { return uploaded_; }
    int percent() const;
    QString status() const;

private:
    enum class State { Hash, Start, Data, Finish, Cancel, Done };
    void fail(QString message);
    void acceptDownload(const QJsonObject &response);
    void writeDownload(const QJsonObject &response);

    Direction direction_;
    State state_;
    QString local_;
    QString remote_;
    QFile source_;
    QTemporaryFile staged_;
    QCryptographicHash digest_{QCryptographicHash::Sha256};
    QByteArray hash_;
    QByteArray chunk_;
    QString message_;
    qint64 size_ = 0;
    qint64 offset_ = 0;
    bool uploaded_ = false;
};
