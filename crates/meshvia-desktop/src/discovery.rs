//! Local network discovery over Bonjour/mDNS.
//!
//! Discovery is a hint, never an authentication source. A discovered device is
//! shown only with the identity key it advertises; connecting still requires
//! current controller membership and a persisted one-time trust decision.
//! mDNS records are untrusted input and never grant access.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use meshvia_connect::identity::{DeviceId, DeviceIdentity};
use meshvia_connect::wire::now_ms;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::config::DesktopConfig;

pub const SERVICE_TYPE: &str = "_meshvia._tcp.local.";
const PEER_TTL_MS: u64 = 180_000;

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredPeer {
    pub device_id: String,
    pub display_name: String,
    pub identity_public: String,
    pub addresses: Vec<String>,
    pub network_ids: Vec<String>,
    pub last_seen_ms: u64,
    /// True when a joined network's signed member directory contains this
    /// device. Discovery alone never sets this.
    pub known_member: bool,
    /// True when the persisted one-time trust record matches this identity key.
    pub trusted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveryView {
    pub available: bool,
    pub detail: String,
    pub peers: Vec<DiscoveredPeer>,
}

impl Default for DiscoveryView {
    fn default() -> Self {
        Self {
            available: false,
            detail: "discovery not started".to_owned(),
            peers: Vec::new(),
        }
    }
}

struct State {
    peers: BTreeMap<String, DiscoveredPeer>,
    advertised_fullname: Option<String>,
    advertised_fingerprint: Option<String>,
}

pub struct Discovery {
    daemon: Option<ServiceDaemon>,
    state: Arc<Mutex<State>>,
    detail: Arc<Mutex<String>>,
}

impl Discovery {
    pub fn start(cancel: CancellationToken) -> Arc<Self> {
        let empty_state = || {
            Arc::new(Mutex::new(State {
                peers: BTreeMap::new(),
                advertised_fullname: None,
                advertised_fingerprint: None,
            }))
        };
        let daemon = match ServiceDaemon::new() {
            Ok(daemon) => daemon,
            Err(error) => {
                return Arc::new(Self {
                    daemon: None,
                    state: empty_state(),
                    detail: Arc::new(Mutex::new(format!("mDNS unavailable: {error}"))),
                });
            }
        };
        let receiver = match daemon.browse(SERVICE_TYPE) {
            Ok(receiver) => receiver,
            Err(error) => {
                return Arc::new(Self {
                    daemon: None,
                    state: empty_state(),
                    detail: Arc::new(Mutex::new(format!("mDNS browse failed: {error}"))),
                });
            }
        };
        let discovery = Arc::new(Self {
            daemon: Some(daemon),
            state: empty_state(),
            detail: Arc::new(Mutex::new("browsing _meshvia._tcp.local.".to_owned())),
        });
        let state = discovery.state.clone();
        let daemon = discovery.daemon.clone();
        tokio::spawn(async move {
            let mut prune = tokio::time::interval(Duration::from_secs(30));
            prune.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    event = receiver.recv_async() => {
                        let Ok(event) = event else { break };
                        match event {
                            ServiceEvent::ServiceResolved(info) => {
                                let Some(device_id) = info.get_property_val_str("device_id") else {
                                    continue;
                                };
                                let Some(identity_public) = info.get_property_val_str("identity_public") else {
                                    continue;
                                };
                                if DeviceId::parse(device_id).is_err() || identity_public.len() != 64 {
                                    continue;
                                }
                                let display_name = info
                                    .get_property_val_str("name")
                                    .unwrap_or("MeshVia device")
                                    .chars()
                                    .take(64)
                                    .collect::<String>();
                                let networks = info
                                    .get_property_val_str("networks")
                                    .map(|value| {
                                        value
                                            .split(',')
                                            .filter(|item| item.len() == 32)
                                            .map(str::to_owned)
                                            .collect::<Vec<_>>()
                                    })
                                    .unwrap_or_default();
                                let addresses = info
                                    .get_addresses_v4()
                                    .into_iter()
                                    .map(|address| address.to_string())
                                    .collect::<Vec<_>>();
                                let mut state = state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                                state.peers.insert(
                                    device_id.to_owned(),
                                    DiscoveredPeer {
                                        device_id: device_id.to_owned(),
                                        display_name,
                                        identity_public: identity_public.to_owned(),
                                        addresses,
                                        network_ids: networks,
                                        last_seen_ms: now_ms(),
                                        known_member: false,
                                        trusted: false,
                                    },
                                );
                            }
                            ServiceEvent::ServiceRemoved(_, fullname) => {
                                // Removal is advisory; TTL pruning below handles
                                // missed removals without dropping a device that
                                // is still announcing.
                                let _ = fullname;
                            }
                            _ => {}
                        }
                    }
                    _ = prune.tick() => {
                        let mut state = state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        let now = now_ms();
                        state.peers.retain(|_, peer| now.saturating_sub(peer.last_seen_ms) < PEER_TTL_MS);
                    }
                }
            }
            if let Some(daemon) = daemon {
                let _ = daemon.shutdown();
            }
        });
        discovery
    }

    pub fn view(
        &self,
        config: &DesktopConfig,
        directory: &BTreeMap<String, Vec<meshvia_connect::control::MemberInfo>>,
    ) -> DiscoveryView {
        let local = config
            .networks
            .iter()
            .map(|network| network.network_id.to_hex())
            .collect::<Vec<_>>();
        let mut peers: Vec<DiscoveredPeer> = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .peers
            .values()
            .filter(|peer| {
                // Only advertise peers that share at least one joined network.
                peer.network_ids
                    .iter()
                    .any(|network| local.contains(network))
            })
            .cloned()
            .collect();
        for peer in &mut peers {
            let mut known = false;
            let mut trusted = false;
            for joined in &config.networks {
                let Some(members) = directory.get(&joined.network_id.to_hex()) else {
                    continue;
                };
                if let Some(member) = members
                    .iter()
                    .find(|member| member.device.device_id.to_hex() == peer.device_id)
                {
                    known = true;
                    trusted |= config.is_trusted(
                        joined.network_id,
                        member.device.device_id,
                        &member.device.identity_public,
                    );
                }
            }
            peer.known_member = known;
            peer.trusted = trusted;
        }
        peers.sort_by(|left, right| left.display_name.cmp(&right.display_name));
        DiscoveryView {
            available: self.daemon.is_some(),
            detail: self
                .detail
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            peers,
        }
    }

    /// Advertise this device only after at least one network is joined. The
    /// TXT record carries public identity material only; no secret, no file
    /// path and no account data.
    pub fn advertise(&self, config: &DesktopConfig, identity: &DeviceIdentity) {
        if config.networks.is_empty() {
            return;
        }
        let device_id = identity.device_id().to_hex();
        let networks = config
            .networks
            .iter()
            .take(3)
            .map(|network| network.network_id.to_hex())
            .collect::<Vec<_>>()
            .join(",");
        let fingerprint = format!("{}|{}|{}", device_id, config.device_name, networks);
        {
            let state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.advertised_fingerprint.as_deref() == Some(fingerprint.as_str()) {
                return;
            }
        }
        let Some(daemon) = self.daemon.as_ref() else {
            return;
        };
        let ips = local_addresses();
        if ips.is_empty() {
            return;
        }
        let instance = format!("MeshVia {}", &device_id[..8]);
        let host = format!("meshvia-{}.local.", &device_id[..12]);
        let properties = [
            ("device_id", device_id.as_str()),
            ("identity_public", &hex::encode(identity.identity_public())),
            ("name", config.device_name.as_str()),
            ("platform", "macos"),
            ("networks", networks.as_str()),
            ("version", "2"),
        ];
        let info = match ServiceInfo::new(
            SERVICE_TYPE,
            &instance,
            &host,
            ips.as_slice(),
            0,
            &properties[..],
        ) {
            Ok(info) => info,
            Err(error) => {
                eprintln!("meshvia-mdns: building the service record failed: {error}");
                return;
            }
        };
        let fullname = info.get_fullname().to_owned();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(previous) = state.advertised_fullname.take() {
            let _ = daemon.unregister(&previous);
        }
        match daemon.register(info) {
            Ok(()) => {
                eprintln!("meshvia-mdns: advertising {fullname}");
                *self
                    .detail
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    format!("advertising {fullname}");
                state.advertised_fullname = Some(fullname);
                state.advertised_fingerprint = Some(fingerprint);
            }
            Err(error) => {
                eprintln!("meshvia-mdns: register failed: {error}");
                *self
                    .detail
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    format!("mDNS register failed: {error}");
            }
        }
    }
}

fn local_addresses() -> Vec<String> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    interfaces
        .into_iter()
        .filter(|interface| !interface.is_loopback())
        .filter_map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(address) if !address.ip.is_link_local() => {
                Some(address.ip.to_string())
            }
            _ => None,
        })
        .collect()
}
