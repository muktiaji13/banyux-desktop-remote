// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::wayland_portal::probe_wayland_portal_summary;
use serde::{Deserialize, Serialize};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayServer {
    X11,
    Wayland,
    Headless,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockState {
    Unlocked,
    LockedSameVt,
    LockedOnSeparateGreeterVt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorGeometry {
    pub index: u8,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopCapabilities {
    pub display_server: DisplayServer,
    pub desktop_env: String,
    pub lock_state: LockState,
    pub capture_supported: bool,
    pub input_supported: bool,
    pub backend_note: String,
}

pub fn probe_desktop_session() -> DesktopCapabilities {
    let stype = std::env::var("XDG_SESSION_TYPE").ok();
    let disp = std::env::var("DISPLAY").ok();
    let wayland = std::env::var("WAYLAND_DISPLAY").ok();
    let de = std::env::var("XDG_CURRENT_DESKTOP")
        .or_else(|_| std::env::var("DESKTOP_SESSION"))
        .ok();
    let mut caps = probe_desktop_session_with_env(
        stype.as_deref(),
        disp.as_deref(),
        wayland.as_deref(),
        de.as_deref(),
    );
    caps.lock_state = cached_session_lock_state();
    caps
}

pub fn probe_desktop_session_with_env(
    xdg_session_type: Option<&str>,
    display_env: Option<&str>,
    wayland_display: Option<&str>,
    desktop_env: Option<&str>,
) -> DesktopCapabilities {
    let de_label = desktop_env
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Unknown")
        .to_string();

    let is_wayland = xdg_session_type
        .map(|s| s.eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
        || (wayland_display.is_some_and(|w| !w.trim().is_empty())
            && !xdg_session_type
                .map(|s| s.eq_ignore_ascii_case("x11"))
                .unwrap_or(false));

    if is_wayland {
        let portal_note = probe_wayland_portal_summary();
        return DesktopCapabilities {
            display_server: DisplayServer::Wayland,
            desktop_env: de_label,
            lock_state: LockState::Unlocked,
            capture_supported: false,
            input_supported: false,
            backend_note: format!(
                "Wayland session detected ({portal_note}). Desktop Mode requires an X11 session in v0.1; Shell Only and File Transfer remain fully available."
            ),
        };
    }

    if display_env.is_some_and(|d| !d.trim().is_empty()) {
        return DesktopCapabilities {
            display_server: DisplayServer::X11,
            desktop_env: de_label,
            lock_state: LockState::Unlocked,
            capture_supported: true,
            input_supported: true,
            backend_note: "X11 MIT-SHM + XDamage + XTest backend ready".to_string(),
        };
    }

    DesktopCapabilities {
        display_server: DisplayServer::Headless,
        desktop_env: de_label,
        lock_state: LockState::Unlocked,
        capture_supported: false,
        input_supported: false,
        backend_note: "No graphical DISPLAY or WAYLAND_DISPLAY active; Shell Only and File Transfer are available.".to_string(),
    }
}

fn encode_lock_state(st: LockState) -> u8 {
    match st {
        LockState::Unlocked => 1,
        LockState::LockedSameVt => 2,
        LockState::LockedOnSeparateGreeterVt => 3,
    }
}

fn decode_lock_state(raw: u8) -> Option<LockState> {
    match raw {
        1 => Some(LockState::Unlocked),
        2 => Some(LockState::LockedSameVt),
        3 => Some(LockState::LockedOnSeparateGreeterVt),
        _ => None,
    }
}

/// Non-blocking O(1) atomic lock-state check for hot input/capture loops.
/// Initializes once and refreshes asynchronously in a background thread every 1500 ms.
pub fn fast_cached_session_lock_state() -> LockState {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    static STATE: AtomicU8 = AtomicU8::new(0);
    static LAST_REFRESH_MS: AtomicU64 = AtomicU64::new(0);
    static REFRESHING: AtomicBool = AtomicBool::new(false);

    let epoch = EPOCH.get_or_init(Instant::now);
    let now_ms = epoch.elapsed().as_millis() as u64;

    if let Some(current) = decode_lock_state(STATE.load(Ordering::Acquire)) {
        let last_ms = LAST_REFRESH_MS.load(Ordering::Acquire);
        if now_ms.saturating_sub(last_ms) >= 1_500
            && REFRESHING
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        {
            let epoch_ref = *epoch;
            if std::thread::Builder::new()
                .name("bdr-lock-probe".to_string())
                .spawn(move || {
                    let fresh = query_loginctl_lock_state();
                    STATE.store(encode_lock_state(fresh), Ordering::Release);
                    LAST_REFRESH_MS.store(
                        epoch_ref.elapsed().as_millis() as u64,
                        Ordering::Release,
                    );
                    REFRESHING.store(false, Ordering::Release);
                })
                .is_err()
            {
                REFRESHING.store(false, Ordering::Release);
            }
        }
        return current;
    }

    let initial = query_loginctl_lock_state();
    STATE.store(encode_lock_state(initial), Ordering::Release);
    LAST_REFRESH_MS.store(epoch.elapsed().as_millis() as u64, Ordering::Release);
    initial
}

pub fn cached_session_lock_state() -> LockState {
    static CACHE: OnceLock<Mutex<Option<(Instant, LockState)>>> = OnceLock::new();
    let mtx = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = mtx.lock() {
        if let Some((ts, st)) = *guard {
            if ts.elapsed() < Duration::from_millis(500) {
                return st;
            }
        }
    }
    let fresh = query_loginctl_lock_state();
    if let Ok(mut guard) = mtx.lock() {
        *guard = Some((Instant::now(), fresh));
    }
    fresh
}

fn resolve_graphical_session_id() -> Option<String> {
    static CACHED_ID: OnceLock<Option<String>> = OnceLock::new();
    CACHED_ID
        .get_or_init(|| {
            if let Some(id) = std::env::var("XDG_SESSION_ID")
                .ok()
                .filter(|s| !s.trim().is_empty())
            {
                return Some(id);
            }
            let uid = unsafe { libc::geteuid() }.to_string();
            let out = Command::new("loginctl")
                .args(["list-sessions", "--no-legend"])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            let txt = String::from_utf8_lossy(&out.stdout);
            for line in txt.lines() {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 2 && cols[1] == uid {
                    return Some(cols[0].to_string());
                }
            }
            None
        })
        .clone()
}

fn query_loginctl_lock_state() -> LockState {
    let Some(session_id) = resolve_graphical_session_id() else {
        return LockState::Unlocked;
    };
    let Ok(out) = Command::new("loginctl")
        .args([
            "show-session",
            &session_id,
            "-p",
            "Active",
            "-p",
            "LockedHint",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return LockState::Unlocked;
    };
    if !out.status.success() {
        return LockState::Unlocked;
    }
    let txt = String::from_utf8_lossy(&out.stdout);
    let mut active = true;
    let mut locked = false;
    for line in txt.lines() {
        if let Some(v) = line.strip_prefix("Active=") {
            active = v.trim().eq_ignore_ascii_case("yes");
        } else if let Some(v) = line.strip_prefix("LockedHint=") {
            locked = v.trim().eq_ignore_ascii_case("yes");
        }
    }
    if !active {
        LockState::LockedOnSeparateGreeterVt
    } else if locked {
        LockState::LockedSameVt
    } else {
        LockState::Unlocked
    }
}
