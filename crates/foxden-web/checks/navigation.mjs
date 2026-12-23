// Page navigation (ADR 0033): links swap <main> without reloading the
// shell. A playing video keeps playing through a mark sent in place (its
// page comes back), and leaving its page stops it: reported as stopped
// with its place, on a computer and a touch device (emulated) alike.
// The music bar keeps playing across pages and through a form sent to
// another page (adding a user), and pauses while a video plays (and the
// video while music plays); closing it stops the music for good. A
// transcode that keeps failing stops too: when its page is left before
// a frame showed, and with an error after a few tries. The player's ←
// leaves fullscreen. Real playback in the browser (no app shell).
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
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(
    await page.evaluate(() => localStorage.getItem("jellyfin_credentials") === null),
    "no token in a browser's storage (only the Android app reads it)",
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

  // A video keeps playing through a mark sent in place, and stops when
  // its page is left.
  await page.goto(`${url}/web/item/${server.movie.Id}`);
  await page.evaluate(() => (window.sameDocument = true));
  await playVideo(page, () => {
    const video = document.querySelector("main video.player");
    if (video && video.currentTime > 1) window.checkedVideo = video;
    return Boolean(window.checkedVideo);
  });
  await page.evaluate(() => document.querySelector('main form[action$="/favorite"]').requestSubmit());
  await page.waitFor("the page back after the mark, the same video in it", () =>
    document.querySelector('main form[action$="/favorite"] [aria-pressed="true"]') &&
    document.querySelector("main video.player") === window.checkedVideo);
  await stillAdvancing(page, "the video after the mark", () => window.checkedVideo.currentTime);
  await leavesAndStops(page, server);
  expect(await page.evaluate(() => window.sameDocument === true), "no reload");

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

  // A form that leads elsewhere (adding a user) is sent without a
  // reload, so the music plays on; the new user's page follows.
  await page.evaluate(() => {
    const link = document.createElement("a");
    link.href = "web/dashboard/users/add";
    document.querySelector("main#content").append(link);
    link.click();
  });
  await page.waitFor("the add user page", () => document.querySelector('main form[action="web/dashboard/users/add"]'));
  await page.evaluate(() => {
    const form = document.querySelector('main form[action="web/dashboard/users/add"]');
    form.querySelector('[name="name"]').value = "Music Listener";
    form.requestSubmit();
  });
  await page.waitFor("the new user's page", () =>
    location.pathname.includes("/dashboard/users/") && !location.pathname.endsWith("/add") && !document.querySelector('main form[action="web/dashboard/users/add"]'));
  await stillAdvancing(page, "the music after adding a user", () => {
    const [minutes, seconds] = document.querySelector(".music-time").textContent.trim().split(":").map(Number);
    return minutes * 60 + seconds;
  });
  expect(await page.evaluate(() => window.sameDocument === true), "the user added without a reload");
  const users = await server.api.get("/Users");
  expect(users.some((user) => user.Name === "Music Listener"), "the user exists");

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
  await leavesAndStops(phone, server);
  phone.expectNoErrors();

  await failingStreamStops(browser, url, server);
  await backLeavesFullscreen(browser, url, server);
}

// The player's ← in fullscreen leaves fullscreen and the theatre view
// (it used to leave only the theatre view, hidden behind fullscreen).
async function backLeavesFullscreen(browser, url, server) {
  const page = await browser.newPage();
  await signIn(page, url);
  await page.goto(`${url}/web/item/${server.movie.Id}`);
  await playVideo(page, () => document.querySelector("main video.player")?.currentTime > 1);
  await page.click(".osd-fullscreen");
  await page.waitFor("the player in fullscreen", () =>
    document.fullscreenElement?.classList.contains("player-frame"));
  await page.click(".osd-top [data-player-back]");
  await page.waitFor("fullscreen and the theatre view left", () =>
    !document.fullscreenElement && !document.querySelector(".player-frame.theatre"));
  page.expectNoErrors();
}

// A transcode whose init segment the server keeps failing (as a 4K HEVC
// source did on the GPU path): leaving the page before a frame showed
// reports the playback stopped and stops the fetching, and staying
// shows the error after a few tries, also reported as stopped.
async function failingStreamStops(browser, url, server) {
  const page = await browser.newPage();
  await signIn(page, url);
  // Narrower than the movie, for direct play too: the server transcodes.
  await page.evaluate(() => {
    localStorage.setItem("maxVideoWidth", "640");
    localStorage.setItem("limitSupportedVideoResolution", "true");
  });
  const watch = () => page.evaluate(() => {
    window.initRequests = 0;
    window.startReports = 0;
    window.stopReports = [];
    const original = window.fetch;
    window.fetch = (resource, options) => {
      const address = String(resource instanceof Request ? resource.url : resource);
      if (address.includes("/-1.mp4")) {
        window.initRequests++;
        return Promise.resolve(new Response("", { status: 500 }));
      }
      if (address.endsWith("Sessions/Playing")) window.startReports++;
      if (address.endsWith("Sessions/Playing/Stopped")) window.stopReports.push(JSON.parse(options.body));
      return original(resource, options);
    };
  });
  const start = async () => {
    await page.waitFor("the movie's page", () => document.querySelector("main .player-start"));
    await playVideo(page, () => window.initRequests > 0 && window.startReports > 0);
  };

  // `mse=1`: our loader even where the browser plays HLS itself.
  await page.goto(`${url}/web/item/${server.movie.Id}?mse=1`);
  await watch();
  await start();
  await page.click("header a.brand");
  await page.waitFor("the home page, the playback reported stopped", () =>
    !location.pathname.includes("/item/") &&
    window.stopReports.length > 0);
  const asked = await page.evaluate(() => window.initRequests);
  await sleep(4000);
  const later = await page.evaluate(() => window.initRequests);
  expect(later === asked, `no fetching after leaving (${asked} requests, then ${later})`);
  for (let attempt = 0; ; attempt++) {
    const sessions = await server.api.get("/Sessions");
    if (!sessions.some((session) => session.NowPlayingItem?.Id === server.movie.Id)) break;
    expect(attempt < 50, "the server shows the movie playing no more");
    await sleep(100);
  }

  await page.goto(`${url}/web/item/${server.movie.Id}?mse=1`);
  await watch();
  await start();
  await page.waitFor("the error shown", () => document.querySelector("main .player-message[role=alert]"));
  const tries = await page.evaluate(() => window.initRequests);
  expect(tries === 5, `the init segment tried 5 times (${tries})`);
  expect(await page.evaluate(() => window.stopReports.length === 1), "the failed playback reported stopped");
  await page.evaluate(() => {
    localStorage.removeItem("maxVideoWidth");
    localStorage.removeItem("limitSupportedVideoResolution");
  });
}

// Leaves the playing video's page for the home page: the video pauses
// and goes with its page, the player reports playback stopped with the
// place it stopped at (the check's movie is too short for the server to
// keep it as a resume point, as in Jellyfin), and the server shows it
// playing no more (no progress report came after the stop).
async function leavesAndStops(page, server) {
  await page.evaluate(() => {
    window.stopReports = [];
    const original = window.fetch;
    window.fetch = (resource, options) => {
      if (String(resource).endsWith("Sessions/Playing/Stopped")) window.stopReports.push(JSON.parse(options.body));
      return original(resource, options);
    };
  });
  await page.click("header a.brand");
  await page.waitFor("the home page, the video paused and gone", () =>
    !location.pathname.includes("/item/") &&
    window.checkedVideo.paused &&
    !window.checkedVideo.isConnected &&
    !document.querySelector("video.player"));
  const [stop] = await page.evaluate(() => window.stopReports);
  expect(stop?.ItemId === server.movie.Id && stop.PositionTicks > 10_000_000, `a stop report with its place (${JSON.stringify(stop)})`);
  for (let attempt = 0; ; attempt++) {
    await sleep(100);
    const sessions = await server.api.get("/Sessions");
    if (!sessions.some((session) => session.NowPlayingItem?.Id === server.movie.Id)) break;
    expect(attempt < 50, "the server shows the movie playing no more");
  }
  await sleep(1000);
  const sessions = await server.api.get("/Sessions");
  expect(!sessions.some((session) => session.NowPlayingItem?.Id === server.movie.Id), "still stopped a second later (no report after the stop)");
}

// Two readings of `position` (seconds), 2.5 s apart, must grow.
async function stillAdvancing(page, what, position) {
  const before = await page.evaluate(position);
  await sleep(2500);
  const after = await page.evaluate(position);
  expect(after > before, `${what} advancing (${before} s, then ${after} s)`);
}
