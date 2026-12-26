import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { authority, certificate } from "../../api/parity/certificates.mjs";
import { plainlyAsked, withoutStream } from "./asked.mjs";
import {
  differences,
  each,
  folder,
  logs,
  NEAR,
  runWithLogContext,
  rust,
  same,
  sorted,
  typescript,
} from "./bench.mjs";
import { places, scenarios as told } from "./scenarios.mjs";
import { start } from "./server.mjs";
import { toldByNode, toldByRust } from "./told.mjs";
import { wrong } from "./wrong.mjs";

// Connects to the same tool servers, good and bad, with the Rust client and with TypeScript's,
// and compares what comes of it: the tools or the failure, what the server was asked and what was
// logged.
//
//   node --import tsx rust/mcp/parity/sessions.mjs <example mcp_sessions> [scenario…]
//
// `WRONG=<count> SEED=<first>` asks that many servers whose answers are wrong at random instead,
// and compares those that TypeScript gets along with,
// `SLOW=1` adds those that keep people waiting for a minute, and `SHOW=1` prints each outcome.

const [program, ...only] = process.argv.slice(2);
const { SHOW, SLOW, WRONG, SEED = 1 } = process.env;
const near = certificate(folder, [`IP:${NEAR}`]);
const other = certificate(folder, ["DNS:a.test", "IP:192.0.2.3"]);
const elsewhere = join(folder, "elsewhere");
mkdirSync(elsewhere);
authority(elsewhere, "Unknown");
const unknown = certificate(elsewhere, [`IP:${NEAR}`]);
const { McpSession } = await typescript("mcp-transport.ts");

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

const answers = { ts: new Map(), rust: new Map() };
const client = rust(program);
await each(chosen, WRONG ? 16 : chosen.length, async (one) => {
  const { url, ...rest } = one;
  const answered = client.ask({ ...rest, url: url("rust") });
  const context = { scenario: one.name, "user.id": "u" };
  answers.ts.set(one.name, await runWithLogContext(context, () => ask(one)));
  answers.rust.set(one.name, await answered);
});
await client.end();

const seen = {};
for (const { name, host, headers: given } of chosen) {
  const ts = answers.ts.get(name);
  const rust = answers.rust.get(name);
  const outcome = ts.error ? toldByNode(ts.error) : undefined;
  if (WRONG && outcome) {
    // The Rust library minds less what is wrong, so it may list the tools all the same.
    const kind = rust?.error ? "failures" : rust?.tools ? "listed only by Rust" : "gone";
    if (kind === "gone") same(name, "answer", outcome, rust);
    seen[kind] = (seen[kind] ?? 0) + 1;
    continue;
  }
  const answer = rust?.error ? toldByRust(rust.error) : rust?.tools;
  // Rust does not wait for an answer that can no longer come.
  const isSooner = name === "stream-ends" && answer?.message.endsWith("Connection closed");
  if (!isSooner) same(name, "answer", outcome ?? ts.tools, answer);
  if (SHOW) console.log(name, "→", JSON.stringify(outcome ?? ts.tools).slice(0, 300));
  seen[outcome ? "failures" : "lists"] = (seen[outcome ? "failures" : "lists"] ?? 0) + 1;
  // Rust checks no results of tools yet, so it has not looked at what they should be.
  const logged = logs.ts
    .get(name)
    ?.filter(({ message }) => !message.startsWith("mcp output schema"));
  same(name, "log", sorted(logged), sorted(logs.rust.get(name)));
  if (!host) continue;
  const asked = (side) => plainlyAsked(servers[host].asked.get(`${side}/${name}`));
  same(name, "asked", sorted(withoutStream(asked("ts"), given)), sorted(asked("rust")));
}
console.log(`${chosen.length} servers, ${JSON.stringify(seen)}, ${differences.count} different`);
process.exit(differences.count ? 1 : 0);
