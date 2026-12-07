// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_remote_host::server::HostServer;
use remote_core::fs_safe::ensure_current_process_not_root;
use remote_core::identity::DeviceIdentity;
use remote_core::transport::TrustedPeerSet;
use std::net::SocketAddr;

#[tokio::main]
async fn main() {
    if let Err(err) = ensure_current_process_not_root() {
        eprintln!("Error: {err}");
        std::process::exit(1);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "BANYUX Desktop Remote Host (banyux-remote-host v{})\n\
             Usage:\n  \
               banyux-remote-host --version\n  \
               banyux-remote-host --serve-ephemeral <BIND_IP:PORT> <TRUSTED_CLIENT_SPKI_SHA256>",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("banyux-remote-host {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    if args.first().map(String::as_str) == Some("--serve-ephemeral") {
        let Some(bind_str) = args.get(1) else {
            eprintln!("Error: --serve-ephemeral requires <BIND_IP:PORT> <TRUSTED_SPKI_HEX>");
            std::process::exit(2);
        };
        let Some(client_spki) = args.get(2) else {
            eprintln!("Error: --serve-ephemeral requires <BIND_IP:PORT> <TRUSTED_SPKI_HEX>");
            std::process::exit(2);
        };
        let addr: SocketAddr = match bind_str.parse() {
            Ok(a) => a,
            Err(e) => {
                eprintln!("Error parsing bind address '{bind_str}': {e}");
                std::process::exit(2);
            }
        };
        let host_id = match DeviceIdentity::generate() {
            Ok(id) => id,
            Err(e) => {
                eprintln!("Error generating host identity: {e}");
                std::process::exit(1);
            }
        };
        let trusted = TrustedPeerSet::new();
        trusted.insert_trusted(client_spki.clone());
        let srv = match HostServer::bind_addr(addr, host_id.clone(), trusted).await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Error binding host server: {e}");
                std::process::exit(1);
            }
        };
        println!(
            "Listening on {} | device_id={} | spki_sha256={}",
            srv.local_addr(),
            host_id.device_id(),
            host_id.spki_sha256_hex()
        );
        if let Err(e) = srv.serve().await {
            eprintln!("Server exited with error: {e}");
            std::process::exit(1);
        }
        return;
    }

    eprintln!("Remote access is disabled by default. Run 'banyux-remote-host --help' for options.");
}
