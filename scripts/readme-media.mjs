// Makes the README's pictures (docs/media/): stills of the web client
// on a desktop and a phone, from a running server with a real library,
// in headless Chromium (crates/foxden-web/checks/browser.mjs).
//
// Usage:
//   node scripts/readme-media.mjs --url http://127.0.0.1:8096 \
//     --user demo --password demo --series "<a series>" --album "<an album>" \
//     [--player-at <seconds>] [--only stills,phone] [--out docs/media]
// Use a user made for it: its name shows in the pictures.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";

import { launch, sleep } from "../crates/foxden-web/checks/browser.mjs";
import { playAlbum, playVideo } from "../crates/foxden-web/checks/setup.mjs";

const { values: options } = parseArgs({
  options: {
    url: { type: "string" },
    user: { type: "string" },
    password: { type: "string" },
    series: { type: "string" },
    album: { type: "string" },
    "player-at": { type: "string", default: "60" },
    only: { type: "string", default: "stills,phone" },
    out: { type: "string", default: "docs/media" },
  },
});
for (const name of ["url", "user", "password", "series", "album"]) {
  if (!options[name]) throw new Error(`--${name} is required`);
}
const url = options.url.replace(/\/$/, "");
mkdirSync(options.out, { recursive: true });

const items = await findItems();
// Each part in a browser of its own: a music queue or a docked video
// from one would carry into the next.
let browser;
for (const [name, part] of [["stills", stills], ["phone", phone]]) {
  if (!options.only.split(",").includes(name)) continue;
  browser = await launch();
  try {
    await part();
  } finally {
    await browser.close();
  }
}

// The series, its first episode and the album, through the API.
async function findItems() {
  const authorization = 'MediaBrowser Client="readme-media", Device="script", DeviceId="readme-media", Version="1"';
  const login = await (await fetch(`${url}/Users/AuthenticateByName`, {
    method: "POST",
    headers: { Authorization: authorization, "Content-Type": "application/json" },
    body: JSON.stringify({ Username: options.user, Pw: options.password }),
  })).json();
  const get = async (path) => (await fetch(url + path, { headers: { "X-Emby-Token": login.AccessToken } })).json();
  const user = login.User.Id;
  const find = async (type, name) => {
    const found = await get(`/Users/${user}/Items?Recursive=true&IncludeItemTypes=${type}&SearchTerm=${encodeURIComponent(name)}`);
    if (!found.Items?.length) throw new Error(`no ${type} named like ${name}`);
    return found.Items[0];
  };
  const series = await find("Series", options.series);
  const album = await find("MusicAlbum", options.album);
  const episodes = await get(`/Shows/${series.Id}/Episodes?UserId=${user}`);
  return { series, album, episode: episodes.Items[0] };
}

async function page(width, height, scale = 1, mobile = false) {
  const opened = await browser.newPage();
  await opened.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: scale, mobile });
  await opened.send("Emulation.setScrollbarsHidden", { hidden: true });
  if (mobile) await opened.send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await opened.goto(`${url}/web/login`);
  const signedIn = opened.next("Page.loadEventFired");
  await opened.evaluate((user, password) => {
    const form = document.querySelector('form[action="web/login"]');
    form.querySelector('[name="username"]').value = user;
    form.querySelector('[name="password"]').value = password;
    form.requestSubmit();
  }, options.user, options.password);
  await signedIn;
  return opened;
}

// Waits for the page's pictures, then saves a WebP still.
async function shoot(target, name) {
  await target.waitFor(`${name}'s pictures`, () =>
    [...document.images].filter((image) => image.src && image.getBoundingClientRect().top < innerHeight)
      .every((image) => image.complete))
    .catch(async () => console.log(`${name}: pictures still loading:`, await target.evaluate(() =>
      [...document.images].filter((image) => !image.complete).map((image) => image.src))));
  await sleep(600);
  const { data } = await target.send("Page.captureScreenshot", { format: "webp", quality: 82 });
  writeFileSync(join(options.out, `${name}.webp`), Buffer.from(data, "base64"));
  console.log(`wrote ${name}.webp`);
}

// Starts the episode and moves it to --player-at (a resumed position
// could land anywhere).
async function playEpisode(target) {
  await playVideo(target, () => {
    const video = document.querySelector("main video.player");
    return Boolean(video && video.currentTime > 0.5);
  });
  await target.evaluate((at) => {
    const video = document.querySelector("main video.player");
    video.currentTime = Math.min(at, video.duration - 5 || at);
  }, Number(options["player-at"]));
  await target.waitFor("the seek", () => !document.querySelector("main video.player").seeking);
}

async function stills() {
  const desk = await page(1440, 900);
  await desk.goto(`${url}/web/`);
  await shoot(desk, "home");
  await desk.goto(`${url}/web/item/${items.series.Id}`);
  await shoot(desk, "series");
  await desk.goto(`${url}/web/item/${items.episode.Id}`);
  await playEpisode(desk);
  await sleep(1800);
  await desk.evaluate(() => document.querySelector("main video.player").pause());
  await shoot(desk, "player");
  await desk.goto(`${url}/web/item/${items.album.Id}`);
  await playAlbum(desk);
  await desk.waitFor("the music playing", () => document.querySelector(".music-time")?.textContent.trim() !== "0:00");
  await shoot(desk, "music");
  await desk.click(".music-bar button[aria-expanded]");
  await desk.waitFor("Now Playing", () => document.querySelector(".now-playing:not([hidden])"));
  await shoot(desk, "now-playing");
}

async function phone() {
  const handset = await page(412, 915, 2, true);
  await handset.goto(`${url}/web/`);
  await shoot(handset, "phone-home");
  await handset.goto(`${url}/web/item/${items.series.Id}`);
  await shoot(handset, "phone-series");
}
