use std::collections::HashSet;

use mewser_proto::{ContentBlock, ExtractedPage, HeadingItem, LinkItem};
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

const NOISE_TAGS: &[&str] = &[
    "script", "style", "noscript", "svg", "nav", "footer", "aside", "header", "form",
];
pub const MAX_EXTRACTED_IMAGES: usize = 24;

pub fn extract_page(html: &str, base_url: &Url, max_chars: Option<usize>) -> ExtractedPage {
    let doc = Html::parse_document(html);
    let title = select_first_text(&doc, "title").unwrap_or_default();
    let description = select_meta_description(&doc);
    let root = choose_content_root(&doc);

    let mut state = ExtractState {
        base_url,
        max_chars,
        used_chars: 0,
        headings: Vec::new(),
        content: Vec::new(),
        links: Vec::new(),
        seen_links: HashSet::new(),
        seen_images: HashSet::new(),
        image_count: 0,
    };

    if let Some(root_el) = root {
        walk_node(root_el, &mut state);
    }

    ExtractedPage {
        url: base_url.to_string(),
        title,
        description,
        headings: state.headings,
        content: state.content,
        links: state.links,
    }
}

struct ExtractState<'a> {
    base_url: &'a Url,
    max_chars: Option<usize>,
    used_chars: usize,
    headings: Vec<HeadingItem>,
    content: Vec<ContentBlock>,
    links: Vec<LinkItem>,
    seen_links: HashSet<String>,
    seen_images: HashSet<String>,
    image_count: usize,
}

impl ExtractState<'_> {
    fn remaining_chars(&self) -> Option<usize> {
        self.max_chars
            .map(|max| max.saturating_sub(self.used_chars))
    }

    fn is_full(&self) -> bool {
        self.remaining_chars() == Some(0)
    }

    fn take_text(&mut self, text: &str) -> Option<String> {
        let out = match self.remaining_chars() {
            Some(0) => return None,
            Some(rem) => truncate_chars(text, rem),
            None => text.to_string(),
        };
        if out.is_empty() {
            return None;
        }
        self.used_chars = self.used_chars.saturating_add(out.chars().count());
        Some(out)
    }

    fn record_link(&mut self, el: ElementRef<'_>) {
        let Some(href) = el.value().attr("href") else {
            return;
        };
        let Some(resolved) = resolve_http_url(self.base_url, href) else {
            return;
        };
        if !self.seen_links.insert(resolved.clone()) {
            return;
        }
        let text = collapse_ws(&collect_text(el));
        if !text.is_empty() {
            self.links.push(LinkItem {
                text,
                href: resolved,
            });
        }
    }
}

fn walk_node(el: ElementRef<'_>, state: &mut ExtractState<'_>) {
    let tag = el.value().name();
    if NOISE_TAGS.contains(&tag) {
        return;
    }

    // Collect links even if content hits max_chars? Stop content once full.
    if tag == "a" {
        state.record_link(el);
    }

    if state.is_full() {
        return;
    }

    if let Some(level) = heading_level(tag) {
        collect_links_inside(el, state);
        let raw = collapse_ws(&collect_text(el));
        if let Some(text) = state.take_text(&raw) {
            state.headings.push(HeadingItem {
                level,
                text: text.clone(),
            });
            state.content.push(ContentBlock::Heading { level, text });
        }
        return;
    }

    match tag {
        "p" => {
            collect_links_inside(el, state);
            let raw = collapse_ws(&collect_text(el));
            if let Some(text) = state.take_text(&raw) {
                state.content.push(ContentBlock::Paragraph { text });
            }
        }
        "ul" | "ol" => {
            collect_links_inside(el, state);
            let mut items = Vec::new();
            for child in el.children() {
                let Some(li) = ElementRef::wrap(child) else {
                    continue;
                };
                if li.value().name() != "li" {
                    continue;
                }
                let raw = collapse_ws(&collect_text(li));
                if let Some(text) = state.take_text(&raw) {
                    items.push(text);
                }
                if state.is_full() {
                    break;
                }
            }
            if !items.is_empty() {
                state.content.push(ContentBlock::List { items });
            }
        }
        "blockquote" => {
            collect_links_inside(el, state);
            let raw = collapse_ws(&collect_text(el));
            if let Some(text) = state.take_text(&raw) {
                state.content.push(ContentBlock::Quote { text });
            }
        }
        "pre" => {
            let raw = normalize_code_text(&collect_text(el));
            if let Some(text) = state.take_text(&raw) {
                state.content.push(ContentBlock::CodeBlock { text });
            }
        }
        "img" => {
            if state.image_count < MAX_EXTRACTED_IMAGES {
                if let Some(block) = extract_image(el, state.base_url, &mut state.seen_images) {
                    state.image_count += 1;
                    state.content.push(block);
                }
            }
        }
        _ => {
            for child in el.children() {
                if let Some(child_el) = ElementRef::wrap(child) {
                    walk_node(child_el, state);
                }
            }
        }
    }
}

fn collect_links_inside(root: ElementRef<'_>, state: &mut ExtractState<'_>) {
    for child in root.children() {
        let Some(el) = ElementRef::wrap(child) else {
            continue;
        };
        if NOISE_TAGS.contains(&el.value().name()) {
            continue;
        }
        if el.value().name() == "a" {
            state.record_link(el);
        }
        collect_links_inside(el, state);
    }
}

fn extract_image(
    el: ElementRef<'_>,
    base_url: &Url,
    seen_images: &mut HashSet<String>,
) -> Option<ContentBlock> {
    let raw_src = pick_image_src(el)?;
    if raw_src.starts_with("data:") || raw_src.starts_with("blob:") {
        return None;
    }
    if is_tiny_dimension(el.value().attr("width")) || is_tiny_dimension(el.value().attr("height")) {
        return None;
    }
    let src = resolve_http_url(base_url, raw_src)?;
    if !seen_images.insert(src.clone()) {
        return None;
    }
    let alt = el
        .value()
        .attr("alt")
        .map(collapse_ws)
        .filter(|a| !a.is_empty());
    Some(ContentBlock::ImagePlaceholder { alt, src })
}

fn pick_image_src(el: ElementRef<'_>) -> Option<&str> {
    for attr in ["data-src", "src"] {
        if let Some(val) = el.value().attr(attr).map(str::trim) {
            if !val.is_empty() && !val.starts_with("data:") && !val.starts_with("blob:") {
                return Some(val);
            }
        }
    }
    None
}

fn is_tiny_dimension(raw: Option<&str>) -> bool {
    raw.and_then(|v| v.trim().trim_end_matches("px").parse::<u32>().ok())
        .is_some_and(|px| px <= 32)
}

fn choose_content_root(doc: &Html) -> Option<ElementRef<'_>> {
    for sel_str in ["article", "main", "body"] {
        let Ok(sel) = Selector::parse(sel_str) else {
            continue;
        };
        if let Some(el) = doc.select(&sel).find(|el| {
            let text = collect_text(*el);
            !text.trim().is_empty()
        }) {
            return Some(el);
        }
    }
    let sel = Selector::parse("html").ok()?;
    doc.select(&sel).next()
}

fn select_first_text(doc: &Html, selector: &str) -> Option<String> {
    let sel = Selector::parse(selector).ok()?;
    let el = doc.select(&sel).next()?;
    let text = collapse_ws(&collect_text(el));
    (!text.is_empty()).then_some(text)
}

fn select_meta_description(doc: &Html) -> Option<String> {
    let sel = Selector::parse(r#"meta[name="description"]"#).ok()?;
    let content = doc.select(&sel).next()?.value().attr("content")?;
    let trimmed = collapse_ws(content);
    (!trimmed.is_empty()).then_some(trimmed)
}

fn collect_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    collect_text_inner(el, &mut out);
    out
}

fn collect_text_inner(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    if !NOISE_TAGS.contains(&child_el.value().name()) {
                        collect_text_inner(child_el, out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn heading_level(tag: &str) -> Option<u8> {
    match tag {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        "h4" => Some(4),
        "h5" => Some(5),
        "h6" => Some(6),
        _ => None,
    }
}

fn resolve_http_url(base_url: &Url, raw: &str) -> Option<String> {
    let resolved = base_url.join(raw.trim()).ok()?;
    match resolved.scheme() {
        "http" | "https" => Some(resolved.into()),
        _ => None,
    }
}

pub(crate) fn collapse_ws(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_code_text(raw: &str) -> String {
    raw.trim_matches('\n').trim_end().to_string()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}
