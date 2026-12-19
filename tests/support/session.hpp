#pragma once

// A view model on a fresh library in a temporary folder, with a silent sound device.

#include <mix2do/main_view_model.hpp>

#include <catch2/catch_test_macros.hpp>

#include <QCoreApplication>
#include <QDataStream>
#include <QElapsedTimer>
#include <QFile>
#include <QTemporaryDir>

#include <cmath>
#include <functional>
#include <numbers>

namespace mix2do {

// Runs the event loop until `done`, for at most 20 seconds.
inline bool waitFor(const std::function<bool()>& done)
{
    QElapsedTimer clock;
    clock.start();
    while (!done() && clock.elapsed() < 20'000) {
        QCoreApplication::processEvents(QEventLoop::AllEvents, 20);
    }
    return done();
}

// A 16-bit stereo WAV of `sound`, which is given the time in seconds.
inline QString wav(const QString& path, quint32 rate, quint32 seconds, const std::function<double(double)>& sound)
{
    QFile file(path);
    REQUIRE(file.open(QIODevice::WriteOnly));
    QDataStream out(&file);
    out.setByteOrder(QDataStream::LittleEndian);
    const quint32 frames = rate * seconds;
    out.writeRawData("RIFF", 4);
    out << quint32(36 + frames * 4);
    out.writeRawData("WAVEfmt ", 8);
    out << quint32(16) << quint16(1) << quint16(2) << rate << quint32(rate * 4) << quint16(4) << quint16(16);
    out.writeRawData("data", 4);
    out << quint32(frames * 4);
    for (quint32 i = 0; i < frames; ++i) {
        const auto v = static_cast<qint16>(sound(static_cast<double>(i) / rate));
        out << v << v;
    }
    return path;
}

// A 440 Hz tone. 196 kHz is a rate real files arrive with by mistake.
inline QString tone(const QString& path, quint32 rate, quint32 seconds)
{
    return wav(path, rate, seconds, [](double t) { return 3000 * std::sin(2 * std::numbers::pi * 440 * t); });
}

// A drum on every beat of 120 BPM, the first one at half a second.
inline QString drums(const QString& path, quint32 seconds)
{
    return wav(path, 48'000, seconds, [](double t) {
        const double since = std::fmod(t, 0.5);
        return t < 0.5 ? 0 : 12'000 * std::exp(-since * 30) * std::cos(2 * std::numbers::pi * 90 * since);
    });
}

struct Session {
    QTemporaryDir folder;
    MainViewModel model;
    QStringList problems;

    Session()
    {
        QObject::connect(&model, &MainViewModel::problem, &model, [this](const QString& title, const QString& text) {
            problems << title + QStringLiteral(": ") + text;
        });
        model.start(folder.filePath(QStringLiteral("data")), true);
        REQUIRE(waitFor([&] { return model.isReady(); }));
    }
    ~Session()
    {
        bool stopped = false;
        QObject::connect(&model, &MainViewModel::stopped, &model, [&] { stopped = true; });
        model.stop();
        waitFor([&] { return stopped; });
    }
    void addSongs(quint32 count)
    {
        QStringList files;
        for (quint32 i = 0; i < count; ++i) {
            files << tone(folder.filePath(QStringLiteral("song %1.wav").arg(i)), i == 0 ? 196'000 : 48'000, 20 + i);
        }
        addFiles(files);
    }
    // Imports files and puts them in the mix.
    void addFiles(const QStringList& files)
    {
        const auto count = static_cast<size_t>(files.size());
        model.importFiles(files);
        REQUIRE(waitFor([&] { return model.tracks().size() == count && !model.importing(); }));
        QList<quint64> ids;
        for (const Track& t : model.tracks()) {
            ids << t.id;
        }
        model.addToMix(ids);
        REQUIRE(waitFor([&] { return model.entries().size() == count; }));
    }
};

}
