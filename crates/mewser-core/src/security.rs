use std::net::{IpAddr, Ipv4Addr};

use url::{Host, Url};

use crate::error::CoreError;

const BLOCKED_HOSTS: &[&str] = &["localhost", "metadata.google.internal"];

pub fn validate_target_url(raw: &str) -> Result<Url, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidUrl("URL is empty".into()));
    }

    let url = Url::parse(trimmed).map_err(|_| CoreError::InvalidUrl("malformed URL".into()))?;
    match url.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(CoreError::InvalidUrl(format!(
                "unsupported scheme '{scheme}'"
            )));
        }
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err(CoreError::InvalidUrl(
            "embedded credentials are not allowed".into(),
        ));
    }

    match url.host() {
        Some(Host::Domain(domain)) => {
            let normalized = domain.trim_end_matches('.').to_ascii_lowercase();
            if normalized.is_empty() {
                return Err(CoreError::InvalidUrl("missing host".into()));
            }
            if BLOCKED_HOSTS.contains(&normalized.as_str()) || normalized.ends_with(".localhost") {
                return Err(CoreError::SsrfBlocked(format!(
                    "blocked host '{normalized}'"
                )));
            }
        }
        Some(Host::Ipv4(ip)) => {
            if is_restricted_ip(IpAddr::V4(ip)) {
                return Err(CoreError::SsrfBlocked(format!("blocked IP '{ip}'")));
            }
        }
        Some(Host::Ipv6(ip)) => {
            if is_restricted_ip(IpAddr::V6(ip)) {
                return Err(CoreError::SsrfBlocked(format!("blocked IP '{ip}'")));
            }
        }
        None => return Err(CoreError::InvalidUrl("missing host".into())),
    }

    Ok(url)
}

pub fn is_restricted_ip(ip: IpAddr) -> bool {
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

pub fn sanitize_url_for_log(raw: &str) -> String {
    let Ok(mut url) = Url::parse(raw) else {
        return "<invalid-url>".into();
    };
    let had_query = url.query().is_some();
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    let mut sanitized = url.to_string();
    if had_query {
        sanitized.push_str("?[REDACTED]");
    }
    sanitized
}

pub fn redact_secrets(line: &str, secrets: &[String]) -> String {
    let mut redacted = line.to_string();
    for secret in secrets {
        if !secret.is_empty() && redacted.contains(secret.as_str()) {
            redacted = redacted.replace(secret.as_str(), "[REDACTED]");
        }
    }
    redacted
}
