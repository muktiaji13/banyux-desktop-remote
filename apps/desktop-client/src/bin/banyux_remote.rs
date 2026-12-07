// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::client_conn::RemoteClientSession;
use remote_core::config::ConfigStore;
use remote_core::fs_safe::{ensure_current_process_not_root, write_regular_file_atomic};
use remote_core::identity::IdentityStore;
use remote_core::network::discover_network_interfaces;
use remote_core::transfer::OverwritePolicy;
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::Path;

struct RawTermiosGuard {
    fd: libc::c_int,
    orig: Option<libc::termios>,
}

impl RawTermiosGuard {
    fn enter_stdin() -> Self {
        let fd = libc::STDIN_FILENO;
        if unsafe { libc::isatty(fd) } != 1 {
            return Self { fd, orig: None };
        }
        let mut orig: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut orig) } != 0 {
            return Self { fd, orig: None };
        }
        let mut raw = orig;
        unsafe {
            libc::cfmakeraw(&mut raw);
            let _ = libc::tcsetattr(fd, libc::TCSANOW, &raw);
        }
        Self {
            fd,
            orig: Some(orig),
        }
    }
}

impl Drop for RawTermiosGuard {
    fn drop(&mut self) {
        if let Some(orig) = &self.orig {
            unsafe {
                let _ = libc::tcsetattr(self.fd, libc::TCSANOW, orig);
            }
        }
    }
}

fn query_local_tty_size() -> (u16, u16) {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0
        && ws.ws_col > 0
        && ws.ws_row > 0
    {
        (ws.ws_col, ws.ws_row)
    } else {
        (80, 24)
    }
}

#[tokio::main]
async fn main() {
    if let Err(err) = ensure_current_process_not_root() {
        eprintln!("Error: {err}");
        std::process::exit(1);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("-h") | Some("--help") => {
            println!(
                "BANYUX Desktop Remote CLI (banyux-remote v{})\n\
                 Usage:\n  \
                   banyux-remote --version\n  \
                   banyux-remote doctor\n  \
                   banyux-remote identity\n  \
                   banyux-remote pair <HOST_IP:PORT> <PAIRING_CODE> [CLIENT_NAME]\n  \
                   banyux-remote ping <HOST_IP:PORT> <HOST_SPKI_SHA256>\n  \
                   banyux-remote shell <HOST_IP:PORT> <HOST_SPKI_SHA256>\n  \
                   banyux-remote upload <HOST_IP:PORT> <HOST_SPKI_SHA256> <LOCAL_FILE> [--rename]\n  \
                   banyux-remote download <HOST_IP:PORT> <HOST_SPKI_SHA256> <REMOTE_REL_PATH> <LOCAL_OUT>",
                env!("CARGO_PKG_VERSION")
            );
        }
        Some("doctor") | Some("interfaces") => {
            println!("BANYUX Desktop Remote — Network & Environment Diagnostics");
            match discover_network_interfaces() {
                Ok(ifaces) => {
                    for iface in ifaces {
                        let ips: Vec<String> =
                            iface.addrs.iter().map(ToString::to_string).collect();
                        println!(
                            "  [{:<11}] {:<12} -> {}",
                            iface.kind.label(),
                            iface.name,
                            ips.join(", ")
                        );
                    }
                }
                Err(e) => {
                    eprintln!("Error discovering interfaces: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some("-V") | Some("--version") => {
            println!("banyux-remote {}", env!("CARGO_PKG_VERSION"));
        }
        Some("identity") | Some("keygen") => {
            let Ok(dir) = ConfigStore::default_user_dir() else {
                std::process::exit(1);
            };
            match IdentityStore::load_or_create_prefer_keyring(&dir, "client") {
                Ok(id) => {
                    println!("device_id={}", id.device_id());
                    println!("spki_sha256={}", id.spki_sha256_hex());
                }
                Err(e) => {
                    eprintln!("Error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some("pair") => {
            let Some(addr_s) = args.get(1) else {
                eprintln!("Error: 'pair' requires <HOST_IP:PORT> <PAIRING_CODE>");
                std::process::exit(2);
            };
            let Some(code) = args.get(2) else {
                eprintln!("Error: 'pair' requires <HOST_IP:PORT> <PAIRING_CODE>");
                std::process::exit(2);
            };
            let name = args
                .get(3)
                .cloned()
                .unwrap_or_else(|| "BANYUX-Client".to_string());
            let Ok(addr) = addr_s.parse::<SocketAddr>() else {
                eprintln!("Invalid address '{addr_s}'");
                std::process::exit(2);
            };
            let Ok(dir) = ConfigStore::default_user_dir() else {
                std::process::exit(1);
            };
            let Ok(client_id) = IdentityStore::load_or_create_prefer_keyring(&dir, "client") else {
                std::process::exit(1);
            };
            match RemoteClientSession::pair_with_code(addr, &client_id, &name, code).await {
                Ok(out) => {
                    println!(
                        "Paired with '{}' ({}) | SAS={} | host_spki={}",
                        out.host_name, out.host_device_id, out.sas_6char, out.host_spki_sha256
                    );
                }
                Err(e) => {
                    eprintln!("Pairing failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some(sub @ ("ping" | "shell" | "upload" | "download")) => {
            let Some(addr_s) = args.get(1) else {
                eprintln!("Error: '{sub}' requires <HOST_IP:PORT> <HOST_SPKI_SHA256>");
                std::process::exit(2);
            };
            let Some(host_spki) = args.get(2) else {
                eprintln!("Error: '{sub}' requires <HOST_IP:PORT> <HOST_SPKI_SHA256>");
                std::process::exit(2);
            };
            let addr: SocketAddr = match addr_s.parse() {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("Error parsing address '{addr_s}': {e}");
                    std::process::exit(2);
                }
            };
            let Ok(dir) = ConfigStore::default_user_dir() else {
                std::process::exit(1);
            };
            let client_id = match IdentityStore::load_or_create_prefer_keyring(&dir, "client") {
                Ok(id) => id,
                Err(e) => {
                    eprintln!("Error loading client identity: {e}");
                    std::process::exit(1);
                }
            };
            let sess = match RemoteClientSession::connect_pinned(addr, &client_id, host_spki).await
            {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("Connection failed: {e}");
                    std::process::exit(1);
                }
            };
            if sub == "ping" {
                match sess.ping_rtt().await {
                    Ok(rtt) => {
                        println!(
                            "Connected over TLS 1.3 mTLS | RTT: {:.2} ms",
                            rtt.as_secs_f64() * 1000.0
                        );
                        sess.close().await;
                    }
                    Err(e) => {
                        eprintln!("Ping failed: {e}");
                        std::process::exit(1);
                    }
                }
            } else if sub == "upload" {
                let Some(local_path_s) = args.get(3) else {
                    eprintln!("Error: 'upload' requires <LOCAL_FILE>");
                    std::process::exit(2);
                };
                let policy = if args.iter().any(|a| a == "--rename") {
                    OverwritePolicy::RenameUnique
                } else {
                    OverwritePolicy::RejectIfExists
                };
                let p = Path::new(local_path_s);
                let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
                    eprintln!("Error: invalid local filename '{local_path_s}'");
                    std::process::exit(2);
                };
                let data = match std::fs::read(p) {
                    Ok(b) => b,
                    Err(e) => {
                        eprintln!("Failed reading '{local_path_s}': {e}");
                        std::process::exit(1);
                    }
                };
                match sess.upload_bytes(fname, &data, policy).await {
                    Ok(saved) => {
                        println!(
                            "Uploaded {} bytes -> '{saved}' (SHA-256 verified)",
                            data.len()
                        );
                        sess.close().await;
                    }
                    Err(e) => {
                        eprintln!("Upload failed: {e}");
                        std::process::exit(1);
                    }
                }
            } else if sub == "download" {
                let Some(remote_rel) = args.get(3) else {
                    eprintln!("Error: 'download' requires <REMOTE_REL_PATH> <LOCAL_OUT>");
                    std::process::exit(2);
                };
                let Some(local_out) = args.get(4) else {
                    eprintln!("Error: 'download' requires <REMOTE_REL_PATH> <LOCAL_OUT>");
                    std::process::exit(2);
                };
                match sess.download_bytes(remote_rel).await {
                    Ok(bytes) => {
                        let dst_path = Path::new(local_out);
                        let parent = dst_path
                            .parent()
                            .filter(|p| !p.as_os_str().is_empty())
                            .unwrap_or_else(|| Path::new("."));
                        let Some(fname) = dst_path.file_name().and_then(|n| n.to_str()) else {
                            eprintln!("Invalid output filename '{local_out}'");
                            std::process::exit(2);
                        };
                        if let Err(e) =
                            write_regular_file_atomic(parent, fname, &bytes, 0o600, 0o700)
                        {
                            eprintln!("Failed writing '{local_out}': {e}");
                            std::process::exit(1);
                        }
                        println!(
                            "Downloaded {} bytes -> '{local_out}' (SHA-256 verified)",
                            bytes.len()
                        );
                        sess.close().await;
                    }
                    Err(e) => {
                        eprintln!("Download failed: {e}");
                        std::process::exit(1);
                    }
                }
            } else {
                let (cols, rows) = query_local_tty_size();
                let term = std::env::var("TERM").unwrap_or_else(|_| "xterm-256color".to_string());
                let mut shell = match sess.open_shell(cols, rows, &term).await {
                    Ok(sh) => sh,
                    Err(e) => {
                        eprintln!("Failed opening remote shell: {e}");
                        std::process::exit(1);
                    }
                };
                let _raw_guard = RawTermiosGuard::enter_stdin();
                let (in_tx, mut in_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(16);
                std::thread::spawn(move || {
                    let mut stdin = std::io::stdin();
                    let mut buf = [0u8; 4096];
                    loop {
                        match stdin.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if in_tx.blocking_send(buf[..n].to_vec()).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });
                loop {
                    tokio::select! {
                        out_opt = shell.next_output() => {
                            match out_opt {
                                Some(bytes) => {
                                    let mut stdout = std::io::stdout().lock();
                                    let _ = stdout.write_all(&bytes);
                                    let _ = stdout.flush();
                                }
                                None => break,
                            }
                        }
                        in_opt = in_rx.recv() => {
                            match in_opt {
                                None => break,
                                Some(chunk) => {
                                    if shell.write_input(&chunk).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                drop(_raw_guard);
                drop(shell);
                sess.close().await;
            }
        }
        Some(other) => {
            eprintln!("Unknown subcommand '{other}'. Run 'banyux-remote --help'.");
            std::process::exit(2);
        }
    }
}
