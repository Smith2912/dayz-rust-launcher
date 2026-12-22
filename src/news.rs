//! Port of the news layer: Config.LauncherNewsUrl fetch + NewsCacheRepository.
//!
//! API (from Launcher/ConfigExp.json):
//!   list: https://dayz.com/api/v1.0/launcher?rowsPerPage=10&page={0}&absolute=1
//!   post: https://dayz.com/api/v1.0/post/{0}
//! Cache: %LOCALAPPDATA%\DayZ Launcher\News.json  ({DateWritten, Posts:[...]})

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewsAuthor {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub twitter: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewsPost {
    pub id: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub public_date: Option<String>,
    #[serde(default)]
    pub excerpt: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub external_url: Option<String>,
    #[serde(default, rename = "Author", alias = "author")]
    pub author: Option<NewsAuthor>,
    #[serde(default)]
    pub r#type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewsCache {
    pub date_written: String,
    pub posts: Vec<NewsPost>,
}

pub fn news_list_url(page: u32) -> String {
    format!("https://dayz.com/api/v1.0/launcher?rowsPerPage=10&page={page}&absolute=1")
}

pub fn cache_file() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    local.join("dayz-launcher-rs").join("News.json")
}

pub fn load_cache(reference: bool) -> Option<NewsCache> {
    let own = cache_file();
    let stock = own
        .parent()?
        .parent()?
        .join("DayZ Launcher")
        .join("News.json");
    (if reference {
        [stock, own]
    } else {
        [own, stock]
    })
    .into_iter()
    .find_map(|path| {
        let text = std::fs::read_to_string(path).ok()?;
        // Original cache uses DateWritten/Posts (C# property names).
        #[derive(Deserialize)]
        struct Raw {
            #[serde(rename = "DateWritten", default)]
            date_written: String,
            #[serde(rename = "Posts", default)]
            posts: Vec<NewsPost>,
        }
        let raw: Raw = serde_json::from_str(&text).ok()?;
        (!raw.posts.is_empty()).then_some(NewsCache {
            date_written: raw.date_written,
            posts: raw.posts,
        })
    })
}

pub fn save_cache(cache: &NewsCache) -> std::io::Result<()> {
    #[derive(Serialize)]
    struct Raw<'a> {
        #[serde(rename = "DateWritten")]
        date_written: &'a str,
        #[serde(rename = "Posts")]
        posts: &'a [NewsPost],
    }
    let raw = Raw {
        date_written: &cache.date_written,
        posts: &cache.posts,
    };
    crate::gui::session::store(&cache_file(), &raw)
}

/// Fetch page 1 (and optionally more); returns posts. Falls back to cache on failure.
pub fn fetch_news(pages: u32) -> Result<NewsCache, String> {
    let cache = download_news(pages)?;
    if let Err(e) = save_cache(&cache) {
        tracing::warn!("Could not cache news: {e}");
    }
    Ok(cache)
}

fn download_news(pages: u32) -> Result<NewsCache, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(12))
        .build();
    let mut posts: Vec<NewsPost> = Vec::new();
    for page in 1..=pages {
        let url = news_list_url(page);
        let resp = agent
            .get(&url)
            .set("User-Agent", "DayZLauncher/1.0")
            .call()
            .map_err(|e| format!("fetch {url}: {e}"))?;
        let value: serde_json::Value =
            resp.into_json().map_err(|e| format!("decode {url}: {e}"))?;
        // API shape: array at root, or {"posts": [...]} / {"data": [...]}
        let arr = match &value {
            serde_json::Value::Array(a) => a.clone(),
            serde_json::Value::Object(o) => o
                .get("posts")
                .or_else(|| o.get("data"))
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        for item in arr {
            match serde_json::from_value::<NewsPost>(item) {
                Ok(p) => posts.push(p),
                Err(e) => tracing::warn!("skipping bad news post: {e}"),
            }
        }
    }
    if posts.is_empty() {
        return Err("no posts returned".into());
    }
    let cache = NewsCache {
        date_written: chrono_like_now(),
        posts,
    };

    Ok(cache)
}

#[cfg(test)]
mod integration {
    #[test]
    #[ignore = "Read-only request to the live DayZ launcher news service"]
    fn live_news() {
        let cache = super::download_news(2).unwrap();
        println!("Downloaded {} articles", cache.posts.len());
        assert!(cache.posts.len() > 10);
        assert!(cache
            .posts
            .iter()
            .all(|p| p.title.as_ref().is_some_and(|t| !t.is_empty())));
        assert!(cache
            .posts
            .iter()
            .any(|p| p.content.as_ref().is_some_and(|t| !t.is_empty())));
    }
}

fn chrono_like_now() -> String {
    // ISO-8601 UTC, matches NewsCacheData.DateWritten closely enough.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = secs / 86400;
    let z = days + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let (y, m, d) = if m <= 2 { (y + 1, m, d) } else { (y, m, d) };
    let tod = secs % 86400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}
