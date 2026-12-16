#!/usr/bin/env python3
"""Adds a Dolby Vision configuration record to a file's first video track,
for the foxden-probe tests (no ffmpeg encoder writes one, and ffmpeg's
Matroska muxer drops it on a stream copy).

  add-dovi-record.py <in.mp4> <out.mp4> <dvcC|dvvC> <record hex>
      A box in the first video sample entry. <in.mp4> must have its moov
      after mdat, so no chunk offset moves.
  add-dovi-record.py <in.mkv> <out.mkv> <dvcC|dvvC> <record hex>
      A BlockAdditionMapping in the first video TrackEntry. The segment is
      written again without SeekHead, Cues, Tags and Void elements, whose
      positions would move."""

import struct
import sys

CONTAINERS = {b"moov", b"trak", b"mdia", b"minf", b"stbl"}
VIDEO_ENTRIES = {b"hvc1", b"hev1", b"avc1", b"dvh1", b"dvhe"}


def boxes(data, start, end):
    at = start
    while at + 8 <= end:
        size, kind = struct.unpack(">I4s", data[at:at + 8])
        if size < 8:
            raise SystemExit("unsupported box size")
        yield at, size, kind
        at += size


def add(data, start, end, payload):
    """Returns `data` with `payload` appended to the first video sample
    entry under start..end, growing every enclosing box."""
    for at, size, kind in boxes(data, start, end):
        if kind in CONTAINERS:
            inner = add(data, at + 8, at + size, payload)
        elif kind == b"stsd":
            inner = add(data, at + 16, at + size, payload)
        elif kind in VIDEO_ENTRIES:
            body_end = at + size
            inner = data[:body_end] + payload + data[body_end:]
        else:
            continue
        if inner is None:
            continue
        grown = struct.pack(">I", size + len(payload))
        return inner[:at] + grown + inner[at + 4:]
    return None


def ebml_vint(data, at, keep_marker):
    first = data[at]
    length = 1
    while length <= 8 and not first & (0x80 >> (length - 1)):
        length += 1
    value = int.from_bytes(data[at:at + length], "big")
    if not keep_marker:
        value &= (1 << (7 * length)) - 1
    return value, length


def ebml_elements(data):
    at = 0
    while at < len(data):
        element_id, id_length = ebml_vint(data, at, True)
        size, size_length = ebml_vint(data, at + id_length, False)
        start = at + id_length + size_length
        yield element_id, data[start:start + size]
        at = start + size


def ebml_size(n):
    for length in range(1, 9):
        if n < (1 << (7 * length)) - 1:
            return (n | (1 << (7 * length))).to_bytes(length, "big")
    raise ValueError(n)


def ebml_element(element_id, body):
    return element_id.to_bytes((element_id.bit_length() + 7) // 8, "big") + ebml_size(len(body)) + body


DROPPED = {0x114D9B74, 0x1C53BB6B, 0x1254C367, 0xEC}  # SeekHead, Cues, Tags, Void


def add_to_matroska(data, kind, record):
    mapping = ebml_element(0x41E4, ebml_element(0x41E7, kind) + ebml_element(0x41ED, record))
    output = b""
    for element_id, body in ebml_elements(data):
        if element_id != 0x18538067:  # Segment
            output += ebml_element(element_id, body)
            continue
        segment = b""
        added = False
        for child_id, child in ebml_elements(body):
            if child_id in DROPPED:
                continue
            if child_id == 0x1654AE6B:  # Tracks
                entries = b""
                for entry_id, entry in ebml_elements(child):
                    if entry_id == 0xBF:
                        # CRC-32 (ffmpeg's muxer writes one first): stale
                        # once the tracks change, and no TrackEntry.
                        continue
                    is_video = (
                        entry_id == 0xAE
                        and dict(ebml_elements(entry)).get(0x83) == b"\x01"
                    )
                    if is_video and not added:
                        entry += mapping
                        added = True
                    entries += ebml_element(entry_id, entry)
                child = entries
            segment += ebml_element(child_id, child)
        if not added:
            raise SystemExit("no video track")
        output += ebml_element(element_id, segment)
    return output


def main():
    source, target, kind, record = sys.argv[1:5]
    data = open(source, "rb").read()
    if target.endswith(".mkv"):
        result = add_to_matroska(data, kind.encode(), bytes.fromhex(record))
        open(target, "wb").write(result)
        return
    tops = list(boxes(data, 0, len(data)))
    kinds = [kind_ for _, _, kind_ in tops]
    if kinds.index(b"moov") < kinds.index(b"mdat"):
        raise SystemExit("moov must follow mdat")
    body = bytes.fromhex(record)
    payload = struct.pack(">I4s", 8 + len(body), kind.encode()) + body
    result = add(data, 0, len(data), payload)
    if result is None:
        raise SystemExit("no video sample entry")
    open(target, "wb").write(result)


if __name__ == "__main__":
    main()
