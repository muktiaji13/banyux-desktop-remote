// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::server::HostController;
use remote_core::config::TrustedDeviceRecord;
use remote_core::error::RemoteError;
use remote_core::permissions::PermissionsMask;
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcCommand {
    GetStatus,
    IssuePairingCode {
        ttl_secs: u64,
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
        if let Some(parent) = sock_path.parent() {
            fs::create_dir_all(parent)?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        if sock_path.exists() {
            let _ = fs::remove_file(sock_path);
        }
        let listener = UnixListener::bind(sock_path)?;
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
                let (rd, mut wr) = stream.into_split();
                let mut lines = BufReader::new(rd).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let resp = match serde_json::from_str::<IpcCommand>(&line) {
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
