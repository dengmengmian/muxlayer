//! Native AnyTLS client (protocol v2, TCP streams).
//!
//! The client speaks the AnyTLS session protocol over TLS with a real session
//! layer: authentication (`sha256(password)` + padding0), a `cmdSettings`
//! frame, SOCKS5-style target addresses on stream open, stream multiplexing
//! and session reuse. UDP-over-TCP (sing-box v2 format) is not implemented;
//! UDP requests fail explicitly instead of falling back to direct egress.
//!
//! Padding is kept minimal: the authentication padding0 block is sent and the
//! default padding scheme MD5 is reported in `cmdSettings`; the split-packet
//! padding strategy is not replayed, which does not affect protocol framing.

use std::collections::HashMap;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use md5::{Digest as Md5Digest, Md5};
use meshvia_types::{ErrorCode, MeshError};
use sha2::{Digest as Sha2Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};
use zeroize::Zeroizing;

use crate::proxy::{self, NativeProxyConfig, ProxyHandshake, ProxyProbe, ProxyTarget};
use crate::snapshot::ProxyEndpoint;

const CMD_SYN: u8 = 1;
const CMD_PSH: u8 = 2;
const CMD_FIN: u8 = 3;
const CMD_SETTINGS: u8 = 4;
const CMD_ALERT: u8 = 5;
const CMD_UPDATE_PADDING_SCHEME: u8 = 6;
const CMD_SYNACK: u8 = 7;
const CMD_HEART_REQUEST: u8 = 8;
const CMD_HEART_RESPONSE: u8 = 9;
const CMD_SERVER_SETTINGS: u8 = 10;

const FRAME_HEADER_LEN: usize = 7;
const MAX_FRAME_PAYLOAD: usize = u16::MAX as usize;
const AUTH_PADDING_LEN: usize = 30;
const FRAME_CHANNEL_CAPACITY: usize = 256;
const STREAM_CHANNEL_CAPACITY: usize = 64;
const IDLE_SESSION_TIMEOUT: Duration = Duration::from_secs(60);
const IDLE_PROBE_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_IDLE_SESSIONS: usize = 8;
const MAX_PASSWORD_LEN: usize = 1024;

type PendingWrite = Pin<Box<dyn std::future::Future<Output = Result<(), ()>> + Send>>;

/// Default AnyTLS padding scheme. Its MD5 is reported in `cmdSettings` so the
/// server does not request a different scheme for a vanilla client.
pub const DEFAULT_PADDING_SCHEME: &[u8] = b"stop=8\n0=30-30\n1=100-400\n2=400-500,c,500-1000,c,500-1000,c,500-1000,c,500-1000\n3=9-9,500-1000\n4=500-1000\n5=500-1000\n6=500-1000\n7=500-1000";

pub fn default_padding_md5() -> String {
    hex::encode(Md5::digest(DEFAULT_PADDING_SCHEME))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn push_frame(out: &mut Vec<u8>, cmd: u8, sid: u32, data: &[u8]) {
    out.reserve(FRAME_HEADER_LEN + data.len());
    out.push(cmd);
    out.extend_from_slice(&sid.to_be_bytes());
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
}

/// SOCKS5-style address used by AnyTLS stream opens.
pub fn encode_socks_addr(target: &ProxyTarget) -> Result<Vec<u8>, MeshError> {
    let mut out = Vec::new();
    if let Ok(address) = target.host.parse::<std::net::Ipv4Addr>() {
        out.push(0x01);
        out.extend_from_slice(&address.octets());
    } else if let Ok(address) = target.host.parse::<std::net::Ipv6Addr>() {
        out.push(0x04);
        out.extend_from_slice(&address.octets());
    } else {
        if target.host.len() > 255 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "AnyTLS target hostname is too long",
            ));
        }
        out.push(0x03);
        out.push(target.host.len() as u8);
        out.extend_from_slice(target.host.as_bytes());
    }
    out.extend_from_slice(&target.port.to_be_bytes());
    Ok(out)
}

fn settings_frame(padding_md5: &str) -> Vec<u8> {
    let settings = format!(
        "v=2\nclient=muxlayer/{}\npadding-md5={padding_md5}",
        env!("CARGO_PKG_VERSION")
    );
    let mut out = Vec::with_capacity(FRAME_HEADER_LEN + settings.len());
    push_frame(&mut out, CMD_SETTINGS, 0, settings.as_bytes());
    out
}

fn auth_payload(password: &str) -> Vec<u8> {
    let digest = Sha256::digest(password.as_bytes());
    let mut payload = Vec::with_capacity(32 + 2 + AUTH_PADDING_LEN);
    payload.extend_from_slice(&digest);
    payload.extend_from_slice(&(AUTH_PADDING_LEN as u16).to_be_bytes());
    payload.resize(32 + 2 + AUTH_PADDING_LEN, 0);
    payload
}

#[derive(Debug)]
enum StreamEvent {
    Data(Vec<u8>),
    Eof,
    Close(String),
}

#[derive(Default)]
struct StreamTable {
    closed: bool,
    peer_v2: bool,
    heartbeat: Option<(u32, oneshot::Sender<()>)>,
    streams: HashMap<u32, mpsc::Sender<StreamEvent>>,
}

struct IdleEntry {
    seq: u64,
    since: Instant,
}

struct PoolState {
    padding_md5: String,
    next_seq: u64,
    sessions: HashMap<u64, Arc<AnyTlsSession>>,
    idle: Vec<IdleEntry>,
}

/// Session-aware AnyTLS client. One instance belongs to one node/outbound;
/// completed streams return their session to an idle pool so later requests
/// reuse the newest idle session instead of opening a fresh TLS connection.
pub struct AnyTlsClient {
    endpoint: ProxyEndpoint,
    server_name: String,
    tls_insecure: bool,
    password: Zeroizing<String>,
    timeout: Duration,
    state: StdMutex<PoolState>,
}

impl std::fmt::Debug for AnyTlsClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AnyTlsClient")
            .field("endpoint", &self.endpoint.label())
            .field("server_name", &self.server_name)
            .field("tls_insecure", &self.tls_insecure)
            .field("password", &"<redacted>")
            .finish()
    }
}

impl AnyTlsClient {
    pub fn new(
        config: &NativeProxyConfig,
        password: &str,
        timeout: Duration,
    ) -> Result<Arc<Self>, MeshError> {
        if password.is_empty() || password.len() > MAX_PASSWORD_LEN {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "AnyTLS password must be 1..=1024 bytes",
            ));
        }
        let server_name = config
            .server_name
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| config.endpoint.host.clone());
        Ok(Arc::new(Self {
            endpoint: config.endpoint.clone(),
            server_name,
            tls_insecure: config.tls_insecure,
            password: Zeroizing::new(password.to_owned()),
            timeout,
            state: StdMutex::new(PoolState {
                padding_md5: default_padding_md5(),
                next_seq: 0,
                sessions: HashMap::new(),
                idle: Vec::new(),
            }),
        }))
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, PoolState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn current_padding_md5(&self) -> String {
        self.lock_state().padding_md5.clone()
    }

    pub fn set_padding_md5(&self, md5: String) {
        if !md5.is_empty() && md5.len() <= 64 {
            self.lock_state().padding_md5 = md5;
        }
    }

    fn release_idle(&self, seq: u64) {
        let mut state = self.lock_state();
        let Some(session) = state.sessions.get(&seq).cloned() else {
            return;
        };
        if session.is_closed() || session.active.load(Ordering::SeqCst) != 0 {
            return;
        }
        let mut close_later: Vec<Arc<AnyTlsSession>> = Vec::new();
        if state.idle.iter().any(|entry| entry.seq == seq) {
            return;
        }
        state.idle.push(IdleEntry {
            seq,
            since: Instant::now(),
        });
        while state.idle.len() > MAX_IDLE_SESSIONS {
            let Some(oldest) = state
                .idle
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.since)
                .map(|(index, _)| index)
            else {
                break;
            };
            let entry = state.idle.remove(oldest);
            if let Some(session) = state.sessions.remove(&entry.seq) {
                close_later.push(session);
            }
        }
        drop(state);
        for session in close_later {
            session.fail("idle AnyTLS session closed".to_owned());
        }
    }

    fn remove_session(&self, seq: u64) {
        let mut state = self.lock_state();
        state.sessions.remove(&seq);
        state.idle.retain(|entry| entry.seq != seq);
    }

    async fn acquire_session(self: &Arc<Self>) -> Result<PendingSession, MeshError> {
        let idle_candidate = {
            let mut state = self.lock_state();
            let now = Instant::now();
            let mut expired_seqs = Vec::new();
            state.idle.retain(|entry| {
                let expired_entry = now.duration_since(entry.since) > IDLE_SESSION_TIMEOUT;
                if expired_entry {
                    expired_seqs.push(entry.seq);
                }
                !expired_entry
            });
            let mut expired = Vec::new();
            for expired_seq in expired_seqs {
                if let Some(session) = state.sessions.remove(&expired_seq) {
                    expired.push(session);
                }
            }
            let candidate = state
                .idle
                .iter()
                .enumerate()
                .filter(|(_, entry)| {
                    state
                        .sessions
                        .get(&entry.seq)
                        .map(|session| !session.is_closed())
                        .unwrap_or(false)
                })
                .max_by_key(|(_, entry)| entry.seq)
                .map(|(index, _)| index);
            let found = if let Some(index) = candidate {
                let entry = state.idle.remove(index);
                state.sessions.get(&entry.seq).cloned().filter(|session| {
                    !session.is_closed() && session.active.load(Ordering::SeqCst) == 0
                })
            } else {
                None
            };
            drop(state);
            for session in expired {
                session.fail("idle AnyTLS session expired".to_owned());
            }
            found
        };
        if let Some(session) = idle_candidate {
            let pending = PendingSession::new(session);
            if pending.session.confirm_idle(self.timeout).await {
                return Ok(pending);
            }
            // No SYN or target has been sent. Dial a fresh TLS connection
            // instead of probing more stale sessions for this request.
        }
        let seq = {
            let mut state = self.lock_state();
            state.next_seq += 1;
            state.next_seq
        };
        let session = self.create_session(seq).await?;
        {
            let mut state = self.lock_state();
            state.sessions.insert(seq, session.clone());
        }
        if session.is_closed() {
            self.remove_session(seq);
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                "AnyTLS session closed right after creation",
            ));
        }
        Ok(PendingSession::new(session))
    }

    async fn create_session(self: &Arc<Self>, seq: u64) -> Result<Arc<AnyTlsSession>, MeshError> {
        let tcp = proxy::connect_proxy(&self.endpoint, self.timeout).await?;
        let mut tls =
            proxy::tls_connect_mode(tcp, &self.server_name, self.tls_insecure, self.timeout)
                .await?;
        let auth = auth_payload(&self.password);
        let written = tokio::time::timeout(self.timeout, async {
            tls.write_all(&auth).await?;
            tls.flush().await
        })
        .await;
        match written {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("writing AnyTLS authentication failed: {error}"),
                ))
            }
            Err(_) => {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformTimeout,
                    "AnyTLS authentication write timed out",
                ))
            }
        }
        let (reader, writer) = tokio::io::split(tls);
        let (frames_tx, frames_rx) = mpsc::channel::<Vec<u8>>(FRAME_CHANNEL_CAPACITY);
        let (close_tx, close_rx) = watch::channel(false);
        let padding_md5 = self.current_padding_md5();
        let session = Arc::new(AnyTlsSession {
            seq,
            frames_tx,
            close_tx,
            streams: StdMutex::new(StreamTable::default()),
            next_sid: AtomicU32::new(0),
            active: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            settings_pending: AtomicBool::new(true),
            padding_md5,
            client: Arc::downgrade(self),
            reader_abort: StdMutex::new(None),
        });
        let writer_session = session.clone();
        tokio::spawn(async move {
            writer_loop(writer_session, frames_rx, writer, close_rx).await;
        });
        let reader_session = session.clone();
        let reader_handle = tokio::spawn(async move {
            reader_loop(reader_session, reader).await;
        });
        {
            let mut guard = session
                .reader_abort
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = Some(reader_handle.abort_handle());
        }
        Ok(session)
    }

    /// Open a tunnel stream to `target`. Reuses the newest idle session when
    /// one is available and falls back to a fresh session (with settings) when
    /// a reused session turns out to be dead.
    pub async fn connect(
        self: &Arc<Self>,
        target: &ProxyTarget,
    ) -> Result<AnyTlsStream, MeshError> {
        let address = encode_socks_addr(target)?;
        let mut last_error = None;
        for attempt in 0..2 {
            let mut pending = self.acquire_session().await?;
            let session = &pending.session;
            let reused = attempt > 0 || !session.settings_pending.load(Ordering::SeqCst);
            match session.open_stream(&address).await {
                Ok((sid, receiver)) => {
                    pending.opened = true;
                    return Ok(AnyTlsStream {
                        session: session.clone(),
                        sid,
                        receiver,
                        pending: Vec::new(),
                        pending_pos: 0,
                        eof: false,
                        local_fin: false,
                        remote_fin: false,
                        pending_write: None,
                        pending_write_len: 0,
                    });
                }
                Err(error) => {
                    session.fail(
                        error
                            .context
                            .clone()
                            .unwrap_or_else(|| error.code.name().to_owned()),
                    );
                    if reused && attempt == 0 {
                        last_error = Some(error);
                        continue;
                    }
                    return Err(error);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| {
            MeshError::with_context(ErrorCode::PlatformIo, "AnyTLS could not open a stream")
        }))
    }
}

impl Drop for AnyTlsClient {
    fn drop(&mut self) {
        // Reader/writer tasks hold strong references to each session; without
        // this, dropping a client (for example after a one-shot probe) would
        // leave the TLS connection and its tasks alive forever.
        let sessions: Vec<Arc<AnyTlsSession>> = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.idle.clear();
            state.sessions.drain().map(|(_, session)| session).collect()
        };
        for session in sessions {
            session.fail("AnyTLS client dropped".to_owned());
        }
    }
}

struct AnyTlsSession {
    seq: u64,
    frames_tx: mpsc::Sender<Vec<u8>>,
    close_tx: watch::Sender<bool>,
    streams: StdMutex<StreamTable>,
    next_sid: AtomicU32,
    active: AtomicUsize,
    closed: AtomicBool,
    settings_pending: AtomicBool,
    padding_md5: String,
    client: Weak<AnyTlsClient>,
    reader_abort: StdMutex<Option<tokio::task::AbortHandle>>,
}

// Own the active slot until the stream can take over. Cancellation can
// happen while waiting for a heartbeat or for space in the writer queue.
struct PendingSession {
    session: Arc<AnyTlsSession>,
    opened: bool,
}

impl PendingSession {
    fn new(session: Arc<AnyTlsSession>) -> Self {
        session.active.fetch_add(1, Ordering::SeqCst);
        Self {
            session,
            opened: false,
        }
    }
}

impl Drop for PendingSession {
    fn drop(&mut self) {
        if !self.opened {
            self.session.active.fetch_sub(1, Ordering::SeqCst);
            self.session
                .fail("AnyTLS session acquisition interrupted".to_owned());
        }
    }
}

impl AnyTlsSession {
    async fn confirm_idle(&self, timeout: Duration) -> bool {
        // Only one caller can claim this idle session. The previous stream
        // ID changes on each reuse, so late replies cannot satisfy a new ping.
        let sid = self.next_sid.load(Ordering::SeqCst);
        let reply = {
            let mut table = self.streams.lock().unwrap_or_else(|p| p.into_inner());
            if table.closed {
                return false;
            }
            if !table.peer_v2 {
                return true;
            }
            let (tx, rx) = oneshot::channel();
            table.heartbeat = Some((sid, tx));
            rx
        };
        let mut ping = Vec::with_capacity(FRAME_HEADER_LEN);
        push_frame(&mut ping, CMD_HEART_REQUEST, sid, &[]);
        tokio::time::timeout(timeout.min(IDLE_PROBE_TIMEOUT), async {
            self.frames_tx.send(ping).await.is_ok() && reply.await.is_ok() && !self.is_closed()
        })
        .await
        .unwrap_or(false)
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    async fn open_stream(
        self: &Arc<Self>,
        address: &[u8],
    ) -> Result<(u32, mpsc::Receiver<StreamEvent>), MeshError> {
        let sid = self.next_sid.fetch_add(1, Ordering::SeqCst) + 1;
        let (sender, receiver) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
        {
            let mut table = self
                .streams
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if table.closed {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformIo,
                    "AnyTLS session is closed",
                ));
            }
            table.streams.insert(sid, sender);
        }
        let mut chunk = Vec::with_capacity(FRAME_HEADER_LEN * 3 + address.len() + 96);
        if self.settings_pending.swap(false, Ordering::SeqCst) {
            chunk.extend_from_slice(&settings_frame(&self.padding_md5));
        }
        push_frame(&mut chunk, CMD_SYN, sid, &[]);
        push_frame(&mut chunk, CMD_PSH, sid, address);
        if self.frames_tx.send(chunk).await.is_err() {
            self.remove_stream(sid);
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                "AnyTLS session writer is closed",
            ));
        }
        if self.is_closed() {
            let _ = self
                .streams
                .lock()
                .map(|mut table| table.streams.remove(&sid));
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                "AnyTLS session closed while opening a stream",
            ));
        }
        Ok((sid, receiver))
    }

    fn remove_stream(&self, sid: u32) -> Option<mpsc::Sender<StreamEvent>> {
        self.streams
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .streams
            .remove(&sid)
    }

    fn close_local(&self, sid: u32) {
        self.remove_stream(sid);
        let previous = self.active.fetch_sub(1, Ordering::SeqCst);
        if previous == 1 {
            if let Some(client) = self.client.upgrade() {
                client.release_idle(self.seq);
            }
        }
    }

    fn send_control_frame(&self, cmd: u8, sid: u32) {
        if self.is_closed() {
            return;
        }
        let mut chunk = Vec::with_capacity(FRAME_HEADER_LEN);
        push_frame(&mut chunk, cmd, sid, &[]);
        match self.frames_tx.try_send(chunk) {
            Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => {}
            Err(mpsc::error::TrySendError::Full(chunk)) => {
                let sender = self.frames_tx.clone();
                tokio::spawn(async move {
                    let _ = sender.send(chunk).await;
                });
            }
        }
    }

    fn fail(&self, reason: String) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = self.close_tx.send(true);
        let drained: Vec<mpsc::Sender<StreamEvent>> = {
            let mut table = self
                .streams
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            table.closed = true;
            table.heartbeat = None;
            table.streams.drain().map(|(_, sender)| sender).collect()
        };
        for sender in drained {
            let _ = sender.try_send(StreamEvent::Close(reason.clone()));
        }
        if let Some(abort) = self
            .reader_abort
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            abort.abort();
        }
        if let Some(client) = self.client.upgrade() {
            client.remove_session(self.seq);
        }
    }
}

async fn writer_loop(
    session: Arc<AnyTlsSession>,
    mut frames: mpsc::Receiver<Vec<u8>>,
    mut writer: impl AsyncWrite + Unpin,
    mut close_rx: watch::Receiver<bool>,
) {
    // Closing a failed session must interrupt a blocked write or flush too.
    let write_frames = async {
        while let Some(chunk) = frames.recv().await {
            writer.write_all(&chunk).await?;
            writer.flush().await?;
        }
        io::Result::Ok(())
    };
    tokio::select! {
        biased;
        _ = close_rx.changed() => {}
        result = write_frames => {
            if let Err(error) = result {
                session.fail(format!("writing to AnyTLS server failed: {error}"));
            }
        }
    }
}

async fn reader_loop(session: Arc<AnyTlsSession>, mut reader: impl AsyncRead + Unpin) {
    let mut header = [0u8; FRAME_HEADER_LEN];
    loop {
        if let Err(error) = reader.read_exact(&mut header).await {
            session.fail(format!("AnyTLS session closed: {error}"));
            return;
        }
        let cmd = header[0];
        let sid = u32::from_be_bytes([header[1], header[2], header[3], header[4]]);
        let len = u16::from_be_bytes([header[5], header[6]]) as usize;
        let mut payload = if len > 0 {
            let mut data = vec![0u8; len];
            if let Err(error) = reader.read_exact(&mut data).await {
                session.fail(format!("reading AnyTLS frame failed: {error}"));
                return;
            }
            Some(data)
        } else {
            None
        };
        match cmd {
            CMD_PSH => {
                let Some(data) = payload.take() else { continue };
                let sender = session
                    .streams
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .streams
                    .get(&sid)
                    .cloned();
                if let Some(sender) = sender {
                    if sender.send(StreamEvent::Data(data)).await.is_err() {
                        session.remove_stream(sid);
                    }
                }
            }
            CMD_FIN => {
                if let Some(sender) = session.remove_stream(sid) {
                    let _ = sender.send(StreamEvent::Eof).await;
                }
            }
            CMD_SYNACK => {
                if let Some(data) = payload.take() {
                    let message = String::from_utf8_lossy(&data).into_owned();
                    if let Some(sender) = session.remove_stream(sid) {
                        let _ = sender
                            .send(StreamEvent::Close(format!(
                                "AnyTLS remote error: {message}"
                            )))
                            .await;
                    }
                }
            }
            CMD_ALERT => {
                let message = payload
                    .as_deref()
                    .map(String::from_utf8_lossy)
                    .map(|text| text.into_owned())
                    .unwrap_or_default();
                session.fail(format!("AnyTLS server alert: {message}"));
                return;
            }
            CMD_UPDATE_PADDING_SCHEME => {
                if let Some(data) = payload.take() {
                    if std::str::from_utf8(&data).is_ok() {
                        let md5 = hex::encode(Md5::digest(&data));
                        if let Some(client) = session.client.upgrade() {
                            client.set_padding_md5(md5);
                        }
                    }
                }
            }
            CMD_SERVER_SETTINGS => {
                // A peer that never advertises v2 is a v1 peer.
                if payload
                    .as_deref()
                    .and_then(|bytes| std::str::from_utf8(bytes).ok())
                    .is_some_and(|settings| settings.lines().any(|line| line == "v=2"))
                {
                    session
                        .streams
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .peer_v2 = true;
                }
            }
            CMD_HEART_RESPONSE if len == 0 => {
                let mut table = session.streams.lock().unwrap_or_else(|p| p.into_inner());
                if table
                    .heartbeat
                    .as_ref()
                    .is_some_and(|(expected, _)| *expected == sid)
                {
                    if let Some((_, reply)) = table.heartbeat.take() {
                        let _ = reply.send(());
                    }
                }
            }
            CMD_HEART_REQUEST => {
                session.send_control_frame(CMD_HEART_RESPONSE, sid);
            }
            _ => {
                // Payloads above were already fully read and are discarded.
            }
        }
    }
}

/// One multiplexed AnyTLS byte stream implementing `AsyncRead + AsyncWrite`.
pub struct AnyTlsStream {
    session: Arc<AnyTlsSession>,
    sid: u32,
    receiver: mpsc::Receiver<StreamEvent>,
    pending: Vec<u8>,
    pending_pos: usize,
    eof: bool,
    local_fin: bool,
    remote_fin: bool,
    pending_write: Option<PendingWrite>,
    pending_write_len: usize,
}

impl AnyTlsStream {
    fn send_fin(&mut self) {
        if self.local_fin {
            return;
        }
        self.local_fin = true;
        // AnyTLS `cmdFIN` closes the stream on both sides; the peer is not
        // required to echo a FIN back. Mark the read side finished here so a
        // relay waiting for EOF after shutdown releases the stream (and the
        // session's active slot) instead of hanging until the app exits.
        self.eof = true;
        self.session.send_control_frame(CMD_FIN, self.sid);
    }
}

impl Drop for AnyTlsStream {
    fn drop(&mut self) {
        if !self.local_fin && !self.remote_fin {
            self.session.send_control_frame(CMD_FIN, self.sid);
        }
        self.session.close_local(self.sid);
    }
}

impl AsyncRead for AnyTlsStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if this.pending_pos < this.pending.len() {
                let available = &this.pending[this.pending_pos..];
                let take = available.len().min(buf.remaining());
                buf.put_slice(&available[..take]);
                this.pending_pos += take;
                if this.pending_pos >= this.pending.len() {
                    this.pending.clear();
                    this.pending_pos = 0;
                }
                return Poll::Ready(Ok(()));
            }
            if this.eof {
                return Poll::Ready(Ok(()));
            }
            match this.receiver.poll_recv(cx) {
                Poll::Ready(Some(StreamEvent::Data(data))) => {
                    this.pending = data;
                    this.pending_pos = 0;
                }
                Poll::Ready(Some(StreamEvent::Eof)) => {
                    this.eof = true;
                    this.remote_fin = true;
                }
                Poll::Ready(Some(StreamEvent::Close(reason))) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        reason,
                    )));
                }
                Poll::Ready(None) => {
                    this.eof = true;
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

impl AsyncWrite for AnyTlsStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if let Some(mut pending) = this.pending_write.take() {
            return match pending.as_mut().poll(cx) {
                Poll::Ready(result) => {
                    let len = this.pending_write_len;
                    this.pending_write_len = 0;
                    match result {
                        Ok(()) => Poll::Ready(Ok(len)),
                        Err(()) => Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            "AnyTLS session is closed",
                        ))),
                    }
                }
                Poll::Pending => {
                    this.pending_write = Some(pending);
                    Poll::Pending
                }
            };
        }
        if this.local_fin {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "AnyTLS stream is shut down",
            )));
        }
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let take = buf.len().min(MAX_FRAME_PAYLOAD);
        let mut chunk = Vec::with_capacity(FRAME_HEADER_LEN + take);
        push_frame(&mut chunk, CMD_PSH, this.sid, &buf[..take]);
        let sender = this.session.frames_tx.clone();
        let mut future: PendingWrite =
            Box::pin(async move { sender.send(chunk).await.map_err(|_| ()) });
        match future.as_mut().poll(cx) {
            Poll::Ready(Ok(())) => Poll::Ready(Ok(take)),
            Poll::Ready(Err(())) => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "AnyTLS session is closed",
            ))),
            Poll::Pending => {
                this.pending_write = Some(future);
                this.pending_write_len = take;
                Poll::Pending
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.send_fin();
        Poll::Ready(Ok(()))
    }
}

/// Probe an AnyTLS node with a real session, authentication and stream open,
/// then wait for the first byte from the probe target. A closed session before
/// any byte is reported as authentication failure.
pub async fn probe(
    endpoint: &ProxyEndpoint,
    server_name: Option<&str>,
    tls_insecure: bool,
    password: &str,
    target: &ProxyTarget,
    timeout: Duration,
) -> ProxyProbe {
    let mut probe = ProxyProbe {
        protocol: proxy::ProxyProtocol::AnyTls,
        endpoint: endpoint.clone(),
        target: target.clone(),
        handshake: ProxyHandshake::Unreachable,
        tcp_reachable: false,
        tcp_connect_supported: false,
        udp_supported: Some(false),
        latency_ms: None,
        detail: String::new(),
        observed_at_ms: now_ms(),
    };
    let started = Instant::now();
    let config = NativeProxyConfig {
        protocol: proxy::ProxyProtocol::AnyTls,
        endpoint: endpoint.clone(),
        secret_reference: None,
        server_name: server_name.map(str::to_owned),
        tls_insecure,
    };
    let client = match AnyTlsClient::new(&config, password, timeout) {
        Ok(client) => client,
        Err(error) => {
            probe.handshake = ProxyHandshake::Unsupported;
            probe.detail = error
                .context
                .unwrap_or_else(|| error.code.name().to_owned());
            probe.latency_ms = Some(started.elapsed().as_millis() as u64);
            return probe;
        }
    };
    let mut stream = match client.connect(target).await {
        Ok(stream) => {
            probe.tcp_reachable = true;
            stream
        }
        Err(error) => {
            let context = error
                .context
                .unwrap_or_else(|| error.code.name().to_owned());
            probe.handshake = match error.code {
                ErrorCode::PlatformTimeout => ProxyHandshake::Timeout,
                ErrorCode::InvalidConfiguration => ProxyHandshake::Unsupported,
                ErrorCode::HandshakeFailed => {
                    probe.tcp_reachable = true;
                    ProxyHandshake::Rejected
                }
                ErrorCode::PlatformIo if context.contains("unreachable") => {
                    ProxyHandshake::Unreachable
                }
                _ => {
                    probe.tcp_reachable = true;
                    ProxyHandshake::Rejected
                }
            };
            probe.detail = context;
            probe.latency_ms = Some(started.elapsed().as_millis() as u64);
            return probe;
        }
    };
    let request = format!(
        "HEAD / HTTP/1.0\r\nHost: {}\r\nConnection: close\r\n\r\n",
        target.host
    );
    if let Err(error) = stream.write_all(request.as_bytes()).await {
        probe.handshake = ProxyHandshake::Rejected;
        probe.detail = format!("writing through AnyTLS failed: {error}");
        probe.latency_ms = Some(started.elapsed().as_millis() as u64);
        return probe;
    }
    let mut first = [0u8; 1];
    match tokio::time::timeout(timeout, stream.read(&mut first)).await {
        Ok(Ok(0)) => {
            probe.handshake = ProxyHandshake::AuthenticationFailed;
            probe.detail =
                "AnyTLS server closed the connection (wrong password or target unreachable)"
                    .to_owned();
        }
        Ok(Ok(_)) => {
            probe.handshake = ProxyHandshake::Available;
            probe.tcp_connect_supported = true;
            probe.detail = "AnyTLS tunnel accepted and target responded".to_owned();
        }
        Ok(Err(error))
            if error.kind() == io::ErrorKind::UnexpectedEof
                || error.kind() == io::ErrorKind::ConnectionReset
                || error.kind() == io::ErrorKind::BrokenPipe =>
        {
            probe.handshake = ProxyHandshake::AuthenticationFailed;
            probe.detail =
                "AnyTLS server closed the connection (wrong password or target unreachable)"
                    .to_owned();
        }
        Ok(Err(error)) => {
            probe.handshake = if error.kind() == io::ErrorKind::TimedOut {
                ProxyHandshake::Timeout
            } else {
                ProxyHandshake::Rejected
            };
            probe.detail = format!("reading through AnyTLS failed: {error}");
        }
        Err(_) => {
            probe.handshake = ProxyHandshake::Timeout;
            probe.detail = "AnyTLS probe timed out waiting for the target".to_owned();
        }
    }
    probe.latency_ms = Some(started.elapsed().as_millis() as u64);
    probe
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_padding_scheme_md5_matches_reference() {
        assert_eq!(default_padding_md5(), "75cff2ad89aadf5e257059ee571ebe11");
    }

    #[test]
    fn socks_address_encoding_matches_rfc1928() {
        let target = ProxyTarget::new("example.com", 443).unwrap();
        let encoded = encode_socks_addr(&target).unwrap();
        assert_eq!(encoded[0], 0x03);
        assert_eq!(encoded[1] as usize, "example.com".len());
        assert_eq!(&encoded[2..2 + "example.com".len()], b"example.com");
        assert_eq!(&encoded[encoded.len() - 2..], &443u16.to_be_bytes());

        let ipv4 = ProxyTarget::new("1.2.3.4", 80).unwrap();
        let encoded = encode_socks_addr(&ipv4).unwrap();
        assert_eq!(&encoded, &[0x01, 1, 2, 3, 4, 0, 80]);

        let ipv6 = ProxyTarget::new("2001:db8::1", 443).unwrap();
        let encoded = encode_socks_addr(&ipv6).unwrap();
        assert_eq!(encoded.len(), 1 + 16 + 2);
        assert_eq!(encoded[0], 0x04);
    }

    #[test]
    fn frame_header_layout_is_command_stream_length() {
        let mut out = Vec::new();
        push_frame(&mut out, CMD_PSH, 0x01020304, b"abc");
        assert_eq!(out[0], CMD_PSH);
        assert_eq!(&out[1..5], &[1, 2, 3, 4]);
        assert_eq!(&out[5..7], &[0, 3]);
        assert_eq!(&out[7..], b"abc");
    }

    #[test]
    fn auth_payload_is_sha256_password_plus_padding() {
        let payload = auth_payload("secret");
        let expected = Sha256::digest(b"secret");
        assert_eq!(&payload[..32], expected.as_slice());
        assert_eq!(&payload[32..34], &(AUTH_PADDING_LEN as u16).to_be_bytes());
        assert_eq!(payload.len(), 34 + AUTH_PADDING_LEN);
        assert!(payload[34..].iter().all(|byte| *byte == 0));
    }

    fn idle_session(
        port: u16,
    ) -> (
        Arc<AnyTlsClient>,
        Arc<AnyTlsSession>,
        mpsc::Receiver<Vec<u8>>,
    ) {
        let config = NativeProxyConfig {
            protocol: proxy::ProxyProtocol::AnyTls,
            endpoint: ProxyEndpoint {
                host: "127.0.0.1".to_owned(),
                port,
            },
            secret_reference: None,
            server_name: None,
            tls_insecure: false,
        };
        let client = AnyTlsClient::new(&config, "password", Duration::from_millis(250)).unwrap();
        let (frames_tx, frames_rx) = mpsc::channel::<Vec<u8>>(8);
        let (close_tx, _close_rx) = watch::channel(false);
        let session = Arc::new(AnyTlsSession {
            seq: 1,
            frames_tx,
            close_tx,
            streams: StdMutex::new(StreamTable::default()),
            next_sid: AtomicU32::new(1),
            active: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            settings_pending: AtomicBool::new(false),
            padding_md5: default_padding_md5(),
            client: Arc::downgrade(&client),
            reader_abort: StdMutex::new(None),
        });
        client.lock_state().sessions.insert(1, session.clone());
        client.release_idle(1);
        (client, session, frames_rx)
    }

    #[test]
    fn dropping_client_marks_tracked_sessions_closed() {
        let (client, session, _) = idle_session(9);
        assert!(!session.is_closed());
        drop(client);
        assert!(session.is_closed(), "client drop must close its sessions");
    }

    async fn negotiate_v2(
        session: &Arc<AnyTlsSession>,
        frames: &mut mpsc::Receiver<Vec<u8>>,
    ) -> tokio::io::DuplexStream {
        let (mut peer, reader) = tokio::io::duplex(128);
        let task = tokio::spawn(reader_loop(session.clone(), reader));
        *session.reader_abort.lock().unwrap() = Some(task.abort_handle());
        let mut settings = Vec::new();
        push_frame(&mut settings, CMD_SERVER_SETTINGS, 0, b"v=2\n");
        // A reply to the peer's ping proves the settings were consumed.
        push_frame(&mut settings, CMD_HEART_REQUEST, 42, &[]);
        peer.write_all(&settings).await.unwrap();
        assert_eq!(frames.recv().await.unwrap()[0], CMD_HEART_RESPONSE);
        peer
    }

    #[tokio::test]
    async fn v1_idle_session_reuses_without_sending_v2_frames() {
        let (client, _, mut frames) = idle_session(9);
        let target = ProxyTarget::new("example.test", 443).unwrap();
        let _stream = client.connect(&target).await.unwrap();
        assert_eq!(frames.recv().await.unwrap()[0], CMD_SYN);
    }

    #[tokio::test]
    async fn v2_idle_reuse_requires_a_matching_heartbeat_and_cancellation_evicts() {
        let (client, session, mut frames) = idle_session(9);
        let mut peer = negotiate_v2(&session, &mut frames).await;
        let target = ProxyTarget::new("example.test", 443).unwrap();
        let mut previous = None;
        for _ in 0..2 {
            let mut open = Box::pin(client.connect(&target));
            let ping = tokio::select! {
                biased;
                _ = &mut open => panic!("reused a session before a heartbeat reply"),
                frame = frames.recv() => frame.unwrap(),
            };
            assert_eq!(ping[0], CMD_HEART_REQUEST);
            assert_eq!(ping.len(), FRAME_HEADER_LEN);
            let sid = u32::from_be_bytes(ping[1..5].try_into().unwrap());
            let mut reply = Vec::new();
            if let Some(old) = previous {
                assert_ne!(sid, old);
                push_frame(&mut reply, CMD_HEART_RESPONSE, old, &[]);
                push_frame(&mut reply, CMD_HEART_REQUEST, 99, &[]);
                peer.write_all(&reply).await.unwrap();
                tokio::select! {
                    biased;
                    _ = &mut open => panic!("accepted stale heartbeat"),
                    frame = frames.recv() => assert_eq!(frame.unwrap()[0], CMD_HEART_RESPONSE),
                }
                drop(open);
                assert!(session.is_closed());
                assert!(client.lock_state().sessions.is_empty());
                return;
            }
            previous = Some(sid);
            push_frame(&mut reply, CMD_HEART_RESPONSE, sid, &[]);
            peer.write_all(&reply).await.unwrap();
            let stream = open.await.unwrap();
            assert!(Arc::ptr_eq(&session, &stream.session));
            assert_eq!(frames.recv().await.unwrap()[0], CMD_SYN);
            drop(stream);
            assert_eq!(frames.recv().await.unwrap()[0], CMD_FIN);
        }
    }

    #[tokio::test]
    async fn cancelling_a_blocked_stream_open_after_a_probe_retires_the_session() {
        let (client, session, mut frames) = idle_session(9);
        let mut peer = negotiate_v2(&session, &mut frames).await;
        let target = ProxyTarget::new("example.test", 443).unwrap();
        let mut open = Box::pin(client.connect(&target));
        let mut ping = tokio::select! {
            _ = &mut open => panic!("reused before heartbeat"),
            frame = frames.recv() => frame.unwrap(),
        };
        assert_eq!(ping[0], CMD_HEART_REQUEST);
        while session.frames_tx.try_send(vec![]).is_ok() {}
        ping[0] = CMD_HEART_RESPONSE;
        peer.write_all(&ping).await.unwrap();
        tokio::select! {
            _ = &mut open => panic!("opened despite a full queue"),
            result = tokio::time::timeout(Duration::from_secs(1), async {
                while session.streams.lock().unwrap().streams.is_empty() {
                    tokio::task::yield_now().await;
                }
            }) => result.expect("waiting for stream registration"),
        }
        assert_eq!(session.active.load(Ordering::SeqCst), 1);
        drop(open);
        assert!(session.is_closed());
        assert_eq!(session.active.load(Ordering::SeqCst), 0);
        assert!(session.streams.lock().unwrap().streams.is_empty());
        assert!(client.lock_state().sessions.is_empty());
    }

    #[tokio::test]
    async fn silent_v2_idle_session_is_evicted_before_a_new_dial() {
        // Reserve an unlistened loopback port so the fresh dial is observable
        // without invoking TLS or touching a real upstream.
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let (client, session, mut frames) = idle_session(socket.local_addr().unwrap().port());
        let _silent_peer = negotiate_v2(&session, &mut frames).await;
        let target = ProxyTarget::new("example.test", 443).unwrap();
        let result = tokio::time::timeout(Duration::from_secs(2), client.connect(&target))
            .await
            .expect("no fresh dial");
        let Err(error) = result else {
            panic!("accepted a silent session")
        };
        assert!(matches!(
            error.code,
            ErrorCode::PlatformIo | ErrorCode::PlatformTimeout
        ));
        assert!(error.context.unwrap().contains(&client.endpoint.label()));
        assert!(session.is_closed());
        assert_eq!(frames.try_recv().unwrap()[0], CMD_HEART_REQUEST);
        assert!(frames.try_recv().is_err(), "sent a stream to a silent peer");
    }

    #[tokio::test]
    async fn failure_stops_a_blocked_session_writer() {
        let (_client, session, frames) = idle_session(9);
        let (mut peer, writer) = tokio::io::duplex(1);
        let task = tokio::spawn(writer_loop(
            session.clone(),
            frames,
            writer,
            session.close_tx.subscribe(),
        ));
        session.send_control_frame(CMD_HEART_REQUEST, 1);
        assert_eq!(peer.read_u8().await.unwrap(), CMD_HEART_REQUEST);
        session.fail("probe cancelled".to_owned());
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("writer still blocked")
            .unwrap();
    }
}
