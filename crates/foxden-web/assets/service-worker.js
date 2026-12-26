// The web client's service worker (ADR 0033). VERSION is replaced by the
// server with the assets' versions, so a new release installs a new
// worker. Caches:
// - assets (web/assets/*, content-hashed): cache first, kept until the
//   version changes;
// - the WASM package (web/pkg/<version>/*, the folder named by its
//   content): cache first, kept until the version changes;
// - images (Items/*/Images/* with a tag): cache first, at most 400;
// - pages (navigations below web/): network first; recent ones (at most
//   30) open offline. Signing out empties the page cache, and so does
//   opening the sign-in page (where a revoked or expired token sends the
//   browser): cached pages carry the token their islands call the server
//   with. The sign-in page itself is not kept, nor any page marked
//   `Cache-Control: no-store` (those showing secrets: API keys, sign-in
//   providers' settings).
// Responses go to the page at once; they are stored meanwhile, from a
// copy (`event.waitUntil`).
// Everything else (the API, video) goes straight to the network.
const VERSION = "__VERSION__";
const ASSETS = `assets-${VERSION}`;
const PACKAGE = `package-${VERSION}`;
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
        // `package` held the package of earlier releases, unversioned.
        if ((name === "package" || name.startsWith("package-")) && name !== PACKAGE) await caches.delete(name);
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

// Whether `response` may be stored: a whole answer, not a redirect's
// end, not marked `no-store`.
function storable(response) {
  if (!response.ok || response.redirected || response.status === 206) return false;
  return !/(^|,)\s*no-store\s*(,|$)/i.test(response.headers.get("Cache-Control") || "");
}

// Stores a copy of `response` while the page already reads it.
function store(event, request, response, cacheName, max) {
  if (!storable(response)) return;
  const copy = response.clone();
  event.waitUntil(
    (async () => {
      const cache = await caches.open(cacheName);
      await cache.put(request, copy);
      if (max) await trim(cacheName, max);
    })().catch(() => {}),
  );
}

async function cacheFirst(event, cacheName, max) {
  const request = event.request;
  const cache = await caches.open(cacheName);
  const hit = await cache.match(request);
  if (hit) return hit;
  const response = await fetch(request);
  store(event, request, response, cacheName, max);
  return response;
}

async function networkFirst(event, cacheName, max) {
  const request = event.request;
  try {
    const response = await fetch(request);
    store(event, request, response, cacheName, max);
    return response;
  } catch (error) {
    const hit = await (await caches.open(cacheName)).match(request);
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
    event.respondWith(cacheFirst(event, ASSETS));
  } else if (url.pathname.startsWith(`${web}pkg/`)) {
    event.respondWith(cacheFirst(event, PACKAGE));
  } else if (/\/Items\/[^/]+\/Images\//.test(url.pathname) && url.searchParams.has("tag")) {
    event.respondWith(cacheFirst(event, IMAGES, MAX_IMAGES));
  } else if (url.pathname.startsWith(web) && (request.mode === "navigate" || request.headers.has("X-JF-Navigation"))) {
    event.respondWith(networkFirst(event, PAGES, MAX_PAGES));
  }
});
