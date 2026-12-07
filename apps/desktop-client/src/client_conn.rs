// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use remote_core::error::RemoteError;
use remote_core::fs_safe::ensure_current_process_not_root;
use remote_core::identity::DeviceIdentity;
use remote_core::protocol::{
    pty_msg, read_frame, spawn_priority_writer, Channel, ControlMessage, PriorityWriterHandle,
    PtyOpenRequest, PtyOpenedResponse, RawFrame,
};
use remote_core::transport::{build_pinned_client_config, ALPN_SESSION};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::TlsConnector;

type ShellRouteMap = Arc<Mutex<HashMap<u16, mpsc::UnboundedSender<RawFrame>>>>;
type PongWaiterMap = Arc<Mutex<HashMap<u64, oneshot::Sender<()>>>>;

pub struct RemoteShellHandle {
    stream_id: u16,
    remote_pid: u32,
    writer: PriorityWriterHandle,
    rx: mpsc::UnboundedReceiver<RawFrame>,
    routes: ShellRouteMap,
}

impl RemoteShellHandle {
    pub fn remote_pid(&self) -> u32 {
        self.remote_pid
    }

    pub async fn write_input(&self, bytes: &[u8]) -> Result<(), RemoteError> {
        for slice in bytes.chunks(16 * 1024) {
            self.writer
                .send_p0(RawFrame {
                    channel: Channel::ShellPty,
                    msg_type: pty_msg::DATA,
                    stream_id: self.stream_id,
                    payload: slice.to_vec(),
                })
                .await?;
        }
        Ok(())
    }

    pub async fn resize(&self, cols: u16, rows: u16) -> Result<(), RemoteError> {
        let mut payload = Vec::with_capacity(4);
        payload.extend_from_slice(&cols.to_be_bytes());
        payload.extend_from_slice(&rows.to_be_bytes());
        self.writer
            .send_p0(RawFrame {
                channel: Channel::ShellPty,
                msg_type: pty_msg::RESIZE,
                stream_id: self.stream_id,
                payload,
            })
            .await
    }

    pub async fn next_output(&mut self) -> Option<Vec<u8>> {
        while let Some(frame) = self.rx.recv().await {
            match frame.msg_type {
                pty_msg::DATA => return Some(frame.payload),
                pty_msg::EXIT => return None,
                _ => continue,
            }
        }
        None
    }
}

impl Drop for RemoteShellHandle {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.routes.lock() {
            guard.remove(&self.stream_id);
        }
        let writer = self.writer.clone();
        let sid = self.stream_id;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = writer
                    .send_p0(RawFrame {
                        channel: Channel::ShellPty,
                        msg_type: pty_msg::CLOSE,
                        stream_id: sid,
                        payload: Vec::new(),
                    })
                    .await;
            });
        }
    }
}

pub struct RemoteClientSession {
    writer: PriorityWriterHandle,
    writer_task: JoinHandle<Result<(), RemoteError>>,
    reader_task: JoinHandle<()>,
    pong_waiters: PongWaiterMap,
    shell_routes: ShellRouteMap,
    next_stream_id: AtomicU16,
    next_nonce: AtomicU64,
}

impl RemoteClientSession {
    pub async fn connect_pinned(
        addr: SocketAddr,
        client_identity: &DeviceIdentity,
        expected_host_spki_hex: &str,
    ) -> Result<Self, RemoteError> {
        ensure_current_process_not_root()?;
        let client_cfg = build_pinned_client_config(
            client_identity,
            Some(expected_host_spki_hex),
            ALPN_SESSION,
        )?;
        let connector = TlsConnector::from(client_cfg);
        let tcp = TcpStream::connect(addr).await?;
        let _ = tcp.set_nodelay(true);
        let server_name = ServerName::try_from("banyux.remote.local")
            .map_err(|e| RemoteError::Tls(format!("Invalid SNI name: {e}")))?;
        let tls_stream = connector.connect(server_name, tcp).await?;

        let (mut rd, wr) = tokio::io::split(tls_stream);
        // Confirm mutual TLS 1.3 client certificate acceptance via server's post-handshake SessionReady frame
        let ready_frame = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut rd))
            .await
            .map_err(|_| {
                RemoteError::AuthenticationFailed("Session handshake timed out".to_string())
            })?
            .map_err(|e| RemoteError::AuthenticationFailed(format!("mTLS rejected by host: {e}")))?
            .ok_or_else(|| {
                RemoteError::AuthenticationFailed(
                    "Host rejected client certificate during mTLS handshake".to_string(),
                )
            })?;
        if ready_frame.channel != Channel::Control {
            return Err(RemoteError::ProtocolViolation(
                "Expected Control::SessionReady as initial frame".to_string(),
            ));
        }
        match serde_json::from_slice::<ControlMessage>(&ready_frame.payload)? {
            ControlMessage::SessionReady {
                protocol_version: 1,
                ..
            } => {}
            ControlMessage::SessionReady {
                protocol_version: other,
                ..
            } => {
                return Err(RemoteError::ProtocolViolation(format!(
                    "Unsupported protocol version {other}"
                )));
            }
            ControlMessage::Error { message, .. } => {
                return Err(RemoteError::AuthenticationFailed(message));
            }
            _ => {
                return Err(RemoteError::ProtocolViolation(
                    "Unexpected initial control message".to_string(),
                ));
            }
        }

        let (writer, writer_task) = spawn_priority_writer(wr);

        let pong_waiters: PongWaiterMap = Arc::new(Mutex::new(HashMap::new()));
        let shell_routes: ShellRouteMap = Arc::new(Mutex::new(HashMap::new()));

        let pong_map_rd = Arc::clone(&pong_waiters);
        let shell_map_rd = Arc::clone(&shell_routes);
        let reader_task = tokio::spawn(async move {
            while let Ok(Some(frame)) = read_frame(&mut rd).await {
                match frame.channel {
                    Channel::Control => {
                        if let Ok(ControlMessage::Pong { nonce }) =
                            serde_json::from_slice::<ControlMessage>(&frame.payload)
                        {
                            if let Ok(mut g) = pong_map_rd.lock() {
                                if let Some(tx) = g.remove(&nonce) {
                                    let _ = tx.send(());
                                }
                            }
                        }
                    }
                    Channel::ShellPty => {
                        let sender = shell_map_rd
                            .lock()
                            .ok()
                            .and_then(|g| g.get(&frame.stream_id).cloned());
                        if let Some(tx) = sender {
                            let _ = tx.send(frame);
                        }
                    }
                    _ => {}
                }
            }
        });

        Ok(Self {
            writer,
            writer_task,
            reader_task,
            pong_waiters,
            shell_routes,
            next_stream_id: AtomicU16::new(1),
            next_nonce: AtomicU64::new(1),
        })
    }

    pub async fn ping_rtt(&self) -> Result<Duration, RemoteError> {
        let nonce = self.next_nonce.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut g) = self.pong_waiters.lock() {
            g.insert(nonce, tx);
        }
        let t0 = Instant::now();
        let ping_frame = RawFrame::control_json(&ControlMessage::Ping { nonce })?;
        self.writer.send_p0(ping_frame).await?;
        tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .map_err(|_| RemoteError::Io("Ping timed out".to_string()))?
            .map_err(|_| RemoteError::Io("Connection closed during ping".to_string()))?;
        Ok(t0.elapsed())
    }

    pub async fn open_shell(
        &self,
        cols: u16,
        rows: u16,
        term: &str,
    ) -> Result<RemoteShellHandle, RemoteError> {
        let sid = self.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::unbounded_channel();
        if let Ok(mut g) = self.shell_routes.lock() {
            g.insert(sid, tx);
        }

        let open_payload = serde_json::to_vec(&PtyOpenRequest {
            cols,
            rows,
            term: term.to_string(),
        })?;
        self.writer
            .send_p0(RawFrame {
                channel: Channel::ShellPty,
                msg_type: pty_msg::OPEN,
                stream_id: sid,
                payload: open_payload,
            })
            .await?;

        let first = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .map_err(|_| RemoteError::Io("Timed out waiting for PTY open response".to_string()))?
            .ok_or_else(|| RemoteError::Io("Connection closed before PTY opened".to_string()))?;

        if first.msg_type != pty_msg::OPENED {
            return Err(RemoteError::ProtocolViolation(format!(
                "Expected PTY OPENED response, got 0x{:02x}",
                first.msg_type
            )));
        }
        let opened: PtyOpenedResponse = serde_json::from_slice(&first.payload)?;

        Ok(RemoteShellHandle {
            stream_id: sid,
            remote_pid: opened.pid,
            writer: self.writer.clone(),
            rx,
            routes: Arc::clone(&self.shell_routes),
        })
    }

    pub async fn close(self) {
        if let Ok(bye) = RawFrame::control_json(&ControlMessage::Goodbye) {
            let _ = self.writer.send_p0(bye).await;
        }
        drop(self.writer);
        let _ = tokio::time::timeout(Duration::from_millis(200), self.writer_task).await;
        self.reader_task.abort();
    }
}
