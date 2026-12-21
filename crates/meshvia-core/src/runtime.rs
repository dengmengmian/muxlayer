use crate::config::InstanceConfig;
use crate::metrics::{RuntimeMetrics, RuntimeSnapshot};
use crate::packet::{self, EchoProbe, ParsedPacket};
use crate::transport::{PacketPolicy, PacketTransport};
use meshvia_platform::{
    NetworkChangeMonitor, NetworkHost, PlatformLease, PlatformResult, TunDevice,
};
use meshvia_types::{
    ErrorCode, IcmpEchoKind, InstanceId, IpFamily, MeshError, NetworkChangeSummary,
    PacketDirection, PacketEvidence, RuntimeEvent, RuntimeEventKind, RuntimeState, SelfTestReport,
    CONTROL_PROTOCOL_VERSION,
};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, oneshot, Notify};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::warn;

pub const DEFAULT_EVENT_CAPACITY: usize = 256;
const SELFTEST_PAYLOAD: &[u8] = b"MESHVIA-P0-ECHO";

#[derive(Debug)]
struct StateSlot {
    state: RuntimeState,
    generation: u64,
    last_error: Option<MeshError>,
}

struct OutboundRequest {
    packet: Vec<u8>,
    ack: oneshot::Sender<PlatformResult<()>>,
}

struct SelfTestReply {
    evidence: PacketEvidence,
    rtt: Duration,
}

struct PendingSelfTest {
    probe: EchoProbe,
    sent: Instant,
    reply_tx: oneshot::Sender<SelfTestReply>,
}

struct Inner {
    config: InstanceConfig,
    state: Mutex<StateSlot>,
    events: broadcast::Sender<RuntimeEvent>,
    sequence: AtomicU64,
    metrics: RuntimeMetrics,
    cancel: Mutex<Option<CancellationToken>>,
    task: Mutex<Option<JoinHandle<()>>>,
    leases: Mutex<Vec<Box<dyn PlatformLease>>>,
    outbound: Mutex<Option<mpsc::Sender<OutboundRequest>>>,
    selftest_waiters: Mutex<HashMap<u16, PendingSelfTest>>,
    next_probe_id: AtomicU16,
    transport_active: std::sync::atomic::AtomicBool,
}

impl Inner {
    fn lock_state(&self) -> MutexGuard<'_, StateSlot> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn emit(&self, kind: RuntimeEventKind) {
        let generation = self.lock_state().generation;
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed) + 1;
        let event = RuntimeEvent {
            protocol: CONTROL_PROTOCOL_VERSION,
            instance_id: self.config.instance_id.clone(),
            generation,
            sequence,
            kind,
        };
        // No subscriber is not an error: events are advisory and the snapshot is
        // authoritative.
        let _ = self.events.send(event);
    }

    fn record_failure(&self, generation: u64, error: MeshError) {
        let changed = {
            let mut slot = self.lock_state();
            if slot.generation != generation || !slot.state.is_active() {
                return;
            }
            if matches!(slot.state, RuntimeState::Stopping) {
                return;
            }
            let previous = slot.state;
            slot.state = RuntimeState::Failed;
            slot.last_error = Some(error.clone());
            Some(previous)
        };
        if let Some(previous) = changed {
            self.emit(RuntimeEventKind::ErrorRaised {
                error: error.clone(),
            });
            self.emit(RuntimeEventKind::StateChanged {
                from: previous,
                to: RuntimeState::Failed,
            });
        }
        if let Some(token) = self.cancel.lock().ok().and_then(|token| token.clone()) {
            token.cancel();
        }
    }
}

/// One independent Mesh instance.
pub struct MeshRuntime {
    inner: Arc<Inner>,
    op_lock: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for MeshRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MeshRuntime")
            .field("instance_id", &self.inner.config.instance_id)
            .field("state", &self.state())
            .finish()
    }
}

impl MeshRuntime {
    pub fn new(config: InstanceConfig) -> Result<Self, MeshError> {
        config.validate()?;
        let (events, _) = broadcast::channel(DEFAULT_EVENT_CAPACITY);
        Ok(Self {
            inner: Arc::new(Inner {
                config,
                state: Mutex::new(StateSlot {
                    state: RuntimeState::Created,
                    generation: 0,
                    last_error: None,
                }),
                events,
                sequence: AtomicU64::new(0),
                metrics: RuntimeMetrics::default(),
                cancel: Mutex::new(None),
                task: Mutex::new(None),
                leases: Mutex::new(Vec::new()),
                outbound: Mutex::new(None),
                selftest_waiters: Mutex::new(HashMap::new()),
                next_probe_id: AtomicU16::new(1),
                transport_active: std::sync::atomic::AtomicBool::new(false),
            }),
            op_lock: tokio::sync::Mutex::new(()),
        })
    }

    pub fn instance_id(&self) -> &InstanceId {
        &self.inner.config.instance_id
    }

    pub fn state(&self) -> RuntimeState {
        self.inner.lock_state().state
    }

    pub fn generation(&self) -> u64 {
        self.inner.lock_state().generation
    }

    pub fn is_generation_current(&self, generation: u64) -> bool {
        self.inner.lock_state().generation == generation
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RuntimeEvent> {
        self.inner.events.subscribe()
    }

    pub fn snapshot(&self) -> RuntimeSnapshot {
        let slot = self.inner.lock_state();
        RuntimeSnapshot {
            instance_id: self.inner.config.instance_id.clone(),
            state: slot.state,
            generation: slot.generation,
            event_sequence: self.inner.sequence.load(Ordering::Relaxed),
            metrics: self.inner.metrics.snapshot(),
            last_error: slot.last_error.clone(),
        }
    }

    pub async fn start(&self, host: Arc<dyn NetworkHost>) -> Result<u64, MeshError> {
        self.start_inner(host, None).await
    }

    /// Starts the runtime in IP bridge mode. The authenticated transport is
    /// moved into the runtime task; the runtime remains the single owner of the
    /// TUN, routes, cancellation and generation.
    pub async fn start_with_transport(
        &self,
        host: Arc<dyn NetworkHost>,
        transport: Box<dyn PacketTransport>,
        policy: PacketPolicy,
    ) -> Result<u64, MeshError> {
        self.start_inner(host, Some((transport, policy))).await
    }

    async fn start_inner(
        &self,
        host: Arc<dyn NetworkHost>,
        transport: Option<(Box<dyn PacketTransport>, PacketPolicy)>,
    ) -> Result<u64, MeshError> {
        if let Some((transport, policy)) = transport.as_ref() {
            policy.validate()?;
            if transport.network_id() != policy.network_id
                || policy.network_id != self.inner.config.network_id
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "bridge policy network does not match the session and runtime",
                ));
            }
            if transport.peer_device() != policy.peer_device {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "bridge policy peer does not match the authenticated session",
                ));
            }
            if policy.mtu > transport.mtu() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidMtu,
                    format!(
                        "bridge MTU {} exceeds transport MTU {}",
                        policy.mtu,
                        transport.mtu()
                    ),
                ));
            }
            if policy.mtu > usize::from(self.inner.config.mtu) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidMtu,
                    format!(
                        "bridge MTU {} exceeds tunnel MTU {}",
                        policy.mtu, self.inner.config.mtu
                    ),
                ));
            }
        }
        let _operation = self.op_lock.lock().await;
        let (previous, previous_generation) = {
            let slot = self.inner.lock_state();
            (slot.state, slot.generation)
        };
        match previous {
            RuntimeState::Created | RuntimeState::Stopped | RuntimeState::Failed => {}
            RuntimeState::Starting | RuntimeState::Running | RuntimeState::Stopping => {
                return Err(MeshError::new(ErrorCode::AlreadyRunning));
            }
        }

        match host.permission_status() {
            meshvia_platform::VpnPermissionStatus::Authorized
            | meshvia_platform::VpnPermissionStatus::NotRequired => {}
            meshvia_platform::VpnPermissionStatus::Denied => {
                return Err(MeshError::new(ErrorCode::PermissionDenied));
            }
            meshvia_platform::VpnPermissionStatus::NotDetermined => {
                return Err(MeshError::new(ErrorCode::PermissionNotDetermined));
            }
            meshvia_platform::VpnPermissionStatus::Unsupported => {
                return Err(MeshError::new(ErrorCode::PlatformUnsupported));
            }
        }

        self.inner.config.validate()?;
        let tun_config = self.inner.config.tun_config();
        host.capabilities().require_for(&tun_config)?;

        let generation = previous_generation
            .checked_add(1)
            .ok_or_else(|| MeshError::new(ErrorCode::InternalError))?;
        {
            let mut slot = self.inner.lock_state();
            slot.state = RuntimeState::Starting;
            slot.generation = generation;
            slot.last_error = None;
        }
        self.inner.emit(RuntimeEventKind::StateChanged {
            from: previous,
            to: RuntimeState::Starting,
        });

        let cancel = CancellationToken::new();
        *self
            .inner
            .cancel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(cancel.clone());
        let (outbound_tx, outbound_rx) = mpsc::channel(self.inner.config.packet_queue_capacity);
        *self
            .inner
            .outbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(outbound_tx);

        let tun = match timeout(self.inner.config.start_timeout, host.open_tun(&tun_config)).await {
            Err(_) => {
                return Err(self.start_failed(
                    generation,
                    MeshError::with_context(ErrorCode::StartTimeout, "opening tunnel timed out"),
                ));
            }
            Ok(Err(error)) => return Err(self.start_failed(generation, error)),
            Ok(Ok(tun)) => tun,
        };

        let mut leases: Vec<Box<dyn PlatformLease>> = Vec::new();
        if !tun_config.routes.is_empty() {
            match timeout(
                self.inner.config.start_timeout,
                host.apply_routes(&tun_config.routes),
            )
            .await
            {
                Ok(Ok(lease)) => leases.push(lease),
                Ok(Err(error)) => {
                    return Err(self
                        .start_failed_after_open(generation, tun, leases, error)
                        .await);
                }
                Err(_) => {
                    let error = MeshError::with_context(
                        ErrorCode::StartTimeout,
                        "route configuration timed out",
                    );
                    return Err(self
                        .start_failed_after_open(generation, tun, leases, error)
                        .await);
                }
            }
        }
        if !tun_config.dns_servers.is_empty() {
            match timeout(
                self.inner.config.start_timeout,
                host.apply_dns(&tun_config.dns_servers),
            )
            .await
            {
                Ok(Ok(lease)) => leases.push(lease),
                Ok(Err(error)) => {
                    return Err(self
                        .start_failed_after_open(generation, tun, leases, error)
                        .await);
                }
                Err(_) => {
                    let error = MeshError::with_context(
                        ErrorCode::StartTimeout,
                        "DNS configuration timed out",
                    );
                    return Err(self
                        .start_failed_after_open(generation, tun, leases, error)
                        .await);
                }
            }
        }
        *self
            .inner
            .leases
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = leases;

        let monitor = if host.capabilities().network_change_events {
            host.network_changes()
        } else {
            None
        };
        if host.capabilities().network_change_events && monitor.is_none() {
            self.inner.emit(RuntimeEventKind::HostWarning {
                error: MeshError::with_context(
                    ErrorCode::PlatformUnsupported,
                    "host advertises network change events but returned no monitor",
                ),
            });
        }

        let inner = self.inner.clone();
        let task_cancel = cancel.clone();
        self.inner
            .transport_active
            .store(transport.is_some(), Ordering::SeqCst);
        let task = tokio::spawn(async move {
            packet_loop(
                inner,
                tun,
                outbound_rx,
                monitor,
                task_cancel,
                generation,
                transport,
            )
            .await;
        });
        *self
            .inner
            .task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(task);

        {
            let mut slot = self.inner.lock_state();
            slot.state = RuntimeState::Running;
        }
        self.inner.emit(RuntimeEventKind::StateChanged {
            from: RuntimeState::Starting,
            to: RuntimeState::Running,
        });
        self.inner.emit(RuntimeEventKind::Started { generation });
        Ok(generation)
    }

    fn start_failed(&self, generation: u64, error: MeshError) -> MeshError {
        self.inner.record_failure(generation, error.clone());
        self.inner
            .outbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        error
    }

    async fn start_failed_after_open(
        &self,
        generation: u64,
        mut tun: Box<dyn TunDevice>,
        leases: Vec<Box<dyn PlatformLease>>,
        error: MeshError,
    ) -> MeshError {
        let mut revert_error = None;
        for lease in leases {
            if timeout(self.inner.config.stop_timeout, lease.revert())
                .await
                .is_err()
            {
                revert_error = Some(MeshError::with_context(
                    ErrorCode::StopTimeout,
                    "lease revert timed out during failed start",
                ));
                break;
            }
        }
        // Close the tunnel only after routes/DNS are reverted: closing a Wintun
        // adapter first makes route deletion fail even though the route is gone.
        let close_error = tun.close().await.err();
        self.start_failed(generation, error.clone());
        if let Some(close_error) = close_error {
            self.inner
                .emit(RuntimeEventKind::HostWarning { error: close_error });
        }
        if let Some(revert_error) = revert_error {
            self.inner.emit(RuntimeEventKind::HostWarning {
                error: revert_error,
            });
        }
        error
    }

    pub async fn stop(&self) -> Result<(), MeshError> {
        let _operation = self.op_lock.lock().await;
        let (state, generation) = {
            let slot = self.inner.lock_state();
            (slot.state, slot.generation)
        };
        match state {
            RuntimeState::Created | RuntimeState::Stopped => return Ok(()),
            _ => {}
        }
        if state != RuntimeState::Stopping {
            {
                let mut slot = self.inner.lock_state();
                slot.state = RuntimeState::Stopping;
            }
            self.inner.emit(RuntimeEventKind::StateChanged {
                from: state,
                to: RuntimeState::Stopping,
            });
        }
        let cancel = self
            .inner
            .cancel
            .lock()
            .ok()
            .and_then(|token| token.clone());
        self.inner
            .emit(RuntimeEventKind::StopRequested { generation });

        let mut failure: Option<MeshError> = None;
        // Revert routes/DNS before closing the tunnel. On Windows, closing the
        // Wintun adapter first removes its routes, so a later netsh delete fails
        // even though the system is already clean.
        let leases = std::mem::take(
            &mut *self
                .inner
                .leases
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        for lease in leases {
            match timeout(self.inner.config.stop_timeout, lease.revert()).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    failure.get_or_insert(error);
                }
                Err(_) => {
                    failure.get_or_insert_with(|| {
                        MeshError::with_context(
                            ErrorCode::StopTimeout,
                            "reverting a platform lease timed out",
                        )
                    });
                }
            }
        }

        if let Some(token) = &cancel {
            token.cancel();
        }
        let task = self
            .inner
            .task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(mut task) = task {
            match timeout(self.inner.config.stop_timeout, &mut task).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => {
                    failure.get_or_insert_with(|| MeshError::new(ErrorCode::TaskJoinFailed));
                }
                Err(_) => {
                    task.abort();
                    failure.get_or_insert_with(|| {
                        MeshError::with_context(
                            ErrorCode::StopTimeout,
                            "packet loop did not stop in time",
                        )
                    });
                }
            }
        }

        self.inner
            .outbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let _ = std::mem::take(
            &mut *self
                .inner
                .selftest_waiters
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );

        if let Some(error) = failure {
            {
                let mut slot = self.inner.lock_state();
                slot.state = RuntimeState::Failed;
                slot.last_error = Some(error.clone());
            }
            self.inner.emit(RuntimeEventKind::ErrorRaised {
                error: error.clone(),
            });
            self.inner.emit(RuntimeEventKind::StateChanged {
                from: RuntimeState::Stopping,
                to: RuntimeState::Failed,
            });
            return Err(error);
        }

        {
            let mut slot = self.inner.lock_state();
            slot.state = RuntimeState::Stopped;
            slot.last_error = None;
        }
        self.inner.emit(RuntimeEventKind::StateChanged {
            from: RuntimeState::Stopping,
            to: RuntimeState::Stopped,
        });
        self.inner.emit(RuntimeEventKind::Stopped { generation });
        Ok(())
    }

    pub async fn restart(&self, host: Arc<dyn NetworkHost>) -> Result<u64, MeshError> {
        self.stop().await?;
        self.start(host).await
    }

    /// Writes an IP packet into the tunnel. Acceptance, not delivery, is the
    /// success condition; a full bounded queue is reported as backpressure.
    pub async fn inject_outbound(&self, packet: Vec<u8>) -> Result<(), MeshError> {
        if self.state() != RuntimeState::Running {
            return Err(MeshError::new(ErrorCode::NotRunning));
        }
        self.inner.config.validate_packet(&packet)?;
        let sender = self
            .inner
            .outbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .ok_or_else(|| MeshError::new(ErrorCode::NotRunning))?;
        let (ack, _ack_rx) = oneshot::channel();
        match sender.try_send(OutboundRequest { packet, ack }) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.inner.metrics.record_backpressure();
                Err(MeshError::new(ErrorCode::Backpressure))
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Err(MeshError::new(ErrorCode::NotRunning)),
        }
    }

    /// Runs a real OS round-trip probe: the packet is written into the tunnel as
    /// inbound traffic for the host stack, and the reply must come back through
    /// the same tunnel before the test passes.
    pub async fn run_self_test(&self, family: IpFamily) -> Result<SelfTestReport, MeshError> {
        self.run_self_test_with_timeout(family, self.inner.config.selftest_timeout)
            .await
    }

    /// Same probe, with a caller-supplied deadline. The native host exposes this
    /// so the UI's structured timeout is honored instead of silently using a
    /// different value.
    pub async fn run_self_test_with_timeout(
        &self,
        family: IpFamily,
        selftest_timeout: Duration,
    ) -> Result<SelfTestReport, MeshError> {
        if selftest_timeout < InstanceConfig::MIN_TIMEOUT
            || selftest_timeout > InstanceConfig::MAX_SELFTEST_TIMEOUT
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "selftest timeout out of range",
            ));
        }
        if self.state() != RuntimeState::Running {
            return Err(MeshError::new(ErrorCode::NotRunning));
        }
        if self
            .inner
            .transport_active
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            // The P0 self-test relies on the host stack echoing a packet written
            // into the same tunnel. In bridge mode the peer owns the other end,
            // so an echo is not a valid transport assertion.
            return Err(MeshError::with_context(
                ErrorCode::UnsupportedPacket,
                "self-test is not available in IP bridge mode",
            ));
        }
        let tun_config = self.inner.config.tun_config();
        let address: IpAddr = match family {
            IpFamily::V4 => tun_config.ipv4().map(IpAddr::V4).ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "no IPv4 tunnel address")
            })?,
            IpFamily::V6 => tun_config.ipv6().map(IpAddr::V6).ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "no IPv6 tunnel address")
            })?,
        };
        let id = self.inner.next_probe_id.fetch_add(1, Ordering::Relaxed);
        // A real Mesh peer sends from a different address in the virtual
        // subnet. Source == destination packets are often dropped by Windows
        // source-address validation and do not represent tunnel traffic.
        let peer = selftest_peer(family, address)?;
        let probe = packet::build_echo_request(family, peer, address, id, id, SELFTEST_PAYLOAD)?;
        let request_checksum_valid = packet::parse_packet(&probe.packet).is_ok();

        let sender = self
            .inner
            .outbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .ok_or_else(|| MeshError::new(ErrorCode::NotRunning))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        {
            let mut waiters = self
                .inner
                .selftest_waiters
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            waiters.insert(
                id,
                PendingSelfTest {
                    probe: probe.clone(),
                    sent: Instant::now(),
                    reply_tx,
                },
            );
        }
        let (ack_tx, ack_rx) = oneshot::channel();
        if sender
            .try_send(OutboundRequest {
                packet: probe.packet.clone(),
                ack: ack_tx,
            })
            .is_err()
        {
            self.take_waiter(id);
            self.inner.metrics.record_backpressure();
            return Ok(self.finish_selftest(SelfTestReport {
                family,
                passed: false,
                request_len: probe.packet.len(),
                reply_len: None,
                rtt_micros: None,
                request_checksum_valid,
                reply_checksum_valid: None,
                error: Some(MeshError::new(ErrorCode::Backpressure)),
            }));
        }

        match timeout(selftest_timeout, ack_rx).await {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(error))) => {
                self.take_waiter(id);
                return Ok(self.failed_selftest(family, &probe, request_checksum_valid, error));
            }
            Ok(Err(_)) | Err(_) => {
                self.take_waiter(id);
                return Ok(self.failed_selftest(
                    family,
                    &probe,
                    request_checksum_valid,
                    MeshError::new(ErrorCode::PlatformTimeout),
                ));
            }
        }

        match timeout(selftest_timeout, reply_rx).await {
            Ok(Ok(reply)) => Ok(self.finish_selftest(SelfTestReport {
                family,
                passed: true,
                request_len: probe.packet.len(),
                reply_len: Some(reply.evidence.total_len),
                rtt_micros: Some(u64::try_from(reply.rtt.as_micros()).unwrap_or(u64::MAX)),
                request_checksum_valid,
                reply_checksum_valid: Some(reply.evidence.checksum_valid),
                error: None,
            })),
            Ok(Err(_)) => Ok(self.failed_selftest(
                family,
                &probe,
                request_checksum_valid,
                MeshError::new(ErrorCode::OperationCancelled),
            )),
            Err(_) => Ok(self.failed_selftest(
                family,
                &probe,
                request_checksum_valid,
                MeshError::new(ErrorCode::SelfTestTimeout),
            )),
        }
    }

    fn failed_selftest(
        &self,
        family: IpFamily,
        probe: &EchoProbe,
        request_checksum_valid: bool,
        error: MeshError,
    ) -> SelfTestReport {
        self.take_waiter(probe.id);
        self.finish_selftest(SelfTestReport {
            family,
            passed: false,
            request_len: probe.packet.len(),
            reply_len: None,
            rtt_micros: None,
            request_checksum_valid,
            reply_checksum_valid: None,
            error: Some(error),
        })
    }

    fn finish_selftest(&self, report: SelfTestReport) -> SelfTestReport {
        if report.passed {
            self.inner.metrics.record_selftest_passed();
        } else {
            self.inner.metrics.record_selftest_failed();
        }
        self.inner.emit(RuntimeEventKind::SelfTestCompleted {
            report: report.clone(),
        });
        report
    }

    fn take_waiter(&self, id: u16) -> Option<PendingSelfTest> {
        self.inner
            .selftest_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&id)
    }
}

impl Drop for MeshRuntime {
    fn drop(&mut self) {
        if let Some(token) = self
            .inner
            .cancel
            .lock()
            .ok()
            .and_then(|mut token| token.take())
        {
            token.cancel();
        }
        let task = self.inner.task.lock().ok().and_then(|mut task| task.take());
        if let Some(task) = task {
            task.abort();
        }
        if self.inner.state().is_active() {
            warn!(
                instance_id = %self.inner.config.instance_id,
                "MeshRuntime dropped while active; owners must call stop() to revert leases"
            );
        }
    }
}

impl Inner {
    fn state(&self) -> RuntimeState {
        self.lock_state().state
    }
}

#[derive(Clone)]
struct OutboundSender {
    sender: mpsc::Sender<Vec<u8>>,
    wake: Option<Arc<Notify>>,
}

impl OutboundSender {
    fn new(sender: mpsc::Sender<Vec<u8>>, wake: Option<Arc<Notify>>) -> Self {
        Self { sender, wake }
    }

    fn notify(&self) {
        if let Some(wake) = &self.wake {
            wake.notify_one();
        }
    }

    fn try_send(&self, packet: Vec<u8>) -> Result<(), mpsc::error::TrySendError<Vec<u8>>> {
        let result = self.sender.try_send(packet);
        if result.is_ok() {
            self.notify();
        }
        result
    }

    #[cfg(test)]
    async fn send(&self, packet: Vec<u8>) -> Result<(), mpsc::error::SendError<Vec<u8>>> {
        let result = self.sender.send(packet).await;
        if result.is_ok() {
            self.notify();
        }
        result
    }
}

struct TransportLink {
    outbound: OutboundSender,
    cancel: CancellationToken,
    task: JoinHandle<()>,
    policy: PacketPolicy,
}

fn spawn_transport(
    mut transport: Box<dyn PacketTransport>,
    policy: PacketPolicy,
    inner: Arc<Inner>,
    cancel: CancellationToken,
    capacity: usize,
) -> (
    TransportLink,
    mpsc::Receiver<Vec<u8>>,
    mpsc::Receiver<MeshError>,
) {
    let (outbound, mut outbound_rx) = mpsc::channel::<Vec<u8>>(capacity);
    let (inbound_tx, inbound_rx) = mpsc::channel::<Vec<u8>>(capacity);
    let (error_tx, error_rx) = mpsc::channel::<MeshError>(1);
    let wake = transport.recv_wake();
    let outbound = OutboundSender::new(outbound, wake.clone());
    let task_cancel = cancel.clone();
    let task = tokio::spawn(async move {
        let mut buffer = vec![0u8; packet::MAX_PACKET_SIZE];
        loop {
            if task_cancel.is_cancelled() {
                break;
            }
            // One send per turn, then one receive turn. `send_packet` and
            // `recv_packet` both borrow the transport mutably, so a `select!`
            // over them cancels whichever loses. A cancelled receive loses any
            // datagram it had already read but not yet returned. Sending is
            // therefore serialized with receiving instead of racing it.
            match outbound_rx.try_recv() {
                Ok(packet) => {
                    if let Err(error) = transport.send_packet(&packet).await {
                        let _ = error_tx.try_send(error);
                        break;
                    }
                    // A continuously busy outbound queue must not make the
                    // receive turn block for a full poll interval while more
                    // work is already queued. The notification keeps this turn
                    // non-blocking without ever cancelling the receive future.
                    if !outbound_rx.is_empty() {
                        if let Some(wake) = &wake {
                            wake.notify_one();
                        }
                    }
                }
                Err(mpsc::error::TryRecvError::Empty) => {}
                Err(mpsc::error::TryRecvError::Disconnected) => break,
            }
            match transport.recv_packet(&mut buffer).await {
                Ok(Some(length)) => match inbound_tx.try_send(buffer[..length].to_vec()) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        inner.metrics.record_backpressure();
                        inner.metrics.record_drop();
                        let total = inner.metrics.drop_count();
                        if total <= 4 || total % 64 == 0 {
                            inner.emit(RuntimeEventKind::PacketDropped {
                                error: MeshError::new(ErrorCode::Backpressure),
                                total_drops: total,
                            });
                        }
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => break,
                },
                Ok(None) => {}
                Err(error) => {
                    let _ = error_tx.try_send(error);
                    break;
                }
            }
        }
        let _ = transport.close().await;
    });
    (
        TransportLink {
            outbound,
            cancel,
            task,
            policy,
        },
        inbound_rx,
        error_rx,
    )
}

async fn packet_loop(
    inner: Arc<Inner>,
    mut tun: Box<dyn TunDevice>,
    mut outbound: mpsc::Receiver<OutboundRequest>,
    mut monitor: Option<Box<dyn NetworkChangeMonitor>>,
    cancel: CancellationToken,
    generation: u64,
    transport: Option<(Box<dyn PacketTransport>, PacketPolicy)>,
) {
    let mut buffer = vec![0u8; packet::MAX_PACKET_SIZE];
    let mut first_inbound_logged = 0u64;
    let mut first_outbound_logged = 0u64;
    let capacity = inner.config.packet_queue_capacity;

    let mut transport_outbound = None;
    let mut transport_inbound = None;
    let mut transport_errors = None;
    let mut transport_policy = None;
    let mut transport_cancel = None;
    let mut transport_task = None;
    if let Some((transport, policy)) = transport {
        let (link, inbound, errors) = spawn_transport(
            transport,
            policy,
            inner.clone(),
            cancel.child_token(),
            capacity,
        );
        transport_outbound = Some(link.outbound);
        transport_inbound = Some(inbound);
        transport_errors = Some(errors);
        transport_policy = Some(link.policy);
        transport_cancel = Some(link.cancel);
        transport_task = Some(link.task);
    }

    loop {
        let change_future = async {
            match monitor.as_mut() {
                Some(monitor) => Some(monitor.next_change().await),
                None => std::future::pending().await,
            }
        };
        let transport_failure = async {
            match transport_errors.as_mut() {
                Some(errors) => errors.recv().await,
                None => std::future::pending().await,
            }
        };
        let transport_packet = async {
            match transport_inbound.as_mut() {
                Some(inbound) => inbound.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            failure = transport_failure => {
                let error = failure.unwrap_or_else(|| {
                    MeshError::with_context(ErrorCode::PlatformClosed, "packet transport ended")
                });
                if !cancel.is_cancelled() {
                    inner.record_failure(generation, error);
                }
                break;
            }
            packet = transport_packet => {
                let Some(packet) = packet else {
                    if !cancel.is_cancelled() {
                        inner.record_failure(
                            generation,
                            MeshError::with_context(ErrorCode::PlatformClosed, "packet transport channel closed"),
                        );
                    }
                    break;
                };
                let Some(policy) = transport_policy.as_ref() else { continue };
                match policy.validate_inbound(&packet) {
                    Ok(parsed) => {
                        match tun.write_packet(&packet).await {
                            Ok(()) => {
                                inner.metrics.record_packet_out();
                                inner.metrics.add_bytes_out(packet.len());
                                let count = inner.metrics.packet_out_count();
                                first_outbound_logged += 1;
                                if first_outbound_logged <= 4 || count % 128 == 0 {
                                    inner.emit(RuntimeEventKind::PacketObserved {
                                        evidence: evidence(&parsed, PacketDirection::Outbound, packet.len()),
                                    });
                                }
                            }
                            Err(error)
                                if matches!(
                                    error.code,
                                    ErrorCode::PacketTooLong | ErrorCode::Backpressure
                                ) =>
                            {
                                // An oversized packet is invalid for this MTU;
                                // a full local write queue is bounded overload.
                                // Both are counted drops, never a session-wide
                                // outage or a blocking write that would stall
                                // the read direction.
                                let total = {
                                    inner.metrics.record_drop();
                                    inner.metrics.drop_count()
                                };
                                if total <= 4 || total % 64 == 0 {
                                    inner.emit(RuntimeEventKind::PacketDropped {
                                        error,
                                        total_drops: total,
                                    });
                                }
                            }
                            Err(error) => {
                                inner.metrics.record_write_error();
                                inner.record_failure(generation, error);
                                break;
                            }
                        }
                    }
                    Err(error) => {
                        let total = {
                            inner.metrics.record_drop();
                            inner.metrics.drop_count()
                        };
                        if total <= 4 || total % 64 == 0 {
                            inner.emit(RuntimeEventKind::PacketDropped {
                                error,
                                total_drops: total,
                            });
                        }
                    }
                }
            }
            command = outbound.recv() => {
                let Some(command) = command else { break };
                let parsed = match inner.config.validate_packet(&command.packet) {
                    Ok(parsed) => parsed,
                    Err(error) => {
                        let total = {
                            inner.metrics.record_drop();
                            inner.metrics.drop_count()
                        };
                        let _ = command.ack.send(Err(error.clone()));
                        if total <= 4 || total % 64 == 0 {
                            inner.emit(RuntimeEventKind::PacketDropped { error, total_drops: total });
                        }
                        continue;
                    }
                };
                match tun.write_packet(&command.packet).await {
                    Ok(()) => {
                        inner.metrics.record_packet_out();
                        inner.metrics.add_bytes_out(command.packet.len());
                        let count = inner.metrics.packet_out_count();
                        first_outbound_logged += 1;
                        if first_outbound_logged <= 4 || count % 128 == 0 {
                            inner.emit(RuntimeEventKind::PacketObserved {
                                evidence: evidence(&parsed, PacketDirection::Outbound, command.packet.len()),
                            });
                        }
                        let _ = command.ack.send(Ok(()));
                    }
                    Err(error)
                        if matches!(
                            error.code,
                            ErrorCode::PacketTooLong | ErrorCode::Backpressure
                        ) =>
                    {
                        let total = {
                            inner.metrics.record_drop();
                            inner.metrics.drop_count()
                        };
                        let _ = command.ack.send(Err(error.clone()));
                        if total <= 4 || total % 64 == 0 {
                            inner.emit(RuntimeEventKind::PacketDropped {
                                error,
                                total_drops: total,
                            });
                        }
                    }
                    Err(error) => {
                        inner.metrics.record_write_error();
                        let _ = command.ack.send(Err(error.clone()));
                        inner.record_failure(generation, error);
                        break;
                    }
                }
            }
            read = tun.read_packet(&mut buffer) => {
                match read {
                    Ok(0) => {
                        inner.record_failure(
                            generation,
                            MeshError::with_context(ErrorCode::PlatformClosed, "tunnel read returned zero bytes"),
                        );
                        break;
                    }
                    Ok(len) => {
                        let packet = &buffer[..len];
                        let parsed = match (transport_policy.as_ref(), transport_outbound.as_ref()) {
                            (Some(policy), _) => policy.validate_outbound(packet),
                            (None, _) => inner.config.validate_packet(packet),
                        };
                        match parsed {
                            Ok(parsed) => {
                                inner.metrics.record_packet_in();
                                inner.metrics.add_bytes_in(len);
                                let count = inner.metrics.packet_in_count();
                                first_inbound_logged += 1;
                                if first_inbound_logged <= 4 || count % 128 == 0 {
                                    inner.emit(RuntimeEventKind::PacketObserved {
                                        evidence: evidence(&parsed, PacketDirection::Inbound, len),
                                    });
                                }
                                if let Some(outbound) = transport_outbound.as_ref() {
                                    match outbound.try_send(packet.to_vec()) {
                                        Ok(()) => {}
                                        Err(mpsc::error::TrySendError::Full(_)) => {
                                            inner.metrics.record_backpressure();
                                            inner.metrics.record_drop();
                                            let total = inner.metrics.drop_count();
                                            if total <= 4 || total % 64 == 0 {
                                                inner.emit(RuntimeEventKind::PacketDropped {
                                                    error: MeshError::new(ErrorCode::Backpressure),
                                                    total_drops: total,
                                                });
                                            }
                                        }
                                        Err(mpsc::error::TrySendError::Closed(_)) => {
                                            inner.record_failure(
                                                generation,
                                                MeshError::with_context(ErrorCode::PlatformClosed, "packet transport is not accepting packets"),
                                            );
                                            break;
                                        }
                                    }
                                } else {
                                    deliver_selftest_reply(&inner, &parsed, packet);
                                }
                            }
                            Err(error) => {
                                let total = {
                                    inner.metrics.record_drop();
                                    inner.metrics.drop_count()
                                };
                                if total <= 4 || total % 64 == 0 {
                                    inner.emit(RuntimeEventKind::PacketDropped {
                                        error,
                                        total_drops: total,
                                    });
                                }
                            }
                        }
                    }
                    Err(error) => {
                        if cancel.is_cancelled() {
                            break;
                        }
                        inner.metrics.record_read_error();
                        inner.record_failure(generation, error);
                        break;
                    }
                }
            }
            change = change_future => {
                match change {
                    Some(Ok(change)) => {
                        inner.metrics.record_network_change();
                        inner.emit(RuntimeEventKind::NetworkChanged {
                            change: NetworkChangeSummary {
                                kind: change.kind,
                                interface_count: change.interface_count,
                                path_generation: inner.metrics.network_change_count(),
                            },
                        });
                    }
                    Some(Err(error)) => {
                        inner.emit(RuntimeEventKind::HostWarning { error });
                        monitor = None;
                    }
                    None => break,
                }
            }
        }
    }
    if let Some(cancel) = transport_cancel {
        cancel.cancel();
    }
    if let Some(mut task) = transport_task {
        if timeout(Duration::from_secs(5), &mut task).await.is_err() {
            task.abort();
        }
    }
    if let Err(error) = tun.close().await {
        if !cancel.is_cancelled() {
            inner.emit(RuntimeEventKind::HostWarning { error });
        }
    }
}

fn selftest_peer(family: IpFamily, local: IpAddr) -> Result<IpAddr, MeshError> {
    fn usable_v4(address: Ipv4Addr) -> bool {
        !address.is_unspecified()
            && !address.is_broadcast()
            && !address.is_multicast()
            && !address.is_loopback()
    }
    fn usable_v6(address: Ipv6Addr) -> bool {
        !address.is_unspecified() && !address.is_multicast() && !address.is_loopback()
    }
    match (family, local) {
        (IpFamily::V4, IpAddr::V4(local)) => {
            let candidate = Ipv4Addr::from(u32::from(local).wrapping_add(1));
            let fallback = Ipv4Addr::from(u32::from(local).wrapping_sub(1));
            let peer = if usable_v4(candidate) {
                candidate
            } else {
                fallback
            };
            if !usable_v4(peer) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "no usable IPv4 selftest peer address",
                ));
            }
            Ok(IpAddr::V4(peer))
        }
        (IpFamily::V6, IpAddr::V6(local)) => {
            let candidate = Ipv6Addr::from(u128::from(local).wrapping_add(1));
            let fallback = Ipv6Addr::from(u128::from(local).wrapping_sub(1));
            let peer = if usable_v6(candidate) {
                candidate
            } else {
                fallback
            };
            if !usable_v6(peer) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "no usable IPv6 selftest peer address",
                ));
            }
            Ok(IpAddr::V6(peer))
        }
        _ => Err(MeshError::new(ErrorCode::InvalidConfiguration)),
    }
}

fn deliver_selftest_reply(inner: &Inner, parsed: &ParsedPacket, packet: &[u8]) {
    let Some(echo) = parsed.icmp else { return };
    if echo.kind != IcmpEchoKind::Reply {
        return;
    }
    let waiter = {
        let mut waiters = inner
            .selftest_waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let matches = waiters
            .get(&echo.id)
            .is_some_and(|waiter| packet::echo_reply_matches(parsed, &waiter.probe, packet));
        if matches {
            waiters.remove(&echo.id)
        } else {
            None
        }
    };
    if let Some(waiter) = waiter {
        let rtt = waiter.sent.elapsed();
        let _ = waiter.reply_tx.send(SelfTestReply {
            evidence: evidence(parsed, PacketDirection::Inbound, parsed.total_len),
            rtt,
        });
    }
}

fn evidence(parsed: &ParsedPacket, direction: PacketDirection, total_len: usize) -> PacketEvidence {
    PacketEvidence {
        family: parsed.family,
        direction,
        total_len,
        source: parsed.source,
        destination: parsed.destination,
        protocol: parsed.protocol,
        checksum_valid: true,
        icmp_kind: parsed.icmp.map(|echo| echo.kind),
        icmp_id: parsed.icmp.map(|echo| echo.id),
        icmp_sequence: parsed.icmp.map(|echo| echo.sequence),
    }
}

#[cfg(test)]
mod fairness_tests {
    use super::*;
    use meshvia_types::{DeviceId, NetworkId};
    use std::sync::atomic::AtomicU64;
    use std::sync::Arc;

    struct FloodTransport {
        packet: Vec<u8>,
        peer: DeviceId,
        network: NetworkId,
        received: Arc<AtomicU64>,
        /// When true, the receive future yields once before returning. That
        /// exposes whether the transport select can cancel it.
        yield_recv: bool,
    }

    #[async_trait::async_trait]
    impl PacketTransport for FloodTransport {
        fn peer_device(&self) -> DeviceId {
            self.peer
        }

        fn network_id(&self) -> NetworkId {
            self.network
        }

        fn mtu(&self) -> usize {
            1280
        }

        async fn send_packet(&mut self, _packet: &[u8]) -> Result<(), MeshError> {
            tokio::task::yield_now().await;
            Ok(())
        }

        async fn recv_packet(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, MeshError> {
            self.received.fetch_add(1, Ordering::Relaxed);
            buffer[..self.packet.len()].copy_from_slice(&self.packet);
            if self.yield_recv {
                tokio::task::yield_now().await;
            }
            Ok(Some(self.packet.len()))
        }

        async fn close(&mut self) -> Result<(), MeshError> {
            Ok(())
        }
    }

    struct FairnessHarness {
        link: TransportLink,
        inbound: mpsc::Receiver<Vec<u8>>,
        received: Arc<AtomicU64>,
        cancel: CancellationToken,
    }

    fn transport_policy() -> (InstanceConfig, PacketPolicy, DeviceId) {
        let network = NetworkId::from_bytes([61; 16]);
        let local: IpAddr = "10.88.0.1".parse().unwrap();
        let peer: IpAddr = "10.88.0.2".parse().unwrap();
        let local_device = DeviceId::from_bytes([1; 32]);
        let peer_device = DeviceId::from_bytes([2; 32]);
        let mut config = InstanceConfig::new(
            InstanceId::new("fairness").unwrap(),
            network,
            Some(local_device),
            "fairness",
        );
        config.addresses = vec![meshvia_platform::TunAddress {
            address: local,
            prefix_len: 24,
        }];
        config.mtu = 1280;
        let policy =
            PacketPolicy::new(network, peer_device, vec![local], vec![peer], 1280).unwrap();
        (config, policy, peer_device)
    }

    fn spawn_any(
        transport: Box<dyn PacketTransport>,
        policy: PacketPolicy,
        config: InstanceConfig,
    ) -> (TransportLink, mpsc::Receiver<Vec<u8>>, CancellationToken) {
        let runtime = MeshRuntime::new(config).unwrap();
        let cancel = CancellationToken::new();
        let (link, inbound, _errors) = spawn_transport(
            transport,
            policy,
            runtime.inner.clone(),
            cancel.child_token(),
            64,
        );
        (link, inbound, cancel)
    }

    /// The receive future must never be dropped, not even under a saturated
    /// outbound queue. A drop is the only way an implementation can lose a
    /// datagram it has already copied into the caller's buffer.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn receive_future_is_never_dropped_while_sending() {
        struct CompletionGuard(Arc<AtomicU64>);
        impl CompletionGuard {
            fn complete(self) {
                std::mem::forget(self);
            }
        }
        impl Drop for CompletionGuard {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        struct GuardedTransport {
            packet: Vec<u8>,
            peer: DeviceId,
            network: NetworkId,
            received: Arc<AtomicU64>,
            dropped: Arc<AtomicU64>,
        }

        #[async_trait::async_trait]
        impl PacketTransport for GuardedTransport {
            fn peer_device(&self) -> DeviceId {
                self.peer
            }
            fn network_id(&self) -> NetworkId {
                self.network
            }
            fn mtu(&self) -> usize {
                1280
            }
            async fn send_packet(&mut self, _packet: &[u8]) -> Result<(), MeshError> {
                tokio::task::yield_now().await;
                Ok(())
            }
            async fn recv_packet(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, MeshError> {
                let guard = CompletionGuard(self.dropped.clone());
                self.received.fetch_add(1, Ordering::Relaxed);
                let length = self.packet.len();
                buffer[..length].copy_from_slice(&self.packet);
                tokio::task::yield_now().await;
                guard.complete();
                Ok(Some(length))
            }
            async fn close(&mut self) -> Result<(), MeshError> {
                Ok(())
            }
        }

        let (config, policy, peer_device) = transport_policy();
        let packet = packet::build_echo_request(
            IpFamily::V4,
            "10.88.0.2".parse().unwrap(),
            "10.88.0.1".parse().unwrap(),
            3,
            7,
            b"MESHVIA-GUARD",
        )
        .unwrap()
        .packet;
        policy
            .validate_inbound(&packet)
            .expect("guarded test packet must pass the inbound policy");
        let received = Arc::new(AtomicU64::new(0));
        let dropped = Arc::new(AtomicU64::new(0));
        let transport = Box::new(GuardedTransport {
            packet,
            peer: peer_device,
            network: NetworkId::from_bytes([61; 16]),
            received: received.clone(),
            dropped: dropped.clone(),
        });
        let (link, mut inbound, cancel) = spawn_any(transport, policy, config);
        let producer_link = link.outbound.clone();
        let producer = tokio::spawn(async move {
            loop {
                if producer_link.send(vec![0x45; 64]).await.is_err() {
                    break;
                }
            }
        });
        let drain = tokio::spawn(async move {
            let mut count = 0u64;
            while inbound.recv().await.is_some() {
                count += 1;
            }
            count
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();
        producer.abort();
        let _ = tokio::time::timeout(Duration::from_secs(1), link.task).await;
        let _ = drain.await;
        assert_eq!(
            dropped.load(Ordering::Relaxed),
            0,
            "the receive future was dropped mid-flight"
        );
        assert!(received.load(Ordering::Relaxed) > 0);
    }

    /// A queued outbound packet must interrupt a blocked receive instead of
    /// waiting for the transport's poll interval.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn queued_outbound_packet_wakes_a_blocked_receive() {
        struct WakeTransport {
            wake: Arc<Notify>,
            sent: mpsc::Sender<()>,
            peer: DeviceId,
            network: NetworkId,
        }

        #[async_trait::async_trait]
        impl PacketTransport for WakeTransport {
            fn peer_device(&self) -> DeviceId {
                self.peer
            }
            fn network_id(&self) -> NetworkId {
                self.network
            }
            fn mtu(&self) -> usize {
                1280
            }
            async fn send_packet(&mut self, _packet: &[u8]) -> Result<(), MeshError> {
                let _ = self.sent.try_send(());
                Ok(())
            }
            async fn recv_packet(
                &mut self,
                _buffer: &mut [u8],
            ) -> Result<Option<usize>, MeshError> {
                self.wake.notified().await;
                Ok(None)
            }
            fn recv_wake(&self) -> Option<Arc<Notify>> {
                Some(self.wake.clone())
            }
            async fn close(&mut self) -> Result<(), MeshError> {
                Ok(())
            }
        }

        let (config, policy, peer_device) = transport_policy();
        let (sent_tx, mut sent_rx) = mpsc::channel(1);
        let transport = Box::new(WakeTransport {
            wake: Arc::new(Notify::new()),
            sent: sent_tx,
            peer: peer_device,
            network: NetworkId::from_bytes([61; 16]),
        });
        let (link, _inbound, cancel) = spawn_any(transport, policy, config);
        tokio::time::sleep(Duration::from_millis(20)).await;
        link.outbound
            .send(vec![0x45; 64])
            .await
            .expect("outbound queue accepts one packet");
        tokio::time::timeout(Duration::from_millis(500), sent_rx.recv())
            .await
            .expect("a queued packet must wake a blocked receive")
            .expect("send signal");
        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(1), link.task).await;
    }

    fn harness(yield_recv: bool) -> FairnessHarness {
        let network = NetworkId::from_bytes([61; 16]);
        let local: IpAddr = "10.88.0.1".parse().unwrap();
        let peer: IpAddr = "10.88.0.2".parse().unwrap();
        let local_device = DeviceId::from_bytes([1; 32]);
        let peer_device = DeviceId::from_bytes([2; 32]);

        let mut config = InstanceConfig::new(
            InstanceId::new("fairness").unwrap(),
            network,
            Some(local_device),
            "fairness",
        );
        config.addresses = vec![meshvia_platform::TunAddress {
            address: local,
            prefix_len: 24,
        }];
        config.mtu = 1280;
        let runtime = MeshRuntime::new(config).unwrap();
        let policy =
            PacketPolicy::new(network, peer_device, vec![local], vec![peer], 1280).unwrap();
        let received = Arc::new(AtomicU64::new(0));
        let packet =
            packet::build_echo_request(IpFamily::V4, peer, local, 3, 7, b"MESHVIA-FAIRNESS")
                .unwrap()
                .packet;
        policy
            .validate_inbound(&packet)
            .expect("test packet must pass the inbound policy");
        let transport = FloodTransport {
            packet,
            peer: peer_device,
            network,
            received: received.clone(),
            yield_recv,
        };
        let cancel = CancellationToken::new();
        let (link, inbound, _errors) = spawn_transport(
            Box::new(transport),
            policy,
            runtime.inner.clone(),
            cancel.child_token(),
            64,
        );
        FairnessHarness {
            link,
            inbound,
            received,
            cancel,
        }
    }

    /// With the outbound queue continuously ready, the transport loop must
    /// still poll the receive side. The previous `biased` select always took
    /// the send branch first and never polled receive under a bulk upload.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unbiased_transport_select_polls_inbound_while_outbound_is_saturated() {
        let harness = harness(false);
        let outbound = harness.link.outbound.clone();
        let producer = tokio::spawn(async move {
            loop {
                if outbound.send(vec![0x45; 64]).await.is_err() {
                    break;
                }
            }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        let received = harness.received.load(Ordering::Relaxed);
        harness.cancel.cancel();
        producer.abort();
        assert!(
            received > 0,
            "the receive branch was never polled while outbound was saturated"
        );
    }

    /// The runtime must never cancel a receive future. The old `select!`
    /// polled `&mut recv_packet` against the outbound send; when the send won,
    /// a transport that had already consumed a datagram lost it. The transport
    /// loop now serializes one send turn and one receive turn instead.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn inbound_receive_is_not_cancelled_by_outbound_send() {
        let mut harness = harness(true);
        let outbound = harness.link.outbound.clone();
        let producer = tokio::spawn(async move {
            loop {
                if outbound.send(vec![0x45; 64]).await.is_err() {
                    break;
                }
            }
        });
        let drained = tokio::time::timeout(Duration::from_secs(1), async {
            let mut count = 0;
            while harness.inbound.recv().await.is_some() {
                count += 1;
                if count >= 5 {
                    break;
                }
            }
            count
        })
        .await;
        harness.cancel.cancel();
        producer.abort();
        assert!(
            drained.is_ok(),
            "inbound was cancelled while the outbound queue stayed full (received={})",
            harness.received.load(Ordering::Relaxed)
        );
    }
}
