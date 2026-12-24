//! User-selected site domain (mirror) of a source.
//!
//! Extensions keep their hard-coded hosts; when the user picks another domain the core rewrites
//! those hosts on the way out (requests, image URLs) and restores the original one in title and
//! chapter URLs, so library entries stay the same whatever mirror is in use.

/// Setting that stores the chosen domain of a source.
pub fn setting_key(source_id: &str) -> String {
    format!("domain.{source_id}")
}

/// Host (with an explicit non-default port) of an `http(s)` URL.
pub fn host_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let host = u.host_str()?.to_ascii_lowercase();
    Some(match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    })
}

/// Turns what a user types (`senkuro.me`, `https://Site.org/path`, `реманга.орг`) into a bare host.
/// IDN names become punycode. `None` when it is not a usable domain.
pub fn normalize(input: &str) -> Option<String> {
    let t = input.trim();
    if t.is_empty() || t.chars().any(char::is_whitespace) {
        return None;
    }
    let url = if t.contains("://") {
        t.to_string()
    } else {
        format!("https://{t}")
    };
    let parsed = url::Url::parse(&url).ok()?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = host_of(&url)?;
    let name = host.split(':').next().unwrap_or_default();
    (name.contains('.') && !name.starts_with('.') && !name.ends_with('.')).then_some(host)
}

#[derive(Debug, Clone)]
pub struct Rewrite {
    /// Hosts the extension may use on its own (manifest `base_url` and `domains`), longest first.
    from: Vec<String>,
    /// Host of the manifest `base_url`.
    primary: String,
    /// The user's choice.
    to: String,
}

impl Rewrite {
    pub fn new(base_url: &str, domains: &[String], to: &str) -> Option<Self> {
        let primary = host_of(base_url)?;
        let to = normalize(to)?;
        let mut from: Vec<String> = domains.iter().filter_map(|d| normalize(d)).collect();
        from.push(primary.clone());
        from.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        from.dedup();
        Some(Self { from, primary, to })
    }

    /// Replaces the host of an absolute `http(s)` URL with what `pick` returns.
    fn map(url: &str, pick: impl Fn(&str) -> Option<String>) -> String {
        let Some((scheme, rest)) = url.split_once("://") else {
            return url.to_string();
        };
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return url.to_string();
        }
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (host, tail) = rest.split_at(end);
        match pick(&host.to_ascii_lowercase()) {
            Some(new_host) => format!("{scheme}://{new_host}{tail}"),
            None => url.to_string(),
        }
    }

    /// Extension host -> chosen domain (sub-domains such as `api.` are kept).
    pub fn forward(&self, url: &str) -> String {
        Self::map(url, |host| {
            if self.from.iter().any(|f| f == host) {
                return Some(self.to.clone());
            }
            // an already chosen domain (or one of its sub-domains) is left alone
            if host == self.to || host.ends_with(&format!(".{}", self.to)) {
                return None;
            }
            self.from.iter().find_map(|f| {
                host.strip_suffix(f.as_str())
                    .filter(|p| p.ends_with('.'))
                    .map(|p| format!("{p}{}", self.to))
            })
        })
    }

    /// Chosen domain -> the manifest's host, for URLs that identify a title or chapter.
    pub fn restore(&self, url: &str) -> String {
        Self::map(url, |host| {
            if host == self.to {
                return Some(self.primary.clone());
            }
            host.strip_suffix(self.to.as_str())
                .filter(|p| p.ends_with('.'))
                .map(|p| format!("{p}{}", self.primary))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_user_input() {
        assert_eq!(normalize(" HTTPS://Senkuro.ME/manga ").as_deref(), Some("senkuro.me"));
        assert_eq!(normalize("реманга.орг").as_deref(), Some("xn--80aaig9ahr.xn--c1avg"));
        assert_eq!(normalize("localhost"), None);
        assert_eq!(normalize("two words.com"), None);
        assert_eq!(normalize("user@evil.com"), None);
        assert_eq!(normalize("ftp://site.com"), None);
    }

    #[test]
    fn rewrites_hosts_and_subdomains() {
        let r = Rewrite::new("https://senkuro.com", &[], "senkuro.me").unwrap();
        assert_eq!(
            r.forward("https://api.senkuro.com/graphql"),
            "https://api.senkuro.me/graphql"
        );
        assert_eq!(r.forward("https://senkuro.com"), "https://senkuro.me");
        // unrelated hosts, look-alikes and relative keys are untouched
        for same in ["https://mirai.senkuro.org/a.jpg", "https://notsenkuro.com/", "/manga/x"] {
            assert_eq!(r.forward(same), same);
        }
        assert_eq!(r.restore("https://senkuro.me/manga/x"), "https://senkuro.com/manga/x");
    }

    #[test]
    fn rewrites_every_known_mirror() {
        let domains = vec!["com-x.life".to_string(), "ru.com-x.life".to_string()];
        let r = Rewrite::new("https://com-x.life", &domains, "my-mirror.net").unwrap();
        assert_eq!(r.forward("https://ru.com-x.life/a?b=1"), "https://my-mirror.net/a?b=1");
        assert_eq!(r.forward("https://img.com-x.life/a"), "https://img.my-mirror.net/a");
        let r = Rewrite::new("https://com-x.life", &domains, "ru.com-x.life").unwrap();
        assert_eq!(r.forward("https://com-x.life/a"), "https://ru.com-x.life/a");
        assert_eq!(r.forward("https://ru.com-x.life/a"), "https://ru.com-x.life/a");
    }
}
