#!/usr/bin/env bash
# Generates the foxden-probe fixtures: tiny clips (each under 200 KB) in
# testdata/media/, each with the ffprobe output Jellyfin would read
# (`-show_streams -show_chapters -show_format`) next to it as
# <name>.ffprobe.json. The probe tests compare our output with it.
#
# Usage: scripts/gen-probe-fixtures.sh [ffmpeg-dir] (jellyfin-ffmpeg's, as PLAN asks)
# Clips are regenerated only when missing; delete one to remake it.
set -euo pipefail

bin=${1:-}
ffmpeg=${bin:+$bin/}ffmpeg
ffprobe=${bin:+$bin/}ffprobe
out=$(cd "$(dirname "$0")/.." && pwd)/testdata/media
mkdir -p "$out"
cd "$out"

common=(-hide_banner -loglevel error -y -fflags +bitexact -flags:v +bitexact -flags:a +bitexact)
video=(-f lavfi -i "testsrc2=size=160x90:rate=24:duration=2")
tone=(-f lavfi -i "sine=frequency=440:sample_rate=48000:duration=2")
tone2=(-f lavfi -i "sine=frequency=660:sample_rate=48000:duration=2")

# Two chapters, for -map_metadata / -map_chapters.
chapters=$(mktemp)
trap 'rm -f "$chapters"' EXIT
cat > "$chapters" <<'EOF'
;FFMETADATA1
title=Probe fixture
[CHAPTER]
TIMEBASE=1/1000
START=0
END=1000
title=Opening
[CHAPTER]
TIMEBASE=1/1000
START=1000
END=2000
title=Ending
EOF

make() {
    local name=$1
    shift
    if [[ -e $name ]]; then
        return
    fi
    "$ffmpeg" "${common[@]}" "$@" "$name"
    "$ffprobe" -v quiet -print_format json -show_streams -show_chapters -show_format \
        "$name" > "${name%.*}.ffprobe.json"
    echo "made $name ($(stat -c %s "$name") bytes)"
}

# H.264 + AAC, moov first, with title, languages and chapters.
make h264_aac.mp4 "${video[@]}" "${tone[@]}" -i "$chapters" \
    -map 0:v -map 1:a -map_metadata 2 -map_chapters 2 \
    -c:v libx264 -preset veryfast -crf 35 -g 24 -c:a aac -b:a 64k -ac 2 \
    -metadata:s:a:0 language=eng -movflags +faststart

# The same with moov after mdat (the probe must seek).
make h264_aac_moov_last.mp4 "${video[@]}" "${tone[@]}" \
    -map 0:v -map 1:a -c:v libx264 -preset veryfast -crf 35 -g 24 -c:a aac -b:a 64k

# HEVC (hvc1) + AC-3 + E-AC-3 + mov_text subtitles in three languages.
srt=$(mktemp --suffix=.srt)
printf '1\n00:00:00,000 --> 00:00:01,000\nHello\n\n2\n00:00:01,000 --> 00:00:02,000\nWorld\n' > "$srt"
make hevc_ac3_eac3_subs.mp4 "${video[@]}" "${tone[@]}" "${tone2[@]}" -i "$srt" \
    -map 0:v -map 1:a -map 2:a -map 3:s \
    -c:v libx265 -preset ultrafast -crf 40 -x265-params log-level=error -tag:v hvc1 \
    -c:a:0 ac3 -b:a:0 96k -c:a:1 eac3 -b:a:1 96k -c:s mov_text \
    -metadata:s:a:0 language=eng -metadata:s:a:1 language=ger -metadata:s:s:0 language=fre \
    -disposition:a:1 0
rm -f "$srt"

# AV1 + Opus.
# jellyfin-ffmpeg has SVT-AV1, distribution builds usually libaom.
encoders=$("$ffmpeg" -hide_banner -encoders 2>/dev/null)
if [[ $encoders == *libsvtav1* ]]; then
    av1=(-c:v libsvtav1 -preset 12 -crf 50 -svtav1-params log-level=0)
else
    av1=(-c:v libaom-av1 -cpu-used 8 -crf 50 -b:v 0)
fi
make av1_opus.mp4 "${video[@]}" "${tone[@]}" -map 0:v -map 1:a \
    "${av1[@]}" -c:a libopus -b:a 32k

# AAC audio only, with iTunes tags.
make aac_tags.m4a "${tone[@]}" -c:a aac -b:a 64k \
    -metadata title="Fixture Song" -metadata artist="Fixture Artist" \
    -metadata album="Fixture Album" -metadata track=3 -metadata date=2026

# QuickTime: H.264 + ALAC.
make h264_alac.mov "${video[@]}" "${tone[@]}" -map 0:v -map 1:a \
    -c:v libx264 -preset veryfast -crf 35 -c:a alac

# Matroska: H.264 + AAC + two SRT tracks (forced, default), chapters, tags,
# and a small attachment.
srt=$(mktemp --suffix=.srt)
printf '1\n00:00:00,500 --> 00:00:01,500\nHello\n\n' > "$srt"
note=$(mktemp --suffix=.txt)
printf 'probe fixture attachment\n' > "$note"
make h264_aac_subs.mkv "${video[@]}" "${tone[@]}" -i "$srt" -i "$srt" -i "$chapters" \
    -map 0:v -map 1:a -map 2:s -map 3:s -map_metadata 4 -map_chapters 4 \
    -c:v libx264 -preset veryfast -crf 35 -g 24 -c:a aac -b:a 64k -c:s srt \
    -metadata:s:a:0 language=jpn -metadata:s:a:0 title="Main audio" \
    -metadata:s:s:0 language=eng -metadata:s:s:0 title=Signs -disposition:s:0 forced \
    -metadata:s:s:1 language=spa -disposition:s:1 default \
    -attach "$note" -metadata:s:t mimetype=text/plain -metadata:s:t filename=note.txt
rm -f "$srt" "$note"

# WebM: VP9 + Opus.
make vp9_opus.webm "${video[@]}" "${tone[@]}" -map 0:v -map 1:a \
    -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -crf 50 -b:v 0 -c:a libopus -b:a 32k

# Matroska: HEVC + AC-3 + FLAC, no chapters.
make hevc_ac3_flac.mkv "${video[@]}" "${tone[@]}" "${tone2[@]}" -map 0:v -map 1:a -map 2:a \
    -c:v libx265 -preset ultrafast -crf 40 -x265-params log-level=error \
    -c:a:0 ac3 -b:a:0 96k -c:a:1 flac -disposition:a:0 default -disposition:a:1 0

# WAV: plain PCM with INFO tags; 24-bit 5.1 (WAVE_FORMAT_EXTENSIBLE);
# RF64 with broadcast (bext) fields.
# ASS and WebVTT tracks in Matroska (subtitle extraction): the ASS
# events are not in time order, so the read order differs from the time
# order; the style uses Arial (Jellyfin's SetAssFont).
ass=$(mktemp --suffix=.ass)
vtt=$(mktemp --suffix=.vtt)
cat > "$ass" <<'EOF'
[Script Info]
ScriptType: v4.00+
PlayResX: 160
PlayResY: 90

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:01.00,0:00:01.75,Default,,0,0,0,,Second {\i1}line{\i0}
Dialogue: 0,0:00:00.20,0:00:00.90,Default,,0,0,0,,First\Nline, with a comma
EOF
cat > "$vtt" <<'EOF'
WEBVTT

00:00:00.250 --> 00:00:00.900 line:10%
<i>One</i> &amp; two

cue-2
00:00:01.000 --> 00:00:01.600
Three
second line
EOF
make ass_vtt_subs.mkv -f lavfi -i "testsrc2=size=64x36:rate=12:duration=2" -i "$ass" -i "$vtt" \
    -map 0:v -map 1:s -map 2:s -c:v libx264 -preset veryfast -crf 40 -g 12 -c:s copy
rm -f "$ass" "$vtt"

# Styled mov_text in MP4 and tagged WebVTT in Matroska (subtitle
# conversion to SRT): the ASS source's style is not ffmpeg's default (so
# the tx3g header carries it) and its events use override codes the
# mov_text encoder keeps as style records; the WebVTT cues use tags,
# entities and braces.
ass=$(mktemp --suffix=.ass)
vtt=$(mktemp --suffix=.vtt)
cat > "$ass" <<'EOF'
[Script Info]
ScriptType: v4.00+
PlayResX: 384
PlayResY: 288

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Verdana,20,&H0000FFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,1,0,8,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.00,0:00:00.50,Default,,0,0,0,,Plain {\b1}bold{\b0} and {\i1}italic{\i0}
Dialogue: 0,0:00:00.50,0:00:01.00,Default,,0,0,0,,{\u1}under{\u0} {\c&H0000FF&}red{\c} {\fs30}big{\fs} {\1a&H80&}half{\1a}
Dialogue: 0,0:00:01.00,0:00:01.50,Default,,0,0,0,,Two\Nlines {\b1\i1}both{\b0} é ü
Dialogue: 0,0:00:01.50,0:00:02.00,Default,,0,0,0,,{\b1}open to the end
EOF
cat > "$vtt" <<'EOF'
WEBVTT

00:00:00.000 --> 00:00:00.500
<b>Bold</b> <u>under</u> <c.yellow>class</c> <v Bob>voice</v>

00:00:00.500 --> 00:00:01.000
a &lt;b&gt; &amp;nbsp;&nbsp;x&lrm;y &quot;q&quot;

00:00:01.000 --> 00:00:01.500 align:start
{braces} back\slash <i>multi
line</i> é

00:00:01.500 --> 00:00:02.000
<b><i>nested</b></i> <00:00:01.750>timed
EOF
make styled_subs.mp4 -f lavfi -i "testsrc2=size=64x36:rate=12:duration=2" -i "$ass" \
    -map 0:v -map 1:s -c:v libx264 -preset veryfast -crf 40 -g 12 -c:s mov_text
make styled_vtt.mkv -f lavfi -i "testsrc2=size=64x36:rate=12:duration=2" -i "$vtt" \
    -map 0:v -map 1:s -c:v libx264 -preset veryfast -crf 40 -g 12 -c:s copy
rm -f "$ass" "$vtt"

# PGS subtitles in Matroska (image subtitle extraction), from a stream
# built by hand (scripts/make-pgs-sup.py); the muxer merges each display
# set's segments into one block.
pgs=$(mktemp --suffix=.sup)
python3 "$(dirname "$out")/../scripts/make-pgs-sup.py" "$pgs"
make pgs_subs.mkv -f lavfi -i "testsrc2=size=64x36:rate=12:duration=2" -i "$pgs" \
    -map 0:v -map 1:s -c:v libx264 -preset veryfast -crf 40 -g 12 -c:s copy
rm -f "$pgs"

make tags.wav -f lavfi -i "sine=frequency=440:sample_rate=22050:duration=1" -ac 2 \
    -c:a pcm_s16le -metadata title="Wave Title" -metadata artist="Wave Artist"
make surround.wav -f lavfi -i "sine=frequency=440:sample_rate=8000:duration=1" \
    -af "pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0" -c:a pcm_s24le
make broadcast_rf64.wav -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=1" \
    -c:a pcm_s16le -rf64 always -write_bext 1 -metadata description="Bext description" \
    -metadata originator=Fixture -metadata origination_date=2026-11-20 \
    -metadata origination_time=12:34:56 -metadata time_reference=480000 \
    -metadata coding_history="A=PCM,F=48000"

# FLAC with tags and a front cover.
cover=$(mktemp --suffix=.png)
"$ffmpeg" "${common[@]}" -f lavfi -i "testsrc2=size=64x64:duration=1" -frames:v 1 "$cover"
make cover.flac "${tone[@]}" -i "$cover" -map 0 -map 1 -c:a flac -c:v png \
    -disposition:v attached_pic -metadata:s:v title="Album cover" -metadata:s:v comment="Cover (front)" \
    -metadata title="Flac Title" -metadata artist="Flac Artist" -metadata album="Flac Album" \
    -metadata track=2/9 -metadata date=2026
rm -f "$cover"

# Hand-built audio edge cases (scripts/make-edge-audio.py).
edge_audio() {
    local name=$1
    shift
    if [[ ! -e $name ]]; then
        python3 "$(dirname "$out")/../scripts/make-edge-audio.py" "$@"
        "$ffprobe" -v quiet -print_format json -show_streams -show_chapters -show_format \
            "$name" > "${name%.*}.ffprobe.json"
        echo "made $name ($(stat -c %s "$name") bytes)"
    fi
}
edge_audio cue_points.wav wav cue_points.wav
edge_audio edge_cues.flac flac cover.flac edge_cues.flac

# MP3: CBR with ID3v2.3 tags, a cover and ID3v1; VBR (Xing); CBR without
# a Xing header or tags (the duration comes from the bit rate).
cover_jpeg=$(mktemp --suffix=.jpg)
"$ffmpeg" "${common[@]}" -f lavfi -i "testsrc2=size=64x64:duration=1" -frames:v 1 -c:v mjpeg "$cover_jpeg"
make cbr_cover.mp3 -f lavfi -i "sine=frequency=440:sample_rate=44100:duration=2" -i "$cover_jpeg" \
    -map 0 -map 1 -c:a libmp3lame -b:a 64k -c:v copy -id3v2_version 3 -write_id3v1 1 \
    -metadata:s:v title=Front -metadata:s:v comment="Cover (front)" -metadata title="Mp3 Title" \
    -metadata artist="Mp3 Artist" -metadata album="Mp3 Album" -metadata track=4/12 \
    -metadata date=2026 -metadata genre=Rock
rm -f "$cover_jpeg"
# FLAC with LRC lyrics in its LYRICS comment (Phase 22: written out as
# an .lrc file; ffmpeg's MP3 muxer would put them in a TXXX frame).
make lyrics.flac -f lavfi -i "sine=frequency=440:sample_rate=8000:duration=2" \
    -c:a flac -metadata title="Lyric Song" \
    -metadata lyrics="$(printf '[00:00.50]First line\n[00:01.20]Second line')"
make vbr.mp3 -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=2" -c:a libmp3lame -q:a 6
make noxing.mp3 -f lavfi -i "sine=frequency=440:sample_rate=22050:duration=2" -c:a libmp3lame \
    -b:a 32k -write_xing 0 -id3v2_version 0
edge_audio id3_edge.mp3 id3v24 noxing.mp3 id3_edge.mp3
edge_audio id3v1_only.mp3 id3v1 noxing.mp3 id3v1_only.mp3
edge_audio id3_prefixed.flac id3flac cover.flac id3_prefixed.flac

# Ogg: Vorbis with tags and OGM chapters; Opus with a cover
# (METADATA_BLOCK_PICTURE); FLAC in Ogg.
make vorbis.ogg -f lavfi -i "sine=frequency=440:sample_rate=44100:duration=2" -ac 2 \
    -c:a libvorbis -q:a 2 -metadata title="Vorbis Title" -metadata artist="Vorbis Artist" \
    -metadata CHAPTER001=00:00:00.000 -metadata CHAPTER001NAME=Start \
    -metadata CHAPTER002=00:00:01.250 -metadata CHAPTER002NAME=Later
picture_block=$(python3 -c "
import base64, struct
jpeg = b'\\xff\\xd8\\xff\\xe0' + bytes(16)
mime, text = b'image/jpeg', b'Front'
block = struct.pack('>II', 3, len(mime)) + mime + struct.pack('>I', len(text)) + text
block += struct.pack('>IIIII', 32, 24, 24, 0, len(jpeg)) + jpeg
print(base64.b64encode(block).decode())")
make opus.opus -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=2" -c:a libopus -b:a 32k \
    -metadata title="Opus Title" -metadata METADATA_BLOCK_PICTURE="$picture_block"
long_vorbis=$(mktemp --suffix=.ogg)
"$ffmpeg" "${common[@]}" -f lavfi -i "sine=frequency=440:sample_rate=22050:duration=10" \
    -c:a libvorbis -q:a 0 "$long_vorbis"
edge_audio vorbis_cut.ogg oggcut "$long_vorbis" vorbis_cut.ogg
rm -f "$long_vorbis"
make flac.oga -f lavfi -i "sine=frequency=440:sample_rate=44100:duration=2" -c:a flac \
    -metadata title="Flac In Ogg"

# H.264 headers (P5.4a): profiles, depths, chroma formats, colour, aspect
# ratios, field order and display matrices, one second of video each.
short=(-f lavfi -i "testsrc2=size=160x90:rate=24:duration=1")
x264=(-c:v libx264 -preset veryfast -crf 40)
# Interlaced coding needs a height divisible by four.
tall=(-f lavfi -i "testsrc2=size=160x96:rate=24:duration=1")
make h264_baseline.mp4 "${short[@]}" "${x264[@]}" -profile:v baseline
make h264_high10.mp4 "${short[@]}" "${x264[@]}" -pix_fmt yuv420p10le
make h264_422.mkv "${short[@]}" "${x264[@]}" -pix_fmt yuv422p10le
make h264_444.mkv "${short[@]}" "${x264[@]}" -pix_fmt yuv444p
make h264_full_range.mkv "${short[@]}" "${x264[@]}" -pix_fmt yuvj420p
make h264_bt2020_pq.mp4 "${short[@]}" "${x264[@]}" -pix_fmt yuv420p10le \
    -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc -color_range tv
# Interlaced (MBAFF, top field first): the parser's field order in MP4,
# the container's in Matroska.
make h264_interlaced.mp4 "${tall[@]}" "${x264[@]}" -flags +ildct+ilme -x264-params tff=1:pic-struct=1
make h264_interlaced_bb.mkv "${tall[@]}" "${x264[@]}" -flags +ildct+ilme -x264-params bff=1 \
    -field_order bb
# Non-square pixels: the VUI ratio, and Matroska's display size.
make h264_sar.mkv "${short[@]}" -vf setsar=4/3 "${x264[@]}"
make h264_pixel_aspect.mp4 "${short[@]}" -vf setsar=4/3 "${x264[@]}"
# Stream copies: a rotation matrix with a pasp ratio; container colour
# where the bitstream has none.
make h264_rotated.mp4 -display_rotation 90 -i h264_baseline.mp4 -c copy -aspect 16:9
make h264_container_colour.mkv -i h264_baseline.mp4 -c copy \
    -color_primaries bt709 -color_trc bt709 -colorspace bt709 -color_range tv

# HEVC headers (P5.4b): profiles, depths, chroma formats, colour (the
# decoder's replaces the container's), aspect ratio, and Dolby Vision
# configuration records in both containers.
x265=(-c:v libx265 -preset ultrafast -crf 40)
x265_params() { echo "log-level=error${1:+:$1}"; }
make hevc_main10_pq.mkv "${short[@]}" "${x265[@]}" -pix_fmt yuv420p10le \
    -x265-params "$(x265_params colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc)"
make hevc_hlg.mp4 "${short[@]}" "${x265[@]}" -pix_fmt yuv420p10le -tag:v hvc1 \
    -x265-params "$(x265_params colorprim=bt2020:transfer=bt2020-10:colormatrix=bt2020nc:atc-sei=18)"
make hevc_full_range.mkv "${short[@]}" "${x265[@]}" -pix_fmt yuvj420p -x265-params "$(x265_params)"
make hevc_444.mkv "${short[@]}" "${x265[@]}" -pix_fmt yuv444p -x265-params "$(x265_params)"
make hevc_422_10.mp4 "${short[@]}" "${x265[@]}" -pix_fmt yuv422p10le -x265-params "$(x265_params)"
make hevc_gray.mkv "${short[@]}" "${x265[@]}" -pix_fmt gray -x265-params "$(x265_params)"
make hevc_gbr.mkv "${short[@]}" "${x265[@]}" -pix_fmt gbrp -x265-params "$(x265_params)"
make hevc_sar.mp4 "${short[@]}" -vf setsar=4/3 "${x265[@]}" -tag:v hvc1 -x265-params "$(x265_params)"
make hevc_container_colour.mkv -i hevc_ac3_flac.mkv -map 0:v -c copy \
    -color_primaries bt709 -color_trc bt709 -colorspace bt709
dovi() {
    local name=$1 kind=$2 record=$3
    if [[ ! -e $name ]]; then
        local plain
        plain=$(mktemp --suffix=."${name##*.}")
        "$ffmpeg" "${common[@]}" "${short[@]}" "${x265[@]}" -pix_fmt yuv420p10le -tag:v hvc1 \
            -x265-params "$(x265_params)" "$plain"
        python3 "$(dirname "$out")/../scripts/add-dovi-record.py" "$plain" "$name" "$kind" "$record"
        rm -f "$plain"
        "$ffprobe" -v quiet -print_format json -show_streams -show_chapters -show_format \
            "$name" > "${name%.*}.ffprobe.json"
        echo "made $name ($(stat -c %s "$name") bytes)"
    fi
}
# Profile 8.1 (dvvC) and profile 5 (dvcC), as an MP4 box and as Matroska
# block addition mappings.
p8="0100102510$(printf '0%.0s' {1..38})"
p5="01000a2500$(printf '0%.0s' {1..38})"
dovi hevc_dovi_p8.mp4 dvvC "$p8"
dovi hevc_dovi_p5.mp4 dvcC "$p5"
dovi hevc_dovi_p8_blocks.mkv dvvC "$p8"
dovi hevc_dovi_p5_blocks.mkv dvcC "$p5"

# AV1 and VP9 headers (P5.4c). SVT-AV1 writes 4:2:0 only.
make av1_10bit_pq.mkv "${short[@]}" "${av1[@]}" -pix_fmt yuv420p10le \
    -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc
make av1_full_range.mp4 "${short[@]}" "${av1[@]}" -color_range pc
vpx=(-c:v libvpx-vp9 -deadline realtime -cpu-used 8 -crf 50 -b:v 0)
make vp9_444.webm "${short[@]}" "${vpx[@]}" -pix_fmt yuv444p
make vp9_440.mkv "${short[@]}" "${vpx[@]}" -pix_fmt yuv440p
make vp9_10bit_hdr.mkv "${short[@]}" "${vpx[@]}" -pix_fmt yuv420p10le \
    -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc
make vp9_444_12bit.webm "${short[@]}" "${vpx[@]}" -pix_fmt yuv444p12le
make vp9_gbr.mkv "${short[@]}" "${vpx[@]}" -pix_fmt gbrp
make vp9_full_range.mp4 "${short[@]}" "${vpx[@]}" -color_range pc -colorspace bt709 \
    -color_primaries bt709 -color_trc bt709
# Container primaries and transfer stay; the frame's matrix and range win.
make vp9_container_colour.mkv -i vp9_opus.webm -map 0:v -c copy \
    -color_primaries bt2020 -color_trc smpte2084 -colorspace bt709 -color_range pc
make vp9_vpcc_colour.mp4 -i vp9_full_range.mp4 -c copy \
    -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc -color_range tv

# Cover pictures sized by decoding (P5.4c): an MP4 covr atom, and
# Matroska image attachments.
cover_jpeg=$(mktemp --suffix=.jpg)
cover_png=$(mktemp --suffix=.png)
"$ffmpeg" "${common[@]}" -f lavfi -i "testsrc2=size=48x40:duration=1" -frames:v 1 -c:v mjpeg "$cover_jpeg"
"$ffmpeg" "${common[@]}" -f lavfi -i "testsrc2=size=36x20:duration=1" -frames:v 1 "$cover_png"
make covr.m4a "${tone[@]}" -i "$cover_jpeg" -map 0 -map 1 -c:a aac -b:a 32k -c:v copy \
    -disposition:v attached_pic -t 1
make image_attachments.mka "${tone[@]}" -c:a libopus -b:a 32k -t 1 \
    -attach "$cover_jpeg" -metadata:s:t:0 mimetype=image/jpeg -metadata:s:t:0 filename=cover.jpg \
    -attach "$cover_png" -metadata:s:t:1 mimetype=image/png -metadata:s:t:1 filename=back.png
rm -f "$cover_jpeg" "$cover_png"

# MPEG-2 and MPEG-4 part 2 headers (P5.4d): DVD- and XviD-style
# remuxes. Half a second each.
half=(-f lavfi -i "testsrc2=size=176x144:rate=25:duration=0.5")
mpeg2=(-c:v mpeg2video -q:v 20 -g 6 -bf 2)
make mpeg2_dvd.mkv -f lavfi -i "testsrc2=size=352x288:rate=25:duration=0.5" "${mpeg2[@]}" \
    -flags +ildct+ilme -top 1 -aspect 4:3
make mpeg2_422.mkv "${half[@]}" "${mpeg2[@]}" -pix_fmt yuv422p -aspect 16:9
make mpeg2_progressive.mp4 "${half[@]}" "${mpeg2[@]}" -color_primaries bt709 -color_trc bt709 \
    -colorspace bt709
make mpeg1.mkv "${half[@]}" -c:v mpeg1video -q:v 20
mpeg4=(-c:v mpeg4 -q:v 20 -g 12)
make mpeg4_asp.mkv "${half[@]}" "${mpeg4[@]}" -bf 2 -vtag XVID -aspect 16:9
make mpeg4_simple.mp4 "${half[@]}" "${mpeg4[@]}"
make mpeg4_interlaced.mkv -f lavfi -i "testsrc2=size=176x144:rate=25:duration=0.5" "${mpeg4[@]}" \
    -flags +ildct+ilme -top 0 -bf 1

# Audio headers (P5.4e): profiles, channel layouts and sample depths,
# half a second each.
eval_src() { # <layout> <channels> [sample rate]
    local expressions=()
    for ((channel = 1; channel <= $2; channel++)); do
        expressions+=("0.2*sin($((300 + 50 * channel))*2*PI*t)")
    done
    local IFS='|'
    echo "aevalsrc=${expressions[*]}:c=$1:d=0.5:s=${3:-48000}"
}
six=(-f lavfi -i "$(eval_src 5.1 6)")
# Uncompressed and lossless multichannel clips at 8 kHz stay under 200 KB.
eight=(-f lavfi -i "$(eval_src 7.1 8 8000)")
six_small=(-f lavfi -i "$(eval_src 5.1 6 8000)")
two=(-f lavfi -i "$(eval_src stereo 2)")
make aac_51.m4a "${six[@]}" -c:a aac -b:a 96k
make aac_stereo.mka "${two[@]}" -c:a aac -b:a 48k
make ac3_51.mkv "${six[@]}" -c:a ac3 -b:a 192k
make eac3_51.mp4 "${six[@]}" -c:a eac3 -b:a 192k
make mp2_stereo.mka "${two[@]}" -c:a mp2 -b:a 64k
make flac_51_24bit.flac "${six[@]}" -c:a flac -sample_fmt s32 -bits_per_raw_sample 24
make flac_71.mka "${eight[@]}" -c:a flac
make alac_24bit.m4a "${two[@]}" -c:a alac -sample_fmt s32p
make opus_51.mka "${six[@]}" -c:a libopus -b:a 96k
make opus_stereo.mp4 "${two[@]}" -c:a libopus -b:a 48k
make vorbis_51.ogg "${six[@]}" -c:a libvorbis -q:a 0
make pcm_s24le.mka "${two[@]}" -c:a pcm_s24le
make pcm_s32le_51.wav "${six_small[@]}" -c:a pcm_s32le
make pcm_twos.mov "${two[@]}" -c:a pcm_s16be
# jellyfin-ffmpeg's libfdk_aac has no SBR ("Unable to set the AOT 5"), so
# there are no HE-AAC fixtures.
make dts_51.mka "${six[@]}" -strict experimental -c:a dca -b:a 768k
make truehd_51.mka "${six[@]}" -strict experimental -c:a truehd
make dts_stereo.mka "${two[@]}" -strict experimental -c:a dca -b:a 384k
make truehd_stereo.mp4 "${two[@]}" -strict experimental -c:a truehd
make mlp_51.mka "${six_small[@]}" -strict experimental -c:a mlp
# Audio sample entry sources (P11.2c2).
make eac3_stereo.mka "${two[@]}" -c:a eac3 -b:a 96k
make mp3_stereo.mka "${two[@]}" -c:a libmp3lame -b:a 64k
make alac_stereo.mka "${two[@]}" -c:a alac

# Hand-built Matroska edge cases (no ffmpeg muxer writes these).
if [[ ! -e edge_cases.mkv ]]; then
    python3 "$(dirname "$out")/../scripts/make-edge-mkv.py" edge_cases.mkv
    "$ffprobe" -v quiet -print_format json -show_streams -show_chapters -show_format \
        edge_cases.mkv > edge_cases.ffprobe.json
    echo "made edge_cases.mkv ($(stat -c %s edge_cases.mkv) bytes)"
fi

# Keyframe clips (P11.1a): irregular keyframes with B-frames (an MP4 edit
# list, Matroska Cues), and the Matroska clip with its Cues turned into a
# Void element of the same size, so keyframes must come from the blocks.
keyframe_video=(-f lavfi -i "testsrc2=size=64x36:rate=24:duration=12")
keyframe_x264=(-c:v libx264 -preset veryfast -crf 40 -bf 3 -g 1000 -sc_threshold 0
    -force_key_frames 0,1.5,4,4.5,8.25,11)
make keyframes_bframes.mp4 "${keyframe_video[@]}" "${keyframe_x264[@]}"
make keyframes_cues.mkv "${keyframe_video[@]}" "${keyframe_x264[@]}"
if [[ ! -e keyframes_no_cues.mkv ]]; then
    python3 - keyframes_cues.mkv keyframes_no_cues.mkv <<'PY'
import sys
data = bytearray(open(sys.argv[1], "rb").read())
cues = bytes.fromhex("1C53BB6B")
at = data.rfind(cues)  # the element itself, after the SeekHead's reference
assert at > 0, "no Cues element"
# A 4-byte id becomes the 1-byte Void id; the size field takes the 3
# spare bytes, so the header and payload keep their lengths.
size_length = 8 - (data[at + 4]).bit_length() + 1
size = int.from_bytes(data[at + 4:at + 4 + size_length], "big") & ((1 << (7 * size_length)) - 1)
data[at:at + 4 + size_length] = bytes([0xEC]) + ((1 << 7 * (size_length + 3)) | size).to_bytes(size_length + 3, "big")
open(sys.argv[2], "wb").write(data)
PY
    "$ffprobe" -v quiet -print_format json -show_streams -show_chapters -show_format \
        keyframes_no_cues.mkv > keyframes_no_cues.ffprobe.json
    echo "made keyframes_no_cues.mkv ($(stat -c %s keyframes_no_cues.mkv) bytes)"
fi

# The GPU transcode clip (P16.5b): big enough for hardware encoders
# (128x128 at least), B-frames, keyframes every two seconds, AAC.
make gpu_h264_aac.mp4 -f lavfi -i "testsrc2=size=320x240:rate=24:duration=4" \
    -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=4" \
    -map 0:v -map 1:a -c:v libx264 -preset veryfast -crf 32 -bf 2 -g 48 \
    -c:a aac -b:a 64k -ac 2 -movflags +faststart
# HEVC for the GPU path (P16.6c2): 8-bit with x265's open GOPs (CRA
# keyframes with leading pictures), and 10-bit with closed GOPs.
make gpu_hevc_aac.mp4 -f lavfi -i "testsrc2=size=320x240:rate=24:duration=4" \
    -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=4" \
    -map 0:v -map 1:a -c:v libx265 -preset veryfast -crf 30 \
    -x265-params log-level=error:bframes=2:keyint=48:min-keyint=48 -tag:v hvc1 \
    -c:a aac -b:a 64k -ac 2 -movflags +faststart
make gpu_hevc10_aac.mp4 -f lavfi -i "testsrc2=size=320x240:rate=24:duration=4" \
    -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=4" \
    -map 0:v -map 1:a -c:v libx265 -pix_fmt yuv420p10le -preset veryfast -crf 30 \
    -x265-params log-level=error:bframes=2:keyint=48:min-keyint=48:open-gop=0 -tag:v hvc1 \
    -c:a aac -b:a 64k -ac 2 -movflags +faststart
# HDR10 for GPU tone mapping (P16.7b): PQ in BT.2020, mastering display
# (1000 cd/m²) and content light messages, closed GOPs.
make gpu_hevc_hdr10_aac.mp4 -f lavfi -i "testsrc2=size=320x240:rate=24:duration=4" \
    -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=4" \
    -map 0:v -map 1:a -c:v libx265 -pix_fmt yuv420p10le -preset veryfast -crf 30 \
    -x265-params "log-level=error:bframes=2:keyint=48:min-keyint=48:open-gop=0:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):max-cll=1000,400:hdr10=1" \
    -tag:v hvc1 -c:a aac -b:a 64k -ac 2 -movflags +faststart
# Dolby Vision profile 8.1 (P16.7c): the HDR10 clip with a dvvC record
# (no RPUs), its moov after mdat as add-dovi-record.py needs.
dovi_gpu=gpu_hevc_dovi_p8_aac.mp4
if [[ ! -e $dovi_gpu ]]; then
    plain=$(mktemp --suffix=.mp4)
    "$ffmpeg" "${common[@]}" -i gpu_hevc_hdr10_aac.mp4 -map 0 -c copy -tag:v hvc1 "$plain"
    python3 "$(dirname "$out")/../scripts/add-dovi-record.py" "$plain" "$dovi_gpu" dvvC "$p8"
    rm -f "$plain"
    "$ffprobe" -v quiet -print_format json -show_streams -show_chapters -show_format \
        "$dovi_gpu" > "${dovi_gpu%.*}.ffprobe.json"
    echo "made $dovi_gpu ($(stat -c %s "$dovi_gpu") bytes)"
fi

# AV1 and VP9 for the GPU path (P16.8d1): SVT-AV1 with its hidden
# alt-ref frames; 10-bit HDR10 AV1 with mastering display and content
# light metadata OBUs; VP9 with Opus in WebM.
make gpu_av1_aac.mp4 -f lavfi -i "testsrc2=size=320x240:rate=24:duration=4" \
    -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=4" \
    -map 0:v -map 1:a -c:v libsvtav1 -preset 10 -crf 40 -g 48 \
    -svtav1-params keyint=48 -c:a aac -b:a 64k -ac 2 -movflags +faststart
make gpu_av1_hdr10_aac.mp4 -f lavfi -i "testsrc2=size=320x240:rate=24:duration=4" \
    -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=4" \
    -map 0:v -map 1:a -c:v libsvtav1 -pix_fmt yuv420p10le -preset 10 -crf 40 -g 48 \
    -svtav1-params "keyint=48:color-primaries=bt2020:transfer-characteristics=smpte2084:matrix-coefficients=bt2020-ncl:mastering-display=G(0.17,0.797)B(0.131,0.046)R(0.708,0.292)WP(0.3127,0.329)L(1000,0.0001):content-light=1000,400" \
    -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc \
    -c:a aac -b:a 64k -ac 2 -movflags +faststart
make gpu_vp9_opus.webm -f lavfi -i "testsrc2=size=320x240:rate=24:duration=4" \
    -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=4" \
    -map 0:v -map 1:a -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -b:v 300k -g 48 \
    -c:a libopus -b:a 64k -ac 2

# Hand-built Matroska block forms for the demuxer (P11.2a).
if [[ ! -e edge_blocks.mkv ]]; then
    python3 "$(dirname "$out")/../scripts/make-edge-blocks.py" edge_blocks.mkv
    "$ffprobe" -v quiet -print_format json -show_streams -show_chapters -show_format \
        edge_blocks.mkv > edge_blocks.ffprobe.json
    echo "made edge_blocks.mkv ($(stat -c %s edge_blocks.mkv) bytes)"
fi

# Packet oracles for the demuxer tests: every packet's stream, pts,
# duration, size, flags and CRC-32, as ffprobe demuxes them.
for clip in edge_blocks.mkv h264_aac_subs.mkv hevc_ac3_flac.mkv keyframes_cues.mkv \
    keyframes_no_cues.mkv vp9_opus.webm av1_10bit_pq.mkv image_attachments.mka \
    h264_aac.mp4 h264_aac_moov_last.mp4 keyframes_bframes.mp4 hevc_ac3_eac3_subs.mp4 \
    av1_opus.mp4 eac3_51.mp4 pcm_twos.mov h264_alac.mov; do
    oracle="${clip%.*}.packets.txt"
    if [[ ! -e $oracle ]]; then
        "$ffprobe" -v quiet -show_entries packet=stream_index,pts,duration,size,flags,data_hash \
            -show_data_hash CRC32 -of csv=p=0 "$clip" > "$oracle"
    fi
done

# Sample entry oracles for the fMP4 writer (P11.2c): each stream's MP4
# sample entry as ffmpeg's mov muxer writes it when remuxing.
for clip in h264_aac_subs.mkv h264_sar.mkv h264_interlaced_bb.mkv hevc_ac3_flac.mkv \
    hevc_main10_pq.mkv hevc_full_range.mkv hevc_dovi_p8_blocks.mkv hevc_dovi_p5_blocks.mkv \
    av1_10bit_pq.mkv vp9_10bit_hdr.mkv vp9_opus.webm vp9_full_range.mp4 vp9_444.webm \
    aac_stereo.mka ac3_51.mkv eac3_stereo.mka opus_51.mka flac_71.mka mp2_stereo.mka \
    mp3_stereo.mka alac_stereo.mka; do
    oracle="${clip%.*}.entries.txt"
    if [[ ! -e $oracle ]]; then
        python3 "$(dirname "$out")/../scripts/dump-mp4-entries.py" "$(dirname "$ffmpeg")" "$clip" "$oracle" \
            || echo "no entries for $clip"
    fi
done

# Keyframe oracles: the first video stream's keyframe packet times, as
# ffprobe reports them (what Jellyfin's ffprobe keyframe extractor reads).
for clip in *.mkv *.mp4 *.mov *.webm; do
    oracle="${clip%.*}.keyframes.txt"
    if [[ -e $oracle ]] || [[ -z $("$ffprobe" -v error -select_streams v:0 \
        -show_entries stream=index -of csv=p=0 "$clip") ]]; then
        continue
    fi
    "$ffprobe" -v error -select_streams v:0 -show_entries packet=pts_time,flags \
        -of csv=p=0 "$clip" | awk -F, '$2 ~ /^K/ { print $1 }' > "$oracle"
done

echo "fixtures in $out (ffmpeg: $("$ffmpeg" -hide_banner -version | head -1))"
