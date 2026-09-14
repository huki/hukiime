// hukiime-xim E2E 測試 client（純自動化，不需 xdotool/GUI）。
//
// 用 imdkit client 庫（-lxcb-imdkit）連到本目錄的 im-hukiime-xim server，
// 建 IC + focus，然後「手工合成」xcb_key_press_event_t 經 xcb_xim_forward_event
// 送入 server。server 依 routing 決定：commit（daemon 送出）／forward（passthrough
// 回傳）／preedit（組字中）。client 端三個回呼（commit_string / forward_event /
// preedit_draw）分別記錄結果，pump X 事件讓 imdkit 庫自動回 SYNC ack（不會死鎖）。
//
// 用法：
//   DISPLAY=:1 ./im-hukiime-xim &        # 先起 server
//   DISPLAY=:1 ./test_xim_client          # 再跑 client
//
// 每個 scenario 的觀測結果會印出，由人對照 server routing 是否正確。
// 注意：daemon 的 zh/en 模式是「全域共享」且跨連線保留，所以這裡不斷言絕對模式，
//       而是用「Ctrl+Space 切一次模式」把 EN commit 與 ZH preedit 兩條路都在同一
//       次 run 內各自跑到一次（step 3 與 step 5 分處 toggle 兩側）。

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

// --- 觀測結果（每次 scenario 前清、pump 期間填） ---------------------------
typedef enum { R_NONE, R_COMMIT, R_FORWARD, R_PREEDIT, R_DONE } R;
static R g_result = R_NONE;
static char g_text[512] = "";
static uint16_t g_fwd_detail = 0;
static uint16_t g_fwd_state = 0;
// --- forward 累積記錄（一次場景內可能收到多筆 press+release）---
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

// --- callbacks（imdkit client 端） -----------------------------------------
static void on_commit(xcb_xim_t *im, xcb_xic_t ic, uint32_t flag, char *str,
                      uint32_t length, uint32_t *keysym, size_t nKeySym,
                      void *user_data) {
    (void)im; (void)ic; (void)flag; (void)keysym; (void)nKeySym; (void)user_data;
    if (g_result == R_NONE) {
        g_result = R_COMMIT;
        size_t n = length < sizeof(g_text) - 1 ? length : sizeof(g_text) - 1;
        memcpy(g_text, str, n);
        g_text[n] = '\0';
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
    (void)im; (void)ic; (void)user_data; // imdkit 庫自動 ack，這裡不需做事
}

// xcb_xim_create_ic 的 reply callback（server 回 CREATE_IC_REPLY 時 imdkit 調它）。
// callback 為 NULL 時 imdkit 收到 reply 也不會通知 client，所以 g_ic 永遠為 0 → create_ic 失敗
static void on_ic_created(xcb_xim_t *im, xcb_xic_t ic, void *user_data) {
    (void)im; (void)user_data;
    g_ic = ic;
    fprintf(stderr, "[client] got CREATE_IC_REPLY ic=%u\n", ic);
}

// --- 事件 pump：等回呼觸發或逾時 ------------------------------------------
static void pump_until(bool *got, int timeout_ms) {
    int waited = 0;
    while (waited < timeout_ms) {
        xcb_generic_event_t *ev = xcb_poll_for_event(g_conn);
        if (ev) {
            (void)xcb_xim_filter_event(g_im, ev); // 分出 XIM 訊息 → 觸發回呼 + auto-ack
            free(ev);
        }
        *got = (g_result != R_NONE);
        if (*got) return;
        usleep(2 * 1000);
        waited += 2;
    }
}

// 送一鍵（press 或 release）。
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

// 固定時長泵送（不管 g_result，純等 imdkit auto-ack 回流 + forward 回傳）。
static void pump_fixed(int ms) {
    int waited=0;
    while (waited < ms) {
        xcb_generic_event_t *ev = xcb_poll_for_event(g_conn);
        if (ev) { (void)xcb_xim_filter_event(g_im, ev); free(ev); }
        usleep(2000); waited += 2;
    }
}

// 送一個「真實按鍵」（press + release），統計 client 端收到幾筆 forward。
// 回傳 forward 筆數、並印出各筆 detail/state。
static int do_edit_key(const char *name, uint8_t code) {
    reset_result();
    send_key(code, 0, false);                    // press
    pump_fixed(350);                             // 等 SYNCHRONOUS forward 回傳 + auto-ack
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
    printf("== idle 編輯鍵 press+release forward 驗證（composing=false 路徑）==\n");
    printf("期望：每鍵 press+release 都 forward 給 app（client 應收到 2 筆同 detail）\n\n");

    // 清 composing：S5 留下 'h' 在 buffer（composing=true），先按 ESC 讓 daemon 發 Reset，
    // 之後 adapter ctx->composing=false， editing 鍵才走 idle forward 路徑。
    send_key(9, 0, false);   // ESC press  -> daemon reset（route_press 非 BS/Space/Del 列表，但 daemon 端 ESC = reset）
    pump_fixed(300);
    send_key(9, 0, true);   // ESC release（route_release 一律 forward）
    pump_fixed(300);

    // 直接用 keycode（US 鍵盤，見 AGENTS.md XIM notes #2）
    const uint8_t keymap[4] = { 22 /*BS*/, 65 /*Space*/, 119 /*Del*/, 23 /*Tab*/ };
    const char *names[4] = { "BackSpace", "Space", "Delete", "Tab" };
    for (int i=0;i<4;i++){
        int n = do_edit_key(names[i], keymap[i]);
        fprintf(stderr, "-> %s : %d forwards  (期望=2)\n\n", names[i], n);
    }
    printf("\n(每鍵 client 應各收到 2 筆 forward：press+release。少於 2 = release 被吃掉)\n");
}

static void main_scenarios(void) {
    printf("== hukiime-xim server routing E2E ==\n");
    printf("note: 開始前先確認 daemon socket 存在；模式為全域共享，跨連線保留。\n\n");

    // --- S1: Ctrl+C 組合鍵，任何模式都該 passthrough（forward）------------
    { reset_result();
      send_key(46, XCB_MOD_MASK_CONTROL, false);   // 'C' with Ctrl
      bool got=false; pump_until(&got, 800);
      printf("S1 Ctrl+C         -> %-9s%s%s\n",
             rname(g_result), g_text[0]?"  text='":"", g_text);
    }

    // --- S2: Shift 單獨 tap（press+release）→ press 該 forward、release 走 NUL
    { reset_result();
      send_key(50, 0, false);            // Shift_L press
      bool got=false; pump_until(&got, 500);
      bool press_fwd = (g_result==R_FORWARD);
      send_key(50, 0, true);             // Shift_L release (NUL sentinel, consumed)
      pump_until(&got, 500);
      printf("S2 Shift tap      -> press=%s (release consumed->mode toggle)\n",
             press_fwd?"forward":"no-forward");
    }

    // --- S3: 純 'h'（daemon 應 commit 或 preedit，依模式）----------------
    { reset_result();
      send_key(43, 0, false);            // 'h'
      bool got=false; pump_until(&got, 1000);
      const char *w = g_result==R_COMMIT?"commit":g_result==R_PREEDIT?"preedit":
                     g_result==R_FORWARD?"forward":"consumed";
      printf("S3 h (mode A)     -> %-9s%s%s\n", w, g_text[0]?"  text='":"", g_text);
    }

    // --- S4: Ctrl+Space 切模式（應被消費，client 端無 key forward）-----------
    // 註：daemon 在切模式時會把未決定的 composing buffer flush 成 Commit，
    //     所以 S3 preedit 後按 Ctrl+Space，client 可能收到 R_COMMIT（殘留 flush），
    //     這是 daemon 既有行為（server.rs SetChineseMode flush raw_buffer）。
    //     正確 = 收到 R_NONE（無殘留）或 R_COMMIT（flush）；錯誤 = 收到 R_FORWARD。
    { reset_result();
      send_key(65, XCB_MOD_MASK_CONTROL, false); // Space + Ctrl toggle
      bool got=false; pump_until(&got, 500);
      bool ok = (g_result==R_NONE || g_result==R_COMMIT);
      printf("S4 Ctrl+Space     -> %-9s %s\n",
             ok?"consumed":"UNEXPECTED-FORWARD",
              g_result==R_COMMIT?"(daemon flushed composing buffer)":"");
    }

    // --- S5: 純 'h' 再按一次（模式已相反 → 與 S3 互補，應看到另一條路）----
    { reset_result();
      send_key(43, 0, false);            // 'h'
      bool got=false; pump_until(&got, 1000);
      const char *w = g_result==R_COMMIT?"commit":g_result==R_PREEDIT?"preedit":
                     g_result==R_FORWARD?"forward":"consumed";
      printf("S5 h (mode B)     -> %-9s%s%s\n", w, g_text[0]?"  text='":"", g_text);
    }
    printf("\n(若 S3/S5 一個 commit、一個 preedit → 證明 EN-commit 與 ZH-preedit 兩條路都通)\n");
}

int main(void) {
    setvbuf(stdout, NULL, _IOLBF, 0);  // 行緩衝：stdout/stderr 交替輸出時順序才正確
    if (!getenv("DISPLAY")) { fprintf(stderr, "no DISPLAY\n"); return 1; }

    int screen = 0;
    g_conn = xcb_connect(NULL, &screen);
    if (g_conn == NULL || xcb_connection_has_error(g_conn)) {
        fprintf(stderr, "xcb connect failed\n"); return 1;
    }
    xcb_screen_t *scr = xcb_aux_get_screen(g_conn, screen);
    if (!scr) return 1;

    // 假窗口當 client/focus window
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
        fprintf(stderr, "xcb_xim_open failed (server 'hukiime-xim' 在跑嗎？)\n");
        return 1;
    }

    // open 協定有三步 reply（OPEN_REPLY → ENCODING_NEGOTIATION_REPLY → QUERY_EXTENSION_REPLY），
    // imdkit 的 open_state 要全部推進到 DONE 後 create_ic 才會放行（否則直接回 false）。
    // 這些 reply 需經本端 pump + xcb_xim_filter_event 才推進。
    // 所以這裡的 retry loop：先 pump，再試 create_ic；open 未完成時 create_ic 回 false，
    // 不 break，pump 一輪後再試。

    // 建 IC（同步等回呼）
    uint32_t style = XCB_IM_PreeditPosition | XCB_IM_StatusNothing;
    xcb_point_t spot = {0, 0};
    xcb_xim_nested_list nested =
        xcb_xim_create_nested_list(g_im, XCB_XIM_XNSpotLocation, &spot, NULL);
    for (int i = 0; i < 50 && !g_ic; i++) {
        // pump 一輪，讓 open 協定三步 reply + create_ic 的任何回傳推進 open_state / 觸發回呼
        { int pw=0; while (pw < 50) {
              xcb_generic_event_t *ev = xcb_poll_for_event(g_conn);
              if (ev) { (void)xcb_xim_filter_event(g_im, ev); free(ev); }
              usleep(2000); pw += 2;
          }}
        // 試 create_ic。open_state != DONE 時 imdkit 會回 false；
        // 傳回 true = 訊息已送，等 reply 在下面的 pump 迴圈裡處理。
        bool sent = xcb_xim_create_ic(g_im, on_ic_created, NULL, XCB_XIM_XNInputStyle, &style,
                              XCB_XIM_XNClientWindow, &g_win,
                              XCB_XIM_XNFocusWindow, &g_win,
                              XCB_XIM_XNPreeditAttributes, &nested, NULL);
        fprintf(stderr, "[client] create_ic try=%d sent=%d\n", i, (int)sent);
        if (!sent) continue;      // open 還沒走完，pump 一輪再試（不 break）
        // 已送出 → pump 等 CREATE_IC_REPLY（imdkit 會調 on_ic_created 設 g_ic）
        { int pw=0; while (!g_ic && pw < 500) {
              xcb_generic_event_t *ev = xcb_poll_for_event(g_conn);
              if (ev) { (void)xcb_xim_filter_event(g_im, ev); free(ev); }
              usleep(2000); pw += 2;
          }}
        if (g_ic) break;
    }
    free(nested.data);
    if (!g_ic) { fprintf(stderr, "create_ic 失敗（server 沒回應？查 server stderr）\n"); return 1; }
    printf("IC 建立完成 id=%u\n", g_ic);

    if (!xcb_xim_set_ic_focus(g_im, g_ic)) {
        fprintf(stderr, "set_ic_focus 失敗\n"); return 1;
    }
    // focus 是 request（非 FORWARD_EVENT），client 端 im->current 被占住；
    // 先 pump 讓 SET_IC_FOCUS_REPLY 回流、client 端 queue 解鎖，forward 才送得出。
    { bool ok=false; int w=0;
      while (!ok && w < 3000) {
          xcb_generic_event_t *ev = xcb_poll_for_event(g_conn);
          if (ev) { (void)xcb_xim_filter_event(g_im, ev); free(ev); }
          usleep(2000); w += 2;
      } }
    printf("IC focus 設定完成\n\n");

    main_scenarios();

    printf("\n");
    editing_key_scenarios();

    xcb_xim_close(g_im);
    xcb_xim_destroy(g_im);
    xcb_disconnect(g_conn);
    return 0;
}
