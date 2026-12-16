//! `FetchThumbNode`: `<thumb>` and `<fanart><thumb>` as item images.

use foxden_core::ImageType;

use crate::metadata::nfo_data::ImageLocation;
use crate::metadata::nfo_data::NfoData;
use crate::metadata::nfo_data::NfoImage;
use crate::metadata::xml_tree::XmlElement;

/// Where a `<thumb>` sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parent {
    Item,
    Fanart,
}

/// Adds the image a `<thumb>` names: its `aspect` decides the type
/// (default fanart inside `<fanart>`, else poster, as Sonarr writes
/// posters without one); aspects with a dot (`season.poster`...) belong to
/// other items. Only the first image of each type per location kind
/// counts.
pub fn add_thumb(thumb: &XmlElement, parent: Parent, data: &mut NfoData) {
    let aspect = match thumb
        .attribute("aspect")
        .filter(|aspect| !aspect.trim().is_empty())
    {
        Some(aspect) => aspect,
        None if parent == Parent::Fanart => "fanart",
        None => "poster",
    };
    let value = thumb.text();
    if value.is_empty() || aspect.contains('.') {
        return;
    }
    let Some(location) = location(&value) else {
        return;
    };
    let kind = image_type(aspect);
    let taken = data.images.iter().any(|image| {
        image.kind == kind
            && matches!(
                (&image.location, &location),
                (ImageLocation::File(_), ImageLocation::File(_))
                    | (ImageLocation::Remote(_), ImageLocation::Remote(_))
            )
    });
    if !taken {
        data.images.push(NfoImage { kind, location });
    }
}

/// `GetImageType`: the NFO aspect names (case-sensitive); anything else,
/// including "poster", is the primary image.
fn image_type(aspect: &str) -> ImageType {
    match aspect {
        "banner" => ImageType::Banner,
        "clearlogo" => ImageType::Logo,
        "discart" => ImageType::Disc,
        "landscape" => ImageType::Thumb,
        "clearart" => ImageType::Art,
        "fanart" => ImageType::Backdrop,
        _ => ImageType::Primary,
    }
}

/// `Uri.TryCreate(value, UriKind.Absolute)`: absolute paths (Unix, drive
/// letters, UNC, `file:`) are files, anything with a scheme is remote,
/// relative paths are rejected.
fn location(value: &str) -> Option<ImageLocation> {
    let value = value.trim();
    let bytes = value.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    if value.starts_with('/') || value.starts_with("\\\\") || drive {
        return Some(ImageLocation::File(value.to_owned()));
    }
    let (scheme, rest) = value.split_once(':')?;
    let scheme_ok = scheme
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !scheme_ok || rest.is_empty() {
        return None;
    }
    if scheme.eq_ignore_ascii_case("file") {
        return Some(ImageLocation::File(value.to_owned()));
    }
    Some(ImageLocation::Remote(value.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations() {
        assert_eq!(
            location("/media/poster.jpg"),
            Some(ImageLocation::File("/media/poster.jpg".to_owned()))
        );
        assert_eq!(
            location("C:\\art\\a.jpg"),
            Some(ImageLocation::File("C:\\art\\a.jpg".to_owned()))
        );
        assert_eq!(
            location(" https://x/a.jpg\n"),
            Some(ImageLocation::Remote("https://x/a.jpg".to_owned()))
        );
        assert_eq!(location("poster.jpg"), None, "relative");
    }
}
