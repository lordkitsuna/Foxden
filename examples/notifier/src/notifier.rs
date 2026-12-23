//! `Notifier`: the example plugin. It registers itself with its settings
//! schema, follows the server's event feed, and posts the events an
//! administrator chose to a chat webhook (`{"text": "..."}`, the shape
//! Slack, Mattermost and others take). It reads its settings again when
//! they change, pauses while disabled, and resumes the feed where it
//! left off after a lost connection.

use std::time::Duration;

use anyhow::Context;
use anyhow::bail;
use futures_util::StreamExt;
use reqwest::Client;
use reqwest::Method;
use reqwest::RequestBuilder;
use reqwest::StatusCode;
use reqwest::header;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::http::HeaderValue;

/// The plugin's own fixed id: it is how the server knows it again.
pub const PLUGIN_ID: &str = "8d3c6a51f0e44b7c9a2e5d1f4b6c7a90";
/// The version it registers (`/Plugins/{id}/{version}/...`).
pub const PLUGIN_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The first wait before trying again; it doubles up to `LONGEST_WAIT`.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// How long the feed may stay silent: the server pings every 30 seconds,
/// so after three missed pings the connection is taken for dead (a
/// half-open one never ends by itself) and opened again.
const IDLE_LIMIT: Duration = Duration::from_secs(90);

/// Where the server is and the API key an administrator made for the
/// plugin.
#[derive(Debug, Clone)]
pub struct Options {
    /// The server's address, e.g. `http://localhost:8096` (with its base
    /// URL, if it has one), without a trailing `/`.
    server: String,
    /// Sent in the `Authorization` header, never in a URL (which proxies
    /// and access logs keep).
    api_key: String,
}

impl Options {
    /// Options for the server at `server` (`http://` or `https://`).
    ///
    /// # Errors
    /// `server` is not an `http` or `https` address.
    pub fn try_new(server: &str, api_key: String) -> anyhow::Result<Self> {
        if !server.starts_with("http://") && !server.starts_with("https://") {
            bail!("the server address must start with http:// or https://");
        }
        Ok(Self {
            server: server.trim_end_matches('/').to_owned(),
            api_key,
        })
    }
}

/// The settings an administrator sets on the plugin's page.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Settings {
    /// The chat webhook to post to; nothing is posted while empty.
    target_url: String,
    /// The event types posted.
    events: Vec<String>,
    /// Put before each message.
    prefix: String,
}

/// Where to resume the feed: the server run and the last event handled.
#[derive(Debug, Clone)]
struct Resume {
    instance: String,
    after: u64,
}

/// The running plugin.
#[derive(Debug)]
pub struct Notifier {
    options: Options,
    http: Client,
    settings: Settings,
    paused: bool,
    resume: Option<Resume>,
}

impl Notifier {
    /// A plugin for the server `options` names. A rustls crypto provider
    /// must be installed (`main` installs ring's).
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn new(options: Options) -> anyhow::Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .context("building the HTTP client")?;
        Ok(Self {
            options,
            http,
            settings: Settings::default(),
            paused: false,
            resume: None,
        })
    }

    /// Registers, then follows the feed for good. Both are tried again,
    /// waiting longer each time, while the server is unreachable or the
    /// feed drops. `on_ready` runs once, when the feed is open and the
    /// settings are read: events from then on are handled.
    ///
    /// # Errors
    /// The server refuses the key or the registration.
    pub async fn run(mut self, on_ready: impl FnOnce()) -> anyhow::Result<()> {
        let mut wait = FIRST_WAIT;
        while let Err(error) = self.register().await {
            if error.downcast_ref::<Refused>().is_some() {
                return Err(error);
            }
            tracing::warn!("cannot register yet: {error:#}");
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(LONGEST_WAIT);
        }
        let mut on_ready = Some(on_ready);
        wait = FIRST_WAIT;
        loop {
            match self.follow(&mut on_ready).await {
                // It was open: start over with a short wait.
                Ok(()) => wait = FIRST_WAIT,
                Err(error) => tracing::warn!("the event feed ended: {error:#}"),
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(LONGEST_WAIT);
        }
    }

    /// `POST /foxden/Plugins`: who the plugin is and the settings it takes.
    async fn register(&self) -> anyhow::Result<()> {
        let registration = json!({
            "Id": PLUGIN_ID,
            "Name": "Chat notifier",
            "Version": PLUGIN_VERSION,
            "Description": "Posts server events to a chat webhook.",
            "Owner": "Foxden examples",
            "Category": "Notifications",
            "Settings": [
                {"Name": "TargetUrl", "Type": "String", "Label": "Chat webhook URL",
                 "Description": "Messages are posted here as {\"text\": \"...\"}.", "MaxLength": 2048},
                {"Name": "Events", "Type": "StringList", "Label": "Events to post",
                 "Default": ["ItemAdded"]},
                {"Name": "Prefix", "Type": "String", "Label": "Message prefix", "Default": "Jellyfin: "},
            ],
        });
        let request = self.api(Method::POST, "/foxden/Plugins");
        let response = json_request(request, &registration)
            .send()
            .await
            .context("registering")?;
        let status = response.status();
        if status.is_client_error() {
            return Err(Refused { status }.into());
        }
        response.error_for_status().context("registering")?;
        Ok(())
    }

    /// Reads the settings.
    async fn load_settings(&mut self) -> anyhow::Result<()> {
        let path = format!("/Plugins/{PLUGIN_ID}/Configuration");
        self.settings = self.get(&path).await.context("reading the settings")?;
        Ok(())
    }

    /// Reads whether an administrator enabled the plugin.
    async fn load_state(&mut self) -> anyhow::Result<()> {
        let plugin: Value = self
            .get(&format!("/foxden/Plugins/{PLUGIN_ID}"))
            .await
            .context("reading the plugin's state")?;
        self.paused = plugin["Enabled"] == false;
        Ok(())
    }

    /// One connection to the feed, until it ends.
    async fn follow(&mut self, on_ready: &mut Option<impl FnOnce()>) -> anyhow::Result<()> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;

        let mut url = reqwest::Url::parse(&format!("{}/foxden/Events", self.websocket_base()))
            .context("the feed's address")?;
        if let Some(resume) = &self.resume {
            url.query_pairs_mut()
                .append_pair("Instance", &resume.instance)
                .append_pair("After", &resume.after.to_string());
        }
        let mut request = url.as_str().into_client_request()?;
        let token = format!("MediaBrowser Token=\"{}\"", self.options.api_key);
        request
            .headers_mut()
            .insert(header::AUTHORIZATION, HeaderValue::from_str(&token)?);
        let (mut socket, _) = tokio_tungstenite::connect_async(request).await?;
        let Some(hello) = next_message(&mut socket, IDLE_LIMIT).await? else {
            bail!("the feed closed before saying hello");
        };
        let hello: Value = serde_json::from_str(hello?.to_text()?).context("reading Hello")?;
        let instance = hello["Data"]["Instance"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let last = hello["Data"]["LastSequence"].as_u64().unwrap_or_default();
        // Within the same run the server now replays the kept events after
        // `after`, and handling them moves it on. (A plugin with a narrow
        // `Types` would also move it to `last` once the replay is through,
        // never before: a drop during the replay would lose the rest.) A new
        // run starts after `last`.
        let after = match self.resume.take() {
            Some(resume) if resume.instance == instance => resume.after,
            _ => last,
        };
        self.resume = Some(Resume { instance, after });
        // Read after the feed is open, so no change can slip between. This
        // also covers `Hello`'s `Missed`: whatever was lost, the settings
        // and state are read afresh.
        self.load_settings().await?;
        self.load_state().await?;
        if let Some(ready) = on_ready.take() {
            ready();
        }
        while let Some(message) = next_message(&mut socket, IDLE_LIMIT).await? {
            let Message::Text(text) = message? else {
                continue;
            };
            match serde_json::from_str::<Value>(&text) {
                Ok(event) => self.handle(&event).await?,
                Err(error) => tracing::warn!("skipped a message that is not JSON: {error}"),
            }
        }
        Ok(())
    }

    /// One event from the feed. An error ends the connection; connecting
    /// again reads the settings afresh.
    async fn handle(&mut self, event: &Value) -> anyhow::Result<()> {
        let kind = event["Type"].as_str().unwrap_or_default();
        let ours = event["Data"]["Id"] == PLUGIN_ID;
        match kind {
            "Missed" => {
                // The dropped events may have said the settings changed.
                tracing::warn!("the feed dropped {} events", event["Data"]["Count"]);
                self.load_settings().await?;
                self.load_state().await?;
            }
            "PluginConfigurationChanged" if ours => self.load_settings().await?,
            "PluginEnabled" if ours => self.paused = false,
            "PluginDisabled" if ours => self.paused = true,
            _ if !self.paused && self.settings.events.iter().any(|wanted| wanted == kind) => {
                self.post(&message(&self.settings.prefix, kind, &event["Data"]))
                    .await;
            }
            _ => {}
        }
        if let (Some(sequence), Some(resume)) = (event["Sequence"].as_u64(), &mut self.resume) {
            resume.after = sequence;
        }
        Ok(())
    }

    /// Posts `text` to the chat webhook, if one is set.
    async fn post(&self, text: &str) {
        if self.settings.target_url.is_empty() {
            return;
        }
        let request = self.http.post(&self.settings.target_url);
        let sent = json_request(request, &json!({ "text": text }))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status);
        if let Err(error) = sent {
            // Without the URL: it may hold the chat's secret.
            tracing::warn!(
                "the chat webhook refused a message: {}",
                error.without_url()
            );
        }
    }

    /// `GET path` from the API, read as JSON.
    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        let response = self
            .api(Method::GET, path)
            .send()
            .await?
            .error_for_status()?;
        let body = response.bytes().await?;
        serde_json::from_slice(&body).context("reading the answer")
    }

    /// A request to the server's API with the plugin's key.
    fn api(&self, method: Method, path: &str) -> RequestBuilder {
        let token = format!("MediaBrowser Token=\"{}\"", self.options.api_key);
        self.http
            .request(method, format!("{}{path}", self.options.server))
            .header(header::AUTHORIZATION, token)
    }

    /// The server's address with `ws`/`wss` for the feed.
    fn websocket_base(&self) -> String {
        websocket_base(&self.options.server)
    }
}

/// The server refused the plugin (its key, or its registration): trying
/// again will not help.
#[derive(Debug, thiserror::Error)]
#[error("the server refused the plugin ({status})")]
struct Refused {
    status: StatusCode,
}

/// The feed's next message (`None` when it closed), or an error once it
/// has been silent for `limit`.
async fn next_message<S, E>(
    socket: &mut S,
    limit: Duration,
) -> anyhow::Result<Option<Result<Message, E>>>
where
    S: futures_util::Stream<Item = Result<Message, E>> + Unpin,
{
    match tokio::time::timeout(limit, socket.next()).await {
        Ok(message) => Ok(message),
        Err(_) => bail!("the feed was silent for {limit:?}"),
    }
}

/// `server` (`http://` or `https://`, as `Options` checks) with `ws`/`wss`.
fn websocket_base(server: &str) -> String {
    match server.strip_prefix("https://") {
        Some(rest) => format!("wss://{rest}"),
        None => format!("ws://{}", server.trim_start_matches("http://")),
    }
}

/// The message for an event: its type and the name it carries.
fn message(prefix: &str, kind: &str, data: &Value) -> String {
    let name = ["Name", "ItemName", "UserName"]
        .iter()
        .find_map(|key| data[key].as_str())
        .unwrap_or_default();
    if name.is_empty() {
        format!("{prefix}{kind}")
    } else {
        format!("{prefix}{kind}: {name}")
    }
}

/// `request` with `value` as its JSON body.
fn json_request(request: RequestBuilder, value: &Value) -> RequestBuilder {
    request
        .header(header::CONTENT_TYPE, "application/json")
        .body(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_silent_feed_ends_the_connection() {
        let mut silent = futures_util::stream::pending::<Result<Message, ()>>();
        let read = next_message(&mut silent, Duration::from_millis(10)).await;
        assert!(read.is_err(), "taken for dead");
        let mut closed = futures_util::stream::empty::<Result<Message, ()>>();
        let read = next_message(&mut closed, Duration::from_secs(1)).await;
        assert!(matches!(read, Ok(None)), "closed");
    }

    #[test]
    fn messages_name_what_happened() {
        let data = json!({"UserId": "1", "UserName": "gina"});
        assert_eq!(
            message("Jellyfin: ", "UserCreated", &data),
            "Jellyfin: UserCreated: gina"
        );
        assert_eq!(message("", "TaskCompleted", &json!({})), "TaskCompleted");
    }

    #[test]
    fn the_feed_uses_the_servers_scheme() {
        assert_eq!(websocket_base("http://a:8096/jf"), "ws://a:8096/jf");
        assert_eq!(websocket_base("https://a"), "wss://a");
        assert!(
            Options::try_new("localhost:8096", String::new()).is_err(),
            "no scheme"
        );
        let options = Options::try_new("http://a/", String::new()).expect("valid");
        assert_eq!(options.server, "http://a", "no trailing slash");
    }
}
