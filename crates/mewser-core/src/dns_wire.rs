use std::net::{Ipv4Addr, Ipv6Addr};

use crate::error::CoreError;

pub const TYPE_A: u16 = 1;
pub const TYPE_TXT: u16 = 16;
pub const TYPE_AAAA: u16 = 28;
pub const TYPE_OPT: u16 = 41;
pub const CLASS_IN: u16 = 1;
pub const EDNS0_UDP_SIZE: u16 = 1232;

pub const RCODE_NOERROR: u8 = 0;
pub const RCODE_NXDOMAIN: u8 = 3;
pub const RCODE_REFUSED: u8 = 5;

const HEADER_LEN: usize = 12;
const MAX_COMPRESSION_JUMPS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsAnswer {
    A(Ipv4Addr),
    Aaaa(Ipv6Addr),
    Txt(String),
    Other(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsResponse {
    pub id: u16,
    pub rcode: u8,
    pub answers: Vec<DnsAnswer>,
}

/// Encodes a standard RFC 1035 recursive DNS query, optionally appending an EDNS0 OPT record.
pub fn encode_query(
    id: u16,
    domain: &str,
    qtype: u16,
    edns_udp_size: Option<u16>,
) -> Result<Vec<u8>, CoreError> {
    let trimmed = domain.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        return Err(CoreError::InvalidUrl(format!(
            "invalid DNS query name: '{domain}'"
        )));
    }

    let arcount: u16 = u16::from(edns_udp_size.is_some());
    let mut buf = Vec::with_capacity(HEADER_LEN + trimmed.len() + 2 + 4 + 11);
    buf.extend_from_slice(&id.to_be_bytes());
    buf.extend_from_slice(&0x0100u16.to_be_bytes()); // RD=1
    buf.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
    buf.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT=0
    buf.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT=0
    buf.extend_from_slice(&arcount.to_be_bytes());

    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(CoreError::InvalidUrl(format!(
                "invalid DNS label '{label}' in '{domain}'"
            )));
        }
        buf.push(label.len() as u8);
        buf.extend_from_slice(label.as_bytes());
    }
    buf.push(0); // root terminator
    buf.extend_from_slice(&qtype.to_be_bytes());
    buf.extend_from_slice(&CLASS_IN.to_be_bytes());

    if let Some(udp_size) = edns_udp_size {
        // EDNS0 OPT pseudo-record (RFC 6891)
        buf.push(0); // NAME = root
        buf.extend_from_slice(&TYPE_OPT.to_be_bytes());
        buf.extend_from_slice(&udp_size.to_be_bytes()); // CLASS = requestor's UDP payload size
        buf.extend_from_slice(&0u32.to_be_bytes()); // TTL = ext-rcode, version, flags
        buf.extend_from_slice(&0u16.to_be_bytes()); // RDLENGTH = 0
    }

    Ok(buf)
}

/// Decodes an RFC 1035 DNS response packet with bounds checking and compression-loop guards.
pub fn decode_response(buf: &[u8]) -> Result<DnsResponse, CoreError> {
    if buf.len() < HEADER_LEN {
        return Err(CoreError::Tunnel("DNS response shorter than header".into()));
    }
    let id = u16::from_be_bytes([buf[0], buf[1]]);
    let flags = u16::from_be_bytes([buf[2], buf[3]]);
    if flags & 0x8000 == 0 {
        return Err(CoreError::Tunnel("DNS packet is not a response".into()));
    }
    let rcode = (flags & 0x000F) as u8;
    let qdcount = u16::from_be_bytes([buf[4], buf[5]]) as usize;
    let ancount = u16::from_be_bytes([buf[6], buf[7]]) as usize;

    let mut offset = HEADER_LEN;
    for _ in 0..qdcount {
        offset = skip_name(buf, offset)?;
        if offset + 4 > buf.len() {
            return Err(CoreError::Tunnel("truncated DNS question section".into()));
        }
        offset += 4; // QTYPE + QCLASS
    }

    let mut answers = Vec::with_capacity(ancount.min(32));
    for _ in 0..ancount {
        offset = skip_name(buf, offset)?;
        if offset + 10 > buf.len() {
            return Err(CoreError::Tunnel("truncated DNS answer header".into()));
        }
        let rtype = u16::from_be_bytes([buf[offset], buf[offset + 1]]);
        let rdlen = u16::from_be_bytes([buf[offset + 8], buf[offset + 9]]) as usize;
        offset += 10;
        if offset + rdlen > buf.len() {
            return Err(CoreError::Tunnel("truncated DNS answer rdata".into()));
        }
        let rdata = &buf[offset..offset + rdlen];
        offset += rdlen;

        let answer = match (rtype, rdata) {
            (TYPE_A, [a, b, c, d]) => DnsAnswer::A(Ipv4Addr::new(*a, *b, *c, *d)),
            (TYPE_AAAA, bytes) if bytes.len() == 16 => {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(bytes);
                DnsAnswer::Aaaa(Ipv6Addr::from(octets))
            }
            (TYPE_TXT, bytes) => DnsAnswer::Txt(decode_txt(bytes)),
            _ => DnsAnswer::Other(rtype),
        };
        answers.push(answer);
    }

    Ok(DnsResponse { id, rcode, answers })
}

fn skip_name(buf: &[u8], start: usize) -> Result<usize, CoreError> {
    let mut pos = start;
    let mut jumps = 0usize;
    loop {
        if pos >= buf.len() {
            return Err(CoreError::Tunnel("truncated DNS name".into()));
        }
        let len = buf[pos];
        if len == 0 {
            return Ok(pos + 1);
        }
        if len & 0xC0 == 0xC0 {
            if pos + 1 >= buf.len() {
                return Err(CoreError::Tunnel("truncated DNS pointer".into()));
            }
            // The caller continues right after the 2-byte pointer; only validate target briefly.
            let target = (((len & 0x3F) as usize) << 8) | buf[pos + 1] as usize;
            if target >= buf.len() {
                return Err(CoreError::Tunnel(
                    "DNS compression pointer out of bounds".into(),
                ));
            }
            validate_pointer_chain(buf, target, jumps + 1)?;
            return Ok(pos + 2);
        }
        if len & 0xC0 != 0 {
            return Err(CoreError::Tunnel("invalid DNS label prefix bits".into()));
        }
        let next = pos + 1 + (len as usize);
        if next > buf.len() {
            return Err(CoreError::Tunnel("DNS label exceeds packet length".into()));
        }
        pos = next;
        jumps += 1;
        if jumps > MAX_COMPRESSION_JUMPS * 8 {
            return Err(CoreError::Tunnel("DNS name too long".into()));
        }
    }
}

fn validate_pointer_chain(buf: &[u8], mut pos: usize, mut jumps: usize) -> Result<(), CoreError> {
    loop {
        if jumps > MAX_COMPRESSION_JUMPS {
            return Err(CoreError::Tunnel("DNS compression pointer loop".into()));
        }
        if pos >= buf.len() {
            return Err(CoreError::Tunnel("truncated DNS pointer target".into()));
        }
        let len = buf[pos];
        if len == 0 {
            return Ok(());
        }
        if len & 0xC0 == 0xC0 {
            if pos + 1 >= buf.len() {
                return Err(CoreError::Tunnel("truncated DNS pointer".into()));
            }
            pos = (((len & 0x3F) as usize) << 8) | buf[pos + 1] as usize;
            jumps += 1;
            continue;
        }
        if len & 0xC0 != 0 {
            return Err(CoreError::Tunnel("invalid DNS label prefix bits".into()));
        }
        pos = pos + 1 + (len as usize);
    }
}

fn decode_txt(rdata: &[u8]) -> String {
    let mut out = String::new();
    let mut pos = 0;
    while pos < rdata.len() {
        let len = rdata[pos] as usize;
        pos += 1;
        if pos + len > rdata.len() {
            break;
        }
        out.push_str(&String::from_utf8_lossy(&rdata[pos..pos + len]));
        pos += len;
    }
    out
}
