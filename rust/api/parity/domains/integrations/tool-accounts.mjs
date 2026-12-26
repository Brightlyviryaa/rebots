// Connecting tool servers by their address, from a card in a chat or not, and adding accounts to
// them. The servers are the fake proxy's.
import { text } from "../../blocks.mjs";
import * as shared from "../../chats.mjs";
import {
  allows,
  assign,
  ofOrganization,
  policy,
  restricted,
  server,
  within,
} from "../../integrations.mjs";
import { at, open, requests as seen, signsInAt } from "../../tool-servers.mjs";
import { ago } from "../../world.mjs";

const { bot, chats, run, said } = shared;
const json = (value) => JSON.stringify(value);
const app = (provider, extra) => ({
  ...{ kind: "app_connect", connectorId: "mcp_preset", provider, name: provider },
  ...{ description: "", logo: null, status: "pending", ...extra },
});
const HI = said("ann", text("Hi"));
const carded = (blocks, more = {}) => ({
  messages: [HI, bot(blocks, { run: "run" })],
  runs: { run: run("completed", { source: 0, ...more }) },
});
const ALL = {
  linear: carded(app("linear")),
  "linear again": carded(app("linear")),
  notion: carded(app("notion")),
  deepwiki: carded(app("deepwiki")),
  "deepwiki again": carded(app("deepwiki")),
  exa: carded(app("exa")),
  sentry: carded(app("sentry")),
  "sentry with client": carded(app("sentry")),
  done: carded(app("deepwiki", { status: "connected" })),
  "of bob": carded(app("deepwiki"), { person: "bob" }),
  plain: { messages: [HI] },
  accounts: (_, world) => carded(app("linear", { accountParentId: world.id("linear-server") })),
  "accounts of another": (_, world) =>
    carded(app("notion", { accountParentId: world.id("linear-server") })),
  chosen: (_, world) => carded(app("linear", { accountServerId: world.id("linear-account") })),
  "to edit": (_, world) => carded(app("linear", { accountServerId: world.id("linear-account") })),
  counted: (_, world) => carded(app("linear", { accountParentId: world.id("linear-server") })),
  "counted on": (_, world) => carded(app("linear", { accountParentId: world.id("linear-server") })),
  added: (_, world) => carded(app("linear", { accountParentId: world.id("linear-server") })),
  "added again": (_, world) =>
    carded(app("linear", { accountParentId: world.id("linear-server") })),
  "with form": (_, world) => carded(app("linear", { accountParentId: world.id("linear-server") })),
  "with client": (_, world) =>
    carded(app("linear", { accountParentId: world.id("linear-server") })),
  second: carded(app("exa")),
};
const home = chats({ space: "home", owner: "ann", all: ALL });
const LINEAR = "https://mcp.linear.app/mcp";
const NOTION = "https://mcp.notion.com/mcp";
const DEEPWIKI = "https://mcp.deepwiki.com/mcp";
const EXA = "https://mcp.exa.ai/mcp";
const SENTRY = "https://mcp.sentry.dev/mcp";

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
  const sealed = await home.seed(world);
  await world.bot("bobs-bot", "bob");
  await world.bot("elsewhere-bot", "ann", "second");

  const own = (name, kind, extra = {}) =>
    server(world, name, { endpoint: `${at(world, kind)}/mcp`, ...extra });
  await own("work", "open-again-work", { name: "Work" });
  await own("ruled", "keyed-again-ruled", {
    ...{ slug: "ruled", name: "Ruled", allBots: false, holds: { secret: "good-key" } },
    ...{ headers: { "X-Key": true }, allSpaces: true },
  });
  await own("placed", "open-again-placed", { slug: "placed" });
  await world.insert("mcp_server_spaces", {
    ...{ serverId: world.id("placed"), spaceId: world.id("second"), userId: world.id("ann") },
  });
  await own("long", "open-again-long", { slug: "l".repeat(63), name: "N".repeat(110) });
  await own("off", "open-again-off", { enabled: false });
  await own("signed in", "usual-again-in", { holds: signedIn(world, "usual-again-in") });
  await own("events", "open-again-events", { transport: "sse" });
  await own("bobs", "open-again-bobs", { userId: world.id("bob") });
  await own("elsewhere", "open-again-elsewhere", { spaceId: world.id("second") });
  await own("shared", "open-again-shared", ofOrganization(world));
  await own("shared to sign in", "usual-again-shared", ofOrganization(world));
  await server(world, "local", { transport: "stdio", endpoint: null, command: "npx" });
  await server(world, "linear-server", {
    ...{ endpoint: LINEAR, slug: "linear", name: "Linear" },
    ...{ holds: signedIn(world, "usual"), createdAt: ago(3) },
  });
  await server(world, "linear-account", {
    ...{ endpoint: LINEAR, slug: "linear-work", name: "Linear (Work)" },
    ...{ accountOfId: world.id("linear-server"), createdAt: ago(2) },
  });
  await assign(world, "elsewhere-bot", "ruled", { spaceId: world.id("second") });
  await assign(world, home.named("plain"), "ruled", {
    allowAllTools: false,
    allowedTools: json(["echo"]),
  });
  await assign(world, "bobs-bot", "ruled", { userId: world.id("bob") });

  const named = (tool) => `mcp__ruled__${tool}`;
  const action = (server, more) =>
    `connection-tool:${json({ connectionId: world.id(server), path: "mail.send", connectionName: "Ruled", ...more })}`;
  const rules = [
    ["ann", "always_allow", "tool", named("echo")],
    ["ann", "require_approval", "tool", named("write_all")],
    ["ann", "deny", "tool", "MCP__Ruled__Delete"],
    ["ann", "deny", "tool", "mcp__ruled-other__echo"],
    ["ann", "require_approval", "tool", "gmail_send"],
    ["ann", "require_approval", "category", named("category")],
    ["ann", "deny", "connection_tool", action("ruled", { connectionRevision: 3 })],
    ["ann", "require_approval", "connection_tool", action("ruled", { path: "mail.read" })],
    ["ann", "deny", "connection_tool", action("work")],
    ["ann", "deny", "connection_tool", "connection-tool:{"],
    ["ann", "deny", "connection_tool", "ruled"],
    ["ann", "always_allow", "connection_tool", action("ruled", { path: "always" })],
    ["bob", "deny", "tool", named("echo")],
  ];
  for (const [index, [person, effect, matchKind, matchValue]] of rules.entries()) {
    await world.insert("user_action_approval_rules", {
      ...{ id: world.id(`rule-${index}`), userId: world.id(person), effect, matchKind, matchValue },
    });
    await world.insert("action_approval_rules", {
      ...{ id: world.id(`space-rule-${index}`), createdByUserId: world.id(person) },
      ...{ spaceId: world.id(index % 2 ? "home" : "second"), effect, matchKind, matchValue },
    });
  }
  await world.seal(sealed);
}

const call = (path, as, input, extra = {}) => ({
  ...{ call: path, as, input, goesOn: 250, unorderedLog: true, ...extra },
  name: `${path} ${as} ${extra.name ?? ""}`,
});
const connect = (as, name, endpoint, input = {}, extra = {}) =>
  call(
    "mcp/servers/connect",
    as,
    (world) => ({
      name,
      endpoint: endpoint.startsWith("http") ? endpoint : `${at(world, endpoint)}/mcp`,
      ...(typeof input === "function" ? input(world) : input),
    }),
    {
      save(world, answer) {
        world.saved ??= {};
        const kept = answer?.signIn?.sessionId ?? (answer?.setupRequired && answer.server);
        if (kept) world.saved[extra.kept ?? name] = kept;
      },
      ...extra,
      name: `${name} ${typeof input === "function" ? "" : json(input)} ${extra.name ?? ""}`,
    },
  );
const complete = (as, name, extra = {}) =>
  call(
    "mcp/oauth/complete",
    as,
    (world) => {
      const session = world.saved?.[name] ?? "none";
      return { sessionId: session, state: session, code: "code-1" };
    },
    { ...extra, name: `${name} ${extra.name ?? ""}` },
  );
/** From the card of a chat. */
const card =
  (name, provider, more = {}) =>
  (world) => ({
    card: {
      botId: home.part(world, name),
      threadId: home.part(world, name, "chat"),
      messageId: home.part(world, name, 1),
      appProvider: provider,
    },
    ...(typeof more === "function" ? more(world) : more),
  });
const chosen = (id, more) => (world) => ({ account: { id: world.id(id), ...more } });
const add = (as, id, name, input = {}, extra = {}) =>
  call(
    "mcp/servers/addAccount",
    as,
    (world) => ({
      ...{ id: world.id(id), name },
      ...(typeof input === "function" ? input(world) : input),
    }),
    {
      ...extra,
      name: `${id} ${name} ${typeof input === "function" ? "" : json(input)} ${extra.name ?? ""}`,
    },
  );
const its =
  (name, at = 1) =>
  (world) => ({
    card: { threadId: home.part(world, name, "chat"), messageId: home.part(world, name, at) },
  });
const typed = (more) => ({ oauthClient: { clientId: "typed", ...more } });

export const steps = [
  // Accounts.
  add("ann", "work", "Private"),
  add("ann", "work", "Private"),
  add("ann", "work", "private!"),
  add("ann", "work", "  Büro & Co  "),
  add("ann", "work", "仕事"),
  add("ann", "work", "仕事"),
  add("ann", "work", "ｶﾀｶﾅ"),
  add("ann", "work", "--"),
  add("ann", "work", "Work", { headers: { "X-Key": "k", "X-None": "" } }),
  add("ann", "work", "Client", typed()),
  add("ann", "work", "Its place", (world) => ({
    expectedEndpoint: `${at(world, "open-again-work").toUpperCase()}/mcp`,
    expectedTransport: "streamable_http",
  })),
  add("ann", "work", "Other place", { expectedEndpoint: "https://elsewhere.example/mcp" }),
  add("ann", "work", "Other way", { expectedTransport: "sse" }),
  add("ann", "ruled", "Ruled"),
  add("ann", "ruled", "echo"),
  add("ann", "placed", "Placed"),
  add("ann", "long", "A rather long name of an account that is cut to be shorter"),
  add("ann", "long", "x"),
  add("ann", "events", "Events"),
  add("ann", "signed in", "Signed in"),
  add("ann", "off", "Off"),
  add("ann", "local", "Local"),
  add("ann", "shared", "Shared"),
  add("ann", "elsewhere", "Elsewhere"),
  add("ann", "elsewhere", "Elsewhere", {}, { headers: within("second") }),
  add("ann", "bobs", "Bobs"),
  add("ann", "nothing", "Nothing"),
  add("ann", "linear-account", "Nested"),
  add("bob", "work", "Mine"),
  add("bob", "bobs", "Mine"),

  // By an address.
  connect("ann", "New", "open"),
  connect("ann", "New again", "open"),
  connect("ann", "Of the organization", "open-again-shared"),
  connect("bob", "Of the organization", "open-again-shared"),
  connect("bob", "Of the organization", "usual-again-shared"),
  connect("ann", "Off", "open-again-off"),
  connect("ann", "Signed in", "usual-again-in"),
  connect("ann", "Usual", "usual"),
  complete("ann", "Usual"),
  connect("ann", "Usual", "usual"),
  connect("ann", "For a bot", "usual-again-bot", (world) => ({
    ...{ botId: home.part(world, "plain"), client: "desktop", capturesLoopback: true },
  })),
  complete("ann", "For a bot"),
  connect("ann", "For a bot at once", "open-again-bot", (world) => ({
    botId: home.part(world, "plain"),
  })),
  connect("ann", "For bobs bot", "open-again-bot", (world) => ({ botId: world.id("bobs-bot") })),
  connect("ann", "For no bot", "open-again-bot", (world) => ({ botId: world.id("no-bot") })),
  connect("ann", "Closed", "closed"),
  connect("ann", "Closed", "closed", { offerSetup: true }),
  connect("ann", "Closed", "closed", { offerSetup: false }),
  connect("ann", "Keyed", "keyed"),
  connect("ann", "Keyed", "keyed", { offerSetup: true }),
  connect("ann", "Down", "down"),
  connect("ann", "Pageless", "pageless", { offerSetup: true }),
  connect("ann", "Private", "https://10.0.0.1/mcp"),
  connect("ann", "Plain", "http://tools.example/mcp"),
  connect("ann", "  Spaced  ", "open-again-spaced"),
  connect("ann", "Returns", "usual-again-returns", {
    redirectUri: "https://app.example/elsewhere",
  }),
  connect("ann", "No card", "open", chosen("work")),
  connect("ann", "Paused", "open", {}, { headers: within("paused") }),

  // From a card.
  connect("ann", "Deepwiki", DEEPWIKI, card("deepwiki", "deepwiki")),
  connect("ann", "Deepwiki", DEEPWIKI, card("deepwiki", "deepwiki"), { name: "again" }),
  connect("ann", "Deepwiki", DEEPWIKI, card("deepwiki again", "DeepWiki"), {
    name: "that is there",
  }),
  connect("ann", "Deepwiki", DEEPWIKI, card("deepwiki again", "linear"), { name: "of another" }),
  connect("ann", "Deepwiki", DEEPWIKI, card("done", "deepwiki"), { name: "that is done" }),
  connect("ann", "Deepwiki", DEEPWIKI, card("of bob", "deepwiki"), { name: "of bobs" }),
  connect("ann", "Deepwiki", DEEPWIKI, card("plain", "deepwiki"), { name: "of none" }),
  connect("bob", "Deepwiki", DEEPWIKI, card("deepwiki again", "deepwiki"), { name: "of ann's" }),
  connect("ann", "Notion", NOTION, card("notion", "notion")),
  complete("ann", "Notion"),
  complete("ann", "Notion", { name: "again" }),
  connect("ann", "Exa", EXA, card("exa", "exa")),
  connect("ann", "Exa", LINEAR, card("exa", "exa"), { name: "at another place" }),
  connect("ann", "Sentry", SENTRY, card("sentry", "sentry")),
  connect("ann", "Sentry", SENTRY, card("sentry", "sentry", { offerSetup: true }), {
    name: "setup",
  }),
  connect("ann", "Linear", LINEAR, card("linear", "linear"), { kept: "Linear" }),
  connect("ann", "Linear", LINEAR, card("linear again", "linear"), { kept: "Linear again" }),
  complete("ann", "Linear again"),
  complete("ann", "Linear"),

  // With a choice of accounts.
  connect("ann", "Linear", LINEAR, card("accounts", "linear"), { name: "none chosen" }),
  connect("ann", "Linear", LINEAR, card("chosen", "linear", chosen("linear-account")), {
    ...{ name: "chosen", kept: "chosen" },
  }),
  complete("ann", "chosen"),
  connect("ann", "Linear", LINEAR, card("accounts", "linear", chosen("work")), { name: "wrong" }),
  connect("ann", "Linear", LINEAR, card("accounts", "linear", chosen("nothing")), { name: "gone" }),
  connect(
    ...["ann", "Linear", LINEAR],
    card("added", "linear", chosen("linear-server", { addName: "Home" })),
    { name: "added", kept: "added" },
  ),
  complete("ann", "added"),
  ...["added again", "added again", "counted", "counted on"].map((name) =>
    connect(
      ...["ann", "Linear", LINEAR],
      card(name, "linear", chosen("linear-server", { addName: null })),
      { name: `the next ${name}`, kept: "counted" },
    ),
  ),
  complete("ann", "counted"),
  connect(
    ...["ann", "Linear", LINEAR],
    card("accounts", "linear", chosen("linear-server", { addName: "Home" })),
    { name: "taken" },
  ),
  connect(
    ...["ann", "Linear", LINEAR],
    card("to edit", "linear", chosen("linear-account", { editClient: true })),
    { name: "to edit" },
  ),
  connect(
    ...["ann", "Notion", NOTION],
    card("accounts of another", "notion", chosen("linear-server", { addName: "x" })),
    { name: "of another app" },
  ),
  add("ann", "linear-server", "From card", its("with client")),
  add("ann", "linear-server", "From card", its("with client", 0)),
  add("ann", "linear-server", "From another", its("deepwiki")),
  add("bob", "linear-server", "From ann's", its("with client")),
  add("ann", "linear-server", "From a card", (world) => ({
    ...typed({ clientSecret: "s", authorizationServer: "https://mcp-linear-app.auth.example" }),
    ...its("with form")(world),
  })),
  // The client of a card's app.
  call(
    "mcp/servers/update",
    "ann",
    (world) => {
      const { id, slug, name } = world.saved.Sentry;
      return {
        id,
        config: {
          ...{ slug, name, transport: "streamable_http", endpoint: SENTRY },
          ...typed({ clientSecret: "s" }),
        },
        ...card("sentry", "sentry")(world),
      };
    },
    { name: "a card's client" },
  ),
  connect("ann", "Sentry", SENTRY, card("sentry", "sentry"), { name: "with its client" }),
  complete("ann", "Sentry"),

  // What is allowed.
  connect("ann", "Limited", "open-again-limited", {}, { before: restricted(["mcp", "work"]) }),
  connect("ann", "Limited", "open-again-work", {}, { name: "allowed" }),
  add("ann", "work", "Limited"),
  connect("ann", "Mine", "open-again-mine", {}, { before: allows(false, true, true) }),
  connect("ann", "Theirs", "open-again-shared", {}, { before: policy(), name: "the shared one" }),
  add("ann", "work", "Not mine"),
  connect(
    "ann",
    "Mine",
    "open-again-mine",
    {},
    { before: allows(true, true, true), name: "again" },
  ),
  { call: "mcp/servers/list", as: "ann", name: "list at the end", before: open },
];

export const tables = [
  ...["mcp_oauth_sessions", "bot_mcp_servers", "secrets", "space_policies", "audit_events"],
  ...["security_events", "mcp_servers", "mcp_server_spaces", ...shared.tables],
];
export const queries = {
  ...shared.queries,
  ...Object.fromEntries(
    [
      ["user_action_approval_rules", "userId"],
      ["action_approval_rules", "spaceId"],
    ].map(([table, owner]) => [
      table,
      `SELECT to_jsonb(rule) - 'id' AS row FROM "${table}" AS rule WHERE rule."${owner}" LIKE $1`,
    ]),
  ),
};
export const requests = (world) => [...shared.requests(world), ...seen(world)];
