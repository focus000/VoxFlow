#define _GNU_SOURCE
#include "linux_bluez_bean.h"

#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <gio/gio.h>
#ifdef VF_HAVE_GIO_UNIX
#include <gio/gunixfdlist.h>
#endif

#define VF_BLUEZ_BUS_NAME "org.bluez"
#define VF_BLUEZ_DEFAULT_ADAPTER "/org/bluez/hci0"
#define VF_BLUEZ_EVENT_RING_CAP 256u
#define VF_BLUEZ_DEVICE_CACHE_CAP 64u
#define VF_BLUEZ_WRITE_QUEUE_CAP 64u
#define VF_BLUEZ_DEFAULT_MAX_WRITE 185u
#define VF_BLUEZ_FALLBACK_MIN_WRITE 20u

enum VfBluezConnState {
    VF_BLUEZ_CONN_IDLE = 0,
    VF_BLUEZ_CONN_CONNECTING = 1,
    VF_BLUEZ_CONN_AWAITING_SERVICES = 2,
    VF_BLUEZ_CONN_RESOLVING_GATT = 3,
    VF_BLUEZ_CONN_ENABLING_NOTIFY = 4,
    VF_BLUEZ_CONN_READY = 5
};

typedef struct VfBluezDeviceEntry {
    bool in_use;
    uint64_t last_touch_seq;
    char object_path[VF_BLUEZ_OBJ_PATH_CAP];
    char name[VF_BLUEZ_NAME_CAP];
    bool has_addr_mac;
    uint8_t addr_mac[6];
    int16_t rssi;
    bool service_matched;
    size_t mfr_len;
    uint8_t mfr_bytes[VF_BLUEZ_MAX_MFR_LEN];
} VfBluezDeviceEntry;

typedef struct VfBluezWriteItem {
    size_t len;
    uint8_t bytes[VF_BLUEZ_MAX_NOTIFY_LEN];
} VfBluezWriteItem;

typedef struct VfBluezSharedRef {
    VfLinuxBluezBean *owner;
    int ref_count;
} VfBluezSharedRef;

typedef struct VfBluezAsyncCtx {
    VfBluezSharedRef *shared;
    uint64_t generation;
    bool filter_with_duplicates;
} VfBluezAsyncCtx;

struct VfLinuxBluezBean {
    GDBusConnection *sys_bus;
    GCancellable *cancellable;
    VfBluezSharedRef *shared_ref;
    guint sub_added_id;
    guint sub_props_id;
    bool has_adapter;
    char adapter_path[VF_BLUEZ_OBJ_PATH_CAP];
    bool want_scanning;
    bool discovery_active;
    uint32_t conn_state;
    uint64_t conn_generation;
    size_t negotiated_max_write;
    char active_device_path[VF_BLUEZ_OBJ_PATH_CAP];
    char active_write_char_path[VF_BLUEZ_OBJ_PATH_CAP];
    char active_notify_char_path[VF_BLUEZ_OBJ_PATH_CAP];
    int notify_fd;
    bool start_notify_active;
    bool write_in_flight;
    size_t write_head;
    size_t write_count;
    VfBluezWriteItem write_queue[VF_BLUEZ_WRITE_QUEUE_CAP];
    uint64_t touch_clock;
    VfBluezDeviceEntry devices[VF_BLUEZ_DEVICE_CACHE_CAP];
    size_t ev_head;
    size_t ev_count;
    VfLinuxBluezEvent events[VF_BLUEZ_EVENT_RING_CAP];
};

static void copy_cstr(char *dst, size_t cap, const char *src) {
    if (!dst || cap == 0) {
        return;
    }
    if (!src) {
        dst[0] = '\0';
        return;
    }
    size_t len = strlen(src);
    if (len >= cap) {
        len = cap - 1u;
    }
    memcpy(dst, src, len);
    dst[len] = '\0';
}

static bool ascii_contains_ci(const char *haystack, const char *needle) {
    if (!haystack || !needle || needle[0] == '\0') {
        return false;
    }
    size_t nlen = strlen(needle);
    for (const char *p = haystack; *p != '\0'; ++p) {
        size_t i = 0;
        while (i < nlen && p[i] != '\0' &&
               tolower((unsigned char)p[i]) == tolower((unsigned char)needle[i])) {
            ++i;
        }
        if (i == nlen) {
            return true;
        }
    }
    return false;
}

static bool ascii_starts_with_ci(const char *s, const char *prefix) {
    if (!s || !prefix) {
        return false;
    }
    size_t plen = strlen(prefix);
    for (size_t i = 0; i < plen; ++i) {
        if (s[i] == '\0' ||
            tolower((unsigned char)s[i]) != tolower((unsigned char)prefix[i])) {
            return false;
        }
    }
    return true;
}

static bool is_child_object_path(const char *child, const char *parent) {
    if (!child || !parent || parent[0] == '\0') {
        return false;
    }
    size_t plen = strlen(parent);
    return strncmp(child, parent, plen) == 0 && child[plen] == '/';
}

static int hex_nibble(char c) {
    if (c >= '0' && c <= '9') {
        return c - '0';
    }
    if (c >= 'a' && c <= 'f') {
        return 10 + (c - 'a');
    }
    if (c >= 'A' && c <= 'F') {
        return 10 + (c - 'A');
    }
    return -1;
}

static bool parse_colon_mac(const char *text, uint8_t out_mac[6]) {
    if (!text || strlen(text) < 17u) {
        return false;
    }
    for (size_t i = 0; i < 6u; ++i) {
        int hi = hex_nibble(text[i * 3u]);
        int lo = hex_nibble(text[i * 3u + 1u]);
        if (hi < 0 || lo < 0) {
            return false;
        }
        if (i < 5u && text[i * 3u + 2u] != ':' && text[i * 3u + 2u] != '_') {
            return false;
        }
        out_mac[i] = (uint8_t)((hi << 4) | lo);
    }
    return true;
}

static bool uuid_matches_d3200_service(const char *uuid) {
    if (!uuid) {
        return false;
    }
    if (ascii_contains_ci(uuid, "020cf5da") || ascii_starts_with_ci(uuid, "daf5")) {
        return true;
    }
    const char *dash = strchr(uuid, '-');
    size_t head_len = dash ? (size_t)(dash - uuid) : strlen(uuid);
    if (head_len >= 4u) {
        const char *tail4 = uuid + (head_len - 4u);
        if (ascii_starts_with_ci(tail4, "f5da")) {
            return true;
        }
    }
    return false;
}

static bool uuid_matches_write_7777(const char *uuid) {
    return ascii_starts_with_ci(uuid, VF_BEAN_WRITE_CHAR_UUID) ||
           ascii_starts_with_ci(uuid, "00007777-");
}

static bool uuid_matches_notify_8888(const char *uuid) {
    return ascii_starts_with_ci(uuid, VF_BEAN_NOTIFY_CHAR_UUID) ||
           ascii_starts_with_ci(uuid, "00008888-");
}

static VfBluezAsyncCtx *async_ctx_new(VfLinuxBluezBean *b, uint64_t gen, bool filter_dups) {
    VfBluezAsyncCtx *ctx = (VfBluezAsyncCtx *)calloc(1, sizeof(VfBluezAsyncCtx));
    if (!ctx) {
        return NULL;
    }
    b->shared_ref->ref_count += 1;
    ctx->shared = b->shared_ref;
    ctx->generation = gen;
    ctx->filter_with_duplicates = filter_dups;
    return ctx;
}

static VfLinuxBluezBean *async_ctx_acquire(VfBluezAsyncCtx *ctx, uint64_t *out_gen, bool *out_dups) {
    if (!ctx) {
        return NULL;
    }
    if (out_gen) {
        *out_gen = ctx->generation;
    }
    if (out_dups) {
        *out_dups = ctx->filter_with_duplicates;
    }
    return ctx->shared ? ctx->shared->owner : NULL;
}

static void async_ctx_release(VfBluezAsyncCtx *ctx) {
    if (!ctx) {
        return;
    }
    if (ctx->shared) {
        ctx->shared->ref_count -= 1;
        if (ctx->shared->ref_count <= 0) {
            free(ctx->shared);
        }
    }
    free(ctx);
}

static void push_event(VfLinuxBluezBean *b, const VfLinuxBluezEvent *ev) {
    if (!b || !ev) {
        return;
    }
    if (b->ev_count >= VF_BLUEZ_EVENT_RING_CAP) {
        b->ev_head = (b->ev_head + 1u) % VF_BLUEZ_EVENT_RING_CAP;
        b->ev_count -= 1u;
    }
    size_t idx = (b->ev_head + b->ev_count) % VF_BLUEZ_EVENT_RING_CAP;
    b->events[idx] = *ev;
    b->ev_count += 1u;
}

static void enqueue_discovered_event(VfLinuxBluezBean *b, const VfBluezDeviceEntry *dev) {
    if (!b || !dev || !dev->in_use) {
        return;
    }
    VfLinuxBluezEvent ev;
    memset(&ev, 0, sizeof(ev));
    ev.event_tag = VF_LINUX_BLUEZ_EVENT_DISCOVERED;
    ev.rssi = dev->rssi;
    ev.service_matched = dev->service_matched;
    copy_cstr(ev.peripheral_id, sizeof(ev.peripheral_id), dev->object_path);
    copy_cstr(ev.local_name, sizeof(ev.local_name), dev->name);
    if (dev->mfr_len > 0) {
        size_t n = dev->mfr_len <= sizeof(ev.data) ? dev->mfr_len : sizeof(ev.data);
        memcpy(ev.data, dev->mfr_bytes, n);
        ev.data_len = n;
    }
    push_event(b, &ev);
}

static void enqueue_connected_event(VfLinuxBluezBean *b) {
    VfLinuxBluezEvent ev;
    memset(&ev, 0, sizeof(ev));
    ev.event_tag = VF_LINUX_BLUEZ_EVENT_CONNECTED;
    ev.max_write_len = b->negotiated_max_write > 0 ? b->negotiated_max_write : VF_BLUEZ_DEFAULT_MAX_WRITE;
    copy_cstr(ev.peripheral_id, sizeof(ev.peripheral_id), b->active_device_path);
    push_event(b, &ev);
}

static void enqueue_mtu_event(VfLinuxBluezBean *b, size_t max_write_len) {
    VfLinuxBluezEvent ev;
    memset(&ev, 0, sizeof(ev));
    ev.event_tag = VF_LINUX_BLUEZ_EVENT_MTU_UPDATED;
    ev.max_write_len = max_write_len;
    copy_cstr(ev.peripheral_id, sizeof(ev.peripheral_id), b->active_device_path);
    push_event(b, &ev);
}

static void enqueue_disconnected_event(VfLinuxBluezBean *b) {
    VfLinuxBluezEvent ev;
    memset(&ev, 0, sizeof(ev));
    ev.event_tag = VF_LINUX_BLUEZ_EVENT_DISCONNECTED;
    copy_cstr(ev.peripheral_id, sizeof(ev.peripheral_id), b->active_device_path);
    push_event(b, &ev);
}

static void enqueue_gatt_notify_bytes(VfLinuxBluezBean *b, const uint8_t *bytes, size_t len) {
    if (!b || !bytes || len == 0) {
        return;
    }
    size_t offset = 0;
    while (offset < len) {
        size_t chunk = len - offset;
        if (chunk > VF_BLUEZ_MAX_NOTIFY_LEN) {
            chunk = VF_BLUEZ_MAX_NOTIFY_LEN;
        }
        VfLinuxBluezEvent ev;
        memset(&ev, 0, sizeof(ev));
        ev.event_tag = VF_LINUX_BLUEZ_EVENT_GATT_NOTIFY;
        ev.data_len = chunk;
        memcpy(ev.data, bytes + offset, chunk);
        push_event(b, &ev);
        offset += chunk;
    }
}

static void close_active_notify_resources(VfLinuxBluezBean *b) {
    if (!b) {
        return;
    }
    if (b->notify_fd >= 0) {
        close(b->notify_fd);
        b->notify_fd = -1;
    }
    if (b->start_notify_active && b->sys_bus && b->active_notify_char_path[0] != '\0') {
        g_dbus_connection_call(
            b->sys_bus,
            VF_BLUEZ_BUS_NAME,
            b->active_notify_char_path,
            "org.bluez.GattCharacteristic1",
            "StopNotify",
            NULL,
            NULL,
            G_DBUS_CALL_FLAGS_NONE,
            1500,
            b->cancellable,
            NULL,
            NULL
        );
    }
    b->start_notify_active = false;
}

static void reset_active_link_state(VfLinuxBluezBean *b) {
    close_active_notify_resources(b);
    b->conn_state = VF_BLUEZ_CONN_IDLE;
    b->negotiated_max_write = VF_BLUEZ_DEFAULT_MAX_WRITE;
    b->active_device_path[0] = '\0';
    b->active_write_char_path[0] = '\0';
    b->active_notify_char_path[0] = '\0';
    b->write_in_flight = false;
    b->write_head = 0;
    b->write_count = 0;
}

static VfBluezDeviceEntry *find_or_alloc_device(VfLinuxBluezBean *b, const char *obj_path) {
    if (!b || !obj_path || obj_path[0] == '\0') {
        return NULL;
    }
    b->touch_clock += 1u;
    size_t free_idx = VF_BLUEZ_DEVICE_CACHE_CAP;
    size_t oldest_idx = 0;
    uint64_t oldest_seq = UINT64_MAX;

    for (size_t i = 0; i < VF_BLUEZ_DEVICE_CACHE_CAP; ++i) {
        if (b->devices[i].in_use) {
            if (strcmp(b->devices[i].object_path, obj_path) == 0) {
                b->devices[i].last_touch_seq = b->touch_clock;
                return &b->devices[i];
            }
            if (b->devices[i].last_touch_seq < oldest_seq) {
                oldest_seq = b->devices[i].last_touch_seq;
                oldest_idx = i;
            }
        } else if (free_idx == VF_BLUEZ_DEVICE_CACHE_CAP) {
            free_idx = i;
        }
    }

    size_t slot = (free_idx < VF_BLUEZ_DEVICE_CACHE_CAP) ? free_idx : oldest_idx;
    memset(&b->devices[slot], 0, sizeof(VfBluezDeviceEntry));
    b->devices[slot].in_use = true;
    b->devices[slot].last_touch_seq = b->touch_clock;
    b->devices[slot].rssi = -65;
    copy_cstr(b->devices[slot].object_path, sizeof(b->devices[slot].object_path), obj_path);
    return &b->devices[slot];
}

static bool update_device_from_props(
    VfBluezDeviceEntry *dev,
    GVariant *props,
    bool *out_adv_relevant
) {
    if (!dev || !props) {
        return false;
    }
    bool relevant = false;

    const gchar *addr_str = NULL;
    if (g_variant_lookup(props, "Address", "&s", &addr_str) && addr_str) {
        uint8_t parsed[6];
        if (parse_colon_mac(addr_str, parsed)) {
            memcpy(dev->addr_mac, parsed, 6);
            dev->has_addr_mac = true;
            relevant = true;
        }
    }

    const gchar *name_str = NULL;
    if (g_variant_lookup(props, "Name", "&s", &name_str) && name_str && name_str[0] != '\0') {
        copy_cstr(dev->name, sizeof(dev->name), name_str);
        relevant = true;
    } else {
        const gchar *alias_str = NULL;
        if (dev->name[0] == '\0' &&
            g_variant_lookup(props, "Alias", "&s", &alias_str) &&
            alias_str && alias_str[0] != '\0') {
            copy_cstr(dev->name, sizeof(dev->name), alias_str);
            relevant = true;
        }
    }

    gint16 rssi_val = 0;
    if (g_variant_lookup(props, "RSSI", "n", &rssi_val)) {
        dev->rssi = (int16_t)rssi_val;
        relevant = true;
    }

    GVariant *uuids_var = g_variant_lookup_value(props, "UUIDs", G_VARIANT_TYPE_STRING_ARRAY);
    if (uuids_var) {
        GVariantIter iter;
        g_variant_iter_init(&iter, uuids_var);
        const gchar *uuid_str = NULL;
        while (g_variant_iter_next(&iter, "&s", &uuid_str)) {
            if (uuid_matches_d3200_service(uuid_str)) {
                dev->service_matched = true;
            }
        }
        g_variant_unref(uuids_var);
        relevant = true;
    }

    /* BlueZ exposes BLE ManufacturerData as `a{qv}` mapping uint16 company_id to variant(`ay`). */
    GVariant *mfr_dict = g_variant_lookup_value(props, "ManufacturerData", G_VARIANT_TYPE("a{qv}"));
    if (mfr_dict) {
        GVariantIter iter;
        g_variant_iter_init(&iter, mfr_dict);
        guint16 company_id = 0;
        GVariant *val_box = NULL;
        while (g_variant_iter_next(&iter, "{q@v}", &company_id, &val_box)) {
            GVariant *inner = g_variant_get_variant(val_box);
            if (inner && g_variant_is_of_type(inner, G_VARIANT_TYPE_BYTESTRING)) {
                gsize pay_len = 0;
                const guint8 *pay = (const guint8 *)g_variant_get_fixed_array(
                    inner,
                    &pay_len,
                    sizeof(guint8)
                );
                size_t copy_pay = pay_len;
                if (2u + copy_pay > VF_BLUEZ_MAX_MFR_LEN) {
                    copy_pay = VF_BLUEZ_MAX_MFR_LEN - 2u;
                }
                bool prefer = (company_id == 0x7F00u) || (dev->mfr_len == 0);
                if (prefer) {
                    dev->mfr_bytes[0] = (uint8_t)(company_id & 0xFFu);
                    dev->mfr_bytes[1] = (uint8_t)((company_id >> 8) & 0xFFu);
                    if (copy_pay > 0 && pay) {
                        memcpy(&dev->mfr_bytes[2], pay, copy_pay);
                    }
                    dev->mfr_len = 2u + copy_pay;
                }
            }
            if (inner) {
                g_variant_unref(inner);
            }
            g_variant_unref(val_box);
        }
        g_variant_unref(mfr_dict);
        relevant = true;
    }

    if (out_adv_relevant) {
        *out_adv_relevant = relevant;
    }
    return true;
}

static void pump_next_queued_write(VfLinuxBluezBean *b);

static void on_write_value_done(GObject *source_object, GAsyncResult *res, gpointer user_data) {
    VfBluezAsyncCtx *ctx = (VfBluezAsyncCtx *)user_data;
    uint64_t gen = 0;
    VfLinuxBluezBean *b = async_ctx_acquire(ctx, &gen, NULL);
    GError *err = NULL;
    GVariant *reply = g_dbus_connection_call_finish(G_DBUS_CONNECTION(source_object), res, &err);
    if (reply) {
        g_variant_unref(reply);
    }
    bool cancelled = err && g_error_matches(err, G_IO_ERROR, G_IO_ERROR_CANCELLED);
    if (err) {
        g_error_free(err);
    }
    async_ctx_release(ctx);
    if (cancelled || !b || gen != b->conn_generation) {
        return;
    }
    b->write_in_flight = false;
    pump_next_queued_write(b);
}

static void pump_next_queued_write(VfLinuxBluezBean *b) {
    if (!b || b->write_in_flight || b->write_count == 0) {
        return;
    }
    if (!b->sys_bus || b->conn_state != VF_BLUEZ_CONN_READY || b->active_write_char_path[0] == '\0') {
        return;
    }

    VfBluezWriteItem item = b->write_queue[b->write_head];
    b->write_head = (b->write_head + 1u) % VF_BLUEZ_WRITE_QUEUE_CAP;
    b->write_count -= 1u;

    VfBluezAsyncCtx *ctx = async_ctx_new(b, b->conn_generation, false);
    if (!ctx) {
        return;
    }

    GVariant *byte_array = g_variant_new_fixed_array(
        G_VARIANT_TYPE_BYTE,
        item.bytes,
        item.len,
        sizeof(guint8)
    );
    GVariantBuilder opts;
    g_variant_builder_init(&opts, G_VARIANT_TYPE("a{sv}"));
    g_variant_builder_add(&opts, "{sv}", "type", g_variant_new_string("command"));
    GVariant *params = g_variant_new("(@aya{sv})", byte_array, &opts);

    b->write_in_flight = true;
    /* Serialize BlueZ WriteValue calls so back-to-back GATT chunks never hit org.bluez.Error.InProgress. */
    g_dbus_connection_call(
        b->sys_bus,
        VF_BLUEZ_BUS_NAME,
        b->active_write_char_path,
        "org.bluez.GattCharacteristic1",
        "WriteValue",
        params,
        NULL,
        G_DBUS_CALL_FLAGS_NONE,
        3000,
        b->cancellable,
        on_write_value_done,
        ctx
    );
}

static void fail_active_connection(VfLinuxBluezBean *b) {
    if (!b) {
        return;
    }
    char prev_path[VF_BLUEZ_OBJ_PATH_CAP];
    copy_cstr(prev_path, sizeof(prev_path), b->active_device_path);
    b->conn_generation += 1u;
    reset_active_link_state(b);
    if (b->sys_bus && prev_path[0] != '\0') {
        g_dbus_connection_call(
            b->sys_bus,
            VF_BLUEZ_BUS_NAME,
            prev_path,
            "org.bluez.Device1",
            "Disconnect",
            NULL,
            NULL,
            G_DBUS_CALL_FLAGS_NONE,
            2500,
            b->cancellable,
            NULL,
            NULL
        );
    }
    VfLinuxBluezEvent ev;
    memset(&ev, 0, sizeof(ev));
    ev.event_tag = VF_LINUX_BLUEZ_EVENT_DISCONNECTED;
    copy_cstr(ev.peripheral_id, sizeof(ev.peripheral_id), prev_path);
    push_event(b, &ev);
}

static void on_start_notify_done(GObject *source_object, GAsyncResult *res, gpointer user_data) {
    VfBluezAsyncCtx *ctx = (VfBluezAsyncCtx *)user_data;
    uint64_t gen = 0;
    VfLinuxBluezBean *b = async_ctx_acquire(ctx, &gen, NULL);
    GError *err = NULL;
    GVariant *reply = g_dbus_connection_call_finish(G_DBUS_CONNECTION(source_object), res, &err);
    if (reply) {
        g_variant_unref(reply);
    }
    bool cancelled = err && g_error_matches(err, G_IO_ERROR, G_IO_ERROR_CANCELLED);
    bool already_notifying = err && (
        ascii_contains_ci(err->message, "Already notifying") ||
        ascii_contains_ci(err->message, "AlreadyNotifying")
    );
    bool ok = (err == NULL) || already_notifying;
    if (err) {
        g_error_free(err);
    }
    async_ctx_release(ctx);
    if (cancelled || !b || gen != b->conn_generation) {
        return;
    }
    if (!ok) {
        fail_active_connection(b);
        return;
    }
    b->start_notify_active = true;
    b->conn_state = VF_BLUEZ_CONN_READY;
    enqueue_connected_event(b);
    pump_next_queued_write(b);
}

static void start_notify_dbus_fallback(VfLinuxBluezBean *b, uint64_t gen) {
    if (!b || !b->sys_bus || gen != b->conn_generation) {
        return;
    }
    VfBluezAsyncCtx *ctx = async_ctx_new(b, gen, false);
    if (!ctx) {
        fail_active_connection(b);
        return;
    }
    b->conn_state = VF_BLUEZ_CONN_ENABLING_NOTIFY;
    g_dbus_connection_call(
        b->sys_bus,
        VF_BLUEZ_BUS_NAME,
        b->active_notify_char_path,
        "org.bluez.GattCharacteristic1",
        "StartNotify",
        NULL,
        NULL,
        G_DBUS_CALL_FLAGS_NONE,
        4000,
        b->cancellable,
        on_start_notify_done,
        ctx
    );
}

#ifdef VF_HAVE_GIO_UNIX
static void on_acquire_notify_done(GObject *source_object, GAsyncResult *res, gpointer user_data) {
    VfBluezAsyncCtx *ctx = (VfBluezAsyncCtx *)user_data;
    uint64_t gen = 0;
    VfLinuxBluezBean *b = async_ctx_acquire(ctx, &gen, NULL);
    GError *err = NULL;
    GUnixFDList *fd_list = NULL;
    GVariant *reply = g_dbus_connection_call_with_unix_fd_list_finish(
        G_DBUS_CONNECTION(source_object),
        &fd_list,
        res,
        &err
    );
    bool cancelled = err && g_error_matches(err, G_IO_ERROR, G_IO_ERROR_CANCELLED);
    if (err) {
        g_error_free(err);
    }
    async_ctx_release(ctx);
    if (cancelled || !b || gen != b->conn_generation) {
        if (reply) {
            g_variant_unref(reply);
        }
        if (fd_list) {
            g_object_unref(fd_list);
        }
        return;
    }

    if (!reply || !fd_list || !g_variant_is_of_type(reply, G_VARIANT_TYPE("(hq)"))) {
        if (reply) {
            g_variant_unref(reply);
        }
        if (fd_list) {
            g_object_unref(fd_list);
        }
        start_notify_dbus_fallback(b, gen);
        return;
    }

    gint32 fd_idx = -1;
    guint16 mtu = 0;
    g_variant_get(reply, "(hq)", &fd_idx, &mtu);
    g_variant_unref(reply);

    int fd = g_unix_fd_list_get(fd_list, fd_idx, NULL);
    g_object_unref(fd_list);
    if (fd < 0) {
        start_notify_dbus_fallback(b, gen);
        return;
    }

    int flags = fcntl(fd, F_GETFL, 0);
    if (flags >= 0) {
        (void)fcntl(fd, F_SETFL, flags | O_NONBLOCK);
    }
    b->notify_fd = fd;
    if (mtu >= 23u) {
        b->negotiated_max_write = (size_t)(mtu - 3u);
    } else if (mtu > 0u) {
        b->negotiated_max_write = VF_BLUEZ_FALLBACK_MIN_WRITE;
    }
    b->conn_state = VF_BLUEZ_CONN_READY;
    enqueue_connected_event(b);
    pump_next_queued_write(b);
}
#endif

static void enable_notify_characteristic(VfLinuxBluezBean *b, uint64_t gen) {
    if (!b || !b->sys_bus || gen != b->conn_generation) {
        return;
    }
#ifdef VF_HAVE_GIO_UNIX
    VfBluezAsyncCtx *ctx = async_ctx_new(b, gen, false);
    if (!ctx) {
        fail_active_connection(b);
        return;
    }
    b->conn_state = VF_BLUEZ_CONN_ENABLING_NOTIFY;
    GVariantBuilder opts;
    g_variant_builder_init(&opts, G_VARIANT_TYPE("a{sv}"));
    g_dbus_connection_call_with_unix_fd_list(
        b->sys_bus,
        VF_BLUEZ_BUS_NAME,
        b->active_notify_char_path,
        "org.bluez.GattCharacteristic1",
        "AcquireNotify",
        g_variant_new("(a{sv})", &opts),
        G_VARIANT_TYPE("(hq)"),
        G_DBUS_CALL_FLAGS_NONE,
        2500,
        NULL,
        b->cancellable,
        on_acquire_notify_done,
        ctx
    );
#else
    start_notify_dbus_fallback(b, gen);
#endif
}

static void on_gatt_objects_resolved(GObject *source_object, GAsyncResult *res, gpointer user_data) {
    VfBluezAsyncCtx *ctx = (VfBluezAsyncCtx *)user_data;
    uint64_t gen = 0;
    VfLinuxBluezBean *b = async_ctx_acquire(ctx, &gen, NULL);
    GError *err = NULL;
    GVariant *reply = g_dbus_connection_call_finish(G_DBUS_CONNECTION(source_object), res, &err);
    bool cancelled = err && g_error_matches(err, G_IO_ERROR, G_IO_ERROR_CANCELLED);
    if (err) {
        g_error_free(err);
    }
    async_ctx_release(ctx);
    if (cancelled || !b || gen != b->conn_generation) {
        if (reply) {
            g_variant_unref(reply);
        }
        return;
    }
    if (!reply || !g_variant_is_of_type(reply, G_VARIANT_TYPE("(a{oa{sa{sv}}})"))) {
        if (reply) {
            g_variant_unref(reply);
        }
        fail_active_connection(b);
        return;
    }

    b->active_write_char_path[0] = '\0';
    b->active_notify_char_path[0] = '\0';
    guint16 best_mtu = 0;

    GVariant *objects = g_variant_get_child_value(reply, 0);
    GVariantIter obj_iter;
    g_variant_iter_init(&obj_iter, objects);
    const gchar *obj_path = NULL;
    GVariant *ifaces_dict = NULL;

    while (g_variant_iter_next(&obj_iter, "{&o@a{sa{sv}}}", &obj_path, &ifaces_dict)) {
        if (is_child_object_path(obj_path, b->active_device_path)) {
            GVariant *char_props = g_variant_lookup_value(
                ifaces_dict,
                "org.bluez.GattCharacteristic1",
                G_VARIANT_TYPE_VARDICT
            );
            if (char_props) {
                const gchar *uuid_str = NULL;
                if (g_variant_lookup(char_props, "UUID", "&s", &uuid_str) && uuid_str) {
                    if (uuid_matches_write_7777(uuid_str)) {
                        copy_cstr(
                            b->active_write_char_path,
                            sizeof(b->active_write_char_path),
                            obj_path
                        );
                    } else if (uuid_matches_notify_8888(uuid_str)) {
                        copy_cstr(
                            b->active_notify_char_path,
                            sizeof(b->active_notify_char_path),
                            obj_path
                        );
                    }
                }
                guint16 char_mtu = 0;
                if (g_variant_lookup(char_props, "MTU", "q", &char_mtu) && char_mtu > best_mtu) {
                    best_mtu = char_mtu;
                }
                g_variant_unref(char_props);
            }
        }
        g_variant_unref(ifaces_dict);
    }

    g_variant_unref(objects);
    g_variant_unref(reply);

    if (b->active_write_char_path[0] == '\0' || b->active_notify_char_path[0] == '\0') {
        fail_active_connection(b);
        return;
    }

    if (best_mtu >= 23u) {
        b->negotiated_max_write = (size_t)(best_mtu - 3u);
    } else if (best_mtu > 0u) {
        b->negotiated_max_write = VF_BLUEZ_FALLBACK_MIN_WRITE;
    } else {
        b->negotiated_max_write = VF_BLUEZ_DEFAULT_MAX_WRITE;
    }

    enable_notify_characteristic(b, gen);
}

static void begin_gatt_discovery(VfLinuxBluezBean *b, uint64_t gen) {
    if (!b || !b->sys_bus || gen != b->conn_generation) {
        return;
    }
    VfBluezAsyncCtx *ctx = async_ctx_new(b, gen, false);
    if (!ctx) {
        fail_active_connection(b);
        return;
    }
    b->conn_state = VF_BLUEZ_CONN_RESOLVING_GATT;
    g_dbus_connection_call(
        b->sys_bus,
        VF_BLUEZ_BUS_NAME,
        "/",
        "org.freedesktop.DBus.ObjectManager",
        "GetManagedObjects",
        NULL,
        G_VARIANT_TYPE("(a{oa{sa{sv}}})"),
        G_DBUS_CALL_FLAGS_NONE,
        4000,
        b->cancellable,
        on_gatt_objects_resolved,
        ctx
    );
}

static void on_device_props_after_connect(GObject *source_object, GAsyncResult *res, gpointer user_data) {
    VfBluezAsyncCtx *ctx = (VfBluezAsyncCtx *)user_data;
    uint64_t gen = 0;
    VfLinuxBluezBean *b = async_ctx_acquire(ctx, &gen, NULL);
    GError *err = NULL;
    GVariant *reply = g_dbus_connection_call_finish(G_DBUS_CONNECTION(source_object), res, &err);
    bool cancelled = err && g_error_matches(err, G_IO_ERROR, G_IO_ERROR_CANCELLED);
    if (err) {
        g_error_free(err);
    }
    async_ctx_release(ctx);
    if (cancelled || !b || gen != b->conn_generation) {
        if (reply) {
            g_variant_unref(reply);
        }
        return;
    }
    if (!reply || !g_variant_is_of_type(reply, G_VARIANT_TYPE("(a{sv})"))) {
        if (reply) {
            g_variant_unref(reply);
        }
        fail_active_connection(b);
        return;
    }

    GVariant *props = g_variant_get_child_value(reply, 0);
    gboolean connected = FALSE;
    gboolean resolved = FALSE;
    (void)g_variant_lookup(props, "Connected", "b", &connected);
    (void)g_variant_lookup(props, "ServicesResolved", "b", &resolved);
    g_variant_unref(props);
    g_variant_unref(reply);

    if (!connected) {
        fail_active_connection(b);
        return;
    }
    if (resolved) {
        begin_gatt_discovery(b, gen);
    } else {
        b->conn_state = VF_BLUEZ_CONN_AWAITING_SERVICES;
    }
}

static void on_device_connect_done(GObject *source_object, GAsyncResult *res, gpointer user_data) {
    VfBluezAsyncCtx *ctx = (VfBluezAsyncCtx *)user_data;
    uint64_t gen = 0;
    VfLinuxBluezBean *b = async_ctx_acquire(ctx, &gen, NULL);
    GError *err = NULL;
    GVariant *reply = g_dbus_connection_call_finish(G_DBUS_CONNECTION(source_object), res, &err);
    if (reply) {
        g_variant_unref(reply);
    }
    bool cancelled = err && g_error_matches(err, G_IO_ERROR, G_IO_ERROR_CANCELLED);
    bool already_connected = err && (
        ascii_contains_ci(err->message, "Already Connected") ||
        ascii_contains_ci(err->message, "AlreadyConnected")
    );
    bool ok = (err == NULL) || already_connected;
    if (err) {
        g_error_free(err);
    }
    async_ctx_release(ctx);
    if (cancelled || !b || gen != b->conn_generation) {
        return;
    }
    if (!ok) {
        reset_active_link_state(b);
        enqueue_disconnected_event(b);
        return;
    }

    VfBluezAsyncCtx *pctx = async_ctx_new(b, gen, false);
    if (!pctx) {
        fail_active_connection(b);
        return;
    }
    b->conn_state = VF_BLUEZ_CONN_AWAITING_SERVICES;
    g_dbus_connection_call(
        b->sys_bus,
        VF_BLUEZ_BUS_NAME,
        b->active_device_path,
        "org.freedesktop.DBus.Properties",
        "GetAll",
        g_variant_new("(s)", "org.bluez.Device1"),
        G_VARIANT_TYPE("(a{sv})"),
        G_DBUS_CALL_FLAGS_NONE,
        3000,
        b->cancellable,
        on_device_props_after_connect,
        pctx
    );
}

static void on_start_discovery_done(GObject *source_object, GAsyncResult *res, gpointer user_data) {
    VfBluezAsyncCtx *ctx = (VfBluezAsyncCtx *)user_data;
    VfLinuxBluezBean *b = async_ctx_acquire(ctx, NULL, NULL);
    GError *err = NULL;
    GVariant *reply = g_dbus_connection_call_finish(G_DBUS_CONNECTION(source_object), res, &err);
    if (reply) {
        g_variant_unref(reply);
    }
    bool cancelled = err && g_error_matches(err, G_IO_ERROR, G_IO_ERROR_CANCELLED);
    bool in_progress = err && ascii_contains_ci(err->message, "InProgress");
    bool ok = (err == NULL) || in_progress;
    if (err) {
        g_error_free(err);
    }
    async_ctx_release(ctx);
    if (cancelled || !b) {
        return;
    }
    if (ok) {
        b->discovery_active = true;
        if (!b->want_scanning && b->sys_bus && b->adapter_path[0] != '\0') {
            b->discovery_active = false;
            g_dbus_connection_call(
                b->sys_bus,
                VF_BLUEZ_BUS_NAME,
                b->adapter_path,
                "org.bluez.Adapter1",
                "StopDiscovery",
                NULL,
                NULL,
                G_DBUS_CALL_FLAGS_NONE,
                2000,
                b->cancellable,
                NULL,
                NULL
            );
        }
    }
}

static void send_set_discovery_filter(VfLinuxBluezBean *b, bool include_duplicate_data);

static void on_set_discovery_filter_done(GObject *source_object, GAsyncResult *res, gpointer user_data) {
    VfBluezAsyncCtx *ctx = (VfBluezAsyncCtx *)user_data;
    bool tried_dups = false;
    VfLinuxBluezBean *b = async_ctx_acquire(ctx, NULL, &tried_dups);
    GError *err = NULL;
    GVariant *reply = g_dbus_connection_call_finish(G_DBUS_CONNECTION(source_object), res, &err);
    if (reply) {
        g_variant_unref(reply);
    }
    bool cancelled = err && g_error_matches(err, G_IO_ERROR, G_IO_ERROR_CANCELLED);
    bool had_err = (err != NULL);
    if (err) {
        g_error_free(err);
    }
    async_ctx_release(ctx);
    if (cancelled || !b || !b->want_scanning || !b->sys_bus || b->adapter_path[0] == '\0') {
        return;
    }
    /* Older BlueZ releases reject `DuplicateData` in SetDiscoveryFilter; retry with `Transport = "le"`. */
    if (had_err && tried_dups) {
        send_set_discovery_filter(b, false);
        return;
    }

    VfBluezAsyncCtx *sctx = async_ctx_new(b, 0, false);
    if (!sctx) {
        return;
    }
    g_dbus_connection_call(
        b->sys_bus,
        VF_BLUEZ_BUS_NAME,
        b->adapter_path,
        "org.bluez.Adapter1",
        "StartDiscovery",
        NULL,
        NULL,
        G_DBUS_CALL_FLAGS_NONE,
        4000,
        b->cancellable,
        on_start_discovery_done,
        sctx
    );
}

static void send_set_discovery_filter(VfLinuxBluezBean *b, bool include_duplicate_data) {
    if (!b || !b->sys_bus || b->adapter_path[0] == '\0') {
        return;
    }
    VfBluezAsyncCtx *ctx = async_ctx_new(b, 0, include_duplicate_data);
    if (!ctx) {
        return;
    }
    GVariantBuilder filter;
    g_variant_builder_init(&filter, G_VARIANT_TYPE("a{sv}"));
    g_variant_builder_add(&filter, "{sv}", "Transport", g_variant_new_string("le"));
    if (include_duplicate_data) {
        g_variant_builder_add(&filter, "{sv}", "DuplicateData", g_variant_new_boolean(TRUE));
    }
    g_dbus_connection_call(
        b->sys_bus,
        VF_BLUEZ_BUS_NAME,
        b->adapter_path,
        "org.bluez.Adapter1",
        "SetDiscoveryFilter",
        g_variant_new("(a{sv})", &filter),
        NULL,
        G_DBUS_CALL_FLAGS_NONE,
        3000,
        b->cancellable,
        on_set_discovery_filter_done,
        ctx
    );
}

static void ingest_managed_objects(VfLinuxBluezBean *b, GVariant *objects, bool emit_if_scanning) {
    if (!b || !objects) {
        return;
    }
    char first_adapter[VF_BLUEZ_OBJ_PATH_CAP] = {0};
    GVariantIter obj_iter;
    g_variant_iter_init(&obj_iter, objects);
    const gchar *obj_path = NULL;
    GVariant *ifaces_dict = NULL;

    while (g_variant_iter_next(&obj_iter, "{&o@a{sa{sv}}}", &obj_path, &ifaces_dict)) {
        GVariant *adapter_props = g_variant_lookup_value(
            ifaces_dict,
            "org.bluez.Adapter1",
            G_VARIANT_TYPE_VARDICT
        );
        if (adapter_props) {
            if (first_adapter[0] == '\0' || strcmp(obj_path, VF_BLUEZ_DEFAULT_ADAPTER) == 0) {
                copy_cstr(first_adapter, sizeof(first_adapter), obj_path);
            }
            g_variant_unref(adapter_props);
        }

        GVariant *dev_props = g_variant_lookup_value(
            ifaces_dict,
            "org.bluez.Device1",
            G_VARIANT_TYPE_VARDICT
        );
        if (dev_props) {
            VfBluezDeviceEntry *dev = find_or_alloc_device(b, obj_path);
            if (dev) {
                update_device_from_props(dev, dev_props, NULL);
                if (emit_if_scanning && b->want_scanning) {
                    enqueue_discovered_event(b, dev);
                }
            }
            g_variant_unref(dev_props);
        }
        g_variant_unref(ifaces_dict);
    }

    if (first_adapter[0] != '\0') {
        bool adapter_changed = strcmp(b->adapter_path, first_adapter) != 0;
        copy_cstr(b->adapter_path, sizeof(b->adapter_path), first_adapter);
        b->has_adapter = true;
        if (b->want_scanning && (!b->discovery_active || adapter_changed)) {
            send_set_discovery_filter(b, true);
        }
    }
}

static void on_initial_managed_objects(GObject *source_object, GAsyncResult *res, gpointer user_data) {
    VfBluezAsyncCtx *ctx = (VfBluezAsyncCtx *)user_data;
    VfLinuxBluezBean *b = async_ctx_acquire(ctx, NULL, NULL);
    GError *err = NULL;
    GVariant *reply = g_dbus_connection_call_finish(G_DBUS_CONNECTION(source_object), res, &err);
    bool cancelled = err && g_error_matches(err, G_IO_ERROR, G_IO_ERROR_CANCELLED);
    if (err) {
        g_error_free(err);
    }
    async_ctx_release(ctx);
    if (cancelled || !b) {
        if (reply) {
            g_variant_unref(reply);
        }
        return;
    }
    if (!reply || !g_variant_is_of_type(reply, G_VARIANT_TYPE("(a{oa{sa{sv}}})"))) {
        if (reply) {
            g_variant_unref(reply);
        }
        return;
    }
    GVariant *objects = g_variant_get_child_value(reply, 0);
    ingest_managed_objects(b, objects, true);
    g_variant_unref(objects);
    g_variant_unref(reply);
}

static void on_bluez_interfaces_added(
    GDBusConnection *connection,
    const gchar *sender_name,
    const gchar *object_path,
    const gchar *interface_name,
    const gchar *signal_name,
    GVariant *parameters,
    gpointer user_data
) {
    (void)connection;
    (void)sender_name;
    (void)object_path;
    (void)interface_name;
    (void)signal_name;

    VfLinuxBluezBean *b = (VfLinuxBluezBean *)user_data;
    if (!b || !parameters || !g_variant_is_of_type(parameters, G_VARIANT_TYPE("(oa{sa{sv}})"))) {
        return;
    }

    const gchar *added_path = NULL;
    GVariant *ifaces_dict = NULL;
    g_variant_get(parameters, "(&o@a{sa{sv}})", &added_path, &ifaces_dict);

    GVariant *adapter_props = g_variant_lookup_value(
        ifaces_dict,
        "org.bluez.Adapter1",
        G_VARIANT_TYPE_VARDICT
    );
    if (adapter_props) {
        if (!b->has_adapter) {
            copy_cstr(b->adapter_path, sizeof(b->adapter_path), added_path);
            b->has_adapter = true;
            if (b->want_scanning) {
                send_set_discovery_filter(b, true);
            }
        }
        g_variant_unref(adapter_props);
    }

    GVariant *dev_props = g_variant_lookup_value(
        ifaces_dict,
        "org.bluez.Device1",
        G_VARIANT_TYPE_VARDICT
    );
    if (dev_props) {
        VfBluezDeviceEntry *dev = find_or_alloc_device(b, added_path);
        if (dev) {
            update_device_from_props(dev, dev_props, NULL);
            if (b->want_scanning) {
                enqueue_discovered_event(b, dev);
            }
        }
        g_variant_unref(dev_props);
    }

    g_variant_unref(ifaces_dict);
}

static void on_bluez_properties_changed(
    GDBusConnection *connection,
    const gchar *sender_name,
    const gchar *object_path,
    const gchar *interface_name,
    const gchar *signal_name,
    GVariant *parameters,
    gpointer user_data
) {
    (void)connection;
    (void)sender_name;
    (void)interface_name;
    (void)signal_name;

    VfLinuxBluezBean *b = (VfLinuxBluezBean *)user_data;
    if (!b || !object_path || !parameters ||
        !g_variant_is_of_type(parameters, G_VARIANT_TYPE("(sa{sv}as)"))) {
        return;
    }

    const gchar *changed_iface = NULL;
    GVariant *changed_props = NULL;
    GVariant *invalidated = NULL;
    g_variant_get(parameters, "(&s@a{sv}@as)", &changed_iface, &changed_props, &invalidated);

    if (strcmp(changed_iface, "org.bluez.Device1") == 0) {
        VfBluezDeviceEntry *dev = find_or_alloc_device(b, object_path);
        bool adv_relevant = false;
        if (dev) {
            update_device_from_props(dev, changed_props, &adv_relevant);
            if (b->want_scanning && adv_relevant) {
                enqueue_discovered_event(b, dev);
            }
        }

        if (b->active_device_path[0] != '\0' && strcmp(object_path, b->active_device_path) == 0) {
            gboolean connected = TRUE;
            if (g_variant_lookup(changed_props, "Connected", "b", &connected) && !connected) {
                if (b->conn_state != VF_BLUEZ_CONN_IDLE) {
                    char dropped_path[VF_BLUEZ_OBJ_PATH_CAP];
                    copy_cstr(dropped_path, sizeof(dropped_path), b->active_device_path);
                    b->conn_generation += 1u;
                    reset_active_link_state(b);
                    VfLinuxBluezEvent ev;
                    memset(&ev, 0, sizeof(ev));
                    ev.event_tag = VF_LINUX_BLUEZ_EVENT_DISCONNECTED;
                    copy_cstr(ev.peripheral_id, sizeof(ev.peripheral_id), dropped_path);
                    push_event(b, &ev);
                }
            } else {
                gboolean services_resolved = FALSE;
                if (b->conn_state == VF_BLUEZ_CONN_AWAITING_SERVICES &&
                    g_variant_lookup(changed_props, "ServicesResolved", "b", &services_resolved) &&
                    services_resolved) {
                    begin_gatt_discovery(b, b->conn_generation);
                }
            }
        }
    } else if (strcmp(changed_iface, "org.bluez.GattCharacteristic1") == 0) {
        if (b->notify_fd < 0 &&
            b->active_notify_char_path[0] != '\0' &&
            strcmp(object_path, b->active_notify_char_path) == 0) {
            GVariant *val_var = g_variant_lookup_value(
                changed_props,
                "Value",
                G_VARIANT_TYPE_BYTESTRING
            );
            if (val_var) {
                gsize n_bytes = 0;
                const guint8 *bytes = (const guint8 *)g_variant_get_fixed_array(
                    val_var,
                    &n_bytes,
                    sizeof(guint8)
                );
                if (bytes && n_bytes > 0) {
                    enqueue_gatt_notify_bytes(b, bytes, (size_t)n_bytes);
                }
                g_variant_unref(val_var);
            }
        }

        if ((b->active_write_char_path[0] != '\0' &&
             strcmp(object_path, b->active_write_char_path) == 0) ||
            (b->active_notify_char_path[0] != '\0' &&
             strcmp(object_path, b->active_notify_char_path) == 0)) {
            guint16 new_mtu = 0;
            if (g_variant_lookup(changed_props, "MTU", "q", &new_mtu) && new_mtu >= 23u) {
                size_t max_w = (size_t)(new_mtu - 3u);
                if (max_w != b->negotiated_max_write) {
                    b->negotiated_max_write = max_w;
                    if (b->conn_state == VF_BLUEZ_CONN_READY) {
                        enqueue_mtu_event(b, max_w);
                    }
                }
            }
        }
    }

    g_variant_unref(changed_props);
    g_variant_unref(invalidated);
}

static bool resolve_target_device_path(
    const VfLinuxBluezBean *b,
    const uint8_t mac_bytes[6],
    const char *peripheral_hint,
    char out_path[VF_BLUEZ_OBJ_PATH_CAP]
) {
    out_path[0] = '\0';
    if (peripheral_hint && strncmp(peripheral_hint, "/org/bluez/", 11) == 0) {
        copy_cstr(out_path, VF_BLUEZ_OBJ_PATH_CAP, peripheral_hint);
        return true;
    }

    if (mac_bytes) {
        for (size_t i = 0; i < VF_BLUEZ_DEVICE_CACHE_CAP; ++i) {
            const VfBluezDeviceEntry *dev = &b->devices[i];
            if (!dev->in_use) {
                continue;
            }
            if (dev->has_addr_mac && memcmp(dev->addr_mac, mac_bytes, 6) == 0) {
                copy_cstr(out_path, VF_BLUEZ_OBJ_PATH_CAP, dev->object_path);
                return true;
            }
            if (dev->mfr_len >= 6u && memcmp(dev->mfr_bytes, mac_bytes, 6) == 0) {
                copy_cstr(out_path, VF_BLUEZ_OBJ_PATH_CAP, dev->object_path);
                return true;
            }
        }
    }

    const char *adapter = b->adapter_path[0] != '\0' ? b->adapter_path : VF_BLUEZ_DEFAULT_ADAPTER;
    if (mac_bytes && strlen(adapter) + 23u < VF_BLUEZ_OBJ_PATH_CAP) {
        snprintf(
            out_path,
            VF_BLUEZ_OBJ_PATH_CAP,
            "%.120s/dev_%02X_%02X_%02X_%02X_%02X_%02X",
            adapter,
            (unsigned int)mac_bytes[0],
            (unsigned int)mac_bytes[1],
            (unsigned int)mac_bytes[2],
            (unsigned int)mac_bytes[3],
            (unsigned int)mac_bytes[4],
            (unsigned int)mac_bytes[5]
        );
        return true;
    }

    return false;
}

int32_t vf_linux_bluez_bean_create(VfLinuxBluezBean **out_bean) {
    if (!out_bean) {
        return VF_ERR_INVALID_VALUE;
    }
    *out_bean = NULL;

    VfLinuxBluezBean *b = (VfLinuxBluezBean *)calloc(1, sizeof(VfLinuxBluezBean));
    if (!b) {
        return VF_ERR_CONTEXT_UNAVAILABLE;
    }
    b->notify_fd = -1;
    b->negotiated_max_write = VF_BLUEZ_DEFAULT_MAX_WRITE;
    b->shared_ref = (VfBluezSharedRef *)calloc(1, sizeof(VfBluezSharedRef));
    if (!b->shared_ref) {
        free(b);
        return VF_ERR_CONTEXT_UNAVAILABLE;
    }
    b->shared_ref->owner = b;
    b->shared_ref->ref_count = 1;

    GError *err = NULL;
    b->sys_bus = g_bus_get_sync(G_BUS_TYPE_SYSTEM, NULL, &err);
    if (!b->sys_bus) {
        if (err) {
            g_error_free(err);
        }
        *out_bean = b;
        return VF_OK;
    }

    b->cancellable = g_cancellable_new();
    copy_cstr(b->adapter_path, sizeof(b->adapter_path), VF_BLUEZ_DEFAULT_ADAPTER);

    b->sub_added_id = g_dbus_connection_signal_subscribe(
        b->sys_bus,
        VF_BLUEZ_BUS_NAME,
        "org.freedesktop.DBus.ObjectManager",
        "InterfacesAdded",
        NULL,
        NULL,
        G_DBUS_SIGNAL_FLAGS_NONE,
        on_bluez_interfaces_added,
        b,
        NULL
    );

    b->sub_props_id = g_dbus_connection_signal_subscribe(
        b->sys_bus,
        VF_BLUEZ_BUS_NAME,
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        NULL,
        NULL,
        G_DBUS_SIGNAL_FLAGS_NONE,
        on_bluez_properties_changed,
        b,
        NULL
    );

    VfBluezAsyncCtx *init_ctx = async_ctx_new(b, 0, false);
    if (init_ctx) {
        g_dbus_connection_call(
            b->sys_bus,
            VF_BLUEZ_BUS_NAME,
            "/",
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
            NULL,
            G_VARIANT_TYPE("(a{oa{sa{sv}}})"),
            G_DBUS_CALL_FLAGS_NONE,
            3000,
            b->cancellable,
            on_initial_managed_objects,
            init_ctx
        );
    }

    *out_bean = b;
    return VF_OK;
}

void vf_linux_bluez_bean_destroy(VfLinuxBluezBean *bean) {
    if (!bean) {
        return;
    }
    bean->want_scanning = false;
    bean->conn_generation += 1u;

    if (bean->notify_fd >= 0) {
        close(bean->notify_fd);
        bean->notify_fd = -1;
    }

    if (bean->cancellable) {
        g_cancellable_cancel(bean->cancellable);
    }

    if (bean->sys_bus) {
        if (bean->sub_added_id != 0) {
            g_dbus_connection_signal_unsubscribe(bean->sys_bus, bean->sub_added_id);
            bean->sub_added_id = 0;
        }
        if (bean->sub_props_id != 0) {
            g_dbus_connection_signal_unsubscribe(bean->sys_bus, bean->sub_props_id);
            bean->sub_props_id = 0;
        }
        if (bean->discovery_active && bean->adapter_path[0] != '\0') {
            g_dbus_connection_call(
                bean->sys_bus,
                VF_BLUEZ_BUS_NAME,
                bean->adapter_path,
                "org.bluez.Adapter1",
                "StopDiscovery",
                NULL,
                NULL,
                G_DBUS_CALL_FLAGS_NONE,
                500,
                NULL,
                NULL,
                NULL
            );
        }
        g_object_unref(bean->sys_bus);
        bean->sys_bus = NULL;
    }

    if (bean->cancellable) {
        g_object_unref(bean->cancellable);
        bean->cancellable = NULL;
    }

    if (bean->shared_ref) {
        bean->shared_ref->owner = NULL;
        bean->shared_ref->ref_count -= 1;
        if (bean->shared_ref->ref_count <= 0) {
            free(bean->shared_ref);
        }
        bean->shared_ref = NULL;
    }

    free(bean);
}

bool vf_linux_bluez_bean_is_available(const VfLinuxBluezBean *bean) {
    return bean && bean->sys_bus != NULL && bean->has_adapter;
}

int32_t vf_linux_bluez_bean_start_scan(VfLinuxBluezBean *bean) {
    if (!bean) {
        return VF_ERR_INVALID_VALUE;
    }
    if (!bean->sys_bus) {
        return VF_OK;
    }
    bean->want_scanning = true;

    for (size_t i = 0; i < VF_BLUEZ_DEVICE_CACHE_CAP; ++i) {
        if (bean->devices[i].in_use) {
            enqueue_discovered_event(bean, &bean->devices[i]);
        }
    }

    VfBluezAsyncCtx *mctx = async_ctx_new(bean, 0, false);
    if (mctx) {
        g_dbus_connection_call(
            bean->sys_bus,
            VF_BLUEZ_BUS_NAME,
            "/",
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
            NULL,
            G_VARIANT_TYPE("(a{oa{sa{sv}}})"),
            G_DBUS_CALL_FLAGS_NONE,
            3000,
            bean->cancellable,
            on_initial_managed_objects,
            mctx
        );
    }

    if (bean->adapter_path[0] != '\0') {
        send_set_discovery_filter(bean, true);
    }
    return VF_OK;
}

int32_t vf_linux_bluez_bean_stop_scan(VfLinuxBluezBean *bean) {
    if (!bean) {
        return VF_ERR_INVALID_VALUE;
    }
    bean->want_scanning = false;
    if (bean->sys_bus && bean->discovery_active && bean->adapter_path[0] != '\0') {
        bean->discovery_active = false;
        g_dbus_connection_call(
            bean->sys_bus,
            VF_BLUEZ_BUS_NAME,
            bean->adapter_path,
            "org.bluez.Adapter1",
            "StopDiscovery",
            NULL,
            NULL,
            G_DBUS_CALL_FLAGS_NONE,
            2000,
            bean->cancellable,
            NULL,
            NULL
        );
    }
    return VF_OK;
}

int32_t vf_linux_bluez_bean_connect(
    VfLinuxBluezBean *bean,
    const uint8_t mac_bytes[6],
    const char *peripheral_hint
) {
    if (!bean || !mac_bytes) {
        return VF_ERR_INVALID_VALUE;
    }
    if (!bean->sys_bus) {
        enqueue_disconnected_event(bean);
        return VF_OK;
    }

    char target_path[VF_BLUEZ_OBJ_PATH_CAP];
    if (!resolve_target_device_path(bean, mac_bytes, peripheral_hint, target_path)) {
        enqueue_disconnected_event(bean);
        return VF_OK;
    }

    bean->conn_generation += 1u;
    uint64_t gen = bean->conn_generation;
    reset_active_link_state(bean);
    copy_cstr(bean->active_device_path, sizeof(bean->active_device_path), target_path);
    bean->conn_state = VF_BLUEZ_CONN_CONNECTING;

    VfBluezAsyncCtx *ctx = async_ctx_new(bean, gen, false);
    if (!ctx) {
        reset_active_link_state(bean);
        enqueue_disconnected_event(bean);
        return VF_ERR_CONTEXT_UNAVAILABLE;
    }

    g_dbus_connection_call(
        bean->sys_bus,
        VF_BLUEZ_BUS_NAME,
        bean->active_device_path,
        "org.bluez.Device1",
        "Connect",
        NULL,
        NULL,
        G_DBUS_CALL_FLAGS_NONE,
        9500,
        bean->cancellable,
        on_device_connect_done,
        ctx
    );
    return VF_OK;
}

int32_t vf_linux_bluez_bean_disconnect(VfLinuxBluezBean *bean) {
    if (!bean) {
        return VF_ERR_INVALID_VALUE;
    }
    char prev_path[VF_BLUEZ_OBJ_PATH_CAP];
    copy_cstr(prev_path, sizeof(prev_path), bean->active_device_path);
    bool was_active = (bean->conn_state != VF_BLUEZ_CONN_IDLE) || (prev_path[0] != '\0');
    bean->conn_generation += 1u;
    reset_active_link_state(bean);

    if (bean->sys_bus && prev_path[0] != '\0') {
        g_dbus_connection_call(
            bean->sys_bus,
            VF_BLUEZ_BUS_NAME,
            prev_path,
            "org.bluez.Device1",
            "Disconnect",
            NULL,
            NULL,
            G_DBUS_CALL_FLAGS_NONE,
            2500,
            bean->cancellable,
            NULL,
            NULL
        );
    }

    if (was_active) {
        VfLinuxBluezEvent ev;
        memset(&ev, 0, sizeof(ev));
        ev.event_tag = VF_LINUX_BLUEZ_EVENT_DISCONNECTED;
        copy_cstr(ev.peripheral_id, sizeof(ev.peripheral_id), prev_path);
        push_event(bean, &ev);
    }
    return VF_OK;
}

int32_t vf_linux_bluez_bean_write_gatt(
    VfLinuxBluezBean *bean,
    const uint8_t *data_ptr,
    size_t data_len
) {
    if (!bean || (!data_ptr && data_len > 0)) {
        return VF_ERR_INVALID_VALUE;
    }
    if (data_len == 0 || !bean->sys_bus || bean->conn_state != VF_BLUEZ_CONN_READY) {
        return VF_OK;
    }

    size_t offset = 0;
    while (offset < data_len) {
        if (bean->write_count >= VF_BLUEZ_WRITE_QUEUE_CAP) {
            return VF_ERR_BUFFER_TOO_SMALL;
        }
        size_t chunk = data_len - offset;
        if (chunk > VF_BLUEZ_MAX_NOTIFY_LEN) {
            chunk = VF_BLUEZ_MAX_NOTIFY_LEN;
        }
        size_t slot = (bean->write_head + bean->write_count) % VF_BLUEZ_WRITE_QUEUE_CAP;
        bean->write_queue[slot].len = chunk;
        memcpy(bean->write_queue[slot].bytes, data_ptr + offset, chunk);
        bean->write_count += 1u;
        offset += chunk;
    }

    pump_next_queued_write(bean);
    return VF_OK;
}

void vf_linux_bluez_bean_pump(VfLinuxBluezBean *bean) {
    if (!bean) {
        return;
    }
    GMainContext *ctx = g_main_context_default();
    if (ctx) {
        int guard = 0;
        while (g_main_context_pending(ctx) && guard < 128) {
            g_main_context_iteration(ctx, FALSE);
            ++guard;
        }
    }

    if (bean->notify_fd >= 0) {
        uint8_t buf[VF_BLUEZ_MAX_NOTIFY_LEN];
        int reads = 0;
        while (reads < 128) {
            ssize_t n = read(bean->notify_fd, buf, sizeof(buf));
            if (n > 0) {
                enqueue_gatt_notify_bytes(bean, buf, (size_t)n);
                ++reads;
            } else if (n == 0) {
                char dropped_path[VF_BLUEZ_OBJ_PATH_CAP];
                copy_cstr(dropped_path, sizeof(dropped_path), bean->active_device_path);
                bean->conn_generation += 1u;
                reset_active_link_state(bean);
                VfLinuxBluezEvent ev;
                memset(&ev, 0, sizeof(ev));
                ev.event_tag = VF_LINUX_BLUEZ_EVENT_DISCONNECTED;
                copy_cstr(ev.peripheral_id, sizeof(ev.peripheral_id), dropped_path);
                push_event(bean, &ev);
                break;
            } else {
                if (errno == EINTR) {
                    continue;
                }
                if (errno == EAGAIN || errno == EWOULDBLOCK) {
                    break;
                }
                char dropped_path[VF_BLUEZ_OBJ_PATH_CAP];
                copy_cstr(dropped_path, sizeof(dropped_path), bean->active_device_path);
                bean->conn_generation += 1u;
                reset_active_link_state(bean);
                VfLinuxBluezEvent ev;
                memset(&ev, 0, sizeof(ev));
                ev.event_tag = VF_LINUX_BLUEZ_EVENT_DISCONNECTED;
                copy_cstr(ev.peripheral_id, sizeof(ev.peripheral_id), dropped_path);
                push_event(bean, &ev);
                break;
            }
        }
    }
}

int32_t vf_linux_bluez_bean_poll_event(
    VfLinuxBluezBean *bean,
    VfLinuxBluezEvent *out_event
) {
    if (!bean || !out_event) {
        return VF_ERR_INVALID_VALUE;
    }
    if (bean->ev_count == 0) {
        out_event->event_tag = VF_LINUX_BLUEZ_EVENT_NONE;
        out_event->data_len = 0;
        return VF_OK;
    }
    *out_event = bean->events[bean->ev_head];
    bean->ev_head = (bean->ev_head + 1u) % VF_BLUEZ_EVENT_RING_CAP;
    bean->ev_count -= 1u;
    return VF_OK;
}
