// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use std::fmt;

#[derive(Debug)]
pub enum RemoteError {
    Io(String),
    Tls(String),
    ProtocolViolation(String),
    AuthenticationFailed(String),
    PermissionDenied(String),
    RateLimited(String),
    SafetyViolation(String),
    UnsupportedBackend(String),
    SessionBusy(String),
    SessionLocked(String),
    NotFound(String),
    Config(String),
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(m) => write!(f, "I/O error: {m}"),
            Self::Tls(m) => write!(f, "TLS error: {m}"),
            Self::ProtocolViolation(m) => write!(f, "Protocol violation: {m}"),
            Self::AuthenticationFailed(m) => write!(f, "Authentication failed: {m}"),
            Self::PermissionDenied(m) => write!(f, "Permission denied: {m}"),
            Self::RateLimited(m) => write!(f, "Rate limited: {m}"),
            Self::SafetyViolation(m) => write!(f, "Safety violation: {m}"),
            Self::UnsupportedBackend(m) => write!(f, "Unsupported desktop backend: {m}"),
            Self::SessionBusy(m) => write!(f, "Desktop session busy: {m}"),
            Self::SessionLocked(m) => write!(f, "Host session locked: {m}"),
            Self::NotFound(m) => write!(f, "Not found: {m}"),
            Self::Config(m) => write!(f, "Configuration error: {m}"),
        }
    }
}

impl std::error::Error for RemoteError {}

impl From<std::io::Error> for RemoteError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

impl From<serde_json::Error> for RemoteError {
    fn from(err: serde_json::Error) -> Self {
        Self::ProtocolViolation(format!("Invalid JSON payload: {err}"))
    }
}

impl From<rustls::Error> for RemoteError {
    fn from(err: rustls::Error) -> Self {
        Self::Tls(err.to_string())
    }
}
