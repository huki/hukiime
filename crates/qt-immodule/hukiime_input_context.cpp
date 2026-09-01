#include "hukiime_input_context.h"
#include <QKeyEvent>
#include <QInputMethodEvent>
#include <QGuiApplication>
#include <QTextCharFormat>
#include <QVBoxLayout>
#include <QScreen>
#include <QGuiApplication>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <cerrno>

static QString socketPath()
{
    QString runtime = qgetenv("XDG_RUNTIME_DIR");
    if (runtime.isEmpty()) runtime = QString("/run/user/%1").arg(getuid());
    return runtime + "/hukiime.sock";
}

HukiimeInputContext::HukiimeInputContext()
{
    // selkeys will be set from Config message on Activate
    m_selkeys = "'[]-\\\"{}_ ";
    m_shift_timer = new QTimer(this);
    m_shift_timer->setSingleShot(true);
    connect(m_shift_timer, &QTimer::timeout, this, &HukiimeInputContext::on_shift_timer);
}

void HukiimeInputContext::send_shift_sentinel()
{
    qDebug() << "[hukiime] shift sentinel sent (mode toggle)";
    handleResponse(sendMessage(
        "{\"type\":\"key_event\",\"key\":\"\\u0000\","
        "\"modifiers\":{\"ctrl\":false,\"shift\":true,\"alt\":false}}"));
}

void HukiimeInputContext::on_shift_timer()
{
    // Fallback for the case where the Shift *release* event is dropped (the
    // known "first Shift after focus" bug): the 350ms elapsed with no other key
    // pressed and still no release → treat it as a lone tap.
    if (m_tap_pending && !m_sent_after_arm) {
        m_tap_pending = false;
        send_shift_sentinel();
    }
}

HukiimeInputContext::~HukiimeInputContext()
{
    qDebug() << "HukiimeInputContext destroyed";
    if (m_sockfd >= 0) ::close(m_sockfd);
}

bool HukiimeInputContext::connectSocket()
{
    m_sockfd = ::socket(AF_UNIX, SOCK_STREAM, 0);
    if (m_sockfd < 0) return false;

    struct sockaddr_un addr{};
    addr.sun_family = AF_UNIX;
    QByteArray path = socketPath().toLocal8Bit();
    strncpy(addr.sun_path, path.constData(), sizeof(addr.sun_path) - 1);

    if (::connect(m_sockfd, (struct sockaddr*)&addr, sizeof(addr)) < 0) {
        ::close(m_sockfd);
        m_sockfd = -1;
        return false;
    }

    /* Long failsafe only — normal termination is via None sentinel from server. */
    struct timeval tv{};
    tv.tv_sec = 5;
    setsockopt(m_sockfd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));

    m_connected = true;
    return true;
}

QString HukiimeInputContext::sendMessage(const QString &json)
{
    if (!m_connected && !connectSocket()) return {};

    QByteArray msg = json.toUtf8() + "\n";
    if (::write(m_sockfd, msg.constData(), msg.size()) < 0) {
        m_connected = false;
        return {};
    }

    // Read until None sentinel ({"type":"none"}) — server always ends with it.
    QString result;
    char buf[4096];
    while (true) {
        ssize_t n = ::read(m_sockfd, buf, sizeof(buf) - 1);
        if (n > 0) {
            buf[n] = '\0';
            result += QString::fromUtf8(buf, n);
            if (result.contains("\"type\":\"none\""))
                break; // sentinel received
        } else if (n == 0) {
            m_connected = false;
            break;
        } else {
            break; // failsafe timeout
        }
    }
    return result.trimmed();
}

void HukiimeInputContext::showCandidates(const QString &text)
{
    if (!m_candidate_window) {
        m_candidate_window = new QWidget(nullptr, Qt::ToolTip | Qt::FramelessWindowHint | Qt::WindowStaysOnTopHint);
        m_candidate_window->setAttribute(Qt::WA_TranslucentBackground);
        m_candidate_window->setStyleSheet(
            "background-color: rgba(0,0,0,210); border-radius: 4px; padding: 4px;");
        m_candidate_label = new QLabel(m_candidate_window);
        m_candidate_label->setStyleSheet("color: white; font-size: 16px; padding: 4px;");
        QVBoxLayout *layout = new QVBoxLayout(m_candidate_window);
        layout->setContentsMargins(4, 4, 4, 4);
        layout->addWidget(m_candidate_label);
    }
    m_candidate_label->setText(text);
    m_candidate_window->adjustSize();

    // Position at bottom center of screen
    QScreen *screen = QGuiApplication::primaryScreen();
    if (screen) {
        QRect sg = screen->geometry();
        m_candidate_window->move(
            (sg.width() - m_candidate_window->width()) / 2,
            sg.height() - m_candidate_window->height() - 48);
    }
    m_candidate_window->show();
}

void HukiimeInputContext::hideCandidates()
{
    if (m_candidate_window) m_candidate_window->hide();
}

void HukiimeInputContext::handleResponse(const QString &json)
{
    if (json.isEmpty()) return;
    const QStringList lines = json.split('\n', Qt::SkipEmptyParts);
    for (const QString &line : lines) {
        if (line.contains("\"type\":\"commit\"")) {
            int start = line.indexOf("\"text\":\"") + 8;
            int end = line.indexOf('"', start);
            if (start > 7 && end > start) {
                QInputMethodEvent ev;
                ev.setCommitString(line.mid(start, end - start));
                if (m_focusObject) QCoreApplication::sendEvent(m_focusObject, &ev);
                m_preedit.clear();
                m_composing = false;
            }
            hideCandidates();
        } else if (line.contains("\"type\":\"preedit\"")) {
            int start = line.indexOf("\"text\":\"") + 8;
            int end = line.indexOf('"', start);
            m_preedit = (start > 7 && end > start) ? line.mid(start, end - start) : QString();
            m_composing = !m_preedit.isEmpty();
            QList<QInputMethodEvent::Attribute> attrs;
            if (!m_preedit.isEmpty()) {
                QTextCharFormat fmt;
                fmt.setFontUnderline(true);
                attrs << QInputMethodEvent::Attribute(
                    QInputMethodEvent::TextFormat, 0, m_preedit.length(), fmt);
            }
            QInputMethodEvent ev(m_preedit, attrs);
            if (m_focusObject) QCoreApplication::sendEvent(m_focusObject, &ev);
        } else if (line.contains("\"type\":\"reset\"")) {
            if (!m_preedit.isEmpty()) {
                QInputMethodEvent ev;
                if (m_focusObject) QCoreApplication::sendEvent(m_focusObject, &ev);
                m_preedit.clear();
            }
            m_composing = false;
        } else if (line.contains("\"type\":\"config\"")) {
        } else if (line.contains("\"type\":\"mode_changed\"")) {
            m_chinese_mode = line.contains("\"chinese\":true");
            hideCandidates();
        } else if (line.contains("\"type\":\"config\"")) {
            int sk = line.indexOf("\"selkeys\":[");
            if (sk >= 0) {
                m_selkeys.clear();
                int i = sk + 11;
                while (i < line.length() && line[i] != ']') {
                    if (line[i] == '"') {
                        i++;
                        if (i < line.length() && line[i] == '\\') {
                            i++;
                            if (i < line.length()) m_selkeys.append(line[i].toLatin1());
                            i++;
                        } else if (i < line.length() && line[i] != '"') {
                            m_selkeys.append(line[i].toLatin1());
                            i++;
                        }
                        while (i < line.length() && line[i] != '"') i++;
                        if (i < line.length()) i++;
                    } else { i++; }
                }
            }
            m_space_is_index0 = line.contains("\"space_is_index0\":true");
        } else if (line.contains("\"type\":\"show_candidates\"")) {
            QString text;
            int cstart = line.indexOf("\"candidates\":[");
            if (cstart >= 0) {
                int i = cstart + 14; // point to first " after [
                int idx = 0;
                while (i < line.length() && line[i] != ']' && idx < 10) {
                    if (line[i] == '"') {
                        i++;
                        int end = line.indexOf('"', i);
                        if (end < 0) break;
                        if (idx > 0) text += ' ';
                        if (m_space_is_index0) {
                            // slot 0 = space (␣); selkey k displayed at slot k+1
                            if (idx == 0) text += QChar(0x2423); // ␣
                            else if (idx - 1 < m_selkeys.size())
                                text += QChar(m_selkeys.at(idx - 1));
                        } else {
                            // slot 0 = selkey 0; no space slot
                            if (idx < m_selkeys.size())
                                text += QChar(m_selkeys.at(idx));
                        }
                        text += line.mid(i, end - i);
                        i = end + 1;
                        idx++;
                    } else { i++; }
                }
            }
            if (!text.isEmpty()) showCandidates(text);
            else hideCandidates();
        } else if (line.contains("\"type\":\"reset\"")) {
            hideCandidates();
        } else if (line.contains("\"type\":\"commit\"")) {
            hideCandidates();
        } else if (line.contains("\"type\":\"delete_surrounding\"")) {
            int p = line.indexOf("\"offset\":");
            int offset = (p >= 0) ? line.mid(p + 9, 4).toInt() : -1;
            // Use QInputMethodEvent replacement to delete surrounding text
            QInputMethodEvent ev;
            if (offset < 0) {
                ev.setCommitString("", -1, 1);  // delete 1 char before cursor
            } else {
                ev.setCommitString("", 0, 1);   // delete 1 char after cursor
            }
            if (m_focusObject) QCoreApplication::sendEvent(m_focusObject, &ev);
        }
    }
}

void HukiimeInputContext::reset()
{
    QString resp = sendMessage("{\"type\":\"deactivate\"}");
    handleResponse(resp);
    m_preedit.clear();
}

void HukiimeInputContext::commit() { reset(); }

void HukiimeInputContext::update(Qt::InputMethodQueries) {}

void HukiimeInputContext::setFocusObject(QObject *object)
{
    if (object == m_focusObject) return;
    QPlatformInputContext::setFocusObject(object);
    if (m_focusObject && !object) {
        sendMessage("{\"type\":\"deactivate\"}");
    }
    m_focusObject = object;
    if (object) {
        handleResponse(sendMessage("{\"type\":\"activate\"}"));
    }
}

bool HukiimeInputContext::filterEvent(const QEvent *event)
{
    if (event->type() != QEvent::KeyPress && event->type() != QEvent::KeyRelease)
        return false;

    const QKeyEvent *kev = static_cast<const QKeyEvent*>(event);
    bool pressed = (event->type() == QEvent::KeyPress);
    int key = kev->key();
    bool shift = kev->modifiers() & Qt::ShiftModifier;
    bool ctrl  = kev->modifiers() & Qt::ControlModifier;
    bool alt   = kev->modifiers() & Qt::AltModifier;
    bool is_shift = (key == Qt::Key_Shift);

    if (is_shift) {
        if (ctrl || alt) return false; // Ctrl+Shift / Alt+Shift → combo, no toggle
        if (pressed) {
            // Start a potential lone-Shift tap. It becomes a real tap only if
            // the *release* arrives with no other key pressed in between.
            m_tap_pending = true;
            m_sent_after_arm = false;
            m_shift_timer->start(350);
            qDebug() << "[hukiime] shift press (arm)";
        } else {
            if (m_tap_pending) {
                m_tap_pending = false;
                m_shift_timer->stop();
                if (!m_sent_after_arm) {
                    // No other key in between → genuine lone tap → toggle mode
                    send_shift_sentinel();
                } else {
                    qDebug() << "[hukiime] shift combo release, no toggle";
                }
                return true;
            }
        }
        return false;
    }
    if (m_tap_pending && pressed && !m_sent_after_arm) {
        // A real key was pressed while Shift was held → this was a combo (e.g.
        // Shift+A typing 'A'), NOT a lone tap. Cancel: the later Shift release
        // must not toggle.
        qDebug() << "[hukiime] shift combo detected, cancel sentinel";
        m_sent_after_arm = true;
        m_shift_timer->stop();
    }
    if (!pressed) return false;
    // Ctrl+Space → toggle Chinese mode (send SetChineseMode, not a NUL sentinel)
    if (ctrl && key == Qt::Key_Space) {
        m_chinese_mode = !m_chinese_mode;
        handleResponse(sendMessage(
            QString("{\"type\":\"set_chinese_mode\",\"chinese\":%1}")
                .arg(m_chinese_mode ? "true" : "false")));
        return true;
    }
    if (ctrl || alt) return false;

    if (key == Qt::Key_PageUp) {
        handleResponse(sendMessage("{\"type\":\"page_up\"}"));
        return true;
    }
    if (key == Qt::Key_PageDown) {
        handleResponse(sendMessage("{\"type\":\"page_down\"}"));
        return true;
    }

    char key_char = '\0';
    switch (key) {
        case Qt::Key_Space:     key_char = ' '; break;
        case Qt::Key_Return:
        case Qt::Key_Enter:     key_char = '\n'; break;
        case Qt::Key_Backspace: key_char = '\x08'; break;
        case Qt::Key_Escape:    key_char = '\x1b'; break;
        case Qt::Key_Delete:    key_char = '\x7f'; break;
        default:
            if (!kev->text().isEmpty())
                key_char = kev->text().at(0).toLatin1();
            break;
    }

    if (key_char == '\0') return false;

    // Don't intercept Backspace/Delete/Enter/Escape when not composing
    // Let Qt handle them directly
    if (!m_composing && (key_char == '\x08' || key_char == '\x7f' || key_char == '\n' || key_char == '\x1b')) {
        return false;
    }

    QString json = QString(
        "{\"type\":\"key_event\",\"key\":\"\\u%1\","
        "\"modifiers\":{\"ctrl\":false,\"shift\":%2,\"alt\":false}}")
        .arg((unsigned int)(unsigned char)key_char, 4, 16, QChar('0'))
        .arg(shift ? "true" : "false");

    handleResponse(sendMessage(json));
    return true;
}
