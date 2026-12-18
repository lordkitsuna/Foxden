// The web client's service worker (ADR 0033). VERSION is replaced by the
// server with the assets' versions, so a new release installs a new
// worker. Caches:
// - assets (web/assets/*, content-hashed): cache first, kept until the
//   version changes;
// - the WASM package (web/pkg/*): network first, the cached copy offline;
// - images (Items/*/Images/* with a tag): cache first, at most 400;
// - pages (navigations below web/): network first; recent ones (at most
//   30) open offline. Signing out empties the page cache, and so does
//   opening the sign-in page (where a revoked or expired token sends the
//   browser): cached pages carry the token their islands call the server
//   with. The sign-in page itself is not kept.
// Everything else (the API, video) goes straight to the network.
const VERSION = "__VERSION__";
const ASSETS = `assets-${VERSION}`;
const PACKAGE = "package";
const IMAGES = "images";
const PAGES = "pages";
const MAX_IMAGES = 400;
const MAX_PAGES = 30;
const scope = new URL(self.registration.scope);
const web = new URL("web/", scope).pathname;

self.addEventListener("install", () => self.skipWaiting());

self.addEventListener("activate", (event) => {
  event.waitUntil(
    (async () => {
      for (const name of await caches.keys()) {
        if (name.startsWith("assets-") && name !== ASSETS) await caches.delete(name);
      }
      await self.clients.claim();
    })(),
  );
});

async function trim(cacheName, max) {
  const cache = await caches.open(cacheName);
  const keys = await cache.keys();
  for (const key of keys.slice(0, Math.max(0, keys.length - max))) await cache.delete(key);
}

async function cacheFirst(request, cacheName, max) {
  const cache = await caches.open(cacheName);
  const hit = await cache.match(request);
  if (hit) return hit;
  const response = await fetch(request);
  if (response.ok) {
    await cache.put(request, response.clone());
    if (max) await trim(cacheName, max);
  }
  return response;
}

async function networkFirst(request, cacheName, max) {
  const cache = await caches.open(cacheName);
  try {
    const response = await fetch(request);
    if (response.ok && !response.redirected) {
      await cache.put(request, response.clone());
      if (max) await trim(cacheName, max);
    }
    return response;
  } catch (error) {
    const hit = await cache.match(request);
    if (hit) return hit;
    throw error;
  }
}

self.addEventListener("fetch", (event) => {
  const request = event.request;
  const url = new URL(request.url);
  if (url.origin !== location.origin) return;
  if (request.method === "POST" && url.pathname === `${web}logout`) {
    event.waitUntil(caches.delete(PAGES));
    return;
  }
  if (request.method !== "GET") return;
  if (url.pathname.startsWith(`${web}login`)) {
    event.waitUntil(caches.delete(PAGES));
    return;
  }
  // The Android app's bridge (main.*.bundle.js) goes to the network every
  // time: the app answers that request itself (assets/main.bundle.js).
  if (url.pathname.endsWith(".bundle.js")) return;
  if (url.pathname.startsWith(`${web}assets/`)) {
    event.respondWith(cacheFirst(request, ASSETS));
  } else if (url.pathname.startsWith(`${web}pkg/`)) {
    event.respondWith(networkFirst(request, PACKAGE));
  } else if (/\/Items\/[^/]+\/Images\//.test(url.pathname) && url.searchParams.has("tag")) {
    event.respondWith(cacheFirst(request, IMAGES, MAX_IMAGES));
  } else if (url.pathname.startsWith(web) && (request.mode === "navigate" || request.headers.has("X-JF-Navigation"))) {
    event.respondWith(networkFirst(request, PAGES, MAX_PAGES));
  }
});
