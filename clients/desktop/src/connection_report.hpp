#pragma once

#include <QString>
#include <QStringView>

class QJsonObject;

QString connectionReport(const QJsonObject &details, QStringView decoder);
