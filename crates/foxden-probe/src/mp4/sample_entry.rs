//! `SampleEntry`: the first entry of a track's `stsd` (what is coded and
//! how), with its configuration boxes kept raw for the bitstream parsers.

use crate::ByteCursor;
use crate::ProbeError;
use crate::mp4::boxes;
use crate::mp4::boxes::FourCc;

/// A sample entry's fixed fields.
#[derive(Debug, Clone, PartialEq)]
pub enum EntryFields {
    /// Visual sample entry (`vide`).
    Visual {
        width: u16,
        height: u16,
        vendor: FourCc,
        /// The compressor name, if set (ffmpeg's `encoder` stream tag).
        compressor: Option<String>,
    },
    /// Audio sample entry (`soun`), QuickTime versions 0–2.
    Audio {
        channels: u32,
        sample_rate: u32,
        vendor: FourCc,
    },
    /// Anything else (text, subtitles, data).
    Other,
}

/// The first `stsd` entry.
#[derive(Debug, Clone, PartialEq)]
pub struct SampleEntry {
    pub fourcc: FourCc,
    pub fields: EntryFields,
    /// Child boxes after the fixed fields (`avcC`, `esds`, `dac3`, `wave`,
    /// ...), raw.
    pub config: Vec<(FourCc, Vec<u8>)>,
    /// The whole entry box, header included, as stored.
    pub raw: Vec<u8>,
}

impl SampleEntry {
    /// A configuration box, also looked up inside QuickTime's `wave`.
    #[must_use]
    pub fn config_box(&self, kind: &FourCc) -> Option<&[u8]> {
        if let Some((_, payload)) = self.config.iter().find(|(found, _)| found == kind) {
            return Some(payload);
        }
        let (_, wave) = self.config.iter().find(|(found, _)| found == b"wave")?;
        boxes::children(wave)
            .ok()?
            .into_iter()
            .find(|found| &found.kind == kind)
            .map(|found| found.payload)
    }

    /// `objectTypeIndication` from the `esds` decoder configuration.
    #[must_use]
    pub fn object_type(&self) -> Option<u8> {
        esds_object_type(self.config_box(b"esds")?)
    }

    /// The `esds` decoder-specific info: MPEG-4 visual headers, an AAC
    /// configuration.
    #[must_use]
    pub fn specific_info(&self) -> Option<&[u8]> {
        esds_specific_info(self.config_box(b"esds")?)
    }
}

/// Parses the first entry of an `stsd` payload; `handler` (`vide`, `soun`,
/// ...) decides the layout of its fixed fields.
///
/// # Errors
/// The entry is truncated.
pub fn first_entry(stsd: &[u8], handler: FourCc) -> Result<Option<SampleEntry>, ProbeError> {
    let mut cursor = ByteCursor::new(stsd);
    cursor.skip(4).map_err(boxes::truncated("stsd"))?;
    if cursor.u32().map_err(boxes::truncated("stsd"))? == 0 {
        return Ok(None);
    }
    let entries = cursor.rest();
    let Some(entry) = boxes::children(entries)?.into_iter().next() else {
        return Ok(None);
    };
    let declared = entries.get(..4).map_or(0, |bytes| {
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    });
    let raw_length = usize::try_from(declared)
        .ok()
        .filter(|length| *length >= 8 && *length <= entries.len())
        .unwrap_or(entries.len());
    let mut fields = ByteCursor::new(entry.payload);
    // reserved (6) + data_reference_index (2)
    fields.skip(8).map_err(boxes::truncated("sample entry"))?;
    let parsed = match &handler {
        b"vide" => visual(&mut fields)?,
        b"soun" => audio(&mut fields)?,
        _ => EntryFields::Other,
    };
    let config = if matches!(parsed, EntryFields::Other) {
        Vec::new()
    } else {
        boxes::children(fields.rest())
            .unwrap_or_default()
            .into_iter()
            .map(|found| (found.kind, found.payload.to_vec()))
            .collect()
    };
    Ok(Some(SampleEntry {
        fourcc: entry.kind,
        fields: parsed,
        config,
        raw: entries[..raw_length].to_vec(),
    }))
}

fn visual(cursor: &mut ByteCursor<'_>) -> Result<EntryFields, ProbeError> {
    let error = boxes::truncated("visual sample entry");
    cursor.skip(4).map_err(&error)?; // version, revision
    let vendor = cursor.fourcc().map_err(&error)?;
    cursor.skip(8).map_err(&error)?; // temporal and spatial quality
    let width = cursor.u16().map_err(&error)?;
    let height = cursor.u16().map_err(&error)?;
    cursor.skip(14).map_err(&error)?; // resolutions, data size, frame count
    let name = cursor.take(32).map_err(&error)?;
    cursor.skip(4).map_err(&error)?; // depth, colour table
    let length = usize::from(name[0]).min(31);
    let compressor = String::from_utf8_lossy(&name[1..=length])
        .trim_end_matches('\0')
        .to_owned();
    Ok(EntryFields::Visual {
        width,
        height,
        vendor,
        compressor: (!compressor.is_empty()).then_some(compressor),
    })
}

fn audio(cursor: &mut ByteCursor<'_>) -> Result<EntryFields, ProbeError> {
    let error = boxes::truncated("audio sample entry");
    let version = cursor.u16().map_err(&error)?;
    cursor.skip(2).map_err(&error)?; // revision
    let vendor = cursor.fourcc().map_err(&error)?;
    let mut channels = u32::from(cursor.u16().map_err(&error)?);
    cursor.skip(6).map_err(&error)?; // sample size, compression id, packet size
    let mut sample_rate = cursor.u32().map_err(&error)? >> 16;
    match version {
        1 => cursor.skip(16).map_err(&error)?,
        2 => {
            cursor.skip(4).map_err(&error)?; // size of struct
            let rate = f64::from_bits(cursor.u64().map_err(&error)?);
            channels = cursor.u32().map_err(&error)?;
            cursor.skip(20).map_err(&error)?;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "ffmpeg stores the double rate in an int too"
            )]
            {
                sample_rate = rate as u32;
            }
        }
        _ => {}
    }
    Ok(EntryFields::Audio {
        channels,
        sample_rate,
        vendor,
    })
}

/// `objectTypeIndication` of an `esds` payload (ES_Descriptor tag 3 →
/// DecoderConfigDescriptor tag 4).
fn esds_object_type(esds: &[u8]) -> Option<u8> {
    decoder_config(esds)?.u8().ok()
}

/// The `DecoderSpecificInfo` of an `esds` (the codec's extradata).
fn esds_specific_info(esds: &[u8]) -> Option<&[u8]> {
    let mut cursor = decoder_config(esds)?;
    cursor.skip(13).ok()?; // object type, stream type, buffer size, bit rates
    if cursor.u8().ok()? != 5 {
        return None;
    }
    let length = usize::try_from(descriptor_length(&mut cursor)?).ok()?;
    cursor.take(length).ok()
}

/// A cursor at the `DecoderConfigDescriptor`'s fields.
fn decoder_config(esds: &[u8]) -> Option<ByteCursor<'_>> {
    let mut cursor = ByteCursor::new(esds);
    cursor.skip(4).ok()?; // version, flags
    if cursor.u8().ok()? != 3 {
        return None;
    }
    descriptor_length(&mut cursor)?;
    cursor.skip(2).ok()?; // ES_ID
    let flags = cursor.u8().ok()?;
    if flags & 0x80 != 0 {
        cursor.skip(2).ok()?; // dependsOn_ES_ID
    }
    if flags & 0x40 != 0 {
        let length = cursor.u8().ok()?;
        cursor.skip(usize::from(length)).ok()?; // URL
    }
    if flags & 0x20 != 0 {
        cursor.skip(2).ok()?; // OCR_ES_ID
    }
    if cursor.u8().ok()? != 4 {
        return None;
    }
    descriptor_length(&mut cursor)?;
    Some(cursor)
}

/// An MPEG-4 descriptor's expandable length (up to four bytes of 7 bits).
pub fn descriptor_length(cursor: &mut ByteCursor<'_>) -> Option<u32> {
    let mut length = 0_u32;
    for _ in 0..4 {
        let byte = cursor.u8().ok()?;
        length = (length << 7) | u32::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            break;
        }
    }
    Some(length)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esds_object_types() {
        // version/flags, ES (tag 3, len, id, flags 0), DecoderConfig (tag 4, len, OTI 0x40)
        let esds = [
            0, 0, 0, 0, 3, 0x80, 0x80, 0x80, 20, 0, 1, 0, 4, 13, 0x40, 0x15,
        ];
        assert_eq!(esds_object_type(&esds), Some(0x40));
        assert_eq!(esds_object_type(&[0, 0, 0, 0, 9]), None);
    }
}
