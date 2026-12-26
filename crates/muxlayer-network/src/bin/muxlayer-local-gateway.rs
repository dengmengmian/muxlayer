//! On-demand macOS loopback gateway. No settings writes, journal recovery, or background service.
#[cfg(target_os = "macos")]
mod local {
    use meshvia_connect::platform;
    use meshvia_gateway::{
        connections::ConnectionSnapshot,
        policy::RuleTarget,
        runtime::{GatewayConfig, GatewayOptions, GatewayRuntime, GatewayState, SecretResolver},
    };
    use meshvia_types::{ErrorCode, MeshError};
    use muxlayer_network::{
        compile::compile_profile,
        secret::{KeychainSecretStore, SecretStore},
        util::node_secret_reference,
        valid_id, InboundConfig, NativeConfig, ProxyProtocol, RuntimeMode, Target, CONFIG_VERSION,
    };
    use nix::{
        libc,
        unistd::{Uid, User},
    };
    use serde_json::{json, Value};
    use std::{
        net::Ipv4Addr,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::Path,
        sync::Arc,
    };
    use tokio::signal::unix::{signal, SignalKind};
    use zeroize::Zeroizing;

    struct Options {
        interface: String,
        profile_id: String,
        allow_insecure: bool,
    }

    fn options(mut args: impl Iterator<Item = String>) -> Result<Options, &'static str> {
        const USAGE: &str =
            "muxlayer-local-gateway --interface enN --profile-id ID [--allow-insecure-upstream]";
        let (mut interface, mut profile_id, mut allow_insecure) = (None, None, false);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--interface" if interface.is_none() => interface = Some(args.next().ok_or(USAGE)?),
                "--profile-id" if profile_id.is_none() => {
                    profile_id = Some(args.next().ok_or(USAGE)?)
                }
                "--allow-insecure-upstream" if !allow_insecure => allow_insecure = true,
                _ => return Err(USAGE),
            }
        }
        let interface = interface
            .filter(|s| {
                s.strip_prefix("en")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
            .ok_or(USAGE)?;
        let profile_id = profile_id
            .filter(|s| valid_id(s) && !s.starts_with('-'))
            .ok_or(USAGE)?;
        Ok(Options {
            interface,
            profile_id,
            allow_insecure,
        })
    }

    fn public_ipv4(host: &str) -> bool {
        let Ok(ip) = host.parse::<Ipv4Addr>() else {
            return false;
        };
        !ip.is_private()
            && !ip.is_loopback()
            && !ip.is_link_local()
            && !ip.is_documentation()
            && !matches!(
                ip.octets(),
                [0 | 224..=255, ..]
                    | [100, 64..=127, ..]
                    | [192, 0, 0, _]
                    | [192, 88, 99, _]
                    | [198, 18..=19, ..]
            )
    }

    fn plan(
        cfg: &NativeConfig,
        id: &str,
        allow_insecure: bool,
    ) -> Result<GatewayConfig, &'static str> {
        if cfg.version != CONFIG_VERSION
            || cfg.active_profile.as_deref() != Some(id)
            || cfg.profiles.iter().filter(|p| p.id == id).count() != 1
        {
            return Err("active profile mismatch");
        }
        let profile = cfg.profile(id).ok_or("missing profile")?;
        let port = profile.inbound.mixed_port;
        if port == 0
            || profile.inbound
                != (InboundConfig {
                    mixed_port: port,
                    ..Default::default()
                })
            || profile.capture.mitm_enabled
            || profile.ai_routing != Default::default()
            || !profile.groups.is_empty()
            || !profile.rules.is_empty()
            || !profile.rule_sets.is_empty()
            || !profile.subscriptions.is_empty()
            || !profile.app_policies.is_empty()
            || profile.runtime.mode != RuntimeMode::Rule
        {
            return Err("expected a fixed, loopback-only profile without extra routing or capture");
        }
        let [node] = profile.nodes.as_slice() else {
            return Err("expected exactly one node");
        };
        if !node.enabled
            || node.protocol != ProxyProtocol::AnyTls
            || node.subscription_id.is_some()
            || !matches!(&profile.runtime.default_target,Target::Outbound{id} if *id==node.id)
            || !public_ipv4(&node.host)
            || !node.tls_sni.as_deref().is_some_and(|sni| {
                sni.contains('.') && rustls_pki_types::DnsName::try_from(sni).is_ok()
            })
            || node.secret_ref.as_deref() != Some(node_secret_reference(&node.id).as_str())
        {
            return Err("expected a single default AnyTLS node with a public IPv4 address, SNI and node credential");
        }
        if node.tls_insecure && !allow_insecure {
            return Err(
                "disabled upstream certificate verification requires --allow-insecure-upstream",
            );
        }
        let config = compile_profile(profile)
            .map_err(|_| "invalid profile")?
            .config;
        if !matches!(&config.default_target, RuleTarget::Outbound{id} if *id==config.outbounds[0].id)
        {
            return Err("default outbound mismatch");
        }
        Ok(config)
    }

    fn category(target: &str) -> &'static str {
        let host = target.trim_end_matches('.').to_ascii_lowercase();
        if host == "chatgpt.com" || host.ends_with(".chatgpt.com") {
            "chatgpt"
        } else if host == "openai.com" || host.ends_with(".openai.com") {
            "openai"
        } else {
            "other"
        }
    }

    fn diagnostics(snapshot: &ConnectionSnapshot, expected: &str) -> Value {
        let connections:Vec<_>=snapshot.connections.iter().map(|c|json!({
            "id":c.id,"source_port":c.source_port,
            "anytls":c.outbound_id.as_deref()==Some(expected) && c.outbound_kind.as_deref()==Some("anytls"),
            "target":category(&c.target_host),"upload_bytes":c.upload_bytes,"download_bytes":c.download_bytes
        })).collect();
        json!({"connections":connections})
    }

    struct Keychain;
    #[async_trait::async_trait]
    impl SecretResolver for Keychain {
        async fn resolve(&self, reference: &str) -> Result<Zeroizing<String>, MeshError> {
            let reference = reference.to_owned();
            tokio::task::spawn_blocking(move || {
                KeychainSecretStore::new()
                    .get(&reference)
                    .map(Zeroizing::new)
            })
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| {
                MeshError::with_context(ErrorCode::SecretStoreFailed, "node credential unavailable")
            })
        }
    }

    fn read_profile(home: &Path, uid: u32) -> Result<NativeConfig, &'static str> {
        // NetworkConfigStore::open also creates/chmods its directory. This reader never writes.
        let path =
            home.join("Library/Application Support/com.mengmian.agentgate/network/profiles.json");
        // macOS O_NOFOLLOW_ANY rejects symlinks in every path component.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| "profile file unavailable")?;
        let meta = file
            .metadata()
            .map_err(|_| "profile metadata unavailable")?;
        if !meta.is_file() || meta.uid() != uid || meta.mode() & 0o022 != 0 {
            return Err("unsafe profile file");
        }
        serde_json::from_reader(std::io::BufReader::new(file)).map_err(|_| "invalid profile file")
    }

    pub async fn run() -> Result<(), &'static str> {
        let args = options(std::env::args().skip(1))?;
        // Match the login account used by Keychain, regardless of HOME.
        let uid = Uid::current();
        if uid.is_root() || uid != Uid::effective() {
            return Err("run as the logged-in user");
        }
        let user = User::from_uid(uid)
            .ok()
            .flatten()
            .filter(|u| u.dir.is_absolute())
            .ok_or("home unavailable")?;
        let cfg = read_profile(&user.dir, uid.as_raw())?;
        let config = plan(&cfg, &args.profile_id, args.allow_insecure)?;
        let port = config.listen_port;
        let expected = config.outbounds[0].id.clone();
        let iface = &args.interface;
        if !platform::underlay_interfaces()
            .map_err(|_| "interface lookup failed")?
            .iter()
            .any(|i| {
                i.name == *iface && matches!(i.ip,std::net::IpAddr::V4(ip) if !ip.is_link_local())
            })
        {
            return Err("physical IPv4 interface unavailable");
        }
        // Exercise IP_BOUND_IF locally, without sending a datagram.
        drop(platform::bind_udp_on_interface(Some(iface), 0).map_err(|_| "interface bind failed")?);
        platform::set_outbound_bypass_interface(iface).map_err(|_| "outbound binding failed")?;
        let signals = |kind| signal(kind).map_err(|_| "signal setup failed");
        let mut interrupt = signals(SignalKind::interrupt())?;
        let mut terminate = signals(SignalKind::terminate())?;
        let mut inspect = signals(SignalKind::user_defined1())?;
        let runtime = GatewayRuntime::new(Arc::new(Keychain), GatewayOptions::default());
        let status = runtime
            .apply(config)
            .await
            .map_err(|_| "gateway start failed")?;
        if status.state != GatewayState::Running
            || status.listen != Some(([127, 0, 0, 1], port).into())
        {
            runtime.stop().await.map_err(|_| "gateway stop failed")?;
            return Err("unexpected listener");
        }
        println!("{}", json!({"ready":true,"port":port}));
        loop {
            tokio::select! {
                biased;
                _=interrupt.recv()=>break,
                _=terminate.recv()=>break,
                _=inspect.recv()=>println!("{}",diagnostics(&runtime.connections(),&expected)),
            }
        }
        runtime.stop().await.map_err(|_| "gateway stop failed")?;
        println!("{}", json!({"stopped":true}));
        Ok(())
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use meshvia_gateway::{
            connections::{
                ConnectionMeta, ConnectionProtocol, ConnectionTracker, NoProcessLookup,
                OutboundRef, RuleRef,
            },
            policy::RuleTarget,
            proxy::ProxyTarget,
        };
        use std::sync::Arc;

        fn fixture() -> NativeConfig {
            serde_json::from_value(json!({
                "version":1, "active_profile":"strict", "profiles":[{
                    "id":"strict","name":"local",
                    "nodes":[{"id":"one","label":"test","protocol":"any_tls",
                       "host":"1.1.1.1","port":443,"tls_sni":"proxy.example.test",
                       "secret_ref":"node/one","source":"manual"}],
                    "inbound":{"mixed_port":60482},
                    "runtime":{"mode":"rule","default_target":{"kind":"outbound","id":"one"}}
                }]
            }))
            .unwrap()
        }

        #[test]
        fn only_reads_the_owners_regular_file_without_following_parent_links() {
            use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
            let home = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(muxlayer_network::util::generate_id("test-home"));
            let dir = home.join("Library/Application Support/com.mengmian.agentgate/network");
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("profiles.json");
            std::fs::write(&path, serde_json::to_vec(&fixture()).unwrap()).unwrap();
            let uid = path.metadata().unwrap().uid();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            let trusted = read_profile(&home, uid).is_ok();
            let wrong_uid = read_profile(&home, uid.wrapping_add(1)).is_err();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o622)).unwrap();
            let writable = read_profile(&home, uid).is_err();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            let moved = home.join("moved");
            std::fs::rename(&dir, &moved).unwrap();
            symlink(&moved, &dir).unwrap();
            let linked = read_profile(&home, uid).is_err();
            std::fs::remove_dir_all(&home).unwrap();
            assert!(trusted);
            assert!(linked, "followed a symlink to a substituted profile");
            assert!(wrong_uid && writable);
        }

        #[test]
        fn explicit_identity_and_physical_interface_required() {
            let parse = |s: &str| options(s.split_whitespace().map(str::to_owned));
            let opts = parse("--interface en1 --profile-id strict").unwrap();
            assert_eq!(opts.interface, "en1");
            assert_eq!(opts.profile_id, "strict");
            assert!(!opts.allow_insecure);
            assert!(
                parse("--allow-insecure-upstream --profile-id strict --interface en1")
                    .unwrap()
                    .allow_insecure
            );
            for args in [
                "",
                "--profile-id strict",
                "--interface en1",
                "--interface auto --profile-id strict",
                "--interface utun3 --profile-id strict",
                "--interface en1 --profile-id strict --interface en2",
                "--interface en1 --profile-id strict --config other",
            ] {
                assert!(parse(args).is_err());
            }
        }

        #[test]
        fn binds_only_the_active_default_and_requires_explicit_tls_exception() {
            let mut cfg = fixture();
            let strict = plan(&cfg, "strict", false).unwrap();
            assert_eq!(strict.listen_port, 60482);
            assert_eq!(
                strict.default_target,
                RuleTarget::Outbound {
                    id: strict.outbounds[0].id.clone()
                }
            );
            assert!(!plan(&cfg, "strict", true).unwrap().outbounds[0].tls_insecure);
            cfg.profiles[0].nodes[0].tls_insecure = true;
            assert!(plan(&cfg, "strict", false).is_err());
            assert!(plan(&cfg, "strict", true).unwrap().outbounds[0].tls_insecure);
        }

        #[test]
        fn no_fallback_profile_or_implicit_capture_or_routes() {
            let cfg = fixture();
            assert!(plan(&cfg, "missing", false).is_err());
            let mut raw = serde_json::to_value(cfg).unwrap();
            for (path, value) in [
                ("/version", json!(2)),
                ("/active_profile", json!(null)),
                ("/profiles/0/inbound/mixed_port", json!(0)),
                ("/profiles/0/inbound/allow_lan", json!(true)),
                ("/profiles/0/inbound/system_proxy", json!(true)),
                ("/profiles/0/inbound/auto_connect", json!(true)),
                ("/profiles/0/inbound/tun_enabled", json!(true)),
                ("/profiles/0/inbound/transparent_enabled", json!(true)),
                ("/profiles/0/capture/mitm_enabled", json!(true)),
                ("/profiles/0/ai_routing/enabled", json!(true)),
                ("/profiles/0/runtime/mode", json!("direct")),
                (
                    "/profiles/0/runtime/default_target",
                    json!({"kind":"direct"}),
                ),
                (
                    "/profiles/0/rules",
                    json!([{"id":"bad","kind":"domain","value":"example.org","target":{"kind":"direct"}}]),
                ),
                (
                    "/profiles/0/nodes/0/secret_ref",
                    json!("subscription/other"),
                ),
                ("/profiles/0/nodes/0/enabled", json!(false)),
                ("/profiles/0/nodes/0/protocol", json!("trojan")),
            ] {
                let slot = raw.pointer_mut(path).unwrap();
                let old = std::mem::replace(slot, value);
                let next = serde_json::from_value(raw.clone()).unwrap();
                assert!(plan(&next, "strict", false).is_err(), "{path}");
                *raw.pointer_mut(path).unwrap() = old;
            }
        }

        #[test]
        fn endpoint_must_be_public_ipv4_with_explicit_dns_sni() {
            for host in [
                "proxy.example.test",
                "::1",
                "0.0.0.0",
                "10.1.1.2",
                "127.0.0.1",
                "100.64.1.2",
                "169.254.1.2",
                "192.0.2.1",
                "198.18.2.1",
                "224.3.1.1",
                "255.255.255.255",
            ] {
                let mut cfg = fixture();
                cfg.profiles[0].nodes[0].host = host.into();
                assert!(plan(&cfg, "strict", false).is_err(), "{host}");
            }
            for sni in [None, Some("1.1.1.1"), Some("bad..name")] {
                let mut cfg = fixture();
                cfg.profiles[0].nodes[0].tls_sni = sni.map(str::to_owned);
                assert!(plan(&cfg, "strict", true).is_err());
            }
        }

        #[tokio::test]
        async fn diagnostics_are_allowlisted_and_match_the_selected_outbound() {
            let tracker = ConnectionTracker::new(Arc::new(NoProcessLookup));
            let handle = tracker.begin(ConnectionMeta {
                protocol: ConnectionProtocol::HttpConnect,
                target: ProxyTarget::new("private.chatgpt.com", 443).unwrap(),
                source: "127.0.0.1:50555".parse().unwrap(),
            });
            handle.set_route(
                RuleRef {
                    id: "rule".into(),
                    label: "sensitive".into(),
                },
                OutboundRef {
                    id: "wanted".into(),
                    kind: "anytls".into(),
                    label: "sensitive".into(),
                },
            );
            handle.add_upload(15);
            handle.add_download(25);
            handle.set_detail("sensitive");
            assert_eq!(
                diagnostics(&tracker.snapshot(), "wanted"),
                json!({"connections":[{
                    "id":handle.id(),"source_port":50555,"anytls":true,
                    "target":"chatgpt","upload_bytes":15,"download_bytes":25
                }]})
            );
            assert_eq!(
                diagnostics(&tracker.snapshot(), "different")["connections"][0]["anytls"],
                false
            );
            assert_eq!(category("api.openai.com."), "openai");
            assert_eq!(category("notchatgpt.com"), "other");
            assert_eq!(category("openai.com.unrelated.test"), "other");
        }
    }
}

#[cfg(target_os = "macos")]
#[tokio::main]
async fn main() -> std::process::ExitCode {
    if let Err(error) = local::run().await {
        eprintln!("{error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("muxlayer-local-gateway requires macOS");
    std::process::ExitCode::FAILURE
}
