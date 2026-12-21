//! Underlay socket creation.
//!
//! The host chooses the socket factory because on Android a socket must be
//! protected by `VpnService` before it can be used; otherwise tunnel traffic
//! loops back into the tunnel. P0 does not yet open underlay sockets, but this
//! contract and its real Tokio implementation are ready for P1.

use crate::host::PlatformResult;
use async_trait::async_trait;
use meshvia_types::{ErrorCode, MeshError};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::{TcpStream, UdpSocket};

#[cfg(unix)]
pub type RawSocketHandle = std::os::fd::RawFd;
#[cfg(windows)]
pub type RawSocketHandle = std::os::windows::io::RawSocket;

pub trait SocketProtector: Send + Sync {
    fn protect(&self, handle: RawSocketHandle) -> PlatformResult<()>;
}

#[async_trait]
pub trait SocketFactory: Send + Sync {
    async fn bind_udp(&self, bind: SocketAddr) -> PlatformResult<Arc<UdpSocket>>;
    async fn connect_tcp(&self, remote: SocketAddr) -> PlatformResult<TcpStream>;
}

#[derive(Default)]
pub struct TokioSocketFactory {
    protector: Option<Arc<dyn SocketProtector>>,
}

impl std::fmt::Debug for TokioSocketFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokioSocketFactory")
            .field("protected", &self.protector.is_some())
            .finish()
    }
}

impl TokioSocketFactory {
    pub fn new(protector: Option<Arc<dyn SocketProtector>>) -> Self {
        Self { protector }
    }

    fn protect_udp(&self, socket: &UdpSocket) -> PlatformResult<()> {
        let Some(protector) = &self.protector else {
            return Ok(());
        };
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            protector.protect(socket.as_raw_fd())
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawSocket;
            protector.protect(socket.as_raw_socket())
        }
    }

    fn protect_tcp(&self, socket: &TcpStream) -> PlatformResult<()> {
        let Some(protector) = &self.protector else {
            return Ok(());
        };
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            protector.protect(socket.as_raw_fd())
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawSocket;
            protector.protect(socket.as_raw_socket())
        }
    }
}

#[async_trait]
impl SocketFactory for TokioSocketFactory {
    async fn bind_udp(&self, bind: SocketAddr) -> PlatformResult<Arc<UdpSocket>> {
        let socket = UdpSocket::bind(bind).await.map_err(|error| {
            MeshError::with_context(ErrorCode::SocketFactoryFailed, error.to_string())
        })?;
        self.protect_udp(&socket)?;
        Ok(Arc::new(socket))
    }

    async fn connect_tcp(&self, remote: SocketAddr) -> PlatformResult<TcpStream> {
        let socket = TcpStream::connect(remote).await.map_err(|error| {
            MeshError::with_context(ErrorCode::SocketFactoryFailed, error.to_string())
        })?;
        self.protect_tcp(&socket)?;
        Ok(socket)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct RecordingProtector {
        handles: Mutex<Vec<RawSocketHandle>>,
    }

    impl SocketProtector for RecordingProtector {
        fn protect(&self, handle: RawSocketHandle) -> PlatformResult<()> {
            self.handles.lock().unwrap().push(handle);
            Ok(())
        }
    }

    struct FailingProtector;

    impl SocketProtector for FailingProtector {
        fn protect(&self, _handle: RawSocketHandle) -> PlatformResult<()> {
            Err(MeshError::new(ErrorCode::SocketFactoryFailed))
        }
    }

    #[tokio::test]
    async fn binds_udp_and_applies_the_platform_protector() {
        let recorder = Arc::new(RecordingProtector::default());
        let factory = TokioSocketFactory::new(Some(recorder.clone()));
        let socket = factory
            .bind_udp("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        assert!(socket.local_addr().unwrap().ip().is_loopback());
        assert_eq!(recorder.handles.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn protector_failure_is_not_hidden() {
        let factory = TokioSocketFactory::new(Some(Arc::new(FailingProtector)));
        let result = factory.bind_udp("127.0.0.1:0".parse().unwrap()).await;
        assert_eq!(result.unwrap_err().code, ErrorCode::SocketFactoryFailed);
    }

    #[tokio::test]
    async fn connects_tcp_with_the_same_protection_contract() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let accept = tokio::spawn(async move { listener.accept().await });
        let recorder = Arc::new(RecordingProtector::default());
        let factory = TokioSocketFactory::new(Some(recorder.clone()));
        let stream = factory.connect_tcp(address).await.unwrap();
        assert!(stream.peer_addr().unwrap().ip().is_loopback());
        assert_eq!(recorder.handles.lock().unwrap().len(), 1);
        accept.await.unwrap().unwrap();
    }
}
