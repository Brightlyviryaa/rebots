// Asks TypeScript and Rust to sort the same failures of runs and prints every difference.
//
//   cargo build -p rakazo-core --example run_errors
//   node --import tsx core/parity/run_errors.mjs target/debug [rounds]
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const packages = new URL("../../../packages/", import.meta.url).href;
const NOW = Date.parse("2026-12-25T10:00:00Z");
// The shown text reads the clock itself.
Date.now = () => NOW;
const { normalizeRunError } = await import(`${packages}core/src/runs/run-error.ts`);
const { runFailureError } = await import(`${packages}core/src/messages/events.ts`);
const { providerRateLimitResetAt } = await import(`${packages}contracts/src/runs/runs.ts`);

const [built, rounds = "100000"] = process.argv.slice(2);
const below = (most) => Math.floor(Math.random() * most);
const pick = (items) => items[below(items.length)];
const maybe = (chance, value) => (Math.random() < chance ? value() : undefined);

// Every sentence of the sources and of their tests, and the pieces their patterns are made of.
const texts = new Set();
for (const file of [
  "core/src/runs/run-error.ts",
  "core/src/runs/run-error.test.ts",
  "core/src/runs/stuck-work.ts",
  "contracts/src/runs/runs.ts",
]) {
  const source = readFileSync(new URL(`${packages}${file}`), "utf8");
  for (const [whole] of source.matchAll(/"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'/g)) {
    try {
      texts.add(whole.startsWith("'") ? whole.slice(1, -1) : JSON.parse(whole));
    } catch {}
  }
  for (const [, pattern] of source.matchAll(/^\s*(?:\S.*)?\/(.{12,})\/[gim]*/gm))
    for (const piece of pattern.split(/[|()?:\\[\]^$+*{}]|\\b/))
      if (piece.length > 2) texts.add(piece);
}
const said = [...texts].filter(Boolean);
const words =
  `a the 1 429 500 daily weekly monthly limit quota credits key spend per day resets at on
  2026-12-31 2026-12-31T10:00Z 2027-02-30 2025-01-01 x-ratelimit-reset: 1798000000 1798000000000
  retry-after: 7200 "retry-after":"30" resets_in_seconds=90000 reset_after_seconds 99999999999999999
  openai OpenRouter anthropic_ rpm 😀 KEY ſpend auth invalid model .`.split(/\s+/);
const phrase = () => {
  const parts = Array.from({ length: 1 + below(3) }, () =>
    Math.random() < 0.7
      ? pick(said)
      : Array.from({ length: below(7) }, () => pick(words)).join(" "),
  );
  if (Math.random() < 0.15) parts.splice(below(parts.length + 1), 0, "x y ".repeat(below(120)));
  return parts.join(pick([" ", ". ", "\n", ""]));
};
const status = () =>
  pick([
    400, 401, 402, 403, 404, 408, 409, 410, 413, 422, 429, 429, 500, 502, 503, 504, 529, 200, 99,
  ]);
const value = () =>
  pick([phrase, status, () => `${status()}`, () => null, () => 4.5, () => "", () => true])();
const CODES = `context_length_exceeded max_tokens max_completion_tokens model insufficient_quota
  data_inspection_failed model_terms_required invalid_request_error request_too_large`.split(/\s+/);
const code = () => pick([() => pick(CODES), () => pick(CODES), value])();
const dates = [
  "2026-12-31",
  "2027-01-05T24:00Z",
  "2027-01-05T10:00:00.123Z",
  "2027-13-01",
  "2020-01-01",
];
const LISTED = {
  message: () => pick([phrase, phrase, () => JSON.stringify(envelope(1)), value])(),
  type: code,
  code: () => pick([code, status])(),
  status: () => pick([status, () => `${status()}`, value])(),
  param: code,
  httpCode: status,
  limit: () => pick(["daily", "Weekly", "x", null, 5]),
  reset: () => pick([...dates, 5]),
  reset_at: () => pick([...dates, null]),
  details: () => pick([value, () => [phrase()], () => ({ reason: phrase() })])(),
  metadata: () => ({
    ...(maybe(0.4, () => ({ raw: pick([phrase, value, () => envelope(2)])() })) ?? {}),
    ...(maybe(0.3, () => ({ limit_source: pick(["openrouter_key_limit", "account", "", 4]) })) ??
      {}),
    ...(maybe(0.3, () => ({ provider_name: pick(["Some", " ", 3]) })) ?? {}),
    ...(maybe(0.2, () => ({ limit: pick(["monthly", "x"]), reset: pick(dates) })) ?? {}),
    ...(maybe(0.2, () => ({ [phrase()]: value(), 7: "seven" })) ?? {}),
  }),
};
function envelope(depth = 0) {
  const made = {};
  for (const [name, make] of Object.entries(LISTED))
    if (Math.random() < (name === "message" ? 0.7 : 0.17)) made[name] = make();
  if (depth < 2 && Math.random() < 0.6) made.error = pick([() => envelope(depth + 1), value])();
  return made;
}
const failure = () => {
  const body = pick([phrase, phrase, () => JSON.stringify(envelope())])();
  const prefix = pick([
    ...["", "", "", " "].map((text) => () => text),
    ...[": ", " ", ":", ""].map((mark) => () => `${status()}${mark}`),
    () => `HTTP ${status()} `,
    () =>
      `${pick(["OpenAI", "Some 😀", "a".repeat(60), "a".repeat(61)])} API error (${status()}): `,
    () => `x error (${status()}): `,
  ])();
  return prefix + body;
};
const fallback = () =>
  JSON.stringify({
    modelFallbackVersion: pick([1, 1, 1, 2]),
    primaryError: failure(),
    backups: Array.from({ length: below(4) }, () => ({
      provider: "p",
      modelId: pick(["m", "m", "m", "m", 4]),
      status: pick(["failed", "skipped", "failed", "skipped", "failed", "x"]),
      reason: failure(),
      extra: 1,
    })),
  });
const asked = [
  ...said,
  ...Array.from({ length: Number(rounds) }, () => (Math.random() < 0.1 ? fallback() : failure())),
].map((one) => one.toWellFormed());
const { stdout } = spawnSync(join(built, "examples/run_errors"), {
  input: asked.map((one) => JSON.stringify([one, NOW])).join("\n"),
  maxBuffer: 1 << 30,
});
const answers = stdout.toString().trim().split("\n");
let different = asked.length - answers.length;
const kinds = {};
for (const [index, details] of asked.entries()) {
  const error = normalizeRunError(details, undefined, "en-US", NOW);
  const expected = JSON.stringify([
    error.summary,
    error.details,
    error.recovery ?? null,
    error.retryMayHelp ?? false,
    error.resetAt ?? null,
    error.kind ?? null,
    error.period ?? null,
    error.status ?? null,
    error.providerMessage ?? null,
    runFailureError({ type: "run.failed", payload: { error: details } }),
    providerRateLimitResetAt(details, NOW) ?? null,
  ]);
  const sort = error.kind ?? error.summary.replace(/^Your \w+( provider)?/, "");
  kinds[sort] = (kinds[sort] ?? 0) + 1;
  if (
    JSON.stringify(JSON.parse(expected.toWellFormed())) ===
    JSON.stringify(JSON.parse(answers[index] ?? "0"))
  )
    continue;
  different += 1;
  if (different < 8)
    console.log(`${JSON.stringify(details)}\n  ts ${expected}\n  rs ${answers[index]}`);
}
if (process.env.KINDS) console.log(kinds);
console.log(`${asked.length} failures, ${different} different`);
process.exit(different ? 1 : 0);
