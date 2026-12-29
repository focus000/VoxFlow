use aes::Aes256;
use ctr::cipher::{KeyIvInit, StreamCipher};
use ctr::Ctr128BE;
use hkdf::Hkdf;
use p256::ecdh::diffie_hellman;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::{PublicKey, SecretKey};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use voxflow_types::{VoxError, VoxResult};
use zeroize::Zeroizing;

/// Uncompressed SEC1 P-256 public key byte length (`0x04 || X[32] || Y[32]`).
pub const P256_UNCOMPRESSED_PUBKEY_LEN: usize = 65;

/// P-256 ECDH X-coordinate shared secret byte length.
pub const P256_SHARED_SECRET_LEN: usize = 32;

/// Wrapped per-file AES-256 key length in `1A/07` (`"soundcored3200"[14] || file_key[32]`).
pub const WRAPPED_FILE_KEY_LEN: usize = 46;

const SDK_HKDF_SALT_INFO: [u8; 3] = [0x01, 0x02, 0x03];
const FILE_KEY_MAGIC: &[u8; 14] = b"soundcored3200";
const AES_BLOCKS_PER_AUDIO_SLICE: u32 = 10;
const MAX_AUDIO_SEQUENCE: u32 = u32::MAX / AES_BLOCKS_PER_AUDIO_SLICE;

/// Ephemeral P-256 keypair used for `2E/01` session encryption and `0B/87` offline binding.
pub struct P256KeyPair {
    secret: SecretKey,
}

impl P256KeyPair {
    /// Generates a fresh P-256 keypair from OS CSPRNG (`getrandom`).
    pub fn generate() -> VoxResult<Self> {
        let mut buf = Zeroizing::new([0_u8; 32]);
        for _ in 0..16 {
            getrandom::getrandom(&mut buf[..]).map_err(|err| VoxError::HardwareProbe {
                detail: format!("OS CSPRNG unavailable for P-256 key generation: {err}"),
            })?;
            if let Ok(pair) = Self::from_secret_bytes(&buf) {
                return Ok(pair);
            }
        }
        Err(VoxError::HardwareProbe {
            detail: "failed sampling valid P-256 scalar from OS CSPRNG".to_owned(),
        })
    }

    /// Loads a P-256 keypair from a 32-byte big-endian scalar.
    pub fn from_secret_bytes(bytes: &[u8; 32]) -> VoxResult<Self> {
        let secret = SecretKey::from_slice(bytes).map_err(|_| VoxError::InvalidValue {
            field: "P256KeyPair.secret",
            reason: "invalid P-256 private scalar".to_owned(),
        })?;
        Ok(Self { secret })
    }

    /// Encodes the uncompressed 65-byte SEC1 public key (`0x04 || X || Y`).
    pub fn public_key_bytes(&self) -> [u8; P256_UNCOMPRESSED_PUBKEY_LEN] {
        let point = self.secret.public_key().to_encoded_point(false);
        let mut out = [0_u8; P256_UNCOMPRESSED_PUBKEY_LEN];
        out.copy_from_slice(point.as_bytes());
        out
    }

    /// Computes the 32-byte P-256 ECDH X-coordinate shared secret with a validated uncompressed peer point.
    pub fn diffie_hellman_raw(&self, device_public_key: &[u8]) -> VoxResult<Zeroizing<[u8; 32]>> {
        if device_public_key.len() != P256_UNCOMPRESSED_PUBKEY_LEN || device_public_key[0] != 0x04 {
            return Err(VoxError::InvalidValue {
                field: "device_public_key",
                reason: "expected 65-byte uncompressed SEC1 P-256 point".to_owned(),
            });
        }
        let peer = PublicKey::from_sec1_bytes(device_public_key).map_err(|_| {
            VoxError::InvalidValue {
                field: "device_public_key",
                reason: "peer P-256 point is not on curve".to_owned(),
            }
        })?;
        let shared = diffie_hellman(self.secret.to_nonzero_scalar(), peer.as_affine());
        let mut local_shared = Zeroizing::new([0_u8; 32]);
        local_shared.copy_from_slice(shared.raw_secret_bytes());
        Ok(local_shared)
    }

    /// Computes P-256 ECDH, checks `device_reported_shared` in constant time, and derives the 32-byte HKDF key.
    pub fn verify_and_derive_key(
        &self,
        device_public_key: &[u8],
        device_reported_shared: &[u8],
    ) -> VoxResult<Zeroizing<[u8; 32]>> {
        if device_reported_shared.len() != P256_SHARED_SECRET_LEN {
            return Err(VoxError::InvalidValue {
                field: "device_reported_shared",
                reason: "expected 32-byte ECDH shared secret".to_owned(),
            });
        }
        let local_shared = self.diffie_hellman_raw(device_public_key)?;
        if !bool::from(local_shared[..].ct_eq(device_reported_shared)) {
            return Err(VoxError::InvalidValue {
                field: "ecdh_shared_secret",
                reason: "device ECDH shared secret did not match local scalar exchange".to_owned(),
            });
        }
        Ok(Zeroizing::new(derive_hkdf_key(&local_shared)))
    }
}

/// Derives a 32-byte D3200 session or binding key via `HKDF-SHA256(shared, salt=[1,2,3], info=[1,2,3])`.
pub fn derive_hkdf_key(shared_secret: &[u8; 32]) -> [u8; 32] {
    let hkdf = Hkdf::<Sha256>::new(Some(&SDK_HKDF_SALT_INFO), shared_secret);
    let mut out = [0_u8; 32];
    hkdf.expand(&SDK_HKDF_SALT_INFO, &mut out)
        .expect("32-byte HKDF-SHA256 output length is always valid");
    out
}

/// Applies AES-256-CTR (`Ctr128BE`) encryption or decryption.
pub fn aes_256_ctr_apply(key: &[u8; 32], iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut cipher =
        Ctr128BE::<Aes256>::new_from_slices(key, iv).expect("32-byte key and 16-byte IV");
    let mut out = data.to_vec();
    cipher.apply_keystream(&mut out);
    out
}

/// Unwraps the 46-byte `1A/07` encrypted file key and validates its `"soundcored3200"` prefix in constant time.
pub fn unwrap_file_key(
    session_key: &[u8; 32],
    session_nonce: &[u8; 16],
    wrapped_file_key: &[u8],
) -> VoxResult<Zeroizing<[u8; 32]>> {
    if wrapped_file_key.len() != WRAPPED_FILE_KEY_LEN {
        return Err(VoxError::InvalidValue {
            field: "wrapped_file_key",
            reason: format!("expected 46 bytes, got {}", wrapped_file_key.len()),
        });
    }
    let plain = Zeroizing::new(aes_256_ctr_apply(
        session_key,
        session_nonce,
        wrapped_file_key,
    ));
    if !bool::from(plain[..FILE_KEY_MAGIC.len()].ct_eq(FILE_KEY_MAGIC)) {
        return Err(VoxError::InvalidValue {
            field: "wrapped_file_key",
            reason: "unwrapped file key missing soundcored3200 prefix".to_owned(),
        });
    }
    let mut file_key = Zeroizing::new([0_u8; 32]);
    file_key.copy_from_slice(&plain[FILE_KEY_MAGIC.len()..]);
    Ok(file_key)
}

/// Computes the 16-byte AES-256-CTR IV (`file_nonce[0..12] || u32_BE(seq * 10)`) for an audio slice.
pub fn audio_slice_iv(file_nonce: &[u8; 16], sequence: u32) -> VoxResult<[u8; 16]> {
    if sequence > MAX_AUDIO_SEQUENCE {
        return Err(VoxError::InvalidValue {
            field: "audio_slice.sequence",
            reason: format!("slice sequence {sequence} overflows 32-bit AES block counter"),
        });
    }
    let mut iv = [0_u8; 16];
    iv[..12].copy_from_slice(&file_nonce[..12]);
    iv[12..16].copy_from_slice(&(sequence * AES_BLOCKS_PER_AUDIO_SLICE).to_be_bytes());
    Ok(iv)
}

/// Decrypts a 160-byte `1A/08` or `1A/12` Opus payload slice using `file_key` and `file_nonce`.
pub fn decrypt_audio_slice(
    file_key: &[u8; 32],
    file_nonce: &[u8; 16],
    sequence: u32,
    ciphertext: &[u8],
) -> VoxResult<Vec<u8>> {
    let iv = audio_slice_iv(file_nonce, sequence)?;
    Ok(aes_256_ctr_apply(file_key, &iv, ciphertext))
}

/// Generates a fresh 40-character lowercase hex `account_id` for offline `0B/87` binding.
pub fn generate_random_account_id() -> VoxResult<String> {
    let mut raw = [0_u8; 20];
    getrandom::getrandom(&mut raw).map_err(|err| VoxError::HardwareProbe {
        detail: format!("OS CSPRNG unavailable for account_id generation: {err}"),
    })?;
    let mut out = String::with_capacity(40);
    for byte in raw {
        use core::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    Ok(out)
}

/// Generates a fresh 16-byte nonce from OS CSPRNG for `0B/8B` connection authentication.
pub fn generate_random_nonce() -> VoxResult<[u8; 16]> {
    let mut nonce = [0_u8; 16];
    getrandom::getrandom(&mut nonce).map_err(|err| VoxError::HardwareProbe {
        detail: format!("OS CSPRNG unavailable for auth nonce generation: {err}"),
    })?;
    Ok(nonce)
}
