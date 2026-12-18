#!/usr/bin/env bash
# Zero-prompt Oracle Cloud Free-Tier ARM capacity-retry launcher (run in Oracle Cloud Shell >_ or with oci CLI).
# Usage: curl -fsSL https://raw.githubusercontent.com/agenticaiuw/hive/main/cloud/vm/provision.sh | bash -s -- '<hive://...#code>'
set -euo pipefail

PAIR="${1:-${HIVE_PAIRING_LINK:-}}"
OCPUS="${HIVE_OCPUS:-2}"
MEM_GB="${HIVE_MEM_GB:-12}"
DISK_GB="${HIVE_DISK_GB:-100}"
RETRY_SEC="${HIVE_RETRY_SEC:-45}"
SHAPE="${HIVE_SHAPE:-VM.Standard.A1.Flex}"

die() { printf 'Error: %s\n' "$*" >&2; exit 1; }
command -v oci >/dev/null || die "Run this in Oracle Cloud Shell (>_) or install the OCI CLI first."
command -v python3 >/dev/null || die "python3 is required."

COMP="${HIVE_COMPARTMENT_OCID:-${OCI_TENANCY:-}}"
if [[ -z "$COMP" ]]; then
  for cfg in "${OCI_CLI_CONFIG_FILE:-}" /etc/oci/config "$HOME/.oci/config"; do
    [[ -r "$cfg" ]] && COMP=$(awk -F= '/^[[:space:]]*tenancy[[:space:]]*=/{gsub(/[[:space:]]/,"",$2);print $2;exit}' "$cfg") && [[ -n "$COMP" ]] && break
  done
fi
[[ "$COMP" == ocid1.* ]] || die "Couldn't detect Oracle tenancy OCID. Set HIVE_COMPARTMENT_OCID=ocid1.tenancy... and retry."

EXISTING=$(oci compute instance list --compartment-id "$COMP" --all --query "data[?shape=='$SHAPE' && \"lifecycle-state\"!='TERMINATED' && \"lifecycle-state\"!='TERMINATING'].\"display-name\"" --raw-output 2>/dev/null || echo "[]")
[[ "$EXISTING" == "[]" || -z "$EXISTING" ]] || die "An active $SHAPE instance already exists ($EXISTING). Stopping so you stay strictly Always Free."

VCN=$(oci network vcn list --compartment-id "$COMP" --display-name hive-vcn --query 'data[0].id' --raw-output 2>/dev/null || true)
if [[ -z "$VCN" || "$VCN" == "null" ]]; then
  VCN=$(oci network vcn create --compartment-id "$COMP" --display-name hive-vcn --cidr-block 10.0.0.0/16 --dns-label hivevcn --query 'data.id' --raw-output)
  IGW=$(oci network internet-gateway create --compartment-id "$COMP" --vcn-id "$VCN" --display-name hive-igw --is-enabled true --query 'data.id' --raw-output)
  RT=$(oci network vcn get --vcn-id "$VCN" --query 'data."default-route-table-id"' --raw-output)
  oci network route-table update --rt-id "$RT" --force --route-rules "[{\"destination\":\"0.0.0.0/0\",\"destinationType\":\"CIDR_BLOCK\",\"networkEntityId\":\"$IGW\"}]" >/dev/null
  SL=$(oci network vcn get --vcn-id "$VCN" --query 'data."default-security-list-id"' --raw-output)
  oci network security-list update --security-list-id "$SL" --force --ingress-security-rules '[]' --egress-security-rules '[{"destination":"0.0.0.0/0","protocol":"all"}]' >/dev/null
fi
SUBNET=$(oci network subnet list --compartment-id "$COMP" --vcn-id "$VCN" --display-name hive-public-subnet --query 'data[0].id' --raw-output 2>/dev/null || true)
[[ -n "$SUBNET" && "$SUBNET" != "null" ]] || SUBNET=$(oci network subnet create --compartment-id "$COMP" --vcn-id "$VCN" --display-name hive-public-subnet --cidr-block 10.0.1.0/24 --dns-label hivepub --query 'data.id' --raw-output)

IMAGE=$(oci compute image list --compartment-id "$COMP" --operating-system "Canonical Ubuntu" --operating-system-version "24.04" --shape "$SHAPE" --sort-by TIMECREATED --sort-order DESC --limit 1 --query 'data[0].id' --raw-output)
[[ "$IMAGE" == ocid1.* ]] || die "No Ubuntu 24.04 image found for $SHAPE in this region."
mapfile -t ADS < <(oci iam availability-domain list --compartment-id "$COMP" --query 'data[].name' --raw-output | python3 -c 'import json,sys;[print(x) for x in json.load(sys.stdin)]')
[[ "${#ADS[@]}" -gt 0 ]] || die "No availability domains found."

UD_FILE=$(mktemp); trap 'rm -f "$UD_FILE"' EXIT
PAIR_Q=$(python3 -c 'import shlex,sys;print(shlex.quote(sys.argv[1]))' "$PAIR")
cat >"$UD_FILE" <<EOF
#!/bin/bash
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq && apt-get install -y -qq curl git ca-certificates
curl -fsSL "https://github.com/agenticaiuw/hive/releases/download/latest/hive-server-linux-\$(uname -m)" -o /usr/local/bin/hive-server
chmod 755 /usr/local/bin/hive-server
if [ -n $PAIR_Q ]; then /usr/local/bin/hive-server join $PAIR_Q oracle-vm; else
  mkdir -p /var/lib/hive
  printf '[Unit]\nDescription=Hive Server\nAfter=network-online.target\n[Service]\nEnvironment=HIVE_STATE=/var/lib/hive HOME=/var/lib/hive\nExecStart=/usr/local/bin/hive-server run\nRestart=always\nRestartSec=3\n[Install]\nWantedBy=multi-user.target\n' >/etc/systemd/system/hive-server.service
  systemctl daemon-reload && systemctl enable --now hive-server
fi
EOF

printf 'Watching %d availability domain(s) for Always-Free %s (%s OCPU / %s GB) every %ss (Ctrl+C to stop)...\n' "${#ADS[@]}" "$SHAPE" "$OCPUS" "$MEM_GB" "$RETRY_SEC"
ATTEMPT=0
while :; do
  for AD in "${ADS[@]}"; do
    ATTEMPT=$((ATTEMPT + 1))
    ARGS=(compute instance launch --compartment-id "$COMP" --availability-domain "$AD" --display-name hive-vm --shape "$SHAPE" --image-id "$IMAGE" --subnet-id "$SUBNET" --assign-public-ip true --boot-volume-size-in-gbs "$DISK_GB" --user-data-file "$UD_FILE" --query 'data.id' --raw-output)
    [[ "$SHAPE" == *.Flex ]] && ARGS+=(--shape-config "{\"ocpus\":$OCPUS,\"memoryInGBs\":$MEM_GB}")
    if OUT=$(oci "${ARGS[@]}" 2>&1); then
      printf '\nLaunched hive-vm (%s) in %s!\nHive is installing and will auto-pair to your Hive -> Devices tab over P2P in ~60s.\n' "$OUT" "$AD"
      exit 0
    fi
    if grep -qiE 'Out of host capacity|InternalError|TooManyRequests|LimitExceeded' <<<"$OUT"; then
      printf '[%s] #%d %s full — waiting...\n' "$(date +%H:%M:%S)" "$ATTEMPT" "$AD"
    else
      die "OCI launch failed in $AD: $OUT"
    fi
  done
  sleep "$RETRY_SEC"
done
