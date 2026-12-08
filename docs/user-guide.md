# Panduan Pengguna BANYUX Desktop Remote (Linux & Android `v0.1.0`)

Panduan ini menjelaskan cara mengakses terminal (`Shell Only`), desktop grafis (`Desktop Mode`), dan transfer file laptop **Arch Linux / BANYUX OS** dari **HP Android** maupun laptop lain — baik saat satu Wi-Fi di rumah/kos maupun lintas jaringan dari kampus/luar kota.

---

## 1. Persiapan 1x di Laptop Linux (Host)

Semua perintah dijalankan sebagai **user biasa** (jangan pakai `sudo` / `root`).

### A. Untuk Koneksi Lintas Jaringan (Kampus / Data Seluler via Tailscale — Opsi A)
1. Pasang dan aktifkan Tailscale di laptop satu kali:
   ```bash
   sudo pacman -S tailscale          # Arch Linux
   # atau di Ubuntu / BANYUX OS: curl -fsSL https://tailscale.com/install.sh | sh
   sudo systemctl enable --now tailscaled
   sudo tailscale up
   ```
2. Cek IP Tailscale (`100.x.y.z`) dan IP Wi-Fi LAN (`192.168.x.y`) laptop:
   ```bash
   tailscale ip -4
   ip -4 addr show
   ```
   *(Service `tailscaled` di Linux memakai `systemd` sehingga otomatis menyala setiap laptop dinyalakan dengan pemakaian RAM idle sangat kecil).*

### B. Aktifkan `banyux-remote-host`
Bind ke IP Tailscale (dan opsional IP Wi-Fi LAN rumah/kos agar saat di kos koneksi otomatis lewat Wi-Fi lokal tanpa overhead internet):
```bash
banyux-remote-host enable \
  --bind 100.101.2.3:49420 \
  --bind 192.168.1.20:49420 \
  --receive-dir "$HOME/Downloads" \
  --share-dir "$HOME/Public"
```

Agar jalan otomatis saat login desktop:
```bash
systemctl --user enable --now banyux-remote-host.service
```

---

## 2. Instalasi & Pairing 1x di HP Android

1. Pasang APK **`banyux-remote-v0.1.0-debug.apk`** (`dist/android/banyux-remote-v0.1.0-debug.apk`) ke HP Android (`Android 8.0+`):
   ```bash
   adb install -r dist/android/banyux-remote-v0.1.0-debug.apk
   ```
   *(Atau kirim file `.apk` ke HP dan ketuk untuk menginstal).*
2. Pasang aplikasi resmi **Tailscale** dari Play Store / F-Droid di HP dan login ke akun Tailscale yang sama dengan laptop.
3. **Buat Kode Pairing 1x Pakai di Laptop**:
   ```bash
   banyux-remote-host pair-code
   # atau saat menjalankan daemon interaktif:
   banyux-remote-host serve --pair-shell --pair-desktop --pair-files
   ```
   Laptop akan menampilkan kode `XXXX-XXXX` yang berlaku `180` detik.
4. **Pair dari Aplikasi Android `BANYUX Remote`**:
   - Buka tab **Devices** -> kartu **Pair Laptop Baru (Cukup 1x)**.
   - Isi **IP Utama**: `100.101.2.3:49420` (IP Tailscale laptop).
   - Isi **IP Cadangan Opsional**: `192.168.1.20:49420` (IP Wi-Fi kos/rumah).
   - Isi **Kode Pairing**: `XXXX-XXXX` -> ketuk **Mulai Pairing & Verifikasi SAS**.
   - Setujui permintaan pairing di laptop, pastikan **6 karakter SAS** di layar HP sama persis dengan di laptop, lalu ketuk **Cocok & Simpan Host**.

> **Penting:** Kode pairing `XXXX-XXXX` hanya dipakai **satu kali** di awal ini saja. Koneksi harian selanjutnya memakai sertifikat kriptografi **Ed25519 mTLS 1.3** yang tersimpan aman di hardware **Android Keystore (`AES-256-GCM`)** — keluar aplikasi atau restart HP **tidak akan logout**.

---

## 3. Backup Anti-Lockout (`.bdrkey`) — Wajib Dilakukan Setelah Pairing!

Supaya kamu tetap bisa menyambung ke laptop kos walaupun HP tiba-tiba ke-reset, terhapus aplikasinya, atau ganti HP baru saat sedang jauh dari kos:

1. Buka tab **Settings** di aplikasi Android `BANYUX Remote`.
2. Pada kartu **Backup & Restore Anti-Lockout (`.bdrkey`)**, ketuk **Export Backup (`.bdrkey`)**.
3. Buat passphrase minimal `8` karakter (`PBKDF2-HMAC-SHA256` `210.000` iterasi + `ChaCha20-Poly1305`), lalu simpan file `banyux-remote-identity.bdrkey` ke penyimpanan aman / cloud drive pribadimu.
4. Jika suatu hari kamu instal ulang APK di HP baru saat sedang di luar kota, cukup buka **Settings -> Import Backup (`.bdrkey`)**, masukkan passphrase, dan seluruh akses laptop langsung pulih tanpa perlu membuat kode pairing baru di laptop!

---

## 4. Pemakaian Harian (Dari Kos maupun Kampus)

- **Saat di Kos (Wi-Fi Sama)**: Langsung buka **BANYUX Remote** -> ketuk **Shell**, **Desktop**, atau **Files**. Aplikasi otomatis memprioritaskan IP LAN (`192.168.x.y`) dengan latensi `< 5 ms` walau VPN Tailscale di HP sedang mati.
- **Saat di Kampus / Jaringan Seluler**:
  1. Buka **BANYUX Remote**. Jika VPN Tailscale belum aktif, ketuk tombol 1-klik **"Buka Tailscale"** di kartu atas untuk menyalakan VPN.
  2. Kembali ke **BANYUX Remote** dan ketuk **Shell** atau **Desktop**. Aplikasi otomatis terhubung lewat IP Tailscale (`100.x.y.z`).
  3. Saat selesai dan menekan **Putus / Disconnect**, aplikasi menampilkan pengingat 1-klik **"Sesi selesai. Matikan VPN Tailscale?"** sehingga baterai HP tetap hemat dan tidak ada background service yang tertinggal (`0` idle service).

### Kontrol Layar di Tab Desktop
- **Bar Kontrol Atas & Fullscreen**: Ketuk **`⛶ Full`** untuk masuk mode layar penuh imersif (menyembunyikan status bar Android & tab navigasi bawah) atau **`⛶ Normal`** untuk kembali ke mode bertab kapan saja. Default stream mobile berjalan di **`Scale: 75%` (`30 FPS`)** dengan direct `AndroidBitmap` blitting & coalescing antrean (`0` frame basi).
- **Mode Trackpad (Default)**: Geser 1 jari menggerakkan kursor cyan `#38BDF8`, ketuk 1 jari = klik kiri, ketuk-ganda-tahan = drag kiri, ketuk 2 jari = klik kanan, geser 2 jari vertikal = scroll, cubit 2 jari = zoom `1x..4x`.
- **Dock Bawah Permanen (`Keys` + Kolom Keyboard Langsung)**: Selalu tersedia di bagian bawah layar baik saat **Portrait** maupun **Landscape** (dan saat Fullscreen ON/OFF). Ketik teks langsung di kolom bawah lalu tekan **`Kirim`** (tanpa Enter) atau **`↵`** (teks + Enter) menggunakan injeksi atomik `TypeText`/`KeyTap` bebas *auto-repeat*. Saat aplikasi di-minimize, stream video otomatis di-pause (`0%` CPU host & `0 B/s` kuota).
