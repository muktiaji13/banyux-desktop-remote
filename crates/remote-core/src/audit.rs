// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::RemoteError;
use crate::fs_safe::{
    open_dir_nofollow, sanitize_text, strip_trailing_slashes_path, validate_single_filename,
};
use serde::Serialize;
use std::fs::{self, File};
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize)]
pub struct AuditRecord<'a> {
    pub timestamp_unix: u64,
    pub event: &'a str,
    pub peer: &'a str,
    pub device_id: Option<&'a str>,
    pub detail: &'a str,
}

#[derive(Clone, Debug)]
pub struct SecurityAuditLog {
    parent_dir: PathBuf,
    filename: String,
    lock: Arc<Mutex<()>>,
}

impl SecurityAuditLog {
    pub fn open(log_file_path: PathBuf) -> Result<Self, RemoteError> {
        let clean = strip_trailing_slashes_path(&log_file_path)?;
        let Some(parent) = clean.parent() else {
            return Err(RemoteError::Config(
                "Invalid audit log parent directory".to_string(),
            ));
        };
        let Some(fname) = clean.file_name().and_then(|n| n.to_str()) else {
            return Err(RemoteError::Config(
                "Invalid audit log filename".to_string(),
            ));
        };
        let _ = validate_single_filename(fname)?;
        fs::create_dir_all(parent)?;
        let dir_file = open_dir_nofollow(parent)?;
        let _ = unsafe { libc::fchmod(dir_file.as_raw_fd(), 0o700) };

        let log = Self {
            parent_dir: parent.to_path_buf(),
            filename: fname.to_string(),
            lock: Arc::new(Mutex::new(())),
        };
        // Ensure file exists with 0600 permissions immediately
        log.append_raw_line("")?;
        Ok(log)
    }

    pub fn record(
        &self,
        event: &str,
        peer: &str,
        device_id: Option<&str>,
        detail: &str,
    ) -> Result<(), RemoteError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let clean_event = sanitize_text(event);
        let clean_peer = sanitize_text(peer);
        let clean_dev = device_id.map(sanitize_text);
        let clean_detail = sanitize_text(detail);
        let rec = AuditRecord {
            timestamp_unix: now,
            event: &clean_event,
            peer: &clean_peer,
            device_id: clean_dev.as_deref(),
            detail: &clean_detail,
        };
        let mut line = serde_json::to_string(&rec)?;
        line.push('\n');
        self.append_raw_line(&line)
    }

    fn append_raw_line(&self, line: &str) -> Result<(), RemoteError> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| RemoteError::Io("Audit log mutex poisoned".to_string()))?;
        let dir_file = open_dir_nofollow(&self.parent_dir)?;
        let c_name = validate_single_filename(&self.filename)?;
        let fd = unsafe {
            libc::openat(
                dir_file.as_raw_fd(),
                c_name.as_ptr(),
                libc::O_WRONLY
                    | libc::O_CREAT
                    | libc::O_APPEND
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(RemoteError::Io(format!(
                "Failed opening security audit log: {}",
                std::io::Error::last_os_error()
            )));
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        let _ = unsafe { libc::fchmod(file.as_raw_fd(), 0o600) };
        if !line.is_empty() {
            file.write_all(line.as_bytes())?;
            file.flush()?;
        }
        Ok(())
    }

    pub fn path(&self) -> PathBuf {
        self.parent_dir.join(&self.filename)
    }
}
