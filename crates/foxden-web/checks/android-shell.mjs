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
// shell present and signs out.
import { expect } from "./expect.mjs";
import { PASSWORD, USER, playVideo } from "./setup.mjs";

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

// A stand-in for the app's native shell: no mpv bridge (window.api), so
// the page plays in the WebView itself.
const NATIVE_SHELL = `window.NativeShell = { AppHost: { init() {}, getDefaultLayout: () => "mobile" } }; window.nativeShellLoaded = true;`;

export default async function check({ browser, url, server }) {
  const page = await browser.newPage();
  const seen = { injected: 0, deferred: 0, credentials: [] };
  await page.intercept(async (request) => {
    const address = new URL(request.url);
    const path = address.pathname.toLowerCase();
    if (BUNDLE.test(path) && !address.search.includes("deferred")) {
      seen.injected++;
      return { body: INJECTION, contentType: "text/javascript" };
    }
    if (BUNDLE.test(path)) seen.deferred++;
    if (path.includes("/native/")) return { body: NATIVE_SHELL, contentType: "text/javascript" };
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
  const check = await fetch(`${url}/Users/${saved.UserId}`, { headers: { "X-Emby-Token": saved.AccessToken } });
  expect(check.ok, `jellyfin_credentials' token works (${check.status})`);
  expect(seen.deferred >= 1, "the deferred bundle loaded from the server");

  await page.goto(`${url}/web/item/${server.movie.Id}`);
  await page.waitFor("the shell on the item page", () => window.nativeShellLoaded === true);
  await playVideo(page, () => {
    const video = document.querySelector("main video.player");
    return Boolean(video && video.currentTime > 1);
  });

  const signedOut = page.next("Page.loadEventFired");
  await page.evaluate(() => document.querySelector('form[action="web/logout"]').requestSubmit());
  await signedOut;
  await page.waitFor("the saved sign-in gone", () => localStorage.getItem("jellyfin_credentials") === null);
  page.expectNoErrors();
}
