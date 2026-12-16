#!/usr/bin/env python3
"""Writes a small hand-built Matroska file for the foxden-probe tests: the
cases ffmpeg's own muxer never writes (header elements after the clusters,
reached only through the SeekHead; an unknown-size segment; skipped tracks
and chapters; language and target-type tags). Text tracks only, so ffprobe
needs no decoders. Usage: make-edge-mkv.py <out.mkv>"""

import struct
import sys


def size(n):
    for length in range(1, 9):
        if n < (1 << (7 * length)) - 1:
            return (n | (1 << (7 * length))).to_bytes(length, "big")
    raise ValueError(n)


def element(element_id, *parts):
    body = b"".join(parts)
    return element_id.to_bytes((element_id.bit_length() + 7) // 8, "big") + size(len(body)) + body


def uint(element_id, value):
    return element(element_id, value.to_bytes(max(1, (value.bit_length() + 7) // 8), "big"))


def text(element_id, value):
    return element(element_id, value.encode())


def block(track, relative, payload):
    return size(track) + struct.pack(">hB", relative, 0x80) + payload


ebml = element(
    0x1A45DFA3,
    uint(0x4286, 1), uint(0x42F7, 1), uint(0x42F2, 4), uint(0x42F3, 8),
    text(0x4282, "matroska"), uint(0x4287, 2), uint(0x4285, 2),
)
info = element(
    0x1549A966,
    uint(0x2AD7B1, 1_000_000),
    element(0x4489, struct.pack(">d", 3000.0)),
    text(0x7BA9, "Edge cases"),
    text(0x4D80, "edgegen"),
    element(0x4461, struct.pack(">q", 815_000_000_123_456_789)),
)
tracks = element(
    0x1654AE6B,
    # German dub, hearing impaired, not default.
    element(0xAE, uint(0xD7, 1), uint(0x73C5, 11), uint(0x83, 0x11), text(0x86, "S_TEXT/UTF8"),
            text(0x22B59C, "ger"), text(0x536E, "Deutsch"), uint(0x88, 0), uint(0x55AE, 0), uint(0x55AB, 1)),
    # No language (so "eng"), forced, original.
    element(0xAE, uint(0xD7, 2), uint(0x73C5, 22), uint(0x83, 0x11), text(0x86, "S_TEXT/ASCII"),
            uint(0x55AA, 1), uint(0x55AE, 1)),
    # Buttons: an unsupported type, skipped.
    element(0xAE, uint(0xD7, 3), uint(0x73C5, 33), uint(0x83, 0x12), text(0x86, "B_VOBBTN")),
    # A subtitle track with a video codec id: inconsistent, skipped.
    element(0xAE, uint(0xD7, 4), uint(0x73C5, 44), uint(0x83, 0x11), text(0x86, "V_VP9")),
)
attachments = element(
    0x1941A469,
    element(0x61A7, text(0x466E, "font.ttf"), text(0x4660, "application/x-truetype-font"),
            text(0x467E, "A font"), uint(0x46AE, 77), element(0x465C, b"\0\1\0\0not really a font")),
    # No data: incomplete, no stream.
    element(0x61A7, text(0x466E, "empty.bin"), text(0x4660, "binary"), uint(0x46AE, 78)),
)
cluster = element(
    0x1F43B675,
    uint(0xE7, 100),
    element(0xA3, block(1, 0, b"Hallo")),
    element(0xA0, element(0xA1, block(2, 200, b"Hi")), uint(0x9B, 500)),
)
tags = element(
    0x1254C367,
    element(0x7373, element(0x63C0, text(0x63CA, "MOVIE")), element(0x67C8, text(0x45A3, "DIRECTOR"), text(0x4487, "Someone"))),
    element(0x7373, element(0x63C0, uint(0x63C5, 11)),
            element(0x67C8, text(0x45A3, "TITLE"), text(0x447A, "ger"), text(0x4487, "Deutsch (SDH)")),
            element(0x67C8, text(0x45A3, "LEAD_PERFORMER"), text(0x4487, "Actor"))),
    element(0x7373, element(0x63C0, uint(0x63C4, 2)), element(0x67C8, text(0x45A3, "TITLE"), text(0x4487, "Second"))),
)
chapters = element(
    0x1043A770,
    element(
        0x45B9,
        element(0xB6, uint(0x73C4, 1), uint(0x91, 0), element(0x80, text(0x85, "One")), element(0x80, text(0x85, "Uno"))),
        # No end: it ends at the file's end.
        element(0xB6, uint(0x73C4, 2), uint(0x91, 1_000_000_000)),
        # No UID, and a start before the last one kept: both skipped.
        element(0xB6, uint(0x91, 2_000_000_000)),
        element(0xB6, uint(0x73C4, 4), uint(0x91, 500_000_000)),
    ),
)


def seek_head(tags_at, chapters_at):
    return element(
        0x114D9B74,
        element(0x4DBB, element(0x53AB, bytes.fromhex("1254C367")), element(0x53AC, struct.pack(">Q", tags_at))),
        element(0x4DBB, element(0x53AB, bytes.fromhex("1043A770")), element(0x53AC, struct.pack(">Q", chapters_at))),
    )


head_length = len(seek_head(0, 0)) + len(info) + len(tracks) + len(attachments)
tags_at = head_length + len(cluster)
chapters_at = tags_at + len(tags)
segment_body = seek_head(tags_at, chapters_at) + info + tracks + attachments + cluster + tags + chapters
unknown_size = bytes.fromhex("01FFFFFFFFFFFFFF")
with open(sys.argv[1], "wb") as out:
    out.write(ebml + bytes.fromhex("18538067") + unknown_size + segment_body)
