//! `AtlField`: the standard fields of ATL's `TagData` that Jellyfin reads,
//! and each tag format's names for them (ATL 7.9 frame mappings). Names a
//! map knows but Jellyfin never reads are `Unused`, so they stay out of the
//! additional fields as in ATL.

/// A standard field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AtlField {
    Title,
    Artist,
    AlbumArtist,
    Album,
    Composer,
    Genre,
    /// "3" or "3/12".
    TrackNumberTotal,
    TrackNumber,
    DiscNumberTotal,
    DiscNumber,
    RecordingDate,
    RecordingYear,
    /// `ddMM` (ID3v2.3 `TDAT`).
    RecordingDayMonth,
    /// `HHmm` (ID3v2.3 `TIME`).
    RecordingTime,
    /// Vorbis `DATE`, MP4 `©day`: a year when shorter than five characters.
    RecordingDateOrYear,
    LyricsUnsynchronized,
    /// Mapped by ATL, not read by Jellyfin.
    Unused,
}

/// ID3v2 frame ids by version (`frameMapping_v22/23/24`).
#[must_use]
pub fn id3v2(id: &str, version: u8) -> Option<AtlField> {
    let field = match (version, id) {
        (2, "TT2") | (3 | 4, "TIT2") => AtlField::Title,
        (2, "TP1") | (3 | 4, "TPE1") => AtlField::Artist,
        (2, "TP2") | (3 | 4, "TPE2") => AtlField::AlbumArtist,
        (2, "TAL") | (3 | 4, "TALB") => AtlField::Album,
        (2, "TCM") | (3 | 4, "TCOM") => AtlField::Composer,
        (2, "TCO") | (3 | 4, "TCON") => AtlField::Genre,
        (2, "TRK") | (3 | 4, "TRCK") => AtlField::TrackNumberTotal,
        (2, "TPA") | (3 | 4, "TPOS") => AtlField::DiscNumberTotal,
        (2, "TYE") | (3, "TYER") => AtlField::RecordingYear,
        (2, "TDA") | (3, "TDAT") => AtlField::RecordingDayMonth,
        (2, "TIM") | (3, "TIME") => AtlField::RecordingTime,
        (3 | 4, "TDRC") => AtlField::RecordingDate,
        (
            2,
            "TT1" | "TT3" | "TP3" | "TOA" | "TOT" | "COM" | "POP" | "TCR" | "TPB" | "TBP" | "TEN"
            | "TOR" | "TSS" | "TLA" | "TRC" | "WAS" | "TXT" | "IPL",
        )
        | (3, "TORY" | "IPLS")
        | (4, "TDRL" | "TDOR" | "TIPL")
        | (
            3 | 4,
            "TPE3" | "TOPE" | "TOAL" | "COMM" | "POPM" | "TCOP" | "TPUB" | "CTOC" | "TSOA" | "TSO2"
            | "TSOP" | "TSOT" | "TIT1" | "MVIN" | "MVNM" | "TDES" | "TIT3" | "TBPM" | "TENC"
            | "TSSE" | "TLAN" | "TSRC" | "CATALOGNUMBER" | "WOAS" | "TEXT",
        ) => AtlField::Unused,
        _ => return None,
    };
    Some(field)
}

/// Vorbis comment names, uppercased.
#[must_use]
pub fn vorbis(name: &str) -> Option<AtlField> {
    let field = match name {
        "TITLE" => AtlField::Title,
        "ARTIST" => AtlField::Artist,
        "ALBUMARTIST" => AtlField::AlbumArtist,
        "ALBUM" => AtlField::Album,
        "COMPOSER" => AtlField::Composer,
        "GENRE" => AtlField::Genre,
        "TRACKNUMBER" => AtlField::TrackNumber,
        "DISCNUMBER" => AtlField::DiscNumber,
        "DATE" => AtlField::RecordingDateOrYear,
        "LYRICS" => AtlField::LyricsUnsynchronized,
        "DESCRIPTION" | "TRACKTOTAL" | "TOTALTRACKS" | "DISCTOTAL" | "TOTALDISCS" | "COMMENT"
        | "CONDUCTOR" | "RATING" | "COPYRIGHT" | "PUBLISHER" | "ORIGINALDATE" | "PRODUCTNUMBER"
        | "BPM" | "ENCODED-BY" | "ENCODER" | "LANGUAGE" | "ISRC" | "CATALOGNUMBER" | "LABELNO"
        | "LYRICIST" | "ALBUMARTISTSORT" | "ARTISTSORT" => AtlField::Unused,
        _ => return None,
    };
    Some(field)
}

/// APEv2 keys, uppercased.
#[must_use]
pub fn ape(key: &str) -> Option<AtlField> {
    let field = match key {
        "TITLE" => AtlField::Title,
        "ARTIST" => AtlField::Artist,
        "ALBUMARTIST" | "ALBUM ARTIST" => AtlField::AlbumArtist,
        "ALBUM" => AtlField::Album,
        "COMPOSER" => AtlField::Composer,
        "GENRE" => AtlField::Genre,
        "TRACK" => AtlField::TrackNumberTotal,
        "DISCNUMBER" | "DISC" => AtlField::DiscNumberTotal,
        "YEAR" => AtlField::RecordingYear,
        "LYRICS" => AtlField::LyricsUnsynchronized,
        "COMMENT" | "COPYRIGHT" | "RATING" | "PREFERENCE" | "CONDUCTOR" | "PUBLISHER" | "BPM"
        | "ENCODEDBY" | "LANGUAGE" | "ISRC" | "CATALOGNUMBER" | "LYRICIST" => AtlField::Unused,
        _ => return None,
    };
    Some(field)
}

/// MP4 `ilst` atom names (Latin-1).
#[must_use]
pub fn mp4(atom: &str) -> Option<AtlField> {
    let field = match atom {
        "\u{a9}nam" | "titl" => AtlField::Title,
        "\u{a9}ART" | "\u{a9}art" => AtlField::Artist,
        "aART" => AtlField::AlbumArtist,
        "\u{a9}alb" => AtlField::Album,
        "\u{a9}wrt" => AtlField::Composer,
        "\u{a9}gen" | "gnre" => AtlField::Genre,
        "trkn" => AtlField::TrackNumberTotal,
        "disk" => AtlField::DiscNumberTotal,
        "\u{a9}day" => AtlField::RecordingDateOrYear,
        "\u{a9}lyr" => AtlField::LyricsUnsynchronized,
        "\u{a9}cmt" | "rtng" | "rate" | "desc" | "\u{a9}des" | "cprt" | "\u{a9}pub" | "rldt"
        | "prID" | "\u{a9}con" | "CONDUCTOR" | "soal" | "soaa" | "soar" | "sonm" | "\u{a9}grp"
        | "\u{a9}mvi" | "\u{a9}mvn" | "ldes" | "tmpo" | "\u{a9}enc" | "\u{a9}too" | "LANGUAGE"
        | "\u{a9}isr" | "CATALOGNUMBER" | "LYRICIST" => AtlField::Unused,
        _ => return None,
    };
    Some(field)
}

/// Matroska `<target>.<lowercase name>` keys.
#[must_use]
pub fn matroska(key: &str) -> Option<AtlField> {
    let field = match key {
        "track.title" => AtlField::Title,
        "track.artist" => AtlField::Artist,
        "album.artist" => AtlField::AlbumArtist,
        "album.title" => AtlField::Album,
        "album.composer" | "track.composer" => AtlField::Composer,
        "track.genre" => AtlField::Genre,
        "track.part_number" => AtlField::TrackNumber,
        "album.part_number" => AtlField::DiscNumber,
        "album.date_recorded" => AtlField::RecordingDate,
        "track.lyrics" => AtlField::LyricsUnsynchronized,
        "track.description"
        | "track.comment"
        | "track.total_parts"
        | "album.total_parts"
        | "track.rating"
        | "track.copyright"
        | "track.publisher"
        | "album.publisher"
        | "track.conductor"
        | "album.conductor"
        | "album.date_released"
        | "album.catalog_number"
        | "track.bpm"
        | "track.encoded_by"
        | "track.encoder"
        | "album.isrc"
        | "album.purchase_item"
        | "album.lyricist" => AtlField::Unused,
        _ => return None,
    };
    Some(field)
}
