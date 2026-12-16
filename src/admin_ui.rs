//! Static admin page served from `GET /admin/ui`.
//!
//! The page is public: it holds no secrets, and it never reads D1, KV, or Worker
//! secrets. It only calls the existing `/admin/*` endpoints, which keep requiring
//! `ADMIN_KEY` (and their rate limit) for every request it makes.

/// Route path of the page.
pub const PATH: &str = "/admin/ui";

/// The page itself, inlined at compile time so serving needs no storage access.
pub const HTML: &str = include_str!("admin_ui.html");

/// Size budget for the page; a build-time unit test enforces it.
pub const MAX_BYTES: usize = 20 * 1024;

const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; script-src 'self' 'unsafe-inline'; \
     style-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; \
     base-uri 'none'; form-action 'none'";

/// Response headers for [`PATH`], as plain data so they stay testable natively.
pub fn headers() -> Vec<(&'static str, &'static str)> {
    vec![
        ("content-type", "text/html; charset=utf-8"),
        ("content-security-policy", CONTENT_SECURITY_POLICY),
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cache-control", "public, max-age=3600"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(name: &str) -> Option<&'static str> {
        headers()
            .into_iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    }

    #[test]
    fn serves_hardened_headers() {
        assert_eq!(header("content-type"), Some("text/html; charset=utf-8"));
        let csp = header("content-security-policy").unwrap();
        for directive in [
            "default-src 'none'",
            "script-src 'self' 'unsafe-inline'",
            "style-src 'self' 'unsafe-inline'",
            "connect-src 'self'",
            "frame-ancestors 'none'",
            "base-uri 'none'",
            "form-action 'none'",
        ] {
            assert!(csp.contains(directive), "{directive}");
        }
        assert_eq!(header("x-frame-options"), Some("DENY"));
        assert_eq!(header("x-content-type-options"), Some("nosniff"));
        assert_eq!(header("referrer-policy"), Some("no-referrer"));
        assert_eq!(header("cache-control"), Some("public, max-age=3600"));
        assert_eq!(headers().len(), 6);
    }

    #[test]
    fn page_is_small_self_contained_and_carries_no_credentials() {
        assert!(HTML.starts_with("<!doctype html>"));
        assert!(HTML.len() <= MAX_BYTES, "{} bytes", HTML.len());
        assert!(HTML.contains("type=\"password\""));
        assert!(HTML.contains("authorization: 'Bearer ' + adminKey"));
        assert!(HTML.contains("Gateway keys"));
        assert!(HTML.contains("/admin/gateway-keys"));
        assert!(HTML.contains("Fetch models"));
        assert!(HTML.contains("sync-models"));
        assert!(!HTML.contains("localStorage") && !HTML.contains("sessionStorage"));
        // No external fetch of any kind, and no inline HTML injection of API data.
        assert!(!HTML.contains("http://") && !HTML.contains("https://"));
        assert!(!HTML.contains("innerHTML"));
        // No hardcoded credential shape: known prefixes or a long token-like run.
        assert!(!HTML.contains("sk-") && !HTML.contains("AKIA"));
        let long_run = HTML
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .any(|run| run.len() >= 40);
        assert!(!long_run);
    }
}
