# BANYUX Desktop Remote v0.1.1

**BANYUX Desktop Remote** (`org.banyux.DesktopRemote` `v0.1.1`) adalah aplikasi remote terminal (`Shell Only`), remote layar penuh (`Desktop Mode`), dan transfer file terenkripsi **Mutual TLS 1.3** super ringan (`~8.3 MiB` RAM saat idle, `~5%` CPU saat streaming) untuk **Linux (`x86_64`)** dan **HP Android (`8.0+`)**.

## Apa yang Baru di v0.1.1

- **Anti-Autorepeat Atomic X11 Typing (`KeyTap` & `TypeText`)**: Menghilangkan bug tombol berulang (`"kurrrrrrsor"`) pada koneksi ber-jitter tinggi dengan mengeksekusi *press + release* dalam satu `XSync` tunggal + antrean input FIFO + non-blocking `fast_cached_session_lock_state()`.
- **Low-Latency `1920x1080` Video Pipeline**: Multi-rect XDamage (`XFixesFetchRegion` dengan penggabungan non-overlapping) tanpa `clone()` `8.3 MB` per frame, strided TurboJPEG (`4:2:0` otomatis untuk area besar), full-frame self-healing resync saat jaringan padat, wakeup `Condvar` instan, coalescing delta frame di Android (`0` frame basi), dan direct `AndroidBitmap_lockPixels` NDK blitting (`Scale: 75%` @ `30 FPS` default).
- **UI Android Dual-Bar + Fullscreen Toggle**: Bar mode atas dilengkapi tombol **`⛶ Full` / `⛶ Normal`**, sementara bagian bawah layar kini memiliki baris **`Keys` permanen** (`CTRL`/`ALT` sticky, `Esc`, `Tab`, `Super`, `Alt+Tab`, `Ctrl+C/V/Z`, panah, `F1..F12`) + **Kolom Keyboard Langsung** baik saat Portrait maupun Landscape.

## Daftar File Release (`v0.1.1`)

| File | Target | Fungsi |
| :--- | :--- | :--- |
| `banyux-desktop-remote_0.1.1_amd64.deb` | **Ubuntu 24.04, BANYUX OS, Debian, Mint** | Paket `.deb` native (`banyux-remote-host`, `banyux-remote`, `banyux-remote-gtk`, unit `systemd --user`, icon & launcher). |
| `banyux-remote-v0.1.1.apk` | **HP Android 8.0+ (`arm64-v8a` & `x86_64`)** | APK Android *release-optimized* (`~6.7 MiB`, sudah di-sign & siap langsung di-install). |
| `banyux-remote-v0.1.1-debug.apk` | **HP Android 8.0+ (Debug Build)** | APK debug dengan simbol diagnostik tambahan. |
| `banyux-desktop-remote-linux-amd64.tar.gz` | **Arch Linux, Fedora, Distro Linux `x86_64` lain** | Bundle portable berisi seluruh binary + `./install.sh` & `./uninstall.sh`. |
| `install.sh` | **Semua Distro Linux `x86_64`** | Script installer otomatis (mengunduh & memverifikasi `.deb` / `.tar.gz` sesuai distro). |
| `INSTALL.md` & `SHA256SUMS` | Dokumentasi & Verifikasi | Panduan instalasi lengkap & checksum SHA-256 seluruh file rilis. |

## Verifikasi Checksum

```bash
sha256sum -c SHA256SUMS --ignore-missing
```
