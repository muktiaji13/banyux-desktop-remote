#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Mukutist
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export ANDROID_SDK_ROOT="${ANDROID_SDK_ROOT:-$HOME/.android-sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_SDK_ROOT/ndk/26.1.10909125}"

TOOLCHAIN_BIN="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
if [[ ! -d "$TOOLCHAIN_BIN" ]]; then
    echo "ERROR: Android NDK toolchain not found at $TOOLCHAIN_BIN. Run scripts/setup-android-sdk.sh first." >&2
    exit 1
fi

export PATH="$TOOLCHAIN_BIN:$PATH"
export CARGO_BUILD_JOBS=1

# NDK API 26 (Android 8.0+) compilers and linkers
export CC_aarch64_linux_android="$TOOLCHAIN_BIN/aarch64-linux-android26-clang"
export CXX_aarch64_linux_android="$TOOLCHAIN_BIN/aarch64-linux-android26-clang++"
export AR_aarch64_linux_android="$TOOLCHAIN_BIN/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TOOLCHAIN_BIN/aarch64-linux-android26-clang"

export CC_x86_64_linux_android="$TOOLCHAIN_BIN/x86_64-linux-android26-clang"
export CXX_x86_64_linux_android="$TOOLCHAIN_BIN/x86_64-linux-android26-clang++"
export AR_x86_64_linux_android="$TOOLCHAIN_BIN/llvm-ar"
export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$TOOLCHAIN_BIN/x86_64-linux-android26-clang"

CARGO_HOME_DIR="${CARGO_HOME:-$HOME/.cargo}"
RUSTUP_HOME_DIR="${RUSTUP_HOME:-$HOME/.rustup}"
export RUSTFLAGS="-C debuginfo=0 -C strip=symbols --remap-path-prefix=${REPO_ROOT}=. --remap-path-prefix=${CARGO_HOME_DIR}=/cargo --remap-path-prefix=${RUSTUP_HOME_DIR}=/rustup --remap-path-prefix=${HOME}=~"

build_target() {
    local rust_triple="$1"
    local android_abi="$2"
    local out_dir="$REPO_ROOT/android/app/src/main/jniLibs/$android_abi"

    echo "[BANYUX-Android] Cross-compiling remote-android-ffi for $rust_triple ($android_abi)..."
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" \
        --release \
        -p remote-android-ffi \
        --target "$rust_triple"

    mkdir -p "$out_dir"
    local so_src="$REPO_ROOT/target/$rust_triple/release/libbanyux_remote_jni.so"
    local so_dst="$out_dir/libbanyux_remote_jni.so"
    cp "$so_src" "$so_dst"
    "$TOOLCHAIN_BIN/llvm-strip" --strip-unneeded "$so_dst"
    ls -lh "$so_dst"
}

build_target "aarch64-linux-android" "arm64-v8a"
build_target "x86_64-linux-android" "x86_64"

echo "[BANYUX-Android] Multi-ABI JNI libraries built and stripped cleanly."
