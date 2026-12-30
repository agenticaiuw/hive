#!/bin/bash
# Self-contained VM installer for Hive Server (`sudo system/vm/install.sh`) and headless desktop (`sudo system/vm/install.sh screen`).
set -euo pipefail

if [ "${1:-}" = "screen" ]; then
  user=ubuntu; home=/home/ubuntu
  as_user() { runuser -u "$user" -- "$@"; }
  DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends \
    openbox tint2 xfce4-terminal x11-xserver-utils x11vnc adwaita-icon-theme humanity-icon-theme python3 x11-apps xdotool
  cat >/usr/local/bin/vm-xvfb <<'EOF'
#!/bin/sh
auth=/home/ubuntu/.Xauthority-99; umask 077
rm -f "$auth"; xauth -q -f "$auth" add :99 . "$(mcookie)"
exec Xvfb :99 -screen 0 1440x900x24 -nolisten tcp -auth "$auth"
EOF
  cat >/usr/local/bin/vm-desktop <<'EOF'
#!/bin/sh
export DISPLAY=:99 XAUTHORITY=/home/ubuntu/.Xauthority-99 HOME=/home/ubuntu
xsetroot -solid "#1e2229"; (sleep 3; xsetroot -solid "#1e2229") &
(while :; do tint2; sleep 2; done) &
exec openbox
EOF
  cat >/usr/local/bin/vm-chrome <<'EOF'
#!/bin/sh
exec </dev/null >/dev/null 2>&1
[ "$(id -u)" = 0 ] && exec runuser -u ubuntu -- "$0" "$@"
export DISPLAY=:99 XAUTHORITY=/home/ubuntu/.Xauthority-99 HOME=/home/ubuntu
exec /opt/chromium/chrome --user-data-dir=/home/ubuntu/.config/vm-chrome --no-first-run --no-default-browser-check --password-store=basic --window-position=0,0 --window-size=1440,900 "$@"
EOF
  cat >/usr/local/bin/vm-screen-share <<'EOF'
#!/bin/sh
exec /usr/bin/x11vnc -display :99 -auth /home/ubuntu/.Xauthority-99 -localhost -rfbport 5901 -passwdfile /home/ubuntu/.vnc/vm-screen.passwd -shared -forever -noxdamage -quiet -o /home/ubuntu/.vnc/vm-screen.log
EOF
  cat >/usr/local/bin/vm-shot <<'EOF'
#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { deflateSync, crc32 } from 'node:zlib';
const run = (c, a, env) => execFileSync(c, a, { env, maxBuffer: 256 << 20, stdio: ['ignore', 'pipe', 'pipe'] });
const env = { ...process.env, DISPLAY: ':99', XAUTHORITY: '/home/ubuntu/.Xauthority-99' };
let target = ['-root'];
if (process.argv.includes('--window')) { try { const id = run('xdotool', ['getactivewindow'], env).toString().trim(); if (/^\d+$/.test(id)) target = ['-id', id, '-frame']; } catch {} }
const xwd = run('xwd', ['-silent', ...target], env), f = (i) => xwd.readUInt32BE(i * 4);
const [hs, fmt, w, h, bo, bpp, bpl, rm, gm, bm, cols] = [0, 2, 4, 5, 7, 11, 12, 14, 15, 16, 19].map(f);
if (fmt !== 2 || bpp !== 32) process.exit(1);
const sh = (m) => 31 - Math.clz32(m & -m), [rs, gs, bs] = [rm, gm, bm].map(sh), start = hs + cols * 12, row = w * 3 + 1, raw = Buffer.alloc(row * h);
for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
  const px = bo === 0 ? xwd.readUInt32LE(start + y * bpl + x * 4) : xwd.readUInt32BE(start + y * bpl + x * 4), o = y * row + 1 + x * 3;
  raw[o] = (px & rm) >>> rs; raw[o + 1] = (px & gm) >>> gs; raw[o + 2] = (px & bm) >>> bs;
}
const ck = (t, d) => { const b = Buffer.concat([Buffer.from(t, 'latin1'), d]), o = Buffer.alloc(b.length + 8); o.writeUInt32BE(d.length, 0); b.copy(o, 4); o.writeUInt32BE(crc32(b), b.length + 4); return o; };
const ih = Buffer.alloc(13); ih.writeUInt32BE(w, 0); ih.writeUInt32BE(h, 4); ih[8] = 8; ih[9] = 2;
process.stdout.write(Buffer.concat([Buffer.from([137,80,78,71,13,10,26,10]), ck('IHDR', ih), ck('IDAT', deflateSync(raw)), ck('IEND', Buffer.alloc(0))]));
EOF
  chmod 755 /usr/local/bin/vm-xvfb /usr/local/bin/vm-desktop /usr/local/bin/vm-chrome /usr/local/bin/vm-screen-share /usr/local/bin/vm-shot
  printf 'abi <abi/4.0>,\ninclude <tunables/global>\nprofile vm-chrome /opt/chromium/chrome flags=(unconfined) {\n  userns,\n}\n' >/etc/apparmor.d/vm-chrome
  apparmor_parser -r /etc/apparmor.d/vm-chrome
  for s in "vm-xvfb:network.target:5" "vm-desktop:vm-xvfb.service:10" "vm-screen-share:vm-xvfb.service:10"; do
    IFS=: read -r n after sec <<< "$s"
    printf '[Unit]\nDescription=%s\nAfter=%s\nStartLimitIntervalSec=0\n[Service]\nUser=ubuntu\nGroup=ubuntu\nExecStart=/usr/local/bin/%s\nRestart=always\nRestartSec=%s\n[Install]\nWantedBy=multi-user.target\n' "$n" "$after" "$n" "$sec" >"/etc/systemd/system/$n.service"
  done
  as_user mkdir -p "$home/.config/tint2" "$home/.config/openbox" "$home/.local/share/applications" "$home/.vnc"
  printf '[Desktop Entry]\nType=Application\nName=Chrome\nExec=/usr/local/bin/vm-chrome\nIcon=/usr/share/icons/Humanity/apps/48/internet-web-browser.svg\n' >"$home/.local/share/applications/hive-chrome.desktop"
  printf '[Desktop Entry]\nType=Application\nName=Terminal\nExec=xfce4-terminal --working-directory=/home/ubuntu\nIcon=/usr/share/icons/Humanity/apps/48/utilities-terminal.svg\n' >"$home/.local/share/applications/hive-terminal.desktop"
  printf 'rounded = 0\nbackground_color = #15181d 100\nrounded = 4\nbackground_color = #2b313b 100\npanel_items = LTC\npanel_size = 100%% 36\npanel_background_id = 1\npanel_position = bottom center horizontal\nlauncher_item_app = %s/.local/share/applications/hive-terminal.desktop\nlauncher_item_app = %s/.local/share/applications/hive-chrome.desktop\ntask_text = 1\ntask_icon = 1\ntask_active_background_id = 2\ntime1_format = %%H:%%M\n' "$home" "$home" >"$home/.config/tint2/tint2rc"
  python3 - /etc/xdg/openbox/rc.xml "$home/.config/openbox/rc.xml" <<'PY'
import re, sys
rules = '<applications><application class="*hrom*"><decor>no</decor><maximized>yes</maximized></application><application class="Xfce4-terminal"><position force="no"><x>center</x><y>center</y></position><size><width>960</width><height>600</height></size></application></applications>'
rc = re.sub(r'<applications>.*?</applications>', lambda _: rules, open(sys.argv[1]).read(), count=1, flags=re.S)
open(sys.argv[2], 'w').write(re.sub(r'(<desktops>.*?<number>)\d+(</number>)', r'\g<1>1\2', rc, count=1, flags=re.S))
PY
  chown -R "$user:$user" "$home/.config/tint2" "$home/.config/openbox" "$home/.local/share/applications"
  [ -s "$home/.vnc/vm-screen.passwd" ] || as_user sh -c 'umask 077; tr -dc A-Za-z0-9 </dev/urandom | head -c 8 > "$0"; echo >> "$0"' "$home/.vnc/vm-screen.passwd"
  systemctl daemon-reload && systemctl enable --now vm-xvfb vm-screen-share vm-desktop
  exit 0
fi

cd /opt/hive
export CARGO_TARGET_DIR=/opt/hive/target PATH=/usr/local/cargo/bin:/root/.cargo/bin:$PATH RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/root/.cargo
# Shared bounded sccache directory (world/hive-writable with sticky bit).
mkdir -p /var/cache/hive-sccache
chmod 1777 /var/cache/hive-sccache
export SCCACHE_DIR=/var/cache/hive-sccache SCCACHE_CACHE_SIZE=4G
# Best-effort sccache install; never fails offline installs.
if ! command -v sccache >/dev/null 2>&1; then
  DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends sccache >/dev/null 2>&1 || true
fi
if ! command -v sccache >/dev/null 2>&1 && command -v curl >/dev/null 2>&1 && command -v tar >/dev/null 2>&1; then
  _arch="$(uname -m)"
  if [ "$_arch" = "x86_64" ] || [ "$_arch" = "aarch64" ]; then
    _tmp="$(mktemp -d)"
    _ver="$(curl -fsSL --connect-timeout 10 --max-time 20 https://api.github.com/repos/mozilla/sccache/releases/latest 2>/dev/null | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1 || true)"
    if [ -n "$_ver" ] && curl -fsSL --connect-timeout 10 --max-time 60 "https://github.com/mozilla/sccache/releases/download/${_ver}/sccache-${_ver}-${_arch}-unknown-linux-musl.tar.gz" -o "$_tmp/sccache.tgz" 2>/dev/null; then
      if tar -xzf "$_tmp/sccache.tgz" -C "$_tmp" 2>/dev/null && [ -f "$_tmp/sccache-${_ver}-${_arch}-unknown-linux-musl/sccache" ]; then
        install -m 755 "$_tmp/sccache-${_ver}-${_arch}-unknown-linux-musl/sccache" /usr/local/bin/sccache 2>/dev/null || true
      fi
    fi
    rm -rf "$_tmp"
  fi
fi
if command -v sccache >/dev/null 2>&1 && sccache --version >/dev/null 2>&1; then
  export RUSTC_WRAPPER="$(command -v sccache)" CARGO_INCREMENTAL=0
fi
if [ -z "${CARGO_BUILD_JOBS:-}" ]; then
  _cpus="$(nproc 2>/dev/null || echo 0)"
  if [ "$_cpus" -gt 0 ] 2>/dev/null && [ "$_cpus" -le 2 ]; then
    export CARGO_BUILD_JOBS="$_cpus"
  fi
fi
if [ -f apps/ui/package.json ]; then
  npm --prefix apps/ui ci && npm --prefix apps/ui run build
fi
cargo build --release -p hive-server
printf '#!/bin/sh\nexec sudo /opt/hive/target/release/hive-server cred "$@"\n' >/usr/local/bin/hive-cred && chmod 755 /usr/local/bin/hive-cred
cat >/etc/systemd/system/hive-server.service <<'EOF'
[Unit]
Description=Hive's server, the one brain
After=network-online.target
[Service]
Environment=HIVE_ADDR=127.0.0.1:8800 HIVE_STATE=/var/lib/hive HIVE_REPO=/opt/hive HOME=/root
Environment=PATH=/root/.local/bin:/root/.cargo/bin:/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
Environment=RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/root/.cargo
Environment=SCCACHE_DIR=/var/cache/hive-sccache SCCACHE_CACHE_SIZE=4G
ExecStart=/opt/hive/target/release/hive-server
Restart=always
RestartSec=3
[Install]
WantedBy=multi-user.target
EOF
mkdir -p /etc/systemd/journald.conf.d
printf '[Journal]\nSystemMaxUse=150M\nSystemKeepFree=500M\nMaxRetentionSec=7day\n' >/etc/systemd/journald.conf.d/hive.conf
systemctl restart systemd-journald 2>/dev/null || true
cat >/usr/local/sbin/hive-disk-hygiene.sh <<'EOF'
#!/bin/bash
set -uo pipefail
in_use() {
  local p="$1" b pid f; b="$(basename "$p")"
  [[ "$b" == "agy-home-pool" ]] && return 0
  [[ "$b" =~ ^agy-home-([0-9]+) ]] && kill -0 "${BASH_REMATCH[1]}" 2>/dev/null && return 0
  for f in /proc/[0-9]*/environ; do
    [ -r "$f" ] || continue
    pid="${f#/proc/}"; pid="${pid%/environ}"
    [ "$pid" != "$$" ] && grep -qFa -- "$p" "$f" 2>/dev/null && return 0
  done; return 1
}
avail_gb() { df -BG --output=avail / 2>/dev/null | tail -n1 | tr -dc '0-9'; }
SCCACHE_DIR="${SCCACHE_DIR:-/var/cache/hive-sccache}"
SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-4G}"
parse_size_bytes() {
  local raw="${1:-4G}" num unit
  raw="$(printf '%s' "$raw" | tr -d '[:space:]' | tr '[:lower:]' '[:upper:]')"
  num="${raw%%[!0-9]*}"
  unit="${raw#"$num"}"
  [ -n "$num" ] || { echo 4294967296; return; }
  case "$unit" in
    ""|B) echo "$num" ;;
    K|KB|KI|KIB) echo $((num * 1024)) ;;
    M|MB|MI|MIB) echo $((num * 1048576)) ;;
    G|GB|GI|GIB) echo $((num * 1073741824)) ;;
    T|TB|TI|TIB) echo $((num * 1099511627776)) ;;
    *) echo 4294967296 ;;
  esac
}
trim_sccache() {
  local dir="$1" cap="$2" cur sz path
  [ -d "$dir" ] || return 0
  cur="$(du -sb "$dir" 2>/dev/null | awk '{print $1}')"
  [ -n "$cur" ] && [ "$cur" -gt "$cap" ] || return 0
  while IFS=$'\t' read -r _ sz path; do
    [ "$cur" -le "$cap" ] && break
    rm -f -- "$path" 2>/dev/null || continue
    cur=$((cur - sz))
  done < <(find "$dir" -type f -mmin +1 -printf '%T@\t%s\t%p\n' 2>/dev/null | sort -n)
  find "$dir" -mindepth 1 -type d -empty -delete 2>/dev/null || true
}
# Tier 1: leaked agy-home-*/hive-* (>60m, excluding active PIDs and warm agy-home-pool), schemas (>60m), CLI logs (>2d), VNC log cap (10MB), journald 150M, sccache cap (SCCACHE_CACHE_SIZE).
while IFS= read -r -d '' d; do in_use "$d" || rm -rf -- "$d" 2>/dev/null || true; done < <(find /tmp /var/lib/hive -maxdepth 1 -mindepth 1 -type d -name 'agy-home-*' ! -name 'agy-home-pool' -mmin +60 -print0 2>/dev/null)
while IFS= read -r -d '' p; do in_use "$p" || rm -rf -- "$p" 2>/dev/null || true; done < <(find /tmp -maxdepth 1 -mindepth 1 -name 'hive-*' -mmin +60 -print0 2>/dev/null)
find /tmp /var/lib/hive -maxdepth 1 -type f \( -name 'end-schema-*.json' -o -name 'plan-schema-*.json' \) -mmin +60 -delete 2>/dev/null || true
for d in /root/.claude/debug /root/.codex/log /root/.gemini/antigravity/logs /root/.gemini/antigravity-cli/log /root/.gemini/antigravity-cli/logs /home/ubuntu/.cache/hive /var/log/hive; do [ -d "$d" ] && find "$d" -type f -mtime +2 -delete 2>/dev/null || true; done
for f in /home/ubuntu/.vnc/*.log; do [ -f "$f" ] && [ "$(stat -c%s "$f" 2>/dev/null || echo 0)" -gt 10485760 ] && truncate -s 0 "$f" 2>/dev/null || true; done
journalctl --vacuum-size=150M >/dev/null 2>&1 || true
sccache_cap="$(parse_size_bytes "$SCCACHE_CACHE_SIZE")"
trim_sccache "$SCCACHE_DIR" "$sccache_cap"
# Tier 2 (<22G): prune package/browser caches and old CLI transcripts/conversations (>5d); preserve warm sccache within SCCACHE_CACHE_SIZE.
g="$(avail_gb)"
if [ -n "$g" ] && [ "$g" -lt 22 ]; then
  for d in /root/.npm/_cacache /root/.cache/pip /root/.cache/uv /root/.elan/tmp /root/.cache/org.swift.swiftpm /root/.cache/clang /home/ubuntu/.cache/pip /home/ubuntu/.cache/uv /home/ubuntu/.cache/chromium "/home/ubuntu/.config/vm-chrome/Default/Cache" "/home/ubuntu/.config/vm-chrome/Default/Code Cache"; do [ -d "$d" ] && find "$d" -mindepth 1 -delete 2>/dev/null || true; done
  apt-get clean >/dev/null 2>&1 || true
  for d in /root/.claude/projects /root/.codex/sessions /root/.gemini/antigravity/brain; do [ -d "$d" ] && find "$d" -type f -name '*.jsonl' -mtime +7 -delete 2>/dev/null || true; [ -d "$d" ] && find "$d" -mindepth 1 -type d -empty -mtime +7 -delete 2>/dev/null || true; done
  for d in /root/.gemini/antigravity-cli/brain /root/.gemini/antigravity-cli/conversations; do [ -d "$d" ] && find "$d" -mindepth 1 -maxdepth 1 -mtime +5 -exec rm -rf -- {} + 2>/dev/null || true; done
fi
# Tier 3 (<16G, before 88%/12G crit backpressure wall): cargo-idle-safe CI/dev cleanup + >24h headless CLI sessions (preserves live release hive-server).
g="$(avail_gb)"
if [ -n "$g" ] && [ "$g" -lt 16 ]; then
  for d in /root/.gemini/antigravity-cli/brain /root/.gemini/antigravity-cli/conversations; do [ -d "$d" ] && find "$d" -mindepth 1 -maxdepth 1 -mmin +1440 -exec rm -rf -- {} + 2>/dev/null || true; done
  for d in /root/.gemini/antigravity-cli/log /root/.gemini/antigravity-cli/logs; do [ -d "$d" ] && find "$d" -type f -mmin +360 -delete 2>/dev/null || true; done
  if ! pgrep -x cargo >/dev/null 2>&1 && ! pgrep -x rustc >/dev/null 2>&1; then
    for d in /var/cache/hive-ci-target/debug /opt/hive/target/debug /opt/hive/target/release/incremental /opt/hive/target/release/deps /root/.cargo/registry/cache /root/.cargo/git/checkouts; do [ -d "$d" ] && rm -rf -- "$d" 2>/dev/null || true; done
    [ -d /tmp/hive-ci-linux ] && find /tmp/hive-ci-linux -mindepth 1 -maxdepth 1 -mmin +60 -exec rm -rf -- {} + 2>/dev/null || true
    trim_sccache "$SCCACHE_DIR" "$((sccache_cap / 2))"
  fi
fi
EOF
chmod 755 /usr/local/sbin/hive-disk-hygiene.sh
printf '[Unit]\nDescription=Hive VM multi-tier disk hygiene cleanup\n[Service]\nType=oneshot\nExecStart=/usr/local/sbin/hive-disk-hygiene.sh\nNice=19\nIOSchedulingClass=idle\n' >/etc/systemd/system/hive-disk-hygiene.service
printf '[Unit]\nDescription=Run Hive VM disk hygiene every 30 minutes\n[Timer]\nOnBootSec=5m\nOnUnitActiveSec=30m\nPersistent=true\n[Install]\nWantedBy=timers.target\n' >/etc/systemd/system/hive-disk-hygiene.timer
systemctl daemon-reload && systemctl enable --now hive-server hive-disk-hygiene.timer && systemctl restart hive-server
