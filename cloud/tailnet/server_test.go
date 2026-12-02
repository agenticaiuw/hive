//go:build !js

package main

import "testing"

func TestServerNameClassification(t *testing.T) {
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
}
