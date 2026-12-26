// Asks TypeScript and Rust which icons the same pages declare, and whose icon the same addresses
// have, and prints every difference.
//
//   cargo build -p rakazo-core --example declared_icons
//   node --import tsx core/parity/declared_icons.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { join } from "node:path";

const web = new URL("../../../packages/adapters/src/web/favicon.ts", import.meta.url).href;
const { faviconOrigin, iconCandidates } = await import(web);

const [built, rounds = "20000"] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];

const RELS = ["icon", "shortcut icon", "SHORTCUT ICON", "Icon", "apple-touch-icon", "mask-icon"];
const MORE = ["apple-touch-icon-precomposed", "stylesheet", "icon\u00a0x", " icon\n", "", "icons"];
const HREFS = [
  ...["/a.png", "b.ico", "../c.png", "//cdn.example.net/d.png", "https://x.test/e", "?q=1", "#f"],
  ...["", "  ", " /g.png\n", "data:image/png;base64,AA", "javascript:0", "/h.svg", "/I.SVG?x=1"],
  ...["http://[", "/j.svgz", "&amp;k=&lt;", "/&eacute;.png", "/é.png", "/a b.png", "/%2e%2e/m"],
];
const TYPES = ["image/png", "image/svg+xml", "IMAGE/SVG", "", "x"];
const quoted = (value) =>
  pick([(it) => `"${it}"`, (it) => `'${it}'`, (it) => it.replace(/[\s"'>]/g, "")])(value);
const link = () => {
  const parts = [
    `rel=${quoted(pick([...RELS, ...RELS, ...MORE]))}`,
    Math.random() < 0.95 ? `href=${quoted(pick(HREFS))}` : "",
    Math.random() < 0.3 ? `type=${quoted(pick(TYPES))}` : "",
    Math.random() < 0.1 ? "REL=icon" : "",
    Math.random() < 0.1 ? `xlink:href=${quoted("/x.png")}` : "",
  ];
  const name = pick(["link", "link", "link", "LINK", "links"]);
  return `<${name} ${parts.sort(() => Math.random() - 0.5).join(" ")}${pick([">", "/>", " >", ""])}`;
};
const base = () => `<base ${pick(["", `href=${quoted(pick(HREFS))}`, "target=x"])}>`;
// No `select`: TypeScript's reader still drops most of what is in one, which browsers stopped doing.
const AROUND = [
  ...["head", "body", "html", "table", "tr", "td", "option", "template", "noscript"],
  ...["title", "textarea", "script", "style", "svg", "math", "title", "p", "b", "a", "form", "div"],
  ...["iframe", "noframes", "frameset", "caption", "colgroup", "button", "foreignObject", "mtext"],
];
const mark = () => pick([() => `<${pick(AROUND)}>`, () => `</${pick(AROUND)}>`])();
const OTHER = [
  "<!doctype html>",
  "<!-- ",
  " -->",
  "<![CDATA[",
  "]]>",
  "text",
  "\0",
  "<",
  "&",
  "</",
];
const page = () =>
  Array.from({ length: 1 + below(14) }, () =>
    pick([link, link, mark, mark, base, () => pick(OTHER)])(),
  ).join("");
const PAGES = ["https://example.com/", "http://example.com/a/b?c#d", "https://www.x.test/dir/"];

const NAMES = [
  "example.com",
  "docs.example.com",
  "a.b.github.io",
  "a.b.co.uk",
  "co.uk",
  "localhost",
  "1.2.3.4",
  "[::1]",
  "é.fr",
];
const address = () => {
  const start = pick(["https://", "http://", "HTTPS://", "ftp://", "https:/", ""]);
  return `${start}${pick(["", "", "", "u@", "u:p@"])}${pick(NAMES)}${pick(["", "", ":443", ":80", ":81", "."])}${pick(["", "", "/", "/a", "?", "#", "?q", " "])}`;
};
const asked = Array.from({ length: Number(rounds) }, () =>
  Math.random() < 0.9 ? [pick(PAGES), page()] : [address(), null],
);
const { stdout, status, stderr } = spawnSync(join(built, "examples/declared_icons"), {
  input: asked.map((one) => JSON.stringify(one)).join("\n"),
  maxBuffer: 1 << 30,
  encoding: "utf8",
});
if (status !== 0) throw new Error(`the example ended with ${status}: ${stderr}`);
const answers = stdout.trimEnd().split("\n");
let different = asked.length - answers.length;
let found = 0;
for (const [index, [url, html]] of asked.entries()) {
  const own = html === null ? (faviconOrigin(url) ?? null) : await iconCandidates(html, url);
  if (own?.length) found += 1;
  if (JSON.stringify(own) === answers[index]) continue;
  different += 1;
  if (different < 12)
    console.log(JSON.stringify([url, html]), "\n ", JSON.stringify(own), "\n ", answers[index]);
}
console.log(`${asked.length} questions, ${found} with an answer, ${different} different`);
process.exit(different ? 1 : 0);
