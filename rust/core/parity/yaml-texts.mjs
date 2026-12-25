// Makes up YAML, right and wrong, for the comparisons in this folder.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export const root = fileURLToPath(new URL("../../../", import.meta.url));

export const below = (most) => Math.floor(Math.random() * most);
export const pick = (items) => items[below(items.length)];

export const scalars = [
  ...["name", "description", "a", "b", "key", "2", "10", "01", "4294967295", "日本", "😀", "x y"],
  ...["null", "~", "true", "FALSE", "0o17", "0xFF", "1.5", "-0", "+12", "1e3", ".5", "5.", ".inf"],
  ...["-.INF", ".nan", "1e400", "123456789012345678901234567890", "0x1fffffffffffffffff", "1_000"],
  ...["--", "---x", "...", "a:b", "a#b", "a #b", "http://x.example/?a=b", "it's", 'say "hi"', "'"],
  ...["''", '""', "'it''s'", '"a\\nb"', '"\\u00e9\\x41\\U0001F600"', '"\\ud83d\\ude00"', '"\\q"'],
  ...[
    "'open",
    '"open',
    '"a\n  b"',
    "'a\n\n  b'",
    '"a \\\n  b"',
    "%x",
    "@x",
    "`x`",
    "\\d",
    "\u2028x",
  ],
];
const signs = [
  ...[": ", ":", ":\n", "- ", "-", "? ", "\n", "\n\n", "\r\n", " ", "  ", "    ", "\t", ", ", ","],
  ...["[", "]", "{", "}", "[]", "{}", "&a ", "*a", "&b ", "*b", "&", "*", "!x ", "!!str ", "! "],
  ...[
    "!!int ",
    "!!map ",
    "!!seq ",
    "!<!x> ",
    "!e!x ",
    "|\n",
    ">\n",
    "|-\n",
    ">+\n",
    "|2\n",
    "| x\n",
  ],
  ...["#", "# c", " # c\n", "#\n", "---\n", "--- ", "...\n", "%TAG !e! tag:e,1:\n", "%YAML 1.2\n"],
  ...["%FOO\n", "%YAML 3\n", '"', "'", "\\", "\ufeff", "\u0001", "\u0085", "<<: "],
];
export const soup = () =>
  Array.from({ length: 1 + below(pick([3, 8, 20])) }, () => pick(pick([scalars, signs]))).join("");

/** A text that is mostly right, with some mistakes. */
export function block(indent, depth) {
  const pad = " ".repeat(indent);
  const lines = [];
  const isList = below(3) === 0;
  for (let count = 1 + below(4); count > 0; count -= 1) {
    const head = isList
      ? "- "
      : `${pick([...scalars, "name", "k1", "k2", "k3"])}${pick([":", ":", ":", " :"])}`;
    const props = pick(["", "", "", "", "&a ", "&b ", "!!str ", "!x "]);
    const kind = below(9);
    let value;
    if (kind < 4) value = ` ${props}${pick(scalars)}`;
    else if (kind === 4) value = ` ${props}${flow(2)}`;
    else if (kind === 5) value = ` ${pick(["*a", "*b"])}`;
    else if (kind === 6) {
      const inner = " ".repeat(indent + 1 + below(4));
      const text = Array.from({ length: 1 + below(5) }, () =>
        pick(["", "", " ", `${inner}${pick(scalars)}`, `${inner}  more`, `${inner}\ttab`, "\t"]),
      );
      value = ` ${props}${pick(["|", ">", "|-", ">-", "|+", ">+", "|2", ">1-"])}${pick(["", "", " # c", " "])}\n${text.join(pick(["\n", "\n", "\r\n"]))}`;
    } else if (kind === 7) value = "";
    else
      value =
        depth > 0
          ? `${props ? ` ${props}` : ""}\n${block(indent + pick([1, 2, 2, 2, 4]), depth - 1)}`
          : " x";
    lines.push(`${pad}${isList ? head.trimEnd() : head}${value}`);
    if (below(12) === 0) lines.push(pick(["", "# note", `${pad}# note`, "   ", "\t"]));
  }
  return lines.join(pick(["\n", "\n", "\n", "\r\n"]));
}
function flow(depth) {
  const part = () =>
    depth > 0 && below(3) === 0 ? flow(depth - 1) : pick([...scalars, "*a", "&a x"]);
  const parts = Array.from({ length: below(4) }, () =>
    pick([part, part, () => `${part()}: ${part()}`, () => `? ${part()}`, () => `${part()}:`])(),
  );
  const text = parts.join(pick([", ", ",", ",\n  ", " , # c\n  "]));
  return pick([
    (one) => `[${one}]`,
    (one) => `{${one}}`,
    (one) => `{ ${one} }`,
    (one) => `[${one}`,
  ])(text);
}
export function broken(text) {
  let changed = text;
  for (let count = below(3); count > 0; count -= 1) {
    const at = below(changed.length + 1);
    changed = changed.slice(0, at) + pick([...signs, ""]) + changed.slice(at + below(4));
  }
  return changed;
}

/** What is in the skills of this repository. */
function* skills(folder) {
  for (const entry of readdirSync(folder, { withFileTypes: true })) {
    if (entry.isDirectory()) yield* skills(join(folder, entry.name));
    else if (entry.name === "SKILL.md")
      yield readFileSync(join(folder, entry.name), "utf8").split(/^---$/m)[1] ?? "";
  }
}
export const real = [...skills(join(root, ".agents"))];
