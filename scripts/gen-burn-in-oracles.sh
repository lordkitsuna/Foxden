#!/usr/bin/env bash
# Writes what jellyfin-ffmpeg's `subtitles=` filter hands libass for each
# text subtitle file in testdata/subtitles/burn-in/: the demuxer and text
# decoder's ASS script, as `-c:s ass` writes it (times in centiseconds),
# into <file>.ass next to it. foxden-media's burn_in_script test compares its
# conversion with them. A file named *.cp1252.srt is read with
# `-sub_charenc CP1252`, as Jellyfin passes a sidecar's character set.
#
# Usage: scripts/gen-burn-in-oracles.sh [ffmpeg-dir] (jellyfin-ffmpeg's)
set -euo pipefail

bin=${1:-}
ffmpeg=${bin:+$bin/}ffmpeg
cd "$(dirname "$0")/../testdata/subtitles/burn-in"

for file in *.srt *.vtt; do
    charset=()
    case $file in *.cp1252.srt) charset=(-sub_charenc CP1252) ;; esac
    "$ffmpeg" -hide_banner -loglevel error -y "${charset[@]}" -i "file:$file" -c:s ass -f ass "$file.ass"
    echo "converted $file"
done
