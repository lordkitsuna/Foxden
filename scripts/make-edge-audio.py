#!/usr/bin/env python3
"""Hand-built audio fixtures for the jf-probe tests, for cases ffmpeg's
muxers never write. Text and silence only.

  make-edge-audio.py wav <out.wav>
      8-bit mono PCM with a wrong `fact` count, INFO tags (two that both
      mean "track"), cue points and `adtl` labels after the data.
  make-edge-audio.py flac <in.flac> <out.flac>
      Keeps <in.flac>'s STREAMINFO and audio frames, replaces the other
      metadata: a cue sheet, Vorbis comments with repeated keys, OGM
      chapters and a base64 picture, and padding."""

import base64
import struct
import sys


def riff_chunk(tag, body):
    return tag + struct.pack("<I", len(body)) + body + (b"\0" if len(body) % 2 else b"")


def make_wav(out):
    fmt = struct.pack("<HHIIHH", 1, 1, 8000, 8000, 1, 8)
    info = b"INFO" + riff_chunk(b"INAM", b"Cue test\0") + riff_chunk(b"IPRT", b"1\0") \
        + riff_chunk(b"ITRK", b"2\0") + riff_chunk(b"IENG", b"Engineer\0")
    cues = struct.pack("<I", 2)
    for cue_id, offset in ((1, 0), (2, 4000)):
        cues += struct.pack("<II4sIII", cue_id, offset, b"data", 0, 0, offset)
    labels = b"adtl" + riff_chunk(b"labl", struct.pack("<I", 1) + b"Start\0") \
        + riff_chunk(b"labl", struct.pack("<I", 2) + b"Middle\0")
    body = b"WAVE" + riff_chunk(b"fmt ", fmt) + riff_chunk(b"fact", struct.pack("<I", 1234)) \
        + riff_chunk(b"LIST", info) + riff_chunk(b"cue ", cues) \
        + riff_chunk(b"data", b"\x80" * 8000) + riff_chunk(b"LIST", labels)
    with open(out, "wb") as handle:
        handle.write(b"RIFF" + struct.pack("<I", len(body)) + body)


def flac_block(kind, body, last=False):
    return bytes([kind | (0x80 if last else 0)]) + len(body).to_bytes(3, "big") + body


def picture(kind, mime, description, width, height, data):
    return struct.pack(">I", kind) + struct.pack(">I", len(mime)) + mime \
        + struct.pack(">I", len(description)) + description \
        + struct.pack(">IIIII", width, height, 24, 0, len(data)) + data


def make_flac(source, out):
    with open(source, "rb") as handle:
        data = handle.read()
    assert data[:4] == b"fLaC"
    position, streaminfo = 4, None
    while True:
        header = data[position]
        size = int.from_bytes(data[position + 1:position + 4], "big")
        if header & 0x7F == 0:
            streaminfo = data[position + 4:position + 4 + size]
        position += 4 + size
        if header & 0x80:
            break
    frames = data[position:]
    # Cue sheet: two tracks and the lead-out (170).
    cue = b"\0" * 128 + struct.pack(">Q", 0) + b"\0" + b"\0" * 258 + bytes([3])
    for number, offset, isrc in ((1, 0, b"USABC2600001"), (2, 44100, b""), (170, 88200, b"")):
        cue += struct.pack(">QB", offset, number) + isrc.ljust(12, b"\0") + b"\0" * 14
        cue += bytes([1]) + struct.pack(">QB", 0, 1) + b"\0" * 3
    jpeg = b"\xff\xd8\xff\xe0" + b"\0" * 16
    comments = [
        b"TITLE=Edge flac",
        b"ARTIST=First",
        b"artist=Second",
        b"ALBUMARTIST=Various",
        b"DISCNUMBER=1",
        b"CHAPTER001=00:00:00.000",
        b"CHAPTER001NAME=Intro",
        b"CHAPTER002=00:00:01.5",
        b"CHAPTER002NAME=Late",
        b"WAVEFORMATEXTENSIBLE_CHANNEL_MASK=0x4",
        b"METADATA_BLOCK_PICTURE=" + base64.b64encode(picture(4, b"image/jpeg", b"Back", 10, 20, jpeg)),
    ]
    vorbis = struct.pack("<I", 6) + b"edgegn" + struct.pack("<I", len(comments))
    for comment in comments:
        vorbis += struct.pack("<I", len(comment)) + comment
    blocks = flac_block(0, streaminfo) + flac_block(5, cue) + flac_block(4, vorbis) \
        + flac_block(1, b"\0" * 16, last=True)
    with open(out, "wb") as handle:
        handle.write(b"fLaC" + blocks + frames)


if sys.argv[1] == "wav":
    make_wav(sys.argv[2])
else:
    make_flac(sys.argv[2], sys.argv[3])
