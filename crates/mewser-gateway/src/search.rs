use std::collections::HashSet;

use mewser_proto::{ApiError, ErrorCode, SearchRequest, SearchResponse, SearchResultItem};
use reqwest::header::{CONTENT_TYPE, USER_AGENT};
use reqwest::{Client, Response};
use scraper::{Html, Selector};
use serde::Deserialize;
use url::Url;

use crate::config::SearchBackend;
use crate::extractor::collapse_ws;

const MAX_SEARCH_BYTES: usize = 2 * 1024 * 1024;
const DDG_HTML_URL: &str = "https://html.duckduckgo.com/html/";
const DDG_POST_THRESHOLD: usize = 25;
const SEARCH_USER_AGENT: &str = "MewserGateway/0.2";

#[derive(Deserialize)]
struct SearxngResponse {
    #[serde(default)]
    results: Vec<SearxngItem>,
}

#[derive(Deserialize)]
struct SearxngItem {
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    content: Option<String>,
}

pub async fn run_search(
    client: &Client,
    backend: &SearchBackend,
    req: &SearchRequest,
) -> Result<SearchResponse, ApiError> {
    let query = req.query.trim();
    if query.is_empty() {
        return Err(search_failed("search query is empty"));
    }
    let page = req.page.max(1);
    let limit = usize::from(req.limit.clamp(1, 50));

    match backend {
        SearchBackend::Searxng { base_url } => {
            search_searxng(client, base_url, query, page, limit).await
        }
        SearchBackend::DuckDuckGoHtml => search_ddg_html(client, query, page, limit).await,
    }
}

async fn search_searxng(
    client: &Client,
    base_url: &str,
    query: &str,
    page: u8,
    limit: usize,
) -> Result<SearchResponse, ApiError> {
    let mut url = Url::parse(&format!("{}/search", base_url.trim_end_matches('/')))
        .map_err(|e| search_failed(&format!("invalid SearXNG URL: {e}")))?;
    url.query_pairs_mut()
        .append_pair("q", query)
        .append_pair("format", "json")
        .append_pair("pageno", &page.to_string());

    let bytes = get_capped(client, url).await?;
    let parsed: SearxngResponse = serde_json::from_slice(&bytes)
        .map_err(|e| search_failed(&format!("invalid SearXNG JSON: {e}")))?;

    let results = parsed
        .results
        .into_iter()
        .filter_map(|item| {
            let clean_url = clean_http_url(&item.url)?;
            let domain = extract_domain(&clean_url);
            let title = strip_html_text(&item.title);
            if title.is_empty() {
                return None;
            }
            let snippet = item
                .content
                .as_deref()
                .map(strip_html_text)
                .unwrap_or_default();
            Some(SearchResultItem {
                title,
                url: clean_url,
                snippet,
                domain,
            })
        })
        .take(limit)
        .collect();

    Ok(SearchResponse {
        query: query.to_string(),
        page,
        engine: "searxng".into(),
        results,
    })
}

async fn search_ddg_html(
    client: &Client,
    query: &str,
    page: u8,
    limit: usize,
) -> Result<SearchResponse, ApiError> {
    let offset = usize::from(page.saturating_sub(1)).saturating_mul(limit);
    let (bytes, batch_start) = if offset >= DDG_POST_THRESHOLD {
        let dc = offset.saturating_add(1);
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("q", query)
            .append_pair("s", &offset.to_string())
            .append_pair("dc", &dc.to_string())
            .append_pair("v", "l")
            .finish();
        let url = Url::parse(DDG_HTML_URL).expect("valid DDG URL");
        (post_form_capped(client, url, form).await?, offset)
    } else {
        let mut url = Url::parse(DDG_HTML_URL).expect("valid DDG URL");
        url.query_pairs_mut().append_pair("q", query);
        (get_capped(client, url).await?, 0)
    };

    let html = String::from_utf8_lossy(&bytes);
    let items = parse_ddg_results(&html);
    let results = slice_ddg_page(items, offset, limit, batch_start);

    Ok(SearchResponse {
        query: query.to_string(),
        page,
        engine: "duckduckgo_html".into(),
        results,
    })
}

pub fn parse_ddg_results(html: &str) -> Vec<SearchResultItem> {
    let doc = Html::parse_document(html);
    let result_sel = Selector::parse(".result").expect("valid selector");
    let link_sel = Selector::parse(".result__a").expect("valid selector");
    let snippet_sel = Selector::parse(".result__snippet").expect("valid selector");

    let mut seen_urls = HashSet::new();
    let mut results = Vec::new();
    for card in doc.select(&result_sel) {
        if card
            .value()
            .classes()
            .any(|cls| cls == "result--ad" || cls == "result--no-result")
        {
            continue;
        }
        let Some(link) = card.select(&link_sel).next() else {
            continue;
        };
        let Some(raw_href) = link.value().attr("href") else {
            continue;
        };
        let Some(target_url) = decode_ddg_url(raw_href) else {
            continue;
        };
        if !seen_urls.insert(target_url.clone()) {
            continue;
        }
        let title = collapse_ws(&link.text().collect::<String>());
        if title.is_empty() {
            continue;
        }
        let snippet = card
            .select(&snippet_sel)
            .next()
            .map(|el| collapse_ws(&el.text().collect::<String>()))
            .unwrap_or_default();
        let domain = extract_domain(&target_url);

        results.push(SearchResultItem {
            title,
            url: target_url,
            snippet,
            domain,
        });
    }
    results
}

pub fn slice_ddg_page(
    items: Vec<SearchResultItem>,
    offset: usize,
    limit: usize,
    batch_start: usize,
) -> Vec<SearchResultItem> {
    let skip = offset.saturating_sub(batch_start);
    items.into_iter().skip(skip).take(limit).collect()
}

async fn get_capped(client: &Client, url: Url) -> Result<Vec<u8>, ApiError> {
    let resp = client
        .get(url)
        .header(USER_AGENT, SEARCH_USER_AGENT)
        .send()
        .await
        .map_err(|e| search_failed(&format!("search request failed: {}", e.without_url())))?;
    read_capped_response(resp).await
}

async fn post_form_capped(client: &Client, url: Url, body: String) -> Result<Vec<u8>, ApiError> {
    let resp = client
        .post(url)
        .header(USER_AGENT, SEARCH_USER_AGENT)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(|e| search_failed(&format!("search request failed: {}", e.without_url())))?;
    read_capped_response(resp).await
}

async fn read_capped_response(mut resp: Response) -> Result<Vec<u8>, ApiError> {
    if !resp.status().is_success() {
        return Err(search_failed(&format!(
            "search backend returned HTTP {}",
            resp.status().as_u16()
        )));
    }

    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| search_failed(&format!("search read failed: {}", e.without_url())))?
    {
        if buf.len().saturating_add(chunk.len()) > MAX_SEARCH_BYTES {
            return Err(ApiError {
                code: ErrorCode::PayloadTooLarge,
                message: format!("search response exceeds {MAX_SEARCH_BYTES} bytes"),
            });
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

fn decode_ddg_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let candidate = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_string()
    };
    let parsed = Url::parse(&candidate).ok()?;
    if let Some((_, uddg)) = parsed.query_pairs().find(|(k, _)| k == "uddg") {
        return clean_http_url(&uddg);
    }
    clean_http_url(parsed.as_str())
}

fn clean_http_url(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw.trim()).ok()?;
    match parsed.scheme() {
        "http" | "https" => Some(parsed.into()),
        _ => None,
    }
}

fn extract_domain(raw_url: &str) -> String {
    Url::parse(raw_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

fn strip_html_text(raw: &str) -> String {
    let frag = Html::parse_fragment(raw);
    collapse_ws(&frag.root_element().text().collect::<String>())
}

fn search_failed(message: &str) -> ApiError {
    ApiError {
        code: ErrorCode::SearchFailed,
        message: message.to_string(),
    }
}
