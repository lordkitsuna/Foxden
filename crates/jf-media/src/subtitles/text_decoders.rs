//! ffmpeg's `text` and `webvtt` subtitle decoders (libavcodec
//! `textdec.c`, `webvttdec.c`, `ff_ass_bprint_text_event` in `ass.c`): a
//! packet's text as an ASS event's text.

/// U+2060 WORD JOINER, which ffmpeg puts after a `\` so it cannot start
/// an ASS escape.
const WORD_JOINER: &[u8] = b"\xE2\x81\xA0";

/// `text_decode_frame`: `None` for an empty packet (no event).
#[must_use]
pub fn text_event(data: &[u8]) -> Option<Vec<u8>> {
    if data.first().is_none_or(|first| *first == 0) {
        return None;
    }
    let mut out = Vec::with_capacity(data.len() + 8);
    let end = data.len();
    let mut at = 0;
    while at < end && data[at] != 0 {
        match data[at] {
            b'{' => out.extend_from_slice(b"\\{{}"),
            b'\\' => {
                let joined = end - at > 3 && data[at + 1..].starts_with(WORD_JOINER);
                out.push(b'\\');
                if !joined {
                    out.extend_from_slice(WORD_JOINER);
                }
            }
            b'\n' => {
                if at < end - 1 {
                    out.extend_from_slice(b"\\N");
                }
            }
            b'\r' if at < end - 1 && data[at + 1] == b'\n' => {}
            other => out.push(other),
        }
        at += 1;
    }
    Some(out)
}

/// `webvtt_tag_replace`, tried in order at every position.
const WEBVTT_REPLACEMENTS: [(&[u8], &[u8]); 14] = [
    (b"<i>", b"{\\i1}"),
    (b"</i>", b"{\\i0}"),
    (b"<b>", b"{\\b1}"),
    (b"</b>", b"{\\b0}"),
    (b"<u>", b"{\\u1}"),
    (b"</u>", b"{\\u0}"),
    (b"{", b"\\{{}"),
    (b"\\", b"\\\xE2\x81\xA0"),
    (b"&gt;", b">"),
    (b"&lt;", b"<"),
    (b"&lrm;", b"\xE2\x80\x8E"),
    (b"&rlm;", b"\xE2\x80\x8F"),
    (b"&amp;", b"&"),
    (b"&nbsp;", b"\\h"),
];

/// `webvtt_event_to_ass`: known tags and entities replaced, other tags
/// dropped, inner line breaks as `\N`, `\r` dropped.
#[must_use]
pub fn webvtt_event(data: &[u8]) -> Vec<u8> {
    let end = data
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(data.len());
    let data = &data[..end];
    let mut out = Vec::with_capacity(data.len());
    let mut at = 0;
    let mut skip = false;
    while at < data.len() {
        let rest = &data[at..];
        if let Some((from, to)) = WEBVTT_REPLACEMENTS
            .iter()
            .find(|(from, _)| rest.starts_with(from))
        {
            out.extend_from_slice(to);
            at += from.len();
            skip = false;
            continue;
        }
        match rest[0] {
            b'<' => skip = true,
            b'>' => skip = false,
            b'\n' if rest.len() > 1 => out.extend_from_slice(b"\\N"),
            b'\r' => {}
            other if !skip => out.push(other),
            _ => {}
        }
        at += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::text_event;
    use super::webvtt_event;

    #[test]
    fn text_and_webvtt() {
        assert_eq!(
            text_event(b"a{b}\\c\r\nd\n").as_deref(),
            Some(&b"a\\{{}b}\\\xE2\x81\xA0c\\Nd"[..])
        );
        assert_eq!(text_event(b"\0x"), None);
        assert_eq!(
            webvtt_event(b"<i>One</i> &amp; <c.red>two</c>\r\nThree\n"),
            b"{\\i1}One{\\i0} & two\\NThree\n".to_vec(),
            "a final line break stays raw"
        );
    }
}
