// Our ASS renderer (ADR 0036, ADR 0058) against libass: the movie's ASS
// track (lines placed by alignment, margins and \pos, in two styles, in
// the font attached to the file) is drawn by the web client's canvas
// layer, paused at 5 s, and by libass (jellyfin-ffmpeg's `subtitles`
// filter) at the canvas's size. In each third of the picture, the ink's
// bounding box must agree within 2% of the picture, the amount of ink
// within 25%, and the mean difference of the two pictures stays small.
// That is with the controls hidden; while they show, the dialogue placed
// by its bottom margin moves up above them, the rest staying put.
import { execFileSync } from "node:child_process";

import { expect } from "./expect.mjs";
import { sleep } from "./browser.mjs";
import { playVideo, signIn } from "./setup.mjs";

const INK = 60;

export default async function check({ browser, url, server, media, work }) {
  const page = await browser.newPage();
  await signIn(page, url);
  await page.goto(`${url}/web/item/${server.movie.Id}`);
  await playVideo(page, () => {
    const video = document.querySelector("main video.player");
    return Boolean(video && video.currentTime > 1 && document.querySelector("canvas.ass-layer"));
  });
  await page.evaluate(() => {
    const video = document.querySelector("main video.player");
    video.pause();
    video.currentTime = 5;
    return new Promise((resolve) => video.addEventListener("seeked", resolve, { once: true }));
  });
  // Paused, the controls show; as if they had faded out (the frame idle).
  await page.evaluate(() => document.querySelector(".player-frame").classList.add("osd-idle"));
  await sleep(500);
  const ours = await page.evaluate(captureLayer);
  const { width, height } = ours;
  expect(width > 100 && height > 100, `a subtitle canvas (${width}x${height})`);
  const browserLuma = Buffer.from(ours.luma, "base64");
  const libassLuma = execFileSync(process.env.FFMPEG || "ffmpeg", [
    "-hide_banner", "-loglevel", "error",
    "-f", "lavfi", "-i", `color=c=black:s=${width}x${height}:r=1:d=6`,
    "-vf", `subtitles=filename=${media.script}`,
    "-ss", "5", "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray", "-",
  ], { maxBuffer: 64 << 20, cwd: work });
  expect(libassLuma.length === width * height, `libass's frame at ${width}x${height}`);

  let difference = 0;
  for (let index = 0; index < browserLuma.length; index++) difference += Math.abs(browserLuma[index] - libassLuma[index]);
  const meanDifference = difference / browserLuma.length;
  const report = [];
  for (let third = 0; third < 3; third++) {
    const top = Math.floor((third * height) / 3);
    const bottom = Math.floor(((third + 1) * height) / 3);
    const a = ink(browserLuma, width, top, bottom);
    const b = ink(libassLuma, width, top, bottom);
    report.push(`third ${third + 1}: ours ${describe(a)}, libass ${describe(b)}`);
    expect(a.count > 0 && b.count > 0, `ink in third ${third + 1} (${report.at(-1)})`);
    const edges = Math.max(
      Math.abs(a.left - b.left) / width, Math.abs(a.right - b.right) / width,
      Math.abs(a.top - b.top) / height, Math.abs(a.bottom - b.bottom) / height,
    );
    expect(edges <= 0.02, `third ${third + 1}'s ink placed like libass's, within 2% (${(edges * 100).toFixed(1)}%: ${report.at(-1)})`);
    const ratio = a.count / b.count;
    expect(ratio > 0.75 && ratio < 1.25, `third ${third + 1}'s amount of ink like libass's, within 25% (${ratio.toFixed(2)})`);
  }
  expect(meanDifference < 12, `the pictures' mean difference under 12/255 (${meanDifference.toFixed(1)})`);
  console.log(`       ${report.join("; ")}; mean difference ${meanDifference.toFixed(1)}/255`);

  // The controls show again: the bottom third's dialogue clears them
  // (128 CSS pixels up from the frame's bottom), the other two stay.
  await page.evaluate(() => document.querySelector(".player-frame").classList.remove("osd-idle"));
  await sleep(500);
  const shown = await page.evaluate(captureLayer);
  const lifted = Buffer.from(shown.luma, "base64");
  const limit = height - 128 * shown.ratio;
  const bottomInk = ink(lifted, width, 0, height);
  expect(bottomInk.bottom >= 0 && bottomInk.bottom <= limit + 1, `with the controls showing, no ink below them (ink to row ${bottomInk.bottom}, limit ${limit.toFixed(0)})`);
  for (let third = 0; third < 2; third++) {
    const top = Math.floor((third * height) / 3);
    const bottom = Math.floor(((third + 1) * height) / 3);
    const before = ink(browserLuma, width, top, bottom);
    const after = ink(lifted, width, top, bottom);
    expect(after.count > 0, `third ${third + 1} still drawn with the controls showing`);
    expect(Math.abs(after.top - before.top) <= 2, `third ${third + 1} stays where it was (${describe(before)}, then ${describe(after)})`);
  }
  page.expectNoErrors();
}

// The subtitle canvas drawn over black: its size, its luma (base64) and
// its device pixels per CSS pixel.
const captureLayer = () => {
  const layer = document.querySelector("canvas.ass-layer");
  const flat = document.createElement("canvas");
  flat.width = layer.width;
  flat.height = layer.height;
  const context = flat.getContext("2d");
  context.fillStyle = "black";
  context.fillRect(0, 0, flat.width, flat.height);
  context.drawImage(layer, 0, 0);
  const pixels = context.getImageData(0, 0, flat.width, flat.height).data;
  let luma = "";
  for (let index = 0; index < pixels.length; index += 4) {
    const value = Math.round(0.299 * pixels[index] + 0.587 * pixels[index + 1] + 0.114 * pixels[index + 2]);
    luma += String.fromCharCode(value);
  }
  return { width: flat.width, height: flat.height, luma: btoa(luma), ratio: layer.width / layer.getBoundingClientRect().width };
};

// The ink (pixels brighter than INK) in rows top..bottom: its count and
// bounding box.
function ink(luma, width, top, bottom) {
  const box = { count: 0, left: width, right: -1, top: bottom, bottom: -1 };
  for (let y = top; y < bottom; y++) {
    for (let x = 0; x < width; x++) {
      if (luma[y * width + x] <= INK) continue;
      box.count++;
      box.left = Math.min(box.left, x);
      box.right = Math.max(box.right, x);
      box.top = Math.min(box.top, y);
      box.bottom = Math.max(box.bottom, y);
    }
  }
  return box;
}

function describe(box) {
  return `${box.count} px in ${box.left}..${box.right} x ${box.top}..${box.bottom}`;
}
