#!/usr/bin/env bash
# Generates the codec conformance clips (ADR 0040) in testdata/codecs/:
# short Matroska files, each one audio stream made by jellyfin-ffmpeg's
# encoders from a signal richer than the probe fixtures' sine tones
# (several tones per channel, a chirp and quiet noise), in the settings
# the decoders must handle. The harness decodes each natively and
# compares with jellyfin-ffmpeg's decode, so no oracle files are kept.
#
# Usage: scripts/gen-codec-vectors.sh [ffmpeg-dir]
# Clips are made only when missing; delete one to remake it.
set -euo pipefail

bin=${1:-}
ffmpeg=${bin:+$bin/}ffmpeg
out=$(cd "$(dirname "$0")/.." && pwd)/testdata/codecs
mkdir -p "$out"
cd "$out"

common=(-hide_banner -loglevel error -y -fflags +bitexact -flags:a +bitexact)

# One expression per channel: two tones, a chirp, quiet noise.
channel() {
  local base=$1 second=$2
  echo "0.25*sin(2*PI*${base}*t)+0.15*sin(2*PI*${second}*t)+0.1*sin(2*PI*(200+2000*t)*t)+0.02*(random(${base})-0.5)"
}
signal() { # channels rate seconds
  local channels=$1 rate=$2 seconds=$3 expressions=() pitches=(440 554 659 330 110 880 740 494)
  for ((i = 0; i < channels; i++)); do
    expressions+=("$(channel "${pitches[$i]}" $((pitches[$i] * 5 / 2)))")
  done
  local joined
  joined=$(IFS='|'; echo "${expressions[*]}")
  echo "aevalsrc=${joined}:s=${rate}:d=${seconds}"
}

make() { # name channels rate seconds encoder-options...
  local name=$1 channels=$2 rate=$3 seconds=$4
  shift 4
  [[ -f "$name.mka" ]] && return
  "$ffmpeg" "${common[@]}" -f lavfi -i "$(signal "$channels" "$rate" "$seconds")" "$@" "$name.mka"
}

# MP3 and MP2 (P17.2a).
make mp3_cbr_stereo_44k 2 44100 2 -c:a libmp3lame -b:a 128k
make mp3_vbr_joint_48k 2 48000 2 -c:a libmp3lame -q:a 2 -joint_stereo 1
make mp3_mono_22k 1 22050 2 -c:a libmp3lame -b:a 48k
make mp2_stereo_48k 2 48000 2 -c:a mp2 -b:a 192k
# FLAC, ALAC, Vorbis (P17.2b).
make flac_stereo_16bit 2 44100 1 -c:a flac -sample_fmt s16
make flac_51_24bit 6 48000 0.3 -c:a flac -sample_fmt s32 -bits_per_raw_sample 24
make alac_stereo_16bit 2 44100 1 -c:a alac -sample_fmt s16p
make vorbis_stereo_q5 2 44100 2 -c:a libvorbis -q:a 5
make vorbis_51 6 48000 2 -c:a libvorbis -b:a 320k
# AAC (P17.2c).
make aac_lc_stereo 2 48000 2 -c:a aac -b:a 128k
make aac_lc_51 6 48000 2 -c:a aac -b:a 384k
make aac_lc_mono_22k 1 22050 2 -c:a aac -b:a 48k
# Opus (P17.2d).
make opus_stereo 2 48000 2 -c:a libopus -b:a 128k
make opus_51 6 48000 2 -c:a libopus -b:a 256k
make opus_mono_voip 1 48000 2 -c:a libopus -b:a 24k -application voip
# AC-3, E-AC-3, DTS (P17.3).
make ac3_51 6 48000 2 -c:a ac3 -b:a 448k
make eac3_stereo 2 48000 2 -c:a eac3 -b:a 192k
make dts_51 6 48000 1 -c:a dca -strict -2 -b:a 768k
