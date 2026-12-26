import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { isDeepStrictEqual } from "node:util";
import { authority } from "../../api/parity/certificates.mjs";
import { workspace } from "../../api/parity/workspace.mjs";

// Where both clients are run side by side: whom they trust, what they log, how the Rust one is
// asked, and what differs.

/** An address of this machine that counts as somebody else's. */
export const NEAR = "192.0.2.2";

const { PARITY_CERTIFICATES } = process.env;
/** Where the certificates are. Its authority is trusted on both sides. */
export const folder = PARITY_CERTIFICATES ?? mkdtempSync(join(tmpdir(), "rakazo-mcp-"));
if (!PARITY_CERTIFICATES) {
  // Node reads whom to trust as it starts.
  const env = { ...process.env, PARITY_CERTIFICATES: folder };
  env.NODE_EXTRA_CA_CERTS = authority(folder);
  const again = [...process.execArgv, ...process.argv.slice(1)];
  const { status } = spawnSync(process.execPath, again, { env, stdio: "inherit" });
  rmSync(folder, { recursive: true, force: true });
  process.exit(status ?? 1);
}
// Neither side takes the way out of the machine that these name.
for (const name of Object.keys(process.env)) if (/_proxy$/i.test(name)) delete process.env[name];

const adapters = new URL("../../../packages/adapters/", import.meta.url);
/** TypeScript's own module for tool servers of this name. */
export const typescript = (path) => import(new URL(`src/mcp/${path}`, adapters).href);

export const logs = { ts: new Map(), rust: new Map() };
const note = (side, line) => {
  const {
    timestamp: _time,
    "service.name": _service,
    scenario,
    ...rest
  } = JSON.parse(JSON.stringify(line));
  delete rest.error?.stack;
  logs[side].set(scenario, [...(logs[side].get(scenario) ?? []), rest]);
};
const logging = await workspace("@rakazo/logging");
const sinks = [{ write: (line) => note("ts", line) }];
logging.installLogger(logging.createLogger({ service: "parity", level: "debug", sinks }));
export const { runWithLogContext } = logging;

/** Starts the Rust client. It answers one line for each that it is given. */
export function rust(program) {
  const { PATH, HOME, NODE_EXTRA_CA_CERTS } = process.env;
  const child = spawn(program, { env: { PATH, HOME, NODE_EXTRA_CA_CERTS } });
  child.stderr.pipe(process.stderr);
  const lines = createInterface({ input: child.stdout });
  const waiting = new Map();
  const ended = new Promise((resolve) => lines.on("close", resolve));
  lines.on("line", (text) => {
    const line = JSON.parse(text);
    if (line.log) note("rust", line.log);
    else waiting.get(line.done)?.(line.answer);
  });
  lines.on("close", () => {
    for (const answer of waiting.values()) answer({ gone: true });
  });
  return {
    ask: (one) =>
      new Promise((resolve) => {
        waiting.set(one.name, resolve);
        child.stdin.write(`${JSON.stringify(one)}\n`);
      }),
    end: () => {
      child.stdin.end();
      return ended;
    },
  };
}

/** Does so few at once that none runs out of time for the others. */
export async function each(list, atOnce, work) {
  const queue = [...list];
  const worker = async () => {
    for (let one = queue.shift(); one; one = queue.shift()) await work(one);
  };
  await Promise.all(Array.from({ length: atOnce }, worker));
}

/** The smallest parts of two values that differ, and where they are. */
function* parts(one, other, place) {
  if (isDeepStrictEqual(one, other)) return;
  const isHolder = (value) => value && typeof value === "object";
  if (!isHolder(one) || !isHolder(other) || Array.isArray(one) !== Array.isArray(other)) {
    yield [place, one, other];
    return;
  }
  for (const key of new Set([...Object.keys(one), ...Object.keys(other)]))
    yield* parts(one[key], other[key], `${place}.${key}`);
}

const plain = (value) => JSON.parse(JSON.stringify(value ?? null));
/** What differs, a text for each part. */
export function differing(name, what, ts, rust) {
  const show = (value) => JSON.stringify(value)?.slice(0, 1_500);
  return Array.from(
    parts(plain(ts), plain(rust), what),
    ([place, one, other]) => `${name}: ${place}\n  ts   ${show(one)}\n  rust ${show(other)}`,
  );
}

export const differences = { count: 0 };
export function report(found) {
  differences.count += found.length;
  for (const one of found) console.log(one);
}
export const same = (...given) => report(differing(...given));
export const sorted = (list) => (list ?? []).map((one) => JSON.stringify(one)).sort();
