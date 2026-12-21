//! Shared control/transport resolver, pinned before system route takeover.
use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, RwLock};

type EndpointPins = BTreeMap<String, Vec<IpAddr>>;

#[derive(Debug, Default, Clone)]
pub struct EndpointResolver {
    pins: Arc<RwLock<Option<EndpointPins>>>,
}

impl EndpointResolver {
    pub fn pin_ipv4(&self, pins: EndpointPins) -> io::Result<()> {
        let invalid = || {
            io::Error::new(io::ErrorKind::InvalidInput, "control pins must contain at most 32 hostnames and 16 unicast IPv4 addresses per host")
        };
        if pins.is_empty() || pins.len() > 32 {
            return Err(invalid());
        }
        let mut validated = BTreeMap::new();
        for (host, mut addresses) in pins {
            let host = host.trim_end_matches('.').to_ascii_lowercase();
            if host.is_empty()
                || host.len() > 253
                || host.split('.').any(|label| {
                    label.is_empty()
                        || label.len() > 63
                        || label.starts_with('-')
                        || label.ends_with('-')
                        || !label
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                })
                || addresses.is_empty()
                || addresses.len() > 16
                || addresses.iter().any(|address| match address {
                    IpAddr::V4(address) => {
                        address.is_unspecified() || address.is_broadcast() || address.is_multicast()
                    }
                    IpAddr::V6(_) => true,
                })
            {
                return Err(invalid());
            }
            addresses.sort();
            addresses.dedup();
            if validated.insert(host, addresses).is_some() {
                return Err(invalid());
            }
        }
        *self.pins.write().unwrap_or_else(|error| error.into_inner()) = Some(validated);
        Ok(())
    }

    pub fn unpin(&self) {
        *self.pins.write().unwrap_or_else(|error| error.into_inner()) = None;
    }

    pub async fn lookup(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        let pins = self
            .pins
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(pins) = pins {
            if let Ok(address) = host.parse::<std::net::Ipv4Addr>() {
                return Ok(vec![SocketAddr::new(IpAddr::V4(address), port)]);
            }
            let addresses = pins
                .get(&host.trim_end_matches('.').to_ascii_lowercase())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "control endpoint was not pinned before full-tunnel takeover",
                    )
                })?;
            return Ok(addresses
                .iter()
                .map(|address| SocketAddr::new(*address, port))
                .collect());
        }
        Ok(tokio::net::lookup_host((host, port)).await?.collect())
    }
}

impl reqwest::dns::Resolve for EndpointResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let resolver = self.clone();
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addresses = resolver.lookup(&host, 0).await?;
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pinned_host_ignores_system_dns_and_keeps_each_request_port() {
        let resolver = EndpointResolver::default();
        resolver
            .pin_ipv4(BTreeMap::from([(
                "localhost".to_owned(),
                vec!["127.0.0.2".parse().unwrap()],
            )]))
            .unwrap();
        for port in [443, 7443] {
            assert_eq!(
                resolver.lookup("localhost", port).await.unwrap(),
                vec![SocketAddr::new("127.0.0.2".parse().unwrap(), port)],
                "recovery consulted system DNS instead of the excluded endpoint"
            );
        }
    }
    #[test]
    fn pins_reject_invalid_or_unbounded_input_without_replacing_the_previous_map() {
        let resolver = EndpointResolver::default();
        let good = BTreeMap::from([("localhost".to_owned(), vec!["127.0.0.2".parse().unwrap()])]);
        resolver.pin_ipv4(good.clone()).unwrap();
        for bad in [
            BTreeMap::from([("localhost".to_owned(), Vec::new())]),
            BTreeMap::from([("localhost".to_owned(), vec!["::1".parse().unwrap()])]),
            BTreeMap::from([("localhost".to_owned(), vec!["0.0.0.0".parse().unwrap()])]),
            BTreeMap::from([("localhost".to_owned(), vec!["224.0.0.1".parse().unwrap()])]),
            BTreeMap::from([(
                "http://localhost/path".to_owned(),
                vec!["127.0.0.1".parse().unwrap()],
            )]),
            BTreeMap::from([(
                "localhost".to_owned(),
                vec!["127.0.0.1".parse().unwrap(); 17],
            )]),
            (0..33)
                .map(|index| {
                    (
                        format!("host{index}.invalid"),
                        vec!["127.0.0.1".parse().unwrap()],
                    )
                })
                .collect(),
        ] {
            assert!(
                resolver.pin_ipv4(bad).is_err(),
                "invalid control pins were accepted"
            );
            assert_eq!(*resolver.pins.read().unwrap(), Some(good.clone()));
        }
    }

    #[tokio::test]
    async fn unknown_hosts_fail_closed_until_an_explicit_unpin() {
        let resolver = EndpointResolver::default();
        resolver
            .pin_ipv4(BTreeMap::from([(
                "control.invalid".to_owned(),
                vec!["127.0.0.2".parse().unwrap()],
            )]))
            .unwrap();
        assert_eq!(
            resolver.lookup("localhost", 443).await.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        resolver.unpin();
        assert!(resolver
            .lookup("localhost", 443)
            .await
            .unwrap()
            .iter()
            .any(|address| address.ip().is_loopback()));
    }
}
