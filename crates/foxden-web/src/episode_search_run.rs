//! `run`: the "Up next" card's search for missing episodes (ADR 0081),
//! in the browser: Denkeeper is asked to search
//! (`/foxden/Denkeeper/Search`), then followed every two seconds
//! (`/foxden/Denkeeper/Commands/{id}`) for up to three minutes.

use serde::Deserialize;
use serde::Serialize;

use crate::browser_api::BrowserApi;
use crate::browser_time;
use crate::player::EpisodeSearch;

/// Between two looks at the search.
const POLL_MILLISECONDS: i32 = 2000;

/// How many looks before the card stops following it.
const MAX_POLLS: u32 = 90;

/// The episodes to search for.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct SearchBody<'a> {
    episode_ids: &'a [i64],
}

/// A search on the wire.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SearchAnswer {
    command_id: i64,
    /// `Searching`, `Found`, `NothingFound`, `Finished` or `Failed`.
    progress: String,
}

/// Runs `search` and returns what to say of how it ended (or that it is
/// still searching, when it takes longer than the card follows it).
pub async fn run(api: &BrowserApi, search: &EpisodeSearch) -> String {
    let body = SearchBody {
        episode_ids: &search.episode_ids,
    };
    let Ok(mut answer) = api
        .post_json::<_, SearchAnswer>("foxden/Denkeeper/Search", &body)
        .await
    else {
        return search.failed.clone();
    };
    let mut polls = 0;
    while answer.progress == "Searching" && polls < MAX_POLLS {
        browser_time::sleep(POLL_MILLISECONDS).await;
        polls += 1;
        let path = format!("foxden/Denkeeper/Commands/{}", answer.command_id);
        match api.get_json::<SearchAnswer>(&path).await {
            Ok(next) => answer = next,
            Err(_) => return search.failed.clone(),
        }
    }
    words(search, &answer.progress).to_owned()
}

/// The words for `progress`.
fn words<'a>(search: &'a EpisodeSearch, progress: &str) -> &'a str {
    match progress {
        "Searching" => &search.searching,
        "Found" => &search.found,
        "NothingFound" => &search.nothing_found,
        "Failed" => &search.failed,
        _ => &search.finished,
    }
}
