// Stands in for model providers. Both APIs reach it as their HTTPS proxy, and it ends TLS itself
// with a certificate made for the run. What it answers is in the key or the token it is sent.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import https from "node:https";
import { tmpdir } from "node:os";
import { join } from "node:path";

const PORT = 3954;
const HOSTS = [
  ...["api.groq.com", "openrouter.ai", "chatgpt.com", "auth.openai.com", "api.openai.com"],
  ...["models.example.com", "ollama.com", "api.deepinfra.com", "api.concentrate.ai"],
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

function answer(host, path, headers, body) {
  const token = headers.authorization?.replace("Bearer ", "") ?? "";
  const word = token.split("-").at(-1);
  if (host === "auth.openai.com") {
    const given = new URLSearchParams(body).get("refresh_token") ?? "";
    if (given.endsWith("-ended")) return [400, { error: { code: "refresh_token_reused" } }];
    const [account] = given.split("|");
    return [200, { ...renewed(given, account), refresh_token: `${given}2`, expires_in: 86_400 }];
  }
  if (host === "chatgpt.com") {
    const claims = JSON.parse(Buffer.from(token.split(".")[1] ?? "e30", "base64url"));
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

function certificates(folder) {
  const file = (name) => join(folder, name);
  const run = (...args) => execFileSync("openssl", args, { stdio: "ignore" });
  const key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"];
  run(
    "req",
    "-x509",
    ...key,
    "-keyout",
    file("ca.key"),
    "-out",
    file("ca.pem"),
    "-days",
    "2",
    "-subj",
    "/CN=Parity",
    "-addext",
    "keyUsage=critical,keyCertSign",
  );
  run("req", ...key, "-keyout", file("key.pem"), "-out", file("request.pem"), "-subj", "/CN=fake");
  writeFileSync(file("names"), `subjectAltName=${HOSTS.map((host) => `DNS:${host}`).join(",")}`);
  run(
    "x509",
    "-req",
    "-in",
    file("request.pem"),
    "-CA",
    file("ca.pem"),
    "-CAkey",
    file("ca.key"),
    "-CAcreateserial",
    "-days",
    "2",
    "-extfile",
    file("names"),
    "-out",
    file("cert.pem"),
  );
  return {
    ca: file("ca.pem"),
    key: readFileSync(file("key.pem")),
    cert: readFileSync(file("cert.pem")),
  };
}

/** Starts it, and answers the settings by which an API reaches it. */
export async function start() {
  const folder = mkdtempSync(join(tmpdir(), "rakazo-providers-"));
  const { ca, key, cert } = certificates(folder);
  process.on("exit", () => rmSync(folder, { recursive: true, force: true }));
  const serve = (request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const { host, ...headers } = request.headers;
      const body = Buffer.concat(chunks).toString();
      const [status, value, extra] = answer(host, request.url, headers, body);
      const sent = ["authorization", "accept", "content-type", "chatgpt-account-id", "originator"];
      sent.push("x-api-key", "anthropic-version", "x-more", "x-other");
      const kept = Object.fromEntries(sent.map((name) => [name, headers[name]]));
      asked.push(JSON.stringify([request.method, host, request.url, kept, body]));
      const { chunked, wait = "0", ...more } = extra ?? {};
      const text = typeof value === "string" ? value : JSON.stringify(value);
      if (!chunked && text) more["content-length"] ??= Buffer.byteLength(text);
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
  proxy.on("connect", (_, socket) => {
    socket.on("error", () => socket.destroy());
    socket.write("HTTP/1.1 200 OK\r\n\r\n");
    inner.emit("connection", socket);
  });
  await new Promise((resolve) => proxy.listen(PORT, "127.0.0.1", resolve));
  proxy.unref();
  return {
    HTTPS_PROXY: `http://127.0.0.1:${PORT}`,
    NO_PROXY: "127.0.0.1,localhost",
    NODE_USE_ENV_PROXY: "1",
    NODE_EXTRA_CA_CERTS: ca,
    NODE_OPTIONS: `--import ${new URL("resolve.mjs", import.meta.url)}`,
    RAKAZO_TEST_RESOLVES_TO: "93.184.216.34",
    RAKAZO_LIVE_MODEL_CATALOG: "on",
  };
}
