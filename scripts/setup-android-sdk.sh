#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Mukutist
set -euo pipefail

export JAVA_HOME="${JAVA_HOME:-/usr/lib/jvm/java-17-openjdk}"
export ANDROID_SDK_ROOT="${ANDROID_SDK_ROOT:-$HOME/.android-sdk}"
export ANDROID_HOME="$ANDROID_SDK_ROOT"

mkdir -p "$ANDROID_SDK_ROOT"

# 1. Reuse existing local Android SDK packages if present on developer workstation, otherwise fetch via cmdline-tools
LOCAL_SEED_SDK="/home/mukti/Projects/AppSamsul/.android-sdk"
if [[ -d "$LOCAL_SEED_SDK/platforms" && -d "$LOCAL_SEED_SDK/build-tools" ]]; then
    for sub in cmdline-tools platform-tools build-tools platforms licenses; do
        if [[ -e "$LOCAL_SEED_SDK/$sub" && ! -e "$ANDROID_SDK_ROOT/$sub" ]]; then
            ln -s "$LOCAL_SEED_SDK/$sub" "$ANDROID_SDK_ROOT/$sub"
        fi
    done
    echo "[BANYUX-Android] Linked pre-installed Android SDK components into $ANDROID_SDK_ROOT"
else
    export SDKMANAGER_OPTS="-Xmx512m -XX:MaxMetaspaceSize=192m"
    CMDLINE_ZIP_URL="https://dl.google.com/android/repository/commandlinetools-linux-11076708_latest.zip"
    CMDLINE_DIR="$ANDROID_SDK_ROOT/cmdline-tools/latest"
    SDKMANAGER="$CMDLINE_DIR/bin/sdkmanager"
    if [[ ! -x "$SDKMANAGER" ]]; then
        mkdir -p "$ANDROID_SDK_ROOT/cmdline-tools"
        TMP_ZIP="$(mktemp /tmp/bdr-cmdline-tools.XXXXXX.zip)"
        TMP_EXTRACT="$(mktemp -d /tmp/bdr-cmdline-extract.XXXXXX)"
        curl -fL --retry 3 -o "$TMP_ZIP" "$CMDLINE_ZIP_URL"
        unzip -q "$TMP_ZIP" -d "$TMP_EXTRACT"
        mv "$TMP_EXTRACT/cmdline-tools" "$CMDLINE_DIR"
        rm -rf "$TMP_ZIP" "$TMP_EXTRACT"
    fi
    yes | "$SDKMANAGER" --sdk_root="$ANDROID_SDK_ROOT" --licenses >/dev/null || true
    for pkg in "platform-tools" "platforms;android-34" "build-tools;34.0.0"; do
        yes | "$SDKMANAGER" --sdk_root="$ANDROID_SDK_ROOT" "$pkg"
    done
fi

# 2. Provision Android NDK 26.1.10909125 (r26b) API 26 Bionic sysroot + LLVM wrappers
NDK_DIR="$ANDROID_SDK_ROOT/ndk/26.1.10909125"
PREBUILT_DIR="$NDK_DIR/toolchains/llvm/prebuilt/linux-x86_64"
SYSROOT_DIR="$PREBUILT_DIR/sysroot"
BIN_DIR="$PREBUILT_DIR/bin"

if [[ ! -x "$BIN_DIR/aarch64-linux-android26-clang" || ! -f "$SYSROOT_DIR/usr/lib/aarch64-linux-android/26/libc.so" ]]; then
    echo "[BANYUX-Android] Extracting Android NDK r26b (26.1.10909125) API-26 Bionic sysroot via parallel HTTP Range..."
    mkdir -p "$PREBUILT_DIR" "$BIN_DIR"
    python3 - "$NDK_DIR" <<'PY'
import concurrent.futures
import os
import struct
import sys
import urllib.request
import zlib

ndk_dir = sys.argv[1]
url = "https://dl.google.com/android/repository/android-ndk-r26b-linux.zip"

req_head = urllib.request.Request(url, method="HEAD")
with urllib.request.urlopen(req_head, timeout=30) as resp:
    total_len = int(resp.headers.get("Content-Length") or resp.headers.get("x-identity-content-length"))

tail_size = min(total_len, 6 * 1024 * 1024)
req_tail = urllib.request.Request(url, headers={"Range": f"bytes={total_len - tail_size}-{total_len - 1}"})
tail = urllib.request.urlopen(req_tail, timeout=60).read()

eocd_pos = tail.rfind(b"PK\x05\x06")
if eocd_pos < 0:
    raise RuntimeError("ZIP EOCD not found in NDK archive")
_, _, _, _, total_entries, cd_size, cd_offset, _ = struct.unpack("<4sHHHHIIH", tail[eocd_pos:eocd_pos + 22])

if cd_offset >= total_len - tail_size:
    start = cd_offset - (total_len - tail_size)
    cd = tail[start:start + cd_size]
else:
    req_cd = urllib.request.Request(url, headers={"Range": f"bytes={cd_offset}-{cd_offset + cd_size - 1}"})
    cd = urllib.request.urlopen(req_cd, timeout=60).read()

wanted = []
pos = 0
while pos < len(cd):
    (
        sig, _vm, _vn, _flg, comp, _mt, _md, _crc,
        csize, usize, nlen, elen, clen, _dsk, _ia, eattr, lhoff
    ) = struct.unpack("<4sHHHHHHIIIHHHHHII", cd[pos:pos + 46])
    name = cd[pos + 46:pos + 46 + nlen].decode("utf-8")
    pos += 46 + nlen + elen + clen
    if name.endswith("/"):
        continue
    rel = name[len("android-ndk-r26b/"):] if name.startswith("android-ndk-r26b/") else name

    keep = False
    if rel == "source.properties":
        keep = True
    elif rel.startswith("toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/include/"):
        keep = True
    elif rel.startswith("toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/aarch64-linux-android/"):
        tail_rel = rel.split("aarch64-linux-android/", 1)[1]
        if "/" not in tail_rel or tail_rel.startswith("26/"):
            keep = True
    elif rel.startswith("toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/x86_64-linux-android/"):
        tail_rel = rel.split("x86_64-linux-android/", 1)[1]
        if "/" not in tail_rel or tail_rel.startswith("26/"):
            keep = True
    elif "/lib/clang/" in rel and (
        rel.endswith("libunwind.a")
        or rel.endswith("libclang_rt.builtins-aarch64-android.a")
        or rel.endswith("libclang_rt.builtins-x86_64-android.a")
    ):
        keep = True

    if keep:
        is_symlink = ((eattr >> 16) & 0o170000) == 0o120000
        wanted.append((rel, comp, csize, usize, lhoff, is_symlink))

total_bytes_dl = sum(x[2] for x in wanted)
print(f"[BANYUX-Android] Downloading {len(wanted)} NDK sysroot entries ({total_bytes_dl / (1024*1024):.2f} MiB compressed)...")

# Coalesce nearby byte ranges into <= 256 KiB batches to minimize HTTP round-trips
wanted.sort(key=lambda x: x[4])
batches = []
cur_batch = []
cur_start = 0
cur_end = 0
for item in wanted:
    item_start = item[4]
    item_end = item[4] + 30 + len(item[0].encode("utf-8")) + 256 + item[2]
    if not cur_batch:
        cur_batch = [item]
        cur_start = item_start
        cur_end = item_end
    elif item_start - cur_end <= 65536 and (item_end - cur_start) <= 524288:
        cur_batch.append(item)
        cur_end = max(cur_end, item_end)
    else:
        batches.append((cur_start, min(cur_end, total_len - 1), cur_batch))
        cur_batch = [item]
        cur_start = item_start
        cur_end = item_end
if cur_batch:
    batches.append((cur_start, min(cur_end, total_len - 1), cur_batch))

print(f"[BANYUX-Android] Fetching in {len(batches)} coalesced HTTP Range batches (8 workers)...")

def fetch_and_extract(batch):
    b_start, b_end, items = batch
    for attempt in range(4):
        try:
            req = urllib.request.Request(url, headers={"Range": f"bytes={b_start}-{b_end}"})
            chunk = urllib.request.urlopen(req, timeout=60).read()
            break
        except Exception:
            if attempt == 3:
                raise
    for rel, comp, csize, _usize, lhoff, is_symlink in items:
        local_off = lhoff - b_start
        sig, _v, _f, _c, _mt, _md, _crc, _cs, _us, nlen, elen = struct.unpack(
            "<4sHHHHHIIIHH", chunk[local_off:local_off + 30]
        )
        assert sig == b"PK\x03\x04", f"Bad local header for {rel}"
        data_start = local_off + 30 + nlen + elen
        data_end = data_start + csize
        if data_end > len(chunk):
            req2 = urllib.request.Request(
                url, headers={"Range": f"bytes={b_start + data_start}-{b_start + data_end - 1}"}
            )
            raw_comp = urllib.request.urlopen(req2, timeout=60).read()
        else:
            raw_comp = chunk[data_start:data_end]

        if comp == 0:
            raw = raw_comp
        elif comp == 8:
            raw = zlib.decompress(raw_comp, -zlib.MAX_WBITS)
        else:
            raise RuntimeError(f"Unsupported zip compression {comp} for {rel}")

        dst = os.path.join(ndk_dir, rel)
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        if os.path.lexists(dst):
            os.unlink(dst)
        if is_symlink:
            os.symlink(raw.decode("utf-8"), dst)
        else:
            with open(dst, "wb") as f:
                f.write(raw)

done = 0
with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
    for _ in pool.map(fetch_and_extract, batches):
        done += 1
        if done % 25 == 0 or done == len(batches):
            print(f"[BANYUX-Android] Extracted batch {done}/{len(batches)}")
PY

    # Assemble Clang resource-dir & wrapper drivers pointing to system Clang + rust-lld + NDK r26b sysroot
    HOST_CLANG_INCLUDE="$(clang -print-resource-dir)/include"
    RUST_SYSROOT="$(rustc --print sysroot)"
    RUST_LLD="$(find "$RUST_SYSROOT" -name "ld.lld" | head -n 1)"
    if [[ -z "$RUST_LLD" ]]; then
        echo "ERROR: ld.lld not found inside rustc sysroot ($RUST_SYSROOT)" >&2
        exit 1
    fi

    NDK_CLANG_RES="$PREBUILT_DIR/clang-res"
    mkdir -p "$NDK_CLANG_RES/lib/aarch64-unknown-linux-android26" \
             "$NDK_CLANG_RES/lib/x86_64-unknown-linux-android26"
    ln -sfn "$HOST_CLANG_INCLUDE" "$NDK_CLANG_RES/include"

    AARCH64_BUILTINS="$(find "$PREBUILT_DIR/lib/clang" -name "libclang_rt.builtins-aarch64-android.a" | head -n 1)"
    X86_64_BUILTINS="$(find "$PREBUILT_DIR/lib/clang" -name "libclang_rt.builtins-x86_64-android.a" | head -n 1)"
    AARCH64_UNWIND_DIR="$(dirname "$(find "$PREBUILT_DIR/lib/clang" -path "*/aarch64/libunwind.a" | head -n 1)")"
    X86_64_UNWIND_DIR="$(dirname "$(find "$PREBUILT_DIR/lib/clang" -path "*/x86_64/libunwind.a" | head -n 1)")"

    cp "$AARCH64_BUILTINS" "$NDK_CLANG_RES/lib/aarch64-unknown-linux-android26/libclang_rt.builtins.a"
    cp "$X86_64_BUILTINS" "$NDK_CLANG_RES/lib/x86_64-unknown-linux-android26/libclang_rt.builtins.a"

    cat <<EOF > "$BIN_DIR/aarch64-linux-android26-clang"
#!/usr/bin/env bash
exec /usr/bin/clang --target=aarch64-linux-android26 \\
    --sysroot="$SYSROOT_DIR" \\
    -resource-dir "$NDK_CLANG_RES" \\
    --ld-path="$RUST_LLD" \\
    -L"$AARCH64_UNWIND_DIR" \\
    -Wno-unused-command-line-argument "\$@"
EOF
    cat <<EOF > "$BIN_DIR/aarch64-linux-android26-clang++"
#!/usr/bin/env bash
exec /usr/bin/clang++ --target=aarch64-linux-android26 \\
    --sysroot="$SYSROOT_DIR" \\
    -resource-dir "$NDK_CLANG_RES" \\
    --ld-path="$RUST_LLD" \\
    -L"$AARCH64_UNWIND_DIR" \\
    -Wno-unused-command-line-argument "\$@"
EOF
    cat <<EOF > "$BIN_DIR/x86_64-linux-android26-clang"
#!/usr/bin/env bash
exec /usr/bin/clang --target=x86_64-linux-android26 \\
    --sysroot="$SYSROOT_DIR" \\
    -resource-dir "$NDK_CLANG_RES" \\
    --ld-path="$RUST_LLD" \\
    -L"$X86_64_UNWIND_DIR" \\
    -Wno-unused-command-line-argument "\$@"
EOF
    cat <<EOF > "$BIN_DIR/x86_64-linux-android26-clang++"
#!/usr/bin/env bash
exec /usr/bin/clang++ --target=x86_64-linux-android26 \\
    --sysroot="$SYSROOT_DIR" \\
    -resource-dir "$NDK_CLANG_RES" \\
    --ld-path="$RUST_LLD" \\
    -L"$X86_64_UNWIND_DIR" \\
    -Wno-unused-command-line-argument "\$@"
EOF
    ln -sfn /usr/bin/llvm-ar "$BIN_DIR/llvm-ar"
    ln -sfn /usr/bin/llvm-strip "$BIN_DIR/llvm-strip"
    chmod +x "$BIN_DIR/aarch64-linux-android26-clang" \
             "$BIN_DIR/aarch64-linux-android26-clang++" \
             "$BIN_DIR/x86_64-linux-android26-clang" \
             "$BIN_DIR/x86_64-linux-android26-clang++"
fi

echo "[BANYUX-Android] Adding Rust Android targets..."
rustup target add aarch64-linux-android x86_64-linux-android

echo "[BANYUX-Android] Android SDK + NDK 26.1.10909125 toolchain ready at $ANDROID_SDK_ROOT"
