//! Real SFTP upload/download integrity test over the Mesh relay.
//!
//! This exercises the production `SftpManager`, not a mock or a local file
//! copy: a pattern (64 KiB by default, or `MESHVIA_SFTP_TEST_BYTES`) is uploaded
//! to the real remote account, downloaded back to a different path, and both
//! SHA-256 values are compared with the local source.
//!
//! ```text
//! MESHVIA_SSH_TEST_HOST=10.x.y.z MESHVIA_SSH_TEST_USER=... MESHVIA_SSH_TEST_KEY=... \
//! cargo test -p meshvia-desktop --test sftp_transfer -- --ignored --nocapture
//! ```

use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

use meshvia_connect::identity::DeviceId;
use meshvia_desktop::{SftpManager, SshManager, TransferEvent};
use sha2::{Digest, Sha256};

fn config() -> Option<(IpAddr, String, PathBuf)> {
    let host = std::env::var("MESHVIA_SSH_TEST_HOST").ok()?;
    let user = std::env::var("MESHVIA_SSH_TEST_USER").ok()?;
    let key = std::env::var("MESHVIA_SSH_TEST_KEY").ok()?;
    Some((host.parse().ok()?, user, PathBuf::from(key)))
}

fn test_device() -> DeviceId {
    DeviceId::parse(&"5e".repeat(32)).expect("device id")
}

fn hex_digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

async fn wait_completed(
    mut transfer: meshvia_desktop::Transfer,
    budget: Duration,
) -> (String, u64, String) {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        let event = tokio::time::timeout_at(deadline, transfer.events.recv())
            .await
            .expect("transfer timed out")
            .expect("transfer event stream ended");
        match event {
            TransferEvent::Progress { .. } => {}
            TransferEvent::Completed {
                sha256,
                size,
                remote_path,
                ..
            } => return (sha256, size, remote_path),
            TransferEvent::Failed { message, .. } => panic!("transfer failed: {message}"),
            TransferEvent::Cancelled { .. } => panic!("transfer cancelled"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires MESHVIA_SSH_TEST_HOST / USER / KEY"]
async fn upload_and_download_round_trip_preserves_sha256() {
    let Some((address, username, key_path)) = config() else {
        eprintln!("MESHVIA_SSH_TEST_HOST / USER / KEY are not set; skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!(
        "meshvia-sftp-roundtrip-{}-{}",
        std::process::id(),
        meshvia_connect::wire::now_ms()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let ssh = SshManager::new(&dir).expect("ssh manager");
    let device = test_device();
    let fingerprint = match ssh.inspect_host_key(device, address).await {
        Ok(inspection) => inspection.fingerprint,
        Err(error) => error
            .host_key
            .as_ref()
            .map(|prompt| prompt.fingerprint.clone())
            .unwrap_or_else(|| panic!("inspect host key: {error:?}")),
    };
    ssh.trust_host_key(device, &fingerprint, false)
        .expect("trust host key");
    let sftp = SftpManager::new(std::sync::Arc::new(ssh));
    let (session, _home) = sftp
        .open_profile(device, address, &username, &key_path)
        .await
        .expect("open sftp");

    let suffix = format!("{}-{}", std::process::id(), meshvia_connect::wire::now_ms());
    let remote = format!("/tmp/meshvia-sftp-roundtrip-{suffix}.bin");
    let local_source = dir.join("source.bin");
    let local_download = dir.join("download.bin");
    let bytes = std::env::var("MESHVIA_SFTP_TEST_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(64 * 1024);
    let payload: Vec<u8> = (0..bytes as u32)
        .map(|index| (index.wrapping_mul(31) ^ (index >> 8)) as u8)
        .collect();
    std::fs::write(&local_source, &payload).expect("write source");
    let expected = hex_digest(&payload);

    let transfer = sftp
        .start_upload(&session, &local_source, &remote, true)
        .await
        .expect("start upload");
    let (uploaded_sha, uploaded_size, uploaded_path) =
        wait_completed(transfer, Duration::from_secs(180)).await;
    assert_eq!(uploaded_size, payload.len() as u64);
    assert_eq!(uploaded_sha, expected, "uploaded bytes changed");
    assert_eq!(uploaded_path, remote);

    let transfer = sftp
        .start_download(&session, &remote, &local_download, true)
        .await
        .expect("start download");
    let (downloaded_sha, downloaded_size, downloaded_path) =
        wait_completed(transfer, Duration::from_secs(180)).await;
    assert_eq!(downloaded_size, payload.len() as u64);
    assert_eq!(downloaded_sha, expected, "downloaded bytes changed");
    assert_eq!(downloaded_path, remote);
    let round_trip = std::fs::read(&local_download).expect("read download");
    assert_eq!(hex_digest(&round_trip), expected);

    sftp.remove(&session, &remote, false)
        .await
        .expect("remove remote file");
    sftp.close(&session).await;
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "MESHVIA_SFTP_PASS bytes={} sha256={}",
        payload.len(),
        expected
    );
}
