// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::dirty_tiles_android::{
    AndroidDirtyTilesCompositor, DirtyBounds, CODEC_DIRTY_TILES, CODEC_OPENH264,
};
use crate::vt_screen::VtScreen;
use remote_core::backup::{export_bdrkey, import_bdrkey};
use remote_core::config::KnownHostRecord;
use remote_core::error::RemoteError;
use remote_core::fs_safe::{open_dir_nofollow, validate_single_filename};
use remote_core::identity::{extract_and_verify_cert_spki_hex, DeviceIdentity};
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
    xfer_msg, DownloadMetaWire, DownloadReqWire, OverwritePolicy, TransferErrorWire,
    UploadDoneWire, UploadOfferWire, UploadReadyWire, FILE_CHUNK_SIZE, MAX_TRANSFER_FILE_BYTES,
};
use remote_core::transport::{build_pinned_client_config, ALPN_PAIR, ALPN_SESSION};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;
use tokio::net::{lookup_host, TcpStream};
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::TlsConnector;

const STREAM_CHANNEL_CAP: usize = 256;
const VIDEO_STREAM_CHANNEL_CAP: usize = 16;
const VIDEO_QUEUE_CAP: usize = 32;
const DEFAULT_SCROLLBACK_LINES: usize = 2_000;

type RouteMap = Arc<Mutex<HashMap<u16, mpsc::Sender<RawFrame>>>>;
type ReplyMap = Arc<Mutex<HashMap<u16, oneshot::Sender<RawFrame>>>>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PairPreview {
    pub host_device_id: String,
    pub host_name: String,
    pub host_spki_sha256: String,
    pub sas_6char: String,
    pub granted_permissions_bits: u32,
}

#[derive(Debug, Clone)]
pub struct ShellSnapshot {
    pub cols: u16,
    pub rows: u16,
    pub scrollback_len: usize,
    pub shell_alive: bool,
    pub packed_cells: Vec<i32>,
}

#[derive(Debug, Clone)]
pub struct RawVideoPacket {
    pub codec_id: u8,
    pub is_keyframe: bool,
    pub width: u32,
    pub height: u32,
    pub wire_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoalescedDirtyFrame {
    pub width: u32,
    pub height: u32,
    pub dirty: DirtyBounds,
    pub is_keyframe: bool,
}

struct VideoQueueSync {
    queue: VecDeque<RawVideoPacket>,
    closed: bool,
}

struct ActiveShellState {
    stream_id: u16,
    vt: Arc<Mutex<VtScreen>>,
    alive: Arc<AtomicBool>,
    reader_task: JoinHandle<()>,
}

struct ActiveVideoState {
    stream_id: u16,
    codec_id: u8,
    width: u32,
    height: u32,
    sync: Arc<(Mutex<VideoQueueSync>, Condvar)>,
    reader_task: JoinHandle<()>,
}

struct AndroidSessionEntry {
    host_device_id: String,
    connected_endpoint: String,
    permissions_bits: Arc<AtomicU32>,
    session_closed: Arc<AtomicBool>,
    xfer_cancelled: AtomicBool,
    writer: PriorityWriterHandle,
    writer_task: Mutex<Option<JoinHandle<Result<(), RemoteError>>>>,
    reader_task: JoinHandle<()>,
    shell_routes: RouteMap,
    xfer_routes: RouteMap,
    video_routes: RouteMap,
    input_replies: ReplyMap,
    shell_state: Mutex<Option<ActiveShellState>>,
    video_state: Mutex<Option<ActiveVideoState>>,
    compositor: Mutex<AndroidDirtyTilesCompositor>,
    next_stream_id: AtomicU16,
}

pub struct AndroidSessionManager {
    rt: Result<Runtime, String>,
    sessions: Mutex<HashMap<u64, Arc<AndroidSessionEntry>>>,
    next_handle: AtomicU64,
}

#[derive(Serialize)]
struct GeneratedIdentityJson {
    device_id: String,
    spki_sha256: String,
    pkcs8_hex: String,
}

#[derive(Serialize)]
struct ImportedBackupJson {
    device_id: String,
    spki_sha256: String,
    pkcs8_hex: String,
    known_hosts: Vec<KnownHostRecord>,
}

static GLOBAL_MANAGER: OnceLock<AndroidSessionManager> = OnceLock::new();

impl AndroidSessionManager {
    pub fn global() -> &'static Self {
        GLOBAL_MANAGER.get_or_init(|| {
            let built = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .thread_name("bdr-android-io")
                .build()
                .map_err(|e| format!("Failed building Tokio runtime: {e}"));
            Self {
                rt: built,
                sessions: Mutex::new(HashMap::new()),
                next_handle: AtomicU64::new(1),
            }
        })
    }

    fn runtime(&self) -> Result<&Runtime, RemoteError> {
        self.rt.as_ref().map_err(|msg| RemoteError::Io(msg.clone()))
    }

    fn get_entry(&self, handle: u64) -> Result<Arc<AndroidSessionEntry>, RemoteError> {
        let g = self
            .sessions
            .lock()
            .map_err(|_| RemoteError::Io("Session table lock poisoned".to_string()))?;
        let entry = g
            .get(&handle)
            .cloned()
            .ok_or_else(|| RemoteError::NotFound(format!("Session handle {handle} not active")))?;
        if entry.session_closed.load(Ordering::SeqCst) {
            return Err(RemoteError::Io("Remote session was closed".to_string()));
        }
        Ok(entry)
    }

    pub fn generate_identity_json() -> Result<String, RemoteError> {
        let id = DeviceIdentity::generate()?;
        let out = GeneratedIdentityJson {
            device_id: id.device_id().to_string(),
            spki_sha256: id.spki_sha256_hex().to_string(),
            pkcs8_hex: hex_encode(id.pkcs8_der()),
        };
        Ok(serde_json::to_string(&out)?)
    }

    pub fn export_bdrkey_json(
        pkcs8_hex: &str,
        known_hosts_json: &str,
        passphrase: &str,
    ) -> Result<Vec<u8>, RemoteError> {
        let der = hex_decode(pkcs8_hex)?;
        let id = DeviceIdentity::from_pkcs8_der(&der)?;
        let hosts: Vec<KnownHostRecord> = if known_hosts_json.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(known_hosts_json)?
        };
        export_bdrkey(&id, &hosts, passphrase)
    }

    pub fn import_bdrkey_json(blob: &[u8], passphrase: &str) -> Result<String, RemoteError> {
        let bundle = import_bdrkey(blob, passphrase)?;
        let out = ImportedBackupJson {
            device_id: bundle.identity.device_id().to_string(),
            spki_sha256: bundle.identity.spki_sha256_hex().to_string(),
            pkcs8_hex: hex_encode(bundle.identity.pkcs8_der()),
            known_hosts: bundle.known_hosts,
        };
        Ok(serde_json::to_string(&out)?)
    }

    pub fn pair_begin(
        &self,
        endpoint: &str,
        pkcs8_der: &[u8],
        client_name: &str,
        pairing_code: &str,
    ) -> Result<PairPreview, RemoteError> {
        let client_id = DeviceIdentity::from_pkcs8_der(pkcs8_der)?;
        let ep = endpoint.trim().to_string();
        let name = client_name.trim().to_string();
        let code = pairing_code.trim().to_string();
        self.runtime()?
            .block_on(async move { pair_begin_async(&ep, &client_id, &name, &code).await })
    }

    pub fn connect_endpoints(
        &self,
        endpoints: &[String],
        pkcs8_der: &[u8],
        expected_host_spki: &str,
        per_attempt_timeout_ms: u64,
    ) -> Result<u64, RemoteError> {
        if endpoints.is_empty() {
            return Err(RemoteError::Config(
                "No remote host endpoints configured".to_string(),
            ));
        }
        let client_id = DeviceIdentity::from_pkcs8_der(pkcs8_der)?;
        let expected_spki = expected_host_spki.trim().to_ascii_lowercase();
        let timeout_dur = Duration::from_millis(per_attempt_timeout_ms.clamp(250, 15_000));

        let entry = self.runtime()?.block_on(async move {
            let mut last_err: Option<RemoteError> = None;
            for raw_ep in endpoints {
                let ep = raw_ep.trim();
                if ep.is_empty() {
                    continue;
                }
                match tokio::time::timeout(
                    timeout_dur,
                    connect_single_endpoint_async(ep, &client_id, &expected_spki),
                )
                .await
                {
                    Ok(Ok(connected)) => return Ok(connected),
                    Ok(Err(err)) => {
                        last_err = Some(err);
                    }
                    Err(_) => {
                        last_err = Some(RemoteError::Io(format!(
                            "Endpoint '{ep}' timed out after {} ms",
                            timeout_dur.as_millis()
                        )));
                    }
                }
            }
            Err(last_err.unwrap_or_else(|| {
                RemoteError::Io("All configured host endpoints failed".to_string())
            }))
        })?;

        let handle = self.next_handle.fetch_add(1, Ordering::Relaxed);
        let mut g = self
            .sessions
            .lock()
            .map_err(|_| RemoteError::Io("Session table lock poisoned".to_string()))?;
        g.insert(handle, Arc::new(entry));
        Ok(handle)
    }

    pub fn connected_endpoint(&self, handle: u64) -> Result<String, RemoteError> {
        let entry = self.get_entry(handle)?;
        Ok(entry.connected_endpoint.clone())
    }

    pub fn is_session_alive(&self, handle: u64) -> bool {
        self.get_entry(handle).is_ok()
    }

    pub fn host_device_id(&self, handle: u64) -> Result<String, RemoteError> {
        let entry = self.get_entry(handle)?;
        Ok(entry.host_device_id.clone())
    }

    pub fn granted_permissions_bits(&self, handle: u64) -> Result<u32, RemoteError> {
        let entry = self.get_entry(handle)?;
        Ok(entry.permissions_bits.load(Ordering::SeqCst))
    }

    pub fn open_shell(&self, handle: u64, cols: u16, rows: u16) -> Result<(), RemoteError> {
        let entry = self.get_entry(handle)?;
        let perms =
            PermissionsMask::from_bits_truncate(entry.permissions_bits.load(Ordering::SeqCst));
        if !perms.contains(PermissionsMask::SHELL) {
            return Err(RemoteError::PermissionDenied(
                "Remote Shell permission is not granted on host".to_string(),
            ));
        }

        // If a shell is already open on this session, resize and reuse it cleanly
        if let Ok(guard) = entry.shell_state.lock() {
            if let Some(existing) = guard.as_ref() {
                if existing.alive.load(Ordering::SeqCst) {
                    drop(guard);
                    return self.shell_resize(handle, cols, rows);
                }
            }
        }

        let sid = entry.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel(STREAM_CHANNEL_CAP);
        if let Ok(mut g) = entry.shell_routes.lock() {
            g.insert(sid, tx);
        }

        let c = cols.clamp(10, 400);
        let r = rows.clamp(4, 200);
        let writer = entry.writer.clone();
        let shell_routes = Arc::clone(&entry.shell_routes);

        let opened_res = self.runtime()?.block_on(async move {
            let payload = serde_json::to_vec(&PtyOpenRequest {
                cols: c,
                rows: r,
                term: "xterm-256color".to_string(),
            })?;
            writer
                .send_p0(RawFrame {
                    channel: Channel::ShellPty,
                    msg_type: pty_msg::OPEN,
                    stream_id: sid,
                    payload,
                })
                .await?;
            let first = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .map_err(|_| RemoteError::Io("Timed out waiting for PTY open".to_string()))?
                .ok_or_else(|| RemoteError::Io("Connection closed opening PTY".to_string()))?;
            if first.msg_type != pty_msg::OPENED {
                return Err(RemoteError::ProtocolViolation(format!(
                    "Expected PTY OPENED frame, got 0x{:02x}",
                    first.msg_type
                )));
            }
            let _opened: PtyOpenedResponse = serde_json::from_slice(&first.payload)?;
            Ok::<mpsc::Receiver<RawFrame>, RemoteError>(rx)
        });

        let mut rx = match opened_res {
            Ok(rx) => rx,
            Err(e) => {
                if let Ok(mut g) = shell_routes.lock() {
                    g.remove(&sid);
                }
                return Err(e);
            }
        };

        let vt = Arc::new(Mutex::new(VtScreen::new(c, r, DEFAULT_SCROLLBACK_LINES)));
        let alive = Arc::new(AtomicBool::new(true));
        let vt_rd = Arc::clone(&vt);
        let alive_rd = Arc::clone(&alive);
        let routes_rd = Arc::clone(&entry.shell_routes);

        let reader_task = self.runtime()?.spawn(async move {
            while let Some(frame) = rx.recv().await {
                match frame.msg_type {
                    pty_msg::DATA => {
                        if let Ok(mut screen) = vt_rd.lock() {
                            screen.feed_bytes(&frame.payload);
                        }
                    }
                    pty_msg::EXIT | pty_msg::CLOSE => break,
                    _ => {}
                }
            }
            alive_rd.store(false, Ordering::SeqCst);
            if let Ok(mut g) = routes_rd.lock() {
                g.remove(&sid);
            }
        });

        let mut guard = entry
            .shell_state
            .lock()
            .map_err(|_| RemoteError::Io("Shell state lock poisoned".to_string()))?;
        if let Some(old) = guard.replace(ActiveShellState {
            stream_id: sid,
            vt,
            alive,
            reader_task,
        }) {
            old.reader_task.abort();
        }
        Ok(())
    }

    pub fn shell_write(&self, handle: u64, data: &[u8]) -> Result<(), RemoteError> {
        let entry = self.get_entry(handle)?;
        let sid = {
            let g = entry
                .shell_state
                .lock()
                .map_err(|_| RemoteError::Io("Shell state lock poisoned".to_string()))?;
            g.as_ref()
                .map(|s| s.stream_id)
                .ok_or_else(|| RemoteError::NotFound("No active shell stream".to_string()))?
        };
        let writer = entry.writer.clone();
        let bytes = data.to_vec();
        self.runtime()?.block_on(async move {
            for slice in bytes.chunks(16 * 1024) {
                writer
                    .send_p0(RawFrame {
                        channel: Channel::ShellPty,
                        msg_type: pty_msg::DATA,
                        stream_id: sid,
                        payload: slice.to_vec(),
                    })
                    .await?;
            }
            Ok(())
        })
    }

    pub fn shell_special_key(
        &self,
        handle: u64,
        key: &str,
        ctrl: bool,
        alt: bool,
    ) -> Result<(), RemoteError> {
        let seq = VtScreen::encode_special_key(key, ctrl, alt);
        self.shell_write(handle, &seq)
    }

    pub fn shell_resize(&self, handle: u64, cols: u16, rows: u16) -> Result<(), RemoteError> {
        let entry = self.get_entry(handle)?;
        let c = cols.clamp(10, 400);
        let r = rows.clamp(4, 200);
        let sid = {
            let g = entry
                .shell_state
                .lock()
                .map_err(|_| RemoteError::Io("Shell state lock poisoned".to_string()))?;
            let st = g
                .as_ref()
                .ok_or_else(|| RemoteError::NotFound("No active shell stream".to_string()))?;
            if let Ok(mut screen) = st.vt.lock() {
                screen.resize(c, r);
            }
            st.stream_id
        };
        let mut payload = Vec::with_capacity(4);
        payload.extend_from_slice(&c.to_be_bytes());
        payload.extend_from_slice(&r.to_be_bytes());
        let writer = entry.writer.clone();
        self.runtime()?.block_on(async move {
            writer
                .send_p0(RawFrame {
                    channel: Channel::ShellPty,
                    msg_type: pty_msg::RESIZE,
                    stream_id: sid,
                    payload,
                })
                .await
        })
    }

    pub fn shell_snapshot(
        &self,
        handle: u64,
        scroll_offset: usize,
    ) -> Result<ShellSnapshot, RemoteError> {
        let entry = self.get_entry(handle)?;
        let g = entry
            .shell_state
            .lock()
            .map_err(|_| RemoteError::Io("Shell state lock poisoned".to_string()))?;
        let st = g
            .as_ref()
            .ok_or_else(|| RemoteError::NotFound("No active shell stream".to_string()))?;
        let screen = st
            .vt
            .lock()
            .map_err(|_| RemoteError::Io("VtScreen lock poisoned".to_string()))?;
        let (cols, rows) = screen.dimensions();
        Ok(ShellSnapshot {
            cols,
            rows,
            scrollback_len: screen.scrollback_len(),
            shell_alive: st.alive.load(Ordering::SeqCst),
            packed_cells: screen.pack_visible_cells(scroll_offset),
        })
    }

    pub fn start_desktop_stream(
        &self,
        handle: u64,
        codec_id: u8,
        target_fps: u8,
        scale_percent: u8,
    ) -> Result<(u32, u32, u8), RemoteError> {
        if codec_id != CODEC_DIRTY_TILES && codec_id != CODEC_OPENH264 {
            return Err(RemoteError::Config(format!(
                "Unsupported video codec id {codec_id}"
            )));
        }
        let _ = self.stop_desktop_stream(handle);

        let entry = self.get_entry(handle)?;
        let sid = entry.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel(VIDEO_STREAM_CHANNEL_CAP);
        if let Ok(mut g) = entry.video_routes.lock() {
            g.insert(sid, tx);
        }

        let writer = entry.writer.clone();
        let fps = target_fps.clamp(5, 60);
        let scale = scale_percent.clamp(25, 100);
        let start_res = self.runtime()?.block_on(async move {
            let start_payload = serde_json::to_vec(&DesktopStreamStartWire {
                codec_id,
                target_fps: fps,
                scale_percent: scale,
            })?;
            writer
                .send_p0(RawFrame {
                    channel: Channel::DesktopVideo,
                    msg_type: video_msg::START,
                    stream_id: sid,
                    payload: start_payload,
                })
                .await?;
            let first = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .map_err(|_| {
                    RemoteError::Io("Timed out waiting for Desktop Mode stream".to_string())
                })?
                .ok_or_else(|| {
                    RemoteError::Io("Connection closed starting Desktop Mode".to_string())
                })?;
            if first.msg_type == video_msg::ERROR {
                return Err(parse_video_error(&first.payload));
            }
            if first.msg_type != video_msg::STARTED {
                return Err(RemoteError::ProtocolViolation(format!(
                    "Expected DesktopVideo STARTED frame, got 0x{:02x}",
                    first.msg_type
                )));
            }
            let started: DesktopStreamStartedWire = serde_json::from_slice(&first.payload)?;
            Ok::<(DesktopStreamStartedWire, mpsc::Receiver<RawFrame>), RemoteError>((started, rx))
        });

        let (started, mut rx) = match start_res {
            Ok(pair) => pair,
            Err(e) => {
                if let Ok(mut g) = entry.video_routes.lock() {
                    g.remove(&sid);
                }
                return Err(e);
            }
        };

        if let Ok(mut comp) = entry.compositor.lock() {
            *comp = AndroidDirtyTilesCompositor::new();
        }

        let sync: Arc<(Mutex<VideoQueueSync>, Condvar)> = Arc::new((
            Mutex::new(VideoQueueSync {
                queue: VecDeque::with_capacity(VIDEO_QUEUE_CAP),
                closed: false,
            }),
            Condvar::new(),
        ));
        let sync_rd = Arc::clone(&sync);
        let routes_rd = Arc::clone(&entry.video_routes);

        let reader_task = self.runtime()?.spawn(async move {
            while let Some(frame) = rx.recv().await {
                match frame.msg_type {
                    video_msg::FRAME => {
                        if frame.payload.len() < 8 {
                            continue;
                        }
                        let pkt_codec = frame.payload[0];
                        let is_keyframe = frame.payload[1] != 0;
                        let width =
                            u32::from(u16::from_be_bytes([frame.payload[2], frame.payload[3]]));
                        let height =
                            u32::from(u16::from_be_bytes([frame.payload[4], frame.payload[5]]));
                        if width == 0 || height == 0 || width > 4096 || height > 4096 {
                            continue;
                        }
                        let pkt = RawVideoPacket {
                            codec_id: pkt_codec,
                            is_keyframe,
                            width,
                            height,
                            wire_bytes: frame.payload,
                        };
                        if let Ok(mut g) = sync_rd.0.lock() {
                            if is_keyframe {
                                g.queue.clear();
                            } else if (pkt_codec == CODEC_OPENH264 && g.queue.len() >= 8)
                                || g.queue.len() >= VIDEO_QUEUE_CAP
                            {
                                g.queue.pop_front();
                            }
                            g.queue.push_back(pkt);
                            sync_rd.1.notify_all();
                        }
                    }
                    video_msg::STOP | video_msg::ERROR => break,
                    _ => {}
                }
            }
            if let Ok(mut g) = sync_rd.0.lock() {
                g.closed = true;
                sync_rd.1.notify_all();
            }
            if let Ok(mut g) = routes_rd.lock() {
                g.remove(&sid);
            }
        });

        let mut vg = entry
            .video_state
            .lock()
            .map_err(|_| RemoteError::Io("Video state lock poisoned".to_string()))?;
        *vg = Some(ActiveVideoState {
            stream_id: sid,
            codec_id: started.codec_id,
            width: started.width,
            height: started.height,
            sync,
            reader_task,
        });
        Ok((started.width, started.height, started.codec_id))
    }

    pub fn stop_desktop_stream(&self, handle: u64) -> Result<(), RemoteError> {
        let entry = self.get_entry(handle)?;
        let old = {
            let mut vg = entry
                .video_state
                .lock()
                .map_err(|_| RemoteError::Io("Video state lock poisoned".to_string()))?;
            vg.take()
        };
        if let Some(st) = old {
            if let Ok(mut g) = st.sync.0.lock() {
                g.closed = true;
                st.sync.1.notify_all();
            }
            st.reader_task.abort();
            if let Ok(mut g) = entry.video_routes.lock() {
                g.remove(&st.stream_id);
            }
            let writer = entry.writer.clone();
            let sid = st.stream_id;
            let _ = self.runtime()?.block_on(async move {
                writer
                    .send_p0(RawFrame {
                        channel: Channel::DesktopVideo,
                        msg_type: video_msg::STOP,
                        stream_id: sid,
                        payload: Vec::new(),
                    })
                    .await
            });
        }
        Ok(())
    }

    pub fn wait_for_desktop_packet(
        &self,
        handle: u64,
        timeout_ms: u64,
    ) -> Result<bool, RemoteError> {
        let entry = self.get_entry(handle)?;
        let sync = {
            let vg = entry
                .video_state
                .lock()
                .map_err(|_| RemoteError::Io("Video state lock poisoned".to_string()))?;
            let Some(st) = vg.as_ref() else {
                return Ok(false);
            };
            Arc::clone(&st.sync)
        };
        let guard = sync
            .0
            .lock()
            .map_err(|_| RemoteError::Io("Video queue lock poisoned".to_string()))?;
        if !guard.queue.is_empty() {
            return Ok(true);
        }
        if guard.closed || timeout_ms == 0 {
            return Ok(false);
        }
        let (guard_after, _) = sync
            .1
            .wait_timeout(guard, Duration::from_millis(timeout_ms.min(250)))
            .map_err(|_| RemoteError::Io("Video Condvar wait poisoned".to_string()))?;
        Ok(!guard_after.queue.is_empty())
    }

    pub fn poll_desktop_packet(&self, handle: u64) -> Result<Option<RawVideoPacket>, RemoteError> {
        let entry = self.get_entry(handle)?;
        let vg = entry
            .video_state
            .lock()
            .map_err(|_| RemoteError::Io("Video state lock poisoned".to_string()))?;
        let Some(st) = vg.as_ref() else {
            return Ok(None);
        };
        let _ = (st.codec_id, st.width, st.height);
        let mut g = st
            .sync
            .0
            .lock()
            .map_err(|_| RemoteError::Io("Video queue lock poisoned".to_string()))?;
        Ok(g.queue.pop_front())
    }

    /// Waits up to `wait_ms` for at least one packet, drains & coalesces ALL pending `DirtyTiles`
    /// delta packets into `compositor` in one lock pass (`0` stale queued frames!), and invokes
    /// `blit_cb(rgba, width, height, dirty_bounds)` without cloning the multi-megabyte canvas.
    pub fn poll_coalesced_dirty_tiles<F, B>(
        &self,
        handle: u64,
        wait_ms: u64,
        mut jpeg_cb: F,
        blit_cb: B,
    ) -> Result<Option<CoalescedDirtyFrame>, RemoteError>
    where
        F: FnMut(&[u8], u32, u32) -> Result<Vec<u8>, RemoteError>,
        B: FnOnce(&[u8], u32, u32, DirtyBounds) -> Result<(), RemoteError>,
    {
        let entry = self.get_entry(handle)?;
        let sync = {
            let vg = entry
                .video_state
                .lock()
                .map_err(|_| RemoteError::Io("Video state lock poisoned".to_string()))?;
            let Some(st) = vg.as_ref() else {
                return Ok(None);
            };
            Arc::clone(&st.sync)
        };

        let batch: Vec<RawVideoPacket> = {
            let mut g = sync
                .0
                .lock()
                .map_err(|_| RemoteError::Io("Video queue lock poisoned".to_string()))?;
            if g.queue.is_empty() && !g.closed && wait_ms > 0 {
                let (waited, _) = sync
                    .1
                    .wait_timeout(g, Duration::from_millis(wait_ms.min(250)))
                    .map_err(|_| RemoteError::Io("Video Condvar wait poisoned".to_string()))?;
                g = waited;
            }
            let mut out = Vec::with_capacity(g.queue.len());
            while let Some(front) = g.queue.front() {
                if front.codec_id != CODEC_DIRTY_TILES {
                    break;
                }
                if let Some(pkt) = g.queue.pop_front() {
                    out.push(pkt);
                }
            }
            out
        };

        if batch.is_empty() {
            return Ok(None);
        }

        let mut comp = entry
            .compositor
            .lock()
            .map_err(|_| RemoteError::Io("DirtyTiles compositor lock poisoned".to_string()))?;
        let mut dirty_union = DirtyBounds::default();
        let mut any_kf = false;
        let mut final_w = 0u32;
        let mut final_h = 0u32;

        for pkt in &batch {
            let prev_dims = comp.dimensions();
            let (w, h, pkt_bounds) =
                comp.apply_wire_packet_bounds(&pkt.wire_bytes, &mut jpeg_cb)?;
            final_w = w;
            final_h = h;
            if pkt.is_keyframe || (prev_dims != (0, 0) && prev_dims != (w, h)) {
                any_kf = true;
                dirty_union = DirtyBounds {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                };
            } else {
                dirty_union = dirty_union.union(pkt_bounds);
            }
        }

        if !dirty_union.is_empty() && final_w > 0 && final_h > 0 {
            blit_cb(comp.rgba_bytes(), final_w, final_h, dirty_union)?;
        }

        Ok(Some(CoalescedDirtyFrame {
            width: final_w,
            height: final_h,
            dirty: dirty_union,
            is_keyframe: any_kf,
        }))
    }

    pub fn compositor_dimensions(&self, handle: u64) -> Result<(u32, u32), RemoteError> {
        let entry = self.get_entry(handle)?;
        let comp = entry
            .compositor
            .lock()
            .map_err(|_| RemoteError::Io("DirtyTiles compositor lock poisoned".to_string()))?;
        Ok(comp.dimensions())
    }

    pub fn sync_current_canvas<B>(&self, handle: u64, blit_cb: B) -> Result<bool, RemoteError>
    where
        B: FnOnce(&[u8], u32, u32, DirtyBounds) -> Result<(), RemoteError>,
    {
        let entry = self.get_entry(handle)?;
        let comp = entry
            .compositor
            .lock()
            .map_err(|_| RemoteError::Io("DirtyTiles compositor lock poisoned".to_string()))?;
        let (w, h) = comp.dimensions();
        if w == 0 || h == 0 || comp.rgba_bytes().is_empty() {
            return Ok(false);
        }
        let full = DirtyBounds {
            x: 0,
            y: 0,
            width: w,
            height: h,
        };
        blit_cb(comp.rgba_bytes(), w, h, full)?;
        Ok(true)
    }

    pub fn composite_dirty_tiles_rgba<F>(
        &self,
        handle: u64,
        packet: &RawVideoPacket,
        jpeg_cb: F,
    ) -> Result<Vec<u8>, RemoteError>
    where
        F: FnMut(&[u8], u32, u32) -> Result<Vec<u8>, RemoteError>,
    {
        let entry = self.get_entry(handle)?;
        let mut comp = entry
            .compositor
            .lock()
            .map_err(|_| RemoteError::Io("DirtyTiles compositor lock poisoned".to_string()))?;
        comp.apply_wire_packet(&packet.wire_bytes, jpeg_cb)?;
        Ok(comp.rgba_bytes().to_vec())
    }

    pub fn send_input_event(&self, handle: u64, event: &InputEvent) -> Result<(), RemoteError> {
        let entry = self.get_entry(handle)?;
        let perms =
            PermissionsMask::from_bits_truncate(entry.permissions_bits.load(Ordering::SeqCst));
        if !perms.contains(PermissionsMask::DESKTOP_INPUT) {
            return Err(RemoteError::PermissionDenied(
                "Remote Desktop Input permission is not granted".to_string(),
            ));
        }
        let payload = serde_json::to_vec(event)?;
        let writer = entry.writer.clone();
        self.runtime()?.block_on(async move {
            writer
                .send_p0(RawFrame {
                    channel: Channel::DesktopInput,
                    msg_type: input_msg::EVENT_FIRE,
                    stream_id: 0,
                    payload,
                })
                .await
        })
    }

    pub fn send_input_json(&self, handle: u64, json_event: &str) -> Result<(), RemoteError> {
        let ev: InputEvent = serde_json::from_str(json_event)?;
        self.send_input_event(handle, &ev)
    }

    pub fn send_clipboard_utf8(&self, handle: u64, text: &str) -> Result<(), RemoteError> {
        if text.len() > MAX_CLIPBOARD_UTF8_BYTES {
            return Err(RemoteError::ProtocolViolation(format!(
                "Clipboard text exceeds {} B limit",
                MAX_CLIPBOARD_UTF8_BYTES
            )));
        }
        let entry = self.get_entry(handle)?;
        let sid = entry.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut g) = entry.input_replies.lock() {
            g.insert(sid, tx);
        }
        let payload = serde_json::to_vec(&ClipboardPayload {
            text: text.to_string(),
        })?;
        let writer = entry.writer.clone();
        let replies = Arc::clone(&entry.input_replies);
        self.runtime()?.block_on(async move {
            if let Err(e) = writer
                .send_p0(RawFrame {
                    channel: Channel::Clipboard,
                    msg_type: clipboard_msg::PUSH,
                    stream_id: sid,
                    payload,
                })
                .await
            {
                if let Ok(mut g) = replies.lock() {
                    g.remove(&sid);
                }
                return Err(e);
            }
            let reply = tokio::time::timeout(Duration::from_secs(5), rx)
                .await
                .map_err(|_| {
                    if let Ok(mut g) = replies.lock() {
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
                Err(parse_input_error(&reply.payload))
            }
        })
    }

    pub fn cancel_active_transfer(&self, handle: u64) -> Result<(), RemoteError> {
        let entry = self.get_entry(handle)?;
        entry.xfer_cancelled.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn upload_fd(
        &self,
        handle: u64,
        owned_fd: i32,
        filename: &str,
        policy: OverwritePolicy,
        scratch_dir: &Path,
        progress: Option<&(dyn Fn(u64, u64) + Send + Sync)>,
    ) -> Result<String, RemoteError> {
        if owned_fd < 0 {
            return Err(RemoteError::Io(
                "Invalid negative upload file descriptor".to_string(),
            ));
        }
        let mut src_file = unsafe { File::from_raw_fd(owned_fd) };
        let _ = validate_single_filename(filename)?;

        let entry = self.get_entry(handle)?;
        entry.xfer_cancelled.store(false, Ordering::SeqCst);

        // Determine if owned_fd is a seekable regular file; otherwise spool to an unlinked 0600 temp file
        let (mut reader_file, total_bytes, expected_sha256) =
            prepare_seekable_hashed_upload(&mut src_file, scratch_dir, &entry.xfer_cancelled)?;
        drop(src_file);

        let sid = entry.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel(STREAM_CHANNEL_CAP);
        if let Ok(mut g) = entry.xfer_routes.lock() {
            g.insert(sid, tx);
        }

        let res = self.runtime()?.block_on(async {
            let offer_payload = serde_json::to_vec(&UploadOfferWire {
                filename: filename.to_string(),
                total_bytes,
                expected_sha256: expected_sha256.clone(),
                overwrite_policy: policy,
            })?;
            entry
                .writer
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

            let mut buf = vec![0u8; FILE_CHUNK_SIZE];
            let mut sent_bytes = 0u64;
            loop {
                if entry.xfer_cancelled.load(Ordering::SeqCst) {
                    let _ = entry
                        .writer
                        .send_p0(RawFrame {
                            channel: Channel::FileTransfer,
                            msg_type: xfer_msg::CANCEL,
                            stream_id: sid,
                            payload: Vec::new(),
                        })
                        .await;
                    return Err(RemoteError::Io("Upload cancelled by user".to_string()));
                }
                let n = reader_file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                entry
                    .writer
                    .send_bulk_p2(RawFrame {
                        channel: Channel::FileTransfer,
                        msg_type: xfer_msg::CHUNK,
                        stream_id: sid,
                        payload: buf[..n].to_vec(),
                    })
                    .await?;
                sent_bytes += n as u64;
                if let Some(cb) = progress {
                    cb(sent_bytes, total_bytes);
                }
            }

            if sent_bytes != total_bytes {
                return Err(RemoteError::Io(
                    "Local upload file changed size mid-transfer".to_string(),
                ));
            }

            entry
                .writer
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
        });

        if let Ok(mut g) = entry.xfer_routes.lock() {
            g.remove(&sid);
        }
        res
    }

    pub fn download_fd(
        &self,
        handle: u64,
        remote_rel_path: &str,
        owned_fd: i32,
        progress: Option<&(dyn Fn(u64, u64) + Send + Sync)>,
    ) -> Result<u64, RemoteError> {
        if owned_fd < 0 {
            return Err(RemoteError::Io(
                "Invalid negative download file descriptor".to_string(),
            ));
        }
        let mut out_file = unsafe { File::from_raw_fd(owned_fd) };
        let entry = self.get_entry(handle)?;
        entry.xfer_cancelled.store(false, Ordering::SeqCst);

        let sid = entry.next_stream_id.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel(STREAM_CHANNEL_CAP);
        if let Ok(mut g) = entry.xfer_routes.lock() {
            g.insert(sid, tx);
        }

        let res = self.runtime()?.block_on(async {
            let req_payload = serde_json::to_vec(&DownloadReqWire {
                relative_path: remote_rel_path.to_string(),
            })?;
            entry
                .writer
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
            if meta.total_bytes > MAX_TRANSFER_FILE_BYTES {
                return Err(RemoteError::SafetyViolation(format!(
                    "Remote file size ({}) exceeds 1 GiB transfer cap",
                    meta.total_bytes
                )));
            }

            let _ = unsafe { libc::ftruncate(out_file.as_raw_fd(), 0) };
            let _ = out_file.seek(SeekFrom::Start(0));

            let mut hasher = Sha256::new();
            let mut written_bytes = 0u64;

            loop {
                if entry.xfer_cancelled.load(Ordering::SeqCst) {
                    let _ = entry
                        .writer
                        .send_p0(RawFrame {
                            channel: Channel::FileTransfer,
                            msg_type: xfer_msg::CANCEL,
                            stream_id: sid,
                            payload: Vec::new(),
                        })
                        .await;
                    return Err(RemoteError::Io("Download cancelled by user".to_string()));
                }

                let frame = tokio::time::timeout(Duration::from_secs(30), rx.recv())
                    .await
                    .map_err(|_| RemoteError::Io("Timed out receiving download chunk".to_string()))?
                    .ok_or_else(|| RemoteError::Io("Connection closed mid-download".to_string()))?;

                match frame.msg_type {
                    xfer_msg::CHUNK => {
                        let next_total = written_bytes.saturating_add(frame.payload.len() as u64);
                        if next_total > meta.total_bytes {
                            return Err(RemoteError::ProtocolViolation(
                                "Download exceeded declared total_bytes".to_string(),
                            ));
                        }
                        out_file.write_all(&frame.payload)?;
                        hasher.update(&frame.payload);
                        written_bytes = next_total;
                        if let Some(cb) = progress {
                            cb(written_bytes, meta.total_bytes);
                        }
                    }
                    xfer_msg::DOWNLOAD_EOF => break,
                    xfer_msg::ERROR => return Err(parse_xfer_error(&frame.payload)),
                    _ => {}
                }
            }

            if written_bytes != meta.total_bytes {
                return Err(RemoteError::ProtocolViolation(
                    "Truncated file download".to_string(),
                ));
            }
            let actual_sha = hex_encode(&hasher.finalize());
            if !actual_sha.eq_ignore_ascii_case(&meta.sha256) {
                return Err(RemoteError::ProtocolViolation(
                    "Downloaded file failed SHA-256 verification".to_string(),
                ));
            }
            out_file.sync_all()?;
            Ok(written_bytes)
        });

        if let Ok(mut g) = entry.xfer_routes.lock() {
            g.remove(&sid);
        }
        if res.is_err() {
            let _ = unsafe { libc::ftruncate(out_file.as_raw_fd(), 0) };
            let _ = out_file.seek(SeekFrom::Start(0));
            let _ = out_file.sync_all();
        }
        res
    }

    pub fn disconnect(&self, handle: u64) {
        let removed = self
            .sessions
            .lock()
            .ok()
            .and_then(|mut g| g.remove(&handle));
        let Some(entry) = removed else {
            return;
        };
        entry.session_closed.store(true, Ordering::SeqCst);
        entry.xfer_cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut sg) = entry.shell_state.lock() {
            if let Some(st) = sg.take() {
                st.reader_task.abort();
            }
        }
        if let Ok(mut vg) = entry.video_state.lock() {
            if let Some(st) = vg.take() {
                if let Ok(mut g) = st.sync.0.lock() {
                    g.closed = true;
                    st.sync.1.notify_all();
                }
                st.reader_task.abort();
            }
        }
        let writer = entry.writer.clone();
        let wt = entry.writer_task.lock().ok().and_then(|mut g| g.take());
        entry.reader_task.abort();
        if let Ok(rt) = self.runtime() {
            rt.spawn(async move {
                if let Ok(bye) = RawFrame::control_json(&ControlMessage::Goodbye) {
                    let _ =
                        tokio::time::timeout(Duration::from_millis(50), writer.send_p0(bye)).await;
                }
                drop(writer);
                if let Some(jh) = wt {
                    let _ = tokio::time::timeout(Duration::from_millis(100), jh).await;
                }
            });
        }
    }
}

fn prepare_seekable_hashed_upload(
    src_file: &mut File,
    scratch_dir: &Path,
    cancelled: &AtomicBool,
) -> Result<(File, u64, String), RemoteError> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let is_regular = unsafe { libc::fstat(src_file.as_raw_fd(), &mut st) } == 0
        && (st.st_mode & libc::S_IFMT) == libc::S_IFREG;
    let can_seek =
        is_regular && unsafe { libc::lseek(src_file.as_raw_fd(), 0, libc::SEEK_SET) } == 0;

    if can_seek {
        let duped = unsafe { libc::dup(src_file.as_raw_fd()) };
        if duped < 0 {
            return Err(RemoteError::Io(format!(
                "dup failed on upload fd: {}",
                std::io::Error::last_os_error()
            )));
        }
        let mut seek_file = unsafe { File::from_raw_fd(duped) };
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let mut buf = vec![0u8; FILE_CHUNK_SIZE];
        loop {
            if cancelled.load(Ordering::SeqCst) {
                return Err(RemoteError::Io("Upload cancelled".to_string()));
            }
            let n = seek_file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > MAX_TRANSFER_FILE_BYTES {
                return Err(RemoteError::SafetyViolation(
                    "Upload file exceeds 1 GiB transfer cap".to_string(),
                ));
            }
            hasher.update(&buf[..n]);
        }
        seek_file.seek(SeekFrom::Start(0))?;
        return Ok((seek_file, total, hex_encode(&hasher.finalize())));
    }

    // Fallback for unseekable SAF pipes / virtual documents: anonymous unlinked 0600 spool file
    std::fs::create_dir_all(scratch_dir)?;
    let dir_file = open_dir_nofollow(scratch_dir)?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_name = format!(".bdr_upload_spool.{}.{nonce}", std::process::id());
    let c_tmp = validate_single_filename(&tmp_name)?;
    let tmp_fd = unsafe {
        libc::openat(
            dir_file.as_raw_fd(),
            c_tmp.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if tmp_fd < 0 {
        return Err(RemoteError::Io(format!(
            "Failed creating upload spool file: {}",
            std::io::Error::last_os_error()
        )));
    }
    // Unlink immediately so zero temp file remains on flash even on crash
    let _ = unsafe { libc::unlinkat(dir_file.as_raw_fd(), c_tmp.as_ptr(), 0) };
    let mut spool = unsafe { File::from_raw_fd(tmp_fd) };

    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buf = vec![0u8; FILE_CHUNK_SIZE];
    loop {
        if cancelled.load(Ordering::SeqCst) {
            return Err(RemoteError::Io("Upload cancelled".to_string()));
        }
        let n = src_file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_TRANSFER_FILE_BYTES {
            return Err(RemoteError::SafetyViolation(
                "Upload stream exceeds 1 GiB transfer cap".to_string(),
            ));
        }
        spool.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
    }
    spool.seek(SeekFrom::Start(0))?;
    Ok((spool, total, hex_encode(&hasher.finalize())))
}

async fn resolve_first_addr(endpoint: &str) -> Result<SocketAddr, RemoteError> {
    if let Ok(direct) = endpoint.parse::<SocketAddr>() {
        return Ok(direct);
    }
    let mut addrs = lookup_host(endpoint)
        .await
        .map_err(|e| RemoteError::Config(format!("Cannot resolve endpoint '{endpoint}': {e}")))?;
    addrs.next().ok_or_else(|| {
        RemoteError::Config(format!("Endpoint '{endpoint}' resolved to 0 addresses"))
    })
}

async fn pair_begin_async(
    endpoint: &str,
    client_identity: &DeviceIdentity,
    client_name: &str,
    pairing_code: &str,
) -> Result<PairPreview, RemoteError> {
    let mut tls_stream = tokio::time::timeout(Duration::from_secs(6), async {
        let addr = resolve_first_addr(endpoint).await?;
        let client_cfg = build_pinned_client_config(client_identity, None, ALPN_PAIR)?;
        let connector = TlsConnector::from(client_cfg);
        let tcp = TcpStream::connect(addr).await?;
        let _ = tcp.set_nodelay(true);
        let server_name = ServerName::try_from("banyux.remote.local")
            .map_err(|e| RemoteError::Tls(format!("Invalid SNI name: {e}")))?;
        let tls = connector.connect(server_name, tcp).await?;
        Ok::<_, RemoteError>(tls)
    })
    .await
    .map_err(|_| RemoteError::Io(format!("Timed out connecting to '{endpoint}'")))??;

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
        client_os: "android".to_string(),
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
        .map_err(|_| RemoteError::Io("Timed out waiting for host pairing approval".to_string()))?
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
                    "Host failed mutual TLS-exporter pairing proof verification".to_string(),
                ));
            }
            Ok(PairPreview {
                host_device_id,
                host_name,
                host_spki_sha256: host_spki_hex,
                sas_6char,
                granted_permissions_bits,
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

async fn connect_single_endpoint_async(
    endpoint: &str,
    client_identity: &DeviceIdentity,
    expected_host_spki_hex: &str,
) -> Result<AndroidSessionEntry, RemoteError> {
    let addr = resolve_first_addr(endpoint).await?;
    let client_cfg =
        build_pinned_client_config(client_identity, Some(expected_host_spki_hex), ALPN_SESSION)?;
    let connector = TlsConnector::from(client_cfg);
    let tcp = TcpStream::connect(addr).await?;
    let _ = tcp.set_nodelay(true);
    let server_name = ServerName::try_from("banyux.remote.local")
        .map_err(|e| RemoteError::Tls(format!("Invalid SNI name: {e}")))?;
    let tls_stream = connector.connect(server_name, tcp).await?;

    let (mut rd, wr) = tokio::io::split(tls_stream);
    let ready_frame = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut rd))
        .await
        .map_err(|_| RemoteError::AuthenticationFailed("Session handshake timed out".to_string()))?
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
    let session_closed = Arc::new(AtomicBool::new(false));
    let shell_routes: RouteMap = Arc::new(Mutex::new(HashMap::new()));
    let xfer_routes: RouteMap = Arc::new(Mutex::new(HashMap::new()));
    let video_routes: RouteMap = Arc::new(Mutex::new(HashMap::new()));
    let input_replies: ReplyMap = Arc::new(Mutex::new(HashMap::new()));

    let perms_rd = Arc::clone(&permissions_bits);
    let closed_rd = Arc::clone(&session_closed);
    let shell_rd = Arc::clone(&shell_routes);
    let xfer_rd = Arc::clone(&xfer_routes);
    let video_rd = Arc::clone(&video_routes);
    let input_rd = Arc::clone(&input_replies);
    let writer_pong = writer.clone();

    let reader_task = tokio::spawn(async move {
        while let Ok(Some(frame)) = read_frame(&mut rd).await {
            match frame.channel {
                Channel::Control => {
                    let Ok(msg) = serde_json::from_slice::<ControlMessage>(&frame.payload) else {
                        continue;
                    };
                    match msg {
                        ControlMessage::Ping { nonce } => {
                            if let Ok(pong) =
                                RawFrame::control_json(&ControlMessage::Pong { nonce })
                            {
                                let _ = writer_pong.send_p0(pong).await;
                            }
                        }
                        ControlMessage::PermissionsUpdated {
                            permissions_bits: new_bits,
                        } => {
                            perms_rd.store(new_bits, Ordering::SeqCst);
                        }
                        ControlMessage::Revoked { .. } | ControlMessage::Goodbye => {
                            break;
                        }
                        _ => {}
                    }
                }
                Channel::ShellPty => {
                    let sender = shell_rd
                        .lock()
                        .ok()
                        .and_then(|g| g.get(&frame.stream_id).cloned());
                    if let Some(tx) = sender {
                        let _ = tx.send(frame).await;
                    }
                }
                Channel::FileTransfer => {
                    let sender = xfer_rd
                        .lock()
                        .ok()
                        .and_then(|g| g.get(&frame.stream_id).cloned());
                    if let Some(tx) = sender {
                        let _ = tx.send(frame).await;
                    }
                }
                Channel::DesktopVideo => {
                    let sender = video_rd
                        .lock()
                        .ok()
                        .and_then(|g| g.get(&frame.stream_id).cloned());
                    if let Some(tx) = sender {
                        let _ = tx.try_send(frame);
                    }
                }
                Channel::DesktopInput | Channel::Clipboard => {
                    if let Ok(mut g) = input_rd.lock() {
                        if let Some(tx) = g.remove(&frame.stream_id) {
                            let _ = tx.send(frame);
                        }
                    }
                }
            }
        }
        closed_rd.store(true, Ordering::SeqCst);
        if let Ok(mut g) = shell_rd.lock() {
            g.clear();
        }
        if let Ok(mut g) = xfer_rd.lock() {
            g.clear();
        }
        if let Ok(mut g) = video_rd.lock() {
            g.clear();
        }
        if let Ok(mut g) = input_rd.lock() {
            g.clear();
        }
    });

    Ok(AndroidSessionEntry {
        host_device_id,
        connected_endpoint: endpoint.to_string(),
        permissions_bits,
        session_closed,
        xfer_cancelled: AtomicBool::new(false),
        writer,
        writer_task: Mutex::new(Some(writer_task)),
        reader_task,
        shell_routes,
        xfer_routes,
        video_routes,
        input_replies,
        shell_state: Mutex::new(None),
        video_state: Mutex::new(None),
        compositor: Mutex::new(AndroidDirtyTilesCompositor::new()),
        next_stream_id: AtomicU16::new(1),
    })
}

fn parse_input_error(payload: &[u8]) -> RemoteError {
    let Ok(wire) = serde_json::from_slice::<InputErrorWire>(payload) else {
        return RemoteError::Io("Remote input/clipboard operation failed".to_string());
    };
    match wire.kind.as_str() {
        "permission_denied" => RemoteError::PermissionDenied(wire.message),
        "unsupported_backend" => RemoteError::UnsupportedBackend(wire.message),
        "session_locked" => RemoteError::SessionLocked(wire.message),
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

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn hex_decode(hex: &str) -> Result<Vec<u8>, RemoteError> {
    let clean = hex.trim();
    if clean.is_empty() || clean.len() % 2 != 0 {
        return Err(RemoteError::Config("Malformed hex string".to_string()));
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    for i in 0..(clean.len() / 2) {
        let b = u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16)
            .map_err(|_| RemoteError::Config("Invalid hex digit".to_string()))?;
        out.push(b);
    }
    Ok(out)
}
