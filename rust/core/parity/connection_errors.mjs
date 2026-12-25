// Asks TypeScript and Rust to hide the credentials in the same messages and prints every
// difference.
//
//   cargo build -p rakazo-core --example connection_errors
//   node --import tsx core/parity/connection_errors.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { join } from "node:path";

const core = new URL("../../../packages/core/src/", import.meta.url).href;
const { modelNameContainsSecret, sanitizeModelConnectionError } = await import(
  `${core}models/model-connection-error.ts`
);

const [built, rounds = "200000"] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
const words = `request failed with status 401 the model server invalid credentials is missing a
  Bearer bearer Basic Digest Token Negotiate LongSchemeX AWS4-HMAC-SHA256 ab Provided provided.
  api_key api-key apikey apiKey API_KEY x-api-key EXAMPLE_API_KEY tokens token password DB_PASSWORD
  passwd secret client_secret credential credentials Authorization Proxy-Authorization authorization
  authorization-x private_key subscription key key= access_token= null true ok ſecret toKen
  sk- sk-abcdefgh1234 sk-test-A1b2C3d4 A1b2C3d4 abcdefgh a1 x é 😀 İ ••• /models limit=10 v1`;
const marks = [
  ...[" ", " ", " ", " ", "  ", "\t", "\n", "\r\n", "\u00a0", "\u2028", ":", ": ", "=", " = ", ","],
  ...['"', '"', "'", "`", "\\", '\\"', '\\\\\\"', "{", "}", "[", "]", "(", ")", ".", ";", ">", "-"],
  ...["_", "/", "//", "://", "@", "?", "&", "#", "%", "%2F", "+", "[a]", "{}", "[]", '{"', '":"'],
];
const pieces = [...words.split(/\s+/), ...marks, ...marks];
const some = (most) => Array.from({ length: below(most) }, () => pick(pieces)).join("");
const secret = () => {
  const made = pick([
    () => some(4),
    () => `${pick(["Bearer", "Token", "x"])}${pick([" ", "\t", "  "])}${some(3)}`,
    () =>
      pick(["local", "Abcd", "a/b?c", "é1234", "key!*'", "A1b2C3d4 /%", "abcabcabcabc", "ßtrasse"]),
    () => `${some(4)}\n${"Zx9".repeat(6)}\r${some(3)}`,
  ])();
  // V8 takes a long s for an s where two credentials that start alike meet in one pattern, which
  // the standard does not.
  return pick([made, made, ` ${made} `]).replaceAll("ſ", "f");
};
const written = (secret) =>
  pick([
    () => secret,
    () => encodeURIComponent(secret),
    () => encodeURIComponent(secret).toLowerCase(),
    () => encodeURIComponent(secret).replaceAll("%20", "+"),
    () => JSON.stringify(secret).slice(1, -1),
    () => JSON.stringify(secret).slice(1, -1).replaceAll("/", "\\/"),
    () => secret.toUpperCase(),
    () => secret.slice(1) + secret,
  ])();
const question = () => {
  const known = Array.from({ length: below(3) }, secret);
  const parts = Array.from({ length: 1 + below(4) }, () =>
    known.length && Math.random() < 0.5 ? written(pick(known)) : some(12),
  );
  if (Math.random() < 0.002) parts.push(`api_key={"a":"${some(9)}${"xy ".repeat(700)}${some(9)}`);
  return [parts.join(pick(["", " ", ": "])).toWellFormed(), known.map((one) => one.toWellFormed())];
};
const asked = Array.from({ length: Number(rounds) }, question);
const { stdout } = spawnSync(join(built, "examples/connection_errors"), {
  input: asked.map((one) => JSON.stringify(one)).join("\n"),
  maxBuffer: 1 << 30,
});
const answers = stdout.toString().trim().split("\n").map(JSON.parse);
let different = asked.length - answers.length;
let hidden = 0;
for (const [index, [message, known]] of asked.entries()) {
  const shown = sanitizeModelConnectionError(message, known).toWellFormed();
  const expected = JSON.stringify([shown, modelNameContainsSecret(known)(message)]);
  if (shown !== message.trim()) hidden += 1;
  if (expected === JSON.stringify(answers[index])) continue;
  different += 1;
  if (different < 10) console.log(JSON.stringify([message, known]), expected, answers[index]);
}
console.log(`${asked.length} messages, ${hidden} with something hidden, ${different} different`);
process.exit(different ? 1 : 0);
