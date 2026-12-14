# BANYUX Desktop Remote v0.1.3

**BANYUX Desktop Remote** (`org.banyux.DesktopRemote` `v0.1.3`) adalah aplikasi remote terminal (`Shell Only`), remote fullscreen (`Desktop Mode`), dan transfer file terenkripsi **Mutual TLS 1.3** ringan (`~8.3 MiB` RAM saat idle, `~5%` CPU saat streaming) untuk **Linux (`x86_64`)** dan **HP Android (`8.0+`)**.

## Apa yang Baru di v0.1.3

- **Perbaikan Tampilan VM & Resolusi Rendah:** `Stack` diset non-homogeneous (`hhomogeneous = false`, `vhomogeneous = false`), top navigation bar memakai horizontal scroll ringan, label panjang di Devices/Settings/Transfer dibungkus/di-ellipsize agar tidak memaksa lebar window melewati layar VM, serta dukungan toggle fullscreen `F11`.
- **Sinkronisasi Multi-Halaman:** Halaman Settings dan Transfer dibungkus ke `ScrolledWindow` vertikal agar tetap nyaman di laptop 720p atau VM `1024x768`.

## Daftar File Release (`v0.1.3`)

| File | Target | Fungsi |
| :--- | :--- | :--- |
| `banyux-desktop-remote_0.1.3_amd64.deb` | **Ubuntu 24.04, BANYUX OS, Debian, Mint** | Paket `.deb` native (`banyux-remote-host`, `banyux-remote`, `banyux-remote-gtk`, unit `systemd --user`, icon & launcher). |
| `banyux-remote-v0.1.3.apk` | **HP Android 8.0+ (`arm64-v8a` & `x86_64`)** | APK Android *release-optimized* (sudah di-sign & siap langsung di-install). |
| `banyux-remote-v0.1.3-debug.apk` | **HP Android 8.0+ (Debug Build)** | APK debug dengan simbol diagnostik tambahan. |
| `banyux-desktop-remote-linux-amd64.tar.gz` | **Arch Linux, Fedora, Distro Linux `x86_64` lain** | Bundle portable berisi seluruh binary + `./install.sh` & `./uninstall.sh`. |
| `install.sh` | **Semua Distro Linux `x86_64`** | Script installer otomatis (mendownload & memverifikasi `.deb` / `.tar.gz` sesuai distro). |
| `INSTALL.md` & `SHA256SUMS` | Dokumentasi & Verifikasi | Panduan instalasi lengkap & checksum SHA-256 seluruh file rilis. |

## Verifikasi Checksum

```bash
sha256sum -c SHA256SUMS --ignore-missing
```
