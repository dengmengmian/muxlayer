// LOCAL IPC protocol and transport for the MuxLayer transparent proxy system
// extension. The extension never evaluates policy locally for the data plane:
// it authenticates to the bridge, forwards flow metadata, and relays the
// payloads the gateway decides to tunnel. The only local decisions are:
// - loopback traffic never reaches the provider (excluded by settings);
// - ordinary DNS (port 53) is claimed by the gateway DNS ingress when the
//   placement snapshot enables dns_intercept (and the gateway is healthy);
//   otherwise ordinary DNS stays on the system resolver;
// - when the gateway IPC is unavailable, flows from apps that the snapshot
//   marks as managed/blocked fail closed, while unlisted apps may fall back to
//   the system stack only when a snapshot is present.

import Darwin
import Foundation
import Network
import NetworkExtension
import Security

enum IPCError: Error, LocalizedError {
    case connectFailed(String)
    case ioFailed(String)
    case protocolViolation(String)

    var errorDescription: String? {
        switch self {
        case .connectFailed(let detail): return "IPC connect failed: \(detail)"
        case .ioFailed(let detail): return "IPC I/O failed: \(detail)"
        case .protocolViolation(let detail): return "IPC protocol error: \(detail)"
        }
    }
}

// MARK: - Wire types

struct SourceIdentityEvidence: Codable {
    var signingIdentifier: String?
    var bundleId: String?
    var teamId: String?
    var executablePath: String?
    var pid: UInt32?
    var pidStartTimeUs: UInt64?
    var processName: String?
    var parentPid: UInt32?
    var uniqueIdentifier: String?
    var auditToken: String?

    enum CodingKeys: String, CodingKey {
        case signingIdentifier = "signing_identifier"
        case bundleId = "bundle_id"
        case teamId = "team_id"
        case executablePath = "executable_path"
        case pid
        case pidStartTimeUs = "pid_start_time_us"
        case processName = "process_name"
        case parentPid = "parent_pid"
        case uniqueIdentifier = "unique_identifier"
        case auditToken = "audit_token"
    }
}

struct TransparentFlowMeta: Codable {
    var protocolVersion: UInt16
    var flowId: String
    var transport: String
    var remoteHost: String
    var remotePort: UInt16
    var remoteHostname: String?
    var localAddress: String?
    var localPort: UInt16?
    var identity: SourceIdentityEvidence

    enum CodingKeys: String, CodingKey {
        case protocolVersion = "protocol_version"
        case flowId = "flow_id"
        case transport
        case remoteHost = "remote_host"
        case remotePort = "remote_port"
        case remoteHostname = "remote_hostname"
        case localAddress = "local_address"
        case localPort = "local_port"
        case identity
    }
}

struct IPCRequest: Encodable {
    let op: String
    let meta: TransparentFlowMeta?

    enum CodingKeys: String, CodingKey {
        case op
        case meta
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(op, forKey: .op)
        try container.encodeIfPresent(meta, forKey: .meta)
    }
}

struct IPCHello: Codable {
    let version: UInt16
    let token: String
    let client: String
}

struct IPCAuthReply: Codable {
    let ok: Bool
    let protocolVersion: UInt16?
    let gatewayAvailable: Bool?
    let error: String?

    enum CodingKeys: String, CodingKey {
        case ok
        case protocolVersion = "protocol_version"
        case gatewayAvailable = "gateway_available"
        case error
    }
}

struct IPCFlowReply: Codable {
    let ok: Bool
    let decision: String
    let connectionId: UInt64?
    let managed: Bool?
    let appPolicyId: String?
    let appKey: String?
    let ruleId: String?
    let outboundLabel: String?
    let error: String?
    let detail: String?

    enum CodingKeys: String, CodingKey {
        case ok
        case decision
        case connectionId = "connection_id"
        case managed
        case appPolicyId = "app_policy_id"
        case appKey = "app_key"
        case ruleId = "rule_id"
        case outboundLabel = "outbound_label"
        case error
        case detail
    }
}

struct IPCStatusReply: Codable {
    let ok: Bool
    let protocolVersion: UInt16?
    let gatewayAvailable: Bool?

    enum CodingKeys: String, CodingKey {
        case ok
        case protocolVersion = "protocol_version"
        case gatewayAvailable = "gateway_available"
    }
}

enum IPCFrame {
    static func encodeJSONLine<T: Encodable>(_ value: T) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.withoutEscapingSlashes]
        var data = try encoder.encode(value)
        data.append(0x0A)
        return data
    }

    static func decode<T: Decodable>(_ type: T.Type, from line: Data) throws -> T {
        try JSONDecoder().decode(type, from: line)
    }

    /// Encodes one UDP datagram frame: u32 length | family | address | port | payload.
    static func encodeDatagram(host: String, port: UInt16, payload: Data) -> Data? {
        var body = Data()
        if let ipv4 = IPv4Address(host) {
            body.append(4)
            body.append(ipv4.rawValue)
        } else if let ipv6 = IPv6Address(host) {
            body.append(6)
            body.append(ipv6.rawValue)
        } else {
            return nil
        }
        body.append(UInt8(port >> 8))
        body.append(UInt8(port & 0xFF))
        body.append(payload)
        var frame = Data()
        let length = UInt32(body.count)
        frame.append(UInt8((length >> 24) & 0xFF))
        frame.append(UInt8((length >> 16) & 0xFF))
        frame.append(UInt8((length >> 8) & 0xFF))
        frame.append(UInt8(length & 0xFF))
        frame.append(body)
        return frame
    }

    enum DatagramBody {
        case datagram(host: String, port: UInt16, payload: Data)
        case error(String)
    }

    static func decodeDatagramBody(_ body: Data) -> DatagramBody? {
        guard let family = body.first else { return nil }
        if family == 0 {
            guard body.count >= 2 else { return nil }
            let message = String(data: body.dropFirst(2), encoding: .utf8) ?? "UDP session error"
            return .error(message)
        }
        switch family {
        case 4:
            guard body.count >= 1 + 4 + 2 else { return nil }
            let addressBytes = body.subdata(in: 1..<5)
            let port = (UInt16(body[5]) << 8) | UInt16(body[6])
            let payload = body.subdata(in: 7..<body.count)
            let octets = [UInt8](addressBytes)
            let address = IPv4Address("\(octets[0]).\(octets[1]).\(octets[2]).\(octets[3])")
            guard let address, port != 0 else { return nil }
            return .datagram(host: "\(address)", port: port, payload: payload)
        case 6:
            guard body.count >= 1 + 16 + 2 else { return nil }
            let addressBytes = body.subdata(in: 1..<17)
            let port = (UInt16(body[17]) << 8) | UInt16(body[18])
            let payload = body.subdata(in: 19..<body.count)
            let octets = [UInt8](addressBytes)
            var groups: [String] = []
            for index in stride(from: 0, to: 16, by: 2) {
                groups.append(String(format: "%02x%02x", octets[index], octets[index + 1]))
            }
            let address = IPv6Address(groups.joined(separator: ":"))
            guard let address, port != 0 else { return nil }
            return .datagram(host: "\(address)", port: port, payload: payload)
        default:
            return nil
        }
    }
}

// MARK: - Non-blocking Unix domain socket with backpressure

final class UnixSocket {
    private let fd: Int32
    let queue: DispatchQueue
    private let queueKey = DispatchSpecificKey<UInt8>()
    private var readSource: DispatchSourceRead?
    private var writeSource: DispatchSourceWrite?
    private var pendingChunks: [Data] = []
    private var pendingOffset = 0
    private(set) var pendingBytes = 0
    private let pauseLock = NSLock()
    private let handlerLock = NSLock()
    private var dataHandler: ((Data) -> Void)?
    private var closedHandler: ((String) -> Void)?
    private var readEOFHandler: (() -> Void)?
    private var drainHandler: (() -> Void)?
    private var reading = false
    private var readPaused = false
    private var readHalfClosed = false
    private var writeResumed = false
    private var closed = false

    var onData: ((Data) -> Void)? {
        get {
            handlerLock.lock()
            defer { handlerLock.unlock() }
            return dataHandler
        }
        set {
            handlerLock.lock()
            dataHandler = newValue
            handlerLock.unlock()
        }
    }

    var onClosed: ((String) -> Void)? {
        get {
            handlerLock.lock()
            defer { handlerLock.unlock() }
            return closedHandler
        }
        set {
            handlerLock.lock()
            closedHandler = newValue
            handlerLock.unlock()
        }
    }

    var onReadEOF: (() -> Void)? {
        get {
            handlerLock.lock()
            defer { handlerLock.unlock() }
            return readEOFHandler
        }
        set {
            handlerLock.lock()
            readEOFHandler = newValue
            handlerLock.unlock()
        }
    }

    var onDrain: (() -> Void)? {
        get {
            handlerLock.lock()
            defer { handlerLock.unlock() }
            return drainHandler
        }
        set {
            handlerLock.lock()
            drainHandler = newValue
            handlerLock.unlock()
        }
    }

    init?(path: String) {
        let descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
        guard descriptor >= 0 else { return nil }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8CString)
        let capacity = MemoryLayout.size(ofValue: address.sun_path)
        guard bytes.count <= capacity else {
            Darwin.close(descriptor)
            return nil
        }
        withUnsafeMutablePointer(to: &address.sun_path) { pointer in
            pointer.withMemoryRebound(to: CChar.self, capacity: capacity) { destination in
                for (index, byte) in bytes.enumerated() {
                    destination[index] = byte
                }
            }
        }
        let length = socklen_t(MemoryLayout<sockaddr_un>.size)
        let result = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockaddrPointer in
                connect(descriptor, sockaddrPointer, length)
            }
        }
        guard result == 0 else {
            Darwin.close(descriptor)
            return nil
        }
        var noSignal: Int32 = 1
        setsockopt(descriptor, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size))
        let flags = fcntl(descriptor, F_GETFL, 0)
        _ = fcntl(descriptor, F_SETFL, flags | O_NONBLOCK)
        self.fd = descriptor
        let queue = DispatchQueue(label: "com.muxlayer.transparent.ipc.\(descriptor)")
        self.queue = queue
        queue.setSpecific(key: self.queueKey, value: 1)
    }

    private var onOwnQueue: Bool {
        DispatchQueue.getSpecific(key: queueKey) != nil
    }

    deinit {
        closeSocket()
    }

    func startReading() {
        queue.async { [weak self] in
            self?.armReadSource()
        }
    }

    private func isReadPaused() -> Bool {
        pauseLock.lock()
        defer { pauseLock.unlock() }
        return readPaused
    }

    private func armReadSource() {
        guard !closed, !reading, !isReadPaused(), !readHalfClosed else { return }
        reading = true
        let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
        source.setEventHandler { [weak self] in self?.readAvailable() }
        source.setCancelHandler {}
        readSource = source
        source.resume()
    }

    func pauseReading() {
        pauseLock.lock()
        readPaused = true
        pauseLock.unlock()
        queue.async { [weak self] in
            guard let self, !self.closed else { return }
            self.reading = false
            self.readSource?.cancel()
            self.readSource = nil
        }
    }

    func resumeReading() {
        pauseLock.lock()
        readPaused = false
        pauseLock.unlock()
        queue.async { [weak self] in
            guard let self, !self.closed else { return }
            self.armReadSource()
        }
    }

    func queuedBytes() -> Int {
        if onOwnQueue { return pendingBytes }
        return queue.sync { pendingBytes }
    }

    private func readAvailable() {
        guard !closed, !isReadPaused() else { return }
        var buffer = [UInt8](repeating: 0, count: 65_536)
        while !closed && !isReadPaused() {
            let count = read(fd, &buffer, buffer.count)
            if count > 0 {
                let data = Data(buffer[0..<count])
                onData?(data)
            } else if count == 0 {
                // Peer finished sending. Keep the socket open for the
                // opposite direction and notify the owner for half-close.
                readHalfClosed = true
                reading = false
                readSource?.cancel()
                readSource = nil
                let handler = onReadEOF
                if let handler {
                    queue.async { handler() }
                }
                return
            } else {
                if errno == EAGAIN || errno == EWOULDBLOCK { return }
                if errno == EINTR { continue }
                finishClosed("read_errno_\(errno)")
                return
            }
        }
    }

    func write(_ data: Data) {
        guard !data.isEmpty else { return }
        queue.async { [weak self] in
            guard let self, !self.closed else { return }
            self.pendingChunks.append(data)
            self.pendingBytes += data.count
            self.flushWrites()
        }
    }

    private func flushWrites() {
        guard !closed else { return }
        while !pendingChunks.isEmpty {
            let chunk = pendingChunks[0]
            let remaining = chunk.count - pendingOffset
            guard remaining > 0 else {
                pendingChunks.removeFirst()
                pendingOffset = 0
                continue
            }
            let written = chunk.withUnsafeBytes { raw -> Int in
                guard let base = raw.baseAddress else { return 0 }
                return send(fd, base.advanced(by: pendingOffset), remaining, 0)
            }
            if written > 0 {
                pendingOffset += written
                pendingBytes -= written
                if pendingOffset >= chunk.count {
                    pendingChunks.removeFirst()
                    pendingOffset = 0
                }
            } else if written < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) {
                ensureWriteSource()
                return
            } else if written < 0 && errno == EINTR {
                continue
            } else {
                finishClosed("write_errno_\(errno)")
                return
            }
        }
        suspendWriteSource()
        onDrain?()
    }

    private func ensureWriteSource() {
        guard !writeResumed else { return }
        writeResumed = true
        let source = DispatchSource.makeWriteSource(fileDescriptor: fd, queue: queue)
        source.setEventHandler { [weak self] in self?.flushWrites() }
        source.setCancelHandler {}
        writeSource = source
        source.resume()
    }

    private func suspendWriteSource() {
        guard writeResumed else { return }
        writeResumed = false
        writeSource?.cancel()
        writeSource = nil
    }

    func shutdownWrite() {
        queue.async { [weak self] in
            guard let self, !self.closed else { return }
            _ = Darwin.shutdown(self.fd, SHUT_WR)
        }
    }

    func close() {
        if onOwnQueue {
            closeSocket()
        } else {
            queue.sync {
                closeSocket()
            }
        }
    }

    private func closeSocket() {
        guard !closed else { return }
        closed = true
        suspendWriteSource()
        readSource?.cancel()
        readSource = nil
        Darwin.close(fd)
        let handler = onClosed
        onClosed = nil
        handler?("closed")
    }

    private func finishClosed(_ reason: String) {
        guard !closed else { return }
        closed = true
        suspendWriteSource()
        readSource?.cancel()
        readSource = nil
        Darwin.close(fd)
        let handler = onClosed
        onClosed = nil
        onReadEOF = nil
        onData = nil
        queue.async { handler?(reason) }
    }
}

// MARK: - Line / frame parsing helpers

final class LineAccumulator {
    private var buffer = Data()

    func append(_ data: Data) -> [Data] {
        buffer.append(data)
        var lines: [Data] = []
        while let index = buffer.firstIndex(of: 0x0A) {
            let line = buffer.subdata(in: buffer.startIndex..<index)
            buffer.removeSubrange(buffer.startIndex...index)
            lines.append(line)
        }
        return lines
    }

    func takeRemainder() -> Data {
        let remainder = buffer
        buffer = Data()
        return remainder
    }
}

final class FrameAccumulator {
    private var buffer = Data()

    func append(_ data: Data) -> [Data] {
        buffer.append(data)
        var bodies: [Data] = []
        while buffer.count >= 4 {
            let header = buffer.prefix(4)
            let length = header.withUnsafeBytes { raw -> UInt32 in
                let bytes = raw.bindMemory(to: UInt8.self)
                return (UInt32(bytes[0]) << 24) | (UInt32(bytes[1]) << 16) | (UInt32(bytes[2]) << 8) | UInt32(bytes[3])
            }
            if length == 0 || length > 70_000 {
                buffer.removeAll()
                return bodies
            }
            if buffer.count < 4 + Int(length) { break }
            let body = buffer.subdata(in: 4..<(4 + Int(length)))
            buffer.removeSubrange(0..<(4 + Int(length)))
            bodies.append(body)
        }
        return bodies
    }
}

// MARK: - Authenticated flow connection

final class GatewayFlowConnection {
    let socket: UnixSocket
    private let lineAccumulator = LineAccumulator()
    private var rawMode = false
    private var closed = false
    private var pendingRaw = Data()
    private let maxPendingRaw = 1024 * 1024

    var onRawData: ((Data) -> Void)? {
        didSet {
            // Handlers are installed and raw bytes delivered on the socket
            // queue inside the `then` completion; flush anything buffered
            // from the same read that carried the flow reply.
            guard let handler = onRawData, !pendingRaw.isEmpty else { return }
            let data = pendingRaw
            pendingRaw = Data()
            handler(data)
        }
    }
    var onHalfClose: (() -> Void)?
    var onClosed: ((String) -> Void)?

    init(socket: UnixSocket) {
        self.socket = socket
    }

    /// Performs the hello + flow request handshake and returns the bridge's
    /// flow decision. `then` runs on the socket queue after the reply line is
    /// consumed; any bytes that arrived after the reply are delivered first.
    static func open(
        path: String,
        token: String,
        op: String,
        meta: TransparentFlowMeta,
        then: @escaping (Result<(GatewayFlowConnection, IPCFlowReply), Error>) -> Void
    ) {
        guard let socket = UnixSocket(path: path) else {
            then(.failure(IPCError.connectFailed("unable to connect to bridge")))
            return
        }
        let connection = GatewayFlowConnection(socket: socket)
        let accumulator = connection.lineAccumulator
        var stage = 0
        var finished = false
        connection.socket.onData = { data in
            if connection.rawMode {
                if let handler = connection.onRawData {
                    handler(data)
                } else if connection.pendingRaw.count + data.count <= connection.maxPendingRaw {
                    connection.pendingRaw.append(data)
                } else {
                    connection.close()
                }
                return
            }
            let lines = accumulator.append(data)
            for line in lines {
                if stage == 0 {
                    stage = 1
                    do {
                        let auth = try IPCFrame.decode(IPCAuthReply.self, from: line)
                        guard auth.ok else {
                            finished = true
                            connection.close()
                            then(.failure(IPCError.protocolViolation(auth.error ?? "auth_failed")))
                            return
                        }
                    } catch {
                        finished = true
                        connection.close()
                        then(.failure(error))
                        return
                    }
                } else if stage == 1 {
                    stage = 2
                    do {
                        let reply = try IPCFrame.decode(IPCFlowReply.self, from: line)
                        finished = true
                        connection.rawMode = true
                        let remainder = accumulator.takeRemainder()
                        if !remainder.isEmpty {
                            connection.pendingRaw = remainder
                        }
                        then(.success((connection, reply)))
                        // `then` installs onRawData synchronously on this
                        // queue; flush bytes that arrived with the reply.
                        if let handler = connection.onRawData, !connection.pendingRaw.isEmpty {
                            let buffered = connection.pendingRaw
                            connection.pendingRaw = Data()
                            handler(buffered)
                        }
                    } catch {
                        finished = true
                        connection.close()
                        then(.failure(error))
                    }
                    return
                }
            }
        }
        connection.socket.onClosed = { reason in
            connection.closed = true
            if !finished {
                finished = true
                then(.failure(IPCError.ioFailed(reason)))
            }
            connection.onClosed?(reason)
        }
        connection.socket.onReadEOF = { [weak connection] in
            guard let connection else { return }
            if !connection.rawMode {
                if !finished {
                    finished = true
                    connection.close()
                    then(.failure(IPCError.ioFailed("bridge closed before flow reply")))
                }
            } else {
                connection.onHalfClose?()
            }
        }
        connection.socket.startReading()
        do {
            let hello = IPCHello(version: 1, token: token, client: "muxlayer-transparent-extension")
            connection.socket.write(try IPCFrame.encodeJSONLine(hello))
            connection.socket.write(try IPCFrame.encodeJSONLine(IPCRequest(op: op, meta: meta)))
        } catch {
            finished = true
            connection.close()
            then(.failure(error))
        }
    }

    func close() {
        closed = true
        socket.close()
    }
}

// MARK: - Identity resolution

struct PlacementSnapshot: Codable {
    var revision: UInt64?
    var managed: [String]
    var blocked: [String]
    var dnsIntercept: Bool? = nil
    var strictProxy: Bool? = nil

    enum CodingKeys: String, CodingKey {
        case revision
        case managed
        case blocked
        case dnsIntercept = "dns_intercept"
        case strictProxy = "strict_proxy"
    }

    var interceptsDns: Bool { dnsIntercept ?? false }

    static func decode(from value: Any?) -> PlacementSnapshot? {
        guard let value,
              JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value) else {
            return nil
        }
        return try? JSONDecoder().decode(PlacementSnapshot.self, from: data)
    }

    func intersects(keys: [String], with list: [String]) -> Bool {
        guard !keys.isEmpty, !list.isEmpty else { return false }
        let set = Set(list)
        return keys.contains { set.contains($0) }
    }
}


/// Thread-safe admission budget for in-flight provider flows. Each active or
/// handshaking flow holds one slot; the slot is returned when the relay
/// finishes or the handshake fails, and new flows fail closed when the budget
/// is exhausted instead of growing descriptors without bound.
final class FlowBudget {
    private let lock = NSLock()
    private let limit: Int
    private var used = 0

    init(limit: Int) {
        self.limit = max(1, limit)
    }

    var capacity: Int { limit }

    var inUse: Int {
        lock.lock()
        defer { lock.unlock() }
        return used
    }

    func tryReserve() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard used < limit else { return false }
        used += 1
        return true
    }

    func release() {
        lock.lock()
        defer { lock.unlock() }
        if used > 0 { used -= 1 }
    }

    /// Derive the budget from the extension's descriptor soft limit, keeping
    /// headroom for the control socket, logs and NetworkExtension internals.
    static func defaultLimit() -> Int {
        var value = rlimit()
        if getrlimit(RLIMIT_NOFILE, &value) == 0 {
            return defaultLimit(softLimit: Int(value.rlim_cur))
        }
        return 64
    }

    static func defaultLimit(softLimit: Int) -> Int {
        max(32, min(512, softLimit - 64))
    }
}

enum FlowDisposition: Equatable {
    /// Let the system networking stack handle the flow directly.
    case passThrough
    /// Claim the flow and forward it to the gateway for policy evaluation.
    case claim
    /// Terminate the flow without sending any payload or DNS query onward.
    case reject
}

enum FlowAdmission {
    /// Decide whether the provider should claim a flow. Ordinary DNS stays on
    /// the system resolver while the gateway is healthy; blocked applications
    /// lose DNS, and when the gateway is unavailable every managed or blocked
    /// application (including its DNS) fails closed.
    static func decide(
        keys: [String],
        port: UInt16,
        snapshot: PlacementSnapshot?,
        healthy: Bool
    ) -> FlowDisposition {
        let blocked = snapshot?.intersects(keys: keys, with: snapshot?.blocked ?? []) ?? false
        guard let snapshot else {
            // No placement snapshot yet: fail closed for every flow so a
            // proxied application can never leak while the gateway is down.
            return .reject
        }
        // Without the gateway the extension cannot evaluate destination
        // rules. A strict default must never fall through to the system.
        if !healthy && snapshot.strictProxy == true { return .reject }
        let managed = snapshot.intersects(keys: keys, with: snapshot.managed)
        if port == 53 {
            // With DNS interception enabled the gateway answers every DNS
            // flow (blocked apps are rejected by the gateway policy); when the
            // gateway is unavailable managed/blocked DNS fails closed while
            // unmanaged flows stay on the system stack. Without interception
            // the legacy pass-through behaviour is preserved.
            if healthy {
                if snapshot.interceptsDns {
                    return .claim
                }
                return blocked ? .claim : .passThrough
            }
            return blocked || managed ? .reject : .passThrough
        }
        if healthy {
            return .claim
        }
        return blocked || managed ? .reject : .passThrough
    }
}

final class IdentityResolver {
    private var bundleCache: [String: String?] = [:]
    private let cacheLock = NSLock()

    struct Resolved {
        var keys: [String]
        var label: String?
        var path: String?
        var evidence: SourceIdentityEvidence
    }

    func resolve(meta: NEFlowMetaData) -> Resolved {
        var evidence = SourceIdentityEvidence()
        evidence.signingIdentifier = meta.sourceAppSigningIdentifier.isEmpty ? nil : meta.sourceAppSigningIdentifier
        if !meta.sourceAppUniqueIdentifier.isEmpty {
            evidence.uniqueIdentifier = meta.sourceAppUniqueIdentifier.base64EncodedString()
        }
        var path: String?
        if let auditToken = meta.sourceAppAuditToken, !auditToken.isEmpty {
            evidence.auditToken = auditToken.map { String(format: "%02x", $0) }.joined()
            path = executablePathFromAuditToken(auditToken)
        }
        let resolved = resolvePath(path: path, signingIdentifier: evidence.signingIdentifier)
        // Rust also needs the original SecCodeCopyPath location to preserve
        // existing policies when it cannot re-resolve the audit token.
        evidence.executablePath = path
        evidence.processName = resolved.label
        return Resolved(keys: resolved.keys, label: resolved.label, path: resolved.path, evidence: evidence)
    }

    private func executablePathFromAuditToken(_ auditToken: Data) -> String? {
        var attributes: [String: Any] = [:]
        attributes[kSecGuestAttributeAudit as String] = auditToken as CFData
        var code: SecCode?
        let copyStatus = SecCodeCopyGuestWithAttributes(
            nil,
            attributes as CFDictionary,
            SecCSFlags(rawValue: 0),
            &code
        )
        guard copyStatus == errSecSuccess, let code else { return nil }
        var staticCode: SecStaticCode?
        let staticStatus = SecCodeCopyStaticCode(code, SecCSFlags(rawValue: 0), &staticCode)
        guard staticStatus == errSecSuccess, let staticCode else { return nil }
        var url: CFURL?
        let pathStatus = SecCodeCopyPath(staticCode, SecCSFlags(rawValue: 0), &url)
        guard pathStatus == errSecSuccess, let url else { return nil }
        return (url as URL).path
    }

    // SecCodeCopyPath can return a nested .app directory. Match Rust's
    // process path while preserving the outermost bundle policy.
    private func executablePath(for location: String) -> String {
        guard location.hasSuffix(".app"),
              let path = Bundle(path: location)?.executableURL?.path,
              path.hasPrefix(location + "/"), !path.contains(".."),
              path.utf8.count <= 512, path.rangeOfCharacter(from: .controlCharacters) == nil
        else { return location }
        return path
    }

    func resolvePath(path: String?, signingIdentifier: String?) -> (keys: [String], label: String?, path: String?) {
        if let location = path, location.hasPrefix("/"), !location.contains("..") {
            let path = executablePath(for: location)
            let bundlePath = outermostBundle(in: path)
            let bundleId = bundlePath.flatMap { bundleIdentifier(forBundlePath: $0) }
            var keys: [String] = []
            var label: String?
            if let bundlePath {
                let name = URL(fileURLWithPath: bundlePath).deletingPathExtension().lastPathComponent
                if !name.isEmpty { label = name }
            }
            if let bundleId, !bundleId.isEmpty {
                keys.append("bundle:\(bundleId)")
            }
            keys.append("path:\(location)")
            if path != location { keys.append("path:\(path)") }
            if label == nil {
                let name = URL(fileURLWithPath: path).lastPathComponent
                if !name.isEmpty { label = name }
            }
            return (keys, label, path)
        }
        if let signingIdentifier, !signingIdentifier.isEmpty {
            return (["bundle:\(signingIdentifier)"], nil, nil)
        }
        return ([], nil, nil)
    }

    private func outermostBundle(in path: String) -> String? {
        let components = path.split(separator: "/").map(String.init)
        var accumulated = ""
        var outermost: String?
        for component in components {
            accumulated += "/" + component
            if component.hasSuffix(".app") {
                outermost = accumulated
                break
            }
        }
        return outermost
    }

    private func bundleIdentifier(forBundlePath bundlePath: String) -> String? {
        cacheLock.lock()
        if let cached = bundleCache[bundlePath] {
            cacheLock.unlock()
            return cached
        }
        cacheLock.unlock()
        let plistPath = bundlePath + "/Contents/Info.plist"
        let value: String?
        if let dictionary = NSDictionary(contentsOfFile: plistPath),
           let identifier = dictionary["CFBundleIdentifier"] as? String {
            value = identifier
        } else {
            value = nil
        }
        cacheLock.lock()
        bundleCache[bundlePath] = value
        cacheLock.unlock()
        return value
    }
}

// MARK: - Endpoint helpers

enum EndpointHelper {
    static func hostAndPort(_ endpoint: Network.NWEndpoint) -> (host: String, port: UInt16)? {
        switch endpoint {
        case .hostPort(let host, let port):
            switch host {
            case .ipv4(let address): return ("\(address)", port.rawValue)
            case .ipv6(let address): return ("\(address)", port.rawValue)
            case .name(let name, _): return (name, port.rawValue)
            @unknown default: return nil
            }
        default:
            return nil
        }
    }

    static func endpoint(host: String, port: UInt16) -> Network.NWEndpoint? {
        guard let portValue = NWEndpoint.Port(rawValue: port) else { return nil }
        return NWEndpoint.hostPort(host: NWEndpoint.Host(host), port: portValue)
    }
}