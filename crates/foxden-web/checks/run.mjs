// The web client's browser checks, run by `cargo xtask web-check
// [name...]`, which builds the server and the client, starts the server
// on an empty database and sets FOXDEN_CHECK_URL, FOXDEN_CHECK_WORK and
// FFMPEG. This makes the media, sets the server up and runs each check
// (a module here whose default export takes { browser, url, server,
// media, work }) in a fresh headless Chromium page.
import { launch } from "./browser.mjs";
import { makeMedia, setUpServer } from "./setup.mjs";

const CHECKS = ["native-video", "native-music", "android-shell", "navigation", "ass-render", "denkeeper-search"];

const url = process.env.FOXDEN_CHECK_URL;
const work = process.env.FOXDEN_CHECK_WORK;
const ffmpeg = process.env.FFMPEG || "ffmpeg";
if (!url || !work) {
  console.error("run through `cargo xtask web-check`, which starts the server");
  process.exit(2);
}
const names = process.argv.length > 2 ? process.argv.slice(2) : CHECKS;
const unknown = names.filter((name) => !CHECKS.includes(name));
if (unknown.length > 0) {
  console.error(`unknown checks: ${unknown.join(", ")} (there are ${CHECKS.join(", ")})`);
  process.exit(2);
}

const media = makeMedia(work, ffmpeg);
const server = await setUpServer(url, media.media);
let failed = 0;
for (const name of names) {
  const { default: check } = await import(`./${name}.mjs`);
  const browser = await launch();
  const started = Date.now();
  try {
    await check({ browser, url, server, media, work });
    console.log(`ok     ${name} (${((Date.now() - started) / 1000).toFixed(1)} s)`);
  } catch (error) {
    failed++;
    console.log(`FAILED ${name}: ${error.message}`);
    for (const page of browser.pages) console.log(await page.describe());
  } finally {
    await browser.close();
  }
}
process.exit(failed === 0 ? 0 : 1);
