//! Finding internet radio stations in the community directory at
//! radio-browser.info (free, no account). Only the search words are sent.

use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Found {
    pub stationuuid: String,
    pub name: String,
    pub url: String,
    pub url_resolved: String,
    pub homepage: String,
    pub country: String,
    pub codec: String,
    pub bitrate: u32,
    pub tags: String,
}

impl Found {
    /// The address to play (the directory resolves playlists for us).
    pub fn stream(&self) -> &str {
        if self.url_resolved.is_empty() { &self.url } else { &self.url_resolved }
    }

    /// "Sweden · MP3 128 kbps · jazz, soul"
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.country.is_empty() {
            parts.push(self.country.clone());
        }
        let codec = match (self.codec.as_str(), self.bitrate) {
            ("" | "UNKNOWN", 0) => String::new(),
            ("" | "UNKNOWN", b) => format!("{b} kbps"),
            (c, 0) => c.to_string(),
            (c, b) => format!("{c} {b} kbps"),
        };
        if !codec.is_empty() {
            parts.push(codec);
        }
        let tags: Vec<&str> = self.tags.split(',').map(str::trim).filter(|t| !t.is_empty()).take(3).collect();
        if !tags.is_empty() {
            parts.push(tags.join(", "));
        }
        parts.join(" · ")
    }
}

const BASE: &str = "https://all.api.radio-browser.info/json";

fn get(http: &reqwest::blocking::Client, url: &str) -> Result<Vec<Found>> {
    Ok(http.get(url).send()?.error_for_status()?.json()?)
}

/// Popular stations for an empty query; otherwise stations whose name or
/// tags match, most listened first.
pub fn search(query: &str) -> Result<Vec<Found>> {
    // a generic client name: nothing about the user goes out
    let http = reqwest::blocking::Client::builder().user_agent("Resonance/0.1").timeout(Duration::from_secs(12)).build()?;
    let q = query.trim();
    let mut out = if q.is_empty() {
        get(&http, &format!("{BASE}/stations/topclick/40?hidebroken=true"))?
    } else {
        let enc = urlencoding::encode(q);
        let mut list = get(&http, &format!("{BASE}/stations/search?name={enc}&limit=40&hidebroken=true&order=clickcount&reverse=true"))?;
        if list.len() < 20 {
            // genres ("jazz", "lofi") live in the tags
            let by_tag =
                get(&http, &format!("{BASE}/stations/search?tag={enc}&limit=30&hidebroken=true&order=clickcount&reverse=true")).unwrap_or_default();
            for s in by_tag {
                if !list.iter().any(|x| x.stationuuid == s.stationuuid) {
                    list.push(s);
                }
            }
        }
        list
    };
    out.retain(|s| !s.name.trim().is_empty() && (s.stream().starts_with("http://") || s.stream().starts_with("https://")));
    Ok(out)
}
