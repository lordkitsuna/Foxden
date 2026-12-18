// What the checks share: their media (made with jellyfin-ffmpeg), the
// server's first setup through the API, and signing in in a page.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { sleep } from "./browser.mjs";

export const USER = "checker";
export const PASSWORD = "check-password";
const AUTHORIZATION = 'MediaBrowser Client="web-check", Device="check", DeviceId="web-check", Version="1"';

// The movie's subtitle lines, on screen for its whole length.
const MOVIE_SECONDS = 60;
const TRACK_SECONDS = 40;

// Makes the media below `work`/media: a movie with an ASS subtitle track
// (and the font it uses, attached when fontconfig finds one) and an
// album of two tracks.
export function makeMedia(work, ffmpeg) {
  const media = join(work, "media");
  const movieFolder = join(media, "movies", "Check Movie (2024)");
  const album = join(media, "music", "Check Artist", "Check Album");
  mkdirSync(movieFolder, { recursive: true });
  mkdirSync(album, { recursive: true });
  const font = systemFont();
  const script = join(work, "check.ass");
  writeFileSync(script, assScript(font?.family || "sans-serif"));
  const movie = join(movieFolder, "Check Movie (2024).mkv");
  const fontArguments = font ? ["-attach", font.file, "-metadata:s:t", "mimetype=font/ttf"] : [];
  run(ffmpeg, [
    "-f", "lavfi", "-i", `testsrc2=size=1280x720:rate=24:duration=${MOVIE_SECONDS}`,
    "-f", "lavfi", "-i", `sine=frequency=440:duration=${MOVIE_SECONDS}`,
    "-i", script,
    "-map", "0", "-map", "1", "-map", "2",
    "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", "48",
    "-c:a", "aac", "-c:s", "ass", "-disposition:s:0", "default",
    ...fontArguments,
    movie,
  ]);
  const tracks = [
    { file: "01 - First Song.flac", title: "First Song", frequency: 330 },
    { file: "02 - Second Song.flac", title: "Second Song", frequency: 550 },
  ];
  tracks.forEach((track, index) => {
    run(ffmpeg, [
      "-f", "lavfi", "-i", `sine=frequency=${track.frequency}:duration=${TRACK_SECONDS}`,
      "-metadata", `title=${track.title}`,
      "-metadata", "artist=Check Artist",
      "-metadata", "album_artist=Check Artist",
      "-metadata", "album=Check Album",
      "-metadata", `track=${index + 1}`,
      join(album, track.file),
    ]);
  });
  return { media, movie, script, font };
}

// The ASS script: lines exercising placement, alignment, colour, size,
// borders and bold, using `family`.
function assScript(family) {
  const end = `0:00:${MOVIE_SECONDS - 1}.00`;
  return `[Script Info]
ScriptType: v4.00+
PlayResX: 1280
PlayResY: 720
WrapStyle: 0
ScaledBorderAndShadow: yes

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,${family},48,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,3,0,2,40,40,40,1
Style: Top,${family},40,&H0000FFFF,&H000000FF,&H00400000,&H80000000,-1,0,0,0,100,100,0,0,1,2,0,8,40,40,30,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.00,${end},Default,,0,0,0,,Foxden subtitle check, bottom line
Dialogue: 0,0:00:00.00,${end},Top,,0,0,0,,A bold yellow line at the top
Dialogue: 0,0:00:00.00,${end},Default,,0,0,0,,{\\pos(320,360)\\fs64\\c&HFF8000&}Placed
`;
}

// A TrueType font fontconfig finds for "sans-serif": its file and family.
function systemFont() {
  try {
    const answer = execFileSync("fc-match", ["-f", "%{file}\n%{family[0]}", "sans-serif:fontformat=TrueType"], {
      encoding: "utf8",
    });
    const [file, family] = answer.split("\n");
    return file.endsWith(".ttf") ? { file, family } : null;
  } catch {
    return null;
  }
}

function run(program, args) {
  execFileSync(program, ["-hide_banner", "-loglevel", "error", "-y", ...args], { stdio: "inherit" });
}

// The server's first setup: the wizard, a user, the two libraries, and a
// wait for the scan. What the checks need from it.
export async function setUpServer(url, media) {
  const call = api(url);
  await call.wait();
  await call.post("/Startup/Configuration", { UICulture: "en-US", MetadataCountryCode: "US", PreferredMetadataLanguage: "en" });
  await call.get("/Startup/User");
  await call.post("/Startup/User", { Name: USER, Password: PASSWORD });
  await call.post("/Startup/Complete", {});
  const login = await call.post("/Users/AuthenticateByName", { Username: USER, Pw: PASSWORD });
  call.token = login.AccessToken;
  const userId = login.User.Id;
  for (const [name, type] of [["Movies", "movies"], ["Music", "music"]]) {
    const query = new URLSearchParams({ name, collectionType: type, paths: join(media, type), refreshLibrary: "true" });
    await call.post(`/Library/VirtualFolders?${query}`, { LibraryOptions: {} });
  }
  const items = async (type) =>
    (await call.get(`/Users/${userId}/Items?IncludeItemTypes=${type}&Recursive=true&SortBy=SortName&Fields=MediaSources`)).Items;
  for (let attempt = 0; attempt < 300; attempt++) {
    const [movies, tracks, albums] = [await items("Movie"), await items("Audio"), await items("MusicAlbum")];
    if (movies.length === 1 && tracks.length === 2 && albums.length === 1) {
      return { api: call, userId, movie: movies[0], tracks, album: albums[0] };
    }
    await sleep(200);
  }
  throw new Error("the scan did not find the movie, the album and its two tracks");
}

// Calls to the server's API, with the checker's token once signed in.
export function api(url) {
  const request = async (method, path, body) => {
    const headers = { Authorization: AUTHORIZATION };
    if (call.token) headers["X-Emby-Token"] = call.token;
    if (body !== undefined) headers["Content-Type"] = "application/json";
    const response = await fetch(url + path, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    if (!response.ok) throw new Error(`${method} ${path}: ${response.status}`);
    const text = await response.text();
    return text ? JSON.parse(text) : null;
  };
  const call = {
    token: null,
    get: (path) => request("GET", path),
    post: (path, body) => request("POST", path, body),
    async wait() {
      for (let attempt = 0; attempt < 600; attempt++) {
        try {
          return await call.get("/System/Info/Public");
        } catch {
          await sleep(100);
        }
      }
      throw new Error("the server did not start");
    },
  };
  return call;
}

// Signs `page` in through the web client's form.
export async function signIn(page, url) {
  await page.goto(`${url}/web/login`);
  const left = page.next("Page.loadEventFired");
  await page.evaluate((user, password) => {
    const form = document.querySelector('form[action="web/login"]');
    form.querySelector('[name="username"]').value = user;
    form.querySelector('[name="password"]').value = password;
    form.requestSubmit();
  }, USER, PASSWORD);
  await left;
  await page.waitFor("the signed-in home page", () => !location.pathname.endsWith("/login") && document.querySelector("main#content"));
}

// Starts the album shown in `page` with its "Play" button. The music
// player's island loads lazily and ignores clicks until it is there, so
// this clicks again (every 2 s) until the bar shows the queue.
export function playAlbum(page) {
  return page.waitFor("the music bar with a queue", () => {
    if (document.querySelector(".music-bar:not([hidden])")) return true;
    if (!(Date.now() - (window.lastPlayClick || 0) < 2000)) {
      window.lastPlayClick = Date.now();
      document.querySelector("main [data-music-play]")?.click();
    }
    return false;
  });
}

// Starts the video on the item page shown in `page` with the player's
// big button, clicking again (every 2 s) until the player takes it (the
// island loads lazily, as the music player's does); `started` says when.
export function playVideo(page, started) {
  return page.waitFor("the player to start", (started) => {
    if (new Function(`return (${started})()`)()) return true;
    const button = document.querySelector(".player-start");
    if (button && button.getAttribute("aria-busy") !== "true" && !(Date.now() - (window.lastStartClick || 0) < 2000)) {
      window.lastStartClick = Date.now();
      button.click();
    }
    return false;
  }, started.toString());
}
