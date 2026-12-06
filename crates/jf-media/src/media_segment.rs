//! `MediaSegment`: an fMP4 media segment (`moof` with one `traf` per
//! track, then `mdat`), shaped as ffmpeg's HLS fMP4 muxer writes it.

use crate::box_writer::BoxWriter;

/// `tfhd`: the moof is the base of data offsets.
const DEFAULT_BASE_IS_MOOF: u32 = 0x02_0000;
/// `trun` fields present: data offset, sample duration, size, flags and
/// composition time offset.
const TRUN_FIELDS: u32 = 0x0001 | 0x0100 | 0x0200 | 0x0400 | 0x0800;
/// Sample flags of a sync sample (depends on no other).
const SYNC_SAMPLE: u32 = 0x0200_0000;
/// Sample flags of other samples (depends on others, not a sync sample).
const OTHER_SAMPLE: u32 = 0x0101_0000;

/// One sample of a fragment, in its track's time units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fmp4Sample {
    pub duration: u32,
    /// Presentation time less decode time.
    pub composition_offset: i32,
    pub keyframe: bool,
    pub data: Vec<u8>,
}

/// One track's samples in a segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackFragment {
    pub track_id: u32,
    /// The first sample's decode time (`tfdt`).
    pub base_decode_time: u64,
    pub samples: Vec<Fmp4Sample>,
}

/// A media segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaSegment {
    /// `mfhd`'s sequence number, 1-based and increasing.
    pub sequence_number: u32,
    pub fragments: Vec<TrackFragment>,
}

impl MediaSegment {
    /// `moof` and `mdat`, the tracks' data in `fragments` order.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        // The moof's size fixes the data offsets: write it once to measure.
        let moof_size = self.moof(0).len();
        let mut bytes = self.moof(moof_size);
        let data: usize = self
            .fragments
            .iter()
            .flat_map(|fragment| &fragment.samples)
            .map(|sample| sample.data.len())
            .sum();
        let mut writer = BoxWriter::new();
        writer.u32(u32::try_from(8 + data).unwrap_or(u32::MAX));
        writer.bytes(b"mdat");
        bytes.extend(writer.into_bytes());
        for sample in self.fragments.iter().flat_map(|fragment| &fragment.samples) {
            bytes.extend_from_slice(&sample.data);
        }
        bytes
    }

    /// The `moof`, its data offsets counted from its start given its size.
    fn moof(&self, moof_size: usize) -> Vec<u8> {
        let mut writer = BoxWriter::new();
        writer.open(b"moof");
        writer.open_full(b"mfhd", 0, 0);
        writer.u32(self.sequence_number);
        writer.close();
        let mut data_offset = moof_size + 8;
        for fragment in &self.fragments {
            writer.open(b"traf");
            writer.open_full(b"tfhd", 0, DEFAULT_BASE_IS_MOOF);
            writer.u32(fragment.track_id);
            writer.close();
            writer.open_full(b"tfdt", 1, 0);
            writer.u64(fragment.base_decode_time);
            writer.close();
            writer.open_full(b"trun", 1, TRUN_FIELDS);
            writer.u32(u32::try_from(fragment.samples.len()).unwrap_or(u32::MAX));
            writer.u32(u32::try_from(data_offset).unwrap_or(u32::MAX));
            for sample in &fragment.samples {
                writer.u32(sample.duration);
                writer.u32(u32::try_from(sample.data.len()).unwrap_or(u32::MAX));
                writer.u32(if sample.keyframe {
                    SYNC_SAMPLE
                } else {
                    OTHER_SAMPLE
                });
                writer.bytes(&sample.composition_offset.to_be_bytes());
                data_offset += sample.data.len();
            }
            writer.close();
            writer.close();
        }
        writer.close();
        writer.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::Fmp4Sample;
    use super::MediaSegment;
    use super::TrackFragment;

    #[test]
    fn data_offsets_point_into_the_mdat() {
        let sample = |data: &[u8]| Fmp4Sample {
            duration: 10,
            composition_offset: 0,
            keyframe: true,
            data: data.to_vec(),
        };
        let segment = MediaSegment {
            sequence_number: 1,
            fragments: vec![
                TrackFragment {
                    track_id: 1,
                    base_decode_time: 0,
                    samples: vec![sample(b"ab"), sample(b"c")],
                },
                TrackFragment {
                    track_id: 2,
                    base_decode_time: 5,
                    samples: vec![sample(b"de")],
                },
            ],
        };
        let bytes = segment.to_bytes();
        assert!(bytes.ends_with(b"mdatabcde"), "the data follows in order");
        let moof_size =
            usize::try_from(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                .expect("size");
        let offsets: Vec<u32> = bytes
            .windows(4)
            .enumerate()
            .filter(|(_, window)| *window == b"trun")
            .map(|(at, _)| {
                u32::from_be_bytes([
                    bytes[at + 12],
                    bytes[at + 13],
                    bytes[at + 14],
                    bytes[at + 15],
                ])
            })
            .collect();
        let first = u32::try_from(moof_size + 8).expect("small");
        assert_eq!(
            offsets,
            [first, first + 3],
            "each track's data after the last"
        );
    }
}
