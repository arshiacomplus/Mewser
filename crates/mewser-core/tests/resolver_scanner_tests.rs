use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mewser_core::dns_wire::{
    decode_response, encode_query, DnsAnswer, EDNS0_UDP_SIZE, RCODE_NOERROR, RCODE_NXDOMAIN,
    RCODE_REFUSED, TYPE_A, TYPE_AAAA, TYPE_OPT, TYPE_TXT,
};
use mewser_core::{
    parse_resolver_list, scan_resolvers, ResolverStatus, ScanCancelToken, ScanOptions,
};
use tokio::net::UdpSocket;

/// Builds a minimal RFC 1035 DNS response echoing the query's header ID and question section.
fn build_mock_reply(query: &[u8], rcode: u8, answer: Option<(u16, Vec<u8>)>) -> Vec<u8> {
    let mut resp = Vec::new();
    // Copy ID
    resp.extend_from_slice(&query[0..2]);
    // Flags: QR=1, RD=1, RA=1 | rcode
    let flags = 0x8180u16 | (rcode as u16 & 0x000F);
    resp.extend_from_slice(&flags.to_be_bytes());
    // QDCOUNT = 1
    resp.extend_from_slice(&1u16.to_be_bytes());
    // ANCOUNT
    let ancount = u16::from(answer.is_some());
    resp.extend_from_slice(&ancount.to_be_bytes());
    // NSCOUNT, ARCOUNT
    resp.extend_from_slice(&0u16.to_be_bytes());
    resp.extend_from_slice(&0u16.to_be_bytes());

    // Find end of question QNAME
    let mut pos = 12;
    while pos < query.len() && query[pos] != 0 {
        pos += 1 + (query[pos] as usize);
    }
    let qend = (pos + 1 + 4).min(query.len());
    resp.extend_from_slice(&query[12..qend]);

    if let Some((rtype, rdata)) = answer {
        // Name compression pointer to offset 12 (the question QNAME)
        resp.extend_from_slice(&[0xC0, 0x0C]);
        resp.extend_from_slice(&rtype.to_be_bytes());
        resp.extend_from_slice(&1u16.to_be_bytes()); // CLASS IN
        resp.extend_from_slice(&60u32.to_be_bytes()); // TTL
        resp.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        resp.extend_from_slice(&rdata);
    }
    resp
}

fn read_qname(packet: &[u8]) -> String {
    let mut labels = Vec::new();
    let mut pos = 12;
    while pos < packet.len() {
        let len = packet[pos] as usize;
        if len == 0 {
            break;
        }
        pos += 1;
        if pos + len > packet.len() {
            break;
        }
        labels.push(String::from_utf8_lossy(&packet[pos..pos + len]).to_string());
        pos += len;
    }
    labels.join(".")
}

async fn spawn_mock_dns<F>(handler: F) -> SocketAddr
where
    F: Fn(&[u8]) -> Option<Vec<u8>> + Send + Sync + 'static,
{
    let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("bind mock dns"));
    let addr = sock.local_addr().expect("mock addr");
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        while let Ok((n, peer)) = sock.recv_from(&mut buf).await {
            if let Some(reply) = handler(&buf[..n]) {
                let _ = sock.send_to(&reply, peer).await;
            }
        }
    });
    addr
}

#[test]
fn dns_wire_encode_and_decode_round_trip() {
    let pkt = encode_query(0x1234, "abc.example.org.", TYPE_TXT, Some(EDNS0_UDP_SIZE))
        .expect("encode with edns");
    assert_eq!(&pkt[0..2], &[0x12, 0x34]);
    // ARCOUNT = 1 for EDNS0 OPT
    assert_eq!(u16::from_be_bytes([pkt[10], pkt[11]]), 1);
    let tail = &pkt[pkt.len() - 11..];
    assert_eq!(tail[0], 0); // root
    assert_eq!(u16::from_be_bytes([tail[1], tail[2]]), TYPE_OPT);
    assert_eq!(u16::from_be_bytes([tail[3], tail[4]]), EDNS0_UDP_SIZE);

    assert!(encode_query(1, "", TYPE_A, None).is_err());
    assert!(encode_query(1, "a..b", TYPE_A, None).is_err());

    // Decode A, AAAA, TXT responses using compression pointers
    let q_a = encode_query(0x42, "bad.invalid.", TYPE_A, None).expect("q_a");
    let r_a = build_mock_reply(&q_a, RCODE_NOERROR, Some((TYPE_A, vec![10, 20, 30, 40])));
    let decoded = decode_response(&r_a).expect("decode a");
    assert_eq!(decoded.id, 0x42);
    assert_eq!(decoded.rcode, RCODE_NOERROR);
    assert_eq!(
        decoded.answers,
        vec![DnsAnswer::A(Ipv4Addr::new(10, 20, 30, 40))]
    );

    let r_aaaa = build_mock_reply(
        &q_a,
        RCODE_NOERROR,
        Some((TYPE_AAAA, Ipv6Addr::LOCALHOST.octets().to_vec())),
    );
    let decoded = decode_response(&r_aaaa).expect("decode aaaa");
    assert_eq!(decoded.answers, vec![DnsAnswer::Aaaa(Ipv6Addr::LOCALHOST)]);

    let mut txt_rdata = vec![5u8];
    txt_rdata.extend_from_slice(b"hello");
    let r_txt = build_mock_reply(&pkt, RCODE_NOERROR, Some((TYPE_TXT, txt_rdata)));
    let decoded = decode_response(&r_txt).expect("decode txt");
    assert_eq!(decoded.answers, vec![DnsAnswer::Txt("hello".into())]);

    // Truncated packet & compression pointer loop are rejected cleanly
    assert!(decode_response(&[0u8; 5]).is_err());
    let mut loop_pkt = build_mock_reply(&q_a, RCODE_NOERROR, Some((TYPE_A, vec![1, 2, 3, 4])));
    // Point answer name back to itself (offset of answer name is right after question)
    let ans_offset = loop_pkt.len() - 16;
    loop_pkt[ans_offset] = 0xC0;
    loop_pkt[ans_offset + 1] = ans_offset as u8;
    assert!(decode_response(&loop_pkt).is_err());
}

#[test]
fn parses_comments_ipv6_cidr_dedups_and_caps() {
    let raw = r#"
        # primary resolvers
        1.1.1.1
        1.1.1.1:53 # duplicate
        8.8.8.8:5353, 2606:4700:4700::1111
        [2001:4860:4860::8888]:5353
        192.168.10.0/30:5300
        invalid-token
    "#;
    let parsed = parse_resolver_list(raw, 512);
    assert_eq!(parsed.truncated, 0);
    assert_eq!(parsed.invalid_lines, 1);
    assert_eq!(
        parsed.endpoints,
        vec![
            "1.1.1.1:53".parse().unwrap(),
            "8.8.8.8:5353".parse().unwrap(),
            "[2606:4700:4700::1111]:53".parse().unwrap(),
            "[2001:4860:4860::8888]:5353".parse().unwrap(),
            "192.168.10.1:5300".parse().unwrap(),
            "192.168.10.2:5300".parse().unwrap(),
        ]
    );

    // Cap enforcement & huge CIDR safety
    let capped = parse_resolver_list("10.0.0.0/24", 10);
    assert_eq!(capped.endpoints.len(), 10);
    assert_eq!(capped.truncated, 244);

    let huge = parse_resolver_list("10.0.0.0/8", 16);
    assert_eq!(huge.endpoints.len(), 16);
    assert!(huge.truncated > 16_000_000);
}

#[tokio::test]
async fn classifies_ranks_and_supports_cancellation() {
    let healthy_fast = spawn_mock_dns(|q| {
        let name = read_qname(q);
        if name.ends_with(".invalid") {
            Some(build_mock_reply(q, RCODE_NXDOMAIN, None))
        } else {
            let mut txt = vec![2u8];
            txt.extend_from_slice(b"ok");
            Some(build_mock_reply(q, RCODE_NOERROR, Some((TYPE_TXT, txt))))
        }
    })
    .await;

    let healthy_slow = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("bind slow"));
    let healthy_slow_addr = healthy_slow.local_addr().expect("slow addr");
    tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        while let Ok((n, peer)) = healthy_slow.recv_from(&mut buf).await {
            let pkt = buf[..n].to_vec();
            let sock = Arc::clone(&healthy_slow);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(35)).await;
                let name = read_qname(&pkt);
                let reply = if name.ends_with(".invalid") {
                    build_mock_reply(&pkt, RCODE_NXDOMAIN, None)
                } else {
                    build_mock_reply(&pkt, RCODE_NOERROR, None)
                };
                let _ = sock.send_to(&reply, peer).await;
            });
        }
    });

    let hijacked = spawn_mock_dns(|q| {
        Some(build_mock_reply(
            q,
            RCODE_NOERROR,
            Some((TYPE_A, vec![10, 10, 10, 10])),
        ))
    })
    .await;

    let refused = spawn_mock_dns(|q| Some(build_mock_reply(q, RCODE_REFUSED, None))).await;

    let tunnel_fail = spawn_mock_dns(|q| {
        let name = read_qname(q);
        if name.ends_with(".invalid") {
            Some(build_mock_reply(q, RCODE_NXDOMAIN, None))
        } else {
            Some(build_mock_reply(q, RCODE_REFUSED, None))
        }
    })
    .await;

    let silent = spawn_mock_dns(|_| None).await;

    let seen = Arc::new(AtomicUsize::new(0));
    let seen_cb = Arc::clone(&seen);
    let results = scan_resolvers(
        vec![
            silent,
            refused,
            hijacked,
            tunnel_fail,
            healthy_slow_addr,
            healthy_fast,
        ],
        ScanOptions {
            tunnel_domain: Some("t.example.org".into()),
            timeout: Duration::from_millis(120),
            concurrency: 6,
            probes: 2,
        },
        ScanCancelToken::new(),
        move |_| {
            seen_cb.fetch_add(1, Ordering::Relaxed);
        },
    )
    .await;

    assert_eq!(seen.load(Ordering::Relaxed), 6);
    assert_eq!(results.len(), 6);
    // Ranking order: Healthy (fastest first), TunnelFailed, Hijacked, Refused, Timeout
    assert_eq!(results[0].endpoint, healthy_fast.to_string());
    assert_eq!(results[0].status, ResolverStatus::Healthy);
    assert_eq!(results[0].tunnel_ok, Some(true));
    assert_eq!(results[0].loss_percent, 0.0);

    assert_eq!(results[1].endpoint, healthy_slow_addr.to_string());
    assert_eq!(results[1].status, ResolverStatus::Healthy);
    assert!(results[1].avg_rtt_ms.unwrap() > results[0].avg_rtt_ms.unwrap());

    assert_eq!(results[2].endpoint, tunnel_fail.to_string());
    assert_eq!(results[2].status, ResolverStatus::TunnelFailed);
    assert_eq!(results[2].tunnel_ok, Some(false));

    assert_eq!(results[3].endpoint, hijacked.to_string());
    assert_eq!(results[3].status, ResolverStatus::Hijacked);
    assert!(results[3].hijacked);
    assert_eq!(results[3].spoofed_ip.as_deref(), Some("10.10.10.10"));

    assert_eq!(results[4].endpoint, refused.to_string());
    assert_eq!(results[4].status, ResolverStatus::Refused);

    assert_eq!(results[5].endpoint, silent.to_string());
    assert_eq!(results[5].status, ResolverStatus::Timeout);
    assert_eq!(results[5].loss_percent, 100.0);

    // Cancellation stops long timeout probes immediately
    let cancel = ScanCancelToken::new();
    let cancel_trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        cancel_trigger.cancel();
    });
    let started = Instant::now();
    let cancelled_results = scan_resolvers(
        vec![silent],
        ScanOptions {
            tunnel_domain: None,
            timeout: Duration::from_secs(5),
            concurrency: 2,
            probes: 3,
        },
        cancel,
        |_| {},
    )
    .await;
    assert!(cancelled_results.is_empty());
    assert!(started.elapsed() < Duration::from_secs(2));
}
