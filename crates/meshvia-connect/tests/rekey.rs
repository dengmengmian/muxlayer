use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use meshvia_connect::candidates::Candidate;
use meshvia_connect::connection::{
    establish, ConnectionConfig, ConnectionSession, PathKind, RekeySettings, Role,
};
use meshvia_connect::identity::DeviceIdentity;
use meshvia_connect::wire::{random_token_hex, SessionId};
use meshvia_types::NetworkId;
use tokio::net::UdpSocket;

async fn bind_loopback() -> (Arc<UdpSocket>, Vec<Candidate>) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    (
        Arc::new(socket),
        vec![Candidate::host(address, "test-loopback", 100)],
    )
}

fn rekey_settings(max_packets: u64) -> RekeySettings {
    RekeySettings {
        policy: meshvia_connect::noise::RekeyPolicy {
            max_age: Duration::from_secs(3600),
            max_packets,
        },
        handshake_timeout: Duration::from_millis(600),
        retry_backoff: Duration::from_millis(100),
        old_epoch_grace: Duration::from_millis(500),
        retransmit: Duration::from_millis(25),
    }
}

async fn establish_pair(
    settings: RekeySettings,
) -> (
    ConnectionSession,
    ConnectionSession,
    Arc<UdpSocket>,
    Arc<UdpSocket>,
) {
    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Node A");
    let record_b = identity_b.record("Node B");
    let network = NetworkId::from_bytes([31; 16]);
    let session_id = SessionId::random();
    let token = random_token_hex();

    let (socket_a, candidates_a) = bind_loopback().await;
    let (socket_b, candidates_b) = bind_loopback().await;
    let socket_a_control = socket_a.clone();
    let socket_b_control = socket_b.clone();

    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a,
        record_b,
        network,
        session_id,
        token.clone(),
        socket_a,
    );
    initiator.peer_candidates = candidates_b;
    initiator.direct_timeout = Duration::from_secs(5);
    initiator.rekey = settings;

    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b,
        record_a,
        network,
        session_id,
        token,
        socket_b,
    );
    responder.peer_candidates = candidates_a;
    responder.overall_timeout = Duration::from_secs(8);
    responder.rekey = settings;

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let a = establish(initiator).await.expect("initiator establish");
    let b = responder_task.await.unwrap().expect("responder establish");
    assert_eq!(a.path(), PathKind::Direct);
    assert_eq!(b.path(), PathKind::Direct);
    (a, b, socket_a_control, socket_b_control)
}

async fn exchange(a: &mut ConnectionSession, b: &mut ConnectionSession, sequence: u32) {
    let payload = format!("rekey-payload-{sequence}").into_bytes();
    a.send_data(sequence, payload.clone()).await.unwrap();
    let received = b.recv_data(Duration::from_secs(3)).await.unwrap();
    assert_eq!(received.sequence, sequence);
    assert_eq!(received.payload, payload);
    b.send_data(sequence, received.payload).await.unwrap();
    let echo = a.recv_data(Duration::from_secs(3)).await.unwrap();
    assert_eq!(echo.payload, payload);
}

async fn wait_for_epoch(a: &mut ConnectionSession, b: &mut ConnectionSession, epoch: u32) {
    for _ in 0..80 {
        if a.epoch() >= epoch && b.epoch() >= epoch {
            return;
        }
        let _ = tokio::join!(
            a.ping(Duration::from_millis(400)),
            b.ping(Duration::from_millis(400))
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!(
        "rekey did not reach epoch {epoch}: a_epoch={} b_epoch={} a={:?} b={:?}",
        a.epoch(),
        b.epoch(),
        a.status(),
        b.status()
    );
}

#[tokio::test]
async fn packet_threshold_triggers_bidirectional_rekey_and_data_continues() {
    let (mut a, mut b, _, _) = establish_pair(rekey_settings(8)).await;
    assert_eq!(a.epoch(), 0);
    for sequence in 1..=16 {
        exchange(&mut a, &mut b, sequence).await;
    }
    assert!(a.epoch() >= 1, "a status {:?}", a.status());
    assert_eq!(a.epoch(), b.epoch());
    assert!(a.status().rekeys_completed >= 1);
    assert!(b.status().rekeys_completed >= 1);
    let events = a.take_rekey_events();
    assert!(!events.is_empty());
    assert!(events[0].to_epoch >= 1);
    assert!(!b.take_rekey_events().is_empty());

    exchange(&mut a, &mut b, 99).await;
}

#[tokio::test]
async fn manual_and_simultaneous_rekey_converge() {
    let (mut a, mut b, _, _) = establish_pair(rekey_settings(1_000_000)).await;
    exchange(&mut a, &mut b, 1).await;

    a.request_rekey();
    let (a_rtt, b_rtt) = tokio::join!(
        a.ping(Duration::from_secs(3)),
        b.ping(Duration::from_secs(3))
    );
    // Both pings may race with the rekey; at least one direction must complete.
    assert!(a_rtt.is_ok() || b_rtt.is_ok());
    wait_for_epoch(&mut a, &mut b, 1).await;
    exchange(&mut a, &mut b, 2).await;

    // Now trigger both at once. The lower DeviceId wins and both sides must
    // converge on one epoch without a stuck pending handshake.
    a.request_rekey();
    b.request_rekey();
    let _ = tokio::join!(a.send_data(3, b"a".to_vec()), b.send_data(3, b"b".to_vec()));
    wait_for_epoch(&mut a, &mut b, 2).await;
    exchange(&mut a, &mut b, 4).await;
    assert!(a.status().rekey_failures <= 1);
    assert!(b.status().rekey_failures <= 1);
}

#[tokio::test]
async fn rekey_control_loss_times_out_and_old_epoch_still_works() {
    let drops = Arc::new(DropFlags::default());
    let proxy = spawn_drop_proxy(drops.clone()).await;
    let (mut a, mut b) = establish_pair_via_proxy(rekey_settings(1_000_000), &proxy).await;
    exchange(&mut a, &mut b, 1).await;

    a.request_rekey();
    drops.rekey.store(true, Ordering::SeqCst);
    for _ in 0..6 {
        let _ = tokio::join!(
            a.ping(Duration::from_millis(200)),
            b.ping(Duration::from_millis(200))
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert!(a.status().rekey_failures >= 1 || b.status().rekey_failures >= 1);
    assert_eq!(a.epoch(), 0);
    assert_eq!(b.epoch(), 0);

    // Encrypted data never stopped flowing; the old epoch still carries it.
    drops.rekey.store(false, Ordering::SeqCst);
    exchange(&mut a, &mut b, 2).await;
    wait_for_epoch(&mut a, &mut b, 1).await;
    exchange(&mut a, &mut b, 3).await;
    proxy.task.abort();
}

#[tokio::test]
async fn packet_loss_does_not_trigger_cascade_decrypt_or_rekey() {
    let drops = Arc::new(DropFlags::default());
    let proxy = spawn_drop_proxy(drops.clone()).await;
    let (mut a, mut b) = establish_pair_via_proxy(rekey_settings(1_000_000), &proxy).await;
    exchange(&mut a, &mut b, 1).await;

    // Drop one encrypted datagram. A's send nonce advances while B never sees
    // the frame; the next legitimate datagram must still decrypt. Sequential
    // Noise nonces turn this single loss into a cascade of failures and an
    // unnecessary rekey.
    drops.encrypted.store(true, Ordering::SeqCst);
    a.send_data(2, b"lost".to_vec()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    drops.encrypted.store(false, Ordering::SeqCst);

    let rtt = {
        // Both peers must be polled for a ping/pong round trip. B keeps
        // receiving while A waits for the matching Pong.
        let pump = async {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            while tokio::time::Instant::now() < deadline {
                match b.recv_data(Duration::from_millis(200)).await {
                    Ok(_) => {}
                    Err(error) if error.code == meshvia_types::ErrorCode::ConnectionTimeout => {}
                    Err(error) => panic!("responder receive failed: {error:?}"),
                }
            }
        };
        let (result, _) = tokio::join!(a.ping(Duration::from_secs(2)), pump);
        result.expect("ping after one lost datagram")
    };
    assert!(rtt < 2000);
    assert_eq!(a.epoch(), 0, "loss must not force a rekey");
    assert_eq!(b.epoch(), 0, "loss must not force a rekey");
    assert_eq!(a.status().rekeys_completed, 0);
    assert_eq!(b.status().rekeys_completed, 0);
    assert_eq!(a.status().decrypt_failures + b.status().decrypt_failures, 0);

    exchange(&mut a, &mut b, 3).await;
    proxy.task.abort();
}

#[tokio::test]
async fn an_outage_of_encrypted_frames_keeps_the_epoch_and_session() {
    let drops = Arc::new(DropFlags::default());
    let proxy = spawn_drop_proxy(drops.clone()).await;
    let (mut a, mut b) = establish_pair_via_proxy(rekey_settings(1_000_000), &proxy).await;
    exchange(&mut a, &mut b, 1).await;

    // Drop every encrypted frame for a while. Both sides send keepalives that
    // never arrive, so the receive windows simply lag; this is not evidence
    // of key divergence and must not start a handshake.
    drops.encrypted.store(true, Ordering::SeqCst);
    let _ = tokio::join!(
        a.ping(Duration::from_millis(250)),
        b.ping(Duration::from_millis(250))
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    drops.encrypted.store(false, Ordering::SeqCst);

    assert_eq!(a.epoch(), 0, "loss must not force a rekey");
    assert_eq!(b.epoch(), 0, "loss must not force a rekey");
    assert_eq!(a.status().rekeys_completed, 0);
    assert_eq!(b.status().rekeys_completed, 0);
    assert_eq!(a.status().decrypt_failures, 0);
    assert_eq!(b.status().decrypt_failures, 0);

    exchange(&mut a, &mut b, 2).await;
    assert_eq!(a.epoch(), 0);
    assert_eq!(b.epoch(), 0);
    proxy.task.abort();
}

#[tokio::test]
async fn rekey_control_completes_while_encrypted_data_is_lost() {
    let drops = Arc::new(DropFlags::default());
    let proxy = spawn_drop_proxy(drops.clone()).await;
    let (mut a, mut b) = establish_pair_via_proxy(rekey_settings(1_000_000), &proxy).await;
    exchange(&mut a, &mut b, 1).await;

    // Lose every encrypted datagram (data and keepalives) while the rekey
    // control frames still flow. The handshake must complete on its own; a
    // gap in the old epoch's nonce sequence is not a reason to abort it.
    drops.encrypted.store(true, Ordering::SeqCst);
    a.request_rekey();
    wait_for_epoch(&mut a, &mut b, 1).await;
    assert_eq!(a.epoch(), b.epoch());
    drops.encrypted.store(false, Ordering::SeqCst);

    exchange(&mut a, &mut b, 2).await;
    proxy.task.abort();
}

#[tokio::test]
async fn a_malformed_rekey_control_frame_does_not_tear_down_the_session() {
    let (mut a, mut b, socket_a, socket_b) = establish_pair(rekey_settings(1_000_000)).await;
    exchange(&mut a, &mut b, 1).await;
    let a_endpoint = socket_a.local_addr().unwrap();
    let forged = meshvia_connect::wire::Frame {
        kind: meshvia_connect::wire::FrameKind::Rekey,
        epoch: 9,
        session: a.status().session_id,
        nonce: 0,
        payload: b"not a rekey message".to_vec(),
    }
    .encode()
    .unwrap();
    socket_b.send_to(&forged, a_endpoint).await.unwrap();

    // The receiver may spend one poll consuming the invalid frame, but the
    // session must still work afterwards.
    let _ = a.recv_data(Duration::from_millis(300)).await;
    exchange(&mut a, &mut b, 2).await;
    assert!(a.status().invalid_frames >= 1);
    assert_eq!(a.epoch(), 0);
}

#[tokio::test]
async fn old_epoch_frames_are_rejected_after_the_grace_window() {
    let (mut a, mut b, socket_a, socket_b) = establish_pair(rekey_settings(1_000_000)).await;
    exchange(&mut a, &mut b, 1).await;
    let old_epoch = 0;
    let old_ciphertext = vec![0xEE; 64];

    a.request_rekey();
    wait_for_epoch(&mut a, &mut b, 1).await;
    tokio::time::sleep(Duration::from_millis(700)).await;

    let peer_a = socket_a.local_addr().unwrap();
    let stale = meshvia_connect::wire::Frame {
        kind: meshvia_connect::wire::FrameKind::Encrypted,
        epoch: old_epoch,
        session: a.status().session_id,
        nonce: 0,
        payload: old_ciphertext,
    }
    .encode()
    .unwrap();
    socket_b.send_to(&stale, peer_a).await.unwrap();

    // The stale frame must be discarded and must not break the new epoch.
    b.send_data(778, b"fresh".to_vec()).await.unwrap();
    let received = a.recv_data(Duration::from_secs(3)).await.unwrap();
    assert_eq!(received.sequence, 778);
    assert!(a.status().last_epoch_rejections >= 1);
}

#[derive(Default)]
struct DropFlags {
    encrypted: AtomicBool,
    rekey: AtomicBool,
}

struct DropProxy {
    a_side: SocketAddr,
    b_side: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

async fn spawn_drop_proxy(drops: Arc<DropFlags>) -> DropProxy {
    let p_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let p_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let a_side = p_a.local_addr().unwrap();
    let b_side = p_b.local_addr().unwrap();
    let peer_a = Arc::new(tokio::sync::Mutex::new(None::<SocketAddr>));
    let peer_b = Arc::new(tokio::sync::Mutex::new(None::<SocketAddr>));
    let task = tokio::spawn(async move {
        let mut buffer = vec![0u8; 4096];
        let mut a_buffer = vec![0u8; 4096];
        let mut b_buffer = vec![0u8; 4096];
        loop {
            tokio::select! {
                received = p_a.recv_from(&mut a_buffer) => {
                    let Ok((length, from)) = received else { continue };
                    *peer_a.lock().await = Some(from);
                    let bytes = &a_buffer[..length];
                    if should_drop(&drops, bytes) {
                        continue;
                    }
                    if let Some(target) = *peer_b.lock().await {
                        let _ = p_b.send_to(bytes, target).await;
                    }
                }
                received = p_b.recv_from(&mut b_buffer) => {
                    let Ok((length, from)) = received else { continue };
                    *peer_b.lock().await = Some(from);
                    let bytes = &b_buffer[..length];
                    if should_drop(&drops, bytes) {
                        continue;
                    }
                    if let Some(target) = *peer_a.lock().await {
                        let _ = p_a.send_to(bytes, target).await;
                    }
                }
            }
            let _ = &mut buffer;
        }
    });
    DropProxy {
        a_side,
        b_side,
        task,
    }
}

fn should_drop(drops: &DropFlags, bytes: &[u8]) -> bool {
    if bytes.len() <= 5 || bytes[3] != meshvia_connect::wire::P1_FRAME_VERSION {
        return false;
    }
    (bytes[4] == 2 && drops.encrypted.load(Ordering::SeqCst))
        || (bytes[4] == 5 && drops.rekey.load(Ordering::SeqCst))
}

async fn establish_pair_via_proxy(
    settings: RekeySettings,
    proxy: &DropProxy,
) -> (ConnectionSession, ConnectionSession) {
    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Proxy Node A");
    let record_b = identity_b.record("Proxy Node B");
    let network = NetworkId::from_bytes([32; 16]);
    let session_id = SessionId::random();
    let token = random_token_hex();
    let socket_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let socket_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());

    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a,
        record_b,
        network,
        session_id,
        token.clone(),
        socket_a,
    );
    initiator.peer_candidates = vec![Candidate::host(proxy.a_side, "proxy-a", 100)];
    initiator.direct_timeout = Duration::from_secs(5);
    initiator.rekey = settings;
    initiator.overall_timeout = Duration::from_secs(8);

    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b,
        record_a,
        network,
        session_id,
        token,
        socket_b,
    );
    responder.peer_candidates = vec![Candidate::host(proxy.b_side, "proxy-b", 100)];
    responder.overall_timeout = Duration::from_secs(8);
    responder.rekey = settings;

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let a = establish(initiator)
        .await
        .expect("proxy initiator establish");
    let b = responder_task
        .await
        .unwrap()
        .expect("proxy responder establish");
    (a, b)
}
