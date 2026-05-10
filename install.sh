#!/usr/bin/env bash
# masfl installer — downloads the latest release, installs the binary to
# /usr/local/bin and the systemd unit to /etc/systemd/system, then runs
# `systemctl daemon-reload`. Does not enable or start the service.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/pgray/masfl/main/install.sh | bash

set -euo pipefail

REPO="pgray/masfl"
BIN_DST="/usr/local/bin/masfl"
SVC_DST="/etc/systemd/system/masfl.service"

say()  { printf '==> %s\n' "$*"; }
die()  { printf 'error: %s\n' "$*" >&2; exit 1; }

if [ "$(uname -s)" != "Linux" ]; then
  die "masfl is Linux-only (detected $(uname -s))"
fi

case "$(uname -m)" in
  x86_64)        arch=x86_64-linux ;;
  aarch64|arm64) arch=aarch64-linux ;;
  *)             die "unsupported architecture: $(uname -m)" ;;
esac

for cmd in curl tar systemctl install; do
  command -v "$cmd" >/dev/null 2>&1 || die "missing required command: $cmd"
done

SUDO=""
if [ "${EUID:-$(id -u)}" -ne 0 ]; then
  command -v sudo >/dev/null 2>&1 || die "must run as root or have sudo available"
  SUDO=sudo
fi

url="https://github.com/${REPO}/releases/latest/download/masfl-${arch}.tar.gz"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

say "downloading latest masfl release ($arch) from GitHub"
say "    $url"
curl -fL --proto '=https' --tlsv1.2 -o "$tmp/masfl.tar.gz" "$url"

say "extracting tarball"
tar -xzf "$tmp/masfl.tar.gz" -C "$tmp"
[ -x "$tmp/masfl" ] || die "extracted archive does not contain a 'masfl' binary"

say "installing binary to $BIN_DST"
$SUDO install -m 755 "$tmp/masfl" "$BIN_DST"

say "writing systemd unit to $SVC_DST"
$SUDO tee "$SVC_DST" >/dev/null <<'UNIT'
[Unit]
Description=masfl - automatic swap management for Linux
After=local-fs.target

[Service]
Type=simple
ExecStart=/usr/local/bin/masfl --keep-swap
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
UNIT
$SUDO chmod 644 "$SVC_DST"

say "reloading systemd"
$SUDO systemctl daemon-reload

cat <<'DONE'

masfl installed. Enable and start with:

    sudo systemctl enable --now masfl

DONE
