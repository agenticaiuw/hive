# Hive Server & Optional 24/7 VM

Hive runs **PC-first locally** on your Mac or Windows computer (`127.0.0.1:8790`) by default, and pairs additional devices (phone, browser extension, secondary desktops) directly over **encrypted peer-to-peer Iroh QUIC + Mainline DHT** (`iroh://…`) with zero VPN accounts or port forwarding.

## Optional 24/7 Server (Residential or Cloud Linux)

Running `hive-server` on an always-on machine (e.g. a spare home laptop on residential Wi-Fi, or a cloud Linux VM) keeps background tasks running 24/7 without laptop sleep:

- **Quick binary:** download `hive-server-linux-$(uname -m)` from Releases and run `sudo ./hive-server`.
- **Source systemd setup:** run `sudo cloud/vm/install.sh` (plus `sudo cloud/vm/install.sh screen` if you also want headless Xvfb/Chromium UI).
- **Optional OCI Always Free ARM VM (`VM.Standard.A1.Flex`):** `cloud/vm/provision.sh` and `cloud/vm/terraform/` automate OCI provisioning in your own tenancy without storing credentials or state in this repo.

Move state anytime via **Devices → Backup** (`hive-backup.db`) and workspace sync (`hive sync` / `POST /api/projects/:slug/sync`).
