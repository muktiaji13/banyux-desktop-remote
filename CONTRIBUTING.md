# Contributing to BANYUX Desktop Remote

Thank you for contributing to **BANYUX Desktop Remote** (`org.banyux.DesktopRemote`). All contributions are licensed under **GPL-3.0-or-later**.

---

## Engineering & Quality Standards

1. **Strict Test-Driven Development (`RED -> GREEN -> REFACTOR`)**
   - Every feature, protocol message, or bug fix must begin with an automated failing test in `tests/` or crate unit tests before production code is added.
2. **Zero Panic Policy in Production Source**
   - Production library and binary files (`crates/**/src/**/*.rs` and `apps/**/src/**/*.rs`) must contain **`0` `.unwrap()`** and **`0` `.expect()`** calls. This invariant is enforced automatically by `tests/stage9_benchmark_and_security_audit_tests.rs`.
3. **Zero Clippy Warnings & Rust 1.78 MSRV**
   - All pull requests must pass:
     ```bash
     cargo fmt --all -- --check
     cargo clippy --all-features --all-targets -- -D warnings
     xvfb-run -a cargo test --features gtk-ui -- --test-threads=1
     ```
4. **Lightweight & Lazy Resource Allocation**
   - Never introduce periodic idle polling timers in `banyux-remote-gtk` or `banyux-remote-host`.
   - `Shell Only` sessions must never initialize X11 screen capture, System V MIT-SHM buffers, or video encoders.
   - `Desktop Mode` must tear down MIT-SHM (`IPC_RMID`), codec contexts, and X11 `XTest` depressed keys/buttons deterministically via Rust `Drop` guards upon stream stop or disconnect.
5. **Security & Privacy Boundaries**
   - Never run or request root privileges (`geteuid() == 0`), never auto-enable background services in packaging scripts, and always remap build paths (`--remap-path-prefix` / `-ffile-prefix-map`) in release builds so developer home directories are never embedded in binaries.
6. **Honest Platform Claims**
   - Do not add silent black-screen fallbacks for unsupported display servers (such as Wayland Desktop Mode in `v0.1.0`) or unmeasured performance claims. Benchmark resource changes on real hardware using `stage9_benchmark_and_security_audit_tests`.
