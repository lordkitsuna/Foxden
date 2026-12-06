#!/usr/bin/env python3
"""Remuxes a clip's video and audio streams to MP4 with ffmpeg (-c copy)
and writes each track's sample entry as ffmpeg's mov muxer made it, one
line per stream: "<source stream index> <fourcc> <entry hex>". The fMP4
sample entry tests compare with it. HEVC is tagged hvc1 (dvh1 for Dolby
Vision profile 5) and Dolby Vision records are kept (-strict unofficial),
as Jellyfin asks for HLS.
Usage: dump-mp4-entries.py <ffmpeg-dir> <clip> <out.txt>"""

import json
import os
import struct
import subprocess
import sys
import tempfile

CONTAINERS = {b"moov", b"trak", b"mdia", b"minf", b"stbl"}


def entries(data):
    found = []

    def walk(data):
        i = 0
        while i + 8 <= len(data):
            size, kind = struct.unpack(">I4s", data[i:i + 8])
            header = 8
            if size == 1:
                size = struct.unpack(">Q", data[i + 8:i + 16])[0]
                header = 16
            body = data[i + header:i + size]
            if kind == b"stsd":
                entry = body[8:]
                found.append(entry[:struct.unpack(">I", entry[:4])[0]])
            elif kind in CONTAINERS:
                walk(body)
            i += size

    walk(data)
    return found


def main():
    tools, clip, out = sys.argv[1:4]
    probe = json.loads(subprocess.check_output(
        [os.path.join(tools, "ffprobe"), "-v", "quiet", "-print_format", "json", "-show_streams", clip]))
    streams = [stream for stream in probe["streams"]
               if stream.get("codec_type") in ("video", "audio")
               and not stream.get("disposition", {}).get("attached_pic")]
    arguments = [os.path.join(tools, "ffmpeg"), "-v", "error", "-y", "-i", clip]
    for stream in streams:
        arguments += ["-map", f"0:{stream['index']}"]
    for position, stream in enumerate(streams):
        if stream.get("codec_name") == "hevc":
            profiles = [side.get("dv_profile") for side in stream.get("side_data_list", [])]
            arguments += [f"-tag:{position}", "dvh1" if 5 in profiles else "hvc1"]
    with tempfile.TemporaryDirectory() as directory:
        target = os.path.join(directory, "remux.mp4")
        subprocess.check_call(arguments + ["-c", "copy", "-strict", "unofficial", "-f", "mp4", target])
        with open(target, "rb") as remuxed:
            made = entries(remuxed.read())
    with open(out, "w") as lines:
        for stream, entry in zip(streams, made):
            lines.write(f"{stream['index']} {entry[4:8].decode('latin1')} {entry.hex()}\n")


main()
