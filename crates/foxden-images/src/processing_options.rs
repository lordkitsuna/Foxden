//! `ProcessingOptions`: what an image request asks of an image
//! (Jellyfin's `ImageProcessingOptions`).

use std::fmt::Write;
use std::path::Path;

use crate::ImageSize;
use crate::OutputFormat;
use crate::Overlays;
use crate::SizeRequest;

/// Bumped when processing changes, so cached files are made again.
const CACHE_VERSION: &str = "rs1";

/// A request's processing parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessingOptions {
    pub size: SizeRequest,
    /// 0 to 100.
    pub quality: u8,
    /// The formats the client takes, in its order of preference.
    pub formats: Vec<OutputFormat>,
    pub overlays: Overlays,
}

impl ProcessingOptions {
    /// `HasDefaultOptions`: the original file can be sent as it is (good
    /// enough quality asked, a format the client takes, no overlays, and
    /// the original already within the size asked for). With the size
    /// unknown, any size parameter needs processing; fill sizes then
    /// count only once the size is known.
    #[must_use]
    pub fn keeps_original(&self, original: &Path, size: Option<ImageSize>) -> bool {
        let original_format = OutputFormat::of_path(original);
        let format_taken = original_format.is_some_and(|format| self.formats.contains(&format));
        // A client taking JPEG XL gets it (ADR 0008).
        let wants_jxl = original_format != Some(OutputFormat::Jxl)
            && OutputFormat::choose(&self.formats, original) == OutputFormat::Jxl;
        if self.quality < 90 || !format_taken || wants_jxl || !self.overlays.is_empty() {
            return false;
        }
        let Some(size) = size else {
            return self.size.is_empty();
        };
        let request = self.size;
        let above = |side: u32, limit: Option<u32>| limit.is_some_and(|limit| side > limit);
        let differs = |side: u32, wanted: Option<u32>| wanted.is_some_and(|wanted| side != wanted);
        !(differs(size.width, request.width)
            || differs(size.height, request.height)
            || above(size.width, request.max_width)
            || above(size.height, request.max_height)
            || above(size.width, request.fill_width)
            || above(size.height, request.fill_height))
    }

    /// `GetCacheFilePath`'s name for the processed file of `original`
    /// (written at `date_ticks`) in `format`.
    #[must_use]
    pub fn cache_name(&self, original: &Path, date_ticks: i64, format: OutputFormat) -> String {
        let mut name = format!(
            "{},quality={},datemodified={date_ticks},f={}",
            original.display(),
            self.quality,
            format.name()
        );
        let size = self.size;
        for (label, value) in [
            ("width", size.width),
            ("height", size.height),
            ("maxwidth", size.max_width),
            ("maxheight", size.max_height),
            ("fillwidth", size.fill_width),
            ("fillheight", size.fill_height),
        ] {
            if let Some(value) = value {
                let _ = write!(name, ",{label}={value}");
            }
        }
        self.overlays.add_to_cache_name(&mut name);
        let _ = write!(name, ",v={CACHE_VERSION}");
        name
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::ProcessingOptions;
    use crate::ImageSize;
    use crate::OutputFormat;
    use crate::Overlays;
    use crate::SizeRequest;

    fn options(size: SizeRequest) -> ProcessingOptions {
        ProcessingOptions {
            size,
            quality: 90,
            formats: vec![OutputFormat::Jpeg, OutputFormat::Png],
            overlays: Overlays::default(),
        }
    }

    const POSTER: ImageSize = ImageSize {
        width: 1000,
        height: 1500,
    };

    #[test]
    fn the_original_serves_plain_requests() {
        let jpg = Path::new("/m/poster.jpeg");
        let plain = options(SizeRequest::default());
        assert!(plain.keeps_original(jpg, Some(POSTER)));
        assert!(plain.keeps_original(jpg, None));
        assert!(
            !plain.keeps_original(Path::new("/m/poster.webp"), Some(POSTER)),
            "format"
        );
        let low = ProcessingOptions {
            quality: 89,
            ..plain
        };
        assert!(!low.keeps_original(jpg, Some(POSTER)), "quality");
        let max = |max_width| {
            options(SizeRequest {
                max_width: Some(max_width),
                ..SizeRequest::default()
            })
        };
        assert!(max(1000).keeps_original(jpg, Some(POSTER)), "within");
        assert!(!max(999).keeps_original(jpg, Some(POSTER)));
        assert!(!max(1000).keeps_original(jpg, None), "size unknown");
        let exact = options(SizeRequest {
            width: Some(1000),
            height: Some(1500),
            ..SizeRequest::default()
        });
        assert!(exact.keeps_original(jpg, Some(POSTER)));
        let other = options(SizeRequest {
            height: Some(1000),
            ..SizeRequest::default()
        });
        assert!(!other.keeps_original(jpg, Some(POSTER)));
        let fill = options(SizeRequest {
            fill_height: Some(1499),
            ..SizeRequest::default()
        });
        assert!(!fill.keeps_original(jpg, Some(POSTER)));
        assert!(
            fill.keeps_original(jpg, None),
            "fill ignored without a size"
        );
        let overlaid = ProcessingOptions {
            overlays: Overlays {
                unplayed_count: Some(3),
                ..Overlays::default()
            },
            ..options(SizeRequest::default())
        };
        assert!(!overlaid.keeps_original(jpg, Some(POSTER)), "overlays");
    }

    #[test]
    fn cache_names_list_the_parameters() {
        let mut request = options(SizeRequest {
            max_width: Some(300),
            fill_height: Some(200),
            ..SizeRequest::default()
        });
        assert_eq!(
            request.cache_name(Path::new("/m/a.jpg"), 42, OutputFormat::Webp),
            "/m/a.jpg,quality=90,datemodified=42,f=Webp,maxwidth=300,fillheight=200,v=rs1"
        );
        request.overlays = Overlays {
            blur: Some(5),
            background_color: Some("#000".to_owned()),
            foreground_layer: Some("0.5".to_owned()),
            percent_played: 12.5,
            unplayed_count: Some(3),
        };
        assert!(
            request
                .cache_name(Path::new("/m/a.jpg"), 42, OutputFormat::Webp)
                .ends_with(",fillheight=200,p=12.5,u=3,blur=5,b=#000,fl=0.5,v=rs1")
        );
    }
}
