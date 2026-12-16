#!/usr/bin/env python3
"""Hand-built audio fixtures for the foxden-probe tests, for cases ffmpeg's
muxers never write. Text and silence only.

  make-edge-audio.py wav <out.wav>
      8-bit mono PCM with a wrong `fact` count, INFO tags (two that both
      mean "track"), cue points and `adtl` labels after the data.
  make-edge-audio.py id3v24 <in.mp3> <out.mp3>
      An ID3v2.4 tag (chapters, TXXX, TYER/TDAT, an unsynchronised frame,
      a non-syncsafe size, COMM, PRIV, a PNG named as JPEG) in front of
      <in.mp3>'s frames, and an ID3v1 tag that must be ignored.
  make-edge-audio.py id3v1 <in.mp3> <out.mp3>
      <in.mp3>'s frames with only an ID3v1 tag.
  make-edge-audio.py id3flac <in.flac> <out.flac>
      An ID3v2.3 tag in front of <in.flac>'s STREAMINFO and frames.
  make-edge-audio.py oggcut <in.ogg> <out.ogg>
      <in.ogg> without its first two audio pages (a stream cut mid-way).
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




def id3_frame(frame_id, body, flags=0, syncsafe=True):
    size = len(body)
    if syncsafe:
        size = (size & 0x7F) | ((size & 0x3F80) << 1) | ((size & 0x1FC000) << 2) | ((size & 0xFE00000) << 3)
    return frame_id + struct.pack(">IH", size, flags) + body


def id3_tag(frames, version=4):
    body = b"".join(frames)
    size = len(body)
    synced = bytes([(size >> 21) & 0x7F, (size >> 14) & 0x7F, (size >> 7) & 0x7F, size & 0x7F])
    return b"ID3" + bytes([version, 0, 0]) + synced + body


def id3v1(title, artist, track, genre):
    return b"TAG" + title.ljust(30, b"\0") + artist.ljust(30, b"\0") + b"Old album".ljust(30, b"\0") \
        + b"1999" + b"Old comment".ljust(28, b"\0") + bytes([0, track, genre])


def make_mp3(kind, source, out):
    with open(source, "rb") as handle:
        frames = handle.read()
    if kind == "id3v1":
        data = frames + id3v1(b"V1 title  ", b"V1 artist", 7, 17)
    else:
        png = b"\x89PNG\r\n\x1a\n" + b"\0" * 24
        chapter_title = id3_frame(b"TIT2", b"\3Part one")
        tag = id3_tag([
            id3_frame(b"TIT2", b"\3Edge title"),
            id3_frame(b"TIT2", b"\3Ignored second title"),
            id3_frame(b"TPE1", b"\1\xff\xfeA\0r\0t\0\0\0"),
            id3_frame(b"TCON", b"\0(17)"),
            id3_frame(b"TYER", b"\0" + b"2026"),
            id3_frame(b"TDAT", b"\0" + b"2011"),
            id3_frame(b"TXXX", b"\3MusicBrainz Album Id\0abc-123"),
            id3_frame(b"COMM", b"\0eng" + b"Notes\0" + b"A described comment"),
            id3_frame(b"COMM", b"\0eng" + b"\0" + b"Plain comment"),
            # Unsynchronised frame: 0xFF 0x00 becomes 0xFF.
            id3_frame(b"TPUB", b"\0Pub\xff\0lisher", flags=0x0002),
            id3_frame(b"PRIV", b"owner@example\0\x01\x02AB\\"),
            id3_frame(b"APIC", b"\0image/JPEG\0" + bytes([3]) + b"Cover   \0" + png),
            id3_frame(b"CHAP", b"ch0\0" + struct.pack(">IIII", 0, 1000, 0xFFFFFFFF, 0xFFFFFFFF) + chapter_title),
            id3_frame(b"CHAP", b"ch1\0" + struct.pack(">IIII", 1000, 2000, 0xFFFFFFFF, 0xFFFFFFFF)),
            # A plain (not syncsafe) size larger than 0x7F, as some writers use.
            id3_frame(b"TCOM", b"\0" + b"C" * 200, syncsafe=False),
        ])
        data = tag + frames + id3v1(b"Never used", b"Nobody", 1, 0)
    with open(out, "wb") as handle:
        handle.write(data)


def make_id3_flac(source, out):
    """STREAMINFO and frames only (no Vorbis comments), behind an ID3 tag:
    ffmpeg then takes the ID3 tags."""
    with open(source, "rb") as handle:
        data = handle.read()
    position, streaminfo = 4, None
    while True:
        header = data[position]
        size = int.from_bytes(data[position + 1:position + 4], "big")
        if header & 0x7F == 0:
            streaminfo = data[position + 4:position + 4 + size]
        position += 4 + size
        if header & 0x80:
            break
    flac = b"fLaC" + flac_block(0, streaminfo, last=True) + data[position:]
    tag = id3_tag([id3_frame(b"TIT2", b"\3ID3 title"), id3_frame(b"TPE1", b"\3ID3 artist")], version=3)
    with open(out, "wb") as handle:
        handle.write(tag + flac)


def ogg_pages(data):
    position = 0
    while position < len(data):
        assert data[position:position + 4] == b"OggS"
        count = data[position + 26]
        size = sum(data[position + 27:position + 27 + count])
        end = position + 27 + count + size
        yield data[position:end]
        position = end


def make_ogg_cut(source, out):
    """Drops the first two audio pages, so the stream starts mid-way (and
    mid-packet): the start comes from the Vorbis packet durations."""
    with open(source, "rb") as handle:
        pages = list(ogg_pages(handle.read()))
    kept, dropped = [], 0
    for page in pages:
        granule = struct.unpack("<q", page[6:14])[0]
        if granule > 0 and dropped < 2:
            dropped += 1
            continue
        kept.append(page)
    with open(out, "wb") as handle:
        handle.write(b"".join(kept))


if sys.argv[1] == "wav":
    make_wav(sys.argv[2])
elif sys.argv[1] == "flac":
    make_flac(sys.argv[2], sys.argv[3])
elif sys.argv[1] == "oggcut":
    make_ogg_cut(sys.argv[2], sys.argv[3])
elif sys.argv[1] == "id3flac":
    make_id3_flac(sys.argv[2], sys.argv[3])
else:
    make_mp3(sys.argv[1], sys.argv[2], sys.argv[3])
