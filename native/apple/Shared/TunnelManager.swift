import Foundation
import NetworkExtension
import Security

/// Shared Network Extension management. Used by the macOS control host and the
/// iOS proof app. It never reports a tunnel as connected without asking the OS.
final class TunnelManager: @unchecked Sendable {
    private let bundleIdentifier: String

    init(bundleIdentifier: String = ControlProtocol.tunnelBundleIdentifier) {
        self.bundleIdentifier = bundleIdentifier
    }

    /// Only a manager that belongs to MeshVia is ever returned. Never fall back
    /// to another vendor's VPN configuration: modifying it would be destructive.
    func loadManager() async throws -> NETunnelProviderManager? {
        let managers = try await loadAll()
        return managers.first {
            ($0.protocolConfiguration as? NETunnelProviderProtocol)?.providerBundleIdentifier == bundleIdentifier
        }
    }

    func start(tunnel: TunConfig) async throws {
        let (manager, created) = try await ensureManager(tunnel: tunnel)
        guard let session = manager.connection as? NETunnelProviderSession else {
            if created { try? await remove(manager) }
            throw HostError(code: 8005, context: "VPN connection is not a packet tunnel session")
        }
        do {
            try session.startVPNTunnel()
        } catch {
            // Do not leave a configuration that was created by this failed start.
            // A pre-existing MeshVia configuration is preserved for diagnosis.
            if created { try? await remove(manager) }
            throw mapError(error)
        }
    }

    func stop() async throws {
        let manager = try await loadManager()
        manager?.connection.stopVPNTunnel()
    }

    func status() async -> NativeStatus {
        let signed = SigningStatus.signedBuild()
        do {
            let manager = try await loadManager()
            return NativeStatus(
                platform: currentPlatform(),
                vpnManagementAvailable: true,
                vpnConfigured: manager != nil,
                vpnStatus: mapStatus(manager?.connection.status),
                signedBuild: signed,
                detail: manager == nil ? "尚未安装 MeshVia VPN 配置" : nil
            )
        } catch {
            return NativeStatus(
                platform: currentPlatform(),
                vpnManagementAvailable: false,
                vpnConfigured: false,
                vpnStatus: .unavailable,
                signedBuild: signed,
                detail: error.localizedDescription
            )
        }
    }

    func capabilities() -> NativeCapabilities {
        NativeCapabilities(
            platform: currentPlatform(),
            vpnManagement: true,
            packetTunnel: Self.hasPacketTunnelExtension(),
            signedBuild: SigningStatus.signedBuild(),
            hostVersion: Self.hostVersion()
        )
    }

    func snapshot() async -> RuntimeSnapshot? {
        do {
            let manager = try await loadManager()
            guard manager?.connection.status == .connected else { return nil }
            let message = try WireJSON.encode(
                ProviderMessage(command: .snapshot, family: nil, timeoutMs: nil)
            )
            guard let data = try await sendProviderMessage(message, timeout: 3) else {
                return nil
            }
            return try? WireJSON.decode(RuntimeSnapshot.self, from: data)
        } catch {
            return nil
        }
    }

    func selfTest(family: IpFamily, timeoutMs: UInt32) async throws -> SelfTestReport {
        let manager = try await loadManager()
        guard manager?.connection.status == .connected else {
            throw HostError(code: 1003, context: "VPN tunnel is not connected")
        }
        let message = try WireJSON.encode(
            ProviderMessage(command: .selftest, family: family, timeoutMs: timeoutMs)
        )
        let timeout = Double(timeoutMs) / 1000.0 + 3.0
        guard let data = try await sendProviderMessage(message, timeout: timeout) else {
            throw HostError(code: 8007, context: "packet tunnel returned no selftest result")
        }
        return try WireJSON.decode(SelfTestReport.self, from: data)
    }

    private func ensureManager(tunnel: TunConfig) async throws -> (NETunnelProviderManager, Bool) {
        let existing = try await loadManager()
        let created = existing == nil
        let manager = existing ?? NETunnelProviderManager()
        let proto = (manager.protocolConfiguration as? NETunnelProviderProtocol)
            ?? NETunnelProviderProtocol()
        proto.providerBundleIdentifier = bundleIdentifier
        proto.serverAddress = "127.0.0.1"
        let engineConfig = EngineConfig(tunnel: tunnel)
        let json = try WireJSON.encode(engineConfig)
        guard let jsonString = String(data: json, encoding: .utf8) else {
            throw HostError(code: 2001, context: "engine configuration is not UTF-8")
        }
        proto.providerConfiguration = [ControlProtocol.engineConfigKey: jsonString]
        manager.protocolConfiguration = proto
        manager.localizedDescription = "MeshVia P0"
        manager.isEnabled = true
        try await save(manager)
        try await reload(manager)
        return (manager, created)
    }

    private func remove(_ manager: NETunnelProviderManager) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            manager.removeFromPreferences { error in
                if let error {
                    continuation.resume(throwing: self.mapError(error))
                } else {
                    continuation.resume(returning: ())
                }
            }
        }
    }

    private func loadAll() async throws -> [NETunnelProviderManager] {
        try await withCheckedThrowingContinuation { continuation in
            NETunnelProviderManager.loadAllFromPreferences { managers, error in
                if let error {
                    continuation.resume(throwing: self.mapError(error))
                } else {
                    continuation.resume(returning: managers ?? [])
                }
            }
        }
    }

    private func save(_ manager: NETunnelProviderManager) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            manager.saveToPreferences { error in
                if let error {
                    continuation.resume(throwing: self.mapError(error))
                } else {
                    continuation.resume(returning: ())
                }
            }
        }
    }

    private func reload(_ manager: NETunnelProviderManager) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            manager.loadFromPreferences { error in
                if let error {
                    continuation.resume(throwing: self.mapError(error))
                } else {
                    continuation.resume(returning: ())
                }
            }
        }
    }

    private func sendProviderMessage(_ message: Data, timeout: TimeInterval) async throws -> Data? {
        let manager = try await loadManager()
        guard let session = manager?.connection as? NETunnelProviderSession else {
            throw HostError(code: 1003, context: "packet tunnel session is unavailable")
        }
        return try await withCheckedThrowingContinuation { continuation in
            let gate = ProviderGate(continuation)
            do {
                try session.sendProviderMessage(message) { response in
                    gate.success(response)
                }
            } catch {
                gate.failure(mapError(error))
                return
            }
            DispatchQueue.global().asyncAfter(deadline: .now() + timeout) {
                gate.failure(HostError(code: 8007, context: "provider message timed out"))
            }
        }
    }

    private func mapError(_ error: Error) -> HostError {
        let nsError = error as NSError
        return HostError(
            code: 8005,
            context: "\(nsError.domain) \(nsError.code): \(nsError.localizedDescription)"
        )
    }

    private func mapStatus(_ status: NEVPNStatus?) -> VpnStatus {
        guard let status else { return .disconnected }
        switch status {
        case .invalid: return .invalid
        case .disconnected: return .disconnected
        case .connecting: return .connecting
        case .connected: return .connected
        case .reasserting: return .reasserting
        case .disconnecting: return .disconnecting
        @unknown default: return .unavailable
        }
    }

    private static func hasPacketTunnelExtension() -> Bool {
        guard let plugins = Bundle.main.builtInPlugInsURL else { return false }
        let entries = (try? FileManager.default.contentsOfDirectory(atPath: plugins.path)) ?? []
        return entries.contains { $0.hasSuffix(".appex") }
    }

    private static func hostVersion() -> String {
        (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String)
            ?? "0.1.0-p0"
    }
}

private final class ProviderGate: @unchecked Sendable {
    private let lock = NSLock()
    private var finished = false
    private let continuation: CheckedContinuation<Data?, Error>

    init(_ continuation: CheckedContinuation<Data?, Error>) {
        self.continuation = continuation
    }

    func success(_ data: Data?) {
        finish { continuation.resume(returning: data) }
    }

    func failure(_ error: Error) {
        finish { continuation.resume(throwing: error) }
    }

    private func finish(_ action: () -> Void) {
        lock.lock()
        if finished {
            lock.unlock()
            return
        }
        finished = true
        lock.unlock()
        action()
    }
}

enum SigningStatus {
    static func signedBuild() -> Bool {
        #if os(macOS)
        var code: SecCode?
        guard SecCodeCopySelf(SecCSFlags(rawValue: 0), &code) == errSecSuccess, let code else {
            return false
        }
        var staticCode: SecStaticCode?
        guard SecCodeCopyStaticCode(code, SecCSFlags(rawValue: 0), &staticCode) == errSecSuccess,
              let staticCode else {
            return false
        }
        var information: CFDictionary?
        let flags = SecCSFlags(rawValue: kSecCSSigningInformation)
        guard SecCodeCopySigningInformation(staticCode, flags, &information) == errSecSuccess,
              let info = information as? [String: Any] else {
            return false
        }
        return info[kSecCodeInfoTeamIdentifier as String] != nil
        #else
        // iOS code-signing APIs are not public. A development build carries an
        // embedded provisioning profile; the simulator does not.
        return Bundle.main.path(forResource: "embedded", ofType: "mobileprovision") != nil
        #endif
    }
}

func currentPlatform() -> PlatformKind {
    #if os(macOS)
    return .macOs
    #else
    return .ios
    #endif
}
