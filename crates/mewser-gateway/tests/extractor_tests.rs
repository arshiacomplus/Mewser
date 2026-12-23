use mewser_gateway::extractor::extract_page;
use mewser_proto::ContentBlock;
use url::Url;

const SAMPLE_HTML: &str = r#"
<!doctype html>
<html>
<head>
  <title>Mewser Article</title>
  <meta name="description" content="Text-first gateway test page">
  <style>.hidden { display: none; }</style>
</head>
<body>
  <header><a href="/home">Site Home</a></header>
  <nav><a href="/nav">Menu</a></nav>
  <article>
    <h1>Main Heading</h1>
    <script>console.log("should be stripped");</script>
    <p>Hello <a href="/guide">read the guide</a> and <a href="/guide">duplicate</a>.</p>
    <img src="/icon.png" alt="x" width="16" height="16">
    <img src="/diagram.png" alt="System diagram">
    <ul>
      <li>First item</li>
      <li>Second item</li>
    </ul>
    <blockquote>Quoted wisdom</blockquote>
    <pre>fn main() {
    println!("hi");
}</pre>
    <footer><a href="/privacy">Privacy</a></footer>
  </article>
  <aside><p>Sidebar noise</p></aside>
</body>
</html>
"#;

#[test]
fn strips_noise_and_extracts_structured_blocks() {
    let base = Url::parse("https://example.org/posts/1").expect("url");
    let page = extract_page(SAMPLE_HTML, &base, None);

    assert_eq!(page.title, "Mewser Article");
    assert_eq!(
        page.description.as_deref(),
        Some("Text-first gateway test page")
    );
    assert_eq!(page.headings.len(), 1);
    assert_eq!(page.headings[0].level, 1);
    assert_eq!(page.headings[0].text, "Main Heading");

    let serialized = serde_json::to_string(&page).expect("json");
    assert!(!serialized.contains("should be stripped"));
    assert!(!serialized.contains("Sidebar noise"));
    assert!(!serialized.contains("Privacy"));
    assert!(!serialized.contains("Site Home"));
    assert!(!serialized.contains("icon.png"));

    assert!(page.content.iter().any(|b| matches!(
        b,
        ContentBlock::Paragraph { text } if text.contains("read the guide")
    )));
    assert!(page.content.iter().any(|b| matches!(
        b,
        ContentBlock::ImagePlaceholder { alt: Some(alt), src }
            if alt == "System diagram" && src == "https://example.org/diagram.png"
    )));
    assert!(page.content.iter().any(|b| matches!(
        b,
        ContentBlock::List { items } if items == &vec!["First item".to_string(), "Second item".to_string()]
    )));
    assert!(page.content.iter().any(|b| matches!(
        b,
        ContentBlock::Quote { text } if text == "Quoted wisdom"
    )));
    assert!(page.content.iter().any(|b| matches!(
        b,
        ContentBlock::CodeBlock { text } if text.contains("println!")
    )));

    assert_eq!(page.links.len(), 1);
    assert_eq!(page.links[0].href, "https://example.org/guide");
}

#[test]
fn extracts_data_src_skips_data_uris_dedups_and_caps_images() {
    let mut imgs = String::new();
    for i in 0..30 {
        imgs.push_str(&format!(r#"<img src="/img/{i}.png">"#));
    }
    let html = format!(
        r#"<html><body><article>
        <p>Article text</p>
        <img src="data:image/png;base64,AAAA" alt="inline">
        <img src="data:image/gif;base64,BBBB" data-src="/lazy/photo.jpg" alt="Lazy Photo">
        <img src="/lazy/photo.jpg" alt="Duplicate">
        {imgs}
        </article></body></html>"#
    );
    let base = Url::parse("https://example.org/posts/2").expect("url");
    let page = extract_page(&html, &base, None);

    let extracted_imgs: Vec<(&Option<String>, &String)> = page
        .content
        .iter()
        .filter_map(|b| match b {
            ContentBlock::ImagePlaceholder { alt, src } => Some((alt, src)),
            _ => None,
        })
        .collect();

    assert_eq!(extracted_imgs.len(), 24);
    assert_eq!(extracted_imgs[0].1, "https://example.org/lazy/photo.jpg");
    assert_eq!(extracted_imgs[0].0.as_deref(), Some("Lazy Photo"));
    assert!(extracted_imgs
        .iter()
        .all(|(_, src)| !src.starts_with("data:")));
}

#[test]
fn enforces_max_chars_across_blocks() {
    let base = Url::parse("https://example.org/posts/1").expect("url");
    let page = extract_page(SAMPLE_HTML, &base, Some(20));

    let total_chars: usize = page
        .content
        .iter()
        .map(|block| match block {
            ContentBlock::Heading { text, .. }
            | ContentBlock::Paragraph { text }
            | ContentBlock::Quote { text }
            | ContentBlock::CodeBlock { text } => text.chars().count(),
            ContentBlock::List { items } => items.iter().map(|i| i.chars().count()).sum(),
            ContentBlock::ImagePlaceholder { .. } => 0,
        })
        .sum();
    assert!(total_chars <= 20, "expected <= 20 chars, got {total_chars}");
    assert!(!page.content.is_empty());
}
