#!/usr/bin/env bash
# Generates the GPU decoder fixtures (PLAN P16.3): tiny Annex B
# elementary streams in testdata/video/, each with
#   <name>.pts.txt   the packets' presentation times in decode order
#                    (sorting them gives the output order), and
#   <name>.framemd5  jellyfin-ffmpeg's decode, one MD5 per output frame.
#
# Usage: scripts/gen-video-fixtures.sh [ffmpeg-dir] (jellyfin-ffmpeg's)
# Clips are regenerated only when missing; delete one to remake it.
set -euo pipefail

bin=${1:-}
ffmpeg=${bin:+$bin/}ffmpeg
ffprobe=${bin:+$bin/}ffprobe
out=$(cd "$(dirname "$0")/.." && pwd)/testdata/video
mkdir -p "$out"
cd "$out"

common=(-hide_banner -loglevel error -y -fflags +bitexact -flags:v +bitexact)

# make <name> <size> <x264 arguments...>: 24 frames of testsrc2.
make() {
    local name=$1 size=$2
    shift 2
    [[ -e $name.h264 ]] && return
    local temp
    temp=$(mktemp --suffix=.mkv)
    "$ffmpeg" "${common[@]}" -f lavfi -i "testsrc2=size=$size:rate=24:duration=1" \
        -c:v libx264 -pix_fmt yuv420p "$@" "$temp"
    "$ffprobe" -v error -select_streams v:0 -show_entries packet=pts \
        -of csv=p=0 "$temp" > "$name.pts.txt"
    "$ffmpeg" "${common[@]}" -i "$temp" -c copy -bsf:v h264_mp4toannexb -f h264 "$name.h264"
    "$ffmpeg" "${common[@]}" -i "$name.h264" -pix_fmt yuv420p -f framemd5 "$name.framemd5"
    rm -f "$temp"
}

# I and P frames only, CAVLC.
make h264_baseline 96x64 -profile:v baseline -x264-params keyint=12:min-keyint=12
# B-frames (pyramid), four references, CABAC, 8x8 transforms.
make h264_high_bframes 96x64 -profile:v high -bf 3 -refs 4 -x264-params b-pyramid=normal:keyint=24
# Four slices per picture, B-frames.
make h264_slices 96x64 -profile:v main -bf 2 -slices 4
# High profile with CAVLC and weighted P prediction.
make h264_high_cavlc 96x64 -profile:v high -coder 0 -bf 1 -x264-params weightp=2
# A size that is not a whole number of macroblocks (cropped).
make h264_cropped 100x60 -profile:v high -bf 2
# Open GOP: recovery points instead of IDR pictures after the first.
make h264_open_gop 96x64 -profile:v high -bf 2 -x264-params open-gop=1:keyint=8:min-keyint=8
# Custom quantisation matrices (scaling lists in the SPS).
make h264_scaling_lists 96x64 -profile:v high -bf 2 -x264-params cqm=jvt
# Interlaced coding (frame_mbs_only_flag 0): the GPU decoder declines it.
make h264_interlaced 96x64 -profile:v high -flags +ildct+ilme -x264-params tff=1
