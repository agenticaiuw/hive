//go:build js && wasm

// Browser-extension userspace Tailscale node (netstack + DERP over WebSocket), exposed as window.hiveTailnet.
package main

import (
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/netip"
	"sort"
	"strings"
	"syscall/js"
	"time"

	"tailscale.com/control/controlclient"
	"tailscale.com/ipn"
	"tailscale.com/ipn/ipnlocal"
	"tailscale.com/net/netns"
	"tailscale.com/net/tsdial"
	"tailscale.com/tsd"
	"tailscale.com/types/logid"
	"tailscale.com/wgengine"
	"tailscale.com/wgengine/netstack"
)

var (
	lb     *ipnlocal.LocalBackend
	client *http.Client
)

func main() {
	js.Global().Set("hiveTailnet", js.ValueOf(map[string]any{"start": js.FuncOf(start), "fetch": js.FuncOf(fetch), "peers": js.FuncOf(peers), "find": js.FuncOf(find)}))
	select {}
}

func start(_ js.Value, args []js.Value) any {
	store, hostname, status, logf := args[0], args[1].String(), args[2], log.Printf
	netns.SetEnabled(false)
	sys := tsd.NewSystem(); sys.Set(jsStore{store})
	dialer := &tsdial.Dialer{Logf: logf}; dialer.SetBus(sys.Bus.Get())
	eng, err := wgengine.NewUserspaceEngine(logf, wgengine.Config{Dialer: dialer, SetSubsystem: sys.Set, ControlKnobs: sys.ControlKnobs(), HealthTracker: sys.HealthTracker.Get(), ExtraRootCAs: sys.ExtraRootCAs, Metrics: sys.UserMetricsRegistry(), EventBus: sys.Bus.Get()})
	if err != nil { return err.Error() }
	sys.Set(eng)
	ns, err := netstack.Create(logf, sys.Tun.Get(), eng, sys.MagicSock.Get(), dialer, sys.DNSManager.Get(), sys.ProxyMapper())
	if err != nil { return err.Error() }
	sys.Set(ns); ns.ProcessLocalIPs = true
	dialer.UseNetstackForIP = func(netip.Addr) bool { return true }
	dialer.NetstackDialTCP = func(ctx context.Context, dst netip.AddrPort) (net.Conn, error) { c, err := ns.DialContextTCP(ctx, dst); if err != nil { return nil, err }; return c, nil }
	dialer.NetstackDialUDP = func(ctx context.Context, dst netip.AddrPort) (net.Conn, error) { c, err := ns.DialContextUDP(ctx, dst); if err != nil { return nil, err }; return c, nil }
	sys.NetstackRouter.Set(true); sys.Tun.Get().Start()
	if lb, err = ipnlocal.NewLocalBackend(logf, logid.PublicID{}, sys, controlclient.LoginDefault); err != nil { return err.Error() }
	if err := ns.Start(lb); err != nil { return err.Error() }
	client = &http.Client{Transport: &http.Transport{DialContext: dialer.UserDial}}
	state, url := "Starting", ""
	lb.SetNotifyCallback(func(n ipn.Notify) {
		if n.State != nil {
			state = n.State.String()
			if *n.State == ipn.NeedsLogin { go lb.StartLoginInteractive(context.Background()) }
			if *n.State == ipn.Running { url = "" }
		}
		if n.BrowseToURL != nil { url = *n.BrowseToURL }
		if n.State != nil || n.BrowseToURL != nil { status.Invoke(map[string]any{"state": state, "url": url}) }
	})
	go func() { if err := lb.Start(ipn.Options{UpdatePrefs: &ipn.Prefs{ControlURL: ipn.DefaultControlURL, WantRunning: true, Hostname: hostname}}); err != nil { logf("tailnet: %v", err) } }()
	return nil
}

func fetch(_ js.Value, args []js.Value) any {
	u, init := args[0].String(), args[1]
	str := func(k, def string) string { if v := init.Get(k); v.Type() == js.TypeString { return v.String() }; return def }
	return promise(func() (any, error) {
		to := 40 * time.Second; if t := init.Get("timeout"); t.Type() == js.TypeNumber { to = time.Duration(t.Int()) * time.Millisecond }
		ctx, cancel := context.WithTimeout(context.Background(), to); defer cancel()
		for lb == nil || lb.State() != ipn.Running {
			select { case <-ctx.Done(): return nil, errors.New("browser Tailscale not connected"); case <-time.After(250 * time.Millisecond): }
		}
		req, err := http.NewRequestWithContext(ctx, str("method", "GET"), u, strings.NewReader(str("body", ""))); if err != nil { return nil, err }
		if h := init.Get("headers"); h.Type() == js.TypeObject {
			keys := js.Global().Get("Object").Call("keys", h)
			for i := range keys.Length() { k := keys.Index(i).String(); req.Header.Set(k, h.Get(k).String()) }
		}
		res, err := client.Do(req); if err != nil { return nil, err }
		defer res.Body.Close()
		body, err := io.ReadAll(res.Body); if err != nil { return nil, err }
		hdrs := map[string]any{}; for k, v := range res.Header { hdrs[strings.ToLower(k)] = strings.Join(v, ", ") }
		return map[string]any{"status": res.StatusCode, "headers": hdrs, "body": string(body)}, nil
	})
}

func peers(js.Value, []js.Value) any {
	all := []any{}; if lb == nil || lb.State() != ipn.Running { return all }
	for _, p := range lb.Status().Peer {
		ips := []any{}; for _, ip := range p.TailscaleIPs { ips = append(ips, ip.String()) }
		all = append(all, map[string]any{"online": p.Online, "hostName": p.HostName, "dnsName": p.DNSName, "ips": ips})
	}
	return all
}

func find(js.Value, []js.Value) any {
	return promise(func() (any, error) {
		if lb == nil || lb.State() != ipn.Running { return nil, nil }
		st := lb.Status()
		type cand struct { pri bool; name, addr string }
		var cs []cand
		for _, k := range st.Peers() {
			p := st.Peer[k]; n := strings.ToLower(p.HostName)
			if !p.Online || !strings.HasPrefix(n, "hive") || strings.HasPrefix(n, "hive-browser") || strings.HasPrefix(n, "hive-mac") || strings.HasPrefix(n, "hive-windows") || strings.HasPrefix(n, "hive-iphone") || strings.HasPrefix(n, "hive-phone") { continue }
			addr := ""; if st.CurrentTailnet == nil || st.CurrentTailnet.MagicDNSEnabled { addr = strings.TrimSuffix(p.DNSName, ".") }
			if addr == "" { for _, ip := range p.TailscaleIPs { if ip.Is4() { addr = ip.String(); break } } }
			if addr != "" { cs = append(cs, cand{n == "hive", n, addr}) }
		}
		sort.SliceStable(cs, func(i, j int) bool { if cs[i].pri != cs[j].pri { return cs[i].pri }; return cs[i].name < cs[j].name })
		for _, c := range cs {
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			req, _ := http.NewRequestWithContext(ctx, "GET", "http://"+c.addr+"/health", nil)
			r, err := client.Do(req); cancel()
			if err == nil { var h struct{ Ok bool }; ok := json.NewDecoder(r.Body).Decode(&h) == nil && h.Ok; r.Body.Close(); if ok { return "http://" + c.addr, nil } }
		}
		return nil, nil
	})
}

type jsStore struct{ js.Value }
func (s jsStore) ReadState(id ipn.StateKey) ([]byte, error) { v := s.Call("getState", string(id)); if v.Type() != js.TypeString || v.String() == "" { return nil, ipn.ErrStateNotExist }; return hex.DecodeString(v.String()) }
func (s jsStore) WriteState(id ipn.StateKey, bs []byte) error { s.Call("setState", string(id), hex.EncodeToString(bs)); return nil }
func promise(f func() (any, error)) js.Value {
	return js.Global().Get("Promise").New(js.FuncOf(func(_ js.Value, args []js.Value) any {
		go func() { if v, err := f(); err != nil { args[1].Invoke(fmt.Sprint(err)) } else { args[0].Invoke(v) } }(); return nil
	}))
}
