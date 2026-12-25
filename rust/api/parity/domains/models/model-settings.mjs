// The connection a main model runs on, the settings of a connection's models, and the models an
// organization shares.
import { ago } from "../../world.mjs";
import {
  call,
  choice,
  cli,
  connect,
  json,
  key,
  oauth,
  saved,
  server,
  queries as shown,
  within,
} from "./models.mjs";

const ids = (count) => Object.fromEntries(Array.from({ length: count }, (_, at) => [`m${at}`, {}]));
const PEOPLE = {
  // Several connections to each provider, of which some cannot run every model.
  many: [
    ["openai", "sk-0", { model: "gpt-5.2" }],
    ["openai", "sk-1"],
    ["openai", "sk-2", { model: "null" }],
    ["openai", "sk-3", { model: "gpt-6-luna" }],
    ["openai-codex", oauth(), { model: "gpt-6-luna" }],
    ["openai-codex", key(), { model: "gpt-5.3-codex-spark" }],
    ["openai-codex", oauth()],
    ["groq", false, { model: "openai/gpt-oss-20b" }],
    ["mistral", "sk-m"],
    ["mistral", false, { model: "x" }],
    ["xai", null],
  ],
  plan: [["openai-codex", oauth(), { model: "gpt-6-luna" }]],
  homes: [
    ["openai-compatible", server({ enabledModelIds: ["a", "b"] }), { model: "a" }],
    ["openai-compatible", server({ enabledModelIds: ["c"], reasoning: false }), { model: "old" }],
    ["openai-compatible", server(), { model: "free" }],
  ],
  used: [["openai-compatible", server({ enabledModelIds: ["a"] }), { model: "old" }]],
  copied: [["openai-compatible", server({ enabledModelIds: ["a"] }), { model: "old" }]],
  tool: [["claude-code", cli({ enabledModelIds: ["m"] }), { model: "m" }]],
  barred: [["openai", "k", { model: "gpt-5.2" }]],
  nobody: [],
  settled: [
    ["openai", "sk-plain", { model: "gpt-5.2" }],
    ["openai", key({ maxTokens: 9, models: { "gpt-5.2": { maxTokens: 5 }, other: {} } })],
    ["openai-codex", oauth({}, { refreshExpires: Date.now() + 9e8 }), { model: "gpt-6-luna" }],
    ["openai-codex", oauth({ reconnectRequired: true, maxTokens: 7 })],
    [
      "openai-compatible",
      server({
        baseUrl: "https://ollama.com/v1",
        apiKey: "k",
        headers: { "x-extra": "secret-header" },
        enabledModelIds: ["a", "b"],
        listedModels: { a: { displayName: "A", maxTokens: 5 } },
      }),
      { model: "a" },
    ],
    ["openai-compatible", server({ visionModelIds: [] }), { model: "a" }],
    ["claude-code", cli({ enabledModelIds: ["m"], modelThinkingLevels: { m: ["low"] } })],
    ["openai", key({ models: ids(200) })],
    ["openai", key({ models: ids(201) })],
    ["openai", false],
    ["openai", null],
    ["groq", json({ type: "oauth", access: "a", refresh: "r", expires: 5 })],
  ],
};

const pick = (as, name, provider, modelId, thinkingLevel, extra = {}) =>
  call(
    "models/setDefault",
    as,
    { provider, modelId, ...(thinkingLevel === undefined ? {} : { thinkingLevel }) },
    { name: `setDefault ${as} ${name}`, unorderedLog: true, ...extra },
  );
const settle = (index, modelId, settings, name = "", as = "settled") =>
  call(
    "models/saveModelSettings",
    as,
    (world) => ({ credentialId: world.id(`settled-connection-${index}`), modelId, settings }),
    { name: `settings ${as} ${index} ${modelId} ${json(settings)} ${name}` },
  );
const list = (as) => call("models/credentials", as, undefined, { unorderedLog: true });

const share = (name, days, organization, extra = {}) => [
  name,
  { organizationId: organization, createdAt: ago(days), ...extra },
];
async function organizations(world) {
  for (const person of ["head", "aide", "hand", "visitor", "rival"]) await world.person(person);
  const roles = { head: "owner", aide: "admin", hand: "member", visitor: "guest" };
  await world.organization("firm", roles);
  await world.organization("rivals", { rival: "owner", visitor: "member" });
  await world.space("office", "firm", ["head", "aide", "hand", "visitor"], { isDefault: true });
  await world.space("lab", "firm", ["hand"]);
  await world.space("den", "rivals", ["rival", "visitor"], { isDefault: true });
  for (const person of ["head", "aide", "hand", "visitor"])
    await world.session(person, person, "firm");
  await world.session("rival", "rival", "rivals");
  const [firm, rivals] = [world.id("firm"), world.id("rivals")];
  for (const [name, row] of [
    share("second", 2, firm),
    share("first", 3, firm, { supportsImages: true }),
    share("third", 1, firm, { label: "Team \u202Ekey" }),
    share("theirs", 3, rivals),
  ])
    await world.insert("organization_model_connections", {
      id: world.id(`shared-${name}`),
      provider: "openai",
      modelId: `model-${name}`,
      label: name,
      secretId: `s-${name}`,
      ciphertext: "v2:x",
      ...row,
    });
}

export async function seed(world) {
  for (const [person, connections] of Object.entries(PEOPLE)) {
    await world.person(person);
    await world.organization(`org-${person}`, { [person]: "owner" });
    await world.space(`space-${person}`, `org-${person}`, [person], { isDefault: true });
    await world.session(person, person, `org-${person}`);
    for (const [index, connection] of connections.entries())
      await connect(world, person, connection, index);
  }
  const barred = `UPDATE "organization" SET "allowPersonalModels" = false WHERE "id" = $1`;
  await world.owner.query(barred, [world.id("org-barred")]);
  const model = (provider, modelId, extra) => ({ provider, modelId, ...extra });
  const old = (extra) => model("openai-compatible", "old", extra);
  await choice(
    world,
    "many",
    model("openai", "gpt-5.2", { credentialId: 0, thinkingLevel: "low" }),
  );
  await choice(
    world,
    "many",
    model("openai", "gpt-6-luna", { credentialId: 1, position: 1, thinkingLevel: "high" }),
  );
  await choice(
    world,
    "many",
    model("openai", "gpt-6-luna", { credentialId: 3, position: 2, thinkingLevel: "max" }),
  );
  await choice(world, "homes", old());
  // What still runs a model that is given up.
  await choice(world, "used", old());
  await choice(world, "used", old({ position: 1, credentialId: 0 }));
  const pinned = { modelProvider: "openai-compatible", modelId: "old" };
  await world.bot("Runner", "used", "space-used", { name: "Runner", ...pinned });
  await world.bot("Retired", "used", "space-used", {
    name: "Retired",
    archivedAt: ago(1),
    ...pinned,
  });
  await world.bot("Plain", "used", "space-used", { name: "Plain" });
  for (const [name, bot] of [
    ["Morning", "Plain"],
    ["Runner", "Plain"],
    ["Night", "Retired"],
  ])
    await world.insert("routines", {
      id: world.id(`routine-${bot}-${name}`),
      spaceId: world.id("space-used"),
      userId: world.id("used"),
      botId: world.id(bot),
      name,
      prompt: "x",
      crons: ["0 9 * * *"],
      timezone: "UTC",
      ...pinned,
      createdAt: ago(1),
      updatedAt: ago(1),
    });
  // A Space's own copy of the models, and one that is not in use.
  await world.space("copy", "org-copied", ["copied"]);
  await world.space("unused", "org-copied", ["copied"]);
  const [copy, unused] = [world.id("copy"), world.id("unused")];
  await world.insert("space_setting_overrides", {
    spaceId: copy,
    userId: world.id("copied"),
    setting: "models",
    createdAt: ago(1),
  });
  await choice(world, "copied", old(), { spaceId: copy });
  await choice(world, "copied", old(), { spaceId: unused });
  await organizations(world);
}

const shared = (path, as, input, space, name = "") =>
  call(`models/organizationConnections/${path}`, as, input, {
    name: `${path} ${as} ${space ?? ""} ${name}`,
    ...(space ? within(space) : {}),
  });
const choose = (as, id, expectedId, space) => {
  const named = (world, name) => (name ? world.id(`shared-${name}`) : null);
  const input = (world) => ({
    id: named(world, id),
    ...(expectedId ? { expectedId: named(world, expectedId) } : {}),
  });
  return shared("select", as, input, space, `${id} for ${expectedId}`);
};
const drop = (as, name, space) =>
  shared("remove", as, (world) => ({ id: world.id(`shared-${name}`) }), space, name);
const members = ["head", "aide", "hand", "visitor", "rival"];
const compatible = "openai-compatible";

export const steps = [
  pick("barred", "where none may be used", "openai", "gpt-5.2", undefined, { before: saved(null) }),
  pick("many", "a provider nobody has", "nope", "x"),
  pick("many", "no model", "openai", " undefined "),
  pick("nobody", "without a connection", "openai", "gpt-5.2"),
  pick("nobody", "a server without one", compatible, "x"),
  // The connection a model is on, and how much it thinks.
  pick("many", "the same", "openai", "gpt-5.2"),
  pick("many", "another's", "openai", " gpt-6-luna "),
  pick("many", "one that no connection has", "openai", "gpt-5.4"),
  pick("many", "the same, thinking less", "openai", "gpt-5.4", "low"),
  pick("many", "the same, not thinking", "openai", "gpt-5.4", "off"),
  pick("many", "the same, as before", "openai", "gpt-5.4", null),
  pick("many", "thinking more than it can", "openai", "gpt-4o", "max"),
  pick("many", "one the catalog lacks", "openai", "not-a-model", "high"),
  pick("many", "one a plan lacks", "openai-codex", "gpt-5.3-codex-spark"),
  pick("many", "one a plan has", "openai-codex", "gpt-6.3-astra", "xhigh"),
  pick("many", "one a plan had", "openai-codex", "gpt-6-luna"),
  pick("many", "one it could not read", "groq", "openai/gpt-oss-20b"),
  pick("many", "one beside one it could not read", "mistral", "mistral-large-latest"),
  pick("many", "one whose secret is gone", "xai", "grok-4"),
  pick("plan", "one it lacks", "openai-codex", "gpt-5.3-codex-spark"),
  pick("tool", "a program", "claude-code", "m"),
  pick("homes", "a server's", compatible, "b", "high"),
  pick("homes", "a server's that does not think", compatible, "c", "high"),
  pick("homes", "what no server has", compatible, "zzz"),
  pick("homes", "of one that lists none", compatible, "free", "low"),
  pick("used", "while others run the last", compatible, "a"),
  pick("used", "the last", compatible, "old"),
  pick("copied", "while a Space runs the last", compatible, "a"),
  pick("copied", "in that Space", compatible, "a", undefined, {
    ...within("copy"),
    name: "setDefault copied in its Space",
  }),
  ...["many", "homes", "copied"].map(list),
  // Settings of one model.
  settle(0, "gpt-5.2", { maxTokens: 100 }),
  settle(0, "gpt-5.2", { maxTokens: 100, contextWindow: 100 }),
  settle(0, "gpt-5.2", { maxTokens: 99_999_999 }),
  settle(0, " gpt-6-luna ", { contextWindow: 10 }),
  settle(0, "not-a-model", { maxTokens: 9_999_999 }),
  settle(0, "gpt-6-luna", { images: false, thinkingLevel: "low" }),
  settle(0, "gpt-6-luna", {}),
  settle(0, "gpt-5.2", {}),
  settle(1, "gpt-5.2", {}),
  settle(1, "other", { reasoning: true }),
  settle(2, "gpt-6-luna", { maxTokens: 50 }),
  settle(2, "gpt-6-luna", {}),
  settle(3, "gpt-6-luna", {}),
  settle(4, "a", { maxTokens: 50, maxImagesPerPrompt: 3 }),
  settle(4, "zzz", { maxTokens: 50 }),
  settle(4, "zzz", {}),
  settle(4, "b", { contextWindow: 4_096 }),
  settle(4, "b", { contextWindow: 4_097 }),
  settle(4, "b", { maxTokens: 262_144 }),
  settle(5, "whatever", { maxTokens: 50 }),
  settle(5, "whatever", {}),
  settle(6, "m", { maxTokens: 50 }),
  settle(7, "m1", { maxTokens: 50 }),
  settle(7, "new", { maxTokens: 50 }),
  settle(8, "m1", { maxTokens: 50 }),
  settle(8, "m1", {}),
  settle(9, "gpt-5.2", { maxTokens: 50 }),
  settle(10, "gpt-5.2", { maxTokens: 50 }),
  settle(11, "x", { images: true }),
  settle(99, "gpt-5.2", { maxTokens: 50 }),
  settle(0, "gpt-5.2", { maxTokens: 50 }, "of another person", "many"),
  settle(0, "gpt-5.2", { maxTokens: 50 }, "where none may be used", "barred"),
  settle(0, "gpt-5.2", { maxTokens: 0 }),
  list("settled"),
  { ...list("settled"), crossed: true, name: "what the other API saved" },
  // What an organization shares.
  ...members.flatMap((as) => [
    shared("available", as),
    shared("list", as, {}),
    choose(as, "first"),
    choose(as, "theirs"),
  ]),
  shared("available", "hand", undefined, "lab"),
  shared("list", "visitor", {}, "den"),
  choose("hand", "second", "first"),
  choose("hand", "third", "first"),
  choose("hand", null, "second"),
  choose("hand", null),
  choose("hand", "second", undefined, "lab"),
  drop("hand", "first"),
  drop("rival", "first"),
  drop("aide", "theirs"),
  drop("aide", "first"),
  drop("head", "first"),
  ...members.map((as) => shared("available", as, undefined, undefined, "afterwards")),
];

export const tables = [
  "user_model_credentials",
  "user_model_preferences",
  "user_model_role_choices",
  "space_model_role_choices",
  "space_members",
  "organization_model_connections",
  "audit_events",
  "security_events",
];

export const queries = shown;
