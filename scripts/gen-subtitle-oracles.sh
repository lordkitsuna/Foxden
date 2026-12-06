#!/usr/bin/env bash
# Writes what Jellyfin's subtitle extraction gets from jellyfin-ffmpeg for
# the subtitle tracks of the fixtures in testdata/media: one ffmpeg run
# per file, as SubtitleEncoder.ExtractAllExtractableSubtitlesInternal
# builds it (`-map 0:N -an -vn -c:s copy|srt -flush_packets 1 <out>` per
# track), into testdata/media/<name>.<index>.<ext>. Copies keep their
# codec (subrip to .srt, ass to .ass, PGS to .sup); other text codecs
# become .srt.
#
# Usage: scripts/gen-subtitle-oracles.sh [ffmpeg-dir]
set -euo pipefail

bin=${1:-}
ffmpeg=${bin:+$bin/}ffmpeg
ffprobe=${bin:+$bin/}ffprobe
cd "$(dirname "$0")/../testdata/media"

for file in edge_blocks.mkv edge_cases.mkv h264_aac_subs.mkv hevc_ac3_eac3_subs.mp4 ass_vtt_subs.mkv \
    styled_subs.mp4 styled_vtt.mkv pgs_subs.mkv; do
    args=()
    while IFS=, read -r index codec; do
        case $codec in
            subrip | srt) ext=srt codec_arg=copy ;;
            ass | ssa) ext=$codec codec_arg=copy ;;
            hdmv_pgs_subtitle) ext=sup codec_arg=copy ;;
            *) ext=srt codec_arg=srt ;;
        esac
        args+=(-map "0:$index" -an -vn -c:s "$codec_arg" -flush_packets 1 "${file%.*}.$index.$ext")
    done < <("$ffprobe" -v error -select_streams s -show_entries stream=index,codec_name -of csv=p=0 "$file")
    "$ffmpeg" -hide_banner -loglevel error -y -i "file:$file" "${args[@]}" 2>/dev/null || true
    echo "extracted $file"
done
