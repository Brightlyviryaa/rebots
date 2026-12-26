import { EVENTS, event, json, said, text } from "./server.mjs";

// Servers whose answers are right but for a few places, chosen at random.

/** Numbers that are the same for the same seed. */
export function random(seed) {
  let state = seed >>> 0;
  return (below) => {
    state = (state + 0x6d2b79f5) >>> 0;
    let mixed = Math.imul(state ^ (state >>> 15), state | 1);
    mixed ^= mixed + Math.imul(mixed ^ (mixed >>> 7), mixed | 61);
    return ((mixed ^ (mixed >>> 14)) >>> 0) % below;
  };
}

export const VALUES = [
  null,
  0,
  1,
  -1,
  1.5,
  1e300,
  "",
  "x",
  "1",
  "2.0",
  true,
  false,
  [],
  {},
  [1],
  ["x"],
  [{}],
  { a: 1 },
];
const NAMES = [
  "x",
  "id",
  "_meta",
  "result",
  "error",
  "method",
  "params",
  "type",
  "name",
  "title",
  "icons",
  "tools",
  "progressToken",
];

const welcome = () => ({
  protocolVersion: "2025-11-25",
  capabilities: {
    experimental: { a: {} },
    logging: {},
    completions: {},
    prompts: { listChanged: true },
    resources: { subscribe: true, listChanged: false },
    tools: { listChanged: true },
    tasks: { list: {}, cancel: {}, requests: { tools: { call: {} } } },
    extensions: { a: {} },
  },
  serverInfo: {
    name: "fake",
    version: "1",
    title: "Fake",
    websiteUrl: "https://a.test",
    description: "x",
    icons: [{ src: "a", mimeType: "image/png", sizes: ["1x1"], theme: "light" }],
  },
  instructions: "be nice",
  _meta: { progressToken: 1, "io.modelcontextprotocol/related-task": { taskId: "1" }, more: 1 },
});
const schema = () => ({
  type: "object",
  properties: {
    a: { type: "string", "x-mcp-header": "a" },
    b: { type: "object", properties: { c: { type: "integer", "x-mcp-header": "c" } } },
  },
  required: ["a"],
  additionalProperties: false,
  allOf: [{ properties: { d: {} } }],
  $defs: { e: { type: "string" } },
});
const list = () => ({
  tools: [1, 2].map((index) => ({
    name: `t${index}`,
    title: "T",
    description: "does",
    icons: [{ src: "a", theme: "dark" }],
    inputSchema: schema(),
    outputSchema: schema(),
    annotations: {
      title: "T",
      readOnlyHint: true,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false,
    },
    execution: { taskSupport: "optional" },
    _meta: { ui: { visibility: ["model", "app"] } },
  })),
  nextCursor: "",
  _meta: { progressToken: "p" },
  ttlMs: 5,
});

/** Changes one place somewhere in a value. */
export function change(value, pick, values = VALUES, names = NAMES) {
  const holders = [];
  const walk = (at) => {
    if (!at || typeof at !== "object") return;
    holders.push(at);
    for (const child of Object.values(at)) walk(child);
  };
  walk(value);
  const holder = holders[pick(holders.length)];
  const keys = Object.keys(holder);
  const other = structuredClone(values[pick(values.length)]);
  const key = keys[pick(keys.length || 1)];
  if (!keys.length || pick(5) === 0) {
    if (Array.isArray(holder)) holder.push(other);
    else holder[names[pick(names.length)]] = other;
  } else if (pick(4) === 0 && !Array.isArray(holder)) delete holder[key];
  else holder[key] = other;
}

/** The same events with other ends of lines, in pieces of any size. */
function* pieces(whole, pick) {
  const ends = ["\n", "\r\n"][pick(2)];
  const bytes = Buffer.from(whole.replaceAll("\n", ends));
  for (let at = 0; at < bytes.length; ) {
    const size = 1 + pick(400);
    yield bytes.subarray(at, at + size);
    at += size;
  }
}

export function wrong(count, first) {
  const scenarios = {};
  for (let seed = first; seed < first + count; seed += 1) {
    const serve = ({ method, message }, state) => {
      if (method !== "POST") return text(405);
      state.count[message.method] = (state.count[message.method] ?? 0) + 1;
      if (message.id === undefined) return text(202);
      // The same for both sides, whatever each asked before.
      const pick = random(seed * 7919 + message.method.length * 31 + state.count[message.method]);
      const isSingle = random(seed)(3) === 0;
      const results = {
        initialize: welcome,
        "tools/list": list,
        "server/discover": () => ({ supportedVersions: isSingle ? ["2026-07-28"] : [] }),
      };
      const answer = said(message.id, results[message.method]?.() ?? {});
      const target = random(seed + 1)(3);
      const isTarget = [
        message.method === "initialize",
        message.method === "tools/list",
        target === 2,
      ][target];
      if (isTarget) for (let left = 1 + pick(3); left > 0; left -= 1) change(answer, pick);
      if (pick(2) === 0) return json(answer);
      // An event that says nothing keeps a request waiting, so another ends the wait.
      const last = { jsonrpc: "2.0", id: message.id, error: { code: 1, message: "no answer" } };
      const whole = [
        ": x\n",
        event(answer, { id: pick(2) ? pick(9) : undefined }),
        event(last),
      ].join("");
      return { status: 200, headers: EVENTS, pieces: pieces(whole, pick) };
    };
    scenarios[`wrong-${seed}`] = { serve, asks: seed % 2 === 0, limit: 1_500 };
  }
  return scenarios;
}
