// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::RemoteError;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub fn ensure_not_root(euid: u32) -> Result<(), RemoteError> {
    if euid == 0 {
        return Err(RemoteError::SafetyViolation(
            "Refusing to run BANYUX Desktop Remote as root (euid == 0). Run as a regular user."
                .to_string(),
        ));
    }
    Ok(())
}

pub fn ensure_current_process_not_root() -> Result<(), RemoteError> {
    let euid = unsafe { libc::geteuid() };
    ensure_not_root(euid)
}

pub fn sanitize_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(
            ch,
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'
        ) {
            continue;
        }
        if ch == '\n' || ch == '\r' || ch == '\t' {
            out.push(' ');
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

pub fn strip_trailing_slashes_path(path: &Path) -> Result<PathBuf, RemoteError> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() || bytes.contains(&0) {
        return Err(RemoteError::SafetyViolation(
            "Empty or NUL-containing path rejected".to_string(),
        ));
    }
    if bytes.ends_with(b"/.") || bytes.ends_with(b"/..") || bytes == b"." || bytes == b".." {
        return Err(RemoteError::SafetyViolation(
            "Dot-segment path suffix rejected".to_string(),
        ));
    }
    let mut end = bytes.len();
    while end > 1 && bytes[end - 1] == b'/' {
        end -= 1;
    }
    let trimmed = &bytes[..end];
    if trimmed.ends_with(b"/.") || trimmed.ends_with(b"/..") {
        return Err(RemoteError::SafetyViolation(
            "Dot-segment path suffix rejected".to_string(),
        ));
    }
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(trimmed)))
}

pub fn open_dir_nofollow(dir: &Path) -> Result<File, RemoteError> {
    let clean = strip_trailing_slashes_path(dir)?;
    let c_path = CString::new(clean.as_os_str().as_bytes())
        .map_err(|_| RemoteError::SafetyViolation("Path contains interior NUL".to_string()))?;
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::ELOOP) | Some(libc::ENOTDIR) => Err(RemoteError::SafetyViolation(format!(
                "Refusing symlink or non-directory '{}'",
                sanitize_text(&clean.display().to_string())
            ))),
            Some(libc::ENOENT) => Err(RemoteError::NotFound(format!(
                "Directory '{}' not found",
                sanitize_text(&clean.display().to_string())
            ))),
            _ => Err(RemoteError::Io(format!(
                "Failed opening directory '{}': {err}",
                sanitize_text(&clean.display().to_string())
            ))),
        };
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub fn validate_single_filename(filename: &str) -> Result<CString, RemoteError> {
    if filename.is_empty()
        || filename == "."
        || filename == ".."
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains('\0')
    {
        return Err(RemoteError::SafetyViolation(format!(
            "Unsafe single-segment filename '{}'",
            sanitize_text(filename)
        )));
    }
    CString::new(filename.as_bytes())
        .map_err(|_| RemoteError::SafetyViolation("Filename contains NUL".to_string()))
}

pub fn read_regular_file_nofollow(
    parent_dir: &Path,
    filename: &str,
    max_bytes: usize,
) -> Result<Option<(Vec<u8>, u32)>, RemoteError> {
    let c_name = validate_single_filename(filename)?;
    let dir_file = match open_dir_nofollow(parent_dir) {
        Ok(f) => f,
        Err(RemoteError::NotFound(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    let fd = unsafe {
        libc::openat(
            dir_file.as_raw_fd(),
            c_name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::ENOENT) => Ok(None),
            Some(libc::ELOOP) => Err(RemoteError::SafetyViolation(format!(
                "Refusing symlink file '{}'",
                sanitize_text(filename)
            ))),
            _ => Err(RemoteError::Io(format!(
                "Failed opening '{}': {err}",
                sanitize_text(filename)
            ))),
        };
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(file.as_raw_fd(), &mut st) } != 0 {
        return Err(RemoteError::Io(format!(
            "fstat failed on '{}': {}",
            sanitize_text(filename),
            std::io::Error::last_os_error()
        )));
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err(RemoteError::SafetyViolation(format!(
            "Refusing non-regular file '{}'",
            sanitize_text(filename)
        )));
    }
    let cur_fl = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    if cur_fl >= 0 {
        let _ = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, cur_fl & !libc::O_NONBLOCK) };
    }
    if (st.st_size as u64) > (max_bytes as u64) {
        return Err(RemoteError::SafetyViolation(format!(
            "File '{}' exceeds size limit ({max_bytes} B)",
            sanitize_text(filename)
        )));
    }
    let mut buf = Vec::with_capacity(st.st_size.max(0) as usize);
    file.read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(RemoteError::SafetyViolation(format!(
            "File '{}' grew past size limit",
            sanitize_text(filename)
        )));
    }
    Ok(Some((buf, (st.st_mode as u32) & 0o7777)))
}

pub fn write_regular_file_atomic(
    parent_dir: &Path,
    filename: &str,
    contents: &[u8],
    file_mode: u32,
    dir_mode: u32,
) -> Result<(), RemoteError> {
    let c_name = validate_single_filename(filename)?;
    let clean_dir = strip_trailing_slashes_path(parent_dir)?;
    fs::create_dir_all(&clean_dir)?;
    let dir_file = open_dir_nofollow(&clean_dir)?;
    let _ = unsafe { libc::fchmod(dir_file.as_raw_fd(), dir_mode as libc::mode_t) };

    let pid = std::process::id();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_name = format!(".{filename}.tmp.{pid}.{nonce}");
    let c_tmp = validate_single_filename(&tmp_name)?;

    let fd = unsafe {
        libc::openat(
            dir_file.as_raw_fd(),
            c_tmp.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(RemoteError::Io(format!(
            "Failed creating atomic temp file in '{}': {}",
            sanitize_text(&clean_dir.display().to_string()),
            std::io::Error::last_os_error()
        )));
    }
    let mut tmp_file = unsafe { File::from_raw_fd(fd) };
    if unsafe { libc::fchmod(tmp_file.as_raw_fd(), file_mode as libc::mode_t) } != 0 {
        let _ = unsafe { libc::unlinkat(dir_file.as_raw_fd(), c_tmp.as_ptr(), 0) };
        return Err(RemoteError::Io(format!(
            "fchmod failed on temp file: {}",
            std::io::Error::last_os_error()
        )));
    }
    if let Err(e) = tmp_file
        .write_all(contents)
        .and_then(|()| tmp_file.sync_all())
    {
        let _ = unsafe { libc::unlinkat(dir_file.as_raw_fd(), c_tmp.as_ptr(), 0) };
        return Err(RemoteError::Io(format!("Failed writing atomic file: {e}")));
    }
    drop(tmp_file);

    if unsafe {
        libc::renameat(
            dir_file.as_raw_fd(),
            c_tmp.as_ptr(),
            dir_file.as_raw_fd(),
            c_name.as_ptr(),
        )
    } != 0
    {
        let err = std::io::Error::last_os_error();
        let _ = unsafe { libc::unlinkat(dir_file.as_raw_fd(), c_tmp.as_ptr(), 0) };
        return Err(RemoteError::Io(format!("renameat failed: {err}")));
    }
    let _ = dir_file.sync_all();
    Ok(())
}
