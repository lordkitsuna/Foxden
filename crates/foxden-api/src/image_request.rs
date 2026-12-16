//! `ImageRequest`: the parameters of an item image request
//! (`ImageController.GetImageInternal`) and the output formats the client
//! takes (`GetOutputFormats`).

use axum::http::HeaderMap;
use axum::http::header;
use foxden_images::OutputFormat;
use foxden_images::Overlays;
use foxden_images::ProcessingOptions;
use foxden_images::SizeRequest;
use foxden_model::generated::enums::ImageFormat;

use crate::QueryError;
use crate::QueryParams;

/// What an image request asks for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImageRequest {
    pub index: Option<i32>,
    pub tag: Option<String>,
    pub format: Option<ImageFormat>,
    pub max_width: Option<i32>,
    pub max_height: Option<i32>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub quality: Option<i32>,
    pub fill_width: Option<i32>,
    pub fill_height: Option<i32>,
    pub percent_played: Option<f64>,
    pub unplayed_count: Option<i32>,
    pub blur: Option<i32>,
    pub background_color: Option<String>,
    pub foreground_layer: Option<String>,
}

impl ImageRequest {
    /// The query parameters (the index only where the route has none).
    ///
    /// # Errors
    /// A number does not parse.
    pub fn from_query(params: &QueryParams) -> Result<Self, QueryError> {
        Ok(Self {
            index: params.optional("imageIndex")?,
            tag: params.get("tag").map(str::to_owned),
            format: params.optional_enum("format"),
            max_width: params.optional("maxWidth")?,
            max_height: params.optional("maxHeight")?,
            width: params.optional("width")?,
            height: params.optional("height")?,
            quality: params.optional("quality")?,
            fill_width: params.optional("fillWidth")?,
            fill_height: params.optional("fillHeight")?,
            percent_played: params.optional("percentPlayed")?,
            unplayed_count: params.optional("unplayedCount")?,
            blur: params.optional("blur")?,
            background_color: params.get("backgroundColor").map(str::to_owned),
            foreground_layer: params.get("foregroundLayer").map(str::to_owned),
        })
    }

    /// The processing options, with `formats` the client takes.
    /// `GetImageInternal`: a played percentage outside (0, 100) is none and
    /// hides the unplayed count; a count of 0 or less is none; quality
    /// defaults to 100.
    #[must_use]
    pub fn processing_options(&self, formats: Vec<OutputFormat>) -> ProcessingOptions {
        let percent = self
            .percent_played
            .filter(|percent| *percent > 0.0 && *percent < 100.0);
        let unplayed = self
            .unplayed_count
            .filter(|count| percent.is_none() && *count > 0)
            .and_then(|count| u32::try_from(count).ok());
        let side = |value: Option<i32>| value.and_then(|value| u32::try_from(value).ok());
        let quality = self.quality.unwrap_or(100).clamp(0, 100);
        ProcessingOptions {
            size: SizeRequest {
                width: side(self.width),
                height: side(self.height),
                max_width: side(self.max_width),
                max_height: side(self.max_height),
                fill_width: side(self.fill_width),
                fill_height: side(self.fill_height),
            },
            quality: u8::try_from(quality).unwrap_or(100),
            formats,
            overlays: Overlays {
                blur: side(self.blur),
                background_color: self.background_color.clone(),
                foreground_layer: self.foreground_layer.clone(),
                percent_played: percent.unwrap_or(0.0),
                unplayed_count: unplayed,
            },
        }
    }

    /// Whether the response may be cached for a year (a tag was given).
    #[must_use]
    pub fn is_tagged(&self) -> bool {
        self.tag.as_deref().is_some_and(|tag| !tag.is_empty())
    }
}

/// `GetOutputFormats`: the requested format alone, else what `Accept`
/// lists (WebP when listed, or asked for with the `Accept` query
/// parameter, or for Crosswalk on Android; then JPEG and PNG). GIF, BMP
/// and SVG are not written, so they add nothing. With no format given and
/// `image/jxl` accepted, JPEG XL comes first (ADR 0008).
#[must_use]
pub fn output_formats(
    format: Option<ImageFormat>,
    headers: &HeaderMap,
    params: &QueryParams,
) -> Vec<OutputFormat> {
    if let Some(format) = format {
        return written_format(format).into_iter().collect();
    }
    let accepted: Vec<String> = headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|entry| {
            let media_type = entry.split(';').next().unwrap_or_default();
            media_type.trim().to_ascii_lowercase()
        })
        .collect();
    let accepts = |mime: &str| accepted.iter().any(|entry| entry == mime);
    let accept_param = params.get("Accept").map(str::trim);
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let webp = accepts("image/webp")
        || accept_param.is_some_and(|param| param.eq_ignore_ascii_case("webp"))
        || (user_agent.contains("crosswalk") && user_agent.contains("android"));
    let mut formats = Vec::new();
    if accepts("image/jxl") {
        formats.push(OutputFormat::Jxl);
    }
    if webp {
        formats.push(OutputFormat::Webp);
    }
    formats.push(OutputFormat::Jpeg);
    formats.push(OutputFormat::Png);
    formats
}

/// The foxden-images format for an API format, if foxden-images writes it.
const fn written_format(format: ImageFormat) -> Option<OutputFormat> {
    match format {
        ImageFormat::Jpg => Some(OutputFormat::Jpeg),
        ImageFormat::Png => Some(OutputFormat::Png),
        ImageFormat::Webp => Some(OutputFormat::Webp),
        ImageFormat::Bmp | ImageFormat::Gif | ImageFormat::Svg => None,
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderMap;
    use axum::http::HeaderValue;
    use axum::http::header;
    use foxden_images::OutputFormat;
    use foxden_model::generated::enums::ImageFormat;

    use super::ImageRequest;
    use crate::QueryParams;

    fn formats(accept: &str, query: &str, user_agent: &str) -> Vec<OutputFormat> {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT,
            HeaderValue::from_str(accept).expect("header"),
        );
        headers.insert(
            header::USER_AGENT,
            HeaderValue::from_str(user_agent).expect("header"),
        );
        super::output_formats(None, &headers, &QueryParams::from_query(query))
    }

    #[test]
    fn formats_follow_accept() {
        use OutputFormat::Jpeg;
        use OutputFormat::Jxl;
        use OutputFormat::Png;
        use OutputFormat::Webp;
        assert_eq!(formats("*/*", "", ""), [Jpeg, Png]);
        assert_eq!(
            formats("image/avif,image/webp;q=0.9,*/*", "", ""),
            [Webp, Jpeg, Png]
        );
        assert_eq!(
            formats("image/jxl,image/webp", "", ""),
            [Jxl, Webp, Jpeg, Png]
        );
        assert_eq!(formats("*/*", "Accept=WebP", ""), [Webp, Jpeg, Png]);
        assert_eq!(formats("*/*", "", "Crosswalk Android"), [Webp, Jpeg, Png]);
        let explicit = super::output_formats(
            Some(ImageFormat::Png),
            &HeaderMap::new(),
            &QueryParams::from_query(""),
        );
        assert_eq!(explicit, [Png], "the requested format alone");
        let gif = super::output_formats(
            Some(ImageFormat::Gif),
            &HeaderMap::new(),
            &QueryParams::from_query(""),
        );
        assert!(gif.is_empty(), "not written: JPEG in the end");
    }

    #[test]
    fn indicators_follow_get_image_internal() {
        let request = |percent: Option<f64>, count: Option<i32>| {
            let options = ImageRequest {
                percent_played: percent,
                unplayed_count: count,
                ..ImageRequest::default()
            }
            .processing_options(Vec::new());
            (
                options.overlays.percent_played,
                options.overlays.unplayed_count,
            )
        };
        assert_eq!(request(Some(50.0), Some(3)), (50.0, None), "the bar wins");
        assert_eq!(request(Some(100.0), Some(3)), (0.0, Some(3)));
        assert_eq!(request(Some(0.0), Some(0)), (0.0, None));
        assert_eq!(request(None, Some(-1)), (0.0, None));
        let defaults = ImageRequest::default().processing_options(Vec::new());
        assert_eq!(defaults.quality, 100);
        let negative = ImageRequest {
            max_width: Some(-5),
            quality: Some(150),
            ..ImageRequest::default()
        }
        .processing_options(Vec::new());
        assert_eq!((negative.size.max_width, negative.quality), (None, 100));
    }
}
