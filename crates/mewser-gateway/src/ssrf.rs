use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use mewser_proto::{ApiError, ErrorCode};
use url::{Host, Url};

pub async fn validate_url_and_resolve(
    raw_url: &str,
    allow_loopback: bool,
) -> Result<(Url, Vec<SocketAddr>), ApiError> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(invalid_url("URL is empty"));
    }

    let url = Url::parse(trimmed).map_err(|_| invalid_url("malformed URL"))?;
    match url.scheme() {
        "http" | "https" => {}
        scheme => return Err(invalid_url(&format!("unsupported scheme '{scheme}'"))),
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid_url("embedded credentials are not allowed"));
    }

    let port = url
        .port_or_known_default()
        .ok_or_else(|| invalid_url("missing port"))?;

    let addrs = match url.host() {
        Some(Host::Domain(domain)) => {
            let normalized = domain.trim_end_matches('.').to_ascii_lowercase();
            if normalized.is_empty() {
                return Err(invalid_url("missing host"));
            }
            if normalized == "metadata.google.internal" {
                return Err(ssrf_blocked(&format!("blocked host '{normalized}'")));
            }
            if !allow_loopback && (normalized == "localhost" || normalized.ends_with(".localhost"))
            {
                return Err(ssrf_blocked(&format!("blocked host '{normalized}'")));
            }
            let resolved: Vec<SocketAddr> = tokio::net::lookup_host((normalized.as_str(), port))
                .await
                .map_err(|e| ApiError {
                    code: ErrorCode::UpstreamFailed,
                    message: format!("DNS lookup failed: {e}"),
                })?
                .collect();
            if resolved.is_empty() {
                return Err(ApiError {
                    code: ErrorCode::UpstreamFailed,
                    message: "DNS lookup returned no addresses".into(),
                });
            }
            resolved
        }
        Some(Host::Ipv4(ip)) => vec![SocketAddr::new(IpAddr::V4(ip), port)],
        Some(Host::Ipv6(ip)) => vec![SocketAddr::new(IpAddr::V6(ip), port)],
        None => return Err(invalid_url("missing host")),
    };

    for addr in &addrs {
        if is_restricted_ip(addr.ip(), allow_loopback) {
            return Err(ssrf_blocked(&format!("blocked IP '{}'", addr.ip())));
        }
    }

    Ok((url, addrs))
}

pub fn is_restricted_ip(ip: IpAddr, allow_loopback: bool) -> bool {
    if allow_loopback && ip.is_loopback() {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => is_restricted_v4(v4),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6.to_ipv4_mapped().is_some()
        }
    }
}

fn is_restricted_v4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    let is_this_network = octets[0] == 0;
    let is_cgnat = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64;
    ip.is_loopback()
        || ip.is_unspecified()
        || is_this_network
        || ip.is_broadcast()
        || ip.is_private()
        || is_cgnat
        || ip.is_link_local()
        || ip.is_multicast()
}

fn invalid_url(message: &str) -> ApiError {
    ApiError {
        code: ErrorCode::InvalidUrl,
        message: message.to_string(),
    }
}

fn ssrf_blocked(message: &str) -> ApiError {
    ApiError {
        code: ErrorCode::SsrfBlocked,
        message: message.to_string(),
    }
}
