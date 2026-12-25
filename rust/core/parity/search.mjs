// Asks TypeScript and Rust for the links in the same texts and for what a search finds there, and
// prints every difference.
//
//   cargo build -p rakazo-core --example search
//   node --import tsx core/parity/search.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { join } from "node:path";

const core = new URL("../../../packages/core/src/", import.meta.url).href;
const { escapeJsonSearchWildcards, extractLinksFromText, matchesSearchQuery, snippetAroundMatch } =
  await import(`${core}primitives/search.ts`);

const [built, rounds = "200000"] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
const opening = ["http://", "https://", "HTTP://", "hTTps://", "http:/", "ttp://", "httpſ://"];
const pieces = [
  ...opening,
  ...opening,
  ...[
    "a.example",
    "/b_c",
    "?q=1&r=%20",
    "#x",
    "日本",
    "カ",
    "한",
    "O’Connor",
    "é",
    "😀",
    "İ",
    "ẞ",
    "ﬀ",
  ],
  ...["(", ")", "[", "]", "((", "))", "()", "[]", "{", "}", "*", "**", "***", "\\", "`", "``", "_"],
  ...[".", ",", ";", ":", "!", "?", "...", "?!", "/", "|", "<", ">", '"', "'", "‘", "’", "“", "”"],
  ...["«", "»", "、", "。", "〈", "】", "（", "）", "！", "，", "：", "；", "？", "〇", "\u3012"],
  ...[" ", " ", " ", "  ", "\n", "\t", "\r\n", "\u00a0", "\u2028", "\ufeff", "\u0085", "\u200b"],
  ...[
    "word",
    "Word",
    "ΣΑΣ",
    "σας",
    "ς",
    "ΟΔΟΣ",
    "the",
    "lorem ipsum dolor sit amet ",
    "K",
    "ß",
    "SS",
  ],
  ...["\u0000", "\u001f", "%", "\u0307", "i\u0307", "ǅ", "ᾳ", "a".repeat(37), "😀".repeat(9)],
];
const words = (most) => Array.from({ length: 1 + below(most) }, () => pick(pieces)).join("");
const queries = [
  "word",
  "ipsum",
  "a",
  "i",
  "http",
  "σ",
  "ς",
  "ss",
  "😀",
  "%",
  "_",
  "\\",
  '"',
  " ",
  "",
];

const asked = [];
for (let round = 0; round < Number(rounds); round += 1) {
  const text = words(pick([3, 12, 60]));
  const from = below(text.length);
  const part = text.slice(from, from + 1 + below(6)).toWellFormed();
  asked.push([text, pick([pick(queries), part, part.toLowerCase(), part.toUpperCase()])]);
}
const { stdout, status, stderr } = spawnSync(join(built, "examples/search"), {
  input: asked.map((one) => JSON.stringify(one)).join("\n"),
  maxBuffer: 2 ** 31 - 1,
  encoding: "utf8",
});
if (status !== 0) throw new Error(`the example ended with ${status}: ${stderr}`);
const answers = stdout.trimEnd().split("\n");
let different = 0;
for (const [index, [text, query]] of asked.entries()) {
  const own = JSON.stringify([
    extractLinksFromText(text),
    matchesSearchQuery(query, text),
    snippetAroundMatch(text, query),
    escapeJsonSearchWildcards(query),
  ]);
  if (own === answers[index]) continue;
  different += 1;
  if (different <= 10)
    console.log(
      `DIFFERENT for ${JSON.stringify(text)} and ${JSON.stringify(query)}\n  typescript ${own}\n  rust       ${answers[index]}`,
    );
}
console.log(`${asked.length} texts, ${different} different`);
process.exit(different ? 1 : 0);
