//! The progressive stream request (`StreamingRequestDto`,
//! `VideoRequestDto`) as far as static streaming reads it. The encoding
//! parameters are read when Phase 12 transcodes.

use foxden_core::ItemId;

use crate::ApiError;
use crate::QueryParams;

/// What a `/Videos|Audio/{itemId}/stream[.{container}]` request asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamRequest {
    pub item_id: ItemId,
    /// The route's `.{container}`, else the `container` query value.
    pub container: Option<String>,
    /// The `static` query flag: video streams statically only on it.
    pub static_flag: bool,
    /// `StreamingRequestDto.Static`: the flag, or `Params`' fourth value.
    /// Audio streams statically on it, and it picks the container.
    pub is_static: bool,
    pub media_source_id: Option<String>,
    pub device_id: Option<String>,
    pub play_session_id: Option<String>,
    pub live_stream_id: Option<String>,
}

impl StreamRequest {
    /// Reads the request; `route_container` is the route's `{container}`.
    ///
    /// # Errors
    /// A container outside `EncodingHelper.ContainerValidationRegexStr`, or
    /// a `static` value that is not a boolean (400).
    pub fn read(
        item_id: ItemId,
        route_container: Option<&str>,
        params: &QueryParams,
    ) -> Result<Self, ApiError> {
        let container = match route_container {
            Some(container) => Some(container),
            None => params.get("container"),
        };
        check_container("container", container)?;
        let static_flag = params.optional_bool("static")?.unwrap_or(false);
        let mut request = Self {
            item_id,
            container: container.map(str::to_owned),
            static_flag,
            is_static: static_flag,
            media_source_id: params.get("mediaSourceId").map(str::to_owned),
            device_id: params.get("deviceId").map(str::to_owned),
            play_session_id: params.get("playSessionId").map(str::to_owned),
            live_stream_id: params.get("liveStreamId").map(str::to_owned),
        };
        if let Some(legacy) = params.get("params").filter(|value| !value.is_empty()) {
            request.apply_params(legacy);
        }
        Ok(request)
    }

    /// `StreamingHelpers.ParseParams`: the legacy `;`-separated values by
    /// position. Only the device, source and static values (positions 1
    /// to 3) matter without transcoding.
    fn apply_params(&mut self, legacy: &str) {
        for (position, value) in legacy.split(';').enumerate() {
            if value.trim().is_empty() {
                continue;
            }
            match position {
                1 => self.device_id = Some(value.to_owned()),
                2 => self.media_source_id = Some(value.to_owned()),
                3 => self.is_static = value.eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
    }
}

/// `[RegularExpression(EncodingHelper.ContainerValidationRegexStr)]` on
/// parameter `name`: `^[a-zA-Z0-9\-\._,|]{0,40}$`.
///
/// # Errors
/// The value does not match (ASP.NET's validation problem, 400).
pub(crate) fn check_container(name: &str, value: Option<&str>) -> Result<(), ApiError> {
    let is_valid = |value: &str| {
        value.chars().count() <= 40
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ',' | '|'))
    };
    if value.is_none_or(is_valid) {
        return Ok(());
    }
    let message = format!(
        r"The field {name} must match the regular expression '^[a-zA-Z0-9\-\._,|]{{0,40}}$'."
    );
    Err(ApiError::Validation(vec![(name.to_owned(), vec![message])]))
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;
    use uuid::Uuid;

    use super::StreamRequest;
    use crate::ApiError;
    use crate::QueryParams;

    fn read(route: Option<&str>, query: &str) -> Result<StreamRequest, ApiError> {
        let id = ItemId::from_uuid(Uuid::from_u128(7));
        StreamRequest::read(id, route, &QueryParams::from_query(query))
    }

    #[test]
    fn route_container_wins() {
        let request =
            read(Some("mkv"), "container=mp4&Static=true&MediaSourceId=a").expect("valid");
        assert_eq!(request.container.as_deref(), Some("mkv"));
        assert!(request.static_flag && request.is_static);
        assert_eq!(request.media_source_id.as_deref(), Some("a"));
        let request = read(None, "container=mp4").expect("valid");
        assert_eq!(request.container.as_deref(), Some("mp4"));
        assert!(!request.static_flag && !request.is_static);
        assert_eq!(read(None, "").expect("valid").container, None);
    }

    #[test]
    fn invalid_values() {
        for (route, query) in [
            (Some("mk v"), ""),
            (None, "container=a/b"),
            (None, "container=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            (None, "static=yes"),
        ] {
            let error = read(route, query).expect_err(query);
            assert!(
                matches!(error, ApiError::Validation(_)),
                "{route:?} {query}"
            );
        }
        assert!(read(None, "container=ts,mp4|webm-x_y.z").is_ok());
        assert!(read(Some(""), "").is_ok(), "zero characters match");
    }

    #[test]
    fn legacy_params() {
        let request = read(None, "params=profile;dev;src;TRUE;h264;aac;x").expect("valid");
        assert_eq!(request.device_id.as_deref(), Some("dev"));
        assert_eq!(request.media_source_id.as_deref(), Some("src"));
        assert!(
            request.is_static && !request.static_flag,
            "only the request's flag"
        );
        let request = read(
            None,
            "params=;; ;false&mediaSourceId=a&deviceId=d&static=true",
        )
        .expect("valid");
        assert_eq!(
            request.media_source_id.as_deref(),
            Some("a"),
            "blank values are skipped"
        );
        assert_eq!(request.device_id.as_deref(), Some("d"));
        assert!(!request.is_static && request.static_flag);
    }
}
