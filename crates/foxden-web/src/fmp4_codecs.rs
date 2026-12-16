//! The RFC 6381 codec strings of an fMP4 init segment's tracks, read
//! from their sample entries (`moov/trak/mdia/minf/stbl/stsd`), for
//! `MediaSource.addSourceBuffer`. The server's master playlist names the
//! video codec only for copies (as Jellyfin's does), so our MSE loader
//! reads the init segment instead.

/// Bytes of a visual sample entry before its child boxes.
const VISUAL_ENTRY_HEADER: usize = 78;
/// Bytes of an audio sample entry before its child boxes.
const AUDIO_ENTRY_HEADER: usize = 28;

/// The codec strings of every track in `init`, in track order.
pub fn codecs(init: &[u8]) -> Vec<String> {
    let mut found = Vec::new();
    let Some(moov) = child(init, b"moov") else {
        return found;
    };
    for trak in children(moov).filter(|(kind, _)| kind == b"trak") {
        let stsd = path(trak.1, &[b"mdia", b"minf", b"stbl", b"stsd"]);
        // A full box (4 bytes) and the entry count (4).
        if let Some((kind, entry)) = stsd.and_then(|stsd| children(stsd.get(8..)?).next()) {
            found.extend(entry_codec(kind, entry));
        }
    }
    found
}

/// The codec string of one sample entry.
fn entry_codec(kind: [u8; 4], entry: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(&kind).ok()?;
    let visual = || entry.get(VISUAL_ENTRY_HEADER..);
    let audio = || entry.get(AUDIO_ENTRY_HEADER..);
    match &kind {
        b"avc1" | b"avc3" => {
            let config = child(visual()?, b"avcC")?;
            Some(format!(
                "{name}.{:02x}{:02x}{:02x}",
                config.get(1)?,
                config.get(2)?,
                config.get(3)?
            ))
        }
        b"hvc1" | b"hev1" => hevc(name, child(visual()?, b"hvcC")?),
        b"av01" => av1(child(visual()?, b"av1C")?),
        b"vp09" => {
            // A full box, then profile, level and bit depth (high nibble).
            let config = child(visual()?, b"vpcC")?;
            Some(format!(
                "vp09.{:02}.{:02}.{:02}",
                config.get(4)?,
                config.get(5)?,
                config.get(6)? >> 4
            ))
        }
        b"mp4a" => Some(mp4a(audio().and_then(|boxes| child(boxes, b"esds")))),
        b"Opus" => Some("opus".to_owned()),
        b"fLaC" => Some("flac".to_owned()),
        b"ac-3" | b"ec-3" => Some(name.to_owned()),
        _ => None,
    }
}

/// `hvc1.{space}{profile}.{compatibility}.{tier}{level}.{constraints}`.
fn hevc(name: &str, config: &[u8]) -> Option<String> {
    let first = *config.get(1)?;
    let space = ["", "A", "B", "C"][usize::from(first >> 6)];
    let tier = if first & 0x20 == 0 { 'L' } else { 'H' };
    let profile = first & 0x1f;
    let flags = u32::from_be_bytes(config.get(2..6)?.try_into().ok()?);
    let compatibility = flags.reverse_bits();
    let level = config.get(12)?;
    let mut constraints: Vec<String> = config
        .get(6..12)?
        .iter()
        .map(|byte| format!("{byte:X}"))
        .collect();
    while constraints.last().is_some_and(|byte| byte == "0") {
        constraints.pop();
    }
    let mut text = format!("{name}.{space}{profile}.{compatibility:X}.{tier}{level}");
    for constraint in constraints {
        text.push('.');
        text.push_str(&constraint);
    }
    Some(text)
}

/// `av01.{profile}.{level}{tier}.{bit depth}`.
fn av1(config: &[u8]) -> Option<String> {
    let first = *config.get(1)?;
    let second = *config.get(2)?;
    let tier = if second & 0x80 == 0 { 'M' } else { 'H' };
    let depth = match (second & 0x40 != 0, second & 0x20 != 0) {
        (true, true) => 12,
        (true, false) => 10,
        _ => 8,
    };
    Some(format!(
        "av01.{}.{:02}{tier}.{depth:02}",
        first >> 5,
        first & 0x1f
    ))
}

/// `mp4a.40.{object type}` from the decoder configuration, else AAC-LC's.
fn mp4a(esds: Option<&[u8]>) -> String {
    let object_type = esds.and_then(|esds| {
        // After the full box header: the ES descriptor (3), its
        // decoder config (4) with the object type indication, then the
        // decoder specific info (5) starting with the audio object type.
        let config = descriptor(esds.get(4..)?, 3).and_then(|es| descriptor(es.get(3..)?, 4))?;
        let indication = *config.first()?;
        let specific = descriptor(config.get(13..)?, 5);
        Some(match specific.and_then(|info| info.first()) {
            Some(first) if indication == 0x40 => format!("40.{}", first >> 3),
            _ => format!("{indication:02x}"),
        })
    });
    format!("mp4a.{}", object_type.as_deref().unwrap_or("40.2"))
}

/// The body of descriptor `tag` at the start of `data`.
fn descriptor(data: &[u8], tag: u8) -> Option<&[u8]> {
    if *data.first()? != tag {
        return None;
    }
    let mut length = 0usize;
    let mut position = 1;
    loop {
        let byte = *data.get(position)?;
        position += 1;
        length = (length << 7) | usize::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            break;
        }
    }
    data.get(position..position + length)
}

/// The boxes in `data`: their types and bodies.
fn children(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(rest.get(0..4)?.try_into().ok()?);
        let kind: [u8; 4] = rest.get(4..8)?.try_into().ok()?;
        let (header, total) = match size {
            0 => (8, rest.len()),
            1 => {
                let large = u64::from_be_bytes(rest.get(8..16)?.try_into().ok()?);
                (16, usize::try_from(large).ok()?)
            }
            size => (8, usize::try_from(size).ok()?),
        };
        let body = rest.get(header..total)?;
        rest = &rest[total..];
        Some((kind, body))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    children(data)
        .find(|(found, _)| found == kind)
        .map(|(_, body)| body)
}

fn path<'a>(data: &'a [u8], kinds: &[&[u8; 4]]) -> Option<&'a [u8]> {
    let mut current = data;
    for kind in kinds {
        current = child(current, kind)?;
    }
    Some(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let size = u32::try_from(body.len() + 8).expect("small");
        let mut bytes = size.to_be_bytes().to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(body);
        bytes
    }

    fn track(entry: Vec<u8>) -> Vec<u8> {
        let mut stsd_body = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd_body.extend(entry);
        let stsd = boxed(b"stsd", &stsd_body);
        let stbl = boxed(b"stbl", &stsd);
        let minf = boxed(b"minf", &stbl);
        let mdia = boxed(b"mdia", &minf);
        boxed(b"trak", &mdia)
    }

    #[test]
    fn h264_and_aac_tracks_name_their_codecs() {
        let mut avc = vec![0; VISUAL_ENTRY_HEADER];
        avc.extend(boxed(b"avcC", &[1, 0x64, 0x00, 0x29, 0xff]));
        let mut mp4a = vec![0; AUDIO_ENTRY_HEADER];
        // esds: full box, ES descriptor (id, flags), decoder config with
        // object type 0x40 and 12 more bytes, specific info 0x12 0x10.
        let mut config = vec![0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        config.extend([5, 2, 0x12, 0x10]);
        let mut es = vec![0, 1, 0];
        es.push(4);
        es.push(u8::try_from(config.len()).expect("small"));
        es.extend(config);
        let mut esds = vec![0, 0, 0, 0, 3, u8::try_from(es.len()).expect("small")];
        esds.extend(es);
        mp4a.extend(boxed(b"esds", &esds));
        let mut tracks = track(boxed(b"avc1", &avc));
        tracks.extend(track(boxed(b"mp4a", &mp4a)));
        let init = [boxed(b"ftyp", b"iso6"), boxed(b"moov", &tracks)].concat();
        assert_eq!(codecs(&init), ["avc1.640029", "mp4a.40.2"]);
    }

    #[test]
    fn hevc_strings_follow_rfc_6381() {
        // Main profile, compatibility flags 0x60000000, level 93,
        // progressive and frame-only constraints.
        let config = [1, 0x01, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 93];
        assert_eq!(hevc("hvc1", &config).as_deref(), Some("hvc1.1.6.L93.90"));
    }
}
