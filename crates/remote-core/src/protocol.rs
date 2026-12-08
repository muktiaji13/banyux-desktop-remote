// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::RemoteError;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, Notify};
use tokio::task::JoinHandle;

pub const MAX_PAYLOAD_LEN: u32 = 2 * 1024 * 1024; // 2 MiB strict frame limit
pub const FRAME_HEADER_LEN: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Channel {
    Control = 0x01,
    ShellPty = 0x02,
    FileTransfer = 0x03,
    DesktopInput = 0x04,
    DesktopVideo = 0x05,
    Clipboard = 0x06,
}

impl Channel {
    pub fn from_u8(v: u8) -> Result<Self, RemoteError> {
        match v {
            0x01 => Ok(Self::Control),
            0x02 => Ok(Self::ShellPty),
            0x03 => Ok(Self::FileTransfer),
            0x04 => Ok(Self::DesktopInput),
            0x05 => Ok(Self::DesktopVideo),
            0x06 => Ok(Self::Clipboard),
            other => Err(RemoteError::ProtocolViolation(format!(
                "Unknown frame channel 0x{other:02x}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFrame {
    pub channel: Channel,
    pub msg_type: u8,
    pub stream_id: u16,
    pub payload: Vec<u8>,
}

impl RawFrame {
    pub fn control_json(msg: &ControlMessage) -> Result<Self, RemoteError> {
        let payload = serde_json::to_vec(msg)?;
        Ok(Self {
            channel: Channel::Control,
            msg_type: 0x01,
            stream_id: 0,
            payload,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlMessage {
    SessionReady {
        protocol_version: u8,
        host_device_id: String,
        permissions_bits: u32,
    },
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
    },
    DesktopProbe {
        req_id: u64,
    },
    DesktopProbeResult {
        req_id: u64,
        allowed: bool,
        message: String,
    },
    PermissionsUpdated {
        permissions_bits: u32,
    },
    Error {
        code: String,
        message: String,
    },
    Revoked {
        reason: String,
    },
    Goodbye,
}

pub mod pty_msg {
    pub const OPEN: u8 = 0x01;
    pub const OPENED: u8 = 0x02;
    pub const DATA: u8 = 0x03;
    pub const RESIZE: u8 = 0x04;
    pub const EXIT: u8 = 0x05;
    pub const CLOSE: u8 = 0x06;
}

pub mod video_msg {
    pub const START: u8 = 0x01;
    pub const STARTED: u8 = 0x02;
    pub const FRAME: u8 = 0x03;
    pub const STOP: u8 = 0x04;
    pub const ERROR: u8 = 0x05;
}

pub mod input_msg {
    pub const EVENT_FIRE: u8 = 0x01;
    pub const EVENT_SYNC: u8 = 0x02;
    pub const ACK: u8 = 0x03;
    pub const ERROR: u8 = 0x04;
}

pub mod clipboard_msg {
    pub const PUSH: u8 = 0x01;
    pub const ACK: u8 = 0x02;
    pub const ERROR: u8 = 0x03;
}

pub const MAX_CLIPBOARD_UTF8_BYTES: usize = 256 * 1024;
pub const MAX_TYPE_TEXT_BYTES: usize = 4096;
pub const MAX_KEY_TAP_MODIFIERS: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum InputEvent {
    Move {
        x_norm: u16,
        y_norm: u16,
        monitor: u8,
    },
    Button {
        button: u8,
        pressed: bool,
    },
    Scroll {
        dx: i16,
        dy: i16,
    },
    Key {
        keysym: u32,
        pressed: bool,
    },
    KeyTap {
        keysym: u32,
        #[serde(default)]
        modifiers: Vec<u32>,
    },
    TypeText {
        text: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InputErrorWire {
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClipboardPayload {
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopStreamStartWire {
    pub codec_id: u8,
    pub target_fps: u8,
    pub scale_percent: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopStreamStartedWire {
    pub width: u32,
    pub height: u32,
    pub codec_id: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopStreamErrorWire {
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PtyOpenRequest {
    pub cols: u16,
    pub rows: u16,
    pub term: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PtyOpenedResponse {
    pub pid: u32,
}

pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<RawFrame>, RemoteError> {
    let mut first = [0u8; 1];
    match reader.read(&mut first).await {
        Ok(0) => return Ok(None),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(RemoteError::Io(e.to_string())),
    }

    let mut rest = [0u8; FRAME_HEADER_LEN - 1];
    reader.read_exact(&mut rest).await.map_err(|e| {
        RemoteError::ProtocolViolation(format!("Truncated 8-byte frame header: {e}"))
    })?;

    let channel = Channel::from_u8(first[0])?;
    let msg_type = rest[0];
    let stream_id = u16::from_be_bytes([rest[1], rest[2]]);
    let payload_len = u32::from_be_bytes([rest[3], rest[4], rest[5], rest[6]]);

    if payload_len > MAX_PAYLOAD_LEN {
        return Err(RemoteError::ProtocolViolation(format!(
            "Frame payload length {payload_len} exceeds MAX_PAYLOAD_LEN ({MAX_PAYLOAD_LEN})"
        )));
    }

    let mut payload = vec![0u8; payload_len as usize];
    if payload_len > 0 {
        reader
            .read_exact(&mut payload)
            .await
            .map_err(|e| RemoteError::ProtocolViolation(format!("Truncated frame payload: {e}")))?;
    }

    Ok(Some(RawFrame {
        channel,
        msg_type,
        stream_id,
        payload,
    }))
}

pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &RawFrame,
) -> Result<(), RemoteError> {
    if frame.payload.len() > (MAX_PAYLOAD_LEN as usize) {
        return Err(RemoteError::ProtocolViolation(format!(
            "Outbound frame size {} exceeds MAX_PAYLOAD_LEN",
            frame.payload.len()
        )));
    }
    let len_u32 = frame.payload.len() as u32;
    let sid = frame.stream_id.to_be_bytes();
    let len_be = len_u32.to_be_bytes();
    let header: [u8; FRAME_HEADER_LEN] = [
        frame.channel as u8,
        frame.msg_type,
        sid[0],
        sid[1],
        len_be[0],
        len_be[1],
        len_be[2],
        len_be[3],
    ];
    writer.write_all(&header).await?;
    if !frame.payload.is_empty() {
        writer.write_all(&frame.payload).await?;
    }
    writer.flush().await?;
    Ok(())
}

#[derive(Clone)]
pub struct PriorityWriterHandle {
    p0_tx: mpsc::Sender<RawFrame>,
    p1_video_slot: Arc<Mutex<Option<RawFrame>>>,
    p1_notify: Arc<Notify>,
    p2_bulk_tx: mpsc::Sender<RawFrame>,
}

impl PriorityWriterHandle {
    pub async fn send_p0(&self, frame: RawFrame) -> Result<(), RemoteError> {
        self.p0_tx
            .send(frame)
            .await
            .map_err(|_| RemoteError::Io("Connection writer closed".to_string()))
    }

    /// Enqueues a video frame in the bounded latest-frame slot; drops stale unsent frame under backpressure.
    pub fn send_video_p1_droppable(&self, frame: RawFrame) -> bool {
        let mut replaced = false;
        if let Ok(mut guard) = self.p1_video_slot.lock() {
            replaced = guard.is_some();
            *guard = Some(frame);
        }
        self.p1_notify.notify_one();
        !replaced
    }

    pub async fn send_bulk_p2(&self, frame: RawFrame) -> Result<(), RemoteError> {
        self.p2_bulk_tx
            .send(frame)
            .await
            .map_err(|_| RemoteError::Io("Connection writer closed".to_string()))
    }
}

pub fn spawn_priority_writer<W: AsyncWrite + Unpin + Send + 'static>(
    mut writer: W,
) -> (PriorityWriterHandle, JoinHandle<Result<(), RemoteError>>) {
    let (p0_tx, mut p0_rx) = mpsc::channel::<RawFrame>(128);
    let p1_video_slot: Arc<Mutex<Option<RawFrame>>> = Arc::new(Mutex::new(None));
    let p1_notify = Arc::new(Notify::new());
    let (p2_bulk_tx, mut p2_rx) = mpsc::channel::<RawFrame>(16);

    let handle = PriorityWriterHandle {
        p0_tx,
        p1_video_slot: Arc::clone(&p1_video_slot),
        p1_notify: Arc::clone(&p1_notify),
        p2_bulk_tx,
    };

    let task = tokio::spawn(async move {
        let mut p0_open = true;
        let mut p2_open = true;
        loop {
            while let Ok(f0) = p0_rx.try_recv() {
                write_frame(&mut writer, &f0).await?;
            }
            if let Some(v_frame) = p1_video_slot.lock().ok().and_then(|mut g| g.take()) {
                write_frame(&mut writer, &v_frame).await?;
                continue;
            }
            if !p0_open && !p2_open {
                break;
            }

            tokio::select! {
                biased;
                opt0 = p0_rx.recv(), if p0_open => {
                    match opt0 {
                        Some(f0) => write_frame(&mut writer, &f0).await?,
                        None => p0_open = false,
                    }
                }
                _ = p1_notify.notified() => {
                    if let Some(vf) = p1_video_slot.lock().ok().and_then(|mut g| g.take()) {
                        write_frame(&mut writer, &vf).await?;
                    }
                }
                opt2 = p2_rx.recv(), if p2_open => {
                    match opt2 {
                        Some(f2) => write_frame(&mut writer, &f2).await?,
                        None => p2_open = false,
                    }
                }
            }
        }
        Ok(())
    });

    (handle, task)
}
