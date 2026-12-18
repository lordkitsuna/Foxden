// A stand-in for what Jellyfin Media Player and Jellyfin Desktop inject
// into the page: `window.NativeShell` (with the app's device profile) and
// `window.api.player`, mpv behind a Qt web channel (fire-and-forget
// calls; signals with connect/disconnect). Loaded before the page's own
// scripts. It records every call in `window.fakeShell.calls` and lets a
// check send mpv's signals with `window.fakeShell.emit(name, value)`.
(() => {
  const calls = [];
  const handlers = new Map();
  const signal = (name) => ({
    connect(handler) {
      if (!handlers.has(name)) handlers.set(name, new Set());
      handlers.get(name).add(handler);
    },
    disconnect(handler) {
      handlers.get(name)?.delete(handler);
    },
  });
  const method = (name) => (...args) => {
    calls.push({ name, args: JSON.parse(JSON.stringify(args)) });
  };
  const player = {};
  for (const name of ["load", "play", "pause", "stop", "seekTo", "setVolume", "setMuted", "setPlaybackRate"]) {
    player[name] = method(name);
  }
  for (const name of ["playing", "paused", "positionUpdate", "updateDuration", "finished", "error", "buffering"]) {
    player[name] = signal(name);
  }
  // mpv plays (nearly) anything directly, as the app's profile says.
  const profile = {
    Name: "Fake Jellyfin Media Player",
    MaxStreamingBitrate: 120000000,
    MaxStaticBitrate: 120000000,
    MusicStreamingTranscodingBitrate: 384000,
    DirectPlayProfiles: [{ Type: "Video" }, { Type: "Audio" }],
    TranscodingProfiles: [
      { Container: "ts", Type: "Video", VideoCodec: "h264", AudioCodec: "aac", Protocol: "hls", Context: "Streaming" },
      { Container: "mp3", Type: "Audio", AudioCodec: "mp3", Protocol: "http", Context: "Streaming" },
    ],
    ContainerProfiles: [],
    CodecProfiles: [],
    SubtitleProfiles: ["ass", "ssa", "srt", "subrip", "vtt", "webvtt", "pgssub", "dvdsub"].map((Format) => ({ Format, Method: "Embed" })),
  };
  window.NativeShell = { AppHost: { getDeviceProfile: () => profile } };
  window.api = { player };
  window.fakeShell = {
    calls,
    emit(name, value) {
      for (const handler of handlers.get(name) || []) handler(value);
    },
    connected: () => [...handlers.values()].reduce((sum, set) => sum + set.size, 0),
  };
})();
