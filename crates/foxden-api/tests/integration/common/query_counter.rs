//! Counting the SQL statements a request runs: sqlx reports each finished
//! statement as a `sqlx::query` tracing event (debug level). `#[foxden_test_database::test]`
//! runs on a current-thread runtime, so a thread-local subscriber sees all
//! of them.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use tracing::Event;
use tracing::Subscriber;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::Context;
use tracing_subscriber::layer::SubscriberExt;

/// Counts `sqlx::query` events.
struct StatementCounter {
    count: Arc<AtomicUsize>,
}

impl<S: Subscriber> Layer<S> for StatementCounter {
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        if event.metadata().target() == "sqlx::query" {
            self.count.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The output of `future` and the number of SQL statements it ran.
pub async fn count_queries<F: Future>(future: F) -> (F::Output, usize) {
    let count = Arc::new(AtomicUsize::new(0));
    let counter = StatementCounter {
        count: Arc::clone(&count),
    };
    let filter = Targets::new().with_target("sqlx::query", LevelFilter::DEBUG);
    let subscriber = tracing_subscriber::registry().with(counter.with_filter(filter));
    let output = {
        let _guard = tracing::subscriber::set_default(subscriber);
        future.await
    };
    (output, count.load(Ordering::Relaxed))
}
