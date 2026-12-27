//! `TaskManager`: the server's scheduled tasks (Jellyfin's `TaskManager`).
//! A task asked to run while it runs is queued once and runs when the
//! current run ends (not once shutdown began); triggers queue it on their
//! schedule (not when the task is disabled). `run_scheduled_tasks` starts
//! the triggers.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;

use chrono::DateTime;
use chrono::Local;
use chrono::Utc;
use foxden_core::ServerPaths;
use foxden_model::generated::enums::SessionMessageType;
use foxden_model::generated::enums::TaskCompletionStatus;
use foxden_model::generated::enums::TaskState;
use foxden_model::generated::objects::ScheduledTaskEndedMessage;
use foxden_model::generated::objects::TaskResult;
use foxden_os::background;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::dto::task_trigger_dto;
use crate::events::activity_entries;
use crate::events::activity_log;
use crate::events::server_event::ServerEvent;
use crate::events::server_events;
use crate::images::picture_queue;
use crate::sessions::periodic_subscribers::Delivery;
use crate::sessions::session_events;
use crate::sessions::web_socket_connection;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::task_worker::TaskWorker;
use foxden_core::TaskTrigger;

/// `TaskOptions`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunOptions {
    /// `MaxRuntimeTicks`: the run is cancelled after this long.
    pub max_runtime: Option<Duration>,
}

/// The scheduled tasks.
#[derive(Debug)]
pub struct TaskManager {
    workers: Vec<Arc<TaskWorker>>,
    /// Runs asked for while the task ran, by task id.
    queue: Mutex<Vec<(String, RunOptions)>>,
}

impl TaskManager {
    /// The tasks, with their state from `paths`.
    #[must_use]
    pub fn new(paths: &ServerPaths, tasks: Vec<Box<dyn ScheduledTask>>) -> Self {
        let data_dir = paths.internal_data_dir();
        let workers = tasks
            .into_iter()
            .map(|task| Arc::new(TaskWorker::new(task, &paths.config_dir, &data_dir)))
            .collect();
        Self {
            workers,
            queue: Mutex::new(Vec::new()),
        }
    }

    #[must_use]
    pub fn workers(&self) -> &[Arc<TaskWorker>] {
        &self.workers
    }

    /// The task with this id, ignoring case.
    #[must_use]
    pub fn find(&self, id: &str) -> Option<Arc<TaskWorker>> {
        self.workers
            .iter()
            .find(|worker| worker.id().eq_ignore_ascii_case(id))
            .cloned()
    }

    /// `Execute`: runs the task now unless it runs already.
    pub fn execute(&self, state: &AppState, worker: &Arc<TaskWorker>, options: RunOptions) {
        let Some(cancel) = worker.begin() else {
            tracing::error!(
                task = worker.id(),
                "Cannot execute a Task that is already running"
            );
            return;
        };
        background::spawn(run(
            state.for_background(),
            Arc::clone(worker),
            cancel,
            options,
        ));
    }

    /// `QueueScheduledTask`: runs it now if idle, else once the current
    /// run ends.
    pub fn queue(&self, state: &AppState, worker: &Arc<TaskWorker>, options: RunOptions) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        match worker.begin() {
            Some(cancel) => {
                background::spawn(run(
                    state.for_background(),
                    Arc::clone(worker),
                    cancel,
                    options,
                ));
            }
            None => queue.push((worker.id().to_owned(), options)),
        }
    }

    /// `ExecuteQueuedTasks`: each queued task once, if idle. A task still
    /// running stays queued for the end of its own run (Jellyfin drops
    /// it when another task's end comes first, so the run asked for never
    /// came). Once the server shuts down nothing queued starts: a fresh
    /// run would not be cancelled, and shutdown would wait for it.
    fn run_queued(&self, state: &AppState) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        if state.environment.shutdown.is_cancelled() {
            queue.clear();
            return;
        }
        let queued = std::mem::take(&mut *queue);
        let mut seen: Vec<String> = Vec::new();
        for (id, options) in queued {
            if seen.contains(&id) {
                continue;
            }
            seen.push(id.clone());
            let Some(worker) = self.find(&id) else {
                continue;
            };
            match worker.begin() {
                Some(cancel) => {
                    background::spawn(run(
                        state.for_background(),
                        Arc::clone(&worker),
                        cancel,
                        options,
                    ));
                }
                None => queue.push((id, options)),
            }
        }
    }

    /// (Re)starts the task's triggers; startup triggers fire only
    /// `at_startup`.
    pub fn start_triggers(&self, state: &AppState, worker: &Arc<TaskWorker>, at_startup: bool) {
        let mut timers = Vec::new();
        for info in worker.triggers() {
            let trigger = match task_trigger_dto::from_info(&info) {
                Ok(trigger) => trigger,
                Err(message) => {
                    tracing::error!(task = worker.id(), %message, "invalid trigger");
                    continue;
                }
            };
            let options = RunOptions {
                max_runtime: info
                    .max_runtime_ticks
                    .and_then(|ticks| u64::try_from(ticks).ok())
                    .map(|ticks| Duration::from_nanos(ticks.saturating_mul(100))),
            };
            let task = tokio::spawn(trigger_loop(
                state.clone(),
                Arc::clone(worker),
                trigger,
                options,
                at_startup,
            ));
            timers.push(task.abort_handle());
        }
        worker.replace_timers(timers);
    }
}

/// Starts every task's triggers, then, at `shutdown`, stops them,
/// cancels running tasks and waits for them to end (the supervisor
/// bounds the wait): work on the background runtime is not stopped by
/// the main runtime's end, and an ffmpeg it runs is killed only when
/// its task drops it.
pub async fn run_scheduled_tasks(state: AppState, shutdown: CancellationToken) {
    for worker in state.tasks.workers() {
        state.tasks.start_triggers(&state, worker, true);
    }
    let pictures = {
        let state = state.for_background();
        background::spawn(async move { picture_queue::run_picture_queue(&state).await })
    };
    let subtitles = {
        let extractions = Arc::clone(&state.media.subtitle_extractions);
        background::spawn(async move { extractions.run_queue().await })
    };
    tokio::select! {
        () = shutdown.cancelled() => {}
        () = run_post_scan_tasks(&state) => {}
    }
    pictures.abort();
    subtitles.abort();
    for worker in state.tasks.workers() {
        worker.replace_timers(Vec::new());
        worker.cancel();
    }
    // Aborted or not, their result says nothing more.
    drop(pictures.await);
    drop(subtitles.await);
    while state
        .tasks
        .workers()
        .iter()
        .any(|worker| worker.state() != TaskState::Idle)
    {
        tokio::time::sleep(STOP_POLL).await;
    }
}

/// How often shutdown looks whether cancelled tasks have ended.
const STOP_POLL: Duration = Duration::from_millis(100);

/// `RunPostScanTasks`: queues the tasks that run after library scans
/// each time a full scan finishes.
async fn run_post_scan_tasks(state: &AppState) {
    let mut full_scans = state.scans.subscribe_full_scans();
    while full_scans.changed().await.is_ok() {
        for worker in state.tasks.workers() {
            if worker.task().runs_after_library_scans() {
                state.tasks.queue(state, worker, RunOptions::default());
            }
        }
    }
    // The coordinator is gone; nothing more to run.
    std::future::pending::<()>().await;
}

/// One trigger's schedule (`ITaskTrigger.Start` and `OnTriggerTriggered`).
async fn trigger_loop(
    state: AppState,
    worker: Arc<TaskWorker>,
    trigger: TaskTrigger,
    options: RunOptions,
    mut at_startup: bool,
) {
    let mut last_start = None;
    loop {
        let last_end = worker
            .last_result()
            .map(|result| result.end_time_utc.into_datetime());
        let Some(due) = trigger.due_in(Local::now(), last_end, last_start, at_startup) else {
            return;
        };
        at_startup = false;
        tokio::time::sleep(due.to_std().unwrap_or_default()).await;
        last_start = Some(Utc::now());
        if worker.task().is_enabled() {
            state.tasks.queue(&state, &worker, options);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// `OnTaskCompleted`: the result saved and announced, a failure logged.
async fn record_end(
    state: &AppState,
    worker: &TaskWorker,
    start: DateTime<Utc>,
    outcome: Result<(), TaskFailure>,
) {
    let (status, error) = match outcome {
        Ok(()) => (TaskCompletionStatus::Completed, None),
        Err(TaskFailure::Cancelled) => (TaskCompletionStatus::Cancelled, None),
        Err(TaskFailure::Failed(message)) => (TaskCompletionStatus::Failed, Some(message)),
    };
    let end = Utc::now();
    let culture = state.config.server().ui_culture.clone();
    let name = foxden_core::localization::localized_string(worker.task().name_phrase(), &culture);
    tracing::info!(task = %name, ?status, seconds = (end - start).num_seconds(), "task ended");
    let result = TaskResult {
        end_time_utc: end.into(),
        error_message: error,
        id: Some(worker.id().to_owned()),
        key: Some(worker.task().key().to_owned()),
        long_error_message: None,
        name: Some(name),
        start_time_utc: start.into(),
        status,
    };
    if status == TaskCompletionStatus::Failed {
        // `TaskCompletedLogger`: failures only.
        let entry = activity_entries::task_failed(
            &culture,
            result.name.as_deref().unwrap_or_default(),
            result.error_message.as_deref(),
            end - start,
        );
        activity_log::add_activity(state, entry).await;
    }
    worker.finish(result.clone());
    server_events::publish(state, ServerEvent::TaskCompleted(result.clone()));
    // `TaskCompleted`: the task lists, then `TaskCompletedNotifier`.
    state.feeds.scheduled_tasks.notify(state, Delivery::Forced);
    announce_end(state, result).await;
}

/// `ScheduledTaskEnded` with the result to administrators' sessions.
async fn announce_end(state: &AppState, result: TaskResult) {
    let message = ScheduledTaskEndedMessage {
        data: Some(result),
        message_id: web_socket_connection::new_message_id(),
        message_type: SessionMessageType::ScheduledTaskEnded,
    };
    let Ok(text) = serde_json::to_string(&message) else {
        return;
    };
    if let Err(error) = session_events::send_to_admins(state, &text).await {
        tracing::warn!(?error, "cannot send ScheduledTaskEnded");
    }
}

/// `ExecuteInternal` once `begin` succeeded: runs the task, records the
/// result, then the queued tasks.
async fn run(
    state: AppState,
    worker: Arc<TaskWorker>,
    cancel: CancellationToken,
    options: RunOptions,
) {
    let limit = options.max_runtime.map(|limit| {
        let cancel = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(limit).await;
            cancel.cancel();
        })
    });
    let start = Utc::now();
    // `TaskExecuting`.
    state.feeds.scheduled_tasks.notify(&state, Delivery::Forced);
    let progress = |share: f64| {
        worker.report(share);
        state
            .feeds
            .scheduled_tasks
            .notify(&state, Delivery::WhenDue);
    };
    let context = TaskContext {
        state: &state,
        progress: &progress,
        cancel: &cancel,
    };
    // A panic fails the run, as an exception does in Jellyfin; without
    // this the task stayed running for good (it could not be started
    // again, and shutdown waited out its grace for it).
    let outcome = {
        use futures_util::FutureExt;

        std::panic::AssertUnwindSafe(worker.task().execute(context))
            .catch_unwind()
            .await
            .unwrap_or_else(|_| Err(TaskFailure::Failed("the task panicked".to_owned())))
    };
    if let Some(limit) = limit {
        limit.abort();
    }
    record_end(&state, &worker, start, outcome).await;
    state.tasks.run_queued(&state);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use foxden_core::ServerIdentity;
    use foxden_db::Database;
    use foxden_model::generated::enums::TaskCompletionStatus;
    use foxden_model::generated::enums::TaskState;
    use foxden_model::generated::objects::TaskTriggerInfo;
    use sqlx::PgPool;
    use tokio::sync::Semaphore;

    use super::RunOptions;
    use super::TaskManager;
    use crate::AppState;
    use crate::ConfigStore;
    use crate::ServerEnvironment;
    use crate::tasks::scheduled_task::ScheduledTask;
    use crate::tasks::scheduled_task::TaskContext;
    use crate::tasks::scheduled_task::TaskRun;

    /// A task with a bug.
    struct Panicking;

    impl ScheduledTask for Panicking {
        fn type_name(&self) -> &'static str {
            "Tests.Panicking"
        }

        fn key(&self) -> &'static str {
            "Panicking"
        }

        fn name_phrase(&self) -> &'static str {
            "Panicking"
        }

        fn description_phrase(&self) -> &'static str {
            "Panicking"
        }

        fn category_phrase(&self) -> &'static str {
            "Panicking"
        }

        fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
            Vec::new()
        }

        fn execute<'a>(&'a self, _context: TaskContext<'a>) -> TaskRun<'a> {
            Box::pin(async { panic!("a bug in the task") })
        }
    }

    #[foxden_test_database::test]
    async fn a_panicking_task_fails_its_run(pool: PgPool) {
        let dirs = tempfile::tempdir().expect("a folder");
        let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
        let database = Database::from_pool(pool).await.expect("database");
        let environment = Arc::new(ServerEnvironment::for_dir(dirs.path()));
        let mut state = AppState::new(
            config,
            database,
            Arc::new(ServerIdentity::with_id("0".repeat(32))),
            Arc::clone(&environment),
        );
        state.tasks = Arc::new(TaskManager::new(
            &environment.paths,
            vec![Box::new(Panicking)],
        ));
        let worker = Arc::clone(&state.tasks.workers()[0]);
        state.tasks.execute(&state, &worker, RunOptions::default());
        for _ in 0..100 {
            if worker.state() == TaskState::Idle {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(worker.state(), TaskState::Idle, "the run ended");
        let result = worker.last_result().expect("a result");
        assert_eq!(result.status, TaskCompletionStatus::Failed);
        assert_eq!(result.error_message.as_deref(), Some("the task panicked"));
    }

    /// A task whose runs are counted, each waiting for a permit.
    struct Gated {
        name: &'static str,
        runs: Arc<AtomicUsize>,
        permits: Arc<Semaphore>,
    }

    impl ScheduledTask for Gated {
        fn type_name(&self) -> &'static str {
            self.name
        }

        fn key(&self) -> &'static str {
            self.name
        }

        fn name_phrase(&self) -> &'static str {
            self.name
        }

        fn description_phrase(&self) -> &'static str {
            self.name
        }

        fn category_phrase(&self) -> &'static str {
            self.name
        }

        fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
            Vec::new()
        }

        fn execute<'a>(&'a self, _context: TaskContext<'a>) -> TaskRun<'a> {
            Box::pin(async move {
                self.runs.fetch_add(1, Ordering::SeqCst);
                self.permits.acquire().await.expect("never closed").forget();
                Ok(())
            })
        }
    }

    /// Whether `check` holds within five seconds.
    async fn eventually(check: impl Fn() -> bool) -> bool {
        for _ in 0..100 {
            if check() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        check()
    }

    #[foxden_test_database::test]
    async fn a_run_queued_while_the_task_runs_follows_it(pool: PgPool) {
        let dirs = tempfile::tempdir().expect("a folder");
        let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
        let database = Database::from_pool(pool).await.expect("database");
        let environment = Arc::new(ServerEnvironment::for_dir(dirs.path()));
        let mut state = AppState::new(
            config,
            database,
            Arc::new(ServerIdentity::with_id("0".repeat(32))),
            Arc::clone(&environment),
        );
        let slow_runs = Arc::new(AtomicUsize::new(0));
        let slow_permits = Arc::new(Semaphore::new(0));
        let quick_runs = Arc::new(AtomicUsize::new(0));
        state.tasks = Arc::new(TaskManager::new(
            &environment.paths,
            vec![
                Box::new(Gated {
                    name: "Tests.Slow",
                    runs: Arc::clone(&slow_runs),
                    permits: Arc::clone(&slow_permits),
                }),
                Box::new(Gated {
                    name: "Tests.Quick",
                    runs: Arc::clone(&quick_runs),
                    permits: Arc::new(Semaphore::new(100)),
                }),
            ],
        ));
        let slow = Arc::clone(&state.tasks.workers()[0]);
        let quick = Arc::clone(&state.tasks.workers()[1]);
        state.tasks.execute(&state, &slow, RunOptions::default());
        state.tasks.queue(&state, &slow, RunOptions::default());
        // Another task ends while the slow one still runs.
        state.tasks.execute(&state, &quick, RunOptions::default());
        assert!(
            eventually(|| quick.last_result().is_some()).await,
            "the quick task ended"
        );
        slow_permits.add_permits(2);
        assert!(
            eventually(|| slow_runs.load(Ordering::SeqCst) == 2 && slow.state() == TaskState::Idle)
                .await,
            "the queued run followed the first: {} runs",
            slow_runs.load(Ordering::SeqCst)
        );

        // Once shutdown began, nothing queued starts.
        state.tasks.execute(&state, &slow, RunOptions::default());
        state.tasks.queue(&state, &slow, RunOptions::default());
        environment.shutdown.cancel();
        slow_permits.add_permits(2);
        assert!(
            eventually(|| slow.state() == TaskState::Idle).await,
            "the run ended"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            slow_runs.load(Ordering::SeqCst),
            3,
            "no queued run after shutdown began"
        );
        assert_eq!(slow.state(), TaskState::Idle);
    }
}
