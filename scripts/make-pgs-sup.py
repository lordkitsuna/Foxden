#!/usr/bin/env python3
"""Writes a small PGS subtitle stream (`.sup`) by hand for the extraction
fixtures: two display sets with a 4x2 two-colour object, each followed by
a clearing set. Usage: make-pgs-sup.py <out.sup>"""
import struct
import sys

WIDTH, HEIGHT = 64, 36


def segment(pts, kind, payload):
    """One segment with its `PG` header (90 kHz times, dts = 0)."""
    return b"PG" + struct.pack(">IIBH", pts, 0, kind, len(payload)) + payload


def display_set(pts, number, show):
    pcs = struct.pack(">HHBHBBBB", WIDTH, HEIGHT, 0x10, number, 0x80, 0, 0, 1 if show else 0)
    if show:
        pcs += struct.pack(">HBBHH", 0, 0, 0, 8, 8)
    out = segment(pts, 0x16, pcs)
    out += segment(pts, 0x17, struct.pack(">BBHHHH", 1, 0, 8, 8, 4, 2))
    if show:
        palette = struct.pack(">BB", 0, 0) + bytes([1, 235, 128, 128, 255, 2, 16, 128, 128, 255])
        out += segment(pts, 0x14, palette)
        # Two lines of four pixels: colour 1 twice, colour 2 twice, each
        # line ended by 00 00.
        rle = bytes([1, 1, 2, 2, 0, 0, 2, 2, 1, 1, 0, 0])
        ods = struct.pack(">HBB", 0, 0, 0xC0) + (len(rle) + 4).to_bytes(3, "big")
        ods += struct.pack(">HH", 4, 2) + rle
        out += segment(pts, 0x15, ods)
    out += segment(pts, 0x80, b"")
    return out


def main():
    data = b""
    number = 0
    for start, end in ((0.3, 0.8), (1.1, 1.7)):
        data += display_set(round(start * 90000), number, True)
        data += display_set(round(end * 90000), number + 1, False)
        number += 2
    with open(sys.argv[1], "wb") as out:
        out.write(data)


main()
