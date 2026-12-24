// macOS native Packet Tunnel provider for MuxLayer TUN mode.
//
// Platform responsibilities kept here:
// - pump raw IP packets between NEPacketTunnelProvider.packetFlow and the
//   authenticated local bridge, with a bounded queue and on-demand reads so a
//   slow gateway applies backpressure instead of growing memory;
// - install only the tunnel routes/DNS/bypass routes supplied by the host
//   configuration, and clear them with setTunnelNetworkSettings(nil) on stop;
// - fail the tunnel closed when the gateway bridge disappears or rejects the
//   session.
//
// Policy evaluation, IPv4/IPv6 + TCP/UDP processing, DNS/Fake-IP, routing and
// connection accounting all live in the Rust `meshvia-gateway::tun` data plane
// behind the bridge. The extension never makes per-application claims and
// never falls back to a different egress.

import Foundation
import Network
import NetworkExtension
import os

private struct TunSessionReply: Codable {
    let ok: Bool
    let error: String?
}

final class PacketTunnelProvider: NEPacketTunnelProvider {
    private let logger = Logger(subsystem: "com.mengmian.agentgate.tun", category: "provider")
    private let stateQueue = DispatchQueue(label: "com.mengmian.agentgate.tun.state")
    private let ioQueue = DispatchQueue(label: "com.mengmian.agentgate.tun.io")

    // ioQueue-owned state.
    private var socket: UnixSocket?
    private var lineAccumulator = LineAccumulator()
    private var frameAccumulator = FrameAccumulator()
    private var pendingStart: ((Error?) -> Void)?
    private var tunnelSettings: NEPacketTunnelNetworkSettings?
    private var authenticated = false
    private var sessionAccepted = false
    private var readInFlight = false
    private let maxPacketSize = 65_535
    private let highWaterBytes = 2 * 1024 * 1024

    // stateQueue-owned.
    private var running = false
    private var stopping = false

    override func startTunnel(
        options: [String: NSObject]?,
        completionHandler: @escaping (Error?) -> Void
    ) {
        guard let path = options?["socketPath"] as? String, !path.isEmpty,
              let token = options?["token"] as? String, !token.isEmpty else {
            completionHandler(Self.tunnelError(code: 1, "missing_bridge_configuration"))
            return
        }
        guard let settings = Self.buildSettings(options) else {
            completionHandler(Self.tunnelError(code: 2, "invalid_tunnel_settings"))
            return
        }
        stateQueue.sync {
            running = true
            stopping = false
        }
        ioQueue.async { [weak self] in
            guard let self else {
                completionHandler(Self.tunnelError(code: 3, "provider_released"))
                return
            }
            self.pendingStart = completionHandler
            self.tunnelSettings = settings
            self.authenticated = false
            self.sessionAccepted = false
            self.readInFlight = false
            self.lineAccumulator = LineAccumulator()
            self.frameAccumulator = FrameAccumulator()
            guard let socket = UnixSocket(path: path) else {
                self.failStart("bridge_socket_unavailable")
                return
            }
            self.socket = socket
            socket.onData = { [weak self] data in
                self?.ioQueue.async { self?.consume(data) }
            }
            socket.onClosed = { [weak self] reason in
                self?.ioQueue.async { self?.handleClosed(reason) }
            }
            socket.onDrain = { [weak self] in
                self?.ioQueue.async { self?.pumpPacketsIfNeeded() }
            }
            socket.startReading()
            do {
                let hello = IPCHello(
                    version: 1,
                    token: token,
                    client: "muxlayer-tun-extension"
                )
                socket.write(try IPCFrame.encodeJSONLine(hello))
            } catch {
                self.failStart("hello_encode_failed")
            }
        }
    }

    override func stopTunnel(
        with reason: NEProviderStopReason,
        completionHandler: @escaping () -> Void
    ) {
        stateQueue.sync {
            running = false
            stopping = true
        }
        ioQueue.async { [weak self] in
            guard let self else {
                completionHandler()
                return
            }
            self.authenticated = false
            self.sessionAccepted = false
            self.readInFlight = false
            let pending = self.pendingStart
            self.pendingStart = nil
            pending?(Self.tunnelError(code: 3, "start_cancelled"))
            self.socket?.close()
            self.socket = nil
            self.tunnelSettings = nil
            self.setTunnelNetworkSettings(nil) { _ in
                completionHandler()
            }
        }
    }

    override func sleep(completionHandler: @escaping () -> Void) {
        completionHandler()
    }

    override func wake() {}

    override func handleAppMessage(
        _ messageData: Data,
        completionHandler: ((Data?) -> Void)?
    ) {
        var reply: [String: Any] = ["ok": false]
        if let object = try? JSONSerialization.jsonObject(with: messageData) as? [String: Any],
           (object["op"] as? String) == "health" {
            let (alive, stoppingNow) = stateQueue.sync { (running, stopping) }
            let (socketPresent, authed, accepted) = ioQueue.sync {
                (socket != nil, authenticated, sessionAccepted)
            }
            reply = [
                "ok": true,
                "running": alive,
                "healthy": !stoppingNow && socketPresent,
                "authenticated": authed,
                "session_accepted": accepted,
            ]
        }
        completionHandler?(try? JSONSerialization.data(withJSONObject: reply))
    }

    // MARK: - Bridge authentication and packet pump (ioQueue only)

    private func consume(_ data: Data) {
        guard !isStopping() else { return }
        if !authenticated {
            for line in lineAccumulator.append(data) {
                guard let reply = try? IPCFrame.decode(IPCAuthReply.self, from: line),
                      reply.ok,
                      reply.gatewayAvailable == true else {
                    failStart("bridge_auth_failed")
                    return
                }
                authenticated = true
                lineAccumulator = LineAccumulator()
                socket?.write(Data("{\"op\":\"tun_session\"}\n".utf8))
                return
            }
            return
        }
        if !sessionAccepted {
            // The bridge only acknowledges the TUN session after the gateway
            // outbound bypass is active; installing routes before this ack
            // would blackhole traffic if the interface binding failed.
            for line in lineAccumulator.append(data) {
                guard let reply = try? IPCFrame.decode(TunSessionReply.self, from: line),
                      reply.ok else {
                    failStart("tun_session_rejected")
                    return
                }
                sessionAccepted = true
                lineAccumulator = LineAccumulator()
                configureTunnel()
                return
            }
            return
        }
        let bodies = frameAccumulator.append(data)
        guard !bodies.isEmpty else { return }
        var packets: [Data] = []
        var protocols: [NSNumber] = []
        for body in bodies {
            guard body.count > 0, body.count <= maxPacketSize else { continue }
            let version = body[body.startIndex] >> 4
            let protocolNumber: Int32
            if version == 4 {
                protocolNumber = AF_INET
            } else if version == 6 {
                protocolNumber = AF_INET6
            } else {
                continue
            }
            packets.append(body)
            protocols.append(NSNumber(value: protocolNumber))
        }
        if !packets.isEmpty {
            packetFlow.writePackets(packets, withProtocols: protocols)
        }
    }

    private func configureTunnel() {
        guard let settings = tunnelSettings else {
            failStart("missing_tunnel_settings")
            return
        }
        setTunnelNetworkSettings(settings) { [weak self] error in
            guard let self else { return }
            self.ioQueue.async {
                guard !self.isStopping() else { return }
                if error != nil {
                    self.failStart("tunnel_settings_failed")
                    return
                }
                let completion = self.pendingStart
                self.pendingStart = nil
                self.logger.info("TUN bridge authenticated and settings applied")
                completion?(nil)
                self.pumpPackets()
            }
        }
    }

    private func pumpPacketsIfNeeded() {
        guard authenticated, pendingStart == nil, !isStopping() else { return }
        pumpPackets()
    }

    private func pumpPackets() {
        guard authenticated, !readInFlight, !isStopping(), let socket else { return }
        if socket.queuedBytes() >= highWaterBytes {
            return // onDrain resumes the pump
        }
        readInFlight = true
        packetFlow.readPackets { [weak self] packets, _ in
            guard let self else { return }
            self.ioQueue.async {
                self.readInFlight = false
                guard !self.isStopping(), let socket = self.socket else { return }
                for packet in packets {
                    guard packet.count > 0, packet.count <= self.maxPacketSize else { continue }
                    let length = UInt32(packet.count)
                    var frame = Data(capacity: 4 + packet.count)
                    frame.append(UInt8((length >> 24) & 0xff))
                    frame.append(UInt8((length >> 16) & 0xff))
                    frame.append(UInt8((length >> 8) & 0xff))
                    frame.append(UInt8(length & 0xff))
                    frame.append(packet)
                    socket.write(frame)
                }
                self.pumpPackets()
            }
        }
    }

    private func failStart(_ reason: String) {
        let completion = pendingStart
        pendingStart = nil
        stateQueue.sync {
            running = false
            stopping = true
        }
        socket?.close()
        socket = nil
        tunnelSettings = nil
        authenticated = false
        sessionAccepted = false
        logger.error("TUN start failed: \(reason, privacy: .public)")
        completion?(Self.tunnelError(code: 4, reason))
    }

    private func handleClosed(_ reason: String) {
        if pendingStart != nil {
            failStart("bridge_closed_\(reason)")
            return
        }
        guard !isStopping() else { return }
        stateQueue.sync { running = false }
        socket?.close()
        socket = nil
        authenticated = false
        sessionAccepted = false
        logger.error("TUN bridge closed: \(reason, privacy: .public)")
        cancelTunnelWithError(Self.tunnelError(code: 5, "bridge_connection_closed"))
    }

    private func isStopping() -> Bool {
        stateQueue.sync { stopping }
    }

    private static func tunnelError(code: Int, _ reason: String) -> NSError {
        NSError(
            domain: "com.mengmian.agentgate.tun",
            code: code,
            userInfo: [NSLocalizedDescriptionKey: reason]
        )
    }

    // MARK: - Settings from host-provided options

    private static func buildSettings(
        _ options: [String: NSObject]?
    ) -> NEPacketTunnelNetworkSettings? {
        guard let options else { return nil }
        let remote = (options["tunnelRemoteAddress"] as? String) ?? "192.0.2.1"
        let settings = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: remote)
        let mtu = (options["mtu"] as? NSNumber)?.intValue ?? 1500
        guard mtu >= 1280, mtu <= 65_535 else { return nil }
        settings.mtu = NSNumber(value: mtu)

        let v4Address = (options["tunAddress"] as? String) ?? "192.0.2.1"
        let v4Mask = (options["tunSubnetMask"] as? String) ?? "255.255.255.255"
        guard IPv4Address(v4Address) != nil, IPv4Address(v4Mask) != nil else { return nil }
        let ipv4 = NEIPv4Settings(addresses: [v4Address], subnetMasks: [v4Mask])
        ipv4.includedRoutes = [NEIPv4Route.default()]
        guard let excludedV4 = excludedIPv4Routes(options["excludedRoutes"] as? [String] ?? []) else {
            return nil
        }
        ipv4.excludedRoutes = excludedV4
        settings.ipv4Settings = ipv4

        let includeIPv6 = (options["includeIPv6"] as? Bool) ?? true
        if includeIPv6 {
            let v6Address = (options["tunIPv6Address"] as? String) ?? "2001:db8::1"
            let v6Prefix = (options["tunIPv6PrefixLength"] as? NSNumber)?.intValue ?? 128
            guard IPv6Address(v6Address) != nil, v6Prefix >= 1, v6Prefix <= 128 else {
                return nil
            }
            let ipv6 = NEIPv6Settings(
                addresses: [v6Address],
                networkPrefixLengths: [NSNumber(value: v6Prefix)]
            )
            ipv6.includedRoutes = [NEIPv6Route.default()]
            guard let excludedV6 = excludedIPv6Routes(options["excludedRoutes"] as? [String] ?? []) else {
                return nil
            }
            ipv6.excludedRoutes = excludedV6
            settings.ipv6Settings = ipv6
        }

        if let servers = options["dnsServers"] as? [String], !servers.isEmpty {
            for server in servers {
                guard IPv4Address(server) != nil || IPv6Address(server) != nil else {
                    return nil
                }
            }
            settings.dnsSettings = NEDNSSettings(servers: servers)
        }
        return settings
    }

    private static func splitCIDR(_ text: String) -> (String, Int)? {
        let parts = text.split(separator: "/", maxSplits: 1).map(String.init)
        guard parts.count == 2, let prefix = Int(parts[1]) else { return nil }
        return (parts[0], prefix)
    }

    private static func ipv4Mask(_ prefix: Int) -> String {
        let value: UInt32 = prefix == 0 ? 0 : (~UInt32(0) << UInt32(32 - prefix))
        return "\((value >> 24) & 0xff).\((value >> 16) & 0xff).\((value >> 8) & 0xff).\(value & 0xff)"
    }

    private static func excludedIPv4Routes(_ entries: [String]) -> [NEIPv4Route]? {
        var routes: [NEIPv4Route] = []
        for entry in entries {
            guard let (host, prefix) = splitCIDR(entry),
                  IPv4Address(host) != nil,
                  prefix >= 1, prefix <= 32 else {
                return nil
            }
            routes.append(
                NEIPv4Route(destinationAddress: host, subnetMask: ipv4Mask(prefix))
            )
        }
        return routes
    }

    private static func excludedIPv6Routes(_ entries: [String]) -> [NEIPv6Route]? {
        var routes: [NEIPv6Route] = []
        for entry in entries {
            guard let (host, prefix) = splitCIDR(entry),
                  IPv6Address(host) != nil,
                  prefix >= 1, prefix <= 128 else {
                return nil
            }
            routes.append(
                NEIPv6Route(destinationAddress: host, networkPrefixLength: NSNumber(value: prefix))
            )
        }
        return routes
    }
}
