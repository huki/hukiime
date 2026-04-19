#include <gtk/gtk.h>
#include <gtk/gtkimmodule.h>
#include <glib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>
#include <fcntl.h>

#define HUKIIME_TYPE_IM_CONTEXT (hukiime_im_context_get_type())
#define HUKIIME_IM_CONTEXT(obj) (G_TYPE_CHECK_INSTANCE_CAST((obj), HUKIIME_TYPE_IM_CONTEXT, HukiimeIMContext))

typedef struct _HukiimeIMContext HukiimeIMContext;
typedef struct _HukiimeIMContextClass HukiimeIMContextClass;

struct _HukiimeIMContext
{
    GtkIMContext parent;
    int sockfd;
    gboolean connected;
    gchar *preedit;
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
static void hukiime_im_context_get_preedit_string(GtkIMContext *ctx,
                                                  gchar **str, PangoAttrList **attrs, gint *cursor_pos);
static void handle_response(HukiimeIMContext *ctx, const gchar *json);

G_DEFINE_DYNAMIC_TYPE(HukiimeIMContext, hukiime_im_context, GTK_TYPE_IM_CONTEXT)

static void hukiime_im_context_class_init(HukiimeIMContextClass *klass)
{
    GtkIMContextClass *im_class = GTK_IM_CONTEXT_CLASS(klass);
    GObjectClass *obj_class = G_OBJECT_CLASS(klass);
    obj_class->finalize = hukiime_im_context_finalize;
    im_class->filter_keypress = hukiime_im_context_filter_keypress;
    im_class->focus_in = hukiime_im_context_focus_in;
    im_class->focus_out = hukiime_im_context_focus_out;
    im_class->reset = hukiime_im_context_reset;
    im_class->get_preedit_string = hukiime_im_context_get_preedit_string;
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

/* 送訊息並讀一行回應，回傳需要 g_free */
static gchar *send_message(HukiimeIMContext *ctx, const gchar *json)
{
    if (!ctx->connected)
    {
        if (!connect_to_daemon(ctx))
            return NULL;
    }
    gchar *msg = g_strdup_printf("%s\n", json);
    ssize_t written = write(ctx->sockfd, msg, strlen(msg));
    g_free(msg);
    if (written < 0)
    {
        disconnect_from_daemon(ctx);
        if (!connect_to_daemon(ctx))
            return NULL;
        msg = g_strdup_printf("%s\n", json);
        written = write(ctx->sockfd, msg, strlen(msg));
        g_free(msg);
        if (written < 0)
            return NULL;
    }

    /* 設定讀取 timeout 200ms */
    struct timeval tv = {0, 200000};
    setsockopt(ctx->sockfd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));

    /* 讀所有回應直到 timeout */
    GString *all_responses = g_string_new(NULL);
    GString *line = g_string_new(NULL);
    char ch;
    ssize_t n;

    while ((n = read(ctx->sockfd, &ch, 1)) == 1)
    {
        if (ch == '\n')
        {
            if (line->len > 0)
            {
                /* 處理這行回應 */
                handle_response(ctx, line->str);
                g_string_assign(line, "");
            }
        }
        else
        {
            g_string_append_c(line, ch);
        }
    }
    /* 處理最後沒有換行的殘留 */
    if (line->len > 0)
    {
        handle_response(ctx, line->str);
    }
    g_string_free(line, TRUE);
    g_string_free(all_responses, TRUE);

    return NULL; /* 已在迴圈裡直接 handle，不需要回傳 */
}

static void handle_response(HukiimeIMContext *ctx, const gchar *json)
{
    if (!json || json[0] == '\0')
        return;

    /* 判斷 type */
    if (strstr(json, "\"type\":\"commit\""))
    {
        const gchar *p = strstr(json, "\"text\":\"");
        if (p)
        {
            p += 8;
            /* 處理 unicode escape，例如 \u201d */
            GString *text = g_string_new(NULL);
            while (*p && *p != '"')
            {
                if (p[0] == '\\' && p[1] == 'u' && strlen(p) >= 6)
                {
                    gunichar uc = 0;
                    for (int i = 2; i < 6; i++)
                    {
                        uc <<= 4;
                        char c = p[i];
                        if (c >= '0' && c <= '9')
                            uc += c - '0';
                        else if (c >= 'a' && c <= 'f')
                            uc += c - 'a' + 10;
                        else if (c >= 'A' && c <= 'F')
                            uc += c - 'A' + 10;
                    }
                    gchar utf8[7];
                    gint len = g_unichar_to_utf8(uc, utf8);
                    utf8[len] = '\0';
                    g_string_append(text, utf8);
                    p += 6;
                }
                else if (p[0] == '\\' && p[1] == 'n')
                {
                    g_string_append_c(text, '\n');
                    p += 2;
                }
                else if (p[0] == '\\' && p[1] == '"')
                {
                    g_string_append_c(text, '"');
                    p += 2;
                }
                else if (p[0] == '\\' && p[1] == '\\')
                {
                    g_string_append_c(text, '\\');
                    p += 2;
                }
                else
                {
                    g_string_append_c(text, *p);
                    p++;
                }
            }
            g_free(ctx->preedit);
            ctx->preedit = g_strdup("");
            g_signal_emit_by_name(ctx, "preedit-changed");
            g_signal_emit_by_name(ctx, "commit", text->str);
            g_string_free(text, TRUE);
        }
    }
    else if (strstr(json, "\"type\":\"preedit\""))
    {
        const gchar *p = strstr(json, "\"text\":\"");
        if (p)
        {
            p += 8;
            const gchar *end = strchr(p, '"');
            if (end)
            {
                g_free(ctx->preedit);
                ctx->preedit = g_strndup(p, end - p);
                g_signal_emit_by_name(ctx, "preedit-changed");
            }
        }
    }
    else if (strstr(json, "\"type\":\"reset\""))
    {
        g_free(ctx->preedit);
        ctx->preedit = g_strdup("");
        g_signal_emit_by_name(ctx, "preedit-changed");
    }
    else if (strstr(json, "\"type\":\"delete_surrounding\""))
    {
        /* 解析 offset 決定是 Backspace 還是 Delete */
        const gchar *p = strstr(json, "\"offset\":");
        int offset = p ? atoi(p + 9) : -1;
        if (offset < 0)
        {
            gtk_im_context_delete_surrounding(GTK_IM_CONTEXT(ctx), -1, 1); /* Backspace */
        }
        else
        {
            gtk_im_context_delete_surrounding(GTK_IM_CONTEXT(ctx), 0, 1); /* Delete */
        }
    }
    else if (strstr(json, "\"type\":\"mode_changed\""))
    {
        /* 可以在這裡更新狀態列圖示 */
        g_printerr("hukiime: mode_changed\n");
    }
    /* show_candidates, none 暫時忽略 */
}

static void hukiime_im_context_init(HukiimeIMContext *ctx)
{
    ctx->sockfd = -1;
    ctx->connected = FALSE;
    ctx->preedit = g_strdup("");
}

static void hukiime_im_context_finalize(GObject *obj)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(obj);
    disconnect_from_daemon(ctx);
    g_free(ctx->preedit);
    G_OBJECT_CLASS(hukiime_im_context_parent_class)->finalize(obj);
}

static void hukiime_im_context_focus_in(GtkIMContext *im_ctx)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(im_ctx);
    connect_to_daemon(ctx);
    gchar *resp = send_message(ctx, "{\"type\":\"activate\"}");
    handle_response(ctx, resp);
    g_free(resp);
}

static void hukiime_im_context_focus_out(GtkIMContext *im_ctx)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(im_ctx);
    gchar *resp = send_message(ctx, "{\"type\":\"deactivate\"}");
    handle_response(ctx, resp);
    g_free(resp);
    disconnect_from_daemon(ctx);
}

static void hukiime_im_context_reset(GtkIMContext *im_ctx)
{
    HukiimeIMContext *ctx = HUKIIME_IM_CONTEXT(im_ctx);
    g_free(ctx->preedit);
    ctx->preedit = g_strdup("");
    g_signal_emit_by_name(ctx, "preedit-changed");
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
            attr->end_index = strlen(ctx->preedit);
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
    if (event->type != GDK_KEY_PRESS)
        return FALSE;

    guint keyval = event->keyval;
    gchar key_char = '\0';
    gboolean should_handle = TRUE;

    if (keyval == GDK_KEY_space)
        key_char = ' ';
    else if (keyval == GDK_KEY_BackSpace)
        key_char = '\x08';
    else if (keyval == GDK_KEY_Escape)
        key_char = '\x1b';
    else if (keyval == GDK_KEY_Return || keyval == GDK_KEY_KP_Enter)
        key_char = '\n';
    else if (keyval == GDK_KEY_Shift_L || keyval == GDK_KEY_Shift_R)
        key_char = '\x00';
    else if (keyval >= GDK_KEY_space && keyval <= GDK_KEY_asciitilde)
        key_char = (gchar)keyval;
    else
    {
        should_handle = FALSE;
    }

    if (!should_handle)
        return FALSE;

    gboolean ctrl = (event->state & GDK_CONTROL_MASK) != 0;
    gboolean shift = (event->state & GDK_SHIFT_MASK) != 0;
    gboolean alt = (event->state & GDK_MOD1_MASK) != 0;
    gboolean is_shift_only = (keyval == GDK_KEY_Shift_L || keyval == GDK_KEY_Shift_R);

    gchar *json = g_strdup_printf(
        "{\"type\":\"key_event\",\"key\":\"\\u%04x\","
        "\"modifiers\":{\"ctrl\":%s,\"shift\":%s,\"alt\":%s}}",
        (unsigned int)(unsigned char)key_char,
        ctrl ? "true" : "false",
        (shift || is_shift_only) ? "true" : "false",
        alt ? "true" : "false");

    send_message(ctx, json);
    g_free(json);
    return TRUE;
}

static const GtkIMContextInfo hukiime_info = {
    "hukiime",
    "虎崎輸入法",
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
    *contexts = info_list;
    *n_contexts = G_N_ELEMENTS(info_list);
}

G_MODULE_EXPORT GtkIMContext *im_module_create(const gchar *context_id)
{
    if (strcmp(context_id, "hukiime") == 0)
        return GTK_IM_CONTEXT(g_object_new(HUKIIME_TYPE_IM_CONTEXT, NULL));
    return NULL;
}
