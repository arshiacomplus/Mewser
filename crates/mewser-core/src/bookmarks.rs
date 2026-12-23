use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use mewser_proto::{ContentBlock, ExtractedPage};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::CoreError;

pub const MAX_BOOKMARKS: usize = 200;
const INDEX_FILE: &str = "index.json";
static BOOKMARK_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkMeta {
    pub id: String,
    pub url: String,
    pub title: String,
    pub host: String,
    pub word_count: usize,
    pub saved_at: u64,
}

#[derive(Debug, Clone)]
pub struct BookmarkStore {
    dir: PathBuf,
}

impl BookmarkStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn list(&self) -> Result<Vec<BookmarkMeta>, CoreError> {
        let mut items = self.read_index()?;
        items.sort_by(|a, b| b.saved_at.cmp(&a.saved_at).then_with(|| b.id.cmp(&a.id)));
        Ok(items)
    }

    pub fn find_id_by_url(&self, url: &str) -> Result<Option<String>, CoreError> {
        let items = self.read_index()?;
        Ok(items.into_iter().find(|m| m.url == url).map(|m| m.id))
    }

    pub fn get_article(&self, id: &str) -> Result<Option<ExtractedPage>, CoreError> {
        if !is_safe_id(id) {
            return Ok(None);
        }
        let path = self.article_path(id);
        let data = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(CoreError::Io(err.to_string())),
        };
        let page = serde_json::from_str(&data)
            .map_err(|e| CoreError::Config(format!("invalid bookmark article JSON: {e}")))?;
        Ok(Some(page))
    }

    pub fn save_article(&self, page: &ExtractedPage) -> Result<BookmarkMeta, CoreError> {
        let url = page.url.trim();
        if url.is_empty() {
            return Err(CoreError::Config("bookmark URL cannot be empty".into()));
        }
        fs::create_dir_all(&self.dir).map_err(|e| CoreError::Io(e.to_string()))?;

        let mut items = self.read_index()?;
        let existing_id = items.iter().find(|m| m.url == url).map(|m| m.id.clone());
        let id = existing_id.unwrap_or_else(generate_bookmark_id);
        let host = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        let title = if page.title.trim().is_empty() {
            if host.is_empty() {
                url.to_string()
            } else {
                host.clone()
            }
        } else {
            page.title.trim().to_string()
        };
        let meta = BookmarkMeta {
            id: id.clone(),
            url: url.to_string(),
            title,
            host,
            word_count: estimate_word_count(page),
            saved_at: now_unix_secs(),
        };

        let article_json = serde_json::to_vec(page)
            .map_err(|e| CoreError::Config(format!("failed to serialize article: {e}")))?;
        write_atomic(&self.article_path(&id), &article_json)?;

        items.retain(|m| m.url != url);
        items.push(meta.clone());
        items.sort_by(|a, b| b.saved_at.cmp(&a.saved_at).then_with(|| b.id.cmp(&a.id)));

        if items.len() > MAX_BOOKMARKS {
            for evicted in items.drain(MAX_BOOKMARKS..) {
                let _ = fs::remove_file(self.article_path(&evicted.id));
            }
        }

        let index_json = serde_json::to_vec(&items)
            .map_err(|e| CoreError::Config(format!("failed to serialize bookmark index: {e}")))?;
        write_atomic(&self.index_path(), &index_json)?;

        Ok(meta)
    }

    pub fn delete(&self, id: &str) -> Result<bool, CoreError> {
        if !is_safe_id(id) {
            return Ok(false);
        }
        let mut items = self.read_index()?;
        let before = items.len();
        items.retain(|m| m.id != id);
        if items.len() == before {
            return Ok(false);
        }

        let _ = fs::remove_file(self.article_path(id));
        let index_json = serde_json::to_vec(&items)
            .map_err(|e| CoreError::Config(format!("failed to serialize bookmark index: {e}")))?;
        write_atomic(&self.index_path(), &index_json)?;
        Ok(true)
    }

    fn read_index(&self) -> Result<Vec<BookmarkMeta>, CoreError> {
        let path = self.index_path();
        let data = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(CoreError::Io(err.to_string())),
        };
        serde_json::from_str(&data)
            .map_err(|e| CoreError::Config(format!("invalid bookmark index JSON: {e}")))
    }

    fn index_path(&self) -> PathBuf {
        self.dir.join(INDEX_FILE)
    }

    fn article_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }
}

pub fn estimate_word_count(page: &ExtractedPage) -> usize {
    let mut words = 0usize;
    for block in &page.content {
        match block {
            ContentBlock::Heading { text, .. }
            | ContentBlock::Paragraph { text }
            | ContentBlock::Quote { text }
            | ContentBlock::CodeBlock { text } => {
                words += text.split_whitespace().count();
            }
            ContentBlock::List { items } => {
                for item in items {
                    words += item.split_whitespace().count();
                }
            }
            ContentBlock::ImagePlaceholder { .. } => {}
        }
    }
    words
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn generate_bookmark_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = BOOKMARK_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("bm-{nanos:x}-{seq}")
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| CoreError::Io(e.to_string()))?;
    }
    let seq = BOOKMARK_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
    let mut file = open_private_tmp(&tmp)?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            CoreError::Io(e.to_string())
        })?;
    drop(file);
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        CoreError::Io(e.to_string())
    })
}

fn open_private_tmp(path: &Path) -> Result<File, CoreError> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path).map_err(|e| CoreError::Io(e.to_string()))
}
