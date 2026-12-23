//! Bounded DNS wire parsing and response construction for the transparent
//! DNS ingress. Every name parser follows compression pointers with a strict
//! jump budget and visited-offset set so malformed or cyclic messages cannot
//! stall the gateway.

use std::net::{Ipv4Addr, Ipv6Addr};

pub const MAX_DNS_MESSAGE: usize = 65_535;
pub const MAX_UDP_DNS_QUERY: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsQuestion {
    pub id: u16,
    pub flags: u16,
    pub opcode: u8,
    pub rd: bool,
    pub cd: bool,
    pub edns: bool,
    pub qname: String,
    pub qtype: u16,
    pub qclass: u16,
    pub raw_question: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsParseError {
    pub id: Option<u16>,
    pub rcode: u8,
    pub question: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsWireError {
    TooShort,
    Malformed(&'static str),
    CompressionLoop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsRData {
    A(Ipv4Addr),
    Aaaa(Ipv6Addr),
    Cname(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsRecord {
    pub owner: String,
    pub rtype: u16,
    pub ttl: u32,
    pub rdata: DnsRData,
}

impl DnsRecord {
    pub fn a(owner: impl Into<String>, address: Ipv4Addr, ttl: u32) -> Self {
        Self {
            owner: owner.into(),
            rtype: 1,
            ttl,
            rdata: DnsRData::A(address),
        }
    }
    pub fn aaaa(owner: impl Into<String>, address: Ipv6Addr, ttl: u32) -> Self {
        Self {
            owner: owner.into(),
            rtype: 28,
            ttl,
            rdata: DnsRData::Aaaa(address),
        }
    }
    pub fn cname(owner: impl Into<String>, target: impl Into<String>, ttl: u32) -> Self {
        Self {
            owner: owner.into(),
            rtype: 5,
            ttl,
            rdata: DnsRData::Cname(target.into()),
        }
    }
}

pub fn parse_query(bytes: &[u8]) -> Result<DnsQuestion, DnsParseError> {
    let malformed = |id: Option<u16>, rcode: u8, question: Option<Vec<u8>>| DnsParseError {
        id,
        rcode,
        question,
    };
    if bytes.len() < 12 || bytes.len() > MAX_DNS_MESSAGE {
        return Err(malformed(None, 1, None));
    }
    let id = u16::from_be_bytes([bytes[0], bytes[1]]);
    let flags = u16::from_be_bytes([bytes[2], bytes[3]]);
    if flags & 0x8000 != 0 {
        return Err(malformed(Some(id), 1, None));
    }
    let qdcount = u16::from_be_bytes([bytes[4], bytes[5]]);
    if qdcount != 1 {
        return Err(malformed(Some(id), 1, None));
    }
    let (qname, mut pos) = parse_name(bytes, 12).map_err(|_| malformed(Some(id), 1, None))?;
    if qname.is_empty() {
        return Err(malformed(Some(id), 1, None));
    }
    if pos + 4 > bytes.len() {
        return Err(malformed(Some(id), 1, None));
    }
    let qtype = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]);
    let qclass = u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]);
    pos += 4;
    let raw_question = bytes[12..pos].to_vec();
    let opcode = ((flags >> 11) & 0x0f) as u8;
    if opcode != 0 {
        return Err(malformed(Some(id), 4, Some(raw_question)));
    }
    let arcount = u16::from_be_bytes([bytes[10], bytes[11]]);
    Ok(DnsQuestion {
        id,
        flags,
        opcode,
        rd: flags & 0x0100 != 0,
        cd: flags & 0x0010 != 0,
        edns: arcount > 0,
        qname,
        qtype,
        qclass,
        raw_question,
    })
}

fn encode_name(name: &str, out: &mut Vec<u8>) -> Result<(), DnsWireError> {
    let trimmed = name.trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        return Err(DnsWireError::Malformed("invalid name"));
    }
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 || label.bytes().any(|b| b < 0x21 || b == 0x7f) {
            return Err(DnsWireError::Malformed("invalid label"));
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    Ok(())
}

fn response_header(
    id: u16,
    rd: bool,
    cd: bool,
    opcode: u8,
    rcode: u8,
    qdcount: u16,
    ancount: u16,
) -> Vec<u8> {
    let mut flags = 0x8000u16 | (u16::from(opcode & 0x0f) << 11) | 0x0080;
    if rd {
        flags |= 0x0100;
    }
    if cd {
        flags |= 0x0010;
    }
    flags |= u16::from(rcode & 0x0f);
    let mut out = Vec::with_capacity(12);
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&flags.to_be_bytes());
    out.extend_from_slice(&qdcount.to_be_bytes());
    out.extend_from_slice(&ancount.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out
}

pub fn build_question_response(
    question: &DnsQuestion,
    rcode: u8,
    answers: &[DnsRecord],
    transport_tcp: bool,
) -> Vec<u8> {
    let limit = if transport_tcp { MAX_DNS_MESSAGE } else { 512 };
    let mut out = response_header(
        question.id,
        question.rd,
        question.cd,
        question.opcode,
        rcode,
        1,
        0,
    );
    out.extend_from_slice(&question.raw_question);
    let mut count: u16 = 0;
    let mut truncated = false;
    for answer in answers {
        let mut record = Vec::with_capacity(64);
        if encode_name(&answer.owner, &mut record).is_err() {
            continue;
        }
        record.extend_from_slice(&answer.rtype.to_be_bytes());
        record.extend_from_slice(&1u16.to_be_bytes());
        record.extend_from_slice(&answer.ttl.to_be_bytes());
        let mut rdata = Vec::with_capacity(32);
        let encoded = match &answer.rdata {
            DnsRData::A(address) => {
                rdata.extend_from_slice(&address.octets());
                true
            }
            DnsRData::Aaaa(address) => {
                rdata.extend_from_slice(&address.octets());
                true
            }
            DnsRData::Cname(target) => encode_name(target, &mut rdata).is_ok(),
        };
        if !encoded {
            continue;
        }
        if rdata.len() > u16::MAX as usize {
            continue;
        }
        record.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        record.extend_from_slice(&rdata);
        if out.len() + record.len() > limit {
            truncated = true;
            break;
        }
        out.extend_from_slice(&record);
        count = count.saturating_add(1);
    }
    out[6..8].copy_from_slice(&count.to_be_bytes());
    if truncated {
        let flags = u16::from_be_bytes([out[2], out[3]]) | 0x0200;
        out[2..4].copy_from_slice(&flags.to_be_bytes());
    }
    out
}

pub fn build_error_response(
    id: u16,
    rd: bool,
    opcode: u8,
    question: Option<&[u8]>,
    rcode: u8,
    _transport_tcp: bool,
) -> Vec<u8> {
    let qdcount = if question.is_some() { 1 } else { 0 };
    let mut out = response_header(id, rd, false, opcode, rcode, qdcount, 0);
    if let Some(question) = question {
        out.extend_from_slice(question);
    }
    out
}

fn parse_name(bytes: &[u8], start: usize) -> Result<(String, usize), DnsWireError> {
    let mut pos = start;
    let mut next_after = start;
    let mut jumped = false;
    let mut visited: Vec<usize> = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    let mut total_len = 0usize;
    let mut steps = 0usize;
    loop {
        steps += 1;
        if steps > 256 {
            return Err(DnsWireError::CompressionLoop);
        }
        if pos >= bytes.len() {
            return Err(DnsWireError::Malformed("name out of bounds"));
        }
        let length = bytes[pos];
        if length & 0xC0 == 0xC0 {
            if pos + 1 >= bytes.len() {
                return Err(DnsWireError::Malformed("pointer truncated"));
            }
            let target = (usize::from(length & 0x3F) << 8) | usize::from(bytes[pos + 1]);
            if target >= bytes.len() {
                return Err(DnsWireError::Malformed("pointer out of bounds"));
            }
            if target == pos || visited.contains(&target) {
                return Err(DnsWireError::CompressionLoop);
            }
            visited.push(pos);
            if visited.len() > 32 {
                return Err(DnsWireError::CompressionLoop);
            }
            if !jumped {
                next_after = pos + 2;
                jumped = true;
            }
            pos = target;
            continue;
        }
        if length & 0xC0 != 0 {
            return Err(DnsWireError::Malformed("reserved label type"));
        }
        let label_len = usize::from(length);
        if label_len == 0 {
            if !jumped {
                next_after = pos + 1;
            }
            break;
        }
        if pos + 1 + label_len > bytes.len() {
            return Err(DnsWireError::Malformed("label truncated"));
        }
        let label = &bytes[pos + 1..pos + 1 + label_len];
        if label
            .iter()
            .any(|byte| *byte < 0x21 || *byte == 0x7f || *byte == b'.')
        {
            return Err(DnsWireError::Malformed("label contains invalid bytes"));
        }
        let text = std::str::from_utf8(label)
            .map_err(|_| DnsWireError::Malformed("label is not utf-8"))?
            .to_ascii_lowercase();
        total_len += 1 + label_len;
        if total_len > 253 || labels.len() >= 128 {
            return Err(DnsWireError::Malformed("name too long"));
        }
        labels.push(text);
        pos += 1 + label_len;
    }
    Ok((labels.join("."), next_after))
}

fn walk_rr_section(
    bytes: &[u8],
    pos: &mut usize,
    count: u16,
    records: &mut usize,
) -> Result<(), DnsWireError> {
    for _ in 0..count {
        *records += 1;
        if *records > 1024 {
            return Err(DnsWireError::Malformed("too many resource records"));
        }
        let (_, next) = parse_name(bytes, *pos)?;
        *pos = next;
        if *pos + 10 > bytes.len() {
            return Err(DnsWireError::Malformed("record header truncated"));
        }
        let rtype = u16::from_be_bytes([bytes[*pos], bytes[*pos + 1]]);
        let rdlength = usize::from(u16::from_be_bytes([bytes[*pos + 8], bytes[*pos + 9]]));
        let rdata_start = *pos + 10;
        let rdata_end = rdata_start
            .checked_add(rdlength)
            .ok_or(DnsWireError::Malformed("rdata overflow"))?;
        if rdata_end > bytes.len() {
            return Err(DnsWireError::Malformed("rdata truncated"));
        }
        match rtype {
            1 if rdlength != 4 => return Err(DnsWireError::Malformed("invalid A rdata")),
            28 if rdlength != 16 => return Err(DnsWireError::Malformed("invalid AAAA rdata")),
            5 => {
                let (_, name_end) = parse_name(bytes, rdata_start)?;
                if name_end != rdata_end {
                    return Err(DnsWireError::Malformed("invalid CNAME rdata"));
                }
            }
            _ => {}
        }
        *pos = rdata_end;
    }
    Ok(())
}

pub fn validate_response(question: &DnsQuestion, response: &[u8]) -> Result<(), DnsWireError> {
    if response.len() < 12 {
        return Err(DnsWireError::TooShort);
    }
    if response.len() > MAX_DNS_MESSAGE {
        return Err(DnsWireError::Malformed("response too large"));
    }
    let id = u16::from_be_bytes([response[0], response[1]]);
    if id != question.id {
        return Err(DnsWireError::Malformed("response id mismatch"));
    }
    let flags = u16::from_be_bytes([response[2], response[3]]);
    if flags & 0x8000 == 0 {
        return Err(DnsWireError::Malformed("response missing QR"));
    }
    if ((flags >> 11) & 0x0f) != u16::from(question.opcode) {
        return Err(DnsWireError::Malformed("response opcode mismatch"));
    }
    let qdcount = u16::from_be_bytes([response[4], response[5]]);
    if qdcount != 1 {
        return Err(DnsWireError::Malformed("response question count mismatch"));
    }
    let (qname, mut pos) = parse_name(response, 12)?;
    if pos + 4 > response.len() {
        return Err(DnsWireError::Malformed("response question truncated"));
    }
    let qtype = u16::from_be_bytes([response[pos], response[pos + 1]]);
    let qclass = u16::from_be_bytes([response[pos + 2], response[pos + 3]]);
    pos += 4;
    if qname != question.qname || qtype != question.qtype || qclass != question.qclass {
        return Err(DnsWireError::Malformed("response question mismatch"));
    }
    let ancount = u16::from_be_bytes([response[6], response[7]]);
    let nscount = u16::from_be_bytes([response[8], response[9]]);
    let arcount = u16::from_be_bytes([response[10], response[11]]);
    let mut records = 0usize;
    walk_rr_section(response, &mut pos, ancount, &mut records)?;
    walk_rr_section(response, &mut pos, nscount, &mut records)?;
    walk_rr_section(response, &mut pos, arcount, &mut records)?;
    if pos != response.len() {
        return Err(DnsWireError::Malformed("trailing bytes after DNS response"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_name(name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for label in name.trim_end_matches('.').split('.') {
            out.push(label.len() as u8);
            out.extend_from_slice(label.as_bytes());
        }
        out.push(0);
        out
    }

    fn query(name: &str, qtype: u16) -> Vec<u8> {
        let mut msg = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        msg.extend(encode_name(name));
        msg.extend_from_slice(&qtype.to_be_bytes());
        msg.extend_from_slice(&1u16.to_be_bytes());
        msg
    }

    #[test]
    fn parses_standard_query_and_preserves_question_bytes() {
        let raw = query("Example.COM.", 1);
        let parsed = parse_query(&raw).unwrap();
        assert_eq!(parsed.id, 0x1234);
        assert_eq!(parsed.qname, "example.com");
        assert_eq!(parsed.qtype, 1);
        assert_eq!(parsed.qclass, 1);
        assert!(parsed.rd);
        assert!(!parsed.edns);
        assert_eq!(parsed.raw_question, raw[12..].to_vec());
    }

    #[test]
    fn edns_additional_count_is_detected_without_echoing_it() {
        let mut raw = query("example.com", 1);
        raw[11] = 1;
        let parsed = parse_query(&raw).unwrap();
        assert!(parsed.edns);
        assert_eq!(parsed.raw_question.len(), 17);
    }

    #[test]
    fn rejects_compression_pointer_loop_in_question() {
        // id/flags/counts, then a pointer to itself at offset 12.
        let raw = vec![
            0xca, 0xfe, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0, 0xc0, 0x0c, 0, 1, 0, 1,
        ];
        let error = parse_query(&raw).unwrap_err();
        assert_eq!(error.id, Some(0xcafe));
        assert_eq!(error.rcode, 1);
    }

    #[test]
    fn rejects_malformed_counters_and_truncated_question() {
        let mut no_question = query("example.com", 1);
        no_question[5] = 0;
        assert_eq!(parse_query(&no_question).unwrap_err().rcode, 1);
        let mut two_questions = query("example.com", 1);
        two_questions[5] = 2;
        assert!(parse_query(&two_questions).is_err());
        let truncated = query("example.com", 1);
        assert!(parse_query(&truncated[..truncated.len() - 2]).is_err());
        assert!(parse_query(&[0u8; 11]).is_err());
    }

    #[test]
    fn rejects_responses_and_unsupported_opcodes() {
        let mut response_flag = query("example.com", 1);
        response_flag[2] |= 0x80;
        assert!(parse_query(&response_flag).is_err());
        let mut update = query("example.com", 1);
        update[2] = 0x28; // opcode 5
        let error = parse_query(&update).unwrap_err();
        assert_eq!(error.rcode, 4);
    }

    #[test]
    fn builds_answers_with_question_id_and_flags() {
        let q = parse_query(&query("example.com", 1)).unwrap();
        let response = build_question_response(
            &q,
            0,
            &[DnsRecord::a(
                "example.com",
                "198.18.0.1".parse().unwrap(),
                60,
            )],
            false,
        );
        assert_eq!(&response[..2], &[0x12, 0x34]);
        assert_eq!(response[2] & 0x80, 0x80);
        assert_eq!(response[3] & 0x0f, 0);
        assert_eq!(&response[4..6], &[0, 1]);
        assert_eq!(&response[6..8], &[0, 1]);
        validate_response(&q, &response).unwrap();

        let nx = build_question_response(&q, 3, &[], false);
        assert_eq!(nx[3] & 0x0f, 3);
        assert_eq!(&nx[6..8], &[0, 0]);

        let refused = build_error_response(0x1234, true, 0, Some(&q.raw_question), 5, false);
        assert_eq!(refused[3] & 0x0f, 5);
        assert_eq!(&refused[4..6], &[0, 1]);
    }

    #[test]
    fn encodes_aaaa_cname_and_sets_tc_when_over_udp_limit() {
        let q = parse_query(&query("example.com", 1)).unwrap();
        let aaaa = build_question_response(
            &q,
            0,
            &[
                DnsRecord::cname("example.com", "edge.example.com", 60),
                DnsRecord::aaaa("edge.example.com", "fc00::1".parse().unwrap(), 60),
            ],
            false,
        );
        validate_response(&q, &aaaa).unwrap();
        assert_eq!(aaaa[7], 2);

        let mut answers = Vec::new();
        for index in 0..80u32 {
            answers.push(DnsRecord::a(
                "example.com",
                Ipv4Addr::new(198, 18, (index / 256) as u8, (index % 256) as u8),
                60,
            ));
        }
        let truncated = build_question_response(&q, 0, &answers, false);
        assert!(truncated[2] & 0x02 == 0x02, "TC must be set");
        assert!(truncated.len() <= 512);
        let tcp = build_question_response(&q, 0, &answers, true);
        assert!(tcp[2] & 0x02 == 0, "TCP carries the full answer set");
        assert!(tcp.len() > 512);
    }

    #[test]
    fn validate_response_rejects_spoofed_or_malformed_upstream_answers() {
        let q = parse_query(&query("example.com", 1)).unwrap();
        let good = build_question_response(&q, 0, &[], false);
        validate_response(&q, &good).unwrap();

        let mut wrong_id = good.clone();
        wrong_id[1] ^= 0xff;
        assert!(validate_response(&q, &wrong_id).is_err());

        let mut no_qr = good.clone();
        no_qr[2] &= 0x7f;
        assert!(validate_response(&q, &no_qr).is_err());

        let other_q = parse_query(&query("other.example", 1)).unwrap();
        assert!(validate_response(&other_q, &good).is_err());

        // Append an answer whose compressed name pointer points at itself.
        let mut looped = good.clone();
        looped[7] = 1; // ANCOUNT
        let ptr = 0xC000 | (looped.len() as u16);
        looped.extend_from_slice(&ptr.to_be_bytes());
        looped.extend_from_slice(&1u16.to_be_bytes());
        looped.extend_from_slice(&1u16.to_be_bytes());
        looped.extend_from_slice(&60u32.to_be_bytes());
        looped.extend_from_slice(&4u16.to_be_bytes());
        looped.extend_from_slice(&[1, 2, 3, 4]);
        assert!(validate_response(&q, &looped).is_err());
    }
}
