// Has TypeScript and Rust draw the same bots, and prints every difference.
//
//   cargo build -p rakazo-images --example portraits
//   node --import tsx images/parity/portraits.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { workspace } from "../../api/parity/workspace.mjs";

const { notificationAvatarSource } = await workspace("@rakazo/core");
const { AVATAR_HATS, AVATAR_PROPS, BIRD_OUTFITS } = await workspace("@rakazo/contracts");

const [built, rounds = "20000"] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
const digits = (count, of = "0123456789abcdefghijklmnopqrstuvwxyz") =>
  Array.from({ length: count }, () => pick(of)).join("");
const hex = () => `#${digits(pick([3, 6, 6, 6, 5]), "0123456789abcdefABCDEF")}`;
const known = ["#A97EFE", "#8b5cf6", "#F97316", "#ff781c", "#ffffff", "#FFF", "#94A3B8", "#000000"];
const names = ["violet", "Emerald", "FORGE ORANGE", "Slate Silver", "none", ""];
const color = () => pick([hex, hex, () => pick(known), () => pick(names)])();
const worn = () =>
  pick([
    () => [pick(AVATAR_PROPS), pick(AVATAR_HATS), pick(BIRD_OUTFITS)].join("."),
    () => pick(["mail.none", "x.none.pilot", "none.rain.dj.x"]),
  ])();
const numbers = ["0", "7", "8", "00013", "9007199254740991", "9007199254740993", "", "x", "-1"];
const avatar = () =>
  pick([
    color,
    color,
    () => `${color()}::shape_${pick([`${below(20)}`, ...numbers, "1::shape_2"])}`,
    () => `${color()}::wear_${worn()}`,
    () => `${color()}::wear_${worn()}`,
    () => `${color()}::${pick([`wear_${worn()}::wear_${worn()}`, "later"])}`,
    () => `data:image/${pick(["png", "webp", "svg"])};base64,${pick(["AAAA", "AA==", "A=A", ""])}`,
  ])();
const id = () =>
  pick([() => `c${digits(24)}`, () => `c${digits(24)}`, () => pick(["", "é😀", "x", "\ufffd"])])();
const sets = ["organic", "graphic", "matte", "birds", "rakazo", "other", "", null];

const asked = Array.from({ length: Number(rounds) }, () => [
  ...[id(), avatar(), pick(sets), Math.random() < 0.5],
]);
const { stdout, status, stderr } = spawnSync(join(built, "examples/portraits"), {
  input: asked.map((one) => JSON.stringify(one)).join("\n"),
  maxBuffer: 2 ** 31 - 1,
  encoding: "utf8",
});
if (status !== 0) throw new Error(`the example ended with ${status}: ${stderr}`);
const answers = stdout.trimEnd().split("\n");
const DRAWN = "data:image/svg+xml,";
let different = 0;
const kinds = new Set();
for (const [index, [id, color, avatarSet, dark]] of asked.entries()) {
  const source = notificationAvatarSource({ id, color, avatarSet }, dark ? "dark" : "light");
  const own = source.startsWith(DRAWN)
    ? decodeURIComponent(source.slice(DRAWN.length))
    : `picture ${source.slice(source.indexOf(",") + 1)}`;
  kinds.add(own.replace(/#[0-9a-f]{3,6}/gi, ""));
  const answer = JSON.parse(answers[index]);
  if (own === answer) continue;
  different += 1;
  if (different <= 5)
    console.log(
      `DIFFERENT for ${JSON.stringify(asked[index])}\n  typescript ${own}\n  rust       ${answer}`,
    );
}
console.log(`${asked.length} portraits of ${kinds.size} kinds, ${different} different`);
process.exit(different ? 1 : 0);
