#include <gtk/gtk.h>
#include <gtk/gtkimmodule.h>
#include <glib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/poll.h>
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>
#include <fcntl.h>

/* ── global candidate window (vertical list) ─────────── */
static GtkWidget *g_candidate_window = NULL;
static GtkWidget *g_candidate_list   = NULL;

static void candidate_window_hide (void);

static void
candidate_window_ensure (void)
{
    if (g_candidate_window != NULL) return;

    g_candidate_window = gtk_window_new (GTK_WINDOW_POPUP);
    gtk_window_set_resizable (GTK_WINDOW (g_candidate_window), FALSE);
    gtk_window_set_skip_taskbar_hint (GTK_WINDOW (g_candidate_window), TRUE);
    gtk_window_set_skip_pager_hint   (GTK_WINDOW (g_candidate_window), TRUE);
    gtk_window_set_keep_above        (GTK_WINDOW (g_candidate_window), TRUE);
    gtk_window_set_accept_focus     (GTK_WINDOW (g_candidate_window), FALSE);
    gtk_window_set_focus_on_map     (GTK_WINDOW (g_candidate_window), FALSE);

    GtkCssProvider *css = gtk_css_provider_new ();
    gtk_css_provider_load_from_data (css,
        "window { background-color: rgba(0,0,0,0.85); border-radius: 4px; padding: 4px; }"
        "label  { color: white; font-size: 14px; }",
        -1, NULL);
    gtk_style_context_add_provider_for_screen (
        gdk_screen_get_default (),
        GTK_STYLE_PROVIDER (css),
        GTK_STYLE_PROVIDER_PRIORITY_APPLICATION);
    g_object_unref (css);

    g_candidate_list = gtk_box_new (GTK_ORIENTATION_VERTICAL, 2);
    gtk_container_add (GTK_CONTAINER (g_candidate_window), g_candidate_list);
}

static void
candidate_window_clear (void)
{
    if (g_candidate_list == NULL) return;
    GList *children = gtk_container_get_children (GTK_CONTAINER (g_candidate_list));
    for (GList *l = children; l; l = l->next)
        gtk_widget_destroy (GTK_WIDGET (l->data));
    g_list_free (children);
}

static void
candidate_window_add_row (const char *selkey, const char *cand)
{
    if (g_candidate_list == NULL) return;
    GtkWidget *row = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 8);
    GtkWidget *key_label  = gtk_label_new (selkey && selkey[0] ? selkey : " ");
    GtkWidget *cand_label = gtk_label_new (cand ? cand : "");
    gtk_label_set_xalign (GTK_LABEL (key_label), 0.0);
    gtk_label_set_xalign (GTK_LABEL (cand_label), 0.0);
    gtk_box_pack_start (GTK_BOX (row), key_label,  FALSE, FALSE, 0);
    gtk_box_pack_start (GTK_BOX (row), cand_label, FALSE, FALSE, 0);
    gtk_box_pack_start (GTK_BOX (g_candidate_list), row, FALSE, FALSE, 0);
}

static void
candidate_window_position (gint cursor_x, gint cursor_y, gint cursor_h)
{
    if (g_candidate_window == NULL || !gtk_widget_is_visible (g_candidate_window))
        return;

    GtkRequisition req;
    gtk_widget_get_preferred_size (g_candidate_window, NULL, &req);

    GdkDisplay *display = gdk_display_get_default ();
    GdkMonitor *monitor = gdk_display_get_monitor_at_point (display, cursor_x, cursor_y);
    if (!monitor) monitor = gdk_display_get_primary_monitor (display);
    GdkRectangle monitor_geo = {0, 0, 1920, 1080};
    if (monitor) gdk_monitor_get_geometry (monitor, &monitor_geo);
    gint sw = monitor_geo.x + monitor_geo.width;
    gint sh = monitor_geo.y + monitor_geo.height;

    gint wx = cursor_x;
    gint wy = cursor_y + cursor_h + 4;

    if (wx + req.width > sw)
        wx = sw - req.width - 4;
    if (wx < 0)
        wx = 0;

    if (wy + req.height > sh)
        wy = cursor_y - req.height - 4;
    if (wy < 0)
        wy = 0;

    gtk_window_move (GTK_WINDOW (g_candidate_window), wx, wy);
}

static void
candidate_window_show (const char *const *candidates, int n,
                       const char *selkeys, gboolean space_is_index0,
                       gint cursor_x, gint cursor_y, gint cursor_h)
{
    if (n == 0)
    {
        candidate_window_hide ();
        return;
    }

    candidate_window_ensure ();
    candidate_window_clear ();

    int slen = selkeys ? (int)strlen (selkeys) : 0;
    for (int i = 0; i < n && i < 10; i++)
    {
        char sk_buf[8];
        const char *sk = " ";
        if (space_is_index0)
        {
            if (i == 0)
                sk = "\xe2\x90\xa3";       /* space selects index 0 */
            else if (i - 1 < slen)
            {
                sk_buf[0] = selkeys[i - 1];
                sk_buf[1] = '\0';
                sk = sk_buf;
            }
        }
        else
        {
            if (i < slen)
            {
                sk_buf[0] = selkeys[i];
                sk_buf[1] = '\0';
                sk = sk_buf;
            }
        }
        candidate_window_add_row (sk, candidates[i]);
    }

    gtk_widget_show_all (g_candidate_window);
    candidate_window_position (cursor_x, cursor_y, cursor_h);
}

static void
candidate_window_hide (void)
{
    if (g_candidate_window != NULL)
        gtk_widget_hide (g_candidate_window);
}

/* Append JSON string content (up to closing quote) to text with \uXXXX unescaping.
 * Advances *pp past the closing quote on success. */
static void
json_append_unescaped (GString *text, const gchar **pp)
{
    const gchar *p = *pp;
    while (*p && *p != '"')
    {
        if (p[0] == '\\' && p[1] == 'u' && strlen(p) >= 6)
        {
            gunichar uc = 0;
            for (int i = 2; i < 6; i++)
            {
                uc <<= 4;
                char c = p[i];
                if (c >= '0' && c <= '9')      uc += c - '0';
                else if (c >= 'a' && c <= 'f') uc += c - 'a' + 10;
                else if (c >= 'A' && c <= 'F') uc += c - 'A' + 10;
            }
            gchar utf8[7];
            gint len = g_unichar_to_utf8 (uc, utf8);
            if (len > 0)
                g_string_append_len (text, utf8, len);
            p += 6;
        }
        else if (p[0] == '\\' && p[1])
        {
            /* B49: decode the standard JSON string escapes. serde_json
             * escapes '"' and '\' in every text value, so without this a
             * preedit/commit containing a backslash or quote gained a stray
             * backslash. Parity with the XIM adapter's json_extract_str. */
            char c = p[1];
            if      (c == 'n') g_string_append_c (text, '\n');
            else if (c == 't') g_string_append_c (text, '\t');
            else if (c == 'r') g_string_append_c (text, '\r');
            else               g_string_append_c (text, c);
            p += 2;
        }
        else
        {
            g_string_append_c (text, *p);
            p++;
        }
    }
    if (*p == '"')
        p++;
    *pp = p;
}

#define HUKIIME_TYPE_IM_CONTEXT (hukiime_im_context_get_type())
#define HUKIIME_IM_CONTEXT(obj) (G_TYPE_CHECK_INSTANCE_CAST((obj), HUKIIME_TYPE_IM_CONTEXT, HukiimeIMContext))

typedef struct _HukiimeIMContext HukiimeIMContext;
typedef struct _HukiimeIMContextClass HukiimeIMContextClass;

struct _HukiimeIMContext {
    GtkIMContext parent;
    int sockfd;
    gboolean connected;
    gchar *preedit;
    gchar selkeys[32];
    gboolean space_is_index0;
    gboolean shift_pending;
    gboolean chinese_mode;      /* local mirror of daemon's mode (synced via mode_changed) */
    gboolean composing;         /* daemon has an active buffer / candidates (synced via preedit) */
    GdkWindow   *client_window;
    GdkRectangle cursor_area;      /* screen coordinates */
    gboolean has_cursor_area;
    guint deactivate_timer;        /* debounce: pending focus_out timer id */
};

struct _HukiimeIMContextClass
{
    GtkIMContextClass parent_class;
};

static void hukiime_im_context_class_init(HukiimeIMContextClass *klass);
static void hukiime_im_context_class_finalize(HukiimeIMContextClass *klass);
static void hukiime_im_context_init(HukiimeIMContext *ctx);
static void hukiime_im_context_finalize(GObject *obj);
static gboolean hukiime_im_context_filter_keypress(GtkIMContext *ctx, GdkEventKey *event);
static void hukiime_im_context_focus_in(GtkIMContext *ctx);
static void hukiime_im_context_focus_out(GtkIMContext *ctx);
static void hukiime_im_context_reset(GtkIMContext *ctx);
static void hukiime_im_context_set_client_window(GtkIMContext *ctx, GdkWindow *window);
static void hukiime_im_context_set_cursor_location(GtkIMContext *ctx, GdkRectangle *area);
static void hukiime_im_context_get_preedit_string(GtkIMContext *ctx,
                                                  gchar **str, PangoAttrList **attrs, gint *cursor_pos);
static void handle_response(HukiimeIMContext *ctx, const gchar *json);

G_DEFINE_DYNAMIC_TYPE(HukiimeIMContext, hukiime_im_context, GTK_TYPE_IM_CONTEXT)

static void hukiime_im_context_class_init(HukiimeIMContextClass *klass)
{
    GtkIMContextClass *im_class = GTK_IM_CONTEXT_CLASS(klass);
    GObjectClass *obj_class = G_OBJECT_CLASS(klass);
    obj_class->finalize = hukiime_im_context_finalize;
    im_class->filter_keypress      = hukiime_im_context_filter_keypress;
    im_class->focus_in             = hukiime_im_context_focus_in;
    im_class->focus_out            = hukiime_im_context_focus_out;
    im_class->reset                = hukiime_im_context_reset;
    im_class->set_client_window    = hukiime_im_context_set_client_window;
    im_class->set_cursor_location  = hukiime_im_context_set_cursor_location;
    im_class->get_preedit_string   = hukiime_im_context_get_preedit_string;
}

static void hukiime_im_context_class_finalize(HukiimeIMContextClass *klass)
{
    (void)klass;
}

static gchar *get_socket_path(void)
{
    uid_t uid = getuid();
    return g_strdup_printf("/run/user/%d/hukiime.sock", uid);
}

static gboolean connect_to_daemon(HukiimeIMContext *ctx)
{
    if (ctx->connected)
        return TRUE;
    ctx->sockfd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (ctx->sockfd < 0)
        return FALSE;
    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    gchar *path = get_socket_path();
    strncpy(addr.sun_path, path, sizeof(addr.sun_path) - 1);
    g_free(path);
    if (connect(ctx->sockfd, (struct sockaddr *)&addr, sizeof(addr)) < 0)
    {
        close(ctx->sockfd);
        ctx->sockfd = -1;
        return FALSE;
    }
    ctx->connected = TRUE;
    return TRUE;
}

static void disconnect_from_daemon(HukiimeIMContext *ctx)
{
    if (ctx->sockfd >= 0)
    {
        close(ctx->sockfd);
        ctx->sockfd = -1;
    }
    ctx->connected = FALSE;
}

/* Read server batches until we consume this request's **reply** batch.

 * Protocol (post "reply marker" fix): the daemon marks the batch that is a
 * reply to our request with a leading `{"type":"reply"}` line; any batch that
 * is a server-initiated **push** (tray mode flip, hot reload) has no such
 * marker. Both kinds end with the `{"type":"none"}` sentinel. Reading one
 * sentinel-terminated batch per batch — rather than "first sentinel = done" —
 * is what stops a push queued ahead of our reply from being mistaken for it
 * (the one-key lag / off-by-one desync). Push batches are applied inline and
 * we keep waiting; we stop only after the first `reply`-led batch. */
static void read_and_apply_reply(HukiimeIMContext *ctx)
{
    while (ctx->connected)
    {
        /* -- first line of the next batch -- */
        GString *first = g_string_new(NULL);
        char ch;
        int got_first = 0;
        while (read(ctx->sockfd, &ch, 1) == 1)
        {
            if (ch == '\n') { got_first = 1; break; }
            g_string_append_c(first, ch);
        }
        if (!got_first)
        {
            if (first->len > 0)
                handle_response(ctx, first->str);
            g_string_free(first, TRUE);
            return; /* EOF / error: stop reading */
        }

        int is_reply = first->len > 0 && strstr(first->str, "\"type\":\"reply\"") != NULL;

        /* First line of a push batch is a payload → apply it. The reply
         * marker line itself is not applied. */
        if (first->len > 0 && !is_reply)
            handle_response(ctx, first->str);
        g_string_free(first, TRUE);

        /* -- remainder of this batch, up to its `none` sentinel -- */
        int batch_done = 0;
        while (!batch_done)
        {
            GString *line = g_string_new(NULL);
            int got = 0;
            while (read(ctx->sockfd, &ch, 1) == 1)
            {
                if (ch == '\n') { got = 1; break; }
                g_string_append_c(line, ch);
            }
            if (!got)
            {
                if (line->len > 0)
                    handle_response(ctx, line->str);
                g_string_free(line, TRUE);
                return; /* EOF / error mid-batch */
            }
            int is_none = line->len > 0 && strstr(line->str, "\"type\":\"none\"") != NULL;
            if (line->len > 0 && !is_none)
                handle_response(ctx, line->str);
            g_string_free(line, TRUE);
            if (is_none)
                batch_done = 1;
        }

        /* One batch consumed: stop iff it was our reply; otherwise it was a
         * push, so keep waiting for the real reply. */
        if (is_reply)
            return;
    }
}

static gchar *send_message(HukiimeIMContext *ctx, const gchar *json)
{
    if (!ctx->connected)
    {
        if (!connect_to_daemon(ctx))
            return NULL;
    }
    gchar *msg = g_strdup_printf("%s\n", json);
    /* MSG_NOSIGNAL: a dead daemon socket must return EPIPE, not raise
     * SIGPIPE and kill the host application (daemon restart safety). */
    ssize_t written = send(ctx->sockfd, msg, strlen(msg), MSG_NOSIGNAL);
    g_free(msg);
    if (written < 0)
    {
        disconnect_from_daemon(ctx);
        if (!connect_to_daemon(ctx))
            return NULL;
        msg = g_strdup_printf("%s\n", json);
        written = send(ctx->sockfd, msg, strlen(msg), MSG_NOSIGNAL);
        g_free(msg);
        if (written < 0)
            return NULL;
    }

    /* Long failsafe only — normal termination is via the per-batch
     * `{"type":"none"}` sentinels read in `read_and_apply_reply`. */
    struct timeval tv = {5, 0};
    setsockopt(ctx->sockfd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));

    read_and_apply_reply(ctx);
    return NULL;
}

static void handle_response(HukiimeIMContext *ctx, const gchar *json)
{
    if (!json || json[0] == '\0')
        return;

    if (strstr(json, "\"type\":\"commit\""))
    {
        const gchar *p = strstr(json, "\"text\":\"");
        if (p)
        {
            p += 8;
            GString *text = g_string_new(NULL);
            json_append_unescaped(text, &p);
            g_signal_emit_by_name(ctx, "commit", text->str);
            g_string_free(text, TRUE);
        }
        g_free(ctx->preedit);
        ctx->preedit = g_strdup("");
        ctx->composing = FALSE;
        g_signal_emit_by_name(ctx, "preedit-changed");
        candidate_window_hide();
    }
    else if (strstr(json, "\"type\":\"preedit\""))
    {
        const gchar *p = strstr(json, "\"text\":\"");
        g_free(ctx->preedit);
        if (p)
        {
            p += 8;
            GString *text = g_string_new(NULL);
            json_append_unescaped(text, &p);
            ctx->preedit = g_strdup(text->str);
            g_string_free(text, TRUE);
        }
        else
        {
            ctx->preedit = g_strdup("");
        }
        ctx->composing = ctx->preedit && ctx->preedit[0] != '\0';
        g_signal_emit_by_name(ctx, "preedit-changed");
        /* B45: a preedit-only update means this buffer has no candidates, so a
         * stale list must not stay on screen. Parity with Wayland (lib.rs) and
         * XIM: a show_candidates later in the same batch re-shows it. */
        candidate_window_hide();
    }
    else if (strstr(json, "\"type\":\"reset\""))
    {
        g_free(ctx->preedit);
        ctx->preedit = g_strdup("");
        ctx->composing = FALSE;
        g_signal_emit_by_name(ctx, "preedit-changed");
        candidate_window_hide();
    }
    else if (strstr(json, "\"type\":\"delete_surrounding\""))
    {
        const gchar *p = strstr(json, "\"offset\":");
        gint offset = -1;
        if (p) offset = atoi(p + 9);
        gboolean result = FALSE;
        g_signal_emit_by_name(ctx, "delete-surrounding", offset < 0 ? -1 : 0, 1, &result);
    }
    else if (strstr(json, "\"type\":\"mode_changed\""))
    {
        if (strstr(json, "\"chinese\":true"))
            ctx->chinese_mode = TRUE;
        else if (strstr(json, "\"chinese\":false"))
            ctx->chinese_mode = FALSE;
    }
    else if (strstr(json, "\"type\":\"config\""))
    {
        const gchar *p = strstr(json, "\"selkeys\":[");
        if (p) {
            p += 11;
            int idx = 0;
            ctx->selkeys[0] = '\0';
            while (*p && *p != ']' && idx < 31) {
                if (*p == '"') {
                    p++;
                    if (*p == '\\') {
                        p++;
                        ctx->selkeys[idx++] = *p;
                        p++;
                    } else if (*p != '"') {
                        ctx->selkeys[idx++] = *p;
                        p++;
                    }
                    while (*p && *p != '"') p++;
                    if (*p == '"') p++;
                } else {
                    p++;
                }
            }
            ctx->selkeys[idx] = '\0';
        }
        if (strstr(json, "\"space_is_index0\":true"))
            ctx->space_is_index0 = TRUE;
        else if (strstr(json, "\"space_is_index0\":false"))
            ctx->space_is_index0 = FALSE;
    }
    else if (strstr(json, "\"type\":\"show_candidates\""))
    {
        /* collect raw candidates (labels resolved on the view side) */
        gchar *cands[10] = {0};
        int n = 0;
        const gchar *p = strstr(json, "\"candidates\":[");
        if (p) {
            p += 14;
            while (*p && *p != ']' && n < 10) {
                if (*p == '"') {
                    p++;
                    GString *text = g_string_new(NULL);
                    json_append_unescaped(text, &p);
                    cands[n++] = g_string_free(text, FALSE);
                } else {
                    p++;
                }
            }
        }
        if (n > 0) {
            gint cx = 0, cy = 0, ch = 20;
            if (ctx->has_cursor_area) {
                cx = ctx->cursor_area.x;
                cy = ctx->cursor_area.y;
                ch = ctx->cursor_area.height;
            }
            candidate_window_show((const char *const *)cands, n, ctx->selkeys, ctx->space_is_index0, cx, cy, ch);
        } else {
            candidate_window_hide();
        }
        for (int i = 0; i < n; i++)
            g_free(cands[i]);
    }
}

static void hukiime_im_context_init(HukiimeIMContext *ctx)
{
    ctx->sockfd = -1;
    ctx->connected = FALSE;
    ctx->preedit = g_strdup("");
    strncpy(ctx->selkeys, "'[]-\\\"{}_ ", sizeof(ctx->selkeys) - 1);
    ctx->space_is_index0 = TRUE;
    ctx->shift_pending = FALSE;
    ctx->chinese_mode = FALSE;
    ctx->composing = FALSE;
    ctx->client_window = NULL;
    memset(&ctx->cursor_area, 0, sizeof(ctx->cursor_area));
    ctx->has_cursor_area = FALSE;
    ctx->deactivate_timer = 0;
}

static void hukiime_im_context_finalize(GObject *obj)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(obj);
    if (ctx->deactivate_timer) {
        g_source_remove(ctx->deactivate_timer);
        ctx->deactivate_timer = 0;
    }
    disconnect_from_daemon(ctx);
    if (ctx->client_window) { g_object_unref(ctx->client_window); ctx->client_window = NULL; }
    g_free(ctx->preedit);
    G_OBJECT_CLASS(hukiime_im_context_parent_class)->finalize(obj);
}

static void hukiime_im_context_set_client_window(GtkIMContext *im_ctx, GdkWindow *window)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(im_ctx);
    if (ctx->client_window) g_object_unref(ctx->client_window);
    ctx->client_window = window ? g_object_ref(window) : NULL;
}

static void hukiime_im_context_set_cursor_location(GtkIMContext *im_ctx, GdkRectangle *area)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(im_ctx);
    if (!area) return;

    /* convert widget-relative coords to screen coords */
    GdkWindow *gdk_window = HUKIIME_IM_CONTEXT(im_ctx)->client_window;

    if (gdk_window) {
        gint root_x = 0, root_y = 0;
        gdk_window_get_root_coords(gdk_window, area->x, area->y, &root_x, &root_y);
        ctx->cursor_area.x      = root_x;
        ctx->cursor_area.y      = root_y;
        ctx->cursor_area.width  = area->width;
        ctx->cursor_area.height = area->height;
    } else {
        ctx->cursor_area = *area;
    }
    ctx->has_cursor_area = TRUE;

    /* if candidate window is visible, reposition it immediately */
    candidate_window_position (ctx->cursor_area.x, ctx->cursor_area.y, ctx->cursor_area.height);
}

static gboolean deactivate_timeout(gpointer user_data)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(user_data);
    ctx->deactivate_timer = 0;
    send_message(ctx, "{\"type\":\"deactivate\"}");
    candidate_window_hide();
    disconnect_from_daemon(ctx);
    return G_SOURCE_REMOVE;
}

static void hukiime_im_context_focus_in(GtkIMContext *im_ctx)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(im_ctx);
    if (ctx->deactivate_timer) {
        /* focus came back before deactivate fired — cancel it */
        g_source_remove(ctx->deactivate_timer);
        ctx->deactivate_timer = 0;
        return;
    }
    connect_to_daemon(ctx);
    send_message(ctx, "{\"type\":\"activate\"}");
}

static void hukiime_im_context_focus_out(GtkIMContext *im_ctx)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(im_ctx);
    if (ctx->deactivate_timer)
        g_source_remove(ctx->deactivate_timer);
    /* debounce: send deactivate only if focus doesn't return within 80ms */
    ctx->deactivate_timer = g_timeout_add(80, deactivate_timeout, ctx);
}

static void hukiime_im_context_reset(GtkIMContext *im_ctx)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(im_ctx);
    g_free(ctx->preedit);
    ctx->preedit = g_strdup("");
    g_signal_emit_by_name(ctx, "preedit-changed");
    candidate_window_hide();
}

static void hukiime_im_context_get_preedit_string(
    GtkIMContext *im_ctx,
    gchar **str,
    PangoAttrList **attrs,
    gint *cursor_pos)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(im_ctx);
    if (str)
        *str = g_strdup(ctx->preedit ? ctx->preedit : "");
    if (attrs)
    {
        *attrs = pango_attr_list_new();
        if (ctx->preedit && *ctx->preedit)
        {
            PangoAttribute *attr = pango_attr_underline_new(PANGO_UNDERLINE_SINGLE);
            attr->start_index = 0;
            attr->end_index   = strlen(ctx->preedit);
            pango_attr_list_insert(*attrs, attr);
        }
    }
    if (cursor_pos)
        *cursor_pos = ctx->preedit ? g_utf8_strlen(ctx->preedit, -1) : 0;
}

static gboolean hukiime_im_context_filter_keypress(
    GtkIMContext *im_ctx,
    GdkEventKey *event)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(im_ctx);
    gboolean is_shift_key = (event->keyval == GDK_KEY_Shift_L ||
                             event->keyval == GDK_KEY_Shift_R);

    if (event->type == GDK_KEY_RELEASE) {
        if (is_shift_key && ctx->shift_pending) {
            ctx->shift_pending = FALSE;
            send_message(ctx,
                "{\"type\":\"key_event\",\"key\":\"\\u0000\","
                "\"modifiers\":{\"ctrl\":false,\"shift\":true,\"alt\":false}}");
            return TRUE;
        }
        ctx->shift_pending = FALSE;
        return FALSE;
    }

    if (event->type != GDK_KEY_PRESS)
        return FALSE;

    guint keyval = event->keyval;
    gchar key_char = '\0';
    gboolean should_handle = TRUE;

    gboolean ctrl = (event->state & GDK_CONTROL_MASK) != 0;
    gboolean alt  = (event->state & GDK_MOD1_MASK)    != 0;

    /* Ctrl+Space → toggle Chinese mode */
    if (ctrl && keyval == GDK_KEY_space) {
        gchar *json = g_strdup_printf(
            "{\"type\":\"set_chinese_mode\",\"chinese\":%s}",
            ctx->chinese_mode ? "false" : "true");
        send_message(ctx, json);
        g_free(json);
        return TRUE;
    }

    /* Ctrl/Alt combos pass through */
    if (ctrl || alt) return FALSE;

    /* Enter/ESC/Delete while idle go straight to the app (avoids daemon
     * swallowing the event; matches Wayland adapter routing). */
    if (keyval == GDK_KEY_Return || keyval == GDK_KEY_KP_Enter ||
        keyval == GDK_KEY_Escape || keyval == GDK_KEY_Delete ||
        keyval == GDK_KEY_BackSpace)
    {
        if (!(ctx->chinese_mode && ctx->composing))
            return FALSE;
    }

    if      (keyval == GDK_KEY_space)                          key_char = ' ';
    else if (keyval == GDK_KEY_BackSpace)                      key_char = '\x08';
    else if (keyval == GDK_KEY_Escape)                         key_char = '\x1b';
    else if (keyval == GDK_KEY_Return || keyval == GDK_KEY_KP_Enter)
                                                               key_char = '\n';
    else if (keyval == GDK_KEY_Delete)                         key_char = '\x7f';
    else if (keyval == GDK_KEY_Page_Up) {
        send_message(ctx, "{\"type\":\"page_up\"}");
        return TRUE;
    }
    else if (keyval == GDK_KEY_Page_Down) {
        send_message(ctx, "{\"type\":\"page_down\"}");
        return TRUE;
    }
    else if (is_shift_key) {
        ctx->shift_pending = TRUE;
        return FALSE;
    }
    else if (keyval >= GDK_KEY_space && keyval <= GDK_KEY_asciitilde)
        key_char = (gchar)keyval;
    else
        should_handle = FALSE;

    if (!should_handle) return FALSE;

    if (!is_shift_key) ctx->shift_pending = FALSE;

    gboolean shift = (event->state & GDK_SHIFT_MASK) != 0;

    gchar *json = g_strdup_printf(
        "{\"type\":\"key_event\",\"key\":\"\\u%04x\","
        "\"modifiers\":{\"ctrl\":false,\"shift\":%s,\"alt\":false}}",
        (unsigned int)(unsigned char)key_char,
        shift ? "true" : "false");

    send_message(ctx, json);
    g_free(json);
    return TRUE;
}

static const GtkIMContextInfo hukiime_info = {
    "hukiime",
    "Hukiime IME",
    "hukiime",
    "",
    "zh_TW:zh:*",
};

static const GtkIMContextInfo *info_list[] = {&hukiime_info};

G_MODULE_EXPORT void im_module_init(GTypeModule *module)
{
    hukiime_im_context_register_type(module);
}

G_MODULE_EXPORT void im_module_exit(void) {}

G_MODULE_EXPORT void im_module_list(
    const GtkIMContextInfo ***contexts, int *n_contexts)
{
    *contexts  = info_list;
    *n_contexts = G_N_ELEMENTS(info_list);
}

G_MODULE_EXPORT GtkIMContext *im_module_create(const gchar *context_id)
{
    if (strcmp(context_id, "hukiime") == 0)
        return GTK_IM_CONTEXT(g_object_new(HUKIIME_TYPE_IM_CONTEXT, NULL));
    return NULL;
}
