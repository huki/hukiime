// hukiime-xim — XIM server adapter for X11/XWayland apps, bridging to hukiimed.
//
// v2 (Task 4): the M1 PoC's hardcoded commit is replaced with the real daemon
// socket bridge. Each XIM input context owns its own socket fd + state (mirrors
// the GTK3 adapter). Routing mirrors GTK3's filter_keypress:
//   Ctrl+Space                    -> set_chinese_mode toggle (consumed)
//   Ctrl/Alt combos               -> forwarded to the app
//   Shift (lone tap)              -> mode toggle via NUL sentinel (consumed)
//   Shift + printable             -> daemon (literal commit in EN; engine in ZH)
//   printable char (no mods)      -> daemon
//   special keys (BS/Enter/ESC/   -> daemon only while composing; else forward
//    Del/Space)
//   unmapped keys                 -> forwarded to the app
//
// Wire protocol = B36 reply-marker batch (see GTK3 read_and_apply_reply).
//
// Build: make
// Run:   DISPLAY=:1 ./im-hukiime-xim &
//        XMODIFIERS=@im=hukiime-xim xterm -fa mono -fs 16

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <stdbool.h>
#include <stdarg.h>
#include <unistd.h>
#include <errno.h>
#include <fcntl.h>
#include <sys/socket.h>
#include <sys/un.h>

#include <xcb/xcb.h>
#include <xcb/xcb_aux.h>
#include <xcb/xproto.h>

// Xlib (for the self-drawn candidate window) must come before the imdkit
// headers so its `Display`/`Window` typedefs are not shadowed.
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <cairo/cairo.h>
#include <cairo/cairo-xlib.h>

#include <xcb-imdkit/imdkit.h>
#include <xcb-imdkit/imclient.h>
#include <xcb-imdkit/ximproto.h>
#include <xcb-imdkit/encoding.h>

static void dbg(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    fprintf(stderr, "[hukiime-xim] ");
    vfprintf(stderr, fmt, ap);
    fputc('\n', stderr);
    va_end(ap);
}

// --- X keycode (evdev+8) -> char, per shift state; 0 = not mapped ---------
// Mirrors hukiime-wayland's linux_keycode_to_char, re-based to X keycodes.
#define KC_TABLE_SIZE 128
static char KC_shift[KC_TABLE_SIZE] = {0};
static char KC_plain[KC_TABLE_SIZE] = {0};
static void init_key_tables(void) {
    // X keycode = evdev + 8.  Mirrors hukiime-wayland's linux_keycode_to_char
    // (hukiime-wayland/src/lib.rs:1054-1059), just re-based to X keycodes.
    #define MAP(e, s, p) { KC_shift[8 + (e)] = (s); KC_plain[8 + (e)] = (p); }
    MAP(2,  '!', '1');  MAP(3,  '@', '2');  MAP(4,  '#', '3');
    MAP(5,  '$', '4');  MAP(6,  '%', '5');  MAP(7,  '^', '6');
    MAP(8,  '&', '7');  MAP(9,  '*', '8');  MAP(10, '(', '9');
    MAP(11, ')', '0');  MAP(12, '_', '-');  MAP(13, '+', '=');
    MAP(16, 'Q', 'q');  MAP(17, 'W', 'w');  MAP(18, 'E', 'e');
    MAP(19, 'R', 'r');  MAP(20, 'T', 't');  MAP(21, 'Y', 'y');
    MAP(22, 'U', 'u');  MAP(23, 'I', 'i');  MAP(24, 'O', 'o');
    MAP(25, 'P', 'p');
    MAP(26, '{', '[');  MAP(27, '}', ']');  MAP(43, '|', '\\');
    MAP(30, 'A', 'a');  MAP(31, 'S', 's');  MAP(32, 'D', 'd');
    MAP(33, 'F', 'f');  MAP(34, 'G', 'g');  MAP(35, 'H', 'h');
    MAP(36, 'J', 'j');  MAP(37, 'K', 'k');  MAP(38, 'L', 'l');
    MAP(39, ':', ';');  MAP(40, '"', '\''); MAP(41, '~', '`');
    MAP(44, 'Z', 'z');  MAP(45, 'X', 'x');  MAP(46, 'C', 'c');
    MAP(47, 'V', 'v');  MAP(48, 'B', 'b');  MAP(49, 'N', 'n');
    MAP(50, 'M', 'm');  MAP(51, '<', ',');  MAP(52, '>', '.');
    MAP(53, '?', '/');
    KC_plain[8 + 14]   = '\x08'; // BackSpace
    KC_plain[8 + 28]   = '\n';   // Return
    KC_plain[8 + 57]   = ' ';    // Space
    KC_plain[8 + 111]  = '\x7f'; // Delete
    KC_plain[8 + 1]    = '\x1b'; // Escape
    #undef MAP
}

// X keycode constants (US layout, evdev + 8)
#define XK_SHIFTL 50
#define XK_SHIFTR 62
#define XK_SPACE  65
#define XK_BACKSPACE 22
#define XK_RETURN  36
#define XK_ESCAPE  9
#define XK_DELETE  119
#define XK_PGUP    112
#define XK_PGDN    117

static xcb_im_t *g_im = NULL;
static xcb_im_input_context_t *g_focused_ic = NULL; // single-active-IC assumption
// Index of the encoding the client (negotiated in ENCODING_NEGOTIATION).
// 0 = UTF8_STRING (passthrough UTF-8), 1 = COMPOUND_TEXT (XLC convert).
// M1 assumes a single client; multi-client needs per-client state.
static int g_chosen_im_enc = 0;
                                              // (XIM apps focus one widget at a time)

// Candidate layout constants (shared with the window; also used to size the
// per-ctx candidate buffer below).
#define CAND_MAX      10
#define CAND_ROW_H    28
#define CAND_W        60

// --- per-input-context state (one socket per IC, mirrors GTK3) -------------
typedef struct {
    int   sockfd;
    bool  connected;
    char *preedit;          // current composition string (UTF-8), may be NULL
    bool  preedit_started;  // xcb_im_preedit_start_callback issued?
    char  selkeys[32];
    bool  space_is_index0;
    bool  shift_pending;    // Shift armed, awaiting release / other key
    bool  chinese_mode;     // local mirror (synced via mode_changed)
    bool  composing;        // daemon has an active buffer (synced via preedit)
    uint8_t pressed_key;    // last keycode seen pressed (auto-repeat guard)
    char  cands[CAND_MAX][64]; // current candidate page (max 10)
} XimCtx;

static void xim_ctx_free(void *data) {
    XimCtx *ctx = data;
    if (!ctx) return;
    if (ctx->sockfd >= 0) close(ctx->sockfd);
    free(ctx->preedit);
    free(ctx);
}

static XimCtx *xctx(xcb_im_input_context_t *ic) {
    return ic ? (XimCtx *)xcb_im_input_context_get_data(ic) : NULL;
}

static size_t hexdump(const char *p, size_t n) {
    size_t i;
    for (i = 0; i < n && i < 64; i++) fprintf(stderr, "%02x", (unsigned char)p[i]);
    if (n > 64) fprintf(stderr, " ...(+%zu)", n - 64);
    fprintf(stderr, "\n");
    return n;
}

// Encode a UTF-8 string into the negotiated wire encoding.
//   UTF8_STRING (g_chosen_im_enc==0): returns (char *)utf8 unchanged (no copy).
//   COMPOUND_TEXT (g_chosen_im_enc==1): XLC-converts each char (CJK -> escape/
//     multi-byte), returns a malloc'd buffer the caller frees, or NULL on fail.
// Pure ASCII is single-byte in Compound Text, but we still route all non-UTF8
// through the XLC converter to be correct for any script.
static char *wire_encode(const char *utf8, size_t *outlen) {
    if (!utf8) { if (outlen) *outlen = 0; return NULL; }
    if (g_chosen_im_enc == 0) {           // UTF8_STRING: pass bytes through
        if (outlen) *outlen = strlen(utf8);
        return (char *)utf8;
    }
    size_t n = 0;
    char *out = xcb_utf8_to_compound_text(utf8, strlen(utf8), &n);
    if (out) {
        if (outlen) *outlen = n;
        return out;
    }
    // XLC conversion failed (missing locale / unsupported char): fall back to
    // the raw bytes so ASCII still gets through rather than dropping it.
    if (outlen) *outlen = strlen(utf8);
    return (char *)utf8;
}

// --- forward declarations --------------------------------------------------
static void ctx_handle_response(XimCtx *ctx, const char *json);
static void draw_preedit(XimCtx *ctx, const char *s);
static char *wire_encode(const char *utf8, size_t *outlen);

// --- candidate window (self-drawn X11 + cairo, GTK3 B34 / Wayland parity) ---
static Display *g_xdisp      = NULL;   // Xlib connection used only for the window
static Window    g_cand_win  = 0;      // 0 = not created yet
static XimCtx   *g_cand_ctx  = NULL;   // owns the current candidate list
static int       g_cand_n    = 0;

static void cand_hide(void) {
    // XUnmapWindow is a no-op on an already-unmapped window, so no state check.
    if (g_xdisp && g_cand_win) XUnmapWindow(g_xdisp, g_cand_win);
    g_cand_ctx = NULL;
    g_cand_n   = 0;
}

// selkey label for row i (mirrors the Wayland CandidateWindow::selkey_for).
static const char *cand_selkey_for(XimCtx *ctx, int i) {
    static char buf[8];
    if (i == 0 && ctx->space_is_index0) return "\xe2\x90\xa3"; // ␣
    int si = ctx->space_is_index0 ? i - 1 : i;
    if (si >= 0 && ctx->selkeys[si]) { buf[0] = ctx->selkeys[si]; buf[1] = 0; return buf; }
    return " ";
}

static void cand_draw(XimCtx *ctx, int n) {
    if (!g_xdisp) return;
    int h = CAND_ROW_H * n;
    cairo_surface_t *sf = cairo_xlib_surface_create(g_xdisp, g_cand_win,
                            DefaultVisual(g_xdisp, DefaultScreen(g_xdisp)),
                            CAND_W, h);
    cairo_t *cr = cairo_create(sf);
    for (int i = 0; i < n; i++) {
        if (i % 2 == 0) cairo_set_source_rgba(cr, 0.0, 0.0, 0.0, 0.85);
        else            cairo_set_source_rgba(cr, 0.1, 0.1, 0.1, 0.90);
        cairo_rectangle(cr, 0, i * CAND_ROW_H, CAND_W, CAND_ROW_H);
        cairo_fill(cr);
        cairo_set_source_rgb(cr, 1, 1, 1);
        cairo_select_font_face(cr, "Noto Sans CJK TC",
                               CAIRO_FONT_SLANT_NORMAL, CAIRO_FONT_WEIGHT_NORMAL);
        cairo_set_font_size(cr, 14.0);
        double y = i * CAND_ROW_H + (CAND_ROW_H - 7);
        cairo_move_to(cr, 5,  y);
        cairo_show_text(cr, cand_selkey_for(ctx, i));
        cairo_move_to(cr, 24, y);
        cairo_show_text(cr, ctx->cands[i]);
    }
    cairo_destroy(cr);
    cairo_surface_destroy(sf);
    XFlush(g_xdisp);
}

// Display-only vertical list (parity with the GTK3 / Qt6 / Wayland windows,
// which are also non-interactive; selection is via the physical selkeys).
// anchored below/above the pointer, clamped to the screen.
static void cand_show(XimCtx *ctx, int n, int ax, int ay) {
    if (n <= 0) { cand_hide(); return; }
    if (!g_xdisp) { g_cand_ctx = NULL; g_cand_n = 0; return; } // no Xlib -> no window
    if (n > CAND_MAX) n = CAND_MAX;
    int h = CAND_ROW_H * n;
    int scr = DefaultScreen(g_xdisp); // int screen index (macros expect this, not Screen*)

    XSetWindowAttributes wa;
    wa.override_redirect = True;
    wa.background_pixmap = None;
    if (!g_cand_win) {
        g_cand_win = XCreateWindow(g_xdisp, RootWindow(g_xdisp, scr),
                                    0, 0, CAND_W, h, 0,
                                    DefaultDepth(g_xdisp, scr), InputOutput,
                                    DefaultVisual(g_xdisp, scr),
                                    CWOverrideRedirect | CWBackPixmap, &wa);
    } else {
        XResizeWindow(g_xdisp, g_cand_win, CAND_W, h);
    }

    int sw = DisplayWidth(g_xdisp, scr);
    int sh = DisplayHeight(g_xdisp, scr);
    int wx = ax;
    int wy = ay + 4;                      // below anchor
    if (wx + CAND_W > sw) wx = sw - CAND_W - 4;
    if (wx < 0) wx = 0;
    if (wy + h > sh) wy = ay - h - 4;     // flip above when it would overflow
    if (wy < 0) wy = 0;

    g_cand_ctx = ctx;
    g_cand_n   = n;
    XMoveWindow(g_xdisp, g_cand_win, wx, wy);
    XMapRaised(g_xdisp, g_cand_win);
    cand_draw(ctx, n);
    dbg("candidate window mapped at (%d,%d) %dx%d n=%d", wx, wy, CAND_W, h, n);
}

// --- socket bridge ---------------------------------------------------------
static int socket_connect(XimCtx *ctx) {
    if (ctx->connected) return 0;
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    snprintf(addr.sun_path, sizeof(addr.sun_path), "/run/user/%d/hukiime.sock", (int)getuid());
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) < 0) { close(fd); return -1; }
    ctx->sockfd = fd;
    ctx->connected = true;
    return 0;
}

static void socket_disconnect(XimCtx *ctx) {
    if (ctx->sockfd >= 0) { close(ctx->sockfd); ctx->sockfd = -1; }
    ctx->connected = false;
}

// Read exactly one '\n'-terminated line into buf (NUL-terminated, no newline).
// Returns bytes read (>0 incl. empty line), 0 on EOF, -1 on error.
static int read_line(int fd, char *buf, int bufsiz) {
    int n = 0;
    while (n < bufsiz - 1) {
        char ch;
        ssize_t r = read(fd, &ch, 1);
        if (r == 0) { buf[n] = '\0'; return n; } // B47: EOF mid-line must NUL-terminate
        if (r < 0) { if (errno == EINTR) continue; return -1; }
        if (ch == '\n') break;
        buf[n++] = ch;
    }
    buf[n] = '\0';
    return n;
}

// Extract one quoted JSON string value following `key` into out (NUL-terminated).
// Decodes \uXXXX and \" / \\  escapes. Returns 0 on success, -1 on miss.
static int json_extract_str(const char *json, const char *key, char *out, int outsz) {
    const char *p = strstr(json, key);
    if (!p) return -1;
    p += strlen(key);
    while (*p && *p != '"') p++;
    if (*p != '"') return -1;
    p++;
    int n = 0;
    while (*p && *p != '"') {
        if (*p == '\\' && p[1] == 'u' && strlen(p) >= 6) {
            int cp = 0;
            for (int i = 2; i < 6; i++) {
                char c = p[i];
                cp <<= 4;
                if (c >= '0' && c <= '9') cp += c - '0';
                else if (c >= 'a' && c <= 'f') cp += c - 'a' + 10;
                else if (c >= 'A' && c <= 'F') cp += c - 'A' + 10;
            }
            char utf8[4] = {0}; int len = 0;
            if (cp < 0x80) { utf8[0] = (char)cp; len = 1; }
            else if (cp < 0x800) {
                utf8[0] = (char)(0xC0 | (cp >> 6));
                utf8[1] = (char)(0x80 | (cp & 0x3F));
                len = 2;
            } else {
                utf8[0] = (char)(0xE0 | (cp >> 12));
                utf8[1] = (char)(0x80 | ((cp >> 6) & 0x3F));
                utf8[2] = (char)(0x80 | (cp & 0x3F));
                len = 3;
            }
            if (n + len + 1 > outsz) len = outsz - n - 1;
            if (len > 0) { memcpy(out + n, utf8, len); n += len; }
            p += 6;
        } else if (*p == '\\' && p[1] == 'u') {
            p += 2; // lone \u with few hex digits: skip
        } else if (*p == '\\' && p[1]) {
            char c = p[1];
            int sc = c;
            if (c == 'n') sc = '\n';
            else if (c == 't') sc = '\t';
            else if (c == 'r') sc = '\r';
            if (n + 1 < outsz) { out[n++] = sc; p += 2; }
            else break;
        } else {
            if (n + 1 < outsz) { out[n++] = *p; p++; }
            else break;
        }
    }
    if (n + 1 < outsz) out[n] = '\0'; else out[outsz - 1] = '\0';
    return 0;
}

// B36 batch reader: consume sentinel-terminated batches until a `reply`-led
// batch is reached. Push batches (no `reply` marker) are applied inline and
// the loop keeps waiting for the real reply.
static void read_and_apply_reply(XimCtx *ctx) {
    while (ctx->connected) {
        char first[2048];
        int r = read_line(ctx->sockfd, first, sizeof(first));
        if (r <= 0) return;
        int is_reply = strstr(first, "\"type\":\"reply\"") != NULL;
        if (!is_reply) ctx_handle_response(ctx, first);

        do {
            char line[2048];
            r = read_line(ctx->sockfd, line, sizeof(line));
            if (r <= 0) return;
            int is_none = strstr(line, "\"type\":\"none\"") != NULL;
            if (!is_none) ctx_handle_response(ctx, line);
            if (is_none) break;
        } while (1);

        if (is_reply) return;
    }
}

static void ctx_send(XimCtx *ctx, const char *json) {
    if (!ctx->connected && socket_connect(ctx) != 0) { dbg("daemon connect failed"); return; }
    char msg[512];
    int len = snprintf(msg, sizeof(msg), "%s\n", json);
    /* MSG_NOSIGNAL: dead socket must return EPIPE, not raise SIGPIPE
     * and kill the XIM server (daemon restart safety). */
    if (send(ctx->sockfd, msg, len, MSG_NOSIGNAL) < 0) { socket_disconnect(ctx); return; }
    struct timeval tv = {5, 0};
    setsockopt(ctx->sockfd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    read_and_apply_reply(ctx);
}

// --- response handlers -----------------------------------------------------
static void draw_preedit(XimCtx *ctx, const char *s) {
    const char *in = s ? s : "";
    char *enc = wire_encode(in, NULL); // UTF8: == in (no copy); CT: malloc'd / NULL
    int owned = (enc && enc != in);
    xcb_im_input_context_t *ic = g_focused_ic;
    if (!ic || !enc || !in[0]) {
        if (ctx->preedit_started) {
            xcb_im_preedit_done_callback(g_im, ic);
            ctx->preedit_started = false;
        }
        if (owned) free(enc);
        return;
    }
    if (!ctx->preedit_started) {
        xcb_im_preedit_start_callback(g_im, ic);
        ctx->preedit_started = true;
    }
    xcb_im_preedit_draw_fr_t frame = {0};
    frame.caret = strlen(enc);
    frame.chg_first = 0;
    frame.chg_length = strlen(in);
    frame.status = 2; // XIMPreeditVisible
    frame.length_of_preedit_string = strlen(enc);
    frame.preedit_string = (xcb_im_bytearray_t)enc;
    frame.feedback_array.size = 0;
    frame.feedback_array.items = NULL;
    xcb_im_preedit_draw_callback(g_im, ic, &frame);
    if (owned) free(enc);
}

static void ctx_handle_response(XimCtx *ctx, const char *json) {
    xcb_im_input_context_t *ic = g_focused_ic;
    if (!json || !json[0]) return;

    if (strstr(json, "\"type\":\"commit\"")) {
        char text[4096];
        if (json_extract_str(json, "\"text\"", text, sizeof(text)) == 0 && ic) {
            char *enc = wire_encode(text, NULL); // UTF8: == text; CT: malloc'd / NULL
            if (enc) {
                fprintf(stderr, "[hukiime-xim] COMMIT enc=%s utf8[",
                        g_chosen_im_enc==0?"UTF8":"CT"); hexdump(text, strlen(text));
                fprintf(stderr, "[hukiime-xim] wire bytes[%zu]: ", strlen(enc));
                hexdump(enc, strlen(enc));
                xcb_im_commit_string(g_im, ic, XCB_XIM_LOOKUP_CHARS,
                                     enc, (unsigned)strlen(enc), 0);
            }
            if (enc != text) free(enc);
        }
        free(ctx->preedit); ctx->preedit = NULL;
        ctx->composing = false;
        draw_preedit(ctx, "");
        cand_hide();
    }
    else if (strstr(json, "\"type\":\"preedit\"")) {
        char text[4096] = "";
        json_extract_str(json, "\"text\"", text, sizeof(text));
        free(ctx->preedit);
        ctx->preedit = strdup(text);
        ctx->composing = ctx->preedit && ctx->preedit[0] != '\0';
        draw_preedit(ctx, ctx->preedit ? ctx->preedit : "");
        // Hide the candidate window until a show_candidates in this same
        // batch re-shows it (the daemon sends Preedit before ShowCandidates).
        // Mirrors the Wayland adapter: pressing a key with no candidates must
        // not leave a stale candidate list on screen.
        cand_hide();
    }
    else if (strstr(json, "\"type\":\"reset\"")) {
        free(ctx->preedit); ctx->preedit = NULL;
        ctx->composing = false;
        draw_preedit(ctx, "");
    }
    else if (strstr(json, "\"type\":\"mode_changed\"")) {
        ctx->chinese_mode = strstr(json, "\"chinese\":true") != NULL;
        dbg("mode -> %s", ctx->chinese_mode ? "zh" : "en");
    }
    else if (strstr(json, "\"type\":\"config\"")) {
        const char *p = strstr(json, "\"selkeys\":[");
        if (p) {
            p += 10;
            int i = 0;
            ctx->selkeys[0] = '\0';
            while (*p && *p != ']' && i < 31) {
                if (*p == '"') {
                    p++;
                    // B48: inside a quoted element only '"' (and the closing
                    // quote skip) ends it. ',' and ']' are legal selkey CHARS
                    // (']' is a Dayi selkey); testing for them here used to
                    // drop that element entirely.
                    if (p[0] == '\\' && p[1]) { ctx->selkeys[i++] = p[1]; p += 2; }
                    else if (*p != '"') {
                        ctx->selkeys[i++] = *p; p++;
                        while (*p && *p != '"') p++;
                    }
                    while (*p && *p != '"') p++;
                    if (*p == '"') p++;
                } else p++;
            }
            ctx->selkeys[i] = '\0';
        }
        ctx->space_is_index0 = strstr(json, "\"space_is_index0\":true") != NULL;
        dbg("config selkeys='%s' space0=%d", ctx->selkeys, (int)ctx->space_is_index0);
    }
    else if (strstr(json, "\"type\":\"show_candidates\"")) {
        // Parse the "candidates" array (UTF-8, \uXXXX-decoded) into ctx->cands.
        int n = 0;
        const char *p = strstr(json, "\"candidates\":[");
        if (p) {
            p += strlen("\"candidates\":[");
            while (*p && *p != ']' && n < CAND_MAX) {
                if (*p == '"') {
                    p++;
                    char *c = ctx->cands[n];
                    int i = 0;
                    while (*p && *p != '"' && i < (int)sizeof(ctx->cands[0]) - 1) {
                        if (*p == '\\' && p[1] == 'u' && strlen(p) >= 6) {
                            int cp = 0;
                            for (int k = 2; k < 6; k++) {
                                char d = p[k]; cp <<= 4;
                                if (d >= '0' && d <= '9') cp += d - '0';
                                else if (d >= 'a' && d <= 'f') cp += d - 'a' + 10;
                                else if (d >= 'A' && d <= 'F') cp += d - 'A' + 10;
                            }
                            char u[4] = {0}; int ul = 0;
                            if (cp < 0x80)          { u[0] = cp; ul = 1; }
                            else if (cp < 0x800)    { u[0] = 0xC0 | (cp >> 6); u[1] = 0x80 | (cp & 0x3F); ul = 2; }
                            else                     { u[0] = 0xE0 | (cp >> 12); u[1] = 0x80 | ((cp >> 6) & 0x3F); u[2] = 0x80 | (cp & 0x3F); ul = 3; }
                            memcpy(c + i, u, ul); i += ul;
                            p += 6;
                        } else {
                            c[i++] = *p; p++;
                        }
                    }
                    c[i] = '\0';
                    n++;
                    while (*p && *p != '"') p++;
                    if (*p == '"') p++;
                } else {
                    p++;
                }
            }
        }
        dbg("show_candidates n=%d first='%s'", n, n > 0 ? ctx->cands[0] : "");
        if (n > 0) {
            int ax = 0, ay = 0;
            if (g_xdisp) {
                Window rret = None, child = None;
                int rx = 0, ry = 0, wx = 0, wy = 0;
                unsigned int m = 0;
                if (XQueryPointer(g_xdisp, DefaultRootWindow(g_xdisp),
                                  &rret, &child, &rx, &ry, &wx, &wy, &m)) {
                    ax = rx; ay = ry;
                }
            }
            cand_show(ctx, n, ax, ay);
        } else {
            cand_hide();
        }
    }
    else if (strstr(json, "\"type\":\"delete_surrounding\"")) {
        dbg("delete_surrounding (pending, Task 8)");
    }
}

// --- key routing -----------------------------------------------------------
static void forward(xcb_im_input_context_t *ic, xcb_key_press_event_t *ev) {
    if (ic) xcb_im_forward_event(g_im, ic, ev);
}

static int is_shift_key(int kc) { return kc == XK_SHIFTL || kc == XK_SHIFTR; }

static char key_to_char(uint8_t kc, int shift) {
    if (kc >= KC_TABLE_SIZE) return 0;
    return (shift ? KC_shift[kc] : KC_plain[kc]);
}

// Route a key press. Consumed always (XIM semantics: we either commit or
// forward; the app never re-sees the same event).
static void route_press(XimCtx *ctx, xcb_im_input_context_t *ic, xcb_key_press_event_t *ev) {
    uint8_t kc = ev->detail;
    int state = ev->state;
    int shift = (state & XCB_MOD_MASK_SHIFT) != 0;
    int ctrl  = (state & XCB_MOD_MASK_CONTROL) != 0;
    int alt   = (state & XCB_MOD_MASK_1) != 0;

    // Shift (tap) arms the mode-toggle. GTK3 forwards the Shift press to the
    // client (lets the app see Shift go down) while setting pending; the NUL
    // sentinel is only emitted on the matching release if no other key was
    // pressed in between (a lone tap). We mirror that.
    if (is_shift_key(kc)) {
        ctx->shift_pending = true;
        forward(ic, ev);
        return;
    }

    // Ctrl+Space -> toggle Chinese mode
    if (ctrl && kc == XK_SPACE) {
        char buf[128];
        snprintf(buf, sizeof(buf),
                 "{\"type\":\"set_chinese_mode\",\"chinese\":%s}",
                 ctx->chinese_mode ? "false" : "true");
        ctx_send(ctx, buf);
        return;
    }
    // Any other Ctrl/Alt combo -> forward
    if (ctrl || alt) { forward(ic, ev); return; }

    if (kc == XK_PGUP) { ctx_send(ctx, "{\"type\":\"page_up\"}");    return; }
    if (kc == XK_PGDN) { ctx_send(ctx, "{\"type\":\"page_down\"}");  return; }

    // Special keys: to the app unless composing in Chinese mode
    if (kc == XK_BACKSPACE || kc == XK_RETURN || kc == XK_ESCAPE ||
        kc == XK_DELETE    || kc == XK_SPACE) {
        if (!(ctx->chinese_mode && ctx->composing)) { forward(ic, ev); return; }
    }

    char ch = key_to_char(kc, shift);
    if (ch != 0) {
        ctx->shift_pending = false;
        unsigned char u = (unsigned char)ch;
        char *key_json;
        if (u < 0x20 || u == '"' || u == '\\') {
            if (asprintf(&key_json, "\"key\":\"\\u%04x\"", u) < 0) return;
        } else {
            if (asprintf(&key_json, "\"key\":\"%c\"", u) < 0) return;
        }
        char *sjson = NULL;
        if (asprintf(&sjson,
                     "{\"type\":\"key_event\",%s,"
                     "\"modifiers\":{\"ctrl\":false,\"shift\":%s,\"alt\":false}}",
                     key_json, shift ? "true" : "false") < 0) {
            free(key_json);
            return;
        }
        free(key_json);
        ctx_send(ctx, sjson);
        free(sjson);
        return;
    }

    // Unmapped key -> forward to the app.
    forward(ic, ev);
}

// Route a key release.
static void route_release(XimCtx *ctx, xcb_im_input_context_t *ic, xcb_key_press_event_t *ev) {
    uint8_t kc = ev->detail;
    if (is_shift_key(kc)) {
        if (ctx->shift_pending) {
            ctx->shift_pending = false;
            ctx_send(ctx,
                "{\"type\":\"key_event\",\"key\":\"\\u0000\","
                "\"modifiers\":{\"ctrl\":false,\"shift\":true,\"alt\":false}}");
            return;
        }
    }
    // All non-shift releases pass through to the app.
    forward(ic, ev);
}

// --- styles / encodings advertised to XIM clients --------------------------
static uint32_t g_styles[] = {
    XCB_IM_PreeditPosition | XCB_IM_StatusArea,
    XCB_IM_PreeditPosition | XCB_IM_StatusNothing,
    XCB_IM_PreeditPosition | XCB_IM_StatusNone,
    XCB_IM_PreeditNothing | XCB_IM_StatusNothing,
    XCB_IM_PreeditNothing | XCB_IM_StatusNone,
};
static xcb_im_styles_t g_stylelist = { sizeof(g_styles) / sizeof(g_styles[0]), g_styles };

static const char g_enc_utf8[] = "UTF8_STRING";
static const char g_enc_ct[] = "COMPOUND_TEXT";
static const char *g_enc_list[] = { g_enc_utf8, g_enc_ct };
static xcb_im_encodings_t g_enc = { 2, (xcb_im_encoding_t *)g_enc_list };

// --- XIM callback ----------------------------------------------------------
static void xim_cb(xcb_im_t *im, xcb_im_client_t *client,
                   xcb_im_input_context_t *ic,
                   const xcb_im_packet_header_fr_t *hdr,
                   void *frame, void *arg, void *user_data) {
    (void)user_data;
    (void)frame;

    switch (hdr->major_opcode) {
    case XCB_XIM_CREATE_IC: {
        XimCtx *ctx = (XimCtx *)calloc(1, sizeof(XimCtx));
        ctx->sockfd = -1;
        ctx->preedit_started = false;
        ctx->composing = false;
        ctx->shift_pending = false;
        ctx->chinese_mode = false;
        ctx->space_is_index0 = true;
        // Default Dayi 3 selkeys (same default as GTK3 + Dayi .cin).
        // The literal is 31 data bytes + NUL, fits in char[32].
        memcpy(ctx->selkeys, "'[]-\\\"{}_ ", 11);
        ctx->selkeys[sizeof(ctx->selkeys) - 1] = '\0';
        ctx->pressed_key = 0;
        xcb_im_input_context_set_data(ic, ctx, xim_ctx_free);
        dbg("IC created (ctx=%p)", (void *)ctx);
        break;
    }
    case XCB_XIM_DESTROY_IC: {
        XimCtx *ctx = xctx(ic);
        if (ctx) {
            if (ctx->connected) ctx_send(ctx, "{\"type\":\"deactivate\"}");
            socket_disconnect(ctx);
            cand_hide();
        }
        if (ic == g_focused_ic) g_focused_ic = NULL;
        dbg("IC destroyed");
        break;
    }
    case XCB_XIM_SET_IC_FOCUS: {
        XimCtx *ctx = xctx(ic);
        g_focused_ic = ic;
        if (ctx) {
            if (socket_connect(ctx) == 0) ctx_send(ctx, "{\"type\":\"activate\"}");
            else dbg("daemon connect failed on focus");
        }
        dbg("IC focus set -> %p", (void *)ic);
        break;
    }
    case XCB_XIM_UNSET_IC_FOCUS: {
        XimCtx *ctx = xctx(ic);
        if (ctx) {
            free(ctx->preedit); ctx->preedit = NULL;
            ctx->composing = false;
            ctx->preedit_started = false;
            if (ic == g_focused_ic) { g_focused_ic = NULL; cand_hide(); }
            if (ctx->connected) ctx_send(ctx, "{\"type\":\"deactivate\"}");
        }
        dbg("IC focus unset");
        break;
    }
    case XCB_XIM_RESET_IC: {
        XimCtx *ctx = xctx(ic);
        if (ctx) {
            free(ctx->preedit); ctx->preedit = NULL;
            ctx->composing = false;
            ctx->preedit_started = false;
            draw_preedit(ctx, "");
            cand_hide();
        }
        break;
    }
    case XCB_XIM_FORWARD_EVENT: {
        xcb_key_press_event_t *ev = (xcb_key_press_event_t *)arg;
        if (!ev || !ic) break;
        XimCtx *ctx = xctx(ic);
        if (!ctx) break;
        bool is_press = (ev->response_type & ~0x80) == XCB_KEY_PRESS;
        if (is_press) {
            if (ctx->pressed_key == ev->detail) break; // auto-repeat guard
            ctx->pressed_key = ev->detail;
            dbg("press detail=%u state=0x%x", ev->detail, ev->state);
            route_press(ctx, ic, ev);
        } else {
            if (ev->detail == ctx->pressed_key) ctx->pressed_key = 0;
            route_release(ctx, ic, ev);
        }
        break;
    }
    case XCB_XIM_ENCODING_NEGOTIATION: {
        // imdkit hands us the index into OUR advertised encoding list.
        // 0 = UTF8_STRING, 1 = COMPOUND_TEXT (see g_enc_list order above).
        if (arg) {
            uint16_t idx = *(uint16_t *)arg;
            g_chosen_im_enc = idx;
            dbg("encoding negotiated -> %s (index %u)",
                g_enc_list[idx < 2 ? idx : 0], (unsigned)idx);
        }
        break;
    }
    default:
        break;
    }
}

int main(void) {
    if (!getenv("DISPLAY")) {
        fprintf(stderr, "[hukiime-xim] no DISPLAY set\n");
        return 1;
    }
    init_key_tables();
    xcb_compound_text_init(); // XLC tables needed if a client negotiates COMPOUND_TEXT

    // Xlib connection (separate handle) used only to host the self-drawn
    // candidate window; the IM wire still flows over the imdkit/xcb connection.
    g_xdisp = XOpenDisplay(NULL);

    int screen = 0;
    xcb_connection_t *c = xcb_connect(NULL, &screen);
    if (c == NULL || xcb_connection_has_error(c)) {
        fprintf(stderr, "[hukiime-xim] xcb_connect failed (DISPLAY=%s?)\n", getenv("DISPLAY"));
        return 1;
    }
    xcb_screen_t *scr = xcb_aux_get_screen(c, screen);
    xcb_window_t root = scr->root;

    xcb_window_t win = xcb_generate_id(c);
    xcb_create_window(c, XCB_COPY_FROM_PARENT, win, root,
                      0, 0, 1, 1, 1, XCB_WINDOW_CLASS_INPUT_OUTPUT,
                      scr->root_visual, 0, NULL);

    dbg("connecting as 'hukiime-xim' on %s", getenv("DISPLAY"));
    g_im = xcb_im_create(c, screen, win, "hukiime-xim", XCB_IM_ALL_LOCALES,
                         &g_stylelist, NULL, NULL, &g_enc,
                         XCB_EVENT_MASK_KEY_PRESS | XCB_EVENT_MASK_KEY_RELEASE,
                         xim_cb, NULL);
    if (g_im == NULL) {
        fprintf(stderr, "[hukiime-xim] xcb_im_create failed\n");
        return 1;
    }
    xcb_im_set_use_sync_mode(g_im, true);

    int retry = 3;
    while (retry > 0 && !xcb_im_open_im(g_im)) {
        fprintf(stderr, "[hukiime-xim] xcb_im_open_im failed, retrying...\n");
        retry -= 1;
        usleep(500 * 1000);
    }
    if (retry == 0) {
        fprintf(stderr, "[hukiime-xim] xcb_im_open_im failed (name already taken?)\n");
        return 1;
    }
    dbg("XIM server live. Open an app with XMODIFIERS=@im=hukiime-xim and type a key.");
    fflush(stdout);

    for (;;) {
        xcb_generic_event_t *ev = xcb_poll_for_event(c);
        if (ev != NULL) {
            xcb_im_filter_event(g_im, ev);
            free(ev);
        } else {
            struct timespec ts = { 0, 20 * 1000 * 1000 };
            nanosleep(&ts, NULL);
        }
    }
    return 0;
}
