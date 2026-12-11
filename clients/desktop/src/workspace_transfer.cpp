#include "workspace_transfer.hpp"

#include <QCoreApplication>
#include <QDir>
#include <QFileInfo>
#include <QRegularExpression>

#include <utility>

namespace {
constexpr qint64 chunkBytes = 8 * 1024;
constexpr qint64 maxFileBytes = 64 * 1024 * 1024;

QString tr(const char *text) {
    return QCoreApplication::translate("WorkspaceTransfer", text);
}

QJsonObject operation(const QString &name, QJsonObject fields = {}) {
    fields.insert(QStringLiteral("op"), name);
    return fields;
}
}

WorkspaceTransfer::WorkspaceTransfer(Direction direction, const QString &local, QString remote)
    : direction_(direction), state_(direction == Direction::Upload ? State::Hash : State::Start),
      local_(local), remote_(std::move(remote)), source_(local),
      staged_(QFileInfo(local).absoluteDir().absoluteFilePath(QStringLiteral(".zdesk-download-XXXXXX"))) {
    if (direction == Direction::Upload) {
        if (!QFileInfo(local).isFile() || !source_.open(QIODevice::ReadOnly)) {
            message_ = tr("Could not open the selected file.");
            state_ = State::Done;
        } else if ((size_ = source_.size()) < 0 || size_ > maxFileBytes) {
            message_ = tr("File exceeds the 64 MiB transfer limit.");
            state_ = State::Done;
        }
    } else if (QFileInfo::exists(local) || QFileInfo(local).isSymLink()) {
        message_ = tr("Choose a new filename. Workspace downloads keep existing files.");
        state_ = State::Done;
    }
}

QJsonObject WorkspaceTransfer::next() {
    if (state_ == State::Hash) {
        const auto count = qMin(size_ - source_.pos(), qint64(4 * 1024 * 1024));
        const auto block = source_.read(count);
        if (block.size() != count) {
            fail(tr("The selected file changed while it was being read."));
        } else {
            digest_.addData(block);
            if (source_.pos() != size_) return {};
            hash_ = digest_.result().toHex();
            if (!source_.seek(0)) fail(tr("Could not rewind the selected file."));
            else state_ = State::Start;
        }
    }
    switch (state_) {
    case State::Start:
        if (direction_ == Direction::Download)
            return operation(QStringLiteral("download_start"), {{QStringLiteral("path"), remote_}});
        return operation(QStringLiteral("upload_start"), {{QStringLiteral("path"), remote_},
            {QStringLiteral("size"), size_}, {QStringLiteral("sha256"), QString::fromLatin1(hash_)}});
    case State::Data:
        if (direction_ == Direction::Download)
            return operation(QStringLiteral("download_chunk"), {{QStringLiteral("offset"), offset_}});
        if (offset_ == size_) {
            state_ = State::Finish;
            return operation(QStringLiteral("upload_finish"));
        }
        if (chunk_.isEmpty()) {
            const auto count = qMin(size_ - offset_, chunkBytes);
            chunk_ = source_.read(count);
            if (chunk_.size() != count) {
                fail(tr("The selected file changed while it was being read."));
                return {};
            }
        }
        return operation(QStringLiteral("upload_chunk"), {{QStringLiteral("offset"), offset_},
            {QStringLiteral("data"), QString::fromLatin1(chunk_.toBase64())}});
    case State::Finish:
        return operation(QStringLiteral("upload_finish"));
    case State::Cancel:
        return operation(QStringLiteral("cancel_transfer"));
    case State::Hash:
    case State::Done:
        return {};
    }
    return {};
}

void WorkspaceTransfer::reply(const QString &op, const QJsonObject &response) {
    if (op == QStringLiteral("cancel_transfer")) {
        state_ = State::Done;
        return;
    }
    if (state_ == State::Cancel) return;
    if (!response.value(QStringLiteral("ok")).toBool()) {
        fail(response.value(QStringLiteral("error")).toString(tr("File transfer failed.")));
        return;
    }
    if (op == QStringLiteral("download_start")) acceptDownload(response);
    else if (op == QStringLiteral("download_chunk")) writeDownload(response);
    else if (op == QStringLiteral("upload_start")) state_ = State::Data;
    else if (op == QStringLiteral("upload_chunk")) {
        const auto next = response.value(QStringLiteral("offset")).toInteger(-1);
        if (next != offset_ + chunk_.size()) {
            fail(tr("The host acknowledged a different file offset."));
            return;
        }
        offset_ = next;
        chunk_.clear();
    } else if (op == QStringLiteral("upload_finish")) {
        const auto verifiedSize = response.value(QStringLiteral("size")).toInteger(-1);
        const auto verifiedHash = response.value(QStringLiteral("sha256")).toString().toLatin1();
        uploaded_ = verifiedSize == size_ && verifiedHash == hash_;
        state_ = State::Done;
        message_ = uploaded_ ? tr("Upload verified and saved.") : tr("The host did not confirm the upload digest.");
    }
}

void WorkspaceTransfer::acceptDownload(const QJsonObject &response) {
    static const QRegularExpression sha256(QStringLiteral("\\A[0-9a-fA-F]{64}\\z"));
    size_ = response.value(QStringLiteral("size")).toInteger(-1);
    const auto declared = response.value(QStringLiteral("sha256")).toString();
    if (size_ < 0 || size_ > maxFileBytes || !sha256.match(declared).hasMatch()) {
        fail(tr("The host returned an invalid download size or digest."));
    } else if (!staged_.open()) {
        fail(tr("Could not create a temporary file in the selected folder."));
    } else {
        hash_ = declared.toLower().toLatin1();
        state_ = State::Data;
    }
}

void WorkspaceTransfer::writeDownload(const QJsonObject &response) {
    const auto encoded = response.value(QStringLiteral("data"));
    const auto actual = QByteArray::fromBase64Encoding(encoded.toString().toLatin1(),
                                                       QByteArray::AbortOnBase64DecodingErrors);
    const auto next = response.value(QStringLiteral("offset")).toInteger(-1);
    const auto done = response.value(QStringLiteral("done"));
    if (!encoded.isString() || !actual || actual.decoded.size() > chunkBytes || !done.isBool() ||
        next != offset_ + actual.decoded.size() || next > size_ ||
        (actual.decoded.isEmpty() && !done.toBool()) || done.toBool() != (next == size_)) {
        fail(tr("The host returned an invalid download chunk."));
        return;
    }
    if (staged_.write(actual.decoded) != actual.decoded.size()) {
        fail(tr("Could not write the temporary download."));
        return;
    }
    digest_.addData(actual.decoded);
    offset_ = next;
    if (!done.toBool()) return;
    if (digest_.result().toHex() != hash_) fail(tr("Download SHA-256 verification failed."));
    else if (!staged_.flush() || !staged_.rename(local_)) fail(tr("Could not save the download without overwriting."));
    else {
        staged_.setAutoRemove(false);
        state_ = State::Done;
        message_ = tr("Download verified and saved.");
    }
}

void WorkspaceTransfer::cancel() {
    if (cancellable()) fail(tr("Transfer cancelled."));
}

void WorkspaceTransfer::fail(QString message) {
    message_ = std::move(message);
    state_ = State::Cancel;
}

int WorkspaceTransfer::percent() const {
    return size_ > 0 ? int(offset_ * 100 / size_) : 0;
}

QString WorkspaceTransfer::status() const {
    if (!message_.isEmpty()) return message_;
    if (state_ == State::Hash) return tr("Preparing upload…");
    if (state_ == State::Finish) return tr("Verifying upload…");
    return direction_ == Direction::Upload ? tr("Uploading…") : tr("Downloading…");
}
