#include "hukiime_input_context.h"
#include <QKeyEvent>
#include <QInputMethodEvent>
#include <QGuiApplication>
#include <QTextCharFormat>
#include <QVBoxLayout>
#include <QHBoxLayout>
#include <QLabel>
#include <QScreen>
#include <QWidget>
#include <QGuiApplication>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/poll.h>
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

// Read exactly one complete batch: every line up to and including the
// `{"type":"none"}` sentinel the server appends after each response batch.
// Returns the batch text (sentinel included), or an empty string on
// EOF / read error. If `is_reply` is supplied it is set to whether the
// FIRST line of the batch was the `{"type":"reply"}` marker (i.e. this batch
// is a reply to our request) — as opposed to a server-initiated push batch,
// which has a payload first line.
QString HukiimeInputContext::readOneBatch(bool *is_reply)
{
    QString result;
    char buf[4096];
    bool classified = false; // first-line reply classification pending
    if (is_reply) *is_reply = false;
    while (true) {
        ssize_t n = ::read(m_sockfd, buf, sizeof(buf) - 1);
        if (n > 0) {
            result += QString::fromUtf8(buf, n);
            // Classify once the FIRST LINE is complete (a newline has been
            // seen). Deciding from the raw first recv() chunk would be wrong
            // if the daemon delivered the marker split across two reads.
            if (!classified && result.contains('\n')) {
                classified = true;
                if (is_reply) {
                    const int nl = result.indexOf('\n');
                    *is_reply = result.left(nl).contains("\"type\":\"reply\"");
                }
            }
            if (result.contains("\"type\":\"none\""))
                break; // sentinel: batch complete
        } else if (n == 0) {
            m_connected = false;
            return {};
        } else {
            return {}; // failsafe timeout
        }
    }
    return result.trimmed();
}

QString HukiimeInputContext::sendMessage(const QString &json)
{
    if (!m_connected && !connectSocket()) return {};

    QByteArray msg = json.toUtf8() + "\n";
    if (::write(m_sockfd, msg.constData(), msg.size()) < 0) {
        m_connected = false;
        return {};
    }

    // B35 (reply-marker fix): the daemon tags the batch that is the reply to
    // our request with a leading `{"type":"reply"}` line; other batches that
    // arrive on this connection are server-initiated **pushes** (tray mode
    // flip, hot reload) with no marker. Both kinds are `none`-terminated.
    // Reading one full batch at a time and applying any push batch we meet —
    // then keeping WAIT for a `reply`-led batch (our own reply) — is what
    // makes a push queued ahead of the reply impossible to mistake for it.
    // The read blocks (SO_RCVTIMEO failsafe) until the daemon sends our reply,
    // so this always terminates at our own reply or on timeout/EOF.
    QString result;
    for (int guard = 0; guard < 8; ++guard) {
        bool is_reply = false;
        const QString batch = readOneBatch(&is_reply);
        if (batch.isEmpty())
            break; // EOF / read error: return what we have so far
        if (!result.isEmpty()) result += "\n";
        result += batch;
        if (is_reply)
            break; // this was our reply — done
    }
    return result.trimmed();
}

// ── candidate window (vertical list, follows the text cursor) ─────────────

QPoint HukiimeInputContext::cursorAnchorGlobal()
{
    // Issue the standard Qt IM query (InputMethodQueryEvent) to the focused target;
    // QLineEdit etc. reply with the real text-cursor rectangle (widget coordinate system).
    if (m_focusObject) {
        QWidget *w = qobject_cast<QWidget *>(m_focusObject);
        if (w && w->isVisible()) {
            // QWidget::inputMethodQuery is public virtual; QLineEdit/QTextEdit/
            // QAbstractSpinBox all override it and return the live cursor rect
            // in widget-local coordinates.
            QVariant v = w->inputMethodQuery(Qt::ImCursorRectangle);
            if (v.isValid()) {
                QRect rc = v.toRect();
                if (!rc.isNull())
                    return w->mapToGlobal(QPoint(rc.left(), rc.bottom() + 2));
            }
        }
    }
    QScreen *screen = QGuiApplication::primaryScreen();
    if (screen) {
        const QRect sg = screen->virtualGeometry();
        return QPoint(sg.center().x(), sg.bottom() - 48);
    }
    return QPoint(0, 0);
}

void HukiimeInputContext::showCandidates(const QStringList &candidates)
{
    if (candidates.isEmpty()) { hideCandidates(); return; }

    if (!m_candidate_window) {
        m_candidate_window = new QWidget(nullptr,
            Qt::Popup | Qt::FramelessWindowHint | Qt::WindowStaysOnTopHint);
        m_candidate_window->setAttribute(Qt::WA_DeleteOnClose, false);
        m_candidate_window->setStyleSheet(
            "background-color: rgba(30,30,36,220); border-radius: 4px;");
        m_candidate_layout = new QVBoxLayout(m_candidate_window);
        m_candidate_layout->setContentsMargins(4, 4, 4, 4);
        m_candidate_layout->setSpacing(2);
    }

    // Rebuild the vertical list (≤10 candidates per page).
    QLayoutItem *item;
    while ((item = m_candidate_layout->takeAt(0)) != nullptr) {
        if (QWidget *row = item->widget()) row->deleteLater();
        delete item;
    }

    for (int i = 0; i < candidates.size() && i < 10; ++i) {
        const QString &text = candidates.at(i);
        QString label;
        auto selkeyLabel = [this](int idx) -> QString {
            if (idx < 0 || idx >= m_selkeys.size()) return QStringLiteral("  ");
            return QString(QChar(m_selkeys.at(idx))) + QStringLiteral(" ");
        };
        if (m_space_is_index0) {
            label = (i == 0) ? QStringLiteral("\u2423 ") : selkeyLabel(i - 1);
        } else {
            label = selkeyLabel(i);
        }
        QFrame *row = new QFrame(m_candidate_window);
        row->setFrameShape(QFrame::NoFrame);
        row->setStyleSheet("background: transparent; border-radius: 2px;");
        QHBoxLayout *rl = new QHBoxLayout(row);
        rl->setContentsMargins(6, 2, 6, 2);
        rl->setSpacing(8);
        QLabel *keyL = new QLabel(label, row);
        keyL->setStyleSheet("color: #8ab4f8; font-size: 13px;");
        keyL->setFixedWidth(18);
        QLabel *candL = new QLabel(text, row);
        candL->setStyleSheet("color: #ffffff; font-size: 15px;");
        rl->addWidget(keyL);
        rl->addWidget(candL, 1);
        m_candidate_layout->addWidget(row);
    }

    m_candidate_window->adjustSize();
    const QRect avail = QGuiApplication::primaryScreen()->availableGeometry();
    QPoint pos = cursorAnchorGlobal();
    int w = m_candidate_window->width();
    int h = m_candidate_window->height();
    int x = qBound(4, pos.x(), avail.right() - w - 4);
    int y = pos.y() + 4;                                   // below the cursor
    if (y + h > avail.bottom()) y = pos.y() - h - 4;       // else above
    if (y < avail.top()) y = avail.top() + 4;              // clamp
    m_candidate_window->move(x, y);
    m_candidate_window->show();
    m_candidate_window->raise();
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
            QStringList cands;
            int cstart = line.indexOf("\"candidates\":[");
            if (cstart >= 0) {
                int i = cstart + 14; // point to first " after [
                while (i < line.length() && line[i] != ']' && cands.size() < 10) {
                    if (line[i] == '"') {
                        i++;
                        int end = line.indexOf('"', i);
                        if (end < 0) break;
                        cands.append(line.mid(i, end - i));
                        i = end + 1;
                    } else { i++; }
                }
            }
            if (!cands.isEmpty()) showCandidates(cands);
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
