import NetworkExtension

@_silgen_name("hive_reflect_ipv4")
private func reflectIPv4(_ bytes: UnsafeMutablePointer<UInt8>, _ count: Int) -> Bool

/// Device-local packet tunnel reflecting 10.7.1.1 <-> 10.7.0.1 for local developer services.
final class PacketTunnelProvider: NEPacketTunnelProvider {
    private var active = false
    override func startTunnel(options: [String: NSObject]?, completionHandler: @escaping (Error?) -> Void) {
        let s = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: "10.7.0.1")
        let v4 = NEIPv4Settings(addresses: ["10.7.1.1"], subnetMasks: ["255.255.255.255"])
        v4.includedRoutes = [NEIPv4Route(destinationAddress: "10.7.0.1", subnetMask: "255.255.255.255")]
        v4.excludedRoutes = [.default()]
        s.ipv4Settings = v4; s.mtu = 1500
        setTunnelNetworkSettings(s) { err in
            guard err == nil else { completionHandler(err); return }
            self.active = true; self.read(); completionHandler(nil)
        }
    }
    override func stopTunnel(with reason: NEProviderStopReason, completionHandler: @escaping () -> Void) { active = false; completionHandler() }
    private func read() {
        guard active else { return }
        packetFlow.readPackets { [weak self] pkts, protos in
            guard let self, self.active else { return }
            let out: [Data] = pkts.enumerated().compactMap { i, p in
                guard protos[i].int32Value == AF_INET else { return nil }
                var p = p
                return p.withUnsafeMutableBytes { b in b.baseAddress.map { reflectIPv4($0.assumingMemoryBound(to: UInt8.self), b.count) } ?? false } ? p : nil
            }
            if !out.isEmpty { self.packetFlow.writePackets(out, withProtocols: Array(repeating: NSNumber(value: AF_INET), count: out.count)) }
            self.read()
        }
    }
}
