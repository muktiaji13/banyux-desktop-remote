#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Mukutist
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export JAVA_HOME="${JAVA_HOME:-/usr/lib/jvm/java-17-openjdk}"
export ANDROID_SDK_ROOT="${ANDROID_SDK_ROOT:-$HOME/.android-sdk}"
export ANDROID_HOME="$ANDROID_SDK_ROOT"

if [[ -z "${GRADLE_USER_HOME:-}" && -d "/home/mukti/Projects/AppSamsul/.gradle-home" ]]; then
    export GRADLE_USER_HOME="/home/mukti/Projects/AppSamsul/.gradle-home"
fi

echo "sdk.dir=$ANDROID_SDK_ROOT" > "$REPO_ROOT/android/local.properties"

# 1. Cross-compile / refresh multi-ABI Rust JNI libraries (CARGO_BUILD_JOBS=1)
bash "$REPO_ROOT/scripts/build-android-rust.sh"

# 2. Run JVM unit tests + assemble Debug & Release APKs (--no-daemon for 0 idle RAM)
OFFLINE_FLAG=()
if [[ -d "${GRADLE_USER_HOME:-}" ]]; then
    OFFLINE_FLAG=(--offline)
fi

cd "$REPO_ROOT/android"
./gradlew testDebugUnitTest assembleDebug assembleRelease --no-daemon "${OFFLINE_FLAG[@]}"

# 3. Stage versioned APK deliverables into dist/android/
DIST_DIR="$REPO_ROOT/dist/android"
mkdir -p "$DIST_DIR"

cp "$REPO_ROOT/android/app/build/outputs/apk/debug/app-debug.apk" \
   "$DIST_DIR/banyux-remote-v0.1.0-debug.apk"
cp "$REPO_ROOT/android/app/build/outputs/apk/release/app-release-unsigned.apk" \
   "$DIST_DIR/banyux-remote-v0.1.0-release-unsigned.apk"

echo "[BANYUX-Android] APKs staged in $DIST_DIR:"
ls -lh "$DIST_DIR"
