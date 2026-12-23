use std::sync::{Arc, Mutex};

use axum::extract::{Query, Request, State};
use axum::http::header::{COOKIE, HOST, LOCATION, ORIGIN, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use mewser_proto::{ApiError, ErrorCode};
use serde::Deserialize;

use crate::renderer::render_error_page;
use crate::state::DaemonState;

pub const SESSION_COOKIE_NAME: &str = "mewser_session";

pub struct AuthState {
    bootstrap_token: Mutex<Option<String>>,
    session_token: String,
    allowed_port: u16,
}

impl AuthState {
    pub fn new(allowed_port: u16) -> Self {
        Self {
            bootstrap_token: Mutex::new(Some(generate_token())),
            session_token: generate_token(),
            allowed_port,
        }
    }

    pub fn bootstrap_token(&self) -> Option<String> {
        self.bootstrap_token.lock().ok().and_then(|g| g.clone())
    }

    pub fn mint_bootstrap_token(&self) -> String {
        let token = generate_token();
        if let Ok(mut guard) = self.bootstrap_token.lock() {
            *guard = Some(token.clone());
        }
        token
    }

    pub fn is_allowed_host(&self, headers: &HeaderMap) -> bool {
        let Some(raw) = headers.get(HOST).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        let host = raw.trim();
        host == format!("127.0.0.1:{}", self.allowed_port)
            || host.eq_ignore_ascii_case(&format!("localhost:{}", self.allowed_port))
    }

    pub fn is_allowed_origin(&self, headers: &HeaderMap) -> bool {
        if let Some(raw_origin) = headers.get(ORIGIN) {
            let Ok(origin) = raw_origin.to_str() else {
                return false;
            };
            let trimmed = origin.trim();
            let ok = trimmed == format!("http://127.0.0.1:{}", self.allowed_port)
                || trimmed.eq_ignore_ascii_case(&format!("http://localhost:{}", self.allowed_port));
            if !ok {
                return false;
            }
        }
        if let Some(fetch_site) = headers.get("sec-fetch-site") {
            let Ok(val) = fetch_site.to_str() else {
                return false;
            };
            if !val.trim().eq_ignore_ascii_case("same-origin") {
                return false;
            }
        }
        true
    }

    pub fn has_valid_session(&self, headers: &HeaderMap) -> bool {
        extract_cookie(headers, SESSION_COOKIE_NAME)
            .is_some_and(|tok| ct_eq(tok.as_bytes(), self.session_token.as_bytes()))
    }

    fn consume_bootstrap_token(&self, candidate: &str) -> bool {
        let Ok(mut guard) = self.bootstrap_token.lock() else {
            return false;
        };
        let Some(active) = guard.as_deref() else {
            return false;
        };
        if !ct_eq(candidate.as_bytes(), active.as_bytes()) {
            return false;
        }
        *guard = None;
        true
    }

    fn session_cookie_header(&self) -> String {
        format!(
            "{SESSION_COOKIE_NAME}={}; HttpOnly; SameSite=Lax; Path=/",
            self.session_token
        )
    }
}

#[derive(Deserialize)]
pub struct AuthQuery {
    pub t: Option<String>,
}

pub async fn auth_handler(
    State(state): State<Arc<DaemonState>>,
    headers: HeaderMap,
    Query(query): Query<AuthQuery>,
) -> Response {
    if state.auth.has_valid_session(&headers) {
        return redirect_home(None);
    }

    let Some(token) = query.t.as_deref() else {
        return unauthorized_response("/auth", false);
    };
    if !state.auth.consume_bootstrap_token(token) {
        return unauthorized_response("/auth", false);
    }

    redirect_home(Some(state.auth.session_cookie_header()))
}

pub async fn security_middleware(
    State(state): State<Arc<DaemonState>>,
    req: Request,
    next: Next,
) -> Response {
    let headers = req.headers();
    let path = req.uri().path().to_string();
    let is_api = path.starts_with("/api/");

    if !state.auth.is_allowed_host(headers) {
        return forbidden_response("invalid Host header", is_api);
    }

    let is_public = path == "/auth" || path.starts_with("/assets/");
    if !is_public && !state.auth.has_valid_session(headers) {
        return unauthorized_response(&path, is_api);
    }

    let is_mutating = matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if is_api && is_mutating && !state.auth.is_allowed_origin(headers) {
        return forbidden_response("cross-origin request blocked", true);
    }

    let mut resp = next.run(req).await;
    apply_security_headers(resp.headers_mut());
    resp
}

fn redirect_home(set_cookie: Option<String>) -> Response {
    let mut resp = (StatusCode::SEE_OTHER, [(LOCATION, "/")]).into_response();
    if let Some(cookie) = set_cookie {
        if let Ok(val) = HeaderValue::from_str(&cookie) {
            resp.headers_mut().insert(SET_COOKIE, val);
        }
    }
    apply_security_headers(resp.headers_mut());
    resp
}

fn unauthorized_response(_path: &str, is_api: bool) -> Response {
    let mut resp = if is_api {
        (
            StatusCode::UNAUTHORIZED,
            Json(ApiError {
                code: ErrorCode::Unauthorized,
                message: "valid session cookie required".into(),
            }),
        )
            .into_response()
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Html(render_error_page(
                "Unauthorized",
                "Open the authenticated launch URL provided by Mewser to start a session.",
                "/",
            )),
        )
            .into_response()
    };
    apply_security_headers(resp.headers_mut());
    resp
}

fn forbidden_response(message: &str, is_api: bool) -> Response {
    let mut resp = if is_api {
        (
            StatusCode::FORBIDDEN,
            Json(ApiError {
                code: ErrorCode::SsrfBlocked,
                message: message.to_string(),
            }),
        )
            .into_response()
    } else {
        (
            StatusCode::FORBIDDEN,
            Html(render_error_page("Forbidden", message, "/")),
        )
            .into_response()
    };
    apply_security_headers(resp.headers_mut());
    resp
}

fn apply_security_headers(headers: &mut HeaderMap) {
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
}

fn extract_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for value in headers.get_all(COOKIE) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            let Some((k, v)) = pair.trim().split_once('=') else {
                continue;
            };
            if k.trim() == name {
                return Some(v.trim());
            }
        }
    }
    None
}

fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    let mut out = String::with_capacity(64);
    for b in bytes {
        out.push(hex_digit(b >> 4));
        out.push(hex_digit(b & 0x0f));
    }
    out
}

fn hex_digit(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'a' + (nibble - 10)) as char,
        _ => unreachable!(),
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0);
        let bb = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(ba ^ bb);
    }
    diff == 0
}
