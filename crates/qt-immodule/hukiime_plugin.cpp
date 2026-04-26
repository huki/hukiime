#include "hukiime_input_context.h"
#include <qpa/qplatforminputcontextplugin_p.h>
#include <QStringList>

class HukiimeInputContextPlugin : public QPlatformInputContextPlugin
{
    Q_OBJECT
    Q_PLUGIN_METADATA(IID QPlatformInputContextFactoryInterface_iid FILE "hukiime.json")
public:
    QPlatformInputContext *create(const QString &key, const QStringList &) override
    {
        if (key.compare("hukiime", Qt::CaseInsensitive) == 0)
            return new HukiimeInputContext;
        return nullptr;
    }
};

#include "hukiime_plugin.moc"
