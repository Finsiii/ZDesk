#include "workspace.hpp"
#include "core.h"
#include "workspace_transfer.hpp"

#include <QApplication>
#include <QClipboard>
#include <QFileDialog>
#include <QFileInfo>
#include <QFontDatabase>
#include <QFormLayout>
#include <QHBoxLayout>
#include <QInputDialog>
#include <QJsonArray>
#include <QJsonDocument>
#include <QLabel>
#include <QLineEdit>
#include <QMessageBox>
#include <QPlainTextEdit>
#include <QProgressBar>
#include <QPushButton>
#include <QTabWidget>
#include <QTreeWidget>
#include <QVBoxLayout>

#include <utility>

namespace {
enum Page { Metrics, Files, Terminal, Clipboard };
constexpr qsizetype clipboardBytes = 2048;

QString child(const QString &parent, const QString &name) {
    return parent.isEmpty() ? name : parent + u'/' + name;
}

bool isTransferOperation(QStringView operation) {
    return operation == u"download_start" || operation == u"download_chunk" ||
           operation == u"upload_start" || operation == u"upload_chunk" ||
           operation == u"upload_finish" || operation == u"cancel_transfer";
}

QLabel *plainLabel(const QString &text = {}) {
    auto *label = new QLabel(text);
    label->setTextFormat(Qt::PlainText);
    label->setWordWrap(true);
    return label;
}
}

Workspace::Workspace(QWidget *parent)
    : QWidget(parent), tabs_(new QTabWidget(this)), route_(plainLabel()), message_(plainLabel()) {
    auto *layout = new QVBoxLayout(this);
    auto *header = new QHBoxLayout;
    auto *disconnect = new QPushButton(tr("Disconnect"), this);
    header->addWidget(route_, 1);
    header->addWidget(disconnect);
    layout->addLayout(header);
    tabs_->addTab(metricsPage(), tr("System metrics"));
    tabs_->addTab(filesPage(), tr("Files"));
    tabs_->addTab(terminalPage(), tr("Terminal"));
    tabs_->addTab(clipboardPage(), tr("Clipboard"));
    layout->addWidget(tabs_, 1);
    layout->addWidget(message_);
    message_->hide();
    connect(disconnect, &QPushButton::clicked, this, &Workspace::disconnected);
    connect(&timer_, &QTimer::timeout, this, &Workspace::update);
    timer_.setInterval(175);
}

Workspace::~Workspace() = default;

QWidget *Workspace::metricsPage() {
    auto *page = new QWidget(tabs_);
    auto *form = new QFormLayout(page);
    cpu_ = plainLabel(tr("Waiting for a sample"));
    memory_ = plainLabel();
    uptime_ = plainLabel();
    load_ = plainLabel();
    cpu_->setObjectName(QStringLiteral("workspaceCpu"));
    memory_->setObjectName(QStringLiteral("workspaceMemory"));
    form->addRow(tr("CPU usage"), cpu_);
    form->addRow(tr("Memory used"), memory_);
    form->addRow(tr("Uptime"), uptime_);
    form->addRow(tr("1-minute load average"), load_);
    return page;
}

QWidget *Workspace::filesPage() {
    auto *page = new QWidget(tabs_);
    auto *layout = new QVBoxLayout(page);
    auto *toolbar = new QHBoxLayout;
    up_ = new QPushButton(tr("Up"), page);
    location_ = plainLabel(tr("Workspace files"));
    auto *create = new QPushButton(tr("New folder"), page);
    auto *rename = new QPushButton(tr("Rename"), page);
    auto *remove = new QPushButton(tr("Delete"), page);
    auto *upload = new QPushButton(tr("Upload"), page);
    auto *download = new QPushButton(tr("Download"), page);
    toolbar->addWidget(up_);
    toolbar->addWidget(location_, 1);
    toolbar->addWidget(create);
    toolbar->addWidget(rename);
    toolbar->addWidget(remove);
    toolbar->addWidget(upload);
    toolbar->addWidget(download);
    layout->addLayout(toolbar);
    files_ = new QTreeWidget(page);
    files_->setRootIsDecorated(false);
    files_->setHeaderLabels({tr("Name"), tr("Type"), tr("Size")});
    layout->addWidget(files_, 1);
    fileNotice_ = plainLabel();
    layout->addWidget(fileNotice_);
    auto *transferControls = new QHBoxLayout;
    transferProgress_ = new QProgressBar(page);
    transferProgress_->setRange(0, 100);
    cancelTransfer_ = new QPushButton(tr("Cancel transfer"), page);
    transferControls->addWidget(transferProgress_, 1);
    transferControls->addWidget(cancelTransfer_);
    layout->addLayout(transferControls);
    transferProgress_->hide();
    cancelTransfer_->hide();
    connect(up_, &QPushButton::clicked, this, [this] {
        list(path_.section(u'/', 0, -2));
    });
    connect(files_, &QTreeWidget::itemActivated, this, [this](QTreeWidgetItem *item) {
        if (item->data(0, Qt::UserRole).toBool()) list(child(path_, item->text(0)));
    });
    connect(create, &QPushButton::clicked, this, [this] {
        if (transfer_) return;
        const auto name = typedName(tr("New folder"));
        if (!name.isEmpty()) request(QStringLiteral("mkdir"), {{QStringLiteral("path"), child(path_, name)}});
    });
    connect(rename, &QPushButton::clicked, this, [this] {
        if (transfer_) return;
        const auto target = selectedPath();
        if (target.isEmpty()) return;
        const auto name = typedName(tr("Rename"), target.section(u'/', -1));
        if (!name.isEmpty())
            request(QStringLiteral("rename"), {{QStringLiteral("path"), target},
                                               {QStringLiteral("to"), child(path_, name)}});
    });
    connect(remove, &QPushButton::clicked, this, [this] {
        if (transfer_) return;
        const auto target = selectedPath();
        if (target.isEmpty()) return;
        QMessageBox confirmation(QMessageBox::Question, tr("Delete workspace item"),
                tr("Permanently delete “%1” from the host?").arg(target),
                QMessageBox::Yes | QMessageBox::Cancel, this);
        confirmation.setTextFormat(Qt::PlainText);
        confirmation.setDefaultButton(QMessageBox::Cancel);
        if (confirmation.exec() == QMessageBox::Yes) {
            request(QStringLiteral("delete"), {{QStringLiteral("path"), target}});
        }
    });
    connect(upload, &QPushButton::clicked, this, [this] {
        if (handle_ == 0 || transfer_ || !pending_.isEmpty()) return;
        const auto handle = handle_;
        const auto path = path_;
        const auto source = QFileDialog::getOpenFileName(this, tr("Select a file to upload"));
        if (source.isEmpty() || handle_ != handle || path_ != path || transfer_) return;
        transfer_ = std::make_unique<WorkspaceTransfer>(WorkspaceTransfer::Direction::Upload, source,
                                                        child(path, QFileInfo(source).fileName()));
        showTransfer();
    });
    connect(download, &QPushButton::clicked, this, [this] {
        if (handle_ == 0 || transfer_ || !pending_.isEmpty()) return;
        const auto *item = files_->currentItem();
        if (!item || item->data(0, Qt::UserRole).toBool()) return;
        const auto handle = handle_;
        const auto path = path_;
        const auto name = item->text(0);
        const auto remote = child(path, name);
        const auto target = QFileDialog::getSaveFileName(this, tr("Save workspace download"), name, {}, nullptr,
                                                        QFileDialog::DontConfirmOverwrite);
        if (target.isEmpty() || handle_ != handle || path_ != path || transfer_) return;
        transfer_ = std::make_unique<WorkspaceTransfer>(WorkspaceTransfer::Direction::Download, target, remote);
        showTransfer();
    });
    connect(cancelTransfer_, &QPushButton::clicked, this, [this] {
        if (transfer_) transfer_->cancel();
    });
    up_->setEnabled(false);
    return page;
}

QWidget *Workspace::terminalPage() {
    auto *page = new QWidget(tabs_);
    auto *layout = new QVBoxLayout(page);
    terminalButton_ = new QPushButton(tr("Open terminal"), page);
    layout->addWidget(terminalButton_, 0, Qt::AlignLeft);
    terminal_ = new QPlainTextEdit(page);
    terminal_->setReadOnly(true);
    terminal_->setContextMenuPolicy(Qt::NoContextMenu);
    terminal_->setTextInteractionFlags(Qt::NoTextInteraction);
    terminal_->setFont(QFontDatabase::systemFont(QFontDatabase::FixedFont));
    terminal_->setLineWrapMode(QPlainTextEdit::NoWrap);
    terminal_->setAccessibleName(tr("Terminal output"));
    layout->addWidget(terminal_, 1);
    terminalControls_ = new QWidget(page);
    auto *controls = new QHBoxLayout(terminalControls_);
    controls->setContentsMargins(0, 0, 0, 0);
    terminalInput_ = new QLineEdit(terminalControls_);
    terminalInput_->setPlaceholderText(tr("Terminal input"));
    terminalInput_->setMaxLength(512);
    controls->addWidget(terminalInput_, 1);
    const std::array<std::pair<QString, QString>, 4> keys{{
        {tr("Ctrl+C"), QString(QChar(3))}, {tr("Esc"), QString(QChar(27))},
        {tr("Tab"), QString(u'\t')}, {tr("Send"), QString(u'\r')},
    }};
    for (const auto &[label, key] : keys) {
        auto *button = new QPushButton(label, terminalControls_);
        controls->addWidget(button);
        connect(button, &QPushButton::clicked, this, [this, key] { sendTerminal(key); });
    }
    layout->addWidget(terminalControls_);
    connect(terminalButton_, &QPushButton::clicked, this, [this] {
        if (terminalActive_) request(QStringLiteral("terminal_close"));
        else if (request(QStringLiteral("terminal_open"), terminalDimensions())) terminalSize_ = terminalSize();
    });
    connect(terminalInput_, &QLineEdit::returnPressed, this, [this] { sendTerminal(QString(u'\r')); });
    terminalState(false);
    return page;
}

QWidget *Workspace::clipboardPage() {
    auto *page = new QWidget(tabs_);
    auto *layout = new QVBoxLayout(page);
    auto *read = new QPushButton(tr("Copy from host"), page);
    auto *write = new QPushButton(tr("Send to host"), page);
    layout->addWidget(read, 0, Qt::AlignLeft);
    layout->addWidget(write, 0, Qt::AlignLeft);
    layout->addStretch();
    connect(read, &QPushButton::clicked, this, [this] {
        request(QStringLiteral("clipboard_read"));
    });
    connect(write, &QPushButton::clicked, this, [this] {
        const auto local = QApplication::clipboard()->text();
        if (local.isEmpty())
            message_->setText(tr("There is no plain text on the local clipboard."));
        else if (local.toUtf8().size() > clipboardBytes)
            message_->setText(tr("Clipboard text must be at most 2048 UTF-8 bytes."));
        else {
            request(QStringLiteral("clipboard_write"), {{QStringLiteral("text"), local}});
            return;
        }
        message_->show();
    });
    return page;
}

void Workspace::attach(int64_t handle, const QJsonObject &details) {
    detach();
    handle_ = handle;
    generation_ = static_cast<uint32_t>(details.value(QStringLiteral("generation")).toInteger());
    const auto access = details.value(QStringLiteral("access")).toObject();
    const auto route = details.value(QStringLiteral("connection_type")).toString();
    route_->setText(route == QStringLiteral("lan") ? tr("Workspace · LAN · No video") :
                   route == QStringLiteral("direct") ? tr("Workspace · Direct · No video") :
                   route == QStringLiteral("relay") ? tr("Workspace · Relay · No video") :
                   tr("Workspace · No video"));
    const std::array names{QStringLiteral("metrics"), QStringLiteral("files"),
                           QStringLiteral("terminal"), QStringLiteral("clipboard")};
    tabs_->setVisible(false);
    for (int i = 0; i < int(names.size()); ++i) {
        const bool allowed = access.value(names[i]).toBool();
        tabs_->setTabEnabled(i, allowed);
        if (allowed && tabs_->isHidden()) {
            tabs_->setCurrentIndex(i);
            tabs_->show();
        }
    }
    if (tabs_->isHidden()) {
        message_->setText(tr("The host granted no workspace permissions."));
        message_->show();
    }
    timer_.start(175);
}

void Workspace::detach() {
    if (handle_ == 0) return;
    timer_.stop();
    handle_ = 0;
    pending_.clear();
    terminalQueued_.clear();
    transfer_.reset();
    transferProgress_->hide();
    cancelTransfer_->hide();
    path_.clear();
    requestedPath_.clear();
    listed_ = false;
    lastMetrics_.invalidate();
    terminalState(false);
    files_->clear();
    location_->setText(tr("Workspace files"));
    fileNotice_->clear();
    up_->setEnabled(false);
    cpu_->setText(tr("Waiting for a sample"));
    memory_->clear();
    uptime_->clear();
    load_->clear();
    message_->hide();
}

bool Workspace::request(const QString &operation, QJsonObject arguments) {
    if (handle_ == 0) return false;
    if (transfer_ && !isTransferOperation(operation)) return false;
    arguments.insert(QStringLiteral("op"), operation);
    const auto payload = QJsonDocument(arguments).toJson(QJsonDocument::Compact);
    if (!pending_.isEmpty() ||
        zdesk_workspace_request_for_generation(handle_, generation_, payload.constData()) != 1) return false;
    pending_ = operation;
    return true;
}

void Workspace::update() {
    if (!pending_.isEmpty()) {
        const auto size = zdesk_workspace_reply(handle_, replyBuffer_.data(), replyBuffer_.size());
        if (size == 0) return;
        const auto operation = std::exchange(pending_, QString());
        if (size < 0) {
            if (isTransferOperation(operation)) {
                if (transfer_) {
                    transfer_->reply(operation, {});
                    showTransfer();
                }
                return;
            }
            message_->setText(tr("The workspace response could not be read."));
            message_->show();
            return;
        }
        const auto payload = QByteArray::fromRawData(reinterpret_cast<char *>(replyBuffer_.data()), size);
        reply(operation, QJsonDocument::fromJson(payload).object());
        return;
    }
    if (transfer_) {
        updateTransfer();
        return;
    }
    if (!tabs_->isTabEnabled(tabs_->currentIndex())) return;
    switch (tabs_->currentIndex()) {
    case Metrics:
        if (!lastMetrics_.isValid() || lastMetrics_.hasExpired(2000)) {
            if (request(QStringLiteral("metrics"))) lastMetrics_.start();
        }
        break;
    case Files:
        if (!listed_) list(path_);
        break;
    case Terminal:
        if (terminalActive_) {
            if (!terminalQueued_.isEmpty()) {
                if (request(QStringLiteral("terminal_send"), {{QStringLiteral("text"), terminalQueued_}}))
                    terminalQueued_.clear();
            } else {
                const auto size = terminalSize();
                if (size == terminalSize_) request(QStringLiteral("terminal_poll"));
                else if (request(QStringLiteral("terminal_resize"), terminalDimensions())) terminalSize_ = size;
            }
        }
        break;
    case Clipboard:
        break;
    }
}

void Workspace::reply(const QString &operation, const QJsonObject &response) {
    if (isTransferOperation(operation)) {
        if (transfer_) {
            transfer_->reply(operation, response);
            showTransfer();
        }
        return;
    }
    if (!response.value(QStringLiteral("ok")).toBool()) {
        message_->setText(response.value(QStringLiteral("error")).toString(tr("Workspace request failed.")));
        message_->show();
        if (operation == QStringLiteral("list")) listed_ = true;
        if (operation == QStringLiteral("terminal_poll") || operation == QStringLiteral("terminal_resize"))
            terminalState(false);
        return;
    }
    if (operation == QStringLiteral("metrics")) {
        showMetrics(response);
    } else if (operation == QStringLiteral("list")) {
        showFiles(response);
    } else if (operation.startsWith(QStringLiteral("terminal_"))) {
        const bool active = operation != QStringLiteral("terminal_close") && response.value(QStringLiteral("active")).toBool();
        terminalState(active);
        const auto snapshot = response.value(QStringLiteral("view")).toString();
        if (snapshot != terminal_->toPlainText()) terminal_->setPlainText(snapshot);
    } else if (operation == QStringLiteral("clipboard_read")) {
        const auto text = response.value(QStringLiteral("text")).toString();
        if (text.isEmpty()) message_->setText(tr("The host clipboard has no plain text."));
        else if (text.toUtf8().size() > clipboardBytes) message_->setText(tr("The host clipboard text exceeds the limit."));
        else {
            QApplication::clipboard()->setText(text);
            message_->setText(tr("Host text copied to the local clipboard."));
        }
        message_->show();
        return;
    } else if (operation == QStringLiteral("clipboard_write")) {
        message_->setText(tr("Local text copied to the host clipboard."));
        message_->show();
        return;
    } else {
        listed_ = false;
    }
    message_->hide();
}

void Workspace::list(const QString &path) {
    if (transfer_) return;
    if (request(QStringLiteral("list"), {{QStringLiteral("path"), path}})) requestedPath_ = path;
}

QString Workspace::selectedPath() const {
    const auto *item = files_->currentItem();
    return item ? child(path_, item->text(0)) : QString();
}

QString Workspace::typedName(const QString &action, const QString &initial) {
    bool accepted;
    const auto name = QInputDialog::getText(this, action, tr("Name"), QLineEdit::Normal, initial, &accepted);
    if (!accepted || name.isEmpty()) return {};
    if (name == QStringLiteral(".") || name == QStringLiteral("..") || name.contains(u'/') || name.contains(u'\\')) {
        message_->setText(tr("Enter a single name without path separators."));
        message_->show();
        return {};
    }
    return name;
}

void Workspace::showMetrics(const QJsonObject &response) {
    const auto cpu = response.value(QStringLiteral("cpu_percent"));
    cpu_->setText(cpu.isDouble() ? tr("%1%").arg(cpu.toDouble(), 0, 'f', 1) : tr("Waiting for a sample"));
    const auto total = response.value(QStringLiteral("memory_total_kib")).toInteger();
    const auto available = response.value(QStringLiteral("memory_available_kib")).toInteger();
    memory_->setText(tr("%1 of %2 GiB").arg((total - available) / 1048576.0, 0, 'f', 2)
                                      .arg(total / 1048576.0, 0, 'f', 2));
    const auto uptime = response.value(QStringLiteral("uptime_seconds")).toInteger();
    uptime_->setText(tr("%1 days, %2 hours, %3 minutes").arg(uptime / 86400).arg(uptime / 3600 % 24).arg(uptime / 60 % 60));
    load_->setText(QString::number(response.value(QStringLiteral("load_1")).toDouble(), 'f', 2));
}

void Workspace::showFiles(const QJsonObject &response) {
    path_ = requestedPath_;
    listed_ = true;
    files_->clear();
    location_->setText(path_.isEmpty() ? tr("Workspace files") : u'/' + path_);
    up_->setEnabled(!path_.isEmpty());
    const auto entries = response.value(QStringLiteral("entries")).toArray();
    for (const auto &value : entries) {
        const auto data = value.toObject();
        const bool directory = data.value(QStringLiteral("directory")).toBool();
        auto *item = new QTreeWidgetItem(files_, {data.value(QStringLiteral("name")).toString(),
            directory ? tr("Folder") : tr("File"),
            directory ? QString() : tr("%1 bytes").arg(data.value(QStringLiteral("size")).toInteger())});
        item->setData(0, Qt::UserRole, directory);
    }
    fileNotice_->setText(response.value(QStringLiteral("truncated")).toBool() ? tr("Showing the first group of items.") :
                        entries.isEmpty() ? tr("This folder is empty.") : QString());
}

void Workspace::terminalState(bool active) {
    terminalActive_ = active;
    terminalControls_->setEnabled(active);
    terminalButton_->setText(active ? tr("Close terminal") : tr("Open terminal"));
    if (!active) {
        terminalQueued_.clear();
        terminal_->clear();
        terminalInput_->clear();
    }
}

QSize Workspace::terminalSize() const {
    const auto viewport = terminal_->viewport()->size();
    const auto font = terminal_->fontMetrics();
    return {qBound(32, viewport.width() / font.horizontalAdvance(u'M'), 180),
            qBound(12, viewport.height() / font.lineSpacing(), 80)};
}

QJsonObject Workspace::terminalDimensions() const {
    const auto size = terminalSize();
    return {{QStringLiteral("rows"), size.height()}, {QStringLiteral("cols"), size.width()}};
}

void Workspace::sendTerminal(const QString &suffix) {
    const auto text = suffix == u'\r' || suffix == u'\t' ? terminalInput_->text() + suffix : suffix;
    if (!terminalActive_ || transfer_) return;
    if (!pending_.isEmpty() && terminalQueued_.isEmpty() && pending_.startsWith(QStringLiteral("terminal_"))) {
        terminalQueued_ = text;
    } else if (!terminalQueued_.isEmpty() ||
               !request(QStringLiteral("terminal_send"), {{QStringLiteral("text"), text}})) {
        return;
    }
    terminalInput_->clear();
}

void Workspace::updateTransfer() {
    auto args = transfer_->next();
    const auto operation = args.take(QStringLiteral("op")).toString();
    if (!operation.isEmpty()) request(operation, args);
    showTransfer();
}

void Workspace::showTransfer() {
    fileNotice_->setText(transfer_->status());
    if (transfer_->finished()) {
        if (transfer_->uploaded()) listed_ = false;
        transfer_.reset();
        transferProgress_->hide();
        cancelTransfer_->hide();
        timer_.setInterval(175);
        return;
    }
    transferProgress_->setValue(transfer_->percent());
    transferProgress_->show();
    cancelTransfer_->setEnabled(transfer_->cancellable());
    cancelTransfer_->show();
    if (timer_.interval() != 12) timer_.setInterval(12);
}
