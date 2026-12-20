#!/usr/bin/env bash
# Generates the GPU decoder fixtures (P16.3, P16.6, P16.8): tiny
# elementary streams (Annex B .h264 and .hevc, AV1 .obu in the low
# overhead format, a temporal delimiter per temporal unit, VP9 in .ivf,
# a packet per sample) in testdata/video/, each with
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

# make_hevc <name> <size> <pix_fmt> <x265 parameters> [ffmpeg arguments...]:
# 24 frames of testsrc2 through libx265; the MD5s are of the decoded
# format (8 or 10 bits).
make_hevc() {
    local name=$1 size=$2 pix_fmt=$3 params=$4
    shift 4
    [[ -e $name.hevc ]] && return
    local temp
    temp=$(mktemp --suffix=.mkv)
    "$ffmpeg" "${common[@]}" -f lavfi -i "testsrc2=size=$size:rate=24:duration=1" \
        -c:v libx265 -pix_fmt "$pix_fmt" -x265-params "log-level=error:$params" "$@" "$temp"
    "$ffprobe" -v error -select_streams v:0 -show_entries packet=pts \
        -of csv=p=0 "$temp" > "$name.pts.txt"
    "$ffmpeg" "${common[@]}" -i "$temp" -c copy -bsf:v hevc_mp4toannexb -f hevc "$name.hevc"
    "$ffmpeg" "${common[@]}" -i "$name.hevc" -pix_fmt "$pix_fmt" -f framemd5 "$name.framemd5"
    rm -f "$temp"
}

# Main: B-frames (pyramid), four references, closed GOPs (IDR).
make_hevc hevc_main_bframes 96x64 yuv420p bframes=3:b-pyramid=1:ref=4:keyint=12:min-keyint=12:open-gop=0
# Open GOP: CRA pictures with leading (RASL) pictures after the first.
make_hevc hevc_open_gop 96x64 yuv420p bframes=3:open-gop=1:keyint=10:min-keyint=10
# Main 10.
make_hevc hevc_main10 96x64 yuv420p10le bframes=2:keyint=24
# Several slices per picture, and a size that is cropped.
make_hevc hevc_slices_cropped 200x140 yuv420p bframes=2:slices=3
# Wavefronts (WPP) with 16-pixel CTUs: 36 CTU rows, so each slice header
# carries 35 entry points, past cros-codecs 0.0.6's 32 (ADR 0075).
make_hevc hevc_wavefronts 64x576 yuv420p ctu=16:wpp=1:bframes=2:keyint=24
# Scaling lists on, the defaults (the SPS sends no lists).
make_hevc hevc_scaling_lists 96x64 yuv420p bframes=2:keyint=24:scaling-list=default
# Main 4:2:2 10 (range extensions): the GPU decoder declines it.
make_hevc hevc_422 96x64 yuv422p10le bframes=0
# HDR10: PQ in BT.2020 with mastering display (1000 cd/m²) and content
# light messages.
make_hevc hevc_hdr10 96x64 yuv420p10le "bframes=2:keyint=24:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):max-cll=1000,400:hdr10=1"
# hevc_hdr10.placebo<API>.yuv: its first four pictures tone mapped to
# BT.709 yuv420p by ffmpeg's libplacebo filter as Jellyfin asks (BT.2390,
# no peak detection; libplacebo's default scalers, as the stage uses).
# How libplacebo tone maps changes between versions and jellyfin-ffmpeg
# carries its own, so this needs an ffmpeg linked to the libplacebo the
# workspace builds with ($PLACEBO_FFMPEG, default ffmpeg on PATH; ADR
# 0050).
api=$(pkg-config --modversion libplacebo 2>/dev/null | cut -d. -f2)
placebo_ffmpeg=${PLACEBO_FFMPEG:-$(command -v ffmpeg || true)}
if [[ -n $api && ! -e hevc_hdr10.placebo$api.yuv ]]; then
    if [[ -n $placebo_ffmpeg ]] && ldd "$placebo_ffmpeg" | grep -q "libplacebo.so.$api "; then
        "$placebo_ffmpeg" -hide_banner -loglevel error -y \
            -init_hw_device vulkan=vk -filter_hw_device vk \
            -i hevc_hdr10.hevc -frames:v 4 \
            -vf "hwupload,libplacebo=format=yuv420p:tonemapping=bt.2390:peak_detect=0:color_primaries=bt709:color_trc=bt709:colorspace=bt709,hwdownload,format=yuv420p" \
            -f rawvideo "hevc_hdr10.placebo$api.yuv"
    else
        echo "no ffmpeg linked to libplacebo.so.$api: hevc_hdr10.placebo$api.yuv not made" >&2
    fi
fi

# make_av1 <name> <size> <pix_fmt> <SVT-AV1 parameters> [ffmpeg arguments...]:
# 24 frames of testsrc2 through SVT-AV1 (preset 8 unless the arguments
# say otherwise); the MD5s are libdav1d's decode without film grain
# (the GPU decoder's reconstruction; grain is applied after it).
make_av1() {
    local name=$1 size=$2 pix_fmt=$3 params=$4
    shift 4
    [[ -e $name.obu ]] && return
    local temp
    temp=$(mktemp --suffix=.mkv)
    SVT_LOG=1 "$ffmpeg" "${common[@]}" -f lavfi -i "testsrc2=size=${size}:rate=24:duration=1" \
        -c:v libsvtav1 -pix_fmt "$pix_fmt" -preset 8 -crf 40 -svtav1-params "$params" "$@" "$temp"
    "$ffprobe" -v error -select_streams v:0 -show_entries packet=pts \
        -of csv=p=0 "$temp" > "$name.pts.txt"
    "$ffmpeg" "${common[@]}" -i "$temp" -c copy -f obu "$name.obu"
    "$ffmpeg" "${common[@]}" -c:v libdav1d -export_side_data film_grain -i "$name.obu" \
        -pix_fmt "$pix_fmt" -f framemd5 "$name.framemd5"
    rm -f "$temp"
}

# Main: SVT-AV1's hierarchical GOP, with hidden frames shown later by
# show_existing_frame, and skip mode.
make_av1 av1_main 96x64 yuv420p lp=1
# Main, 10 bits (high_bitdepth).
make_av1 av1_main10 96x64 yuv420p10le lp=1
# Four tiles (2x2) in each frame OBU; CDEF on some frames.
make_av1 av1_tiles 128x128 yuv420p lp=1:tile-columns=1:tile-rows=1
# A key frame every 8 frames.
make_av1 av1_keyframes 96x64 yuv420p lp=1:keyint=8:irefresh-type=2
# Intra-only frames decoded hidden and shown later (forward keyframes as
# SVT-AV1 codes them).
make_av1 av1_intra_only 96x64 yuv420p lp=1:keyint=8:irefresh-type=1
# Overlay frames: more frames decoded than temporal units.
make_av1 av1_overlay 96x64 yuv420p lp=1:enable-overlays=1
# Film grain parameters on every frame.
make_av1 av1_film_grain 96x64 yuv420p lp=1:film-grain=8
# Strong grain (SVT-AV1 models the noise added to its source), and its
# pictures as shown with grain added by libdav1d (the specification's
# synthesis) for the stage's film grain (P16.8d2): yuv420p, every frame.
make_av1 av1_heavy_grain 96x64 yuv420p lp=1:film-grain=50 -vf noise=alls=40:allf=t+u
if [[ ! -e av1_heavy_grain.grain.yuv ]]; then
    "$ffmpeg" "${common[@]}" -c:v libdav1d -i av1_heavy_grain.obu -pix_fmt yuv420p \
        -f rawvideo av1_heavy_grain.grain.yuv
fi
# Loop restoration (self-guided) at a slow preset.
make_av1 av1_restoration 128x128 yuv420p lp=1 -preset 2 -crf 50

# vp9_encode <output.ivf> <size> <frames> <pix_fmt> <passes> [libvpx arguments...]:
# testsrc2 through libvpx-vp9 into IVF; alt-ref (hidden) frames need two
# passes.
vp9_encode() {
    local output=$1 size=$2 frames=$3 pix_fmt=$4 passes=$5
    shift 5
    local source=(-f lavfi -i "testsrc2=size=${size}:rate=24" -frames:v "$frames")
    local encode=(-c:v libvpx-vp9 -pix_fmt "$pix_fmt" "$@")
    if [[ $passes == 2 ]]; then
        local log
        log=$(mktemp)
        "$ffmpeg" "${common[@]}" "${source[@]}" "${encode[@]}" -pass 1 -passlogfile "$log" -f null -
        "$ffmpeg" "${common[@]}" "${source[@]}" "${encode[@]}" -pass 2 -passlogfile "$log" -f ivf "$output"
        rm -f "$log"*
    else
        "$ffmpeg" "${common[@]}" "${source[@]}" "${encode[@]}" -f ivf "$output"
    fi
}

# vp9_checks <name> <pix_fmt>: the packets' timestamps and ffmpeg's MD5s
# (its native decoder's, equal to libvpx's on these clips).
vp9_checks() {
    local name=$1 pix_fmt=$2
    "$ffprobe" -v error -select_streams v:0 -show_entries packet=pts \
        -of csv=p=0 "$name.ivf" > "$name.pts.txt"
    "$ffmpeg" "${common[@]}" -c:v vp9 -i "$name.ivf" -pix_fmt "$pix_fmt" \
        -noautoscale -f framemd5 "$name.framemd5"
}

# make_vp9 <name> <size> <pix_fmt> <passes> [libvpx arguments...]: 24 frames.
make_vp9() {
    local name=$1 size=$2 pix_fmt=$3 passes=$4
    shift 4
    [[ -e $name.ivf ]] && return
    vp9_encode "$name.ivf" "$size" 24 "$pix_fmt" "$passes" "$@"
    vp9_checks "$name" "$pix_fmt"
}

# Alt-ref frames in several layers: hidden frames in superframes, shown
# later by show_existing_frame.
alt_ref=(-b:v 100k -auto-alt-ref 6 -lag-in-frames 25)
make_vp9 vp9_altref 96x64 yuv420p 2 "${alt_ref[@]}"
# Profile 2, 10 bits.
make_vp9 vp9_profile2 96x64 yuv420p10le 2 "${alt_ref[@]}"
# Backward probability adaptation (frame_parallel_decoding_mode 0).
make_vp9 vp9_backward_adaptation 96x64 yuv420p 2 "${alt_ref[@]}" -frame-parallel 0
# A size that is no multiple of 8.
make_vp9 vp9_odd_size 98x58 yuv420p 2 "${alt_ref[@]}"
# Two tile columns (they need a width over 448).
make_vp9 vp9_tiles 456x64 yuv420p 1 -b:v 200k -tile-columns 6
# Every frame error resilient.
make_vp9 vp9_error_resilient 96x64 yuv420p 1 -b:v 100k -error-resilient default
# Segmentation with quantizer deltas, temporally predicted maps.
make_vp9 vp9_segmentation 96x64 yuv420p 2 -b:v 100k -aq-mode 1 -frame-parallel 0
# Cyclic refresh: a new segment map every frame.
make_vp9 vp9_cyclic_refresh 96x64 yuv420p 1 -b:v 100k -aq-mode 3 -deadline realtime -cpu-used 8
# A key frame with a new size halfway: 12 frames at 96x64, 12 at 128x96,
# the second clip's packets appended to the first's with their
# timestamps continued.
if [[ ! -e vp9_resize.ivf ]]; then
    first=$(mktemp --suffix=.ivf)
    second=$(mktemp --suffix=.ivf)
    vp9_encode "$first" 96x64 12 yuv420p 1 -b:v 100k
    vp9_encode "$second" 128x96 12 yuv420p 1 -b:v 100k
    python3 -I - "$first" "$second" vp9_resize.ivf <<'PYTHON'
import struct
import sys

def packets(path):
    data = open(path, "rb").read()
    header, position, found = data[:32], 32, []
    while position < len(data):
        size, pts = struct.unpack_from("<IQ", data, position)
        found.append((pts, data[position + 12:position + 12 + size]))
        position += 12 + size
    return header, found

header, first = packets(sys.argv[1])
_, second = packets(sys.argv[2])
offset = first[-1][0] + 1
joined = first + [(pts + offset, payload) for pts, payload in second]
header = header[:24] + struct.pack("<I", len(joined)) + header[28:]
with open(sys.argv[3], "wb") as output:
    output.write(header)
    for pts, payload in joined:
        output.write(struct.pack("<IQ", len(payload), pts) + payload)
PYTHON
    rm -f "$first" "$second"
    vp9_checks vp9_resize yuv420p
fi
