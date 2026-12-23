use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractRequest {
    pub url: String,
    #[serde(default)]
    pub max_chars: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadingItem {
    pub level: u8,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkItem {
    pub text: String,
    pub href: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Heading { level: u8, text: String },
    Paragraph { text: String },
    List { items: Vec<String> },
    Quote { text: String },
    CodeBlock { text: String },
    ImagePlaceholder { alt: Option<String>, src: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedPage {
    pub url: String,
    pub title: String,
    pub description: Option<String>,
    pub headings: Vec<HeadingItem>,
    pub content: Vec<ContentBlock>,
    pub links: Vec<LinkItem>,
}

pub const MIN_IMAGE_MAX_WIDTH: u32 = 160;
pub const DEFAULT_IMAGE_MAX_WIDTH: u32 = 720;
pub const MAX_IMAGE_MAX_WIDTH: u32 = 1024;
pub const MIN_IMAGE_QUALITY: u8 = 25;
pub const DEFAULT_IMAGE_QUALITY: u8 = 55;
pub const MAX_IMAGE_QUALITY: u8 = 80;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRequest {
    pub url: String,
    #[serde(default)]
    pub max_width: Option<u32>,
    #[serde(default)]
    pub quality: Option<u8>,
}

pub fn clamp_image_max_width(max_width: Option<u32>) -> u32 {
    max_width
        .unwrap_or(DEFAULT_IMAGE_MAX_WIDTH)
        .clamp(MIN_IMAGE_MAX_WIDTH, MAX_IMAGE_MAX_WIDTH)
}

pub fn clamp_image_quality(quality: Option<u8>) -> u8 {
    quality
        .unwrap_or(DEFAULT_IMAGE_QUALITY)
        .clamp(MIN_IMAGE_QUALITY, MAX_IMAGE_QUALITY)
}
