// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::probe::{DesktopCapabilities, DisplayServer};
use crate::x11_capture::X11CaptureBackend;
use remote_core::error::RemoteError;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DamageRect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub damage_rects: Vec<DamageRect>,
    pub is_full_frame: bool,
}

#[derive(Debug)]
pub struct CapturedFrameRef<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
    pub damage_rects: Vec<DamageRect>,
    pub is_full_frame: bool,
}

pub trait DesktopCaptureBackend: Send {
    fn dimensions(&self) -> (u32, u32);
    fn capture_next_dirty(&mut self) -> Result<Option<CapturedFrame>, RemoteError>;
    fn capture_next_dirty_borrowed(
        &mut self,
    ) -> Result<Option<CapturedFrameRef<'_>>, RemoteError> {
        self.capture_next_dirty_borrowed_with_full(false)
    }
    fn capture_next_dirty_borrowed_with_full(
        &mut self,
        force_full: bool,
    ) -> Result<Option<CapturedFrameRef<'_>>, RemoteError>;
}

pub fn open_capture_backend_for_caps(
    caps: &DesktopCapabilities,
) -> Result<Box<dyn DesktopCaptureBackend>, RemoteError> {
    match caps.display_server {
        DisplayServer::X11 if caps.capture_supported => {
            let backend = X11CaptureBackend::open_default()?;
            Ok(Box::new(backend))
        }
        DisplayServer::Wayland => Err(RemoteError::UnsupportedBackend(caps.backend_note.clone())),
        _ => Err(RemoteError::UnsupportedBackend(caps.backend_note.clone())),
    }
}

pub struct AdaptiveStreamGovernor {
    target_fps: u8,
    current_fps: u8,
    scale_percent: u8,
}

impl AdaptiveStreamGovernor {
    pub fn new(target_fps: u8, scale_percent: u8) -> Self {
        let clamped_fps = target_fps.clamp(5, 30);
        let clamped_scale = match scale_percent {
            0..=62 => 50,
            63..=87 => 75,
            _ => 100,
        };
        Self {
            target_fps: clamped_fps,
            current_fps: clamped_fps,
            scale_percent: clamped_scale,
        }
    }

    pub fn frame_interval(&self) -> Duration {
        Duration::from_millis((1000 / u64::from(self.current_fps.max(1))).max(33))
    }

    pub fn scale_percent(&self) -> u8 {
        self.scale_percent
    }

    pub fn observe_encode_cycle(&mut self, started: Instant, dropped_backpressure: bool) {
        self.observe_frame_cycle(started, dropped_backpressure, false);
    }

    pub fn observe_frame_cycle(
        &mut self,
        started: Instant,
        dropped_backpressure: bool,
        is_keyframe: bool,
    ) {
        if is_keyframe && !dropped_backpressure {
            return;
        }
        let budget = self.frame_interval();
        if dropped_backpressure || started.elapsed() > budget.saturating_mul(2) {
            self.current_fps = (self.current_fps.saturating_sub(2)).max(8);
        } else if self.current_fps < self.target_fps {
            self.current_fps = (self.current_fps + 2).min(self.target_fps);
        }
    }
}
