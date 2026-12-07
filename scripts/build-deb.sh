#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Mukutist
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
PKG_NAME="banyux-desktop-remote"
PKG_VER="0.1.0"
ARCH_DEB="amd64"

CARGO_HOME_DIR="${CARGO_HOME:-${HOME}/.cargo}"
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=${REPO_ROOT}=/build/${PKG_NAME} -ffile-prefix-map=${HOME}=/user"
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=${REPO_ROOT}=/build/${PKG_NAME} --remap-path-prefix=${CARGO_HOME_DIR}=/cargo --remap-path-prefix=${HOME}=/user"

echo "[1/3] Building stripped release binaries (with path remapping)..."
cargo build \
  --manifest-path "${REPO_ROOT}/Cargo.toml" \
  --release \
  --offline \
  -p banyux-remote-host \
  --bins \
  -j 1

cargo build \
  --manifest-path "${REPO_ROOT}/Cargo.toml" \
  --release \
  --offline \
  -p banyux-desktop-client \
  --bins \
  --features gtk-ui \
  -j 1

for bin in banyux-remote-host banyux-remote banyux-remote-gtk; do
  strip --strip-unneeded "${REPO_ROOT}/target/release/${bin}"
done

OUT_DIR="${REPO_ROOT}/target/release-assets/v${PKG_VER}"
STAGE_DIR="${REPO_ROOT}/target/deb-staging/${PKG_NAME}_${PKG_VER}_${ARCH_DEB}"
rm -rf "${STAGE_DIR}"
mkdir -p "${STAGE_DIR}/DEBIAN" "${OUT_DIR}"

echo "[2/3] Staging package filesystem..."
bash "${SCRIPT_DIR}/install.sh" --prefix "${STAGE_DIR}/usr"
install -Dm644 \
  "${REPO_ROOT}/packaging/debian/copyright" \
  "${STAGE_DIR}/usr/share/doc/${PKG_NAME}/copyright"

INSTALLED_KB="$(du -sk "${STAGE_DIR}/usr" | awk '{print $1}')"

cat > "${STAGE_DIR}/DEBIAN/control" <<EOF
Package: ${PKG_NAME}
Version: ${PKG_VER}
Section: net
Priority: optional
Architecture: ${ARCH_DEB}
Installed-Size: ${INSTALLED_KB}
Depends: libc6, libgtk-4-1, libvte-2.91-gtk4-0, libsecret-1-0, libsecret-tools, libx11-6, libxext6, libxdamage1, libxfixes3, libxrandr2, libxtst6, libopenh264-7 | libopenh264-6, libturbojpeg0, libzstd1
Maintainer: Mukutist <banyux-dev@mukutist.my.id>
Homepage: https://mukutist.my.id
Description: Lightweight TLS 1.3 mutual-authenticated remote shell and desktop suite
 BANYUX Desktop Remote provides encrypted Shell Only (PTY) and Desktop Mode
 (X11 MIT-SHM + XDamage + TurboJPEG/Zstd/OpenH264 + XTest) remote access over
 LAN and WireGuard/Tailscale/NetBird VPN overlays without mandatory cloud relays.
EOF

chmod 0755 "${STAGE_DIR}/DEBIAN"
chmod 0644 "${STAGE_DIR}/DEBIAN/control"

DEB_OUT="${OUT_DIR}/${PKG_NAME}_${PKG_VER}_${ARCH_DEB}.deb"
rm -f "${DEB_OUT}"

echo "[3/3] Packing ${DEB_OUT}..."
if command -v dpkg-deb >/dev/null 2>&1; then
  dpkg-deb --build --root-owner-group "${STAGE_DIR}" "${DEB_OUT}"
else
  WORK_AR="${REPO_ROOT}/target/deb-staging/ar-work"
  rm -rf "${WORK_AR}"
  mkdir -p "${WORK_AR}"
  printf "2.0\n" > "${WORK_AR}/debian-binary"
  tar --owner=0 --group=0 -C "${STAGE_DIR}/DEBIAN" -czf "${WORK_AR}/control.tar.gz" .
  tar --owner=0 --group=0 -C "${STAGE_DIR}" --exclude='./DEBIAN' -czf "${WORK_AR}/data.tar.gz" ./usr
  (cd "${WORK_AR}" && ar rcs "${DEB_OUT}" debian-binary control.tar.gz data.tar.gz)
  rm -rf "${WORK_AR}"
fi

TAR_OUT="${OUT_DIR}/${PKG_NAME}-v${PKG_VER}-linux-x86_64.tar.gz"
tar --owner=0 --group=0 -C "${STAGE_DIR}" -czf "${TAR_OUT}" usr

echo "Built Debian package: ${DEB_OUT}"
echo "Built portable tarball: ${TAR_OUT}"
