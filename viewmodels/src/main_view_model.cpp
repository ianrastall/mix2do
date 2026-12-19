#include <mix2do/main_view_model.hpp>
#include <mix2do/version.hpp>

mix2do::MainViewModel::MainViewModel(QObject* parent)
    : QObject(parent)
    , status_(QStringLiteral("Ready"))
{
}

QString mix2do::MainViewModel::applicationVersion()
{
    const auto value = mix2do::version();
    return QString::fromUtf8(value.data(), static_cast<qsizetype>(value.size()));
}

QString mix2do::MainViewModel::version() const
{
    return applicationVersion();
}

QString mix2do::MainViewModel::status() const
{
    return status_;
}

void mix2do::MainViewModel::setStatus(const QString& status)
{
    if (status_ != status) {
        status_ = status;
        emit statusChanged();
    }
}
