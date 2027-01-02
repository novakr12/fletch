use crate::config::WebBang;
use std::io;
#[cfg(not(target_os = "windows"))]
use std::process::Command;
use url::{Url, form_urlencoded};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BangMatch {
    pub trigger: String,
    pub name: String,
    pub query: String,
    pub url: String,
}

const BUILTIN_BANGS: &[(&str, &str, &str)] = &[
    ("!g", "Google", "https://www.google.com/search?q={query}"),
    ("!ddg", "DuckDuckGo", "https://duckduckgo.com/?q={query}"),
    (
        "!yt",
        "YouTube",
        "https://www.youtube.com/results?search_query={query}",
    ),
    ("!gh", "GitHub", "https://github.com/search?q={query}"),
    (
        "!w",
        "Wikipedia",
        "https://en.wikipedia.org/w/index.php?search={query}",
    ),
    (
        "!rs",
        "docs.rs",
        "https://docs.rs/releases/search?query={query}",
    ),
    ("!crates", "crates.io", "https://crates.io/search?q={query}"),
    (
        "!mdn",
        "MDN Web Docs",
        "https://developer.mozilla.org/en-US/search?q={query}",
    ),
    (
        "!arch",
        "Arch Wiki",
        "https://wiki.archlinux.org/index.php?search={query}",
    ),
    ("!npm", "npm", "https://www.npmjs.com/search?q={query}"),
    (
        "!maps",
        "OpenStreetMap",
        "https://www.openstreetmap.org/search?query={query}",
    ),
    (
        "!reddit",
        "Reddit",
        "https://www.reddit.com/search/?q={query}",
    ),
];

pub fn builtin_bangs() -> Vec<WebBang> {
    BUILTIN_BANGS
        .iter()
        .map(|(trigger, name, url_template)| WebBang {
            trigger: (*trigger).to_string(),
            name: (*name).to_string(),
            url_template: (*url_template).to_string(),
        })
        .collect()
}

fn encode_query(query: &str) -> String {
    // `+` only means a space in the query string, `%20` also works in the path.
    form_urlencoded::byte_serialize(query.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn origin_url(template: &str) -> String {
    let sample = template.replace("{query}", "");
    if let Ok(parsed) = Url::parse(&sample)
        && parsed.host_str().is_some()
    {
        return format!("{}/", parsed.origin().ascii_serialization());
    }
    sample
}

/// Match a bang query such as `!g rust iced`. Custom bangs override built-ins.
pub fn match_bang(input: &str, custom_bangs: &[WebBang]) -> Option<BangMatch> {
    let trimmed = input.trim();
    if !trimmed.starts_with('!') {
        return None;
    }

    let (trigger, query) = match trimmed.split_once(char::is_whitespace) {
        Some((t, q)) => (t, q.trim()),
        None => (trimmed, ""),
    };

    let matched = custom_bangs
        .iter()
        .find(|b| b.trigger.eq_ignore_ascii_case(trigger))
        .cloned()
        .or_else(|| {
            BUILTIN_BANGS
                .iter()
                .find(|(t, _, _)| t.eq_ignore_ascii_case(trigger))
                .map(|(t, name, template)| WebBang {
                    trigger: (*t).to_string(),
                    name: (*name).to_string(),
                    url_template: (*template).to_string(),
                })
        })?;

    let url = if query.is_empty() {
        origin_url(&matched.url_template)
    } else {
        matched
            .url_template
            .replace("{query}", &encode_query(query))
    };

    Some(BangMatch {
        trigger: matched.trigger,
        name: matched.name,
        query: query.to_string(),
        url,
    })
}

/// Detect whether `input` is a direct `http://`/`https://` URL or bare domain.
pub fn match_direct_url(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return None;
    }

    let starts_with = |scheme: &str| {
        trimmed
            .get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    };
    if starts_with("http://") || starts_with("https://") {
        let parsed = Url::parse(trimmed).ok()?;
        return matches!(parsed.scheme(), "http" | "https").then(|| parsed.to_string());
    }

    let host_part = trimmed.split('/').next()?;
    let host_no_port = host_part.split(':').next()?;
    if !host_no_port.contains('.') || host_no_port.starts_with('.') || host_no_port.ends_with('.') {
        return None;
    }
    let tld = host_no_port.rsplit('.').next()?;
    if tld.len() < 2 || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    if !host_no_port
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return None;
    }

    let candidate = format!("https://{trimmed}");
    let parsed = Url::parse(&candidate).ok()?;
    Some(parsed.to_string())
}

/// Open an `http://` or `https://` URL in the user's default browser.
pub fn open_url(raw: &str) -> io::Result<()> {
    let parsed = Url::parse(raw)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only http:// and https:// URLs are allowed",
        ));
    }
    let safe_url = parsed.to_string();

    #[cfg(target_os = "windows")]
    {
        crate::shell_execute_open(std::ffi::OsStr::new(&safe_url))
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        cmd.arg(&safe_url);
        crate::spawn_detached(cmd)
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let mut cmd = Command::new("xdg-open");
        cmd.arg(&safe_url);
        crate::spawn_detached(cmd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_bangs_count_and_matching() {
        assert_eq!(builtin_bangs().len(), 12);
        let m = match_bang("!g rust iced 0.14", &[]).expect("google bang");
        assert_eq!(m.name, "Google");
        assert_eq!(m.url, "https://www.google.com/search?q=rust%20iced%200.14");

        let bare = match_bang("!gh", &[]).expect("bare gh");
        assert_eq!(bare.url, "https://github.com/");
    }

    #[test]
    fn custom_bang_overrides_builtin() {
        let custom = vec![WebBang {
            trigger: "!g".to_string(),
            name: "Custom Search".to_string(),
            url_template: "https://search.local/?q={query}".to_string(),
        }];
        let m = match_bang("!G hello world", &custom).expect("override");
        assert_eq!(m.name, "Custom Search");
        assert_eq!(m.url, "https://search.local/?q=hello%20world");
    }

    #[test]
    fn a_query_in_the_url_path_keeps_its_spaces_and_plus_signs() {
        let custom = vec![WebBang {
            trigger: "!d".to_string(),
            name: "Wiktionary".to_string(),
            url_template: "https://en.wiktionary.org/wiki/{query}".to_string(),
        }];
        let m = match_bang("!d ice cream c++", &custom).expect("path bang");
        assert_eq!(
            m.url,
            "https://en.wiktionary.org/wiki/ice%20cream%20c%2B%2B"
        );
    }

    #[test]
    fn direct_url_detection_and_scheme_guard() {
        assert_eq!(
            match_direct_url("rust-lang.org"),
            Some("https://rust-lang.org/".to_string())
        );
        assert_eq!(
            match_direct_url("https://github.com/iced-rs/iced"),
            Some("https://github.com/iced-rs/iced".to_string())
        );
        assert_eq!(
            match_direct_url("HTTPS://example.com/path"),
            Some("https://example.com/path".to_string())
        );
        let port_bang = vec![WebBang {
            trigger: "!loc".to_string(),
            name: "Local".to_string(),
            url_template: "http://localhost:8080/search?q={query}".to_string(),
        }];
        assert_eq!(
            match_bang("!loc", &port_bang).expect("port bang").url,
            "http://localhost:8080/"
        );
        assert!(match_direct_url("notes.md").is_some());
        assert!(match_direct_url("file:///etc/passwd").is_none());
        assert!(match_direct_url("not a url").is_none());
        assert!(match_direct_url("računaš").is_none());
        assert!(match_direct_url("日本語のテスト").is_none());
        assert!(open_url("file:///etc/passwd").is_err());
        assert!(open_url("javascript:alert(1)").is_err());
    }
}
