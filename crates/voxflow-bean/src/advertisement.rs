use voxflow_types::BeanMac;

/// Primary BLE GATT service UUID advertised by the Anker Soundcore Work (model D3200).
pub const D3200_SERVICE_UUID: &str = "020cf5da-0000-1000-8000-00805f9b34fb";

/// BLE GATT write characteristic UUID (`00007777-...`) for outbound `08 EE` frames.
pub const D3200_WRITE_CHAR_UUID: &str = "00007777-0000-1000-8000-00805f9b34fb";

/// BLE GATT notify characteristic UUID (`00008888-...`) for inbound `09 FF` frames.
pub const D3200_NOTIFY_CHAR_UUID: &str = "00008888-0000-1000-8000-00805f9b34fb";

const ANKER_D3200_OUI: [u8; 3] = [0x00, 0x7F, 0x1D];

/// Parsed D3200 manufacturer-specific BLE advertisement fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeanAdvertisement {
    pub mac: BeanMac,
    pub bound: bool,
    pub is_black_model: bool,
    pub channel: u8,
    pub mark: Option<String>,
}

/// Prepends a 2-byte little-endian BLE `company_id` to `payload` for BlueZ and WinRT adapters.
pub fn combine_company_id_and_payload(company_id: u16, payload: &[u8]) -> Vec<u8> {
    let mut combined = Vec::with_capacity(2 + payload.len());
    combined.extend_from_slice(&company_id.to_le_bytes());
    combined.extend_from_slice(payload);
    combined
}

/// Parses combined manufacturer data (`company_id_le[2] || payload`) as delivered by CoreBluetooth.
pub fn parse_manufacturer_bytes(mfr: &[u8]) -> Option<BeanAdvertisement> {
    if mfr.len() < 7 {
        return None;
    }
    let mac_bytes: [u8; 6] = mfr[0..6].try_into().ok()?;
    let mac = BeanMac::new(mac_bytes).ok()?;
    let flags = mfr[6];
    let bound = (flags & 0x80) != 0;
    let is_black_model = (flags & 0x70) == 0x10;
    let channel = flags & 0x0F;
    let mark = if mfr.len() >= 14 {
        let mut s = String::with_capacity(6);
        for &b in &mfr[8..14] {
            let ch = b & 0x7F;
            if ch.is_ascii_graphic() || ch == b' ' {
                s.push(char::from(ch));
            }
        }
        (!s.is_empty()).then_some(s)
    } else {
        None
    };

    Some(BeanAdvertisement {
        mac,
        bound,
        is_black_model,
        channel,
        mark,
    })
}

/// Parses BlueZ or WinRT `(company_id, payload)` manufacturer data into a [`BeanAdvertisement`].
pub fn parse_company_manufacturer_data(
    company_id: u16,
    payload: &[u8],
) -> Option<BeanAdvertisement> {
    let combined = combine_company_id_and_payload(company_id, payload);
    parse_manufacturer_bytes(&combined)
}

/// Returns `true` when `uuid_text` matches the D3200 BLE service (`020cf5da` / `f5da` / `daf5`).
pub fn matches_d3200_service_uuid(uuid_text: &str) -> bool {
    let lower = uuid_text.trim().to_ascii_lowercase();
    let head = lower.split('-').next().unwrap_or(&lower);
    lower.contains("020cf5da") || head.ends_with("f5da") || head.starts_with("daf5")
}

/// Returns `true` when `local_name` identifies an Anker Soundcore Work / D3200 peripheral.
pub fn matches_d3200_name(local_name: &str) -> bool {
    let lower = local_name.trim().to_ascii_lowercase();
    lower.contains("soundcore work") || lower.contains("d3200")
}

/// Returns `true` when manufacturer data carries Anker's D3200 OUI (`00:7F:1D`) or `"soundc"` lot mark.
pub fn has_d3200_manufacturer_signature(adv: &BeanAdvertisement) -> bool {
    adv.mac.as_bytes()[0..3] == ANKER_D3200_OUI
        || adv
            .mark
            .as_deref()
            .is_some_and(|m| m.to_ascii_lowercase().starts_with("soundc"))
}

/// Evaluates whether a BLE scan observation is an eligible D3200 pairing candidate.
pub fn is_d3200_discovery(
    local_name: Option<&str>,
    service_matched: bool,
    adv: Option<&BeanAdvertisement>,
) -> bool {
    service_matched
        || local_name.is_some_and(matches_d3200_name)
        || adv.is_some_and(has_d3200_manufacturer_signature)
}
