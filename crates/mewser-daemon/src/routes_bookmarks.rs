use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::header::CONTENT_SECURITY_POLICY;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use mewser_core::BookmarkMeta;
use mewser_proto::ExtractedPage;
use serde::{Deserialize, Serialize};

use crate::error::DaemonError;
use crate::renderer::{render_error_page, render_reader_page};
use crate::routes_pages::READER_CSP;
use crate::state::DaemonState;

const MAX_CACHED_ARTICLES: usize = 64;

#[derive(Default)]
pub struct ArticleCache {
    inner: Mutex<CacheInner>,
}

#[derive(Default)]
struct CacheInner {
    map: HashMap<String, ExtractedPage>,
    order: VecDeque<String>,
}

impl ArticleCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, page: ExtractedPage) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let key = page.url.clone();
        if guard.map.contains_key(&key) {
            guard.order.retain(|u| u != &key);
        } else if guard.map.len() >= MAX_CACHED_ARTICLES {
            if let Some(oldest) = guard.order.pop_front() {
                guard.map.remove(&oldest);
            }
        }
        guard.order.push_back(key.clone());
        guard.map.insert(key, page);
    }

    pub fn get(&self, url: &str) -> Option<ExtractedPage> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map
            .get(url)
            .cloned()
    }
}

#[derive(Debug, Deserialize)]
pub struct SaveBookmarkRequest {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub page: Option<ExtractedPage>,
}

#[derive(Debug, Serialize)]
pub struct DeleteBookmarkResponse {
    pub deleted: bool,
    pub id: String,
}

pub async fn list_bookmarks_handler(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<Vec<BookmarkMeta>>, DaemonError> {
    let store = state.bookmarks.clone();
    let items = tokio::task::spawn_blocking(move || store.list())
        .await
        .map_err(|e| DaemonError::Io(e.to_string()))??;
    Ok(Json(items))
}

pub async fn save_bookmark_handler(
    State(state): State<Arc<DaemonState>>,
    Json(req): Json<SaveBookmarkRequest>,
) -> Result<Json<BookmarkMeta>, DaemonError> {
    let page = if let Some(page) = req.page {
        page
    } else if let Some(url) = req.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        state
            .article_cache
            .get(url)
            .ok_or_else(|| DaemonError::BadRequest("article not in cache; open it first".into()))?
    } else {
        return Err(DaemonError::BadRequest("provide url or page".into()));
    };

    let store = state.bookmarks.clone();
    let meta = tokio::task::spawn_blocking(move || store.save_article(&page))
        .await
        .map_err(|e| DaemonError::Io(e.to_string()))??;
    Ok(Json(meta))
}

pub async fn delete_bookmark_handler(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<DeleteBookmarkResponse>, DaemonError> {
    let store = state.bookmarks.clone();
    let id_clone = id.clone();
    let deleted = tokio::task::spawn_blocking(move || store.delete(&id_clone))
        .await
        .map_err(|e| DaemonError::Io(e.to_string()))??;
    if !deleted {
        return Err(DaemonError::NotFound);
    }
    Ok(Json(DeleteBookmarkResponse { deleted: true, id }))
}

pub async fn read_bookmark_handler(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Response {
    let store = state.bookmarks.clone();
    let id_clone = id.clone();
    let loaded = tokio::task::spawn_blocking(move || store.get_article(&id_clone)).await;
    match loaded {
        Ok(Ok(Some(page))) => {
            let mut resp = Html(render_reader_page(&page, Some(&id))).into_response();
            resp.headers_mut().insert(
                CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(READER_CSP),
            );
            resp
        }
        Ok(Ok(None)) => (
            StatusCode::NOT_FOUND,
            Html(render_error_page(
                "Bookmark Not Found",
                "This saved article could not be found.",
                "/",
            )),
        )
            .into_response(),
        Ok(Err(err)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Html(render_error_page("Read Failed", &err.to_string(), "/")),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Html(render_error_page("Read Failed", &err.to_string(), "/")),
        )
            .into_response(),
    }
}
