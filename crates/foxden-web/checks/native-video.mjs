// The video player inside Jellyfin Media Player / Jellyfin Desktop
// (ADR 0034): with the app's NativeShell present, the item's play button
// hands the stream to the app's mpv instead of the page's <video>; mpv's
// signals drive the controls and the playback reports, and the end of
// playback stops mpv and leaves the theatre view. The app is emulated
// (fake-shell.js), so this checks our side of the bridge only.
import { readFileSync } from "node:fs";

import { expect, nowPlaying } from "./expect.mjs";
import { playVideo, signIn } from "./setup.mjs";

export default async function check({ browser, url, server }) {
  const page = await browser.newPage();
  await page.addInitScript(readFileSync(new URL("fake-shell.js", import.meta.url), "utf8"));
  await signIn(page, url);
  const movie = server.movie;
  await page.goto(`${url}/web/item/${movie.Id}`);
  await playVideo(page, () => window.fakeShell.calls.some((call) => call.name === "load"));
  const load = await page.waitFor("mpv's load call", () => window.fakeShell.calls.find((call) => call.name === "load"));
  const [streamUrl, position, stream, , subtitle] = load.args;
  expect(streamUrl.startsWith(url) && streamUrl.includes(movie.Id), `load's URL is the movie's stream (${streamUrl})`);
  expect(position.startMilliseconds === 0 && position.autoplay === true, `load starts at 0, playing (${JSON.stringify(position)})`);
  expect(stream.type === "video", `load's stream type is video (${stream.type})`);
  expect(subtitle === "#1", `load selects the default ASS track, embedded (${subtitle})`);
  await page.waitFor("the theatre view", () => document.querySelector(".player-frame.native-video.theatre"));

  await page.evaluate(() => {
    window.fakeShell.emit("updateDuration", 60000);
    window.fakeShell.emit("playing");
    window.fakeShell.emit("positionUpdate", 12000);
  });
  await page.waitFor("the position from mpv on the controls", () =>
    document.querySelector(".osd-time")?.textContent.trim() === "0:12");
  await nowPlaying(server.api, movie.Id, "the server hears the native playback");

  await page.click(".osd-button.big");
  await page.waitFor("mpv's pause call", () => window.fakeShell.calls.some((call) => call.name === "pause"));
  await page.evaluate(() => window.fakeShell.emit("paused"));
  await page.evaluate(() => [...document.querySelectorAll(".osd-row .osd-button")].find((button) => button.title && button.title.match(/rewind|back/i))?.click());
  const seek = await page.waitFor("mpv's seekTo call", () => window.fakeShell.calls.find((call) => call.name === "seekTo"));
  expect(seek.args[0] < 12000, `rewinding seeks back from 12 s (${seek.args[0]} ms)`);

  await page.evaluate(() => window.fakeShell.emit("finished"));
  await page.waitFor("mpv stopped and the theatre left", () =>
    window.fakeShell.calls.some((call) => call.name === "stop") && !document.querySelector(".player-frame.theatre"));
  await page.waitFor("every signal disconnected", () => window.fakeShell.connected() === 0);
  await nowPlaying(server.api, null, "the server hears the end");
  page.expectNoErrors();
}
