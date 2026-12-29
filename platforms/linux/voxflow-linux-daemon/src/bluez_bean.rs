#[cfg(target_os = "linux")]
use core::ffi::c_char;

use voxflow_bean::{BeanController, BeanTransportCmd};
use voxflow_core::Millis;

#[cfg(target_os = "linux")]
const VF_BLUEZ_OBJ_PATH_CAP: usize = 160;
#[cfg(target_os = "linux")]
const VF_BLUEZ_NAME_CAP: usize = 96;
#[cfg(target_os = "linux")]
const VF_BLUEZ_MAX_NOTIFY_LEN: usize = 520;

#[cfg(target_os = "linux")]
const VF_LINUX_BLUEZ_EVENT_NONE: u32 = 0;
#[cfg(target_os = "linux")]
const VF_LINUX_BLUEZ_EVENT_DISCOVERED: u32 = 1;
#[cfg(target_os = "linux")]
const VF_LINUX_BLUEZ_EVENT_CONNECTED: u32 = 2;
#[cfg(target_os = "linux")]
const VF_LINUX_BLUEZ_EVENT_MTU_UPDATED: u32 = 3;
#[cfg(target_os = "linux")]
const VF_LINUX_BLUEZ_EVENT_DISCONNECTED: u32 = 4;
#[cfg(target_os = "linux")]
const VF_LINUX_BLUEZ_EVENT_GATT_NOTIFY: u32 = 5;

#[cfg(target_os = "linux")]
#[repr(C)]
struct VfLinuxBluezBean {
    _private: [u8; 0],
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct VfLinuxBluezEvent {
    event_tag: u32,
    rssi: i16,
    service_matched: bool,
    max_write_len: usize,
    data_len: usize,
    peripheral_id: [c_char; VF_BLUEZ_OBJ_PATH_CAP],
    local_name: [c_char; VF_BLUEZ_NAME_CAP],
    data: [u8; VF_BLUEZ_MAX_NOTIFY_LEN],
}

#[cfg(target_os = "linux")]
impl Default for VfLinuxBluezEvent {
    fn default() -> Self {
        Self {
            event_tag: VF_LINUX_BLUEZ_EVENT_NONE,
            rssi: 0,
            service_matched: false,
            max_write_len: 0,
            data_len: 0,
            peripheral_id: [0; VF_BLUEZ_OBJ_PATH_CAP],
            local_name: [0; VF_BLUEZ_NAME_CAP],
            data: [0; VF_BLUEZ_MAX_NOTIFY_LEN],
        }
    }
}

#[cfg(target_os = "linux")]
extern "C" {
    fn vf_linux_bluez_bean_create(out_bean: *mut *mut VfLinuxBluezBean) -> i32;
    fn vf_linux_bluez_bean_destroy(bean: *mut VfLinuxBluezBean);
    fn vf_linux_bluez_bean_is_available(bean: *const VfLinuxBluezBean) -> bool;
    fn vf_linux_bluez_bean_start_scan(bean: *mut VfLinuxBluezBean) -> i32;
    fn vf_linux_bluez_bean_stop_scan(bean: *mut VfLinuxBluezBean) -> i32;
    fn vf_linux_bluez_bean_connect(
        bean: *mut VfLinuxBluezBean,
        mac_bytes: *const u8,
        peripheral_hint: *const c_char,
    ) -> i32;
    fn vf_linux_bluez_bean_disconnect(bean: *mut VfLinuxBluezBean) -> i32;
    fn vf_linux_bluez_bean_write_gatt(
        bean: *mut VfLinuxBluezBean,
        data_ptr: *const u8,
        data_len: usize,
    ) -> i32;
    fn vf_linux_bluez_bean_pump(bean: *mut VfLinuxBluezBean);
    fn vf_linux_bluez_bean_poll_event(
        bean: *mut VfLinuxBluezBean,
        out_event: *mut VfLinuxBluezEvent,
    ) -> i32;
}

#[cfg(target_os = "linux")]
fn c_buf_to_str(buf: &[c_char]) -> Option<&str> {
    let nul_pos = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    if nul_pos == 0 {
        return None;
    }
    let bytes = unsafe { core::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), nul_pos) };
    core::str::from_utf8(bytes).ok()
}

/// Safe RAII wrapper around the native Linux BlueZ `org.bluez` `GDBus` BLE GATT adapter.
pub struct BluezBeanAdapter {
    #[cfg(target_os = "linux")]
    raw: *mut VfLinuxBluezBean,
}

impl BluezBeanAdapter {
    /// Connects to `G_BUS_TYPE_SYSTEM` (`org.bluez`), degrading gracefully when system D-Bus or BlueZ is absent.
    pub fn new() -> Self {
        #[cfg(target_os = "linux")]
        {
            let mut ptr: *mut VfLinuxBluezBean = core::ptr::null_mut();
            let rc = unsafe { vf_linux_bluez_bean_create(&mut ptr) };
            if rc != voxflow_ffi::VF_OK {
                ptr = core::ptr::null_mut();
            }
            Self { raw: ptr }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self {}
        }
    }

    /// Returns `true` when system D-Bus and an `org.bluez.Adapter1` HCI controller are online.
    pub fn is_available(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            !self.raw.is_null() && unsafe { vf_linux_bluez_bean_is_available(self.raw) }
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// Dispatches a single [`BeanTransportCmd`] to BlueZ asynchronously without blocking the daemon loop.
    pub fn execute_cmd(&mut self, cmd: BeanTransportCmd) {
        #[cfg(target_os = "linux")]
        {
            if self.raw.is_null() {
                return;
            }
            match cmd {
                BeanTransportCmd::StartScan => unsafe {
                    let _ = vf_linux_bluez_bean_start_scan(self.raw);
                },
                BeanTransportCmd::StopScan => unsafe {
                    let _ = vf_linux_bluez_bean_stop_scan(self.raw);
                },
                BeanTransportCmd::Connect {
                    mac,
                    peripheral_hint,
                } => {
                    let hint_c = peripheral_hint.and_then(|s| std::ffi::CString::new(s).ok());
                    let hint_ptr = hint_c.as_ref().map_or(core::ptr::null(), |c| c.as_ptr());
                    unsafe {
                        let _ = vf_linux_bluez_bean_connect(
                            self.raw,
                            mac.as_bytes().as_ptr(),
                            hint_ptr,
                        );
                    }
                }
                BeanTransportCmd::Disconnect => unsafe {
                    let _ = vf_linux_bluez_bean_disconnect(self.raw);
                },
                BeanTransportCmd::WriteGatt { data } => {
                    if !data.is_empty() {
                        unsafe {
                            let _ =
                                vf_linux_bluez_bean_write_gatt(self.raw, data.as_ptr(), data.len());
                        }
                    }
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = cmd;
        }
    }

    /// Drains all queued downward [`BeanTransportCmd`] items from `controller` into BlueZ.
    pub fn flush_controller_cmds(&mut self, controller: &mut BeanController) {
        while let Some(cmd) = controller.poll_transport_cmd() {
            self.execute_cmd(cmd);
        }
    }

    /// Pumps non-blocking GLib D-Bus and `AcquireNotify` events, feeding discoveries and GATT frames into `controller`.
    pub fn pump(&mut self, controller: &mut BeanController, now: Millis) {
        #[cfg(target_os = "linux")]
        {
            if !self.raw.is_null() {
                unsafe {
                    vf_linux_bluez_bean_pump(self.raw);
                }
                let mut ev = VfLinuxBluezEvent::default();
                for _ in 0..256 {
                    let rc = unsafe { vf_linux_bluez_bean_poll_event(self.raw, &mut ev) };
                    if rc != voxflow_ffi::VF_OK || ev.event_tag == VF_LINUX_BLUEZ_EVENT_NONE {
                        break;
                    }
                    match ev.event_tag {
                        VF_LINUX_BLUEZ_EVENT_DISCOVERED => {
                            let periph = c_buf_to_str(&ev.peripheral_id).unwrap_or("");
                            let name = c_buf_to_str(&ev.local_name);
                            let mfr_len = ev.data_len.min(ev.data.len());
                            controller.on_discovered(
                                periph,
                                name,
                                ev.rssi,
                                ev.service_matched,
                                &ev.data[..mfr_len],
                                now,
                            );
                        }
                        VF_LINUX_BLUEZ_EVENT_CONNECTED => {
                            let periph = c_buf_to_str(&ev.peripheral_id).unwrap_or("");
                            controller.on_connected(periph, ev.max_write_len, now);
                        }
                        VF_LINUX_BLUEZ_EVENT_MTU_UPDATED => {
                            controller.on_mtu_updated(ev.max_write_len, now);
                        }
                        VF_LINUX_BLUEZ_EVENT_DISCONNECTED => {
                            controller.on_disconnected(now);
                        }
                        VF_LINUX_BLUEZ_EVENT_GATT_NOTIFY => {
                            let n = ev.data_len.min(ev.data.len());
                            if n > 0 {
                                controller.on_gatt_notify(&ev.data[..n], now);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = now;
        }
        self.flush_controller_cmds(controller);
    }
}

impl Default for BluezBeanAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BluezBeanAdapter {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        {
            if !self.raw.is_null() {
                unsafe {
                    vf_linux_bluez_bean_destroy(self.raw);
                }
                self.raw = core::ptr::null_mut();
            }
        }
    }
}
