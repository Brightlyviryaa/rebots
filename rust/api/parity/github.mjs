// Stands in for GitHub behind the fake proxy: the repositories that plugins come from and the lists
// of them. Also the tool servers those plugins and people name: `<any>-<kind>.listed.example`.
import { createHash } from "node:crypto";
import { REGISTRIES } from "./plugin-repositories.mjs";

const LISTED = ".listed.example";
export const NAMES = [
  "api.github.com",
  "raw.githubusercontent.com",
  "listed.example",
  `*${LISTED}`,
];
export const isGitHub = (host) => NAMES.includes(host) || host.endsWith(LISTED);
export const serverAt = (word, kind) => `https://${word}-${kind}${LISTED}/mcp`;

const hash = (text) => createHash("sha1").update(text).digest("hex");
export const commit = (name) => hash(`commit of ${name}`);
const skill = (name, body = "Do it.") =>
  `---\nname: ${name}\ndescription: Does ${name}\n---\n${body}`;
const manifest = (name, more) => JSON.stringify({ name, version: "1.2.0", ...more });
const servers = (list) => JSON.stringify({ mcpServers: list });
const server = (kind, more) => ({ url: serverAt("shared", kind), type: "http", ...more });
const CURSOR = ".cursor-plugin/plugin.json";

const REPOSITORIES = {
  both: {
    [CURSOR]: manifest("both", {
      description: "Has both",
      author: { name: "Ann" },
      homepage: "https://both.example",
      repository: "https://github.com/acme/both",
      license: "MIT",
      keywords: ["a", "b"],
    }),
    "skills/review/SKILL.md": skill("Review", "Read [this](references/a.md) and run scripts/b.sh."),
    "skills/review/references/a.md": "A",
    "skills/review/scripts/b.sh": "echo b",
    "skills/deploy/SKILL.md": skill("Deploy"),
    "mcp.json": servers({
      Open: server("json"),
      keyed: server("events", { headers: { "X-Key": "k0-value", "X-Team": "t" } }),
    }),
  },
  // The names of its skills are those of the first one.
  alike: { "skills/one/SKILL.md": skill("review"), "skills/two/SKILL.md": skill("New") },
  skills: { "skills/a/SKILL.md": skill("Alone"), "skills/b/SKILL.md": skill("Beside") },
  connector: { [CURSOR]: manifest("connector"), "mcp.json": servers({ main: server("json") }) },
  old: { [CURSOR]: manifest("old"), "mcp.json": servers({ main: server("json") }) },
  twice: { [CURSOR]: manifest("twice"), "mcp.json": servers({ main: server("json") }) },
  "signs-in": {
    [CURSOR]: manifest("signs-in"),
    "mcp.json": servers({
      sentry: { url: "https://mcp.sentry.dev/mcp" },
      linear: { url: "https://mcp.linear.app/mcp" },
    }),
  },
  partial: {
    [CURSOR]: manifest("partial"),
    "skills/a/SKILL.md": skill("Partly"),
    "hooks/hooks.json": "{}",
    "mcp.json": servers({ local: { command: "npx", args: ["x"] } }),
  },
  inside: {
    [CURSOR]: manifest("inside"),
    "mcp.json": servers({ a: { url: "https://10.0.0.1/" } }),
  },
  telling: {
    [CURSOR]: manifest("telling"),
    "mcp.json": servers({ a: { url: "https://shared-json.listed.example/mcp?api_key=x" } }),
  },
  nothing: { "README.md": "Nothing" },
  bare: { [CURSOR]: manifest("bare") },
  broken: { [CURSOR]: "{" },
  folders: { "README.md": "x", "pack/SKILL.md": skill("Packed"), "pack/data.json": "{}" },
  many: {
    [CURSOR]: manifest("many"),
    "skills/list/SKILL.md": skill("list_things"),
    "mcp.json": servers({
      a: server("odd"),
      b: server("events"),
      c: server("refused"),
      d: server("json"),
    }),
  },
};
/** What the lists of plugins name, in the repositories of the lists themselves. */
const LISTS = [
  {
    entries: [
      { name: "Stripe", source: "stripe", description: "Pays", category: "Finance" },
      { name: "acme-both", source: "https://github.com/Acme/Both.git", keywords: ["things"] },
      { name: "partial", source: `https://github.com/acme/partial@${commit("partial")}` },
      { name: "twice", source: "https://github.com/acme/twice" },
      { name: "teaching", source: "teaching" },
      { name: "local", source: "local" },
      { name: "broken", source: { other: 1 } },
    ],
    files: {
      [`stripe/${CURSOR}`]: manifest("stripe", { displayName: "Stripe!", logo: "logo.svg" }),
      "stripe/mcp.json": servers({ stripe: server("json") }),
      "stripe/skills/pay/SKILL.md": skill("Pay"),
      [`local/${CURSOR}`]: manifest("local"),
      "local/mcp.json": servers({ local: { command: "x" } }),
    },
  },
  {
    entries: [
      { name: "vercel", source: "./vercel", homepage: "https://vercel.example" },
      { name: "listed", source: { source: "url", url: "https://github.com/a/b", sha: "a" } },
      {
        name: "pinned",
        source: {
          source: "url",
          url: "https://github.com/acme/connector",
          sha: commit("connector"),
        },
      },
    ],
    files: { "vercel/.grok-plugin/plugin.json": manifest("vercel", { category: "ops" }) },
    index: {
      vercel: { components: { skills: [{ name: "a" }], mcpServers: [{ description: "http" }] } },
      pinned: { sha: commit("connector"), components: { mcpServers: [{ description: "http" }] } },
    },
  },
];
const listed = ({ entries, files, index }, { list, index: at }) => ({
  ...files,
  [list]: JSON.stringify({ plugins: entries }),
  ...(index && { [at]: JSON.stringify({ plugins: index }) }),
});
const REGISTERED = Object.fromEntries(
  REGISTRIES.map((registry, index) => [registry.path, listed(LISTS[index], registry)]),
);

const FAILS = {
  down: [500, "down"],
  busy: [403, { message: "rate limit" }],
  gone: [404, { message: "Not Found" }],
  html: [200, "<html>"],
  none: [200, []],
};
const treeOf = (files) => ({
  tree: Object.entries(files).map(([path, text]) => ({
    ...{ path, mode: "100644", type: "blob", size: Buffer.byteLength(text) },
    sha: hash(`blob ${Buffer.byteLength(text)}\0${text}`),
  })),
  truncated: false,
});

function repository(path) {
  const { pathname, searchParams } = new URL(path, "https://x");
  const [, , , name, ...what] = pathname.split("/");
  if (name in FAILS) return FAILS[name];
  const own = REGISTERED[`/${pathname.split("/").slice(2, 4).join("/")}`];
  const files = own ?? REPOSITORIES[name];
  if (!files) return FAILS.gone;
  if (what[0] !== "commits") return [200, treeOf(files)];
  const sha = searchParams.get("sha");
  if (sha && sha !== commit(name) && sha !== "main") return [422, { message: "No commit" }];
  return [200, [{ sha: commit(name), commit: { tree: { sha: hash(name) } } }]];
}

function raw(path) {
  const [owner, name, at, ...rest] = decodeURIComponent(path).slice(1).split("/");
  const own = REGISTERED[`/${owner}/${name}`];
  const files = own ?? (at === commit(name) ? REPOSITORIES[name] : undefined);
  const text = files?.[rest.join("/")];
  return text === undefined ? FAILS.gone : [200, text, { "content-type": "text/plain" }];
}

const tool = (name, description, readOnlyHint) => ({
  ...{ name, description, inputSchema: { type: "object" } },
  annotations: { readOnlyHint },
});
const TOOLS = [tool("list_things", " Lists\0 things ", true), tool("add", "Adds")];
const ODD = [
  ...[null, "x", {}, { name: 4 }, { name: "  " }, { name: "\0" }, { name: " list_things " }],
  { name: `${"n".repeat(119)}\u{1f600}n`, description: "\u{1f600}".repeat(301) },
  { name: "again", annotations: { readOnlyHint: "true" }, description: 4 },
  { name: "again", description: "Another" },
  { name: "spaced", description: `  ${"d".repeat(299)}  ` },
  ...Array.from({ length: 110 }, (_, at) => tool(`tool-${at}`, "", at % 2 === 0)),
];
const WELCOME = { protocolVersion: "2025-03-26", capabilities: {}, serverInfo: { name: "Told" } };
const said = (id, result) => ({ jsonrpc: "2.0", id, result });
const event = (value) => `event: message\r\ndata: ${JSON.stringify(value)}\r\n\r\n`;
const EVENTS = { "content-type": "text/event-stream; charset=utf-8" };
const CARD = "/.well-known/mcp/server-card.json";
const welcomed = (list) => ({ initialize: () => [200, said(1, WELCOME)], "tools/list": list });
const listing = (tools) => () => [200, said(2, { tools })];
const card = (tools) => ({ [CARD]: () => [200, { tools }] });
const closed = { initialize: () => [401, "Who?", { "www-authenticate": "Bearer" }] };

/** What each kind of server answers to a message or at a path. */
const KINDS = {
  // Forgets who does not bring what it was welcomed with.
  json: {
    initialize: () => [200, said(1, WELCOME), { "mcp-session-id": "s 1" }],
    "notifications/initialized": () => [202, ""],
    "tools/list": (headers) =>
      headers["mcp-session-id"] === "s 1" && headers["mcp-protocol-version"] === "2025-03-26"
        ? [200, said(2, { tools: TOOLS })]
        : [400, "Who?"],
  },
  events: {
    initialize: () => [200, `: hello\r\n\r\ndata: x\r\n\r\n${event(said(1, WELCOME))}`, EVENTS],
    "tools/list": () => [
      200,
      `data: {"jsonrpc":"2.0","method":"x"}\n\ndata:{"result":\ndata: {"tools":[{"name":"by_event"}]}}\n\n`,
      EVENTS,
    ],
  },
  odd: welcomed(listing(ODD)),
  card: { ...closed, ...card(TOOLS) },
  closed,
  "card-html": { ...closed, [CARD]: () => [200, "<html>"] },
  "card-list": { ...closed, [CARD]: () => [200, "[]"] },
  "card-moved": {
    ...{ ...closed, [CARD]: () => [302, "", { location: "/there" }] },
    "/there": () => [200, { tools: ODD.slice(0, 9) }],
  },
  empty: { ...welcomed(listing([{ name: " " }])), ...card(TOOLS) },
  silent: { ...welcomed(() => [204, ""]), "notifications/initialized": () => [500, "x"] },
  failing: { ...welcomed(() => [200, "{"]), ...card(TOOLS) },
  down: { ...welcomed(() => [500, "down"]), ...card([]) },
  versions: {
    ...welcomed(listing(TOOLS)),
    initialize: () => [200, said(1, { ...WELCOME, protocolVersion: " \u20ac " })],
  },
  // Not one of them is a tool server.
  refused: { initialize: () => [403, "No"] },
  html: { initialize: () => [200, "<html>"] },
  nameless: { initialize: () => [200, said(1, { ...WELCOME, serverInfo: [] })] },
  failed: { initialize: () => [200, { jsonrpc: "2.0", id: 1, error: { code: 1, message: "x" } }] },
  listed: { initialize: () => [200, [said(1, WELCOME)]] },
  moved: { initialize: () => [302, "", { location: "https://shared-json.listed.example/mcp" }] },
  large: { initialize: () => [200, said(1, { ...WELCOME, instructions: "x".repeat(66_000) })] },
  late: { initialize: () => [200, said(1, WELCOME), { wait: "5000" }] },
  slow: {
    ...welcomed(listing(TOOLS)),
    initialize: () => [200, said(1, WELCOME), { wait: "1200" }],
  },
};

function ofServer(host, { path, headers, body }) {
  const kind = KINDS[host.slice(0, -LISTED.length).replace(/^[^-]+-/, "")];
  let method = path;
  try {
    method = JSON.parse(body).method;
  } catch {}
  return kind?.[method]?.(headers) ?? [404, "Nothing here"];
}

const asked = [];
const KEPT = ["accept", "content-type", "user-agent", "authorization", "mcp-protocol-version"];
const SESSION = "mcp-session-id";

export function answer({ method, host, path, headers, body }) {
  const kept = Object.fromEntries([...KEPT, SESSION].map((name) => [name, headers[name]]));
  // Only the Rust API says that it unpacks nothing.
  const side = headers["accept-encoding"] === "identity" ? "r" : "t";
  asked.push({ side, host, line: JSON.stringify([method, host, path, kept, body]) });
  if (host === "listed.example") return [200, "<title></title>"];
  if (host === "api.github.com") return repository(path);
  if (host === "raw.githubusercontent.com") return raw(path);
  return ofServer(host, { path, headers, body });
}

/** What GitHub was asked by the API of a world, in no order as much of it is asked at once. What a
 * page says of its product and how one signs in does not matter to a review, so that only
 * TypeScript reads it there. */
export const requests = (world) => {
  const own = asked.filter(({ side }) => world.tag.startsWith(side));
  const lines = own.filter(
    ({ host, line }) => host !== "listed.example" && !line.includes("oauth-"),
  );
  return lines.map(({ line }) => world.plain(line)).sort();
};
