// Has TypeScript and Rust show how instructions changed and name the actions of runs, and prints
// every difference.
//
//   cargo build -p rakazo-core --example approvals
//   node --import tsx core/parity/approvals.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { workspace } from "../../api/parity/workspace.mjs";

const { instructionUpdateDiff } = await workspace("@rakazo/core");
const { approvalEffectKey } = await workspace("@rakazo/core/node/approval-effect-key");

const [built, rounds = "20000"] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
const many = (most, make) => Array.from({ length: below(most + 1) }, make);

const LINES = [
  "",
  "a",
  "b",
  "c",
  "a ",
  "Say hello",
  "key: [redacted]",
  "[redacted]",
  "é😀",
  "\u2028",
];
const lines = (most) => many(most, () => pick(LINES));
function changed(before) {
  const after = [...before];
  for (let left = below(6); left > 0; left -= 1)
    after.splice(below(after.length + 1), pick([0, 0, 1, 1, 2, 9]), ...lines(pick([0, 1, 1, 3])));
  return after;
}
const ends = () => pick(["\n", "\n", "\n", "\r\n", "\r"]);
function instructions() {
  const long = Math.random() < 0.02;
  const before = long ? Array.from({ length: 900 }, () => `${below(3)}`) : lines(pick([2, 10, 40]));
  const after = pick([changed, changed, changed, () => lines(long ? 700 : 20), (same) => same]);
  return [before.join(ends()), after(before).join(ends())];
}

const NAMES = ["a", "b", "B", "é", "😀", "\uffee", "1", "10", "2", "", "a b", "z\n", "__proto__x"];
const plain = () =>
  pick([
    () => pick(["", "x", '"', "\u2028", "é😀", "\u0001", "/"]),
    () => pick([0, -0, 1, -1, 1.5, 1e21, 1e-7, 123456789012, 0.1, 5e-324, 2 ** 53]),
    () => pick([true, false, null]),
  ])();
const value = (depth) =>
  depth === 0 || Math.random() < 0.4
    ? plain()
    : pick([() => many(3, () => value(depth - 1)), () => fields(depth - 1)])();
const fields = (depth) => Object.fromEntries(many(5, () => [pick(NAMES), value(depth)]));

const asked = Array.from({ length: Number(rounds) }, () =>
  Math.random() < 0.5 ? instructions() : ["run", pick(["send_email", "é"]), fields(4)],
);
const { stdout, status, stderr } = spawnSync(join(built, "examples/approvals"), {
  input: asked.map((question) => JSON.stringify(question)).join("\n"),
  maxBuffer: 2 ** 31 - 1,
  encoding: "utf8",
});
if (status !== 0) throw new Error(`the example ended with ${status}: ${stderr}`);
const answers = stdout.trimEnd().split("\n");
let different = 0;
for (const [index, question] of asked.entries()) {
  const own =
    question.length === 2 ? instructionUpdateDiff(...question) : approvalEffectKey(...question);
  const other = JSON.parse(answers[index]);
  if (own === other) continue;
  different += 1;
  if (different <= 10)
    console.log(
      `DIFFERENT for ${JSON.stringify(question)}\n  typescript ${JSON.stringify(own)}\n  rust       ${JSON.stringify(other)}`,
    );
}
console.log(`${asked.length} questions, ${different} different`);
process.exit(different ? 1 : 0);
