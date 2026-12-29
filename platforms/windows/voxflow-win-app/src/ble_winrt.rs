//! Cross-platform BLE GATT transport contract, deterministic mock adapter, WinRT UUIDv5
//! parameterized interface calculator, and dynamic `combase.dll` WinRT BLE GATT worker.

use std::collections::VecDeque;

use voxflow_bean::BeanTransportCmd;
use voxflow_types::BeanMac;

const WINRT_PINTERFACE_NAMESPACE_BE: [u8; 16] = [
    0x11, 0xf4, 0x7a, 0xd5, 0x7b, 0x73, 0x42, 0xc0, 0xab, 0xae, 0x87, 0x8b, 0x1e, 0x16, 0xad, 0xee,
];

/// Binary-compatible Win32 and WinRT 128-bit `GUID` value.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WinrtGuid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl WinrtGuid {
    /// Creates a [`WinrtGuid`] from its 4 canonical Win32 fields.
    pub const fn from_values(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        Self {
            data1,
            data2,
            data3,
            data4,
        }
    }

    /// Parses a hyphenated 36-character UUID string (`xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`).
    pub fn parse_uuid_str(text: &str) -> Option<Self> {
        let trimmed = text.trim().trim_start_matches('{').trim_end_matches('}');
        let mut parts = trimmed.split('-');
        let p1 = parts.next()?;
        let p2 = parts.next()?;
        let p3 = parts.next()?;
        let p4 = parts.next()?;
        let p5 = parts.next()?;
        if parts.next().is_some()
            || p1.len() != 8
            || p2.len() != 4
            || p3.len() != 4
            || p4.len() != 4
            || p5.len() != 12
        {
            return None;
        }
        let data1 = u32::from_str_radix(p1, 16).ok()?;
        let data2 = u16::from_str_radix(p2, 16).ok()?;
        let data3 = u16::from_str_radix(p3, 16).ok()?;
        let hi = u16::from_str_radix(p4, 16).ok()?.to_be_bytes();
        let lo = u64::from_str_radix(p5, 16).ok()?.to_be_bytes();
        let data4 = [hi[0], hi[1], lo[2], lo[3], lo[4], lo[5], lo[6], lo[7]];
        Some(Self {
            data1,
            data2,
            data3,
            data4,
        })
    }

    /// Formats the GUID as lowercase 36-character hyphenated UUID text.
    pub fn to_hyphenated_lower(self) -> String {
        format!(
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            self.data1,
            self.data2,
            self.data3,
            self.data4[0],
            self.data4[1],
            self.data4[2],
            self.data4[3],
            self.data4[4],
            self.data4[5],
            self.data4[6],
            self.data4[7],
        )
    }

    /// Computes a deterministic WinRT parameterized interface or delegate IID per Microsoft's
    /// RFC 4122 SHA-1 UUIDv5 specification over namespace `11f47ad5-7b73-42c0-abae-878b1e16adee`.
    pub fn compute_winrt_pinterface_iid(signature: &str) -> Self {
        let mut msg = Vec::with_capacity(16 + signature.len());
        msg.extend_from_slice(&WINRT_PINTERFACE_NAMESPACE_BE);
        msg.extend_from_slice(signature.as_bytes());
        let mut digest = sha1_digest(&msg);
        digest[6] = (digest[6] & 0x0F) | 0x50;
        digest[8] = (digest[8] & 0x3F) | 0x80;
        Self {
            data1: u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]),
            data2: u16::from_be_bytes([digest[4], digest[5]]),
            data3: u16::from_be_bytes([digest[6], digest[7]]),
            data4: [
                digest[8], digest[9], digest[10], digest[11], digest[12], digest[13], digest[14],
                digest[15],
            ],
        }
    }
}

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0_u32; 80];
    for chunk in padded.chunks_exact(64) {
        for i in 0..16 {
            let off = i * 4;
            w[i] = u32::from_be_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let mut a = h0;
        let mut b = h1;
        let mut c = h2;
        let mut d = h3;
        let mut e = h4;

        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999_u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1_u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC_u32),
                _ => (b ^ c ^ d, 0xCA62_C1D6_u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0_u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// Converts a 6-byte [`BeanMac`] (`AA:BB:CC:DD:EE:FF`) into WinRT's 48-bit big-endian `UINT64` Bluetooth address.
pub const fn bean_mac_to_bt_address_u64(mac: BeanMac) -> u64 {
    let b = mac.as_bytes();
    ((b[0] as u64) << 40)
        | ((b[1] as u64) << 32)
        | ((b[2] as u64) << 24)
        | ((b[3] as u64) << 16)
        | ((b[4] as u64) << 8)
        | (b[5] as u64)
}

/// Formats a WinRT 48-bit `UINT64` Bluetooth address as canonical uppercase `AA:BB:CC:DD:EE:FF`.
pub fn format_bt_address_u64(bt_addr: u64) -> String {
    let masked = bt_addr & 0x0000_FFFF_FFFF_FFFF;
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        (masked >> 40) & 0xFF,
        (masked >> 32) & 0xFF,
        (masked >> 24) & 0xFF,
        (masked >> 16) & 0xFF,
        (masked >> 8) & 0xFF,
        masked & 0xFF,
    )
}

/// Parses a colon-delimited (`AA:BB:CC:DD:EE:FF`) or raw 12-hex-digit BLE address into a 48-bit `u64`.
pub fn parse_bt_address_u64(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(mac) = BeanMac::parse_colon_hex(trimmed) {
        let addr = bean_mac_to_bt_address_u64(mac);
        return (addr != 0).then_some(addr);
    }
    if trimmed.len() == 12 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        let addr = u64::from_str_radix(trimmed, 16).ok()?;
        return (addr != 0 && addr <= 0x0000_FFFF_FFFF_FFFF).then_some(addr);
    }
    None
}

/// Orders candidate WinRT 64-bit BLE addresses to try for `Connect`, preferring the scanned RPA/address
/// hint from `BluetoothLEAdvertisementReceivedEventArgs` before falling back to the manufacturer [`BeanMac`].
pub fn resolve_connect_addresses_u64(mac: BeanMac, peripheral_hint: Option<&str>) -> Vec<u64> {
    let mut out = Vec::with_capacity(2);
    if let Some(hint_addr) = peripheral_hint.and_then(parse_bt_address_u64) {
        out.push(hint_addr);
    }
    let mac_addr = bean_mac_to_bt_address_u64(mac);
    if mac_addr != 0 && !out.contains(&mac_addr) {
        out.push(mac_addr);
    }
    out
}

/// Inbound BLE scan and GATT notification event delivered by a [`WinBleTransport`] implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WinBleEvent {
    Discovered {
        peripheral_id: String,
        local_name: Option<String>,
        rssi: i16,
        service_matched: bool,
        manufacturer_bytes: Vec<u8>,
    },
    Connected {
        peripheral_id: String,
        max_write_len: usize,
    },
    MtuUpdated {
        max_write_len: usize,
    },
    Disconnected,
    GattNotify {
        data: Vec<u8>,
    },
}

/// Non-blocking platform BLE GATT transport boundary driven by the Windows daemon tick loop.
pub trait WinBleTransport {
    /// Queues a downward [`BeanTransportCmd`] (`StartScan`, `StopScan`, `Connect`, `Disconnect`, `WriteGatt`).
    fn send_cmd(&mut self, cmd: BeanTransportCmd);

    /// Pops the next inbound [`WinBleEvent`] without blocking the Win32 message thread.
    fn poll_event(&mut self) -> Option<WinBleEvent>;
}

/// Deterministic in-memory [`WinBleTransport`] double available on all platforms for unit testing.
#[derive(Debug, Default)]
pub struct MockWinBleTransport {
    sent_cmds: VecDeque<BeanTransportCmd>,
    inbound_events: VecDeque<WinBleEvent>,
}

impl MockWinBleTransport {
    /// Creates an empty [`MockWinBleTransport`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Injects a simulated [`WinBleEvent`] to be observed on the next daemon tick.
    pub fn push_event(&mut self, event: WinBleEvent) {
        self.inbound_events.push_back(event);
    }

    /// Pops the oldest [`BeanTransportCmd`] emitted by [`voxflow_bean::BeanController`].
    pub fn pop_sent_cmd(&mut self) -> Option<BeanTransportCmd> {
        self.sent_cmds.pop_front()
    }

    /// Drains all queued [`BeanTransportCmd`] items in FIFO order.
    pub fn drain_sent_cmds(&mut self) -> Vec<BeanTransportCmd> {
        self.sent_cmds.drain(..).collect()
    }
}

impl WinBleTransport for MockWinBleTransport {
    fn send_cmd(&mut self, cmd: BeanTransportCmd) {
        self.sent_cmds.push_back(cmd);
    }

    fn poll_event(&mut self) -> Option<WinBleEvent> {
        self.inbound_events.pop_front()
    }
}

#[cfg(windows)]
pub use winrt_ble::WinRtBleGattAdapter;

#[cfg(windows)]
mod winrt_ble {
    use super::*;
    use crate::win32_abi::{
        to_wide_nul, FreeLibrary, GetProcAddress, GetTickCount64, LoadLibraryW, Sleep, HMODULE,
        HRESULT,
    };
    use core::ffi::c_void;
    use core::ptr;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread::{self, JoinHandle};
    use voxflow_bean::{
        combine_company_id_and_payload, has_d3200_manufacturer_signature, matches_d3200_service_uuid,
        parse_manufacturer_bytes, D3200_NOTIFY_CHAR_UUID, D3200_SERVICE_UUID,
        D3200_WRITE_CHAR_UUID,
    };

    type HSTRING = *mut c_void;

    const RO_INIT_MULTITHREADED: u32 = 1;
    const RPC_E_CHANGED_MODE: HRESULT = -2_147_417_850;
    const BLE_SCANNING_MODE_ACTIVE: i32 = 1;
    const ASYNC_STATUS_STARTED: i32 = 0;
    const ASYNC_STATUS_COMPLETED: i32 = 1;
    const GATT_COMM_STATUS_SUCCESS: i32 = 0;
    const GATT_CCCD_NOTIFY: i32 = 1;
    const GATT_WRITE_WITHOUT_RESPONSE: i32 = 1;
    const GATT_WRITE_WITH_RESPONSE: i32 = 0;
    const BT_CONNECTION_STATUS_DISCONNECTED: i32 = 0;
    const CONNECT_ASYNC_TIMEOUT_MS: u64 = 9_000;
    const GATT_QUERY_TIMEOUT_MS: u64 = 5_000;
    const GATT_WRITE_TIMEOUT_MS: u64 = 2_500;
    const DEFAULT_BLE_WRITE_LEN: usize = 20;

    const IID_IUNKNOWN: WinrtGuid =
        WinrtGuid::from_values(0x0000_0000, 0x0000, 0x0000, [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);
    const IID_IACTIVATION_FACTORY: WinrtGuid =
        WinrtGuid::from_values(0x0000_0035, 0x0000, 0x0000, [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);
    const IID_IASYNC_INFO: WinrtGuid =
        WinrtGuid::from_values(0x0000_0036, 0x0000, 0x0000, [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);
    const IID_IAGILE_OBJECT: WinrtGuid =
        WinrtGuid::from_values(0x94EA_2B94, 0xE9CC, 0x49E0, [0xC0, 0xFF, 0xEE, 0x64, 0xCA, 0x8F, 0x5B, 0x90]);
    const IID_ICLOSABLE: WinrtGuid =
        WinrtGuid::from_values(0x30D5_A829, 0x7FA4, 0x4026, [0x83, 0xBB, 0xD7, 0x5B, 0xAE, 0x4E, 0xA9, 0x9E]);
    const IID_IBUFFER_FACTORY: WinrtGuid =
        WinrtGuid::from_values(0x71AF_914D, 0xC10F, 0x484B, [0xBC, 0x50, 0x14, 0xBC, 0x62, 0x3B, 0x3A, 0x27]);
    const IID_IBUFFER: WinrtGuid =
        WinrtGuid::from_values(0x905A_0FE0, 0xBC53, 0x11DF, [0x8C, 0x49, 0x00, 0x1E, 0x4F, 0xC6, 0x86, 0xDA]);
    // <robuffer.h> defines IBufferByteAccess as 905a0fef-bc53-11df-8c49-001e4fc686da inheriting IUnknown directly.
    const IID_IBUFFER_BYTE_ACCESS: WinrtGuid =
        WinrtGuid::from_values(0x905A_0FEF, 0xBC53, 0x11DF, [0x8C, 0x49, 0x00, 0x1E, 0x4F, 0xC6, 0x86, 0xDA]);
    const IID_BLE_ADV_WATCHER: WinrtGuid =
        WinrtGuid::from_values(0xA6AC_336F, 0xF3D3, 0x4297, [0x8D, 0x6C, 0xC8, 0x1E, 0xA6, 0x62, 0x3F, 0x40]);
    const IID_BLE_DEVICE_STATICS: WinrtGuid =
        WinrtGuid::from_values(0xC8CF_1A19, 0xF0B6, 0x4BF0, [0x86, 0x89, 0x41, 0x30, 0x3D, 0xE2, 0xD9, 0xF4]);
    const IID_BLE_DEVICE: WinrtGuid =
        WinrtGuid::from_values(0xB5EE_2F7B, 0x4AD8, 0x4642, [0xAC, 0x48, 0x80, 0xA0, 0xB5, 0x00, 0xE8, 0x87]);
    const IID_BLE_DEVICE3: WinrtGuid =
        WinrtGuid::from_values(0xAEE9_E493, 0x44AC, 0x40DC, [0xAF, 0x33, 0xB2, 0xC1, 0x3C, 0x01, 0xCA, 0x46]);
    const IID_GATT_DEVICE_SERVICE3: WinrtGuid =
        WinrtGuid::from_values(0xB293_A950, 0x0C53, 0x437C, [0xA9, 0xB3, 0x5C, 0x32, 0x10, 0xC6, 0xE5, 0x69]);
    const IID_GATT_SESSION: WinrtGuid =
        WinrtGuid::from_values(0x81EB_EDBF, 0x8F94, 0x4917, [0x9B, 0xC6, 0x58, 0xBB, 0x2E, 0xC7, 0x3E, 0xE8]);
    const IID_GATT_CHARACTERISTIC: WinrtGuid =
        WinrtGuid::from_values(0x59CB_50C1, 0x5934, 0x4F68, [0xA1, 0x98, 0xEB, 0x86, 0x4F, 0xA4, 0x4E, 0x6B]);

    const ADV_RECEIVED_SIG: &str = "pinterface({9de1c534-6ae1-11e0-84e1-18a905bcc53f};rc(Windows.Devices.Bluetooth.Advertisement.BluetoothLEAdvertisementWatcher;{a6ac336f-f3d3-4297-8d6c-c81ea6623f40});rc(Windows.Devices.Bluetooth.Advertisement.BluetoothLEAdvertisementReceivedEventArgs;{27987ddf-e596-41be-8d43-9e6731d4a913}))";
    const GATT_VALUE_CHANGED_SIG: &str = "pinterface({9de1c534-6ae1-11e0-84e1-18a905bcc53f};rc(Windows.Devices.Bluetooth.GenericAttributeProfile.GattCharacteristic;{59cb50c1-5934-4f68-a198-eb864fa44e6b});rc(Windows.Devices.Bluetooth.GenericAttributeProfile.GattValueChangedEventArgs;{d21bdb54-06e3-4ed8-a263-acfac8ba7313}))";
    const BLE_CONN_STATUS_SIG: &str = "pinterface({9de1c534-6ae1-11e0-84e1-18a905bcc53f};rc(Windows.Devices.Bluetooth.BluetoothLEDevice;{b5ee2f7b-4ad8-4642-ac48-80a0b500e887});cinterface(IInspectable))";
    const GATT_MAX_PDU_SIG: &str = "pinterface({9de1c534-6ae1-11e0-84e1-18a905bcc53f};rc(Windows.Devices.Bluetooth.GenericAttributeProfile.GattSession;{81ebedbf-8f94-4917-9bc6-58bb2ec73ee8});cinterface(IInspectable))";

    type FnRoInitialize = unsafe extern "system" fn(u32) -> HRESULT;
    type FnRoUninitialize = unsafe extern "system" fn();
    type FnRoGetActivationFactory =
        unsafe extern "system" fn(HSTRING, *const WinrtGuid, *mut *mut c_void) -> HRESULT;
    type FnWindowsCreateString =
        unsafe extern "system" fn(*const u16, u32, *mut HSTRING) -> HRESULT;
    type FnWindowsDeleteString = unsafe extern "system" fn(HSTRING) -> HRESULT;
    type FnWindowsGetStringRawBuffer = unsafe extern "system" fn(HSTRING, *mut u32) -> *const u16;

    struct CombaseApi {
        module: HMODULE,
        ro_initialize: FnRoInitialize,
        ro_uninitialize: Option<FnRoUninitialize>,
        ro_get_activation_factory: FnRoGetActivationFactory,
        windows_create_string: FnWindowsCreateString,
        windows_delete_string: FnWindowsDeleteString,
        windows_get_string_raw_buffer: FnWindowsGetStringRawBuffer,
    }

    impl CombaseApi {
        unsafe fn load() -> Option<Self> {
            let wide = to_wide_nul("combase.dll");
            let module = LoadLibraryW(wide.as_ptr());
            if module.is_null() {
                return None;
            }

            let Some(ro_init) = GetProcAddress(module, b"RoInitialize\0".as_ptr()) else {
                let _ = FreeLibrary(module);
                return None;
            };
            let ro_uninit = GetProcAddress(module, b"RoUninitialize\0".as_ptr())
                .map(|f| core::mem::transmute::<_, FnRoUninitialize>(f));
            let Some(ro_factory) = GetProcAddress(module, b"RoGetActivationFactory\0".as_ptr())
            else {
                let _ = FreeLibrary(module);
                return None;
            };
            let Some(win_create) = GetProcAddress(module, b"WindowsCreateString\0".as_ptr()) else {
                let _ = FreeLibrary(module);
                return None;
            };
            let Some(win_delete) = GetProcAddress(module, b"WindowsDeleteString\0".as_ptr()) else {
                let _ = FreeLibrary(module);
                return None;
            };
            let Some(win_raw_buf) = GetProcAddress(module, b"WindowsGetStringRawBuffer\0".as_ptr())
            else {
                let _ = FreeLibrary(module);
                return None;
            };

            Some(Self {
                module,
                ro_initialize: core::mem::transmute(ro_init),
                ro_uninitialize: ro_uninit,
                ro_get_activation_factory: core::mem::transmute(ro_factory),
                windows_create_string: core::mem::transmute(win_create),
                windows_delete_string: core::mem::transmute(win_delete),
                windows_get_string_raw_buffer: core::mem::transmute(win_raw_buf),
            })
        }

        unsafe fn create_hstring(&self, text: &str) -> Option<ScopedHString> {
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let mut raw: HSTRING = ptr::null_mut();
            let hr = (self.windows_create_string)(utf16.as_ptr(), utf16.len() as u32, &mut raw);
            if hr < 0 {
                return None;
            }
            Some(ScopedHString {
                raw,
                delete_fn: self.windows_delete_string,
            })
        }

        unsafe fn get_activation_factory(&self, class_name: &str, iid: &WinrtGuid) -> Option<ComPtr> {
            let hclass = self.create_hstring(class_name)?;
            let mut out: *mut c_void = ptr::null_mut();
            let hr = (self.ro_get_activation_factory)(hclass.raw, iid, &mut out);
            if hr < 0 || out.is_null() {
                None
            } else {
                Some(ComPtr(out))
            }
        }

        unsafe fn activate_instance(&self, class_name: &str, target_iid: &WinrtGuid) -> Option<ComPtr> {
            let factory = self.get_activation_factory(class_name, &IID_IACTIVATION_FACTORY)?;
            let vtbl = &*(*(factory.0 as *const *const IActivationFactoryVtbl));
            let mut inspectable: *mut c_void = ptr::null_mut();
            let hr = (vtbl.activate_instance)(factory.0, &mut inspectable);
            if hr < 0 || inspectable.is_null() {
                return None;
            }
            let base_obj = ComPtr(inspectable);
            base_obj.query_interface(target_iid)
        }
    }

    struct ScopedHString {
        raw: HSTRING,
        delete_fn: FnWindowsDeleteString,
    }

    impl Drop for ScopedHString {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe {
                    let _ = (self.delete_fn)(self.raw);
                }
            }
        }
    }

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const WinrtGuid, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IInspectableVtbl {
        base: IUnknownVtbl,
        _get_iids: usize,
        _get_runtime_class_name: usize,
        _get_trust_level: usize,
    }

    #[repr(C)]
    struct IActivationFactoryVtbl {
        base: IInspectableVtbl,
        activate_instance: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct IClosableVtbl {
        base: IInspectableVtbl,
        close: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct IAsyncInfoVtbl {
        base: IInspectableVtbl,
        _get_id: usize,
        get_status: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
        _get_error_code: usize,
        cancel: unsafe extern "system" fn(*mut c_void) -> HRESULT,
        close: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct IAsyncOperationPtrVtbl {
        base: IInspectableVtbl,
        _put_completed: usize,
        _get_completed: usize,
        get_results: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct IAsyncOperationI32Vtbl {
        base: IInspectableVtbl,
        _put_completed: usize,
        _get_completed: usize,
        get_results: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    }

    #[repr(C)]
    struct IBufferFactoryVtbl {
        base: IInspectableVtbl,
        create: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct IBufferVtbl {
        base: IInspectableVtbl,
        _get_capacity: usize,
        get_length: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
        put_length: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    }

    #[repr(C)]
    struct IBufferByteAccessVtbl {
        base: IUnknownVtbl,
        buffer: unsafe extern "system" fn(*mut c_void, *mut *mut u8) -> HRESULT,
    }

    #[repr(C)]
    struct IVectorGuidVtbl {
        base: IInspectableVtbl,
        get_at: unsafe extern "system" fn(*mut c_void, u32, *mut WinrtGuid) -> HRESULT,
        get_size: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    }

    #[repr(C)]
    struct IVectorPtrVtbl {
        base: IInspectableVtbl,
        get_at: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
        get_size: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    }

    #[repr(C)]
    struct IBluetoothLEAdvertisementWatcherVtbl {
        base: IInspectableVtbl,
        _get_min_sampling_interval: usize,
        _get_max_sampling_interval: usize,
        _get_min_out_of_range_timeout: usize,
        _get_max_out_of_range_timeout: usize,
        _get_status: usize,
        _get_scanning_mode: usize,
        put_scanning_mode: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
        _get_signal_strength_filter: usize,
        _put_signal_strength_filter: usize,
        _get_advertisement_filter: usize,
        _put_advertisement_filter: usize,
        start: unsafe extern "system" fn(*mut c_void) -> HRESULT,
        stop: unsafe extern "system" fn(*mut c_void) -> HRESULT,
        add_received:
            unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT,
        remove_received: unsafe extern "system" fn(*mut c_void, i64) -> HRESULT,
        _add_stopped: usize,
        _remove_stopped: usize,
    }

    #[repr(C)]
    struct IBluetoothLEAdvertisementReceivedEventArgsVtbl {
        base: IInspectableVtbl,
        get_raw_signal_strength_in_dbm:
            unsafe extern "system" fn(*mut c_void, *mut i16) -> HRESULT,
        get_bluetooth_address: unsafe extern "system" fn(*mut c_void, *mut u64) -> HRESULT,
        _get_advertisement_type: usize,
        _get_timestamp: usize,
        get_advertisement: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct IBluetoothLEAdvertisementVtbl {
        base: IInspectableVtbl,
        _get_flags: usize,
        _put_flags: usize,
        get_local_name: unsafe extern "system" fn(*mut c_void, *mut HSTRING) -> HRESULT,
        _put_local_name: usize,
        get_service_uuids: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
        get_manufacturer_data: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
        _get_data_sections: usize,
        _get_manufacturer_data_by_type: usize,
        _get_data_sections_by_type: usize,
    }

    #[repr(C)]
    struct IBluetoothLEManufacturerDataVtbl {
        base: IInspectableVtbl,
        get_company_id: unsafe extern "system" fn(*mut c_void, *mut u16) -> HRESULT,
        _put_company_id: usize,
        get_data: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
        _put_data: usize,
    }

    #[repr(C)]
    struct IBluetoothLEDeviceStaticsVtbl {
        base: IInspectableVtbl,
        _from_id_async: usize,
        from_bluetooth_address_async:
            unsafe extern "system" fn(*mut c_void, u64, *mut *mut c_void) -> HRESULT,
        _get_device_selector: usize,
    }

    #[repr(C)]
    struct IBluetoothLEDeviceVtbl {
        base: IInspectableVtbl,
        _get_device_id: usize,
        _get_name: usize,
        _get_gatt_services: usize,
        get_connection_status: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
        _get_bluetooth_address: usize,
        _get_gatt_service: usize,
        _add_name_changed: usize,
        _remove_name_changed: usize,
        _add_gatt_services_changed: usize,
        _remove_gatt_services_changed: usize,
        add_connection_status_changed:
            unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT,
        remove_connection_status_changed: unsafe extern "system" fn(*mut c_void, i64) -> HRESULT,
    }

    #[repr(C)]
    struct IBluetoothLEDevice3Vtbl {
        base: IInspectableVtbl,
        _get_device_access_information: usize,
        _get_gatt_services_async: usize,
        _get_gatt_services_with_cache_mode_async: usize,
        get_gatt_services_for_uuid_async:
            unsafe extern "system" fn(*mut c_void, WinrtGuid, *mut *mut c_void) -> HRESULT,
        _get_gatt_services_for_uuid_with_cache_mode_async: usize,
        _request_access_async: usize,
    }

    #[repr(C)]
    struct IGattResultCollectionVtbl {
        base: IInspectableVtbl,
        get_status: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
        _get_protocol_error: usize,
        get_items: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct IGattDeviceService3Vtbl {
        base: IInspectableVtbl,
        _get_device_access_information: usize,
        get_session: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
        _get_sharing_mode: usize,
        _request_access_async: usize,
        _open_async: usize,
        _get_characteristics_async: usize,
        _get_characteristics_with_cache_mode_async: usize,
        get_characteristics_for_uuid_async:
            unsafe extern "system" fn(*mut c_void, WinrtGuid, *mut *mut c_void) -> HRESULT,
        _get_characteristics_for_uuid_with_cache_mode_async: usize,
        _get_included_services_async: usize,
        _get_included_services_with_cache_mode_async: usize,
        _get_included_services_for_uuid_async: usize,
        _get_included_services_for_uuid_with_cache_mode_async: usize,
    }

    #[repr(C)]
    struct IGattSessionVtbl {
        base: IInspectableVtbl,
        _get_device_id: usize,
        _get_can_maintain_connection: usize,
        put_maintain_connection: unsafe extern "system" fn(*mut c_void, u8) -> HRESULT,
        _get_maintain_connection: usize,
        get_max_pdu_size: unsafe extern "system" fn(*mut c_void, *mut u16) -> HRESULT,
        _get_session_status: usize,
        add_max_pdu_size_changed:
            unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT,
        remove_max_pdu_size_changed: unsafe extern "system" fn(*mut c_void, i64) -> HRESULT,
        _add_session_status_changed: usize,
        _remove_session_status_changed: usize,
    }

    #[repr(C)]
    struct IGattCharacteristicVtbl {
        base: IInspectableVtbl,
        _get_descriptors: usize,
        _get_characteristic_properties: usize,
        _get_protection_level: usize,
        _put_protection_level: usize,
        _get_user_description: usize,
        _get_uuid: usize,
        _get_attribute_handle: usize,
        _get_presentation_formats: usize,
        _read_value_async: usize,
        _read_value_with_cache_mode_async: usize,
        _write_value_async: usize,
        write_value_with_option_async:
            unsafe extern "system" fn(*mut c_void, *mut c_void, i32, *mut *mut c_void) -> HRESULT,
        _read_cccd_async: usize,
        write_cccd_async:
            unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> HRESULT,
        add_value_changed:
            unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT,
        remove_value_changed: unsafe extern "system" fn(*mut c_void, i64) -> HRESULT,
    }

    #[repr(C)]
    struct IGattValueChangedEventArgsVtbl {
        base: IInspectableVtbl,
        get_characteristic_value:
            unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
        _get_timestamp: usize,
    }

    #[repr(C)]
    struct TypedEventHandlerVtbl {
        base: IUnknownVtbl,
        invoke: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT,
    }

    struct ComPtr(*mut c_void);

    impl ComPtr {
        unsafe fn query_interface(&self, iid: &WinrtGuid) -> Option<Self> {
            if self.0.is_null() {
                return None;
            }
            let vtbl = &*(*(self.0 as *const *const IUnknownVtbl));
            let mut out: *mut c_void = ptr::null_mut();
            let hr = (vtbl.query_interface)(self.0, iid, &mut out);
            if hr < 0 || out.is_null() {
                None
            } else {
                Some(Self(out))
            }
        }

        unsafe fn close_if_closable(&self) {
            if let Some(closable) = self.query_interface(&IID_ICLOSABLE) {
                let vtbl = &*(*(closable.0 as *const *const IClosableVtbl));
                let _ = (vtbl.close)(closable.0);
            }
        }
    }

    impl Drop for ComPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let vtbl = &*(*(self.0 as *const *const IUnknownVtbl));
                    let _ = (vtbl.release)(self.0);
                }
            }
        }
    }

    unsafe fn read_ibuffer_bytes(ibuf: *mut c_void) -> Option<Vec<u8>> {
        if ibuf.is_null() {
            return None;
        }
        let unk_vtbl = &*(*(ibuf as *const *const IUnknownVtbl));
        let mut typed_raw: *mut c_void = ptr::null_mut();
        if (unk_vtbl.query_interface)(ibuf, &IID_IBUFFER, &mut typed_raw) < 0
            || typed_raw.is_null()
        {
            return None;
        }
        let typed_buf = ComPtr(typed_raw);
        let buf_vtbl = &*(*(typed_buf.0 as *const *const IBufferVtbl));
        let mut len: u32 = 0;
        if (buf_vtbl.get_length)(typed_buf.0, &mut len) < 0 {
            return None;
        }
        if len == 0 {
            return Some(Vec::new());
        }

        let mut access_raw: *mut c_void = ptr::null_mut();
        let hr = (unk_vtbl.query_interface)(ibuf, &IID_IBUFFER_BYTE_ACCESS, &mut access_raw);
        if hr < 0 || access_raw.is_null() {
            return None;
        }
        let access = ComPtr(access_raw);
        let access_vtbl = &*(*(access.0 as *const *const IBufferByteAccessVtbl));
        let mut data_ptr: *mut u8 = ptr::null_mut();
        if (access_vtbl.buffer)(access.0, &mut data_ptr) < 0 || data_ptr.is_null() {
            return None;
        }
        Some(core::slice::from_raw_parts(data_ptr, len as usize).to_vec())
    }

    unsafe fn create_ibuffer_from_slice(factory: &ComPtr, payload: &[u8]) -> Option<ComPtr> {
        let f_vtbl = &*(*(factory.0 as *const *const IBufferFactoryVtbl));
        let mut raw_buf: *mut c_void = ptr::null_mut();
        if (f_vtbl.create)(factory.0, payload.len() as u32, &mut raw_buf) < 0 || raw_buf.is_null()
        {
            return None;
        }
        let ibuf = ComPtr(raw_buf);
        if !payload.is_empty() {
            let access = ibuf.query_interface(&IID_IBUFFER_BYTE_ACCESS)?;
            let a_vtbl = &*(*(access.0 as *const *const IBufferByteAccessVtbl));
            let mut dst: *mut u8 = ptr::null_mut();
            if (a_vtbl.buffer)(access.0, &mut dst) < 0 || dst.is_null() {
                return None;
            }
            ptr::copy_nonoverlapping(payload.as_ptr(), dst, payload.len());
        }
        let b_vtbl = &*(*(ibuf.0 as *const *const IBufferVtbl));
        if (b_vtbl.put_length)(ibuf.0, payload.len() as u32) < 0 {
            return None;
        }
        Some(ibuf)
    }

    unsafe fn wait_async_completed(async_op: &ComPtr, timeout_ms: u64) -> bool {
        let Some(info) = async_op.query_interface(&IID_IASYNC_INFO) else {
            return false;
        };
        let info_vtbl = &*(*(info.0 as *const *const IAsyncInfoVtbl));
        let start_ms = GetTickCount64();
        loop {
            let mut status: i32 = ASYNC_STATUS_STARTED;
            if (info_vtbl.get_status)(info.0, &mut status) < 0 {
                let _ = (info_vtbl.close)(info.0);
                return false;
            }
            if status == ASYNC_STATUS_COMPLETED {
                return true;
            }
            if status != ASYNC_STATUS_STARTED {
                let _ = (info_vtbl.close)(info.0);
                return false;
            }
            if GetTickCount64().saturating_sub(start_ms) >= timeout_ms {
                let _ = (info_vtbl.cancel)(info.0);
                let _ = (info_vtbl.close)(info.0);
                return false;
            }
            Sleep(4);
        }
    }

    unsafe fn close_async_info(async_op: &ComPtr) {
        if let Some(info) = async_op.query_interface(&IID_IASYNC_INFO) {
            let info_vtbl = &*(*(info.0 as *const *const IAsyncInfoVtbl));
            let _ = (info_vtbl.close)(info.0);
        }
    }

    unsafe fn await_async_ptr(async_op: ComPtr, timeout_ms: u64) -> Option<ComPtr> {
        if !wait_async_completed(&async_op, timeout_ms) {
            return None;
        }
        let op_vtbl = &*(*(async_op.0 as *const *const IAsyncOperationPtrVtbl));
        let mut out: *mut c_void = ptr::null_mut();
        let hr = (op_vtbl.get_results)(async_op.0, &mut out);
        close_async_info(&async_op);
        if hr < 0 || out.is_null() {
            None
        } else {
            Some(ComPtr(out))
        }
    }

    unsafe fn await_async_i32(async_op: ComPtr, timeout_ms: u64) -> Option<i32> {
        if !wait_async_completed(&async_op, timeout_ms) {
            return None;
        }
        let op_vtbl = &*(*(async_op.0 as *const *const IAsyncOperationI32Vtbl));
        let mut val: i32 = -1;
        let hr = (op_vtbl.get_results)(async_op.0, &mut val);
        close_async_info(&async_op);
        if hr < 0 {
            None
        } else {
            Some(val)
        }
    }

    enum HandlerKind {
        AdvReceived {
            get_raw_buf: FnWindowsGetStringRawBuffer,
            del_str: FnWindowsDeleteString,
        },
        GattValueChanged,
        ConnectionStatusChanged,
        MaxPduSizeChanged,
    }

    #[repr(C)]
    struct ComDelegateHandler {
        vtbl: *const TypedEventHandlerVtbl,
        ref_count: AtomicU32,
        handler_iid: WinrtGuid,
        event_tx: Sender<WinBleEvent>,
        kind: HandlerKind,
    }

    static DELEGATE_VTBL: TypedEventHandlerVtbl = TypedEventHandlerVtbl {
        base: IUnknownVtbl {
            query_interface: delegate_query_interface,
            add_ref: delegate_add_ref,
            release: delegate_release,
        },
        invoke: delegate_invoke,
    };

    impl ComDelegateHandler {
        fn into_com_ptr(
            handler_iid: WinrtGuid,
            event_tx: Sender<WinBleEvent>,
            kind: HandlerKind,
        ) -> ComPtr {
            let boxed = Box::new(Self {
                vtbl: &DELEGATE_VTBL,
                ref_count: AtomicU32::new(1),
                handler_iid,
                event_tx,
                kind,
            });
            ComPtr(Box::into_raw(boxed).cast::<c_void>())
        }
    }

    unsafe extern "system" fn delegate_query_interface(
        this: *mut c_void,
        riid: *const WinrtGuid,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() {
            return -2_147_467_261;
        }
        *ppv = ptr::null_mut();
        if this.is_null() || riid.is_null() {
            return -2_147_467_261;
        }
        let me = &*(this as *const ComDelegateHandler);
        let target = *riid;
        if target == IID_IUNKNOWN || target == IID_IAGILE_OBJECT || target == me.handler_iid {
            me.ref_count.fetch_add(1, Ordering::Relaxed);
            *ppv = this;
            0
        } else {
            -2_147_467_262
        }
    }

    unsafe extern "system" fn delegate_add_ref(this: *mut c_void) -> u32 {
        let me = &*(this as *const ComDelegateHandler);
        me.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn delegate_release(this: *mut c_void) -> u32 {
        let me = &*(this as *const ComDelegateHandler);
        let prev = me.ref_count.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            drop(Box::from_raw(this as *mut ComDelegateHandler));
            0
        } else {
            prev - 1
        }
    }

    unsafe extern "system" fn delegate_invoke(
        this: *mut c_void,
        sender: *mut c_void,
        args: *mut c_void,
    ) -> HRESULT {
        if this.is_null() {
            return 0;
        }
        let me = &*(this as *const ComDelegateHandler);
        match me.kind {
            HandlerKind::AdvReceived {
                get_raw_buf,
                del_str,
            } => {
                if let Some(ev) = extract_adv_received_event(args, get_raw_buf, del_str) {
                    let _ = me.event_tx.send(ev);
                }
            }
            HandlerKind::GattValueChanged => {
                if !args.is_null() {
                    let vtbl = &*(*(args as *const *const IGattValueChangedEventArgsVtbl));
                    let mut buf_raw: *mut c_void = ptr::null_mut();
                    if (vtbl.get_characteristic_value)(args, &mut buf_raw) >= 0
                        && !buf_raw.is_null()
                    {
                        let buf = ComPtr(buf_raw);
                        if let Some(bytes) = read_ibuffer_bytes(buf.0) {
                            if !bytes.is_empty() {
                                let _ = me.event_tx.send(WinBleEvent::GattNotify { data: bytes });
                            }
                        }
                    }
                }
            }
            HandlerKind::ConnectionStatusChanged => {
                if !sender.is_null() {
                    let vtbl = &*(*(sender as *const *const IBluetoothLEDeviceVtbl));
                    let mut st: i32 = 1;
                    if (vtbl.get_connection_status)(sender, &mut st) >= 0
                        && st == BT_CONNECTION_STATUS_DISCONNECTED
                    {
                        let _ = me.event_tx.send(WinBleEvent::Disconnected);
                    }
                }
            }
            HandlerKind::MaxPduSizeChanged => {
                if !sender.is_null() {
                    let vtbl = &*(*(sender as *const *const IGattSessionVtbl));
                    let mut pdu: u16 = 0;
                    if (vtbl.get_max_pdu_size)(sender, &mut pdu) >= 0 && pdu >= 23 {
                        let _ = me.event_tx.send(WinBleEvent::MtuUpdated {
                            max_write_len: usize::from(pdu - 3),
                        });
                    }
                }
            }
        }
        0
    }

    unsafe fn extract_adv_received_event(
        args: *mut c_void,
        get_raw_buf: FnWindowsGetStringRawBuffer,
        del_str: FnWindowsDeleteString,
    ) -> Option<WinBleEvent> {
        if args.is_null() {
            return None;
        }
        let args_vtbl = &*(*(args as *const *const IBluetoothLEAdvertisementReceivedEventArgsVtbl));
        let mut rssi: i16 = -99;
        let _ = (args_vtbl.get_raw_signal_strength_in_dbm)(args, &mut rssi);

        let mut bt_addr: u64 = 0;
        if (args_vtbl.get_bluetooth_address)(args, &mut bt_addr) < 0 || bt_addr == 0 {
            return None;
        }

        let mut adv_raw: *mut c_void = ptr::null_mut();
        if (args_vtbl.get_advertisement)(args, &mut adv_raw) < 0 || adv_raw.is_null() {
            return None;
        }
        let adv = ComPtr(adv_raw);
        let adv_vtbl = &*(*(adv.0 as *const *const IBluetoothLEAdvertisementVtbl));

        let mut local_name: Option<String> = None;
        let mut hname: HSTRING = ptr::null_mut();
        if (adv_vtbl.get_local_name)(adv.0, &mut hname) >= 0 && !hname.is_null() {
            let scoped = ScopedHString {
                raw: hname,
                delete_fn: del_str,
            };
            let mut slen: u32 = 0;
            let raw_ptr = get_raw_buf(scoped.raw, &mut slen);
            if !raw_ptr.is_null() && slen > 0 {
                let text = String::from_utf16_lossy(core::slice::from_raw_parts(
                    raw_ptr,
                    slen as usize,
                ));
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    local_name = Some(trimmed.to_owned());
                }
            }
        }

        let mut service_matched = false;
        let mut uuids_raw: *mut c_void = ptr::null_mut();
        if (adv_vtbl.get_service_uuids)(adv.0, &mut uuids_raw) >= 0 && !uuids_raw.is_null() {
            let uuids_vec = ComPtr(uuids_raw);
            let vec_vtbl = &*(*(uuids_vec.0 as *const *const IVectorGuidVtbl));
            let mut count: u32 = 0;
            if (vec_vtbl.get_size)(uuids_vec.0, &mut count) >= 0 {
                for idx in 0..count.min(32) {
                    let mut guid = WinrtGuid::default();
                    if (vec_vtbl.get_at)(uuids_vec.0, idx, &mut guid) >= 0
                        && matches_d3200_service_uuid(&guid.to_hyphenated_lower())
                    {
                        service_matched = true;
                        break;
                    }
                }
            }
        }

        let mut manufacturer_bytes = Vec::new();
        let mut mfr_vec_raw: *mut c_void = ptr::null_mut();
        if (adv_vtbl.get_manufacturer_data)(adv.0, &mut mfr_vec_raw) >= 0 && !mfr_vec_raw.is_null()
        {
            let mfr_vec = ComPtr(mfr_vec_raw);
            let vec_vtbl = &*(*(mfr_vec.0 as *const *const IVectorPtrVtbl));
            let mut count: u32 = 0;
            if (vec_vtbl.get_size)(mfr_vec.0, &mut count) >= 0 {
                for idx in 0..count.min(16) {
                    let mut item_raw: *mut c_void = ptr::null_mut();
                    if (vec_vtbl.get_at)(mfr_vec.0, idx, &mut item_raw) < 0 || item_raw.is_null() {
                        continue;
                    }
                    let item = ComPtr(item_raw);
                    let m_vtbl = &*(*(item.0 as *const *const IBluetoothLEManufacturerDataVtbl));
                    let mut company_id: u16 = 0;
                    if (m_vtbl.get_company_id)(item.0, &mut company_id) < 0 {
                        continue;
                    }
                    let mut buf_raw: *mut c_void = ptr::null_mut();
                    if (m_vtbl.get_data)(item.0, &mut buf_raw) < 0 || buf_raw.is_null() {
                        continue;
                    }
                    let buf = ComPtr(buf_raw);
                    if let Some(payload) = read_ibuffer_bytes(buf.0) {
                        let combined = combine_company_id_and_payload(company_id, &payload);
                        let is_sig = parse_manufacturer_bytes(&combined)
                            .is_some_and(|parsed| has_d3200_manufacturer_signature(&parsed));
                        if manufacturer_bytes.is_empty() || is_sig {
                            manufacturer_bytes = combined;
                            if is_sig {
                                break;
                            }
                        }
                    }
                }
            }
        }

        Some(WinBleEvent::Discovered {
            peripheral_id: format_bt_address_u64(bt_addr),
            local_name,
            rssi,
            service_matched,
            manufacturer_bytes,
        })
    }

    struct ActiveWatcher {
        watcher: ComPtr,
        _handler: ComPtr,
        received_token: i64,
        running: bool,
    }

    impl ActiveWatcher {
        unsafe fn new(api: &CombaseApi, event_tx: Sender<WinBleEvent>) -> Option<Self> {
            let watcher = api.activate_instance(
                "Windows.Devices.Bluetooth.Advertisement.BluetoothLEAdvertisementWatcher",
                &IID_BLE_ADV_WATCHER,
            )?;
            let vtbl = &*(*(watcher.0 as *const *const IBluetoothLEAdvertisementWatcherVtbl));
            let _ = (vtbl.put_scanning_mode)(watcher.0, BLE_SCANNING_MODE_ACTIVE);

            let handler_iid = WinrtGuid::compute_winrt_pinterface_iid(ADV_RECEIVED_SIG);
            let handler = ComDelegateHandler::into_com_ptr(
                handler_iid,
                event_tx,
                HandlerKind::AdvReceived {
                    get_raw_buf: api.windows_get_string_raw_buffer,
                    del_str: api.windows_delete_string,
                },
            );
            let mut token: i64 = 0;
            if (vtbl.add_received)(watcher.0, handler.0, &mut token) < 0 {
                return None;
            }
            Some(Self {
                watcher,
                _handler: handler,
                received_token: token,
                running: false,
            })
        }

        unsafe fn start(&mut self) {
            if self.running {
                return;
            }
            let vtbl = &*(*(self.watcher.0 as *const *const IBluetoothLEAdvertisementWatcherVtbl));
            if (vtbl.start)(self.watcher.0) >= 0 {
                self.running = true;
            }
        }

        unsafe fn stop(&mut self) {
            if !self.running {
                return;
            }
            let vtbl = &*(*(self.watcher.0 as *const *const IBluetoothLEAdvertisementWatcherVtbl));
            let _ = (vtbl.stop)(self.watcher.0);
            self.running = false;
        }
    }

    impl Drop for ActiveWatcher {
        fn drop(&mut self) {
            unsafe {
                self.stop();
                let vtbl =
                    &*(*(self.watcher.0 as *const *const IBluetoothLEAdvertisementWatcherVtbl));
                let _ = (vtbl.remove_received)(self.watcher.0, self.received_token);
            }
        }
    }

    struct ActiveGattLink {
        device: ComPtr,
        service: ComPtr,
        session: Option<ComPtr>,
        write_char: ComPtr,
        notify_char: ComPtr,
        _notify_handler: ComPtr,
        notify_token: i64,
        _conn_handler: Option<ComPtr>,
        conn_token: Option<i64>,
        _pdu_handler: Option<ComPtr>,
        pdu_token: Option<i64>,
    }

    impl Drop for ActiveGattLink {
        fn drop(&mut self) {
            unsafe {
                let c_vtbl = &*(*(self.notify_char.0 as *const *const IGattCharacteristicVtbl));
                let _ = (c_vtbl.remove_value_changed)(self.notify_char.0, self.notify_token);

                if let (Some(ref sess), Some(tok)) = (&self.session, self.pdu_token) {
                    let s_vtbl = &*(*(sess.0 as *const *const IGattSessionVtbl));
                    let _ = (s_vtbl.remove_max_pdu_size_changed)(sess.0, tok);
                }
                if let Some(tok) = self.conn_token {
                    let d_vtbl = &*(*(self.device.0 as *const *const IBluetoothLEDeviceVtbl));
                    let _ = (d_vtbl.remove_connection_status_changed)(self.device.0, tok);
                }

                if let Some(ref sess) = self.session {
                    sess.close_if_closable();
                }
                self.service.close_if_closable();
                self.device.close_if_closable();
            }
        }
    }

    unsafe fn connect_gatt_link(
        api: &CombaseApi,
        mac: BeanMac,
        peripheral_hint: Option<&str>,
        event_tx: &Sender<WinBleEvent>,
    ) -> Option<(ActiveGattLink, String, usize)> {
        let candidates = resolve_connect_addresses_u64(mac, peripheral_hint);
        if candidates.is_empty() {
            return None;
        }

        let statics = api.get_activation_factory(
            "Windows.Devices.Bluetooth.BluetoothLEDevice",
            &IID_BLE_DEVICE_STATICS,
        )?;
        let st_vtbl = &*(*(statics.0 as *const *const IBluetoothLEDeviceStaticsVtbl));

        let mut connected_device: Option<(ComPtr, u64)> = None;
        for addr in candidates {
            let mut op_raw: *mut c_void = ptr::null_mut();
            if (st_vtbl.from_bluetooth_address_async)(statics.0, addr, &mut op_raw) < 0
                || op_raw.is_null()
            {
                continue;
            }
            if let Some(dev_base) = await_async_ptr(ComPtr(op_raw), CONNECT_ASYNC_TIMEOUT_MS) {
                let dev = dev_base
                    .query_interface(&IID_BLE_DEVICE)
                    .unwrap_or(dev_base);
                connected_device = Some((dev, addr));
                break;
            }
        }
        let (device, connected_addr) = connected_device?;
        let dev3 = device.query_interface(&IID_BLE_DEVICE3)?;

        let service_guid = WinrtGuid::parse_uuid_str(D3200_SERVICE_UUID)?;
        let write_guid = WinrtGuid::parse_uuid_str(D3200_WRITE_CHAR_UUID)?;
        let notify_guid = WinrtGuid::parse_uuid_str(D3200_NOTIFY_CHAR_UUID)?;

        let d3_vtbl = &*(*(dev3.0 as *const *const IBluetoothLEDevice3Vtbl));
        let mut svcs_op_raw: *mut c_void = ptr::null_mut();
        if (d3_vtbl.get_gatt_services_for_uuid_async)(dev3.0, service_guid, &mut svcs_op_raw) < 0
            || svcs_op_raw.is_null()
        {
            device.close_if_closable();
            return None;
        }
        let Some(svcs_res) = await_async_ptr(ComPtr(svcs_op_raw), GATT_QUERY_TIMEOUT_MS) else {
            device.close_if_closable();
            return None;
        };
        let Some(service) = first_item_from_gatt_result(&svcs_res) else {
            device.close_if_closable();
            return None;
        };

        let Some(svc3) = service.query_interface(&IID_GATT_DEVICE_SERVICE3) else {
            service.close_if_closable();
            device.close_if_closable();
            return None;
        };
        let s3_vtbl = &*(*(svc3.0 as *const *const IGattDeviceService3Vtbl));

        let mut max_write_len = DEFAULT_BLE_WRITE_LEN;
        let mut session_opt: Option<ComPtr> = None;
        let mut pdu_handler_opt: Option<ComPtr> = None;
        let mut pdu_token_opt: Option<i64> = None;
        let mut sess_raw: *mut c_void = ptr::null_mut();
        if (s3_vtbl.get_session)(svc3.0, &mut sess_raw) >= 0 && !sess_raw.is_null() {
            let sess_base = ComPtr(sess_raw);
            let sess = sess_base
                .query_interface(&IID_GATT_SESSION)
                .unwrap_or(sess_base);
            let sess_vtbl = &*(*(sess.0 as *const *const IGattSessionVtbl));
            let _ = (sess_vtbl.put_maintain_connection)(sess.0, 1);
            let mut pdu: u16 = 0;
            if (sess_vtbl.get_max_pdu_size)(sess.0, &mut pdu) >= 0 && pdu >= 23 {
                max_write_len = usize::from(pdu - 3);
            }
            let pdu_iid = WinrtGuid::compute_winrt_pinterface_iid(GATT_MAX_PDU_SIG);
            let pdu_handler = ComDelegateHandler::into_com_ptr(
                pdu_iid,
                event_tx.clone(),
                HandlerKind::MaxPduSizeChanged,
            );
            let mut pdu_tok: i64 = 0;
            if (sess_vtbl.add_max_pdu_size_changed)(sess.0, pdu_handler.0, &mut pdu_tok) >= 0 {
                pdu_handler_opt = Some(pdu_handler);
                pdu_token_opt = Some(pdu_tok);
            }
            session_opt = Some(sess);
        }

        let Some(write_char) = query_first_characteristic(&svc3, write_guid) else {
            if let Some(ref s) = session_opt {
                s.close_if_closable();
            }
            service.close_if_closable();
            device.close_if_closable();
            return None;
        };
        let Some(notify_char) = query_first_characteristic(&svc3, notify_guid) else {
            if let Some(ref s) = session_opt {
                s.close_if_closable();
            }
            service.close_if_closable();
            device.close_if_closable();
            return None;
        };

        let notify_vtbl = &*(*(notify_char.0 as *const *const IGattCharacteristicVtbl));
        let notify_iid = WinrtGuid::compute_winrt_pinterface_iid(GATT_VALUE_CHANGED_SIG);
        let notify_handler = ComDelegateHandler::into_com_ptr(
            notify_iid,
            event_tx.clone(),
            HandlerKind::GattValueChanged,
        );
        let mut notify_token: i64 = 0;
        if (notify_vtbl.add_value_changed)(notify_char.0, notify_handler.0, &mut notify_token) < 0 {
            if let Some(ref s) = session_opt {
                s.close_if_closable();
            }
            service.close_if_closable();
            device.close_if_closable();
            return None;
        }

        let mut cccd_op_raw: *mut c_void = ptr::null_mut();
        let cccd_ok = if (notify_vtbl.write_cccd_async)(
            notify_char.0,
            GATT_CCCD_NOTIFY,
            &mut cccd_op_raw,
        ) >= 0
            && !cccd_op_raw.is_null()
        {
            await_async_i32(ComPtr(cccd_op_raw), GATT_QUERY_TIMEOUT_MS)
                == Some(GATT_COMM_STATUS_SUCCESS)
        } else {
            false
        };
        if !cccd_ok {
            let _ = (notify_vtbl.remove_value_changed)(notify_char.0, notify_token);
            if let Some(ref s) = session_opt {
                s.close_if_closable();
            }
            service.close_if_closable();
            device.close_if_closable();
            return None;
        }

        let mut conn_handler_opt: Option<ComPtr> = None;
        let mut conn_token_opt: Option<i64> = None;
        let dev_vtbl = &*(*(device.0 as *const *const IBluetoothLEDeviceVtbl));
        let conn_iid = WinrtGuid::compute_winrt_pinterface_iid(BLE_CONN_STATUS_SIG);
        let conn_handler = ComDelegateHandler::into_com_ptr(
            conn_iid,
            event_tx.clone(),
            HandlerKind::ConnectionStatusChanged,
        );
        let mut conn_tok: i64 = 0;
        if (dev_vtbl.add_connection_status_changed)(device.0, conn_handler.0, &mut conn_tok) >= 0 {
            conn_handler_opt = Some(conn_handler);
            conn_token_opt = Some(conn_tok);
        }

        let link = ActiveGattLink {
            device,
            service,
            session: session_opt,
            write_char,
            notify_char,
            _notify_handler: notify_handler,
            notify_token,
            _conn_handler: conn_handler_opt,
            conn_token: conn_token_opt,
            _pdu_handler: pdu_handler_opt,
            pdu_token: pdu_token_opt,
        };
        Some((link, format_bt_address_u64(connected_addr), max_write_len))
    }

    unsafe fn query_first_characteristic(svc3: &ComPtr, char_guid: WinrtGuid) -> Option<ComPtr> {
        let s3_vtbl = &*(*(svc3.0 as *const *const IGattDeviceService3Vtbl));
        let mut op_raw: *mut c_void = ptr::null_mut();
        if (s3_vtbl.get_characteristics_for_uuid_async)(svc3.0, char_guid, &mut op_raw) < 0
            || op_raw.is_null()
        {
            return None;
        }
        let res = await_async_ptr(ComPtr(op_raw), GATT_QUERY_TIMEOUT_MS)?;
        let item = first_item_from_gatt_result(&res)?;
        Some(
            item.query_interface(&IID_GATT_CHARACTERISTIC)
                .unwrap_or(item),
        )
    }

    unsafe fn first_item_from_gatt_result(res: &ComPtr) -> Option<ComPtr> {
        let r_vtbl = &*(*(res.0 as *const *const IGattResultCollectionVtbl));
        let mut status: i32 = -1;
        if (r_vtbl.get_status)(res.0, &mut status) < 0 || status != GATT_COMM_STATUS_SUCCESS {
            return None;
        }
        let mut vec_raw: *mut c_void = ptr::null_mut();
        if (r_vtbl.get_items)(res.0, &mut vec_raw) < 0 || vec_raw.is_null() {
            return None;
        }
        let vec = ComPtr(vec_raw);
        let v_vtbl = &*(*(vec.0 as *const *const IVectorPtrVtbl));
        let mut count: u32 = 0;
        if (v_vtbl.get_size)(vec.0, &mut count) < 0 || count == 0 {
            return None;
        }
        let mut first_raw: *mut c_void = ptr::null_mut();
        if (v_vtbl.get_at)(vec.0, 0, &mut first_raw) < 0 || first_raw.is_null() {
            None
        } else {
            Some(ComPtr(first_raw))
        }
    }

    unsafe fn write_gatt_packet(buffer_factory: &ComPtr, write_char: &ComPtr, data: &[u8]) -> bool {
        let Some(ibuf) = create_ibuffer_from_slice(buffer_factory, data) else {
            return false;
        };
        let c_vtbl = &*(*(write_char.0 as *const *const IGattCharacteristicVtbl));
        for option in [GATT_WRITE_WITHOUT_RESPONSE, GATT_WRITE_WITH_RESPONSE] {
            let mut op_raw: *mut c_void = ptr::null_mut();
            if (c_vtbl.write_value_with_option_async)(write_char.0, ibuf.0, option, &mut op_raw)
                >= 0
                && !op_raw.is_null()
            {
                if await_async_i32(ComPtr(op_raw), GATT_WRITE_TIMEOUT_MS)
                    == Some(GATT_COMM_STATUS_SUCCESS)
                {
                    return true;
                }
            }
        }
        false
    }

    enum WorkerMsg {
        Cmd(BeanTransportCmd),
        Shutdown,
    }

    /// Background Windows 10/11 WinRT BLE GATT adapter using runtime `combase.dll` resolution.
    pub struct WinRtBleGattAdapter {
        cmd_tx: Sender<WorkerMsg>,
        event_rx: Receiver<WinBleEvent>,
        worker: Option<JoinHandle<()>>,
    }

    impl WinRtBleGattAdapter {
        /// Spawns the dedicated MTA WinRT BLE worker thread communicating via lock-free channels.
        pub fn spawn() -> Self {
            let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerMsg>();
            let (event_tx, event_rx) = mpsc::channel::<WinBleEvent>();

            let worker = thread::Builder::new()
                .name("voxflow-ble-winrt".to_owned())
                .spawn(move || unsafe {
                    run_winrt_ble_worker(cmd_rx, event_tx);
                })
                .ok();

            Self {
                cmd_tx,
                event_rx,
                worker,
            }
        }
    }

    impl WinBleTransport for WinRtBleGattAdapter {
        fn send_cmd(&mut self, cmd: BeanTransportCmd) {
            let _ = self.cmd_tx.send(WorkerMsg::Cmd(cmd));
        }

        fn poll_event(&mut self) -> Option<WinBleEvent> {
            self.event_rx.try_recv().ok()
        }
    }

    impl Drop for WinRtBleGattAdapter {
        fn drop(&mut self) {
            let _ = self.cmd_tx.send(WorkerMsg::Shutdown);
            if let Some(handle) = self.worker.take() {
                let _ = handle.join();
            }
        }
    }

    unsafe fn run_winrt_ble_worker(cmd_rx: Receiver<WorkerMsg>, event_tx: Sender<WinBleEvent>) {
        let Some(api) = CombaseApi::load() else {
            drain_unavailable_radio_loop(cmd_rx, event_tx);
            return;
        };

        let init_hr = (api.ro_initialize)(RO_INIT_MULTITHREADED);
        if init_hr < 0 && init_hr != RPC_E_CHANGED_MODE {
            let _ = FreeLibrary(api.module);
            drain_unavailable_radio_loop(cmd_rx, event_tx);
            return;
        }
        let should_uninit = init_hr >= 0;

        let buffer_factory =
            api.get_activation_factory("Windows.Storage.Streams.Buffer", &IID_IBUFFER_FACTORY);
        let mut watcher: Option<ActiveWatcher> = None;
        let mut link: Option<ActiveGattLink> = None;

        while let Ok(msg) = cmd_rx.recv() {
            match msg {
                WorkerMsg::Shutdown => break,
                WorkerMsg::Cmd(BeanTransportCmd::StartScan) => {
                    if watcher.is_none() {
                        watcher = ActiveWatcher::new(&api, event_tx.clone());
                    }
                    if let Some(ref mut w) = watcher {
                        w.start();
                    }
                }
                WorkerMsg::Cmd(BeanTransportCmd::StopScan) => {
                    if let Some(ref mut w) = watcher {
                        w.stop();
                    }
                }
                WorkerMsg::Cmd(BeanTransportCmd::Connect {
                    mac,
                    peripheral_hint,
                }) => {
                    if let Some(ref mut w) = watcher {
                        w.stop();
                    }
                    link = None;
                    match connect_gatt_link(&api, mac, peripheral_hint.as_deref(), &event_tx) {
                        Some((new_link, periph_id, max_write_len)) => {
                            link = Some(new_link);
                            let _ = event_tx.send(WinBleEvent::Connected {
                                peripheral_id: periph_id,
                                max_write_len,
                            });
                        }
                        None => {
                            let _ = event_tx.send(WinBleEvent::Disconnected);
                        }
                    }
                }
                WorkerMsg::Cmd(BeanTransportCmd::Disconnect) => {
                    link = None;
                }
                WorkerMsg::Cmd(BeanTransportCmd::WriteGatt { data }) => {
                    if let (Some(ref bf), Some(ref active)) = (&buffer_factory, &link) {
                        if !write_gatt_packet(bf, &active.write_char, &data) {
                            link = None;
                            let _ = event_tx.send(WinBleEvent::Disconnected);
                        }
                    }
                }
            }
        }

        drop(link);
        drop(watcher);
        drop(buffer_factory);
        if should_uninit {
            if let Some(uninit) = api.ro_uninitialize {
                uninit();
            }
        }
        let _ = FreeLibrary(api.module);
    }

    fn drain_unavailable_radio_loop(cmd_rx: Receiver<WorkerMsg>, event_tx: Sender<WinBleEvent>) {
        while let Ok(msg) = cmd_rx.recv() {
            match msg {
                WorkerMsg::Shutdown => break,
                WorkerMsg::Cmd(BeanTransportCmd::Connect { .. }) => {
                    let _ = event_tx.send(WinBleEvent::Disconnected);
                }
                WorkerMsg::Cmd(_) => {}
            }
        }
    }
}
