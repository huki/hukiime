// test_qt_unit — unit tests for the Qt6 IM module plugin (protocol/state layer).
//
// Like the XIM/GTK3 suites, the test TU includes the production source, so the
// file-static helpers are reachable and the private members are exposed with a
// test-only macro. No daemon and no display: the fake daemon is a socketpair
// and Qt runs on the offscreen platform (QT_QPA_PLATFORM=offscreen, set by the
// CMake test property).
//
// Covered: socketPath (honors XDG_RUNTIME_DIR — unlike the hardcoded C
// adapters), the B36 batch reader readOneBatch (reply marker judged from the
// FIRST complete line, marker split across two reads, EOF), the sendMessage
// push-then-reply loop, the handleResponse state mirror (B38/B39 composing
// flag, config selkeys — the Qt parser keeps the escaped "]" element, it never
// had XIM's B48), B50 (JSON escape decoding in commit/preedit/candidate
// text, parity with B49 in GTK3), the B33 vertical candidate list (offscreen
// QWidget), filterEvent routing (Ctrl+Space, Ctrl/Alt combos, PgUp/PgDn, the
// idle editing-key gate) and the B32 shift-tap state machine (release path,
// combo cancel, 350 ms timer fallback). B51: a read() that coalesced two
// batches used to discard the reply that followed the sentinel line —
// sendMessage then waited for a reply that had already arrived (the B46
// coalescing class on the Qt side).
//
// Build + run:  cmake --build build && ctest --test-dir build   (make test)

#include <QtTest>
#include <QDir>

#include <sys/socket.h>
#include <sys/un.h>
#include <poll.h>
#include <csignal>
#include <thread>
#include <chrono>

// Test-only: expose the class' private state (socket wiring, tap flags).
// The plugin itself is compiled inside this TU, so the class definition only
// ever needs one access layout here.
#define private public
#include "hukiime_input_context.h"
#include "hukiime_input_context.cpp"
#undef private

// ── fake daemon over a socketpair ─────────────────────────────────────────

// Wire ctx to one end; the test drives the peer end. Returns the peer fd.
static int link_to(HukiimeInputContext &ctx)
{
    int sv[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) != 0) qFatal("socketpair");
    ctx.m_sockfd = sv[0];
    ctx.m_connected = true;
    return sv[1];
}
static void feed(int fd, const char *s)
{
    const ssize_t len = (ssize_t)strlen(s);
    if (::send(fd, s, len, MSG_NOSIGNAL) != len) qFatal("feed");
}
static int pending(int fd)
{
    struct pollfd pfd = { .fd = fd, .events = POLLIN, .revents = 0 };
    return poll(&pfd, 1, 0);
}
// Read one newline-terminated line from the peer (test side, blocking).
static QString peer_read_line(int fd)
{
    QByteArray line;
    char ch;
    while (::read(fd, &ch, 1) == 1) {
        if (ch == '\n') break;
        line.append(ch);
    }
    return QString::fromUtf8(line);
}
// Pre-queue k empty reply batches so sendMessage's read phase returns at once.
static void queue_replies(int peer, int k)
{
    for (int i = 0; i < k; i++)
        feed(peer, "{\"type\":\"reply\"}\n{\"type\":\"none\"}\n");
}
// B54: fake daemon as a real AF_UNIX listener at socketPath() — used only by
// the reconnect tests, which need connectSocket() to actually connect.
static int make_listener(const QString &path)
{
    ::unlink(path.toLocal8Bit().constData());
    QDir().mkpath(path.left(path.lastIndexOf('/')));
    int lsock = ::socket(AF_UNIX, SOCK_STREAM, 0);
    struct sockaddr_un a{};
    a.sun_family = AF_UNIX;
    strncpy(a.sun_path, path.toLocal8Bit().constData(), sizeof(a.sun_path) - 1);
    if (::bind(lsock, (struct sockaddr*)&a, sizeof(a)) != 0) qFatal("bind");
    if (::listen(lsock, 1) != 0) qFatal("listen");
    return lsock;
}
static const QString kTestRuntime = "/tmp/qt6-test-runtime";
static const QString kTestSock    = kTestRuntime + "/hukiime.sock";

class HukiimeQtUnit : public QObject
{
    Q_OBJECT

private slots:

    // ── construction defaults ─────────────────────────────────────────────

    void defaults()
    {
        HukiimeInputContext ctx;
        // Initial selkeys mirror the XIM/GTK3 built-in Dayi defaults.
        QCOMPARE(ctx.m_selkeys, QByteArray("'[]-\\\"{}_ "));
        QVERIFY(ctx.m_space_is_index0);
        QVERIFY(!ctx.m_chinese_mode);
        QVERIFY(!ctx.m_composing);
        QVERIFY(ctx.isValid());
    }

    // ── socketPath ────────────────────────────────────────────────────────

    void socketPathEnv()
    {
        // Characterized: Qt6 honors XDG_RUNTIME_DIR (the C adapters hardcode
        // /run/user/<uid>; none of the three reads HUKIIME_SOCKET).
        const QByteArray saved = qgetenv("XDG_RUNTIME_DIR");
        qputenv("XDG_RUNTIME_DIR", "/tmp/qt6-test-runtime");
        QCOMPARE(::socketPath(), QString("/tmp/qt6-test-runtime/hukiime.sock"));
        qputenv("XDG_RUNTIME_DIR", "");
        QCOMPARE(::socketPath(), QString("/run/user/%1/hukiime.sock").arg(getuid()));
        qputenv("XDG_RUNTIME_DIR", saved);
    }

    // ── readOneBatch (B36 batch reader) ───────────────────────────────────

    void readReplyBatch()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        feed(peer, "{\"type\":\"reply\"}\n"
                   "{\"type\":\"mode_changed\",\"chinese\":true}\n"
                   "{\"type\":\"none\"}\n"
                   "{\"type\":\"mode_changed\",\"chinese\":false}\n"
                   "{\"type\":\"none\"}\n");
        bool is_reply = false;
        QString batch = ctx.readOneBatch(&is_reply);
        QVERIFY(is_reply);
        QVERIFY(batch.contains("mode_changed"));
        QVERIFY(!batch.contains("false")); // the batch ended at its own none
        // B51: one read() delivered BOTH batches. The tail must be carried,
        // not discarded: the next read returns the queued push (B46 class).
        batch = ctx.readOneBatch(&is_reply);
        QVERIFY(!is_reply);
        QVERIFY(batch.contains("false"));
        QCOMPARE(pending(ctx.m_sockfd), 0);
        ::close(peer);
    }

    void readPushBatch()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        feed(peer, "{\"type\":\"mode_changed\",\"chinese\":true}\n"
                   "{\"type\":\"none\"}\n");
        bool is_reply = true;
        const QString batch = ctx.readOneBatch(&is_reply);
        QVERIFY(!is_reply); // payload-first batch is a push, not our reply
        QVERIFY(batch.contains("mode_changed"));
        QCOMPARE(pending(ctx.m_sockfd), 0);
        ::close(peer);
    }

    void readSplitMarkerAcrossReads()
    {
        // B36 gotcha: the reply marker can arrive split across two recv()
        // chunks. Classification must wait for the FIRST COMPLETE LINE.
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        feed(peer, "{\"type\":\"re");
        std::thread delayed([peer] {
            std::this_thread::sleep_for(std::chrono::milliseconds(80));
            feed(peer, "ply\"}\n{\"type\":\"none\"}\n");
        });
        bool is_reply = false;
        const QString batch = ctx.readOneBatch(&is_reply);
        delayed.join();
        QVERIFY(is_reply);
        QVERIFY(batch.contains("\"type\":\"none\""));
        ::close(peer);
    }

    void readEofMidBatch()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        feed(peer, "{\"type\":\"reply\"}\n");
        ::close(peer); // daemon died mid-batch
        QVERIFY(ctx.readOneBatch(nullptr).isEmpty());
        QVERIFY(!ctx.m_connected);
    }

    // ── B54: connection lifecycle must never carry stale batch bytes ─────
    // The persistent "one key late" in long-running apps (Dolphin): a partial
    // batch or a lost reply shifts the request/reply pairing by one FOREVER —
    // every key shows the previous key's state. It survived daemon restarts
    // because m_batch_carry outlives the socket: the old code never cleared
    // it on (re)connect, never retried EINTR, and left the connection OPEN
    // after the SO_RCVTIMEO failsafe.

    void carryClearedOnNewConnection()
    {
        const QByteArray saved = qgetenv("XDG_RUNTIME_DIR");
        qputenv("XDG_RUNTIME_DIR", kTestRuntime.toUtf8());
        int lsock = make_listener(kTestSock);

        HukiimeInputContext ctx;
        ctx.m_sockfd = -1;
        ctx.m_connected = false;
        // A whole reply batch from the DEAD connection still sitting in carry.
        ctx.m_batch_carry =
            "{\"type\":\"reply\"}\n{\"type\":\"preedit\",\"text\":\"STALE\"}\n{\"type\":\"none\"}\n";
        QVERIFY(ctx.connectSocket());
        QVERIFY(ctx.m_batch_carry.isEmpty()); // B54: new socket = clean buffer
        int peer = ::accept(lsock, nullptr, nullptr);
        QVERIFY(peer >= 0);
        ::close(peer);
        ::close(lsock);
        ::unlink(kTestSock.toLocal8Bit().constData());
        qputenv("XDG_RUNTIME_DIR", saved);
    }

    void noStalePairingAfterReconnect()
    {
        // End-to-end pin of the user-visible symptom: after a reconnect the
        // first key must get the NEW daemon's reply, never the stale batch.
        const QByteArray saved = qgetenv("XDG_RUNTIME_DIR");
        qputenv("XDG_RUNTIME_DIR", kTestRuntime.toUtf8());
        int lsock = make_listener(kTestSock);

        HukiimeInputContext ctx;
        ctx.m_sockfd = -1;
        ctx.m_connected = false;
        ctx.m_batch_carry =
            "{\"type\":\"reply\"}\n{\"type\":\"preedit\",\"text\":\"STALE\"}\n{\"type\":\"none\"}\n";

        std::thread daemon_thread([&] {
            int p = ::accept(lsock, nullptr, nullptr);
            if (p < 0) return;
            peer_read_line(p); // the key_event request
            feed(p, "{\"type\":\"reply\"}\n"
                    "{\"type\":\"preedit\",\"text\":\"NEW\"}\n"
                    "{\"type\":\"none\"}\n");
            std::this_thread::sleep_for(std::chrono::milliseconds(50));
            ::close(p);
        });

        const QString resp =
            ctx.sendMessage("{\"type\":\"key_event\",\"key\":\"\\u0073\"}");
        daemon_thread.join();
        ::close(lsock);
        ::unlink(kTestSock.toLocal8Bit().constData());
        qputenv("XDG_RUNTIME_DIR", saved);

        QVERIFY(resp.contains("NEW"));
        QVERIFY(!resp.contains("STALE")); // no off-by-one from stale carry
    }

    void readErrorMarksConnectionDead()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        // Half a batch in carry + peer shut down: read fails (EOF).
        ctx.m_batch_carry = "{\"type\":\"mode_cha";
        ::shutdown(peer, SHUT_WR); // stream toward ctx ends: read gets EOF
        QVERIFY(ctx.readOneBatch(nullptr).isEmpty());
        // B54: the old code kept m_connected TRUE after a failsafe read error
        // — a later reply then became the NEXT key's reply (permanent
        // one-key lag). Any read failure must mark the connection dead.
        QVERIFY(!ctx.m_connected);
        QVERIFY(ctx.m_batch_carry.isEmpty());
        ::close(peer);
    }

    void eintrRetriesRead()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        struct sigaction old_sa{}, sa{};
        sa.sa_handler = [](int) {};
        sa.sa_flags = 0; // no SA_RESTART: read() must return EINTR
        sigaction(SIGUSR2, &sa, &old_sa);
        std::thread delayed([peer] {
            std::this_thread::sleep_for(std::chrono::milliseconds(120));
            ::kill(::getpid(), SIGUSR2); // interrupt the blocking read
            std::this_thread::sleep_for(std::chrono::milliseconds(80));
            feed(peer, "{\"type\":\"reply\"}\n{\"type\":\"none\"}\n");
        });
        bool is_reply = false;
        const QString batch = ctx.readOneBatch(&is_reply);
        delayed.join();
        sigaction(SIGUSR2, &old_sa, nullptr);
        // B54: EINTR is not an error — the partial batch stays intact and the
        // read is retried instead of dropping bytes and desyncing the stream.
        QVERIFY(is_reply);
        QVERIFY(ctx.m_connected);
        QVERIFY(batch.contains("\"type\":\"none\""));
        ::close(peer);
    }

    void guardExhaustionForcesReconnect()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        for (int i = 0; i < 9; i++) // more than the 8-batch push guard
            feed(peer, "{\"type\":\"mode_changed\",\"chinese\":false}\n{\"type\":\"none\"}\n");
        ctx.sendMessage("{\"type\":\"key_event\",\"key\":\"\\u0068\"}");
        // B54: never saw our reply — it may still sit on the socket, so the
        // connection is untrustworthy: force a fresh one on the next request.
        QVERIFY(!ctx.m_connected);
        QVERIFY(ctx.m_batch_carry.isEmpty());
        ::close(peer);
    }

    // ── sendMessage push-then-reply loop ──────────────────────────────────

    void sendPushThenReply()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        feed(peer, "{\"type\":\"mode_changed\",\"chinese\":true}\n{\"type\":\"none\"}\n"
                   "{\"type\":\"reply\"}\n"
                   "{\"type\":\"config\",\"selkeys\":[\"'\"],\"space_is_index0\":true}\n"
                   "{\"type\":\"none\"}\n");
        const QString resp = ctx.sendMessage("{\"type\":\"key_event\",\"key\":\"\\u0068\"}");
        // The request reached the daemon...
        QCOMPARE(peer_read_line(peer), QString("{\"type\":\"key_event\",\"key\":\"\\u0068\"}"));
        // ...and the answer is the reply batch: the push that stood in FRONT
        // of it was applied too, never mistaken for the reply (B36).
        QVERIFY(resp.contains("mode_changed"));
        QVERIFY(resp.contains("\"type\":\"reply\""));
        ctx.handleResponse(resp);
        QVERIFY(ctx.m_chinese_mode);
        QCOMPARE(ctx.m_selkeys, QByteArray("'"));
        QCOMPARE(pending(ctx.m_sockfd), 0);
        ::close(peer);
    }

    // ── handleResponse state mirror ───────────────────────────────────────

    void handlePreeditCommitReset()
    {
        HukiimeInputContext ctx;

        ctx.handleResponse("{\"type\":\"preedit\",\"text\":\"\xE4\xB8\xAD\xE6\x96\x87\"}");
        QCOMPARE(ctx.m_preedit, QString("中文"));
        QVERIFY(ctx.m_composing);

        // B38/B39 parity: commit must clear the composing mirror and hide the
        // window; the idle editing-key gate depends on the flag.
        ctx.handleResponse("{\"type\":\"commit\",\"text\":\"a\"}");
        QVERIFY(ctx.m_preedit.isEmpty());
        QVERIFY(!ctx.m_composing);

        ctx.handleResponse("{\"type\":\"preedit\",\"text\":\"x\"}");
        QVERIFY(ctx.m_composing);
        ctx.handleResponse("{\"type\":\"reset\"}");
        QVERIFY(!ctx.m_composing);
        QVERIFY(ctx.m_preedit.isEmpty());
    }

    void handleModeAndConfig()
    {
        HukiimeInputContext ctx;
        ctx.handleResponse("{\"type\":\"mode_changed\",\"chinese\":true}");
        QVERIFY(ctx.m_chinese_mode);
        ctx.handleResponse("{\"type\":\"mode_changed\",\"chinese\":false}");
        QVERIFY(!ctx.m_chinese_mode);

        // Includes the "]" selkey and the escaped backslash + quote selkeys:
        // the Qt parser must keep all nine (no B48 in this parser).
        ctx.handleResponse(
            "{\"type\":\"config\","
            "\"selkeys\":[\"'\", \"[\", \"]\", \"-\", \"\\\\\", \"\\\"\", \"{\", \"}\", \"_\"],"
            "\"space_is_index0\":true}");
        QCOMPARE(ctx.m_selkeys, QByteArray("'[]-\\\"{}_"));
        QVERIFY(ctx.m_space_is_index0);

        ctx.handleResponse("{\"type\":\"config\",\"selkeys\":[],\"space_is_index0\":false}");
        QVERIFY(ctx.m_selkeys.isEmpty());
        QVERIFY(!ctx.m_space_is_index0);
    }

    void handleB50JsonEscapes()
    {
        // B50: serde_json escapes '"' and '\\' in every text value. The old
        // scan-to-next-quote truncated at the escaped quote and left doubled
        // backslashes (the '\' and '"' selkeys showed mangled preedit/commit).
        // Parity with the B49 fix in the GTK3 module.
        HukiimeInputContext ctx;

        ctx.handleResponse("{\"type\":\"preedit\",\"text\":\"=\\\\\"}");
        QCOMPARE(ctx.m_preedit, QString("=\\")); // one backslash, not two

        ctx.handleResponse("{\"type\":\"preedit\",\"text\":\"x\\\"\"}");
        QCOMPARE(ctx.m_preedit, QString("x\""));

        // Commit path: the mirror (preedit cleared) must still work when the
        // text carries an escaped quote.
        ctx.handleResponse("{\"type\":\"commit\",\"text\":\"\\\"\"}");
        QVERIFY(ctx.m_preedit.isEmpty());
        QVERIFY(!ctx.m_composing);
    }

    // ── candidate window (B33 vertical list, offscreen) ───────────────────

    void candidateWindowShowHide()
    {
        HukiimeInputContext ctx;
        ctx.handleResponse("{\"type\":\"show_candidates\",\"candidates\":[\"\xE4\xB8\xAD\xE6\x96\x87\",\"b\",\"c\"]}");
        QVERIFY(ctx.m_candidate_window != nullptr);
        QCOMPARE(ctx.m_candidate_layout->count(), 3); // one row per candidate
        QVERIFY(!ctx.m_candidate_window->isHidden());

        // B45 parity: an empty page must hide, not keep a stale list.
        ctx.handleResponse("{\"type\":\"show_candidates\",\"candidates\":[]}");
        QVERIFY(ctx.m_candidate_window->isHidden());

        // More than one page worth of rows is capped at 10.
        ctx.handleResponse("{\"type\":\"show_candidates\",\"candidates\":[\"1\",\"2\",\"3\",\"4\",\"5\",\"6\",\"7\",\"8\",\"9\",\"10\",\"11\"]}");
        QCOMPARE(ctx.m_candidate_layout->count(), 10);

        ctx.handleResponse("{\"type\":\"reset\"}"); // reset hides too
        QVERIFY(ctx.m_candidate_window->isHidden());
    }

    void candidateWindowB53NoFocusSteal()
    {
        // B53: the window must never take X keyboard focus. The old Qt::Popup
        // type activates and grabs: Qt then dropped the IM focus object
        // (setFocusObject(nullptr) -> "deactivate" -> the daemon wipes the
        // composing buffer) on every keystroke that re-showed the window, so
        // each Chinese character restarted from an empty buffer.
        HukiimeInputContext ctx;
        ctx.handleResponse("{\"type\":\"show_candidates\",\"candidates\":[\"a\",\"b\"]}");
        QVERIFY(ctx.m_candidate_window != nullptr);
        QCOMPARE(int(ctx.m_candidate_window->windowType()), int(Qt::ToolTip));
        QVERIFY(ctx.m_candidate_window->testAttribute(Qt::WA_ShowWithoutActivating));
        QCOMPARE(int(ctx.m_candidate_window->focusPolicy()), int(Qt::NoFocus));
    }

    void preeditBatchNoHideShowCycle()
    {
        // B53: a batch with preedit + show_candidates must not hide-then-show
        // (the per-keystroke cycle that made the focus churn visible).
        // B45 still holds: a preedit-only batch hides the stale list.
        HukiimeInputContext ctx;
        ctx.handleResponse("{\"type\":\"show_candidates\",\"candidates\":[\"x\"]}");
        QVERIFY(!ctx.m_candidate_window->isHidden());
        ctx.handleResponse("{\"type\":\"preedit\",\"text\":\"q\"}\n"
                           "{\"type\":\"show_candidates\",\"candidates\":[\"y\"]}");
        QVERIFY(!ctx.m_candidate_window->isHidden());
        ctx.handleResponse("{\"type\":\"preedit\",\"text\":\"q\"}");
        QVERIFY(ctx.m_candidate_window->isHidden());
    }

    void deleteSurroundingNoFocus()
    {
        // No focus object: emission is skipped; must not crash.
        HukiimeInputContext ctx;
        ctx.handleResponse("{\"type\":\"delete_surrounding\",\"offset\":-3,\"nchars\":1}");
    }

    // ── setFocusObject activate/deactivate wiring ─────────────────────────

    void focusActivateDeactivate()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        queue_replies(peer, 2);
        QObject focus;
        ctx.setFocusObject(&focus);
        QCOMPARE(peer_read_line(peer), QString("{\"type\":\"activate\"}"));
        ctx.setFocusObject(nullptr);
        QCOMPARE(peer_read_line(peer), QString("{\"type\":\"deactivate\"}"));
        QCOMPARE(pending(ctx.m_sockfd), 0);
        ::close(peer);
    }

    // ── filterEvent routing ───────────────────────────────────────────────

    void filterPrintableSendsKeyEvent()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        queue_replies(peer, 2);

        QKeyEvent h(QEvent::KeyPress, Qt::Key_H, Qt::NoModifier, "h");
        QVERIFY(ctx.filterEvent(&h));
        QString line = peer_read_line(peer);
        QVERIFY(line.contains("\"key_event\""));
        QVERIFY(line.contains("\\u0068"));

        // Shift+A: keyval is the uppercase letter; the shift flag rides along.
        QKeyEvent A(QEvent::KeyPress, Qt::Key_A, Qt::ShiftModifier, "A");
        QVERIFY(ctx.filterEvent(&A));
        line = peer_read_line(peer);
        QVERIFY(line.contains("\\u0041"));
        QVERIFY(line.contains("\"shift\":true"));
        ::close(peer);
    }

    void filterCtrlSpaceToggles()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        queue_replies(peer, 2);

        QKeyEvent sp1(QEvent::KeyPress, Qt::Key_Space, Qt::ControlModifier);
        QVERIFY(ctx.filterEvent(&sp1));
        QVERIFY(ctx.m_chinese_mode);
        QString line = peer_read_line(peer);
        QVERIFY(line.contains("\"set_chinese_mode\""));
        QVERIFY(line.contains("\"chinese\":true"));

        QKeyEvent sp2(QEvent::KeyPress, Qt::Key_Space, Qt::ControlModifier);
        QVERIFY(ctx.filterEvent(&sp2));
        QVERIFY(!ctx.m_chinese_mode);
        line = peer_read_line(peer);
        QVERIFY(line.contains("\"chinese\":false"));

        // Any other Ctrl/Alt combo passes through to the app: not consumed.
        QKeyEvent ctrlC(QEvent::KeyPress, Qt::Key_C, Qt::ControlModifier, "c");
        QVERIFY(!ctx.filterEvent(&ctrlC));
        QCOMPARE(pending(ctx.m_sockfd), 0);
        ::close(peer);
    }

    void filterIdleEditingKeysPassThrough()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        // Not composing: BS/Enter/ESC/Del go straight to the app (B38 gate).
        const int keys[] = { Qt::Key_Backspace, Qt::Key_Return, Qt::Key_Escape, Qt::Key_Delete };
        for (int k : keys) {
            QKeyEvent ev(QEvent::KeyPress, k, Qt::NoModifier);
            QVERIFY(!ctx.filterEvent(&ev));
        }
        QCOMPARE(pending(ctx.m_sockfd), 0);

        // While composing, Backspace goes to the daemon instead.
        ctx.m_composing = true;
        queue_replies(peer, 1);
        QKeyEvent bs(QEvent::KeyPress, Qt::Key_Backspace, Qt::NoModifier);
        QVERIFY(ctx.filterEvent(&bs));
        QVERIFY(peer_read_line(peer).contains("\\u0008"));
        ::close(peer);
    }

    void filterPageKeys()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        queue_replies(peer, 2);
        QKeyEvent pgup(QEvent::KeyPress, Qt::Key_PageUp, Qt::NoModifier);
        QVERIFY(ctx.filterEvent(&pgup));
        QVERIFY(peer_read_line(peer).contains("\"page_up\""));
        QKeyEvent pgdn(QEvent::KeyPress, Qt::Key_PageDown, Qt::NoModifier);
        QVERIFY(ctx.filterEvent(&pgdn));
        QVERIFY(peer_read_line(peer).contains("\"page_down\""));
        ::close(peer);
    }

    // ── B32 shift-tap state machine ───────────────────────────────────────

    void shiftTapSentinel()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);

        // Press: arms the 350 ms timer, forwarded to the app (false).
        QKeyEvent press(QEvent::KeyPress, Qt::Key_Shift, Qt::NoModifier);
        QVERIFY(!ctx.filterEvent(&press));
        QVERIFY(ctx.m_tap_pending);
        QVERIFY(ctx.m_shift_timer->isActive());
        QCOMPARE(pending(ctx.m_sockfd), 0);

        // Release with nothing pressed between: NUL sentinel to the daemon.
        queue_replies(peer, 1);
        QKeyEvent release(QEvent::KeyRelease, Qt::Key_Shift, Qt::NoModifier);
        QVERIFY(ctx.filterEvent(&release));
        QVERIFY(!ctx.m_tap_pending);
        QString line = peer_read_line(peer);
        QVERIFY(line.contains("\\u0000"));
        QVERIFY(line.contains("\"shift\":true"));
        ::close(peer);
    }

    void shiftComboNoSentinel()
    {
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        queue_replies(peer, 1); // reply for the 'a' key_event

        QKeyEvent press(QEvent::KeyPress, Qt::Key_Shift, Qt::NoModifier);
        QVERIFY(!ctx.filterEvent(&press));
        QKeyEvent a(QEvent::KeyPress, Qt::Key_A, Qt::NoModifier, "a");
        QVERIFY(ctx.filterEvent(&a)); // the letter goes to the daemon
        QVERIFY(peer_read_line(peer).contains("\\u0061"));
        QVERIFY(ctx.m_sent_after_arm);
        QVERIFY(!ctx.m_shift_timer->isActive()); // combo cancels the fallback

        // The later Shift release is the combo tail: consumed, NO sentinel.
        QKeyEvent release(QEvent::KeyRelease, Qt::Key_Shift, Qt::NoModifier);
        QVERIFY(ctx.filterEvent(&release));
        QCOMPARE(pending(ctx.m_sockfd), 0);
        ::close(peer);
    }

    void shiftTimerFallback()
    {
        // The "first Shift after focus" case (KI-5): the release event never
        // arrives; the 350 ms timer must fire the toggle through the event loop.
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        queue_replies(peer, 1);

        QKeyEvent press(QEvent::KeyPress, Qt::Key_Shift, Qt::NoModifier);
        QVERIFY(!ctx.filterEvent(&press));
        QTest::qWait(500); // let the single-shot timer time out

        QVERIFY(!ctx.m_tap_pending);
        QVERIFY(peer_read_line(peer).contains("\\u0000"));
        ::close(peer);
    }

    void shiftTimerNoSentinelAfterCombo()
    {
        // Combo armed the timer; even a (late) timer fire must not toggle.
        HukiimeInputContext ctx;
        int peer = link_to(ctx);
        queue_replies(peer, 1);

        QKeyEvent press(QEvent::KeyPress, Qt::Key_Shift, Qt::NoModifier);
        QVERIFY(!ctx.filterEvent(&press));
        QKeyEvent a(QEvent::KeyPress, Qt::Key_A, Qt::NoModifier, "a");
        QVERIFY(ctx.filterEvent(&a));
        peer_read_line(peer);

        ctx.on_shift_timer(); // direct fallback fire: guard must block
        QCOMPARE(pending(ctx.m_sockfd), 0);
        ::close(peer);
    }
};

QTEST_MAIN(HukiimeQtUnit)

#include "test_qt_unit.moc"
