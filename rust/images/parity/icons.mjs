// Has TypeScript and Rust make the same sites' icons small and compares the pictures: which can be
// read at all, and how much they look alike.
//
//   cargo build -p rakazo-images --example icons
//   node --import tsx images/parity/icons.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { join } from "node:path";

const adapters = new URL("../../../packages/adapters/", import.meta.url);
const { faviconDataUrl } = await import(new URL("src/web/favicon.ts", adapters).href);
const sharp = createRequire(new URL("package.json", adapters))("sharp");

const [built, rounds = "500"] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
const noise = (count) => Buffer.from(Array.from({ length: count }, () => below(256)));
const sides = [1, 2, 3, 15, 16, 16, 31, 32, 32, 48, 63, 64, 65, 128, 180, 255, 256, 257, 512, 1100];

/** Shapes on nothing, as an icon has them. */
const drawn = (width, height) => {
  const blob = () =>
    `<circle cx="${below(width)}" cy="${below(height)}" r="${1 + below(width)}" fill="rgb(${noise(3).join()})" opacity="${pick([1, 1, 0.5])}"/>`;
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}">${Array.from({ length: 5 }, blob).join("")}</svg>`;
  return sharp(Buffer.from(svg));
};
async function picture(kind) {
  const width = pick(sides);
  const image = drawn(width, Math.random() < 0.7 ? width : pick(sides));
  if (kind === "gray") return image.grayscale().png().toBuffer();
  if (kind === "palette")
    return image.png({ palette: true, colors: pick([2, 4, 16, 200]) }).toBuffer();
  if (kind === "deep") return image.toColourspace("rgb16").png().toBuffer();
  if (kind === "interlaced") return image.png({ progressive: true }).toBuffer();
  if (kind === "turned")
    return image
      .withMetadata({ orientation: 1 + below(8) })
      .jpeg()
      .toBuffer();
  if (kind === "lossless") return image.webp({ lossless: true }).toBuffer();
  if (kind === "progressive") return image.jpeg({ progressive: true }).toBuffer();
  return image[kind]().toBuffer();
}

/** What an ICO holds: a bitmap of any depth, with or without its mask. */
function bitmap(width, height, bits, { mask = true, blank = false, used = 0 } = {}) {
  const colors = bits <= 8 ? used || 2 ** bits : 0;
  const row = Math.ceil((width * bits) / 32) * 4;
  const head = Buffer.alloc(40);
  head.writeUInt32LE(40, 0);
  head.writeInt32LE(width, 4);
  head.writeInt32LE(height * 2, 8);
  head.writeUInt16LE(1, 12);
  head.writeUInt16LE(bits, 14);
  head.writeUInt32LE(used, 32);
  const pixels = noise(row * height);
  // Colors that run across it, where a wrong row or color shows.
  const bytes = bits / 8;
  const [across, up, both] = [255 / width, 255 / height, 255 / (width + height)];
  for (let y = 0; bits >= 24 && y < height; y++)
    for (let x = 0; x < width; x++) {
      const seen = x < width / 2 || y < height / 2 ? 255 : 90;
      const color = [x * across, y * up, (x + y) * both, blank ? 0 : seen];
      for (let part = 0; part < bytes; part++) pixels[y * row + x * bytes + part] = color[part];
    }
  const hidden = noise(Math.ceil(width / 32) * 4 * height).map((byte) => byte & noise(1)[0]);
  return Buffer.concat([head, noise(colors * 4), pixels, mask ? hidden : Buffer.alloc(0)]);
}
function ico(pictures, count = pictures.length) {
  const list = Buffer.alloc(6 + pictures.length * 16);
  list.writeUInt16LE(1, 2);
  list.writeUInt16LE(count, 4);
  let at = list.length;
  for (const [index, held] of pictures.entries()) {
    list.writeUInt32LE(held.length, 6 + index * 16 + 8);
    list.writeUInt32LE(at, 6 + index * 16 + 12);
    at += held.length;
  }
  return Buffer.concat([list, ...pictures]);
}
const small = () => pick([1, 2, 7, 16, 16, 24, 32, 48, 256, 257]);
const held = () => {
  const bits = pick([1, 4, 8, 24, 32, 32]);
  const used = bits <= 8 && Math.random() < 0.3 ? 1 + below(2 ** bits + 1) : 0;
  const options = { mask: Math.random() < 0.8, blank: Math.random() < 0.3, used };
  return bitmap(small(), small(), bits, options);
};
/** An icon with a few bytes changed, or its end cut off. */
function spoiled(icon) {
  if (Math.random() < 0.5) return icon.subarray(0, below(icon.length));
  const copy = Buffer.from(icon);
  for (let time = 0; time < 3; time++) copy[below(Math.min(copy.length, 200))] = below(256);
  return copy;
}
const photo = ["png", "gray", "palette", "deep", "interlaced", "jpeg", "progressive", "turned"];
const kinds = [...photo, "gif", "webp", "lossless"];
const makes = {
  "bitmap of 24": () => ico([bitmap(small(), small(), 24)]),
  "bitmap of 32": () => ico([bitmap(small(), small(), 32)]),
  ...Object.fromEntries(kinds.map((kind) => [kind, () => picture(kind)])),
  bitmap: () => ico([held()]),
  several: () => ico(Array.from({ length: 1 + below(4) }, held)),
  "png inside": async () => ico([await drawn(32, 32).png().toBuffer(), held()]),
  "wrong count": () => ico([held()], pick([0, 2, 33, 60_000])),
  "spoiled icon": () => spoiled(ico([held(), held()])),
  "spoiled picture": async () => spoiled(await picture(pick(kinds))),
  other: () => pick([Buffer.from("<svg/>"), Buffer.alloc(0), noise(40), Buffer.from("GIF89a")]),
};

const asked = [];
for (const [kind, make] of Object.entries(makes))
  for (let one = 0; one < Number(rounds); one++) asked.push([kind, await make()]);
const { stdout, status, stderr } = spawnSync(join(built, "examples/icons"), {
  input: asked.map(([, icon]) => icon.toString("base64")).join("\n"),
  maxBuffer: 2 ** 31 - 1,
  encoding: "utf8",
});
if (status !== 0) throw new Error(`the example ended with ${status}: ${stderr}`);
const answers = stdout.split("\n");

const seen = (base64, background) =>
  sharp(Buffer.from(base64, "base64")).flatten({ background }).removeAlpha().raw().toBuffer();
const results = Object.fromEntries(
  Object.keys(makes).map((kind) => [kind, { apart: [], none: 0, only: [0, 0] }]),
);
for (const [index, [kind, icon]] of asked.entries()) {
  const own = (await faviconDataUrl(icon))?.split(",")[1];
  const other = answers[index];
  const result = results[kind];
  if (!own || !other) {
    result.none += own || other ? 0 : 1;
    result.only[0] += own ? 1 : 0;
    result.only[1] += other ? 1 : 0;
    continue;
  }
  let sum = 0;
  for (const background of ["white", "black"]) {
    const [a, b] = await Promise.all([seen(own, background), seen(other, background)]);
    if (a.length !== b.length) throw new Error(`${kind}: ${a.length} and ${b.length} bytes`);
    sum += a.reduce((total, value, at) => total + Math.abs(value - b[at]), 0) / a.length;
  }
  result.apart.push(sum / 2);
}
for (const [kind, { apart, none, only }] of Object.entries(results)) {
  const sorted = apart.sort((a, b) => a - b);
  const at = (share) => sorted[Math.floor((sorted.length - 1) * share)]?.toFixed(2);
  console.log(
    `${kind}: ${sorted.length} read, ${at(0.5)} apart, at most ${at(1)}; neither ${none}, only one ${only.join("/")}`,
  );
}
