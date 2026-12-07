// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use remote_core::error::RemoteError;
use remote_core::fs_safe::ensure_current_process_not_root;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::ptr;
use std::time::Duration;
use tokio::io::unix::AsyncFd;

pub struct PtyReader {
    fd: AsyncFd<OwnedFd>,
}

impl PtyReader {
    pub async fn read_chunk(&self, buf: &mut [u8]) -> Result<usize, RemoteError> {
        loop {
            let mut guard = self.fd.readable().await?;
            match guard.try_io(|inner| {
                let n = unsafe {
                    libc::read(
                        inner.get_ref().as_raw_fd(),
                        buf.as_mut_ptr() as *mut libc::c_void,
                        buf.len(),
                    )
                };
                if n < 0 {
                    let err = std::io::Error::last_os_error();
                    // On Linux, master PTY returns EIO once all slave FDs close (shell exited).
                    if err.raw_os_error() == Some(libc::EIO) {
                        return Ok(0);
                    }
                    Err(err)
                } else {
                    Ok(n as usize)
                }
            }) {
                Ok(res) => return res.map_err(RemoteError::from),
                Err(_would_block) => continue,
            }
        }
    }
}

pub struct PtySession {
    master_write: AsyncFd<OwnedFd>,
    child: Child,
    pgid: i32,
    reaped: bool,
}

impl PtySession {
    pub fn spawn_user_shell(
        cols: u16,
        rows: u16,
        term: &str,
    ) -> Result<(Self, PtyReader), RemoteError> {
        ensure_current_process_not_root()?;

        let ws = libc::winsize {
            ws_row: rows.max(1),
            ws_col: cols.max(1),
            ws_xpixel: 0,
            ws_ypixel: 0,
        };

        let mut master_raw: libc::c_int = -1;
        let mut slave_raw: libc::c_int = -1;
        let rc = unsafe {
            libc::openpty(
                &mut master_raw,
                &mut slave_raw,
                ptr::null_mut(),
                ptr::null_mut(),
                &ws,
            )
        };
        if rc != 0 || master_raw < 0 || slave_raw < 0 {
            return Err(RemoteError::Io(format!(
                "openpty failed: {}",
                std::io::Error::last_os_error()
            )));
        }

        let master_fd = unsafe { OwnedFd::from_raw_fd(master_raw) };
        let slave_fd = unsafe { OwnedFd::from_raw_fd(slave_raw) };

        set_cloexec_and_nonblock(master_fd.as_raw_fd(), true)?;
        let master_read_dup = master_fd.try_clone()?;
        set_cloexec_and_nonblock(master_read_dup.as_raw_fd(), true)?;

        let shell_prog = resolve_user_shell();
        let clean_term = if term.trim().is_empty() || term.contains('\0') {
            "xterm-256color"
        } else {
            term
        };

        let slave_num = slave_fd.as_raw_fd();
        let mut cmd = Command::new(&shell_prog);
        cmd.env("TERM", clean_term);

        // SAFETY: setsid, ioctl(TIOCSCTTY), dup2, and close are async-signal-safe POSIX primitives.
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(slave_num, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::dup2(slave_num, 0) < 0
                    || libc::dup2(slave_num, 1) < 0
                    || libc::dup2(slave_num, 2) < 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                if slave_num > 2 {
                    let _ = libc::close(slave_num);
                }
                Ok(())
            });
        }

        let child = cmd.spawn().map_err(|e| {
            RemoteError::Io(format!("Failed spawning user shell '{shell_prog}': {e}"))
        })?;
        // Crucial: drop slave_fd in parent so child exit immediately triggers EOF (EIO) on master
        drop(slave_fd);

        let pgid = child.id() as i32;
        // SAFETY: Both `OwnedFd` handles are uniquely owned by `AsyncFd` and closed only after `AsyncFd` deregisters from epoll on drop.
        let master_write =
            unsafe { AsyncFd::register(master_fd) }.map_err(|e| RemoteError::Io(e.to_string()))?;
        let reader = PtyReader {
            fd: unsafe { AsyncFd::register(master_read_dup) }
                .map_err(|e| RemoteError::Io(e.to_string()))?,
        };

        Ok((
            Self {
                master_write,
                child,
                pgid,
                reaped: false,
            },
            reader,
        ))
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), RemoteError> {
        let ws = libc::winsize {
            ws_row: rows.max(1),
            ws_col: cols.max(1),
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe {
            libc::ioctl(
                self.master_write.get_ref().as_raw_fd(),
                libc::TIOCSWINSZ,
                &ws,
            )
        };
        if rc < 0 {
            return Err(RemoteError::Io(format!(
                "TIOCSWINSZ failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        if self.pgid > 1 {
            unsafe {
                let _ = libc::kill(-self.pgid, libc::SIGWINCH);
            }
        }
        Ok(())
    }

    pub async fn write_all(&self, mut data: &[u8]) -> Result<(), RemoteError> {
        while !data.is_empty() {
            let mut guard = self.master_write.writable().await?;
            match guard.try_io(|inner| {
                let n = unsafe {
                    libc::write(
                        inner.get_ref().as_raw_fd(),
                        data.as_ptr() as *const libc::c_void,
                        data.len(),
                    )
                };
                if n < 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            }) {
                Ok(Ok(written)) => {
                    data = &data[written..];
                }
                Ok(Err(e)) => return Err(RemoteError::Io(e.to_string())),
                Err(_would_block) => continue,
            }
        }
        Ok(())
    }

    pub fn try_exit_code(&mut self) -> Option<i32> {
        match self.child.try_wait() {
            Ok(Some(status)) => {
                self.reaped = true;
                Some(status.code().unwrap_or(0))
            }
            _ => None,
        }
    }

    pub fn terminate_and_reap(&mut self) {
        if self.reaped {
            return;
        }
        if self.pgid > 1 {
            unsafe {
                let _ = libc::kill(-self.pgid, libc::SIGHUP);
                let _ = libc::kill(-self.pgid, libc::SIGTERM);
            }
        }
        for _ in 0..8 {
            if let Ok(Some(_)) = self.child.try_wait() {
                self.reaped = true;
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.pgid > 1 {
            unsafe {
                let _ = libc::kill(-self.pgid, libc::SIGKILL);
            }
        }
        let _ = self.child.wait();
        self.reaped = true;
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.terminate_and_reap();
    }
}

fn set_cloexec_and_nonblock(fd: libc::c_int, nonblock: bool) -> Result<(), RemoteError> {
    let fd_flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if fd_flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC) } < 0 {
        return Err(RemoteError::Io(format!(
            "F_SETFD FD_CLOEXEC failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    if nonblock {
        let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if fl < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK) } < 0 {
            return Err(RemoteError::Io(format!(
                "F_SETFL O_NONBLOCK failed: {}",
                std::io::Error::last_os_error()
            )));
        }
    }
    Ok(())
}

fn resolve_user_shell() -> String {
    if let Ok(sh) = std::env::var("SHELL") {
        let p = Path::new(&sh);
        if p.is_absolute() && p.is_file() {
            return sh;
        }
    }
    for fallback in ["/bin/bash", "/usr/bin/bash", "/bin/sh"] {
        if Path::new(fallback).is_file() {
            return fallback.to_string();
        }
    }
    "/bin/sh".to_string()
}
