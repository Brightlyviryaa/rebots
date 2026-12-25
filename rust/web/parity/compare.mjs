#!/usr/bin/env node
// Sends the same requests to the TypeScript and the Rust web server and reports every difference
// in what the client, the API and the computer screen see.
// Usage: node rust/web/parity/compare.mjs <rakazo-web binary> [--verbose]
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { build } from "esbuild";

const { WebSocketServer } = createRequire(
  new URL("../../../packages/adapters/package.json", import.meta.url),
)("ws");
const repo = path.resolve(import.meta.dirname, "../../..");
const rustBinary = path.resolve(process.argv[2]);
// The bundle finds the app and the clipboard bridge from where it sits, as in a deployment.
const work = fs.mkdtempSync(path.join(tmpdir(), "rakazo-web-parity-"));
process.on("exit", () => fs.rmSync(work, { recursive: true, force: true }));
const root = path.join(work, "apps/web");
const tsEntry = path.join(root, "dist-server/index.js");
const bridge = "infra/sandboxes/computer/clipboard-bridge.js";
fs.cpSync(path.join(repo, bridge), path.join(work, bridge));
await build({
  entryPoints: [path.join(repo, "apps/web/server/standalone-server.ts")],
  outfile: tsEntry,
  bundle: true,
  platform: "node",
  format: "esm",
  target: "node24",
  banner: {
    js: 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);',
  },
});
const SECRET = "test-screen-proxy-secret-0123456789abcdef";
const TOKEN = "desktop-token";

function write(file, content, mtime) {
  fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
  fs.writeFileSync(path.join(root, file), content);
  if (mtime) fs.utimesSync(path.join(root, file), mtime, mtime);
}
const page = '<html><head><title>app</title><meta content="/og-image.png"></head></html>';
write("dist/index.html", page, 1_760_000_000.1234);
write("dist/build-id", "20261224000000\n");
write("dist/assets/app-1.js", "export {};", 1_760_000_000.9996);
write("dist/about.html", "about");
write("dist/docs/index.html", "docs");
write("dist/a b é.txt", "spaced");
write("dist/favicon.ico", "icon");
write("dist/large.wasm", Buffer.alloc(3_000_000, 7));
write(
  "theme/theme.json",
  '{"dark":{"background":"#123456"},"radius":"4px","fonts":{"sans":"Inter, sans-serif","files":[{"family":"Inter","file":"inter.woff2"}]}}',
);
write("theme/inter.woff2", "font");
write("secret.txt", "outside dist");

const listen = (server) =>
  new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server.address().port)));

// The computer's screen: noVNC pages, files, failures, and a socket that echoes.
const seen = [];
const screen = http.createServer((req, res) => {
  seen.push(["screen", req.method, req.url, visible(req.headers)]);
  if (req.url.startsWith("/fail")) return res.writeHead(503).end("busy");
  if (req.url.startsWith("/huge/vnc.html")) {
    return res.writeHead(200, { "content-type": "text/html" }).end("x".repeat(1_100_000));
  }
  if (req.url.startsWith("/gzip/vnc.html")) {
    return res.writeHead(200, { "content-type": "text/html", "content-encoding": "gzip" }).end("z");
  }
  if (/vnc(_lite)?\.html|embed\.html/.test(req.url)) {
    res.writeHead(200, {
      "content-type": "text/html; charset=utf-8",
      "set-cookie": ["a=1", "b=2"],
      "clear-site-data": '"*"',
      etag: '"1"',
      "content-security-policy": "sandbox allow-same-origin",
      "x-frame-options": "DENY",
    });
    return res.end(
      '<html><head></head><body><script type="module" src="./app/ui.js"></script></body></html>',
    );
  }
  let body = "";
  req.on("data", (chunk) => (body += chunk));
  req.on("end", () => {
    res.writeHead(req.url.startsWith("/missing") ? 404 : 200, {
      "content-type": "text/javascript",
      "cache-control": "max-age=60",
      "set-cookie": "x=1",
      "x-dup": ["1", "2"],
    });
    res.end(`file ${body}`);
  });
});
screen.on("upgrade", (req, socket, head) => {
  seen.push(["screen-socket", req.url, visible(req.headers)]);
  socket.on("error", () => {});
  if (req.url.startsWith("/refuse")) {
    return socket.end("HTTP/1.1 403 Forbidden\r\nSet-Cookie: a=1\r\nContent-Length: 2\r\n\r\nno");
  }
  socket.write(
    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSet-Cookie: a=1\r\nSec-WebSocket-Accept: x\r\n\r\nRFB 003.008\n",
  );
  if (head.length) socket.write(head);
  socket.pipe(socket);
});
const screenPort = await listen(screen);
const tunnelServer = http.createServer();
const tunnels = new WebSocketServer({ server: tunnelServer });
tunnels.on("connection", (ws, req) => {
  seen.push(["tunnel", req.headers["x-tunnel-key"]]);
  const socket = net.connect(screenPort, "127.0.0.1");
  ws.on("message", (data) => socket.write(data));
  ws.on("close", () => socket.destroy());
  ws.on("error", () => {});
  socket.on("data", (data) => ws.send(data));
  socket.on("close", () => ws.close());
  socket.on("error", () => ws.close());
});
const tunnelPort = await listen(tunnelServer);

function visible(headers) {
  // Both speak HTTP/1.1 their own way: connection management is not part of the contract.
  const { connection: _c, "keep-alive": _k, "transfer-encoding": _t, ...rest } = headers;
  return Object.fromEntries(
    Object.entries(rest)
      .map(([name, value]) => [name, String(value).replaceAll(String(current), "<web>")])
      .sort(([a], [b]) => (a < b ? -1 : 1)),
  );
}

// The API: the screen authority, an echo, and sockets.
const api = http.createServer((req, res) => {
  const chunks = [];
  req.on("data", (chunk) => chunks.push(chunk));
  req.on("error", () => {});
  req.on("end", () => {
    const body = Buffer.concat(chunks);
    if (req.url === "/api/internal/screen-target") {
      const asked = JSON.parse(body).path;
      seen.push([
        "authority",
        req.method,
        asked,
        req.headers.authorization,
        req.headers["content-type"],
      ]);
      const [, , , policy, sealed] = asked.split("/");
      const kind = sealed.split(".")[1];
      const rest = asked.slice(asked.indexOf(sealed) + sealed.length) || "/";
      if (kind === "denied") return res.writeHead(403).end();
      if (kind === "down") return res.writeHead(500).end();
      if (kind === "limited") return res.writeHead(429).end();
      if (kind === "moved") return res.writeHead(302, { location: "/x" }).end();
      if (kind === "garbage") return res.end("not json");
      if (kind === "partial") return res.end('{"hostname":"x"}');
      return res.end(
        JSON.stringify({
          protocol: "http:",
          hostname: "127.0.0.1",
          port: kind === "dead" ? 1 : screenPort,
          path: rest,
          interactive: policy === "control",
          ...(kind === "tunnel"
            ? { tunnel: `ws://127.0.0.1:${tunnelPort}/t`, headers: { "x-tunnel-key": "k" } }
            : { headers: { Cookie: "provider=1" } }),
        }),
      );
    }
    seen.push(["api", req.method, req.url, visible(req.headers), hash(body)]);
    if (req.url.startsWith("/api/drop")) return req.socket.destroy();
    if (req.url.startsWith("/api/status")) {
      return res
        .writeHead(418, { "x-frame-options": "DENY", "set-cookie": ["a=1", "b=2"] })
        .end("t");
    }
    if (req.url.startsWith("/rpc/stream")) {
      res.writeHead(200, { "content-type": "text/event-stream" });
      res.write("data: 1\n\n");
      return setTimeout(() => res.end("data: 2\n\n"), 20);
    }
    if (req.url.startsWith("/rpc/cut")) {
      res.writeHead(200, { "content-type": "text/plain", "content-length": "100" });
      res.write("partial");
      return setTimeout(() => res.destroy(), 20);
    }
    res.end(body.length ? hash(body) : "ok");
  });
});
api.on("upgrade", (req, socket, head) => {
  seen.push(["api-socket", req.url, visible(req.headers)]);
  socket.on("error", () => {});
  if (req.headers["x-refuse"]) {
    return socket.end("HTTP/1.1 401 Unauthorized\r\nX-Why: no\r\nContent-Length: 2\r\n\r\nno");
  }
  socket.write(
    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nX-Api: 1\r\n\r\nhi",
  );
  if (head.length) socket.write(head);
  socket.pipe(socket);
});
const apiPort = await listen(api);
const hash = (data) =>
  `${data.length}:${createHash("sha256").update(data).digest("hex").slice(0, 12)}`;

let current = 0;
async function start(command, args, extra) {
  const probe = net.createServer();
  const port = await listen(probe);
  await new Promise((resolve) => probe.close(resolve));
  const child = spawn(command, args, {
    env: {
      PATH: process.env.PATH,
      NODE_ENV: "production",
      API_PROXY_TARGET: `http://127.0.0.1:${apiPort}`,
      SCREEN_PROXY_SECRET: SECRET,
      RAKAZO_DESKTOP_STACK_TOKEN: TOKEN,
      WEB_PORT: String(port),
      ...extra,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let log = "";
  child.stderr.on("data", (chunk) => (log += chunk));
  await new Promise((resolve, reject) => {
    child.stdout.on("data", (chunk) => {
      log += chunk;
      if (log.includes("Web listening")) resolve();
    });
    child.once("exit", () => reject(new Error(`did not start: ${log}`)));
  });
  /** The log lines since the last call, without what differs on every run. */
  const events = () => {
    const lines = log.split("\n").filter((line) => line.startsWith("{"));
    log = "";
    return lines.map((line) => {
      const {
        timestamp,
        "screen.connection_id": id,
        "screen.duration_ms": ms,
        ...rest
      } = JSON.parse(line);
      return { ...rest, timed: [timestamp, id, ms].map((value) => typeof value) };
    });
  };
  return { port, events, stop: () => child.kill("SIGKILL") };
}

/** One raw request; resolves with everything the client saw once the server is done. */
function send(
  port,
  { method = "GET", url = "/", headers = {}, body, version = "1.1", after, wait },
) {
  return new Promise((resolve) => {
    const socket = net.connect(port, "127.0.0.1");
    const chunks = [];
    const lines = Object.entries({ Host: "app.example.test", ...headers }).flatMap(
      ([name, value]) => (value === null ? [] : [value].flat().map((one) => `${name}: ${one}`)),
    );
    const upgrading = "Upgrade" in headers;
    if (!upgrading) lines.push("Connection: close");
    if (body !== undefined && !headers["Transfer-Encoding"])
      lines.push(`Content-Length: ${body.length}`);
    socket.write(`${method} ${url} HTTP/${version}\r\n${lines.join("\r\n")}\r\n\r\n`);
    if (body !== undefined) socket.write(body);
    let sent = false;
    socket.on("data", (chunk) => {
      chunks.push(chunk);
      if (after && !sent) {
        sent = true;
        socket.write(after);
      }
    });
    const timer = upgrading ? setTimeout(() => socket.destroy(), wait ?? 120) : undefined;
    socket.on("error", () => {});
    socket.on("close", () => {
      clearTimeout(timer);
      resolve(parse(Buffer.concat(chunks), method));
    });
  });
}

function parse(raw, method) {
  const split = raw.indexOf("\r\n\r\n");
  if (split < 0) return { closed: true, raw: raw.toString("latin1") };
  const [status, ...lines] = raw.subarray(0, split).toString("latin1").split("\r\n");
  const headers = lines.map((line) => [
    line.slice(0, line.indexOf(":")).toLowerCase(),
    line.slice(line.indexOf(":") + 1).trim(),
  ]);
  const chunked = headers.some(
    ([name, value]) => name === "transfer-encoding" && value === "chunked",
  );
  let body = raw.subarray(split + 4);
  let complete = true;
  if (chunked) ({ body, complete } = dechunk(body));
  const length = headers.find(([name]) => name === "content-length")?.[1];
  if (length !== undefined && method !== "HEAD") complete = body.length === Number(length);
  // Repeated fields and one comma-joined field mean the same, except for cookies and policies.
  const merged = new Map();
  for (const [name, value] of headers) {
    const alone = name === "set-cookie" || name === "content-security-policy";
    const key = alone ? `${name} ${value}` : name;
    merged.set(key, [name, merged.has(key) ? `${merged.get(key)[1]}, ${value}` : value]);
  }
  const ignored = new Set([
    "date",
    "connection",
    "keep-alive",
    "transfer-encoding",
    "content-length",
  ]);
  return {
    status: Number(status.split(" ")[1]),
    headers: [...merged.values()]
      .filter(([name]) => !ignored.has(name))
      .sort((a, b) => (a.join() < b.join() ? -1 : 1)),
    body: body.length > 300 ? hash(body) : body.toString("latin1"),
    complete: status.includes(" 304") || complete,
  };
}

function dechunk(raw) {
  const parts = [];
  let at = 0;
  for (;;) {
    const end = raw.indexOf("\r\n", at);
    if (end < 0) return { body: Buffer.concat(parts), complete: false };
    const size = Number.parseInt(raw.subarray(at, end).toString(), 16);
    if (size === 0) return { body: Buffer.concat(parts), complete: true };
    parts.push(raw.subarray(end + 2, end + 2 + size));
    at = end + 2 + size + 2;
  }
}

const html = { Accept: "text/html" };
const far = Date.now() + 3_600_000;
const screenUrl = (kind, rest = "/vnc.html", policy = "view") =>
  `/novnc/session/${policy}/${far}.${kind}${rest}`;
const socketHeaders = {
  Connection: "Upgrade",
  Upgrade: "websocket",
  "Sec-WebSocket-Key": "k",
  "Sec-WebSocket-Version": "13",
  Cookie: "app=private",
  Origin: "https://app.example",
};
const challenge = "ab".repeat(16);
const probeUrl = "/.well-known/rakazo-desktop-stack";

const cases = {
  // Pages and files
  home: { headers: html },
  "home without accept": {},
  "home as json": { headers: { Accept: "application/json" } },
  "deep page": { url: "/chat/1?x=1", headers: html },
  "head page": { method: "HEAD", url: "/chat/1", headers: html },
  "post page": { method: "POST", url: "/chat/1", body: "x" },
  "own html": { url: "/about", headers: html },
  "own directory": { url: "/docs/", headers: html },
  "index itself": { url: "/index.html" },
  "script asking for the page": { url: "/chat", headers: { ...html, "Sec-Fetch-Dest": "script" } },
  asset: { url: "/assets/app-1.js" },
  "head asset": { method: "HEAD", url: "/assets/app-1.js" },
  "large file": { url: "/large.wasm" },
  "asset by etag": {
    url: "/assets/app-1.js",
    headers: { "If-None-Match": 'W/"10-1760000001000"' },
  },
  "missing asset": { url: "/assets/gone.js" },
  "posted missing asset": { method: "POST", url: "/assets/gone.js", body: "" },
  "asset climbing out": { url: "/assets/..%2F..%2Fsecret.txt" },
  "asset folder": { url: "/assets/" },
  "asset with a bad escape": { url: "/assets/%zz" },
  "asset with a slash": { url: "/assets/app-1.js/" },
  "encoded name": { url: "/a%20b%20%C3%A9.txt" },
  "encoded slash": { url: "/docs%2Findex.html" },
  "climbing out": { url: "/../secret.txt" },
  "climbing out, encoded": { url: "/%2e%2e/secret.txt" },
  "climbing back in": { url: "/docs/../about.html" },
  "null byte": { url: "/a%00b" },
  "bad utf-8": { url: "/%ff" },
  "very long name": { url: `/${"a".repeat(5_000)}` },
  favicon: { url: "/favicon.ico" },
  "double slash": { url: "//about.html" },
  "absolute form": { url: "http://evil.example/about.html", headers: html },
  "http 1.0": { url: "/about.html", version: "1.0" },
  options: { method: "OPTIONS", url: "/x" },
  // Headers
  "shared page": { url: "/p/abc", headers: html },
  review: { url: "/review?x", headers: html },
  "review folder": { url: "/review/1", headers: html },
  reviewer: { url: "/reviewer", headers: html },
  viewer: { url: "/html-viewer.html" },
  "computer screen": { url: "/computer-screen/screen.html" },
  "screen runtime": { url: "/computer-screen/sdk/ASP/container.html" },
  // Host
  "other host": { headers: { Host: "evil.example" } },
  "other host asking the api": { url: "/api/x", headers: { Host: "evil.example" } },
  "no host": { headers: { Host: null } },
  "address host": { headers: { ...html, Host: "10.1.2.3:80" } },
  "extra host": { headers: { ...html, Host: "x.wild.test" } },
  // Theme
  theme: { url: "/instance-theme.css" },
  "theme font": { url: "/instance-theme/font/0.woff2" },
  "theme font climbing": { url: "/instance-theme/font/..%2ftheme.json" },
  "theme font out of range": { url: "/instance-theme/font/9.woff2" },
  // Desktop probe
  "stack token": { url: probeUrl, headers: { "x-rakazo-desktop-stack-token": TOKEN } },
  "wrong stack token": { url: probeUrl, headers: { "x-rakazo-desktop-stack-token": "nope" } },
  "no stack token": { url: probeUrl },
  "stack challenge": { url: probeUrl, headers: { "x-rakazo-desktop-stack-challenge": challenge } },
  "stack challenge at loopback": {
    url: probeUrl,
    headers: { Host: "127.0.0.1:5173", "x-rakazo-desktop-stack-challenge": challenge },
  },
  "stack challenge at another loopback": {
    url: probeUrl,
    headers: { Host: "127.0.0.2", "x-rakazo-desktop-stack-challenge": challenge },
  },
  "stack challenge at ipv6": {
    url: probeUrl,
    headers: { Host: "[0:0::1]:80", "x-rakazo-desktop-stack-challenge": challenge },
  },
  "relayed stack challenge": {
    url: probeUrl,
    headers: { Via: "x", "x-rakazo-desktop-stack-challenge": challenge },
  },
  "short stack challenge": { url: probeUrl, headers: { "x-rakazo-desktop-stack-challenge": "ab" } },
  // API
  api: { url: "/api/echo?x=%20y&z", headers: { Cookie: "a=1", "X-Forwarded-For": "203.0.113.9" } },
  "api with two chains": {
    url: "/api/echo",
    headers: { "X-Forwarded-For": ["1.1.1.1", "2.2.2.2"] },
  },
  "api status": { url: "/api/status" },
  "api head": { method: "HEAD", url: "/api/echo" },
  "api post": {
    method: "POST",
    url: "/rpc/a.b",
    body: '{"json":{}}',
    headers: { "Content-Type": "application/json" },
  },
  "api empty post": { method: "POST", url: "/rpc/a", body: "" },
  "api large post": { method: "POST", url: "/api/upload", body: Buffer.alloc(2_000_000, 1) },
  "api chunked post": {
    method: "POST",
    url: "/api/upload",
    body: "3\r\nabc\r\n0\r\n\r\n",
    headers: { "Transfer-Encoding": "chunked" },
  },
  "api delete": { method: "DELETE", url: "/api/x" },
  "api stream": { url: "/rpc/stream" },
  "api cut": { url: "/rpc/cut" },
  "api drop": { url: "/api/drop" },
  "api lookalike": { url: "/apiary" },
  "app association": { url: "/.well-known/apple-app-site-association" },
  "mcp metadata": { url: "/.well-known/oauth-protected-resource/api/mcp" },
  // Sockets to the API
  "device socket": { url: "/api/devices/connect?t=1", headers: socketHeaders, after: "ping" },
  "voice socket": { url: "/api/voice/live", headers: socketHeaders, after: "ping" },
  "refused socket": { url: "/api/voice/live", headers: { ...socketHeaders, "X-Refuse": "1" } },
  "socket from another host": {
    url: "/api/voice/live",
    headers: { ...socketHeaders, Host: "evil.example" },
  },
  "socket to another api path": { url: "/api/other", headers: socketHeaders },
  "socket to a page": { url: "/", headers: socketHeaders },
  // Screens
  "screen page": {
    url: screenUrl("ok"),
    headers: {
      Cookie: "app=private",
      Authorization: "Bearer b",
      Origin: "https://app.example",
      "If-None-Match": '"1"',
      "Accept-Encoding": "gzip",
    },
  },
  "screen page in control": { url: screenUrl("ok", "/vnc.html", "control") },
  "screen lite page": { url: screenUrl("ok", "/vnc_lite.html?a=1") },
  "screen page head": { method: "HEAD", url: screenUrl("ok") },
  "screen file": { url: screenUrl("ok", "/app/ui.js"), headers: { "If-None-Match": '"1"' } },
  "screen file posted": { method: "POST", url: screenUrl("ok", "/x"), body: "data" },
  "screen missing file": { url: screenUrl("ok", "/missing.js") },
  "screen failing": { url: screenUrl("ok", "/fail") },
  "screen failing post": { method: "POST", url: screenUrl("ok", "/fail"), body: "" },
  "screen huge page": { url: screenUrl("ok", "/huge/vnc.html") },
  "screen compressed page": { url: screenUrl("ok", "/gzip/vnc.html") },
  "screen dead": { url: screenUrl("dead", "/app/ui.js") },
  "screen double slash": { url: `/${screenUrl("ok", "/app/ui.js")}` },
  "screen without capability": { url: "/novnc/old/vnc.html" },
  ...Object.fromEntries(
    ["denied", "down", "limited", "moved", "garbage", "partial"].flatMap((kind) => [
      [`screen ${kind}`, { url: screenUrl(kind) }],
      [`screen socket ${kind}`, { url: screenUrl(kind, "/websockify"), headers: socketHeaders }],
      [`screen probe ${kind}`, { url: screenUrl(kind, "/vnc.html?rakazo_probe=1") }],
    ]),
  ),
  "screen probe": { url: screenUrl("ok", "/vnc.html?a=1&rakazo_probe=1") },
  "screen probe dead": { url: screenUrl("dead", "/vnc.html?rakazo_probe=1") },
  "screen socket": { url: screenUrl("ok", "/websockify"), headers: socketHeaders, after: "ping" },
  "screen socket refused": { url: screenUrl("ok", "/refuse"), headers: socketHeaders },
  "screen socket dead": { url: screenUrl("dead", "/websockify"), headers: socketHeaders },
  "screen socket from another host": {
    url: screenUrl("ok", "/websockify"),
    headers: { ...socketHeaders, Host: "evil.example" },
  },
  "tunnel file": { url: screenUrl("tunnel", "/app/ui.js") },
  "tunnel page": { url: screenUrl("tunnel", "/vnc.html") },
  "tunnel probe": { url: screenUrl("tunnel", "/vnc.html?rakazo_probe=1") },
  "tunnel socket": {
    url: screenUrl("tunnel", "/websockify"),
    headers: socketHeaders,
    after: "ping",
    wait: 300,
  },
};

/** Where the Rust server is right and the TypeScript one is not. */
const corrected = {
  // The tunnel's stream closes before the client's socket reports that the client left.
  "tunnel socket": (line) =>
    line.replace('"screen.closed_by": "upstream"', '"screen.closed_by": "client"'),
};

const setups = {
  "default settings": {
    RAKAZO_HOST: "app.example.test",
    RAKAZO_ALLOWED_HOSTS: ".wild.test, other.test",
  },
  "theme and extensions": {
    RAKAZO_HOST: "app.example.test",
    RAKAZO_ALLOWED_HOSTS: ".wild.test",
    RAKAZO_THEME: path.join(root, "theme/theme.json"),
    RAKAZO_CSP_SCRIPT_SRC: "https://cdn.example.com",
    CRISP_WEBSITE_ID: "01234567-89ab-cdef-0123-456789abcdef",
    RAKAZO_IMAGE_TAG: "v1",
  },
  "loopback host": {
    RAKAZO_HOST: "localhost",
    RAKAZO_ALLOWED_HOSTS: "app.example.test,.wild.test",
  },
};

let differences = 0;
let compared = 0;
for (const [setup, env] of Object.entries(setups)) {
  const servers = [
    await start(process.execPath, [tsEntry], env),
    await start(rustBinary, [root], env),
  ];
  for (const [name, request] of Object.entries(cases)) {
    const results = [];
    for (const server of servers) {
      seen.length = 0;
      current = server.port;
      server.events();
      const client = await send(server.port, request);
      await new Promise((resolve) => setTimeout(resolve, 15));
      const log = server.events().sort((a, b) => (a.message < b.message ? -1 : 1));
      results.push(JSON.stringify({ client, upstream: seen, log }, null, 1));
      if (process.argv.includes("--verbose") && server === servers[1]) {
        console.log(
          `${name}: ${client.status ?? "closed"} ${client.complete ?? ""} upstream=${seen.length} log=${log.map((e) => e.reason ?? e.message)}`,
        );
      }
    }
    compared += 1;
    if (corrected[name]) results[0] = corrected[name](results[0]);
    if (results[0] === results[1]) continue;
    differences += 1;
    const [ts, rust] = results.map((result) => result.split("\n"));
    console.log(`\n[${setup}] ${name}`);
    for (const line of ts.filter((line) => !rust.includes(line)))
      console.log(`  ts   ${line.trim().slice(0, 220)}`);
    for (const line of rust.filter((line) => !ts.includes(line)))
      console.log(`  rust ${line.trim().slice(0, 220)}`);
  }
  for (const server of servers) server.stop();
}
console.log(`\n${compared} requests compared, ${differences} differ`);
process.exit(differences ? 1 : 0);
