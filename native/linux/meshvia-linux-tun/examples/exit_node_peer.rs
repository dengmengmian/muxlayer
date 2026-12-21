//! Isolated Exit Node data-plane peer for Linux network namespaces.
//!
//! This harness is deliberately outside the product binaries. It establishes
//! the real MeshVia Noise session over the real Direct/UDP transport, bridges
//! real TUN packets, and lets the kernel forward/NAT them. It never simulates
//! TCP or swaps a fake socket for the data path.
//!
//! Usage is documented in `scripts/exit-node-isolated-e2e.sh`.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("the isolated exit-node harness only runs on Linux");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(linux::run());
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, RwLock};
    use std::time::Duration;

    use meshvia_connect::candidates::Candidate;
    use meshvia_connect::connection::{
        bind_udp_port_on, establish, ConnectionConfig, RelayTransportPreference, Role,
        TransportPolicy,
    };
    use meshvia_connect::control::{ControllerClient, MemberInfo, MembersResponse, NetworkInfo};
    use meshvia_connect::identity::{
        load_identity, DeviceIdentity, DeviceRecord, FileIdentityStore,
    };
    use meshvia_connect::wire::{now_ms, SessionId, SignedByController};
    use meshvia_core::ForwardingScope;
    use meshvia_gateway::exit_control::{ExitGrantStatus, ExitNodeControlClient};
    use meshvia_gateway::exit_node::{
        ExitForwardingPolicy, ExitNodeGrantBody, EXIT_NODE_GRANT_KIND,
    };
    use meshvia_linux_tun::{
        default_ranges, LinuxSystemConfig, LinuxTunHost, LinuxTunOpener, StdCommandRunner,
    };
    use meshvia_platform::{Route, TunAddress};
    use meshvia_session::authorization::AuthorizationMonitor;
    use meshvia_session::bridge::{
        run_bridge, BridgeEvent, BridgeSettings, BridgeUpdate, InboundPacketFilter, InterfaceName,
    };
    use meshvia_types::{ErrorCode, MeshError, NetworkId};
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    struct Options {
        role: String,
        state_dir: PathBuf,
        network: NetworkId,
        session: SessionId,
        token: String,
        local_ip: std::net::Ipv4Addr,
        peer_ip: std::net::Ipv4Addr,
        local_ip6: std::net::Ipv6Addr,
        peer_ip6: std::net::Ipv6Addr,
        local_udp: std::net::SocketAddr,
        peer_udp: std::net::SocketAddr,
        hold_seconds: u64,
        mode: String,
        mtu: usize,
        identity_dir: Option<PathBuf>,
        profile: String,
        grant_file: Option<PathBuf>,
        controller: Option<String>,
        controller_pubkey: Option<[u8; 32]>,
        poll_ms: u64,
    }

    pub fn run() -> i32 {
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("runtime failed: {error}");
                return 1;
            }
        };
        match runtime.block_on(execute()) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("{}", serde_json::json!({"ok": false, "error": error}));
                1
            }
        }
    }

    async fn execute() -> Result<(), MeshError> {
        let options = parse_options()?;
        std::fs::create_dir_all(&options.state_dir).map_err(io_error)?;
        let identity = if let Some(directory) = &options.identity_dir {
            let store = FileIdentityStore::new(directory);
            Arc::new(
                load_identity(&store, &options.profile)
                    .await?
                    .ok_or_else(|| {
                        MeshError::with_context(
                            ErrorCode::IdentityStoreFailed,
                            format!(
                                "identity {} was not found in {}",
                                options.profile,
                                directory.display()
                            ),
                        )
                    })?,
            )
        } else {
            Arc::new(DeviceIdentity::generate())
        };
        let record = identity.record(format!("isolated-{}", options.role));
        let own_record_path = options
            .state_dir
            .join(format!("{}.record.json", options.role));
        std::fs::write(
            &own_record_path,
            serde_json::to_vec(&record).map_err(|error| {
                MeshError::with_context(ErrorCode::InternalError, error.to_string())
            })?,
        )
        .map_err(io_error)?;
        let peer_role = if options.role == "client" {
            "exit"
        } else {
            "client"
        };
        let peer_record_path = options.state_dir.join(format!("{peer_role}.record.json"));
        let peer_record = wait_for_record(&peer_record_path, Duration::from_secs(20)).await?;
        peer_record.verify()?;
        let loaded_grant = load_grant(&options, &identity, &peer_record).await?;
        let grant_state = Arc::new(RwLock::new(GrantState::from(loaded_grant.as_ref())));
        let first_reject_ms = Arc::new(AtomicU64::new(0));

        let (socket, local_candidates) = bind_udp_port_on(None, options.local_udp.port()).await?;
        let role = if options.role == "client" {
            Role::Initiator
        } else {
            Role::Responder
        };
        let mut config = ConnectionConfig::new(
            role,
            identity.clone(),
            peer_record.clone(),
            options.network,
            options.session,
            options.token.clone(),
            socket,
        );
        config.peer_candidates = vec![Candidate::host(options.peer_udp, "isolated-e2e", 100)];
        config.local_candidates = local_candidates;
        config.relay_transport = RelayTransportPreference::Udp;
        config.transport_policy = TransportPolicy::DirectOnly;
        config.direct_timeout = Duration::from_secs(15);
        config.relay_timeout = Duration::from_secs(5);
        config.overall_timeout = Duration::from_secs(30);
        config.wss_grace = Duration::from_millis(0);
        let session = establish(config).await?;
        write_status(&options.state_dir, "session", "established")?;

        // Use the real controller for membership/revocation whenever a
        // controller is configured. The synthetic fallback exists only for a
        // standalone harness run with no controller at all; the control-plane
        // E2E always passes one.
        let (authorization_client, initial_members) = if let Some(url) = &options.controller {
            let public = options.controller_pubkey.ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "--controller-pubkey is required with --controller",
                )
            })?;
            let client = Arc::new(ControllerClient::new(url, identity.clone(), Some(public))?);
            let members = client.members(options.network).await?;
            (client, members)
        } else {
            let client = Arc::new(ControllerClient::new(
                "http://127.0.0.1:1",
                identity.clone(),
                None,
            )?);
            let members = synthetic_members(record.clone(), peer_record.clone(), options.network);
            (client, members)
        };
        let monitor = authorization_monitor(
            authorization_client,
            identity.clone(),
            options.network,
            initial_members,
        )?;

        let system = Arc::new(LinuxSystemConfig::new(Arc::new(StdCommandRunner)));
        let host = Arc::new(LinuxTunHost::new(
            default_ranges(),
            system,
            Arc::new(LinuxTunOpener),
        ));
        let name_host = host.clone();
        let interface_name: InterfaceName = Arc::new(move || name_host.interface_name());
        let inbound_filter: Option<Arc<dyn InboundPacketFilter>> = if options.mode == "exit-node" {
            Some(Arc::new(GrantFilter {
                state: grant_state.clone(),
                policy: loaded_grant
                    .as_ref()
                    .map(|grant| Arc::new(grant.policy.clone())),
                local_addresses: vec![options.local_ip.into(), options.local_ip6.into()],
                authenticated_device: peer_record.device_id,
                first_reject_ms: first_reject_ms.clone(),
            }))
        } else {
            None
        };
        let settings = bridge_settings(&options, inbound_filter)?;
        let (updates, mut receiver) = mpsc::unbounded_channel::<BridgeUpdate>();
        let state_dir = options.state_dir.clone();
        let writer = tokio::spawn(async move {
            while let Some(update) = receiver.recv().await {
                match update {
                    BridgeUpdate::Status(status) => {
                        let _ = append_json(&state_dir.join("bridge-status.jsonl"), &status);
                    }
                    BridgeUpdate::Event(event) => {
                        let _ = append_json(&state_dir.join("bridge-events.jsonl"), &event);
                        if let BridgeEvent::BridgeStarted { tun, .. } = &event {
                            if let Some(tun) = tun {
                                let _ = std::fs::write(state_dir.join("tun.name"), tun);
                            }
                        }
                    }
                }
            }
        });

        let shutdown = CancellationToken::new();
        if let Some(grant) = &loaded_grant {
            spawn_grant_poll(
                &options,
                identity.clone(),
                grant,
                grant_state.clone(),
                first_reject_ms.clone(),
                shutdown.clone(),
            );
        }
        let signal = shutdown.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                signal.cancel();
            }
        });
        let hold = shutdown.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(options.hold_seconds)).await;
            hold.cancel();
        });

        let result = run_bridge(
            session,
            monitor,
            host,
            interface_name,
            settings,
            options.network,
            peer_record.device_id,
            identity.device_id(),
            &options.role,
            updates,
            shutdown,
        )
        .await;
        writer.abort();
        result
    }

    fn synthetic_members(
        local_record: DeviceRecord,
        peer_record: DeviceRecord,
        network: NetworkId,
    ) -> MembersResponse {
        let now = now_ms();
        let members = vec![
            MemberInfo {
                device: local_record,
                role: "admin".to_owned(),
                joined_at_ms: now,
            },
            MemberInfo {
                device: peer_record,
                role: "admin".to_owned(),
                joined_at_ms: now,
            },
        ];
        MembersResponse {
            network: NetworkInfo {
                network_id: network,
                name: "isolated-exit-node".to_owned(),
                role: "admin".to_owned(),
                epoch: 1,
                created_at_ms: now,
            },
            members,
            revoked: Vec::new(),
            server_time_ms: now,
            // Standalone harness only; the control-plane E2E passes a real
            // controller and never takes this branch.
            lease_ttl_ms: 300_000,
        }
    }

    fn authorization_monitor(
        client: Arc<ControllerClient>,
        identity: Arc<DeviceIdentity>,
        network: NetworkId,
        initial: MembersResponse,
    ) -> Result<AuthorizationMonitor, MeshError> {
        AuthorizationMonitor::start(
            client,
            network,
            identity.device_id(),
            initial,
            Duration::from_secs(30),
        )
    }

    fn bridge_settings(
        options: &Options,
        inbound_filter: Option<Arc<dyn InboundPacketFilter>>,
    ) -> Result<BridgeSettings, MeshError> {
        let default_v4 = Route {
            destination: "0.0.0.0".parse().unwrap(),
            prefix_len: 0,
        };
        let forwarding = match options.mode.as_str() {
            "peer-only" => ForwardingScope::default(),
            "exit-client" => ForwardingScope {
                peer_destinations: vec![default_v4],
                peer_sources: vec![default_v4],
                ..ForwardingScope::default()
            },
            "exit-node" => ForwardingScope {
                local_destinations: vec![default_v4],
                local_sources: vec![default_v4],
                ..ForwardingScope::default()
            },
            other => {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("unknown mode {other:?}"),
                ))
            }
        };
        Ok(BridgeSettings {
            local_addresses: vec![options.local_ip.into(), options.local_ip6.into()],
            local_tun_addresses: vec![
                TunAddress {
                    address: options.local_ip.into(),
                    prefix_len: 24,
                },
                TunAddress {
                    address: options.local_ip6.into(),
                    prefix_len: 64,
                },
            ],
            peer_addresses: vec![options.peer_ip.into(), options.peer_ip6.into()],
            mtu: options.mtu,
            underlay: "native_udp".to_owned(),
            inbound_filter,
            forwarding,
            dynamic_forwarding: None,
        })
    }

    #[derive(Clone)]
    struct LoadedGrant {
        grant: SignedByController<ExitNodeGrantBody>,
        policy: ExitForwardingPolicy,
    }

    struct GrantState {
        active: bool,
        expires_at_ms: u64,
        revoked: bool,
        reason: String,
    }

    impl From<Option<&LoadedGrant>> for GrantState {
        fn from(grant: Option<&LoadedGrant>) -> Self {
            match grant {
                Some(grant) => Self {
                    active: now_ms() <= grant.grant.expires_at_ms,
                    expires_at_ms: grant.grant.expires_at_ms,
                    revoked: false,
                    reason: String::new(),
                },
                None => Self {
                    active: false,
                    expires_at_ms: 0,
                    revoked: false,
                    reason: "no grant".to_owned(),
                },
            }
        }
    }

    struct GrantFilter {
        state: Arc<RwLock<GrantState>>,
        policy: Option<Arc<ExitForwardingPolicy>>,
        local_addresses: Vec<std::net::IpAddr>,
        authenticated_device: meshvia_connect::identity::DeviceId,
        first_reject_ms: Arc<AtomicU64>,
    }

    impl GrantFilter {
        fn reject(&self) {
            let _ = self.first_reject_ms.compare_exchange(
                0,
                now_ms(),
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
    }

    impl InboundPacketFilter for GrantFilter {
        fn allow(&self, packet: &meshvia_core::packet::ParsedPacket) -> bool {
            // Peer-only traffic to the exit's own overlay address is normal
            // Mesh communication and is not an exit forwarding decision.
            if self.local_addresses.contains(&packet.destination) {
                return true;
            }
            let now = now_ms();
            let state = self
                .state
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !state.active || state.revoked || now > state.expires_at_ms {
                self.reject();
                return false;
            }
            let Some(policy) = &self.policy else {
                self.reject();
                return false;
            };
            match policy.authorize_parsed_from(packet, self.authenticated_device) {
                Ok(_) => true,
                Err(_) => {
                    self.reject();
                    false
                }
            }
        }
    }

    async fn load_grant(
        options: &Options,
        identity: &Arc<DeviceIdentity>,
        peer_record: &DeviceRecord,
    ) -> Result<Option<LoadedGrant>, MeshError> {
        let Some(path) = &options.grant_file else {
            return Ok(None);
        };
        let bytes = std::fs::read(path).map_err(io_error)?;
        let grant: SignedByController<ExitNodeGrantBody> =
            serde_json::from_slice(&bytes).map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("grant {} is invalid: {error}", path.display()),
                )
            })?;
        let public = options.controller_pubkey.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "--controller-pubkey is required with --grant-file",
            )
        })?;
        grant.verify(Some(&public), EXIT_NODE_GRANT_KIND)?;
        if grant.body.network_id != options.network {
            return Err(MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "exit grant belongs to another network",
            ));
        }
        if options.role == "client" {
            if grant.body.grantee_device_id != identity.device_id()
                || grant.body.exit_node_device_id != peer_record.device_id
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidSignature,
                    "exit grant is not bound to this client and exit device",
                ));
            }
        } else if grant.body.exit_node_device_id != identity.device_id()
            || grant.body.grantee_device_id != peer_record.device_id
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "exit grant is not bound to this exit device and consumer",
            ));
        }
        if now_ms() > grant.expires_at_ms {
            return Err(MeshError::with_context(
                ErrorCode::PlatformTimeout,
                "exit grant is already expired",
            ));
        }
        let policy = ExitForwardingPolicy::from_grant(&grant.body).map_err(|error| {
            MeshError::with_context(ErrorCode::InvalidConfiguration, error.to_string())
        })?;
        Ok(Some(LoadedGrant { grant, policy }))
    }

    fn spawn_grant_poll(
        options: &Options,
        identity: Arc<DeviceIdentity>,
        grant: &LoadedGrant,
        state: Arc<RwLock<GrantState>>,
        first_reject_ms: Arc<AtomicU64>,
        shutdown: CancellationToken,
    ) {
        let network = options.network;
        let grant_id = grant.grant.body.grant_id.clone();
        let expires_at_ms = grant.grant.expires_at_ms;
        let state_dir = options.state_dir.clone();
        let finish_state_dir = state_dir.clone();
        let finish_grant_id = grant_id.clone();
        let finish_shutdown = shutdown.clone();
        let poll = Duration::from_millis(options.poll_ms.max(100));
        let controller = options.controller.clone();
        let public = options.controller_pubkey;

        let finish = move |status: &str, reason: &str, first_reject_ms: &Arc<AtomicU64>| {
            {
                let mut state = state
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.active = false;
                state.revoked = status != "expired";
                state.reason = reason.to_owned();
            }
            let at_ms = now_ms();
            let first = first_reject_ms.load(Ordering::SeqCst);
            let record = serde_json::json!({
                "at_ms": at_ms,
                "status": status,
                "reason": reason,
                "grant_id": finish_grant_id,
                "expires_at_ms": expires_at_ms,
                "first_reject_ms": (first != 0).then_some(first),
                "revocation_to_reject_ms": if first != 0 { first.saturating_sub(at_ms) } else { 0 },
            });
            let _ = std::fs::write(
                finish_state_dir.join("revoked.at"),
                serde_json::to_vec(&record).unwrap_or_default(),
            );
            finish_shutdown.cancel();
        };

        tokio::spawn(async move {
            let Some(controller) = controller else {
                let wait = expires_at_ms.saturating_sub(now_ms());
                tokio::select! {
                    _ = shutdown.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_millis(wait.max(1))) => {
                        finish("expired", "local TTL elapsed without a controller", &first_reject_ms);
                    }
                }
                return;
            };
            let client = match ControllerClient::new(
                controller,
                identity,
                Some(public.expect("controller public key was required")),
            ) {
                Ok(client) => client,
                Err(error) => {
                    eprintln!("controller client failed: {error}");
                    finish(
                        "unreachable",
                        "controller client could not start",
                        &first_reject_ms,
                    );
                    return;
                }
            };
            let exit = ExitNodeControlClient::new(
                &client,
                public.expect("controller public key was required"),
            );
            let mut unreachable_written = false;
            loop {
                if shutdown.is_cancelled() {
                    return;
                }
                if now_ms() > expires_at_ms {
                    finish("expired", "grant TTL elapsed", &first_reject_ms);
                    return;
                }
                match exit.status(network).await {
                    Ok(status) => {
                        let current = status.grants.iter().find(|view| view.grant_id == grant_id);
                        match current.map(|view| view.status) {
                            Some(ExitGrantStatus::Active) => {}
                            Some(ExitGrantStatus::Revoked) => {
                                let reason = current
                                    .and_then(|view| view.reason.clone())
                                    .unwrap_or_else(|| "controller revoked".to_owned());
                                finish("revoked", &reason, &first_reject_ms);
                                return;
                            }
                            Some(ExitGrantStatus::Expired) => {
                                finish("expired", "controller reports expiry", &first_reject_ms);
                                return;
                            }
                            Some(ExitGrantStatus::Withdrawn) => {
                                finish(
                                    "withdrawn",
                                    "exit advertisement was withdrawn",
                                    &first_reject_ms,
                                );
                                return;
                            }
                            None => {
                                finish("revoked", "grant is no longer visible", &first_reject_ms);
                                return;
                            }
                        }
                    }
                    Err(error) => {
                        if !unreachable_written {
                            unreachable_written = true;
                            let _ = append_json(
                                &state_dir.join("controller-errors.jsonl"),
                                &serde_json::json!({
                                    "at_ms": now_ms(),
                                    "error": error.code.name(),
                                    "grant_id": grant_id,
                                }),
                            );
                        }
                        if now_ms() > expires_at_ms {
                            finish(
                                "expired",
                                "grant TTL elapsed while controller was unreachable",
                                &first_reject_ms,
                            );
                            return;
                        }
                    }
                }
                tokio::select! {
                    _ = shutdown.cancelled() => return,
                    _ = tokio::time::sleep(poll) => {}
                }
            }
        });
    }

    fn parse_options() -> Result<Options, MeshError> {
        let mut flags = HashMap::new();
        let mut arguments = std::env::args().skip(1);
        while let Some(argument) = arguments.next() {
            let value = arguments.next().ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("{argument} requires a value"),
                )
            })?;
            flags.insert(argument, value);
        }
        let required = |name: &str| -> Result<String, MeshError> {
            flags.get(name).cloned().ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, format!("missing {name}"))
            })
        };
        let role = required("--role")?;
        if role != "client" && role != "exit" {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "--role must be client or exit",
            ));
        }
        let mode = required("--mode")?;
        let parse = |name: &str| -> Result<std::net::Ipv4Addr, MeshError> {
            required(name)?.parse().map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("{name} must be an IPv4 address"),
                )
            })
        };
        let parse6 = |name: &str| -> Result<std::net::Ipv6Addr, MeshError> {
            required(name)?.parse().map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("{name} must be an IPv6 address"),
                )
            })
        };
        let network = NetworkId::from_hex(&required("--network")?).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidNetworkId, "invalid --network")
        })?;
        let session = SessionId::parse(&required("--session")?)?;
        let controller_pubkey = flags
            .get("--controller-pubkey")
            .map(|value| {
                let bytes = hex::decode(value).map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "--controller-pubkey must be hex",
                    )
                })?;
                bytes.try_into().map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "--controller-pubkey must be 32 bytes",
                    )
                })
            })
            .transpose()?;
        Ok(Options {
            role,
            state_dir: PathBuf::from(required("--state-dir")?),
            network,
            session,
            token: required("--token")?,
            local_ip: parse("--local-ip")?,
            peer_ip: parse("--peer-ip")?,
            local_ip6: parse6("--local-ip6")?,
            peer_ip6: parse6("--peer-ip6")?,
            local_udp: required("--local-udp")?.parse().map_err(|_| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "invalid --local-udp")
            })?,
            peer_udp: required("--peer-udp")?.parse().map_err(|_| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "invalid --peer-udp")
            })?,
            hold_seconds: required("--hold")?.parse().map_err(|_| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "invalid --hold")
            })?,
            mode,
            mtu: flags
                .get("--mtu")
                .map(|value| value.parse())
                .transpose()
                .map_err(|_| {
                    MeshError::with_context(ErrorCode::InvalidConfiguration, "invalid --mtu")
                })?
                .unwrap_or(1280),
            identity_dir: flags.get("--identity-dir").map(PathBuf::from),
            profile: flags
                .get("--profile")
                .cloned()
                .unwrap_or_else(|| "default".to_owned()),
            grant_file: flags.get("--grant-file").map(PathBuf::from),
            controller: flags.get("--controller").cloned(),
            controller_pubkey,
            poll_ms: flags
                .get("--poll-ms")
                .map(|value| value.parse())
                .transpose()
                .map_err(|_| {
                    MeshError::with_context(ErrorCode::InvalidConfiguration, "invalid --poll-ms")
                })?
                .unwrap_or(500),
        })
    }

    async fn wait_for_record(path: &Path, timeout: Duration) -> Result<DeviceRecord, MeshError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Ok(bytes) = std::fs::read(path) {
                if let Ok(record) = serde_json::from_slice::<DeviceRecord>(&bytes) {
                    return Ok(record);
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformTimeout,
                    format!("peer record {} did not appear", path.display()),
                ));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn write_status(directory: &Path, name: &str, value: &str) -> Result<(), MeshError> {
        std::fs::write(directory.join(name), value).map_err(io_error)
    }

    fn append_json<T: serde::Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        let mut line = serde_json::to_vec(value).unwrap_or_default();
        line.push(b'\n');
        std::io::Write::write_all(&mut file, &line)
    }

    fn io_error(error: std::io::Error) -> MeshError {
        MeshError::with_context(ErrorCode::PlatformIo, error.to_string())
    }
}
