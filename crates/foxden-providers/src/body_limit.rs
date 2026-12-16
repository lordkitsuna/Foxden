//! `BodyLimit`: an answer's body read in chunks up to a size, so that a
//! server sending more (or announcing more) cannot fill memory.

use reqwest::Response;

/// The most bytes an answer's body may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyLimit {
    pub max_bytes: usize,
}

/// Why a body was not read.
#[derive(Debug, thiserror::Error)]
pub enum BodyError {
    /// Larger than the limit, announced or sent.
    #[error("larger than {0} bytes")]
    TooLarge(usize),
    /// The connection failed while reading.
    #[error("the answer could not be read")]
    Network(#[source] reqwest::Error),
}

impl BodyLimit {
    #[must_use]
    pub const fn new(max_bytes: usize) -> Self {
        Self { max_bytes }
    }

    /// The body, refused as soon as it announces or reaches more than
    /// `max_bytes`.
    ///
    /// # Errors
    /// [`BodyError::TooLarge`]; [`BodyError::Network`] when reading fails.
    pub async fn read(self, response: &mut Response) -> Result<Vec<u8>, BodyError> {
        let too_large = BodyError::TooLarge(self.max_bytes);
        let announced = response.content_length().unwrap_or(0);
        if usize::try_from(announced).map_or(true, |announced| announced > self.max_bytes) {
            return Err(too_large);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(BodyError::Network)? {
            if body.len() + chunk.len() > self.max_bytes {
                return Err(too_large);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}
