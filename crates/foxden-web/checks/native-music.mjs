// The music player inside Jellyfin Media Player / Jellyfin Desktop
// (ADR 0035): the bar plays through the app's mpv (`streamdata.type`
// "music"), one track at a time; mpv's signals drive the bar, and
// "finished" moves the queue on. The app is emulated (fake-shell.js).
import { readFileSync } from "node:fs";

import { expect, nowPlaying } from "./expect.mjs";
import { playAlbum, signIn } from "./setup.mjs";

export default async function check({ browser, url, server }) {
  const page = await browser.newPage();
  await page.addInitScript(readFileSync(new URL("fake-shell.js", import.meta.url), "utf8"));
  await signIn(page, url);
  const [first, second] = server.tracks;
  await page.goto(`${url}/web/item/${server.album.Id}`);
  await playAlbum(page);
  const load = await page.waitFor("mpv's load call", () => window.fakeShell.calls.find((call) => call.name === "load"));
  const [streamUrl, position, stream] = load.args;
  expect(streamUrl.startsWith(url) && streamUrl.includes(first.Id), `load's URL is the first track's stream (${streamUrl})`);
  expect(stream.type === "music", `load's stream type is music (${stream.type})`);
  expect(position.autoplay === true, "load plays at once");
  await page.waitFor("the bar with the first track", () =>
    document.querySelector(".music-bar:not([hidden]) .music-title")?.textContent === "First Song");

  await page.evaluate(() => {
    window.fakeShell.emit("updateDuration", 40000);
    window.fakeShell.emit("playing");
    window.fakeShell.emit("positionUpdate", 5000);
  });
  await page.waitFor("the position from mpv on the bar", () => document.querySelector(".music-time")?.textContent.trim() === "0:05");
  await nowPlaying(server.api, first.Id, "the server hears the first track");

  await page.click(".music-button.big");
  await page.waitFor("mpv's pause call", () => window.fakeShell.calls.some((call) => call.name === "pause"));
  await page.evaluate(() => {
    window.fakeShell.emit("paused");
    window.fakeShell.emit("finished");
  });
  const next = await page.waitFor("the second track loaded", (id) =>
    window.fakeShell.calls.filter((call) => call.name === "load").find((call) => call.args[0].includes(id)), second.Id);
  expect(next.args[2].type === "music", "the second load is music too");
  await page.waitFor("the bar with the second track", () => document.querySelector(".music-title")?.textContent === "Second Song");
  await page.evaluate(() => window.fakeShell.emit("playing"));
  await nowPlaying(server.api, second.Id, "the server hears the second track");
  page.expectNoErrors();
}
