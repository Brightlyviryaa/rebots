// Has TypeScript and Rust choose the id and color of new bots beside the same others, with the
// same random numbers, and prints every difference.
//
//   cargo build -p rakazo-images --example bot_avatar
//   node --import tsx images/parity/bot_avatar.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { join } from "node:path";

const db = new URL("../../../packages/db/src/", import.meta.url).href;
const { chooseBotAvatar } = await import(`${db}bots/bot-avatar-choice.ts`);

const [built, rounds = "20000"] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
const digits = (count, of = "0123456789abcdefghijklmnopqrstuvwxyz") =>
  Array.from({ length: count }, () => pick(of)).join("");
const hex = () => `#${digits(pick([3, 6, 6, 6, 5]), "0123456789abcdefABCDEF")}`;
const known = ["#A97EFE", "#8b5cf6", "#f97316", "#FF781C", "#ffffff", "#10B981", "#94a3b8"];
const names = ["violet", "Emerald", "FORGE ORANGE", "gray", "Slate Silver", "none", ""];
const worn = ["mail.none.pilot", "none.beanie.dj", "mail.none", "x.none.pilot", "none.rain.dj.x"];
const color = () => pick([hex, () => pick(known), () => pick(known), () => pick(names)])();
const avatar = () =>
  pick([
    color,
    color,
    color,
    () => `${color()}::shape_${pick(["0", "9", "x", "", "1::shape_2"])}`,
    () => `${color()}::wear_${pick(worn)}`,
    () => `${color()}::${pick(["wear_none.none.dj::wear_none.none.dj", "later", "::shape_1"])}`,
    () => "data:image/png;base64,AAAA",
    () =>
      `/api/v1/bot-avatars/${digits(3)}/${digits(5)}/${digits(pick([32, 32, 31]), "0123456789abcdef")}`,
    () => `/api/v1/bot-avatars/a b/c/${"0".repeat(32)}`,
  ])();
const id = () => pick([() => `c${digits(24)}`, () => pick(["", "é😀", "x"])])();

const asked = Array.from({ length: Number(rounds) }, () => ({
  others: Array.from({ length: pick([0, 1, 3, 12, 40]) }, () => [id(), avatar()]),
  organic: Math.random() < 0.7,
  id: Math.random() < 0.3 ? `c${digits(24)}` : undefined,
  color: Math.random() < 0.2 ? avatar() : undefined,
  family: Math.random() < 0.2 ? below(10) : undefined,
  seed: below(2 ** 32),
  now: pick([Date.now(), 0, 36 ** 8 + 5, below(2 ** 40)]),
}));
const { stdout, status, stderr } = spawnSync(join(built, "examples/bot_avatar"), {
  input: asked
    .map(({ others, organic, id, color, family, seed, now }) =>
      JSON.stringify([others, organic, [id, color, family], seed, now]),
    )
    .join("\n"),
  maxBuffer: 2 ** 31 - 1,
  encoding: "utf8",
});
if (status !== 0) throw new Error(`the example ended with ${status}: ${stderr}`);
const answers = stdout.trimEnd().split("\n");
let different = 0;
for (const [index, { others, organic, color, seed, ...options }] of asked.entries()) {
  let state = seed;
  const random = () => {
    state = (Math.imul(state, 1_664_525) + 1_013_904_223) >>> 0;
    return state / 2 ** 32;
  };
  const existing = organic ? others.map(([id, color]) => ({ id, color })) : [];
  const avatarSet = organic ? "organic" : "matte";
  const chosen = chooseBotAvatar(existing, color, { ...options, random, avatarSet });
  const own = JSON.stringify([chosen.id, chosen.color]);
  if (own === answers[index]) continue;
  different += 1;
  if (different <= 10)
    console.log(
      `DIFFERENT for ${JSON.stringify(asked[index])}\n  typescript ${own}\n  rust       ${answers[index]}`,
    );
}
console.log(`${asked.length} avatars, ${different} different`);
process.exit(different ? 1 : 0);
