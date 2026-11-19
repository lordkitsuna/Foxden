//! `TaskSupervisor`: the server's named background tasks and their
//! shutdown.
//!
//! Every task gets a child of one cancellation token and should return when
//! it is cancelled. Exits are logged; a task that ends early or panics is
//! not restarted (none needs it yet).

use std::future::Future;
use std::time::Duration;

use tokio::task::JoinSet;
use tokio::time;
use tokio_util::sync::CancellationToken;

/// How a task ended.
#[derive(Debug, PartialEq, Eq)]
pub enum TaskOutcome {
    /// Returned `Ok`.
    Finished,
    /// Returned an error (its message).
    Failed(String),
}

/// One finished task.
#[derive(Debug)]
pub struct TaskExit {
    pub name: &'static str,
    pub outcome: TaskOutcome,
}

/// Owns the background tasks.
#[derive(Debug)]
pub struct TaskSupervisor {
    shutdown: CancellationToken,
    tasks: JoinSet<TaskExit>,
}

impl Default for TaskSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskSupervisor {
    #[must_use]
    pub fn new() -> Self {
        Self {
            shutdown: CancellationToken::new(),
            tasks: JoinSet::new(),
        }
    }

    /// The token cancelled when shutdown starts.
    #[must_use]
    pub fn shutdown_token(&self) -> CancellationToken {
        self.shutdown.clone()
    }

    /// Starts `task` with its own child token.
    pub fn spawn<F, Fut>(&mut self, name: &'static str, task: F)
    where
        F: FnOnce(CancellationToken) -> Fut,
        Fut: Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        let future = task(self.shutdown.child_token());
        self.tasks.spawn(async move {
            let outcome = match future.await {
                Ok(()) => TaskOutcome::Finished,
                Err(error) => TaskOutcome::Failed(format!("{error:#}")),
            };
            TaskExit { name, outcome }
        });
        tracing::debug!(task = name, "task started");
    }

    /// Cancels every task and waits up to `timeout` for them to finish;
    /// stragglers are aborted. Returns the tasks that finished in time.
    pub async fn shutdown(mut self, timeout: Duration) -> Vec<TaskExit> {
        self.shutdown.cancel();
        let mut exits = Vec::new();
        let drained = time::timeout(timeout, async {
            while let Some(joined) = self.tasks.join_next().await {
                if let Some(exit) = log_exit(joined) {
                    exits.push(exit);
                }
            }
        })
        .await;
        if drained.is_err() {
            tracing::warn!(
                remaining = self.tasks.len(),
                "tasks did not stop in time; aborting"
            );
            self.tasks.abort_all();
            while self.tasks.join_next().await.is_some() {}
        }
        exits
    }
}

/// Logs a joined task; `None` for a panicked or aborted one.
fn log_exit(joined: Result<TaskExit, tokio::task::JoinError>) -> Option<TaskExit> {
    match joined {
        Ok(exit) => {
            match &exit.outcome {
                TaskOutcome::Finished => tracing::debug!(task = exit.name, "task stopped"),
                TaskOutcome::Failed(error) => {
                    tracing::error!(task = exit.name, %error, "task failed");
                }
            }
            Some(exit)
        }
        Err(error) if error.is_panic() => {
            tracing::error!(%error, "task panicked");
            None
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_cancels_and_collects_tasks() {
        let mut supervisor = TaskSupervisor::new();
        supervisor.spawn("waits", |token| async move {
            token.cancelled().await;
            Ok(())
        });
        supervisor.spawn("fails", |_| async { Err(anyhow::anyhow!("broken")) });
        supervisor.spawn("panics", |_| async { panic!("boom") });
        let mut exits = supervisor.shutdown(Duration::from_secs(5)).await;
        exits.sort_by_key(|exit| exit.name);
        assert_eq!(exits.len(), 2, "the panicked task has no exit");
        assert_eq!(exits[0].name, "fails");
        assert_eq!(exits[0].outcome, TaskOutcome::Failed("broken".to_owned()));
        assert_eq!(exits[1].outcome, TaskOutcome::Finished);
    }

    #[tokio::test]
    async fn stuck_tasks_are_aborted_after_the_timeout() {
        let mut supervisor = TaskSupervisor::new();
        supervisor.spawn("stuck", |_| async {
            time::sleep(Duration::from_secs(3600)).await;
            Ok(())
        });
        let exits = supervisor.shutdown(Duration::from_millis(50)).await;
        assert!(exits.is_empty());
    }
}
