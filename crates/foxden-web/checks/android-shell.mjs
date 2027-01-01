// The Jellyfin Android app (org.jellyfin.mobile) is a WebView around the
// server's web client, written for jellyfin-web. It loads the server's
// root and waits up to 10 s for a script whose path matches
// `.*/main\.[^/\s]+\.bundle\.js` (the sign that the web client loaded;
// else "Connection cannot be established"); it answers that request with
// its own script, which loads `/native/nativeshell.js` and the bundle
// again with `?deferred=true`. When the page requests
// `.../sessions/capabilities/full` it reads localStorage's
// `jellyfin_credentials` (`Servers[0].UserId`, `.AccessToken`), and
// without them it fails the same way. This check plays the app's part
// (from the app's JellyfinWebViewClient, Constants and
// injectionScript.js, read 2026-12-17), then plays a video with the
// shell present and signs out. On the way: "Select Server" opens the
// app's server list (NativeShell.selectServer), and the app's back
// button (window.NavigationHelper.goBack(), from its NavigationPlugin)
// goes back a page, and from the home page closes the app; the player's
// fullscreen is the app's (NativeShell.enableFullscreen), and back
// leaves the theatre view first. A video reports to the app's media
// notification, and "Audio only" plays its sound alone (P37.2), also by
// itself when the app leaves the screen (P37.3).
import { expect } from "./expect.mjs";
import { sleep } from "./browser.mjs";
import { PASSWORD, USER, playAlbum, playVideo } from "./setup.mjs";

const BUNDLE = /.*\/main\.[^/\s]+\.bundle\.js$/;

// What the app answers for the bundle: its injection script's steps.
const INJECTION = `
(() => {
  const scripts = ["/native/nativeshell.js", document.currentScript.src + "?deferred=true&ts=" + Date.now()];
  for (const src of scripts) {
    const script = document.createElement("script");
    script.src = src;
    script.defer = true;
    document.head.appendChild(script);
  }
  document.currentScript.remove();
})();`;

// The app's Java bridge (addJavascriptInterface), there before the
// page's own scripts.
const NATIVE_INTERFACE = `
window.NativeInterface = {
  openServerSelection() { window.serverListOpened = true; },
  exitApp() { window.appExited = true; },
};`;

// A stand-in for the app's native shell: no mpv bridge (window.api), so
// the page plays in the WebView itself.
const NATIVE_SHELL = `
window.NativeShell = {
  AppHost: { init() {}, getDefaultLayout: () => "mobile" },
  selectServer() { window.NativeInterface.openServerSelection(); },
  enableFullscreen() { window.appFullscreen = true; },
  disableFullscreen() { window.appFullscreen = false; },
  updateMediaSession(info) { (window.mediaSessionUpdates ||= []).push(info); },
  hideMediaSession() { window.mediaSessionHidden = true; },
};
window.nativeShellLoaded = true;`;

export default async function check({ browser, url, server }) {
  const page = await browser.newPage();
  const seen = { injected: 0, deferred: 0, credentials: [], audio: [], video: [] };
  await page.addInitScript(NATIVE_INTERFACE);
  await page.intercept(async (request) => {
    const address = new URL(request.url);
    const path = address.pathname.toLowerCase();
    if (BUNDLE.test(path) && !address.search.includes("deferred")) {
      seen.injected++;
      return { body: INJECTION, contentType: "text/javascript" };
    }
    if (BUNDLE.test(path)) seen.deferred++;
    if (path.includes("/native/")) return { body: NATIVE_SHELL, contentType: "text/javascript" };
    if (/\/audio\/[^/]+\/(master|main)\.m3u8|\/audio\/[^/]+\/hls1\//.test(path)) seen.audio.push(Date.now());
    if (/\/videos\/[^/]+\/(stream|master\.m3u8|main\.m3u8|hls1\/)/.test(path)) seen.video.push(Date.now());
    if (path.endsWith("sessions/capabilities/full")) {
      const stored = await page.evaluate(() => localStorage.getItem("jellyfin_credentials")).catch(() => null);
      seen.credentials.push(stored);
    }
    return null;
  });

  const started = Date.now();
  await page.goto(`${url}/`);
  await page.waitFor("the bundle the app waits for", () => window.nativeShellLoaded === true);
  const waited = Date.now() - started;
  expect(seen.injected >= 1 && waited < 10000, `the app's bundle within its 10 s (${waited} ms)`);
  await page.waitFor("Select Server on the sign-in page", () => {
    const button = document.querySelector("[data-select-server]");
    return button && !button.hidden;
  });
  await page.click("[data-select-server]");
  await page.waitFor("the app's server list", () => window.serverListOpened === true);

  const signedIn = page.next("Page.loadEventFired");
  await page.evaluate((user, password) => {
    const form = document.querySelector('form[action="web/login"]');
    form.querySelector('[name="username"]').value = user;
    form.querySelector('[name="password"]').value = password;
    form.requestSubmit();
  }, USER, PASSWORD);
  await signedIn;
  const deadline = Date.now() + 15000;
  while (seen.credentials.length === 0 && Date.now() < deadline) await new Promise((resolve) => setTimeout(resolve, 100));
  expect(seen.credentials.length > 0, "the page reports its capabilities");
  const credentials = JSON.parse(seen.credentials.at(-1) || "null");
  const saved = credentials?.Servers?.[0];
  expect(saved?.UserId === server.userId, `jellyfin_credentials names the user (${seen.credentials.at(-1)})`);
  // jellyfin-web's address: the base URL, base path kept, no slash.
  const address = new URL("./", `${url}/`).href.replace(/\/$/, "");
  expect(saved?.ManualAddress === address, `jellyfin_credentials' address is ${address} (${saved?.ManualAddress})`);
  const check = await fetch(`${url}/Users/${saved.UserId}`, { headers: { "X-Emby-Token": saved.AccessToken } });
  expect(check.ok, `jellyfin_credentials' token works (${check.status})`);
  expect(seen.deferred >= 1, "the deferred bundle loaded from the server");
  await page.waitFor("Select Server in the user menu", () =>
    window.nativeShellLoaded && document.querySelector("#user-menu [data-select-server]")?.hidden === false);

  // The app's back button: a page back, then from home the app closes.
  await page.evaluate((id) => {
    const link = document.createElement("a");
    link.href = `web/item/${id}`;
    document.querySelector("main#content").append(link);
    link.click();
  }, server.movie.Id);
  await page.waitFor("the item's page", () => location.pathname.includes("/item/"));
  await page.evaluate(() => window.NavigationHelper.goBack());
  await page.waitFor("back on the home page", () => location.pathname.endsWith("/web/"));
  expect(await page.evaluate(() => window.appExited !== true), "a page back, the app still open");
  await page.evaluate(() => window.NavigationHelper.goBack());
  await page.waitFor("the app closed from the home page", () => window.appExited === true);

  await page.goto(`${url}/web/item/${server.movie.Id}`);
  await page.waitFor("the shell on the item page", () => window.nativeShellLoaded === true);
  await playVideo(page, () => {
    const video = document.querySelector("main video.player");
    return Boolean(video && video.currentTime > 1);
  });

  // The video reports to the app's media notification too (its
  // foreground service keeps a video playing off the screen), and
  // "Audio only" plays on from the same place with the item's sound
  // alone: no more video requests, then the picture again (P37.2).
  const movieId = server.movie.Id.replaceAll("-", "").toLowerCase();
  await page.waitFor("the notification playing the video", (movieId) =>
    (window.mediaSessionUpdates || []).some((info) =>
      String(info.itemId).replaceAll("-", "").toLowerCase() === movieId && !info.isPaused && info.duration > 0), movieId);
  await page.evaluate(() => document.querySelector(".player-frame").dispatchEvent(new PointerEvent("pointermove", { bubbles: true })));
  const before = await page.evaluate(() => document.querySelector("main video.player").currentTime);
  await page.click(".player-frame [data-audio-only]");
  await page.waitFor("the sound alone playing on", (before) => {
    const video = document.querySelector("main video.player");
    return Boolean(document.querySelector(".player-frame.audio-only") && !video.paused && video.currentTime > before + 1);
  }, before);
  expect(seen.audio.length > 0, "the item's audio HLS is asked for");
  const switched = Date.now();
  await sleep(3000);
  expect(!seen.video.some((at) => at > switched), "no video is asked for while the sound alone plays");
  const heard = await page.evaluate(() => document.querySelector("main video.player").currentTime);
  expect(heard >= before, `the sound goes on from the video's place (${before} -> ${heard})`);
  await page.evaluate(() => document.querySelector(".player-frame").dispatchEvent(new PointerEvent("pointermove", { bubbles: true })));
  await page.click(".player-frame [data-audio-only]");
  await page.waitFor("the picture again, from the same place", (heard) => {
    const video = document.querySelector("main video.player");
    return Boolean(!document.querySelector(".player-frame.audio-only") && !video.paused
      && video.currentTime > heard && video.videoWidth > 0);
  }, heard);

  // Leaving the app while the video plays goes on with its sound alone
  // (which Android lets play off the screen); back in the app, a card
  // offers the video again (P37.3).
  const visibility = (state) => page.evaluateWithoutGesture((state) => {
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
    Object.defineProperty(document, "hidden", { configurable: true, get: () => state === "hidden" });
    document.dispatchEvent(new Event("visibilitychange"));
  }, state);
  await visibility("hidden");
  await page.waitFor("the sound alone off the screen", () => {
    const video = document.querySelector("main video.player");
    return Boolean(document.querySelector(".player-frame.audio-only") && !video.paused && video.currentTime > 0);
  });
  expect(await page.evaluate(() => !document.querySelector("[data-back-to-video]")), "no card while off the screen");
  await visibility("visible");
  await page.waitFor("the card offering the video", () => Boolean(document.querySelector("[data-back-to-video]")));
  await page.click("[data-back-to-video]");
  await page.waitFor("the picture again from the card", () => {
    const video = document.querySelector("main video.player");
    return Boolean(!document.querySelector(".player-frame.audio-only") && !document.querySelector("[data-back-to-video]")
      && !video.paused && video.videoWidth > 0);
  });

  // Fullscreen goes through the app (landscape, no system bars); the
  // app's back button leaves the playing video's theatre view, and the
  // app's fullscreen with it.
  await page.evaluate(() => document.querySelector(".player-frame").dispatchEvent(new PointerEvent("pointermove", { bubbles: true })));
  await page.click(".player-frame .osd-fullscreen");
  await page.waitFor("the app's fullscreen", () =>
    window.appFullscreen === true && document.querySelector(".player-frame.theatre.app-fullscreen"));
  await page.evaluate(() => window.NavigationHelper.goBack());
  await page.waitFor("out of the theatre view and the app's fullscreen", () =>
    window.appFullscreen === false && !document.querySelector(".player-frame.theatre"));
  expect(await page.evaluate(() => location.pathname.includes("/item/")), "still on the item's page");

  // Music: the app's media notification (its foreground service, which
  // keeps the page running behind other apps) follows the player through
  // NativeShell.updateMediaSession, and its buttons, calling
  // NavigationHelper.playbackManager, drive the player.
  await page.goto(`${url}/web/item/${server.album.Id}`);
  await page.waitFor("the shell on the album page", () => window.nativeShellLoaded === true);
  await playAlbum(page);
  await page.waitFor("the notification playing the first track", () =>
    (window.mediaSessionUpdates || []).some((info) => !info.isPaused && info.title === "First Song" && info.duration > 0));
  const shown = await page.evaluate(() => window.mediaSessionUpdates.at(-1));
  expect(shown.artist === "Check Artist" && shown.album === "Check Album", `the track's artist and album (${JSON.stringify(shown)})`);
  expect(shown.isLocalPlayer === true && shown.canSeek === true, "a local, seekable player");
  await page.evaluateWithoutGesture(() => window.NavigationHelper.playbackManager.pause());
  await page.waitFor("paused from the notification", () =>
    [...document.querySelectorAll(".music-bar audio")].every((audio) => audio.paused)
    && window.mediaSessionUpdates.at(-1).isPaused === true);
  await page.evaluateWithoutGesture(() => window.NavigationHelper.playbackManager.pause());
  await sleep(500);
  expect(await page.evaluate(() => window.mediaSessionUpdates.at(-1).isPaused === true), "a second pause (headphones unplugged) leaves it paused");
  await page.evaluateWithoutGesture(() => window.NavigationHelper.playbackManager.unpause());
  await page.waitFor("playing again from the notification", () => window.mediaSessionUpdates.at(-1).isPaused === false);
  // Another app takes the audio (a call, voice typing): the WebView
  // pauses the element itself, and the notification resumes it.
  await page.evaluateWithoutGesture(() => {
    for (const audio of document.querySelectorAll(".music-bar audio")) audio.pause();
  });
  await page.waitFor("paused by another app", () => window.mediaSessionUpdates.at(-1).isPaused === true);
  await page.evaluateWithoutGesture(() => window.NavigationHelper.playbackManager.unpause());
  await page.waitFor("playing again after another app's pause", () =>
    window.mediaSessionUpdates.at(-1).isPaused === false
    && [...document.querySelectorAll(".music-bar audio")].some((audio) => !audio.paused));
  await page.evaluateWithoutGesture(() => window.NavigationHelper.playbackManager.nextTrack());
  await page.waitFor("the next track from the notification", () => window.mediaSessionUpdates.at(-1).title === "Second Song");
  await page.evaluateWithoutGesture(() => window.NavigationHelper.playbackManager.pause());
  await page.waitFor("the second track paused from the notification", () => window.mediaSessionUpdates.at(-1).isPaused === true);
  await page.evaluateWithoutGesture(() => window.NavigationHelper.playbackManager.unpause());
  await page.waitFor("the second track playing again from the notification", () =>
    window.mediaSessionUpdates.at(-1).isPaused === false
    && [...document.querySelectorAll(".music-bar audio")].some((audio) => !audio.paused));
  await page.evaluateWithoutGesture(() => window.NavigationHelper.playbackManager.stop());
  await page.waitFor("the notification gone with the player", () =>
    window.mediaSessionHidden === true && document.querySelector(".music-bar[hidden]"));

  const signedOut = page.next("Page.loadEventFired");
  await page.evaluate(() => document.querySelector('form[action="web/logout"]').requestSubmit());
  await signedOut;
  await page.waitFor("the saved sign-in gone", () => localStorage.getItem("jellyfin_credentials") === null);
  page.expectNoErrors();

  // A browser (no app) leaves jellyfin_credentials alone: on a shared
  // origin it is a jellyfin-web's under another base path.
  const browserPage = await browser.newPage();
  const theirs = JSON.stringify({ Servers: [{ ManualAddress: "https://example.org/jellyfin" }] });
  await browserPage.goto(`${url}/web/login`);
  await browserPage.evaluate((saved) => localStorage.setItem("jellyfin_credentials", saved), theirs);
  const reloaded = browserPage.next("Page.loadEventFired");
  await browserPage.evaluate(() => location.reload());
  await reloaded;
  expect(
    (await browserPage.evaluate(() => localStorage.getItem("jellyfin_credentials"))) === theirs,
    "a signed-out page in a browser keeps another client's jellyfin_credentials",
  );
  browserPage.expectNoErrors();
}
