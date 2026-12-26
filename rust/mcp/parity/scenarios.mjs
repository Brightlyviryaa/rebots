import { EVENTS, event, events, failed, json, packed, said, TOOL, text, usual } from "./server.mjs";

const VERSION = "2026-07-28";
const tools = (list, more) => ({
  "tools/list": (message) => json(said(message.id, { tools: list, ...more })),
});
const init = (result) => ({ initialize: (message) => json(said(message.id, result)) });
const WELCOME = {
  protocolVersion: "2025-06-18",
  capabilities: {},
  serverInfo: { name: "fake", version: "1" },
};
const single = {
  "server/discover": (message) => json(said(message.id, { supportedVersions: [VERSION] })),
};
const asks = (name, type = "string") => ({ type, "x-mcp-header": name });
const of = (properties, more) => ({ type: "object", properties, ...more });
const named = (name, more) => ({ ...TOOL, name, ...more });
const pages = (count, each) => ({
  "tools/list": (message) => {
    const page = Number(message.params?.cursor ?? 0);
    const list = Array.from({ length: each }, (_, index) => named(`t${page}-${index}`));
    const nextCursor = page + 1 < count ? String(page + 1) : undefined;
    return json(said(message.id, { tools: list, nextCursor }));
  },
});
/** Answers a request with a page of its own status. */
const refuses = (status, body, headers) => ({ serve: () => text(status, body, headers) });

/** A server of the older way. */
const older = (own = {}) => ({
  transport: "sse",
  serve: ({ method, message, path }, state) => {
    if (method === "GET")
      return {
        status: 200,
        headers: EVENTS,
        open: true,
        body:
          event(own.address?.(state) ?? `${state.base}/ask?s=1`, { name: "endpoint" }) +
          (own.more ?? ""),
      };
    if (!path.startsWith("/ask")) return text(own.status ?? 404);
    const tell = (answer) =>
      setTimeout(() => state.streams.at(-1).write(event(answer, { name: "message" })), 5);
    const answered = own[message.method]?.(message, state, tell);
    if (answered) return answered;
    if (message.method === "initialize") tell(said(message.id, WELCOME));
    if (message.method === "tools/list") tell(said(message.id, { tools: [TOOL] }));
    return text(202);
  },
});

const moves = (status, to) => ({
  host: "near",
  serve: (asked, state) => {
    if (!asked.path) return text(status, "", { location: to(state, asked) });
    return usual()(asked, state);
  },
});

/** What is sent in place of JSON. */
const TEXTS = [
  ...[
    "nope",
    "Not found",
    "not found",
    "forbidden",
    "unauthorized",
    "undefined",
    "NaN",
    "[object Object]",
  ],
  ...[
    "true",
    "tru",
    "trap",
    "nul",
    "1",
    '"x"',
    "<a>",
    " <a>",
    "\n\n   Something went wrong here",
    "é",
    " ",
    "f",
  ],
  ...[
    "false alarm, nothing here to see",
    "null and void is what this is",
    "Service Unavailable",
    "no healthy upstream",
  ],
  `${" ".repeat(12)}not a word of it`,
  `${" ".repeat(30)}<`,
  `${" ".repeat(9)}<!DOCTYPE html>`,
  `${" ".repeat(10)}<!DOCTYPE`,
  `${" ".repeat(10)}<!DOCTYPE html>`,
];

export const scenarios = {
  ...Object.fromEntries(TEXTS.map((said, index) => [`text-${index}`, { serve: () => json(said) }])),
  plain: { serve: usual() },
  asks: { serve: usual(), asks: true },
  near: { serve: usual(), host: "near" },
  headers: {
    serve: usual(),
    headers: [
      ["Authorization", "Bearer given"],
      ["X-Key", " é "],
      ["Mcp-Session-Id", "own"],
      ["accept", "x/y"],
    ],
  },
  "near-headers": {
    serve: usual(single),
    host: "near",
    headers: [
      ["Authorization", "Bearer given"],
      ["X-Key", "1"],
      ["Mcp-Session-Id", "own"],
      ["accept", "x/y"],
      ["mcp-protocol-version", "own"],
    ],
  },
  "wide-header": { serve: usual(), headers: [["x-key", "aé→"]] },
  "broken-header": { serve: usual(), headers: [["x-key", "a\nb"]] },
  "broken-name": { serve: usual(), headers: [["x key", "a"]] },
  "own-credentials-kept-here": {
    serve: usual(),
    localCredentials: false,
    headers: [
      ["Authorization", "Bearer given"],
      ["x-key", "1"],
    ],
  },
  session: {
    serve: usual({
      initialize: (message) => json(said(message.id, WELCOME), { "mcp-session-id": "s-1" }),
      GET: () => ({
        status: 200,
        headers: EVENTS,
        body: event({ jsonrpc: "2.0", method: "notifications/x" }),
        open: true,
      }),
    }),
  },
  "events-only": {
    asks: true,
    serve: usual({
      initialize: (message) => events(": hello\n\n", event(said(message.id, WELCOME))),
      "tools/list": (message) =>
        events(
          event({ jsonrpc: "2.0", id: "p", method: "ping" }),
          event({
            jsonrpc: "2.0",
            id: 7,
            method: "elicitation/create",
            params: { message: "?", requestedSchema: { type: "object", properties: {} } },
          }),
          event({
            jsonrpc: "2.0",
            id: 8,
            method: "elicitation/create",
            params: { mode: "url", message: "?", elicitationId: "1", url: "https://a.test" },
          }),
          event({ jsonrpc: "2.0", id: 9, method: "roots/list" }),
          event("not json"),
          event(said(message.id, { tools: [named("other")] }), { name: "other" }),
          event(said(message.id, { tools: [named("right")] }), { name: "message" }),
        ),
    }),
  },
  "lists-for-objects": {
    serve: usual({
      initialize: (message) =>
        json(
          said(message.id, {
            ...WELCOME,
            capabilities: { logging: [], completions: [], tools: {}, extensions: { "a/b": [] } },
          }),
        ),
    }),
  },
  "signs-of-life": {
    serve: usual({
      initialize: (message) =>
        events(
          event("", { id: 1 }),
          event("now", { name: "ping" }),
          event("not json"),
          event(said(message.id, WELCOME)),
        ),
      "tools/list": (message) =>
        events(event("now", { name: "ping" }), event(said(message.id, { tools: [TOOL] }))),
    }),
  },
  "no-questions": {
    serve: usual({
      "tools/list": (message) =>
        events(
          event({ jsonrpc: "2.0", id: 7, method: "elicitation/create", params: {} }),
          event(said(message.id, { tools: [] })),
        ),
    }),
  },
  single: {
    serve: usual({
      ...single,
      ...tools([
        named("a", { inputSchema: of({ x: asks("Team") }) }),
        named("b", { inputSchema: of({ x: { items: asks("x") } }) }),
        named("c", { inputSchema: { type: "object", anyOf: [asks("y")] } }),
      ]),
    }),
    asks: true,
  },
  "single-events": {
    host: "near",
    serve: usual({
      "server/discover": (message) =>
        events(
          event("", { id: 1 }),
          event({ jsonrpc: "2.0", id: 9, result: {} }),
          event(said(message.id, { supportedVersions: ["a", VERSION] })),
        ),
      "tools/list": (message) =>
        events(
          event(
            said(message.id, {
              tools: [named("b", { inputSchema: of({ x: asks("two words") }) }), TOOL],
            }),
          ),
        ),
    }),
  },
  "single-refused": {
    serve: usual({ "server/discover": (message) => json(failed(message.id, 1, "no")) }),
  },
  "single-other-version": {
    serve: usual({
      "server/discover": (message) => json(said(message.id, { supportedVersions: ["2027-01-01"] })),
    }),
  },
  "single-wrong-list": {
    serve: usual({
      "server/discover": (message) => json(said(message.id, { supportedVersions: [VERSION, 1] })),
    }),
  },
  "single-other-status": {
    serve: usual({
      "server/discover": (message) =>
        json(said(message.id, { supportedVersions: [VERSION] }), {}, 201),
    }),
  },
  "single-never": { serve: usual({ "server/discover": () => "open" }) },
  "single-session": {
    serve: usual({
      ...single,
      initialize: (message) => json(said(message.id, WELCOME), { "mcp-session-id": "s-1" }),
      "tools/list": (message, state) => {
        state.count.list = (state.count.list ?? 0) + 1;
        return state.count.list === 1
          ? json(said(message.id, { tools: [TOOL], nextCursor: "2" }))
          : json(failed(message.id, 5, "later"));
      },
    }),
  },
  pages: { serve: usual(pages(3, 2)), asks: true },
  "most-tools": { serve: usual(pages(4, 100)) },
  "most-pages": { serve: usual(pages(30, 1)) },
  "empty-cursor": { serve: usual(tools([TOOL], { nextCursor: "" })) },
  hints: {
    serve: usual(
      tools(
        [
          named("a", {
            description: "does a",
            annotations: { readOnlyHint: true, destructiveHint: true, title: "A" },
          }),
          named("b", {
            annotations: { readOnlyHint: true },
            _meta: { ui: { visibility: ["app"] } },
          }),
          named("c", { annotations: {}, _meta: { ui: { visibility: ["app", "model"] } } }),
          named("d", { outputSchema: { type: "array" } }),
          named(`e${"é".repeat(200)}`, { outputSchema: 1 }),
          named("f", { outputSchema: of({ a: 1 }) }),
          named("g", {
            outputSchema: of({ a: [] }),
            icons: [{ src: "x", sizes: ["1x1"], theme: "dark" }],
            execution: { taskSupport: "optional" },
            more: 1,
          }),
        ],
        { ttlMs: 5 },
      ),
    ),
  },
  arrays: {
    serve: usual({
      "tools/list": (message) =>
        json([
          { jsonrpc: "2.0", method: "notifications/x" },
          { jsonrpc: "2.0", id: 4, method: "ping" },
          said(String(message.id), { tools: [TOOL] }),
        ]),
    }),
  },
  "list-type": {
    serve: usual({
      "tools/list": (message) =>
        json(said(message.id, { tools: [] }), {
          "content-type": "Application/JSON; charset=utf-8",
        }),
    }),
  },
  "two-types": {
    serve: usual({
      "tools/list": (message) =>
        json(said(message.id, { tools: [] }), { "content-type": "application/json, text/html" }),
    }),
  },
  "no-type": {
    serve: usual({
      "tools/list": (message) => ({
        status: 200,
        headers: {},
        body: JSON.stringify(said(message.id, { tools: [] })),
      }),
    }),
  },
  bom: {
    serve: usual({
      "tools/list": (message) => json(`\ufeff${JSON.stringify(said(message.id, { tools: [] }))}`),
    }),
  },
  gzip: {
    serve: usual({
      "tools/list": (message) => packed(json(said(message.id, { tools: [named("zip")] }))),
    }),
  },
  "gzip-near": {
    host: "near",
    serve: usual({
      "tools/list": (message) => packed(events(event(said(message.id, { tools: [named("zip")] })))),
    }),
  },
  "not-gzip": { serve: usual({ "tools/list": () => json("{}", { "content-encoding": "gzip" }) }) },
  page: refuses(200, "<!DOCTYPE html><html><body>Hello</body></html>", {
    "content-type": "text/html",
  }),
  "page-as-json": { serve: () => json("<!DOCTYPE html><html><body>Hello</body></html>") },
  "short-page": { serve: () => json("<a>") },
  "empty-json": { serve: () => json("") },
  missing: refuses(404, "Not here"),
  "missing-near": { host: "near", ...refuses(404, "Not here") },
  "no-sign-in": refuses(401, '{"error":"invalid_token"}', {
    "www-authenticate": 'Bearer error="invalid_token"',
  }),
  down: refuses(503),
  "method-refused": refuses(405, "no"),
  accepted: refuses(204),
  moved: refuses(302, "", { location: "/elsewhere" }),
  "not-modified": refuses(304),
  "near-moved": moves(307, (state) => `${state.base}/new`),
  "near-moved-get": moves(303, (state) => `${state.base}/new`),
  "near-moved-302": moves(302, (state) => `${state.base}/new`),
  "near-moved-away": moves(308, () => "https://other.example/x"),
  "near-moved-port": moves(301, () => "http://192.0.2.2:9/x"),
  "near-moved-nowhere": { host: "near", ...refuses(301) },
  "near-moved-wrong": moves(301, () => "http://[x"),
  "near-moved-credentials": moves(307, (_state, asked) => `https://a:b@${asked.headers.host}/x`),
  "near-moved-metadata": moves(307, () => "http://169.254.169.254/x"),
  "near-not-modified": { host: "near", ...refuses(304) },
  "near-loop": {
    host: "near",
    serve: (_asked, state) => text(307, "", { location: `${state.base}/again` }),
  },
  "initialize-error": {
    serve: usual({
      initialize: (message) => json(failed(message.id, -32603, "broken", { why: 1 })),
    }),
  },
  "initialize-url-error": {
    serve: usual({
      initialize: (message) => json(failed(message.id, -32042, "open it", { elicitations: [] })),
    }),
  },
  "list-error": {
    serve: usual({ "tools/list": (message) => json(failed(message.id, -32302, "expired")) }),
  },
  "list-refused": { serve: usual({ "tools/list": () => text(500, "oops") }) },
  "initialized-refused": { serve: usual({ "notifications/initialized": () => text(400, "no") }) },
  "initialized-answered": { serve: usual({ "notifications/initialized": () => json("{}") }) },
  "old-version": { serve: usual(init({ ...WELCOME, protocolVersion: "2024-10-07" })) },
  "other-version": { serve: usual(init({ ...WELCOME, protocolVersion: "1999-01-01" })) },
  "unknown-certificate": { serve: usual(), host: "unknown" },
  "other-names": { serve: usual(), host: "other" },
  "other-names-here": { serve: usual(), host: "local" },
  closes: { serve: () => undefined },
  "closes-near": { host: "near", serve: () => undefined },
  "cut-off": { serve: () => ({ ...json('{"jsonrpc"', { "content-length": "100" }), cut: true }) },
  "cut-off-chunks": { serve: () => ({ ...json('{"jsonrpc"'), cut: true }) },
  "cut-off-page": {
    serve: () => ({ ...text(500, "half", { "content-length": "100" }), cut: true }),
  },
  "too-long": {
    serve: usual({
      "tools/list": () => ({
        ...json("[", { "content-length": String(17 * 1024 * 1024) }),
        cut: true,
      }),
    }),
  },
  "too-much": { serve: usual({ "tools/list": () => json(`"${"a".repeat(17 * 1024 * 1024)}"`) }) },
  "too-much-page": {
    serve: usual({ "tools/list": () => text(500, "a".repeat(17 * 1024 * 1024)) }),
  },
  "too-much-gzip": {
    serve: usual({ "tools/list": () => packed(json(`"${"a".repeat(17 * 1024 * 1024)}"`)) }),
  },
  "many-events": {
    serve: usual({
      "tools/list": (message) =>
        events(
          ...Array.from({ length: 40 }, () => event(`"${"a".repeat(1024 * 1024)}"`)),
          event(said(message.id, { tools: [TOOL] })),
        ),
    }),
  },
  resumed: {
    serve: usual({
      "tools/list": (message, state) => {
        state.id = message.id;
        return events("id: 5\nretry: 30\ndata:\n\n");
      },
      GET: (asked, state) =>
        asked.headers["last-event-id"] === "5"
          ? events(event(said(state.id, { tools: [named("later")] }), { id: 6 }))
          : text(405),
    }),
  },
  "resumed-later": {
    serve: usual({
      "tools/list": (message, state) => {
        state.id = message.id;
        return events("id: 5\nretry: 30\ndata:\n\n");
      },
      GET: (asked, state) => {
        if (asked.headers["last-event-id"] !== "5") return text(405);
        state.count.get = (state.count.get ?? 0) + 1;
        return state.count.get === 1
          ? text(500)
          : events(event(said(state.id, { tools: [named("later")] })));
      },
    }),
  },
  "never-answers": { serve: () => "open", limit: 700 },
  "never-answers-near": { host: "near", serve: () => "open", limit: 700 },
  "stream-never-answers": { serve: () => ({ ...events(": wait\n\n"), open: true }), limit: 700 },
  "list-never-answers": { slow: true, serve: usual({ "tools/list": () => "open" }) },
  "stream-ends": { slow: true, serve: usual({ "tools/list": () => events(": nothing\n\n") }) },
  older: older(),
  "older-near": { ...older(), host: "near", headers: [["x-key", "1"]] },
  "older-elsewhere": older({ address: () => "https://other.example/ask" }),
  "older-wrong-address": older({ address: () => "http://[x" }),
  "older-refuses": older({ "tools/list": () => text(500, "oops") }),
  "older-ping": older({
    "tools/list": (message, _state, tell) => {
      tell({ jsonrpc: "2.0", id: 5, method: "ping" });
      setTimeout(() => tell(said(message.id, { tools: [TOOL] })), 60);
    },
  }),
  "older-newer": { transport: "sse", serve: usual() },
  "older-missing": { transport: "sse", ...refuses(404, "x") },
  "older-nothing": { transport: "sse", ...refuses(204) },
  "older-page": { transport: "sse", ...refuses(200, "<html>", { "content-type": "text/html" }) },
  "older-ends": { transport: "sse", serve: () => events(": bye\n\n") },
  "older-closes": { transport: "sse", serve: () => undefined },
  "older-closes-near": { transport: "sse", host: "near", serve: () => undefined },
  "older-moved": { transport: "sse", ...refuses(302, "", { location: "/x" }) },
};

/** Servers that are nowhere, or must not be asked. */
export const places = [
  ["http://127.0.0.1:2/x", {}],
  ["http://192.0.2.2:2/x", {}],
  ["http://192.0.2.2:2/x", { transport: "sse" }],
  ["http://127.0.0.1:2/x", { transport: "sse" }],
  ["http://127.0.0.1:6000/x", {}],
  ["http://192.0.2.2:6000/x", {}],
  ["https://192.0.2.2:2/x", {}],
  ["https://127.0.0.1:2/x", {}],
  ["http://localhost:2/x", {}],
  ["http://nowhere.localhost:2/x", {}],
  ["http://nowhere.local:2/x", {}],
  ["https://nowhere.invalid/x", {}],
  ["https://nowhere.invalid/x", { allowPrivate: false }],
  ["https://nowhere.invalid/x", { allowPrivate: false, transport: "sse" }],
  ["http://nowhere.invalid/x", {}],
  ["http://nowhere.invalid/x", { allowPrivate: false }],
  ["http://127.0.0.1:2/x", { allowPrivate: false }],
  ["http://10.0.0.1/x", { allowPrivate: false }],
  ["https://10.0.0.1/x", { allowPrivate: false }],
  ["https://localhost/x", { allowPrivate: false }],
  ["https://a.internal/x", { allowPrivate: false }],
  ["https://169.254.169.254/x", {}],
  ["http://169.254.169.254/x", {}],
  ["https://169.254.1.1/x", {}],
  ["https://169.254.1.1/x", { allowPrivate: false }],
  ["https://metadata.google.internal/x", {}],
  ["https://[::1]:2/x", { allowPrivate: false }],
  ["https://[::1]:2/x", {}],
  ["http://[::1]:2/x", {}],
  ["http://93.184.216.34/x", {}],
  ["https://198.18.0.1/x", { allowPrivate: false }],
  ["ftp://127.0.0.1/x", {}],
  ["https://a:b@127.0.0.1/x", {}],
  ["https://127.0.0.1/x#y", {}],
  [`https://127.0.0.1/${"x".repeat(2_100)}`, {}],
  ["nonsense", {}],
  ["", {}],
];
