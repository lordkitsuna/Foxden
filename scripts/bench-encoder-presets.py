#!/usr/bin/env python3
# Encoder preset benchmark (ADR 0025): x264 speed per preset as ffmpeg's
# `speed=` reports it, with Jellyfin's x264 options, on generated grainy
# sources at 720p and 1080p, and the quality (PSNR) of veryfast against
# medium. Needs jellyfin-ffmpeg (JELLYFIN_FFMPEG_DIR or the tools folder).
#
#   scripts/bench-encoder-presets.py [seconds] [work folder]
import os
import re
import subprocess
import sys

FFMPEG = os.path.join(
    os.environ.get('JELLYFIN_FFMPEG_DIR', '/home/claude/tools/jellyfin-ffmpeg'), 'ffmpeg')
JELLYFIN_X264 = 'subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0'
PRESETS = ['ultrafast', 'superfast', 'veryfast', 'faster', 'fast', 'medium', 'slow']
SECONDS = int(sys.argv[1]) if len(sys.argv) > 1 else 20
WORK = sys.argv[2] if len(sys.argv) > 2 else '/tmp/bench-presets'


def source(size):
    """A grainy test pattern (film-like noise defeats easy motion search)."""
    path = os.path.join(WORK, f'grain-{size}.mkv')
    if not os.path.exists(path):
        subprocess.run([FFMPEG, '-hide_banner', '-loglevel', 'error', '-nostdin', '-y',
                        '-f', 'lavfi', '-i',
                        f'testsrc2=size={size}:rate=24000/1001,noise=alls=20:allf=t+u',
                        '-t', str(SECONDS), '-c:v', 'libx264', '-preset', 'ultrafast',
                        '-crf', '12', path], check=True)
    return path


def encode(path, preset, output='-', extra=()):
    """Encodes as our HLS command lines do (CRF 23 capped at 4 Mb/s)."""
    result = subprocess.run([FFMPEG, '-hide_banner', '-nostdin', '-y', '-i', path,
                             '-c:v', 'libx264', '-preset', preset, '-crf', '23',
                             '-maxrate', '4000000', '-bufsize', '8000000',
                             '-x264opts', JELLYFIN_X264, *extra, '-an',
                             '-f', 'matroska' if output != '-' else 'null', output],
                            capture_output=True, text=True, check=True)
    speeds = re.findall(r'speed=\s*([0-9.]+)x', result.stderr)
    return float(speeds[-1]) if speeds else None


def psnr(path, preset):
    encoded = os.path.join(WORK, 'quality.mkv')
    encode(path, preset, encoded)
    result = subprocess.run([FFMPEG, '-hide_banner', '-nostdin', '-i', encoded, '-i', path,
                             '-lavfi', 'psnr', '-f', 'null', '-'],
                            capture_output=True, text=True, check=True)
    return re.findall(r'average:([0-9.inf]+)', result.stderr)[-1]


os.makedirs(WORK, exist_ok=True)
for size in ['1280x720', '1920x1080']:
    path = source(size)
    speeds = [f'{preset} {encode(path, preset)}x' for preset in PRESETS]
    print(size, '; '.join(speeds), flush=True)
    print(size, 'PSNR veryfast', psnr(path, 'veryfast'), 'medium', psnr(path, 'medium'),
          flush=True)
