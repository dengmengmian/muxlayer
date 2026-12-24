//! Native TUN packet data plane.
//!
//! The macOS `NEPacketTunnelProvider` system extension exchanges raw IP
//! packets with this module over the authenticated local bridge. Every packet
//! is validated, carried through a real userspace IPv4/IPv6 + TCP/UDP stack
//! (`smoltcp`), and its flows are handed to the same `meshvia-gateway`
//! selection, DNS/Fake-IP attribution, policy router, outbound connectors,
//! rate limits and connection tracker used by the explicit, system and
//! transparent ingresses. This module never evaluates its own rules and never
//! opens a second outbound implementation.
//!
//! Boundaries kept explicit:
//! - Packet Tunnel cannot provide a reliable per-flow application identity, so
//!   every TUN flow uses an empty [`TransparentIdentity`] (global rules only)
//!   and is recorded with ingress `tun` / protocol `tun_tcp` or `tun_udp`.
//! - Inbound queues, concurrent flows, sockets, UDP ports and per-flow buffers
//!   are bounded. Overflow is counted and dropped, never queued without bound.
//! - Unsupported protocols and unsupported IPv6 extension/fragment headers are
//!   rejected and counted, not forwarded around policy.
//! - Route installation and bypass of the gateway's own upstream endpoints
//!   belong to [`crate::mode`] and the platform adapter; this module never
//!   mutates host networking.

use std::collections::{BTreeMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};
use smoltcp::iface::{Config as SmolConfig, Interface, SocketSet};
use smoltcp::phy::{ChecksumCapabilities, Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::{tcp, udp, udp::UdpMetadata};
use smoltcp::time::Instant as SmolInstant;
use smoltcp::wire::{
    HardwareAddress, IpAddress, IpCidr, IpEndpoint, IpListenEndpoint, Ipv4Address, Ipv6Address,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, Notify};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::proxy::ProxyTarget;
use crate::runtime::GatewayRuntime;
use crate::transparent::{
    decode_datagram_frame, read_json_line, serve_tcp_with_ingress, serve_udp_with_ingress,
    TransparentDecisionKind, TransparentFlowReply, TransparentIdentity, TransparentIngress,
    TransparentSelection,
};

/// Maximum raw IP packet accepted from or emitted to the packet tunnel.
pub const TUN_FRAME_MAX_PACKET: usize = 65_535;
pub const TUN_DEFAULT_MTU: usize = 1500;
pub const TUN_DEFAULT_MAX_TCP_FLOWS: usize = 512;
pub const TUN_DEFAULT_MAX_UDP_ASSOCIATIONS: usize = 256;
pub const TUN_DEFAULT_MAX_UDP_PORTS: usize = 64;
pub const TUN_DEFAULT_TCP_BUFFER_BYTES: usize = 32 * 1024;
pub const TUN_DEFAULT_UDP_PORT_BUFFER_BYTES: usize = 64 * 1024;
pub const TUN_DEFAULT_UDP_METADATA_ENTRIES: usize = 128;
pub const TUN_DEFAULT_QUEUE_PACKETS: usize = 256;
pub const TUN_DEFAULT_DEVICE_TX_PACKETS: usize = 512;
pub const TUN_DEFAULT_RELAY_CHUNK_BYTES: usize = 8 * 1024;
pub const TUN_DEFAULT_RELAY_CHUNKS: usize = 4;
pub const TUN_DEFAULT_DUPLEX_BYTES: usize = 16 * 1024;
pub const TUN_DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
pub const TUN_DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(25);
pub const TUN_DEFAULT_TCP_IDLE_TIMEOUT: Duration = Duration::from_secs(600);
pub const TUN_DEFAULT_TCP_CLOSING_TIMEOUT: Duration = Duration::from_secs(5);
pub const TUN_DEFAULT_UDP_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
pub const TUN_DEFAULT_MAX_UDP_DATAGRAMS_PER_ASSOC: usize = 256;
pub const TUN_DEFAULT_MAX_PENDING_UDP_RESPONSES: usize = 64;

const TUN_IPV4_ADDRESS: Ipv4Address = Ipv4Address::new(192, 0, 2, 1);
const TUN_IPV6_ADDRESS: Ipv6Address = Ipv6Address::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1);
const TUN_MAX_ABORT_DRAIN: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct TunConfig {
    pub mtu: usize,
    pub max_tcp_flows: usize,
    pub max_udp_associations: usize,
    pub max_udp_ports: usize,
    pub tcp_buffer_bytes: usize,
    pub udp_port_buffer_bytes: usize,
    pub udp_metadata_entries: usize,
    pub inbound_queue_packets: usize,
    pub outbound_queue_packets: usize,
    pub device_tx_packets: usize,
    pub relay_chunk_bytes: usize,
    pub relay_queue_chunks: usize,
    pub duplex_bytes: usize,
    pub max_udp_datagrams_per_assoc: usize,
    pub max_pending_udp_responses: usize,
    pub tcp_handshake_timeout: Duration,
    pub tcp_connect_timeout: Duration,
    pub tcp_idle_timeout: Duration,
    pub tcp_closing_timeout: Duration,
    pub udp_idle_timeout: Duration,
}

impl Default for TunConfig {
    fn default() -> Self {
        Self {
            mtu: TUN_DEFAULT_MTU,
            max_tcp_flows: TUN_DEFAULT_MAX_TCP_FLOWS,
            max_udp_associations: TUN_DEFAULT_MAX_UDP_ASSOCIATIONS,
            max_udp_ports: TUN_DEFAULT_MAX_UDP_PORTS,
            tcp_buffer_bytes: TUN_DEFAULT_TCP_BUFFER_BYTES,
            udp_port_buffer_bytes: TUN_DEFAULT_UDP_PORT_BUFFER_BYTES,
            udp_metadata_entries: TUN_DEFAULT_UDP_METADATA_ENTRIES,
            inbound_queue_packets: TUN_DEFAULT_QUEUE_PACKETS,
            outbound_queue_packets: TUN_DEFAULT_QUEUE_PACKETS,
            device_tx_packets: TUN_DEFAULT_DEVICE_TX_PACKETS,
            relay_chunk_bytes: TUN_DEFAULT_RELAY_CHUNK_BYTES,
            relay_queue_chunks: TUN_DEFAULT_RELAY_CHUNKS,
            duplex_bytes: TUN_DEFAULT_DUPLEX_BYTES,
            max_udp_datagrams_per_assoc: TUN_DEFAULT_MAX_UDP_DATAGRAMS_PER_ASSOC,
            max_pending_udp_responses: TUN_DEFAULT_MAX_PENDING_UDP_RESPONSES,
            tcp_handshake_timeout: TUN_DEFAULT_HANDSHAKE_TIMEOUT,
            tcp_connect_timeout: TUN_DEFAULT_CONNECT_TIMEOUT,
            tcp_idle_timeout: TUN_DEFAULT_TCP_IDLE_TIMEOUT,
            tcp_closing_timeout: TUN_DEFAULT_TCP_CLOSING_TIMEOUT,
            udp_idle_timeout: TUN_DEFAULT_UDP_IDLE_TIMEOUT,
        }
    }
}

impl TunConfig {
    pub fn validate(&self) -> Result<(), MeshError> {
        if self.mtu < 576 || self.mtu > TUN_FRAME_MAX_PACKET {
            return Err(MeshError::with_context(
                ErrorCode::InvalidMtu,
                format!(
                    "TUN MTU {} is outside 576..={TUN_FRAME_MAX_PACKET}",
                    self.mtu
                ),
            ));
        }
        let positive = [
            ("max_tcp_flows", self.max_tcp_flows),
            ("max_udp_associations", self.max_udp_associations),
            ("max_udp_ports", self.max_udp_ports),
            ("tcp_buffer_bytes", self.tcp_buffer_bytes),
            ("udp_port_buffer_bytes", self.udp_port_buffer_bytes),
            ("udp_metadata_entries", self.udp_metadata_entries),
            ("inbound_queue_packets", self.inbound_queue_packets),
            ("outbound_queue_packets", self.outbound_queue_packets),
            ("device_tx_packets", self.device_tx_packets),
            ("relay_chunk_bytes", self.relay_chunk_bytes),
            ("relay_queue_chunks", self.relay_queue_chunks),
            ("duplex_bytes", self.duplex_bytes),
            (
                "max_udp_datagrams_per_assoc",
                self.max_udp_datagrams_per_assoc,
            ),
            ("max_pending_udp_responses", self.max_pending_udp_responses),
        ];
        for (name, value) in positive {
            if value == 0 {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidQueueCapacity,
                    format!("TUN config {name} must be greater than zero"),
                ));
            }
        }
        if self.relay_chunk_bytes > 64 * 1024 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidQueueCapacity,
                "TUN relay chunk exceeds 64 KiB",
            ));
        }
        Ok(())
    }

    pub fn validate_for_run(&self) -> Result<(), MeshError> {
        self.validate()?;
        if self.udp_port_buffer_bytes < 2048 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidQueueCapacity,
                "UDP port buffer is too small to hold datagrams",
            ));
        }
        if self.tcp_handshake_timeout.is_zero()
            || self.tcp_connect_timeout.is_zero()
            || self.tcp_idle_timeout.is_zero()
            || self.tcp_closing_timeout.is_zero()
            || self.udp_idle_timeout.is_zero()
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "TUN timeouts must be greater than zero",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunStats {
    pub packets_in: u64,
    pub packets_out: u64,
    pub packets_invalid: u64,
    pub packets_too_large: u64,
    pub packets_unsupported: u64,
    pub packets_dropped: u64,
    pub rx_queue_full: u64,
    pub tx_queue_full: u64,
    pub tcp_connections_opened: u64,
    pub tcp_connections_active: u64,
    pub tcp_connections_closed: u64,
    pub tcp_connections_rejected: u64,
    pub tcp_connections_failed: u64,
    pub tcp_bytes_uploaded: u64,
    pub tcp_bytes_downloaded: u64,
    pub udp_datagrams_in: u64,
    pub udp_datagrams_out: u64,
    pub udp_datagrams_dropped: u64,
    pub udp_associations_opened: u64,
    pub udp_associations_active: u64,
    pub udp_associations_closed: u64,
    pub udp_ports_active: u64,
}

#[derive(Clone)]
struct StatsHandle {
    inner: Arc<StdMutex<TunStats>>,
}

impl StatsHandle {
    fn new() -> Self {
        Self {
            inner: Arc::new(StdMutex::new(TunStats::default())),
        }
    }

    fn bump(&self, update: impl FnOnce(&mut TunStats)) {
        let mut stats = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        update(&mut stats);
    }

    fn snapshot(&self) -> TunStats {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[async_trait]
pub trait PacketReader: Send {
    /// Reads the next raw IP packet from the tunnel. `Ok(None)` is a clean
    /// end of stream (the extension stopped or disconnected).
    async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError>;
}

#[async_trait]
pub trait PacketWriter: Send {
    async fn write_packet(&mut self, packet: &[u8]) -> Result<(), MeshError>;
}

/// Length-prefixed IP packet framing used between the macOS Packet Tunnel
/// extension and this data plane: `u32be length | raw IP packet`. Length zero
/// or above the maximum IP packet size is a protocol error, not an empty
/// packet.
pub struct FramedPacketReader<R> {
    reader: R,
}

pub struct FramedPacketWriter<W> {
    writer: W,
}

impl<R> FramedPacketReader<R> {
    pub fn new(reader: R) -> Self {
        Self { reader }
    }
}

impl<W> FramedPacketWriter<W> {
    pub fn new(writer: W) -> Self {
        Self { writer }
    }
}

pub fn split_framed_packet_stream<S>(
    stream: S,
) -> (
    FramedPacketReader<tokio::io::ReadHalf<S>>,
    FramedPacketWriter<tokio::io::WriteHalf<S>>,
)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (read, write) = tokio::io::split(stream);
    (
        FramedPacketReader::new(read),
        FramedPacketWriter::new(write),
    )
}

#[async_trait]
impl<R> PacketReader for FramedPacketReader<R>
where
    R: AsyncRead + Unpin + Send,
{
    async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError> {
        let mut length = [0u8; 4];
        let mut read_total = 0usize;
        while read_total < length.len() {
            let read = self
                .reader
                .read(&mut length[read_total..])
                .await
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("reading TUN packet frame length failed: {error}"),
                    )
                })?;
            if read == 0 {
                if read_total == 0 {
                    return Ok(None);
                }
                return Err(MeshError::with_context(
                    ErrorCode::InvalidFrame,
                    "TUN packet frame ended inside its length prefix",
                ));
            }
            read_total += read;
        }
        let length = u32::from_be_bytes(length) as usize;
        if length == 0 || length > TUN_FRAME_MAX_PACKET {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                format!("invalid TUN packet frame length {length}"),
            ));
        }
        let mut packet = vec![0u8; length];
        self.reader.read_exact(&mut packet).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading TUN packet frame body failed: {error}"),
            )
        })?;
        Ok(Some(packet))
    }
}

#[async_trait]
impl<W> PacketWriter for FramedPacketWriter<W>
where
    W: AsyncWrite + Unpin + Send,
{
    async fn write_packet(&mut self, packet: &[u8]) -> Result<(), MeshError> {
        if packet.is_empty() || packet.len() > TUN_FRAME_MAX_PACKET {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                format!("TUN packet frame length {} is invalid", packet.len()),
            ));
        }
        let length = (packet.len() as u32).to_be_bytes();
        self.writer.write_all(&length).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("writing TUN packet frame length failed: {error}"),
            )
        })?;
        self.writer.write_all(packet).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("writing TUN packet frame body failed: {error}"),
            )
        })?;
        self.writer.flush().await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("flushing TUN packet frame failed: {error}"),
            )
        })
    }
}

// ── packet parsing / validation ─────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FragmentKind {
    Unfragmented,
    First,
    Later,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum L4Header {
    Tcp { src: u16, dst: u16, flags: u8 },
    Udp { src: u16, dst: u16 },
    FragmentedTcp,
    FragmentedUdp,
    LaterFragment { protocol: u8 },
}

#[derive(Debug, Clone, Copy)]
struct ParsedPacket {
    src: IpAddr,
    dst: IpAddr,
    fragment: FragmentKind,
    l4: L4Header,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PacketReject {
    TooLarge,
    Invalid(&'static str),
    UnsupportedProtocol(u8),
    UnsupportedExtension(u8),
}

fn parse_packet(packet: &[u8], mtu: usize) -> Result<ParsedPacket, PacketReject> {
    if packet.len() > mtu || packet.len() > TUN_FRAME_MAX_PACKET {
        return Err(PacketReject::TooLarge);
    }
    let version = packet.first().ok_or(PacketReject::Invalid("empty"))? >> 4;
    match version {
        4 => parse_ipv4(packet),
        6 => parse_ipv6(packet),
        _ => Err(PacketReject::Invalid("ip version")),
    }
}

fn parse_ipv4(packet: &[u8]) -> Result<ParsedPacket, PacketReject> {
    if packet.len() < 20 {
        return Err(PacketReject::Invalid("ipv4 header short"));
    }
    let ihl = usize::from(packet[0] & 0x0f) * 4;
    if ihl < 20 || ihl > packet.len() {
        return Err(PacketReject::Invalid("ipv4 ihl"));
    }
    let total_len = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
    if total_len != packet.len() {
        return Err(PacketReject::Invalid("ipv4 total length"));
    }
    if ones_complement_sum(&packet[..ihl]) != 0xffff {
        return Err(PacketReject::Invalid("ipv4 checksum"));
    }
    let flags_frag = u16::from_be_bytes([packet[6], packet[7]]);
    let more_fragments = flags_frag & 0x2000 != 0;
    let offset = usize::from(flags_frag & 0x1fff) * 8;
    if offset > 65_528 {
        return Err(PacketReject::Invalid("ipv4 fragment offset"));
    }
    let protocol = packet[9];
    let src = IpAddr::V4(Ipv4Addr::new(
        packet[12], packet[13], packet[14], packet[15],
    ));
    let dst = IpAddr::V4(Ipv4Addr::new(
        packet[16], packet[17], packet[18], packet[19],
    ));
    validate_ip_unicast(src, dst)?;

    let fragment = if offset > 0 {
        FragmentKind::Later
    } else if more_fragments {
        FragmentKind::First
    } else {
        FragmentKind::Unfragmented
    };
    let l4 = parse_l4(packet, ihl, protocol, fragment, src, dst)?;
    Ok(ParsedPacket {
        src,
        dst,
        fragment,
        l4,
    })
}

fn parse_ipv6(packet: &[u8]) -> Result<ParsedPacket, PacketReject> {
    if packet.len() < 40 {
        return Err(PacketReject::Invalid("ipv6 header short"));
    }
    let payload_len = usize::from(u16::from_be_bytes([packet[4], packet[5]]));
    if payload_len == 0 {
        return Err(PacketReject::UnsupportedProtocol(0));
    }
    if 40 + payload_len != packet.len() {
        return Err(PacketReject::Invalid("ipv6 payload length"));
    }
    let mut next_header = packet[6];
    let mut offset = 40usize;
    let mut extension_headers = 0u8;
    // smoltcp 0.12 parses a single Hop-by-Hop header and no other IPv6
    // extension header. Anything else is rejected up front rather than fed to
    // a stack that would silently drop it or misparse the transport.
    while next_header == 0 {
        extension_headers += 1;
        if extension_headers > 1 {
            return Err(PacketReject::UnsupportedExtension(next_header));
        }
        if offset + 2 > packet.len() {
            return Err(PacketReject::Invalid("ipv6 hop-by-hop short"));
        }
        let extension_len = (usize::from(packet[offset + 1]) + 1) * 8;
        if offset + extension_len > packet.len() {
            return Err(PacketReject::Invalid("ipv6 hop-by-hop length"));
        }
        next_header = packet[offset];
        offset += extension_len;
    }
    if matches!(next_header, 43 | 44 | 50 | 51 | 60 | 59) {
        return Err(PacketReject::UnsupportedExtension(next_header));
    }
    let mut src_bytes = [0u8; 16];
    let mut dst_bytes = [0u8; 16];
    src_bytes.copy_from_slice(&packet[8..24]);
    dst_bytes.copy_from_slice(&packet[24..40]);
    let src = IpAddr::V6(Ipv6Addr::from(src_bytes));
    let dst = IpAddr::V6(Ipv6Addr::from(dst_bytes));
    validate_ip_unicast(src, dst)?;
    let fragment = FragmentKind::Unfragmented;
    let l4 = parse_l4(packet, offset, next_header, fragment, src, dst)?;
    Ok(ParsedPacket {
        src,
        dst,
        fragment,
        l4,
    })
}

fn validate_ip_unicast(src: IpAddr, dst: IpAddr) -> Result<(), PacketReject> {
    let valid_unicast = |address: &IpAddr| match address {
        IpAddr::V4(v4) => !v4.is_unspecified() && !v4.is_multicast() && !v4.is_broadcast(),
        IpAddr::V6(v6) => *v6 != Ipv6Addr::UNSPECIFIED && !v6.is_multicast(),
    };
    if !valid_unicast(&src) {
        return Err(PacketReject::Invalid("source not unicast"));
    }
    if !valid_unicast(&dst) {
        return Err(PacketReject::Invalid("destination not unicast"));
    }
    if src.is_ipv4() != dst.is_ipv4() {
        return Err(PacketReject::Invalid("mixed address families"));
    }
    Ok(())
}

fn parse_l4(
    packet: &[u8],
    offset: usize,
    protocol: u8,
    fragment: FragmentKind,
    src: IpAddr,
    dst: IpAddr,
) -> Result<L4Header, PacketReject> {
    if !matches!(protocol, 6 | 17) {
        return Err(PacketReject::UnsupportedProtocol(protocol));
    }
    if fragment == FragmentKind::Later {
        return Ok(match protocol {
            6 => L4Header::LaterFragment { protocol: 6 },
            _ => L4Header::LaterFragment { protocol: 17 },
        });
    }
    let payload = &packet[offset..];
    match protocol {
        6 => {
            if payload.len() < 20 {
                if fragment == FragmentKind::First {
                    return Ok(L4Header::FragmentedTcp);
                }
                return Err(PacketReject::Invalid("tcp header short"));
            }
            let data_offset = usize::from(payload[12] >> 4) * 4;
            if data_offset < 20 || data_offset > payload.len() {
                return Err(PacketReject::Invalid("tcp data offset"));
            }
            let src_port = u16::from_be_bytes([payload[0], payload[1]]);
            let dst_port = u16::from_be_bytes([payload[2], payload[3]]);
            if src_port == 0 || dst_port == 0 {
                return Err(PacketReject::Invalid("tcp port zero"));
            }
            if fragment == FragmentKind::Unfragmented
                && !transport_checksum_valid(protocol, src, dst, payload)
            {
                return Err(PacketReject::Invalid("tcp checksum"));
            }
            Ok(L4Header::Tcp {
                src: src_port,
                dst: dst_port,
                flags: payload[13],
            })
        }
        17 => {
            if payload.len() < 8 {
                if fragment == FragmentKind::First {
                    return Ok(L4Header::FragmentedUdp);
                }
                return Err(PacketReject::Invalid("udp header short"));
            }
            let src_port = u16::from_be_bytes([payload[0], payload[1]]);
            let dst_port = u16::from_be_bytes([payload[2], payload[3]]);
            let udp_len = usize::from(u16::from_be_bytes([payload[4], payload[5]]));
            if src_port == 0 || dst_port == 0 {
                return Err(PacketReject::Invalid("udp port zero"));
            }
            if udp_len < 8 {
                return Err(PacketReject::Invalid("udp length"));
            }
            if fragment == FragmentKind::Unfragmented {
                if udp_len != payload.len() {
                    return Err(PacketReject::Invalid("udp length mismatch"));
                }
                let checksum = u16::from_be_bytes([payload[6], payload[7]]);
                if (checksum != 0 || src.is_ipv6())
                    && !transport_checksum_valid(protocol, src, dst, payload)
                {
                    return Err(PacketReject::Invalid("udp checksum"));
                }
            }
            Ok(L4Header::Udp {
                src: src_port,
                dst: dst_port,
            })
        }
        _ => Err(PacketReject::UnsupportedProtocol(protocol)),
    }
}

fn ones_complement_sum(bytes: &[u8]) -> u16 {
    let mut sum = 0u32;
    let mut chunks = bytes.chunks_exact(2);
    for chunk in &mut chunks {
        sum += u32::from(u16::from_be_bytes([chunk[0], chunk[1]]));
    }
    if let Some(&last) = chunks.remainder().first() {
        sum += u32::from(last) << 8;
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    sum as u16
}

fn transport_sum(mut sum: u32, bytes: &[u8]) -> u32 {
    let mut chunks = bytes.chunks_exact(2);
    for chunk in &mut chunks {
        sum += u32::from(u16::from_be_bytes([chunk[0], chunk[1]]));
    }
    if let Some(&last) = chunks.remainder().first() {
        sum += u32::from(last) << 8;
    }
    sum
}

fn fold_sum(mut sum: u32) -> u16 {
    while (sum >> 16) != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    sum as u16
}

fn transport_checksum_valid(protocol: u8, src: IpAddr, dst: IpAddr, segment: &[u8]) -> bool {
    if segment.len() > 65_535 {
        return false;
    }
    let mut sum = 0u32;
    match (src, dst) {
        (IpAddr::V4(src), IpAddr::V4(dst)) => {
            sum = transport_sum(sum, &src.octets());
            sum = transport_sum(sum, &dst.octets());
            sum = transport_sum(sum, &[0, protocol]);
            sum = transport_sum(sum, &(segment.len() as u16).to_be_bytes());
        }
        (IpAddr::V6(src), IpAddr::V6(dst)) => {
            sum = transport_sum(sum, &src.octets());
            sum = transport_sum(sum, &dst.octets());
            sum = transport_sum(sum, &(segment.len() as u32).to_be_bytes());
            sum = transport_sum(sum, &[0, 0, 0, protocol]);
        }
        _ => return false,
    }
    sum = transport_sum(sum, segment);
    fold_sum(sum) == 0xffff
}

// ── bounded queue device for smoltcp ─────────────────────────────

struct QueueDevice {
    rx: VecDeque<Vec<u8>>,
    tx: VecDeque<Vec<u8>>,
    mtu: usize,
    tx_limit: usize,
    stats: Arc<StdMutex<TunStats>>,
}

impl QueueDevice {
    fn new(mtu: usize, tx_limit: usize, stats: Arc<StdMutex<TunStats>>) -> Self {
        Self {
            rx: VecDeque::new(),
            tx: VecDeque::new(),
            mtu,
            tx_limit,
            stats,
        }
    }

    fn push_rx(&mut self, packet: Vec<u8>) {
        if self.rx.len() >= TUN_DEFAULT_QUEUE_PACKETS * 4 {
            // The core drains rx every loop; this is a defensive bound for
            // malformed callers and is counted rather than allocating further.
            let mut stats = self
                .stats
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            stats.rx_queue_full = stats.rx_queue_full.saturating_add(1);
            return;
        }
        self.rx.push_back(packet);
    }
}

struct DeviceRxToken(Vec<u8>);

impl RxToken for DeviceRxToken {
    fn consume<R, F>(self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        f(&self.0)
    }
}

struct DeviceTxToken<'a> {
    queue: &'a mut VecDeque<Vec<u8>>,
    stats: &'a Arc<StdMutex<TunStats>>,
}

impl TxToken for DeviceTxToken<'_> {
    fn consume<R, F>(self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let mut buffer = vec![0u8; len];
        let result = f(&mut buffer);
        if len == 0 {
            return result;
        }
        if self.queue.len() >= TUN_DEFAULT_DEVICE_TX_PACKETS {
            let mut stats = self
                .stats
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            stats.tx_queue_full = stats.tx_queue_full.saturating_add(1);
        } else {
            self.queue.push_back(buffer);
        }
        result
    }
}

impl Device for QueueDevice {
    type RxToken<'a> = DeviceRxToken;
    type TxToken<'a> = DeviceTxToken<'a>;

    fn receive(
        &mut self,
        _timestamp: SmolInstant,
    ) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let packet = self.rx.pop_front()?;
        Some((
            DeviceRxToken(packet),
            DeviceTxToken {
                queue: &mut self.tx,
                stats: &self.stats,
            },
        ))
    }

    fn transmit(&mut self, _timestamp: SmolInstant) -> Option<Self::TxToken<'_>> {
        if self.tx.len() >= self.tx_limit {
            return None;
        }
        Some(DeviceTxToken {
            queue: &mut self.tx,
            stats: &self.stats,
        })
    }

    #[allow(clippy::field_reassign_with_default)]
    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ip;
        capabilities.max_transmission_unit = self.mtu;
        capabilities.checksum = ChecksumCapabilities::default();
        capabilities
    }
}

// ── relay tasks ─────────────────────────────────────────────────

struct AbortTaskOnDrop(Option<JoinHandle<()>>);

impl AbortTaskOnDrop {
    async fn finish(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
            let _ = handle.await;
        }
    }
}

impl Drop for AbortTaskOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

enum ToUpstream {
    Data(Vec<u8>),
    Eof,
}

enum TcpRelayEvent {
    Ready(bool),
    Data(Vec<u8>),
    Eof,
    Error,
}

enum UdpRelayEvent {
    Ready(bool),
    Response {
        target: ProxyTarget,
        payload: Vec<u8>,
    },
    DatagramError,
}

async fn read_tunnel_reply<S>(reader: &mut S) -> bool
where
    S: AsyncRead + Unpin,
{
    let result = tokio::time::timeout(
        TUN_DEFAULT_CONNECT_TIMEOUT + Duration::from_secs(10),
        read_json_line(reader),
    )
    .await;
    match result {
        Ok(Ok(Some(line))) => serde_json::from_slice::<TransparentFlowReply>(&line)
            .map(|reply| reply.ok && reply.decision == TransparentDecisionKind::Tunnel)
            .unwrap_or(false),
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_tcp_relay(
    origin: SocketAddr,
    target: ProxyTarget,
    identity: TransparentIdentity,
    selection: Option<TransparentSelection>,
    tracker: Arc<crate::connections::ConnectionTracker>,
    mut to_upstream: mpsc::Receiver<ToUpstream>,
    from_upstream: mpsc::Sender<TcpRelayEvent>,
    wake: Arc<Notify>,
) {
    let (client, server) = tokio::io::duplex(TUN_DEFAULT_DUPLEX_BYTES);
    let mut guard = AbortTaskOnDrop(Some(tokio::spawn(async move {
        let _ = serve_tcp_with_ingress(
            server,
            target,
            identity,
            selection,
            tracker,
            TransparentIngress::Tun,
            origin,
        )
        .await;
    })));
    let (mut client_read, mut client_write) = tokio::io::split(client);
    let ready = read_tunnel_reply(&mut client_read).await;
    if from_upstream
        .send(TcpRelayEvent::Ready(ready))
        .await
        .is_err()
    {
        guard.finish().await;
        return;
    }
    wake.notify_one();
    if !ready {
        guard.finish().await;
        return;
    }
    let mut buffer = vec![0u8; TUN_DEFAULT_RELAY_CHUNK_BYTES];
    let mut read_open = true;
    let mut write_open = true;
    while read_open || write_open {
        tokio::select! {
            biased;
            message = to_upstream.recv(), if write_open => {
                match message {
                    None | Some(ToUpstream::Eof) => {
                        let _ = client_write.shutdown().await;
                        write_open = false;
                    }
                    Some(ToUpstream::Data(data)) => {
                        if client_write.write_all(&data).await.is_err() {
                            write_open = false;
                            let _ = from_upstream.send(TcpRelayEvent::Error).await;
                        }
                        wake.notify_one();
                    }
                }
            }
            read = client_read.read(&mut buffer), if read_open => {
                match read {
                    Ok(0) => {
                        read_open = false;
                        let _ = from_upstream.send(TcpRelayEvent::Eof).await;
                        wake.notify_one();
                    }
                    Ok(count) => {
                        if from_upstream
                            .send(TcpRelayEvent::Data(buffer[..count].to_vec()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                        wake.notify_one();
                    }
                    Err(_) => {
                        read_open = false;
                        let _ = from_upstream.send(TcpRelayEvent::Error).await;
                        wake.notify_one();
                    }
                }
            }
        }
    }
    guard.finish().await;
}

async fn read_udp_frame<R>(reader: &mut R, max_body: usize) -> Result<Option<Vec<u8>>, ()>
where
    R: AsyncRead + Unpin,
{
    let mut length = [0u8; 4];
    match reader.read_exact(&mut length).await {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(_) => return Err(()),
    }
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 || length > max_body {
        return Err(());
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).await.map_err(|_| ())?;
    Ok(Some(body))
}

#[allow(clippy::too_many_arguments)]
async fn run_udp_relay(
    origin: SocketAddr,
    target: ProxyTarget,
    identity: TransparentIdentity,
    selection: Option<TransparentSelection>,
    tracker: Arc<crate::connections::ConnectionTracker>,
    mut to_relay: mpsc::Receiver<Vec<u8>>,
    from_relay: mpsc::Sender<UdpRelayEvent>,
    wake: Arc<Notify>,
) {
    let (client, server) = tokio::io::duplex(TUN_DEFAULT_DUPLEX_BYTES);
    let mut guard = AbortTaskOnDrop(Some(tokio::spawn(async move {
        let _ = serve_udp_with_ingress(
            server,
            target,
            identity,
            selection,
            tracker,
            TransparentIngress::Tun,
            origin,
        )
        .await;
    })));
    let (mut client_read, mut client_write) = tokio::io::split(client);
    let ready = read_tunnel_reply(&mut client_read).await;
    if from_relay.send(UdpRelayEvent::Ready(ready)).await.is_err() {
        guard.finish().await;
        return;
    }
    wake.notify_one();
    if !ready {
        guard.finish().await;
        return;
    }
    let max_body = 1 + 16 + 2 + 65_507;
    loop {
        tokio::select! {
            biased;
            frame = to_relay.recv() => {
                match frame {
                    Some(frame) => {
                        if client_write.write_all(&frame).await.is_err() {
                            break;
                        }
                        wake.notify_one();
                    }
                    None => break,
                }
            }
            body = read_udp_frame(&mut client_read, max_body) => {
                match body {
                    Ok(Some(body)) => {
                        if body.first() == Some(&0) {
                            // serve_udp error frame (family 0); keep the
                            // association, count the failed datagram.
                            if from_relay.send(UdpRelayEvent::DatagramError).await.is_err() {
                                break;
                            }
                            wake.notify_one();
                            continue;
                        }
                        match decode_datagram_frame(&body) {
                            Ok((target, payload)) => {
                                if from_relay
                                    .send(UdpRelayEvent::Response { target, payload })
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                                wake.notify_one();
                            }
                            Err(_) => break,
                        }
                    }
                    Ok(None) | Err(()) => break,
                }
            }
        }
    }
    guard.finish().await;
}

// ── data plane core ────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct TcpKey {
    src: SocketAddr,
    dst: SocketAddr,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct UdpKey {
    src: IpAddr,
    port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TcpFlowState {
    Handshaking,
    Connecting,
    Relaying,
}

struct TcpFlow {
    socket: smoltcp::iface::SocketHandle,
    key: TcpKey,
    target: ProxyTarget,
    state: TcpFlowState,
    created_at: Instant,
    last_activity: Instant,
    connecting_started: Option<Instant>,
    closing_since: Option<Instant>,
    aborting: bool,
    rejected: bool,
    relay_task: Option<JoinHandle<()>>,
    to_relay: Option<mpsc::Sender<ToUpstream>>,
    from_relay: Option<mpsc::Receiver<TcpRelayEvent>>,
    pending_tx: VecDeque<u8>,
    eof_from_upstream: bool,
    upstream_close_sent: bool,
    eof_to_upstream_sent: bool,
}

struct UdpAssociation {
    state: TcpFlowState,
    created_at: Instant,
    last_activity: Instant,
    relay_task: Option<JoinHandle<()>>,
    to_relay: Option<mpsc::Sender<Vec<u8>>>,
    from_relay: Option<mpsc::Receiver<UdpRelayEvent>>,
}

struct TunCore {
    plane: Arc<TunDataPlane>,
    iface: Interface,
    device: QueueDevice,
    sockets: SocketSet<'static>,
    tcp_keys: BTreeMap<TcpKey, smoltcp::iface::SocketHandle>,
    tcp_flows: BTreeMap<smoltcp::iface::SocketHandle, TcpFlow>,
    udp_ports: BTreeMap<u16, smoltcp::iface::SocketHandle>,
    udp_associations: BTreeMap<UdpKey, UdpAssociation>,
    stats: StatsHandle,
    wake: Arc<Notify>,
}

impl TunCore {
    fn new(plane: Arc<TunDataPlane>, stats: StatsHandle, wake: Arc<Notify>) -> Self {
        let config = &plane.config;
        let inner_stats = stats.inner.clone();
        let mut device = QueueDevice::new(config.mtu, config.device_tx_packets, inner_stats);
        let mut smol_config = SmolConfig::new(HardwareAddress::Ip);
        smol_config.random_seed = random_seed();
        let mut iface = Interface::new(smol_config, &mut device, SmolInstant::now());
        iface.update_ip_addrs(|addresses| {
            addresses
                .push(IpCidr::new(IpAddress::Ipv4(TUN_IPV4_ADDRESS), 32))
                .expect("IPv4 interface address fits the configured slot count");
            addresses
                .push(IpCidr::new(IpAddress::Ipv6(TUN_IPV6_ADDRESS), 128))
                .expect("IPv6 interface address fits the configured slot count");
        });
        iface
            .routes_mut()
            .add_default_ipv4_route(TUN_IPV4_ADDRESS)
            .expect("default IPv4 route fits");
        iface
            .routes_mut()
            .add_default_ipv6_route(TUN_IPV6_ADDRESS)
            .expect("default IPv6 route fits");
        // AnyIP accepts packets addressed to arbitrary destinations; a route
        // still has to exist because that is how smoltcp decides whether the
        // host would have sent the packet into this interface.
        iface.set_any_ip(true);
        Self {
            plane,
            iface,
            device,
            sockets: SocketSet::new(Vec::new()),
            tcp_keys: BTreeMap::new(),
            tcp_flows: BTreeMap::new(),
            udp_ports: BTreeMap::new(),
            udp_associations: BTreeMap::new(),
            stats,
            wake,
        }
    }

    fn ensure_udp_port(&mut self, port: u16) -> Option<smoltcp::iface::SocketHandle> {
        if let Some(handle) = self.udp_ports.get(&port) {
            return Some(*handle);
        }
        if self.udp_ports.len() >= self.plane.config.max_udp_ports {
            self.stats
                .bump(|stats| stats.packets_dropped = stats.packets_dropped.saturating_add(1));
            return None;
        }
        let metadata_entries = self.plane.config.udp_metadata_entries;
        let buffer_bytes = self.plane.config.udp_port_buffer_bytes;
        let rx_metadata = (0..metadata_entries)
            .map(|_| udp::PacketMetadata::EMPTY)
            .collect::<Vec<_>>();
        let tx_metadata = (0..metadata_entries)
            .map(|_| udp::PacketMetadata::EMPTY)
            .collect::<Vec<_>>();
        let rx_buffer = udp::PacketBuffer::new(rx_metadata, vec![0u8; buffer_bytes]);
        let tx_buffer = udp::PacketBuffer::new(tx_metadata, vec![0u8; buffer_bytes]);
        let mut socket = udp::Socket::new(rx_buffer, tx_buffer);
        if socket.bind(port).is_err() {
            self.stats
                .bump(|stats| stats.packets_dropped = stats.packets_dropped.saturating_add(1));
            return None;
        }
        let handle = self.sockets.add(socket);
        self.udp_ports.insert(port, handle);
        self.stats.bump(|stats| {
            stats.udp_ports_active = self.udp_ports.len() as u64;
        });
        Some(handle)
    }

    fn process_inbound(&mut self, packet: Vec<u8>) {
        self.stats
            .bump(|stats| stats.packets_in = stats.packets_in.saturating_add(1));
        let parsed = match parse_packet(&packet, self.plane.config.mtu) {
            Ok(parsed) => parsed,
            Err(reject) => {
                self.stats.bump(|stats| match reject {
                    PacketReject::TooLarge => {
                        stats.packets_too_large = stats.packets_too_large.saturating_add(1)
                    }
                    PacketReject::Invalid(_) => {
                        stats.packets_invalid = stats.packets_invalid.saturating_add(1)
                    }
                    PacketReject::UnsupportedProtocol(_)
                    | PacketReject::UnsupportedExtension(_) => {
                        stats.packets_unsupported = stats.packets_unsupported.saturating_add(1)
                    }
                });
                return;
            }
        };

        match parsed.l4 {
            L4Header::Tcp { dst, flags, .. } => {
                let is_syn = flags & 0x02 != 0 && flags & 0x10 == 0;
                if is_syn && parsed.fragment != FragmentKind::Later {
                    let Some(src_port) = tcp_src_port(&parsed.l4) else {
                        return;
                    };
                    let key = TcpKey {
                        src: SocketAddr::new(parsed.src, src_port),
                        dst: SocketAddr::new(parsed.dst, dst),
                    };
                    if !self.tcp_keys.contains_key(&key) {
                        if self.tcp_flows.len() >= self.plane.config.max_tcp_flows {
                            self.stats.bump(|stats| {
                                stats.tcp_connections_rejected =
                                    stats.tcp_connections_rejected.saturating_add(1);
                                stats.packets_dropped = stats.packets_dropped.saturating_add(1);
                            });
                            return;
                        }
                        if !self.create_tcp_listener(key.clone(), parsed.dst, dst) {
                            self.stats.bump(|stats| {
                                stats.tcp_connections_rejected =
                                    stats.tcp_connections_rejected.saturating_add(1);
                            });
                            return;
                        }
                    }
                }
                self.device.push_rx(packet);
            }
            L4Header::FragmentedTcp => {
                // A fragmented first TCP fragment with too little header to
                // identify ports is left to smoltcp reassembly. It cannot be
                // pre-registered as a listener.
                self.device.push_rx(packet);
            }
            L4Header::Udp { dst, .. } => {
                if self.ensure_udp_port(dst).is_none() {
                    return;
                }
                self.device.push_rx(packet);
            }
            L4Header::FragmentedUdp | L4Header::LaterFragment { .. } => {
                // Port socket is created by the first unfragmented/first
                // fragment; a later fragment with no earlier first fragment
                // will be dropped by smoltcp reassembly.
                self.device.push_rx(packet);
            }
        }
    }

    fn create_tcp_listener(&mut self, key: TcpKey, dst: IpAddr, dst_port: u16) -> bool {
        let buffer_bytes = self.plane.config.tcp_buffer_bytes;
        let rx = tcp::SocketBuffer::new(vec![0u8; buffer_bytes]);
        let tx = tcp::SocketBuffer::new(vec![0u8; buffer_bytes]);
        let mut socket = tcp::Socket::new(rx, tx);
        socket.set_nagle_enabled(false);
        if socket
            .listen(IpListenEndpoint {
                addr: None,
                port: dst_port,
            })
            .is_err()
        {
            return false;
        }
        let socket_handle = self.sockets.add(socket);
        let Ok(target) = ProxyTarget::new(dst.to_string(), dst_port) else {
            let _ = self.sockets.remove(socket_handle);
            return false;
        };
        let now = Instant::now();
        self.tcp_keys.insert(key.clone(), socket_handle);
        self.tcp_flows.insert(
            socket_handle,
            TcpFlow {
                socket: socket_handle,
                key,
                target,
                state: TcpFlowState::Handshaking,
                created_at: now,
                last_activity: now,
                connecting_started: None,
                closing_since: None,
                aborting: false,
                rejected: false,
                relay_task: None,
                to_relay: None,
                from_relay: None,
                pending_tx: VecDeque::new(),
                eof_from_upstream: false,
                upstream_close_sent: false,
                eof_to_upstream_sent: false,
            },
        );
        self.stats.bump(|stats| {
            stats.tcp_connections_opened = stats.tcp_connections_opened.saturating_add(1);
            stats.tcp_connections_active = stats.tcp_connections_active.saturating_add(1);
        });
        true
    }

    async fn drive_tcp(&mut self) -> bool {
        let handles: Vec<smoltcp::iface::SocketHandle> = self.tcp_flows.keys().copied().collect();
        let config = self.plane.config.clone();
        let now = Instant::now();
        let mut spawn_relay = Vec::new();
        let mut abort_handles = Vec::new();
        let mut remove = Vec::new();
        let mut uploaded_total = 0u64;
        let mut downloaded_total = 0u64;
        let mut worked = false;

        for handle in handles {
            let Some(flow_snapshot) = self.tcp_flows.get(&handle) else {
                continue;
            };
            let socket_handle = flow_snapshot.socket;
            let aborting = flow_snapshot.aborting;
            let state = flow_snapshot.state;
            let created_at = flow_snapshot.created_at;
            let connecting_started = flow_snapshot.connecting_started;
            let closing_since = flow_snapshot.closing_since;
            let socket_state = self.sockets.get::<tcp::Socket>(socket_handle).state();
            let socket_tuple_closed = socket_state == tcp::State::Closed
                && self
                    .sockets
                    .get::<tcp::Socket>(socket_handle)
                    .remote_endpoint()
                    .is_none();

            let mut abort_now = false;
            let mut remove_now = false;
            if aborting {
                if socket_tuple_closed
                    || now.duration_since(closing_since.unwrap_or(now)) >= TUN_MAX_ABORT_DRAIN
                {
                    remove_now = true;
                }
            } else {
                match state {
                    TcpFlowState::Handshaking => {
                        // A client may send data and FIN in the same poll that
                        // completes the handshake; the passive socket is then
                        // already in CLOSE-WAIT and must still be accepted.
                        if matches!(
                            socket_state,
                            tcp::State::Established | tcp::State::CloseWait
                        ) {
                            spawn_relay.push(handle);
                            worked = true;
                        } else if matches!(socket_state, tcp::State::Closed | tcp::State::TimeWait)
                        {
                            remove_now = true;
                        } else if now.duration_since(created_at) >= config.tcp_handshake_timeout {
                            abort_now = true;
                        }
                    }
                    TcpFlowState::Connecting => {
                        let started = connecting_started.unwrap_or(created_at);
                        if matches!(socket_state, tcp::State::Closed | tcp::State::TimeWait) {
                            remove_now = true;
                        } else if now.duration_since(started) >= config.tcp_connect_timeout {
                            abort_now = true;
                        } else {
                            let flow = self.tcp_flows.get_mut(&handle).expect("flow checked above");
                            if let Some(receiver) = flow.from_relay.as_mut() {
                                loop {
                                    match receiver.try_recv() {
                                        Ok(TcpRelayEvent::Ready(true)) => {
                                            if flow.state == TcpFlowState::Connecting {
                                                flow.state = TcpFlowState::Relaying;
                                                flow.last_activity = now;
                                                worked = true;
                                            }
                                        }
                                        Ok(TcpRelayEvent::Ready(false)) => {
                                            flow.rejected = true;
                                            abort_now = true;
                                            break;
                                        }
                                        Ok(TcpRelayEvent::Error)
                                        | Ok(TcpRelayEvent::Data(_))
                                        | Ok(TcpRelayEvent::Eof) => {
                                            abort_now = true;
                                            break;
                                        }
                                        Err(mpsc::error::TryRecvError::Empty) => break,
                                        Err(mpsc::error::TryRecvError::Disconnected) => {
                                            abort_now = true;
                                            break;
                                        }
                                    }
                                }
                            } else {
                                abort_now = true;
                            }
                        }
                    }
                    TcpFlowState::Relaying => {
                        let flow = self.tcp_flows.get_mut(&handle).expect("flow checked above");
                        let socket = self.sockets.get_mut::<tcp::Socket>(socket_handle);
                        let mut relay_channel_closed = false;
                        let mut events = Vec::new();
                        // Do not pull more relay data once the socket transmit
                        // side has a full buffer's worth pending. Leaving
                        // chunks in the bounded relay channel pushes
                        // backpressure up to the upstream TCP connection.
                        if flow.pending_tx.len() < config.tcp_buffer_bytes {
                            if let Some(receiver) = flow.from_relay.as_mut() {
                                loop {
                                    match receiver.try_recv() {
                                        Ok(event) => events.push(event),
                                        Err(mpsc::error::TryRecvError::Empty) => break,
                                        Err(mpsc::error::TryRecvError::Disconnected) => {
                                            relay_channel_closed = true;
                                            break;
                                        }
                                    }
                                    if events.len() >= 64 {
                                        break;
                                    }
                                }
                            } else {
                                relay_channel_closed = true;
                            }
                        }
                        for event in events {
                            match event {
                                TcpRelayEvent::Ready(_) => {}
                                TcpRelayEvent::Data(chunk) => {
                                    let bound = config.tcp_buffer_bytes
                                        + config.relay_chunk_bytes
                                        + config.relay_queue_chunks * config.relay_chunk_bytes;
                                    if flow.pending_tx.len() + chunk.len() > bound {
                                        abort_now = true;
                                        break;
                                    }
                                    flow.pending_tx.extend(chunk);
                                    flow.last_activity = now;
                                    worked = true;
                                }
                                TcpRelayEvent::Eof => {
                                    flow.eof_from_upstream = true;
                                    flow.last_activity = now;
                                    worked = true;
                                }
                                TcpRelayEvent::Error => {
                                    abort_now = true;
                                    break;
                                }
                            }
                        }

                        if !abort_now && socket.can_send() && !flow.pending_tx.is_empty() {
                            let contiguous = flow.pending_tx.make_contiguous();
                            match socket.send_slice(contiguous) {
                                Ok(written) if written > 0 => {
                                    flow.pending_tx.drain(..written);
                                    download_total_add(&mut downloaded_total, written);
                                    flow.last_activity = now;
                                    worked = true;
                                }
                                Ok(_) => {}
                                Err(_) => abort_now = true,
                            }
                        }
                        if !abort_now {
                            if let Some(sender) = flow.to_relay.as_ref() {
                                while socket.can_recv() {
                                    let Ok(permit) = sender.try_reserve() else {
                                        break;
                                    };
                                    let mut chunk = vec![0u8; config.relay_chunk_bytes];
                                    match socket.recv_slice(&mut chunk) {
                                        Ok(count) if count > 0 => {
                                            chunk.truncate(count);
                                            permit.send(ToUpstream::Data(chunk));
                                            uploaded_total =
                                                uploaded_total.saturating_add(count as u64);
                                            flow.last_activity = now;
                                            worked = true;
                                        }
                                        _ => break,
                                    }
                                }
                            } else {
                                abort_now = true;
                            }
                        }
                        if !abort_now
                            && !flow.eof_to_upstream_sent
                            && !socket.may_recv()
                            && !socket.can_recv()
                        {
                            if let Some(sender) = flow.to_relay.as_ref() {
                                match sender.try_send(ToUpstream::Eof) {
                                    Ok(()) => {
                                        flow.eof_to_upstream_sent = true;
                                        flow.closing_since.get_or_insert(now);
                                        worked = true;
                                    }
                                    Err(mpsc::error::TrySendError::Full(_)) => {}
                                    Err(mpsc::error::TrySendError::Closed(_)) => abort_now = true,
                                }
                            }
                        }
                        if !abort_now
                            && flow.eof_from_upstream
                            && flow.pending_tx.is_empty()
                            && !flow.upstream_close_sent
                        {
                            socket.close();
                            flow.upstream_close_sent = true;
                            flow.closing_since.get_or_insert(now);
                            worked = true;
                        }
                        if relay_channel_closed && !flow.eof_from_upstream {
                            abort_now = true;
                        }
                        if !abort_now {
                            let state_now = socket.state();
                            if state_now == tcp::State::TimeWait {
                                flow.closing_since.get_or_insert(now);
                            }
                            if state_now == tcp::State::Closed && socket.remote_endpoint().is_none()
                            {
                                remove_now = true;
                            } else if let Some(since) = flow.closing_since {
                                let closing = matches!(
                                    state_now,
                                    tcp::State::Closed
                                        | tcp::State::TimeWait
                                        | tcp::State::FinWait1
                                        | tcp::State::FinWait2
                                        | tcp::State::Closing
                                        | tcp::State::LastAck
                                );
                                if closing
                                    && now.duration_since(since) >= config.tcp_closing_timeout
                                {
                                    match state_now {
                                        tcp::State::Closed | tcp::State::TimeWait => {
                                            remove_now = true;
                                        }
                                        _ => abort_now = true,
                                    }
                                }
                            }
                            if !abort_now
                                && !remove_now
                                && now.duration_since(flow.last_activity) >= config.tcp_idle_timeout
                            {
                                abort_now = true;
                            }
                        }
                    }
                }
            }

            if abort_now {
                abort_handles.push(handle);
            } else if remove_now {
                remove.push(handle);
            }
        }

        if uploaded_total > 0 {
            self.stats.bump(|stats| {
                stats.tcp_bytes_uploaded = stats.tcp_bytes_uploaded.saturating_add(uploaded_total);
            });
        }
        if downloaded_total > 0 {
            self.stats.bump(|stats| {
                stats.tcp_bytes_downloaded =
                    stats.tcp_bytes_downloaded.saturating_add(downloaded_total);
            });
        }

        for handle in abort_handles {
            let socket_handle = {
                let Some(flow) = self.tcp_flows.get_mut(&handle) else {
                    continue;
                };
                if flow.aborting {
                    continue;
                }
                flow.aborting = true;
                flow.closing_since.get_or_insert(now);
                flow.to_relay = None;
                flow.socket
            };
            self.sockets.get_mut::<tcp::Socket>(socket_handle).abort();
            worked = true;
        }

        for handle in spawn_relay {
            let Some(flow) = self.tcp_flows.get(&handle) else {
                continue;
            };
            if flow.state != TcpFlowState::Handshaking || flow.aborting {
                continue;
            }
            let origin = flow.key.src;
            let target = flow.target.clone();
            let identity = self.plane.identity.clone();
            let selection = self.plane.runtime.transparent_selection(&identity);
            let tracker = self.plane.runtime.connection_tracker();
            let (to_tx, to_rx) = mpsc::channel(config.relay_queue_chunks);
            let (from_tx, from_rx) = mpsc::channel(config.relay_queue_chunks);
            let wake = self.wake.clone();
            let task = tokio::spawn(run_tcp_relay(
                origin, target, identity, selection, tracker, to_rx, from_tx, wake,
            ));
            if let Some(flow) = self.tcp_flows.get_mut(&handle) {
                flow.state = TcpFlowState::Connecting;
                flow.connecting_started = Some(now);
                flow.last_activity = now;
                flow.to_relay = Some(to_tx);
                flow.from_relay = Some(from_rx);
                flow.relay_task = Some(task);
            }
        }

        let mut tasks = Vec::new();
        let mut closed_count = 0u64;
        let mut failed_count = 0u64;
        let mut rejected_count = 0u64;
        for handle in remove {
            let Some(flow) = self.tcp_flows.remove(&handle) else {
                continue;
            };
            self.tcp_keys.remove(&flow.key);
            let _ = self.sockets.remove(flow.socket);
            if let Some(task) = flow.relay_task {
                tasks.push(task);
            }
            closed_count += 1;
            if flow.aborting || flow.state == TcpFlowState::Handshaking {
                failed_count += 1;
            }
            if flow.rejected {
                rejected_count += 1;
            }
            worked = true;
        }
        if closed_count > 0 {
            self.stats.bump(|stats| {
                stats.tcp_connections_active =
                    stats.tcp_connections_active.saturating_sub(closed_count);
                stats.tcp_connections_closed =
                    stats.tcp_connections_closed.saturating_add(closed_count);
                stats.tcp_connections_failed =
                    stats.tcp_connections_failed.saturating_add(failed_count);
                stats.tcp_connections_rejected = stats
                    .tcp_connections_rejected
                    .saturating_add(rejected_count);
            });
        }
        for task in tasks {
            task.abort();
            let _ = tokio::time::timeout(TUN_MAX_ABORT_DRAIN, task).await;
        }
        worked
    }

    async fn drive_udp(&mut self) {
        let now = Instant::now();
        let config = self.plane.config.clone();
        let port_handles: Vec<(u16, smoltcp::iface::SocketHandle)> = self
            .udp_ports
            .iter()
            .map(|(port, handle)| (*port, *handle))
            .collect();
        let mut received = Vec::new();
        for (port, handle) in port_handles {
            let socket = self.sockets.get_mut::<udp::Socket>(handle);
            loop {
                let mut buffer = vec![0u8; 65_507 + 16];
                match socket.recv_slice(&mut buffer) {
                    Ok((count, meta)) => {
                        let Some(local_address) = meta.local_address else {
                            continue;
                        };
                        let dst = ip_from_smol(local_address);
                        let src = ip_from_smol(meta.endpoint.addr);
                        buffer.truncate(count);
                        received.push((src, meta.endpoint.port, dst, port, buffer));
                    }
                    Err(_) => break,
                }
                if received.len() >= 4096 {
                    break;
                }
            }
        }

        for (src, src_port, dst, dst_port, payload) in received {
            self.stats.bump(|stats| {
                stats.udp_datagrams_in = stats.udp_datagrams_in.saturating_add(1);
            });
            let key = UdpKey {
                src,
                port: src_port,
            };
            let exists = self.udp_associations.contains_key(&key);
            if !exists {
                if self.udp_associations.len() >= config.max_udp_associations {
                    self.stats.bump(|stats| {
                        stats.udp_datagrams_dropped = stats.udp_datagrams_dropped.saturating_add(1);
                    });
                    continue;
                }
                let Ok(target) = ProxyTarget::new(dst.to_string(), dst_port) else {
                    continue;
                };
                let identity = self.plane.identity.clone();
                let selection = self.plane.runtime.transparent_selection(&identity);
                let tracker = self.plane.runtime.connection_tracker();
                let (to_tx, to_rx) = mpsc::channel(config.max_udp_datagrams_per_assoc);
                let (from_tx, from_rx) = mpsc::channel(config.max_pending_udp_responses);
                let wake = self.wake.clone();
                let origin = SocketAddr::new(src, src_port);
                let task = tokio::spawn(run_udp_relay(
                    origin, target, identity, selection, tracker, to_rx, from_tx, wake,
                ));
                self.udp_associations.insert(
                    key.clone(),
                    UdpAssociation {
                        state: TcpFlowState::Connecting,
                        created_at: now,
                        last_activity: now,
                        relay_task: Some(task),
                        to_relay: Some(to_tx),
                        from_relay: Some(from_rx),
                    },
                );
                self.stats.bump(|stats| {
                    stats.udp_associations_opened = stats.udp_associations_opened.saturating_add(1);
                    stats.udp_associations_active = stats.udp_associations_active.saturating_add(1);
                });
            }
            let Ok(target) = ProxyTarget::new(dst.to_string(), dst_port) else {
                continue;
            };
            let Ok(frame) = crate::transparent::encode_datagram_frame(&target, &payload) else {
                self.stats.bump(|stats| {
                    stats.udp_datagrams_dropped = stats.udp_datagrams_dropped.saturating_add(1);
                });
                continue;
            };
            if let Some(association) = self.udp_associations.get_mut(&key) {
                let sent = association
                    .to_relay
                    .as_ref()
                    .is_some_and(|sender| sender.try_send(frame).is_ok());
                if sent {
                    association.last_activity = now;
                } else {
                    self.stats.bump(|stats| {
                        stats.udp_datagrams_dropped = stats.udp_datagrams_dropped.saturating_add(1);
                    });
                }
            }
        }

        let assoc_keys: Vec<UdpKey> = self.udp_associations.keys().cloned().collect();
        let mut responses = Vec::new();
        let mut remove = Vec::new();
        for key in assoc_keys {
            let Some(association) = self.udp_associations.get_mut(&key) else {
                continue;
            };
            let mut events = Vec::new();
            let mut channel_closed = false;
            if let Some(receiver) = association.from_relay.as_mut() {
                loop {
                    match receiver.try_recv() {
                        Ok(event) => events.push(event),
                        Err(mpsc::error::TryRecvError::Empty) => break,
                        Err(mpsc::error::TryRecvError::Disconnected) => {
                            channel_closed = true;
                            break;
                        }
                    }
                    if events.len() >= 128 {
                        break;
                    }
                }
            }
            for event in events {
                match event {
                    UdpRelayEvent::Ready(true) => {
                        if association.state == TcpFlowState::Connecting {
                            association.state = TcpFlowState::Relaying;
                            association.last_activity = now;
                        }
                    }
                    UdpRelayEvent::Ready(false) => {
                        remove.push(key.clone());
                    }
                    UdpRelayEvent::Response { target, payload } => {
                        association.last_activity = now;
                        responses.push((key.clone(), target, payload));
                    }
                    UdpRelayEvent::DatagramError => {
                        association.last_activity = now;
                        self.stats.bump(|stats| {
                            stats.udp_datagrams_dropped =
                                stats.udp_datagrams_dropped.saturating_add(1);
                        });
                    }
                }
            }
            if channel_closed {
                remove.push(key.clone());
            }
            if (now.duration_since(association.created_at) >= config.tcp_connect_timeout
                && association.state == TcpFlowState::Connecting)
                || now.duration_since(association.last_activity) >= config.udp_idle_timeout
            {
                remove.push(key.clone());
            }
        }

        for (key, target, payload) in responses {
            let Ok(host) = target.host.parse::<IpAddr>() else {
                continue;
            };
            let Some(port_handle) = self.ensure_udp_port(target.port) else {
                self.stats.bump(|stats| {
                    stats.udp_datagrams_dropped = stats.udp_datagrams_dropped.saturating_add(1);
                });
                continue;
            };
            let metadata = UdpMetadata {
                endpoint: IpEndpoint {
                    addr: ip_to_smol(key.src),
                    port: key.port,
                },
                local_address: Some(ip_to_smol(host)),
                meta: Default::default(),
            };
            let socket = self.sockets.get_mut::<udp::Socket>(port_handle);
            match socket.send_slice(&payload, metadata) {
                Ok(()) => {
                    self.stats.bump(|stats| {
                        stats.udp_datagrams_out = stats.udp_datagrams_out.saturating_add(1);
                    });
                    if let Some(association) = self.udp_associations.get_mut(&key) {
                        association.last_activity = now;
                    }
                }
                Err(_) => {
                    self.stats.bump(|stats| {
                        stats.udp_datagrams_dropped = stats.udp_datagrams_dropped.saturating_add(1);
                    });
                }
            }
        }

        let mut tasks = Vec::new();
        for key in remove {
            let Some(association) = self.udp_associations.remove(&key) else {
                continue;
            };
            if let Some(task) = association.relay_task {
                tasks.push(task);
            }
            self.stats.bump(|stats| {
                stats.udp_associations_active = stats.udp_associations_active.saturating_sub(1);
                stats.udp_associations_closed = stats.udp_associations_closed.saturating_add(1);
            });
        }
        for task in tasks {
            task.abort();
            let _ = tokio::time::timeout(TUN_MAX_ABORT_DRAIN, task).await;
        }
    }

    fn drain_outbound(&mut self, outbound: &mut mpsc::Sender<Vec<u8>>) -> bool {
        let mut progressed = false;
        while let Some(packet) = self.device.tx.pop_front() {
            match outbound.try_send(packet) {
                Ok(()) => progressed = true,
                Err(mpsc::error::TrySendError::Full(packet)) => {
                    self.device.tx.push_front(packet);
                    self.stats.bump(|stats| {
                        stats.tx_queue_full = stats.tx_queue_full.saturating_add(1);
                    });
                    break;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    self.stats.bump(|stats| {
                        stats.packets_dropped = stats.packets_dropped.saturating_add(1);
                    });
                }
            }
        }
        progressed
    }

    fn has_aborting_flows(&self) -> bool {
        self.tcp_flows.values().any(|flow| flow.aborting)
    }

    fn next_timeout(&self, now: Instant) -> Option<Duration> {
        let config = &self.plane.config;
        let mut next: Option<Duration> = None;
        let mut consider = |deadline: Duration| {
            next = Some(next.map_or(deadline, |current| current.min(deadline)));
        };
        for flow in self.tcp_flows.values() {
            match flow.state {
                TcpFlowState::Handshaking => {
                    consider(
                        config
                            .tcp_handshake_timeout
                            .saturating_sub(now.duration_since(flow.created_at)),
                    );
                }
                TcpFlowState::Connecting => {
                    let started = flow.connecting_started.unwrap_or(flow.created_at);
                    consider(
                        config
                            .tcp_connect_timeout
                            .saturating_sub(now.duration_since(started)),
                    );
                }
                TcpFlowState::Relaying => {
                    consider(
                        config
                            .tcp_idle_timeout
                            .saturating_sub(now.duration_since(flow.last_activity)),
                    );
                    if let Some(since) = flow.closing_since {
                        consider(
                            config
                                .tcp_closing_timeout
                                .saturating_sub(now.duration_since(since)),
                        );
                    }
                }
            }
        }
        for association in self.udp_associations.values() {
            consider(
                config
                    .udp_idle_timeout
                    .saturating_sub(now.duration_since(association.last_activity)),
            );
            if association.state == TcpFlowState::Connecting {
                consider(
                    config
                        .tcp_connect_timeout
                        .saturating_sub(now.duration_since(association.created_at)),
                );
            }
        }
        next
    }

    async fn cleanup_all(&mut self) {
        let mut tasks = Vec::new();
        for (_, flow) in std::mem::take(&mut self.tcp_flows) {
            if let Some(task) = flow.relay_task {
                tasks.push(task);
            }
        }
        self.tcp_keys.clear();
        for (_, association) in std::mem::take(&mut self.udp_associations) {
            if let Some(task) = association.relay_task {
                tasks.push(task);
            }
        }
        self.stats.bump(|stats| {
            stats.tcp_connections_active = 0;
            stats.udp_associations_active = 0;
        });
        for task in tasks {
            task.abort();
            let _ = tokio::time::timeout(TUN_MAX_ABORT_DRAIN, task).await;
        }
    }
}

fn download_total_add(total: &mut u64, value: usize) {
    *total = total.saturating_add(value as u64);
}

fn tcp_src_port(l4: &L4Header) -> Option<u16> {
    match l4 {
        L4Header::Tcp { src, .. } | L4Header::Udp { src, .. } => Some(*src),
        _ => None,
    }
}

fn ip_to_smol(address: IpAddr) -> IpAddress {
    match address {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            IpAddress::Ipv4(Ipv4Address::new(octets[0], octets[1], octets[2], octets[3]))
        }
        IpAddr::V6(v6) => {
            let octets = v6.octets();
            let segments = [
                u16::from_be_bytes([octets[0], octets[1]]),
                u16::from_be_bytes([octets[2], octets[3]]),
                u16::from_be_bytes([octets[4], octets[5]]),
                u16::from_be_bytes([octets[6], octets[7]]),
                u16::from_be_bytes([octets[8], octets[9]]),
                u16::from_be_bytes([octets[10], octets[11]]),
                u16::from_be_bytes([octets[12], octets[13]]),
                u16::from_be_bytes([octets[14], octets[15]]),
            ];
            IpAddress::Ipv6(Ipv6Address::new(
                segments[0],
                segments[1],
                segments[2],
                segments[3],
                segments[4],
                segments[5],
                segments[6],
                segments[7],
            ))
        }
    }
}

fn ip_from_smol(address: IpAddress) -> IpAddr {
    match address {
        IpAddress::Ipv4(v4) => IpAddr::V4(Ipv4Addr::from(v4.octets())),
        IpAddress::Ipv6(v6) => IpAddr::V6(Ipv6Addr::from(v6.octets())),
    }
}

fn random_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    nanos ^ (u64::from(std::process::id()) << 32) ^ 0x9e37_79b9_7f4a_7c15
}

pub struct TunDataPlane {
    runtime: Arc<GatewayRuntime>,
    config: TunConfig,
    stats: Arc<StdMutex<TunStats>>,
    identity: TransparentIdentity,
}

impl TunDataPlane {
    pub fn new(runtime: Arc<GatewayRuntime>, config: TunConfig) -> Arc<Self> {
        let stats = StatsHandle::new();
        Arc::new(Self {
            runtime,
            config,
            stats: stats.inner,
            identity: TransparentIdentity {
                app_keys: Vec::new(),
                process_names: Vec::new(),
                app_label: None,
                process_pid: None,
                executable_path: None,
            },
        })
    }

    pub fn config(&self) -> &TunConfig {
        &self.config
    }

    pub fn stats(&self) -> TunStats {
        self.stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub async fn run(
        self: &Arc<Self>,
        reader: Box<dyn PacketReader>,
        writer: Box<dyn PacketWriter>,
        shutdown: CancellationToken,
    ) -> Result<TunStats, MeshError> {
        self.config.validate_for_run()?;
        let stats = StatsHandle {
            inner: self.stats.clone(),
        };
        let wake = Arc::new(Notify::new());
        let mut core = TunCore::new(self.clone(), stats.clone(), wake.clone());

        let (inbound_tx, mut inbound_rx) =
            mpsc::channel::<Vec<u8>>(self.config.inbound_queue_packets);
        let (mut outbound_tx, mut outbound_rx) =
            mpsc::channel::<Vec<u8>>(self.config.outbound_queue_packets);
        let reader_stats = stats.clone();
        let reader_shutdown = shutdown.clone();
        let mut reader = reader;
        let reader_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = reader_shutdown.cancelled() => return Ok::<(), MeshError>(()),
                    result = reader.read_packet() => {
                        match result {
                            Ok(Some(packet)) => {
                                match inbound_tx.try_send(packet) {
                                    Ok(()) => {}
                                    Err(mpsc::error::TrySendError::Full(_)) => {
                                        reader_stats.bump(|stats| {
                                            stats.rx_queue_full =
                                                stats.rx_queue_full.saturating_add(1);
                                        });
                                    }
                                    Err(mpsc::error::TrySendError::Closed(_)) => return Ok(()),
                                }
                            }
                            Ok(None) => return Ok(()),
                            Err(error) => return Err(error),
                        }
                    }
                }
            }
        });

        let writer_stats = stats.clone();
        let writer_wake = wake.clone();
        let mut writer = writer;
        let mut writer_task = tokio::spawn(async move {
            while let Some(packet) = outbound_rx.recv().await {
                writer.write_packet(&packet).await?;
                writer_stats.bump(|stats| {
                    stats.packets_out = stats.packets_out.saturating_add(1);
                });
                writer_wake.notify_one();
            }
            Ok::<(), MeshError>(())
        });

        let mut reader_error: Option<MeshError> = None;
        let mut writer_error: Option<MeshError> = None;
        let mut writer_finished = false;

        loop {
            if shutdown.is_cancelled() {
                break;
            }
            let mut worked = false;
            let mut inbound_closed = false;
            for _ in 0..self.config.inbound_queue_packets {
                match inbound_rx.try_recv() {
                    Ok(packet) => {
                        core.process_inbound(packet);
                        worked = true;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        inbound_closed = true;
                        break;
                    }
                }
            }
            if inbound_closed {
                break;
            }

            let smol_now = SmolInstant::now();
            let _ = core
                .iface
                .poll(smol_now, &mut core.device, &mut core.sockets);
            core.drive_tcp().await;
            core.drive_udp().await;
            let smol_now = SmolInstant::now();
            let _ = core
                .iface
                .poll(smol_now, &mut core.device, &mut core.sockets);
            if core.drain_outbound(&mut outbound_tx) {
                worked = true;
            }
            if writer_task.is_finished() {
                writer_finished = true;
                break;
            }
            if core.has_aborting_flows() {
                worked = true;
            }

            let now = Instant::now();
            let poll_delay = core
                .iface
                .poll_delay(SmolInstant::now(), &core.sockets)
                .map(|duration| Duration::from_micros(duration.total_micros()));
            let timeout_delay = core.next_timeout(now);
            let wait = match (poll_delay, timeout_delay) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            if core.has_aborting_flows() {
                tokio::time::sleep(Duration::from_millis(1)).await;
                continue;
            }
            if worked && wait.is_none_or(|delay| delay.is_zero()) {
                tokio::task::yield_now().await;
                continue;
            }
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => break,
                result = &mut writer_task, if !writer_finished => {
                    writer_finished = true;
                    match result {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => writer_error = Some(error),
                        Err(error) => writer_error = Some(MeshError::with_context(
                            ErrorCode::TaskJoinFailed,
                            format!("TUN writer task failed: {error}"),
                        )),
                    }
                    break;
                }
                packet = inbound_rx.recv() => {
                    match packet {
                        Some(packet) => {
                            core.process_inbound(packet);
                            // Process immediately on the next loop iteration.
                            continue;
                        }
                        None => {
                            break;
                        }
                    }
                }
                _ = wake.notified() => {}
                _ = async {
                    if let Some(delay) = wait {
                        tokio::time::sleep(delay).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {}
            }
            if writer_task.is_finished() {
                writer_finished = true;
                break;
            }
        }

        core.cleanup_all().await;
        // Flush packets still held inside the smoltcp device/queues on a
        // clean stop. The peer may already be gone; bounded by a short drain.
        let _ = core
            .iface
            .poll(SmolInstant::now(), &mut core.device, &mut core.sockets);
        core.drain_outbound(&mut outbound_tx);
        drop(outbound_tx);

        let reader_result = if reader_task.is_finished() {
            reader_task.await
        } else {
            reader_task.abort();
            let _ = reader_task.await;
            Ok(Ok(()))
        };
        match reader_result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => reader_error = Some(error),
            Err(error) => {
                reader_error = Some(MeshError::with_context(
                    ErrorCode::TaskJoinFailed,
                    format!("TUN reader task failed: {error}"),
                ))
            }
        }
        let writer_result = if writer_finished {
            writer_task.await
        } else {
            match tokio::time::timeout(TUN_MAX_ABORT_DRAIN, writer_task).await {
                Ok(result) => result,
                Err(_) => {
                    return Err(MeshError::with_context(
                        ErrorCode::StopTimeout,
                        "TUN writer did not finish within the shutdown bound",
                    ))
                }
            }
        };
        match writer_result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => writer_error = Some(error),
            Err(error) => {
                writer_error = Some(MeshError::with_context(
                    ErrorCode::TaskJoinFailed,
                    format!("TUN writer task failed: {error}"),
                ))
            }
        }
        if let Some(error) = reader_error.or(writer_error) {
            return Err(error);
        }
        Ok(core.stats.snapshot())
    }
}

impl core::fmt::Debug for TunDataPlane {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("TunDataPlane")
            .field("config", &self.config)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_validation_rejects_impossible_values() {
        assert!(TunConfig::default().validate().is_ok());
        let config = TunConfig {
            mtu: 100,
            ..TunConfig::default()
        };
        assert!(matches!(
            config.validate(),
            Err(error) if error.code == ErrorCode::InvalidMtu
        ));
        let config = TunConfig {
            max_tcp_flows: 0,
            ..TunConfig::default()
        };
        assert!(matches!(
            config.validate(),
            Err(error) if error.code == ErrorCode::InvalidQueueCapacity
        ));
        let config = TunConfig {
            tcp_idle_timeout: Duration::ZERO,
            ..TunConfig::default()
        };
        assert!(config.validate_for_run().is_err());
    }

    #[test]
    fn parser_rejects_malformed_packets() {
        // Truncated and wrong-version packets.
        assert!(matches!(
            parse_packet(&[], 1500),
            Err(PacketReject::Invalid(_))
        ));
        assert!(matches!(
            parse_packet(&[0x50; 20], 1500),
            Err(PacketReject::Invalid(_))
        ));
        // Invalid IPv4 header checksum.
        let mut ipv4 = vec![0u8; 20];
        ipv4[0] = 0x45;
        ipv4[2..4].copy_from_slice(&20u16.to_be_bytes());
        ipv4[9] = 6;
        ipv4[12] = 10;
        ipv4[16] = 127;
        ipv4[19] = 1;
        assert!(matches!(
            parse_packet(&ipv4, 1500),
            Err(PacketReject::Invalid(_))
        ));
        // Oversized packet is rejected by the MTU bound.
        assert!(matches!(
            parse_packet(&vec![0u8; 1501], 1500),
            Err(PacketReject::TooLarge)
        ));
    }

    #[test]
    fn udp_frame_roundtrip_rejects_empty_and_oversized_lengths() {
        let target = ProxyTarget::new("192.0.2.10", 53).unwrap();
        let frame = crate::transparent::encode_datagram_frame(&target, b"dns").unwrap();
        let body = &frame[4..];
        let (decoded, payload) = decode_datagram_frame(body).unwrap();
        assert_eq!(decoded.host, "192.0.2.10");
        assert_eq!(decoded.port, 53);
        assert_eq!(payload, b"dns");
    }
}
