// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::RemoteError;
use crate::fs_safe::{open_dir_nofollow, sanitize_text, validate_single_filename};
use crate::identity::sha256_hex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const FILE_CHUNK_SIZE: usize = 64 * 1024;
pub const MAX_TRANSFER_FILE_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB

pub mod xfer_msg {
    pub const UPLOAD_OFFER: u8 = 0x01;
    pub const UPLOAD_READY: u8 = 0x02;
    pub const CHUNK: u8 = 0x03;
    pub const UPLOAD_FINISH: u8 = 0x04;
    pub const UPLOAD_DONE: u8 = 0x05;
    pub const DOWNLOAD_REQ: u8 = 0x06;
    pub const DOWNLOAD_META: u8 = 0x07;
    pub const DOWNLOAD_EOF: u8 = 0x08;
    pub const CANCEL: u8 = 0x09;
    pub const ERROR: u8 = 0x0A;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverwritePolicy {
    RejectIfExists,
    RenameUnique,
    OverwriteConfirmed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadOfferWire {
    pub filename: String,
    pub total_bytes: u64,
    pub expected_sha256: String,
    pub overwrite_policy: OverwritePolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadReadyWire {
    pub target_filename: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadDoneWire {
    pub saved_filename: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadReqWire {
    pub relative_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadMetaWire {
    pub filename: String,
    pub total_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferErrorWire {
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct TransferProgress {
    pub filename: String,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
}

const SENSITIVE_SEGMENTS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".pki",
    ".aws",
    ".kube",
    ".netrc",
    "banyux-desktop-remote",
    "keyrings",
    "kwalletd",
    ".bash_history",
    ".zsh_history",
];

#[derive(Clone, Debug)]
pub struct TransferSandbox {
    receive_dir: PathBuf,
    allowed_read_roots: Vec<PathBuf>,
}

impl TransferSandbox {
    pub fn new(
        receive_dir: PathBuf,
        allowed_read_roots: Vec<PathBuf>,
    ) -> Result<Self, RemoteError> {
        fs::create_dir_all(&receive_dir)?;
        let dir_file = open_dir_nofollow(&receive_dir)?;
        let _ = unsafe { libc::fchmod(dir_file.as_raw_fd(), 0o700) };
        Ok(Self {
            receive_dir,
            allowed_read_roots,
        })
    }

    pub fn default_for_user(
        receive_override: Option<PathBuf>,
        share_overrides: Vec<PathBuf>,
    ) -> Result<Self, RemoteError> {
        let home = std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir());
        let recv = receive_override.unwrap_or_else(|| home.join("Downloads/BanyuxRemote"));
        let shares = if share_overrides.is_empty() {
            vec![recv.clone()]
        } else {
            share_overrides
        };
        Self::new(recv, shares)
    }

    pub fn begin_upload(
        &self,
        stream_id: u16,
        filename: &str,
        total_bytes: u64,
        expected_sha256: &str,
        policy: OverwritePolicy,
    ) -> Result<ActiveUploadSink, RemoteError> {
        let _ = validate_single_filename(filename)?;
        if filename.starts_with('.') {
            return Err(RemoteError::SafetyViolation(format!(
                "Refusing hidden dotfile upload '{}'",
                sanitize_text(filename)
            )));
        }
        if total_bytes > MAX_TRANSFER_FILE_BYTES {
            return Err(RemoteError::SafetyViolation(format!(
                "Upload size {total_bytes} exceeds limit"
            )));
        }
        if expected_sha256.trim().len() != 64 {
            return Err(RemoteError::ProtocolViolation(
                "Upload offer requires 64-character hex SHA-256".to_string(),
            ));
        }

        let dir_file = open_dir_nofollow(&self.receive_dir)?;
        let target_name = resolve_target_filename(&dir_file, filename, policy)?;
        let c_target = validate_single_filename(&target_name)?;

        let pid = std::process::id();
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let part_str = format!(".part.{target_name}.{pid}.{stream_id}.{nonce}");
        let c_part = validate_single_filename(&part_str)?;

        let fd = unsafe {
            libc::openat(
                dir_file.as_raw_fd(),
                c_part.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(RemoteError::Io(format!(
                "Failed creating temporary upload file: {}",
                std::io::Error::last_os_error()
            )));
        }
        let part_file = unsafe { File::from_raw_fd(fd) };
        let _ = unsafe { libc::fchmod(part_file.as_raw_fd(), 0o600) };

        Ok(ActiveUploadSink {
            dir_file,
            c_part,
            c_target,
            target_filename: target_name,
            policy,
            part_file: Some(part_file),
            hasher: Sha256::new(),
            written: 0,
            expected_bytes: total_bytes,
            expected_sha256: expected_sha256.trim().to_ascii_lowercase(),
            committed: false,
        })
    }

    pub fn open_verified_download_source(
        &self,
        requested_rel: &Path,
    ) -> Result<(File, u64, String, String), RemoteError> {
        if requested_rel.as_os_str().is_empty() || requested_rel.is_absolute() {
            return Err(RemoteError::SafetyViolation(
                "Download path must be a non-empty relative path".to_string(),
            ));
        }

        let mut segments: Vec<String> = Vec::new();
        for comp in requested_rel.components() {
            match comp {
                Component::Normal(os) => {
                    let Some(s) = os.to_str() else {
                        return Err(RemoteError::SafetyViolation(
                            "Non-UTF8 path rejected".to_string(),
                        ));
                    };
                    if s.is_empty() || s.contains('\0') {
                        return Err(RemoteError::SafetyViolation(
                            "Invalid path component".to_string(),
                        ));
                    }
                    let s_lc = s.to_ascii_lowercase();
                    if SENSITIVE_SEGMENTS.iter().any(|bad| s_lc == *bad) {
                        return Err(RemoteError::SafetyViolation(format!(
                            "Access to protected directory/file '{s}' is forbidden"
                        )));
                    }
                    segments.push(s.to_string());
                }
                _ => {
                    return Err(RemoteError::SafetyViolation(
                        "Path traversal or root/dot segments rejected".to_string(),
                    ));
                }
            }
        }
        if segments.is_empty() {
            return Err(RemoteError::SafetyViolation(
                "Empty download target".to_string(),
            ));
        }
        let leaf_name = segments[segments.len() - 1].clone();

        for root in &self.allowed_read_roots {
            let Ok(mut cur_dir) = open_dir_nofollow(root) else {
                continue;
            };
            let mut root_failed_not_found = false;

            for dir_seg in &segments[..segments.len() - 1] {
                let c_seg = validate_single_filename(dir_seg)?;
                let next_fd = unsafe {
                    libc::openat(
                        cur_dir.as_raw_fd(),
                        c_seg.as_ptr(),
                        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    )
                };
                if next_fd < 0 {
                    let err = std::io::Error::last_os_error();
                    match err.raw_os_error() {
                        Some(libc::ELOOP) | Some(libc::ENOTDIR) => {
                            return Err(RemoteError::SafetyViolation(format!(
                                "Refusing symlink directory segment '{}'",
                                sanitize_text(dir_seg)
                            )));
                        }
                        Some(libc::ENOENT) => {
                            root_failed_not_found = true;
                            break;
                        }
                        _ => return Err(RemoteError::Io(err.to_string())),
                    }
                }
                cur_dir = unsafe { File::from_raw_fd(next_fd) };
            }
            if root_failed_not_found {
                continue;
            }

            let c_leaf = validate_single_filename(&leaf_name)?;
            let file_fd = unsafe {
                libc::openat(
                    cur_dir.as_raw_fd(),
                    c_leaf.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
                )
            };
            if file_fd < 0 {
                let err = std::io::Error::last_os_error();
                match err.raw_os_error() {
                    Some(libc::ELOOP) => {
                        return Err(RemoteError::SafetyViolation(format!(
                            "Refusing symlink download target '{}'",
                            sanitize_text(&leaf_name)
                        )));
                    }
                    Some(libc::ENOENT) => continue,
                    _ => return Err(RemoteError::Io(err.to_string())),
                }
            }

            let mut file = unsafe { File::from_raw_fd(file_fd) };
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstat(file.as_raw_fd(), &mut st) } != 0 {
                return Err(RemoteError::Io(
                    "fstat failed on download source".to_string(),
                ));
            }
            if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
                return Err(RemoteError::SafetyViolation(
                    "Download target is not a regular file".to_string(),
                ));
            }
            let cur_fl = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
            if cur_fl >= 0 {
                let _ = unsafe {
                    libc::fcntl(file.as_raw_fd(), libc::F_SETFL, cur_fl & !libc::O_NONBLOCK)
                };
            }
            let total = st.st_size.max(0) as u64;
            if total > MAX_TRANSFER_FILE_BYTES {
                return Err(RemoteError::SafetyViolation(
                    "Download target exceeds 1 GiB transfer limit".to_string(),
                ));
            }

            let mut hasher = Sha256::new();
            let mut buf = vec![0u8; FILE_CHUNK_SIZE];
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            file.seek(SeekFrom::Start(0))?;
            let digest = hasher.finalize();
            let mut sha_hex = String::with_capacity(64);
            for b in digest {
                use std::fmt::Write;
                let _ = write!(&mut sha_hex, "{b:02x}");
            }
            return Ok((file, total, sha_hex, leaf_name));
        }

        Err(RemoteError::NotFound(format!(
            "Requested file '{}' not found in allowed share directories",
            sanitize_text(&requested_rel.display().to_string())
        )))
    }
}

pub struct ActiveUploadSink {
    dir_file: File,
    c_part: CString,
    c_target: CString,
    target_filename: String,
    policy: OverwritePolicy,
    part_file: Option<File>,
    hasher: Sha256,
    written: u64,
    expected_bytes: u64,
    expected_sha256: String,
    committed: bool,
}

impl ActiveUploadSink {
    pub fn target_filename(&self) -> &str {
        &self.target_filename
    }

    pub fn write_chunk(&mut self, chunk: &[u8]) -> Result<u64, RemoteError> {
        let new_total = self
            .written
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| RemoteError::ProtocolViolation("Upload byte overflow".to_string()))?;
        if new_total > self.expected_bytes {
            return Err(RemoteError::ProtocolViolation(format!(
                "Upload exceeded declared size ({} > {})",
                new_total, self.expected_bytes
            )));
        }
        if let Some(f) = self.part_file.as_mut() {
            f.write_all(chunk)?;
        }
        self.hasher.update(chunk);
        self.written = new_total;
        Ok(self.written)
    }

    pub fn finalize(mut self) -> Result<(String, String), RemoteError> {
        if self.written != self.expected_bytes {
            return Err(RemoteError::ProtocolViolation(format!(
                "Incomplete upload: received {} of {} bytes",
                self.written, self.expected_bytes
            )));
        }
        let digest = self.hasher.clone().finalize();
        let mut actual_hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut actual_hex, "{b:02x}");
        }
        if actual_hex != self.expected_sha256 {
            return Err(RemoteError::ProtocolViolation(format!(
                "SHA-256 integrity mismatch (expected {}, got {actual_hex})",
                self.expected_sha256
            )));
        }

        if let Some(f) = self.part_file.take() {
            f.sync_all()?;
        }

        let rc = if matches!(
            self.policy,
            OverwritePolicy::RejectIfExists | OverwritePolicy::RenameUnique
        ) {
            unsafe {
                libc::syscall(
                    libc::SYS_renameat2,
                    self.dir_file.as_raw_fd(),
                    self.c_part.as_ptr(),
                    self.dir_file.as_raw_fd(),
                    self.c_target.as_ptr(),
                    libc::RENAME_NOREPLACE,
                ) as libc::c_int
            }
        } else {
            unsafe {
                libc::renameat(
                    self.dir_file.as_raw_fd(),
                    self.c_part.as_ptr(),
                    self.dir_file.as_raw_fd(),
                    self.c_target.as_ptr(),
                )
            }
        };

        if rc != 0 {
            return Err(RemoteError::SafetyViolation(format!(
                "Refused committing upload '{}': {}",
                sanitize_text(&self.target_filename),
                std::io::Error::last_os_error()
            )));
        }

        let _ = self.dir_file.sync_all();
        self.committed = true;
        Ok((self.target_filename.clone(), actual_hex))
    }
}

impl Drop for ActiveUploadSink {
    fn drop(&mut self) {
        self.part_file.take();
        if !self.committed {
            unsafe {
                let _ = libc::unlinkat(self.dir_file.as_raw_fd(), self.c_part.as_ptr(), 0);
            }
        }
    }
}

fn entry_exists_in_dir(dir_file: &File, name: &str) -> Result<Option<libc::mode_t>, RemoteError> {
    let c_name = CString::new(name.as_bytes())
        .map_err(|_| RemoteError::SafetyViolation("NUL in filename".to_string()))?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::fstatat(
            dir_file.as_raw_fd(),
            c_name.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc == 0 {
        Ok(Some(st.st_mode))
    } else {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENOENT) {
            Ok(None)
        } else {
            Err(RemoteError::Io(err.to_string()))
        }
    }
}

fn resolve_target_filename(
    dir_file: &File,
    filename: &str,
    policy: OverwritePolicy,
) -> Result<String, RemoteError> {
    match policy {
        OverwritePolicy::RejectIfExists => {
            if entry_exists_in_dir(dir_file, filename)?.is_some() {
                return Err(RemoteError::SafetyViolation(format!(
                    "File '{}' already exists in destination",
                    sanitize_text(filename)
                )));
            }
            Ok(filename.to_string())
        }
        OverwritePolicy::OverwriteConfirmed => {
            if let Some(mode) = entry_exists_in_dir(dir_file, filename)? {
                if (mode & libc::S_IFMT) != libc::S_IFREG {
                    return Err(RemoteError::SafetyViolation(
                        "Refusing to overwrite symlink or directory".to_string(),
                    ));
                }
            }
            Ok(filename.to_string())
        }
        OverwritePolicy::RenameUnique => {
            if entry_exists_in_dir(dir_file, filename)?.is_none() {
                return Ok(filename.to_string());
            }
            let (stem, ext_opt) = match filename.rfind('.') {
                Some(idx) if idx > 0 => (&filename[..idx], Some(&filename[idx + 1..])),
                _ => (filename, None),
            };
            for idx in 1..=999 {
                let candidate = match ext_opt {
                    Some(ext) => format!("{stem} ({idx}).{ext}"),
                    None => format!("{stem} ({idx})"),
                };
                if entry_exists_in_dir(dir_file, &candidate)?.is_none() {
                    return Ok(candidate);
                }
            }
            Err(RemoteError::Io(
                "Exhausted unique filename suffixes (1..999)".to_string(),
            ))
        }
    }
}

pub fn compute_bytes_sha256_hex(data: &[u8]) -> String {
    sha256_hex(data)
}
