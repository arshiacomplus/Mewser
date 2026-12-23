use std::collections::HashSet;
use std::hash::{BuildHasher, Hasher};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;

use crate::dns_wire::{
    decode_response, encode_query, DnsAnswer, EDNS0_UDP_SIZE, RCODE_REFUSED, TYPE_A, TYPE_TXT,
};

pub const DEFAULT_MAX_ENDPOINTS: usize = 512;
pub const DEFAULT_TIMEOUT_MS: u64 = 1500;
pub const DEFAULT_CONCURRENCY: usize = 24;
pub const MIN_CONCURRENCY: usize = 1;
pub const MAX_CONCURRENCY: usize = 64;
pub const DEFAULT_PROBES: usize = 3;

static PROBE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedResolvers {
    pub endpoints: Vec<SocketAddr>,
    pub truncated: usize,
    pub invalid_lines: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolverStatus {
    Healthy,
    Hijacked,
    TunnelFailed,
    Refused,
    Timeout,
    Error,
}

impl ResolverStatus {
    fn rank(self) -> u8 {
        match self {
            Self::Healthy => 0,
            Self::TunnelFailed => 1,
            Self::Hijacked => 2,
            Self::Refused => 3,
            Self::Timeout => 4,
            Self::Error => 5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolverResult {
    pub endpoint: String,
    pub status: ResolverStatus,
    pub avg_rtt_ms: Option<f64>,
    pub loss_percent: f64,
    pub hijacked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spoofed_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub tunnel_domain: Option<String>,
    pub timeout: Duration,
    pub concurrency: usize,
    pub probes: usize,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            tunnel_domain: None,
            timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
            concurrency: DEFAULT_CONCURRENCY,
            probes: DEFAULT_PROBES,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScanCancelToken {
    tx: watch::Sender<bool>,
    rx: watch::Receiver<bool>,
}

impl Default for ScanCancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl ScanCancelToken {
    pub fn new() -> Self {
        let (tx, rx) = watch::channel(false);
        Self { tx, rx }
    }

    pub fn cancel(&self) {
        let _ = self.tx.send(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.rx.borrow()
    }

    pub async fn cancelled(&mut self) {
        while !*self.rx.borrow() {
            if self.rx.changed().await.is_err() {
                return;
            }
        }
    }
}

/// Parses comments, bare IPs, `IP:PORT`, IPv6 literals, `[IPv6]:PORT`, and IPv4 CIDR ranges.
pub fn parse_resolver_list(raw: &str, max_endpoints: usize) -> ParsedResolvers {
    let mut endpoints = Vec::new();
    let mut seen = HashSet::new();
    let mut truncated = 0usize;
    let mut invalid_lines = 0usize;

    for line in raw.lines() {
        let without_comment = line.split('#').next().unwrap_or("").trim();
        if without_comment.is_empty() {
            continue;
        }
        for token in without_comment
            .split(|c: char| c == ',' || c.is_ascii_whitespace())
            .filter(|t| !t.is_empty())
        {
            if let Some((start, count, port)) = parse_ipv4_cidr(token) {
                for offset in 0..count {
                    if endpoints.len() >= max_endpoints {
                        let rem = count - offset;
                        truncated = truncated.saturating_add(rem.min(usize::MAX as u64) as usize);
                        break;
                    }
                    let ip_u32 = start.saturating_add(offset.min(u32::MAX as u64) as u32);
                    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip_u32)), port);
                    if seen.insert(addr) {
                        endpoints.push(addr);
                    }
                }
                continue;
            }

            match parse_single_endpoint(token) {
                Some(addr) => {
                    if seen.insert(addr) {
                        if endpoints.len() >= max_endpoints {
                            truncated = truncated.saturating_add(1);
                        } else {
                            endpoints.push(addr);
                        }
                    }
                }
                None => invalid_lines += 1,
            }
        }
    }

    ParsedResolvers {
        endpoints,
        truncated,
        invalid_lines,
    }
}

fn parse_single_endpoint(token: &str) -> Option<SocketAddr> {
    if let Ok(addr) = token.parse::<SocketAddr>() {
        return Some(addr);
    }
    if let Ok(ip) = token.parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, 53));
    }
    None
}

/// Returns `(first_host_u32, host_count, port)` for an IPv4 CIDR token like `1.1.1.0/24:5300`.
fn parse_ipv4_cidr(token: &str) -> Option<(u32, u64, u16)> {
    let (ip_part, rest) = token.split_once('/')?;
    let (prefix_str, port) = match rest.split_once(':') {
        Some((p, port_str)) => (p, port_str.parse::<u16>().ok()?),
        None => (rest, 53),
    };
    let ip: Ipv4Addr = ip_part.parse().ok()?;
    let prefix: u32 = prefix_str.parse().ok()?;
    if prefix > 32 {
        return None;
    }
    let mask = if prefix == 0 {
        0u32
    } else {
        u32::MAX << (32 - prefix)
    };
    let network = u32::from(ip) & mask;
    let total = 1u64 << (32 - prefix);
    if prefix <= 30 && total >= 2 {
        Some((network.saturating_add(1), total - 2, port))
    } else {
        Some((network, total, port))
    }
}

pub fn rank_results(results: &mut [ResolverResult]) {
    results.sort_by(|a, b| {
        a.status
            .rank()
            .cmp(&b.status.rank())
            .then_with(|| a.loss_percent.total_cmp(&b.loss_percent))
            .then_with(|| {
                a.avg_rtt_ms
                    .unwrap_or(f64::MAX)
                    .total_cmp(&b.avg_rtt_ms.unwrap_or(f64::MAX))
            })
            .then_with(|| a.endpoint.cmp(&b.endpoint))
    });
}

pub async fn scan_resolvers<F>(
    endpoints: Vec<SocketAddr>,
    opts: ScanOptions,
    cancel: ScanCancelToken,
    on_result: F,
) -> Vec<ResolverResult>
where
    F: Fn(&ResolverResult) + Send + Sync + 'static,
{
    let concurrency = opts.concurrency.clamp(MIN_CONCURRENCY, MAX_CONCURRENCY);
    let probes = opts.probes.clamp(1, 5);
    let tunnel_domain = opts
        .tunnel_domain
        .as_deref()
        .map(|d| d.trim().trim_end_matches('.').to_string())
        .filter(|d| !d.is_empty());
    let timeout = if opts.timeout.is_zero() {
        Duration::from_millis(DEFAULT_TIMEOUT_MS)
    } else {
        opts.timeout
    };

    let sem = Arc::new(Semaphore::new(concurrency));
    let on_result = Arc::new(on_result);
    let mut set = JoinSet::new();

    for endpoint in endpoints {
        if cancel.is_cancelled() {
            break;
        }
        let sem = Arc::clone(&sem);
        let cancel_task = cancel.clone();
        let td = tunnel_domain.clone();
        set.spawn(async move {
            let Ok(_permit) = sem.acquire_owned().await else {
                return None;
            };
            if cancel_task.is_cancelled() {
                return None;
            }
            probe_resolver(endpoint, td.as_deref(), timeout, probes, cancel_task).await
        });
    }

    let mut results = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok(Some(res)) = joined {
            on_result(&res);
            results.push(res);
        }
    }
    rank_results(&mut results);
    results
}

async fn probe_resolver(
    endpoint: SocketAddr,
    tunnel_domain: Option<&str>,
    timeout: Duration,
    probes: usize,
    mut cancel: ScanCancelToken,
) -> Option<ResolverResult> {
    let bind_addr = if endpoint.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = match UdpSocket::bind(bind_addr).await {
        Ok(s) => s,
        Err(err) => {
            return Some(ResolverResult {
                endpoint: endpoint.to_string(),
                status: ResolverStatus::Error,
                avg_rtt_ms: None,
                loss_percent: 100.0,
                hijacked: false,
                spoofed_ip: None,
                tunnel_ok: None,
                detail: Some(format!("bind failed: {err}")),
            });
        }
    };
    if let Err(err) = socket.connect(endpoint).await {
        return Some(ResolverResult {
            endpoint: endpoint.to_string(),
            status: ResolverStatus::Error,
            avg_rtt_ms: None,
            loss_percent: 100.0,
            hijacked: false,
            spoofed_ip: None,
            tunnel_ok: None,
            detail: Some(format!("connect failed: {err}")),
        });
    }

    let mut rtts_ms = Vec::with_capacity(probes);
    let mut refused_count = 0usize;
    let mut socket_errors = 0usize;
    let mut last_err: Option<String> = None;
    let mut hijacked = false;
    let mut spoofed_ip: Option<String> = None;

    for _ in 0..probes {
        if cancel.is_cancelled() {
            return None;
        }
        let qname = format!("{}.invalid.", random_hex_label());
        match send_dns_probe(&socket, &qname, TYPE_A, timeout, &mut cancel).await {
            ProbeOutcome::Cancelled => return None,
            ProbeOutcome::Timeout => {}
            ProbeOutcome::IoError(e) => {
                socket_errors += 1;
                last_err = Some(e);
            }
            ProbeOutcome::Reply(resp, rtt) => {
                rtts_ms.push(rtt.as_secs_f64() * 1000.0);
                if resp.rcode == RCODE_REFUSED {
                    refused_count += 1;
                }
                if !hijacked {
                    for ans in &resp.answers {
                        match ans {
                            DnsAnswer::A(ip) => {
                                hijacked = true;
                                spoofed_ip = Some(ip.to_string());
                                break;
                            }
                            DnsAnswer::Aaaa(ip) => {
                                hijacked = true;
                                spoofed_ip = Some(ip.to_string());
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    let received = rtts_ms.len();
    let loss_percent = (((probes - received) as f64 / probes as f64) * 1000.0).round() / 10.0;
    let avg_rtt_ms = if received > 0 {
        let sum: f64 = rtts_ms.iter().sum();
        Some(((sum / received as f64) * 10.0).round() / 10.0)
    } else {
        None
    };

    if received == 0 {
        let (status, detail) = if socket_errors == probes {
            (ResolverStatus::Error, last_err)
        } else {
            (ResolverStatus::Timeout, Some("no UDP reply".into()))
        };
        return Some(ResolverResult {
            endpoint: endpoint.to_string(),
            status,
            avg_rtt_ms: None,
            loss_percent: 100.0,
            hijacked: false,
            spoofed_ip: None,
            tunnel_ok: None,
            detail,
        });
    }

    if hijacked {
        return Some(ResolverResult {
            endpoint: endpoint.to_string(),
            status: ResolverStatus::Hijacked,
            avg_rtt_ms,
            loss_percent,
            hijacked: true,
            spoofed_ip,
            tunnel_ok: None,
            detail: Some("returned IP for nonexistent .invalid. domain".into()),
        });
    }

    if refused_count == received {
        return Some(ResolverResult {
            endpoint: endpoint.to_string(),
            status: ResolverStatus::Refused,
            avg_rtt_ms,
            loss_percent,
            hijacked: false,
            spoofed_ip: None,
            tunnel_ok: None,
            detail: Some("query refused".into()),
        });
    }

    let mut tunnel_ok = None;
    let mut status = ResolverStatus::Healthy;
    let mut detail = None;
    if let Some(domain) = tunnel_domain {
        let qname = format!("{}.{domain}.", random_hex_label());
        match send_dns_probe(&socket, &qname, TYPE_TXT, timeout, &mut cancel).await {
            ProbeOutcome::Cancelled => return None,
            ProbeOutcome::Reply(resp, _) if resp.rcode != RCODE_REFUSED => {
                tunnel_ok = Some(true);
            }
            ProbeOutcome::Reply(_, _) => {
                tunnel_ok = Some(false);
                status = ResolverStatus::TunnelFailed;
                detail = Some("REFUSED for tunnel domain".into());
            }
            ProbeOutcome::Timeout => {
                tunnel_ok = Some(false);
                status = ResolverStatus::TunnelFailed;
                detail = Some("timeout for tunnel domain".into());
            }
            ProbeOutcome::IoError(e) => {
                tunnel_ok = Some(false);
                status = ResolverStatus::TunnelFailed;
                detail = Some(e);
            }
        }
    }

    Some(ResolverResult {
        endpoint: endpoint.to_string(),
        status,
        avg_rtt_ms,
        loss_percent,
        hijacked: false,
        spoofed_ip: None,
        tunnel_ok,
        detail,
    })
}

enum ProbeOutcome {
    Reply(crate::dns_wire::DnsResponse, Duration),
    Timeout,
    IoError(String),
    Cancelled,
}

async fn send_dns_probe(
    socket: &UdpSocket,
    domain: &str,
    qtype: u16,
    timeout: Duration,
    cancel: &mut ScanCancelToken,
) -> ProbeOutcome {
    let id = next_query_id();
    let packet = match encode_query(id, domain, qtype, Some(EDNS0_UDP_SIZE)) {
        Ok(p) => p,
        Err(e) => return ProbeOutcome::IoError(e.to_string()),
    };
    let started = Instant::now();
    if let Err(err) = socket.send(&packet).await {
        return ProbeOutcome::IoError(err.to_string());
    }

    let mut buf = [0u8; 2048];
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);

    loop {
        tokio::select! {
            _ = cancel.cancelled() => return ProbeOutcome::Cancelled,
            _ = &mut deadline => return ProbeOutcome::Timeout,
            res = socket.recv(&mut buf) => {
                match res {
                    Ok(n) => {
                        if let Ok(resp) = decode_response(&buf[..n]) {
                            if resp.id == id {
                                return ProbeOutcome::Reply(resp, started.elapsed());
                            }
                        }
                    }
                    Err(err) => return ProbeOutcome::IoError(err.to_string()),
                }
            }
        }
    }
}

fn next_query_id() -> u16 {
    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(seq);
    (h.finish() & 0xFFFF) as u16
}

fn random_hex_label() -> String {
    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(seq);
    h.write_u64(nanos);
    format!("m{:08x}", (h.finish() & 0xFFFF_FFFF) as u32)
}
