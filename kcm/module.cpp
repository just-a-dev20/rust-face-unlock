#include <KConfig>
#include <KConfigGroup>
#include <KPluginFactory>
#include <KQuickConfigModule>
#include <QJsonDocument>
#include <QProcess>

// KDE owns the page and the per-user KConfig setting. The Rust executable owns
// device access, verification and the privileged setup protocol.
class FaceUnlockModule final : public KQuickConfigModule
{
    Q_OBJECT

public:
    FaceUnlockModule(QObject *parent, const KPluginMetaData &data)
        : KQuickConfigModule(parent, data)
    {
        setButtons(NoAdditionalButton);
        connect(&process, &QProcess::readyReadStandardOutput, this, &FaceUnlockModule::readLines);
        connect(&process, &QProcess::errorOccurred, this, [this](QProcess::ProcessError error) {
            if (error == QProcess::FailedToStart) {
                Q_EMIT completed({}, process.errorString());
            }
        });
        connect(&process, &QProcess::finished, this, [this](int code, QProcess::ExitStatus status) {
            readLines();
            QString error;
            if (cancelled) {
                error = QStringLiteral("Vorgang abgebrochen.");
            } else if (status != QProcess::NormalExit || code != 0) {
                error = QString::fromUtf8(process.readAllStandardError()).trimmed();
                if (error.isEmpty()) {
                    error = QStringLiteral("Die Einrichtung wurde unerwartet beendet.");
                }
            }
            Q_EMIT completed(result, error);
        });
    }

    ~FaceUnlockModule() override
    {
        process.disconnect(this);
        if (process.state() != QProcess::NotRunning) {
            process.kill();
            process.waitForFinished();
        }
    }

    Q_INVOKABLE void run(const QStringList &arguments)
    {
        if (process.state() != QProcess::NotRunning || arguments.isEmpty()) {
            return;
        }
        result.clear();
        cancelled = false;
        process.start(QStringLiteral(FACE_UNLOCK_EXECUTABLE), QStringList{QStringLiteral("setup")} + arguments);
    }

    Q_INVOKABLE void cancel()
    {
        if (process.state() != QProcess::NotRunning) {
            cancelled = true;
            process.kill();
        }
    }

    Q_INVOKABLE bool automatic() const
    {
        KConfig config(QStringLiteral("kscreenlockerrc"), KConfig::NoGlobals);
        return config.group(QStringLiteral("Authenticators")).readEntry("AutomaticFace", false);
    }

    Q_INVOKABLE bool setAutomatic(bool enabled)
    {
        KConfig config(QStringLiteral("kscreenlockerrc"), KConfig::NoGlobals);
        auto group = config.group(QStringLiteral("Authenticators"));
        if (group.isEntryImmutable("AutomaticFace")) {
            return false;
        }
        group.writeEntry("AutomaticFace", enabled, KConfig::Notify | KConfig::Persistent);
        return config.sync() && automatic() == enabled;
    }

    Q_INVOKABLE bool faceEnabled() const
    {
        KConfig config(QStringLiteral("kscreenlockerrc"), KConfig::NoGlobals);
        return config.group(QStringLiteral("Authenticators")).readEntry("Face", false);
    }

    Q_INVOKABLE bool setFaceEnabled(bool enabled)
    {
        KConfig config(QStringLiteral("kscreenlockerrc"), KConfig::NoGlobals);
        auto group = config.group(QStringLiteral("Authenticators"));
        if (group.isEntryImmutable("Face")) {
            return false;
        }
        group.writeEntry("Face", enabled, KConfig::Notify | KConfig::Persistent);
        return config.sync() && faceEnabled() == enabled;
    }

Q_SIGNALS:
    void frame(int count, const QString &source);
    void instruction(const QString &message);
    void completed(const QVariantMap &data, const QString &error);

private:
    void readLines()
    {
        while (process.canReadLine()) {
            const auto line = process.readLine().trimmed();
            if (line.startsWith("@frame ")) {
                const auto fields = line.split(' ');
                if (fields.size() == 3 && !cancelled) {
                    Q_EMIT frame(fields[1].toInt(), QStringLiteral("data:image/jpeg;base64,") + QString::fromLatin1(fields[2]));
                }
            } else if (line.startsWith('{')) {
                result = QJsonDocument::fromJson(line).toVariant().toMap();
            } else {
                Q_EMIT instruction(QString::fromUtf8(line));
            }
        }
    }

    QProcess process;
    QVariantMap result;
    bool cancelled = false;
};

K_PLUGIN_CLASS_WITH_JSON(FaceUnlockModule, "kcm_faceunlock.json")

#include "module.moc"
