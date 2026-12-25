// Asks TypeScript and Rust who owns the same addresses and prints every difference.
//
//   cargo build -p rakazo-core --example sites
//   node --import tsx core/parity/sites.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { domainToUnicode } from "node:url";

const core = new URL("../../../packages/core/src/", import.meta.url).href;
const { urlSite } = await import(`${core}primitives/egress.ts`);

const [built, rounds = "200000"] = process.argv.slice(2);
const list = readFileSync(new URL("../generated/suffixes.txt", import.meta.url), "utf8");
const suffixes = list
  .trim()
  .split("\n")
  .map((line) => line.split(" ")[0].replace("!", ""));
const pick = (items) => items[Math.floor(Math.random() * items.length)];
const labels = [
  "a",
  "www",
  "example",
  "b-c",
  "xn--p1ai",
  "com",
  "co",
  "github",
  "1",
  "0x7f",
  "bücher",
];
const odd = [
  "",
  ".",
  "..",
  " ",
  "_",
  "%41",
  "[::1]",
  "[::ffff:1.2.3.4]",
  "127.0.0.1",
  "1.2.3",
  "256.1.1.1",
  "例え",
];
const host = () => {
  const parts = Array.from({ length: Math.floor(Math.random() * 4) }, () =>
    Math.random() < 0.05 ? pick(odd) : pick(labels),
  );
  const suffix = Math.random() < 0.9 ? pick(suffixes) : pick([...labels, ...odd, "unlisted"]);
  return [...parts, suffix.replaceAll("*", () => pick(labels))].join(".");
};
const address = () => {
  const scheme =
    Math.random() < 0.95 ? pick(["https://", "http://", "HTTPS://"]) : pick(["", "ftp://"]);
  const user = Math.random() < 0.05 ? "u:p@" : "";
  const name = Math.random() < 0.1 ? host().toUpperCase() : host();
  return `${scheme}${user}${name}${pick(["", "", ".", ":80", "/a?b#c", ".."])}`;
};
const asked = Array.from({ length: Number(rounds) }, address);
const { stdout } = spawnSync(join(built, "examples/sites"), {
  input: asked.map((one) => JSON.stringify(one)).join("\n"),
  maxBuffer: 1 << 30,
});
const answers = stdout.toString().trim().split("\n").map(JSON.parse);
/**
 * Whether a name mixes a right-to-left label with one that starts with a digit. Browsers and Rust
 * read no address in it, as the standard says; Node does.
 */
const mixed = (address) => {
  const name = domainToUnicode(new URL(address).hostname).split(".");
  const rightToLeft = /[\p{Script=Arabic}\p{Script=Hebrew}]/u;
  return (
    name.some((label) => rightToLeft.test(label)) && name.some((label) => !/^\p{L}/u.test(label))
  );
};
let different = asked.length - answers.length;
for (const [index, one] of asked.entries()) {
  const site = urlSite(one) ?? null;
  if (site === answers[index]) continue;
  if (site && !answers[index] && mixed(one)) continue;
  different += 1;
  if (different < 20) console.log(JSON.stringify(one), site, answers[index]);
}
console.log(`${asked.length} addresses, ${different} different`);
process.exit(different ? 1 : 0);
