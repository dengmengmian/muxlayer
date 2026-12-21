import Foundation

/// Thin, panic-safe wrapper around the Rust C ABI. The Rust side owns all core
/// state; this object only owns the opaque pointer and serializes JSON.
final class MeshViaEngine {
    static let maxJSONBytes = 16 * 1024
    static let maxPacketBytes = 65_535

    private var handle: UnsafeMutableRawPointer?

    init(config: EngineConfig) throws {
        let configData = try WireJSON.encode(config)
        var errorBuffer = [UInt8](repeating: 0, count: 1024)
        var created: UnsafeMutableRawPointer?
        configData.withUnsafeBytes { raw in
            errorBuffer.withUnsafeMutableBufferPointer { error in
                created = meshvia_engine_new(
                    raw.bindMemory(to: UInt8.self).baseAddress,
                    raw.count,
                    error.baseAddress,
                    error.count
                )
            }
        }
        guard let created else {
            throw Self.decodeError(errorBuffer)
                ?? WireError(code: 7001, context: "MeshVia engine creation failed")
        }
        handle = created
    }

    deinit {
        if let handle {
            meshvia_engine_free(handle)
            self.handle = nil
        }
    }

    func start() throws {
        try check(meshvia_engine_start(requireHandle()))
    }

    func stop() throws {
        guard let handle else { return }
        try check(meshvia_engine_stop(handle))
    }

    /// Returns the number of bytes written, 0 when empty, or a negative FFI code.
    func drainOutbound(into buffer: inout [UInt8]) -> Int32 {
        guard !buffer.isEmpty else { return MESHVIA_FFI_ERR_BUFFER }
        guard let handle else { return MESHVIA_FFI_ERR_NULL }
        return buffer.withUnsafeMutableBufferPointer { target in
            meshvia_engine_drain_outbound(handle, target.baseAddress, target.count)
        }
    }

    func pushInbound(_ packet: Data) -> Int32 {
        guard let handle else { return MESHVIA_FFI_ERR_NULL }
        guard !packet.isEmpty, packet.count <= Self.maxPacketBytes else {
            return MESHVIA_FFI_ERR_INVALID
        }
        return packet.withUnsafeBytes { raw in
            meshvia_engine_push_inbound(
                handle,
                raw.bindMemory(to: UInt8.self).baseAddress,
                raw.count
            )
        }
    }

    func nextEventData() -> Data? {
        guard let handle else { return nil }
        var buffer = [UInt8](repeating: 0, count: Self.maxJSONBytes)
        let length = buffer.withUnsafeMutableBufferPointer { target in
            meshvia_engine_next_event(handle, target.baseAddress, target.count)
        }
        guard length > 0 else { return nil }
        return Data(buffer.prefix(Int(length)))
    }

    func snapshotData() -> Data? {
        guard let handle else { return nil }
        var buffer = [UInt8](repeating: 0, count: Self.maxJSONBytes)
        let length = buffer.withUnsafeMutableBufferPointer { target in
            meshvia_engine_snapshot(handle, target.baseAddress, target.count)
        }
        guard length > 0 else { return nil }
        return Data(buffer.prefix(Int(length)))
    }

    func runSelfTest(family: IpFamily, timeoutMs: UInt32) throws -> SelfTestReport {
        guard let handle else { throw WireError(code: 3003, context: "engine not running") }
        var buffer = [UInt8](repeating: 0, count: Self.maxJSONBytes)
        let length = buffer.withUnsafeMutableBufferPointer { target in
            meshvia_engine_selftest(
                handle,
                family.numeric,
                timeoutMs,
                target.baseAddress,
                target.count
            )
        }
        guard length > 0 else {
            throw lastError()
                ?? WireError(code: 4009, context: "selftest did not return a report")
        }
        return try WireJSON.decode(SelfTestReport.self, from: Data(buffer.prefix(Int(length))))
    }

    func pushNetworkChange(kind: UInt32, interfaceCount: UInt32) -> Int32 {
        guard let handle else { return MESHVIA_FFI_ERR_NULL }
        return meshvia_engine_push_network_change(handle, kind, interfaceCount)
    }

    func lastError() -> WireError? {
        guard let handle else { return nil }
        var buffer = [UInt8](repeating: 0, count: 1024)
        let length = buffer.withUnsafeMutableBufferPointer { target in
            meshvia_engine_last_error(handle, target.baseAddress, target.count)
        }
        guard length > 0 else { return nil }
        return try? WireJSON.decode(
            WireError.self,
            from: Data(buffer.prefix(Int(length)))
        )
    }

    private func requireHandle() throws -> UnsafeMutableRawPointer {
        guard let handle else {
            throw WireError(code: 3003, context: "engine handle is not alive")
        }
        return handle
    }

    private func check(_ code: Int32) throws {
        guard code == MESHVIA_FFI_OK else {
            throw lastError()
                ?? WireError(code: 7001, context: "MeshVia FFI returned \(code)")
        }
    }

    private static func decodeError(_ buffer: [UInt8]) -> WireError? {
        let end = buffer.firstIndex(of: 0) ?? buffer.count
        guard end > 0 else { return nil }
        return try? WireJSON.decode(WireError.self, from: Data(buffer.prefix(end)))
    }
}
