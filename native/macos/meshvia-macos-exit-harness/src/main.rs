//! Isolated macOS Exit Node data-plane harness.
//!
//! This is a test tool, not the product host. It establishes a real MeshVia
//! Noise session over the real Direct/UDP transport, opens a real utun through
//! the privileged helper, asks the helper to activate a controller-signed exit
//! grant (IPv4 forwarding + PF NAT + physical `route-to`), and bridges real IP
//! packets. All authorization is verified by the helper and by the bridge's
//! grant filter; nothing here simulates a successful forward.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("the macOS exit-node harness only runs on macOS");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(macos::run());
}

#[cfg(target_os = "macos")]
mod macos {
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, RwLock};
    use std::time::Duration;

    use async_trait::async_trait;
    use meshvia_connect::candidates::Candidate;
    use meshvia_connect::connection::{
        bind_udp_port_on, establish, ConnectionConfig, RelayTransportPreference, Role,
        TransportPolicy,
    };
    use meshvia_connect::control::{
        ControllerClient, ControllerRelayTicketSource, MemberInfo, MembersResponse, NetworkInfo,
    };
    use meshvia_connect::identity::{
        load_identity, DeviceIdentity, DeviceRecord, FileIdentityStore,
    };
    use meshvia_connect::wire::{now_ms, SessionId, SignedByController};
    use meshvia_core::ForwardingScope;
    use meshvia_gateway::exit_control::{ExitGrantStatus, ExitNodeControlClient};
    use meshvia_gateway::exit_node::{
        ExitForwardingPolicy, ExitNodeGrantBody, EXIT_NODE_GRANT_KIND,
    };
    use meshvia_gateway::exit_platform::{
        ExitActivateRequest, ExitRenewRequest, ExitRole, ExitStatusView, EXIT_PLATFORM_IPC_VERSION,
    };
    use meshvia_platform::utun_frame::{write_frame, FrameReader, MAX_FRAME_LEN};
    use meshvia_platform::{
        Capabilities, NetworkChangeMonitor, NetworkHost, PlatformLease, PlatformResult, Route,
        SecretKey, SecretStore, SecretValue, SocketFactory, TokioSocketFactory, TunAddress,
        TunConfig, TunDevice, TunnelSettingsLease, VpnPermissionStatus,
    };
    use meshvia_session::authorization::AuthorizationMonitor;
    use meshvia_session::bridge::{
        run_bridge, BridgeEvent, BridgeSettings, BridgeUpdate, InboundPacketFilter, InterfaceName,
    };
    use meshvia_types::{ErrorCode, MeshError, NetworkId, PlatformKind};
    use serde::Deserialize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixStream;
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    const MAX_HELPER_REPLY: usize = 256 * 1024;

    struct Options {
        role: String,
        state_dir: PathBuf,
        network: NetworkId,
        session: SessionId,
        token: String,
        local_ip: Ipv4Addr,
        peer_ip: Ipv4Addr,
        local_ip6: Ipv6Addr,
        peer_ip6: Ipv6Addr,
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
        helper_socket: PathBuf,
        egress_interface: Option<String>,
        /// Install an explicit host route to the peer overlay through this
        /// UTUN. Required when the peer is on another host; the single-host
        /// E2E deliberately leaves it off because the peer address is local.
        install_peer_route: bool,
        /// Establish the peer connection through the controller-signed WSS
        /// relay ticket instead of a direct UDP candidate. Required for the
        /// dual-Mac test over a public VPS; the direct path is not attempted.
        relay_only: bool,
        /// Automatically renew the controller grant before it expires.
        renew_auto: bool,
        /// Explicit renewal cadence. `None` derives it from the grant TTL.
        renew_interval_ms: Option<u64>,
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
        if options.relay_only && options.controller.is_none() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "--relay-only requires --controller",
            ));
        }

        let (socket, local_candidates) = bind_udp_port_on(None, options.local_udp.port()).await?;
        let role = if options.role == "client" {
            Role::Initiator
        } else {
            Role::Responder
        };
        let (connection_session, connection_token, peer_candidates, relay_ticket) =
            if options.relay_only {
                let client = authorization_client.clone();
                if role == Role::Initiator {
                    let offer = client
                        .offer_connection(
                            options.network,
                            peer_record.device_id,
                            local_candidates.clone(),
                        )
                        .await?;
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
                    let status = loop {
                        if tokio::time::Instant::now() >= deadline {
                            return Err(MeshError::with_context(
                                ErrorCode::ConnectionTimeout,
                                "peer did not accept the connection offer",
                            ));
                        }
                        let status = client
                            .offer_status(options.network, offer.session_id)
                            .await?;
                        if status.accepted {
                            break status;
                        }
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    };
                    let ticket = client
                        .relay_ticket(options.network, offer.session_id)
                        .await?;
                    (
                        offer.session_id,
                        offer.token,
                        status.peer_candidates,
                        Some(ticket.ticket),
                    )
                } else {
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
                    let offer = loop {
                        if tokio::time::Instant::now() >= deadline {
                            return Err(MeshError::with_context(
                                ErrorCode::ConnectionTimeout,
                                "no connection offer arrived",
                            ));
                        }
                        let pending = client.pending_offers(options.network).await?;
                        if let Some(offer) = pending
                            .offers
                            .into_iter()
                            .find(|offer| offer.initiator == peer_record.device_id)
                        {
                            break offer;
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    };
                    client
                        .accept_offer(options.network, offer.session_id, local_candidates.clone())
                        .await?;
                    let ticket = client
                        .relay_ticket(options.network, offer.session_id)
                        .await?;
                    (
                        offer.session_id,
                        offer.token,
                        offer.candidates,
                        Some(ticket.ticket),
                    )
                }
            } else {
                (
                    options.session,
                    options.token.clone(),
                    vec![Candidate::host(options.peer_udp, "isolated-e2e", 100)],
                    None,
                )
            };
        let mut config = ConnectionConfig::new(
            role,
            identity.clone(),
            peer_record.clone(),
            options.network,
            connection_session,
            connection_token,
            socket,
        );
        config.peer_candidates = peer_candidates;
        config.local_candidates = local_candidates;
        if options.relay_only {
            config.relay_transport = RelayTransportPreference::Wss;
            config.transport_policy = TransportPolicy::WssOnly;
            config.relay_ticket = relay_ticket;
            config.relay_ticket_source = Some(Arc::new(ControllerRelayTicketSource::new(
                authorization_client.clone(),
            )));
        } else {
            config.relay_transport = RelayTransportPreference::Udp;
            config.transport_policy = TransportPolicy::DirectOnly;
        }
        config.direct_timeout = Duration::from_secs(15);
        config.relay_timeout = Duration::from_secs(5);
        config.overall_timeout = Duration::from_secs(30);
        config.wss_grace = Duration::from_millis(0);
        let session = establish(config).await?;
        write_status(
            &options.state_dir,
            &format!("{}-session", options.role),
            "established",
        )?;

        let monitor = authorization_monitor(
            authorization_client,
            identity.clone(),
            options.network,
            initial_members,
        )?;

        let helper = HelperClient::new(options.helper_socket.clone());
        let settings = bridge_settings(&options, loaded_grant.as_ref());
        // Open the real utun before activating exit resources so the helper
        // binds PF/NAT to this exact interface. The runtime will call
        // open_tun again; `PreopenedHost` hands it this already-open device.
        let tun_config = tun_config(&options, &settings)?;
        let (tun, ifname) = helper.open_tun(&tun_config).await?;
        write_status(
            &options.state_dir,
            &format!("{}-tun", options.role),
            &ifname,
        )?;
        let active_exit: Arc<tokio::sync::Mutex<Option<ActiveExit>>> =
            Arc::new(tokio::sync::Mutex::new(None));
        let mut exit_role = None;
        if let Some(grant) = &loaded_grant {
            match options.mode.as_str() {
                "exit-node" => {
                    let request = exit_request(
                        &options,
                        ExitRole::Provider,
                        grant,
                        &identity,
                        &peer_record,
                        &ifname,
                    );
                    let activation = helper.exit_activate(&request).await?;
                    write_status(
                        &options.state_dir,
                        &format!("{}-exit", options.role),
                        &serde_json::to_string(&activation.status).unwrap_or_default(),
                    )?;
                    *active_exit.lock().await = Some(activation);
                    exit_role = Some(ExitRole::Provider);
                }
                "exit-client" => {
                    let request = exit_request(
                        &options,
                        ExitRole::Consumer,
                        grant,
                        &identity,
                        &peer_record,
                        &ifname,
                    );
                    let activation = helper.exit_activate(&request).await?;
                    write_status(
                        &options.state_dir,
                        &format!("{}-exit", options.role),
                        &serde_json::to_string(&activation.status).unwrap_or_default(),
                    )?;
                    *active_exit.lock().await = Some(activation);
                    exit_role = Some(ExitRole::Consumer);
                }
                _ => {}
            }
        }

        let host: Arc<dyn NetworkHost> = Arc::new(PreopenedHost {
            tun: tokio::sync::Mutex::new(Some(tun)),
        });
        let interface_name: InterfaceName = {
            let name = ifname.clone();
            Arc::new(move || Some(name.clone()))
        };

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

        let settings = BridgeSettings {
            inbound_filter,
            ..settings
        };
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
                        if let BridgeEvent::BridgeStarted { tun: Some(tun), .. } = &event {
                            let _ = std::fs::write(state_dir.join("tun.name"), tun);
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
                RenewalControl {
                    active_exit: active_exit.clone(),
                    role: exit_role,
                    tunnel_ifname: ifname.clone(),
                },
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
        // Dropping the activation closes the control socket, which makes the
        // helper release forwarding/PF/routes even if the bridge failed.
        active_exit.lock().await.take();
        writer.abort();
        result
    }

    fn exit_request(
        options: &Options,
        role: ExitRole,
        grant: &LoadedGrant,
        identity: &Arc<DeviceIdentity>,
        peer_record: &DeviceRecord,
        ifname: &str,
    ) -> ExitActivateRequest {
        let (exit_node_device_id, consumer_device_id) = match role {
            ExitRole::Provider => (identity.device_id(), peer_record.device_id),
            ExitRole::Consumer => (peer_record.device_id, identity.device_id()),
        };
        ExitActivateRequest {
            version: EXIT_PLATFORM_IPC_VERSION,
            role,
            grant: serde_json::to_string(&grant.grant).unwrap_or_default(),
            network_id: options.network.to_hex(),
            exit_node_device_id: exit_node_device_id.to_hex(),
            consumer_device_id: consumer_device_id.to_hex(),
            tunnel_ifname: ifname.to_owned(),
            egress_interface: options.egress_interface.clone(),
            routes: Vec::new(),
            full_tunnel: false,
            exclude_routes: Vec::new(),
            block_ipv6: false,
        }
    }

    fn tun_config(options: &Options, settings: &BridgeSettings) -> Result<TunConfig, MeshError> {
        // Single-machine E2E: the peer's overlay addresses belong to the other
        // harness's local utun, so installing them as routes here would hit
        // the kernel's local-address route on lo0. Dual-host runs opt in with
        // --install-peer-route so return traffic from the physical egress is
        // routed back through this UTUN instead of the default gateway.
        let mut routes: Vec<Route> = Vec::new();
        if options.install_peer_route {
            routes.push(Route {
                destination: options.peer_ip.into(),
                prefix_len: 32,
            });
        }
        let config = TunConfig {
            instance_id: meshvia_types::InstanceId::new(format!("macos-exit-{}", options.role))
                .map_err(|error| {
                    MeshError::with_context(ErrorCode::InvalidConfiguration, error.to_string())
                })?,
            network_id: options.network,
            display_name: format!("macOS exit harness {}", options.role),
            addresses: vec![
                TunAddress {
                    address: options.local_ip.into(),
                    prefix_len: 24,
                },
                TunAddress {
                    address: options.local_ip6.into(),
                    prefix_len: 64,
                },
            ],
            mtu: settings.mtu as u16,
            routes,
            dns_servers: Vec::new(),
            split_tunnel: true,
        };
        config.validate()?;
        Ok(config)
    }

    struct PreopenedHost {
        tun: tokio::sync::Mutex<Option<HelperTun>>,
    }

    #[async_trait]
    impl NetworkHost for PreopenedHost {
        fn platform(&self) -> PlatformKind {
            PlatformKind::MacOs
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities {
                tun: true,
                ipv4: true,
                ipv6: true,
                route_configuration: true,
                system_dns: false,
                secure_key_storage: false,
                network_change_events: false,
                socket_protection: false,
            }
        }

        fn permission_status(&self) -> VpnPermissionStatus {
            VpnPermissionStatus::Authorized
        }

        async fn open_tun(&self, _config: &TunConfig) -> PlatformResult<Box<dyn TunDevice>> {
            let tun = self.tun.lock().await.take().ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::AlreadyRunning,
                    "the preopened harness tunnel was already handed to the runtime",
                )
            })?;
            Ok(Box::new(tun))
        }

        async fn apply_routes(&self, _routes: &[Route]) -> PlatformResult<Box<dyn PlatformLease>> {
            // The helper installed exactly these peer host routes when the
            // tunnel opened; a second installation here would duplicate them.
            Ok(Box::new(TunnelSettingsLease))
        }

        async fn apply_dns(&self, servers: &[IpAddr]) -> PlatformResult<Box<dyn PlatformLease>> {
            if servers.is_empty() {
                return Ok(Box::new(TunnelSettingsLease));
            }
            Err(MeshError::with_context(
                ErrorCode::SystemDnsUnsupported,
                "the macOS exit harness never changes system DNS",
            ))
        }

        fn network_changes(&self) -> Option<Box<dyn NetworkChangeMonitor>> {
            None
        }

        fn sockets(&self) -> Arc<dyn SocketFactory> {
            Arc::new(TokioSocketFactory::new(None))
        }

        fn secrets(&self) -> Arc<dyn SecretStore> {
            Arc::new(UnusedSecretStore)
        }
    }

    struct UnusedSecretStore;

    #[async_trait]
    impl SecretStore for UnusedSecretStore {
        async fn get(&self, _key: &SecretKey) -> PlatformResult<Option<SecretValue>> {
            Ok(None)
        }

        async fn set(&self, _key: &SecretKey, _value: SecretValue) -> PlatformResult<()> {
            Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "the harness does not expose a secret store",
            ))
        }

        async fn delete(&self, _key: &SecretKey) -> PlatformResult<bool> {
            Ok(false)
        }
    }

    struct HelperTun {
        reader: FrameReader<tokio::net::unix::OwnedReadHalf>,
        writer: tokio::net::unix::OwnedWriteHalf,
        mtu: usize,
        closed: bool,
    }

    #[async_trait]
    impl TunDevice for HelperTun {
        fn mtu(&self) -> usize {
            self.mtu
        }

        async fn read_packet(&mut self, buffer: &mut [u8]) -> PlatformResult<usize> {
            let Some(frame) = self.reader.read_frame().await? else {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformClosed,
                    "helper closed the tunnel",
                ));
            };
            if frame.len() > buffer.len() {
                return Err(MeshError::new(ErrorCode::PacketTooLong));
            }
            buffer[..frame.len()].copy_from_slice(frame);
            Ok(frame.len())
        }

        async fn write_packet(&mut self, packet: &[u8]) -> PlatformResult<()> {
            write_frame(&mut self.writer, packet).await
        }

        async fn close(&mut self) -> PlatformResult<()> {
            if !self.closed {
                self.closed = true;
                let _ = self.writer.shutdown().await;
            }
            Ok(())
        }
    }

    #[derive(Clone)]
    struct HelperClient {
        socket: PathBuf,
    }

    impl HelperClient {
        fn new(socket: PathBuf) -> Self {
            Self { socket }
        }

        async fn open_tun(&self, config: &TunConfig) -> Result<(HelperTun, String), MeshError> {
            let mut stream = self.connect().await?;
            let payload = serde_json::json!({ "op": "open", "config": config });
            write_line(&mut stream, &payload).await?;
            let reply = read_reply(&mut stream).await?;
            if !reply.ok {
                return Err(reply
                    .error
                    .unwrap_or_else(|| MeshError::new(ErrorCode::TunOpenFailed)));
            }
            let ifname = reply
                .ifname
                .ok_or_else(|| MeshError::new(ErrorCode::InvalidFrame))?;
            let (reader, writer) = stream.into_split();
            Ok((
                HelperTun {
                    reader: FrameReader::new(reader, MAX_FRAME_LEN),
                    writer,
                    mtu: usize::from(config.mtu),
                    closed: false,
                },
                ifname,
            ))
        }

        async fn exit_activate(
            &self,
            request: &ExitActivateRequest,
        ) -> Result<ActiveExit, MeshError> {
            let mut stream = self.connect().await?;
            let payload = serde_json::json!({ "op": "exit_activate", "request": request });
            write_line(&mut stream, &payload).await?;
            let reply = read_reply(&mut stream).await?;
            if !reply.ok {
                return Err(reply
                    .error
                    .unwrap_or_else(|| MeshError::new(ErrorCode::PlatformUnsupported)));
            }
            let status = reply.exit_status.ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidFrame,
                    "activation succeeded without a status",
                )
            })?;
            Ok(ActiveExit { stream, status })
        }

        async fn connect(&self) -> Result<UnixStream, MeshError> {
            UnixStream::connect(&self.socket).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::NativeHostUnavailable,
                    format!(
                        "connecting to {} failed: {error}; install the MeshVia helper",
                        self.socket.display()
                    ),
                )
            })
        }
    }

    struct ActiveExit {
        stream: UnixStream,
        status: ExitStatusView,
    }

    impl ActiveExit {
        /// Send a renewal on the activation connection. The helper verifies
        /// the grant itself and extends its expiry deadline only on success.
        async fn renew(&mut self, request: &ExitRenewRequest) -> Result<ExitStatusView, MeshError> {
            let payload = serde_json::json!({ "op": "exit_renew", "request": request });
            write_line(&mut self.stream, &payload).await?;
            let reply = read_reply(&mut self.stream).await?;
            if !reply.ok {
                return Err(reply
                    .error
                    .unwrap_or_else(|| MeshError::new(ErrorCode::PlatformUnsupported)));
            }
            let status = reply.exit_status.ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidFrame,
                    "renewal succeeded without a status",
                )
            })?;
            self.status = status.clone();
            Ok(status)
        }
    }

    #[derive(Deserialize)]
    struct HelperReply {
        ok: bool,
        #[serde(default)]
        error: Option<MeshError>,
        #[serde(default)]
        ifname: Option<String>,
        #[serde(default)]
        exit_status: Option<ExitStatusView>,
    }

    async fn write_line(
        stream: &mut UnixStream,
        payload: &serde_json::Value,
    ) -> Result<(), MeshError> {
        let mut line = serde_json::to_vec(payload).map_err(|error| {
            MeshError::with_context(ErrorCode::InternalError, error.to_string())
        })?;
        line.push(b'\n');
        stream
            .write_all(&line)
            .await
            .map_err(|error| MeshError::with_context(ErrorCode::PlatformIo, error.to_string()))
    }

    async fn read_reply(stream: &mut UnixStream) -> Result<HelperReply, MeshError> {
        let mut buffer = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            let count = stream.read(&mut byte).await.map_err(|error| {
                MeshError::with_context(ErrorCode::PlatformIo, error.to_string())
            })?;
            if count == 0 {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformClosed,
                    "helper closed before replying",
                ));
            }
            if byte[0] == b'\n' {
                break;
            }
            buffer.push(byte[0]);
            if buffer.len() > MAX_HELPER_REPLY {
                return Err(MeshError::new(ErrorCode::FrameTooLarge));
            }
        }
        serde_json::from_slice(&buffer)
            .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))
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

    fn bridge_settings(options: &Options, grant: Option<&LoadedGrant>) -> BridgeSettings {
        let default_v4 = Route {
            destination: "0.0.0.0".parse().unwrap(),
            prefix_len: 0,
        };
        let forwarding = match options.mode.as_str() {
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
            _ => ForwardingScope::default(),
        };
        let _ = grant;
        BridgeSettings {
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
            inbound_filter: None,
            forwarding,
            dynamic_forwarding: None,
        }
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
        grant_generation: u64,
    }

    impl From<Option<&LoadedGrant>> for GrantState {
        fn from(grant: Option<&LoadedGrant>) -> Self {
            match grant {
                Some(grant) => Self {
                    active: now_ms() <= grant.grant.expires_at_ms,
                    expires_at_ms: grant.grant.expires_at_ms,
                    revoked: false,
                    reason: String::new(),
                    grant_generation: grant.grant.body.grant_generation,
                },
                None => Self {
                    active: false,
                    expires_at_ms: 0,
                    revoked: false,
                    reason: "no grant".to_owned(),
                    grant_generation: 0,
                },
            }
        }
    }

    struct GrantFilter {
        state: Arc<RwLock<GrantState>>,
        policy: Option<Arc<ExitForwardingPolicy>>,
        local_addresses: Vec<IpAddr>,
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

    struct RenewalControl {
        active_exit: Arc<tokio::sync::Mutex<Option<ActiveExit>>>,
        role: Option<ExitRole>,
        tunnel_ifname: String,
    }

    fn spawn_grant_poll(
        options: &Options,
        identity: Arc<DeviceIdentity>,
        grant: &LoadedGrant,
        state: Arc<RwLock<GrantState>>,
        first_reject_ms: Arc<AtomicU64>,
        renewal: RenewalControl,
        shutdown: CancellationToken,
    ) {
        let RenewalControl {
            active_exit,
            role,
            tunnel_ifname,
        } = renewal;
        let role_name = options.role.clone();
        let network = options.network;
        let grant_id = grant.grant.body.grant_id.clone();
        let initial_body = grant.grant.body.clone();
        let initial_expires_at_ms = grant.grant.expires_at_ms;
        let state_dir = options.state_dir.clone();
        let renewal_log = state_dir.join(format!("renewals-{role_name}.jsonl"));
        let finish_state_dir = state_dir.clone();
        let finish_grant_id = grant_id.clone();
        let finish_shutdown = shutdown.clone();
        let poll = Duration::from_millis(options.poll_ms.max(100));
        let controller = options.controller.clone();
        let public = options.controller_pubkey;
        let renew_enabled = options.renew_auto && role.is_some();
        let renew_interval_ms = options.renew_interval_ms.unwrap_or_else(|| {
            grant
                .grant
                .expires_at_ms
                .saturating_sub(grant.grant.issued_at_ms)
                .saturating_div(3)
                .clamp(1_000, 60_000)
        });
        // The finish closure owns one clone; the polling task owns the other.
        let poll_state = state.clone();

        let finish = move |status: &str, reason: &str, first_reject_ms: &Arc<AtomicU64>| {
            let expires_at_ms = {
                let mut state = state
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.active = false;
                state.revoked = status != "expired";
                state.reason = reason.to_owned();
                state.expires_at_ms
            };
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
            let state = poll_state;
            let Some(controller) = controller else {
                let wait = initial_expires_at_ms.saturating_sub(now_ms());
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
            let mut next_renew_at_ms = now_ms().saturating_add(renew_interval_ms);
            let mut renew_backoff_ms = renew_interval_ms;
            loop {
                if shutdown.is_cancelled() {
                    return;
                }
                let (active, expires_at_ms, grant_generation) = {
                    let state = state
                        .read()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    (state.active, state.expires_at_ms, state.grant_generation)
                };
                if !active {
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
                let now = now_ms();
                if renew_enabled && now >= next_renew_at_ms {
                    let still_valid = {
                        let state = state
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.active && !state.revoked && now <= state.expires_at_ms
                    };
                    if !still_valid {
                        return;
                    }
                    match exit.renew(network, &grant_id, grant_generation).await {
                        Ok(response) => {
                            let new_grant = response.grant;
                            if new_grant.body.grant_generation <= grant_generation
                                || !same_grant_binding(&initial_body, &new_grant.body)
                            {
                                let record = serde_json::json!({
                                    "at_ms": now_ms(),
                                    "grant_id": grant_id,
                                    "requested_generation": grant_generation,
                                    "grant_generation": new_grant.body.grant_generation,
                                    "result": "rejected_binding",
                                });
                                let _ = append_json(&renewal_log, &record);
                                renew_backoff_ms = (renew_backoff_ms.saturating_mul(2)).min(30_000);
                                next_renew_at_ms = now_ms().saturating_add(renew_backoff_ms);
                            } else {
                                // A revocation observed while the renewal was in
                                // flight must win: never apply a late response to
                                // an authorization the harness has already seen
                                // withdrawn.
                                let still_valid = {
                                    let state = state
                                        .read()
                                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                                    state.active
                                        && !state.revoked
                                        && now_ms() <= state.expires_at_ms
                                };
                                if !still_valid {
                                    let record = serde_json::json!({
                                        "at_ms": now_ms(),
                                        "grant_id": grant_id,
                                        "grant_generation": new_grant.body.grant_generation,
                                        "result": "discarded_after_revocation",
                                    });
                                    let _ = append_json(&renewal_log, &record);
                                    return;
                                }
                                let request = ExitRenewRequest {
                                    version: EXIT_PLATFORM_IPC_VERSION,
                                    role: role.expect("renewal requires a role"),
                                    grant: serde_json::to_string(&new_grant).unwrap_or_default(),
                                    network_id: network.to_hex(),
                                    exit_node_device_id: new_grant
                                        .body
                                        .exit_node_device_id
                                        .to_hex(),
                                    consumer_device_id: new_grant.body.grantee_device_id.to_hex(),
                                    tunnel_ifname: tunnel_ifname.clone(),
                                };
                                let applied = {
                                    let mut guard = active_exit.lock().await;
                                    match guard.as_mut() {
                                        Some(active) => active.renew(&request).await,
                                        None => Err(MeshError::with_context(
                                            ErrorCode::NotRunning,
                                            "no active exit activation to renew",
                                        )),
                                    }
                                };
                                match applied {
                                    Ok(status) => {
                                        let apply_now = now_ms();
                                        let discard = {
                                            let state = state
                                                .read()
                                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                                            state.revoked
                                                || !state.active
                                                || apply_now > state.expires_at_ms
                                        };
                                        if discard {
                                            let record = serde_json::json!({
                                                "at_ms": apply_now,
                                                "grant_id": grant_id,
                                                "grant_generation": status.grant_generation,
                                                "result": "discarded_after_revocation",
                                            });
                                            let _ = append_json(&renewal_log, &record);
                                            // Close the activation so the helper
                                            // reclaims resources immediately.
                                            active_exit.lock().await.take();
                                            return;
                                        }
                                        let expires_at_ms = {
                                            let mut state = state
                                                .write()
                                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                                            state.grant_generation = status.grant_generation;
                                            state.expires_at_ms = status.expires_at_ms;
                                            state.expires_at_ms
                                        };
                                        let record = serde_json::json!({
                                            "at_ms": apply_now,
                                            "grant_id": grant_id,
                                            "grant_generation": status.grant_generation,
                                            "expires_at_ms": expires_at_ms,
                                            "server_time_ms": response.server_time_ms,
                                            "result": "renewed",
                                        });
                                        let _ = append_json(&renewal_log, &record);
                                        let _ = std::fs::write(
                                            state_dir.join("renewed.at"),
                                            serde_json::to_vec(&record).unwrap_or_default(),
                                        );
                                        next_renew_at_ms =
                                            apply_now.saturating_add(renew_interval_ms);
                                        renew_backoff_ms = renew_interval_ms;
                                    }
                                    Err(error) => {
                                        let record = serde_json::json!({
                                            "at_ms": now_ms(),
                                            "grant_id": grant_id,
                                            "grant_generation": new_grant.body.grant_generation,
                                            "error": error.code.name(),
                                            "result": "helper_rejected",
                                        });
                                        let _ = append_json(&renewal_log, &record);
                                        renew_backoff_ms =
                                            (renew_backoff_ms.saturating_mul(2)).min(30_000);
                                        next_renew_at_ms =
                                            now_ms().saturating_add(renew_backoff_ms);
                                    }
                                }
                            }
                        }
                        Err(error) => {
                            let record = serde_json::json!({
                                "at_ms": now_ms(),
                                "grant_id": grant_id,
                                "requested_generation": grant_generation,
                                "error": error.code.name(),
                                "result": "controller_error",
                            });
                            let _ = append_json(&renewal_log, &record);
                            renew_backoff_ms = (renew_backoff_ms.saturating_mul(2)).min(30_000);
                            next_renew_at_ms = now_ms().saturating_add(renew_backoff_ms);
                        }
                    }
                }
                let now = now_ms();
                let (active, expires_at_ms) = {
                    let state = state
                        .read()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    (state.active, state.expires_at_ms)
                };
                if !active {
                    return;
                }
                let poll_ms = poll.as_millis() as u64;
                let wake = if renew_enabled {
                    next_renew_at_ms.min(now.saturating_add(poll_ms))
                } else {
                    now.saturating_add(poll_ms)
                };
                let sleep_ms = wake
                    .saturating_sub(now)
                    .max(1)
                    .min(expires_at_ms.saturating_sub(now).max(1));
                tokio::select! {
                    _ = shutdown.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_millis(sleep_ms)) => {}
                }
            }
        });
    }

    /// A renewal must be the same authorization with a newer issuance counter;
    /// every field that changes what may be forwarded must stay identical.
    fn same_grant_binding(left: &ExitNodeGrantBody, right: &ExitNodeGrantBody) -> bool {
        left.network_id == right.network_id
            && left.exit_node_device_id == right.exit_node_device_id
            && left.grantee_device_id == right.grantee_device_id
            && left.grant_id == right.grant_id
            && left.application_id == right.application_id
            && left.generation == right.generation
            && left.route_scope == right.route_scope
            && left.egress == right.egress
            && left.dns_servers == right.dns_servers
            && left.consumer_ipv4 == right.consumer_ipv4
            && left.consumer_ipv6 == right.consumer_ipv6
            && left.allow_tcp == right.allow_tcp
            && left.allow_udp == right.allow_udp
            && left.allow_icmp == right.allow_icmp
    }

    fn parse_options() -> Result<Options, MeshError> {
        let mut flags = HashMap::new();
        let mut arguments = std::env::args().skip(1);
        while let Some(argument) = arguments.next() {
            // This is the only valueless flag; treating it as a pair would
            // consume the next flag and misparse the renewal interval.
            if argument == "--renew-auto"
                || argument == "--install-peer-route"
                || argument == "--relay-only"
            {
                flags.insert(argument, "true".to_owned());
                continue;
            }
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
        let parse = |name: &str| -> Result<Ipv4Addr, MeshError> {
            required(name)?.parse().map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("{name} must be an IPv4 address"),
                )
            })
        };
        let parse6 = |name: &str| -> Result<Ipv6Addr, MeshError> {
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
            helper_socket: flags
                .get("--helper-socket")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/var/run/meshvia/utun.sock")),
            egress_interface: flags.get("--egress").cloned(),
            install_peer_route: flags.contains_key("--install-peer-route"),
            relay_only: flags.contains_key("--relay-only"),
            renew_auto: flags.contains_key("--renew-auto"),
            renew_interval_ms: flags
                .get("--renew-interval-ms")
                .map(|value| value.parse())
                .transpose()
                .map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "invalid --renew-interval-ms",
                    )
                })?,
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
