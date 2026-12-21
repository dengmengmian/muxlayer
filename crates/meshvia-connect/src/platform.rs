//! Underlay interface selection and socket binding.
//!
//! The desktop client must be able to keep its underlay (STUN, path checks,
//! relay registration and session frames) on the physical network even when a
//! local VPN/proxy owns the default route. Binding the one underlay UDP socket
//! to an interface keeps the STUN mapping, the path checks and the data frames
//! on the same 5-tuple; that consistency is what makes a server-reflexive
//! candidate actually usable.
//!
//! `IP_BOUND_IF` is available to unprivileged users on macOS. Linux
//! `SO_BINDTODEVICE` normally requires CAP_NET_RAW/root, so the caller must
//! treat a binding failure as a real configuration error instead of silently
//! sending traffic through another VPN.

use std::net::IpAddr;

use meshvia_types::{ErrorCode, MeshError};

/// Default discovery servers used when the user has not supplied an override
/// and has not explicitly disabled discovery. They are deliberately a list:
/// the first reachable server wins, and a domestic server is preferred because
/// the physical path may block some international STUN endpoints.
pub const DEFAULT_STUN_SERVERS: &[&str] = &[
    "stun.miwifi.com:3478",
    "stun.cloudflare.com:3478",
    "stun.l.google.com:19302",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnderlayInterface {
    pub name: String,
    pub ip: IpAddr,
}

fn excluded_interface(name: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "utun",
        "tun",
        "tap",
        "wg",
        "ipsec",
        "lo",
        "awdl",
        "llw",
        "bridge",
        "ap",
        "anpi",
        "gif",
        "stf",
        "pktap",
        "vmenet",
        "vmnet",
        "tailscale",
    ];
    let lower = name.to_ascii_lowercase();
    PREFIXES.iter().any(|prefix| lower.starts_with(prefix))
}

fn interface_rank(name: &str) -> u32 {
    match name {
        "en0" => 100,
        "en1" => 95,
        "en5" => 90,
        _ if name.starts_with("en") => 80,
        _ if name.starts_with("eth") => 80,
        _ => 10,
    }
}

/// Pure selection helper, separated so the policy is unit-testable.
pub fn pick_interface(
    interfaces: &[UnderlayInterface],
    preferred: Option<&str>,
) -> Result<Option<UnderlayInterface>, MeshError> {
    let preferred = preferred.map(str::trim).filter(|value| !value.is_empty());
    if preferred == Some("system") {
        return Ok(None);
    }
    if let Some(name) = preferred.filter(|name| *name != "auto") {
        return interfaces
            .iter()
            .find(|interface| interface.name == name)
            .cloned()
            .map(Some)
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("underlay interface {name} is not present or has no IPv4 address"),
                )
            });
    }
    // Auto: prefer a physical IPv4 interface. Tunnels and link-local-only
    // interfaces never qualify; if nothing qualifies the caller keeps the
    // system route rather than inventing an interface.
    let mut ipv4: Vec<&UnderlayInterface> = interfaces
        .iter()
        .filter(|interface| interface.ip.is_ipv4())
        .collect();
    ipv4.sort_by(|left, right| {
        interface_rank(&right.name)
            .cmp(&interface_rank(&left.name))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(ipv4.first().map(|interface| (*interface).clone()))
}

pub fn underlay_interfaces() -> Result<Vec<UnderlayInterface>, MeshError> {
    let mut interfaces = Vec::new();
    for interface in if_addrs::get_if_addrs().map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("enumerating interfaces failed: {error}"),
        )
    })? {
        if !interface.is_oper_up() || excluded_interface(&interface.name) {
            continue;
        }
        let ip = interface.ip();
        if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
            continue;
        }
        if let IpAddr::V6(v6) = ip {
            if (v6.segments()[0] & 0xffc0) == 0xfe80 {
                continue;
            }
        }
        if interfaces.iter().any(|existing: &UnderlayInterface| {
            existing.name == interface.name && existing.ip == ip
        }) {
            continue;
        }
        interfaces.push(UnderlayInterface {
            name: interface.name,
            ip,
        });
    }
    interfaces.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(interfaces)
}

pub fn select_underlay_interface(
    preferred: Option<&str>,
) -> Result<Option<UnderlayInterface>, MeshError> {
    let interfaces = underlay_interfaces()?;
    pick_interface(&interfaces, preferred)
}

/// Binds the underlay socket. `None` preserves the previous system-route
/// behavior; `Some(name)` requires the binding to succeed.
pub fn bind_udp_on_interface(
    interface: Option<&str>,
    port: u16,
) -> Result<std::net::UdpSocket, MeshError> {
    let socket = std::net::UdpSocket::bind(("0.0.0.0", port)).map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("binding UDP port {port} failed: {error}"),
        )
    })?;
    if let Some(name) = interface {
        bind_socket_to_interface(&socket, name)?;
    }
    socket.set_nonblocking(true).map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("setting the underlay socket nonblocking failed: {error}"),
        )
    })?;
    Ok(socket)
}

#[cfg(target_os = "macos")]
fn bind_socket_to_interface(socket: &std::net::UdpSocket, name: &str) -> Result<(), MeshError> {
    use std::os::unix::io::AsRawFd;
    // <netinet/in.h>: IP_BOUND_IF, available to unprivileged users on macOS.
    const IP_BOUND_IF: libc::c_int = 25;
    let c_name = std::ffi::CString::new(name).map_err(|_| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "underlay interface contains a NUL byte",
        )
    })?;
    let index = unsafe { libc::if_nametoindex(c_name.as_ptr()) };
    if index == 0 {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("underlay interface {name} does not exist"),
        ));
    }
    let index = index as libc::c_int;
    let result = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_IP,
            IP_BOUND_IF,
            &index as *const libc::c_int as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if result != 0 {
        return Err(MeshError::with_context(
            ErrorCode::PlatformIo,
            format!(
                "binding the underlay socket to interface {name} failed: {}",
                std::io::Error::last_os_error()
            ),
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn bind_socket_to_interface(socket: &std::net::UdpSocket, name: &str) -> Result<(), MeshError> {
    use std::os::unix::io::AsRawFd;
    let c_name = std::ffi::CString::new(name).map_err(|_| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "underlay interface contains a NUL byte",
        )
    })?;
    let result = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_BINDTODEVICE,
            c_name.as_ptr() as *const libc::c_void,
            c_name.as_bytes_with_nul().len() as libc::socklen_t,
        )
    };
    if result != 0 {
        return Err(MeshError::with_context(
            ErrorCode::PlatformIo,
            format!(
                "binding the underlay socket to interface {name} failed (SO_BINDTODEVICE usually requires root/CAP_NET_RAW): {}",
                std::io::Error::last_os_error()
            ),
        ));
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn bind_socket_to_interface(_socket: &std::net::UdpSocket, name: &str) -> Result<(), MeshError> {
    Err(MeshError::with_context(
        ErrorCode::PlatformUnsupported,
        format!(
            "binding the underlay socket to interface {name} is not implemented on this platform"
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    fn interface(name: &str, octet: u8) -> UnderlayInterface {
        UnderlayInterface {
            name: name.to_owned(),
            ip: IpAddr::V4(Ipv4Addr::new(192, 0, 2, octet)),
        }
    }

    #[test]
    fn auto_prefers_physical_ipv4_interfaces() {
        let interfaces = vec![
            interface("utun6", 2),
            interface("en1", 3),
            interface("en5", 4),
        ];
        let picked = pick_interface(&interfaces, None).unwrap().unwrap();
        assert_eq!(picked.name, "en1");
    }

    #[test]
    fn explicit_interface_is_honored_and_system_disables_binding() {
        let interfaces = vec![interface("en1", 3), interface("en5", 4)];
        assert_eq!(
            pick_interface(&interfaces, Some("en5"))
                .unwrap()
                .unwrap()
                .name,
            "en5"
        );
        assert!(pick_interface(&interfaces, Some("system"))
            .unwrap()
            .is_none());
    }

    #[test]
    fn missing_explicit_interface_is_an_error_not_a_silent_fallback() {
        let interfaces = vec![interface("en1", 3)];
        let error = pick_interface(&interfaces, Some("en9")).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidConfiguration);
    }

    #[test]
    fn non_physical_names_are_excluded() {
        for name in [
            "utun6",
            "lo0",
            "awdl0",
            "bridge0",
            "ap1",
            "wg0",
            "tailscale0",
        ] {
            assert!(excluded_interface(name), "{name} should be excluded");
        }
        for name in ["en0", "en1", "en5", "eth0"] {
            assert!(!excluded_interface(name), "{name} should be physical");
        }
    }

    #[test]
    fn default_stun_servers_are_well_formed() {
        assert!(!DEFAULT_STUN_SERVERS.is_empty());
        for server in DEFAULT_STUN_SERVERS {
            let port = server.rsplit_once(':').map(|(_, port)| port);
            assert!(
                port.and_then(|port| port.parse::<u16>().ok()).is_some(),
                "{server}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn binds_an_unprivileged_socket_to_loopback() {
        let socket = bind_udp_on_interface(Some("lo0"), 0).expect("lo0 bind");
        let address = socket.local_addr().unwrap();
        assert_eq!(address.ip(), IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    }
}
