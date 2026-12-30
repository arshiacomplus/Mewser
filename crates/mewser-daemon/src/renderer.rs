use std::fmt::Write;

use mewser_core::estimate_word_count;
use mewser_proto::{ContentBlock, ExtractedPage, SearchResponse};
use rust_embed::RustEmbed;
use url::Url;

#[derive(RustEmbed)]
#[folder = "../../web-ui"]
pub struct WebAssets;

pub fn get_asset_bytes(path: &str) -> Option<Vec<u8>> {
    WebAssets::get(path).map(|file| file.data.into_owned())
}

pub fn get_asset_text(path: &str) -> Option<String> {
    let bytes = get_asset_bytes(path)?;
    String::from_utf8(bytes).ok()
}

pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn encode_query_component(input: &str) -> String {
    url::form_urlencoded::byte_serialize(input.as_bytes()).collect()
}

pub fn reader_href(raw_url: &str) -> String {
    let Ok(parsed) = Url::parse(raw_url.trim()) else {
        return "#".into();
    };
    if matches!(parsed.scheme(), "http" | "https") {
        format!("/read?url={}", encode_query_component(parsed.as_str()))
    } else {
        "#".into()
    }
}

const DEFAULT_SEARCH_LIMIT: usize = 10;

pub fn render_search_results(resp: &SearchResponse, query: &str) -> String {
    let template = get_asset_text("search.html")
        .unwrap_or_else(|| "<!doctype html><html><body>{{RESULTS_HTML}}</body></html>".into());

    let mut results_html = String::new();
    if resp.results.is_empty() {
        results_html.push_str(r#"<p class="search-meta">No results found.</p>"#);
    } else {
        for item in &resp.results {
            let href = reader_href(&item.url);
            let _ = write!(
                results_html,
                r#"<article class="result-card"><div class="result-domain"><svg class="result-globe" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/></svg><span>{}</span></div><a class="result-title" dir="auto" href="{}">{}</a><p class="result-snippet" dir="auto">{}</p></article>"#,
                escape_html(&item.domain),
                escape_html(&href),
                escape_html(&item.title),
                escape_html(&item.snippet),
            );
        }
    }

    let q_enc = encode_query_component(query);
    let mut pagination_html = String::new();
    if resp.page > 1 {
        let prev = resp.page - 1;
        let _ = write!(
            pagination_html,
            r#"<a class="btn page-btn" href="/search?q={q_enc}&amp;page={prev}">&larr; Previous</a>"#
        );
    } else {
        pagination_html.push_str(
            r#"<span class="btn page-btn is-disabled" aria-disabled="true">&larr; Previous</span>"#,
        );
    }

    let _ = write!(
        pagination_html,
        r#"<span class="page-pill">Page {}</span>"#,
        resp.page
    );

    if resp.results.len() >= DEFAULT_SEARCH_LIMIT {
        let next = resp.page.saturating_add(1);
        let _ = write!(
            pagination_html,
            r#"<a class="btn page-btn" href="/search?q={q_enc}&amp;page={next}">Next &rarr;</a>"#
        );
    } else {
        pagination_html.push_str(
            r#"<span class="btn page-btn is-disabled" aria-disabled="true">Next &rarr;</span>"#,
        );
    }

    template
        .replace("{{QUERY}}", &escape_html(query))
        .replace("{{QUERY_ENCODED}}", &q_enc)
        .replace("{{ENGINE}}", &escape_html(&resp.engine))
        .replace("{{PAGE}}", &resp.page.to_string())
        .replace("{{RESULTS_HTML}}", &results_html)
        .replace("{{PAGINATION_HTML}}", &pagination_html)
}

pub fn render_reader_page(page: &ExtractedPage, saved_id: Option<&str>) -> String {
    let template = get_asset_text("reader.html")
        .unwrap_or_else(|| "<!doctype html><html><body>{{CONTENT_HTML}}</body></html>".into());

    let words = estimate_word_count(page);
    let reading_mins = words.max(1).div_ceil(200);
    let reading_time = format!("{reading_mins} min read");
    let save_label = if saved_id.is_some() {
        "Saved Offline"
    } else {
        "Save Offline"
    };
    let save_pressed = if saved_id.is_some() { "true" } else { "false" };

    let domain = Url::parse(&page.url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();
    let title = if page.title.trim().is_empty() {
        if domain.is_empty() {
            page.url.as_str()
        } else {
            domain.as_str()
        }
    } else {
        page.title.as_str()
    };

    let description_html = match &page.description {
        Some(desc) if !desc.trim().is_empty() => {
            format!(
                r#"<p class="reader-desc" dir="auto">{}</p>"#,
                escape_html(desc)
            )
        }
        _ => String::new(),
    };

    let toc_html = if page.headings.len() < 2 {
        String::new()
    } else {
        let mut s = String::from(r#"<details class="toc"><summary>Contents</summary><ul>"#);
        for (idx, h) in page.headings.iter().enumerate() {
            let level = h.level.clamp(1, 6);
            let _ = write!(
                s,
                r##"<li class="toc-lvl-{level}" dir="auto"><a href="#h-{idx}">{}</a></li>"##,
                escape_html(&h.text)
            );
        }
        s.push_str("</ul></details>");
        s
    };

    let mut content_html = String::new();
    let mut heading_idx = 0usize;
    let mut image_count = 0usize;
    for block in &page.content {
        match block {
            ContentBlock::Heading { level, text } => {
                let lvl = (*level).clamp(1, 6);
                let _ = write!(
                    content_html,
                    r#"<h{lvl} id="h-{heading_idx}" dir="auto">{}</h{lvl}>"#,
                    escape_html(text)
                );
                heading_idx += 1;
            }
            ContentBlock::Paragraph { text } => {
                let _ = write!(content_html, r#"<p dir="auto">{}</p>"#, escape_html(text));
            }
            ContentBlock::List { items } => {
                content_html.push_str("<ul>");
                for item in items {
                    let _ = write!(content_html, r#"<li dir="auto">{}</li>"#, escape_html(item));
                }
                content_html.push_str("</ul>");
            }
            ContentBlock::Quote { text } => {
                let _ = write!(
                    content_html,
                    r#"<blockquote dir="auto">{}</blockquote>"#,
                    escape_html(text)
                );
            }
            ContentBlock::CodeBlock { text } => {
                let _ = write!(
                    content_html,
                    r#"<pre dir="ltr"><code>{}</code></pre>"#,
                    escape_html(text)
                );
            }
            ContentBlock::ImagePlaceholder { alt, src } => {
                let Some(safe_src) = safe_http_image_url(src) else {
                    continue;
                };
                image_count += 1;
                let label = alt
                    .as_deref()
                    .filter(|a| !a.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| image_fallback_label(&safe_src));
                let _ = write!(
                    content_html,
                    r#"<figure class="img-card" data-img-url="{}"><div class="img-card-bar"><span class="img-card-label-wrap"><svg class="icon icon-sm img-card-icon" viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="9" cy="10" r="1.5"/><path d="M21 15l-4.5-4.5L7 20"/></svg><span class="img-card-label" dir="auto">{}</span></span><span class="img-card-actions"><span class="img-card-size" data-img-size></span><button type="button" class="btn img-load-btn" data-img-load>Load Image</button><button type="button" class="btn img-toggle-btn" data-img-toggle hidden>Hide</button></span></div><div class="img-card-slot" data-img-slot hidden></div></figure>"#,
                    escape_html(&safe_src),
                    escape_html(&label)
                );
            }
        }
    }

    let links_html = if page.links.is_empty() {
        String::new()
    } else {
        let mut s = String::from(r#"<section class="reader-links"><h2>Links</h2><ul>"#);
        for link in &page.links {
            let href = reader_href(&link.href);
            if href == "#" {
                continue;
            }
            let _ = write!(
                s,
                r#"<li><a class="reader-link-row" href="{}"><span dir="auto">{}</span><svg class="icon icon-sm reader-link-arrow" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14M13 6l6 6-6 6"/></svg></a></li>"#,
                escape_html(&href),
                escape_html(&link.text)
            );
        }
        s.push_str("</ul></section>");
        s
    };

    let load_all_images_html = if image_count > 0 {
        r#"<button type="button" id="btn-load-all-images" class="btn save-btn">Load All Images</button>"#
    } else {
        ""
    };

    template
        .replace("{{TITLE}}", &escape_html(title))
        .replace("{{DOMAIN}}", &escape_html(&domain))
        .replace("{{SOURCE_URL}}", &escape_html(&page.url))
        .replace("{{READING_TIME}}", &reading_time)
        .replace("{{LOAD_ALL_IMAGES_HTML}}", load_all_images_html)
        .replace("{{SAVED_ID}}", &escape_html(saved_id.unwrap_or("")))
        .replace("{{SAVE_LABEL}}", save_label)
        .replace("{{SAVE_PRESSED}}", save_pressed)
        .replace("{{DESCRIPTION_HTML}}", &description_html)
        .replace("{{TOC_HTML}}", &toc_html)
        .replace("{{CONTENT_HTML}}", &content_html)
        .replace("{{LINKS_HTML}}", &links_html)
}

fn safe_http_image_url(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw.trim()).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.into())
}

fn image_fallback_label(raw: &str) -> String {
    let Ok(parsed) = Url::parse(raw) else {
        return "Image".into();
    };
    let host = parsed.host_str().unwrap_or("");
    let file = parsed
        .path_segments()
        .and_then(|mut s| s.next_back())
        .filter(|seg| !seg.is_empty())
        .unwrap_or("image");
    if host.is_empty() {
        file.to_string()
    } else {
        format!("{host}/{file}")
    }
}

pub fn render_error_page(title: &str, message: &str, back_url: &str) -> String {
    let safe_back = if back_url.starts_with('/') && !back_url.starts_with("//") {
        back_url
    } else {
        "/"
    };
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{} - Mewser</title><link rel="manifest" href="/assets/manifest.json"><link rel="icon" type="image/svg+xml" href="/assets/favicon.svg"><link rel="stylesheet" href="/assets/style.css"></head><body><main class="error-box"><h1>{}</h1><p>{}</p><a class="btn" href="{}">Back</a></main></body></html>"#,
        escape_html(title),
        escape_html(title),
        escape_html(message),
        escape_html(safe_back),
    )
}
