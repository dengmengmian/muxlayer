//! Strict IPv4/IPv6 packet parsing and ICMP echo construction for the P0 Host
//! acceptance path.
//!
//! The parser rejects truncated, overlong, internally inconsistent and
//! checksum-invalid packets instead of forwarding best-effort data. It is not a
//! firewall and does not implement mesh ACLs; those arrive with the P1/P2 data
//! plane. Only ICMP echo checksums are used for P0 evidence.

use meshvia_types::{ErrorCode, IcmpEchoKind, IpFamily, MeshError};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub const MAX_PACKET_SIZE: usize = 65_535;
const IPV4_MIN_HEADER: usize = 20;
const IPV6_HEADER: usize = 40;
const MAX_EXTENSION_HEADERS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IcmpEcho {
    pub kind: IcmpEchoKind,
    pub id: u16,
    pub sequence: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPacket {
    pub family: IpFamily,
    pub source: IpAddr,
    pub destination: IpAddr,
    pub protocol: u8,
    pub total_len: usize,
    pub fragment: bool,
    /// TCP/UDP source port. `None` for other protocols and non-first fragments.
    pub source_port: Option<u16>,
    /// TCP/UDP destination port. `None` for other protocols and non-first
    /// fragments.
    pub destination_port: Option<u16>,
    pub icmp: Option<IcmpEcho>,
    pub icmp_payload_offset: Option<usize>,
    pub icmp_payload_len: usize,
}

impl ParsedPacket {
    pub fn icmp_payload<'a>(&self, packet: &'a [u8]) -> Option<&'a [u8]> {
        let offset = self.icmp_payload_offset?;
        let end = offset + self.icmp_payload_len;
        packet.get(offset..end)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EchoProbe {
    pub family: IpFamily,
    pub source: IpAddr,
    pub destination: IpAddr,
    pub id: u16,
    pub sequence: u16,
    pub payload: Vec<u8>,
    pub packet: Vec<u8>,
}

fn invalid(code: ErrorCode, context: &'static str) -> MeshError {
    MeshError::with_context(code, context)
}

pub fn parse_packet(packet: &[u8]) -> Result<ParsedPacket, MeshError> {
    if packet.is_empty() {
        return Err(MeshError::new(ErrorCode::PacketTooShort));
    }
    if packet.len() > MAX_PACKET_SIZE {
        return Err(MeshError::new(ErrorCode::PacketTooLong));
    }
    match packet[0] >> 4 {
        4 => parse_ipv4(packet),
        6 => parse_ipv6(packet),
        _ => Err(MeshError::new(ErrorCode::InvalidIpVersion)),
    }
}

fn parse_ipv4(packet: &[u8]) -> Result<ParsedPacket, MeshError> {
    if packet.len() < IPV4_MIN_HEADER {
        return Err(MeshError::new(ErrorCode::PacketTooShort));
    }
    let header_len = usize::from(packet[0] & 0x0f) * 4;
    if header_len < IPV4_MIN_HEADER || header_len > packet.len() {
        return Err(invalid(ErrorCode::InvalidIpHeader, "bad IPv4 IHL"));
    }
    let total_len = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
    if total_len != packet.len() || total_len < header_len {
        return Err(invalid(
            ErrorCode::InvalidLength,
            "IPv4 total length does not match packet",
        ));
    }
    if checksum(&packet[..header_len]) != 0 {
        return Err(invalid(
            ErrorCode::InvalidChecksum,
            "IPv4 header checksum invalid",
        ));
    }
    let flags_fragment = u16::from_be_bytes([packet[6], packet[7]]);
    let fragment = flags_fragment & 0x2000 != 0 || flags_fragment & 0x1fff != 0;
    let protocol = packet[9];
    let source = IpAddr::V4(Ipv4Addr::new(
        packet[12], packet[13], packet[14], packet[15],
    ));
    let destination = IpAddr::V4(Ipv4Addr::new(
        packet[16], packet[17], packet[18], packet[19],
    ));

    let mut icmp = None;
    let mut icmp_payload_offset = None;
    let mut icmp_payload_len = 0;
    if !fragment && protocol == 1 {
        let l4 = &packet[header_len..total_len];
        let echo = parse_icmp4(l4)?;
        if let Some(echo) = echo {
            icmp = Some(echo);
            icmp_payload_offset = Some(header_len + 8);
            icmp_payload_len = total_len - header_len - 8;
        }
    }
    let (source_port, destination_port) = if fragment {
        (None, None)
    } else {
        parse_transport_ports(protocol, &packet[header_len..total_len])?
    };

    Ok(ParsedPacket {
        family: IpFamily::V4,
        source,
        destination,
        protocol,
        total_len,
        fragment,
        source_port,
        destination_port,
        icmp,
        icmp_payload_offset,
        icmp_payload_len,
    })
}

fn parse_icmp4(l4: &[u8]) -> Result<Option<IcmpEcho>, MeshError> {
    if l4.len() < 8 {
        return Err(MeshError::new(ErrorCode::PacketTooShort));
    }
    if checksum(l4) != 0 {
        return Err(invalid(
            ErrorCode::InvalidChecksum,
            "ICMPv4 checksum invalid",
        ));
    }
    Ok(match (l4[0], l4[1]) {
        (8, 0) | (0, 0) => Some(IcmpEcho {
            kind: if l4[0] == 8 {
                IcmpEchoKind::Request
            } else {
                IcmpEchoKind::Reply
            },
            id: u16::from_be_bytes([l4[4], l4[5]]),
            sequence: u16::from_be_bytes([l4[6], l4[7]]),
        }),
        _ => None,
    })
}

fn parse_ipv6(packet: &[u8]) -> Result<ParsedPacket, MeshError> {
    if packet.len() < IPV6_HEADER {
        return Err(MeshError::new(ErrorCode::PacketTooShort));
    }
    let payload_len = usize::from(u16::from_be_bytes([packet[4], packet[5]]));
    if payload_len == 0 {
        // Jumbograms require hop-by-hop parsing and are not part of P0.
        return Err(invalid(
            ErrorCode::UnsupportedPacket,
            "IPv6 empty payload or jumbogram",
        ));
    }
    let total_len = IPV6_HEADER + payload_len;
    if total_len != packet.len() {
        return Err(invalid(
            ErrorCode::InvalidLength,
            "IPv6 payload length does not match packet",
        ));
    }
    let mut next_header = packet[6];
    let mut cursor = IPV6_HEADER;
    let mut fragment = false;

    for _ in 0..MAX_EXTENSION_HEADERS {
        match next_header {
            0 | 43 | 60 => {
                if cursor + 2 > packet.len() {
                    return Err(invalid(
                        ErrorCode::InvalidLength,
                        "truncated IPv6 extension header",
                    ));
                }
                let ext_len = (usize::from(packet[cursor + 1]) + 1) * 8;
                if cursor + ext_len > packet.len() {
                    return Err(invalid(
                        ErrorCode::InvalidLength,
                        "IPv6 extension header exceeds packet",
                    ));
                }
                next_header = packet[cursor];
                cursor += ext_len;
            }
            44 => {
                if cursor + 8 > packet.len() {
                    return Err(invalid(
                        ErrorCode::InvalidLength,
                        "truncated IPv6 fragment header",
                    ));
                }
                let fragment_field = u16::from_be_bytes([packet[cursor + 2], packet[cursor + 3]]);
                let offset = fragment_field >> 3;
                let more = fragment_field & 1 != 0;
                fragment = offset != 0 || more;
                next_header = packet[cursor];
                cursor += 8;
            }
            51 => {
                if cursor + 2 > packet.len() {
                    return Err(invalid(
                        ErrorCode::InvalidLength,
                        "truncated IPv6 AH header",
                    ));
                }
                let ext_len = (usize::from(packet[cursor + 1]) + 2) * 4;
                if cursor + ext_len > packet.len() {
                    return Err(invalid(
                        ErrorCode::InvalidLength,
                        "IPv6 AH header exceeds packet",
                    ));
                }
                next_header = packet[cursor];
                cursor += ext_len;
            }
            59 => break,
            _ => break,
        }
    }
    if cursor > packet.len() {
        return Err(invalid(
            ErrorCode::InvalidLength,
            "IPv6 header chain exceeds packet",
        ));
    }

    let mut source_octets = [0u8; 16];
    source_octets.copy_from_slice(&packet[8..24]);
    let mut destination_octets = [0u8; 16];
    destination_octets.copy_from_slice(&packet[24..40]);
    let source = IpAddr::V6(Ipv6Addr::from(source_octets));
    let destination = IpAddr::V6(Ipv6Addr::from(destination_octets));

    let mut icmp = None;
    let mut icmp_payload_offset = None;
    let mut icmp_payload_len = 0;
    if !fragment && next_header == 58 && cursor < packet.len() {
        let l4 = &packet[cursor..];
        let echo = parse_icmp6(&source, &destination, l4)?;
        if let Some(echo) = echo {
            icmp = Some(echo);
            icmp_payload_offset = Some(cursor + 8);
            icmp_payload_len = l4.len() - 8;
        }
    }
    let (source_port, destination_port) = if fragment {
        (None, None)
    } else {
        parse_transport_ports(next_header, &packet[cursor..])?
    };

    Ok(ParsedPacket {
        family: IpFamily::V6,
        source,
        destination,
        protocol: next_header,
        total_len,
        fragment,
        source_port,
        destination_port,
        icmp,
        icmp_payload_offset,
        icmp_payload_len,
    })
}

/// Reads the source/destination ports of a TCP or UDP segment. Other
/// protocols carry no ports. A truncated TCP/UDP header is rejected rather
/// than guessed at, so an ingress ACL can rely on the parsed values.
fn parse_transport_ports(protocol: u8, l4: &[u8]) -> Result<(Option<u16>, Option<u16>), MeshError> {
    if protocol != 6 && protocol != 17 {
        return Ok((None, None));
    }
    if l4.len() < 4 {
        return Err(invalid(
            ErrorCode::PacketTooShort,
            "TCP/UDP segment is shorter than the port header",
        ));
    }
    Ok((
        Some(u16::from_be_bytes([l4[0], l4[1]])),
        Some(u16::from_be_bytes([l4[2], l4[3]])),
    ))
}

fn parse_icmp6(
    source: &IpAddr,
    destination: &IpAddr,
    l4: &[u8],
) -> Result<Option<IcmpEcho>, MeshError> {
    if l4.len() < 4 {
        return Err(MeshError::new(ErrorCode::PacketTooShort));
    }
    let (IpAddr::V6(source), IpAddr::V6(destination)) = (source, destination) else {
        return Err(MeshError::new(ErrorCode::InvalidIpHeader));
    };
    if checksum_v6(*source, *destination, 58, l4) != 0 {
        return Err(invalid(
            ErrorCode::InvalidChecksum,
            "ICMPv6 checksum invalid",
        ));
    }
    if l4.len() < 8 {
        return Ok(None);
    }
    Ok(match (l4[0], l4[1]) {
        (128, 0) | (129, 0) => Some(IcmpEcho {
            kind: if l4[0] == 128 {
                IcmpEchoKind::Request
            } else {
                IcmpEchoKind::Reply
            },
            id: u16::from_be_bytes([l4[4], l4[5]]),
            sequence: u16::from_be_bytes([l4[6], l4[7]]),
        }),
        _ => None,
    })
}

/// Build a valid ICMP echo request with a deterministic payload.
pub fn build_echo_request(
    family: IpFamily,
    source: IpAddr,
    destination: IpAddr,
    id: u16,
    sequence: u16,
    payload: &[u8],
) -> Result<EchoProbe, MeshError> {
    match (family, source, destination) {
        (IpFamily::V4, IpAddr::V4(source), IpAddr::V4(destination)) => {
            build_echo_v4(source, destination, id, sequence, payload)
        }
        (IpFamily::V6, IpAddr::V6(source), IpAddr::V6(destination)) => {
            build_echo_v6(source, destination, id, sequence, payload)
        }
        _ => Err(invalid(
            ErrorCode::InvalidConfiguration,
            "echo addresses do not match IP family",
        )),
    }
}

fn build_echo_v4(
    source: Ipv4Addr,
    destination: Ipv4Addr,
    id: u16,
    sequence: u16,
    payload: &[u8],
) -> Result<EchoProbe, MeshError> {
    let icmp_len = 8 + payload.len();
    let total_len = IPV4_MIN_HEADER + icmp_len;
    if total_len > MAX_PACKET_SIZE || icmp_len > usize::from(u16::MAX) {
        return Err(MeshError::new(ErrorCode::PacketTooLong));
    }
    let mut packet = vec![0u8; total_len];
    packet[0] = 0x45;
    let total = u16::try_from(total_len).map_err(|_| MeshError::new(ErrorCode::PacketTooLong))?;
    packet[2..4].copy_from_slice(&total.to_be_bytes());
    packet[6..8].copy_from_slice(&0x4000u16.to_be_bytes());
    packet[8] = 64;
    packet[9] = 1;
    packet[12..16].copy_from_slice(&source.octets());
    packet[16..20].copy_from_slice(&destination.octets());

    let icmp = &mut packet[IPV4_MIN_HEADER..];
    icmp[0] = 8;
    icmp[4..6].copy_from_slice(&id.to_be_bytes());
    icmp[6..8].copy_from_slice(&sequence.to_be_bytes());
    icmp[8..].copy_from_slice(payload);
    let icmp_checksum = checksum(icmp);
    icmp[2..4].copy_from_slice(&icmp_checksum.to_be_bytes());
    let header_checksum = checksum(&packet[..IPV4_MIN_HEADER]);
    packet[10..12].copy_from_slice(&header_checksum.to_be_bytes());

    Ok(EchoProbe {
        family: IpFamily::V4,
        source: IpAddr::V4(source),
        destination: IpAddr::V4(destination),
        id,
        sequence,
        payload: payload.to_vec(),
        packet,
    })
}

fn build_echo_v6(
    source: Ipv6Addr,
    destination: Ipv6Addr,
    id: u16,
    sequence: u16,
    payload: &[u8],
) -> Result<EchoProbe, MeshError> {
    let icmp_len = 8 + payload.len();
    let total_len = IPV6_HEADER + icmp_len;
    if total_len > MAX_PACKET_SIZE || icmp_len > usize::from(u16::MAX) {
        return Err(MeshError::new(ErrorCode::PacketTooLong));
    }
    let mut packet = vec![0u8; total_len];
    packet[0] = 0x60;
    let payload_len =
        u16::try_from(icmp_len).map_err(|_| MeshError::new(ErrorCode::PacketTooLong))?;
    packet[4..6].copy_from_slice(&payload_len.to_be_bytes());
    packet[6] = 58;
    packet[7] = 64;
    packet[8..24].copy_from_slice(&source.octets());
    packet[24..40].copy_from_slice(&destination.octets());

    let icmp = &mut packet[IPV6_HEADER..];
    icmp[0] = 128;
    icmp[4..6].copy_from_slice(&id.to_be_bytes());
    icmp[6..8].copy_from_slice(&sequence.to_be_bytes());
    icmp[8..].copy_from_slice(payload);
    let icmp_checksum = checksum_v6(source, destination, 58, icmp);
    icmp[2..4].copy_from_slice(&icmp_checksum.to_be_bytes());

    Ok(EchoProbe {
        family: IpFamily::V6,
        source: IpAddr::V6(source),
        destination: IpAddr::V6(destination),
        id,
        sequence,
        payload: payload.to_vec(),
        packet,
    })
}

pub fn echo_reply_matches(parsed: &ParsedPacket, probe: &EchoProbe, reply: &[u8]) -> bool {
    let Some(echo) = parsed.icmp else {
        return false;
    };
    parsed.family == probe.family
        && echo.kind == IcmpEchoKind::Reply
        && echo.id == probe.id
        && echo.sequence == probe.sequence
        && parsed.source == probe.destination
        && parsed.destination == probe.source
        && parsed.icmp_payload(reply) == Some(probe.payload.as_slice())
}

/// One's-complement Internet checksum. A valid IPv4 header or ICMPv4 message
/// (including its own checksum field) sums to zero.
pub fn checksum(data: &[u8]) -> u16 {
    fold(sum16(data))
}

fn sum16(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    let mut chunks = data.chunks_exact(2);
    for chunk in &mut chunks {
        sum += u32::from(u16::from_be_bytes([chunk[0], chunk[1]]));
    }
    if let [last] = chunks.remainder() {
        sum += u32::from(*last) << 8;
    }
    sum
}

fn fold(mut sum: u32) -> u16 {
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn checksum_v6(source: Ipv6Addr, destination: Ipv6Addr, next_header: u8, payload: &[u8]) -> u16 {
    let mut sum = sum16(&source.octets()) + sum16(&destination.octets());
    let length = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    sum += (length >> 16) & 0xffff;
    sum += length & 0xffff;
    sum += u32::from(next_header);
    sum += sum16(payload);
    fold(sum)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn rfc_1071_checksum_vector_matches() {
        let data = [0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7];
        assert_eq!(checksum(&data), 0x220d);
    }

    fn v4_probe() -> EchoProbe {
        build_echo_request(
            IpFamily::V4,
            IpAddr::V4(Ipv4Addr::new(10, 88, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(10, 88, 0, 1)),
            7,
            9,
            b"MESHVIA-P0-ECHO",
        )
        .unwrap()
    }

    fn v6_probe() -> EchoProbe {
        build_echo_request(
            IpFamily::V6,
            IpAddr::V6("fd88::1".parse().unwrap()),
            IpAddr::V6("fd88::1".parse().unwrap()),
            7,
            9,
            b"MESHVIA-P0-ECHO",
        )
        .unwrap()
    }

    #[test]
    fn ipv4_echo_request_is_valid_and_parseable() {
        let probe = v4_probe();
        let parsed = parse_packet(&probe.packet).unwrap();
        assert_eq!(parsed.family, IpFamily::V4);
        assert_eq!(parsed.total_len, probe.packet.len());
        assert_eq!(parsed.icmp.unwrap().kind, IcmpEchoKind::Request);
        assert_eq!(
            parsed.icmp_payload(&probe.packet),
            Some(probe.payload.as_slice())
        );
        assert!(!parsed.fragment);
    }

    #[test]
    fn ipv6_echo_request_is_valid_and_parseable() {
        let probe = v6_probe();
        let parsed = parse_packet(&probe.packet).unwrap();
        assert_eq!(parsed.family, IpFamily::V6);
        assert_eq!(parsed.protocol, 58);
        assert_eq!(parsed.icmp.unwrap().sequence, 9);
        assert_eq!(
            parsed.icmp_payload(&probe.packet),
            Some(probe.payload.as_slice())
        );
    }

    #[test]
    fn corrupted_ipv4_header_checksum_is_rejected() {
        let mut probe = v4_probe();
        probe.packet[10] ^= 0xff;
        assert_eq!(
            parse_packet(&probe.packet).unwrap_err().code,
            ErrorCode::InvalidChecksum
        );
    }

    #[test]
    fn corrupted_icmp_checksum_is_rejected() {
        let mut probe = v6_probe();
        probe.packet[42] ^= 0xff;
        assert_eq!(
            parse_packet(&probe.packet).unwrap_err().code,
            ErrorCode::InvalidChecksum
        );
    }

    #[test]
    fn truncated_and_inconsistent_lengths_are_rejected() {
        let v4 = v4_probe();
        assert_eq!(
            parse_packet(&v4.packet[..19]).unwrap_err().code,
            ErrorCode::PacketTooShort
        );
        let mut bad = v4.packet.clone();
        bad[3] = bad[3].wrapping_add(1);
        assert_eq!(
            parse_packet(&bad).unwrap_err().code,
            ErrorCode::InvalidLength
        );

        let v6 = v6_probe();
        let mut bad = v6.packet.clone();
        bad[5] = bad[5].wrapping_add(1);
        assert_eq!(
            parse_packet(&bad).unwrap_err().code,
            ErrorCode::InvalidLength
        );
    }

    #[test]
    fn unknown_ip_version_is_rejected() {
        let mut packet = v4_probe().packet;
        packet[0] = 0x55;
        assert_eq!(
            parse_packet(&packet).unwrap_err().code,
            ErrorCode::InvalidIpVersion
        );
    }

    #[test]
    fn ipv6_extension_header_chain_is_walked() {
        let probe = v6_probe();
        let icmp = &probe.packet[IPV6_HEADER..];
        let mut packet = Vec::with_capacity(probe.packet.len() + 8);
        packet.extend_from_slice(&probe.packet[..IPV6_HEADER]);
        packet[6] = 0; // Hop-by-hop
        let payload_len = u16::from_be_bytes([packet[4], packet[5]]) + 8;
        packet[4..6].copy_from_slice(&payload_len.to_be_bytes());
        packet.extend_from_slice(&[58, 0, 1, 4, 0, 0, 0, 0]);
        packet.extend_from_slice(icmp);
        let parsed = parse_packet(&packet).unwrap();
        assert_eq!(parsed.protocol, 58);
        assert!(parsed.icmp.is_some());
    }

    #[test]
    fn non_first_ipv6_fragment_is_not_treated_as_icmp() {
        let probe = v6_probe();
        let icmp = &probe.packet[IPV6_HEADER..];
        let mut packet = Vec::with_capacity(probe.packet.len() + 8);
        packet.extend_from_slice(&probe.packet[..IPV6_HEADER]);
        packet[6] = 44; // Fragment header
        let payload_len = u16::from_be_bytes([packet[4], packet[5]]) + 8;
        packet[4..6].copy_from_slice(&payload_len.to_be_bytes());
        // offset = 1 (8-byte units), more fragments = 0
        packet.extend_from_slice(&[58, 0, 0, 8, 0, 0, 0, 0]);
        packet.extend_from_slice(icmp);
        let parsed = parse_packet(&packet).unwrap();
        assert!(parsed.fragment);
        assert!(parsed.icmp.is_none());
    }

    #[test]
    fn ipv4_fragments_are_not_parsed_as_complete_icmp() {
        let mut probe = v4_probe();
        probe.packet[6] |= 0x20; // MF flag
        probe.packet[10..12].fill(0);
        let header_checksum = checksum(&probe.packet[..IPV4_MIN_HEADER]);
        probe.packet[10..12].copy_from_slice(&header_checksum.to_be_bytes());
        let parsed = parse_packet(&probe.packet).unwrap();
        assert!(parsed.fragment);
        assert!(parsed.icmp.is_none());
    }

    #[test]
    fn reply_matching_checks_five_tuple_and_payload() {
        let probe = v6_probe();
        let mut reply = probe.packet.clone();
        reply[IPV6_HEADER] = 129;
        reply[IPV6_HEADER + 2] = 0;
        reply[IPV6_HEADER + 3] = 0;
        let (IpAddr::V6(source), IpAddr::V6(destination)) = (probe.destination, probe.source)
        else {
            unreachable!()
        };
        let icmp_checksum = checksum_v6(source, destination, 58, &reply[IPV6_HEADER..]);
        reply[IPV6_HEADER + 2..IPV6_HEADER + 4].copy_from_slice(&icmp_checksum.to_be_bytes());
        let parsed = parse_packet(&reply).unwrap();
        assert!(echo_reply_matches(&parsed, &probe, &reply));

        let mut mismatched = reply.clone();
        mismatched[IPV6_HEADER + 9] ^= 0xff;
        mismatched[IPV6_HEADER + 2] = 0;
        mismatched[IPV6_HEADER + 3] = 0;
        let icmp_checksum = checksum_v6(source, destination, 58, &mismatched[IPV6_HEADER..]);
        mismatched[IPV6_HEADER + 2..IPV6_HEADER + 4].copy_from_slice(&icmp_checksum.to_be_bytes());
        let parsed = parse_packet(&mismatched).unwrap();
        assert!(!echo_reply_matches(&parsed, &probe, &mismatched));
    }

    #[test]
    fn udp_packet_is_parsed_without_claiming_icmp() {
        let mut packet = vec![0u8; 28];
        packet[0] = 0x45;
        let total = 28u16;
        packet[2..4].copy_from_slice(&total.to_be_bytes());
        packet[8] = 64;
        packet[9] = 17;
        packet[12..16].copy_from_slice(&[10, 0, 0, 1]);
        packet[16..20].copy_from_slice(&[10, 0, 0, 2]);
        packet[20..22].copy_from_slice(&5353u16.to_be_bytes());
        packet[22..24].copy_from_slice(&53u16.to_be_bytes());
        let checksum = checksum(&packet[..20]);
        packet[10..12].copy_from_slice(&checksum.to_be_bytes());
        let parsed = parse_packet(&packet).unwrap();
        assert_eq!(parsed.protocol, 17);
        assert_eq!(parsed.source_port, Some(5353));
        assert_eq!(parsed.destination_port, Some(53));
        assert!(parsed.icmp.is_none());
    }

    #[test]
    fn tcp_ports_are_parsed_for_ipv4_and_ipv6() {
        let mut v4 = vec![0u8; 40];
        v4[0] = 0x45;
        v4[2..4].copy_from_slice(&40u16.to_be_bytes());
        v4[8] = 64;
        v4[9] = 6;
        v4[12..16].copy_from_slice(&[10, 0, 0, 1]);
        v4[16..20].copy_from_slice(&[10, 0, 0, 2]);
        v4[20..22].copy_from_slice(&49152u16.to_be_bytes());
        v4[22..24].copy_from_slice(&22u16.to_be_bytes());
        let checksum = checksum(&v4[..20]);
        v4[10..12].copy_from_slice(&checksum.to_be_bytes());
        let parsed = parse_packet(&v4).unwrap();
        assert_eq!(parsed.protocol, 6);
        assert_eq!(parsed.source_port, Some(49152));
        assert_eq!(parsed.destination_port, Some(22));

        let mut v6 = vec![0u8; 60];
        v6[0] = 0x60;
        v6[4..6].copy_from_slice(&20u16.to_be_bytes());
        v6[6] = 6;
        v6[7] = 64;
        v6[8..24].copy_from_slice(&"fd7d:213:77::1".parse::<Ipv6Addr>().unwrap().octets());
        v6[24..40].copy_from_slice(&"fd7d:213:77::2".parse::<Ipv6Addr>().unwrap().octets());
        v6[40..42].copy_from_slice(&59000u16.to_be_bytes());
        v6[42..44].copy_from_slice(&5900u16.to_be_bytes());
        let parsed = parse_packet(&v6).unwrap();
        assert_eq!(parsed.destination_port, Some(5900));
    }

    #[test]
    fn truncated_tcp_header_is_rejected() {
        let mut packet = vec![0u8; 22];
        packet[0] = 0x45;
        packet[2..4].copy_from_slice(&22u16.to_be_bytes());
        packet[8] = 64;
        packet[9] = 6;
        packet[12..16].copy_from_slice(&[10, 0, 0, 1]);
        packet[16..20].copy_from_slice(&[10, 0, 0, 2]);
        let checksum = checksum(&packet[..20]);
        packet[10..12].copy_from_slice(&checksum.to_be_bytes());
        assert_eq!(
            parse_packet(&packet).unwrap_err().code,
            ErrorCode::PacketTooShort
        );
    }

    #[test]
    fn family_mismatch_is_rejected_before_building() {
        assert!(build_echo_request(
            IpFamily::V6,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            0,
            0,
            b"x"
        )
        .is_err());
    }
}
