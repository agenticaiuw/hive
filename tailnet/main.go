//go:build !js

// hive-tailnet: Tailscale built into Hive (tailscale.com/tsnet). Hive Server is on its owner's tailnet wherever it runs (a
// laptop or a VM), and their devices reach it there, with nobody installing the Tailscale app. Traffic between them is
// end-to-end encrypted (WireGuard).
//
//	hive-tailnet serve --state DIR --name hive --to 127.0.0.1:8790
//	    the Hive server: joins the owner's tailnet as `name` and serves http://<name>.<tailnet>.ts.net (its 100.x address
//	    when the tailnet has MagicDNS off) through to `to`. Plain HTTP inside the tailnet: WireGuard already encrypts it end to
//	    end and only the owner's devices reach it, so the owner never has to turn on HTTPS certificates in Tailscale's console.
//	hive-tailnet dial --state DIR --name NAME --to http://hive.<tailnet>.ts.net|auto --listen 127.0.0.1:PORT
//	    a Hive device: a plain-HTTP port on this computer that reaches the server across the tailnet; `auto` finds the
//	    owner's Hive Server on their tailnet itself and says {"server": url}
//
// The server tells Hive whose device each request comes from (X-Hive-Tailnet-Owner: 1 when the device is signed in to the
// same Tailscale account as the server, X-Hive-Tailnet-Device: its name).
//
// It says what's happening as one JSON line per change on stdout: {"login": url} until the owner signs in, {"address": url}
// once serving, {"looking": text} while `auto` hasn't found the server yet, {"server": url} when it has, {"error": text}. It
// stops when its stdin closes, so it never outlives the program that started it.
//
// The browser extension's Tailscale is this module too, built for the browser: wasm.go, built by wasm.sh.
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
	"net/url"
	"os"
	"strings"
	"sync"
	"time"

	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
)

var (
	mu   sync.Mutex
	last string
)

// say prints a state line once: the same state twice in a row is said once.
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
	if len(os.Args) < 2 || (os.Args[1] != "serve" && os.Args[1] != "dial") {
		log.Fatal("usage: hive-tailnet serve|dial --state DIR --name NAME --to TARGET [--listen ADDR]")
	}
	mode := os.Args[1]
	f := flag.NewFlagSet(mode, flag.ExitOnError)
	state := f.String("state", "", "where the node keeps its keys")
	name := f.String("name", "hive", "this node's name on the tailnet")
	to := f.String("to", "", "serve: the local Hive server (host:port); dial: the Hive server's tailnet address")
	listen := f.String("listen", "127.0.0.1:0", "dial: the local address to listen on")
	f.Parse(os.Args[2:])
	if *state == "" || *to == "" {
		log.Fatal("--state and --to are required")
	}
	// Whoever started it decides how long it lives.
	go func() { io.Copy(io.Discard, os.Stdin); os.Exit(0) }()

	s := &tsnet.Server{Dir: *state, Hostname: *name, Logf: func(string, ...any) {}, UserLogf: func(string, ...any) {}}
	if err := s.Start(); err != nil {
		say(map[string]string{"error": err.Error()})
		os.Exit(1)
	}
	defer s.Close()
	host := ready(s)
	if mode == "serve" {
		serve(s, host, *to)
	} else {
		dial(s, *to, *listen)
	}
}

// ready waits for the owner's sign-in, saying what they need to do, and returns this node's name on the tailnet (like
// hive.tail1234.ts.net), or its 100.x address when the tailnet has MagicDNS off.
func ready(s *tsnet.Server) string {
	lc, err := s.LocalClient()
	if err != nil {
		say(map[string]string{"error": err.Error()})
		os.Exit(1)
	}
	for {
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		st, err := lc.StatusWithoutPeers(ctx)
		cancel()
		switch {
		case err != nil:
			say(map[string]string{"error": err.Error()})
		case st.BackendState == "NeedsLogin" && st.AuthURL != "":
			say(map[string]string{"login": st.AuthURL})
		case st.BackendState == "Running" && st.Self != nil:
			if st.CurrentTailnet != nil && st.CurrentTailnet.MagicDNSEnabled && st.Self.DNSName != "" {
				return strings.TrimSuffix(st.Self.DNSName, ".")
			}
			if ip4, _ := s.TailscaleIPs(); ip4.IsValid() {
				return ip4.String()
			}
		}
		time.Sleep(2 * time.Second)
	}
}

// serve publishes the local Hive server on the tailnet.
func serve(s *tsnet.Server, host, to string) {
	ln, err := s.Listen("tcp", ":80")
	if err != nil {
		say(map[string]string{"error": err.Error()})
		os.Exit(1)
	}
	target := &url.URL{Scheme: "http", Host: to}
	proxy := httputil.NewSingleHostReverseProxy(target)
	lc, _ := s.LocalClient()
	owner := ownerOf(s)
	// Hive sees who's asking: the device's tailnet address, and whether Tailscale says it's the owner's own. Headers that say
	// so only ever come from here: any a device sends are dropped.
	proxy.Director = func(r *http.Request) {
		peer, _, _ := net.SplitHostPort(r.RemoteAddr)
		r.URL.Scheme, r.URL.Host = target.Scheme, target.Host
		r.Header.Set("X-Forwarded-For", peer)
		r.Header.Set("X-Forwarded-Proto", "http")
		r.Header.Del("X-Hive-Tailnet-Owner")
		r.Header.Del("X-Hive-Tailnet-Device")
		ctx, cancel := context.WithTimeout(r.Context(), 5*time.Second)
		defer cancel()
		if who, err := lc.WhoIs(ctx, r.RemoteAddr); err == nil && who.Node != nil && who.UserProfile != nil {
			r.Header.Set("X-Hive-Tailnet-Device", who.Node.ComputedName)
			if owner != 0 && who.UserProfile.ID == owner && !who.Node.IsTagged() {
				r.Header.Set("X-Hive-Tailnet-Owner", "1")
			}
		}
	}
	ctlAddr, ctlToken := startControl(s)
	msg := map[string]string{"address": "http://" + host}
	if ctlAddr != "" {
		msg["ctl"] = "http://" + ctlAddr
		msg["ctl_token"] = ctlToken
	}
	say(msg)
	if err := http.Serve(ln, proxy); err != nil {
		say(map[string]string{"error": err.Error()})
		os.Exit(1)
	}
}

// startControl opens a localhost-only helper API for hive-server to discover sibling Hive Servers on the owner's tailnet
// and pull a backup or retire the old server during a move.
func startControl(s *tsnet.Server) (string, string) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return "", ""
	}
	raw := make([]byte, 24)
	if _, err := rand.Read(raw); err != nil {
		ln.Close()
		return "", ""
	}
	token := hex.EncodeToString(raw)
	mux := http.NewServeMux()
	auth := func(r *http.Request) bool { return r.Header.Get("Authorization") == "Bearer "+token }
	mux.HandleFunc("/peers", func(w http.ResponseWriter, r *http.Request) {
		if !auth(r) {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		lc, err := s.LocalClient()
		if err != nil {
			http.Error(w, err.Error(), http.StatusInternalServerError)
			return
		}
		ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second)
		defer cancel()
		st, err := lc.Status(ctx)
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadGateway)
			return
		}
		peers := hiveServers(st, s.HTTPClient())
		if peers == nil {
			peers = []string{}
		}
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(peers)
	})
	proxyPeer := func(w http.ResponseWriter, r *http.Request, method, param, path string) {
		if !auth(r) {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		base := strings.TrimRight(r.URL.Query().Get(param), "/")
		if !isTailnetURL(base) {
			http.Error(w, "invalid tailnet server", http.StatusBadRequest)
			return
		}
		req, err := http.NewRequestWithContext(r.Context(), method, base+path, r.Body)
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		if ct := r.Header.Get("Content-Type"); ct != "" {
			req.Header.Set("Content-Type", ct)
		}
		resp, err := s.HTTPClient().Do(req)
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadGateway)
			return
		}
		defer resp.Body.Close()
		if ct := resp.Header.Get("Content-Type"); ct != "" {
			w.Header().Set("Content-Type", ct)
		}
		w.WriteHeader(resp.StatusCode)
		io.Copy(w, resp.Body)
	}
	mux.HandleFunc("/backup", func(w http.ResponseWriter, r *http.Request) {
		proxyPeer(w, r, "GET", "from", "/api/server/backup")
	})
	mux.HandleFunc("/retire", func(w http.ResponseWriter, r *http.Request) {
		proxyPeer(w, r, "POST", "target", "/api/server/retire")
	})
	go http.Serve(ln, mux)
	return ln.Addr().String(), token
}

// ownerOf is the Tailscale account the server is signed in to.
func ownerOf(s *tsnet.Server) tailcfg.UserID {
	lc, err := s.LocalClient()
	if err != nil {
		return 0
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if st, err := lc.StatusWithoutPeers(ctx); err == nil && st.Self != nil {
		return st.Self.UserID
	}
	return 0
}

// find waits for the owner's Hive Server to be online on their tailnet (server.go).
func find(s *tsnet.Server) string {
	lc, err := s.LocalClient()
	if err != nil {
		return ""
	}
	for {
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		st, err := lc.Status(ctx)
		cancel()
		if err == nil {
			if server := hiveServer(st, s.HTTPClient()); server != "" {
				return server
			}
		}
		say(map[string]string{"looking": "no Hive Server is online on this Tailscale account yet"})
		time.Sleep(5 * time.Second)
	}
}

// dial gives this computer a plain-HTTP port that reaches the Hive server across the tailnet (encrypted by WireGuard).
func dial(s *tsnet.Server, to, listen string) {
	if to == "auto" {
		to = find(s)
		say(map[string]string{"server": to})
	} else if !healthy(s.HTTPClient(), to) {
		// If the saved server moved to another computer (e.g. hive-1.<tailnet>.ts.net), switch to it automatically.
		if lc, err := s.LocalClient(); err == nil {
			ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
			st, err := lc.Status(ctx)
			cancel()
			if err == nil {
				if alt := hiveServer(st, s.HTTPClient()); alt != "" && alt != to {
					to = alt
					say(map[string]string{"server": to})
				}
			}
		}
	}
	target, err := url.Parse(to)
	if err != nil || target.Host == "" {
		say(map[string]string{"error": "not a server address: " + to})
		os.Exit(1)
	}
	ln, err := net.Listen("tcp", listen)
	if err != nil {
		say(map[string]string{"error": err.Error()})
		os.Exit(1)
	}
	proxy := httputil.NewSingleHostReverseProxy(target)
	proxy.Transport = s.HTTPClient().Transport
	director := proxy.Director
	proxy.Director = func(r *http.Request) { director(r); r.Host = target.Host }
	// The door is plain HTTP on this computer only, where a browser won't keep a Secure cookie.
	proxy.ModifyResponse = func(res *http.Response) error {
		for i, c := range res.Header.Values("Set-Cookie") {
			if i == 0 {
				res.Header.Del("Set-Cookie")
			}
			res.Header.Add("Set-Cookie", strings.ReplaceAll(c, "; Secure", ""))
		}
		return nil
	}
	say(map[string]string{"address": "http://" + ln.Addr().String()})
	if err := http.Serve(ln, proxy); err != nil {
		say(map[string]string{"error": err.Error()})
		os.Exit(1)
	}
}
