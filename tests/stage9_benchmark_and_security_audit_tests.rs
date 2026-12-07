// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_desktop_client::client_conn::RemoteClientSession;
use remote_backends::codec::CodecKind;
use remote_backends::x11_capture::draw_solid_rect_on_x11_root;
use remote_core::config::{ConfigStore, TrustedDeviceRecord};
use remote_core::identity::IdentityStore;
use remote_core::permissions::PermissionsMask;
use std::fs;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_rs_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

/// Strips line comments, block comments, string literals, and `#[cfg(test)]` tail modules
/// so static `.unwrap(` / `.expect(` scanning checks actual production code accurately.
fn strip_comments_strings_and_test_mod(src: &str) -> String {
    let cut = src.find("#[cfg(test)]").unwrap_or(src.len());
    let slice = &src[..cut];
    let bytes = slice.as_bytes();
    let mut out = String::with_capacity(slice.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i += 2;
        } else if bytes[i] == b'"' {
            out.push('"');
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            out.push('"');
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

#[test]
fn static_source_audit_enforces_zero_unwrap_and_zero_expect_in_production_code() {
    let root = repo_root();
    let mut files = Vec::new();
    collect_rs_files(&root.join("crates"), &mut files);
    collect_rs_files(&root.join("apps"), &mut files);
    files.retain(|p| p.components().any(|c| c.as_os_str() == "src"));
    assert!(
        files.len() >= 18,
        "Expected at least 18 production .rs source files, found {}",
        files.len()
    );

    let mut violations = Vec::new();
    for file in files {
        let raw = fs::read_to_string(&file).expect("read source file");
        let cleaned = strip_comments_strings_and_test_mod(&raw);
        for (idx, line) in cleaned.lines().enumerate() {
            if line.contains(".unwrap(") || line.contains(".expect(") {
                violations.push(format!(
                    "{}:{}: {}",
                    file.strip_prefix(&root).unwrap_or(&file).display(),
                    idx + 1,
                    line.trim()
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "Production source files must contain 0 .unwrap() and 0 .expect() calls! Found:\n{}",
        violations.join("\n")
    );
}

#[derive(Debug, Clone, Copy)]
struct ProcMetrics {
    rss_kib: u64,
    hwm_kib: u64,
    threads: u64,
    fd_count: usize,
    sysv_shm_count: usize,
    cpu_jiffies: u64,
}

fn sample_proc_metrics(pid: u32) -> ProcMetrics {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let mut rss_kib = 0u64;
    let mut hwm_kib = 0u64;
    let mut threads = 0u64;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss_kib = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("VmHWM:") {
            hwm_kib = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("Threads:") {
            threads = rest.trim().parse().unwrap_or(0);
        }
    }

    let fd_count = fs::read_dir(format!("/proc/{pid}/fd"))
        .map(|it| it.count())
        .unwrap_or(0);

    let maps = fs::read_to_string(format!("/proc/{pid}/maps")).unwrap_or_default();
    let sysv_shm_count = maps.lines().filter(|l| l.contains("/SYSV")).count();

    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let cpu_jiffies = if let Some(rparen) = stat.rfind(')') {
        let fields: Vec<&str> = stat[rparen + 1..].split_whitespace().collect();
        let utime: u64 = fields.get(11).and_then(|s| s.parse().ok()).unwrap_or(0);
        let stime: u64 = fields.get(12).and_then(|s| s.parse().ok()).unwrap_or(0);
        utime + stime
    } else {
        0
    };

    ProcMetrics {
        rss_kib,
        hwm_kib,
        threads,
        fd_count,
        sysv_shm_count,
        cpu_jiffies,
    }
}

fn cpu_percent_delta(m0: ProcMetrics, m1: ProcMetrics, elapsed: Duration) -> f64 {
    let clk_tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
    let secs = elapsed.as_secs_f64().max(0.001);
    let dj = m1.cpu_jiffies.saturating_sub(m0.cpu_jiffies) as f64;
    ((dj / clk_tck) / secs) * 100.0
}

#[tokio::test]
async fn empirical_celeron_n4020_runtime_resource_and_latency_benchmarks() {
    if std::env::var_os("DISPLAY").is_none() {
        panic!("DISPLAY must be set (run under xvfb-run)");
    }

    let root = repo_root();
    let host_bin = root.join("target/release/banyux-remote-host");
    let cli_bin = root.join("target/release/banyux-remote");
    let gtk_bin = root.join("target/release/banyux-remote-gtk");
    assert!(
        host_bin.exists(),
        "Release banyux-remote-host binary must exist"
    );

    let host_size_kib = fs::metadata(&host_bin).unwrap().len() / 1024;
    let cli_size_kib = fs::metadata(&cli_bin).unwrap().len() / 1024;
    let gtk_size_kib = fs::metadata(&gtk_bin).unwrap().len() / 1024;

    // Pick a free loopback port
    let probe_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr: SocketAddr = probe_listener.local_addr().unwrap();
    drop(probe_listener);

    let tmp = tempfile::tempdir().unwrap();
    let xdg_cfg = tmp.path().join("xdg_config");
    let xdg_rt = tmp.path().join("xdg_runtime");
    fs::create_dir_all(&xdg_cfg).unwrap();
    fs::create_dir_all(&xdg_rt).unwrap();

    let bdr_cfg_dir = xdg_cfg.join("banyux-desktop-remote");
    let store = ConfigStore::open(bdr_cfg_dir.clone()).unwrap();
    let mut cfg = store.host_config();
    cfg.remote_access_enabled = true;
    cfg.bind_addresses = vec![addr.to_string()];
    store.save_host_config(cfg).unwrap();

    let host_id = IdentityStore::load_or_create_prefer_keyring(&bdr_cfg_dir, "host").unwrap();
    let client_id = IdentityStore::load_or_create_file_only(&tmp.path().join("client_id")).unwrap();

    // Pre-seed client trust with full permissions so we can benchmark Idle -> Shell -> Desktop -> Teardown cleanly!
    store
        .upsert_paired_device(
            TrustedDeviceRecord {
                device_id: client_id.device_id().to_string(),
                name: "BenchClient".to_string(),
                spki_sha256: client_id.spki_sha256_hex().to_string(),
                paired_at_unix: 1_796_644_000,
                revoked: false,
                last_addresses: vec!["127.0.0.1".to_string()],
            },
            PermissionsMask::SHELL
                | PermissionsMask::DESKTOP_VIEW
                | PermissionsMask::DESKTOP_INPUT
                | PermissionsMask::FILE_READ
                | PermissionsMask::FILE_WRITE
                | PermissionsMask::CLIPBOARD,
        )
        .unwrap();
    drop(store);

    let mut child = Command::new(&host_bin)
        .arg("serve")
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env("XDG_RUNTIME_DIR", &xdg_rt)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn release banyux-remote-host");
    let pid = child.id();

    // Wait for listener readiness
    let mut ready = false;
    for _ in 0..50 {
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(ready, "banyux-remote-host release daemon failed to listen");
    tokio::time::sleep(Duration::from_millis(120)).await;

    // Regime A: Idle Host Daemon
    let idle_t0 = Instant::now();
    let idle_m0 = sample_proc_metrics(pid);
    tokio::time::sleep(Duration::from_millis(450)).await;
    let idle_m1 = sample_proc_metrics(pid);
    let idle_cpu = cpu_percent_delta(idle_m0, idle_m1, idle_t0.elapsed());
    assert_eq!(
        idle_m1.sysv_shm_count, 0,
        "Idle host must attach 0 MIT-SHM framebuffer segments"
    );
    assert!(
        idle_m1.rss_kib <= 25 * 1024,
        "Idle host RSS ({:.2} MiB) exceeded 25 MiB budget",
        idle_m1.rss_kib as f64 / 1024.0
    );

    // Regime B: Active Shell Only Session
    let hs_t0 = Instant::now();
    let sess = RemoteClientSession::connect_pinned(addr, &client_id, host_id.spki_sha256_hex())
        .await
        .expect("connect mTLS 1.3");
    let handshake_ms = hs_t0.elapsed().as_secs_f64() * 1000.0;
    let ping_rtt_ms = sess.ping_rtt().await.expect("ping").as_secs_f64() * 1000.0;

    let mut shell = sess
        .open_shell(100, 30, "xterm-256color")
        .await
        .expect("open PTY shell");
    shell
        .write_input(b"for i in 1 2 3 4 5; do echo BDR_BENCH_$i; done\n")
        .await
        .unwrap();
    let mut saw_bench = false;
    let mut transcript = String::new();
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        if let Ok(Some(chunk)) =
            tokio::time::timeout(Duration::from_millis(250), shell.next_output()).await
        {
            transcript.push_str(&String::from_utf8_lossy(&chunk));
            if transcript.contains("BDR_BENCH_5") {
                saw_bench = true;
                break;
            }
        }
    }
    assert!(saw_bench, "Shell benchmark loop output missing");
    let shell_m = sample_proc_metrics(pid);
    assert_eq!(
        shell_m.sysv_shm_count, 0,
        "Shell Only mode must NEVER allocate X11 MIT-SHM screen capture segments"
    );
    drop(shell);
    tokio::time::sleep(Duration::from_millis(80)).await;

    // Regime C: Desktop Mode (Static Screen — DirtyTiles)
    let mut dt_stream = sess
        .open_desktop_stream(CodecKind::DirtyTiles, 20, 100)
        .await
        .expect("open DirtyTiles desktop stream");
    let first_frame = tokio::time::timeout(Duration::from_secs(5), dt_stream.next_frame())
        .await
        .expect("initial frame timeout")
        .expect("initial desktop frame");
    assert!(first_frame.width >= 640 && first_frame.height >= 480);

    tokio::time::sleep(Duration::from_millis(100)).await;
    let static_t0 = Instant::now();
    let static_m0 = sample_proc_metrics(pid);
    tokio::time::sleep(Duration::from_millis(450)).await;
    let static_m1 = sample_proc_metrics(pid);
    let static_cpu = cpu_percent_delta(static_m0, static_m1, static_t0.elapsed());

    // Regime D: Desktop Mode (Active Motion — DirtyTiles & OpenH264)
    let motion_t0 = Instant::now();
    let motion_m0 = sample_proc_metrics(pid);
    let mut received_updates = 0usize;
    for step in 0..10u32 {
        draw_solid_rect_on_x11_root(
            (40 + step * 35) as i32,
            (40 + step * 20) as i32,
            220,
            150,
            if step % 2 == 0 {
                0x0038_BDF8
            } else {
                0x0025_63EB
            },
        )
        .unwrap();
        if let Ok(Some(_)) =
            tokio::time::timeout(Duration::from_millis(150), dt_stream.next_frame()).await
        {
            received_updates += 1;
        }
    }
    let motion_elapsed = motion_t0.elapsed();
    let motion_m1 = sample_proc_metrics(pid);
    let motion_cpu = cpu_percent_delta(motion_m0, motion_m1, motion_elapsed);
    assert!(
        received_updates >= 5,
        "Expected motion frames during X11 draw"
    );
    drop(dt_stream);
    tokio::time::sleep(Duration::from_millis(120)).await;

    // Also measure OpenH264 active stream RSS
    let mut h264_stream = sess
        .open_desktop_stream(CodecKind::OpenH264, 20, 100)
        .await
        .expect("open OpenH264 desktop stream");
    let _ = tokio::time::timeout(Duration::from_secs(5), h264_stream.next_frame())
        .await
        .expect("OpenH264 initial frame timeout")
        .expect("OpenH264 initial frame");
    let h264_m = sample_proc_metrics(pid);
    drop(h264_stream);

    // Regime E: Post-Disconnect Teardown & Zero-Leak Verification
    sess.close().await;
    tokio::time::sleep(Duration::from_millis(220)).await;
    let post_m = sample_proc_metrics(pid);
    assert_eq!(
        post_m.sysv_shm_count, 0,
        "Post-disconnect host must retain 0 System V MIT-SHM segments"
    );

    let _ = child.kill();
    let _ = child.wait();

    println!("\nBDR_BENCHMARK_TABLE_START");
    println!(
        "Binary Sizes (Stripped Release): host={} KiB | cli={} KiB | gtk={} KiB",
        host_size_kib, cli_size_kib, gtk_size_kib
    );
    println!(
        "Latency (Loopback TLS 1.3 mTLS): handshake={:.2} ms | ping_rtt={:.3} ms",
        handshake_ms, ping_rtt_ms
    );
    println!(
        "Regime A (Idle Host): RSS={:.2} MiB | CPU={:.2}% | Threads={} | FDs={} | SHM={}",
        idle_m1.rss_kib as f64 / 1024.0,
        idle_cpu,
        idle_m1.threads,
        idle_m1.fd_count,
        idle_m1.sysv_shm_count
    );
    println!(
        "Regime B (Active Shell Only): RSS={:.2} MiB | Threads={} | FDs={} | SHM={}",
        shell_m.rss_kib as f64 / 1024.0,
        shell_m.threads,
        shell_m.fd_count,
        shell_m.sysv_shm_count
    );
    println!(
        "Regime C (Desktop Static 1280x720 DirtyTiles): RSS={:.2} MiB | Static_CPU={:.2}% | SHM={}",
        static_m1.rss_kib as f64 / 1024.0,
        static_cpu,
        static_m1.sysv_shm_count
    );
    println!(
        "Regime D1 (Desktop Active Motion DirtyTiles): RSS={:.2} MiB | Active_CPU={:.2}% | Updates={}",
        motion_m1.rss_kib as f64 / 1024.0,
        motion_cpu,
        received_updates
    );
    println!(
        "Regime D2 (Desktop Stream 1280x720 OpenH264): RSS={:.2} MiB | HWM={:.2} MiB",
        h264_m.rss_kib as f64 / 1024.0,
        h264_m.hwm_kib as f64 / 1024.0
    );
    println!(
        "Regime E (Post-Disconnect Cleanup): RSS={:.2} MiB | FDs={} | SHM={}",
        post_m.rss_kib as f64 / 1024.0,
        post_m.fd_count,
        post_m.sysv_shm_count
    );
    println!("BDR_BENCHMARK_TABLE_END\n");
}

#[test]
fn complete_documentation_and_audit_report_suite_is_present_and_substantive() {
    let root = repo_root();
    let required_docs = [
        "README.md",
        "SECURITY.md",
        "CONTRIBUTING.md",
        "docs/architecture.md",
        "docs/protocol.md",
        "docs/security.md",
        "docs/network-model.md",
        "docs/pairing.md",
        "docs/desktop-backends.md",
        "docs/resource-budget.md",
        "docs/roadmap.md",
        "docs/superpowers/reports/2026-12-07-banyux-desktop-remote-audit-report.md",
    ];

    for rel in required_docs {
        let p = root.join(rel);
        let content = fs::read_to_string(&p)
            .unwrap_or_else(|_| panic!("Required documentation file missing: {rel}"));
        assert!(
            content.len() >= 600,
            "Documentation file '{rel}' must be substantive (got {} bytes)",
            content.len()
        );
        assert!(
            !content.contains("TODO:") && !content.contains("TBD"),
            "Documentation file '{rel}' must not contain unfinished TODO/TBD placeholders"
        );
    }
}
