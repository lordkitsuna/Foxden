#!/usr/bin/env python3
# GPU encode quality levels (docs/performance.md): every Vulkan Video
# quality level the device offers, H.264, HEVC and AV1 (CODECS, comma
# separated, picks some; X264=0 leaves x264 out), with x264 veryfast and
# medium as our software path runs them for scale, scored against the
# reference with PSNR, SSIM (luma) and VMAF (v0.6.1).
#
#   scripts/bench-gpu-quality-levels.py WORK CLIP.y4m...
#
# Each clip (raw y4m, such as Xiph's derf sequences) is made into a
# nearly lossless H.264 reference at 1080p and 720p; the GPU encodes it
# with the ignored test `quality_levels::encode_at_every_level`
# (foxden-gpu), capped as our HLS playbacks are. Needs jellyfin-ffmpeg
# (JELLYFIN_FFMPEG_DIR) and an ffmpeg built with libvmaf (VMAF_FFMPEG,
# default `ffmpeg`).
import os
import re
import subprocess
import sys
import time

FFMPEG = os.path.join(os.environ['JELLYFIN_FFMPEG_DIR'], 'ffmpeg')
VMAF_FFMPEG = os.environ.get('VMAF_FFMPEG', 'ffmpeg')
JELLYFIN_X264 = 'subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0'
# Output height and bit rates (bit/s).
OUTPUTS = [(1080, [4_000_000, 8_000_000]), (720, [3_000_000])]
X264_PRESETS = ['veryfast', 'medium']


def run(arguments):
    return subprocess.run(arguments, capture_output=True, text=True, check=True)


def frame_rate(clip):
    with open(clip, 'rb') as file:
        header = file.readline().decode()
    numerator, denominator = re.search(r' F(\d+):(\d+)', header).groups()
    return int(numerator), int(denominator)


def reference(work, clip, height):
    """The clip at `height`, H.264 at QP 4 (what both encoders read)."""
    name = os.path.splitext(os.path.basename(clip))[0]
    path = os.path.join(work, f'{name}-{height}p.h264')
    if not os.path.exists(path):
        run([FFMPEG, '-hide_banner', '-nostdin', '-y', '-i', clip,
             '-vf', f'scale=-2:{height}:flags=lanczos', '-pix_fmt', 'yuv420p',
             '-c:v', 'libx264', '-preset', 'medium', '-qp', '4', '-bf', '0',
             '-f', 'h264', path])
    return path


def raw_input(path, rate):
    """ffmpeg input options for a raw Annex B stream at `rate`."""
    kind = {'hevc': 'hevc', 'av1': 'obu'}.get(path.rsplit('.', 1)[-1], 'h264')
    return ['-f', kind, '-framerate', f'{rate[0]}/{rate[1]}', '-i', path]


def scores(encoded, reference_path, rate):
    """Y PSNR, Y SSIM and VMAF of `encoded` against the reference."""
    encoded_input = (raw_input(encoded, rate) if encoded.endswith(('.h264', '.hevc', '.av1'))
                     else ['-i', encoded])
    inputs = [*encoded_input, *raw_input(reference_path, rate)]
    # Pictures are paired by number: Matroska's millisecond timestamps
    # drift against exact ones at 24 fps and would pair the wrong ones.
    # A time base of one picture keeps the numbers exact.
    numbered = f'settb={rate[1]}/{rate[0]},setpts=N'
    result = run([VMAF_FFMPEG, '-hide_banner', '-nostdin', *inputs, '-lavfi',
                  f'[0:v]{numbered},split=3[e1][e2][e3];'
                  f'[1:v]{numbered},split=3[r1][r2][r3];'
                  '[e1][r1]psnr;[e2][r2]ssim;'
                  '[e3][r3]libvmaf=model=version=vmaf_v0.6.1:n_threads=8',
                  '-f', 'null', '-'])
    psnr = float(re.findall(r'PSNR y:([0-9.inf]+)', result.stderr)[-1])
    ssim = float(re.findall(r'SSIM Y:([0-9.]+)', result.stderr)[-1])
    vmaf = float(re.findall(r'VMAF score: ([0-9.]+)', result.stderr)[-1])
    return psnr, ssim, vmaf


def frames(path, rate):
    result = run([FFMPEG, '-hide_banner', '-nostdin', *raw_input(path, rate),
                  '-f', 'null', '-'])
    return int(re.findall(r'frame=\s*(\d+)', result.stderr)[-1])


def x264(work, reference_path, rate, count, preset, bitrate):
    """Encodes as our HLS command lines do (CRF 23 capped at the rate)."""
    stem = os.path.splitext(os.path.basename(reference_path))[0]
    output = os.path.join(work, f'{stem}-{bitrate // 1000}k.x264-{preset}.mkv')
    started = time.monotonic()
    run([FFMPEG, '-hide_banner', '-nostdin', '-y', *raw_input(reference_path, rate),
         '-c:v', 'libx264', '-preset', preset, '-crf', '23',
         '-maxrate', str(bitrate), '-bufsize', str(2 * bitrate),
         '-x264opts', JELLYFIN_X264, '-g', str(count), '-an', output])
    return output, count / (time.monotonic() - started)


def gpu(work, jobs):
    """Runs the GPU encodes; their outputs and speeds (frames per second)."""
    jobs_path = os.path.join(work, 'jobs.txt')
    with open(jobs_path, 'w') as file:
        for job in jobs:
            file.write(' '.join(str(part) for part in job) + '\n')
    result = subprocess.run(
        ['cargo', 'test', '-q', '-p', 'foxden-gpu', '--test', 'integration',
         'quality_levels::encode_at_every_level', '--', '--ignored', '--nocapture'],
        env={**os.environ, 'FOXDEN_QUALITY_JOBS': jobs_path,
             'FOXDEN_QUALITY_CODECS': os.environ.get('CODECS', '')},
        capture_output=True, text=True, check=True)
    made = []
    for line in result.stdout.splitlines():
        if line.startswith('ENCODED '):
            _, path, speed = line.split()
            made.append((path, float(speed)))
        elif line.startswith('DECLINED '):
            print(line, file=sys.stderr)
    return made


def kilobits(path, count, rate):
    seconds = count * rate[1] / rate[0]
    return os.path.getsize(path) * 8 / seconds / 1000


def main():
    # Absolute: the GPU test runs in its crate's folder.
    work = os.path.abspath(sys.argv[1])
    clips = [os.path.abspath(clip) for clip in sys.argv[2:]]
    os.makedirs(work, exist_ok=True)
    jobs = []
    references = []
    for clip in clips:
        rate = frame_rate(clip)
        for height, bitrates in OUTPUTS:
            path = reference(work, clip, height)
            count = frames(path, rate)
            for bitrate in bitrates:
                stem = os.path.join(work, f'{os.path.basename(path)[:-5]}-{bitrate // 1000}k')
                # 16:9 clips: 1920x1080 and 1280x720.
                jobs.append((path, stem, rate[0], rate[1], bitrate, height * 16 // 9, height))
                references.append((path, stem, rate, count, bitrate))
    made = gpu(work, jobs)
    print('| Clip | Output | Encoder | kbit/s | fps | PSNR Y | SSIM Y | VMAF |')
    print('|---|---|---|---|---|---|---|---|')
    for path, stem, rate, count, bitrate in references:
        rows = [(os.path.basename(output)[len(os.path.basename(stem)) + 1:].rsplit('.', 1)[0],
                 output, speed)
                for output, speed in made if output.startswith(stem + '.')]
        for preset in X264_PRESETS if os.environ.get('X264') != '0' else []:
            output, speed = x264(work, path, rate, count, preset, bitrate)
            rows.append((f'x264 {preset}', output, speed))
        clip = os.path.basename(path)[:-5]
        for encoder, output, speed in rows:
            psnr, ssim, vmaf = scores(output, path, rate)
            size = kilobits(output, count, rate)
            print(f'| {clip} | {bitrate // 1000}k | {encoder} | {size:.0f} | {speed:.0f} '
                  f'| {psnr:.2f} | {ssim:.4f} | {vmaf:.2f} |', flush=True)


if __name__ == '__main__':
    main()
