// Stands in for model providers and Expo's push service. Both APIs reach it as their HTTPS proxy, and it ends TLS itself
// with a certificate made for the run. What it answers is in the key or the token it is sent.
import { mkdtempSync, rmSync } from "node:fs";
import http from "node:http";
import https from "node:https";
import { tmpdir } from "node:os";
import { join } from "node:path";
import * as apps from "./app-providers.mjs";
import { authority, certificate } from "./certificates.mjs";
import * as chats from "./chat-apps.mjs";
import * as github from "./github.mjs";
import * as logins from "./login-gateway.mjs";
import * as memory from "./memory-services.mjs";
import { SITES, visit } from "./sites.mjs";
import * as tools from "./tool-servers.mjs";
import * as sources from "./tool-sources.mjs";

const PORT = 3954;
const HOSTS = [
  ...["api.groq.com", "openrouter.ai", "chatgpt.com", "auth.openai.com", "api.openai.com"],
  ...["models.example.com", "ollama.com", "api.deepinfra.com", "api.concentrate.ai"],
  ...["api.anthropic.com", "platform.claude.com", "exp.host"],
  ...Object.keys(SITES),
  ...tools.NAMES,
  ...sources.NAMES,
  ...github.NAMES,
  ...apps.NAMES,
  ...logins.NAMES,
  ...memory.NAMES,
  ...chats.NAMES,
];

/** Every request, with who asked in its key. */
export const asked = [];

const models = (...ids) => ({ data: ids.map((id) => ({ id })) });
const plan = (slug, extra) => ({ slug, visibility: "list", supported_in_api: true, ...extra });
const KNOWN = ["openai/gpt-oss-120b", "openai/gpt-oss-20b", "qwen/qwen3.8-27b"];

/** The answers to a key by the word it ends in. */
const LISTS = {
  full: () => [200, models(...KNOWN, "openai/gpt-oss-20b-0901", "new-10", "new-9", "whisper-new")],
  other: () => [200, models("qwen/qwen3.8-27b", "only-here", "a embed")],
  strange: () => [200, models("x", "y")],
  empty: () => [200, models()],
  refused: () => [401, { error: "no" }],
  broken: () => [200, "<html>"],
  huge: () => [200, models("x".repeat(300), ...KNOWN)],
  moved: () => [302, "", { location: "https://openrouter.ai/" }],
  down: () => [500, "down"],
};
const PLANS = {
  plus: [
    plan("gpt-6-luna", { supported_reasoning_levels: [{ effort: "low" }, { effort: "ultra" }] }),
    plan("gpt-6.3-astra", { context_window: 9_000, input_modalities: ["text"] }),
    plan("gpt-new", { input_modalities: ["text", "image"], context_window: 77_000 }),
    plan("gpt-hidden", { visibility: "hide" }),
  ],
  pro: [
    plan("gpt-6-luna"),
    plan("gpt-pro-only", { supported_reasoning_levels: [{ effort: "x" }] }),
  ],
  strange: [plan("nothing-known")],
  odd: [{ slug: 4 }],
};
const IMAGES = [
  ["openai/gpt-image-2", "OpenAI: GPT Image 2", ["text", "image"], ["image"]],
  ["a/draws", "Draws", ["text"], ["image", "text"]],
  ["a/reads", "Reads", ["image"], ["text"]],
  ["no good id", "Bad", ["text"], ["image"]],
];

const many = (count, size = 1) => ({
  data: Array.from({ length: count }, (_, at) => ({ id: `${at}`.padStart(size, "x") })),
});
const named = (name, more) => ({ data: [{ id: "a", name, ...more }] });
/** Pages of three models, by the last id that was seen. */
const PAGES = { "": ["a", "b"], b: ["c & d"], "c & d": ["e"] };
/** What a member's own server answers, by the first word of its path. */
const SERVERS = {
  list: () => [
    200,
    {
      data: [
        { id: "a", display_name: "A" },
        { id: " b ", display_name: " ", name: " Bee " },
        { id: "10", name: "Ten" },
        { id: "2", name: "\u202Eodd" },
        { id: "a", name: "A again" },
        { id: "long", name: "x".repeat(257), metadata: { tags: ["image"] } },
        ...[{ id: 4 }, { id: "" }, "text", null, 7, { id: "__proto__", name: "Own" }],
      ],
    },
  ],
  models: () => [200, { data: "no", models: [{ id: "m" }, { slug: "n" }] }],
  none: () => [200, { error: "nothing here" }],
  null: () => [200, null],
  empty: () => [200, models()],
  blank: () => [200, ""],
  html: () => [200, "<html>"],
  marked: () => [200, `\ufeff${JSON.stringify(models("m"))}`],
  silent: () => [204, ""],
  300: () => [300, "{}"],
  304: () => [304, ""],
  moved: () => [301, "", { location: "https://openrouter.ai/" }],
  401: () => [401, { error: "no" }],
  404: () => [404, "x".repeat(3_000_000)],
  500: () => [500, "down"],
  full: () => [200, many(4_000)],
  over: () => [200, many(4_001)],
  known: () => [200, many(8_000)],
  long: () => [200, many(1, 257)],
  widest: () => [200, many(1, 256)],
  large: () => [200, `{"data":[{"id":"m"}],"rest":"${"x".repeat(2_100_000)}"}`],
  huge: () => [200, `{"data":[{"id":"m"}],"rest":"${"x".repeat(8_400_000)}"}`],
  chunks: () => [200, `{"data":[{"id":"m"}],"rest":"${"x".repeat(2_100_000)}"}`, { chunked: true }],
  cut: () => [200, '{"data":[', { "content-length": "4000" }],
  late: () => [200, models("m"), { wait: "6000" }],
  echo: (headers) => [
    200,
    named(headers.authorization ?? headers["x-api-key"] ?? "none", {
      display_name: headers["x-more"],
    }),
  ],
  pages: (_, after) => {
    const ids = PAGES[after] ?? [];
    return [200, { ...models(...ids), has_more: after !== "c & d", last_id: ids.at(-1) }];
  },
  circles: () => [200, { ...models("a"), has_more: true, last_id: "a" }],
  lost: () => [200, { ...models("a"), has_more: true, last_id: " " }],
  bare: () => [200, { ...models(), has_more: true, last_id: "a" }],
  more: (_, after) => [200, { ...many(2_000), has_more: true, last_id: `${after}x` }],
};

const HOUR = 3_600;
const span = (used_percent, hours, more) => ({
  used_percent,
  limit_window_seconds: hours * HOUR,
  reset_at: 1_900_000_000,
  ...more,
});
const spans = (primary_window, secondary_window) => ({
  rate_limit: { primary_window, secondary_window },
});
/** How much of a ChatGPT subscription is used, by the word its sign-in ends in. */
const USED = {
  plain: () => [200, spans(span(12.5, 5), span(40, 168))],
  same: () => [200, spans(span(3, 5), span(7, 24))],
  fuller: () => [200, spans(span(7, 192), span(3, 168))],
  month: () => [200, spans(null, span(250, 720, { reset_at: 1_900_000_000.4567 }))],
  after: () => [200, spans(span(1, 5, { reset_at: null, reset_after_seconds: 9.5 }))],
  far: () => [200, spans(span(1, 5, { reset_at: 1e15 }), span(1, 168, { reset_at: -4 }))],
  zero: () => [200, spans(span(1, 0), { used_percent: "9" })],
  odd: () => [200, spans(span("9", 5), span(1, 168))],
  minus: () => [200, spans(span(-1, 5), span(1, 168))],
  list: () => [200, spans([span(1, 5)])],
  none: () => [200, spans()],
  null: () => [200, { rate_limit: null }],
  blank: () => [200, ""],
  html: () => [200, "<html>"],
  huge: () => [200, { ...spans(span(1, 5)), rest: "x".repeat(70_000) }],
  refused: () => [401, { error: "no" }],
  moved: () => [307, "", { location: "https://chatgpt.com/" }],
  flaky: (time) => (time < 2 ? USED.plain() : USED.refused()),
  lost: (time) => (time < 2 ? USED.plain() : USED.none()),
};
const filled = (utilization, resets_at) => ({ utilization, resets_at });
const TILL = "2030-03-04T05:06:07.891234+02:00";
/** The same of a Claude one. */
const SPENT = {
  plain: () => [200, { five_hour: filled(33, TILL), seven_day: filled(0, null), more: 1 }],
  week: () => [200, { five_hour: null, seven_day: filled(120, 1_900_000_000) }],
  odd: () => [200, { five_hour: filled(null, TILL) }],
  text: () => [200, { five_hour: "full" }],
  times: () => [200, { five_hour: filled(1, "soon"), seven_day: filled(1, true) }],
  array: () => [200, []],
  none: () => [200, {}],
  refused: () => [403, { error: "no" }],
};
/** How often each sign-in asked. */
const times = new Map();
function used(answers, word, token) {
  times.set(token, (times.get(token) ?? 0) + 1);
  return (answers[word] ?? answers.none)(times.get(token));
}

const ticket = (value) => [200, { data: value }];
const failed = (error, message) => ({ status: "error", message, details: { error } });
/** What becomes of a push, by the word the phone's token ends in. */
const PUSHED = {
  taken: () => ticket({ status: "ok", id: "ticket-taken" }),
  listed: () => ticket([null, { status: "ok", id: "ticket-listed" }, { status: "ok", id: "no" }]),
  unnamed: () => ticket({ status: "ok" }),
  null: () => [200, null],
  odd: () => ticket("taken"),
  gone: () => ticket(failed("DeviceNotRegistered", "It is gone")),
  late: (time) => (time < 2 ? [429, { errors: [{ code: "TOO_MANY" }] }] : PUSHED.taken()),
  later: (time) => (time < 3 ? ticket([failed("MessageRateExceeded")]) : PUSHED.taken()),
  latest: () => ticket(failed("MessageRateExceeded")),
  down: () => [502, "down"],
  cut: () => [200, "{", { "content-length": "4000" }],
  blank: () => [200, ""],
  html: () => [200, "<html>"],
  huge: () => [200, { data: { status: "ok", id: "x".repeat(70_000) } }],
  refused: () => [401, { error: "no" }],
  unknown: () => [200, { errors: [{ code: "UNAUTHORIZED", message: "Who?" }] }],
  errors: () => [400, { errors: [{ message: "First" }, { code: "SECOND" }] }],
  worded: () => ticket([failed("MessageTooBig", "Too big"), failed("MessageTooBig")]),
  plain: () => ticket({ status: "error" }),
  missing: () => [404, {}],
};

function answer(method, host, path, headers, body) {
  if (host in SITES) return visit(host, path);
  if (apps.isProvider(host)) return apps.answer({ method, host, path, headers, body });
  if (logins.isGateway(host)) return logins.answer({ method, host, path, headers, body });
  if (memory.isMemory(host, path)) return memory.answer({ method, host, path, headers, body });
  if (chats.isChatApp(host)) return chats.answer({ method, host, path, headers, body });
  if (host === "exp.host") {
    const { to } = JSON.parse(body);
    return used({ ...PUSHED, none: PUSHED.missing }, to.match(/-(\w+)]$/)?.[1], to);
  }
  if (github.isGitHub(host)) return github.answer({ method, host, path, headers, body });
  if (sources.isSource(host)) return sources.answer({ method, host, path, headers, body });
  const token = headers.authorization?.replace("Bearer ", "") ?? "";
  const word = token.split("-").at(-1);
  if (host === "api.anthropic.com") return used(SPENT, word, token);
  if (host === "platform.claude.com") {
    const { refresh_token: given } = JSON.parse(body);
    if (given.endsWith("-ended")) return [400, { error: "invalid_grant" }];
    if (given.endsWith("-down")) return [502, { error: { type: "invalid_grant" } }];
    return [
      200,
      { access_token: `new-${given}`, refresh_token: `again-${given}`, expires_in: 30_000 },
    ];
  }
  if (host === "auth.openai.com") {
    const given = new URLSearchParams(body).get("refresh_token") ?? "";
    if (given.endsWith("-ended")) return [400, { error: { code: "refresh_token_reused" } }];
    const [account] = given.split("|");
    return [200, { ...renewed(given, account), refresh_token: `${given}2`, expires_in: 86_400 }];
  }
  if (host === "chatgpt.com") {
    const claims = JSON.parse(Buffer.from(token.split(".")[1] ?? "e30", "base64url"));
    if (path.endsWith("/usage")) return used(USED, claims.plan, token);
    return [200, { models: PLANS[claims.plan] ?? [] }];
  }
  if (host === "ollama.com" && path === "/api/balance") return LISTS[word]?.() ?? [200, {}];
  if (path.startsWith("/v1/me")) return LISTS[word]?.() ?? [200, {}];
  const { pathname, searchParams } = new URL(path, "http://x");
  const own = SERVERS[pathname.split("/").at(2)];
  if (own) return own(headers, searchParams.get("after_id") ?? "");
  if (path === "/v1/openai/models" || host === "ollama.com") {
    const tagged = (id, ...tags) => ({ id, metadata: { tags } });
    const data = [tagged("chats", "chat", "x"), tagged("draws", "image"), tagged("plain")];
    return [200, { data: [...data, { id: "odd", metadata: { tags: "image" } }] }];
  }
  if (path.endsWith("/images/models")) {
    const entry = ([id, name, input_modalities, output_modalities]) => ({
      ...{ id, name },
      architecture: { input_modalities, output_modalities },
    });
    return [200, { data: IMAGES.map(entry) }];
  }
  if (path.endsWith("/videos/models"))
    return [
      200,
      {
        data: [
          { id: "v/four", name: "Four", supported_durations: [4, 8] },
          { id: "v/eight", name: "Eight", supported_durations: [8] },
          { id: "v/none", name: "None" },
        ],
      },
    ];
  if (path.endsWith("/key")) return [word === "refused" ? 401 : 200, {}];
  return (LISTS[word] ?? LISTS.down)();
}

/** A sign-in's token, which says who it is for and what the plan has. */
export function token(plan, account, extra = {}) {
  const claims = { plan, "https://api.openai.com/auth": { chatgpt_account_id: account }, ...extra };
  return `h.${Buffer.from(JSON.stringify(claims)).toString("base64url")}.s`;
}
const renewed = (given, account) => ({ access_token: token(given.split("-").at(-1), account) });

/** Starts it, and answers the settings by which an API reaches it. */
export async function start() {
  const folder = mkdtempSync(join(tmpdir(), "rakazo-providers-"));
  const ca = authority(folder);
  const { key, cert } = certificate(
    folder,
    HOSTS.map((host) => `DNS:${host}`),
  );
  process.on("exit", () => rmSync(folder, { recursive: true, force: true }));
  const serve = (request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", async () => {
      const { host, ...headers } = request.headers;
      const body = Buffer.concat(chunks).toString();
      if (tools.isTool(host)) {
        const told = tools.answer(request, body);
        response.writeHead(told.status, told.headers);
        response.end(told.body);
        return;
      }
      const told = await answer(request.method, host, request.url, headers, body);
      const [status, value, extra] = told;
      const sent = ["authorization", "accept", "content-type", "chatgpt-account-id", "originator"];
      sent.push("x-api-key", "anthropic-version", "anthropic-beta", "x-more", "x-other");
      if (host in SITES) sent.push("user-agent");
      const kept = Object.fromEntries(sent.map((name) => [name, headers[name]]));
      const line = JSON.stringify([request.method, host, request.url, kept, body]);
      // Both APIs read the lists of plugins whatever is compared.
      const keeps = [github.isGitHub, apps.isProvider, logins.isGateway, memory.isMemory];
      keeps.push(chats.isChatApp);
      const isKept = keeps.some((is) => is(host, request.url));
      if (!isKept) asked.push(line);
      if (!status) {
        response.destroy();
        return;
      }
      const { chunked, wait = "0", ...more } = extra ?? {};
      const isText = typeof value === "string" || Buffer.isBuffer(value);
      const text = isText ? value : JSON.stringify(value);
      if (!chunked && text.length) more["content-length"] ??= Buffer.byteLength(text);
      setTimeout(() => {
        response.writeHead(status, { "content-type": "application/json", ...more });
        if (Number(more["content-length"]) > Buffer.byteLength(text))
          response.write(text, () => response.destroy());
        else response.end(text);
      }, Number(wait));
    });
  };
  const inner = https.createServer({ key, cert }, serve);
  // Also a server on the member's own computer, which nothing asks through the proxy.
  const proxy = http.createServer(serve);
  proxy.on("connect", ({ url }, socket) => {
    socket.on("error", () => socket.destroy());
    socket.write("HTTP/1.1 200 OK\r\n\r\n");
    (/:80(80)?$/.test(url) ? proxy : inner).emit("connection", socket);
  });
  await new Promise((resolve) => proxy.listen(PORT, "127.0.0.1", resolve));
  proxy.unref();
  return {
    HTTPS_PROXY: `http://127.0.0.1:${PORT}`,
    HTTP_PROXY: `http://127.0.0.1:${PORT}`,
    NO_PROXY: "127.0.0.1,localhost",
    NODE_USE_ENV_PROXY: "1",
    NODE_EXTRA_CA_CERTS: ca,
    NODE_OPTIONS: `--import ${new URL("resolve.mjs", import.meta.url)}`,
    RAKAZO_TEST_RESOLVES_TO: "93.184.216.34",
    RAKAZO_LIVE_MODEL_CATALOG: "on",
  };
}
