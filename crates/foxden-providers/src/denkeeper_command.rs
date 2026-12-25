//! `DenkeeperCommand`: a command Denkeeper runs, as `/api/v5/command`
//! answers (ADR 0081): here, a search for episodes.

use serde::Deserialize;

/// A command and how far it got.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DenkeeperCommand {
    pub id: i64,
    /// `queued`, `started`, `completed`, `failed`, `aborted`,
    /// `cancelled` or `orphaned`.
    pub status: String,
    /// Its outcome in words; a search's says how many it grabbed
    /// ("0 episode(s) grabbed").
    #[serde(default)]
    pub message: Option<String>,
}

/// Where a search stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchProgress {
    /// Queued or running.
    Searching,
    /// It grabbed something: Denkeeper is downloading it.
    Found,
    /// It ended without grabbing anything.
    NothingFound,
    /// It ended, and its message does not say what it grabbed.
    Finished,
    /// It failed or was stopped.
    Failed,
}

impl DenkeeperCommand {
    /// Where the search stands.
    #[must_use]
    pub fn progress(&self) -> SearchProgress {
        match self.status.to_ascii_lowercase().as_str() {
            "queued" | "started" => SearchProgress::Searching,
            "completed" => {
                let grabbed = self
                    .message
                    .as_deref()
                    .and_then(|message| message.split_whitespace().next())
                    .and_then(|count| count.parse::<u32>().ok());
                match grabbed {
                    Some(0) => SearchProgress::NothingFound,
                    Some(_) => SearchProgress::Found,
                    None => SearchProgress::Finished,
                }
            }
            _ => SearchProgress::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(status: &str, message: Option<&str>) -> DenkeeperCommand {
        DenkeeperCommand {
            id: 1,
            status: status.to_owned(),
            message: message.map(str::to_owned),
        }
    }

    #[test]
    fn progress_follows_status_and_message() {
        assert_eq!(
            command("queued", None).progress(),
            SearchProgress::Searching
        );
        assert_eq!(
            command("started", None).progress(),
            SearchProgress::Searching
        );
        assert_eq!(
            command("completed", Some("0 episode(s) grabbed")).progress(),
            SearchProgress::NothingFound
        );
        assert_eq!(
            command("completed", Some("2 episode(s) grabbed")).progress(),
            SearchProgress::Found
        );
        assert_eq!(
            command("completed", None).progress(),
            SearchProgress::Finished
        );
        for ended in ["failed", "aborted", "cancelled", "orphaned"] {
            assert_eq!(
                command(ended, None).progress(),
                SearchProgress::Failed,
                "{ended}"
            );
        }
    }
}
