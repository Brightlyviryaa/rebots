// Stands in for Composio, Pipedream and DigitalOcean's Action Gateway, which know the accounts of
// each world by what the APIs call its people. What becomes of a sign-in is in the app's name, and
// a step finishes one as someone would on the provider's page.

import { createHmac } from "node:crypto";
import { plainlyAsked } from "../../mcp/parity/asked.mjs";
import { failed, json as message, said, usual } from "../../mcp/parity/server.mjs";
import { ENCRYPTION_KEY, NOW } from "./world.mjs";

const COMPOSIO = "backend.composio.dev";
const PIPEDREAM = "api.pipedream.com";
const PIPEDREAM_TOOLS = "remote.mcp.pipedream.net";
const DIGITALOCEAN = "api.digitalocean.com";
/** The last one is where Composio's own library looks for its next version. */
export const NAMES = [
  ...[COMPOSIO, PIPEDREAM, PIPEDREAM_TOOLS, DIGITALOCEAN],
  "registry.npmjs.org",
];
export const isProvider = (host) => NAMES.includes(host);

/** The settings by which both APIs have all three. */
export const SETTINGS = {
  COMPOSIO_API_KEY: "parity-composio",
  COMPOSIO_DISABLE_TELEMETRY: "true",
  PIPEDREAM_CLIENT_ID: "parity-client",
  PIPEDREAM_CLIENT_SECRET: "parity-client-secret",
  PIPEDREAM_PROJECT_ID: "proj parity",
  DIGITALOCEAN_ACTION_GATEWAY_TOKEN: "parity-gateway",
};

/** `[id, owner, app, status, mailbox]` of every account and unfinished sign-in, oldest first. */
let accounts = [];
/** What providers call someone, and who that is. */
const people = new Map();
/** What was asked: by which world, or by which API where the answer is everyone's. */
const asked = [];
/** What happens to a world while a provider is asked for something, by the start of that. */
const meanwhile = [];

const hashed = (text) => `rkz_${createHmac("sha256", ENCRYPTION_KEY).update(text).digest("hex")}`;
const PROVIDERS = ["composio", "pipedream", "digitalocean"];

/** What a provider calls `who`: a person, `<person> in <space>`, or an organization `org:<name>`. */
export function called(world, provider, who) {
  const organization = who.match(/^org:(.+)$/)?.[1];
  const [person, space = "home"] = who.split(" in ");
  if (provider === "composio")
    return organization ? `organization:${world.id(organization)}` : world.id(person);
  const of = organization
    ? `organization:${world.id(organization)}`
    : `${world.id(space)}:${world.id(person)}`;
  return provider === "digitalocean" ? hashed(of).slice(0, 64) : hashed(of);
}

/** Tells the providers whose world someone is in. */
export function enter(world, ...everyone) {
  for (const provider of PROVIDERS)
    for (const who of everyone) {
      const name = called(world, provider, who);
      // Composio knows a person by one name in all Spaces.
      if (!people.has(name)) people.set(name, { world: world.tag, who });
    }
}

const find = (keep) =>
  accounts.filter(([id, owner, app, status]) => keep({ id, owner, app, status }));
function add(owner, app, status, id, mailbox) {
  const { world = "nobody", who = "nobody" } = people.get(owner) ?? {};
  const number = accounts.filter((one) => one[1] === owner && one[2] === app).length + 1;
  const own = id ?? `${world}-${who.replace(/\W/g, "-")}-${app}-${number}`;
  accounts.push([own, owner, app, status, mailbox]);
  return own;
}

/** Adds an account of someone's that works, unless `status` says otherwise. */
export const account = (world, provider, who, app, { status = "ACTIVE", id, mailbox } = {}) =>
  add(called(world, provider, who), app, status, id && world.id(id), mailbox);
/** Changes the last account of an app, as finishing its sign-in does. */
export function becomes(world, provider, who, app, status, mailbox) {
  const owner = called(world, provider, who);
  const last = accounts.findLast((one) => one[1] === owner && one[2] === app);
  if (!last) throw new Error(`${who} began no sign-in to ${app}`);
  last[3] = status;
  if (mailbox) last[4] = mailbox;
}
export function forget(world, provider, who, app) {
  const owner = called(world, provider, who);
  accounts = accounts.filter((one) => one[1] !== owner || (app && one[2] !== app));
}
/** Does `work` once a provider is asked for something that starts with `method path`. A list from
 * it is the answer in place of the usual one. */
export const during = (world, start, work) =>
  meanwhile.push({
    start: start.replace("<world>", world.tag),
    work: () => work(world),
    world: world.tag,
  });

/** An app and what is special about signing in to it. */
const APPS = [
  ...["gmail", "googlecalendar", "slack", "notion", "linear", "stuck", "cut", "late", "racing"],
  ...["down", "words", "script", "spaced", "at-once", "nothing", "failing", "unnamed", "plain"],
  ...["hackernews", "googledocs"],
];
const titled = (slug) => slug.replace(/^./, (first) => first.toUpperCase());
const NO_AUTH = "clock";
const UNMANAGED = "unmanaged";
const CONFIGURED = "configured";

const error = (status, text, slug) => [
  status,
  {
    error: {
      message: text,
      slug: slug ?? "Refused",
      code: 1,
      status,
      request_id: "r",
      suggested_fix: "Fix it",
    },
  },
];
const session = (id) => [
  id ? 200 : 404,
  {
    ...{ session_id: id, mcp: { type: "http", url: `https://${COMPOSIO}/mcp` } },
    ...{ config: { user_id: id, execute: {}, search: {}, preload: { tools: [] } } },
    tool_router_tools: [],
  },
];
const connected = ([id, owner, app, status]) => ({
  ...{ id, status, toolkit: { slug: app }, user_id: owner, status_reason: null },
  auth_config: { id: "ac", auth_scheme: "OAUTH2", is_composio_managed: true, is_disabled: false },
  ...{ created_at: "x", updated_at: "x", is_disabled: false, state: {}, data: {} },
});
/** One page of a list, by a cursor that says where it begins. */
function page(items, cursor, size) {
  const from = Number(cursor?.replace("at-", "") ?? 0);
  const next = from + size < items.length ? `at-${from + size}` : null;
  return { items: items.slice(from, from + size), next_cursor: next, total_pages: 1 };
}

const LINKS = {
  down: () => error(500, "It broke for ak_parity-secret-key-0123456789"),
  words: () => [200, "words", { "content-type": "text/html" }],
  script: (id) => ({ connected_account_id: id, redirect_url: "javascript:alert(1)" }),
  spaced: (id) => ({ connected_account_id: id, redirect_url: ` HTTPS://Sign.Example/é/${id} ` }),
  nothing: () => ({ connected_account_id: null, redirect_url: null }),
  unnamed: () => ({ connected_account_id: "", redirect_url: "https://sign.example/unnamed" }),
  [NO_AUTH]: () => error(400, "This toolkit does not require authentication", "ToolkitsIsNoAuth"),
  [UNMANAGED]: () =>
    error(400, "No auth config ToolRouterV2_NoManagedAuth", "ToolRouterV2_NoManagedAuth"),
};
/** Those whose sign-in ends before anyone sees a page. */
const AT_ONCE = { "at-once": "ACTIVE", gmail2: "ACTIVE", failing: "FAILED" };

function link(owner, { toolkit, callback_url }) {
  if (callback_url !== "https://app.example/integrations/callback") return error(400, "Wrong page");
  const refused = [NO_AUTH, UNMANAGED, "down", "words", "nothing"].includes(toolkit);
  const { who } = people.get(owner) ?? {};
  const isAtOnce = AT_ONCE[toolkit] ?? (who === "eve" && "ACTIVE");
  const id = refused ? undefined : add(owner, toolkit, isAtOnce || "INITIATED");
  const usually = {
    ...{ connected_account_id: id },
    redirect_url: isAtOnce ? null : `https://connect.composio.example/${id}`,
  };
  const linked = LINKS[toolkit]?.(id) ?? usually;
  return Array.isArray(linked) ? linked : [201, { link_token: "lt", ...linked }];
}

const TOOLS = {
  gmail: [
    { slug: "GMAIL_FETCH_EMAILS", name: "Fetch", description: "Fetches.", tags: ["readOnlyHint"] },
    { slug: "GMAIL_SEND_EMAIL", name: "Send", description: "Sends.", tags: ["createHint"] },
    { slug: "GMAIL_ODD", name: "Odd", tags: ["readOnlyHint", "destructiveHint"] },
    { slug: "gmail_fetch_emails", name: "Again", description: "The same.", tags: [] },
    { slug: "COMPOSIO_MULTI_EXECUTE_TOOL", name: "Runs others", description: "Runs.", tags: [] },
    { type: "function", function: { name: "GMAIL_AS_FUNCTION", description: "A function." } },
    { name: "GMAIL_ONLY_NAMED" },
  ],
};

function composio(method, url, body, headers) {
  if (headers["x-api-key"]?.startsWith("bad"))
    return error(401, "Invalid API key: bad-key", "Auth");
  const path = url.pathname.replace("/api/v3.1", "");
  const given = Object.fromEntries(url.searchParams);
  const [, owner, part] = path.match(/^\/tool_router\/session\/trs-([^/]*)(.*)$/) ?? [];
  if (path === "/tool_router/session") return session(`trs-${body.user_id}`);
  if (part === "") return session(`trs-${decodeURIComponent(owner)}`);
  if (part === "/link") return link(decodeURIComponent(owner), body);
  if (part === "/toolkits") {
    const own = find((one) => one.owner === decodeURIComponent(owner));
    const all = [...APPS, NO_AUTH, UNMANAGED, CONFIGURED, "whatsapp"].map((slug) => {
      const account = own.findLast(([, , app, status]) => app === slug && status === "ACTIVE");
      const shown = account ?? own.findLast(([, , app]) => app === slug);
      return {
        ...{ slug, name: titled(slug), enabled: true, is_no_auth: slug === NO_AUTH },
        ...{
          composio_managed_auth_schemes: ["OAUTH2"],
          meta: { logo: `https://logo.example/${slug}` },
        },
        connected_account: shown ? connected(shown) : null,
      };
    });
    const wanted = all.filter(
      ({ slug, connected_account }) =>
        (!given.is_connected || connected_account) &&
        (!given.search || slug.includes(given.search)),
    );
    return [200, page(wanted, given.cursor, 12)];
  }
  if (path === "/toolkits") {
    const all = [...APPS, NO_AUTH, UNMANAGED, CONFIGURED].map((slug) => ({
      ...{ slug, name: titled(slug), no_auth: slug === NO_AUTH },
      meta: { description: slug === "plain" ? "" : `Does ${slug}.` },
      composio_managed_auth_schemes: [UNMANAGED, CONFIGURED, NO_AUTH].includes(slug)
        ? []
        : ["OAUTH2"],
    }));
    return [200, page(all, given.cursor, 15)];
  }
  if (path === "/auth_configs") {
    const config = (slug, status) => ({
      ...{
        id: `ac-${slug}`,
        uuid: "1",
        type: "default",
        toolkit: { slug, logo: "" },
        name: "n",
        status,
      },
      ...{ no_of_connections: 1, tool_access_config: {} },
    });
    return [
      200,
      page([config(CONFIGURED, "ENABLED"), config(UNMANAGED, "DISABLED")], undefined, 9),
    ];
  }
  if (path === "/connected_accounts") {
    if (given.toolkit_slugs === "down") return error(400, "No list for down");
    const statuses = given.statuses?.split(",") ?? [];
    const found = find(
      ({ owner, app, status }) =>
        owner === given.user_ids &&
        (!statuses.length || statuses.includes(status)) &&
        (!given.toolkit_slugs || app === given.toolkit_slugs),
    );
    return [200, page(found.map(connected), given.cursor, 2)];
  }
  const id = path.match(/^\/connected_accounts\/(.+)$/)?.[1];
  if (id) {
    const [known] = find((one) => one.id === decodeURIComponent(id));
    if (!known) return error(404, "No such account", "ConnectedAccount_ResourceNotFound");
    if (method === "GET") return [200, connected(known)];
    if (known[2] === "stuck") return error(400, "It stays");
    accounts = accounts.filter((one) => one !== known);
    return [200, { success: true }];
  }
  if (path === "/tools") {
    if (given.toolkit_slug === "down") return error(400, "No tools for down");
    return [200, page(TOOLS[given.toolkit_slug] ?? [], given.cursor, 3)];
  }
  if (path === "/tools/execute/proxy") {
    const [known] = find((one) => one.id === body.connected_account_id);
    return mailbox(known, (status, data) => [200, { data, status, headers: {} }]);
  }
  return error(404, "Nothing here");
}

/** Whose mailbox an account is: an address, or else the status of a refusal. */
function mailbox(known, answer) {
  const address = known?.[4];
  if (typeof address === "number") return answer(address, { error: "no" });
  return answer(known ? 200 : 404, address ? { emailAddress: address } : {});
}

function pipedream(method, url, body, headers) {
  if (url.pathname === "/v1/oauth/token") {
    if (body.client_id === "refused") return [401, { error: "invalid_client" }];
    return [200, { access_token: `token-of-${body.client_id}`, expires_in: 3_600 }];
  }
  if (!headers.authorization?.startsWith("Bearer token-of-")) return [401, "Who are you?"];
  const given = Object.fromEntries(url.searchParams);
  const paged = (items, size) => {
    const { items: data, next_cursor: end_cursor } = page(items, given.after, size);
    return [200, { data, page_info: { count: data.length, end_cursor } }];
  };
  if (url.pathname === "/v1/connect/apps") {
    const apps = ["gmail", "slack_v2", "stuck", "cut", "insecure", "endless", "over", "down"];
    const shown = apps.map((name_slug) => ({
      ...{
        id: `app-${name_slug}`,
        name_slug,
        name: titled(name_slug),
        description: `Does ${name_slug}.`,
      },
      img_src: name_slug === "over" ? null : `https://logo.example/${name_slug}`,
    }));
    return paged(shown, 4);
  }
  const path = decodeURIComponent(url.pathname).match(/^\/v1\/connect\/proj parity\/(.*)$/)?.[1];
  if (path === "accounts") {
    if (given.app === "down") return [500, { error: "No list for token-of-parity-client" }];
    const found = find(
      ({ owner, app }) => owner === given.external_user_id && (!given.app || app === given.app),
    );
    const shown = found.map(([id, , name_slug, status]) => ({
      ...{ id, name: "An account", healthy: status !== "SICK", dead: status === "DEAD" },
      app: { name_slug },
    }));
    return paged(shown, 2);
  }
  if (path === "tokens") {
    const app = body.app_id;
    const scheme = app === "insecure" ? "http" : "https";
    const { who } = people.get(body.external_user_id) ?? {};
    const isShort = app === "over" || who === "org:other";
    return [
      200,
      {
        token: "ctok",
        connect_link_url: `${scheme}://pipedream.example/connect?token=ctok&app=other#top`,
        ...(app !== "endless" && {
          expires_at: new Date(isShort ? NOW - 1_000_000 : NOW + 14_400_000).toISOString(),
        }),
      },
    ];
  }
  const id = path?.match(/^accounts\/(.+)$/)?.[1];
  if (id && method === "DELETE") {
    const [known] = find((one) => one.id === id);
    if (known?.[2] === "stuck") return [409, { error: "It stays" }];
    if (known?.[2] === "cut") return [0];
    accounts = accounts.filter((one) => one !== known);
    return [204, ""];
  }
  if (path?.startsWith("proxy/")) {
    const [known] = find((one) => one.id === given.account_id);
    return mailbox(known, (status, data) => [status, data]);
  }
  return [404, { error: "Nothing here" }];
}

const listed = (tools) => (one) => message(said(one.id, { tools }));
/** The tools of an account, which a server for it alone lists. */
function pipedreamTools(request, body, headers) {
  const of = headers["x-pd-account-id"];
  const [known] = find((one) => one.id === of);
  const tool = (name, more) => ({ name, inputSchema: { type: "object" }, ...more });
  const tools = [
    tool("gmail-find-email", { description: "Finds.", annotations: { readOnlyHint: true } }),
    tool("gmail-send-email", {
      title: "Send",
      annotations: { destructiveHint: true, readOnlyHint: true },
    }),
    tool("gmail-plain"),
  ];
  const serve = usual({
    "tools/list":
      known?.[3] === "SICK" ? (one) => message(failed(one.id, -32603, "No list")) : listed(tools),
  });
  const told = serve({ ...request, headers, message: body }, {});
  return [told.status, told.body, told.headers];
}

function digitalocean(method, url, body, headers) {
  if (headers.authorization !== "Bearer parity-gateway")
    return [401, { id: "Unauthorized", message: "Unable to authenticate bad-token" }];
  const path = url.pathname.replace("/v2/action-gateway", "");
  const given = Object.fromEntries(url.searchParams);
  if (path === "/provider-credentials") {
    const credential = (id, provider, kind, status) => ({
      ...{ id, provider, kind: `PROVIDER_CREDENTIAL_KIND_${kind}` },
      status: `PROVIDER_CREDENTIAL_STATUS_${status}`,
    });
    return [
      200,
      {
        credentials: [
          credential("own", "own", "OAUTH_CLIENT", "ACTIVE"),
          credential("again", "own", "OAUTH_CLIENT", "ACTIVE"),
          credential("off", "github", "OAUTH_CLIENT", "REVOKED"),
          credential("key", "notion", "API_KEY", "ACTIVE"),
        ],
      },
    ];
  }
  if (path === "/tools/providers") {
    const app = (name, auth_types, more) => ({
      name,
      display_name: titled(name),
      auth_types,
      ...more,
    });
    return [
      200,
      {
        providers: [
          app("github", ["oauth"], { description: "Holds code." }),
          app("notion", ["api_key", "oauth"], { connection_parameters: [{ required: false }] }),
          app("site", ["oauth"], { connection_parameters: [{ required: true }] }),
          app("own", ["user_oauth_app"]),
          app("lacking", ["user_oauth_app"]),
          app("keyed", ["api_key"]),
          ...[app("stuck", ["oauth"]), app("at-once", ["oauth"]), app("insecure", ["oauth"])],
        ],
      },
    ];
  }
  if (path === "/connections" && method === "GET") {
    if (given.provider === "down") return [500, "x".repeat(700)];
    const found = find(
      ({ owner, app }) => owner === given.user_id && (!given.provider || app === given.provider),
    );
    const shown = found.map(([id, user_id, provider, status]) => ({
      ...{ id, user_id, provider, status: status.toLowerCase() },
    }));
    const more = [
      { id: "of-another", user_id: `${given.user_id}0`, provider: "github", status: "active" },
    ];
    return [200, { connections: [...more, ...shown], pagination: { total: shown.length + 1 } }];
  }
  if (path === "/connections") {
    const { provider, user_id } = body;
    const status = provider === "at-once" ? "ACTIVE" : "PENDING";
    const id = add(user_id, provider, status);
    const scheme = provider === "insecure" ? "http" : "https";
    const authorization = {
      connect_url: `${scheme}://sign.digitalocean.example/${id}`,
      expires_at: new Date(NOW + 600_000).toISOString(),
    };
    return [201, { connection: { id }, ...(provider !== "at-once" && { authorization }) }];
  }
  const id = path.match(/^\/connections\/(.+)$/)?.[1];
  if (id) {
    const [known] = find((one) => one.id === decodeURIComponent(id));
    if (!known) return [404, { message: "Gone" }];
    if (known[2] === "stuck") return [409, { error: { message: "It stays" } }];
    accounts = accounts.filter((one) => one !== known);
    return [204, ""];
  }
  if (path === "/tools") {
    const tools = [
      { toolSlug: "github_list", description: "Lists.", annotations: { readOnlyHint: true } },
      { name: "make", title: "Make", annotations: { readOnlyHint: false } },
      { name: "bare" },
    ];
    return [200, { tools: given.toolkit_id === "github" ? tools : [] }];
  }
  return [404, { message: "Nothing here" }];
}

/** Which world a request is about, if one. */
function worldOf(text) {
  for (const [name, { world }] of people)
    if (text.includes(name) || text.includes(world)) return world;
}

/** The headers that providers act on. */
const KEPT = /^(authorization|x-api-key|x-pd-.*|mcp-protocol-version)$/;
/** What only TypeScript asks for: more than it needs once a key was refused, how far a sign-in is
 * that has no account, what its runs will need later, and messages of a server without sessions. */
const EXTRA = /bad-|_accounts\/(null|undefined)|\/trs-__rakazo_catalog__(\/tools)?$| GET \/v3$/;

const parsed = (body) => {
  try {
    return JSON.parse(body);
  } catch {
    return body;
  }
};

function note({ method, host, headers, body }, url) {
  const own = Object.entries(headers).filter(([name]) => KEPT.test(name));
  const query = [...url.searchParams].sort(([one], [two]) => (one < two ? -1 : 1));
  const [line] = plainlyAsked([
    { method, host, path: url.pathname, query, headers: Object.fromEntries(own), body },
  ]);
  if (!line || EXTRA.test(`${headers.authorization} ${method} ${url.pathname}`)) return;
  let text = JSON.stringify(line);
  const world = worldOf(decodeURIComponent(text));
  for (const [name, { world, who }] of people)
    if (name.startsWith("rkz_")) text = text.replaceAll(name, `<${who} of ${world}>`);
  // Everyone's lists are asked for by an API, not for a world.
  const by = headers["user-agent"] === "rakazo" ? "rust" : "typescript";
  asked.push({ world: world ?? by[0], line: text });
  return world;
}

export async function answer({ method, host, path, headers, body }) {
  if (host === "registry.npmjs.org") return [404, {}];
  const url = new URL(path, `https://${host}`);
  const read = parsed(body);
  const world = note({ method, host, headers, body: read }, url);
  const start = `${method} ${decodeURIComponent(url.pathname)}`;
  const at = meanwhile.findIndex(
    (one) => start.startsWith(one.start) && (!world || world === one.world),
  );
  const instead = at >= 0 && (await meanwhile.splice(at, 1)[0].work());
  if (Array.isArray(instead)) return instead;
  if (host === COMPOSIO) return composio(method, url, read, headers);
  if (host === PIPEDREAM) return pipedream(method, url, read, headers);
  if (host === DIGITALOCEAN) return digitalocean(method, url, read, headers);
  return pipedreamTools({ method, path }, read, headers);
}

/** What the providers have of a world, and what they were asked about it, in no order as some of it
 * is asked at once. What everyone's lists were asked for has the API's first letter. */
export function requests(world) {
  const own = asked.filter((one) => one.world === world.tag).map(({ line }) => line);
  const shared = asked.filter((one) => one.world === world.tag[0]).map(({ line }) => line);
  const left = accounts.filter(([, owner]) => people.get(owner)?.world === world.tag);
  return {
    own: own.sort(),
    shared: [...new Set(shared)].sort(),
    left: left.map(([id, , , status]) => `${id} ${status}`).sort(),
  };
}
