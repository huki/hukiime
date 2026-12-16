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

    // B54: a new socket must start with an empty carry buffer. Bytes left in
    // m_batch_carry belong to the OLD connection; keeping them makes the next
    // readOneBatch return that stale batch as the reply to the new request,
    // and every later request/reply pair shifts by one forever (the persistent
    // one-key lag that survived a daemon restart).
    m_batch_carry.clear();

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
// EOF / read error — B54: any such failure also marks the connection dead
// (and drops m_batch_carry) so a late or partial reply can never desync the
// request/reply pairing. If `is_reply` is supplied it is set to whether the
// FIRST line of the batch was the `{"type":"reply"}` marker (i.e. this batch
// is a reply to our request) — as opposed to a server-initiated push batch,
// which has a payload first line.
QString HukiimeInputContext::readOneBatch(bool *is_reply)
{
    // B51: one recv() can deliver more than one batch (the same coalescing
    // that bit the Wayland adapter in B46). Anything the read delivered AFTER
    // the sentinel line is kept in m_batch_carry and starts the NEXT
    // readOneBatch, instead of being discarded with the batch text. Losing it
    // made sendMessage wait forever for a reply that had already arrived.
    QString result = m_batch_carry;
    m_batch_carry.clear();
    char buf[4096];
    bool classified = false; // first-line reply classification pending
    if (is_reply) *is_reply = false;
    while (true) {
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
        // The sentinel LINE ends the batch. Keep any tail bytes for the next
        // call (they belong to the next batch).
        const int sent = result.indexOf("\"type\":\"none\"");
        if (sent >= 0) {
            const int nl = result.indexOf('\n', sent);
            if (nl >= 0) {
                if (nl + 1 < result.length())
                    m_batch_carry = result.mid(nl + 1);
                result.truncate(nl);
                break; // sentinel line: batch complete
            }
        }
        ssize_t n = ::read(m_sockfd, buf, sizeof(buf) - 1);
        if (n > 0) {
            result += QString::fromUtf8(buf, n);
            continue;
        }
        if (n < 0 && errno == EINTR)
            continue; // B54: interrupted by a signal — the partial batch is
                      // still intact, retry the read instead of losing bytes.
        // B54: EOF or any other read failure (including the SO_RCVTIMEO 5 s
        // failsafe). The partial `result` is untrustworthy, and after a
        // timeout the daemon may still deliver the late reply afterwards —
        // the next request would then read the PREVIOUS reply as its own,
        // permanently shifting every answer by one key. Treat the connection
        // as dead so the next sendMessage starts a fresh socket, and drop the
        // carry buffer with it.
        m_connected = false;
        m_batch_carry.clear();
        return {};
    }
    return result.trimmed();
}

QString HukiimeInputContext::sendMessage(const QString &json)
{
    if (!m_connected && !connectSocket()) return {};

    QByteArray msg = json.toUtf8() + "\n";
    // MSG_NOSIGNAL: a dead daemon socket must return EPIPE, not raise
    // SIGPIPE and kill the host Qt application (B40 parity, daemon restart).
    if (::send(m_sockfd, msg.constData(), msg.size(), MSG_NOSIGNAL) < 0) {
        m_connected = false;
        m_batch_carry.clear(); // B54: dead socket — its carry bytes are gone too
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
    bool got_reply = false;
    for (int guard = 0; guard < 8; ++guard) {
        bool is_reply = false;
        const QString batch = readOneBatch(&is_reply);
        if (batch.isEmpty())
            break; // EOF / read error: readOneBatch already marked the socket dead
        if (!result.isEmpty()) result += "\n";
        result += batch;
        if (is_reply) {
            got_reply = true;
            break; // this was our reply — done
        }
    }
    if (!got_reply) {
        // B54: we never saw our reply (timeout/EOF above, or the 8-push guard
        // ran out). The socket may still hold it — leave it for the next
        // reader and its owner would be off by one forever. Mark the socket
        // dead: the next sendMessage reconnects and re-syncs cleanly.
        m_connected = false;
        m_batch_carry.clear();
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
        // B53: NOT a Qt::Popup. A Popup takes an X keyboard grab and
        // activates, which makes Qt drop the input-method focus object
        // (setFocusObject(nullptr) -> daemon Deactivate -> the composing
        // buffer is wiped). Shown per keystroke it broke every Chinese
        // composition. Qt::ToolTip + WA_ShowWithoutActivating stays
        // focus-neutral (same choice as fcitx5-qt's candidate window).
        m_candidate_window = new QWidget(nullptr,
            Qt::ToolTip | Qt::FramelessWindowHint | Qt::WindowStaysOnTopHint);
        m_candidate_window->setAttribute(Qt::WA_ShowWithoutActivating, true);
        m_candidate_window->setAttribute(Qt::WA_DeleteOnClose, false);
        m_candidate_window->setFocusPolicy(Qt::NoFocus);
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

// B50: decode the JSON string escapes serde_json produces (`\"`, `\\`, `\n`,
// `\uXXXX`, ...). Scanning to the next raw quote truncated the text at an
// escaped quote and left doubled backslashes — with the `'`/`"`/`\` Dayi
// selkeys the preedit/commit showed mangled text. Same fix as B49 in the
// GTK3 module and json_extract_str in the XIM server. pos is the first value
// char (right after `"key":"`); *next receives the index after the closing
// quote so list parsers can continue.
static QString json_extract_str(const QString &line, int pos, int *next = nullptr)
{
    QString out;
    for (int i = pos; i < line.length();) {
        const QChar c = line[i];
        if (c == '"') { if (next) *next = i + 1; return out; }
        if (c == '\\' && i + 1 < line.length()) {
            const QChar n = line[i + 1];
            switch (n.unicode()) {
            case '"':  out += '"';  i += 2; continue;
            case '\\': out += '\\'; i += 2; continue;
            case '/':  out += '/';  i += 2; continue;
            case 'n':  out += '\n'; i += 2; continue;
            case 'r':  out += '\r'; i += 2; continue;
            case 't':  out += '\t'; i += 2; continue;
            case 'b':  out += '\b'; i += 2; continue;
            case 'f':  out += '\f'; i += 2; continue;
            case 'u':
                if (i + 5 < line.length()) {
                    bool ok = false;
                    const uint cp = line.mid(i + 2, 4).toUInt(&ok, 16);
                    if (ok) { out += QChar(cp); i += 6; continue; }
                }
                break;
            default: break;
            }
        }
        out += c;
        i++;
    }
    if (next) *next = line.length();
    return out;
}

void HukiimeInputContext::handleResponse(const QString &json)
{
    if (json.isEmpty()) return;
    // B53: B45 hides the window on a preedit-only update, but a batch that
    // ALSO has show_candidates re-shows it right after — a hide/show cycle
    // per keystroke. Skip the hide when this same batch re-shows.
    const bool batch_shows_candidates = json.contains("\"type\":\"show_candidates\"");
    const QStringList lines = json.split('\n', Qt::SkipEmptyParts);
    for (const QString &line : lines) {
        if (line.contains("\"type\":\"commit\"")) {
            int start = line.indexOf("\"text\":\"");
            if (start >= 0) {
                QInputMethodEvent ev;
                ev.setCommitString(json_extract_str(line, start + 8));
                if (m_focusObject) QCoreApplication::sendEvent(m_focusObject, &ev);
                m_preedit.clear();
                m_composing = false;
            }
            hideCandidates();
        } else if (line.contains("\"type\":\"preedit\"")) {
            int start = line.indexOf("\"text\":\"");
            m_preedit = (start >= 0) ? json_extract_str(line, start + 8) : QString();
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
            // B45: a preedit-only update means this buffer has no candidates, so
            // a stale list must not stay on screen. A show_candidates later in
            // the same batch re-shows it (parity with Wayland/XIM/GTK3).
            // B53: skip the hide entirely when the batch re-shows (see above).
            if (!batch_shows_candidates) hideCandidates();
        } else if (line.contains("\"type\":\"reset\"")) {
            if (!m_preedit.isEmpty()) {
                QInputMethodEvent ev;
                if (m_focusObject) QCoreApplication::sendEvent(m_focusObject, &ev);
                m_preedit.clear();
            }
            m_composing = false;
            hideCandidates();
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
                        int next = i + 1;
                        cands.append(json_extract_str(line, next, &next));
                        i = next;
                    } else { i++; }
                }
            }
            if (!cands.isEmpty()) showCandidates(cands);
            else hideCandidates();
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
        } else {
            if (m_tap_pending) {
                m_tap_pending = false;
                m_shift_timer->stop();
                if (!m_sent_after_arm) {
                    // No other key in between → genuine lone tap → toggle mode
                    send_shift_sentinel();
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
