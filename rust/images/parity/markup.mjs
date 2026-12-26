// Has TypeScript and Rust draw the same marks on the same pictures: the drawing has to be the same
// text, and the copies the same kind and size and to look alike.
//
//   cargo build -p rakazo-images --example markup
//   node --import tsx images/parity/markup.mjs target/debug [drawings] [pictures]
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

const adapters = new URL("../../../packages/adapters/", import.meta.url);
const { imageMarkupSvg, renderImageMarkup } = await import(
  new URL("src/media/image-markup.ts", adapters).href
);
const sharp = createRequire(new URL("package.json", adapters))("sharp");

const [built, drawings = "20000", pictures = "200", profile] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
const place = () => {
  const one = () => pick([0, 1, 0.5, Math.random(), Math.random(), Math.random()]);
  return [one(), one()];
};
const mark = () =>
  pick([
    () => ({ kind: "stroke", points: Array.from({ length: 2 + below(9) }, place) }),
    () => ({ kind: "box", from: place(), to: place() }),
    () => ({ kind: "pin", at: place() }),
  ])();
const marks = () => {
  const made = Array.from({ length: 1 + below(20) }, mark);
  // Numbers that would cover each other.
  return Math.random() < 0.3 ? made.map((one) => (below(2) ? made[0] : one)) : made;
};

function rust(asked) {
  const { stdout, status, stderr } = spawnSync(join(built, "examples/markup"), {
    input: asked.map((one) => JSON.stringify(one)).join("\n"),
    maxBuffer: 2 ** 31 - 1,
    encoding: "utf8",
  });
  if (status !== 0) throw new Error(`the example ended with ${status}: ${stderr}`);
  return stdout
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
}

let different = 0;
const side = () => pick([1, 2, 30, 400, 1_600, 4_000, 1 + below(9_000)]);
const drawn = Array.from({ length: Number(drawings) }, () => ({
  ...{ marks: marks(), width: side(), height: side(), most: 0 },
}));
for (const [index, own] of rust(drawn).entries()) {
  const { marks, width, height } = drawn[index];
  const other = imageMarkupSvg(marks, width, height);
  if (own === other) continue;
  different += 1;
  if (different < 4) console.log(`${JSON.stringify(drawn[index])}\n  ts ${other}\n  rs ${own}`);
}
console.log(`${drawn.length} drawings, ${different} different`);

/** Shapes and some noise, as a photo has them. */
async function picture(kind) {
  const [width, height] = [2 + below(700), 2 + below(700)];
  const has = pick([true, false]);
  const blob = () =>
    `<circle cx="${below(width)}" cy="${below(height)}" r="${1 + below(width)}" fill="rgb(${below(256)},${below(256)},${below(256)})" opacity="${pick([1, 0.5])}"/>`;
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}">${Array.from({ length: 6 }, blob).join("")}</svg>`;
  let image = sharp(Buffer.from(svg));
  if (!has) image = image.flatten({ background: "#7799bb" });
  if (kind === "gray") image = image.grayscale().png();
  else if (kind === "palette") image = image.png({ palette: true, colors: 40 });
  else if (kind === "deep") image = image.toColourspace("rgb16").png();
  else if (kind === "turned") image = image.withMetadata({ orientation: 1 + below(8) }).jpeg();
  else if (kind === "turned png") image = image.withMetadata({ orientation: 1 + below(8) }).png();
  else if (kind === "turned webp") image = image.withMetadata({ orientation: 1 + below(8) }).webp();
  else if (kind === "phone") image = image.withIccProfile(pick(["p3", "srgb"])).jpeg();
  else if (kind === "phone png") image = image.withIccProfile("p3").png();
  else if (kind === "cmyk") image = image.toColourspace("cmyk").jpeg();
  else image = image[kind]();
  return image.toBuffer();
}
const animated = (kind) =>
  sharp(Buffer.alloc(20 * 40 * 3, "abcdefg"), {
    raw: { width: 20, height: 40, channels: 3, pageHeight: 20 },
  })
    [kind]({ loop: 0 })
    .toBuffer();
async function spoiled() {
  const bytes = Buffer.from(await picture(pick(["png", "jpeg", "webp", "gif"])));
  if (below(2)) return bytes.subarray(0, below(bytes.length));
  bytes[below(Math.min(bytes.length, 100))] = below(256);
  return bytes;
}
const kinds = ["png", "jpeg", "webp", "gif", "gray", "palette", "deep", "turned", "turned png"];
kinds.push("turned webp", "phone", "phone png", "cmyk");
const makes = {
  ...Object.fromEntries(kinds.map((kind) => [kind, () => picture(kind)])),
  "moving gif": () => animated("gif"),
  "moving webp": () => animated("webp"),
  spoiled,
  other: () => pick([Buffer.alloc(0), Buffer.from("GIF89a"), Buffer.from("%PDF-1.4")]),
};
if (profile) makes.own = () => readFileSync(profile);

const seen = async (bytes) => {
  const image = sharp(bytes).flatten({ background: "#ffffff" }).toColourspace("srgb");
  return image.removeAlpha().raw().toBuffer({ resolveWithObject: true });
};
for (const [kind, make] of Object.entries(makes)) {
  const asked = [];
  for (let one = 0; one < Number(pictures); one++) {
    const bytes = await make();
    const most = pick([10_485_760, 10_485_760, 10_485_760, 20_000, 4_000]);
    asked.push({ marks: marks(), width: 0, height: 0, most, picture: bytes.toString("base64") });
  }
  const own = rust(asked);
  const [apart, words, odd, sizes] = [[], new Map(), [], [0, 0]];
  for (const [index, { marks, most, picture }] of asked.entries()) {
    const other = await renderImageMarkup(Buffer.from(picture, "base64"), marks, most).then(
      ({ bytes, mimeType }) => ({ kind: mimeType, bytes }),
      (error) => ({ refused: error.message }),
    );
    const said = `${other.kind ?? other.refused} / ${own[index].kind ?? JSON.stringify(own[index])}`;
    words.set(said, (words.get(said) ?? 0) + 1);
    if (!other.bytes || !own[index].bytes) continue;
    const copy = Buffer.from(own[index].bytes, "base64");
    const [a, b] = await Promise.all([seen(other.bytes), seen(copy)]);
    if (a.info.width !== b.info.width || a.info.height !== b.info.height) {
      odd.push(`${a.info.width}x${a.info.height} and ${b.info.width}x${b.info.height}`);
      continue;
    }
    sizes[0] += other.bytes.length;
    sizes[1] += copy.length;
    let sum = 0;
    for (let at = 0; at < a.data.length; at++) sum += Math.abs(a.data[at] - b.data[at]);
    apart.push(sum / a.data.length);
  }
  const sorted = apart.sort((one, two) => one - two);
  const at = (share) => sorted[Math.floor((sorted.length - 1) * share)]?.toFixed(2);
  console.log(`${kind}: ${at(0.5)} apart, at most ${at(1)}, ${sizes.join("/")} bytes`);
  for (const [said, count] of words) console.log(`    ${count} ${said}`);
  if (odd.length) console.log(`    ${odd.length} of another size: ${odd.slice(0, 4)}`);
}
process.exit(different ? 1 : 0);
