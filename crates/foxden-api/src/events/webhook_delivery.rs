//! `WebhookDelivery`: server events posted to the stored webhooks
//! (ADR 0061). Each enabled webhook has its own queue and task, so a slow
//! receiver delays only itself and gets its events in order; a reload
//! keeps the task of a webhook whose settings did not change and stops
//! (mid-retry too) that of one changed, disabled or deleted. A delivery
//! is a JSON POST of the event as the feed sends it, signed with
//! HMAC-SHA256 over `<unix time>.<body>` with the webhook's secret,
//! retried with backoff on no answer, a 5xx, 408 or 429. Redirects are
//! not followed: the signed body goes only where the webhook says.

use std::collections::HashMap;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use foxden_db::Database;
use foxden_db::Webhook;
use hmac::Hmac;
use reqwest::Client;
use reqwest::header::CONTENT_TYPE;
use reqwest::redirect::Policy;
use sha2::Sha256;
use tokio::sync::Mutex;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::AppState;
use crate::events::server_event::EventRecord;

/// How many events wait for one webhook before new ones are dropped.
const QUEUE_LENGTH: usize = 1024;
/// How long one attempt may take.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);
/// The waits before the second and later attempts.
const RETRY_WAITS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(10),
    Duration::from_secs(60),
];
/// The wait before reading the webhooks again after that failed.
const RELOAD_RETRY: Duration = Duration::from_secs(30);
const SIGNATURE_HEADER: &str = "X-Webhook-Signature";
const EVENT_HEADER: &str = "X-Webhook-Event";
/// `<run instance>:<sequence>`, the same for every attempt of a delivery.
const DELIVERY_HEADER: &str = "X-Webhook-Delivery";

/// The webhooks events go to.
#[derive(Debug)]
pub struct WebhookDelivery {
    client: Client,
    /// The event hub's run instance (`N`), for `X-Webhook-Delivery`.
    instance: String,
    /// The enabled webhooks by id; held across a reload so two reloads
    /// cannot interleave.
    targets: Mutex<HashMap<Uuid, Target>>,
    /// Stops every delivery task (the server stops).
    shutdown: CancellationToken,
}

/// An enabled webhook, its queue and what stops its task.
#[derive(Debug)]
struct Target {
    webhook: Webhook,
    queue: mpsc::Sender<Arc<EventRecord>>,
    stop: CancellationToken,
}

/// One event (or the test event) as posted.
#[derive(Debug, Clone, Copy)]
pub struct Posting<'a> {
    pub type_name: &'a str,
    /// `X-Webhook-Delivery`.
    pub delivery_id: &'a str,
    pub body: &'a [u8],
}

/// How a delivery ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryResult {
    /// The receiver answered with this status (2xx or not).
    Answered(u16),
    /// No answer: the connection failed or timed out (without the URL,
    /// which may hold a token).
    Failed(String),
}

impl DeliveryResult {
    fn is_success(&self) -> bool {
        matches!(self, Self::Answered(status) if (200..300).contains(status))
    }

    /// Whether another attempt may go better: no answer, a server error,
    /// 408 or 429.
    fn is_retryable(&self) -> bool {
        match self {
            Self::Answered(status) => *status >= 500 || matches!(status, 408 | 429),
            Self::Failed(_) => true,
        }
    }
}

impl WebhookDelivery {
    /// Delivery with no webhooks yet (see [`Self::reload`]), for the
    /// events of hub run `instance`.
    ///
    /// # Panics
    /// The HTTP client cannot be built (TLS set-up is broken).
    #[must_use]
    pub fn new(user_agent: &str, instance: Uuid) -> Self {
        // reqwest's rustls needs a process-wide provider: ring, as sqlx
        // uses. Already installed is fine.
        #[expect(
            deprecated,
            reason = "ring lacks post-quantum key exchange; kept, docs/pitfalls.md"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = Client::builder()
            .user_agent(user_agent)
            .timeout(ATTEMPT_TIMEOUT)
            .redirect(Policy::none())
            .build()
            .expect("the HTTP client builds with the ring provider");
        Self {
            client,
            instance: instance.simple().to_string(),
            targets: Mutex::new(HashMap::new()),
            shutdown: CancellationToken::new(),
        }
    }

    /// Reads the webhooks again: a new or changed enabled webhook gets a
    /// new queue and task; the task of one changed, disabled or deleted
    /// stops, dropping what it still held.
    ///
    /// # Errors
    /// The query fails (nothing changes).
    pub async fn reload(&self, database: &Database) -> Result<(), foxden_db::Error> {
        let mut targets = self.targets.lock().await;
        let webhooks = database.webhooks().list().await?;
        let mut kept = HashMap::new();
        for webhook in webhooks {
            if !webhook.enabled {
                continue;
            }
            let target = match targets.remove(&webhook.id) {
                Some(target) if target.webhook == webhook => target,
                old => {
                    if let Some(old) = old {
                        old.stop.cancel();
                    }
                    self.start(webhook.clone())
                }
            };
            kept.insert(webhook.id, target);
        }
        for (_, gone) in targets.drain() {
            gone.stop.cancel();
        }
        *targets = kept;
        Ok(())
    }

    /// A queue and delivery task for `webhook`.
    fn start(&self, webhook: Webhook) -> Target {
        let (queue, waiting) = mpsc::channel(QUEUE_LENGTH);
        let stop = self.shutdown.child_token();
        let task = DeliveryTask {
            client: self.client.clone(),
            instance: self.instance.clone(),
            webhook: webhook.clone(),
            stop: stop.clone(),
        };
        tokio::spawn(task.run(waiting));
        Target {
            webhook,
            queue,
            stop,
        }
    }

    /// Queues `record` for each webhook that wants it.
    pub async fn dispatch(&self, record: &Arc<EventRecord>) {
        let type_name = record.event.type_name();
        let targets = self.targets.lock().await;
        for target in targets.values() {
            let types = &target.webhook.event_types;
            if !types.is_empty() && !types.iter().any(|wanted| wanted == type_name) {
                continue;
            }
            if let Err(TrySendError::Full(_)) = target.queue.try_send(Arc::clone(record)) {
                tracing::warn!(
                    webhook = %target.webhook.id,
                    sequence = record.sequence,
                    "a webhook's queue is full; event dropped"
                );
            }
        }
    }

    /// Posts `posting` to `webhook` once.
    pub async fn post(&self, webhook: &Webhook, posting: Posting<'_>) -> DeliveryResult {
        post(&self.client, webhook, posting).await
    }
}

/// Feeds the events to the webhooks until `shutdown` (reading them
/// again every 30 seconds while that fails), then stops every delivery.
pub async fn run_webhooks(state: AppState, shutdown: CancellationToken) {
    let mut live = state.events.subscribe(None).live;
    let mut loaded = load(&state).await;
    let mut retry = tokio::time::interval(RELOAD_RETRY);
    // The first tick is immediate.
    retry.tick().await;
    loop {
        tokio::select! {
            received = live.recv() => match received {
                Ok(record) => state.webhooks.dispatch(&record).await,
                Err(RecvError::Lagged(count)) => {
                    tracing::warn!(count, "webhooks fell behind; events dropped");
                }
                Err(RecvError::Closed) => break,
            },
            _ = retry.tick(), if !loaded => loaded = load(&state).await,
            () = shutdown.cancelled() => break,
        }
    }
    state.webhooks.shutdown.cancel();
}

async fn load(state: &AppState) -> bool {
    match state.webhooks.reload(&state.database).await {
        Ok(()) => true,
        Err(error) => {
            tracing::error!(%error, "cannot read the webhooks; trying again later");
            false
        }
    }
}

/// One webhook's delivery task.
struct DeliveryTask {
    client: Client,
    instance: String,
    webhook: Webhook,
    stop: CancellationToken,
}

impl DeliveryTask {
    /// Delivers the queued events in order until stopped.
    async fn run(self, mut waiting: mpsc::Receiver<Arc<EventRecord>>) {
        loop {
            let record = tokio::select! {
                record = waiting.recv() => record,
                () = self.stop.cancelled() => return,
            };
            let Some(record) = record else {
                return;
            };
            if !self.deliver(&record).await {
                return;
            }
        }
    }

    /// Delivers one event with retries; false when stopped meanwhile.
    async fn deliver(&self, record: &EventRecord) -> bool {
        let body = match serde_json::to_vec(record) {
            Ok(body) => body,
            Err(error) => {
                tracing::error!(%error, "cannot serialize an event");
                return true;
            }
        };
        let delivery_id = format!("{}:{}", self.instance, record.sequence);
        let posting = Posting {
            type_name: record.event.type_name(),
            delivery_id: &delivery_id,
            body: &body,
        };
        let mut waits = RETRY_WAITS.iter();
        loop {
            let result = tokio::select! {
                result = post(&self.client, &self.webhook, posting) => result,
                () = self.stop.cancelled() => return false,
            };
            if result.is_success() {
                return true;
            }
            let next_wait = waits.next().filter(|_| result.is_retryable());
            let Some(wait) = next_wait else {
                tracing::warn!(
                    webhook = %self.webhook.id,
                    sequence = record.sequence,
                    ?result,
                    "webhook delivery failed"
                );
                return true;
            };
            tokio::select! {
                () = tokio::time::sleep(*wait) => {}
                () = self.stop.cancelled() => return false,
            }
        }
    }
}

async fn post(client: &Client, webhook: &Webhook, posting: Posting<'_>) -> DeliveryResult {
    let time = Utc::now().timestamp();
    let signature = format!(
        "t={time},v1={}",
        signature(&webhook.secret, time, posting.body)
    );
    let sent = client
        .post(&webhook.url)
        .header(CONTENT_TYPE, "application/json")
        .header(SIGNATURE_HEADER, signature)
        .header(EVENT_HEADER, posting.type_name)
        .header(DELIVERY_HEADER, posting.delivery_id)
        .body(posting.body.to_vec())
        .send()
        .await;
    match sent {
        Ok(response) => DeliveryResult::Answered(response.status().as_u16()),
        Err(error) => DeliveryResult::Failed(error_chain(&error.without_url())),
    }
}

/// `error` and its sources, joined.
fn error_chain(error: &reqwest::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text
}

/// The hex HMAC-SHA256 of `<time>.<body>` keyed with `secret`.
#[must_use]
pub fn signature(secret: &str, time: i64, body: &[u8]) -> String {
    use hmac::KeyInit;
    use hmac::Mac;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(time.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_are_hmac_sha256_of_time_and_body() {
        // Python: hmac.new(b"key", b"1.{}", hashlib.sha256).hexdigest().
        assert_eq!(
            signature("key", 1, b"{}"),
            "1ba6b8171186efc613e8bcc0cbdab2748f24984d7c5a84faa2637afa0e40d224"
        );
    }

    #[test]
    fn only_some_failures_are_retried() {
        for status in [500, 503, 408, 429] {
            assert!(DeliveryResult::Answered(status).is_retryable(), "{status}");
        }
        for status in [301, 307, 400, 404] {
            assert!(!DeliveryResult::Answered(status).is_retryable(), "{status}");
        }
        assert!(DeliveryResult::Failed("refused".to_owned()).is_retryable());
    }
}
