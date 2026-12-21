#![recursion_limit = "256"]
//! MeshVia P1 node CLI and dogfood harness.
//!
//! Identity commands use the macOS Keychain by default. `--store file` is an
//! explicit development/test store (0600, private directory); it is never
//! selected silently and is labeled in status/evidence.

mod p1_bridge;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use meshvia_connect::connection::{
    bind_udp_on, bind_udp_port_on, establish, ConnectionConfig, ConnectionSession, RekeySettings,
    Role, TransportPolicy,
};
use meshvia_connect::control::{
    ControllerCandidatePublisher, ControllerClient, ControllerPeerCandidateSource,
    ControllerRelayTicketSource, JoinRequest,
};
use meshvia_connect::identity::{
    load_identity, load_or_create_identity, FileIdentityStore, IdentityStore,
};
use meshvia_connect::noise::RekeyPolicy;
use meshvia_connect::trust::TrustStore;
use meshvia_connect::wire::now_ms;
use meshvia_session::authorization::{AuthorizationMonitor, AuthorizationStatus};
use meshvia_session::bridge::filter_underlay_candidates;
use meshvia_types::{ErrorCode, MeshError, NetworkId};
use tokio::time::sleep;

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            println!("{}", serde_json::json!({"ok": false, "error": error}));
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), MeshError> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = arguments.first() else {
        usage();
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "missing command",
        ));
    };
    let rest = &arguments[1..];
    if let Some(position) = arguments
        .iter()
        .position(|argument| argument == "--profile")
    {
        let profile = arguments.get(position + 1).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "--profile requires a value",
            )
        })?;
        if !valid_profile(profile) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "profile must be 1..=64 ascii alphanumeric, '-' or '_'",
            ));
        }
    }
    match command.as_str() {
        "identity" => identity_command(rest).await,
        "network" => network_command(rest).await,
        "invite" => invite_command(rest).await,
        "join" => join_command(rest).await,
        "pending" => pending_command(rest).await,
        "approve" => approve_command(rest).await,
        "reject" => reject_command(rest).await,
        "members" => members_command(rest).await,
        "revoke" => revoke_command(rest).await,
        "connect" => connect_command(rest).await,
        "status" => status_command(rest).await,
        "exit" => exit_command(rest).await,
        "stun" => stun_command(rest).await,
        "version" => version_command(),
        "help" | "--help" | "-h" => {
            usage();
            Ok(())
        }
        other => Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("unknown command {other:?}"),
        )),
    }
}

fn valid_profile(profile: &str) -> bool {
    !profile.is_empty()
        && profile.len() <= 64
        && profile
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_".contains(character))
}

fn usage() {
    eprintln!(
        "meshvia-p1-node <command> [options]\n\
         \n\
         Global: --profile NAME --state-dir PATH --store keychain|file\n\
         Controller: --controller URL [--controller-pubkey HEX]\n\
         \n\
         identity init|show|rotate-noise|publish\n\
         identity rotate-noise [--network ID --name NAME]\n\
         identity publish --network ID [--name NAME]\n\
         network create --name NAME\n\
         invite --network ID\n\
         join --invite CODE [--no-wait]\n\
         pending --network ID\n\
         approve --network ID --pending ID\n\
         reject --network ID --pending ID\n\
         members --network ID\n\
         revoke --network ID --device DEVICE_ID\n\
         connect --network ID --peer DEVICE_ID [--wait] [--no-direct] [--data TEXT] [--stun HOST:PORT] [--udp-port PORT] [--underlay-interface NAME] [--hold SECONDS] [--revocation-poll SECONDS] [--rekey-after SECONDS] [--rekey-packets N] [--no-relay] [--relay-transport auto|udp|wss] [--relay-ca PEM] [--transport auto|direct|udp-relay|wss] [--bulk-seconds S [--bulk-mbps N]] [--bulk-receive]\n\
         connect ... --bridge --local-ip ADDR[/PREFIX][,ADDR] --peer-ip ADDR[,ADDR] [--mtu 1280] [--underlay native_udp|wss|test_tcp_bridge]\n\
         status\n\
         exit publish|withdraw|list|get|request|approve|deny|revoke|status [options]\n\
         version\n\
         stun --server HOST:PORT\n"
    );
}

fn version_command() -> Result<(), MeshError> {
    let identity = meshvia_types::BuildIdentity::current(env!("CARGO_PKG_VERSION"));
    println!(
        "{}",
        serde_json::to_string_pretty(&identity).map_err(|error| {
            MeshError::with_context(ErrorCode::InternalError, error.to_string())
        })?
    );
    Ok(())
}

#[derive(Debug, Default, Clone)]
struct Flags {
    values: HashMap<String, String>,
    switches: HashMap<String, bool>,
}

fn parse_flags(arguments: &[String]) -> Flags {
    let mut flags = Flags::default();
    let mut index = 0;
    while index < arguments.len() {
        let argument = &arguments[index];
        if let Some(name) = argument.strip_prefix("--") {
            let value = arguments.get(index + 1);
            if matches!(
                name,
                "wait"
                    | "no-wait"
                    | "no-direct"
                    | "no-relay"
                    | "json"
                    | "help"
                    | "bridge"
                    | "bulk-receive"
                    | "data-plane-ready"
            ) {
                flags.switches.insert(name.to_owned(), true);
            } else if let Some(value) = value {
                flags.values.insert(name.to_owned(), value.clone());
                index += 1;
            } else {
                flags.switches.insert(name.to_owned(), true);
            }
        }
        index += 1;
    }
    flags
}

impl Flags {
    fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    fn required(&self, name: &str) -> Result<&str, MeshError> {
        self.value(name).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("--{name} is required"),
            )
        })
    }

    fn switch(&self, name: &str) -> bool {
        self.switches.get(name).copied().unwrap_or(false)
    }

    fn profile(&self) -> String {
        self.value("profile").unwrap_or("default").to_owned()
    }

    fn state_dir(&self) -> PathBuf {
        self.value("state-dir")
            .map(PathBuf::from)
            .unwrap_or_else(default_state_dir)
    }

    fn store(&self) -> String {
        self.value("store").map(str::to_owned).unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "keychain".to_owned()
            } else {
                "file".to_owned()
            }
        })
    }
}

fn default_state_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library")
        .join("Application Support")
        .join("MeshVia")
        .join("p1")
}

fn ensure_dir(path: &Path) -> Result<(), MeshError> {
    std::fs::create_dir_all(path).map_err(|error| {
        MeshError::with_context(
            ErrorCode::IdentityStoreFailed,
            format!("creating {} failed: {error}", path.display()),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn store_for(flags: &Flags) -> Result<Arc<dyn IdentityStore>, MeshError> {
    let state = flags.state_dir();
    ensure_dir(&state)?;
    match flags.store().as_str() {
        "file" => Ok(Arc::new(FileIdentityStore::new(state.join("identities")))),
        "keychain" => {
            #[cfg(target_os = "macos")]
            {
                Ok(Arc::new(
                    meshvia_connect::identity::KeychainIdentityStore::new(),
                ))
            }
            #[cfg(not(target_os = "macos"))]
            {
                Err(MeshError::with_context(
                    ErrorCode::PlatformUnsupported,
                    "the Keychain identity store is only available on macOS",
                ))
            }
        }
        other => Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("unknown identity store {other:?}"),
        )),
    }
}

fn trust_store(flags: &Flags) -> Result<Arc<TrustStore>, MeshError> {
    let state = flags.state_dir();
    ensure_dir(&state)?;
    Ok(Arc::new(TrustStore::load(
        state.join(format!("{}.trust.json", flags.profile())),
    )?))
}

fn status_path(flags: &Flags) -> PathBuf {
    flags
        .state_dir()
        .join(format!("{}.status.json", flags.profile()))
}

fn bulk_path(flags: &Flags) -> PathBuf {
    flags
        .state_dir()
        .join(format!("{}.bulk.json", flags.profile()))
}

/// Diagnostic-only bulk payload marker. It is carried inside ordinary
/// encrypted `Data` messages, so it adds no wire format and no protocol
/// version. A receiver that was not asked to count bulk traffic echoes it like
/// any other diagnostic payload.
const BULK_MAGIC: &[u8; 8] = b"MVBULK1\0";
const BULK_PAYLOAD_LEN: usize = 1200;

struct BulkState {
    role: &'static str,
    packets: u64,
    bytes: u64,
    highest_sequence: u64,
    initialized: bool,
    lost_packets: u64,
    duplicates: u64,
    started_at_ms: u64,
    updated_at_ms: u64,
}

impl BulkState {
    fn new(role: &'static str, started_at_ms: u64) -> Self {
        Self {
            role,
            packets: 0,
            bytes: 0,
            highest_sequence: 0,
            initialized: false,
            lost_packets: 0,
            duplicates: 0,
            started_at_ms,
            updated_at_ms: now_ms(),
        }
    }

    fn sent(&mut self, bytes: usize) {
        self.packets = self.packets.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes as u64);
        self.updated_at_ms = now_ms();
    }

    fn received(&mut self, sequence: u64, bytes: usize) {
        if !self.initialized {
            self.initialized = true;
            self.highest_sequence = sequence;
        } else if sequence > self.highest_sequence {
            self.lost_packets = self
                .lost_packets
                .saturating_add(sequence.saturating_sub(self.highest_sequence + 1));
            self.highest_sequence = sequence;
        } else {
            self.duplicates = self.duplicates.saturating_add(1);
        }
        self.packets = self.packets.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes as u64);
        self.updated_at_ms = now_ms();
    }

    fn elapsed_ms(&self) -> u64 {
        now_ms().saturating_sub(self.started_at_ms)
    }

    fn mbps(&self) -> f64 {
        let elapsed = self.elapsed_ms();
        if elapsed == 0 {
            return 0.0;
        }
        (self.bytes as f64 * 8.0) / (elapsed as f64 / 1000.0) / 1_000_000.0
    }
}

fn write_bulk(flags: &Flags, state: &BulkState) {
    let value = serde_json::json!({
        "role": state.role,
        "packets": state.packets,
        "bytes": state.bytes,
        "highest_sequence": state.highest_sequence,
        "lost_packets": state.lost_packets,
        "duplicates": state.duplicates,
        "elapsed_ms": state.elapsed_ms(),
        "mbps": state.mbps(),
        "payload_bytes": BULK_PAYLOAD_LEN,
        "updated_at_ms": state.updated_at_ms,
    });
    let path = bulk_path(flags);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(error) = std::fs::write(&path, format!("{value}\n")) {
        eprintln!(
            "writing bulk diagnostics {} failed: {error}",
            path.display()
        );
    }
}

fn bulk_payload(sequence: u64) -> Vec<u8> {
    let mut payload = vec![0u8; BULK_PAYLOAD_LEN];
    payload[..BULK_MAGIC.len()].copy_from_slice(BULK_MAGIC);
    payload[BULK_MAGIC.len()..BULK_MAGIC.len() + 8].copy_from_slice(&sequence.to_be_bytes());
    payload
}

fn parse_bulk_sequence(payload: &[u8]) -> Option<u64> {
    if payload.len() < BULK_MAGIC.len() + 8 || &payload[..BULK_MAGIC.len()] != BULK_MAGIC {
        return None;
    }
    let mut sequence = [0u8; 8];
    sequence.copy_from_slice(&payload[BULK_MAGIC.len()..BULK_MAGIC.len() + 8]);
    Some(u64::from_be_bytes(sequence))
}

fn identity_summary_path(flags: &Flags) -> PathBuf {
    flags
        .state_dir()
        .join(format!("{}.identity.json", flags.profile()))
}

/// Public identity metadata for the Tauri UI. Never contains signing or Noise
/// private keys; the private identity remains in the selected store.
fn write_identity_summary(
    flags: &Flags,
    identity: &meshvia_connect::identity::DeviceIdentity,
) -> Result<(), MeshError> {
    let path = identity_summary_path(flags);
    if let Some(parent) = path.parent() {
        ensure_dir(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "device_id": identity.device_id(),
        "fingerprint": identity.device_id().fingerprint(),
        "identity_public": hex::encode(identity.identity_public()),
        "noise_public": hex::encode(identity.noise_public()),
        "created_at_ms": identity.created_at_ms(),
        "store": flags.store(),
        "profile": flags.profile(),
        "updated_at_ms": now_ms(),
    }))
    .map_err(|error| MeshError::with_context(ErrorCode::InternalError, error.to_string()))?;
    std::fs::write(&temporary, bytes).map_err(|error| {
        MeshError::with_context(
            ErrorCode::IdentityStoreFailed,
            format!("writing identity summary failed: {error}"),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&temporary, &path).map_err(|error| {
        MeshError::with_context(
            ErrorCode::IdentityStoreFailed,
            format!("renaming identity summary failed: {error}"),
        )
    })
}

fn write_status(flags: &Flags, value: serde_json::Value) -> Result<(), MeshError> {
    let path = status_path(flags);
    if let Some(parent) = path.parent() {
        ensure_dir(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(&value)
        .map_err(|error| MeshError::with_context(ErrorCode::InternalError, error.to_string()))?;
    std::fs::write(&temporary, bytes).map_err(|error| {
        MeshError::with_context(
            ErrorCode::IdentityStoreFailed,
            format!("writing status failed: {error}"),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&temporary, &path).map_err(|error| {
        MeshError::with_context(
            ErrorCode::IdentityStoreFailed,
            format!("renaming status failed: {error}"),
        )
    })
}

fn print_json(value: serde_json::Value) {
    println!("{value}");
    // Redirected stdout is block-buffered. Diagnostics may be killed by a
    // harness timeout, so flush every record instead of losing the last one.
    use std::io::Write;
    let _ = std::io::stdout().flush();
}

fn parse_network(flags: &Flags) -> Result<NetworkId, MeshError> {
    let value = flags.required("network")?;
    NetworkId::from_hex(value)
        .map_err(|error| MeshError::with_context(ErrorCode::InvalidNetworkId, error.to_string()))
}

async fn controller_for(
    flags: &Flags,
    identity: Arc<meshvia_connect::identity::DeviceIdentity>,
) -> Result<Arc<ControllerClient>, MeshError> {
    let url = flags.required("controller")?;
    let pinned: [u8; 32] = hex::decode(flags.required("controller-pubkey")?)
        .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?
        .try_into()
        .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
    let client = ControllerClient::new(url, identity, Some(pinned))?;
    client.verify_controller_public().await?;
    Ok(Arc::new(client))
}

async fn load_identity_or_create(
    flags: &Flags,
) -> Result<Arc<meshvia_connect::identity::DeviceIdentity>, MeshError> {
    let store = store_for(flags)?;
    let identity = Arc::new(load_or_create_identity(store.as_ref(), &flags.profile()).await?);
    write_identity_summary(flags, &identity)?;
    Ok(identity)
}

async fn load_existing_identity(
    flags: &Flags,
) -> Result<Arc<meshvia_connect::identity::DeviceIdentity>, MeshError> {
    let store = store_for(flags)?;
    let identity = load_identity(store.as_ref(), &flags.profile())
        .await?
        .ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                "identity does not exist; run identity init",
            )
        })?;
    Ok(Arc::new(identity))
}

async fn refresh_members(
    client: &ControllerClient,
    trust: &TrustStore,
    network: NetworkId,
) -> Result<meshvia_connect::control::MembersResponse, MeshError> {
    let response = client.members(network).await?;
    trust.upsert_network(
        network,
        response.network.name.clone(),
        response.network.role.clone(),
        response.network.epoch,
    )?;
    let records: Vec<_> = response
        .members
        .iter()
        .map(|member| member.device.clone())
        .collect();
    trust.upsert_network_members(network, response.network.epoch, &records, &response.revoked)?;
    Ok(response)
}

async fn identity_command(arguments: &[String]) -> Result<(), MeshError> {
    let subcommand = arguments.first().map(String::as_str).unwrap_or("show");
    let flags = parse_flags(&arguments[1..]);
    let store = store_for(&flags)?;
    let profile = flags.profile();
    match subcommand {
        "init" => {
            let identity = load_or_create_identity(store.as_ref(), &profile).await?;
            write_identity_summary(&flags, &identity)?;
            print_json(serde_json::json!({
                "ok": true,
                "identity": identity.device_id(),
                "fingerprint": identity.device_id().fingerprint(),
                "identity_public": hex::encode(identity.identity_public()),
                "noise_public": hex::encode(identity.noise_public()),
                "created_at_ms": identity.created_at_ms(),
                "store": flags.store(),
                "profile": profile,
            }));
            Ok(())
        }
        "show" => {
            let identity = load_identity(store.as_ref(), &profile)
                .await?
                .ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::IdentityStoreFailed,
                        "identity does not exist",
                    )
                })?;
            write_identity_summary(&flags, &identity)?;
            print_json(serde_json::json!({
                "ok": true,
                "identity": identity.device_id(),
                "fingerprint": identity.device_id().fingerprint(),
                "identity_public": hex::encode(identity.identity_public()),
                "noise_public": hex::encode(identity.noise_public()),
                "created_at_ms": identity.created_at_ms(),
                "store": flags.store(),
                "profile": profile,
            }));
            Ok(())
        }
        "rotate-noise" => {
            let identity = load_identity(store.as_ref(), &profile)
                .await?
                .ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::IdentityStoreFailed,
                        "identity does not exist",
                    )
                })?;
            let rotated = Arc::new(identity.rotate_noise_key());
            let secret = rotated.to_secret_bytes()?;
            store.save(&profile, &secret).await?;
            write_identity_summary(&flags, &rotated)?;
            let mut published = false;
            if let Some(network_value) = flags.value("network") {
                let network = NetworkId::from_hex(network_value).map_err(|error| {
                    MeshError::with_context(ErrorCode::InvalidNetworkId, error.to_string())
                })?;
                let trust = trust_store(&flags)?;
                let client = controller_for(&flags, rotated.clone()).await?;
                let display_name = flags.value("name").unwrap_or(&profile).to_owned();
                client
                    .update_device(network, rotated.record(&display_name))
                    .await?;
                refresh_members(&client, &trust, network).await?;
                published = true;
            }
            print_json(serde_json::json!({
                "ok": true,
                "identity": rotated.device_id(),
                "noise_public": hex::encode(rotated.noise_public()),
                "published": published,
                "note": if published {
                    "new Noise key published to the controller; peers will accept the newer certificate"
                } else {
                    "local identity rotated; run identity publish with --network before peers accept the new Noise key"
                },
            }));
            Ok(())
        }
        "publish" => {
            let identity = load_identity(store.as_ref(), &profile)
                .await?
                .ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::IdentityStoreFailed,
                        "identity does not exist",
                    )
                })?;
            write_identity_summary(&flags, &identity)?;
            let identity = Arc::new(identity);
            let trust = trust_store(&flags)?;
            let client = controller_for(&flags, identity.clone()).await?;
            let network = parse_network(&flags)?;
            let display_name = flags.value("name").unwrap_or(&profile).to_owned();
            let response = client
                .update_device(network, identity.record(&display_name))
                .await?;
            refresh_members(&client, &trust, network).await?;
            print_json(serde_json::json!({
                "ok": true,
                "published": response.member,
            }));
            Ok(())
        }
        other => Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("unknown identity subcommand {other:?}"),
        )),
    }
}

async fn network_command(arguments: &[String]) -> Result<(), MeshError> {
    let subcommand = arguments.first().map(String::as_str).unwrap_or("create");
    let flags = parse_flags(&arguments[1..]);
    match subcommand {
        "create" => {
            let identity = load_identity_or_create(&flags).await?;
            let trust = trust_store(&flags)?;
            let client = controller_for(&flags, identity.clone()).await?;
            let name = flags.required("name")?;
            let device_name = flags
                .value("device-name")
                .unwrap_or(&flags.profile())
                .to_owned();
            let response = client
                .create_network(name, identity.record(&device_name))
                .await?;
            trust.upsert_network(
                response.network.network_id,
                response.network.name.clone(),
                response.network.role.clone(),
                response.network.epoch,
            )?;
            let members = refresh_members(&client, &trust, response.network.network_id).await?;
            print_json(serde_json::json!({
                "ok": true,
                "network": response.network,
                "members": members.members.len(),
            }));
            Ok(())
        }
        other => Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("unknown network subcommand {other:?}"),
        )),
    }
}

async fn invite_command(arguments: &[String]) -> Result<(), MeshError> {
    let flags = parse_flags(arguments);
    let identity = load_existing_identity(&flags).await?;
    let client = controller_for(&flags, identity).await?;
    let network = parse_network(&flags)?;
    let response = client.create_invite(network).await?;
    print_json(serde_json::json!({
        "ok": true,
        "network": network,
        "invite_code": response.invite_code,
        "expires_at_ms": response.expires_at_ms,
    }));
    Ok(())
}

async fn join_command(arguments: &[String]) -> Result<(), MeshError> {
    let flags = parse_flags(arguments);
    let identity = load_identity_or_create(&flags).await?;
    let trust = trust_store(&flags)?;
    let client = controller_for(&flags, identity.clone()).await?;
    let invite = flags.required("invite")?;
    let display_name = flags.value("name").unwrap_or(&flags.profile()).to_owned();
    let response = client
        .join(JoinRequest {
            invite_code: invite.to_owned(),
            device: identity.record(&display_name),
            display_name,
        })
        .await?;
    print_json(serde_json::json!({"ok": true, "join": response}));
    if flags.switch("no-wait") {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if Instant::now() >= deadline {
            return Err(MeshError::with_context(
                ErrorCode::ConnectionTimeout,
                "timed out waiting for pairing approval",
            ));
        }
        let status = client
            .join_status(response.network_id, response.pending_id.clone())
            .await?;
        if status.status == "approved" {
            let members = refresh_members(&client, &trust, response.network_id).await?;
            print_json(serde_json::json!({
                "ok": true,
                "status": "approved",
                "network": members.network,
                "members": members.members.len(),
            }));
            return Ok(());
        }
        sleep(Duration::from_millis(400)).await;
    }
}

async fn pending_command(arguments: &[String]) -> Result<(), MeshError> {
    let flags = parse_flags(arguments);
    let identity = load_existing_identity(&flags).await?;
    let client = controller_for(&flags, identity).await?;
    let response = client.pending_joins(parse_network(&flags)?).await?;
    print_json(serde_json::json!({"ok": true, "pending": response.pending}));
    Ok(())
}

async fn approve_command(arguments: &[String]) -> Result<(), MeshError> {
    let flags = parse_flags(arguments);
    let identity = load_existing_identity(&flags).await?;
    let trust = trust_store(&flags)?;
    let client = controller_for(&flags, identity).await?;
    let network = parse_network(&flags)?;
    let pending = flags.required("pending")?;
    let response = client.approve_join(network, pending.to_owned()).await?;
    let members = refresh_members(&client, &trust, network).await?;
    print_json(serde_json::json!({
        "ok": true,
        "approved": response.member,
        "members": members.members.len(),
    }));
    Ok(())
}

async fn reject_command(arguments: &[String]) -> Result<(), MeshError> {
    let flags = parse_flags(arguments);
    let identity = load_existing_identity(&flags).await?;
    let client = controller_for(&flags, identity).await?;
    let network = parse_network(&flags)?;
    let pending = flags.required("pending")?;
    client.reject_join(network, pending.to_owned()).await?;
    print_json(serde_json::json!({"ok": true, "rejected": pending}));
    Ok(())
}

async fn members_command(arguments: &[String]) -> Result<(), MeshError> {
    let flags = parse_flags(arguments);
    let identity = load_existing_identity(&flags).await?;
    let trust = trust_store(&flags)?;
    let client = controller_for(&flags, identity).await?;
    let network = parse_network(&flags)?;
    let members = refresh_members(&client, &trust, network).await?;
    print_json(serde_json::json!({"ok": true, "members": members}));
    Ok(())
}

async fn revoke_command(arguments: &[String]) -> Result<(), MeshError> {
    let flags = parse_flags(arguments);
    let identity = load_existing_identity(&flags).await?;
    let trust = trust_store(&flags)?;
    let client = controller_for(&flags, identity).await?;
    let network = parse_network(&flags)?;
    let device = meshvia_connect::identity::DeviceId::parse(flags.required("device")?)?;
    let response = client.revoke(network, device).await?;
    let members = refresh_members(&client, &trust, network).await?;
    print_json(serde_json::json!({
        "ok": true,
        "revoked": response.revoked,
        "members": members.members.len(),
    }));
    Ok(())
}

fn monitor_interval(flags: &Flags) -> Result<Duration, MeshError> {
    let value = flags.value("revocation-poll").unwrap_or("1");
    let milliseconds: u64 = value.parse().map_err(|_| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "--revocation-poll must be seconds",
        )
    })?;
    if milliseconds == 0 {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "authorization lease is mandatory; --revocation-poll 0 is not allowed",
        ));
    }
    Ok(
        Duration::from_secs(milliseconds)
            .clamp(Duration::from_millis(200), Duration::from_secs(10)),
    )
}

fn apply_transport_flags(config: &mut ConnectionConfig, flags: &Flags) -> Result<(), MeshError> {
    use meshvia_connect::connection::RelayTransportPreference;
    let transport = flags.value("relay-transport").unwrap_or("auto");
    config.relay_transport = match transport {
        "auto" => RelayTransportPreference::Auto,
        "udp" => RelayTransportPreference::Udp,
        "wss" => RelayTransportPreference::Wss,
        other => {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("--relay-transport must be auto, udp or wss (got {other:?})"),
            ));
        }
    };
    if let Some(path) = flags.value("relay-ca") {
        config.relay_wss_ca = Some(PathBuf::from(path));
    }
    if let Some(value) = flags.value("transport") {
        let policy = TransportPolicy::parse(value).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("--transport must be auto, direct, udp-relay or wss (got {value:?})"),
            )
        })?;
        match policy {
            TransportPolicy::WssOnly => {
                if config.relay_transport == RelayTransportPreference::Udp {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "--transport wss conflicts with --relay-transport udp",
                    ));
                }
                config.relay_transport = RelayTransportPreference::Wss;
            }
            TransportPolicy::UdpRelayOnly => {
                if config.relay_transport == RelayTransportPreference::Wss {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "--transport udp-relay conflicts with --relay-transport wss",
                    ));
                }
                config.relay_transport = RelayTransportPreference::Udp;
            }
            TransportPolicy::Auto | TransportPolicy::DirectOnly => {}
        }
        config.transport_policy = policy;
    }
    if config.relay_transport == RelayTransportPreference::Wss {
        // Forced WSS is a test/operations mode: do not accidentally promote a
        // direct UDP path and then claim WSS was exercised.
        config.peer_candidates.clear();
    }
    Ok(())
}

async fn resolve_stun_server(flags: &Flags) -> Result<Option<SocketAddr>, MeshError> {
    let Some(server) = flags.value("stun") else {
        return Ok(None);
    };
    let mut resolved = tokio::net::lookup_host(server).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("resolving STUN server {server} failed: {error}"),
        )
    })?;
    match resolved.next() {
        Some(address) => Ok(Some(address)),
        None => Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("STUN server {server} resolved to no address"),
        )),
    }
}

fn apply_rekey_flags(config: &mut ConnectionConfig, flags: &Flags) -> Result<(), MeshError> {
    apply_transport_flags(config, flags)?;
    let seconds: u64 = flags
        .value("rekey-after")
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "--rekey-after must be seconds",
            )
        })?
        .unwrap_or(3600);
    let packets: u64 = flags
        .value("rekey-packets")
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "--rekey-packets must be a number",
            )
        })?
        .unwrap_or(1_000_000);
    config.rekey = RekeySettings {
        policy: RekeyPolicy {
            max_age: if seconds == 0 {
                Duration::from_secs(365 * 24 * 3600)
            } else {
                Duration::from_secs(seconds)
            },
            max_packets: if packets == 0 { u64::MAX } else { packets },
        },
        ..RekeySettings::default()
    };
    Ok(())
}

fn emit_rekey_events(session: &mut ConnectionSession) {
    for event in session.take_rekey_events() {
        print_json(serde_json::json!({"ok": true, "event": event}));
    }
}

/// Sends diagnostic bulk `Data` messages for a bounded time.
///
/// This is not a reliable stream: it measures what the encrypted session
/// transport actually carries (and loses) over Direct, UDP Relay or WSS
/// without creating a TUN or requiring root. The receiver counts sequence gaps
/// and writes its own `*.bulk.json`; both files are evidence, not a success
/// flag.
async fn run_bulk_sender(
    flags: &Flags,
    session: &mut ConnectionSession,
    monitor: &AuthorizationMonitor,
    network: NetworkId,
    peer: meshvia_connect::identity::DeviceId,
    local_device: meshvia_connect::identity::DeviceId,
) -> Result<(), MeshError> {
    let seconds: u64 = flags
        .value("bulk-seconds")
        .ok_or_else(|| {
            MeshError::with_context(ErrorCode::InvalidConfiguration, "missing --bulk-seconds")
        })?
        .parse()
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "--bulk-seconds must be a number",
            )
        })?;
    if seconds == 0 {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "--bulk-seconds must be greater than zero",
        ));
    }
    let target_mbps: Option<f64> = flags
        .value("bulk-mbps")
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "--bulk-mbps must be a number",
            )
        })?;
    if let Some(mbps) = target_mbps {
        if !(0.0..=10_000.0).contains(&mbps) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "--bulk-mbps must be within 0..=10000",
            ));
        }
    }

    let mut state = BulkState::new("initiator", now_ms());
    write_bulk(flags, &state);
    let payload_len = BULK_PAYLOAD_LEN as f64;
    let per_tick = target_mbps.map(|mbps| {
        (((mbps * 1_000_000.0 / 8.0) / payload_len) / 100.0)
            .ceil()
            .max(1.0) as u64
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    let mut sequence: u64 = 0;
    let mut next_tick = tokio::time::Instant::now();
    while tokio::time::Instant::now() < deadline {
        let batch = per_tick.unwrap_or(256);
        for _ in 0..batch {
            if sequence > u32::MAX as u64 {
                return Err(MeshError::with_context(
                    ErrorCode::SessionExpired,
                    "bulk diagnostic sequence exhausted",
                ));
            }
            session
                .send_data(sequence as u32, bulk_payload(sequence))
                .await?;
            state.sent(BULK_PAYLOAD_LEN);
            sequence = sequence.saturating_add(1);
            if sequence % 512 == 0 {
                write_bulk(flags, &state);
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
        }
        if sequence % 4096 < batch {
            enforce_authorization(
                flags,
                session,
                monitor,
                peer,
                network,
                "initiator",
                local_device,
            )?;
        }
        if per_tick.is_some() {
            next_tick += Duration::from_millis(10);
            if next_tick > tokio::time::Instant::now() {
                tokio::time::sleep_until(next_tick).await;
            } else {
                next_tick = tokio::time::Instant::now();
            }
        } else {
            tokio::task::yield_now().await;
        }
    }
    write_bulk(flags, &state);
    print_json(serde_json::json!({
        "ok": true,
        "bulk": "sender",
        "packets": state.packets,
        "bytes": state.bytes,
        "elapsed_ms": state.elapsed_ms(),
        "mbps": state.mbps(),
        "target_mbps": target_mbps,
        "path": session.path(),
        "transport": session.actual_transport(),
    }));
    Ok(())
}

async fn connect_command(arguments: &[String]) -> Result<(), MeshError> {
    let flags = parse_flags(arguments);
    let identity = load_existing_identity(&flags).await?;
    let trust = trust_store(&flags)?;
    let client = controller_for(&flags, identity.clone()).await?;
    let network = parse_network(&flags)?;
    let peer = meshvia_connect::identity::DeviceId::parse(flags.required("peer")?)?;
    // Refresh the trust store and peer record before parsing the session
    // configuration. A fresh membership snapshot is fetched again after the
    // session is established, because establishment may outlive the lease TTL.
    refresh_members(&client, &trust, network).await?;
    let peer_record = trust.peer(network, peer).ok_or_else(|| {
        MeshError::with_context(
            ErrorCode::UntrustedDevice,
            "peer is not in the local trust store for this network",
        )
    })?;
    let underlay_interface = flags.value("underlay-interface");
    if underlay_interface == Some("") {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "--underlay-interface must not be empty",
        ));
    }
    let (socket, mut local_candidates) = match flags.value("udp-port") {
        Some(value) => {
            let port: u16 = value.parse().map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "--udp-port must be a port number",
                )
            })?;
            if port < 1024 {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "--udp-port must be 1024..=65535",
                ));
            }
            bind_udp_port_on(underlay_interface, port).await?
        }
        None => bind_udp_on(underlay_interface).await?,
    };
    if let Some(server) = flags.value("stun") {
        match meshvia_connect::candidates::stun_mapping(
            server,
            socket.as_ref(),
            Duration::from_secs(3),
        )
        .await
        {
            Ok(mapped) => meshvia_connect::candidates::merge_candidates(
                &mut local_candidates,
                [meshvia_connect::candidates::Candidate::server_reflexive(
                    mapped, server,
                )],
            ),
            Err(error) => {
                // STUN is optional address discovery. A public STUN outage
                // must not prevent LAN direct or the Relay fallback.
                eprintln!("STUN discovery unavailable: {error}");
            }
        }
    }
    meshvia_connect::control::validate_client_candidates(&local_candidates)?;
    if flags.switch("bridge") {
        let settings = p1_bridge::parse_settings(&flags)?;
        let before = local_candidates.len();
        local_candidates = filter_underlay_candidates(&settings, local_candidates);
        if local_candidates.len() != before {
            eprintln!(
                "bridge: excluded {} overlay candidate(s) from underlay discovery",
                before - local_candidates.len()
            );
        }
        if local_candidates.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::CandidateInvalid,
                "no underlay candidates remain after excluding bridge overlay addresses",
            ));
        }
    }
    let result = if flags.switch("wait") {
        connect_responder(
            &flags,
            identity,
            client,
            network,
            peer,
            peer_record,
            socket,
            local_candidates,
            trust.clone(),
        )
        .await
    } else {
        connect_initiator(
            &flags,
            identity,
            client,
            network,
            peer,
            peer_record,
            socket,
            local_candidates,
            trust.clone(),
        )
        .await
    };
    if let Err(error) = &result {
        // Preserve a detailed inner failure (epoch, rekeys, authorization)
        // instead of replacing it with a minimal outer status.
        let already_recorded = std::fs::read(status_path(&flags))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .map(|value| {
                value.get("state").and_then(|state| state.as_str()) == Some("failed")
                    && value
                        .get("error")
                        .and_then(|error| error.get("code"))
                        .and_then(|code| code.as_u64())
                        == Some(error.code.code() as u64)
            })
            .unwrap_or(false);
        if !already_recorded {
            let _ = write_status(
                &flags,
                serde_json::json!({
                    "backend": "p1-udp",
                    "state": "failed",
                    "peer": peer,
                    "network": network,
                    "error": error,
                    "updated_at_ms": now_ms(),
                }),
            );
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn connect_initiator(
    flags: &Flags,
    identity: Arc<meshvia_connect::identity::DeviceIdentity>,
    client: Arc<ControllerClient>,
    network: NetworkId,
    peer: meshvia_connect::identity::DeviceId,
    peer_record: meshvia_connect::identity::DeviceRecord,
    socket: Arc<tokio::net::UdpSocket>,
    local_candidates: Vec<meshvia_connect::candidates::Candidate>,
    trust: Arc<TrustStore>,
) -> Result<(), MeshError> {
    let local_candidate_summary: Vec<_> = local_candidates
        .iter()
        .map(|candidate| {
            serde_json::json!({
                "kind": candidate.kind,
                "address": candidate.address,
                "source": candidate.source,
            })
        })
        .collect();
    let session_local_candidates = local_candidates.clone();
    let offer = client
        .offer_connection(network, peer, local_candidates)
        .await?;
    let deadline = Instant::now() + Duration::from_secs(12);
    let status = loop {
        if Instant::now() >= deadline {
            return Err(MeshError::with_context(
                ErrorCode::ConnectionTimeout,
                "peer did not accept the connection offer",
            ));
        }
        let status = client.offer_status(network, offer.session_id).await?;
        if status.accepted {
            break status;
        }
        sleep(Duration::from_millis(300)).await;
    };
    if !flags.switch("no-direct") {
        meshvia_connect::control::validate_client_candidates(&status.peer_candidates)?;
    }
    let relay_ticket = if flags.switch("no-relay") {
        None
    } else {
        match client.relay_ticket(network, offer.session_id).await {
            Ok(ticket) => Some(ticket.ticket),
            Err(error) if error.code == ErrorCode::RelayUnavailable => None,
            Err(error) => {
                eprintln!("relay ticket unavailable: {error}");
                None
            }
        }
    };
    let no_direct = flags.switch("no-direct");
    if no_direct && relay_ticket.is_none() {
        return Err(MeshError::with_context(
            ErrorCode::RelayUnavailable,
            "--no-direct requires a configured relay",
        ));
    }
    let local_device = identity.device_id();
    let mut config = ConnectionConfig::new(
        Role::Initiator,
        identity,
        peer_record,
        network,
        offer.session_id,
        offer.token,
        socket,
    );
    config.underlay_interface = flags.value("underlay-interface").map(str::to_owned);
    let bridge_settings = if flags.switch("bridge") {
        Some(p1_bridge::parse_settings(flags)?)
    } else {
        None
    };
    config.peer_candidates = if no_direct {
        Vec::new()
    } else if let Some(settings) = &bridge_settings {
        filter_underlay_candidates(settings, status.peer_candidates)
    } else {
        status.peer_candidates
    };
    if let Some(settings) = bridge_settings {
        config.peer_candidate_filter = Some(Arc::new(move |candidates| {
            filter_underlay_candidates(&settings, candidates)
        }));
    }
    config.relay_ticket = relay_ticket;
    config.relay_ticket_source = Some(Arc::new(ControllerRelayTicketSource::new(client.clone())));
    config.peer_candidate_source =
        Some(Arc::new(ControllerPeerCandidateSource::new(client.clone())));
    config.local_candidates = session_local_candidates;
    config.local_candidate_publisher =
        Some(Arc::new(ControllerCandidatePublisher::new(client.clone())));
    config.stun_server = resolve_stun_server(flags).await?;
    apply_rekey_flags(&mut config, flags)?;
    let mut session = establish(config).await?;
    emit_rekey_events(&mut session);
    // Establishment can outlive the authorization snapshot used to fetch the
    // peer record (for example while an operator approves a macOS UTUN). The
    // monitor must begin from a snapshot whose lease is still valid.
    let members = refresh_members(&client, &trust, network).await?;
    let monitor = AuthorizationMonitor::start(
        client.clone(),
        network,
        local_device,
        members,
        monitor_interval(flags)?,
    )?;
    let mut auth = enforce_authorization(
        flags,
        &session,
        &monitor,
        peer,
        network,
        "initiator",
        local_device,
    )?;
    let path = session.path();
    let rtt = session.ping(Duration::from_secs(3)).await?;
    write_status(
        flags,
        status_json(
            &session,
            network,
            "connected",
            "initiator",
            local_device,
            None,
            Some(&auth),
        ),
    )?;
    print_json(serde_json::json!({
        "ok": true,
        "role": "initiator",
        "path": path,
        "transport": session.actual_transport(),
        "rtt_ms": rtt,
        "session_id": offer.session_id,
        "local_candidates": local_candidate_summary,
    }));
    if flags.switch("bridge") {
        return p1_bridge::run(
            flags,
            session,
            monitor,
            network,
            peer,
            local_device,
            "initiator",
        )
        .await;
    }
    let mut payloads = vec![vec![0x5Au8; 512], vec![0xA5u8; 1000]];
    if let Some(text) = flags.value("data") {
        payloads.insert(0, text.as_bytes().to_vec());
    }
    for (index, payload) in payloads.into_iter().enumerate() {
        enforce_authorization(
            flags,
            &session,
            &monitor,
            peer,
            network,
            "initiator",
            local_device,
        )?;
        let sequence = index as u32 + 1;
        let started = Instant::now();
        session.send_data(sequence, payload.clone()).await?;
        let echo = match session.recv_data(Duration::from_secs(4)).await {
            Ok(echo) => echo,
            Err(error) => {
                if let Some(auth_error) = authorization_after_failure(&monitor, peer).await {
                    let _ = write_status(
                        flags,
                        status_json(
                            &session,
                            network,
                            "failed",
                            "initiator",
                            local_device,
                            Some(auth_error.clone()),
                            None,
                        ),
                    );
                    return Err(auth_error);
                }
                return Err(error);
            }
        };
        emit_rekey_events(&mut session);
        if echo.sequence != sequence || echo.payload != payload {
            return Err(MeshError::with_context(
                ErrorCode::HandshakeFailed,
                "encrypted echo payload mismatch",
            ));
        }
        print_json(serde_json::json!({
            "ok": true,
            "direction": "bidirectional",
            "sequence": sequence,
            "bytes": payload.len(),
            "echo_verified": true,
            "rtt_micros": started.elapsed().as_micros(),
            "path": path,
        }));
    }
    if flags.value("bulk-seconds").is_some() {
        run_bulk_sender(flags, &mut session, &monitor, network, peer, local_device).await?;
    }
    if let Some(hold) = flags.value("hold") {
        let seconds: u64 = hold.parse().map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidConfiguration, "--hold must be seconds")
        })?;
        let deadline = Instant::now() + Duration::from_secs(seconds);
        // A WSS/TCP reconnect can drop a ping even though the supervised
        // transport is recovering. Keep the session alive for a bounded
        // recovery window instead of turning the first timeout into a hard
        // disconnect. Authorization failures still fail immediately.
        let mut recovery_until: Option<Instant> = None;
        while Instant::now() < deadline {
            sleep(Duration::from_millis(500)).await;
            enforce_authorization(
                flags,
                &session,
                &monitor,
                peer,
                network,
                "initiator",
                local_device,
            )?;
            if let Err(error) = session.ping(Duration::from_secs(3)).await {
                let auth = match enforce_authorization(
                    flags,
                    &session,
                    &monitor,
                    peer,
                    network,
                    "initiator",
                    local_device,
                ) {
                    Ok(auth) => auth,
                    Err(auth_error) => {
                        let _ = write_status(
                            flags,
                            status_json(
                                &session,
                                network,
                                "failed",
                                "initiator",
                                local_device,
                                Some(auth_error.clone()),
                                None,
                            ),
                        );
                        return Err(auth_error);
                    }
                };
                let now = Instant::now();
                let recovery = *recovery_until.get_or_insert(now + Duration::from_secs(20));
                if now >= recovery {
                    let _ = write_status(
                        flags,
                        status_json(
                            &session,
                            network,
                            "failed",
                            "initiator",
                            local_device,
                            Some(error.clone()),
                            None,
                        ),
                    );
                    return Err(error);
                }
                eprintln!(
                    "transient path failure; allowing WSS/path recovery until {:?}: {error}",
                    recovery
                );
                // A send can fail before the transport supervisor has emitted
                // its reconnect event. Poll briefly so the next ping sees the
                // recovered WSS client instead of failing on a dead channel.
                let _ = session.poll_transport(Duration::from_millis(250)).await;
                write_status(
                    flags,
                    status_json(
                        &session,
                        network,
                        "connected",
                        "initiator",
                        local_device,
                        None,
                        Some(&auth),
                    ),
                )?;
                continue;
            }
            recovery_until = None;
            emit_rekey_events(&mut session);
            auth = enforce_authorization(
                flags,
                &session,
                &monitor,
                peer,
                network,
                "initiator",
                local_device,
            )?;
            write_status(
                flags,
                status_json(
                    &session,
                    network,
                    "connected",
                    "initiator",
                    local_device,
                    None,
                    Some(&auth),
                ),
            )?;
        }
    }
    let final_status = session.status();
    let final_auth = monitor.check(Some(peer)).ok();
    monitor.stop();
    write_status(
        flags,
        status_json(
            &session,
            network,
            "connected",
            "initiator",
            local_device,
            None,
            final_auth.as_ref(),
        ),
    )?;
    session.close().await?;
    write_status(
        flags,
        serde_json::json!({
            "backend": "p1-udp",
            "state": "disconnected",
            "role": "initiator",
            "path": path,
            "identity": local_device,
            "fingerprint": local_device.fingerprint(),
            "peer": peer,
            "network": network,
            "session_id": final_status.session_id,
            "epoch": final_status.epoch,
            "rekeys_completed": final_status.rekeys_completed,
            "rtt_ms": final_status.rtt_ms,
            "tx_bytes": final_status.tx_bytes,
            "rx_bytes": final_status.rx_bytes,
            "authorization": final_auth,
            "updated_at_ms": now_ms(),
        }),
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn connect_responder(
    flags: &Flags,
    identity: Arc<meshvia_connect::identity::DeviceIdentity>,
    client: Arc<ControllerClient>,
    network: NetworkId,
    peer: meshvia_connect::identity::DeviceId,
    peer_record: meshvia_connect::identity::DeviceRecord,
    socket: Arc<tokio::net::UdpSocket>,
    local_candidates: Vec<meshvia_connect::candidates::Candidate>,
    trust: Arc<TrustStore>,
) -> Result<(), MeshError> {
    let deadline = Instant::now() + Duration::from_secs(120);
    let offer = loop {
        if Instant::now() >= deadline {
            return Err(MeshError::with_context(
                ErrorCode::ConnectionTimeout,
                "no connection offer arrived",
            ));
        }
        let pending = client.pending_offers(network).await?;
        if let Some(offer) = pending
            .offers
            .into_iter()
            .find(|offer| offer.initiator == peer)
        {
            break offer;
        }
        // The controller limits each device to 120 requests per minute. A
        // 300ms poll would exceed that limit after ~36 seconds and turn a
        // legitimate wait for the initiator into a terminal 4111. One second
        // still accepts an offer well inside the initiator's 12s window.
        sleep(Duration::from_secs(1)).await;
    };
    meshvia_connect::control::validate_client_candidates(&offer.candidates)?;
    let local_candidate_summary: Vec<_> = local_candidates
        .iter()
        .map(|candidate| {
            serde_json::json!({
                "kind": candidate.kind,
                "address": candidate.address,
                "source": candidate.source,
            })
        })
        .collect();
    let session_local_candidates = local_candidates.clone();
    client
        .accept_offer(network, offer.session_id, local_candidates)
        .await?;
    let relay_ticket = if flags.switch("no-relay") {
        None
    } else {
        match client.relay_ticket(network, offer.session_id).await {
            Ok(ticket) => Some(ticket.ticket),
            Err(error) if error.code == ErrorCode::RelayUnavailable => None,
            Err(error) => {
                eprintln!("relay ticket unavailable: {error}");
                None
            }
        }
    };
    let local_device = identity.device_id();
    let mut config = ConnectionConfig::new(
        Role::Responder,
        identity,
        peer_record,
        network,
        offer.session_id,
        offer.token,
        socket,
    );
    config.underlay_interface = flags.value("underlay-interface").map(str::to_owned);
    let bridge_settings = if flags.switch("bridge") {
        Some(p1_bridge::parse_settings(flags)?)
    } else {
        None
    };
    config.peer_candidates = if let Some(settings) = &bridge_settings {
        filter_underlay_candidates(settings, offer.candidates)
    } else {
        offer.candidates
    };
    if let Some(settings) = bridge_settings {
        config.peer_candidate_filter = Some(Arc::new(move |candidates| {
            filter_underlay_candidates(&settings, candidates)
        }));
    }
    config.relay_ticket = relay_ticket;
    config.relay_ticket_source = Some(Arc::new(ControllerRelayTicketSource::new(client.clone())));
    config.peer_candidate_source =
        Some(Arc::new(ControllerPeerCandidateSource::new(client.clone())));
    config.local_candidates = session_local_candidates;
    config.local_candidate_publisher =
        Some(Arc::new(ControllerCandidatePublisher::new(client.clone())));
    config.stun_server = resolve_stun_server(flags).await?;
    config.overall_timeout = Duration::from_secs(30);
    apply_rekey_flags(&mut config, flags)?;
    let mut session = establish(config).await?;
    emit_rekey_events(&mut session);
    // Establishment can outlive the authorization snapshot used to fetch the
    // peer record (for example while an operator approves a macOS UTUN). The
    // monitor must begin from a snapshot whose lease is still valid.
    let members = refresh_members(&client, &trust, network).await?;
    let monitor = AuthorizationMonitor::start(
        client.clone(),
        network,
        local_device,
        members,
        monitor_interval(flags)?,
    )?;
    let initial_auth = enforce_authorization(
        flags,
        &session,
        &monitor,
        peer,
        network,
        "responder",
        local_device,
    )?;
    let path = session.path();
    write_status(
        flags,
        status_json(
            &session,
            network,
            "connected",
            "responder",
            local_device,
            None,
            Some(&initial_auth),
        ),
    )?;
    print_json(serde_json::json!({
        "ok": true,
        "role": "responder",
        "path": path,
        "transport": session.actual_transport(),
        "session_id": offer.session_id,
        "local_candidates": local_candidate_summary,
    }));
    if flags.switch("bridge") {
        return p1_bridge::run(
            flags,
            session,
            monitor,
            network,
            peer,
            local_device,
            "responder",
        )
        .await;
    }
    let mut echoed = 0u64;
    let mut bulk = BulkState::new("receiver", now_ms());
    let mut last_bulk_keepalive = Instant::now();
    let idle_deadline = Instant::now() + Duration::from_secs(300);
    // A WSS/TCP transport can fail transiently while the supervised client
    // reconnects or while a revocation is being polled. Do not turn the first
    // transport error into a terminal 4112 before authorization has a chance
    // to report 4103/4118.
    let mut recovery_until: Option<Instant> = None;
    loop {
        if flags.switch("bulk-receive")
            && last_bulk_keepalive.elapsed() >= Duration::from_millis(500)
        {
            // The receiver is otherwise silent during a one-way bulk run.
            // A silent peer lets its NAT mapping and relay slot go stale, so
            // send a small Data message that the sender ignores. It is not a
            // protocol keepalive and does not change session state.
            let _ = session
                .send_data(u32::MAX, b"bulk-keepalive".to_vec())
                .await;
            last_bulk_keepalive = Instant::now();
        }
        enforce_authorization(
            flags,
            &session,
            &monitor,
            peer,
            network,
            "responder",
            local_device,
        )?;
        match session.recv_data(Duration::from_secs(1)).await {
            Ok(data) if data.sequence > 0 => {
                recovery_until = None;
                if flags.switch("bulk-receive") {
                    if let Some(sequence) = parse_bulk_sequence(&data.payload) {
                        bulk.received(sequence, data.payload.len());
                        if bulk.packets % 512 == 0 {
                            write_bulk(flags, &bulk);
                        }
                        continue;
                    }
                }
                session.send_data(data.sequence, data.payload).await?;
                echoed += 1;
                emit_rekey_events(&mut session);
                let auth = enforce_authorization(
                    flags,
                    &session,
                    &monitor,
                    peer,
                    network,
                    "responder",
                    local_device,
                )?;
                write_status(
                    flags,
                    status_json(
                        &session,
                        network,
                        "connected",
                        "responder",
                        local_device,
                        None,
                        Some(&auth),
                    ),
                )?;
            }
            Ok(_) => {}
            Err(error) if error.code == ErrorCode::PlatformClosed => {
                if let Some(auth_error) = authorization_after_failure(&monitor, peer).await {
                    let _ = write_status(
                        flags,
                        status_json(
                            &session,
                            network,
                            "failed",
                            "responder",
                            local_device,
                            Some(auth_error.clone()),
                            None,
                        ),
                    );
                    return Err(auth_error);
                }
                break;
            }
            Err(error) if error.code == ErrorCode::ConnectionTimeout => {
                emit_rekey_events(&mut session);
                if Instant::now() >= idle_deadline {
                    if flags.switch("bulk-receive") {
                        write_bulk(flags, &bulk);
                    }
                    break;
                }
                let auth = enforce_authorization(
                    flags,
                    &session,
                    &monitor,
                    peer,
                    network,
                    "responder",
                    local_device,
                )?;
                write_status(
                    flags,
                    status_json(
                        &session,
                        network,
                        "connected",
                        "responder",
                        local_device,
                        None,
                        Some(&auth),
                    ),
                )?;
            }
            Err(error) => {
                if let Some(auth_error) = authorization_after_failure(&monitor, peer).await {
                    let _ = write_status(
                        flags,
                        status_json(
                            &session,
                            network,
                            "failed",
                            "responder",
                            local_device,
                            Some(auth_error.clone()),
                            None,
                        ),
                    );
                    return Err(auth_error);
                }
                let transient = matches!(
                    error.code,
                    ErrorCode::RelayUnavailable
                        | ErrorCode::ConnectionTimeout
                        | ErrorCode::PlatformIo
                        | ErrorCode::ControllerUnavailable
                );
                if transient {
                    let now = Instant::now();
                    let recovery = *recovery_until.get_or_insert(now + Duration::from_secs(20));
                    if now < recovery {
                        eprintln!(
                            "responder transient path failure; allowing WSS/path recovery until {:?}: {error}",
                            recovery
                        );
                        sleep(Duration::from_millis(200)).await;
                        continue;
                    }
                }
                let _ = write_status(
                    flags,
                    status_json(
                        &session,
                        network,
                        "failed",
                        "responder",
                        local_device,
                        Some(error.clone()),
                        None,
                    ),
                );
                return Err(error);
            }
        }
    }
    let final_status = session.status();
    let final_auth = monitor.check(Some(peer)).ok();
    monitor.stop();
    write_status(
        flags,
        serde_json::json!({
            "backend": "p1-udp",
            "state": "disconnected",
            "role": "responder",
            "path": path,
            "identity": local_device,
            "fingerprint": local_device.fingerprint(),
            "peer": peer,
            "network": network,
            "session_id": final_status.session_id,
            "epoch": final_status.epoch,
            "rekeys_completed": final_status.rekeys_completed,
            "rtt_ms": final_status.rtt_ms,
            "tx_bytes": final_status.tx_bytes,
            "rx_bytes": final_status.rx_bytes,
            "echoed_messages": echoed,
            "authorization": final_auth,
            "updated_at_ms": now_ms(),
        }),
    )?;
    if flags.switch("bulk-receive") {
        write_bulk(flags, &bulk);
    }
    print_json(serde_json::json!({"ok": true, "role": "responder", "echoed": echoed}));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn enforce_authorization(
    flags: &Flags,
    session: &ConnectionSession,
    monitor: &AuthorizationMonitor,
    peer: meshvia_connect::identity::DeviceId,
    network: NetworkId,
    role: &str,
    local_device: meshvia_connect::identity::DeviceId,
) -> Result<AuthorizationStatus, MeshError> {
    match monitor.check(Some(peer)) {
        Ok(status) => Ok(status),
        Err(error) => {
            let _ = write_status(
                flags,
                status_json(
                    session,
                    network,
                    "failed",
                    role,
                    local_device,
                    Some(error.clone()),
                    None,
                ),
            );
            Err(error)
        }
    }
}

async fn authorization_after_failure(
    monitor: &AuthorizationMonitor,
    peer: meshvia_connect::identity::DeviceId,
) -> Option<MeshError> {
    for _ in 0..10 {
        match monitor.check(Some(peer)) {
            Err(error) => return Some(error),
            Ok(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
    None
}

fn status_json(
    session: &ConnectionSession,
    network: NetworkId,
    state: &str,
    role: &str,
    local_device: meshvia_connect::identity::DeviceId,
    error: Option<MeshError>,
    authorization: Option<&AuthorizationStatus>,
) -> serde_json::Value {
    let status = session.status();
    serde_json::json!({
        "backend": "p1-udp",
        "state": state,
        "role": role,
        "path": status.path,
        "requested_transport": status.requested_transport,
        "actual_transport": status.actual_transport,
        "protocol_version": status.protocol_version,
        "packets_sent": status.packets_sent,
        "packets_received": status.packets_received,
        "underlay": status.underlay,
        "endpoint": status.endpoint,
        "path_generation": status.path_generation,
        "last_path_switch_reason": status.last_path_switch_reason,
        "wss_reconnects": status.wss_reconnects,
        "wss_error": status.wss_error,
        "identity": local_device,
        "fingerprint": local_device.fingerprint(),
        "peer": status.peer,
        "network": network,
        "session_id": status.session_id,
        "epoch": status.epoch,
        "rekeys_completed": status.rekeys_completed,
        "rekey_pending": status.rekey_pending,
        "rekey_failures": status.rekey_failures,
        "last_rekey_error": status.last_rekey_error,
        "last_rekey_duration_ms": status.last_rekey_duration_ms,
        "last_rekey_completed_at_ms": status.last_rekey_completed_at_ms,
        "last_epoch_rejections": status.last_epoch_rejections,
        "decrypt_failures": status.decrypt_failures,
        "replay_rejections": status.replay_rejections,
        "nonce_gap_packets": status.nonce_gap_packets,
        "invalid_frames": status.invalid_frames,
        "path_switches": status.path_switches,
        "direct_probes": status.direct_probes,
        "rtt_ms": status.rtt_ms,
        "tx_bytes": status.tx_bytes,
        "rx_bytes": status.rx_bytes,
        "relay_ticket": status.relay_ticket,
        "authorization": authorization,
        "error": error,
        "updated_at_ms": now_ms(),
    })
}

async fn status_command(arguments: &[String]) -> Result<(), MeshError> {
    let flags = parse_flags(arguments);
    let path = status_path(&flags);
    let bytes = std::fs::read(&path).map_err(|error| {
        MeshError::with_context(
            ErrorCode::NotRunning,
            format!("reading {} failed: {error}", path.display()),
        )
    })?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))?;
    print_json(value);
    Ok(())
}

async fn exit_command(arguments: &[String]) -> Result<(), MeshError> {
    let subcommand = arguments.first().map(String::as_str).unwrap_or("list");
    let flags = parse_flags(&arguments[1..]);
    let identity = load_existing_identity(&flags).await?;
    let controller = controller_for(&flags, identity.clone()).await?;
    let public: [u8; 32] = hex::decode(flags.required("controller-pubkey")?)
        .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?
        .try_into()
        .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
    let exit = meshvia_gateway::exit_control::ExitNodeControlClient::new(&controller, public);
    let network = parse_network(&flags)?;
    match subcommand {
        "publish" => {
            let display = flags
                .value("display")
                .unwrap_or(&flags.profile())
                .to_owned();
            let egress = exit_egress(&flags)?;
            let generation: u64 =
                flags
                    .value("generation")
                    .unwrap_or("1")
                    .parse()
                    .map_err(|_| {
                        MeshError::with_context(
                            ErrorCode::InvalidConfiguration,
                            "--generation must be an integer",
                        )
                    })?;
            let ttl_secs: u64 = flags.value("ttl").unwrap_or("300").parse().map_err(|_| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "--ttl must be seconds")
            })?;
            let advert = meshvia_gateway::exit_control::build_advertisement(
                network,
                &identity,
                meshvia_gateway::exit_control::AdvertisementSpec {
                    display_name: display,
                    capabilities: meshvia_gateway::exit_node::ExitNodeCapabilities {
                        ipv4: true,
                        ipv6: false,
                        tcp: true,
                        udp: true,
                        icmp: true,
                        dns: true,
                        egress,
                        data_plane_ready: flags.switch("data-plane-ready"),
                    },
                    route_scope: exit_route_scope(&flags)?,
                    dns_servers: vec!["1.1.1.1".parse().unwrap()],
                    mtu: 1280,
                    generation,
                    ttl_ms: ttl_secs.saturating_mul(1000),
                },
            )?;
            if let Some(path) = flags.value("advert-out") {
                write_json_file(path, &advert)?;
            }
            let response = exit
                .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
                    network_id: network,
                    advertisement: advert,
                })
                .await?;
            if let Some(path) = flags.value("advert-out") {
                write_json_file(path, &response.advertisement)?;
            }
            print_json(serde_json::json!({"ok": true, "result": response}));
            Ok(())
        }
        "withdraw" => {
            let egress = flags.required("egress")?.to_owned();
            let reason = flags.value("reason").unwrap_or("provider withdrew");
            let response = exit.withdraw(network, egress, reason).await?;
            print_json(serde_json::json!({"ok": true, "result": response}));
            Ok(())
        }
        "list" => {
            let response = exit.list(network).await?;
            write_optional_json(&flags, "out", &response)?;
            print_json(serde_json::json!({"ok": true, "result": response}));
            Ok(())
        }
        "get" => {
            let egress = flags.required("egress")?;
            let response = exit.get(network, egress).await?;
            print_json(serde_json::json!({"ok": true, "result": response}));
            Ok(())
        }
        "request" => {
            let egress = flags.required("egress")?.to_owned();
            let ipv4 = flags
                .value("ipv4")
                .map(|value| value.parse())
                .transpose()
                .map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "--ipv4 must be an IPv4 address",
                    )
                })?;
            let ipv6 = flags
                .value("ipv6")
                .map(|value| value.parse())
                .transpose()
                .map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "--ipv6 must be an IPv6 address",
                    )
                })?;
            let response = exit
                .request(meshvia_gateway::exit_control::RequestExitNodeRequest {
                    network_id: network,
                    egress_id: egress,
                    consumer_ipv4: ipv4,
                    consumer_ipv6: ipv6,
                })
                .await?;
            if let Some(path) = flags.value("application-out") {
                write_json_file(path, &response.application)?;
            }
            print_json(serde_json::json!({"ok": true, "result": response}));
            Ok(())
        }
        "approve" => {
            let application = flags.required("application")?.to_owned();
            let ttl_ms = flags
                .value("ttl")
                .map(|value| {
                    value
                        .parse::<u64>()
                        .map(|seconds| seconds.saturating_mul(1000))
                        .map_err(|_| {
                            MeshError::with_context(
                                ErrorCode::InvalidConfiguration,
                                "--ttl must be seconds",
                            )
                        })
                })
                .transpose()?;
            let response = exit.approve(network, &application, ttl_ms).await?;
            if let Some(path) = flags.value("grant-out") {
                write_json_file(path, &response.grant)?;
            }
            print_json(serde_json::json!({"ok": true, "result": response}));
            Ok(())
        }
        "deny" => {
            let application = flags.required("application")?.to_owned();
            let reason = flags.value("reason").unwrap_or("denied");
            let response = exit.deny(network, &application, reason).await?;
            print_json(serde_json::json!({"ok": true, "result": response}));
            Ok(())
        }
        "revoke" => {
            let grant = flags.required("grant")?.to_owned();
            let reason = flags.value("reason").unwrap_or("revoked");
            let response = exit.revoke(network, &grant, reason).await?;
            print_json(serde_json::json!({"ok": true, "result": response}));
            Ok(())
        }
        "status" => {
            let response = exit.status(network).await?;
            write_optional_json(&flags, "out", &response)?;
            print_json(serde_json::json!({"ok": true, "result": response}));
            Ok(())
        }
        other => Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("unknown exit subcommand {other:?}"),
        )),
    }
}

/// P1-C test scopes: `--scope-prefixes "203.0.113.10/32,198.51.100.0/24"`.
/// With no explicit prefixes the historic full-IPv4 advertisement is kept.
/// Explicit prefixes always produce `full_ipv4=false` so a test advertisement
/// cannot silently authorize every destination.
fn exit_route_scope(flags: &Flags) -> Result<meshvia_gateway::exit_node::RouteScope, MeshError> {
    let Some(raw) = flags.value("scope-prefixes") else {
        return Ok(meshvia_gateway::exit_node::RouteScope {
            full_ipv4: true,
            full_ipv6: false,
            prefixes: vec![meshvia_gateway::exit_node::RoutePrefix::default_v4()],
        });
    };
    let mut prefixes = Vec::new();
    for entry in raw.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let (address, length) = entry.rsplit_once('/').ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("--scope-prefixes entry {entry:?} must be a CIDR"),
            )
        })?;
        let address = address.parse().map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("--scope-prefixes entry {entry:?} has an invalid address"),
            )
        })?;
        let length = length.parse::<u8>().map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("--scope-prefixes entry {entry:?} has an invalid prefix length"),
            )
        })?;
        let prefix = meshvia_gateway::exit_node::RoutePrefix::new(address, length)?;
        if prefix.prefix_len == 0 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                "P1-C test scopes may not include the default route",
            ));
        }
        prefixes.push(prefix);
    }
    if prefixes.is_empty() {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "--scope-prefixes needs at least one CIDR",
        ));
    }
    Ok(meshvia_gateway::exit_node::RouteScope {
        full_ipv4: false,
        full_ipv6: false,
        prefixes,
    })
}

fn exit_egress(flags: &Flags) -> Result<meshvia_gateway::exit_node::EgressKind, MeshError> {
    match flags.value("egress").unwrap_or("physical") {
        "physical" => Ok(meshvia_gateway::exit_node::EgressKind::PhysicalInterface {
            interface: flags.value("interface").map(str::to_owned),
        }),
        "system" => Ok(meshvia_gateway::exit_node::EgressKind::SystemDefault),
        other => Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("unknown egress {other:?}; use physical or system"),
        )),
    }
}

fn write_json_file<T: serde::Serialize>(path: &str, value: &T) -> Result<(), MeshError> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| MeshError::with_context(ErrorCode::InternalError, error.to_string()))?;
    std::fs::write(path, bytes).map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("writing {path} failed: {error}"),
        )
    })
}

fn write_optional_json<T: serde::Serialize>(
    flags: &Flags,
    name: &str,
    value: &T,
) -> Result<(), MeshError> {
    if let Some(path) = flags.value(name) {
        write_json_file(path, value)?;
    }
    Ok(())
}

async fn stun_command(arguments: &[String]) -> Result<(), MeshError> {
    let flags = parse_flags(arguments);
    let server = flags.required("server")?;
    let socket = tokio::net::UdpSocket::bind("0.0.0.0:0")
        .await
        .map_err(|error| MeshError::with_context(ErrorCode::PlatformIo, error.to_string()))?;
    let mapping =
        meshvia_connect::candidates::stun_mapping(server, &socket, Duration::from_secs(3)).await?;
    print_json(serde_json::json!({
        "ok": true,
        "stun_server": server,
        "mapped": mapping,
        "local": socket.local_addr().map(|address| address.to_string()).ok(),
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{bulk_payload, parse_bulk_sequence, valid_profile, BulkState, BULK_PAYLOAD_LEN};

    #[test]
    fn profile_names_cannot_escape_the_state_directory() {
        assert!(valid_profile("node-a"));
        assert!(valid_profile("node_b"));
        assert!(!valid_profile(""));
        assert!(!valid_profile(".."));
        assert!(!valid_profile("../node"));
        assert!(!valid_profile("node/a"));
        assert!(!valid_profile("node.a"));
        assert!(!valid_profile(&"a".repeat(65)));
    }

    #[test]
    fn bulk_payload_carries_an_explicit_sequence() {
        let payload = bulk_payload(42);
        assert_eq!(payload.len(), BULK_PAYLOAD_LEN);
        assert_eq!(parse_bulk_sequence(&payload), Some(42));
        assert_eq!(parse_bulk_sequence(b"not-bulk"), None);
        assert_eq!(parse_bulk_sequence(&payload[..8]), None);
    }

    #[test]
    fn bulk_receiver_counts_loss_and_duplicates_without_underflow() {
        let mut state = BulkState::new("receiver", 0);
        state.received(0, BULK_PAYLOAD_LEN);
        state.received(2, BULK_PAYLOAD_LEN);
        assert_eq!(state.lost_packets, 1);
        state.received(2, BULK_PAYLOAD_LEN);
        assert_eq!(state.duplicates, 1);
        assert_eq!(state.packets, 3);
        assert_eq!(state.bytes, (BULK_PAYLOAD_LEN * 3) as u64);
    }
}
