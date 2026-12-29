use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use voxflow_types::{BeanBindingCredentials, BeanPairingRecord, VoxError, VoxResult};

/// Canonical pairing persistence filename inside VoxFlow's storage directory.
pub const BEAN_PAIRING_FILENAME: &str = "bean_pairing_v1.json";

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Atomic JSON persistence store for [`BeanPairingRecord`] and external `d3200-auth.json` discovery.
#[derive(Debug, Clone)]
pub struct BeanPairingStore {
    storage_dir: PathBuf,
    external_auth_paths: Vec<PathBuf>,
}

impl BeanPairingStore {
    /// Creates a pairing store rooted at `storage_dir` with default external `d3200-auth.json` lookup paths.
    pub fn in_dir(storage_dir: impl Into<PathBuf>) -> Self {
        Self {
            storage_dir: storage_dir.into(),
            external_auth_paths: default_external_auth_paths(),
        }
    }

    /// Creates a pairing store in the OS-standard per-user VoxFlow application data directory.
    pub fn auto_default() -> Self {
        Self::in_dir(default_voxflow_storage_dir())
    }

    /// Overrides the external `d3200-auth.json` search list.
    pub fn with_external_auth_paths(mut self, paths: Vec<PathBuf>) -> Self {
        self.external_auth_paths = paths;
        self
    }

    /// Returns the directory containing `bean_pairing_v1.json`.
    pub fn storage_dir(&self) -> &Path {
        &self.storage_dir
    }

    /// Returns the full path to `bean_pairing_v1.json`.
    pub fn pairing_file_path(&self) -> PathBuf {
        self.storage_dir.join(BEAN_PAIRING_FILENAME)
    }

    /// Loads and validates `bean_pairing_v1.json`, returning `Ok(None)` when absent.
    pub fn load(&self) -> VoxResult<Option<BeanPairingRecord>> {
        let path = self.pairing_file_path();
        let raw = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(VoxError::LexiconStore {
                    detail: format!("failed reading {}: {err}", path.display()),
                });
            }
        };
        let record: BeanPairingRecord =
            serde_json::from_str(&raw).map_err(|err| VoxError::InvalidValue {
                field: "bean_pairing_v1.json",
                reason: format!("malformed pairing JSON: {err}"),
            })?;
        if let Some(ref creds) = record.credentials {
            creds.decode_key_bytes()?;
        }
        Ok(Some(record))
    }

    /// Atomically writes `record` to `bean_pairing_v1.json` with `0o600` permissions on Unix.
    pub fn save(&self, record: &BeanPairingRecord) -> VoxResult<()> {
        if let Some(ref creds) = record.credentials {
            creds.decode_key_bytes()?;
        }
        fs::create_dir_all(&self.storage_dir).map_err(|err| VoxError::LexiconStore {
            detail: format!(
                "failed creating pairing directory {}: {err}",
                self.storage_dir.display()
            ),
        })?;
        let serialized =
            serde_json::to_vec_pretty(record).map_err(|err| VoxError::LexiconStore {
                detail: format!("failed serializing BeanPairingRecord: {err}"),
            })?;

        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let tmp_path = self
            .storage_dir
            .join(format!(".{BEAN_PAIRING_FILENAME}.tmp.{pid}.{seq}"));
        let final_path = self.pairing_file_path();

        let write_res = (|| -> std::io::Result<()> {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp_path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(&serialized)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, &final_path)?;
            Ok(())
        })();

        if let Err(err) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(VoxError::LexiconStore {
                detail: format!("failed writing {}: {err}", final_path.display()),
            });
        }
        Ok(())
    }

    /// Idempotently removes `bean_pairing_v1.json` if present.
    pub fn clear(&self) -> VoxResult<()> {
        let path = self.pairing_file_path();
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(VoxError::LexiconStore {
                detail: format!("failed removing {}: {err}", path.display()),
            }),
        }
    }

    /// Searches `~/.local/share/beanmic/d3200-auth.json` and `~/Library/Application Support/openbean/d3200-auth.json`.
    pub fn try_load_external_d3200_auth(&self) -> Option<BeanBindingCredentials> {
        for candidate in &self.external_auth_paths {
            let Ok(raw) = fs::read_to_string(candidate) else {
                continue;
            };
            let Ok(creds) = serde_json::from_str::<BeanBindingCredentials>(&raw) else {
                continue;
            };
            if creds.decode_key_bytes().is_ok() {
                return Some(creds);
            }
        }
        None
    }
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn default_voxflow_storage_dir() -> PathBuf {
    if cfg!(any(target_os = "macos", target_os = "ios")) {
        if let Some(home) = user_home_dir() {
            return home
                .join("Library")
                .join("Application Support")
                .join("VoxFlow");
        }
    } else if cfg!(target_os = "windows") {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(local_app_data).join("VoxFlow");
        }
        if let Some(home) = user_home_dir() {
            return home.join("AppData").join("Local").join("VoxFlow");
        }
    } else {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join("voxflow");
        }
        if let Some(home) = user_home_dir() {
            return home.join(".local").join("share").join("voxflow");
        }
    }
    std::env::temp_dir().join("voxflow")
}

fn default_external_auth_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        paths.push(
            PathBuf::from(xdg)
                .join("beanmic")
                .join("d3200-auth.json"),
        );
    }
    if let Some(home) = user_home_dir() {
        paths.push(
            home.join(".local")
                .join("share")
                .join("beanmic")
                .join("d3200-auth.json"),
        );
        paths.push(
            home.join("Library")
                .join("Application Support")
                .join("openbean")
                .join("d3200-auth.json"),
        );
    }
    paths
}
