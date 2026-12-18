// Page navigation keeps playback going (ADR 0033): links swap <main>
// without reloading the shell. A playing video's island moves to the
// dock when its page is left, keeps playing there, and moves back when
// the item's page opens again; the music bar keeps playing across pages,
// and pauses while a video plays (and the video while music plays);
// closing it stops the music for good.
// On a touch device (emulated) there is no dock: leaving the page pauses
// the video. Real playback in the browser (no app shell).
import { expect } from "./expect.mjs";
import { sleep } from "./browser.mjs";
import { playAlbum, playVideo, signIn } from "./setup.mjs";

export default async function check({ browser, url, server }) {
  const page = await browser.newPage();
  await signIn(page, url);
  await page.evaluate(() => (window.sameDocument = true));
  expect(
    await page.evaluate(() => document.querySelector("#user-menu [data-select-server]")?.hidden === true),
    "no Select Server in a browser (no app shell)",
  );

  // A settings form's Save says it saved, then is Save again.
  await page.goto(`${url}/web/settings/display`);
  await page.evaluate(() => (window.sameDocument = true));
  const saveLabel = await page.evaluate(() => document.querySelector("main form [data-saved]").textContent);
  await page.click("main form [data-saved]");
  await page.waitFor("Save saying it saved", () => {
    const button = document.querySelector("main form [data-saved]");
    return button?.classList.contains("saved") && button.textContent === button.dataset.saved;
  });
  await page.waitFor("Save again after a moment", (label) => {
    const button = document.querySelector("main form [data-saved]");
    return !button.classList.contains("saved") && button.textContent === label;
  }, saveLabel);
  expect(await page.evaluate(() => window.sameDocument === true), "saved in place, no reload");

  // A video, docked and brought back.
  await page.goto(`${url}/web/item/${server.movie.Id}`);
  await page.evaluate(() => (window.sameDocument = true));
  await playVideo(page, () => {
    const video = document.querySelector("main video.player");
    if (video && video.currentTime > 1) window.checkedVideo = video;
    return Boolean(window.checkedVideo);
  });
  await page.click("header a.brand");
  await page.waitFor("the home page, the video in the dock", () =>
    !location.pathname.includes("/item/") && document.querySelector("#dock video.player") === window.checkedVideo);
  await stillAdvancing(page, "the docked video", () => window.checkedVideo.currentTime);
  await page.click("#dock .dock-open");
  await page.waitFor("the item's page, the video back in it", () =>
    location.pathname.includes("/item/") &&
    document.querySelector("main video.player") === window.checkedVideo &&
    !document.querySelector("#dock video"));
  await stillAdvancing(page, "the video back on its page", () => window.checkedVideo.currentTime);
  expect(await page.evaluate(() => window.sameDocument === true), "no reload while the video moved");
  await page.evaluate(() => window.checkedVideo.pause());

  // Music, across pages.
  await page.goto(`${url}/web/item/${server.album.Id}`);
  await page.evaluate(() => (window.sameDocument = true));
  await page.waitFor("the album's page", (id) => location.pathname.endsWith(`item/${id}`), server.album.Id);
  await playAlbum(page);
  await page.waitFor("the music playing", () => {
    const time = document.querySelector(".music-time")?.textContent.trim();
    return time && time !== "0:00";
  });
  await page.click("header a.brand");
  await page.waitFor("the home page", () => !location.pathname.includes("/item/"));
  await stillAdvancing(page, "the music after navigating", () => {
    const [minutes, seconds] = document.querySelector(".music-time").textContent.trim().split(":").map(Number);
    return minutes * 60 + seconds;
  });
  expect(
    await page.evaluate(() => window.sameDocument === true && document.querySelector(".music-title")?.textContent === "First Song"),
    "the same document, still on the first track",
  );

  // One player at a time: the video starting pauses the music, the
  // music going on pauses the video.
  await page.evaluate((id) => {
    const link = document.createElement("a");
    link.href = `web/item/${id}`;
    document.querySelector("main#content").append(link);
    link.click();
  }, server.movie.Id);
  await page.waitFor("the movie's page", () => location.pathname.includes("/item/") && document.querySelector("main video.player"));
  await playVideo(page, () => {
    const video = document.querySelector("main video.player");
    return Boolean(video && !video.paused && video.currentTime > 0.5);
  });
  await page.waitFor("the music paused", () =>
    [...document.querySelectorAll(".music-bar audio")].every((audio) => audio.paused) &&
    document.querySelector(".music-controls .big").title === "Play");
  await page.click(".music-controls .big");
  await page.waitFor("the music playing, the video paused", () =>
    document.querySelector("main video.player").paused &&
    [...document.querySelectorAll(".music-bar audio")].some((audio) => !audio.paused));

  // Closing the music bar stops the music and forgets the queue: no bar
  // after a reload either.
  await page.click(".music-bar .music-close");
  await page.waitFor("the music stopped, the bar gone", () =>
    document.querySelector(".music-bar").hidden &&
    [...document.querySelectorAll(".music-bar audio")].every((audio) => audio.paused && !audio.getAttribute("src")));
  await page.goto(`${url}/web/`);
  await new Promise((resolve) => setTimeout(resolve, 1000));
  expect(
    await page.evaluate(() => !document.querySelector(".music-bar") || document.querySelector(".music-bar").hidden),
    "no music bar after a reload",
  );
  page.expectNoErrors();

  const phone = await browser.newPage();
  await phone.send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await signIn(phone, url);
  expect(await phone.evaluate(() => matchMedia("(hover: none) and (pointer: coarse)").matches), "touch emulated");
  await phone.goto(`${url}/web/item/${server.movie.Id}`);
  await playVideo(phone, () => {
    const video = document.querySelector("main video.player");
    if (video && video.currentTime > 1) window.checkedVideo = video;
    return Boolean(window.checkedVideo);
  });
  await phone.click("header a.brand");
  await phone.waitFor("the home page, no dock, the video paused", () =>
    !location.pathname.includes("/item/") && !document.querySelector("#dock video") && window.checkedVideo.paused);
  phone.expectNoErrors();
}

// Two readings of `position` (seconds), 2.5 s apart, must grow.
async function stillAdvancing(page, what, position) {
  const before = await page.evaluate(position);
  await sleep(2500);
  const after = await page.evaluate(position);
  expect(after > before, `${what} advancing (${before} s, then ${after} s)`);
}
