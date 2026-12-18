//! The times the segment's `Cues` index for one track, which for a video
//! track are its keyframes (Jellyfin's `MatroskaKeyframeExtractor`).
//! Jellyfin reads only each cue point's first `CueTrackPositions`; every
//! one is read here, so a cue point shared by several tracks counts too.

use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::matroska::ebml_reader::EbmlReader;
use crate::matroska::element;
use crate::matroska::ids;
use crate::matroska::segment_layout::SegmentLayout;

/// The largest `Cues` element read.
const CUES_LIMIT: u64 = 64 * 1024 * 1024;

/// A cue point of one track: its time and where its cluster starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CuePosition {
    /// Segment timestamp units.
    pub time: u64,
    /// The cluster's file position, when the cue gives one.
    pub cluster: Option<u64>,
    /// The block's position from the start of the cluster's data
    /// (`CueRelativePosition`), when the cue gives one.
    pub relative: Option<u64>,
}

/// The cue times of `track`, in segment timestamp units, in file order;
/// empty when there are no `Cues` or none for the track.
///
/// # Errors
/// Reading fails or the `Cues` element is invalid or too large.
pub fn cue_times<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    layout: &SegmentLayout,
    track: u64,
) -> Result<Vec<u64>, ProbeError> {
    let positions = cue_positions(reader, layout, track)?;
    Ok(positions.iter().map(|position| position.time).collect())
}

/// The cue points of `track` in file order (cluster positions made
/// absolute from the segment's start).
///
/// # Errors
/// Reading fails or the `Cues` element is invalid or too large.
pub fn cue_positions<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    layout: &SegmentLayout,
    track: u64,
) -> Result<Vec<CuePosition>, ProbeError> {
    let Some(cues) = layout.first(ids::CUES) else {
        return Ok(Vec::new());
    };
    let data = reader.data(cues, CUES_LIMIT)?;
    let mut found = Vec::new();
    for point in element::elements(&data)? {
        if point.id != ids::CUE_POINT {
            continue;
        }
        let children = element::elements(point.data)?;
        let Some(time) = element::child(&children, ids::CUE_TIME) else {
            continue;
        };
        for positions in &children {
            if positions.id != ids::CUE_TRACK_POSITIONS {
                continue;
            }
            let fields = element::elements(positions.data)?;
            if element::child(&fields, ids::CUE_TRACK)
                .is_some_and(|number| element::unsigned(number) == track)
            {
                found.push(CuePosition {
                    time: element::unsigned(time),
                    cluster: element::child(&fields, ids::CUE_CLUSTER_POSITION).map(|position| {
                        layout
                            .segment_start
                            .saturating_add(element::unsigned(position))
                    }),
                    relative: element::child(&fields, ids::CUE_RELATIVE_POSITION)
                        .map(element::unsigned),
                });
                break;
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use crate::matroska::ebml_reader::EbmlReader;
    use crate::matroska::ebml_reader::ElementHeader;
    use crate::matroska::ids;
    use crate::matroska::segment_layout::SegmentLayout;
    use std::io::Cursor;

    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.push(0x80 | u8::try_from(payload.len()).expect("small element"));
        bytes.extend_from_slice(payload);
        bytes
    }

    fn cue_point(time: u8, tracks: &[u8]) -> Vec<u8> {
        let mut payload = element(&[0xB3], &[time]);
        for track in tracks {
            payload.extend(element(&[0xB7], &element(&[0xF7], &[*track])));
        }
        element(&[0xBB], &payload)
    }

    #[test]
    fn every_track_position_counts() {
        let mut points = cue_point(0, &[1]);
        points.extend(cue_point(5, &[2]));
        points.extend(cue_point(9, &[2, 1]));
        let bytes = element(&[0x1C, 0x53, 0xBB, 0x6B], &points);
        let layout = SegmentLayout {
            elements: vec![ElementHeader {
                id: ids::CUES,
                position: 0,
                data_start: 5,
                size: Some(points.len() as u64),
            }],
            ..SegmentLayout::default()
        };
        let mut cursor = Cursor::new(bytes.clone());
        let mut reader = EbmlReader::new(&mut cursor, bytes.len() as u64);
        assert_eq!(
            super::cue_times(&mut reader, &layout, 1).expect("cues"),
            [0, 9]
        );
        assert_eq!(
            super::cue_times(&mut reader, &layout, 2).expect("cues"),
            [5, 9]
        );
        assert!(
            super::cue_times(&mut reader, &SegmentLayout::default(), 1)
                .expect("no cues")
                .is_empty(),
            "no Cues element, no times"
        );
    }
}
