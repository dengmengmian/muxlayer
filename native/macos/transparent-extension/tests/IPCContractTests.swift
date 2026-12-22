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
    let helperExec = "\(helperBundle)/Contents/MacOS/Helper"
    try fm.createDirectory(atPath: (helperExec as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
    defer { try? fm.removeItem(atPath: root) }
    let mainPlist: NSDictionary = ["CFBundleIdentifier": "com.example.main"]
    let helperPlist: NSDictionary = ["CFBundleIdentifier": "com.example.helper"]
    try check(mainPlist.write(toFile: "\(mainBundle)/Contents/Info.plist", atomically: true), "write main plist")
    try check(helperPlist.write(toFile: "\(helperBundle)/Contents/Info.plist", atomically: true), "write helper plist")
    try Data().write(to: URL(fileURLWithPath: helperExec))

    let resolved = IdentityResolver().resolvePath(path: helperExec, signingIdentifier: "com.example.helper")
    try check(resolved.keys.contains("bundle:com.example.main"), "expected outermost bundle key, got \(resolved.keys)")
    try check(resolved.keys.contains("path:\(helperExec)"), "expected exact executable path key, got \(resolved.keys)")
    try check(resolved.label == "Main", "expected main app label, got \(String(describing: resolved.label))")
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
