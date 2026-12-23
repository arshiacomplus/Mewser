use std::sync::atomic::{AtomicU64, Ordering};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::config::{ConnectionBackend, Profile};
use crate::error::CoreError;
use crate::gateway_client::{normalize_gateway_url, validate_proxy_url};

pub const SHARE_URI_PREFIX: &str = "mewser://v1/";
const MAX_URI_LEN: usize = 16 * 1024;
static IMPORT_ID_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareProfilePayload {
    pub name: String,
    pub backend: ConnectionBackend,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_auth_token: Option<String>,
}

pub fn encode_profile_uri(profile: &Profile) -> Result<String, CoreError> {
    let payload = ShareProfilePayload {
        name: profile.name.clone(),
        backend: profile.backend.clone(),
        gateway_auth_token: profile
            .gateway_auth_token
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .map(str::to_string),
    };
    let json = serde_json::to_vec(&payload)
        .map_err(|e| CoreError::Config(format!("failed to serialize share URI: {e}")))?;
    let encoded = URL_SAFE_NO_PAD.encode(json);
    Ok(format!("{SHARE_URI_PREFIX}{encoded}"))
}

pub fn decode_profile_uri(raw: &str) -> Result<Profile, CoreError> {
    let trimmed = raw.trim();
    if trimmed.len() > MAX_URI_LEN {
        return Err(CoreError::Config("mewser:// URI exceeds max length".into()));
    }
    let Some(b64) = trimmed.strip_prefix(SHARE_URI_PREFIX) else {
        return Err(CoreError::Config("URI must start with mewser://v1/".into()));
    };
    if b64.is_empty() {
        return Err(CoreError::Config("mewser:// URI payload is empty".into()));
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(b64)
        .map_err(|_| CoreError::Config("invalid base64url payload in mewser:// URI".into()))?;
    let mut payload: ShareProfilePayload = serde_json::from_slice(&bytes)
        .map_err(|_| CoreError::Config("invalid JSON payload in mewser:// URI".into()))?;

    let name = payload.name.trim();
    if name.is_empty() {
        payload.name = "Imported".into();
    } else {
        payload.name = name.to_string();
    }

    match &mut payload.backend {
        ConnectionBackend::MasterDns {
            domain,
            encryption_method,
            ..
        } => {
            if domain.trim().is_empty() {
                return Err(CoreError::Config(
                    "MasterDNS profile in URI is missing domain".into(),
                ));
            }
            if *encryption_method > 5 {
                return Err(CoreError::Config(
                    "MasterDNS encryption_method must be 0..=5".into(),
                ));
            }
            *domain = domain.trim().to_string();
        }
        ConnectionBackend::CustomProxy {
            proxy_url,
            gateway_endpoint,
        } => {
            let parsed_proxy = validate_proxy_url(proxy_url)?;
            *proxy_url = parsed_proxy.into();
            *gateway_endpoint = normalize_gateway_url(gateway_endpoint)?;
        }
        ConnectionBackend::Direct { gateway_endpoint } => {
            *gateway_endpoint = normalize_gateway_url(gateway_endpoint)?;
        }
    }

    let id = generate_profile_id(&payload.name);
    Ok(Profile {
        id,
        name: payload.name,
        backend: payload.backend,
        gateway_auth_token: payload
            .gateway_auth_token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty()),
    })
}

pub fn generate_profile_id(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(20)
        .collect();
    let prefix = if slug.is_empty() {
        "profile"
    } else {
        slug.as_str()
    };
    let seq = IMPORT_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{}-{seq}", std::process::id())
}
