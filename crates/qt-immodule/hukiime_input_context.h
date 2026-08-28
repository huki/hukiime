#pragma once
#include <qpa/qplatforminputcontext.h>
#include <QObject>
#include <QString>
#include <QLabel>
#include <QWidget>

class HukiimeInputContext : public QPlatformInputContext
{
    Q_OBJECT
public:
    HukiimeInputContext();
    ~HukiimeInputContext() override;

    bool isValid() const override { return true; }
    void reset() override;
    void commit() override;
    void update(Qt::InputMethodQueries) override;
    bool filterEvent(const QEvent *event) override;
    void setFocusObject(QObject *object) override;

private:
    bool connectSocket();
    QString sendMessage(const QString &json);
    void handleResponse(const QString &json);

    int m_sockfd = -1;
    bool m_connected = false;
    QString m_preedit;
    QByteArray m_selkeys;
    bool m_space_is_index0 = true;
    bool m_chinese_mode = false;
    bool m_shift_pending = false;
    bool m_composing = false;

    // Candidate window
    QWidget *m_candidate_window = nullptr;
    QLabel  *m_candidate_label  = nullptr;
    void showCandidates(const QString &text);
    void hideCandidates();
    QObject *m_focusObject = nullptr;
};
