use mewser_gateway::search::{parse_ddg_results, slice_ddg_page};

fn build_ddg_fixture(count: usize, start_idx: usize) -> String {
    let mut cards = String::new();
    // Include one ad card that should be ignored.
    cards.push_str(
        r#"<div class="result result--ad">
            <a class="result__a" href="https://ads.example.com/ad">Sponsored Ad</a>
            <div class="result__snippet">Buy stuff</div>
        </div>"#,
    );
    for i in start_idx..(start_idx + count) {
        let encoded = format!("https%3A%2F%2Fexample.org%2Fitem-{i}");
        cards.push_str(&format!(
            r#"<div class="result">
                <a class="result__a" href="//duckduckgo.com/l/?uddg={encoded}">Result {i}</a>
                <div class="result__snippet">Snippet for item {i}</div>
            </div>"#
        ));
    }
    // Include a duplicate of the first item to ensure deduping.
    let dup = format!("https%3A%2F%2Fexample.org%2Fitem-{start_idx}");
    cards.push_str(&format!(
        r#"<div class="result">
            <a class="result__a" href="//duckduckgo.com/l/?uddg={dup}">Duplicate</a>
            <div class="result__snippet">Duplicate snippet</div>
        </div>"#
    ));
    format!("<html><body>{cards}</body></html>")
}

#[test]
fn ddg_pagination_returns_distinct_slices_for_pages() {
    let html = build_ddg_fixture(25, 0);
    let parsed = parse_ddg_results(&html);
    assert_eq!(parsed.len(), 25, "ads and duplicates should be excluded");

    let limit = 10;
    let page1 = slice_ddg_page(parsed.clone(), 0, limit, 0);
    let page2 = slice_ddg_page(parsed.clone(), 10, limit, 0);
    let page3 = slice_ddg_page(parsed, 20, limit, 0);

    assert_eq!(page1.len(), 10);
    assert_eq!(page2.len(), 10);
    assert_eq!(page3.len(), 5);

    assert_eq!(page1[0].url, "https://example.org/item-0");
    assert_eq!(page1[9].url, "https://example.org/item-9");
    assert_eq!(page2[0].url, "https://example.org/item-10");
    assert_eq!(page2[9].url, "https://example.org/item-19");
    assert_eq!(page3[0].url, "https://example.org/item-20");

    for a in &page1 {
        assert!(!page2.iter().any(|b| b.url == a.url));
        assert!(!page3.iter().any(|b| b.url == a.url));
    }
    for a in &page2 {
        assert!(!page3.iter().any(|b| b.url == a.url));
    }
}

#[test]
fn ddg_post_batch_slices_relative_to_batch_start() {
    let batch_html = build_ddg_fixture(15, 30);
    let parsed = parse_ddg_results(&batch_html);
    let page4 = slice_ddg_page(parsed, 30, 10, 30);

    assert_eq!(page4.len(), 10);
    assert_eq!(page4[0].url, "https://example.org/item-30");
    assert_eq!(page4[9].url, "https://example.org/item-39");
}
