// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::RemoteError;
use crate::fs_safe::{read_regular_file_nofollow, write_regular_file_atomic};
use crate::permissions::PermissionsMask;
use crate::transport::TrustedPeerSet;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

pub const CONFIG_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_PORT: u16 = 49420;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostConfig {
    pub schema_version: u32,
    pub device_name: String,
    pub remote_access_enabled: bool,
    pub bind_addresses: Vec<String>,
    pub allow_all_interfaces: bool,
    pub default_port: u16,
    pub allow_desktop_when_locked: bool,
    pub receive_dir: Option<PathBuf>,
    pub allowed_share_dirs: Vec<PathBuf>,
}

impl Default for HostConfig {
    fn default() -> Self {
        let host_label = std::env::var("HOSTNAME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "BANYUX-Host".to_string());
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            device_name: host_label,
            remote_access_enabled: false,
            bind_addresses: vec![format!("127.0.0.1:{DEFAULT_PORT}")],
            allow_all_interfaces: false,
            default_port: DEFAULT_PORT,
            allow_desktop_when_locked: true,
            receive_dir: None,
            allowed_share_dirs: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustedDeviceRecord {
    pub device_id: String,
    pub name: String,
    pub spki_sha256: String,
    pub paired_at_unix: u64,
    pub revoked: bool,
    #[serde(default)]
    pub last_addresses: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct DevicesFile {
    pub schema_version: u32,
    #[serde(default)]
    pub devices: Vec<TrustedDeviceRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PermissionsFile {
    pub schema_version: u32,
    #[serde(default)]
    pub grants: BTreeMap<String, PermissionsMask>,
}

struct StoreInner {
    dir: PathBuf,
    host_config: HostConfig,
    devices: Vec<TrustedDeviceRecord>,
    grants: BTreeMap<String, PermissionsMask>,
}

#[derive(Clone)]
pub struct ConfigStore {
    inner: Arc<RwLock<StoreInner>>,
}

impl ConfigStore {
    pub fn default_user_dir() -> Result<PathBuf, RemoteError> {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            let p = PathBuf::from(xdg);
            if p.is_absolute() {
                return Ok(p.join("banyux-desktop-remote"));
            }
        }
        let home = std::env::var("HOME")
            .map(PathBuf::from)
            .map_err(|_| RemoteError::Config("HOME environment variable is unset".to_string()))?;
        Ok(home.join(".config/banyux-desktop-remote"))
    }

    pub fn open(dir: PathBuf) -> Result<Self, RemoteError> {
        std::fs::create_dir_all(&dir)?;
        let host_config = load_toml_or_default::<HostConfig>(&dir, "config.toml")?;
        if host_config.schema_version != CONFIG_SCHEMA_VERSION {
            return Err(RemoteError::Config(format!(
                "Unsupported config.toml schema_version {}",
                host_config.schema_version
            )));
        }

        let dev_file: DevicesFile =
            if let Some(df) = load_toml_opt::<DevicesFile>(&dir, "devices.toml")? {
                df
            } else {
                DevicesFile {
                    schema_version: CONFIG_SCHEMA_VERSION,
                    devices: Vec::new(),
                }
            };

        let perm_file: PermissionsFile =
            if let Some(pf) = load_toml_opt::<PermissionsFile>(&dir, "permissions.toml")? {
                pf
            } else {
                PermissionsFile {
                    schema_version: CONFIG_SCHEMA_VERSION,
                    grants: BTreeMap::new(),
                }
            };

        let store = Self {
            inner: Arc::new(RwLock::new(StoreInner {
                dir,
                host_config,
                devices: dev_file.devices,
                grants: perm_file.grants,
            })),
        };
        store.flush_all()?;
        Ok(store)
    }

    pub fn dir(&self) -> PathBuf {
        self.inner
            .read()
            .map(|g| g.dir.clone())
            .unwrap_or_else(|_| PathBuf::from("."))
    }

    pub fn host_config(&self) -> HostConfig {
        self.inner
            .read()
            .map(|g| g.host_config.clone())
            .unwrap_or_default()
    }

    pub fn save_host_config(&self, mut cfg: HostConfig) -> Result<(), RemoteError> {
        cfg.schema_version = CONFIG_SCHEMA_VERSION;
        if let Ok(mut g) = self.inner.write() {
            g.host_config = cfg;
        }
        self.flush_all()
    }

    pub fn upsert_paired_device(
        &self,
        mut record: TrustedDeviceRecord,
        permissions: PermissionsMask,
    ) -> Result<(), RemoteError> {
        record.spki_sha256 = record.spki_sha256.to_ascii_lowercase();
        record.revoked = false;
        if let Ok(mut g) = self.inner.write() {
            if let Some(existing) = g
                .devices
                .iter_mut()
                .find(|d| d.device_id == record.device_id || d.spki_sha256 == record.spki_sha256)
            {
                *existing = record.clone();
            } else {
                g.devices.push(record.clone());
            }
            g.grants.insert(record.device_id, permissions);
        }
        self.flush_all()
    }

    pub fn revoke_device(&self, device_id: &str) -> Result<Option<String>, RemoteError> {
        let mut revoked_spki = None;
        if let Ok(mut g) = self.inner.write() {
            for dev in &mut g.devices {
                if dev.device_id == device_id {
                    dev.revoked = true;
                    revoked_spki = Some(dev.spki_sha256.clone());
                }
            }
            g.grants.remove(device_id);
        }
        if revoked_spki.is_some() {
            self.flush_all()?;
        }
        Ok(revoked_spki)
    }

    pub fn update_permissions(
        &self,
        device_id: &str,
        permissions: PermissionsMask,
    ) -> Result<(), RemoteError> {
        let mut found = false;
        if let Ok(mut g) = self.inner.write() {
            if g.devices
                .iter()
                .any(|d| d.device_id == device_id && !d.revoked)
            {
                g.grants.insert(device_id.to_string(), permissions);
                found = true;
            }
        }
        if !found {
            return Err(RemoteError::NotFound(format!(
                "Active paired device '{device_id}' not found"
            )));
        }
        self.flush_all()
    }

    pub fn lookup_active_by_spki(
        &self,
        spki_hex: &str,
    ) -> Option<(TrustedDeviceRecord, PermissionsMask)> {
        let needle = spki_hex.to_ascii_lowercase();
        let g = self.inner.read().ok()?;
        let dev = g
            .devices
            .iter()
            .find(|d| !d.revoked && d.spki_sha256 == needle)?
            .clone();
        let mask = g.grants.get(&dev.device_id).copied().unwrap_or_default();
        Some((dev, mask))
    }

    pub fn list_devices(&self) -> Vec<(TrustedDeviceRecord, PermissionsMask)> {
        let Ok(g) = self.inner.read() else {
            return Vec::new();
        };
        g.devices
            .iter()
            .map(|d| {
                let m = g.grants.get(&d.device_id).copied().unwrap_or_default();
                (d.clone(), m)
            })
            .collect()
    }

    pub fn active_paired_count(&self) -> usize {
        self.inner
            .read()
            .map(|g| g.devices.iter().filter(|d| !d.revoked).count())
            .unwrap_or(0)
    }

    pub fn sync_trusted_peer_set(&self, set: &TrustedPeerSet) {
        if let Ok(g) = self.inner.read() {
            for d in &g.devices {
                if d.revoked {
                    set.remove_trusted(&d.spki_sha256);
                } else {
                    set.insert_trusted(d.spki_sha256.clone());
                }
            }
        }
    }

    fn flush_all(&self) -> Result<(), RemoteError> {
        let (dir, cfg_s, dev_s, perm_s) = {
            let g = self
                .inner
                .read()
                .map_err(|_| RemoteError::Io("ConfigStore lock poisoned".to_string()))?;
            let cfg_s = toml::to_string_pretty(&g.host_config)
                .map_err(|e| RemoteError::Config(format!("Serialize config.toml failed: {e}")))?;
            let dev_s = toml::to_string_pretty(&DevicesFile {
                schema_version: CONFIG_SCHEMA_VERSION,
                devices: g.devices.clone(),
            })
            .map_err(|e| RemoteError::Config(format!("Serialize devices.toml failed: {e}")))?;
            let perm_s = toml::to_string_pretty(&PermissionsFile {
                schema_version: CONFIG_SCHEMA_VERSION,
                grants: g.grants.clone(),
            })
            .map_err(|e| RemoteError::Config(format!("Serialize permissions.toml failed: {e}")))?;
            (g.dir.clone(), cfg_s, dev_s, perm_s)
        };
        write_regular_file_atomic(&dir, "config.toml", cfg_s.as_bytes(), 0o600, 0o700)?;
        write_regular_file_atomic(&dir, "devices.toml", dev_s.as_bytes(), 0o600, 0o700)?;
        write_regular_file_atomic(&dir, "permissions.toml", perm_s.as_bytes(), 0o600, 0o700)?;
        Ok(())
    }
}

fn load_toml_opt<T: for<'de> Deserialize<'de>>(
    dir: &Path,
    filename: &str,
) -> Result<Option<T>, RemoteError> {
    let Some((bytes, mode)) = read_regular_file_nofollow(dir, filename, 262_144)? else {
        return Ok(None);
    };
    if mode & 0o002 != 0 {
        return Err(RemoteError::SafetyViolation(format!(
            "Refusing world-writable config file '{filename}'"
        )));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| RemoteError::Config(format!("'{filename}' is not valid UTF-8")))?;
    let parsed = toml::from_str::<T>(&text)
        .map_err(|e| RemoteError::Config(format!("Invalid TOML in '{filename}': {e}")))?;
    Ok(Some(parsed))
}

fn load_toml_or_default<T: for<'de> Deserialize<'de> + Default>(
    dir: &Path,
    filename: &str,
) -> Result<T, RemoteError> {
    Ok(load_toml_opt(dir, filename)?.unwrap_or_default())
}
