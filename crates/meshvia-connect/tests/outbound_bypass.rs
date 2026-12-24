//! Real-kernel checks for the TUN outbound anti-recursion binding.
//!
//! This binary contains a single test because the bypass interface is
//! process-global; keeping it isolated prevents concurrent tests in the same
//! process from observing the binding set here.

use std::net::SocketAddr;

use meshvia_connect::platform::{
    bind_udp, clear_outbound_bypass_interface, connect_tcp, connect_tcp_addr,
    outbound_bypass_interface, select_underlay_interface, set_outbound_bypass_interface,
};
use meshvia_types::ErrorCode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};

struct BypassGuard;

impl Drop for BypassGuard {
    fn drop(&mut self) {
        clear_outbound_bypass_interface();
    }
}

#[tokio::test]
async fn bypass_binds_outbound_tcp_and_udp_to_selected_physical_interface() {
    let _guard = BypassGuard;
    let underlay = select_underlay_interface(None)
        .expect("enumerate underlay interfaces")
        .expect("a physical IPv4 underlay interface is required for this test");

    // Invalid names fail closed and never leave a stale bypass active.
    let error = set_outbound_bypass_interface("definitely-not-an-interface").unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidConfiguration);
    assert!(outbound_bypass_interface().is_none());
    let error = set_outbound_bypass_interface(" ").unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidConfiguration);

    // Loopback targets keep using the loopback path even while the bypass is
    // active, so local probes never get pinned to the physical NIC.
    let loopback = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let loopback_addr = loopback.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = loopback.accept().await {
            let mut buffer = [0u8; 4];
            if stream.read_exact(&mut buffer).await.is_ok() {
                let _ = stream.write_all(&buffer).await;
            }
        }
    });

    // A TCP echo server on the real physical address.
    let tcp = TcpListener::bind((underlay.ip, 0)).await.unwrap();
    let tcp_addr = tcp.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = tcp.accept().await {
            tokio::spawn(async move {
                let mut buffer = vec![0u8; 32];
                while let Ok(read) = stream.read(&mut buffer).await {
                    if read == 0 || stream.write_all(&buffer[..read]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });

    // A UDP echo server on the same physical address.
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

    // Pin all outbound sockets to the physical interface.
    set_outbound_bypass_interface(&underlay.name).unwrap();
    assert_eq!(
        outbound_bypass_interface().as_deref(),
        Some(underlay.name.as_str())
    );

    // TCP via host+port and pre-resolved address, including the loopback
    // non-bypass path.
    for address in [tcp_addr, loopback_addr] {
        let mut stream = connect_tcp_addr(address)
            .await
            .unwrap_or_else(|error| panic!("connect_tcp_addr({address}): {error}"));
        stream.write_all(b"ping").await.unwrap();
        let mut echoed = [0u8; 4];
        stream.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"ping");
    }
    let mut stream = connect_tcp(&tcp_addr.ip().to_string(), tcp_addr.port())
        .await
        .expect("connect_tcp host form");
    stream.write_all(b"pong").await.unwrap();
    let mut echoed = [0u8; 4];
    stream.read_exact(&mut echoed).await.unwrap();
    assert_eq!(&echoed, b"pong");

    // UDP wildcard socket created through the wrapper must be bound to the
    // physical interface before it sends, matching the gateway outbound path.
    let client = bind_udp(SocketAddr::from(([0, 0, 0, 0], 0)))
        .await
        .expect("bypass-bound UDP socket");
    client.send_to(b"udp-ping", udp_addr).await.unwrap();
    let mut buffer = [0u8; 64];
    let (length, peer) = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        client.recv_from(&mut buffer),
    )
    .await
    .expect("UDP echo timeout")
    .unwrap();
    assert_eq!(peer, udp_addr);
    assert_eq!(&buffer[..length], b"udp-ping");

    clear_outbound_bypass_interface();
    assert!(outbound_bypass_interface().is_none());
}
