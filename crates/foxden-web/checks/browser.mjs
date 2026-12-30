// A small client of the Chrome DevTools Protocol, enough for the checks:
// start headless Chromium, open pages, run code in them, wait for
// conditions. Node's own WebSocket (Node 22+); no npm packages.
import { spawn } from "node:child_process";
import { accessSync, constants, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// The browser: `CHROME`, else the first of these on $PATH.
const CANDIDATES = ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable"];

export async function launch() {
  const profile = mkdtempSync(join(tmpdir(), "foxden-check-chrome-"));
  const program = process.env.CHROME || CANDIDATES.find(onPath);
  if (!program) throw new Error(`no browser: set CHROME or install one of ${CANDIDATES.join(", ")}`);
  const child = spawn(
    program,
    [
      "--headless=new",
      "--remote-debugging-port=0",
      `--user-data-dir=${profile}`,
      "--no-first-run",
      "--no-default-browser-check",
      // As the Android app's WebView (mediaPlaybackRequiresUserGesture
      // left on): media start only from a user's gesture, which
      // `evaluate` stands for and `evaluateWithoutGesture` does not.
      "--autoplay-policy=user-gesture-required",
      "--mute-audio",
      "--window-size=1280,800",
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  const address = await new Promise((resolve, reject) => {
    let text = "";
    child.stderr.on("data", (chunk) => {
      text += chunk;
      const found = text.match(/DevTools listening on (ws:\/\/\S+)/);
      if (found) resolve(found[1]);
    });
    child.on("exit", (code) => reject(new Error(`${program} exited (${code}): ${text.slice(-500)}`)));
  });
  const browser = new Browser(child, profile);
  await browser.connect(address);
  return browser;
}

function onPath(name) {
  for (const folder of (process.env.PATH || "").split(":")) {
    try {
      accessSync(join(folder, name), constants.X_OK);
      return true;
    } catch {
      // Not in this folder.
    }
  }
  return false;
}

class Browser {
  constructor(child, profile) {
    this.child = child;
    this.profile = profile;
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = new Set();
    this.pages = [];
  }

  connect(address) {
    this.socket = new WebSocket(address);
    this.socket.addEventListener("message", (event) => {
      const message = JSON.parse(event.data);
      if (message.id !== undefined) {
        const waiting = this.pending.get(message.id);
        this.pending.delete(message.id);
        if (message.error) waiting?.reject(new Error(`${waiting.method}: ${message.error.message}`));
        else waiting?.resolve(message.result);
      } else {
        for (const listener of this.listeners) listener(message);
      }
    });
    return new Promise((resolve, reject) => {
      this.socket.addEventListener("open", resolve, { once: true });
      this.socket.addEventListener("error", reject, { once: true });
    });
  }

  send(method, params = {}, sessionId = undefined) {
    const id = this.nextId++;
    this.socket.send(JSON.stringify({ id, method, params, sessionId }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject, method }));
  }

  async newPage() {
    const { targetId } = await this.send("Target.createTarget", { url: "about:blank" });
    const { sessionId } = await this.send("Target.attachToTarget", { targetId, flatten: true });
    const page = new Page(this, sessionId);
    this.pages.push(page);
    await page.send("Page.enable");
    await page.send("Runtime.enable");
    return page;
  }

  async close() {
    try {
      await this.send("Browser.close");
    } catch {
      // Already gone.
    }
    this.socket.close();
    await new Promise((resolve) => {
      if (this.child.exitCode !== null) resolve();
      else this.child.on("exit", resolve);
    });
    rmSync(this.profile, { recursive: true, force: true });
  }
}

class Page {
  constructor(browser, sessionId) {
    this.browser = browser;
    this.sessionId = sessionId;
    // Script errors and console errors, for `expectNoErrors`.
    this.errors = [];
    browser.listeners.add((message) => {
      if (message.sessionId !== sessionId) return;
      if (message.method === "Runtime.exceptionThrown") {
        const details = message.params.exceptionDetails;
        this.errors.push(details.exception?.description || details.text);
      } else if (message.method === "Runtime.consoleAPICalled" && message.params.type === "error") {
        this.errors.push(message.params.args.map((arg) => arg.value ?? arg.description).join(" "));
      }
    });
  }

  send(method, params = {}) {
    return this.browser.send(method, params, this.sessionId);
  }

  // Hands every request to `handler(request)` (DevTools' Fetch domain)
  // before it is sent: an answer `{ body, contentType }` is sent back
  // instead; anything else lets the request through.
  async intercept(handler) {
    this.browser.listeners.add(async (message) => {
      if (message.sessionId !== this.sessionId || message.method !== "Fetch.requestPaused") return;
      const { requestId, request } = message.params;
      const answer = await handler(request);
      try {
        if (answer) {
          await this.send("Fetch.fulfillRequest", {
            requestId,
            responseCode: 200,
            responseHeaders: [{ name: "Content-Type", value: answer.contentType }],
            body: Buffer.from(answer.body).toString("base64"),
          });
        } else {
          await this.send("Fetch.continueRequest", { requestId });
        }
      } catch (error) {
        // The page left (or cancelled the request) while it waited
        // here: there is nothing left to answer.
        if (!String(error.message).includes("Invalid InterceptionId")) throw error;
      }
    });
    await this.send("Fetch.enable", { patterns: [{ urlPattern: "*", requestStage: "Request" }] });
  }

  // Runs `source` (a script) in every document before its own scripts.
  addInitScript(source) {
    return this.send("Page.addScriptToEvaluateOnNewDocument", { source });
  }

  // Opens `url` and waits for its load event.
  async goto(url) {
    const loaded = this.next("Page.loadEventFired");
    await this.send("Page.navigate", { url });
    await loaded;
  }

  // The next event `method` of this page.
  next(method) {
    return new Promise((resolve) => {
      const listener = (message) => {
        if (message.sessionId === this.sessionId && message.method === method) {
          this.browser.listeners.delete(listener);
          resolve(message.params);
        }
      };
      this.browser.listeners.add(listener);
    });
  }

  // The value of `fn(...args)` run in the page (awaited, as JSON). A
  // promise that never settles (`play()` on an element with no source)
  // fails after 30 s instead of holding the run forever.
  evaluate(fn, ...args) {
    return this.run(fn, args, true);
  }

  // `evaluate` as code the page runs on its own, not on a user's
  // gesture: what the Android app's notification and headset keys
  // reach the page as.
  evaluateWithoutGesture(fn, ...args) {
    return this.run(fn, args, false);
  }

  async run(fn, args, userGesture) {
    const expression = `(${fn})(...${JSON.stringify(args)})`;
    let timer;
    const answer = await Promise.race([
      this.send("Runtime.evaluate", {
        expression,
        awaitPromise: true,
        returnByValue: true,
        userGesture,
      }),
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(`no answer in 30 s from ${expression.slice(0, 200)}`)), 30000);
      }),
    ]).finally(() => clearTimeout(timer));
    if (answer.exceptionDetails) {
      const details = answer.exceptionDetails;
      throw new Error(details.exception?.description || details.text);
    }
    return answer.result.value;
  }

  // Waits until `fn(...args)` is truthy in the page; its value.
  async waitFor(what, fn, ...args) {
    const deadline = Date.now() + 20000;
    let last;
    while (Date.now() < deadline) {
      try {
        last = await this.evaluate(fn, ...args);
        if (last) return last;
      } catch (error) {
        // The page may be between documents.
        last = error.message;
      }
      await sleep(100);
    }
    throw new Error(`timed out waiting for ${what} (last: ${JSON.stringify(last)})`);
  }

  // Clicks the first element matching `selector`.
  click(selector) {
    return this.waitFor(`${selector} to click`, (selector) => {
      const element = document.querySelector(selector);
      if (!element) return false;
      element.click();
      return true;
    }, selector);
  }

  // Where the page is and what went wrong in it, for a failure's report.
  async describe() {
    let location = "?";
    try {
      location = await this.evaluate(() => location.href);
    } catch {
      // Gone.
    }
    return [`page ${location}`, ...this.errors.map((error) => `  ${error}`)].join("\n");
  }

  expectNoErrors() {
    if (this.errors.length > 0) throw new Error(`errors in the page:\n  ${this.errors.join("\n  ")}`);
  }
}

export const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
