// macOS Transparent Proxy system extension provider for MuxLayer.
//
// Platform responsibilities kept here:
// - declare which traffic reaches the provider (all non-loopback TCP/UDP via
//   includedNetworkRules; loopback is excluded by the system);
// - extract kernel flow metadata (audit token -> executable path) and forward
//   it over the authenticated local bridge;
// - relay payloads for the flows the gateway decides to tunnel, honouring
//   half-close, backpressure, UDP framing and cancellation;
// - fail closed for managed/blocked applications when the gateway is not
//   reachable, and pass through ordinary DNS and unmanaged applications only
//   when the placement snapshot allows it.
//
// Policy evaluation, outbound protocol handling, DNS decisions for proxied
// traffic and connection accounting stay in the Rust unified gateway.

import Foundation
import Network
import NetworkExtension
import os

final class TransparentProxyProvider: NETransparentProxyProvider, NEAppProxyUDPFlowHandling {
    private let logger = Logger(subsystem: "com.mengmian.agentgate.transparent", category: "provider")
    private let stateQueue = DispatchQueue(label: "com.mengmian.agentgate.transparent.state")
    private let controlQueue = DispatchQueue(label: "com.mengmian.agentgate.transparent.control")
    private let workQueue = DispatchQueue(label: "com.mengmian.agentgate.transparent.work", attributes: .concurrent)
    private let resolver = IdentityResolver()

    // Protected by stateQueue.
    private var socketPath = ""
    private var token = ""
    private var snapshot: PlacementSnapshot?
    private var selfExcludedKeys: Set<String> = []
    private var gatewayHealthy = false
    private var running = false
    private var activeFlows: [String: FlowRelay] = [:]
    private var nextFlowId: UInt64 = 1
    // Flow admission budget shared by handshaking and registered flows.
    private let flowBudget = FlowBudget(limit: FlowBudget.defaultLimit())
    // Protected by stateQueue: ids that currently hold a budget slot.
    private var budgetedFlowIds: Set<String> = []

    // Touched only on controlQueue.
    private var controlSocket: UnixSocket?
    private var controlLines = LineAccumulator()
    private var controlAuthenticated = false
    private var controlGeneration: UInt64 = 0
    private var heartbeatTimer: DispatchSourceTimer?
    private var reconnectTimer: DispatchSourceTimer?
    private var controlCompleted = false
    private var pendingControlCompletion: ((Error?) -> Void)?

    // MARK: - Lifecycle

    override func startProxy(options: [String: Any]?, completionHandler: @escaping (Error?) -> Void) {
        guard let path = options?["socketPath"] as? String, !path.isEmpty,
              let token = options?["token"] as? String, !token.isEmpty else {
            completionHandler(IPCError.protocolViolation("missing bridge socket or token"))
            return
        }
        let initialSnapshot = PlacementSnapshot.decode(from: options?["snapshot"])
        var selfKeys: Set<String> = []
        if let hostBundle = options?["hostBundleId"] as? String, !hostBundle.isEmpty {
            selfKeys.insert("bundle:\(hostBundle)")
        }
        if let hostPath = options?["hostExecutablePath"] as? String, !hostPath.isEmpty {
            selfKeys.insert("path:\(hostPath)")
        }
        stateQueue.sync {
            socketPath = path
            self.token = token
            snapshot = initialSnapshot
            selfExcludedKeys = selfKeys
            gatewayHealthy = false
            running = true
        }
        controlQueue.async { [weak self] in
            guard let self else {
                completionHandler(IPCError.connectFailed("provider released"))
                return
            }
            self.connectControl(requireGateway: true) { [weak self] error in
                guard let self else {
                    completionHandler(IPCError.connectFailed("provider released"))
                    return
                }
                if let error {
                    self.stateQueue.sync {
                        self.running = false
                        self.gatewayHealthy = false
                    }
                    completionHandler(error)
                    return
                }
                self.configureNetworkSettings(completionHandler)
            }
        }
    }

    /// Only non-loopback TCP/UDP traffic reaches the provider; loopback is
    /// excluded by the networking stack for rules with nil endpoints. DNS
    /// requests are delivered as ordinary UDP/TCP flows and handled by
    /// `shouldClaim`.
    private func configureNetworkSettings(_ completion: @escaping (Error?) -> Void) {
        let settings = NETransparentProxyNetworkSettings(tunnelRemoteAddress: "127.0.0.1")
        let rule = NENetworkRule(
            remoteNetworkEndpoint: nil,
            remotePrefix: 0,
            localNetworkEndpoint: nil,
            localPrefix: 0,
            protocol: .any,
            direction: .outbound
        )
        settings.includedNetworkRules = [rule]
        setTunnelNetworkSettings(settings) { error in
            completion(error)
        }
    }

    override func stopProxy(with reason: NEProviderStopReason, completionHandler: @escaping () -> Void) {
        stateQueue.sync {
            running = false
            gatewayHealthy = false
            for relay in activeFlows.values {
                relay.cancel()
            }
            activeFlows.removeAll()
        }
        controlQueue.async { [weak self] in
            guard let self else { return }
            self.controlGeneration &+= 1
            self.controlAuthenticated = false
            self.heartbeatTimer?.cancel()
            self.heartbeatTimer = nil
            self.reconnectTimer?.cancel()
            self.reconnectTimer = nil
            self.controlSocket?.close()
            self.controlSocket = nil
            completionHandler()
        }
    }

    override func sleep(completionHandler: @escaping () -> Void) {
        stateQueue.sync { gatewayHealthy = false }
        completionHandler()
    }

    override func wake() {
        controlQueue.async { [weak self] in
            guard let self, self.isRunning() else { return }
            self.scheduleReconnect(after: 0.5)
        }
    }

    override func handleAppMessage(_ messageData: Data, completionHandler: ((Data?) -> Void)?) {
        var reply: [String: Any] = ["ok": false, "error": "invalid_request"]
        if let object = try? JSONSerialization.jsonObject(with: messageData) as? [String: Any],
           let op = object["op"] as? String {
            if op == "policy_snapshot" {
                let decoded = PlacementSnapshot.decode(from: object["snapshot"])
                if let decoded {
                    stateQueue.sync { snapshot = decoded }
                    reply = ["ok": true, "revision": decoded.revision ?? 0]
                } else {
                    reply = ["ok": false, "error": "invalid_snapshot"]
                }
            } else if op == "health" {
                let state = stateQueue.sync { (gatewayHealthy, snapshot != nil, activeFlows.count, running) }
                reply = [
                    "ok": true,
                    "gateway_healthy": state.0,
                    "has_snapshot": state.1,
                    "active_flows": state.2,
                    "running": state.3,
                    "flow_limit": flowBudget.capacity,
                    "flow_budget_in_use": flowBudget.inUse,
                ]
            }
        }
        let data = try? JSONSerialization.data(withJSONObject: reply)
        completionHandler?(data)
    }

    // MARK: - Control connection

    private func isRunning() -> Bool {
        stateQueue.sync { running }
    }

    private func setHealthy(_ healthy: Bool) {
        stateQueue.sync { gatewayHealthy = healthy }
    }

    private func completeControl(_ error: Error?) {
        guard !controlCompleted else { return }
        controlCompleted = true
        let completion = pendingControlCompletion
        pendingControlCompletion = nil
        completion?(error)
    }

    private func connectControl(requireGateway: Bool, completion: ((Error?) -> Void)?) {
        if completion != nil {
            controlCompleted = false
            pendingControlCompletion = completion
        }
        let (path, token, generation): (String, String, UInt64) = {
            self.controlGeneration &+= 1
            self.controlLines = LineAccumulator()
            self.controlAuthenticated = false
            return (self.socketPath, self.token, self.controlGeneration)
        }()
        let requireCompletion = completion != nil
        guard let socket = UnixSocket(path: path) else {
            setHealthy(false)
            completeControl(IPCError.connectFailed("bridge socket unavailable"))
            scheduleReconnect(after: 1.0)
            return
        }
        controlSocket = socket
        socket.onData = { [weak self] data in
            self?.controlQueue.async {
                self?.consumeControl(data: data, generation: generation)
            }
        }
        socket.onClosed = { [weak self] reason in
            self?.controlQueue.async {
                guard let self, self.controlGeneration == generation else { return }
                self.controlAuthenticated = false
                self.setHealthy(false)
                self.logger.error("control connection closed: \(reason, privacy: .public)")
                if requireCompletion {
                    self.completeControl(IPCError.ioFailed(reason))
                }
                self.scheduleReconnect(after: 1.0)
            }
        }
        socket.startReading()
        do {
            let hello = IPCHello(version: 1, token: token, client: "muxlayer-transparent-extension")
            socket.write(try IPCFrame.encodeJSONLine(hello))
        } catch {
            setHealthy(false)
            completeControl(error)
        }
    }

    private func consumeControl(data: Data, generation: UInt64) {
        guard controlGeneration == generation else { return }
        let lines = controlLines.append(data)
        for line in lines {
            if !controlAuthenticated {
                do {
                    let auth = try IPCFrame.decode(IPCAuthReply.self, from: line)
                    guard auth.ok else {
                        setHealthy(false)
                        completeControl(IPCError.protocolViolation(auth.error ?? "auth_failed"))
                        controlSocket?.close()
                        return
                    }
                    controlAuthenticated = true
                    let available = auth.gatewayAvailable ?? false
                    setHealthy(available)
                    if !available {
                        completeControl(IPCError.protocolViolation("gateway_unavailable"))
                    } else {
                        completeControl(nil)
                    }
                    startHeartbeat(generation: generation)
                } catch {
                    setHealthy(false)
                    completeControl(error)
                    controlSocket?.close()
                    return
                }
            } else if let reply = try? IPCFrame.decode(IPCStatusReply.self, from: line) {
                setHealthy(reply.gatewayAvailable ?? false)
            }
        }
    }

    private func startHeartbeat(generation: UInt64) {
        heartbeatTimer?.cancel()
        let timer = DispatchSource.makeTimerSource(queue: controlQueue)
        timer.schedule(deadline: .now() + 3.0, repeating: 3.0)
        timer.setEventHandler { [weak self] in
            guard let self, self.controlGeneration == generation, self.controlAuthenticated else { return }
            do {
                let request = ["op": "status"] as [String: Any]
                let data = try JSONSerialization.data(withJSONObject: request)
                var line = data
                line.append(0x0A)
                self.controlSocket?.write(line)
            } catch {
                self.logger.error("status ping encode failed")
            }
        }
        heartbeatTimer = timer
        timer.resume()
    }

    private func scheduleReconnect(after delay: Double) {
        guard isRunning() else { return }
        reconnectTimer?.cancel()
        let timer = DispatchSource.makeTimerSource(queue: controlQueue)
        timer.schedule(deadline: .now() + delay)
        timer.setEventHandler { [weak self] in
            guard let self, self.isRunning() else { return }
            self.reconnectTimer?.cancel()
            self.reconnectTimer = nil
            if !self.controlAuthenticated {
                self.connectControl(requireGateway: false, completion: nil)
            }
        }
        reconnectTimer = timer
        timer.resume()
    }

    // MARK: - Flow decisions

    /// Reserve a flow id and one admission-budget slot. Returns nil when the
    /// provider is at its bounded concurrent-flow capacity.
    private func reserveFlowId() -> String? {
        guard flowBudget.tryReserve() else { return nil }
        return stateQueue.sync {
            let id = nextFlowId
            nextFlowId &+= 1
            let flowId = "f\(id)"
            budgetedFlowIds.insert(flowId)
            return flowId
        }
    }

    /// Release a reservation that never became a registered relay.
    private func releaseFlowReservation(_ id: String) {
        let wasBudgeted = stateQueue.sync { budgetedFlowIds.remove(id) != nil }
        if wasBudgeted {
            flowBudget.release()
        }
    }

    private func registerFlow(_ relay: FlowRelay) {
        stateQueue.sync {
            activeFlows[relay.id] = relay
        }
    }

    private func unregisterFlow(_ id: String) {
        let wasBudgeted = stateQueue.sync { () -> Bool in
            activeFlows.removeValue(forKey: id)
            return budgetedFlowIds.remove(id) != nil
        }
        if wasBudgeted {
            flowBudget.release()
        }
    }

    private struct SnapshotState {
        var snapshot: PlacementSnapshot?
        var healthy: Bool
        var selfExcludedKeys: Set<String>
    }

    /// The gateway's own outbound sockets are created by this host process.
    /// Claiming them would recursively route gateway traffic back into the
    /// gateway, so host flows are always passed to the system stack.
    private func isSelfFlow(_ keys: [String]) -> Bool {
        guard !keys.isEmpty else { return false }
        let excluded = stateQueue.sync { selfExcludedKeys }
        return keys.contains { excluded.contains($0) }
    }

    private func currentSnapshotState() -> SnapshotState {
        stateQueue.sync {
            SnapshotState(
                snapshot: snapshot,
                healthy: gatewayHealthy,
                selfExcludedKeys: selfExcludedKeys
            )
        }
    }

    private func admission(keys: [String], port: UInt16) -> FlowDisposition {
        let state = currentSnapshotState()
        return FlowAdmission.decide(
            keys: keys,
            port: port,
            snapshot: state.snapshot,
            healthy: state.healthy
        )
    }

    /// Returns true when the flow must be terminated rather than passed to
    /// the system stack.
    private func shouldClaim(keys: [String], port: UInt16) -> Bool {
        let disposition = admission(keys: keys, port: port)
        if disposition == .reject {
            return true
        }
        return disposition == .claim
    }

    private func makeMeta(
        flowId: String,
        transport: String,
        host: String,
        port: UInt16,
        hostname: String?,
        identity: IdentityResolver.Resolved
    ) -> TransparentFlowMeta {
        TransparentFlowMeta(
            protocolVersion: 1,
            flowId: flowId,
            transport: transport,
            remoteHost: host,
            remotePort: port,
            remoteHostname: hostname,
            localAddress: nil,
            localPort: nil,
            identity: identity.evidence
        )
    }

    private func rejectFlow(_ flow: NEAppProxyFlow, code: NEAppProxyFlowError.Code) {
        let error = NSError(domain: NEAppProxyErrorDomain, code: code.rawValue, userInfo: nil)
        workQueue.async {
            flow.open(withLocalFlowEndpoint: nil) { openError in
                if openError != nil {
                    return
                }
                flow.closeReadWithError(error)
                flow.closeWriteWithError(error)
            }
        }
    }

    override func handleNewFlow(_ flow: NEAppProxyFlow) -> Bool {
        guard let tcpFlow = flow as? NEAppProxyTCPFlow else {
            return false
        }
        let endpoint = tcpFlow.remoteFlowEndpoint
        guard let remote = EndpointHelper.hostAndPort(endpoint) else {
            rejectFlow(tcpFlow, code: .invalidArgument)
            return true
        }
        let resolved = resolver.resolve(meta: tcpFlow.metaData)
        if isSelfFlow(resolved.keys) {
            return false
        }
        if !shouldClaim(keys: resolved.keys, port: remote.port) {
            return false
        }
        let state = currentSnapshotState()
        if !state.healthy {
            rejectFlow(tcpFlow, code: .refused)
            return true
        }
        guard let flowId = reserveFlowId() else {
            logger.error("TCP flow rejected: provider flow budget exhausted")
            rejectFlow(tcpFlow, code: .refused)
            return true
        }
        let meta = makeMeta(
            flowId: flowId,
            transport: "tcp",
            host: remote.host,
            port: remote.port,
            hostname: tcpFlow.remoteHostname,
            identity: resolved
        )
        let path = stateQueue.sync { socketPath }
        let token = stateQueue.sync { self.token }
        workQueue.async { [weak self] in
            self?.startTCPFlow(flow: tcpFlow, flowId: flowId, meta: meta, path: path, token: token)
        }
        return true
    }

    func handleNewUDPFlow(_ flow: NEAppProxyUDPFlow, initialRemoteFlowEndpoint remoteEndpoint: Network.NWEndpoint) -> Bool {
        let resolved = resolver.resolve(meta: flow.metaData)
        if isSelfFlow(resolved.keys) {
            return false
        }
        guard let remote = EndpointHelper.hostAndPort(remoteEndpoint) else {
            rejectFlow(flow, code: .invalidArgument)
            return true
        }
        if !shouldClaim(keys: resolved.keys, port: remote.port) {
            return false
        }
        let state = currentSnapshotState()
        if !state.healthy {
            rejectFlow(flow, code: .refused)
            return true
        }
        guard let flowId = reserveFlowId() else {
            logger.error("UDP flow rejected: provider flow budget exhausted")
            rejectFlow(flow, code: .refused)
            return true
        }
        let meta = makeMeta(
            flowId: flowId,
            transport: "udp",
            host: remote.host,
            port: remote.port,
            hostname: nil,
            identity: resolved
        )
        let path = stateQueue.sync { socketPath }
        let token = stateQueue.sync { self.token }
        // The system requires the flow to be opened on the provider's flow
        // delivery queue before handleNewUDPFlow returns. Deferring open()
        // onto a worker queue makes the kernel close the flow with
        // NEAppProxyFlowErrorPeerReset before it can be proxied.
        let fallbackHost = remote.host.contains(":") ? "::" : "0.0.0.0"
        let localEndpoint = flow.localFlowEndpoint
            ?? Network.NWEndpoint.hostPort(host: Network.NWEndpoint.Host(fallbackHost), port: .any)
        flow.open(withLocalFlowEndpoint: localEndpoint) { [weak self] openError in
            guard let self else { return }
            if let openError {
                let nsError = openError as NSError
                self.logger.error("UDP flow \(flowId, privacy: .public) open failed: \(nsError.domain, privacy: .public) \(nsError.code) \(openError.localizedDescription, privacy: .public)")
                self.releaseFlowReservation(flowId)
                return
            }
            self.workQueue.async {
                self.startUDPGateway(flow: flow, flowId: flowId, meta: meta, path: path, token: token)
            }
        }
        return true
    }

    // MARK: - Flow processing

    private func startTCPFlow(
        flow: NEAppProxyTCPFlow,
        flowId: String,
        meta: TransparentFlowMeta,
        path: String,
        token: String
    ) {
        flow.open(withLocalFlowEndpoint: nil) { [weak self] openError in
            guard let self else { return }
            if openError != nil {
                self.releaseFlowReservation(flowId)
                return
            }
            GatewayFlowConnection.open(path: path, token: token, op: "tcp_flow", meta: meta) {
                [weak self] result in
                guard let self else { return }
                switch result {
                case .failure:
                    self.releaseFlowReservation(flowId)
                    self.closeFlowAfterOpen(flow, code: .refused)
                case .success(let (connection, reply)):
                    guard reply.ok, reply.decision == "tunnel" else {
                        connection.close()
                        let code: NEAppProxyFlowError.Code = (reply.decision == "reject") ? .refused : .hostUnreachable
                        self.releaseFlowReservation(flowId)
                        self.closeFlowAfterOpen(flow, code: code)
                        return
                    }
                    let relay = TCPFlowRelay(
                        id: flowId,
                        flow: flow,
                        connection: connection,
                        provider: self
                    )
                    self.registerFlow(relay)
                    relay.start()
                }
            }
        }
    }

    private func startUDPGateway(
        flow: NEAppProxyUDPFlow,
        flowId: String,
        meta: TransparentFlowMeta,
        path: String,
        token: String
    ) {
        logger.debug("UDP flow \(flowId, privacy: .public) opened; requesting gateway decision")
        GatewayFlowConnection.open(path: path, token: token, op: "udp_flow", meta: meta) {
            [weak self] result in
            guard let self else { return }
            switch result {
            case .failure(let error):
                self.logger.error("UDP flow \(flowId, privacy: .public) gateway handshake failed: \(error.localizedDescription, privacy: .public)")
                self.releaseFlowReservation(flowId)
                self.closeFlowAfterOpen(flow, code: .refused)
            case .success(let (connection, reply)):
                self.logger.debug("UDP flow \(flowId, privacy: .public) gateway reply ok=\(reply.ok, privacy: .public) decision=\(reply.decision, privacy: .public)")
                guard reply.ok, reply.decision == "tunnel" else {
                    connection.close()
                    let code: NEAppProxyFlowError.Code = (reply.decision == "reject") ? .refused : .hostUnreachable
                    self.releaseFlowReservation(flowId)
                    self.closeFlowAfterOpen(flow, code: code)
                    return
                }
                let relay = UDPFlowRelay(
                    id: flowId,
                    flow: flow,
                    connection: connection,
                    provider: self
                )
                self.registerFlow(relay)
                relay.start()
            }
        }
    }

    private func closeFlowAfterOpen(_ flow: NEAppProxyFlow, code: NEAppProxyFlowError.Code) {
        let error = NSError(domain: NEAppProxyErrorDomain, code: code.rawValue, userInfo: nil)
        flow.closeReadWithError(error)
        flow.closeWriteWithError(error)
    }

    fileprivate func flowFinished(_ id: String) {
        unregisterFlow(id)
    }

    fileprivate func log(_ message: String) {
        logger.debug("\(message, privacy: .public)")
    }
}

// MARK: - TCP relay

final class TCPFlowRelay: FlowRelay {
    let id: String
    private let flow: NEAppProxyTCPFlow
    private let connection: GatewayFlowConnection
    private weak var provider: TransparentProxyProvider?
    private let queue: DispatchQueue
    private var closed = false
    private var flowReadFinished = false
    private var socketHalfClosed = false
    private var flowWriteBusy = false
    private var pendingFlowWrites: [Data] = []
    private var socketPaused = false
    private let highWatermark = 512 * 1024
    private let lowWatermark = 128 * 1024
    private let maxQueuedFlowWrites = 16

    init(id: String, flow: NEAppProxyTCPFlow, connection: GatewayFlowConnection, provider: TransparentProxyProvider) {
        self.id = id
        self.flow = flow
        self.connection = connection
        self.provider = provider
        self.queue = DispatchQueue(label: "com.mengmian.agentgate.transparent.tcp.\(id)")
    }

    func start() {
        connection.onRawData = { [weak self] data in
            self?.queue.async { self?.deliverToFlow(data) }
        }
        connection.onHalfClose = { [weak self] in
            self?.queue.async { self?.socketDidHalfClose() }
        }
        connection.onClosed = { [weak self] _ in
            self?.queue.async { self?.socketDidClose() }
        }
        pumpFlowRead()
    }

    func cancel() {
        queue.async { self.finish(error: nil, halfClosed: true) }
    }

    private func pumpFlowRead() {
        queue.async { [weak self] in
            guard let self, !self.closed, !self.flowReadFinished, !self.socketPaused else { return }
            self.flow.readData { [weak self] data, error in
                guard let strongSelf = self else { return }
                strongSelf.queue.async {
                    // Re-check after the hop: cancel() may have run meanwhile.
                    guard let self = self else { return }
                    guard !self.closed else { return }
                    if let error {
                        self.finish(error: error, halfClosed: false)
                        return
                    }
                    guard let data, !data.isEmpty else {
                        self.flowReadFinished = true
                        self.connection.socket.shutdownWrite()
                        if self.socketHalfClosed {
                            self.finish(error: nil, halfClosed: true)
                        }
                        return
                    }
                    self.connection.socket.write(data)
                    if self.connection.socket.queuedBytes() > self.highWatermark {
                        self.socketPaused = true
                        self.connection.socket.onDrain = { [weak self] in
                            self?.queue.async { self?.drainSocket() }
                        }
                    } else {
                        self.pumpFlowRead()
                    }
                }
                _ = strongSelf
            }
        }
    }

    private func drainSocket() {
        guard !closed, socketPaused else { return }
        if connection.socket.queuedBytes() <= lowWatermark {
            socketPaused = false
            connection.socket.onDrain = nil
            pumpFlowRead()
        }
    }

    private func deliverToFlow(_ data: Data) {
        guard !closed else { return }
        // Keep at most one flow.write in flight. Extra socket chunks that were
        // already read are queued in order; exceeding the bound means the app
        // is not consuming data, so the relay closes instead of buffering
        // without bound.
        if pendingFlowWrites.count >= maxQueuedFlowWrites {
            finish(error: IPCError.ioFailed("downstream_backpressure_limit"), halfClosed: false)
            return
        }
        pendingFlowWrites.append(data)
        pumpFlowWrites()
    }

    private func pumpFlowWrites() {
        guard !closed, !flowWriteBusy, !pendingFlowWrites.isEmpty else { return }
        connection.socket.pauseReading()
        flowWriteBusy = true
        let chunk = pendingFlowWrites.removeFirst()
        flow.write(chunk) { [weak self] error in
            guard let self else { return }
            self.queue.async {
                self.flowWriteBusy = false
                if let error {
                    self.finish(error: error, halfClosed: false)
                    return
                }
                if !self.closed {
                    if self.pendingFlowWrites.isEmpty {
                        self.connection.socket.resumeReading()
                    } else {
                        self.pumpFlowWrites()
                    }
                }
            }
        }
    }

    private func socketDidHalfClose() {
        guard !closed else { return }
        socketHalfClosed = true
        flow.closeWriteWithError(nil)
        if flowReadFinished {
            finish(error: nil, halfClosed: true)
        }
    }

    private func socketDidClose() {
        guard !closed else { return }
        finish(error: nil, halfClosed: true)
    }

    private func finish(error: Error?, halfClosed: Bool) {
        guard !closed else { return }
        closed = true
        pendingFlowWrites.removeAll()
        connection.socket.onDrain = nil
        if halfClosed {
            flow.closeWriteWithError(error)
            flow.closeReadWithError(error)
        } else {
            flow.closeReadWithError(error)
            flow.closeWriteWithError(error)
        }
        connection.close()
        provider?.flowFinished(id)
    }
}

// MARK: - UDP relay

final class UDPFlowRelay: FlowRelay {
    let id: String
    private let flow: NEAppProxyUDPFlow
    private let connection: GatewayFlowConnection
    private weak var provider: TransparentProxyProvider?
    private let queue: DispatchQueue
    private let frames = FrameAccumulator()
    private var closed = false
    private var writeBusy = false
    private var pendingWrites: [(Data, Network.NWEndpoint)] = []

    init(id: String, flow: NEAppProxyUDPFlow, connection: GatewayFlowConnection, provider: TransparentProxyProvider) {
        self.id = id
        self.flow = flow
        self.connection = connection
        self.provider = provider
        self.queue = DispatchQueue(label: "com.mengmian.agentgate.transparent.udp.\(id)")
    }

    func start() {
        connection.onRawData = { [weak self] data in
            self?.queue.async { self?.consumeFrames(data) }
        }
        connection.onClosed = { [weak self] _ in
            self?.queue.async { self?.finish(error: nil) }
        }
        connection.onHalfClose = { [weak self] in
            self?.queue.async { self?.finish(error: nil) }
        }
        pumpReads()
    }

    func cancel() {
        queue.async { self.finish(error: nil) }
    }

    private func pumpReads() {
        queue.async { [weak self] in
            guard let self, !self.closed else { return }
            self.flow.readDatagrams { [weak self] pairs, error in
                guard let self else { return }
                self.queue.async {
                    guard !self.closed else { return }
                    if let error {
                        self.provider?.log("UDP flow \(self.id) read error: \(error.localizedDescription)")
                        self.finish(error: error)
                        return
                    }
                    guard let pairs, !pairs.isEmpty else {
                        // No datagrams and no error means the peer side of the
                        // flow is gone; finish instead of spinning on read.
                        self.finish(error: nil)
                        return
                    }
                    for (data, endpoint) in pairs {
                        guard let remote = EndpointHelper.hostAndPort(endpoint),
                              let frame = IPCFrame.encodeDatagram(host: remote.host, port: remote.port, payload: data) else {
                            self.provider?.log("UDP flow \(self.id) dropped datagram with unsupported endpoint")
                            continue
                        }
                        self.connection.socket.write(frame)
                    }
                    self.pumpReads()
                }
            }
        }
    }

    private func consumeFrames(_ data: Data) {
        guard !closed else { return }
        for body in frames.append(data) {
            switch IPCFrame.decodeDatagramBody(body) {
            case .datagram(let host, let port, let payload):
                guard let endpoint = EndpointHelper.endpoint(host: host, port: port) else { continue }
                enqueueWrite(payload, endpoint)
            case .error(let message):
                provider?.log("UDP flow \(id) error frame: \(message)")
                finish(error: IPCError.protocolViolation(message))
            case .none:
                finish(error: IPCError.protocolViolation("invalid_datagram_frame"))
            }
        }
    }

    private func enqueueWrite(_ payload: Data, _ endpoint: Network.NWEndpoint) {
        if pendingWrites.count >= 512 {
            finish(error: IPCError.ioFailed("udp_backpressure_limit"))
            return
        }
        pendingWrites.append((payload, endpoint))
        pumpWrites()
    }

    private func pumpWrites() {
        guard !writeBusy, !pendingWrites.isEmpty, !closed else { return }
        writeBusy = true
        let batch = pendingWrites
        pendingWrites.removeAll()
        flow.writeDatagrams(batch) { [weak self] error in
            guard let self else { return }
            self.queue.async {
                self.writeBusy = false
                if let error {
                    self.finish(error: error)
                    return
                }
                self.pumpWrites()
            }
        }
    }

    private func finish(error: Error?) {
        guard !closed else { return }
        closed = true
        pendingWrites.removeAll()
        flow.closeReadWithError(error)
        flow.closeWriteWithError(error)
        connection.close()
        provider?.flowFinished(id)
    }
}

protocol FlowRelay {
    var id: String { get }
    func cancel()
}
