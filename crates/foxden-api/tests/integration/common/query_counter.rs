//! Counting the SQL statements a request runs: sqlx reports each finished
//! statement as a `sqlx::query` tracing event (debug level). `#[foxden_test_database::test]`
//! runs on a current-thread runtime, so a thread-local subscriber sees all
//! of them, those of background tasks (the picture queue, image
//! refreshes) polled while the request waits included. Only statements
//! inside the request's own span count.
//!
//! tracing-core works out a new callsite's interest from the registering
//! thread's default subscriber alone while just one dispatcher is
//! registered (`has_just_one`): a sqlx callsite first reached by another
//! test's thread while a request is counted would be cached as "never"
//! and its statements go uncounted. A second dispatcher kept alive for the
//! whole run (`BYSTANDER`) makes it ask every registered dispatcher.

use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use tracing::Dispatch;
use tracing::Event;
use tracing::Subscriber;
use tracing::level_filters::LevelFilter;
use tracing::subscriber::NoSubscriber;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::Context;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;

/// The target and name of the span around the counted request.
const SPAN_TARGET: &str = "query_counter";
const SPAN_NAME: &str = "counted request";

/// A dispatcher that wants nothing, registered once and never dropped.
static BYSTANDER: OnceLock<Dispatch> = OnceLock::new();

/// Counts `sqlx::query` events inside the counted request's span.
struct StatementCounter {
    count: Arc<AtomicUsize>,
}

impl<S: Subscriber + for<'lookup> LookupSpan<'lookup>> Layer<S> for StatementCounter {
    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        if event.metadata().target() != "sqlx::query" {
            return;
        }
        let in_request = context.event_scope(event).is_some_and(|mut scope| {
            scope.any(|span| span.metadata().target() == SPAN_TARGET && span.name() == SPAN_NAME)
        });
        if in_request {
            self.count.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The output of `future` and the number of SQL statements it ran.
pub async fn count_queries<F: Future>(future: F) -> (F::Output, usize) {
    use tracing::Instrument;

    BYSTANDER.get_or_init(|| Dispatch::new(NoSubscriber::default()));
    let count = Arc::new(AtomicUsize::new(0));
    let counter = StatementCounter {
        count: Arc::clone(&count),
    };
    let filter = Targets::new()
        .with_target("sqlx::query", LevelFilter::DEBUG)
        .with_target(SPAN_TARGET, LevelFilter::INFO);
    let subscriber = tracing_subscriber::registry().with(counter.with_filter(filter));
    let output = {
        let _guard = tracing::subscriber::set_default(subscriber);
        let span = tracing::info_span!(target: "query_counter", "counted request");
        future.instrument(span).await
    };
    (output, count.load(Ordering::Relaxed))
}
