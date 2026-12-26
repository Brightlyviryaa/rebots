// Sends the same requests to the TypeScript API and to the Rust one in front of it, and prints
// every difference: answers, headers, log lines, signals to open apps and what is stored.
//
//   cargo build -p rakazo-api
//   DATABASE_URL=… DATABASE_MIGRATION_URL=… node --import tsx rust/api/parity/compare.mjs rust/target/debug [domain…]
//
// PARITY_ENV holds more settings for both, as JSON.
// Use a migrated database made for this: it adds people, Spaces and content and leaves them.
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, readdirSync, rmSync } from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";
import { start as providers } from "./providers.mjs";
import { AUTH_SECRET, ENCRYPTION_KEY, UPDATER, World } from "./world.mjs";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const { Client } = createRequire(`${root}packages/db/src/index.ts`)("pg");
const { DATABASE_URL: url, DATABASE_MIGRATION_URL: ownerUrl, PARITY_ENV = "{}" } = process.env;
const [built, ...asked] = process.argv.slice(2);
if (!url || !ownerUrl || !built)
  throw new Error("set DATABASE_URL and DATABASE_MIGRATION_URL, and name cargo's target folder");

// The digit keeps the start of an id from being the start of a word, which is indexed once.
const run = `0${randomBytes(3).toString("hex").slice(1)}`;
const sides = ["typescript", "rust"];
/** What the ids of one side's part of the contract start with. */
const tagOf = (side, index) => `${side[0]}${run}${index}x`;
// An outage takes most of a minute and everyone else's connections, and the others need stand-ins
// for services outside, so all are run by name.
const LIVE = [
  ...[
    "app-connections",
    "bot-imports",
    "suggested-apps",
    "favicons",
    "import-apps",
    "live-models",
    "messaging-apps",
    "messaging-platforms",
    "messaging-workspaces",
    "memory-providers",
    "model-probes",
    "near-memory",
    "phone-alerts",
    "plan-limits",
    "provider-logins",
  ],
  ...["plugins", "tool-accounts", "tool-servers", "tool-sign-ins", "tool-sources"],
];
/** The file of each part of the contract, by its name. */
const domains = new Map(
  readdirSync(new URL("domains/", import.meta.url), { recursive: true })
    .filter((file) => file.endsWith(".mjs"))
    .map((file) => [basename(file, ".mjs"), file]),
);
const files = [...domains.keys()].filter((domain) => ![...LIVE, "outage"].includes(domain));
const outside = asked.some((domain) => LIVE.includes(domain)) ? await providers() : {};
/** What a part of the contract can only be compared with. */
const settings = await Promise.all(
  asked.map(async (domain) => (await import(`./domains/${domains.get(domain)}`)).settings),
);
const ports = { typescript: 3951, rust: 3952 };
const data = mkdtempSync(join(tmpdir(), "rakazo-api-parity-"));
const env = {
  PATH: process.env.PATH,
  HOME: process.env.HOME,
  DATABASE_URL: url,
  BETTER_AUTH_SECRET: AUTH_SECRET,
  ENCRYPTION_KEY,
  API_URL: "http://127.0.0.1:3951",
  WEB_ORIGIN: "https://app.example",
  BETTER_AUTH_URL: "http://127.0.0.1:5173",
  RAKAZO_MIN_CLIENT_BUILD: "web=20260101000000",
  RAKAZO_EXTRA_AUTH_ORIGINS: "https://extra.example",
  TRUSTED_PROXIES: "127.0.0.1,::1",
  LOG_FORMAT: "json",
  SANDBOX_MAX_COMPUTERS_PER_USER: "5",
  NODE_ENV: "test",
  DATA_DIR: data,
  GIT_SHA: " parity-build ",
  RAKAZO_ADMIN_EMAILS: files
    .flatMap((_, index) => sides.map((side) => `${tagOf(side, index)}-CHIEF@example.com`))
    .join(", "),
  RAKAZO_UPDATER_URL: `${UPDATER.url}//`,
  RAKAZO_UPDATER_TOKEN: UPDATER.token,
  RAKAZO_LIVE_MODEL_CATALOG: "off",
  ...outside,
  ...Object.assign({}, ...settings),
  ...JSON.parse(PARITY_ENV),
};
const logs = { typescript: new Map(), rust: new Map() };
const children = [];

function start(side, command, args, extra) {
  const child = spawn(command, args, {
    cwd: root,
    env: { ...env, ...extra, API_PORT: String(ports[side]) },
    stdio: ["ignore", "pipe", "pipe"],
  });
  children.push(child);
  let rest = "";
  let ready;
  const started = new Promise((resolve, reject) => {
    ready = resolve;
    child.on("exit", (code) => reject(new Error(`the ${side} API ended with ${code}`)));
  });
  const read = (chunk) => {
    const lines = (rest + chunk).split("\n");
    rest = lines.pop();
    for (const line of lines) {
      if (!line.startsWith("{")) {
        if (line) console.error(`${side}: ${line}`);
        continue;
      }
      const event = JSON.parse(line);
      if (event.message === "api listening") ready();
      const id = event["request.id"];
      if (!id && event.level === "error") console.error(`${side}: ${line}`);
      if (!id) continue;
      if (!logs[side].has(id)) logs[side].set(id, []);
      logs[side].get(id).push(event);
    }
  };
  child.stdout.setEncoding("utf8").on("data", read);
  child.stderr.setEncoding("utf8").on("data", read);
  return started;
}
process.on("exit", () => {
  for (const child of children) child.kill("SIGKILL");
  rmSync(data, { recursive: true, force: true });
});

const owner = new Client({ connectionString: ownerUrl });
const listener = new Client({ connectionString: ownerUrl });
await Promise.all([
  owner.connect(),
  listener.connect(),
  start("typescript", "node", [
    ...["tsx", new URL("handoff.mjs", import.meta.url).href].flatMap((it) => ["--import", it]),
    "apps/api/src/index.ts",
  ]),
  start("rust", join(built, "rakazo-api"), [], { API_UPSTREAM: "http://127.0.0.1:3951" }),
]);
/** Each part of the contract gets its own two, so none trips over what another left. */
const worlds = {};
const signals = { typescript: [], rust: [] };
listener.on("notification", async ({ payload }) => {
  // A run that was just made is known by its Space.
  const { topic, payload: run } = JSON.parse(payload);
  const { rows } =
    topic === "runs:ready"
      ? await owner.query('SELECT "spaceId" FROM "runs" WHERE "id" = $1', [run])
      : { rows: [] };
  const known = `${payload}${rows[0]?.spaceId}`;
  for (const side of sides)
    if (worlds[side]?.marks.some((mark) => known.includes(mark))) signals[side].push(payload);
});
await listener.query("LISTEN rakazo_events");

/** `crossed` steps read what the other API wrote. */
const other = { typescript: "rust", rust: "typescript" };

function send(side, step) {
  const world = worlds[side];
  const input = typeof step.input === "function" ? step.input(world) : step.input;
  const body = step.body ?? (input === undefined ? undefined : JSON.stringify({ json: input }));
  const id = `parity-${run}-${step.number}-${side}`;
  const given = typeof step.headers === "function" ? step.headers(world) : (step.headers ?? {});
  const headers = { host: "api.example", "x-request-id": id, ...given };
  if (step.as) headers.cookie ??= world.cookie(step.as);
  if (body !== undefined) headers["content-type"] ??= "application/json";
  for (const name of Object.keys(headers)) if (headers[name] === null) delete headers[name];
  const path = step.address?.(world) ?? step.url ?? `/rpc/${step.call}`;
  return new Promise((resolve, reject) => {
    const request = http.request(
      {
        host: "127.0.0.1",
        port: ports[step.crossed ? other[side] : side],
        method: step.method ?? "POST",
        path,
        headers,
        agent: false,
      },
      (response) => {
        const chunks = [];
        const done = () =>
          resolve({
            id,
            status: response.statusCode,
            headers: response.headers,
            body: Buffer.concat(chunks).toString("utf8"),
            length: Buffer.concat(chunks).length,
          });
        response.on("data", (chunk) => {
          chunks.push(chunk);
          // A stream has no end of its own; what it starts with is enough.
          if (!String(response.headers["content-type"]).startsWith("text/event-stream")) return;
          response.removeAllListeners("error");
          response.on("error", () => {});
          response.destroy();
          done();
        });
        response.on("end", done);
        response.on("error", reject);
      },
    );
    request.on("error", (error) => resolve({ id, status: error.code, headers: {}, body: "" }));
    if (step.chunked) request.setHeader("transfer-encoding", "chunked");
    request.end(body);
  });
}

const HOP = ["connection", "keep-alive", "date", "transfer-encoding", "content-length"];
const OWN = ["traceparent", "x-request-id"];
function headersOf(world, headers) {
  const kept = Object.entries(headers).filter(([name]) => ![...HOP, ...OWN].includes(name));
  // Each world's cookies are signed for its own token.
  for (const pair of kept)
    if (pair[0] === "set-cookie")
      pair[1] = pair[1].map((cookie) => world.plain(cookie).replace(/\.[^.;]+;/, ".signature;"));
    else pair[1] = world.plain(pair[1]);
  return Object.fromEntries(kept.sort(([one], [two]) => (one < two ? -1 : 1)));
}
const LOGGED_ONCE = [
  "timestamp",
  "request.id",
  "trace.id",
  "span.id",
  "http.duration_ms",
  "ms",
  "db.pool.wait_ms",
  "connection.elapsed_ms",
  "model.read_ms",
  "model.sign_in.age_ms",
  "model.sign_in.elapsed_ms",
  "outage.ms",
  "outage.failures",
];
/** How long a send took, and what only the TypeScript API measures of it. */
const TIMING = /^run\.(received|send|pool|setup)_/;
const UNTOLD = [
  "Secret change notification failed",
  // The TypeScript API asks Telegram before that as well, and tells only its console.
  "best effort failed: resolve messaging link address",
];
/** Lines without what differs by nature: moments, ids, and how each language shows a failure. */
function linesOf(world, events = []) {
  const told = events.filter(({ message }) => !UNTOLD.includes(message));
  return told.map((event) => {
    const kept = Object.entries(event).filter(
      ([name]) => !LOGGED_ONCE.includes(name) && !TIMING.test(name),
    );
    const line = Object.fromEntries(kept.sort(([one], [two]) => (one < two ? -1 : 1)));
    if (line.error?.code?.startsWith("P20")) line.error = "refused by the database";
    if (/^[0-9A-Z]{5}$/.test(line.error?.code)) line.error = "refused by the database";
    if (line.error) line.error = line.error.message ?? line.error;
    // Zod's own account of it, or the name of the row.
    if (
      /^\[\s*\{|does not match its schema$|^Invalid answer at |^Integration provider configuration has no usable /.test(
        line.error,
      )
    )
      line.error = "refused by its schema";
    // The words of the program that reads the JSON.
    if (/^Unexpected (token|end)|^Expected .* in JSON at|at line \d+ column \d+$/.test(line.error))
      line.error = "not valid JSON";
    // Zod says it as JSON, the Rust API in a sentence.
    if (
      line.message === "personal Linq installation unreadable" &&
      !/^Encrypted|^not valid JSON$/.test(line.error)
    )
      line.error = "refused by its schema";
    // And of the one that writes headers.
    if (
      /^Cannot convert argument to a ByteString|^unicode code point out of range$/.test(line.error)
    )
      line.error = "not a header";
    // Each says in its own words why it cannot read a picture, or that an answer was cut off.
    if (line.message === "notification avatar") line.error = "not drawn";
    if (line.error === "error reading a body from connection") line.error = "terminated";
    if (line["error.stack"]) line["error.stack"] = line["error.stack"].split("\n")[0];
    return JSON.parse(world.plain(JSON.stringify(line)));
  });
}
/** Announces sealed values to a cache of remote ones, which the Rust API does not have. */
const announcesSecret = (payload) => JSON.parse(payload).topic === "secret-store-change";
const signalsOf = (side) =>
  signals[side]
    .filter((payload) => !announcesSecret(payload))
    .map((payload) => {
      const { id, ...rest } = JSON.parse(payload);
      return worlds[side].plain(JSON.stringify({ ...rest, id: typeof id }));
    })
    .sort();

let checks = 0;
let different = 0;
let heard = 0;
/** How many answers were more than a refusal. */
let done = 0;
function same(name, what, read) {
  checks += 1;
  const [typescript, rust] = sides.map((side) => JSON.stringify(read(side)));
  if (typescript === rust) return true;
  different += 1;
  let at = 0;
  while (typescript?.[at] === rust?.[at] && at < typescript?.length) at += 1;
  const from = at > 1_000 ? at - 200 : 0;
  const cut = (text) => (from ? "…" : "") + (text ?? "nothing").slice(from, from + 1_200);
  console.log(
    `DIFFERENT ${name}: ${what}\n  typescript ${cut(typescript)}\n  rust       ${cut(rust)}`,
  );
  return false;
}
const sorted = (value) => {
  if (Array.isArray(value)) return value.map((part) => JSON.stringify(sorted(part))).sort();
  if (!value || typeof value !== "object") return value;
  const parts = Object.entries(value).map(([key, part]) => [key, sorted(part)]);
  return Object.fromEntries(parts.sort(([one], [two]) => (one < two ? -1 : 1)));
};
async function until(ready, wait = 1_500) {
  const end = Date.now() + wait;
  while (!ready() && Date.now() < end) await new Promise((resolve) => setTimeout(resolve, 5));
}

async function table(world, name) {
  const { rows: columns } = await owner.query(
    "SELECT column_name FROM information_schema.columns WHERE table_schema = 'public' AND table_name = $1",
    [name],
  );
  const owners = [
    ...["spaceId", "userId", "organizationId", "createdByUserId", "actorId"],
    ...["pageId", "requesterId"],
  ];
  const scoped = owners.filter((key) => columns.some((column) => column.column_name === key));
  return found(
    world,
    `SELECT to_jsonb(t) AS row FROM "${name}" t WHERE ${scoped.map((key) => `"${key}" LIKE $1`).join(" OR ")}`,
  );
}

/** Rows a statement finds by what the world's ids start with, which is `$1`. */
async function found(world, sql) {
  const { rows } = await owner.query(sql, [`${world.tag}%`]);
  return rows
    .map(({ row }) => {
      // Each Space has its own key, so only how much was indexed can be compared.
      if (row.searchTokens) row.searchTokens = row.searchTokens.length;
      return world.plain(JSON.stringify(row).replace(/(rkz1|v2):[^"]*/g, "<sealed>"), false);
    })
    .sort();
}

let number = 0;
async function runStep(domain, step) {
  number += 1;
  step.number = number;
  const name = `${domain} ${step.name ?? step.call ?? step.url}`;
  if (step.before) for (const side of sides) await step.before(worlds[side]);
  // What a whole server lists has both worlds in it.
  const shown = (side, text) =>
    worlds[side]
      .plain(step.serverWide ? text.replaceAll(worlds[other[side]].tag, "world") : text)
      .replace(step.drawn || /$^/, "<drawn>")
      .replace(/(?<="remainingMs":)[1-9]\d*/g, (left) => `<${Math.ceil(left / 10_000)}0 s>`);
  const answers = {};
  for (const side of sides) {
    // What a whole server has one of is put back between the two.
    await step.each?.(worlds[side]);
    answers[side] = await send(side, step);
    await step.leaves?.(worlds[side]);
  }
  same(name, "status", (side) => answers[side].status);
  if (answers.rust.status === 200) done += 1;
  same(name, "body", (side) => {
    const body = shown(side, answers[side].body);
    if (!step.unordered) return body;
    // An id is named by where it first showed up, so rows in another order name theirs otherwise.
    const { json } = JSON.parse(body.replace(/<id \d+>/g, "<id>"));
    return typeof json === "string" ? json.split(/\n+/).filter(Boolean).sort() : sorted(json);
  });
  same(name, "headers", (side) => headersOf(worlds[side], answers[side].headers));
  if (step.save)
    for (const side of sides) {
      const answer = JSON.parse(answers[side].body);
      step.save(worlds[side], answer.json ?? answer);
    }
  const native = !step.crossed && (step.native ?? true);
  const finished = (side) =>
    logs[side].get(answers[side].id)?.some((event) => event.message === "http.request.completed");
  if (native) {
    await until(() => sides.every(finished));
    // What a call leaves running is logged after its answer.
    if (step.goesOn) await new Promise((resolve) => setTimeout(resolve, step.goesOn));
    same(name, "log", (side) => {
      const lines = linesOf(worlds[side], logs[side].get(answers[side].id));
      const logged = lines.map((line) => JSON.stringify(line));
      // The Rust API opens a secret once where the TypeScript API opens it again.
      const texts = step.rereads ? [...new Set(logged)] : logged;
      if (!step.unorderedLog) return shown(side, texts.join("\n"));
      // What a call does side by side is logged in no order, and lines after an error say so.
      const bare = texts.map((text) => text.replace('"error.reported":true,', ""));
      return shown(side, bare.sort().join("\n"));
    });
  }
  if (!step.crossed) checks += 1;
  const forwarded = !step.crossed && logs.typescript.has(answers.rust.id);
  if (!step.crossed && typeof answers.rust.status === "number" && forwarded === native) {
    different += 1;
    console.log(`DIFFERENT ${name}: ${forwarded ? "passed on to" : "not passed on to"} Node`);
  }
  if (step.after) await step.after(worlds.rust);
  await until(() => JSON.stringify(signalsOf("rust")) === JSON.stringify(signalsOf("typescript")));
  same(name, "signals", signalsOf);
  heard += signals.rust.length;
  for (const side of sides) signals[side].length = 0;
}

for (const [index, domain] of (asked.length ? asked : files.sort()).entries()) {
  for (const side of sides) {
    worlds[side] = new World(tagOf(side, index), owner);
    worlds[side].data = data;
    await worlds[side].seed();
  }
  const { seed, steps, tables, queries, requests } = await import(
    `./domains/${domains.get(domain)}`
  );
  for (const side of sides) await seed?.(worlds[side]);
  const before = checks;
  heard = 0;
  done = 0;
  for (const step of steps) await runStep(domain, step);
  const counted = [];
  for (const name of tables ?? []) {
    const rows = {};
    for (const side of sides) rows[side] = await table(worlds[side], name);
    same(domain, `rows of ${name}`, (side) => rows[side]);
    counted.push(`${rows.rust.length} ${name}`);
  }
  for (const [name, sql] of Object.entries(queries ?? {})) {
    const rows = {};
    for (const side of sides) rows[side] = await found(worlds[side], sql);
    same(domain, `rows of ${name}`, (side) => rows[side]);
    counted.push(`${rows.rust.length} ${name}`);
  }
  if (requests)
    same(domain, "requests to others", (side) =>
      worlds[side].plain(JSON.stringify(requests(worlds[side]))),
    );
  counted.push(`${heard} signals`);
  console.log(
    `${domain}: ${steps.length} requests, ${done} done, ${checks - before} checks; ${counted.join(", ")}`,
  );
}
console.log(`${checks} checks, ${different} different`);
await Promise.all([owner.end(), listener.end()]);
process.exit(different ? 1 : 0);
