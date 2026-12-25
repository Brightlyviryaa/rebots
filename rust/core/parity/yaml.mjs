// Asks the JavaScript package and Rust to read the same YAML, right and wrong, and to write what
// they read, and prints every difference.
//
//   cargo build -p rakazo-core --example yaml
//   node core/parity/yaml.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { join } from "node:path";
import { below, block, broken, pick, real, root, soup } from "./yaml-texts.mjs";

const { parse, stringify } = createRequire(join(root, "packages/core/package.json"))("yaml");
process.on("warning", () => {});
process.removeAllListeners("warning");
process.emitWarning = () => {};

const [built, rounds = "100000"] = process.argv.slice(2);
/** Values to write, of every kind of text. */
const letters = [
  ..."ab:#-?'\"\\ \n\n\t,[]{}&*!|>%@`~.0",
  "---",
  "...",
  "é",
  "😀",
  "\u2028",
  "\u0007",
  "\u001b",
  "\r",
];
const anyText = () =>
  Array.from({ length: below(pick([3, 12, 60])) }, () => pick(letters)).join("");
const asYaml = () => {
  const entries = Array.from({ length: 1 + below(4) }, () => {
    const key = pick([
      JSON.stringify(anyText()),
      JSON.stringify(anyText()),
      JSON.stringify("k".repeat(1020 + below(10))),
    ]);
    return `${JSON.stringify(JSON.parse(key)).length > 1000 ? `? ${key}\n` : key}: ${JSON.stringify(anyText())}`;
  });
  return entries.join("\n");
};

const asked = [...real];
for (let round = 0; round < Number(rounds); round += 1) {
  const text = pick([
    soup,
    () => block(0, 3),
    () => broken(block(0, 3)),
    () => broken(pick(real) ?? ""),
    asYaml,
  ])();
  asked.push(text.toWellFormed());
}

function shown(value, inside = []) {
  if (value === null || typeof value === "boolean") return String(value);
  if (typeof value === "number") return Object.is(value, -0) ? "-0" : String(value);
  if (typeof value === "string") return JSON.stringify(value.toWellFormed());
  if (inside.includes(value)) return "<cycle>";
  const within = [...inside, value];
  if (Array.isArray(value)) return `[${value.map((one) => shown(one, within)).join(",")}]`;
  const entries = Object.entries(value);
  return `{${entries.map(([key, one]) => `${JSON.stringify(key.toWellFormed())}:${shown(one, within)}`).join(",")}}`;
}
function own(text) {
  let answer;
  let written = "";
  try {
    const value = parse(text, { maxAliasCount: 100, stringKeys: true, uniqueKeys: false });
    answer = shown(value);
    if (value && typeof value === "object" && !Array.isArray(value) && !answer.includes("<cycle>"))
      written = stringify(value, { indent: 2, lineWidth: 0 });
  } catch (error) {
    answer = `ERROR ${error.message.toWellFormed()}`;
  }
  let valid = true;
  try {
    parse(text);
  } catch {
    valid = false;
  }
  return JSON.stringify([answer, written, valid]);
}

const { stdout, status, stderr } = spawnSync(join(built, "examples/yaml"), {
  input: asked.map((one) => JSON.stringify(one)).join("\n"),
  maxBuffer: 2 ** 31 - 1,
  encoding: "utf8",
});
if (status !== 0) throw new Error(`the example ended with ${status}: ${stderr}`);
const answers = stdout.trimEnd().split("\n");
let different = 0;
let read = 0;
for (const [index, text] of asked.entries()) {
  const expected = own(text);
  if (!expected.startsWith('["ERROR')) read += 1;
  if (expected === answers[index]) continue;
  // Half of an emoji is an escape in JavaScript, and U+FFFD in Rust.
  if (/\\ud[89a-f]/.test(JSON.parse(expected)[1])) continue;
  different += 1;
  if (different <= 8)
    console.log(
      `DIFFERENT for ${JSON.stringify(text)}\n  javascript ${expected}\n  rust       ${answers[index]}`,
    );
}
console.log(`${asked.length} texts, ${read} of them read, ${different} different`);
process.exit(different ? 1 : 0);
