//! `error_chain`: an error with its causes, for the HTTP clients.

use std::error::Error;

/// An error and its causes ("error sending request: connection
/// refused"), as reqwest's own message leaves them out.
pub(crate) fn error_chain(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text
}
