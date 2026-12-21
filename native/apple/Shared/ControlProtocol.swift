import Foundation

// Wire types shared by the macOS control server, iOS app and packet tunnel
// extension. These mirror the Rust types exactly; JSON is only a transport, and
// all dispatch uses typed enums/numbers.

enum WireJSON {
    static func encode<T: Encodable>(_ value: T) throws -> Data {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        return try encoder.encode(value)
    }

    static func decode<T: Decodable>(_ type: T.Type, from data: Data) throws -> T {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(type, from: data)
    }
}

enum ControlProtocol {
    static let version = 1
    static let maxFrameBytes = 64 * 1024
    static let socketRelativePath = "Library/Application Support/MeshVia/control.sock"
    static let tunnelBundleIdentifier: String = {
        #if os(macOS)
        return "com.meshvia.app.host.tunnel"
        #else
        return "com.meshvia.app.ios.tunnel"
        #endif
    }()
    static let engineConfigKey = "engine_config"
}

enum PlatformKind: String, Codable {
    case macOs = "mac_os"
    case windows
    case ios
    case android
    case test
    case unknown
}

enum VpnStatus: String, Codable {
    case unavailable
    case disconnected
    case connecting
    case connected
    case disconnecting
    case reasserting
    case invalid
}

enum RuntimeState: String, Codable {
    case created
    case starting
    case running
    case stopping
    case stopped
    case failed
}

enum IpFamily: String, Codable {
    case v4
    case v6

    var numeric: UInt32 {
        switch self {
        case .v4: return 4
        case .v6: return 6
        }
    }
}

struct WireError: Codable, Error {
    let code: Int
    let context: String?

    var localizedDescription: String {
        if let context, !context.isEmpty {
            return "MeshVia error \(code): \(context)"
        }
        return "MeshVia error \(code)"
    }
}

struct HostError: Error {
    let code: Int
    let context: String?
}

struct TunAddress: Codable {
    let address: String
    let prefixLen: UInt8
}

struct Route: Codable {
    let destination: String
    let prefixLen: UInt8
}

struct TunConfig: Codable {
    let instanceId: String
    let networkId: String
    let displayName: String
    let addresses: [TunAddress]
    let mtu: UInt16
    let routes: [Route]
    let dnsServers: [String]
    let splitTunnel: Bool
}

struct EngineConfig: Codable {
    let instanceId: String
    let networkId: String
    let deviceId: String?
    let displayName: String
    let addresses: [TunAddress]
    let mtu: UInt16
    let routes: [Route]
    let dnsServers: [String]
    let splitTunnel: Bool
    let packetQueueCapacity: Int?
    let startTimeoutMs: UInt64?
    let stopTimeoutMs: UInt64?
    let selftestTimeoutMs: UInt64?

    init(tunnel: TunConfig) {
        instanceId = tunnel.instanceId
        networkId = tunnel.networkId
        deviceId = nil
        displayName = tunnel.displayName
        addresses = tunnel.addresses
        mtu = tunnel.mtu
        routes = tunnel.routes
        dnsServers = tunnel.dnsServers
        splitTunnel = tunnel.splitTunnel
        packetQueueCapacity = 256
        startTimeoutMs = 10_000
        stopTimeoutMs = 5_000
        selftestTimeoutMs = 4_000
    }
}

struct MetricsSnapshot: Codable {
    let packetsIn: UInt64
    let packetsOut: UInt64
    let bytesIn: UInt64
    let bytesOut: UInt64
    let packetDrops: UInt64
    let readErrors: UInt64
    let writeErrors: UInt64
    let networkChanges: UInt64
    let selftestsPassed: UInt64
    let selftestsFailed: UInt64
    let outboundBackpressure: UInt64
}

struct RuntimeSnapshot: Codable {
    let instanceId: String
    let state: RuntimeState
    let generation: UInt64
    let eventSequence: UInt64
    let metrics: MetricsSnapshot
    let lastError: WireError?
}

struct SelfTestReport: Codable {
    let family: IpFamily
    let passed: Bool
    let requestLen: Int
    let replyLen: Int?
    let rttMicros: UInt64?
    let requestChecksumValid: Bool
    let replyChecksumValid: Bool?
    let error: WireError?
}

struct NativeStatus: Codable {
    let platform: PlatformKind
    let vpnManagementAvailable: Bool
    let vpnConfigured: Bool
    let vpnStatus: VpnStatus
    let signedBuild: Bool
    let detail: String?
}

struct NativeCapabilities: Codable {
    let platform: PlatformKind
    let vpnManagement: Bool
    let packetTunnel: Bool
    let signedBuild: Bool
    let hostVersion: String
}

struct HostProbe: Codable {
    let status: NativeStatus
    let capabilities: NativeCapabilities
    let runtime: RuntimeSnapshot?
}

enum CommandKind: String, Codable {
    case probe
    case status
    case capabilities
    case snapshot
    case start
    case stop
    case selfTest = "self_test"
}

struct WireCommand: Codable {
    let kind: CommandKind
    let tunnel: TunConfig?
    let family: IpFamily?
    let timeoutMs: UInt32?
}

struct WireRequest: Codable {
    let protocolVersion: Int
    let id: String
    let command: WireCommand

    enum CodingKeys: String, CodingKey {
        case protocolVersion = "protocol"
        case id
        case command
    }
}

enum ResponseKind: String, Codable {
    case probe
    case status
    case capabilities
    case snapshot
    case accepted
    case selfTest = "self_test"
    case error
}

struct WireResponseBody: Codable {
    let kind: ResponseKind
    let probe: HostProbe?
    let status: NativeStatus?
    let capabilities: NativeCapabilities?
    let snapshot: RuntimeSnapshot?
    let report: SelfTestReport?
    let error: WireError?

    static func probe(_ probe: HostProbe) -> WireResponseBody {
        WireResponseBody(kind: .probe, probe: probe, status: nil, capabilities: nil, snapshot: nil, report: nil, error: nil)
    }

    static func status(_ status: NativeStatus) -> WireResponseBody {
        WireResponseBody(kind: .status, probe: nil, status: status, capabilities: nil, snapshot: nil, report: nil, error: nil)
    }

    static func capabilities(_ capabilities: NativeCapabilities) -> WireResponseBody {
        WireResponseBody(kind: .capabilities, probe: nil, status: nil, capabilities: capabilities, snapshot: nil, report: nil, error: nil)
    }

    static func snapshot(_ snapshot: RuntimeSnapshot?) -> WireResponseBody {
        WireResponseBody(kind: .snapshot, probe: nil, status: nil, capabilities: nil, snapshot: snapshot, report: nil, error: nil)
    }

    static var accepted: WireResponseBody {
        WireResponseBody(kind: .accepted, probe: nil, status: nil, capabilities: nil, snapshot: nil, report: nil, error: nil)
    }

    static func selfTest(_ report: SelfTestReport) -> WireResponseBody {
        WireResponseBody(kind: .selfTest, probe: nil, status: nil, capabilities: nil, snapshot: nil, report: report, error: nil)
    }

    static func failure(_ error: WireError) -> WireResponseBody {
        WireResponseBody(kind: .error, probe: nil, status: nil, capabilities: nil, snapshot: nil, report: nil, error: error)
    }
}

struct WireResponse: Codable {
    let protocolVersion: Int
    let id: String
    let body: WireResponseBody

    enum CodingKeys: String, CodingKey {
        case protocolVersion = "protocol"
        case id
        case body
    }

    init(id: String, body: WireResponseBody) {
        protocolVersion = ControlProtocol.version
        self.id = id
        self.body = body
    }
}

enum ProviderCommand: String, Codable {
    case snapshot
    case selftest
}

struct ProviderMessage: Codable {
    let command: ProviderCommand
    let family: IpFamily?
    let timeoutMs: UInt32?
}

enum NetworkChangeCode {
    static let interfaceAdded: UInt32 = 0
    static let interfaceRemoved: UInt32 = 1
    static let interfaceChanged: UInt32 = 2
    static let pathSatisfied: UInt32 = 3
    static let pathUnsatisfied: UInt32 = 4
    static let wake: UInt32 = 5
    static let sleep: UInt32 = 6
    static let unknown: UInt32 = 7
}
