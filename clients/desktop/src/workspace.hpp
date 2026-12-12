#pragma once

#include <QElapsedTimer>
#include <QJsonObject>
#include <QSize>
#include <QTimer>
#include <QWidget>

#include <array>
#include <cstdint>
#include <memory>

class QLabel;
class QLineEdit;
class QPlainTextEdit;
class QProgressBar;
class QPushButton;
class QTabWidget;
class QTreeWidget;
class WorkspaceTransfer;

class Workspace final : public QWidget {
    Q_OBJECT
public:
    explicit Workspace(QWidget *parent);
    ~Workspace() override;
    void attach(int64_t handle, const QJsonObject &details);
    void detach();

Q_SIGNALS:
    void disconnected();

private:
    QWidget *metricsPage();
    QWidget *filesPage();
    QWidget *terminalPage();
    QWidget *clipboardPage();
    bool request(const QString &operation, QJsonObject arguments = {});
    void update();
    void reply(const QString &operation, const QJsonObject &response);
    void list(const QString &path);
    QString selectedPath() const;
    QString typedName(const QString &action, const QString &initial = {});
    void showMetrics(const QJsonObject &response);
    void showFiles(const QJsonObject &response);
    void terminalState(bool active);
    QSize terminalSize() const;
    QJsonObject terminalDimensions() const;
    void sendTerminal(const QString &suffix);
    void updateTransfer();
    void showTransfer();

    int64_t handle_ = 0;
    uint32_t generation_ = 0;
    QString pending_;
    QString path_;
    QString requestedPath_;
    QString terminalQueued_;
    bool listed_ = false;
    bool terminalActive_ = false;
    QSize terminalSize_;
    std::unique_ptr<WorkspaceTransfer> transfer_;
    std::array<uint8_t, 96 * 1024> replyBuffer_;
    QTimer timer_;
    QElapsedTimer lastMetrics_;
    QTabWidget *tabs_;
    QLabel *route_;
    QLabel *message_;
    QLabel *cpu_;
    QLabel *memory_;
    QLabel *uptime_;
    QLabel *load_;
    QLabel *location_;
    QLabel *fileNotice_;
    QTreeWidget *files_;
    QPushButton *up_;
    QProgressBar *transferProgress_;
    QPushButton *cancelTransfer_;
    QPushButton *terminalButton_;
    QWidget *terminalControls_;
    QPlainTextEdit *terminal_;
    QLineEdit *terminalInput_;
};
