# THIS DOCUMENT SHOULD ONLY BE EDITTED BY A HUMAN

- Hive runs local-first on your Mac or PC (`127.0.0.1:8790`) by default with zero cloud hosting, third-party VPN accounts, or router configuration.
- Devices connect directly over encrypted peer-to-peer Iroh QUIC (`iroh://<endpoint_id>`) with Mainline DHT discovery (`hive://…` pairing links), replacing Tailscale.
- Optional 24/7 hosting runs `hive-server` on an always-on computer (such as a home laptop on residential Wi-Fi or a Linux VM), with one-click backup/restore and workspace sync.
