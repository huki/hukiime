#pragma once
#include <qpa/qplatforminputcontext.h>
#include <QObject>
#include <QString>
#include <QLabel>
#include <QWidget>
#include <QTimer>

class QVBoxLayout;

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
    QString readOneBatch(bool *is_reply);

    // B51: bytes a single read() delivered after the batch's `none` sentinel
    // line. They belong to the NEXT batch, so they are carried here instead
    // of being discarded with the batch text (same coalescing class as B46).
    QString m_batch_carry;

    int m_sockfd = -1;
    bool m_connected = false;
    QString m_preedit;
    QByteArray m_selkeys;
    bool m_space_is_index0 = true;
    bool m_chinese_mode = false;
    bool m_composing = false;
    // Shift tap detection: on Shift press we arm a 350ms timer. A lone tap is
    // recognized on Shift *release* only when no non-Shift key was pressed
    // after arming (m_sent_after_arm == false); otherwise the release is the
    // tail end of a Shift+letter combo and must NOT toggle. The timer is a
    // last-resort fallback if the release event never arrives (the known
    // "first Shift after focus" case).
    QTimer *m_shift_timer = nullptr;    // 350ms fallback for lost Shift release
    bool m_tap_pending = false;         // Shift pressed, waiting for release
    bool m_sent_after_arm = false;      // a non-Shift key pressed after arming
    void send_shift_sentinel();
    void on_shift_timer();

    // Candidate window (vertical candidate list, positioned near the text cursor)
    QWidget     *m_candidate_window = nullptr;
    QVBoxLayout *m_candidate_layout = nullptr;
    void showCandidates(const QStringList &candidates);
    void hideCandidates();
    QPoint cursorAnchorGlobal();
    QObject *m_focusObject = nullptr;
};
