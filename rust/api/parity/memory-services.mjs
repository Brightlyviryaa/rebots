// Stands in for the services that bots can remember in, in their clouds and as servers that members
// run. What one does is the last word of the key it is sent, or of the bank it is asked for.

import { plainlyAsked } from "../../mcp/parity/asked.mjs";
import { failed, json, said, text, usual } from "../../mcp/parity/server.mjs";
import { ago } from "./world.mjs";

const CLOUDS = {
  "api.supermemory.ai": "supermemory",
  "api.honcho.dev": "honcho",
  "api.hindsight.vectorize.io": "hindsight",
  "core.mnemoverse.com": "mnemoverse",
};
const OWN = ".memory.example";
/** What a path begins with at the proxy itself, which is a server on this machine. */
const NEAR = "/near/";

export const NAMES = [...Object.keys(CLOUDS), `*${OWN}`];
/** The address of a service that a member of a world runs, for everyone or on this machine. */
export const own = (world, service) => `https://${world.tag}-${service}${OWN}`;
export const near = (world, service, host = "127.0.0.1:3954") =>
  `http://${host}${NEAR}${world.tag}-${service}`;
export const key = (world, act) => `${world.tag}-key-${act}`;

export const isMemory = (host, path) =>
  Object.hasOwn(CLOUDS, host) || host.replace(/:\d+$/, "").endsWith(OWN) || path.startsWith(NEAR);

const LARGE = "x".repeat(1_100_000);
/** What any service may do. */
const ACTS = {
  moved: () => [302, "", { location: "https://elsewhere.example/" }],
  html: () => [200, "<html>"],
  blank: () => [200, ""],
  gone: () => [0],
  huge: () => [200, { rest: LARGE }],
  chunks: () => [200, { rest: LARGE }, { chunked: true }],
  cut: () => [200, "{", { "content-length": "4000" }],
  "cut off while down": () => [503, "{", { "content-length": "4000" }],
  late: () => [200, {}, { wait: "17000" }],
  list: () => [200, []],
  null: () => [200, null],
};
const act = (word) => {
  if (/^\d{3}$/.test(word)) return [Number(word), word === "204" ? "" : { error: "no" }];
  return ACTS[word]?.();
};

const FOUND = { agent_id: "a", visibility: "scope_agent", id: "1", content: "x", score: 0.5 };
const items = (...list) => [200, { items: list }];
const SERVICES = {
  supermemory: ({ method, word }) =>
    // Only the look whether the key may delete is refused.
    method === "DELETE" ? act(word.replace(/^d/, "")) : /^d\d/.test(word) ? undefined : act(word),
  honcho: ({ word }) => act(word),
  hindsight: ({ path, word }) => {
    const bank = path.match(/\/banks\/([^/]+)\/config$/)?.[1];
    if (!bank) return act(word);
    return act(decodeURIComponent(bank).split("-").at(-1));
  },
  mnemoverse: ({ word }) => act(word),
  caura: ({ word }) =>
    ({
      works: () => items(),
      finds: () => items(FOUND, { ...FOUND, score: null }, { ...FOUND, score: undefined }),
      nameless: () => items(FOUND, { ...FOUND, agent_id: undefined }),
      scored: () => items({ ...FOUND, score: "0.5" }),
      empty: () => items(null),
      other: () => [200, { items: {} }],
    })[word]?.() ?? act(word),
};

const tools = (...names) => ({
  "tools/list": ({ id }) =>
    json(said(id, { tools: names.map((name) => ({ name, inputSchema: { type: "object" } })) })),
});
const ALL = tools("recall", "remember", "forget");
const welcome = (id, more = {}) =>
  said(id, {
    ...{ protocolVersion: "2025-06-18", capabilities: { tools: {} } },
    ...{ serverInfo: { name: "serenity", version: "1" }, ...more },
  });
const session = { "mcp-session-id": "one" };
const kept = (more) => ({
  initialize: ({ id }) => json(welcome(id), session),
  DELETE: () => text(200),
  ...ALL,
  ...more,
});
const limited = (after) =>
  text(429, "Slow down", after === undefined ? {} : { "retry-after": after });
/** What Serenity does, which speaks MCP. */
const BRAINS = {
  works: usual(ALL),
  reads: usual(tools("recall")),
  writes: usual(tools("remember", "forget", "x")),
  empty: usual(tools()),
  apps: usual({
    "tools/list": ({ id }) =>
      json(
        said(id, {
          tools: ["recall", "remember", "forget"].map((name) => ({
            ...{ name, inputSchema: { type: "object" }, _meta: { ui: { visibility: ["app"] } } },
          })),
        }),
      ),
  }),
  // Only the first page counts.
  pages: usual({
    "tools/list": ({ id, params }) =>
      json(
        said(id, {
          tools: [{ name: params?.cursor ? "forget" : "recall", inputSchema: { type: "object" } }],
          ...(!params?.cursor && { nextCursor: "2" }),
        }),
      ),
  }),
  session: usual(kept()),
  stays: usual(kept({ DELETE: () => text(405) })),
  slowly: usual(kept({ DELETE: () => text(200, "", { wait: "5000" }) })),
  listless: usual(kept({ "tools/list": ({ id }) => json(failed(id, -32603, "No list")) })),
  odd: usual(kept({ "tools/list": ({ id }) => json(said(id, { tools: "none" })) })),
  refusing: usual({ initialize: ({ id }) => json(failed(id, -32600, "Go away"), session) }),
  ancient: usual({
    ...{ initialize: ({ id }) => json(welcome(id, { protocolVersion: "1999-01-01" }), session) },
  }),
  unheard: usual(kept({ "notifications/initialized": () => text(500, "Not now") })),
  limited: () => limited(),
  seconds: () => limited(" 30 "),
  dated: () => limited("Wed, 21 Oct 2026 07:28:00 GMT"),
  "limited later": usual(kept({ "tools/list": () => limited("7") })),
  echoes: ({ headers }) => text(403, `You are ${headers.authorization}`),
  streams: usual({
    "tools/list": ({ id }) => {
      const list = said(id, { tools: [{ name: "recall", inputSchema: { type: "object" } }] });
      return text(200, `data: ${JSON.stringify(list)}\n\n`, {
        "content-type": "text/event-stream",
      });
    },
  }),
  never: usual({ "tools/list": () => text(200, "", { wait: "17000" }) }),
};
const PLAIN = { "content-type": "text/plain" };

const KEPT = ["accept", "authorization", "content-type", "user-agent", "x-api-key"];
KEPT.push("mcp-protocol-version", "mcp-session-id");
const asked = [];

export function answer({ method, host, path, headers, body }) {
  const [, , named = "", ...rest] = path.startsWith(NEAR) ? path.split("/") : [];
  const at = named ? `/${rest.join("/")}` : path;
  const name = named || host.replace(OWN, "");
  const service = CLOUDS[host] ?? name.split("-").slice(1).join("-");
  const given = headers["x-api-key"] ?? headers.authorization ?? "";
  const word = given.split("-").at(-1);
  let message;
  try {
    message = JSON.parse(body);
  } catch {}
  const told = Object.fromEntries(KEPT.map((it) => [it, headers[it]]));
  const line = { method, host, path, headers: told, body: message ?? body };
  asked.push({ service, line });
  if (service !== "serenity") return SERVICES[service]?.({ method, path: at, word }) ?? [200, {}];
  const serve = BRAINS[word];
  if (!serve) return act(word) ?? [404, ""];
  const answered = serve({ method, path: at, message, headers, body });
  return [answered.status, answered.body, { ...PLAIN, ...answered.headers }];
}

const PROBE = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g;
/** What the services were asked for a world, in no order as some of it is asked at once. */
export function askedOf(world) {
  const lines = asked.filter(({ line }) => JSON.stringify(line).includes(world.tag));
  const [brains, others] = [true, false].map((is) =>
    lines.filter(({ line }) => Boolean(line.body?.jsonrpc) === is).map(({ line }) => line),
  );
  // A session may end before the stream for what the server says of its own accord is asked for.
  const answered = others.filter(({ headers }) => headers.accept !== "text/event-stream");
  const all = [...answered, ...plainlyAsked(brains)].map((line) => JSON.stringify(line));
  return all.map((line) => line.replace(PROBE, "<uuid>").replaceAll(world.tag, "world")).sort();
}

/** Has the bots of `space` remember in a service whose keys nobody can read. */
export async function remembers(world, space, person) {
  const of = { spaceId: world.id(space), userId: world.id(person) };
  const id = world.id(`memory-of-${space}`);
  await world.insert("secrets", { id, ...of, kind: "memory-provider", ciphertext: "x" });
  await world.insert("space_memory_configs", {
    ...{ id: world.id(`memory-config-of-${space}`), ...of, secretId: id },
    ...{ provider: "supermemory", settings: "{}", updatedAt: ago(1) },
  });
}
