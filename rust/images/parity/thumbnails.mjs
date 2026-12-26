// Has TypeScript and Rust draw the same bots small and compares the pictures. They are not the
// same bytes, so this says how much they look alike and how large they are.
//
//   cargo build -p rakazo-images --example thumbnails
//   node --import tsx images/parity/thumbnails.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { join } from "node:path";
import { workspace } from "../../api/parity/workspace.mjs";

const { notificationIdentity } = await workspace("@rakazo/adapters");
const { AVATAR_HATS, AVATAR_PROPS, BIRD_OUTFITS } = await workspace("@rakazo/contracts");
const adapters = new URL("../../../packages/adapters/package.json", import.meta.url);
const sharp = createRequire(adapters)("sharp");

const [built, rounds = "200"] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
const id = () => `c${Array.from({ length: 24 }, () => below(36).toString(36)).join("")}`;
const colors = ["#A97EFE", "#00C972", "#FF781C", "#1CC3B0", "#2A92FE", "#FFFFFF", "#123456"];
const worn = () => [pick(AVATAR_PROPS), pick(AVATAR_HATS), pick(BIRD_OUTFITS)].join(".");
const encode = (image, kind) => image[kind]({ quality: 80 }).toBuffer();

/** A photo with soft shapes, in any of the kinds an avatar may have. */
async function photo() {
  const [width, height] = [120 + below(300), 120 + below(300)];
  const blob = () =>
    `<circle cx="${below(width)}" cy="${below(height)}" r="${20 + below(80)}" fill="${pick(colors)}" opacity=".7"/>`;
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}">${Array.from({ length: 9 }, blob).join("")}</svg>`;
  const image = sharp(Buffer.from(svg)).blur(4);
  const kind = pick(["png", "jpeg", "webp", "gif"]);
  if (kind === "jpeg") image.withMetadata({ orientation: 1 + below(8) });
  return `data:image/${kind};base64,${(await encode(image, kind)).toString("base64")}`;
}

const sets = {
  body: async () => [id(), pick(colors), "organic"],
  shape: async () => [id(), `${pick(colors)}::shape_${below(8)}`, "organic"],
  logo: async () => [id(), pick(colors), "rakazo"],
  mascot: async () => [id(), `${pick(colors)}::wear_${worn()}`, pick(["graphic", "matte"])],
  bird: async () => [id(), `${pick(colors)}::wear_${worn()}`, "birds"],
  photo: async () => [id(), await photo(), "organic"],
};
const asked = [];
for (const [kind, make] of Object.entries(sets))
  for (let one = 0; one < Number(rounds); one++) asked.push([kind, await make()]);
const started = performance.now();
const { stdout, status, stderr } = spawnSync(join(built, "examples/thumbnails"), {
  input: asked.map(([, look]) => JSON.stringify(look)).join("\n"),
  maxBuffer: 2 ** 31 - 1,
  encoding: "utf8",
});
if (status !== 0) throw new Error(`the example ended with ${status}: ${stderr}`);
const took = performance.now() - started;
const answers = stdout.trimEnd().split("\n");

/** The picture as large as both are compared at, on white. */
const seen = (base64) =>
  sharp(Buffer.from(base64, "base64"))
    .flatten({ background: "white" })
    .resize(96, 96)
    .removeAlpha()
    .raw()
    .toBuffer();
const widthOf = async (base64) =>
  base64 ? (await sharp(Buffer.from(base64, "base64")).metadata()).width : 0;
/** The average difference of a channel, of 255. */
async function apart(one, two) {
  const [a, b] = await Promise.all([seen(one), seen(two)]);
  return a.reduce((sum, value, index) => sum + Math.abs(value - b[index]), 0) / a.length;
}

const nothing = () => ({ apart: [], widths: {}, large: [0, 0], failed: 0 });
const results = Object.fromEntries(Object.keys(sets).map((kind) => [kind, nothing()]));
for (const [index, [kind, [id, color, avatarSet]]] of asked.entries()) {
  const own = await notificationIdentity({ id, name: "Bot", color, avatarSet });
  const [small, large] = JSON.parse(answers[index]);
  const result = results[kind];
  if (!small || !own.avatar) {
    result.failed += 1;
    if (Boolean(small) !== Boolean(own.avatar)) console.log("ONLY ONE", kind, color.slice(0, 60));
    continue;
  }
  const widths = `${await widthOf(own.avatar)}/${await widthOf(small)}`;
  result.widths[widths] = (result.widths[widths] ?? 0) + 1;
  result.large[0] += own.avatarLarge ? 1 : 0;
  result.large[1] += large ? 1 : 0;
  result.apart.push(await apart(own.avatar, small));
}
for (const [kind, { apart, widths, large, failed }] of Object.entries(results)) {
  const sorted = apart.sort((a, b) => a - b);
  const at = (share) => sorted[Math.floor((sorted.length - 1) * share)]?.toFixed(1);
  console.log(
    `${kind}: ${at(0.5)} apart, at most ${at(1)}; widths ${JSON.stringify(widths)}; large ${large.join("/")}; none ${failed}`,
  );
}
console.log(`${asked.length} drawn in ${Math.round(took)} ms`);
