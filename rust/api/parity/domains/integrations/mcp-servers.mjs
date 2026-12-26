// The tool servers members see, which bots use them, and removing them.
import { text } from "../../blocks.mjs";
import * as shared from "../../chats.mjs";
import {
  assign,
  clientsRow,
  defaultClients,
  install,
  ofOrganization,
  restricted,
  server,
  within,
} from "../../integrations.mjs";
import { ago } from "../../world.mjs";

const { bot, chats, run, said } = shared;
const GMAIL = "https://gmailmcp.googleapis.com/mcp/v1";
const CALENDAR = "https://calendarmcp.googleapis.com/mcp/v1";
const DRIVE = "https://drivemcp.googleapis.com/mcp/v1";
const SLACK = "https://mcp.slack.com/mcp";
const META = "https://mcp.facebook.com/ads";
const GOOGLE = "https://accounts.google.com/";
const NO_REGISTRATION = "Incompatible auth server: does not support dynamic client registration";
const failed = { healthStatus: "error", healthMessage: `It says: ${NO_REGISTRATION}.` };
const client = (id, server, extra) => ({
  oauthClient: { client_id: id, ...(server && { authorization_server: server }), ...extra },
});
const signedIn = { oauth: { tokens: { access_token: "a", token_type: "Bearer" } } };
const found = (server, token) => ({
  authorizationServerUrl: server,
  ...(token && { authorizationServerMetadata: { token_endpoint: token } }),
});

const card = (world, name, status = "pending", extra = {}) => ({
  ...{ kind: "mcp_approval", serverId: world.id(name), serverName: name, status },
  ...{ transport: "streamable_http", ...extra },
});
const HI = said("ann", text("Hi"));
/** The cards of the servers that go, in chats of all kinds. */
const ALL = {
  asked: (_, world) => ({
    messages: [
      HI,
      bot([text("May I?"), card(world, "removed"), "lost", card(world, "plain")], { run: "run" }),
      bot(card(world, "removed", "connected"), { run: "run" }),
      bot(card(world, "removed", "dismissed"), { run: "run" }),
      bot(card(world, "removed"), { botId: null }),
    ],
    runs: { run: run("completed", { source: 0 }) },
  }),
  secret: (_, world) => ({
    messages: [HI, bot([card(world, "removed", "connected"), card(world, "shared gone")])],
    sealed: ["messages"],
  }),
  "of bob": (_, world) => ({
    messages: [said("bob", text("Hi")), bot(card(world, "shared gone"))],
    member: "bob",
  }),
  many: (_, world) => ({
    messages: Array.from({ length: 130 }, () => bot(card(world, "shared gone", "connected"))),
  }),
  "of the plugin": (_, world) => ({
    messages: [bot([card(world, "of plugin", "connected"), card(world, "of plugin too")])],
  }),
  group: (_, world) => ({
    group: ["asked", "secret"],
    messages: [
      HI,
      bot(card(world, "removed"), { run: "one" }),
      bot(card(world, "shared gone", "connected"), { of: "secret" }),
    ],
    runs: { one: run("completed", { source: 0 }) },
  }),
  // What bots lose opens the cards that said they have it.
  loses: (_, world) => ({
    messages: [
      HI,
      bot(card(world, "plain", "connected"), { run: "run" }),
      bot([card(world, "plain", "dismissed"), card(world, "local", "connected")], { run: "run" }),
      bot(card(world, "plain", "connected"), { run: "other" }),
      bot(card(world, "plain", "connected"), { botId: null }),
    ],
    runs: { run: run("completed", { source: 0 }), other: run("completed", { person: "bob" }) },
  }),
  "loses too": (_, world) => ({
    messages: Array.from({ length: 120 }, (_, at) =>
      bot(card(world, at % 2 ? "plain" : "local", "connected")),
    ),
  }),
  "group that loses": (_, world) => ({
    group: ["loses", "loses too"],
    messages: [
      HI,
      bot(card(world, "plain", "connected")),
      bot(card(world, "plain", "connected"), { of: "loses too" }),
      bot(card(world, "local", "connected")),
    ],
  }),
  archived: { owner: { archivedAt: ago(1) } },
  private: { owner: { conversationMode: "private" }, member: "bob" },
};
const home = chats({ space: "home", owner: "ann", all: ALL });
const chat = (name) => home.named(name);

export async function seed(world) {
  await world.space("second", "org", ["ann", "bob"]);
  await world.person("dan");
  await world.insert("member", {
    ...{ id: world.id("org-dan"), organizationId: world.id("org"), userId: world.id("dan") },
    ...{ role: "admin", createdAt: ago(2) },
  });
  await world.session("dan", "dan", "org");
  await install(world, "plugin", { kind: "plugin" });

  await server(world, "plain");
  await server(world, "local", {
    ...{ transport: "stdio", endpoint: null, command: "npx", args: ["-y", 1] },
    ...{ env: { B: "b", A: "a" }, files: { KEY: "k" }, headers: [] },
    holds: { args: ["-y"], env: { A: "secret" } },
  });
  await server(world, "local without", {
    transport: "stdio",
    endpoint: null,
    args: [1],
    env: '"xy"',
  });
  await server(world, "local with", { transport: "stdio", endpoint: null, hasArgs: true });
  await server(world, "sse", { transport: "sse", headers: { "X-Key": "k" }, description: "Old" });
  await server(world, "spelled", { transport: "http", verbatimResults: true, revision: 3 });
  await server(world, "off", { enabled: false, healthStatus: "ok", healthToolCount: 3 });
  await server(world, "installing", { healthStatus: "installing", healthCheckedAt: ago(1) });
  await server(world, "odd health", { healthStatus: "later", healthMessage: "Hm" });
  await server(world, "failed", { healthStatus: "error", healthMessage: "Down" });
  await server(world, "unregistered", failed);
  await server(world, "unregistered but listed", {
    ...failed,
    endpoint: "https://listed.example/mcp",
  });
  await server(world, "of plugin", { installId: world.id("plugin") });
  await server(world, "of plugin too", { installId: world.id("plugin"), holds: { secret: "s" } });

  // What the secret of each holds.
  const holds = {
    bearer: { secret: "s" },
    "empty bearer": { secret: "", oauthGeneration: 2 },
    headers: { headers: { "X-Key": "k" } },
    "empty headers": { headers: {}, env: {}, files: {}, args: [] },
    files: { files: { KEY: "k" } },
    "signed in": signedIn,
    "signed out": { oauth: { clientInformation: { client_id: "c" } } },
    "has client": client("own", GOOGLE, { client_secret: "hidden" }),
    "has unbound client": { ...client("own"), oauth: { discoveryState: found(GOOGLE) } },
    "has null client": { oauthClient: null, oauth: null },
    unreadable: "nothing",
    "no object": [1],
    "null held": null,
  };
  for (const [name, held] of Object.entries(holds)) await server(world, name, { holds: held });
  await server(world, "works with bearer", {
    ...{ healthStatus: "ok", holds: { secret: "s", oauth: { state: "x" } } },
  });
  await server(world, "fails with bearer", {
    ...{ healthStatus: "error", holds: { secret: "s", oauth: { state: "x" } } },
  });
  await server(world, "secret of bob", {
    holds: { secret: "s" },
    owner: { userId: world.id("bob") },
  });
  await server(world, "secret of nowhere", { holds: { secret: "s" }, owner: { spaceId: null } });
  await server(world, "secret elsewhere", {
    ...{ holds: { secret: "s" }, owner: { spaceId: world.id("second") } },
  });

  // Which need a client registered beforehand, and which get one from another.
  await server(world, "slack", { endpoint: SLACK });
  await server(world, "slack with client", { endpoint: SLACK, holds: client("s") });
  await server(world, "slack signed in", { endpoint: SLACK, holds: signedIn, healthStatus: "ok" });
  await server(world, "slack with bearer", { endpoint: SLACK, holds: { secret: "s" } });
  await server(world, "slack with headers", { endpoint: SLACK, holds: { headers: { a: "b" } } });
  await server(world, "slack with empty header", {
    endpoint: SLACK,
    holds: { headers: { a: "" } },
  });
  await server(world, "meta", { endpoint: META });
  await server(world, "meta elsewhere", { endpoint: "https://mcp.facebook.com/other" });
  await server(world, "calendar", { endpoint: CALENDAR, holds: client("google", GOOGLE) });
  await server(world, "gmail", { endpoint: GMAIL, ...failed });
  await server(world, "gmail account", { ...{ endpoint: GMAIL }, accountOfId: world.id("gmail") });
  await server(world, "calendar account", {
    ...{ endpoint: CALENDAR, accountOfId: world.id("calendar") },
  });
  await server(world, "calendar account with header", {
    ...{ endpoint: CALENDAR, accountOfId: world.id("calendar"), headers: { a: "" } },
  });
  await server(world, "calendar account elsewhere", {
    ...{ endpoint: DRIVE, accountOfId: world.id("calendar") },
  });
  await server(world, "account of an account", {
    ...{ endpoint: CALENDAR, accountOfId: world.id("calendar account") },
  });

  // Bob has two clients of Google's, so neither serves his third server.
  const bobs = { userId: world.id("bob"), owner: { userId: world.id("bob") } };
  await server(world, "bobs gmail", { ...bobs, endpoint: GMAIL });
  await server(world, "bobs calendar", {
    ...{ ...bobs, endpoint: CALENDAR, holds: client("one", GOOGLE) },
  });
  await server(world, "bobs drive", {
    ...{ ...bobs, endpoint: DRIVE, holds: client("two", GOOGLE) },
  });
  await server(world, "bobs everywhere", { ...bobs, allSpaces: true });

  // Where they are.
  await server(world, "everywhere", { spaceId: world.id("second"), allSpaces: true });
  await server(world, "elsewhere", { spaceId: world.id("second") });
  await server(world, "reaching", { spaceId: world.id("second") });
  await server(world, "reaching out");
  for (const [name, space] of [
    ["reaching", "home"],
    ["reaching out", "paused"],
    ["reaching out", "second"],
  ])
    await world.insert("mcp_server_spaces", {
      ...{ serverId: world.id(name), spaceId: world.id(space), userId: world.id("ann") },
    });
  const org = ofOrganization(world);
  const owned = { ...org, owner: org };
  await server(world, "shared", { ...owned, holds: client("org", GOOGLE) });
  await server(world, "shared tools", { ...org, organizationTools: ["read", "write"] });
  await server(world, "shared broken tools", { ...org, organizationTools: ["", 1] });
  await server(world, "shared no tools", { ...org, organizationTools: "null" });
  await server(world, "shared installing", { ...org, healthStatus: "installing" });
  await server(world, "shared nowhere", { ...org, organizationWide: false });
  await server(world, "shared second", { ...org, organizationWide: false });
  await server(world, "shared gone", { ...owned, holds: signedIn });
  await server(world, "shared gmail", { ...owned, endpoint: GMAIL });
  for (const space of ["second", "home"].slice(0, 1))
    await world.insert("organization_mcp_server_spaces", {
      ...{ serverId: world.id("shared second"), spaceId: world.id(space) },
    });
  await server(world, "foreign", ofOrganization(world, "other"));
  await server(world, "twin", { slug: "twin-a", name: "Twin" });
  await server(world, "twin again", { slug: "twin-b", name: "Twin" });
  // Rows that no list can show.
  await server(world, "broken address", { endpoint: "nowhere" });
  await server(world, "broken revision", { revision: 0, holds: client(7) });
  await server(world, "removed", { holds: { secret: "s" } });
  await server(world, "account of removed", { accountOfId: world.id("removed") });
  await server(world, "account elsewhere", {
    ...{ accountOfId: world.id("removed"), spaceId: world.id("second") },
  });

  const sealed = await home.seed(world);
  await world.bot("bobs-bot", "bob");
  await world.bot("bobs-selected", "bob", "home", { access: "selected" });
  await world.bot("bot-elsewhere", "ann", "second");
  await assign(world, chat("loses"), "plain");
  await assign(world, chat("loses"), "local", {
    ...{ allowAllTools: false, allowedTools: JSON.stringify(["read", 1, "write"]) },
  });
  await assign(world, chat("loses"), "elsewhere", { allowedTools: '"x"' });
  await assign(world, chat("loses too"), "plain", { allowedTools: "null" });
  await assign(world, chat("loses too"), "local");
  await assign(world, chat("asked"), "shared");
  await assign(world, chat("archived"), "plain");
  await assign(world, "bobs-bot", "shared", { userId: world.id("bob") });
  await assign(world, "bobs-bot", "plain");
  await assign(world, "bot-elsewhere", "everywhere", { spaceId: world.id("second") });
  await world.seal(sealed);

  for (const [name, person, space, id] of [
    ["own", "ann", "second", "home"],
    ["left", "ann", "private", "home"],
    ["bobs", "bob", "home", "home"],
  ])
    await world.insert("mcp_oauth_sessions", {
      ...{ id: world.id(`sign-in-${name}`), userId: world.id(person), spaceId: world.id(space) },
      ...{ serverId: world.id("plain"), endpoint: "https://plain.example/mcp", redirectUri: id },
      oauthCiphertext: "none",
    });
}

const json = (value) => JSON.stringify(value);
const call = (path, as, input, extra = {}) => ({
  ...{ call: `mcp/${path}`, name: `${path} ${as} ${json(extra.name ?? "")}`, as },
  ...(input !== undefined && { input }),
  ...Object.fromEntries(Object.entries(extra).filter(([key]) => key !== "name")),
});
const LISTED = clientsRow(
  json({
    "https://issuer.example": { client_id: "c", servers: ["https://listed.example"] },
    [GOOGLE]: { client_id: "g", client_secret: "secret-value", servers: ["https://a.example"] },
  }),
);
/** Each names what is wrong with a row in its own words, and tells of a row and its columns apart. */
const list = (as, extra) =>
  call("servers/list", as, undefined, {
    ...{ drawn: /(?<=\\?"issues\\?":\\?")[^"\\]*/g, unorderedLog: true },
    ...extra,
  });
const clear = defaultClients();
const agents = (as, name, input, extra = {}) =>
  call(
    "servers/agents",
    as,
    (world) => ({ id: world.id(name), ...(typeof input === "function" ? input(world) : input) }),
    { name: `${name} ${extra.name ?? json(typeof input === "function" ? {} : input)}`, ...extra },
  );
const ids = (names) => (world) => ({ allBots: false, botIds: names.map((name) => world.id(name)) });
const replace = (as, bot, assignments, extra = {}) =>
  call(
    "assignments/replace",
    as,
    (world) => ({
      botId: world.id(bot),
      assignments: assignments.map(([name, more]) => ({ serverId: world.id(name), ...more })),
    }),
    { name: `${bot} ${json(assignments)}`, ...extra },
  );
const tools = (as, name, input, extra = {}) =>
  call(
    "servers/organizationTools",
    as,
    (world) => ({ id: world.id(name), expectedRevision: 1, ...input }),
    { name: `${name} ${json(input)}`, ...extra },
  );
const remove = (as, name, extra) =>
  call("servers/remove", as, (world) => ({ id: world.id(name) }), { name, ...extra });
const all = (as, extra) => call("assignments/all", as, undefined, extra);
const of = (as, bot) =>
  call("assignments/list", as, (world) => ({ botId: world.id(bot) }), { name: bot });

export const steps = [
  list("ann", { before: clear }),
  list("bob"),
  list("dan"),
  list("cat"),
  list("ann", { headers: within("second"), name: "second" }),
  list("ann", { headers: within("away"), name: "away" }),
  list("ann", { name: "with default clients", before: defaultClients(LISTED), serverWide: true }),
  ...["shared", "unregistered but listed"].map((name) =>
    agents("ann", name, { allBots: true }, { name: "with default clients" }),
  ),
  list("ann", {
    name: "with unreadable ones",
    before: defaultClients("nothing"),
    serverWide: true,
  }),
  list("ann", { name: "without them again", before: clear }),
  ...["ann", "bob", "dan", "cat"].map((as) => call("servers/spaceAccess", as)),
  call("servers/spaceAccess", "ann", undefined, { headers: within("away"), name: "as a guest" }),
  ...["own", "left", "bobs", "missing"].map((name) =>
    call("oauth/sessionSpace", "ann", (world) => ({ sessionId: world.id(`sign-in-${name}`) }), {
      name,
    }),
  ),

  ...["ann", "bob", "cat"].map((as) => all(as)),
  all("ann", { headers: within("second"), name: "second" }),
  ...["loses", "asked", "archived", "private"].map((name) => of("ann", chat(name))),
  ...[chat("loses"), chat("asked"), "bobs-bot"].map((name) => of("bob", name)),
  ...["bobs-bot", "bobs-selected", "bot-elsewhere", "missing"].map((name) => of("ann", name)),

  tools("bob", "shared", { tools: null }),
  tools("ann", "plain", { tools: null }),
  tools("ann", "shared", { tools: ["read", "write", "read"] }),
  tools("ann", "shared", { tools: ["read"] }),
  tools("ann", "shared", { tools: [], expectedRevision: 2 }),
  tools("dan", "shared", { tools: null, expectedRevision: 3 }),
  tools("ann", "shared installing", { tools: ["read"] }),
  tools("ann", "shared second", { tools: ["read"] }),
  tools("ann", "foreign", { tools: ["read"] }),
  tools("ann", "missing", { tools: ["read"] }),

  agents("bob", "plain", { allBots: true }),
  agents("ann", "shared", { allBots: false }),
  agents("ann", "gmail", { allBots: false }),
  agents("ann", "gmail account", { allBots: true }),
  agents("bob", "bobs gmail", { allBots: true }),
  agents("ann", "slack", { allBots: true, botIds: ["ignored"] }),
  agents("ann", "elsewhere", { allBots: true }),
  agents("ann", "reaching", { allBots: true }),
  agents("ann", "everywhere", { allBots: false, botIds: [] }),
  agents("ann", "broken address", { allBots: true }),
  agents("ann", "plain", ids(["missing"]), { name: "a missing bot" }),
  agents("ann", "plain", ids(["bot-elsewhere"]), { name: "a bot elsewhere" }),
  agents("ann", "plain", ids(["bobs-bot"]), { name: "bob's bot" }),
  agents("ann", "plain", ids([chat("asked"), chat("asked"), chat("archived"), chat("private")]), {
    name: "others",
  }),
  agents("ann", "plain", ids([chat("asked")]), { name: "one of them" }),
  all("ann", { name: "after" }),
  agents("ann", "plain", ids([]), { name: "none" }),

  replace("bob", chat("loses"), []),
  replace("ann", "missing", []),
  replace("ann", "bobs-bot", [["plain"]]),
  replace("ann", chat("loses"), [["missing"]]),
  replace("ann", chat("loses"), [["plain"], ["plain"]]),
  replace("ann", chat("loses"), [["foreign"]]),
  replace("ann", chat("asked"), [
    ["shared", { allowAllTools: false, allowedTools: ["read", "read"] }],
    ["plain", {}],
    ["off", { allowAllTools: false }],
  ]),
  replace("ann", chat("private"), [["everywhere", { allowedTools: ["x"] }]]),
  replace("ann", chat("archived"), []),
  replace("bob", "bobs-bot", [["shared"], ["bobs everywhere"]]),
  replace("ann", chat("loses too"), []),
  replace("ann", chat("loses"), [["elsewhere"]]),
  replace("ann", chat("loses"), []),
  replace("ann", chat("loses"), []),

  remove("bob", "removed"),
  remove("bob", "shared gone"),
  remove("ann", "foreign"),
  remove("ann", "missing"),
  remove("ann", "removed", { before: restricted() }),
  remove("ann", "removed", { name: "again" }),
  remove("ann", "shared gone"),
  remove("dan", "shared nowhere"),
  remove("ann", "elsewhere"),
  remove("ann", "everywhere"),
  remove("ann", "secret of bob"),
  remove("ann", "plain"),
  list("ann", { name: "at the end" }),
];
export const tables = ["mcp_servers", "bot_mcp_servers", "secrets", "mcp_server_spaces"];
export const { queries } = shared;
/** More cards than are read at once are turned down in no order. */
export const requests = (world) => {
  const [messages, events, tasks] = shared.requests(world);
  return [messages, events.map((event) => json(event)).sort(), tasks];
};
