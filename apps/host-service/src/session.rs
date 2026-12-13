// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::server::{DesktopLeaseGuard, DesktopLeaseManager};
use remote_backends::capture::{
    open_capture_backend_for_caps, AdaptiveStreamGovernor, DamageRect, DesktopCaptureBackend,
};
use remote_backends::codec::{create_encoder, CodecKind, FrameEncoder};
use remote_backends::probe::{fast_cached_session_lock_state, probe_desktop_session, LockState};
use remote_backends::pty::PtySession;
use remote_backends::x11_input::{evaluate_input_lock_gate, X11InputInjector};
use remote_core::config::HostConfig;
use remote_core::error::RemoteError;
use remote_core::permissions::PermissionsMask;
use remote_core::protocol::{
    clipboard_msg, input_msg, pty_msg, read_frame, spawn_priority_writer, video_msg, Channel,
    ClipboardPayload, ControlMessage, DesktopStreamErrorWire, DesktopStreamStartWire,
    DesktopStreamStartedWire, InputErrorWire, InputEvent, PriorityWriterHandle, PtyOpenRequest,
    PtyOpenedResponse, RawFrame, MAX_CLIPBOARD_UTF8_BYTES,
};
use remote_core::transfer::{
    xfer_msg, ActiveUploadSink, DownloadMetaWire, DownloadReqWire, TransferErrorWire,
    TransferSandbox, UploadDoneWire, UploadOfferWire, UploadReadyWire, FILE_CHUNK_SIZE,
};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

#[derive(Clone)]
pub struct SessionControlHandle {
    pub device_id: String,
    pub device_name: String,
    permissions_bits: Arc<AtomicU32>,
    revoked: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl SessionControlHandle {
    pub fn new(device_id: String, permissions_bits: Arc<AtomicU32>, notify: Arc<Notify>) -> Self {
        let device_name = device_id.clone();
        Self {
            device_id,
            device_name,
            permissions_bits,
            revoked: Arc::new(AtomicBool::new(false)),
            closed: Arc::new(AtomicBool::new(false)),
            notify,
        }
    }

    pub fn with_device_name(mut self, device_name: String) -> Self {
        self.device_name = device_name;
        self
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

struct ActiveDesktopStreamEntry {
    stop_flag: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
    _worker: JoinHandle<()>,
}

impl Drop for ActiveDesktopStreamEntry {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.stop_notify.notify_waiters();
    }
}

pub async fn handle_authenticated_session<S>(
    stream: S,
    host_device_id: String,
    host_cfg: HostConfig,
    control: SessionControlHandle,
) -> Result<(), RemoteError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    handle_authenticated_session_with_leases(
        stream,
        host_device_id,
        host_cfg,
        control,
        DesktopLeaseManager::new(),
    )
    .await
}

pub async fn handle_authenticated_session_with_leases<S>(
    stream: S,
    host_device_id: String,
    host_cfg: HostConfig,
    control: SessionControlHandle,
    desktop_leases: DesktopLeaseManager,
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
    let mut uploads: HashMap<u16, ActiveUploadSink> = HashMap::new();
    let mut downloads: HashMap<u16, Arc<AtomicBool>> = HashMap::new();
    let mut desktop_streams: HashMap<u16, ActiveDesktopStreamEntry> = HashMap::new();
    let mut input_injector: Option<X11InputInjector> = None;
    let mut last_clipboard_text = String::new();
    let mut sandbox_lazy: Option<TransferSandbox> = None;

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
                    if !cur_perms.contains(PermissionsMask::FILE_WRITE) {
                        uploads.clear();
                    }
                    if !cur_perms.contains(PermissionsMask::FILE_READ) {
                        cancel_all_downloads(&mut downloads);
                    }
                    if !cur_perms.contains(PermissionsMask::DESKTOP_VIEW) {
                        desktop_streams.clear();
                    }
                    if !cur_perms.contains(PermissionsMask::DESKTOP_INPUT) {
                        // Drop injector immediately so any depressed keys/buttons auto-release!
                        input_injector = None;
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
                    Channel::FileTransfer => {
                        if sandbox_lazy.is_none() {
                            match TransferSandbox::default_for_user(
                                host_cfg.receive_dir.clone(),
                                host_cfg.allowed_share_dirs.clone(),
                            ) {
                                Ok(sb) => sandbox_lazy = Some(sb),
                                Err(e) => {
                                    send_xfer_error(&writer, frame.stream_id, &e).await?;
                                    continue;
                                }
                            }
                        }
                        if let Some(sb) = sandbox_lazy.as_ref() {
                            handle_file_transfer_frame(
                                frame,
                                &control,
                                sb,
                                &writer,
                                &mut uploads,
                                &mut downloads,
                            )
                            .await?;
                        }
                    }
                    Channel::DesktopVideo => {
                        handle_desktop_video_frame(
                            frame,
                            &control,
                            &host_cfg,
                            &desktop_leases,
                            &writer,
                            &mut desktop_streams,
                        )
                        .await?;
                    }
                    Channel::DesktopInput => {
                        handle_desktop_input_frame(
                            frame,
                            &control,
                            &host_cfg,
                            &writer,
                            &mut input_injector,
                        )
                        .await?;
                    }
                    Channel::Clipboard => {
                        handle_clipboard_frame(
                            frame,
                            &control,
                            &writer,
                            &mut last_clipboard_text,
                        )
                        .await?;
                    }
                }
            }
        }
    }

    cancel_all_downloads(&mut downloads);
    drop(input_injector);
    desktop_streams.clear();
    uploads.clear();
    ptys.clear();
    drop(writer);
    let mut wt = writer_task;
    if tokio::time::timeout(std::time::Duration::from_millis(100), &mut wt)
        .await
        .is_err()
    {
        wt.abort();
    }
    Ok(())
}

fn cancel_all_downloads(downloads: &mut HashMap<u16, Arc<AtomicBool>>) {
    for (_, flag) in downloads.drain() {
        flag.store(true, Ordering::SeqCst);
    }
}

async fn send_input_error(
    writer: &PriorityWriterHandle,
    stream_id: u16,
    err: &RemoteError,
) -> Result<(), RemoteError> {
    let kind = match err {
        RemoteError::PermissionDenied(_) => "permission_denied",
        RemoteError::UnsupportedBackend(_) => "unsupported_backend",
        RemoteError::SessionLocked(_) => "session_locked",
        _ => "error",
    };
    let payload = serde_json::to_vec(&InputErrorWire {
        kind: kind.to_string(),
        message: err.to_string(),
    })?;
    writer
        .send_p0(RawFrame {
            channel: Channel::DesktopInput,
            msg_type: input_msg::ERROR,
            stream_id,
            payload,
        })
        .await
}

async fn handle_desktop_input_frame(
    frame: RawFrame,
    control: &SessionControlHandle,
    host_cfg: &HostConfig,
    writer: &PriorityWriterHandle,
    input_injector: &mut Option<X11InputInjector>,
) -> Result<(), RemoteError> {
    let sid = frame.stream_id;
    let want_reply = frame.msg_type == input_msg::EVENT_SYNC;
    if frame.msg_type != input_msg::EVENT_FIRE && !want_reply {
        return Ok(());
    }

    if !control
        .permissions()
        .contains(PermissionsMask::DESKTOP_INPUT)
    {
        *input_injector = None;
        if want_reply {
            return send_input_error(
                writer,
                sid,
                &RemoteError::PermissionDenied(
                    "Remote Desktop Input permission is not granted".to_string(),
                ),
            )
            .await;
        }
        return Ok(());
    }

    if let Err(lock_err) = evaluate_input_lock_gate(
        fast_cached_session_lock_state(),
        host_cfg.allow_desktop_when_locked,
    ) {
        *input_injector = None;
        if want_reply {
            return send_input_error(writer, sid, &lock_err).await;
        }
        return Ok(());
    }

    if input_injector.is_none() {
        match X11InputInjector::open_default() {
            Ok(inj) => *input_injector = Some(inj),
            Err(err) => {
                if want_reply {
                    return send_input_error(writer, sid, &err).await;
                }
                return Ok(());
            }
        }
    }

    let ev: InputEvent = serde_json::from_slice(&frame.payload)?;
    if let Some(inj) = input_injector.as_mut() {
        if let Err(err) = inj.inject(&ev) {
            if want_reply {
                return send_input_error(writer, sid, &err).await;
            }
            return Ok(());
        }
    }

    if want_reply {
        writer
            .send_p0(RawFrame {
                channel: Channel::DesktopInput,
                msg_type: input_msg::ACK,
                stream_id: sid,
                payload: Vec::new(),
            })
            .await?;
    }
    Ok(())
}

async fn handle_clipboard_frame(
    frame: RawFrame,
    control: &SessionControlHandle,
    writer: &PriorityWriterHandle,
    last_clipboard_text: &mut String,
) -> Result<(), RemoteError> {
    let sid = frame.stream_id;
    if frame.msg_type != clipboard_msg::PUSH {
        return Ok(());
    }

    if !control.permissions().contains(PermissionsMask::CLIPBOARD) {
        let payload = serde_json::to_vec(&InputErrorWire {
            kind: "permission_denied".to_string(),
            message: "Opt-in Clipboard permission is not granted".to_string(),
        })?;
        return writer
            .send_p0(RawFrame {
                channel: Channel::Clipboard,
                msg_type: clipboard_msg::ERROR,
                stream_id: sid,
                payload,
            })
            .await;
    }

    let clip: ClipboardPayload = serde_json::from_slice(&frame.payload)?;
    if clip.text.len() > MAX_CLIPBOARD_UTF8_BYTES {
        let payload = serde_json::to_vec(&InputErrorWire {
            kind: "protocol_violation".to_string(),
            message: format!(
                "Clipboard UTF-8 payload ({}) exceeds {} byte cap",
                clip.text.len(),
                MAX_CLIPBOARD_UTF8_BYTES
            ),
        })?;
        return writer
            .send_p0(RawFrame {
                channel: Channel::Clipboard,
                msg_type: clipboard_msg::ERROR,
                stream_id: sid,
                payload,
            })
            .await;
    }

    last_clipboard_text.clone_from(&clip.text);
    if std::env::var_os("DISPLAY").is_some() {
        let txt_for_x11 = clip.text;
        tokio::task::spawn_blocking(move || {
            use std::io::Write;
            use std::process::{Command, Stdio};
            let try_cmds: &[(&str, &[&str])] = &[
                ("xclip", &["-selection", "clipboard", "-in"]),
                ("xsel", &["--clipboard", "--input"]),
            ];
            for (bin, args) in try_cmds {
                if let Ok(mut child) = Command::new(bin)
                    .args(*args)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    if let Some(mut sin) = child.stdin.take() {
                        let _ = sin.write_all(txt_for_x11.as_bytes());
                    }
                    let _ = child.wait();
                    break;
                }
            }
        });
    }
    writer
        .send_p0(RawFrame {
            channel: Channel::Clipboard,
            msg_type: clipboard_msg::ACK,
            stream_id: sid,
            payload: Vec::new(),
        })
        .await
}

async fn send_video_error(
    writer: &PriorityWriterHandle,
    stream_id: u16,
    err: &RemoteError,
) -> Result<(), RemoteError> {
    let kind = match err {
        RemoteError::PermissionDenied(_) => "permission_denied",
        RemoteError::UnsupportedBackend(_) => "unsupported_backend",
        RemoteError::SessionBusy(_) => "session_busy",
        RemoteError::SessionLocked(_) => "session_locked",
        _ => "error",
    };
    let payload = serde_json::to_vec(&DesktopStreamErrorWire {
        kind: kind.to_string(),
        message: err.to_string(),
    })?;
    writer
        .send_p0(RawFrame {
            channel: Channel::DesktopVideo,
            msg_type: video_msg::ERROR,
            stream_id,
            payload,
        })
        .await
}

async fn handle_desktop_video_frame(
    frame: RawFrame,
    control: &SessionControlHandle,
    host_cfg: &HostConfig,
    desktop_leases: &DesktopLeaseManager,
    writer: &PriorityWriterHandle,
    desktop_streams: &mut HashMap<u16, ActiveDesktopStreamEntry>,
) -> Result<(), RemoteError> {
    let sid = frame.stream_id;
    match frame.msg_type {
        video_msg::START => {
            if !control
                .permissions()
                .contains(PermissionsMask::DESKTOP_VIEW)
            {
                return send_video_error(
                    writer,
                    sid,
                    &RemoteError::PermissionDenied(
                        "Remote Desktop View permission is not granted".to_string(),
                    ),
                )
                .await;
            }

            let req: DesktopStreamStartWire = serde_json::from_slice(&frame.payload)?;
            let codec = match CodecKind::from_u8(req.codec_id) {
                Ok(c) => c,
                Err(e) => return send_video_error(writer, sid, &e).await,
            };

            let caps = probe_desktop_session();
            match caps.lock_state {
                LockState::LockedOnSeparateGreeterVt => {
                    return send_video_error(
                        writer,
                        sid,
                        &RemoteError::SessionLocked(
                            "Host desktop is inactive on a separate display-manager greeter VT"
                                .to_string(),
                        ),
                    )
                    .await;
                }
                LockState::LockedSameVt if !host_cfg.allow_desktop_when_locked => {
                    return send_video_error(
                        writer,
                        sid,
                        &RemoteError::SessionLocked(
                            "Host desktop is locked and allow_desktop_when_locked is disabled"
                                .to_string(),
                        ),
                    )
                    .await;
                }
                _ => {}
            }

            // Replace any earlier stream on this connection before acquiring/preempting lease
            desktop_streams.clear();

            let lease = match desktop_leases
                .acquire_or_preempt_same_device(&control.device_id, &control.device_name)
            {
                Ok(l) => l,
                Err(e) => return send_video_error(writer, sid, &e).await,
            };

            let governor = AdaptiveStreamGovernor::new(req.target_fps, req.scale_percent);
            let scale_pct = governor.scale_percent();

            let open_res = tokio::task::spawn_blocking(move || {
                let capture = open_capture_backend_for_caps(&caps)?;
                let (raw_w, raw_h) = capture.dimensions();
                let (enc_w, enc_h) = scaled_dimensions(raw_w, raw_h, scale_pct);
                let encoder = create_encoder(codec, enc_w, enc_h, 78)?;
                Ok::<_, RemoteError>((capture, encoder, enc_w, enc_h))
            })
            .await
            .map_err(|e| RemoteError::Io(format!("Desktop capture init task failed: {e}")))?;

            let (capture, encoder, enc_w, enc_h) = match open_res {
                Ok(t) => t,
                Err(err) => {
                    drop(lease);
                    return send_video_error(writer, sid, &err).await;
                }
            };

            let started_payload = serde_json::to_vec(&DesktopStreamStartedWire {
                width: enc_w,
                height: enc_h,
                codec_id: codec as u8,
            })?;
            writer
                .send_p0(RawFrame {
                    channel: Channel::DesktopVideo,
                    msg_type: video_msg::STARTED,
                    stream_id: sid,
                    payload: started_payload,
                })
                .await?;

            let stop_flag = Arc::new(AtomicBool::new(false));
            let stop_notify = Arc::new(Notify::new());
            let worker = spawn_desktop_capture_worker(
                sid,
                capture,
                encoder,
                governor,
                lease,
                control.clone(),
                host_cfg.allow_desktop_when_locked,
                writer.clone(),
                Arc::clone(&stop_flag),
                Arc::clone(&stop_notify),
            );
            desktop_streams.insert(
                sid,
                ActiveDesktopStreamEntry {
                    stop_flag,
                    stop_notify,
                    _worker: worker,
                },
            );
        }
        video_msg::STOP => {
            desktop_streams.remove(&sid);
        }
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn spawn_desktop_capture_worker(
    stream_id: u16,
    mut capture: Box<dyn DesktopCaptureBackend>,
    mut encoder: Box<dyn FrameEncoder>,
    mut governor: AdaptiveStreamGovernor,
    lease: DesktopLeaseGuard,
    control: SessionControlHandle,
    allow_desktop_when_locked: bool,
    writer: PriorityWriterHandle,
    stop_flag: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
) -> JoinHandle<()> {
    let rt_handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let preempt_notify = lease.preempt_notify();
        let mut first_frame = true;
        let mut pending_resync_full = false;
        let mut scaled_buf: Vec<u8> = Vec::new();

        while !stop_flag.load(Ordering::SeqCst)
            && !lease.is_preempted()
            && !control.is_revoked()
            && !control.is_closed()
            && control
                .permissions()
                .contains(PermissionsMask::DESKTOP_VIEW)
            && evaluate_input_lock_gate(fast_cached_session_lock_state(), allow_desktop_when_locked)
                .is_ok()
        {
            let cycle_t0 = Instant::now();
            match capture.capture_next_dirty_borrowed_with_full(pending_resync_full) {
                Ok(Some(captured)) => {
                    let force_kf = first_frame || pending_resync_full || captured.is_full_frame;
                    let scale_pct = governor.scale_percent();
                    let (enc_w, enc_h, rgba_ref, rects) = if scale_pct == 100 {
                        (
                            captured.width,
                            captured.height,
                            captured.rgba,
                            captured.damage_rects,
                        )
                    } else {
                        let (dst_w, dst_h) =
                            scaled_dimensions(captured.width, captured.height, scale_pct);
                        let scaled_rects =
                            scale_damage_rects(&captured.damage_rects, dst_w, dst_h, scale_pct);
                        scale_rgba_dirty_into(
                            captured.rgba,
                            captured.width,
                            captured.height,
                            dst_w,
                            dst_h,
                            &scaled_rects,
                            force_kf,
                            &mut scaled_buf,
                        );
                        (dst_w, dst_h, scaled_buf.as_slice(), scaled_rects)
                    };

                    match encoder.encode_rgba(rgba_ref, enc_w, enc_h, &rects, force_kf) {
                        Ok(pkt) => {
                            first_frame = false;
                            let wire_bytes = pkt.to_wire_bytes();
                            let accepted_clean = writer.send_video_p1_droppable(RawFrame {
                                channel: Channel::DesktopVideo,
                                msg_type: video_msg::FRAME,
                                stream_id,
                                payload: wire_bytes,
                            });
                            // If p1_video_slot replaced an unsent delta frame under socket backpressure,
                            // force a full resync capture on the next cycle so no tile stays stale!
                            pending_resync_full = !accepted_clean;
                            governor.observe_frame_cycle(cycle_t0, !accepted_clean, force_kf);
                        }
                        Err(_) => break,
                    }
                }
                Ok(None) => {
                    // Static desktop: 0 bytes encoded, 0 bytes sent!
                }
                Err(_) => break,
            }

            let wait_dur = governor.frame_interval().saturating_sub(cycle_t0.elapsed());
            if !wait_dur.is_zero() {
                let should_stop = rt_handle.block_on(async {
                    tokio::select! {
                        biased;
                        _ = stop_notify.notified() => true,
                        _ = preempt_notify.notified() => true,
                        _ = tokio::time::sleep(wait_dur) => false,
                    }
                });
                if should_stop {
                    break;
                }
            }
        }
        // Explicit deterministic drop order: capture (XShm) -> encoder (OpenH264/TJ) -> lease
        drop(capture);
        drop(encoder);
        drop(lease);
    })
}

fn scaled_dimensions(w: u32, h: u32, scale_pct: u8) -> (u32, u32) {
    if scale_pct >= 100 {
        return (w, h);
    }
    let sw = ((w * u32::from(scale_pct)) / 100).max(2) & !1;
    let sh = ((h * u32::from(scale_pct)) / 100).max(2) & !1;
    (sw, sh)
}

#[allow(clippy::too_many_arguments)]
fn scale_rgba_dirty_into(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    scaled_rects: &[DamageRect],
    force_full: bool,
    dst: &mut Vec<u8>,
) {
    let needed = (dst_w * dst_h * 4) as usize;
    let resized = dst.len() != needed;
    if resized {
        dst.resize(needed, 0);
    }
    let full = [DamageRect {
        x: 0,
        y: 0,
        width: dst_w as u16,
        height: dst_h as u16,
    }];
    let regions = if force_full || resized || scaled_rects.is_empty() {
        &full[..]
    } else {
        scaled_rects
    };
    for r in regions {
        let x1 = u32::from(r.x).min(dst_w);
        let y1 = u32::from(r.y).min(dst_h);
        let x2 = x1.saturating_add(u32::from(r.width)).min(dst_w);
        let y2 = y1.saturating_add(u32::from(r.height)).min(dst_h);
        for dy in y1..y2 {
            let sy = ((dy * src_h) / dst_h).min(src_h.saturating_sub(1));
            for dx in x1..x2 {
                let sx = ((dx * src_w) / dst_w).min(src_w.saturating_sub(1));
                let s_off = ((sy * src_w + sx) * 4) as usize;
                let d_off = ((dy * dst_w + dx) * 4) as usize;
                dst[d_off..d_off + 4].copy_from_slice(&src[s_off..s_off + 4]);
            }
        }
    }
}

fn scale_damage_rects(
    rects: &[DamageRect],
    dst_w: u32,
    dst_h: u32,
    scale_pct: u8,
) -> Vec<DamageRect> {
    rects
        .iter()
        .map(|r| {
            let sx =
                ((u32::from(r.x) * u32::from(scale_pct)) / 100).min(dst_w.saturating_sub(1)) as u16;
            let sy =
                ((u32::from(r.y) * u32::from(scale_pct)) / 100).min(dst_h.saturating_sub(1)) as u16;
            let sw = (((u32::from(r.width) * u32::from(scale_pct)).div_ceil(100)) + 2)
                .clamp(1, dst_w.saturating_sub(u32::from(sx))) as u16;
            let sh = (((u32::from(r.height) * u32::from(scale_pct)).div_ceil(100)) + 2)
                .clamp(1, dst_h.saturating_sub(u32::from(sy))) as u16;
            DamageRect {
                x: sx,
                y: sy,
                width: sw,
                height: sh,
            }
        })
        .collect()
}

async fn send_xfer_error(
    writer: &PriorityWriterHandle,
    stream_id: u16,
    err: &RemoteError,
) -> Result<(), RemoteError> {
    let kind = match err {
        RemoteError::PermissionDenied(_) => "permission_denied",
        RemoteError::SafetyViolation(_) => "safety",
        RemoteError::NotFound(_) => "not_found",
        _ => "error",
    };
    let payload = serde_json::to_vec(&TransferErrorWire {
        kind: kind.to_string(),
        message: err.to_string(),
    })?;
    writer
        .send_p0(RawFrame {
            channel: Channel::FileTransfer,
            msg_type: xfer_msg::ERROR,
            stream_id,
            payload,
        })
        .await
}

const MAX_CONCURRENT_TRANSFERS: usize = 8;

async fn handle_file_transfer_frame(
    frame: RawFrame,
    control: &SessionControlHandle,
    sandbox: &TransferSandbox,
    writer: &PriorityWriterHandle,
    uploads: &mut HashMap<u16, ActiveUploadSink>,
    downloads: &mut HashMap<u16, Arc<AtomicBool>>,
) -> Result<(), RemoteError> {
    let perms = control.permissions();
    let sid = frame.stream_id;
    match frame.msg_type {
        xfer_msg::UPLOAD_OFFER => {
            if !perms.contains(PermissionsMask::FILE_WRITE) {
                return send_xfer_error(
                    writer,
                    sid,
                    &RemoteError::PermissionDenied("File Write permission not granted".to_string()),
                )
                .await;
            }
            if uploads.len() >= MAX_CONCURRENT_TRANSFERS {
                return send_xfer_error(
                    writer,
                    sid,
                    &RemoteError::SessionBusy("Too many concurrent uploads".to_string()),
                )
                .await;
            }
            let offer: UploadOfferWire = serde_json::from_slice(&frame.payload)?;
            match sandbox.begin_upload(
                sid,
                &offer.filename,
                offer.total_bytes,
                &offer.expected_sha256,
                offer.overwrite_policy,
            ) {
                Ok(sink) => {
                    let ready_payload = serde_json::to_vec(&UploadReadyWire {
                        target_filename: sink.target_filename().to_string(),
                    })?;
                    uploads.insert(sid, sink);
                    writer
                        .send_p0(RawFrame {
                            channel: Channel::FileTransfer,
                            msg_type: xfer_msg::UPLOAD_READY,
                            stream_id: sid,
                            payload: ready_payload,
                        })
                        .await?;
                }
                Err(err) => {
                    send_xfer_error(writer, sid, &err).await?;
                }
            }
        }
        xfer_msg::CHUNK => {
            if !perms.contains(PermissionsMask::FILE_WRITE) {
                uploads.remove(&sid);
                return send_xfer_error(
                    writer,
                    sid,
                    &RemoteError::PermissionDenied("File Write permission revoked".to_string()),
                )
                .await;
            }
            if let Some(sink) = uploads.get_mut(&sid) {
                if let Err(err) = sink.write_chunk(&frame.payload) {
                    uploads.remove(&sid);
                    send_xfer_error(writer, sid, &err).await?;
                }
            }
        }
        xfer_msg::UPLOAD_FINISH => {
            if let Some(sink) = uploads.remove(&sid) {
                match sink.finalize() {
                    Ok((saved_filename, sha256)) => {
                        let done_payload = serde_json::to_vec(&UploadDoneWire {
                            saved_filename,
                            sha256,
                        })?;
                        writer
                            .send_p0(RawFrame {
                                channel: Channel::FileTransfer,
                                msg_type: xfer_msg::UPLOAD_DONE,
                                stream_id: sid,
                                payload: done_payload,
                            })
                            .await?;
                    }
                    Err(err) => {
                        send_xfer_error(writer, sid, &err).await?;
                    }
                }
            }
        }
        xfer_msg::CANCEL => {
            uploads.remove(&sid);
            if let Some(flag) = downloads.remove(&sid) {
                flag.store(true, Ordering::SeqCst);
            }
        }
        xfer_msg::DOWNLOAD_REQ => {
            if !perms.contains(PermissionsMask::FILE_READ) {
                return send_xfer_error(
                    writer,
                    sid,
                    &RemoteError::PermissionDenied("File Read permission not granted".to_string()),
                )
                .await;
            }
            downloads.retain(|_, f| !f.load(Ordering::SeqCst));
            if downloads.len() >= MAX_CONCURRENT_TRANSFERS {
                return send_xfer_error(
                    writer,
                    sid,
                    &RemoteError::SessionBusy("Too many concurrent downloads".to_string()),
                )
                .await;
            }
            let req: DownloadReqWire = serde_json::from_slice(&frame.payload)?;
            let sb_clone = sandbox.clone();
            let rel_str = req.relative_path;
            let cancel_flag = Arc::new(AtomicBool::new(false));
            downloads.insert(sid, Arc::clone(&cancel_flag));

            let ctrl_bg = control.clone();
            let writer_bg = writer.clone();
            tokio::task::spawn_blocking(move || {
                let rt = tokio::runtime::Handle::current();
                let open_res = sb_clone.open_verified_download_source(Path::new(&rel_str));
                let (mut file, total_bytes, sha256, filename) = match open_res {
                    Ok(t) => t,
                    Err(err) => {
                        cancel_flag.store(true, Ordering::SeqCst);
                        let _ = rt.block_on(send_xfer_error(&writer_bg, sid, &err));
                        return;
                    }
                };
                if cancel_flag.load(Ordering::SeqCst)
                    || ctrl_bg.is_revoked()
                    || ctrl_bg.is_closed()
                    || !ctrl_bg.permissions().contains(PermissionsMask::FILE_READ)
                {
                    cancel_flag.store(true, Ordering::SeqCst);
                    return;
                }
                let Ok(meta_payload) = serde_json::to_vec(&DownloadMetaWire {
                    filename,
                    total_bytes,
                    sha256,
                }) else {
                    cancel_flag.store(true, Ordering::SeqCst);
                    return;
                };
                if rt
                    .block_on(writer_bg.send_p0(RawFrame {
                        channel: Channel::FileTransfer,
                        msg_type: xfer_msg::DOWNLOAD_META,
                        stream_id: sid,
                        payload: meta_payload,
                    }))
                    .is_err()
                {
                    cancel_flag.store(true, Ordering::SeqCst);
                    return;
                }

                let mut buf = vec![0u8; FILE_CHUNK_SIZE];
                loop {
                    if cancel_flag.load(Ordering::SeqCst)
                        || ctrl_bg.is_revoked()
                        || ctrl_bg.is_closed()
                        || !ctrl_bg.permissions().contains(PermissionsMask::FILE_READ)
                    {
                        let _ = rt.block_on(send_xfer_error(
                            &writer_bg,
                            sid,
                            &RemoteError::PermissionDenied(
                                "Download cancelled or File Read permission revoked".to_string(),
                            ),
                        ));
                        break;
                    }
                    match file.read(&mut buf) {
                        Ok(0) => {
                            let _ = rt.block_on(writer_bg.send_bulk_p2(RawFrame {
                                channel: Channel::FileTransfer,
                                msg_type: xfer_msg::DOWNLOAD_EOF,
                                stream_id: sid,
                                payload: Vec::new(),
                            }));
                            break;
                        }
                        Ok(n) => {
                            if rt
                                .block_on(writer_bg.send_bulk_p2(RawFrame {
                                    channel: Channel::FileTransfer,
                                    msg_type: xfer_msg::CHUNK,
                                    stream_id: sid,
                                    payload: buf[..n].to_vec(),
                                }))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                cancel_flag.store(true, Ordering::SeqCst);
            });
        }
        _ => {}
    }
    Ok(())
}

const MAX_CONCURRENT_PTYS: usize = 8;

async fn handle_pty_frame(
    frame: RawFrame,
    writer: &PriorityWriterHandle,
    ptys: &mut HashMap<u16, ActivePtyEntry>,
) -> Result<(), RemoteError> {
    let sid = frame.stream_id;
    match frame.msg_type {
        pty_msg::OPEN => {
            ptys.retain(|_, entry| !entry.reader_task.is_finished());
            if ptys.len() >= MAX_CONCURRENT_PTYS && !ptys.contains_key(&sid) {
                let _ = writer
                    .send_p0(RawFrame {
                        channel: Channel::ShellPty,
                        msg_type: pty_msg::EXIT,
                        stream_id: sid,
                        payload: (-1i32).to_be_bytes().to_vec(),
                    })
                    .await;
                return Ok(());
            }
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
            let mut exited = false;
            if let Some(entry) = ptys.get(&sid) {
                if entry.reader_task.is_finished()
                    || entry.pty.write_all(&frame.payload).await.is_err()
                {
                    exited = true;
                }
            }
            if exited {
                if let Some(mut entry) = ptys.remove(&sid) {
                    entry.pty.terminate_and_reap();
                }
            }
        }
        pty_msg::RESIZE => {
            if frame.payload.len() == 4 {
                let cols = u16::from_be_bytes([frame.payload[0], frame.payload[1]]);
                let rows = u16::from_be_bytes([frame.payload[2], frame.payload[3]]);
                let mut exited = false;
                if let Some(entry) = ptys.get(&sid) {
                    if entry.reader_task.is_finished() || entry.pty.resize(cols, rows).is_err() {
                        exited = true;
                    }
                }
                if exited {
                    if let Some(mut entry) = ptys.remove(&sid) {
                        entry.pty.terminate_and_reap();
                    }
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
