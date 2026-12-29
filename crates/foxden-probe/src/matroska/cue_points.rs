//! `CuePoints`: the segment's `Cues` index, read once. For a video track
//! its times are the keyframes (Jellyfin's `MatroskaKeyframeExtractor`);
//! the cluster positions serve seeking and the peak bitrate. Jellyfin
//! reads only each cue point's first `CueTrackPositions`; every one is
//! read here, so a cue point shared by several tracks counts for each.

use std::collections::HashSet;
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
    /// The track's number (`CueTrack`).
    pub track: u64,
    /// Segment timestamp units.
    pub time: u64,
    /// The cluster's file position, when the cue gives one.
    pub cluster: Option<u64>,
    /// The block's position from the start of the cluster's data
    /// (`CueRelativePosition`), when the cue gives one.
    pub relative: Option<u64>,
}

/// Every track's cue points, in file order: per cue point the first
/// `CueTrackPositions` of each track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CuePoints {
    positions: Vec<CuePosition>,
}

impl CuePoints {
    /// Reads the segment's `Cues` (cluster positions made absolute from
    /// the segment's start); empty without a `Cues` element.
    ///
    /// # Errors
    /// Reading fails or the `Cues` element is invalid or too large.
    pub fn read<R: Read + Seek>(
        reader: &mut EbmlReader<'_, R>,
        layout: &SegmentLayout,
    ) -> Result<Self, ProbeError> {
        let Some(cues) = layout.first(ids::CUES) else {
            return Ok(Self::default());
        };
        let data = reader.data(cues, CUES_LIMIT)?;
        Self::parse(&data, layout.segment_start)
    }

    /// The cue points in a `Cues` element's data.
    fn parse(data: &[u8], segment_start: u64) -> Result<Self, ProbeError> {
        let mut positions: Vec<CuePosition> = Vec::new();
        for point in element::elements(data)? {
            if point.id != ids::CUE_POINT {
                continue;
            }
            let children = element::elements(point.data)?;
            let Some(time) = element::child(&children, ids::CUE_TIME) else {
                continue;
            };
            let time = element::unsigned(time);
            // A track's first position in a point counts; a set, as a
            // crafted point may list a million tracks.
            let mut seen = HashSet::new();
            for track_positions in &children {
                if track_positions.id != ids::CUE_TRACK_POSITIONS {
                    continue;
                }
                let fields = element::elements(track_positions.data)?;
                let Some(track) = element::child(&fields, ids::CUE_TRACK).map(element::unsigned)
                else {
                    continue;
                };
                if !seen.insert(track) {
                    continue;
                }
                positions.push(CuePosition {
                    track,
                    time,
                    cluster: element::child(&fields, ids::CUE_CLUSTER_POSITION)
                        .map(|position| segment_start.saturating_add(element::unsigned(position))),
                    relative: element::child(&fields, ids::CUE_RELATIVE_POSITION)
                        .map(element::unsigned),
                });
            }
        }
        Ok(Self { positions })
    }

    /// Cue points made by a test.
    #[cfg(test)]
    pub fn from_positions(positions: Vec<CuePosition>) -> Self {
        Self { positions }
    }

    /// Every track's cue points, in file order.
    #[must_use]
    pub fn all(&self) -> &[CuePosition] {
        &self.positions
    }

    /// The cue points of `track`, in file order.
    pub fn of_track(&self, track: u64) -> impl Iterator<Item = &CuePosition> {
        self.positions
            .iter()
            .filter(move |position| position.track == track)
    }
}

#[cfg(test)]
mod tests {
    use crate::matroska::ebml_reader::EbmlReader;
    use crate::matroska::ebml_reader::ElementHeader;
    use crate::matroska::ids;
    use crate::matroska::segment_layout::SegmentLayout;
    use std::io::Cursor;

    use super::CuePoints;

    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.push(0x80 | u8::try_from(payload.len()).expect("small element"));
        bytes.extend_from_slice(payload);
        bytes
    }

    /// A cue point at `time` for each of `tracks`, its cluster at
    /// `time + 100` from the segment's start.
    fn cue_point(time: u8, tracks: &[u8]) -> Vec<u8> {
        let mut payload = element(&[0xB3], &[time]);
        for track in tracks {
            let fields = [element(&[0xF7], &[*track]), element(&[0xF1], &[time + 100])].concat();
            payload.extend(element(&[0xB7], &fields));
        }
        element(&[0xBB], &payload)
    }

    fn times(points: &CuePoints, track: u64) -> Vec<u64> {
        points.of_track(track).map(|cue| cue.time).collect()
    }

    #[test]
    fn every_track_position_counts() {
        let mut points = cue_point(0, &[1]);
        points.extend(cue_point(5, &[2]));
        points.extend(cue_point(9, &[2, 1]));
        points.extend(cue_point(12, &[1, 1]));
        let bytes = element(&[0x1C, 0x53, 0xBB, 0x6B], &points);
        let layout = SegmentLayout {
            segment_start: 1000,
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
        let cues = CuePoints::read(&mut reader, &layout).expect("cues");
        assert_eq!(times(&cues, 1), [0, 9, 12], "a track once per cue point");
        assert_eq!(times(&cues, 2), [5, 9]);
        assert_eq!(cues.all().len(), 5);
        assert_eq!(
            cues.all()[2].cluster,
            Some(1109),
            "made absolute from the segment's start"
        );
        let none = CuePoints::read(&mut reader, &SegmentLayout::default()).expect("no cues");
        assert_eq!(none, CuePoints::default(), "no Cues element, no cue points");
    }
}
