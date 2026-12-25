// Asks TypeScript and Rust for the text shown for the same Markdown and prints every difference.
//
//   cargo build -p rakazo-core --example visible_text
//   node --import tsx core/parity/visible_text.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { join } from "node:path";

const core = new URL("../../../packages/core/src/", import.meta.url).href;
const { visibleTextFromMarkdown } = await import(`${core}messages/message-quote.ts`);

const [built, rounds = "200000"] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
/** What means something to one pass or another, next to what does not. */
const pieces = [
  ...[
    "    ",
    "\n    ",
    "\n\n    ",
    "\u200b",
    "\u061c",
    "[^1]",
    "[^é]",
    "\n[^1]: ",
    "\n\n[^É]: x\n",
  ],
  ...[
    "[a]",
    "\n[a]: /b\n",
    "[a][]",
    "[c][a]",
    "![a]",
    "~~~\n",
    "  \n",
    "\\\n",
    "|\n",
    "\n|---|---|\n",
  ],
  ...[
    "<img alt='q&amp;w' src=x>",
    "<IMG ALT=k>",
    "<br>",
    "http://e.example/a_b",
    "www.e.example",
    "==",
  ],
  ...["a", "b1", "word", "é", "ﬀ", "٣", "\u0301", "😀", "·", " ", " ", " ", "  ", "\t", "\u00a0"],
  ...["\n", "\n", "\n\n", "\r\n", "\r", "\u2028", "\u2029", "\ufeff", "\u0085", "\ue000"],
  ...["\ue0001\ue000", "\ue0000\ue000", "\ue00099999999999999999999\ue000", "\\", "\\*", "\\`"],
  ...[
    "*",
    "**",
    "***",
    "_",
    "__",
    "~~",
    "~",
    "`",
    "``",
    "```",
    "````",
    "~~~",
    "```js\n",
    "\n```\n",
  ],
  ...[
    "#",
    "# ",
    "## ",
    " #",
    " ##\n",
    "\n###### ",
    "####### ",
    "> ",
    ">",
    "- ",
    "+ ",
    "* ",
    "1. ",
    "12) ",
  ],
  ...[
    "[ ] ",
    "[x]",
    "- [X] ",
    "---",
    "\n***\n",
    "___",
    "|",
    "| a | b |\n",
    "|---|:-:|\n",
    "a | b\n-|-\n",
  ],
  ...[
    "[",
    "]",
    "(",
    ")",
    "![",
    "](",
    "[a](b)",
    "![c](d(e))",
    "[[x](y)](z)",
    "<",
    ">",
    "</b>",
    "<br/>",
  ],
  ...['<a href="x>y">', "<b class='", "<!--", "-->", "<!x", "<i j", "<https://e.example/a_b>"],
  ...[
    "<a@b.example>",
    "<é@b.c>",
    "<@b.c>",
    "<x:",
    "<ab:\\*>",
    "&amp;",
    "&#x41;",
    "&#0;",
    "&#XE000;",
  ],
  ...[
    "&NBSP;",
    "&#55296;",
    "&#99999999999;",
    "&lt",
    "&",
    ";",
    ":",
    "@",
    ".",
    "=",
    "/",
    '"',
    "'",
    "!",
  ],
];
const text = () => Array.from({ length: 1 + below(24) }, () => pick(pieces)).join("");
const asked = Array.from({ length: Number(rounds) }, text);
const { stdout } = spawnSync(join(built, "examples/visible_text"), {
  input: asked.map((one) => JSON.stringify(one)).join("\n"),
  maxBuffer: 1 << 30,
});
const answers = stdout.toString().trim().split("\n").map(JSON.parse);
let different = asked.length - answers.length;
for (const [index, one] of asked.entries()) {
  const plain = visibleTextFromMarkdown(one);
  if (plain === answers[index]) continue;
  different += 1;
  if (different < 10)
    console.log(JSON.stringify([one, plain, answers[index]].map((text) => text?.slice(-300))));
}
console.log(`${asked.length} texts, ${different} different`);
process.exit(different ? 1 : 0);
