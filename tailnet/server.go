package main

import (
	"context"
	"encoding/json"
	"net/http"
	"net/netip"
	"net/url"
	"sort"
	"strings"
	"time"

	"tailscale.com/ipn/ipnstate"
)

func isDeviceNode(host string) bool {
	return strings.HasPrefix(host, "hive-browser") ||
		strings.HasPrefix(host, "hive-mac") ||
		strings.HasPrefix(host, "hive-windows") ||
		strings.HasPrefix(host, "hive-iphone") ||
		strings.HasPrefix(host, "hive-phone")
}

func isPrimaryServerName(host string) bool {
	if host == "hive" {
		return true
	}
	suffix, ok := strings.CutPrefix(host, "hive-")
	if !ok || suffix == "" {
		return false
	}
	for _, r := range suffix {
		if r < '0' || r > '9' {
			return false
		}
	}
	return true
}

func peerAddress(st *ipnstate.Status, p *ipnstate.PeerStatus) string {
	magic := st.CurrentTailnet == nil || st.CurrentTailnet.MagicDNSEnabled
	if magic {
		if host := strings.TrimSuffix(p.DNSName, "."); host != "" {
			return host
		}
	}
	for _, ip := range p.TailscaleIPs {
		if ip.Is4() {
			return ip.String()
		}
	}
	if len(p.TailscaleIPs) > 0 {
		return "[" + p.TailscaleIPs[0].String() + "]"
	}
	return ""
}

// hiveServers finds every online Hive Server peer on the owner's tailnet (excluding self), ranked with exact
// `hive` / `hive-<n>` names first and skipping device nodes (`hive-mac-*`, `hive-browser-*`, ...).
func hiveServers(st *ipnstate.Status, c *http.Client) []string {
	type cand struct {
		primary bool
		name    string
		addr    string
	}
	var cands []cand
	for _, k := range st.Peers() {
		p := st.Peer[k]
		name := strings.ToLower(p.HostName)
		if !p.Online || !strings.HasPrefix(name, "hive") || isDeviceNode(name) {
			continue
		}
		if addr := peerAddress(st, p); addr != "" {
			cands = append(cands, cand{primary: isPrimaryServerName(name), name: name, addr: addr})
		}
	}
	sort.SliceStable(cands, func(i, j int) bool {
		if cands[i].primary != cands[j].primary {
			return cands[i].primary
		}
		return cands[i].name < cands[j].name
	})
	var found []string
	for _, item := range cands {
		u := "http://" + item.addr
		if healthy(c, u) {
			found = append(found, u)
		}
	}
	return found
}

// hiveServer finds the owner's Hive Server among the machines on their tailnet, for a device's hive-tailnet (main.go) and
// the browser extension's (wasm.go) alike. "" when there's none.
func hiveServer(st *ipnstate.Status, c *http.Client) string {
	if servers := hiveServers(st, c); len(servers) > 0 {
		return servers[0]
	}
	return ""
}

func isTailnetURL(raw string) bool {
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != "http" || u.Host == "" || (u.Port() != "" && u.Port() != "80") {
		return false
	}
	h := strings.ToLower(u.Hostname())
	if strings.HasSuffix(h, ".ts.net") {
		return true
	}
	ip, err := netip.ParseAddr(h)
	if err != nil {
		return false
	}
	if ip.Is4() {
		b := ip.As4()
		return b[0] == 100 && b[1] >= 64 && b[1] < 128
	}
	b := ip.As16()
	return b[0] == 0xfd && b[1] == 0x7a && b[2] == 0x11 && b[3] == 0x5c && b[4] == 0xa1 && b[5] == 0xe0
}

func healthy(c *http.Client, server string) bool {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, "GET", server+"/health", nil)
	if err != nil {
		return false
	}
	r, err := c.Do(req)
	if err != nil {
		return false
	}
	defer r.Body.Close()
	var h struct{ Ok bool }
	return json.NewDecoder(r.Body).Decode(&h) == nil && h.Ok
}
