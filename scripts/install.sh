#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Mukutist
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
PREFIX="/usr"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prefix)
      if [[ $# -lt 2 ]]; then
        echo "--prefix requires a path argument" >&2
        exit 2
      fi
      PREFIX="$2"
      shift 2
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

REL_DIR="${REPO_ROOT}/target/release"
for bin in banyux-remote-host banyux-remote banyux-remote-gtk; do
  if [[ ! -f "${REL_DIR}/${bin}" ]]; then
    echo "Missing release binary '${REL_DIR}/${bin}'. Build --release --features gtk-ui first." >&2
    exit 1
  fi
done

install -Dm755 "${REL_DIR}/banyux-remote-host" "${PREFIX}/bin/banyux-remote-host"
install -Dm755 "${REL_DIR}/banyux-remote" "${PREFIX}/bin/banyux-remote"
install -Dm755 "${REL_DIR}/banyux-remote-gtk" "${PREFIX}/bin/banyux-remote-gtk"

install -Dm644 \
  "${REPO_ROOT}/packaging/systemd/banyux-remote-host.service" \
  "${PREFIX}/lib/systemd/user/banyux-remote-host.service"

install -Dm644 \
  "${REPO_ROOT}/apps/desktop-client/resources/org.banyux.DesktopRemote.desktop" \
  "${PREFIX}/share/applications/org.banyux.DesktopRemote.desktop"
if [[ "${PREFIX}" != "/usr" && "${PREFIX}" != */usr ]]; then
  sed -i "s|^Exec=banyux-remote-gtk|Exec=${PREFIX}/bin/banyux-remote-gtk|g" \
    "${PREFIX}/share/applications/org.banyux.DesktopRemote.desktop"
  sed -i "s|^TryExec=banyux-remote-gtk|TryExec=${PREFIX}/bin/banyux-remote-gtk|g" \
    "${PREFIX}/share/applications/org.banyux.DesktopRemote.desktop"
fi

ICON_SRC="${REPO_ROOT}/apps/desktop-client/resources/icons/hicolor"
install -Dm644 \
  "${ICON_SRC}/scalable/apps/org.banyux.DesktopRemote.svg" \
  "${PREFIX}/share/icons/hicolor/scalable/apps/org.banyux.DesktopRemote.svg"

for sz in 16x16 24x24 32x32 48x48 64x64 128x128 256x256 512x512; do
  install -Dm644 \
    "${ICON_SRC}/${sz}/apps/org.banyux.DesktopRemote.png" \
    "${PREFIX}/share/icons/hicolor/${sz}/apps/org.banyux.DesktopRemote.png"
done

echo "Installed BANYUX Desktop Remote to ${PREFIX} (host service remains disabled by default)."
