# Probe fixtures

Tiny clips (under 200 KB each) and, next to each, `<name>.ffprobe.json`:
`ffprobe -show_streams -show_chapters -show_format -print_format json`,
the oracle `crates/foxden-probe/tests/*_fixtures.rs` compares with. Video
clips also have `<name>.keyframes.txt`: the first video stream's keyframe
packet times as ffprobe prints them (`keyframe_fixtures.rs`). A few
Matroska and MP4 clips have `<name>.packets.txt`: every packet's stream, pts,
duration, size, flags and CRC-32 from ffprobe (`demuxer_fixtures.rs`).
Some have `<name>.entries.txt`: each video and audio stream's MP4 sample
entry as ffmpeg's mov muxer writes it when remuxing
(`scripts/dump-mp4-entries.py`; foxden-media `sample_entries.rs`).
Clips with subtitle tracks have `<name>.<index>.<srt|ass>`: what
Jellyfin's extraction command gets from jellyfin-ffmpeg for each track
(`scripts/gen-subtitle-oracles.sh [ffmpeg-dir]`; foxden-media
`subtitle_extraction.rs`). `ass_vtt_subs.mkv` carries an ASS track whose
events are out of time order and a WebVTT track.

Made by `scripts/gen-probe-fixtures.sh [ffmpeg-dir]`; `edge_cases.mkv`, `edge_blocks.mkv` (lacing, header
stripping, zlib, block groups, an unknown-size cluster; by
`scripts/make-edge-blocks.py`),
`cue_points.wav`, `edge_cues.flac`, `id3_edge.mp3`, `id3v1_only.mp3`,
`id3_prefixed.flac` and `vorbis_cut.ogg` are hand-built by
`scripts/make-edge-mkv.py` and `scripts/make-edge-audio.py` (cases
ffmpeg's muxers never write), and the `hevc_dovi_*` files get their Dolby
Vision records from `scripts/add-dovi-record.py`, and its oracle still comes from ffprobe (bit-exact flags, so
regenerating gives the same bytes with the same ffmpeg, except libx265's
threaded output, which varies between runs). The current files were made with jellyfin-ffmpeg 7.1.4-Jellyfin (portable
linux64 build, release v7.1.4-3), the ffmpeg Jellyfin 10.11 ships; it has
SVT-AV1 rather than libaom, which the script picks automatically. To
regenerate, delete the clips and their `.ffprobe.json` files and run the
script with jellyfin-ffmpeg's directory.
