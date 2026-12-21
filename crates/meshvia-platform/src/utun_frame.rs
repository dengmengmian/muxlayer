//! Framing for the local agent <-> privileged UTUN helper Unix socket.
//!
//! Wire format: one `u16` big-endian payload length, then exactly one IP
//! packet. A zero length is an explicit close request and carries no packet.
//!
//! The reader is cancellation-safe. Partial header and payload bytes live in
//! `FrameReader`, so dropping a pending `read_frame` future (for example when a
//! competing `select!` branch wins) never consumes bytes that are not returned;
//! the next call resumes the same frame. The 2026-12-02 incident was exactly
//! this failure: the helper cancelled a read after consuming a length header
//! but before consuming its payload, then decoded payload bytes as the next
//! length (`frame_too_large(5003)`) and tore down the tunnel.
//!
//! The length prefix bounds a frame at `u16::MAX`. IP-level validity (MTU,
//! address ownership) is enforced by the TUN implementations and the bridge
//! policy, never by guessing from the framing length.

use meshvia_types::{ErrorCode, MeshError};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const FRAME_HEADER_LEN: usize = 2;
/// Largest frame the `u16` wire prefix can describe.
pub const MAX_FRAME_LEN: usize = u16::MAX as usize;

pub struct FrameReader<R> {
    reader: R,
    header: [u8; FRAME_HEADER_LEN],
    header_len: usize,
    declared: usize,
    payload: Vec<u8>,
    payload_len: usize,
    max_frame: usize,
}

impl<R> FrameReader<R> {
    pub fn new(reader: R, max_frame: usize) -> Self {
        let max_frame = max_frame.min(MAX_FRAME_LEN);
        Self {
            reader,
            header: [0u8; FRAME_HEADER_LEN],
            header_len: 0,
            declared: 0,
            payload: Vec::new(),
            payload_len: 0,
            max_frame,
        }
    }

    pub fn into_inner(self) -> R {
        self.reader
    }
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    /// Reads one frame. Returns `Ok(None)` for an explicit zero-length close.
    ///
    /// This future can be dropped at any await point: all partial progress is
    /// retained in `self`, and the next call continues from the same byte.
    pub async fn read_frame(&mut self) -> Result<Option<&[u8]>, MeshError> {
        // The caller has finished with the returned slice before it calls
        // again, so only now is it safe to start the next frame.
        if self.header_len == FRAME_HEADER_LEN && self.payload_len == self.declared {
            self.reset();
        }
        while self.header_len < FRAME_HEADER_LEN {
            let read = self
                .reader
                .read(&mut self.header[self.header_len..])
                .await
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("reading UTUN frame header failed: {error}"),
                    )
                })?;
            if read == 0 {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformClosed,
                    "UTUN frame stream ended inside a header",
                ));
            }
            self.header_len += read;
        }
        let declared = u16::from_be_bytes(self.header) as usize;
        if declared == 0 {
            self.reset();
            return Ok(None);
        }
        if declared > self.max_frame {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                format!(
                    "UTUN frame declares {declared} bytes, above the {}-byte limit",
                    self.max_frame
                ),
            ));
        }
        // Record the declared length immediately. A cancellation during the
        // payload read must leave `payload_len != declared` so the next call
        // resumes this frame instead of treating the payload as a new header.
        self.declared = declared;
        if self.payload.len() < declared {
            self.payload.resize(declared, 0);
        }
        while self.payload_len < declared {
            let read = self
                .reader
                .read(&mut self.payload[self.payload_len..declared])
                .await
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("reading UTUN frame payload failed: {error}"),
                    )
                })?;
            if read == 0 {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformClosed,
                    "UTUN frame stream ended inside a payload",
                ));
            }
            self.payload_len += read;
        }
        Ok(Some(&self.payload[..declared]))
    }

    fn reset(&mut self) {
        self.header_len = 0;
        self.declared = 0;
        self.payload_len = 0;
    }
}

/// Writes one complete frame. Callers must await this to completion; dropping
/// it between the header and payload would desynchronize the stream.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    packet: &[u8],
) -> Result<(), MeshError> {
    if packet.is_empty() {
        return Err(MeshError::with_context(
            ErrorCode::InvalidLength,
            "refusing to write an empty UTUN frame",
        ));
    }
    if packet.len() > MAX_FRAME_LEN {
        return Err(MeshError::with_context(
            ErrorCode::PacketTooLong,
            format!(
                "UTUN frame of {} bytes exceeds the u16 wire limit",
                packet.len()
            ),
        ));
    }
    let mut frame = Vec::with_capacity(FRAME_HEADER_LEN + packet.len());
    frame.extend_from_slice(&(packet.len() as u16).to_be_bytes());
    frame.extend_from_slice(packet);
    writer.write_all(&frame).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformClosed,
            format!("writing UTUN frame failed: {error}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;

    fn payload(seed: u8, length: usize) -> Vec<u8> {
        (0..length)
            .map(|index| seed.wrapping_add(index as u8))
            .collect()
    }

    /// The exact incident shape: a read is cancelled after the length header
    /// was consumed, then a competing branch returns. The next read must
    /// resume the payload instead of decoding payload bytes as a length.
    #[tokio::test]
    async fn cancelled_read_after_header_resumes_the_same_frame() {
        let (mut agent, helper) = tokio::io::duplex(4096);
        let frame = payload(0x41, 1280);
        agent
            .write_all(&(frame.len() as u16).to_be_bytes())
            .await
            .unwrap();
        let mut reader = FrameReader::new(helper, MAX_FRAME_LEN);
        let cancelled = tokio::time::timeout(Duration::from_millis(20), reader.read_frame()).await;
        assert!(cancelled.is_err(), "the payload was not written yet");
        assert_eq!(reader.header_len, FRAME_HEADER_LEN);
        assert_eq!(reader.payload_len, 0);

        agent.write_all(&frame).await.unwrap();
        let received = reader.read_frame().await.unwrap().expect("frame");
        assert_eq!(received, frame.as_slice());
    }

    /// After a cancelled partial read, the following frame must still align.
    /// This is the regression for `frame_too_large(5003)`.
    #[tokio::test]
    async fn frames_stay_aligned_after_a_cancelled_read() {
        let (mut agent, helper) = tokio::io::duplex(8192);
        let first = payload(0x10, 700);
        let second = payload(0x80, 900);
        agent
            .write_all(&(first.len() as u16).to_be_bytes())
            .await
            .unwrap();
        let mut reader = FrameReader::new(helper, MAX_FRAME_LEN);
        let _ = tokio::time::timeout(Duration::from_millis(20), reader.read_frame()).await;
        agent.write_all(&first).await.unwrap();
        agent
            .write_all(&(second.len() as u16).to_be_bytes())
            .await
            .unwrap();
        agent.write_all(&second).await.unwrap();
        assert_eq!(reader.read_frame().await.unwrap().unwrap(), first);
        assert_eq!(reader.read_frame().await.unwrap().unwrap(), second);
    }

    #[tokio::test]
    async fn byte_at_a_time_reads_are_assembled() {
        let (mut agent, helper) = tokio::io::duplex(64);
        let frame = payload(1, 300);
        let mut wire = Vec::new();
        wire.extend_from_slice(&(frame.len() as u16).to_be_bytes());
        wire.extend_from_slice(&frame);
        let writer = tokio::spawn(async move {
            for byte in wire {
                agent.write_all(&[byte]).await.unwrap();
                tokio::task::yield_now().await;
            }
        });
        let mut reader = FrameReader::new(helper, MAX_FRAME_LEN);
        assert_eq!(reader.read_frame().await.unwrap().unwrap(), frame);
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn zero_length_frame_is_a_close_and_does_not_desync() {
        let (mut agent, helper) = tokio::io::duplex(256);
        agent.write_all(&[0, 0]).await.unwrap();
        let next = payload(7, 64);
        agent
            .write_all(&(next.len() as u16).to_be_bytes())
            .await
            .unwrap();
        agent.write_all(&next).await.unwrap();
        let mut reader = FrameReader::new(helper, MAX_FRAME_LEN);
        assert!(reader.read_frame().await.unwrap().is_none());
        assert_eq!(reader.read_frame().await.unwrap().unwrap(), next);
    }

    #[tokio::test]
    async fn a_declared_length_above_the_bound_is_rejected() {
        let (mut agent, helper) = tokio::io::duplex(64);
        agent.write_all(&33u16.to_be_bytes()).await.unwrap();
        let mut reader = FrameReader::new(helper, 32);
        let error = reader.read_frame().await.unwrap_err();
        assert_eq!(error.code, ErrorCode::FrameTooLarge);
    }

    #[tokio::test]
    async fn eof_inside_a_payload_is_reported_not_decoded_as_a_header() {
        let (mut agent, helper) = tokio::io::duplex(256);
        agent.write_all(&100u16.to_be_bytes()).await.unwrap();
        agent.write_all(&[0x45; 10]).await.unwrap();
        drop(agent);
        let mut reader = FrameReader::new(helper, MAX_FRAME_LEN);
        let error = reader.read_frame().await.unwrap_err();
        assert_eq!(error.code, ErrorCode::PlatformClosed);
    }
}
