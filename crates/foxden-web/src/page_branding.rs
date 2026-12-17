//! `PageBranding`: the server's branding as pages show it (P23.8k,
//! jellyfin-web's `CustomCss` component and login disclaimer): the
//! custom CSS, inlined in every page's head, and the login disclaimer,
//! markdown rendered to HTML. A middleware on the page routes reads it
//! from the API (`/Branding/Configuration`) once per request.

use std::sync::Arc;

use axum::extract::Request;
use axum::extract::State;
use axum::middleware::Next;
use axum::response::Response;
use foxden_model::generated::objects::BrandingOptionsDto;
use pulldown_cmark::CowStr;
use pulldown_cmark::Event;
use pulldown_cmark::Options;
use pulldown_cmark::Parser;
use pulldown_cmark::Tag;

use crate::caller::Caller;
use crate::web_state::WebState;

/// The link schemes a disclaimer may use (others link nowhere).
const LINK_SCHEMES: [&str; 3] = ["http", "https", "mailto"];

/// The branding a page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageBranding {
    /// The custom CSS, safe to put in a `<style>` element.
    css: String,
    /// The login disclaimer as HTML; `None` when there is none.
    disclaimer: Option<String>,
}

impl PageBranding {
    pub fn from_options(options: &BrandingOptionsDto) -> Self {
        // `</` would end the style element (Leptos does not escape its
        // text); `<\/` reads the same to CSS.
        let css = options
            .custom_css
            .as_deref()
            .unwrap_or_default()
            .trim()
            .replace("</", "<\\/");
        let disclaimer = options
            .login_disclaimer
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(disclaimer_html);
        Self { css, disclaimer }
    }

    pub fn css(&self) -> &str {
        &self.css
    }

    pub fn disclaimer(&self) -> Option<&str> {
        self.disclaimer.as_deref()
    }
}

/// Middleware on the page routes: the branding, for `Caller::branding`.
/// A failed read leaves pages unbranded.
pub async fn attach(
    State(state): State<WebState>,
    caller: Caller,
    mut request: Request,
    next: Next,
) -> Response {
    let options: Option<BrandingOptionsDto> =
        state.api.get(&caller, "/Branding/Configuration").await.ok();
    if let Some(options) = options {
        let branding = Arc::new(PageBranding::from_options(&options));
        request.extensions_mut().insert(branding);
    }
    next.run(request).await
}

/// `markdown` as HTML, as jellyfin-web's login page renders it
/// (markdown-it, then DOMPurify), except that HTML in it shows as text
/// instead of being sanitized; links open in a new tab, and only web
/// and mail links lead anywhere.
pub fn disclaimer_html(markdown: &str) -> String {
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES;
    let events = Parser::new_ext(markdown, options).map(|event| match event {
        Event::Html(html) | Event::InlineHtml(html) => Event::Text(html),
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Link {
            link_type,
            dest_url: safe_link(dest_url),
            title,
            id,
        }),
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Image {
            link_type,
            dest_url: safe_link(dest_url),
            title,
            id,
        }),
        other => other,
    });
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, events);
    // Raw HTML became text above, so every `<a href` is a link's.
    html.replace(
        "<a href=",
        "<a target=\"_blank\" rel=\"noopener noreferrer\" href=",
    )
}

/// `url` when it is relative or has an allowed scheme, else empty.
fn safe_link(url: CowStr<'_>) -> CowStr<'_> {
    let scheme_end = url.find(':');
    let path_start = url.find(['/', '?', '#']);
    let scheme = match (scheme_end, path_start) {
        (Some(colon), Some(path)) if colon > path => None,
        (Some(colon), _) => Some(&url[..colon]),
        (None, _) => None,
    };
    let allowed = scheme.is_none_or(|scheme| {
        LINK_SCHEMES
            .iter()
            .any(|allowed| scheme.trim().eq_ignore_ascii_case(allowed))
    });
    if allowed { url } else { CowStr::Borrowed("") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_renders_and_html_shows_as_text() {
        let html = disclaimer_html(
            "**Private** server. <script>alert(1)</script>\n\n[Rules](https://example.org/rules)",
        );
        assert!(html.contains("<strong>Private</strong>"), "{html}");
        assert!(html.contains("&lt;script&gt;"), "{html}");
        assert!(!html.contains("<script"), "{html}");
        assert!(
            html.contains(
                "<a target=\"_blank\" rel=\"noopener noreferrer\" href=\"https://example.org/rules\">Rules</a>"
            ),
            "{html}"
        );
    }

    #[test]
    fn only_web_and_mail_links_lead_anywhere() {
        let html = disclaimer_html(
            "[a](javascript:alert(1)) [b](JAVASCRIPT:x) [c](/web/about) [d](mailto:x@example.org)",
        );
        assert!(!html.contains("javascript"), "{html}");
        assert!(!html.contains("JAVASCRIPT"), "{html}");
        assert!(html.contains("href=\"/web/about\""), "{html}");
        assert!(html.contains("href=\"mailto:x@example.org\""), "{html}");
    }

    #[test]
    fn css_cannot_end_its_style_element() {
        let options = BrandingOptionsDto {
            custom_css: Some(" body { color: red } </style><script>x</script> ".to_owned()),
            login_disclaimer: Some("  ".to_owned()),
            splashscreen_enabled: false,
        };
        let branding = PageBranding::from_options(&options);
        assert_eq!(
            branding.css(),
            "body { color: red } <\\/style><script>x<\\/script>"
        );
        assert_eq!(branding.disclaimer(), None);
    }
}
