#ifndef VOXFLOW_LINUX_BLUEZ_BEAN_H
#define VOXFLOW_LINUX_BLUEZ_BEAN_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "voxflow.h"

#ifdef __cplusplus
extern "C" {
#endif

#define VF_BLUEZ_OBJ_PATH_CAP 160u
#define VF_BLUEZ_NAME_CAP 96u
#define VF_BLUEZ_MAX_MFR_LEN 64u
#define VF_BLUEZ_MAX_NOTIFY_LEN 520u

enum VfLinuxBluezEventTag {
    VF_LINUX_BLUEZ_EVENT_NONE = 0,
    VF_LINUX_BLUEZ_EVENT_DISCOVERED = 1,
    VF_LINUX_BLUEZ_EVENT_CONNECTED = 2,
    VF_LINUX_BLUEZ_EVENT_MTU_UPDATED = 3,
    VF_LINUX_BLUEZ_EVENT_DISCONNECTED = 4,
    VF_LINUX_BLUEZ_EVENT_GATT_NOTIFY = 5
};

typedef struct VfLinuxBluezBean VfLinuxBluezBean;

typedef struct VfLinuxBluezEvent {
    uint32_t event_tag;
    int16_t rssi;
    bool service_matched;
    size_t max_write_len;
    size_t data_len;
    char peripheral_id[VF_BLUEZ_OBJ_PATH_CAP];
    char local_name[VF_BLUEZ_NAME_CAP];
    uint8_t data[VF_BLUEZ_MAX_NOTIFY_LEN];
} VfLinuxBluezEvent;

/** Connects to `G_BUS_TYPE_SYSTEM` for `org.bluez` BLE GATT, degrading cleanly when D-Bus or BlueZ is absent. */
int32_t vf_linux_bluez_bean_create(VfLinuxBluezBean **out_bean);

/** Cancels pending async D-Bus calls, closes notify fds, and frees `bean` (`NULL`-safe). */
void vf_linux_bluez_bean_destroy(VfLinuxBluezBean *bean);

/** Returns `true` when connected to `G_BUS_TYPE_SYSTEM` with an active `org.bluez` connection. */
bool vf_linux_bluez_bean_is_available(const VfLinuxBluezBean *bean);

/** Starts BLE LE discovery (`Transport = "le"`, `DuplicateData = true`) on `org.bluez.Adapter1`. */
int32_t vf_linux_bluez_bean_start_scan(VfLinuxBluezBean *bean);

/** Stops active BLE discovery on `org.bluez.Adapter1`. */
int32_t vf_linux_bluez_bean_stop_scan(VfLinuxBluezBean *bean);

/** Initiates an asynchronous BLE GATT connection by `peripheral_hint` or 6-byte `mac_bytes`. */
int32_t vf_linux_bluez_bean_connect(
    VfLinuxBluezBean *bean,
    const uint8_t mac_bytes[6],
    const char *peripheral_hint
);

/** Asynchronously disconnects the active or connecting `org.bluez.Device1`. */
int32_t vf_linux_bluez_bean_disconnect(VfLinuxBluezBean *bean);

/** Queues an asynchronous `WriteWithoutResponse` (`type = "command"`) payload to GATT characteristic `00007777-...`. */
int32_t vf_linux_bluez_bean_write_gatt(
    VfLinuxBluezBean *bean,
    const uint8_t *data_ptr,
    size_t data_len
);

/** Pumps non-blocking GLib D-Bus and `AcquireNotify` socket events. */
void vf_linux_bluez_bean_pump(VfLinuxBluezBean *bean);

/** Pops the next queued `VfLinuxBluezEvent` (`VF_LINUX_BLUEZ_EVENT_NONE` when empty). */
int32_t vf_linux_bluez_bean_poll_event(
    VfLinuxBluezBean *bean,
    VfLinuxBluezEvent *out_event
);

#ifdef __cplusplus
}
#endif

#endif
