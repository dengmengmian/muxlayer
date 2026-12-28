//! 阻塞的 CodeLeveler Unix socket 客户端。
//!
//! 一次命令一条连接。Subscribe 在 ack 之后占住连接，只读事件。
//! 命令是否可以重试由调用方决定：这里不会自动再发一帧。

#![cfg_attr(not(unix), allow(unused_imports))]

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use super::leveler_wire::{
    self, response_error, response_kind, tagged, DecodedFrame, ResponseError, WireError,
};

#[cfg(unix)]
use std::os::unix::net::UnixStream;

#[derive(Debug)]
pub struct Subscription {
    #[cfg(unix)]
    stream: UnixStream,
}

impl Subscription {
    pub fn set_timeout(&self, timeout: Duration) -> Result<(), WireError> {
        #[cfg(unix)]
        {
            self.stream
                .set_read_timeout(Some(timeout))
                .map_err(|err| WireError::Io(err.to_string()))?;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = timeout;
            Err(WireError::Protocol(
                "unix socket client is unavailable".into(),
            ))
        }
    }

    /// `Ok(None)` 是对端关掉了订阅。超时是 `Err(Timeout)`，不代表执行结束。
    pub fn recv(&mut self) -> Result<Option<Value>, WireError> {
        #[cfg(unix)]
        {
            match leveler_wire::read_frame(&mut self.stream) {
                Ok(frame) => Ok(Some(frame.body)),
                Err(WireError::Incomplete) => Ok(None),
                Err(err) => Err(err),
            }
        }
        #[cfg(not(unix))]
        {
            Err(WireError::Protocol(
                "unix socket client is unavailable".into(),
            ))
        }
    }
}

pub fn request(path: &Path, timeout: Duration, body: &Value) -> Result<DecodedFrame, WireError> {
    #[cfg(unix)]
    {
        let mut stream = connect(path, timeout)?;
        leveler_wire::write_frame(&mut stream, body)?;
        leveler_wire::read_frame(&mut stream)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, timeout, body);
        Err(WireError::Protocol(
            "unix socket client is unavailable".into(),
        ))
    }
}

pub fn subscribe(
    path: &Path,
    timeout: Duration,
    session_id: Option<&str>,
) -> Result<Subscription, WireError> {
    #[cfg(unix)]
    {
        let mut stream = connect(path, timeout)?;
        let body = tagged(
            "subscribe",
            Some(json!({
                "session_id": session_id,
                "client_kind": "local_interactive",
            })),
        );
        leveler_wire::write_frame(&mut stream, &body)?;
        let ack = leveler_wire::read_frame(&mut stream)?;
        if let Some(err) = response_error(&ack.body) {
            return Err(error_to_wire(err));
        }
        if response_kind(&ack.body) != "ack" {
            return Err(WireError::Protocol(format!(
                "subscribe expected ack, got {}",
                response_kind(&ack.body)
            )));
        }
        Ok(Subscription { stream })
    }
    #[cfg(not(unix))]
    {
        let _ = (path, timeout, session_id);
        Err(WireError::Protocol(
            "unix socket client is unavailable".into(),
        ))
    }
}

pub fn call(path: &Path, timeout: Duration, body: &Value) -> Result<Value, WireError> {
    let frame = request(path, timeout, body)?;
    if let Some(err) = response_error(&frame.body) {
        return Err(error_to_wire(err));
    }
    Ok(frame.body)
}

/// 一条会改变会话的命令失败了。`maybe_sent` 区分「肯定没发出」和「可能已经执行」。
#[derive(Debug)]
pub struct CommandFailure {
    pub error: WireError,
    pub maybe_sent: bool,
}

/// 发送会改变会话的命令。只有没连上、没写出，或对端明确答复错误时才算确定失败；
/// 写出之后断开、超时、回应读不懂，都说明不了有没有执行。
pub fn command(path: &Path, timeout: Duration, body: &Value) -> Result<Value, CommandFailure> {
    #[cfg(unix)]
    {
        let not_sent = |error| CommandFailure {
            error,
            maybe_sent: false,
        };
        let maybe_sent = |error| CommandFailure {
            error,
            maybe_sent: true,
        };
        leveler_wire::encode_frame(body).map_err(not_sent)?;
        let mut stream = connect(path, timeout).map_err(not_sent)?;
        leveler_wire::write_frame(&mut stream, body).map_err(maybe_sent)?;
        let frame = leveler_wire::read_frame(&mut stream).map_err(maybe_sent)?;
        match response_error(&frame.body) {
            Some(err) => {
                let maybe_sent = err.outcome_unknown;
                Err(CommandFailure {
                    error: error_to_wire(err),
                    maybe_sent,
                })
            }
            None => Ok(frame.body),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, timeout, body);
        Err(CommandFailure {
            error: WireError::Protocol("unix socket client is unavailable".into()),
            maybe_sent: false,
        })
    }
}

#[cfg(unix)]
fn connect(path: &Path, timeout: Duration) -> Result<UnixStream, WireError> {
    let stream = UnixStream::connect(path).map_err(|err| WireError::Io(err.to_string()))?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|err| WireError::Io(err.to_string()))?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|err| WireError::Io(err.to_string()))?;
    Ok(stream)
}

fn error_to_wire(err: ResponseError) -> WireError {
    if err.outcome_unknown {
        return WireError::Protocol(format!("outcome_unknown: {}", err.message));
    }
    if err.ownership_conflict {
        return WireError::Protocol(format!("ownership_conflict: {}", err.message));
    }
    if err.session_id.is_some() {
        return WireError::Protocol(format!("session_not_found: {}", err.message));
    }
    WireError::Protocol(err.message)
}

pub fn is_outcome_unknown(err: &WireError) -> bool {
    matches!(err, WireError::Protocol(message) if message.starts_with("outcome_unknown:"))
}

pub fn is_conflict(err: &WireError) -> bool {
    matches!(
        err,
        WireError::Protocol(message)
            if message.starts_with("ownership_conflict:") || message.contains("version conflict")
    )
}

pub fn is_session_missing(err: &WireError) -> bool {
    matches!(err, WireError::Protocol(message) if message.starts_with("session_not_found:"))
}

#[cfg(all(test, unix))]
pub(crate) mod script {
    use super::*;
    use crate::session_host::leveler_wire;
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::Duration;

    static SOCKET_SEQ: AtomicU64 = AtomicU64::new(0);

    pub enum Reply {
        Json(Value),
        Subscribe(Vec<Value>),
        /// 接受订阅，条件成立时由对端断开。
        SubscribeUntil(Box<dyn Fn() -> bool + Send>),
        Hang,
        Close,
    }

    pub struct Script {
        path: std::path::PathBuf,
        stop: Arc<AtomicBool>,
        requests: Arc<Mutex<Vec<Value>>>,
        thread: Option<JoinHandle<()>>,
    }

    impl Script {
        pub fn spawn(handler: impl Fn(Value) -> Reply + Send + Sync + 'static) -> Self {
            let n = SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::path::PathBuf::from(format!(
                "/tmp/muxlayer-p2-{}-{n}.sock",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path).expect("bind scripted runtime");
            listener
                .set_nonblocking(true)
                .expect("scripted listener timeout");
            let stop = Arc::new(AtomicBool::new(false));
            let requests = Arc::new(Mutex::new(Vec::new()));
            let stop_flag = Arc::clone(&stop);
            let seen = Arc::clone(&requests);
            let handler = Arc::new(handler);
            let thread = std::thread::spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let stop_flag = Arc::clone(&stop_flag);
                            let seen = Arc::clone(&seen);
                            let handler = Arc::clone(&handler);
                            std::thread::spawn(move || {
                                serve_one(stream, &stop_flag, &seen, handler.as_ref())
                            });
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                path,
                stop,
                requests,
                thread: Some(thread),
            }
        }

        pub fn path(&self) -> &Path {
            &self.path
        }

        pub fn requests(&self) -> Vec<Value> {
            self.requests.lock().expect("requests").clone()
        }
    }

    fn serve_one(
        mut stream: UnixStream,
        stop_flag: &AtomicBool,
        seen: &Mutex<Vec<Value>>,
        handler: &(impl Fn(Value) -> Reply + ?Sized),
    ) {
        // macOS 上 nonblocking listener accept 出来的套接字仍是 nonblocking。
        // 不改回阻塞的话，读帧会立刻 WouldBlock，对端收到 Broken pipe。
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let request = match leveler_wire::read_frame(&mut stream) {
            Ok(frame) => frame.body,
            Err(_) => return,
        };
        seen.lock().expect("requests").push(request.clone());
        match handler(request) {
            Reply::Json(body) => {
                let _ = leveler_wire::write_frame(&mut stream, &body);
            }
            Reply::Subscribe(events) => {
                let _ = leveler_wire::write_frame(&mut stream, &json!({"type": "ack"}));
                for event in events {
                    let _ = leveler_wire::write_frame(
                        &mut stream,
                        &json!({"type": "event", "body": event}),
                    );
                }
                hold_until_peer_closes(&mut stream, stop_flag);
            }
            Reply::SubscribeUntil(close) => {
                let _ = leveler_wire::write_frame(&mut stream, &json!({"type": "ack"}));
                while !stop_flag.load(Ordering::Relaxed) && !close() {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            Reply::Hang => {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                hold_until_peer_closes(&mut stream, stop_flag);
            }
            Reply::Close => {
                let _ = stream.flush();
            }
        }
    }

    fn hold_until_peer_closes(stream: &mut UnixStream, stop_flag: &AtomicBool) {
        let mut byte = [0_u8; 1];
        while !stop_flag.load(Ordering::Relaxed) {
            match stream.read(&mut byte) {
                Ok(0) => break,
                Ok(_) => break,
                Err(err)
                    if err.kind() == std::io::ErrorKind::TimedOut
                        || err.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
    }

    impl Drop for Script {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            let _ = UnixStream::connect(&self.path);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use script::{Reply, Script};
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn runtime_info_and_snapshot_roundtrip() {
        let script = Script::spawn(|request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(json!({
                "type": "runtime_info",
                "body": {"runtime_id": "rt", "pid": 7, "version": "1.0.27", "future": true}
            })),
            Some("snapshot") => Reply::Json(json!({
                "type": "snapshot",
                "body": {"id": request["body"]["session_id"], "status": "idle", "messages": []}
            })),
            _ => Reply::Json(json!({"type": "error", "body": {"message": "unexpected"}})),
        });
        let info = call(
            script.path(),
            Duration::from_secs(2),
            &tagged("runtime_info", None),
        )
        .unwrap();
        assert_eq!(info["body"]["runtime_id"], "rt");
        assert_eq!(info["body"]["future"], true);
        let snap = call(
            script.path(),
            Duration::from_secs(2),
            &tagged("snapshot", Some(json!({"session_id": "sess-1"}))),
        )
        .unwrap();
        assert_eq!(snap["body"]["id"], "sess-1");
    }

    #[test]
    fn timeout_does_not_look_like_success() {
        let script = Script::spawn(|_| Reply::Hang);
        let err = call(
            script.path(),
            Duration::from_millis(150),
            &tagged("ping", None),
        )
        .unwrap_err();
        assert!(matches!(err, WireError::Timeout { .. }));
    }

    #[test]
    fn error_and_disconnect_are_structured() {
        let script = Script::spawn(|request| {
            if request["type"] == "snapshot" {
                Reply::Json(json!({
                    "type": "error",
                    "body": {
                        "message": "session not found: missing",
                        "session_id": "missing",
                        "outcome_unknown": false
                    }
                }))
            } else {
                Reply::Close
            }
        });
        let missing = call(
            script.path(),
            Duration::from_secs(2),
            &tagged("snapshot", Some(json!({"session_id": "missing"}))),
        )
        .unwrap_err();
        assert!(is_session_missing(&missing));
        let dropped =
            call(script.path(), Duration::from_secs(2), &tagged("ping", None)).unwrap_err();
        assert!(matches!(dropped, WireError::Incomplete | WireError::Io(_)));
    }

    #[test]
    fn subscribe_yields_events_until_the_peer_closes() {
        let script = Script::spawn(|_| {
            Reply::Subscribe(vec![
                json!({"type": "user_message_added", "message": {"id": "m", "role": "user", "text": "hi"}}),
            ])
        });
        let mut sub = subscribe(script.path(), Duration::from_secs(2), Some("sess-1")).unwrap();
        sub.set_timeout(Duration::from_secs(2)).unwrap();
        let event = sub.recv().unwrap().unwrap();
        assert_eq!(event["body"]["type"], "user_message_added");
        let kinds: Vec<_> = script
            .requests()
            .iter()
            .map(|item| item["type"].as_str().unwrap_or("").to_string())
            .collect();
        assert_eq!(kinds, vec!["subscribe".to_string()]);
        assert_eq!(
            script.requests()[0]["body"]["client_kind"],
            "local_interactive"
        );
    }

    #[test]
    fn connect_failure_is_not_a_healthy_runtime() {
        let err = call(
            Path::new("/tmp/muxlayer-p2-missing-socket.sock"),
            Duration::from_millis(200),
            &tagged("ping", None),
        )
        .unwrap_err();
        assert!(matches!(err, WireError::Io(_)));
    }

    #[test]
    fn outcome_unknown_is_visible_and_not_retried_by_the_client() {
        let script = Script::spawn(|_| {
            Reply::Json(json!({
                "type": "error",
                "body": {"message": "lost", "outcome_unknown": true}
            }))
        });
        let err = call(script.path(), Duration::from_secs(2), &tagged("ping", None)).unwrap_err();
        assert!(is_outcome_unknown(&err));
        assert_eq!(script.requests().len(), 1);
    }
}
