#!/usr/bin/env bash
# Installs and enables the warm Hive CI/Release builder service on Linux (systemd) or macOS (LaunchAgent).
# Self-hostable: reads HIVE_RELEASES_URL + HIVE_BUILDER_TOKEN from env file without hardcoding secrets.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OS="$(uname -s)"
REPO_DIR="${HIVE_REPO_DIR:-}"
if [ -z "$REPO_DIR" ]; then
  case "$ROOT" in
    /tmp/*|/private/tmp/*)
      if [ "$OS" = "Darwin" ]; then REPO_DIR="$HOME/hive"; else REPO_DIR="/opt/hive"; fi
      ;;
    *) REPO_DIR="$ROOT" ;;
  esac
fi

if [ "$OS" = "Linux" ]; then
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/var/cache/hive-ci-target}" \
    cargo build --release --manifest-path "$ROOT/Cargo.toml" -p hive-builder
  install -m 755 "${CARGO_TARGET_DIR:-/var/cache/hive-ci-target}/release/hive-builder" /usr/local/bin/hive-builder
  mkdir -p /var/cache/hive-ci-target /var/cache/hive-sccache
  cat >/etc/systemd/system/hive-ci-builder.service <<EOF
[Unit]
Description=Hive Warm Linux CI & Release Builder (Cloudflare Worker + R2)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
EnvironmentFile=-/var/lib/hive/ci-builder.env
Environment=HOME=/root
Environment=PATH=/root/.local/bin:/root/.cargo/bin:/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
Environment=RUSTUP_HOME=/usr/local/rustup
Environment=CARGO_HOME=/root/.cargo
Environment=HIVE_CI_CARGO_TARGET_DIR=/var/cache/hive-ci-target
Environment=SCCACHE_DIR=/var/cache/hive-sccache
Environment=CARGO_BUILD_JOBS=2
ExecStart=/usr/local/bin/hive-builder run --platform linux --repo-dir $REPO_DIR
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
EOF
  systemctl daemon-reload
  systemctl enable hive-ci-builder.service
  systemctl restart hive-ci-builder.service
  systemctl status hive-ci-builder.service --no-pager -n 10 || true
elif [ "$OS" = "Darwin" ]; then
  mkdir -p "$HOME/.local/bin" "$HOME/Library/LaunchAgents" "$HOME/.config/hive"
  "$ROOT/scripts/cargo-locked.sh" build --release --manifest-path "$ROOT/Cargo.toml" -p hive-builder
  install -m 755 "${CARGO_TARGET_DIR:-$ROOT/target}/release/hive-builder" "$HOME/.local/bin/hive-builder"
  PLIST="$HOME/Library/LaunchAgents/app.hive.ci-builder.plist"
  cat >"$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>app.hive.ci-builder</string>
  <key>ProgramArguments</key><array>
    <string>$HOME/.local/bin/hive-builder</string>
    <string>run</string>
    <string>--platform</string><string>mac</string>
    <string>--repo-dir</string><string>$REPO_DIR</string>
  </array>
  <key>EnvironmentVariables</key><dict>
    <key>PATH</key><string>$HOME/.local/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
    <key>HIVE_CI_CARGO_TARGET_DIR</key><string>$REPO_DIR/target</string>
    <key>LANG</key><string>en_US.UTF-8</string>
    <key>LC_ALL</key><string>en_US.UTF-8</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>$HOME/.config/hive/ci-builder.log</string>
  <key>StandardErrorPath</key><string>$HOME/.config/hive/ci-builder.log</string>
</dict></plist>
EOF
  launchctl bootout "gui/$(id -u)/app.hive.ci-builder" 2>/dev/null || true
  launchctl bootstrap "gui/$(id -u)" "$PLIST"
  launchctl list | grep app.hive.ci-builder || true
else
  echo "Unsupported OS: $OS" >&2
  exit 1
fi
