//! Gateway outbound anti-recursion integration check.
//!
//! One test per binary: the bypass interface is process-global, so other tests
//! in the same process must not accidentally inherit it.

use std::sync::Arc;
use std::time::Duration;

use meshvia_connect::platform::{
    clear_outbound_bypass_interface, select_underlay_interface, set_outbound_bypass_interface,
};
use meshvia_gateway::inbound::{DirectOutbound, InboundOutbound};
use meshvia_gateway::outbound::OutboundId;
use meshvia_gateway::proxy::ProxyTarget;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};

struct BypassGuard;

impl Drop for BypassGuard {
    fn drop(&mut self) {
        clear_outbound_bypass_interface();
    }
}

#[tokio::test]
async fn direct_outbound_uses_bypass_for_tcp_and_udp_and_keeps_loopback_local() {
    let _guard = BypassGuard;
    let underlay = select_underlay_interface(None)
        .expect("enumerate underlay interfaces")
        .expect("a physical IPv4 underlay interface is required for this test");

    let tcp = TcpListener::bind((underlay.ip, 0)).await.unwrap();
    let tcp_addr = tcp.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = tcp.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0u8; 64];
                while let Ok(read) = stream.read(&mut buffer).await {
                    if read == 0 || stream.write_all(&buffer[..read]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });

    let udp = UdpSocket::bind((underlay.ip, 0)).await.unwrap();
    let udp_addr = udp.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buffer = [0u8; 2048];
        while let Ok((length, peer)) = udp.recv_from(&mut buffer).await {
            if udp.send_to(&buffer[..length], peer).await.is_err() {
                break;
            }
        }
    });

    let outbound = Arc::new(DirectOutbound::new(
        OutboundId::parse("ob_direct_test").unwrap(),
    ));
    let target = ProxyTarget::new(tcp_addr.ip().to_string(), tcp_addr.port()).unwrap();

    // No bypass: baseline succeeds.
    {
        let mut stream = outbound.connect(&target).await.expect("baseline connect");
        stream.write_all(b"base").await.unwrap();
        let mut echoed = [0u8; 4];
        stream.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"base");
    }

    // Pinned to the physical interface: direct TCP and UDP both work.
    set_outbound_bypass_interface(&underlay.name).unwrap();
    {
        let mut stream = outbound
            .connect(&target)
            .await
            .expect("bypass connect on physical interface");
        stream.write_all(b"bind").await.unwrap();
        let mut echoed = [0u8; 4];
        stream.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"bind");
    }
    let association = outbound.udp_associate().await.expect("UDP associate");
    let udp_target = ProxyTarget::new(udp_addr.ip().to_string(), udp_addr.port()).unwrap();
    association
        .send_to(&udp_target, b"udp-bypass")
        .await
        .unwrap();
    let mut buffer = [0u8; 64];
    let (length, peer) =
        tokio::time::timeout(Duration::from_secs(3), association.recv_from(&mut buffer))
            .await
            .expect("UDP echo timeout")
            .expect("UDP echo");
    assert_eq!(peer.authority(), udp_target.authority());
    assert_eq!(&buffer[..length], b"udp-bypass");

    // Loopback targets remain reachable while the bypass is active; the
    // bypass must not break local gateway/probe connections. Kernel-level
    // interface binding is asserted in meshvia-connect's unit test via
    // getsockopt(IP_BOUND_IF).
    let loopback = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let loopback_addr = loopback.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = loopback.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0u8; 16];
                while let Ok(read) = stream.read(&mut buffer).await {
                    if read == 0 || stream.write_all(&buffer[..read]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    let loopback_target =
        ProxyTarget::new(loopback_addr.ip().to_string(), loopback_addr.port()).unwrap();
    let mut local = outbound
        .connect(&loopback_target)
        .await
        .expect("loopback direct connect while bypass active");
    local.write_all(b"local").await.unwrap();
    let mut echoed = [0u8; 5];
    local.read_exact(&mut echoed).await.unwrap();
    assert_eq!(&echoed, b"local");
    clear_outbound_bypass_interface();
}
