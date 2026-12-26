// What follows once someone connected an app from its card in a chat.
import { text } from "../../blocks.mjs";
import * as shared from "../../chats.mjs";
import { ago } from "../../world.mjs";

const { bot, chats, run, said } = shared;
const json = (value) => JSON.stringify(value);
const app = (provider, extra) => ({
  ...{ kind: "app_connect", connectorId: "mcp_preset", provider, name: provider },
  ...{ description: "", logo: null, status: "pending", ...extra },
});
const docs = app("context7");
const HI = said("ann", text("Hi"));
const plain = (blocks) => bot(blocks, { botId: null });
/** A card of a run that `ann`'s message started. */
const carded = (blocks, more = {}, columns = {}) => ({
  messages: [HI, bot(blocks, { run: "run", ...columns })],
  runs: { run: run("completed", { source: 0, ...more }) },
});
const shares = (id, extra) => (world) => ({
  organizationConnectionId: world.id(id),
  connectorId: "composio",
  ...extra,
});

const ALL = {
  opening: { messages: [plain(text("Hello")), plain([docs, app("deepwiki"), app("exa")])] },
  running: carded(docs, { status: "running" }),
  completed: carded([text("Connect it"), docs, "lost", { kind: "later", x: 1 }]),
  secret: { ...carded(docs), sealed: ["messages", "runs"] },
  failed: carded(docs, { status: "failed" }),
  cancelled: carded(docs, { status: "cancelled" }),
  routine: carded(docs, { trigger: "routine" }),
  follows: carded(docs, { trigger: "follow_up", source: undefined }),
  "of bob": carded(docs, { person: "bob" }),
  "from bob": {
    messages: [said("bob", text("Hi")), bot(docs, { run: "run" })],
    runs: { run: run("completed", { source: 0 }) },
  },
  runless: { messages: [HI, bot(docs)] },
  authorless: carded(docs, {}, { botId: null }),
  done: carded(app("context7", { status: "connected" })),
  "of account": carded([
    app("context7", { accountParentId: "a" }),
    app("context7", { accountServerId: "a" }),
  ]),
  other: carded([app("deepwiki"), app("CONTEXT7"), app("context7", { connectorId: "composio" })]),
  twice: carded([docs, app("deepwiki")]),
  many: {
    messages: [
      HI,
      bot(docs, { run: "one" }),
      bot(docs, { run: "two" }),
      plain(docs),
      ...Array.from({ length: 320 }, () => bot(text("More"))),
      bot(docs, { run: "one" }),
      bot(docs, { run: "two" }),
    ].map((message, at) => (at === 120 ? bot(docs, { run: "two" }) : message)),
    runs: { one: run("completed", { source: 0 }), two: run("completed") },
  },
  private: { ...carded(docs), owner: { conversationMode: "private" }, member: "bob" },
  hidden: { ...carded(docs), owner: { access: "selected" } },
  archived: { ...carded(docs), owner: { archivedAt: ago(1) } },
  checked: { messages: [plain(docs)] },
  shared: (_, world) =>
    carded([
      app("Gmail", shares("shared")(world)),
      app("google mail", { ...shares("shared")(world), connectorId: undefined }),
      app("gmail", { connectorId: "composio" }),
      app("gmail", { ...shares("shared")(world), organizationConnectionId: "other" }),
      app("slack", shares("shared")(world)),
    ]),
  beside: { messages: [HI] },
  group: {
    group: ["running", "completed", "archived"],
    messages: [
      HI,
      bot(docs, { run: "one" }),
      bot(docs, { run: "two", of: "completed" }),
      bot(docs, { run: "three", of: "archived" }),
      bot(docs, { of: "beside" }),
      bot(docs, { of: "completed" }),
    ],
    runs: {
      one: run("completed", { source: 0 }),
      two: run("completed", { source: 0, of: "completed" }),
      three: run("completed", { source: 0, of: "archived" }),
    },
  },
  "group of others": { group: ["beside"], messages: [HI] },
  "group unconfirmed": {
    group: ["running", "completed"],
    messages: [
      HI,
      bot(docs, { run: "one" }),
      bot(docs, { run: "two", of: "completed" }),
      bot(docs),
    ],
    runs: {
      one: run("completed", { source: 0 }),
      two: run("completed", { source: 0, of: "completed" }),
    },
  },
};
const home = chats({ space: "home", owner: "ann", all: ALL });

const server = (world, extra) =>
  world.insert("mcp_servers", {
    id: world.id("server"),
    ...{ slug: "docs", name: "Docs", transport: "http", updatedAt: ago(1) },
    ...{ spaceId: world.id("home"), userId: world.id("ann") },
    endpoint: "https://mcp.context7.com/mcp",
    ...extra,
  });
const install = (world, extra) =>
  world.insert("capability_installs", {
    id: world.id("install"),
    ...{ kind: "mcp", name: "Docs", source: "https://mcp.context7.com/mcp" },
    ...{ spaceId: world.id("home"), userId: world.id("ann"), ...extra },
  });
const SHARED = (world) => ({ spaceId: null, userId: null, organizationId: world.id("org") });
const connection = (world, name, extra) =>
  world.insert("connections", {
    id: world.id(name),
    ...{ connectorId: "composio", provider: "GMAIL", displayName: name, status: "connected" },
    ...{ updatedAt: ago(1), ...SHARED(world), ...extra },
  });

export async function seed(world) {
  const sealed = await home.seed(world);
  await server(world);
  await world.insert("secrets", {
    ...{ id: world.id("secret"), kind: "mcp", ciphertext: "x" },
    ...{ userId: world.id("ann"), spaceId: world.id("home") },
  });
  await connection(world, "shared");
  await connection(world, "asking", { status: "pending" });
  await connection(world, "own", {
    ...{ organizationId: null, spaceId: world.id("home"), userId: world.id("ann") },
  });
  await world.seal(sealed);
}

const connected = (name, at, input = {}, extra = {}) =>
  home.step(
    "onboarding/appConnected",
    name,
    (world) => ({
      botId: home.part(world, name),
      ...{ connectorId: "mcp_preset", provider: "context7" },
      ...(at !== undefined && { messageId: home.part(world, name, at) }),
      ...(typeof input === "function" ? input(world) : input),
    }),
    { name: `${at} ${json(typeof input === "function" ? {} : input)}`, ...extra },
  );
/** In a group's chat, or one named `chat`, for the bot of another chat. */
const within = (chat, of, at, extra = {}, more = {}) => ({
  call: "onboarding/appConnected",
  name: `appConnected in ${chat} for ${of} ${at} ${json(more)}`,
  as: "ann",
  input: (world) => ({
    ...{ botId: home.part(world, of), threadId: home.part(world, chat, "chat") },
    ...{ connectorId: "mcp_preset", provider: "context7", ...more },
    ...(at !== undefined && { messageId: home.part(world, chat, at) }),
  }),
  ...extra,
});

/** The card of `checked` after these servers and installs are all there are. */
const checks = (name, provider, rows, extra = {}) =>
  connected(
    "checked",
    undefined,
    { provider },
    {
      name,
      ...extra,
      before: async (world) => {
        const { query } = world.owner;
        const own = (table) =>
          query.call(world.owner, `DELETE FROM "${table}" WHERE "id" LIKE $1`, [`${world.tag}%`]);
        await own("mcp_servers");
        await own("capability_installs");
        const known = extra.id ?? provider.toLowerCase();
        await query.call(
          world.owner,
          `UPDATE "messages" SET "blocks" = $2, "searchTokens" = '{}' WHERE "id" = $1`,
          [home.part(world, "checked", 0), json([app(known)])],
        );
        for (const [table, columns] of rows(world))
          await (table === "server" ? server : install)(world, columns);
      },
    },
  );
const policy = (columns) => async (world) => {
  await world.owner.query(`DELETE FROM "space_policies" WHERE "spaceId" = $1`, [world.id("home")]);
  if (columns)
    await world.insert("space_policies", {
      ...{ spaceId: world.id("home"), updatedAt: ago(1), ...columns(world) },
    });
};
const allows = (columns) => (world) =>
  world.owner.query(
    `UPDATE "organization" SET "allowPersonalMcp" = $2, "allowPersonalPlugins" = $3, "allowCustomApis" = $4 WHERE "id" = $1`,
    [world.id("org"), ...columns],
  );
const and = (step, first) => ({
  ...step,
  before: async (world) => {
    await first(world);
    await step.before?.(world);
  },
});
const one = (table, columns) => (world) => [
  [table, typeof columns === "function" ? columns(world) : columns],
];
const held = (columns) => (world) => ({ ...columns, secretId: world.id("secret") });
const EXECUTOR = "https://mcp.executor.sh/mcp";
const LINEAR = "https://mcp.linear.app/mcp";
const restricted = (...keys) =>
  policy((world) => ({
    restrictTools: true,
    allowedTools: keys.map(([kind, id]) => `${kind}:${world.id(id)}`),
  }));

export const steps = [
  connected("opening", 1),
  connected("opening", 1, { provider: "exa" }),
  connected("opening", 1),
  ...["running", "completed", "secret", "failed", "cancelled", "routine", "follows"].map((name) =>
    connected(name, 1),
  ),
  ...["of bob", "from bob", "runless", "authorless", "done", "of account"].map((name) =>
    connected(name, 1),
  ),
  connected("other", 1, { provider: "Context7" }),
  connected("twice", 1),
  and(connected("twice", 1, { provider: "deepwiki" }), (world) =>
    world.owner.query(`UPDATE "mcp_servers" SET "endpoint" = $2 WHERE "id" = $1`, [
      world.id("server"),
      "https://mcp.deepwiki.com/mcp",
    ]),
  ),
  and(connected("many", 324, {}, { name: "the last" }), (world) =>
    world.owner.query(`UPDATE "mcp_servers" SET "endpoint" = $2 WHERE "id" = $1`, [
      world.id("server"),
      "https://MCP.context7.com:443/mcp",
    ]),
  ),
  connected("many", 120, {}, { name: "one between" }),
  connected("private", 1),
  connected("private", 1, {}, { as: "bob" }),
  connected("hidden", 1, {}, { as: "bob" }),
  connected("archived", 1),
  connected("beside", 0),
  connected("beside", undefined, { messageId: "missing" }),
  connected("completed", 1, { provider: "nothing" }),
  connected("completed", 1, { connectorId: "nothing" }),
  connected("completed", 1, { connectorId: "" }),
  connected("completed", 1, { connectorId: "composio", provider: "gmail" }),
  connected("completed", 1, { connectorId: undefined, provider: "gmail" }),

  within("beside", "beside", 0),
  within("group", "beside", 1),
  within("group of others", "running", 0),
  within("completed", "running", 1),
  within("private", "running", 1),
  within("group", "running", 5, { name: "a card without a run" }),
  within("group unconfirmed", "running", 3),
  within("group unconfirmed", "completed", undefined),
  within("group", "running", 1),
  within("group", "completed", 5),
  {
    ...within("group", "running", 1, {}, { threadId: "missing" }),
    name: "a missing chat",
  },

  ...["asking", "own", "missing"].map((id) =>
    connected("shared", 1, (world) => ({ ...shares(id)(world), provider: "gmail" }), { name: id }),
  ),
  connected("shared", 1, (world) => ({ ...shares("shared")(world), provider: "slack" }), {
    name: "another app",
  }),
  connected(
    "shared",
    1,
    (world) => ({ ...shares("shared")(world), connectorId: "pipedream", provider: "gmail" }),
    { name: "another provider" },
  ),
  connected("shared", 1, (world) => ({ ...shares("shared")(world), provider: "gmail" }), {
    name: "shared",
  }),

  checks("nothing", "context7", () => []),
  checks("an address", "context7", one("server", {})),
  checks("a server that is off", "context7", one("server", { enabled: false })),
  checks("another address", "context7", one("server", { endpoint: "https://a.example/mcp" })),
  checks("an address nobody can read", "context7", one("server", { endpoint: "not one" })),
  checks("a name only", "context7", one("server", { name: "context7", endpoint: null })),
  checks(
    "of bob",
    "context7",
    one("server", (world) => ({ userId: world.id("bob") })),
  ),
  checks("of the organization", "context7", one("server", SHARED)),
  checks(
    "of the organization elsewhere",
    "context7",
    one("server", (world) => ({ ...SHARED(world), organizationWide: false })),
  ),
  checks("an install", "context7", one("install", {})),
  checks("an install of the organization", "context7", one("install", SHARED)),
  checks("an install of another kind", "context7", one("install", { kind: "api" })),
  checks("no credential", "linear", one("server", { endpoint: LINEAR })),
  checks("a credential", "linear", one("server", held({ endpoint: LINEAR }))),
  checks("a credential of an install", "linear", one("install", { source: LINEAR, secretId: "s" })),
  checks("an empty credential", "linear", one("install", { source: LINEAR, secretId: "" })),
  checks("the usual address", "Executor", one("server", held({ endpoint: EXECUTOR }))),
  checks("its name", "executor", one("server", held({ name: "Exe cutor!" }))),
  checks("its slug", "t3code", one("server", held({ slug: "t3-code" }))),
  checks("its long name", "t3code", one("server", held({ name: "T3 Code" }))),
  checks("its preset", "t3code", one("install", { secretId: "s", config: { preset: " T3CODE " } })),
  checks(
    "a preset that is no text",
    "t3code",
    one("install", { secretId: "s", config: { preset: 1 } }),
  ),
  checks("a list as preset", "t3code", one("install", { secretId: "s", config: "[]" })),
  checks("without its credential", "t3code", one("server", { name: "T3 Code" })),
  ...[
    [[], "nothing allowed"],
    [[["mcp", "server"]], "the server allowed"],
    [[["capability", "install"]], "the install allowed"],
  ].flatMap(([keys, name]) => [
    and(checks(`${name}, a server`, "context7", one("server", {})), restricted(...keys)),
    checks(`${name}, an install`, "context7", one("install", {})),
    checks(`${name}, a server of an install`, "context7", (world) => [
      ["install", { source: "https://a.example" }],
      ["server", { installId: world.id("install") }],
    ]),
  ]),
  ...[
    [false, true, true],
    [true, false, true],
    [false, false, false],
    [true, true, false],
  ].flatMap((columns) => {
    const name = `allowed ${columns}`;
    const first = async (world) => {
      await policy()(world);
      await allows(columns)(world);
    };
    return [
      and(checks(`${name}, a server`, "context7", one("server", {})), first),
      checks(`${name}, of the organization`, "context7", one("server", SHARED)),
      checks(`${name}, an install`, "context7", one("install", {})),
      checks(`${name}, an install of the organization`, "context7", one("install", SHARED)),
      checks(`${name}, a server of an install`, "context7", (world) => [
        ["install", { source: "https://a.example" }],
        ["server", { installId: world.id("install") }],
      ]),
    ];
  }),
];
export const { tables, queries, requests } = shared;
