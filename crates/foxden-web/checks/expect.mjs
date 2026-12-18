// Assertions shared by the checks.
import { sleep } from "./browser.mjs";

export function expect(condition, what) {
  if (!condition) throw new Error(`expected: ${what}`);
}

// Waits until the checker's sessions show `itemId` playing (or nothing,
// for null).
export async function nowPlaying(api, itemId, what) {
  let playing = [];
  for (let attempt = 0; attempt < 100; attempt++) {
    const sessions = await api.get("/Sessions");
    playing = sessions.map((session) => session.NowPlayingItem?.Id).filter(Boolean);
    if (itemId === null ? playing.length === 0 : playing.includes(itemId)) return;
    await sleep(200);
  }
  throw new Error(`expected: ${what} (now playing: ${JSON.stringify(playing)})`);
}
