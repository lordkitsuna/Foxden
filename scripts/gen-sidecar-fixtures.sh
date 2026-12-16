#!/usr/bin/env bash
# Writes sidecar subtitle samples to testdata/subtitles/sidecars/ with the
# ffprobe output Jellyfin's MediaInfoResolver reads for each
# (`-show_streams -show_chapters -show_format`) as <file>.ffprobe.json;
# foxden-probe's sidecar test compares its native probe with them.
#
# Usage: scripts/gen-sidecar-fixtures.sh [ffmpeg-dir] (jellyfin-ffmpeg's)
set -euo pipefail

bin=${1:-}
ffmpeg=${bin:+$bin/}ffmpeg
ffprobe=${bin:+$bin/}ffprobe
root=$(cd "$(dirname "$0")/.." && pwd)
out=$root/testdata/subtitles/sidecars
mkdir -p "$out"
cd "$out"

printf '1\n00:00:01,000 --> 00:00:02,000\nHello\n\n2\n00:00:03,000 --> 00:00:04,000\nWorld\n' > movie.srt
printf 'WEBVTT\n\n00:01.000 --> 00:02.000\nHello\n' > movie.en.vtt
# WebVTT in a file named .srt: ffmpeg goes by the content.
printf 'WEBVTT\n\n00:01.000 --> 00:02.000\nHello\n' > movie.fr.srt
cp "$root/testdata/subtitles/example.ass" movie.ass
cp "$root/testdata/subtitles/example.ssa" movie.forced.ssa
printf '<SAMI><HEAD></HEAD><BODY>\n<SYNC Start=1000><P>Hello\n</BODY></SAMI>\n' > movie.smi
printf '{1}{1}25.000\n{25}{50}Hello\n{60}{80}World|Two\n' > movie.sub
# UTF-16 with a byte order mark.
printf '\xff\xfe' > movie.de.srt
printf '1\r\n00:00:01,000 --> 00:00:02,000\r\nHallo\r\n' | iconv -f UTF-8 -t UTF-16LE >> movie.de.srt
# Two tracks with languages in Matroska.
"$ffmpeg" -hide_banner -loglevel error -y -i "$root/testdata/media/ass_vtt_subs.mkv" \
    -map 0:s -c copy -metadata:s:0 language=jpn -metadata:s:1 language=eng -f matroska movie.mks

for file in movie.srt movie.en.vtt movie.fr.srt movie.ass movie.forced.ssa movie.smi movie.sub \
    movie.de.srt movie.mks; do
    "$ffprobe" -v quiet -print_format json -show_streams -show_chapters -show_format "$file" \
        > "$file.ffprobe.json"
done
echo "sidecars in $out"
