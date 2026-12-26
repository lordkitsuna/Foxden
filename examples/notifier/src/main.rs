//! `example-notifier <server address>`, the API key in
//! `JELLYFIN_API_KEY` (an administrator makes one on the dashboard's API
//! keys page). Then set its chat webhook on the dashboard's Plugins page.

use anyhow::Context;
use example_notifier::Notifier;
use example_notifier::Options;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    let server = std::env::args()
        .nth(1)
        .context("usage: example-notifier <server address, e.g. http://localhost:8096>")?;
    let api_key = std::env::var("JELLYFIN_API_KEY").context("JELLYFIN_API_KEY is not set")?;
    let options = Options::try_new(&server, api_key)?;
    // The TLS provider for HTTPS and WSS.
    #[expect(
        deprecated,
        reason = "ring lacks post-quantum key exchange; kept, docs/pitfalls.md"
    )]
    let _ = rustls::crypto::ring::default_provider().install_default();
    Notifier::new(options)?
        .run(|| tracing::info!("following the server's events"))
        .await
}
