// Adding tool servers, changing them and asking them what they can do. The servers are the fake
// proxy's.
import {
  allows,
  assign,
  ofOrganization,
  policy,
  restricted,
  server,
  within,
} from "../../integrations.mjs";
import { at, open, requests, signsInAt } from "../../tool-servers.mjs";
import { ago } from "../../world.mjs";

const json = (value) => JSON.stringify(value);
const signedIn = (world, name) => ({
  oauth: {
    tokens: { access_token: "good-old", token_type: "Bearer", refresh_token: "renews" },
    clientInformation: { client_id: "client-old" },
    discoveryState: { authorizationServerUrl: signsInAt(world, name) },
  },
});

export async function seed(world) {
  await world.space("second", "org", ["ann", "bob"]);
  await world.person("dan");
  await world.insert("member", {
    ...{ id: world.id("org-dan"), organizationId: world.id("org"), userId: world.id("dan") },
    ...{ role: "admin", createdAt: ago(2) },
  });
  await world.session("dan", "dan", "org");
  for (const name of ["one", "two"]) await world.bot(name, "ann");
  await world.bot("bobs-bot", "bob", "home", { access: "selected" });
  await world.bot("archived", "ann", "home", { archivedAt: ago(1) });
  await world.bot("elsewhere-bot", "ann", "second");

  const org = ofOrganization(world);
  const own = (name, kind, extra = {}) =>
    server(world, name, { endpoint: `${at(world, kind)}/mcp`, ...extra });
  await own("shared", "open-again-shared", org);
  await own("shared keyed", "keyed-again-shared", {
    ...{ ...org, owner: org, holds: { secret: "good-key" } },
  });
  await own("shared nowhere", "open-again-nowhere", { ...org, organizationWide: false });
  await own("taken", "open-again-taken", { name: "Taken" });
  await own("plain", "open-again-plain", { healthStatus: "error", healthMessage: "Old" });
  await own("keyed", "keyed-again-own", { holds: { secret: "good-key" } });
  await own("refused keyed", "keyed-again-refused", {
    ...{ holds: { secret: "good-key" }, healthStatus: "error" },
    healthMessage: "The server rejected the connection credentials.",
  });
  await own("wrong key", "keyed-again-wrong", { holds: { secret: "bad-key-value" } });
  await own("headed", "keyed-again-headed", {
    ...{ holds: { headers: { "X-Key": "good", "X-Other": "o" } } },
    headers: { "X-Key": true, "X-Other": true },
  });
  await own("signed in", "usual-again-in", { holds: signedIn(world, "usual-again-in") });
  await own("signed in too", "usual-again-too", { holds: signedIn(world, "usual-again-too") });
  await own("to sign in", "usual-again-out");
  await own("has client", "usual-again-client", { holds: { oauthClient: { client_id: "own" } } });
  await own("has bound client", "usual-again-bound", {
    holds: {
      ...signedIn(world, "usual-again-bound"),
      oauthClient: {
        ...{ client_id: "own", client_secret: "own-secret" },
        authorization_server: signsInAt(world, "usual-again-bound"),
      },
    },
  });
  await own("closed", "closed-again-own");
  await own("composio", "composio-again-own");
  await own("composio of all", "composio-again-shared", org);
  await own("executor", "executor-again-own");
  await own("executor of all", "executor-again-shared", org);
  for (const kind of [
    ...["empty", "forbidden", "down", "missing", "page", "moved", "refusing", "listless"],
    ...["unlucky", "pageless"],
  ])
    await own(kind, `${kind}-again-own`);
  await own("off", "open-again-off", { enabled: false });
  await own("unreadable", "open-again-unreadable", { holds: "nothing" });
  await own("no object", "open-again-object", { holds: [1] });
  await own("elsewhere", "open-again-elsewhere", { spaceId: world.id("second") });
  await own("everywhere", "open-again-everywhere", {
    ...{ spaceId: world.id("second"), allSpaces: true },
    ...{ holds: { secret: "s" }, owner: { spaceId: null } },
  });
  await own("of bob", "open-again-bob", { userId: world.id("bob") });
  await own("reaching", "open-again-reaching", { holds: { secret: "s" } });
  await world.insert("mcp_server_spaces", {
    ...{ serverId: world.id("reaching"), spaceId: world.id("second"), userId: world.id("ann") },
  });
  await server(world, "local", {
    ...{ transport: "stdio", endpoint: null, command: "npx", args: ["-y", "tool"] },
    ...{ env: { A: true }, holds: { env: { A: "secret" } } },
  });
  await server(world, "local waiting", {
    ...{ transport: "stdio", endpoint: null, command: "npx" },
    holds: {
      env: { TOKEN: "$" + "{oauth.access_token}" },
      oauthClient: { client_id: "c", authorization_server: signsInAt(world, "usual-again-local") },
    },
  });

  // One with accounts, which move along.
  const parent = { slug: "parent", name: "Parent", holds: { secret: "s" } };
  await own("parent", "open-again-parent", parent);
  const accountOfId = world.id("parent");
  await own("account", "open-again-parent", {
    ...{ accountOfId, holds: { headers: { "X-A": "a" }, secret: "own" }, headers: { "X-A": true } },
  });
  await own("account away", "open-again-parent", {
    ...{ accountOfId, spaceId: world.id("second"), holds: signedIn(world, "usual") },
    owner: { spaceId: world.id("second") },
  });
  await own("account broken", "open-again-parent", { accountOfId, holds: [1] });
  await own("account bare", "open-again-parent", { accountOfId, headers: { "X-B": true } });
  await own("lost parent", "open-again-lost");
  await own("lost account", "open-again-lost", {
    ...{ accountOfId: world.id("lost parent"), holds: "nothing" },
  });
  for (const bot of ["one", "archived"]) await assign(world, bot, "plain");
}

/** A server's own shown short name, where a member's app draws one. */
const call = (path, as, input, extra = {}) => ({
  ...{ call: `mcp/servers/${path}`, as, input, goesOn: 250, unorderedLog: true, ...extra },
  name: `${path} ${as} ${extra.name ?? ""}`,
});
const config = (name, kind, extra) => (world) => ({
  ...{ slug: name.toLowerCase().replaceAll(" ", "-"), name, transport: "streamable_http" },
  endpoint: `${at(world, kind)}/mcp`,
  ...(typeof extra === "function" ? extra(world) : extra),
});
const create = (as, name, kind, extra, more) =>
  call("create", as, config(name, kind, extra), { name: `${name} ${kind}`, ...more });
const shared = (as, name, kind, extra, more) =>
  call("createForOrganization", as, config(name, kind, extra), { name, ...more });
const forBots = (as, name, kind, bots, more) =>
  call(
    "createForBots",
    as,
    (world) => ({
      config: config(name, kind)(world),
      botIds: bots.map((bot) => world.id(bot)),
    }),
    { name: `${name} ${bots}`, ...more },
  );
const inSpaces = (as, name, kind, spaces, access, more) =>
  call(
    "createInSpaces",
    as,
    (world) => ({
      config: config(name, kind)(world),
      spaceIds: spaces.map((space) => world.id(space)),
      access: { ...access, botIds: (access.botIds ?? []).map((bot) => world.id(bot)) },
    }),
    { name: `${name} ${spaces} ${json(access)}`, ...more },
  );
const stdio = (extra) => ({
  ...{ transport: "stdio", endpoint: undefined, command: "npx", args: ["-y", "tool"], env: {} },
  ...extra,
});
/** The settings of a server as its form sends them, with what is changed in them. */
const update = (as, id, kind, extra, more = {}) => {
  const { revision, access, ...rest } = more;
  return call(
    access ? "save" : "update",
    as,
    (world) => ({
      id: world.id(id),
      config: config(id, kind, extra)(world),
      ...(revision !== undefined && { expectedRevision: revision }),
      ...(access && {
        access: { ...access, botIds: (access.botIds ?? []).map((bot) => world.id(bot)) },
      }),
    }),
    { name: `${id} ${kind} ${typeof extra === "function" ? "" : json(extra ?? {})}`, ...rest },
  );
};
const secret = (as, id, value, more) =>
  call("update", as, (world) => ({ id: world.id(id), secret: value }), {
    name: `secret of ${id}`,
    ...more,
  });
const test = (as, id, more) =>
  call("test", as, (world) => ({ id: world.id(id) }), { name: id, ...more });
const tools = (as, id, more) =>
  call("tools", as, (world) => ({ id: world.id(id) }), { name: id, ...more });
const PERMISSIVE = allows(true, true, true);
const client = (more) => ({ oauthClient: { clientId: "typed", ...more } });

export const steps = [
  // Adding.
  create("ann", "Open", "open"),
  create("ann", "Open", "open-again-two", {}, { name: "taken" }),
  create("ann", "Taken", "open-again-three", {}, { name: "taken before" }),
  create("ann", "Keyed new", "keyed", { secret: "good-key", description: "Mine" }),
  create("ann", "Headed new", "keyed-again-head", { headers: { "X-Key": "good", "X-No": "" } }),
  create("ann", "Wrong new", "keyed-again-bad", { secret: "bad-key" }),
  create("ann", "Usual new", "usual"),
  create("ann", "Closed new", "closed"),
  create("ann", "Client new", "closed-again-client", client()),
  create("ann", "Client bound", "closed-again-bound", (world) =>
    client({
      ...{ clientSecret: "s", scope: "a b", authorizationParams: "x=1" },
      authorizationServer: signsInAt(world, "closed-again-bound"),
    }),
  ),
  create("ann", "Sse new", "open-again-sse", { transport: "sse" }),
  create("ann", "Off new", "open-again-off-new", { enabled: false }),
  create("ann", "Verbatim", "empty-again-verbatim", { verbatimResults: true }),
  create("ann", "Down new", "down-again-new"),
  create("ann", "Bad slug", "open-again-slug", { slug: "Bad Slug" }),
  create("ann", "Shared twice", "open-again-shared"),
  create("ann", "Shared nowhere twice", "open-again-nowhere"),
  create("ann", "Private", "open", { endpoint: "https://10.0.0.1/mcp" }),
  create("ann", "Loopback", "open", { endpoint: "http://127.0.0.1:9/mcp" }),
  create("ann", "Plain", "open", (world) => ({
    endpoint: `${at(world, "open")}/mcp`.replace("https", "http"),
  })),
  create("ann", "Metadata", "open", { endpoint: "https://metadata.google.internal/mcp" }),
  create("ann", "Local new", "open", stdio()),
  create("ann", "Local bad", "open", stdio({ env: { A: "$" + "{oauth.nothing}" } })),
  create("bob", "Bobs", "open-again-bobs"),
  create("bob", "Bobs shared", "open-again-shared"),
  create("ann", "Paused", "open", {}, { headers: within("paused") }),
  create("ann", "No own", "open-again-no", {}, { before: allows(false, true, true) }),
  shared("ann", "Shared new", "open-again-all", {}, { name: "allowed all the same" }),
  create("ann", "Own again", "open-again-yes", {}, { before: PERMISSIVE }),
  create("ann", "In limited", "open-again-limit", {}, { before: restricted(["mcp", "plain"]) }),
  create("bob", "Not in limited", "open-again-limited"),
  shared("dan", "Not of admin", "open-again-admin"),
  create("ann", "Unlimited", "open-again-unlimited", {}, { before: policy() }),
  shared("dan", "Of admin", "keyed-again-admin", { secret: "good-key" }),
  shared("ann", "Of admin", "open-again-other", {}, { name: "the same name" }),
  shared("ann", "Shared again", "open-again-shared", {}, { name: "the same address" }),
  shared("bob", "Of bob", "open-again-of-bob"),
  forBots("ann", "For one", "open-again-one", ["one"]),
  forBots("ann", "For none", "open-again-none", []),
  forBots("ann", "For twice", "open-again-twice", ["one", "two", "one"]),
  forBots("ann", "For bobs", "open-again-for-bobs", ["one", "bobs-bot"]),
  forBots("ann", "For nobody", "open-again-nobody", ["nobody"]),
  forBots("ann", "For away", "open-again-away", ["elsewhere-bot"]),
  forBots("ann", "For archived", "open-again-archived", ["archived"]),
  inSpaces("ann", "Placed", "open-again-placed", ["home", "second", "home"], { allBots: true }),
  inSpaces("ann", "Placed here", "keyed-again-here", ["home"], { allBots: false, botIds: ["one"] }),
  inSpaces("ann", "Not here", "open-again-not", ["second"], { allBots: true }),
  inSpaces("ann", "Not mine", "open-again-mine", ["home", "private"], { allBots: true }),
  inSpaces("ann", "Unknown", "open-again-unknown", ["home", "unknown"], { allBots: true }),
  inSpaces("ann", "Placed", "open-again-more", ["home"], { allBots: true }),

  // Asking.
  ...["plain", "keyed", "refused keyed", "wrong key", "headed", "signed in", "to sign in"].flatMap(
    (name) => [tools("ann", name), test("ann", name)],
  ),
  ...["has client", "closed", "composio", "composio of all", "executor", "executor of all"].flatMap(
    (name) => [tools("ann", name), test("ann", name)],
  ),
  ...["empty", "forbidden", "down", "missing", "page", "moved", "refusing", "listless"].flatMap(
    (name) => [tools("ann", name), test("ann", name)],
  ),
  ...["unlucky", "pageless", "unreadable", "no object", "off", "local", "local waiting"].flatMap(
    (name) => [tools("ann", name), test("ann", name)],
  ),
  ...["shared", "shared keyed", "elsewhere", "everywhere", "of bob", "unknown"].flatMap((name) => [
    tools("ann", name),
    test("ann", name),
    test("bob", name),
    tools("dan", name),
  ]),
  test("ann", "plain", { before: restricted(["mcp", "keyed"]), name: "not allowed" }),
  test("ann", "keyed", { name: "allowed" }),
  tools("ann", "plain", { name: "not allowed" }),
  test("ann", "shared", { before: policy(), name: "allowed again" }),

  // Changing.
  update("ann", "plain", "open-again-plain", { name: "Plain two", description: "New" }),
  update("ann", "plain", "open-again-plain", { name: "Plain two" }, { revision: 1 }),
  update("ann", "plain", "open-again-plain", { name: "Plain three" }, { revision: 2 }),
  update("ann", "plain", "open-again-plain", { slug: "taken" }),
  update("ann", "plain", "open-again-plain", { slug: "plain-new", verbatimResults: true }),
  update("ann", "plain", "open-again-moved"),
  update("ann", "plain", "open-again-shared"),
  update("ann", "plain", "open", { endpoint: "https://10.1.2.3/" }),
  update("ann", "plain", "open", stdio()),
  update("ann", "local", "open", stdio()),
  update("ann", "local", "open-again-local"),
  update("ann", "keyed", "keyed-again-own"),
  update("ann", "keyed", "keyed-again-own", { secret: "other-key" }),
  update("ann", "keyed", "keyed-again-own", { clearCredential: true }),
  update("ann", "keyed", "keyed-again-own", { headers: { "X-Key": "good" } }),
  update("ann", "keyed", "keyed-again-own", { headers: { "X-Key": "", "X-Two": "" } }),
  update("ann", "keyed", "keyed-again-gone", { headers: { "X-Key": "", "X-Two": "two" } }),
  update("ann", "headed", "keyed-again-headed", { headers: { "X-Other": "" } }),
  update("ann", "headed", "keyed-again-headed", {}),
  update("ann", "signed in", "usual-again-in", { name: "Still signed in" }),
  update("ann", "signed in", "usual-again-in", client()),
  update("ann", "signed in too", "usual-again-moved"),
  update("ann", "has client", "usual-again-client", { oauthClient: null }),
  update("ann", "has bound client", "usual-again-bound", (world) =>
    client({ clientId: "own", authorizationServer: signsInAt(world, "usual-again-bound") }),
  ),
  update("ann", "has bound client", "usual-again-unbound"),
  update("ann", "unreadable", "open-again-unreadable", { name: "Read" }),
  update("ann", "unreadable", "open-again-unread"),
  update("ann", "unreadable", "open-again-unread", { clearCredential: true }),
  update("ann", "no object", "open-again-object", { name: "Object" }),
  update("ann", "no object", "open-again-moved-object"),
  update("ann", "off", "open-again-off", { enabled: true }),
  update("ann", "off", "open-again-off", { enabled: false }),
  update("ann", "elsewhere", "open-again-elsewhere"),
  update("ann", "everywhere", "open-again-everywhere", { secret: "new" }),
  update("ann", "everywhere", "open-again-everywhere", { slug: "taken" }),
  update("ann", "reaching", "open-again-reaching", { secret: "new", slug: "reaching-new" }),
  update("ann", "of bob", "open-again-bob"),
  update("ann", "unknown", "open"),
  update("bob", "shared", "open-again-shared"),
  update("dan", "shared", "open-again-shared", { name: "Shared two" }, { headers: within("home") }),
  update("ann", "shared", "open-again-shared-moved", { secret: "all" }),
  update("ann", "shared", "keyed-again-shared", {}, { name: "another shared one's address" }),
  update("ann", "shared keyed", "keyed-again-shared", { slug: "shared" }),
  secret("ann", "headed", "typed"),
  secret("ann", "local", "typed"),
  secret("ann", "local waiting", "typed"),
  secret("ann", "signed in", "typed"),
  secret("ann", "shared keyed", "good-key"),
  secret("ann", "unreadable", "typed"),
  secret("bob", "shared keyed", "typed"),

  // With accounts.
  update("ann", "parent", "open-again-parent", { name: "Parent two" }),
  update("ann", "account", "open-again-other-place", { name: "Account two" }),
  update("ann", "account", "open-again-other-place", { secret: "typed" }),
  update("ann", "account", "open-again-parent", { secret: "typed", headers: { "X-A": "" } }),
  update("ann", "account", "open-again-parent", { transport: "sse" }),
  update("ann", "account", "open", stdio()),
  update("ann", "parent", "open", stdio()),
  update("ann", "parent", "open-again-parent", { transport: "sse" }, { name: "another way" }),
  update("ann", "parent", "open-again-parent-moved"),
  update("ann", "lost parent", "open-again-lost-moved"),

  // Together with which bots use it.
  update("ann", "plain", "open-again-moved", {}, { access: { allBots: true } }),
  update("ann", "plain", "open-again-moved", {}, { access: { allBots: false, botIds: ["two"] } }),
  update("ann", "plain", "open-again-moved", {}, { access: { allBots: false, botIds: [] } }),
  update(...["ann", "plain", "open-again-moved", {}], {
    access: { allBots: false, botIds: ["one", "bobs-bot"] },
  }),
  update("ann", "shared", "open-again-shared-moved", {}, { access: { allBots: false } }),
  update(...["ann", "plain", "open-again-last", { name: "Last" }], {
    access: { allBots: false, botIds: ["one", "one"] },
    revision: 1,
  }),

  // Where a Space limits tools, only who owns all that allow one can move it.
  update("ann", "plain", "open-again-owned", {}, { before: restricted(["mcp", "plain"]) }),
  update("ann", "keyed", "keyed-again-owned", {}, { name: "not listed" }),
  update("ann", "parent", "open-again-parent-owned", {}, { name: "not listed" }),
  update("ann", "plain", "open-again-owned", { name: "Allowed" }, { before: policy() }),
  {
    ...{ call: "mcp/servers/list", as: "ann", name: "list at the end" },
    drawn: /(?<=\\?"issues\\?":\\?")[^"\\]*/g,
    before: open,
  },
];

export const tables = [
  ...["mcp_server_spaces", "bot_mcp_servers", "secrets", "space_policies", "audit_events"],
  ...["mcp_oauth_sessions", "security_events"],
];
/** A server by its name, as its id is drawn where a member added it. */
export const queries = {
  mcp_servers: `SELECT to_jsonb(item) AS row FROM "mcp_servers" AS item
    WHERE item."userId" LIKE $1 OR item."organizationId" LIKE $1`,
};
export { requests };
