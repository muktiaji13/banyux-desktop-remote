// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::server::{HostController, PendingPairApproval};
use remote_core::config::TrustedDeviceRecord;
use remote_core::error::RemoteError;
use remote_core::fs_safe::{open_dir_nofollow, validate_single_filename};
use remote_core::permissions::PermissionsMask;
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

static UMASK_BIND_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcCommand {
    GetStatus,
    IssuePairingCode {
        ttl_secs: u64,
    },
    ListPendingPairings,
    DecidePairing {
        client_device_id: String,
        approve: bool,
        permissions_bits: u32,
    },
    ListDevices,
    RevokeDevice {
        device_id: String,
    },
    UpdatePermissions {
        device_id: String,
        permissions_bits: u32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceSummary {
    pub record: TrustedDeviceRecord,
    pub permissions_bits: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "resp", rename_all = "snake_case")]
pub enum IpcResponse {
    Status {
        host_device_id: String,
        listen_addr: String,
        paired_devices: usize,
        active_sessions: usize,
    },
    PairingCode {
        code: String,
        ttl_secs: u64,
    },
    PendingPairings {
        pending: Vec<PendingPairApproval>,
    },
    Devices {
        devices: Vec<DeviceSummary>,
    },
    Ok,
    Error {
        message: String,
    },
}

pub struct HostIpcServer {
    listener: UnixListener,
    sock_path: PathBuf,
    controller: HostController,
}

impl HostIpcServer {
    pub fn bind(sock_path: &Path, controller: HostController) -> Result<Self, RemoteError> {
        let Some(parent) = sock_path.parent() else {
            return Err(RemoteError::Config(
                "IPC socket path has no parent directory".to_string(),
            ));
        };
        let Some(fname) = sock_path.file_name().and_then(|n| n.to_str()) else {
            return Err(RemoteError::Config(
                "Invalid IPC socket filename".to_string(),
            ));
        };
        let c_fname = validate_single_filename(fname)?;

        fs::create_dir_all(parent)?;
        let dir_file = open_dir_nofollow(parent)?;
        let expected_uid = unsafe { libc::geteuid() };
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(dir_file.as_raw_fd(), &mut st) } != 0 {
            return Err(RemoteError::Io(
                "fstat failed on IPC parent directory".to_string(),
            ));
        }
        if st.st_uid != expected_uid {
            return Err(RemoteError::SafetyViolation(
                "IPC runtime directory is not owned by current user".to_string(),
            ));
        }
        if unsafe { libc::fchmod(dir_file.as_raw_fd(), 0o700) } != 0 {
            return Err(RemoteError::Io(
                "fchmod(0700) failed on IPC runtime directory".to_string(),
            ));
        }

        // Safely unlink any stale socket entry in our verified 0700 directory without following symlinks
        let _ = unsafe { libc::unlinkat(dir_file.as_raw_fd(), c_fname.as_ptr(), 0) };

        let listener = {
            let _g = UMASK_BIND_LOCK
                .lock()
                .map_err(|_| RemoteError::Io("IPC bind mutex poisoned".to_string()))?;
            let prev_umask = unsafe { libc::umask(0o077) };
            let res = UnixListener::bind(sock_path);
            unsafe {
                libc::umask(prev_umask);
            }
            res?
        };
        fs::set_permissions(sock_path, fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            listener,
            sock_path: sock_path.to_path_buf(),
            controller,
        })
    }

    pub fn path(&self) -> &Path {
        &self.sock_path
    }

    pub async fn serve(self) -> Result<(), RemoteError> {
        let expected_uid = unsafe { libc::geteuid() };
        loop {
            let (stream, _) = self.listener.accept().await?;
            let Ok(cred) = stream.peer_cred() else {
                continue;
            };
            if cred.uid() != expected_uid {
                continue;
            }
            let ctrl = self.controller.clone();
            tokio::spawn(async move {
                const MAX_IPC_LINE_BYTES: u64 = 64 * 1024;
                let (rd, mut wr) = stream.into_split();
                let mut reader = BufReader::new(rd);
                loop {
                    let mut raw_buf = Vec::new();
                    let n = match (&mut reader)
                        .take(MAX_IPC_LINE_BYTES + 1)
                        .read_until(b'\n', &mut raw_buf)
                        .await
                    {
                        Ok(n) => n,
                        Err(_) => break,
                    };
                    if n == 0 {
                        break;
                    }
                    if raw_buf.len() as u64 > MAX_IPC_LINE_BYTES {
                        let resp = IpcResponse::Error {
                            message: "IPC request exceeds 64 KiB cap".to_string(),
                        };
                        if let Ok(mut out) = serde_json::to_string(&resp) {
                            out.push('\n');
                            let _ = wr.write_all(out.as_bytes()).await;
                            let _ = wr.flush().await;
                        }
                        break;
                    }
                    let line = String::from_utf8_lossy(&raw_buf);
                    let resp = match serde_json::from_str::<IpcCommand>(line.trim()) {
                        Ok(cmd) => dispatch_ipc(&ctrl, cmd),
                        Err(e) => IpcResponse::Error {
                            message: format!("Malformed IPC JSON: {e}"),
                        },
                    };
                    if let Ok(mut out) = serde_json::to_string(&resp) {
                        out.push('\n');
                        if wr.write_all(out.as_bytes()).await.is_err() {
                            break;
                        }
                        let _ = wr.flush().await;
                    }
                }
            });
        }
    }
}

fn dispatch_ipc(ctrl: &HostController, cmd: IpcCommand) -> IpcResponse {
    match cmd {
        IpcCommand::GetStatus => {
            let st = ctrl.status_snapshot();
            IpcResponse::Status {
                host_device_id: st.host_device_id,
                listen_addr: st.listen_addr,
                paired_devices: st.paired_devices,
                active_sessions: st.active_sessions,
            }
        }
        IpcCommand::IssuePairingCode { ttl_secs } => {
            let ticket = ctrl.issue_pairing_code(Duration::from_secs(ttl_secs.clamp(5, 600)));
            IpcResponse::PairingCode {
                code: ticket.code,
                ttl_secs: ticket.ttl.as_secs(),
            }
        }
        IpcCommand::ListPendingPairings => IpcResponse::PendingPairings {
            pending: ctrl.list_pending_pairings(),
        },
        IpcCommand::DecidePairing {
            client_device_id,
            approve,
            permissions_bits,
        } => {
            let decision = approve.then(|| PermissionsMask::from_bits_truncate(permissions_bits));
            match ctrl.decide_pending_pairing(&client_device_id, decision) {
                Ok(()) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    message: e.to_string(),
                },
            }
        }
        IpcCommand::ListDevices => {
            let devices = ctrl
                .list_devices()
                .into_iter()
                .map(|(record, mask)| DeviceSummary {
                    record,
                    permissions_bits: mask.bits(),
                })
                .collect();
            IpcResponse::Devices { devices }
        }
        IpcCommand::RevokeDevice { device_id } => match ctrl.revoke_device(&device_id) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error {
                message: e.to_string(),
            },
        },
        IpcCommand::UpdatePermissions {
            device_id,
            permissions_bits,
        } => match ctrl.update_permissions(
            &device_id,
            PermissionsMask::from_bits_truncate(permissions_bits),
        ) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error {
                message: e.to_string(),
            },
        },
    }
}

pub async fn send_ipc_command(
    sock_path: &Path,
    cmd: &IpcCommand,
) -> Result<IpcResponse, RemoteError> {
    let stream = UnixStream::connect(sock_path).await?;
    let (rd, mut wr) = stream.into_split();
    let mut payload = serde_json::to_string(cmd)?;
    payload.push('\n');
    wr.write_all(payload.as_bytes()).await?;
    wr.flush().await?;

    let mut lines = BufReader::new(rd).lines();
    let Some(resp_line) = lines.next_line().await? else {
        return Err(RemoteError::Io(
            "IPC socket closed without response".to_string(),
        ));
    };
    let parsed: IpcResponse = serde_json::from_str(&resp_line)?;
    Ok(parsed)
}
