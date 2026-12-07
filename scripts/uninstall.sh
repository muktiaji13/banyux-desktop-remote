#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Mukutist
set -euo pipefail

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

rm -f \
  "${PREFIX}/bin/banyux-remote-host" \
  "${PREFIX}/bin/banyux-remote" \
  "${PREFIX}/bin/banyux-remote-gtk" \
  "${PREFIX}/lib/systemd/user/banyux-remote-host.service" \
  "${PREFIX}/share/applications/org.banyux.DesktopRemote.desktop" \
  "${PREFIX}/share/icons/hicolor/scalable/apps/org.banyux.DesktopRemote.svg"

for sz in 16x16 24x24 32x32 48x48 64x64 128x128 256x256 512x512; do
  rm -f "${PREFIX}/share/icons/hicolor/${sz}/apps/org.banyux.DesktopRemote.png"
done

echo "Uninstalled BANYUX Desktop Remote from ${PREFIX}."
