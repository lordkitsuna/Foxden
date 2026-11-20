# Probe fixtures

Tiny clips (under 200 KB each) and, next to each, `<name>.ffprobe.json`:
`ffprobe -show_streams -show_chapters -show_format -print_format json`,
the oracle `crates/jf-probe/tests/*_fixtures.rs` compares with.

Made by `scripts/gen-probe-fixtures.sh [ffmpeg-dir]`; `edge_cases.mkv` is
hand-built by `scripts/make-edge-mkv.py` (cases ffmpeg's muxer never
writes), and its oracle still comes from ffprobe (bit-exact flags, so
regenerating gives the same bytes with the same ffmpeg). The current files
were made with ffmpeg 6.1.1 (Ubuntu build). PLAN asks for jellyfin-ffmpeg
7.1; the oracle JSON should be regenerated with its ffprobe once it is
available here (delete the `.ffprobe.json` files and the clips, then run
the script with jellyfin-ffmpeg's directory).
