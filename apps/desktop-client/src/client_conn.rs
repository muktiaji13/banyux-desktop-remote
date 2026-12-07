// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use remote_backends::codec::{
    create_decoder, CodecKind, DecodedRgbaFrame, EncodedVideoPacket, FrameDecoder,
};
use remote_core::error::RemoteError;
use remote_core::fs_safe::ensure_current_process_not_root;
use remote_core::identity::{extract_and_verify_cert_spki_hex, DeviceIdentity};
use remote_core::network::{ConnectionProfile, DialDiagnostics, EndpointAttempt};
use remote_core::pairing::{
    compute_pairing_hmac, decode_hex_32, derive_sas_6char, encode_hex_32,
    verify_server_pairing_hmac, PairWireRequest, PairWireResponse, PAIRING_EXPORTER_LABEL,
};
use remote_core::permissions::PermissionsMask;
use remote_core::protocol::{
    clipboard_msg, input_msg, pty_msg, read_frame, spawn_priority_writer, video_msg, write_frame,
    Channel, ClipboardPayload, ControlMessage, DesktopStreamErrorWire, DesktopStreamStartWire,
    DesktopStreamStartedWire, InputErrorWire, InputEvent, PriorityWriterHandle, PtyOpenRequest,
    PtyOpenedResponse, RawFrame, MAX_CLIPBOARD_UTF8_BYTES,
};
use remote_core::transfer::{
    compute_bytes_sha256_hex, xfer_msg, DownloadMetaWire, DownloadReqWire, OverwritePolicy,
    TransferErrorWire, UploadDoneWire, UploadOfferWire, UploadReadyWire, FILE_CHUNK_SIZE,
    MAX_TRANSFER_FILE_BYTES,
};
use remote_core::transport::{build_pinned_client_config, ALPN_PAIR, ALPN_SESSION};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::TlsConnector;

const CLIENT_STREAM_CHANNEL_CAP: usize = 256;
const MAX_IN_MEMORY_DOWNLOAD_BYTES: u64 = 64 * 1024 * 1024;

type ShellRouteMap = Arc<Mutex<HashMap<u16, mpsc::Sender<RawFrame>>>>;
type XferRouteMap = Arc<Mutex<HashMap<u16, mpsc::Sender<RawFrame>>>>;
type VideoRouteMap = Arc<Mutex<HashMap<u16, mpsc::Sender<RawFrame>>>>;
type InputReplyMap = Arc<Mutex<HashMap<u16, oneshot::Sender<RawFrame>>>>;
type PongWaiterMap = Arc<Mutex<HashMap<u64, oneshot::Sender<()>>>>;
type ProbeWaiterMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<(), RemoteError>>>>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairOutcome {
    pub host_device_id: String,
    pub host_name: String,
    pub host_spki_sha256: String,
    pub sas_6char: String,
    pub granted_permissions: PermissionsMask,
}

pub struct RemoteShellHandle {
    stream_id: u16,
    remote_pid: u32,
    writer: PriorityWriterHandle,
    rx: mpsc::Receiver<RawFrame>,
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

pub struct RemoteDesktopStreamHandle {
    stream_id: u16,
    width: u32,
    height: u32,
    codec: CodecKind,
    decoder: Box<dyn FrameDecoder>,
    writer: PriorityWriterHandle,
    rx: mpsc::Receiver<RawFrame>,
    routes: VideoRouteMap,
}

impl RemoteDesktopStreamHandle {
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn codec(&self) -> CodecKind {
        self.codec
    }

    pub async fn next_frame(&mut self) -> Option<DecodedRgbaFrame> {
        while let Some(frame) = self.rx.recv().await {
            match frame.msg_type {
                video_msg::FRAME => {
                    let Ok(pkt) = EncodedVideoPacket::from_wire_bytes(&frame.payload) else {
                        continue;
                    };
                    if let Ok(decoded) = self.decoder.decode_packet(&pkt) {
                        self.width = decoded.width;
                        self.height = decoded.height;
                        return Some(decoded);
                    }
                }
                video_msg::ERROR | video_msg::STOP => return None,
                _ => continue,
            }
        }
        None
    }
}

impl Drop for RemoteDesktopStreamHandle {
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
                        channel: Channel::DesktopVideo,
                        msg_type: video_msg::STOP,
                        stream_id: sid,
                        payload: Vec::new(),
                    })
                    .await;
            });
        }
    }
}

pub struct RemoteClientSession {
    host_device_id: String,
    permissions_bits: Arc<AtomicU32>,
    writer: PriorityWriterHandle,
    writer_task: JoinHandle<Result<(), RemoteError>>,
    reader_task: JoinHandle<()>,
    pong_waiters: PongWaiterMap,
    probe_waiters: ProbeWaiterMap,
    shell_routes: ShellRouteMap,
    xfer_routes: XferRouteMap,
    video_routes: VideoRouteMap,
    input_replies: InputReplyMap,
    next_stream_id: AtomicU16,
    next_nonce: AtomicU64,
}

impl RemoteClientSession {
    pub async fn pair_with_code(
        addr: SocketAddr,
        client_identity: &DeviceIdentity,
        client_name: &str,
        pairing_code: &str,
    ) -> Result<PairOutcome, RemoteError> {
        ensure_current_process_not_root()?;
        let client_cfg = build_pinned_client_config(client_identity, None, ALPN_PAIR)?;
        let connector = TlsConnector::from(client_cfg);
        let tcp = TcpStream::connect(addr).await?;
        let _ = tcp.set_nodelay(true);
        let server_name = ServerName::try_from("banyux.remote.local")
            .map_err(|e| RemoteError::Tls(format!("Invalid SNI name: {e}")))?;
        let mut tls_stream = connector.connect(server_name, tcp).await?;

        let (host_spki_hex, exporter) = {
            let (_, conn) = tls_stream.get_ref();
            let Some(host_cert) = conn.peer_certificates().and_then(|c| c.first()) else {
                return Err(RemoteError::AuthenticationFailed(
                    "Missing host X.509 certificate".to_string(),
                ));
            };
            let spki = extract_and_verify_cert_spki_hex(host_cert.as_ref())?;
            let mut exp = [0u8; 32];
            conn.export_keying_material(&mut exp, PAIRING_EXPORTER_LABEL, None)
                .map_err(|e| RemoteError::Tls(format!("TLS exporter failed: {e}")))?;
            (spki, exp)
        };

        let sas_6char = derive_sas_6char(&exporter);
        let proof = compute_pairing_hmac(
            pairing_code,
            &exporter,
            &host_spki_hex,
            client_identity.spki_sha256_hex(),
        );
        let req = PairWireRequest {
            client_name: client_name.to_string(),
            client_os: std::env::consts::OS.to_string(),
            proof_hmac_hex: encode_hex_32(&proof),
        };
        let req_payload = serde_json::to_vec(&req)?;
        write_frame(
            &mut tls_stream,
            &RawFrame {
                channel: Channel::Control,
                msg_type: 0x01,
                stream_id: 0,
                payload: req_payload,
            },
        )
        .await?;

        let resp_frame = tokio::time::timeout(Duration::from_secs(30), read_frame(&mut tls_stream))
            .await
            .map_err(|_| RemoteError::Io("Timed out waiting for pairing approval".to_string()))?
            .map_err(|e| RemoteError::AuthenticationFailed(format!("Pairing read failed: {e}")))?
            .ok_or_else(|| {
                RemoteError::AuthenticationFailed("Host closed pairing stream".to_string())
            })?;

        let resp: PairWireResponse = serde_json::from_slice(&resp_frame.payload)?;
        match resp {
            PairWireResponse::Accepted {
                host_device_id,
                host_name,
                granted_permissions_bits,
                server_proof_hmac_hex,
            } => {
                let srv_proof = decode_hex_32(&server_proof_hmac_hex).map_err(|_| {
                    RemoteError::AuthenticationFailed(
                        "Host returned missing or malformed TLS-exporter pairing proof".to_string(),
                    )
                })?;
                if !verify_server_pairing_hmac(
                    pairing_code,
                    &exporter,
                    &host_spki_hex,
                    client_identity.spki_sha256_hex(),
                    &srv_proof,
                ) {
                    return Err(RemoteError::AuthenticationFailed(
                        "Host failed mutual TLS-exporter pairing proof verification (possible MITM)"
                            .to_string(),
                    ));
                }
                Ok(PairOutcome {
                    host_device_id,
                    host_name,
                    host_spki_sha256: host_spki_hex,
                    sas_6char,
                    granted_permissions: PermissionsMask::from_bits_truncate(
                        granted_permissions_bits,
                    ),
                })
            }
            PairWireResponse::Rejected { code, message } => {
                if code == "rate_limited" {
                    Err(RemoteError::RateLimited(message))
                } else {
                    Err(RemoteError::AuthenticationFailed(message))
                }
            }
        }
    }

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

        let (host_device_id, init_perms_bits) =
            match serde_json::from_slice::<ControlMessage>(&ready_frame.payload)? {
                ControlMessage::SessionReady {
                    protocol_version: 1,
                    host_device_id,
                    permissions_bits,
                } => (host_device_id, permissions_bits),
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
            };

        let (writer, writer_task) = spawn_priority_writer(wr);
        let permissions_bits = Arc::new(AtomicU32::new(init_perms_bits));
        let pong_waiters: PongWaiterMap = Arc::new(Mutex::new(HashMap::new()));
        let probe_waiters: ProbeWaiterMap = Arc::new(Mutex::new(HashMap::new()));
        let shell_routes: ShellRouteMap = Arc::new(Mutex::new(HashMap::new()));
        let xfer_routes: XferRouteMap = Arc::new(Mutex::new(HashMap::new()));
        let video_routes: VideoRouteMap = Arc::new(Mutex::new(HashMap::new()));
        let input_replies: InputReplyMap = Arc::new(Mutex::new(HashMap::new()));

        let perms_rd = Arc::clone(&permissions_bits);
        let pong_map_rd = Arc::clone(&pong_waiters);
        let probe_map_rd = Arc::clone(&probe_waiters);
        let shell_map_rd = Arc::clone(&shell_routes);
        let xfer_map_rd = Arc::clone(&xfer_routes);
        let video_map_rd = Arc::clone(&video_routes);
        let input_map_rd = Arc::clone(&input_replies);
        let reader_task = tokio::spawn(async move {
            while let Ok(Some(frame)) = read_frame(&mut rd).await {
                match frame.channel {
                    Channel::Control => {
                        let Ok(msg) = serde_json::from_slice::<ControlMessage>(&frame.payload)
                        else {
                            continue;
                        };
                        match msg {
                            ControlMessage::Pong { nonce } => {
                                if let Ok(mut g) = pong_map_rd.lock() {
                                    if let Some(tx) = g.remove(&nonce) {
                                        let _ = tx.send(());
                                    }
                                }
                            }
                            ControlMessage::DesktopProbeResult {
                                req_id,
                                allowed,
                                message,
                            } => {
                                if let Ok(mut g) = probe_map_rd.lock() {
                                    if let Some(tx) = g.remove(&req_id) {
                                        let res = if allowed {
                                            Ok(())
                                        } else {
                                            Err(RemoteError::PermissionDenied(message))
                                        };
                                        let _ = tx.send(res);
                                    }
                                }
                            }
                            ControlMessage::PermissionsUpdated {
                                permissions_bits: new_bits,
                            } => {
                                perms_rd.store(new_bits, Ordering::SeqCst);
                                if !PermissionsMask::from_bits_truncate(new_bits)
                                    .contains(PermissionsMask::DESKTOP_VIEW)
                                {
                                    if let Ok(mut g) = video_map_rd.lock() {
                                        g.clear();
                                    }
                                }
                            }
                            ControlMessage::Revoked { .. } => {
                                break;
                            }
                            _ => {}
                        }
                    }
                    Channel::ShellPty => {
                        let sender = shell_map_rd
                            .lock()
                            .ok()
                            .and_then(|g| g.get(&frame.stream_id).cloned());
                        if let Some(tx) = sender {
                            let _ = tx.send(frame).await;
                        }
                    }
                    Channel::FileTransfer => {
                        let sender = xfer_map_rd
                            .lock()
                            .ok()
                            .and_then(|g| g.get(&frame.stream_id).cloned());
                        if let Some(tx) = sender {
                            let _ = tx.send(frame).await;
                        }
                    }
                    Channel::DesktopVideo => {
                        let sender = video_map_rd
                            .lock()
                            .ok()
                            .and_then(|g| g.get(&frame.stream_id).cloned());
                        if let Some(tx) = sender {
                            // Drop stale video frame on client receiver overflow rather than stalling control/shell!
                            let _ = tx.try_send(frame);
                        }
                    }
                    Channel::DesktopInput | Channel::Clipboard => {
                        if let Ok(mut g) = input_map_rd.lock() {
                            if let Some(tx) = g.remove(&frame.stream_id) {
                                let _ = tx.send(frame);
                            }
                        }
                    }
                }
            }
            if let Ok(mut g) = shell_map_rd.lock() {
                g.clear();
            }
            if let Ok(mut g) = xfer_map_rd.lock() {
                g.clear();
            }
            if let Ok(mut g) = video_map_rd.lock() {
                g.clear();
            }
            if let Ok(mut g) = input_map_rd.lock() {
                g.clear();
            }
        });

        Ok(Self {
            host_device_id,
            permissions_bits,
            writer,
            writer_task,
            reader_task,
            pong_waiters,
            probe_waiters,
            shell_routes,
            xfer_routes,
            video_routes,
            input_replies,
            next_stream_id: AtomicU16::new(1),
            next_nonce: AtomicU64::new(1),
        })
    }

    pub async fn connect_profile(
        profile: &ConnectionProfile,
        client_identity: &DeviceIdentity,
    ) -> Result<(Self, DialDiagnostics), RemoteError> {
        if profile.endpoints.is_empty() {
            return Err(RemoteError::Config(
                "Connection profile contains no endpoints".to_string(),
            ));
        }
        let mut diag = DialDiagnostics::default();
        let timeout_dur = profile.per_attempt_timeout.max(Duration::from_millis(100));
        let mut last_err: Option<RemoteError> = None;

        for &ep in &profile.endpoints {
            let t0 = Instant::now();
            let attempt = tokio::time::timeout(
                timeout_dur,
                Self::connect_pinned(ep, client_identity, &profile.host_spki_sha256),
            )
            .await;

            let elapsed_ms = t0.elapsed().as_millis() as u64;
            match attempt {
                Ok(Ok(sess)) => {
                    diag.connected_endpoint = Some(ep);
                    diag.attempts.push(EndpointAttempt {
                        endpoint: ep,
                        succeeded: true,
                        elapsed_ms,
                        error: None,
                    });
                    return Ok((sess, diag));
                }
                Ok(Err(err)) => {
                    diag.attempts.push(EndpointAttempt {
                        endpoint: ep,
                        succeeded: false,
                        elapsed_ms,
                        error: Some(err.to_string()),
                    });
                    last_err = Some(err);
                }
                Err(_) => {
                    let msg = format!("Timed out after {} ms", timeout_dur.as_millis());
                    diag.attempts.push(EndpointAttempt {
                        endpoint: ep,
                        succeeded: false,
                        elapsed_ms,
                        error: Some(msg.clone()),
                    });
                    last_err = Some(RemoteError::Io(msg));
                }
            }
        }

        Err(last_err.unwrap_or_else(|| {
            RemoteError::Io("All endpoints in connection profile failed".to_string())
        }))
    }

    pub fn host_device_id(&self) -> &str {
        &self.host_device_id
    }

    pub fn granted_permissions(&self) -> PermissionsMask {
        PermissionsMask::from_bits_truncate(self.permissions_bits.load(Ordering::SeqCst))
    }

    pub async fn request_desktop_stream_probe(&self) -> Result<(), RemoteError> {
        let req_id = self.next_nonce.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut g) = self.probe_waiters.lock() {
            g.insert(req_id, tx);
        }
        let frame = RawFrame::control_json(&ControlMessage::DesktopProbe { req_id })?;
        self.writer.send_p0(frame).await?;
        tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .map_err(|_| RemoteError::Io("Desktop probe timed out".to_string()))?
            .map_err(|_| RemoteError::Io("Connection closed during desktop probe".to_string()))?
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

    pub async fn send_input_event(&self, event: &InputEvent) -> Result<(), RemoteError> {
        if !self
            .granted_permissions()
            .contains(PermissionsMask::DESKTOP_INPUT)
        {
            return Err(RemoteError::PermissionDenied(
                "Remote Desktop Input permission is not granted".to_string(),
            ));
        }
        let payload = serde_json::to_vec(event)?;
        self.writer
            .send_p0(RawFrame {
                channel: Channel::DesktopInput,
                msg_type: input_msg::EVENT_FIRE,
                stream_id: 0,
                payload,
            })
            .await
    }

    pub async fn send_input_event_sync(&self, event: &InputEvent) -> Result<(), RemoteError> {
        let sid = self.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut g) = self.input_replies.lock() {
            g.insert(sid, tx);
        }
        let payload = serde_json::to_vec(event)?;
        if let Err(e) = self
            .writer
            .send_p0(RawFrame {
                channel: Channel::DesktopInput,
                msg_type: input_msg::EVENT_SYNC,
                stream_id: sid,
                payload,
            })
            .await
        {
            if let Ok(mut g) = self.input_replies.lock() {
                g.remove(&sid);
            }
            return Err(e);
        }

        let reply = tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .map_err(|_| {
                if let Ok(mut g) = self.input_replies.lock() {
                    g.remove(&sid);
                }
                RemoteError::Io("Timed out waiting for remote input ACK".to_string())
            })?
            .map_err(|_| RemoteError::Io("Connection closed waiting for input ACK".to_string()))?;

        if reply.msg_type == input_msg::ACK {
            Ok(())
        } else {
            Err(parse_input_or_clipboard_error(&reply.payload))
        }
    }

    pub async fn send_clipboard_text(&self, text: &str) -> Result<(), RemoteError> {
        if text.len() > MAX_CLIPBOARD_UTF8_BYTES {
            return Err(RemoteError::ProtocolViolation(format!(
                "Clipboard text ({}) exceeds {} byte cap",
                text.len(),
                MAX_CLIPBOARD_UTF8_BYTES
            )));
        }
        let sid = self.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut g) = self.input_replies.lock() {
            g.insert(sid, tx);
        }
        let payload = serde_json::to_vec(&ClipboardPayload {
            text: text.to_string(),
        })?;
        if let Err(e) = self
            .writer
            .send_p0(RawFrame {
                channel: Channel::Clipboard,
                msg_type: clipboard_msg::PUSH,
                stream_id: sid,
                payload,
            })
            .await
        {
            if let Ok(mut g) = self.input_replies.lock() {
                g.remove(&sid);
            }
            return Err(e);
        }

        let reply = tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .map_err(|_| {
                if let Ok(mut g) = self.input_replies.lock() {
                    g.remove(&sid);
                }
                RemoteError::Io("Timed out waiting for clipboard ACK".to_string())
            })?
            .map_err(|_| {
                RemoteError::Io("Connection closed waiting for clipboard ACK".to_string())
            })?;

        if reply.msg_type == clipboard_msg::ACK {
            Ok(())
        } else {
            Err(parse_input_or_clipboard_error(&reply.payload))
        }
    }

    pub async fn open_desktop_stream(
        &self,
        codec: CodecKind,
        target_fps: u8,
        scale_percent: u8,
    ) -> Result<RemoteDesktopStreamHandle, RemoteError> {
        let sid = self.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel(CLIENT_STREAM_CHANNEL_CAP);
        if let Ok(mut g) = self.video_routes.lock() {
            g.insert(sid, tx);
        }

        let start_payload = serde_json::to_vec(&DesktopStreamStartWire {
            codec_id: codec as u8,
            target_fps,
            scale_percent,
        })?;
        if let Err(e) = self
            .writer
            .send_p0(RawFrame {
                channel: Channel::DesktopVideo,
                msg_type: video_msg::START,
                stream_id: sid,
                payload: start_payload,
            })
            .await
        {
            if let Ok(mut g) = self.video_routes.lock() {
                g.remove(&sid);
            }
            return Err(e);
        }

        let first = match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
            Ok(Some(f)) => f,
            Ok(None) => {
                if let Ok(mut g) = self.video_routes.lock() {
                    g.remove(&sid);
                }
                return Err(RemoteError::Io(
                    "Connection closed before Desktop Mode started".to_string(),
                ));
            }
            Err(_) => {
                if let Ok(mut g) = self.video_routes.lock() {
                    g.remove(&sid);
                }
                return Err(RemoteError::Io(
                    "Timed out waiting for Desktop Mode stream start".to_string(),
                ));
            }
        };

        if first.msg_type == video_msg::ERROR {
            if let Ok(mut g) = self.video_routes.lock() {
                g.remove(&sid);
            }
            return Err(parse_video_error(&first.payload));
        }
        if first.msg_type != video_msg::STARTED {
            if let Ok(mut g) = self.video_routes.lock() {
                g.remove(&sid);
            }
            return Err(RemoteError::ProtocolViolation(format!(
                "Expected DesktopVideo STARTED response, got 0x{:02x}",
                first.msg_type
            )));
        }

        let started: DesktopStreamStartedWire = serde_json::from_slice(&first.payload)?;
        let negotiated_codec = CodecKind::from_u8(started.codec_id)?;
        let decoder = create_decoder(negotiated_codec)?;

        Ok(RemoteDesktopStreamHandle {
            stream_id: sid,
            width: started.width,
            height: started.height,
            codec: negotiated_codec,
            decoder,
            writer: self.writer.clone(),
            rx,
            routes: Arc::clone(&self.video_routes),
        })
    }

    pub async fn open_shell(
        &self,
        cols: u16,
        rows: u16,
        term: &str,
    ) -> Result<RemoteShellHandle, RemoteError> {
        if !self.granted_permissions().contains(PermissionsMask::SHELL) {
            return Err(RemoteError::PermissionDenied(
                "Remote Shell permission is not granted".to_string(),
            ));
        }
        let sid = self.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel(CLIENT_STREAM_CHANNEL_CAP);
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

    pub async fn upload_bytes(
        &self,
        filename: &str,
        data: &[u8],
        overwrite_policy: OverwritePolicy,
    ) -> Result<String, RemoteError> {
        let sid = self.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel(CLIENT_STREAM_CHANNEL_CAP);
        if let Ok(mut g) = self.xfer_routes.lock() {
            g.insert(sid, tx);
        }

        let res = async {
            let expected_sha256 = compute_bytes_sha256_hex(data);
            let offer_payload = serde_json::to_vec(&UploadOfferWire {
                filename: filename.to_string(),
                total_bytes: data.len() as u64,
                expected_sha256: expected_sha256.clone(),
                overwrite_policy,
            })?;
            self.writer
                .send_p0(RawFrame {
                    channel: Channel::FileTransfer,
                    msg_type: xfer_msg::UPLOAD_OFFER,
                    stream_id: sid,
                    payload: offer_payload,
                })
                .await?;

            let resp = tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .map_err(|_| {
                    RemoteError::Io("Timed out waiting for upload offer reply".to_string())
                })?
                .ok_or_else(|| {
                    RemoteError::Io("Connection closed during upload offer".to_string())
                })?;

            if resp.msg_type == xfer_msg::ERROR {
                return Err(parse_xfer_error(&resp.payload));
            }
            if resp.msg_type != xfer_msg::UPLOAD_READY {
                return Err(RemoteError::ProtocolViolation(
                    "Unexpected upload offer response".to_string(),
                ));
            }
            let _ready: UploadReadyWire = serde_json::from_slice(&resp.payload)?;

            for chunk in data.chunks(FILE_CHUNK_SIZE) {
                self.writer
                    .send_bulk_p2(RawFrame {
                        channel: Channel::FileTransfer,
                        msg_type: xfer_msg::CHUNK,
                        stream_id: sid,
                        payload: chunk.to_vec(),
                    })
                    .await?;
            }

            self.writer
                .send_bulk_p2(RawFrame {
                    channel: Channel::FileTransfer,
                    msg_type: xfer_msg::UPLOAD_FINISH,
                    stream_id: sid,
                    payload: Vec::new(),
                })
                .await?;

            let done_frame = tokio::time::timeout(Duration::from_secs(30), rx.recv())
                .await
                .map_err(|_| RemoteError::Io("Timed out finalizing upload".to_string()))?
                .ok_or_else(|| {
                    RemoteError::Io("Connection closed finalizing upload".to_string())
                })?;

            if done_frame.msg_type == xfer_msg::ERROR {
                return Err(parse_xfer_error(&done_frame.payload));
            }
            if done_frame.msg_type != xfer_msg::UPLOAD_DONE {
                return Err(RemoteError::ProtocolViolation(
                    "Expected UPLOAD_DONE confirmation".to_string(),
                ));
            }
            let done: UploadDoneWire = serde_json::from_slice(&done_frame.payload)?;
            if !done.sha256.eq_ignore_ascii_case(&expected_sha256) {
                return Err(RemoteError::ProtocolViolation(
                    "Remote SHA-256 receipt mismatch".to_string(),
                ));
            }
            Ok(done.saved_filename)
        }
        .await;

        if let Ok(mut g) = self.xfer_routes.lock() {
            g.remove(&sid);
        }
        res
    }

    pub async fn download_bytes(&self, relative_path: &str) -> Result<Vec<u8>, RemoteError> {
        let sid = self.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel(CLIENT_STREAM_CHANNEL_CAP);
        if let Ok(mut g) = self.xfer_routes.lock() {
            g.insert(sid, tx);
        }

        let res = async {
            let req_payload = serde_json::to_vec(&DownloadReqWire {
                relative_path: relative_path.to_string(),
            })?;
            self.writer
                .send_p0(RawFrame {
                    channel: Channel::FileTransfer,
                    msg_type: xfer_msg::DOWNLOAD_REQ,
                    stream_id: sid,
                    payload: req_payload,
                })
                .await?;

            let meta_frame = tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .map_err(|_| {
                    RemoteError::Io("Timed out waiting for download metadata".to_string())
                })?
                .ok_or_else(|| RemoteError::Io("Connection closed during download".to_string()))?;

            if meta_frame.msg_type == xfer_msg::ERROR {
                return Err(parse_xfer_error(&meta_frame.payload));
            }
            if meta_frame.msg_type != xfer_msg::DOWNLOAD_META {
                return Err(RemoteError::ProtocolViolation(
                    "Expected DOWNLOAD_META header".to_string(),
                ));
            }
            let meta: DownloadMetaWire = serde_json::from_slice(&meta_frame.payload)?;
            if meta.total_bytes > MAX_TRANSFER_FILE_BYTES
                || meta.total_bytes > MAX_IN_MEMORY_DOWNLOAD_BYTES
            {
                return Err(RemoteError::SafetyViolation(format!(
                    "Remote download size ({}) exceeds safe memory buffer cap ({} B)",
                    meta.total_bytes, MAX_IN_MEMORY_DOWNLOAD_BYTES
                )));
            }
            let mut out = Vec::with_capacity(meta.total_bytes.min(16 * 1024 * 1024) as usize);

            loop {
                let frame = tokio::time::timeout(Duration::from_secs(30), rx.recv())
                    .await
                    .map_err(|_| RemoteError::Io("Timed out receiving download chunk".to_string()))?
                    .ok_or_else(|| RemoteError::Io("Connection closed mid-download".to_string()))?;

                match frame.msg_type {
                    xfer_msg::CHUNK => {
                        if (out.len() + frame.payload.len()) as u64 > meta.total_bytes {
                            return Err(RemoteError::ProtocolViolation(
                                "Download exceeded declared total_bytes".to_string(),
                            ));
                        }
                        out.extend_from_slice(&frame.payload);
                    }
                    xfer_msg::DOWNLOAD_EOF => break,
                    xfer_msg::ERROR => return Err(parse_xfer_error(&frame.payload)),
                    _ => {}
                }
            }

            if (out.len() as u64) != meta.total_bytes {
                return Err(RemoteError::ProtocolViolation(
                    "Truncated file download".to_string(),
                ));
            }
            let actual_sha = compute_bytes_sha256_hex(&out);
            if !actual_sha.eq_ignore_ascii_case(&meta.sha256) {
                return Err(RemoteError::ProtocolViolation(
                    "Downloaded file failed SHA-256 verification".to_string(),
                ));
            }
            Ok(out)
        }
        .await;

        if let Ok(mut g) = self.xfer_routes.lock() {
            g.remove(&sid);
        }
        res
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

fn parse_input_or_clipboard_error(payload: &[u8]) -> RemoteError {
    let Ok(wire) = serde_json::from_slice::<InputErrorWire>(payload) else {
        return RemoteError::Io("Remote input/clipboard operation failed".to_string());
    };
    match wire.kind.as_str() {
        "permission_denied" => RemoteError::PermissionDenied(wire.message),
        "unsupported_backend" => RemoteError::UnsupportedBackend(wire.message),
        "session_locked" => RemoteError::SessionLocked(wire.message),
        "protocol_violation" => RemoteError::ProtocolViolation(wire.message),
        _ => RemoteError::Io(wire.message),
    }
}

fn parse_video_error(payload: &[u8]) -> RemoteError {
    let Ok(wire) = serde_json::from_slice::<DesktopStreamErrorWire>(payload) else {
        return RemoteError::Io("Remote desktop stream failed".to_string());
    };
    match wire.kind.as_str() {
        "permission_denied" => RemoteError::PermissionDenied(wire.message),
        "unsupported_backend" => RemoteError::UnsupportedBackend(wire.message),
        "session_busy" => RemoteError::SessionBusy(wire.message),
        "session_locked" => RemoteError::SessionLocked(wire.message),
        _ => RemoteError::Io(wire.message),
    }
}

fn parse_xfer_error(payload: &[u8]) -> RemoteError {
    let Ok(wire) = serde_json::from_slice::<TransferErrorWire>(payload) else {
        return RemoteError::Io("Remote file transfer failed".to_string());
    };
    match wire.kind.as_str() {
        "permission_denied" => RemoteError::PermissionDenied(wire.message),
        "safety" => RemoteError::SafetyViolation(wire.message),
        "not_found" => RemoteError::NotFound(wire.message),
        _ => RemoteError::Io(wire.message),
    }
}
