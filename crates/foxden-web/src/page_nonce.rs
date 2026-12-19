//! `PageNonce`: the nonce a page's inline `<script>` and `<style>`
//! elements carry, and the Content-Security-Policy that allows only those
//! (plus the client's own files).
//!
//! The nonce is a keyed hash of the page rendered with a placeholder in
//! its place (HMAC-SHA256 under a key made at start). The same page
//! keeps the same nonce, so its `ETag` still matches and a 304 keeps the
//! cached page and the policy in step; any injected markup changes the
//! page and so the nonce, which cannot be predicted without the key.

use std::sync::OnceLock;

use leptos::nonce::Nonce;
use uuid::Uuid;

/// What pages are rendered with where the nonce goes, made once per run:
/// every occurrence is filled in, so it must not be known outside the
/// server (markup injected with a fixed placeholder would get the nonce).
fn placeholder_text() -> &'static str {
    static PLACEHOLDER: OnceLock<String> = OnceLock::new();
    PLACEHOLDER.get_or_init(|| format!("foxden-nonce-{}", Uuid::new_v4().simple()))
}

/// A page's nonce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageNonce(String);

impl PageNonce {
    /// The nonce to provide while rendering: the placeholder.
    #[must_use]
    pub fn placeholder() -> Nonce {
        Nonce::from_value(placeholder_text())
    }

    /// The nonce of `html` (rendered with the placeholder), and the page
    /// with it filled in.
    #[must_use]
    pub fn seal(html: &str) -> (Self, String) {
        use hmac::KeyInit;
        use hmac::Mac;
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(key())
            .expect("HMAC accepts keys of any length");
        mac.update(html.as_bytes());
        let digest = mac.finalize().into_bytes();
        let mut nonce = String::with_capacity(32);
        for byte in digest.iter().take(16) {
            nonce.push_str(&format!("{byte:02x}"));
        }
        let page = html.replace(placeholder_text(), &nonce);
        (Self(nonce), page)
    }

    /// The policy: scripts and styles from the client's files or with
    /// this nonce, WASM compiled, `style` attributes (layout values, no
    /// script), images and media from the server or made in the page,
    /// nothing else from elsewhere; framed only by the client. Forms are
    /// not limited: a sign-in form is sent on to the identity provider.
    #[must_use]
    pub fn policy(&self) -> String {
        let nonce = &self.0;
        format!(
            "default-src 'self'; \
             script-src 'self' 'nonce-{nonce}' 'wasm-unsafe-eval'; \
             style-src 'self' 'nonce-{nonce}'; \
             style-src-attr 'unsafe-inline'; \
             img-src 'self' data: blob:; \
             media-src 'self' blob:; \
             font-src 'self' data:; \
             connect-src 'self'; \
             object-src 'none'; \
             base-uri 'self'; \
             frame-ancestors 'self'"
        )
    }
}

/// The key, made once per run.
fn key() -> &'static [u8] {
    static KEY: OnceLock<Vec<u8>> = OnceLock::new();
    KEY.get_or_init(|| {
        let mut key = Uuid::new_v4().as_bytes().to_vec();
        key.extend_from_slice(Uuid::new_v4().as_bytes());
        key
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_page_keeps_its_nonce() {
        let placeholder = placeholder_text();
        let page = format!("<script nonce=\"{placeholder}\">go()</script>");
        let (first, sealed) = PageNonce::seal(&page);
        let (again, _) = PageNonce::seal(&page);
        assert_eq!(first, again, "the same page");
        assert_eq!(first.0.len(), 32, "{first:?}");
        assert!(
            sealed.contains(&format!("nonce=\"{}\"", first.0)),
            "{sealed}"
        );
        assert!(!sealed.contains(placeholder), "{sealed}");
        assert!(
            !placeholder.contains("3c9e51b0a7d24f68"),
            "not the placeholder that was public"
        );
        let (other, _) = PageNonce::seal(&format!("{page}<p>injected</p>"));
        assert_ne!(first, other, "another page");
        assert!(
            first.policy().contains(&format!("'nonce-{}'", first.0)),
            "{}",
            first.policy()
        );
    }
}
