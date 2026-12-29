use core::fmt;
use core::str::FromStr;
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

use crate::{VoxError, VoxResult};

/// Branded 6-byte D3200 BLE hardware MAC extracted from manufacturer advertisement data (`mfr[0..6]`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BeanMac([u8; 6]);

impl BeanMac {
    /// Validates and constructs a [`BeanMac`], rejecting all-identical filler octets.
    pub fn new(bytes: [u8; 6]) -> VoxResult<Self> {
        if bytes.iter().all(|&b| b == bytes[0]) {
            return Err(VoxError::InvalidValue {
                field: "BeanMac",
                reason: "MAC address cannot consist of six identical filler bytes".to_owned(),
            });
        }
        Ok(Self(bytes))
    }

    /// Returns the raw 6-byte hardware MAC array.
    pub const fn as_bytes(&self) -> &[u8; 6] {
        &self.0
    }

    /// Parses a case-insensitive colon-separated hex MAC string such as `"00:7F:1D:3E:9F:4F"`.
    pub fn parse_colon_hex(text: &str) -> VoxResult<Self> {
        let trimmed = text.trim();
        let mut bytes = [0_u8; 6];
        let mut parts = trimmed.split(':');
        for slot in &mut bytes {
            let part = parts.next().ok_or_else(|| VoxError::InvalidValue {
                field: "BeanMac",
                reason: "expected 6 colon-separated hex octets".to_owned(),
            })?;
            if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(VoxError::InvalidValue {
                    field: "BeanMac",
                    reason: format!("invalid hex octet '{part}'"),
                });
            }
            *slot = u8::from_str_radix(part, 16).map_err(|_| VoxError::InvalidValue {
                field: "BeanMac",
                reason: format!("invalid hex octet '{part}'"),
            })?;
        }
        if parts.next().is_some() {
            return Err(VoxError::InvalidValue {
                field: "BeanMac",
                reason: "expected exactly 6 colon-separated hex octets".to_owned(),
            });
        }
        Self::new(bytes)
    }
}

impl FromStr for BeanMac {
    type Err = VoxError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_colon_hex(s)
    }
}

impl fmt::Display for BeanMac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            self.0[0], self.0[1], self.0[2], self.0[3], self.0[4], self.0[5]
        )
    }
}

impl fmt::Debug for BeanMac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BeanMac({self})")
    }
}

impl Serialize for BeanMac {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for BeanMac {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse_colon_hex(&raw).map_err(de::Error::custom)
    }
}

/// Persistent `0B/87 -> 0B/88` / `0B/8B` binding credentials for firmware `03.56+` and `05.00+`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeanBindingCredentials {
    #[serde(alias = "accountId")]
    pub account_id: String,
    #[serde(alias = "bindingKeyHex")]
    pub binding_key_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

impl BeanBindingCredentials {
    /// Constructs validated credentials from an `account_id` (`1..=250` UTF-8 bytes) and 32-byte key.
    pub fn from_key_bytes(
        account_id: String,
        key_bytes: &[u8; 32],
        email: Option<String>,
    ) -> VoxResult<Self> {
        validate_account_id(&account_id)?;
        let mut binding_key_hex = String::with_capacity(64);
        for &byte in key_bytes {
            use core::fmt::Write as _;
            let _ = write!(&mut binding_key_hex, "{byte:02x}");
        }
        let clean_email = email
            .map(|e| e.trim().to_owned())
            .filter(|e| !e.is_empty());
        if let Some(ref e) = clean_email {
            if e.len() > 250 {
                return Err(VoxError::InvalidValue {
                    field: "BeanBindingCredentials.email",
                    reason: "email exceeds 250 UTF-8 bytes".to_owned(),
                });
            }
        }
        Ok(Self {
            account_id,
            binding_key_hex,
            email: clean_email,
        })
    }

    /// Validates `account_id` (`1..=250` UTF-8 bytes) and decodes `binding_key_hex` into 32 bytes.
    pub fn decode_key_bytes(&self) -> VoxResult<[u8; 32]> {
        validate_account_id(&self.account_id)?;
        let hex = self.binding_key_hex.trim();
        if hex.len() != 64 {
            return Err(VoxError::InvalidValue {
                field: "BeanBindingCredentials.binding_key_hex",
                reason: format!("expected 64 hex characters, got {}", hex.len()),
            });
        }
        let mut out = [0_u8; 32];
        for (idx, slot) in out.iter_mut().enumerate() {
            let slice = &hex[idx * 2..idx * 2 + 2];
            if !slice.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(VoxError::InvalidValue {
                    field: "BeanBindingCredentials.binding_key_hex",
                    reason: format!("invalid hex byte '{slice}' at offset {}", idx * 2),
                });
            }
            *slot = u8::from_str_radix(slice, 16).map_err(|_| VoxError::InvalidValue {
                field: "BeanBindingCredentials.binding_key_hex",
                reason: format!("invalid hex byte '{slice}'"),
            })?;
        }
        Ok(out)
    }
}

fn validate_account_id(account_id: &str) -> VoxResult<()> {
    if account_id.is_empty() || account_id.len() > 250 {
        return Err(VoxError::InvalidValue {
            field: "BeanBindingCredentials.account_id",
            reason: format!(
                "account_id must be 1..=250 UTF-8 bytes, got {}",
                account_id.len()
            ),
        });
    }
    Ok(())
}

/// Persisted pairing record for an Anker Soundcore Work (model D3200) recorder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeanPairingRecord {
    pub mac: BeanMac,
    pub serial_number: String,
    pub firmware_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peripheral_hint: Option<String>,
    #[serde(default)]
    pub hot_mic_standby: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credentials: Option<BeanBindingCredentials>,
}

/// Live battery, charging, firmware, and recording telemetry reported by a connected D3200.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeanTelemetry {
    pub mac: BeanMac,
    pub serial_number: String,
    pub firmware_version: String,
    pub bean_battery_pct: Option<u8>,
    pub bean_charging: bool,
    pub case_battery_pct: Option<u8>,
    pub case_charging: bool,
    pub device_recording: bool,
}

/// Active audio capture strategy used for a D3200 dictation stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BeanCaptureMode {
    OnDemandManaged,
    ListenInMeeting,
    HotMicStandby,
}

/// Exhaustive C99-compatible lifecycle phase tags for the D3200 controller (`0..=9`).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BeanPhaseTag {
    Unpaired = 0,
    Scanning = 1,
    Connecting = 2,
    Handshaking = 3,
    AwaitingCaseButton = 4,
    AuthLocked = 5,
    ReadyIdle = 6,
    StartingStream = 7,
    StreamingLive = 8,
    DrainingTail = 9,
}

impl BeanPhaseTag {
    /// Returns the C99 `VfBeanPhaseTag` integer discriminant (`0..=9`).
    pub const fn discriminant_u32(self) -> u32 {
        self as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bean_mac_parses_case_insensitively_and_rejects_filler_patterns() {
        let mac = BeanMac::parse_colon_hex("00:7f:1D:3e:9F:4f").expect("valid D3200 MAC");
        assert_eq!(mac.as_bytes(), &[0x00, 0x7F, 0x1D, 0x3E, 0x9F, 0x4F]);
        assert_eq!(mac.to_string(), "00:7F:1D:3E:9F:4F");
        assert_eq!(BeanMac::from_str("00:7F:1D:3E:9F:4F").unwrap(), mac);

        let json = serde_json::to_string(&mac).unwrap();
        assert_eq!(json, "\"00:7F:1D:3E:9F:4F\"");
        let roundtrip: BeanMac = serde_json::from_str("\"00:7f:1d:3e:9f:4f\"").unwrap();
        assert_eq!(roundtrip, mac);

        for filler in [
            [0x00; 6],
            [0xFF; 6],
            [0x21; 6],
        ] {
            assert!(BeanMac::new(filler).is_err());
        }
        for invalid in [
            "00:00:00:00:00:00",
            "FF:FF:FF:FF:FF:FF",
            "21:21:21:21:21:21",
            "00:7F:1D:3E:9F",
            "00:7F:1D:3E:9F:4F:00",
            "00:7F:1D:3E:9F:4",
            "00:7F:1D:3E:9F:GG",
        ] {
            assert!(BeanMac::parse_colon_hex(invalid).is_err(), "accepted {invalid}");
            assert!(
                serde_json::from_str::<BeanMac>(&format!("\"{invalid}\"")).is_err(),
                "deserialized {invalid}"
            );
        }
    }

    #[test]
    fn binding_credentials_accept_snake_and_camel_case_and_validate_bounds() {
        let camel_json = r#"{
            "accountId": "0123456789abcdef0123456789abcdef01234567",
            "bindingKeyHex": "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
        }"#;
        let creds_40: BeanBindingCredentials =
            serde_json::from_str(camel_json).expect("parse d3200-auth.json camelCase");
        assert_eq!(creds_40.account_id.len(), 40);
        assert_eq!(creds_40.email, None);
        let key = creds_40.decode_key_bytes().expect("decode 32-byte key");
        assert_eq!(key[0], 0x00);
        assert_eq!(key[31], 0x1F);

        let creds_19 =
            BeanBindingCredentials::from_key_bytes("1234567890123456789".to_owned(), &key, None)
                .expect("19-byte Anker UID");
        let serialized = serde_json::to_string(&creds_19).unwrap();
        let roundtrip: BeanBindingCredentials = serde_json::from_str(&serialized).unwrap();
        assert_eq!(roundtrip.decode_key_bytes().unwrap(), key);

        let empty_uid = BeanBindingCredentials {
            account_id: String::new(),
            binding_key_hex: creds_19.binding_key_hex.clone(),
            email: None,
        };
        assert!(empty_uid.decode_key_bytes().is_err());

        let oversized_uid = BeanBindingCredentials {
            account_id: "a".repeat(251),
            binding_key_hex: creds_19.binding_key_hex.clone(),
            email: None,
        };
        assert!(oversized_uid.decode_key_bytes().is_err());

        let short_key = BeanBindingCredentials {
            account_id: "1234567890123456789".to_owned(),
            binding_key_hex: "001122".to_owned(),
            email: None,
        };
        assert!(short_key.decode_key_bytes().is_err());
    }

    #[test]
    fn phase_tags_match_c99_abi_constants() {
        assert_eq!(BeanPhaseTag::Unpaired.discriminant_u32(), 0);
        assert_eq!(BeanPhaseTag::Scanning.discriminant_u32(), 1);
        assert_eq!(BeanPhaseTag::Connecting.discriminant_u32(), 2);
        assert_eq!(BeanPhaseTag::Handshaking.discriminant_u32(), 3);
        assert_eq!(BeanPhaseTag::AwaitingCaseButton.discriminant_u32(), 4);
        assert_eq!(BeanPhaseTag::AuthLocked.discriminant_u32(), 5);
        assert_eq!(BeanPhaseTag::ReadyIdle.discriminant_u32(), 6);
        assert_eq!(BeanPhaseTag::StartingStream.discriminant_u32(), 7);
        assert_eq!(BeanPhaseTag::StreamingLive.discriminant_u32(), 8);
        assert_eq!(BeanPhaseTag::DrainingTail.discriminant_u32(), 9);
    }
}
