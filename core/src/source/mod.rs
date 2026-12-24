//! Content sources. A source turns a website (or API) into [`MangaInfo`],
//! [`ChapterInfo`] and [`PageInfo`] values. Three implementations exist:
//!
//! * [`declarative`] – pure CSS-selector rules, no code
//! * [`script`] + [`js`]   – QuickJS scripts
//! * [`script`] + [`wasm`] – WebAssembly modules

pub mod declarative;
pub mod extensions;
pub mod js;
pub mod script;
pub mod wasm;

use async_trait::async_trait;

use crate::error::Result;
use crate::filters::{Filter, FilterSelection};
use crate::models::*;

#[async_trait]
pub trait Source: Send + Sync {
    fn info(&self) -> SourceInfo;
    async fn popular(&self, page: u32) -> Result<MangasPage>;
    async fn latest(&self, page: u32) -> Result<MangasPage>;
    async fn search(&self, query: &str, page: u32) -> Result<MangasPage>;
    async fn details(&self, url: &str) -> Result<MangaInfo>;
    async fn chapters(&self, url: &str) -> Result<Vec<ChapterInfo>>;
    async fn pages(&self, chapter_url: &str) -> Result<Vec<PageInfo>>;

    /// JavaScript run in the signed-in site page that returns the account's lists.
    async fn account_script(&self) -> Result<Option<String>> {
        Ok(None)
    }

    /// Picks the titles of this source out of the links of a page.
    async fn resolve_links(&self, _links: &[PageLink]) -> Result<Vec<ImportItem>> {
        Ok(Vec::new())
    }

    /// Filters the source offers in Browse. Sources written before filters existed have none.
    async fn filters(&self) -> Result<Vec<Filter>> {
        Ok(Vec::new())
    }

    /// Search with filter selections. Without filter support the selections are ignored.
    async fn search_filtered(&self, query: &str, page: u32, _filters: &[FilterSelection]) -> Result<MangasPage> {
        self.search(query, page).await
    }
}

/// Best-effort chapter number from a title such as "Vol.2 Chapter 12.5: Foo".
pub fn parse_chapter_number(name: &str) -> f64 {
    let lower = name.to_lowercase();
    let find_after = |marker: &str| -> Option<f64> {
        let idx = lower.find(marker)? + marker.len();
        leading_number(&lower[idx..])
    };
    find_after("chapter")
        .or_else(|| find_after("ch."))
        .or_else(|| find_after("ch "))
        .or_else(|| find_after("#"))
        .or_else(|| {
            lower
                .char_indices()
                .find(|(_, c)| c.is_ascii_digit())
                .and_then(|(i, _)| leading_number(&lower[i..]))
        })
        .unwrap_or(-1.0)
}

fn leading_number(s: &str) -> Option<f64> {
    let s = s.trim_start_matches([' ', '.', ':', '-']);
    let mut end = 0;
    let mut seen_dot = false;
    for (i, c) in s.char_indices() {
        if c.is_ascii_digit() {
            end = i + 1;
        } else if c == '.' && !seen_dot && end > 0 {
            seen_dot = true;
        } else {
            break;
        }
    }
    s[..end].parse().ok()
}

/// Parses epoch seconds/millis or an ISO date (`YYYY-MM-DD…`) into epoch millis.
pub fn parse_date_ms(text: &str) -> i64 {
    let t = text.trim();
    if let Ok(n) = t.parse::<i64>() {
        return if n < 100_000_000_000 { n * 1000 } else { n };
    }
    let b = t.as_bytes();
    if b.len() >= 10 && b[4] == b'-' && b[7] == b'-' {
        let y = t[0..4].parse::<i64>();
        let m = t[5..7].parse::<i64>();
        let d = t[8..10].parse::<i64>();
        if let (Ok(y), Ok(m), Ok(d)) = (y, m, d) {
            return days_from_civil(y, m, d) * 86_400_000;
        }
    }
    0
}

// Howard Hinnant's civil-date algorithm.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_numbers() {
        assert_eq!(parse_chapter_number("Chapter 12.5: Foo"), 12.5);
        assert_eq!(parse_chapter_number("Vol.2 Ch.7"), 7.0);
        assert_eq!(parse_chapter_number("Episode 3"), 3.0);
        assert_eq!(parse_chapter_number("Prologue"), -1.0);
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date_ms("1970-01-02"), 86_400_000);
        assert_eq!(parse_date_ms("2024-01-01T10:00:00Z"), 1_704_067_200_000);
        assert_eq!(parse_date_ms("1700000000"), 1_700_000_000_000);
        assert_eq!(parse_date_ms("yesterday"), 0);
    }
}
