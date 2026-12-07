// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use remote_backends::pty::PtySession;
use remote_core::error::RemoteError;
use remote_core::permissions::PermissionsMask;
use remote_core::protocol::{
    pty_msg, read_frame, spawn_priority_writer, Channel, ControlMessage, PriorityWriterHandle,
    PtyOpenRequest, PtyOpenedResponse, RawFrame,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

#[derive(Clone)]
pub struct SessionControlHandle {
    pub device_id: String,
    permissions_bits: Arc<AtomicU32>,
    revoked: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl SessionControlHandle {
    pub fn new(device_id: String, permissions_bits: Arc<AtomicU32>, notify: Arc<Notify>) -> Self {
        Self {
            device_id,
            permissions_bits,
            revoked: Arc::new(AtomicBool::new(false)),
            closed: Arc::new(AtomicBool::new(false)),
            notify,
        }
    }

    pub fn permissions(&self) -> PermissionsMask {
        PermissionsMask::from_bits_truncate(self.permissions_bits.load(Ordering::SeqCst))
    }

    pub fn set_permissions(&self, mask: PermissionsMask) {
        self.permissions_bits.store(mask.bits(), Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn revoke_now(&self) {
        self.revoked.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked.load(Ordering::SeqCst)
    }

    pub fn mark_closed(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

struct ActivePtyEntry {
    pty: PtySession,
    reader_task: JoinHandle<()>,
}

impl Drop for ActivePtyEntry {
    fn drop(&mut self) {
        self.reader_task.abort();
        self.pty.terminate_and_reap();
    }
}

pub async fn handle_authenticated_session<S>(
    stream: S,
    host_device_id: String,
    control: SessionControlHandle,
) -> Result<(), RemoteError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut rd, wr) = tokio::io::split(stream);
    let (writer, writer_task) = spawn_priority_writer(wr);

    let mut last_sent_perms = control.permissions().bits();
    let ready = RawFrame::control_json(&ControlMessage::SessionReady {
        protocol_version: 1,
        host_device_id,
        permissions_bits: last_sent_perms,
    })?;
    writer.send_p0(ready).await?;

    let mut ptys: HashMap<u16, ActivePtyEntry> = HashMap::new();

    loop {
        if control.is_revoked() {
            let _ = writer
                .send_p0(RawFrame::control_json(&ControlMessage::Revoked {
                    reason: "Device trust revoked by host owner".to_string(),
                })?)
                .await;
            break;
        }

        tokio::select! {
            biased;
            _ = control.notify.notified() => {
                if control.is_revoked() {
                    let _ = writer
                        .send_p0(RawFrame::control_json(&ControlMessage::Revoked {
                            reason: "Device trust revoked by host owner".to_string(),
                        })?)
                        .await;
                    break;
                }
                let cur_perms = control.permissions();
                if cur_perms.bits() != last_sent_perms {
                    last_sent_perms = cur_perms.bits();
                    if !cur_perms.contains(PermissionsMask::SHELL) {
                        ptys.clear();
                    }
                    let _ = writer
                        .send_p0(RawFrame::control_json(&ControlMessage::PermissionsUpdated {
                            permissions_bits: last_sent_perms,
                        })?)
                        .await;
                }
            }
            frame_res = read_frame(&mut rd) => {
                let Some(frame) = frame_res? else {
                    break;
                };
                match frame.channel {
                    Channel::Control => {
                        let msg: ControlMessage = serde_json::from_slice(&frame.payload)?;
                        match msg {
                            ControlMessage::Ping { nonce } => {
                                let pong = RawFrame::control_json(&ControlMessage::Pong { nonce })?;
                                writer.send_p0(pong).await?;
                            }
                            ControlMessage::DesktopProbe { req_id } => {
                                let allowed = control.permissions().contains(PermissionsMask::DESKTOP_VIEW);
                                let resp = ControlMessage::DesktopProbeResult {
                                    req_id,
                                    allowed,
                                    message: if allowed {
                                        "Desktop view permitted".to_string()
                                    } else {
                                        "Remote Desktop View permission is not granted for this device".to_string()
                                    },
                                };
                                writer.send_p0(RawFrame::control_json(&resp)?).await?;
                            }
                            ControlMessage::Goodbye => {
                                break;
                            }
                            _ => {}
                        }
                    }
                    Channel::ShellPty => {
                        if !control.permissions().contains(PermissionsMask::SHELL) {
                            let denied = RawFrame::control_json(&ControlMessage::Error {
                                code: "permission_denied".to_string(),
                                message: "Remote Shell permission is not granted".to_string(),
                            })?;
                            writer.send_p0(denied).await?;
                            continue;
                        }
                        handle_pty_frame(frame, &writer, &mut ptys).await?;
                    }
                    _ => {
                        let err_frame = RawFrame::control_json(&ControlMessage::Error {
                            code: "unsupported_channel".to_string(),
                            message: "Channel not enabled in this session".to_string(),
                        })?;
                        let _ = writer.send_p0(err_frame).await;
                    }
                }
            }
        }
    }

    ptys.clear();
    drop(writer);
    let _ = tokio::time::timeout(std::time::Duration::from_millis(100), writer_task).await;
    Ok(())
}

async fn handle_pty_frame(
    frame: RawFrame,
    writer: &PriorityWriterHandle,
    ptys: &mut HashMap<u16, ActivePtyEntry>,
) -> Result<(), RemoteError> {
    let sid = frame.stream_id;
    match frame.msg_type {
        pty_msg::OPEN => {
            let req: PtyOpenRequest = serde_json::from_slice(&frame.payload)?;
            let (pty, reader) = PtySession::spawn_user_shell(req.cols, req.rows, &req.term)?;
            let pid = pty.pid();
            let opened_payload = serde_json::to_vec(&PtyOpenedResponse { pid })?;
            writer
                .send_p0(RawFrame {
                    channel: Channel::ShellPty,
                    msg_type: pty_msg::OPENED,
                    stream_id: sid,
                    payload: opened_payload,
                })
                .await?;

            let writer_out = writer.clone();
            let reader_task = tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                loop {
                    match reader.read_chunk(&mut buf).await {
                        Ok(0) => {
                            let _ = writer_out
                                .send_p0(RawFrame {
                                    channel: Channel::ShellPty,
                                    msg_type: pty_msg::EXIT,
                                    stream_id: sid,
                                    payload: 0i32.to_be_bytes().to_vec(),
                                })
                                .await;
                            break;
                        }
                        Ok(n) => {
                            if writer_out
                                .send_p0(RawFrame {
                                    channel: Channel::ShellPty,
                                    msg_type: pty_msg::DATA,
                                    stream_id: sid,
                                    payload: buf[..n].to_vec(),
                                })
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            });

            ptys.insert(sid, ActivePtyEntry { pty, reader_task });
        }
        pty_msg::DATA => {
            if let Some(entry) = ptys.get(&sid) {
                entry.pty.write_all(&frame.payload).await?;
            }
        }
        pty_msg::RESIZE => {
            if frame.payload.len() == 4 {
                let cols = u16::from_be_bytes([frame.payload[0], frame.payload[1]]);
                let rows = u16::from_be_bytes([frame.payload[2], frame.payload[3]]);
                if let Some(entry) = ptys.get(&sid) {
                    entry.pty.resize(cols, rows)?;
                }
            }
        }
        pty_msg::CLOSE => {
            if let Some(mut entry) = ptys.remove(&sid) {
                entry.pty.terminate_and_reap();
            }
        }
        _ => {}
    }
    Ok(())
}
