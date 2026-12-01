package main

import "testing"

func TestServerNameClassificationAndTailnetURLs(t *testing.T) {
	if !isPrimaryServerName("hive") || !isPrimaryServerName("hive-1") || !isPrimaryServerName("hive-42") {
		t.Fatal("expected hive and hive-<n> to be primary server names")
	}
	if isPrimaryServerName("hive-browser-1") || isPrimaryServerName("hive-mac-laptop") {
		t.Fatal("device nodes must not be primary server names")
	}
	if !isDeviceNode("hive-browser-chrome") || !isDeviceNode("hive-mac-air") || !isDeviceNode("hive-windows-pc") || !isDeviceNode("hive-iphone") {
		t.Fatal("expected device prefixes to be detected")
	}
	if isDeviceNode("hive") || isDeviceNode("hive-2") {
		t.Fatal("server names must not be classified as device nodes")
	}
	for _, ok := range []string{"http://hive.tail1234.ts.net", "http://100.100.1.2", "http://[fd7a:115c:a1e0::1]"} {
		if !isTailnetURL(ok) {
			t.Fatalf("expected %s to be accepted as tailnet URL", ok)
		}
	}
	for _, bad := range []string{"https://hive.tail1234.ts.net", "http://127.0.0.1:8790", "http://example.com", "http://hive.tail1234.ts.net:8080"} {
		if isTailnetURL(bad) {
			t.Fatalf("expected %s to be rejected", bad)
		}
	}
}
