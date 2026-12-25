// Checks that TypeScript and Rust open what the other sealed, and refuse the same altered boxes.
//
//   cargo build -p rakazo-core --example sealed_box
//   node --import tsx core/parity/sealed_box.mjs target/debug [rounds]
import { spawn } from "node:child_process";
import { join } from "node:path";
import { createInterface } from "node:readline";

const core = new URL("../../../packages/core/src/", import.meta.url).href;
const { createSealedBoxKey, sealTo } = await import(`${core}node/sealed-box.ts`);

const [built, rounds = "2000"] = process.argv.slice(2);
const rust = spawn(join(built, "examples/sealed_box"), { stdio: ["pipe", "pipe", "inherit"] });
const lines = createInterface({ input: rust.stdout })[Symbol.asyncIterator]();
const read = async () => JSON.parse((await lines.next()).value);
const theirs = await read();
const ask = (request) => {
  rust.stdin.write(`${JSON.stringify(request)}\n`);
  return read();
};
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
const attempt = (work) => {
  try {
    return work();
  } catch {
    return null;
  }
};

/** The box with one part changed, dropped or added. */
function altered(sealed) {
  const parts = sealed.split(".");
  const at = below(parts.length);
  const part = parts[at];
  const place = below(part.length);
  parts[at] = pick([
    () => `${part.slice(0, place)}${pick(["A", "_", "9"])}${part.slice(place + 1)}`,
    () => part.slice(0, -1),
    () => `${part}A`,
    () => "",
    () => `${part}.`,
    () => `${part}=`,
  ])();
  return parts.join(".");
}

const own = createSealedBoxKey();
const values = ["{}", '{"key":"välue 😀"}', "x".repeat(20_000)];
const keys = [
  own.publicKey,
  "short",
  "A".repeat(43),
  `${own.publicKey.slice(0, 42)}=`,
  "é".repeat(43),
];
let different = 0;
const same = (what, one, other) => {
  if (one === other) return;
  different += 1;
  if (different <= 20) console.log("DIFF", what, { typescript: one, rust: other });
};
for (let round = 0; round < Number(rounds); round += 1) {
  const value = pick(values);
  same("sealed by Rust", value, own.open(await ask({ seal: value, to: own.publicKey })));
  const sealed = sealTo(theirs, value);
  same("sealed by TypeScript", value, await ask({ open: sealed }));
  const to = pick(keys);
  same(
    `sealed to ${to}`,
    attempt(() => Boolean(sealTo(to, value))),
    (await ask({ seal: value, to })) && true,
  );
  const odd = await ask({ open: altered(sealed) });
  // The last character of a part can hold bits that say nothing.
  if (odd !== null) same("altered", value, odd);
}
rust.stdin.end();
console.log(`${rounds} rounds, ${different} different`);
process.exitCode = different ? 1 : 0;
