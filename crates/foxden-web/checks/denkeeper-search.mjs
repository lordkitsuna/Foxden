// The "Up next" card's search for missing episodes (ADR 0081): with the
// server connected to a Denkeeper (a fake one here, answering as its
// /api/v5 does), an episode followed by one two numbers on shows what
// Denkeeper says is missing, offers an administrator "Search for it",
// and that button asks Denkeeper to search, follows the search and says
// how it ended. The page does not wait for Denkeeper: the player asks it
// when playback starts.
import { execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { sleep } from "./browser.mjs";
import { expect } from "./expect.mjs";
import { playVideo, signIn } from "./setup.mjs";

const EPISODE_SECONDS = 12;

export default async function check({ browser, url, server, work }) {
  const denkeeper = await fakeDenkeeper();
  try {
    await server.api.post("/foxden/Denkeeper/Settings", { Address: denkeeper.address, ApiKey: "check-key" });
    const episodes = await addShow(server, work);
    const page = await browser.newPage();
    await signIn(page, url);
    await page.goto(`${url}/web/item/${episodes[0].Id}`);
    expect(denkeeper.lists === 0, `the page was built without asking Denkeeper (${denkeeper.lists})`);
    await playVideo(page, () => {
      const video = document.querySelector("main video.player");
      return Boolean(video && !video.paused && video.duration > 0);
    });
    await page.evaluate(() => {
      const video = document.querySelector("main video.player");
      video.currentTime = video.duration - 2.5;
    });
    await page.waitFor("the Up next card naming the missing episode", () =>
      document.querySelector(".up-next-missing")?.textContent.includes("Not in the library: S1:E2"));
    // Only Denkeeper's answer offers the search (the numbers alone name
    // the same episode).
    await page.waitFor("the search Denkeeper's answer offers", () =>
      Boolean(document.querySelector(".up-next-search-button")));
    expect(denkeeper.lists >= 1, `the player asked Denkeeper (${denkeeper.lists} season lists)`);
    await page.evaluate(() => document.querySelector("main video.player").pause());
    await page.click(".up-next-search-button");
    await page.waitFor("the search's outcome", () =>
      document.querySelector(".up-next-search")?.textContent === "Found: Denkeeper is downloading it.");
    expect(
      JSON.stringify(denkeeper.searches) === JSON.stringify([[102]]),
      `one search, for Denkeeper's episode 102 (${JSON.stringify(denkeeper.searches)})`,
    );
    expect(denkeeper.polls >= 1, `the search was followed (${denkeeper.polls} looks)`);
    expect(
      await page.evaluate(() => document.querySelector(".up-next-search-button").disabled),
      "the button is not pressed twice",
    );
    page.expectNoErrors();
  } finally {
    denkeeper.close();
  }
}

// A Denkeeper whose series 7 holds episode 101 (the first episode's NFO
// names it); its season 1 lists episode 2 aired and missing. A search
// is command 31: running at the first look, then done.
async function fakeDenkeeper() {
  const state = { searches: [], polls: 0, lists: 0 };
  const episode = (number, hasFile) => ({
    id: 100 + number,
    seriesId: 7,
    seasonNumber: 1,
    episodeNumber: number,
    airDateUtc: "2020-01-01T00:00:00Z",
    hasFile,
    monitored: true,
  });
  const http = createServer((request, response) => {
    const answer = (status, body) => {
      response.writeHead(status, { "Content-Type": "application/json" });
      response.end(body === undefined ? "" : JSON.stringify(body));
    };
    if (request.headers["x-api-key"] !== "check-key") return answer(401);
    const path = new URL(request.url, "http://denkeeper").pathname;
    const query = new URL(request.url, "http://denkeeper").searchParams;
    if (path === "/api/v5/system/status") return answer(200, { appName: "Denkeeper" });
    if (path === "/api/v5/episode/101") return answer(200, episode(1, true));
    if (path === "/api/v5/episode" && query.get("seriesId") === "7" && query.get("seasonNumber") === "1") {
      state.lists++;
      return answer(200, [episode(1, true), episode(2, false), episode(3, true)]);
    }
    if (path === "/api/v5/command" && request.method === "POST") {
      let body = "";
      request.on("data", (chunk) => (body += chunk));
      request.on("end", () => {
        const command = JSON.parse(body);
        if (command.name !== "EpisodeSearch") return answer(400);
        state.searches.push(command.episodeIds);
        answer(201, { id: 31, name: "EpisodeSearch", status: "queued" });
      });
      return undefined;
    }
    if (path === "/api/v5/command/31") {
      state.polls++;
      return state.polls === 1
        ? answer(200, { id: 31, status: "started" })
        : answer(200, { id: 31, status: "completed", message: "1 episode(s) grabbed" });
    }
    return answer(404);
  });
  await new Promise((resolve) => http.listen(0, "127.0.0.1", resolve));
  return {
    address: `http://127.0.0.1:${http.address().port}`,
    get searches() {
      return state.searches;
    },
    get polls() {
      return state.polls;
    },
    get lists() {
      return state.lists;
    },
    close: () => http.close(),
  };
}

// A show with episodes 1 and 3 of season 1 (1's NFO naming Denkeeper's
// episode 101), in a library of its own; its two episodes, once
// scanned.
async function addShow(server, work) {
  const ffmpeg = process.env.FFMPEG || "ffmpeg";
  const shows = join(work, "media", "shows");
  const season = join(shows, "Check Show", "Season 01");
  mkdirSync(season, { recursive: true });
  for (const number of [1, 3]) {
    const file = join(season, `Check Show - S01E0${number}.mkv`);
    execFileSync(ffmpeg, [
      "-hide_banner", "-loglevel", "error", "-y",
      "-f", "lavfi", "-i", `testsrc2=size=640x360:rate=24:duration=${EPISODE_SECONDS}`,
      "-f", "lavfi", "-i", `sine=frequency=440:duration=${EPISODE_SECONDS}`,
      "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", "48",
      "-c:a", "aac",
      file,
    ], { stdio: "inherit" });
  }
  writeFileSync(
    join(season, "Check Show - S01E01.nfo"),
    `<?xml version="1.0" encoding="utf-8"?>
<episodedetails><title>First</title><season>1</season><episode>1</episode><uniqueid type="sonarr">101</uniqueid></episodedetails>
`,
  );
  const query = new URLSearchParams({ name: "Shows", collectionType: "tvshows", paths: shows, refreshLibrary: "true" });
  await server.api.post(`/Library/VirtualFolders?${query}`, { LibraryOptions: {} });
  for (let attempt = 0; attempt < 300; attempt++) {
    const found = await server.api.get(
      `/Users/${server.userId}/Items?IncludeItemTypes=Episode&Recursive=true&SortBy=IndexNumber`,
    );
    if (found.Items.length === 2) return found.Items;
    await sleep(200);
  }
  throw new Error("the scan did not find the show's two episodes");
}
