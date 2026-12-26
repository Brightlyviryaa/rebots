// Bots made of the agents of other assistants and of exported bots: what a preview offers, what
// is kept of a choice, and what is still to be set up.
import { AGENTS, file, GROK_BOT, grok, NOTHING, rakazo, skill } from "../../agents.mjs";
import { secret, server } from "../../integrations.mjs";
import { ago } from "../../world.mjs";
import { choice, connect } from "../models/models.mjs";

const MODEL = ["openai", "sk-0", { model: "gpt-5.2" }];
const { RANDOM_AGENTS = "" } = process.env;
/** So many random agents besides, for a member who has something of the same names: `300`, or
 * `300:hermes` for one kind. */
const [count, kind] = RANDOM_AGENTS.split(":");
const { KINDS, pick } = count
  ? await import(new URL("../../../../imports/parity/made.mjs", import.meta.url).href)
  : {};
const RANDOM = Array.from({ length: Number(count) }, (_, index) => {
  const { files, siblings = [] } = (KINDS[kind] ?? pick(Object.values(KINDS)))();
  return {
    name: `random ${index}`,
    files: files.map(([path, content]) => file(path, content)),
    skillFiles: Object.fromEntries(siblings),
  };
});

const PLACES = {
  work: ["firm", {}],
  // Someone who has everything already that the agents bring.
  full: ["firm", {}],
  locked: ["firm", { membersCreateBots: false }],
  limited: ["firm", { restrictTools: true, allowedTools: [] }],
  strict: ["strict", {}],
};
const PEOPLE = {
  maker: { timezone: "America/New_York" },
  keyless: { timezone: "Nowhere/None" },
  other: { timezone: null },
};

export async function seed(world) {
  for (const [person, extra] of Object.entries(PEOPLE)) await world.person(person, extra);
  const everyone = Object.fromEntries(Object.keys(PEOPLE).map((person) => [person, "member"]));
  await world.organization("firm", everyone);
  await world.organization("strict", everyone);
  await world.owner.query(`UPDATE "organization" SET "allowPersonalMcp" = false WHERE "id" = $1`, [
    world.id("strict"),
  ]);
  for (const [space, [organization, policy]] of Object.entries(PLACES)) {
    const extra = { isDefault: space === "work" || space === "strict" };
    await world.space(space, organization, Object.keys(PEOPLE), extra);
    if (Object.keys(policy).length)
      await world.insert("space_policies", {
        ...{ spaceId: world.id(space), updatedAt: ago(1) },
        ...policy,
      });
  }
  for (const person of Object.keys(PEOPLE)) {
    await world.session(person, person, "firm");
    await world.session(`${person}-strict`, person, "strict");
  }
  await connect(world, "maker", MODEL, 0);
  await choice(world, "maker", { provider: "openai", modelId: "gpt-5.2", credentialId: 0 });

  const own = { spaceId: world.id("full"), userId: world.id("maker") };
  for (const name of ["Deploy", "tidy", "PLAIN", "keep"])
    await world.insert("agent_skills", {
      ...{ id: world.id(`skill-${name}`), name, description: "Has it", updatedAt: ago(1) },
      ...{ content: skill(name, "Has it", "Do."), source: "user", ...own },
    });
  for (const [name, more] of [
    ["MEMORY.md", {}],
    ["user.md", {}],
    ["memory/2026-01-02.md", {}],
    ["USER.md", { userId: world.id("other") }],
  ])
    await world.insert("memory_documents", {
      ...{ id: world.id(`note-${name}-${more.userId ? "other" : "own"}`), scope: "user" },
      ...{ path: name, content: "Kept", revision: 1, updatedAt: ago(1), ...own, ...more },
    });
  for (const slug of ["files", "linear", "vendor", "vendor-2"]) {
    const named = { name: slug, slug, endpoint: "https://kept.example/mcp" };
    await server(world, `kept-${slug}`, {
      spaceId: world.id("full"),
      userId: world.id("maker"),
      ...named,
    });
  }
  await world.bot("mate", "maker", "work");
  await world.thread("chat-mate", "mate", own);
  await world.owner.query(`UPDATE "threads" SET "spaceId" = $1 WHERE "id" = $2`, [
    world.id("work"),
    world.id("chat-mate"),
  ]);
  await world.bot("rest", "maker", "work", { archivedAt: ago(1) });
}

const inside = (space) => ({ headers: (world) => ({ "x-rakazo-space-id": world.id(space) }) });
/** A color is drawn where none is asked for. */
const drawn = /(?<="color":")#[0-9A-F]{6}(?=")/g;
const asks = (call, as, name, input, extra = {}, space = "work") => ({
  ...{ call: `bots/${call}`, name: `${call} ${as} in ${space} ${name}`, as, input },
  ...{ ...inside(space), drawn, ...extra },
});
const preview = (as, name, files, extra = {}, space) =>
  asks(
    "importPreview",
    as,
    name,
    { files, ...extra },
    {
      save: (world, plan) => {
        world.saved[`plan ${as} ${space ?? "work"} ${name}`] = plan;
      },
    },
    space,
  );
const NONE = { instructions: [], memory: [], skills: [] };
const canBe = (item) => item.status?.kind !== "unsupported";
/** Everything of a plan that can be chosen, if there is one. */
const all = (plan) => (plan.instructions ? everything(plan) : NONE);
const everything = (plan) => ({
  instructions: plan.instructions.map((item) => item.id),
  memory: plan.memory.map((item, index) => ({
    ...{ id: item.id, destination: index % 2 ? "space" : "bot" },
  })),
  skills: plan.skills.filter(canBe).map((item) => item.id),
  model: plan.model?.status === "ready",
  mcpServers: plan.mcpServers.filter(canBe).map((item) => item.id),
  routines: plan.routines.filter(canBe).map((item) => item.id),
  leftovers: plan.leftovers.map((item) => item.id),
});
/** Makes a bot of what the preview before it offered. */
const create = (as, name, files, { pick = all, space, step = {}, title, ...more } = {}) =>
  asks(
    "importCreate",
    as,
    title ?? name,
    (world) => ({
      ...{ files, name: "Imported", ...more },
      selection: pick(world.saved[`plan ${as} ${space ?? "work"} ${name}`]),
    }),
    {
      ...step,
      save: (world, bot) => {
        world.saved[`bot ${title ?? name}`] ??= bot.id;
      },
    },
    space,
  );
const only = (chosen) => () => ({ ...NONE, ...chosen });

const everywhere = Object.entries(AGENTS).flatMap(([name, files]) => [
  preview("maker", name, files),
  create("maker", name, files, { importKey: `whole ${name}`, description: " All of it " }),
  create("maker", name, files, {
    ...{ title: `${name} again`, importKey: `whole ${name}`, description: "All of it" },
  }),
  create("maker", name, files, { title: `${name} differently`, importKey: `whole ${name}` }),
  preview("maker", name, files, {}, "full"),
  create("maker", name, files, { title: `${name} in full`, space: "full" }),
  preview("keyless", name, files),
  create("keyless", name, files, { title: `${name} without a key` }),
  preview("other", name, files, { includeSecrets: true }, "limited"),
  create("other", name, files, { title: `${name} where tools are limited`, space: "limited" }),
]);
const strict = Object.entries(AGENTS).flatMap(([name, files]) =>
  ["maker-strict"].flatMap((as) => [
    preview(as, name, files, {}, "strict"),
    create(as, name, files, { title: `${name} where servers are not allowed`, space: "strict" }),
  ]),
);

const LONG = [
  file("SOUL.md", `# Tone\n\n${"a".repeat(12_000)}`),
  file("AGENTS.md", `# Work\n\n${"b".repeat(12_000)}`),
];
/** Fits only while no skill in it gets a longer name. */
const TIGHT = [
  file("SOUL.md", `@tidy ${"c".repeat(19_990)}`),
  file("skills/tidy/SKILL.md", skill("tidy", "Tidies", "Tidy.")),
];
const selections = [
  preview("maker", "long", LONG),
  create("maker", "long", LONG),
  create("maker", "long", LONG, {
    ...{ title: "one of long", pick: only({ instructions: ["instructions:SOUL.md"] }) },
  }),
  preview("maker", "tight", TIGHT, {}, "full"),
  create("maker", "tight", TIGHT, { space: "full" }),
  ...[
    { instructions: ["instructions:NO.md"] },
    { instructions: ["instructions:SOUL.md", "instructions:SOUL.md"] },
    { memory: [{ id: "memory:no", destination: "bot" }] },
    { skills: ["skills:no"] },
    { mcpServers: ["no"] },
    { routines: ["no"] },
    { leftovers: ["no"] },
    { model: true },
    {},
  ].map((chosen) =>
    create("maker", "long", LONG, {
      ...{ title: `chosen ${JSON.stringify(chosen)}`, pick: only(chosen) },
    }),
  ),
  create("maker", "openclaw", AGENTS.openclaw, {
    title: "every server",
    pick: (plan) => ({ ...all(plan), mcpServers: plan.mcpServers.map((item) => item.id) }),
  }),
  create("maker", "openclaw", AGENTS.openclaw, {
    title: "every routine",
    pick: (plan) => ({ ...all(plan), routines: plan.routines.map((item) => item.id) }),
  }),
  create("keyless", "openclaw", AGENTS.openclaw, {
    title: "a model without a key",
    pick: (plan) => ({ ...all(plan), model: true }),
  }),
  create("maker", "openclaw", AGENTS.openclaw, {
    title: "a look",
    ...{ color: "#123456", avatarSet: "matte", computerMode: "dedicated" },
  }),
  create("maker", "rakazo bot", AGENTS["rakazo bot"], { title: "another look", color: "#654321" }),
  create("maker", "rakazo bot", AGENTS["rakazo bot"], { title: "a team's", computerMode: "team" }),
];

const refusals = [
  preview("maker", "nothing", NOTHING),
  asks("importCreate", "maker", "nothing", { files: NOTHING, name: "x", selection: NONE }),
  asks("importPreview", "maker", "twice", { files: [NOTHING[0], NOTHING[0]] }),
  asks("importPreview", "maker", "elsewhere", { files: [file("../SOUL.md", "x")] }),
  asks("importPreview", "maker", "no files", { files: [] }),
  asks("importPreview", "maker", "too large", { files: [file("SOUL.md", "x".repeat(100_001))] }),
  asks("importPreview", "maker", "all too large", {
    files: Array.from({ length: 41 }, (_, index) => file(`memory/${index}.md`, "x".repeat(99_999))),
  }),
  ...[
    { name: " " },
    { name: "x".repeat(81) },
    { importKey: "short" },
    { importKey: "template:abc" },
  ]
    .map((wrong) => ({ files: AGENTS.hermes, name: "x", selection: NONE, ...wrong }))
    .map((input, index) => asks("importCreate", "maker", `wrong ${index}`, input)),
  ...["locked", "limited", "missing"].map((space) =>
    asks(
      "importCreate",
      "maker",
      "a server",
      {
        ...{ files: AGENTS.openclaw, name: "x" },
        selection: { ...NONE, mcpServers: ["mcp:files"] },
      },
      {},
      space,
    ),
  ),
  asks(
    "importCreate",
    "maker",
    "without a server",
    { files: AGENTS.hermes, name: "x", selection: NONE },
    {},
    "locked",
  ),
  // The bot of a key is gone, and so is what the key was used for.
  asks(
    "importCreate",
    "maker",
    "whose bot rests",
    (world) => ({
      ...{ files: AGENTS.hermes, name: "x", selection: NONE, importKey: world.id("resting") },
    }),
    {
      before: (world) =>
        world.insert("agent_imports", {
          ...{ id: world.id("resting"), importKey: world.id("resting"), source: "hermes" },
          ...{ spaceId: world.id("work"), userId: world.id("maker"), botId: world.id("rest") },
          created: { mcpServers: [] },
        }),
    },
  ),
  // Keys and files of a workspace are still the other API's.
  asks(
    "importCreate",
    "maker",
    "a key",
    {
      ...{ files: AGENTS.hermes, name: "x", includeSecrets: true },
      selection: { ...NONE, apiKeys: ["key:no", "key:no"] },
    },
    { native: false },
  ),
];

const one = (key, files) => ({ importKey: `many ${key}`, files });
const MANY = {
  each: [
    one("first", grok([GROK_BOT])),
    one("second", grok([{ ...GROK_BOT, name: "Other" }])),
    one("nameless", rakazo({ name: " ", instructions: "x" })),
    one("nothing", NOTHING),
    one("long", LONG),
    one("described", rakazo({ description: ` ${"d".repeat(5_000)}`, instructions: "x" })),
    one("openclaw", AGENTS.openclaw),
    one("hermes", AGENTS.hermes),
  ],
  // Nothing may ask the server of one, which ends the whole import.
  "one at a private address": [
    one("before", AGENTS.document),
    one(
      "private",
      grok([{ ...GROK_BOT, mcp_servers: [{ name: "Near", url: "https://10.0.0.1/mcp" }] }]),
    ),
    one("after", AGENTS.document),
  ],
  again: [
    one("first", grok([GROK_BOT])),
    one("second", grok([{ ...GROK_BOT, name: "Changed" }])),
    one("new", AGENTS["rakazo bot"]),
  ],
};
const many = (as, name, space) => asks("importMany", as, name, { agents: MANY[name] }, {}, space);
const several = [
  many("maker", "each"),
  many("maker", "one at a private address"),
  many("maker", "again"),
  many("keyless", "each"),
  many("maker", "each", "locked"),
  many("other", "each", "limited"),
  asks("importMany", "maker", "none", { agents: [] }),
  asks(
    "importMany",
    "maker",
    "files of a workspace",
    { agents: [{ ...one("files", grok([GROK_BOT])), workspaceFiles: ["no"] }] },
    { native: false },
  ),
];

const group = (name, ...bots) => ({ name, bots });
const groups = (as, name, asked, space) =>
  asks(
    "importGroups",
    as,
    name,
    (world) => ({
      groups: asked.map((one) => ({
        name: one.name,
        botIds: one.bots.map((bot) => world.saved[`bot ${bot}`] ?? world.id(bot)),
      })),
    }),
    {},
    space,
  );
const TWO = ["openclaw", "hermes"];
const together = [
  groups("maker", "each kind", [
    group("Pair", ...TWO),
    group(" pair ", ...TWO.toReversed()),
    group("Pair", ...TWO, "document"),
    group("One", "hermes", "hermes"),
    group("Many", ...Array.from({ length: 11 }, (_, index) => `none-${index}`)),
    group("!!!", ...TWO),
  ]),
  groups("maker", "again", [group("PAIR", ...TWO), group("With a mate", "mate", "document")]),
  groups("maker", "a missing one", [group("Fine", ...TWO, "mate"), group("Gone", "none", "mate")]),
  groups("maker", "one that rests", [group("Gone", "rest", "mate")]),
  groups("other", "of others", [group("Others", ...TWO)]),
  groups("maker", "no name", [group(" ", ...TWO)]),
  groups("maker", "none", []),
];

const recorded = (world, name) =>
  world.owner.query(
    `SELECT "created", ARRAY(SELECT "id" FROM "routines" WHERE "botId" = import."botId" ORDER BY "createdAt", "name") AS routines
     FROM "agent_imports" AS import WHERE "botId" = $1`,
    [world.saved[`bot ${name}`]],
  );
/** What the checklist of a bot's import names. */
const setup = (as, name, { before, extra = {}, title = "" } = {}) => {
  const given = {};
  return asks(
    "importSetupState",
    as,
    `${name} ${title}`,
    (world) => ({
      botId: world.saved[`bot ${name}`],
      providers: ["openai", "OpenAI", "anthropic", "claude", "nobody"],
      serverIds: [],
      routineIds: [],
      ...given[world.tag],
      ...extra,
    }),
    {
      before: async (world) => {
        await before?.(world);
        const { rows } = await recorded(world, name);
        const ids = rows[0]?.created?.mcpServers?.map((server) => server.id) ?? [];
        given[world.tag] = {
          serverIds: [...ids, ids[0] ?? "none", "none"],
          routineIds: [...(rows[0]?.routines ?? []), "none"],
        };
      },
    },
  );
};
const change =
  (sql, ...names) =>
  (world) =>
    world.owner.query(
      sql,
      names.map((name) => world.saved[name] ?? name),
    );
/** The bot may use every server of its import. */
const allowed = change(
  `INSERT INTO "bot_mcp_servers" ("id", "spaceId", "userId", "botId", "serverId", "updatedAt")
   SELECT import."botId" || '-' || (server->>'id'), "spaceId", "userId", "botId", server->>'id', now()
   FROM "agent_imports" AS import, jsonb_array_elements("created"->'mcpServers') AS server
   WHERE "botId" = $1`,
  "bot openclaw",
);
/** Stores what the servers of the import keep, whatever each of them needs. */
const filled = (holds) => async (world) => {
  const { rows } = await recorded(world, "openclaw");
  world.fills = (world.fills ?? 0) + 1;
  for (const { id } of rows[0]?.created.mcpServers ?? []) {
    const name = `filled-${world.fills}-${id}`;
    await secret(world, name, holds, { userId: world.id("maker"), spaceId: world.id("work") });
    await world.owner.query(`UPDATE "mcp_servers" SET "secretId" = $1 WHERE "id" = $2`, [
      world.id(name),
      id,
    ]);
  }
};
const HEADERS = { Authorization: "Bearer x", "X-A": "y" };
const states = [
  setup("maker", "openclaw", { title: "new" }),
  setup("maker", "openclaw", { title: "allowed", before: allowed }),
  setup("other", "openclaw", { title: "of others" }),
  ...Object.entries({
    everything: { headers: HEADERS, env: { API_KEY: "x" } },
    "one value": { headers: { Authorization: "Bearer x" } },
    blanks: { headers: { ...HEADERS, "X-A": " \u00a0" } },
    "headers only": { headers: HEADERS },
    "a number": { headers: { ...HEADERS, Other: 5 } },
    "a list": { headers: ["x"], env: {} },
    "no values": { env: null, headers: HEADERS },
    "no object": [HEADERS],
    "no JSON": "{",
    "nothing sealed": "x",
  }).map(([title, holds]) => setup("maker", "openclaw", { title, before: filled(holds) })),
  setup("maker", "grok bot"),
  setup("maker", "grok bot", {
    title: "switched on",
    before: change(`UPDATE "routines" SET "active" = true WHERE "botId" = $1`, "bot grok bot"),
  }),
  setup("maker", "rakazo bot", {
    title: "with a broken record",
    before: change(
      `UPDATE "agent_imports" SET "created" = '{"mcpServers":[{"id":"odd","env":5}]}' WHERE "botId" = $1`,
      "bot rakazo bot",
    ),
  }),
  setup("maker", "rakazo bot", { title: "with a broken record again" }),
  setup("maker", "hermes", {
    title: "of an older release",
    before: change(
      `UPDATE "agent_imports" SET "created" = jsonb_set("created", '{mcpServers,0}',
         ("created"->'mcpServers'->0) - 'env') WHERE "botId" = $1`,
      "bot hermes",
    ),
  }),
  setup("maker", "hermes", { extra: { providers: [], serverIds: [], routineIds: [] } }),
];

const random = RANDOM.flatMap(({ name, files, skillFiles }, index) => [
  preview("maker", name, files, { skillFiles }, "full"),
  create("maker", name, files, {
    ...{ skillFiles, space: "full" },
    // Some would be too long together.
    ...(index % 3 && { pick: (plan) => ({ ...all(plan), instructions: [] }) }),
  }),
  ...(index % 10
    ? []
    : [
        asks("importMany", "maker", `random from ${index}`, {
          agents: RANDOM.slice(index, index + 10).map(({ files }, more) => ({
            ...{ importKey: `random ${index + more}`, files },
          })),
        }),
      ]),
]);

export const steps = [
  ...random,
  ...everywhere,
  ...strict,
  ...selections,
  ...refusals,
  ...several,
  ...together,
  ...states,
];

export const tables = [
  ...["threads", "memory_documents", "agent_skills", "mcp_servers", "secrets", "routines"],
  ...["agent_imports", "audit_events", "chat_groups"],
];
export const queries = {
  bots: `SELECT to_jsonb(bot) - 'color' AS row FROM "bots" AS bot WHERE bot."spaceId" LIKE $1`,
  // Short enough to be shown as it is.
  digests: `SELECT to_jsonb(coalesce(left(made."requestDigest", 20), 'none')) AS row
    FROM "agent_imports" AS made WHERE made."spaceId" LIKE $1`,
  // How much of it is found depends on how alike the ids in it are.
  messages: `SELECT to_jsonb(said) - 'searchTokens' AS row FROM "messages" AS said
    JOIN "threads" AS chat ON chat."id" = said."threadId" WHERE chat."spaceId" LIKE $1`,
  events: `SELECT to_jsonb(event) AS row FROM "events" AS event WHERE event."spaceId" LIKE $1`,
  given: `SELECT to_jsonb(given) AS row FROM "bot_mcp_servers" AS given WHERE given."spaceId" LIKE $1`,
};
export const requests = (world) => [
  world.open("memoryDocument", "content"),
  world.open("message", "blocks"),
];
