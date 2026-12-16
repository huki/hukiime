// test_xim_unit — unit tests for im-hukiime-xim.c (protocol/state layer).
//
// The adapter is one .c with a real main(); this test TU re-includes the
// source with `main` renamed, so every static function and file-scope
// variable becomes directly visible. The imdkit/Xlib calls are only reached
// through paths that stay NULL-safe: g_focused_ic = NULL (no client) and
// g_xdisp = NULL (no Xlib connection), which every handler guards.
//
// Covered: key tables, cand_selkey_for label math, read_line boundaries,
// json_extract_str escapes, the config/mode/preedit/reset/commit state
// transitions, the show_candidates array parser, wire_encode, and the B36
// batch reader read_and_apply_reply over a socketpair.
//
// Build + run:  make test        (no X display and no daemon needed)

#include <poll.h>
#include <assert.h>
#include <stdio.h>

#define main xim_main_unused // pull the adapter in without an entry-point clash
#include "im-hukiime-xim.c"
#undef main

static int g_pass = 0;
#define RUN(fn)                     \
    do {                            \
        fn();                       \
        printf("ok   %s\n", #fn);   \
        g_pass++;                   \
    } while (0)

// A ctx wired to one end of a socketpair; the test drives the peer end.
typedef struct {
    XimCtx ctx;
    int peer;
} TestLink;

static void link_setup(TestLink *t) {
    int sv[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    memset(&t->ctx, 0, sizeof(t->ctx));
    t->ctx.sockfd = sv[0];
    t->ctx.connected = true;
    t->peer = sv[1];
}
static void link_free(TestLink *t) {
    close(t->ctx.sockfd);
    close(t->peer);
}
static void feed(int fd, const char *s) {
    ssize_t n = write(fd, s, strlen(s));
    assert(n == (ssize_t)strlen(s));
}
static int pending(int fd) {
    struct pollfd pfd = { .fd = fd, .events = POLLIN, .revents = 0 };
    return poll(&pfd, 1, 0);
}

// ── key tables (init_key_tables + key_to_char) ─────────────────────────────

static void test_key_tables_letters_symbols(void) {
    init_key_tables();
    // X keycode = evdev + 8. Letters plain + shifted.
    assert(key_to_char(43, 0) == 'h'); assert(key_to_char(43, 1) == 'H');
    assert(key_to_char(38, 0) == 'a'); assert(key_to_char(38, 1) == 'A');
    // mode key '=' (evdev 13) and its shift layer '+'
    assert(key_to_char(21, 0) == '='); assert(key_to_char(21, 1) == '+');
    // selkey row: ' is evdev 40 -> X 48; [ is evdev 26 -> X 34
    assert(key_to_char(48, 0) == '\''); assert(key_to_char(48, 1) == '"');
    assert(key_to_char(34, 0) == '[');  assert(key_to_char(34, 1) == '{');
    assert(key_to_char(10, 0) == '1');  assert(key_to_char(10, 1) == '!');
}

static void test_key_tables_control_keys(void) {
    init_key_tables();
    assert(key_to_char(22, 0) == '\x08'); // BackSpace
    assert(key_to_char(36, 0) == '\n');   // Return
    assert(key_to_char(65, 0) == ' ');    // Space
    assert(key_to_char(119, 0) == '\x7f');// Delete
    assert(key_to_char(9, 0) == '\x1b');  // Escape
    // Shift layers stay empty for control keys (only plain is mapped).
    assert(key_to_char(22, 1) == 0);
}

static void test_key_tables_unmapped_zero(void) {
    init_key_tables();
    assert(key_to_char(0, 0) == 0);       // unmapped
    assert(key_to_char(200, 0) == 0);     // beyond the table guard
    assert(key_to_char(KC_TABLE_SIZE, 0) == 0);
}

// ── candidate window selkey labels ─────────────────────────────────────────

static void test_cand_selkey_for_labels(void) {
    XimCtx ctx;
    memset(&ctx, 0, sizeof(ctx));
    strcpy(ctx.selkeys, "'[]-");
    ctx.space_is_index0 = true;
    assert(strcmp(cand_selkey_for(&ctx, 0), "\xe2\x90\xa3") == 0); // ␣ slot 0
    assert(strcmp(cand_selkey_for(&ctx, 1), "'") == 0);
    assert(strcmp(cand_selkey_for(&ctx, 2), "[") == 0);
    assert(strcmp(cand_selkey_for(&ctx, 4), "-") == 0);
    assert(strcmp(cand_selkey_for(&ctx, 5), " ") == 0);            // no 5th selkey
    ctx.space_is_index0 = false;
    assert(strcmp(cand_selkey_for(&ctx, 0), "'") == 0);            // no ␣ slot
    assert(strcmp(cand_selkey_for(&ctx, 4), " ") == 0);
}

// ── read_line ──────────────────────────────────────────────────────────────

static void test_read_line_basic(void) {
    TestLink t; link_setup(&t);
    feed(t.peer, "hello\nworld\n");
    char buf[16];
    assert(read_line(t.ctx.sockfd, buf, sizeof(buf)) == 5);
    assert(strcmp(buf, "hello") == 0);
    assert(read_line(t.ctx.sockfd, buf, sizeof(buf)) == 5);
    assert(strcmp(buf, "world") == 0);
    link_free(&t);
}

static void test_read_line_eof_quirks(void) {
    TestLink t; link_setup(&t);
    feed(t.peer, "abc");            // no trailing newline
    close(t.peer); t.peer = -1;
    char buf[16];
    // Partial last line: returns the bytes it had when EOF arrived.
    assert(read_line(t.ctx.sockfd, buf, sizeof(buf)) == 3);
    assert(strcmp(buf, "abc") == 0);
    // Clean EOF returns 0; an EMPTY line also returns 0 (the caller treats
    // both as "stop" — the daemon never emits blank lines). Characterized.
    assert(read_line(t.ctx.sockfd, buf, sizeof(buf)) == 0);

    TestLink t2; link_setup(&t2);
    feed(t2.peer, "\nx\n");
    assert(read_line(t2.ctx.sockfd, buf, sizeof(buf)) == 0); // empty line == 0
    assert(read_line(t2.ctx.sockfd, buf, sizeof(buf)) == 1);
    assert(strcmp(buf, "x") == 0);
    link_free(&t2);
}

static void test_read_line_truncation_leaves_remainder(void) {
    TestLink t; link_setup(&t);
    feed(t.peer, "abcdefgh\nXY\n");
    char buf[8]; // holds 7 chars + NUL
    assert(read_line(t.ctx.sockfd, buf, sizeof(buf)) == 7);
    assert(strcmp(buf, "abcdefg") == 0);
    // The rest of the over-long line stays on the fd (a JSON line longer than
    // the buffer splits across reads; 2048-byte lines make this unreachable
    // in practice, but the boundary is pinned here).
    assert(read_line(t.ctx.sockfd, buf, sizeof(buf)) == 1);
    assert(strcmp(buf, "h") == 0);
    assert(read_line(t.ctx.sockfd, buf, sizeof(buf)) == 2);
    assert(strcmp(buf, "XY") == 0);
    link_free(&t);
}

// ── json_extract_str ───────────────────────────────────────────────────────

static void test_json_extract_plain_and_escapes(void) {
    char out[64];
    assert(json_extract_str("{\"type\":\"commit\",\"text\":\"hi\"}", "\"text\"", out, sizeof(out)) == 0);
    assert(strcmp(out, "hi") == 0);
    // \" \\ \n \t escapes
    assert(json_extract_str("{\"text\":\"a\\\"b\\\\c\\nd\\te\"}", "\"text\"", out, sizeof(out)) == 0);
    assert(strcmp(out, "a\"b\\c\nd\te") == 0);
}

static void test_json_extract_unicode(void) {
    char out[64];
    // BMP \uXXXX → hand-rolled UTF-8 (1/2/3-byte forms).
    assert(json_extract_str("{\"text\":\"A\\u00e9\\u4e2d\"}", "\"text\"", out, sizeof(out)) == 0);
    assert(strcmp(out, "A\xC3\xA9\xE4\xB8\xAD") == 0); // A é 中
    // Output buffer truncation stays NUL-terminated and reports success.
    char tiny[4];
    assert(json_extract_str("{\"text\":\"abcdef\"}", "\"text\"", tiny, sizeof(tiny)) == 0);
    assert(strcmp(tiny, "abc") == 0);
}

static void test_json_extract_misses(void) {
    char out[16];
    assert(json_extract_str("{\"type\":\"none\"}", "\"text\"", out, sizeof(out)) == -1);
    // Key with a non-string value and NO later string at all -> miss.
    assert(json_extract_str("{\"text\":42}", "\"text\"", out, sizeof(out)) == -1);
    // Characterized leniency: the scanner skips to the NEXT quote, so a
    // non-string value followed by some other string key returns THAT string.
    // The daemon always emits string values for the keys read here, so this
    // input never occurs on the wire; pinned so a future parser change is loud.
    assert(json_extract_str("{\"text\":42, \"z\":\"y\"}", "\"text\"", out, sizeof(out)) == 0);
    assert(strcmp(out, "z") == 0);
}

// ── ctx_handle_response state transitions (ic NULL = no client attached) ───

static void test_handle_mode_preedit_reset_commit(void) {
    TestLink t; link_setup(&t);
    XimCtx *c = &t.ctx;

    ctx_handle_response(c, "{\"type\":\"mode_changed\",\"chinese\":true}");
    assert(c->chinese_mode == true);
    ctx_handle_response(c, "{\"type\":\"mode_changed\",\"chinese\":false}");
    assert(c->chinese_mode == false);

    ctx_handle_response(c, "{\"type\":\"preedit\",\"text\":\"\\u4e2d\\u6587\"}");
    assert(c->preedit && strcmp(c->preedit, "\xe4\xb8\xad\xe6\x96\x87") == 0);
    assert(c->composing == true);

    ctx_handle_response(c, "{\"type\":\"reset\"}");
    assert(c->preedit == NULL && c->composing == false);

    ctx_handle_response(c, "{\"type\":\"preedit\",\"text\":\"x\"}");
    assert(c->composing == true);
    ctx_handle_response(c, "{\"type\":\"commit\",\"text\":\"a\"}");
    // B38 parity: commit clears the composing mirror even with no IC.
    assert(c->preedit == NULL && c->composing == false);
    link_free(&t);
}

static void test_handle_config_selkeys(void) {
    TestLink t; link_setup(&t);
    XimCtx *c = &t.ctx;
    // Wire text contains JSON-escaped \\ and \" for the backslash/quote selkeys.
    ctx_handle_response(c,
        "{\"type\":\"config\","
        "\"selkeys\":[\"'\", \"[\", \"]\", \"-\", \"\\\\\", \"\\\"\", \"{\", \"}\", \"_\"],"
        "\"space_is_index0\":true}");
    assert(strcmp(c->selkeys, "'[]-\\\"{}_") == 0);
    assert(c->space_is_index0 == true);

    ctx_handle_response(c, "{\"type\":\"config\",\"selkeys\":[],\"space_is_index0\":false}");
    assert(c->selkeys[0] == '\0');
    assert(c->space_is_index0 == false);
    link_free(&t);
}

static void test_handle_show_candidates(void) {
    TestLink t; link_setup(&t);
    XimCtx *c = &t.ctx;
    // \uXXXX-decoded and raw UTF-8 candidates both parse; g_xdisp == NULL so
    // the window path is skipped and only the ctx->cands fill is observable.
    ctx_handle_response(c,
        "{\"type\":\"show_candidates\",\"candidates\":[\"\xe4\xb8\xad\", \"\\u6587\"]}");
    assert(strcmp(c->cands[0], "\xe4\xb8\xad") == 0); // 中
    assert(strcmp(c->cands[1], "\xe6\x96\x87") == 0); // 文
    assert(c->cands[2][0] == '\0');

    // More than CAND_MAX entries: parse stops at CAND_MAX.
    char big[512] = "{\"type\":\"show_candidates\",\"candidates\":[";
    for (int i = 0; i < CAND_MAX + 1; i++) {
        strcat(big, "\"c");
        char num[8];
        snprintf(num, sizeof(num), "%d\"", i);
        strcat(big, num);
        if (i < CAND_MAX) strcat(big, ", ");
    }
    strcat(big, "]}");
    ctx_handle_response(c, big);
    assert(strcmp(c->cands[0], "c0") == 0);
    assert(strcmp(c->cands[CAND_MAX - 1], "c9") == 0);
    link_free(&t);
}

// ── wire_encode ────────────────────────────────────────────────────────────

static void test_wire_encode(void) {
    size_t n = 99;
    assert(wire_encode(NULL, &n) == NULL && n == 0);

    g_chosen_im_enc = 0; // UTF8_STRING: bytes pass through, no copy
    const char *s = "\xe4\xb8\xad";
    n = 0;
    assert(wire_encode(s, &n) == s && n == 3);

    // COMPOUND_TEXT: converter output or raw fallback — ASCII must survive
    // either way (XLC locale availability varies).
    g_chosen_im_enc = 1;
    char *enc = wire_encode("hi", &n);
    assert(enc && n >= 2 && memcmp(enc, "hi", 2) == 0);
    if (enc != (char *)"hi") free(enc);
    g_chosen_im_enc = 0;
}

// ── read_and_apply_reply (B36 batch reader) ────────────────────────────────

static void test_reply_batch_applied_then_stop(void) {
    TestLink t; link_setup(&t);
    // [reply, mode_changed(true), none] then an extra push after the batch:
    // the reader must apply the batch and STOP, leaving the push unread.
    feed(t.peer,
         "{\"type\":\"reply\"}\n"
         "{\"type\":\"mode_changed\",\"chinese\":true}\n"
         "{\"type\":\"none\"}\n"
         "{\"type\":\"mode_changed\",\"chinese\":false}\n");
    read_and_apply_reply(&t.ctx);
    assert(t.ctx.chinese_mode == true);
    assert(pending(t.ctx.sockfd) == 1); // the trailing push is still queued
    link_free(&t);
}

static void test_push_batch_applied_then_waits_for_reply(void) {
    TestLink t; link_setup(&t);
    // push [mode, none] + reply [reply, config, none]: both applied, and the
    // reader consumed EXACTLY the two batches (nothing left on the fd).
    feed(t.peer,
         "{\"type\":\"mode_changed\",\"chinese\":true}\n"
         "{\"type\":\"none\"}\n"
         "{\"type\":\"reply\"}\n"
         "{\"type\":\"config\",\"selkeys\":[\"'\"],\"space_is_index0\":true}\n"
         "{\"type\":\"none\"}\n");
    read_and_apply_reply(&t.ctx);
    assert(t.ctx.chinese_mode == true);          // push applied inline
    assert(strcmp(t.ctx.selkeys, "'") == 0);     // reply payload applied
    assert(t.ctx.space_is_index0 == true);
    assert(pending(t.ctx.sockfd) == 0);          // stopped at the reply's none
    link_free(&t);
}

static void test_batch_reader_survives_eof_midbatch(void) {
    TestLink t; link_setup(&t);
    feed(t.peer, "{\"type\":\"reply\"}\n");
    close(t.peer); t.peer = -1;
    read_and_apply_reply(&t.ctx); // must return, not hang
    link_free(&t);
}

// ── route_press request wiring (ic NULL → forwards are no-ops) ─────────────

static void test_route_shift_arms_toggle_only(void) {
    TestLink t; link_setup(&t);
    xcb_key_press_event_t ev = { .detail = XK_SHIFTL, .state = 0 };
    route_press(&t.ctx, NULL, &ev);
    assert(t.ctx.shift_pending == true);
    assert(pending(t.peer) == 0); // nothing goes to the daemon
    link_free(&t);
}

static void test_route_special_keys_forward_when_idle(void) {
    TestLink t; link_setup(&t);
    // Not composing → BS/Space/Del/Return/ESC go back to the app (ic NULL:
    // the forward is a no-op), NOT to the daemon.
    xcb_key_press_event_t ev = { .detail = XK_BACKSPACE, .state = 0 };
    t.ctx.chinese_mode = true;
    route_press(&t.ctx, NULL, &ev);
    ev.detail = XK_SPACE;
    route_press(&t.ctx, NULL, &ev);
    assert(pending(t.peer) == 0);
    link_free(&t);
}

static void test_route_keys_send_requests(void) {
    TestLink t; link_setup(&t);
    // Pre-queue the B36 reply batch so ctx_send's read phase returns at once.
    feed(t.peer, "{\"type\":\"reply\"}\n{\"type\":\"none\"}\n"
                 "{\"type\":\"reply\"}\n{\"type\":\"none\"}\n"
                 "{\"type\":\"reply\"}\n{\"type\":\"none\"}\n");

    // PgUp → page_up request.
    xcb_key_press_event_t ev = { .detail = XK_PGUP, .state = 0 };
    route_press(&t.ctx, NULL, &ev);
    char buf[256];
    assert(read_line(t.peer, buf, sizeof(buf)) > 0);
    assert(strstr(buf, "\"page_up\"") != NULL);

    // Printable 'h' with no mods → key_event with "key":"h".
    ev.detail = 43;
    route_press(&t.ctx, NULL, &ev);
    assert(read_line(t.peer, buf, sizeof(buf)) > 0);
    assert(strstr(buf, "\"key_event\"") && strstr(buf, "\"key\":\"h\""));
    assert(t.ctx.shift_pending == false); // any printable key clears the arm

    // Ctrl+Space → set_chinese_mode with the toggled value.
    ev.detail = XK_SPACE; ev.state = XCB_MOD_MASK_CONTROL;
    route_press(&t.ctx, NULL, &ev);
    assert(read_line(t.peer, buf, sizeof(buf)) > 0);
    assert(strstr(buf, "\"set_chinese_mode\"") && strstr(buf, "\"chinese\":true"));

    // Any other Ctrl/Alt combo → forwarded to the app, nothing to the daemon.
    ev.detail = 46; ev.state = XCB_MOD_MASK_CONTROL; // Ctrl+C
    route_press(&t.ctx, NULL, &ev);
    assert(pending(t.peer) == 0);
    link_free(&t);
}

int main(void) {
    RUN(test_key_tables_letters_symbols);
    RUN(test_key_tables_control_keys);
    RUN(test_key_tables_unmapped_zero);
    RUN(test_cand_selkey_for_labels);
    RUN(test_read_line_basic);
    RUN(test_read_line_eof_quirks);
    RUN(test_read_line_truncation_leaves_remainder);
    RUN(test_json_extract_plain_and_escapes);
    RUN(test_json_extract_unicode);
    RUN(test_json_extract_misses);
    RUN(test_handle_mode_preedit_reset_commit);
    RUN(test_handle_config_selkeys);
    RUN(test_handle_show_candidates);
    RUN(test_wire_encode);
    RUN(test_reply_batch_applied_then_stop);
    RUN(test_push_batch_applied_then_waits_for_reply);
    RUN(test_batch_reader_survives_eof_midbatch);
    RUN(test_route_shift_arms_toggle_only);
    RUN(test_route_special_keys_forward_when_idle);
    RUN(test_route_keys_send_requests);
    printf("\n%d tests passed\n", g_pass);
    return 0;
}
