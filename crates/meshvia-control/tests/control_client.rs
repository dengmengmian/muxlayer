#![cfg(unix)]

use meshvia_control::{
    decode_request, encode_frame, Command, ControlClient, Response, ResponseBody, MAX_FRAME_BYTES,
};
use meshvia_platform::{TunAddress, TunConfig};
use meshvia_types::{ErrorCode, InstanceId, MeshError, NetworkId};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;
use tokio::task::JoinHandle;

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn socket_path() -> PathBuf {
    std::env::temp_dir().join(format!(
        "meshvia-control-test-{}-{}.sock",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ))
}

fn tunnel() -> TunConfig {
    TunConfig {
        instance_id: InstanceId::new("control-test").unwrap(),
        network_id: NetworkId::from_bytes([7; 16]),
        display_name: "MeshVia Control Test".into(),
        addresses: vec![TunAddress {
            address: "10.88.0.1".parse().unwrap(),
            prefix_len: 24,
        }],
        mtu: 1420,
        routes: vec![],
        dns_servers: vec![],
        split_tunnel: true,
    }
}

async fn spawn_server<F>(path: &PathBuf, respond: F) -> JoinHandle<()>
where
    F: FnOnce(meshvia_control::Request) -> Response + Send + 'static,
{
    let listener = UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = Vec::new();
        {
            let mut limited = (&mut stream).take((MAX_FRAME_BYTES as u64) + 1);
            limited.read_to_end(&mut buffer).await.unwrap();
        }
        let request = decode_request(&buffer).unwrap();
        let response = respond(request);
        stream
            .write_all(&encode_frame(&response).unwrap())
            .await
            .unwrap();
    })
}

#[tokio::test]
async fn client_and_server_exchange_typed_control_frames() {
    let path = socket_path();
    let server = spawn_server(&path, |request| {
        assert!(matches!(&request.command, Command::Start { tunnel } if tunnel.mtu == 1420));
        Response::new(request.id, ResponseBody::Accepted)
    })
    .await;

    let client = ControlClient::with_socket_path(path.clone());
    let body = client
        .request(Command::Start { tunnel: tunnel() })
        .await
        .unwrap();
    assert_eq!(body, ResponseBody::Accepted);
    server.await.unwrap();
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn missing_native_host_is_not_simulated_as_success() {
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let client = ControlClient::with_socket_path(path);
    let error = client.request(Command::Status).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NativeHostUnavailable);
}

#[tokio::test]
async fn typed_error_responses_preserve_their_numeric_code() {
    let path = socket_path();
    let server = spawn_server(&path, |request| {
        Response::error(
            request.id,
            MeshError::with_context(ErrorCode::ControlUnauthorized, "peer uid differs"),
        )
    })
    .await;
    let client = ControlClient::with_socket_path(path.clone());
    let error = client.request(Command::Status).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::ControlUnauthorized);
    assert!(error.context.unwrap().contains("peer uid"));
    server.await.unwrap();
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn protocol_mismatch_from_the_host_is_rejected() {
    let path = socket_path();
    let server = spawn_server(&path, |request| Response {
        protocol: 99,
        id: request.id,
        body: ResponseBody::Accepted,
    })
    .await;
    let client = ControlClient::with_socket_path(path.clone());
    let error = client.request(Command::Stop).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NativeHostProtocolMismatch);
    server.await.unwrap();
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn response_id_mismatch_is_rejected() {
    let path = socket_path();
    let server = spawn_server(&path, |_request| {
        Response::new("different-id", ResponseBody::Accepted)
    })
    .await;
    let client = ControlClient::with_socket_path(path.clone());
    let error = client.request(Command::Stop).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidFrame);
    server.await.unwrap();
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn request_timeout_is_typed() {
    let path = socket_path();
    let listener = UnixListener::bind(&path).unwrap();
    let server = tokio::spawn(async move {
        let (_stream, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
    });
    let client =
        ControlClient::with_socket_path(path.clone()).with_timeout(Duration::from_millis(100));
    let error = client.request(Command::Status).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::ControlTimeout);
    server.abort();
    let _ = std::fs::remove_file(path);
}
