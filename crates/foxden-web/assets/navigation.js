// Page navigation without reloading the shell (ADR 0033): links and
// forms below web/ fetch the next page and swap its <main> in, keeping
// the top bar, the drawer and the music bar (POST forms marked
// `data-reload`, which sign in or out or change the shell, load normally). A
// playing video stays only through a refresh of its own page (a mark
// sent in place); leaving the page stops it, its place saved. Islands
// in the new content are hydrated. A signed-in page keeps
// the server's WebSocket open (<body data-socket>); a page that asks for
// it (`data-live-refresh`, the home page) is refreshed in place when the
// server reports a change of the user's data. Also registers the service
// worker. Everything degrades to plain links without it.
(() => {
  // Controls that need this script show once it runs.
  document.documentElement.dataset.script = "";
  const base = new URL(document.baseURI);
  const webRoot = new URL("web/", base);
  let navigation = 0;

  const inClient = (url) =>
    url.origin === location.origin &&
    url.pathname.startsWith(webRoot.pathname) &&
    !url.pathname.startsWith(new URL("web/pkg/", base).pathname) &&
    !url.pathname.startsWith(new URL("web/assets/", base).pathname);

  const move = (parent, node, before = null) =>
    parent.moveBefore ? parent.moveBefore(node, before) : parent.insertBefore(node, before);

  // The island holding a playing (or paused mid-way) player in `root`.
  const activePlayer = (root) => {
    for (const video of root.querySelectorAll("leptos-island video[data-href]")) {
      if (video.currentTime > 0 && !video.ended) return video.closest("leptos-island");
    }
    return null;
  };

  const touchOnly = matchMedia("(hover: none) and (pointer: coarse)");

  // The island in `root` playing the video `href`.
  const islandOf = (root, href) =>
    [...root.querySelectorAll("leptos-island")].find((island) => island.querySelector("video")?.dataset.href === href);

  // The playing video before `next` replaces `main`. Through a refresh
  // of its own page (a played or favourite mark sent in place) it waits
  // in the shell's hidden slot, to take the new page's player's place:
  // a media element taken out of the page pauses. Any other page stops
  // it: the player pauses, reports where it stopped (the resume point),
  // stops fetching and goes with the page. So does a player that has
  // not shown a frame yet (still loading, or failing to), which would
  // otherwise stay "playing" on the dashboard.
  function holdOrStop(main, next) {
    const island = activePlayer(main);
    const slot = document.getElementById("player-hold");
    if (island && slot && islandOf(next, island.querySelector("video").dataset.href)) {
      move(slot, island);
    } else if (main.querySelector("leptos-island video[data-href]")) {
      window.dispatchEvent(new Event("foxden-leave"));
    }
  }

  // The held player back in the new page, in place of its fresh copy.
  function unhold(main) {
    const held = document.querySelector("#player-hold leptos-island");
    if (!held) return;
    const fresh = islandOf(main, held.querySelector("video").dataset.href);
    if (fresh) {
      move(fresh.parentNode, held, fresh);
      fresh.remove();
    } else {
      held.remove();
    }
  }

  // The server's WebSocket, open while a signed-in page is shown (the
  // `data-socket` of <body>, which page swaps keep): it keeps the session
  // online, as jellyfin-web's does. A live page (`data-live-refresh`,
  // the home page) is refreshed when the user's data changes. A closed
  // socket is reopened, waiting longer after each failure.
  let socket = null;
  let keepAlive = null;
  let refresh = null;
  let reopen = null;
  let reopenDelay = 1000;
  const isLive = () => document.querySelector("main#content [data-live-refresh]");
  // A live page shown again from the server, two seconds after the last
  // change reported (a scan reports many).
  function refreshSoon() {
    if (!isLive()) return;
    clearTimeout(refresh);
    refresh = setTimeout(() => {
      if (!document.hidden && isLive()) refreshLive();
    }, 2000);
  }
  // Fetches the live page and changes only what differs: rebuilding every
  // card made the page blink (covers drawn again) after each change of
  // the user's data, which a track change makes, mostly for nothing the
  // page shows.
  async function refreshLive() {
    const current = navigation;
    let response;
    try {
      response = await fetch(location.href, { headers: { "X-JF-Navigation": "1" } });
    } catch {
      return;
    }
    const type = response.headers.get("content-type") || "";
    if (!response.ok || !type.startsWith("text/html")) return;
    const html = await response.text();
    // Navigated meanwhile: the new page is fresh already.
    if (current !== navigation || !isLive()) return;
    const page = new DOMParser().parseFromString(html, "text/html");
    const next = page.querySelector("main#content");
    const main = document.querySelector("main#content");
    if (!next || !main) return;
    const replaced = [];
    patch(main, next, replaced);
    hydrate(replaced);
  }
  // Makes `old` match `fresh`: the same element (tag and attributes)
  // with as many child nodes is kept and its children patched; anything
  // else is replaced (into `replaced`).
  function patch(old, fresh, replaced) {
    if (old.isEqualNode(fresh)) return;
    const sameElement =
      old.nodeType === Node.ELEMENT_NODE &&
      fresh.nodeType === Node.ELEMENT_NODE &&
      old.tagName === fresh.tagName &&
      old.childNodes.length === fresh.childNodes.length &&
      !old.matches("leptos-island") &&
      sameAttributes(old, fresh);
    if (!sameElement) {
      const adopted = document.importNode(fresh, true);
      old.replaceWith(adopted);
      if (adopted.nodeType === Node.ELEMENT_NODE) replaced.push(adopted);
      return;
    }
    const oldChildren = [...old.childNodes];
    const freshChildren = [...fresh.childNodes];
    for (let index = 0; index < oldChildren.length; index++) patch(oldChildren[index], freshChildren[index], replaced);
  }
  function sameAttributes(old, fresh) {
    const names = old.getAttributeNames();
    if (names.length !== fresh.getAttributeNames().length) return false;
    return names.every((name) => old.getAttribute(name) === fresh.getAttribute(name));
  }
  function live() {
    const wanted = document.body.dataset.socket;
    if (!wanted || socket) return;
    const address = new URL(wanted, document.baseURI);
    address.protocol = address.protocol === "https:" ? "wss:" : "ws:";
    clearTimeout(reopen);
    socket = new WebSocket(address.href);
    socket.addEventListener("open", () => {
      reopenDelay = 1000;
      reportCapabilities(address.searchParams.get("api_key"));
    });
    socket.addEventListener("message", (event) => {
      let message;
      try {
        message = JSON.parse(event.data);
      } catch {
        return;
      }
      if (remote(message, event.data)) return;
      if (message.MessageType === "ForceKeepAlive") {
        clearInterval(keepAlive);
        const seconds = Number(message.Data) || 60;
        keepAlive = setInterval(() => socket?.send('{"MessageType":"KeepAlive"}'), seconds * 500);
      } else if (message.MessageType === "UserDataChanged" || message.MessageType === "LibraryChanged") {
        refreshSoon();
      } else if (message.MessageType === "RefreshProgress") {
        // A library scan's share (administrators): its bar moves; a scan
        // starting or ending changes what the live page shows.
        const id = String(message.Data?.ItemId || "").replaceAll("-", "").toLowerCase();
        const progress = Number(message.Data?.Progress);
        const bar = id && document.querySelector(`main#content [data-scan-item="${id}"]`);
        if (bar && progress < 100) bar.value = progress;
        else if (progress > 0) refreshSoon();
      }
    });
    socket.addEventListener("close", () => {
      clearInterval(keepAlive);
      socket = null;
      reopen = setTimeout(live, reopenDelay);
      reopenDelay = Math.min(reopenDelay * 2, 60000);
    });
  }

  // Remote control (P23.7a): a user's browser (<body data-remote>) tells
  // the server, each time its socket opens (the server forgets on a
  // restart), that other clients may control it, as jellyfin-web does
  // (only the commands followed here). Their messages come over this
  // socket or the SyncPlay bar's (`foxden-socket-message`). Navigation and
  // messages are handled here; player commands go to the playing video,
  // else to the music player (`remote_command`); a `Play` opens a video's
  // page to play, or leaves tracks for the music player, which a page
  // brings first when there is none.
  const capabilities = {
    PlayableMediaTypes: ["Audio", "Video"],
    SupportedCommands: [
      "GoHome", "GoToSettings", "GoToSearch", "DisplayContent", "DisplayMessage",
      "VolumeUp", "VolumeDown", "Mute", "Unmute", "ToggleMute", "SetVolume",
      "SetAudioStreamIndex", "SetSubtitleStreamIndex", "SetRepeatMode", "SetShuffleQueue",
    ],
    SupportsMediaControl: true,
    SupportsPersistentIdentifier: false,
  };
  let apiKey = null;
  function reportCapabilities(key) {
    if (document.body.dataset.remote === undefined || !key) return;
    apiKey = key;
    rememberCredentials(key);
    api("Sessions/Capabilities/Full", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(capabilities),
    }).catch(() => {});
  }
  // jellyfin-web's saved sign-in, which the Jellyfin Android app reads
  // when the page reports its capabilities (assets/main.bundle.js): the
  // signed-in user and token, gone again once signed out. Only inside the
  // app (its `NativeInterface`, added before the page's scripts run): a
  // browser keeps its sign-in in the cookie, out of scripts' reach, and
  // its `jellyfin_credentials` may be a jellyfin-web's on the same origin
  // (another base path), never to be written or removed here.
  const CREDENTIALS = "jellyfin_credentials";
  const inApp = window.NativeInterface !== undefined;
  function rememberCredentials(key) {
    if (!inApp) return;
    const userId = document.querySelector("main#content")?.dataset.user;
    if (!userId) return;
    // jellyfin-web's server address: the base URL without its slash,
    // base path included (`https://host/foxden`).
    const address = base.href.replace(/\/$/, "");
    const server = { UserId: userId, AccessToken: key, ManualAddress: address, DateLastAccessed: Date.now() };
    try {
      localStorage.setItem(CREDENTIALS, JSON.stringify({ Servers: [server] }));
    } catch {
      // Storage refused (private mode): nothing for the app to read.
    }
  }
  if (inApp && document.body.dataset.socket === undefined) {
    try {
      localStorage.removeItem(CREDENTIALS);
    } catch {
      // As above.
    }
  }
  // A call to the API with the socket's token, in a header (as the
  // screensaver's): a token in the address ends up in logs and history.
  const api = (path, init = {}) =>
    fetch(new URL(path, base), { ...init, headers: { ...init.headers, "X-Emby-Token": apiKey || "" } });
  const plainId = (id) => String(id || "").replaceAll("-", "").toLowerCase();
  const tell = (name, message) =>
    window.dispatchEvent(new CustomEvent(name, { detail: JSON.stringify(message) }));
  // Who follows a player command: a video playing or filling the window,
  // else the music player while it shows, else a video paused midway.
  function playerFor() {
    const video = activePlayer(document)?.querySelector("video");
    if ((video && !video.paused) || document.querySelector(".player-frame.theatre")) return "foxden-remote-video";
    if (document.querySelector("#music-bar .music-bar:not([hidden])")) return "foxden-remote-music";
    return video ? "foxden-remote-video" : "foxden-remote-music";
  }
  // Whether `message` was another client's (and is handled).
  function remote(message, text) {
    if (document.body.dataset.remote === undefined) return false;
    const data = message.Data || {};
    const args = data.Arguments || {};
    switch (message.MessageType) {
      case "Play":
        play(data);
        return true;
      case "GeneralCommand":
        if (data.Name === "GoHome") go(webRoot.href);
        else if (data.Name === "GoToSettings") go(new URL("web/settings/profile", base).href);
        else if (data.Name === "GoToSearch") go(new URL("web/search", base).href);
        else if (data.Name === "DisplayContent" && args.ItemId) go(new URL(`web/item/${plainId(args.ItemId)}`, base).href);
        else if (data.Name === "DisplayMessage") show(args.Header, args.Text, Number(args.TimeoutMs));
        else break;
        return true;
      case "Playstate":
        break;
      default:
        return false;
    }
    window.dispatchEvent(new CustomEvent(playerFor(), { detail: text }));
    return true;
  }
  async function play(data) {
    const ids = data.ItemIds || [];
    const id = plainId(ids[data.StartIndex || 0] ?? ids[0]);
    if (!id || !apiKey) return;
    let item;
    try {
      const answer = await api(`Items?Ids=${id}`);
      item = (await answer.json()).Items?.[0];
    } catch {
      return;
    }
    if (item?.MediaType === "Audio") {
      sessionStorage.setItem("foxden-remote-play", JSON.stringify(data));
      if (document.querySelector("#music-bar leptos-island")) window.dispatchEvent(new Event("foxden-remote-play"));
      else {
        // The music player comes with pages while the browser keeps a
        // queue (`music_queue::MUSIC_COOKIE`): this page again, with it.
        document.cookie = `foxden-music=1; Path=${webRoot.pathname.replace(/\/$/, "")}; Max-Age=31536000; SameSite=Lax`;
        go(location.href, { replace: true, keepScroll: true });
      }
    } else if (item && (!data.PlayCommand || data.PlayCommand === "PlayNow")) {
      // Whatever plays stops first.
      tell("foxden-remote-video", { MessageType: "Playstate", Data: { Command: "Stop" } });
      tell("foxden-remote-music", { MessageType: "Playstate", Data: { Command: "Pause" } });
      const seconds = Math.max(0, Number(data.StartPositionTicks) || 0) / 1e7;
      go(new URL(`web/item/${id}`, base).href, { autoplay: String(seconds) });
    }
  }
  // A message from another client: until clicked, or for `timeout` ms.
  function show(header, text, timeout) {
    const box = document.createElement("div");
    box.className = "remote-message";
    box.setAttribute("role", "status");
    if (header) {
      const title = document.createElement("strong");
      title.textContent = header;
      box.append(title);
    }
    const body = document.createElement("p");
    body.textContent = text || "";
    box.append(body);
    box.addEventListener("click", () => box.remove());
    document.body.append(box);
    if (timeout > 0) setTimeout(() => box.remove(), timeout);
  }
  window.addEventListener("foxden-socket-message", (event) => {
    try {
      remote(JSON.parse(event.detail), event.detail);
    } catch {
      // Not JSON: nothing to do.
    }
  });

  // Islands in content swapped in are hydrated as Leptos's island loader
  // (`island_script.js`) does on a page's load: in document order, an
  // island inside another's children taking that one's context first
  // (`$$on_hydrate`). Through that loader's `__hydrateIsland` when this
  // page brought it; else (the first page had no islands) this script
  // loads the package itself, from the addresses this page names
  // (<body data-package-js, data-package-wasm>): no script text is ever
  // taken from a fetched page.
  const leptosLoads = Boolean(document.querySelector("head link[rel=modulepreload]"));
  let islandModule = null;
  function islandStarter() {
    if (window.__hydrateIsland) return Promise.resolve(window.__hydrateIsland);
    if (leptosLoads) {
      // This page's loader has not imported the package yet (it waits
      // for the browser to be idle); given up after ten seconds.
      return new Promise((resolve, reject) => {
        let tries = 0;
        const wait = setInterval(() => {
          tries += 1;
          if (!window.__hydrateIsland && tries < 200) return;
          clearInterval(wait);
          if (window.__hydrateIsland) resolve(window.__hydrateIsland);
          else reject(new Error("the island loader did not start"));
        }, 50);
      });
    }
    if (!islandModule) {
      const { packageJs, packageWasm } = document.body.dataset;
      if (!packageJs || !packageWasm) return Promise.reject(new Error("no package"));
      islandModule = import(new URL(packageJs, base).href).then(async (mod) => {
        await mod.default({ module_or_path: new URL(packageWasm, base).href });
        mod.hydrate();
        const start = (island, id) => {
          const run = mod[id];
          if (run) return run(island);
          console.warn(`Could not find WASM function for the island ${id}.`);
          return undefined;
        };
        window.__hydrateIsland = start;
        return start;
      });
      // A failed load is tried again with the next page.
      islandModule.catch(() => {
        islandModule = null;
      });
    }
    return islandModule;
  }
  async function hydrateTree(node, start, hooks) {
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    const tag = node.localName;
    if (tag === "leptos-island") {
      // Hydrated already (a player held through a refresh of its page).
      if (node.$$hydrated) return;
      node.$$hydrated = true;
      hooks.at(-1)?.();
      await start(node, node.dataset.component);
    }
    const children = tag === "leptos-children";
    if (children) hooks.push(node.$$on_hydrate);
    for (const child of node.children) await hydrateTree(child, start, hooks);
    if (children) hooks.pop();
  }
  async function hydrate(roots) {
    const fresh = (island) => !island.$$hydrated;
    const pending = roots.some(
      (root) => (root.matches("leptos-island") && fresh(root)) || [...root.querySelectorAll("leptos-island")].some(fresh),
    );
    if (!pending) return;
    let start;
    try {
      start = await islandStarter();
    } catch {
      return;
    }
    for (const root of roots) await hydrateTree(root, start, []);
  }

  // Theme songs and videos (P23.8h), when the page's marker names some:
  // songs play on one element outside the page, kept while pages of the
  // same owner follow; a video plays behind the hero. Nothing starts
  // while other media plays, and other media starting stops them.
  const theme = { owner: null, element: null };
  const isTheme = (media) => media.hasAttribute("data-theme");
  function stopTheme() {
    if (theme.element) {
      theme.element.pause();
      theme.element.remove();
    }
    theme.owner = null;
    theme.element = null;
  }
  function themeMedia() {
    const marker = document.querySelector("main#content [data-theme-media]");
    const video = marker?.dataset.themeMedia === "video";
    if (marker && !video && theme.element?.isConnected && marker.dataset.themeOwner === theme.owner) return;
    stopTheme();
    if (!marker) return;
    const busy = [...document.querySelectorAll("audio, video")].some((media) => !isTheme(media) && !media.paused);
    let sources = [];
    try {
      sources = JSON.parse(marker.dataset.themeSources);
    } catch {}
    const hero = document.querySelector("main#content .hero");
    if (busy || !sources.length || (video && !hero)) return;
    const element = document.createElement(video ? "video" : "audio");
    element.dataset.theme = "";
    element.playsInline = true;
    if (video) element.className = "theme-video";
    let index = 0;
    const play = () => {
      element.src = new URL(sources[index], base).href;
      element.play().catch(() => {
        // Not allowed to play aloud yet: a video plays muted.
        if (!video) return;
        element.muted = true;
        element.play().catch(() => {});
      });
    };
    // The songs in turn, once; videos over again.
    element.addEventListener("ended", () => {
      index += 1;
      if (index < sources.length || video) {
        index %= sources.length;
        play();
      } else stopTheme();
    });
    if (video) hero.prepend(element);
    else document.body.append(element);
    theme.owner = marker.dataset.themeOwner;
    theme.element = element;
    play();
  }
  // One player at a time: media starting stops the theme media and pauses
  // whatever else plays (the music bar for a video, a video for music or
  // another video). The players follow their
  // elements' pause events, so their controls, progress reports and saved
  // queue keep up. The music bar's two elements crossfade together.
  const isMusic = (element) => Boolean(element.closest(".music-bar"));
  document.addEventListener(
    "play",
    (event) => {
      const started = event.target;
      if (!(started instanceof HTMLMediaElement) || isTheme(started)) return;
      if (theme.element) stopTheme();
      for (const other of document.querySelectorAll("audio, video")) {
        if (other === started || other.paused || isTheme(other)) continue;
        if (isMusic(other) && isMusic(started)) continue;
        other.pause();
      }
    },
    true,
  );

  // Custom CSS (P23.8k), as jellyfin-web's: the server's (the head's
  // style element, its text swapped in with each page) unless this
  // browser turned it off, then this browser's own (an adopted sheet,
  // after the page's).
  const ownCss = "adoptedStyleSheets" in document ? new CSSStyleSheet() : null;
  if (ownCss) document.adoptedStyleSheets = [...document.adoptedStyleSheets, ownCss];
  function customCss(page) {
    const server = document.querySelector("style[data-branding]");
    const fresh = page?.querySelector("style[data-branding]");
    if (server && fresh && server.textContent !== fresh.textContent) server.textContent = fresh.textContent;
    const user = document.querySelector("main#content")?.dataset.user;
    const setting = (name) => (user ? localStorage.getItem(`${user}-${name}`) : null);
    if (server?.sheet) server.sheet.disabled = setting("disableCustomCss") === "true";
    if (ownCss) ownCss.replaceSync(setting("customCss") || "");
  }
  customCss(null);
  // The display settings page stores them on change (LocalSettings).
  document.addEventListener("change", (event) => {
    if (/-(customCss|disableCustomCss)$/.test(event.target.dataset?.key || "")) customCss(null);
  });

  // The screensaver (P23.8i), as jellyfin-web's manager: after the idle
  // time chosen in this browser (none by default), unless a video other
  // than a theme plays; any input hides it. The backdrop one shows random
  // backdrops of movies, shows and artists with their names; the logo
  // one, ours drifting on black.
  const saverSetting = (name) => {
    const user = document.querySelector("main#content")?.dataset.user;
    return user ? localStorage.getItem(`${user}-${name}`) : null;
  };
  let lastInput = Date.now();
  let saver = null;
  function hideSaver() {
    if (!saver) return;
    clearInterval(saver.timer);
    saver.element.remove();
    saver = null;
  }
  for (const type of ["mousemove", "mousedown", "keydown", "touchstart", "wheel"]) {
    window.addEventListener(
      type,
      () => {
        lastInput = Date.now();
        hideSaver();
      },
      { capture: true, passive: true },
    );
  }
  // A video stopping counts as activity (jellyfin-web's `playbackstop`).
  for (const type of ["pause", "ended"]) {
    document.addEventListener(
      type,
      (event) => {
        if (event.target instanceof HTMLVideoElement) lastInput = Date.now();
      },
      true,
    );
  }
  async function showSaver(kind) {
    const element = document.createElement("div");
    element.className = `screensaver ${kind === "logoscreensaver" ? "logo-saver" : "backdrop-saver"}`;
    element.setAttribute("aria-hidden", "true");
    document.body.append(element);
    saver = { element, timer: null };
    if (kind === "logoscreensaver") {
      const logo = document.createElement("img");
      logo.alt = "";
      logo.src = document.querySelector(".brand img")?.src || "";
      element.append(logo);
      return;
    }
    const token = new URL(document.body.dataset.socket || "", base).searchParams.get("api_key");
    const query =
      "Items?ImageTypes=Backdrop&EnableImageTypes=Backdrop&IncludeItemTypes=Movie,Series,MusicArtist" +
      "&SortBy=Random&Recursive=true&ImageTypeLimit=1&Limit=200";
    let items = [];
    try {
      const response = await fetch(new URL(query, base), { headers: { "X-Emby-Token": token || "" } });
      if (response.ok) items = (await response.json()).Items || [];
    } catch {}
    if (saver?.element !== element) return;
    const width = Math.round(screen.width * (window.devicePixelRatio || 1));
    const slides = items
      .filter((item) => item.BackdropImageTags?.length > 0)
      .map((item) => ({
        src: new URL(`Items/${item.Id}/Images/Backdrop/0?tag=${item.BackdropImageTags[0]}&quality=90&maxWidth=${width}`, base).href,
        title: item.Name || "",
      }));
    if (!slides.length) {
      hideSaver();
      return;
    }
    const caption = document.createElement("p");
    caption.className = "caption";
    element.append(caption);
    let index = 0;
    const next = () => {
      const slide = slides[index % slides.length];
      index += 1;
      const picture = document.createElement("img");
      picture.alt = "";
      picture.addEventListener("load", () => {
        for (const old of element.querySelectorAll("img.current")) {
          old.classList.remove("current");
          setTimeout(() => old.remove(), 1500);
        }
        picture.classList.add("current");
        caption.textContent = slide.title;
      });
      picture.addEventListener("error", () => picture.remove());
      picture.src = slide.src;
      element.insertBefore(picture, caption);
    };
    next();
    const seconds = parseInt(saverSetting("backdropScreensaverInterval"), 10) || 5;
    saver.timer = setInterval(next, seconds * 1000);
  }
  setInterval(() => {
    if (saver || document.hidden) return;
    const kind = saverSetting("screensaver");
    if (kind !== "backdropscreensaver" && kind !== "logoscreensaver") return;
    const idle = (parseInt(saverSetting("screensaverTime"), 10) || 180) * 1000;
    if (Date.now() - lastInput < idle) return;
    if ([...document.querySelectorAll("video")].some((video) => !video.paused && !isTheme(video))) return;
    showSaver(kind);
  }, 5000);

  // The page being fetched, stopped when another navigation starts
  // (typing in the search field starts one at each pause). Only a GET: a
  // form sent may be midway through what it asks of the server.
  let fetching = null;
  async function go(url, options = {}) {
    const current = ++navigation;
    options = { ...options };
    fetching?.abort();
    const controller = !options.method || options.method.toUpperCase() === "GET" ? new AbortController() : null;
    fetching = controller;
    const headers = { "X-JF-Navigation": "1", ...options.headers };
    let response;
    try {
      response = await fetch(url, { method: options.method, body: options.body, headers, signal: controller?.signal });
    } catch {
      if (controller?.signal.aborted) return;
      // Unreachable: let the browser try itself (a form posts natively).
      if (options.form) options.form.submit();
      else location.href = url;
      return;
    }
    // A form answered with the page it was sent from (saved settings)
    // replaces it where it stands; another page (a new user's) follows.
    if (options.stayOnSamePage && response.url === location.href) {
      options.replace = true;
      options.keepScroll = true;
    }
    const type = response.headers.get("content-type") || "";
    if (!type.startsWith("text/html") || !inClient(new URL(response.url))) {
      location.href = response.url;
      return;
    }
    let html;
    try {
      html = await response.text();
    } catch {
      if (!controller?.signal.aborted) location.href = response.url;
      return;
    }
    if (current !== navigation) return;
    const page = new DOMParser().parseFromString(html, "text/html");
    const next = page.querySelector("main#content");
    const main = document.querySelector("main#content");
    if (!next || !main) {
      location.href = response.url;
      return;
    }
    const swap = () => {
      // A desktop app's mpv stops (nothing could show it while browsing).
      window.dispatchEvent(new Event("foxden-navigate"));
      holdOrStop(main, next);
      // `true` from a link; the seconds to start at from another client.
      if (options.autoplay) next.dataset.autoplay = options.autoplay === true ? "" : options.autoplay;
      main.replaceWith(next);
      unhold(next);
      // Media parsed into the detached document refused to load there
      // ("URL safety check"); load it again in this one.
      for (const video of next.querySelectorAll("video")) if (video.error) video.load();
      document.title = page.title;
      // The shell's plain parts: the drawer, the user's picture and menu.
      for (const nav of ["#drawer", "#user-menu", "header button.avatar"]) {
        const fresh = page.querySelector(nav);
        const old = document.querySelector(nav);
        if (fresh && old) old.innerHTML = fresh.innerHTML;
      }
      if (document.querySelector("#drawer:popover-open")) document.querySelector("#drawer").hidePopover();
      // The music player stays (ADR 0035); a page that brings one when
      // there is none yet gives its slot.
      const bar = document.querySelector("#music-bar");
      const freshBar = page.querySelector("#music-bar");
      const roots = [next];
      if (bar && freshBar && !bar.querySelector("leptos-island") && freshBar.querySelector("leptos-island")) {
        bar.replaceWith(freshBar);
        roots.push(freshBar);
      }
      hydrate(roots);
      live();
      themeMedia();
      customCss(page);
      showSelectServer();
      const field = next.querySelector("input[autofocus]");
      if (field) {
        field.focus();
        field.setSelectionRange(field.value.length, field.value.length);
      }
    };
    // A refresh of the same page (a mark, live data, history) swaps at once:
    // a transition would swallow clicks while it runs.
    if (document.startViewTransition && !options.keepScroll) await document.startViewTransition(swap).updateCallbackDone;
    else swap();
    if (options.replace) history.replaceState(null, "", response.url);
    else history.pushState(null, "", response.url);
    if (!options.keepScroll) window.scrollTo(0, 0);
    return response.ok;
  }

  document.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const link = event.target.closest("a[href]");
    if (link?.hasAttribute("download")) link.closest(".menu:popover-open")?.hidePopover();
    if (!link || link.target || link.hasAttribute("download")) return;
    // A play button starts the page's player (without script it jumps
    // there): resuming, or from the beginning.
    const over = link.hasAttribute("data-play-over");
    const video = (over || link.hasAttribute("data-play")) && document.querySelector("#player video");
    if (video) {
      event.preventDefault();
      const start = document.querySelector(over ? "#player [data-start-over]" : "#player [data-start]");
      if (start) start.click();
      else {
        // Already started: back to the theatre view.
        video.closest(".player-frame")?.classList.add("theatre");
        video.play().catch(() => {});
      }
      return;
    }
    const url = new URL(link.href, document.baseURI);
    if (!inClient(url) || (url.hash && url.pathname === location.pathname)) return;
    event.preventDefault();
    // `data-autoplay` (the player's next episode; a scene, with the
    // seconds to start at): the new page's player starts once hydrated.
    go(url.href, { autoplay: link.getAttribute("data-autoplay") || link.hasAttribute("data-autoplay") });
  });

  // GET forms navigate; POST forms marked `data-in-place` (an item's
  // played and favourite marks) are sent and the page they return to
  // replaces this one where it stands, those marked `data-part` replace
  // one element of it. Other POST forms are sent too, so the music
  // plays on: the page they return to replaces this one when it is the
  // same (saved settings), else it is navigated to (a new user's page).
  // Those marked `data-reload` (signing in or out, SyncPlay, a restore)
  // load normally.
  // A submit button's own `formmethod` and `formaction` win (a GET form
  // whose last button posts).
  document.addEventListener("submit", (event) => {
    const form = event.target;
    if (event.defaultPrevented) return;
    const submitter = event.submitter;
    const action = submitter?.hasAttribute("formaction") ? submitter.formAction : form.action;
    const method = (submitter?.getAttribute("formmethod") || form.method).toLowerCase();
    const url = new URL(action, document.baseURI);
    if (!inClient(url)) return;
    const fields = new FormData(form, submitter);
    const data = new URLSearchParams(fields);
    if (method === "get") {
      event.preventDefault();
      // Enter in the search field: all results, no live search after.
      if (form.hasAttribute("data-live-search")) clearTimeout(searchTimer);
      // A menu in the shell (a card's) stays while the page is swapped.
      form.closest(":popover-open")?.hidePopover();
      url.search = data.toString();
      go(url.href);
    } else if (form.hasAttribute("data-in-place") || form.dataset.part) {
      event.preventDefault();
      // A menu in the shell (a card's) stays while the page is swapped.
      form.closest(":popover-open")?.hidePopover();
      // A form making something to share (a guest link) copies the new
      // address the returned page lists.
      const known = new Set([...document.querySelectorAll("[data-copy]")].map((button) => button.dataset.copy));
      const saving = savedButton(form, submitter);
      const sent = form.dataset.part
        ? part(url.href, data, form.dataset.part)
        : go(url.href, { method: "POST", body: data, form, replace: true, keepScroll: true });
      sent.then((swapped) => {
        if (saving && swapped) showSaved(saving);
        if (!form.hasAttribute("data-copy-new")) return;
        const fresh = [...document.querySelectorAll("[data-copy]")].find((button) => !known.has(button.dataset.copy));
        if (fresh) copyFrom(fresh);
      });
    } else if (!form.hasAttribute("data-reload")) {
      event.preventDefault();
      form.closest(":popover-open")?.hidePopover();
      // Files go as multipart, as the browser would send them.
      const body = form.enctype === "multipart/form-data" ? fields : data;
      go(url.href, { method: "POST", body, form, stayOnSamePage: true });
    }
  });

  // A Save button marked `data-saved` (a settings form) says so on the
  // page that comes back, for a moment, unless that page shows an error
  // (`role="alert"`). The page is new, so the button is found again: the
  // form by its action, the button by its place among the form's.
  function savedButton(form, submitter) {
    if (!submitter?.hasAttribute("data-saved")) return null;
    const index = [...form.querySelectorAll("[data-saved]")].indexOf(submitter);
    return { action: form.getAttribute("action"), index };
  }
  function showSaved({ action, index }) {
    if (document.querySelector("main#content [role=alert]")) return;
    const form = [...document.querySelectorAll("main#content form")].find((candidate) => candidate.getAttribute("action") === action);
    const button = form?.querySelectorAll("[data-saved]")[index];
    if (!button) return;
    const label = button.textContent;
    button.textContent = button.dataset.saved;
    button.classList.add("saved");
    setTimeout(() => {
      button.textContent = label;
      button.classList.remove("saved");
    }, 2000);
  }

  // A form marked `data-part` (the SyncPlay room's guest links) is sent,
  // and only the element with that id is taken from the page it returns
  // to: the rest of the page (a playing player) stays as it is.
  async function part(url, body, id) {
    try {
      const response = await fetch(url, { method: "POST", body, headers: { "X-JF-Navigation": "1" } });
      const page = new DOMParser().parseFromString(await response.text(), "text/html");
      const fresh = page.getElementById(id);
      const old = document.getElementById(id);
      if (fresh && old) old.replaceWith(fresh);
      else location.reload();
    } catch {
      location.reload();
    }
  }

  // Copies `text`: the Clipboard API where the page is a secure context,
  // else a selected text field (plain http on a home network).
  async function copy(text) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      const field = document.createElement("textarea");
      field.value = text;
      field.setAttribute("readonly", "");
      field.style.position = "fixed";
      field.style.opacity = "0";
      document.body.append(field);
      field.select();
      const done = document.execCommand("copy");
      field.remove();
      return done;
    }
  }

  // A `data-copy` button copies its value and says so for a moment; a
  // `data-copy-url` one an address on this server, made absolute.
  async function copyFrom(button) {
    const value = button.dataset.copyUrl ? new URL(button.dataset.copyUrl, location.origin).href : button.dataset.copy;
    if (!(await copy(value))) return;
    const label = button.textContent;
    button.textContent = button.dataset.copied || label;
    setTimeout(() => {
      button.textContent = label;
    }, 2000);
  }

  document.addEventListener("click", (event) => {
    const button = event.target.closest?.("button[data-copy], button[data-copy-url]");
    if (button) copyFrom(button);
  });

  // A card's "⋯" button (`data-menu-id`) points the page's one item
  // menu at its item before the menu opens: the forms' actions and
  // fields, the links, the marks' labels, and only the entries the
  // button offers (`data-menu-need="x"` needs `data-menu-x`).
  document.addEventListener("click", (event) => {
    const opener = event.target.closest?.("[data-menu-id]");
    const menu = opener && document.getElementById(opener.getAttribute("popovertarget"));
    if (!menu) return;
    const id = opener.dataset.menuId;
    const next = location.pathname.slice(base.pathname.length - 1) + location.search;
    const marks = { "data-menu-played": opener.dataset.menuPlayed, "data-menu-favorite": opener.dataset.menuFavorite };
    for (const entry of menu.querySelectorAll("[data-menu-need]")) {
      entry.hidden = !opener.hasAttribute(`data-menu-${entry.dataset.menuNeed}`);
    }
    for (const link of menu.querySelectorAll("[data-menu-href]")) {
      link.setAttribute("href", link.dataset.menuHref.replace("{id}", id));
    }
    for (const form of menu.querySelectorAll("form")) {
      if (form.dataset.menuAction) form.setAttribute("action", form.dataset.menuAction.replace("{id}", id));
      for (const field of form.querySelectorAll("[data-menu-field]")) {
        if (field.dataset.menuField === "id") field.value = id;
        if (field.dataset.menuField === "next") field.value = next;
      }
      for (const [marker, state] of Object.entries(marks)) {
        if (!form.hasAttribute(marker)) continue;
        const on = state === "true";
        form.querySelector('[data-menu-field="value"]').value = on ? "false" : "true";
        const submit = form.querySelector("button");
        submit.textContent = on ? submit.dataset.labelOn : submit.dataset.labelOff;
      }
    }
  });

  // Keys for every page (P15.11c): `?` lists the shortcuts, the
  // keyboard's Home key opens the home page. Not while typing; the
  // player's own keys are its island's.
  document.addEventListener("keydown", (event) => {
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    if (event.target.closest?.("input, textarea, select, [contenteditable]")) return;
    if (event.key === "?") {
      document.getElementById("key-help")?.togglePopover();
      event.preventDefault();
    } else if ((event.key === "/" || event.key === "s") && !document.querySelector("#player .theatre, .player-frame.theatre")) {
      // Search (P15.12a): its field, here or on the search page.
      event.preventDefault();
      const field = document.querySelector(".search-field");
      if (field) field.focus();
      else go(new URL("web/search", base).href);
    } else if (event.key === "BrowserHome" || event.key === "BrowserSearch") {
      event.preventDefault();
      go(new URL(event.key === "BrowserSearch" ? "web/search" : "web/", base).href);
    }
  });

  // The search field sends its form while the user types (P15.12a): the
  // page is replaced in place and the field, autofocused, keeps the caret.
  // Those searches ask for fewer results (`X-Foxden-Live-Search`); Enter
  // sends the form for all of them. A newer one stops the one before.
  let searchTimer;
  document.addEventListener("input", (event) => {
    const form = event.target.closest?.("form[data-live-search]");
    if (!form) return;
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      const url = new URL(form.action, document.baseURI);
      url.search = new URLSearchParams(new FormData(form)).toString();
      go(url.href, { replace: true, keepScroll: true, headers: { "X-Foxden-Live-Search": "1" } });
    }, 300);
  });

  // A library's filter dialog (`data-filter-values`) gets the values to
  // filter by (genres, ratings, tags, years) when it first opens, from
  // the address it names: reading them takes the server a pass over the
  // whole library, which most page views never need.
  document.addEventListener(
    "toggle",
    (event) => {
      const panel = event.target;
      if (!(panel instanceof HTMLDetailsElement) || !panel.open || !panel.dataset.filterValues) return;
      const url = new URL(panel.dataset.filterValues, document.baseURI);
      delete panel.dataset.filterValues;
      fetch(url, { headers: { "X-JF-Navigation": "1" } })
        .then((response) => (response.ok ? response.text() : Promise.reject(new Error(String(response.status)))))
        .then((html) => {
          const fresh = new DOMParser().parseFromString(html, "text/html").querySelector(".filter-values");
          const old = panel.querySelector(".filter-values");
          if (fresh && old) old.replaceWith(document.importNode(fresh, true));
        })
        .catch(() => {
          // Tried again when it opens next.
          panel.dataset.filterValues = url.href;
        });
    },
    true,
  );

  // A grid's card size slider (`data-card-size`) sets the width of the
  // grid's cards (`--card`), the grid being the slider's label's next
  // element (`poster_grid`).
  document.addEventListener("input", (event) => {
    const slider = event.target.closest?.("input[data-card-size]");
    const grid = slider?.closest(".card-size")?.nextElementSibling;
    if (grid?.matches(".poster-grid")) grid.style.setProperty("--card", `${slider.value}px`);
  });

  // Forms marked `data-autosubmit` (a library's view options) apply a
  // change at once; their button is for browsers without this script.
  document.addEventListener("change", (event) => {
    const form = event.target.closest?.("form[data-autosubmit]");
    if (form) form.requestSubmit();
  });
  document.documentElement.classList.add("scripted");

  window.addEventListener("popstate", () => go(location.href, { replace: true, keepScroll: true }));

  // The Jellyfin apps' shell (the Android app): its server list. Shown,
  // as jellyfin-web does, when the shell has `NativeShell.selectServer`
  // (the shell's script loads after this one, so checked again on load,
  // with each page swapped in and when the user menu opens).
  const hasServerList = () => typeof window.NativeShell?.selectServer === "function";
  function showSelectServer() {
    for (const button of document.querySelectorAll("[data-select-server]")) button.hidden = !hasServerList();
  }
  window.addEventListener("load", showSelectServer);
  document.addEventListener("beforetoggle", showSelectServer, true);
  document.addEventListener("click", (event) => {
    if (event.target instanceof Element && event.target.closest("[data-select-server]") && hasServerList()) {
      window.NativeShell.selectServer();
    }
  });

  // The Android app's back button calls `window.NavigationHelper.goBack()`,
  // an object jellyfin-web makes from the app's NavigationPlugin; this
  // client loads no app plugins, so it makes its own. Back first closes
  // what is open over the page, then goes back as jellyfin-web's router
  // does: not from the start pages (home, sign-in), where the app closes.
  const START_PAGES = /\/web\/(login)?$/;

  // A phone's player in fullscreen turns to landscape (Chrome allows the
  // lock only in fullscreen; elsewhere it is refused, which is fine).
  document.addEventListener("fullscreenchange", () => {
    const orientation = screen.orientation;
    if (!orientation?.lock) return;
    if (document.fullscreenElement?.classList.contains("player-frame") && touchOnly.matches) {
      orientation.lock("landscape").catch(() => {});
    } else if (!document.fullscreenElement) {
      orientation.unlock?.();
    }
  });
  window.NavigationHelper = {
    goBack() {
      if (document.fullscreenElement) {
        document.exitFullscreen().catch(() => {});
        return;
      }
      const open = document.querySelector(":popover-open");
      if (open) {
        open.hidePopover();
        return;
      }
      const nowPlaying = document.querySelector(".now-playing:not([hidden]) .np-close");
      if (nowPlaying) {
        nowPlaying.click();
        return;
      }
      // The player filling the screen: back to its page, as its own ←
      // (shown even when playback failed).
      const theatreBack = document.querySelector(".player-frame.theatre [data-player-back]");
      if (theatreBack) {
        theatreBack.click();
        return;
      }
      if (!START_PAGES.test(location.pathname) && history.length > 1) history.back();
      else window.NativeInterface?.exitApp?.();
    },
    // The app's media notification and headset keys call these
    // (`NavigationHelper.playbackManager.<action>()`, its
    // WebappFunctionChannel); the music player listens (media_session.rs).
    playbackManager: Object.fromEntries(
      [
        "unpause",
        "pause",
        "playPause",
        "previousTrack",
        "nextTrack",
        "rewind",
        "fastForward",
        "stop",
        "seekMs",
      ].map((action) => [
        action,
        (ms) => {
          const detail = { action, ms: Number(ms) || 0 };
          window.dispatchEvent(new CustomEvent("foxden-media-action", { detail }));
        },
      ]),
    ),
  };

  for (const island of document.querySelectorAll("leptos-island")) island.$$hydrated = true;
  live();
  themeMedia();

  // The theme came inlined (no theme cookie): once the page is loaded,
  // fetch it into the browser's caches and say so, so later pages link
  // it (ADR 0032). Set here, as the service worker may answer from its
  // cache, without the response's cookie.
  const inlined = document.querySelector("style[data-theme]");
  if (inlined) {
    const theme = new URL(inlined.dataset.theme, base);
    const version = theme.pathname.match(/theme-([0-9a-f]+)\.css$/)?.[1];
    const cache = () =>
      fetch(theme)
        .then((response) => {
          if (response.ok && version) document.cookie = `foxden_theme=${version}; Path=${new URL("web", base).pathname}; Max-Age=31536000; SameSite=Lax`;
        })
        .catch(() => {});
    if (document.readyState === "complete") cache();
    else window.addEventListener("load", cache, { once: true });
  }

  if ("serviceWorker" in navigator) {
    navigator.serviceWorker.register(new URL("web/sw.js", base), { scope: base.pathname }).catch(() => {});
  }
})();
