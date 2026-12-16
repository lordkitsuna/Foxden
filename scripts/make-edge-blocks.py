#!/usr/bin/env python3
"""Writes a small hand-built Matroska file for the foxden-probe demuxer tests:
block forms ffmpeg's muxer never writes. Xiph, EBML and fixed lacing on a
PCM track; header stripping and zlib compression on text tracks; block
groups with references and durations; Cues for seeking; and a second
cluster of unknown size. Usage: make-edge-blocks.py <out.mkv>"""

import struct
import sys
import zlib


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


def frames(count, length, seed):
    return [bytes((seed + index * 7 + byte) % 256 for byte in range(length)) for index in range(count)]


def block(track, relative, flags, payload):
    return size(track) + struct.pack(">hB", relative, flags) + payload


def xiph(parts):
    head = bytes([len(parts) - 1])
    for part in parts[:-1]:
        length = len(part)
        head += b"\xff" * (length // 255) + bytes([length % 255])
    return head + b"".join(parts)


def ebml_laced(parts):
    head = bytes([len(parts) - 1]) + size(len(parts[0]))
    for previous, part in zip(parts, parts[1:-1]):
        difference = len(part) - len(previous)
        # A one-byte signed vint: bias 63.
        head += bytes([0x80 | (difference + 63)])
    return head + b"".join(parts)


def fixed(parts):
    return bytes([len(parts) - 1]) + b"".join(parts)


ebml = element(
    0x1A45DFA3,
    uint(0x4286, 1), uint(0x42F7, 1), uint(0x42F2, 4), uint(0x42F3, 8),
    text(0x4282, "matroska"), uint(0x4287, 4), uint(0x4285, 2),
)
info = element(0x1549A966, uint(0x2AD7B1, 1_000_000), element(0x4489, struct.pack(">d", 2000.0)))


def encodings(algorithm, settings=b""):
    compression = uint(0x4254, algorithm) + (element(0x4255, settings) if settings else b"")
    return element(0x6D80, element(0x6240, uint(0x5031, 0), uint(0x5032, 1), element(0x5034, compression)))


tracks = element(
    0x1654AE6B,
    element(0xAE, uint(0xD7, 1), uint(0x73C5, 11), uint(0x83, 2), text(0x86, "A_PCM/INT/LIT"),
            uint(0x23E383, 1_000_000),
            element(0xE1, element(0xB5, struct.pack(">f", 48000.0)), uint(0x9F, 2), uint(0x6264, 16))),
    element(0xAE, uint(0xD7, 2), uint(0x73C5, 22), uint(0x83, 0x11), text(0x86, "S_TEXT/UTF8"),
            encodings(3, b"Hel")),
    element(0xAE, uint(0xD7, 3), uint(0x73C5, 33), uint(0x83, 0x11), text(0x86, "S_TEXT/UTF8"),
            encodings(0)),
)

pcm = frames(9, 8, 1)
first_cluster = element(
    0x1F43B675,
    uint(0xE7, 0),
    element(0xA3, block(1, 0, 0x80 | 0x02, xiph([pcm[0][:4], pcm[1], pcm[2] + pcm[3]]))),
    element(0xA3, block(1, 4, 0x80 | 0x06, ebml_laced([pcm[4], pcm[5][:4], pcm[6] + pcm[6][:4]]))),
    element(0xA3, block(1, 7, 0x80 | 0x04, fixed([pcm[7], pcm[8]]))),
    element(0xA3, block(2, 10, 0x80, b"lo")),
    element(0xA0, element(0xA1, block(3, 20, 0x00, zlib.compress(b"compressed text"))), uint(0x9B, 300)),
)
second_payload = (
    uint(0xE7, 1000)
    + element(0xA0, element(0xA1, block(1, 0, 0x00, pcm[0])), element(0xFB, b"\xfe"))
    + element(0xA0, element(0xA1, block(2, 5, 0x00, b"lo there")), uint(0x9B, 250))
    + element(0xA3, block(1, 1, 0x80, pcm[1]))
)
# An unknown-size cluster runs until the next top-level element.
second_cluster = bytes.fromhex("1F43B675") + bytes.fromhex("01FFFFFFFFFFFFFF") + second_payload


def seek_head(cues_at):
    return element(0x114D9B74, element(0x4DBB, element(0x53AB, bytes.fromhex("1C53BB6B")),
                                       element(0x53AC, struct.pack(">Q", cues_at))))


def cues(first_at, second_at):
    def point(time, at):
        return element(0xBB, uint(0xB3, time), element(0xB7, uint(0xF7, 1), element(0xF1, struct.pack(">Q", at))))
    return element(0x1C53BB6B, point(0, first_at), point(1000, second_at))


head = len(seek_head(0)) + len(info) + len(tracks)
first_at = head
second_at = first_at + len(first_cluster)
cues_at = second_at + len(second_cluster)
segment = seek_head(cues_at) + info + tracks + first_cluster + second_cluster + cues(first_at, second_at)
with open(sys.argv[1], "wb") as out:
    out.write(ebml + bytes.fromhex("18538067") + size(len(segment)) + segment)
