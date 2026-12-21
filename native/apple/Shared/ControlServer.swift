import Darwin
import Foundation

/// Local control server. It authenticates the connecting process with OS peer
/// credentials, bounds every frame, and only accepts the typed command set.
final class ControlServer {
    private let coordinator: ControlCoordinator
    private let socketPath: String
    private let acceptQueue = DispatchQueue(label: "com.meshvia.control.accept")
    private let stateLock = NSLock()
    private var listenFD: Int32 = -1
    private var running = false

    init(coordinator: ControlCoordinator, socketPath: String = ControlServer.defaultSocketPath()) {
        self.coordinator = coordinator
        self.socketPath = socketPath
    }

    func start() throws {
        let directory = (socketPath as NSString).deletingLastPathComponent
        try FileManager.default.createDirectory(
            atPath: directory,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700]
        )
        try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory)
        try? FileManager.default.removeItem(atPath: socketPath)

        let pathBytes = Array(socketPath.utf8)
        guard pathBytes.count < 104 else {
            throw HostError(code: 2001, context: "control socket path is too long")
        }
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            throw HostError(code: 8005, context: "socket() failed: errno \(errno)")
        }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) { raw in
            raw.copyBytes(from: pathBytes)
        }
        let bindResult = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockaddrPointer in
                bind(fd, sockaddrPointer, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bindResult == 0 else {
            close(fd)
            throw HostError(code: 8005, context: "bind() failed: errno \(errno)")
        }
        guard chmod(socketPath, 0o600) == 0 else {
            close(fd)
            throw HostError(code: 8005, context: "chmod() failed: errno \(errno)")
        }
        guard listen(fd, 8) == 0 else {
            close(fd)
            throw HostError(code: 8005, context: "listen() failed: errno \(errno)")
        }
        stateLock.lock()
        listenFD = fd
        running = true
        stateLock.unlock()
        acceptQueue.async { [weak self] in
            self?.acceptLoop()
        }
    }

    func stop() {
        stateLock.lock()
        running = false
        let fd = listenFD
        listenFD = -1
        stateLock.unlock()
        if fd >= 0 {
            shutdown(fd, SHUT_RDWR)
            close(fd)
        }
        try? FileManager.default.removeItem(atPath: socketPath)
    }

    private var isRunning: Bool {
        stateLock.lock()
        defer { stateLock.unlock() }
        return running
    }

    private func acceptLoop() {
        while isRunning {
            let client = accept(listenFD, nil, nil)
            if client < 0 {
                if !isRunning { return }
                if errno == EINTR { continue }
                return
            }
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                self?.handle(client)
            }
        }
    }

    private func handle(_ fd: Int32) {
        var uid: uid_t = 0
        var gid: gid_t = 0
        guard getpeereid(fd, &uid, &gid) == 0, uid == getuid() else {
            _ = send(fd, id: "unknown", body: .failure(WireError(code: 8004, context: "peer uid mismatch")))
            close(fd)
            return
        }
        var timeout = timeval(tv_sec: 5, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))

        let frame: Data
        switch readFrame(fd) {
        case .success(let value):
            frame = value
        case .failure(let error):
            _ = send(fd, id: "unknown", body: .failure(error))
            close(fd)
            return
        }

        let request: WireRequest
        do {
            request = try WireJSON.decode(WireRequest.self, from: frame)
        } catch {
            _ = send(fd, id: "unknown", body: .failure(WireError(code: 5002, context: "invalid control frame")))
            close(fd)
            return
        }
        guard Self.isValidRequestID(request.id) else {
            _ = send(fd, id: "unknown", body: .failure(WireError(code: 5002, context: "invalid request id")))
            close(fd)
            return
        }
        guard request.protocolVersion == ControlProtocol.version else {
            _ = send(
                fd,
                id: request.id,
                body: .failure(WireError(code: 8002, context: "unsupported control protocol"))
            )
            close(fd)
            return
        }

        Task {
            let body = await coordinator.handle(request.command)
            _ = self.send(fd, id: request.id, body: body)
            close(fd)
        }
    }

    private func readFrame(_ fd: Int32) -> Result<Data, WireError> {
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 4096)
        while data.count <= ControlProtocol.maxFrameBytes {
            let count = buffer.withUnsafeMutableBytes { raw in
                recv(fd, raw.baseAddress, raw.count, 0)
            }
            if count <= 0 {
                return .failure(WireError(code: 8006, context: "control connection closed"))
            }
            data.append(contentsOf: buffer[0..<count])
            if let newline = data.firstIndex(of: 0x0A) {
                return .success(data.subdata(in: 0..<(newline + 1)))
            }
        }
        return .failure(WireError(code: 8003, context: "control frame exceeds 64 KiB"))
    }

    @discardableResult
    private func send(_ fd: Int32, id: String, body: WireResponseBody) -> Bool {
        guard let data = try? WireJSON.encode(WireResponse(id: id, body: body)) else {
            return false
        }
        var frame = data
        frame.append(0x0A)
        var sent = 0
        frame.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return }
            while sent < raw.count {
                let count = Darwin.send(fd, base.advanced(by: sent), raw.count - sent, MSG_NOSIGNAL)
                if count <= 0 {
                    return
                }
                sent += count
            }
        }
        return sent == frame.count
    }

    private static func isValidRequestID(_ id: String) -> Bool {
        guard !id.isEmpty, id.utf8.count <= 64 else { return false }
        return id.unicodeScalars.allSatisfy { scalar in
            scalar.isASCII && (CharacterSet.alphanumerics.contains(scalar) || scalar == "-" || scalar == "_")
        }
    }

    static func defaultSocketPath() -> String {
        if let override = ProcessInfo.processInfo.environment["MESHVIA_CONTROL_SOCKET"], !override.isEmpty {
            return override
        }
        return FileManager.default.homeDirectoryForCurrentUser.path + "/" + ControlProtocol.socketRelativePath
    }
}

/// Serializes VPN operations so two clients cannot race a start/stop/selftest.
actor ControlCoordinator {
    private let tunnel = TunnelManager()

    func handle(_ command: WireCommand) async -> WireResponseBody {
        switch command.kind {
        case .probe:
            let status = await tunnel.status()
            let capabilities = tunnel.capabilities()
            let runtime = await tunnel.snapshot()
            return .probe(HostProbe(status: status, capabilities: capabilities, runtime: runtime))
        case .status:
            return .status(await tunnel.status())
        case .capabilities:
            return .capabilities(tunnel.capabilities())
        case .snapshot:
            return .snapshot(await tunnel.snapshot())
        case .start:
            guard let config = command.tunnel else {
                return .failure(WireError(code: 2001, context: "start requires a tunnel config"))
            }
            if let error = Self.validate(config) {
                return .failure(error)
            }
            do {
                try await tunnel.start(tunnel: config)
                return .accepted
            } catch {
                return .failure(Self.wire(error))
            }
        case .stop:
            do {
                try await tunnel.stop()
                return .accepted
            } catch {
                return .failure(Self.wire(error))
            }
        case .selfTest:
            guard let family = command.family else {
                return .failure(WireError(code: 2001, context: "selftest requires a family"))
            }
            let requested = command.timeoutMs ?? 5_000
            let timeout = min(max(requested, 100), 60_000)
            do {
                let report = try await tunnel.selfTest(family: family, timeoutMs: timeout)
                return .selfTest(report)
            } catch {
                return .failure(Self.wire(error))
            }
        }
    }

    private static func validate(_ tunnel: TunConfig) -> WireError? {
        guard !tunnel.instanceId.isEmpty, tunnel.instanceId.count <= 64 else {
            return WireError(code: 2002, context: "invalid instance id")
        }
        guard tunnel.networkId.count == 32,
              tunnel.networkId.allSatisfy({ $0.isHexDigit })
        else {
            return WireError(code: 2004, context: "network id must be 16 bytes of hex")
        }
        guard !tunnel.addresses.isEmpty, tunnel.addresses.count <= 2 else {
            return WireError(code: 2006, context: "one or two tunnel addresses are required")
        }
        guard tunnel.mtu >= 1280, tunnel.mtu <= 9000 else {
            return WireError(code: 2005, context: "mtu must be 1280..=9000")
        }
        guard tunnel.splitTunnel else {
            return WireError(code: 2001, context: "P0 only supports split tunnel")
        }
        return nil
    }

    private static func wire(_ error: Error) -> WireError {
        if let wire = error as? WireError { return wire }
        if let host = error as? HostError {
            return WireError(code: host.code, context: host.context)
        }
        return WireError(code: 8005, context: error.localizedDescription)
    }
}
