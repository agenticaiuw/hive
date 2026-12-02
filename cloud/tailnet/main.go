//go:build !js

// hive-tailnet: embedded Tailscale (tsnet) for Hive Server (`serve`), devices (`dial`), and wasm build tags (`tags`).
package main

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/http/httputil"
	"net/netip"
	"net/url"
	"os"
	"sort"
	"strings"
	"sync"
	"time"

	"tailscale.com/feature/featuretags"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
)

var (
	mu   sync.Mutex
	last string
)

func say(v map[string]string) {
	b, _ := json.Marshal(v)
	mu.Lock()
	defer mu.Unlock()
	if string(b) == last {
		return
	}
	last = string(b)
	fmt.Println(string(b))
}

func main() {
	log.SetFlags(0)
	if len(os.Args) > 1 && os.Args[1] == "tags" {
		fmt.Println(strings.Join(featuretags.MinTags("c2n", "dns", "health", "ipnbus", "netstack"), ","))
		return
	}
	if len(os.Args) < 2 || (os.Args[1] != "serve" && os.Args[1] != "dial") {
		log.Fatal("usage: hive-tailnet serve|dial|tags --state DIR --name NAME --to TARGET [--listen ADDR]")
	}
	mode := os.Args[1]
	f := flag.NewFlagSet(mode, flag.ExitOnError)
	state, name, to, listen := f.String("state", "", ""), f.String("name", "hive", ""), f.String("to", "", ""), f.String("listen", "127.0.0.1:0", "")
	f.Parse(os.Args[2:])
	if *state == "" || *to == "" {
		log.Fatal("--state and --to are required")
	}
	go func() { io.Copy(io.Discard, os.Stdin); os.Exit(0) }()
	s := &tsnet.Server{Dir: *state, Hostname: *name, Logf: func(string, ...any) {}, UserLogf: func(string, ...any) {}}
	if err := s.Start(); err != nil {
		say(map[string]string{"error": err.Error()}); os.Exit(1)
	}
	defer s.Close()
	host := ready(s)
	if mode == "serve" { serve(s, host, *to) } else { dial(s, *to, *listen) }
}

func ready(s *tsnet.Server) string {
	lc, err := s.LocalClient()
	if err != nil { say(map[string]string{"error": err.Error()}); os.Exit(1) }
	for {
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		st, err := lc.StatusWithoutPeers(ctx); cancel()
		switch {
		case err != nil: say(map[string]string{"error": err.Error()})
		case st.BackendState == "NeedsLogin" && st.AuthURL != "": say(map[string]string{"login": st.AuthURL})
		case st.BackendState == "Running" && st.Self != nil:
			if st.CurrentTailnet != nil && st.CurrentTailnet.MagicDNSEnabled && st.Self.DNSName != "" { return strings.TrimSuffix(st.Self.DNSName, ".") }
			if ip4, _ := s.TailscaleIPs(); ip4.IsValid() { return ip4.String() }
		}
		time.Sleep(2 * time.Second)
	}
}

func serve(s *tsnet.Server, host, to string) {
	ln, err := s.Listen("tcp", ":80")
	if err != nil { say(map[string]string{"error": err.Error()}); os.Exit(1) }
	target := &url.URL{Scheme: "http", Host: to}
	proxy := httputil.NewSingleHostReverseProxy(target)
	lc, _ := s.LocalClient()
	owner := ownerOf(s)
	proxy.Director = func(r *http.Request) {
		peer, _, _ := net.SplitHostPort(r.RemoteAddr)
		r.URL.Scheme, r.URL.Host = target.Scheme, target.Host
		r.Header.Set("X-Forwarded-For", peer); r.Header.Set("X-Forwarded-Proto", "http")
		r.Header.Del("X-Hive-Tailnet-Owner"); r.Header.Del("X-Hive-Tailnet-Device")
		ctx, cancel := context.WithTimeout(r.Context(), 5*time.Second); defer cancel()
		if who, err := lc.WhoIs(ctx, r.RemoteAddr); err == nil && who.Node != nil && who.UserProfile != nil {
			r.Header.Set("X-Hive-Tailnet-Device", who.Node.ComputedName)
			if owner != 0 && who.UserProfile.ID == owner && !who.Node.IsTagged() { r.Header.Set("X-Hive-Tailnet-Owner", "1") }
		}
	}
	msg := map[string]string{"address": "http://" + host}
	if a, t := startControl(s); a != "" { msg["ctl"], msg["ctl_token"] = "http://"+a, t }
	say(msg)
	if err := http.Serve(ln, proxy); err != nil { say(map[string]string{"error": err.Error()}); os.Exit(1) }
}

func startControl(s *tsnet.Server) (string, string) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil { return "", "" }
	raw := make([]byte, 24)
	if _, err := rand.Read(raw); err != nil { ln.Close(); return "", "" }
	tok, mux := hex.EncodeToString(raw), http.NewServeMux()
	auth := func(r *http.Request) bool { return r.Header.Get("Authorization") == "Bearer "+tok }
	mux.HandleFunc("/peers", func(w http.ResponseWriter, r *http.Request) {
		if !auth(r) { http.Error(w, "unauthorized", 401); return }
		lc, err := s.LocalClient(); if err != nil { http.Error(w, err.Error(), 500); return }
		ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second); defer cancel()
		st, err := lc.Status(ctx); if err != nil { http.Error(w, err.Error(), 502); return }
		peers := hiveServers(st, s.HTTPClient()); if peers == nil { peers = []string{} }
		w.Header().Set("Content-Type", "application/json"); json.NewEncoder(w).Encode(peers)
	})
	proxyPeer := func(w http.ResponseWriter, r *http.Request, method, param, path string) {
		if !auth(r) { http.Error(w, "unauthorized", 401); return }
		base := strings.TrimRight(r.URL.Query().Get(param), "/")
		if !isTailnetURL(base) { http.Error(w, "invalid tailnet server", 400); return }
		req, err := http.NewRequestWithContext(r.Context(), method, base+path, r.Body)
		if err != nil { http.Error(w, err.Error(), 400); return }
		if ct := r.Header.Get("Content-Type"); ct != "" { req.Header.Set("Content-Type", ct) }
		resp, err := s.HTTPClient().Do(req); if err != nil { http.Error(w, err.Error(), 502); return }
		defer resp.Body.Close()
		if ct := resp.Header.Get("Content-Type"); ct != "" { w.Header().Set("Content-Type", ct) }
		w.WriteHeader(resp.StatusCode); io.Copy(w, resp.Body)
	}
	mux.HandleFunc("/backup", func(w http.ResponseWriter, r *http.Request) { proxyPeer(w, r, "GET", "from", "/api/server/backup") })
	mux.HandleFunc("/retire", func(w http.ResponseWriter, r *http.Request) { proxyPeer(w, r, "POST", "target", "/api/server/retire") })
	go http.Serve(ln, mux)
	return ln.Addr().String(), tok
}

func ownerOf(s *tsnet.Server) tailcfg.UserID {
	lc, err := s.LocalClient(); if err != nil { return 0 }
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second); defer cancel()
	if st, err := lc.StatusWithoutPeers(ctx); err == nil && st.Self != nil { return st.Self.UserID }
	return 0
}

func dial(s *tsnet.Server, to, listen string) {
	if to == "auto" {
		for {
			if lc, err := s.LocalClient(); err == nil {
				ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second); st, err := lc.Status(ctx); cancel()
				if err == nil { if srv := hiveServer(st, s.HTTPClient()); srv != "" { to = srv; break } }
			}
			say(map[string]string{"looking": "no Hive Server is online on this Tailscale account yet"}); time.Sleep(5 * time.Second)
		}
		say(map[string]string{"server": to})
	} else if !healthy(s.HTTPClient(), to) {
		if lc, err := s.LocalClient(); err == nil {
			ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second); st, err := lc.Status(ctx); cancel()
			if err == nil { if alt := hiveServer(st, s.HTTPClient()); alt != "" && alt != to { to = alt; say(map[string]string{"server": to}) } }
		}
	}
	target, err := url.Parse(to); if err != nil || target.Host == "" { say(map[string]string{"error": "bad server: " + to}); os.Exit(1) }
	ln, err := net.Listen("tcp", listen); if err != nil { say(map[string]string{"error": err.Error()}); os.Exit(1) }
	proxy := httputil.NewSingleHostReverseProxy(target)
	proxy.Transport = s.HTTPClient().Transport
	dir := proxy.Director; proxy.Director = func(r *http.Request) { dir(r); r.Host = target.Host }
	proxy.ModifyResponse = func(res *http.Response) error {
		for i, c := range res.Header.Values("Set-Cookie") {
			if i == 0 { res.Header.Del("Set-Cookie") }
			res.Header.Add("Set-Cookie", strings.ReplaceAll(c, "; Secure", ""))
		}
		return nil
	}
	say(map[string]string{"address": "http://" + ln.Addr().String()})
	if err := http.Serve(ln, proxy); err != nil { say(map[string]string{"error": err.Error()}); os.Exit(1) }
}

func isDeviceNode(h string) bool {
	for _, p := range []string{"hive-browser", "hive-mac", "hive-windows", "hive-iphone", "hive-phone"} { if strings.HasPrefix(h, p) { return true } }
	return false
}
func isPrimaryServerName(h string) bool {
	if h == "hive" { return true }
	suf, ok := strings.CutPrefix(h, "hive-")
	if !ok || suf == "" { return false }
	for _, r := range suf { if r < '0' || r > '9' { return false } }
	return true
}
func peerAddress(st *ipnstate.Status, p *ipnstate.PeerStatus) string {
	if st.CurrentTailnet == nil || st.CurrentTailnet.MagicDNSEnabled { if h := strings.TrimSuffix(p.DNSName, "."); h != "" { return h } }
	for _, ip := range p.TailscaleIPs { if ip.Is4() { return ip.String() } }
	if len(p.TailscaleIPs) > 0 { return "[" + p.TailscaleIPs[0].String() + "]" }
	return ""
}
func hiveServers(st *ipnstate.Status, c *http.Client) []string {
	type cand struct { primary bool; name, addr string }
	var cands []cand
	for _, k := range st.Peers() {
		p := st.Peer[k]; name := strings.ToLower(p.HostName)
		if !p.Online || !strings.HasPrefix(name, "hive") || isDeviceNode(name) { continue }
		if addr := peerAddress(st, p); addr != "" { cands = append(cands, cand{isPrimaryServerName(name), name, addr}) }
	}
	sort.SliceStable(cands, func(i, j int) bool { if cands[i].primary != cands[j].primary { return cands[i].primary }; return cands[i].name < cands[j].name })
	var out []string
	for _, it := range cands { if u := "http://" + it.addr; healthy(c, u) { out = append(out, u) } }
	return out
}
func hiveServer(st *ipnstate.Status, c *http.Client) string {
	if s := hiveServers(st, c); len(s) > 0 { return s[0] }; return ""
}
func isTailnetURL(raw string) bool {
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != "http" || u.Host == "" || (u.Port() != "" && u.Port() != "80") { return false }
	h := strings.ToLower(u.Hostname())
	if strings.HasSuffix(h, ".ts.net") { return true }
	ip, err := netip.ParseAddr(h); if err != nil { return false }
	if ip.Is4() { b := ip.As4(); return b[0] == 100 && b[1] >= 64 && b[1] < 128 }
	b := ip.As16(); return b[0] == 0xfd && b[1] == 0x7a && b[2] == 0x11 && b[3] == 0x5c && b[4] == 0xa1 && b[5] == 0xe0
}
func healthy(c *http.Client, server string) bool {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second); defer cancel()
	req, err := http.NewRequestWithContext(ctx, "GET", server+"/health", nil); if err != nil { return false }
	r, err := c.Do(req); if err != nil { return false }
	defer r.Body.Close()
	var h struct{ Ok bool }
	return json.NewDecoder(r.Body).Decode(&h) == nil && h.Ok
}
