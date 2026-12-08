# BANYUX Desktop Remote v0.1.1 — Panduan Instalasi (Linux & Android)

Panduan ini menjelaskan aplikasi wajib (**Requirements**) dan cara memasang **BANYUX Desktop Remote** (`v0.1.1`) di laptop Linux (`x86_64`) serta HP Android (`Android 8.0+`).

---

## ⚠️ REQUIREMENTS (WAJIB ADA SEBELUM PASANG)

1. **Tailscale (`WAJIB` untuk Remote Beda Jaringan / Kampus / Kuota Seluler)**:
   - Harus terpasang & login ke **1 akun yang sama** di laptop Linux (`tailscale`) dan di HP Android (aplikasi **Tailscale** dari Play Store / F-Droid).
   - *(Jika hanya dipakai di satu Wi-Fi rumah/kos yang sama, koneksi LAN langsung jalan tanpa VPN).*
2. **Sesi Desktop X11 (`WAJIB` untuk fitur layar penuh *Desktop Mode*)**:
   - Gunakan desktop berbasis **X11 / Xorg** seperti XFCE, GNOME on Xorg, Plasma X11, Cinnamon, MATE, atau i3 (`echo $XDG_SESSION_TYPE` = `x11`).
   - *(Pada Wayland murni, fitur **Shell Terminal** & **File Transfer** tetap berjalan 100%, sedangkan layar Desktop Mode membutuhkan X11 pada `v0.1.x`).*
3. **Paket Runtime Linux (`WAJIB` di Laptop Host / Client GTK4)**:
   - **Ubuntu 24.04 / Debian / BANYUX OS** *(otomatis terpasang jika menggunakan `.deb`)*:
     `libgtk-4-1`, `libvte-2.91-gtk4-0`, `libsecret-1-0`, `libopenh264-7`, `libturbojpeg`, `libzstd1`, `libxtst6`, `libxdamage1`.
   - **Arch Linux**:
     ```bash
     sudo pacman -S gtk4 vte4 libsecret libx11 libxext libxdamage libxfixes libxrandr libxtst openh264 libjpeg-turbo zstd tailscale
     ```
4. **HP Android `8.0+` (Oreo ke atas, `arm64-v8a` / `x86_64`)** untuk memasang `banyux-remote-v0.1.1.apk`.

---

## 1. Instalasi di Laptop Linux

### Opsi A — Ubuntu 24.04 / BANYUX OS / Debian / Linux Mint (`.deb`, Direkomendasikan)

```bash
sha256sum -c SHA256SUMS --ignore-missing
sudo apt update
sudo apt install -y ./banyux-desktop-remote_0.1.1_amd64.deb
```

### Opsi B — Otomatis via `install.sh` (Ubuntu, Arch Linux, Fedora, dll.)

Unduh `install.sh` dari GitHub Release lalu jalankan:
```bash
chmod +x install.sh
sudo ./install.sh
```

### Opsi C — Bundle Portable `.tar.gz` (Arch Linux / Distro Lain)

```bash
tar -xzf banyux-desktop-remote-linux-amd64.tar.gz
cd banyux-desktop-remote-0.1.1-linux-amd64
sudo ./install.sh
```

---

## 2. Instalasi APK di HP Android

1. Unduh **`banyux-remote-v0.1.1.apk`** dari halaman GitHub Release ke HP Android (atau install lewat kabel USB: `adb install -r banyux-remote-v0.1.1.apk`).
2. Pasang aplikasi **Tailscale** dari Play Store / F-Droid di HP dan login ke akun yang sama dengan laptop.

---

## 3. Setup Awal & Pairing Pertama Kali (`Cukup 1x`)

Semua perintah dijalankan sebagai **user biasa** (jangan pakai `sudo` untuk menjalankan `banyux-remote-host`):

```bash
# 1. Nyalakan Tailscale di laptop (1x) & cek IP Tailscale + IP Wi-Fi laptop
sudo systemctl enable --now tailscaled
sudo tailscale up
tailscale ip -4

# 2. Tulis konfigurasi host agar menerima koneksi LAN kos & Tailscale sekaligus
mkdir -p ~/.config/banyux-desktop-remote ~/Public ~/Downloads
cat > ~/.config/banyux-desktop-remote/config.toml <<EOF
schema_version = 1
device_name = "$(hostname)"
remote_access_enabled = true
bind_addresses = ["0.0.0.0:49420"]
allow_all_interfaces = true
default_port = 49420
allow_desktop_when_locked = true
receive_dir = "$HOME/Downloads"
allowed_share_dirs = ["$HOME/Public"]
EOF

# 3. Munculkan kode pairing 1x pakai (XXXX-XXXX)
banyux-remote-host serve --pair-shell
```

Di aplikasi Android **BANYUX Remote** (tab **Devices**):
1. Isi **IP Utama** dengan `<IP_TAILSCALE_LAPTOP>:49420` dan **IP Cadangan** dengan `<IP_WIFI_LAPTOP>:49420`.
2. Masukkan **Kode Pairing** `XXXX-XXXX` -> ketuk **Mulai Pairing & Verifikasi SAS** -> ketik `y` + Enter di terminal laptop -> ketuk **Cocok & Simpan Host** di HP -> tekan `Ctrl+C` di terminal laptop.
3. Aktifkan izin penuh (`Shell` + `Desktop Mode` + `File Transfer` + `Clipboard` = `63`) dan jalankan otomatis di background via `systemd --user`:
   ```bash
   sed -i 's/= 25$/= 63/' ~/.config/banyux-desktop-remote/permissions.toml
   systemctl --user enable --now banyux-remote-host.service
   ```
4. Buka tab **Settings** di aplikasi Android -> **Export Backup (`.bdrkey`)** agar akses tetap aman walau HP pernah di-reset saat jauh dari laptop.
