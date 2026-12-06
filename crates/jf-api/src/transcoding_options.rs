//! `TranscodingOptions`: our transcoding settings (PLAN section 1), kept in
//! `transcoding.toml`; Jellyfin has no counterpart.

use jf_media::backend_chain::FallbackPolicy;
use serde::Deserialize;
use serde::Serialize;

/// The transcoding settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct TranscodingOptions {
    /// `Ffmpeg` (default): jobs no native backend takes run in
    /// jellyfin-ffmpeg; `Fail`: they are refused.
    pub fallback_policy: String,
}

impl Default for TranscodingOptions {
    fn default() -> Self {
        Self {
            fallback_policy: FallbackPolicy::Ffmpeg.as_str().to_owned(),
        }
    }
}

impl TranscodingOptions {
    /// The policy; an unknown value counts as `Ffmpeg`, so no typo turns
    /// the fallback off.
    #[must_use]
    pub fn fallback_policy(&self) -> FallbackPolicy {
        self.fallback_policy.parse().unwrap_or_else(|_| {
            tracing::warn!(value = %self.fallback_policy, "unknown FallbackPolicy, using Ffmpeg");
            FallbackPolicy::Ffmpeg
        })
    }
}

#[cfg(test)]
mod tests {
    use jf_media::backend_chain::FallbackPolicy;

    use super::TranscodingOptions;

    #[test]
    fn policies_and_typos() {
        assert_eq!(
            TranscodingOptions::default().fallback_policy(),
            FallbackPolicy::Ffmpeg
        );
        let fail = TranscodingOptions {
            fallback_policy: "Fail".to_owned(),
        };
        assert_eq!(fail.fallback_policy(), FallbackPolicy::Fail);
        let typo = TranscodingOptions {
            fallback_policy: "Fial".to_owned(),
        };
        assert_eq!(
            typo.fallback_policy(),
            FallbackPolicy::Ffmpeg,
            "never off by accident"
        );
    }
}
