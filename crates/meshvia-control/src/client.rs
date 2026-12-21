use crate::protocol::{
    decode_response, encode_frame, Command, Request, ResponseBody, MAX_FRAME_BYTES,
};
use meshvia_types::{ErrorCode, MeshError, PlatformKind};
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

pub const CONTROL_PIPE_NAME: &str = r"\\.\pipe\meshvia-control";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

/// Tauri-side client. A missing socket/host is a typed `NativeHostUnavailable`
/// result, never a simulated success.
#[derive(Debug, Clone)]
pub struct ControlClient {
    #[cfg(unix)]
    endpoint: PathBuf,
    timeout: Duration,
}

impl ControlClient {
    pub fn new() -> Result<Self, MeshError> {
        #[cfg(unix)]
        {
            Ok(Self {
                endpoint: default_unix_socket_path()?,
                timeout: DEFAULT_TIMEOUT,
            })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                timeout: DEFAULT_TIMEOUT,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            Err(MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                "this platform has no local control transport",
            ))
        }
    }

    #[cfg(unix)]
    pub fn with_socket_path(path: impl Into<PathBuf>) -> Self {
        Self {
            endpoint: path.into(),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub async fn request(&self, command: Command) -> Result<ResponseBody, MeshError> {
        let id = format!(
            "{}-{}",
            std::process::id(),
            NEXT_REQUEST.fetch_add(1, Ordering::Relaxed)
        );
        let request = Request::new(id.clone(), command)?;
        let frame = encode_frame(&request)?;
        let bytes = tokio::time::timeout(self.timeout, self.exchange(&frame))
            .await
            .map_err(|_| MeshError::new(ErrorCode::ControlTimeout))??;
        let response = decode_response(&bytes)?;
        if response.id != id {
            return Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                "response id does not match request",
            ));
        }
        match response.body {
            ResponseBody::Error { error } => Err(error),
            body => Ok(body),
        }
    }

    #[cfg(unix)]
    async fn exchange(&self, frame: &[u8]) -> Result<Vec<u8>, MeshError> {
        use tokio::net::UnixStream;
        let stream = UnixStream::connect(&self.endpoint)
            .await
            .map_err(|error| map_connect_error(&error))?;
        let (mut reader, mut writer) = stream.into_split();
        writer
            .write_all(frame)
            .await
            .map_err(|error| map_io_error(&error))?;
        writer
            .shutdown()
            .await
            .map_err(|error| map_io_error(&error))?;
        read_bounded_frame(&mut reader).await
    }

    #[cfg(windows)]
    async fn exchange(&self, frame: &[u8]) -> Result<Vec<u8>, MeshError> {
        use tokio::net::windows::named_pipe::ClientOptions;
        let mut client = ClientOptions::new()
            .open(CONTROL_PIPE_NAME)
            .map_err(|error| map_connect_error(&error))?;
        client
            .write_all(frame)
            .await
            .map_err(|error| map_io_error(&error))?;
        client
            .shutdown()
            .await
            .map_err(|error| map_io_error(&error))?;
        read_bounded_frame(&mut client).await
    }

    #[cfg(not(any(unix, windows)))]
    async fn exchange(&self, _frame: &[u8]) -> Result<Vec<u8>, MeshError> {
        Err(MeshError::new(ErrorCode::NativeHostUnavailable))
    }
}

async fn read_bounded_frame<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Vec<u8>, MeshError> {
    let mut buffer = Vec::new();
    let mut limited = BufReader::new(reader.take((MAX_FRAME_BYTES as u64) + 1));
    limited
        .read_until(b'\n', &mut buffer)
        .await
        .map_err(|error| map_io_error(&error))?;
    if buffer.is_empty() {
        return Err(MeshError::new(ErrorCode::ControlDisconnected));
    }
    if buffer.len() > MAX_FRAME_BYTES {
        return Err(MeshError::new(ErrorCode::ControlFrameTooLarge));
    }
    Ok(buffer)
}

fn map_connect_error(error: &std::io::Error) -> MeshError {
    match error.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
            MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                "native VPN host control endpoint is not available",
            )
        }
        std::io::ErrorKind::PermissionDenied => MeshError::new(ErrorCode::ControlUnauthorized),
        _ => MeshError::with_context(ErrorCode::ControlDisconnected, error.to_string()),
    }
}

fn map_io_error(error: &std::io::Error) -> MeshError {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        MeshError::new(ErrorCode::ControlUnauthorized)
    } else {
        MeshError::with_context(ErrorCode::ControlDisconnected, error.to_string())
    }
}

#[cfg(unix)]
fn default_unix_socket_path() -> Result<PathBuf, MeshError> {
    if let Some(path) = std::env::var_os("MESHVIA_CONTROL_SOCKET") {
        return Ok(PathBuf::from(path));
    }
    let home = std::env::var_os("HOME").ok_or_else(|| {
        MeshError::with_context(ErrorCode::InvalidConfiguration, "HOME is not set")
    })?;
    if cfg!(target_os = "macos") {
        Ok(PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("MeshVia")
            .join("control.sock"))
    } else {
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
            return Ok(PathBuf::from(runtime).join("meshvia").join("control.sock"));
        }
        Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("MeshVia")
            .join("control.sock"))
    }
}

pub fn default_endpoint_description() -> String {
    #[cfg(unix)]
    {
        default_unix_socket_path()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| "<unavailable>".to_owned())
    }
    #[cfg(windows)]
    {
        CONTROL_PIPE_NAME.to_owned()
    }
    #[cfg(not(any(unix, windows)))]
    {
        "<unsupported>".to_owned()
    }
}

/// Hosts report their own platform; this helper exists so UI code never guesses
/// from a string.
pub const fn local_platform() -> PlatformKind {
    #[cfg(target_os = "macos")]
    {
        PlatformKind::MacOs
    }
    #[cfg(target_os = "windows")]
    {
        PlatformKind::Windows
    }
    #[cfg(target_os = "ios")]
    {
        PlatformKind::Ios
    }
    #[cfg(target_os = "android")]
    {
        PlatformKind::Android
    }
    #[cfg(target_os = "linux")]
    {
        PlatformKind::Linux
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "ios",
        target_os = "android",
        target_os = "linux"
    )))]
    {
        PlatformKind::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_platform_is_a_typed_value() {
        assert!(matches!(
            local_platform(),
            PlatformKind::MacOs
                | PlatformKind::Windows
                | PlatformKind::Linux
                | PlatformKind::Ios
                | PlatformKind::Android
                | PlatformKind::Unknown
        ));
    }
}
