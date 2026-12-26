import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as sleep } from "node:timers/promises";
import { isDeepStrictEqual } from "node:util";
import { authority, certificate } from "../../api/parity/certificates.mjs";
import { workspace } from "../../api/parity/workspace.mjs";
import { places, scenarios as told } from "./scenarios.mjs";
import { start } from "./server.mjs";
import { wrong } from "./wrong.mjs";

// Connects to the same tool servers, good and bad, with the Rust client and with TypeScript's,
// and compares what comes of it: the tools or the failure, what the server was asked and what was
// logged.
//
//   node --import tsx rust/mcp/parity/sessions.mjs <example mcp_sessions> [scenario…]
//
// `WRONG=<count> SEED=<first>` asks that many servers whose answers are wrong at random instead,
// `SLOW=1` adds those that keep people waiting for a minute, and `SHOW=1` prints each outcome.

const [program, ...only] = process.argv.slice(2);
const NEAR = "192.0.2.2";
const { PARITY_CERTIFICATES, SHOW, SLOW, WRONG, SEED = 1 } = process.env;
const folder = PARITY_CERTIFICATES ?? mkdtempSync(join(tmpdir(), "rakazo-mcp-"));
if (!PARITY_CERTIFICATES) {
  // Node reads whom to trust as it starts.
  const env = { ...process.env, PARITY_CERTIFICATES: folder };
  env.NODE_EXTRA_CA_CERTS = authority(folder);
  const again = [...process.execArgv, ...process.argv.slice(1)];
  const { status } = spawnSync(process.execPath, again, { env, stdio: "inherit" });
  rmSync(folder, { recursive: true, force: true });
  process.exit(status ?? 1);
}
const near = certificate(folder, [`IP:${NEAR}`]);
const other = certificate(folder, ["DNS:a.test", "IP:192.0.2.3"]);
const elsewhere = join(folder, "elsewhere");
mkdirSync(elsewhere);
authority(elsewhere, "Unknown");
const unknown = certificate(elsewhere, [`IP:${NEAR}`]);
// Neither side takes the way out of the machine that these name.
for (const name of Object.keys(process.env)) if (/_proxy$/i.test(name)) delete process.env[name];
const adapters = new URL("../../../packages/adapters/src/mcp/", import.meta.url);
const { McpSession } = await import(new URL("mcp-transport.ts", adapters).href);
const logging = await workspace("@rakazo/logging");

const logs = { ts: new Map(), rust: new Map() };
const note = (side, line) => {
  const {
    timestamp: _time,
    "service.name": _service,
    scenario,
    ...rest
  } = JSON.parse(JSON.stringify(line));
  logs[side].set(scenario, [...(logs[side].get(scenario) ?? []), rest]);
};
logging.installLogger(
  logging.createLogger({
    service: "parity",
    level: "debug",
    sinks: [{ write: (line) => note("ts", line) }],
  }),
);

const scenarios = WRONG ? wrong(Number(WRONG), Number(SEED)) : told;
const servers = {
  here: await start(scenarios, "127.0.0.1"),
  near: await start(scenarios, NEAR, near),
  other: await start(scenarios, NEAR, other),
  local: await start(scenarios, "127.0.0.1", other),
  unknown: await start(scenarios, NEAR, unknown),
};

const cases = [];
for (const [name, scenario] of Object.entries(scenarios)) {
  const { host = "here", transport, headers = [], limit = 5_000 } = scenario;
  const base = { here: "http://127.0.0.1", local: "https://localhost" }[host] ?? `https://${NEAR}`;
  const address = `${base}:${servers[host].port}`;
  const more = {
    transport,
    headers,
    limit,
    asks: scenario.asks === true,
    localCredentials: scenario.localCredentials !== false,
    allowPrivate: true,
    slow: scenario.slow === true,
  };
  cases.push({ name, host, ...more, url: (side) => `${address}/${side}/${name}` });
}
for (const [url, more] of WRONG ? [] : places) {
  const name = `${url.slice(0, 60)} ${JSON.stringify(more)}`;
  const usual = { headers: [], limit: 8_000, asks: false, localCredentials: true };
  cases.push({ name, allowPrivate: true, ...usual, ...more, url: () => url });
}
const chosen = cases.filter(({ name, slow }) =>
  only.length ? only.includes(name) : !slow || SLOW,
);

async function ask({ url, transport, headers, allowPrivate, localCredentials, asks, limit }) {
  const session = new McpSession({ elicitation: asks });
  const localHttp = url("ts").startsWith("http:");
  try {
    await session.connectRemote({
      url: url("ts"),
      urlPolicy: {
        allowHttpLocalhost: localHttp,
        allowLocalHttpCredentials: localHttp && localCredentials,
        allowPrivateEndpoint: allowPrivate,
      },
      transport: transport ?? "streamable-http",
      allowLegacySse: transport === "sse",
      headerPolicy: { headers: Object.fromEntries(headers) },
      fallbackToSse: false,
      timeoutMs: limit,
    });
    const { tools } = await session.listTools().finally(() => sleep(300));
    return {
      tools: tools.map(({ name, description, annotations, inputSchema }) => [
        name,
        description ?? null,
        annotations?.destructiveHint === true,
        annotations?.readOnlyHint === true,
        inputSchema,
      ]),
    };
  } catch (error) {
    return { error };
  } finally {
    await session.close();
  }
}

/** A message without what only Node says: the parts of a wrong answer, where JSON goes wrong,
 * the unused end of a connection, and how to make Node trust more. */
function plainly(name, message) {
  if (name.endsWith("ZodError")) return "wrong";
  if (name === "SyntaxError" && !/^Unexpected (?:token|end)|^"[^"]*" is/.test(message))
    return "wrong";
  return message.replace(/ - Local \(.*\)$|; if the root CA is installed locally.*$/, "");
}

/** What people and callers can tell of a failure. */
function toldByNode(error) {
  const code = error.code === undefined ? null : String(error.code);
  const isStatus = ["StreamableHTTPError", "SseError"].includes(error.constructor.name);
  const { name } = error.constructor;
  const known = {
    Error: error.name,
    $ZodError: "ZodError",
    UrlElicitationRequiredError: "McpError",
  };
  return {
    name: known[name] ?? name,
    message: plainly(error.name, error.message),
    code: isStatus ? null : code,
    status: isStatus && Number(code) > 0 ? Number(code) : null,
  };
}
function toldByRust({ name, message, code, status }) {
  const isRefused = name === "EgressRefused";
  return {
    name: isRefused ? "ConnectionSetupError" : name,
    message: plainly(name, message),
    code: isRefused ? null : code,
    status,
  };
}

const answers = { ts: new Map(), rust: new Map() };
const { PATH, HOME, NODE_EXTRA_CA_CERTS } = process.env;
const child = spawn(program, { env: { PATH, HOME, NODE_EXTRA_CA_CERTS } });
child.stderr.pipe(process.stderr);
const lines = createInterface({ input: child.stdout });
const waiting = new Map();
const ended = new Promise((resolve) => lines.on("close", resolve));
lines.on("line", (text) => {
  const line = JSON.parse(text);
  if (line.log) note("rust", line.log);
  else if (line.done !== undefined) {
    answers.rust.set(line.done, line.answer);
    waiting.get(line.done)?.();
  }
});
/** Asks one server with both clients. */
async function askBoth(one) {
  const { url, ...rest } = one;
  const done = new Promise((resolve) => waiting.set(one.name, resolve));
  child.stdin.write(`${JSON.stringify({ ...rest, url: url("rust") })}\n`);
  const context = { scenario: one.name, "user.id": "u" };
  answers.ts.set(one.name, await logging.runWithLogContext(context, () => ask(one)));
  await done;
}
// So few at once that none runs out of time for the others.
const queue = [...chosen];
const AT_ONCE = WRONG ? 16 : queue.length;
const worker = async () => {
  for (let one = queue.shift(); one; one = queue.shift()) await askBoth(one);
};
await Promise.all(Array.from({ length: AT_ONCE }, worker));
child.stdin.end();
await ended;

let different = 0;
const seen = {};
const same = (name, what, ts, rust) => {
  const plain = (value) => JSON.parse(JSON.stringify(value ?? null));
  if (isDeepStrictEqual(plain(ts), plain(rust))) return;
  different += 1;
  const show = (value) => JSON.stringify(value)?.slice(0, 1_500);
  console.log(`${name}: ${what}\n  ts   ${show(ts)}\n  rust ${show(rust)}`);
};
const sorted = (list) => (list ?? []).map((one) => JSON.stringify(one)).sort();
for (const { name, host } of chosen) {
  const ts = answers.ts.get(name);
  const rust = answers.rust.get(name);
  const outcome = ts.error ? toldByNode(ts.error) : undefined;
  same(name, "answer", outcome ?? ts.tools, rust?.error ? toldByRust(rust.error) : rust?.tools);
  if (SHOW) console.log(name, "→", JSON.stringify(outcome ?? ts.tools).slice(0, 300));
  seen[outcome ? "failures" : "lists"] = (seen[outcome ? "failures" : "lists"] ?? 0) + 1;
  // Rust checks no results of tools yet, so it has not looked at what they should be.
  const logged = logs.ts
    .get(name)
    ?.filter(({ message }) => !message.startsWith("mcp output schema"));
  same(name, "log", sorted(logged), sorted(logs.rust.get(name)));
  if (!host) continue;
  // What is said as a connection closes may or may not arrive.
  const asked = (side) =>
    servers[host].asked
      .get(`${side}/${name}`)
      ?.filter(({ body }) => body?.method !== "notifications/cancelled");
  same(name, "asked", sorted(asked("ts")), sorted(asked("rust")));
}
console.log(`${chosen.length} servers, ${JSON.stringify(seen)}, ${different} different`);
process.exit(different ? 1 : 0);
