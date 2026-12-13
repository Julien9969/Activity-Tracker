//! Website tracking from browser window titles (roadmap item 22).
//!
//! The roadmap scopes this item to "a unit-tested parser extracts domains
//! from browser window titles"; browser extensions are out of scope and no
//! collector wiring exists yet. This module is the pure parsing half of
//! that — no window enumeration, no database, no Tauri commands — so the
//! semantics are unit-testable and future wiring can compose two
//! independent pieces:
//!
//! - [`is_browser_app`] decides whether an app name looks like a browser,
//!   so website tracking can be gated to browser windows only.
//! - [`extract_website_domain`] pulls a domain-shaped token out of a
//!   window title. Browsers do not put the URL in the title by default,
//!   but many titles mention their own site ("example.com — Example
//!   Domain", "GitHub · github.com"), so the parser scans for
//!   domain-shaped tokens wherever they appear.
//!
//! The domain match is a heuristic, not RFC 1035 validation: a title that
//! mentions "file.txt" looks like a domain to any title parser, and
//! non-ASCII titles are rejected rather than guessed at (ASCII only). The
//! tests pin the accepted shape; the limitations are recorded in
//! DECISIONS.md.

/// App-name tokens that mark a browser window. Matched as whole tokens
/// (an app name is split on non-alphanumeric characters), case-insensitively,
/// so "Microsoft Edge" matches via "edge" but an app called "Ledger" does
/// not match via the substring "edge".
const BROWSER_TOKENS: &[&str] = &[
    "firefox", "chrome", "chromium", "edge", "brave", "opera", "vivaldi", "tor",
];

/// True when `app_name` looks like a browser: any punctuation- or
/// whitespace-separated token of the name equals one of [`BROWSER_TOKENS`].
pub fn is_browser_app(app_name: &str) -> bool {
    app_name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| BROWSER_TOKENS.contains(&token.to_ascii_lowercase().as_str()))
}

/// The first domain-shaped token in `title`, lowercased and with a single
/// leading `www.` label stripped, or `None` when the title contains none.
/// A token is domain-shaped when it is a run of ASCII letters, digits,
/// dots and hyphens with at least two dot-separated labels, each label
/// non-empty and neither starting nor ending with a hyphen, and a final
/// (TLD) label of at least two ASCII letters — which rejects IP addresses
/// ("192.168.1.1") and version numbers ("2.5.1").
pub fn extract_website_domain(title: &str) -> Option<String> {
    let mut found: Option<String> = None;
    let mut run = String::new();
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' {
            run.push(ch.to_ascii_lowercase());
        } else {
            found = found.or_else(|| domain_from_run(&run));
            run.clear();
        }
    }
    found.or_else(|| domain_from_run(&run))
}

/// Validate one whitespace-free run of candidate characters as a domain.
fn domain_from_run(run: &str) -> Option<String> {
    let run = run.trim_matches(|c| c == '.' || c == '-');
    if run.is_empty() {
        return None;
    }
    let labels: Vec<&str> = run.split('.').collect();
    if labels.len() < 2 {
        return None;
    }
    for label in &labels {
        let well_formed = !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !well_formed {
            return None;
        }
    }
    let tld = labels[labels.len() - 1];
    if tld.len() < 2 || !tld.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let joined = labels.join(".");
    Some(joined.strip_prefix("www.").unwrap_or(&joined).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_browser_app_names() {
        for name in [
            "Mozilla Firefox",
            "Google Chrome",
            "Chromium",
            "Microsoft Edge",
            "Brave",
            "Tor Browser",
            "Vivaldi",
            "Opera",
            "firefox",
        ] {
            assert!(is_browser_app(name), "{name} should be a browser");
        }
    }

    #[test]
    fn rejects_non_browser_app_names() {
        for name in [
            "Visual Studio Code",
            "Code",
            "Ledger",
            "Bravery",
            "Knowledge",
            "Microsoft Excel",
            "",
        ] {
            assert!(!is_browser_app(name), "{name} should not be a browser");
        }
    }

    #[test]
    fn extracts_domain_mentioned_in_title() {
        assert_eq!(
            extract_website_domain("Example Domain - example.com"),
            Some("example.com".to_string())
        );
        assert_eq!(
            extract_website_domain("example.com — Example Domain"),
            Some("example.com".to_string())
        );
    }

    #[test]
    fn handles_subdomains_www_and_case() {
        assert_eq!(
            extract_website_domain("Visit www.EXAMPLE.com today"),
            Some("example.com".to_string())
        );
        assert_eq!(
            extract_website_domain("sub.domain.example.co.uk page"),
            Some("sub.domain.example.co.uk".to_string())
        );
    }

    #[test]
    fn keeps_hyphenated_labels() {
        assert_eq!(
            extract_website_domain("Read the my-site.com docs"),
            Some("my-site.com".to_string())
        );
    }

    #[test]
    fn ignores_browser_suffix_titles() {
        assert_eq!(extract_website_domain("Page Title - Mozilla Firefox"), None);
        assert_eq!(extract_website_domain("New Tab - Google Chrome"), None);
        assert_eq!(extract_website_domain("Untitled - Microsoft Edge"), None);
    }

    #[test]
    fn ignores_versions_ips_and_plain_text() {
        assert_eq!(extract_website_domain("App version 2.5.1 released"), None);
        assert_eq!(extract_website_domain("192.168.1.1 admin login"), None);
        assert_eq!(
            extract_website_domain("GitHub · Build and ship software"),
            None
        );
        assert_eq!(extract_website_domain(""), None);
    }

    #[test]
    fn extracts_from_urls_and_emails() {
        assert_eq!(
            extract_website_domain("See https://github.com/org for details"),
            Some("github.com".to_string())
        );
        assert_eq!(
            extract_website_domain("EMAIL info@example.com sent"),
            Some("example.com".to_string())
        );
    }

    #[test]
    fn first_domain_wins() {
        assert_eq!(
            extract_website_domain("example.com vs test.org"),
            Some("example.com".to_string())
        );
    }

    #[test]
    fn strips_trailing_punctuation() {
        assert_eq!(
            extract_website_domain("See example.com."),
            Some("example.com".to_string())
        );
        assert_eq!(
            extract_website_domain("(example.com)"),
            Some("example.com".to_string())
        );
    }

    #[test]
    fn rejects_malformed_runs() {
        assert_eq!(extract_website_domain("ex..com page"), None);
        assert_eq!(extract_website_domain("-bad-.com"), None);
        assert_eq!(extract_website_domain("a.b.c1"), None);
    }

    /// Pins the documented heuristic limitation: a file name with a
    /// real-TLD extension looks like a domain to any title parser.
    #[test]
    fn file_extension_is_a_known_false_positive() {
        assert_eq!(
            extract_website_domain("Download file.txt now"),
            Some("file.txt".to_string())
        );
    }
}
