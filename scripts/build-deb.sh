#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Mukutist
set -euo pipefail
umask 022

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
PKG_NAME="banyux-desktop-remote"
PKG_VER="$(awk -F'"' '/^version = / { print $2; exit }' "${REPO_ROOT}/Cargo.toml")"
ARCH_DEB="amd64"

CARGO_HOME_DIR="${CARGO_HOME:-${HOME}/.cargo}"
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=${REPO_ROOT}=/build/${PKG_NAME} -ffile-prefix-map=${HOME}=/user"
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=${REPO_ROOT}=/build/${PKG_NAME} --remap-path-prefix=${CARGO_HOME_DIR}=/cargo --remap-path-prefix=${HOME}=/user"

CARGO_LOCK_FLAGS=(--locked)
if [[ "${CI:-}" != "true" ]]; then
  CARGO_LOCK_FLAGS+=(--offline)
fi

echo "[1/4] Building stripped release binaries (with path remapping)..."
cargo build \
  --manifest-path "${REPO_ROOT}/Cargo.toml" \
  --release \
  "${CARGO_LOCK_FLAGS[@]}" \
  -p banyux-remote-host \
  --bins \
  -j 1

cargo build \
  --manifest-path "${REPO_ROOT}/Cargo.toml" \
  --release \
  "${CARGO_LOCK_FLAGS[@]}" \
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

echo "[2/4] Staging package filesystem..."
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
Depends: libc6, libgtk-4-1, libvte-2.91-gtk4-0, libsecret-1-0, libsecret-tools, libx11-6, libxext6, libxdamage1, libxfixes3, libxrandr2, libxtst6, libopenh264-7 | libopenh264-6, libturbojpeg0 | libturbojpeg, libzstd1
Recommends: tailscale, xclip | xsel
Maintainer: Mukutist <banyux-dev@mukutist.my.id>
Homepage: https://mukutist.my.id
Description: Lightweight TLS 1.3 mutual-authenticated remote shell and desktop suite
 BANYUX Desktop Remote provides encrypted Shell Only (PTY) and Desktop Mode
 (X11 MIT-SHM + XDamage + TurboJPEG/Zstd/OpenH264 + XTest) remote access over
 LAN and WireGuard/Tailscale/NetBird VPN overlays without mandatory cloud relays.
EOF

chmod 0755 "${STAGE_DIR}/DEBIAN"
chmod 0644 "${STAGE_DIR}/DEBIAN/control"

DEB_FILENAME="${PKG_NAME}_${PKG_VER}_${ARCH_DEB}.deb"
DEB_OUT="${OUT_DIR}/${DEB_FILENAME}"
rm -f "${DEB_OUT}"

echo "[3/4] Packing ${DEB_OUT}..."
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

echo "[4/4] Packing portable Linux tarball, standalone install.sh, INSTALL.md & SHA256SUMS..."
WORK_TAR="${REPO_ROOT}/target/deb-staging/tar-work"
BUNDLE_NAME="${PKG_NAME}-${PKG_VER}-linux-${ARCH_DEB}"
BUNDLE_ROOT="${WORK_TAR}/${BUNDLE_NAME}"
rm -rf "${WORK_TAR}"
mkdir -p "${BUNDLE_ROOT}/target/release" "${BUNDLE_ROOT}/scripts" "${BUNDLE_ROOT}/packaging/systemd" "${BUNDLE_ROOT}/apps/desktop-client/resources"

for bin in banyux-remote-host banyux-remote banyux-remote-gtk; do
  install -m 0755 "${REPO_ROOT}/target/release/${bin}" "${BUNDLE_ROOT}/target/release/${bin}"
done
install -m 0755 "${REPO_ROOT}/scripts/install.sh" "${BUNDLE_ROOT}/scripts/install.sh"
install -m 0755 "${REPO_ROOT}/scripts/uninstall.sh" "${BUNDLE_ROOT}/scripts/uninstall.sh"
install -m 0644 "${REPO_ROOT}/packaging/systemd/banyux-remote-host.service" "${BUNDLE_ROOT}/packaging/systemd/banyux-remote-host.service"
install -m 0644 "${REPO_ROOT}/apps/desktop-client/resources/org.banyux.DesktopRemote.desktop" "${BUNDLE_ROOT}/apps/desktop-client/resources/org.banyux.DesktopRemote.desktop"
cp -R "${REPO_ROOT}/apps/desktop-client/resources/icons" "${BUNDLE_ROOT}/apps/desktop-client/resources/icons"
find "${BUNDLE_ROOT}/apps/desktop-client/resources/icons" -type f -exec chmod 0644 {} +

cat > "${BUNDLE_ROOT}/install.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
BUNDLE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec bash "${BUNDLE_DIR}/scripts/install.sh" "$@"
EOF
cat > "${BUNDLE_ROOT}/uninstall.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
BUNDLE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec bash "${BUNDLE_DIR}/scripts/uninstall.sh" "$@"
EOF
chmod 0755 "${BUNDLE_ROOT}/install.sh" "${BUNDLE_ROOT}/uninstall.sh"

if [[ -f "${REPO_ROOT}/packaging/release/INSTALL.md" ]]; then
  install -m 0644 "${REPO_ROOT}/packaging/release/INSTALL.md" "${BUNDLE_ROOT}/INSTALL.md"
  install -m 0644 "${REPO_ROOT}/packaging/release/INSTALL.md" "${OUT_DIR}/INSTALL.md"
fi
install -m 0644 "${REPO_ROOT}/README.md" "${BUNDLE_ROOT}/README.md"
install -m 0644 "${REPO_ROOT}/LICENSE" "${BUNDLE_ROOT}/LICENSE"
find "${BUNDLE_ROOT}" -type d -exec chmod 0755 {} +

TAR_FILENAME="${PKG_NAME}-linux-${ARCH_DEB}.tar.gz"
TAR_OUT="${OUT_DIR}/${TAR_FILENAME}"
GZIP=-n tar --format=gnu --owner=root:0 --group=root:0 --sort=name \
  -C "${WORK_TAR}" -czf "${TAR_OUT}" "${BUNDLE_NAME}"
chmod 0644 "${TAR_OUT}"
rm -rf "${WORK_TAR}"

# Generate standalone hybrid install.sh asset for GitHub Releases
cat > "${OUT_DIR}/install.sh" <<EOF
#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Standalone & Local Hybrid Installer for BANYUX Desktop Remote v${PKG_VER}
set -euo pipefail
umask 022

SELF_DIR="\$(cd "\$(dirname "\${BASH_SOURCE[0]}")" && pwd)"
if [[ -f "\${SELF_DIR}/scripts/install.sh" && -d "\${SELF_DIR}/target/release" ]]; then
  exec bash "\${SELF_DIR}/scripts/install.sh" "\$@"
fi

REPO_SLUG="muktiaji13/banyux-desktop-remote"
VER="${PKG_VER}"
TAG="v\${VER}"
DEB_NAME="banyux-desktop-remote_\${VER}_amd64.deb"
TAR_NAME="banyux-desktop-remote-linux-amd64.tar.gz"
BASE_URL="https://github.com/\${REPO_SLUG}/releases/download/\${TAG}"

fetch_file() {
  local url="\$1" dst="\$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fL --retry 3 -o "\${dst}" "\${url}"
  elif command -v wget >/dev/null 2>&1; then
    wget -O "\${dst}" "\${url}"
  else
    echo "Error: curl or wget is required to download release assets." >&2
    exit 1
  fi
}

WORK_TMP="\$(mktemp -d "\${TMPDIR:-/tmp}/banyux-dr-install.XXXXXX")"
trap 'rm -rf "\${WORK_TMP}"' EXIT

fetch_file "\${BASE_URL}/SHA256SUMS" "\${WORK_TMP}/SHA256SUMS"

if [[ \$# -eq 0 && "\${EUID:-\$(id -u)}" -eq 0 ]] && command -v apt-get >/dev/null 2>&1; then
  if [[ -f "\${SELF_DIR}/\${DEB_NAME}" ]]; then
    cp "\${SELF_DIR}/\${DEB_NAME}" "\${WORK_TMP}/\${DEB_NAME}"
  else
    fetch_file "\${BASE_URL}/\${DEB_NAME}" "\${WORK_TMP}/\${DEB_NAME}"
  fi
  (cd "\${WORK_TMP}" && grep "  \${DEB_NAME}\$" SHA256SUMS | sha256sum -c -)
  apt-get update -y || true
  apt-get install -y "\${WORK_TMP}/\${DEB_NAME}"
  exit 0
fi

if [[ -f "\${SELF_DIR}/\${TAR_NAME}" ]]; then
  cp "\${SELF_DIR}/\${TAR_NAME}" "\${WORK_TMP}/\${TAR_NAME}"
else
  fetch_file "\${BASE_URL}/\${TAR_NAME}" "\${WORK_TMP}/\${TAR_NAME}"
fi
(cd "\${WORK_TMP}" && grep "  \${TAR_NAME}\$" SHA256SUMS | sha256sum -c -)
tar -xzf "\${WORK_TMP}/\${TAR_NAME}" -C "\${WORK_TMP}"
exec bash "\${WORK_TMP}/${BUNDLE_NAME}/install.sh" "\$@"
EOF
chmod 0755 "${OUT_DIR}/install.sh"

# Copy built Android APKs into OUT_DIR if present so all release assets live together
if [[ -d "${REPO_ROOT}/dist/android" ]]; then
  for apk in "${REPO_ROOT}/dist/android"/banyux-remote-v"${PKG_VER}"*.apk; do
    if [[ -f "${apk}" ]]; then
      cp "${apk}" "${OUT_DIR}/$(basename "${apk}")"
      chmod 0644 "${OUT_DIR}/$(basename "${apk}")"
    fi
  done
fi

(
  cd "${OUT_DIR}"
  SUM_TARGETS=("${DEB_FILENAME}" "${TAR_FILENAME}" "install.sh")
  [[ -f "INSTALL.md" ]] && SUM_TARGETS+=("INSTALL.md")
  for apk in banyux-remote-v"${PKG_VER}"*.apk; do
    [[ -f "${apk}" ]] && SUM_TARGETS+=("${apk}")
  done
  sha256sum "${SUM_TARGETS[@]}" > SHA256SUMS
  chmod 0644 SHA256SUMS
  sha256sum -c SHA256SUMS
)

echo "Built Debian package: ${DEB_OUT}"
echo "Built portable tarball: ${TAR_OUT}"
echo "Prepared release assets in: ${OUT_DIR}"
