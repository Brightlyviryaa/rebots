// Tool servers that both APIs reach through the fake proxy, each with a server of its own that
// signs people in. A server's name says what it does: `<world>-<scenario>.tools.example`, or with
// `-again` and more after it for another one of the same kind.

import { plainlyAsked } from "../../mcp/parity/asked.mjs";
import { failed, json, said, text, usual } from "../../mcp/parity/server.mjs";
import { answers } from "../../mcp/parity/sign-in-scenarios.mjs";
import { opened } from "./domains/vault.mjs";

const tool = (name, annotations, more) => ({
  ...{ name, inputSchema: { type: "object" }, ...(annotations && { annotations }), ...more },
});
const TOOLS = [
  tool("list_things", { readOnlyHint: true }, { description: "Lists things.", title: "List" }),
  tool("remove_thing", { destructiveHint: true, readOnlyHint: true }),
  tool("odd name!", { title: "Odd", readOnlyHint: false }),
  tool("plain"),
];
const listing = (tools) => ({
  "tools/list": (message) => json(said(message.id, { tools })),
});
const named = (name) => ({
  initialize: (message) =>
    json(
      said(message.id, {
        ...{ protocolVersion: "2025-06-18", capabilities: { tools: {} } },
        serverInfo: { name, version: "1" },
      }),
    ),
});
const always = (answer) => () => answer;

/** Those that ask for no sign-in answer themselves; the others say what is other than usual. */
const SCENARIOS = {
  open: { serve: usual(listing(TOOLS)) },
  empty: { serve: usual(listing([])) },
  composio: {
    serve: usual({
      ...named("composio"),
      ...listing([tool("COMPOSIO_MULTI_EXECUTE_TOOL"), tool("COMPOSIO_SEARCH_TOOLS")]),
    }),
  },
  executor: {
    serve: usual({
      ...named("executor"),
      ...listing([
        tool("call", undefined, {
          inputSchema: { type: "object", properties: { calls: { type: "array" } } },
        }),
        tool("resume"),
        tool("other"),
      ]),
    }),
  },
  // Lets in who brings the key.
  keyed: {
    serve: (asked, ...rest) =>
      asked.headers.authorization === "Bearer good-key" || asked.headers["x-key"] === "good"
        ? usual(listing(TOOLS))(asked, ...rest)
        : text(401, "Who are you?"),
  },
  forbidden: { serve: always(text(403, "Not good-key for you")) },
  down: { serve: always(text(500, "It broke")) },
  missing: { serve: always(text(404, "Nothing here")) },
  page: { serve: always(text(200, "<html>", { "content-type": "text/html" })) },
  moved: { serve: always(text(302, "", { location: "https://elsewhere.example/" })) },
  refusing: {
    serve: usual({ initialize: (message) => json(failed(message.id, -32600, "Go away")) }),
  },
  listless: {
    serve: usual({ "tools/list": (message) => json(failed(message.id, -32603, "No list")) }),
  },
  // Signs people in.
  usual: {},
  closed: { metadata: { registration_endpoint: undefined } },
  unregistered: { client: () => json({ error: "invalid_client_metadata" }, {}, 400) },
  "refuses-web": {
    client: ({ asked, usually }) =>
      asked.message.redirect_uris[0].startsWith("https://")
        ? json({ error: "invalid_redirect_uri" }, {}, 400)
        : usually,
  },
  ungranted: { grant: () => json({ error: "invalid_grant", error_description: "No" }, {}, 400) },
  fragile: { grant: () => text(500, "down") },
  unlucky: { accepts: () => false },
  pageless: { resource: text(404), challenge: () => "Bearer", metadata: text(404) },
};
/** What apps of the catalog do, at their own addresses. */
const APPS = {
  "mcp.linear.app": "usual",
  "mcp.notion.com": "usual",
  "mcp.deepwiki.com": "open",
  "mcp.exa.ai": "keyed",
  "mcp.sentry.dev": "closed",
  "api.githubcopilot.com": "keyed",
};

const states = new Map();
const TOOL = ".tools.example";
const AUTH = ".auth.example";
const label = (host) => host.replaceAll(".", "-");

export const NAMES = [`*${TOOL}`, `*${AUTH}`, ...Object.keys(APPS)];
export const at = (world, name) => `https://${world.tag}-${name}${TOOL}`;
export const signsInAt = (world, name) => `https://${world.tag}-${name}${AUTH}`;

/** What each sign-in proves itself with. */
const drawn = (form) => form.replace(/(?<=code_verifier=)[^&]+/, "<verifier>");
/** What each server was asked. */
const asked = [];
/** A session may end before the stream for what the server says of its own accord is asked for. */
const isNoStream = ({ headers }) => headers.accept !== "text/event-stream";
/** The servers of a world and what they were asked, in no order as some of it is asked at once. */
const askedOf = (world) => {
  const own = asked.filter(({ host }) => host.startsWith(world.tag));
  const hosts = [...new Set(own.map(({ host }) => host))].sort();
  return hosts.map((host) => {
    const lines = own.filter((one) => one.host === host).map(({ line }) => line);
    const requests = plainlyAsked(lines).filter(isNoStream);
    return [host, requests.map((one) => JSON.stringify(one)).sort()];
  });
};
const KEPT = ["accept", "authorization", "content-type", "mcp-protocol-version", "x-key"];

/** What a host is: which part of which server, and what that does. */
function place(host) {
  const app = Object.keys(APPS).find((it) => it === host || host === `${label(it)}${AUTH}`);
  if (app)
    return {
      kind: APPS[app],
      at: { tool: `https://${app}`, auth: `https://${label(app)}${AUTH}` },
    };
  const name = host.replace(AUTH, "").replace(TOOL, "");
  // Another one of a kind has a word more in its name.
  const kind = name.replace(/^\w+?-/, "").replace(/-again.*$/, "");
  return { kind, at: { tool: `https://${name}${TOOL}`, auth: `https://${name}${AUTH}` } };
}

export function answer(request, body) {
  const { method, url: path } = request;
  const { host, ...headers } = request.headers;
  const { kind, at } = place(host);
  const scenario = SCENARIOS[kind] ?? SCENARIOS.usual;
  let message;
  try {
    message = JSON.parse(body);
  } catch {}
  const kept = Object.fromEntries(KEPT.map((it) => [it, headers[it]]));
  asked.push({ host, line: { method, path, headers: kept, body: message ?? drawn(body) } });
  // Both worlds share an app of the catalog, so it counts nothing.
  if (!states.has(host) || at.tool.slice(8) in APPS) states.set(host, { count: {}, streams: [] });
  const about = { ...states.get(host), at, scenario };
  const told = { method, path, message, headers, body };
  if (host.endsWith(AUTH)) return answers.auth(told, about);
  if (!scenario.serve) return answers.tool(told, about);
  return path.startsWith("/.well-known/") ? text(404) : scenario.serve(told, about);
}
export const isTool = (host) =>
  host.endsWith(TOOL) || host.endsWith(AUTH) || Object.hasOwn(APPS, host);

/** Without what each sign-in draws, and with the names in one order. */
function plainly(value, key) {
  if (key === "codeVerifier") return "<verifier>";
  if (key === "obtainedAt") return Math.abs(value - Date.now()) < 600_000 ? "<now>" : value;
  if (Array.isArray(value)) return value.map((one) => plainly(one));
  if (!value || typeof value !== "object") return value;
  const sorted = Object.entries(value).sort(([one], [two]) => (one < two ? -1 : 1));
  return Object.fromEntries(sorted.map(([name, one]) => [name, plainly(one, name)]));
}

/** Opens what is kept for each server and each sign-in on its way, for `requests` to compare. A
 * step does it before it. */
export async function open(world) {
  const { rows } = await world.owner.query(
    `SELECT server."slug" AS name, secret."id", secret."ciphertext" FROM "mcp_servers" AS server
        JOIN "secrets" AS secret ON secret."id" = server."secretId"
        WHERE server."userId" LIKE $1 OR server."organizationId" LIKE $1
      UNION ALL SELECT "serverId", "id", "oauthCiphertext" FROM "mcp_oauth_sessions" WHERE "userId" LIKE $1
      ORDER BY 1`,
    [`${world.tag}%`],
  );
  const held = rows.map(({ name, id, ciphertext }) => {
    if (!/^(rkz1|v2):/.test(ciphertext)) return [name, ciphertext];
    return [name, plainly(JSON.parse(opened(ciphertext, id)))];
  });
  world.held = held.map((one) => world.plain(JSON.stringify(one))).sort();
}
export const requests = (world) => [askedOf(world), world.held];
