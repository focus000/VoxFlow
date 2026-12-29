#include <ibus.h>
#include "voxflow.h"

#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#define VOXFLOW_UNDO_WINDOW_MS 4000ull
#define VOXFLOW_WATCH_WINDOW_MS 15000ull

typedef enum {
    VF_IBUS_PHASE_IDLE = 0,
    VF_IBUS_PHASE_CAPTURING = 1,
    VF_IBUS_PHASE_LATCHED = 2,
    VF_IBUS_PHASE_POLISHING = 3
} VfIBusPhase;

#define IBUS_TYPE_VOXFLOW_ENGINE (ibus_voxflow_engine_get_type())
#define IBUS_VOXFLOW_ENGINE(obj) \
    (G_TYPE_CHECK_INSTANCE_CAST((obj), IBUS_TYPE_VOXFLOW_ENGINE, IBusVoxFlowEngine))

typedef struct _IBusVoxFlowEngine IBusVoxFlowEngine;
typedef struct _IBusVoxFlowEngineClass IBusVoxFlowEngineClass;

struct _IBusVoxFlowEngine {
    IBusEngine parent;
    int sock_fd;
    GIOChannel *io_channel;
    guint io_watch_id;
    GString *read_buf;
    gchar *surrounding_utf8;
    guint surrounding_cursor;
    guint surrounding_anchor;
    gchar *last_observed_surrounding;
    guint input_purpose;
    guint input_hints;
    guint custom_trigger_keyval;
    gboolean trigger_held;
    gboolean preedit_visible;
    gboolean active_is_secure;
    gboolean watch_is_secure;
    VfIBusPhase phase;
    guint64 last_commit_ms;
    guint64 watch_until_ms;
    guint undo_stages_remaining;
};

struct _IBusVoxFlowEngineClass {
    IBusEngineClass parent;
};

GType ibus_voxflow_engine_get_type(void);

G_DEFINE_TYPE(IBusVoxFlowEngine, ibus_voxflow_engine, IBUS_TYPE_ENGINE)

static guint64 monotonic_millis(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (guint64)ts.tv_sec * 1000ull + (guint64)(ts.tv_nsec / 1000000L);
}

static gchar *resolve_socket_path(void) {
    const char *env_sock = getenv("VOXFLOW_SOCKET");
    if (env_sock && env_sock[0] != '\0') {
        return g_strdup(env_sock);
    }
    const char *xdg_rt = getenv("XDG_RUNTIME_DIR");
    if (xdg_rt && xdg_rt[0] != '\0') {
        struct stat st;
        if (stat(xdg_rt, &st) == 0 && S_ISDIR(st.st_mode)) {
            return g_strdup_printf("%s/voxflow.sock", xdg_rt);
        }
    }
    return g_strdup_printf("/tmp/voxflow-%u.sock", (unsigned int)geteuid());
}

static void json_append_escaped(GString *dst, const char *utf8) {
    if (!utf8) {
        return;
    }
    for (const unsigned char *p = (const unsigned char *)utf8; *p != '\0'; ++p) {
        unsigned char c = *p;
        switch (c) {
            case '"':
                g_string_append(dst, "\\\"");
                break;
            case '\\':
                g_string_append(dst, "\\\\");
                break;
            case '\b':
                g_string_append(dst, "\\b");
                break;
            case '\f':
                g_string_append(dst, "\\f");
                break;
            case '\n':
                g_string_append(dst, "\\n");
                break;
            case '\r':
                g_string_append(dst, "\\r");
                break;
            case '\t':
                g_string_append(dst, "\\t");
                break;
            default:
                if (c < 0x20u) {
                    g_string_append_printf(dst, "\\u%04x", (unsigned int)c);
                } else {
                    g_string_append_c(dst, (gchar)c);
                }
                break;
        }
    }
}

static const char *json_find_field_value(const char *json, const char *key) {
    if (!json || !key) {
        return NULL;
    }
    char pattern[128];
    int pat_len = snprintf(pattern, sizeof(pattern), "\"%s\"", key);
    if (pat_len <= 0 || (size_t)pat_len >= sizeof(pattern)) {
        return NULL;
    }
    const char *cursor = json;
    while ((cursor = strstr(cursor, pattern)) != NULL) {
        const char *after = cursor + pat_len;
        while (*after == ' ' || *after == '\t') {
            ++after;
        }
        if (*after == ':') {
            ++after;
            while (*after == ' ' || *after == '\t') {
                ++after;
            }
            return after;
        }
        cursor += pat_len;
    }
    return NULL;
}

static bool parse_hex4_u32(const char *p, uint32_t *out) {
    uint32_t val = 0;
    for (int i = 0; i < 4; ++i) {
        char c = p[i];
        if (c == '\0') {
            return false;
        }
        val <<= 4;
        if (c >= '0' && c <= '9') {
            val |= (uint32_t)(c - '0');
        } else if (c >= 'a' && c <= 'f') {
            val |= (uint32_t)(10 + (c - 'a'));
        } else if (c >= 'A' && c <= 'F') {
            val |= (uint32_t)(10 + (c - 'A'));
        } else {
            return false;
        }
    }
    *out = val;
    return true;
}

static gchar *json_extract_string(const char *json, const char *key) {
    const char *p = json_find_field_value(json, key);
    if (!p || *p != '"') {
        return NULL;
    }
    ++p;
    GString *out = g_string_sized_new(64);
    while (*p != '\0') {
        char c = *p++;
        if (c == '"') {
            return g_string_free(out, FALSE);
        }
        if (c == '\\') {
            char esc = *p;
            if (esc == '\0') {
                break;
            }
            ++p;
            switch (esc) {
                case '"':
                case '\\':
                case '/':
                    g_string_append_c(out, esc);
                    break;
                case 'b':
                    g_string_append_c(out, '\b');
                    break;
                case 'f':
                    g_string_append_c(out, '\f');
                    break;
                case 'n':
                    g_string_append_c(out, '\n');
                    break;
                case 'r':
                    g_string_append_c(out, '\r');
                    break;
                case 't':
                    g_string_append_c(out, '\t');
                    break;
                case 'u': {
                    uint32_t cp = 0;
                    if (!parse_hex4_u32(p, &cp)) {
                        g_string_free(out, TRUE);
                        return NULL;
                    }
                    p += 4;
                    if (cp >= 0xD800u && cp <= 0xDBFFu && p[0] == '\\' && p[1] == 'u') {
                        uint32_t lo = 0;
                        if (parse_hex4_u32(p + 2, &lo) && lo >= 0xDC00u && lo <= 0xDFFFu) {
                            p += 6;
                            cp = 0x10000u + (((cp - 0xD800u) << 10) | (lo - 0xDC00u));
                        }
                    }
                    g_string_append_unichar(out, (gunichar)cp);
                    break;
                }
                default:
                    g_string_append_c(out, esc);
                    break;
            }
        } else {
            g_string_append_c(out, c);
        }
    }
    g_string_free(out, TRUE);
    return NULL;
}

static bool json_extract_u64(const char *json, const char *key, guint64 *out_val) {
    const char *p = json_find_field_value(json, key);
    if (!p || !isdigit((unsigned char)*p)) {
        return false;
    }
    guint64 val = 0;
    while (isdigit((unsigned char)*p)) {
        val = val * 10ull + (guint64)(*p - '0');
        ++p;
    }
    *out_val = val;
    return true;
}

static bool json_extract_bool(const char *json, const char *key, bool *out_val) {
    const char *p = json_find_field_value(json, key);
    if (!p) {
        return false;
    }
    if (strncmp(p, "true", 4) == 0) {
        *out_val = true;
        return true;
    }
    if (strncmp(p, "false", 5) == 0) {
        *out_val = false;
        return true;
    }
    return false;
}

static void engine_clear_preedit_ui(IBusVoxFlowEngine *self) {
    IBusText *empty = ibus_text_new_from_static_string("");
    ibus_engine_update_preedit_text_with_mode(
        IBUS_ENGINE(self),
        empty,
        0,
        FALSE,
        IBUS_ENGINE_PREEDIT_CLEAR
    );
    ibus_engine_hide_preedit_text(IBUS_ENGINE(self));
    self->preedit_visible = FALSE;
}

static void engine_disconnect_socket(IBusVoxFlowEngine *self) {
    if (self->io_watch_id != 0) {
        g_source_remove(self->io_watch_id);
        self->io_watch_id = 0;
    }
    if (self->io_channel) {
        g_io_channel_unref(self->io_channel);
        self->io_channel = NULL;
    }
    if (self->sock_fd >= 0) {
        close(self->sock_fd);
        self->sock_fd = -1;
    }
    if (self->read_buf) {
        g_string_truncate(self->read_buf, 0);
    }
    self->trigger_held = FALSE;
    self->phase = VF_IBUS_PHASE_IDLE;
}

static gboolean engine_send_json_line(IBusVoxFlowEngine *self, const char *line);
static gboolean engine_ensure_connected(IBusVoxFlowEngine *self);

static void engine_handle_daemon_line(IBusVoxFlowEngine *self, const char *line) {
    gchar *event = json_extract_string(line, "event");
    if (!event) {
        return;
    }

    if (strcmp(event, "set_preedit") == 0) {
        gchar *text = json_extract_string(line, "text");
        if (!text || text[0] == '\0') {
            engine_clear_preedit_ui(self);
            g_free(text);
            g_free(event);
            return;
        }
        IBusText *pre = ibus_text_new_from_string(text);
        guint char_len = ibus_text_get_length(pre);
        ibus_text_append_attribute(
            pre,
            IBUS_ATTR_TYPE_UNDERLINE,
            IBUS_ATTR_UNDERLINE_SINGLE,
            0,
            (gint)char_len
        );
        ibus_engine_update_preedit_text_with_mode(
            IBUS_ENGINE(self),
            pre,
            char_len,
            TRUE,
            IBUS_ENGINE_PREEDIT_CLEAR
        );
        self->preedit_visible = TRUE;
        g_free(text);
        g_free(event);
        return;
    }

    if (strcmp(event, "clear_preedit") == 0) {
        engine_clear_preedit_ui(self);
        g_free(event);
        return;
    }

    if (strcmp(event, "commit_text") == 0) {
        self->phase = VF_IBUS_PHASE_IDLE;
        engine_clear_preedit_ui(self);
        gchar *text = json_extract_string(line, "text");
        if (text && text[0] != '\0') {
            IBusText *commit_obj = ibus_text_new_from_string(text);
            ibus_engine_commit_text(IBUS_ENGINE(self), commit_obj);
            guint64 now = monotonic_millis();
            self->last_commit_ms = now;
            self->undo_stages_remaining = 2;
            self->watch_until_ms = now + VOXFLOW_WATCH_WINDOW_MS;
            self->watch_is_secure = self->active_is_secure;
            g_clear_pointer(&self->last_observed_surrounding, g_free);
        }
        g_free(text);
        g_free(event);
        return;
    }

    if (strcmp(event, "replace_commit") == 0) {
        guint64 del_chars = 0;
        if (json_extract_u64(line, "delete_chars", &del_chars) && del_chars > 0) {
            ibus_engine_delete_surrounding_text(
                IBUS_ENGINE(self),
                -((gint)del_chars),
                (guint)del_chars
            );
        }
        gchar *new_text = json_extract_string(line, "new_text");
        if (new_text && new_text[0] != '\0') {
            ibus_engine_commit_text(IBUS_ENGINE(self), ibus_text_new_from_string(new_text));
        }
        g_free(new_text);
        g_free(event);
        return;
    }

    if (strcmp(event, "hud_snapshot") == 0) {
        bool visible = false;
        if (json_extract_bool(line, "visible", &visible) && !visible) {
            self->phase = VF_IBUS_PHASE_IDLE;
        } else {
            gchar *sig = json_extract_string(line, "signal");
            if (sig && strcmp(sig, "PolishingCerulean") == 0) {
                self->phase = VF_IBUS_PHASE_POLISHING;
            } else if (sig && strcmp(sig, "LatchedAmber") == 0) {
                self->phase = VF_IBUS_PHASE_LATCHED;
            } else {
                self->phase = VF_IBUS_PHASE_CAPTURING;
            }
            g_free(sig);
        }
        g_free(event);
        return;
    }

    g_free(event);
}

static gboolean on_daemon_socket_io(GIOChannel *source, GIOCondition condition, gpointer user_data) {
    (void)source;
    IBusVoxFlowEngine *self = IBUS_VOXFLOW_ENGINE(user_data);
    if (self->sock_fd < 0) {
        self->io_watch_id = 0;
        return G_SOURCE_REMOVE;
    }

    char buf[4096];
    for (;;) {
        ssize_t n = recv(self->sock_fd, buf, sizeof(buf), 0);
        if (n > 0) {
            g_string_append_len(self->read_buf, buf, (gssize)n);
            for (;;) {
                char *nl = memchr(self->read_buf->str, '\n', self->read_buf->len);
                if (!nl) {
                    break;
                }
                gsize line_len = (gsize)(nl - self->read_buf->str);
                gchar *line = g_strndup(self->read_buf->str, line_len);
                g_string_erase(self->read_buf, 0, (gssize)(line_len + 1));
                if (line_len > 0 && line[line_len - 1] == '\r') {
                    line[line_len - 1] = '\0';
                }
                if (line[0] != '\0') {
                    engine_handle_daemon_line(self, line);
                }
                g_free(line);
            }
            continue;
        }
        if (n == 0) {
            if (self->preedit_visible) {
                engine_clear_preedit_ui(self);
            }
            self->io_watch_id = 0;
            engine_disconnect_socket(self);
            return G_SOURCE_REMOVE;
        }
        if (errno == EINTR) {
            continue;
        }
        if (errno == EAGAIN || errno == EWOULDBLOCK) {
            break;
        }
        if (self->preedit_visible) {
            engine_clear_preedit_ui(self);
        }
        self->io_watch_id = 0;
        engine_disconnect_socket(self);
        return G_SOURCE_REMOVE;
    }

    if ((condition & (G_IO_HUP | G_IO_ERR | G_IO_NVAL)) != 0) {
        if (self->preedit_visible) {
            engine_clear_preedit_ui(self);
        }
        self->io_watch_id = 0;
        engine_disconnect_socket(self);
        return G_SOURCE_REMOVE;
    }

    return G_SOURCE_CONTINUE;
}

static gboolean engine_ensure_connected(IBusVoxFlowEngine *self) {
    if (self->sock_fd >= 0) {
        return TRUE;
    }

    gchar *sock_path = resolve_socket_path();
    size_t path_len = strlen(sock_path);
    struct sockaddr_un addr;
    if (path_len >= sizeof(addr.sun_path)) {
        g_free(sock_path);
        return FALSE;
    }

    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (fd < 0) {
        g_free(sock_path);
        return FALSE;
    }

    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    memcpy(addr.sun_path, sock_path, path_len + 1);
    g_free(sock_path);

    if (connect(fd, (const struct sockaddr *)&addr, sizeof(addr)) < 0) {
        if (errno != EINPROGRESS) {
            close(fd);
            return FALSE;
        }
    }

    self->sock_fd = fd;
    g_string_truncate(self->read_buf, 0);
    self->io_channel = g_io_channel_unix_new(fd);
    g_io_channel_set_encoding(self->io_channel, NULL, NULL);
    g_io_channel_set_buffered(self->io_channel, FALSE);
    self->io_watch_id = g_io_add_watch(
        self->io_channel,
        (GIOCondition)(G_IO_IN | G_IO_HUP | G_IO_ERR | G_IO_NVAL),
        on_daemon_socket_io,
        self
    );

    gchar *hello = g_strdup_printf(
        "{\"op\":\"hello\",\"client_kind\":\"ibus\",\"client_id\":\"ibus-voxflow\",\"pid\":%u}",
        (unsigned int)getpid()
    );
    gboolean ok = engine_send_json_line(self, hello);
    g_free(hello);
    return ok;
}

static gboolean engine_send_json_line(IBusVoxFlowEngine *self, const char *line) {
    if (self->sock_fd < 0 && !engine_ensure_connected(self)) {
        return FALSE;
    }

    size_t len = strlen(line);
    gchar *framed = g_malloc(len + 2);
    memcpy(framed, line, len);
    framed[len] = '\n';
    framed[len + 1] = '\0';

    const char *ptr = framed;
    size_t rem = len + 1;
    while (rem > 0) {
        ssize_t w = send(self->sock_fd, ptr, rem, MSG_NOSIGNAL);
        if (w > 0) {
            ptr += w;
            rem -= (size_t)w;
            continue;
        }
        if (w < 0 && errno == EINTR) {
            continue;
        }
        g_free(framed);
        engine_disconnect_socket(self);
        return FALSE;
    }

    g_free(framed);
    return TRUE;
}

static gboolean is_trigger_keyval(const IBusVoxFlowEngine *self, guint keyval) {
    if (self->custom_trigger_keyval != 0 && keyval == self->custom_trigger_keyval) {
        return TRUE;
    }
    return keyval == IBUS_KEY_Alt_R ||
           keyval == IBUS_KEY_ISO_Level3_Shift ||
           keyval == IBUS_KEY_F14;
}

static gboolean ibus_voxflow_engine_process_key_event(
    IBusEngine *engine,
    guint keyval,
    guint keycode,
    guint state
) {
    (void)keycode;
    IBusVoxFlowEngine *self = IBUS_VOXFLOW_ENGINE(engine);
    gboolean is_release = (state & IBUS_RELEASE_MASK) != 0;
    guint64 now_ms = monotonic_millis();

    if (is_trigger_keyval(self, keyval)) {
        if (!is_release) {
            if (self->trigger_held) {
                return TRUE;
            }
            self->trigger_held = TRUE;

            gboolean is_password =
                (self->input_purpose == IBUS_INPUT_PURPOSE_PASSWORD) ||
                (self->input_purpose == IBUS_INPUT_PURPOSE_PIN) ||
                ((self->input_hints & IBUS_INPUT_HINT_PRIVATE) != 0);
            gboolean is_terminal = (self->input_purpose == IBUS_INPUT_PURPOSE_TERMINAL);
            gboolean is_email = (self->input_purpose == IBUS_INPUT_PURPOSE_EMAIL);
            gboolean supports_preedit = (engine->client_capabilities & IBUS_CAP_PREEDIT_TEXT) != 0;
            self->active_is_secure = is_password;

            gchar *before = g_strdup("");
            gchar *after = g_strdup("");
            gchar *selected = NULL;

            if (!is_password && self->surrounding_utf8 && g_utf8_validate(self->surrounding_utf8, -1, NULL)) {
                glong char_count = g_utf8_strlen(self->surrounding_utf8, -1);
                guint lo = self->surrounding_cursor < self->surrounding_anchor
                    ? self->surrounding_cursor
                    : self->surrounding_anchor;
                guint hi = self->surrounding_cursor > self->surrounding_anchor
                    ? self->surrounding_cursor
                    : self->surrounding_anchor;
                if ((glong)lo > char_count) {
                    lo = (guint)char_count;
                }
                if ((glong)hi > char_count) {
                    hi = (guint)char_count;
                }
                const gchar *lo_ptr = g_utf8_offset_to_pointer(self->surrounding_utf8, (glong)lo);
                const gchar *hi_ptr = g_utf8_offset_to_pointer(self->surrounding_utf8, (glong)hi);
                g_free(before);
                g_free(after);
                before = g_strndup(self->surrounding_utf8, (gsize)(lo_ptr - self->surrounding_utf8));
                after = g_strdup(hi_ptr);
                if (hi_ptr > lo_ptr) {
                    selected = g_strndup(lo_ptr, (gsize)(hi_ptr - lo_ptr));
                }
            }

            GString *msg = g_string_sized_new(256);
            g_string_append_printf(
                msg,
                "{\"op\":\"trigger_down\",\"timestamp_ms\":%" G_GUINT64_FORMAT ",\"context\":{",
                now_ms
            );
            g_string_append(msg, "\"app_name\":\"ibus-client\",\"app_id\":\"org.freedesktop.IBus\",");
            g_string_append(msg, "\"cursor_before\":\"");
            json_append_escaped(msg, before);
            g_string_append(msg, "\",\"cursor_after\":\"");
            json_append_escaped(msg, after);
            g_string_append(msg, "\",\"selected_text\":");
            if (selected && selected[0] != '\0') {
                g_string_append_c(msg, '"');
                json_append_escaped(msg, selected);
                g_string_append_c(msg, '"');
            } else {
                g_string_append(msg, "null");
            }
            g_string_append_printf(
                msg,
                ",\"is_password\":%s,\"is_terminal\":%s,\"is_email\":%s,\"supports_preedit\":%s,\"ibus_input_purpose\":%u}}",
                is_password ? "true" : "false",
                is_terminal ? "true" : "false",
                is_email ? "true" : "false",
                supports_preedit ? "true" : "false",
                self->input_purpose
            );

            g_free(before);
            g_free(after);
            g_free(selected);

            gboolean ok = engine_send_json_line(self, msg->str);
            g_string_free(msg, TRUE);
            if (ok) {
                self->phase = VF_IBUS_PHASE_CAPTURING;
                return TRUE;
            }
            self->trigger_held = FALSE;
            return FALSE;
        }

        self->trigger_held = FALSE;
        gchar *up_msg = g_strdup_printf(
            "{\"op\":\"trigger_up\",\"timestamp_ms\":%" G_GUINT64_FORMAT "}",
            now_ms
        );
        gboolean ok = engine_send_json_line(self, up_msg);
        g_free(up_msg);
        return ok;
    }

    if (is_release) {
        return FALSE;
    }

    if (keyval == IBUS_KEY_Escape &&
        (self->phase != VF_IBUS_PHASE_IDLE || self->preedit_visible)) {
        self->trigger_held = FALSE;
        self->phase = VF_IBUS_PHASE_IDLE;
        engine_clear_preedit_ui(self);
        gchar *cancel_msg = g_strdup_printf(
            "{\"op\":\"cancel\",\"timestamp_ms\":%" G_GUINT64_FORMAT "}",
            now_ms
        );
        (void)engine_send_json_line(self, cancel_msg);
        g_free(cancel_msg);
        return TRUE;
    }

    if ((keyval == IBUS_KEY_Return || keyval == IBUS_KEY_KP_Enter) &&
        self->phase == VF_IBUS_PHASE_LATCHED) {
        gchar *enter_msg = g_strdup_printf(
            "{\"op\":\"enter\",\"timestamp_ms\":%" G_GUINT64_FORMAT "}",
            now_ms
        );
        gboolean ok = engine_send_json_line(self, enter_msg);
        g_free(enter_msg);
        return ok;
    }

    gboolean ctrl_only = ((state & IBUS_CONTROL_MASK) != 0) &&
                         ((state & (IBUS_SHIFT_MASK | IBUS_MOD1_MASK | IBUS_SUPER_MASK)) == 0);
    if ((keyval == IBUS_KEY_z || keyval == IBUS_KEY_Z) &&
        ctrl_only &&
        self->undo_stages_remaining > 0 &&
        now_ms >= self->last_commit_ms &&
        (now_ms - self->last_commit_ms) <= VOXFLOW_UNDO_WINDOW_MS) {
        self->undo_stages_remaining -= 1;
        gchar *undo_msg = g_strdup_printf(
            "{\"op\":\"undo\",\"timestamp_ms\":%" G_GUINT64_FORMAT "}",
            now_ms
        );
        gboolean ok = engine_send_json_line(self, undo_msg);
        g_free(undo_msg);
        return ok;
    }

    return FALSE;
}

static void ibus_voxflow_engine_enable(IBusEngine *engine) {
    IBUS_ENGINE_CLASS(ibus_voxflow_engine_parent_class)->enable(engine);
    /* IBus API contract: calling get_surrounding_text with NULL outputs in enable() subscribes to surrounding text updates. */
    ibus_engine_get_surrounding_text(engine, NULL, NULL, NULL);
    (void)engine_ensure_connected(IBUS_VOXFLOW_ENGINE(engine));
}

static void ibus_voxflow_engine_disable(IBusEngine *engine) {
    IBusVoxFlowEngine *self = IBUS_VOXFLOW_ENGINE(engine);
    if (self->preedit_visible) {
        engine_clear_preedit_ui(self);
    }
    self->trigger_held = FALSE;
    self->phase = VF_IBUS_PHASE_IDLE;
    (void)engine_send_json_line(self, "{\"op\":\"focus_out\"}");
    IBUS_ENGINE_CLASS(ibus_voxflow_engine_parent_class)->disable(engine);
}

static void ibus_voxflow_engine_focus_in(IBusEngine *engine) {
    IBUS_ENGINE_CLASS(ibus_voxflow_engine_parent_class)->focus_in(engine);
    ibus_engine_get_surrounding_text(engine, NULL, NULL, NULL);
    (void)engine_send_json_line(IBUS_VOXFLOW_ENGINE(engine), "{\"op\":\"focus_in\"}");
}

static void ibus_voxflow_engine_focus_out(IBusEngine *engine) {
    IBusVoxFlowEngine *self = IBUS_VOXFLOW_ENGINE(engine);
    self->trigger_held = FALSE;
    if (self->preedit_visible) {
        engine_clear_preedit_ui(self);
    }
    if (self->phase != VF_IBUS_PHASE_IDLE) {
        self->phase = VF_IBUS_PHASE_IDLE;
        gchar *cancel_msg = g_strdup_printf(
            "{\"op\":\"cancel\",\"timestamp_ms\":%" G_GUINT64_FORMAT "}",
            monotonic_millis()
        );
        (void)engine_send_json_line(self, cancel_msg);
        g_free(cancel_msg);
    }
    (void)engine_send_json_line(self, "{\"op\":\"focus_out\"}");
    IBUS_ENGINE_CLASS(ibus_voxflow_engine_parent_class)->focus_out(engine);
}

static void ibus_voxflow_engine_reset(IBusEngine *engine) {
    IBusVoxFlowEngine *self = IBUS_VOXFLOW_ENGINE(engine);
    self->trigger_held = FALSE;
    if (self->preedit_visible) {
        engine_clear_preedit_ui(self);
    }
    if (self->phase != VF_IBUS_PHASE_IDLE) {
        self->phase = VF_IBUS_PHASE_IDLE;
        gchar *cancel_msg = g_strdup_printf(
            "{\"op\":\"cancel\",\"timestamp_ms\":%" G_GUINT64_FORMAT "}",
            monotonic_millis()
        );
        (void)engine_send_json_line(self, cancel_msg);
        g_free(cancel_msg);
    }
    IBUS_ENGINE_CLASS(ibus_voxflow_engine_parent_class)->reset(engine);
}

static void ibus_voxflow_engine_set_surrounding_text(
    IBusEngine *engine,
    IBusText *text,
    guint cursor_pos,
    guint anchor_pos
) {
    IBUS_ENGINE_CLASS(ibus_voxflow_engine_parent_class)
        ->set_surrounding_text(engine, text, cursor_pos, anchor_pos);

    IBusVoxFlowEngine *self = IBUS_VOXFLOW_ENGINE(engine);
    const gchar *raw = text ? ibus_text_get_text(text) : "";
    g_free(self->surrounding_utf8);
    self->surrounding_utf8 = g_strdup(raw ? raw : "");
    self->surrounding_cursor = cursor_pos;
    self->surrounding_anchor = anchor_pos;

    if (self->watch_is_secure || self->phase != VF_IBUS_PHASE_IDLE) {
        return;
    }
    if (self->input_purpose == IBUS_INPUT_PURPOSE_PASSWORD ||
        self->input_purpose == IBUS_INPUT_PURPOSE_PIN ||
        (self->input_hints & IBUS_INPUT_HINT_PRIVATE) != 0) {
        return;
    }

    guint64 now_ms = monotonic_millis();
    if (now_ms > self->watch_until_ms) {
        return;
    }
    if (!self->surrounding_utf8 || self->surrounding_utf8[0] == '\0') {
        return;
    }
    if (g_strcmp0(self->surrounding_utf8, self->last_observed_surrounding) == 0) {
        return;
    }

    g_free(self->last_observed_surrounding);
    self->last_observed_surrounding = g_strdup(self->surrounding_utf8);

    GString *obs = g_string_sized_new(192);
    g_string_append_printf(
        obs,
        "{\"op\":\"observe_edit\",\"timestamp_ms\":%" G_GUINT64_FORMAT ",\"surrounding_text\":\"",
        now_ms
    );
    json_append_escaped(obs, self->surrounding_utf8);
    g_string_append(obs, "\"}");
    (void)engine_send_json_line(self, obs->str);
    g_string_free(obs, TRUE);
}

static void ibus_voxflow_engine_set_content_type(
    IBusEngine *engine,
    guint purpose,
    guint hints
) {
    IBUS_ENGINE_CLASS(ibus_voxflow_engine_parent_class)
        ->set_content_type(engine, purpose, hints);
    IBusVoxFlowEngine *self = IBUS_VOXFLOW_ENGINE(engine);
    self->input_purpose = purpose;
    self->input_hints = hints;
}

static void ibus_voxflow_engine_finalize(GObject *object) {
    IBusVoxFlowEngine *self = IBUS_VOXFLOW_ENGINE(object);
    engine_disconnect_socket(self);
    if (self->read_buf) {
        g_string_free(self->read_buf, TRUE);
        self->read_buf = NULL;
    }
    g_clear_pointer(&self->surrounding_utf8, g_free);
    g_clear_pointer(&self->last_observed_surrounding, g_free);
    G_OBJECT_CLASS(ibus_voxflow_engine_parent_class)->finalize(object);
}

static void ibus_voxflow_engine_init(IBusVoxFlowEngine *self) {
    self->sock_fd = -1;
    self->io_channel = NULL;
    self->io_watch_id = 0;
    self->read_buf = g_string_sized_new(1024);
    self->surrounding_utf8 = g_strdup("");
    self->surrounding_cursor = 0;
    self->surrounding_anchor = 0;
    self->last_observed_surrounding = NULL;
    self->input_purpose = IBUS_INPUT_PURPOSE_FREE_FORM;
    self->input_hints = IBUS_INPUT_HINT_NONE;
    self->custom_trigger_keyval = 0;
    const char *custom_kv = getenv("VOXFLOW_IBUS_TRIGGER_KEYVAL");
    if (custom_kv && custom_kv[0] != '\0') {
        self->custom_trigger_keyval = (guint)strtoul(custom_kv, NULL, 0);
    }
    self->trigger_held = FALSE;
    self->preedit_visible = FALSE;
    self->active_is_secure = FALSE;
    self->watch_is_secure = FALSE;
    self->phase = VF_IBUS_PHASE_IDLE;
    self->last_commit_ms = 0;
    self->watch_until_ms = 0;
    self->undo_stages_remaining = 0;
}

static void ibus_voxflow_engine_class_init(IBusVoxFlowEngineClass *klass) {
    GObjectClass *object_class = G_OBJECT_CLASS(klass);
    IBusEngineClass *engine_class = IBUS_ENGINE_CLASS(klass);

    object_class->finalize = ibus_voxflow_engine_finalize;
    engine_class->process_key_event = ibus_voxflow_engine_process_key_event;
    engine_class->enable = ibus_voxflow_engine_enable;
    engine_class->disable = ibus_voxflow_engine_disable;
    engine_class->focus_in = ibus_voxflow_engine_focus_in;
    engine_class->focus_out = ibus_voxflow_engine_focus_out;
    engine_class->reset = ibus_voxflow_engine_reset;
    engine_class->set_surrounding_text = ibus_voxflow_engine_set_surrounding_text;
    engine_class->set_content_type = ibus_voxflow_engine_set_content_type;
}

static IBusComponent *build_voxflow_ibus_component(void) {
    IBusComponent *component = ibus_component_new(
        "org.freedesktop.IBus.VoxFlow",
        "VoxFlow Zero-Config Local Voice Input Method",
        VOXFLOW_VERSION,
        "MIT OR Apache-2.0",
        "VoxFlow Contributors",
        "https://voxflow.local",
        VOXFLOW_IBUS_EXEC_PATH,
        "ibus-voxflow"
    );

    IBusEngineDesc *desc = ibus_engine_desc_new_varargs(
        "name", "voxflow",
        "longname", "VoxFlow Voice Input",
        "description", "Zero-config local AI voice input method powered by ncnn and FastPolish",
        "language", "other",
        "license", "MIT OR Apache-2.0",
        "author", "VoxFlow Contributors",
        "icon", "audio-input-microphone",
        "layout", "default",
        "rank", 80,
        "symbol", "VF",
        NULL
    );

    ibus_component_add_engine(component, desc);
    return component;
}

static void on_ibus_disconnected(IBusBus *bus, gpointer user_data) {
    (void)bus;
    (void)user_data;
    ibus_quit();
}

int main(int argc, char **argv) {
    gboolean opt_ibus = FALSE;
    gboolean opt_xml = FALSE;

    GOptionEntry entries[] = {
        {"ibus", 'i', 0, G_OPTION_ARG_NONE, &opt_ibus, "Executed by ibus-daemon", NULL},
        {"xml", 'x', 0, G_OPTION_ARG_NONE, &opt_xml, "Output IBus component XML descriptor", NULL},
        {NULL, 0, 0, G_OPTION_ARG_NONE, NULL, NULL, NULL}
    };

    GError *error = NULL;
    GOptionContext *context = g_option_context_new("- VoxFlow IBus Voice Input Engine");
    g_option_context_add_main_entries(context, entries, "ibus-voxflow");
    if (!g_option_context_parse(context, &argc, &argv, &error)) {
        fprintf(stderr, "ibus-engine-voxflow option error: %s\n", error ? error->message : "unknown");
        if (error) {
            g_error_free(error);
        }
        g_option_context_free(context);
        return 2;
    }
    g_option_context_free(context);

    if (opt_xml) {
        IBusComponent *comp = build_voxflow_ibus_component();
        GString *xml_out = g_string_sized_new(1024);
        ibus_component_output(comp, xml_out, 0);
        fwrite(xml_out->str, 1, xml_out->len, stdout);
        if (xml_out->len == 0 || xml_out->str[xml_out->len - 1] != '\n') {
            fputc('\n', stdout);
        }
        fflush(stdout);
        g_string_free(xml_out, TRUE);
        g_object_unref(comp);
        return 0;
    }

    ibus_init();
    IBusBus *bus = ibus_bus_new();
    if (!ibus_bus_is_connected(bus)) {
        fprintf(stderr, "ibus-engine-voxflow: cannot connect to IBus D-Bus daemon\n");
        g_object_unref(bus);
        return 1;
    }

    g_signal_connect(bus, "disconnected", G_CALLBACK(on_ibus_disconnected), NULL);

    IBusFactory *factory = ibus_factory_new(ibus_bus_get_connection(bus));
    ibus_factory_add_engine(factory, "voxflow", IBUS_TYPE_VOXFLOW_ENGINE);

    if (opt_ibus) {
        ibus_bus_request_name(bus, "org.freedesktop.IBus.VoxFlow", 0);
    } else {
        IBusComponent *component = build_voxflow_ibus_component();
        ibus_bus_register_component(bus, component);
        g_object_unref(component);
    }

    ibus_main();

    g_object_unref(factory);
    g_object_unref(bus);
    return 0;
}
