// Contract tests for the extension-side IPC client and identity resolver.
// Compiled together with TransparentIPC.swift against real local Unix sockets;
// run with scripts/test-macos-transparent-ipc.sh.

import Foundation
import Network

enum TestFailure: Error, CustomStringConvertible {
    case failed(String)
    var description: String {
        switch self {
        case .failed(let message): return message
        }
    }
}

func logLine(_ message: String) {
    FileHandle.standardError.write(Data((message + "\n").utf8))
}

func check(_ condition: @autoclosure () -> Bool, _ message: @autoclosure () -> String) throws {
    if !condition() {
        throw TestFailure.failed(message())
    }
}

func writeAll(_ fd: Int32, _ data: Data) {
    data.withUnsafeBytes { raw in
        guard let base = raw.baseAddress else { return }
        var offset = 0
        while offset < data.count {
            let written = send(fd, base.advanced(by: offset), data.count - offset, 0)
            if written <= 0 { return }
            offset += written
        }
    }
}

func readLine(_ fd: Int32) -> Data {
    var result = Data()
    var byte = [UInt8](repeating: 0, count: 1)
    while true {
        let read = recv(fd, &byte, 1, 0)
        if read <= 0 { return result }
        if byte[0] == 0x0A { return result }
        if byte[0] != 0x0D { result.append(byte[0]) }
    }
}

final class FakeBridge {
    let path: String
    private var listenFD: Int32 = -1

    init() throws {
        path = "/tmp/mlipc-\(getpid())-\(UUID().uuidString.prefix(8)).sock"
        unlink(path)
        listenFD = socket(AF_UNIX, SOCK_STREAM, 0)
        guard listenFD >= 0 else { throw TestFailure.failed("socket() failed") }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8CString)
        let capacity = MemoryLayout.size(ofValue: address.sun_path)
        guard bytes.count <= capacity else { throw TestFailure.failed("socket path too long") }
        withUnsafeMutablePointer(to: &address.sun_path) { pointer in
            pointer.withMemoryRebound(to: CChar.self, capacity: capacity) { destination in
                for (index, byte) in bytes.enumerated() { destination[index] = byte }
            }
        }
        let result = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { sock in
                bind(listenFD, sock, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard result == 0 else { throw TestFailure.failed("bind() failed errno=\(errno)") }
        guard listen(listenFD, 4) == 0 else { throw TestFailure.failed("listen() failed") }
    }

    func accept() -> Int32 {
        while true {
            let fd = Darwin.accept(listenFD, nil, nil)
            if fd >= 0 { return fd }
            if errno == EINTR { continue }
            return -1
        }
    }

    deinit {
        if listenFD >= 0 { Darwin.close(listenFD) }
        unlink(path)
    }
}

func testMeta() -> TransparentFlowMeta {
    TransparentFlowMeta(
        protocolVersion: 1,
        flowId: "flow-1",
        transport: "tcp",
        remoteHost: "127.0.0.1",
        remotePort: 80,
        remoteHostname: nil,
        localAddress: nil,
        localPort: nil,
        identity: SourceIdentityEvidence(
            signingIdentifier: "com.example.test",
            bundleId: nil,
            teamId: nil,
            executablePath: nil,
            pid: nil,
            pidStartTimeUs: nil,
            processName: nil,
            parentPid: nil,
            uniqueIdentifier: nil,
            auditToken: nil
        )
    )
}

func testRawBytesSurviveHandshake() throws {
    let bridge = try FakeBridge()
    let serverQueue = DispatchQueue(label: "test.bridge.raw")
    serverQueue.async {
        let conn = bridge.accept()
        guard conn >= 0 else { return }
        defer { Darwin.close(conn) }
        _ = readLine(conn)
        _ = readLine(conn)
        // Reply line, flow reply line and payload bytes arrive in one write.
        let first = "{\"ok\":true,\"protocol_version\":1,\"gateway_available\":true}\n{\"ok\":true,\"decision\":\"tunnel\",\"connection_id\":7}\nhello-raw"
        writeAll(conn, Data(first.utf8))
        usleep(50_000)
        writeAll(conn, Data("-second-chunk".utf8))
        usleep(200_000)
    }
    let semaphore = DispatchSemaphore(value: 0)
    var received = Data()
    var failureDescription: String?
    var replyDecision: String?
    let connectionBox = Box<GatewayFlowConnection>()
    GatewayFlowConnection.open(
        path: bridge.path,
        token: "token",
        op: "tcp_flow",
        meta: testMeta()
    ) { result in
        switch result {
        case .failure(let error):
            failureDescription = "\(error)"
            semaphore.signal()
        case .success(let (connection, reply)):
            replyDecision = reply.decision
            connectionBox.value = connection
            connection.onRawData = { chunk in
                received.append(chunk)
                if received.count >= 20 { semaphore.signal() }
            }
            connection.onClosed = { _ in semaphore.signal() }
        }
    }
    let waited = semaphore.wait(timeout: .now() + 2.0)
    connectionBox.value?.close()
    if let failureDescription {
        throw TestFailure.failed("handshake failed unexpectedly: \(failureDescription)")
    }
    try check(replyDecision == "tunnel", "flow reply decision missing")
    try check(waited == .success, "timed out waiting for raw bytes after flow handshake")
    try check(
        received == Data("hello-raw-second-chunk".utf8),
        "raw bytes lost or reordered after handshake: \(received)"
    )
}

func testEOFBeforeFlowReplyFailsHandshake() throws {
    let bridge = try FakeBridge()
    DispatchQueue.global().async {
        let conn = bridge.accept()
        if conn >= 0 {
            _ = readLine(conn)
            Darwin.close(conn)
        }
    }
    let semaphore = DispatchSemaphore(value: 0)
    var completed = false
    var succeeded = false
    GatewayFlowConnection.open(
        path: bridge.path,
        token: "token",
        op: "tcp_flow",
        meta: testMeta()
    ) { result in
        completed = true
        if case .success = result { succeeded = true }
        semaphore.signal()
    }
    let waited = semaphore.wait(timeout: .now() + 2.0)
    try check(waited == .success, "bridge EOF during handshake hung the flow open")
    try check(completed, "handshake completion missing")
    try check(!succeeded, "handshake must fail when bridge closes before flow reply")
}

func testProtocolErrorClosesWithoutDeadlock() throws {
    let bridge = try FakeBridge()
    DispatchQueue.global().async {
        let conn = bridge.accept()
        if conn >= 0 {
            _ = readLine(conn)
            writeAll(conn, Data("{\"ok\":false,\"protocol_version\":1,\"gateway_available\":false,\"error\":\"auth_failed\"}\n".utf8))
            usleep(200_000)
            Darwin.close(conn)
        }
    }
    let semaphore = DispatchSemaphore(value: 0)
    var failed = false
    GatewayFlowConnection.open(
        path: bridge.path,
        token: "token",
        op: "tcp_flow",
        meta: testMeta()
    ) { result in
        if case .failure = result { failed = true }
        semaphore.signal()
    }
    let waited = semaphore.wait(timeout: .now() + 2.0)
    try check(waited == .success, "auth failure callback deadlocked or timed out")
    try check(failed, "auth failure must return failure")
}

func testNestedHelperAggregatesToOutermostBundle() throws {
    let root = "/tmp/mlid-\(getpid())-\(UUID().uuidString.prefix(6))"
    let fm = FileManager.default
    let mainBundle = "\(root)/Main.app"
    let helperBundle = "\(mainBundle)/Contents/Frameworks/Helper.app"
    let helperExec = "\(helperBundle)/Contents/MacOS/Helper Binary"
    try fm.createDirectory(atPath: (helperExec as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
    defer { try? fm.removeItem(atPath: root) }
    let mainPlist: NSDictionary = ["CFBundleIdentifier": "com.example.main"]
    let helperPlist: NSDictionary = ["CFBundleIdentifier": "com.example.helper", "CFBundleExecutable": "Helper Binary"]
    try check(mainPlist.write(toFile: "\(mainBundle)/Contents/Info.plist", atomically: true), "write main plist")
    try check(helperPlist.write(toFile: "\(helperBundle)/Contents/Info.plist", atomically: true), "write helper plist")
    try Data().write(to: URL(fileURLWithPath: helperExec))

    let resolved = IdentityResolver().resolvePath(path: helperExec, signingIdentifier: "com.example.helper")
    try check(resolved.keys.contains("bundle:com.example.main"), "expected outermost bundle key, got \(resolved.keys)")
    try check(resolved.keys.contains("path:\(helperExec)"), "expected exact executable path key, got \(resolved.keys)")
    try check(resolved.label == "Main", "expected main app label, got \(String(describing: resolved.label))")
    let fromCode = IdentityResolver().resolvePath(path: helperBundle, signingIdentifier: "com.example.helper")
    try check(resolved.keys == ["bundle:com.example.main", "path:\(helperExec)"], "do not infer directory keys from a binary")
    let legacy = PlacementSnapshot(revision: 1, managed: [], blocked: ["path:\(helperBundle)"])
    for port: UInt16 in [53, 443] {
        try check(FlowAdmission.decide(keys: fromCode.keys, port: port, snapshot: legacy, healthy: false) == .reject, "legacy block escaped during an outage on \(port)")
    }
    try check(fromCode.keys == ["bundle:com.example.main", "path:\(helperBundle)", "path:\(helperExec)"], "wrong code location precedence: \(fromCode.keys)")
    let snapshot = PlacementSnapshot(revision: 1, managed: ["path:\(helperExec)"], blocked: [])
    try check(FlowAdmission.decide(keys: fromCode.keys, port: 443, snapshot: snapshot, healthy: false) == .reject, "path-managed helper escaped during an outage")
}


func testFlowAdmissionFailsClosedForManagedDnsWhenGatewayDown() throws {
    let strict = PlacementSnapshot.decode(from: ["revision": 1, "managed": [], "blocked": [], "strict_proxy": true])
    try check(strict != nil, "strict policy did not decode")
    for port: UInt16 in [53, 443] {
        try check(FlowAdmission.decide(keys: ["bundle:com.example.other"], port: port, snapshot: strict, healthy: false) == .reject, "strict default escaped while gateway unavailable")
    }
    let snapshot = PlacementSnapshot(revision: 1, managed: ["bundle:com.example.proxied"], blocked: ["bundle:com.example.blocked"])
    try check(FlowAdmission.decide(keys: ["bundle:com.example.proxied"], port: 53, snapshot: snapshot, healthy: true) == .passThrough, "healthy gateway keeps ordinary DNS on the system resolver")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.proxied"], port: 53, snapshot: snapshot, healthy: false) == .reject, "managed app DNS must fail closed when the gateway is down")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.other"], port: 53, snapshot: snapshot, healthy: false) == .passThrough, "unmanaged app DNS may stay direct when gateway is down")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.blocked"], port: 53, snapshot: snapshot, healthy: true) == .claim, "blocked DNS goes to the gateway so the rejection is recorded")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.other"], port: 53, snapshot: nil, healthy: false) == .reject, "missing snapshot fails closed for all DNS")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.other"], port: 443, snapshot: snapshot, healthy: false) == .passThrough, "unmanaged non-DNS flow stays direct when gateway is down")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.proxied"], port: 443, snapshot: snapshot, healthy: false) == .reject, "managed non-DNS flow fails closed when gateway is down")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.other"], port: 443, snapshot: nil, healthy: false) == .reject, "missing snapshot fails closed for non-DNS flow")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.other"], port: 443, snapshot: snapshot, healthy: true) == .claim, "healthy gateway claims non-DNS flows")
}


func testFlowAdmissionClaimsDnsWhenInterceptEnabled() throws {
    let snapshot = PlacementSnapshot(
        revision: 2,
        managed: ["bundle:com.example.proxied"],
        blocked: ["bundle:com.example.blocked"],
        dnsIntercept: true
    )
    try check(FlowAdmission.decide(keys: ["bundle:com.example.proxied"], port: 53, snapshot: snapshot, healthy: true) == .claim, "managed DNS is claimed by the gateway ingress")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.other"], port: 53, snapshot: snapshot, healthy: true) == .claim, "unmanaged DNS is claimed for fake-IP attribution")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.blocked"], port: 53, snapshot: snapshot, healthy: true) == .claim, "blocked DNS reaches the gateway for a recorded rejection")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.proxied"], port: 53, snapshot: snapshot, healthy: false) == .reject, "managed DNS fails closed when gateway is down")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.blocked"], port: 53, snapshot: snapshot, healthy: false) == .reject, "blocked DNS fails closed when gateway is down")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.other"], port: 53, snapshot: snapshot, healthy: false) == .passThrough, "unmanaged DNS stays direct when gateway is down")
    try check(FlowAdmission.decide(keys: ["bundle:com.example.other"], port: 443, snapshot: snapshot, healthy: true) == .claim, "non-DNS flow stays claimed")
}

func testDatagramFrameEncodingMatchesGatewayWireFormat() throws {
    let payload = Data("hello".utf8)
    guard let frame = IPCFrame.encodeDatagram(host: "10.9.9.107", port: 19_000, payload: payload) else {
        throw TestFailure.failed("IPv4 datagram encoding returned nil")
    }
    let expected: [UInt8] = [0, 0, 0, 12, 4, 10, 9, 9, 107, 0x4A, 0x38] + Array(payload)
    try check(Array(frame) == expected, "IPv4 datagram frame bytes mismatch: \(Array(frame).map { String(format: "%02x", $0) }.joined())")
    guard case .datagram(let host, let port, let data)? = IPCFrame.decodeDatagramBody(frame.subdata(in: 4..<frame.count)) else {
        throw TestFailure.failed("IPv4 datagram body did not decode")
    }
    try check(host == "10.9.9.107" && port == 19_000 && data == payload, "IPv4 datagram body round trip failed: \(host):\(port)")

    guard let v6frame = IPCFrame.encodeDatagram(host: "2001:db8::1", port: 53, payload: Data([0x78])) else {
        throw TestFailure.failed("IPv6 datagram encoding returned nil")
    }
    let expectedV6: [UInt8] = [0, 0, 0, 20, 6, 0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 53, 0x78]
    try check(Array(v6frame) == expectedV6, "IPv6 datagram frame bytes mismatch: \(Array(v6frame).map { String(format: "%02x", $0) }.joined())")
    guard case .datagram(let host6, let port6, let data6)? = IPCFrame.decodeDatagramBody(v6frame.subdata(in: 4..<v6frame.count)) else {
        throw TestFailure.failed("IPv6 datagram body did not decode")
    }
    try check(host6 == "2001:db8::1" && port6 == 53 && data6 == Data([0x78]), "IPv6 datagram body round trip failed: \(host6):\(port6)")

    guard case .error(let message)? = IPCFrame.decodeDatagramBody(Data([0, 1]) + Data("unsupported".utf8)) else {
        throw TestFailure.failed("UDP error frame did not decode")
    }
    try check(message == "unsupported", "UDP error frame message mismatch: \(message)")
}

func testFlowBudgetBoundsAndReleases() throws {
    let budget = FlowBudget(limit: 2)
    try check(budget.tryReserve(), "first reservation should succeed")
    try check(budget.tryReserve(), "second reservation should succeed")
    try check(!budget.tryReserve(), "third reservation beyond the limit must fail closed")
    try check(budget.inUse == 2, "in-use count should reflect both reservations")
    budget.release()
    try check(budget.tryReserve(), "a released slot should be reusable")
    budget.release()
    budget.release()
    budget.release()
    try check(budget.inUse == 0, "releases must be clamped and idempotent")
    try check(FlowBudget.defaultLimit(softLimit: 256) == 192, "256 soft limit leaves descriptor headroom")
    try check(FlowBudget.defaultLimit(softLimit: 10240) == 512, "high soft limits are capped at 512 flows")
    try check(FlowBudget.defaultLimit(softLimit: 16) == 32, "low soft limits keep a minimum budget of 32")
}

final class Box<T> {
    var value: T?
}

@main
struct IPCContractTests {
    static func main() {
        let tests: [(String, () throws -> Void)] = [
            ("raw_bytes_survive_handshake", testRawBytesSurviveHandshake),
            ("eof_before_flow_reply_fails_handshake", testEOFBeforeFlowReplyFailsHandshake),
            ("protocol_error_closes_without_deadlock", testProtocolErrorClosesWithoutDeadlock),
            ("nested_helper_aggregates_to_outermost_bundle", testNestedHelperAggregatesToOutermostBundle),
            ("flow_admission_fails_closed_for_managed_dns_when_gateway_down", testFlowAdmissionFailsClosedForManagedDnsWhenGatewayDown),
            ("flow_admission_claims_dns_when_intercept_enabled", testFlowAdmissionClaimsDnsWhenInterceptEnabled),
            ("datagram_frame_encoding_matches_gateway_wire_format", testDatagramFrameEncodingMatchesGatewayWireFormat),
            ("flow_budget_bounds_and_releases", testFlowBudgetBoundsAndReleases),
        ]
        var failed = 0
        for (name, body) in tests {
            do {
                try body()
                logLine("PASS \(name)")
            } catch {
                failed += 1
                logLine("FAIL \(name): \(error)")
            }
        }
        if failed > 0 {
            logLine("\(failed) test(s) failed")
            exit(1)
        }
        logLine("all IPC contract tests passed")
    }
}
