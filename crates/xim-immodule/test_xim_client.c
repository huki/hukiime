// hukiime-xim E2E test client (fully automated, no xdotool/GUI needed).
//
// Uses the imdkit client library (-lxcb-imdkit) to connect to the im-hukiime-xim
// server in this directory, creates an IC + focus, then "hand-synthesizes"
// xcb_key_press_event_t and sends it to the server via xcb_xim_forward_event.
// The server decides by routing: commit (sent by the daemon) / forward
// (passthrough) / preedit (composing). The three client-side callbacks
// (commit_string / forward_event / preedit_draw) each record the result;
// X events are pumped so the imdkit library auto-acks the SYNC protocol (no deadlock).
//
// Usage:
//   DISPLAY=:1 ./im-hukiime-xim &        # start the server first
//   DISPLAY=:1 ./test_xim_client          # then run the client
//
// Each scenario's observed result is printed; verify the server routing by eye.
// Note: the daemon's zh/en mode is "globally shared" and persists across connections,
//       so this does NOT assert an absolute mode; instead it uses "Ctrl+Space to
//       toggle the mode once" so that both the EN-commit and ZH-preedit paths are
//       each exercised once within a single run (step 3 and step 5 sit on opposite
//       sides of the toggle).

#include <stdio.h>
#include <stdarg.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <stdbool.h>
#include <unistd.h>
#include <signal.h>
#include <xcb/xcb.h>
#include <xcb/xcb_aux.h>
#include <xcb-imdkit/imclient.h>

static xcb_connection_t *g_conn = NULL;
static xcb_window_t g_win = 0;
static xcb_xim_t *g_im = NULL;
static xcb_xic_t g_ic = 0;

// --- Observed result (cleared before each scenario, filled during pump) ----
typedef enum { R_NONE, R_COMMIT, R_FORWARD, R_PREEDIT, R_DONE } R;
static R g_result = R_NONE;
static char g_text[512] = "";
static uint16_t g_fwd_detail = 0;
static uint16_t g_fwd_state = 0;
// --- Forward accumulation log (a single scenario may receive multiple press+release) ---
#define FWD_CAP 16
static int g_fwd_count = 0;
static uint16_t g_fwd_details[FWD_CAP];
static uint16_t g_fwd_states[FWD_CAP];

static void reset_result(void) {
    g_result = R_NONE;
    g_text[0] = '\0';
    g_fwd_detail = 0;
    g_fwd_state = 0;
    g_fwd_count = 0;
}

// --- callbacks (imdkit client side) ----------------------------------------
static void on_commit(xcb_xim_t *im, xcb_xic_t ic, uint32_t flag, char *str,
                      uint32_t length, uint32_t *keysym, size_t nKeySym,
                      void *user_data) {
    (void)im; (void)ic; (void)flag; (void)keysym; (void)nKeySym; (void)user_data;
    if (g_result == R_NONE) {
        g_result = R_COMMIT;
        size_t n = length < sizeof(g_text) - 1 ? length : sizeof(g_text) - 1;
        memcpy(g_text, str, n);
        g_text[n] = '\0';
        // hexdump the raw wire bytes (imdkit passes them through un-decoded), so
        // we can tell whether the negotiated encoding is UTF8 or COMPOUND_TEXT.
        fprintf(stderr, "[commit] bytes[%u]: ", (unsigned)length);
        for (size_t i = 0; i < (size_t)length && i < 64; i++)
            fprintf(stderr, "%02x", (unsigned char)str[i]);
        fprintf(stderr, "\n");
    }
}

static void on_forward(xcb_xim_t *im, xcb_xic_t ic, xcb_key_press_event_t *ev,
                       void *user_data) {
    (void)im; (void)ic; (void)user_data;
    if (g_result == R_NONE) g_result = R_FORWARD;
    if (g_fwd_count < FWD_CAP) {
        g_fwd_details[g_fwd_count] = ev->detail;
        g_fwd_states[g_fwd_count]  = ev->state;
        g_fwd_count++;
    }
}

static void on_preedit_draw(xcb_xim_t *im, xcb_xic_t ic,
                            xcb_im_preedit_draw_fr_t *frame, void *user_data) {
    (void)im; (void)ic; (void)user_data;
    if (g_result == R_NONE) {
        g_result = R_PREEDIT;
        size_t n = (size_t)frame->length_of_preedit_string;
        if (n > sizeof(g_text) - 1) n = sizeof(g_text) - 1;
        memcpy(g_text, (const char *)frame->preedit_string, n);
        g_text[n] = '\0';
    }
}

static void on_sync_cb(xcb_xim_t *im, xcb_xic_t ic, void *user_data) {
    (void)im; (void)ic; (void)user_data; // the imdkit library auto-acks; nothing to do here
}

// Reply callback for xcb_xim_create_ic (imdkit invokes it when the server sends CREATE_IC_REPLY).
// If the callback is NULL, imdkit does not notify the client even upon receiving the reply,
// so g_ic would stay 0 forever -> create_ic fails.
static void on_ic_created(xcb_xim_t *im, xcb_xic_t ic, void *user_data) {
    (void)im; (void)user_data;
    g_ic = ic;
    fprintf(stderr, "[client] got CREATE_IC_REPLY ic=%u\n", ic);
}

// --- Event pump: wait for a callback to fire or timeout --------------------
static void pump_until(bool *got, int timeout_ms) {
    int waited = 0;
    while (waited < timeout_ms) {
        xcb_generic_event_t *ev = xcb_poll_for_event(g_conn);
        if (ev) {
            (void)xcb_xim_filter_event(g_im, ev); // extract XIM messages -> fire callbacks + auto-ack
            free(ev);
        }
        *got = (g_result != R_NONE);
        if (*got) return;
        usleep(2 * 1000);
        waited += 2;
    }
}

// Send one key (press or release).
static void send_key(uint8_t code, uint16_t state, bool release) {
    xcb_key_press_event_t ev;
    memset(&ev, 0, sizeof(ev));
    ev.response_type = release ? XCB_KEY_RELEASE : XCB_KEY_PRESS;
    ev.detail = code;
    ev.state = state;
    xcb_xim_forward_event(g_im, g_ic, &ev);
}

static const char *rname(R r) {
    switch (r) {
        case R_COMMIT:  return "commit";
        case R_FORWARD: return "forward";
        case R_PREEDIT: return "preedit";
        default:        return "consumed";
    }
}

// Pump for a fixed duration (ignoring g_result; purely waits for imdkit auto-ack + forward reply).
static void pump_fixed(int ms) {
    int waited=0;
    while (waited < ms) {
        xcb_generic_event_t *ev = xcb_poll_for_event(g_conn);
        if (ev) { (void)xcb_xim_filter_event(g_im, ev); free(ev); }
        usleep(2000); waited += 2;
    }
}

// Send a "real key" (press + release), counting how many forwards the client side receives.
// Returns the forward count and prints each detail/state.
static int do_edit_key(const char *name, uint8_t code) {
    reset_result();
    send_key(code, 0, false);                    // press
    pump_fixed(350);                             // wait for SYNCHRONOUS forward reply + auto-ack
    int after_press = g_fwd_count;
    send_key(code, 0, true);                     // release
    pump_fixed(350);
    fprintf(stderr, "[edit %s] press->%d fwd, total=%d : ", name, after_press, g_fwd_count);
    for (int i=g_fwd_count-1; i>=0; i--)
        fprintf(stderr, "d=%u/s=0x%x ", g_fwd_details[i], g_fwd_states[i]);
    fprintf(stderr, "\n");
    return g_fwd_count;
}

static void editing_key_scenarios(void) {
    printf("== idle editing-key press+release forward verification (composing=false path) ==\n");
    printf("expect: each key's press+release both forward to the app (client should receive 2 with the same detail)\n\n");

    // Clear composing: S5 left 'h' in the buffer (composing=true), so press ESC first to
    // make the daemon send Reset; then the adapter's ctx->composing=false and editing keys
    // take the idle-forward path.
    send_key(9, 0, false);   // ESC press  -> daemon reset (route_press is not on the BS/Space/Del list, but ESC = reset on the daemon side)
    pump_fixed(300);
    send_key(9, 0, true);   // ESC release (route_release always forwards)
    pump_fixed(300);

    // Keycodes directly (US keyboard; see AGENTS.md XIM notes #2)
    const uint8_t keymap[4] = { 22 /*BS*/, 65 /*Space*/, 119 /*Del*/, 23 /*Tab*/ };
    const char *names[4] = { "BackSpace", "Space", "Delete", "Tab" };
    for (int i=0;i<4;i++){
        int n = do_edit_key(names[i], keymap[i]);
        fprintf(stderr, "-> %s : %d forwards  (expected=2)\n\n", names[i], n);
    }
    printf("\n(each key: the client should receive 2 forwards: press+release. fewer than 2 = release swallowed)\n");
}

// --- Chinese-mode candidate window + selkey/select-commit E2E -------------
// Trigger a 2-candidate sequence (Dayi `=a` -> [ａ,U+FF41 , Ａ,U+FF21]) so the
// server's self-drawn candidate window (override_redirect X window on g_xdisp)
// is visible, then verify the client-side routing:
//   '='  -> composing (preedit on the client)
//   'a'  -> composing (preedit on the client; window maps, see server log)
//   Space-> select_candidate(0) -> Commit "ａ" (client sees R_COMMIT)
// The window itself lives on the server's own Xlib handle (the client never
// receives show_candidates), so rendering is verified out-of-band: the scenario
// emits a "hold" window (HUKIIME_XIM_HOLD_MS) during which an external process
// screenshots the display; the server log must show the map line + CJK text.
//
// Mode is the daemon's *global shared* state and persists across connections,
// so determine it with a probe key ('h' preedit=ZH / commit=EN) and toggle if
// needed, retrying up to 3 times for robustness.
static void esc_clear(void) {
    send_key(9, 0, false); pump_fixed(200);
    send_key(9, 0, true);  pump_fixed(200);
}

static void ensure_chinese(void) {
    for (int i = 0; i < 3; i++) {
        esc_clear();
        reset_result();
        send_key(43, 0, false);           // 'h'
        bool got = false; pump_until(&got, 600);
        bool zh = (g_result == R_PREEDIT);
        send_key(43, 0, true);            // release 'h'
        pump_fixed(150);
        if (zh) { esc_clear(); return; }  // already Chinese: clean and done

        reset_result();                    // English -> toggle to Chinese
        send_key(65, XCB_MOD_MASK_CONTROL, false);
        pump_until(&got, 500);
    }
    esc_clear();
}

static void candidates_scenario(void) {
    const char hold_env[] = "HUKIIME_XIM_HOLD_MS";
    long hold_ms = 0;
    const char *hs = getenv(hold_env);
    if (hs) hold_ms = atol(hs);

    printf("== candidate window routing E2E (=a -> [ａ Ａ], select idx0) ==\n");
    ensure_chinese();

    // '='
    { reset_result();
      send_key(21, 0, false);             // '='
      bool got=false; pump_until(&got, 700);
      fprintf(stderr, "[cand] '=' -> %s\n", rname(g_result)); }

    // 'a'  (now buffer "=a", 2 candidates, window maps)
    { reset_result();
      send_key(38, 0, false);             // 'a'
      bool got=false; pump_until(&got, 900);
      bool ok = (g_result == R_PREEDIT);
      fprintf(stderr, "[cand] 'a'  -> %s  %s\n", rname(g_result),
              ok ? "(composing; window should be live)" : "(expected preedit)");

      if (ok && hold_ms > 0) {
          fprintf(stderr, "[cand] WINDOW ALIVE — holding %ld ms, screenshot now\n", hold_ms);
          fflush(stderr);
          usleep((useconds_t)(hold_ms * 1000));
      }
    }

    // Space -> select_candidate(0) -> Commit "ａ" (U+FF41, UTF-8 EF BC 81).
    // The negotiated wire encoding is COMPOUND_TEXT, so the client-side callback
    // receives CT-escaped bytes (imdkit passes them through, see imclient), NOT
    // raw UTF-8. We only assert the routing here (R_COMMIT, not forward); the
    // exact committed character is verified on the server log, which hexdumps
    // the UTF-8 before CT-encoding ("utf8[efbc81").
    { reset_result();
      send_key(65, 0, false);             // Space
      bool got=false; pump_until(&got, 800);
      bool ok = (g_result == R_COMMIT);
      fprintf(stderr, "[cand] Space-> %s  %s (expect commit, not forward)\n",
              rname(g_result), ok?"PASS":"FAIL"); }

    esc_clear();
    printf("== end candidate scenario ==\n\n");
}

// PgUp/PgDn paging. The daemon holds `all_candidates` and slices a
// PAGE_SIZE=10 window; PgDn advances candidate_page, PgUp rewinds. The *page
// slice* is delivered to the IM (im-hukiime-xim) as `show_candidates`, so its
// content is verified on the server log (`show_candidates n=`). The app (this
// client) must NOT see the paging key forwarded -> expect R_NONE for both.
// dayi3 table: `x` has 11 candidates -> page0 = 10 (n=10, first='水'),
// page1 = 1 (n=1, first='㐅'). Confirmed against the live server log.
static void paging_scenario(void) {
    printf("== PgUp/PgDn paging E2E (x -> 12 cands; PgDn -> page1, PgUp -> page0) ==\n");
    ensure_chinese();

    // 'x' -> composing, 12 candidates, page 0 (server log: show_candidates n=10)
    { reset_result();
      send_key(53, 0, false);             // 'x'
      bool got=false; pump_until(&got, 900);
      fprintf(stderr, "[page] 'x'   -> %s\n", rname(g_result)); }

    // PgDn (117) -> page 1 (server log: show_candidates n=2). Consumed, not forwarded.
    { reset_result();
      send_key(117, 0, false);
      bool got=false; pump_until(&got, 700);
      bool ok = (g_result == R_NONE);
      fprintf(stderr, "[page] PgDn  -> %s  %s (expect consumed, not forward)\n",
              rname(g_result), ok?"PASS":"FAIL"); }

    // PgUp (112) -> page 0 (server log: show_candidates n=10). Consumed, not forwarded.
    { reset_result();
      send_key(112, 0, false);
      bool got=false; pump_until(&got, 700);
      bool ok = (g_result == R_NONE);
      fprintf(stderr, "[page] PgUp  -> %s  %s (expect consumed, not forward)\n",
              rname(g_result), ok?"PASS":"FAIL"); }

    esc_clear();
    printf("== end paging scenario (page sizes in im-hukiime-xim log) ==\n\n");
}

static void main_scenarios(void) {
    printf("== hukiime-xim server routing E2E ==\n");
    printf("note: confirm the daemon socket exists before starting; the mode is globally shared and persists across connections.\n\n");

    // --- S1: Ctrl+C combo key, should passthrough (forward) in any mode -----
    { reset_result();
      send_key(46, XCB_MOD_MASK_CONTROL, false);   // 'C' with Ctrl
      bool got=false; pump_until(&got, 800);
      printf("S1 Ctrl+C         -> %-9s%s%s\n",
             rname(g_result), g_text[0]?"  text='":"", g_text);
    }

    // --- S2: Shift lone tap (press+release) -> press should forward, release goes via NUL
    { reset_result();
      send_key(50, 0, false);            // Shift_L press
      bool got=false; pump_until(&got, 500);
      bool press_fwd = (g_result==R_FORWARD);
      send_key(50, 0, true);             // Shift_L release (NUL sentinel, consumed)
      pump_until(&got, 500);
      printf("S2 Shift tap      -> press=%s (release consumed->mode toggle)\n",
             press_fwd?"forward":"no-forward");
    }

    // --- S3: plain 'h' (daemon should commit or preedit, depending on mode) -
    { reset_result();
      send_key(43, 0, false);            // 'h'
      bool got=false; pump_until(&got, 1000);
      const char *w = g_result==R_COMMIT?"commit":g_result==R_PREEDIT?"preedit":
                     g_result==R_FORWARD?"forward":"consumed";
      printf("S3 h (mode A)     -> %-9s%s%s\n", w, g_text[0]?"  text='":"", g_text);
    }

    // --- S4: Ctrl+Space to switch mode (should be consumed, no key forward on the client) ---
    // Note: when switching modes the daemon flushes the undecided composing buffer as a Commit,
    //       so after the S3 preedit, pressing Ctrl+Space may make the client receive R_COMMIT
    //       (leftover flush); this is existing daemon behavior (SetChineseMode in server.rs
    //       flushes raw_buffer).
    //       Correct = receiving R_NONE (no leftover) or R_COMMIT (flush); wrong = receiving R_FORWARD.
    { reset_result();
      send_key(65, XCB_MOD_MASK_CONTROL, false); // Space + Ctrl toggle
      bool got=false; pump_until(&got, 500);
      bool ok = (g_result==R_NONE || g_result==R_COMMIT);
      printf("S4 Ctrl+Space     -> %-9s %s\n",
             ok?"consumed":"UNEXPECTED-FORWARD",
              g_result==R_COMMIT?"(daemon flushed composing buffer)":"");
    }

    // --- S5: plain 'h' again (mode is now inverted -> complements S3, should show the other path) ---
    { reset_result();
      send_key(43, 0, false);            // 'h'
      bool got=false; pump_until(&got, 1000);
      const char *w = g_result==R_COMMIT?"commit":g_result==R_PREEDIT?"preedit":
                     g_result==R_FORWARD?"forward":"consumed";
      printf("S5 h (mode B)     -> %-9s%s%s\n", w, g_text[0]?"  text='":"", g_text);
    }
    printf("\n(if S3/S5 are one commit and one preedit -> proves both EN-commit and ZH-preedit paths work)\n");
}

int main(void) {
    setvbuf(stdout, NULL, _IOLBF, 0);  // line buffering: correct ordering when stdout/stderr interleave
    if (!getenv("DISPLAY")) { fprintf(stderr, "no DISPLAY\n"); return 1; }

    int screen = 0;
    g_conn = xcb_connect(NULL, &screen);
    if (g_conn == NULL || xcb_connection_has_error(g_conn)) {
        fprintf(stderr, "xcb connect failed\n"); return 1;
    }
    xcb_screen_t *scr = xcb_aux_get_screen(g_conn, screen);
    if (!scr) return 1;

    // A dummy window acting as the client/focus window
    g_win = xcb_generate_id(g_conn);
    xcb_create_window(g_conn, XCB_COPY_FROM_PARENT, g_win, scr->root,
                      0, 0, 200, 100, 1, XCB_WINDOW_CLASS_INPUT_OUTPUT,
                      scr->root_visual, 0, NULL);
    uint32_t mask = XCB_EVENT_MASK_KEY_PRESS | XCB_EVENT_MASK_KEY_RELEASE;
    xcb_change_window_attributes(g_conn, g_win, XCB_CW_EVENT_MASK, &mask);
    xcb_map_window(g_conn, g_win);
    xcb_flush(g_conn);

    g_im = xcb_xim_create(g_conn, screen, "hukiime-xim");
    if (!g_im) { fprintf(stderr, "xcb_xim_create('hukiime-xim') failed\n"); return 1; }

    xcb_xim_im_callback cb = {0};
    cb.commit_string = on_commit;
    cb.forward_event = on_forward;
    cb.preedit_draw = on_preedit_draw;
    cb.preedit_start = NULL;
    cb.preedit_done = NULL;
    cb.sync = on_sync_cb;
    xcb_xim_set_im_callback(g_im, &cb, NULL);
    xcb_xim_set_log_handler(g_im, NULL);
    xcb_xim_set_use_utf8_string(g_im, true);

    if (!xcb_xim_open(g_im, NULL, true, NULL)) {
        fprintf(stderr, "xcb_xim_open failed (is the server 'hukiime-xim' running?)\n");
        return 1;
    }

    // The open protocol has three reply steps (OPEN_REPLY -> ENCODING_NEGOTIATION_REPLY
    // -> QUERY_EXTENSION_REPLY); imdkit's open_state must be advanced all the way to
    // DONE before create_ic is allowed through (otherwise it returns false directly).
    // These replies are only advanced via the local pump + xcb_xim_filter_event.
    // So this retry loop: pump first, then try create_ic; when the open is not complete
    // create_ic returns false, do not break, pump a round and try again.

    // Create the IC (synchronously waits for the callback)
    uint32_t style = XCB_IM_PreeditPosition | XCB_IM_StatusNothing;
    xcb_point_t spot = {0, 0};
    xcb_xim_nested_list nested =
        xcb_xim_create_nested_list(g_im, XCB_XIM_XNSpotLocation, &spot, NULL);
    for (int i = 0; i < 50 && !g_ic; i++) {
        // pump a round, letting the open protocol's 3 replies + any create_ic replies advance open_state / fire callbacks
        { int pw=0; while (pw < 50) {
              xcb_generic_event_t *ev = xcb_poll_for_event(g_conn);
              if (ev) { (void)xcb_xim_filter_event(g_im, ev); free(ev); }
              usleep(2000); pw += 2;
          }}
        // try create_ic. when open_state != DONE imdkit returns false;
        // returning true = the message is sent, the reply is handled in the pump loop below.
        bool sent = xcb_xim_create_ic(g_im, on_ic_created, NULL, XCB_XIM_XNInputStyle, &style,
                              XCB_XIM_XNClientWindow, &g_win,
                              XCB_XIM_XNFocusWindow, &g_win,
                              XCB_XIM_XNPreeditAttributes, &nested, NULL);
        fprintf(stderr, "[client] create_ic try=%d sent=%d\n", i, (int)sent);
        if (!sent) continue;      // the open is not complete yet, pump a round and retry (do not break)
        // sent -> pump and wait for CREATE_IC_REPLY (imdkit will call on_ic_created to set g_ic)
        { int pw=0; while (!g_ic && pw < 500) {
              xcb_generic_event_t *ev = xcb_poll_for_event(g_conn);
              if (ev) { (void)xcb_xim_filter_event(g_im, ev); free(ev); }
              usleep(2000); pw += 2;
          }}
        if (g_ic) break;
    }
    free(nested.data);
    if (!g_ic) { fprintf(stderr, "create_ic failed (no server response? check the server stderr)\n"); return 1; }
    printf("IC created, id=%u\n", g_ic);

    if (!xcb_xim_set_ic_focus(g_im, g_ic)) {
        fprintf(stderr, "set_ic_focus failed\n"); return 1;
    }
    // focus is a request (not a FORWARD_EVENT); the client-side im->current is held;
    // pump first so SET_IC_FOCUS_REPLY flows back and the client queue is released, before a forward can be sent.
    { bool ok=false; int w=0;
      while (!ok && w < 3000) {
          xcb_generic_event_t *ev = xcb_poll_for_event(g_conn);
          if (ev) { (void)xcb_xim_filter_event(g_im, ev); free(ev); }
          usleep(2000); w += 2;
      } }
    printf("IC focus set\n\n");

    main_scenarios();

    printf("\n");
    candidates_scenario();

    printf("\n");
    paging_scenario();

    printf("\n");
    editing_key_scenarios();

    xcb_xim_close(g_im);
    xcb_xim_destroy(g_im);
    xcb_disconnect(g_conn);
    return 0;
}
